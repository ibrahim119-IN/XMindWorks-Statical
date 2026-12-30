//! Parallel offset of a polyline.
//!
//! Offsetting is the one operation here that leans on an outside
//! implementation: `cavalier_contours` already solves the hard part, which is
//! not moving the segments but deciding which of the resulting pieces survive
//! once the offset self-intersects. This module owns the conditioning around
//! it, the join style, and the conversion at the boundary.
//!
//! Behind the `offset` feature, so a caller that only wants intersection or
//! tessellation does not pull the dependency in.

use cavalier_contours::core::math::Vector2 as CavVector2;
use cavalier_contours::polyline::internal::pline_offset::{
    create_raw_offset_polyline, slices_from_dual_raw_offsets, stitch_slices_together,
};
use cavalier_contours::polyline::{
    seg_tangent_vector, PlineOffsetOptions, PlineSource, PlineSourceMut, Polyline as CavPolyline,
};

use std::f64::consts::PI;

use super::angle::normalize_signed;
use super::intersect::{circle_circle_points, line_circle, line_line};
use super::polyline::{BulgeArc, Polyline, PolylineVertex};
use super::vec::Vec2;
use super::Tolerance;

/// Positions closer than this are the same point.
///
/// Applied in normalised space, where the offset distance is exactly 1, so it
/// reads as a fraction of the offset rather than a length in the drawing.
const POSITION_EPSILON: f64 = 1e-5;

/// Slack for joining slices and for recognising a generated join arc, in the
/// normalised space where the offset distance is 1: the drawing's own precision
/// as a fraction of that distance, never below rounding (K2-008).
fn join_epsilon(precision: Tolerance, distance: f64) -> f64 {
    (precision.linear() / distance).max(64.0 * f64::EPSILON)
}

/// Offsets `source` by `distance`, toward whichever side `side` lies on.
///
/// Returns every surviving loop: an offset that folds through itself comes
/// back as several pieces, and a source that collapses entirely comes back
/// empty. `distance` is taken as a magnitude; the side decides the direction.
///
/// # Conditioning
///
/// The work happens with the source translated to its first vertex and scaled
/// so the offset distance is exactly 1. Both matter. The translation is the
/// usual survey-coordinate problem — see [`Frame`](super::Frame). The scale
/// matters because the tolerances the offset algorithm needs are relative to
/// the offset, not to the drawing: a 0.1 mm offset and a 10 km one otherwise
/// need different epsilons to behave the same way.
pub fn offset_polyline(
    source: &Polyline,
    distance: f64,
    side: [f64; 2],
    precision: Tolerance,
) -> Vec<Polyline> {
    offset_polyline_with_join(source, distance, side, precision, JoinStyle::Extend)
}

/// [`offset_polyline`] with the gap across each convex corner closed as `join`
/// asks.
pub fn offset_polyline_with_join(
    source: &Polyline,
    distance: f64,
    side: [f64; 2],
    precision: Tolerance,
    join: JoinStyle,
) -> Vec<Polyline> {
    let distance = distance.abs();
    if distance < 1e-12 {
        return Vec::new();
    }
    let join_eps = join_epsilon(precision, distance);
    let Some((normalised, origin)) = normalise(source, distance) else {
        return Vec::new();
    };

    let side = CavVector2::new(
        (side[0] - origin[0]) / distance,
        (side[1] - origin[1]) / distance,
    );
    let Some(closest) = normalised.closest_point(side, POSITION_EPSILON) else {
        return Vec::new();
    };

    // Which side the pick sits on: the sign of the cross product between the
    // polyline's direction there and the direction out to the pick.
    let start_index = closest.seg_start_index;
    let tangent = seg_tangent_vector(
        normalised.at(start_index),
        normalised.at(normalised.next_wrapping_index(start_index)),
        closest.seg_point,
    );
    let toward_pick = side - closest.seg_point;
    let cross = tangent.x * toward_pick.y - tangent.y * toward_pick.x;
    let signed_offset = if cross >= 0.0 { 1.0 } else { -1.0 };

    parallel_offset(&normalised, signed_offset, join_eps, join)
        .into_iter()
        .filter(|result| result.vertex_count() >= 2)
        .map(|result| Polyline {
            closed: result.is_closed(),
            vertices: result
                .iter_vertexes()
                .map(|vertex| PolylineVertex {
                    position: [
                        origin[0] + vertex.x * distance,
                        origin[1] + vertex.y * distance,
                    ],
                    bulge: vertex.bulge,
                })
                .collect(),
        })
        .collect()
}

