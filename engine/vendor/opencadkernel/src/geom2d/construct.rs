//! Circular arc construction.

use super::curve::Arc;
use super::polyline::BulgeArc;
use super::vec::Vec2;
use std::f64::consts::TAU;

const ANGULAR_EPSILON: f64 = 1.0e-9;

fn finite_point(point: [f64; 2]) -> bool {
    point.iter().all(|coordinate| coordinate.is_finite())
}

fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

/// A non-degenerate bounded arc from centre, radius and angles.
pub fn bounded_arc(centre: [f64; 2], radius: f64, start_angle: f64, end_angle: f64) -> Option<Arc> {
    let raw_sweep = end_angle - start_angle;
    let sweep = raw_sweep.rem_euclid(TAU);
    if !finite_point(centre)
        || !radius.is_finite()
        || !start_angle.is_finite()
        || !end_angle.is_finite()
        || !raw_sweep.is_finite()
        || !sweep.is_finite()
        || radius <= 0.0
        || sweep == 0.0
    {
        return None;
    }
    Some(Arc {
        centre,
        radius,
        start_angle,
        end_angle,
    })
}

fn stored_arc(start: [f64; 2], end: [f64; 2], bulge: f64) -> Option<Arc> {
    if !finite_point(start) || !finite_point(end) || !bulge.is_finite() || bulge == 0.0 {
        return None;
    }
    let arc = BulgeArc::from_bulge(start, end, bulge)?;
    if !finite_point(arc.center)
        || !arc.radius.is_finite()
        || arc.radius <= 0.0
        || !arc.start_angle.is_finite()
        || !arc.end_angle.is_finite()
    {
        return None;
    }
    let (start_angle, end_angle) = if arc.sweep > 0.0 {
        (arc.start_angle, arc.end_angle)
    } else {
        (arc.end_angle, arc.start_angle)
    };
    Some(Arc {
        centre: arc.center,
        radius: arc.radius,
        start_angle,
        end_angle,
    })
}

/// Arc through two endpoints with a signed included angle.
pub fn arc_from_endpoints_angle(start: [f64; 2], end: [f64; 2], included: f64) -> Option<Arc> {
    let sweep = included.abs();
    if !included.is_finite() || sweep <= ANGULAR_EPSILON || sweep >= TAU - ANGULAR_EPSILON {
        return None;
    }
    stored_arc(start, end, (included * 0.25).tan())
}

/// Arc through two endpoints with minor/major selected by radius sign.
pub fn arc_from_endpoints_radius(
    start: [f64; 2],
    end: [f64; 2],
    signed_radius: f64,
) -> Option<Arc> {
    if !finite_point(start) || !finite_point(end) {
        return None;
    }
    let chord = distance(start, end);
    let radius = signed_radius.abs();
    if !radius.is_finite() || radius <= 0.0 || !chord.is_finite() || chord <= 0.0 {
        return None;
    }
    if chord / radius > 2.0 {
        return None;
    }
    let signed_chord = chord.copysign(signed_radius);
    let sweep = arc_sweep_from_chord(radius, signed_chord)?;
    arc_from_endpoints_angle(start, end, sweep)
}

/// Arc through two endpoints with a signed sagitta.
pub fn arc_from_sagitta(start: [f64; 2], end: [f64; 2], sagitta: f64) -> Option<Arc> {
    if !finite_point(start) || !finite_point(end) {
        return None;
    }
    let chord = distance(start, end);
    if !sagitta.is_finite() || !chord.is_finite() || chord <= 0.0 {
        return None;
    }
    let bulge = -2.0 * sagitta / chord;
    stored_arc(start, end, bulge)
}

/// Arc from a start tangent to an endpoint.
pub fn arc_from_start_tangent(
    start: [f64; 2],
    tangent: [f64; 2],
    end: [f64; 2],
    flip: bool,
) -> Option<Arc> {
    if !finite_point(start) || !finite_point(tangent) || !finite_point(end) {
        return None;
    }
    let start = Vec2::from(start);
    let end = Vec2::from(end);
    let tangent_input = Vec2::from(tangent);
    let tangent_length = tangent_input.x.hypot(tangent_input.y);
    if !tangent_length.is_finite() || tangent_length == 0.0 {
        return None;
    }
    let tangent = tangent_input / tangent_length;
    let chord = end - start;
    let chord_length = chord.x.hypot(chord.y);
    if !chord_length.is_finite() || chord_length == 0.0 {
        return None;
    }
    let normal = tangent.perpendicular();
    let denominator = normal.dot(chord);
    if !denominator.is_finite() || denominator.abs() <= chord_length * ANGULAR_EPSILON {
        return None;
    }
    let centre = start + normal * (chord_length * (chord_length / (2.0 * denominator)));
    if !centre.x.is_finite() || !centre.y.is_finite() {
        return None;
    }
    let radius = (centre - start).x.hypot((centre - start).y);
    if !radius.is_finite() || radius == 0.0 {
        return None;
    }
    let start_angle = (start - centre).angle();
    let end_angle = (end - centre).angle();
    let ccw_tangent = (start - centre).perpendicular();
    let forward = ccw_tangent.dot(tangent) >= 0.0;
    let (start_angle, end_angle) = if forward ^ flip {
        (start_angle, end_angle)
    } else {
        (end_angle, start_angle)
    };
    Some(Arc {
        centre: centre.to_array(),
        radius,
        start_angle,
        end_angle,
    })
}

