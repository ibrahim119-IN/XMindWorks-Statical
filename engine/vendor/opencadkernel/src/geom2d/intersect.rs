//! Curve–curve intersection in the plane.
//!
//! This is the workhorse the editing commands sit on: trimming, extending,
//! breaking, filleting, snapping to an intersection and resolving a hatch
//! boundary all reduce to asking where two curves meet.
//!
//! Every function returns *parameters*, not points. A trim needs to know
//! where along the curve the hit landed so it can cut there, and recovering a
//! parameter from a returned point means solving the same problem twice.
//! Callers that want coordinates evaluate the curve at the parameter.
//!
//! # On the epsilons here
//!
//! Direction parallelism is decided against determinant arithmetic error.
//! Near-tangency windows are linear and scale with the geometry plus the
//! representable resolution of its world coordinates.

use std::f64::consts::TAU;

use super::Ellipse;

/// Relative linear allowance for classifying a computed near-tangency.
const PROXIMITY_RELATIVE_EPSILON: f64 = 1e-7;

/// A few representable steps at the coordinates' magnitude cover subtraction
/// and projection roundoff without imposing a drawing-unit-sized floor.
const REPRESENTABLE_ULPS: f64 = 8.0;
const ANGLE_ROOT_DEDUP_ULPS: f64 = 64.0;

/// The rounding a quantity of magnitude `magnitude_sq` (a squared length, or a
/// squared term it is differenced from) carries from the arithmetic that formed it.
///
/// Two roots whose separation is below what rounding can resolve are one
/// tangent point. Rounding is a fixed multiple of epsilon, so a tangency
/// computed from exact drawing geometry is not split into two roots a rounding
/// root apart, while a real chord, however shallow, keeps its two roots.
fn rounding_floor(magnitude_sq: f64) -> f64 {
    16.0 * f64::EPSILON * magnitude_sq
}

fn finite_point(point: [f64; 2]) -> bool {
    point.into_iter().all(f64::is_finite)
}

fn coordinate_scale(points: &[[f64; 2]]) -> f64 {
    points
        .iter()
        .flatten()
        .map(|value| value.abs())
        .fold(0.0, f64::max)
}

fn representable_tolerance(coordinates: &[[f64; 2]]) -> f64 {
    REPRESENTABLE_ULPS * f64::EPSILON * coordinate_scale(coordinates)
}

fn legacy_proximity_tolerance(geometry_scale: f64, coordinates: &[[f64; 2]]) -> f64 {
    (PROXIMITY_RELATIVE_EPSILON * geometry_scale)
        .max(representable_tolerance(coordinates))
}

fn explicit_proximity_tolerance(linear_tolerance: f64, coordinates: &[[f64; 2]]) -> f64 {
    linear_tolerance.max(representable_tolerance(coordinates))
}

/// Where two infinite lines cross, as `(t, u)`.
///
/// The lines are `p + t·d` and `q + t·e`. Returns `None` when they are
/// parallel, including when they are the same line — a coincident pair has no
/// single crossing, and callers that care about overlap need to test for it
/// separately rather than read it out of an intersection result.
///
/// The parameters are unbounded, so a caller working with segments or arcs
/// has to range-check them itself. That is the point: extending a line to
/// meet another one needs the intersection that lies *past* the end.
pub fn line_line(p: [f64; 2], d: [f64; 2], q: [f64; 2], e: [f64; 2]) -> Option<(f64, f64)> {
    if !finite_point(p) || !finite_point(d) || !finite_point(q) || !finite_point(e) {
        return None;
    }
    let d_scale = d[0].abs().max(d[1].abs());
    let e_scale = e[0].abs().max(e[1].abs());
    if d_scale == 0.0 || e_scale == 0.0 {
        return None;
    }
    let d_unit = [d[0] / d_scale, d[1] / d_scale];
    let e_unit = [e[0] / e_scale, e[1] / e_scale];
    let left_product = d_unit[0] * e_unit[1];
    let right_product = d_unit[1] * e_unit[0];
    let determinant = left_product - right_product;
    let determinant_roundoff = 4.0 * f64::EPSILON * (left_product.abs() + right_product.abs());
    if !determinant.is_finite() || determinant.abs() <= determinant_roundoff {
        return None;
    }
    let dx = q[0] - p[0];
    let dy = q[1] - p[1];
    if !dx.is_finite() || !dy.is_finite() {
        return None;
    }
    let delta_on_d_scale = [dx / d_scale, dy / d_scale];
    let delta_on_e_scale = [dx / e_scale, dy / e_scale];
    if !finite_point(delta_on_d_scale) || !finite_point(delta_on_e_scale) {
        return None;
    }
    let t = (delta_on_d_scale[0] * e_unit[1] - delta_on_d_scale[1] * e_unit[0])
        / determinant;
    let u = (delta_on_e_scale[0] * d_unit[1] - delta_on_e_scale[1] * d_unit[0])
        / determinant;
    (t.is_finite() && u.is_finite()).then_some((t, u))
}

/// Where the line `p + t·d` meets the circle at `centre` with `radius`.
///
/// Returns the line parameters: empty when they miss, one value where the
/// line is tangent, two otherwise, ordered by increasing `t`.
pub fn line_circle(p: [f64; 2], d: [f64; 2], centre: [f64; 2], radius: f64) -> Vec<f64> {
    line_circle_with_tolerance(
        p,
        d,
        centre,
        radius,
        legacy_proximity_tolerance(radius, &[p, centre]),
    )
}

