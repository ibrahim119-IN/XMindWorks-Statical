//! How much a curve encloses.
//!
//! Not the area of the polygon a curve's tessellation makes — the area of the
//! curve itself. A circle of radius one encloses π, not the 3.1358 that a
//! twenty-sided approximation of it does, and a polyline with a bulge in it
//! encloses the arc's own bite rather than its chord's.
//!
//! # Green's theorem is what makes this composable
//!
//! The enclosed area of a closed curve is `½∮(x dy − y dx)`, an integral
//! *along* the boundary rather than over the region inside it. That is the
//! whole reason this can be written per segment and summed: a polyline's area
//! is its segments' contributions added up, and adding a bulge to one of them
//! changes only that one's term.
//!
//! The same integral over an open non-polyline curve is not an area — nothing
//! is enclosed — but it is still the piece a chain contributes, so it is what
//! [`Curve::enclosed_area`] returns for one. An open polyline retains the
//! existing chord-closed area convention. [`Curve::chord_closed_area`] makes
//! that convention available for other bounded open curves and does not add a
//! second chord to a polyline.
//!
//! # Sign
//!
//! Positive counter-clockwise, matching
//! [`signed_area`](super::arrangement::signed_area) for rings of points. A
//! caller that wants a magnitude takes the absolute value; a caller deciding
//! whether a loop is a hole wants the sign.

use super::curve::Curve;
use super::polyline::{BulgeArc, Polyline};
use super::vec::Vec2;
use std::f64::consts::TAU;

/// Gauss–Legendre nodes and weights, five points on `[-1, 1]`.
const NODES: [(f64, f64); 5] = [
    (-0.906_179_845_938_664, 0.236_926_885_056_189),
    (-0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.0, 0.568_888_888_888_889),
    (0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.906_179_845_938_664, 0.236_926_885_056_189),
];

/// Five-point Gauss–Legendre rule. Adaptive integration compares one panel
/// with its two half-panels; it does not rely on display tessellation or a
/// fixed parameter sampling density.
const MAX_ADAPTIVE_DEPTH: u8 = 12;
const MAX_QUADRATURE_EVALUATIONS: usize = 200_000;
const QUADRATURE_RELATIVE_TOLERANCE: f64 = 2e-12;

impl Curve {
    /// The signed area the curve encloses, or contributes to a chain.
    ///
    /// `½∮(x dy − y dx)` along the curve. For a closed curve that is the area
    /// inside it, positive counter-clockwise. For an open one it is what the
    /// curve contributes to any closed chain it is part of, so the pieces of
    /// a boundary can be measured separately and added.
    ///
    /// Zero for a ray and a construction line: an unbounded curve encloses
    /// nothing, and reporting an infinity would poison a sum.
    ///
    /// Closed curves are measured in a frame translated to the curve's first
    /// point, which avoids subtracting products of large survey coordinates.
    /// An open polyline retains the existing chord-closed area convention.
    /// An invalid or numerically unresolved bounded curve returns `NaN` so a
    /// caller cannot mistake failed measurement for zero area.
    pub fn enclosed_area(&self) -> f64 {
        match self {
            Self::Ray(ray)
                if ray
                    .origin
                    .iter()
                    .chain(ray.direction.iter())
                    .all(|value| value.is_finite()) =>
            {
                return 0.0;
            }
            Self::XLine(line)
                if line
                    .base
                    .iter()
                    .chain(line.direction.iter())
                    .all(|value| value.is_finite()) =>
            {
                return 0.0;
            }
            Self::Ray(_) | Self::XLine(_) => return f64::NAN,
            _ => {}
        }
        let origin = if self.is_closed() || matches!(self, Self::Polyline(_)) {
            self.point_at(0.0)
        } else {
            [0.0, 0.0]
        };
        curve_area_in_frame(self, origin).unwrap_or(f64::NAN)
    }

    /// Area obtained by closing a bounded curve with the straight chord from
    /// its end point back to its start point. Open polylines already use this
    /// convention in [`Self::enclosed_area`], so their closing chord is not
    /// counted twice.
    ///
    /// This is the useful area convention for an open arc, spline or
    /// polyline shown in an object-properties palette. It deliberately stays
    /// separate from [`Self::enclosed_area`], whose open-curve contribution is
    /// composable when several entities form a boundary. Open polylines keep
    /// their established chord-closed `enclosed_area` convention, so this
    /// returns the same measurement for a polyline rather than closing it a
    /// second time.
    pub fn chord_closed_area(&self) -> Option<f64> {
        if matches!(self, Self::Ray(_) | Self::XLine(_)) {
            return None;
        }
        let origin = finite_point(self.point_at(0.0))?;
        let mut area = curve_area_in_frame(self, origin)?;
        if !matches!(self, Self::Polyline(_)) {
            let start = subtract(self.point_at(0.0), origin)?;
            let end = subtract(self.point_at(1.0), origin)?;
            area += line_moments(end, start).0;
        }
        area.is_finite().then_some(area)
    }

