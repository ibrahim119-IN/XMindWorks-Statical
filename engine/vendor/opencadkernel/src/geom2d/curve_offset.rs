//! The parallel offset of a smooth curve, as a spline.
//!
//! The offset of an ellipse, or of a NURBS spline, is not one of the kernel's
//! own curve kinds: a Lamé curve in the first case, an arbitrary spline in the
//! second. The offset is therefore evaluated exactly, point and unit normal
//! from the source's own derivative at every parameter, and a cubic spline is
//! fitted through those points. Sampling refines until the spline is within
//! half of the caller's precision of the true offset at the midpoint and
//! quarter points of every interval between fit points.
//!
//! That bound is a sampled one, not a certified one: it is checked at those
//! three points per interval, and the error between two checks is only as small
//! as the fit makes it, which is measured rather than proved. The tolerance is
//! the drawing's own precision, passed in by the caller: a 1 km ellipse is held
//! to the same absolute tolerance as a 1 mm one, not to a fraction of its size
//! (K2-008).
//!
//! The fit grows with that precision, not with the curve's size. For reference,
//! AutoCAD 2027's own ellipse OFFSET spline deviates 4e-4 to 8.6e-4 absolute at
//! every size, with 26 control points for a 0.4 ellipse, 70 for 40, 220 for 4000
//! and 526 for 1 km. TYREX holds the drawing precision instead, so a 1 km
//! ellipse takes 8,404 fit samples at 1e-7. The sample cap is [`MAX_SAMPLES`];
//! reaching it is reported as NotConverged.
//!
//! Past the radius of curvature on the inside of a bend the offset folds over
//! itself. That is refused rather than output as a looping curve. The test is
//! the defining property of an offset: every offset point must lie exactly the
//! offset distance from the source. A point nearer some other part of the
//! source has crossed over, and the offset is refused with
//! [`OffsetSplineError::SelfIntersecting`].

use super::containment::closest_point;
use super::curve::Curve;
use super::nurbs::{NurbsCurve, Parameterization};
use super::Tolerance;

/// Intervals across the whole curve before the first fit.
const INITIAL_INTERVALS: usize = 32;

/// Most refinement rounds, each splitting every interval that is out of
/// tolerance, before the fit is given up.
const MAX_REFINEMENTS: usize = 12;

/// Most fit points a single offset may use. A 1 km ellipse at 1e-7 needs 8,404
/// (K2-008); reaching this cap is reported as NotConverged.
const MAX_SAMPLES: usize = 16384;

/// Where within an interval the fit is checked against the true offset: the
/// midpoint, and the quarter points either side of it.
const CHECK_FRACTIONS: [f64; 3] = [0.25, 0.5, 0.75];

/// Why an offset cannot be given as a spline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OffsetSplineError {
    /// Only ellipses and NURBS splines are offset this way.
    Unsupported,
    /// The distance, the point or the curve is not finite, or the curve has no
    /// size.
    Invalid,
    /// The side point is on the curve, so there is no side to offset toward.
    OnCurve,
    /// The point is off the curve but on its tangent line, so the side it lies
    /// on cannot be told.
    AmbiguousSide,
    /// The curve stops moving at some parameter, so it has no normal there.
    Cusp,
    /// At this distance the offset folds over itself. Its inside bends tighter
    /// than the offset distance.
    SelfIntersecting,
    /// The fit needed more points than allowed to meet the tolerance.
    NotConverged,
}

