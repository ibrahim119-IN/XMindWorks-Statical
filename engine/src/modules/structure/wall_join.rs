//! Revit-style clean joining/welding of intersecting and abutting structural walls.
//!
//! Each shear wall keeps its own centreline polyline (`STR WALL {t}`), its own `TYREX_STRUCT`
//! record (thickness, state), its own Properties selection, and its own clean ETABS centreline
//! export. When two or more walls on the same plane and with the same `ColumnState` overlap or
//! touch (L-junction, T-junction, X-crossing, collinear continuation, face-to-face abutment, or
//! multi-wall enclosed core), their drawing outlines (`STR WALL OUTLINE`) and state hatch
//! (`STR COL HATCH`) are welded via 2D polygon union into one monolithic outline and one
//! continuous associative hatch with zero internal seam lines — exactly as Autodesk Revit joins
//! intersecting structural walls in plan.
//!
//! Ownership follows the same deterministic rule as merged footing plain-concrete bases
//! (`modules::structure::footing_pc`): within each connected group of touching walls, the wall
//! with the LOWEST handle owns the group's merged `WallOutline` polylines (outer perimeter rings
//! plus any enclosed core holes) and single associative `ColumnHatch` piece; all other walls in
//! the group own no outline/hatch pieces while keeping their own centrelines and labels. Whenever
//! a wall is drawn, edited, resized, moved, detached, erased, or undone, `Scene::follow_structural_inner`
//! invokes [`plan`] inside the same undo transaction so every join updates and reverts atomically.

use std::collections::HashMap;

use codec::entities::{LwPolyline, LwVertex};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::DVec2;
use kernel::geom2d::{signed_area, subtract_polygon_union, Tolerance};

use crate::modules::structure::{attach, column, wall};
use crate::structural::style::StructStyle;
use crate::structural::units::{cm_to_drawing_for, metre_for};
use crate::structural::{
    self, checked_wall_thickness, ColumnState, HatchRings, PieceKind, RecordChange, RecordSource,
    RingPiece, StructError, StructKind, StructRecord,
};

/// Touching tolerance in centimetres: walls whose faces meet within 1 mm weld cleanly.
const TOUCH_TOLERANCE_CM: f64 = 0.1;

/// Boolean union & vertex-collinearity tolerance in centimetres (0.5 mm — preserves real thickness
/// steps while snapping CAD endpoint rounding).
const UNION_TOLERANCE_CM: f64 = 0.05;

#[derive(Debug, Clone)]
struct OpenEnd {
    point: DVec2,
    /// Unit direction pointing AWAY from the wall body OUTWARD through the open end.
    outward: DVec2,
    half_width: f64,
}

#[derive(Debug, Clone)]
struct WallBody {
    handle: Handle,
    owner: Handle,
    state: ColumnState,
    normal: Vector3,
    elevation: f64,
    /// The wall's own standalone outline rings (CCW, outer first).
    own_rings: Vec<Vec<DVec2>>,
    /// Simple solid polygons representing this wall's concrete body in its local 2D plane:
    /// one band ring for open walls, or mitred segment quads for closed cores (whose union equals
    /// the hollow core).
    solids: Vec<Vec<DVec2>>,
    /// Open endpoints (start and end) of non-closed walls, used to fill clean Revit-style outer
    /// mitre corners wherever two separate walls meet in an L-junction.
    open_ends: Vec<OpenEnd>,
    /// 2D AABB `[min_x, min_y, max_x, max_y]` for fast $O(1)$ rejection before polygon checks.
    aabb: [f64; 4],
}

#[derive(Debug, Clone)]
pub(crate) struct JoinedWallRings {
    pub(crate) rings: Vec<Vec<DVec2>>,
    pub(crate) state: ColumnState,
    pub(crate) normal: Vector3,
    pub(crate) elevation: f64,
}

fn centre_polyline(entity: &EntityType) -> Option<LwPolyline> {
    match entity {
        EntityType::LwPolyline(poly) => Some(poly.clone()),
        EntityType::Line(line) => {
            let normal = (line.normal.x, line.normal.y, line.normal.z);
            let local = |point: Vector3| {
                crate::scene::view::transform::wcs_point_to_ocs((point.x, point.y, point.z), normal)
            };
            let a = local(line.start);
            let b = local(line.end);
            Some(LwPolyline {
                vertices: vec![
                    LwVertex::new(Vector2::new(a.0, a.1)),
                    LwVertex::new(Vector2::new(b.0, b.1)),
                ],
                elevation: a.2,
                normal: line.normal,
                ..Default::default()
            })
        }
        _ => None,
    }
}

