// Fillet / Chamfer — ribbon definitions + full command implementations.
//
// FILLET (F):
//   Supports: Line-Line, Line-Arc, Arc-Line, Arc-Arc.
//   Finds intersection, computes tangent arc of radius R, trims both entities.
//   R=0 just extends/trims to the exact intersection (sharp corner).
//
// CHAMFER (CHA):
//   Pick two lines (line-only; arcs are not chamferable).
//   Finds intersection, backs off dist1 along line 1 and dist2 along line 2.

use codec::entities::{Arc as ArcEnt, Line as LineEnt, LwPolyline, LwVertex};

// Shared plane geometry, from opencadkernel via the local adapters.
use super::geom;
use super::geom::{arc_points as arc_pts, line_line as ll, normalize_angle as norm_angle};
use kernel::geom2d::{
    angle_within_arc, arc_span, circle_circle_points as circle_circle_pts, fillet_between_rays,
    fillets_between, line_circle,
    Arc as KernelArc, Curve as KernelCurve, Fillet as KernelFillet,
    Line as KernelLine, Tolerance,
};
use codec::entities::EntityCommon;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use crate::t;

const TAU: f64 = std::f64::consts::TAU;

/// How close two positions must be to count as one while a fillet is being
/// placed. Loose enough to survive the rounding in a drawing's stored
/// coordinates, tight enough not to merge two distinct candidate centres.
const FILLET_TOLERANCE: f64 = 1.0e-9;

use crate::command::{CadCommand, CmdResult};
use crate::modules::draw::defaults;
use crate::modules::IconKind;
use crate::scene::model::wire_model::WireModel;

use super::entity_index::{fill_placeholder_handles, ModifyEntityIndex};

// ── Dropdown constants ─────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "fillet_chamfer";
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/fillet.svg"));

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    (
        "FILLET",
        "Fillet",
        IconKind::Svg(include_bytes!("../../../../assets/icons/fillet.svg")),
    ),
    (
        "CHAMFER",
        "Chamfer",
        IconKind::Svg(include_bytes!("../../../../assets/icons/chamfer.svg")),
    ),
    (
        "BLEND",
        "Blend Curves",
        IconKind::Svg(include_bytes!("../../../../assets/icons/blend.svg")),
    ),
];

// ══════════════════════════════════════════════════════════════════════════
// Geometry
// ══════════════════════════════════════════════════════════════════════════

/// Extract coords and unit direction for a Line entity.
fn line_geom(l: &LineEnt) -> ([f64; 2], [f64; 2], [f64; 2], f64) {
    let p1 = [l.start.x, l.start.y];
    let p2 = [l.end.x, l.end.y];
    let dx = p2[0] - p1[0];
    let dy = p2[1] - p1[1];
    let len = (dx * dx + dy * dy).sqrt().max(1e-12);
    (p1, p2, [dx / len, dy / len], len)
}

/// Project click onto line, returning t ∈ ℝ.
fn project_click(click: [f64; 2], p1: [f64; 2], unit: [f64; 2]) -> f64 {
    (click[0] - p1[0]) * unit[0] + (click[1] - p1[1]) * unit[1]
}

