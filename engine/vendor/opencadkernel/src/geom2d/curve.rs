//! One type for every plane curve, and one parameterisation across all of
//! them.
//!
//! Without this, each operation grows a function per shape and every caller
//! grows a `match` deciding which to call. The intersection dispatch is the
//! case that matters: trimming, extending, breaking, snapping and hatch
//! boundary resolution all ask "where do these two meet" about curves whose
//! types they learn at runtime, and each of them was answering it with its own
//! copy of the same nested match.
//!
//! # The shared parameter
//!
//! Every curve here is parameterised `0..=1` from its own start to its own
//! end, whatever that means for its shape. A trim cuts at a parameter, a snap
//! reports one, an intersection returns one per curve — and none of them has
//! to know whether it is holding an arc or a polyline to compare or order
//! them.
//!
//! A closed curve still runs `0..=1`; it simply returns to where it started.
//!
//! # Not entities
//!
//! These carry geometry and nothing else — no handle, no layer, no colour, no
//! elevation, no extrusion normal. Converting an application's entity into one
//! of these is the application's job, and keeps this layer usable by anything
//! that has curves regardless of where they came from.

use std::f64::consts::TAU;

use super::angle::{arc_parameter, arc_span, normalize_angle};
use super::nurbs::{NurbsCurve, Stationarity};
use super::polyline::Polyline;
use super::vec::Vec2;
use super::{ellipse_stationary_parameters, length_tolerance, Ellipse, EllipseStationarity};

/// A straight segment.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    /// Where it begins.
    pub start: [f64; 2],
    /// Where it ends.
    pub end: [f64; 2],
}

impl Line {
    /// Start-to-end vector. Not normalised — its length is the line's.
    pub fn direction(&self) -> [f64; 2] {
        (Vec2::from(self.end) - Vec2::from(self.start)).to_array()
    }

    /// Length.
    pub fn length(&self) -> f64 {
        Vec2::from(self.start).distance(Vec2::from(self.end))
    }
}

/// A full circle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Circle {
    /// Centre.
    pub centre: [f64; 2],
    /// Radius.
    pub radius: f64,
}

/// A circular arc, running counter-clockwise from `start_angle` to
/// `end_angle`.
///
/// Equal angles mean a full turn rather than nothing, matching [`arc_span`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Arc {
    /// Centre of the circle it lies on.
    pub centre: [f64; 2],
    /// Its radius.
    pub radius: f64,
    /// Angle at the start, measured at the centre.
    pub start_angle: f64,
    /// Angle at the end.
    pub end_angle: f64,
}

impl Arc {
    /// How far it sweeps, always positive.
    pub fn sweep(&self) -> f64 {
        arc_span(self.start_angle, self.end_angle)
    }
}

/// A piece of an ellipse, between two of the ellipse's own parameters.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct EllipseArc {
    /// The ellipse it lies on.
    pub ellipse: Ellipse,
    /// Parameter at the start.
    pub start_parameter: f64,
    /// Parameter at the end. Not above the start means the arc wraps, and a
    /// full turn is added.
    pub end_parameter: f64,
}

impl EllipseArc {
    /// A whole ellipse.
    pub fn full(ellipse: Ellipse) -> Self {
        Self {
            ellipse,
            start_parameter: 0.0,
            end_parameter: TAU,
        }
    }

    /// How far it sweeps in parameter, always positive.
    pub fn sweep(&self) -> f64 {
        let raw = self.end_parameter - self.start_parameter;
        if raw <= 0.0 {
            raw + TAU
        } else {
            raw
        }
    }
}

/// A ray: everything from `origin` onward along `direction`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ray {
    /// Where it starts.
    pub origin: [f64; 2],
    /// Which way it goes. Its length sets the parameter's scale, exactly as a
    /// line's start-to-end vector does.
    pub direction: [f64; 2],
}

/// An infinite construction line, unbounded in both directions.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct XLine {
    /// A point it passes through, and where its parameter reads zero.
    pub base: [f64; 2],
    /// Which way it runs.
    pub direction: [f64; 2],
}

/// How far a curve's parameter is allowed to run.
///
/// A single "is it bounded" flag would not do: a ray is bounded at one end and
/// not the other, and treating it as unbounded would accept crossings behind
/// its origin, where the ray does not go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// `0..=1`, the whole curve.
    Bounded,
    /// `0..=∞`. A ray.
    Forward,
    /// Everything. An infinite line.
    Infinite,
}

impl Extent {
    /// Whether `t` is on the curve rather than on its extension.
    pub fn holds(&self, t: f64) -> bool {
        const SLACK: f64 = 1e-9;
        if !t.is_finite() {
            return false;
        }
        match self {
            Self::Bounded => (-SLACK..=1.0 + SLACK).contains(&t),
            Self::Forward => t >= -SLACK,
            Self::Infinite => true,
        }
    }
}

/// Any plane curve this kernel understands.
#[derive(Debug, Clone, PartialEq)]
pub enum Curve {
    /// A straight segment.
    Line(Line),
    /// A full circle.
    Circle(Circle),
    /// A circular arc.
    Arc(Arc),
    /// An elliptical arc, up to the whole ellipse.
    Ellipse(EllipseArc),
    /// A chain of straight and arc segments.
    Polyline(Polyline),
    /// A NURBS curve — a drawing's SPLINE.
    Nurbs(NurbsCurve),
    /// A ray, bounded at its origin only.
    Ray(Ray),
    /// An infinite construction line.
    XLine(XLine),
}