/// Arc through three ordered points.
pub fn arc_through_points(start: [f64; 2], middle: [f64; 2], end: [f64; 2]) -> Option<Arc> {
    if !finite_point(start) || !finite_point(middle) || !finite_point(end) {
        return None;
    }
    let start = Vec2::from(start);
    let middle = Vec2::from(middle);
    let end = Vec2::from(end);
    let u = middle - start;
    let v = end - start;
    let scale =
        u.x.abs()
            .max(u.y.abs())
            .max(v.x.abs())
            .max(v.y.abs())
            .max((end - middle).x.abs())
            .max((end - middle).y.abs());
    if !scale.is_finite() || scale == 0.0 {
        return None;
    }
    let (u, v) = (u / scale, v / scale);
    let scale_squared = u
        .length_squared()
        .max(v.length_squared())
        .max((v - u).length_squared());
    let determinant = 2.0 * u.cross(v);
    if determinant.abs() <= scale_squared * 1.0e-12 {
        return None;
    }
    let offset = Vec2::new(
        (u.length_squared() * v.y - v.length_squared() * u.y) / determinant,
        (u.x * v.length_squared() - v.x * u.length_squared()) / determinant,
    ) * scale;
    let centre = start + offset;
    if !centre.x.is_finite() || !centre.y.is_finite() {
        return None;
    }
    let radius = (centre - start).x.hypot((centre - start).y);
    if !radius.is_finite() || radius == 0.0 {
        return None;
    }
    let start_angle = (start - centre).angle();
    let middle_angle = (middle - centre).angle();
    let end_angle = (end - centre).angle();
    let sweep = (end_angle - start_angle).rem_euclid(TAU);
    let to_middle = (middle_angle - start_angle).rem_euclid(TAU);
    let (start_angle, end_angle) = if to_middle <= sweep + ANGULAR_EPSILON {
        (start_angle, end_angle)
    } else {
        (end_angle, start_angle)
    };
    Some(Arc {
        centre: centre.to_array(),
        radius,
        start_angle,
        end_angle,
    })
}

/// Minor/major sweep selected by chord sign.
pub fn arc_sweep_from_chord(radius: f64, signed_chord: f64) -> Option<f64> {
    let chord = signed_chord.abs();
    if !radius.is_finite()
        || !signed_chord.is_finite()
        || radius <= 0.0
        || chord <= 0.0
        || chord / radius > 2.0
    {
        return None;
    }
    let minor = 2.0 * (0.5 * (chord / radius)).clamp(0.0, 1.0).asin();
    Some(if signed_chord > 0.0 {
        minor
    } else {
        TAU - minor
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::FRAC_PI_2;

    #[test]
    fn bounded_arc_accepts_a_positive_representable_small_radius() {
        let arc = bounded_arc([0.0, 0.0], 1e-12, 0.0, FRAC_PI_2);
        assert!(arc.is_some(), "a positive finite radius is non-degenerate");
    }

    #[test]
    fn bounded_arc_keeps_a_positive_representable_small_sweep() {
        let arc = bounded_arc([0.0, 0.0], 1.0, 0.0, 1e-16);
        assert!(arc.is_some(), "a nonzero finite sweep remains bounded");
    }

    #[test]
    fn endpoint_arc_constructors_keep_a_representable_small_scale() {
        let by_radius = arc_from_endpoints_radius([0.0, 0.0], [2e-10, 0.0], 1e-10).unwrap();
        assert!((by_radius.radius - 1e-10).abs() <= 1e-25, "{by_radius:?}");

        let by_sagitta = arc_from_sagitta([0.0, 0.0], [2e-10, 0.0], 1e-10).unwrap();
        assert!((by_sagitta.radius - 1e-10).abs() <= 1e-25, "{by_sagitta:?}");
    }

    #[test]
    fn bounded_arc_rejects_nonfinite_centres_and_overflowing_sweeps() {
        assert!(bounded_arc([f64::NAN, 0.0], 1.0, 0.0, FRAC_PI_2).is_none());
        assert!(bounded_arc([0.0, 0.0], 1.0, -1e308, 1e308).is_none());
    }
}