// ── Fillet ─────────────────────────────────────────────────────────────────
/// Fillet two parallel lines with a semicircle tangent to both.
///
/// The current FILLET radius is intentionally ignored for parallel lines:
/// the effective radius is half the perpendicular distance between them.
///
/// The endpoint of the first line nearest its pick determines where the
/// semicircle is placed. The second line is trimmed or extended to the
/// corresponding perpendicular tangent point.
fn fillet_parallel_lines(
    l1: &LineEnt,
    click1: [f64; 2],
    l2: &LineEnt,
    click2: [f64; 2],
) -> Option<(EntityType, EntityType, Option<EntityType>)> {
    let (p1, p2, u1, len1) = line_geom(l1);
    let (p3, _p4, u2, len2) = line_geom(l2);

    if len1 <= 1.0e-12 || len2 <= 1.0e-12 {
        return None;
    }

    // This helper is only for parallel / anti-parallel lines.
    let cross = u1[0] * u2[1] - u1[1] * u2[0];
    if cross.abs() > 1.0e-6 {
        return None;
    }

    // The pick on the first line determines which end receives the round.
    let dist_sq = |a: [f64; 2], b: [f64; 2]| {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        dx * dx + dy * dy
    };

    let (tangent1, other1) = if dist_sq(click1, p1) <= dist_sq(click1, p2) {
        (p1, p2)
    } else {
        (p2, p1)
    };

    // Unit normal to line 1. Project tangent1 perpendicularly onto line 2.
    let normal = [-u1[1], u1[0]];
    let separation =
        (p3[0] - tangent1[0]) * normal[0] + (p3[1] - tangent1[1]) * normal[1];

    if separation.abs() <= 1.0e-9 {
        // Coincident lines do not define a useful semicircle.
        return None;
    }

    let tangent2 = [
        tangent1[0] + normal[0] * separation,
        tangent1[1] + normal[1] * separation,
    ];

    let centre = [
        (tangent1[0] + tangent2[0]) * 0.5,
        (tangent1[1] + tangent2[1]) * 0.5,
    ];

    let radius = separation.abs() * 0.5;

    // Keep the existing part of each selected line and trim/extend the picked
    // end to its tangent point.
    // tangent1 is already an endpoint of line 1, so line 1 keeps its whole body.
    // Trimming it to that endpoint again would make a pick just past the end
    // collapse the line to zero length.
    let new_l1 = l1.clone();
    let new_l2 = trim_line_to_point(l2, tangent2, click2)?;

    // The semicircle must bulge away from the retained portion of line 1.
    // `other1 - tangent1` points back into the line, so negate it.
    let keep = [
        other1[0] - tangent1[0],
        other1[1] - tangent1[1],
    ];
    let keep_len = (keep[0] * keep[0] + keep[1] * keep[1]).sqrt();

    if keep_len <= 1.0e-12 {
        return None;
    }

    let bulge_dir = [-keep[0] / keep_len, -keep[1] / keep_len];

    let a1 = norm_angle(
        (tangent1[1] - centre[1]).atan2(tangent1[0] - centre[0]),
    );
    let a2 = norm_angle(
        (tangent2[1] - centre[1]).atan2(tangent2[0] - centre[0]),
    );

    // Between two antipodal points there are two possible semicircles.
    // Determine which CCW orientation bulges toward the selected end.
    let midpoint_angle = a1 + std::f64::consts::FRAC_PI_2;
    let midpoint_dir = [midpoint_angle.cos(), midpoint_angle.sin()];

    let candidate_matches =
        midpoint_dir[0] * bulge_dir[0] + midpoint_dir[1] * bulge_dir[1] >= 0.0;

    let (start_angle, end_angle) = if candidate_matches {
        (a1, a2)
    } else {
        (a2, a1)
    };

    let mut arc = ArcEnt::new();
    arc.common = l1.common.clone();
    arc.common.handle = Handle::NULL;
    arc.center = Vector3::new(centre[0], centre[1], l1.start.z);
    arc.radius = radius;
    arc.start_angle = start_angle;
    arc.end_angle = end_angle;

    Some((
        EntityType::Line(new_l1),
        EntityType::Line(new_l2),
        Some(EntityType::Arc(arc)),
    ))
}
/// Compute fillet: trim l1/l2 and insert a tangent arc of `radius`.
/// Returns (trimmed_l1, trimmed_l2, fillet_arc).
fn compute_fillet(
    l1: &LineEnt,
    click1: [f64; 2],
    l2: &LineEnt,
    click2: [f64; 2],
    radius: f64,
) -> Option<(EntityType, EntityType, Option<EntityType>)> {
    let (p1, p2, u1, _len1) = line_geom(l1);
    let (p3, p4, u2, _len2) = line_geom(l2);

    // Parallel lines are a special FILLET case: there is no intersection.
    // Build the tangent semicircle directly, temporarily ignoring the
    // configured radius.
    let cross = u1[0] * u2[1] - u1[1] * u2[0];

    if cross.abs() <= 1.0e-6 {
        return fillet_parallel_lines(l1, click1, l2, click2);
    }

    // Intersection of infinite non-parallel lines.
    let (t_p, _u_p) =
        ll(p1[0], p1[1], u1[0], u1[1], p3[0], p3[1], u2[0], u2[1])?;

    // Intersection point
    let px = p1[0] + t_p * u1[0];
    let py = p1[1] + t_p * u1[1];

    // Direction from P toward each click (the "keep" side)
    let picked_side = |click: [f64; 2], a: [f64; 2], b: [f64; 2], unit: [f64; 2]| {
        let picked = project_click(click, [px, py], unit);
        if picked.abs() > 1e-9 {
            picked
        } else {
            // Clicking exactly on the intersection is common when the two
            // entities already meet. Fall back to the existing segment's
            // midpoint so entity start/end storage order cannot flip the side
            // FILLET keeps (#616).
            project_click([(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5], [px, py], unit)
        }
    };
    let s1 = picked_side(click1, p1, p2, u1); // positive = along u1
    let s2 = picked_side(click2, p3, p4, u2);
    let dir1 = if s1 >= 0.0 {
        [u1[0], u1[1]]
    } else {
        [-u1[0], -u1[1]]
    };
    let dir2 = if s2 >= 0.0 {
        [u2[0], u2[1]]
    } else {
        [-u2[0], -u2[1]]
    };


    let z = l1.start.z;

    if radius < 1e-9 {
        // r = 0: extend/trim the endpoint opposite each clicked keep-side.
        // The old path chose by the sign of t_p/u_p, so reversing an entity's
        // stored direction changed the result and an intersection at its start
        // could collapse the whole line (#616).
        let intersection = [px, py];
        let new_l1 = trim_to_xy(l1, intersection, dir1, u1)?;
        let new_l2 = trim_to_xy(l2, intersection, dir2, u2)?;
        return Some((EntityType::Line(new_l1), EntityType::Line(new_l2), None));
    }

    let rounded = fillet_between_rays([px, py], dir1, dir2, radius)?;

    // Each tangent point must lie on the drawn part of its line, with some of
    // that part left beyond it; otherwise the trimmed line would run past its
    // own end. The caller reports that as no fillet of this radius.
    let reach = |tangent: [f64; 2], dir: [f64; 2]| (tangent[0] - px) * dir[0] + (tangent[1] - py) * dir[1];
    if !leaves_drawn_part(l1, [px, py], dir1, reach(rounded.tangent1, dir1))
        || !leaves_drawn_part(l2, [px, py], dir2, reach(rounded.tangent2, dir2))
    {
        return None;
    }

    // Trim each line back to where the arc meets it.
    let new_l1 = trim_to_xy(l1, rounded.tangent1, dir1, u1)?;
    let new_l2 = trim_to_xy(l2, rounded.tangent2, dir2, u2)?;

    let mut arc = ArcEnt::new();
    arc.common = l1.common.clone();
    arc.common.handle = Handle::NULL;
    arc.center = Vector3::new(rounded.centre[0], rounded.centre[1], z);
    arc.radius = radius;
    arc.start_angle = rounded.start_angle;
    arc.end_angle = rounded.end_angle;

    Some((
        EntityType::Line(new_l1),
        EntityType::Line(new_l2),
        Some(EntityType::Arc(arc)),
    ))
}

/// Move the endpoint opposite the selected keep-side to the tangent point.
/// A typed fillet radius or chamfer distance: a finite length of zero or more.
/// Anything else is refused by name, so the prompt can ask again.
fn parse_distance(text: &str) -> Result<f64, String> {
    let typed = text.trim();
    match crate::entities::common::parse_typed_length(typed) {
        Some(value) if value.is_finite() && value >= 0.0 => Ok(value),
        Some(value) if value.is_finite() => Err(crate::tf!(
            "{typed} is negative; enter zero or a positive length.",
            typed = typed
        )
        .into_owned()),
        _ => Err(crate::tf!("\"{typed}\" is not a length.", typed = typed).into_owned()),
    }
}

/// Whether a point `dist` along `dir` from `corner` can be reached by `line`
/// and leaves some of it: the point is on the `dir` side of the corner and
/// before the line's far end. A point between the corner and the line's near
/// end is reached by extending the line to it, as AutoCAD does for a line that
/// stops short of its corner. Only a point at or past the far end cannot be
/// made, since the trimmed line would then run past its own end.
fn leaves_drawn_part(line: &LineEnt, corner: [f64; 2], dir: [f64; 2], dist: f64) -> bool {
    const TOLERANCE: f64 = 1e-9;
    let reach = |end: [f64; 2]| (end[0] - corner[0]) * dir[0] + (end[1] - corner[1]) * dir[1];
    let far = reach([line.start.x, line.start.y]).max(reach([line.end.x, line.end.y]));
    dist >= -TOLERANCE && dist < far - TOLERANCE
}

fn trim_to_xy(
    orig: &LineEnt,
    tangent: [f64; 2],
    dir: [f64; 2],
    unit: [f64; 2],
) -> Option<LineEnt> {
    let z = orig.start.z;
    let mut l = orig.clone();
    l.common.handle = Handle::NULL;

    // dir is positive along unit → keep the portion beyond the tangent in that direction
    // dir positive: keep from t_tan to +∞ (i.e. set start to tangent point)
    // dir negative: keep from -∞ to t_tan (i.e. set end to tangent point)
    let dot = dir[0] * unit[0] + dir[1] * unit[1]; // +1 or -1

    if dot > 0.0 {
        // keep from tangent to end → move start to tangent point
        l.start = Vector3::new(tangent[0], tangent[1], z);
    } else {
        // keep from start to tangent → move end to tangent point
        l.end = Vector3::new(tangent[0], tangent[1], z);
    }
    Some(l)
}

// ── Point-generation helpers ──────────────────────────────────────────────

fn line_pts(l: &LineEnt) -> Vec<[f64; 3]> {
    geom::line_points(
        [l.start.x, l.start.y, l.start.z],
        [l.end.x, l.end.y, l.end.z],
    )
}

fn entity_pts(e: &EntityType) -> Vec<[f64; 3]> {
    match e {
        EntityType::Line(l) => line_pts(l),
        EntityType::Arc(a) => arc_pts(
            a.center.x,
            a.center.y,
            a.radius,
            a.start_angle,
            a.end_angle,
            a.center.z,
        ),
        EntityType::LwPolyline(p) => lwpoly_pts(p),
        _ => vec![],
    }
}

// ── Arc geometry helpers ───────────────────────────────────────────────────

/// Extract center, radius, start/end angle (radians), elevation from an arc.
fn arc_geom(a: &ArcEnt) -> ([f64; 2], f64, f64, f64, f64) {
    (
        [a.center.x, a.center.y],
        a.radius,
        a.start_angle,
        a.end_angle,
        a.center.z,
    )
}

/// Project a pick point onto an arc: return the angle in radians.
fn arc_angle_at(center: [f64; 2], pt: [f64; 2]) -> f64 {
    norm_angle((pt[1] - center[1]).atan2(pt[0] - center[0]))
}

/// Clamp angle `a` into the arc range (CCW from `start` to `end`).
/// Returns the nearer endpoint if `a` is outside.
fn clamp_angle_to_arc(a: f64, start: f64, end: f64) -> f64 {
    if angle_within_arc(a, start, end) {
        return a;
    }
    let span = arc_span(start, end);
    let rel = (a - start).rem_euclid(TAU);
    if rel < span + (TAU - span) / 2.0 {
        end
    } else {
        start
    }
}

/// Whether the angle `angle`, on a circle of radius `radius`, lies on the arc
/// drawn from `start` to `end`.
///
/// A tangent point is exact: it is on the drawn arc, or it is not. The one
/// allowance is the fillet solver's own linear tolerance, read as an angle
/// along this arc, so rounding at an arc's end still counts as on it. A
/// tangent point past the end is not on the arc, however close.
fn on_drawn_arc(angle: f64, start: f64, end: f64, radius: f64) -> bool {
    if !(angle.is_finite() && start.is_finite() && end.is_finite() && radius.is_finite()) {
        return false;
    }
    let slack = FILLET_TOLERANCE / radius.max(FILLET_TOLERANCE);
    // The drawn arc, and the solver's slack past either end of it.
    angle_within_arc(angle, start, end)
        || angle_within_arc(angle, start - slack, start + slack)
        || angle_within_arc(angle, end - slack, end + slack)
}

/// Whether a picked object is one arc segment of a polyline. Those are not
/// filleted or chamfered: the straight chord that stands in for the arc in the
/// corner geometry would replace the arc.
fn is_polyline_arc_pick(entity: &FilletEntity) -> bool {
    matches!(entity, FilletEntity::LwPoly { poly, seg_idx, .. }
        if lwpoly_segment_is_arc(poly, *seg_idx))
}

/// Whether segment `seg` of `poly` is a bulged arc rather than a straight line.
/// A bulge belongs to the segment that starts at its vertex.
fn lwpoly_segment_is_arc(poly: &LwPolyline, seg: usize) -> bool {
    poly.vertices
        .get(seg)
        .is_some_and(|vertex| vertex.bulge.abs() > 1e-12)
}

/// An arc extended along its own circle to the angle `angle`, which lies off the
/// drawn part. The nearer end moves: the end going on counter-clockwise, or the
/// start going back clockwise.
fn arc_extended_to_angle(arc: &ArcEnt, angle: f64) -> ArcEnt {
    let (start, end) = (arc.start_angle, arc.end_angle);
    let past_end = (angle - end).rem_euclid(TAU);
    let before_start = (start - angle).rem_euclid(TAU);
    if past_end <= before_start {
        trim_arc(arc, start, angle)
    } else {
        trim_arc(arc, angle, end)
    }
}

/// Trim an arc so it goes from `new_start` to `new_end` (both in radians).
fn trim_arc(orig: &ArcEnt, new_start: f64, new_end: f64) -> ArcEnt {
    let mut a = orig.clone();
    a.common.handle = Handle::NULL;
    a.start_angle = norm_angle(new_start);
    a.end_angle = norm_angle(new_end);
    a
}

// ── LwPolyline helpers ────────────────────────────────────────────────────

/// Find the index of the LwPolyline segment nearest to `click` (DXF XY). A
/// bulged segment is measured on its arc, the curve it is drawn along.
fn lwpoly_nearest_seg(poly: &LwPolyline, click: [f64; 2]) -> usize {
    let points: Vec<[f64; 2]> = poly
        .vertices
        .iter()
        .map(|vertex| [vertex.location.x, vertex.location.y])
        .collect();
    let bulges: Vec<f64> = poly.vertices.iter().map(|vertex| vertex.bulge).collect();
    geom::nearest_polyline_segment(&points, &bulges, poly.is_closed, click).unwrap_or(0)
}

/// Extract a LwPolyline segment as a virtual `LineEnt` (ignores bulge).
fn lwpoly_seg_as_line(poly: &LwPolyline, seg_idx: usize) -> LineEnt {
    let n = poly.vertices.len();
    let v0 = &poly.vertices[seg_idx];
    let v1 = &poly.vertices[(seg_idx + 1) % n];
    let mut l = LineEnt::new();
    l.common = poly.common.clone();
    l.common.handle = Handle::NULL;
    l.start = Vector3::new(v0.location.x, v0.location.y, poly.elevation);
    l.end = Vector3::new(v1.location.x, v1.location.y, poly.elevation);
    l
}

/// Compute the LwPolyline bulge for the arc from T1 to T2 whose center is `arc_center`.
/// Positive = CCW, negative = CW.
fn compute_bulge(t1: [f64; 2], t2: [f64; 2], arc_center: [f64; 2]) -> f64 {
    let radius = (t1[0] - arc_center[0]).hypot(t1[1] - arc_center[1]);
    let a1 = (t1[1] - arc_center[1]).atan2(t1[0] - arc_center[0]);
    let a2 = (t2[1] - arc_center[1]).atan2(t2[0] - arc_center[0]);
    // CCW angular span from T1 to T2
    let span_ccw = arc_span(a1, a2);
    // The fillet arc runs CCW when the centre lies left of T1→T2, else CW.
    let chord = [t2[0] - t1[0], t2[1] - t1[1]];
    let mid = [(t1[0] + t2[0]) * 0.5, (t1[1] + t2[1]) * 0.5];
    let to_c = [arc_center[0] - mid[0], arc_center[1] - mid[1]];
    let cross = chord[0] * to_c[1] - chord[1] * to_c[0];
    let middle = if cross >= 0.0 {
        a1 + span_ccw / 2.0
    } else {
        a1 - (TAU - span_ccw) / 2.0
    };
    // The kernel reads the bulge from a point on that arc, so the sign and the
    // sweep come from the same answer as the arc the polyline will draw. A
    // degenerate chord has no arc and is straight.
    let through = [
        arc_center[0] + radius * middle.cos(),
        arc_center[1] + radius * middle.sin(),
    ];
    kernel::geom2d::polyline_edit::bulge_through_point(t1, through, t2).unwrap_or(0.0)
}
#[derive(Clone)]
struct PolylineCornerFillet {
    incoming: [f64; 2],
    outgoing: [f64; 2],
    bulge: f64,
    /// The fillet arc itself, kept for No trim, where it is added as an arc.
    arc: ArcEnt,
}

fn segment_parameter(point: [f64; 2], start: [f64; 2], end: [f64; 2]) -> Option<f64> {
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    let len2 = dx * dx + dy * dy;

    if len2 <= 1.0e-20 {
        return None;
    }

    Some(
        ((point[0] - start[0]) * dx + (point[1] - start[1]) * dy) / len2,
    )
}

/// One segment of a 2D polyline, as the geometry a corner fillet works on: a
/// straight line, or the arc a bulge encodes.
#[derive(Clone, Copy)]
enum PolySeg {
    Line {
        start: [f64; 2],
        end: [f64; 2],
    },
    Arc {
        bulge: f64,
        arc: crate::entities::common::BulgeArc,
    },
}

impl PolySeg {
    /// Segment `k` of `poly`: from vertex `k` to vertex `k + 1`, wrapping on a
    /// closed polyline. None when it has no length.
    fn new(poly: &LwPolyline, k: usize) -> Option<Self> {
        let n = poly.vertices.len();
        let start = [poly.vertices[k].location.x, poly.vertices[k].location.y];
        let next = (k + 1) % n;
        let end = [
            poly.vertices[next].location.x,
            poly.vertices[next].location.y,
        ];
        let bulge = poly.vertices[k].bulge;
        if bulge.abs() < 1.0e-9 {
            ((end[0] - start[0]).hypot(end[1] - start[1]) > 1.0e-12)
                .then_some(Self::Line { start, end })
        } else {
            let arc = crate::entities::common::BulgeArc::from_bulge(start, end, bulge)?;
            Some(Self::Arc { bulge, arc })
        }
    }

    fn is_line(&self) -> bool {
        matches!(self, Self::Line { .. })
    }

    /// Position of `point` along the segment: 0 at its start, 1 at its end.
    fn fraction(&self, point: [f64; 2]) -> Option<f64> {
        match self {
            Self::Line { start, end } => segment_parameter(point, *start, *end),
            Self::Arc { bulge, arc, .. } => {
                let turn = std::f64::consts::TAU;
                let angle = (point[1] - arc.center[1]).atan2(point[0] - arc.center[0]);
                let travelled = if *bulge > 0.0 {
                    angle - arc.start_angle
                } else {
                    arc.start_angle - angle
                };
                let mut travelled = travelled.rem_euclid(turn);
                // The start itself comes back as a whole turn less a rounding error.
                if travelled > turn - 1.0e-9 {
                    travelled = 0.0;
                }
                Some(travelled / arc.sweep.abs())
            }
        }
    }

    /// Whether `point` lies on the segment, ends included.
    fn covers(&self, point: [f64; 2]) -> bool {
        self.fraction(point)
            .is_some_and(|t| (-1.0e-9..=1.0 + 1.0e-9).contains(&t))
    }

    /// The segment as a kernel curve. The kernel's arcs run counter-clockwise,
    /// so a clockwise bulge arc is given from its far end.
    fn kernel_curve(&self) -> KernelCurve {
        match self {
            Self::Line { start, end } => KernelCurve::Line(KernelLine {
                start: *start,
                end: *end,
            }),
            Self::Arc { bulge, arc, .. } => {
                let first = if *bulge > 0.0 {
                    arc.start_angle
                } else {
                    arc.end_angle
                };
                let start_angle = norm_angle(first);
                KernelCurve::Arc(KernelArc {
                    centre: arc.center,
                    radius: arc.radius,
                    start_angle,
                    end_angle: start_angle + arc.sweep.abs(),
                })
            }
        }
    }

    /// The bulge of the part of this segment that runs from `from` to `to`,
    /// both on the segment, in the segment's own direction.
    fn partial_bulge(&self, from: [f64; 2], to: [f64; 2]) -> f64 {
        match self {
            Self::Line { .. } => 0.0,
            Self::Arc { bulge, arc, .. } => {
                let from_t = self.fraction(from).unwrap_or(0.0);
                let to_t = self.fraction(to).unwrap_or(1.0);
                let sweep = (to_t - from_t).max(0.0) * arc.sweep.abs();
                bulge.signum() * (sweep / 4.0).tan()
            }
        }
    }
}

/// What a FILLET Polyline computed: the rebuilt polyline (Trim; None when no
/// corner took the radius), the fillet arcs (No trim), how many corners took
/// the radius, and how many the radius did not fit.
struct PolylineFillet {
    poly: Option<LwPolyline>,
    arcs: Vec<ArcEnt>,
    filleted: usize,
    skipped: usize,
}

/// The note for corners a FILLET Polyline skipped because the radius did not
/// fit them. None when every corner that could take the radius did.
fn fillet_skipped_note(skipped: usize) -> Option<String> {
    (skipped > 0).then(|| {
        if skipped == 1 {
            t!("1 line was too short to fillet.").into_owned()
        } else {
            crate::tf!(
                "{skipped} lines were too short to fillet.",
                skipped = skipped
            )
            .into_owned()
        }
    })
}

/// Apply the current FILLET radius to every eligible corner of a 2D polyline.
///
/// A corner takes the radius when its fillet fits both of its segments, whether
/// a segment is straight or a bulge arc. Corners that do not fit, and corners
/// whose shared segment is too short for both of their fillets, are skipped and
/// counted.
fn fillet_entire_lwpolyline(poly: &LwPolyline, radius: f64) -> PolylineFillet {
    let n = poly.vertices.len();
    let mut result = PolylineFillet {
        poly: None,
        arcs: Vec::new(),
        filleted: 0,
        skipped: 0,
    };
    if n < 3 || radius <= 1.0e-9 {
        return result;
    }

    let (corners, skipped) = fillet_polyline_corners(poly, radius);
    result.skipped = skipped;
    result.filleted = corners.iter().flatten().count();
    if result.filleted == 0 {
        return result;
    }
    result.arcs = corners
        .iter()
        .flatten()
        .map(|corner| corner.arc.clone())
        .collect();

    let point = |k: usize| [poly.vertices[k].location.x, poly.vertices[k].location.y];
    let mut rebuilt = poly.clone();
    rebuilt.common.handle = Handle::NULL;
    rebuilt.vertices.clear();
    for i in 0..n {
        let next = (i + 1) % n;
        let has_segment = poly.is_closed || i + 1 < n;
        // The bulge of the segment that leaves vertex `i`, trimmed to the
        // corners at its two ends.
        let outgoing_bulge = if !has_segment || (corners[i].is_none() && corners[next].is_none()) {
            poly.vertices[i].bulge
        } else {
            let from = corners[i]
                .as_ref()
                .map_or(point(i), |corner| corner.outgoing);
            let to = corners[next]
                .as_ref()
                .map_or(point(next), |corner| corner.incoming);
            PolySeg::new(poly, i).map_or(0.0, |seg| seg.partial_bulge(from, to))
        };
        match &corners[i] {
            Some(corner) => {
                let mut tangent_in = poly.vertices[i].clone();
                tangent_in.location.x = corner.incoming[0];
                tangent_in.location.y = corner.incoming[1];
                tangent_in.bulge = corner.bulge;
                rebuilt.vertices.push(tangent_in);

                let mut tangent_out = poly.vertices[i].clone();
                tangent_out.location.x = corner.outgoing[0];
                tangent_out.location.y = corner.outgoing[1];
                tangent_out.bulge = outgoing_bulge;
                rebuilt.vertices.push(tangent_out);
            }
            None => {
                let mut vertex = poly.vertices[i].clone();
                vertex.bulge = outgoing_bulge;
                rebuilt.vertices.push(vertex);
            }
        }
    }
    result.poly = Some(rebuilt);
    result
}

/// The fillet arcs of a polyline's corners, for No trim: the polyline itself
/// is left as it is and each corner that takes the radius adds its arc.
fn fillet_polyline_arcs(poly: &LwPolyline, radius: f64) -> Vec<EntityType> {
    fillet_entire_lwpolyline(poly, radius)
        .arcs
        .into_iter()
        .map(EntityType::Arc)
        .collect()
}

/// The fillet of a corner between two straight segments, by the line-line
/// FILLET geometry. None when the fillet does not lie on both segments.
fn straight_corner_fillet(
    poly: &LwPolyline,
    prev: usize,
    i: usize,
    radius: f64,
) -> Option<PolylineCornerFillet> {
    let incoming = lwpoly_seg_as_line(poly, prev);
    let outgoing = lwpoly_seg_as_line(poly, i);

    // Pick points halfway along each segment, away from the corner.
    // This tells the existing line-line FILLET code which side to keep.
    let click_in = [
        (incoming.start.x + incoming.end.x) * 0.5,
        (incoming.start.y + incoming.end.y) * 0.5,
    ];
    let click_out = [
        (outgoing.start.x + outgoing.end.x) * 0.5,
        (outgoing.start.y + outgoing.end.y) * 0.5,
    ];

    let (trimmed_in, trimmed_out, maybe_arc) =
        compute_fillet(&incoming, click_in, &outgoing, click_out, radius)?;
    let (EntityType::Line(trimmed_in), EntityType::Line(trimmed_out), Some(EntityType::Arc(arc))) =
        (trimmed_in, trimmed_out, maybe_arc)
    else {
        return None;
    };

    let tangent_in = [trimmed_in.end.x, trimmed_in.end.y];
    let tangent_out = [trimmed_out.start.x, trimmed_out.start.y];
    let t_in = segment_parameter(
        tangent_in,
        [incoming.start.x, incoming.start.y],
        [incoming.end.x, incoming.end.y],
    )?;
    let t_out = segment_parameter(
        tangent_out,
        [outgoing.start.x, outgoing.start.y],
        [outgoing.end.x, outgoing.end.y],
    )?;
    // The fillet may not extend past the neighbouring vertices.
    if !(-1.0e-9..=1.0 + 1.0e-9).contains(&t_in) || !(-1.0e-9..=1.0 + 1.0e-9).contains(&t_out) {
        return None;
    }

    Some(PolylineCornerFillet {
        incoming: tangent_in,
        outgoing: tangent_out,
        bulge: compute_bulge(tangent_in, tangent_out, [arc.center.x, arc.center.y]),
        arc,
    })
}

/// The fillet of a corner where at least one segment is a bulge arc. The kernel
/// finds every fillet tangent to both segments' curves; the one kept lies on both
/// segments and sits nearest the corner. None when no such fillet exists.
fn arc_corner_fillet(
    incoming: &PolySeg,
    outgoing: &PolySeg,
    vertex: [f64; 2],
    radius: f64,
    z: f64,
    common: &EntityCommon,
) -> Option<PolylineCornerFillet> {
    let reach = |p: [f64; 2]| (p[0] - vertex[0]).hypot(p[1] - vertex[1]);
    fillets_between(
        &incoming.kernel_curve(),
        &outgoing.kernel_curve(),
        radius,
        Tolerance::new(FILLET_TOLERANCE),
    )
    .into_iter()
    .filter(|fillet| incoming.covers(fillet.tangent1) && outgoing.covers(fillet.tangent2))
    .min_by(|a, b| {
        (reach(a.tangent1) + reach(a.tangent2)).total_cmp(&(reach(b.tangent1) + reach(b.tangent2)))
    })
    .map(|fillet| PolylineCornerFillet {
        incoming: fillet.tangent1,
        outgoing: fillet.tangent2,
        bulge: compute_bulge(fillet.tangent1, fillet.tangent2, fillet.centre),
        arc: fillet_entity(&fillet, radius, z, common),
    })
}

/// The fillet of each corner of a 2D polyline that takes `radius`, with how many
/// corners the radius did not fit. A corner is skipped when its fillet does not
/// fit its segments, or when the segment it shares with the corner before it is
/// too short for both fillets: the later corner gives way.
fn fillet_polyline_corners(
    poly: &LwPolyline,
    radius: f64,
) -> (Vec<Option<PolylineCornerFillet>>, usize) {
    let n = poly.vertices.len();
    let mut corners: Vec<Option<PolylineCornerFillet>> = vec![None; n];
    let mut skipped = 0;
    if n < 3 {
        return (corners, skipped);
    }

    // Segment k runs from vertex k to vertex k + 1. An open polyline has none
    // after its last vertex.
    let segments: Vec<Option<PolySeg>> = (0..n)
        .map(|k| {
            if !poly.is_closed && k + 1 == n {
                None
            } else {
                PolySeg::new(poly, k)
            }
        })
        .collect();

    let first_corner = if poly.is_closed { 0 } else { 1 };
    let end_corner = if poly.is_closed { n } else { n - 1 };
    for i in first_corner..end_corner {
        let prev = if i == 0 { n - 1 } else { i - 1 };
        let (Some(incoming), Some(outgoing)) = (segments[prev], segments[i]) else {
            skipped += 1;
            continue;
        };
        let vertex = [poly.vertices[i].location.x, poly.vertices[i].location.y];
        let fillet = if incoming.is_line() && outgoing.is_line() {
            straight_corner_fillet(poly, prev, i, radius)
        } else {
            arc_corner_fillet(
                &incoming,
                &outgoing,
                vertex,
                radius,
                poly.elevation,
                &poly.common,
            )
        };
        match fillet {
            Some(fillet) => corners[i] = Some(fillet),
            None => skipped += 1,
        }
    }

    // A segment shared by two fillets must hold both: the earlier corner's
    // tangent on it may not pass the later corner's.
    loop {
        let mut dropped = false;
        for k in 0..n {
            if !poly.is_closed && k + 1 == n {
                continue;
            }
            let next = (k + 1) % n;
            let overlap = match (&corners[k], &corners[next], segments[k]) {
                (Some(before), Some(after), Some(seg)) => {
                    match (seg.fraction(before.outgoing), seg.fraction(after.incoming)) {
                        (Some(start), Some(end)) => start > end + 1.0e-9,
                        _ => false,
                    }
                }
                _ => false,
            };
            if overlap {
                corners[next] = None;
                skipped += 1;
                dropped = true;
            }
        }
        if !dropped {
            break;
        }
    }
    (corners, skipped)
}

/// Rebuild a LwPolyline, replacing the corner vertex at `corner_idx` with two
/// new vertices T1 (start of fillet arc) and T2 (end of fillet arc).
/// `bulge` encodes the direction and span of the arc (T1 → T2).
fn lwpoly_replace_corner(
    poly: &LwPolyline,
    corner_idx: usize,
    t1: [f64; 2],
    t2: [f64; 2],
    bulge: f64,
) -> LwPolyline {
    let mut new_poly = poly.clone();
    new_poly.common.handle = Handle::NULL;
    let orig = poly.vertices[corner_idx].clone();
    let mut vt1 = orig.clone();
    vt1.location.x = t1[0];
    vt1.location.y = t1[1];
    vt1.bulge = bulge;
    let mut vt2 = orig;
    vt2.location.x = t2[0];
    vt2.location.y = t2[1];
    vt2.bulge = 0.0;
    new_poly.vertices.remove(corner_idx);
    new_poly.vertices.insert(corner_idx, vt2);
    new_poly.vertices.insert(corner_idx, vt1);
    new_poly
}

/// Rebuild a LwPolyline after shortening segment `seg_idx`:
/// `new_start` / `new_end` replace the segment's start/end vertex if `Some`.
fn lwpoly_shorten_seg(
    poly: &LwPolyline,
    seg_idx: usize,
    new_start: Option<[f64; 2]>,
    new_end: Option<[f64; 2]>,
) -> LwPolyline {
    let n = poly.vertices.len();
    let mut new_poly = poly.clone();
    new_poly.common.handle = Handle::NULL;
    if let Some([x, y]) = new_start {
        new_poly.vertices[seg_idx].location.x = x;
        new_poly.vertices[seg_idx].location.y = y;
        new_poly.vertices[seg_idx].bulge = 0.0;
    }
    if let Some([x, y]) = new_end {
        let end_idx = (seg_idx + 1) % n;
        new_poly.vertices[end_idx].location.x = x;
        new_poly.vertices[end_idx].location.y = y;
    }
    new_poly
}

/// Wire points for a LwPolyline (honours bulge → arcs, for preview/highlight).
fn lwpoly_pts(poly: &LwPolyline) -> Vec<[f64; 3]> {
    let elev = poly.elevation;
    let n = poly.vertices.len();
    let seg_count = if poly.is_closed {
        n
    } else {
        n.saturating_sub(1)
    };
    let mut pts = Vec::with_capacity(seg_count * 2);
    for i in 0..seg_count {
        let v0 = &poly.vertices[i];
        let v1 = &poly.vertices[(i + 1) % n];
        lwpoly_seg_pts(
            [v0.location.x, v0.location.y],
            [v1.location.x, v1.location.y],
            v0.bulge,
            elev,
            &mut pts,
        );
    }
    pts
}

/// Wire points highlighting the polyline segment nearest to `click`.
fn lwpoly_seg_hover_pts(poly: &LwPolyline, click: [f64; 2]) -> Vec<[f64; 3]> {
    let n = poly.vertices.len();
    if n < 2 {
        return vec![];
    }
    let seg = lwpoly_nearest_seg(poly, click);
    let v0 = &poly.vertices[seg];
    let v1 = &poly.vertices[(seg + 1) % n];
    let mut pts = Vec::new();
    lwpoly_seg_pts(
        [v0.location.x, v0.location.y],
        [v1.location.x, v1.location.y],
        v0.bulge,
        poly.elevation,
        &mut pts,
    );
    pts
}

/// Append the wire points of one polyline segment (straight, or a bulge arc).
fn lwpoly_seg_pts(p0: [f64; 2], p1: [f64; 2], bulge: f64, elev: f64, out: &mut Vec<[f64; 3]>) {
    if let Some(arc) = (bulge.abs() >= 1e-9)
        .then(|| crate::entities::common::BulgeArc::from_bulge(p0, p1, bulge))
        .flatten()
    {
        const STEPS: usize = 16;
        for j in 0..STEPS {
            let a = arc.sample(j as f64 / STEPS as f64);
            let b = arc.sample((j + 1) as f64 / STEPS as f64);
            out.push([a[0], a[1], elev]);
            out.push([b[0], b[1], elev]);
        }
    } else {
        out.push([p0[0], p0[1], elev]);
        out.push([p1[0], p1[1], elev]);
    }
}

// ── Unified fillet entity type ─────────────────────────────────────────────

/// A pickable entity for FILLET: Line, Arc, or an LwPolyline segment.
#[derive(Clone)]
enum FilletEntity {
    Line(LineEnt),
    Arc(ArcEnt),
    /// A segment of an LwPolyline identified by its entity handle and segment index.
    LwPoly {
        poly: LwPolyline,
        handle: Handle,
        seg_idx: usize,
    },
}

impl FilletEntity {
    fn from_entity(e: &EntityType) -> Option<Self> {
        match e {
            EntityType::Line(l) => Some(Self::Line(l.clone())),
            EntityType::Arc(a) => Some(Self::Arc(a.clone())),
            _ => None,
        }
    }

    fn from_lwpoly(poly: &LwPolyline, handle: Handle, click: [f64; 2]) -> Self {
        let seg_idx = lwpoly_nearest_seg(poly, click);
        Self::LwPoly {
            poly: poly.clone(),
            handle,
            seg_idx,
        }
    }

    fn to_entity_type(&self) -> EntityType {
        match self {
            Self::Line(l) => EntityType::Line(l.clone()),
            Self::Arc(a) => EntityType::Arc(a.clone()),
            Self::LwPoly { poly, .. } => EntityType::LwPolyline(poly.clone()),
        }
    }

    fn elevation(&self) -> f64 {
        match self {
            Self::Line(l) => l.start.z,
            Self::Arc(a) => a.center.z,
            Self::LwPoly { poly, .. } => poly.elevation,
        }
    }
}

/// Compute FILLET between two entities (Line, Arc, or LwPolyline segment).
/// Returns (trimmed_e1, trimmed_e2, optional_fillet_arc).
/// For same-poly corner fillet the two returned entities are identical (the rebuilt poly).
fn compute_fillet_entities(
    e1: &FilletEntity,
    click1: [f64; 2],
    e2: &FilletEntity,
    click2: [f64; 2],
    radius: f64,
) -> Option<(EntityType, EntityType, Option<EntityType>)> {
    let z = e1.elevation();
    // A polyline arc segment would be filleted as its straight chord. The
    // command reports that before it gets here; this keeps the geometry safe.
    if is_polyline_arc_pick(e1) || is_polyline_arc_pick(e2) {
        return None;
    }

    match (e1, e2) {
        // ── Line × Line ───────────────────────────────────────────────────
        (FilletEntity::Line(l1), FilletEntity::Line(l2)) => {
            compute_fillet(l1, click1, l2, click2, radius)
        }
        // ── Line × Arc ────────────────────────────────────────────────────
        (FilletEntity::Line(l), FilletEntity::Arc(a)) => {
            fillet_line_arc(l, click1, a, click2, radius, z)
        }
        (FilletEntity::Arc(a), FilletEntity::Line(l)) => {
            fillet_line_arc(l, click2, a, click1, radius, z)
                .map(|(new_l, new_a, arc)| (new_a, new_l, arc))
        }
        // ── Arc × Arc ─────────────────────────────────────────────────────
        (FilletEntity::Arc(a1), FilletEntity::Arc(a2)) => {
            fillet_arc_arc(a1, click1, a2, click2, radius, z)
        }
        // ── LwPoly × LwPoly (same entity — corner fillet) ─────────────────
        (
            FilletEntity::LwPoly {
                poly: p1,
                handle: h1,
                seg_idx: s1,
            },
            FilletEntity::LwPoly {
                handle: h2,
                seg_idx: s2,
                ..
            },
        ) if h1 == h2 => {
            let n = p1.vertices.len();
            let closed = p1.is_closed;
            let seg_count = if closed { n } else { n.saturating_sub(1) };
            let next = |seg: usize| if closed { (seg + 1) % n } else { seg + 1 };
            let straight = |seg: usize| seg < seg_count && p1.vertices[seg].bulge.abs() < 1e-12;
            // `before` runs into the corner and `after` leaves it. Between them
            // sits nothing (a sharp corner), an old fillet arc being replaced,
            // or — on an open polyline — the gap between its two ends, which
            // the fillet closes. Arc segments themselves are never filleted:
            // treating one as its chord bent the result across the shape.
            enum Between {
                Corner,
                Arc(usize),
                OpenEnds,
            }
            let order = |a: usize, b: usize| {
                if next(a) == b {
                    Some((a, b, Between::Corner))
                } else if next(a) < seg_count
                    && next(next(a)) == b
                    && !straight(next(a))
                {
                    Some((a, b, Between::Arc(next(a))))
                } else if !closed && seg_count >= 2 && a == seg_count - 1 && b == 0 {
                    Some((a, b, Between::OpenEnds))
                } else {
                    None
                }
            };
            let (before_seg, after_seg, between) = order(*s1, *s2).or_else(|| order(*s2, *s1))?;
            if !straight(before_seg) || !straight(after_seg) {
                return None;
            }
            let l1 = lwpoly_seg_as_line(p1, before_seg);
            let l2 = lwpoly_seg_as_line(p1, after_seg);
            // Re-map click to whichever segment each was picked on.
            let (c1, c2) = if *s1 == before_seg {
                (click1, click2)
            } else {
                (click2, click1)
            };
            let (EntityType::Line(tl1), EntityType::Line(tl2), maybe_arc) =
                compute_fillet(&l1, c1, &l2, c2, radius)?
            else {
                return None;
            };
            let t1 = [tl1.end.x, tl1.end.y]; // trimmed end of seg before corner
            let t2 = [tl2.start.x, tl2.start.y]; // trimmed start of seg after corner
            let bulge = match maybe_arc {
                Some(EntityType::Arc(ref fa)) => compute_bulge(t1, t2, [fa.center.x, fa.center.y]),
                _ => 0.0, // r=0, sharp corner
            };
            let new_poly = match between {
                Between::Corner => lwpoly_replace_corner(p1, after_seg, t1, t2, bulge),
                // The old arc runs from its own vertex to the `after` vertex:
                // move both onto the new tangent points.
                Between::Arc(arc_seg) => {
                    let mut poly = p1.clone();
                    poly.common.handle = Handle::NULL;
                    poly.vertices[arc_seg].location.x = t1[0];
                    poly.vertices[arc_seg].location.y = t1[1];
                    poly.vertices[arc_seg].bulge = bulge;
                    poly.vertices[after_seg].location.x = t2[0];
                    poly.vertices[after_seg].location.y = t2[1];
                    poly
                }
                // The last vertex becomes the start of the fillet and the
                // closing segment is the fillet itself.
                Between::OpenEnds => {
                    let mut poly = p1.clone();
                    poly.common.handle = Handle::NULL;
                    let last = n - 1;
                    poly.vertices[last].location.x = t1[0];
                    poly.vertices[last].location.y = t1[1];
                    poly.vertices[last].bulge = bulge;
                    poly.vertices[0].location.x = t2[0];
                    poly.vertices[0].location.y = t2[1];
                    poly.is_closed = true;
                    poly
                }
            };
            let et = EntityType::LwPolyline(new_poly);
            // Return same rebuilt poly for both slots; caller uses only h1.
            Some((et.clone(), et, None))
        }
        // ── LwPoly × LwPoly (different entities) ──────────────────────────
        (
            FilletEntity::LwPoly {
                poly: p1,
                seg_idx: s1,
                ..
            },
            FilletEntity::LwPoly {
                poly: p2,
                seg_idx: s2,
                ..
            },
        ) => {
            let l1 = lwpoly_seg_as_line(p1, *s1);
            let l2 = lwpoly_seg_as_line(p2, *s2);
            let (tl1_e, tl2_e, maybe_arc) = compute_fillet(&l1, click1, &l2, click2, radius)?;
            if let (EntityType::Line(tl1), EntityType::Line(tl2)) = (&tl1_e, &tl2_e) {
                let np1 = rebuild_poly_from_trimmed_line(p1, *s1, &l1, tl1);
                let np2 = rebuild_poly_from_trimmed_line(p2, *s2, &l2, tl2);
                Some((
                    EntityType::LwPolyline(np1),
                    EntityType::LwPolyline(np2),
                    maybe_arc,
                ))
            } else {
                None
            }
        }
        // ── LwPoly × Line ─────────────────────────────────────────────────
        (FilletEntity::LwPoly { poly, seg_idx, .. }, FilletEntity::Line(l2)) => {
            let l1 = lwpoly_seg_as_line(poly, *seg_idx);
            let (tl1_e, new_l2, maybe_arc) = compute_fillet(&l1, click1, l2, click2, radius)?;
            if let EntityType::Line(tl1) = &tl1_e {
                let np = rebuild_poly_from_trimmed_line(poly, *seg_idx, &l1, tl1);
                Some((EntityType::LwPolyline(np), new_l2, maybe_arc))
            } else {
                None
            }
        }
        (FilletEntity::Line(l1), FilletEntity::LwPoly { poly, seg_idx, .. }) => {
            let l2 = lwpoly_seg_as_line(poly, *seg_idx);
            let (new_l1, tl2_e, maybe_arc) = compute_fillet(l1, click1, &l2, click2, radius)?;
            if let EntityType::Line(tl2) = &tl2_e {
                let np = rebuild_poly_from_trimmed_line(poly, *seg_idx, &l2, tl2);
                Some((new_l1, EntityType::LwPolyline(np), maybe_arc))
            } else {
                None
            }
        }
        // ── LwPoly × Arc ──────────────────────────────────────────────────
        (FilletEntity::LwPoly { poly, seg_idx, .. }, FilletEntity::Arc(a)) => {
            let l = lwpoly_seg_as_line(poly, *seg_idx);
            let (tl_e, new_a, maybe_arc) = fillet_line_arc(&l, click1, a, click2, radius, z)?;
            if let EntityType::Line(tl) = &tl_e {
                let np = rebuild_poly_from_trimmed_line(poly, *seg_idx, &l, tl);
                Some((EntityType::LwPolyline(np), new_a, maybe_arc))
            } else {
                None
            }
        }
        (FilletEntity::Arc(a), FilletEntity::LwPoly { poly, seg_idx, .. }) => {
            let l = lwpoly_seg_as_line(poly, *seg_idx);
            let (tl_e, new_a, maybe_arc) = fillet_line_arc(&l, click2, a, click1, radius, z)?;
            if let EntityType::Line(tl) = &tl_e {
                let np = rebuild_poly_from_trimmed_line(poly, *seg_idx, &l, tl);
                Some((new_a, EntityType::LwPolyline(np), maybe_arc))
            } else {
                None
            }
        }
    }
}

/// Rebuild an LwPolyline after a segment was trimmed.
/// Detects which endpoint of the original line moved and updates the vertex accordingly.
fn rebuild_poly_from_trimmed_line(
    poly: &LwPolyline,
    seg_idx: usize,
    orig: &LineEnt,
    trimmed: &LineEnt,
) -> LwPolyline {
    let start_moved = (trimmed.start.x - orig.start.x).hypot(trimmed.start.y - orig.start.y) > 1e-9;
    let end_moved = (trimmed.end.x - orig.end.x).hypot(trimmed.end.y - orig.end.y) > 1e-9;
    let new_start = if start_moved {
        Some([trimmed.start.x, trimmed.start.y])
    } else {
        None
    };
    let new_end = if end_moved {
        Some([trimmed.end.x, trimmed.end.y])
    } else {
        None
    };
    lwpoly_shorten_seg(poly, seg_idx, new_start, new_end)
}

/// Fillet a Line and an Arc.
/// Fillets of `radius` tangent to both curves, nearest pick first.
///
/// The candidates come from the kernel, which finds them by crossing the two
/// curves' offsets — the construction that works whether or not the curves
/// meet. What is left here is the choice between them, which needs the two
/// pick points and so cannot be made anywhere else.
fn ranked_fillets(
    a: &KernelCurve,
    click_a: [f64; 2],
    b: &KernelCurve,
    click_b: [f64; 2],
    radius: f64,
) -> Vec<KernelFillet> {
    let reach = |from: [f64; 2], to: [f64; 2]| (to[0] - from[0]).hypot(to[1] - from[1]);
    let mut found = fillets_between(a, b, radius, Tolerance::new(FILLET_TOLERANCE));
    found.sort_by(|first, second| {
        let one = reach(click_a, first.tangent1) + reach(click_b, first.tangent2);
        let other = reach(click_a, second.tangent1) + reach(click_b, second.tangent2);
        one.total_cmp(&other)
    });
    found
}

/// The entity's shape as a kernel curve.
fn line_curve(l: &LineEnt) -> KernelCurve {
    KernelCurve::Line(KernelLine {
        start: [l.start.x, l.start.y],
        end: [l.end.x, l.end.y],
    })
}

fn arc_curve(a: &ArcEnt) -> KernelCurve {
    KernelCurve::Arc(KernelArc {
        centre: [a.center.x, a.center.y],
        radius: a.radius,
        start_angle: a.start_angle,
        end_angle: a.end_angle,
    })
}

/// An arc entity built from a kernel fillet.
fn fillet_entity(fillet: &KernelFillet, radius: f64, z: f64, common: &EntityCommon) -> ArcEnt {
    let mut arc = ArcEnt::new();
    arc.common = common.clone();
    arc.common.handle = Handle::NULL;
    arc.center = Vector3::new(fillet.centre[0], fillet.centre[1], z);
    arc.radius = radius;
    arc.start_angle = fillet.start_angle;
    arc.end_angle = fillet.end_angle;
    arc
}

fn fillet_line_arc(
    line: &LineEnt,
    click_line: [f64; 2],
    arc: &ArcEnt,
    click_arc: [f64; 2],
    radius: f64,
    z: f64,
) -> Option<(EntityType, EntityType, Option<EntityType>)> {
    let (p1, _, u, _) = line_geom(line);
    let (ac, ar, a_start, a_end, _) = arc_geom(arc);

    // Intersection of infinite line with the arc's circle
    let ts = line_circle(p1, u, ac, ar);

    if radius < 1e-9 {
        // r=0: the corner is the line's crossing with the arc's circle that is
        // nearest the pick. A crossing on the drawn arc is preferred. When every
        // crossing lies beyond the drawn arc, the arc is extended along its circle
        // to the nearer crossing, as FILLET does with a zero radius.
        let on_arc = |t: f64| {
            let point = [p1[0] + t * u[0], p1[1] + t * u[1]];
            on_drawn_arc(arc_angle_at(ac, point), a_start, a_end, ar)
        };
        let drawn: Vec<f64> = ts.iter().copied().filter(|&t| on_arc(t)).collect();
        let candidates = if drawn.is_empty() { ts.clone() } else { drawn };
        let t_best = candidates.into_iter().min_by(|a, b| {
            let da = (p1[0] + a * u[0] - click_line[0]).powi(2)
                + (p1[1] + a * u[1] - click_line[1]).powi(2);
            let db = (p1[0] + b * u[0] - click_line[0]).powi(2)
                + (p1[1] + b * u[1] - click_line[1]).powi(2);
            da.total_cmp(&db)
        })?;
        let ix = p1[0] + t_best * u[0];
        let iy = p1[1] + t_best * u[1];
        if !(ix.is_finite() && iy.is_finite()) {
            return None;
        }

        // Trim line to intersection
        let new_line = trim_line_to_point(line, [ix, iy], click_line)?;
        let i_angle = arc_angle_at(ac, [ix, iy]);
        if !on_arc(t_best) {
            let new_arc = arc_extended_to_angle(arc, i_angle);
            return Some((EntityType::Line(new_line), EntityType::Arc(new_arc), None));
        }
        // Trim arc to intersection angle
        let i_clamped = clamp_angle_to_arc(i_angle, a_start, a_end);
        let arc_click_angle = arc_angle_at(ac, click_arc);
        let arc_click_clamped = clamp_angle_to_arc(arc_click_angle, a_start, a_end);
        // Keep the arc side from i_clamped toward the click
        let new_arc = if {
            let sp_to_click = arc_span(i_clamped, arc_click_clamped);
            let sp_click_to_end = arc_span(arc_click_clamped, a_end);
            sp_to_click <= sp_click_to_end
        } {
            trim_arc(arc, i_clamped, a_end)
        } else {
            trim_arc(arc, a_start, i_clamped)
        };
        return Some((EntityType::Line(new_line), EntityType::Arc(new_arc), None));
    }

    // The candidates come from the kernel: a circle of `radius` tangent to
    // both has its centre where an offset of the line crosses an offset of
    // the arc's circle. What was here enumerated the same four combinations
    // by hand, with its own quadratic and its own sign conventions.
    for fillet in ranked_fillets(
        &line_curve(line),
        click_line,
        &arc_curve(arc),
        click_arc,
        radius,
    ) {
        // The touch on the arc has to be on the drawn part of it, not on the
        // rest of the circle it belongs to.
        let tp_arc_angle = arc_angle_at(ac, fillet.tangent2);
        let tp_arc_clamped = clamp_angle_to_arc(tp_arc_angle, a_start, a_end);
        if !on_drawn_arc(tp_arc_angle, a_start, a_end, ar) {
            continue;
        }
        let Some(new_line) = trim_line_to_point(line, fillet.tangent1, click_line) else {
            continue;
        };
        // Keep the side of the arc the click is on.
        let arc_click_rel = (arc_angle_at(ac, click_arc) - a_start).rem_euclid(TAU);
        let tp_arc_rel = (tp_arc_clamped - a_start).rem_euclid(TAU);
        let new_arc = if tp_arc_rel <= arc_click_rel {
            trim_arc(arc, tp_arc_clamped, a_end)
        } else {
            trim_arc(arc, a_start, tp_arc_clamped)
        };
        return Some((
            EntityType::Line(new_line),
            EntityType::Arc(new_arc),
            Some(EntityType::Arc(fillet_entity(
                &fillet,
                radius,
                z,
                &line.common,
            ))),
        ));
    }
    None
}

/// Fillet two arcs.
fn fillet_arc_arc(
    a1: &ArcEnt,
    click1: [f64; 2],
    a2: &ArcEnt,
    click2: [f64; 2],
    radius: f64,
    z: f64,
) -> Option<(EntityType, EntityType, Option<EntityType>)> {
    let (c1, r1, s1, e1, _) = arc_geom(a1);
    let (c2, r2, s2, e2, _) = arc_geom(a2);

    if radius < 1e-9 {
        // r=0: the corner is where the two circles cross. A corner on both drawn
        // arcs is preferred; otherwise each arc that does not reach the corner is
        // extended along its circle to it, as FILLET does with a zero radius.
        let all_pts = circle_circle_pts(c1, r1, c2, r2);
        let drawn: Vec<[f64; 2]> = all_pts
            .iter()
            .copied()
            .filter(|p| {
                on_drawn_arc(arc_angle_at(c1, *p), s1, e1, r1)
                    && on_drawn_arc(arc_angle_at(c2, *p), s2, e2, r2)
            })
            .collect();
        let pts = if drawn.is_empty() { all_pts } else { drawn };
        if pts.is_empty() {
            return None;
        }
        // Pick the intersection point nearest to the average of the two clicks
        let cx = (click1[0] + click2[0]) / 2.0;
        let cy = (click1[1] + click2[1]) / 2.0;
        let ip = *pts.iter().min_by(|a, b| {
            (a[0] - cx)
                .hypot(a[1] - cy)
                .total_cmp(&(b[0] - cx).hypot(b[1] - cy))
        })?;
        if !(ip[0].is_finite() && ip[1].is_finite()) {
            return None;
        }

        let ia1 = arc_angle_at(c1, ip);
        let ia2 = arc_angle_at(c2, ip);
        let ic1 = clamp_angle_to_arc(ia1, s1, e1);
        let ic2 = clamp_angle_to_arc(ia2, s2, e2);

        let ca1 = clamp_angle_to_arc(arc_angle_at(c1, click1), s1, e1);
        let ca2 = clamp_angle_to_arc(arc_angle_at(c2, click2), s2, e2);

        let new_a1 = if !on_drawn_arc(ia1, s1, e1, r1) {
            arc_extended_to_angle(a1, ia1)
        } else if (ic1 - s1).rem_euclid(TAU) <= (ca1 - s1).rem_euclid(TAU) {
            trim_arc(a1, ic1, e1)
        } else {
            trim_arc(a1, s1, ic1)
        };
        let new_a2 = if !on_drawn_arc(ia2, s2, e2, r2) {
            arc_extended_to_angle(a2, ia2)
        } else if (ic2 - s2).rem_euclid(TAU) <= (ca2 - s2).rem_euclid(TAU) {
            trim_arc(a2, ic2, e2)
        } else {
            trim_arc(a2, s2, ic2)
        };
        return Some((EntityType::Arc(new_a1), EntityType::Arc(new_a2), None));
    }

    // Same construction as the line-and-arc case, from the same place: the
    // centre is where an offset of one circle crosses an offset of the other.
    for fillet in ranked_fillets(&arc_curve(a1), click1, &arc_curve(a2), click2, radius) {
        // Both touches have to be on the drawn parts of their arcs.
        let tp1_angle = arc_angle_at(c1, fillet.tangent1);
        let tp2_angle = arc_angle_at(c2, fillet.tangent2);
        let tc1 = clamp_angle_to_arc(tp1_angle, s1, e1);
        let tc2 = clamp_angle_to_arc(tp2_angle, s2, e2);
        if !on_drawn_arc(tp1_angle, s1, e1, r1) || !on_drawn_arc(tp2_angle, s2, e2, r2) {
            continue;
        }

        let ca1 = clamp_angle_to_arc(arc_angle_at(c1, click1), s1, e1);
        let ca2 = clamp_angle_to_arc(arc_angle_at(c2, click2), s2, e2);
        let new_a1 = if (tc1 - s1).rem_euclid(TAU) <= (ca1 - s1).rem_euclid(TAU) {
            trim_arc(a1, tc1, e1)
        } else {
            trim_arc(a1, s1, tc1)
        };
        let new_a2 = if (tc2 - s2).rem_euclid(TAU) <= (ca2 - s2).rem_euclid(TAU) {
            trim_arc(a2, tc2, e2)
        } else {
            trim_arc(a2, s2, tc2)
        };
        return Some((
            EntityType::Arc(new_a1),
            EntityType::Arc(new_a2),
            Some(EntityType::Arc(fillet_entity(&fillet, radius, z, &a1.common))),
        ));
    }
    None
}

/// Trim a line endpoint nearest to the intersection point, keeping the click side.
fn trim_line_to_point(line: &LineEnt, isect: [f64; 2], click: [f64; 2]) -> Option<LineEnt> {
    let mut l = line.clone();
    l.common.handle = Handle::NULL;
    let (p1, _, u, len) = line_geom(line);
    if len < 1e-12 {
        return None;
    }
    // Parameter of intersection
    let t_i = (isect[0] - p1[0]) * u[0] + (isect[1] - p1[1]) * u[1];
    // Parameter of click
    let t_c = (click[0] - p1[0]) * u[0] + (click[1] - p1[1]) * u[1];
    // If click is past intersection on the + side, keep intersection..end
    if t_c >= t_i {
        l.start = Vector3::new(isect[0], isect[1], line.start.z);
    } else {
        l.end = Vector3::new(isect[0], isect[1], line.end.z);
    }
    Some(l)
}

// ── Chamfer ────────────────────────────────────────────────────────────────

/// Compute chamfer: trim l1 by dist1 from intersection, l2 by dist2, add chamfer line.
/// How a CHAMFER is sized: two distances, or a length on the first line with
/// an angle measured from it.
#[derive(Clone, Copy, Debug, PartialEq)]
enum ChamferSize {
    Distances { first: f64, second: f64 },
    LengthAngle { first: f64, angle_rad: f64 },
}

/// The two chamfer distances at a corner whose kept rays are `dir1` and `dir2`.
/// For an angle, the chamfer line leaves the first line at the angle `a` at the
/// first chamfer point, so by the sine rule the second distance is
/// `d1 * sin(a) / sin(corner + a)`.
fn chamfer_distances(
    size: ChamferSize,
    dir1: [f64; 2],
    dir2: [f64; 2],
) -> Result<(f64, f64), String> {
    match size {
        ChamferSize::Distances { first, second } => Ok((first, second)),
        ChamferSize::LengthAngle { first, angle_rad } => {
            let corner = (dir1[0] * dir2[0] + dir1[1] * dir2[1]).clamp(-1.0, 1.0).acos();
            let second = first * angle_rad.sin() / (corner + angle_rad).sin();
            if second.is_finite() && second > 0.0 {
                Ok((first, second))
            } else {
                Err(chamfer_angle_does_not_fit(angle_rad))
            }
        }
    }
}

/// A chamfer line with no length: both distances were zero, so the lines only
/// meet at the corner and nothing is added.
fn zero_length_line(entity: &EntityType) -> bool {
    match entity {
        EntityType::Line(l) => (l.end.x - l.start.x).hypot(l.end.y - l.start.y) < FILLET_TOLERANCE,
        _ => false,
    }
}

/// Chamfers a polyline segment against a line. The segment is chamfered as a
/// straight line and the polyline is rebuilt with its shortened segment. Returns
/// the polyline, the trimmed line and the chamfer line.
fn chamfer_segment_with_line(
    poly: &LwPolyline,
    seg_idx: usize,
    click_seg: [f64; 2],
    line: &LineEnt,
    click_line: [f64; 2],
    size: ChamferSize,
) -> Result<(LwPolyline, EntityType, EntityType), String> {
    let seg = lwpoly_seg_as_line(poly, seg_idx);
    let (new_seg, new_line, chamfer) = compute_chamfer(&seg, click_seg, size, line, click_line)?;
    let EntityType::Line(new_seg) = new_seg else {
        return Err(no_chamfer_corner());
    };
    let new_poly = rebuild_poly_from_trimmed_line(poly, seg_idx, &seg, &new_seg);
    Ok((new_poly, new_line, chamfer))
}

fn compute_chamfer(
    l1: &LineEnt,
    click1: [f64; 2],
    size: ChamferSize,
    l2: &LineEnt,
    click2: [f64; 2],
) -> Result<(EntityType, EntityType, EntityType), String> {
    let (p1, _, u1, _) = line_geom(l1);
    let (p3, _, u2, _) = line_geom(l2);

    let (t_p, _u_p) = ll(p1[0], p1[1], u1[0], u1[1], p3[0], p3[1], u2[0], u2[1])
        .ok_or_else(no_chamfer_corner)?;

    let px = p1[0] + t_p * u1[0];
    let py = p1[1] + t_p * u1[1];
    let z = l1.start.z;

    let s1 = project_click(click1, [px, py], u1);
    let s2 = project_click(click2, [px, py], u2);
    let dir1 = if s1 >= 0.0 {
        [u1[0], u1[1]]
    } else {
        [-u1[0], -u1[1]]
    };
    let dir2 = if s2 >= 0.0 {
        [u2[0], u2[1]]
    } else {
        [-u2[0], -u2[1]]
    };
    let (dist1, dist2) = chamfer_distances(size, dir1, dir2)?;

    // A chamfer point must land on the drawn part of its line, with some of
    // that part left; a longer distance is refused rather than reversing it.
    if !leaves_drawn_part(l1, [px, py], dir1, dist1) {
        return Err(chamfer_does_not_fit(dist1));
    }
    if !leaves_drawn_part(l2, [px, py], dir2, dist2) {
        return Err(chamfer_does_not_fit(dist2));
    }

    // Chamfer points: back off dist from P along keep-direction
    let c1 = [px + dist1 * dir1[0], py + dist1 * dir1[1]];
    let c2 = [px + dist2 * dir2[0], py + dist2 * dir2[1]];

    // Trim l1 to c1 and l2 to c2
    let new_l1 = trim_to_xy(l1, c1, dir1, u1).ok_or_else(no_chamfer_corner)?;
    let new_l2 = trim_to_xy(l2, c2, dir2, u2).ok_or_else(no_chamfer_corner)?;

    // Chamfer line
    let mut cline = l1.clone();
    cline.common.handle = Handle::NULL;
    cline.start = Vector3::new(c1[0], c1[1], z);
    cline.end = Vector3::new(c2[0], c2[1], z);

    Ok((
        EntityType::Line(new_l1),
        EntityType::Line(new_l2),
        EntityType::Line(cline),
    ))
}

/// Refusal for a chamfer distance longer than the line it cuts.
fn chamfer_does_not_fit(dist: f64) -> String {
    let distance = format!("{dist:.4}");
    crate::tf!(
        "Cannot chamfer: distance {distance} is longer than a line or polyline segment it cuts; nothing changed.", distance = distance
    )
    .into_owned()
}

/// Refusal for a chamfer angle that gives no chamfer at this corner.
fn chamfer_angle_does_not_fit(angle_rad: f64) -> String {
    let angle = crate::entities::common::format_angle(angle_rad);
    crate::tf!(
        "Cannot chamfer: angle {angle} gives no chamfer on this corner; nothing changed.",
        angle = angle
    )
    .into_owned()
}

/// A typed chamfer angle, in radians: strictly between 0 and 180 degrees. The
/// text is read in the drawing's AUNITS, as every typed angle is.
fn parse_chamfer_angle(text: &str) -> Result<f64, String> {
    let typed = text.trim();
    match crate::entities::common::parse_typed_angle(typed) {
        Some(radians) if radians.is_finite() && radians > 0.0 && radians < std::f64::consts::PI => {
            Ok(radians)
        }
        _ => Err(crate::tf!(
            "\"{typed}\" is not a chamfer angle between 0 and 180 degrees.",
            typed = typed
        )
        .into_owned()),
    }
}

// ══════════════════════════════════════════════════════════════════════════
// FilletCommand
// ══════════════════════════════════════════════════════════════════════════

enum FilletStep {
    First,
    Polyline,

    // Radius may be typed directly or measured by picking two points.
    WaitingForRadius,

    /// Trim / No trim: whether the picked objects are cut back to the arc.
    TrimMode,

    RadiusSecondPoint {
        first: DVec3,
    },

    Second {
        h1: Handle,
        e1: FilletEntity,
        click1: [f64; 2],
    },
}

pub struct FilletCommand {
    radius: f64,
    shift: bool,
    step: FilletStep,
    all_entities: Vec<EntityType>,
    entity_index: ModifyEntityIndex,
    /// First-object pick to restore after a radius entry made mid-selection
    /// (i.e. "R" pressed after the first object was already picked), so the
    /// command resumes at the second pick instead of restarting selection.
    resume_second: Option<(Handle, FilletEntity, [f64; 2])>,
    /// Fillets applied by this command that Undo can still take back.
    made: usize,
    /// Multiple option: keep asking for pairs until Enter / Esc. Without it the
    /// command ends after one fillet, as AutoCAD does.
    multiple: bool,
}

impl FilletCommand {
    pub fn new(radius: f64, all_entities: Vec<EntityType>) -> Self {
        let all_entities: Vec<EntityType> = all_entities
            .iter()
            .map(crate::entities::curve::entity_with_lwpolyline_world_xy)
            .collect();
        let entity_index = ModifyEntityIndex::build(&all_entities);
        Self {
            radius: radius as f64,
            shift: false,
            step: FilletStep::First,
            all_entities,
            entity_index,
            resume_second: None,
            made: 0,
            multiple: false,
        }
    }

    fn pick_radius(&self) -> f64 {
        if self.shift { 0.0 } else { self.radius }
    }

    /// Switch to the radius sub-step, remembering the first pick (if any) so
    /// it can be restored afterwards.
    fn enter_radius_substep(&mut self) {
        self.enter_substep(FilletStep::WaitingForRadius);
    }

    fn enter_substep(&mut self, step: FilletStep) {
        self.resume_second = if let FilletStep::Second { h1, e1, click1 } = &self.step {
            Some((*h1, e1.clone(), *click1))
        } else {
            None
        };
        self.step = step;
    }

    /// Leave the radius sub-step, resuming the second pick when a first object
    /// was already chosen, otherwise restarting at the first pick.
    fn resume_after_radius(&mut self) {
        self.step = match self.resume_second.take() {
            Some((h1, e1, click1)) => FilletStep::Second { h1, e1, click1 },
            None => FilletStep::First,
        };
    }

    fn continue_after_fillet(&mut self, mut replacements: Vec<(Handle, Vec<EntityType>)>) -> CmdResult {
        for entity in replacements.iter_mut().flat_map(|(_, entities)| entities.iter_mut()) {
            if let EntityType::LwPolyline(poly) = entity {
                drop_zero_length_segments(poly);
            }
        }
        self.all_entities.retain(|entity| {
            !replacements
                .iter()
                .any(|(handle, _)| entity.common().handle == *handle)
        });
        self.all_entities.extend(
            replacements
                .iter()
                .flat_map(|(_, entities)| entities.iter().cloned()),
        );
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.step = FilletStep::First;
        self.resume_second = None;
        self.made += 1;
        if self.multiple {
            CmdResult::ReplaceManyContinue(replacements)
        } else {
            CmdResult::ReplaceMany(replacements, Vec::new())
        }
    }

    /// Add entities without trimming anything (No trim): one undo step. The
    /// command ends unless Multiple keeps it going.
    fn commit_added(&mut self, entities: Vec<EntityType>) -> CmdResult {
        self.step = FilletStep::First;
        self.resume_second = None;
        self.made += 1;
        if self.multiple {
            CmdResult::CommitEntities(entities)
        } else {
            CmdResult::CommitEntitiesAndExit(entities)
        }
    }

    /// Refusal for a fillet of the current radius that the two picked objects
    /// do not take on their drawn parts.
    fn no_fillet_message(&self) -> String {
        t!(
            "No fillet of radius %{r} is tangent to both objects on their drawn parts.",
            r = format!("{:.4}", self.pick_radius())
        )
        .into_owned()
    }

    /// Refusal for the Polyline option when no corner takes the radius, with the
    /// count of corners the radius did not fit.
    fn no_corner_message(&self, skipped: usize) -> String {
        let refusal = t!(
            "No corner of this polyline takes a fillet of radius %{r}.",
            r = format!("{:.4}", self.radius)
        )
        .into_owned();
        match fillet_skipped_note(skipped) {
            Some(note) => format!("{refusal} {note}"),
            None => refusal,
        }
    }

    /// Undo option: take back the last fillet of this command. The host
    /// undoes the document step and then hands the restored entities back
    /// through `on_document_undone`.
    fn undo_last(&mut self) -> Option<CmdResult> {
        if self.made == 0 {
            return None;
        }
        self.made -= 1;
        Some(CmdResult::UndoDocument)
    }
}

impl CadCommand for FilletCommand {
    fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    fn fillet_radius_setting(&self) -> Option<f64> {
        Some(self.radius)
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let FilletStep::RadiusSecondPoint { first } = self.step else {
            return None;
        };

        Some(WireModel::solid_f64(
            "fillet_radius_preview".into(),
            vec![
                [first.x, first.y, first.z],
                [pt.x, pt.y, pt.z],
            ],
            WireModel::PREVIEW,
            false,
        ))
    }
    fn name(&self) -> &'static str {
        "FILLET"
    }

    fn prompt(&self) -> String {
        match &self.step {
            FilletStep::First => crate::tf!(
                "FILLET  Select first object or [Polyline/Radius/Trim/Multiple]  [R={:.4}]:",
                self.radius
            )
            .into_owned(),
            FilletStep::Polyline => crate::tf!(
                "FILLET  Select 2D polyline  [R={:.4}]:",
                self.radius
            )
            .into_owned(),
            FilletStep::WaitingForRadius => {
                crate::tf!(
                    "FILLET  Specify fillet radius or first point <{:.4}>:",
                    self.radius
                )
                .into_owned()
            }

            FilletStep::RadiusSecondPoint { .. } => {
                crate::t!("FILLET  Specify second point for radius:").into_owned()
            }
            FilletStep::TrimMode => if defaults::get_fillet_trim() {
                crate::t!("FILLET  Enter Trim mode option [Trim/No trim] <Trim>:")
            } else {
                crate::t!("FILLET  Enter Trim mode option [Trim/No trim] <No trim>:")
            }
            .into_owned(),
            FilletStep::Second { .. } => {
                crate::tf!(
                    "FILLET  Select second object (Line/Arc/LwPolyline)  [R={:.4}]:",
                    self.radius
                )
                .into_owned()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;

        match self.step {
            FilletStep::First => {
                let mut opts = Vec::new();
                if self.made > 0 {
                    opts.push(CmdOption::new("Undo", "U"));
                }
                opts.push(CmdOption::new("Polyline", "P"));
                opts.push(CmdOption::new("Radius", "R"));
                opts.push(CmdOption::new("Trim", "T"));
                if !self.multiple {
                    opts.push(CmdOption::new("Multiple", "M"));
                }
                opts
            }
            FilletStep::Second { .. } => {
                vec![CmdOption::new("Radius", "R"), CmdOption::new("Trim", "T")]
            }
            FilletStep::TrimMode => {
                vec![CmdOption::new("Trim", "T"), CmdOption::new("No trim", "N")]
            }
            FilletStep::Polyline
            | FilletStep::WaitingForRadius
            | FilletStep::RadiusSecondPoint { .. } => vec![],
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, FilletStep::WaitingForRadius | FilletStep::TrimMode)
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if matches!(self.step, FilletStep::WaitingForRadius) {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            FilletStep::WaitingForRadius => {
                let t = text.trim();
                if t.is_empty() {
                    // Keep current radius, resume where the radius was requested.
                    self.resume_after_radius();
                    return Some(CmdResult::NeedPoint);
                }
                match parse_distance(t) {
                    Ok(v) => {
                        self.radius = v;
                        self.resume_after_radius();
                        Some(CmdResult::NeedPoint)
                    }
                    // Refused by name; the radius prompt stays up.
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            FilletStep::TrimMode => {
                match text.trim().to_uppercase().as_str() {
                    "" => {}
                    "T" | "TRIM" => defaults::set_fillet_trim(true),
                    "N" | "NO TRIM" | "NOTRIM" => defaults::set_fillet_trim(false),
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("FILLET: enter T (Trim) or N (No trim).").into_owned(),
                        ))
                    }
                }
                self.resume_after_radius();
                Some(CmdResult::NeedPoint)
            }
            FilletStep::First | FilletStep::Second { .. } => {
                let t = text.trim();
                let upper = t.to_uppercase();
                if matches!(self.step, FilletStep::First) && upper == "P" {
                    self.step = FilletStep::Polyline;
                    return Some(CmdResult::NeedPoint);
                }
                if matches!(self.step, FilletStep::First) && (upper == "M" || upper == "MULTIPLE") {
                    self.multiple = true;
                    return Some(CmdResult::NeedPoint);
                }
                if upper == "U" || upper == "UNDO" {
                    return self.undo_last();
                }
                if upper == "T" || upper == "TRIM" {
                    self.enter_substep(FilletStep::TrimMode);
                    return Some(CmdResult::NeedPoint);
                }
                // "R" or "RADIUS" alone → enter sub-step to collect radius
                if upper == "R" || upper == "RADIUS" {
                    self.enter_radius_substep();
                    return Some(CmdResult::NeedPoint);
                }
                // "R 5.0" inline shorthand; a body that is not a length is refused
                if t.starts_with(['r', 'R']) {
                    return Some(match parse_distance(&t[1..]) {
                        Ok(v) => {
                            self.radius = v;
                            // Stay in the current step (keeps any first pick).
                            CmdResult::NeedPoint
                        }
                        Err(message) => CmdResult::ReportError(message),
                    });
                }
                None
            }
            FilletStep::Polyline
            | FilletStep::RadiusSecondPoint { .. } => None,
        }
    }

    fn needs_entity_pick(&self) -> bool {
        !matches!(
            self.step,
            FilletStep::WaitingForRadius
                | FilletStep::RadiusSecondPoint { .. }
                | FilletStep::TrimMode
        )
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        self.undo_last()
    }

    fn on_document_undone(&mut self, document: &codec::CadDocument) {
        self.all_entities = document
            .entities()
            .map(crate::entities::curve::entity_with_lwpolyline_world_xy)
            .collect();
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.step = FilletStep::First;
        self.resume_second = None;
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let click = [pt.x as f64, pt.y as f64]; // drawing plane is world XY

        match &self.step {
            FilletStep::WaitingForRadius
            | FilletStep::RadiusSecondPoint { .. }
            | FilletStep::TrimMode => {
                return CmdResult::NeedPoint;
            }

            FilletStep::Polyline => {
                let poly = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(poly) => Some(poly.clone()),
                        _ => None,
                    });

                let Some(poly) = poly else {
                    return CmdResult::ReportError(
                        t!("FILLET Polyline needs a 2D polyline.").into_owned(),
                    );
                };

                let outcome = fillet_entire_lwpolyline(&poly, self.radius);
                if outcome.filleted == 0 {
                    return CmdResult::ReportError(self.no_corner_message(outcome.skipped));
                }
                let skipped = outcome.skipped;
                let command = if defaults::get_fillet_trim() {
                    let Some(rebuilt) = outcome.poly else {
                        return CmdResult::ReportError(self.no_corner_message(skipped));
                    };
                    self.continue_after_fillet(vec![(
                        handle,
                        vec![EntityType::LwPolyline(rebuilt)],
                    )])
                } else {
                    // No trim: the polyline stays; each corner that takes the
                    // radius adds its fillet arc.
                    let arcs = outcome.arcs.into_iter().map(EntityType::Arc).collect();
                    self.commit_added(arcs)
                };
                match fillet_skipped_note(skipped) {
                    Some(note) => CmdResult::Noted {
                        result: Box::new(command),
                        note,
                    },
                    None => command,
                }
            }
            FilletStep::First => {
                let e1 = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(p) => {
                            Some(FilletEntity::from_lwpoly(p, handle, click))
                        }
                        other => FilletEntity::from_entity(other),
                    });
                let Some(e) = e1 else {
                    return CmdResult::ReportError(
                        t!("FILLET needs a line, arc or polyline segment.").into_owned(),
                    );
                };
                if is_polyline_arc_pick(&e) {
                    return CmdResult::ReportError(
                        t!("Cannot fillet arc segments of a polyline.").into_owned(),
                    );
                }
                self.step = FilletStep::Second {
                    h1: handle,
                    e1: e,
                    click1: click,
                };
                CmdResult::NeedPoint
            }
            FilletStep::Second { h1, e1, click1 } => {
                let h1 = *h1;
                let e1 = e1.clone();
                let click1 = *click1;
                let same_entity = handle == h1;

                // For non-LwPoly entities, reject same-entity re-picks.
                if same_entity && !matches!(e1, FilletEntity::LwPoly { .. }) {
                    return CmdResult::ReportError(
                        t!("Select a different object as the second fillet object.").into_owned(),
                    );
                }

                let e2 = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(p) => {
                            Some(FilletEntity::from_lwpoly(p, handle, click))
                        }
                        other => FilletEntity::from_entity(other),
                    });

                let Some(e2) = e2 else {
                    return CmdResult::ReportError(
                        t!("FILLET needs a line, arc or polyline segment.").into_owned(),
                    );
                };
                if is_polyline_arc_pick(&e2) {
                    return CmdResult::ReportError(
                        t!("Cannot fillet arc segments of a polyline.").into_owned(),
                    );
                }
                // The same segment twice is not a corner; say so rather than report
                // that no fillet exists.
                if let (
                    FilletEntity::LwPoly { seg_idx: first, .. },
                    FilletEntity::LwPoly { seg_idx: second, .. },
                ) = (&e1, &e2)
                {
                    if same_entity && first == second {
                        return CmdResult::ReportError(
                            t!("Select a different segment of the polyline.").into_owned(),
                        );
                    }
                }
                match compute_fillet_entities(&e1, click1, &e2, click, self.pick_radius()) {
                    // No trim: the objects stay as they are; only the arc
                    // is added (#1558).
                    Some((_, _, maybe_arc)) if !defaults::get_fillet_trim() => {
                        let Some(arc) = maybe_arc else {
                            return CmdResult::ReportError(
                                t!("FILLET with radius 0 and No trim adds no arc.").into_owned(),
                            );
                        };
                        self.commit_added(vec![arc])
                    }
                    Some((new_e1, new_e2, maybe_arc)) => {
                        let mut first_replacements = vec![new_e1];
                        if let Some(arc) = maybe_arc {
                            first_replacements.push(arc);
                        }
                        let replacements = if same_entity {
                            // Corner fillet: both results are the same rebuilt poly.
                            vec![(h1, first_replacements)]
                        } else {
                            vec![(h1, first_replacements), (handle, vec![new_e2])]
                        };
                        self.continue_after_fillet(replacements)
                    }
                    None => CmdResult::ReportError(self.no_fillet_message()),
                }
            }
        }
    }

    fn on_hover_entity(&mut self, handle: Handle, pt: DVec3) -> Vec<WireModel> {
        if handle.is_null() {
            return vec![];
        }
        let click = [pt.x as f64, pt.y as f64];

        match &self.step {
            FilletStep::WaitingForRadius
            | FilletStep::RadiusSecondPoint { .. }
            | FilletStep::TrimMode => vec![],
            FilletStep::Polyline => {
                if !defaults::get_fillet_trim() {
                    // No trim: the polyline stays and its fillet arcs are shown.
                    let arcs = match self.entity_index.get(&self.all_entities, handle) {
                        Some(EntityType::LwPolyline(poly)) => fillet_polyline_arcs(poly, self.radius),
                        _ => Vec::new(),
                    };
                    return arcs
                        .iter()
                        .map(|arc| {
                            WireModel::solid_f64(
                                "fillet_polyline_arc".into(),
                                entity_pts(arc),
                                WireModel::PREVIEW,
                                false,
                            )
                        })
                        .collect();
                }
                let preview = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(poly) => {
                            fillet_entire_lwpolyline(poly, self.radius).poly
                        }
                        _ => None,
                    });

                preview
                    .map(|poly| {
                        vec![WireModel::solid_f64(
                            "fillet_polyline_preview".into(),
                            lwpoly_pts(&poly),
                            WireModel::PREVIEW,
                            false,
                        )]
                    })
                    .unwrap_or_default()
            }
            FilletStep::First => {
                let pts = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|e| match e {
                        EntityType::LwPolyline(p) => Some(lwpoly_seg_hover_pts(p, click)),
                        _ => FilletEntity::from_entity(e).map(|fe| entity_pts(&fe.to_entity_type())),
                    });
                if let Some(pts) = pts {
                    vec![WireModel::solid_f64(
                        "fillet_hover".into(),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    )]
                } else {
                    vec![]
                }
            }
            FilletStep::Second { h1, e1, click1 } => {
                let h1 = *h1;
                let e1 = e1.clone();
                let click1 = *click1;
                let e2 = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(p) => {
                            Some(FilletEntity::from_lwpoly(p, handle, click))
                        }
                        other => FilletEntity::from_entity(other),
                    });
                // For non-LwPoly, skip same-entity hover.
                let _ = h1;
                if let Some(e2) = e2 {
                    if let Some((new_e1, new_e2, maybe_arc)) =
                        compute_fillet_entities(&e1, click1, &e2, click, self.pick_radius())
                    {
                        let mut out = Vec::new();
                        if defaults::get_fillet_trim() {
                            out.push(WireModel::solid_f64(
                                "fillet_e1".into(),
                                entity_pts(&new_e1),
                                WireModel::PREVIEW,
                                false,
                            ));
                            out.push(WireModel::solid_f64(
                                "fillet_e2".into(),
                                entity_pts(&new_e2),
                                WireModel::PREVIEW,
                                false,
                            ));
                        }
                        if let Some(arc) = maybe_arc {
                            out.push(WireModel::solid_f64(
                                "fillet_arc".into(),
                                entity_pts(&arc),
                                WireModel::PREVIEW,
                                false,
                            ));
                        }
                        return out;
                    }
                }
                vec![]
            }
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            FilletStep::WaitingForRadius => {
                // First point of the temporary radius measurement.
                self.step = FilletStep::RadiusSecondPoint { first: pt };
                CmdResult::NeedPoint
            }

            FilletStep::RadiusSecondPoint { first } => {
                let radius = first.distance(pt);

                // Ignore an accidental zero-length measurement.
                if radius > 1.0e-9 {
                    self.radius = radius;
                    self.resume_after_radius();
                }

                CmdResult::NeedPoint
            }

            _ => CmdResult::NeedPoint,
        }
    }
    fn on_entity_replaced(&mut self, _old: Handle, new_handles: &[Handle]) {
        fill_placeholder_handles(&mut self.all_entities, new_handles);
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
    }

    fn on_replace_refused(&mut self, document: &codec::CadDocument) {
        // The refused fillet never reached the document, so drop its count.
        self.made = self.made.saturating_sub(1);
        self.on_document_undone(document);
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

/// A radius-0 fillet over an existing arc leaves its two ends on one point;
/// the zero-length segment between them blocked every later fillet of that
/// corner (#1422). The later vertex carries the next segment, so it survives.
fn drop_zero_length_segments(poly: &mut LwPolyline) {
    let same = |a: &LwVertex, b: &LwVertex| {
        (a.location.x - b.location.x).abs() < 1e-9 && (a.location.y - b.location.y).abs() < 1e-9
    };
    let mut i = 0;
    while i + 1 < poly.vertices.len() && poly.vertices.len() > 2 {
        if same(&poly.vertices[i], &poly.vertices[i + 1]) {
            poly.vertices.remove(i);
        } else {
            i += 1;
        }
    }
    if poly.is_closed && poly.vertices.len() > 2 {
        let n = poly.vertices.len();
        if same(&poly.vertices[n - 1], &poly.vertices[0]) {
            poly.vertices.pop();
        }
    }
}

// ══════════════════════════════════════════════════════════════════════════
// ChamferCommand
// ══════════════════════════════════════════════════════════════════════════

/// Chamfer a corner of a single LwPolyline: the two picks select two adjacent
/// segments; the shared corner vertex is cut back by dist1/dist2 and replaced
/// with a straight chamfer edge (bulge 0). Returns the rebuilt polyline.
fn chamfer_lwpoly_corner(
    poly: &LwPolyline,
    click1: [f64; 2],
    size: ChamferSize,
    click2: [f64; 2],
) -> Result<(LwPolyline, EntityType), String> {
    let not_adjacent = || t!("Select two adjacent segments of the same polyline.").into_owned();
    let n = poly.vertices.len();
    if n < 3 {
        return Err(not_adjacent());
    }
    let s1 = lwpoly_nearest_seg(poly, click1);
    let s2 = lwpoly_nearest_seg(poly, click2);
    if s1 == s2 {
        return Err(not_adjacent());
    }
    let (low, high) = if s1 < s2 { (s1, s2) } else { (s2, s1) };
    // The wrap-around corner of a closed polyline joins the last segment
    // (n-1) and the first (0); their shared vertex is v0.
    let wrap = poly.is_closed && low == 0 && high == n.saturating_sub(1);
    if !(high == low + 1 || wrap) {
        return Err(not_adjacent());
    }
    // `before_seg` ends at the shared corner vertex, `after_seg` starts there.
    let (before_seg, after_seg, corner_idx) = if wrap {
        (high, low, 0)
    } else {
        (low, high, high)
    };
    // A chamfer between a line and an arc would cut the arc's chord, moving
    // the arc. Refused, and the polyline is left as it is.
    if lwpoly_segment_is_arc(poly, before_seg) || lwpoly_segment_is_arc(poly, after_seg) {
        return Err(t!("Cannot chamfer arc segments of a polyline.").into_owned());
    }
    let l1 = lwpoly_seg_as_line(poly, before_seg);
    let l2 = lwpoly_seg_as_line(poly, after_seg);
    // The size is read from the segment picked first, so that segment is the
    // first line of the chamfer whichever way round the picks were made.
    let before_is_first = s1 == before_seg;
    let (first_line, first_click, second_line, second_click) = if before_is_first {
        (&l1, click1, &l2, click2)
    } else {
        (&l2, click2, &l1, click1)
    };
    match compute_chamfer(first_line, first_click, size, second_line, second_click) {
        Ok((new_first, new_second, chamfer)) => {
            let (EntityType::Line(new_first), EntityType::Line(new_second)) = (new_first, new_second) else {
                return Err(no_chamfer_corner());
            };
            let (tl1, tl2) = if before_is_first {
                (new_first, new_second)
            } else {
                (new_second, new_first)
            };
            let t1 = [tl1.end.x, tl1.end.y];
            let t2 = [tl2.start.x, tl2.start.y];
            let new_poly = lwpoly_replace_corner(poly, corner_idx, t1, t2, 0.0);
            Ok((new_poly, chamfer))
        }
        Err(message) => Err(message),
    }
}

/// What a CHAMFER Polyline did: the rebuilt polyline (Trim), the chamfer lines
/// (No trim), and how many corners were cut, were too short for the sizing, or
/// sit next to an arc and were left as they are.
struct PolylineChamfer {
    poly: LwPolyline,
    lines: Vec<LineEnt>,
    chamfered: usize,
    too_short: usize,
    next_to_arc: usize,
}

/// Unit direction from `from` toward `to`; None when the points coincide.
fn unit_toward(from: [f64; 2], to: [f64; 2]) -> Option<[f64; 2]> {
    let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
    let len = (dx * dx + dy * dy).sqrt();
    (len > 1.0e-12).then(|| [dx / len, dy / len])
}

/// Chamfer every corner of a 2D polyline that the sizing fits. A corner takes
/// its first distance from the segment before it and its second from the
/// segment after it. Corners are taken in order, so a segment that two corners
/// share gives up only what is left after the earlier one; the corner that
/// would overrun it is counted as too short. Corners beside an arc are not
/// chamfered.
fn chamfer_entire_lwpolyline(poly: &LwPolyline, size: ChamferSize) -> PolylineChamfer {
    let n = poly.vertices.len();
    let at = |k: usize| [poly.vertices[k].location.x, poly.vertices[k].location.y];
    let mut result = PolylineChamfer {
        poly: poly.clone(),
        lines: Vec::new(),
        chamfered: 0,
        too_short: 0,
        next_to_arc: 0,
    };
    // A cut corner: its two points, and the distance it takes from each segment.
    let mut cut: Vec<Option<([f64; 2], [f64; 2])>> = vec![None; n];
    let mut back = vec![0.0_f64; n];
    let mut forward = vec![0.0_f64; n];
    // A polyline of fewer than three vertices has no corner to chamfer.
    let corners: Vec<usize> = if n < 3 {
        Vec::new()
    } else if poly.is_closed {
        (0..n).collect()
    } else {
        (1..n - 1).collect()
    };

    for i in corners {
        let prev = if i == 0 { n - 1 } else { i - 1 };
        let next = (i + 1) % n;
        if poly.vertices[prev].bulge.abs() >= 1.0e-9 || poly.vertices[i].bulge.abs() >= 1.0e-9 {
            result.next_to_arc += 1;
            continue;
        }
        let corner = at(i);
        let (Some(dir1), Some(dir2)) = (unit_toward(corner, at(prev)), unit_toward(corner, at(next)))
        else {
            result.too_short += 1;
            continue;
        };
        let Ok((d1, d2)) = chamfer_distances(size, dir1, dir2) else {
            result.too_short += 1;
            continue;
        };
        // What the previous corner already took from the incoming segment, and
        // what the wrap-around corner took from the outgoing one of a closed
        // polyline (that corner is decided last, so it is checked here).
        let taken_in = if i >= 1 && cut[prev].is_some() { forward[prev] } else { 0.0 };
        let taken_out = if poly.is_closed && next == 0 && cut[0].is_some() {
            back[0]
        } else {
            0.0
        };
        let len_in = unit_length(corner, at(prev));
        let len_out = unit_length(corner, at(next));
        if d1 + taken_in >= len_in - FILLET_TOLERANCE || d2 + taken_out >= len_out - FILLET_TOLERANCE {
            result.too_short += 1;
            continue;
        }
        // Both directions point along the kept segments, away from the corner.
        let a = [corner[0] + dir1[0] * d1, corner[1] + dir1[1] * d1];
        let b = [corner[0] + dir2[0] * d2, corner[1] + dir2[1] * d2];
        cut[i] = Some((a, b));
        back[i] = d1;
        forward[i] = d2;
        result.chamfered += 1;
    }

    if result.chamfered == 0 {
        return result;
    }
    let mut vertices = Vec::with_capacity(n + result.chamfered);
    for (k, original) in poly.vertices.iter().enumerate() {
        match cut[k] {
            Some((a, b)) => {
                let mut start = original.clone();
                start.location.x = a[0];
                start.location.y = a[1];
                start.bulge = 0.0;
                let mut end = original.clone();
                end.location.x = b[0];
                end.location.y = b[1];
                end.bulge = 0.0;
                vertices.push(start);
                vertices.push(end);
                let mut line = LineEnt::from_coords(a[0], a[1], poly.elevation, b[0], b[1], poly.elevation);
                line.common = poly.common.clone();
                line.common.handle = Handle::NULL;
                result.lines.push(line);
            }
            None => vertices.push(original.clone()),
        }
    }
    result.poly.common.handle = Handle::NULL;
    result.poly.vertices = vertices;
    result
}

fn unit_length(from: [f64; 2], to: [f64; 2]) -> f64 {
    ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2)).sqrt()
}

