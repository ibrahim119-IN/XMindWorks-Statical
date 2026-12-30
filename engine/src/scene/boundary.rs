use super::*;

use kernel::geom2d::{
    bounded_faces, closest_point, contains, distance_to, intersect, normalize_signed,
    ring_nesting_depths, segment_crossing, signed_area, Curve, Line, SegmentCrossing,
    Tolerance, Transform as CurveTransform,
};

use crate::command::WorkingPlane;

#[derive(Clone)]
pub struct BoundarySource {
    pub segments: Vec<Line>,
    pub curves: Vec<Curve>,
    /// TEXT islands this source holds, as plane-local corners in order around each box.
    /// A ring that is one of these boxes is a text island (AutoCAD's TEXTBOX loop).
    pub text_boxes: Vec<[[f64; 2]; 4]>,
    /// ATTRIB boxes this source holds (the visible attributes of its INSERTs), as plane-local corners.
    /// AutoCAD draws each one twice: a derived polyline (flags 22) that takes its area off the hatch,
    /// then the TEXTBOX loop (24) that does not.
    pub attribute_boxes: Vec<[[f64; 2]; 4]>,
    /// The closed polylines this source holds on its plane, each as its (x, y, bulge)
    /// vertices in order. A derived loop that is one of them is that polyline, which AutoCAD
    /// writes with the polyline bit.
    pub polyline_loops: Vec<Vec<[f64; 3]>>,
}

/// Boundary welding tolerance for tessellated wires.
const WELD_TOLERANCE: f64 = 1.0e-6;

/// A boundary curve that could not be drawn to its chord tolerance: the kernel's
/// limit, with the reason and the points produced before it stopped. Those points
/// do not meet the tolerance, so a caller reports the limit instead of using them.
pub(crate) type ChordLimit = kernel::tessellation::TessellationLimit<[f64; 2]>;

/// The command-line error for a boundary that cannot be drawn to its tolerance.
pub(crate) fn chord_limit_message(command: &str, limit: &ChordLimit) -> String {
    format!("{command}: {}.", limit.reason)
}

/// Associations that scene edits lost, recorded per object for one operation.
/// The refresh code records the object handles; the app drains the record once
/// after the operation with [`Scene::take_association_losses`] and shows one
/// command-line line. An object recorded twice in one operation counts once.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssociationLosses {
    /// Hatches that lost a boundary association (erased, or no matching face).
    pub hatches: rustc_hash::FxHashSet<Handle>,
    /// Dimensions with a reference that is invalidated or no longer resolves.
    pub dimensions: rustc_hash::FxHashSet<Handle>,
    /// Centerlines whose source is gone or no longer forms a centerline.
    pub centerlines: rustc_hash::FxHashSet<Handle>,
    /// Center marks whose source is gone.
    pub center_marks: rustc_hash::FxHashSet<Handle>,
    /// Hatch regenerations that a boundary curve past its chord limit stopped; each
    /// hatch keeps its last geometry. One line per distinct reason.
    pub limits: Vec<String>,
}

impl AssociationLosses {
    /// Records that a regeneration was stopped by `limit`, once per distinct reason.
    pub(crate) fn note_chord_limit(&mut self, limit: &ChordLimit) {
        let reason = limit.reason;
        let line = crate::tf!(
            "A hatch boundary was not regenerated: {reason}.",
            reason = reason
        )
        .into_owned();
        if !self.limits.contains(&line) {
            self.limits.push(line);
        }
    }
}

impl AssociationLosses {
    /// The command-line line for these losses, or `None` when nothing was lost.
    pub fn message(&self) -> Option<String> {
        let mut parts: Vec<String> = [
            match self.hatches.len() {
                0 => None,
                1 => Some(crate::t!("1 hatch lost its boundary association.").into_owned()),
                count => Some(
                    crate::tf!(
                        "{count} hatches lost their boundary associations.",
                        count = count
                    )
                    .into_owned(),
                ),
            },
            match self.dimensions.len() {
                0 => None,
                1 => Some(crate::t!("1 dimension lost an association.").into_owned()),
                count => Some(
                    crate::tf!("{count} dimensions lost associations.", count = count).into_owned(),
                ),
            },
            match self.centerlines.len() {
                0 => None,
                1 => Some(crate::t!("1 centerline lost its association.").into_owned()),
                count => {
                    Some(crate::tf!("{count} centerlines lost their associations.", count = count).into_owned())
                }
            },
            match self.center_marks.len() {
                0 => None,
                1 => Some(crate::t!("1 center mark lost its association.").into_owned()),
                count => {
                    Some(crate::tf!("{count} center marks lost their associations.", count = count).into_owned())
                }
            },
        ]
        .into_iter()
        .flatten()
        .collect();
        parts.extend(self.limits.iter().cloned());
        (!parts.is_empty()).then(|| parts.join(" "))
    }
}

fn wire_segments_on_plane(
    wire: &WireModel,
    plane: WorkingPlane,
    tolerance: f64,
) -> Vec<Line> {
    let mut segments = Vec::new();
    let mut previous: Option<glam::DVec3> = None;
    for (index, high) in wire.points.iter().copied().enumerate() {
        if !high.iter().all(|value| value.is_finite()) {
            previous = None;
            continue;
        }
        let low = wire.points_low.get(index).copied().unwrap_or([0.0; 3]);
        let world = glam::DVec3::new(
            high[0] as f64 + low[0] as f64,
            high[1] as f64 + low[1] as f64,
            high[2] as f64 + low[2] as f64,
        );
        let current = plane.to_local(world);
        if current.z.abs() > tolerance {
            previous = None;
            continue;
        }
        if let Some(start) = previous {
            let length = (current.x - start.x).hypot(current.y - start.y);
            if length > tolerance {
                segments.push(Line {
                    start: [start.x, start.y],
                    end: [current.x, current.y],
                });
            }
        }
        previous = Some(current);
    }
    segments
}

/// The planar pieces of `entity` on `plane`, before they are split into segments. A polyline with
/// bulges that the plane's map bends into elliptical arcs comes back as those arcs, one piece per
/// segment. `None` when the entity has no planar curve or does not lie on the plane.
fn planar_pieces_on_plane(
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
) -> Option<Vec<Curve>> {
    let planar = crate::entities::curve::entity_curve(entity)?;
    let source = planar.plane;
    let origin = plane.to_local(glam::DVec3::from_array(source.origin));
    let x_axis = plane.vector_to_local(glam::DVec3::from_array(source.x_axis));
    let y_axis = plane.vector_to_local(glam::DVec3::from_array(source.y_axis));
    if origin.z.abs() > tolerance || x_axis.z.abs() > 1.0e-9 || y_axis.z.abs() > 1.0e-9 {
        return None;
    }
    planar.curve.transformed_pieces(&CurveTransform {
        x_axis: [x_axis.x, x_axis.y].into(),
        y_axis: [y_axis.x, y_axis.y].into(),
        origin: [origin.x, origin.y].into(),
    })
}

/// The planar curve of `entity` on `plane` as one curve. `None` when the entity has no planar
/// curve, does not lie on the plane, or is more than one piece there.
fn planar_curve_on_plane(
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
) -> Option<Curve> {
    let mut pieces = planar_pieces_on_plane(entity, plane, tolerance)?;
    (pieces.len() == 1).then(|| pieces.remove(0))
}

fn entity_curves_on_plane(
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
) -> Vec<Curve> {
    let Some(pieces) = planar_pieces_on_plane(entity, plane, tolerance) else {
        return Vec::new();
    };
    pieces
        .into_iter()
        .flat_map(|curve| {
            let segments = curve.segments();
            if segments.is_empty() {
                vec![curve]
            } else {
                segments
            }
        })
        .collect()
}

/// The closed polyline `entity` is on `plane`, as (x, y, bulge) vertices. `None` for anything
/// else, and for a polyline that is open.
fn polyline_loop_on_plane(
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
) -> Option<Vec<[f64; 3]>> {
    let Curve::Polyline(polyline) = planar_curve_on_plane(entity, plane, tolerance)? else {
        return None;
    };
    (polyline.closed && polyline.vertices.len() >= 2).then(|| {
        polyline
            .vertices
            .iter()
            .map(|vertex| [vertex.position[0], vertex.position[1], vertex.bulge])
            .collect()
    })
}

/// What a boundary source takes from one entity on a plane: its curves, its TEXT
/// island boxes, its ATTRIB boxes and its closed polyline loops.
#[derive(Default)]
struct PlaneContent {
    curves: Vec<Curve>,
    text_boxes: Vec<[[f64; 2]; 4]>,
    attribute_boxes: Vec<[[f64; 2]; 4]>,
    polyline_loops: Vec<Vec<[f64; 3]>>,
}

/// The planar content of `entity` on `plane`, read in one walk. An INSERT gives the content of
/// its block, exploded through the document at the INSERT's current transform, so block content
/// is bounded by live geometry and not by display wires that may not yet show a move. Each INSERT
/// is exploded once, and every list is taken from that explosion.
fn plane_content(
    document: &codec::CadDocument,
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
) -> PlaneContent {
    let mut content = PlaneContent::default();
    collect_plane_content(document, entity, plane, tolerance, &mut Vec::new(), &mut content);
    content
}

/// `expanding` holds the block names being expanded on the way down. A block that would contain
/// itself has no finite content to bound, so it adds nothing.
fn collect_plane_content(
    document: &codec::CadDocument,
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
    expanding: &mut Vec<String>,
    out: &mut PlaneContent,
) {
    let EntityType::Insert(insert) = entity else {
        out.curves.extend(entity_curves_on_plane(entity, plane, tolerance));
        out.polyline_loops
            .extend(polyline_loop_on_plane(entity, plane, tolerance));
        if let Some((corners, z)) = text_island_corners(document, entity) {
            for edge in box_edge_lines(corners, z) {
                out.curves.extend(entity_curves_on_plane(&edge, plane, tolerance));
            }
            let local = corners.map(|[x, y]| plane.to_local(glam::DVec3::new(x, y, z)));
            if local.iter().all(|point| point.z.abs() <= tolerance) {
                out.text_boxes.push(local.map(|point| [point.x, point.y]));
            }
        }
        return;
    };
    if expanding.iter().any(|name| *name == insert.block_name) {
        return;
    }
    let attribute_corners = attribute_island_corners(document, insert);
    for (corners, z) in &attribute_corners {
        let local = corners.map(|[x, y]| plane.to_local(glam::DVec3::new(x, y, *z)));
        if local.iter().all(|point| point.z.abs() <= tolerance) {
            out.attribute_boxes.push(local.map(|point| [point.x, point.y]));
        }
    }
    expanding.push(insert.block_name.clone());
    for content in crate::scene::render_graph::explode_placed(document, insert) {
        collect_plane_content(document, &content, plane, tolerance, expanding, out);
    }
    expanding.pop();
    // The ATTRIB box edges come after the block content's curves.
    for (corners, z) in attribute_corners {
        for edge in box_edge_lines(corners, z) {
            out.curves.extend(entity_curves_on_plane(&edge, plane, tolerance));
        }
    }
}

/// The island box of a TEXT entity, with its elevation (`None` for other entities).
fn text_island_corners(document: &codec::CadDocument, entity: &EntityType) -> Option<([[f64; 2]; 4], f64)> {
    match entity {
        EntityType::Text(text) => Some((
            crate::entities::text::text_island_box(text, document, 1.0)?,
            text.insertion_point.z,
        )),
        EntityType::MText(mtext) => Some((
            crate::entities::mtext::mtext_island_box(mtext, document)?,
            mtext.insertion_point.z,
        )),
        _ => None,
    }
}

/// The four edges of a box at elevation `z`, as WCS lines in corner order.
fn box_edge_lines(corners: [[f64; 2]; 4], z: f64) -> Vec<EntityType> {
    (0..4)
        .map(|index| {
            let (start, end) = (corners[index], corners[(index + 1) % 4]);
            let mut line = codec::entities::Line::new();
            line.start = codec::types::Vector3::new(start[0], start[1], z);
            line.end = codec::types::Vector3::new(end[0], end[1], z);
            EntityType::Line(line)
        })
        .collect()
}

/// The TEXT-rule box of each visible attribute of an INSERT, with its elevation. An invisible
/// attribute leaves no box. Only left-justified single-line attributes have a box rule so far: other
/// justifications and multi-line attributes give none (no measured rule yet).
fn attribute_island_corners(
    document: &codec::CadDocument,
    insert: &codec::entities::Insert,
) -> Vec<([[f64; 2]; 4], f64)> {
    insert
        .attributes
        .iter()
        .filter_map(|attribute| {
            let text = attribute_box_text(attribute)?;
            let corners = crate::entities::text::text_island_box(&text, document, 1.0)?;
            Some((corners, attribute.insertion_point.z))
        })
        .collect()
}

/// The TEXT an attribute is boxed as, for the TEXT box rule: `None` for an invisible attribute, a
/// multi-line one and one that is not left-justified, the cases with no measured box rule yet.
pub(crate) fn attribute_box_text(
    attribute: &codec::entities::AttributeEntity,
) -> Option<codec::entities::Text> {
    if attribute.common.invisible || attribute.flags.invisible {
        return None;
    }
    if attribute.is_multiline || attribute.embedded_mtext.is_some() {
        return None;
    }
    if !matches!(
        attribute.horizontal_alignment,
        codec::entities::HorizontalAlignment::Left
    ) {
        return None;
    }
    let mut text = codec::entities::Text::new();
    text.value = attribute.value.clone();
    text.insertion_point = attribute.insertion_point;
    text.height = attribute.height;
    text.rotation = attribute.rotation;
    text.width_factor = attribute.width_factor;
    text.oblique_angle = attribute.oblique_angle;
    text.style = attribute.text_style.clone();
    text.normal = attribute.normal;
    Some(text)
}

/// Whether `ring` is the box of an ATTRIB held by one of the sources it comes from.
fn is_attribute_box_ring(
    ring: &[[f64; 2]],
    handles: &[Handle],
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
) -> bool {
    if ring.len() != 4 {
        return false;
    }
    handles
        .iter()
        .filter_map(|handle| sources.get(handle))
        .any(|source| {
            source.attribute_boxes.iter().any(|boxed| {
                boxed.iter().all(|corner| {
                    ring.iter().any(|point| {
                        (point[0] - corner[0]).abs() <= 1.0e-5
                            && (point[1] - corner[1]).abs() <= 1.0e-5
                    })
                })
            })
        })
}

/// Whether `ring` is the box of a TEXT island held by one of the sources it comes from.
fn is_text_box_ring(
    ring: &[[f64; 2]],
    handles: &[Handle],
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
) -> bool {
    if ring.len() != 4 {
        return false;
    }
    handles.iter().filter_map(|handle| sources.get(handle)).any(|source| {
        source.text_boxes.iter().any(|boxed| {
            boxed.iter().all(|corner| {
                ring.iter().any(|point| {
                    (point[0] - corner[0]).abs() <= 1.0e-5 && (point[1] - corner[1]).abs() <= 1.0e-5
                })
            })
        })
    })
}

fn entity_boundary_source_on_plane(
    document: &codec::CadDocument,
    entity: &EntityType,
    plane: WorkingPlane,
    tolerance: f64,
    clip_bounds: Option<([f64; 2], [f64; 2])>,
) -> Result<Option<BoundarySource>, ChordLimit> {
    let content = plane_content(document, entity, plane, tolerance);

    if content.curves.is_empty() {
        return Ok(None);
    }

    let segments = live_segments_for_curves(&content.curves, clip_bounds, tolerance)?;

    Ok((!segments.is_empty()).then_some(BoundarySource {
        segments,
        curves: content.curves,
        text_boxes: content.text_boxes,
        attribute_boxes: content.attribute_boxes,
        polyline_loops: content.polyline_loops,
    }))
}

/// Finite extents of boundary segments, expanded by `tolerance` so clipped
/// endpoints weld with the segments that produced the box. `None` when
/// there is nothing finite to clip against.
fn segments_bounds(segments: &[Line], tolerance: f64) -> Option<([f64; 2], [f64; 2])> {
    let mut bounds: Option<([f64; 2], [f64; 2])> = None;
    for segment in segments {
        for point in [segment.start, segment.end] {
            bounds = Some(match bounds {
                None => ([point[0], point[1]], [point[0], point[1]]),
                Some((min, max)) => (
                    [min[0].min(point[0]), min[1].min(point[1])],
                    [max[0].max(point[0]), max[1].max(point[1])],
                ),
            });
        }
    }
    bounds.map(|(min, max)| {
        (
            [min[0] - tolerance, min[1] - tolerance],
            [max[0] + tolerance, max[1] + tolerance],
        )
    })
}

/// Chord deviation a hatch boundary may have, as a fraction of its curve's own
/// extent. Candidate search, pick containment and the display fill follow these
/// chords, so a 7.5 degree cut (a 0.2 % sagitta on a radius-100 circle) would move
/// the drawn boundary far outside the 1e-4 relative tolerance the fill must hold.
///
/// Display only. The chords are never the saved geometry: a hatch stores its exact
/// edges from `exact_hatch_paths` in this module, one per source curve (circles and
/// arcs as `CircularArc`, ellipses as `EllipticArc`, splines as `Spline` with their
/// control points, lines as `Line`). The stored area and LIST read those edges.
const HATCH_CHORD_RELATIVE: f64 = 1.0e-5;

/// The chord deviation a boundary curve is tessellated to: [`HATCH_CHORD_RELATIVE`]
/// of its own extent. A curve with no finite extent falls back to the weld
/// tolerance, so the chords never go coarser than the weld.
fn curve_chord_tolerance(curve: &Curve) -> f64 {
    kernel::geom2d::analytic_curve_bounds(std::slice::from_ref(curve))
        .map(|(min, max)| (max[0] - min[0]).max(max[1] - min[1]) * HATCH_CHORD_RELATIVE)
        .filter(|tolerance| tolerance.is_finite() && *tolerance > 0.0)
        .unwrap_or(WELD_TOLERANCE)
}

/// Points along a bounded curve whose chords stay within
/// [`HATCH_CHORD_RELATIVE`] of the curve. A curve the kernel cannot flatten to that
/// tolerance is an `Err` that names the limit.
fn curve_chord_points(curve: &Curve) -> Result<Vec<[f64; 2]>, ChordLimit> {
    curve.tessellate_within_checked(curve_chord_tolerance(curve))
}

