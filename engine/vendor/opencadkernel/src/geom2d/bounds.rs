//! Analytic planar curve extents for placement and measurement.

use super::angle::angle_within_arc;
use super::curve::coordinate_extrema_parameters;
use super::{Curve, Ellipse};
use std::f64::consts::{PI, TAU};

type Bounds = ([f64; 2], [f64; 2]);

fn absorb(bounds: &mut Option<Bounds>, point: [f64; 2]) -> Option<()> {
    if !point.iter().all(|coordinate| coordinate.is_finite()) {
        return None;
    }
    if let Some((min, max)) = bounds {
        for axis in 0..2 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    } else {
        *bounds = Some((point, point));
    }
    Some(())
}

fn conic(bounds: &mut Option<Bounds>, ellipse: Ellipse, start: f64, end: f64) -> Option<()> {
    if !start.is_finite()
        || !end.is_finite()
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
        || ellipse.major_axis.iter().any(|value| !value.is_finite())
    {
        return None;
    }
    absorb(bounds, ellipse.point_at(start))?;
    absorb(bounds, ellipse.point_at(end))?;
    let minor = ellipse.minor_axis();
    for axis in 0..2 {
        // The coordinate derivative is -a*sin(t) + b*cos(t).
        let maximum = (ellipse.minor_radius * minor[axis]).atan2(ellipse.major_radius * ellipse.major_axis[axis]);
        for parameter in [maximum, maximum + PI] {
            // The sweep is the arc's own, reduced to one turn, as tessellation
            // reads it. A full turn covers every extremum in that test already.
            if angle_within_arc(parameter, start, end) {
                absorb(bounds, ellipse.point_at(parameter))?;
            }
        }
    }
    Some(())
}

fn circular(
    bounds: &mut Option<Bounds>,
    centre: [f64; 2],
    radius: f64,
    start: f64,
    end: f64,
) -> Option<()> {
    conic(
        bounds,
        Ellipse {
            centre,
            major_radius: radius,
            minor_radius: radius,
            major_axis: [1.0, 0.0],
        },
        start,
        end,
    )
}

fn valid_nurbs(curve: &super::nurbs::NurbsCurve) -> bool {
    let control_points = curve.control_points();
    let knots = curve.knots();
    let weights = curve.weights();
    let (start, end) = curve.domain();
    curve.degree() > 0
        && control_points.len() > curve.degree()
        && knots.len() == control_points.len() + curve.degree() + 1
        && weights.len() == control_points.len()
        && control_points
            .iter()
            .flatten()
            .all(|coordinate| coordinate.is_finite())
        && knots.iter().all(|value| value.is_finite())
        && knots.windows(2).all(|pair| pair[0] <= pair[1])
        && weights
            .iter()
            .all(|weight| weight.is_finite() && *weight > 0.0)
        && start.is_finite()
        && end.is_finite()
        && start < end
}

