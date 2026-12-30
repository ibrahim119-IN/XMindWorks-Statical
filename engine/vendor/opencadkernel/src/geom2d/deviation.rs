//! Sampling a curve to a chord tolerance rather than to a fixed density.
//!
//! [`Curve::tessellate`](super::Curve::tessellate) asks for so many segments
//! per radian, which is a look-and-feel figure: it produces the same polyline
//! for a circle a millimetre across and one the size of a city block. That is
//! fine for a preview and wrong for a drawing, where what matters is how far
//! the chord departs from the curve in the units the drawing is in — and, on
//! screen, how far that is in pixels.
//!
//! So the question this module answers is the other one: *given that no chord
//! may sag more than `tolerance` away from the curve, where are the points?*
//! A small circle gets its floor of segments and a large one gets as many as
//! it needs, from the same call.
//!
//! # How each kind is bounded
//!
//! For a circular arc the answer is closed form. A chord spanning angle `θ`
//! on a circle of radius `r` sags by `r(1 − cos(θ/2))`, so the largest step
//! that stays inside the tolerance is `θ = 2·acos(1 − tolerance/r)`.
//!
//! An ellipse has no single radius, and its parameter is not an angle, so
//! the closed form does not carry over — a step of `Δt` covers a different
//! amount of arc depending on where it is taken. What does hold for any
//! parameterisation is that a chord spanning `Δt` departs from the curve by
//! at most `‖P″‖·Δt²/8`, which for an ellipse bounds the step at
//! `√(8·tolerance/major)`. It over-samples the flatter stretches, which is
//! the safe direction to be wrong in, and on a circle it agrees with the
//! closed form to within a segment.
//!
//! A NURBS curve has neither, and is cut by subdivision instead: a span is
//! kept whole while its midpoint lies within the tolerance of its own chord,
//! and halved when it does not. That measures the actual departure rather
//! than bounding it, so a spline is cut finely exactly where it bends.

use super::curve::{Curve, EllipseArc};
use super::nurbs::NurbsCurve;
use super::vec::Vec2;
use super::Ellipse;
use crate::tessellation::{LimitReason, TessellationLimit, MAXIMUM_SPLINE_POINTS};
use std::f64::consts::TAU;

/// No curved span is cut into fewer pieces than this, however slack the
/// tolerance.
///
/// Without a floor a whole circle collapses to a triangle as soon as the
/// tolerance exceeds its radius, and a shape that coarse stops reading as
/// the thing it is.
const MINIMUM_SEGMENTS: usize = 8;

/// Nor into more than this, however tight.
///
/// A tolerance of nothing — or a curve whose radius rounds to nothing — asks
/// for an unbounded number of points, and the caller downstream is usually a
/// vertex buffer. The cap is high enough that reaching it means the request
/// was unreasonable rather than merely demanding.
pub(crate) const MAXIMUM_SEGMENTS: usize = 16_384;

/// How deep the angular subdivision will go before accepting a span.
///
/// Each level halves the span, so this is a floor on span size of 2⁻¹⁶ of the
/// domain. A span still turning past the angle there has a cusp in it, and
/// cutting further only spends points on something no angle will satisfy. The
/// angular walk has no point budget, so this is what bounds it.
const MAX_DEPTH: u32 = 16;

impl Curve {
    /// Samples the curve so its direction changes by at most `max_angle`
    /// radians across each segment.
    ///
    /// A spline's true break is not bridged: the left branch ends on its own
    /// end point, then a NaN pair separates it from the right branch.
    pub fn tessellate_angle(&self, max_angle: f64) -> Vec<[f64; 2]> {
        let max_angle = crate::tessellation::angle(max_angle);
        match self {
            Self::Line(line) => vec![line.start, line.end],
            Self::Ray(_) | Self::XLine(_) => vec![self.point_at(0.0), self.point_at(1.0)],
            Self::Circle(_) => sample_uniformly(self, angular_steps(TAU, max_angle)),
            Self::Arc(arc) => sample_uniformly(self, angular_steps(arc.sweep(), max_angle)),
            Self::Ellipse(_) => angular_curve(self, &[0.0, 1.0], &[], max_angle, 0),
            Self::Polyline(_) => self.polyline_angle(max_angle),
            Self::Nurbs(curve) => {
                let wrapped = Self::Nurbs(curve.clone());
                angular_curve(
                    &wrapped,
                    &span_boundaries(curve),
                    &curve.discontinuity_left_limits(),
                    max_angle,
                    2,
                )
            }
        }
    }