/// Tessellate live curves to finite segments. Bounded curves tessellate as
/// always; rays and infinite lines are clipped to `clip_bounds` instead —
/// tessellating them raw yields a unit stub that can never close a face.
/// With no bounds there is nothing to clip against, so unbounded curves
/// contribute nothing.
fn live_segments_for_curves(
    curves: &[Curve],
    clip_bounds: Option<([f64; 2], [f64; 2])>,
    tolerance: f64,
) -> Result<Vec<Line>, ChordLimit> {
    let mut lines = Vec::new();
    for curve in curves {
        lines.extend(match curve {
                Curve::Ray(ray) => clip_bounds
                    .and_then(|(min, max)| {
                        clip_unbounded_to_bounds(
                            ray.origin,
                            ray.direction,
                            true,
                            min,
                            max,
                            tolerance,
                        )
                    })
                    .into_iter()
                    .collect::<Vec<_>>(),
                Curve::XLine(line) => clip_bounds
                    .and_then(|(min, max)| {
                        clip_unbounded_to_bounds(
                            line.base,
                            line.direction,
                            false,
                            min,
                            max,
                            tolerance,
                        )
                    })
                    .into_iter()
                    .collect::<Vec<_>>(),
                _ => curve_chord_points(curve)?
                    .windows(2)
                    .filter_map(|pair| {
                        let start = pair[0];
                        let end = pair[1];

                        (start.iter().chain(&end).all(|value| value.is_finite())
                            && start != end)
                            .then_some(Line { start, end })
                    })
                    .collect::<Vec<_>>(),
        });
    }
    Ok(lines)
}

/// Exact source curves of one boundary path, in edge order. `None` when an
/// edge has no source curve.
fn hatch_path_curves(path: &codec::entities::BoundaryPath) -> Option<Vec<Curve>> {
    path.edges
        .iter()
        .map(crate::entities::hatch::edge_curve)
        .collect()
}

/// A seed strictly inside `paths[index]`'s own region and clear of every other
/// boundary of the same hatch. It is taken from the exact source curves: the
/// midpoint of one of the path's edges, pushed off that edge along its normal
/// by at most half the clearance to the nearest other boundary. The face the
/// seed lies in is then this path's face, never a hole's, and nothing is
/// tessellated for the choice.
fn hatch_path_seed(paths: &[codec::entities::BoundaryPath], index: usize) -> Option<[f64; 2]> {
    let own = hatch_path_curves(paths.get(index)?)?;
    if own.is_empty() {
        return None;
    }
    let others: Vec<Curve> = paths
        .iter()
        .enumerate()
        .filter(|(other, _)| *other != index)
        .filter_map(|(_, path)| hatch_path_curves(path))
        .flatten()
        .collect();
    let tolerance = Tolerance::new(WELD_TOLERANCE);
    let clearance = WELD_TOLERANCE * 4.0;
    for (edge_index, curve) in own.iter().enumerate() {
        for t in [0.5, 0.25, 0.75] {
            let mid = curve.point_at(t);
            let before = curve.point_at(t - 1.0e-6);
            let after = curve.point_at(t + 1.0e-6);
            let tangent = [after[0] - before[0], after[1] - before[1]];
            let length = tangent[0].hypot(tangent[1]);
            if !mid.iter().all(|value| value.is_finite())
                || !length.is_finite()
                || length <= 1.0e-12
            {
                continue;
            }
            let normal = [-tangent[1] / length, tangent[0] / length];
            let clear = own
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != edge_index)
                .map(|(_, other)| distance_to(other, mid))
                .chain(others.iter().map(|other| distance_to(other, mid)))
                .fold(f64::INFINITY, f64::min);
            let reach = if clear.is_finite() {
                clear
            } else {
                // No other boundary at all: the edge's own extent sets the scale.
                (0..=8)
                    .map(|step| curve.point_at(step as f64 / 8.0))
                    .map(|point| (point[0] - mid[0]).hypot(point[1] - mid[1]))
                    .fold(0.0, f64::max)
            };
            let mut offset = 0.5 * reach;
            while offset > clearance {
                for sign in [1.0, -1.0] {
                    let seed = [
                        mid[0] + sign * normal[0] * offset,
                        mid[1] + sign * normal[1] * offset,
                    ];
                    let gap = own
                        .iter()
                        .chain(others.iter())
                        .map(|boundary| distance_to(boundary, seed))
                        .fold(f64::INFINITY, f64::min);
                    if gap > clearance && contains(&own, seed, tolerance) {
                        return Some(seed);
                    }
                }
                offset *= 0.5;
            }
        }
    }
    None
}

impl Scene {
    /// One OCS seed per external (depth-zero) path, in path order, clear of islands.
    pub(crate) fn hatch_seed_points(
        paths: &[codec::entities::BoundaryPath],
    ) -> Vec<codec::types::Vector2> {
        paths
            .iter()
            .enumerate()
            .filter(|(_, path)| path.flags.is_external())
            .filter_map(|(index, _)| hatch_path_seed(paths, index))
            .map(|point| codec::types::Vector2::new(point[0], point[1]))
            .collect()
    }

    /// A hatch that has seeds gets them again from its new paths. A path with an inexact
    /// edge gives no seed, so an empty result keeps the old seeds: once emptied, a hatch
    /// would never get seeds again.
    pub(crate) fn refresh_hatch_seeds(hatch: &mut codec::entities::Hatch) {
        if hatch.seed_points.is_empty() {
            return;
        }
        let seeds = Self::hatch_seed_points(&hatch.paths);
        if !seeds.is_empty() {
            hatch.seed_points = seeds;
        }
    }
}

fn face_curves(face: &[[f64; 2]]) -> Vec<Curve> {
    face.iter()
        .copied()
        .zip(face.iter().copied().cycle().skip(1))
        .take(face.len())
        .map(|(start, end)| Curve::Line(Line { start, end }))
        .collect()
}

/// The face a path's seed selects: the smallest face containing the seed, so a
/// hole inside the path's outline is never taken for the outline. When the
/// path's boundary has moved off its old seed, the nearest face is taken.
fn matching_face(faces: &[Vec<[f64; 2]>], seed: Option<[f64; 2]>) -> Option<&Vec<[f64; 2]>> {
    if faces.len() == 1 {
        return faces.first();
    }
    let seed = seed?;
    let tolerance = Tolerance::new(WELD_TOLERANCE);
    let containing = faces
        .iter()
        .filter(|face| contains(&face_curves(face), seed, tolerance))
        .min_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs()));
    containing.or_else(|| {
        faces.iter().min_by(|a, b| {
            let nearest = |face: &Vec<[f64; 2]>| {
                face_curves(face)
                    .iter()
                    .map(|curve| distance_to(curve, seed))
                    .fold(f64::INFINITY, f64::min)
            };
            nearest(a).total_cmp(&nearest(b))
        })
    })
}

/// Axis-aligned box as `[min_x, min_y, max_x, max_y]`.
type Box2 = [f64; 4];

/// A ring scan reads a candidate only when its box comes within this many
/// tolerances of the edge's box. Overlapping segments lie within a tolerance of
/// each other and a curve within four tolerances of an edge end.
const SCAN_GROW_TOLERANCES: f64 = 4.0;

/// Parallel segments may part by about `PARALLEL_EPS` per unit length, so a
/// segment can drift this far (per unit of drawing scale) off its neighbour.
const SCAN_DRIFT_PER_SCALE: f64 = 1.0e-9;

/// Items per leaf of a [`BoxTree`].
const BOX_TREE_LEAF: usize = 8;

/// The box of the points, or `None` when any coordinate is not finite.
fn finite_box(points: &[[f64; 2]]) -> Option<Box2> {
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for point in points {
        if !point.iter().all(|coordinate| coordinate.is_finite()) {
            return None;
        }
        bounds[0] = bounds[0].min(point[0]);
        bounds[1] = bounds[1].min(point[1]);
        bounds[2] = bounds[2].max(point[0]);
        bounds[3] = bounds[3].max(point[1]);
    }
    Some(bounds)
}

fn box_overlaps(a: Box2, b: Box2) -> bool {
    a[0] <= b[2] && b[0] <= a[2] && a[1] <= b[3] && b[1] <= a[3]
}

/// The least distance from `point` to anything inside `bounds`. A lower bound on
/// the distance to any curve the box contains.
fn box_distance(bounds: Box2, point: [f64; 2]) -> f64 {
    let dx = (bounds[0] - point[0]).max(point[0] - bounds[2]).max(0.0);
    let dy = (bounds[1] - point[1]).max(point[1] - bounds[3]).max(0.0);
    dx.hypot(dy)
}

/// Whether a lower bound already rules out anything cheaper than `best`. The bound
/// must clear the best cost by a margin, so rounding can never prune the winner.
fn cannot_beat(bound: f64, best: Option<(f64, u32)>) -> bool {
    best.is_some_and(|(cost, _)| bound > cost + 1.0e-9 * (1.0 + cost.abs()))
}

/// Keeps `(cost, item)` when it is cheaper than `best`, or equal with a lower
/// item, which is the choice `min_by` makes over the items in order.
fn take_if_cheaper(best: &mut Option<(f64, u32)>, cost: f64, item: u32) {
    let better = match *best {
        None => true,
        Some((best_cost, best_item)) => match cost.total_cmp(&best_cost) {
            std::cmp::Ordering::Less => true,
            std::cmp::Ordering::Equal => item < best_item,
            std::cmp::Ordering::Greater => false,
        },
    };
    if better {
        *best = Some((cost, item));
    }
}

#[derive(Clone, Copy)]
struct TreeNode {
    bounds: Box2,
    /// Child nodes, or `u32::MAX` on a leaf.
    left: u32,
    right: u32,
    /// The leaf's run in [`BoxTree::order`].
    start: u32,
    len: u32,
}

/// Bounding-box tree over a list of items addressed by position. An item without
/// a finite box cannot be indexed, so every query returns it.
struct BoxTree {
    boxes: Vec<Option<Box2>>,
    nodes: Vec<TreeNode>,
    /// The bounded items, arranged so each node covers one run of this list.
    order: Vec<u32>,
    unbounded: Vec<u32>,
}

impl BoxTree {
    fn new(boxes: Vec<Option<Box2>>) -> Self {
        let mut order = Vec::new();
        let mut unbounded = Vec::new();
        for (item, bounds) in boxes.iter().enumerate() {
            if bounds.is_some() {
                order.push(item as u32);
            } else {
                unbounded.push(item as u32);
            }
        }
        let mut nodes = Vec::new();
        if !order.is_empty() {
            let mut centres = vec![[0.0; 2]; boxes.len()];
            for &item in &order {
                if let Some(item_box) = boxes[item as usize] {
                    centres[item as usize] = [
                        (item_box[0] + item_box[2]) * 0.5,
                        (item_box[1] + item_box[3]) * 0.5,
                    ];
                }
            }
            build_tree_node(&boxes, &centres, &mut order, 0, &mut nodes);
        }
        Self {
            boxes,
            nodes,
            order,
            unbounded,
        }
    }

    /// Every item whose box overlaps `window`, and every unbounded item, appended
    /// to `out` in no particular order. `None` returns every item.
    fn query(&self, window: Option<Box2>, out: &mut Vec<u32>) {
        let Some(window) = window else {
            out.extend(0..self.boxes.len() as u32);
            return;
        };
        out.extend_from_slice(&self.unbounded);
        let mut stack = Vec::new();
        if !self.nodes.is_empty() {
            stack.push(0u32);
        }
        while let Some(index) = stack.pop() {
            let node = self.nodes[index as usize];
            if !box_overlaps(node.bounds, window) {
                continue;
            }
            if node.left == u32::MAX {
                let start = node.start as usize;
                for &item in &self.order[start..start + node.len as usize] {
                    if self.boxes[item as usize].is_some_and(|bounds| box_overlaps(bounds, window))
                    {
                        out.push(item);
                    }
                }
            } else {
                stack.push(node.left);
                stack.push(node.right);
            }
        }
    }

    /// The item of least `cost`, where `cost` gives `None` for an item that is not a
    /// candidate. `bound` must never exceed the cost of an item whose box it is given.
    /// Nodes are visited nearest bound first and the walk stops once no unvisited
    /// node can beat the best cost, so the result is what the linear `min_by` over
    /// the items in order returns.
    fn cheapest(
        &self,
        bound: impl Fn(Box2) -> f64,
        mut cost: impl FnMut(u32) -> Option<f64>,
    ) -> Option<u32> {
        let mut best: Option<(f64, u32)> = None;
        for &item in &self.unbounded {
            if let Some(value) = cost(item) {
                take_if_cheaper(&mut best, value, item);
            }
        }
        let mut pending = std::collections::BinaryHeap::new();
        if !self.nodes.is_empty() {
            pending.push(std::cmp::Reverse(Pending {
                bound: bound(self.nodes[0].bounds),
                node: 0,
            }));
        }
        while let Some(std::cmp::Reverse(Pending {
            bound: node_bound,
            node,
        })) = pending.pop()
        {
            if cannot_beat(node_bound, best) {
                break;
            }
            let tree_node = self.nodes[node as usize];
            if tree_node.left != u32::MAX {
                for child in [tree_node.left, tree_node.right] {
                    pending.push(std::cmp::Reverse(Pending {
                        bound: bound(self.nodes[child as usize].bounds),
                        node: child,
                    }));
                }
                continue;
            }
            let start = tree_node.start as usize;
            for &item in &self.order[start..start + tree_node.len as usize] {
                let Some(item_box) = self.boxes[item as usize] else {
                    continue;
                };
                if cannot_beat(bound(item_box), best) {
                    continue;
                }
                if let Some(value) = cost(item) {
                    take_if_cheaper(&mut best, value, item);
                }
            }
        }
        best.map(|(_, item)| item)
    }
}

/// A tree node waiting to be visited, ordered by its bound.
#[derive(PartialEq)]
struct Pending {
    bound: f64,
    node: u32,
}

impl Eq for Pending {}

impl PartialOrd for Pending {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Pending {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.bound
            .total_cmp(&other.bound)
            .then(self.node.cmp(&other.node))
    }
}

/// Builds the node over `order`, splitting at the midpoint of its longer side. A
/// split that leaves one side empty falls back to halving the items by centre.
fn build_tree_node(
    boxes: &[Option<Box2>],
    centres: &[[f64; 2]],
    order: &mut [u32],
    base: usize,
    nodes: &mut Vec<TreeNode>,
) -> u32 {
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    for &item in order.iter() {
        if let Some(item_box) = boxes[item as usize] {
            bounds[0] = bounds[0].min(item_box[0]);
            bounds[1] = bounds[1].min(item_box[1]);
            bounds[2] = bounds[2].max(item_box[2]);
            bounds[3] = bounds[3].max(item_box[3]);
        }
    }
    let index = nodes.len() as u32;
    nodes.push(TreeNode {
        bounds,
        left: u32::MAX,
        right: u32::MAX,
        start: base as u32,
        len: order.len() as u32,
    });
    if order.len() <= BOX_TREE_LEAF {
        return index;
    }
    let axis = usize::from(bounds[3] - bounds[1] > bounds[2] - bounds[0]);
    let split = (bounds[axis] + bounds[axis + 2]) * 0.5;
    let mut mid = 0;
    for position in 0..order.len() {
        if centres[order[position] as usize][axis] < split {
            order.swap(position, mid);
            mid += 1;
        }
    }
    if mid == 0 || mid == order.len() {
        mid = order.len() / 2;
        order.select_nth_unstable_by(mid, |&a, &b| {
            centres[a as usize][axis].total_cmp(&centres[b as usize][axis])
        });
    }
    let (left_order, right_order) = order.split_at_mut(mid);
    let left = build_tree_node(boxes, centres, left_order, base, nodes);
    let right = build_tree_node(boxes, centres, right_order, base + mid, nodes);
    nodes[index as usize].left = left;
    nodes[index as usize].right = right;
    index
}

/// The sources of one drawing, with their segments and curves indexed by bounding
/// box for the ring scans. Build it once for a call that scans many ring edges.
/// Every candidate comes back in the sources' own iteration order, so each choice
/// is the one the linear scan made.
pub(crate) struct SourceScan<'a> {
    sources: &'a rustc_hash::FxHashMap<Handle, BoundarySource>,
    /// Each source's handle, by its position in the map's iteration order.
    handles: Vec<Handle>,
    /// Each segment with the position of its source.
    segments: Vec<(u32, Line)>,
    segment_tree: BoxTree,
    /// Each curve with the position of its source.
    curves: Vec<(u32, &'a Curve)>,
    curve_tree: BoxTree,
    /// The largest finite coordinate of any source, for the drift allowance.
    scale: f64,
}

impl<'a> SourceScan<'a> {
    pub(crate) fn new(sources: &'a rustc_hash::FxHashMap<Handle, BoundarySource>) -> Self {
        let mut handles = Vec::with_capacity(sources.len());
        let mut segments = Vec::new();
        let mut segment_boxes = Vec::new();
        let mut curves = Vec::new();
        let mut curve_boxes = Vec::new();
        for (ordinal, (&handle, source)) in sources.iter().enumerate() {
            let ordinal = ordinal as u32;
            handles.push(handle);
            for line in &source.segments {
                segments.push((ordinal, *line));
                segment_boxes.push(finite_box(&[line.start, line.end]));
            }
            for curve in &source.curves {
                curves.push((ordinal, curve));
                curve_boxes.push(
                    kernel::geom2d::analytic_curve_bounds(std::slice::from_ref(curve))
                        .and_then(|(low, high)| finite_box(&[low, high])),
                );
            }
        }
        let scale = segment_boxes
            .iter()
            .chain(curve_boxes.iter())
            .flatten()
            .flat_map(|bounds| bounds.iter().copied())
            .fold(1.0_f64, |scale, coordinate| scale.max(coordinate.abs()));
        Self {
            sources,
            handles,
            segments,
            segment_tree: BoxTree::new(segment_boxes),
            curves,
            curve_tree: BoxTree::new(curve_boxes),
            scale,
        }
    }

    /// The box a candidate for `edge` must reach, or `None` when the edge is not
    /// finite, in which case every candidate is checked as the linear scan did.
    fn window(&self, edge: Line, tolerance: f64) -> Option<Box2> {
        let [min_x, min_y, max_x, max_y] = finite_box(&[edge.start, edge.end])?;
        let grow = SCAN_GROW_TOLERANCES * tolerance.abs() + SCAN_DRIFT_PER_SCALE * self.scale;
        Some([min_x - grow, min_y - grow, max_x + grow, max_y + grow])
    }