/// The note printed after a CHAMFER Polyline: how many corners were cut and
/// how many were left alone.
fn chamfer_polyline_note(result: &PolylineChamfer) -> String {
    let chamfered = result.chamfered;
    let noun = if chamfered == 1 { "corner" } else { "corners" };
    let too_short = result.too_short;
    let next_to_arc = result.next_to_arc;
    crate::tf!(
        "Chamfered {chamfered} {noun}; {too_short} too short for the distances; {next_to_arc} next to an arc, not chamfered.", chamfered = chamfered, noun = noun, too_short = too_short, next_to_arc = next_to_arc
    )
    .into_owned()
}

/// Refusal for a CHAMFER Polyline where no corner takes the sizing.
fn no_chamfer_polyline_message(result: &PolylineChamfer, size: ChamferSize) -> String {
    let sizing = match size {
        ChamferSize::Distances { first, second } => {
            format!("distances {first:.4} and {second:.4}")
        }
        ChamferSize::LengthAngle { first, angle_rad } => format!(
            "length {first:.4} and angle {}",
            crate::entities::common::format_angle(angle_rad)
        ),
    };
    let too_short = result.too_short;
    let next_to_arc = result.next_to_arc;
    crate::tf!(
        "Cannot chamfer: no corner of this polyline takes {sizing}; {too_short} too short, {next_to_arc} next to an arc. Nothing changed.", sizing = sizing, too_short = too_short, next_to_arc = next_to_arc
    )
    .into_owned()
}