/// Builds the offset input: translated to the first vertex, scaled so the
/// offset distance is 1, and with over-half-turn arcs split.
fn normalise(source: &Polyline, distance: f64) -> Option<(CavPolyline<f64>, [f64; 2])> {
    // Corrupt geometry is refused before the offset library sees it: its
    // index and arc code do not tolerate a NaN, and a NaN bulge would otherwise
    // be drawn as a straight segment.
    if !source.vertices.iter().all(|vertex| {
        vertex.position.iter().all(|value| value.is_finite()) && vertex.bulge.is_finite()
    }) {
        return None;
    }
    let first = source.vertices.first()?;
    let origin = first.position;
    let to_local = |point: [f64; 2]| {
        [
            (point[0] - origin[0]) / distance,
            (point[1] - origin[1]) / distance,
        ]
    };

    let count = source.vertices.len();
    if count < 2 {
        return None;
    }
    let segment_count = if source.closed { count } else { count - 1 };
    let mut out = if source.closed {
        CavPolyline::new_closed()
    } else {
        CavPolyline::new()
    };

    for index in 0..segment_count {
        let start = source.vertices[index];
        let end = source.vertices[(index + 1) % count];
        let bulge = start.bulge;
        let local = to_local(start.position);

        // CavalierContours carries at most a half turn per segment. Split a
        // major arc at its own midpoint; both halves keep the original circle
        // and direction of travel.
        if bulge.abs() > 1.0 {
            if let Some(arc) = BulgeArc::from_bulge(start.position, end.position, bulge) {
                let half_bulge = (arc.sweep / 8.0).tan();
                let midpoint = to_local(arc.sample(0.5));
                out.add(local[0], local[1], half_bulge);
                out.add(midpoint[0], midpoint[1], half_bulge);
                continue;
            }
        }

        out.add(local[0], local[1], bulge);
    }

    if !source.closed {
        let last = to_local(source.vertices[count - 1].position);
        out.add(last[0], last[1], 0.0);
    }

    // None from cavalier means no repeated position was found, so the input
    // stands as it is: that is the fallback, not a failure.
    let out = out.remove_repeat_pos(POSITION_EPSILON).unwrap_or(out);
    (out.vertex_count() >= 2).then_some((out, origin))
}

/// The offset proper: raw offsets both ways, sharpened joins, then the slice
/// pass that discards the parts the offset folded over.
fn parallel_offset(
    source: &CavPolyline<f64>,
    signed_offset: f64,
    join_eps: f64,
    join: JoinStyle,
) -> Vec<CavPolyline<f64>> {
    let options = PlineOffsetOptions {
        handle_self_intersects: true,
        pos_equal_eps: POSITION_EPSILON,
        slice_join_eps: join_eps,
        offset_dist_eps: join_eps,
        ..Default::default()
    };
    let index = source.create_approx_aabb_index();
    let mut raw: CavPolyline<f64> = create_raw_offset_polyline(source, signed_offset, POSITION_EPSILON);
    if raw.is_empty() {
        return Vec::new();
    }
    let mut dual: CavPolyline<f64> =
        create_raw_offset_polyline(source, -signed_offset, POSITION_EPSILON);
    sharpen_joins(&mut raw, source, join_eps, join);
    sharpen_joins(&mut dual, source, join_eps, join);

    let slices = slices_from_dual_raw_offsets(source, &raw, &dual, &index, signed_offset, &options);
    stitch_slices_together::<_, f64, CavPolyline<f64>>(
        &raw,
        &slices,
        source.is_closed(),
        raw.vertex_count(),
        &options,
    )
}

/// How the gap a convex corner opens on the outside of an offset is closed.
/// These are AutoCAD's OFFSETGAPTYPE values 0, 1 and 2.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum JoinStyle {
    /// The two offset pieces are extended until they meet at a sharp corner
    /// (OFFSETGAPTYPE 0, the default).
    #[default]
    Extend,
    /// The gap is filled with an arc of the offset distance about the source
    /// vertex, as the offset generates it (OFFSETGAPTYPE 1).
    Arc,
    /// The gap is filled with a straight chord between the two offset ends
    /// (OFFSETGAPTYPE 2).
    Chamfer,
}

/// Replaces the round joins the offset generates across convex corners with
/// the join the chosen [`JoinStyle`] asks for.
///
/// `cavalier_contours` connects the two offset pieces with an arc of the offset
/// radius centred on the source vertex. Those arcs are identified by that
/// radius and centre, and nothing else is touched. Runs before the
/// self-intersection pass, so the rewritten joins take part in it.
fn sharpen_joins(raw: &mut CavPolyline<f64>, source: &CavPolyline<f64>, join_eps: f64, join: JoinStyle) {
    if join == JoinStyle::Arc {
        return;
    }
    let sources = SourceVertexGrid::new(source, join_eps);
    let mut index = 0;
    loop {
        let count = raw.vertex_data.len();
        if count < 4 || index >= count {
            return;
        }
        if !sharpen_join_at(raw, index, &sources, join) {
            index += 1;
            continue;
        }
        // A rewritten join makes the join just before it eligible again. A
        // closed polyline's first join also reads the last vertex, so a change
        // at the end restarts from the start.
        index = if raw.is_closed && index + 3 >= count {
            0
        } else {
            index.saturating_sub(2)
        };
    }
}

