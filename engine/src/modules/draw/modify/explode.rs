// Explode tool — ribbon definition + command implementation.
//
// Command:  EXPLODE (X)
//   EXPLODE: Breaks compound objects into their constituent simple entities.
//
//   Supported:
//     LwPolyline  → Lines (straight segments) + Arcs (bulge segments)
//     Polyline2D  → Lines + Arcs
//     Polyline3D  → Lines
//     Polyline    → Lines
//     Insert      → constituent entities, placed as drawn (render_graph::explode_placed)
//     MLine       → Lines (spine + offset lines per miter direction)
//     Dimension   → Lines (extension + dimension + arrows) + Text
//
//   Unsupported entity types are skipped silently.

use super::geom::normalize_angle as norm_angle;

use codec::entities::EntityCommon;
use codec::entities::{
    Arc as ArcEnt, Block, BlockEnd, Circle as CircleEnt, Dimension, Line as LineEnt, LwPolyline,
    MLine,
};
use codec::entities::{Polyline, Polyline2D};
use codec::tables::BlockRecord;
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::entities::curve::lwpolyline_world_xy;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use glam::DVec3;
use crate::t;

// ── Ribbon definition ──────────────────────────────────────────────────────

pub fn tool() -> ToolDef {
    ToolDef {
        id: "EXPLODE",
        label: "Explode",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/explode.svg")),
        event: ModuleEvent::Command("EXPLODE".to_string()),
    }
}

// ── Geometry helpers ────────────────────────────────────────────────────────

/// Explode just the polyline family (LwPolyline / Polyline / Polyline2D /
/// Polyline3D) into Line + Arc segments. No document needed — used where a
/// polyline must be treated as its constituent edges (e.g. TRIM boundaries).
/// Returns empty for any other entity type.
pub fn explode_polyline_segments(entity: &EntityType) -> Vec<EntityType> {
    match entity {
        EntityType::LwPolyline(p) => explode_lwpolyline(p),
        EntityType::Polyline2D(p) => explode_polyline2d(p),
        EntityType::Polyline(p) => explode_polyline(p),
        EntityType::Polyline3D(p) => explode_polyline3d(p),
        _ => vec![],
    }
}

/// Decompose an entity into its constituent simple entities.
/// Returns an empty vec if the entity cannot be exploded.
pub fn explode_entity(entity: &EntityType, document: &CadDocument) -> Vec<EntityType> {
    explode_entity_at(entity, document, 1.0, None)
}

/// `explode_entity` at the annotation multiplier and scale object the drawing is
/// shown at. A dimension with DIMSCALE 0 is exploded at the scale the renderer
/// draws it at (KN1-013).
pub fn explode_entity_at(
    entity: &EntityType,
    document: &CadDocument,
    anno: f32,
    anno_handle: Option<Handle>,
) -> Vec<EntityType> {
    let mut pieces = explode_pieces_at(entity, document, anno, anno_handle);
    // A structural object's pieces must not claim to be that object (S1).
    let column_group = matches!(
        (
            entity,
            crate::structural::StructRecord::from_xdata(&entity.common().extended_data)
        ),
        (
            EntityType::Insert(_),
            Ok(Some(crate::structural::StructRecord::Object(
                crate::structural::StructKind::ColumnGroup,
            )))
        )
    );
    if crate::structural::carries_record(entity.common(), document) && !column_group {
        for piece in &mut pieces {
            crate::structural::strip_record(piece.common_mut(), document);
        }
    }
    pieces
}

fn explode_pieces_at(
    entity: &EntityType,
    document: &CadDocument,
    anno: f32,
    anno_handle: Option<Handle>,
) -> Vec<EntityType> {
    // An associative array explodes to copies of its sources, one set per item.
    if let EntityType::Insert(ins) = entity {
        if let Some(record) =
            crate::scene::array_assoc::read_associative_array(document, ins.common.handle)
        {
            return crate::scene::array_assoc::exploded_array_pieces(document, &record);
        }
    }
    match entity {
        EntityType::Line(line) => {
            let Some(association) = codec::entities::CenterMarkAssociation::read(
                &line.common.extended_data,
            ) else {
                return vec![];
            };
            crate::scene::centermark::mark_segments(&association)
                .into_iter()
                .map(|segment| {
                    let mut common = line.common.clone();
                    common.handle = Handle::NULL;
                    codec::entities::CenterMarkAssociation::remove(&mut common.extended_data);
                    EntityType::Line(LineEnt {
                        common,
                        start: Vector3::new(segment[0].x, segment[0].y, segment[0].z),
                        end: Vector3::new(segment[1].x, segment[1].y, segment[1].z),
                        ..LineEnt::new()
                    })
                })
                .collect()
        }
        EntityType::LwPolyline(p) => explode_lwpolyline(p),
        EntityType::Polyline2D(p) => explode_polyline2d(p),
        EntityType::Polyline(p) => explode_polyline(p),
        EntityType::Polyline3D(p) => explode_polyline3d(p),
        // A MINSERT expands to one copy of the block per cell; leave arrays
        // too large to materialize intact instead of exhausting memory.
        EntityType::Insert(ins)
            if !super::array::array_items_within_limit(&[
                ins.row_count as u64,
                ins.column_count as u64,
            ]) =>
        {
            vec![]
        }
        EntityType::Insert(ins) => {
            let explodable = document
                .block_records
                .get(&ins.block_name)
                .map_or(true, |br| br.explodable);
            if !explodable {
                vec![]
            } else {
                crate::scene::render_graph::explode_placed(document, ins)
                    .into_iter()
                    .map(normalize_insert_entity)
                    .collect()
            }
        }
        EntityType::MLine(ml) => explode_mline(ml, document),
        EntityType::Dimension(dim) => explode_dimension(dim, document, anno, anno_handle),
        EntityType::MText(t) => crate::entities::mtext::explode_mtext(t, document),
        // A leader's arrowhead is sized as the leader draws it (M2-020).
        EntityType::Leader(leader) => leader_pieces(leader, document),
        // Multileaders and tables are decomposed from their exact data by the codec.
        EntityType::MultiLeader(_) | EntityType::Table(_) => entity.explode(),
        _ => vec![],
    }
}

/// Explode every entity; one piece list per input, input order preserved,
/// empty lists kept. Used by benchmarks and regression tests.
pub fn explode_batch(
    items: &[(Handle, &EntityType)],
    doc: &CadDocument,
) -> Vec<Vec<EntityType>> {
    items.iter().map(|(_, e)| explode_entity(e, doc)).collect()
}

/// The annotation multiplier and scale object the renderer draws the current
/// layout at: the model's annotation scale in model space, the active viewport's
/// inside a paper layout, and 1.0 otherwise. EXPLODE passes these to
/// `explode_entity_at` so a DIMSCALE 0 dimension breaks up at its drawn size.
pub(crate) fn drawn_annotation_context(scene: &crate::scene::Scene) -> (f32, Option<Handle>) {
    if scene.current_layout == "Model" {
        return (
            scene.annotation_scale,
            crate::scene::annotative::scale_handle_by_name(
                &scene.document,
                &scene.document.header.current_annotation_scale,
            ),
        );
    }
    match scene.active_viewport {
        Some(viewport) => scene.viewport_annotation_context(viewport),
        None => (1.0, None),
    }
}

/// Plan the EXPLODE command for an already lock-filtered selection:
/// order-preserving, empty pieces dropped (matching the command arm). A leader
/// selected with its annotation explodes as well as the annotation, as AutoCAD
/// explodes the pair; it is not left to the annotation's coupling erase.
pub fn plan_explode(
    selected: &[(Handle, &EntityType)],
    doc: &CadDocument,
) -> Vec<(Handle, Vec<EntityType>)> {
    plan_explode_at(selected, doc, 1.0, None)
}

/// `plan_explode` at the annotation multiplier and scale object of the drawing's
/// current scale (see `explode_entity_at`).
pub fn plan_explode_at(
    selected: &[(Handle, &EntityType)],
    doc: &CadDocument,
    anno: f32,
    anno_handle: Option<Handle>,
) -> Vec<(Handle, Vec<EntityType>)> {
    selected
        .iter()
        .filter_map(|(handle, entity)| {
            let pieces = explode_entity_at(entity, doc, anno, anno_handle);
            if pieces.is_empty() {
                None
            } else {
                Some((*handle, pieces))
            }
        })
        .collect()
}

/// What EXPLODE writes for one hatch: its pattern pieces as LINE objects on the hatch's layer
/// and in its colour, which is how AutoCAD writes them. The hatch and its boundary objects are
/// not changed by the lines; the hatch itself goes. `Err` is the reason it cannot be exploded.
pub fn explode_hatch(hatch: &codec::entities::Hatch) -> Result<Vec<EntityType>, String> {
    let segments = crate::entities::hatch::exploded_pattern_segments(hatch)?;
    let plane = crate::entities::curve::ocs_plane(hatch.normal.clone(), hatch.elevation);
    let mut common = hatch.common.clone();
    common.handle = Handle::NULL;
    common.extended_data = Default::default();
    Ok(segments
        .into_iter()
        .map(|[a, b]| {
            let start = plane.point_at([a[0], a[1]]);
            let end = plane.point_at([b[0], b[1]]);
            EntityType::Line(LineEnt {
                common: common.clone(),
                start: Vector3::new(start[0], start[1], start[2]),
                end: Vector3::new(end[0], end[1], end[2]),
                ..LineEnt::new()
            })
        })
        .collect())
}

/// Apply precomputed EXPLODE replacements. Initial version is a
/// byte-for-byte extraction of the command arm's loop (erase one handle,
/// add pieces one at a time); optimizations change its internals only.
/// Returns the number of exploded sources.
pub fn apply_explode_replacements(
    scene: &mut crate::scene::Scene,
    replacements: Vec<(Handle, Vec<EntityType>)>,
) -> usize {
    let exploded = replacements.len();
    let handles: Vec<Handle> = replacements.iter().map(|(h, _)| *h).collect();
    // An associative array's own storage goes with it; its pieces are already planned.
    for handle in &handles {
        scene.remove_associative_array_storage(*handle);
    }
    scene.erase_entities(&handles);
    for (_, pieces) in replacements {
        for piece in pieces {
            scene.add_entity(piece);
        }
    }
    exploded
}

/// A legacy LEADER's pieces: the arrowhead is sized as the leader draws it. A leader with no
/// arrow, or whose arrow is a named block the document holds, gives its line alone; the block
/// arrow is not expanded yet.
fn leader_pieces(leader: &codec::entities::Leader, document: &CadDocument) -> Vec<EntityType> {
    use crate::entities::leader::{drawn_arrow_size, named_arrow_block};
    let arrowhead = (leader.arrow_enabled && named_arrow_block(leader, document).is_none())
        .then(|| f64::from(drawn_arrow_size(leader, document, 1.0)));
    leader.explode_with_arrowhead(arrowhead)
}

fn explode_polyline(p: &Polyline) -> Vec<EntityType> {
    let n = p.vertices.len();
    if n < 2 {
        return vec![];
    }
    let closed = p.flags.is_closed();
    let n_segs = if closed { n } else { n - 1 };
    let mut result = Vec::with_capacity(n_segs);
    for i in 0..n_segs {
        let v0 = &p.vertices[i];
        let v1 = &p.vertices[(i + 1) % n];
        let mut common = p.common.clone();
        common.handle = Handle::NULL;
        result.push(EntityType::Line(LineEnt {
            common,
            start: v0.location.clone(),
            end: v1.location.clone(),
            ..LineEnt::new()
        }));
    }
    result
}

fn explode_polyline3d(p: &codec::entities::Polyline3D) -> Vec<EntityType> {
    let n = p.vertices.len();
    if n < 2 {
        return vec![];
    }
    let closed = p.is_closed();
    let n_segs = if closed { n } else { n - 1 };
    let mut result = Vec::with_capacity(n_segs);
    for i in 0..n_segs {
        let v0 = &p.vertices[i];
        let v1 = &p.vertices[(i + 1) % n];
        let mut common = p.common.clone();
        common.handle = Handle::NULL;
        result.push(EntityType::Line(LineEnt {
            common,
            start: v0.position.clone(),
            end: v1.position.clone(),
            ..LineEnt::new()
        }));
    }
    result
}