/// Message for two lines that do not meet, so there is no corner to chamfer.
fn no_chamfer_corner() -> String {
    t!("Cannot chamfer: the two lines are parallel and do not meet.").into_owned()
}

enum ChamferStep {
    First,
    WaitingForDist1,
    WaitingForDist2,
    /// Angle option: the length along the first line, then the angle from it.
    WaitingForAngleLength,
    WaitingForAngle,
    /// Method option: Distance or Angle, remembered for the next CHAMFER.
    WaitingForMethod,
    /// Polyline option: the polyline whose every corner is chamfered.
    Polyline,
    /// Trim / No trim: the setting FILLET shares (TRIMMODE).
    TrimMode,
    Second {
        h1: Handle,
        l1: LineEnt,
        click1: [f64; 2],
    },
    /// First pick was an LwPolyline segment; waiting for the second segment
    /// of the same polyline to chamfer the shared corner.
    SecondPoly {
        h1: Handle,
        poly: LwPolyline,
        click1: [f64; 2],
    },
}

/// The sizes a CHAMFER keeps in the drawing: CHAMFERA and CHAMFERB for the
/// Distance method, CHAMFERC (length) and CHAMFERD (angle) for the Angle method.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ChamferSizes {
    pub distance_a: f64,
    pub distance_b: f64,
    pub length: f64,
    /// Radians from the first line, as the drawing stores CHAMFERD.
    pub angle: f64,
}