/// The source's vertex positions, bucketed on cells one join tolerance wide,
/// so whether a join's centre sits on a source vertex is a look at the
/// neighbouring cells rather than a scan of the whole source.
struct SourceVertexGrid {
    cells: std::collections::HashMap<(i64, i64), Vec<[f64; 2]>>,
    join_eps: f64,
}

impl SourceVertexGrid {
    fn new(source: &CavPolyline<f64>, join_eps: f64) -> Self {
        let mut cells: std::collections::HashMap<(i64, i64), Vec<[f64; 2]>> =
            std::collections::HashMap::new();
        for vertex in source.iter_vertexes() {
            let key = Self::cell(vertex.x, vertex.y, join_eps);
            cells.entry(key).or_default().push([vertex.x, vertex.y]);
        }
        Self { cells, join_eps }
    }

    fn cell(x: f64, y: f64, join_eps: f64) -> (i64, i64) {
        ((x / join_eps).floor() as i64, (y / join_eps).floor() as i64)
    }

    /// Whether a source vertex lies within the join tolerance of `point`.
    fn has_vertex_near(&self, point: Vec2) -> bool {
        let (cx, cy) = Self::cell(point.x, point.y, self.join_eps);
        (-1..=1).any(|dx| {
            (-1..=1).any(|dy| {
                self.cells.get(&(cx + dx, cy + dy)).is_some_and(|members| {
                    members
                        .iter()
                        .any(|&[x, y]| Vec2::new(x, y).distance_squared(point) <= self.join_eps * self.join_eps)
                })
            })
        })
    }
}

/// The arc a join is: the offset radius about a source vertex, as a bulge arc
/// between its two offset ends. `None` for anything else, a straight segment
/// included.
fn join_arc(start: [f64; 2], end: [f64; 2], bulge: f64, sources: &SourceVertexGrid) -> Option<BulgeArc> {
    if bulge.abs() < POSITION_EPSILON {
        return None;
    }
    let arc = BulgeArc::from_bulge(start, end, bulge)?;
    // In normalised space the offset radius is exactly 1.
    if (arc.radius - 1.0).abs() > sources.join_eps {
        return None;
    }
    sources.has_vertex_near(Vec2::from(arc.center)).then_some(arc)
}

/// One offset piece beside a join: a straight segment, or the arc a bulge
/// encodes.
#[derive(Clone, Copy)]
enum JoinPiece {
    Line { start: [f64; 2], end: [f64; 2] },
    Arc(BulgeArc),
}

impl JoinPiece {
    fn new(start: [f64; 2], end: [f64; 2], bulge: f64) -> Option<Self> {
        if bulge.abs() < POSITION_EPSILON {
            Some(Self::Line { start, end })
        } else {
            BulgeArc::from_bulge(start, end, bulge).map(Self::Arc)
        }
    }
}

/// How far `point` lies beyond a piece, measured from its end (`at_end`) or
/// from its start, in the direction of travel. `Some` when `point` is on that
/// extension: the turn it takes is zero for a straight piece and the angle
/// swept about the arc's centre for an arc piece.
fn extension_turn(piece: &JoinPiece, point: [f64; 2], at_end: bool, eps: f64) -> Option<f64> {
    match *piece {
        JoinPiece::Line { start, end } => {
            let from = if at_end { end } else { start };
            let direction = [end[0] - start[0], end[1] - start[1]];
            let length = direction[0].hypot(direction[1]);
            if !(length > 0.0) {
                return None;
            }
            let along = ((point[0] - from[0]) * direction[0]
                + (point[1] - from[1]) * direction[1])
                / length;
            let beyond = if at_end { along >= -eps } else { along <= eps };
            beyond.then_some(0.0)
        }
        JoinPiece::Arc(arc) => {
            let angle = (point[1] - arc.center[1]).atan2(point[0] - arc.center[0]);
            let reference = if at_end { arc.end_angle } else { arc.start_angle };
            // Forward from the end, or backward from the start, along the
            // arc's own direction of travel.
            let forward = at_end == (arc.sweep >= 0.0);
            let turn = if forward {
                normalize_signed(angle - reference)
            } else {
                normalize_signed(reference - angle)
            };
            (turn >= -eps && turn < PI).then_some(turn)
        }
    }
}