fn explode_polyline2d(p: &Polyline2D) -> Vec<EntityType> {
    // The pieces follow the curve the polyline draws: a spline-fit polyline's frame
    // control points are not on it, so they are left out (see `drawn_vertices2d`).
    let drawn = crate::entities::polyline::drawn_vertices2d(p);
    let vertices = drawn.as_deref().unwrap_or(p.vertices.as_slice());
    let n = vertices.len();
    if n < 2 {
        return vec![];
    }
    let closed = p.is_closed();
    let n_segs = if closed { n } else { n - 1 };
    let elevation = p.elevation;
    let normal = DVec3::new(p.normal.x, p.normal.y, p.normal.z)
        .try_normalize()
        .unwrap_or(DVec3::Z);
    let normal = Vector3::new(normal.x, normal.y, normal.z);
    let plane = crate::entities::curve::ocs_plane(normal.clone(), elevation);

    let mut result = Vec::with_capacity(n_segs);
    for i in 0..n_segs {
        let v0 = &vertices[i];
        let v1 = &vertices[(i + 1) % n];
        let p0 = [v0.location.x, v0.location.y];
        let p1 = [v1.location.x, v1.location.y];

        if v0.bulge.abs() < 1e-10 {
            let mut common = p.common.clone();
            common.handle = Handle::NULL;
            let start = plane.point_at(p0);
            let end = plane.point_at(p1);
            result.push(EntityType::Line(LineEnt {
                common,
                start: Vector3::new(start[0], start[1], start[2]),
                end: Vector3::new(end[0], end[1], end[2]),
                thickness: p.thickness,
                normal: normal.clone(),
                ..LineEnt::new()
            }));
        } else if let Some(arc) = bulge_to_arc(
            p0,
            p1,
            v0.bulge,
            elevation,
            &p.common,
            p.thickness,
            normal.clone(),
        ) {
            result.push(arc);
        }
    }
    result
}

pub fn normalize_insert_entity(mut entity: EntityType) -> EntityType {
    match &mut entity {
        EntityType::Ellipse(ell) => {
            let major_len = ell.major_axis_length();
            let full_span = {
                let mut span = ell.end_parameter - ell.start_parameter;
                if span < 0.0 {
                    span += std::f64::consts::TAU;
                }
                (span - std::f64::consts::TAU).abs() < 1e-6
            };
            if (ell.minor_axis_ratio - 1.0).abs() < 1e-6 && full_span {
                let mut circle = CircleEnt::new();
                circle.common = ell.common.clone();
                circle.center = ell.center;
                circle.radius = major_len;
                circle.normal = ell.normal;
                entity = EntityType::Circle(circle);
            }
        }
        _ => {}
    }

    entity.common_mut().handle = Handle::NULL;
    entity.common_mut().owner_handle = Handle::NULL;
    entity
}

pub fn normalize_entity_for_block(entity: EntityType) -> EntityType {
    entity
}

fn explode_lwpolyline(p: &LwPolyline) -> Vec<EntityType> {
    let Some(p) = lwpolyline_world_xy(p) else {
        return vec![];
    };
    let n = p.vertices.len();
    if n < 2 {
        return vec![];
    }

    let elevation = p.elevation;
    let n_segs = if p.is_closed { n } else { n - 1 };

    let mut result = Vec::with_capacity(n_segs);
    for i in 0..n_segs {
        let v0 = &p.vertices[i];
        let v1 = &p.vertices[(i + 1) % n];

        let p0 = [v0.location.x, v0.location.y];
        let p1 = [v1.location.x, v1.location.y];

        if v0.bulge.abs() < 1e-10 {
            // Straight segment → Line
            let mut common = p.common.clone();
            common.handle = Handle::NULL;
            let line = LineEnt {
                common,
                start: Vector3::new(p0[0], p0[1], elevation),
                end: Vector3::new(p1[0], p1[1], elevation),
                thickness: p.thickness,
                normal: p.normal.clone(),
                ..LineEnt::new()
            };
            result.push(EntityType::Line(line));
        } else {
            // Arc segment from bulge
            if let Some(arc) = bulge_to_arc(
                p0,
                p1,
                v0.bulge,
                elevation,
                &p.common,
                p.thickness,
                p.normal.clone(),
            ) {
                result.push(arc);
            }
        }
    }
    result
}

/// Convert a polyline bulge segment to an Arc entity.
///   Arc angles are measured from the +X axis.
fn bulge_to_arc(
    p0: [f64; 2],
    p1: [f64; 2],
    bulge: f64,
    elevation: f64,
    common_src: &EntityCommon,
    thickness: f64,
    normal: Vector3,
) -> Option<EntityType> {
    let ba = crate::entities::common::BulgeArc::from_bulge(p0, p1, bulge)?;

    // opencadcodec Arc is always CCW from start_angle to end_angle. Negative
    // bulge means the polyline goes p0→p1 the CW way around the centre,
    // which is the same circular arc traversed p1→p0 the CCW way — so
    // swap endpoints when bulge < 0.
    let (start_angle, end_angle) = if bulge > 0.0 {
        (norm_angle(ba.start_angle), norm_angle(ba.end_angle))
    } else {
        (norm_angle(ba.end_angle), norm_angle(ba.start_angle))
    };

    let mut common = common_src.clone();
    common.handle = Handle::NULL;

    let arc = ArcEnt {
        common,
        center: Vector3::new(ba.center[0], ba.center[1], elevation),
        radius: ba.radius,
        start_angle,
        end_angle,
        thickness,
        normal,
        ..ArcEnt::new()
    };
    Some(EntityType::Arc(arc))
}

/// EXPLODE of a multiline: a LINE for each segment of each line the multiline
/// draws, as its style builds it (the elements at their offsets, with the caps and
/// joints the style asks for). A gap in a drawn line (a break in an element) is not
/// bridged. Each LINE keeps its element's colour and linetype.
fn explode_mline(ml: &MLine, document: &CadDocument) -> Vec<EntityType> {
    let mut out = Vec::new();
    for line in crate::entities::mline::mline_lines(ml, document) {
        let mut common = ml.common.clone();
        common.handle = Handle::NULL;
        common.color = line.color;
        common.linetype = line.linetype;
        // A NaN point is the pen-up break between two drawn runs.
        for run in line.points.split(|p| p.iter().any(|c| c.is_nan())) {
            for pair in run.windows(2) {
                out.push(EntityType::Line(LineEnt {
                    common: common.clone(),
                    start: Vector3::new(pair[0][0], pair[0][1], pair[0][2]),
                    end: Vector3::new(pair[1][0], pair[1][1], pair[1][2]),
                    ..LineEnt::new()
                }));
            }
        }
    }
    out
}

// ── Dimension explode ──────────────────────────────────────────────────────

/// Convert a Dimension entity into Lines (geometry) + Text (label).
/// A NULL-handle line segment for a baked dimension block.
fn dim_seg(a: Vector3, b: Vector3, common: &codec::entities::EntityCommon) -> EntityType {
    let mut c = common.clone();
    c.handle = Handle::NULL;
    EntityType::Line(LineEnt {
        common: c,
        start: a,
        end: b,
        ..LineEnt::new()
    })
}

/// The lines of a baked dimension geometry: its points are f32 offsets from
/// `origin`, placed in f64.
fn dim_geom_entities(
    geometry: &crate::scene::convert::tessellate::DimGeom,
    origin: DVec3,
    ext_common: &codec::entities::EntityCommon,
    dim_common: &codec::entities::EntityCommon,
) -> Vec<EntityType> {
    let mut entities = Vec::new();
    let point = |value: [f32; 3]| {
        Vector3::new(
            origin.x + value[0] as f64,
            origin.y + value[1] as f64,
            origin.z + value[2] as f64,
        )
    };
    for (points, common) in [
        (geometry.ext_lines.as_slice(), ext_common),
        (geometry.dim_lines.as_slice(), dim_common),
        (geometry.arrow_lines.as_slice(), dim_common),
    ] {
        for run in points.split(|point| point[0].is_nan()) {
            for pair in run.windows(2) {
                entities.push(dim_seg(point(pair[0]), point(pair[1]), common));
            }
        }
    }
    for triangle in geometry.arrow_fill.chunks_exact(3) {
        let mut solid = codec::entities::Solid::triangle(
            point(triangle[0]),
            point(triangle[1]),
            point(triangle[2]),
        );
        solid.common = dim_common.clone();
        solid.common.handle = Handle::NULL;
        entities.push(EntityType::Solid(solid));
    }
    entities
}

/// A dimension-line terminator at `tip`, body extending back along the unit
/// vector `(dx,dy)` (toward the dim line). When DIMTSZ>0 it's an oblique 45°
/// tick; otherwise a closed *filled* arrowhead (DXF SOLID) of length DIMASZ —
/// matching the style so a baked block keeps the original arrow type rather
/// than a generic open stroke.
fn dim_terminator(
    tip: Vector3,
    dx: f64,
    dy: f64,
    arrow: &crate::scene::convert::tessellate::ArrowKind,
    common: &codec::entities::EntityCommon,
) -> Vec<EntityType> {
    use crate::scene::convert::tessellate::ArrowKind as A;
    let (dx, dy) = norm2(dx, dy, 1.0, 0.0);
    let (px, py) = (-dy, dx);
    // Point at `along` (down the dim line from the tip) and `perp` (sideways).
    let pt = |along: f64, perp: f64| {
        Vector3::new(tip.x + dx * along + px * perp, tip.y + dy * along + py * perp, tip.z)
    };
    let mut out: Vec<EntityType> = Vec::new();
    let tri = |a: Vector3, b: Vector3, c: Vector3, out: &mut Vec<EntityType>| {
        let mut s = codec::entities::Solid::triangle(a, b, c);
        s.common = common.clone();
        s.common.handle = Handle::NULL;
        out.push(EntityType::Solid(s));
    };
    match arrow {
        A::None => {}
        A::Triangle { size, filled, size_mul } => {
            let size = (*size * *size_mul) as f64;
            let hw = size / 6.0;
            let (l, r) = (pt(size, hw), pt(size, -hw));
            if *filled {
                tri(tip, l, r, &mut out);
            } else {
                out.push(dim_seg(tip, l, common));
                out.push(dim_seg(l, r, common));
                out.push(dim_seg(r, tip, common));
            }
        }
        A::Tick { size } => {
            let s = *size as f64;
            let (ox, oy) = (dx + px, dy + py);
            let m = (ox * ox + oy * oy).sqrt().max(1e-9);
            let (ox, oy) = (ox / m * s, oy / m * s);
            out.push(dim_seg(
                Vector3::new(tip.x - ox, tip.y - oy, tip.z),
                Vector3::new(tip.x + ox, tip.y + oy, tip.z),
                common,
            ));
        }
        A::Open { size, half_angle } => {
            let size = *size as f64;
            let hw = size * (*half_angle as f64).tan();
            out.push(dim_seg(tip, pt(size, hw), common));
            out.push(dim_seg(tip, pt(size, -hw), common));
        }
        A::Dot { size, filled } => {
            let r = *size as f64 * 0.5;
            terminator_circle(tip, r, *filled, common, &mut out);
        }
        A::Origin { size } => {
            terminator_circle(tip, *size as f64 * 0.25, true, common, &mut out);
            let half = *size as f64 * 0.5;
            out.push(dim_seg(pt(0.0, -half), pt(0.0, half), common));
        }
        A::Box_ { size, filled } => {
            let h = *size as f64 * 0.5;
            let (p1, p2, p3, p4) = (pt(-h, -h), pt(h, -h), pt(h, h), pt(-h, h));
            out.push(dim_seg(p1, p2, common));
            out.push(dim_seg(p2, p3, common));
            out.push(dim_seg(p3, p4, common));
            out.push(dim_seg(p4, p1, common));
            if *filled {
                tri(p1, p2, p3, &mut out);
                tri(p1, p3, p4, &mut out);
            }
        }
        A::Datum { size, filled } => {
            let half = *size as f64 * 0.5;
            let (ba, bb, apex) = (pt(0.0, half), pt(0.0, -half), pt(*size as f64, 0.0));
            out.push(dim_seg(ba, apex, common));
            out.push(dim_seg(apex, bb, common));
            out.push(dim_seg(bb, ba, common));
            if *filled {
                tri(ba, apex, bb, &mut out);
            }
        }
        A::Custom { size, lines, fill } => {
            let custom_pt = |point: &[f32; 3]| {
                let mut placed = pt(
                    -(point[0] as f64) * *size as f64,
                    -(point[1] as f64) * *size as f64,
                );
                placed.z += point[2] as f64 * *size as f64;
                placed
            };
            let mut previous = None;
            for point in lines {
                if point[0].is_nan() {
                    previous = None;
                    continue;
                }
                let current = custom_pt(point);
                if let Some(previous) = previous {
                    out.push(dim_seg(previous, current, common));
                }
                previous = Some(current);
            }
            for triangle in fill.chunks_exact(3) {
                tri(
                    custom_pt(&triangle[0]),
                    custom_pt(&triangle[1]),
                    custom_pt(&triangle[2]),
                    &mut out,
                );
            }
        }
    }
    out
}