pub struct ChamferCommand {
    /// CHAMFERA: the first distance (Distance method).
    dist1: f64,
    /// CHAMFERB: the second distance (Distance method).
    dist2: f64,
    shift: bool,
    step: ChamferStep,
    all_entities: Vec<EntityType>,
    entity_index: ModifyEntityIndex,
    /// First-object pick (line or polyline segment) to restore after a
    /// distance entry made mid-selection, so the command resumes at the
    /// second pick instead of restarting selection.
    resume_pick: Option<ChamferStep>,
    /// Multiple option: keep chamfering until Enter / Esc.
    multiple: bool,
    /// Chamfers applied by this command that Undo can still take back.
    made: usize,
    /// Method: true when this CHAMFER is sized by a length and an angle.
    by_angle: bool,
    /// CHAMFERC: the length on the first line (Angle method).
    length: f64,
    /// CHAMFERD: radians from the first line (Angle method).
    angle: f64,
}

impl ChamferCommand {
    /// `dist` is the drawing's CHAMFERA; `with_drawing_sizes` gives the rest.
    pub fn new(dist: f64, all_entities: Vec<EntityType>) -> Self {
        let all_entities: Vec<EntityType> = all_entities
            .iter()
            .map(crate::entities::curve::entity_with_lwpolyline_world_xy)
            .collect();
        let entity_index = ModifyEntityIndex::build(&all_entities);
        Self {
            dist1: dist as f64,
            dist2: 0.0,
            shift: false,
            step: ChamferStep::First,
            all_entities,
            entity_index,
            resume_pick: None,
            multiple: false,
            made: 0,
            by_angle: defaults::get_chamfer_by_angle(),
            length: 0.0,
            angle: 0.0,
        }
    }

    /// Starts from the drawing's CHAMFERB, CHAMFERC and CHAMFERD.
    pub fn with_drawing_sizes(mut self, sizes: ChamferSizes) -> Self {
        self.dist1 = sizes.distance_a;
        self.dist2 = sizes.distance_b;
        self.length = sizes.length;
        self.angle = sizes.angle;
        self
    }

    /// The sizing the current method asks for: two distances, or a length and
    /// an angle.
    fn chamfer_size(&self) -> ChamferSize {
        if self.shift && matches!(self.step, ChamferStep::Second { .. } | ChamferStep::SecondPoly { .. }) {
            return ChamferSize::Distances { first: 0.0, second: 0.0 };
        }
        if self.by_angle {
            ChamferSize::LengthAngle {
                first: self.length,
                angle_rad: self.angle,
            }
        } else {
            ChamferSize::Distances {
                first: self.dist1,
                second: self.dist2,
            }
        }
    }

    /// Choose Distance or Angle for this CHAMFER; the choice is the default
    /// for the next one.
    fn set_method(&mut self, by_angle: bool) {
        self.by_angle = by_angle;
        defaults::set_chamfer_by_angle(by_angle);
    }

    /// Switch to a value sub-step, remembering the first pick (if any).
    fn enter_substep(&mut self, step: ChamferStep) {
        self.resume_pick = match &self.step {
            ChamferStep::Second { h1, l1, click1 } => Some(ChamferStep::Second {
                h1: *h1,
                l1: l1.clone(),
                click1: *click1,
            }),
            ChamferStep::SecondPoly { h1, poly, click1 } => Some(ChamferStep::SecondPoly {
                h1: *h1,
                poly: poly.clone(),
                click1: *click1,
            }),
            _ => None,
        };
        self.step = step;
    }

    /// Leave a value sub-step, resuming the second pick when a first object
    /// was already chosen, otherwise restarting at the first pick.
    fn resume_after_dist(&mut self) {
        self.step = self.resume_pick.take().unwrap_or(ChamferStep::First);
    }

    /// Publish a chamfer. Single mode replaces and ends; Multiple mode
    /// replaces, refreshes the cached entities and returns to the first pick.
    fn commit(&mut self, replacements: Vec<(Handle, Vec<EntityType>)>) -> CmdResult {
        if !self.multiple {
            return CmdResult::ReplaceMany(replacements, vec![]);
        }
        self.all_entities.retain(|entity| {
            !replacements
                .iter()
                .any(|(handle, _)| entity.common().handle == *handle)
        });
        self.all_entities.extend(
            replacements
                .iter()
                .flat_map(|(_, entities)| entities.iter().cloned()),
        );
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.step = ChamferStep::First;
        self.resume_pick = None;
        self.made += 1;
        CmdResult::ReplaceManyContinue(replacements)
    }

    fn undo_last(&mut self) -> Option<CmdResult> {
        if self.made == 0 {
            return None;
        }
        self.made -= 1;
        Some(CmdResult::UndoDocument)
    }

    /// Commits a chamfer of two objects: the first object's pieces, the second
    /// object's replacement and the chamfer line. A chamfer line with no length
    /// (both distances zero) is not added.
    fn commit_chamfer(
        &mut self,
        first: (Handle, EntityType),
        second: (Handle, EntityType),
        chamfer: EntityType,
    ) -> CmdResult {
        let chamfer = (!zero_length_line(&chamfer)).then_some(chamfer);
        if !defaults::get_fillet_trim() {
            // No trim: both objects stay as they are; only the chamfer line is added.
            return match chamfer {
                Some(line) => self.commit_added(vec![line]),
                None => CmdResult::ReportError(
                    t!("CHAMFER with zero distances adds no line.").into_owned(),
                ),
            };
        }
        if self.multiple {
            // Multiple folds the chamfer line into the first object's replacement
            // so the command can carry on.
            let mut first_group = vec![first.1];
            first_group.extend(chamfer);
            self.commit(vec![(first.0, first_group), (second.0, vec![second.1])])
        } else {
            CmdResult::ReplaceMany(
                vec![(first.0, vec![first.1]), (second.0, vec![second.1])],
                chamfer.into_iter().collect(),
            )
        }
    }

    /// Add entities without trimming anything (No trim): one undo step. The
    /// command ends, unless Multiple keeps it going.
    fn commit_added(&mut self, entities: Vec<EntityType>) -> CmdResult {
        if !self.multiple {
            return CmdResult::CommitEntitiesAndExit(entities);
        }
        self.step = ChamferStep::First;
        self.resume_pick = None;
        self.made += 1;
        CmdResult::CommitEntities(entities)
    }
}

