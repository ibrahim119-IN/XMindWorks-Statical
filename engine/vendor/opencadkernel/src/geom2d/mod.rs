//! 2D curve algebra.
//!
//! This layer answers the questions the rest of the kernel asks constantly:
//! where do two curves meet, what does this loop offset to, is this point
//! inside, which fragments chain into a closed boundary. Editing commands
//! sit directly on it, and the B-rep layer reaches down into it whenever it
//! has to work in a face's parameter space.
//!
//! Everything here obeys the coordinate policy in [`frame`].

pub mod angle;
pub mod arclength;
pub mod area;
pub mod arrangement;
pub mod band;
mod boundary_recovery;
pub mod clip;
pub mod centerline;
pub mod containment;
pub mod construct;
#[cfg(feature = "brep")]
pub(crate) mod constrained;
pub mod constraint_inference;
pub mod cross;
pub mod curve;
pub mod curve_offset;
pub mod deviation;
pub mod dimension;
pub mod fillet;
pub mod frame;
pub mod gradient;
pub mod inset;
pub mod intersect;
pub mod nurbs;
#[cfg(feature = "offset")]
pub mod offset;
pub mod polyline;
pub mod polyline_edit;
pub mod polygon_ops;
pub mod snap;
pub mod tessellate;
pub mod triangulate;
pub mod transform;
pub mod vec;

pub use angle::{angle_within_arc, arc_parameter, arc_span, normalize_angle, normalize_signed};
pub use arrangement::{
    bounded_faces, segment_crossing, segment_lies_on, signed_area, SegmentCoverage,
    SegmentCrossing,
};
pub use band::{
    polyline_band_boundary, BandBoundaryEdge, BandStationPiece, PolylineBandBoundary,
};
pub use boundary_recovery::{
    boundary_chord_tolerance, refine_spline_boundary, BoundaryRecoveryError,
};
pub use clip::{break_spans, inside_pieces, inside_spans, trim_spans};
pub use centerline::{centerline_between, CenterLineGeometry};
pub use containment::{closest_point, contains, distance_to, nearest_of, Closest};
pub use constraint_inference::{
    infer_constraints, infer_constraints_with_settings, Endpoint as ConstraintEndpoint,
    InferenceKind, InferenceSettings, InferredConstraint, ParametricPrimitive,
};
pub use dimension::linear_dimension_leader;
pub use construct::{
    arc_from_endpoints_angle, arc_from_endpoints_radius, arc_from_sagitta,
    arc_from_start_tangent, arc_sweep_from_chord, arc_through_points, bounded_arc,
};
pub use cross::{intersect, Crossing};
pub use curve::{Arc, Circle, Curve, EllipseArc, Extent, Line, Ray, XLine};
pub use curve_offset::{offset_as_spline, OffsetSplineError};
pub use nurbs::{NurbsCurve, Parameterization};
pub use frame::Frame;
pub use fillet::{fillet_between_rays, fillets_between, Fillet};
pub use gradient::{gradient_frame, GradientFrame};
pub use inset::{inset_polygon_per_edge, InsetError};
pub use intersect::{
    circle_circle_angles, circle_circle_points, ellipse_circle, line_circle, line_ellipse,
    line_line,
};
#[cfg(feature = "offset")]
pub use offset::{offset_polyline, offset_polyline_with_join, JoinStyle};
pub use polyline::{
    BulgeArc, Polyline, PolylineRange, PolylineRangeSegment, PolylineVertex, RectangleFrame,
};
pub use polyline_edit::{
    move_polyline_segment_parallel, polyline_arc_radius_from_point,
    polyline_segment_parallel_offset, resize_polyline_arc,
};
pub use polygon_ops::subtract_polygon_union;
pub use snap::{
    characteristic_points, nearest_to, perpendicular_from, tangent_from, SnapKind, SnapPoint,
};
pub use tessellate::{arc, ellipse_arc, lerp, DEFAULT_SEGMENTS_PER_RADIAN};
pub use transform::Transform;
pub use triangulate::{
    nesting_depths as ring_nesting_depths, polygon as triangulate, polygon_frame,
    rings as triangulate_rings, PolygonFrame,
};
pub use vec::Vec2;

