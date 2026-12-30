//! Measuring along a curve, and finding the place a measurement lands.
//!
//! Every operation that spaces something evenly along a curve needs this:
//! DIVIDE and MEASURE placing points, an array laying copies along a path, a
//! linetype stepping its dash pattern, a leader deciding where its arrowhead
//! sits. All of them ask the same two questions — how long is this, and where
//! am I after travelling *d* along it — and neither is answerable from the
//! parameter alone.
//!
//! # Why the parameter is not the distance
//!
//! For a line, a circle and a circular arc the two are proportional, which is
//! why a per-type implementation can get away with treating them as the same
//! thing until it meets an ellipse or a spline. There they part company
//! sharply: an ellipse's parameter runs fastest near the ends of its minor
//! axis and slowest near the major, so points placed at even parameters bunch
//! up at the tight ends. A spline's parameter is whatever its knot vector
//! says, which need not be related to length at all.
//!
//! # How
//!
//! Where a closed form exists it is used — a line, a circle, a circular arc
//! and each span of a polyline all have one, exactly.
//!
//! Where none does, the length is `∫‖C′(t)‖ dt`, integrated by an adaptive
//! five-point Gauss–Legendre rule. NURBS integration is split at source knot
//! spans; each panel is compared with its two half-panels against relative
//! and geometry-scaled absolute tolerances. A fixed depth and evaluation
//! budget make failure finite: unresolved or nonfinite integration returns
//! `NaN`. The inverse — the parameter at a given distance — then uses
//! bisection over integrated lengths, which cannot diverge where the curve
//! nearly stops.

use super::curve::{Arc, Circle, Curve, EllipseArc};
use super::polyline::Polyline;
use super::vec::Vec2;
use std::f64::consts::TAU;

/// Abscissae and weights of the five-point Gauss–Legendre rule on `[-1, 1]`.
///
/// Exact for polynomials up to degree nine. The speed `‖C′(t)‖` is not a
/// polynomial — the square root sees to that — but it is smooth, and the
/// error falls off fast enough that the subdivision below carries the rest.
const NODES: [(f64, f64); 5] = [
    (-0.906_179_845_938_664, 0.236_926_885_056_189),
    (-0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.0, 0.568_888_888_888_889),
    (0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.906_179_845_938_664, 0.236_926_885_056_189),
];

/// Adaptive five-point integration limits. The estimator compares a panel
/// with its two half-panels; exhausting either limit returns `NaN` rather
/// than a plausible-looking partial length.
const MAX_ADAPTIVE_DEPTH: u8 = 12;
const MAX_QUADRATURE_EVALUATIONS: usize = 200_000;
const QUADRATURE_RELATIVE_TOLERANCE: f64 = 2e-12;
/// Samples per knot span when looking for a speed cusp, and the speed, as a
/// fraction of the span's peak speed, below which a local minimum is one.
const CUSP_SAMPLES: usize = 16;
const CUSP_RELATIVE_SPEED: f64 = 1e-3;
/// Equal parameter pieces whose lengths make the table an inverse searches.
const LENGTH_TABLE_PIECES: usize = 64;

impl Curve {
    /// The derivative with respect to the curve's own `0..=1` parameter.
    ///
    /// The direction of travel, with the magnitude that makes
    /// `∫‖tangent‖ dt` over `0..=1` the curve's length. Zero only where the
    /// curve genuinely stops — a collapsed segment, a zero-radius arc.
    pub fn tangent_at(&self, t: f64) -> [f64; 2] {
        match self {
            Self::Line(line) => line.direction(),
            Self::Ray(ray) => ray.direction,
            Self::XLine(line) => line.direction,
            Self::Circle(circle) => {
                let angle = t * TAU;
                [
                    -circle.radius * angle.sin() * TAU,
                    circle.radius * angle.cos() * TAU,
                ]
            }
            Self::Arc(arc) => {
                let sweep = arc.sweep();
                let angle = super::angle::normalize_angle(arc.start_angle) + t * sweep;
                [
                    -arc.radius * angle.sin() * sweep,
                    arc.radius * angle.cos() * sweep,
                ]
            }
            Self::Ellipse(arc) => {
                let sweep = arc.sweep();
                let parameter = arc.start_parameter + t * sweep;
                let ellipse = &arc.ellipse;
                let (nx, ny) = (ellipse.major_axis[0], ellipse.major_axis[1]);
                // d/dt (centre + a·cos·major + b·sin·minor), with the minor
                // direction being the major turned a quarter counter-clockwise.
                let along = -ellipse.major_radius * parameter.sin() * sweep;
                let across = ellipse.minor_radius * parameter.cos() * sweep;
                [along * nx - across * ny, along * ny + across * nx]
            }
            Self::Polyline(polyline) => {
                let segments = self.segments();
                let count = segments.len();
                if count == 0 {
                    return [0.0, 0.0];
                }
                // A polyline shares its parameter out evenly between its
                // segments, so each one's own tangent is scaled by how many
                // there are.
                let scaled = (t.clamp(0.0, 1.0) * count as f64).min(count as f64 - 1e-12);
                let index = (scaled.floor() as usize).min(count - 1);
                let within = scaled - index as f64;
                // A clockwise bulge is stored as a counter-clockwise arc from
                // its end vertex back to its start, so travel runs against the
                // arc's own parameter and its tangent flips.
                let local = if polyline.segment_arc(index).is_some_and(|arc| arc.sweep < 0.0) {
                    let arc = segments[index].tangent_at(1.0 - within);
                    [-arc[0], -arc[1]]
                } else {
                    segments[index].tangent_at(within)
                };
                [local[0] * count as f64, local[1] * count as f64]
            }
            Self::Nurbs(curve) => curve.derivative_at(t),
        }
    }