    /// Centroid of the signed-area region represented by this curve.
    ///
    /// The result uses the Green-theorem winding integral. Concave simple
    /// curves are supported. A self-intersecting curve with nonzero signed
    /// area receives its algebraic winding centroid; this method does not
    /// split it into faces or choose a fill rule. Open polylines retain their
    /// existing chord-closed convention. Returns `None` for unbounded or
    /// open non-polyline curves, zero-area/degenerate curves, nonfinite input,
    /// or when bounded NURBS integration cannot meet its error policy.
    pub fn enclosed_centroid(&self) -> Option<[f64; 2]> {
        match self {
            Self::Polyline(polyline) if polyline.vertices.len() < 2 => return None,
            Self::Polyline(_) => {}
            _ if !self.is_closed() => return None,
            _ => {}
        }
        let origin = finite_point(self.point_at(0.0))?;
        centroid_from_moments(origin, self.enclosed_moments(origin)?)
    }

    /// Centroid of the region obtained by closing a bounded curve with its
    /// end-to-start chord. Open polylines already use this convention in
    /// [`Self::enclosed_centroid`], so their closing chord is not counted
    /// twice.
    pub fn chord_closed_centroid(&self) -> Option<[f64; 2]> {
        if matches!(self, Self::Ray(_) | Self::XLine(_)) {
            return None;
        }
        let origin = finite_point(self.point_at(0.0))?;
        let mut moments = self.enclosed_moments(origin)?;
        if !matches!(self, Self::Polyline(_)) {
            let start = subtract(self.point_at(0.0), origin)?;
            let end = subtract(self.point_at(1.0), origin)?;
            moments = add_moments(moments, line_moments(end, start));
        }
        centroid_from_moments(origin, moments)
    }

    fn enclosed_moments(&self, origin: [f64; 2]) -> Option<(f64, f64, f64)> {
        match self {
            Self::Line(line) => Some(line_moments(
                subtract(line.start, origin)?,
                subtract(line.end, origin)?,
            )),
            Self::Ray(_) | Self::XLine(_) => Some((0.0, 0.0, 0.0)),
            Self::Circle(circle) => {
                let area = std::f64::consts::PI * circle.radius * circle.radius;
                let centre = subtract(circle.centre, origin)?;
                Some((area, area * centre[0], area * centre[1]))
            }
            Self::Arc(arc) => {
                let centre = subtract(arc.centre, origin)?;
                let start = super::angle::normalize_angle(arc.start_angle);
                Some(circular_moments(centre, arc.radius, start, arc.sweep()))
            }
            Self::Ellipse(arc) => {
                let area = ellipse_area_in_frame(arc, origin)?;
                if is_full_turn(arc.sweep()) {
                    let centre = subtract(arc.ellipse.centre, origin)?;
                    Some((area, area * centre[0], area * centre[1]))
                } else {
                    let mut moments = integrate_curve_moments(self, origin)?;
                    moments.0 = area;
                    Some(moments)
                }
            }
            Self::Polyline(polyline) => Some(polyline_moments(polyline, origin)?),
            Self::Nurbs(_) => integrate_curve_moments(self, origin),
        }
    }
}

fn add_moments(a: (f64, f64, f64), b: (f64, f64, f64)) -> (f64, f64, f64) {
    (a.0 + b.0, a.1 + b.1, a.2 + b.2)
}

fn finite_point(point: [f64; 2]) -> Option<[f64; 2]> {
    point.iter().all(|value| value.is_finite()).then_some(point)
}

fn subtract(point: [f64; 2], origin: [f64; 2]) -> Option<[f64; 2]> {
    finite_point(point)?;
    finite_point(origin)?;
    finite_point([point[0] - origin[0], point[1] - origin[1]])
}

fn moments_are_finite(moments: (f64, f64, f64)) -> bool {
    moments.0.is_finite() && moments.1.is_finite() && moments.2.is_finite()
}

fn is_full_turn(sweep: f64) -> bool {
    sweep.is_finite() && (sweep - TAU).abs() <= 4.0 * f64::EPSILON * TAU
}

fn centroid_from_moments(origin: [f64; 2], moments: (f64, f64, f64)) -> Option<[f64; 2]> {
    if !moments_are_finite(moments) || moments.0 == 0.0 {
        return None;
    }
    finite_point([
        origin[0] + moments.1 / moments.0,
        origin[1] + moments.2 / moments.0,
    ])
}

fn curve_area_in_frame(curve: &Curve, origin: [f64; 2]) -> Option<f64> {
    finite_point(origin)?;
    let area = match curve {
        Curve::Line(line) => line_moments(subtract(line.start, origin)?, subtract(line.end, origin)?).0,
        Curve::Ray(_) | Curve::XLine(_) => 0.0,
        Curve::Circle(circle) => std::f64::consts::PI * circle.radius * circle.radius,
        Curve::Arc(arc) => {
            let centre = subtract(arc.centre, origin)?;
            circular_moments(
                centre,
                arc.radius,
                super::angle::normalize_angle(arc.start_angle),
                arc.sweep(),
            )
            .0
        }
        Curve::Ellipse(arc) => ellipse_area_in_frame(arc, origin)?,
        Curve::Polyline(polyline) => polyline_moments(polyline, origin)?.0,
        Curve::Nurbs(_) => integrate_curve_moments(curve, origin)?.0,
    };
    area.is_finite().then_some(area)
}