/// Tight axis-aligned extents of bounded analytic curves, including partial conics
/// and signed polyline bulges. Returns `None` for invalid or unbounded inputs and
/// empty collections. NURBS extrema are isolated on their source knot spans; this
/// deliberately never substitutes a tessellation or control hull.
pub fn analytic_curve_bounds(curves: &[Curve]) -> Option<Bounds> {
    let mut bounds = None;
    for curve in curves {
        match curve {
            Curve::Line(line) => {
                absorb(&mut bounds, line.start)?;
                absorb(&mut bounds, line.end)?;
            }
            Curve::Circle(circle) => {
                circular(&mut bounds, circle.centre, circle.radius, 0.0, TAU)?;
            }
            Curve::Arc(arc) => {
                circular(
                    &mut bounds,
                    arc.centre,
                    arc.radius,
                    arc.start_angle,
                    arc.end_angle,
                )?;
            }
            Curve::Ellipse(arc) => {
                conic(
                    &mut bounds,
                    arc.ellipse,
                    arc.start_parameter,
                    arc.end_parameter,
                )?;
            }
            Curve::Polyline(polyline) => {
                for vertex in &polyline.vertices {
                    absorb(&mut bounds, vertex.position)?;
                    if !vertex.bulge.is_finite() {
                        return None;
                    }
                }
                let count = if polyline.closed {
                    polyline.vertices.len()
                } else {
                    polyline.vertices.len().saturating_sub(1)
                };
                for index in 0..count {
                    if let Some(arc) = polyline.segment_arc(index) {
                        let (start, end) = if arc.sweep >= 0.0 {
                            (arc.start_angle, arc.start_angle + arc.sweep)
                        } else {
                            (arc.start_angle + arc.sweep, arc.start_angle)
                        };
                        circular(&mut bounds, arc.center, arc.radius, start, end)?;
                    }
                }
            }
            Curve::Nurbs(nurbs) => {
                if !valid_nurbs(nurbs) {
                    return None;
                }
                let source = Curve::Nurbs(nurbs.clone());
                absorb(&mut bounds, source.point_at(0.0))?;
                absorb(&mut bounds, source.point_at(1.0))?;
                // A nonsmooth knot can be an extremum without either
                // one-sided derivative vanishing (e.g. a degree-one peak).
                for &knot in &nurbs.knots()[nurbs.degree()..=nurbs.control_points().len()] {
                    absorb(&mut bounds, nurbs.point_at_knot(knot))?;
                }
                // The parameter value at a full-multiplicity knot denotes
                // its right side. Its independent left-side endpoint is
                // still a bound of the preceding source span.
                for (_, left, right) in nurbs.one_sided_discontinuity_endpoints()? {
                    absorb(&mut bounds, left)?;
                    absorb(&mut bounds, right)?;
                }
                for axis in 0..2 {
                    for parameter in coordinate_extrema_parameters(&source, axis)? {
                        if !parameter.is_finite() || !(0.0..=1.0).contains(&parameter) {
                            return None;
                        }
                        absorb(&mut bounds, source.point_at(parameter))?;
                    }
                }
            }
            Curve::Ray(_) | Curve::XLine(_) => return None,
        }
    }
    bounds
}