/// A dot terminator: a 16-gon ring outline, optionally filled with a triangle fan.
fn terminator_circle(
    center: Vector3,
    r: f64,
    filled: bool,
    common: &codec::entities::EntityCommon,
    out: &mut Vec<EntityType>,
) {
    const N: usize = 16;
    let ring: Vec<Vector3> = (0..=N)
        .map(|i| {
            let a = i as f64 * std::f64::consts::TAU / N as f64;
            Vector3::new(center.x + a.cos() * r, center.y + a.sin() * r, center.z)
        })
        .collect();
    for w in ring.windows(2) {
        out.push(dim_seg(w[0], w[1], common));
    }
    if filled {
        for i in 0..N {
            let mut s = codec::entities::Solid::triangle(center, ring[i], ring[i + 1]);
            s.common = common.clone();
            s.common.handle = Handle::NULL;
            out.push(EntityType::Solid(s));
        }
    }
}

/// Center-mark cross at `center`, arm length |DIMCEN|. Empty when DIMCEN == 0.
fn dim_center_mark(
    center: Vector3,
    dimcen: f64,
    radius: f64,
    common: &codec::entities::EntityCommon,
) -> Vec<EntityType> {
    let mag = dimcen.abs();
    if mag < 1e-9 {
        return Vec::new();
    }
    let v = |x: f64, y: f64| Vector3::new(x, y, center.z);
    // Central "+" mark.
    let mut out = vec![
        dim_seg(v(center.x - mag, center.y), v(center.x + mag, center.y), common),
        dim_seg(v(center.x, center.y - mag), v(center.x, center.y + mag), common),
    ];
    // Negative DIMCEN adds centre LINES: four radial strokes spanning the edge.
    if dimcen < 0.0 && radius > mag + 1e-6 {
        let inner = (radius - mag).max(0.0);
        let outer = radius + mag;
        out.push(dim_seg(v(center.x + inner, center.y), v(center.x + outer, center.y), common));
        out.push(dim_seg(v(center.x - inner, center.y), v(center.x - outer, center.y), common));
        out.push(dim_seg(v(center.x, center.y + inner), v(center.x, center.y + outer), common));
        out.push(dim_seg(v(center.x, center.y - inner), v(center.x, center.y - outer), common));
    }
    out
}

/// Arc from angle `a1` to `a2` (radians, swept the short way) at `radius` about
/// `center`, approximated by straight chords (world f64).
fn dim_arc_segs(
    center: Vector3,
    radius: f64,
    a1: f64,
    a2: f64,
    common: &codec::entities::EntityCommon,
) -> Vec<EntityType> {
    use std::f64::consts::PI;
    let mut sweep = a2 - a1;
    while sweep > PI {
        sweep -= 2.0 * PI;
    }
    // Half-open at -PI so an exact 180° span sweeps the same way as the
    // terminator code and the live render (CCW), not the opposite semicircle.
    while sweep <= -PI {
        sweep += 2.0 * PI;
    }
    dim_arc_segs_with_sweep(center, radius, a1, sweep, common)
}

fn dim_arc_segs_with_sweep(
    center: Vector3,
    radius: f64,
    start: f64,
    sweep: f64,
    common: &codec::entities::EntityCommon,
) -> Vec<EntityType> {
    use std::f64::consts::PI;
    let steps = 12usize.max((sweep.abs() / (PI / 36.0)).ceil() as usize);
    let pt = |a: f64| Vector3::new(center.x + radius * a.cos(), center.y + radius * a.sin(), center.z);
    let mut out = Vec::new();
    let mut prev = pt(start);
    for i in 1..=steps {
        let cur = pt(start + sweep * (i as f64 / steps as f64));
        out.push(dim_seg(prev, cur, common));
        prev = cur;
    }
    out
}

/// Resolved, DIMSCALE-applied dimension metrics for baking.
struct DimMetrics {
    dimasz: f64,
    dimcen: f64,
    dimexo: f64,
    dimexe: f64,
    dimtsz: f64,
    dimdle: f64,
    dimfxl: f64,
    dimfxlon: bool,
    dimse1: bool,
    dimse2: bool,
    dimsd1: bool,
    dimsd2: bool,
    dimsoxd: bool,
    dimclrd: i16,
    dimclre: i16,
    dimclrt: i16,
    dimlwd: i16,
    dimlwe: i16,
    dimltype: Handle,
    dimltex1: Handle,
    arrow1: crate::scene::convert::tessellate::ArrowKind,
    arrow2: crate::scene::convert::tessellate::ArrowKind,
}

/// Resolve style metrics used by saved dimension geometry.
fn dim_metrics(
    dim: &Dimension,
    doc: &CadDocument,
    anno: f32,
    anno_handle: Option<Handle>,
) -> DimMetrics {
    let name = dim.base().style_name.as_str();
    let effective_style = doc
        .dim_styles
        .iter()
        .find(|style| {
            style.name.eq_ignore_ascii_case(name)
                || (name.trim().is_empty() && style.name.eq_ignore_ascii_case("Standard"))
        })
        .map(|style| crate::entities::dimension::resolved_dimension_style(style, dim, doc));
    let style = effective_style.as_ref();
    // DIMSCALE 0 takes the multiplier the renderer resolves for this dimension:
    // 1.0 unless the dimension is annotative and a scale applies to it.
    let anno = crate::scene::annotative::effective_annotation_scale_for(
        doc,
        &EntityType::Dimension(dim.clone()),
        anno,
        anno_handle,
    ) as f64;
    let scale = style
        .map(|s| crate::entities::dimension::dimension_style_scale(s, anno))
        .unwrap_or(1.0);
    use crate::scene::convert::tessellate::{arrow_from_block, ArrowKind};
    let dimasz = style.map(|s| s.dimasz * scale).unwrap_or(0.18 * scale).max(1e-6);
    let dimtsz = style.map(|s| s.dimtsz * scale).unwrap_or(0.0);
    let asz = dimasz as f32;
    let (arrow1, arrow2) = if dimtsz > 1e-9 {
        let t = ArrowKind::Tick { size: dimtsz as f32 };
        (t.clone(), t)
    } else if let Some(s) = style {
        if matches!(dim, Dimension::Radius(_) | Dimension::LargeRadial(_)) {
            let arrow = arrow_from_block(doc, s.dimldrblk, asz);
            (arrow.clone(), arrow)
        } else if matches!(dim, Dimension::Diameter(_)) {
            use crate::entities::dim_override as ov;
            let data = &dim.base().common.extended_data;
            let first = ov::handle(data, ov::DIMBLK1)
                .unwrap_or(if s.dimsah { s.dimblk1 } else { s.dimblk });
            let second = ov::handle(data, ov::DIMBLK2)
                .unwrap_or(if s.dimsah { s.dimblk2 } else { s.dimblk });
            (arrow_from_block(doc, first, asz), arrow_from_block(doc, second, asz))
        } else if s.dimsah {
            (arrow_from_block(doc, s.dimblk1, asz), arrow_from_block(doc, s.dimblk2, asz))
        } else {
            let a = arrow_from_block(doc, s.dimblk, asz);
            (a.clone(), a)
        }
    } else {
        let a = ArrowKind::Triangle { size: asz, filled: true, size_mul: 1.0 };
        (a.clone(), a)
    };
    DimMetrics {
        dimasz,
        dimcen: style.map(|s| s.dimcen * scale).unwrap_or(0.09 * scale),
        dimexo: style.map(|s| s.dimexo * scale).unwrap_or(0.0),
        dimexe: style.map(|s| s.dimexe * scale).unwrap_or(0.0),
        dimtsz,
        dimdle: style.map(|s| s.dimdle * scale).unwrap_or(0.0),
        dimfxl: style.map(|s| s.dimfxl * scale).unwrap_or(1.0),
        dimfxlon: style.map(|s| s.dimfxlon).unwrap_or(false),
        dimse1: style.map(|s| s.dimse1).unwrap_or(false),
        dimse2: style.map(|s| s.dimse2).unwrap_or(false),
        dimsd1: style.map(|s| s.dimsd1).unwrap_or(false),
        dimsd2: style.map(|s| s.dimsd2).unwrap_or(false),
        dimsoxd: style.map(|s| s.dimsoxd).unwrap_or(false),
        dimclrd: style.map(|s| s.dimclrd).unwrap_or(0),
        dimclre: style.map(|s| s.dimclre).unwrap_or(0),
        dimclrt: style.map(|s| s.dimclrt).unwrap_or(0),
        dimlwd: style.map(|s| s.dimlwd).unwrap_or(-2),
        dimlwe: style.map(|s| s.dimlwe).unwrap_or(-2),
        dimltype: style.map(|s| s.dimltex_handle).unwrap_or(Handle::NULL),
        dimltex1: style.map(|s| s.dimltex1_handle).unwrap_or(Handle::NULL),
        arrow1,
        arrow2,
    }
}

/// A baked sub-entity common with a per-element dimension colour / lineweight.
/// A DIMCLR* of 0 (ByBlock) or 256 (ByLayer) keeps the dimension's own colour
/// so the block inherits it; a specific ACI overrides. DIMLW* < 0 (ByBlock /
/// ByLayer) keeps the dimension's lineweight.
fn dim_common(base: &codec::entities::EntityCommon, clr: i16, lw: i16) -> codec::entities::EntityCommon {
    let mut c = base.clone();
    c.handle = Handle::NULL;
    if clr != 0 && clr != 256 {
        c.color = codec::types::Color::from_index(clr);
        c.color_name = None;
        c.color_book_handle = None;
    }
    if lw >= 0 {
        c.line_weight = codec::types::LineWeight::from_value(lw);
    }
    c
}

fn with_dim_linetype(
    mut common: codec::entities::EntityCommon,
    doc: &CadDocument,
    handle: Handle,
) -> codec::entities::EntityCommon {
    common.linetype = doc
        .line_types
        .iter()
        .find(|line_type| line_type.handle == handle)
        .map(|line_type| line_type.name.clone())
        .unwrap_or_else(|| "Continuous".to_string());
    common.linetype_handle = (!handle.is_null()).then_some(handle);
    common
}

/// Baked geometry for an angular dimension, matching the live render exactly:
/// an extension line from each measured ray point flush out to the dimension
/// arc, the swept arc, and a terminator at each arc end. (The live angular path
/// applies neither DIMEXO/DIMEXE nor DIMSE suppression, so the bake mustn't
/// either, or the dim would shift on reload. Adding those to both is tracked as
/// a separate live-render enhancement.) #181 / DIM-022.
fn angular_block_segs(
    vertex: Vector3,
    p1: Vector3,
    p2: Vector3,
    arc_loc: Vector3,
    met: &DimMetrics,
    ext_c: &codec::entities::EntityCommon,
    dim_c: &codec::entities::EntityCommon,
    explicit_sweep: Option<(f64, f64)>,
) -> Vec<EntityType> {
    use std::f64::consts::PI;
    let measured_a1 = (p1.y - vertex.y).atan2(p1.x - vertex.x);
    let measured_a2 = (p2.y - vertex.y).atan2(p2.x - vertex.x);
    let (a1, a2) = explicit_sweep.unwrap_or((measured_a1, measured_a2));
    let radius = ((arc_loc.x - vertex.x).powi(2) + (arc_loc.y - vertex.y).powi(2)).sqrt();
    let mut out = Vec::new();
    if radius < 1e-9 {
        out.push(dim_seg(p1, vertex, ext_c));
        out.push(dim_seg(p2, vertex, ext_c));
        return out;
    }
    // Extension lines run flush from each measured ray point out to the arc.
    let e1 = Vector3::new(vertex.x + a1.cos() * radius, vertex.y + a1.sin() * radius, vertex.z);
    let e2 = Vector3::new(vertex.x + a2.cos() * radius, vertex.y + a2.sin() * radius, vertex.z);
    out.push(dim_seg(p1, e1, ext_c));
    out.push(dim_seg(p2, e2, ext_c));
    let mut sweep = a2 - a1;
    if explicit_sweep.is_some() {
        while sweep <= 0.0 {
            sweep += 2.0 * PI;
        }
        out.extend(dim_arc_segs_with_sweep(
            vertex,
            radius,
            a1,
            sweep,
            dim_c,
        ));
    } else {
        out.extend(dim_arc_segs(vertex, radius, a1, a2, dim_c));
    }
    // Terminators tangent to the arc at each end, pointing along the sweep.
    if explicit_sweep.is_none() {
        while sweep > PI {
            sweep -= 2.0 * PI;
        }
        while sweep <= -PI {
            sweep += 2.0 * PI;
        }
    }
    let sgn = if sweep >= 0.0 { 1.0 } else { -1.0 };
    out.extend(dim_terminator(e1, -a1.sin() * sgn, a1.cos() * sgn, &met.arrow1, dim_c));
    out.extend(dim_terminator(e2, a2.sin() * sgn, -a2.cos() * sgn, &met.arrow2, dim_c));
    out
}