/// An ellipse in the plane.
///
/// Grouped rather than passed as loose scalars because the four fields are
/// only meaningful together, and because a parameter is not interpretable
/// without the axis it is measured from — see [`Ellipse::point_at`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ellipse {
    /// Centre in world coordinates.
    pub centre: [f64; 2],
    /// Half-length along [`major_axis`](Self::major_axis).
    pub major_radius: f64,
    /// Half-length across it.
    pub minor_radius: f64,
    /// Unit vector along the major axis. The minor direction is this turned a
    /// quarter turn counter-clockwise.
    pub major_axis: [f64; 2],
}

impl Ellipse {
    /// The unit minor direction: [`major_axis`](Self::major_axis) rotated a
    /// quarter turn counter-clockwise.
    pub fn minor_axis(&self) -> [f64; 2] {
        [-self.major_axis[1], self.major_axis[0]]
    }

    /// The point at parameter `t`.
    ///
    /// `t` is the ellipse's own parameter, not an angle measured at the
    /// centre: the two agree only when the radii are equal.
    pub fn point_at(&self, t: f64) -> [f64; 2] {
        let along = self.major_radius * t.cos();
        let across = self.minor_radius * t.sin();
        let minor = self.minor_axis();
        [
            self.centre[0] + along * self.major_axis[0] + across * minor[0],
            self.centre[1] + along * self.major_axis[1] + across * minor[1],
        ]
    }

    /// The derivative `dP/dt` at parameter `t`, in the same parameter as
    /// [`point_at`](Self::point_at). Exact, not a difference quotient.
    pub fn derivative_at(&self, t: f64) -> [f64; 2] {
        let along = -self.major_radius * t.sin();
        let across = self.minor_radius * t.cos();
        let minor = self.minor_axis();
        [
            along * self.major_axis[0] + across * minor[0],
            along * self.major_axis[1] + across * minor[1],
        ]
    }

    /// The parameter of the point on the ellipse nearest to `point`: its
    /// orthogonal projection, not the parameter read off the squashed
    /// direction, which drifts by tens of degrees for a point just off the
    /// curve.
    pub fn closest_parameter(&self, point: [f64; 2]) -> f64 {
        if !point.iter().all(|value| value.is_finite())
            || !self.centre.iter().all(|value| value.is_finite())
            || !self.major_axis.iter().all(|value| value.is_finite())
        {
            return f64::NAN;
        }
        let axis_length = self.major_axis[0].hypot(self.major_axis[1]);
        if !axis_length.is_finite()
            || (axis_length - 1.0).abs() > f64::EPSILON * 128.0
        {
            return f64::NAN;
        }
        let rx = point[0] - self.centre[0];
        let ry = point[1] - self.centre[1];
        if !rx.is_finite() || !ry.is_finite() {
            return f64::NAN;
        }
        let (nx, ny) = (self.major_axis[0], self.major_axis[1]);
        ellipse_closest_parameter(
            self.major_radius,
            self.minor_radius,
            rx * nx + ry * ny,
            -rx * ny + ry * nx,
        )
    }
}

/// Which source-ellipse stationarity equation is being isolated.
#[derive(Debug, Clone, Copy)]
pub(crate) enum EllipseStationarity {
    Distance,
    Tangent,
}