/// The offset of `curve` at `distance`, toward the side `side` lies on, as a
/// spline within `precision` of the true offset.
///
/// The result is closed when the source is, and otherwise covers the same
/// parameter span as the source.
pub fn offset_as_spline(
    curve: &Curve,
    distance: f64,
    side: [f64; 2],
    precision: Tolerance,
) -> Result<NurbsCurve, OffsetSplineError> {
    if !distance.is_finite() || distance <= 0.0 || !side.iter().all(|v| v.is_finite()) {
        return Err(OffsetSplineError::Invalid);
    }
    let size = characteristic_size(curve)?;
    // The drawing's own precision, not a fraction of the source's size (K2-008).
    let tolerance = precision.linear();
    // The fit is refined until its checks sit within half the tolerance. The
    // error between two checks can exceed the error at them, so the other half
    // is the room that keeps the whole curve, not only the checks, in tolerance.
    let fit_tolerance = 0.5 * tolerance;
    let closed = curve.is_closed();

    // The side is read from the nearest point on the source: its normal, and
    // which way the pick lies from it.
    let nearest = closest_point(curve, side);
    if !nearest.distance.is_finite() {
        return Err(OffsetSplineError::Invalid);
    }
    if nearest.distance <= tolerance {
        return Err(OffsetSplineError::OnCurve);
    }
    let nearest_normal = left_normal(tangent_of(curve, nearest.t, size)?);
    let across = (side[0] - nearest.point[0]) * nearest_normal[0]
        + (side[1] - nearest.point[1]) * nearest_normal[1];
    if across.abs() <= 1e-9 * nearest.distance {
        return Err(OffsetSplineError::AmbiguousSide);
    }
    let sign = if across > 0.0 { 1.0 } else { -1.0 };

    let offset_at = |t: f64| -> Result<[f64; 2], OffsetSplineError> {
        let point = curve.point_at(t);
        let normal = left_normal(tangent_of(curve, t, size)?);
        let result = [
            point[0] + sign * distance * normal[0],
            point[1] + sign * distance * normal[1],
        ];
        if result.iter().all(|v| v.is_finite()) {
            Ok(result)
        } else {
            Err(OffsetSplineError::Invalid)
        }
    };

    // Fit points at evenly spaced parameters. A closed curve does not repeat
    // its start, so its last interval wraps to the first point.
    let mut params: Vec<f64> = if closed {
        (0..INITIAL_INTERVALS)
            .map(|i| i as f64 / INITIAL_INTERVALS as f64)
            .collect()
    } else {
        (0..=INITIAL_INTERVALS)
            .map(|i| i as f64 / INITIAL_INTERVALS as f64)
            .collect()
    };

    for _ in 0..=MAX_REFINEMENTS {
        let points = params
            .iter()
            .map(|&t| offset_at(t))
            .collect::<Result<Vec<_>, _>>()?;
        let fit = if closed {
            NurbsCurve::interpolate_periodic(&points, Parameterization::Chord)
        } else {
            NurbsCurve::interpolate(&points, None, None, Parameterization::Chord)
        }
        .ok_or(OffsetSplineError::NotConverged)?;
        // Each span is one cubic Bézier of the fit: 1 control point, then 3 per
        // span. `nearest_on_span` indexes the fit that way.
        let spans = if closed { params.len() } else { params.len() - 1 };
        if fit.control_points().len() != 3 * spans + 1 {
            return Err(OffsetSplineError::NotConverged);
        }

        let mut refine = Vec::new();
        for (index, (from, to)) in intervals(&params, closed).into_iter().enumerate() {
            // The midpoint, and the quarter points either side of it: the error
            // of a cubic between fit points can peak off the midpoint.
            for fraction in CHECK_FRACTIONS {
                let at = from + fraction * (to - from);
                let true_point = offset_at(at)?;

                // An offset point must be exactly the offset distance from the
                // source. Nearer than that, another part of the source has
                // crossed over this one, and the offset loops.
                let gap = closest_point(curve, true_point).distance;
                if !gap.is_finite() {
                    return Err(OffsetSplineError::Invalid);
                }
                if (gap - distance).abs() > tolerance {
                    return Err(OffsetSplineError::SelfIntersecting);
                }

                // The check point lies between fit points `index` and
                // `index + 1`, so it is measured against that span alone.
                let on_fit = nearest_on_span(&fit, index, true_point)
                    .ok_or(OffsetSplineError::NotConverged)?;
                if on_fit > fit_tolerance {
                    refine.push(at);
                }
            }
        }
        if refine.is_empty() {
            return Ok(fit);
        }
        params.extend(refine);
        params.sort_by(f64::total_cmp);
        params.dedup();
        if params.len() > MAX_SAMPLES {
            return Err(OffsetSplineError::NotConverged);
        }
    }
    Err(OffsetSplineError::NotConverged)
}