/// Mitred 2D segment quads for a closed core centreline, so the union of the quads equals the
/// hollow core band (outer minus inner shaft) and can be unioned with arbitrary joining wing walls.
fn closed_core_quads(points: &[DVec2], half: f64) -> Vec<Vec<DVec2>> {
    let count = points.len();
    if count < 3 {
        return Vec::new();
    }
    let kept: Vec<(DVec2, DVec2, DVec2)> = (0..count)
        .filter_map(|i| {
            let start = points[i];
            let end = points[(i + 1) % count];
            let delta = end - start;
            let len = delta.length();
            (len.is_finite() && len > 0.0)
                .then(|| (start, end, DVec2::new(-delta.y, delta.x) / len))
        })
        .collect();
    let n = kept.len();
    if n < 3 {
        return Vec::new();
    }
    let offset = |own: DVec2, other: DVec2| {
        let denom = 1.0 + own.dot(other);
        if denom > 1.0e-9 {
            (own + other) * (half / denom)
        } else {
            own * half
        }
    };
    (0..n)
        .filter_map(|k| {
            let (start, end, normal) = kept[k];
            let prev = kept[(k + n - 1) % n].2;
            let next = kept[(k + 1) % n].2;
            let at_start = offset(normal, prev);
            let at_end = offset(normal, next);
            let mut quad = vec![
                start + at_start,
                end + at_end,
                end - at_end,
                start - at_start,
            ];
            if !quad.iter().all(|p| p.is_finite()) {
                return None;
            }
            let arr: Vec<[f64; 2]> = quad.iter().map(|p| p.to_array()).collect();
            if signed_area(&arr) < 0.0 {
                quad.reverse();
            }
            Some(quad)
        })
        .collect()
}

fn aabb_of(rings: &[Vec<DVec2>]) -> [f64; 4] {
    let mut min = DVec2::splat(f64::INFINITY);
    let mut max = DVec2::splat(f64::NEG_INFINITY);
    for point in rings.iter().flatten() {
        min = min.min(*point);
        max = max.max(*point);
    }
    [min.x, min.y, max.x, max.y]
}

fn aabb_meets(a: [f64; 4], b: [f64; 4], tol: f64) -> bool {
    a[0] <= b[2] + tol && b[0] <= a[2] + tol && a[1] <= b[3] + tol && b[1] <= a[3] + tol
}

fn collect_walls(source: &impl RecordSource) -> Result<Vec<WallBody>, StructError> {
    let doc = source.structural_document();
    let insunits = doc.header.insertion_units;
    let mut walls = Vec::new();
    for entity in structural::record_entities_in(source, None) {
        let Ok(Some(StructRecord::Object(StructKind::Wall {
            thickness_cm,
            state,
        }))) = StructRecord::from_xdata(&entity.common().extended_data)
        else {
            continue;
        };
        let Some(centre) = centre_polyline(entity) else {
            continue;
        };
        if centre.vertices.iter().any(|v| v.bulge != 0.0) {
            continue;
        }
        let Ok(checked) = checked_wall_thickness(thickness_cm) else {
            continue;
        };
        let Ok(thickness) = cm_to_drawing_for(insunits, checked) else {
            continue;
        };
        let pts = column::positions(&centre);
        let Ok(own_rings) = wall::outline_rings(&pts, centre.is_closed, thickness) else {
            continue;
        };
        let solids = if centre.is_closed {
            let quads = closed_core_quads(&pts, thickness / 2.0);
            if quads.is_empty() {
                continue;
            }
            quads
        } else {
            vec![own_rings[0].clone()]
        };
        let mut open_ends = Vec::new();
        if !centre.is_closed && pts.len() >= 2 {
            let half = thickness / 2.0;
            let d0 = (pts[0] - pts[1]).normalize_or_zero();
            if d0 != DVec2::ZERO {
                open_ends.push(OpenEnd {
                    point: pts[0],
                    outward: d0,
                    half_width: half,
                });
            }
            let last = pts.len() - 1;
            let d1 = (pts[last] - pts[last - 1]).normalize_or_zero();
            if d1 != DVec2::ZERO {
                open_ends.push(OpenEnd {
                    point: pts[last],
                    outward: d1,
                    half_width: half,
                });
            }
        }
        let aabb = aabb_of(&own_rings);
        if !aabb.iter().all(|v| v.is_finite()) {
            continue;
        }
        walls.push(WallBody {
            handle: entity.common().handle,
            owner: entity.common().owner_handle,
            state,
            normal: centre.normal,
            elevation: centre.elevation,
            own_rings,
            solids,
            open_ends,
            aabb,
        });
    }
    walls.sort_by_key(|w| w.handle.value());
    Ok(walls)
}

fn walls_meet(a: &WallBody, b: &WallBody, touch_tol: f64, slack: Tolerance) -> bool {
    if a.owner != b.owner
        || a.state != b.state
        || a.normal != b.normal
        || (a.elevation - b.elevation).abs() > touch_tol
        || !aabb_meets(a.aabb, b.aabb, touch_tol)
    {
        return false;
    }
    a.solids
        .iter()
        .any(|first| b.solids.iter().any(|second| attach::polygons_touch(first, second, slack)))
}

