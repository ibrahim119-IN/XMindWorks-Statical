//! The merged plain concrete (PC) base of the footings (SD1 step 5a, the engineer 2026-11-17).
//!
//! Each footing has a PC base projecting `pc_projection_cm` beyond its reinforced outline. When the
//! PC outlines of two or more footings overlap or touch, the engineer wants ONE PC outline, the
//! polygon union of them, drawn dashed on `STR FTG PC`; the reinforced footings stay separate.
//! The program finds the groups itself, after every change to a footing (added, moved, edited,
//! combined, erased, and with it undone), so there is no button.
//!
//! Who owns the merged outline. A PC outline belongs to one footing, as a piece does: its `Piece`
//! record names the footing as parent. The footings of a group are ordered by handle and the
//! LOWEST handle owns the group's outline (one closed polyline for each ring of the union: a ring
//! for each separate part, one more for a hole). The other footings of the group own no PC piece.
//! A footing that stands alone owns its own rectangle. So the pieces are matched to the plan by
//! (owner, order); an unchanged outline is not rewritten, a changed one is rewritten in place (its
//! handle stays), one more is added, one less is erased. When the owner is erased its pieces go
//! with it (the orphan rule of every piece) and the next regeneration gives the group to the
//! footing that is then the lowest. Footings in the same group may have different PC bottoms
//! (their founding levels or depths differ): the outline is plan only, and each footing keeps its
//! own PC bottom in its own levels ([`super::footing::levels`]).
//!
//! The same mechanism as the slabs that follow a beam: [`plan`] reads the drawing and returns one
//! planned change for each footing whose pieces differ ([`crate::structural::plan_pieces_only`]);
//! the follow pass applies them inside the undo step of the edit that caused them
//! (`Scene::follow_structural_inner`), so undo restores the PC outline with the footing.
//!
//! The union is done with the kernel's one polygon boolean, [`subtract_polygon_union`], which
//! subtracts: the PC rectangles are subtracted from a frame around them, and the loops left, but
//! the frame, are the boundary of the union (drafting geometry; no clause of ACI 318-25 applies).

use std::collections::HashMap;

use codec::entities::{LwPolyline, LwVertex};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::DVec2;
use kernel::geom2d::{signed_area, subtract_polygon_union, Tolerance};

use crate::modules::structure::column::{self, outline_about};
use crate::modules::structure::footing;
use crate::modules::structure::slab::{Units, TOLERANCE_CM};
use crate::structural::{
    self, PieceKind, RecordChange, RecordSource, StructError, StructKind, StructRecord,
};

/// The PC base of one footing and the plane it lies in: the rectangle that projects beyond a rectangular footing, or for a
/// footing whose outline is a polygon the polygon grown by the projection, as the rectangles it is made of.
#[derive(Debug, Clone)]
struct PcBase {
    handle: Handle,
    rects: Vec<[DVec2; 4]>,
    /// The base's own outline when it is a polygon (counter-clockwise), so a footing that stands alone draws it exactly.
    ring: Option<Vec<DVec2>>,
    normal: Vector3,
    elevation: f64,
}

/// The PC outline planned for a footing: its rings, in the plane of the owner.
#[derive(Debug, Clone)]
pub(crate) struct PcRings {
    pub(crate) rings: Vec<Vec<DVec2>>,
    pub(crate) normal: Vector3,
    pub(crate) elevation: f64,
}

/// The PC bases of the drawing's footings that have one (a projection above 0), by handle.
fn pc_bases(doc: &CadDocument, units: Units) -> Result<Vec<PcBase>, StructError> {
    let mut bases = Vec::new();
    for entity in doc.model_space_entities() {
        let EntityType::LwPolyline(poly) = entity else {
            continue;
        };
        let Ok(Some(StructRecord::Object(StructKind::Footing {
            width_cm,
            length_cm,
            pc_projection_cm,
            ..
        }))) = StructRecord::from_xdata(&poly.common.extended_data)
        else {
            continue;
        };
        if pc_projection_cm <= 0.0 {
            continue;
        }
        let Some(frame) = footing::frame_of(poly) else {
            continue;
        };
        let p = units.cm(pc_projection_cm)?;
        // An outline that is not a rectangle grows by the projection on every side (mitred corners).
        let (rects, ring) = match footing::outline_of(poly) {
            Some((_, outline)) if column::read_rectangle(poly).is_err() => {
                let grown = crate::structural::footing_shape::offset(&outline, p);
                (crate::structural::footing_shape::world_rects(&grown), Some(grown))
            }
            _ => (
                vec![outline_about(
                    frame.centre,
                    frame.along,
                    units.cm(width_cm)? + 2.0 * p,
                    units.cm(length_cm)? + 2.0 * p,
                )],
                None,
            ),
        };
        bases.push(PcBase {
            handle: poly.common.handle,
            rects,
            ring,
            normal: frame.normal,
            elevation: frame.elevation,
        });
    }
    bases.sort_by_key(|base| base.handle.value());
    Ok(bases)
}