    /// The curve's length.
    ///
    /// Infinite for a ray or a construction line, which is the honest answer
    /// and the one that keeps a caller from spacing points along something
    /// unbounded. Nonfinite source geometry or integration that reaches its
    /// bounded error-policy limit returns `NaN`.
    pub fn length(&self) -> f64 {
        match self {
            Self::Line(line) => line.length(),
            Self::Ray(_) | Self::XLine(_) => f64::INFINITY,
            Self::Circle(circle) => circle.radius.abs() * TAU,
            Self::Arc(arc) => arc.radius.abs() * arc.sweep().abs(),
            Self::Ellipse(_) | Self::Nurbs(_) => self.length_between(0.0, 1.0),
            Self::Polyline(polyline) => polyline_lengths(self, polyline).total,
        }
    }

    /// The length of the stretch between two parameters.
    ///
    /// Negative when `to` comes before `from`, so it composes.
    pub fn length_to(&self, t: f64) -> f64 {
        self.length_between(0.0, t)
    }

    fn length_between(&self, from: f64, to: f64) -> f64 {
        if to < from {
            return -self.length_between(to, from);
        }
        match self {
            // The proportional cases, where a fraction of the parameter is
            // the same fraction of the length.
            Self::Line(_)
            | Self::Circle(_)
            | Self::Arc(_)
            | Self::Ray(_)
            | Self::XLine(_) => self.length() * (to - from),
            Self::Polyline(polyline) => {
                let table = polyline_lengths(self, polyline);
                table.at(to) - table.at(from)
            }
            Self::Nurbs(nurbs) if nurbs.degree() == 1 => {
                nurbs_linear_length(self, from, to).unwrap_or(f64::NAN)
            }
            Self::Ellipse(_) | Self::Nurbs(_) => {
                integrate_curve_length(self, from, to).unwrap_or(f64::NAN)
            }
        }
    }

    /// The parameter at arc length `distance` from the start.
    ///
    /// Clamped to the curve: a distance past the end reports `1`, a negative
    /// one reports `0`. A caller that needs to know it ran off the end should
    /// compare against [`length`](Self::length) first.
    pub fn parameter_at_distance(&self, distance: f64) -> f64 {
        // A NaN distance is no distance at all: it has no parameter.
        if distance.is_nan() {
            return f64::NAN;
        }
        let total = self.length();
        // NaN needs naming: it compares false against everything, so a
        // length test alone would let a degenerate curve through.
        if total.is_nan() || total <= 0.0 {
            return 0.0;
        }
        if distance <= 0.0 {
            return 0.0;
        }
        if total.is_finite() && distance >= total {
            return 1.0;
        }
        if let Self::Nurbs(nurbs) = self {
            if nurbs.degree() == 1 {
                if let Some(endpoints) = nurbs.one_sided_discontinuity_endpoints() {
                    for (parameter, _, _) in endpoints {
                        if distance == self.length_to(parameter) {
                            // The source parameter is right-continuous at
                            // this zero-distance jump. Preserve that exact
                            // seam identity instead of a bisection neighbor.
                            return parameter;
                        }
                    }
                }
            }
        }
        match self {
            Self::Line(_) | Self::Circle(_) | Self::Arc(_) => distance / total,
            // Unbounded, so the parameter is not a fraction of anything: one
            // unit of it advances by the direction vector's own length.
            Self::Ray(_) | Self::XLine(_) => {
                let step = Vec2::from(self.tangent_at(0.0)).length();
                if step > 0.0 {
                    distance / step
                } else {
                    0.0
                }
            }
            Self::Polyline(polyline) => polyline_lengths(self, polyline).parameter_at(distance),
            Self::Ellipse(_) | Self::Nurbs(_) => self
                .parameter_from_length_table(distance)
                .unwrap_or_else(|| self.parameter_by_bisection(distance)),
        }
    }

    /// The parameter at `distance` from the start, from a table of the lengths
    /// of [`LENGTH_TABLE_PIECES`] equal parameter pieces, each integrated once.
    /// The piece holding `distance` is then bisected on its own length, so an
    /// inverse costs one small integration per step rather than one from the
    /// start of the curve. `None` when a piece does not integrate.
    fn parameter_from_length_table(&self, distance: f64) -> Option<f64> {
        let pieces = LENGTH_TABLE_PIECES;
        let mut cumulative = Vec::with_capacity(pieces + 1);
        cumulative.push(0.0);
        for index in 0..pieces {
            let piece = self.length_between(
                index as f64 / pieces as f64,
                (index + 1) as f64 / pieces as f64,
            );
            if !piece.is_finite() {
                return None;
            }
            cumulative.push(cumulative[index] + piece);
        }
        // The first table entry at or past the distance closes its piece.
        let closing = cumulative.partition_point(|&length| length < distance).clamp(1, pieces);
        let base = cumulative[closing - 1];
        let start = (closing - 1) as f64 / pieces as f64;
        let (mut low, mut high) = (start, closing as f64 / pieces as f64);
        for _ in 0..60 {
            let middle = 0.5 * (low + high);
            // The length from the piece's start, so the table's base still holds.
            if base + self.length_between(start, middle) < distance {
                low = middle;
            } else {
                high = middle;
            }
        }
        Some(0.5 * (low + high))
    }