impl Curve {
    /// How far this curve's parameter runs.
    pub fn extent(&self) -> Extent {
        match self {
            Self::Ray(_) => Extent::Forward,
            Self::XLine(_) => Extent::Infinite,
            _ => Extent::Bounded,
        }
    }

    /// Whether the curve is straight, and so answered in closed form against
    /// anything else this module knows.
    pub fn is_straight(&self) -> bool {
        matches!(self, Self::Line(_) | Self::Ray(_) | Self::XLine(_))
    }

    pub(crate) fn rectangle_side(&self, bounds: [[f64; 2]; 2]) -> Option<usize> {
        let endpoints = [self.point_at(0.0), self.point_at(1.0)];
        for fixed in 0..2 {
            let varying = 1 - fixed;
            for side in 0..2 {
                let fixed_value = bounds[fixed][side];
                let on_side = match self {
                    Self::Line(line) => [line.start, line.end]
                        .iter()
                        .all(|point| parameter_near(point[fixed], fixed_value)),
                    Self::Nurbs(curve) => curve.control_points().iter().all(|point| {
                        parameter_near(point[fixed], fixed_value)
                            && parameter_within(point[varying], bounds[varying])
                    }),
                    _ => return None,
                };
                let covers = (parameter_near(endpoints[0][varying], bounds[varying][0])
                    && parameter_near(endpoints[1][varying], bounds[varying][1]))
                    || (parameter_near(endpoints[1][varying], bounds[varying][0])
                        && parameter_near(endpoints[0][varying], bounds[varying][1]));
                if on_side && covers {
                    return Some(fixed * 2 + side);
                }
            }
        }
        None
    }

    /// A point on the curve and the vector its parameter advances by, for the
    /// straight kinds.
    pub fn as_ray(&self) -> Option<([f64; 2], [f64; 2])> {
        match self {
            Self::Line(line) => Some((line.start, line.direction())),
            Self::Ray(ray) => Some((ray.origin, ray.direction)),
            Self::XLine(line) => Some((line.base, line.direction)),
            _ => None,
        }
    }

    /// A polyline taken apart into the lines and arcs it is made of.
    ///
    /// Empty for everything else, which is what lets a caller ask without
    /// checking first.
    pub fn segments(&self) -> Vec<Curve> {
        let Self::Polyline(polyline) = self else {
            return Vec::new();
        };
        let count = polyline_segment_count(polyline);
        let vertices = polyline.vertices.len();
        (0..count)
            .map(|index| {
                let start = polyline.vertices[index].position;
                let end = polyline.vertices[(index + 1) % vertices].position;
                match polyline.segment_arc(index) {
                    Some(arc) => {
                        // Arcs here run counter-clockwise, so a clockwise bulge
                        // is stored with its ends the other way round. Only the
                        // shape matters to the caller, not the direction.
                        let (from, to) = if arc.sweep >= 0.0 {
                            (arc.start_angle, arc.start_angle + arc.sweep)
                        } else {
                            (arc.end_angle, arc.end_angle - arc.sweep)
                        };
                        Curve::Arc(Arc {
                            centre: arc.center,
                            radius: arc.radius,
                            start_angle: from,
                            end_angle: to,
                        })
                    }
                    None => Curve::Line(Line { start, end }),
                }
            })
            .collect()
    }

    /// Whether the curve returns to where it started.
    pub fn is_closed(&self) -> bool {
        match self {
            Self::Line(_) => false,
            Self::Circle(_) => true,
            Self::Arc(arc) => closes_within_policy(arc.sweep(), arc.radius),
            Self::Ellipse(arc) => closes_within_policy(
                arc.sweep(),
                arc.ellipse.major_radius.max(arc.ellipse.minor_radius),
            ),
            Self::Polyline(polyline) => polyline.closed,
            Self::Nurbs(curve) => curve.is_closed(),
            Self::Ray(_) | Self::XLine(_) => false,
        }
    }

    /// The point at parameter `t`, which runs `0..=1` from start to end.
    ///
    /// Outside that range the result continues along the curve's own
    /// extension where one exists, so an extend can ask where a parameter past
    /// the end would land.
    pub fn point_at(&self, t: f64) -> [f64; 2] {
        if !t.is_finite() {
            return [f64::NAN; 2];
        }
        match self {
            Self::Line(line) => {
                let d = line.direction();
                [line.start[0] + t * d[0], line.start[1] + t * d[1]]
            }
            Self::Circle(circle) => {
                let angle = t * TAU;
                [
                    circle.centre[0] + circle.radius * angle.cos(),
                    circle.centre[1] + circle.radius * angle.sin(),
                ]
            }
            Self::Arc(arc) => {
                let angle = normalize_angle(arc.start_angle) + t * arc.sweep();
                [
                    arc.centre[0] + arc.radius * angle.cos(),
                    arc.centre[1] + arc.radius * angle.sin(),
                ]
            }
            Self::Ellipse(arc) => arc
                .ellipse
                .point_at(arc.start_parameter + t * arc.sweep()),
            Self::Polyline(polyline) => point_on_polyline(polyline, t),
            Self::Nurbs(curve) => curve.point_at(t),
            Self::Ray(ray) => [
                ray.origin[0] + t * ray.direction[0],
                ray.origin[1] + t * ray.direction[1],
            ],
            Self::XLine(line) => [
                line.base[0] + t * line.direction[0],
                line.base[1] + t * line.direction[1],
            ],
        }
    }

