//! The points a curve offers to snap to.
//!
//! A snapper has two halves and they belong in different places. Deciding
//! *which* curve the cursor is near is a screen-space question — the tolerance
//! is in pixels, only what is visible can be picked, and in a rotated view
//! "near" means near on screen rather than in the drawing. That half stays with
//! the application.
//!
//! Deciding *where* on that curve is this half, and it has to come from the
//! curve rather than from a polyline standing in for it. The centre of a circle
//! is not a vertex of its tessellation; the perpendicular foot on an arc is not
//! the perpendicular foot on one of its chords. At twenty segments per radian a
//! chord sits about `3e-4 · r` from the arc, which on a hundred-metre radius is
//! thirty centimetres of snapping to the wrong place — and it moves when the
//! view is zoomed, so the same pick twice gives two answers.

use super::angle::{angle_within_arc, arc_parameter, normalize_angle};
use super::containment::closest_point;
use super::curve::{stationary_cross_parameters, stationary_distance_parameters, Curve, Extent};
use super::vec::Vec2;
use std::f64::consts::{FRAC_PI_2, TAU};

/// What kind of point a snap candidate is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapKind {
    /// An end of the curve, or a vertex of a polyline.
    Endpoint,
    /// Halfway along, by parameter.
    Midpoint,
    /// The centre a circle, arc or ellipse turns about.
    Centre,
    /// Where a circular or elliptical curve crosses one of its own axes.
    Quadrant,
    /// The foot of a perpendicular dropped from somewhere else.
    Perpendicular,
    /// Where a line from somewhere else touches the curve without crossing it.
    Tangent,
}

/// A point worth snapping to, and where it sits on the curve.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SnapPoint {
    /// Why this point is offered.
    pub kind: SnapKind,
    /// Where it is.
    pub point: [f64; 2],
    /// Its parameter on the curve. `Centre` has none — it is not on the curve
    /// at all — and reports zero.
    pub t: f64,
}

impl SnapPoint {
    fn new(kind: SnapKind, point: [f64; 2], t: f64) -> Self {
        Self { kind, point, t }
    }
}

/// Every point a curve offers without being asked about a cursor position:
/// ends, middles, centres and quadrants.
///
/// A closed curve has no ends to offer. A full circle has no midpoint either,
/// since every point on it is as much the middle as any other.
pub fn characteristic_points(curve: &Curve) -> Vec<SnapPoint> {
    let mut out = Vec::new();

    match curve {
        Curve::Polyline(polyline) => {
            // Every vertex is the end of a segment, and every segment has its
            // own middle — which is what a polyline offers in a drawing, not
            // just the two points at the far ends of the chain.
            let segments = curve.segments();
            let count = segments.len();
            for (index, segment) in segments.iter().enumerate() {
                let span = |t: f64| (index as f64 + t) / count as f64;
                out.push(SnapPoint::new(
                    SnapKind::Endpoint,
                    segment.point_at(0.0),
                    span(0.0),
                ));
                out.push(SnapPoint::new(
                    SnapKind::Midpoint,
                    segment.point_at(0.5),
                    span(0.5),
                ));
                if let Curve::Arc(arc) = segment {
                    out.push(SnapPoint::new(SnapKind::Centre, arc.centre, 0.0));
                    // An arc segment has the quadrants its sweep covers, as
                    // an arc does.
                    let arc_quadrants =
                        quadrants(segment, arc.centre, Some((arc.start_angle, arc.end_angle)));
                    out.extend(arc_quadrants.into_iter().map(|q| SnapPoint { t: span(q.t), ..q }));
                }
            }
            if !polyline.closed {
                if let Some(last) = segments.last() {
                    out.push(SnapPoint::new(SnapKind::Endpoint, last.point_at(1.0), 1.0));
                }
            }
        }

        _ => {
            if !curve.is_closed() && curve.extent() == Extent::Bounded {
                out.push(SnapPoint::new(SnapKind::Endpoint, curve.point_at(0.0), 0.0));
                out.push(SnapPoint::new(SnapKind::Endpoint, curve.point_at(1.0), 1.0));
                out.push(SnapPoint::new(SnapKind::Midpoint, curve.point_at(0.5), 0.5));
            } else if curve.extent() == Extent::Forward {
                // A ray has the one end it starts from.
                out.push(SnapPoint::new(SnapKind::Endpoint, curve.point_at(0.0), 0.0));
            }

            match curve {
                Curve::Circle(circle) => {
                    out.push(SnapPoint::new(SnapKind::Centre, circle.centre, 0.0));
                    out.extend(quadrants(curve, circle.centre, None));
                }
                Curve::Arc(arc) => {
                    out.push(SnapPoint::new(SnapKind::Centre, arc.centre, 0.0));
                    out.extend(quadrants(
                        curve,
                        arc.centre,
                        Some((arc.start_angle, arc.end_angle)),
                    ));
                }
                Curve::Ellipse(arc) => {
                    out.push(SnapPoint::new(SnapKind::Centre, arc.ellipse.centre, 0.0));
                    out.extend(ellipse_quadrants(arc));
                }
                _ => {}
            }
        }
    }

    out
}