    /// Bisection on the cumulative length over the whole curve. The speed drops
    /// towards zero at a cusp or a repeated control point, and a Newton step
    /// divided by it would walk off the curve.
    fn parameter_by_bisection(&self, distance: f64) -> f64 {
        let (mut low, mut high) = (0.0f64, 1.0f64);
        for _ in 0..60 {
            let middle = 0.5 * (low + high);
            if self.length_between(0.0, middle) < distance {
                low = middle;
            } else {
                high = middle;
            }
        }
        0.5 * (low + high)
    }

    /// The point at arc length `distance` from the start.
    pub fn point_at_distance(&self, distance: f64) -> [f64; 2] {
        self.point_at(self.parameter_at_distance(distance))
    }
}

/// Five-point Gauss–Legendre on `[from, to]` of the curve's speed.
fn gauss_speed(curve: &Curve, from: f64, to: f64, budget: &mut usize) -> Option<f64> {
    if *budget < NODES.len() {
        return None;
    }
    *budget -= NODES.len();
    let half = 0.5 * (to - from);
    let middle = 0.5 * (to + from);
    let length = half
        * NODES
        .iter()
        .map(|(node, weight)| {
            let tangent = curve.tangent_at(middle + half * node);
            if tangent.iter().any(|value| !value.is_finite()) {
                return f64::NAN;
            }
            weight * Vec2::from(tangent).length()
        })
        .sum::<f64>();
    length.is_finite().then_some(length)
}

/// Splits integration intervals of a spline at its speed cusps, the interior
/// parameters where `‖C′‖` touches zero. Adaptive quadrature cannot resolve a
/// speed that dips to a point inside a panel (the panel error falls as O(h²)
/// against an O(h) tolerance), so each cusp becomes an interval endpoint and
/// both sides are integrated as smooth pieces. Other curves pass through.
pub(super) fn split_at_speed_cusps(curve: &Curve, intervals: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    if !matches!(curve, Curve::Nurbs(_)) {
        return intervals;
    }
    let mut split = Vec::with_capacity(intervals.len());
    for (from, to) in intervals {
        let mut cuts = vec![from];
        cuts.extend(speed_cusps(curve, from, to));
        cuts.push(to);
        split.extend(cuts.windows(2).map(|pair| (pair[0], pair[1])));
    }
    split
}

/// The interior zeros of the speed in `(from, to)`, found by sampling the
/// speed and refining each sampled local minimum below the cutoff with a
/// golden-section search.
fn speed_cusps(curve: &Curve, from: f64, to: f64) -> Vec<f64> {
    let speed = |t: f64| Vec2::from(curve.tangent_at(t)).length();
    let parameters: Vec<f64> = (0..=CUSP_SAMPLES)
        .map(|index| from + (to - from) * index as f64 / CUSP_SAMPLES as f64)
        .collect();
    let speeds: Vec<f64> = parameters.iter().map(|&t| speed(t)).collect();
    let peak = speeds.iter().copied().fold(0.0_f64, f64::max);
    if !(peak.is_finite() && peak > 0.0) {
        return Vec::new();
    }
    let cutoff = CUSP_RELATIVE_SPEED * peak;
    let inverse_golden = (5f64.sqrt() - 1.0) / 2.0;
    let mut cusps = Vec::new();
    for index in 1..CUSP_SAMPLES {
        // Every sampled local minimum is refined: a cusp between two samples
        // is only ever seen as a neighbour's dip.
        if speeds[index] > speeds[index - 1] || speeds[index] > speeds[index + 1] {
            continue;
        }
        let (mut low, mut high) = (parameters[index - 1], parameters[index + 1]);
        for _ in 0..60 {
            let left = high - inverse_golden * (high - low);
            let right = low + inverse_golden * (high - low);
            if speed(left) < speed(right) {
                high = right;
            } else {
                low = left;
            }
        }
        let cusp = 0.5 * (low + high);
        if cusp > from && cusp < to && speed(cusp) <= cutoff {
            cusps.push(cusp);
        }
    }
    cusps.sort_by(f64::total_cmp);
    cusps.dedup();
    cusps
}

fn integrate_curve_length(curve: &Curve, from: f64, to: f64) -> Option<f64> {
    if !from.is_finite() || !to.is_finite() || to < from {
        return None;
    }
    if to == from {
        return Some(0.0);
    }
    let source = locally_translated_nurbs(curve)?;
    let scale = length_scale(&source)?;
    let absolute_tolerance = scale * QUADRATURE_RELATIVE_TOLERANCE;
    if !absolute_tolerance.is_finite() {
        return None;
    }
    let intervals = split_at_speed_cusps(&source, length_intervals(&source, from, to)?);
    let total_span = to - from;
    let mut budget = MAX_QUADRATURE_EVALUATIONS;
    let mut total = 0.0;
    for (lower, upper) in intervals {
        let local_tolerance = absolute_tolerance * ((upper - lower) / total_span);
        total += adaptive_length(
            &source,
            lower,
            upper,
            local_tolerance,
            0,
            &mut budget,
        )?;
    }
    total.is_finite().then_some(total)
}