    /// The parameter at `point`, the inverse of [`point_at`](Self::point_at).
    ///
    /// The point is assumed to lie on the curve; one that does not is
    /// projected, which is what makes this usable for turning an intersection
    /// into a pair of parameters without every case having to carry them.
    pub fn parameter_at(&self, point: [f64; 2]) -> f64 {
        if !point.iter().all(|value| value.is_finite()) {
            return f64::NAN;
        }
        match self {
            Self::Line(line) => projection_parameter(line.start, line.direction(), point),
            Self::Circle(circle) => {
                let angle = (point[1] - circle.centre[1]).atan2(point[0] - circle.centre[0]);
                normalize_angle(angle) / TAU
            }
            Self::Arc(arc) => {
                let angle = (point[1] - arc.centre[1]).atan2(point[0] - arc.centre[0]);
                arc_parameter(angle, arc.start_angle, arc.end_angle)
            }
            Self::Ellipse(arc) => ellipse_arc_parameter(arc, point),
            Self::Polyline(polyline) => parameter_on_polyline(polyline, point),
            Self::Nurbs(curve) => curve.parameter_at(point),
            Self::Ray(ray) => projection_parameter(ray.origin, ray.direction, point),
            Self::XLine(line) => projection_parameter(line.base, line.direction, point),
        }
    }

    /// The number of segments a polyline has, or 1 for everything else.
    ///
    /// Parameters on a polyline are shared out evenly between its segments, so
    /// this is what converts between a segment-local position and a curve
    /// parameter.
    pub fn segment_count(&self) -> usize {
        match self {
            Self::Polyline(polyline) => polyline_segment_count(polyline),
            _ => 1,
        }
    }

    /// Samples the curve into a polyline of points.
    ///
    /// `segments_per_radian` sets how finely curved parts are cut; straight
    /// ones ignore it. Both endpoints are included. A spline's true break is not
    /// bridged: the left branch ends on its own end point, then a NaN pair
    /// separates it from the right branch.
    pub fn tessellate(&self, segments_per_radian: f64) -> Vec<[f64; 2]> {
        let max_angle = if segments_per_radian.is_finite() && segments_per_radian > 0.0 {
            1.0 / segments_per_radian
        } else {
            crate::tessellation::DEFAULT_ANGLE
        };
        self.tessellate_angle(max_angle)
    }
}

/// The nearest source parameters for points where distance stops changing.
/// Ellipses and NURBS are solved from their source equations; polylines are
/// dispatched to their original line/arc segments and mapped back to the
/// shared parameter.
pub(crate) fn stationary_distance_parameters(curve: &Curve, from: [f64; 2]) -> Vec<f64> {
    stationary_parameters(curve, from, false)
}

/// The source parameters where a line from `from` is tangent to a curve,
/// represented by `(C(t)-from) × C'(t) = 0`.
pub(crate) fn stationary_cross_parameters(curve: &Curve, from: [f64; 2]) -> Vec<f64> {
    stationary_parameters(curve, from, true)
}

/// Interior source parameters where a world-coordinate reaches an extremum.
/// Endpoints remain the caller's responsibility.
pub(crate) fn coordinate_extrema_parameters(curve: &Curve, axis: usize) -> Option<Vec<f64>> {
    if axis > 1 {
        return None;
    }
    let mut roots = match curve {
        Curve::Nurbs(spline) if spline.source_is_valid() => Some(
            spline.stationary_parameters([0.0, 0.0], Stationarity::Coordinate(axis)),
        ),
        Curve::Nurbs(_) => None,
        Curve::Ellipse(arc) => {
            let ellipse = arc.ellipse;
            if !ellipse.major_radius.is_finite()
                || !ellipse.minor_radius.is_finite()
                || ellipse.major_radius <= 0.0
                || ellipse.minor_radius <= 0.0
                || !ellipse.centre.iter().all(|value| value.is_finite())
                || !ellipse.major_axis.iter().all(|value| value.is_finite())
                || (ellipse.major_axis[0].hypot(ellipse.major_axis[1]) - 1.0).abs()
                    > f64::EPSILON * 128.0
                || !arc.start_parameter.is_finite()
                || !arc.end_parameter.is_finite()
                || !arc.sweep().is_finite()
            {
                None
            } else {
                let minor = ellipse.minor_axis();
                let a = ellipse.major_radius * ellipse.major_axis[axis];
                let b = ellipse.minor_radius * minor[axis];
                if a == 0.0 && b == 0.0 {
                    Some(Vec::new())
                } else {
                    Some(
                        [b.atan2(a), b.atan2(a) + std::f64::consts::PI]
                        .into_iter()
                        .filter_map(|angle| ellipse_arc_source_parameter(arc, angle))
                        .collect(),
                    )
                }
            }
        }
        Curve::Circle(circle)
            if circle.centre.iter().all(|value| value.is_finite())
                && circle.radius.is_finite()
                && circle.radius >= 0.0 =>
        {
            let angles = if axis == 0 {
                [0.0, std::f64::consts::PI]
            } else {
                [std::f64::consts::FRAC_PI_2, 3.0 * std::f64::consts::FRAC_PI_2]
            };
            Some(angles
                .into_iter()
                .filter_map(|angle| circle_source_parameter(curve, angle))
                .collect())
        }
        Curve::Arc(arc)
            if arc.centre.iter().all(|value| value.is_finite())
                && arc.radius.is_finite()
                && arc.radius >= 0.0
                && arc.start_angle.is_finite()
                && arc.end_angle.is_finite() =>
        {
            let angles = if axis == 0 {
                [0.0, std::f64::consts::PI]
            } else {
                [std::f64::consts::FRAC_PI_2, 3.0 * std::f64::consts::FRAC_PI_2]
            };
            Some(angles
                .into_iter()
                .filter_map(|angle| circle_source_parameter(curve, angle))
                .collect())
        }
        Curve::Polyline(polyline) => {
            let segments = curve.segments();
            if polyline
                .vertices
                .iter()
                .flat_map(|vertex| vertex.position)
                .any(|value| !value.is_finite())
            {
                return None;
            }
            let mut mapped = Vec::new();
            for (index, segment) in segments.iter().enumerate() {
                for parameter in coordinate_extrema_parameters(segment, axis)? {
                    mapped.push(map_polyline_parameter(polyline, index, parameter));
                }
            }
            Some(mapped)
        }
        Curve::Line(line)
            if line.start.iter().chain(line.end.iter()).all(|value| value.is_finite()) =>
        {
            Some(Vec::new())
        }
        Curve::Ray(ray)
            if ray.origin.iter().chain(ray.direction.iter()).all(|value| value.is_finite()) =>
        {
            Some(Vec::new())
        }
        Curve::XLine(line)
            if line.base.iter().chain(line.direction.iter()).all(|value| value.is_finite()) =>
        {
            Some(Vec::new())
        }
        Curve::Circle(_) | Curve::Arc(_) | Curve::Line(_) | Curve::Ray(_) | Curve::XLine(_) => None,
    };
    let roots = roots.as_mut()?;
    sort_unique_parameters(roots);
    Some(roots.clone())
}