fn groups(walls: &[WallBody], touch_tol: f64) -> Result<Vec<Vec<usize>>, StructError> {
    let slack = Tolerance::try_new(touch_tol).ok_or(StructError::Malformed)?;
    let n = walls.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    for i in 0..n {
        for j in (i + 1)..n {
            let ri = find(&mut parent, i);
            let rj = find(&mut parent, j);
            if ri == rj || !walls_meet(&walls[i], &walls[j], touch_tol, slack) {
                continue;
            }
            let (keep, drop) = (ri.min(rj), ri.max(rj));
            parent[drop] = keep;
        }
    }
    let mut by_root: HashMap<usize, Vec<usize>> = HashMap::new();
    for i in 0..n {
        let root = find(&mut parent, i);
        by_root.entry(root).or_default().push(i);
    }
    let mut result: Vec<Vec<usize>> = by_root.into_values().collect();
    result.sort_by_key(|members| members[0]);
    Ok(result)
}

/// Simplifies a ring: removes consecutive duplicates and collinear vertices within `tolerance`,
/// orients CCW, and rotates to a deterministic lowest-left starting vertex.
fn tidy(mut ring: Vec<DVec2>, tolerance: f64) -> Option<Vec<DVec2>> {
    loop {
        let count = ring.len();
        if count < 3 {
            return None;
        }
        let drop = (0..count).find(|&i| {
            let (before, here, after) = (
                ring[(i + count - 1) % count],
                ring[i],
                ring[(i + 1) % count],
            );
            let span = after - before;
            (here - before).length() <= tolerance
                || span.length() <= tolerance
                || span.perp_dot(here - before).abs() / span.length() <= tolerance
        });
        match drop {
            Some(index) => {
                ring.remove(index);
            }
            None => break,
        }
    }
    let arrays: Vec<[f64; 2]> = ring.iter().map(|p| p.to_array()).collect();
    if signed_area(&arrays) < 0.0 {
        ring.reverse();
    }
    if let Some(first) = (0..ring.len()).min_by(|&a, &b| {
        ring[a]
            .x
            .total_cmp(&ring[b].x)
            .then_with(|| ring[a].y.total_cmp(&ring[b].y))
    }) {
        ring.rotate_left(first);
    }
    Some(ring)
}

/// Computes the exact 2D polygon union boundary loops of `solids` (outer loops + any enclosed
/// shaft holes), sorted with the largest-area outer perimeter first and every ring oriented CCW.
pub(crate) fn union_wall_polygons(
    solids: &[Vec<DVec2>],
    tolerance: f64,
) -> Result<Vec<Vec<DVec2>>, StructError> {
    if solids.is_empty() {
        return Err(StructError::NoOutline);
    }
    if solids.len() == 1 {
        return Ok(tidy(solids[0].clone(), tolerance).into_iter().collect());
    }
    let low = solids
        .iter()
        .flatten()
        .fold(DVec2::splat(f64::INFINITY), |a, p| a.min(*p));
    let high = solids
        .iter()
        .flatten()
        .fold(DVec2::splat(f64::NEG_INFINITY), |a, p| a.max(*p));
    let margin = (high - low).length().max(1.0);
    let (low, high) = (low - DVec2::splat(margin), high + DVec2::splat(margin));
    let frame = vec![
        [low.x, low.y],
        [high.x, low.y],
        [high.x, high.y],
        [low.x, high.y],
    ];
    let cuts: Vec<Vec<[f64; 2]>> = solids
        .iter()
        .map(|poly| poly.iter().map(|p| p.to_array()).collect())
        .collect();
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let mut loops = subtract_polygon_union(&frame, &cuts, slack)
        .map_err(|reason| StructError::Polygon(format!("Merged wall outline: {reason}")))?;
    // Remove the outer bounding frame (the single loop with the largest absolute area).
    if let Some((index, _)) = loops.iter().enumerate().max_by(|(_, a), (_, b)| {
        signed_area(a)
            .abs()
            .total_cmp(&signed_area(b).abs())
    }) {
        loops.remove(index);
    }
    let mut rings: Vec<Vec<DVec2>> = loops
        .into_iter()
        .filter_map(|ring| {
            tidy(
                ring.into_iter().map(|[x, y]| DVec2::new(x, y)).collect(),
                tolerance,
            )
        })
        .collect();
    if rings.is_empty() {
        return Err(StructError::NoOutline);
    }
    // Largest outer ring first, then deterministic by start vertex (required by `wall_hatch`).
    rings.sort_by(|a, b| {
        let area_a = signed_area(&a.iter().map(|p| p.to_array()).collect::<Vec<_>>()).abs();
        let area_b = signed_area(&b.iter().map(|p| p.to_array()).collect::<Vec<_>>()).abs();
        area_b
            .total_cmp(&area_a)
            .then_with(|| a[0].x.total_cmp(&b[0].x))
            .then_with(|| a[0].y.total_cmp(&b[0].y))
    });
    Ok(rings)
}