    fn polyline_angle(&self, max_angle: f64) -> Vec<[f64; 2]> {
        let Self::Polyline(polyline) = self else {
            return Vec::new();
        };
        let count = polyline.vertices.len();
        let segments = if polyline.closed {
            count
        } else {
            count.saturating_sub(1)
        };
        if segments == 0 {
            return polyline.vertices.iter().map(|vertex| vertex.position).collect();
        }
        let mut out = Vec::new();
        for index in 0..segments {
            let next = (index + 1) % count;
            let mut points = match polyline.segment_arc(index) {
                Some(arc) => arc.tessellate_angle(max_angle),
                None => vec![
                    polyline.vertices[index].position,
                    polyline.vertices[next].position,
                ],
            };
            if let (Some(first), Some(vertex)) =
                (points.first_mut(), polyline.vertices.get(index))
            {
                *first = vertex.position;
            }
            if let (Some(last), Some(vertex)) = (
                points.last_mut(),
                polyline.vertices.get(next),
            ) {
                *last = vertex.position;
            }
            let skip = usize::from(out.last() == points.first());
            out.extend_from_slice(&points[skip..]);
        }
        out
    }

    /// Samples the curve so that no chord departs from it by more than
    /// `tolerance`, in the curve's own units.
    ///
    /// Both endpoints are included. A straight curve comes back as its two
    /// ends whatever the tolerance, since a chord of a line is the line.
    ///
    /// A non-positive or non-finite tolerance is treated as "as fine as the
    /// limits allow" rather than rejected, so a caller that computed one from a
    /// zoom level does not have to guard the degenerate frame.
    ///
    /// A spline's true break (a knot where its left and right branches do not
    /// meet) is not bridged: the left branch ends on its own end point, then a
    /// NaN pair separates it from the right branch, which starts at the knot.
    ///
    /// This returns the points even when a limit stops the tessellation short
    /// of the tolerance. The points still run from the curve's start to its
    /// end, but the spans a limit left unsplit may depart from their chords by
    /// more than the tolerance. Use
    /// [`tessellate_within_checked`](Self::tessellate_within_checked) to learn
    /// whether it did.
    pub fn tessellate_within(&self, tolerance: f64) -> Vec<[f64; 2]> {
        self.tessellate_within_checked(tolerance)
            .unwrap_or_else(|limit| limit.points)
    }

    /// As [`tessellate_within`](Self::tessellate_within), but a limit that
    /// stops the tessellation short of the tolerance is an `Err` that names
    /// it, carrying the points produced so far.
    pub fn tessellate_within_checked(
        &self,
        tolerance: f64,
    ) -> Result<Vec<[f64; 2]>, TessellationLimit<[f64; 2]>> {
        match self {
            Self::Line(line) => Ok(vec![line.start, line.end]),
            Self::Ray(_) | Self::XLine(_) => Ok(vec![self.point_at(0.0), self.point_at(1.0)]),
            Self::Circle(circle) => {
                sampled_within(self, circular_steps(circle.radius, TAU, tolerance))
            }
            Self::Arc(arc) => {
                sampled_within(self, circular_steps(arc.radius, arc.sweep(), tolerance))
            }
            Self::Ellipse(arc) => sampled_within(self, ellipse_steps(arc, tolerance)),
            Self::Polyline(_) => self.polyline_within(tolerance),
            Self::Nurbs(curve) => nurbs_within(curve, tolerance),
        }
    }

    /// A polyline, each of its segments held to the tolerance in turn.
    ///
    /// Done through [`segments`](Self::segments) rather than by walking the
    /// vertices so that a bulged span is an [`Arc`] here too, and gets the
    /// same closed-form step as a standalone one.
    ///
    /// The joints are then pinned back to the stored vertices. An arc span is
    /// reconstructed from its bulge, so its ends land a rounding away from
    /// the vertex they were built from; left alone, a closed loop does not
    /// quite close and a boundary traced through it leaks.
    fn polyline_within(
        &self,
        tolerance: f64,
    ) -> Result<Vec<[f64; 2]>, TessellationLimit<[f64; 2]>> {
        let Self::Polyline(polyline) = self else {
            return Ok(Vec::new());
        };
        if polyline.vertices.len() < 2 {
            return Ok(polyline.vertices.iter().map(|vertex| vertex.position).collect());
        }
        let count = polyline.vertices.len();
        let mut out: Vec<[f64; 2]> = Vec::new();
        let mut limit = None;
        for (index, segment) in self.segments().into_iter().enumerate() {
            let mut points = match segment.tessellate_within_checked(tolerance) {
                Ok(points) => points,
                Err(stopped) => {
                    limit.get_or_insert(stopped.reason);
                    stopped.points
                }
            };
            // A clockwise bulge is stored as a counter-clockwise arc from its end
            // vertex back to its start, so its samples run against travel.
            if polyline.segment_arc(index).is_some_and(|arc| arc.sweep < 0.0) {
                points.reverse();
            }
            if let (Some(first), Some(vertex)) =
                (points.first_mut(), polyline.vertices.get(index))
            {
                *first = vertex.position;
            }
            if let (Some(last), Some(vertex)) = (
                points.last_mut(),
                polyline.vertices.get((index + 1) % count.max(1)),
            ) {
                *last = vertex.position;
            }
            // Consecutive segments share a vertex; emitting it twice would put
            // a zero-length piece into whatever consumes the result.
            let skip = usize::from(out.last() == points.first());
            out.extend_from_slice(&points[skip..]);
        }
        match limit {
            None => Ok(out),
            Some(reason) => Err(TessellationLimit {
                reason,
                points: out,
            }),
        }
    }
}