/// Whether a sweep of `sweep` radians closes a curve of `size`: the gap to a
/// full turn, measured along the curve's own size, is within the length policy
/// (K3-014). An angle test on its own closes a 0.5 mm gap on a 1e6 mm radius.
fn closes_within_policy(sweep: f64, size: f64) -> bool {
    let gap = (sweep - TAU).abs() * size.abs();
    gap <= length_tolerance(size.abs())
}

fn stationary_parameters(curve: &Curve, from: [f64; 2], tangent: bool) -> Vec<f64> {
    if !from.iter().all(|value| value.is_finite()) {
        return Vec::new();
    }
    let mut roots = match curve {
        Curve::Line(line) => {
            if tangent {
                Vec::new()
            } else {
                let t = projection_parameter(line.start, line.direction(), from);
                t.is_finite().then_some(t).into_iter().collect()
            }
        }
        Curve::Ray(ray) => {
            if tangent {
                Vec::new()
            } else {
                let t = projection_parameter(ray.origin, ray.direction, from);
                t.is_finite().then_some(t).into_iter().collect()
            }
        }
        Curve::XLine(line) => {
            if tangent {
                Vec::new()
            } else {
                let t = projection_parameter(line.base, line.direction, from);
                t.is_finite().then_some(t).into_iter().collect()
            }
        }
        Curve::Circle(_) | Curve::Arc(_) => circle_stationary_parameters(curve, from, tangent),
        Curve::Ellipse(arc) => {
            let Some((u, v)) = ellipse_local_query(&arc.ellipse, from) else {
                return Vec::new();
            };
            let equation = if tangent {
                EllipseStationarity::Tangent
            } else {
                EllipseStationarity::Distance
            };
            ellipse_stationary_parameters(
                arc.ellipse.major_radius,
                arc.ellipse.minor_radius,
                u,
                v,
                equation,
            )
            .into_iter()
            .filter_map(|angle| ellipse_arc_source_parameter(arc, angle))
            .collect()
        }
        Curve::Polyline(polyline) => {
            let count = polyline_segment_count(polyline);
            let segments = curve.segments();
            let mut mapped = Vec::new();
            for (index, segment) in segments.iter().enumerate() {
                let reverse = polyline
                    .segment_arc(index)
                    .is_some_and(|arc| arc.sweep < 0.0);
                for parameter in stationary_parameters(segment, from, tangent) {
                    // A segment's supporting line can have a foot outside
                    // that segment. Validate locally before mapping into the
                    // polyline, where an invalid local t could look in-range.
                    if !segment.extent().holds(parameter) {
                        continue;
                    }
                    let parameter = parameter.clamp(0.0, 1.0);
                    let local = if reverse { 1.0 - parameter } else { parameter };
                    mapped.push((index as f64 + local) / count as f64);
                }
            }
            mapped
        }
        Curve::Nurbs(spline) => spline.stationary_parameters(
            from,
            if tangent {
                Stationarity::Cross
            } else {
                Stationarity::Distance
            },
        ),
    };
    roots.retain(|parameter| parameter.is_finite());
    sort_unique_parameters(&mut roots);
    roots
}