fn locally_translated_nurbs(curve: &Curve) -> Option<Curve> {
    let Curve::Nurbs(nurbs) = curve else {
        return Some(curve.clone());
    };
    let anchor = *nurbs.control_points().first()?;
    let controls = nurbs
        .control_points()
        .iter()
        .map(|point| {
            let local = [point[0] - anchor[0], point[1] - anchor[1]];
            local.iter().all(|value| value.is_finite()).then_some(local)
        })
        .collect::<Option<Vec<_>>>()?;
    Some(Curve::Nurbs(super::nurbs::NurbsCurve::new_strict(
        nurbs.degree(),
        controls,
        nurbs.knots().to_vec(),
        nurbs.weights().to_vec(),
    )?))
}

/// A degree-one NURBS is a sequence of straight segments. Rational weights
/// change only the parameter speed within each segment, so measuring the
/// source span endpoints gives its exact geometric length.
fn nurbs_linear_length(curve: &Curve, from: f64, to: f64) -> Option<f64> {
    if from == to {
        return Some(0.0);
    }
    let source = locally_translated_nurbs(curve)?;
    let intervals = length_intervals(&source, from, to)?;
    let Curve::Nurbs(nurbs) = &source else {
        return None;
    };
    let endpoints = nurbs.one_sided_discontinuity_endpoints()?;
    let mut total = 0.0;
    for (lower, upper) in intervals {
        let start = Vec2::from(endpoints.iter()
            .find(|(parameter, _, _)| *parameter == lower)
            .map(|(_, _, right)| *right)
            .unwrap_or_else(|| source.point_at(lower)));
        let end = Vec2::from(endpoints.iter()
            .find(|(parameter, _, _)| *parameter == upper)
            .map(|(_, left, _)| *left)
            .unwrap_or_else(|| source.point_at(upper)));
        let length = start.distance(end);
        if !length.is_finite() {
            return None;
        }
        total += length;
    }
    total.is_finite().then_some(total)
}

fn length_scale(curve: &Curve) -> Option<f64> {
    let scale = match curve {
        Curve::Ellipse(arc) => {
            let axis = arc.ellipse.major_axis[0].hypot(arc.ellipse.major_axis[1]);
            axis * arc.sweep().abs()
                * arc
                    .ellipse
                    .major_radius
                    .abs()
                    .max(arc.ellipse.minor_radius.abs())
        }
        Curve::Nurbs(nurbs) => {
            let controls = nurbs.control_points();
            let polygon_length: f64 = controls
                .windows(2)
                .map(|pair| Vec2::from(pair[1]).distance(Vec2::from(pair[0])))
                .sum();
            let smallest_weight = nurbs
                .weights()
                .iter()
                .copied()
                .fold(f64::INFINITY, f64::min);
            let largest_weight = nurbs
                .weights()
                .iter()
                .copied()
                .fold(0.0f64, f64::max);
            polygon_length * largest_weight / smallest_weight
        }
        _ => 0.0,
    };
    scale.is_finite().then_some(scale)
}

fn length_intervals(curve: &Curve, from: f64, to: f64) -> Option<Vec<(f64, f64)>> {
    let mut boundaries = vec![from, to];
    if let Curve::Nurbs(nurbs) = curve {
        let (start, end) = nurbs.domain();
        let span = end - start;
        if !start.is_finite() || !end.is_finite() || !span.is_finite() || span <= 0.0 {
            return None;
        }
        boundaries.extend(
            nurbs.knots()[nurbs.degree()..=nurbs.control_points().len()]
                .iter()
                .map(|knot| (knot - start) / span)
                .filter(|parameter| parameter.is_finite() && *parameter > from && *parameter < to),
        );
    }
    boundaries.sort_by(f64::total_cmp);
    boundaries.dedup_by(|left, right| *left == *right);
    let intervals: Vec<_> = boundaries
        .windows(2)
        .filter_map(|pair| (pair[0] < pair[1]).then_some((pair[0], pair[1])))
        .collect();
    (!intervals.is_empty()).then_some(intervals)
}

fn adaptive_length(
    curve: &Curve,
    from: f64,
    to: f64,
    absolute_tolerance: f64,
    depth: u8,
    budget: &mut usize,
) -> Option<f64> {
    let middle = 0.5 * (from + to);
    let whole = gauss_speed(curve, from, to, budget)?;
    let left = gauss_speed(curve, from, middle, budget)?;
    let right = gauss_speed(curve, middle, to, budget)?;
    let split = left + right;
    if (split - whole).abs()
        <= absolute_tolerance + QUADRATURE_RELATIVE_TOLERANCE * split.abs()
    {
        return Some(split);
    }
    if depth >= MAX_ADAPTIVE_DEPTH {
        return None;
    }
    let refined_left = adaptive_length(
        curve,
        from,
        middle,
        absolute_tolerance * 0.5,
        depth + 1,
        budget,
    )?;
    let refined_right = adaptive_length(
        curve,
        middle,
        to,
        absolute_tolerance * 0.5,
        depth + 1,
        budget,
    )?;
    Some(refined_left + refined_right)
}

/// Cumulative length at each of a polyline's segment boundaries.
struct SegmentLengths {
    /// Running total, one entry per segment boundary; `0` first.
    cumulative: Vec<f64>,
    total: f64,
}

impl SegmentLengths {
    /// The length from the start to parameter `t`.
    fn at(&self, t: f64) -> f64 {
        let count = self.cumulative.len().saturating_sub(1);
        if count == 0 {
            return 0.0;
        }
        let t = t.clamp(0.0, 1.0);
        let scaled = t * count as f64;
        let index = (scaled.floor() as usize).min(count - 1);
        let within = scaled - index as f64;
        let span = self.cumulative[index + 1] - self.cumulative[index];
        self.cumulative[index] + span * within
    }