/// The size the tolerance is relative to.
fn characteristic_size(curve: &Curve) -> Result<f64, OffsetSplineError> {
    let size = match curve {
        Curve::Ellipse(arc) => arc.ellipse.major_radius,
        Curve::Nurbs(nurbs) => {
            let points = nurbs.control_points();
            let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
            for point in points {
                for axis in 0..2 {
                    low[axis] = low[axis].min(point[axis]);
                    high[axis] = high[axis].max(point[axis]);
                }
            }
            (high[0] - low[0]).max(high[1] - low[1])
        }
        _ => return Err(OffsetSplineError::Unsupported),
    };
    if size.is_finite() && size > 0.0 {
        Ok(size)
    } else {
        Err(OffsetSplineError::Invalid)
    }
}

/// `dC/dt` on the curve, in its own parameter.
fn tangent_of(curve: &Curve, t: f64, size: f64) -> Result<[f64; 2], OffsetSplineError> {
    let tangent = match curve {
        Curve::Ellipse(arc) => {
            // The ellipse parameter runs `start..start + sweep` over `0..=1`.
            let sweep = arc.sweep();
            let derivative = arc.ellipse.derivative_at(arc.start_parameter + t * sweep);
            [derivative[0] * sweep, derivative[1] * sweep]
        }
        Curve::Nurbs(nurbs) => nurbs.derivative_at(t),
        _ => return Err(OffsetSplineError::Unsupported),
    };
    if !tangent.iter().all(|v| v.is_finite()) {
        return Err(OffsetSplineError::Invalid);
    }
    if tangent[0].hypot(tangent[1]) <= 1e-12 * size {
        return Err(OffsetSplineError::Cusp);
    }
    Ok(tangent)
}

/// The unit normal to the left of a tangent.
fn left_normal(tangent: [f64; 2]) -> [f64; 2] {
    let length = tangent[0].hypot(tangent[1]);
    [-tangent[1] / length, tangent[0] / length]
}

/// The intervals between consecutive parameters. A closed curve adds the
/// interval from its last sample back round to its first.
fn intervals(params: &[f64], closed: bool) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = params.windows(2).map(|pair| (pair[0], pair[1])).collect();
    if closed {
        if let (Some(&last), Some(&first)) = (params.last(), params.first()) {
            out.push((last, first + 1.0));
        }
    }
    out
}

/// The distance from `point` to the fit over span `index`, the piece from fit
/// point `index` to fit point `index + 1`.
///
/// The fit is a cubic Bézier over each span: its control points run 1 + 3 per
/// span, so span `index` is `control[3 * index ..= 3 * index + 3]`. Evaluating
/// that piece directly keeps each evaluation constant-time, where the spline's
/// own point evaluation checks the whole curve. The search is a coarse sweep to
/// pick the best sample, then a golden-section search within the samples either
/// side. `None` when the piece is not finite.
fn nearest_on_span(fit: &NurbsCurve, index: usize, point: [f64; 2]) -> Option<f64> {
    const SWEEP: usize = 8;
    const GOLDEN_STEPS: usize = 80;
    const RATIO: f64 = 0.618_033_988_749_894_9;
    let base = 3 * index;
    let piece = fit.control_points().get(base..base + 4)?;
    let distance = |s: f64| {
        let on = bezier_point(piece, s);
        (on[0] - point[0]).hypot(on[1] - point[1])
    };
    let at = |i: usize| i as f64 / SWEEP as f64;

    let mut best = 0;
    let mut best_distance = f64::INFINITY;
    for i in 0..=SWEEP {
        let d = distance(at(i));
        if !d.is_finite() {
            return None;
        }
        if d < best_distance {
            best = i;
            best_distance = d;
        }
    }

    let mut a = at(best.saturating_sub(1));
    let mut b = at((best + 1).min(SWEEP));
    let mut c = b - RATIO * (b - a);
    let mut d = a + RATIO * (b - a);
    let (mut fc, mut fd) = (distance(c), distance(d));
    for _ in 0..GOLDEN_STEPS {
        if fc < fd {
            b = d;
            d = c;
            fd = fc;
            c = b - RATIO * (b - a);
            fc = distance(c);
        } else {
            a = c;
            c = d;
            fc = fd;
            d = a + RATIO * (b - a);
            fd = distance(d);
        }
    }
    let refined = fc.min(fd);
    (refined.is_finite()).then(|| best_distance.min(refined))
}