impl CadCommand for ChamferCommand {
    fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    fn name(&self) -> &'static str {
        "CHAMFER"
    }

    fn chamfer_sizes_setting(&self) -> Option<ChamferSizes> {
        Some(ChamferSizes {
            distance_a: self.dist1,
            distance_b: self.dist2,
            length: self.length,
            angle: self.angle,
        })
    }

    fn prompt(&self) -> String {
        // The first value the current method asks for: the distance, or the length.
        let d1 = format!(
            "{:.4}",
            if self.by_angle {
                self.length
            } else {
                self.dist1
            }
        );
        let d2 = format!("{:.4}", self.dist2);
        let a = crate::entities::common::format_angle(self.angle);
        match &self.step {
            ChamferStep::First if self.by_angle => {
                t!(
                    "CHAMFER  Select first line or [Polyline/Distance/Angle/Trim/Method/Multiple]  [D1=%{d1} A=%{a}]:",
                    d1 = d1,
                    a = a
                )
                .into_owned()
            }
            ChamferStep::First => {
                t!(
                    "CHAMFER  Select first line or [Polyline/Distance/Angle/Trim/Method/Multiple]  [D1=%{d1} D2=%{d2}]:",
                    d1 = d1,
                    d2 = d2
                )
                .into_owned()
            }
            ChamferStep::WaitingForDist1 => {
                t!("CHAMFER  Enter first chamfer distance <%{d1}>:", d1 = d1).into_owned()
            }
            ChamferStep::WaitingForDist2 => {
                t!("CHAMFER  Enter second chamfer distance <%{d2}>:", d2 = d2).into_owned()
            }
            ChamferStep::WaitingForAngleLength => {
                t!("CHAMFER  Enter chamfer length on the first line <%{d1}>:", d1 = d1)
                    .into_owned()
            }
            ChamferStep::WaitingForAngle => {
                t!("CHAMFER  Enter chamfer angle from the first line <%{a}>:", a = a).into_owned()
            }
            ChamferStep::WaitingForMethod => {
                let current = if self.by_angle { "Angle" } else { "Distance" };
                t!(
                    "CHAMFER  Enter trim method [Distance/Angle] <%{m}>:",
                    m = current
                )
                .into_owned()
            }
            ChamferStep::Polyline if self.by_angle => {
                t!("CHAMFER  Select 2D polyline  [D1=%{d1} A=%{a}]:", d1 = d1, a = a).into_owned()
            }
            ChamferStep::Polyline => t!(
                "CHAMFER  Select 2D polyline  [D1=%{d1} D2=%{d2}]:",
                d1 = d1,
                d2 = d2
            )
            .into_owned(),
            ChamferStep::TrimMode => if defaults::get_fillet_trim() {
                crate::t!("CHAMFER  Enter Trim mode option [Trim/No trim] <Trim>:")
            } else {
                crate::t!("CHAMFER  Enter Trim mode option [Trim/No trim] <No trim>:")
            }
            .into_owned(),
            ChamferStep::Second { .. } if self.by_angle => {
                t!("CHAMFER  Select second line  [D1=%{d1} A=%{a}]:", d1 = d1, a = a).into_owned()
            }
            ChamferStep::Second { .. } => {
                t!(
                    "CHAMFER  Select second line  [D1=%{d1} D2=%{d2}]:",
                    d1 = d1,
                    d2 = d2
                )
                .into_owned()
            }
            ChamferStep::SecondPoly { .. } if self.by_angle => t!(
                "CHAMFER  Select the adjacent polyline segment  [D1=%{d1} A=%{a}]:",
                d1 = d1,
                a = a
            )
            .into_owned(),
            ChamferStep::SecondPoly { .. } => {
                t!(
                    "CHAMFER  Select the adjacent polyline segment  [D1=%{d1} D2=%{d2}]:",
                    d1 = d1,
                    d2 = d2
                )
                .into_owned()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;

        match self.step {
            ChamferStep::First => {
                let mut opts = Vec::new();
                if self.made > 0 {
                    opts.push(CmdOption::new("Undo", "U"));
                }
                opts.push(CmdOption::new("Polyline", "P"));
                opts.push(CmdOption::new("Distance", "D"));
                opts.push(CmdOption::new("Angle", "A"));
                opts.push(CmdOption::new("Trim", "T"));
                opts.push(CmdOption::new("Method", "E"));
                if !self.multiple {
                    opts.push(CmdOption::new("Multiple", "M"));
                }
                opts
            }
            ChamferStep::Second { .. } | ChamferStep::SecondPoly { .. } => vec![
                CmdOption::new("Distance", "D"),
                CmdOption::new("Angle", "A"),
                CmdOption::new("Trim", "T"),
                CmdOption::new("Method", "E"),
            ],
            ChamferStep::TrimMode => {
                vec![CmdOption::new("Trim", "T"), CmdOption::new("No trim", "N")]
            }
            ChamferStep::Polyline
            | ChamferStep::WaitingForDist1
            | ChamferStep::WaitingForDist2
            | ChamferStep::WaitingForAngleLength
            | ChamferStep::WaitingForAngle
            | ChamferStep::WaitingForMethod => vec![],
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(
            self.step,
            ChamferStep::WaitingForDist1
                | ChamferStep::WaitingForDist2
                | ChamferStep::WaitingForAngleLength
                | ChamferStep::WaitingForAngle
                | ChamferStep::WaitingForMethod
                | ChamferStep::TrimMode
        )
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if matches!(
            self.step,
            ChamferStep::WaitingForDist1
                | ChamferStep::WaitingForDist2
                | ChamferStep::WaitingForAngleLength
                | ChamferStep::WaitingForAngle
        ) {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            ChamferStep::WaitingForDist1 => {
                let t = text.trim();
                if t.is_empty() {
                    // Keep current dist1, move on to dist2
                    self.step = ChamferStep::WaitingForDist2;
                    return Some(CmdResult::NeedPoint);
                }
                match parse_distance(t) {
                    Ok(v) => {
                        self.dist1 = v;
                        self.step = ChamferStep::WaitingForDist2;
                        Some(CmdResult::NeedPoint)
                    }
                    // Refused by name; the distance prompt stays up.
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            ChamferStep::TrimMode => {
                let t = text.trim();
                match t.to_uppercase().as_str() {
                    "" => {}
                    "T" | "TRIM" => defaults::set_fillet_trim(true),
                    "N" | "NO TRIM" | "NOTRIM" => defaults::set_fillet_trim(false),
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::tf!(
                                "\"{t}\" is not a trim option; enter T (Trim) or N (No trim).",
                                t = t
                            )
                            .into_owned(),
                        ))
                    }
                }
                self.resume_after_dist();
                Some(CmdResult::NeedPoint)
            }
            ChamferStep::Polyline => None,
            ChamferStep::WaitingForAngleLength => {
                let t = text.trim();
                if t.is_empty() {
                    // Keep the current length and ask for the angle.
                    self.step = ChamferStep::WaitingForAngle;
                    return Some(CmdResult::NeedPoint);
                }
                match parse_distance(t) {
                    Ok(v) => {
                        self.length = v;
                        self.step = ChamferStep::WaitingForAngle;
                        Some(CmdResult::NeedPoint)
                    }
                    // Refused by name; the length prompt stays up.
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            ChamferStep::WaitingForAngle => {
                let t = text.trim();
                if t.is_empty() {
                    // Keep the current angle, resume where the angle was requested.
                    self.resume_after_dist();
                    return Some(CmdResult::NeedPoint);
                }
                match parse_chamfer_angle(t) {
                    Ok(v) => {
                        self.angle = v;
                        self.resume_after_dist();
                        Some(CmdResult::NeedPoint)
                    }
                    // Refused by name; the angle prompt stays up.
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            ChamferStep::WaitingForMethod => {
                let t = text.trim();
                let upper = t.to_uppercase();
                match upper.as_str() {
                    "" => {}
                    "D" | "DISTANCE" => self.set_method(false),
                    "A" | "ANGLE" => self.set_method(true),
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::tf!(
                                "\"{t}\" is not a trim method; enter Distance or Angle.",
                                t = t
                            )
                            .into_owned(),
                        ))
                    }
                }
                self.resume_after_dist();
                Some(CmdResult::NeedPoint)
            }
            ChamferStep::WaitingForDist2 => {
                let t = text.trim();
                if t.is_empty() {
                    // Keep current dist2, resume where the distance was requested.
                    self.resume_after_dist();
                    return Some(CmdResult::NeedPoint);
                }
                match parse_distance(t) {
                    Ok(v) => {
                        self.dist2 = v;
                        self.resume_after_dist();
                        Some(CmdResult::NeedPoint)
                    }
                    // Refused by name; the distance prompt stays up.
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            ChamferStep::First
            | ChamferStep::Second { .. }
            | ChamferStep::SecondPoly { .. } => {
                let t = text.trim();
                let upper = t.to_uppercase();
                if matches!(self.step, ChamferStep::First) {
                    match upper.as_str() {
                        "M" | "MULTIPLE" => {
                            self.multiple = true;
                            return Some(CmdResult::NeedPoint);
                        }
                        "U" | "UNDO" => return self.undo_last(),
                        "P" | "POLYLINE" => {
                            self.step = ChamferStep::Polyline;
                            return Some(CmdResult::NeedPoint);
                        }
                        _ => {}
                    }
                }
                // "T" or "TRIM" → Trim / No trim, the setting FILLET shares
                if upper == "T" || upper == "TRIM" {
                    self.enter_substep(ChamferStep::TrimMode);
                    return Some(CmdResult::NeedPoint);
                }
                // "D" or "DISTANCE" alone → enter sub-step to collect distances
                if upper == "D" || upper == "DISTANCE" {
                    self.set_method(false);
                    self.enter_substep(ChamferStep::WaitingForDist1);
                    return Some(CmdResult::NeedPoint);
                }
                // "A" or "ANGLE" alone → length on the first line, then the angle
                if upper == "A" || upper == "ANGLE" {
                    self.set_method(true);
                    self.enter_substep(ChamferStep::WaitingForAngleLength);
                    return Some(CmdResult::NeedPoint);
                }
                // "E" or "METHOD" alone → choose Distance or Angle
                if upper == "E" || upper == "METHOD" {
                    self.enter_substep(ChamferStep::WaitingForMethod);
                    return Some(CmdResult::NeedPoint);
                }
                // "A 5.0 30" inline shorthand: a length, then an angle. Both are
                // read before anything changes, so a refused value changes nothing.
                if t.starts_with(['a', 'A']) {
                    let words: Vec<&str> = t[1..].split_whitespace().collect();
                    let (length, angle) = match words.as_slice() {
                        [length] => (*length, None),
                        [length, angle] => (*length, Some(*angle)),
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::t!("Chamfer angle takes a length and an angle.").into_owned(),
                            ))
                        }
                    };
                    let first = match parse_distance(length) {
                        Ok(value) => value,
                        Err(message) => return Some(CmdResult::ReportError(message)),
                    };
                    let angle = match angle.map(parse_chamfer_angle).transpose() {
                        Ok(angle) => angle,
                        Err(message) => return Some(CmdResult::ReportError(message)),
                    };
                    self.set_method(true);
                    self.length = first;
                    match angle {
                        Some(angle) => {
                            self.angle = angle;
                        }
                        None => {
                            self.enter_substep(ChamferStep::WaitingForAngle);
                        }
                    }
                    return Some(CmdResult::NeedPoint);
                }
                // "D 5.0" or "D 5.0 3.0" inline shorthand; any token that is not
                // a length, and a third value, are refused by name.
                if t.starts_with(['d', 'D']) {
                    let values = match t[1..]
                        .split_whitespace()
                        .map(parse_distance)
                        .collect::<Result<Vec<f64>, String>>()
                    {
                        Ok(values) => values,
                        Err(message) => return Some(CmdResult::ReportError(message)),
                    };
                    let [first, second] = match values.as_slice() {
                        [] => {
                            self.set_method(false);
                            self.enter_substep(ChamferStep::WaitingForDist1);
                            return Some(CmdResult::NeedPoint);
                        }
                        [a] => [*a, *a],
                        [a, b] => [*a, *b],
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::t!("Chamfer takes one or two distances.").into_owned(),
                            ))
                        }
                    };
                    self.set_method(false);
                    self.dist1 = first;
                    self.dist2 = second;
                    return Some(CmdResult::NeedPoint);
                }
                None
            }
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        self.undo_last()
    }

    fn on_document_undone(&mut self, document: &codec::CadDocument) {
        self.all_entities = document
            .entities()
            .map(crate::entities::curve::entity_with_lwpolyline_world_xy)
            .collect();
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.step = ChamferStep::First;
        self.resume_pick = None;
    }

    fn on_entity_replaced(&mut self, _old: Handle, new_handles: &[Handle]) {
        // Multiple CHAMFER keeps the command going, so the pieces it staged with
        // NULL handles must take the handles the host creates for them.
        fill_placeholder_handles(&mut self.all_entities, new_handles);
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
    }

    fn on_replace_refused(&mut self, document: &codec::CadDocument) {
        // The refused chamfer never reached the document, so drop its count.
        self.made = self.made.saturating_sub(1);
        self.on_document_undone(document);
    }

    fn needs_entity_pick(&self) -> bool {
        !matches!(
            self.step,
            ChamferStep::WaitingForDist1
                | ChamferStep::WaitingForDist2
                | ChamferStep::WaitingForAngleLength
                | ChamferStep::WaitingForAngle
                | ChamferStep::WaitingForMethod
                | ChamferStep::TrimMode
        )
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let click = [pt.x as f64, pt.y as f64];

        match &self.step {
            ChamferStep::WaitingForDist1
            | ChamferStep::WaitingForDist2
            | ChamferStep::WaitingForAngleLength
            | ChamferStep::WaitingForAngle
            | ChamferStep::WaitingForMethod
            | ChamferStep::TrimMode => {
                return CmdResult::NeedPoint;
            }

            ChamferStep::Polyline => {
                let poly = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|entity| match entity {
                        EntityType::LwPolyline(poly) => Some(poly.clone()),
                        _ => None,
                    });
                let Some(poly) = poly else {
                    return CmdResult::ReportError(
                        t!("CHAMFER Polyline needs a 2D polyline.").into_owned(),
                    );
                };
                let size = self.chamfer_size();
                let result = chamfer_entire_lwpolyline(&poly, size);
                if result.chamfered == 0 {
                    return CmdResult::ReportError(no_chamfer_polyline_message(&result, size));
                }
                let note = chamfer_polyline_note(&result);
                let command = if defaults::get_fillet_trim() {
                    self.commit(vec![(handle, vec![EntityType::LwPolyline(result.poly)])])
                } else {
                    let lines = result.lines.into_iter().map(EntityType::Line).collect();
                    self.commit_added(lines)
                };
                CmdResult::Noted {
                    result: Box::new(command),
                    note,
                }
            }
            ChamferStep::First => match self.entity_index.get(&self.all_entities, handle) {
                Some(EntityType::Line(l)) => {
                    self.step = ChamferStep::Second {
                        h1: handle,
                        l1: l.clone(),
                        click1: click,
                    };
                    CmdResult::NeedPoint
                }
                Some(EntityType::LwPolyline(p)) => {
                    if lwpoly_segment_is_arc(p, lwpoly_nearest_seg(p, click)) {
                        return CmdResult::ReportError(
                            t!("Cannot chamfer arc segments of a polyline.").into_owned(),
                        );
                    }
                    self.step = ChamferStep::SecondPoly {
                        h1: handle,
                        poly: p.clone(),
                        click1: click,
                    };
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError(
                    t!("CHAMFER needs a line or a polyline segment.").into_owned(),
                ),
            },
            ChamferStep::SecondPoly { h1, poly, click1 } => {
                let h1 = *h1;
                let poly = poly.clone();
                let click1 = *click1;
                if handle != h1 {
                    // Only a line can chamfer against this segment; a corner of
                    // two segments of the same polyline is the case below.
                    let line = match self.entity_index.get(&self.all_entities, handle).cloned() {
                        Some(EntityType::Line(line)) => line,
                        _ => {
                            return CmdResult::ReportError(
                                t!("Select the adjacent segment of the same polyline.").into_owned(),
                            )
                        }
                    };
                    let seg_idx = lwpoly_nearest_seg(&poly, click1);
                    return match chamfer_segment_with_line(
                        &poly,
                        seg_idx,
                        click1,
                        &line,
                        click,
                        self.chamfer_size(),
                    ) {
                        Ok((new_poly, new_line, chamfer_line)) => self.commit_chamfer(
                            (h1, EntityType::LwPolyline(new_poly)),
                            (handle, new_line),
                            chamfer_line,
                        ),
                        Err(message) => CmdResult::ReportError(message),
                    };
                }
                match chamfer_lwpoly_corner(&poly, click1, self.chamfer_size(), click) {
                    Ok((mut new_poly, chamfer)) => {
                        // A zero distance leaves duplicate vertices; drop them as FILLET does.
                        drop_zero_length_segments(&mut new_poly);
                        if defaults::get_fillet_trim() {
                            self.commit(vec![(h1, vec![EntityType::LwPolyline(new_poly)])])
                        } else if zero_length_line(&chamfer) {
                            CmdResult::ReportError(
                                t!("CHAMFER with zero distances adds no line.").into_owned(),
                            )
                        } else {
                            // No trim: the polyline stays; only the chamfer line is added.
                            self.commit_added(vec![chamfer])
                        }
                    }
                    Err(message) => CmdResult::ReportError(message),
                }
            }
            ChamferStep::Second { h1, l1, click1 } => {
                let h1 = *h1;
                let l1 = l1.clone();
                let click1 = *click1;
                if handle == h1 {
                    return CmdResult::ReportError(
                        t!("Select a different line as the second chamfer object.").into_owned(),
                    );
                }

                let size = self.chamfer_size();
                match self.entity_index.get(&self.all_entities, handle).cloned() {
                    Some(EntityType::Line(l2)) => {
                        match compute_chamfer(&l1, click1, size, &l2, click) {
                            Ok((new_l1, new_l2, chamfer_line)) => self.commit_chamfer(
                                (h1, new_l1),
                                (handle, new_l2),
                                chamfer_line,
                            ),
                            Err(message) => CmdResult::ReportError(message),
                        }
                    }
                    // A polyline segment chamfers against the line like a line does.
                    Some(EntityType::LwPolyline(poly)) => {
                        let seg_idx = lwpoly_nearest_seg(&poly, click);
                        if lwpoly_segment_is_arc(&poly, seg_idx) {
                            return CmdResult::ReportError(
                                t!("Cannot chamfer arc segments of a polyline.").into_owned(),
                            );
                        }
                        match chamfer_segment_with_line(&poly, seg_idx, click, &l1, click1, size) {
                            Ok((new_poly, new_l1, chamfer_line)) => self.commit_chamfer(
                                (h1, new_l1),
                                (handle, EntityType::LwPolyline(new_poly)),
                                chamfer_line,
                            ),
                            Err(message) => CmdResult::ReportError(message),
                        }
                    }
                    _ => CmdResult::ReportError(
                        t!("CHAMFER needs a line as the second object.").into_owned(),
                    ),
                }
            }
        }
    }

    fn on_hover_entity(&mut self, handle: Handle, pt: DVec3) -> Vec<WireModel> {
        if handle.is_null() {
            return vec![];
        }
        let click = [pt.x as f64, pt.y as f64];

        match &self.step {
            ChamferStep::WaitingForDist1
            | ChamferStep::WaitingForDist2
            | ChamferStep::WaitingForAngleLength
            | ChamferStep::WaitingForAngle
            | ChamferStep::WaitingForMethod
            | ChamferStep::TrimMode => return vec![],
            ChamferStep::Polyline => {
                let Some(EntityType::LwPolyline(poly)) = self.entity_index.get(&self.all_entities, handle) else {
                    return vec![];
                };
                let result = chamfer_entire_lwpolyline(poly, self.chamfer_size());
                if result.chamfered == 0 {
                    return vec![];
                }
                if defaults::get_fillet_trim() {
                    vec![WireModel::solid_f64(
                        "chamfer_poly".into(),
                        entity_pts(&EntityType::LwPolyline(result.poly)),
                        WireModel::PREVIEW,
                        false,
                    )]
                } else {
                    result
                        .lines
                        .iter()
                        .map(|line| {
                            WireModel::solid_f64(
                                "chamfer_line".into(),
                                entity_pts(&EntityType::Line(line.clone())),
                                WireModel::PREVIEW,
                                false,
                            )
                        })
                        .collect()
                }
            }
            ChamferStep::First => {
                let pts = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|e| match e {
                        EntityType::Line(l) => Some(line_pts(l)),
                        EntityType::LwPolyline(p) => Some(lwpoly_seg_hover_pts(p, click)),
                        _ => None,
                    });
                if let Some(pts) = pts {
                    vec![WireModel::solid_f64(
                        "chamfer_hover".into(),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    )]
                } else {
                    vec![]
                }
            }
            ChamferStep::Second { l1, click1, .. } => {
                let l1 = l1.clone();
                let click1 = *click1;
                let l2 = self
                    .entity_index
                    .get(&self.all_entities, handle)
                    .and_then(|e| {
                        if let EntityType::Line(l) = e {
                            Some(l.clone())
                        } else {
                            None
                        }
                    });
                if let Some(l2) = l2 {
                    if let Ok((new_l1, new_l2, cline)) =
                        compute_chamfer(&l1, click1, self.chamfer_size(), &l2, click)
                    {
                        let mut out = Vec::new();
                        if defaults::get_fillet_trim() {
                            out.push(WireModel::solid_f64(
                                "chamfer_l1".into(),
                                entity_pts(&new_l1),
                                WireModel::PREVIEW,
                                false,
                            ));
                            out.push(WireModel::solid_f64(
                                "chamfer_l2".into(),
                                entity_pts(&new_l2),
                                WireModel::PREVIEW,
                                false,
                            ));
                        }
                        out.push(WireModel::solid_f64(
                            "chamfer_line".into(),
                            entity_pts(&cline),
                            WireModel::PREVIEW,
                            false,
                        ));
                        return out;
                    }
                }
                vec![]
            }
            ChamferStep::SecondPoly { h1, poly, click1 } => {
                if handle != *h1 {
                    return vec![];
                }
                if let Ok((new_poly, chamfer)) =
                    chamfer_lwpoly_corner(poly, *click1, self.chamfer_size(), click)
                {
                    let shown = if defaults::get_fillet_trim() {
                        entity_pts(&EntityType::LwPolyline(new_poly))
                    } else {
                        entity_pts(&chamfer)
                    };
                    return vec![WireModel::solid_f64(
                        "chamfer_poly".into(),
                        shown,
                        WireModel::PREVIEW,
                        false,
                    )];
                }
                vec![]
            }
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["CHAMFER"] });  // ChamferCommand
inventory::submit!(crate::command::CommandRegistration { names: &["FILLET"] });  // FilletCommand

#[cfg(test)]
mod tests {
    use super::*;

    fn line(x1: f64, y1: f64, x2: f64, y2: f64, handle: u64) -> EntityType {
        let mut line = LineEnt::from_coords(x1, y1, 0.0, x2, y2, 0.0);
        line.common.handle = Handle::new(handle);
        EntityType::Line(line)
    }

    fn keywords(cmd: &dyn CadCommand) -> Vec<String> {
        cmd.options().into_iter().map(|o| o.keyword).collect()
    }

    /// The upper half of a radius-5 circle at (5, 0), scaled about the origin
    /// by an infinite factor: the center becomes (inf, NaN).
    fn overflowed_arc(sweep_sign: f64) -> ArcEnt {
        let mut arc = ArcEnt::new();
        arc.center = codec::types::Vector3::new(f64::INFINITY, f64::NAN, 0.0);
        arc.radius = f64::INFINITY;
        arc.start_angle = 0.0;
        arc.end_angle = sweep_sign * std::f64::consts::PI;
        arc
    }

    #[test]
    fn zero_radius_fillet_rejects_non_finite_geometry() {
        let line = LineEnt::from_coords(f64::NAN, f64::NAN, 0.0, f64::INFINITY, f64::INFINITY, 0.0);
        let arc = overflowed_arc(1.0);
        assert!(fillet_line_arc(&line, [5.0, 5.0], &arc, [5.0, 5.0], 0.0, 0.0).is_none());
        let other = overflowed_arc(-1.0);
        assert!(fillet_arc_arc(&arc, [5.0, 5.0], &other, [5.0, -5.0], 0.0, 0.0).is_none());
    }