/// The text anchor for a radial leader: the saved text middle point when set,
/// else the midpoint of `a` and `b` — mirroring the live `dimension_text_position`.
fn dim_text_anchor(
    base: &codec::entities::dimension::DimensionBase,
    a: Vector3,
    b: Vector3,
) -> Vector3 {
    let p = base.text_middle_point;
    if p.x * p.x + p.y * p.y + p.z * p.z > 1e-8 {
        p
    } else {
        Vector3::new((a.x + b.x) * 0.5, (a.y + b.y) * 0.5, (a.z + b.z) * 0.5)
    }
}

/// Where a linear/aligned extension line from `origin` along `ext` meets the
/// dim line `perp · p = dim_pos`, and the side it runs to (`+1` or `-1`). The
/// shared construction is `dimension::extension_line_land`. A line parallel to
/// the dim line never meets it (only a corrupt file says so); it is landed on
/// its perpendicular foot.
fn ext_land(origin: &Vector3, perp: DVec3, dim_pos: f64, ext: DVec3) -> (Vector3, f64) {
    let origin = DVec3::new(origin.x, origin.y, origin.z);
    match crate::entities::dimension::extension_line_land(origin, perp, dim_pos, ext) {
        Some((point, along)) => (Vector3::new(point.x, point.y, point.z), along.signum()),
        None => {
            let foot = origin + perp * (dim_pos - origin.dot(perp));
            (Vector3::new(foot.x, foot.y, foot.z), 1.0)
        }
    }
}

/// The (start, end) of a linear/aligned extension line. `origin` is the
/// measured point, `land` its landing on the dim line, `sign` the perpendicular
/// direction, `(edx,edy)` the (possibly oblique) extension direction. Normally
/// the line runs from `origin + DIMEXO` to `land + DIMEXE`; with DIMFXLON it is
/// a fixed length DIMFXL back from the dim line instead. DIM-FXL.
fn ext_endpoints(
    origin: Vector3,
    land: Vector3,
    sign: f64,
    edx: f64,
    edy: f64,
    met: &DimMetrics,
) -> (Vector3, Vector3) {
    let end = Vector3::new(
        land.x + edx * (sign * met.dimexe),
        land.y + edy * (sign * met.dimexe),
        land.z,
    );
    let start = if met.dimfxlon {
        Vector3::new(
            land.x - edx * (sign * met.dimfxl),
            land.y - edy * (sign * met.dimfxl),
            land.z,
        )
    } else {
        Vector3::new(
            origin.x + edx * (sign * met.dimexo),
            origin.y + edy * (sign * met.dimexo),
            origin.z,
        )
    };
    (start, end)
}

/// Normalise `(dx,dy)`, falling back to `(fx,fy)` when it is ~zero length.
fn norm2(dx: f64, dy: f64, fx: f64, fy: f64) -> (f64, f64) {
    let m = (dx * dx + dy * dy).sqrt();
    if m > 1e-9 {
        (dx / m, dy / m)
    } else {
        (fx, fy)
    }
}

fn explode_dimension(
    dim: &Dimension,
    doc: &CadDocument,
    anno: f32,
    anno_handle: Option<Handle>,
) -> Vec<EntityType> {
    if let Dimension::Arc(arc) = dim {
        if let Some((local_arc, normal)) =
            crate::entities::dimension::arc_dimension_in_ocs(arc)
        {
            let (x_axis, y_axis) = crate::scene::view::transform::ocs_axes((
                normal.x, normal.y, normal.z,
            ));
            let plane = WorkingPlane::new(
                DVec3::ZERO,
                DVec3::new(x_axis.0, x_axis.1, x_axis.2),
                DVec3::new(y_axis.0, y_axis.1, y_axis.2),
            );
            return explode_dimension(&Dimension::Arc(local_arc), doc, anno, anno_handle)
                .into_iter()
                .map(|entity| plane.place_entity(entity))
                .collect();
        }
    }
    if let Dimension::LargeRadial(radial) = dim {
        if let Some((local_radial, normal)) =
            crate::entities::dimension::large_radial_dimension_in_ocs(radial)
        {
            let (x_axis, y_axis) = crate::scene::view::transform::ocs_axes((
                normal.x, normal.y, normal.z,
            ));
            let plane = WorkingPlane::new(
                DVec3::ZERO,
                DVec3::new(x_axis.0, x_axis.1, x_axis.2),
                DVec3::new(y_axis.0, y_axis.1, y_axis.2),
            );
            return explode_dimension(&Dimension::LargeRadial(local_radial), doc, anno, anno_handle)
                .into_iter()
                .map(|entity| plane.place_entity(entity))
                .collect();
        }
    }
    if let Some((local, normal)) = crate::entities::dimension::linear_dimension_in_ocs(dim) {
        let (x_axis, y_axis) =
            crate::scene::view::transform::ocs_axes((normal.x, normal.y, normal.z));
        let plane = WorkingPlane::new(
            DVec3::ZERO,
            DVec3::new(x_axis.0, x_axis.1, x_axis.2),
            DVec3::new(y_axis.0, y_axis.1, y_axis.2),
        );
        return explode_dimension(&local, doc, anno, anno_handle)
            .into_iter()
            .map(|entity| plane.place_entity(entity))
            .collect();
    }

    let base = dim.base();
    let met = dim_metrics(dim, doc, anno, anno_handle);
    // Per-element commons so a baked block keeps the style's colours/lineweights:
    // extension lines (DIMCLRE/DIMLWE), dimension line + arrows + centre mark
    // (DIMCLRD/DIMLWD), text (DIMCLRT).
    let ext_c = dim_common(&base.common, met.dimclre, met.dimlwe);
    let dim_c = dim_common(&base.common, met.dimclrd, met.dimlwd);
    let mut result: Vec<EntityType> = Vec::new();

    // Helper: make a line segment with a given common.
    let make_seg = |a: &Vector3, b: &Vector3, common: &EntityCommon| -> EntityType {
        let mut c = common.clone();
        c.handle = Handle::NULL;
        EntityType::Line(LineEnt {
            common: c,
            start: a.clone(),
            end: b.clone(),
            ..LineEnt::new()
        })
    };

    let v3 = |x: f64, y: f64, z: f64| Vector3::new(x, y, z);

    // Dimension line for a linear/aligned dim, between d1 and d2 with the unit
    // direction (ux,uy): DIMDLE overshoot when ticks are used, omitted when both
    // halves are suppressed. When the arrows don't fit between the extension
    // lines (gap < 2·DIMASZ, arrows only) they flip to the outside with short
    // stubs unless DIMSOXD — matching the live fit logic. DIM-ARROWS-OUTSIDE.
    let push_dim_line = |result: &mut Vec<EntityType>, d1: Vector3, d2: Vector3, ux: f64, uy: f64| {
        let ticks = met.dimtsz > 1e-9;
        if !(met.dimsd1 && met.dimsd2) {
            let dle = if ticks { met.dimdle } else { 0.0 };
            let a = v3(d1.x - ux * dle, d1.y - uy * dle, d1.z);
            let b = v3(d2.x + ux * dle, d2.y + uy * dle, d2.z);
            result.push(make_seg(&a, &b, &dim_c));
        }
        let gap = ((d2.x - d1.x).powi(2) + (d2.y - d1.y).powi(2)).sqrt();
        let outside = !ticks && met.dimasz > 1e-6 && gap < 2.0 * met.dimasz;
        if outside {
            // Arrow bodies extend outward (tips still at the origins).
            result.extend(dim_terminator(d1, -ux, -uy, &met.arrow1, &dim_c));
            result.extend(dim_terminator(d2, ux, uy, &met.arrow2, &dim_c));
            if !met.dimsoxd {
                let stub = 2.0 * met.dimasz;
                result.push(make_seg(&v3(d1.x - ux * stub, d1.y - uy * stub, d1.z), &d1, &dim_c));
                result.push(make_seg(&d2, &v3(d2.x + ux * stub, d2.y + uy * stub, d2.z), &dim_c));
            }
        } else {
            result.extend(dim_terminator(d1, ux, uy, &met.arrow1, &dim_c));
            result.extend(dim_terminator(d2, -ux, -uy, &met.arrow2, &dim_c));
        }
    };

    match dim {
        Dimension::Aligned(d) => {
            let fx = d.first_point.x;
            let fy = d.first_point.y;
            let sx = d.second_point.x;
            let sy = d.second_point.y;
            let axis_angle = (sy - fy).atan2(sx - fx);
            let perp_x = -(axis_angle.sin());
            let perp_y = axis_angle.cos();
            let dim_pos = d.definition_point.x * perp_x + d.definition_point.y * perp_y;
            // DIMEDIT "Oblique": extension lines slant by ext_line_rotation. Each
            // meets the dim line where its slanted ray crosses it. DIM-EXT-OBLIQUE.
            let (es, ec) = d.ext_line_rotation.sin_cos();
            let edx = perp_x * ec - perp_y * es;
            let edy = perp_x * es + perp_y * ec;
            let perp = DVec3::new(perp_x, perp_y, 0.0);
            let ext = DVec3::new(edx, edy, 0.0);
            let (d1, s1) = ext_land(&d.first_point, perp, dim_pos, ext);
            let (d2, s2) = ext_land(&d.second_point, perp, dim_pos, ext);
            let (e1a, e1b) = ext_endpoints(d.first_point, d1, s1, edx, edy, &met);
            let (e2a, e2b) = ext_endpoints(d.second_point, d2, s2, edx, edy, &met);
            if !met.dimse1 {
                result.push(make_seg(&e1a, &e1b, &ext_c));
            }
            if !met.dimse2 {
                result.push(make_seg(&e2a, &e2b, &ext_c));
            }
            let ml = ((d2.x - d1.x).powi(2) + (d2.y - d1.y).powi(2)).sqrt().max(1e-12);
            let (ux, uy) = ((d2.x - d1.x) / ml, (d2.y - d1.y) / ml);
            push_dim_line(&mut result, d1, d2, ux, uy);
        }
        Dimension::Linear(d) => {
            // `rotation` is the dimension-line angle, already in radians.
            let angle = d.rotation;
            let perp_x = -(angle.sin());
            let perp_y = angle.cos();
            // Each extension origin meets the dim line on its own ray, so a
            // shared offset does not tilt the line over non-level origins (#181).
            let dperp = d.definition_point.x * perp_x + d.definition_point.y * perp_y;
            // Extension lines: DIMEXO start gap from the point, DIMEXE overshoot
            // past the dim line, along the ray toward it. #181 / DIM-023.
            // DIMEDIT "Oblique": the ray is slanted by ext_line_rotation.
            let (es, ec) = d.ext_line_rotation.sin_cos();
            let edx = perp_x * ec - perp_y * es;
            let edy = perp_x * es + perp_y * ec;
            let perp = DVec3::new(perp_x, perp_y, 0.0);
            let ext = DVec3::new(edx, edy, 0.0);
            let (d1, s1) = ext_land(&d.first_point, perp, dperp, ext);
            let (d2, s2) = ext_land(&d.second_point, perp, dperp, ext);
            let (e1a, e1b) = ext_endpoints(d.first_point, d1, s1, edx, edy, &met);
            let (e2a, e2b) = ext_endpoints(d.second_point, d2, s2, edx, edy, &met);
            if !met.dimse1 {
                result.push(make_seg(&e1a, &e1b, &ext_c));
            }
            if !met.dimse2 {
                result.push(make_seg(&e2a, &e2b, &ext_c));
            }
            let ml = ((d2.x - d1.x).powi(2) + (d2.y - d1.y).powi(2)).sqrt().max(1e-12);
            let (ux, uy) = ((d2.x - d1.x) / ml, (d2.y - d1.y) / ml);
            push_dim_line(&mut result, d1, d2, ux, uy);
        }
        Dimension::Radius(d) => {
            let (center, point) = (d.angle_vertex, d.definition_point);
            result.push(make_seg(&center, &point, &dim_c));
            let len = ((center.x - point.x).powi(2) + (center.y - point.y).powi(2))
                .sqrt()
                .max(1e-12);
            result.extend(dim_terminator(
                point,
                (center.x - point.x) / len,
                (center.y - point.y) / len,
                &met.arrow1,
                &dim_c,
            ));
            // Leader from the arrow tip toward the text — to the text anchor when
            // leader_length is 0, else that far along the text direction (matches
            // the live radius render). DIM-RAD-LEADER.
            let anchor = dim_text_anchor(base, center, point);
            let ld = norm2(anchor.x - point.x, anchor.y - point.y, 1.0, 0.0);
            let leader = if d.leader_length.abs() > 1e-9 {
                v3(point.x + ld.0 * d.leader_length, point.y + ld.1 * d.leader_length, point.z)
            } else {
                anchor
            };
            result.push(make_seg(&point, &leader, &dim_c));
            result.extend(dim_center_mark(center, met.dimcen, len, &dim_c));
        }
        Dimension::Diameter(d) => {
            let (edge, far) = (d.angle_vertex, d.definition_point);
            let center = v3(
                (edge.x + far.x) * 0.5,
                (edge.y + far.y) * 0.5,
                (edge.z + far.z) * 0.5,
            );
            let len = ((edge.x - far.x).powi(2) + (edge.y - far.y).powi(2))
                .sqrt()
                .max(1e-12);
            let (ux, uy) = ((edge.x - far.x) / len, (edge.y - far.y) / len);
            let ticks = met.dimtsz > 1e-9;
            let extension = if ticks { met.dimdle } else { 0.0 };
            let edge_outer = v3(
                edge.x + ux * extension,
                edge.y + uy * extension,
                edge.z,
            );
            let far_outer = v3(
                far.x - ux * extension,
                far.y - uy * extension,
                far.z,
            );
            if !met.dimsd1 {
                result.push(make_seg(&edge_outer, &center, &dim_c));
            }
            if !met.dimsd2 {
                result.push(make_seg(&center, &far_outer, &dim_c));
            }
            let outside = !ticks && met.dimasz > 1e-6 && len < 2.0 * met.dimasz;
            if outside {
                result.extend(dim_terminator(edge, ux, uy, &met.arrow1, &dim_c));
                result.extend(dim_terminator(far, -ux, -uy, &met.arrow2, &dim_c));
                if !met.dimsoxd {
                    let stub = 2.0 * met.dimasz;
                    if !met.dimsd1 {
                        result.push(make_seg(
                            &edge,
                            &v3(edge.x + ux * stub, edge.y + uy * stub, edge.z),
                            &dim_c,
                        ));
                    }
                    if !met.dimsd2 {
                        result.push(make_seg(
                            &far,
                            &v3(far.x - ux * stub, far.y - uy * stub, far.z),
                            &dim_c,
                        ));
                    }
                }
            } else {
                result.extend(dim_terminator(edge, -ux, -uy, &met.arrow1, &dim_c));
                result.extend(dim_terminator(far, ux, uy, &met.arrow2, &dim_c));
            }
            let anchor = dim_text_anchor(base, center, edge);
            let distance_squared = |first: Vector3, second: Vector3| {
                (first.x - second.x).powi(2)
                    + (first.y - second.y).powi(2)
                    + (first.z - second.z).powi(2)
            };
            let (leader_tip, suppressed, fallback) = if distance_squared(anchor, edge)
                <= distance_squared(anchor, far)
            {
                (edge, met.dimsd1, (ux, uy))
            } else {
                (far, met.dimsd2, (-ux, -uy))
            };
            if !suppressed && d.leader_length.abs() > 1e-9 {
                let ld = norm2(
                    anchor.x - leader_tip.x,
                    anchor.y - leader_tip.y,
                    fallback.0,
                    fallback.1,
                );
                result.push(make_seg(
                    &leader_tip,
                    &v3(
                        leader_tip.x + ld.0 * d.leader_length.abs(),
                        leader_tip.y + ld.1 * d.leader_length.abs(),
                        leader_tip.z,
                    ),
                    &dim_c,
                ));
            }
            if !met.dimse1 {
                if let Some(points) = crate::scene::dimension_assoc::radial_extension_points(
                    doc,
                    base.common.handle,
                    met.dimexo,
                    met.dimexe,
                ) {
                    for pair in points.windows(2) {
                        result.push(make_seg(&pair[0], &pair[1], &ext_c));
                    }
                }
            }
            result.extend(dim_center_mark(center, met.dimcen, len * 0.5, &dim_c));
        }
        Dimension::Angular2Ln(d) => {
            result.extend(angular_block_segs(
                d.angle_vertex,
                d.first_point,
                d.second_point,
                d.dimension_arc,
                &met,
                &ext_c,
                &dim_c,
                None,
            ));
        }
        Dimension::Angular3Pt(d) => {
            result.extend(angular_block_segs(
                d.angle_vertex,
                d.first_point,
                d.second_point,
                d.definition_point,
                &met,
                &ext_c,
                &dim_c,
                None,
            ));
        }
        Dimension::Ordinate(d) => {
            if !met.dimse1 {
                let fixed_length = met.dimfxlon.then_some(met.dimfxl);
                let points = d.leader_polyline(met.dimasz * 2.0, met.dimexo, fixed_length);
                for pair in points.windows(2) {
                    if (pair[1] - pair[0]).length() > 1e-12 {
                        result.push(make_seg(&pair[0], &pair[1], &ext_c));
                    }
                }
            }
        }
        Dimension::Arc(d) => {
            let explicit_sweep = crate::entities::dimension::arc_dimension_angles(d)
                .map(|(start, end)| (start as f64, end as f64));
            result.extend(angular_block_segs(
                d.center_point,
                d.first_extension_point,
                d.second_extension_point,
                d.definition_point,
                &met,
                &ext_c,
                &dim_c,
                explicit_sweep,
            ));
            if d.has_leader {
                result.push(make_seg(
                    &d.first_leader_point,
                    &d.second_leader_point,
                    &dim_c,
                ));
            }
        }
        Dimension::LargeRadial(_) => {
            if let Some((geometry, origin)) =
                crate::entities::dimension::baked_large_radial_geometry(dim, doc)
            {
                let radial_ext_c = with_dim_linetype(ext_c.clone(), doc, met.dimltex1);
                let radial_dim_c = with_dim_linetype(dim_c.clone(), doc, met.dimltype);
                result.extend(dim_geom_entities(
                    &geometry,
                    origin,
                    &radial_ext_c,
                    &radial_dim_c,
                ));
            }
        }
    }

    let symbol_points =
        crate::entities::dimension::baked_arc_length_symbol_points(dim, doc, 1.0);
    if symbol_points.len() > 1 {
        let text_c = dim_common(&base.common, met.dimclrt, -2);
        for pair in symbol_points.windows(2) {
            result.push(make_seg(&pair[0], &pair[1], &text_c));
        }
    }

    // Measurement text is the live render's own Text/MText entity (value,
    // position, height, rotation, alignment, text style, MText handling all
    // shared), so the baked block matches the on-screen dimension and the label
    // doesn't shift when the file is saved and reopened. `None` = suppressed.
    if let Some(mut tent) = crate::entities::dimension::baked_dimension_text_entity(dim, doc, 1.0) {
        // Apply the text colour / lineweight (DIMCLRT) onto the entity.
        let tc = dim_common(&base.common, met.dimclrt, -2);
        tent.common_mut().color = tc.color;
        tent.common_mut().color_name = tc.color_name;
        tent.common_mut().color_book_handle = tc.color_book_handle;
        tent.common_mut().line_weight = tc.line_weight;
        result.push(tent);
    }
    // DIMINSPECT: the inspection frame around the measurement text (drawn in the
    // baked block, so EXPLODE and the live view both show it).
    if let Some(inspection) = crate::entities::dim_inspect::inspection(&base.common.extended_data) {
        if let Some(measure) =
            crate::entities::dimension::baked_dimension_text_entity(dim, doc, 1.0)
        {
            result.extend(inspection_frame_entities(&measure, &inspection, &dim_c));
        }
    }
    // A tolerance is a second measurement text, drawn at its own height and
    // exploded with the measurement, in the same text colour.
    for mut tolerance in crate::entities::dimension::baked_dimension_tolerance_entities(dim, doc, 1.0)
    {
        let tc = dim_common(&base.common, met.dimclrt, -2);
        tolerance.common_mut().color = tc.color;
        tolerance.common_mut().color_name = tc.color_name;
        tolerance.common_mut().color_book_handle = tc.color_book_handle;
        tolerance.common_mut().line_weight = tc.line_weight;
        result.push(tolerance);
    }

    result
}