/// The four axis crossings of a circle, keeping those the arc actually covers.
fn quadrants(curve: &Curve, centre: [f64; 2], arc: Option<(f64, f64)>) -> Vec<SnapPoint> {
    let centre = Vec2::from(centre);
    (0..4)
        .filter_map(|i| {
            let angle = i as f64 * FRAC_PI_2;
            if let Some((start, end)) = arc {
                if !angle_within_arc(angle, start, end) {
                    return None;
                }
            }
            // Recovering the parameter from the point keeps this working for
            // both a full circle and an arc without a case for each.
            let radius = Vec2::from(curve.point_at(0.0)).distance(centre);
            let point = (centre + Vec2::new(angle.cos(), angle.sin()) * radius).to_array();
            Some(SnapPoint::new(
                SnapKind::Quadrant,
                point,
                curve.parameter_at(point),
            ))
        })
        .collect()
}

/// The ends of an ellipse's own axes, keeping those its arc covers.
fn ellipse_quadrants(arc: &super::curve::EllipseArc) -> Vec<SnapPoint> {
    let sweep = arc.sweep();
    (0..4)
        .filter_map(|i| {
            let parameter = i as f64 * FRAC_PI_2;
            let travelled = (parameter - arc.start_parameter).rem_euclid(TAU);
            (travelled <= sweep + 1e-9).then(|| {
                SnapPoint::new(
                    SnapKind::Quadrant,
                    arc.ellipse.point_at(parameter),
                    travelled / sweep,
                )
            })
        })
        .collect()
}

/// Where a perpendicular dropped from `from` meets the curve.
///
/// A perpendicular foot is a place where the line back to `from` meets the
/// curve at a right angle, which is the same as saying the distance to `from`
/// stops changing there. A line has one, a circle has two — the near side and
/// the far — and a wandering curve can have several.
///
/// Feet that fall outside the curve's own extent are dropped: a perpendicular
/// onto the extension of a segment is not on the segment.
pub fn perpendicular_from(curve: &Curve, from: [f64; 2]) -> Vec<SnapPoint> {
    if !finite_point(from) {
        return Vec::new();
    }

    match curve {
        Curve::Line(_) | Curve::Ray(_) | Curve::XLine(_) => {
            if !has_direction(curve) {
                return Vec::new();
            }
            snap_roots(
                curve,
                vec![curve.parameter_at(from)],
                SnapKind::Perpendicular,
            )
        }
        Curve::Circle(circle) => {
            circular_perpendiculars(curve, circle.centre, circle.radius, None, from)
        }
        Curve::Arc(arc) => circular_perpendiculars(
            curve,
            arc.centre,
            arc.radius,
            Some((arc.start_angle, arc.end_angle)),
            from,
        ),
        Curve::Ellipse(_) | Curve::Polyline(_) | Curve::Nurbs(_) => snap_roots(
            curve,
            stationary_distance_parameters(curve, from),
            SnapKind::Perpendicular,
        ),
    }
}

/// Where a line from `from` touches the curve without crossing it.
///
/// Isolated tangent contacts are offered for circles, arcs, arc-bearing
/// polylines, ellipses and splines. A straight segment has no isolated tangent
/// point: its tangent direction is constant over the whole segment.
pub fn tangent_from(curve: &Curve, from: [f64; 2]) -> Vec<SnapPoint> {
    if !finite_point(from) {
        return Vec::new();
    }

    match curve {
        Curve::Circle(circle) => circular_tangents(curve, circle.centre, circle.radius, None, from),
        Curve::Arc(arc) => circular_tangents(
            curve,
            arc.centre,
            arc.radius,
            Some((arc.start_angle, arc.end_angle)),
            from,
        ),
        Curve::Polyline(_) => polyline_tangents(curve, from),
        Curve::Ellipse(arc) => snap_roots(
            curve,
            remove_coincident_parameters(
                curve,
                ellipse_tangent_parameters(arc, from),
                from,
            ),
            SnapKind::Tangent,
        ),
        Curve::Nurbs(_) => snap_roots(
            curve,
            distinct_tangent_parameters(curve, from),
            SnapKind::Tangent,
        ),
        _ => Vec::new(),
    }
}

fn finite_point(point: [f64; 2]) -> bool {
    point.iter().all(|coordinate| coordinate.is_finite())
}

fn has_direction(curve: &Curve) -> bool {
    curve.as_ray().is_some_and(|(origin, direction)| {
        finite_point(origin)
            && finite_point(direction)
            && (direction[0] != 0.0 || direction[1] != 0.0)
    })
}

fn snap_roots(curve: &Curve, roots: Vec<f64>, kind: SnapKind) -> Vec<SnapPoint> {
    let mut roots: Vec<f64> = roots
        .into_iter()
        .filter(|parameter| parameter.is_finite() && curve.extent().holds(*parameter))
        .map(|parameter| match curve.extent() {
            Extent::Bounded => parameter.clamp(0.0, 1.0),
            Extent::Forward => parameter.max(0.0),
            Extent::Infinite => parameter,
        })
        .map(|parameter| {
            if curve.is_closed() && parameter == 1.0 {
                0.0
            } else {
                parameter
            }
        })
        .collect();
    roots.sort_by(f64::total_cmp);
    roots.dedup_by(|a, b| *a == *b);
    roots
        .into_iter()
        .filter_map(|parameter| {
            let point = curve.point_at(parameter);
            finite_point(point).then(|| SnapPoint::new(kind, point, parameter))
        })
        .collect()
}