    /// The handles of the sources a ring's edges run along, in handle order.
    pub(crate) fn ring_source_handles(&self, ring: &[[f64; 2]]) -> Vec<Handle> {
        let mut owners = rustc_hash::FxHashSet::default();
        for (&start, &end) in ring
            .iter()
            .zip(ring.iter().cycle().skip(1))
            .take(ring.len())
        {
            let edge = Line { start, end };
            let edge_length = (end[0] - start[0]).hypot(end[1] - start[1]);
            let mut found = Vec::new();
            self.segment_tree
                .query(self.window(edge, WELD_TOLERANCE), &mut found);
            for item in found {
                let (ordinal, segment) = self.segments[item as usize];
                if matches!(
                    segment_crossing(edge, segment, Tolerance::new(WELD_TOLERANCE)),
                    SegmentCrossing::Overlap { a, .. }
                        if (a[1] - a[0]).abs() * edge_length > WELD_TOLERANCE
                ) {
                    owners.insert(ordinal);
                }
            }
        }
        let mut handles: Vec<Handle> = owners
            .into_iter()
            .map(|ordinal| self.handles[ordinal as usize])
            .collect();
        handles.sort_by_key(|handle| handle.value());
        handles
    }
}

pub(crate) fn ring_source_handles(
    ring: &[[f64; 2]],
    sources: &rustc_hash::FxHashMap<codec::Handle, BoundarySource>,
) -> Vec<codec::Handle> {
    SourceScan::new(sources).ring_source_handles(ring)
}

fn curve_forward(curve: &Curve, start: [f64; 2], next: [f64; 2]) -> bool {
    // For circular geometry, determine direction directly from the
    // geometric traversal of the detected boundary. This avoids parameter
    // wrap-around choosing the major arc instead of the minor arc.
    match curve {
        Curve::Circle(circle) => {
            let ax = start[0] - circle.centre[0];
            let ay = start[1] - circle.centre[1];
            let bx = next[0] - circle.centre[0];
            let by = next[1] - circle.centre[1];

            ax * by - ay * bx >= 0.0
        }

        Curve::Arc(arc) => {
            let ax = start[0] - arc.centre[0];
            let ay = start[1] - arc.centre[1];
            let bx = next[0] - arc.centre[0];
            let by = next[1] - arc.centre[1];

            ax * by - ay * bx >= 0.0
        }

        _ => {
            let a = curve.parameter_at(start);
            let b = curve.parameter_at(next);
            let mut delta = b - a;

            if curve.is_closed() {
                if delta > 0.5 {
                    delta -= 1.0;
                } else if delta < -0.5 {
                    delta += 1.0;
                }
            }

            delta >= 0.0
        }
    }
}

fn stored_arc_angles(start: f64, end: f64, counter_clockwise: bool, whole: bool) -> (f64, f64) {
    let stored_start = if counter_clockwise { start } else { -start }
        .rem_euclid(std::f64::consts::TAU);
    let sweep = if whole {
        std::f64::consts::TAU
    } else if counter_clockwise {
        (end - start).rem_euclid(std::f64::consts::TAU)
    } else {
        (start - end).rem_euclid(std::f64::consts::TAU)
    };
    (stored_start, stored_start + sweep)
}

fn exact_boundary_edge(
    curve: Option<&Curve>,
    start: [f64; 2],
    end: [f64; 2],
    next: [f64; 2],
    whole_curve: bool,
) -> codec::entities::BoundaryEdge {
    use codec::entities::{
        BoundaryEdge, CircularArcEdge, EllipticArcEdge, LineEdge, SplineEdge,
    };
    use codec::types::{Vector2, Vector3};

    let Some(curve) = curve else {
        return BoundaryEdge::Line(LineEdge {
            start: Vector2::new(start[0], start[1]),
            end: Vector2::new(end[0], end[1]),
        });
    };
    let forward = curve_forward(curve, start, next);
    match curve {
        Curve::Line(_) => BoundaryEdge::Line(LineEdge {
            start: Vector2::new(start[0], start[1]),
            end: Vector2::new(end[0], end[1]),
        }),
        Curve::Circle(circle) => {
            let true_start = (start[1] - circle.centre[1]).atan2(start[0] - circle.centre[0]);
            let true_end = (end[1] - circle.centre[1]).atan2(end[0] - circle.centre[0]);
            let (start_angle, end_angle) =
                stored_arc_angles(true_start, true_end, forward, whole_curve);
            BoundaryEdge::CircularArc(CircularArcEdge {
                center: Vector2::new(circle.centre[0], circle.centre[1]),
                radius: circle.radius,
                start_angle,
                end_angle,
                counter_clockwise: forward,
            })
        }
        Curve::Arc(arc) => {
            let true_start = (start[1] - arc.centre[1]).atan2(start[0] - arc.centre[0]);
            let true_end = (end[1] - arc.centre[1]).atan2(end[0] - arc.centre[0]);
            let (start_angle, end_angle) =
                stored_arc_angles(true_start, true_end, forward, whole_curve);
            BoundaryEdge::CircularArc(CircularArcEdge {
                center: Vector2::new(arc.centre[0], arc.centre[1]),
                radius: arc.radius,
                start_angle,
                end_angle,
                counter_clockwise: forward,
            })
        }
        Curve::Ellipse(arc) => {
            let ellipse = arc.ellipse;
            let true_start = arc.start_parameter + curve.parameter_at(start) * arc.sweep();
            let true_end = arc.start_parameter + curve.parameter_at(end) * arc.sweep();
            let (start_parameter, end_parameter) =
                stored_arc_angles(true_start, true_end, forward, whole_curve);
            BoundaryEdge::EllipticArc(EllipticArcEdge {
                center: Vector2::new(ellipse.centre[0], ellipse.centre[1]),
                major_axis_endpoint: Vector2::new(
                    ellipse.major_axis[0] * ellipse.major_radius,
                    ellipse.major_axis[1] * ellipse.major_radius,
                ),
                minor_axis_ratio: ellipse.minor_radius / ellipse.major_radius,
                start_angle: start_parameter,
                end_angle: end_parameter,
                counter_clockwise: forward,
            })
        }
        Curve::Nurbs(source) => {
            let trimmed = if whole_curve {
                Some(if forward { source.clone() } else { source.reversed() })
            } else {
                source.trimmed(source.parameter_at(start), source.parameter_at(end))
            };
            let Some(trimmed) = trimmed else {
                return BoundaryEdge::Line(LineEdge {
                    start: Vector2::new(start[0], start[1]),
                    end: Vector2::new(end[0], end[1]),
                });
            };
            let rational = trimmed.is_rational();
            BoundaryEdge::Spline(SplineEdge {
                degree: trimmed.degree() as i32,
                rational,
                periodic: trimmed.is_closed(),
                knots: trimmed.knots().to_vec(),
                control_points: trimmed
                    .control_points()
                    .iter()
                    .zip(trimmed.weights())
                    .map(|(point, weight)| {
                        Vector3::new(point[0], point[1], if rational { *weight } else { 1.0 })
                    })
                    .collect(),
                fit_points: Vec::new(),
                start_tangent: Vector2::new(0.0, 0.0),
                end_tangent: Vector2::new(0.0, 0.0),
            })
        }
        Curve::Polyline(_) | Curve::Ray(_) | Curve::XLine(_) => {
            BoundaryEdge::Line(LineEdge {
                start: Vector2::new(start[0], start[1]),
                end: Vector2::new(end[0], end[1]),
            })
        }
    }
}

/// The boundary path bits AutoCAD writes for a loop `depth` levels deep in its
/// hatch: the outer loop is External (1), the islands directly inside it are
/// Outermost (16), and deeper loops carry neither. A loop traced from source
/// objects is Derived (4). Polyline (2) is not set here: a loop that is one closed polyline
/// gets it from its polyline edge (`exact_hatch_paths`), and the other loops keep their exact
/// source edges.
pub(crate) fn loop_path_bits(depth: usize, derived: bool) -> u32 {
    use codec::entities::BoundaryPathFlags;
    let mut bits = 0;
    if depth == 0 {
        bits |= BoundaryPathFlags::EXTERNAL.bits();
    } else if depth == 1 {
        bits |= BoundaryPathFlags::OUTERMOST.bits();
    }
    if derived {
        bits |= BoundaryPathFlags::DERIVED.bits();
    }
    bits
}

/// Sets each loop's nesting bits from its depth among the hatch's loops, as
/// [`loop_path_bits`] does: the outer loop is External, the islands in it Outermost, and
/// deeper loops carry neither. The other bits are kept.
pub(crate) fn renest_loop_flags(
    paths: &mut [codec::entities::BoundaryPath],
) -> Result<(), ChordLimit> {
    use codec::entities::BoundaryPathFlags;
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::with_capacity(paths.len());
    for path in paths.iter() {
        rings.push(hatch_path_ring(path)?.unwrap_or_default());
    }
    let depths = kernel::geom2d::ring_nesting_depths(&rings);
    let nesting = BoundaryPathFlags::EXTERNAL.bits() | BoundaryPathFlags::OUTERMOST.bits();
    for (path, depth) in paths.iter_mut().zip(depths) {
        let bits = (path.flags.bits() & !nesting) | loop_path_bits(depth, false);
        path.flags = BoundaryPathFlags::from_bits(bits);
    }
    Ok(())
}

/// The closed polyline a derived loop traces, when the loop's points are that polyline's
/// vertices, one for one: the loop is the polyline. Its (x, y, bulge) vertices are returned.
fn traced_polyline(
    points: &[[f64; 2]],
    sources: &rustc_hash::FxHashMap<codec::Handle, BoundarySource>,
    tolerance: f64,
) -> Option<Vec<[f64; 3]>> {
    sources
        .values()
        .flat_map(|source| source.polyline_loops.iter())
        .find(|vertices| {
            vertices.len() == points.len()
                && points.iter().all(|point| {
                    vertices
                        .iter()
                        .any(|vertex| (vertex[0] - point[0]).hypot(vertex[1] - point[1]) <= tolerance)
                })
        })
        .cloned()
}

/// A closed polyline boundary edge from (x, y, bulge) vertices.
fn polyline_edge(vertices: &[[f64; 3]]) -> codec::entities::BoundaryEdge {
    let mut edge = codec::entities::PolylineEdge::new(Vec::new(), true);
    for vertex in vertices {
        edge.add_vertex(codec::types::Vector2::new(vertex[0], vertex[1]), vertex[2]);
    }
    codec::entities::BoundaryEdge::Polyline(edge)
}

/// Rebuild detected rings from exact source curves. `depths` gives each ring's
/// nesting depth among the rings of its hatch (0 for an outer loop).
pub(crate) fn exact_hatch_paths(
    rings: &[Vec<[f64; 2]>],
    depths: &[usize],
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    tolerance: f64,
) -> Vec<codec::entities::BoundaryPath> {
    exact_hatch_paths_scanned(rings, depths, &SourceScan::new(sources), tolerance)
}

/// [`exact_hatch_paths`] over a scan the caller already built, for callers that
/// rebuild paths for several ring sets from one drawing.
pub(crate) fn exact_hatch_paths_scanned(
    rings: &[Vec<[f64; 2]>],
    depths: &[usize],
    scan: &SourceScan,
    tolerance: f64,
) -> Vec<codec::entities::BoundaryPath> {
    use codec::entities::{BoundaryPath, BoundaryPathFlags};

    let sources = scan.sources;
    rings
        .iter()
        .enumerate()
        .flat_map(|(ring_index, ring)| {
            let (points, curves) = refined_boundary_ring(ring, scan, tolerance);
            let count = points.len();
            if count < 3 {
                return Vec::new();
            }
            let handles = scan.ring_source_handles(ring);
            // A ring without a depth records no nesting bit.
            let depth = depths.get(ring_index).copied().unwrap_or(usize::MAX);
            // A TEXT island's box is AutoCAD's TEXTBOX loop: its outermost bit as an island,
            // the TEXTBOX bit, and no derived bit (AutoCAD writes 24).
            let text_box = is_text_box_ring(ring, &handles, sources);
            // An ATTRIB box is a TEXTBOX loop as well, and AutoCAD writes it again as a derived polyline.
            let attribute_box = is_attribute_box_ring(ring, &handles, sources);
            let mut bits = loop_path_bits(depth, !handles.is_empty() && !text_box && !attribute_box);
            if text_box || attribute_box {
                bits |= BoundaryPathFlags::TEXTBOX.bits();
            }
            let mut path = BoundaryPath::with_flags(BoundaryPathFlags::from_bits(bits));

            // A derived loop that is one closed polyline keeps that polyline's own vertices and
            // bulges; the path then carries the polyline bit, as AutoCAD writes it (7, or 22 as an
            // island). A block's content polyline is traced the same way.
            let traced = (!handles.is_empty() && !text_box && !attribute_box)
                .then(|| traced_polyline(&points, sources, tolerance))
                .flatten();
            let all_same = curves.first().is_some_and(|first| {
                first.is_some() && curves.iter().all(|curve| curve == first)
            });
            if let Some(vertices) = traced {
                path.add_edge(polyline_edge(&vertices));
            } else if all_same {
                let curve = curves[0].as_ref();
                path.add_edge(exact_boundary_edge(
                    curve,
                    points[0],
                    points[0],
                    points[1],
                    true,
                ));
            } else {
                let start_index = (0..count)
                    .find(|index| curves[*index] != curves[(*index + count - 1) % count])
                    .unwrap_or(0);
                let mut consumed = 0usize;
                while consumed < count {
                    let edge_index = (start_index + consumed) % count;
                    let curve = curves.get(edge_index).and_then(Option::as_ref);
                    let mut length = 1usize;
                    if curve.is_some() {
                        while consumed + length < count
                            && curves[(edge_index + length) % count].as_ref() == curve
                        {
                            length += 1;
                        }
                    }
                    let end_index = (edge_index + length) % count;
                    path.add_edge(exact_boundary_edge(
                        curve,
                        points[edge_index],
                        points[end_index],
                        points[(edge_index + 1) % count],
                        false,
                    ));
                    consumed += length;
                }
            }
            if !attribute_box {
                for handle in handles {
                    path.add_boundary_handle(handle);
                }
                return vec![path];
            }
            // AutoCAD writes an ATTRIB box as a derived polyline first (flags 22): its area comes off the
            // hatch. The TEXTBOX loop (flags 24) follows and takes nothing off.
            let vertices = points
                .iter()
                .map(|point| codec::types::Vector2::new(point[0], point[1]))
                .collect();
            let mut derived = BoundaryPath::with_flags(BoundaryPathFlags::from_bits(
                loop_path_bits(depth, true) | BoundaryPathFlags::POLYLINE.bits(),
            ));
            derived.add_edge(codec::entities::BoundaryEdge::Polyline(
                codec::entities::PolylineEdge::new(vertices, true),
            ));
            for handle in &handles {
                derived.add_boundary_handle(*handle);
            }
            for handle in handles {
                path.add_boundary_handle(handle);
            }
            vec![derived, path]
        })
        .collect()
}

/// One segment of a hatch boundary on its plane, from `start` to `end`. A bulge of
/// zero is a straight line; otherwise it is the arc of the polyline vertex bulge,
/// positive counter-clockwise.
#[derive(Clone, Copy)]
struct BulgeSegment {
    start: [f64; 2],
    end: [f64; 2],
    bulge: f64,
}

impl BulgeSegment {
    fn reversed(self) -> Self {
        Self {
            start: self.end,
            end: self.start,
            bulge: -self.bulge,
        }
    }
}

/// The segments one hatch edge runs along, in the edge's own direction. Lines,
/// arcs and polyline edges keep their exact geometry; an ellipse or spline has no
/// bulge form, so it is refined to chords at the HATCH chord tolerance.
fn hatch_edge_segments(
    edge: &codec::entities::BoundaryEdge,
) -> Result<Option<Vec<BulgeSegment>>, ChordLimit> {
    let Some(curve) = crate::entities::hatch::edge_curve(edge) else {
        return Ok(None);
    };
    let mut segments = Vec::new();
    match &curve {
        Curve::Line(line) => segments.push(BulgeSegment {
            start: line.start,
            end: line.end,
            bulge: 0.0,
        }),
        Curve::Arc(arc) => {
            let point = |angle: f64| {
                [
                    arc.centre[0] + arc.radius * angle.cos(),
                    arc.centre[1] + arc.radius * angle.sin(),
                ]
            };
            let (start, sweep) = (arc.start_angle, arc.sweep());
            if sweep >= std::f64::consts::TAU - 1.0e-12 {
                // A whole circle is two half turns, each a bulge of one.
                let half = std::f64::consts::PI;
                segments.push(BulgeSegment {
                    start: point(start),
                    end: point(start + half),
                    bulge: 1.0,
                });
                segments.push(BulgeSegment {
                    start: point(start + half),
                    end: point(start + std::f64::consts::TAU),
                    bulge: 1.0,
                });
            } else {
                segments.push(BulgeSegment {
                    start: point(start),
                    end: point(start + sweep),
                    bulge: (sweep / 4.0).tan(),
                });
            }
        }
        Curve::Polyline(polyline) => {
            let count = polyline.vertices.len();
            let steps = if polyline.closed { count } else { count.saturating_sub(1) };
            for k in 0..steps {
                let (a, b) = (&polyline.vertices[k], &polyline.vertices[(k + 1) % count]);
                segments.push(BulgeSegment {
                    start: a.position,
                    end: b.position,
                    bulge: a.bulge,
                });
            }
        }
        other => {
            let points = other.tessellate_within_checked(curve_chord_tolerance(other))?;
            segments.extend(points.windows(2).map(|pair| BulgeSegment {
                start: pair[0],
                end: pair[1],
                bulge: 0.0,
            }));
        }
    }
    Ok(segments
        .iter()
        .all(|segment| {
            segment.bulge.is_finite()
                && segment
                    .start
                    .iter()
                    .chain(segment.end.iter())
                    .all(|value| value.is_finite())
        })
        .then_some(segments))
}