// ── Dimension block baking (DWG/DXF interop) ────────────────────────────────

/// Mirror each dimension's authoritative geometric definition point into
/// `base.definition_point`, which is the field the DWG/DXF writer emits as
/// group 10. Edits (grips, properties, transforms) update the per-type struct
/// field but not `base`, so without this the saved group 10 goes stale and the
/// dimension's line / leader / origin jumps on reload (#181). Angular-2-line
/// keeps a distinct base point (the second line's point) and is left alone.
fn sync_dimension_base_points_and_collect_pending(doc: &mut CadDocument) -> Vec<Handle> {
    let existing_blocks: rustc_hash::FxHashSet<String> = doc
        .block_records
        .iter()
        .map(|record| record.name.to_ascii_lowercase())
        .collect();
    let dimensions: Vec<(Handle, Option<Vector3>, bool)> = doc
        .entities()
        .filter_map(|entity| {
            let EntityType::Dimension(dimension) = entity else {
                return None;
            };
            let definition_point = match dimension {
                Dimension::Linear(value) => Some(value.definition_point),
                Dimension::Aligned(value) => Some(value.definition_point),
                Dimension::Radius(value) => Some(value.definition_point),
                Dimension::Diameter(value) => Some(value.definition_point),
                Dimension::Ordinate(value) => Some(value.definition_point),
                Dimension::Angular3Pt(value) => Some(value.definition_point),
                Dimension::Arc(value) => Some(value.definition_point),
                Dimension::LargeRadial(value) => Some(value.definition_point),
                Dimension::Angular2Ln(_) => None,
            };
            let base = dimension.base();
            let needs_sync =
                definition_point.filter(|point| *point != base.definition_point);
            let block_missing = base.block_name.trim().is_empty()
                || !existing_blocks.contains(&base.block_name.to_ascii_lowercase());
            Some((base.common.handle, needs_sync, block_missing))
        })
        .collect();

    let mut pending = Vec::new();
    for (handle, definition_point, block_missing) in dimensions {
        if let Some(point) = definition_point {
            if let Some(EntityType::Dimension(dimension)) = doc.get_entity_mut(handle) {
                dimension.base_mut().definition_point = point;
            }
        }
        if block_missing {
            pending.push(handle);
        }
    }
    pending
}

/// Smallest free `*D<n>` anonymous block name in `doc`.
fn next_dimension_block_name(doc: &CadDocument, next: &mut u64) -> String {
    loop {
        let n = *next;
        *next = (*next).saturating_add(1);
        let cand = format!("*D{n}");
        if doc.block_records.get(&cand).is_none() {
            return cand;
        }
    }
}

/// The model-space annotation multiplier and scale object of the drawing, resolved
/// from the document alone: the header's current annotation scale over the unit
/// factor of the insertion units. This is the model branch of
/// `drawn_annotation_context`, for a save, which has no scene. The unit rule
/// mirrors `Scene::annotation_scale_unit_factor`; the bake test checks the two agree.
fn document_annotation_context(doc: &CadDocument) -> (f32, Option<Handle>) {
    let handle =
        crate::scene::annotative::scale_handle_by_name(doc, &doc.header.current_annotation_scale);
    let Some(codec::objects::ObjectType::Scale(scale)) =
        handle.and_then(|handle| doc.objects.get(&handle))
    else {
        return (1.0, None);
    };
    let insertion_units = doc.header.insertion_units;
    let imperial = match insertion_units {
        1..=3 | 8..=10 | 21..=24 => Some(true),
        4..=7 | 11..=20 => Some(false),
        0 if doc.header.measurement == 1 => Some(false),
        _ => None,
    };
    let paper_unit = if imperial == Some(true) { 1 } else { 4 };
    let unit =
        crate::modules::draw::units::conversion_factor(insertion_units, paper_unit).unwrap_or(1.0);
    ((scale.inverse_factor() / unit) as f32, handle)
}