    #[test]
    fn fillet_undo_option_appears_after_a_fillet_and_refreshes_from_document() {
        let mut command = FilletCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)],
        );
        assert_eq!(keywords(&command), ["P", "R", "T", "M"]);
        assert!(matches!(command.on_text_input("M"), Some(CmdResult::NeedPoint)));
        assert_eq!(keywords(&command), ["P", "R", "T"], "Multiple is not offered twice");
        assert!(command.on_text_input("U").is_none(), "nothing to undo yet");
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::ReplaceManyContinue(_)
        ));
        assert_eq!(keywords(&command), ["U", "P", "R", "T"]);
        assert!(matches!(command.on_text_input("U"), Some(CmdResult::UndoDocument)));
        assert_eq!(keywords(&command), ["P", "R", "T"]);
        // The host hands the restored document back; the cache follows it.
        let mut doc = codec::CadDocument::new();
        let _ = doc.add_entity(line(0.0, 0.0, 20.0, 0.0, 7));
        command.on_document_undone(&doc);
        assert_eq!(command.all_entities.len(), 1);
        assert_eq!(command.all_entities[0].common().handle, Handle::new(7));
    }

    #[test]
    fn chamfer_multiple_keeps_going_and_single_ends() {
        let lines = || vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)];
        // Distances that fit the 10-unit lines. The default second distance is
        // 10, which would take a whole line and is now refused, not made zero-length.
        let mut single = ChamferCommand::new(1.0, lines());
        single.dist2 = 1.0;
        assert_eq!(keywords(&single), ["P", "D", "A", "T", "E", "M"]);
        single.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            single.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::ReplaceMany(..)
        ));

        let mut multi = ChamferCommand::new(1.0, lines());
        multi.dist2 = 1.0;
        assert!(matches!(multi.on_text_input("M"), Some(CmdResult::NeedPoint)));
        assert_eq!(keywords(&multi), ["P", "D", "A", "T", "E"], "Multiple is not offered twice");
        multi.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        match multi.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)) {
            CmdResult::ReplaceManyContinue(replacements) => {
                // The chamfer line rides along with the first line's replacement.
                assert_eq!(replacements[0].1.len(), 2);
                assert_eq!(replacements[1].1.len(), 1);
            }
            _ => panic!("multiple mode should keep the command active"),
        }
        assert_eq!(keywords(&multi), ["U", "P", "D", "A", "T", "E"]);
        assert!(matches!(multi.on_text_input("U"), Some(CmdResult::UndoDocument)));
    }

    #[test]
    fn fillet_continues_with_replacement_entities() {
        let first = Handle::new(1);
        let second = Handle::new(2);
        let mut command = FilletCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)],
        );

        assert!(matches!(command.on_text_input("M"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_entity_pick(first, DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        let replacements = match command.on_entity_pick(second, DVec3::new(0.0, 5.0, 0.0)) {
            CmdResult::ReplaceManyContinue(replacements) => replacements,
            _ => panic!("fillet should replace entities and stay active"),
        };

        let mut next_handle = 10;
        for (old, entities) in replacements {
            let handles: Vec<_> = entities
                .iter()
                .map(|_| {
                    let handle = Handle::new(next_handle);
                    next_handle += 1;
                    handle
                })
                .collect();
            command.on_entity_replaced(old, &handles);
        }

        assert!(matches!(&command.step, FilletStep::First));
        assert!(matches!(
            command.on_entity_pick(Handle::new(10), DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(&command.step, FilletStep::Second { .. }));
    }

    fn circle(cx: f64, cy: f64, radius: f64, handle: u64) -> EntityType {
        let mut circle = codec::entities::Circle::default();
        circle.center = codec::types::Vector3::new(cx, cy, 0.0);
        circle.radius = radius;
        circle.normal = codec::types::Vector3::new(0.0, 0.0, 1.0);
        circle.common.handle = Handle::new(handle);
        EntityType::Circle(circle)
    }

    /// A polyline through `(x, y, bulge)` vertices; a vertex's bulge shapes the
    /// segment that leaves it.
    fn polyline(points: &[(f64, f64, f64)], handle: u64) -> EntityType {
        let vertices = points
            .iter()
            .map(|&(x, y, bulge)| {
                let mut vertex = LwVertex::from_coords(x, y);
                vertex.bulge = bulge;
                vertex
            })
            .collect();
        let mut poly = LwPolyline {
            vertices,
            is_closed: false,
            ..Default::default()
        };
        poly.common.handle = Handle::new(handle);
        EntityType::LwPolyline(poly)
    }

    /// The line `y = y0` and an arc of radius 10 drawn from angle 0.6 to 1.0.
    /// A radius-2 fillet above the line touches the circle at `touch` radians.
    fn line_and_arc_touching_at(touch: f64) -> (EntityType, EntityType, f64) {
        let centre_distance = 10.0 - 2.0;
        let y0 = centre_distance * touch.sin() - 2.0;
        let line_entity = line(-20.0, y0, 20.0, y0, 1);
        let mut arc = ArcEnt::new();
        arc.center = codec::types::Vector3::new(0.0, 0.0, 0.0);
        arc.radius = 10.0;
        arc.start_angle = 0.6;
        arc.end_angle = 1.0;
        arc.common.handle = Handle::new(2);
        (line_entity, EntityType::Arc(arc), y0)
    }

    #[test]
    fn fillet_refuses_a_tangent_point_just_past_the_drawn_arc() {
        // The tangent sits 0.005 rad past the arc's end. That leaves a gap of
        // 0.05 at radius 10, so no fillet is tangent to the drawn arc.
        let (line_entity, arc_entity, y0) = line_and_arc_touching_at(1.005);
        let mut command = FilletCommand::new(2.0, vec![line_entity, arc_entity]);
        command.on_entity_pick(Handle::new(1), DVec3::new(0.0, y0, 0.0));
        match command.on_entity_pick(
            Handle::new(2),
            DVec3::new(10.0 * 0.8f64.cos(), 10.0 * 0.8f64.sin(), 0.0),
        ) {
            CmdResult::ReportError(message) => assert!(!message.is_empty()),
            _ => panic!("a fillet that does not touch the drawn arc must be refused"),
        }
    }

    #[test]
    fn fillet_touches_the_drawn_arc_exactly_when_it_is_on_it() {
        let (line_entity, arc_entity, y0) = line_and_arc_touching_at(0.8);
        let mut command = FilletCommand::new(2.0, vec![line_entity, arc_entity]);
        command.on_entity_pick(Handle::new(1), DVec3::new(0.0, y0, 0.0));
        let replacements = match command.on_entity_pick(
            Handle::new(2),
            DVec3::new(10.0 * 0.8f64.cos(), 10.0 * 0.8f64.sin(), 0.0),
        ) {
            CmdResult::ReplaceMany(replacements, _) => replacements,
            _ => panic!("a fillet on the drawn arc must be placed"),
        };
        let fillet = replacements
            .iter()
            .flat_map(|(_, entities)| entities.iter())
            .find_map(|entity| match entity {
                EntityType::Arc(arc) if (arc.radius - 2.0).abs() < 1e-12 => Some(arc.clone()),
                _ => None,
            })
            .expect("the fillet arc");
        // Centre 8 from the circle's centre, 2 above the line.
        let centre_radius = fillet.center.x.hypot(fillet.center.y);
        assert!(
            (centre_radius - 8.0).abs() < 1e-9,
            "centre radius {centre_radius}"
        );
        assert!((fillet.center.y - (y0 + 2.0)).abs() < 1e-9);
    }

    #[test]
    fn fillet_between_two_lines_is_tangent_to_both() {
        let mut command = FilletCommand::new(
            5.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)],
        );
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let replacements = match command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)) {
            CmdResult::ReplaceMany(replacements, _) => replacements,
            _ => panic!("the fillet should be placed"),
        };
        let fillet = replacements
            .iter()
            .flat_map(|(_, entities)| entities.iter())
            .find_map(|entity| match entity {
                EntityType::Arc(arc) => Some(arc.clone()),
                _ => None,
            })
            .expect("the fillet arc");
        assert!((fillet.radius - 5.0).abs() < 1e-12);
        // Centre (5, 5): five from y = 0 and from x = 0.
        assert!(
            (fillet.center.y.abs() - 5.0).abs() < 1e-12,
            "centre {:?}",
            fillet.center
        );
        assert!(
            (fillet.center.x.abs() - 5.0).abs() < 1e-12,
            "centre {:?}",
            fillet.center
        );
        // Both arc ends are the tangent points, one on each line.
        for angle in [fillet.start_angle, fillet.end_angle] {
            let end = [
                fillet.center.x + fillet.radius * angle.cos(),
                fillet.center.y + fillet.radius * angle.sin(),
            ];
            assert!(
                end[0].abs() < 1e-9 || end[1].abs() < 1e-9,
                "end {end:?} is off both lines"
            );
        }
    }

    #[test]
    fn fillet_says_why_it_cannot_take_a_first_pick() {
        let mut command = FilletCommand::new(1.0, vec![circle(0.0, 0.0, 5.0, 3)]);
        assert!(matches!(
            command.on_entity_pick(Handle::new(3), DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::ReportError(_)
        ));
    }

    /// Multiple CHAMFER: the pieces of the first corner go back to the host with
    /// NULL handles. Once the host gives them handles, they can be picked again.
    #[test]
    fn chamfer_multiple_takes_the_handles_the_host_gives_its_pieces() {
        let lines = vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)];
        let mut multi = ChamferCommand::new(1.0, lines);
        multi.dist2 = 1.0;
        assert!(matches!(multi.on_text_input("M"), Some(CmdResult::NeedPoint)));
        multi.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReplaceManyContinue(replacements) =
            multi.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("multiple mode should keep the command active");
        };
        // The host creates one handle per piece, group by group, in order.
        let mut next = 201;
        for (old, pieces) in &replacements {
            let handles: Vec<Handle> = pieces
                .iter()
                .map(|_| {
                    next += 1;
                    Handle::new(next - 1)
                })
                .collect();
            multi.on_entity_replaced(*old, &handles);
        }
        let result = multi.on_entity_pick(Handle::new(201), DVec3::new(2.0, 0.0, 0.0));
        assert!(
            !matches!(&result, CmdResult::ReportError(_)),
            "a piece the host gave a handle must be pickable"
        );
    }

    #[test]
    fn chamfer_refuses_a_polyline_corner_next_to_an_arc_segment() {
        // Segment 0 is straight. Segment 1 is a half circle (bulge 1) from
        // (10,0) to (10,10) bowing to +X, so its middle is (15,5). A click on
        // its chord (10,5) is the arc's centre, not a point on the arc.
        let poly = polyline(
            &[
                (0.0, 0.0, 0.0),
                (10.0, 0.0, 1.0),
                (10.0, 10.0, 0.0),
                (0.0, 10.0, 0.0),
            ],
            1,
        );

        let mut arc_first = ChamferCommand::new(1.0, vec![poly.clone()]);
        assert!(matches!(
            arc_first.on_entity_pick(Handle::new(1), DVec3::new(15.0, 5.0, 0.0)),
            CmdResult::ReportError(message) if message.contains("arc")
        ));

        let mut corner = ChamferCommand::new(1.0, vec![poly]);
        corner.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            corner.on_entity_pick(Handle::new(1), DVec3::new(15.0, 5.0, 0.0)),
            CmdResult::ReportError(message) if message.contains("arc")
        ));
    }

    #[test]
    fn chamfer_says_why_it_cannot_take_a_pick() {
        // A circle cannot be the first object.
        let mut first = ChamferCommand::new(1.0, vec![circle(0.0, 0.0, 5.0, 3)]);
        assert!(matches!(
            first.on_entity_pick(Handle::new(3), DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::ReportError(_)
        ));
        // Nor can it be the second.
        let mut second = ChamferCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), circle(20.0, 0.0, 5.0, 3)],
        );
        second.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            second.on_entity_pick(Handle::new(3), DVec3::new(15.0, 0.0, 0.0)),
            CmdResult::ReportError(_)
        ));
        // Parallel lines never meet, so there is no corner.
        let mut parallel = ChamferCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 5.0, 10.0, 5.0, 2)],
        );
        parallel.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            parallel.on_entity_pick(Handle::new(2), DVec3::new(5.0, 5.0, 0.0)),
            CmdResult::ReportError(_)
        ));
    }

    /// FILLET of two parallel lines, the first pick just past line 1's nearer
    /// end: line 1 keeps its whole body (it used to collapse to a point).
    #[test]
    fn fillet_parallel_lines_keeps_line_one_whole_when_the_pick_is_past_its_end() {
        let mut command = FilletCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 2.0, 10.0, 2.0, 2)],
        );
        command.on_entity_pick(Handle::new(1), DVec3::new(10.5, 0.0, 0.0));
        let replacements = match command.on_entity_pick(Handle::new(2), DVec3::new(5.0, 2.0, 0.0)) {
            CmdResult::ReplaceMany(replacements, _) => replacements,
            _ => panic!("the parallel fillet should be placed"),
        };
        let (_, pieces) = replacements
            .iter()
            .find(|(handle, _)| *handle == Handle::new(1))
            .expect("line 1 is replaced");
        let EntityType::Line(l) = &pieces[0] else {
            panic!("line 1 stays a line");
        };
        let length = (l.end.x - l.start.x).hypot(l.end.y - l.start.y);
        assert!((length - 10.0).abs() < 1e-9, "line 1 keeps its body, length {length}");
    }

    /// FILLET with radius 0 where the corner lies beyond the drawn arc (the arc
    /// spans 90 to 135 degrees; the corner is at 180). As AutoCAD does, the arc is
    /// extended along its circle to the corner and the line is trimmed to it, so
    /// the two meet exactly at (11, 0).
    #[test]
    fn radius_zero_fillet_extends_the_arc_to_a_corner_beyond_its_end() {
        let mut arc = ArcEnt::new();
        arc.common.handle = Handle::new(2);
        arc.center = codec::types::Vector3::new(12.0, 0.0, 0.0);
        arc.radius = 1.0;
        arc.start_angle = std::f64::consts::FRAC_PI_2;
        arc.end_angle = 3.0 * std::f64::consts::FRAC_PI_4;
        let mut command = FilletCommand::new(0.0, vec![line(0.0, 0.0, 10.0, 0.0, 1), EntityType::Arc(arc)]);
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let angle = 108f64.to_radians();
        let CmdResult::ReplaceMany(replacements, _) = command.on_entity_pick(
            Handle::new(2),
            DVec3::new(12.0 + angle.cos(), angle.sin(), 0.0),
        ) else {
            panic!("a corner beyond the drawn arc should join by extending it");
        };
        let piece = |handle: u64| {
            replacements
                .iter()
                .find(|(h, _)| *h == Handle::new(handle))
                .map(|(_, pieces)| pieces[0].clone())
                .expect("both objects are replaced")
        };
        let EntityType::Arc(a) = piece(2) else {
            panic!("the arc stays an arc");
        };
        let end = [
            a.center.x + a.radius * a.end_angle.cos(),
            a.center.y + a.radius * a.end_angle.sin(),
        ];
        assert!(
            (end[0] - 11.0).abs() < 1e-9 && end[1].abs() < 1e-9,
            "the arc end meets the line at (11, 0), got {end:?}"
        );
        let EntityType::Line(l) = piece(1) else {
            panic!("the line stays a line");
        };
        let line_end = if l.start.x > l.end.x { l.start } else { l.end };
        assert!((line_end.x - 11.0).abs() < 1e-9, "the line ends at the same corner, got {}", line_end.x);
    }

    /// Two arcs whose circles cross only beyond the drawn parts of both: the
    /// corner is at (4, 3). Each arc that does not reach it is extended to it
    /// along its circle; here the first arc (0 to 20 degrees) runs on to 36.87.
    #[test]
    fn radius_zero_fillet_extends_both_arcs_to_a_corner_beyond_both() {
        let mut a1 = ArcEnt::new();
        a1.common.handle = Handle::new(1);
        a1.radius = 5.0;
        a1.start_angle = 0.0;
        a1.end_angle = 20f64.to_radians();
        let mut a2 = ArcEnt::new();
        a2.common.handle = Handle::new(2);
        a2.center = codec::types::Vector3::new(8.0, 0.0, 0.0);
        a2.radius = 5.0;
        a2.start_angle = 120f64.to_radians();
        a2.end_angle = 180f64.to_radians();
        let mut command = FilletCommand::new(0.0, vec![EntityType::Arc(a1), EntityType::Arc(a2)]);
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0 * 10f64.to_radians().cos(), 5.0 * 10f64.to_radians().sin(), 0.0));
        let CmdResult::ReplaceMany(replacements, _) = command.on_entity_pick(
            Handle::new(2),
            DVec3::new(8.0 + 5.0 * 150f64.to_radians().cos(), 5.0 * 150f64.to_radians().sin(), 0.0),
        ) else {
            panic!("the corner beyond both drawn arcs should join");
        };
        let (_, pieces) = replacements
            .iter()
            .find(|(h, _)| *h == Handle::new(1))
            .expect("arc 1 is replaced");
        let EntityType::Arc(a) = &pieces[0] else {
            panic!("arc 1 stays an arc");
        };
        let end = [
            a.center.x + a.radius * a.end_angle.cos(),
            a.center.y + a.radius * a.end_angle.sin(),
        ];
        assert!(
            (end[0] - 4.0).abs() < 1e-9 && (end[1] - 3.0).abs() < 1e-9,
            "arc 1 is extended to the corner (4, 3), got {end:?}"
        );
    }

    /// An arc whose sweep is a 5e-7 rad sliver is a short arc, not a full circle.
    /// FILLET with radius 0 must use the kernel's span, so the corner is where
    /// the sliver starts (x = 13), not the far intersection the full-circle
    /// reading accepted (x = 11, outside the sliver).
    #[test]
    fn radius_zero_fillet_reads_a_sliver_arc_as_short_not_full_circle() {
        let mut arc = ArcEnt::new();
        arc.common.handle = Handle::new(2);
        arc.center = codec::types::Vector3::new(12.0, 0.0, 0.0);
        arc.radius = 1.0;
        arc.start_angle = 0.0;
        arc.end_angle = 5.0e-7;
        let mut command = FilletCommand::new(0.0, vec![line(0.0, 0.0, 10.0, 0.0, 1), EntityType::Arc(arc)]);
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReplaceMany(replacements, _) =
            command.on_entity_pick(Handle::new(2), DVec3::new(13.0, 2.5e-7, 0.0))
        else {
            panic!("the corner at the sliver's start should join");
        };
        let (_, pieces) = replacements
            .iter()
            .find(|(handle, _)| *handle == Handle::new(1))
            .expect("line 1 is trimmed");
        let EntityType::Line(l) = &pieces[0] else {
            panic!("line 1 stays a line");
        };
        let end = if l.start.x > l.end.x { l.start } else { l.end };
        assert!((end.x - 13.0).abs() < 1e-6, "the line meets the arc at x = 13, got {}", end.x);
    }

    /// CHAMFER of a line and a polyline segment: the segment is shortened and one
    /// chamfer line is added, as FILLET does for the same pair.
    #[test]
    fn chamfer_takes_a_line_and_a_polyline_segment() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(2);
        poly.vertices = vec![LwVertex::from_coords(0.0, 0.0), LwVertex::from_coords(0.0, 10.0)];
        let mut command = ChamferCommand::new(
            1.0,
            vec![line(0.0, 0.0, 10.0, 0.0, 1), EntityType::LwPolyline(poly)],
        );
        command.dist2 = 1.0;
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReplaceMany(replacements, additions) =
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("the chamfer should be placed");
        };
        assert_eq!(additions.len(), 1, "one chamfer line");
        let (_, pieces) = replacements
            .iter()
            .find(|(handle, _)| *handle == Handle::new(2))
            .expect("the polyline is replaced");
        let EntityType::LwPolyline(p) = &pieces[0] else {
            panic!("the polyline stays a polyline");
        };
        assert!(
            p.vertices
                .iter()
                .any(|v| v.location.x.abs() < 1e-9 && (v.location.y - 1.0).abs() < 1e-9),
            "the corner moves one unit along the segment"
        );
    }

    /// CHAMFER with both distances zero trims the two lines to their corner and
    /// adds no zero-length chamfer line.
    #[test]
    fn chamfer_with_zero_distances_adds_no_line() {
        let mut command = ChamferCommand::new(0.0, corner_lines());
        command.dist2 = 0.0;
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReplaceMany(replacements, additions) =
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("the corner should be trimmed");
        };
        assert!(additions.is_empty(), "no zero-length chamfer line");
        assert_eq!(replacements.len(), 2);
    }

    /// Picking the same polyline segment twice is not a corner: the message says
    /// to pick a different segment, not that no fillet exists.
    #[test]
    fn fillet_same_polyline_segment_twice_asks_for_a_different_one() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(3);
        poly.vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(10.0, 0.0),
            LwVertex::from_coords(10.0, 10.0),
        ];
        let mut command = FilletCommand::new(1.0, vec![EntityType::LwPolyline(poly)]);
        command.on_entity_pick(Handle::new(3), DVec3::new(5.0, 0.0, 0.0));
        let result = command.on_entity_pick(Handle::new(3), DVec3::new(5.0, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("different")),
            "the message asks for a different segment"
        );
    }

    fn corner_lines() -> Vec<EntityType> {
        vec![line(0.0, 0.0, 10.0, 0.0, 1), line(0.0, 0.0, 0.0, 10.0, 2)]
    }

    /// A typed radius that is negative or not a length is refused by name at
    /// the radius prompt, which asks again and keeps the old radius.
    #[test]
    fn fillet_radius_typed_at_the_prompt_is_checked_and_asked_again() {
        let mut command = FilletCommand::new(2.0, corner_lines());
        assert!(matches!(command.on_text_input("R"), Some(CmdResult::NeedPoint)));
        for typed in ["-3", "abc"] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(typed), "{message}");
            assert!(matches!(command.step, FilletStep::WaitingForRadius), "the prompt stays up");
            assert_eq!(command.radius, 2.0, "the radius is unchanged");
        }
        assert!(matches!(command.on_text_input("4"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.radius, 4.0);
        assert!(!matches!(command.step, FilletStep::WaitingForRadius));
    }

    #[test]
    fn fillet_inline_radius_that_is_negative_or_unreadable_is_refused() {
        let mut command = FilletCommand::new(2.0, corner_lines());
        for (typed, named) in [("R -3", "-3"), ("R abc", "abc")] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(named), "{message}");
            assert_eq!(command.radius, 2.0, "the radius is unchanged after {typed:?}");
            assert!(matches!(command.step, FilletStep::First));
        }
    }

    /// A typed distance that is negative or not a length is refused by name,
    /// not clamped to zero or read as the last value.
    #[test]
    fn chamfer_distance_typed_at_the_prompt_is_checked_and_asked_again() {
        let mut command = ChamferCommand::new(1.0, corner_lines());
        assert!(matches!(command.on_text_input("D"), Some(CmdResult::NeedPoint)));
        for typed in ["-2", "abc"] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(typed), "{message}");
            assert!(matches!(command.step, ChamferStep::WaitingForDist1), "the prompt stays up");
            assert_eq!(command.dist1, 1.0, "the distance is unchanged");
        }
        assert!(matches!(command.on_text_input("3"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.dist1, 3.0);
        assert!(matches!(command.step, ChamferStep::WaitingForDist2));
    }

    #[test]
    fn chamfer_inline_distances_that_are_negative_or_unreadable_are_refused() {
        let mut command = ChamferCommand::new(1.0, corner_lines());
        for (typed, named) in [("D -2", "-2"), ("D 2 abc", "abc")] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(named), "{message}");
            assert_eq!(command.dist1, 1.0, "the distance is unchanged after {typed:?}");
        }
    }

    /// A chamfer longer than the line it cuts is refused and names the
    /// distance; it does not produce a reversed line.
    #[test]
    fn chamfer_longer_than_a_line_is_named_and_changes_nothing() {
        // The distances are set on the command, not typed: a typed distance
        // would write the shared chamfer defaults that other tests read.
        let mut command = ChamferCommand::new(20.0, corner_lines());
        command.dist2 = 20.0;
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("a chamfer longer than the line is refused");
        };
        assert!(message.contains("20"), "{message}");
        assert!(command.needs_entity_pick(), "the command asks for the second object again");
    }

    #[test]
    fn chamfer_longer_than_a_polyline_segment_is_named_and_changes_nothing() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(5);
        poly.vertices = vec![
            codec::entities::LwVertex::from_coords(0.0, 0.0),
            codec::entities::LwVertex::from_coords(10.0, 0.0),
            codec::entities::LwVertex::from_coords(10.0, 10.0),
        ];
        let mut command = ChamferCommand::new(20.0, vec![EntityType::LwPolyline(poly)]);
        command.on_entity_pick(Handle::new(5), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0))
        else {
            panic!("a chamfer longer than the segment is refused");
        };
        assert!(message.contains("20"), "{message}");
    }

    /// A fillet radius no tangent arc can take on the drawn parts is refused.
    #[test]
    fn fillet_radius_longer_than_the_drawn_corner_is_refused() {
        let mut command = FilletCommand::new(100.0, corner_lines());
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::ReportError(_)
        ));
    }

    /// Whether `entity` is a line whose ends are `a` and `b`, in either order.
    fn same_span(entity: &EntityType, a: [f64; 2], b: [f64; 2]) -> bool {
        let EntityType::Line(line) = entity else {
            return false;
        };
        let start = [line.start.x, line.start.y];
        let end = [line.end.x, line.end.y];
        let close = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).abs() < 1e-9 && (p[1] - q[1]).abs() < 1e-9;
        (close(start, a) && close(end, b)) || (close(start, b) && close(end, a))
    }

    /// Two lines that stop short of their corner, a gap of 5 units, are
    /// extended to the fillet and chamfer points that lie between the corner
    /// and their near ends. Only a point past a line's far end is refused.
    #[test]
    fn fillet_and_chamfer_extend_lines_that_stop_short_of_the_corner() {
        let gapped = || vec![line(5.0, 0.0, 20.0, 0.0, 1), line(0.0, 5.0, 0.0, 20.0, 2)];

        let mut fillet = FilletCommand::new(1.0, gapped());
        fillet.on_entity_pick(Handle::new(1), DVec3::new(12.0, 0.0, 0.0));
        let replacements = match fillet.on_entity_pick(Handle::new(2), DVec3::new(0.0, 12.0, 0.0)) {
            CmdResult::ReplaceMany(replacements, _) => replacements,
            _ => panic!("a radius-1 fillet extends both lines to its tangent points"),
        };
        let entities: Vec<&EntityType> = replacements
            .iter()
            .flat_map(|(_, entities)| entities.iter())
            .collect();
        assert!(entities.iter().any(|e| same_span(e, [1.0, 0.0], [20.0, 0.0])), "line 1 reaches (1,0)");
        assert!(entities.iter().any(|e| same_span(e, [0.0, 1.0], [0.0, 20.0])), "line 2 reaches (0,1)");

        let mut chamfer = ChamferCommand::new(1.0, gapped());
        chamfer.dist2 = 1.0;
        chamfer.on_entity_pick(Handle::new(1), DVec3::new(12.0, 0.0, 0.0));
        let (replacements, added) =
            match chamfer.on_entity_pick(Handle::new(2), DVec3::new(0.0, 12.0, 0.0)) {
                CmdResult::ReplaceMany(replacements, added) => (replacements, added),
                _ => panic!("a 1-by-1 chamfer extends both lines to its chamfer points"),
            };
        let entities: Vec<&EntityType> = replacements
            .iter()
            .flat_map(|(_, entities)| entities.iter())
            .chain(added.iter())
            .collect();
        assert!(entities.iter().any(|e| same_span(e, [1.0, 0.0], [20.0, 0.0])), "line 1 reaches (1,0)");
        assert!(entities.iter().any(|e| same_span(e, [0.0, 1.0], [0.0, 20.0])), "line 2 reaches (0,1)");
        assert!(entities.iter().any(|e| same_span(e, [1.0, 0.0], [0.0, 1.0])), "the chamfer line joins them");
    }

    /// An open polyline whose first segment is a semicircle bowing to -Y from
    /// (0,0) to (10,0), then a straight run to (10,-4) and (0,-4).
    fn bulged_lwpoly() -> LwPolyline {
        let mut poly = LwPolyline::new();
        let mut first = codec::entities::LwVertex::new(codec::types::Vector2::new(0.0, 0.0));
        first.bulge = 1.0;
        poly.vertices = vec![
            first,
            codec::entities::LwVertex::new(codec::types::Vector2::new(10.0, 0.0)),
            codec::entities::LwVertex::new(codec::types::Vector2::new(10.0, -4.0)),
            codec::entities::LwVertex::new(codec::types::Vector2::new(0.0, -4.0)),
        ];
        poly
    }

    #[test]
    fn polyline_segment_pick_measures_a_bulged_segment_on_its_arc() {
        let poly = bulged_lwpoly();
        // 0.2 from the arc, 0.8 from the straight run at y = -4: the arc wins.
        assert_eq!(lwpoly_nearest_seg(&poly, [5.0, -4.8]), 0);
        // Close to the straight run and far from the arc: that run wins.
        assert_eq!(lwpoly_nearest_seg(&poly, [5.0, -3.9]), 2);
        // The hover highlight follows the same segment.
        let hover = lwpoly_seg_hover_pts(&poly, [5.0, -4.8]);
        assert!(hover.iter().any(|p| p[1] < -4.5), "hover must show the arc");
    }

    /// CHAMFER Angle: the length is measured along the first line and the
    /// angle from it, so the second distance follows (5 * tan 30 on a right
    /// corner).
    #[test]
    fn chamfer_angle_option_takes_a_length_then_an_angle() {
        let mut command = ChamferCommand::new(1.0, corner_lines());
        assert!(matches!(command.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.step, ChamferStep::WaitingForAngleLength));
        assert!(matches!(command.on_text_input("5"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.step, ChamferStep::WaitingForAngle));
        assert!(matches!(command.on_text_input("30"), Some(CmdResult::NeedPoint)));
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReplaceMany(_, added) =
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("the angle chamfer is made");
        };
        let d2 = 5.0 * 30f64.to_radians().tan();
        assert!(
            added.iter().any(|e| same_span(e, [5.0, 0.0], [0.0, d2])),
            "the chamfer runs from (5,0) to (0,{d2})"
        );
        defaults::set_chamfer_by_angle(false);
    }

    /// Method chooses the mode for this CHAMFER and is remembered as the
    /// default for the next one.
    #[test]
    fn chamfer_method_is_remembered_as_the_default_for_the_next_chamfer() {
        defaults::set_chamfer_by_angle(false);
        let mut command = ChamferCommand::new(1.0, corner_lines());
        assert!(matches!(command.on_text_input("E"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.step, ChamferStep::WaitingForMethod));
        let Some(CmdResult::ReportError(message)) = command.on_text_input("sideways") else {
            panic!("an unknown method is refused by name");
        };
        assert!(message.contains("sideways"), "{message}");
        assert!(matches!(command.step, ChamferStep::WaitingForMethod), "the prompt stays up");
        assert!(matches!(command.on_text_input("Angle"), Some(CmdResult::NeedPoint)));
        assert!(command.by_angle, "this chamfer uses the angle method");
        assert!(defaults::get_chamfer_by_angle(), "Angle is the default for the next CHAMFER");
        let next = ChamferCommand::new(1.0, corner_lines());
        assert!(next.by_angle, "the next CHAMFER starts with Angle");
        assert!(next.prompt().contains("A="), "{}", next.prompt());
        defaults::set_chamfer_by_angle(false);
    }

    /// An angle that is not a number, not in (0, 180) degrees, or that gives
    /// no chamfer on this corner is refused by name and changes nothing.
    #[test]
    fn chamfer_angle_refuses_values_that_do_not_make_a_chamfer() {
        let mut command = ChamferCommand::new(1.0, corner_lines());
        command.on_text_input("A");
        command.on_text_input("5");
        for (typed, named) in [("abc", "abc"), ("-30", "-30"), ("0", "0")] {
            let Some(CmdResult::ReportError(message)) = command.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(named), "{message}");
            assert!(matches!(command.step, ChamferStep::WaitingForAngle), "the prompt stays up");
        }
        assert!(matches!(command.on_text_input("170"), Some(CmdResult::NeedPoint)));
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0))
        else {
            panic!("an angle that leaves no chamfer on this corner is refused");
        };
        assert!(message.contains("170"), "{message}");
        assert!(command.needs_entity_pick(), "the command asks for the second object again");
        defaults::set_chamfer_by_angle(false);
    }

    /// The angle is kept in radians and shown in the drawing's AUNITS: with
    /// grads the default reads 50g, and typing the shown default gives back
    /// the same 45 degrees.
    #[test]
    fn chamfer_angle_is_shown_in_aunits_and_reads_back() {
        let original = crate::entities::common::unit_context();
        let mut grads = original;
        grads.aunits = 2;
        grads.auprec = 4;
        crate::entities::common::set_unit_context(grads);
        defaults::set_chamfer_by_angle(true);
        let drawing_angle = ChamferSizes {
            distance_a: 1.0,
            distance_b: 0.0,
            length: 0.0,
            angle: std::f64::consts::FRAC_PI_4,
        };
        let shown = ChamferCommand::new(1.0, corner_lines())
            .with_drawing_sizes(drawing_angle)
            .prompt();
        assert!(shown.contains("A=50.0000g"), "{shown}");
        let mut command =
            ChamferCommand::new(1.0, corner_lines()).with_drawing_sizes(drawing_angle);
        command.on_text_input("A");
        command.on_text_input("5");
        assert!(matches!(
            command.on_text_input("50.0000g"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(
            (command.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-9,
            "{}",
            command.angle
        );
        crate::entities::common::set_unit_context(original);
        defaults::set_chamfer_by_angle(false);
    }

    /// The result a command gave, with the note it printed (if any).
    fn noted(result: CmdResult) -> (CmdResult, String) {
        match result {
            CmdResult::Noted { result, note } => (*result, note),
            other => (other, String::new()),
        }
    }

    fn vertex_points(poly: &LwPolyline) -> Vec<(f64, f64)> {
        poly.vertices
            .iter()
            .map(|v| (v.location.x, v.location.y))
            .collect()
    }

    fn assert_points(got: Vec<(f64, f64)>, want: &[(f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!((g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9, "{got:?} vs {want:?}");
        }
    }

    /// CHAMFER Polyline cuts every corner the distances fit, in one step, and
    /// reports how many it cut and how many were too short.
    #[test]
    fn chamfer_polyline_cuts_each_corner_that_fits() {
        let poly = polyline(
            &[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0), (3.0, 10.0, 0.0)],
            5,
        );
        let mut command = ChamferCommand::new(2.0, vec![poly]);
        command.dist2 = 2.0;
        assert_eq!(keywords(&command), ["P", "D", "A", "T", "E", "M"]);
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.step, ChamferStep::Polyline));
        let (result, note) =
            noted(command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0)));
        let CmdResult::ReplaceMany(replacements, added) = result else {
            panic!("a fitting polyline is replaced in one step");
        };
        assert!(added.is_empty());
        let EntityType::LwPolyline(new_poly) = &replacements[0].1[0] else {
            panic!("the polyline is rebuilt");
        };
        assert_points(
            vertex_points(new_poly),
            &[(0.0, 0.0), (8.0, 0.0), (10.0, 2.0), (10.0, 8.0), (8.0, 10.0), (3.0, 10.0)],
        );
        assert!(note.contains("Chamfered 2"), "{note}");
        assert!(note.contains("0 too short"), "{note}");
    }

    /// A corner whose two distances do not fit the segments between its
    /// neighbours is left alone and counted as too short.
    #[test]
    fn chamfer_polyline_counts_the_corners_that_are_too_short() {
        let poly = polyline(
            &[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0), (3.0, 10.0, 0.0)],
            5,
        );
        let mut command = ChamferCommand::new(2.0, vec![poly]);
        command.dist2 = 8.0;
        command.on_text_input("P");
        let (result, note) =
            noted(command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0)));
        let CmdResult::ReplaceMany(replacements, _) = result else {
            panic!("the corner that fits is cut");
        };
        let EntityType::LwPolyline(new_poly) = &replacements[0].1[0] else {
            panic!("the polyline is rebuilt");
        };
        // The first corner takes 8 of the 10-unit segment; the second has 2 + 8
        // on a 10-unit segment, so it stays.
        assert_points(
            vertex_points(new_poly),
            &[(0.0, 0.0), (8.0, 0.0), (10.0, 8.0), (10.0, 10.0), (3.0, 10.0)],
        );
        assert!(note.contains("Chamfered 1"), "{note}");
        assert!(note.contains("1 too short"), "{note}");
    }

    /// A polyline where no corner takes the distances is refused by name and
    /// the command keeps asking for a polyline.
    #[test]
    fn chamfer_polyline_refuses_when_no_corner_fits() {
        let poly = polyline(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0)], 5);
        let mut command = ChamferCommand::new(20.0, vec![poly]);
        command.dist2 = 20.0;
        command.on_text_input("P");
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0))
        else {
            panic!("no corner takes a chamfer of 20");
        };
        assert!(message.contains("20"), "{message}");
        assert!(matches!(command.step, ChamferStep::Polyline));
    }

    /// The Trim / No trim mode is one setting shared with FILLET: at No trim a
    /// CHAMFER leaves its lines and adds only the chamfer line.
    #[test]
    fn chamfer_no_trim_leaves_the_lines_and_adds_the_chamfer_line() {
        defaults::set_fillet_trim(true);
        let mut command = ChamferCommand::new(1.0, corner_lines());
        command.dist2 = 1.0;
        assert!(matches!(command.on_text_input("T"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.step, ChamferStep::TrimMode));
        assert!(matches!(command.on_text_input("N"), Some(CmdResult::NeedPoint)));
        assert!(!defaults::get_fillet_trim(), "No trim is the shared setting");
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        match command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)) {
            CmdResult::CommitEntitiesAndExit(entities) => {
                assert_eq!(entities.len(), 1, "the chamfer line only");
                assert!(same_span(&entities[0], [1.0, 0.0], [0.0, 1.0]));
            }
            _ => panic!("No trim adds the chamfer line and ends"),
        }
        defaults::set_fillet_trim(true);
    }

    /// At No trim a polyline chamfer leaves the polyline and adds its chamfer
    /// lines, one for each corner cut.
    #[test]
    fn chamfer_polyline_no_trim_keeps_the_polyline() {
        defaults::set_fillet_trim(false);
        let poly = polyline(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0)], 5);
        let mut command = ChamferCommand::new(2.0, vec![poly]);
        command.dist2 = 2.0;
        command.on_text_input("P");
        let (result, note) =
            noted(command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0)));
        let CmdResult::CommitEntitiesAndExit(lines) = result else {
            panic!("No trim adds one chamfer line per corner cut and ends");
        };
        assert_eq!(lines.len(), 1);
        assert!(same_span(&lines[0], [8.0, 0.0], [10.0, 2.0]));
        assert!(note.contains("Chamfered 1"), "{note}");
        defaults::set_fillet_trim(true);
    }

    /// At No trim a polyline fillet leaves the polyline and adds the arcs.
    #[test]
    fn fillet_polyline_no_trim_adds_the_arcs_and_keeps_the_polyline() {
        defaults::set_fillet_trim(false);
        let poly = polyline(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (10.0, 10.0, 0.0)], 5);
        let mut command = FilletCommand::new(2.0, vec![poly]);
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        let CmdResult::CommitEntitiesAndExit(entities) =
            command.on_entity_pick(Handle::new(5), DVec3::new(10.0, 5.0, 0.0))
        else {
            panic!("No trim adds the fillet arcs as one step and ends");
        };
        assert_eq!(entities.len(), 1);
        assert!(matches!(&entities[0], EntityType::Arc(arc) if (arc.radius - 2.0).abs() < 1e-9));
        defaults::set_fillet_trim(true);
    }

    /// FILLET ends after one fillet unless Multiple is chosen, as AutoCAD.
    #[test]
    fn fillet_ends_after_one_fillet_unless_multiple_is_chosen() {
        let mut command = FilletCommand::new(1.0, corner_lines());
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::ReplaceMany(_, _)
        ));
    }

    /// FILLET Multiple keeps asking for pairs until Enter or Esc; every fillet
    /// is its own step, so each one is its own undo step.
    #[test]
    fn fillet_multiple_keeps_asking_and_each_fillet_is_its_own_step() {
        let mut command = FilletCommand::new(
            1.0,
            vec![
                line(0.0, 0.0, 10.0, 0.0, 1),
                line(0.0, 0.0, 0.0, 10.0, 2),
                line(0.0, 20.0, 10.0, 20.0, 3),
                line(0.0, 20.0, 0.0, 30.0, 4),
            ],
        );
        assert!(matches!(command.on_text_input("M"), Some(CmdResult::NeedPoint)));
        command.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(
            command.on_entity_pick(Handle::new(2), DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::ReplaceManyContinue(_)
        ));
        assert!(matches!(command.step, FilletStep::First), "the next pair is asked for");
        command.on_entity_pick(Handle::new(3), DVec3::new(5.0, 20.0, 0.0));
        assert!(matches!(
            command.on_entity_pick(Handle::new(4), DVec3::new(0.0, 25.0, 0.0)),
            CmdResult::ReplaceManyContinue(_)
        ));
        assert!(matches!(command.on_enter(), CmdResult::Cancel));
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the trim prompt only Trim and No trim are options; other text is
    /// refused with both named and the prompt stays up.
    #[test]
    fn unknown_trim_answer_names_the_options() {
        let mut cmd = FilletCommand::new(1.0, Vec::new());
        cmd.step = FilletStep::TrimMode;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown trim answer is refused with a message");
        };
        assert!(message.contains("Trim") && message.contains("No trim"), "{message}");
        assert!(matches!(cmd.step, FilletStep::TrimMode));
    }
}