    /// The parameter at length `distance` from the start.
    fn parameter_at(&self, distance: f64) -> f64 {
        let count = self.cumulative.len().saturating_sub(1);
        if count == 0 || self.total.is_nan() || self.total <= 0.0 {
            return 0.0;
        }
        if distance.is_nan() {
            return f64::NAN;
        }
        let index = match self
            .cumulative
            .binary_search_by(|value| value.total_cmp(&distance))
        {
            Ok(hit) => hit.min(count),
            Err(after) => after.saturating_sub(1).min(count - 1),
        };
        let span = self.cumulative[index + 1] - self.cumulative[index];
        let within = if span > 0.0 {
            (distance - self.cumulative[index]) / span
        } else {
            0.0
        };
        ((index as f64 + within) / count as f64).clamp(0.0, 1.0)
    }
}

/// Each of a polyline's segments measured exactly — a straight span by its
/// chord, a bulged one by `r·θ`.
fn polyline_lengths(curve: &Curve, _polyline: &Polyline) -> SegmentLengths {
    let mut cumulative = vec![0.0];
    let mut total = 0.0;
    for segment in curve.segments() {
        total += segment.length();
        cumulative.push(total);
    }
    SegmentLengths { cumulative, total }
}

/// Bookkeeping so the closed forms above are reachable from one place.
impl Circle {
    /// The circumference.
    pub fn length(&self) -> f64 {
        self.radius.abs() * TAU
    }
}

impl Arc {
    /// The arc's length along the curve, `r·θ`.
    pub fn length(&self) -> f64 {
        self.radius.abs() * self.sweep().abs()
    }
}

impl EllipseArc {
    /// The arc's length, integrated — an ellipse has no closed form.
    pub fn length(&self) -> f64 {
        Curve::Ellipse(*self).length()
    }
}

#[cfg(test)]
mod tests {
    fn discontinuous_degree_one(weights: Vec<f64>) -> Curve {
        Curve::Nurbs(crate::geom2d::NurbsCurve::new_strict(1,
            vec![[0., 0.], [1., 20.], [1., 0.], [2., 1.]],
            vec![0., 0., 0.5, 0.5, 1., 1.], weights).unwrap())
    }

    #[test]
    fn full_multiplicity_length_uses_each_real_span_side() {
        let curve = discontinuous_degree_one(vec![1.; 4]);
        let (first, second) = (401_f64.sqrt(), 2_f64.sqrt());
        assert!((curve.length() - (first + second)).abs() < 1e-12);
        for (parameter, expected) in [(0., 0.), (0.25, first * 0.5),
            (0.5, first), (0.75, first + second * 0.5), (1., first + second)] {
            assert!((curve.length_to(parameter) - expected).abs() < 1e-12);
        }
        assert!((curve.length_between(0.25, 0.75) - (first + second) * 0.5).abs() < 1e-12);
        assert!((curve.length_between(0.75, 0.25) + (first + second) * 0.5).abs() < 1e-12);
    }

    #[test]
    fn distance_inverse_crosses_a_discontinuity_without_measuring_the_jump() {
        let curve = discontinuous_degree_one(vec![1.; 4]);
        let (first, second) = (401_f64.sqrt(), 2_f64.sqrt());
        for (distance, parameter, expected) in [(first * 0.5, 0.25, [0.5, 10.]),
            (first + second * 0.5, 0.75, [1.5, 0.5])] {
            assert!((curve.parameter_at_distance(distance) - parameter).abs() < 1e-12);
            let point = curve.point_at_distance(distance);
            assert!((point[0]-expected[0]).hypot(point[1]-expected[1]) < 1e-11);
        }
        let seam_length = curve.length_to(0.5);
        assert!((seam_length - first).abs() < 1e-12);
        assert_eq!(curve.parameter_at_distance(seam_length), 0.5);
        assert_eq!(curve.point_at_distance(seam_length), [1., 0.]);
        assert_eq!(curve.point_at_distance(-1.), [0., 0.]);
        assert_eq!(curve.point_at_distance(first + second + 1.), [2., 1.]);
        let non_dyadic_seam = 1. / 3.;
        let shifted = Curve::Nurbs(crate::geom2d::NurbsCurve::new_strict(1,
            vec![[0., 0.], [1., 20.], [1., 0.], [2., 1.]],
            vec![0., 0., non_dyadic_seam, non_dyadic_seam, 1., 1.], vec![1.; 4]).unwrap());
        let prefix = shifted.length_to(non_dyadic_seam);
        assert!((prefix - first).abs() < 1e-12);
        assert_eq!(shifted.parameter_at_distance(prefix), non_dyadic_seam);
        assert_eq!(shifted.point_at_distance(prefix), [1., 0.]);
    }

