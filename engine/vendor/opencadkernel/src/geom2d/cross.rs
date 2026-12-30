//! Where any two curves meet.
//!
//! The per-shape functions in [`intersect`](super::intersect) answer one pair
//! each and speak in whatever parameters that pair naturally produces. This
//! module is the dispatch over [`Curve`], and it answers in the shared `0..=1`
//! parameter, so a caller holding two curves whose types it learns at runtime
//! does not need a match of its own.
//!
//! # How the pairs are solved
//!
//! Straight against straight, circular or elliptical, and circle-or-arc
//! against circle-or-arc, are solved in closed form.
//!
//! A polyline is taken apart and each of its segments solved exactly, rather
//! than being approximated as a whole — its pieces are lines and arcs, which
//! this already answers precisely.
//!
//! What is left is an ellipse or a NURBS curve against another curved source.
//! Their parameter intervals are subdivided using conservative source bounds;
//! NURBS intervals begin at every nonempty knot span and use rational control
//! hulls. Chords only seed a local solve. A result survives only after both
//! source curves evaluate within the caller's [`Tolerance`].
//!
//! # How a crossing is kept
//!
//! Every candidate carries a pair of source parameters. Numerical refinement
//! stays inside the parameter intervals that generated the candidate, which
//! keeps distinct branches of a self-crossing spline distinct. Extent checks
//! reject a point on an arc's circle but outside the arc.

use super::curve::{Curve, Extent};
use super::intersect::{
    circle_circle_points_with_tolerance, ellipse_circle_with_tolerance,
    line_circle_with_tolerance, line_ellipse_with_tolerance, line_line,
};
use super::Tolerance;

/// The cap approaches the representable resolution of a normalized f64
/// parameter. At the cap, source-curve refinement still has to verify a hit;
/// the chord is never accepted as geometry. A piece still off its chord there
/// is reported as unresolved by [`intersect_checked`].
const MAX_DEPTH: usize = 52;

/// A point where two curves meet, with where it falls on each.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Crossing {
    /// Where they meet.
    pub point: [f64; 2],
    /// Parameter on the first curve, `0..=1`.
    pub t_a: f64,
    /// Parameter on the second.
    pub t_b: f64,
}

/// A source-parameter pair found by an analytic solver or one bounded
/// subdivision branch. Parameters stay attached to their branch through
/// refinement; a world point alone is ambiguous at a self-crossing spline.
#[derive(Debug, Clone, Copy)]
struct Candidate {
    t_a: f64,
    t_b: f64,
}

const PARAMETER_DEDUP_ULPS: f64 = 64.0;

/// Every point where `a` and `b` cross, ordered along `a`.
///
/// A crossing that may lie in a part of the curves the subdivision could not
/// resolve is not reported silently: [`intersect_checked`] says so.
pub fn intersect(a: &Curve, b: &Curve, tolerance: Tolerance) -> Vec<Crossing> {
    intersect_checked(a, b, tolerance).unwrap_or_else(|unresolved| unresolved.crossings)
}

/// Crossings found while some part of the curves could not be resolved: a
/// piece still departs from its chord at the deepest subdivision, so a
/// crossing inside it may be missing from `crossings`.
#[derive(Debug, Clone, PartialEq)]
pub struct Unresolved {
    /// The crossings that were found. Each is verified within the tolerance.
    pub crossings: Vec<Crossing>,
}

/// As [`intersect`], but a result with an unresolved part is an `Err`.
///
/// Each piece that still departs from its chord at the deepest subdivision has
/// been refined from its own midpoint, and every crossing reported is verified
/// within the tolerance. What is not known is whether another crossing lies in
/// such a piece.
pub fn intersect_checked(
    a: &Curve,
    b: &Curve,
    tolerance: Tolerance,
) -> Result<Vec<Crossing>, Unresolved> {
    if a == b || !finite_curve(a) || !finite_curve(b) {
        return Ok(Vec::new());
    }
    let mut unresolved = false;
    let mut crossings: Vec<Crossing> = candidates(a, b, tolerance, &mut unresolved)
        .into_iter()
        .filter_map(|candidate| {
            let t_a = on_curve_parameter(a, candidate.t_a)?;
            let t_b = on_curve_parameter(b, candidate.t_b)?;
            let point_a = a.point_at(t_a);
            let point_b = b.point_at(t_b);
            if distance(point_a, point_b) > effective_linear_tolerance(a, t_a, b, t_b, tolerance.linear()) {
                return None;
            }
            // Preserve an analytic straight-curve point when one is present.
            // Averaging it with a conic's trigonometric evaluation would move
            // exact coordinates such as a tangent's x=0 by half a cosine ULP.
            let point = if a.is_straight() {
                point_a
            } else if b.is_straight() {
                point_b
            } else {
                [
                    0.5 * point_a[0] + 0.5 * point_b[0],
                    0.5 * point_a[1] + 0.5 * point_b[1],
                ]
            };
            finite_point(point).then_some(Crossing { point, t_a, t_b })
        })
        .collect();

    crossings.sort_by(|x, y| x.t_a.partial_cmp(&y.t_a).unwrap_or(std::cmp::Ordering::Equal));
    crossings.dedup_by(|x, y| same_contact(a, b, x, y));
    // A closed curve's start and end are one place, so a contact there is
    // reported at t=0 and at t=1. Those sort to opposite ends, so they are
    // not adjacent: check the whole ordered result. A closed NURBS seam needs
    // its exact endpoint equivalence as well. Position alone never merges a
    // different branch.
    let mut unique = Vec::with_capacity(crossings.len());
    for crossing in crossings {
        if unique.iter().any(|prior| {
            same_contact(a, b, prior, &crossing)
                || same_closed_nurbs_seam_contact(a, b, prior, &crossing)
        }) {
            continue;
        }
        unique.push(crossing);
    }

    // A tangent, or a near-touch inside the tolerance, is a run of candidates
    // along both curves: every one lies within the tolerance of the other
    // curve, and the candidates spread along that run. Consecutive candidates
    // whose curves stay within the tolerance between them are one contact,
    // reported once at the candidate whose source points are nearest.
    let linear = tolerance.linear();
    let mut contacts: Vec<Vec<Crossing>> = Vec::new();
    for crossing in unique {
        let joins_last = contacts
            .last()
            .and_then(|group| group.last())
            .is_some_and(|prior| one_contact(a, b, prior, &crossing, linear));
        match contacts.last_mut() {
            Some(group) if joins_last => group.push(crossing),
            _ => contacts.push(vec![crossing]),
        }
    }
    // A contact that straddles a closed curve's seam sorts to both ends: its
    // candidates near t=0 come first and those near t=1 last. Join the last
    // group to the first when they touch across the seam.
    if contacts.len() > 1 {
        let touch_across_seam = match (
            contacts.last().and_then(|group| group.last()),
            contacts.first().and_then(|group| group.first()),
        ) {
            (Some(last), Some(first)) => one_contact(a, b, last, first, linear),
            _ => false,
        };
        if touch_across_seam {
            if let Some(tail) = contacts.pop() {
                if let Some(head) = contacts.first_mut() {
                    head.splice(0..0, tail);
                }
            }
        }
    }
    let crossings: Vec<Crossing> = contacts
        .into_iter()
        .filter_map(|group| {
            group
                .into_iter()
                .min_by(|x, y| source_gap(a, b, x).total_cmp(&source_gap(a, b, y)))
        })
        .collect();
    if unresolved {
        Err(Unresolved { crossings })
    } else {
        Ok(crossings)
    }
}

/// Distance between the two source curves at a candidate's own parameters.
fn source_gap(a: &Curve, b: &Curve, crossing: &Crossing) -> f64 {
    distance(a.point_at(crossing.t_a), b.point_at(crossing.t_b))
}

/// Whether two candidates belong to one contact: they lie on the same source
/// spans, and the curves stay within `linear` of each other at the midpoint
/// of their source parameters. Two genuine crossings are far apart there.
fn one_contact(a: &Curve, b: &Curve, first: &Crossing, second: &Crossing, requested: f64) -> bool {
    // The same floor the crossing gate applies: candidates closer than the
    // coordinates can resolve are one contact, not two crossings.
    let linear = effective_linear_tolerance(a, first.t_a, b, first.t_b, requested);
    if !same_source_span(a, first.t_a, second.t_a) || !same_source_span(b, first.t_b, second.t_b) {
        return false;
    }
    let mid_a = midpoint_parameter(a, first.t_a, second.t_a);
    let mid_b = midpoint_parameter(b, first.t_b, second.t_b);
    if distance(a.point_at(mid_a), b.point_at(mid_b)) > linear {
        return false;
    }
    // A touch leaves the other curve on one side throughout the run. A
    // crossing puts it on the other side beyond the second candidate, so the
    // two are separate contacts however thin the run between them is. Beyond
    // is the same step again. A step across a seam is not compared.
    let step_a = wrapped_step(a, first.t_a, second.t_a);
    let step_b = wrapped_step(b, first.t_b, second.t_b);
    if step_a != 0.0 || step_b != 0.0 {
        let beyond_a = extend_parameter(a, second.t_a + step_a);
        let beyond_b = extend_parameter(b, second.t_b + step_b);
        if let (Some(inside), Some(outside)) = (
            resolved_side(a, b, mid_a, mid_b),
            resolved_side(a, b, beyond_a, beyond_b),
        ) {
            if inside * outside < 0.0 {
                return false;
            }
        }
    }
    true
}

/// The change from `from` to `to` on `curve`, taking the short way round a
/// closed curve, so a pair either side of the seam steps by a small amount.
fn wrapped_step(curve: &Curve, from: f64, to: f64) -> f64 {
    let step = to - from;
    if curve.is_closed() && step.abs() > 0.5 {
        step - step.signum()
    } else {
        step
    }
}

/// `t` on `curve`, held to its ends for a bounded curve and left alone for a
/// closed one, whose parameter wraps.
fn extend_parameter(curve: &Curve, t: f64) -> f64 {
    if curve.is_closed() || curve.extent() != Extent::Bounded {
        t
    } else {
        t.clamp(0.0, 1.0)
    }
}

/// Which side of `a`'s direction of travel `b` lies on at a pair of
/// parameters, as the sign of the cross product, or `None` when the side is at
/// the rounding of the coordinates. Such a pair is touching, not on a side.
fn resolved_side(a: &Curve, b: &Curve, t_a: f64, t_b: f64) -> Option<f64> {
    let direction = source_derivative(a, t_a)?;
    let (p, q) = (a.point_at(t_a), b.point_at(t_b));
    let offset = [q[0] - p[0], q[1] - p[1]];
    let side = cross(direction, offset);
    let scale = p[0].abs().max(p[1].abs()).max(1.0);
    let floor = 64.0 * f64::EPSILON * scale * direction[0].hypot(direction[1]);
    (side.is_finite() && side.abs() > floor).then_some(side)
}

/// The parameter halfway between two parameters of one curve, taking the
/// short way round a closed curve.
fn midpoint_parameter(curve: &Curve, first: f64, second: f64) -> f64 {
    if curve.is_closed() && (first - second).abs() > 0.5 {
        ((first + second + 1.0) * 0.5).rem_euclid(1.0)
    } else {
        (first + second) * 0.5
    }
}