/// The extent of `rect` along `axis`.
fn extent(rect: &[DVec2; 4], axis: DVec2) -> (f64, f64) {
    rect.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), corner| {
        let at = corner.dot(axis);
        (low.min(at), high.max(at))
    })
}

/// Whether two convex rectangles overlap or touch, within `tolerance`: no edge normal of either
/// separates them by more than the tolerance (the separating axis test; touching along an edge or
/// at a corner counts, as the engineer asked for the union of PC outlines that meet).
fn meets(a: &[DVec2; 4], b: &[DVec2; 4], tolerance: f64) -> bool {
    for rect in [a, b] {
        for side in 0..2 {
            let edge = rect[side + 1] - rect[side];
            let axis = DVec2::new(-edge.y, edge.x).normalize_or_zero();
            if axis == DVec2::ZERO {
                continue;
            }
            let ((a_low, a_high), (b_low, b_high)) = (extent(a, axis), extent(b, axis));
            if a_high < b_low - tolerance || b_high < a_low - tolerance {
                return false;
            }
        }
    }
    true
}

/// The groups of PC bases that meet, each as indices into `bases` in handle order. Footings in
/// different planes (another normal or elevation) never meet.
fn groups(bases: &[PcBase], tolerance: f64) -> Vec<Vec<usize>> {
    let mut group_of: Vec<usize> = (0..bases.len()).collect();
    for i in 0..bases.len() {
        for j in (i + 1)..bases.len() {
            let (a, b) = (&bases[i], &bases[j]);
            if group_of[i] == group_of[j]
                || a.normal != b.normal
                || (a.elevation - b.elevation).abs() > tolerance
                || !a.rects.iter().any(|first| b.rects.iter().any(|second| meets(first, second, tolerance)))
            {
                continue;
            }
            let (keep, drop) = (group_of[i].min(group_of[j]), group_of[i].max(group_of[j]));
            group_of.iter_mut().filter(|group| **group == drop).for_each(|group| *group = keep);
        }
    }
    let mut groups: Vec<Vec<usize>> = Vec::new();
    for (index, label) in group_of.iter().enumerate() {
        match groups.iter_mut().find(|members| group_of[members[0]] == *label) {
            Some(members) => members.push(index),
            None => groups.push(vec![index]),
        }
    }
    groups
}