/// Builds exact Revit-style outer mitre corner fill quads for every pair of separate open walls
/// whose endpoints meet at a degree-2 L-corner (eliminating the missing outer corner notch).
fn l_corner_mitre_caps(walls: &[WallBody], members: &[usize], touch_tol: f64) -> Vec<Vec<DVec2>> {
    let mut ends: Vec<(usize, &OpenEnd)> = Vec::new();
    for &idx in members {
        for end in &walls[idx].open_ends {
            ends.push((idx, end));
        }
    }
    let mut used = vec![false; ends.len()];
    let mut caps = Vec::new();
    for i in 0..ends.len() {
        if used[i] {
            continue;
        }
        let p = ends[i].1.point;
        let mut cluster = vec![i];
        used[i] = true;
        for j in (i + 1)..ends.len() {
            if !used[j] && (ends[j].1.point - p).length() <= touch_tol {
                used[j] = true;
                cluster.push(j);
            }
        }
        // Only fill clean 2-wall L-corners where two distinct walls terminate at `p`.
        if cluster.len() != 2 {
            continue;
        }
        let (w1, e1) = ends[cluster[0]];
        let (w2, e2) = ends[cluster[1]];
        if w1 == w2 {
            continue;
        }
        // `u1` points INTO `p` along wall 1 (= e1.outward); `u2` points OUT OF `p` along wall 2 (= -e2.outward).
        let u1 = e1.outward;
        let u2 = -e2.outward;
        let cross = u1.perp_dot(u2);
        if cross.abs() <= 1.0e-5 {
            continue; // Collinear — no corner notch exists.
        }
        let n1 = DVec2::new(-u1.y, u1.x);
        let n2 = DVec2::new(-u2.y, u2.x);
        // Outer side of turn: right faces for left turn (cross > 0), left faces for right turn (cross < 0).
        let sign = if cross > 0.0 { -1.0 } else { 1.0 };
        let f1 = p + n1 * (sign * e1.half_width);
        let f2 = p + n2 * (sign * e2.half_width);
        let Some((t, _)) = kernel::geom2d::line_line(
            f1.to_array(),
            u1.to_array(),
            f2.to_array(),
            u2.to_array(),
        ) else {
            continue;
        };
        let mitre = f1 + u1 * t;
        let max_reach = wall::MAX_MITRE * 2.0 * e1.half_width.max(e2.half_width);
        if !mitre.is_finite() || (mitre - p).length() > max_reach {
            continue;
        }
        let mut quad = vec![p, f1, mitre, f2];
        let arr: Vec<[f64; 2]> = quad.iter().map(|q| q.to_array()).collect();
        let a = signed_area(&arr);
        if a.abs() <= touch_tol * touch_tol {
            continue;
        }
        if a < 0.0 {
            quad.reverse();
        }
        caps.push(quad);
    }
    caps
}

fn owned_rings(
    source: &impl RecordSource,
    walls: &[WallBody],
    touch_tol: f64,
    union_tol: f64,
) -> Result<HashMap<Handle, JoinedWallRings>, StructError> {
    let mut owned = HashMap::new();
    for members in groups(walls, touch_tol)? {
        if members.len() == 1 {
            let w = &walls[members[0]];
            owned.insert(
                w.handle,
                JoinedWallRings {
                    rings: w.own_rings.clone(),
                    state: w.state,
                    normal: w.normal,
                    elevation: w.elevation,
                },
            );
            continue;
        }
        // Skip joining a group if any member has a locked/held outline or hatch piece.
        let any_held = members.iter().any(|&idx| {
            column::piece_records(source, walls[idx].handle)
                .into_iter()
                .any(|(piece, part, _)| {
                    matches!(part, PieceKind::WallOutline | PieceKind::ColumnHatch)
                        && column::piece_is_held(source, piece)
                })
        });
        if any_held {
            for &idx in &members {
                let w = &walls[idx];
                owned.insert(
                    w.handle,
                    JoinedWallRings {
                        rings: w.own_rings.clone(),
                        state: w.state,
                        normal: w.normal,
                        elevation: w.elevation,
                    },
                );
            }
            continue;
        }
        let mut solids: Vec<Vec<DVec2>> = members
            .iter()
            .flat_map(|&idx| walls[idx].solids.iter().cloned())
            .collect();
        solids.extend(l_corner_mitre_caps(walls, &members, touch_tol));
        match union_wall_polygons(&solids, union_tol) {
            Ok(rings) => {
                let owner = &walls[members[0]];
                owned.insert(
                    owner.handle,
                    JoinedWallRings {
                        rings,
                        state: owner.state,
                        normal: owner.normal,
                        elevation: owner.elevation,
                    },
                );
            }
            Err(_) => {
                // Graceful fallback: keep each wall's own standalone outline if union fails.
                for &idx in &members {
                    let w = &walls[idx];
                    owned.insert(
                        w.handle,
                        JoinedWallRings {
                            rings: w.own_rings.clone(),
                            state: w.state,
                            normal: w.normal,
                            elevation: w.elevation,
                        },
                    );
                }
            }
        }
    }
    Ok(owned)
}