/// Whether two candidates are one contact: the same source parameters, up to
/// the closed-curve seam, on the same source spans, at the same position.
fn same_contact(a: &Curve, b: &Curve, first: &Crossing, second: &Crossing) -> bool {
    same_parameter(a, first.t_a, second.t_a)
        && same_parameter(b, first.t_b, second.t_b)
        && same_source_span(a, first.t_a, second.t_a)
        && same_source_span(b, first.t_b, second.t_b)
        && same_position(a, b, first, second)
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

fn finite_point(point: [f64; 2]) -> bool {
    point.into_iter().all(f64::is_finite)
}

fn same_position(a: &Curve, b: &Curve, x: &Crossing, y: &Crossing) -> bool {
    let resolution = |curve: &Curve, parameter: f64, point: [f64; 2]| {
        let speed = source_derivative(curve, parameter)
            .map(|step| step[0].hypot(step[1]))
            .unwrap_or(f64::INFINITY);
        // Account for accumulated refinement rounding in source parameter
        // units. Use the actual ULP at t, including very small ray/XLINE t.
        // The better-conditioned curve limits the position merge below.
        256.0 * parameter_ulp(parameter) * speed
            + 4.0 * parameter_ulp(point[0]).max(parameter_ulp(point[1]))
    };
    let first = resolution(a, x.t_a, x.point).max(resolution(a, y.t_a, y.point));
    let second = resolution(b, x.t_b, x.point).max(resolution(b, y.t_b, y.point));
    let limit = first.min(second);
    limit.is_finite() && distance(x.point, y.point) <= limit
}

fn same_source_span(curve: &Curve, a: f64, b: f64) -> bool {
    let Curve::Nurbs(spline) = curve else {
        return true;
    };
    let (start, end) = spline.domain();
    let span_at = |parameter: f64| {
        spline.knots().windows(2).enumerate().find_map(|(index, pair)| {
            if pair[0] < start || pair[1] > end || pair[0] == pair[1] {
                return None;
            }
            let from = (pair[0] - start) / (end - start);
            let to = (pair[1] - start) / (end - start);
            (parameter >= from && (parameter < to || parameter == 1.0 && to == 1.0))
                .then_some(index)
        })
    };
    match (span_at(a), span_at(b)) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

fn exact_closed_nurbs_seam(curve: &Curve) -> bool {
    let Curve::Nurbs(spline) = curve else {
        return false;
    };
    let start = spline.point_at(0.0);
    let end = spline.point_at(1.0);
    finite_point(start) && finite_point(end) && start == end
}

fn opposite_curve_parameter_matches(curve: &Curve, a: f64, b: f64) -> bool {
    (same_parameter(curve, a, b) && same_source_span(curve, a, b))
        || (exact_closed_nurbs_seam(curve)
            && ((a == 0.0 && b == 1.0) || (a == 1.0 && b == 0.0)))
}

fn same_closed_nurbs_seam_contact(
    a: &Curve,
    b: &Curve,
    first: &Crossing,
    second: &Crossing,
) -> bool {
    let seam_alias = |curve: &Curve, left: f64, right: f64| {
        exact_closed_nurbs_seam(curve)
            && ((left == 0.0 && right == 1.0) || (left == 1.0 && right == 0.0))
    };
    ((seam_alias(a, first.t_a, second.t_a)
        && opposite_curve_parameter_matches(b, first.t_b, second.t_b))
        || (seam_alias(b, first.t_b, second.t_b)
            && opposite_curve_parameter_matches(a, first.t_a, second.t_a)))
        && same_position(a, b, first, second)
}

fn finite_curve(curve: &Curve) -> bool {
    match curve {
        Curve::Line(line) => finite_point(line.start) && finite_point(line.end),
        Curve::Circle(circle) => {
            finite_point(circle.centre) && circle.radius.is_finite() && circle.radius > 0.0
        }
        Curve::Arc(arc) => {
            finite_point(arc.centre)
                && arc.radius.is_finite()
                && arc.radius > 0.0
                && arc.start_angle.is_finite()
                && arc.end_angle.is_finite()
                && arc.sweep().is_finite()
        }
        Curve::Ellipse(arc) => {
            // The closed forms treat the major axis as a unit frame, as the
            // parameter query does, so an axis of any other length is refused.
            finite_point(arc.ellipse.centre)
                && finite_point(arc.ellipse.major_axis)
                && (arc.ellipse.major_axis[0].hypot(arc.ellipse.major_axis[1]) - 1.0).abs()
                    <= f64::EPSILON * 128.0
                && arc.ellipse.major_radius.is_finite()
                && arc.ellipse.major_radius > 0.0
                && arc.ellipse.minor_radius.is_finite()
                && arc.ellipse.minor_radius > 0.0
                && arc.start_parameter.is_finite()
                && arc.end_parameter.is_finite()
                && arc.sweep().is_finite()
        }
        Curve::Polyline(polyline) => polyline.vertices.iter().all(|vertex| {
            finite_point(vertex.position) && vertex.bulge.is_finite()
        }),
        Curve::Nurbs(curve) => {
            curve
                .control_points()
                .iter()
                .all(|point| finite_point(*point))
                && curve.knots().iter().all(|value| value.is_finite())
                && curve.knots().windows(2).all(|pair| pair[0] <= pair[1])
                && curve.weights().iter().all(|weight| weight.is_finite() && *weight > 0.0)
                && curve.degree() > 0
                && curve.control_points().len() > curve.degree()
                && curve.knots().len() == curve.control_points().len() + curve.degree() + 1
                && curve.domain().0 < curve.domain().1
        }
        Curve::Ray(ray) => {
            finite_point(ray.origin)
                && finite_point(ray.direction)
                && (ray.direction[0] != 0.0 || ray.direction[1] != 0.0)
        }
        Curve::XLine(line) => {
            finite_point(line.base)
                && finite_point(line.direction)
                && (line.direction[0] != 0.0 || line.direction[1] != 0.0)
        }
    }
}

/// The parameter at a source curve when the intersection solver already
/// knows its branch. No inverse/coarse nearest scan is needed here.
fn on_curve_parameter(curve: &Curve, t: f64) -> Option<f64> {
    if !t.is_finite() {
        return None;
    }
    // A parameter outside the curve's extent means the crossing is on its
    // extension, not on it. A ray is the case a plain "bounded or not" would
    // get wrong: it has to reject what lies behind its origin while accepting
    // anything ahead.
    if !curve.is_closed() && !curve.extent().holds(t) {
        return None;
    }
    let t = match curve.extent() {
        Extent::Bounded => t.clamp(0.0, 1.0),
        _ => t,
    };
    finite_point(curve.point_at(t)).then_some(t)
}

fn parameter_distance(curve: &Curve, a: f64, b: f64) -> f64 {
    let distance = (a - b).abs();
    if curve.is_closed() && distance.is_finite() {
        distance.min((1.0 - distance).abs())
    } else {
        distance
    }
}

fn same_parameter(curve: &Curve, a: f64, b: f64) -> bool {
    let resolution = PARAMETER_DEDUP_ULPS
        * f64::EPSILON
        * a.abs().max(b.abs()).max(1.0);
    parameter_distance(curve, a, b) <= resolution
}

fn parameter_ulp(parameter: f64) -> f64 {
    let magnitude = parameter.abs();
    if magnitude == 0.0 {
        return f64::from_bits(1);
    }
    let bits = magnitude.to_bits();
    if bits == f64::MAX.to_bits() {
        magnitude - f64::from_bits(bits - 1)
    } else {
        f64::from_bits(bits + 1) - magnitude
    }
}

fn coordinate_scale(curve: &Curve) -> f64 {
    let mut scale: f64 = 0.0;
    let mut include = |value: f64| scale = scale.max(value.abs());
    match curve {
        Curve::Line(line) => {
            for value in line.start.into_iter().chain(line.end) {
                include(value);
            }
        }
        Curve::Circle(circle) => {
            for value in circle.centre.into_iter().chain([circle.radius]) {
                include(value);
            }
        }
        Curve::Arc(arc) => {
            for value in arc.centre.into_iter().chain([arc.radius]) {
                include(value);
            }
        }
        Curve::Ellipse(arc) => {
            for value in arc
                .ellipse
                .centre
                .into_iter()
                .chain([arc.ellipse.major_radius, arc.ellipse.minor_radius])
            {
                include(value);
            }
        }
        Curve::Polyline(polyline) => {
            for value in polyline.vertices.iter().flat_map(|vertex| vertex.position) {
                include(value);
            }
        }
        Curve::Nurbs(curve) => {
            for value in curve.control_points().iter().flatten() {
                include(*value);
            }
        }
        Curve::Ray(ray) => {
            for value in ray.origin.into_iter().chain(ray.direction) {
                include(value);
            }
        }
        Curve::XLine(line) => {
            for value in line.base.into_iter().chain(line.direction) {
                include(value);
            }
        }
    }
    scale
}

fn source_derivative(curve: &Curve, parameter: f64) -> Option<[f64; 2]> {
    let derivative = match curve {
        Curve::Line(line) => line.direction(),
        Curve::Circle(circle) => {
            let angle = parameter * std::f64::consts::TAU;
            [
                -circle.radius * std::f64::consts::TAU * angle.sin(),
                circle.radius * std::f64::consts::TAU * angle.cos(),
            ]
        }
        Curve::Arc(arc) => {
            let angle = super::angle::normalize_angle(arc.start_angle) + parameter * arc.sweep();
            [
                -arc.radius * arc.sweep() * angle.sin(),
                arc.radius * arc.sweep() * angle.cos(),
            ]
        }
        Curve::Ellipse(arc) => {
            let angle = arc.start_parameter + parameter * arc.sweep();
            let (sin, cos) = angle.sin_cos();
            let [nx, ny] = arc.ellipse.major_axis;
            let [mx, my] = [-ny, nx];
            [
                arc.sweep()
                    * (-arc.ellipse.major_radius * sin * nx
                        + arc.ellipse.minor_radius * cos * mx),
                arc.sweep()
                    * (-arc.ellipse.major_radius * sin * ny
                        + arc.ellipse.minor_radius * cos * my),
            ]
        }
        Curve::Polyline(polyline) => {
            let count = if polyline.vertices.len() < 2 {
                0
            } else if polyline.closed {
                polyline.vertices.len()
            } else {
                polyline.vertices.len() - 1
            };
            if count == 0 {
                return None;
            }
            let scaled = parameter.clamp(0.0, 1.0) * count as f64;
            let index = (scaled.floor() as usize).min(count - 1);
            let start = polyline.vertices[index].position;
            let end = polyline.vertices[(index + 1) % polyline.vertices.len()].position;
            if let Some(arc) = polyline.segment_arc(index) {
                let local = (scaled - index as f64).clamp(0.0, 1.0);
                let angle = arc.start_angle + arc.sweep * local;
                [
                    -arc.radius * arc.sweep * (angle.sin()) * count as f64,
                    arc.radius * arc.sweep * angle.cos() * count as f64,
                ]
            } else {
                [
                    (end[0] - start[0]) * count as f64,
                    (end[1] - start[1]) * count as f64,
                ]
            }
        }
        Curve::Nurbs(curve) => curve.derivative_at(parameter),
        Curve::Ray(ray) => ray.direction,
        Curve::XLine(line) => line.direction,
    };
    finite_point(derivative).then_some(derivative)
}

fn representable_pair_tolerance(a: &Curve, t_a: f64, b: &Curve, t_b: f64) -> f64 {
    let coordinate_scale = coordinate_scale(a).max(coordinate_scale(b));
    let coordinate_resolution = PARAMETER_DEDUP_ULPS * f64::EPSILON * coordinate_scale;
    let parameter_a_resolution = PARAMETER_DEDUP_ULPS * parameter_ulp(t_a);
    let parameter_b_resolution = PARAMETER_DEDUP_ULPS * parameter_ulp(t_b);
    let speed_a = source_derivative(a, t_a).map(|d| d[0].hypot(d[1])).unwrap_or(0.0);
    let speed_b = source_derivative(b, t_b).map(|d| d[0].hypot(d[1])).unwrap_or(0.0);
    let parameter_resolution = speed_a * parameter_a_resolution + speed_b * parameter_b_resolution;
    let resolution = coordinate_resolution + parameter_resolution;
    if resolution.is_finite() {
        resolution.max(f64::from_bits(1))
    } else {
        f64::INFINITY
    }
}

fn effective_linear_tolerance(
    a: &Curve,
    t_a: f64,
    b: &Curve,
    t_b: f64,
    requested: f64,
) -> f64 {
    requested.max(representable_pair_tolerance(a, t_a, b, t_b))
}

/// Whether two bounded segments, `p + s d` and `q + s e` for `s` in `0..=1`,
/// lie within `linear` of each other over an overlap longer than `linear`.
///
/// Because the separation between two lines is linear along their overlap, it
/// is within the tolerance throughout when it is within it at both ends.
fn coincident_segments(
    p: [f64; 2],
    d: [f64; 2],
    q: [f64; 2],
    e: [f64; 2],
    linear: f64,
) -> bool {
    let length_a = d[0].hypot(d[1]);
    let length_b = e[0].hypot(e[1]);
    if !(length_a.is_finite() && length_a > 0.0 && length_b.is_finite() && length_b > 0.0) {
        return false;
    }
    let unit_a = [d[0] / length_a, d[1] / length_a];
    // Position of a point along the first segment, in length units from p.
    let along = |point: [f64; 2]| (point[0] - p[0]) * unit_a[0] + (point[1] - p[1]) * unit_a[1];
    let end_b = [q[0] + e[0], q[1] + e[1]];
    let (along_q, along_end) = (along(q), along(end_b));
    let low = along_q.min(along_end).max(0.0);
    let high = along_q.max(along_end).min(length_a);
    if !(high - low > linear) {
        return false;
    }
    let separation = |s: f64| {
        let point = [p[0] + s * unit_a[0], p[1] + s * unit_a[1]];
        cross([point[0] - q[0], point[1] - q[1]], e).abs() / length_b
    };
    separation(low) <= linear && separation(high) <= linear
}

/// Source parameter on an ellipse arc for a parameter from its parent ellipse.
/// A parameter in the gap outside the arc reports the nearer endpoint, as
/// `angle::arc_parameter` does for circular arcs: a root a few ulps before the
/// start is the start, not the far end. The distance gate then rejects any
/// point that is not actually near that endpoint.
fn ellipse_arc_parameter(arc: &super::curve::EllipseArc, ellipse_t: f64) -> f64 {
    let sweep = arc.sweep();
    let travelled = (ellipse_t - arc.start_parameter).rem_euclid(std::f64::consts::TAU);
    if travelled <= sweep {
        travelled / sweep
    } else if travelled - sweep <= (std::f64::consts::TAU - sweep) * 0.5 {
        1.0
    } else {
        0.0
    }
}

fn swapped(candidate: Candidate) -> Candidate {
    Candidate {
        t_a: candidate.t_b,
        t_b: candidate.t_a,
    }
}

/// Candidate source parameters: closed forms stay exact, while numerical
/// branches carry their source intervals through refinement.
fn candidates(a: &Curve, b: &Curve, tolerance: Tolerance, unresolved: &mut bool) -> Vec<Candidate> {
    use Curve::{Arc, Circle, Ellipse, Polyline};

    // Segments, rays and infinite lines share every closed form below: they
    // differ only in how far their parameter is allowed to run, which the
    // containment test settles afterwards.
    let round = |c: &Curve| matches!(c, Circle(_) | Arc(_));

    match (a, b) {
        _ if a.is_straight() && b.is_straight() => {
            let (p, d) = a.as_ray().expect("straight");
            let (q, e) = b.as_ray().expect("straight");
            // Segments that agree within the tolerance over their overlap are
            // one continuum of contacts, not a crossing.
            if matches!((a, b), (Curve::Line(_), Curve::Line(_)))
                && coincident_segments(p, d, q, e, tolerance.linear())
            {
                return Vec::new();
            }
            line_line(p, d, q, e)
                .map(|(t_a, t_b)| vec![Candidate { t_a, t_b }])
                .unwrap_or_default()
        }

        _ if a.is_straight() && round(b) => {
            let (p, d) = a.as_ray().expect("straight");
            let (centre, radius) = circle_of(b);
            line_circle_with_tolerance(p, d, centre, radius, tolerance.linear())
                .into_iter()
                .map(|t_a| {
                    let point = [p[0] + t_a * d[0], p[1] + t_a * d[1]];
                    Candidate {
                        t_a,
                        t_b: b.parameter_at(point),
                    }
                })
                .collect()
        }
        _ if round(a) && b.is_straight() => candidates(b, a, tolerance, unresolved)
            .into_iter()
            .map(swapped)
            .collect(),

        (_, Ellipse(arc)) if a.is_straight() => {
            let (p, d) = a.as_ray().expect("straight");
            line_ellipse_with_tolerance(p, d, &arc.ellipse, tolerance.linear())
                .into_iter()
                .map(|(t_a, ellipse_t)| Candidate {
                    t_a,
                    t_b: ellipse_arc_parameter(arc, ellipse_t),
                })
                .collect()
        }
        (Ellipse(_), _) if b.is_straight() => candidates(b, a, tolerance, unresolved)
            .into_iter()
            .map(swapped)
            .collect(),

        _ if round(a) && round(b) => {
            let (c1, r1) = circle_of(a);
            let (c2, r2) = circle_of(b);
            circle_circle_points_with_tolerance(c1, r1, c2, r2, tolerance.linear())
                .into_iter()
                .map(|point| Candidate {
                    t_a: a.parameter_at(point),
                    t_b: b.parameter_at(point),
                })
                .collect()
        }

        (Ellipse(arc), _) if round(b) => {
            let (centre, radius) = circle_of(b);
            ellipse_circle_with_tolerance(&arc.ellipse, centre, radius, tolerance.linear())
                .into_iter()
                .map(|(_, ellipse_t)| {
                    let point = arc.ellipse.point_at(ellipse_t);
                    Candidate {
                        t_a: ellipse_arc_parameter(arc, ellipse_t),
                        t_b: b.parameter_at(point),
                    }
                })
                .collect()
        }
        (_, Ellipse(_)) if round(a) => candidates(b, a, tolerance, unresolved)
            .into_iter()
            .map(swapped)
            .collect(),

        // A polyline is lines and arcs, all of which are answered exactly
        // above. Take it apart rather than approximating it whole.
        (Polyline(polyline), _) => {
            let segments = a.segments();
            let count = segments.len();
            if count == 0 {
                return Vec::new();
            }
            segments
                .iter()
                .enumerate()
                .flat_map(|(index, piece)| {
                    candidates(piece, b, tolerance, unresolved)
                        .into_iter()
                        .filter_map(move |mut candidate| {
                            if !piece.extent().holds(candidate.t_a) {
                                return None;
                            }
                            let local = candidate.t_a.clamp(0.0, 1.0);
                            // `Curve::segments` writes a clockwise bulge as a
                            // counter-clockwise arc with its endpoints swapped.
                            // Restore the polyline's original traversal before
                            // mapping the segment parameter into the whole path.
                            let local = if polyline
                                .segment_arc(index)
                                .is_some_and(|arc| arc.sweep < 0.0)
                            {
                                1.0 - local
                            } else {
                                local
                            };
                            candidate.t_a = (index as f64 + local) / count as f64;
                            Some(candidate)
                        })
                })
                .collect()
        }
        (_, Polyline(_)) => candidates(b, a, tolerance, unresolved)
            .into_iter()
            .map(swapped)
            .collect(),

        // An ellipse or a NURBS curve against something else curved. No closed
        // form worth having, so subdivide down to straightness and refine.
        _ => subdivided(a, b, tolerance, unresolved),
    }
}

/// The circle a circle or arc lies on.
fn circle_of(curve: &Curve) -> ([f64; 2], f64) {
    match curve {
        Curve::Circle(circle) => (circle.centre, circle.radius),
        Curve::Arc(arc) => (arc.centre, arc.radius),
        _ => unreachable!("circle_of is only called for circles and arcs"),
    }
}

/// A parameter interval on a source curve and a conservative box containing
/// every point in that interval.
struct Piece {
    from: f64,
    to: f64,
    start: [f64; 2],
    end: [f64; 2],
    low: [f64; 2],
    high: [f64; 2],
    /// Upper bound on the source curve's distance from its endpoint chord.
    flatness: f64,
    /// The unpadded extent of the source piece.
    size: f64,
    /// The smallest extent a spline piece can be resolved to at these
    /// coordinates, or zero for an analytic curve.
    resolution: f64,
}

impl Piece {
    fn of(curve: &Curve, from: f64, to: f64) -> Option<Self> {
        let start = curve.point_at(from);
        let end = curve.point_at(to);
        if !finite_point(start) || !finite_point(end) {
            return None;
        }
        let (mut low, mut high) = source_bounds(curve, from, to)?;
        include_point(&mut low, &mut high, start);
        include_point(&mut low, &mut high, end);
        let size = (high[0] - low[0]).max(high[1] - low[1]);
        let coordinate_scale = low[0]
            .abs()
            .max(low[1].abs())
            .max(high[0].abs())
            .max(high[1].abs());
        let padding = 16.0 * f64::EPSILON * coordinate_scale;
        low = [low[0] - padding, low[1] - padding];
        high = [high[0] + padding, high[1] + padding];
        if !finite_point(low) || !finite_point(high) {
            return None;
        }
        let flatness = source_flatness(curve, from, to, start, end, low, high);
        let resolution = if matches!(curve, Curve::Nurbs(_)) {
            rounding_floor(low, high)
        } else {
            0.0
        };
        Some(Self {
            from,
            to,
            start,
            end,
            low,
            high,
            flatness,
            size,
            resolution,
        })
    }

    fn overlaps(&self, other: &Self, tolerance: f64) -> bool {
        self.low[0] <= other.high[0] + tolerance
            && other.low[0] <= self.high[0] + tolerance
            && self.low[1] <= other.high[1] + tolerance
            && other.low[1] <= self.high[1] + tolerance
    }

    fn middle(&self) -> f64 {
        self.from + (self.to - self.from) * 0.5
    }

    fn can_split(&self) -> bool {
        let middle = self.middle();
        middle > self.from && middle < self.to
    }

    /// Whether splitting still makes the piece smaller than its coordinates can
    /// resolve. The padded box of a smaller piece holds its neighbours too, so
    /// splitting it further only multiplies pieces that cannot be told apart.
    fn can_refine(&self) -> bool {
        self.can_split() && self.size > self.resolution
    }
}

fn include_point(low: &mut [f64; 2], high: &mut [f64; 2], point: [f64; 2]) {
    low[0] = low[0].min(point[0]);
    low[1] = low[1].min(point[1]);
    high[0] = high[0].max(point[0]);
    high[1] = high[1].max(point[1]);
}

fn point_segment_distance(point: [f64; 2], start: [f64; 2], end: [f64; 2]) -> f64 {
    let direction = [end[0] - start[0], end[1] - start[1]];
    if !finite_point(direction) {
        return f64::INFINITY;
    }
    let length = direction[0].hypot(direction[1]);
    if length == 0.0 {
        return distance(point, start);
    }
    if !length.is_finite() {
        return f64::INFINITY;
    }
    let unit = [direction[0] / length, direction[1] / length];
    let offset = [point[0] - start[0], point[1] - start[1]];
    if !finite_point(offset) {
        return f64::INFINITY;
    }
    let along = offset[0] * unit[0] + offset[1] * unit[1];
    if !along.is_finite() {
        return f64::INFINITY;
    }
    let along = along.clamp(0.0, length);
    distance(
        point,
        [start[0] + along * unit[0], start[1] + along * unit[1]],
    )
}

fn source_flatness(
    curve: &Curve,
    from: f64,
    to: f64,
    start: [f64; 2],
    end: [f64; 2],
    low: [f64; 2],
    high: [f64; 2],
) -> f64 {
    let span = to - from;
    match curve {
        Curve::Line(_) => 0.0,
        Curve::Circle(circle) => {
            circle.radius * (std::f64::consts::TAU * span).powi(2) / 8.0
        }
        Curve::Arc(arc) => arc.radius * (arc.sweep() * span).powi(2) / 8.0,
        Curve::Ellipse(arc) => {
            let axis_length = arc.ellipse.major_axis[0].hypot(arc.ellipse.major_axis[1]);
            arc.ellipse.major_radius.max(arc.ellipse.minor_radius)
                * axis_length
                * (arc.sweep() * span).powi(2)
                / 8.0
        }
        Curve::Nurbs(nurbs) => nurbs
            .flatness_bound_on_interval(from, to, start, end)
            .unwrap_or_else(|| aabb_flatness(low, high, start, end))
            .max(rounding_floor(low, high)),
        _ => aabb_flatness(low, high, start, end),
    }
}

/// The smallest deviation a spline's control polygon can be measured to at
/// these coordinates. Below it the computed control points are rounding noise,
/// so a spline piece is never judged flat at a tolerance this fine. It is the
/// same resolution the crossing gate uses for a pair of points.
fn rounding_floor(low: [f64; 2], high: [f64; 2]) -> f64 {
    let scale = low[0].abs().max(low[1].abs()).max(high[0].abs()).max(high[1].abs());
    PARAMETER_DEDUP_ULPS * f64::EPSILON * scale
}

fn aabb_flatness(
    low: [f64; 2],
    high: [f64; 2],
    start: [f64; 2],
    end: [f64; 2],
) -> f64 {
    [
        low,
        [low[0], high[1]],
        [high[0], low[1]],
        high,
    ]
    .into_iter()
    .map(|point| point_segment_distance(point, start, end))
    .fold(0.0, f64::max)
}

fn source_bounds(curve: &Curve, from: f64, to: f64) -> Option<([f64; 2], [f64; 2])> {
    let start = curve.point_at(from);
    let end = curve.point_at(to);
    if !finite_point(start) || !finite_point(end) {
        return None;
    }
    let mut low = [start[0].min(end[0]), start[1].min(end[1])];
    let mut high = [start[0].max(end[0]), start[1].max(end[1])];
    match curve {
        Curve::Circle(_) => include_periodic_extrema(
            curve,
            from,
            to,
            from * std::f64::consts::TAU,
            std::f64::consts::TAU,
            &[0.0, std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2],
            &mut low,
            &mut high,
        ),
        Curve::Arc(arc) => include_periodic_extrema(
            curve,
            from,
            to,
            arc.start_angle + from * arc.sweep(),
            arc.sweep(),
            &[0.0, std::f64::consts::FRAC_PI_2, std::f64::consts::PI, 3.0 * std::f64::consts::FRAC_PI_2],
            &mut low,
            &mut high,
        ),
        Curve::Ellipse(arc) => {
            let ellipse = &arc.ellipse;
            let x_extremum = (-ellipse.minor_radius * ellipse.major_axis[1])
                .atan2(ellipse.major_radius * ellipse.major_axis[0]);
            let y_extremum = (ellipse.minor_radius * ellipse.major_axis[0])
                .atan2(ellipse.major_radius * ellipse.major_axis[1]);
            include_periodic_extrema(
                curve,
                from,
                to,
                arc.start_parameter + from * arc.sweep(),
                arc.sweep(),
                &[
                    x_extremum,
                    x_extremum + std::f64::consts::PI,
                    y_extremum,
                    y_extremum + std::f64::consts::PI,
                ],
                &mut low,
                &mut high,
            );
        }
        Curve::Nurbs(nurbs) => {
            let (hull_low, hull_high) = nurbs.control_hull_on_interval(from, to)?;
            if !finite_point(hull_low) || !finite_point(hull_high) {
                return None;
            }
            low = [low[0].min(hull_low[0]), low[1].min(hull_low[1])];
            high = [high[0].max(hull_high[0]), high[1].max(hull_high[1])];
        }
        _ => {}
    }
    (finite_point(low) && finite_point(high)).then_some((low, high))
}

fn include_periodic_extrema(
    curve: &Curve,
    from: f64,
    to: f64,
    angle_at_from: f64,
    angle_per_parameter: f64,
    extrema: &[f64],
    low: &mut [f64; 2],
    high: &mut [f64; 2],
) {
    if !angle_at_from.is_finite() || !angle_per_parameter.is_finite() || angle_per_parameter <= 0.0 {
        return;
    }
    let angular_span = (to - from) * angle_per_parameter;
    let angular_slack = 16.0 * f64::EPSILON * angular_span.abs().max(1.0);
    for &angle in extrema {
        if !angle.is_finite() {
            continue;
        }
        let travelled = (angle - angle_at_from).rem_euclid(std::f64::consts::TAU);
        if travelled <= angular_span + angular_slack {
            let parameter = (from + travelled / angle_per_parameter).clamp(from, to);
            let point = curve.point_at(parameter);
            if finite_point(point) {
                include_point(low, high, point);
            }
        }
    }
}

/// NURBS intervals start at every active source knot; ordinary curves have one
/// initial interval and exact interval bounds are supplied by `source_bounds`.
fn initial_ranges(curve: &Curve) -> Vec<[f64; 2]> {
    let Curve::Nurbs(nurbs) = curve else {
        return vec![[0.0, 1.0]];
    };
    let (start, end) = nurbs.domain();
    let span = end - start;
    if !span.is_finite() || span <= 0.0 {
        return Vec::new();
    }
    let knots = nurbs.knots();
    let mut ranges = Vec::new();
    for index in nurbs.degree()..nurbs.control_points().len() {
        if knots[index + 1] <= knots[index] {
            continue;
        }
        let from = ((knots[index] - start) / span).clamp(0.0, 1.0);
        let to = ((knots[index + 1] - start) / span).clamp(0.0, 1.0);
        if to > from {
            ranges.push([from, to]);
        }
    }
    ranges
}

/// Subdivision never cuts a straight source curve. It starts each spline at
/// its nonempty knot spans and uses conservative boxes before any chord solve.
fn subdivided(a: &Curve, b: &Curve, tolerance: Tolerance, unresolved: &mut bool) -> Vec<Candidate> {
    let mut out = Vec::new();
    if a.is_straight() {
        for [from, to] in initial_ranges(b) {
            let Some(piece) = Piece::of(b, from, to) else {
                continue;
            };
            against_straight(a, b, &piece, tolerance, 0, &mut out, unresolved);
        }
    } else if b.is_straight() {
        for [from, to] in initial_ranges(a) {
            let Some(piece) = Piece::of(a, from, to) else {
                continue;
            };
            let mut local = Vec::new();
            against_straight(b, a, &piece, tolerance, 0, &mut local, unresolved);
            out.extend(local.into_iter().map(swapped));
        }
    } else {
        for [from_a, to_a] in initial_ranges(a) {
            let Some(piece_a) = Piece::of(a, from_a, to_a) else {
                continue;
            };
            for [from_b, to_b] in initial_ranges(b) {
                let Some(piece_b) = Piece::of(b, from_b, to_b) else {
                    continue;
                };
                descend(a, &piece_a, b, &piece_b, tolerance, 0, &mut out, unresolved);
            }
        }
    }
    out
}

/// Subdivides the source curve, keeping the line/ray/XLINE parameter exact.
fn against_straight(
    straight: &Curve,
    curve: &Curve,
    piece: &Piece,
    tolerance: Tolerance,
    depth: usize,
    out: &mut Vec<Candidate>,
    unresolved: &mut bool,
) {
    let Some((origin, direction)) = straight.as_ray() else {
        return;
    };
    let direction_length = direction[0].hypot(direction[1]);
    if direction_length == 0.0 || !direction_length.is_finite() {
        return;
    }
    let corners = [
        piece.low,
        [piece.low[0], piece.high[1]],
        [piece.high[0], piece.low[1]],
        piece.high,
    ];
    let signed_distance = |point: [f64; 2]| {
        let dx = point[0] - origin[0];
        let dy = point[1] - origin[1];
        (direction[0] * dy - direction[1] * dx) / direction_length
    };
    let sides: Vec<f64> = corners.into_iter().map(signed_distance).collect();
    // Flat to the coordinates' resolution: exactly straight for an analytic
    // curve, and a spline whose control polygon rounds onto its chord.
    if piece.flatness <= piece.resolution
        && signed_distance(piece.start) == 0.0
        && signed_distance(piece.end) == 0.0
    {
        // Coincident linear supports have a continuum of contacts, matching
        // the discrete line/line API. Do not turn a midpoint seed into a hit.
        return;
    }
    let tol = tolerance.linear();
    if sides.iter().all(|side| *side > tol) || sides.iter().all(|side| *side < -tol) {
        return;
    }

    let chord = [piece.end[0] - piece.start[0], piece.end[1] - piece.start[1]];
    if let Some((t_straight, local_curve)) = line_line(origin, direction, piece.start, chord) {
        if (-1e-9..=1.0 + 1e-9).contains(&local_curve) {
            let guess_curve = piece.from + local_curve.clamp(0.0, 1.0) * (piece.to - piece.from);
            if let Some(candidate) = refine(
                straight,
                curve,
                t_straight,
                None,
                guess_curve,
                Some([piece.from, piece.to]),
            ) {
                out.push(candidate);
            }
        }
    }

    // A tangent can touch the source curve while its chord misses the line.
    // A local source projection is a second seed, verified by the same pair
    // tolerance as a transverse chord crossing.
    let guess_curve = piece.middle();
    if let Some(point) = finite_point(curve.point_at(guess_curve)).then(|| curve.point_at(guess_curve)) {
        if let Some(guess_straight) = straight_parameter(straight, point) {
            if let Some(candidate) = refine(
                straight,
                curve,
                guess_straight,
                None,
                guess_curve,
                Some([piece.from, piece.to]),
            ) {
                out.push(candidate);
            }
        }
    }

    if piece.flatness <= tol {
        return;
    }
    if depth >= MAX_DEPTH || !piece.can_refine() {
        // Still off its chord where it cannot be split. Its midpoint was
        // refined above, but a crossing elsewhere in it may be missing, so the
        // caller is told.
        *unresolved = true;
        return;
    }
    let middle = piece.middle();
    for (from, to) in [(piece.from, middle), (middle, piece.to)] {
        if let Some(half) = Piece::of(curve, from, to) {
            against_straight(straight, curve, &half, tolerance, depth + 1, out, unresolved);
        }
    }
}

fn descend(
    a: &Curve,
    piece_a: &Piece,
    b: &Curve,
    piece_b: &Piece,
    tolerance: Tolerance,
    depth: usize,
    out: &mut Vec<Candidate>,
    unresolved: &mut bool,
) {
    let limit = tolerance.linear();
    if !piece_a.overlaps(piece_b, limit) {
        return;
    }

    let chord_a = [piece_a.end[0] - piece_a.start[0], piece_a.end[1] - piece_a.start[1]];
    let chord_b = [piece_b.end[0] - piece_b.start[0], piece_b.end[1] - piece_b.start[1]];
    if let Some((local_a, local_b)) = line_line(piece_a.start, chord_a, piece_b.start, chord_b) {
        if (-1e-9..=1.0 + 1e-9).contains(&local_a)
            && (-1e-9..=1.0 + 1e-9).contains(&local_b)
        {
            let guess_a = piece_a.from + local_a.clamp(0.0, 1.0) * (piece_a.to - piece_a.from);
            let guess_b = piece_b.from + local_b.clamp(0.0, 1.0) * (piece_b.to - piece_b.from);
            if let Some(candidate) = refine(
                a,
                b,
                guess_a,
                Some([piece_a.from, piece_a.to]),
                guess_b,
                Some([piece_b.from, piece_b.to]),
            ) {
                out.push(candidate);
            }
        }
    }

    // Try a pair of local source projections too. This preserves a true touch
    // when the endpoint chords miss or are numerically parallel.
    if let Some(candidate) = refine(
        a,
        b,
        piece_a.middle(),
        Some([piece_a.from, piece_a.to]),
        piece_b.middle(),
        Some([piece_b.from, piece_b.to]),
    ) {
        out.push(candidate);
    }

    if piece_a.flatness <= limit && piece_b.flatness <= limit {
        return;
    }
    let can_split_a = piece_a.can_refine();
    let can_split_b = piece_b.can_refine();
    if depth >= MAX_DEPTH || (!can_split_a && !can_split_b) {
        // Still off their chords where neither can be split. Their midpoints
        // were refined above, but a crossing elsewhere in them may be missing,
        // so the caller is told.
        *unresolved = true;
        return;
    }

    if can_split_a && (!can_split_b || piece_a.flatness >= piece_b.flatness) {
        let middle = piece_a.middle();
        for (from, to) in [(piece_a.from, middle), (middle, piece_a.to)] {
            if let Some(half) = Piece::of(a, from, to) {
                descend(a, &half, b, piece_b, tolerance, depth + 1, out, unresolved);
            }
        }
    } else {
        let middle = piece_b.middle();
        for (from, to) in [(piece_b.from, middle), (middle, piece_b.to)] {
            if let Some(half) = Piece::of(b, from, to) {
                descend(a, piece_a, b, &half, tolerance, depth + 1, out, unresolved);
            }
        }
    }
}

/// Refines source parameters within the boxes that produced the candidate.
/// Bounded closest-point searches cannot jump to a different NURBS branch.
fn refine(
    a: &Curve,
    b: &Curve,
    guess_a: f64,
    range_a: Option<[f64; 2]>,
    guess_b: f64,
    range_b: Option<[f64; 2]>,
) -> Option<Candidate> {
    let mut t_a = clamp_to_range(guess_a, range_a)?;
    let mut t_b = clamp_to_range(guess_b, range_b)?;
    for _ in 0..48 {
        let point_a = a.point_at(t_a);
        let point_b = b.point_at(t_b);
        if !finite_point(point_a) || !finite_point(point_b) {
            return None;
        }
        let error = distance(point_a, point_b);
        if error == 0.0 {
            return Some(Candidate { t_a, t_b });
        }
        let derivative_a = source_derivative(a, t_a)?;
        let derivative_b = source_derivative(b, t_b)?;
        let speed_product = derivative_a[0].hypot(derivative_a[1])
            * derivative_b[0].hypot(derivative_b[1]);
        let determinant = derivative_a[0] * derivative_b[1] - derivative_a[1] * derivative_b[0];
        if !determinant.is_finite()
            || !speed_product.is_finite()
            || determinant.abs() <= 64.0 * f64::EPSILON * speed_product
        {
            break;
        }
        let residual = [point_a[0] - point_b[0], point_a[1] - point_b[1]];
        let step_a = -cross(residual, derivative_b) / determinant;
        let step_b = -cross(residual, derivative_a) / determinant;
        if !step_a.is_finite() || !step_b.is_finite() {
            break;
        }

        let mut scale = 1.0;
        let mut improved = false;
        for _ in 0..24 {
            let raw_a = t_a + scale * step_a;
            let raw_b = t_b + scale * step_b;
            if let (Some(next_a), Some(next_b)) = (
                clamp_to_range(raw_a, range_a),
                clamp_to_range(raw_b, range_b),
            ) {
                let next_point_a = a.point_at(next_a);
                let next_point_b = b.point_at(next_b);
                if finite_point(next_point_a)
                    && finite_point(next_point_b)
                    && distance(next_point_a, next_point_b) < error
                {
                    t_a = next_a;
                    t_b = next_b;
                    improved = true;
                    break;
                }
            }
            scale *= 0.5;
        }
        if !improved {
            break;
        }
    }

    // A singular Jacobian is expected at a touch. Alternate source-curve
    // projections within the original isolation intervals and continue until
    // the parameter/coordinate representation itself stops improving.
    for _ in 0..80 {
        let point_a = a.point_at(t_a);
        let point_b = b.point_at(t_b);
        if !finite_point(point_a) || !finite_point(point_b) {
            return None;
        }
        if distance(point_a, point_b) <= representable_pair_tolerance(a, t_a, b, t_b) {
            break;
        }
        let next_t_b = closest_parameter(b, point_a, range_b, t_b)?;
        let next_t_a = closest_parameter(a, b.point_at(next_t_b), range_a, t_a)?;
        if parameter_distance(a, t_a, next_t_a) <= PARAMETER_DEDUP_ULPS * parameter_ulp(t_a)
            && parameter_distance(b, t_b, next_t_b) <= PARAMETER_DEDUP_ULPS * parameter_ulp(t_b)
        {
            t_a = next_t_a;
            t_b = next_t_b;
            break;
        }
        t_a = next_t_a;
        t_b = next_t_b;
    }
    (t_a, t_b) = polish_adjacent_parameters(a, b, t_a, t_b, range_a, range_b);
    // The caller's tolerance is applied once, by the gate in `intersect`.
    // Refusing here at the representable floor would drop a near-touch that
    // lies inside the tolerance the caller asked for.
    let point_a = a.point_at(t_a);
    let point_b = b.point_at(t_b);
    (finite_point(point_a) && finite_point(point_b)).then_some(Candidate { t_a, t_b })
}

fn polish_adjacent_parameters(
    a: &Curve,
    b: &Curve,
    mut t_a: f64,
    mut t_b: f64,
    range_a: Option<[f64; 2]>,
    range_b: Option<[f64; 2]>,
) -> (f64, f64) {
    for _ in 0..16 {
        let mut best = (distance(a.point_at(t_a), b.point_at(t_b)), t_a, t_b);
        let adjacent_a = adjacent_parameters(t_a, range_a);
        let adjacent_b = adjacent_parameters(t_b, range_b);
        for candidate_a in adjacent_a {
            for candidate_b in adjacent_b {
                let point_a = a.point_at(candidate_a);
                let point_b = b.point_at(candidate_b);
                if !finite_point(point_a) || !finite_point(point_b) {
                    continue;
                }
                let error = distance(point_a, point_b);
                if error < best.0
                    || (error == best.0
                        && (candidate_a.total_cmp(&best.1).is_lt()
                            || (candidate_a == best.1 && candidate_b.total_cmp(&best.2).is_lt())))
                {
                    best = (error, candidate_a, candidate_b);
                }
            }
        }
        if best.1 == t_a && best.2 == t_b {
            break;
        }
        (t_a, t_b) = (best.1, best.2);
    }
    (t_a, t_b)
}

fn adjacent_parameters(parameter: f64, range: Option<[f64; 2]>) -> [f64; 3] {
    let candidates = [next_down(parameter), parameter, next_up(parameter)];
    candidates.map(|candidate| {
        if let Some([from, to]) = range {
            if candidate < from.min(to) || candidate > from.max(to) {
                parameter
            } else {
                candidate
            }
        } else {
            candidate
        }
    })
}

fn next_up(value: f64) -> f64 {
    if value.is_nan() || value == f64::INFINITY {
        return value;
    }
    if value == 0.0 {
        return f64::from_bits(1);
    }
    let bits = value.to_bits();
    f64::from_bits(if value > 0.0 { bits + 1 } else { bits - 1 })
}

fn next_down(value: f64) -> f64 {
    if value.is_nan() || value == f64::NEG_INFINITY {
        return value;
    }
    if value == 0.0 {
        return -f64::from_bits(1);
    }
    let bits = value.to_bits();
    f64::from_bits(if value > 0.0 { bits - 1 } else { bits + 1 })
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn clamp_to_range(parameter: f64, range: Option<[f64; 2]>) -> Option<f64> {
    if !parameter.is_finite() {
        return None;
    }
    Some(match range {
        Some([from, to]) => parameter.clamp(from.min(to), from.max(to)),
        None => parameter,
    })
}

fn closest_parameter(
    curve: &Curve,
    point: [f64; 2],
    range: Option<[f64; 2]>,
    seed: f64,
) -> Option<f64> {
    match range {
        None => straight_parameter(curve, point),
        Some([from, to]) => {
            let mut low = from.min(to);
            let mut high = from.max(to);
            if !low.is_finite() || !high.is_finite() || !finite_point(point) {
                return None;
            }
            if high == low {
                return Some(low);
            }
            const GOLDEN: f64 = 0.618_033_988_749_894_9;
            let mut x1 = high - GOLDEN * (high - low);
            let mut x2 = low + GOLDEN * (high - low);
            let mut f1 = distance(curve.point_at(x1), point);
            let mut f2 = distance(curve.point_at(x2), point);
            for _ in 0..64 {
                if f1 <= f2 {
                    high = x2;
                    x2 = x1;
                    f2 = f1;
                    x1 = high - GOLDEN * (high - low);
                    f1 = distance(curve.point_at(x1), point);
                } else {
                    low = x1;
                    x1 = x2;
                    f1 = f2;
                    x2 = low + GOLDEN * (high - low);
                    f2 = distance(curve.point_at(x2), point);
                }
            }
            let candidates = [low, high, seed.clamp(from.min(to), from.max(to)), x1, x2];
            candidates
                .into_iter()
                .filter(|parameter| parameter.is_finite())
                .min_by(|left, right| {
                    distance(curve.point_at(*left), point)
                        .partial_cmp(&distance(curve.point_at(*right), point))
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
        }
    }
}

fn straight_parameter(curve: &Curve, point: [f64; 2]) -> Option<f64> {
    let (origin, direction) = curve.as_ray()?;
    if !finite_point(origin) || !finite_point(direction) || !finite_point(point) {
        return None;
    }
    let scale = direction[0].abs().max(direction[1].abs());
    if scale == 0.0 || !scale.is_finite() {
        return None;
    }
    let unit = [direction[0] / scale, direction[1] / scale];
    let length_squared = unit[0] * unit[0] + unit[1] * unit[1];
    let delta = [point[0] - origin[0], point[1] - origin[1]];
    if !finite_point(delta) {
        return None;
    }
    let scaled_delta = [delta[0] / scale, delta[1] / scale];
    if !finite_point(scaled_delta) {
        return None;
    }
    let parameter = (scaled_delta[0] * unit[0] + scaled_delta[1] * unit[1]) / length_squared;
    parameter.is_finite().then_some(parameter)
}

#[cfg(test)]
mod tests {
    #[test]
    fn coincident_sources_do_not_fabricate_isolated_crossings() {
        use crate::geom2d::{Curve, NurbsCurve, Line, Circle, Ellipse, EllipseArc, Tolerance, intersect};
        let spline = Curve::Nurbs(NurbsCurve::new_strict(1,
            vec![[0., 0.], [2., 0.]], vec![0., 0., 1., 1.], vec![1.; 2]).unwrap());
        let line = Curve::Line(Line { start: [0., 0.], end: [2., 0.] });
        let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
            centre: [0., 0.], major_radius: 5., minor_radius: 5., major_axis: [1., 0.],
        }));
        let circle = Curve::Circle(Circle { centre: [0., 0.], radius: 5. });
        for (a, b) in [(&spline, &spline), (&spline, &line), (&ellipse, &circle), (&ellipse, &ellipse)] {
            assert!(intersect(a, b, Tolerance::new(1e-2)).is_empty());
        }
    }
    #[test]
    fn close_parameter_pairs_keep_spatially_distinct_crossings() {
        use crate::geom2d::{Curve, NurbsCurve, XLine, Tolerance, intersect};
        let e = 2_f64.powi(-50);
        let curve = Curve::Nurbs(NurbsCurve::new_strict(1,
            vec![[0., 100.], [0., 1.], [0., 0.], [1., 1.]],
            vec![0., 0., 1.-2.*e, 1.-e, 1., 1.], vec![1.; 4]).unwrap());
        let line = Curve::XLine(XLine { base: [0., 0.5], direction: [1e16, 0.] });
        let hits = intersect(&curve, &line, Tolerance::new(1e-10));
        assert_eq!(hits.len(), 2, "{hits:?}");
        for expected in [[0., 0.5], [0.5, 0.5]] {
            assert!(hits.iter().any(|p| (p.point[0]-expected[0]).hypot(p.point[1]-expected[1]) < 1e-10), "{hits:?}");
        }
    }
    #[test]
    fn analytic_line_tangent_retains_its_exact_coordinate_representation() {
        use crate::geom2d::{Circle, Curve, Line, Tolerance};
        let line = Curve::Line(Line { start: [-10., 5.], end: [10., 5.] });
        let circle = Curve::Circle(Circle { centre: [0., 0.], radius: 5. });
        for (a, b) in [(&line, &circle), (&circle, &line)] {
            let hits = super::intersect(a, b, Tolerance::default());
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].point, [0., 5.]);
        }
    }
    use super::*;
    use crate::geom2d::vec::Vec2;
    use crate::geom2d::curve::{
        Arc as ArcCurve, Circle as CircleShape, EllipseArc, Line as Seg, Ray as RayShape,
        XLine as XLineShape,
    };
    use crate::geom2d::nurbs::{NurbsCurve, Parameterization};
    use crate::geom2d::polyline::{Polyline as Chain, PolylineVertex};
    use crate::geom2d::Ellipse;
    use std::f64::consts::FRAC_PI_2;

    fn tol() -> Tolerance {
        Tolerance::new(1e-6)
    }

    fn segment(start: [f64; 2], end: [f64; 2]) -> Curve {
        Curve::Line(Seg { start, end })
    }

    fn circle(centre: [f64; 2], radius: f64) -> Curve {
        Curve::Circle(CircleShape { centre, radius })
    }

    fn ellipse(centre: [f64; 2], major: f64, minor: f64) -> Curve {
        Curve::Ellipse(EllipseArc::full(Ellipse {
            centre,
            major_radius: major,
            minor_radius: minor,
            major_axis: [1.0, 0.0],
        }))
    }

    #[test]
    fn two_crossing_segments_meet_once() {
        let hits = intersect(
            &segment([0.0, 0.0], [10.0, 0.0]),
            &segment([5.0, -5.0], [5.0, 5.0]),
            tol(),
        );
        assert_eq!(hits.len(), 1);
        assert!((hits[0].point[0] - 5.0).abs() < 1e-9);
        assert!((hits[0].t_a - 0.5).abs() < 1e-9);
        assert!((hits[0].t_b - 0.5).abs() < 1e-9);
    }

    #[test]
    fn perpendicular_micrometre_segments_intersect_at_their_midpoints() {
        let hits = intersect(
            &segment([-0.5e-6, 0.0], [0.5e-6, 0.0]),
            &segment([0.0, -0.5e-6], [0.0, 0.5e-6]),
            Tolerance::new(1e-12),
        );
        assert_eq!(hits.len(), 1, "the source segments cross: {hits:?}");
        assert!(distance(hits[0].point, [0.0, 0.0]) < 1e-15);
        assert!((hits[0].t_a - 0.5).abs() < 1e-12);
        assert!((hits[0].t_b - 0.5).abs() < 1e-12);
    }

    #[test]
    fn bounded_near_parallel_segments_keep_their_interior_crossing() {
        let hits = intersect(
            &segment([0.0, 0.0], [1.0, 1e-11]),
            &segment([0.0, 1e-11], [1.0, 0.0]),
            Tolerance::new(1e-15),
        );
        assert_eq!(hits.len(), 1, "the segments cross at their interiors: {hits:?}");
        assert!(distance(hits[0].point, [0.5, 0.5e-11]) < 1e-15);
        assert!((hits[0].t_a - 0.5).abs() < 1e-12);
        assert!((hits[0].t_b - 0.5).abs() < 1e-12);
    }

    #[test]
    fn explicit_tolerance_keeps_close_circle_secants_separate_from_tangency() {
        let circle = circle([0.0, 0.0], 10.0);
        let linear = Tolerance::new(1e-12);
        let y = 10.0 * (1.0 - 1e-8);
        let secant = intersect(&segment([-12.0, y], [12.0, y]), &circle, linear);
        assert_eq!(secant.len(), 2, "near-tangent secant has two roots: {secant:?}");
        assert!(secant[0].point[0] < 0.0 && secant[1].point[0] > 0.0);
        assert!(secant[1].point[0] - secant[0].point[0] > 1e-3);

        let tangent = intersect(&segment([-12.0, 10.0], [12.0, 10.0]), &circle, linear);
        assert_eq!(tangent.len(), 1, "exact tangency has one root: {tangent:?}");
    }

    #[test]
    fn explicit_tolerance_keeps_near_tangent_circles_two_rooted() {
        let linear = Tolerance::new(1e-12);
        let close = intersect(
            &circle([0.0, 0.0], 10.0),
            &circle([20.0 * (1.0 - 1e-8), 0.0], 10.0),
            linear,
        );
        assert_eq!(close.len(), 2, "overlapping circles have two crossings: {close:?}");
        assert!(close[0].point[1] * close[1].point[1] < 0.0);

        let tangent = intersect(&circle([0.0, 0.0], 10.0), &circle([20.0, 0.0], 10.0), linear);
        assert_eq!(tangent.len(), 1, "exact tangency has one crossing: {tangent:?}");
    }

    #[test]
    fn explicit_tolerance_keeps_near_tangent_ellipse_line_two_rooted() {
        let ellipse = ellipse([0.0, 0.0], 5.0, 2.0);
        let y = 2.0 * (1.0 - 1e-8);
        let hits = intersect(
            &segment([-10.0, y], [10.0, y]),
            &ellipse,
            Tolerance::new(1e-12),
        );
        assert_eq!(hits.len(), 2, "near-tangent ellipse secant has two roots: {hits:?}");
        assert!(hits[0].point[0] < 0.0 && hits[1].point[0] > 0.0);
    }

    #[test]
    fn segments_that_would_only_meet_if_extended_do_not_count() {
        let hits = intersect(
            &segment([0.0, 0.0], [10.0, 0.0]),
            &segment([50.0, -5.0], [50.0, 5.0]),
            tol(),
        );
        assert!(hits.is_empty(), "got {hits:?}");
    }

    #[test]
    fn a_segment_through_a_circle_meets_it_twice_in_order() {
        let hits = intersect(&segment([-10.0, 0.0], [10.0, 0.0]), &circle([0.0, 0.0], 5.0), tol());
        assert_eq!(hits.len(), 2);
        assert!(hits[0].t_a < hits[1].t_a);
        assert!((hits[0].point[0] + 5.0).abs() < 1e-6);
        assert!((hits[1].point[0] - 5.0).abs() < 1e-6);
    }

    #[test]
    fn the_order_of_the_arguments_does_not_change_the_hits() {
        let line = segment([-10.0, 0.0], [10.0, 0.0]);
        let round = circle([0.0, 0.0], 5.0);
        let forward = intersect(&line, &round, tol());
        let backward = intersect(&round, &line, tol());
        assert_eq!(forward.len(), backward.len());
        for hit in &forward {
            assert!(
                backward
                    .iter()
                    .any(|other| Vec2::from(other.point).distance(Vec2::from(hit.point)) < 1e-6),
                "missing {hit:?}"
            );
        }
    }

    #[test]
    fn a_point_on_an_arcs_circle_but_off_the_arc_is_rejected() {
        let arc = Curve::Arc(ArcCurve {
            centre: [0.0, 0.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let hits = intersect(&segment([-10.0, 3.0], [10.0, 3.0]), &arc, tol());
        assert_eq!(hits.len(), 1, "got {hits:?}");
        assert!(hits[0].point[0] > 0.0);
    }

    #[test]
    fn two_circles_cross_at_two_points() {
        let hits = intersect(&circle([0.0, 0.0], 1.0), &circle([1.0, 0.0], 1.0), tol());
        assert_eq!(hits.len(), 2);
        for hit in hits {
            assert!((hit.point[0] - 0.5).abs() < 1e-6);
        }
    }

    #[test]
    fn a_segment_across_an_ellipse_meets_it_twice() {
        let hits = intersect(
            &segment([-10.0, 1.0], [10.0, 1.0]),
            &ellipse([0.0, 0.0], 5.0, 2.0),
            tol(),
        );
        assert_eq!(hits.len(), 2, "got {hits:?}");
        for hit in hits {
            assert!((hit.point[1] - 1.0).abs() < 1e-6);
        }
    }

    #[test]
    fn a_polyline_is_taken_apart_rather_than_approximated() {
        // A vertical line cuts the middle of three unit segments. Solved
        // segment by segment, the crossing is exact rather than converged.
        let chain = Curve::Polyline(Chain {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([1.0, 0.0]),
                PolylineVertex::straight([2.0, 0.0]),
                PolylineVertex::straight([3.0, 0.0]),
            ],
            closed: false,
        });
        let hits = intersect(&chain, &segment([1.5, -1.0], [1.5, 1.0]), tol());
        assert_eq!(hits.len(), 1, "got {hits:?}");
        assert!(
            (hits[0].point[0] - 1.5).abs() < 1e-12,
            "an exact crossing should be exact, got {}",
            hits[0].point[0]
        );
        assert!((hits[0].t_a - 0.5).abs() < 1e-9, "t_a = {}", hits[0].t_a);
    }

    #[test]
    fn a_polyline_arc_segment_is_solved_as_an_arc() {
        // Half circle from (0,0) to (2,0) dipping to (1,-1), cut by y = -0.5.
        let chain = Curve::Polyline(Chain {
            vertices: vec![
                PolylineVertex::curved([0.0, 0.0], 1.0),
                PolylineVertex::straight([2.0, 0.0]),
            ],
            closed: false,
        });
        let hits = intersect(&chain, &segment([-1.0, -0.5], [3.0, -0.5]), tol());
        assert_eq!(hits.len(), 2, "got {hits:?}");
        for hit in hits {
            // On the unit circle centred at (1, 0).
            let radius = distance(hit.point, [1.0, 0.0]);
            assert!((radius - 1.0).abs() < 1e-9, "off the arc: {radius}");
        }
    }

    #[test]
    fn clockwise_polyline_arc_hits_report_parameters_in_source_traversal() {
        let chain = Curve::Polyline(Chain {
            vertices: vec![
                PolylineVertex::curved([1.0, 0.0], -1.0),
                PolylineVertex::straight([-1.0, 0.0]),
            ],
            closed: false,
        });
        let hits = intersect(
            &chain,
            &segment([-2.0, -0.5], [2.0, -0.5]),
            Tolerance::new(1e-10),
        );
        assert_eq!(hits.len(), 2, "the source semicircle has two crossings: {hits:?}");
        assert!((hits[0].t_a - 1.0 / 6.0).abs() < 1e-9, "first source parameter: {}", hits[0].t_a);
        assert!((hits[1].t_a - 5.0 / 6.0).abs() < 1e-9, "second source parameter: {}", hits[1].t_a);
        assert!(hits[0].point[0] > 0.0, "clockwise traversal reaches the right root first");
        assert!(hits[1].point[0] < 0.0, "clockwise traversal reaches the left root second");
    }

    #[test]
    fn two_ellipses_cross_where_they_should() {
        // Crossed 5x2 and 2x5 ellipses meet at four points, symmetric about
        // both axes.
        let hits = intersect(&ellipse([0.0, 0.0], 5.0, 2.0), &ellipse([0.0, 0.0], 2.0, 5.0), tol());
        assert_eq!(hits.len(), 4, "got {hits:?}");
        for hit in &hits {
            assert!(
                (hit.point[0].abs() - hit.point[1].abs()).abs() < 1e-5,
                "should sit on a diagonal: {:?}",
                hit.point
            );
        }
    }

    #[test]
    fn a_converged_crossing_lands_on_both_curves() {
        let a = ellipse([0.0, 0.0], 5.0, 2.0);
        let b = ellipse([3.0, 1.0], 4.0, 3.0);
        let hits = intersect(&a, &b, tol());
        assert!(!hits.is_empty());
        for hit in hits {
            assert!(distance(a.point_at(hit.t_a), hit.point) < 1e-9, "off a");
            assert!(distance(b.point_at(hit.t_b), hit.point) < 1e-9, "off b");
        }
    }

    #[test]
    fn a_tighter_tolerance_gives_a_closer_crossing() {
        // The knob has to do something: the same pair, solved twice.
        let a = ellipse([0.0, 0.0], 5.0, 2.0);
        let b = ellipse([0.0, 0.0], 2.0, 5.0);
        let error = |t: Tolerance| {
            intersect(&a, &b, t)
                .iter()
                .map(|hit| distance(a.point_at(hit.t_a), b.point_at(hit.t_b)))
                .fold(0.0f64, f64::max)
        };
        let loose = error(Tolerance::new(1e-3));
        let tight = error(Tolerance::new(1e-10));
        assert!(tight <= loose, "tightening made it worse: {tight} vs {loose}");
        assert!(tight < 1e-9, "tight tolerance did not converge: {tight}");
    }

    #[test]
    fn a_spline_crossing_is_found_and_converged() {
        let spline = Curve::Nurbs(
            NurbsCurve::interpolate(
                &[[0.0, 0.0], [2.0, 4.0], [6.0, -2.0], [9.0, 3.0]],
                None,
                None,
                Parameterization::Chord,
            )
            .unwrap(),
        );
        let line = segment([-1.0, 1.0], [10.0, 1.0]);
        let hits = intersect(&spline, &line, tol());
        assert!(!hits.is_empty(), "expected the line to cut the spline");
        for hit in hits {
            assert!((hit.point[1] - 1.0).abs() < 1e-5, "not on the line");
            assert!(
                distance(spline.point_at(hit.t_a), hit.point) < 1e-5,
                "not on the spline"
            );
        }
    }

    #[test]
    fn spline_self_crossing_preserves_both_source_parameter_branches() {
        // Three linear NURBS spans form a bow-tie. The horizontal line meets
        // the spline at the same world point on its first and third spans, so
        // both source parameters must survive candidate refinement and
        // geometric-point deduplication.
        let spline = Curve::Nurbs(
            NurbsCurve::new(
                1,
                vec![[-1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [1.0, -1.0]],
                Vec::new(),
                None,
            )
            .expect("four control points define a degree-one curve"),
        );
        let line = segment([-2.0, 0.0], [2.0, 0.0]);
        let hits = intersect(&spline, &line, Tolerance::new(1e-10));
        assert_eq!(hits.len(), 2, "both spline branches meet the line: {hits:?}");
        assert!(distance(hits[0].point, [0.0, 0.0]) < 1e-9);
        assert!(distance(hits[1].point, [0.0, 0.0]) < 1e-9);
        assert!((hits[0].t_a - 1.0 / 6.0).abs() < 1e-8, "first branch: {}", hits[0].t_a);
        assert!((hits[1].t_a - 5.0 / 6.0).abs() < 1e-8, "third branch: {}", hits[1].t_a);
        assert!((hits[0].t_b - 0.5).abs() < 1e-9);
        assert!((hits[1].t_b - 0.5).abs() < 1e-9);
    }

    #[test]
    fn closed_degree_one_nurbs_seam_is_one_sorted_contact() {
        let spline = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [0.0, 0.0]],
                vec![0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0],
                vec![1.0; 4],
            )
            .unwrap(),
        );
        let diagonal = xline([0.0, 0.0], [1.0, 1.0]);
        let hits = intersect(&spline, &diagonal, Tolerance::new(1e-10));
        assert_eq!(hits.len(), 2, "seam and opposite edge are two contacts: {hits:?}");
        assert_eq!(
            hits.iter()
                .filter(|hit| distance(hit.point, [0.0, 0.0]) == 0.0)
                .count(),
            1,
            "the t=0/t=1 seam contact appears once"
        );
        assert!(distance(hits[0].point, [0.0, 0.0]) == 0.0);
        assert!(distance(hits[1].point, [0.5, 0.5]) < 1e-14);
    }

    #[test]
    fn near_closed_but_distinct_nurbs_endpoints_are_not_a_seam_alias() {
        let spline = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [1.0, 1.0], [1e-12, 0.0]],
                vec![0.0, 0.0, 0.5, 1.0, 1.0],
                vec![1.0; 3],
            )
            .unwrap(),
        );
        let line = xline([0.0, 0.0], [1.0, 0.0]);
        let hits = intersect(&spline, &line, Tolerance::new(1e-14));
        assert_eq!(hits.len(), 2, "distinct near endpoints remain two contacts: {hits:?}");
        assert!(hits[0].t_a == 0.0 && hits[1].t_a == 1.0);
        assert!(hits[0].point != hits[1].point);
    }

    #[test]
    fn nonclamped_nurbs_uses_evaluated_endpoints_for_seam_equivalence() {
        let curve = Curve::Nurbs(
            NurbsCurve::new_strict(
                2,
                vec![[0.0, 0.0], [1.0, 0.0], [2.0, 1.0], [0.0, 0.0]],
                vec![-1.0, 0.0, 1.0, 2.0, 3.0, 4.0, 5.0],
                vec![1.0; 4],
            )
            .unwrap(),
        );
        assert_ne!(curve.point_at(0.0), curve.point_at(1.0));
        assert!(!exact_closed_nurbs_seam(&curve));
    }

    #[test]
    fn close_parameters_on_opposite_full_multiplicity_spans_are_not_equivalent() {
        let curve = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [2.0, 1.0]],
                vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
                vec![1.0; 4],
            )
            .unwrap(),
        );
        let left = 0.5 - 4.0 * f64::EPSILON;
        let right = 0.5 + 4.0 * f64::EPSILON;
        assert!(same_parameter(&curve, left, right));
        assert!(!same_source_span(&curve, left, right));
        assert!(!opposite_curve_parameter_matches(&curve, left, right));
    }

    #[test]
    fn spline_intersection_isolated_inside_a_narrow_source_knot_span() {
        let narrow_span = 1e-6;
        let spline = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                vec![0.0, 0.0, 1.0, 1.0 + narrow_span, 1.0 + narrow_span],
                vec![1.0, 1.0, 1.0],
            )
            .expect("the nonempty final knot span is valid"),
        );
        let hits = intersect(
            &spline,
            &segment([0.0, 0.5], [2.0, 0.5]),
            Tolerance::new(1e-10),
        );
        assert_eq!(hits.len(), 1, "the final source span is crossed once: {hits:?}");
        assert!(distance(hits[0].point, [1.0, 0.5]) < 1e-9);
        let expected_t = (1.0 + 0.5 * narrow_span) / (1.0 + narrow_span);
        assert!((hits[0].t_a - expected_t).abs() < 1e-10, "source parameter: {}", hits[0].t_a);
        assert!((hits[0].t_b - 0.5).abs() < 1e-10);
    }

    #[test]
    fn curves_that_miss_report_nothing() {
        assert!(intersect(
            &segment([-10.0, 9.0], [10.0, 9.0]),
            &circle([0.0, 0.0], 5.0),
            tol()
        )
        .is_empty());
        assert!(intersect(&ellipse([0.0, 0.0], 1.0, 1.0), &ellipse([50.0, 0.0], 1.0, 1.0), tol())
            .is_empty());
    }

    #[test]
    fn a_crossing_too_fine_to_resolve_is_reported_not_dropped() {
        // A parabola crossing a line twice, at survey coordinates, where the
        // rounding of the pieces never falls below a tolerance of 1e-300. The
        // subdivision then runs out of depth, and the result says so rather
        // than presenting the walk as complete.
        let (ox, oy) = (1.0e6, 1.0e6);
        let parabola = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[ox - 1.0, oy], [ox, oy + 2.0], [ox + 1.0, oy]],
                Vec::new(),
                None,
            )
            .expect("a valid parabola"),
        );
        let line = Curve::Line(Seg {
            start: [ox - 5.0, oy + 0.5],
            end: [ox + 5.0, oy + 0.5],
        });
        let fine = Tolerance::try_new(1e-300).expect("a positive tolerance");
        let unresolved = intersect_checked(&line, &parabola, fine)
            .expect_err("the subdivision runs out of depth");
        assert!(unresolved.crossings.len() <= 2, "{:?}", unresolved.crossings);
        let resolved = intersect_checked(&line, &parabola, Tolerance::new(1e-3))
            .expect("resolved at a representable tolerance");
        assert_eq!(resolved.len(), 2, "{resolved:?}");
    }

    #[test]
    fn parallel_segments_never_cross() {
        assert!(intersect(
            &segment([0.0, 0.0], [10.0, 0.0]),
            &segment([0.0, 3.0], [10.0, 3.0]),
            tol()
        )
        .is_empty());
    }

    #[test]
    fn a_tangent_line_touches_once_rather_than_twice() {
        let hits = intersect(&segment([-10.0, 5.0], [10.0, 5.0]), &circle([0.0, 0.0], 5.0), tol());
        assert_eq!(hits.len(), 1, "got {hits:?}");
    }

    fn ray(origin: [f64; 2], direction: [f64; 2]) -> Curve {
        Curve::Ray(RayShape { origin, direction })
    }

    fn xline(base: [f64; 2], direction: [f64; 2]) -> Curve {
        Curve::XLine(XLineShape { base, direction })
    }

    #[test]
    fn a_ray_crosses_ahead_of_its_origin() {
        let hits = intersect(
            &ray([0.0, 0.0], [1.0, 0.0]),
            &segment([5.0, -5.0], [5.0, 5.0]),
            tol(),
        );
        assert_eq!(hits.len(), 1);
        assert!((hits[0].point[0] - 5.0).abs() < 1e-9);
        // Past the direction vector's own length, which a bounded curve would
        // have refused.
        assert!((hits[0].t_a - 5.0).abs() < 1e-9, "t_a = {}", hits[0].t_a);
    }

    #[test]
    fn a_ray_does_not_cross_behind_its_origin() {
        // The line is on the far side from where the ray points.
        let hits = intersect(
            &ray([0.0, 0.0], [1.0, 0.0]),
            &segment([-5.0, -5.0], [-5.0, 5.0]),
            tol(),
        );
        assert!(hits.is_empty(), "a ray does not run backwards: {hits:?}");
    }

    #[test]
    fn an_infinite_line_crosses_on_both_sides() {
        let line = xline([0.0, 0.0], [1.0, 0.0]);
        let ahead = intersect(&line, &segment([5.0, -1.0], [5.0, 1.0]), tol());
        let behind = intersect(&line, &segment([-5.0, -1.0], [-5.0, 1.0]), tol());
        assert_eq!(ahead.len(), 1);
        assert_eq!(behind.len(), 1);
        assert!(ahead[0].t_a > 0.0 && behind[0].t_a < 0.0, "signs should differ");
    }

    #[test]
    fn a_ray_through_a_circle_reports_only_what_is_ahead() {
        // Origin inside the circle, so one crossing is ahead and one behind.
        let hits = intersect(&ray([0.0, 0.0], [1.0, 0.0]), &circle([0.0, 0.0], 5.0), tol());
        assert_eq!(hits.len(), 1, "got {hits:?}");
        assert!((hits[0].point[0] - 5.0).abs() < 1e-6);
    }

    #[test]
    fn an_infinite_line_through_a_circle_reports_both() {
        let hits = intersect(&xline([0.0, 0.0], [1.0, 0.0]), &circle([0.0, 0.0], 5.0), tol());
        assert_eq!(hits.len(), 2);
        assert!((hits[0].point[0] + 5.0).abs() < 1e-6);
        assert!((hits[1].point[0] - 5.0).abs() < 1e-6);
    }

    #[test]
    fn an_unbounded_curve_crosses_a_spline_without_being_sampled() {
        // The straight side stays exact however far the crossing is; only the
        // spline is subdivided.
        let spline = Curve::Nurbs(
            NurbsCurve::interpolate(
                &[[0.0, 0.0], [2.0, 4.0], [6.0, -2.0], [9.0, 3.0]],
                None,
                None,
                Parameterization::Chord,
            )
            .unwrap(),
        );
        let hits = intersect(&xline([-100.0, 1.0], [1.0, 0.0]), &spline, tol());
        assert!(!hits.is_empty());
        for hit in hits {
            assert!((hit.point[1] - 1.0).abs() < 1e-5, "not on the line");
        }
    }

    #[test]
    fn survey_coordinates_still_cross_where_they_should() {
        let origin = [512_345.678, 4_512_345.678];
        let hits = intersect(
            &segment([origin[0] - 10.0, origin[1]], [origin[0] + 10.0, origin[1]]),
            &circle(origin, 5.0),
            tol(),
        );
        assert_eq!(hits.len(), 2);
        assert!((hits[0].point[0] - (origin[0] - 5.0)).abs() < 1e-6);
        assert!((hits[1].point[0] - (origin[0] + 5.0)).abs() < 1e-6);
    }

    #[test]
    fn tangent_circles_intersect_reports_single_crossing() {
        let c1 = circle([0.0, 0.0], 10.0);
        let c2 = circle([20.0, 0.0], 10.0);
        let hits = intersect(&c1, &c2, tol());
        assert_eq!(hits.len(), 1, "tangent circles must have 1 crossing");
        assert!((hits[0].point[0] - 10.0).abs() < 1e-5);
        assert!(hits[0].point[1].abs() < 1e-5);
        assert!((hits[0].t_a - 0.0).abs() < 1e-5);
    }

    #[test]
    fn tangent_arcs_intersect_reports_single_crossing() {
        use super::super::Arc as KernelArc;
        let a1 = Curve::Arc(KernelArc {
            centre: [0.0, 0.0],
            radius: 10.0,
            start_angle: -1.0,
            end_angle: 1.0,
        });
        let a2 = circle([20.0, 0.0], 10.0);
        let hits = intersect(&a1, &a2, tol());
        assert_eq!(hits.len(), 1);
        assert!((hits[0].point[0] - 10.0).abs() < 1e-5);
        assert!((hits[0].t_a - 0.5).abs() < 1e-5);
    }

    #[test]
    fn skinny_ellipse_crossing_arc_detected() {
        use super::super::{Ellipse as KernelEllipse, EllipseArc as KernelEllipseArc, Arc as KernelArc};
        let ell = Curve::Ellipse(KernelEllipseArc {
            ellipse: KernelEllipse {
                centre: [0.0, 0.0],
                major_radius: 100.0,
                minor_radius: 5.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: std::f64::consts::TAU,
        });
        let arc = Curve::Arc(KernelArc {
            centre: [0.0, 0.0],
            radius: 95.0,
            start_angle: 0.0,
            end_angle: std::f64::consts::PI,
        });
        let hits = intersect(&ell, &arc, tol());
        assert_eq!(hits.len(), 2, "half-circle arc of radius 95 must cross upper half of skinny ellipse twice");
    }

    #[test]
    fn closed_polyline_vertex_zero_is_one_crossing_in_either_order() {
        // Vertex 0 is where segment 0 starts and the closing segment ends, so
        // a hit there arrives once as t=0 and once as t=1.
        let square = Curve::Polyline(Chain {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([1.0, 0.0]),
                PolylineVertex::straight([1.0, 1.0]),
                PolylineVertex::straight([0.0, 1.0]),
            ],
            closed: true,
        });
        let diagonal = segment([-1.0, -1.0], [2.0, 2.0]);
        for (a, b) in [(&square, &diagonal), (&diagonal, &square)] {
            let hits = intersect(a, b, tol());
            assert_eq!(hits.len(), 2, "{hits:?}");
            for expected in [[0.0, 0.0], [1.0, 1.0]] {
                assert!(hits.iter().any(|hit| distance(hit.point, expected) < 1e-9), "{hits:?}");
            }
        }
    }

    /// A degree-1 spline: the subdivided path, which a straight curve is not.
    fn spline_segment(start: [f64; 2], end: [f64; 2]) -> Curve {
        Curve::Nurbs(
            NurbsCurve::new_strict(1, vec![start, end], vec![0.0, 0.0, 1.0, 1.0], vec![1.0; 2])
                .unwrap(),
        )
    }

    #[test]
    fn near_touches_within_the_caller_tolerance_report_one_contact() {
        // Each pair touches at one point, about 1e-9 off, inside Tolerance 1e-7.
        // The refined candidate must survive to the caller's tolerance rather
        // than the representable floor (about 1e-13 at these coordinates).
        // Along a tangent the gap grows only with the square of the distance
        // from the touch, so the position along the tangent is limited by
        // evaluation rounding; the offset from the touch is what is exact.
        let tolerance = Tolerance::new(1e-7);
        let cases = [
            (
                spline_segment([2.0, 1.0], [10.0, 1e-9]),
                segment([-5.0, 0.0], [15.0, 0.0]),
                [10.0, 0.0],
            ),
            (
                spline_segment([-10.0, 5.0 + 1e-9], [10.0, 5.0 + 1e-9]),
                circle([0.0, 0.0], 5.0),
                [0.0, 5.0],
            ),
            (
                spline_segment([-10.0, 2.0 + 1e-9], [10.0, 2.0 + 1e-9]),
                ellipse([0.0, 0.0], 5.0, 2.0),
                [0.0, 2.0],
            ),
        ];
        for (curved, other, expected) in cases {
            for (a, b) in [(&curved, &other), (&other, &curved)] {
                let hits = intersect(a, b, tolerance);
                assert_eq!(hits.len(), 1, "{hits:?}");
                assert!(distance(hits[0].point, expected) < 1e-5, "{hits:?}");
                assert!((hits[0].point[1] - expected[1]).abs() < 1e-8, "{hits:?}");
            }
        }
    }

    #[test]
    fn near_touches_beyond_the_caller_tolerance_are_refused() {
        // 1e-5 is far outside Tolerance 1e-7 and must not be accepted as a touch.
        let tolerance = Tolerance::new(1e-7);
        let cases = [
            (
                spline_segment([2.0, 1.0], [10.0, 1e-5]),
                segment([-5.0, 0.0], [15.0, 0.0]),
            ),
            (
                spline_segment([-10.0, 5.0 + 1e-5], [10.0, 5.0 + 1e-5]),
                circle([0.0, 0.0], 5.0),
            ),
            (
                spline_segment([-10.0, 2.0 + 1e-5], [10.0, 2.0 + 1e-5]),
                ellipse([0.0, 0.0], 5.0, 2.0),
            ),
        ];
        for (curved, other) in cases {
            assert!(intersect(&curved, &other, tolerance).is_empty());
            assert!(intersect(&other, &curved, tolerance).is_empty());
        }
    }

    #[test]
    fn two_circles_overlapping_by_less_than_the_tolerance_still_cross_twice() {
        // The lens between the circles is 1e-8 thick, inside the 1e-6 tolerance,
        // but its tips are 6.4e-4 apart and each is a real crossing. A touch is
        // one contact; a crossing is two, even when the lens is thin.
        let tolerance = Tolerance::new(1e-6);
        let hits = intersect(&circle([0.0, 0.0], 10.0), &circle([20.0 - 1e-8, 0.0], 10.0), tolerance);
        assert_eq!(hits.len(), 2, "{hits:?}");
    }

    #[test]
    fn ellipses_touching_at_one_point_report_one_contact() {
        // Two 5x2 ellipses, one centred at (10, 0), touch at (5, 0). Their
        // subdivided leaves must collapse onto one contact, not duplicate it.
        let hits = intersect(&ellipse([0.0, 0.0], 5.0, 2.0), &ellipse([10.0, 0.0], 5.0, 2.0), tol());
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!(distance(hits[0].point, [5.0, 0.0]) < 1e-6, "{hits:?}");
    }

    #[test]
    fn concentric_ellipses_touching_at_two_points_report_two_contacts() {
        // A 5x2 and a 5x3 ellipse share the centre, and both reach x = 5, so
        // they touch at (5, 0) and (-5, 0). Exactly two contacts, each once.
        let hits = intersect(&ellipse([0.0, 0.0], 5.0, 2.0), &ellipse([0.0, 0.0], 5.0, 3.0), tol());
        assert_eq!(hits.len(), 2, "{hits:?}");
        for expected in [[5.0, 0.0], [-5.0, 0.0]] {
            assert!(hits.iter().any(|hit| distance(hit.point, expected) < 1e-6), "{hits:?}");
        }
    }

    #[test]
    fn an_ellipse_whose_major_axis_is_not_a_unit_vector_is_refused() {
        // Its axis has length 2, so the closed forms would read the radii on
        // the wrong frame. The same ellipse with a unit axis would cross at +-5.
        let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [2.0, 0.0],
        }));
        let through_centre = segment([-10.0, 0.0], [10.0, 0.0]);
        assert!(intersect(&ellipse, &through_centre, tol()).is_empty());
        assert!(intersect(&through_centre, &ellipse, tol()).is_empty());
    }

    #[test]
    fn segments_coincident_within_the_tolerance_report_no_crossing() {
        // The two segments differ by 1e-9 across a 10-unit overlap at survey
        // coordinates, so they are coincident at Tolerance 1e-7. Their roundoff
        // cross would pick a point inside the overlap.
        let tolerance = Tolerance::new(1e-7);
        let a = segment([512345.678, 4512345.678], [512355.678, 4512345.678]);
        let coincident = segment([512346.0, 4512345.678 + 1e-9], [512354.0, 4512345.678 - 1e-9]);
        assert!(intersect(&a, &coincident, tolerance).is_empty());
        assert!(intersect(&coincident, &a, tolerance).is_empty());

        // The same spacing at 1e-5 is outside the tolerance: a real crossing.
        let crossing = segment([512346.0, 4512345.678 + 1e-5], [512354.0, 4512345.678 - 1e-5]);
        let hits = intersect(&a, &crossing, tolerance);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!((hits[0].point[0] - 512350.0).abs() < 1e-6, "{hits:?}");
    }

    #[test]
    fn contact_at_an_elliptical_arc_start_is_kept_when_rounding_lands_before_it() {
        let arc = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 5.0,
                minor_radius: 2.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 1.0,
            end_parameter: 4.0,
        });
        // A point 1e-12 before the arc's start, on the ellipse.
        let before_start = match &arc {
            Curve::Ellipse(arc) => arc.ellipse.point_at(1.0 - 1e-12),
            _ => unreachable!(),
        };
        let start = match &arc {
            Curve::Ellipse(arc) => arc.ellipse.point_at(1.0),
            _ => unreachable!(),
        };
        let vertical = segment(
            [before_start[0], -10.0],
            [before_start[0], 10.0],
        );
        for (a, b) in [(&arc, &vertical), (&vertical, &arc)] {
            let hits = intersect(a, b, tol());
            assert_eq!(hits.len(), 1, "{hits:?}");
            assert!(distance(hits[0].point, start) < 1e-9, "{hits:?}");
            let t_arc = if matches!(a, Curve::Ellipse(_)) { hits[0].t_a } else { hits[0].t_b };
            assert!(t_arc < 1e-9, "the contact sits at the arc start: {t_arc}");
        }
    }
}