/// The edges of one path joined into one loop. Each edge is placed in the
/// direction it runs, attached at whichever end lies nearest the loop. A join
/// within the weld tolerance is taken as coincident; a wider one is closed by a
/// straight segment, as the chord chain does.
fn chain_bulge_segments(edges: Vec<Vec<BulgeSegment>>) -> Vec<BulgeSegment> {
    let mut pending: Vec<Option<Vec<BulgeSegment>>> = edges
        .into_iter()
        .filter(|segments| !segments.is_empty())
        .map(Some)
        .collect();
    let Some(first) = pending.first_mut().and_then(Option::take) else {
        return Vec::new();
    };
    let mut chain: std::collections::VecDeque<BulgeSegment> = first.into();
    let squared = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    loop {
        let (Some(head), Some(tail)) = (chain.front().map(|s| s.start), chain.back().map(|s| s.end))
        else {
            break;
        };
        // (squared gap, edge index, placed reversed, attached at the front)
        let mut best: Option<(f64, usize, bool, bool)> = None;
        for (index, slot) in pending.iter().enumerate() {
            let Some(segments) = slot else {
                continue;
            };
            let first_start = segments[0].start;
            let last_end = segments[segments.len() - 1].end;
            for (gap, reversed, front) in [
                (squared(tail, first_start), false, false),
                (squared(tail, last_end), true, false),
                (squared(head, last_end), false, true),
                (squared(head, first_start), true, true),
            ] {
                if best.map_or(true, |(nearest, ..)| gap < nearest) {
                    best = Some((gap, index, reversed, front));
                }
            }
        }
        let Some((_, index, reversed, front)) = best else {
            break;
        };
        let Some(mut segments) = pending[index].take() else {
            break;
        };
        if reversed {
            segments = segments.into_iter().rev().map(BulgeSegment::reversed).collect();
        }
        if front {
            let end = segments[segments.len() - 1].end;
            if distance(end, head) > WELD_TOLERANCE {
                segments.push(BulgeSegment {
                    start: end,
                    end: head,
                    bulge: 0.0,
                });
            }
            for segment in segments.into_iter().rev() {
                chain.push_front(segment);
            }
        } else {
            let start = segments[0].start;
            if distance(tail, start) > WELD_TOLERANCE {
                chain.push_back(BulgeSegment {
                    start: tail,
                    end: start,
                    bulge: 0.0,
                });
            }
            chain.extend(segments);
        }
    }
    if let (Some(head), Some(tail)) = (chain.front().map(|s| s.start), chain.back().map(|s| s.end)) {
        if distance(tail, head) > WELD_TOLERANCE {
            chain.push_back(BulgeSegment {
                start: tail,
                end: head,
                bulge: 0.0,
            });
        }
    }
    chain.into()
}

/// One hatch path as a closed polyline on the hatch plane (plane-local points).
/// Every arc stays an arc: a vertex bulge takes the arc's own sweep, so a circle of
/// radius R is two bulge-one vertices on it. `Ok(None)` when an edge has no geometry
/// or the path does not make a loop of at least two segments; `Err` when a curve
/// cannot be drawn to its tolerance.
pub(crate) fn hatch_path_polyline(
    path: &codec::entities::BoundaryPath,
) -> Result<Option<codec::entities::LwPolyline>, ChordLimit> {
    let mut edges = Vec::with_capacity(path.edges.len());
    for edge in &path.edges {
        let Some(mut segments) = hatch_edge_segments(edge)? else {
            return Ok(None);
        };
        segments.retain(|segment| distance(segment.start, segment.end) > WELD_TOLERANCE);
        edges.push(segments);
    }
    let segments = chain_bulge_segments(edges);
    if segments.len() < 2 {
        return Ok(None);
    }
    let mut polyline = codec::entities::LwPolyline::new();
    polyline.is_closed = true;
    polyline.vertices = segments
        .iter()
        .map(|segment| {
            let mut vertex = codec::entities::LwVertex::new(codec::types::Vector2::new(
                segment.start[0],
                segment.start[1],
            ));
            vertex.bulge = segment.bulge;
            vertex
        })
        .collect();
    Ok(Some(polyline))
}

/// Every path of `hatch` as a closed polyline on `plane`, in path order. `Ok(None)`
/// when any path has no loop of exact segments; `Err` when a curve cannot be drawn
/// to its tolerance.
pub(crate) fn hatch_boundary_polylines(
    hatch: &codec::entities::Hatch,
    plane: WorkingPlane,
) -> Result<Option<Vec<codec::EntityType>>, ChordLimit> {
    let mut entities = Vec::with_capacity(hatch.paths.len());
    for path in &hatch.paths {
        let Some(polyline) = hatch_path_polyline(path)? else {
            return Ok(None);
        };
        entities.push(plane.place_entity(codec::EntityType::LwPolyline(polyline)));
    }
    Ok(Some(entities))
}

fn edge_curve(edge: Line, scan: &SourceScan, tolerance: f64) -> Option<Curve> {
    let edge_length = (edge.end[0] - edge.start[0]).hypot(edge.end[1] - edge.start[1]);
    let mut found = Vec::new();
    scan.segment_tree
        .query(scan.window(edge, tolerance), &mut found);
    found.sort_unstable();
    let mut best = None;
    let mut best_overlap = 0.0;
    for item in found {
        let (ordinal, segment) = scan.segments[item as usize];
        if let SegmentCrossing::Overlap { a, .. } =
            segment_crossing(edge, segment, Tolerance::new(tolerance))
        {
            let overlap = (a[1] - a[0]).abs() * edge_length;
            if overlap > best_overlap {
                best = Some(ordinal);
                best_overlap = overlap;
            }
        }
    }
    // Both ends must lie on the curve: a closing edge that only starts at a
    // curve's end is a line of its own, not that curve.
    let error = |item: u32| {
        let curve = scan.curves[item as usize].1;
        distance_to(curve, edge.start) + distance_to(curve, edge.end)
    };
    let item = match best {
        // The curves of the source the edge runs along: the one nearest both ends.
        Some(ordinal) => scan.curve_tree.cheapest(
            |bounds| box_distance(bounds, edge.start) + box_distance(bounds, edge.end),
            |item| (scan.curves[item as usize].0 == ordinal).then(|| error(item)),
        ),
        None => {
            let mut found = Vec::new();
            scan.curve_tree
                .query(scan.window(edge, tolerance), &mut found);
            found.sort_unstable();
            found
                .into_iter()
                .filter(|&item| {
                    let curve = scan.curves[item as usize].1;
                    distance_to(curve, edge.start).max(distance_to(curve, edge.end))
                        <= tolerance * 4.0
                })
                .min_by(|&left, &right| error(left).total_cmp(&error(right)))
        }
    };
    item.map(|item| scan.curves[item as usize].1.clone())
}

fn nearest_crossing(a: &Curve, b: &Curve, point: [f64; 2], tolerance: f64) -> Option<[f64; 2]> {
    intersect(a, b, Tolerance::new(tolerance))
        .into_iter()
        .min_by(|left, right| {
            let distance = |candidate: [f64; 2]| {
                (candidate[0] - point[0]).hypot(candidate[1] - point[1])
            };
            distance(left.point).total_cmp(&distance(right.point))
        })
        .map(|crossing| crossing.point)
}

fn project_to_curve(curve: &Curve, point: [f64; 2]) -> [f64; 2] {
    closest_point(curve, point).point
}

fn refined_boundary_ring(
    ring: &[[f64; 2]],
    scan: &SourceScan,
    tolerance: f64,
) -> (Vec<[f64; 2]>, Vec<Option<Curve>>) {
    let count = ring.len();
    if count < 3 {
        return (ring.to_vec(), Vec::new());
    }
    let edge_curves: Vec<_> = (0..count)
        .map(|index| {
            edge_curve(
                Line {
                    start: ring[index],
                    end: ring[(index + 1) % count],
                },
                scan,
                tolerance,
            )
        })
        .collect();
    let points = (0..count)
        .map(|index| {
            let point = ring[index];
            let incoming = edge_curves[(index + count - 1) % count].as_ref();
            let outgoing = edge_curves[index].as_ref();
            match (incoming, outgoing) {
                (Some(a), Some(b)) if a != b => nearest_crossing(a, b, point, tolerance)
                    .unwrap_or_else(|| project_to_curve(b, point)),
                (Some(curve), _) | (_, Some(curve)) => project_to_curve(curve, point),
                _ => point,
            }
        })
        .collect();
    (points, edge_curves)
}

/// The signed turn from `from` to `to`, in `[-pi, pi)`. The kernel fold is
/// `(-pi, pi]`, so it is taken on the reversed turn: an exact half turn keeps
/// the negative sign this edge bulge has always had.
fn normalized_delta(from: f64, to: f64) -> f64 {
    -normalize_signed(from - to)
}

fn curve_edge_bulge(curve: &Curve, start: [f64; 2], end: [f64; 2]) -> f64 {
    let direct = match curve {
        Curve::Circle(circle) => Some((circle.centre, circle.radius)),
        Curve::Arc(arc) => Some((arc.centre, arc.radius)),
        _ => None,
    };
    if let Some((centre, radius)) = direct {
        if radius.abs() <= 1.0e-12 {
            return 0.0;
        }
        let start_angle = (start[1] - centre[1]).atan2(start[0] - centre[0]);
        let end_angle = (end[1] - centre[1]).atan2(end[0] - centre[0]);
        return (normalized_delta(start_angle, end_angle) * 0.25).tan();
    }
    0.0
}

fn boundary_polyline(
    ring: &[[f64; 2]],
    plane: WorkingPlane,
    scan: &SourceScan,
    tolerance: f64,
) -> Option<EntityType> {
    let (points, edge_curves) = refined_boundary_ring(ring, scan, tolerance);
    if points.len() < 3 {
        return None;
    }
    let mut polyline = codec::entities::LwPolyline::new();
    polyline.is_closed = true;
    polyline.vertices = points
        .iter()
        .enumerate()
        .map(|(index, point)| {
            let mut vertex = codec::entities::LwVertex::new(codec::types::Vector2::new(
                point[0], point[1],
            ));
            vertex.bulge = edge_curves
                .get(index)
                .and_then(|curve| curve.as_ref())
                .map(|curve| {
                    curve_edge_bulge(curve, *point, points[(index + 1) % points.len()])
                })
                .unwrap_or(0.0);
            vertex
        })
        .collect();
    Some(plane.place_entity(EntityType::LwPolyline(polyline)))
}

pub(crate) fn boundary_polyline_entities(
    regions: &[Vec<Vec<[f64; 2]>>],
    plane: WorkingPlane,
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    tolerance: f64,
) -> Vec<EntityType> {
    let mut rings = Vec::new();
    for ring in regions.iter().flat_map(|region| region.iter()) {
        if !rings.iter().any(|existing| *existing == ring) {
            rings.push(ring);
        }
    }
    let scan = SourceScan::new(sources);
    rings
        .into_iter()
        .filter_map(|ring| boundary_polyline(ring, plane, &scan, tolerance))
        .collect()
}

pub(crate) fn boundary_entities_from_sources(
    rings: &[Vec<[f64; 2]>],
    plane: WorkingPlane,
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    tolerance: f64,
) -> Vec<EntityType> {
    let scan = SourceScan::new(sources);
    rings
        .iter()
        .filter_map(|ring| boundary_polyline(ring, plane, &scan, tolerance))
        .collect()
}

/// The HATCHEDIT line that names the objects Add boundaries skipped, by handle. Empty when none.
pub(crate) fn skipped_objects_message(skipped: &[Handle]) -> String {
    if skipped.is_empty() {
        return String::new();
    }
    let names: Vec<String> = skipped.iter().map(|handle| format!("{:X}", handle.value())).collect();
    format!(
        "Skipped {} object(s) that are not closed boundaries or already boundaries: {}.",
        skipped.len(),
        names.join(", ")
    )
}

/// A duplicated associative hatch must follow the duplicated boundary, not the
/// source one — otherwise editing the source regenerates the duplicate onto
/// the source's outline and it seems to vanish. A path whose boundary was not
/// duplicated along loses its association. `handle_map` maps source handles
/// to their duplicates (COPY and paste both build one). (#1370)
pub(crate) fn remap_hatch_associations(
    doc: &mut codec::CadDocument,
    handle_map: &rustc_hash::FxHashMap<Handle, Handle>,
) -> bool {
    let mut touched = false;
    for &copy in handle_map.values() {
        let Some(EntityType::Hatch(hatch)) = doc.get_entity_mut(copy) else {
            continue;
        };
        if !hatch.is_associative {
            continue;
        }
        for path in &mut hatch.paths {
            if path.boundary_handles.iter().all(|source| handle_map.contains_key(source)) {
                for source in &mut path.boundary_handles {
                    *source = handle_map[source];
                }
            } else {
                path.boundary_handles.clear();
            }
        }
        hatch.is_associative = hatch.paths.iter().any(|path| !path.boundary_handles.is_empty());
        touched = true;
    }
    touched
}

impl Scene {
    /// Drain the associations lost since the last call (see [`AssociationLosses`]).
    pub fn take_association_losses(&mut self) -> AssociationLosses {
        std::mem::take(&mut self.association_losses)
    }

    /// Mark a live grip drag step. While set, a boundary that is momentarily
    /// open keeps its hatch association and last edges and records nothing;
    /// the committed refresh decides on release. Clear it before committing.
    pub(crate) fn set_association_preview(&mut self, preview: bool) {
        self.association_preview = preview;
    }

    /// The associative hatches that depend on `handles`, as they are now. A
    /// grip gesture takes this snapshot at its start so that its commit can
    /// record the hatch's before-image, and its cancel can put it back.
    pub(crate) fn associative_hatch_originals(
        &self,
        handles: &[Handle],
    ) -> Vec<(Handle, EntityType)> {
        let changed: rustc_hash::FxHashSet<Handle> = handles.iter().copied().collect();
        self.associative_hatch_dependents(&changed)
            .into_iter()
            .filter_map(|handle| {
                self.document
                    .get_entity(handle)
                    .cloned()
                    .map(|entity| (handle, entity))
            })
            .collect()
    }

    pub(crate) fn replace_hatch_association(&mut self,handle:Handle,paths:Vec<codec::entities::BoundaryPath>) {
        let Some(EntityType::Hatch(hatch))=self.document.get_entity_mut(handle) else{return;};
        hatch.paths=paths;
        Self::refresh_hatch_seeds(hatch);
        hatch.is_associative=true;
        self.associative_hatch_source_cache.borrow_mut().take();
        self.refresh_fill_model(handle);
    }

    /// HATCHEDIT's loop edit: the hatch's boundary paths become `paths`, associative when any
    /// of them is bound to source objects, and the fill is rebuilt from them.
    pub(crate) fn set_hatch_loops(
        &mut self,
        handle: Handle,
        paths: Vec<codec::entities::BoundaryPath>,
    ) {
        let Some(EntityType::Hatch(hatch)) = self.document.get_entity_mut(handle) else {
            return;
        };
        hatch.is_associative = paths.iter().any(|path| !path.boundary_handles.is_empty());
        hatch.paths = paths;
        Self::refresh_hatch_seeds(hatch);
        self.associative_hatch_source_cache.borrow_mut().take();
        self.refresh_fill_model(handle);
    }

    /// COPY's half of [`remap_hatch_associations`], plus the cache it feeds.
    pub(crate) fn copy_hatch_associations(
        &mut self,
        handle_map: &rustc_hash::FxHashMap<Handle, Handle>,
    ) {
        if remap_hatch_associations(&mut self.document, handle_map) {
            self.associative_hatch_source_cache.borrow_mut().take();
        }
    }

    /// HATCHEDIT Add boundaries: each selected object that bounds a closed region on the hatch's
    /// plane becomes a loop of its own, associated with that object alone, as AutoCAD 2027 does (a
    /// rectangle with one island and a circle added make three loops, each with one source). The
    /// loops are appended, so the loops the hatch has keep their own associations. Objects that are
    /// open, unbounded, off the plane, or already boundaries are skipped and returned, and the rest
    /// are added. When nothing can be added, nothing changes and the skipped objects are named in
    /// the error.
    pub(crate) fn add_hatch_boundary_objects(
        &mut self,
        hatch_handle: Handle,
        handles: &[Handle],
    ) -> Result<(usize, Vec<Handle>), String> {
        let Some(EntityType::Hatch(hatch)) = self.document.get_entity(hatch_handle) else {
            return Err("HATCHEDIT: hatch entity not found.".to_string());
        };
        let storage = crate::entities::curve::ocs_plane(hatch.normal, hatch.elevation);
        let plane = WorkingPlane::new(
            glam::DVec3::from_array(storage.origin),
            glam::DVec3::from_array(storage.x_axis),
            glam::DVec3::from_array(storage.y_axis),
        );
        let mut paths = hatch.paths.clone();
        let sources = self
            .boundary_sources_on_plane(plane, WELD_TOLERANCE)
            .map_err(|limit| chord_limit_message("HATCHEDIT", &limit))?;
        let mut added = 0;
        let mut skipped = Vec::new();
        for &handle in handles
            .iter()
            .filter(|handle| handle.is_valid() && **handle != hatch_handle)
        {
            if paths.iter().any(|path| path.boundary_handles.contains(&handle)) {
                skipped.push(handle);
                continue;
            }
            let Some(source) = sources.get(&handle) else {
                skipped.push(handle);
                continue;
            };
            let single: rustc_hash::FxHashMap<Handle, BoundarySource> =
                std::iter::once((handle, source.clone())).collect();
            let rings = boundary_faces(&single, WELD_TOLERANCE);
            let depths = kernel::geom2d::ring_nesting_depths(&rings);
            let loops = exact_hatch_paths(&rings, &depths, &single, WELD_TOLERANCE);
            if rings.is_empty()
                || loops.len() != rings.len()
                || loops.iter().any(|path| path.boundary_handles.is_empty())
            {
                skipped.push(handle);
                continue;
            }
            added += loops.len();
            paths.extend(loops);
        }
        if added == 0 {
            return Err(format!(
                "HATCHEDIT: no selected object can be added. {}",
                skipped_objects_message(&skipped)
            ));
        }
        renest_loop_flags(&mut paths).map_err(|limit| chord_limit_message("HATCHEDIT", &limit))?;
        self.set_hatch_loops(hatch_handle, paths);
        Ok((added, skipped))
    }