/// Samples uniformly in `steps` chords, or reports the cap when `steps` is one.
fn sampled_within(
    curve: &Curve,
    steps: Result<usize, LimitReason>,
) -> Result<Vec<[f64; 2]>, TessellationLimit<[f64; 2]>> {
    match steps {
        Ok(steps) => Ok(sample_uniformly(curve, steps)),
        Err(reason) => Err(TessellationLimit {
            reason,
            points: sample_uniformly(curve, MAXIMUM_SEGMENTS),
        }),
    }
}

fn angular_steps(sweep: f64, max_angle: f64) -> usize {
    // A density request is bounded by the same maximum as a tolerance request.
    ((sweep.abs() / max_angle).ceil().max(1.0) as usize).min(MAXIMUM_SEGMENTS)
}

/// The angular samples of `curve` over the spans between `boundaries`.
///
/// `breaks` are the true discontinuities among them, each with the left-hand
/// end point of the span before it. The span ends at that left end, then a
/// break separates it from the right-hand branch that starts the next span.
fn angular_curve(
    curve: &Curve,
    boundaries: &[f64],
    breaks: &[(f64, [f64; 2])],
    max_angle: f64,
    minimum_depth: u32,
) -> Vec<[f64; 2]> {
    let Some(first) = boundaries.first().copied() else {
        return Vec::new();
    };
    let mut out = vec![curve.point_at(first)];
    for pair in boundaries.windows(2) {
        subdivide_angle(
            curve,
            pair[0],
            pair[1],
            max_angle,
            minimum_depth,
            0,
            &mut out,
        );
        if let Some((_, left)) = breaks.iter().find(|(at, _)| *at == pair[1]) {
            // The last sample of the span is the right-hand end at the break;
            // replace it with the left-hand end and restart on the right.
            out.pop();
            out.push(*left);
            out.push([f64::NAN; 2]);
            out.push(curve.point_at(pair[1]));
        }
    }
    out
}

fn subdivide_angle(
    curve: &Curve,
    from: f64,
    to: f64,
    max_angle: f64,
    minimum_depth: u32,
    depth: u32,
    out: &mut Vec<[f64; 2]>,
) {
    let directions = [0.0, 0.125, 0.25, 0.375, 0.5, 0.625, 0.75, 0.875, 1.0]
        .map(|unit| curve.tangent_at(from + (to - from) * unit));
    let split = depth < minimum_depth
        || crate::tessellation::max_direction_angle(&directions) > max_angle;
    if split && depth < MAX_DEPTH {
        let middle = 0.5 * (from + to);
        subdivide_angle(
            curve,
            from,
            middle,
            max_angle,
            minimum_depth,
            depth + 1,
            out,
        );
        subdivide_angle(
            curve,
            middle,
            to,
            max_angle,
            minimum_depth,
            depth + 1,
            out,
        );
    } else {
        out.push(curve.point_at(to));
    }
}

/// Evaluates the curve at `steps + 1` evenly spaced parameters.
fn sample_uniformly(curve: &Curve, steps: usize) -> Vec<[f64; 2]> {
    (0..=steps)
        .map(|i| curve.point_at(i as f64 / steps as f64))
        .collect()
}

/// Whether a tolerance is one this module can work to.
///
/// NaN falls out through `is_finite`, so the caller that computed a tolerance
/// from a zoom level does not have to guard the degenerate frame.
fn usable(tolerance: f64) -> bool {
    tolerance.is_finite() && tolerance > 0.0
}

/// The number of chords a sweep of `sweep` radians on a circle of `radius`
/// needs to stay within `tolerance`, or the cap that stops it.
fn circular_steps(radius: f64, sweep: f64, tolerance: f64) -> Result<usize, LimitReason> {
    let cap = LimitReason::SegmentCap {
        limit: MAXIMUM_SEGMENTS,
    };
    let radius = radius.abs();
    let sweep = sweep.abs();
    // A tolerance that is not usable, infinite included, asks for the finest
    // circle the cap allows. It is tested first, since an infinite tolerance
    // would otherwise satisfy the radius test below.
    if !usable(tolerance) {
        return Err(cap);
    }
    if radius <= tolerance {
        // The curve is smaller than the tolerance, so any chord already
        // satisfies it: the floor is enough. A tiny fillet in a drawing
        // measured in metres is the common case.
        return Ok(MINIMUM_SEGMENTS);
    }
    // sag = r(1 − cos(θ/2)) ≤ tolerance  ⟹  θ ≤ 2·acos(1 − tolerance/r)
    let step = 2.0 * (1.0 - tolerance / radius).clamp(-1.0, 1.0).acos();
    if step <= 0.0 {
        return Err(cap);
    }
    let needed = (sweep / step).ceil() as usize;
    if needed > MAXIMUM_SEGMENTS {
        return Err(cap);
    }
    Ok(needed.max(MINIMUM_SEGMENTS))
}