    #[test]
    fn rational_discontinuous_spans_keep_parameter_speed_in_distance_queries() {
        let curve = discontinuous_degree_one(vec![1., 2., 3., 1.]);
        let (first, second) = (401_f64.sqrt(), 2_f64.sqrt());
        assert!((curve.length() - first - second).abs() < 1e-12);
        assert!((curve.length_to(0.25) - first * 2. / 3.).abs() < 1e-12);
        assert!((curve.length_to(0.75) - first - second * 0.25).abs() < 1e-12);
        assert!((curve.length_between(0.25, 0.75) - first / 3. - second * 0.25).abs() < 1e-12);
        for (distance, parameter, expected) in [(first * 0.5, 1. / 6., [0.5, 10.]),
            (first + second * 0.5, 0.875, [1.5, 0.5])] {
            assert!((curve.parameter_at_distance(distance) - parameter).abs() < 1e-12);
            let point = curve.point_at_distance(distance);
            assert!((point[0]-expected[0]).hypot(point[1]-expected[1]) < 1e-11);
        }
    }
    use super::*;
    use crate::geom2d::polyline::PolylineVertex;
    use crate::geom2d::{Ellipse, Line, NurbsCurve};
    use std::f64::consts::{FRAC_PI_2, PI};

    /// Length measured by walking a very fine tessellation, for checking the
    /// analytic and integrated answers against something independent.
    fn walked(curve: &Curve, steps: usize) -> f64 {
        (0..steps)
            .map(|i| {
                let a = Vec2::from(curve.point_at(i as f64 / steps as f64));
                let b = Vec2::from(curve.point_at((i + 1) as f64 / steps as f64));
                a.distance(b)
            })
            .sum()
    }