fn polyline_moments(polyline: &Polyline, origin: [f64; 2]) -> Option<(f64, f64, f64)> {
    if polyline.vertices.iter().any(|vertex| !vertex.bulge.is_finite()) {
        return None;
    }
    let vertices = polyline.vertices.len();
    let segments = if vertices < 2 {
        0
    } else if polyline.closed {
        vertices
    } else {
        vertices - 1
    };
    let mut total = (0.0, 0.0, 0.0);
    for index in 0..segments {
        let start = subtract(polyline.vertices[index].position, origin)?;
        let end = subtract(polyline.vertices[(index + 1) % vertices].position, origin)?;
        let contribution = match polyline.segment_arc(index) {
            Some(arc) => bulge_moments(&arc, origin)?,
            None => line_moments(start, end),
        };
        total = add_moments(total, contribution);
    }
    if !polyline.closed && vertices >= 2 {
        total = add_moments(
            total,
            line_moments(
                subtract(polyline.vertices[vertices - 1].position, origin)?,
                subtract(polyline.vertices[0].position, origin)?,
            ),
        );
    }
    moments_are_finite(total).then_some(total)
}

fn bulge_moments(arc: &BulgeArc, origin: [f64; 2]) -> Option<(f64, f64, f64)> {
    let centre = subtract(arc.center, origin)?;
    let moments = circular_moments(centre, arc.radius, arc.start_angle, arc.sweep);
    moments_are_finite(moments).then_some(moments)
}

fn line_moments(start: [f64; 2], end: [f64; 2]) -> (f64, f64, f64) {
    let dx = end[0] - start[0];
    let dy = end[1] - start[1];
    (
        0.5 * (start[0] * end[1] - start[1] * end[0]),
        dy * (start[0] * start[0] + start[0] * end[0] + end[0] * end[0]) / 6.0,
        -dx * (start[1] * start[1] + start[1] * end[1] + end[1] * end[1]) / 6.0,
    )
}

/// Green moments for a circular arc in a frame-relative center.
///
/// The area and first moments are closed-form trigonometric integrals. Using
/// midpoint identities for endpoint differences also avoids subtracting two
/// nearly equal sine/cosine values for short arcs.
fn circular_moments(
    centre: [f64; 2],
    radius: f64,
    start: f64,
    sweep: f64,
) -> (f64, f64, f64) {
    let middle = start + 0.5 * sweep;
    let half = 0.5 * sweep;
    let (sin_half, cos_middle) = (half.sin(), middle.cos());
    let sin_middle = middle.sin();
    let i_cos = 2.0 * cos_middle * sin_half;
    let i_sin = 2.0 * sin_middle * sin_half;
    let cos_2_middle = middle.cos() * middle.cos() - middle.sin() * middle.sin();
    let sin_minus_angle = sin_minus_x(sweep);
    let i_cos2 = cos_middle * cos_middle * sweep - 0.5 * cos_2_middle * sin_minus_angle;
    let i_sin2 = sin_middle * sin_middle * sweep + 0.5 * cos_2_middle * sin_minus_angle;
    let i_cos3 = 0.75 * i_cos + (2.0 * (3.0 * middle).cos() * (1.5 * sweep).sin()) / 12.0;
    let i_sin3 = 0.75 * i_sin - (2.0 * (3.0 * middle).sin() * (1.5 * sweep).sin()) / 12.0;

    let area = 0.5 * (radius * (centre[0] * i_cos + centre[1] * i_sin)
        + radius * radius * sweep);
    let first_x = 0.5
        * radius
        * (centre[0] * centre[0] * i_cos
            + 2.0 * centre[0] * radius * i_cos2
            + radius * radius * i_cos3);
    let first_y = 0.5
        * radius
        * (centre[1] * centre[1] * i_sin
            + 2.0 * centre[1] * radius * i_sin2
            + radius * radius * i_sin3);
    (area, first_x, first_y)
}

fn sin_minus_x(value: f64) -> f64 {
    if value.abs() < 1e-3 {
        let squared = value * value;
        value * squared * (1.0 / 6.0
            + squared * (-1.0 / 120.0 + squared * (1.0 / 5_040.0 - squared / 362_880.0)))
    } else {
        value - value.sin()
    }
}