/// Build missing anonymous dimension geometry blocks before writing.
pub fn bake_dimension_blocks(doc: &mut CadDocument) {
    // Keep group-10 in step and find missing blocks in one entity pass. Existing
    // `*D` blocks are the save cache: only invalidated/new dimensions enter the
    // relatively expensive geometry generation below.
    let pending = sync_dimension_base_points_and_collect_pending(doc);
    let dimensions: Vec<(Handle, Dimension)> = pending
        .into_iter()
        .filter_map(|handle| match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => Some((handle, d.clone())),
            _ => None,
        })
        .collect();

    // A DIMSCALE 0 annotative dimension is baked at the size the model draws it.
    let (anno, anno_handle) = document_annotation_context(doc);
    use crate::par::prelude::*;
    let doc_ref: &CadDocument = doc;
    let generated: Vec<(Handle, Vec<EntityType>)> = dimensions
        .par_iter()
        .map(|(handle, dim)| (*handle, explode_dimension(dim, doc_ref, anno, anno_handle)))
        .collect();

    let mut next_block_number = 0u64;
    for (handle, subs) in generated {
        if subs.is_empty() {
            continue;
        }

        let name = next_dimension_block_name(doc, &mut next_block_number);
        // Reserve three consecutive handles for the record / block / endblk.
        // Allocating the three handles advances the document's counter past
        // them, so the NULL-handle sub-entities added afterwards get fresh
        // handles without colliding.
        let br_handle = doc.allocate_handle();
        let block_handle = doc.allocate_handle();
        let end_handle = doc.allocate_handle();

        let mut br = BlockRecord::new(&name);
        br.handle = br_handle;
        br.block_entity_handle = block_handle;
        br.block_end_handle = end_handle;
        br.flags.anonymous = true;
        if doc.block_records.add(br).is_err() {
            continue;
        }

        let mut block = Block::new(&name, Vector3::new(0.0, 0.0, 0.0));
        block.common.handle = block_handle;
        block.common.owner_handle = br_handle;
        let _ = doc.add_entity(EntityType::Block(block));

        let mut block_end = BlockEnd::new();
        block_end.common.handle = end_handle;
        block_end.common.owner_handle = br_handle;
        let _ = doc.add_entity(EntityType::BlockEnd(block_end));

        for mut sub in subs {
            sub.common_mut().handle = Handle::NULL;
            sub.common_mut().owner_handle = br_handle;
            // The geometry of a dimension block is plain: it does not share the
            // dimension's extension dictionary or its association reactors (AutoCAD
            // reports a dictionary that does not own the entity and repairs nothing).
            sub.common_mut().xdictionary_handle = None;
            sub.common_mut().reactors.clear();
            let _ = doc.add_entity(sub);
        }

        if let Some(EntityType::Dimension(d)) = doc.get_entity_mut(handle) {
            d.base_mut().block_name = name;
            // Baked geometry uses absolute coordinates.
            d.base_mut().insertion_point = Vector3::new(0.0, 0.0, 0.0);
        }
    }
}

/// Whether a dimension's block name is the anonymous `*D…` block that holds its
/// baked graphics (as opposed to a hand-referenced named block).
pub(crate) fn is_anonymous_dimension_block(name: &str) -> bool {
    name.starts_with("*D") || name.starts_with("*d")
}

/// Drop baked dimension geometry so the next save regenerates it.
pub fn invalidate_dim_block(doc: &mut CadDocument, handle: Handle) {
    let bn = match doc.get_entity(handle) {
        Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
        _ => return,
    };
    if bn.trim().is_empty() {
        return;
    }
    // Dimension graphics live in an anonymous "*D…" block, unique to the one
    // dimension, so it is safe to delete along with its sub-entities. Guard on
    // the anonymous prefix so a hand-referenced named block is never removed.
    if is_anonymous_dimension_block(&bn) {
        doc.remove_block_definition(&bn);
    }
    if let Some(EntityType::Dimension(d)) = doc.get_entity_mut(handle) {
        d.base_mut().block_name.clear();
    }
}

// ── Command stub (kept for future interactive selection mode) ───────────────

pub struct ExplodeCommand;

impl ExplodeCommand {
    #[allow(dead_code)]
    pub fn new() -> Self {
        Self
    }
}