/// The bulge of `piece` once it has been extended by `turn` at the end the
/// turn was measured from. `None` when the arc would grow past a half turn,
/// which the offset's arc handling does not carry.
fn extended_bulge(piece: &JoinPiece, turn: f64) -> Option<f64> {
    match *piece {
        JoinPiece::Line { .. } => Some(0.0),
        JoinPiece::Arc(arc) => {
            let sweep = if arc.sweep >= 0.0 {
                arc.sweep + turn
            } else {
                arc.sweep - turn
            };
            (sweep.abs() <= PI + 1e-9).then(|| (sweep / 4.0).tan())
        }
    }
}

/// Where two offset pieces that meet at a join close the gap between them once
/// each is extended past the join, and the bulge each then carries.
struct Extension {
    corner: [f64; 2],
    incoming_bulge: f64,
    outgoing_bulge: f64,
}

/// The sharp corner the two pieces make when extended across the join from
/// `join_start` to `join_end`. Lines meet where their lines cross; a line and
/// an arc or two arcs meet at the intersection nearest the join that lies
/// forward of the incoming piece and backward of the outgoing one. `None`
/// when they do not meet ahead of the gap.
fn extend_across_join(
    incoming: JoinPiece,
    outgoing: JoinPiece,
    join_start: [f64; 2],
    join_end: [f64; 2],
    eps: f64,
) -> Option<Extension> {
    let candidates: Vec<[f64; 2]> = match (incoming, outgoing) {
        (JoinPiece::Line { start: a0, end: a1 }, JoinPiece::Line { start: b0, end: b1 }) => {
            // Lines are taken whole, as they always were at a join.
            let corner = segment_crossing(a0, a1, b0, b1)?;
            return Some(Extension {
                corner,
                incoming_bulge: 0.0,
                outgoing_bulge: 0.0,
            });
        }
        (JoinPiece::Line { start, end }, JoinPiece::Arc(arc)) => {
            let direction = [end[0] - start[0], end[1] - start[1]];
            line_circle(end, direction, arc.center, arc.radius)
                .into_iter()
                .map(|t| [end[0] + t * direction[0], end[1] + t * direction[1]])
                .collect()
        }
        (JoinPiece::Arc(arc), JoinPiece::Line { start, end }) => {
            let direction = [end[0] - start[0], end[1] - start[1]];
            line_circle(start, direction, arc.center, arc.radius)
                .into_iter()
                .map(|t| [start[0] + t * direction[0], start[1] + t * direction[1]])
                .collect()
        }
        (JoinPiece::Arc(a), JoinPiece::Arc(b)) => {
            circle_circle_points(a.center, a.radius, b.center, b.radius)
        }
    };

    let mut best: Option<([f64; 2], f64, f64, f64)> = None;
    for corner in candidates {
        let (Some(turn_in), Some(turn_out)) = (
            extension_turn(&incoming, corner, true, eps),
            extension_turn(&outgoing, corner, false, eps),
        ) else {
            continue;
        };
        let score = (corner[0] - join_start[0]).hypot(corner[1] - join_start[1])
            + (corner[0] - join_end[0]).hypot(corner[1] - join_end[1]);
        if best.is_none_or(|(_, _, _, best_score)| score < best_score) {
            best = Some((corner, turn_in, turn_out, score));
        }
    }
    let (corner, turn_in, turn_out, _) = best?;
    Some(Extension {
        corner,
        incoming_bulge: extended_bulge(&incoming, turn_in)?,
        outgoing_bulge: extended_bulge(&outgoing, turn_out)?,
    })
}