/// Every isolated stationarity parameter on one full axis-aligned ellipse.
///
/// The equations reduce under `z = tan((t-center)/2)` to quartics. Each
/// quarter-turn is mapped to a bounded `z` interval, and derivative-recursive
/// polynomial isolation catches simple, repeated, and seam roots without a
/// fixed angle scan. Inputs are normalized before products are formed.
pub(crate) fn ellipse_stationary_parameters(
    a: f64,
    b: f64,
    u: f64,
    v: f64,
    equation: EllipseStationarity,
) -> Vec<f64> {
    if ![a, b, u, v].iter().all(|value| value.is_finite()) || a <= 0.0 || b <= 0.0 {
        return Vec::new();
    }
    let scale = a.max(b).max(u.abs()).max(v.abs());
    if !scale.is_finite() || scale == 0.0 {
        return Vec::new();
    }
    let (a, b, u, v) = (a / scale, b / scale, u / scale, v / scale);
    if a == 0.0 || b == 0.0 {
        return Vec::new();
    }

    // f(t) = k sin(2t) + l sin(t) + m cos(t) + n.
    let (k, l, m, n) = match equation {
        EllipseStationarity::Distance => (0.5 * (b * b - a * a), a * u, -b * v, 0.0),
        EllipseStationarity::Tangent => (0.0, -a * v, -b * u, a * b),
    };
    let mut roots = Vec::new();
    let z_limit = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
    for quarter in 0..4 {
        let low_t = quarter as f64 * std::f64::consts::FRAC_PI_2;
        let high_t = low_t + std::f64::consts::FRAC_PI_2;
        let center = (low_t + high_t) * 0.5;
        let coefficients = trig_quartic(k, l, m, n, center);
        for z in polynomial_roots_in_interval(&coefficients, -z_limit, z_limit) {
            let angle = (center + 2.0 * z.atan()).clamp(low_t, high_t);
            if let Some(refined) = refine_trig_root(angle, low_t, high_t, k, l, m, n) {
                roots.push(refined.rem_euclid(std::f64::consts::TAU));
            }
        }
        // Check exact source quarter-turn boundaries in the original equation.
        // Power-basis conversion can move a seam root by a few parameter ulps,
        // especially when its derivative is small near an evolute cusp.
        if trig_root_residual(k, l, m, n, low_t) {
            roots.push(low_t.rem_euclid(std::f64::consts::TAU));
        }
        if trig_root_residual(k, l, m, n, high_t) {
            roots.push(high_t.rem_euclid(std::f64::consts::TAU));
        }
    }
    roots.retain(|angle| angle.is_finite());
    roots.sort_by(f64::total_cmp);
    roots.dedup_by(|a, b| (*a - *b).abs() <= f64::EPSILON * 128.0);
    roots
}

/// The parameter nearest `(u,v)` on `(x/a)^2 + (y/b)^2 = 1`.
///
/// All roots of the exact distance-stationarity quartic are compared, which
/// matters inside the ellipse evolute where several local minima exist. The
/// axes, query, and distance comparison are scaled together; no drawing-unit
/// cutoff classifies a small but finite ellipse as degenerate.
pub fn ellipse_closest_parameter(a: f64, b: f64, u: f64, v: f64) -> f64 {
    if ![a, b, u, v].iter().all(|value| value.is_finite()) || a <= 0.0 || b <= 0.0 {
        return f64::NAN;
    }
    let scale = a.max(b).max(u.abs()).max(v.abs());
    if !scale.is_finite() || scale == 0.0 {
        return f64::NAN;
    }
    let (an, bn, un, vn) = (a / scale, b / scale, u / scale, v / scale);
    if an == 0.0 || bn == 0.0 {
        return f64::NAN;
    }
    let mut roots = ellipse_stationary_parameters(a, b, u, v, EllipseStationarity::Distance);
    if roots.is_empty() {
        if un == 0.0 && vn == 0.0 {
            // At the centre, the closest points are the minor-axis ends. A
            // circle has infinitely many equal-distance choices; use zero.
            return if an == bn {
                0.0
            } else if an < bn {
                0.0
            } else {
                std::f64::consts::FRAC_PI_2
            };
        }
        return f64::NAN;
    }
    roots.sort_by(f64::total_cmp);
    let mut best = f64::NAN;
    let mut best_distance = f64::INFINITY;
    for angle in roots {
        let dx = an * angle.cos() - un;
        let dy = bn * angle.sin() - vn;
        let distance = dx.hypot(dy);
        if distance < best_distance || (distance == best_distance && angle < best) {
            best = angle;
            best_distance = distance;
        }
    }
    best
}

fn trig_quartic(k: f64, l: f64, m: f64, n: f64, center: f64) -> Vec<f64> {
    let (sin_center, cos_center) = center.sin_cos();
    let (sin_twice, cos_twice) = (2.0 * center).sin_cos();
    let bases = [
        [1.0, 0.0, -6.0, 0.0, 1.0], // cos(2δ) (1+z²)²
        [0.0, 4.0, 0.0, -4.0, 0.0], // sin(2δ) (1+z²)²
        [1.0, 0.0, 0.0, 0.0, -1.0], // cos(δ) (1+z²)²
        [0.0, 2.0, 0.0, 2.0, 0.0],  // sin(δ) (1+z²)²
        [1.0, 0.0, 2.0, 0.0, 1.0],  // (1+z²)²
    ];
    let weights = [
        k * sin_twice,
        k * cos_twice,
        l * sin_center + m * cos_center,
        l * cos_center - m * sin_center,
        n,
    ];
    let mut coefficients = vec![0.0; 5];
    for (weight, basis) in weights.into_iter().zip(bases) {
        for (coefficient, value) in coefficients.iter_mut().zip(basis) {
            *coefficient += weight * value;
        }
    }
    coefficients
}