impl CadCommand for ExplodeCommand {
    fn name(&self) -> &'static str {
        "EXPLODE"
    }
    fn prompt(&self) -> String {
        t!("EXPLODE  Select objects to explode:").into_owned()
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::DimensionLinear;

    /// E1-018: EXPLODE of an INSERT scaled 2 in X and 1 in Y turns a circle of
    /// radius 5 into an ellipse with major radius 10 and minor 5, and an arc of the
    /// same radius into an elliptical arc with the same axes.
    #[test]
    fn explode_under_uneven_scale_turns_a_circle_and_an_arc_into_ellipses() {
        let mut doc = CadDocument::new();
        let definition = doc.allocate_handle();
        let mut record = codec::tables::BlockRecord::new("E1018");
        record.handle = definition;
        doc.block_records.add(record).expect("block added");
        let mut circle = codec::entities::Circle::new();
        circle.radius = 5.0;
        circle.common.owner_handle = definition;
        doc.add_entity(EntityType::Circle(circle)).unwrap();
        let mut arc = codec::entities::Arc::new();
        arc.radius = 5.0;
        arc.start_angle = 0.0;
        arc.end_angle = std::f64::consts::FRAC_PI_2;
        arc.common.owner_handle = definition;
        doc.add_entity(EntityType::Arc(arc)).unwrap();

        let insert = codec::entities::Insert::new("E1018", Vector3::new(100.0, 0.0, 0.0))
            .with_scale(2.0, 1.0, 1.0);
        let pieces = explode_entity(&EntityType::Insert(insert), &doc);

        let ellipses: Vec<&codec::entities::Ellipse> = pieces
            .iter()
            .filter_map(|piece| match piece {
                EntityType::Ellipse(ellipse) => Some(ellipse),
                _ => None,
            })
            .collect();
        assert_eq!(pieces.len(), 2, "the circle and the arc both explode");
        assert_eq!(ellipses.len(), 2, "both become ellipses, not circles or arcs");
        for ellipse in ellipses {
            assert!(
                (ellipse.major_axis.length() - 10.0).abs() < 1e-9,
                "major axis"
            );
            assert!(
                (ellipse.minor_axis_ratio - 0.5).abs() < 1e-9,
                "minor axis ratio"
            );
        }
    }

    /// The longest edge of the first arrowhead an explosion writes, a SOLID.
    fn arrowhead_extent(pieces: &[EntityType]) -> f64 {
        let Some(EntityType::Solid(solid)) =
            pieces.iter().find(|piece| matches!(piece, EntityType::Solid(_)))
        else {
            panic!("the arrowhead explodes to a SOLID");
        };
        let corners = [&solid.first_corner, &solid.second_corner, &solid.third_corner, &solid.fourth_corner];
        let mut longest = 0.0f64;
        for a in corners {
            for b in corners {
                longest = longest.max(((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt());
            }
        }
        longest
    }

    /// DIMSCALE 0 takes the annotation multiplier the renderer resolves for the
    /// dimension: an annotative dimension explodes its arrows at that multiplier
    /// times DIMASZ, and one that is not annotative ignores it (KN1-013).
    #[test]
    fn explode_of_dimscale_zero_follows_the_renderer_annotation_multiplier() {
        let mut doc = CadDocument::new();
        for (name, annotative) in [("ANNO", true), ("PLAIN", false)] {
            let mut style = codec::tables::DimStyle::new(name);
            style.dimscale = 0.0;
            style.dimasz = 2.5;
            style.annotative = annotative;
            doc.dim_styles.add(style).expect("style added");
        }
        let dimension = |style_name: &str| {
            let mut d = DimensionLinear::new(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(10.0, 0.0, 0.0),
            );
            d.definition_point = Vector3::new(0.0, 5.0, 0.0);
            d.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
            d.base.style_name = style_name.to_string();
            if style_name == "ANNO" {
                // The object is annotative itself, as AutoCAD writes it; its style
                // alone does not make it so.
                let mut marker = codec::xdata::ExtendedDataRecord::new("AcadAnnotative");
                marker.values.push(codec::xdata::XDataValue::Integer16(1));
                d.base.common.extended_data.add_record(marker);
            }
            EntityType::Dimension(Dimension::Linear(d))
        };
        let extent = |entity: &EntityType, anno: f32| {
            arrowhead_extent(&explode_entity_at(entity, &doc, anno, None))
        };

        let annotative = dimension("ANNO");
        let at_one = extent(&annotative, 1.0);
        let at_two = extent(&annotative, 2.0);
        assert!(at_one > 0.0, "the arrowhead has a size");
        assert!((at_two / at_one - 2.0).abs() < 1e-9, "annotative: {at_one} at 1, {at_two} at 2");

        let plain = dimension("PLAIN");
        assert!(
            (extent(&plain, 2.0) - extent(&plain, 1.0)).abs() < 1e-9,
            "a dimension that is not annotative ignores the multiplier"
        );
    }

    #[test]
    fn minsert_too_large_to_materialize_is_left_intact() {
        let mut doc = CadDocument::new();
        let mut block = codec::tables::BlockRecord::new("B1");
        block.handle = doc.allocate_handle();
        doc.block_records.add(block).unwrap();
        let mut insert = codec::entities::Insert::new("B1", Vector3::new(0.0, 0.0, 0.0));
        insert.row_count = u16::MAX;
        insert.column_count = u16::MAX;
        assert!(explode_entity(&EntityType::Insert(insert), &doc).is_empty());
    }

    #[test]
    fn unexplodable_block_is_not_exploded() {
        let mut doc = CadDocument::new();
        let mut block = codec::tables::BlockRecord::new("NO_EXPLODE");
        block.handle = doc.allocate_handle();
        block.explodable = false;
        doc.block_records.add(block).unwrap();

        let insert = codec::entities::Insert::new("NO_EXPLODE", Vector3::new(0.0, 0.0, 0.0));
        assert!(explode_entity(&EntityType::Insert(insert), &doc).is_empty());
    }

    /// M2-001: EXPLODE of an INSERT keeps the block's attribute definitions,
    /// placed by the INSERT, and writes no text for the reference's attribute values.
    #[test]
    fn explode_insert_keeps_attdefs_and_drops_attribute_values() {
        let mut doc = CadDocument::new();
        let mut block = codec::tables::BlockRecord::new("TB");
        block.handle = doc.allocate_handle();
        let definition = block.handle;
        doc.block_records.add(block).unwrap();
        let mut line = codec::entities::Line::new();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(4.0, 0.0, 0.0);
        line.common.owner_handle = definition;
        doc.add_entity(EntityType::Line(line)).unwrap();
        let mut attdef = codec::entities::AttributeDefinition::new(
            "TAG1".into(),
            "Tag one?".into(),
            "DWG-0".into(),
        );
        attdef.insertion_point = Vector3::new(1.0, 1.0, 0.0);
        attdef.alignment_point = Vector3::new(1.0, 1.0, 0.0);
        attdef.height = 2.0;
        attdef.common.owner_handle = definition;
        doc.add_entity(EntityType::AttributeDefinition(attdef)).unwrap();

        let mut insert = codec::entities::Insert::new("TB", Vector3::new(100.0, 0.0, 0.0));
        insert.attributes.push(codec::entities::AttributeEntity::new(
            "TAG1".into(),
            "DWG-7".into(),
        ));
        let pieces = explode_entity(&EntityType::Insert(insert), &doc);

        assert!(pieces.iter().any(|p| matches!(p, EntityType::Line(_))));
        assert!(!pieces.iter().any(|p| matches!(p, EntityType::Text(_))));
        let attdefs: Vec<_> = pieces
            .iter()
            .filter_map(|p| match p {
                EntityType::AttributeDefinition(a) => Some(a),
                _ => None,
            })
            .collect();
        assert_eq!(attdefs.len(), 1, "the block's ATTDEF comes back");
        assert_eq!(attdefs[0].tag, "TAG1");
        assert_eq!(attdefs[0].default_value, "DWG-0");
        assert_eq!(attdefs[0].insertion_point, Vector3::new(101.0, 1.0, 0.0));
    }

    /// M2-020: EXPLODE takes a LEADER, a MULTILEADER with MTEXT content and a TABLE
    /// through the same codec decomposition, so each gives its pieces (the leader
    /// arrow, the multileader text, the table cell text) and nothing is refused.
    #[test]
    fn leader_multileader_and_table_explode_with_their_content() {
        let doc = CadDocument::new();
        let mut leader = codec::entities::Leader::new();
        leader.normal = Vector3::new(0.0, 0.0, 1.0);
        leader.arrow_enabled = true;
        leader.arrow_size = 3.0;
        leader.vertices = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 5.0, 0.0),
            Vector3::new(10.0, 5.0, 0.0),
        ];
        // The legacy LEADER gives its arrowhead as a SOLID and its line as one LWPOLYLINE.
        let pieces = explode_entity(&EntityType::Leader(leader.clone()), &doc);
        assert!(pieces.iter().any(|p| matches!(p, EntityType::Solid(_))), "the arrowhead");
        assert!(
            pieces.iter().any(|p| matches!(p, EntityType::LwPolyline(_))),
            "the leader line"
        );
        // A leader with its arrow off gives its line alone.
        leader.arrow_enabled = false;
        let pieces = explode_entity(&EntityType::Leader(leader), &doc);
        assert!(!pieces.iter().any(|p| matches!(p, EntityType::Solid(_))));
        assert_eq!(pieces.len(), 1);

        let mut ml = codec::entities::MultiLeader::new();
        ml.context.has_text_contents = true;
        ml.context.text_string = "NOTE".into();
        ml.context.text_location = Vector3::new(20.0, 10.0, 0.0);
        ml.context.text_normal = Vector3::new(0.0, 0.0, 1.0);
        let pieces = explode_entity(&EntityType::MultiLeader(Box::new(ml)), &doc);
        assert!(
            matches!(pieces.last(), Some(EntityType::MText(t)) if t.value == "NOTE"),
            "the multileader text becomes MTEXT"
        );

        let table = codec::entities::table::TableBuilder::new(2, 2)
            .row_height(5.0)
            .column_width(10.0)
            .cell_text(0, 0, "A")
            .build();
        let pieces = explode_entity(&EntityType::Table(Box::new(table)), &doc);
        let lines = pieces.iter().filter(|p| matches!(p, EntityType::Line(_))).count();
        assert_eq!(lines, 6, "three rules each way");
        assert!(pieces.iter().any(|p| matches!(p, EntityType::MText(t) if t.value == "A")));
    }

    /// A dimension created without a geometry block gets a real `*D` block on
    /// bake, its `block_name` resolves to that block, and a second bake is a
    /// no-op (already has a valid block).
    #[test]
    fn bakes_block_for_blockless_dimension_and_is_idempotent() {
        let mut doc = CadDocument::new();

        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        d.definition_point = Vector3::new(0.0, 5.0, 0.0);
        d.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
        // block_name is left empty — exactly what OCS-created dimensions carry.
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();

        bake_dimension_blocks(&mut doc);

        let block_name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        assert!(!block_name.trim().is_empty(), "block_name should be set");
        assert!(
            doc.block_records.get(&block_name).is_some(),
            "baked block must exist in the block table"
        );

        // Second pass must not create another block for the same dimension.
        let before = doc.block_records.len();
        bake_dimension_blocks(&mut doc);
        assert_eq!(
            doc.block_records.len(),
            before,
            "a dimension that already owns a block must not be re-baked"
        );
    }

    /// Baking a blockless dimension resets its group-12 insertion point to the
    /// origin. OCS's commands seed it with the text anchor; left non-zero, a
    /// reader that positions the absolute-WCS block by that point draws the
    /// dimension shifted. Regression test for #181.
    #[test]
    fn bake_zeroes_insertion_point() {
        let mut doc = CadDocument::new();

        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        d.definition_point = Vector3::new(0.0, 5.0, 0.0);
        d.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
        // Exactly what OCS-created dimensions carry: insertion == text anchor.
        d.base.insertion_point = d.base.text_middle_point;
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();

        bake_dimension_blocks(&mut doc);

        let ins = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().insertion_point,
            _ => panic!("dimension missing"),
        };
        assert_eq!(
            ins,
            Vector3::new(0.0, 0.0, 0.0),
            "baked dimension must carry a zero insertion point (#181)"
        );
    }

    /// Invalidating a baked dimension removes its `*D` block record AND the
    /// sub-entities it owned (no orphans), and clears `block_name` so the next
    /// save re-bakes a fresh block. Guards the stale-export fix for #181.
    #[test]
    fn invalidate_removes_block_and_leaves_no_orphan() {
        let mut doc = CadDocument::new();

        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        d.definition_point = Vector3::new(0.0, 5.0, 0.0);
        d.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();

        bake_dimension_blocks(&mut doc);
        let block_name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        assert!(!block_name.trim().is_empty());
        let owned: Vec<Handle> = doc
            .block_records
            .get(&block_name)
            .unwrap()
            .entity_handles
            .clone();
        assert!(!owned.is_empty(), "baked block should own sub-entities");

        invalidate_dim_block(&mut doc, handle);

        // block_name cleared → the dimension is pending again.
        match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => {
                assert!(d.base().block_name.trim().is_empty(), "block_name must be cleared");
            }
            _ => panic!("dimension missing"),
        }
        // Block record gone.
        assert!(
            doc.block_records.get(&block_name).is_none(),
            "stale block record must be removed"
        );
        // No orphaned sub-entities left behind.
        for h in owned {
            assert!(
                doc.get_entity(h).is_none(),
                "sub-entity {h:?} of the dropped block leaked"
            );
        }

        // A fresh bake re-creates a block, so the round-trip stays valid.
        bake_dimension_blocks(&mut doc);
        let rebaked = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        assert!(!rebaked.trim().is_empty(), "re-bake must assign a new block");
    }

    // Collect the line segments baked into the dimension's `*D` block.
    fn baked_segments(doc: &CadDocument, block_name: &str) -> Vec<(Vector3, Vector3)> {
        let rec = doc.block_records.get(block_name).expect("block record");
        doc.entities()
            .filter_map(|e| match e {
                EntityType::Line(l) if l.common.owner_handle == rec.handle => {
                    Some((l.start, l.end))
                }
                _ => None,
            })
            .collect()
    }

    // A horizontal (rotation = 0) linear dimension whose two measured points sit
    // at *different* heights must still bake a level dimension line — both
    // extension origins project onto the same line. Regression test for #181,
    // where a shared offset tilted the dimension line.
    #[test]
    fn linear_dim_line_stays_level_over_sloped_points() {
        let mut doc = CadDocument::new();
        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 5.0, 0.0));
        d.rotation = 0.0;
        d.definition_point = Vector3::new(0.0, 8.0, 0.0);
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();
        bake_dimension_blocks(&mut doc);
        let name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        // The dimension line is the segment spanning both x extents; it must be
        // horizontal at the definition-point level (y = 8).
        let dim_line = baked_segments(&doc, &name)
            .into_iter()
            .find(|(a, b)| (a.x - 0.0).abs() < 1e-6 && (b.x - 10.0).abs() < 1e-6)
            .expect("dimension line segment");
        assert!(
            (dim_line.0.y - 8.0).abs() < 1e-6 && (dim_line.1.y - 8.0).abs() < 1e-6,
            "dimension line must be level at y=8, got {:?}",
            dim_line
        );
    }

    // A linear dimension bakes closed FILLED arrowheads (SOLID entities), not
    // generic open strokes — so a saved+reloaded dim keeps the style's arrow
    // type. (Default style: DIMTSZ=0 -> arrows, two of them.)
    #[test]
    fn linear_dim_bakes_filled_arrowheads() {
        let mut doc = CadDocument::new();
        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        d.definition_point = Vector3::new(0.0, 5.0, 0.0);
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();
        bake_dimension_blocks(&mut doc);
        let name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        let rec = doc.block_records.get(&name).expect("block");
        let solids = doc
            .entities()
            .filter(|e| matches!(e, EntityType::Solid(s) if s.common.owner_handle == rec.handle))
            .count();
        assert_eq!(solids, 2, "expected 2 filled (SOLID) arrowheads, got {solids}");
    }

    /// The line segments EXPLODE turns the dimension into.
    fn exploded_segments(dim: &Dimension, doc: &CadDocument) -> Vec<(DVec3, DVec3)> {
        let point = |v: Vector3| DVec3::new(v.x, v.y, v.z);
        explode_dimension(dim, doc, 1.0, None)
            .into_iter()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => Some((point(line.start), point(line.end))),
                _ => None,
            })
            .collect()
    }

    /// EXPLODE of a linear dimension in a working plane off world Z leaves
    /// its lines in that plane. Turned 90° about X, the dimension has to
    /// explode into the same lines turned with it; its offset, now along Z,
    /// used to be read in world XY only.
    #[test]
    fn exploding_a_linear_dimension_off_world_z_keeps_its_plane() {
        use crate::command::EntityTransform;
        let doc = CadDocument::new();
        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        d.definition_point = Vector3::new(0.0, 5.0, 0.0);
        let flat = Dimension::Linear(d);
        let turn = glam::DQuat::from_axis_angle(DVec3::X, std::f64::consts::FRAC_PI_2);
        let expected: Vec<(DVec3, DVec3)> = exploded_segments(&flat, &doc)
            .into_iter()
            .map(|(a, b)| (turn * a, turn * b))
            .collect();
        assert!(!expected.is_empty(), "the dimension explodes into no lines");

        let mut turned = EntityType::Dimension(flat);
        crate::scene::view::dispatch::apply_transform(
            &mut turned,
            &EntityTransform::Rotate {
                center: DVec3::ZERO,
                axis: DVec3::X,
                angle_rad: std::f64::consts::FRAC_PI_2,
            },
        );
        let EntityType::Dimension(turned) = turned else {
            panic!("dimension expected");
        };
        let lines = exploded_segments(&turned, &doc);
        assert_eq!(lines.len(), expected.len(), "line count");
        for (index, (got, want)) in lines.iter().zip(&expected).enumerate() {
            assert!(
                got.0.abs_diff_eq(want.0, 1e-9) && got.1.abs_diff_eq(want.1, 1e-9),
                "line {index}: expected {want:?}, got {got:?}"
            );
        }
    }

    // An angular dimension must bake its swept ARC (not just two rays), else a
    // saved+reloaded angular dim collapses to a V. The block should carry the
    // two extension lines plus many arc chords.
    #[test]
    fn angular_dim_bakes_an_arc() {
        use codec::entities::DimensionAngular3Pt;
        let mut doc = CadDocument::new();
        let mut d = DimensionAngular3Pt::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
            Vector3::new(0.0, 10.0, 0.0),
        );
        d.definition_point = Vector3::new(5.0, 5.0, 0.0); // arc location
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Angular3Pt(d)))
            .unwrap();
        bake_dimension_blocks(&mut doc);
        let name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        let rec = doc.block_records.get(&name).expect("block");
        let lines = doc
            .entities()
            .filter(|e| matches!(e, EntityType::Line(l) if l.common.owner_handle == rec.handle))
            .count();
        assert!(lines > 5, "angular bake must include arc chords, got {lines} lines");
    }

    // Diameter endpoints stay equidistant from the circle center.
    #[test]
    fn diameter_dim_bakes_through_center() {
        use codec::entities::DimensionDiameter;
        let mut doc = CadDocument::new();
        let center = Vector3::new(3.0, 4.0, 0.0);
        let edge = Vector3::new(8.0, 4.0, 0.0); // radius 5 along +x
        let far = Vector3::new(-2.0, 4.0, 0.0);
        let mut d = DimensionDiameter::new(edge, far);
        d.base.text_middle_point = Vector3::new(3.0, 9.0, 0.0);
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Diameter(d)))
            .unwrap();
        bake_dimension_blocks(&mut doc);
        let name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        // Each suppressible half must join an endpoint to the circle centre.
        let segments = baked_segments(&doc, &name);
        let connects = |expected: Vector3| {
            segments.iter().any(|(a, b)| {
                let near = |p: &Vector3, q: &Vector3| {
                    (p.x - q.x).abs() < 1e-6
                        && (p.y - q.y).abs() < 1e-6
                        && (p.z - q.z).abs() < 1e-6
                };
                (near(a, &expected) && near(b, &center))
                    || (near(b, &expected) && near(a, &center))
            })
        };
        assert!(connects(edge), "near diameter half missing");
        assert!(connects(far), "far diameter half missing");
    }

    // A rotated linear dimension uses `rotation` directly (radians). Before the
    // fix `to_radians()` shrank a 90° dim to ~1.57°, baking a nearly-horizontal
    // line instead of a vertical one.
    #[test]
    fn rotated_linear_dim_bakes_at_its_angle() {
        let mut doc = CadDocument::new();
        let mut d = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(0.0, 10.0, 0.0));
        d.rotation = std::f64::consts::FRAC_PI_2; // 90°, vertical dimension line
        d.definition_point = Vector3::new(8.0, 0.0, 0.0);
        let handle = doc
            .add_entity(EntityType::Dimension(Dimension::Linear(d)))
            .unwrap();
        bake_dimension_blocks(&mut doc);
        let name = match doc.get_entity(handle) {
            Some(EntityType::Dimension(d)) => d.base().block_name.clone(),
            _ => panic!("dimension missing"),
        };
        // Dimension line spans both y extents and must be vertical at x = 8.
        let dim_line = baked_segments(&doc, &name)
            .into_iter()
            .find(|(a, b)| (a.y - 0.0).abs() < 1e-6 && (b.y - 10.0).abs() < 1e-6)
            .expect("dimension line segment");
        assert!(
            (dim_line.0.x - 8.0).abs() < 1e-6 && (dim_line.1.x - 8.0).abs() < 1e-6,
            "dimension line must be vertical at x=8, got {:?}",
            dim_line
        );
    }

    // EXPLODE replaces the polyline with fresh Line/Arc entities; each piece
    // must carry the source thickness instead of resetting to 0 (#916).
    #[test]
    fn explode_keeps_lwpolyline_thickness() {
        use codec::entities::LwVertex;
        use codec::types::Vector2;

        let mut pl = LwPolyline::new();
        // One straight span + one bulged span, so the result holds a Line and
        // an Arc and both paths through the rebuild are covered.
        let mut v1 = LwVertex::new(Vector2::new(0.0, 0.0));
        v1.bulge = 1.0; // semicircle to the next vertex
        pl.vertices = vec![
            v1,
            LwVertex::new(Vector2::new(10.0, 0.0)),
            LwVertex::new(Vector2::new(20.0, 0.0)),
        ];
        pl.thickness = 4.0;

        let pieces = explode_polyline_segments(&EntityType::LwPolyline(pl));
        assert!(pieces.len() >= 2, "expected a line and an arc piece");
        for piece in &pieces {
            match piece {
                EntityType::Line(l) => assert!(
                    (l.thickness - 4.0).abs() < 1e-12,
                    "exploded line must keep thickness, got {}",
                    l.thickness
                ),
                EntityType::Arc(a) => assert!(
                    (a.thickness - 4.0).abs() < 1e-12,
                    "exploded arc must keep thickness, got {}",
                    a.thickness
                ),
                other => panic!("unexpected piece type: {other:?}"),
            }
        }
    }

    /// EXPLODE of a spline-fit polyline gives pieces whose ends are the points the
    /// polyline draws. Its frame control points (not on the curve) are not ends.
    #[test]
    fn spline_fit_polyline_explodes_along_the_drawn_curve_not_its_frame() {
        use crate::modules::draw::modify::pedit::{apply_pedit, PeditOp};
        use codec::entities::Vertex2D;

        let mut pl = Polyline2D::new();
        pl.vertices = [(0.0, 0.0), (100.0, 0.0), (120.0, 80.0), (40.0, 120.0)]
            .iter()
            .map(|&(x, y)| Vertex2D::new(Vector3::new(x, y, 0.0)))
            .collect();
        let mut entity = EntityType::Polyline2D(pl);
        assert!(apply_pedit(
            &mut entity,
            &PeditOp::Spline {
                spline_type: 6,
                segments: 8,
            },
        ));
        let EntityType::Polyline2D(fitted) = &entity else {
            panic!("the spline-fit polyline is still a heavy polyline");
        };
        let drawn: Vec<[f64; 2]> = crate::entities::polyline::drawn_vertices2d(fitted)
            .expect("a spline-fit polyline has fit data")
            .iter()
            .map(|v| [v.location.x, v.location.y])
            .collect();
        assert!(fitted.vertices.len() > drawn.len(), "the frame is kept beside the fit");

        let pieces = explode_entity(&entity, &CadDocument::new());
        assert!(pieces.len() >= 2, "the polyline explodes to pieces");
        for piece in &pieces {
            let EntityType::Line(line) = piece else {
                panic!("a spline-fit polyline with no bulges explodes to lines");
            };
            for end in [line.start, line.end] {
                assert!(
                    drawn
                        .iter()
                        .any(|p| (p[0] - end.x).abs() <= 1e-9 && (p[1] - end.y).abs() <= 1e-9),
                    "piece end ({}, {}) is not a drawn point of the curve",
                    end.x,
                    end.y
                );
            }
        }
    }

    /// EXPLODE of a multiline gives the lines its style draws: its elements at their
    /// offsets, in the element colour, and no spine when the style has no element
    /// at offset zero.
    #[test]
    fn mline_explode_follows_its_style_elements() {
        use codec::objects::{MLineStyle, MLineStyleElement, ObjectType};
        use codec::types::Color;
        let mut doc = CadDocument::new();
        let mut style = MLineStyle::new("TYREX_TWO");
        let mut outer = MLineStyleElement::new(0.25);
        outer.color = Color::Index(1);
        style.add_element(outer);
        style.add_element(MLineStyleElement::new(-0.25));
        let style_handle = doc.allocate_handle();
        style.handle = style_handle;
        doc.objects.insert(style_handle, ObjectType::MLineStyle(style));
        let mut ml = MLine::from_points(&[
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ]);
        ml.style_name = "TYREX_TWO".to_string();
        ml.scale_factor = 1.0;

        let expected = crate::entities::mline::mline_lines(&ml, &doc);
        let pieces = explode_entity(&EntityType::MLine(ml), &doc);
        assert_eq!(pieces.len(), expected.len(), "one piece per line the multiline draws");
        let outer_line = pieces
            .iter()
            .find_map(|piece| match piece {
                EntityType::Line(line)
                    if (line.start.y - 0.25).abs() <= 1e-9 && (line.end.y - 0.25).abs() <= 1e-9 =>
                {
                    Some(line)
                }
                _ => None,
            })
            .expect("the +0.25 element is a line at that offset");
        assert_eq!(outer_line.common.color, Color::Index(1), "the element colour is kept");
        let spine = pieces.iter().any(|piece| {
            matches!(piece, EntityType::Line(line)
                if line.start.y.abs() <= 1e-9 && line.end.y.abs() <= 1e-9
                    && (line.end.x - line.start.x).abs() > 1.0)
        });
        assert!(!spine, "no spine: the style has no element at offset zero");
    }

    #[test]
    fn explode_keeps_polyline2d_extrusion() {
        use codec::entities::Vertex2D;

        let mut pl = Polyline2D::new();
        pl.vertices = vec![
            Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)),
            Vertex2D::new(Vector3::new(10.0, 0.0, 0.0)),
        ];
        pl.elevation = 2.0;
        pl.thickness = -4.0;
        pl.normal = Vector3::new(1.0, 0.0, 0.0);

        let pieces = explode_polyline_segments(&EntityType::Polyline2D(pl));
        let Some(EntityType::Line(line)) = pieces.first() else {
            panic!("expected one line");
        };
        assert_eq!(pieces.len(), 1);
        assert_eq!(line.normal, Vector3::new(1.0, 0.0, 0.0));
        assert!((line.thickness + 4.0).abs() < 1e-12);
        assert!((line.start.x - 2.0).abs() < 1e-12);
        assert!((line.end.x - 2.0).abs() < 1e-12);
    }

    // RED (TDD): a real DIMLINEAR must survive save -> reload with its baked
    // *D geometry intact and a clean handle graph (no duplicates, no dangling
    // owners). Headless codec round-trip, no GUI needed.
    /// E2-002: a large radial dimension far from the origin explodes to the same
    /// lines as one at the origin, moved by its origin, to f64 precision.
    #[test]
    fn large_radial_explode_keeps_its_lines_at_utm_scale() {
        use codec::entities::DimensionLargeRadial;
        let radial_at = |off: Vector3| {
            let shift = |p: Vector3| Vector3::new(p.x + off.x, p.y + off.y, p.z + off.z);
            let mut radial = DimensionLargeRadial::default();
            radial.definition_point = shift(Vector3::new(0.0, 0.0, 0.0));
            radial.chord_point = shift(Vector3::new(10.0, 0.0, 0.0));
            radial.jog_point = shift(Vector3::new(14.0, 8.0, 0.0));
            radial.override_center = shift(Vector3::new(0.0, 0.0, 0.0));
            radial.base.text_middle_point = shift(Vector3::new(12.0, 4.0, 0.0));
            radial.base.insertion_point = shift(Vector3::new(12.0, 4.0, 0.0));
            EntityType::Dimension(Dimension::LargeRadial(radial))
        };
        let doc = CadDocument::new();
        let line_ends = |entities: &[EntityType]| -> Vec<[(f64, f64); 2]> {
            entities
                .iter()
                .filter_map(|entity| match entity {
                    EntityType::Line(line) => {
                        Some([(line.start.x, line.start.y), (line.end.x, line.end.y)])
                    }
                    _ => None,
                })
                .collect()
        };
        let near = line_ends(&explode_entity(
            &radial_at(Vector3::new(0.0, 0.0, 0.0)),
            &doc,
        ));
        let off = Vector3::new(4_000_000.125, 500_000.375, 0.0);
        let far = line_ends(&explode_entity(&radial_at(off), &doc));
        assert!(!near.is_empty(), "the radial dimension explodes to lines");
        assert_eq!(far.len(), near.len());
        let same =
            |a: (f64, f64), b: (f64, f64)| (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6;
        for line in &near {
            let moved = [
                (line[0].0 + off.x, line[0].1 + off.y),
                (line[1].0 + off.x, line[1].1 + off.y),
            ];
            assert!(
                far.iter()
                    .any(|f| (same(f[0], moved[0]) && same(f[1], moved[1]))
                        || (same(f[0], moved[1]) && same(f[1], moved[0]))),
                "no line at {moved:?}; far lines {far:?}"
            );
        }
    }

    #[test]
    fn dimlinear_survives_save_reload_with_baked_geometry() {
        let mut failures = Vec::new();
        for ext in ["dxf", "dwg"] {
            let mut doc = CadDocument::new();
            let mut d =
                DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
            d.definition_point = Vector3::new(0.0, 5.0, 0.0);
            d.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
            doc.add_entity(EntityType::Dimension(Dimension::Linear(d)))
                .unwrap();

            let path = std::env::temp_dir().join(format!(
                "ocs_dim_rt_{}.{ext}",
                std::process::id()
            ));
            crate::io::save_as_version(&doc, &path, codec::DxfVersion::AC1032)
                .expect("save");
            let loaded = crate::io::load_file(&path).expect("load");
            let _ = std::fs::remove_file(&path);

            let mut seen = std::collections::HashSet::new();
            for e in loaded.entities() {
                if !seen.insert(e.common().handle) {
                    failures.push(format!(
                        "{ext}: duplicate handle {:?}",
                        e.common().handle
                    ));
                }
            }
            let dims: Vec<_> = loaded
                .entities()
                .filter_map(|e| match e {
                    EntityType::Dimension(d) => Some(d.clone()),
                    _ => None,
                })
                .collect();
            if dims.len() != 1 {
                failures.push(format!("{ext}: dimension entity lost"));
                continue;
            }
            let block_name = dims[0].base().block_name.clone();
            if block_name.trim().is_empty() {
                failures.push(format!("{ext}: dimension came back blockless"));
                continue;
            }
            let Some(rec) = loaded.block_records.get(&block_name) else {
                failures.push(format!("{ext}: *D block {block_name} missing after reload"));
                continue;
            };
            let owned: Vec<Handle> = {
                let mut h = rec.entity_handles.clone();
                h.push(rec.block_entity_handle);
                h.push(rec.block_end_handle);
                h
            };
            if rec.entity_handles.is_empty() {
                failures.push(format!("{ext}: baked block has no sub-entities"));
            }
            for h in &owned {
                if h.is_null() || loaded.get_entity(*h).is_none() {
                    failures.push(format!(
                        "{ext}: dangling handle {h:?} in baked block {block_name}"
                    ));
                }
            }
        }
        assert!(failures.is_empty(), "round-trip failures:\n{}", failures.join("\n"));
    }
}