/// One step of the sharpening pass at `index`. When that vertex begins a join
/// arc (see [`join_arc`]), the join is rewritten for `join`: a chord, or the
/// corner the two pieces make when extended. Returns whether the polyline
/// changed. A join whose pieces do not meet ahead of the gap is left as the
/// arc it is.
fn sharpen_join_at(
    raw: &mut CavPolyline<f64>,
    index: usize,
    sources: &SourceVertexGrid,
    join: JoinStyle,
) -> bool {
    let count = raw.vertex_data.len();
    if !raw.is_closed && index == 0 {
        return false;
    }
    let Some(next) = step(index, count, raw.is_closed) else {
        return false;
    };
    let Some(after) = step(next, count, raw.is_closed) else {
        return false;
    };
    let previous = if index > 0 {
        index - 1
    } else if raw.is_closed {
        count - 1
    } else {
        return false;
    };

    let start = raw.vertex_data[index];
    let end = raw.vertex_data[next];
    let before = raw.vertex_data[previous];
    let beyond = raw.vertex_data[after];
    let start_at = [start.x, start.y];
    let end_at = [end.x, end.y];
    let before_at = [before.x, before.y];
    let beyond_at = [beyond.x, beyond.y];

    if join_arc(start_at, end_at, start.bulge, sources).is_none() {
        return false;
    }
    if join == JoinStyle::Chamfer {
        raw.vertex_data[index].bulge = 0.0;
        return true;
    }
    // A neighbouring join is a corner of its own and is rewritten on its own
    // turn, not as part of this one.
    if join_arc(before_at, start_at, before.bulge, sources).is_some()
        || join_arc(end_at, beyond_at, end.bulge, sources).is_some()
    {
        return false;
    }
    let (Some(incoming), Some(outgoing)) = (
        JoinPiece::new(before_at, start_at, before.bulge),
        JoinPiece::new(end_at, beyond_at, end.bulge),
    ) else {
        return false;
    };
    let Some(extension) = extend_across_join(incoming, outgoing, start_at, end_at, sources.join_eps)
    else {
        return false;
    };

    raw.vertex_data[previous].bulge = extension.incoming_bulge;
    raw.vertex_data[index].x = extension.corner[0];
    raw.vertex_data[index].y = extension.corner[1];
    raw.vertex_data[index].bulge = extension.outgoing_bulge;
    raw.vertex_data.remove(next);
    true
}

/// The restarting pass this module used before: each change rescans from the
/// first vertex. Kept only as the reference the one-pass version must match.
#[cfg(test)]
fn sharpen_joins_reference(
    raw: &mut CavPolyline<f64>,
    source: &CavPolyline<f64>,
    join_eps: f64,
    join: JoinStyle,
) {
    if join == JoinStyle::Arc {
        return;
    }
    let sources = SourceVertexGrid::new(source, join_eps);
    'restart: loop {
        if raw.vertex_data.len() < 4 {
            return;
        }
        for index in 0..raw.vertex_data.len() {
            if sharpen_join_at(raw, index, &sources, join) {
                continue 'restart;
            }
        }
        return;
    }
}

/// The next index, wrapping only on a closed polyline.
fn step(index: usize, count: usize, closed: bool) -> Option<usize> {
    if index + 1 < count {
        Some(index + 1)
    } else if closed {
        Some(0)
    } else {
        None
    }
}