fn polynomial_roots_in_interval(coefficients: &[f64], low: f64, high: f64) -> Vec<f64> {
    let mut coefficients = coefficients.to_vec();
    while coefficients.len() > 1 && coefficients.last() == Some(&0.0) {
        coefficients.pop();
    }
    if coefficients.iter().any(|value| !value.is_finite()) || coefficients.len() <= 1 {
        return Vec::new();
    }
    let scale = coefficients.iter().map(|value| value.abs()).fold(0.0, f64::max);
    if scale == 0.0 {
        return Vec::new();
    }
    for value in &mut coefficients {
        *value /= scale;
    }
    if coefficients.len() == 2 {
        let root = -coefficients[0] / coefficients[1];
        return (root.is_finite() && root >= low && root <= high)
            .then_some(root)
            .into_iter()
            .collect();
    }

    let derivative: Vec<f64> = coefficients
        .iter()
        .enumerate()
        .skip(1)
        .map(|(power, coefficient)| *coefficient * power as f64)
        .collect();
    let mut critical = polynomial_roots_in_interval(&derivative, low, high);
    critical.retain(|root| *root > low && *root < high);
    critical.sort_by(f64::total_cmp);
    critical.dedup_by(|a, b| (*a - *b).abs() <= f64::EPSILON * 128.0);
    let mut points = Vec::with_capacity(critical.len() + 2);
    points.push(low);
    points.extend(critical.iter().copied());
    points.push(high);

    let mut roots = Vec::new();
    for point in critical {
        if evaluate_polynomial(&coefficients, point) == 0.0 {
            roots.push(point);
        }
    }
    for pair in points.windows(2) {
        let (mut a, mut b) = (pair[0], pair[1]);
        let (mut fa, fb) = (evaluate_polynomial(&coefficients, a), evaluate_polynomial(&coefficients, b));
        if evaluate_polynomial(&coefficients, a) == 0.0 {
            roots.push(a);
        }
        if evaluate_polynomial(&coefficients, b) == 0.0 {
            roots.push(b);
        }
        if !fa.is_finite() || !fb.is_finite() || fa == 0.0 || fb == 0.0 || (fa < 0.0) == (fb < 0.0) {
            continue;
        }
        for _ in 0..100 {
            let middle = a + (b - a) * 0.5;
            if middle == a || middle == b {
                break;
            }
            let fm = evaluate_polynomial(&coefficients, middle);
            if fm == 0.0 {
                a = middle;
                b = middle;
                break;
            }
            if (fa < 0.0) == (fm < 0.0) {
                a = middle;
                fa = fm;
            } else {
                b = middle;
            }
        }
        roots.push(a + (b - a) * 0.5);
    }
    roots.sort_by(f64::total_cmp);
    roots.dedup_by(|a, b| (*a - *b).abs() <= f64::EPSILON * 128.0);
    roots
}

fn evaluate_polynomial(coefficients: &[f64], x: f64) -> f64 {
    coefficients
        .iter()
        .rev()
        .fold(0.0, |value, coefficient| value * x + coefficient)
}

fn trig_equation(k: f64, l: f64, m: f64, n: f64, angle: f64) -> (f64, f64) {
    let (sin, cos) = angle.sin_cos();
    let (sin_twice, cos_twice) = (2.0 * angle).sin_cos();
    let value = k * sin_twice + l * sin + m * cos + n;
    let derivative = 2.0 * k * cos_twice + l * cos - m * sin;
    (value, derivative)
}

fn trig_root_residual(k: f64, l: f64, m: f64, n: f64, angle: f64) -> bool {
    let (value, _) = trig_equation(k, l, m, n, angle);
    let scale = k.abs() + l.abs() + m.abs() + n.abs();
    scale == 0.0 || value.abs() <= scale * f64::EPSILON * 16.0
}