/// The scale-aware line/circle solver used by the shared curve dispatcher.
/// The supplied world-space tolerance controls when two near-tangent roots
/// merge; only coordinate representability may widen it.
pub(crate) fn line_circle_with_tolerance(
    p: [f64; 2],
    d: [f64; 2],
    centre: [f64; 2],
    radius: f64,
    linear_tolerance: f64,
) -> Vec<f64> {
    if !finite_point(p) || !finite_point(d) || !finite_point(centre) || !radius.is_finite() || radius <= 0.0 {
        return Vec::new();
    }
    if !linear_tolerance.is_finite() || linear_tolerance <= 0.0 {
        return Vec::new();
    }
    let fx = p[0] - centre[0];
    let fy = p[1] - centre[1];
    if !fx.is_finite() || !fy.is_finite() {
        return Vec::new();
    }
    let direction_scale = d[0].abs().max(d[1].abs());
    if direction_scale == 0.0 {
        return Vec::new();
    }
    let scaled_direction = [d[0] / direction_scale, d[1] / direction_scale];
    let scaled_length = scaled_direction[0].hypot(scaled_direction[1]);
    let direction = [
        scaled_direction[0] / scaled_length,
        scaled_direction[1] / scaled_length,
    ];
    let along = -(fx * direction[0] + fy * direction[1]);
    let h = (fx * direction[1] - fy * direction[0]).abs();
    if !along.is_finite() || !h.is_finite() {
        return Vec::new();
    }
    let tol = explicit_proximity_tolerance(linear_tolerance, &[p, centre]);
    let radial_difference = h - radius;
    if radial_difference > tol {
        return Vec::new();
    }
    let t_perp = (along / direction_scale) / scaled_length;
    if !t_perp.is_finite() {
        return Vec::new();
    }
    let chord_factor = (((radius - h) / radius) * (1.0 + h / radius))
        .max(0.0)
        .sqrt();
    let half_chord = radius * chord_factor;
    // The two roots are one tangent point only when they lie within the
    // tolerance of each other, or within the rounding of the computation: a
    // line that is tangent in the drawing comes out of rounding a hair inside,
    // and its two roots then sit a rounding-root apart. A line well inside the
    // circle has two roots however shallow its depth, and merging them would
    // drop a crossing.
    if half_chord < tol || (radius - h) * (radius + h) <= rounding_floor(radius * radius) {
        return vec![t_perp];
    }
    let delta_t = (half_chord / direction_scale) / scaled_length;
    let roots = [t_perp - delta_t, t_perp + delta_t];
    if roots.into_iter().all(f64::is_finite) {
        roots.into_iter().collect()
    } else {
        Vec::new()
    }
}

/// Where two circles meet, as angles measured on the **first** circle.
///
/// Returns angles rather than points because the caller is almost always
/// trimming or splitting the first circle, and an angle is what an arc is cut
/// at. Empty when the circles miss, are nested, or are concentric; one angle
/// when they touch.
pub fn circle_circle_angles(
    centre1: [f64; 2],
    radius1: f64,
    centre2: [f64; 2],
    radius2: f64,
) -> Vec<f64> {
    circle_circle_angles_with_tolerance(
        centre1,
        radius1,
        centre2,
        radius2,
        legacy_proximity_tolerance(radius1.max(radius2), &[centre1, centre2]),
    )
}

/// Circle/circle solver for callers that own an explicit linear tolerance.
pub(crate) fn circle_circle_angles_with_tolerance(
    centre1: [f64; 2],
    radius1: f64,
    centre2: [f64; 2],
    radius2: f64,
    linear_tolerance: f64,
) -> Vec<f64> {
    if !finite_point(centre1)
        || !finite_point(centre2)
        || !radius1.is_finite()
        || !radius2.is_finite()
        || !linear_tolerance.is_finite()
        || radius1 <= 0.0
        || radius2 <= 0.0
        || linear_tolerance <= 0.0
    {
        return Vec::new();
    }
    let span_x = centre2[0] - centre1[0];
    let span_y = centre2[1] - centre1[1];
    let distance = span_x.hypot(span_y);
    if !distance.is_finite() {
        return Vec::new();
    }

    let tol = explicit_proximity_tolerance(linear_tolerance, &[centre1, centre2]);

    // Concentric (no discrete solutions, even when the radii match and the
    // circles coincide), too far apart, or one swallowed by the other.
    if distance < tol
        || distance > radius1 + radius2 + tol
        || distance < (radius1 - radius2).abs() - tol
    {
        return Vec::new();
    }

    // Tangency is decided below by the half-chord, as for every other pair:
    // circles that overlap by less than the tolerance still cross twice when
    // their half-chord is real and longer than the tolerance.

    // Normalise before squaring so large circles do not overflow and small
    // circles do not lose the radical-line construction to underflow.
    let scale = radius1.max(radius2).max(distance);
    let (r1, r2, d) = (radius1 / scale, radius2 / scale, distance / scale);
    let along = (r1 * r1 - r2 * r2 + d * d) / (2.0 * d);
    let half_chord_squared = r1 * r1 - along * along;
    // Normalised, so every term is at most one and rounding is a fixed
    // multiple of epsilon. Below that the crossings are one tangent point.
    if half_chord_squared <= rounding_floor(1.0) {
        let angle = if radius1 >= radius2 {
            span_y.atan2(span_x)
        } else {
            (-span_y).atan2(-span_x)
        };
        return vec![angle];
    }
    let half_chord = half_chord_squared.sqrt();

    let mid_x = centre1[0] + (along / d) * span_x;
    let mid_y = centre1[1] + (along / d) * span_y;
    let offset_x = (half_chord / d) * span_y;
    let offset_y = -(half_chord / d) * span_x;
    if !mid_x.is_finite() || !mid_y.is_finite() || !offset_x.is_finite() || !offset_y.is_finite() {
        return Vec::new();
    }

    let first = ((mid_y + offset_y) - centre1[1]).atan2((mid_x + offset_x) - centre1[0]);
    if half_chord * scale < tol {
        return vec![first];
    }
    let second = ((mid_y - offset_y) - centre1[1]).atan2((mid_x - offset_x) - centre1[0]);
    vec![first, second]
}