fn ring_matches_poly(
    poly: &LwPolyline,
    ring: &[DVec2],
    normal: Vector3,
    elevation: f64,
    tol: f64,
) -> bool {
    let pts = column::positions(poly);
    poly.is_closed
        && poly.normal == normal
        && (poly.elevation - elevation).abs() <= tol
        && poly.vertices.iter().all(|v| v.bulge == 0.0)
        && pts.len() == ring.len()
        && pts
            .iter()
            .zip(ring)
            .all(|(a, b)| (*a - *b).length() <= tol)
}

fn hatch_matches_rings(
    doc: &CadDocument,
    hatch_handle: Handle,
    expected_outlines: &[Handle],
    rings: &[Vec<DVec2>],
    tol: f64,
) -> bool {
    let Some(EntityType::Hatch(hatch)) = doc.get_entity(hatch_handle) else {
        return false;
    };
    if hatch.paths.len() != rings.len() {
        return false;
    }
    for (index, (path, ring)) in hatch.paths.iter().zip(rings).enumerate() {
        if let Some(&expected_outline) = expected_outlines.get(index) {
            if path.boundary_handles != [expected_outline] {
                return false;
            }
        } else {
            return false;
        }
        let Some(codec::entities::hatch::BoundaryEdge::Polyline(edge)) = path.edges.first() else {
            return false;
        };
        if edge.vertices.len() != ring.len() {
            return false;
        }
        if !edge.vertices.iter().zip(ring).all(|(v, r)| {
            (DVec2::new(v.x, v.y) - *r).length() <= tol
        }) {
            return false;
        }
    }
    true
}

/// Plans all wall outline & hatch updates needed so intersecting/touching walls share one welded
/// outline and one continuous associative hatch. Unchanged standalone or already-joined walls
/// produce zero changes.
pub(crate) fn plan(source: &impl RecordSource) -> Result<Vec<(Handle, RecordChange)>, StructError> {
    plan_with_style(source, None)
}