fn distinct_tangent_parameters(curve: &Curve, from: [f64; 2]) -> Vec<f64> {
    remove_coincident_parameters(curve, stationary_cross_parameters(curve, from), from)
}

fn remove_coincident_parameters(curve: &Curve, parameters: Vec<f64>, from: [f64; 2]) -> Vec<f64> {
    parameters
        .into_iter()
        .filter(|parameter| {
            let point = curve.point_at(*parameter);
            finite_point(point) && point != from
        })
        .collect()
}

fn circular_perpendiculars(
    curve: &Curve,
    centre: [f64; 2],
    radius: f64,
    arc: Option<(f64, f64)>,
    from: [f64; 2],
) -> Vec<SnapPoint> {
    if !finite_point(centre) || !radius.is_finite() || radius <= 0.0 {
        return Vec::new();
    }
    let delta = [from[0] - centre[0], from[1] - centre[1]];
    let distance = delta[0].hypot(delta[1]);
    if !distance.is_finite() || distance == 0.0 {
        // At the centre all radial directions are perpendicular, so there is
        // no finite set of distinct candidates to return.
        return Vec::new();
    }
    let mut roots = Vec::with_capacity(2);
    let base = delta[1].atan2(delta[0]);
    for angle in [base, base + std::f64::consts::PI] {
        let point = [
            centre[0] + radius * angle.cos(),
            centre[1] + radius * angle.sin(),
        ];
        if !finite_point(point) || point_distance(point, centre) == 0.0 {
            continue;
        }
        if !circular_arc_contains_angle(angle, arc) {
            continue;
        }
        if let Some(parameter) = circular_parameter(curve, angle) {
            roots.push(parameter);
        }
    }
    snap_roots(curve, roots, SnapKind::Perpendicular)
}

fn circular_arc_contains_angle(angle: f64, arc: Option<(f64, f64)>) -> bool {
    let Some((start, end)) = arc else {
        return true;
    };
    angle.is_finite() && angle_within_arc(angle, start, end)
}

fn circular_parameter(curve: &Curve, angle: f64) -> Option<f64> {
    match curve {
        Curve::Circle(_) => Some(normalize_angle(angle) / TAU),
        Curve::Arc(arc) => Some(arc_parameter(angle, arc.start_angle, arc.end_angle)),
        _ => None,
    }
}

fn circular_tangents(
    curve: &Curve,
    centre: [f64; 2],
    radius: f64,
    arc: Option<(f64, f64)>,
    from: [f64; 2],
) -> Vec<SnapPoint> {
    if !finite_point(centre) || !radius.is_finite() || radius <= 0.0 {
        return Vec::new();
    }
    let delta = [from[0] - centre[0], from[1] - centre[1]];
    let distance = delta[0].hypot(delta[1]);
    if !distance.is_finite() || distance <= radius {
        return Vec::new();
    }

    // Compute the small sine from normalized distances to avoid subtracting
    // squared, nearly equal world lengths near the circle.
    let ratio = radius / distance;
    let gap = (distance - radius) / distance;
    let sin_offset = (gap * (1.0 + ratio)).sqrt();
    let offset = sin_offset.atan2(ratio);
    let base = delta[1].atan2(delta[0]);
    let mut roots = Vec::with_capacity(2);
    for angle in [base + offset, base - offset] {
        let point = [
            centre[0] + radius * angle.cos(),
            centre[1] + radius * angle.sin(),
        ];
        if !finite_point(point)
            || point_distance(point, centre) == 0.0
            || !circular_arc_contains_angle(angle, arc)
        {
            continue;
        }
        if let Some(parameter) = circular_parameter(curve, angle) {
            roots.push(parameter);
        }
    }
    snap_roots(curve, roots, SnapKind::Tangent)
}

fn ellipse_tangent_parameters(arc: &super::curve::EllipseArc, from: [f64; 2]) -> Vec<f64> {
    let ellipse = arc.ellipse;
    if !finite_point(ellipse.centre)
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
        || !finite_point(ellipse.major_axis)
    {
        return Vec::new();
    }
    let axis_length = ellipse.major_axis[0].hypot(ellipse.major_axis[1]);
    if !axis_length.is_finite() || (axis_length - 1.0).abs() > f64::EPSILON * 128.0 {
        return Vec::new();
    }
    let delta = [from[0] - ellipse.centre[0], from[1] - ellipse.centre[1]];
    if !finite_point(delta) {
        return Vec::new();
    }
    let axis = [
        ellipse.major_axis[0] / axis_length,
        ellipse.major_axis[1] / axis_length,
    ];
    let major_radius = ellipse.major_radius * axis_length;
    let minor_radius = ellipse.minor_radius * axis_length;
    if !major_radius.is_finite() || !minor_radius.is_finite() {
        return Vec::new();
    }
    let major = delta[0] * axis[0] + delta[1] * axis[1];
    let minor = -delta[0] * axis[1] + delta[1] * axis[0];
    let query = [major / major_radius, minor / minor_radius];
    if !finite_point(query) {
        return Vec::new();
    }
    let distance = query[0].hypot(query[1]);
    if !distance.is_finite() || distance <= 1.0 {
        // Interior and on-source points do not define an external tangent.
        return Vec::new();
    }

    let unit = [query[0] / distance, query[1] / distance];
    let inverse = 1.0 / distance;
    let perpendicular_scale = (((distance - 1.0) / distance) * (1.0 + inverse)).sqrt();
    let sweep = arc.sweep();
    if !sweep.is_finite() || sweep <= 0.0 {
        return Vec::new();
    }
    let mut parameters = Vec::with_capacity(2);
    for side in [-1.0, 1.0] {
        // In the normalized circle, the tangent contact is
        // q_unit / h ± perp(q_unit) * sqrt((h-1)(h+1)) / h.
        let contact = [
            unit[0] * inverse - side * unit[1] * perpendicular_scale,
            unit[1] * inverse + side * unit[0] * perpendicular_scale,
        ];
        let angle = contact[1].atan2(contact[0]);
        if !angle.is_finite() {
            continue;
        }
        let travelled = (angle - arc.start_parameter).rem_euclid(TAU);
        let angular_slack = 128.0 * f64::EPSILON * sweep.max(1.0);
        if travelled <= sweep + angular_slack {
            parameters.push((travelled.min(sweep) / sweep).clamp(0.0, 1.0));
        }
    }
    parameters
}