/// Newton-refines a quartic candidate against the original trigonometric
/// equation. Each step is backtracked and kept inside its quarter-turn branch,
/// which removes the ill-conditioned seam displacement without jumping over
/// a nearby second root.
fn refine_trig_root(
    mut angle: f64,
    low: f64,
    high: f64,
    k: f64,
    l: f64,
    m: f64,
    n: f64,
) -> Option<f64> {
    if ![angle, low, high, k, l, m, n]
        .iter()
        .all(|value| value.is_finite())
    {
        return None;
    }
    angle = angle.clamp(low, high);
    for _ in 0..24 {
        let (value, derivative) = trig_equation(k, l, m, n, angle);
        if value == 0.0 {
            return Some(angle);
        }
        if !value.is_finite() || !derivative.is_finite() || derivative == 0.0 {
            break;
        }
        let mut step = value / derivative;
        if !step.is_finite() {
            break;
        }
        let mut accepted = None;
        for _ in 0..48 {
            let candidate = angle - step;
            if candidate < low || candidate > high || candidate == angle {
                step *= 0.5;
                continue;
            }
            let (next_value, _) = trig_equation(k, l, m, n, candidate);
            if next_value.is_finite() && next_value.abs() < value.abs() {
                accepted = Some(candidate);
                break;
            }
            step *= 0.5;
        }
        let Some(next) = accepted else {
            break;
        };
        if next == angle {
            break;
        }
        angle = next;
    }
    trig_root_residual(k, l, m, n, angle).then_some(angle)
}

#[cfg(test)]
mod ellipse_projection_tests {
    use super::*;

    #[test]
    fn closest_parameter_scales_down_to_tiny_finite_ellipses() {
        let parameter = ellipse_closest_parameter(2e-13, 1e-13, 0.0, 2e-13);
        assert!(parameter.is_finite());
        assert!((parameter - std::f64::consts::FRAC_PI_2).abs() < 1e-10, "t={parameter}");
    }

    #[test]
    fn projection_compares_all_stationary_points_inside_the_evolute() {
        let ellipse = Ellipse {
            centre: [1_000_000_000.0, -2_000_000_000.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [0.6, 0.8],
        };
        let minor = ellipse.minor_axis();
        let query = [
            ellipse.centre[0] + 4.19999 * ellipse.major_axis[0],
            ellipse.centre[1] + 4.19999 * ellipse.major_axis[1],
        ];
        let parameter = ellipse.closest_parameter(query);
        let expected = (5.0 * 4.19999_f64 / (25.0 - 4.0)).acos();
        assert!((parameter - expected).abs() < 1e-5, "t={parameter}, expected={expected}");

        let projected = ellipse.point_at(parameter);
        let local_minor = (projected[0] - ellipse.centre[0]) * minor[0]
            + (projected[1] - ellipse.centre[1]) * minor[1];
        assert!(local_minor.abs() < 0.01, "projection drifted off the major-axis neighborhood: {local_minor}");
    }

    #[test]
    fn ellipse_stationarity_reports_close_roots_and_tangent_contacts() {
        let near_cusp = ellipse_stationary_parameters(
            5.0,
            2.0,
            4.19999,
            0.0,
            EllipseStationarity::Distance,
        );
        assert_eq!(near_cusp.len(), 4, "roots={near_cusp:?}");
        assert!(near_cusp.windows(2).any(|pair| pair[1] - pair[0] < 0.01));
        for angle in &near_cusp {
            let point = [5.0 * angle.cos(), 2.0 * angle.sin()];
            let tangent = [-5.0 * angle.sin(), 2.0 * angle.cos()];
            let offset = [point[0] - 4.19999, point[1]];
            let normalized = (offset[0] * tangent[0] + offset[1] * tangent[1]).abs()
                / offset[0].hypot(offset[1]).max(f64::MIN_POSITIVE)
                / tangent[0].hypot(tangent[1]).max(f64::MIN_POSITIVE);
            assert!(normalized < 1e-10, "residual={normalized}, angle={angle}");
        }

        let tangent = ellipse_stationary_parameters(
            5.0,
            2.0,
            8.0,
            0.0,
            EllipseStationarity::Tangent,
        );
        let expected = [
            [25.0 / 8.0, (39.0_f64.sqrt()) / 4.0],
            [25.0 / 8.0, -(39.0_f64.sqrt()) / 4.0],
        ];
        for wanted in expected {
            assert!(
                tangent.iter().any(|candidate| {
                    let point = [5.0 * candidate.cos(), 2.0 * candidate.sin()];
                    (point[0] - wanted[0]).abs() < 1e-9
                        && (point[1] - wanted[1]).abs() < 1e-9
                }),
                "missing tangent contact {wanted:?}; roots={tangent:?}"
            );
        }

        let offset_tangents = ellipse_stationary_parameters(
            5.0,
            2.0,
            8.0,
            3.0,
            EllipseStationarity::Tangent,
        );
        assert_eq!(offset_tangents.len(), 2, "roots={offset_tangents:?}");
        for angle in offset_tangents {
            let point = [5.0 * angle.cos(), 2.0 * angle.sin()];
            let tangent = [-5.0 * angle.sin(), 2.0 * angle.cos()];
            let toward = [point[0] - 8.0, point[1] - 3.0];
            let residual = toward[0] * tangent[1] - toward[1] * tangent[0];
            assert!(residual.abs() < 1e-9, "residual={residual}, angle={angle}");
        }
    }
}

/// Distance below which two positions are treated as one.
///
/// Carried explicitly rather than read from a global, because a drawing in
/// millimetres and a drawing in survey feet do not want the same value, and
/// because a boolean needs to widen it locally without disturbing anything
/// else.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    linear: f64,
}