#[cfg(test)]
mod tests {
    #[test]
    fn nonsmooth_source_knots_participate_in_tight_bounds() {
        use crate::geom2d::{Curve, NurbsCurve, analytic_curve_bounds};
        let curve = Curve::Nurbs(NurbsCurve::new_strict(1,
            vec![[0., 0.], [1., 2.], [2., 0.]],
            vec![0., 0., 0.5, 1., 1.], vec![1.; 3]).unwrap());
        assert_eq!(analytic_curve_bounds(&[curve]), Some(([0., 0.], [2., 2.])));
    }
    use super::*;
    use crate::geom2d::nurbs::NurbsCurve;
    use crate::geom2d::{Arc, Circle, EllipseArc, Line, Polyline, PolylineVertex, XLine};
    use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2};

    fn close(actual: Bounds, expected: Bounds) {
        for axis in 0..2 {
            assert!((actual.0[axis] - expected.0[axis]).abs() < 1e-9, "{actual:?}");
            assert!((actual.1[axis] - expected.1[axis]).abs() < 1e-9, "{actual:?}");
        }
    }

    fn close_with_tolerance(actual: Bounds, expected: Bounds, tolerance: f64) {
        for axis in 0..2 {
            assert!(
                (actual.0[axis] - expected.0[axis]).abs() <= tolerance,
                "min bound {actual:?} differs from {expected:?} by more than {tolerance}"
            );
            assert!(
                (actual.1[axis] - expected.1[axis]).abs() <= tolerance,
                "max bound {actual:?} differs from {expected:?} by more than {tolerance}"
            );
        }
    }

    #[test]
    fn partial_conics_include_only_extrema_on_their_spans() {
        close(
            analytic_curve_bounds(&[Curve::Arc(Arc {
                centre: [2.0, 3.0],
                radius: 4.0,
                start_angle: 0.0,
                end_angle: FRAC_PI_2,
            })])
            .unwrap(),
            ([2.0, 3.0], [6.0, 7.0]),
        );

        let extent = 10.0_f64.sqrt();
        close(
            analytic_curve_bounds(&[Curve::Ellipse(EllipseArc {
                ellipse: Ellipse {
                    centre: [1.0, -2.0],
                    major_radius: 4.0,
                    minor_radius: 2.0,
                    major_axis: [FRAC_1_SQRT_2, FRAC_1_SQRT_2],
                },
                start_parameter: 0.0,
                end_parameter: TAU,
            })])
            .unwrap(),
            ([1.0 - extent, -2.0 - extent], [1.0 + extent, -2.0 + extent]),
        );
    }

    #[test]
    fn signed_bulges_expand_bounds_on_the_correct_side() {
        let polyline = |bulge| {
            Curve::Polyline(Polyline {
                vertices: vec![
                    PolylineVertex::curved([-1.0, 0.0], bulge),
                    PolylineVertex::straight([1.0, 0.0]),
                ],
                closed: false,
            })
        };
        close(
            analytic_curve_bounds(&[polyline(1.0)]).unwrap(),
            ([-1.0, -1.0], [1.0, 0.0]),
        );
        close(
            analytic_curve_bounds(&[polyline(-1.0)]).unwrap(),
            ([-1.0, 0.0], [1.0, 1.0]),
        );
    }

    #[test]
    fn collections_combine_and_invalid_or_unbounded_curves_fail() {
        close(
            analytic_curve_bounds(&[
                Curve::Line(Line {
                    start: [-2.0, 1.0],
                    end: [3.0, 4.0],
                }),
                Curve::Circle(Circle {
                    centre: [8.0, 0.0],
                    radius: 2.0,
                }),
            ])
            .unwrap(),
            ([-2.0, -2.0], [10.0, 4.0]),
        );
        assert!(analytic_curve_bounds(&[]).is_none());
        assert!(analytic_curve_bounds(&[Curve::XLine(XLine {
            base: [0.0, 0.0],
            direction: [1.0, 0.0],
        })])
        .is_none());
        assert!(analytic_curve_bounds(&[Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 0.0,
        })])
        .is_none());
    }

    #[test]
    fn nurbs_bounds_use_curve_extrema_not_the_control_polygon() {
        let origin = [512_345.678, 4_512_345.678];
        let scale = 3.0;
        let spline = NurbsCurve::new(
            2,
            vec![
                origin,
                [origin[0] + scale, origin[1] + 2.0 * scale],
                [origin[0] + 2.0 * scale, origin[1]],
            ],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            None,
        )
        .unwrap();

        // This quadratic Bezier's middle control point is twice as high as
        // its actual maximum. Its source curve reaches the maximum at t=0.5.
        close_with_tolerance(
            analytic_curve_bounds(&[Curve::Nurbs(spline)]).unwrap(),
            (origin, [origin[0] + 2.0 * scale, origin[1] + scale]),
            1e-8,
        );
    }

    #[test]
    fn an_arc_whose_raw_angle_difference_exceeds_a_turn_bounds_its_real_sweep() {
        // From 0.1 to 6.5 rad is a sweep of 0.117 rad, though the raw difference is
        // 6.4. Its bounds must be those of its own short arc, not of the circle.
        let arc = Curve::Arc(crate::geom2d::Arc {
            centre: [0.0, 0.0],
            radius: 1.0,
            start_angle: 0.1,
            end_angle: 6.5,
        });
        let analytic = analytic_curve_bounds(std::slice::from_ref(&arc)).unwrap();
        let samples = arc.tessellate_within(1e-7);
        let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
        for point in samples {
            for axis in 0..2 {
                low[axis] = low[axis].min(point[axis]);
                high[axis] = high[axis].max(point[axis]);
            }
        }
        for axis in 0..2 {
            assert!((analytic.0[axis] - low[axis]).abs() < 1e-9, "{analytic:?} vs {low:?}");
            assert!((analytic.1[axis] - high[axis]).abs() < 1e-9, "{analytic:?} vs {high:?}");
        }
    }
}