pub(crate) fn plan_with_style(
    source: &impl RecordSource,
    style: Option<&StructStyle>,
) -> Result<Vec<(Handle, RecordChange)>, StructError> {
    let doc = source.structural_document();
    let walls = collect_walls(source)?;
    if walls.is_empty() {
        return Ok(Vec::new());
    }
    let insunits = doc.header.insertion_units;
    let touch_tol = cm_to_drawing_for(insunits, TOUCH_TOLERANCE_CM)?;
    let union_tol = cm_to_drawing_for(insunits, UNION_TOLERANCE_CM)?;
    let metre = metre_for(insunits)?;
    let owned = owned_rings(source, &walls, touch_tol, union_tol)?;
    let mut cached_style: Option<StructStyle> = style.cloned();

    let mut changes = Vec::new();
    for w in &walls {
        let handle = w.handle;
        let mut existing_outlines: Vec<Handle> = Vec::new();
        let mut existing_hatches: Vec<Handle> = Vec::new();
        let mut held = false;
        for (piece, part, _) in column::piece_records(source, handle) {
            if !matches!(part, PieceKind::WallOutline | PieceKind::ColumnHatch) {
                continue;
            }
            if column::piece_is_held(source, piece) {
                held = true;
            } else if part == PieceKind::WallOutline {
                existing_outlines.push(piece);
            } else {
                existing_hatches.push(piece);
            }
        }
        if held {
            continue;
        }
        existing_outlines.sort_by_key(|h| h.value());
        existing_hatches.sort_by_key(|h| h.value());

        let Some(planned) = owned.get(&handle) else {
            // Non-owner wall inside a joined group: erase its redundant outline & hatch pieces.
            if existing_outlines.is_empty() && existing_hatches.is_empty() {
                continue;
            }
            let mut removed = existing_outlines;
            removed.extend(existing_hatches);
            changes.push((
                handle,
                structural::plan_pieces_with_hatch(
                    source,
                    handle,
                    Vec::new(),
                    Vec::new(),
                    removed,
                    None,
                )?,
            ));
            continue;
        };

        // Check if existing outlines and associative hatch ALREADY match the planned merged rings.
        let outlines_match = existing_outlines.len() == planned.rings.len()
            && existing_outlines
                .iter()
                .zip(&planned.rings)
                .all(|(&piece, ring)| match doc.get_entity(piece) {
                    Some(EntityType::LwPolyline(poly)) => {
                        ring_matches_poly(poly, ring, planned.normal, planned.elevation, union_tol)
                    }
                    _ => false,
                });
        let hatch_ok = style.is_none()
            && existing_hatches.len() == 1
            && outlines_match
            && hatch_matches_rings(
                doc,
                existing_hatches[0],
                &existing_outlines,
                &planned.rings,
                union_tol,
            );
        if outlines_match && hatch_ok {
            continue;
        }

        let Some(centre_template) = doc.get_entity(handle).and_then(centre_polyline) else {
            continue;
        };
        let mut regenerated: Vec<(Handle, EntityType)> = Vec::new();
        let mut added: Vec<EntityType> = Vec::new();
        let mut removed: Vec<Handle> = Vec::new();

        for (index, ring) in planned.rings.iter().enumerate() {
            let outline = wall::outline_polyline(ring, &centre_template);
            match existing_outlines.get(index) {
                Some(&piece) => {
                    if let Some(EntityType::LwPolyline(cur)) = doc.get_entity(piece) {
                        if !ring_matches_poly(
                            cur,
                            ring,
                            planned.normal,
                            planned.elevation,
                            union_tol,
                        ) {
                            let mut next = outline;
                            next.common = cur.common.clone();
                            regenerated.push((piece, EntityType::LwPolyline(next)));
                        }
                    } else {
                        removed.push(piece);
                        let mut fresh = outline;
                        fresh.common.layer =
                            structural::piece_layer(PieceKind::WallOutline).to_owned();
                        StructRecord::Piece {
                            part: PieceKind::WallOutline,
                            parent: handle,
                        }
                        .write_xdata(&mut fresh.common.extended_data)?;
                        added.push(EntityType::LwPolyline(fresh));
                    }
                }
                None => {
                    let mut fresh = outline;
                    fresh.common.layer =
                        structural::piece_layer(PieceKind::WallOutline).to_owned();
                    StructRecord::Piece {
                        part: PieceKind::WallOutline,
                        parent: handle,
                    }
                    .write_xdata(&mut fresh.common.extended_data)?;
                    added.push(EntityType::LwPolyline(fresh));
                }
            }
        }
        removed.extend(existing_outlines.iter().skip(planned.rings.len()).copied());

        // Build ring binding list matching exact positions in `existing_outlines` / `added`.
        let mut added_outline_cursor = 0usize;
        let mut bound_rings = Vec::with_capacity(planned.rings.len());
        for index in 0..planned.rings.len() {
            match existing_outlines.get(index) {
                Some(&piece) if matches!(doc.get_entity(piece), Some(EntityType::LwPolyline(_))) => {
                    bound_rings.push(RingPiece::Existing(piece));
                }
                _ => {
                    bound_rings.push(RingPiece::Added(added_outline_cursor));
                    added_outline_cursor += 1;
                }
            }
        }

        let mut next_hatch = wall::wall_hatch(
            &planned.rings,
            planned.normal,
            planned.elevation,
            planned.state,
            metre,
        )?;
        let kind = StructKind::Wall {
            thickness_cm: 25.0,
            state: planned.state,
        };
        let look = match &cached_style {
            Some(s) => s,
            None => {
                cached_style = Some(source.structural_style().map_err(StructError::Style)?);
                cached_style.as_ref().unwrap()
            }
        };
        let mut hatch_entity = EntityType::Hatch(next_hatch);
        look.apply_pieces(&kind, std::iter::once(&mut hatch_entity), metre)
            .map_err(StructError::Style)?;
        let EntityType::Hatch(styled_hatch) = hatch_entity else {
            unreachable!();
        };
        next_hatch = styled_hatch;

        let hatch_rings = match existing_hatches.first() {
            Some(&piece) => {
                let common = doc
                    .get_entity(piece)
                    .ok_or(StructError::NoEntity)?
                    .common()
                    .clone();
                next_hatch.common = common;
                regenerated.push((piece, EntityType::Hatch(next_hatch)));
                removed.extend(existing_hatches.iter().skip(1).copied());
                Some(HatchRings {
                    hatch: piece,
                    rings: bound_rings,
                })
            }
            None => {
                next_hatch.common.layer =
                    structural::piece_layer(PieceKind::ColumnHatch).to_owned();
                StructRecord::Piece {
                    part: PieceKind::ColumnHatch,
                    parent: handle,
                }
                .write_xdata(&mut next_hatch.common.extended_data)?;
                added.push(EntityType::Hatch(next_hatch));
                Some(HatchRings {
                    hatch: Handle::NULL,
                    rings: bound_rings,
                })
            }
        };

        changes.push((
            handle,
            structural::plan_pieces_with_hatch(
                source,
                handle,
                regenerated,
                added,
                removed,
                hatch_rings,
            )?,
        ));
    }
    Ok(changes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::WorkingPlane;
    use crate::modules::structure::wall::{wall_commit, WallSettings};

    fn at(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    fn area(ring: &[DVec2]) -> f64 {
        signed_area(&ring.iter().map(|p| p.to_array()).collect::<Vec<_>>()).abs()
    }

    fn band(pts: &[DVec2], t: f64) -> Vec<DVec2> {
        wall::outline_rings(pts, false, t).unwrap().remove(0)
    }

    #[test]
    fn l_junction_two_walls_weld_into_one_seamless_6_vertex_mitred_l_outline() {
        // Two separate 0.25m walls meeting at (5,0): with Revit-style outer mitre fill,
        // the joined outline is an EXACT 6-vertex L with corner at (5.125, -0.125) and ZERO notch!
        let w1 = band(&[at(0.0, 0.0), at(5.0, 0.0)], 0.25);
        let w2 = band(&[at(5.0, 0.0), at(5.0, 4.0)], 0.25);
        let cap = vec![
            at(5.0, 0.0),
            at(5.0, -0.125),
            at(5.125, -0.125),
            at(5.125, 0.0),
        ];
        let rings = union_wall_polygons(&[w1, w2, cap], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 1, "merged into one single outer loop");
        assert_eq!(rings[0].len(), 6, "exact 6-vertex mitred L: {:?}", rings[0]);
        assert!((area(&rings[0]) - (5.125 * 0.25 + 3.875 * 0.25)).abs() < 1e-6);
    }

    #[test]
    fn t_junction_welds_into_clean_8_vertex_t_without_internal_seam() {
        // Horizontal wall (0,0)-(6,0) thickness 0.25 -> area = 1.50
        // Vertical stem (3,0)-(3,4) thickness 0.25 -> area = 1.00
        // Overlap = 0.25 * 0.125 = 0.03125 -> union area = 2.46875, exact 8 vertices!
        let w1 = band(&[at(0.0, 0.0), at(6.0, 0.0)], 0.25);
        let w2 = band(&[at(3.0, 0.0), at(3.0, 4.0)], 0.25);
        let rings = union_wall_polygons(&[w1, w2], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 8, "exact T-junction 8 corners: {:?}", rings[0]);
        assert!((area(&rings[0]) - (1.5 + 1.0 - 0.25 * 0.125)).abs() < 1e-6);
    }

    #[test]
    fn face_abutting_t_junction_welds_with_zero_seam() {
        // Stem starts right on Wall 1's top face (y = +0.125), zero overlap, exact shared edge!
        let w1 = band(&[at(0.0, 0.0), at(6.0, 0.0)], 0.25);
        let w2 = band(&[at(3.0, 0.125), at(3.0, 4.0)], 0.25);
        let rings = union_wall_polygons(&[w1, w2], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 8, "face-to-face T welds to 8 corners: {:?}", rings[0]);
        assert!((area(&rings[0]) - (1.5 + 3.875 * 0.25)).abs() < 1e-6);
    }

    #[test]
    fn x_crossing_welds_into_12_vertex_cruciform_with_different_thicknesses() {
        // 30 cm horizontal wall + 20 cm vertical wall crossing at (3, 3)
        let w1 = band(&[at(0.0, 3.0), at(6.0, 3.0)], 0.30);
        let w2 = band(&[at(3.0, 0.0), at(3.0, 6.0)], 0.20);
        let rings = union_wall_polygons(&[w1, w2], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 12, "exact cruciform 12 corners: {:?}", rings[0]);
        assert!((area(&rings[0]) - (1.80 + 1.20 - 0.30 * 0.20)).abs() < 1e-6);
    }

    #[test]
    fn collinear_walls_weld_into_one_4_vertex_rectangle() {
        let w1 = band(&[at(0.0, 0.0), at(3.0, 0.0)], 0.25);
        let w2 = band(&[at(3.0, 0.0), at(6.0, 0.0)], 0.25);
        let rings = union_wall_polygons(&[w1, w2], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 4, "one clean 6x0.25 wall rectangle");
        assert!((area(&rings[0]) - 1.5).abs() < 1e-6);
    }

    #[test]
    fn four_separate_walls_forming_core_weld_into_outer_and_inner_hole() {
        let w1 = band(&[at(0.0, 0.0), at(4.0, 0.0)], 0.25);
        let w2 = band(&[at(4.0, 0.0), at(4.0, 3.0)], 0.25);
        let w3 = band(&[at(4.0, 3.0), at(0.0, 3.0)], 0.25);
        let w4 = band(&[at(0.0, 3.0), at(0.0, 0.0)], 0.25);
        let rings = union_wall_polygons(&[w1, w2, w3, w4], 5.0e-4).unwrap();
        assert_eq!(rings.len(), 2, "outer boundary + hollow elevator shaft hole");
        assert!(area(&rings[0]) > area(&rings[1]));
    }

    #[test]
    fn wing_wall_welds_cleanly_onto_closed_core() {
        let core = [at(0.0, 0.0), at(4.0, 0.0), at(4.0, 3.0), at(0.0, 3.0)];
        let mut solids = closed_core_quads(&core, 0.125);
        solids.push(band(&[at(4.0, 1.5), at(8.0, 1.5)], 0.25));
        let rings = union_wall_polygons(&solids, 5.0e-4).unwrap();
        assert_eq!(rings.len(), 2, "welded outer core+wing + inner hollow shaft");
        // Inner shaft is 3.75 x 2.75 = 10.3125 m²
        assert!((area(&rings[1]) - 3.75 * 2.75).abs() < 1e-5);
    }

    #[test]
    fn scene_follow_joins_walls_on_commit_and_unjoins_when_moved_apart() {
        use crate::scene::Scene;
        let mut scene = Scene::new();
        scene.document.header.insertion_units = 6; // metres
        let settings = WallSettings {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        };
        let add_wall = |scene: &mut Scene, pts: &[glam::DVec3]| -> Handle {
            let commit = wall_commit(pts, false, settings, 6, WorkingPlane::default()).unwrap();
            scene.begin_undo_recording();
            let h = scene.add_entity(commit.object);
            let mut changes = vec![(h, crate::scene::ChangeKind::Added)];
            for (part, mut piece) in commit.pieces {
                piece.common_mut().layer = structural::piece_layer(part).to_owned();
                StructRecord::Piece { part, parent: h }
                    .write_xdata(&mut piece.common_mut().extended_data)
                    .unwrap();
                let ph = scene.add_entity(piece);
                changes.push((ph, crate::scene::ChangeKind::Added));
            }
            scene.refresh_structural_dependents_after_pieces(&changes);
            drop(scene.take_undo_recording());
            h
        };
        let h1 = add_wall(
            &mut scene,
            &[glam::DVec3::new(0.0, 0.0, 0.0), glam::DVec3::new(6.0, 0.0, 0.0)],
        );
        let h2 = add_wall(
            &mut scene,
            &[glam::DVec3::new(3.0, 0.0, 0.0), glam::DVec3::new(3.0, 4.0, 0.0)],
        );
        // Lowest handle (h1) owns the single 8-vertex T-outline + 1 hatch; h2 owns 0 outlines & 0 hatches!
        let outlines_of = |scene: &Scene, parent: Handle| -> Vec<Vec<DVec2>> {
            column::pieces_of(scene, parent)
                .into_iter()
                .filter_map(|p| {
                    matches!(
                        StructRecord::read(&scene.document, p),
                        Ok(Some(StructRecord::Piece {
                            part: PieceKind::WallOutline,
                            ..
                        }))
                    )
                    .then(|| match scene.document.get_entity(p) {
                        Some(EntityType::LwPolyline(poly)) => Some(column::positions(poly)),
                        _ => None,
                    })
                    .flatten()
                })
                .collect()
        };
        let hatches_of = |scene: &Scene, parent: Handle| -> usize {
            column::pieces_of(scene, parent)
                .into_iter()
                .filter(|&p| {
                    matches!(
                        StructRecord::read(&scene.document, p),
                        Ok(Some(StructRecord::Piece {
                            part: PieceKind::ColumnHatch,
                            ..
                        }))
                    )
                })
                .count()
        };
        let o1 = outlines_of(&scene, h1);
        let o2 = outlines_of(&scene, h2);
        assert_eq!(o1.len(), 1, "owner holds single merged T outline");
        assert_eq!(o1[0].len(), 8, "merged T outline has 8 corners (no internal seam)");
        assert_eq!(hatches_of(&scene, h1), 1, "owner holds single merged hatch");
        assert_eq!(o2.len(), 0, "non-owner has no redundant outline");
        assert_eq!(hatches_of(&scene, h2), 0, "non-owner has no redundant hatch");

        // Now move wall 2 away by +10m in Y -> both walls must unjoin cleanly into 4-vertex rectangles!
        scene.begin_undo_recording();
        let before = scene.document.get_entity(h2).cloned().map(std::sync::Arc::new);
        scene.record_undo_before(h2, before);
        if let Some(EntityType::LwPolyline(poly)) = scene.document.get_entity(h2) {
            let mut moved = poly.clone();
            for v in &mut moved.vertices {
                v.location.y += 10.0;
            }
            scene
                .update_entities_checked(vec![EntityType::LwPolyline(moved)])
                .unwrap();
        }
        scene.refresh_structural_dependents(&[(h2, crate::scene::ChangeKind::Modified)]);
        drop(scene.take_undo_recording());

        let o1_after = outlines_of(&scene, h1);
        let o2_after = outlines_of(&scene, h2);
        assert_eq!(o1_after.len(), 1);
        assert_eq!(o1_after[0].len(), 4, "wall 1 restored to 4-corner rectangle");
        assert_eq!(hatches_of(&scene, h1), 1);
        assert_eq!(o2_after.len(), 1);
        assert_eq!(o2_after[0].len(), 4, "wall 2 regained its 4-corner rectangle");
        assert_eq!(hatches_of(&scene, h2), 1);
    }
}