/// Where the line `p + s·d` meets an ellipse, as `(s, t)` pairs.
///
/// `t` is the ellipse's own parameter, so the point is
/// [`Ellipse::point_at(t)`](Ellipse::point_at).
///
/// Works by squashing the ellipse into a unit circle, solving there, and
/// reading the parameter off the squashed coordinates — on the unit circle
/// they *are* `(cos t, sin t)`.
///
/// The parameter has to come from the squashed pair, not the unscaled local
/// one. `atan2(y, x)` on unscaled coordinates is the geometric angle at the
/// centre, which only equals the parameter on a circle: for a 5:2 ellipse the
/// two differ by more than twenty degrees near the diagonals.
pub fn line_ellipse(p: [f64; 2], d: [f64; 2], ellipse: &Ellipse) -> Vec<(f64, f64)> {
    // The unit-circle tolerance of the original API, expressed in world units.
    line_ellipse_impl(p, d, ellipse, 1e-7 * ellipse.major_radius.max(ellipse.minor_radius))
}

/// Line/ellipse solver using the caller's linear tolerance in world units.
pub(crate) fn line_ellipse_with_tolerance(
    p: [f64; 2],
    d: [f64; 2],
    ellipse: &Ellipse,
    linear_tolerance: f64,
) -> Vec<(f64, f64)> {
    if !linear_tolerance.is_finite()
        || linear_tolerance <= 0.0
        || !finite_point(p)
        || !finite_point(ellipse.centre)
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
    {
        return Vec::new();
    }
    let world_tolerance = explicit_proximity_tolerance(linear_tolerance, &[p, ellipse.centre]);
    line_ellipse_impl(p, d, ellipse, world_tolerance)
}

/// The line/ellipse roots, with the tolerance in world units. The tolerance is
/// applied in world space so one rule holds for every aspect ratio: a line
/// outside the ellipse is a contact when the ellipse point nearest it is
/// within the tolerance of it, and two roots merge when they are within the
/// tolerance of each other along the line.
fn line_ellipse_impl(
    p: [f64; 2],
    d: [f64; 2],
    ellipse: &Ellipse,
    world_tolerance: f64,
) -> Vec<(f64, f64)> {
    if !world_tolerance.is_finite()
        || world_tolerance < 0.0
        || !finite_point(p)
        || !finite_point(d)
        || !finite_point(ellipse.centre)
        || !finite_point(ellipse.major_axis)
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
    {
        return Vec::new();
    }
    let Ellipse {
        centre,
        major_radius,
        minor_radius,
        major_axis,
    } = *ellipse;
    let (nx, ny) = (major_axis[0], major_axis[1]);

    // Into the ellipse's own frame.
    let rx = p[0] - centre[0];
    let ry = p[1] - centre[1];
    let local_x = rx * nx + ry * ny;
    let local_y = -rx * ny + ry * nx;
    let dir_x = d[0] * nx + d[1] * ny;
    let dir_y = -d[0] * ny + d[1] * nx;

    // Then scaled so the ellipse becomes the unit circle.
    let unit_x = local_x / major_radius;
    let unit_y = local_y / minor_radius;
    let raw_unit_dx = dir_x / major_radius;
    let raw_unit_dy = dir_y / minor_radius;
    let direction_scale = raw_unit_dx.abs().max(raw_unit_dy.abs());
    if !unit_x.is_finite()
        || !unit_y.is_finite()
        || !direction_scale.is_finite()
        || direction_scale == 0.0
    {
        return Vec::new();
    }
    let unit_dx = raw_unit_dx / direction_scale;
    let unit_dy = raw_unit_dy / direction_scale;
    let a = unit_dx * unit_dx + unit_dy * unit_dy;
    let b = 2.0 * (unit_x * unit_dx + unit_y * unit_dy);

    let scaled_t_perp = -b / (2.0 * a);
    let px = unit_x + scaled_t_perp * unit_dx;
    let py = unit_y + scaled_t_perp * unit_dy;
    let h = px.hypot(py);
    if !h.is_finite() {
        return Vec::new();
    }

    let tol = world_tolerance;
    let direction_length = d[0].hypot(d[1]);

    // A line outside the ellipse is still a contact when the ellipse point
    // nearest it lies within the tolerance. That point is on the normal from
    // the centre through the line's foot, at the foot's angle on the unit
    // circle, which is the ellipse parameter there.
    if h > 1.0 {
        let (sin, cos) = py.atan2(px).sin_cos();
        let foot = [
            centre[0] + major_radius * cos * nx - minor_radius * sin * ny,
            centre[1] + major_radius * cos * ny + minor_radius * sin * nx,
        ];
        let gap = ((foot[0] - p[0]) * d[1] - (foot[1] - p[1]) * d[0]).abs() / direction_length;
        if !(gap <= tol) {
            return Vec::new();
        }
    }

    // The two roots are one tangent point only when they lie within the
    // tolerance of each other along the line, measured in world units. The
    // same rule holds for every aspect ratio, and matches the circle.
    let half_chord_squared = ((1.0 - h) * (1.0 + h)).max(0.0);
    let delta_lambda = half_chord_squared.sqrt() / a.sqrt();
    let half_separation = delta_lambda * direction_length / direction_scale;
    let line_params: Vec<(f64, f64)> =
        if half_separation < tol || half_chord_squared <= rounding_floor(1.0) {
            vec![(scaled_t_perp / direction_scale, scaled_t_perp)]
        } else {
            let lambdas = [scaled_t_perp - delta_lambda, scaled_t_perp + delta_lambda];
            lambdas
                .into_iter()
                .map(|lambda| (lambda / direction_scale, lambda))
                .collect()
        };

    line_params
        .into_iter()
        .filter(|(s, lambda)| s.is_finite() && lambda.is_finite())
        .filter_map(|(s, lambda)| {
            let cos_t = unit_x + lambda * unit_dx;
            let sin_t = unit_y + lambda * unit_dy;
            let parameter = sin_t.atan2(cos_t);
            (cos_t.is_finite() && sin_t.is_finite() && parameter.is_finite())
                .then_some((s, parameter))
        })
        .collect()
}