fn polyline_tangents(curve: &Curve, from: [f64; 2]) -> Vec<SnapPoint> {
    let Curve::Polyline(polyline) = curve else {
        return Vec::new();
    };
    let segments = curve.segments();
    let count = segments.len();
    if count == 0 {
        return Vec::new();
    }
    let mut roots = Vec::new();
    for (index, segment) in segments.iter().enumerate() {
        let Curve::Arc(_) = segment else {
            continue;
        };
        let contacts = match segment {
            Curve::Arc(arc) => circular_tangents(
                segment,
                arc.centre,
                arc.radius,
                Some((arc.start_angle, arc.end_angle)),
                from,
            ),
            _ => Vec::new(),
        };
        let start = polyline.vertices[index].position;
        let forward = point_distance(segment.point_at(0.0), start)
            <= point_distance(segment.point_at(1.0), start);
        for contact in contacts {
            let local = if forward { contact.t } else { 1.0 - contact.t };
            roots.push((index as f64 + local) / count as f64);
        }
    }
    snap_roots(curve, roots, SnapKind::Tangent)
}

fn point_distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// The point on the curve nearest `from`, as a snap candidate.
///
/// The same answer [`closest_point`] gives, in the shape the rest of this
/// module speaks in.
pub fn nearest_to(curve: &Curve, from: [f64; 2]) -> SnapPoint {
    let found = closest_point(curve, from);
    SnapPoint::new(SnapKind::Perpendicular, found.point, found.t)
}

#[cfg(test)]
mod tests {
    #[test]
    fn distinct_perpendicular_feet_survive_adjacent_short_source_spans() {
        use crate::geom2d::{Curve, NurbsCurve, perpendicular_from};
        let e = 2_f64.powi(-50);
        let curve = Curve::Nurbs(NurbsCurve::new_strict(1,
            vec![[0., 100.], [0., 0.], [1., 0.], [1., 1.]],
            vec![0., 0., 1.-2.*e, 1.-e, 1., 1.], vec![1.; 4]).unwrap());
        let feet = perpendicular_from(&curve, [0.5, 0.5]);
        assert_eq!(feet.len(), 3, "{feet:?}");
        for expected in [[0., 0.5], [0.5, 0.], [1., 0.5]] {
            assert!(feet.iter().any(|p| (p.point[0]-expected[0]).hypot(p.point[1]-expected[1]) < 1e-10), "{feet:?}");
        }
    }

    #[test]
    fn closed_source_short_span_roots_do_not_map_to_the_closure_seam() {
        use crate::geom2d::{Curve, NurbsCurve, perpendicular_from};
        let e = 2_f64.powi(-50);
        let curve = Curve::Nurbs(NurbsCurve::new_strict(1,
            vec![[0., 0.], [1., 0.], [1., 1.], [0., 1.], [0., 0.]],
            vec![0., 0., 1.-3.*e, 1.-2.*e, 1.-e, 1., 1.], vec![1.; 5]).unwrap());
        let feet = perpendicular_from(&curve, [0.5, 0.5]);
        assert_eq!(feet.len(), 4, "{feet:?}");
        for expected in [[0.5, 0.], [1., 0.5], [0.5, 1.], [0., 0.5]] {
            assert!(feet.iter().any(|p| (p.point[0]-expected[0]).hypot(p.point[1]-expected[1]) < 1e-10), "{feet:?}");
        }
    }
    use super::*;
    use crate::geom2d::curve::{Arc, Circle, EllipseArc, Line, Ray};
    use crate::geom2d::nurbs::{NurbsCurve, Parameterization};
    use crate::geom2d::polyline::{Polyline, PolylineVertex};
    use crate::geom2d::Ellipse;
    use std::f64::consts::PI;

    fn segment(start: [f64; 2], end: [f64; 2]) -> Curve {
        Curve::Line(Line { start, end })
    }

    fn of_kind(points: &[SnapPoint], kind: SnapKind) -> Vec<[f64; 2]> {
        points
            .iter()
            .filter(|p| p.kind == kind)
            .map(|p| p.point)
            .collect()
    }

    fn near(a: [f64; 2], b: [f64; 2]) -> bool {
        Vec2::from(a).distance(Vec2::from(b)) < 1e-9
    }