/// The DIMINSPECT frame as entities: its segments and arcs as lines and arcs, its label
/// and rate as centred texts, all in the measurement text's plane.
fn inspection_frame_entities(
    measure: &EntityType,
    inspection: &crate::entities::dim_inspect::DimensionInspection,
    common: &EntityCommon,
) -> Vec<EntityType> {
    use crate::entities::dim_inspect::{frame_geometry, text_width};
    use codec::entities::{Arc as ArcEnt, Text as TextEnt};
    let (value, anchor, height, rotation) = match measure {
        EntityType::Text(text) => (
            text.value.clone(),
            text.insertion_point,
            text.height,
            text.rotation,
        ),
        EntityType::MText(text) => (
            text.value.clone(),
            text.insertion_point,
            text.height,
            text.rotation,
        ),
        _ => return Vec::new(),
    };
    let label_width = inspection
        .label
        .as_deref()
        .map_or(0.0, |label| text_width(label, height));
    let Some(geometry) = frame_geometry(
        inspection,
        text_width(&value, height),
        height,
        label_width,
        text_width(&inspection.rate, height),
    ) else {
        return Vec::new();
    };
    let (sin, cos) = rotation.sin_cos();
    let to_world = |(x, y): (f64, f64)| {
        Vector3::new(
            anchor.x + x * cos - y * sin,
            anchor.y + x * sin + y * cos,
            anchor.z,
        )
    };
    let mut entities = Vec::new();
    for (start, end) in geometry.lines {
        let mut c = common.clone();
        c.handle = Handle::NULL;
        entities.push(EntityType::Line(LineEnt {
            common: c,
            start: to_world(start),
            end: to_world(end),
            ..LineEnt::new()
        }));
    }
    for (centre, radius, start, end) in geometry.arcs {
        let mut c = common.clone();
        c.handle = Handle::NULL;
        let mut arc = ArcEnt::new();
        arc.common = c;
        arc.center = to_world(centre);
        arc.radius = radius;
        arc.start_angle = rotation + start;
        arc.end_angle = rotation + end;
        entities.push(EntityType::Arc(arc));
    }
    for (text, centre) in geometry.texts {
        let mut c = common.clone();
        c.handle = Handle::NULL;
        let mut entity = TextEnt::new();
        entity.common = c;
        entity.value = text;
        entity.insertion_point = to_world(centre);
        entity.height = height;
        entity.rotation = rotation;
        entity.horizontal_alignment = codec::entities::TextHorizontalAlignment::Center;
        entity.vertical_alignment = codec::entities::TextVerticalAlignment::Middle;
        entities.push(EntityType::Text(entity));
    }
    entities
}