    #[test]
    fn a_line_measures_its_own_span() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [3.0, 4.0],
        });
        assert!((line.length() - 5.0).abs() < 1e-12);
        assert_eq!(line.point_at_distance(2.5), [1.5, 2.0]);
        assert!((line.parameter_at_distance(1.25) - 0.25).abs() < 1e-12);
    }

    #[test]
    fn a_circle_and_an_arc_use_their_closed_forms() {
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 10.0,
        });
        assert!((circle.length() - TAU * 10.0).abs() < 1e-12);

        let arc = Curve::Arc(Arc {
            centre: [1.0, 2.0],
            radius: 4.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        assert!((arc.length() - 4.0 * FRAC_PI_2).abs() < 1e-12);
        // A quarter of the way along by distance is a quarter by angle.
        let quarter = arc.point_at_distance(arc.length() * 0.25);
        let expected = arc.point_at(0.25);
        assert!((quarter[0] - expected[0]).abs() < 1e-12);
    }

    #[test]
    fn an_ellipse_is_integrated_and_agrees_with_walking_it() {
        let ellipse = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 100.0,
                minor_radius: 40.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let integrated = ellipse.length();
        let stepped = walked(&ellipse, 200_000);
        assert!(
            (integrated - stepped).abs() < 1e-9 * stepped,
            "{integrated} vs {stepped}"
        );
    }

    #[test]
    fn an_ellipse_spaced_by_distance_is_not_spaced_by_parameter() {
        // The reason this module exists. On a 100 × 10 ellipse the two
        // answers are nowhere near each other.
        let ellipse = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 100.0,
                minor_radius: 10.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let total = ellipse.length();
        // Not at the quarters: an ellipse is symmetric about both axes, so a
        // quarter of its length falls exactly at a quarter of its parameter
        // whatever its proportions. That the two agree there to a part in a
        // million is a check on the integration, not a counter-example.
        let quarter = Vec2::from(ellipse.point_at_distance(total * 0.25));
        assert!(quarter.distance(Vec2::from(ellipse.point_at(0.25))) < 1e-9);

        // Between the quarters they part company badly.
        let by_distance = Vec2::from(ellipse.point_at_distance(total * 0.125));
        let by_parameter = Vec2::from(ellipse.point_at(0.125));
        let gap = by_distance.distance(by_parameter);
        assert!(gap > 10.0, "the two agreed to within {gap}");
    }

    #[test]
    fn even_spacing_really_is_even() {
        let ellipse = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [5.0, -3.0],
                major_radius: 60.0,
                minor_radius: 15.0,
                major_axis: [0.6, 0.8],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let total = ellipse.length();
        let step = total / 12.0;
        let points: Vec<Vec2> = (0..=12)
            .map(|i| Vec2::from(ellipse.point_at_distance(step * i as f64)))
            .collect();
        for pair in points.windows(2) {
            // Each gap is a chord rather than an arc, so it is a little
            // shorter than the step; what matters is that they agree.
            let chord = pair[0].distance(pair[1]);
            assert!(
                (chord - step).abs() < 0.05 * step,
                "chord {chord} against step {step}"
            );
        }
    }

    #[test]
    fn a_polyline_counts_its_bulges_rather_than_its_chords() {
        // Straight run of 100, then a half circle of radius 50.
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
        let expected = 100.0 + PI * 50.0;
        assert!(
            (polyline.length() - expected).abs() < 1e-9,
            "{} vs {expected}",
            polyline.length()
        );
        // Measuring by chords would have said 200 — the error this fixes.
        assert!(polyline.length() > 250.0);

        // Half way along by distance lands on the arc, not at the vertex.
        let middle = polyline.point_at_distance(expected * 0.5);
        assert!(middle[0] > 100.0, "{middle:?}");
    }

    #[test]
    fn a_polyline_walks_to_its_own_vertices() {
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex {
                    position: [0.0, 0.0],
                    bulge: 0.0,
                },
                PolylineVertex {
                    position: [30.0, 0.0],
                    bulge: 0.0,
                },
                PolylineVertex {
                    position: [30.0, 40.0],
                    bulge: 0.0,
                },
            ],
            closed: false,
        });
        assert!((polyline.length() - 70.0).abs() < 1e-12);
        let corner = polyline.point_at_distance(30.0);
        assert!((corner[0] - 30.0).abs() < 1e-9 && corner[1].abs() < 1e-9, "{corner:?}");
        let end = polyline.point_at_distance(70.0);
        assert!((end[1] - 40.0).abs() < 1e-9, "{end:?}");
    }

    #[test]
    fn a_spline_measures_the_curve_and_not_its_control_polygon() {
        // A rational quarter circle of radius 100: the length is known.
        let weight = std::f64::consts::FRAC_PI_4.cos();
        let curve = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                Some(vec![1.0, weight, 1.0]),
            )
            .unwrap(),
        );
        let expected = 100.0 * FRAC_PI_2;
        assert!(
            (curve.length() - expected).abs() < 1e-6 * expected,
            "{} vs {expected}",
            curve.length()
        );
        // The control polygon would have said 200.
        assert!(curve.length() < 190.0);
    }

    #[test]
    fn a_spline_walked_by_distance_stays_on_the_circle_it_traces() {
        let weight = std::f64::consts::FRAC_PI_4.cos();
        let curve = Curve::Nurbs(
            NurbsCurve::new(
                2,
                vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                Some(vec![1.0, weight, 1.0]),
            )
            .unwrap(),
        );
        let total = curve.length();
        for i in 0..=8 {
            let point = Vec2::from(curve.point_at_distance(total * i as f64 / 8.0));
            assert!((point.length() - 100.0).abs() < 1e-6, "{point:?}");
            // Equal distances are equal angles on a circle.
            let angle = point.angle();
            let expected = FRAC_PI_2 * i as f64 / 8.0;
            assert!((angle - expected).abs() < 1e-6, "{angle} vs {expected}");
        }
    }

    #[test]
    fn an_unbounded_curve_reports_an_infinite_length() {
        let ray = Curve::Ray(crate::geom2d::Ray {
            origin: [0.0, 0.0],
            direction: [3.0, 4.0],
        });
        assert!(ray.length().is_infinite());
        // But it can still be walked: five units along a 3-4-5 direction.
        let point = ray.point_at_distance(5.0);
        assert!((point[0] - 3.0).abs() < 1e-12 && (point[1] - 4.0).abs() < 1e-12);
    }

    #[test]
    fn distances_outside_the_curve_clamp_to_its_ends() {
        let line = Curve::Line(Line {
            start: [0.0, 0.0],
            end: [10.0, 0.0],
        });
        assert_eq!(line.point_at_distance(-5.0), [0.0, 0.0]);
        assert_eq!(line.point_at_distance(1000.0), [10.0, 0.0]);
    }

    #[test]
    fn a_collapsed_curve_has_nothing_to_measure() {
        let line = Curve::Line(Line {
            start: [7.0, 7.0],
            end: [7.0, 7.0],
        });
        assert_eq!(line.length(), 0.0);
        assert_eq!(line.parameter_at_distance(1.0), 0.0);
    }

    #[test]
    fn a_clockwise_bulge_tangent_follows_the_direction_of_travel() {
        // From (0,0) to (2,0) clockwise over the top of a unit circle centred
        // at (1,0): at (1,1) the path moves in +x with speed pi.
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex { position: [0.0, 0.0], bulge: -1.0 },
                PolylineVertex { position: [2.0, 0.0], bulge: 0.0 },
            ],
            closed: false,
        });
        let tangent = polyline.tangent_at(0.5);
        assert!((tangent[0] - PI).abs() < 1e-9 && tangent[1].abs() < 1e-9, "{tangent:?}");
        // Matches the derivative of the point as it moves along the path.
        let h = 1e-6;
        for t in [0.1, 0.5, 0.9] {
            let before = polyline.point_at(t - h);
            let after = polyline.point_at(t + h);
            let numeric = [(after[0] - before[0]) / (2.0 * h), (after[1] - before[1]) / (2.0 * h)];
            let analytic = polyline.tangent_at(t);
            assert!(
                (numeric[0] - analytic[0]).abs() < 1e-6 && (numeric[1] - analytic[1]).abs() < 1e-6,
                "t={t}: numeric {numeric:?} vs analytic {analytic:?}"
            );
        }
    }

    #[test]
    fn a_nan_distance_on_a_polyline_is_nan_rather_than_a_panic() {
        let polyline = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex { position: [0.0, 0.0], bulge: 0.0 },
                PolylineVertex { position: [3.0, 0.0], bulge: 0.0 },
                PolylineVertex { position: [3.0, 4.0], bulge: 0.0 },
            ],
            closed: false,
        });
        assert!(polyline.parameter_at_distance(f64::NAN).is_nan());
        assert!(polyline.point_at_distance(f64::NAN)[0].is_nan());
        assert_eq!(polyline.point_at_distance(f64::INFINITY), [3.0, 4.0]);
        assert_eq!(polyline.point_at_distance(-1.0), [0.0, 0.0]);
    }

    #[test]
    fn the_tangent_agrees_with_how_the_point_moves() {
        let curves = [
            Curve::Circle(Circle {
                centre: [1.0, 2.0],
                radius: 7.0,
            }),
            Curve::Arc(Arc {
                centre: [0.0, 0.0],
                radius: 3.0,
                start_angle: 0.5,
                end_angle: 2.0,
            }),
            Curve::Ellipse(EllipseArc {
                ellipse: Ellipse {
                    centre: [0.0, 0.0],
                    major_radius: 9.0,
                    minor_radius: 4.0,
                    major_axis: [0.6, 0.8],
                },
                start_parameter: 0.3,
                end_parameter: 2.9,
            }),
        ];
        for curve in curves {
            for i in 1..10 {
                let t = i as f64 / 10.0;
                let step = 1e-7;
                let before = Vec2::from(curve.point_at(t - step));
                let after = Vec2::from(curve.point_at(t + step));
                let numeric = (after - before) / (2.0 * step);
                let analytic = Vec2::from(curve.tangent_at(t));
                let scale = numeric.length().max(1.0);
                assert!(
                    (analytic - numeric).length() < 1e-4 * scale,
                    "t={t}: {analytic:?} vs {numeric:?}"
                );
            }
        }
    }

    #[test]
    fn survey_coordinates_measure_the_same_length() {
        let local = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [0.0, 0.0],
                major_radius: 30.0,
                minor_radius: 12.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        let remote = Curve::Ellipse(EllipseArc {
            ellipse: Ellipse {
                centre: [512_345.678, 4_512_345.678],
                major_radius: 30.0,
                minor_radius: 12.0,
                major_axis: [1.0, 0.0],
            },
            start_parameter: 0.0,
            end_parameter: TAU,
        });
        assert!((local.length() - remote.length()).abs() < 1e-9);
    }

    #[test]
    fn a_narrow_nonuniform_knot_span_still_contributes_its_full_length() {
        // Degree one traces two exact 100-unit line segments. The first span
        // occupies only 1e-6 of the parameter domain; uniform parameter panels
        // can step completely over it.
        let curve = Curve::Nurbs(
            crate::geom2d::NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0]],
                vec![0.0, 0.0, 1e-6, 1.0, 1.0],
                vec![1.0, 2.0, 1.0],
            )
            .unwrap(),
        );

        assert!((curve.length() - 200.0).abs() < 1e-9, "{}", curve.length());
    }

    #[test]
    fn a_highly_weighted_degree_one_nurbs_keeps_its_exact_segment_length() {
        let curve = Curve::Nurbs(
            crate::geom2d::NurbsCurve::new_strict(
                1,
                vec![[0.0, 0.0], [2.0, 0.0]],
                vec![0.0, 0.0, 1.0, 1.0],
                vec![1_000_000.0, 1.0],
            )
            .unwrap(),
        );

        assert!((curve.length() - 2.0).abs() < 1e-12, "{}", curve.length());
    }

    #[test]
    fn a_remote_rational_quarter_circle_keeps_its_exact_length() {
        let centre = [1_000_000_000_000.0, -1_000_000_000_000.0];
        let radius = 100.0;
        let curve = Curve::Nurbs(
            crate::geom2d::NurbsCurve::new_strict(
                2,
                vec![
                    [centre[0] + radius, centre[1]],
                    [centre[0] + radius, centre[1] + radius],
                    [centre[0], centre[1] + radius],
                ],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                vec![1.0, std::f64::consts::FRAC_1_SQRT_2, 1.0],
            )
            .unwrap(),
        );

        assert!((curve.length() - std::f64::consts::FRAC_PI_2 * radius).abs() < 1e-8);
    }

    #[test]
    fn distances_on_a_long_spline_invert_to_the_length_they_were_asked_for() {
        // A 40-control-point cubic spline: each distance must come back as a
        // parameter whose length, measured from the start, is that distance.
        let controls: Vec<[f64; 2]> = (0..40)
            .map(|i| {
                let t = i as f64 / 39.0 * std::f64::consts::TAU;
                [10.0 * t.cos() + i as f64 * 0.1, 7.0 * t.sin() + (i % 3) as f64]
            })
            .collect();
        let mut knots = vec![0.0; 4];
        knots.extend((1..37).map(|i| i as f64));
        knots.extend([37.0; 4]);
        let curve = Curve::Nurbs(
            crate::geom2d::NurbsCurve::new_strict(3, controls, knots, vec![1.0; 40]).unwrap(),
        );
        let total = curve.length();
        assert!(total.is_finite() && total > 0.0);
        for step in 1..20 {
            let distance = total * step as f64 / 20.0;
            let parameter = curve.parameter_at_distance(distance);
            assert!(
                (curve.length_to(parameter) - distance).abs() <= 1e-9 * total,
                "distance {distance} lands at {parameter}"
            );
        }
    }

    #[test]
    fn a_spline_whose_speed_touches_zero_inside_a_span_has_a_finite_length() {
        // B(t) = (4t - 3t², 0): the speed |4 - 6t| is zero at t = 2/3, which is
        // not a knot. Its length is 5/3, and the integral has to split there.
        let curve = Curve::Nurbs(
            crate::geom2d::NurbsCurve::new_strict(
                2,
                vec![[0.0, 0.0], [2.0, 0.0], [1.0, 0.0]],
                vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
                vec![1.0, 1.0, 1.0],
            )
            .unwrap(),
        );
        assert!((curve.length() - 5.0 / 3.0).abs() < 1e-9, "{}", curve.length());
        // Before the cusp the length is 4t - 3t², so half of 5/3 (5/6) is
        // reached at t = (4 - sqrt 6) / 6.
        let half = curve.parameter_at_distance(curve.length() * 0.5);
        assert!((half - (4.0 - 6f64.sqrt()) / 6.0).abs() < 1e-9, "{half}");
    }
}