fn ellipse_area_in_frame(arc: &super::curve::EllipseArc, origin: [f64; 2]) -> Option<f64> {
    let sweep = arc.sweep();
    let ellipse = &arc.ellipse;
    if !arc.start_parameter.is_finite()
        || !arc.end_parameter.is_finite()
        || !sweep.is_finite()
        || !ellipse.major_radius.is_finite()
        || !ellipse.minor_radius.is_finite()
    {
        return None;
    }
    let centre = subtract(ellipse.centre, origin)?;
    let major = Vec2::from(ellipse.major_axis);
    let minor = major.perpendicular();
    if !major.x.is_finite() || !major.y.is_finite() {
        return None;
    }
    if is_full_turn(sweep) {
        let area = std::f64::consts::PI
            * ellipse.major_radius
            * ellipse.minor_radius
            * major.cross(minor);
        return area.is_finite().then_some(area);
    }
    let point_at = |parameter: f64| {
        let (sin, cos) = parameter.sin_cos();
        [
            centre[0]
                + ellipse.major_radius * cos * major.x
                + ellipse.minor_radius * sin * minor.x,
            centre[1]
                + ellipse.major_radius * cos * major.y
                + ellipse.minor_radius * sin * minor.y,
        ]
    };
    let start = finite_point(point_at(arc.start_parameter))?;
    let end = finite_point(point_at(arc.start_parameter + sweep))?;
    let area = 0.5
        * (Vec2::from(centre).cross(Vec2::from([end[0] - start[0], end[1] - start[1]]))
            + ellipse.major_radius * ellipse.minor_radius * sweep * major.cross(minor));
    area.is_finite().then_some(area)
}

/// Adaptive source-curve integral of `(area, first_x, first_y)`.
///
/// Each NURBS knot span is integrated independently. The error estimator is
/// the difference between one five-point rule and two half-span rules. Its
/// raw difference is compared with scale-relative absolute and relative
/// tolerances; reaching the depth/evaluation limit returns `None` instead of
/// publishing an unqualified approximation.
fn integrate_curve_moments(curve: &Curve, origin: [f64; 2]) -> Option<(f64, f64, f64)> {
    if matches!(curve, Curve::Nurbs(nurbs) if nurbs.degree() == 1) {
        return nurbs_linear_moments(curve, origin);
    }
    let local_curve = locally_translated_source(curve, origin)?;
    let origin = [0.0, 0.0];
    let scale = curve_scale(&local_curve, origin)?;
    let scale2 = scale * scale;
    let scale3 = scale2 * scale;
    if !scale2.is_finite() || !scale3.is_finite() {
        return None;
    }
    let tolerances = (
        scale2 * QUADRATURE_RELATIVE_TOLERANCE,
        scale3 * QUADRATURE_RELATIVE_TOLERANCE,
        scale3 * QUADRATURE_RELATIVE_TOLERANCE,
    );
    let intervals = super::arclength::split_at_speed_cusps(
        &local_curve,
        integration_intervals(&local_curve)?,
    );
    let mut budget = MAX_QUADRATURE_EVALUATIONS;
    let mut total = (0.0, 0.0, 0.0);
    for (from, to) in intervals {
        let fraction = to - from;
        let absolute = (
            tolerances.0 * fraction,
            tolerances.1 * fraction,
            tolerances.2 * fraction,
        );
        total = add_moments(
            total,
            adaptive_moments(&local_curve, origin, from, to, absolute, 0, &mut budget)?,
        );
    }
    moments_are_finite(total).then_some(total)
}

/// Exact Green moments for a degree-one NURBS, whose source knot spans are
/// straight segments regardless of their rational parameter speed.
fn nurbs_linear_moments(curve: &Curve, origin: [f64; 2]) -> Option<(f64, f64, f64)> {
    let source = locally_translated_source(curve, origin)?;
    let intervals = integration_intervals(&source)?;
    // A span that starts at a true jump begins at its right limit, and one
    // that ends at a jump ends at its left limit, as the length path does.
    let jumps = match &source {
        Curve::Nurbs(nurbs) => nurbs.one_sided_discontinuity_endpoints()?,
        _ => Vec::new(),
    };
    let mut total = (0.0, 0.0, 0.0);
    for (from, to) in intervals {
        let start = jumps
            .iter()
            .find(|(parameter, _, _)| *parameter == from)
            .map(|(_, _, right)| *right)
            .unwrap_or_else(|| source.point_at(from));
        let end = jumps
            .iter()
            .find(|(parameter, _, _)| *parameter == to)
            .map(|(_, left, _)| *left)
            .unwrap_or_else(|| source.point_at(to));
        let start = finite_point(start)?;
        let end = finite_point(end)?;
        total = add_moments(total, line_moments(start, end));
    }
    moments_are_finite(total).then_some(total)
}

fn locally_translated_source(curve: &Curve, origin: [f64; 2]) -> Option<Curve> {
    finite_point(origin)?;
    match curve {
        Curve::Ellipse(arc) => {
            let mut local = *arc;
            local.ellipse.centre = subtract(arc.ellipse.centre, origin)?;
            Some(Curve::Ellipse(local))
        }
        Curve::Nurbs(nurbs) => {
            let controls = nurbs
                .control_points()
                .iter()
                .map(|point| subtract(*point, origin))
                .collect::<Option<Vec<_>>>()?;
            let local = super::nurbs::NurbsCurve::new_strict(
                nurbs.degree(),
                controls,
                nurbs.knots().to_vec(),
                nurbs.weights().to_vec(),
            )?;
            Some(Curve::Nurbs(local))
        }
        _ => None,
    }
}