    /// HATCHEDIT Remove boundaries: each island loop whose source is one of the selected objects
    /// is removed, and the remaining loops are re-nested. Only island loops can be removed, as in
    /// AutoCAD: when a selected object is not the source of an island (the outer boundary, or no
    /// loop at all), nothing changes and the refusal is returned.
    pub(crate) fn remove_hatch_boundary_handles(
        &mut self,
        hatch_handle: Handle,
        handles: &[Handle],
    ) -> Result<usize, String> {
        let Some(EntityType::Hatch(hatch)) = self.document.get_entity(hatch_handle) else {
            return Err("HATCHEDIT: hatch entity not found.".to_string());
        };
        let island_source = |handle: &Handle| {
            hatch.paths.iter().any(|path| {
                !path.flags.is_external() && path.boundary_handles.contains(handle)
            })
        };
        if handles
            .iter()
            .filter(|handle| handle.is_valid())
            .any(|handle| !island_source(handle))
        {
            return Err("Object selected is not a derived island.".to_string());
        }
        let mut paths = hatch.paths.clone();
        let before = paths.len();
        paths.retain(|path| {
            path.flags.is_external()
                || !path.boundary_handles.iter().any(|source| handles.contains(source))
        });
        let removed = before - paths.len();
        if removed == 0 {
            return Err("Object selected is not a derived island.".to_string());
        }
        renest_loop_flags(&mut paths).map_err(|limit| chord_limit_message("HATCHEDIT", &limit))?;
        self.set_hatch_loops(hatch_handle, paths);
        Ok(removed)
    }

    /// A boundary source split into pieces (TRIM, BREAK): every associative
    /// hatch bounded by `old` is bounded by all of `pieces` instead, so the
    /// region survives `old` being erased.
    pub(crate) fn split_hatch_source(&mut self, old: Handle, pieces: &[Handle]) {
        if pieces.is_empty() {
            return;
        }
        let dependents = self.associative_hatch_dependents(&std::iter::once(old).collect());
        if dependents.is_empty() {
            return;
        }
        for &hatch_handle in &dependents {
            if self.is_recording_undo() {
                let before = self.document.get_entity_arc(hatch_handle);
                self.record_undo_before(hatch_handle, before);
            }
            let Some(EntityType::Hatch(hatch)) = self.document.get_entity_mut(hatch_handle) else {
                continue;
            };
            for path in &mut hatch.paths {
                if !path.boundary_handles.contains(&old) {
                    continue;
                }
                path.boundary_handles.retain(|source| *source != old);
                for &piece in pieces {
                    if !path.boundary_handles.contains(&piece) {
                        path.boundary_handles.push(piece);
                    }
                }
            }
        }
        self.associative_hatch_source_cache.borrow_mut().take();
        let changes: Vec<_> = pieces
            .iter()
            .map(|&piece| (piece, ChangeKind::Modified))
            .collect();
        let refreshed = self.refresh_associative_hatches(&changes);
        if !refreshed.is_empty() {
            self.bump_entities(&refreshed);
        }
    }

    /// Drops the removed hatches from the hatch-source index's dependent lists, and
    /// the sources no hatch depends on any more. The index keeps a removed boundary
    /// whose hatches are still there: the refresh of the same change reads those
    /// hatches from it. Nothing else in the index changes, so a removal leaves it
    /// exactly as a rebuild from the drawing would, without reading the drawing.
    pub(crate) fn forget_removed_hatch_sources(&self, changes: &[(Handle, ChangeKind)]) {
        let removed: rustc_hash::FxHashSet<Handle> = changes
            .iter()
            .filter(|(_, kind)| matches!(kind, ChangeKind::Removed))
            .map(|(handle, _)| *handle)
            .collect();
        if removed.is_empty() {
            return;
        }
        let mut cache = self.associative_hatch_source_cache.borrow_mut();
        let Some(index) = cache.as_mut() else {
            return;
        };
        index.retain(|_, dependents| {
            dependents.retain(|hatch| !removed.contains(hatch));
            !dependents.is_empty()
        });
    }

    fn associative_hatch_dependents(
        &self,
        changed: &rustc_hash::FxHashSet<Handle>,
    ) -> Vec<Handle> {
        if self.associative_hatch_source_cache.borrow().is_none() {
            let mut index: HashMap<Handle, Vec<Handle>> = HashMap::default();
            for entity in self.document.entities() {
                let EntityType::Hatch(hatch) = entity else {
                    continue;
                };
                if !hatch.is_associative {
                    continue;
                }
                for source in hatch
                    .paths
                    .iter()
                    .flat_map(|path| path.boundary_handles.iter().copied())
                {
                    let dependents = index.entry(source).or_default();
                    if !dependents.contains(&hatch.common.handle) {
                        dependents.push(hatch.common.handle);
                    }
                }
            }
            *self.associative_hatch_source_cache.borrow_mut() = Some(index);
        }
        let cache = self.associative_hatch_source_cache.borrow();
        let index = cache.as_ref().expect("associative hatch index");
        let mut handles = rustc_hash::FxHashSet::default();
        for source in changed {
            if let Some(dependents) = index.get(source) {
                handles.extend(dependents.iter().copied());
            }
        }
        handles.into_iter().collect()
    }

    pub(crate) fn refresh_associative_hatches(
        &mut self,
        changes: &[(Handle, ChangeKind)],
    ) -> Vec<(Handle, ChangeKind)> {
        if changes.is_empty() {
            return Vec::new();
        }
        let changed: rustc_hash::FxHashSet<_> =
            changes.iter().map(|(handle, _)| *handle).collect();
        let candidates: Vec<_> = self
            .associative_hatch_dependents(&changed)
            .into_iter()
            .filter_map(|handle| {
                let EntityType::Hatch(hatch) = self.document.get_entity(handle)? else {
                    return None;
                };
                // Seeds are read from the paths as they are before this edit:
                // they tell which face each path was, and the edit moves the
                // boundary away from its old place.
                let seeds = hatch
                    .paths
                    .iter()
                    .enumerate()
                    .map(|(index, path)| {
                        path.boundary_handles
                            .iter()
                            .any(|source| changed.contains(source))
                            .then(|| hatch_path_seed(&hatch.paths, index))
                            .flatten()
                    })
                    .collect::<Vec<_>>();
                Some((handle, hatch.clone(), seeds))
            })
            .collect();

        // The boundary sources depend on the working plane alone, and no candidate
        // rewrite changes a boundary source (hatches have no outline wire), so each
        // distinct plane is built once for the whole refresh.
        // `None` marks a plane whose boundary sources hit a chord limit: its hatches are not regenerated.
        let mut plane_sources: rustc_hash::FxHashMap<
            [u64; 4],
            Option<(
                WorkingPlane,
                rustc_hash::FxHashMap<Handle, BoundarySource>,
                Option<([f64; 2], [f64; 2])>,
            )>,
        > = rustc_hash::FxHashMap::default();
        for (_, hatch, _) in &candidates {
            let key = [
                hatch.normal.x.to_bits(),
                hatch.normal.y.to_bits(),
                hatch.normal.z.to_bits(),
                hatch.elevation.to_bits(),
            ];
            if plane_sources.contains_key(&key) {
                continue;
            }
            let storage = crate::entities::curve::ocs_plane(hatch.normal, hatch.elevation);
            let plane = WorkingPlane::new(
                glam::DVec3::from_array(storage.origin),
                glam::DVec3::from_array(storage.x_axis),
                glam::DVec3::from_array(storage.y_axis),
            );
            let all_sources = match self.boundary_sources_on_plane(plane, WELD_TOLERANCE) {
                Ok(sources) => sources,
                Err(limit) => {
                    self.association_losses.note_chord_limit(&limit);
                    plane_sources.insert(key, None);
                    continue;
                }
            };
            // Finite extents for clipping unbounded live sources (rays /
            // construction lines). `all_sources` already went through the same
            // clipping in `boundary_sources_on_plane`.
            let all_segments: Vec<Line> = all_sources
                .values()
                .flat_map(|source| source.segments.iter().copied())
                .collect();
            let clip_bounds = segments_bounds(&all_segments, WELD_TOLERANCE);
            plane_sources.insert(key, Some((plane, all_sources, clip_bounds)));
        }
        let mut refreshed = Vec::new();
        for (handle, mut hatch, seeds) in candidates {
            let key = [
                hatch.normal.x.to_bits(),
                hatch.normal.y.to_bits(),
                hatch.normal.z.to_bits(),
                hatch.elevation.to_bits(),
            ];
            let Some((plane, all_sources, clip_bounds)) = &plane_sources[&key] else {
                continue;
            };
            let (plane, clip_bounds) = (*plane, *clip_bounds);
            let mut modified = false;
            let mut association_changed = false;
            let mut association_lost = false;
            // Erasing one boundary detaches the whole hatch, not only the path it
            // bounded: AutoCAD keeps no loop associated once one source is gone
            // (KN1-070). Every loop keeps its geometry.
            let source_erased = hatch.paths.iter().any(|path| {
                path.boundary_handles.iter().any(|source| {
                    changed.contains(source) && self.document.get_entity(*source).is_none()
                })
            });
            if source_erased {
                for path in hatch.paths.iter_mut() {
                    path.boundary_handles.clear();
                }
                association_changed = true;
                association_lost = true;
                modified = true;
            }
            // A boundary curve past its chord limit stops this hatch's regeneration.
            let mut hatch_limit: Option<ChordLimit> = None;
            for (index, path) in hatch.paths.iter_mut().enumerate() {
                if !path
                    .boundary_handles
                    .iter()
                    .any(|source| changed.contains(source))
                {
                    continue;
                }
                let old_count = path.boundary_handles.len();
                path.boundary_handles
                    .retain(|source| self.document.get_entity(*source).is_some());
                let dropped = path.boundary_handles.len() != old_count;
                association_changed |= dropped;
                modified |= dropped;
                if path.boundary_handles.is_empty() {
                    // Every boundary of this path was erased. The path keeps its
                    // last geometry, unassociated; the hatch is kept.
                    association_lost = true;
                    continue;
                }
                let sources: rustc_hash::FxHashMap<_, _> = path
                    .boundary_handles
                    .iter()
                    .filter_map(|source| {
                        // Associative boundaries are explicit document references.
                        // During a grip drag their display wire can be preview-hidden,
                        // so prefer the live entity geometry over the resident wire cache.
                        let live = match self.document.get_entity(*source) {
                            Some(entity) => match entity_boundary_source_on_plane(
                                &self.document,
                                entity,
                                plane,
                                WELD_TOLERANCE,
                                clip_bounds,
                            ) {
                                Ok(geometry) => geometry,
                                Err(limit) => {
                                    hatch_limit.get_or_insert(limit);
                                    None
                                }
                            },
                            None => None,
                        };
                        let geometry = live.or_else(|| all_sources.get(source).cloned());

                        geometry.map(|geometry| (*source, geometry))
                    })
                    .collect();
                if hatch_limit.is_some() {
                    break;
                }
                let segments: Vec<_> = sources
                    .values()
                    .flat_map(|source| source.segments.iter().copied())
                    .collect();
                let faces = bounded_faces(&segments, Tolerance::new(WELD_TOLERANCE));
                let Some(face) = matching_face(&faces, seeds.get(index).copied().flatten()) else {
                    if self.association_preview {
                        // A live grip step has opened the boundary. Keep the
                        // association and the last closed edges; the committed
                        // refresh on release decides, and nothing is recorded.
                        continue;
                    }
                    // No face of the remaining boundaries is this path. Detach it
                    // rather than keep its edges attached to sources that no
                    // longer bound it.
                    path.boundary_handles.clear();
                    association_changed = true;
                    association_lost = true;
                    modified = true;
                    continue;
                };
                // Only the traced edges are taken back; the depth is the one
                // the path's own nesting bits record.
                let depth = if path.flags.is_external() {
                    0
                } else if path.flags.is_outermost() {
                    1
                } else {
                    usize::MAX
                };
                if let Some(exact) = exact_hatch_paths(
                    std::slice::from_ref(face),
                    &[depth],
                    &sources,
                    WELD_TOLERANCE,
                )
                .into_iter()
                .next()
                {
                    path.edges = exact.edges;
                    // The polyline bit follows the edges it describes, not the old ones.
                    path.flags.set_polyline(path.is_polyline());
                    modified = true;
                }
            }
            if let Some(limit) = hatch_limit {
                // The hatch keeps its last geometry and association; the limit is reported.
                self.association_losses.note_chord_limit(&limit);
                continue;
            }
            hatch.is_associative = hatch
                .paths
                .iter()
                .any(|path| !path.boundary_handles.is_empty());
            if !modified {
                continue;
            }
            Self::refresh_hatch_seeds(&mut hatch);
            if association_lost {
                self.association_losses.hatches.insert(handle);
            }
            if association_changed {
                self.associative_hatch_source_cache.borrow_mut().take();
            }
            if self.is_recording_undo() {
                let before = self.document.get_entity_arc(handle);
                self.record_undo_before(handle, before);
            }
            if let Some(slot) = self.document.get_entity_mut(handle) {
                *slot = EntityType::Hatch(hatch);
                self.refresh_fill_model(handle);
                refreshed.push((handle, ChangeKind::Modified));
            }
        }
        refreshed
    }

    /// Boundary candidates in the active working plane, with exact curves
    /// where the source entity exposes them.
    pub fn boundary_sources_on_plane(
        &self,
        plane: WorkingPlane,
        tolerance: f64,
    ) -> Result<rustc_hash::FxHashMap<Handle, BoundarySource>, ChordLimit> {
        let mut sources: rustc_hash::FxHashMap<Handle, BoundarySource> =
            rustc_hash::FxHashMap::default();
        let wires = if let Some(viewport) = self.active_viewport {
            self.model_wires_for_viewport_arc(viewport, 0.0)
        } else if self.current_layout == "Model" {
            let camera = self.camera.borrow().clone();
            self.model_tile_wires_arc(0, &camera, 1.0, 1.0)
        } else {
            self.paper_sheet_wires_arc()
        };
        // Each wire as the set holds it: an INSERT copy is built from its record for this call
        // alone (PF1-015 b4.7).
        wires.for_each_wire(|wire| {
            let Some(handle) = Self::handle_from_wire_name(&wire.name) else {
                return;
            };
            let segments = wire_segments_on_plane(wire, plane, tolerance);
            if segments.is_empty() {
                return;
            }
            sources
                .entry(handle)
                .or_insert_with(|| BoundarySource {
                    segments: Vec::new(),
                    curves: Vec::new(),
                    text_boxes: Vec::new(),
                    attribute_boxes: Vec::new(),
                    polyline_loops: Vec::new(),
                })
                .segments
                .extend(segments);
        });
        // TEXT and MTEXT islands: model-space text gets a source of its own, since text draws no wire.
        // Its box is the one TYREX draws (`text_island_box`, `mtext_island_box`), on a layer that shows.
        if self.active_viewport.is_none() && self.current_layout == "Model" {
            let model_space = self.model_space_block_handle();
            let text_handles: Vec<Handle> = self
                .document
                .entities()
                .filter(|entity| {
                    entity.common().owner_handle == model_space
                        && !self.layer_hidden(&entity.common().layer)
                })
                .filter(|entity| match entity {
                    EntityType::Text(text) => {
                        crate::entities::text::text_island_box(text, &self.document, 1.0).is_some()
                    }
                    EntityType::MText(mtext) => {
                        crate::entities::mtext::mtext_island_box(mtext, &self.document).is_some()
                    }
                    // An INSERT with visible attributes gets a source even when its block draws nothing.
                    EntityType::Insert(insert) => {
                        !attribute_island_corners(&self.document, insert).is_empty()
                    }
                    _ => false,
                })
                .map(|entity| entity.common().handle)
                .collect();
            for handle in text_handles {
                sources.entry(handle).or_insert_with(|| BoundarySource {
                    segments: Vec::new(),
                    curves: Vec::new(),
                    text_boxes: Vec::new(),
                    attribute_boxes: Vec::new(),
                    polyline_loops: Vec::new(),
                });
            }
        }
        // Finite extents of the wire geometry, so rays and infinite
        // construction lines clip to something real instead of tessellating
        // to a unit stub (see `live_segments_for_curves`).
        let all_wire_segments: Vec<Line> = sources
            .values()
            .flat_map(|source| source.segments.iter().copied())
            .collect();
        let bounds = segments_bounds(&all_wire_segments, tolerance);
        for (&handle, source) in &mut sources {
            let content = self
                .document
                .get_entity(handle)
                .map(|entity| plane_content(&self.document, entity, plane, tolerance))
                .unwrap_or_default();
            source.text_boxes = content.text_boxes;
            source.attribute_boxes = content.attribute_boxes;
            source.polyline_loops = content.polyline_loops;
            let curves = content.curves;

            // Associative hatch regeneration must use the entity's live geometry,
            // not a potentially one-frame-old display wire. Grip edits and STRETCH
            // mutate the document before the resident wire cache catches up.
            let live_segments = live_segments_for_curves(&curves, bounds, tolerance)?;

            if !live_segments.is_empty() {
                source.segments = live_segments;
                source.curves = curves;
            } else {
                // Fallback for entity types that do not expose usable native curves:
                // retain the existing display-wire geometry.
                source.curves = curves;
                source.curves.retain(|curve| {
                    source.segments.iter().any(|segment| {
                        distance_to(curve, segment.start).max(distance_to(curve, segment.end))
                            <= tolerance * 4.0
                    })
                });
            }
        }
        Ok(sources)
    }
}

/// Clip an unbounded curve (ray when `forward_only`, infinite line
/// otherwise) to a finite bounding box, so it can participate in face
/// detection. Returns `None` when the direction is degenerate, when the
/// curve misses the box, or when the clipped piece is shorter than
/// `tolerance` and could never close a face on its own.
fn clip_unbounded_to_bounds(
    base: [f64; 2],
    direction: [f64; 2],
    forward_only: bool,
    min: [f64; 2],
    max: [f64; 2],
    tolerance: f64,
) -> Option<Line> {
    let (dx, dy) = (direction[0], direction[1]);
    if dx == 0.0 && dy == 0.0 {
        return None;
    }
    // Liang-Barsky: narrow the parameter interval per axis.
    let mut entered = f64::NEG_INFINITY;
    let mut exited = f64::INFINITY;
    for axis in 0..2 {
        let (base, delta, low, high) = (base[axis], direction[axis], min[axis], max[axis]);
        if delta.abs() <= f64::EPSILON {
            if base < low || base > high {
                return None;
            }
        } else {
            let (mut near, mut far) = ((low - base) / delta, (high - base) / delta);
            if near > far {
                std::mem::swap(&mut near, &mut far);
            }
            entered = entered.max(near);
            exited = exited.min(far);
            if entered > exited {
                return None;
            }
        }
    }
    if forward_only {
        entered = entered.max(0.0);
    }
    if !(entered <= exited) || !entered.is_finite() || !exited.is_finite() {
        return None;
    }
    let start = [base[0] + entered * dx, base[1] + entered * dy];
    let end = [base[0] + exited * dx, base[1] + exited * dy];
    let length = (end[0] - start[0]).hypot(end[1] - start[1]);
    (length > tolerance).then_some(Line { start, end })
}