#[cfg(test)]
mod typed_point_tests {
    use super::*;

    /// At the first pick a coordinate is left to the app's point resolver.
    #[test]
    fn a_coordinate_at_the_first_pick_is_left_to_the_point_resolver() {
        let mut cmd = FilletCommand::new(1.0, Vec::new());
        assert!(cmd.on_text_input("0,0").is_none());
    }
}

#[cfg(test)]
mod polyline_arc_corner_tests {
    use super::*;
    use glam::DVec3;

    fn lwpoly(points: &[(f64, f64, f64)]) -> LwPolyline {
        let vertices = points
            .iter()
            .map(|&(x, y, bulge)| {
                let mut vertex = LwVertex::from_coords(x, y);
                vertex.bulge = bulge;
                vertex
            })
            .collect();
        let mut poly = LwPolyline {
            vertices,
            is_closed: false,
            ..Default::default()
        };
        poly.common.handle = Handle::new(5);
        poly
    }

    fn at(poly: &LwPolyline, i: usize) -> [f64; 2] {
        [poly.vertices[i].location.x, poly.vertices[i].location.y]
    }

    fn dist(a: [f64; 2], b: [f64; 2]) -> f64 {
        (a[0] - b[0]).hypot(a[1] - b[1])
    }

    /// The arc from `a` to `b` by `bulge`.
    fn arc_of(a: [f64; 2], b: [f64; 2], bulge: f64) -> crate::entities::common::BulgeArc {
        crate::entities::common::BulgeArc::from_bulge(a, b, bulge).expect("an arc")
    }

    fn noted(result: CmdResult) -> (CmdResult, String) {
        match result {
            CmdResult::Noted { result, note } => (*result, note),
            other => (other, String::new()),
        }
    }

    /// A quarter arc from (10, 0) to (10, 10) meets the line y = 0 at a corner
    /// that a radius-1 fillet rounds, tangent to both.
    #[test]
    fn a_line_and_an_arc_corner_takes_a_fillet_tangent_to_both() {
        let bulge = 0.414_213_562_373_095_1;
        let poly = lwpoly(&[(0.0, 0.0, 0.0), (10.0, 0.0, bulge), (10.0, 10.0, 0.0)]);
        let outcome = fillet_entire_lwpolyline(&poly, 1.0);
        assert_eq!((outcome.filleted, outcome.skipped), (1, 0));
        let rebuilt = outcome.poly.expect("the corner takes the fillet");
        assert_eq!(rebuilt.vertices.len(), 4);
        let t1 = at(&rebuilt, 1);
        let t2 = at(&rebuilt, 2);
        assert!(
            t1[1].abs() < 1e-9,
            "the first tangent lies on the line: {t1:?}"
        );
        let curve = arc_of([10.0, 0.0], [10.0, 10.0], bulge);
        assert!(
            (dist(t2, curve.center) - curve.radius).abs() < 1e-9,
            "the second tangent lies on the arc"
        );
        let fillet = arc_of(t1, t2, rebuilt.vertices[1].bulge);
        assert!(
            (fillet.radius - 1.0).abs() < 1e-9,
            "radius {}",
            fillet.radius
        );
        assert!(
            (fillet.center[1] - 1.0).abs() < 1e-9,
            "centred one radius above the line: {:?}",
            fillet.center
        );
        let gap = dist(fillet.center, curve.center);
        assert!(
            (gap - (curve.radius - 1.0)).abs() < 1e-7 || (gap - (curve.radius + 1.0)).abs() < 1e-7,
            "tangent to the arc: centres {gap} apart, arc radius {}",
            curve.radius
        );
    }

    /// Two arcs that meet at a vertex take a radius-1 fillet tangent to both.
    #[test]
    fn an_arc_and_an_arc_corner_takes_a_fillet_tangent_to_both() {
        let bulge = 0.414_213_562_373_095_1;
        let poly = lwpoly(&[(0.0, 0.0, bulge), (10.0, 0.0, bulge), (20.0, 0.0, 0.0)]);
        let outcome = fillet_entire_lwpolyline(&poly, 1.0);
        assert_eq!((outcome.filleted, outcome.skipped), (1, 0));
        let rebuilt = outcome.poly.expect("the corner takes the fillet");
        assert_eq!(rebuilt.vertices.len(), 4);
        let t1 = at(&rebuilt, 1);
        let t2 = at(&rebuilt, 2);
        let first = arc_of([0.0, 0.0], [10.0, 0.0], bulge);
        let second = arc_of([10.0, 0.0], [20.0, 0.0], bulge);
        assert!(
            (dist(t1, first.center) - first.radius).abs() < 1e-9,
            "the first tangent lies on the first arc"
        );
        assert!(
            (dist(t2, second.center) - second.radius).abs() < 1e-9,
            "the second tangent lies on the second arc"
        );
        let fillet = arc_of(t1, t2, rebuilt.vertices[1].bulge);
        assert!(
            (fillet.radius - 1.0).abs() < 1e-9,
            "radius {}",
            fillet.radius
        );
        for curve in [first, second] {
            let gap = dist(fillet.center, curve.center);
            assert!(
                (gap - (curve.radius - 1.0)).abs() < 1e-7
                    || (gap - (curve.radius + 1.0)).abs() < 1e-7,
                "tangent to the arc: centres {gap} apart, arc radius {}",
                curve.radius
            );
        }
    }

    /// A 0.5-unit segment cannot take a radius-2 fillet, so the corner is refused
    /// by name with the count of lines that were too short.
    #[test]
    fn a_polyline_corner_too_short_for_the_radius_is_counted_and_refused_by_name() {
        let poly = lwpoly(&[(0.0, 0.0, 0.0), (0.5, 0.0, 0.0), (0.5, 10.0, 0.0)]);
        let mut command = FilletCommand::new(2.0, vec![EntityType::LwPolyline(poly)]);
        command.on_text_input("P");
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(5), DVec3::new(0.25, 0.0, 0.0))
        else {
            panic!("no corner takes a radius of 2 on a 0.5-unit segment");
        };
        assert!(
            message.contains("No corner of this polyline takes a fillet of radius 2.0000"),
            "{message}"
        );
        assert!(
            message.contains("1 line was too short to fillet."),
            "{message}"
        );
    }

    /// Two corners share a 1-unit segment that a radius-0.8 fillet needs 1.6 of.
    /// The first corner takes its fillet; the later one gives way and the note
    /// says so.
    #[test]
    fn a_shared_segment_too_short_for_both_fillets_keeps_the_earlier_corner() {
        let poly = lwpoly(&[
            (0.0, 0.0, 0.0),
            (10.0, 0.0, 0.0),
            (10.0, 1.0, 0.0),
            (0.0, 1.0, 0.0),
        ]);
        let mut command = FilletCommand::new(0.8, vec![EntityType::LwPolyline(poly)]);
        command.on_text_input("P");
        let (result, note) =
            noted(command.on_entity_pick(Handle::new(5), DVec3::new(5.0, 0.0, 0.0)));
        let CmdResult::ReplaceMany(replacements, _) = result else {
            panic!("the first corner is filleted");
        };
        let EntityType::LwPolyline(new_poly) = &replacements[0].1[0] else {
            panic!("the polyline is rebuilt");
        };
        assert_points(
            vertex_points_of(new_poly),
            &[(0.0, 0.0), (9.2, 0.0), (10.0, 0.8), (10.0, 1.0), (0.0, 1.0)],
        );
        assert_eq!(note, "1 line was too short to fillet.");
    }

    fn vertex_points_of(poly: &LwPolyline) -> Vec<(f64, f64)> {
        poly.vertices
            .iter()
            .map(|v| (v.location.x, v.location.y))
            .collect()
    }

    fn assert_points(got: Vec<(f64, f64)>, want: &[(f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9,
                "{got:?} != {want:?}"
            );
        }
    }
}