/// Where two circles meet, as points.
///
/// The same solutions [`circle_circle_angles`] reports, evaluated on the first
/// circle — for callers placing geometry rather than cutting the circle.
pub fn circle_circle_points(
    centre1: [f64; 2],
    radius1: f64,
    centre2: [f64; 2],
    radius2: f64,
) -> Vec<[f64; 2]> {
    circle_circle_angles(centre1, radius1, centre2, radius2)
        .into_iter()
        .map(|angle| {
            [
                centre1[0] + radius1 * angle.cos(),
                centre1[1] + radius1 * angle.sin(),
            ]
        })
        .filter(|point| finite_point(*point))
        .collect()
}

/// Circle/circle point solver for callers that own an explicit tolerance.
pub(crate) fn circle_circle_points_with_tolerance(
    centre1: [f64; 2],
    radius1: f64,
    centre2: [f64; 2],
    radius2: f64,
    linear_tolerance: f64,
) -> Vec<[f64; 2]> {
    circle_circle_angles_with_tolerance(centre1, radius1, centre2, radius2, linear_tolerance)
        .into_iter()
        .map(|angle| [centre1[0] + radius1 * angle.cos(), centre1[1] + radius1 * angle.sin()])
        .filter(|point| finite_point(*point))
        .collect()
}

/// Where the circle at `centre` with `radius` meets an ellipse, as `(circle_angle, ellipse_parameter)` pairs.
///
/// `circle_angle` is the angle on the circle measured from its centre.
/// `ellipse_parameter` is the ellipse's own parameter `t`, so the point on the
/// ellipse is [`Ellipse::point_at(t)`](Ellipse::point_at).
pub fn ellipse_circle(
    ellipse: &Ellipse,
    centre: [f64; 2],
    radius: f64,
) -> Vec<(f64, f64)> {
    ellipse_circle_with_tolerance(
        ellipse,
        centre,
        radius,
        legacy_proximity_tolerance(
            ellipse.major_radius.abs().max(ellipse.minor_radius.abs()).max(radius),
            &[ellipse.centre, centre],
        ),
    )
}

/// Ellipse/circle solver using the caller's linear tolerance in world units.
pub(crate) fn ellipse_circle_with_tolerance(
    ellipse: &Ellipse,
    centre: [f64; 2],
    radius: f64,
    linear_tolerance: f64,
) -> Vec<(f64, f64)> {
    if !finite_point(ellipse.centre)
        || !finite_point(ellipse.major_axis)
        || !finite_point(centre)
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
        || !radius.is_finite()
        || !linear_tolerance.is_finite()
        || ellipse.major_axis[0].hypot(ellipse.major_axis[1]) == 0.0
        || ellipse.major_radius <= 0.0
        || ellipse.minor_radius <= 0.0
        || radius <= 0.0
        || linear_tolerance <= 0.0
    {
        return Vec::new();
    }
    let Ellipse {
        centre: c_e,
        major_radius: a,
        minor_radius: b,
        major_axis,
    } = *ellipse;
    let (nx, ny) = (major_axis[0], major_axis[1]);

    // Express circle centre in the ellipse's unscaled local coordinate frame.
    let rx = centre[0] - c_e[0];
    let ry = centre[1] - c_e[1];
    let u = rx * nx + ry * ny;
    let v = -rx * ny + ry * nx;
    if !rx.is_finite() || !ry.is_finite() || !u.is_finite() || !v.is_finite() {
        return Vec::new();
    }
    let geometry_scale = a.max(b).max(radius).max(u.abs()).max(v.abs());
    if !geometry_scale.is_finite() || geometry_scale == 0.0 {
        return Vec::new();
    }
    let (a, b, u, v, radius) = (
        a / geometry_scale,
        b / geometry_scale,
        u / geometry_scale,
        v / geometry_scale,
        radius / geometry_scale,
    );
    let r2 = radius * radius;

    if a == b && u == 0.0 && v == 0.0 && radius == a {
        // The ellipse and circle have the same circular support. There is
        // no isolated root to return from the identically zero equation.
        return Vec::new();
    }

    // F(t) = distance_squared(ellipse(t), circle_centre) - radius^2
    let f = |t: f64| (a * t.cos() - u).powi(2) + (b * t.sin() - v).powi(2) - r2;

    // F is measured in length², so its tangency window is the distance
    // tolerance of `line_circle` carried through d(r²) = 2r·dr.
    let tol = explicit_proximity_tolerance(linear_tolerance, &[c_e, centre]) / geometry_scale;
    let tangency = 2.0 * radius * tol + tol * tol;

    // F is monotone between its exact source-stationarity roots. Isolating
    // those roots as quartics avoids a fixed angular grid missing a close pair
    // of crossings or a tangency.
    let mut roots: Vec<f64> = Vec::new();
    let mut push = |t: f64| {
        let t = t.rem_euclid(TAU);
        let parameter_resolution = ANGLE_ROOT_DEDUP_ULPS * f64::EPSILON;
        if !roots.iter().any(|&r| {
            let difference = (r - t).abs();
            difference.min(TAU - difference) <= parameter_resolution
        }) {
            roots.push(t);
        }
    };
    let mut cuts = vec![0.0, TAU];
    cuts.extend(super::ellipse_stationary_parameters(
        a,
        b,
        u,
        v,
        super::EllipseStationarity::Distance,
    ));
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|left, right| {
        (*left - *right).abs() <= 128.0 * f64::EPSILON * left.abs().max(right.abs()).max(1.0)
    });
    let values: Vec<f64> = cuts.iter().map(|parameter| f(*parameter)).collect();
    let mut merged_tangent_intervals = vec![false; cuts.len().saturating_sub(1)];
    for index in 1..cuts.len().saturating_sub(1) {
        let value = values[index];
        if value.abs() > tangency {
            continue;
        }
        let left_crosses = value != 0.0
            && values[index - 1] != 0.0
            && value.is_sign_negative() != values[index - 1].is_sign_negative();
        let right_crosses = value != 0.0
            && values[index + 1] != 0.0
            && value.is_sign_negative() != values[index + 1].is_sign_negative();
        if !(left_crosses && right_crosses) {
            push(cuts[index]);
            continue;
        }
        // Two roots lie either side of this extremum. They are one tangent
        // point only when they are within the contact tolerance of each other;
        // how deep the extremum dips says nothing about their separation.
        let left_root = bisect(&f, cuts[index - 1], cuts[index]);
        let right_root = bisect(&f, cuts[index], cuts[index + 1]);
        let separation = (a * left_root.cos() - a * right_root.cos())
            .hypot(b * left_root.sin() - b * right_root.sin());
        // The extremum itself at rounding level is the same tangency.
        if separation < 2.0 * tol || value.abs() <= rounding_floor(a * a + b * b + radius * radius) {
            push(cuts[index]);
            merged_tangent_intervals[index - 1] = true;
            merged_tangent_intervals[index] = true;
        }
    }
    for index in 0..cuts.len().saturating_sub(1) {
        if merged_tangent_intervals[index] {
            continue;
        }
        let (lo, hi) = (values[index], values[index + 1]);
        if lo == 0.0 {
            push(cuts[index]);
        } else if hi == 0.0 {
            push(cuts[index + 1]);
        } else if lo.is_sign_negative() != hi.is_sign_negative() {
            push(bisect(&f, cuts[index], cuts[index + 1]));
        }
    }

    roots
        .into_iter()
        .filter_map(|t| {
            let pt = ellipse.point_at(t);
            if !finite_point(pt) {
                return None;
            }
            let angle = (pt[1] - centre[1]).atan2(pt[0] - centre[0]);
            angle.is_finite().then_some((angle, t))
        })
        .collect()
}