/// A ring counter-clockwise, without a vertex that repeats its neighbour or lies on the line
/// between its neighbours (within `tolerance`), starting at its lowest-left vertex, so the same
/// outline is always written the same way. `None` when fewer than three vertices are left.
fn tidy(ring: Vec<DVec2>, tolerance: f64) -> Option<Vec<DVec2>> {
    let mut ring = ring;
    loop {
        let count = ring.len();
        if count < 3 {
            return None;
        }
        let drop = (0..count).find(|&i| {
            let (before, here, after) = (ring[(i + count - 1) % count], ring[i], ring[(i + 1) % count]);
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
    let array: Vec<[f64; 2]> = ring.iter().map(|point| point.to_array()).collect();
    if signed_area(&array) < 0.0 {
        ring.reverse();
    }
    let first = (0..ring.len())
        .min_by(|&a, &b| {
            (ring[a].x, ring[a].y)
                .partial_cmp(&(ring[b].x, ring[b].y))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .unwrap_or(0);
    ring.rotate_left(first);
    Some(ring)
}

/// The boundary rings of the union of `rects`: one ring for each separate part and for each hole.
/// A rectangle alone is its own ring. The union is found as the frame around the rectangles minus
/// the frame minus the rectangles ([`subtract_polygon_union`] is the kernel's only polygon
/// boolean): of the loops of that difference, the frame is the one of the largest area and every
/// other loop is a boundary of the union, whichever way it runs.
fn merged_rings(rects: &[[DVec2; 4]], tolerance: f64) -> Result<Vec<Vec<DVec2>>, StructError> {
    if let [only] = rects {
        return Ok(tidy(only.to_vec(), tolerance).into_iter().collect());
    }
    let corners = || rects.iter().flatten();
    let low = corners().fold(DVec2::splat(f64::INFINITY), |low, point| low.min(*point));
    let high = corners().fold(DVec2::splat(f64::NEG_INFINITY), |high, point| high.max(*point));
    let margin = (high - low).length().max(1.0);
    let (low, high) = (low - DVec2::splat(margin), high + DVec2::splat(margin));
    let frame = vec![
        [low.x, low.y],
        [high.x, low.y],
        [high.x, high.y],
        [low.x, high.y],
    ];
    let cuts: Vec<Vec<[f64; 2]>> = rects
        .iter()
        .map(|rect| rect.iter().map(|point| point.to_array()).collect())
        .collect();
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let mut loops = subtract_polygon_union(&frame, &cuts, slack)
        .map_err(|reason| StructError::Polygon(format!("The merged PC outline: {reason}")))?;
    let largest = loops
        .iter()
        .enumerate()
        .max_by(|(_, a), (_, b)| {
            signed_area(a)
                .abs()
                .partial_cmp(&signed_area(b).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
        .map(|(index, _)| index);
    if let Some(index) = largest {
        loops.remove(index);
    }
    let mut rings: Vec<Vec<DVec2>> = loops
        .into_iter()
        .filter_map(|ring| tidy(ring.into_iter().map(|[x, y]| DVec2::new(x, y)).collect(), tolerance))
        .collect();
    rings.sort_by(|a, b| {
        (a[0].x, a[0].y).partial_cmp(&(b[0].x, b[0].y)).unwrap_or(std::cmp::Ordering::Equal)
    });
    Ok(rings)
}

/// The PC outline each footing owns now: the owner of every group (its lowest handle) and the
/// rings of the group's union. A footing that owns nothing has no entry.
pub(crate) fn owned_rings(doc: &CadDocument) -> Result<HashMap<Handle, PcRings>, StructError> {
    let units = Units::of(doc)?;
    let tolerance = units.cm(TOLERANCE_CM)?;
    let bases = pc_bases(doc, units)?;
    let mut owned = HashMap::new();
    for members in groups(&bases, tolerance) {
        let owner = &bases[members[0]];
        let rects: Vec<[DVec2; 4]> = members.iter().flat_map(|&index| bases[index].rects.iter().copied()).collect();
        // A polygon base that stands alone is its own ring; every other group is the union of its rectangles.
        let rings = match (&members[..], &owner.ring) {
            ([_], Some(ring)) => tidy(ring.clone(), tolerance).into_iter().collect(),
            _ => merged_rings(&rects, tolerance)?,
        };
        owned.insert(
            owner.handle,
            PcRings {
                rings,
                normal: owner.normal,
                elevation: owner.elevation,
            },
        );
    }
    Ok(owned)
}

fn polyline_of(ring: &[DVec2], normal: Vector3, elevation: f64) -> LwPolyline {
    LwPolyline {
        vertices: ring
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point.x, point.y)))
            .collect(),
        elevation,
        normal,
        is_closed: true,
        ..Default::default()
    }
}

/// Whether the polyline `poly` already draws `ring` in `planned`'s plane.
fn draws(poly: &LwPolyline, ring: &[DVec2], planned: &PcRings, tolerance: f64) -> bool {
    let at = column::positions(poly);
    poly.is_closed
        && poly.normal == planned.normal
        && (poly.elevation - planned.elevation).abs() <= tolerance
        && poly.vertices.iter().all(|vertex| vertex.bulge == 0.0)
        && at.len() == ring.len()
        && at.iter().zip(ring).all(|(a, b)| (*a - *b).length() <= tolerance)
}

/// The changes that bring the drawing's PC pieces in line with the footings as they are now: for
/// each footing whose pieces differ, its rewritten, added and erased PC outlines. Empty when the
/// drawing already shows the merged PC outline of every group. A footing with a PC piece on a
/// locked layer other than its own is left alone (the engineer's to release, as every held piece).
pub(crate) fn plan(
    source: &impl RecordSource,
) -> Result<Vec<(Handle, RecordChange)>, StructError> {
    let doc = source.structural_document();
    let footings = footing::footings(doc);
    if footings.is_empty() {
        return Ok(Vec::new());
    }
    let units = Units::of(doc)?;
    let tolerance = units.cm(TOLERANCE_CM)?;
    let owned = owned_rings(doc)?;
    let mut footings: Vec<Handle> = footings.into_iter().map(|(handle, _, _)| handle).collect();
    footings.sort_by_key(|handle| handle.value());

    let mut changes = Vec::new();
    for handle in footings {
        let mut existing: Vec<Handle> = Vec::new();
        let mut held = false;
        for (piece, part, _) in column::piece_records(source, handle) {
            if part != PieceKind::FootingPc {
                continue;
            }
            if column::piece_is_held(source, piece) {
                held = true;
            } else {
                existing.push(piece);
            }
        }
        if held {
            continue;
        }
        existing.sort_by_key(|piece| piece.value());
        let planned = owned.get(&handle);
        let rings: &[Vec<DVec2>] = planned.map_or(&[], |planned| planned.rings.as_slice());

        let mut regenerated: Vec<(Handle, EntityType)> = Vec::new();
        let mut added: Vec<EntityType> = Vec::new();
        let mut removed: Vec<Handle> = Vec::new();
        for index in 0..existing.len().max(rings.len()) {
            match (existing.get(index), rings.get(index), planned) {
                (Some(&piece), Some(ring), Some(planned)) => match doc.get_entity(piece) {
                    Some(EntityType::LwPolyline(poly)) => {
                        if !draws(poly, ring, planned, tolerance) {
                            let mut next = poly.clone();
                            next.vertices = polyline_of(ring, planned.normal, planned.elevation).vertices;
                            next.is_closed = true;
                            next.elevation = planned.elevation;
                            next.normal = planned.normal;
                            regenerated.push((piece, EntityType::LwPolyline(next)));
                        }
                    }
                    // Something else wearing the record (an exploded piece): replaced by an outline.
                    _ => {
                        removed.push(piece);
                        added.push(new_piece(handle, ring, planned)?);
                    }
                },
                (None, Some(ring), Some(planned)) => added.push(new_piece(handle, ring, planned)?),
                (Some(&piece), _, _) => removed.push(piece),
                (None, None, _) | (None, Some(_), None) => {}
            }
        }
        if regenerated.is_empty() && added.is_empty() && removed.is_empty() {
            continue;
        }
        changes.push((
            handle,
            structural::plan_pieces_only(source, handle, regenerated, added, removed)?,
        ));
    }
    Ok(changes)
}

/// A new PC outline of `owner`: on the PC layer, with its `Piece` record.
fn new_piece(owner: Handle, ring: &[DVec2], planned: &PcRings) -> Result<EntityType, StructError> {
    let mut poly = polyline_of(ring, planned.normal, planned.elevation);
    poly.common.layer = structural::piece_layer(PieceKind::FootingPc).to_owned();
    StructRecord::Piece {
        part: PieceKind::FootingPc,
        parent: owner,
    }
    .write_xdata(&mut poly.common.extended_data)?;
    Ok(EntityType::LwPolyline(poly))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> [DVec2; 4] {
        [DVec2::new(x0, y0), DVec2::new(x1, y0), DVec2::new(x1, y1), DVec2::new(x0, y1)]
    }

    fn area(ring: &[DVec2]) -> f64 {
        signed_area(&ring.iter().map(|point| point.to_array()).collect::<Vec<_>>())
    }

    #[test]
    fn rectangles_that_overlap_or_touch_meet_and_those_apart_do_not() {
        let a = rect(0.0, 0.0, 10.0, 10.0);
        assert!(meets(&a, &rect(5.0, 5.0, 15.0, 15.0), 1.0e-6), "overlap");
        assert!(meets(&a, &rect(10.0, 0.0, 20.0, 10.0), 1.0e-6), "an edge shared");
        assert!(meets(&a, &rect(10.0, 10.0, 20.0, 20.0), 1.0e-6), "a corner shared");
        assert!(!meets(&a, &rect(10.5, 0.0, 20.0, 10.0), 1.0e-6), "a gap");
        // A rotated square whose corner is near the rectangle's side, but clear of it.
        let diamond = [DVec2::new(14.0, 5.0), DVec2::new(19.0, 0.0), DVec2::new(24.0, 5.0), DVec2::new(19.0, 10.0)];
        assert!(!meets(&a, &diamond, 1.0e-6));
    }

    #[test]
    fn two_overlapping_rectangles_merge_into_one_l_shaped_ring_of_the_union_area() {
        let rings = merged_rings(&[rect(0.0, 0.0, 10.0, 10.0), rect(5.0, 5.0, 15.0, 15.0)], 1.0e-6).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 8, "the two squares make an eight-cornered outline");
        assert!((area(&rings[0]) - 175.0).abs() < 1.0e-9, "100 + 100 - 25");
    }

    #[test]
    fn rectangles_that_share_a_side_merge_and_leave_no_collinear_vertex() {
        let rings = merged_rings(&[rect(0.0, 0.0, 10.0, 10.0), rect(10.0, 0.0, 20.0, 10.0)], 1.0e-6).unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 4, "one 20 x 10 rectangle");
        assert!((area(&rings[0]) - 200.0).abs() < 1.0e-9);
    }

    #[test]
    fn a_ring_of_rectangles_around_a_gap_leaves_the_gap_as_a_hole() {
        let rings = merged_rings(
            &[
                rect(0.0, 0.0, 30.0, 10.0),
                rect(0.0, 20.0, 30.0, 30.0),
                rect(0.0, 10.0, 10.0, 20.0),
                rect(20.0, 10.0, 30.0, 20.0),
            ],
            1.0e-6,
        )
        .unwrap();
        assert_eq!(rings.len(), 2, "the outer boundary and the hole");
        let mut areas: Vec<f64> = rings.iter().map(|ring| area(ring)).collect();
        areas.sort_by(f64::total_cmp);
        assert!((areas[0] - 100.0).abs() < 1.0e-9 && (areas[1] - 900.0).abs() < 1.0e-9, "{areas:?}");
    }

    /// A 2 m by 2 m footing record with its PC projection, as a closed rectangle about `centre`
    /// (metres; the test drawing is in metres).
    fn footing_at(doc: &mut CadDocument, centre: [f64; 2], projection_cm: f64) -> Handle {
        let handle = test_support::polyline(
            doc,
            &[
                [centre[0] - 1.0, centre[1] - 1.0],
                [centre[0] + 1.0, centre[1] - 1.0],
                [centre[0] + 1.0, centre[1] + 1.0],
                [centre[0] - 1.0, centre[1] + 1.0],
            ],
            true,
        );
        let record = StructRecord::Object(StructKind::Footing {
            width_cm: 200.0,
            length_cm: 200.0,
            depth_cm: 50.0,
            pc_projection_cm: projection_cm,
            pc_thickness_cm: 10.0,
            name: "F1".to_owned(),
            founding_m: Some(-1.5),
            bars: None,
            polygon: None,
        });
        test_support::place(doc, handle, &record);
        handle
    }

    /// An L footing (a 3.0 x 2.0 m box, a 1.5 x 1.0 m notch at its upper right, arms 1.0 m thick) about `centre` (metres),
    /// its record's polygon in centimetres from the box's lower-left corner.
    fn l_footing_at(doc: &mut CadDocument, centre: [f64; 2], projection_cm: f64) -> Handle {
        let at = |x: f64, y: f64| [centre[0] + x, centre[1] + y];
        let handle = test_support::polyline(
            doc,
            &[at(-1.5, -1.0), at(1.5, -1.0), at(1.5, 0.0), at(0.0, 0.0), at(0.0, 1.0), at(-1.5, 1.0)],
            true,
        );
        let record = StructRecord::Object(StructKind::Footing {
            width_cm: 300.0,
            length_cm: 200.0,
            depth_cm: 50.0,
            pc_projection_cm: projection_cm,
            pc_thickness_cm: 10.0,
            name: "F1".to_owned(),
            founding_m: Some(-1.5),
            bars: None,
            polygon: Some(vec![[0.0, 0.0], [300.0, 0.0], [300.0, 100.0], [150.0, 100.0], [150.0, 200.0], [0.0, 200.0]]),
        });
        test_support::place(doc, handle, &record);
        handle
    }

    /// The plain concrete of an L footing is the L grown by the projection on every side, mitred (Minkowski sum with a
    /// square): its area is the L's 4.5 m2, its 10 m perimeter times 0.1, and 5 convex corners less the 1 reflex one,
    /// (5 - 1) x 0.1 x 0.1 = 5.54 m2; it keeps six corners. An L and a rectangle whose plain concrete meet merge into one outline
    /// of the union's area: 5.54 + 2.2 x 2.2 less the 0.7 x 1.2 they share = 9.54 m2.
    #[test]
    fn the_plain_concrete_of_an_l_footing_is_the_l_grown_and_merges_with_a_footing_beside_it() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let l = l_footing_at(&mut doc, [0.0, 0.0], 10.0);
        let owned = owned_rings(&doc).unwrap();
        assert_eq!(owned.len(), 1);
        assert_eq!(owned[&l].rings.len(), 1);
        assert_eq!(owned[&l].rings[0].len(), 6, "{:?}", owned[&l].rings[0]);
        assert!((area(&owned[&l].rings[0]) - 5.54).abs() < 1.0e-9, "{}", area(&owned[&l].rings[0]));
        let beside = footing_at(&mut doc, [2.0, -0.5], 10.0);
        let owned = owned_rings(&doc).unwrap();
        assert_eq!(owned.len(), 1, "one group");
        assert!(!owned.contains_key(&beside), "the higher handle owns nothing");
        assert_eq!(owned[&l].rings.len(), 1);
        assert!((area(&owned[&l].rings[0]) - 9.54).abs() < 1.0e-9, "{}", area(&owned[&l].rings[0]));
        // Far apart, they are two lone outlines.
        let mut apart = CadDocument::new();
        apart.header.insertion_units = 6;
        let first = l_footing_at(&mut apart, [0.0, 0.0], 10.0);
        let second = footing_at(&mut apart, [9.0, 0.0], 10.0);
        let owned = owned_rings(&apart).unwrap();
        assert_eq!(owned.len(), 2);
        assert!(owned.contains_key(&first) && owned.contains_key(&second));
    }

    #[test]
    fn the_lowest_handle_of_a_group_owns_its_one_outline_and_a_lone_footing_owns_its_own() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        // 2 m footings with a 10 cm PC: 2.2 m outlines. Centres 2.1 m apart overlap; 8 m away is alone.
        let first = footing_at(&mut doc, [0.0, 0.0], 10.0);
        let second = footing_at(&mut doc, [2.1, 0.0], 10.0);
        let alone = footing_at(&mut doc, [8.0, 0.0], 10.0);
        let owned = owned_rings(&doc).unwrap();
        assert_eq!(owned.len(), 2, "one group and one lone footing");
        assert!(!owned.contains_key(&second), "the higher handle of a group owns nothing");
        assert_eq!(owned[&first].rings.len(), 1);
        assert!((area(&owned[&first].rings[0]) - 2.2 * (2.1 + 2.2)).abs() < 1.0e-9, "{:?}", owned[&first].rings[0]);
        assert!((area(&owned[&alone].rings[0]) - 2.2 * 2.2).abs() < 1.0e-9);
    }

    #[test]
    fn the_plan_adds_the_outlines_once_and_has_nothing_to_change_when_they_are_drawn() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let first = footing_at(&mut doc, [0.0, 0.0], 10.0);
        let second = footing_at(&mut doc, [2.1, 0.0], 10.0);
        let changes = plan(&doc).unwrap();
        assert_eq!(changes.len(), 1, "only the owner changes");
        assert_eq!(changes[0].0, first);
        assert_eq!(changes[0].1.added.len(), 1);
        let EntityType::LwPolyline(poly) = &changes[0].1.added[0] else {
            panic!("the PC outline is a polyline");
        };
        assert_eq!(poly.common.layer, "STR FTG PC");
        assert_eq!(poly.vertices.len(), 4, "two aligned rectangles make one rectangle");
        assert!(matches!(
            StructRecord::from_xdata(&poly.common.extended_data),
            Ok(Some(StructRecord::Piece { part: PieceKind::FootingPc, parent })) if parent == first
        ));
        // Draw it, then nothing is left to change; move the second footing away and the group splits.
        let mut piece = changes[0].1.added[0].clone();
        piece.common_mut().handle = Handle::NULL;
        doc.add_entity(piece).unwrap();
        assert!(plan(&doc).unwrap().is_empty(), "an unchanged outline is not rewritten");
        if let Some(EntityType::LwPolyline(poly)) = doc.get_entity_mut(second) {
            poly.vertices.iter_mut().for_each(|vertex| vertex.location.x += 10.0);
        }
        let changes = plan(&doc).unwrap();
        let handles: Vec<Handle> = changes.iter().map(|(handle, _)| *handle).collect();
        assert_eq!(handles, vec![first, second], "the first outline shrinks, the second footing gets its own");
        assert_eq!(changes[0].1.regenerated.len(), 1);
        assert_eq!(changes[1].1.added.len(), 1);
    }

    #[test]
    fn a_footing_with_no_pc_projection_has_no_pc_and_does_not_merge() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        footing_at(&mut doc, [0.0, 0.0], 0.0);
        let second = footing_at(&mut doc, [2.1, 0.0], 10.0);
        let owned = owned_rings(&doc).unwrap();
        assert_eq!(owned.len(), 1);
        assert!(owned.contains_key(&second));
    }
}