    fn near_with_tolerance(a: [f64; 2], b: [f64; 2], tolerance: f64) -> bool {
        Vec2::from(a).distance(Vec2::from(b)) <= tolerance
    }

    #[test]
    fn a_segment_offers_its_ends_and_middle() {
        let points = characteristic_points(&segment([0.0, 0.0], [10.0, 4.0]));
        let ends = of_kind(&points, SnapKind::Endpoint);
        assert_eq!(ends.len(), 2);
        assert!(ends.iter().any(|p| near(*p, [0.0, 0.0])));
        assert!(ends.iter().any(|p| near(*p, [10.0, 4.0])));
        assert!(near(of_kind(&points, SnapKind::Midpoint)[0], [5.0, 2.0]));
    }

    #[test]
    fn a_polyline_arc_segment_offers_its_centre_and_quadrants() {
        use crate::geom2d::{Polyline, PolylineVertex};
        // A straight run, then a half turn bulging below the chord.
        let chain = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex { position: [-2.0, 0.0], bulge: 0.0 },
                PolylineVertex { position: [0.0, 0.0], bulge: 1.0 },
                PolylineVertex { position: [2.0, 0.0], bulge: 0.0 },
            ],
            closed: false,
        });
        let points = characteristic_points(&chain);
        assert!(near(of_kind(&points, SnapKind::Centre)[0], [1.0, 0.0]));
        let quadrants = of_kind(&points, SnapKind::Quadrant);
        assert!(quadrants.iter().any(|p| near(*p, [1.0, -1.0])), "{quadrants:?}");
        assert!(!quadrants.iter().any(|p| near(*p, [1.0, 1.0])), "{quadrants:?}");
    }

    #[test]
    fn a_circle_offers_a_centre_and_four_quadrants_but_no_ends() {
        let circle = Curve::Circle(Circle {
            centre: [3.0, 4.0],
            radius: 2.0,
        });
        let points = characteristic_points(&circle);
        assert!(near(of_kind(&points, SnapKind::Centre)[0], [3.0, 4.0]));
        assert_eq!(of_kind(&points, SnapKind::Quadrant).len(), 4);
        assert!(of_kind(&points, SnapKind::Endpoint).is_empty(), "a circle has no ends");
        assert!(
            of_kind(&points, SnapKind::Midpoint).is_empty(),
            "nor a middle — every point is as much the middle as any other"
        );
    }

    #[test]
    fn the_quadrants_are_on_the_circle_and_on_its_axes() {
        let circle = Curve::Circle(Circle {
            centre: [3.0, 4.0],
            radius: 2.0,
        });
        for point in of_kind(&characteristic_points(&circle), SnapKind::Quadrant) {
            assert!((Vec2::from(point).distance(Vec2::new(3.0, 4.0)) - 2.0).abs() < 1e-9);
            let on_axis = (point[0] - 3.0).abs() < 1e-9 || (point[1] - 4.0).abs() < 1e-9;
            assert!(on_axis, "{point:?} is not on an axis");
        }
    }

    #[test]
    fn an_arc_offers_only_the_quadrants_it_covers() {
        // First quadrant only: the crossing at 0° and the one at 90°.
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let quadrants = of_kind(&characteristic_points(&arc), SnapKind::Quadrant);
        assert_eq!(quadrants.len(), 2, "got {quadrants:?}");
        assert!(quadrants.iter().any(|p| near(*p, [5.0, 0.0])));
        assert!(quadrants.iter().any(|p| near(*p, [0.0, 5.0])));
    }

    #[test]
    fn an_arc_still_has_ends_and_a_middle() {
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: PI,
        });
        let points = characteristic_points(&arc);
        assert_eq!(of_kind(&points, SnapKind::Endpoint).len(), 2);
        assert!(near(of_kind(&points, SnapKind::Midpoint)[0], [0.0, 5.0]));
    }

    #[test]
    fn a_polyline_offers_every_vertex_and_every_segment_middle() {
        let chain = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([2.0, 0.0]),
                PolylineVertex::straight([2.0, 2.0]),
            ],
            closed: false,
        });
        let points = characteristic_points(&chain);
        let ends = of_kind(&points, SnapKind::Endpoint);
        assert_eq!(ends.len(), 3, "all three vertices, got {ends:?}");
        let middles = of_kind(&points, SnapKind::Midpoint);
        assert_eq!(middles.len(), 2, "one per segment");
        assert!(middles.iter().any(|p| near(*p, [1.0, 0.0])));
        assert!(middles.iter().any(|p| near(*p, [2.0, 1.0])));
    }

    #[test]
    fn a_polyline_arc_segment_offers_its_centre() {
        let chain = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::curved([0.0, 0.0], 1.0),
                PolylineVertex::straight([2.0, 0.0]),
            ],
            closed: false,
        });
        let centres = of_kind(&characteristic_points(&chain), SnapKind::Centre);
        assert_eq!(centres.len(), 1);
        assert!(near(centres[0], [1.0, 0.0]));
    }

    #[test]
    fn a_ray_offers_the_one_end_it_has() {
        let ray = Curve::Ray(Ray {
            origin: [1.0, 2.0],
            direction: [1.0, 0.0],
        });
        let ends = of_kind(&characteristic_points(&ray), SnapKind::Endpoint);
        assert_eq!(ends.len(), 1);
        assert!(near(ends[0], [1.0, 2.0]));
    }

    #[test]
    fn the_perpendicular_onto_a_segment_is_the_foot() {
        let feet = perpendicular_from(&segment([0.0, 0.0], [10.0, 0.0]), [4.0, 3.0]);
        assert_eq!(feet.len(), 1);
        assert!(near(feet[0].point, [4.0, 0.0]));
    }

    #[test]
    fn a_perpendicular_that_would_land_past_the_end_is_not_offered() {
        // The foot is at x = 50, well off the segment.
        assert!(perpendicular_from(&segment([0.0, 0.0], [10.0, 0.0]), [50.0, 3.0]).is_empty());
    }

    #[test]
    fn a_circle_has_two_perpendicular_feet() {
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 5.0,
        });
        let feet = perpendicular_from(&circle, [20.0, 0.0]);
        assert_eq!(feet.len(), 2, "the near side and the far, got {feet:?}");
        assert!(feet.iter().any(|f| near(f.point, [5.0, 0.0])));
        assert!(feet.iter().any(|f| near(f.point, [-5.0, 0.0])));
    }

    #[test]
    fn the_centre_of_a_circle_has_no_perpendicular_to_offer() {
        // Every direction is perpendicular, so none of them is a snap.
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 5.0,
        });
        assert!(perpendicular_from(&circle, [0.0, 0.0]).is_empty());
    }

    #[test]
    fn a_perpendicular_onto_a_spline_meets_it_at_a_right_angle() {
        let spline = Curve::Nurbs(
            NurbsCurve::interpolate(
                &[[0.0, 0.0], [2.0, 4.0], [6.0, -2.0], [9.0, 3.0]],
                None,
                None,
                Parameterization::Chord,
            )
            .unwrap(),
        );
        let from = [4.0, 6.0];
        let feet = perpendicular_from(&spline, from);
        assert!(!feet.is_empty());
        for foot in feet {
            // The curve's own direction there, against the direction back to
            // `from`: perpendicular means they barely agree.
            let step = 1e-5;
            let before = Vec2::from(spline.point_at((foot.t - step).max(0.0)));
            let after = Vec2::from(spline.point_at((foot.t + step).min(1.0)));
            let Some(along) = (after - before).normalize() else {
                continue;
            };
            let Some(back) = (Vec2::from(from) - Vec2::from(foot.point)).normalize() else {
                continue;
            };
            assert!(
                along.dot(back).abs() < 1e-4,
                "not perpendicular: {}",
                along.dot(back)
            );
        }
    }

    #[test]
    fn an_ellipse_offers_the_axis_ends_it_covers() {
        let whole = Curve::Ellipse(EllipseArc::full(Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        }));
        let quadrants = of_kind(&characteristic_points(&whole), SnapKind::Quadrant);
        assert_eq!(quadrants.len(), 4);
        assert!(quadrants.iter().any(|p| near(*p, [5.0, 0.0])));
        assert!(quadrants.iter().any(|p| near(*p, [0.0, 2.0])));
    }

    #[test]
    fn tangents_are_offered_from_outside_a_circle_only() {
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 3.0,
        });
        let touches = tangent_from(&circle, [5.0, 0.0]);
        assert_eq!(touches.len(), 2);
        for touch in &touches {
            // On the circle, and the radius is square to the line back.
            let radial = Vec2::from(touch.point);
            assert!((radial.length() - 3.0).abs() < 1e-9);
            let back = Vec2::new(5.0, 0.0) - radial;
            assert!(radial.dot(back).abs() < 1e-9, "not tangent");
        }
        // From inside, nothing touches.
        assert!(tangent_from(&circle, [1.0, 0.0]).is_empty());
        assert!(tangent_from(&segment([0.0, 0.0], [1.0, 1.0]), [5.0, 5.0]).is_empty());
    }

    #[test]
    fn survey_coordinates_snap_to_the_same_places() {
        let origin = [512_345.678, 4_512_345.678];
        let circle = Curve::Circle(Circle {
            centre: origin,
            radius: 2.0,
        });
        let points = characteristic_points(&circle);
        assert!(near(of_kind(&points, SnapKind::Centre)[0], origin));
        for quadrant in of_kind(&points, SnapKind::Quadrant) {
            assert!((Vec2::from(quadrant).distance(Vec2::from(origin)) - 2.0).abs() < 1e-9);
        }
    }

    #[test]
    fn perpendicular_roots_retain_close_extrema_near_an_ellipse_evolute() {
        let ratio: f64 = 20.99995 / 21.0;
        let small_y = 2.0 * (1.0 - ratio * ratio).sqrt();
        for (centre, scale, tolerance) in [
            ([0.0, 0.0], 1.0, 1e-8),
            ([512_345.678, 4_512_345.678], 4.0, 8e-7),
        ] {
            let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
                centre,
                major_radius: 5.0 * scale,
                minor_radius: 2.0 * scale,
                major_axis: [1.0, 0.0],
            }));
            let from = [centre[0] + 4.19999 * scale, centre[1]];
            let feet = perpendicular_from(&ellipse, from);
            let expected = [
                [centre[0] + 5.0 * scale, centre[1]],
                [centre[0] - 5.0 * scale, centre[1]],
                [centre[0] + 5.0 * ratio * scale, centre[1] + small_y * scale],
                [centre[0] + 5.0 * ratio * scale, centre[1] - small_y * scale],
            ];
            assert_eq!(feet.len(), expected.len(), "got {feet:?}");
            for point in expected {
                assert!(
                    feet.iter()
                        .any(|foot| near_with_tolerance(foot.point, point, tolerance)),
                    "missing {point:?} among {feet:?}"
                );
            }
            for foot in &feet {
                assert!(
                    near_with_tolerance(foot.point, ellipse.point_at(foot.t), tolerance),
                    "parameter {} does not evaluate to {:?}",
                    foot.t,
                    foot.point
                );
            }
        }
    }

    #[test]
    fn ellipse_tangents_are_exact_source_points_after_translation_and_scale() {
        let centre = [512_345.678, 4_512_345.678];
        let scale = 4.0;
        let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
            centre,
            major_radius: 5.0 * scale,
            minor_radius: 2.0 * scale,
            major_axis: [1.0, 0.0],
        }));
        let from = [centre[0] + 8.0 * scale, centre[1]];
        let height = (39.0_f64.sqrt() / 4.0) * scale;
        let expected = [
            [centre[0] + 3.125 * scale, centre[1] + height],
            [centre[0] + 3.125 * scale, centre[1] - height],
        ];
        let contacts = tangent_from(&ellipse, from);
        assert_eq!(contacts.len(), 2, "got {contacts:?}");
        for point in expected {
            assert!(
                contacts
                    .iter()
                    .any(|contact| near_with_tolerance(contact.point, point, 1e-7)),
                "missing {point:?} among {contacts:?}"
            );
        }
        for contact in contacts {
            assert!(near_with_tolerance(
                contact.point,
                ellipse.point_at(contact.t),
                1e-7
            ));
        }
    }

    #[test]
    fn ellipse_tangents_retain_one_to_sixteen_ulp_exterior_pairs() {
        for ulps in [1, 2, 4, 16] {
            let relative_x = f64::from_bits(1.0_f64.to_bits() + ulps);
            let relative_y = ((relative_x - 1.0) * (relative_x + 1.0)).sqrt() / relative_x;
            let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
                centre: [0.0, 0.0],
                major_radius: 1.0,
                minor_radius: 1.0,
                major_axis: [1.0, 0.0],
            }));
            let contacts = tangent_from(&ellipse, [relative_x, 0.0]);
            assert_eq!(contacts.len(), 2, "ulps={ulps}, contacts={contacts:?}");
            for sign in [-1.0, 1.0] {
                let expected = [1.0 / relative_x, sign * relative_y];
                assert!(contacts.iter().any(|contact| {
                    (contact.point[0] - expected[0]).abs() < 1e-14
                        && (contact.point[1] - expected[1]).abs() < 1e-10
                        && near_with_tolerance(
                            ellipse.point_at(contact.t),
                            contact.point,
                            1e-12,
                        )
                }));
            }
        }

        let relative_x = f64::from_bits(1.0_f64.to_bits() + 16);
        let relative_y = ((relative_x - 1.0) * (relative_x + 1.0)).sqrt() / relative_x;
        for (centre, scale, tolerance) in [
            ([0.0, 0.0], 1e-6, 1e-20),
            ([512_345.678, 4_512_345.678], 1e9, 1e-5),
        ] {
            let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
                centre,
                major_radius: scale,
                minor_radius: scale,
                major_axis: [1.0, 0.0],
            }));
            let from = [centre[0] + scale * relative_x, centre[1]];
            let expected_x = centre[0] + scale / relative_x;
            let expected_y = scale * relative_y;
            let contacts = tangent_from(&ellipse, from);
            assert_eq!(contacts.len(), 2, "from={from:?}, contacts={contacts:?}");
            for sign in [-1.0, 1.0] {
                let expected = [expected_x, centre[1] + sign * expected_y];
                assert!(
                    contacts.iter().any(|contact| {
                        near_with_tolerance(contact.point, expected, tolerance)
                            && near_with_tolerance(
                                ellipse.point_at(contact.t),
                                contact.point,
                                tolerance,
                            )
                    }),
                    "missing {expected:?} among {contacts:?}"
                );
            }
        }
    }

    #[test]
    fn ellipse_tangent_construction_preserves_interior_onsource_and_nonfinite_policy() {
        let ellipse = Curve::Ellipse(EllipseArc::full(Ellipse {
            centre: [0.0, 0.0],
            major_radius: 1.0,
            minor_radius: 1.0,
            major_axis: [1.0, 0.0],
        }));
        let just_inside = f64::from_bits(1.0_f64.to_bits() - 16);
        assert!(tangent_from(&ellipse, [0.5, 0.0]).is_empty());
        assert!(tangent_from(&ellipse, [just_inside, 0.0]).is_empty());
        assert!(tangent_from(&ellipse, [1.0, 0.0]).is_empty());
        assert!(tangent_from(&ellipse, [f64::NAN, 0.0]).is_empty());
        assert!(tangent_from(&ellipse, [f64::INFINITY, 0.0]).is_empty());
    }

    #[test]
    fn a_spline_can_offer_both_endpoint_tangencies() {
        let spline = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                None,
            )
            .unwrap(),
        );
        let contacts = tangent_from(&spline, [1.0, 2.0]);
        assert_eq!(contacts.len(), 2, "got {contacts:?}");
        assert!(contacts.iter().any(|contact| {
            contact.t.abs() < 1e-12 && near_with_tolerance(contact.point, [0.0, 0.0], 1e-12)
        }));
        assert!(contacts.iter().any(|contact| {
            (contact.t - 1.0).abs() < 1e-12 && near_with_tolerance(contact.point, [2.0, 0.0], 1e-12)
        }));
    }

    #[test]
    fn a_spline_endpoint_at_the_source_point_is_not_a_tangent_contact() {
        let spline = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                None,
            )
            .unwrap(),
        );
        assert!(tangent_from(&spline, [0.0, 0.0]).is_empty());
    }

    #[test]
    fn an_arc_perpendicular_does_not_fall_back_to_an_unrelated_endpoint() {
        let quarter = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let feet = perpendicular_from(&quarter, [-10.0, 0.0]);
        assert_eq!(feet.len(), 1, "got {feet:?}");
        assert!(near(feet[0].point, [5.0, 0.0]));
    }

    #[test]
    fn a_bulged_polyline_uses_its_circular_source_segment_for_perpendicular_and_tangent() {
        let arc = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::curved([-1.0, 0.0], 1.0),
                PolylineVertex::straight([1.0, 0.0]),
            ],
            closed: false,
        });
        let from = [0.0, -3.0];
        let feet = perpendicular_from(&arc, from);
        assert_eq!(feet.len(), 1, "got {feet:?}");
        assert!(near_with_tolerance(feet[0].point, [0.0, -1.0], 1e-9));
        assert!(near_with_tolerance(
            arc.point_at(feet[0].t),
            [0.0, -1.0],
            1e-9
        ));

        let height: f64 = 1.0 / 3.0;
        let half_width = (1.0 - height * height).sqrt();
        let expected = [[-half_width, -height], [half_width, -height]];
        let contacts = tangent_from(&arc, from);
        assert_eq!(contacts.len(), 2, "got {contacts:?}");
        for point in expected {
            assert!(contacts.iter().any(|contact| {
                near_with_tolerance(contact.point, point, 1e-9)
                    && near_with_tolerance(arc.point_at(contact.t), point, 1e-9)
            }));
        }
    }

    #[test]
    fn tiny_circle_tangents_are_not_rejected_by_a_world_unit_cutoff() {
        let radius = 1e-15;
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius,
        });
        let contacts = tangent_from(&circle, [2.0 * radius, 0.0]);
        assert_eq!(contacts.len(), 2, "got {contacts:?}");
        let expected = [
            [0.5 * radius, 3.0_f64.sqrt() * 0.5 * radius],
            [0.5 * radius, -3.0_f64.sqrt() * 0.5 * radius],
        ];
        for point in expected {
            assert!(
                contacts
                    .iter()
                    .any(|contact| near_with_tolerance(contact.point, point, 1e-29)),
                "missing {point:?} among {contacts:?}"
            );
        }
    }

    #[test]
    fn perpendicular_construction_handles_rays_and_infinite_lines_by_extent() {
        let ray = Curve::Ray(Ray {
            origin: [0.0, 0.0],
            direction: [2.0, 0.0],
        });
        let forward = perpendicular_from(&ray, [4.0, 3.0]);
        assert_eq!(forward.len(), 1);
        assert!(near(forward[0].point, [4.0, 0.0]));
        assert!(perpendicular_from(&ray, [-4.0, 3.0]).is_empty());

        let xline = Curve::XLine(crate::geom2d::curve::XLine {
            base: [0.0, 0.0],
            direction: [2.0, 0.0],
        });
        let behind = perpendicular_from(&xline, [-4.0, 3.0]);
        assert_eq!(behind.len(), 1);
        assert!(near(behind[0].point, [-4.0, 0.0]));
    }

    #[test]
    fn degenerate_sources_do_not_emit_undefined_perpendiculars() {
        let zero_length_line = segment([2.0, 3.0], [2.0, 3.0]);
        assert!(perpendicular_from(&zero_length_line, [5.0, 7.0]).is_empty());

        let one_vertex_polyline = Curve::Polyline(Polyline {
            vertices: vec![PolylineVertex::straight([2.0, 3.0])],
            closed: false,
        });
        assert!(perpendicular_from(&one_vertex_polyline, [5.0, 7.0]).is_empty());

        let point_circle = Curve::Circle(Circle {
            centre: [2.0, 3.0],
            radius: 0.0,
        });
        assert!(perpendicular_from(&point_circle, [5.0, 7.0]).is_empty());
    }

    #[test]
    fn perpendicular_projection_keeps_tiny_segments_and_rejects_nonfinite_points() {
        let tiny = segment([0.0, 0.0], [1e-15, 0.0]);
        let feet = perpendicular_from(&tiny, [2.5e-16, 1e-15]);
        assert_eq!(feet.len(), 1);
        assert!(near_with_tolerance(feet[0].point, [2.5e-16, 0.0], 1e-25));

        let xline = Curve::XLine(crate::geom2d::curve::XLine {
            base: [0.0, 0.0],
            direction: [1.0, 0.0],
        });
        assert!(perpendicular_from(&xline, [f64::NAN, 1.0]).is_empty());
    }
}