fn integration_intervals(curve: &Curve) -> Option<Vec<(f64, f64)>> {
    let Curve::Nurbs(nurbs) = curve else {
        return Some(vec![(0.0, 1.0)]);
    };
    let (start, end) = nurbs.domain();
    let span = end - start;
    if !start.is_finite() || !end.is_finite() || !span.is_finite() || span <= 0.0 {
        return None;
    }
    let mut boundaries = vec![0.0, 1.0];
    boundaries.extend(
        nurbs.knots()[nurbs.degree()..=nurbs.control_points().len()]
            .iter()
            .map(|knot| (knot - start) / span)
            .filter(|parameter| parameter.is_finite() && (0.0..=1.0).contains(parameter)),
    );
    boundaries.sort_by(f64::total_cmp);
    boundaries.dedup_by(|left, right| *left == *right);
    let intervals: Vec<_> = boundaries
        .windows(2)
        .filter_map(|pair| (pair[0] < pair[1]).then_some((pair[0], pair[1])))
        .collect();
    (!intervals.is_empty()).then_some(intervals)
}

fn curve_scale(curve: &Curve, origin: [f64; 2]) -> Option<f64> {
    let mut scale: f64 = 0.0;
    match curve {
        Curve::Line(line) => {
            include_local(&mut scale, line.start, origin)?;
            include_local(&mut scale, line.end, origin)?;
        }
        Curve::Circle(circle) => {
            include_local(&mut scale, circle.centre, origin)?;
            scale = scale.max(circle.radius.abs());
        }
        Curve::Arc(arc) => {
            include_local(&mut scale, arc.centre, origin)?;
            scale = scale.max(arc.radius.abs());
        }
        Curve::Ellipse(arc) => {
            include_local(&mut scale, arc.ellipse.centre, origin)?;
            let axis_length = arc.ellipse.major_axis[0].hypot(arc.ellipse.major_axis[1]);
            if !axis_length.is_finite() {
                return None;
            }
            scale = scale.max(
                axis_length * arc.ellipse.major_radius.abs().max(arc.ellipse.minor_radius.abs()),
            );
        }
        Curve::Polyline(polyline) => {
            for vertex in &polyline.vertices {
                include_local(&mut scale, vertex.position, origin)?;
            }
            for index in 0..polyline.vertices.len() {
                if let Some(arc) = polyline.segment_arc(index) {
                    include_local(&mut scale, arc.center, origin)?;
                    scale = scale.max(arc.radius.abs());
                }
            }
        }
        Curve::Nurbs(nurbs) => {
            for point in nurbs.control_points() {
                include_local(&mut scale, *point, origin)?;
            }
        }
        Curve::Ray(ray) => include_local(&mut scale, ray.origin, origin)?,
        Curve::XLine(line) => include_local(&mut scale, line.base, origin)?,
    }
    scale.is_finite().then_some(scale)
}

fn include_local(scale: &mut f64, point: [f64; 2], origin: [f64; 2]) -> Option<()> {
    let delta = subtract(point, origin)?;
    let distance = delta[0].hypot(delta[1]);
    if !distance.is_finite() {
        return None;
    }
    *scale = scale.max(distance);
    Some(())
}

fn adaptive_moments(
    curve: &Curve,
    origin: [f64; 2],
    from: f64,
    to: f64,
    absolute_tolerance: (f64, f64, f64),
    depth: u8,
    budget: &mut usize,
) -> Option<(f64, f64, f64)> {
    let middle = 0.5 * (from + to);
    let whole = gauss_moments(curve, origin, from, to, budget)?;
    let left = gauss_moments(curve, origin, from, middle, budget)?;
    let right = gauss_moments(curve, origin, middle, to, budget)?;
    let split = add_moments(left, right);
    if moments_close(split, whole, absolute_tolerance) {
        return Some(split);
    }
    if depth >= MAX_ADAPTIVE_DEPTH {
        return None;
    }
    let half_tolerance = (
        absolute_tolerance.0 * 0.5,
        absolute_tolerance.1 * 0.5,
        absolute_tolerance.2 * 0.5,
    );
    let refined_left = adaptive_moments(
        curve,
        origin,
        from,
        middle,
        half_tolerance,
        depth + 1,
        budget,
    )?;
    let refined_right = adaptive_moments(
        curve,
        origin,
        middle,
        to,
        half_tolerance,
        depth + 1,
        budget,
    )?;
    Some(add_moments(refined_left, refined_right))
}

fn moments_close(
    refined: (f64, f64, f64),
    coarse: (f64, f64, f64),
    absolute_tolerance: (f64, f64, f64),
) -> bool {
    [
        (refined.0, coarse.0, absolute_tolerance.0),
        (refined.1, coarse.1, absolute_tolerance.1),
        (refined.2, coarse.2, absolute_tolerance.2),
    ]
    .into_iter()
    .all(|(fine, coarse, absolute)| {
        (fine - coarse).abs() <= absolute + QUADRATURE_RELATIVE_TOLERANCE * fine.abs()
    })
}