/// The point at parameter `s` of the cubic Bézier with control points `piece`.
fn bezier_point(piece: &[[f64; 2]], s: f64) -> [f64; 2] {
    let u = 1.0 - s;
    let weights = [u * u * u, 3.0 * u * u * s, 3.0 * u * s * s, s * s * s];
    let mut out = [0.0; 2];
    for (weight, control) in weights.iter().zip(piece) {
        out[0] += weight * control[0];
        out[1] += weight * control[1];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::{Ellipse, EllipseArc};
    use std::f64::consts::FRAC_PI_2;

    fn full_ellipse(a: f64, b: f64) -> Curve {
        Curve::Ellipse(EllipseArc::full(Ellipse {
            centre: [0.0, 0.0],
            major_radius: a,
            minor_radius: b,
            major_axis: [1.0, 0.0],
        }))
    }

    #[test]
    fn ellipse_derivative_matches_a_difference_quotient() {
        let ellipse = Ellipse {
            centre: [1.0, -2.0],
            major_radius: 7.0,
            minor_radius: 3.0,
            major_axis: [0.6, 0.8],
        };
        let t = 0.7;
        let h = 1e-6;
        let exact = ellipse.derivative_at(t);
        let forward = ellipse.point_at(t + h);
        let backward = ellipse.point_at(t - h);
        for axis in 0..2 {
            let quotient = (forward[axis] - backward[axis]) / (2.0 * h);
            assert!((exact[axis] - quotient).abs() < 1e-7, "axis {axis}");
        }
    }

    #[test]
    fn outward_offset_of_a_full_ellipse_is_closed() {
        let curve = full_ellipse(40.0, 15.0);
        let fit = offset_as_spline(&curve, 5.0, [0.0, 100.0], Tolerance::default())
            .expect("outward offset fits");
        assert!(fit.is_closed());
    }

    /// The fit's bound is checked at three points per interval, so it is a
    /// sampled bound. Measured here at 200 parameters the fit must still sit
    /// within the stated tolerance of the true offset: a point on the offset
    /// is exactly the offset distance from the source, so its distance from
    /// the source is the error to measure.
    #[test]
    fn the_fitted_offset_of_a_large_ellipse_holds_its_tolerance_between_checks() {
        let (major, minor, distance) = (5.0e5, 2.0e5, 1.0e3);
        let curve = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: major,
                minor_radius: minor,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: std::f64::consts::TAU,
        });
        let tolerance = Tolerance::default().linear();
        let fit = offset_as_spline(&curve, distance, [0.0, minor + 1.0], Tolerance::default())
            .expect("the outward offset of a 1 km ellipse fits at the drawing precision");
        let mut worst = 0.0_f64;
        for i in 0..=200 {
            let point = fit.point_at(i as f64 / 200.0);
            let gap = closest_point(&curve, point).distance;
            worst = worst.max((gap - distance).abs());
        }
        assert!(
            worst <= tolerance,
            "the fit is {worst} from the offset, past the tolerance {tolerance}"
        );
    }

    #[test]
    fn a_quarter_turn_offset_stays_open() {
        let quarter = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 40.0,
                minor_radius: 15.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: FRAC_PI_2,
        });
        let fit = offset_as_spline(&quarter, 5.0, [44.0, 16.5], Tolerance::default())
            .expect("outward offset fits");
        assert!(!fit.is_closed());
    }

    #[test]
    fn a_point_on_the_curve_has_no_side() {
        let curve = full_ellipse(40.0, 15.0);
        assert_eq!(
            offset_as_spline(&curve, 5.0, [40.0, 0.0], Tolerance::default()),
            Err(OffsetSplineError::OnCurve)
        );
    }

    #[test]
    fn an_inward_offset_past_the_bend_is_refused() {
        let curve = full_ellipse(40.0, 15.0);
        assert_eq!(
            offset_as_spline(&curve, 20.0, [5.0, 0.0], Tolerance::default()),
            Err(OffsetSplineError::SelfIntersecting)
        );
    }

    #[test]
    fn a_line_has_no_spline_offset_here() {
        let line = Curve::Line(crate::geom2d::Line {
            start: [0.0, 0.0],
            end: [10.0, 0.0],
        });
        assert_eq!(
            offset_as_spline(&line, 2.0, [5.0, 3.0], Tolerance::default()),
            Err(OffsetSplineError::Unsupported)
        );
    }
}