/// Where the lines through `p0→p1` and `q0→q1` cross, as a point.
fn segment_crossing(
    p0: [f64; 2],
    p1: [f64; 2],
    q0: [f64; 2],
    q1: [f64; 2],
) -> Option<[f64; 2]> {
    let d = [p1[0] - p0[0], p1[1] - p0[1]];
    let e = [q1[0] - q0[0], q1[1] - q0[1]];
    let (t, _) = line_line(p0, d, q0, e)?;
    Some([p0[0] + t * d[0], p0[1] + t * d[1]])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_non_finite_vertex_or_bulge_is_refused_rather_than_offset() {
        let open = |middle: PolylineVertex| Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                middle,
                PolylineVertex::straight([10.0, 10.0]),
            ],
            closed: false,
        };
        let nan_vertex = open(PolylineVertex::straight([f64::NAN, 0.0]));
        assert!(offset_polyline(&nan_vertex, 1.0, [0.0, 1.0], Tolerance::default()).is_empty());
        // A NaN bulge must not become a straight segment of the offset.
        let nan_bulge = open(PolylineVertex {
            position: [5.0, 0.0],
            bulge: f64::NAN,
        });
        assert!(offset_polyline(&nan_bulge, 1.0, [0.0, 1.0], Tolerance::default()).is_empty());
    }

    fn rectangle(width: f64, height: f64) -> Polyline {
        Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([width, 0.0]),
                PolylineVertex::straight([width, height]),
                PolylineVertex::straight([0.0, height]),
            ],
            closed: true,
        }
    }

    #[test]
    fn offsetting_outward_grows_the_loop() {
        let out = offset_polyline(&rectangle(10.0, 6.0), 1.0, [-5.0, 3.0], Tolerance::default());
        assert_eq!(out.len(), 1);
        let xs: Vec<f64> = out[0].vertices.iter().map(|v| v.position[0]).collect();
        let min = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(min < -0.5, "outward offset should pass x = 0, got {min}");
    }

    #[test]
    fn offsetting_inward_shrinks_the_loop() {
        let out = offset_polyline(&rectangle(10.0, 6.0), 1.0, [5.0, 3.0], Tolerance::default());
        assert_eq!(out.len(), 1);
        let xs: Vec<f64> = out[0].vertices.iter().map(|v| v.position[0]).collect();
        let min = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(min > 0.5, "inward offset should stay past x = 0, got {min}");
    }

    #[test]
    fn a_closed_source_offsets_to_a_closed_result() {
        let out = offset_polyline(&rectangle(10.0, 6.0), 1.0, [5.0, 3.0], Tolerance::default());
        assert!(out[0].closed);
    }

    #[test]
    fn corners_stay_sharp_rather_than_rounding() {
        // A rounded join would leave a bulge on the corner vertices.
        let out = offset_polyline(&rectangle(10.0, 6.0), 1.0, [-5.0, 3.0], Tolerance::default());
        assert!(
            out[0].vertices.iter().all(|v| v.bulge.abs() < 1e-6),
            "expected sharp corners, found a bulge: {:?}",
            out[0].vertices
        );
    }

    #[test]
    fn an_inward_offset_wider_than_the_shape_collapses() {
        // Offsetting a 10x6 rectangle 5 inward leaves nothing coherent.
        let out = offset_polyline(&rectangle(10.0, 6.0), 5.0, [5.0, 3.0], Tolerance::default());
        assert!(out.is_empty(), "expected collapse, got {out:?}");
    }

    #[test]
    fn an_open_polyline_offsets_without_closing() {
        let source = Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([10.0, 0.0]),
                PolylineVertex::straight([10.0, 6.0]),
            ],
            closed: false,
        };
        let out = offset_polyline(&source, 1.0, [5.0, 1.0], Tolerance::default());
        assert_eq!(out.len(), 1);
        assert!(!out[0].closed);
    }

    /// A 10 by 6 box whose top edge is a convex arc, so both top corners are
    /// convex arc/line corners. The arc (bulge 0.5) bulges up out of the top.
    fn arc_topped_box() -> Polyline {
        Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([10.0, 0.0]),
                PolylineVertex::curved([10.0, 6.0], 0.5),
                PolylineVertex::straight([0.0, 6.0]),
            ],
            closed: true,
        }
    }

    fn corner_gap(a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    /// The arcs the polyline's bulges describe.
    fn bulge_arcs(poly: &Polyline) -> Vec<BulgeArc> {
        let count = poly.vertices.len();
        (0..count)
            .filter(|&i| poly.closed || i + 1 < count)
            .filter_map(|i| {
                let start = poly.vertices[i];
                let end = poly.vertices[(i + 1) % count];
                BulgeArc::from_bulge(start.position, end.position, start.bulge)
            })
            .collect()
    }

    /// Whether the polyline has a straight segment joining `a` and `b`.
    fn has_chord(poly: &Polyline, a: [f64; 2], b: [f64; 2]) -> bool {
        let count = poly.vertices.len();
        (0..count)
            .filter(|&i| poly.closed || i + 1 < count)
            .any(|i| {
                let start = poly.vertices[i];
                let end = poly.vertices[(i + 1) % count];
                start.bulge == 0.0
                    && ((corner_gap(start.position, a) < 1e-6 && corner_gap(end.position, b) < 1e-6)
                        || (corner_gap(start.position, b) < 1e-6
                            && corner_gap(end.position, a) < 1e-6))
            })
    }

    /// The top arc of `arc_topped_box` and the height at which the offset of its
    /// outer side meets the offset of a vertical edge, which is a reach of 6
    /// from the arc's centre at either top corner.
    fn top_arc_corner_height(distance: f64) -> (BulgeArc, f64) {
        let top = BulgeArc::from_bulge([10.0, 6.0], [0.0, 6.0], 0.5).expect("the top arc");
        let outer = top.radius + distance;
        let reach = 6.0_f64;
        let height = top.center[1] + (outer * outer - reach * reach).sqrt();
        (top, height)
    }

    #[test]
    fn a_convex_arc_corner_extends_to_a_sharp_corner_by_default() {
        let out = offset_polyline(&arc_topped_box(), 1.0, [5.0, 20.0], Tolerance::default());
        assert_eq!(out.len(), 1);
        assert!(out[0].closed);
        let (_, height) = top_arc_corner_height(1.0);
        for corner in [[11.0, height], [-1.0, height]] {
            assert!(
                out[0].vertices.iter().any(|v| corner_gap(v.position, corner) < 1e-6),
                "no sharp corner at {corner:?} in {:?}",
                out[0].vertices
            );
        }
        assert!(
            bulge_arcs(&out[0]).iter().all(|arc| (arc.radius - 1.0).abs() > 1e-6),
            "extending should leave no join arc of the offset radius"
        );
    }

    #[test]
    fn an_arc_corner_closes_with_an_arc_of_the_offset_distance_under_style_1() {
        let out = offset_polyline_with_join(
            &arc_topped_box(),
            1.0,
            [5.0, 20.0],
            Tolerance::default(),
            JoinStyle::Arc,
        );
        assert_eq!(out.len(), 1);
        assert!(out[0].closed);
        let joins: Vec<BulgeArc> = bulge_arcs(&out[0])
            .into_iter()
            .filter(|arc| (arc.radius - 1.0).abs() < 1e-6)
            .collect();
        for vertex in [[10.0, 6.0], [0.0, 6.0]] {
            assert!(
                joins.iter().any(|arc| corner_gap(arc.center, vertex) < 1e-6),
                "no join about {vertex:?} among {joins:?}"
            );
        }
        let (_, height) = top_arc_corner_height(1.0);
        assert!(
            out[0].vertices.iter().all(|v| corner_gap(v.position, [11.0, height]) > 1e-3),
            "style 1 must not extend to a sharp corner"
        );
    }

    #[test]
    fn an_arc_corner_closes_with_a_chord_under_style_2() {
        let out = offset_polyline_with_join(
            &arc_topped_box(),
            1.0,
            [5.0, 20.0],
            Tolerance::default(),
            JoinStyle::Chamfer,
        );
        assert_eq!(out.len(), 1);
        assert!(out[0].closed);
        let (top, _) = top_arc_corner_height(1.0);
        // Each offset end of the top arc sits one offset distance out from its
        // corner, along the radius through that corner.
        let on_arc = |corner: [f64; 2]| {
            let scale = 1.0 / top.radius;
            [
                corner[0] + (corner[0] - top.center[0]) * scale,
                corner[1] + (corner[1] - top.center[1]) * scale,
            ]
        };
        assert!(
            has_chord(&out[0], [11.0, 6.0], on_arc([10.0, 6.0])),
            "no chord across the right corner in {:?}",
            out[0].vertices
        );
        assert!(
            has_chord(&out[0], on_arc([0.0, 6.0]), [-1.0, 6.0]),
            "no chord across the left corner in {:?}",
            out[0].vertices
        );
        assert!(
            bulge_arcs(&out[0]).iter().all(|arc| (arc.radius - 1.0).abs() > 1e-6),
            "a chord replaces the join arc"
        );
    }

    #[test]
    fn a_zero_distance_offset_does_nothing() {
        assert!(offset_polyline(&rectangle(10.0, 6.0), 0.0, [5.0, 3.0], Tolerance::default()).is_empty());
    }

    #[test]
    fn too_few_vertices_offset_to_nothing() {
        let lone = Polyline {
            vertices: vec![PolylineVertex::straight([0.0, 0.0])],
            closed: false,
        };
        assert!(offset_polyline(&lone, 1.0, [1.0, 1.0], Tolerance::default()).is_empty());
    }

    #[test]
    fn survey_coordinates_offset_by_the_distance_asked_for() {
        // The conditioning claim, exercised: same rectangle at a UTM origin.
        let origin = [512_345.678, 4_512_345.678];
        let source = Polyline {
            vertices: vec![
                PolylineVertex::straight(origin),
                PolylineVertex::straight([origin[0] + 10.0, origin[1]]),
                PolylineVertex::straight([origin[0] + 10.0, origin[1] + 6.0]),
                PolylineVertex::straight([origin[0], origin[1] + 6.0]),
            ],
            closed: true,
        };
        let out = offset_polyline(&source, 1.0, [origin[0] + 5.0, origin[1] + 3.0], Tolerance::default());
        assert_eq!(out.len(), 1);
        let xs: Vec<f64> = out[0].vertices.iter().map(|v| v.position[0]).collect();
        let min = xs.iter().cloned().fold(f64::INFINITY, f64::min);
        assert!(
            (min - (origin[0] + 1.0)).abs() < 1e-6,
            "inward edge should sit 1 from the source, got {}",
            min - origin[0]
        );
    }

    /// A closed star with `spikes` outer tips at radius 10 and as many inner
    /// corners at radius 9: each outer tip is a convex corner that offsets to a
    /// join arc.
    fn star(spikes: usize) -> CavPolyline<f64> {
        let mut star = CavPolyline::new_closed();
        for index in 0..spikes {
            let outer = std::f64::consts::TAU * index as f64 / spikes as f64;
            let inner = std::f64::consts::TAU * (index as f64 + 0.5) / spikes as f64;
            star.add(10.0 * outer.cos(), 10.0 * outer.sin(), 0.0);
            star.add(9.0 * inner.cos(), 9.0 * inner.sin(), 0.0);
        }
        star
    }

    #[test]
    fn the_one_pass_sharpening_matches_the_restarting_pass_vertex_for_vertex() {
        let source = star(600);
        let raw = || create_raw_offset_polyline(&source, 1.0, POSITION_EPSILON);
        let mut one_pass = raw();
        sharpen_joins(&mut one_pass, &source, join_epsilon(Tolerance::default(), 1.0), JoinStyle::Extend);
        let mut reference = raw();
        sharpen_joins_reference(&mut reference, &source, join_epsilon(Tolerance::default(), 1.0), JoinStyle::Extend);
        assert!(
            one_pass.vertex_data.len() < raw().vertex_data.len(),
            "some joins are sharpened"
        );
        assert_eq!(one_pass.vertex_data.len(), reference.vertex_data.len());
        for (a, b) in one_pass.vertex_data.iter().zip(&reference.vertex_data) {
            assert!(
                (a.x - b.x).abs() <= 1e-9 && (a.y - b.y).abs() <= 1e-9 && (a.bulge - b.bulge).abs() <= 1e-9,
                "{a:?} vs {b:?}"
            );
        }
    }

    /// The quarter circle of radius `r` about the origin, from (r, 0) to (0, r).
    fn quarter_arc(r: f64) -> Polyline {
        Polyline {
            vertices: vec![
                PolylineVertex::curved([r, 0.0], (std::f64::consts::FRAC_PI_2 / 4.0).tan()),
                PolylineVertex::straight([0.0, r]),
            ],
            closed: false,
        }
    }

    /// Every arc in `out` lies on the circle of `radius` about `centre`, and
    /// at least one arc is there to check.
    fn assert_arcs_about(out: &[Polyline], centre: [f64; 2], radius: f64) {
        let mut arcs = 0;
        for polyline in out {
            let count = polyline.vertices.len();
            for index in 0..count {
                let start = polyline.vertices[index];
                if start.bulge.abs() < 1e-12 {
                    continue;
                }
                let next = if index + 1 < count {
                    index + 1
                } else if polyline.closed {
                    0
                } else {
                    continue;
                };
                let arc = BulgeArc::from_bulge(start.position, polyline.vertices[next].position, start.bulge)
                    .expect("an arc");
                arcs += 1;
                let off = (arc.center[0] - centre[0]).hypot(arc.center[1] - centre[1]);
                assert!(off < 1e-9, "centre {:?} is {off} from {centre:?}", arc.center);
                assert!(
                    (arc.radius - radius).abs() < 1e-9,
                    "radius {} is not {radius}",
                    arc.radius
                );
            }
        }
        assert!(arcs > 0, "the offset keeps an arc");
    }

    #[test]
    fn a_quarter_arc_offsets_to_a_concentric_arc_a_distance_away() {
        let source = quarter_arc(10.0);
        // Toward the centre, the arc moves in to radius 8; away from it, out to 12.
        assert_arcs_about(&offset_polyline(&source, 2.0, [1.0, 1.0], Tolerance::default()), [0.0, 0.0], 8.0);
        assert_arcs_about(&offset_polyline(&source, 2.0, [9.0, 9.0], Tolerance::default()), [0.0, 0.0], 12.0);
    }

    #[test]
    fn a_major_arc_offsets_about_its_own_centre() {
        // The 270-degree arc from (10, 0) round to (0, 10), clockwise: a bulge
        // of tan(-3π/8). The offset splits it, and every piece stays on the
        // circle of radius 10 moved by the distance.
        let source = Polyline {
            vertices: vec![
                PolylineVertex::curved([10.0, 0.0], (-3.0 * std::f64::consts::FRAC_PI_2 / 4.0).tan()),
                PolylineVertex::straight([0.0, 10.0]),
            ],
            closed: false,
        };
        assert_arcs_about(&offset_polyline(&source, 2.0, [-20.0, -20.0], Tolerance::default()), [0.0, 0.0], 12.0);
        assert_arcs_about(&offset_polyline(&source, 2.0, [-0.1, -0.1], Tolerance::default()), [0.0, 0.0], 8.0);
    }

    #[test]
    fn an_arc_offset_past_its_radius_collapses() {
        // A radius-1 quarter arc moved 2 toward its centre has no radius left.
        assert!(offset_polyline(&quarter_arc(1.0), 2.0, [0.1, 0.1], Tolerance::default()).is_empty());
    }

    #[test]
    fn an_arc_segment_survives_the_round_trip() {
        let source = Polyline {
            vertices: vec![
                PolylineVertex::curved([0.0, 0.0], 1.0),
                PolylineVertex::straight([4.0, 0.0]),
            ],
            closed: true,
        };
        let out = offset_polyline(&source, 0.5, [2.0, 0.1], Tolerance::default());
        assert!(!out.is_empty());
        assert!(
            out.iter().any(|p| p.vertices.iter().any(|v| v.bulge.abs() > 1e-6)),
            "the arc should still be an arc after offsetting"
        );
    }
}