/// An ellipse, bounded by how fast its parameterisation can turn.
///
/// The circle's closed form does not carry over: an ellipse's parameter is
/// not an angle, so a step of `Δt` sweeps a different amount of arc depending
/// on where along the ellipse it is taken. Reading the radius of curvature as
/// if it were an angular step under-samples the tight ends badly — a 100 × 5
/// ellipse came out with twelve segments where it needs two hundred.
///
/// The bound that does hold for any parameterisation: a chord spanning `Δt`
/// departs from the curve by at most `‖P″‖·Δt²/8`. For `P(t) = (a·cos t,
/// b·sin t)` the second derivative is `(−a·cos t, −b·sin t)`, never longer
/// than the major radius, so `Δt ≤ √(8·tolerance/a)`.
///
/// The same bound applied to a circle agrees with its closed form to within
/// a segment, which is the check that it is tight rather than merely safe.
fn ellipse_steps(arc: &EllipseArc, tolerance: f64) -> Result<usize, LimitReason> {
    let cap = LimitReason::SegmentCap {
        limit: MAXIMUM_SEGMENTS,
    };
    let Ellipse {
        major_radius,
        minor_radius,
        ..
    } = arc.ellipse;
    let curvature = major_radius.abs().max(minor_radius.abs());
    let sweep = arc.sweep().abs();
    // A collapsed ellipse is a segment traced back and forth: there is no
    // curvature to resolve, so the floor stands.
    if curvature <= 0.0 {
        return Ok(MINIMUM_SEGMENTS);
    }
    if !usable(tolerance) {
        return Err(cap);
    }
    let step = (8.0 * tolerance / curvature).sqrt();
    if step <= 0.0 {
        return Err(cap);
    }
    let needed = (sweep / step).ceil() as usize;
    if needed > MAXIMUM_SEGMENTS {
        return Err(cap);
    }
    Ok(needed.max(MINIMUM_SEGMENTS))
}

/// A NURBS curve cut where it actually bends.
///
/// The knot values come first, since a curve is only as smooth as its knots
/// and a corner between spans must land on a point rather than inside a
/// chord. Each span is then subdivided until its midpoint sits within the
/// tolerance of its chord.
fn nurbs_within(
    curve: &NurbsCurve,
    tolerance: f64,
) -> Result<Vec<[f64; 2]>, TessellationLimit<[f64; 2]>> {
    // The chord measure cannot resolve better than the rounding of the
    // coordinates themselves, so a tolerance below that floor is raised to it.
    // A tolerance that is not usable asks for as fine as that allows.
    let scale = curve
        .control_points()
        .iter()
        .flatten()
        .fold(0.0_f64, |largest, value| largest.max(value.abs()));
    let floor = 64.0 * f64::EPSILON * scale;
    let tolerance = if usable(tolerance) {
        tolerance.max(floor)
    } else {
        floor
    };
    let mut out = vec![curve.point_at(0.0)];
    let breaks = curve.discontinuity_left_limits();
    let mut limit = None;
    for pair in span_boundaries(curve).windows(2) {
        let (from, to) = (pair[0], pair[1]);
        let left = breaks.iter().find(|(at, _)| *at == to).map(|(_, left)| *left);
        let end = left.unwrap_or_else(|| curve.point_at(to));
        subdivide(curve, from, to, end, tolerance, 0, &mut out, &mut limit);
        // Every span ends on its own end point, even one the point budget
        // stopped short of splitting.
        if out.last() != Some(&end) {
            out.push(end);
        }
        if left.is_some() {
            // A true break: the left branch ended at `left`, and the right
            // branch starts at the knot. Nothing joins them.
            out.push([f64::NAN; 2]);
            out.push(curve.point_at(to));
        }
    }
    match limit {
        None => Ok(out),
        Some(reason) => Err(TessellationLimit {
            reason,
            points: out,
        }),
    }
}

/// The curve's own parameter breaks, in `0..=1`, ends included.
fn span_boundaries(curve: &NurbsCurve) -> Vec<f64> {
    let (start, end) = curve.domain();
    let width = end - start;
    let mut values: Vec<f64> = vec![0.0];
    if width > 0.0 {
        for knot in curve.knots() {
            let normalised = (knot - start) / width;
            if normalised > 1e-12 && normalised < 1.0 - 1e-12 {
                let last = *values.last().expect("seeded with zero");
                if normalised - last > 1e-12 {
                    values.push(normalised);
                }
            }
        }
    }
    values.push(1.0);
    values
}