impl Tolerance {
    /// A tolerance of `linear` world units.
    ///
    /// # Panics
    ///
    /// If `linear` is not finite and positive. A non-positive tolerance makes
    /// every comparison in the kernel meaningless, so it is worth refusing at
    /// the boundary rather than producing degenerate topology later.
    pub fn new(linear: f64) -> Self {
        Self::try_new(linear)
            .unwrap_or_else(|| panic!("tolerance must be finite and positive, got {linear}"))
    }

    /// A tolerance of `linear` world units, or `None` when `linear` is not
    /// finite and positive.
    ///
    /// For a tolerance derived from input, which a caller should refuse with a
    /// message rather than assert on.
    pub fn try_new(linear: f64) -> Option<Self> {
        (linear.is_finite() && linear > 0.0).then_some(Self { linear })
    }

    /// The linear tolerance in world units.
    pub const fn linear(&self) -> f64 {
        self.linear
    }

    /// Whether `a` and `b` are within tolerance of each other.
    pub fn are_equal(&self, a: f64, b: f64) -> bool {
        (a - b).abs() <= self.linear
    }
}

impl Default for Tolerance {
    /// [`LENGTH_FLOOR`], 1e-7, matching the point-equality tolerance ACIS
    /// records in its header, so geometry surviving a round trip is judged by
    /// the same yardstick at both ends.
    fn default() -> Self {
        Self::new(LENGTH_FLOOR)
    }
}

/// The kernel's one length policy (K3-014).
///
/// A length tolerance is a fraction of the size of the geometry it is judged
/// against, so the same shape gives the same answer at any drawing scale. The
/// fraction is [`RELATIVE_LENGTH`], and [`length_tolerance`] applies it. A
/// geometry with no size of its own (a zero-extent point set) gets
/// [`LENGTH_FLOOR`], the one absolute length the kernel keeps: the document's
/// default linear tolerance, the only scale such a set carries. An angle is
/// unit-free, so an angle tolerance stays an absolute number of radians.
pub const RELATIVE_LENGTH: f64 = 1e-9;

/// The length tolerance of geometry with no size: [`Tolerance::default`]'s
/// 1e-7 world units.
pub const LENGTH_FLOOR: f64 = 1e-7;

/// The length tolerance for geometry of `size` world units, such as its extent
/// or a radius. A size that is zero, negative or not finite gets
/// [`LENGTH_FLOOR`].
pub fn length_tolerance(size: f64) -> f64 {
    if size.is_finite() && size > 0.0 {
        RELATIVE_LENGTH * size
    } else {
        LENGTH_FLOOR
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equality_respects_the_configured_tolerance() {
        let tol = Tolerance::new(1e-3);
        assert!(tol.are_equal(1.0, 1.0005));
        assert!(!tol.are_equal(1.0, 1.002));
    }

    #[test]
    #[should_panic(expected = "finite and positive")]
    fn zero_tolerance_is_refused() {
        Tolerance::new(0.0);
    }

    #[test]
    fn a_tolerance_from_input_is_refused_without_a_panic() {
        assert!(Tolerance::try_new(f64::INFINITY).is_none());
        assert!(Tolerance::try_new(f64::NAN).is_none());
        assert!(Tolerance::try_new(0.0).is_none());
        assert_eq!(Tolerance::try_new(1e-3).map(|t| t.linear()), Some(1e-3));
    }
}

mod bounds;
pub use bounds::analytic_curve_bounds;