fn hatch_path_geometry(
    path: &codec::entities::BoundaryPath,
) -> Result<(Vec<[f64; 2]>, Vec<f64>), ChordLimit> {
    // Every ring uses the chord policy of the live segments, so fill, pick,
    // nesting and area agree with the arc rather than a 7.5 degree cut.
    let mut edges = Vec::with_capacity(path.edges.len());
    for curve in path.edges.iter().filter_map(crate::entities::hatch::edge_curve) {
        edges.push(curve.tessellate_within_checked(curve_chord_tolerance(&curve))?);
    }
    Ok(super::entity::chain_path_edges_with_directions(edges))
}

/// The ring of one hatch path, or `Ok(None)` when it has fewer than three points.
/// `Err` when one of its curves cannot be drawn to its tolerance.
pub(crate) fn hatch_path_ring(
    path: &codec::entities::BoundaryPath,
) -> Result<Option<Vec<[f64; 2]>>, ChordLimit> {
    let (ring, _) = hatch_path_geometry(path)?;
    Ok((ring.len() >= 3).then_some(ring))
}

pub(crate) fn hatch_path_directions(
    path: &codec::entities::BoundaryPath,
) -> Result<Vec<f64>, ChordLimit> {
    Ok(hatch_path_geometry(path)?.1)
}

pub(crate) fn separated_hatch_path_groups(
    hatch: &codec::entities::Hatch,
) -> Result<Vec<Vec<codec::entities::BoundaryPath>>, ChordLimit> {
    let mut items = Vec::with_capacity(hatch.paths.len());
    for path in &hatch.paths {
        if let Some(ring) = hatch_path_ring(path)? {
            items.push((path.clone(), ring));
        }
    }
    let rings: Vec<_> = items.iter().map(|(_, ring)| ring.clone()).collect();
    let depths = ring_nesting_depths(&rings);
    let outer_indices: Vec<_> = depths
        .iter()
        .enumerate()
        .filter_map(|(index, depth)| (*depth == 0).then_some(index))
        .collect();
    let mut groups: Vec<_> = outer_indices
        .iter()
        .map(|index| vec![items[*index].0.clone()])
        .collect();
    for (index, (path, ring)) in items.iter().enumerate() {
        if depths.get(index) == Some(&0) {
            continue;
        }
        let Some(seed) = ring.first().copied() else {
            continue;
        };
        let owner = outer_indices
            .iter()
            .enumerate()
            .filter(|(_, outer)| {
                contains(
                    &face_curves(&rings[**outer]),
                    seed,
                    Tolerance::new(WELD_TOLERANCE),
                )
            })
            .min_by(|(_, left), (_, right)| {
                signed_area(&rings[**left])
                    .abs()
                    .total_cmp(&signed_area(&rings[**right]).abs())
            })
            .map(|(group, _)| group);
        if let Some(owner) = owner {
            groups[owner].push(path.clone());
        } else {
            groups.push(vec![path.clone()]);
        }
    }
    Ok(groups)
}

/// Closed faces of the boundary sources, with open ends within the gap tolerance
/// closed as [`gap_closures`] closes them. A `gap` no larger than the weld
/// tolerance closes nothing.
pub(crate) fn boundary_faces(
    sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    gap: f64,
) -> Vec<Vec<[f64; 2]>> {
    let segments: Vec<_> = sources
        .values()
        .flat_map(|source| source.segments.iter().copied())
        .collect();
    gap_faces(&segments, gap)
}

/// The faces `segments` enclose once their open ends within `gap` are closed.
/// An infinite `gap` closes every pair of open ends, which tells a refusal
/// whether a point would be enclosed with a larger tolerance.
pub(crate) fn gap_faces(segments: &[Line], gap: f64) -> Vec<Vec<[f64; 2]>> {
    let mut closed = segments.to_vec();
    closed.extend(gap_closures(segments, gap));
    bounded_faces(&closed, Tolerance::new(WELD_TOLERANCE))
}

/// One free end of a segment: where it stops, and the unit direction that runs
/// out past it, along the segment's own line.
#[derive(Clone, Copy)]
struct OpenEnd {
    point: [f64; 2],
    segment: usize,
    outward: [f64; 2],
}

/// Segments that close open ends of `segments` within `gap`, the way AutoCAD's
/// gap tolerance closes a boundary whose corner is missed by less than the
/// tolerance: two open ends from different segments close through their corner
/// when the two lines, run on past their ends, meet at a corner that each end
/// reaches within `gap`. Otherwise they close with a straight segment when the
/// ends lie within `gap` of each other. Ends pair nearest first and each end
/// closes once. Chord directions stand in for the tangent of a curved end.
pub(crate) fn gap_closures(segments: &[Line], gap: f64) -> Vec<Line> {
    if !(gap > WELD_TOLERANCE) {
        return Vec::new();
    }
    let ends = open_ends(segments);
    // An end is dangling when no end of another segment coincides with it, which
    // is a test at the weld width: a grid that wide is exact for it and local.
    let coincident = EndGrid::new(
        ends.iter()
            .enumerate()
            .map(|(index, end)| (index, end.point)),
        WELD_TOLERANCE,
    );
    let dangling: Vec<usize> = (0..ends.len())
        .filter(|&index| {
            coincident
                .around(ends[index].point)
                .into_iter()
                .all(|other| {
                    other == index
                        || ends[other].segment == ends[index].segment
                        || distance(ends[other].point, ends[index].point) > WELD_TOLERANCE
                })
        })
        .collect();
    let mut matched = vec![false; ends.len()];
    let mut closures = Vec::new();
    if gap.is_finite() {
        let free = EndGrid::new(
            dangling.iter().map(|&index| (index, ends[index].point)),
            gap,
        );
        for &index in &dangling {
            if matched[index] {
                continue;
            }
            let mut best: Option<(f64, usize, Vec<Line>)> = None;
            let mut partners = free.around(ends[index].point);
            partners.sort_unstable();
            for other in partners {
                if other == index || matched[other] || ends[other].segment == ends[index].segment {
                    continue;
                }
                let Some(lines) = close_pair(&ends[index], &ends[other], gap) else {
                    continue;
                };
                let reach = distance(ends[index].point, ends[other].point);
                if best
                    .as_ref()
                    .map_or(true, |(nearest, _, _)| reach < *nearest)
                {
                    best = Some((reach, other, lines));
                }
            }
            if let Some((_, other, lines)) = best {
                matched[index] = true;
                matched[other] = true;
                closures.extend(lines);
            }
        }
    } else {
        // With no gap limit every other dangling end is a candidate, and
        // `close_pair` accepts every candidate, so the partner of an end is the
        // nearest free end on another segment (lowest index on a tie). The
        // search reads only the buckets around the end instead of all ends.
        let mut free = FreeEnds::new(&dangling, &ends);
        for &index in &dangling {
            if matched[index] {
                continue;
            }
            let Some(other) = free.nearest(&ends, index) else {
                continue;
            };
            let Some(lines) = close_pair(&ends[index], &ends[other], gap) else {
                continue;
            };
            matched[index] = true;
            matched[other] = true;
            free.remove(&ends, index);
            free.remove(&ends, other);
            closures.extend(lines);
        }
    }
    closures
}

fn open_ends(segments: &[Line]) -> Vec<OpenEnd> {
    let mut ends = Vec::new();
    for (segment, line) in segments.iter().enumerate() {
        let finite = line.start.iter().chain(line.end.iter()).all(|value| value.is_finite());
        let length = distance(line.start, line.end);
        if !finite || !(length > WELD_TOLERANCE) {
            continue;
        }
        let direction = [
            (line.end[0] - line.start[0]) / length,
            (line.end[1] - line.start[1]) / length,
        ];
        ends.push(OpenEnd {
            point: line.end,
            segment,
            outward: direction,
        });
        ends.push(OpenEnd {
            point: line.start,
            segment,
            outward: [-direction[0], -direction[1]],
        });
    }
    ends
}

/// The lines that close one pair of open ends, or `None` when the pair is not
/// within the gap in either way.
fn close_pair(first: &OpenEnd, second: &OpenEnd, gap: f64) -> Option<Vec<Line>> {
    if let Some(corner) = corner_of(first, second) {
        let reach_first = distance(first.point, corner);
        let reach_second = distance(second.point, corner);
        if reach_first <= gap && reach_second <= gap {
            let mut lines = Vec::new();
            if reach_first > WELD_TOLERANCE {
                lines.push(Line {
                    start: first.point,
                    end: corner,
                });
            }
            if reach_second > WELD_TOLERANCE {
                lines.push(Line {
                    start: corner,
                    end: second.point,
                });
            }
            return Some(lines);
        }
    }
    (distance(first.point, second.point) <= gap).then(|| {
        vec![Line {
            start: first.point,
            end: second.point,
        }]
    })
}