/// Appends the points of `from..=to`, excluding `from`, cutting where the
/// curve leaves its own chord by more than `tolerance`.
///
/// `to_point` is where the span ends on its own side of the knot: the curve's
/// value at `to` for an ordinary knot, and the left-hand end for a break. The
/// last point appended for the span is `to_point` whenever the walk reaches
/// it.
///
/// A span is split until its midpoint is within tolerance, down to the
/// parameter's own resolution: a span whose midpoint can no longer be
/// separated from its ends stops there, and only one that still departs from
/// its chord at that resolution is a `DepthLimit`. Once the point budget is
/// spent, no span is split: the walk records `PointBudget` and leaves the rest
/// to the caller, which adds each span's end.
fn subdivide(
    curve: &NurbsCurve,
    from: f64,
    to: f64,
    to_point: [f64; 2],
    tolerance: f64,
    depth: u32,
    out: &mut Vec<[f64; 2]>,
    limit: &mut Option<LimitReason>,
) {
    if out.len() >= MAXIMUM_SPLINE_POINTS {
        limit.get_or_insert(LimitReason::PointBudget {
            limit: MAXIMUM_SPLINE_POINTS,
        });
        return;
    }
    let middle = 0.5 * (from + to);
    let start = Vec2::from(curve.point_at(from));
    let end = Vec2::from(to_point);
    let within = curve.point_at(middle);
    let flat = Vec2::from(within).distance_to_segment(start, end) <= tolerance;
    let separable = middle > from && middle < to;
    // Two levels are forced whatever the measurement. A span whose midpoint
    // happens to fall on its chord is not necessarily straight — an S-shaped
    // one crosses there — and stopping on that coincidence would flatten the
    // bend on either side of it.
    if (depth >= 2 && flat) || !separable {
        out.push(to_point);
        if !flat {
            // Still off its chord where the parameter can no longer be split:
            // the walk goes on, and the caller is told.
            limit.get_or_insert(LimitReason::DepthLimit);
        }
        return;
    }
    subdivide(curve, from, middle, within, tolerance, depth + 1, out, limit);
    subdivide(curve, middle, to, to_point, tolerance, depth + 1, out, limit);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::curve::{Arc, Circle};
    use crate::geom2d::polyline::{Polyline, PolylineVertex};
    use crate::geom2d::{Line, NurbsCurve};
    use std::f64::consts::{FRAC_PI_2, PI};

    /// The largest distance any sampled chord's midpoint sits from the curve,
    /// measured against the curve itself rather than against another sampling
    /// of it.
    fn worst_sag(curve: &Curve, points: &[[f64; 2]]) -> f64 {
        points
            .windows(2)
            .map(|pair| {
                let middle = Vec2::from(pair[0]).lerp(Vec2::from(pair[1]), 0.5);
                let on_curve = Vec2::from(curve.point_at(curve.parameter_at(middle.to_array())));
                middle.distance(on_curve)
            })
            .fold(0.0, f64::max)
    }

    fn circle(radius: f64) -> Curve {
        Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius,
        })
    }

    #[test]
    fn a_chord_never_sags_further_than_asked() {
        for radius in [0.5, 10.0, 1_000.0, 40_000.0] {
            for tolerance in [1.0, 0.05, 0.001] {
                let curve = circle(radius);
                let points = curve.tessellate_within(tolerance);
                assert!(
                    points.len() <= MAXIMUM_SEGMENTS,
                    "r={radius} tol={tolerance} needs the cap; \
                     that case belongs in the cap test"
                );
                let sag = worst_sag(&curve, &points);
                assert!(
                    sag <= tolerance * 1.000_001,
                    "r={radius} tol={tolerance}: sagged {sag} over {} points",
                    points.len()
                );
            }
        }
    }

    #[test]
    fn the_cap_is_what_stops_an_unreasonable_request() {
        // A quarter-million-unit radius held to a millimetre wants some
        // thirty-five thousand chords. The cap refuses and names itself, so a
        // caller that needs the tolerance sees the limit instead of a coarse
        // polyline that looks finished (K3-019).
        let curve = circle(250_000.0);
        match curve.tessellate_within_checked(0.001) {
            Err(limit) => {
                assert_eq!(
                    limit.reason,
                    LimitReason::SegmentCap {
                        limit: MAXIMUM_SEGMENTS
                    }
                );
                assert_eq!(limit.points.len(), MAXIMUM_SEGMENTS + 1);
            }
            Ok(points) => panic!("the cap was not reported: {} points", points.len()),
        }
    }

    #[test]
    fn a_bigger_circle_gets_more_points_at_the_same_tolerance() {
        // The whole reason for this over a fixed density: the two would
        // otherwise come back with identical polylines.
        let small = circle(1.0).tessellate_within(0.01).len();
        let large = circle(10_000.0).tessellate_within(0.01).len();
        assert!(large > small * 50, "{small} vs {large}");
    }

    #[test]
    fn a_slacker_tolerance_gets_fewer_points() {
        let fine = circle(100.0).tessellate_within(0.001).len();
        let coarse = circle(100.0).tessellate_within(0.5).len();
        assert!(fine > coarse * 10, "{fine} vs {coarse}");
    }

    #[test]
    fn a_curve_smaller_than_the_tolerance_still_looks_round() {
        // A millimetre fillet in a drawing measured in metres. Any chord
        // already satisfies the tolerance, so nothing but the floor stops it
        // collapsing to a triangle.
        let points = circle(0.001).tessellate_within(1.0);
        assert_eq!(points.len(), MINIMUM_SEGMENTS + 1);
    }

    #[test]
    fn a_degenerate_tolerance_is_capped_rather_than_unbounded() {
        for tolerance in [0.0, -1.0, f64::NAN] {
            let limit = circle(10.0)
                .tessellate_within_checked(tolerance)
                .expect_err("a degenerate tolerance reports the cap");
            assert_eq!(
                limit.reason,
                LimitReason::SegmentCap {
                    limit: MAXIMUM_SEGMENTS
                },
                "tolerance {tolerance}"
            );
            assert_eq!(limit.points.len(), MAXIMUM_SEGMENTS + 1, "tolerance {tolerance}");
        }
    }

    #[test]
    fn a_straight_curve_is_two_points_however_fine_the_tolerance() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [1_000.0, 500.0],
        });
        assert_eq!(line.tessellate_within(1e-12).len(), 2);
    }

    #[test]
    fn an_arc_spends_points_only_on_the_sweep_it_has() {
        let quarter = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 100.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let whole = circle(100.0);
        let (a, b) = (
            quarter.tessellate_within(0.01).len(),
            whole.tessellate_within(0.01).len(),
        );
        // A quarter turn, so roughly a quarter of the points, give or take
        // the endpoint each carries.
        assert!((a as f64 - b as f64 / 4.0).abs() < 4.0, "{a} vs {b}");
    }

    #[test]
    fn an_ellipse_is_held_to_its_tightest_bend() {
        let arc = EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 100.0,
                minor_radius: 5.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        };
        let curve = Curve::Ellipse(arc);
        let tolerance = 0.01;
        let points = curve.tessellate_within(tolerance);
        // Measured by a local search around each midpoint, not by scanning a
        // fixed sampling of the whole ellipse: at these proportions the
        // curve runs at eighty-odd units of length per unit of parameter, so
        // a global scan fine enough to resolve a hundredth of a unit would
        // need hundreds of thousands of points — and a coarser one reports
        // its own spacing as the answer. `parameter_at` is no good either;
        // the tight ends are where inverting it is least well conditioned,
        // so it would be measuring itself.
        let at = |t: f64| Vec2::new(100.0 * t.cos(), 5.0 * t.sin());
        for pair in points.windows(2) {
            let middle = Vec2::from(pair[0]).lerp(Vec2::from(pair[1]), 0.5);
            let guess = (middle.y / 5.0).atan2(middle.x / 100.0);
            let sag = (0..=4_000)
                .map(|i| {
                    let t = guess - 0.05 + 0.1 * (i as f64 / 4_000.0);
                    middle.distance(at(t))
                })
                .fold(f64::INFINITY, f64::min);
            assert!(sag <= tolerance * 1.05, "{middle:?} sagged {sag}");
        }
    }

    #[test]
    fn the_ellipse_bound_agrees_with_the_circle_it_degenerates_to() {
        // The check that the second-derivative bound is tight rather than
        // merely safe: on a circle it must land within a segment of the
        // closed-form answer, not several times it.
        let radius = 100.0;
        let tolerance = 0.01;
        let as_circle = circle(radius).tessellate_within(tolerance).len();
        let as_ellipse = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: radius,
                minor_radius: radius,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        })
        .tessellate_within(tolerance)
        .len();
        assert!(
            (as_circle as i64 - as_ellipse as i64).abs() <= 2,
            "{as_circle} vs {as_ellipse}"
        );
    }

    #[test]
    fn a_polyline_holds_each_of_its_segments_and_shares_their_vertices() {
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex {
                    position: [0.0, 0.0],
                    bulge: 0.0,
                },
                PolylineVertex {
                    position: [100.0, 0.0],
                    bulge: 1.0,
                },
                PolylineVertex {
                    position: [200.0, 0.0],
                    bulge: 0.0,
                },
            ],
            closed: false,
        });
        let points = polyline.tessellate_within(0.01);
        // The straight run contributes two points, the semicircle many.
        assert!(points.len() > 20, "{}", points.len());
        // No vertex appears twice in a row where two segments meet.
        for pair in points.windows(2) {
            assert!(pair[0] != pair[1], "duplicated {:?}", pair[0]);
        }
        assert_eq!(points.first(), Some(&[0.0, 0.0]));
        assert_eq!(points.last(), Some(&[200.0, 0.0]));
    }

    /// A NURBS half-circle, which has a known answer to measure against.
    fn nurbs_arc() -> NurbsCurve {
        let weight = (FRAC_PI_2 / 2.0).cos();
        NurbsCurve::new(
            2,
            vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            Some(vec![1.0, weight, 1.0]),
        )
        .expect("a valid rational quarter circle")
    }

    #[test]
    fn a_spline_is_cut_where_it_bends() {
        let curve = nurbs_arc();
        let tolerance = 0.05;
        let points = Curve::Nurbs(curve).tessellate_within(tolerance);
        // Every chord midpoint should be within tolerance of the true circle
        // of radius 100 the rational quarter traces.
        for pair in points.windows(2) {
            let middle = Vec2::from(pair[0]).lerp(Vec2::from(pair[1]), 0.5);
            let error = (middle.length() - 100.0).abs();
            assert!(error <= tolerance * 1.5, "{middle:?} off by {error}");
        }
    }

    #[test]
    fn a_spline_spends_fewer_points_when_the_tolerance_is_slack() {
        let fine = Curve::Nurbs(nurbs_arc()).tessellate_within(0.001).len();
        let coarse = Curve::Nurbs(nurbs_arc()).tessellate_within(1.0).len();
        assert!(fine > coarse, "{fine} vs {coarse}");
        assert!(coarse >= 5, "two forced levels leave at least four spans");
    }

    #[test]
    fn a_spline_keeps_both_ends() {
        let curve = nurbs_arc();
        let points = Curve::Nurbs(curve.clone()).tessellate_within(0.01);
        assert_eq!(points.first(), Some(&curve.point_at(0.0)));
        assert_eq!(points.last(), Some(&curve.point_at(1.0)));
    }

    #[test]
    fn survey_coordinates_are_sampled_as_finely_as_local_ones() {
        // The same circle, once near the origin and once at a UTM easting.
        // A tolerance is a length, so the two must come back with the same
        // number of points.
        let local = circle(50.0).tessellate_within(0.01).len();
        let remote = Curve::Circle(Circle {
            centre: [512_345.678, 4_512_345.678],
            radius: 50.0,
        })
        .tessellate_within(0.01)
        .len();
        assert_eq!(local, remote);
    }

    #[test]
    fn a_half_turn_of_a_big_arc_matches_the_hand_computation() {
        // r = 1000, tol = 0.1 ⟹ θ = 2·acos(1 − 1e-4) ≈ 0.028284, and π/θ
        // rounds up to 112.
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 1_000.0,
            start_angle: 0.0,
            end_angle: PI,
        });
        assert_eq!(arc.tessellate_within(0.1).len(), 112 + 1);
    }

    #[test]
    fn a_clockwise_bulge_tessellates_in_travel_order() {
        // From (0,0) to (2,0) clockwise over the top of the unit circle at
        // (1,0). Travel runs from angle pi down to angle 0 about that centre.
        let chain = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::curved([0.0, 0.0], -1.0),
                PolylineVertex::straight([2.0, 0.0]),
            ],
            closed: false,
        });
        let points = chain.tessellate_within(0.01);
        assert_eq!(points.first(), Some(&[0.0, 0.0]));
        assert_eq!(points.last(), Some(&[2.0, 0.0]));
        let mut previous = PI;
        for point in &points {
            let offset = [point[0] - 1.0, point[1]];
            assert!((offset[0].hypot(offset[1]) - 1.0).abs() < 1e-9, "{point:?} off the arc");
            let angle = offset[1].atan2(offset[0]);
            assert!(angle <= previous + 1e-12, "angle {angle} rises after {previous}");
            previous = angle;
        }
    }

    #[test]
    fn an_angular_density_request_is_capped_at_the_maximum_segment_count() {
        // A density of 1e5 segments per radian asks for about 6e5 chords on a
        // full circle. The cap is the documented maximum, so the answer is
        // bounded. (A much larger request would be far too big to test.)
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 10.0,
        });
        assert_eq!(circle.tessellate(1e5).len(), MAXIMUM_SEGMENTS + 1);
    }

    #[test]
    fn an_infinite_tolerance_asks_for_the_finest_circle_the_cap_allows() {
        // The contract: a tolerance that is not usable means as fine as the cap
        // allows. An infinite one must not be read as the coarsest request.
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 10.0,
        });
        assert_eq!(
            circle.tessellate_within(f64::INFINITY).len(),
            MAXIMUM_SEGMENTS + 1
        );
    }

    /// A spline with a true break at the knot 0.5: the left branch ends at
    /// (2, 0) and the right branch starts at (3, 0). Nothing may bridge them.
    fn broken_spline() -> NurbsCurve {
        NurbsCurve::new_strict(
            2,
            vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0], [3.0, 0.0], [4.0, 2.0], [5.0, 0.0]],
            vec![0.0, 0.0, 0.0, 0.5, 0.5, 0.5, 1.0, 1.0, 1.0],
            vec![1.0; 6],
        )
        .expect("a valid spline with a break")
    }

    /// The index of the break in `points`, which must sit between the left
    /// branch's end and the right branch's start with nothing else between.
    fn assert_break_between_branches(points: &[[f64; 2]]) {
        let left = points
            .iter()
            .position(|p| *p == [2.0, 0.0])
            .expect("the left branch ends at its own end point");
        assert!(
            points[left + 1].iter().any(|v| v.is_nan()),
            "a chord bridges the break: {:?}",
            &points[left..left + 2]
        );
        let restart = points[left + 2];
        assert!(
            (restart[0] - 3.0).abs() < 1e-9 && restart[1].abs() < 1e-9,
            "the right branch restarts at {restart:?}"
        );
    }

    #[test]
    fn a_spline_break_is_a_break_not_a_chord() {
        let curve = Curve::Nurbs(broken_spline());
        assert_break_between_branches(&curve.tessellate_within(1e-3));
    }

    #[test]
    fn a_spline_break_is_a_break_in_the_density_tessellation() {
        assert_break_between_branches(&broken_spline().tessellate(8));
    }

    #[test]
    fn a_spline_break_is_a_break_in_the_angular_tessellation() {
        let curve = Curve::Nurbs(broken_spline());
        assert_break_between_branches(&curve.tessellate_angle(crate::tessellation::DEFAULT_ANGLE));
    }

    /// A cubic with a real cusp at `0.5`: the derivative vanishes there and
    /// the curve turns back on itself. About a hundred units across.
    fn cusp() -> NurbsCurve {
        NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [100.0, 100.0], [0.0, 100.0], [100.0, 0.0]],
            Vec::new(),
            None,
        )
        .expect("a valid cubic cusp")
    }

    /// The farthest the curve strays from the polyline through `points`,
    /// judged at `samples` evenly spaced parameters.
    ///
    /// Judged from the curve rather than from the chords' own parameters: at a
    /// cusp the two branches nearly coincide, so a chord end's parameter cannot
    /// be recovered from its position, and the midpoint of the ends' parameters
    /// may land on the wrong branch.
    fn worst_stray(curve: &NurbsCurve, points: &[[f64; 2]], samples: usize) -> f64 {
        (0..=samples)
            .map(|step| {
                let on_curve = Vec2::from(curve.point_at(step as f64 / samples as f64));
                points
                    .windows(2)
                    .map(|pair| {
                        on_curve.distance_to_segment(Vec2::from(pair[0]), Vec2::from(pair[1]))
                    })
                    .fold(f64::INFINITY, f64::min)
            })
            .fold(0.0, f64::max)
    }

    #[test]
    fn a_cusp_is_walked_to_the_tolerance_and_keeps_its_end() {
        let curve = cusp();
        for tolerance in [1e-6, 1e-9] {
            let points = Curve::Nurbs(curve.clone())
                .tessellate_within_checked(tolerance)
                .unwrap_or_else(|limit| panic!("tolerance {tolerance}: {}", limit.reason));
            assert_eq!(points.last(), Some(&curve.point_at(1.0)));
            let stray = worst_stray(&curve, &points, 20_000);
            assert!(
                stray <= tolerance * 1.01 + 1e-12,
                "tolerance {tolerance}: the curve strays {stray} from the chords"
            );
        }
    }

    #[test]
    fn a_spline_past_the_point_budget_is_refused_not_cut_short() {
        // A cubic zig-zag over 301 control points: 298 curved spans. A zero
        // tolerance is raised only to the rounding floor, which these spans
        // cannot reach, so the walk runs into the budget.
        let controls: Vec<[f64; 2]> = (0..301)
            .map(|i| [i as f64, if i % 2 == 0 { 0.0 } else { 1.0 }])
            .collect();
        let nurbs = NurbsCurve::new(3, controls, Vec::new(), None).expect("a valid zig-zag spline");
        let curve = Curve::Nurbs(nurbs.clone());
        let limit = curve
            .tessellate_within_checked(0.0)
            .expect_err("the budget is reached");
        assert!(matches!(limit.reason, LimitReason::PointBudget { .. }));
        assert!(!limit.points.is_empty());
        // The walk keeps going past the budget: it still ends on the curve's end,
        // and every interior knot's point is present.
        assert_eq!(limit.points.last(), Some(&nurbs.point_at(1.0)));
        let (start, end) = nurbs.domain();
        for knot in nurbs.knots().iter().copied().filter(|k| *k > start && *k < end) {
            let expected = nurbs.point_at((knot - start) / (end - start));
            assert!(
                limit.points.iter().any(|p| {
                    (p[0] - expected[0]).hypot(p[1] - expected[1]) <= 1e-9
                }),
                "the knot at {knot} is missing from the points"
            );
        }
        // Past the budget only span ends are added, one per remaining span.
        assert!(
            limit.points.len()
                <= crate::tessellation::MAXIMUM_SPLINE_POINTS + nurbs.knots().len()
        );
        // The infallible call returns the same complete points.
        assert_eq!(curve.tessellate_within(0.0), limit.points);
    }

    #[test]
    fn a_circle_past_the_chord_cap_says_so() {
        let limit = circle(250_000.0)
            .tessellate_within_checked(0.001)
            .expect_err("the cap is reached");
        assert_eq!(
            limit.reason,
            LimitReason::SegmentCap {
                limit: MAXIMUM_SEGMENTS
            }
        );
        assert_eq!(limit.points.len(), MAXIMUM_SEGMENTS + 1);
    }

    #[test]
    fn a_degenerate_tolerance_is_reported_as_a_limit() {
        for tolerance in [0.0, -1.0, f64::NAN] {
            assert!(
                circle(10.0).tessellate_within_checked(tolerance).is_err(),
                "tolerance {tolerance} is not met and must say so"
            );
        }
    }
}