/// A bracketed root of `g`, stopped at adjacent/near-adjacent representable
/// parameters rather than a fixed number of iterations with no error meaning.
fn bisect(g: &impl Fn(f64) -> f64, mut lo: f64, mut hi: f64) -> f64 {
    let mut lo_value = g(lo);
    for _ in 0..80 {
        let mid = lo + (hi - lo) * 0.5;
        if mid == lo || mid == hi {
            return mid;
        }
        let mid_value = g(mid);
        if mid_value == 0.0 {
            return mid;
        }
        if mid_value.is_sign_negative() == lo_value.is_sign_negative() {
            lo = mid;
            lo_value = mid_value;
        } else {
            hi = mid;
        }
        if hi - lo <= 4.0 * f64::EPSILON * mid.abs().max(1.0) {
            break;
        }
    }
    lo + (hi - lo) * 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn crossing_lines_report_both_parameters() {
        let hit = line_line([0.0, 0.0], [1.0, 0.0], [5.0, -5.0], [0.0, 1.0]).unwrap();
        assert!((hit.0 - 5.0).abs() < 1e-12);
        assert!((hit.1 - 5.0).abs() < 1e-12);
    }

    #[test]
    fn parallel_lines_have_no_crossing() {
        assert!(line_line([0.0, 0.0], [1.0, 0.0], [0.0, 3.0], [1.0, 0.0]).is_none());
    }

    #[test]
    fn coincident_lines_report_no_crossing_rather_than_one() {
        assert!(line_line([0.0, 0.0], [1.0, 0.0], [2.0, 0.0], [1.0, 0.0]).is_none());
    }

    #[test]
    fn parameters_run_past_the_ends_so_extend_can_use_them() {
        // The crossing sits well beyond p + d, which is what EXTEND needs.
        let (t, _) = line_line([0.0, 0.0], [1.0, 0.0], [100.0, -1.0], [0.0, 1.0]).unwrap();
        assert!(t > 1.0, "expected a parameter past the end, got {t}");
    }

    #[test]
    fn a_line_through_a_circle_gives_two_ordered_parameters() {
        let hits = line_circle([-10.0, 0.0], [1.0, 0.0], [0.0, 0.0], 5.0);
        assert_eq!(hits.len(), 2);
        assert!(hits[0] < hits[1]);
        assert!((hits[0] - 5.0).abs() < 1e-9);
        assert!((hits[1] - 15.0).abs() < 1e-9);
    }

    #[test]
    fn a_tangent_line_gives_one_parameter() {
        let hits = line_circle([-10.0, 5.0], [1.0, 0.0], [0.0, 0.0], 5.0);
        assert_eq!(hits.len(), 1);
        assert!((hits[0] - 10.0).abs() < 1e-6);
    }

    #[test]
    fn a_missing_line_gives_nothing() {
        assert!(line_circle([-10.0, 9.0], [1.0, 0.0], [0.0, 0.0], 5.0).is_empty());
    }

    #[test]
    fn a_zero_length_direction_is_refused_rather_than_dividing_by_zero() {
        assert!(line_circle([0.0, 0.0], [0.0, 0.0], [0.0, 0.0], 5.0).is_empty());
    }

    #[test]
    fn perpendicular_micrometre_segments_keep_their_intersection_parameters() {
        let hit = line_line(
            [-0.5e-6, 0.0],
            [1.0e-6, 0.0],
            [0.0, -0.5e-6],
            [0.0, 1.0e-6],
        )
        .expect("small perpendicular directions are not parallel");
        assert!((hit.0 - 0.5).abs() < 1e-12, "first parameter: {}", hit.0);
        assert!((hit.1 - 0.5).abs() < 1e-12, "second parameter: {}", hit.1);
    }

    #[test]
    fn representably_near_parallel_lines_keep_a_finite_crossing() {
        let hit = line_line(
            [0.0, 0.0],
            [1.0, 1e-11],
            [0.0, 1e-11],
            [1.0, -1e-11],
        )
        .expect("a resolvable determinant is not parallel");
        assert!((hit.0 - 0.5).abs() < 1e-12, "first parameter: {}", hit.0);
        assert!((hit.1 - 0.5).abs() < 1e-12, "second parameter: {}", hit.1);
    }

    #[test]
    fn a_small_circle_keeps_two_distinct_near_tangent_roots() {
        let radius = 1.0e-6;
        let y = 0.95e-6;
        let hits = line_circle([-2.0e-6, y], [4.0e-6, 0.0], [0.0, 0.0], radius);
        assert_eq!(hits.len(), 2, "the line cuts the circle twice: {hits:?}");
        let half_chord = (radius * radius - y * y).sqrt();
        let expected = [(2.0e-6 - half_chord) / 4.0e-6, (2.0e-6 + half_chord) / 4.0e-6];
        assert!((hits[0] - expected[0]).abs() < 1e-9, "near root: {}", hits[0]);
        assert!((hits[1] - expected[1]).abs() < 1e-9, "far root: {}", hits[1]);
    }

    #[test]
    fn non_finite_line_data_has_no_intersection_parameter() {
        assert!(line_line([0.0, 0.0], [f64::NAN, 0.0], [1.0, 0.0], [0.0, 1.0]).is_none());
    }

    #[test]
    fn two_circles_meet_at_mirrored_angles() {
        // Unit circles at 0 and 1 cross at ±60°.
        let angles = circle_circle_angles([0.0, 0.0], 1.0, [1.0, 0.0], 1.0);
        assert_eq!(angles.len(), 2);
        let mut cosines: Vec<f64> = angles.iter().map(|a| a.cos()).collect();
        cosines.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!((cosines[0] - 0.5).abs() < 1e-9);
        assert!((cosines[1] - 0.5).abs() < 1e-9);
        let sines: Vec<f64> = angles.iter().map(|a| a.sin()).collect();
        assert!((sines[0] + sines[1]).abs() < 1e-9, "should be mirrored");
    }

    #[test]
    fn the_point_form_lands_on_both_circles() {
        let pts = circle_circle_points([0.0, 0.0], 1.0, [1.0, 0.0], 1.0);
        assert_eq!(pts.len(), 2);
        for p in pts {
            let on_first = (p[0] * p[0] + p[1] * p[1]).sqrt();
            let dx = p[0] - 1.0;
            let on_second = (dx * dx + p[1] * p[1]).sqrt();
            assert!((on_first - 1.0).abs() < 1e-9, "off circle 1: {on_first}");
            assert!((on_second - 1.0).abs() < 1e-9, "off circle 2: {on_second}");
        }
    }

    #[test]
    fn touching_circles_meet_once() {
        let angles = circle_circle_angles([0.0, 0.0], 1.0, [2.0, 0.0], 1.0);
        assert_eq!(angles.len(), 1);
        assert!(angles[0].abs() < 1e-4);
    }

    #[test]
    fn separated_nested_and_concentric_circles_all_report_nothing() {
        assert!(circle_circle_angles([0.0, 0.0], 1.0, [10.0, 0.0], 1.0).is_empty());
        assert!(circle_circle_angles([0.0, 0.0], 5.0, [0.5, 0.0], 1.0).is_empty());
        assert!(circle_circle_angles([0.0, 0.0], 1.0, [0.0, 0.0], 1.0).is_empty());
    }

    #[test]
    fn a_line_through_an_ellipse_returns_both_parameterisations() {
        // Axis-aligned 3x2 ellipse, horizontal line through the centre.
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 3.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        let hits = line_ellipse([-10.0, 0.0], [1.0, 0.0], &ellipse);
        assert_eq!(hits.len(), 2);
        // Crossings at x = ±3, so t = pi then 0.
        let mut xs: Vec<f64> = hits.iter().map(|(s, _)| -10.0 + s).collect();
        xs.sort_by(|a, b| a.partial_cmp(b).unwrap());
        assert!((xs[0] + 3.0).abs() < 1e-9);
        assert!((xs[1] - 3.0).abs() < 1e-9);
    }

    #[test]
    fn the_ellipse_parameter_reproduces_the_crossing_point() {
        let ellipse = Ellipse {
            centre: [4.0, -1.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [
                std::f64::consts::FRAC_1_SQRT_2,
                std::f64::consts::FRAC_1_SQRT_2,
            ],
        };
        // Skew, and through the centre, so it crosses twice well away from the
        // axes — where a parameter mistaken for a centre angle goes furthest
        // wrong.
        let p = [-6.0, -4.0];
        let d = [1.0, 0.3];

        let hits = line_ellipse(p, d, &ellipse);
        assert_eq!(hits.len(), 2, "expected two crossings, got {hits:?}");

        for (s, t) in hits {
            let on_line = [p[0] + s * d[0], p[1] + s * d[1]];
            let on_ellipse = ellipse.point_at(t);
            assert!(
                (on_line[0] - on_ellipse[0]).abs() < 1e-9
                    && (on_line[1] - on_ellipse[1]).abs() < 1e-9,
                "line gave {on_line:?} but ellipse parameter gave {on_ellipse:?}"
            );
        }
    }

    #[test]
    fn the_returned_parameter_is_not_the_centre_angle() {
        // Guards the mistake this function used to make: reading `atan2` off
        // the unscaled local coordinates yields the geometric angle at the
        // centre, which coincides with the parameter only on a circle. On a
        // 5:2 ellipse the gap is tens of degrees, and every consumer that cuts
        // an ellipse at a parameter inherits it.
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        // Horizontal line at y = 1, crossing the upper half either side of the
        // minor axis.
        let hits = line_ellipse([-10.0, 1.0], [1.0, 0.0], &ellipse);
        assert_eq!(hits.len(), 2);

        for (s, t) in hits {
            let on_line = [-10.0 + s, 1.0];
            let centre_angle = on_line[1].atan2(on_line[0]);
            assert!(
                (t - centre_angle).abs() > 0.1,
                "t {t} collapsed onto the centre angle {centre_angle}"
            );
            // sin(t) = y / minor_radius is the defining relation.
            assert!(
                (t.sin() - 0.5).abs() < 1e-9,
                "sin(t) should be y/minor_radius = 0.5, got {}",
                t.sin()
            );
        }
    }

    #[test]
    fn a_tangent_line_touches_an_ellipse_once() {
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 3.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        let hits = line_ellipse([-10.0, 2.0], [1.0, 0.0], &ellipse);
        assert_eq!(hits.len(), 1);
        assert!((hits[0].1 - FRAC_PI_2).abs() < 1e-4);
    }

    #[test]
    fn a_line_just_outside_the_minor_vertex_within_tolerance_touches_once() {
        // The line is 9e-8 above the minor vertex of a 5x2 ellipse, inside the
        // 1e-7 tolerance. Its nearest ellipse point is the vertex, so it is one
        // contact, as a circle of the same tolerance would give.
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        let hits = line_ellipse_with_tolerance([-10.0, 2.0 + 9e-8], [20.0, 0.0], &ellipse, 1e-7);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert!((hits[0].0 - 0.5).abs() < 1e-9, "x = 0 is halfway along the line: {hits:?}");
        assert!((hits[0].1 - FRAC_PI_2).abs() < 1e-6, "the minor vertex is at pi/2: {hits:?}");
    }

    #[test]
    fn a_line_beyond_the_tolerance_outside_the_minor_vertex_misses() {
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        assert!(line_ellipse_with_tolerance([-10.0, 2.0 + 2e-7], [20.0, 0.0], &ellipse, 1e-7).is_empty());
    }

    #[test]
    fn a_line_just_inside_the_minor_vertex_keeps_two_roots_as_a_circle_does() {
        // Two roots 2.8 mm apart. A circle at the same depth keeps two roots
        // too, because the tolerance merges only roots that lie within it.
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 5.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        let hits = line_ellipse_with_tolerance([-10.0, 2.0 - 8e-8], [20.0, 0.0], &ellipse, 1e-7);
        assert_eq!(hits.len(), 2, "{hits:?}");
    }

    #[test]
    fn a_degenerate_ellipse_is_refused() {
        let flat = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 0.0,
            minor_radius: 2.0,
            major_axis: [1.0, 0.0],
        };
        assert!(line_ellipse([0.0, 0.0], [1.0, 0.0], &flat).is_empty());
    }

    #[test]
    fn intersections_survive_survey_coordinates() {
        // The same crossing, moved out to a UTM-scale origin. This is the case
        // that degrades once anything downstream drops to f32.
        let offset = [512_345.678, 4_512_345.678];
        let hit = line_line(
            offset,
            [1.0, 0.0],
            [offset[0] + 5.0, offset[1] - 5.0],
            [0.0, 1.0],
        )
        .unwrap();
        assert!((hit.0 - 5.0).abs() < 1e-6, "t drifted to {}", hit.0);

        let hits = line_circle([offset[0] - 10.0, offset[1]], [1.0, 0.0], offset, 5.0);
        assert_eq!(hits.len(), 2);
        assert!(
            (hits[0] - 5.0).abs() < 1e-6,
            "near hit drifted to {}",
            hits[0]
        );
        assert!(
            (hits[1] - 15.0).abs() < 1e-6,
            "far hit drifted to {}",
            hits[1]
        );
    }

    #[test]
    fn a_half_turn_apart_pair_of_circles_is_symmetric() {
        let angles = circle_circle_angles([0.0, 0.0], 2.0, [0.0, 3.0], 2.0);
        assert_eq!(angles.len(), 2);
        let sum: f64 = angles.iter().map(|a| a.cos()).sum();
        assert!(sum.abs() < 1e-9, "x components should cancel, got {sum}");
        for angle in angles {
            assert!(angle.sin() > 0.0, "both hits sit above the centre");
        }
    }

    #[test]
    fn tangent_circles_external_at_various_angles_and_epsilons() {
        for angle in [0.0f64, 0.5, 1.0, 1.57, 2.5, 3.14, 4.0, 5.0] {
            for eps in [-1e-8, 0.0, 1e-8] {
                let dist = 20.0 + eps;
                let c2 = [dist * angle.cos(), dist * angle.sin()];
                let angles = circle_circle_angles([0.0, 0.0], 10.0, c2, 10.0);
                if eps < 0.0 {
                    // Overlapping by 1e-8 the circles really cross twice, at
                    // half-chord sqrt(2·10·5e-9) ≈ 3.2e-4 either side of the
                    // centre line, far beyond the tolerance: two roots.
                    let a = dist / 2.0;
                    let half = (100.0 - a * a).sqrt();
                    let offset = half.atan2(a);
                    assert_eq!(angles.len(), 2, "failed at angle {angle}, eps {eps}");
                    for found in angles {
                        let diff = (found - angle).rem_euclid(TAU);
                        let cyclic = diff.min(TAU - diff);
                        assert!(
                            (cyclic - offset).abs() < 1e-9,
                            "crossing at {found}, expected {angle} ± {offset}"
                        );
                    }
                    continue;
                }
                assert_eq!(angles.len(), 1, "failed at angle {angle}, eps {eps}");
                let diff = (angles[0] - angle).abs();
                let cyclic = diff.min(TAU - diff);
                assert!(cyclic < 1e-5, "tangent angle mismatch: got {}, expected {angle}", angles[0]);
            }
        }
    }

    #[test]
    fn tangent_circles_internal_both_sizes() {
        // R1 = 10, R2 = 4 (c2 inside c1) touching at (10, 0)
        let angles1 = circle_circle_angles([0.0, 0.0], 10.0, [6.0, 0.0], 4.0);
        assert_eq!(angles1.len(), 1);
        assert!(angles1[0].abs() < 1e-5);

        // R1 = 4, R2 = 10 (c1 inside c2) touching at (10, 0)
        let angles2 = circle_circle_angles([6.0, 0.0], 4.0, [0.0, 0.0], 10.0);
        assert_eq!(angles2.len(), 1);
        assert!(angles2[0].abs() < 1e-5);
    }

    #[test]
    fn skinny_ellipse_crossing_circle_detects_all_roots() {
        let e = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 100.0,
            minor_radius: 5.0, // Very skinny 20:1
            major_axis: [1.0, 0.0],
        };
        // Circle centered at (0, 0) crossing near the tips at x = 95
        let hits = ellipse_circle(&e, [0.0, 0.0], 95.0);
        assert_eq!(hits.len(), 4, "concentric circle of radius 95 must cross skinny ellipse at 4 points");
        for (_, t) in &hits {
            let pt = e.point_at(*t);
            let d = (pt[0] * pt[0] + pt[1] * pt[1]).sqrt();
            assert!((d - 95.0).abs() < 1e-9, "point must lie on circle of radius 95");
        }
    }

    /// A line 5e-8 inside a radius-10 circle is a real chord: its two roots lie
    /// at x = ±1e-3, 2e-3 apart, far beyond the 1e-7 tolerance. Merging them
    /// because the depth is within tolerance would drop a crossing.
    #[test]
    fn line_just_inside_a_circle_keeps_both_roots_when_they_are_apart() {
        let roots = line_circle_with_tolerance([0.0, 10.0 - 5e-8], [1.0, 0.0], [0.0, 0.0], 10.0, 1e-7);
        assert_eq!(roots.len(), 2, "two roots expected, got {roots:?}");
        let mut xs = roots;
        xs.sort_by(f64::total_cmp);
        assert!((xs[0] + 1e-3).abs() < 1e-9, "left root at -1e-3, got {}", xs[0]);
        assert!((xs[1] - 1e-3).abs() < 1e-9, "right root at +1e-3, got {}", xs[1]);
    }

    /// Guard for the tangent case: a line 5e-8 outside the circle, within the
    /// tolerance, touches it once, and one 1e-6 outside misses it.
    #[test]
    fn a_line_within_the_tolerance_of_the_edge_is_tangent_only_when_its_roots_merge() {
        let touching = line_circle_with_tolerance([0.0, 10.0 + 5e-8], [1.0, 0.0], [0.0, 0.0], 10.0, 1e-7);
        assert_eq!(touching.len(), 1, "a line 5e-8 outside touches once, got {touching:?}");
        assert!(line_circle_with_tolerance([0.0, 10.0 + 1e-6], [1.0, 0.0], [0.0, 0.0], 10.0, 1e-7).is_empty());
    }

    /// Circles whose centres are 5e-8 short of touching at two points: two real
    /// crossings 2·7.07e-4 apart on circle 1, not one tangent angle.
    #[test]
    fn circles_overlapping_by_less_than_the_tolerance_still_meet_twice() {
        let angles = circle_circle_angles_with_tolerance(
            [0.0, 0.0],
            10.0,
            [20.0 - 5e-8, 0.0],
            10.0,
            1e-7,
        );
        assert_eq!(angles.len(), 2, "two crossings expected, got {angles:?}");
        let expected = (2.0 * 10.0 * 2.5e-8f64).sqrt() / 10.0;
        assert!(
            (angles[0].abs() - expected).abs() < 1e-9 && (angles[1].abs() - expected).abs() < 1e-9,
            "crossings at ±{expected} rad, got {angles:?}"
        );
        assert!((angles[0] + angles[1]).abs() < 1e-12, "the crossings mirror each other");
    }

    /// A line 2e-8 inside a 10 × 5 ellipse meets it twice, 2·8.9e-4 apart, which
    /// is far beyond the tolerance.
    #[test]
    fn line_just_inside_an_ellipse_keeps_both_roots_when_they_are_apart() {
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 10.0,
            minor_radius: 5.0,
            major_axis: [1.0, 0.0],
        };
        let hits = line_ellipse_with_tolerance([0.0, 5.0 - 2e-8], [1.0, 0.0], &ellipse, 1e-7);
        assert_eq!(hits.len(), 2, "two roots expected, got {hits:?}");
        let half = 10.0 * (1.0f64 - (1.0 - 4e-9f64).powi(2)).sqrt();
        let mut xs: Vec<f64> = hits.iter().map(|(s, _)| *s).collect();
        xs.sort_by(f64::total_cmp);
        assert!((xs[0] + half).abs() < 1e-9, "left root at -{half}, got {}", xs[0]);
        assert!((xs[1] - half).abs() < 1e-9, "right root at +{half}, got {}", xs[1]);
    }

    /// A circle of radius 5 + 5e-8 about the centre of a 10 × 5 ellipse, whose
    /// top and bottom are both 5 from the centre, crosses it twice near each
    /// end, at x = ±8.16e-4. Each pair is far apart, so none is one tangency.
    #[test]
    fn circle_just_outside_an_ellipse_end_keeps_both_roots_when_they_are_apart() {
        let ellipse = Ellipse {
            centre: [0.0, 0.0],
            major_radius: 10.0,
            minor_radius: 5.0,
            major_axis: [1.0, 0.0],
        };
        let hits = ellipse_circle_with_tolerance(&ellipse, [0.0, 0.0], 5.0 + 5e-8, 1e-7);
        assert_eq!(hits.len(), 4, "two crossings near the top and two near the bottom, got {hits:?}");
        let half = 10.0 * (10.0 * 5e-8 / 75.0f64).sqrt();
        let mut xs: Vec<f64> = hits.iter().map(|(_, t)| ellipse.point_at(*t)[0]).collect();
        xs.sort_by(f64::total_cmp);
        for (x, want) in xs.iter().zip([-half, -half, half, half]) {
            assert!((x - want).abs() < 1e-9, "crossing at {x}, expected {want}");
        }
    }
}