fn circle_stationary_parameters(curve: &Curve, from: [f64; 2], tangent: bool) -> Vec<f64> {
    let (centre, radius) = match curve {
        Curve::Circle(circle) => (circle.centre, circle.radius),
        Curve::Arc(arc) => (arc.centre, arc.radius),
        _ => return Vec::new(),
    };
    if !centre.iter().all(|value| value.is_finite()) || !radius.is_finite() || radius <= 0.0 {
        return Vec::new();
    }
    let (Some(dx), Some(dy)) = (
        finite_difference(from[0], centre[0]),
        finite_difference(from[1], centre[1]),
    ) else {
        return Vec::new();
    };
    let distance = dx.hypot(dy);
    if !distance.is_finite() || distance == 0.0 {
        return Vec::new();
    }
    let base = dy.atan2(dx);
    let angles: Vec<f64> = if tangent {
        if distance < radius {
            return Vec::new();
        }
        let offset = (radius / distance).clamp(-1.0, 1.0).acos();
        if offset == 0.0 {
            vec![base]
        } else {
            vec![base + offset, base - offset]
        }
    } else {
        vec![base, base + std::f64::consts::PI]
    };
    let mut parameters = Vec::new();
    for angle in angles {
        if !circle_angle_on_curve(curve, angle) {
            continue;
        }
        let point = [centre[0] + radius * angle.cos(), centre[1] + radius * angle.sin()];
        let parameter = curve.parameter_at(point);
        if parameter.is_finite() {
            parameters.push(parameter);
        }
    }
    sort_unique_parameters(&mut parameters);
    parameters
}

fn circle_angle_on_curve(curve: &Curve, angle: f64) -> bool {
    let Curve::Arc(arc) = curve else {
        return true;
    };
    let sweep = arc.sweep();
    if !sweep.is_finite() {
        return false;
    }
    let travelled = (normalize_angle(angle) - normalize_angle(arc.start_angle)).rem_euclid(TAU);
    travelled <= sweep + f64::EPSILON * 128.0 * sweep.max(1.0)
}

fn circle_source_parameter(curve: &Curve, angle: f64) -> Option<f64> {
    if !circle_angle_on_curve(curve, angle) {
        return None;
    }
    let point = match curve {
        Curve::Circle(circle) => [
            circle.centre[0] + circle.radius * angle.cos(),
            circle.centre[1] + circle.radius * angle.sin(),
        ],
        Curve::Arc(arc) => [
            arc.centre[0] + arc.radius * angle.cos(),
            arc.centre[1] + arc.radius * angle.sin(),
        ],
        _ => return None,
    };
    let parameter = curve.parameter_at(point);
    parameter.is_finite().then_some(parameter)
}

fn ellipse_local_query(ellipse: &Ellipse, point: [f64; 2]) -> Option<(f64, f64)> {
    if !point.iter().chain(ellipse.centre.iter()).all(|value| value.is_finite())
        || !ellipse.major_axis.iter().all(|value| value.is_finite())
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
    {
        return None;
    }
    let axis_length = ellipse.major_axis[0].hypot(ellipse.major_axis[1]);
    if (axis_length - 1.0).abs() > f64::EPSILON * 128.0 {
        return None;
    }
    let (Some(dx), Some(dy)) = (
        finite_difference(point[0], ellipse.centre[0]),
        finite_difference(point[1], ellipse.centre[1]),
    ) else {
        return None;
    };
    let nx = ellipse.major_axis[0];
    let ny = ellipse.major_axis[1];
    let u = dx * nx + dy * ny;
    let v = -dx * ny + dy * nx;
    (u.is_finite() && v.is_finite()).then_some((u, v))
}

fn ellipse_arc_source_parameter(arc: &EllipseArc, angle: f64) -> Option<f64> {
    let sweep = arc.sweep();
    if !angle.is_finite()
        || !arc.start_parameter.is_finite()
        || !sweep.is_finite()
        || sweep <= 0.0
    {
        return None;
    }
    let travelled = (angle - arc.start_parameter).rem_euclid(TAU);
    let slack = f64::EPSILON * 128.0 * sweep.max(1.0);
    (travelled <= sweep + slack).then_some((travelled.min(sweep) / sweep).clamp(0.0, 1.0))
}

fn ellipse_arc_parameter(arc: &EllipseArc, point: [f64; 2]) -> f64 {
    let Some((u, v)) = ellipse_local_query(&arc.ellipse, point) else {
        return f64::NAN;
    };
    let sweep = arc.sweep();
    if !sweep.is_finite() || sweep <= 0.0 {
        return f64::NAN;
    }
    let mut parameters = vec![0.0, 1.0];
    parameters.extend(
        ellipse_stationary_parameters(
            arc.ellipse.major_radius,
            arc.ellipse.minor_radius,
            u,
            v,
            EllipseStationarity::Distance,
        )
        .into_iter()
        .filter_map(|angle| ellipse_arc_source_parameter(arc, angle)),
    );
    sort_unique_parameters(&mut parameters);
    let mut best = f64::NAN;
    let mut best_distance = f64::INFINITY;
    for parameter in parameters {
        let candidate = arc
            .ellipse
            .point_at(arc.start_parameter + parameter * sweep);
        let distance = point_distance(candidate, point);
        if distance < best_distance || (distance == best_distance && parameter < best) {
            best = parameter;
            best_distance = distance;
        }
    }
    best
}

fn point_distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (Some(dx), Some(dy)) = (finite_difference(a[0], b[0]), finite_difference(a[1], b[1]))
    else {
        return f64::INFINITY;
    };
    dx.hypot(dy)
}