/// Where the two lines, run on past their open ends, meet ahead of both ends.
/// `None` for parallel lines and when the meeting point lies behind an end.
fn corner_of(first: &OpenEnd, second: &OpenEnd) -> Option<[f64; 2]> {
    let cross = |u: [f64; 2], v: [f64; 2]| u[0] * v[1] - u[1] * v[0];
    let between = [
        second.point[0] - first.point[0],
        second.point[1] - first.point[1],
    ];
    let turn = cross(first.outward, second.outward);
    if turn.abs() <= 1.0e-12 {
        return None;
    }
    let along_first = cross(between, second.outward) / turn;
    let along_second = cross(between, first.outward) / turn;
    if !(along_first >= 0.0 && along_second >= 0.0) {
        return None;
    }
    Some([
        first.point[0] + along_first * first.outward[0],
        first.point[1] + along_first * first.outward[1],
    ])
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// Buckets of open ends, a cell wide enough that every end within `reach` of a
/// point lies in the 3 x 3 cells around it. `reach` must be finite.
struct EndGrid {
    reach: f64,
    cells: rustc_hash::FxHashMap<(i64, i64), Vec<usize>>,
}

impl EndGrid {
    fn new(points: impl Iterator<Item = (usize, [f64; 2])>, reach: f64) -> Self {
        let mut grid = Self {
            reach,
            cells: rustc_hash::FxHashMap::default(),
        };
        for (index, point) in points {
            let key = grid.key(point);
            grid.cells.entry(key).or_default().push(index);
        }
        grid
    }

    fn key(&self, point: [f64; 2]) -> (i64, i64) {
        let cell = 2.0 * self.reach;
        ((point[0] / cell).floor() as i64, (point[1] / cell).floor() as i64)
    }

    /// Indexes of the ends that may lie within the reach of `point`.
    fn around(&self, point: [f64; 2]) -> Vec<usize> {
        let (x, y) = self.key(point);
        let mut found = Vec::new();
        for dx in -1..=1 {
            for dy in -1..=1 {
                if let Some(bucket) = self.cells.get(&(x + dx, y + dy)) {
                    found.extend(bucket.iter().copied());
                }
            }
        }
        found
    }
}

/// The open ends still free to close, searched for the nearest one to a point.
/// Buckets are sized from the spread of the ends, so a search reads the few
/// buckets near its point; ends taken out are removed from their buckets.
struct FreeEnds {
    cell: f64,
    buckets: rustc_hash::FxHashMap<(i64, i64), Vec<usize>>,
    /// Smallest and largest bucket coordinates in use, to stop a search that has
    /// read every bucket.
    lowest: (i64, i64),
    highest: (i64, i64),
}

impl FreeEnds {
    fn new(indices: &[usize], ends: &[OpenEnd]) -> Self {
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        let mut largest = 0.0_f64;
        for &index in indices {
            for axis in 0..2 {
                low[axis] = low[axis].min(ends[index].point[axis]);
                high[axis] = high[axis].max(ends[index].point[axis]);
                largest = largest.max(ends[index].point[axis].abs());
            }
        }
        let spread = (high[0] - low[0]).hypot(high[1] - low[1]);
        let count = indices.len().max(1) as f64;
        // About one end per bucket over the spread, and never so fine that the
        // bucket coordinates lose precision at the drawing's own magnitude.
        let cell = (spread / count.sqrt())
            .max(largest * 1.0e-9)
            .max(WELD_TOLERANCE);
        let mut grid = Self {
            cell,
            buckets: rustc_hash::FxHashMap::default(),
            lowest: (i64::MAX, i64::MAX),
            highest: (i64::MIN, i64::MIN),
        };
        for &index in indices {
            let key = grid.key(ends[index].point);
            grid.buckets.entry(key).or_default().push(index);
            grid.lowest = (grid.lowest.0.min(key.0), grid.lowest.1.min(key.1));
            grid.highest = (grid.highest.0.max(key.0), grid.highest.1.max(key.1));
        }
        grid
    }

    fn key(&self, point: [f64; 2]) -> (i64, i64) {
        (
            (point[0] / self.cell).floor() as i64,
            (point[1] / self.cell).floor() as i64,
        )
    }

    fn remove(&mut self, ends: &[OpenEnd], index: usize) {
        let key = self.key(ends[index].point);
        if let Some(bucket) = self.buckets.get_mut(&key) {
            bucket.retain(|&other| other != index);
        }
    }

    /// The nearest free end to end `index` that lies on another segment, lowest
    /// index on a tie. `None` when there is none.
    fn nearest(&self, ends: &[OpenEnd], index: usize) -> Option<usize> {
        if self.buckets.is_empty() {
            return None;
        }
        let from = ends[index].point;
        let (x, y) = self.key(from);
        // Every occupied bucket lies within this many rings of the point's bucket.
        let rings = (x - self.lowest.0)
            .abs()
            .max((x - self.highest.0).abs())
            .max((y - self.lowest.1).abs())
            .max((y - self.highest.1).abs());
        let mut best: Option<(f64, usize)> = None;
        for ring in 0..=rings {
            for (dx, dy) in ring_offsets(ring) {
                let Some(bucket) = self.buckets.get(&(x + dx, y + dy)) else {
                    continue;
                };
                for &other in bucket {
                    if other == index || ends[other].segment == ends[index].segment {
                        continue;
                    }
                    let reach = distance(from, ends[other].point);
                    if best.map_or(true, |(nearest, found)| {
                        reach < nearest || (reach == nearest && other < found)
                    }) {
                        best = Some((reach, other));
                    }
                }
            }
            // Buckets beyond this ring are at least `ring` cells away.
            if best.is_some_and(|(reach, _)| reach < ring as f64 * self.cell) {
                break;
            }
        }
        best.map(|(_, other)| other)
    }
}

/// The bucket offsets at Chebyshev distance `ring` from the centre bucket.
fn ring_offsets(ring: i64) -> Vec<(i64, i64)> {
    if ring == 0 {
        return vec![(0, 0)];
    }
    let mut offsets = Vec::with_capacity(8 * ring as usize);
    for d in -ring..=ring {
        offsets.push((d, -ring));
        offsets.push((d, ring));
    }
    for d in -ring + 1..ring {
        offsets.push((-ring, d));
        offsets.push((ring, d));
    }
    offsets
}

#[cfg(test)]
mod boundary_xline_tests {
    use super::*;

    fn rect_edge(
        scene: &mut Scene,
        start: [f64; 3],
        end: [f64; 3],
    ) -> codec::Handle {
        scene.add_entity(EntityType::Line(
            codec::entities::Line::from_points(
                codec::types::Vector3::new(start[0], start[1], start[2]),
                codec::types::Vector3::new(end[0], end[1], end[2]),
            ),
        ))
    }

    #[test]
    fn xline_splits_rectangle_into_two_faces() {
        let mut scene = Scene::new();
        rect_edge(&mut scene, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        rect_edge(&mut scene, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]);
        rect_edge(&mut scene, [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]);
        rect_edge(&mut scene, [0.0, 10.0, 0.0], [0.0, 0.0, 0.0]);
        // Infinite vertical construction line through x=5.
        scene.add_entity(EntityType::XLine(codec::entities::XLine::new(
            codec::types::Vector3::new(5.0, 0.0, 0.0),
            codec::types::Vector3::new(0.0, 1.0, 0.0),
        )));

        let sources =
            scene.boundary_sources_on_plane(crate::command::WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let faces = boundary_faces(&sources, 1.0e-6);
        assert_eq!(
            faces.len(),
            2,
            "vertical xline must split the 10x10 rectangle into two faces"
        );
    }

    #[test]
    fn ray_splits_rectangle_into_two_faces() {
        let mut scene = Scene::new();
        rect_edge(&mut scene, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        rect_edge(&mut scene, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]);
        rect_edge(&mut scene, [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]);
        rect_edge(&mut scene, [0.0, 10.0, 0.0], [0.0, 0.0, 0.0]);
        // Ray starting below the rectangle, pointing up through x=5.
        scene.add_entity(EntityType::Ray(codec::entities::Ray::new(
            codec::types::Vector3::new(5.0, -5.0, 0.0),
            codec::types::Vector3::new(0.0, 1.0, 0.0),
        )));

        let sources =
            scene.boundary_sources_on_plane(crate::command::WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let faces = boundary_faces(&sources, 1.0e-6);
        assert_eq!(
            faces.len(),
            2,
            "upward ray must split the 10x10 rectangle into two faces"
        );
    }

    #[test]
    fn xline_source_clips_to_given_bounds() {
        let xline = EntityType::XLine(codec::entities::XLine::new(
            codec::types::Vector3::new(5.0, 0.0, 0.0),
            codec::types::Vector3::new(0.0, 1.0, 0.0),
        ));
        let source = entity_boundary_source_on_plane(
            &codec::CadDocument::new(),
            &xline,
            crate::command::WorkingPlane::default(),
            1.0e-6,
            Some(([0.0, 0.0], [10.0, 10.0])),
        )
        .expect("no chord limit")
        .expect("xline crossing the box must produce a source");
        assert_eq!(source.segments.len(), 1);
        let segment = &source.segments[0];
        assert!((segment.start[0] - 5.0).abs() < 1e-6, "got {:?}", segment.start);
        assert!((segment.start[1] - 0.0).abs() < 1e-6, "got {:?}", segment.start);
        assert!((segment.end[0] - 5.0).abs() < 1e-6, "got {:?}", segment.end);
        assert!((segment.end[1] - 10.0).abs() < 1e-6, "got {:?}", segment.end);
    }

    #[test]
    fn xline_missing_the_geometry_contributes_no_face() {
        let mut scene = Scene::new();
        rect_edge(&mut scene, [0.0, 0.0, 0.0], [10.0, 0.0, 0.0]);
        rect_edge(&mut scene, [10.0, 0.0, 0.0], [10.0, 10.0, 0.0]);
        rect_edge(&mut scene, [10.0, 10.0, 0.0], [0.0, 10.0, 0.0]);
        rect_edge(&mut scene, [0.0, 10.0, 0.0], [0.0, 0.0, 0.0]);
        // Far-away vertical construction line: never touches the rectangle.
        scene.add_entity(EntityType::XLine(codec::entities::XLine::new(
            codec::types::Vector3::new(50.0, 0.0, 0.0),
            codec::types::Vector3::new(0.0, 1.0, 0.0),
        )));

        let sources =
            scene.boundary_sources_on_plane(crate::command::WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let faces = boundary_faces(&sources, 1.0e-6);
        assert_eq!(
            faces.len(),
            1,
            "a distant xline must leave the single rectangle face alone"
        );
    }
}

#[cfg(test)]
mod hatch_fidelity_tests {
    use super::*;
    use codec::entities::Circle;
    use codec::types::Vector3;

    fn circle_scene(radius: f64) -> Scene {
        let mut scene = Scene::new();
        let mut circle = Circle::new();
        circle.center = Vector3::ZERO;
        circle.radius = radius;
        scene.add_entity(EntityType::Circle(circle));
        scene
    }

    // The fill is display of the true circle: every chord of the boundary
    // stays within 1e-4 of the radius, and the enclosed area matches pi R^2
    // to the same relative tolerance. A 7.5 degree tessellation misses both.
    #[test]
    fn circle_boundary_stays_within_a_relative_chord_tolerance() {
        const RADIUS: f64 = 100.0;
        let scene = circle_scene(RADIUS);
        let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let faces = boundary_faces(&sources, 1.0e-6);
        assert_eq!(faces.len(), 1, "one face inside the circle");
        let ring = &faces[0];
        for index in 0..ring.len() {
            let start = ring[index];
            let end = ring[(index + 1) % ring.len()];
            let middle = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
            let radius = middle[0].hypot(middle[1]);
            assert!(
                (RADIUS - radius).abs() <= 1.0e-4 * RADIUS,
                "chord {index} midpoint at radius {radius}"
            );
        }
        let exact = std::f64::consts::PI * RADIUS * RADIUS;
        let area = signed_area(ring).abs();
        assert!(
            (area - exact).abs() <= 1.0e-4 * exact,
            "area {area} against {exact}"
        );
    }

    fn arc_edge(radius: f64, start: f64, end: f64) -> codec::entities::BoundaryEdge {
        codec::entities::BoundaryEdge::CircularArc(codec::entities::CircularArcEdge {
            center: codec::types::Vector2::new(0.0, 0.0),
            radius,
            start_angle: start,
            end_angle: end,
            counter_clockwise: true,
        })
    }

    /// A hatch path made of four quarter arcs of `radius` about the origin.
    fn quarter_ring_path(radius: f64) -> codec::entities::BoundaryPath {
        use std::f64::consts::FRAC_PI_2;
        let mut path = codec::entities::BoundaryPath::with_flags(
            codec::entities::BoundaryPathFlags::DEFAULT,
        );
        for quarter in 0..4 {
            let start = quarter as f64 * FRAC_PI_2;
            path.edges.push(arc_edge(radius, start, start + FRAC_PI_2));
        }
        path
    }

    // A hatch boundary built from arcs follows the same chord policy as the
    // live segments: 1e-5 of the arc's extent, not a 7.5 degree cut, which
    // sags about 0.2 percent of the radius.
    #[test]
    fn hatch_arc_ring_chords_stay_within_the_relative_chord_tolerance() {
        const RADIUS: f64 = 1000.0;
        let ring = hatch_path_ring(&quarter_ring_path(RADIUS)).expect("no chord limit").expect("a closed ring");
        // The extent of the ring is 2 * RADIUS.
        let tolerance = 2.0 * RADIUS * HATCH_CHORD_RELATIVE;
        for index in 0..ring.len() {
            let start = ring[index];
            let end = ring[(index + 1) % ring.len()];
            let middle = [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5];
            let radius = middle[0].hypot(middle[1]);
            assert!(
                (RADIUS - radius).abs() <= tolerance,
                "chord {index} midpoint at radius {radius}"
            );
        }
        // An inscribed polygon falls short of its circle by at most 4s/(3R),
        // where s is its sagitta. The sagitta is within the tolerance, so the
        // enclosed area is within 4 * tolerance / (3R) of pi R^2.
        let exact = std::f64::consts::PI * RADIUS * RADIUS;
        let area = signed_area(&ring).abs();
        assert!(
            (area - exact).abs() <= 4.0 * tolerance / (3.0 * RADIUS) * exact,
            "area {area} against {exact}"
        );
    }

    #[test]
    fn an_island_inside_an_arc_bounded_hatch_nests_inside_it() {
        use codec::entities::BoundaryPathFlags;
        // The island's circle is 1 inside the outer arc. A 7.5 degree chord of
        // the outer ring sags about 2.1 units, so the island pokes out of it
        // at a chord's midpoint. The island starts at the midpoint of the first
        // 7.5 degree chord, where the old ring is furthest inside its arc.
        let island = {
            let mut path = codec::entities::BoundaryPath::with_flags(
                BoundaryPathFlags::DEFAULT,
            );
            let start = std::f64::consts::PI / 48.0;
            path.edges.push(arc_edge(999.0, start, start + std::f64::consts::TAU));
            path
        };
        let mut paths = vec![quarter_ring_path(1000.0), island];
        renest_loop_flags(&mut paths).expect("no chord limit");
        assert_ne!(paths[0].flags.bits() & BoundaryPathFlags::EXTERNAL.bits(), 0, "outer ring is external");
        assert_ne!(paths[1].flags.bits() & BoundaryPathFlags::OUTERMOST.bits(), 0, "island is nested inside the outer ring");
    }
}

#[cfg(test)]
mod gap_closure_tests {
    use super::*;

    /// Deterministic pseudo-random numbers in [0, 1), for repeatable fields.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    /// Segments that mostly join at shared corners, with some ends pulled off
    /// their corner, so a field holds closed loops, dangling ends and near misses.
    fn random_field(seed: u64, count: usize) -> Vec<Line> {
        let mut rng = Lcg(seed);
        let corners: Vec<[f64; 2]> = (0..count / 2 + 1)
            .map(|_| [rng.next() * 10.0, rng.next() * 10.0])
            .collect();
        (0..count)
            .map(|_| {
                let start_corner = corners[(rng.next() * corners.len() as f64) as usize];
                let end_corner = corners[(rng.next() * corners.len() as f64) as usize];
                let mut start = start_corner;
                let mut end = end_corner;
                if rng.next() < 0.3 {
                    start[0] += 0.4 * (rng.next() - 0.5);
                    start[1] += 0.4 * (rng.next() - 0.5);
                }
                if rng.next() < 0.3 {
                    end[0] += 0.4 * (rng.next() - 0.5);
                    end[1] += 0.4 * (rng.next() - 0.5);
                }
                Line { start, end }
            })
            .collect()
    }

    /// The all-pairs reading of an infinite gap, written out directly: each
    /// dangling end, in index order, takes the nearest free dangling end on
    /// another segment, lowest index on a tie.
    fn all_pairs_infinite(segments: &[Line]) -> Vec<Line> {
        let ends = open_ends(segments);
        let dangling: Vec<usize> = (0..ends.len())
            .filter(|&i| {
                (0..ends.len()).all(|o| {
                    o == i
                        || ends[o].segment == ends[i].segment
                        || distance(ends[o].point, ends[i].point) > WELD_TOLERANCE
                })
            })
            .collect();
        let mut matched = vec![false; ends.len()];
        let mut closures = Vec::new();
        for &i in &dangling {
            if matched[i] {
                continue;
            }
            let mut best: Option<(f64, usize, Vec<Line>)> = None;
            for &o in &dangling {
                if o == i || matched[o] || ends[o].segment == ends[i].segment {
                    continue;
                }
                let Some(lines) = close_pair(&ends[i], &ends[o], f64::INFINITY) else {
                    continue;
                };
                let reach = distance(ends[i].point, ends[o].point);
                if best.as_ref().map_or(true, |(nearest, _, _)| reach < *nearest) {
                    best = Some((reach, o, lines));
                }
            }
            if let Some((_, o, lines)) = best {
                matched[i] = true;
                matched[o] = true;
                closures.extend(lines);
            }
        }
        closures
    }

    fn as_pairs(lines: &[Line]) -> Vec<([f64; 2], [f64; 2])> {
        lines.iter().map(|line| (line.start, line.end)).collect()
    }

    #[test]
    fn infinite_gap_pairs_match_the_all_pairs_reading() {
        for seed in 1..=40 {
            let field = random_field(seed, 24 + (seed as usize % 3) * 12);
            assert_eq!(
                as_pairs(&gap_closures(&field, f64::INFINITY)),
                as_pairs(&all_pairs_infinite(&field)),
                "seed {seed}"
            );
        }
    }

    #[test]
    fn infinite_gap_on_a_row_of_separate_segments_matches_the_all_pairs_reading() {
        // Unit segments in a row, ten apart: every end is dangling and the
        // nearest free ends lie along the row, so the search walks many buckets.
        let segments: Vec<Line> = (0..400)
            .map(|i| {
                let x = i as f64 * 10.0;
                Line {
                    start: [x, 0.0],
                    end: [x + 1.0, 0.0],
                }
            })
            .collect();
        assert_eq!(
            as_pairs(&gap_closures(&segments, f64::INFINITY)),
            as_pairs(&all_pairs_infinite(&segments))
        );
    }
}

#[cfg(test)]
mod hatch_polyline_tests {
    use super::*;
    use codec::entities::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, CircularArcEdge, LineEdge};
    use codec::types::Vector2;
    use std::f64::consts::PI;

    fn arc(start: f64, end: f64) -> BoundaryEdge {
        BoundaryEdge::CircularArc(CircularArcEdge {
            center: Vector2::new(0.0, 0.0),
            radius: 1.0,
            start_angle: start,
            end_angle: end,
            counter_clockwise: true,
        })
    }

    fn line(start: [f64; 2], end: [f64; 2]) -> BoundaryEdge {
        BoundaryEdge::Line(LineEdge {
            start: Vector2::new(start[0], start[1]),
            end: Vector2::new(end[0], end[1]),
        })
    }

    fn path(edges: Vec<BoundaryEdge>) -> BoundaryPath {
        let mut path = BoundaryPath::with_flags(BoundaryPathFlags::DEFAULT);
        for edge in edges {
            path.add_edge(edge);
        }
        path
    }

    /// The enclosed area of a bulge polyline: the shoelace polygon plus each
    /// segment's circular segment, (R^2 / 2)(theta - sin theta), with R = 1.
    fn polyline_area(polyline: &codec::entities::LwPolyline) -> f64 {
        let vertices = &polyline.vertices;
        let count = vertices.len();
        (0..count)
            .map(|k| {
                let (a, b) = (&vertices[k], &vertices[(k + 1) % count]);
                let theta = 4.0 * a.bulge.atan();
                0.5 * (a.location.x * b.location.y - b.location.x * a.location.y)
                    + 0.5 * (theta - theta.sin())
            })
            .sum()
    }

    #[test]
    fn a_three_quarter_arc_keeps_its_sweep_in_loop_order() {
        // Arc of radius 1 from angle 0 round to 1.5 pi, closed by the chord back.
        let loop_path = path(vec![arc(0.0, 1.5 * PI), line([0.0, -1.0], [1.0, 0.0])]);
        let polyline = hatch_path_polyline(&loop_path).expect("no chord limit").expect("a loop");
        assert_eq!(polyline.vertices.len(), 2);
        // The arc's own vertex, wherever the loop starts, is the one with a bulge.
        let arc_vertex = polyline
            .vertices
            .iter()
            .find(|vertex| vertex.bulge != 0.0)
            .expect("the arc keeps a bulge");
        assert!((arc_vertex.bulge - (1.5 * PI / 4.0).tan()).abs() < 1.0e-12);
        assert!((arc_vertex.location.x - 1.0).abs() < 1.0e-12 && arc_vertex.location.y.abs() < 1.0e-12);
        let expected = 0.75 * PI + 0.5;
        assert!((polyline_area(&polyline) - expected).abs() < 1.0e-9);
    }

    #[test]
    fn the_same_loop_run_against_its_arc_is_clockwise() {
        // The line comes first and runs (1,0) to (0,-1), so the arc is walked backwards.
        let loop_path = path(vec![line([1.0, 0.0], [0.0, -1.0]), arc(0.0, 1.5 * PI)]);
        let polyline = hatch_path_polyline(&loop_path).expect("no chord limit").expect("a loop");
        let arc_vertex = polyline
            .vertices
            .iter()
            .find(|vertex| vertex.bulge != 0.0)
            .expect("the arc keeps a bulge");
        assert!((arc_vertex.bulge + (1.5 * PI / 4.0).tan()).abs() < 1.0e-12);
        assert!(arc_vertex.location.x.abs() < 1.0e-12 && (arc_vertex.location.y + 1.0).abs() < 1.0e-12);
        let expected = -(0.75 * PI + 0.5);
        assert!((polyline_area(&polyline) - expected).abs() < 1.0e-9);
    }
}

#[cfg(test)]
mod insert_content_tests {
    use super::*;
    use codec::entities::{Insert, Line, LwPolyline, Text};
    use codec::tables::BlockRecord;
    use codec::types::{Vector2, Vector3};

    /// A block of a line, a closed square polyline and a TEXT, with one INSERT of it
    /// at (100, 0) in model space.
    fn block_with_insert(scene: &mut Scene, name: &str) -> Handle {
        let definition = scene.document.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = definition;
        scene.document.block_records.add(record).unwrap();
        let mut line = Line::new();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(5.0, 0.0, 0.0);
        line.common.owner_handle = definition;
        scene.document.add_entity(EntityType::Line(line)).unwrap();
        let mut square = LwPolyline::from_points(vec![
            Vector2::new(0.0, 10.0),
            Vector2::new(5.0, 10.0),
            Vector2::new(5.0, 15.0),
            Vector2::new(0.0, 15.0),
        ]);
        square.is_closed = true;
        square.common.owner_handle = definition;
        scene.document.add_entity(EntityType::LwPolyline(square)).unwrap();
        let mut text = Text::new();
        text.value = "T".to_string();
        text.insertion_point = Vector3::new(0.0, 20.0, 0.0);
        text.height = 2.0;
        text.common.owner_handle = definition;
        scene.document.add_entity(EntityType::Text(text)).unwrap();
        scene.add_entity(EntityType::Insert(Insert::new(
            name,
            Vector3::new(100.0, 0.0, 0.0),
        )))
    }

    // D2-003: one INSERT's block content gives the same curves, text boxes,
    // attribute boxes and polyline loops however the source is read. The counts
    // are the pinned output of the per-list collectors.
    #[test]
    fn insert_content_sources_are_pinned() {
        let mut scene = Scene::new();
        let insert = block_with_insert(&mut scene, "D2003_CONTENT");
        let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let source = sources.get(&insert).expect("the INSERT is a boundary source");
        assert_eq!(source.curves.len(), 9, "line 1 + square 4 + text box 4");
        assert_eq!(source.text_boxes.len(), 1);
        assert_eq!(source.attribute_boxes.len(), 0);
        assert_eq!(source.polyline_loops.len(), 1);
        assert_eq!(source.polyline_loops[0].len(), 4);
    }
}

#[cfg(test)]
mod source_scan_tests {
    use super::*;
    use kernel::geom2d::{Arc, Circle};
    use std::f64::consts::TAU;

    /// The linear edge scan the index replaced, kept verbatim as the oracle.
    fn linear_edge_curve(
        edge: Line,
        sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
        tolerance: f64,
    ) -> Option<Curve> {
        let edge_length = (edge.end[0] - edge.start[0]).hypot(edge.end[1] - edge.start[1]);
        let mut best = None;
        let mut best_overlap = 0.0;
        for source in sources.values() {
            for segment in &source.segments {
                if let SegmentCrossing::Overlap { a, .. } =
                    segment_crossing(edge, *segment, Tolerance::new(tolerance))
                {
                    let overlap = (a[1] - a[0]).abs() * edge_length;
                    if overlap > best_overlap {
                        best = Some(source);
                        best_overlap = overlap;
                    }
                }
            }
        }
        let candidates: Vec<&Curve> = match best {
            Some(source) => source.curves.iter().collect(),
            None => sources
                .values()
                .flat_map(|source| source.curves.iter())
                .filter(|curve| {
                    distance_to(curve, edge.start).max(distance_to(curve, edge.end))
                        <= tolerance * 4.0
                })
                .collect(),
        };
        candidates
            .into_iter()
            .min_by(|left, right| {
                let error =
                    |curve: &Curve| distance_to(curve, edge.start) + distance_to(curve, edge.end);
                error(left).total_cmp(&error(right))
            })
            .cloned()
    }

    /// The linear ring scan the index replaced, kept verbatim as the oracle.
    fn linear_ring_source_handles(
        ring: &[[f64; 2]],
        sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    ) -> Vec<Handle> {
        let mut handles = rustc_hash::FxHashSet::default();
        for (&start, &end) in ring
            .iter()
            .zip(ring.iter().cycle().skip(1))
            .take(ring.len())
        {
            let edge = Line { start, end };
            let edge_length = (end[0] - start[0]).hypot(end[1] - start[1]);
            for (&handle, source) in sources {
                if source.segments.iter().any(|line| {
                    matches!(
                        segment_crossing(edge, *line, Tolerance::new(WELD_TOLERANCE)),
                        SegmentCrossing::Overlap { a, .. }
                            if (a[1] - a[0]).abs() * edge_length > WELD_TOLERANCE
                    )
                }) {
                    handles.insert(handle);
                }
            }
        }
        let mut handles: Vec<_> = handles.into_iter().collect();
        handles.sort_by_key(|handle| handle.value());
        handles
    }

    /// Deterministic pseudo-random numbers, for repeatable drawings.
    struct Lcg(u64);

    impl Lcg {
        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0 >> 11
        }

        fn below(&mut self, n: u64) -> u64 {
            self.next_u64() % n
        }

        fn unit(&mut self) -> f64 {
            self.next_u64() as f64 / (1u64 << 53) as f64
        }
    }

    /// Sources on a small integer grid: axis-aligned runs on grid lines overlap
    /// edges drawn there, while curves and free runs give near misses and fallbacks.
    fn random_sources(rng: &mut Lcg, grid: u64) -> rustc_hash::FxHashMap<Handle, BoundarySource> {
        let mut sources = rustc_hash::FxHashMap::default();
        for owner in 0..1 + rng.below(3) {
            let mut segments = Vec::new();
            for _ in 0..rng.below(80) {
                let start = [rng.below(grid) as f64, rng.below(grid) as f64];
                let end = match rng.below(3) {
                    0 => [rng.below(grid) as f64, start[1]],
                    1 => [start[0], rng.below(grid) as f64],
                    _ => [rng.below(grid) as f64, rng.below(grid) as f64],
                };
                segments.push(Line { start, end });
            }
            let mut curves = Vec::new();
            for _ in 0..rng.below(10) {
                let centre = [rng.below(grid) as f64 + 0.5, rng.below(grid) as f64 + 0.5];
                let radius = 0.5 + rng.below(5) as f64;
                curves.push(match rng.below(3) {
                    0 => Curve::Circle(Circle { centre, radius }),
                    1 => Curve::Arc(Arc {
                        centre,
                        radius,
                        start_angle: rng.unit() * TAU,
                        end_angle: rng.unit() * TAU,
                    }),
                    _ => Curve::Line(Line {
                        start: centre,
                        end: [centre[0] + radius, centre[1]],
                    }),
                });
            }
            sources.insert(
                Handle::new(owner + 1),
                BoundarySource {
                    segments,
                    curves,
                    text_boxes: Vec::new(),
                    attribute_boxes: Vec::new(),
                    polyline_loops: Vec::new(),
                },
            );
        }
        sources
    }

    /// An edge that is a grid pair, a source segment, a source segment nudged off
    /// its line, or a chord of a source curve.
    fn random_edge(
        rng: &mut Lcg,
        grid: u64,
        sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    ) -> Line {
        let grid_point = |rng: &mut Lcg| [rng.below(grid) as f64, rng.below(grid) as f64];
        let segments: Vec<Line> = sources
            .values()
            .flat_map(|source| source.segments.iter().copied())
            .collect();
        let curves: Vec<&Curve> = sources
            .values()
            .flat_map(|source| source.curves.iter())
            .collect();
        match rng.below(4) {
            1 if !segments.is_empty() => segments[rng.below(segments.len() as u64) as usize],
            2 if !segments.is_empty() => {
                let base = segments[rng.below(segments.len() as u64) as usize];
                let nudge = 2.0e-7 * rng.unit();
                Line {
                    start: [base.start[0] + nudge, base.start[1]],
                    end: base.end,
                }
            }
            3 if !curves.is_empty() => {
                let point_on = |curve: &Curve, angle: f64| match curve {
                    Curve::Circle(circle) => [
                        circle.centre[0] + circle.radius * angle.cos(),
                        circle.centre[1] + circle.radius * angle.sin(),
                    ],
                    Curve::Arc(arc) => [
                        arc.centre[0] + arc.radius * angle.cos(),
                        arc.centre[1] + arc.radius * angle.sin(),
                    ],
                    Curve::Line(line) => line.start,
                    _ => [0.0, 0.0],
                };
                let curve = curves[rng.below(curves.len() as u64) as usize];
                Line {
                    start: point_on(curve, rng.unit() * TAU),
                    end: point_on(curve, rng.unit() * TAU),
                }
            }
            _ => Line {
                start: grid_point(rng),
                end: grid_point(rng),
            },
        }
    }

    /// A ring of three to seven points, from grid points or from segment ends.
    fn random_ring(
        rng: &mut Lcg,
        grid: u64,
        sources: &rustc_hash::FxHashMap<Handle, BoundarySource>,
    ) -> Vec<[f64; 2]> {
        let ends: Vec<[f64; 2]> = sources
            .values()
            .flat_map(|source| {
                source
                    .segments
                    .iter()
                    .flat_map(|line| [line.start, line.end])
            })
            .collect();
        (0..3 + rng.below(5))
            .map(|_| {
                if !ends.is_empty() && rng.below(2) == 0 {
                    ends[rng.below(ends.len() as u64) as usize]
                } else {
                    [rng.below(grid) as f64, rng.below(grid) as f64]
                }
            })
            .collect()
    }

    #[test]
    fn indexed_scans_match_the_linear_scans_on_random_drawings() {
        let (mut curve_hits, mut source_hits) = (0, 0);
        for seed in 1..=40u64 {
            let mut rng = Lcg(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
            let grid = 6 + rng.below(30);
            let sources = random_sources(&mut rng, grid);
            let scan = SourceScan::new(&sources);
            for _ in 0..60 {
                let edge = random_edge(&mut rng, grid, &sources);
                for tolerance in [1.0e-6, 1.0e-9] {
                    let linear = linear_edge_curve(edge, &sources, tolerance);
                    curve_hits += usize::from(linear.is_some());
                    assert!(
                        edge_curve(edge, &scan, tolerance) == linear,
                        "seed {seed}: an edge chose a different curve than the linear scan"
                    );
                }
            }
            for _ in 0..30 {
                let ring = random_ring(&mut rng, grid, &sources);
                let linear = linear_ring_source_handles(&ring, &sources);
                source_hits += linear.len();
                assert!(
                    scan.ring_source_handles(&ring) == linear,
                    "seed {seed}: a ring met different sources than the linear scan"
                );
            }
        }
        // The drawings must exercise both answers, or the comparison proves little.
        assert!(curve_hits > 200, "only {curve_hits} edges found a curve");
        assert!(source_hits > 50, "only {source_hits} ring-source meetings");
    }

    /// A 100 by 100 grid of unit cells: 20,200 segments. Plus 1,000 small arcs.
    fn large_sources() -> rustc_hash::FxHashMap<Handle, BoundarySource> {
        let mut segments = Vec::new();
        for i in 0..=100 {
            for j in 0..100 {
                segments.push(Line {
                    start: [j as f64, i as f64],
                    end: [(j + 1) as f64, i as f64],
                });
                segments.push(Line {
                    start: [i as f64, j as f64],
                    end: [i as f64, (j + 1) as f64],
                });
            }
        }
        let curves = (0..1000)
            .map(|k| {
                Curve::Arc(Arc {
                    centre: [(k % 40) as f64 * 2.5 + 1.0, (k / 40) as f64 * 2.5 + 1.0],
                    radius: 0.4,
                    start_angle: 0.0,
                    end_angle: 1.0,
                })
            })
            .collect();
        let mut sources = rustc_hash::FxHashMap::default();
        sources.insert(
            Handle::new(1),
            BoundarySource {
                segments,
                curves,
                text_boxes: Vec::new(),
                attribute_boxes: Vec::new(),
                polyline_loops: Vec::new(),
            },
        );
        sources
    }

    #[test]
    fn large_drawing_rings_match_the_linear_scans() {
        let sources = large_sources();
        let scan = SourceScan::new(&sources);
        let per_side = 50;
        let step = 100.0 / per_side as f64;
        let mut square = Vec::new();
        for k in 0..per_side {
            square.push([k as f64 * step, 0.0]);
        }
        for k in 0..per_side {
            square.push([100.0, k as f64 * step]);
        }
        for k in 0..per_side {
            square.push([100.0 - k as f64 * step, 100.0]);
        }
        for k in 0..per_side {
            square.push([0.0, 100.0 - k as f64 * step]);
        }
        let chords: Vec<[f64; 2]> = (0..200)
            .map(|k| {
                let angle = TAU * k as f64 / 200.0;
                [50.0 + 45.0 * angle.cos(), 50.0 + 45.0 * angle.sin()]
            })
            .collect();
        for ring in [&square, &chords] {
            for index in 0..ring.len() {
                let edge = Line {
                    start: ring[index],
                    end: ring[(index + 1) % ring.len()],
                };
                assert!(
                    edge_curve(edge, &scan, 1.0e-6) == linear_edge_curve(edge, &sources, 1.0e-6),
                    "edge {index} chose a different curve than the linear scan"
                );
            }
            assert!(
                scan.ring_source_handles(ring) == linear_ring_source_handles(ring, &sources),
                "the ring met different sources than the linear scan"
            );
        }
    }

    #[test]
    fn box_tree_queries_and_cheapest_match_brute_force() {
        for seed in 1..=60u64 {
            let mut rng = Lcg(seed.wrapping_mul(0xD1B5_4A32_D192_ED03) | 1);
            // A small pool of boxes, so duplicates (and exact cost ties) occur.
            let pool: Vec<Option<Box2>> = (0..25)
                .map(|_| {
                    if rng.below(6) == 0 {
                        return None;
                    }
                    let x = rng.unit() * 100.0;
                    let y = rng.unit() * 100.0;
                    let w = rng.unit() * rng.unit() * 30.0;
                    let h = rng.unit() * rng.unit() * 30.0;
                    Some([x, y, x + w, y + h])
                })
                .collect();
            let count = 1 + rng.below(300) as usize;
            let boxes: Vec<Option<Box2>> = (0..count)
                .map(|_| pool[rng.below(pool.len() as u64) as usize])
                .collect();
            let tree = BoxTree::new(boxes.clone());
            for _ in 0..40 {
                let x = rng.unit() * 120.0 - 10.0;
                let y = rng.unit() * 120.0 - 10.0;
                let window = [x, y, x + rng.unit() * 40.0, y + rng.unit() * 40.0];
                let mut found = Vec::new();
                tree.query(Some(window), &mut found);
                found.sort_unstable();
                let expected: Vec<u32> = (0..count as u32)
                    .filter(|&item| match boxes[item as usize] {
                        None => true,
                        Some(bounds) => box_overlaps(bounds, window),
                    })
                    .collect();
                assert!(
                    found == expected,
                    "seed {seed}: a window query differs from brute force"
                );
            }
            for _ in 0..40 {
                let point = [rng.unit() * 120.0 - 10.0, rng.unit() * 120.0 - 10.0];
                let extra: Vec<Option<f64>> = (0..count)
                    .map(|_| (rng.below(4) != 0).then(|| rng.below(3) as f64))
                    .collect();
                let cost = |item: u32| -> Option<f64> {
                    extra[item as usize].map(|extra| match boxes[item as usize] {
                        Some(bounds) => box_distance(bounds, point) + extra,
                        None => extra,
                    })
                };
                let expected = (0..count as u32)
                    .filter_map(|item| cost(item).map(|value| (value, item)))
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .map(|(_, item)| item);
                let found = tree.cheapest(|bounds| box_distance(bounds, point), |item| cost(item));
                assert!(
                    found == expected,
                    "seed {seed}: the cheapest item differs from brute force"
                );
            }
        }
    }
}

#[cfg(test)]
mod erased_boundary_association_tests {
    use crate::command::WorkingPlane;
    use crate::scene::Scene;
    use codec::entities::{Hatch, LwPolyline};
    use codec::types::Vector2;
    use codec::{EntityType, Handle};

    /// A closed square outline at `x0`, and its ring.
    fn square(scene: &mut Scene, x0: f64) -> (Handle, Vec<[f64; 2]>) {
        let corners = [[x0, 0.0], [x0 + 10.0, 0.0], [x0 + 10.0, 10.0], [x0, 10.0]];
        let mut path =
            LwPolyline::from_points(corners.iter().map(|c| Vector2::new(c[0], c[1])).collect());
        path.is_closed = true;
        let mut entity = EntityType::LwPolyline(path);
        assert!(codec::entities::ensure_path_identity(&mut entity).is_some());
        let handle = scene.add_entity(entity);
        let identified = scene
            .document
            .get_entity(handle)
            .expect("the outline exists")
            .clone();
        assert!(scene.update_entity(identified));
        (handle, corners.to_vec())
    }

    /// An associative hatch with one path per square, as HATCH builds one.
    fn two_loop_hatch(scene: &mut Scene) -> (Handle, Handle) {
        let (a, ring_a) = square(scene, 0.0);
        let (_, ring_b) = square(scene, 20.0);
        let rings = [ring_a, ring_b];
        let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let depths = kernel::geom2d::ring_nesting_depths(&rings);
        let paths = crate::scene::exact_hatch_paths(&rings, &depths, &sources, 1.0e-6);
        let hatch = scene.add_entity(EntityType::Hatch(Default::default()));
        scene.replace_hatch_association(hatch, paths);
        (hatch, a)
    }

    fn hatch_of(scene: &Scene, hatch: Handle) -> Hatch {
        match scene.document.get_entity(hatch) {
            Some(EntityType::Hatch(hatch)) => hatch.clone(),
            other => panic!("expected a HATCH, found {other:?}"),
        }
    }

    /// The number of source objects each loop of the hatch names.
    fn source_counts(hatch: &Hatch) -> Vec<usize> {
        hatch.paths.iter().map(|path| path.boundary_handles.len()).collect()
    }

    /// KN1-070: erasing one boundary of a two-loop associative hatch detaches the
    /// whole hatch (AutoCAD: assoc 0, source counts 0 0) and keeps every loop's
    /// geometry. The UNDO half is in the app's Properties tests.
    #[test]
    fn erasing_one_boundary_detaches_every_loop_and_keeps_their_geometry() {
        let mut scene = Scene::new();
        let (hatch, a) = two_loop_hatch(&mut scene);
        let before = hatch_of(&scene, hatch);
        assert!(before.is_associative);
        assert_eq!(source_counts(&before), vec![1, 1]);

        scene.erase_entities(&[a]);

        assert!(scene.document.get_entity(a).is_none());
        let erased = hatch_of(&scene, hatch);
        assert!(!erased.is_associative, "the whole hatch is no longer associative");
        assert_eq!(source_counts(&erased), vec![0, 0], "both loops drop their sources");
        assert_eq!(erased.paths.len(), 2);
        assert!(
            erased.paths.iter().all(|path| !path.edges.is_empty()),
            "the loops keep their geometry"
        );
    }

    /// Builds the hatch-source index the way a refresh does, for the handles given.
    fn build_index(scene: &Scene, changed: &[Handle]) {
        let changed: rustc_hash::FxHashSet<Handle> = changed.iter().copied().collect();
        let _ = scene.associative_hatch_dependents(&changed);
    }

    /// Erasing a line no hatch names keeps the built index, so the next refresh
    /// does not read the drawing again to rebuild it (PF1-…: a removal drops only
    /// what it removes).
    #[test]
    fn erasing_an_unrelated_line_keeps_the_hatch_source_index() {
        use codec::types::Vector3;

        let mut scene = Scene::new();
        let (_hatch, a) = two_loop_hatch(&mut scene);
        let unrelated = scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(100.0, 0.0, 0.0),
            Vector3::new(110.0, 0.0, 0.0),
        )));
        build_index(&scene, &[a]);
        let before = scene.associative_hatch_source_cache.borrow().clone();
        assert!(before.is_some(), "the index was built");

        scene.erase_entities(&[unrelated]);

        assert_eq!(*scene.associative_hatch_source_cache.borrow(), before);
    }

    /// Erasing one boundary of a built index gives the same drawing, and the same
    /// loss report, as erasing it with no index built: the hatch detaches as it does.
    #[test]
    fn erasing_a_boundary_gives_the_same_drawing_with_or_without_a_built_index() {
        use crate::scene::selection::document_snapshot_for_tests;

        let mut primed = Scene::new();
        let (hatch, a) = two_loop_hatch(&mut primed);
        let mut fresh = Scene::new();
        let (fresh_hatch, fresh_a) = two_loop_hatch(&mut fresh);
        assert_eq!((hatch, a), (fresh_hatch, fresh_a));
        build_index(&primed, &[a]);

        primed.erase_entities(&[a]);
        fresh.erase_entities(&[a]);

        assert_eq!(
            document_snapshot_for_tests(&primed),
            document_snapshot_for_tests(&fresh),
            "the same drawing whether or not the index was built"
        );
        assert_eq!(
            primed.take_association_losses().hatches,
            fresh.take_association_losses().hatches,
            "the same loss report"
        );
        let erased = hatch_of(&primed, hatch);
        assert!(!erased.is_associative);
        assert_eq!(source_counts(&erased), vec![0, 0]);
    }

    /// Erasing a hatch drops it from the built index, and leaves the drawing as
    /// erasing the same hatch with no index built does.
    #[test]
    fn erasing_a_hatch_drops_it_from_the_index_and_matches_a_drawing_without_one() {
        use crate::scene::selection::document_snapshot_for_tests;

        let mut primed = Scene::new();
        let (hatch, a) = two_loop_hatch(&mut primed);
        let mut fresh = Scene::new();
        let _ = two_loop_hatch(&mut fresh);
        build_index(&primed, &[a]);
        let lists_hatch = |scene: &Scene| {
            scene
                .associative_hatch_source_cache
                .borrow()
                .as_ref()
                .is_some_and(|index| index.values().any(|dependents| dependents.contains(&hatch)))
        };
        assert!(lists_hatch(&primed), "the index names the hatch before the erase");

        primed.erase_entities(&[hatch]);
        fresh.erase_entities(&[hatch]);

        assert!(!lists_hatch(&primed), "the erased hatch is gone from the index");
        assert_eq!(
            document_snapshot_for_tests(&primed),
            document_snapshot_for_tests(&fresh),
            "the same drawing whether or not the index was built"
        );
    }
}

#[cfg(test)]
mod chord_limit_tests {
    use super::*;
    use kernel::tessellation::LimitReason;

    #[test]
    fn a_chord_limit_names_the_command_and_its_reason() {
        let limit = ChordLimit {
            reason: LimitReason::SegmentCap { limit: 65_536 },
            points: Vec::new(),
        };
        let message = chord_limit_message("HATCHEDIT", &limit);
        assert!(message.starts_with("HATCHEDIT: "), "{message}");
        assert!(message.contains("65536"), "{message}");
    }

    #[test]
    fn a_regeneration_limit_is_noted_once_per_reason() {
        let limit = ChordLimit {
            reason: LimitReason::DepthLimit,
            points: Vec::new(),
        };
        let mut losses = AssociationLosses::default();
        losses.note_chord_limit(&limit);
        losses.note_chord_limit(&limit);
        assert_eq!(losses.limits.len(), 1, "{:?}", losses.limits);
        let message = losses.message().unwrap_or_default();
        assert!(message.contains("was not regenerated"), "{message}");
    }
}