fn gauss_moments(
    curve: &Curve,
    origin: [f64; 2],
    from: f64,
    to: f64,
    budget: &mut usize,
) -> Option<(f64, f64, f64)> {
    if *budget < NODES.len() {
        return None;
    }
    *budget -= NODES.len();
    let half = 0.5 * (to - from);
    let middle = 0.5 * (from + to);
    let mut total = (0.0, 0.0, 0.0);
    for (node, weight) in NODES {
        let parameter = middle + half * node;
        let point = subtract(curve.point_at(parameter), origin)?;
        let tangent = finite_point(curve.tangent_at(parameter))?;
        let contribution = (
            0.5 * (point[0] * tangent[1] - point[1] * tangent[0]),
            0.5 * point[0] * point[0] * tangent[1],
            -0.5 * point[1] * point[1] * tangent[0],
        );
        let weighted = (
            half * weight * contribution.0,
            half * weight * contribution.1,
            half * weight * contribution.2,
        );
        total = add_moments(total, weighted);
    }
    moments_are_finite(total).then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::polyline::{Polyline, PolylineVertex};
    use crate::geom2d::{Arc, Circle, Ellipse, EllipseArc, Line, NurbsCurve};
    use std::f64::consts::{FRAC_PI_2, PI};

    fn circle(centre: [f64; 2], radius: f64) -> Curve {
        Curve::Circle(Circle { centre, radius })
    }

    #[test]
    fn a_circle_encloses_pi_r_squared() {
        for centre in [[0.0, 0.0], [100.0, -250.0]] {
            for radius in [0.5, 7.0, 1_000.0] {
                let area = circle(centre, radius).enclosed_area();
                let expected = PI * radius * radius;
                assert!(
                    (area - expected).abs() < 1e-9 * expected,
                    "centre {centre:?} r {radius}: {area} vs {expected}"
                );
            }
        }
    }

    #[test]
    fn a_circle_beats_the_polygon_that_approximates_it() {
        // The reason this exists rather than measuring a tessellation: at the
        // density a drawing renders at, the polygon is visibly short.
        let curve = circle([0.0, 0.0], 1.0);
        let sampled = crate::geom2d::signed_area(&curve.tessellate(20.0));
        assert!(sampled < PI - 1e-4, "the polygon should read short: {sampled}");
        assert!((curve.enclosed_area() - PI).abs() < 1e-12);
    }

    #[test]
    fn a_square_given_as_a_closed_polyline_measures_its_side_squared() {
        let square = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });
        assert!((square.enclosed_area() - 100.0).abs() < 1e-9);
    }

    #[test]
    fn an_open_polyline_is_closed_by_its_own_chord() {
        // The same square with the last edge left off. What a caller means by
        // "the area of this" is the region, so the chain is closed.
        let three_sides = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: false,
        });
        assert!((three_sides.enclosed_area() - 100.0).abs() < 1e-9);
        assert!((three_sides.chord_closed_area().unwrap() - 100.0).abs() < 1e-9);
        let centroid = three_sides.chord_closed_centroid().unwrap();
        assert!((centroid[0] - 5.0).abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - 5.0).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn a_half_disk_arc_has_the_exact_area_centroid() {
        let half_circle = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 10.0,
            start_angle: 0.0,
            end_angle: PI,
        });
        let centroid = half_circle.chord_closed_centroid().unwrap();

        assert!((half_circle.chord_closed_area().unwrap() - PI * 50.0).abs() < 1e-12);
        assert!(centroid[0].abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - 40.0 / (3.0 * PI)).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn a_remote_rational_quarter_circle_keeps_its_source_area_centroid() {
        let centre = [1_000_000_000.0, -1_000_000_000.0];
        let radius = 100.0;
        let curve = Curve::Nurbs(
            NurbsCurve::new_strict(
                2,
                vec![
                    [centre[0] + radius, centre[1]],
                    [centre[0] + radius, centre[1] + radius],
                    [centre[0], centre[1] + radius],
                ],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                vec![1.0, 0.5_f64.sqrt(), 1.0],
            )
            .unwrap(),
        );
        let expected_area = radius * radius * (PI / 2.0 - 1.0) / 2.0;
        let centroid_distance =
            4.0 * radius * (PI / 4.0).sin().powi(3) / (3.0 * (PI / 2.0 - 1.0));
        let offset = centroid_distance / 2.0_f64.sqrt();
        let area = curve.chord_closed_area().unwrap();
        let centroid = curve.chord_closed_centroid().unwrap();

        assert!((area - expected_area).abs() < 1e-7, "{area} vs {expected_area}");
        assert!((centroid[0] - (centre[0] + offset)).abs() < 1e-5, "{centroid:?}");
        assert!((centroid[1] - (centre[1] + offset)).abs() < 1e-5, "{centroid:?}");
    }

    #[test]
    fn a_remote_closed_degree_one_rational_spline_uses_exact_span_moments() {
        let origin = [1_000_000_000.0, -1_000_000_000.0];
        let curve = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![
                    origin,
                    [origin[0] + 4.0, origin[1]],
                    [origin[0], origin[1] + 6.0],
                    origin,
                ],
                vec![0.0, 0.0, 1.0 / 3.0, 2.0 / 3.0, 1.0, 1.0],
                vec![1_000_000.0, 1.0, 0.001, 1_000_000.0],
            )
            .unwrap(),
        );

        assert!((curve.enclosed_area() - 12.0).abs() < 1e-12);
        let centroid = curve.enclosed_centroid().unwrap();
        assert!((centroid[0] - (origin[0] + 4.0 / 3.0)).abs() < 1e-6, "{centroid:?}");
        assert!((centroid[1] - (origin[1] + 2.0)).abs() < 1e-6, "{centroid:?}");
    }

    #[test]
    fn chord_closed_methods_do_not_close_an_open_polyline_twice() {
        let triangle = Curve::Polyline(Polyline {
            vertices: [[3.0, 4.0], [5.0, 4.0], [5.0, 7.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: false,
        });

        // Its vertices form a right triangle with legs 2 and 3, so the area is 3.
        assert!((triangle.enclosed_area() - 3.0).abs() < 1e-12);
        assert!((triangle.chord_closed_area().unwrap() - 3.0).abs() < 1e-12);
        let centroid = triangle.chord_closed_centroid().unwrap();
        assert!((centroid[0] - 13.0 / 3.0).abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - 5.0).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn a_bulge_adds_its_own_bite_rather_than_its_chord() {
        // A square whose top edge bulges out into a half circle of radius 5.
        let mut vertices: Vec<PolylineVertex> =
            [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect();
        vertices[2].bulge = 1.0; // from (10,10) to (0,10), bulging up
        let curve = Curve::Polyline(Polyline {
            vertices,
            closed: true,
        });
        let expected = 100.0 + PI * 25.0 / 2.0;
        assert!(
            (curve.enclosed_area() - expected).abs() < 1e-9,
            "{} vs {expected}",
            curve.enclosed_area()
        );
    }

    #[test]
    fn the_sign_says_which_way_the_loop_runs() {
        let clockwise = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });
        assert!(clockwise.enclosed_area() < 0.0);
        assert!((clockwise.enclosed_area() + 100.0).abs() < 1e-9);
    }

    #[test]
    fn an_ellipse_encloses_pi_a_b() {
        let ellipse = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [3.0, -4.0],
                major_radius: 20.0,
                minor_radius: 5.0,
                major_axis: [0.6, 0.8],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let expected = PI * 20.0 * 5.0;
        assert!(
            (ellipse.enclosed_area() - expected).abs() < 1e-6 * expected,
            "{} vs {expected}",
            ellipse.enclosed_area()
        );
    }

    #[test]
    fn a_half_circle_arc_contributes_its_sector_plus_the_chord_triangle() {
        // Closing a half circle with its own diameter gives a half disc.
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 10.0,
            start_angle: 0.0,
            end_angle: PI,
        });
        let closing = Curve::Line(Line {
            start: [-10.0, 0.0],
            end: [10.0, 0.0],
        });
        let total = arc.enclosed_area() + closing.enclosed_area();
        let expected = PI * 100.0 / 2.0;
        assert!((total - expected).abs() < 1e-9, "{total} vs {expected}");
    }

    #[test]
    fn the_pieces_of_a_boundary_add_up_to_the_whole() {
        // The property the whole approach rests on: a boundary assembled out
        // of separate entities is measured by summing them.
        let quarter = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 4.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let up = Curve::Line(Line {
            start: [0.0, 4.0],
            end: [0.0, 0.0],
        });
        let out = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [4.0, 0.0],
        });
        let total = quarter.enclosed_area() + up.enclosed_area() + out.enclosed_area();
        assert!((total - PI * 16.0 / 4.0).abs() < 1e-9, "{total}");
    }

    #[test]
    fn an_unbounded_curve_encloses_nothing() {
        let ray = Curve::Ray(crate::geom2d::Ray {
            origin: [1.0, 2.0],
            direction: [3.0, 4.0],
        });
        assert_eq!(ray.enclosed_area(), 0.0);
    }

    #[test]
    fn a_spline_tracing_a_circle_encloses_the_circle() {
        // Four rational quarters make a NURBS circle of radius 100; one of
        // them plus the two radii closes a quarter disc.
        let weight = std::f64::consts::FRAC_PI_4.cos();
        let quarter = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                Some(vec![1.0, weight, 1.0]),
            )
            .unwrap(),
        );
        let back = Curve::Line(Line {
            start: [0.0, 100.0],
            end: [0.0, 0.0],
        });
        let out = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [100.0, 0.0],
        });
        let total = quarter.enclosed_area() + back.enclosed_area() + out.enclosed_area();
        let expected = PI * 10_000.0 / 4.0;
        assert!(
            (total - expected).abs() < 1e-9 * expected,
            "{total} vs {expected}"
        );
    }

    #[test]
    fn survey_coordinates_measure_the_same_area() {
        let local = circle([0.0, 0.0], 50.0).enclosed_area();
        let remote = circle([512_345.678, 4_512_345.678], 50.0).enclosed_area();
        // The remote form subtracts two numbers around 10^12, so it cannot be
        // exact — but it must still land on the right answer to a part in a
        // billion rather than losing the area entirely.
        assert!(
            (local - remote).abs() < 1e-6 * local,
            "{local} vs {remote}"
        );
    }

    #[test]
    fn a_translated_unit_square_retains_its_area_and_centroid() {
        let origin = [1_000_000_000_000.0, -1_000_000_000_000.0];
        let square = Curve::Polyline(Polyline {
            vertices: [
                origin,
                [origin[0] + 1.0, origin[1]],
                [origin[0] + 1.0, origin[1] + 1.0],
                [origin[0], origin[1] + 1.0],
            ]
            .into_iter()
            .map(|position| PolylineVertex {
                position,
                bulge: 0.0,
            })
            .collect(),
            closed: true,
        });

        assert!((square.enclosed_area() - 1.0).abs() < 1e-12);
        let centroid = square.enclosed_centroid().unwrap();
        assert!((centroid[0] - (origin[0] + 0.5)).abs() < 1e-4, "{centroid:?}");
        assert!((centroid[1] - (origin[1] + 0.5)).abs() < 1e-4, "{centroid:?}");
    }

    #[test]
    fn a_concave_polygon_has_its_area_weighted_centroid() {
        // A 3×3 square with the upper-right 2×2 square removed. The remaining
        // area is 5 and its first moments put the centroid at (1.1, 1.1).
        let curve = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [3.0, 0.0], [3.0, 1.0], [1.0, 1.0], [1.0, 3.0], [0.0, 3.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });

        assert!((curve.enclosed_area() - 5.0).abs() < 1e-12);
        let centroid = curve.enclosed_centroid().unwrap();
        assert!((centroid[0] - 1.1).abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - 1.1).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn a_small_scaled_square_keeps_its_area_and_centroid() {
        let scale = 1e-6;
        let curve = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [scale, 0.0], [scale, scale], [0.0, scale]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });

        assert!((curve.enclosed_area() - scale * scale).abs() < 1e-27);
        let centroid = curve.enclosed_centroid().unwrap();
        assert!((centroid[0] - scale * 0.5).abs() < 1e-15, "{centroid:?}");
        assert!((centroid[1] - scale * 0.5).abs() < 1e-15, "{centroid:?}");
    }

    #[test]
    fn an_arc_bulged_closed_polyline_uses_the_exact_semidisc_centroid() {
        let mut vertices: Vec<PolylineVertex> =
            [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect();
        vertices[2].bulge = 1.0;
        let curve = Curve::Polyline(Polyline {
            vertices,
            closed: true,
        });

        let area = 100.0 + 25.0 * PI / 2.0;
        let first_y = 500.0 + 125.0 * PI + 250.0 / 3.0;
        let centroid = curve.enclosed_centroid().unwrap();
        assert!((curve.enclosed_area() - area).abs() < 1e-12);
        assert!((centroid[0] - 5.0).abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - first_y / area).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn zero_area_and_nonfinite_closed_curves_have_no_centroid() {
        let collapsed = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [1.0, 0.0], [2.0, 0.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });
        let nonfinite = circle([f64::NAN, 0.0], 1.0);

        assert_eq!(collapsed.enclosed_centroid(), None);
        assert_eq!(nonfinite.enclosed_centroid(), None);
        assert!(nonfinite.enclosed_area().is_nan());
    }

    #[test]
    fn a_self_crossing_polyline_reports_its_signed_winding_centroid() {
        // The bow-tie crosses itself and has a nonzero algebraic area. Its
        // centroid follows the signed Green moments; face decomposition and
        // fill-rule selection belong to the topology layer.
        let crossing = Curve::Polyline(Polyline {
            vertices: [[0.0, 0.0], [4.0, 4.0], [0.0, 3.0], [3.0, 0.0]]
                .into_iter()
                .map(|position| PolylineVertex {
                    position,
                    bulge: 0.0,
                })
                .collect(),
            closed: true,
        });

        assert!((crossing.enclosed_area() - 1.5).abs() < 1e-12);
        let centroid = crossing.enclosed_centroid().unwrap();
        assert!((centroid[0] - 7.0 / 3.0).abs() < 1e-12, "{centroid:?}");
        assert!((centroid[1] - 19.0 / 3.0).abs() < 1e-12, "{centroid:?}");
    }

    #[test]
    fn a_discontinuous_spline_is_measured_span_by_span_without_bridging_the_jump() {
        // Two straight spans with a true jump at t = 0.5: (3,0) to (1,20), then
        // (1,0) to (2,1). Each span's own Green contribution is 30 and 1/2. A
        // span read through the right-limit point would end at (1,0) instead,
        // giving 0 for the first span, so the total would be 1/2.
        let curve = Curve::Nurbs(
            NurbsCurve::new_strict(
                1,
                vec![[3.0, 0.0], [1.0, 20.0], [1.0, 0.0], [2.0, 1.0]],
                vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
                vec![1.0; 4],
            )
            .unwrap(),
        );
        let area = curve.enclosed_area();
        assert!((area - 30.5).abs() < 1e-12, "area {area}");
    }
}