fn projection_parameter(origin: [f64; 2], direction: [f64; 2], point: [f64; 2]) -> f64 {
    if !origin
        .iter()
        .chain(direction.iter())
        .chain(point.iter())
        .all(|value| value.is_finite())
    {
        return f64::NAN;
    }
    let direction_scale = direction[0].abs().max(direction[1].abs());
    if direction_scale == 0.0 || !direction_scale.is_finite() {
        return f64::NAN;
    }
    let unit = [direction[0] / direction_scale, direction[1] / direction_scale];
    let (Some(dx), Some(dy)) = (
        finite_difference(point[0], origin[0]),
        finite_difference(point[1], origin[1]),
    ) else {
        return f64::NAN;
    };
    let (along_x, along_y) = (dx / direction_scale, dy / direction_scale);
    let denominator = unit[0] * unit[0] + unit[1] * unit[1];
    let parameter = (along_x * unit[0] + along_y * unit[1]) / denominator;
    parameter.is_finite().then_some(parameter).unwrap_or(f64::NAN)
}

fn finite_difference(a: f64, b: f64) -> Option<f64> {
    let difference = a - b;
    if difference.is_finite() {
        Some(difference)
    } else {
        let recovered = (a * 0.5 - b * 0.5) * 2.0;
        recovered.is_finite().then_some(recovered)
    }
}

fn map_polyline_parameter(polyline: &Polyline, index: usize, local: f64) -> f64 {
    let count = polyline_segment_count(polyline);
    if count == 0 {
        f64::NAN
    } else {
        let reverse = polyline
            .segment_arc(index)
            .is_some_and(|arc| arc.sweep < 0.0);
        let local = if reverse { 1.0 - local } else { local };
        (index as f64 + local) / count as f64
    }
}

fn sort_unique_parameters(parameters: &mut Vec<f64>) {
    parameters.retain(|parameter| parameter.is_finite());
    parameters.sort_by(f64::total_cmp);
    parameters.dedup_by(|a, b| *a == *b);
}

fn parameter_near(a: f64, b: f64) -> bool {
    (a - b).abs() <= f64::EPSILON * 128.0 * a.abs().max(b.abs()).max(1.0)
}

fn parameter_within(value: f64, bounds: [f64; 2]) -> bool {
    let scale = value
        .abs()
        .max(bounds[0].abs())
        .max(bounds[1].abs())
        .max(1.0);
    value >= bounds[0] - f64::EPSILON * 128.0 * scale
        && value <= bounds[1] + f64::EPSILON * 128.0 * scale
}

/// Segments in a polyline: one per vertex when closed, one fewer when open.
fn polyline_segment_count(polyline: &Polyline) -> usize {
    let vertices = polyline.vertices.len();
    if vertices < 2 {
        0
    } else if polyline.closed {
        vertices
    } else {
        vertices - 1
    }
}

/// Splits a curve parameter into a segment index and a position within it.
fn split_parameter(polyline: &Polyline, t: f64) -> Option<(usize, f64)> {
    let count = polyline_segment_count(polyline);
    if count == 0 {
        return None;
    }
    let scaled = (t * count as f64).clamp(0.0, count as f64);
    let index = (scaled.floor() as usize).min(count - 1);
    Some((index, scaled - index as f64))
}

fn point_on_polyline(polyline: &Polyline, t: f64) -> [f64; 2] {
    let Some((index, local)) = split_parameter(polyline, t) else {
        return polyline
            .vertices
            .first()
            .map(|v| v.position)
            .unwrap_or([0.0, 0.0]);
    };
    let count = polyline.vertices.len();
    let start = polyline.vertices[index].position;
    let end = polyline.vertices[(index + 1) % count].position;
    match polyline.segment_arc(index) {
        Some(arc) => arc.sample(local),
        None => Vec2::from(start).lerp(Vec2::from(end), local).to_array(),
    }
}

/// Nearest point on a polyline, as a curve parameter.
fn parameter_on_polyline(polyline: &Polyline, point: [f64; 2]) -> f64 {
    let count = polyline_segment_count(polyline);
    if count == 0 {
        return f64::NAN;
    }
    let vertices = polyline.vertices.len();
    let mut best = (f64::INFINITY, f64::NAN);
    for index in 0..count {
        let start = polyline.vertices[index].position;
        let end = polyline.vertices[(index + 1) % vertices].position;
        let local = match polyline.segment_arc(index) {
            Some(arc) => {
                let angle = (point[1] - arc.center[1]).atan2(point[0] - arc.center[0]);
                // The arc's own rule, which reads the nearer end for an angle in
                // the gap outside the arc: a point just before the start is 0,
                // not the far end. A clockwise bulge is the same arc run the
                // other way, so its parameter is the complement.
                if arc.sweep >= 0.0 {
                    arc_parameter(angle, arc.start_angle, arc.start_angle + arc.sweep)
                } else {
                    1.0 - arc_parameter(angle, arc.start_angle + arc.sweep, arc.start_angle)
                }
            }
            None => {
                let direction = [end[0] - start[0], end[1] - start[1]];
                projection_parameter(start, direction, point).clamp(0.0, 1.0)
            }
        };
        if !local.is_finite() {
            continue;
        }
        let candidate = (index as f64 + local) / count as f64;
        let distance = point_distance(point_on_polyline(polyline, candidate), point);
        if distance < best.0 {
            best = (distance, candidate);
        }
    }
    best.1
}

#[cfg(test)]
mod tests {
    /// A bulge arc is a semicircle from (0, 0) to (1000, 0), counter-clockwise,
    /// so its centre is (500, 0) and it runs below the chord.
    fn semicircle_polyline() -> crate::geom2d::Curve {
        use crate::geom2d::{Curve, Polyline, PolylineVertex};
        Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex {
                    position: [0.0, 0.0],
                    bulge: 1.0,
                },
                PolylineVertex::straight([1000.0, 0.0]),
            ],
            closed: false,
        })
    }

    /// A point just outside the bulge arc, past its start, belongs to the start
    /// end of the arc, not to the far end. Before the fix it clamped to the far
    /// end (parameter 1), because the angle wrapped round the full turn.
    #[test]
    fn a_point_just_before_a_bulge_arc_start_reads_the_start() {
        use std::f64::consts::PI;
        let curve = semicircle_polyline();
        let before = [500.0 + 500.0 * (PI - 0.01).cos(), 500.0 * (PI - 0.01).sin()];
        let t = curve.parameter_at(before);
        assert!(t < 1e-3, "a point past the start should read the start, got {t}");
        let past_end = [500.0 + 500.0 * 0.01f64.cos(), 500.0 * 0.01f64.sin()];
        let far = curve.parameter_at(past_end);
        assert!(far > 1.0 - 1e-3, "a point past the far end should read it, got {far}");
    }

    #[test]
    fn polyline_perpendiculars_validate_each_local_segment_extent() {
        use crate::geom2d::{Curve, Polyline, PolylineVertex, perpendicular_from};
        let curve = Curve::Polyline(Polyline {
            vertices: [[0., 0.], [1., 0.], [1., 1.]].into_iter()
                .map(PolylineVertex::straight).collect(),
            closed: false,
        });
        let feet = perpendicular_from(&curve, [2., 0.5]);
        assert_eq!(feet.len(), 1, "{feet:?}");
        assert_eq!(feet[0].point, [1., 0.5]);
        assert_eq!(feet[0].t, 0.75);
        assert!(perpendicular_from(&curve, [2., -0.5]).is_empty());
    }
    use super::*;
    use crate::geom2d::polyline::PolylineVertex;
    use std::f64::consts::FRAC_PI_2;

    fn close(a: [f64; 2], b: [f64; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9
    }

    #[test]
    fn every_curve_runs_from_zero_to_one() {
        let curves = [
            Curve::Line(Line {
                start: [1.0, 2.0],
                end: [5.0, 7.0],
            }),
            Curve::Arc(Arc {
                centre: [0.0, 0.0],
                radius: 3.0,
                start_angle: 0.0,
                end_angle: FRAC_PI_2,
            }),
            Curve::Ellipse(EllipseArc {
                ellipse: Ellipse {
                    centre: [2.0, 2.0],
                    major_radius: 4.0,
                    minor_radius: 1.0,
                    major_axis: [1.0, 0.0],
                },
                start_parameter: 0.0,
                end_parameter: 1.0,
            }),
        ];
        for curve in curves {
            let start = curve.point_at(0.0);
            let mid = curve.point_at(0.5);
            let end = curve.point_at(1.0);
            assert!(!close(start, end), "start and end should differ");
            assert!(!close(start, mid) && !close(mid, end));
        }
    }

    #[test]
    fn a_line_parameter_is_the_fraction_along_it() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [10.0, 0.0],
        });
        assert!(close(line.point_at(0.0), [0.0, 0.0]));
        assert!(close(line.point_at(0.25), [2.5, 0.0]));
        assert!(close(line.point_at(1.0), [10.0, 0.0]));
    }

    #[test]
    fn a_tiny_line_keeps_its_projection_parameter() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [4e-15, 0.0],
        });
        let parameter = line.parameter_at([1e-15, 2e-15]);
        assert!((parameter - 0.25).abs() < 1e-12, "t={parameter}");
        assert!(close(line.point_at(parameter), [1e-15, 0.0]));
    }

    #[test]
    fn invalid_or_degenerate_straight_projection_is_not_a_fabricated_zero() {
        let zero = Curve::Line(Line {
            start: [2.0, 3.0],
            end: [2.0, 3.0],
        });
        assert!(zero.parameter_at([2.0, 3.0]).is_nan());
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [1.0, 0.0],
        });
        assert!(line.parameter_at([f64::NAN, 0.0]).is_nan());
        assert!(!Extent::Infinite.holds(f64::NAN));
    }

    #[test]
    fn partial_ellipse_projection_checks_every_source_stationary_point() {
        let curve = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 5.0,
                minor_radius: 2.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: std::f64::consts::PI,
            end_parameter: std::f64::consts::TAU,
        });
        let query = [0.1, 0.01];
        let parameter = curve.parameter_at(query);
        assert!(parameter > 0.45 && parameter < 0.6, "t={parameter}");
        let nearest = curve.point_at(parameter);
        assert!(Vec2::from(nearest).distance(Vec2::from(query)) < 2.1);
        assert!(
            Vec2::from(curve.point_at(0.0)).distance(Vec2::from(query)) > 4.9
                && Vec2::from(curve.point_at(1.0)).distance(Vec2::from(query)) > 4.8
        );
    }

    #[test]
    fn a_parameter_past_the_end_continues_the_line() {
        // What EXTEND needs: where would the line reach if it kept going.
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [10.0, 0.0],
        });
        assert!(close(line.point_at(1.5), [15.0, 0.0]));
        assert!(close(line.point_at(-0.5), [-5.0, 0.0]));
    }

    #[test]
    fn an_arc_parameter_walks_its_own_sweep() {
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 1.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        assert!(close(arc.point_at(0.0), [1.0, 0.0]));
        assert!(close(arc.point_at(1.0), [0.0, 1.0]));
        let mid = arc.point_at(0.5);
        assert!((mid[0] - mid[1]).abs() < 1e-9, "should be at 45°");
    }

    #[test]
    fn closedness_is_reported_per_shape() {
        assert!(!Curve::Line(Line {
            start: [0.0, 0.0],
            end: [1.0, 0.0]
        })
        .is_closed());
        assert!(Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 1.0
        })
        .is_closed());
        assert!(Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 1.0,
            start_angle: 1.0,
            end_angle: 1.0,
        })
        .is_closed());
        assert!(!Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 1.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        })
        .is_closed());
    }

    #[test]
    fn a_polyline_shares_its_parameter_between_segments() {
        // Three straight segments; the parameter is a third each.
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([1.0, 0.0]),
                PolylineVertex::straight([2.0, 0.0]),
                PolylineVertex::straight([3.0, 0.0]),
            ],
            closed: false,
        });
        assert_eq!(polyline.segment_count(), 3);
        assert!(close(polyline.point_at(0.0), [0.0, 0.0]));
        assert!(close(polyline.point_at(1.0 / 3.0), [1.0, 0.0]));
        assert!(close(polyline.point_at(0.5), [1.5, 0.0]));
        assert!(close(polyline.point_at(1.0), [3.0, 0.0]));
    }

    #[test]
    fn a_closed_polyline_has_a_segment_back_to_the_start() {
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([1.0, 0.0]),
                PolylineVertex::straight([1.0, 1.0]),
            ],
            closed: true,
        });
        assert_eq!(polyline.segment_count(), 3);
        assert!(polyline.is_closed());
        assert!(close(polyline.point_at(1.0), [0.0, 0.0]), "should return home");
    }

    #[test]
    fn a_polyline_arc_segment_bulges() {
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::curved([0.0, 0.0], 1.0),
                PolylineVertex::straight([2.0, 0.0]),
            ],
            closed: false,
        });
        // Halfway along the single segment is the top of the half circle,
        // which for a positive bulge sits below the chord.
        let mid = polyline.point_at(0.5);
        assert!((mid[0] - 1.0).abs() < 1e-9);
        assert!((mid[1] + 1.0).abs() < 1e-9, "expected the arc, got {mid:?}");
    }

    #[test]
    fn tessellation_keeps_both_endpoints() {
        for curve in [
            Curve::Line(Line {
                start: [0.0, 0.0],
                end: [4.0, 3.0],
            }),
            Curve::Arc(Arc {
                centre: [0.0, 0.0],
                radius: 2.0,
                start_angle: 0.0,
                end_angle: 1.0,
            }),
        ] {
            let points = curve.tessellate(20.0);
            assert!(close(*points.first().unwrap(), curve.point_at(0.0)));
            assert!(close(*points.last().unwrap(), curve.point_at(1.0)));
        }
    }

    #[test]
    fn a_straight_line_needs_only_its_endpoints() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [100.0, 0.0],
        });
        assert_eq!(line.tessellate(50.0).len(), 2);
    }

    #[test]
    fn a_tessellated_arc_stays_on_its_circle() {
        let arc = Curve::Arc(Arc {
            centre: [3.0, -4.0],
            radius: 2.5,
            start_angle: 0.5,
            end_angle: 4.0,
        });
        for point in arc.tessellate(20.0) {
            let dx = point[0] - 3.0;
            let dy = point[1] + 4.0;
            assert!(((dx * dx + dy * dy).sqrt() - 2.5).abs() < 1e-9);
        }
    }

    #[test]
    fn a_degenerate_polyline_does_not_panic() {
        let lone = Curve::Polyline(Polyline {
            vertices: vec![PolylineVertex::straight([2.0, 3.0])],
            closed: false,
        });
        assert_eq!(lone.segment_count(), 0);
        assert!(close(lone.point_at(0.5), [2.0, 3.0]));
        assert_eq!(lone.tessellate(20.0).len(), 1);

        let empty = Curve::Polyline(Polyline::new());
        assert!(close(empty.point_at(0.5), [0.0, 0.0]));
        assert!(empty.tessellate(20.0).is_empty());
    }

    /// K3-014: whether an arc closes is the same answer at every drawing scale.
    /// A gap of `gap` radians is `gap * radius` long; the policy closes it below
    /// 1e-9 of the radius, so a 5e-10 radian gap closes at 1e-3, 1 and 1e6 alike,
    /// and a 2e-9 radian gap stays open at all three. The old absolute 1e-9
    /// radian test closed the 5e-10 gap at 1e6 (a 5e-4 mm gap) and was blind to
    /// the length of every gap below its own angle.
    #[test]
    fn a_closing_gap_is_judged_by_its_length_at_every_scale() {
        for radius in [1e-3, 1.0, 1e6] {
            let arc = |gap: f64| {
                Curve::Arc(super::Arc {
                    centre: [0.0, 0.0],
                    radius,
                    start_angle: 0.0,
                    end_angle: std::f64::consts::TAU - gap,
                })
            };
            assert!(arc(5e-10).is_closed(), "a 5e-10 rad gap at radius {radius}");
            assert!(!arc(2e-9).is_closed(), "a 2e-9 rad gap at radius {radius}");
        }
    }
}
