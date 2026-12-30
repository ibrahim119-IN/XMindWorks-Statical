//! NURBS curves.
//!
//! A spline arrives from a drawing as a degree, a knot vector, control points
//! and — if it is rational — a weight per control point. Evaluating it is de
//! Boor's algorithm, which is short and exact, so there is no reason for this
//! to be the one curve the kernel can only approximate.
//!
//! # Weights are not optional
//!
//! Dropping the weights and evaluating a rational curve as though it were
//! polynomial is a quiet, plausible-looking wrong answer: the curve still
//! passes near its control points and still looks like a spline, but conic
//! sections written as NURBS — which is how a great many CAD circles and
//! ellipses arrive once they have been through a modeller — come out visibly
//! off. Weights are carried here and applied in homogeneous coordinates.

use super::vec::Vec2;
use crate::space::spline::{de_boor_by, interpolate_periodic};
/// Fit-point spacing shared with space curves.
pub use crate::space::spline::{clamped_uniform_knots, Parameterization};

/// Scalar equations whose roots identify source-curve extrema or contacts.
///
/// These are evaluated on each rational Bézier span after exact knot
/// insertion. Positive rational weights make the denominator nonzero, so the
/// roots of each Bernstein numerator are the source-curve roots.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Stationarity {
    Distance,
    Cross,
    Coordinate(usize),
}

/// A non-uniform rational B-spline curve in the plane.
#[derive(Debug, Clone, PartialEq)]
pub struct NurbsCurve {
    degree: usize,
    knots: Vec<f64>,
    control_points: Vec<[f64; 2]>,
    weights: Vec<f64>,
}

impl NurbsCurve {
    /// Builds a curve from its degree, control points, knots and weights.
    ///
    /// Two inputs mean "build the default", as they always have, and are not
    /// repairs: an empty knot vector asks for the clamped uniform knots of the
    /// degree and control count, and absent weights mean all ones (a polynomial
    /// curve). Any other knot vector or weight list that does not describe a
    /// curve is refused, never replaced: a knot vector of the wrong length, an
    /// unsorted one, or a weight that is not finite and positive all return
    /// `None`, exactly as [`new_strict`](Self::new_strict) does.
    ///
    /// `None` also when there are too few control points for the degree.
    pub fn new(
        degree: usize,
        control_points: Vec<[f64; 2]>,
        knots: Vec<f64>,
        weights: Option<Vec<f64>>,
    ) -> Option<Self> {
        if degree == 0 || control_points.len() <= degree {
            return None;
        }
        let knots = if knots.is_empty() {
            clamped_uniform_knots(degree, control_points.len())
        } else {
            knots
        };
        let weights = weights.unwrap_or_else(|| vec![1.0; control_points.len()]);
        Self::new_strict(degree, control_points, knots, weights)
    }

    /// Builds a curve, refusing any malformed data rather than repairing it.
    pub fn new_strict(
        degree: usize,
        control_points: Vec<[f64; 2]>,
        knots: Vec<f64>,
        weights: Vec<f64>,
    ) -> Option<Self> {
        if degree == 0
            || control_points.len() <= degree
            || knots.len() != control_points.len() + degree + 1
            || weights.len() != control_points.len()
            || !knots.iter().all(|value| value.is_finite())
            || !knots.windows(2).all(|pair| pair[0] <= pair[1])
            || knots.first() >= knots.last()
            || knots[degree] >= knots[control_points.len()]
            || !control_points.iter().flatten().all(|value| value.is_finite())
            || !weights.iter().all(|weight| weight.is_finite() && *weight > 0.0)
        {
            return None;
        }
        Some(Self {
            degree,
            knots,
            control_points,
            weights,
        })
    }

    /// The degree.
    pub fn degree(&self) -> usize {
        self.degree
    }

    /// The control points, in order.
    pub fn control_points(&self) -> &[[f64; 2]] {
        &self.control_points
    }

    /// The knot vector.
    pub fn knots(&self) -> &[f64] {
        &self.knots
    }

    /// The weights, one per control point. All ones for a polynomial curve.
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }

    /// Whether any weight differs from the others, making the curve rational.
    pub fn is_rational(&self) -> bool {
        let first = self.weights[0];
        self.weights.iter().any(|w| (w - first).abs() > 1e-12)
    }

    /// The knot values the curve is actually defined over, `(start, end)`.
    ///
    /// The knot vector runs wider than this; the first and last `degree` knots
    /// exist to define the basis, not to be evaluated at.
    pub fn domain(&self) -> (f64, f64) {
        (
            self.knots[self.degree],
            self.knots[self.control_points.len()],
        )
    }

    pub(crate) fn source_is_valid(&self) -> bool {
        self.degree > 0
            && self.control_points.len() > self.degree
            && self.knots.len() == self.control_points.len() + self.degree + 1
            && self.weights.len() == self.control_points.len()
            && self.control_points.iter().flatten().all(|value| value.is_finite())
            && self.knots.iter().all(|value| value.is_finite())
            && self.knots.windows(2).all(|pair| pair[0] <= pair[1])
            && self.knots[self.degree] < self.knots[self.control_points.len()]
            && (self.knots[self.control_points.len()] - self.knots[self.degree]).is_finite()
            && self.weights.iter().all(|weight| weight.is_finite() && *weight > 0.0)
    }

    fn clamped_at_start(&self) -> bool {
        let start = self.knots[self.degree];
        self.knots[..=self.degree].iter().all(|knot| *knot == start)
    }

    fn clamped_at_end(&self) -> bool {
        let end = self.knots[self.control_points.len()];
        self.knots[self.control_points.len()..]
            .iter()
            .all(|knot| *knot == end)
    }

    /// Both source-side points at each interior knot with full `degree + 1`
    /// multiplicity. Such a knot is a true discontinuity: the left endpoint
    /// is control point `i - 1`, the right endpoint is control point `i`, and
    /// ordinary right-continuous evaluation at the shared parameter exposes
    /// only the latter.
    pub(crate) fn one_sided_discontinuity_endpoints(
        &self,
    ) -> Option<Vec<(f64, [f64; 2], [f64; 2])>> {
        if !self.source_is_valid() {
            return None;
        }
        let (start, end) = self.domain();
        let width = end - start;
        let mut endpoints = Vec::new();
        let mut index = 0;
        while index < self.knots.len() {
            let knot = self.knots[index];
            let mut after = index + 1;
            while after < self.knots.len() && self.knots[after] == knot {
                after += 1;
            }
            let multiplicity = after - index;
            if knot > start && knot < end && multiplicity == self.degree + 1 {
                let left = index.checked_sub(1)?;
                let right = index;
                if right >= self.control_points.len() {
                    return None;
                }
                endpoints.push((
                    (knot - start) / width,
                    self.control_points[left],
                    self.control_points[right],
                ));
            }
            index = after;
        }
        Some(endpoints)
    }

    /// The true discontinuities, as `(normalised parameter, left end)` pairs,
    /// in the parameter the samplers walk the spans in. The right-hand end at
    /// each is [`point_at`](Self::point_at) of the same parameter.
    ///
    /// A curve that is not valid has none, but every constructor refuses those,
    /// so the empty list is never a repair.
    pub(crate) fn discontinuity_left_limits(&self) -> Vec<(f64, [f64; 2])> {
        self.one_sided_discontinuity_endpoints()
            .unwrap_or_default()
            .into_iter()
            .map(|(at, left, _)| (at, left))
            .collect()
    }

    /// Maps a normalized parameter back to its exact source knot when it is
    /// the representable normalized value of that knot. This keeps a parameter
    /// received from a knot-span boundary from rounding to an adjacent knot
    /// during `start + t * width`.
    fn knot_at_parameter(&self, t: f64) -> Option<f64> {
        if !t.is_finite() || !self.source_is_valid() {
            return None;
        }
        let (start, end) = self.domain();
        let t = t.clamp(0.0, 1.0);
        if t == 0.0 {
            return Some(start);
        }
        if t == 1.0 {
            return Some(end);
        }
        let width = end - start;
        if let Some(knot) = self.knots[self.degree..=self.control_points.len()]
            .iter()
            .copied()
            .find(|knot| *knot > start && *knot < end && (*knot - start) / width == t)
        {
            return Some(knot);
        }
        let knot = start + t * width;
        knot.is_finite().then_some(knot)
    }

    /// The greatest representable normalized parameter strictly before an
    /// interior knot. This preserves access to a discontinuity's left branch
    /// while keeping `point_at(knot)` right-continuous.
    fn parameter_before_knot(&self, t: f64) -> Option<f64> {
        let knot = self.knot_at_parameter(t)?;
        let mut low = 0_u64;
        let mut high = t.clamp(0.0, 1.0).to_bits();
        if high == 0 || self.knot_at_parameter(0.0)? >= knot {
            return None;
        }
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            let parameter = f64::from_bits(middle);
            if self.knot_at_parameter(parameter)? < knot {
                low = middle;
            } else {
                high = middle;
            }
        }
        let parameter = f64::from_bits(low);
        (parameter < t && self.knot_at_parameter(parameter)? < knot).then_some(parameter)
    }

    /// The point at knot value `u`, clamped to the curve's [`domain`].
    ///
    /// This is de Boor's algorithm run in homogeneous coordinates, so the
    /// weights are honoured rather than ignored.
    pub fn point_at_knot(&self, u: f64) -> [f64; 2] {
        if !u.is_finite() || !self.source_is_valid() {
            return [f64::NAN; 2];
        }
        let (start, end) = self.domain();
        let u = u.clamp(start, end);
        if u == start && self.clamped_at_start() {
            return self.control_points[0];
        }
        if u == end && self.clamped_at_end() {
            return self.control_points[self.control_points.len() - 1];
        }
        let span = crate::space::spline::span_of(
            self.degree,
            &self.knots,
            self.control_points.len() - 1,
            u,
        );
        let origin = self.control_points[span - self.degree];
        let result = de_boor_by(
            self.degree,
            &self.knots,
            self.control_points.len(),
            u,
            |index| {
                let point = self.control_points[index];
                let weight = self.weights[index];
                [
                    (point[0] - origin[0]) * weight,
                    (point[1] - origin[1]) * weight,
                    weight,
                ]
            },
        );
        if result[2] == 0.0 || !result.iter().all(|value| value.is_finite()) {
            return [f64::NAN; 2];
        }
        [origin[0] + result[0] / result[2], origin[1] + result[1] / result[2]]
    }

    /// The derivative `dC/du` at knot value `u`.
    ///
    /// Analytic, not a difference quotient. The homogeneous curve `A(u)` is a
    /// B-spline of degree `p`, so `A'(u)` is one of degree `p − 1` over the
    /// same knots with the two ends dropped and control points
    /// `p·(Pw_{i+1} − Pw_i)/(U_{i+p+1} − U_{i+1})`. Projecting back through
    /// the quotient rule gives `C' = (A'_{xy} − C·A'_w) / A_w`, which stays
    /// exact for a rational curve — the place a difference quotient would
    /// quietly lose the weights' effect.
    ///
    /// Zero for a degree-zero curve, which has no direction to report.
    pub fn derivative_at_knot(&self, u: f64) -> [f64; 2] {
        if self.degree == 0 {
            return [0.0, 0.0];
        }
        if !u.is_finite() || !self.source_is_valid() {
            return [f64::NAN; 2];
        }
        let (start, end) = self.domain();
        let u = u.clamp(start, end);
        let degree = self.degree as f64;
        let span = crate::space::spline::span_of(
            self.degree,
            &self.knots,
            self.control_points.len() - 1,
            u,
        );
        let origin = self.control_points[span - self.degree];
        let value = de_boor_by(
            self.degree,
            &self.knots,
            self.control_points.len(),
            u,
            |index| {
                let point = self.control_points[index];
                let weight = self.weights[index];
                [
                    (point[0] - origin[0]) * weight,
                    (point[1] - origin[1]) * weight,
                    weight,
                ]
            },
        );
        let slope = de_boor_by(
            self.degree - 1,
            &self.knots[1..self.knots.len() - 1],
            self.control_points.len() - 1,
            u,
            |i| {
                let span = self.knots[i + self.degree + 1] - self.knots[i + 1];
                let scale = if span == 0.0 {
                    0.0
                } else {
                    degree / span
                };
                let point = |index: usize| -> [f64; 3] {
                    let control = self.control_points[index];
                    let weight = self.weights[index];
                    [
                        (control[0] - origin[0]) * weight,
                        (control[1] - origin[1]) * weight,
                        weight,
                    ]
                };
                let (before, after) = (point(i), point(i + 1));
                [
                    (after[0] - before[0]) * scale,
                    (after[1] - before[1]) * scale,
                    (after[2] - before[2]) * scale,
                ]
            },
        );
        if value[2] == 0.0
            || !value.iter().all(|number| number.is_finite())
            || !slope.iter().all(|number| number.is_finite())
        {
            return [f64::NAN; 2];
        }
        let point = [value[0] / value[2], value[1] / value[2]];
        [
            (slope[0] - point[0] * slope[2]) / value[2],
            (slope[1] - point[1] * slope[2]) / value[2],
        ]
    }

    /// The derivative with respect to the `0..=1` parameter, so it composes
    /// with [`point_at`](Self::point_at) rather than with
    /// [`point_at_knot`](Self::point_at_knot).
    pub fn derivative_at(&self, t: f64) -> [f64; 2] {
        let (start, end) = self.domain();
        let width = end - start;
        let Some(knot) = self.knot_at_parameter(t) else {
            return [f64::NAN; 2];
        };
        let slope = self.derivative_at_knot(knot);
        [slope[0] * width, slope[1] * width]
    }

    /// The control points lifted into `(w·x, w·y, w)`.
    fn homogeneous(&self) -> Vec<[f64; 3]> {
        self.control_points
            .iter()
            .zip(self.weights.iter())
            .map(|(p, &w)| [p[0] * w, p[1] * w, w])
            .collect()
    }

    /// The point at `t`, which runs `0..=1` across the [`domain`].
    pub fn point_at(&self, t: f64) -> [f64; 2] {
        let Some(knot) = self.knot_at_parameter(t) else {
            return [f64::NAN; 2];
        };
        self.point_at_knot(knot)
    }

    /// Where `point` falls on the curve, as `0..=1`.
    ///
    /// Each source knot span is converted exactly to rational Bézier form.
    /// The Bernstein numerator of `(C - point) · C'` is subdivided until every
    /// real root is isolated to the available parameter precision. Both span
    /// endpoints and all stationary points are compared, so a short knot span
    /// or a curve with several local minima cannot be skipped by a global
    /// sample grid. A point off the curve is projected rather than rejected.
    ///
    /// Returns NaN when the query or stored source data is nonfinite or
    /// malformed, since this API has no `Option` result for an invalid query.
    pub fn parameter_at(&self, point: [f64; 2]) -> f64 {
        if !point.iter().all(|value| value.is_finite()) || !self.source_is_valid() {
            return f64::NAN;
        }

        let (mut candidates, _) =
            self.bezier_spans_for_stationarity(point, Stationarity::Distance);
        let mut parameters = vec![0.0, 1.0];
        let mut left_limits = Vec::new();
        for (from, to, controls) in candidates.drain(..) {
            // A distance minimum at a nonsmooth knot can have no stationary
            // derivative. Keep every knot seam as its own source candidate.
            parameters.extend([from, to]);
            let Some(coefficients) = stationarity_coefficients(
                &controls,
                point,
                Stationarity::Distance,
            ) else {
                continue;
            };
            for local in isolate_bernstein_roots(&coefficients) {
                parameters.push(from + (to - from) * local);
            }
        }
        if let Some(discontinuities) = self.one_sided_discontinuity_endpoints() {
            for (parameter, _, _) in discontinuities {
                if let Some(left_parameter) = self.parameter_before_knot(parameter) {
                    left_limits.push(left_parameter);
                }
            }
        }
        sort_unique_parameters(&mut parameters);
        // A left-limit parameter can be only one ULP from its right-continuous
        // knot. Keep it separate from ordinary root deduplication so a close
        // discontinuity branch is never merged away.
        parameters.extend(left_limits);

        let mut best = f64::NAN;
        let mut best_distance = f64::INFINITY;
        for t in parameters {
            let candidate = self.point_at(t);
            if !candidate.iter().all(|value| value.is_finite()) {
                continue;
            }
            let distance = distance_local(candidate, point);
            if distance < best_distance || (distance == best_distance && t < best) {
                best = t;
                best_distance = distance;
            }
        }
        best
    }

    /// All isolated source parameters solving a stationary equation.
    ///
    /// Roots are isolated span by span from rational Bézier Bernstein
    /// numerators. An endpoint or internal knot is returned only when the
    /// numerator residual is within the scale-free roundoff bound used by the
    /// root isolator. Repeated roots are retained once; a zero equation over a
    /// whole span has no discrete parameter set and contributes no roots.
    pub(crate) fn stationary_parameters(
        &self,
        point: [f64; 2],
        equation: Stationarity,
    ) -> Vec<f64> {
        if !self.source_is_valid()
            || (!matches!(equation, Stationarity::Coordinate(_))
                && !point.iter().all(|value| value.is_finite()))
        {
            return Vec::new();
        }
        let (spans, _) = self.bezier_spans_for_stationarity(point, equation);
        let mut parameters = Vec::new();
        let mut left_limits = Vec::new();
        let discontinuity_parameters: Vec<f64> = self
            .one_sided_discontinuity_endpoints()
            .unwrap_or_default()
            .into_iter()
            .map(|(parameter, _, _)| parameter)
            .collect();
        for (from, to, controls) in spans {
            let Some(coefficients) = stationarity_coefficients(&controls, point, equation) else {
                continue;
            };
            let Some(maximum) = coefficients
                .iter()
                .map(|value| value.abs())
                .reduce(f64::max)
            else {
                continue;
            };
            if !maximum.is_finite() || maximum == 0.0 {
                continue;
            }
            let endpoint_slack = maximum * ROOT_RESIDUAL_EPSILON;
            if coefficients.first().is_some_and(|value| value.abs() <= endpoint_slack) {
                parameters.push(from);
            }
            if coefficients.last().is_some_and(|value| value.abs() <= endpoint_slack) {
                if discontinuity_parameters.contains(&to) {
                    if let Some(parameter) = self.parameter_before_knot(to) {
                        left_limits.push(parameter);
                    }
                } else {
                    parameters.push(to);
                }
            }
            for local in isolate_bernstein_roots(&coefficients) {
                let parameter = from + (to - from) * local;
                if local == 1.0 && discontinuity_parameters.contains(&to) {
                    if let Some(parameter) = self.parameter_before_knot(to) {
                        left_limits.push(parameter);
                    }
                } else {
                    parameters.push(parameter);
                }
            }
        }
        sort_unique_parameters(&mut parameters);
        // Preserve the two one-sided source endpoints even when their
        // representable parameters differ by only one ULP.
        left_limits.sort_by(f64::total_cmp);
        left_limits.dedup_by(|a, b| *a == *b);
        parameters.extend(left_limits);
        parameters
    }

    /// The conservative axis-aligned bound of the exact rational subcurve on
    /// `[from_t, to_t]`. Positive weights keep the subcurve inside the convex
    /// hull of its trimmed control points. The bound may be wider than the
    /// true curve, but never uses display tessellation as geometry.
    pub(crate) fn control_hull_on_interval(
        &self,
        from_t: f64,
        to_t: f64,
    ) -> Option<([f64; 2], [f64; 2])> {
        if !self.source_is_valid()
            || !from_t.is_finite()
            || !to_t.is_finite()
            || from_t < 0.0
            || from_t > 1.0
            || to_t < 0.0
            || to_t > 1.0
            || from_t == to_t
        {
            return None;
        }
        let subcurve = self.trimmed(from_t, to_t)?;
        let mut minimum = [f64::INFINITY; 2];
        let mut maximum = [f64::NEG_INFINITY; 2];
        for point in subcurve.control_points {
            for axis in 0..2 {
                minimum[axis] = minimum[axis].min(point[axis]);
                maximum[axis] = maximum[axis].max(point[axis]);
            }
        }
        (minimum.iter().chain(&maximum).all(|value| value.is_finite())
            && subcurve.weights.iter().all(|weight| weight.is_finite() && *weight > 0.0))
        .then_some((minimum, maximum))
    }

    /// A conservative source-curve deviation from a proposed chord on an
    /// exact parameter interval. For positive weights, the rational subcurve
    /// lies in the convex hull of its restricted control points, so the
    /// maximum control-point distance to the chord bounds every curve point.
    pub(crate) fn flatness_bound_on_interval(
        &self,
        from_t: f64,
        to_t: f64,
        chord_start: [f64; 2],
        chord_end: [f64; 2],
    ) -> Option<f64> {
        if !from_t.is_finite()
            || !to_t.is_finite()
            || from_t < 0.0
            || from_t > 1.0
            || to_t < 0.0
            || to_t > 1.0
            || from_t == to_t
            || !chord_start
            .iter()
            .chain(chord_end.iter())
            .all(|value| value.is_finite())
        {
            return None;
        }
        let subcurve = self.trimmed(from_t, to_t)?;
        let bound = subcurve
            .control_points
            .iter()
            .map(|point| distance_to_segment(*point, chord_start, chord_end))
            .reduce(f64::max)?;
        bound.is_finite().then_some(bound)
    }

    /// Converts the curve to query-local rational Bézier spans before forming
    /// stationarity polynomials. The translation and scale keep products
    /// finite for survey coordinates and preserve very small source geometry.
    fn bezier_spans_for_stationarity(
        &self,
        point: [f64; 2],
        equation: Stationarity,
    ) -> (Vec<(f64, f64, Vec<[f64; 3]>)>, Vec<f64>) {
        if !self.source_is_valid() {
            return (Vec::new(), Vec::new());
        }
        let origin = match equation {
            Stationarity::Coordinate(_) => self.control_points[0],
            Stationarity::Distance | Stationarity::Cross => point,
        };
        if !origin.iter().all(|value| value.is_finite()) {
            return (Vec::new(), Vec::new());
        }

        let mut local = Vec::with_capacity(self.control_points.len());
        let mut scale = 0.0_f64;
        for control in &self.control_points {
            let (Some(x), Some(y)) = (
                finite_difference(control[0], origin[0]),
                finite_difference(control[1], origin[1]),
            ) else {
                return (Vec::new(), Vec::new());
            };
            let coordinate = match equation {
                Stationarity::Coordinate(0) => [x, 0.0],
                Stationarity::Coordinate(1) => [0.0, y],
                Stationarity::Coordinate(_) => return (Vec::new(), Vec::new()),
                Stationarity::Distance | Stationarity::Cross => [x, y],
            };
            scale = scale.max(coordinate[0].abs()).max(coordinate[1].abs());
            local.push(coordinate);
        }
        if !scale.is_finite() || scale == 0.0 {
            return (Vec::new(), Vec::new());
        }

        let normalized_points = local
            .into_iter()
            .map(|[x, y]| [x / scale, y / scale])
            .collect();
        let local_curve = Self {
            degree: self.degree,
            knots: self.knots.clone(),
            control_points: normalized_points,
            weights: self.weights.clone(),
        };
        let (segments, breaks, _) = local_curve.bezier_segments();
        let (start, end) = self.domain();
        let mut boundaries = Vec::with_capacity(breaks.len() + 2);
        boundaries.push(0.0);
        boundaries.extend(breaks.iter().map(|u| (u - start) / (end - start)));
        boundaries.push(1.0);

        let spans = segments
            .into_iter()
            .zip(boundaries.windows(2))
            .filter_map(|(controls, interval)| {
                (interval[0] < interval[1])
                    .then(|| (interval[0], interval[1], controls))
            })
            .collect();
        (spans, breaks)
    }

    /// Samples the curve, giving every knot span at least `per_span` pieces.
    ///
    /// Sampling per span rather than uniformly means a curve whose knots
    /// bunch up — which is where its shape changes fastest — is cut finely
    /// exactly there.
    ///
    /// A true break is not bridged: the left branch ends on its own end point,
    /// then a NaN pair separates it from the right branch.
    pub fn tessellate(&self, per_span: usize) -> Vec<[f64; 2]> {
        let per_span = per_span.max(1);
        let (start, end) = self.domain();
        let mut values: Vec<f64> = self.knots[self.degree..=self.control_points.len()]
            .iter()
            .copied()
            .filter(|u| *u >= start && *u <= end)
            .collect();
        values.dedup_by(|a, b| *a == *b);
        if values.len() < 2 {
            values = vec![start, end];
        }

        let breaks = self.discontinuity_left_limits();
        let width = end - start;
        let mut out = Vec::new();
        for pair in values.windows(2) {
            for step in 0..per_span {
                let f = step as f64 / per_span as f64;
                out.push(self.point_at_knot(pair[0] + f * (pair[1] - pair[0])));
            }
            // A true break ends the span on its left-hand end and separates it
            // from the right-hand branch the next span starts on.
            let at = (pair[1] - start) / width;
            if let Some((_, left)) = breaks.iter().find(|(knot, _)| *knot == at) {
                out.push(*left);
                out.push([f64::NAN; 2]);
            }
        }
        out.push(self.point_at_knot(end));
        out
    }

    /// Whether the curve comes back to where it started.
    pub fn is_closed(&self) -> bool {
        if !self.source_is_valid() {
            return false;
        }
        let (start, end) = (self.point_at(0.0), self.point_at(1.0));
        if !start.iter().chain(end.iter()).all(|value| value.is_finite()) {
            return false;
        }
        let Some(dx) = finite_difference(start[0], end[0]) else {
            return false;
        };
        let Some(dy) = finite_difference(start[1], end[1]) else {
            return false;
        };
        let distance = dx.hypot(dy);
        let extent = [0, 1]
            .into_iter()
            .map(|axis| {
                let minimum = self
                    .control_points
                    .iter()
                    .map(|point| point[axis])
                    .fold(f64::INFINITY, f64::min);
                let maximum = self
                    .control_points
                    .iter()
                    .map(|point| point[axis])
                    .fold(f64::NEG_INFINITY, f64::max);
                finite_difference(maximum, minimum).unwrap_or(f64::INFINITY)
            })
            .fold(0.0_f64, f64::max);
        let coordinate_scale = self
            .control_points
            .iter()
            .flatten()
            .chain(start.iter())
            .chain(end.iter())
            .map(|value| value.abs())
            .fold(0.0_f64, f64::max);
        let relative_resolution = extent * 1e-9;
        let coordinate_resolution = coordinate_scale * f64::EPSILON * 4.0;
        let tolerance = relative_resolution.max(coordinate_resolution);
        distance.is_finite() && tolerance.is_finite() && distance <= tolerance
    }

    /// Inserts the knot value `u` once, leaving the curve's shape unchanged.
    ///
    /// Boehm's algorithm: the control points either side of the affected span
    /// are replaced by a blend of their neighbours, in homogeneous coordinates
    /// so a rational curve stays exact. Adding knots is how a curve gets split
    /// without approximating it — see [`split_at`](Self::split_at).
    pub fn insert_knot(&mut self, u: f64) {
        if !u.is_finite() || !self.source_is_valid() {
            return;
        }
        let (start, end) = self.domain();
        if u <= start || u >= end {
            return;
        }
        if self.knots.iter().filter(|knot| **knot == u).count() >= self.degree {
            return;
        }
        let span = self.span_containing(u);
        let degree = self.degree;
        let origin = self.control_points[span - degree];

        let homogeneous: Vec<[f64; 3]> = self
            .control_points
            .iter()
            .zip(&self.weights)
            .map(|(p, w)| [(p[0] - origin[0]) * w, (p[1] - origin[1]) * w, *w])
            .collect();

        let mut updated: Vec<[f64; 3]> = Vec::with_capacity(homogeneous.len() + 1);
        updated.extend_from_slice(&homogeneous[..=span - degree]);
        for i in (span - degree + 1)..=span {
            let lower = self.knots[i];
            let upper = self.knots[i + degree];
            let alpha = if upper == lower {
                0.0
            } else {
                (u - lower) / (upper - lower)
            };
            updated.push([
                (1.0 - alpha) * homogeneous[i - 1][0] + alpha * homogeneous[i][0],
                (1.0 - alpha) * homogeneous[i - 1][1] + alpha * homogeneous[i][1],
                (1.0 - alpha) * homogeneous[i - 1][2] + alpha * homogeneous[i][2],
            ]);
        }
        updated.extend_from_slice(&homogeneous[span..]);

        self.knots.insert(span + 1, u);
        self.control_points = updated
            .iter()
            .enumerate()
            .map(|(index, h)| {
                // Knot insertion changes only the blended control interval.
                // Copy the rest verbatim: translating every unchanged point
                // out and back at each insertion drifts shared endpoints and
                // can create microscopic overlaps in a split boundary.
                if index <= span - degree {
                    self.control_points[index]
                } else if index > span {
                    self.control_points[index - 1]
                } else if h[2] == 0.0 {
                    [f64::NAN; 2]
                } else {
                    [origin[0] + h[0] / h[2], origin[1] + h[1] / h[2]]
                }
            })
            .collect();
        self.weights = updated.iter().map(|h| h[2]).collect();
    }

    /// Splits the curve at `t`, which runs `0..=1` across the domain.
    ///
    /// Both halves are exact: the knot is inserted until it has full
    /// multiplicity, at which point the control points divide cleanly and each
    /// half is a clamped curve in its own right. Weights survive, so splitting
    /// a rational curve does not quietly turn it polynomial.
    ///
    /// `None` when the cut falls at or outside an end, where there is nothing
    /// to divide.
    /// The same curve traced the other way.
    ///
    /// Control points and weights reverse, and the knots are mirrored within
    /// the domain — `U'ᵢ = (first + last) − U_{m−i}` — so the shape is
    /// untouched and only the direction of travel changes.
    ///
    /// The mirroring is the part that is easy to skip. Reversing the control
    /// points and then regenerating a *clamped uniform* knot vector looks
    /// right and is not: a curve whose knots are unevenly spaced is a
    /// different curve afterwards, bulging where it used to be taut.
    pub fn reversed(&self) -> Self {
        let (start, end) = (self.knots[0], self.knots[self.knots.len() - 1]);
        let total = start + end;
        let knots: Vec<f64> = self.knots.iter().rev().map(|u| total - u).collect();
        Self {
            degree: self.degree,
            knots,
            control_points: self.control_points.iter().rev().copied().collect(),
            weights: self.weights.iter().rev().copied().collect(),
        }
    }

    /// The same curve written at a higher degree.
    ///
    /// Exact — degree elevation changes how a curve is described, never where
    /// it goes. Needed whenever two curves have to share a description: JOIN
    /// on a pair of splines of different degrees, and a B-rep edge shared by
    /// faces that disagree about it.
    ///
    /// Done by taking the curve apart into Bézier segments, elevating each —
    /// where the rule is one line — and putting them back. The result keeps
    /// each interior break at full multiplicity rather than reducing it back
    /// to the smoothness the curve actually has: legal, exact, and a few more
    /// control points than the minimal form.
    ///
    /// `None` if `by` is zero, since there is nothing to do.
    pub fn elevated(&self, by: usize) -> Option<Self> {
        // The Bezier rule reads each span's points from the control polygon,
        // which is the curve's own shape only when both ends are clamped. An
        // unclamped curve would come back as a different curve, so refuse it.
        if by == 0 || !self.source_is_valid() || !self.clamped_at_start() || !self.clamped_at_end()
        {
            return None;
        }
        let mut curve = self.elevated_once()?;
        for _ in 1..by {
            curve = curve.elevated_once()?;
        }
        Some(curve)
    }

    fn elevated_once(&self) -> Option<Self> {
        let degree = self.degree;
        let raised = degree + 1;
        let (segments, breaks, discontinuities) = self.bezier_segments();
        if segments.is_empty() {
            return None;
        }

        let elevated: Vec<Vec<[f64; 3]>> = segments
            .iter()
            .map(|segment| {
                // Qᵢ = (i/(p+1))·Pᵢ₋₁ + (1 − i/(p+1))·Pᵢ, in homogeneous
                // coordinates so a rational curve elevates exactly too.
                (0..=raised)
                    .map(|i| {
                        let alpha = i as f64 / raised as f64;
                        let before = if i == 0 { [0.0; 3] } else { segment[i - 1] };
                        let after = if i > degree { [0.0; 3] } else { segment[i] };
                        [
                            before[0] * alpha + after[0] * (1.0 - alpha),
                            before[1] * alpha + after[1] * (1.0 - alpha),
                            before[2] * alpha + after[2] * (1.0 - alpha),
                        ]
                    })
                    .collect()
            })
            .collect();
        Self::assemble_bezier(raised, &elevated, &breaks, &discontinuities, self.domain())
    }

    /// Joins Bézier segments back into one curve of `degree`.
    ///
    /// Neighbouring segments share an endpoint unless the break between them
    /// is a true discontinuity. Each interior break keeps the curve's own knot
    /// value, at `degree` multiplicity (one more across a discontinuity), so
    /// the parameter names the same point as before. Spacing the breaks evenly
    /// instead would leave the same point set reparameterised.
    fn assemble_bezier(
        degree: usize,
        segments: &[Vec<[f64; 3]>],
        breaks: &[f64],
        discontinuities: &[bool],
        (start, end): (f64, f64),
    ) -> Option<Self> {
        let mut control: Vec<[f64; 2]> = Vec::new();
        let mut weights: Vec<f64> = Vec::new();
        for (index, segment) in segments.iter().enumerate() {
            // Neighbouring segments share an endpoint.
            let skip = usize::from(
                index > 0 && !discontinuities.get(index - 1).copied().unwrap_or(false),
            );
            for point in &segment[skip..] {
                let w = if point[2] == 0.0 { 1.0 } else { point[2] };
                control.push([point[0] / w, point[1] / w]);
                weights.push(w);
            }
        }

        let mut knots: Vec<f64> = vec![start; degree + 1];
        for (at, discontinuous) in breaks.iter().zip(discontinuities) {
            knots.extend(std::iter::repeat_n(*at, degree + usize::from(*discontinuous)));
        }
        knots.extend(std::iter::repeat_n(end, degree + 1));

        Some(Self {
            degree,
            knots,
            control_points: control,
            weights,
        })
    }

    /// The same curve continued past its end by `length` knot units.
    ///
    /// The existing span is untouched: the end is raised to a full knot
    /// stack and the new span is the end polynomial itself, evaluated beyond
    /// its own range by de Casteljau on the blossom. A rational curve is
    /// extended in homogeneous coordinates, so its weights stay the weights of
    /// the same conic-like polynomial and must remain positive over the new
    /// span — otherwise the continuation runs through a pole and `None` is
    /// returned, as it is for a knot vector not clamped at both ends (the
    /// Bézier decomposition is only defined for a clamped curve).
    pub fn extended_end(&self, length: f64) -> Option<Self> {
        if !length.is_finite()
            || length <= 0.0
            || !self.source_is_valid()
            || !self.clamped_at_start()
            || !self.clamped_at_end()
        {
            return None;
        }
        let (start, end) = self.domain();
        let (mut segments, mut breaks, mut discontinuities) = self.bezier_segments();
        let last = segments.last()?.clone();
        let degree = self.degree;
        // The final span runs over [a, end]; the extension runs to `far`.
        let a = breaks.last().copied().unwrap_or(start);
        let far = end + length;
        let alpha_far = (far - a) / (end - a);
        // Bernstein coefficient j of the polynomial on [end, far] is the
        // blossom b(end^(p-j), far^j): de Casteljau applied with parameters
        // 1 (the end) and alpha_far (the new end) in turn.
        let mut extension = Vec::with_capacity(degree + 1);
        for j in 0..=degree {
            let mut row = last.clone();
            for step in 0..degree {
                let alpha = if step < degree - j { 1.0 } else { alpha_far };
                row = row
                    .windows(2)
                    .map(|pair| {
                        [
                            pair[0][0] * (1.0 - alpha) + pair[1][0] * alpha,
                            pair[0][1] * (1.0 - alpha) + pair[1][1] * alpha,
                            pair[0][2] * (1.0 - alpha) + pair[1][2] * alpha,
                        ]
                    })
                    .collect();
            }
            let coefficient = row[0];
            if !(coefficient[2].is_finite() && coefficient[2] > 0.0) {
                return None;
            }
            extension.push(coefficient);
        }
        segments.push(extension);
        breaks.push(end);
        discontinuities.push(false);
        let extended =
            Self::assemble_bezier(degree, &segments, &breaks, &discontinuities, (start, far))?;
        extended.source_is_valid().then_some(extended)
    }

    /// The same curve continued before its start by `length` knot units.
    pub fn extended_start(&self, length: f64) -> Option<Self> {
        self.reversed().extended_end(length).map(|curve| curve.reversed())
    }

    /// The curve taken apart into Bézier segments, each as `degree + 1`
    /// homogeneous control points.
    ///
    /// Raising every interior knot to full multiplicity makes the segments
    /// independent, which is what lets a per-Bézier rule be applied one
    /// segment at a time.
    fn bezier_segments(&self) -> (Vec<Vec<[f64; 3]>>, Vec<f64>, Vec<bool>) {
        let (start, end) = self.domain();
        let mut work = self.clone();
        loop {
            let breaks: Vec<f64> = {
                let mut seen: Vec<(f64, usize)> = Vec::new();
                for knot in &work.knots {
                    if *knot <= start || *knot >= end {
                        continue;
                    }
                    match seen.iter_mut().find(|(at, _)| *at == *knot) {
                        Some((_, count)) => *count += 1,
                        None => seen.push((*knot, 1)),
                    }
                }
                seen.into_iter()
                    .filter(|(_, count)| *count < work.degree)
                    .map(|(at, _)| at)
                    .collect()
            };
            if breaks.is_empty() {
                break;
            }
            for at in breaks {
                work.insert_knot(at);
            }
        }
        // Every interior knot now sits at full multiplicity, so the distinct
        // interior values in order are the segment boundaries.
        let mut breaks: Vec<f64> = Vec::new();
        let mut discontinuities = Vec::new();
        for knot in &work.knots {
            if *knot <= start || *knot >= end {
                continue;
            }
            if breaks.last().is_none_or(|last| *last != *knot) {
                breaks.push(*knot);
                let multiplicity = work.knots.iter().filter(|candidate| **candidate == *knot).count();
                discontinuities.push(multiplicity >= work.degree + 1);
            }
        }
        let homogeneous = work.homogeneous();
        let segments = (work.degree..work.control_points.len())
            .filter(|span| work.knots[*span] < work.knots[*span + 1])
            .filter_map(|span| {
                homogeneous
                    .get(span - work.degree..=span)
                    .map(<[[f64; 3]]>::to_vec)
            })
            .collect::<Vec<_>>();
        (segments, breaks, discontinuities)
    }

    pub fn split_at(&self, t: f64) -> Option<(Self, Self)> {
        if !t.is_finite() || !self.source_is_valid() {
            return None;
        }
        let (start, end) = self.domain();
        let u = self.knot_at_parameter(t)?;
        if !u.is_finite() || u <= start || u >= end {
            return None;
        }

        let mut work = self.clone();
        let existing = work.knots.iter().filter(|k| **k == u).count();
        if existing > self.degree + 1 {
            return None;
        }
        if existing == self.degree + 1 {
            let first = work.knots.iter().position(|knot| *knot == u)?;
            if first <= self.degree || first >= work.control_points.len() {
                return None;
            }
            let left = Self {
                degree: self.degree,
                knots: work.knots[..first + self.degree + 1].to_vec(),
                control_points: work.control_points[..first].to_vec(),
                weights: work.weights[..first].to_vec(),
            };
            let right = Self {
                degree: self.degree,
                knots: work.knots[first..].to_vec(),
                control_points: work.control_points[first..].to_vec(),
                weights: work.weights[first..].to_vec(),
            };
            if left.control_points.len() <= self.degree
                || right.control_points.len() <= self.degree
                || !left.source_is_valid()
                || !right.source_is_valid()
            {
                return None;
            }
            // A full-multiplicity knot is a discontinuity. Its left and right
            // endpoint controls differ by design; do not insert or share one.
            return Some((left, right));
        }
        for _ in existing..self.degree {
            work.insert_knot(u);
        }

        // With the knot at full multiplicity the control points divide at the
        // last one that carries it.
        let cut = work
            .knots
            .iter()
            .rposition(|k| *k == u)?;
        let degree = self.degree;
        let left_count = cut - degree + 1;

        let mut left = Self {
            degree,
            knots: work.knots[..=cut]
                .iter()
                .copied()
                .chain(std::iter::once(u))
                .collect(),
            control_points: work.control_points[..left_count].to_vec(),
            weights: work.weights[..left_count].to_vec(),
        };
        let mut right = Self {
            degree,
            knots: std::iter::once(u)
                .chain(work.knots[cut - degree + 1..].iter().copied())
                .collect(),
            control_points: work.control_points[left_count - 1..].to_vec(),
            weights: work.weights[left_count - 1..].to_vec(),
        };
        if left.control_points.len() <= degree || right.control_points.len() <= degree {
            return None;
        }
        let shared = self.point_at(t);
        if !shared.iter().all(|value| value.is_finite()) {
            return None;
        }
        *left.control_points.last_mut()? = shared;
        right.control_points[0] = shared;
        Some((left, right))
    }

    /// The exact portion of this curve between two normalised parameters.
    ///
    /// Parameters run over the public `0..=1` domain.  Supplying them in the
    /// opposite order returns the same portion with its direction reversed.
    /// Knot insertion is used internally, so rational weights and the original
    /// shape are preserved instead of sampling the result into a polyline.
    pub fn trimmed(&self, from: f64, to: f64) -> Option<Self> {
        if !from.is_finite() || !to.is_finite() {
            return None;
        }
        let from = from.clamp(0.0, 1.0);
        let to = to.clamp(0.0, 1.0);
        if from == to {
            return None;
        }
        if from > to {
            return self.trimmed(to, from).map(|curve| curve.reversed());
        }
        if from == 0.0 && to == 1.0 {
            return Some(self.clone());
        }

        let left = if to < 1.0 {
            self.split_at(to)?.0
        } else {
            self.clone()
        };
        let mut result = if from == 0.0 {
            left
        } else {
            let local = if to > 0.0 { from / to } else { return None };
            left.split_at(local)?.1
        };
        let source_start = self.point_at(from);
        let source_end = self
            .one_sided_discontinuity_endpoints()?
            .into_iter()
            .find(|(parameter, _, _)| *parameter == to)
            .map(|(_, left, _)| left)
            .unwrap_or_else(|| self.point_at(to));
        if !source_start
            .iter()
            .chain(source_end.iter())
            .all(|value| value.is_finite())
        {
            return None;
        }
        if result.clamped_at_start() {
            result.control_points[0] = source_start;
        }
        if result.clamped_at_end() {
            *result.control_points.last_mut()? = source_end;
        }
        Some(result)
    }

    /// A smooth curve that remains within `tolerance` of an open polyline.
    pub fn fit_polyline(points: &[[f64; 2]], tolerance: f64) -> Option<Self> {
        if !tolerance.is_finite()
            || tolerance < 0.0
            || points.iter().flatten().any(|value| !value.is_finite())
        {
            return None;
        }
        let mut points = points.to_vec();
        points.dedup();
        if points.len() < 2 {
            return None;
        }
        if tolerance == 0.0 {
            return Self::new(1, points, Vec::new(), None);
        }

        let allowance = tolerance * 0.5;
        let points = simplify_polyline(&points, allowance);
        if points.len() == 2 {
            return Self::new(1, points, Vec::new(), None);
        }
        rounded_polyline(&points, allowance)
    }

    /// The C² cubic through every one of `points`.
    ///
    /// This is the other way a drawing describes a spline: fit points it must
    /// pass through, with optional tangents at the ends, rather than a control
    /// polygon it merely approaches. Both arrive as SPLINE entities and both
    /// have to be trimmable, so a fit-point spline is turned into an exact
    /// curve here rather than sampled into a polyline.
    ///
    /// A tangent that is absent — or zero, which is how "unset" is stored —
    /// gets the natural end condition instead, leaving the second derivative
    /// zero there.
    ///
    /// `None` for fewer than two points, where there is no curve.
    pub fn interpolate(
        points: &[[f64; 2]],
        start_tangent: Option<[f64; 2]>,
        end_tangent: Option<[f64; 2]>,
        parameterization: Parameterization,
    ) -> Option<Self> {
        let count = points.len();
        if count < 2 {
            return None;
        }

        // A chord or a tangent this small against the fit points is noise. The
        // floor is relative to the points' own extent, so the parameters and
        // the tangents accepted do not depend on the drawing's units. A set of
        // coincident points keeps a positive floor, so the knots still rise.
        let extent = (0..2)
            .map(|axis| {
                let (low, high) = points.iter().fold(
                    (f64::INFINITY, f64::NEG_INFINITY),
                    |(low, high), point| (low.min(point[axis]), high.max(point[axis])),
                );
                high - low
            })
            .fold(0.0_f64, f64::max);
        let floor = (extent * 1e-9).max(f64::MIN_POSITIVE);

        // Parameter values, left unnormalised so a unit end tangent — which is
        // how tangents are stored — stays a consistent dP/dt.
        let mut knots_at = vec![0.0f64; count];
        for i in 1..count {
            let chord = Vec2::from(points[i - 1])
                .distance(Vec2::from(points[i]))
                .max(floor);
            let step = match parameterization {
                Parameterization::Uniform => 1.0,
                Parameterization::Centripetal => chord.sqrt(),
                Parameterization::Chord => chord,
            };
            knots_at[i] = knots_at[i - 1] + step;
        }
        let spans: Vec<f64> = (0..count - 1)
            .map(|i| (knots_at[i + 1] - knots_at[i]).max(floor))
            .collect();

        let usable = |t: Option<[f64; 2]>| {
            t.filter(|v| v[0] * v[0] + v[1] * v[1] > floor * floor)
        };
        let start_tangent = usable(start_tangent);
        let end_tangent = usable(end_tangent);

        // Solve for dP/dt at each fit point, one axis at a time. The interior
        // rows are C² continuity; the end rows are either the clamped tangent
        // or the natural condition.
        let mut slopes = [vec![0.0f64; count], vec![0.0f64; count]];
        for (axis, slope) in slopes.iter_mut().enumerate() {
            let segment_slope =
                |i: usize| (points[i + 1][axis] - points[i][axis]) / spans[i];
            let mut sub = vec![0.0; count];
            let mut main = vec![0.0; count];
            let mut sup = vec![0.0; count];
            let mut rhs = vec![0.0; count];

            match start_tangent {
                Some(t) => {
                    main[0] = 1.0;
                    rhs[0] = t[axis];
                }
                None => {
                    main[0] = 2.0;
                    sup[0] = 1.0;
                    rhs[0] = 3.0 * segment_slope(0);
                }
            }
            for i in 1..count - 1 {
                sub[i] = spans[i];
                main[i] = 2.0 * (spans[i - 1] + spans[i]);
                sup[i] = spans[i - 1];
                rhs[i] = 3.0
                    * (spans[i] * segment_slope(i - 1) + spans[i - 1] * segment_slope(i));
            }
            match end_tangent {
                Some(t) => {
                    main[count - 1] = 1.0;
                    rhs[count - 1] = t[axis];
                }
                None => {
                    sub[count - 1] = 1.0;
                    main[count - 1] = 2.0;
                    rhs[count - 1] = 3.0 * segment_slope(count - 2);
                }
            }
            solve_tridiagonal(&sub, &main, &sup, &mut rhs);
            *slope = rhs;
        }

        // Each Hermite span becomes a cubic Bezier: the inner control points
        // sit a third of the span's derivative from each end. Chaining them is
        // a degree-3 B-spline whose interior knots carry multiplicity 3.
        let mut control_points = Vec::with_capacity(3 * count - 2);
        control_points.push(points[0]);
        for i in 0..count - 1 {
            let h = spans[i];
            let from = points[i];
            let to = points[i + 1];
            let m0 = [slopes[0][i] * h, slopes[1][i] * h];
            let m1 = [slopes[0][i + 1] * h, slopes[1][i + 1] * h];
            control_points.push([from[0] + m0[0] / 3.0, from[1] + m0[1] / 3.0]);
            control_points.push([to[0] - m1[0] / 3.0, to[1] - m1[1] / 3.0]);
            control_points.push(to);
        }

        let mut knots = vec![knots_at[0]; 4];
        for value in knots_at.iter().take(count - 1).skip(1) {
            knots.extend([*value; 3]);
        }
        knots.extend([knots_at[count - 1]; 4]);

        let weights = vec![1.0; control_points.len()];
        Some(Self {
            degree: 3,
            knots,
            control_points,
            weights,
        })
    }

    /// The closed C² cubic through every fit point.
    pub fn interpolate_periodic(
        points: &[[f64; 2]],
        parameterization: Parameterization,
    ) -> Option<Self> {
        let (control_points, knots) = interpolate_periodic(points, parameterization)?;
        let weights = vec![1.0; control_points.len()];
        Some(Self {
            degree: 3,
            knots,
            control_points,
            weights,
        })
    }

    /// Index of the knot span holding `u`.
    fn span_containing(&self, u: f64) -> usize {
        let last = self.control_points.len() - 1;
        if u >= self.knots[last + 1] {
            return last;
        }
        let mut low = self.degree;
        let mut high = last + 1;
        while high - low > 1 {
            let middle = (low + high) / 2;
            if u < self.knots[middle] {
                high = middle;
            } else {
                low = middle;
            }
        }
        low
    }
}

/// Residuals at a root are compared to the polynomial's own coefficient
/// scale, not to a drawing-unit cutoff.
const ROOT_RESIDUAL_EPSILON: f64 = 256.0 * f64::EPSILON;

fn finite_difference(a: f64, b: f64) -> Option<f64> {
    let difference = a - b;
    if difference.is_finite() {
        Some(difference)
    } else {
        let half_difference = a * 0.5 - b * 0.5;
        let recovered = half_difference * 2.0;
        recovered.is_finite().then_some(recovered)
    }
}

fn distance_local(a: [f64; 2], b: [f64; 2]) -> f64 {
    let (Some(dx), Some(dy)) = (finite_difference(a[0], b[0]), finite_difference(a[1], b[1]))
    else {
        return f64::INFINITY;
    };
    dx.hypot(dy)
}

fn distance_to_segment(point: [f64; 2], start: [f64; 2], end: [f64; 2]) -> f64 {
    let (Some(dx), Some(dy), Some(px), Some(py)) = (
        finite_difference(end[0], start[0]),
        finite_difference(end[1], start[1]),
        finite_difference(point[0], start[0]),
        finite_difference(point[1], start[1]),
    ) else {
        return f64::INFINITY;
    };
    let scale = dx.abs().max(dy.abs()).max(px.abs()).max(py.abs());
    if scale == 0.0 || !scale.is_finite() {
        return 0.0;
    }
    let direction = [dx / scale, dy / scale];
    let offset = [px / scale, py / scale];
    let squared = direction[0] * direction[0] + direction[1] * direction[1];
    if squared == 0.0 {
        return px.hypot(py);
    }
    let parameter = ((offset[0] * direction[0] + offset[1] * direction[1]) / squared)
        .clamp(0.0, 1.0);
    let residual = [
        (offset[0] - parameter * direction[0]) * scale,
        (offset[1] - parameter * direction[1]) * scale,
    ];
    residual[0].hypot(residual[1])
}

fn stationarity_coefficients(
    homogeneous: &[[f64; 3]],
    _point: [f64; 2],
    equation: Stationarity,
) -> Option<Vec<f64>> {
    if homogeneous.len() < 2 || !homogeneous.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let weight_scale = homogeneous
        .iter()
        .map(|point| point[2])
        .reduce(f64::max)?;
    if !weight_scale.is_finite() || weight_scale <= 0.0 {
        return None;
    }
    let weights: Vec<f64> = homogeneous.iter().map(|point| point[2] / weight_scale).collect();
    if weights.iter().any(|weight| *weight < 0.0 || !weight.is_finite()) {
        return None;
    }
    let x: Vec<f64> = homogeneous.iter().map(|point| point[0] / weight_scale).collect();
    let y: Vec<f64> = homogeneous.iter().map(|point| point[1] / weight_scale).collect();
    let degree = homogeneous.len() - 1;
    let dx = subtract_polynomials(
        &bernstein_product(&bernstein_derivative(&x), &weights),
        &bernstein_product(&x, &bernstein_derivative(&weights)),
    );
    let dy = subtract_polynomials(
        &bernstein_product(&bernstein_derivative(&y), &weights),
        &bernstein_product(&y, &bernstein_derivative(&weights)),
    );
    let result = match equation {
        Stationarity::Distance => add_polynomials(
            &bernstein_product(&x, &dx),
            &bernstein_product(&y, &dy),
        ),
        Stationarity::Cross => subtract_polynomials(
            &bernstein_product(&x, &dy),
            &bernstein_product(&y, &dx),
        ),
        Stationarity::Coordinate(0) => dx,
        Stationarity::Coordinate(1) => dy,
        Stationarity::Coordinate(_) => return None,
    };
    (degree > 0 && result.iter().all(|value| value.is_finite())).then_some(result)
}

fn bernstein_derivative(coefficients: &[f64]) -> Vec<f64> {
    let degree = coefficients.len().saturating_sub(1) as f64;
    coefficients
        .windows(2)
        .map(|pair| (pair[1] - pair[0]) * degree)
        .collect()
}

fn bernstein_product(first: &[f64], second: &[f64]) -> Vec<f64> {
    if first.is_empty() || second.is_empty() {
        return Vec::new();
    }
    let first_degree = first.len() - 1;
    let second_degree = second.len() - 1;
    let result_degree = first_degree + second_degree;
    let first_logs = log_binomial_row(first_degree);
    let second_logs = log_binomial_row(second_degree);
    let result_logs = log_binomial_row(result_degree);
    let mut product = vec![0.0; result_degree + 1];
    for (k, coefficient) in product.iter_mut().enumerate() {
        let first_min = k.saturating_sub(second_degree);
        let first_max = first_degree.min(k);
        for i in first_min..=first_max {
            let j = k - i;
            let ratio = (first_logs[i] + second_logs[j] - result_logs[k]).exp();
            *coefficient += first[i] * second[j] * ratio;
        }
    }
    product
}

fn log_binomial_row(n: usize) -> Vec<f64> {
    (0..=n)
        .map(|k| {
            let k = k.min(n - k);
            (1..=k).fold(0.0, |sum, i| sum + ((n - k + i) as f64).ln() - (i as f64).ln())
        })
        .collect()
}

fn add_polynomials(first: &[f64], second: &[f64]) -> Vec<f64> {
    let length = first.len().max(second.len());
    (0..length)
        .map(|index| {
            first.get(index).copied().unwrap_or(0.0) + second.get(index).copied().unwrap_or(0.0)
        })
        .collect()
}

fn subtract_polynomials(first: &[f64], second: &[f64]) -> Vec<f64> {
    let length = first.len().max(second.len());
    (0..length)
        .map(|index| {
            first.get(index).copied().unwrap_or(0.0) - second.get(index).copied().unwrap_or(0.0)
        })
        .collect()
}

/// Isolates every real zero of a Bernstein polynomial on `[0, 1]` by
/// repeated de Casteljau subdivision. Bernstein sign variation is an upper
/// bound on roots inside a node; a node is discarded only when its variation
/// is zero. Subdivision stops when the source interval reaches adjacent
/// representable values, retaining even-multiplicity roots as well as sign
/// changes.
fn isolate_bernstein_roots(coefficients: &[f64]) -> Vec<f64> {
    if coefficients.len() < 2 || !coefficients.iter().all(|value| value.is_finite()) {
        return Vec::new();
    }
    let mut pending = vec![(coefficients.to_vec(), 0.0_f64, 1.0_f64, 0_u8)];
    let mut roots = Vec::new();
    while let Some((node, low, high, depth)) = pending.pop() {
        let Some(scale) = node.iter().map(|value| value.abs()).reduce(f64::max) else {
            continue;
        };
        if !scale.is_finite() || scale == 0.0 {
            continue;
        }
        let variations = sign_variations(&node);
        if variations == 0 {
            continue;
        }

        let middle = low + (high - low) * 0.5;
        if middle == low || middle == high || depth >= 80 {
            let (_, _, value) = split_bernstein(&node);
            if variations == 1 || value.abs() <= scale * ROOT_RESIDUAL_EPSILON {
                roots.push(middle);
            }
            continue;
        }
        let (left, right, split_value) = split_bernstein(&node);
        if split_value == 0.0 {
            roots.push(middle);
        }
        pending.push((right, middle, high, depth + 1));
        pending.push((left, low, middle, depth + 1));
    }
    roots.retain(|root| root.is_finite() && (0.0..=1.0).contains(root));
    sort_unique_parameters(&mut roots);
    roots
}

fn sign_variations(coefficients: &[f64]) -> usize {
    let mut previous = 0_i8;
    let mut variations = 0;
    for coefficient in coefficients {
        let sign = if *coefficient > 0.0 {
            1
        } else if *coefficient < 0.0 {
            -1
        } else {
            0
        };
        if sign != 0 {
            if previous != 0 && previous != sign {
                variations += 1;
            }
            previous = sign;
        }
    }
    variations
}

fn split_bernstein(coefficients: &[f64]) -> (Vec<f64>, Vec<f64>, f64) {
    let degree = coefficients.len() - 1;
    let mut work = coefficients.to_vec();
    let mut left = vec![0.0; degree + 1];
    let mut right = vec![0.0; degree + 1];
    left[0] = work[0];
    right[degree] = work[degree];
    for level in 1..=degree {
        for index in 0..=degree - level {
            work[index] = (work[index] + work[index + 1]) * 0.5;
        }
        left[level] = work[0];
        right[degree - level] = work[degree - level];
    }
    (left, right, work[0])
}

fn sort_unique_parameters(parameters: &mut Vec<f64>) {
    parameters.retain(|parameter| parameter.is_finite());
    for parameter in parameters.iter_mut() {
        *parameter = parameter.clamp(0.0, 1.0);
    }
    parameters.sort_by(f64::total_cmp);
    // Distinct representable knot seams can bound a large geometric span.
    // Keep every distinct candidate, including the exact terminal endpoint.
    parameters.dedup_by(|a, b| *a == *b);
}

fn simplify_polyline(points: &[[f64; 2]], tolerance: f64) -> Vec<[f64; 2]> {
    if points.len() <= 2 || tolerance == 0.0 {
        return points.to_vec();
    }
    let mut keep = vec![false; points.len()];
    keep[0] = true;
    keep[points.len() - 1] = true;
    let mut ranges = vec![(0usize, points.len() - 1)];
    while let Some((start, end)) = ranges.pop() {
        let mut farthest = None;
        let mut distance = tolerance;
        let from = Vec2::from(points[start]);
        let along = Vec2::from(points[end]) - from;
        let squared = along.length_squared();
        let mut previous_parameter = 0.0;
        let mut reversal = None;
        for index in start + 1..end {
            let point = Vec2::from(points[index]);
            let parameter = if squared > 0.0 {
                (point - from).dot(along) / squared
            } else {
                0.0
            };
            if parameter + 1e-12 < previous_parameter {
                reversal = Some(index);
                break;
            }
            previous_parameter = parameter;
            let here = point.distance_to_segment(from, Vec2::from(points[end]));
            if here > distance {
                distance = here;
                farthest = Some(index);
            }
        }
        if reversal.is_none() && previous_parameter > 1.0 + 1e-12 {
            reversal = Some(end - 1);
        }
        if let Some(index) = reversal.or(farthest) {
            keep[index] = true;
            ranges.push((start, index));
            ranges.push((index, end));
        }
    }
    points
        .iter()
        .copied()
        .zip(keep)
        .filter_map(|(point, keep)| keep.then_some(point))
        .collect()
}

type CubicSegment = ([[f64; 2]; 4], f64);

fn push_line_segment(segments: &mut Vec<CubicSegment>, from: Vec2, to: Vec2) {
    let length = from.distance(to);
    if length == 0.0 {
        return;
    }
    segments.push((
        [
            from.into(),
            from.lerp(to, 1.0 / 3.0).into(),
            from.lerp(to, 2.0 / 3.0).into(),
            to.into(),
        ],
        length,
    ));
}

fn rounded_polyline(points: &[[f64; 2]], allowance: f64) -> Option<NurbsCurve> {
    let mut segments = Vec::<CubicSegment>::new();
    let mut current = Vec2::from(points[0]);
    for window in points.windows(3) {
        let previous = Vec2::from(window[0]);
        let corner = Vec2::from(window[1]);
        let next = Vec2::from(window[2]);
        let incoming = (corner - previous).normalize()?;
        let outgoing = (next - corner).normalize()?;
        let trim = allowance
            .min(previous.distance(corner) * 0.5)
            .min(corner.distance(next) * 0.5);
        let entry = corner - incoming * trim;
        let exit = corner + outgoing * trim;
        push_line_segment(&mut segments, current, entry);
        if entry.distance(exit) > 0.0 {
            segments.push((
                [entry.into(), corner.into(), corner.into(), exit.into()],
                entry.distance(corner) + corner.distance(exit),
            ));
        }
        current = exit;
    }
    push_line_segment(&mut segments, current, Vec2::from(*points.last()?));

    let (first, rest) = segments.split_first()?;
    let mut control_points = first.0.to_vec();
    let mut knots = vec![0.0; 4];
    let mut parameter = first.1;
    for segment in rest {
        knots.extend([parameter; 3]);
        control_points.extend_from_slice(&segment.0[1..]);
        parameter += segment.1;
    }
    knots.extend([parameter; 4]);
    NurbsCurve::new_strict(3, control_points.clone(), knots, vec![1.0; control_points.len()])
}

/// In-place Thomas solve for a tridiagonal system: `a` sub-diagonal, `b` main,
/// `c` super, `d` right-hand side, overwritten with the solution.
fn solve_tridiagonal(a: &[f64], b: &[f64], c: &[f64], d: &mut [f64]) {
    let n = d.len();
    let mut scratch = vec![0.0f64; n];
    scratch[0] = c[0] / b[0];
    d[0] /= b[0];
    for i in 1..n {
        let m = b[i] - a[i] * scratch[i - 1];
        scratch[i] = c[i] / m;
        d[i] = (d[i] - a[i] * d[i - 1]) / m;
    }
    for i in (0..n - 1).rev() {
        d[i] -= scratch[i] * d[i + 1];
    }
}


#[cfg(test)]
mod tests {
    #[test]
    fn nearest_projection_keeps_an_endpoint_after_an_adjacent_short_span() {
        let from = 1.0 - 2_f64.powi(-50);
        let curve = super::NurbsCurve::new_strict(1,
            vec![[-10., 0.], [0., 0.], [1., 0.]],
            vec![0., 0., from, 1., 1.], vec![1.; 3]).unwrap();
        assert_eq!(curve.parameter_at([1., 0.]), 1.0);
        assert_eq!(curve.point_at(1.0), [1., 0.]);
    }
    #[test]
    fn knot_insertion_preserves_unchanged_source_controls_bitwise() {
        let points = vec![[1e-5, 0.999], [1e-5, 1.1], [-0.3, 1.5], [-0.5, 1.5]];
        let mut curve = super::NurbsCurve::new_strict(3, points.clone(),
            vec![0., 0., 0., 0., 1., 1., 1., 1.], vec![1.; 4]).unwrap();
        for _ in 0..3 {
            curve.insert_knot(0.5);
            assert_eq!(curve.control_points().first(), points.first());
            assert_eq!(curve.control_points().last(), points.last());
            assert_eq!(curve.point_at(0.0), points[0]);
            assert_eq!(curve.point_at(1.0), points[3]);
        }
    }
    use super::*;

    fn close(a: [f64; 2], b: [f64; 2], slack: f64) -> bool {
        (a[0] - b[0]).abs() < slack && (a[1] - b[1]).abs() < slack
    }

    /// Degree 1 is a polyline, which makes the expected answers obvious.
    fn linear() -> NurbsCurve {
        NurbsCurve::new(
            1,
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]],
            Vec::new(),
            None,
        )
        .unwrap()
    }

    /// A rational quarter circle of radius 100 about the origin, the standard
    /// case where ignoring weights gives a plausible but wrong answer.
    fn rational_quarter() -> NurbsCurve {
        let weight = std::f64::consts::FRAC_PI_4.cos();
        NurbsCurve::new(
            2,
            vec![[100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            Some(vec![1.0, weight, 1.0]),
        )
        .unwrap()
    }

    #[test]
    fn freehand_fit_stays_within_tolerance() {
        let source = [[0.0, 0.0], [1.0, 0.8], [2.0, -0.6], [3.0, 0.0]];
        let tolerance = 0.4;
        let curve = NurbsCurve::fit_polyline(&source, tolerance).unwrap();
        for point in curve.tessellate(32) {
            let distance = source
                .windows(2)
                .map(|pair| {
                    Vec2::from(point)
                        .distance_to_segment(pair[0].into(), pair[1].into())
                })
                .fold(f64::INFINITY, f64::min);
            assert!(distance <= tolerance + 1e-9);
        }
        for point in source {
            let on_curve = curve.point_at(curve.parameter_at(point));
            assert!(Vec2::from(point).distance(on_curve.into()) <= tolerance + 1e-9);
        }
    }

    #[test]
    fn zero_freehand_tolerance_keeps_the_polyline() {
        let source = [[0.0, 0.0], [1.0, 2.0], [3.0, 1.0]];
        let curve = NurbsCurve::fit_polyline(&source, 0.0).unwrap();
        assert_eq!(curve.degree(), 1);
        assert_eq!(curve.control_points(), source.as_slice());
    }

    #[test]
    fn the_derivative_matches_a_difference_quotient() {
        for curve in [linear(), rational_quarter()] {
            let (start, end) = curve.domain();
            let width = end - start;
            let step = width * 1e-6;
            // Sampled between the tenths rather than on them, so no sample
            // lands on an interior knot. A degree-one curve has a corner at
            // each of those, where the derivative genuinely jumps and a
            // central difference reports the average of the two sides — it
            // would be measuring its own blind spot, not the curve.
            for i in 0..10 {
                let u = start + width * ((i as f64 + 0.5) / 10.0);
                let analytic = curve.derivative_at_knot(u);
                let before = curve.point_at_knot(u - step);
                let after = curve.point_at_knot(u + step);
                let numeric = [
                    (after[0] - before[0]) / (2.0 * step),
                    (after[1] - before[1]) / (2.0 * step),
                ];
                let scale = numeric[0].abs().max(numeric[1].abs()).max(1.0);
                assert!(
                    close(analytic, numeric, 1e-4 * scale),
                    "u={u}: {analytic:?} vs {numeric:?}"
                );
            }
        }
    }

    #[test]
    fn the_derivative_of_a_circle_is_perpendicular_to_its_radius() {
        // The check a difference quotient could also pass, but which pins the
        // weights: on a rational circle the tangent is exactly perpendicular
        // to the radius everywhere, and dropping the weights breaks that.
        let curve = rational_quarter();
        for i in 0..=10 {
            let t = i as f64 / 10.0;
            let point = Vec2::from(curve.point_at(t));
            let slope = Vec2::from(curve.derivative_at(t));
            assert!(
                (point.length() - 100.0).abs() < 1e-9,
                "not on the circle at {t}"
            );
            let alignment = point.normalize().unwrap().dot(slope.normalize().unwrap());
            assert!(alignment.abs() < 1e-9, "t={t}: alignment {alignment}");
        }
    }

    #[test]
    fn the_unit_parameter_derivative_scales_with_the_domain() {
        // `derivative_at` composes with `point_at`, so its magnitude is the
        // knot derivative times the domain width — the factor that makes a
        // length integral over 0..=1 come out right.
        let curve = rational_quarter();
        let (start, end) = curve.domain();
        let width = end - start;
        let by_knot = curve.derivative_at_knot(start + 0.5 * width);
        let by_unit = curve.derivative_at(0.5);
        assert!(close(
            by_unit,
            [by_knot[0] * width, by_knot[1] * width],
            1e-9
        ));
    }

    #[test]
    fn a_straight_run_has_a_constant_derivative() {
        // Degree one, so each span is a straight segment and the derivative
        // is the segment vector scaled by how much parameter it spans.
        let curve = linear();
        let first = curve.derivative_at_knot(0.25);
        let second = curve.derivative_at_knot(0.4);
        assert!(close(first, second, 1e-9), "{first:?} vs {second:?}");
        assert!(first[1].abs() < 1e-9, "the first span runs along X");
    }

    /// A cubic with an uneven knot vector, which is where the difference
    /// between mirroring the knots and regenerating them shows.
    fn uneven() -> NurbsCurve {
        NurbsCurve::new(
            3,
            vec![
                [0.0, 0.0],
                [1.0, 6.0],
                [4.0, 6.0],
                [6.0, 0.0],
                [9.0, 4.0],
                [12.0, 0.0],
            ],
            vec![0.0, 0.0, 0.0, 0.0, 0.2, 0.9, 1.0, 1.0, 1.0, 1.0],
            None,
        )
        .unwrap()
    }

    #[test]
    fn reversing_traces_the_same_curve_backwards() {
        for curve in [linear(), uneven(), rational_quarter()] {
            let back = curve.reversed();
            for i in 0..=20 {
                let t = i as f64 / 20.0;
                assert!(
                    close(curve.point_at(t), back.point_at(1.0 - t), 1e-9),
                    "t={t}: {:?} vs {:?}",
                    curve.point_at(t),
                    back.point_at(1.0 - t)
                );
            }
        }
    }

    #[test]
    fn regenerating_the_knots_instead_would_move_the_curve() {
        // The failure this guards: reversing the control points and then
        // rebuilding a clamped *uniform* knot vector looks right and changes
        // the shape of any curve whose knots are not evenly spaced.
        let curve = uneven();
        let naive = NurbsCurve::new(
            curve.degree(),
            curve.control_points().iter().rev().copied().collect(),
            clamped_uniform_knots(curve.degree(), curve.control_points().len()),
            None,
        )
        .unwrap();
        let worst = (0..=20)
            .map(|i| {
                let t = i as f64 / 20.0;
                Vec2::from(curve.point_at(t)).distance(Vec2::from(naive.point_at(1.0 - t)))
            })
            .fold(0.0, f64::max);
        assert!(worst > 0.1, "the two agreed to within {worst}");
    }

    #[test]
    fn reversing_twice_is_the_original() {
        let curve = uneven();
        let there_and_back = curve.reversed().reversed();
        for i in 0..=10 {
            let t = i as f64 / 10.0;
            assert!(close(curve.point_at(t), there_and_back.point_at(t), 1e-12));
        }
    }

    #[test]
    fn elevating_the_degree_does_not_move_the_curve() {
        for curve in [linear(), uneven(), rational_quarter()] {
            let raised = curve.elevated(1).unwrap();
            assert_eq!(raised.degree(), curve.degree() + 1);
            for i in 0..=20 {
                let t = i as f64 / 20.0;
                assert!(
                    close(curve.point_at(t), raised.point_at(t), 1e-9),
                    "degree {} at t={t}: {:?} vs {:?}",
                    curve.degree(),
                    curve.point_at(t),
                    raised.point_at(t)
                );
            }
        }
    }

    #[test]
    fn elevating_a_rational_curve_keeps_it_rational() {
        let curve = rational_quarter();
        let raised = curve.elevated(1).unwrap();
        assert!(raised.is_rational());
        // Still tracing the circle of radius 100 it started as.
        for i in 0..=10 {
            let point = Vec2::from(raised.point_at(i as f64 / 10.0));
            assert!((point.length() - 100.0).abs() < 1e-9, "{point:?}");
        }
    }

    #[test]
    fn elevating_by_more_than_one_step_compounds() {
        let curve = uneven();
        let raised = curve.elevated(3).unwrap();
        assert_eq!(raised.degree(), curve.degree() + 3);
        for i in 0..=10 {
            let t = i as f64 / 10.0;
            assert!(close(curve.point_at(t), raised.point_at(t), 1e-8));
        }
    }

    #[test]
    fn elevating_by_nothing_has_nothing_to_do() {
        assert!(uneven().elevated(0).is_none());
    }

    #[test]
    fn an_unclamped_curve_is_refused_rather_than_raised_to_a_different_curve() {
        // Its domain is [2, 4], so its first span does not start at control
        // point 0. Reading the Bezier points from the control polygon would
        // describe another curve, so elevation refuses it.
        let curve = NurbsCurve::new(
            2,
            vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0], [3.0, 2.0]],
            vec![0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0],
            None,
        )
        .unwrap();
        assert!(curve.elevated(1).is_none());
    }

    #[test]
    fn a_clamped_curve_starts_and_ends_on_its_outer_control_points() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        assert!(close(curve.point_at(0.0), [0.0, 0.0], 1e-9));
        assert!(close(curve.point_at(1.0), [5.0, 0.0], 1e-9));
    }

    #[test]
    fn degree_one_reproduces_the_control_polygon() {
        let curve = linear();
        assert!(close(curve.point_at(0.0), [0.0, 0.0], 1e-9));
        assert!(close(curve.point_at(0.5), [10.0, 0.0], 1e-9));
        assert!(close(curve.point_at(1.0), [10.0, 10.0], 1e-9));
        assert!(close(curve.point_at(0.25), [5.0, 0.0], 1e-9));
    }

    #[test]
    fn a_curve_stays_inside_its_control_polygon_bounds() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        for i in 0..=50 {
            let p = curve.point_at(i as f64 / 50.0);
            assert!((0.0..=5.0).contains(&p[0]), "x escaped: {p:?}");
            assert!((0.0..=5.0).contains(&p[1]), "y escaped: {p:?}");
        }
    }

    #[test]
    fn weights_are_applied_rather_than_ignored() {
        // The standard rational quarter circle: three control points, the
        // middle one weighted 1/sqrt(2). Evaluated as a polynomial it misses
        // the unit circle badly; evaluated rationally it lies on it.
        let weight = std::f64::consts::FRAC_1_SQRT_2;
        let control = vec![[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
        let knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];

        let rational =
            NurbsCurve::new(2, control.clone(), knots.clone(), Some(vec![1.0, weight, 1.0]))
                .unwrap();
        assert!(rational.is_rational());
        for i in 0..=20 {
            let p = rational.point_at(i as f64 / 20.0);
            let radius = (p[0] * p[0] + p[1] * p[1]).sqrt();
            assert!(
                (radius - 1.0).abs() < 1e-9,
                "rational curve left the unit circle: {radius}"
            );
        }

        // Same control net without weights is a parabola, not a circle — the
        // difference this test exists to keep.
        let polynomial = NurbsCurve::new(2, control, knots, None).unwrap();
        assert!(!polynomial.is_rational());
        let middle = polynomial.point_at(0.5);
        let radius = (middle[0] * middle[0] + middle[1] * middle[1]).sqrt();
        assert!(
            (radius - 1.0).abs() > 0.05,
            "expected the unweighted curve to miss the circle, got {radius}"
        );
    }

    /// A knot vector of the wrong length describes no curve. The strict
    /// constructor refuses it rather than inventing a uniform one, which would
    /// draw a different curve from the data's.
    #[test]
    fn a_malformed_knot_vector_is_refused_by_the_strict_constructor() {
        let control = vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0], [3.0, 2.0]];
        assert!(
            NurbsCurve::new_strict(2, control.clone(), vec![0.0, 1.0], vec![1.0; 4]).is_none(),
            "a knot vector nowhere near the right length is refused"
        );
        let valid = NurbsCurve::new_strict(2, control, clamped_uniform_knots(2, 4), vec![1.0; 4])
            .unwrap();
        assert!(close(valid.point_at(0.0), [0.0, 0.0], 1e-9));
        assert!(close(valid.point_at(1.0), [3.0, 2.0], 1e-9));
    }

    #[test]
    fn too_few_control_points_is_not_a_curve() {
        assert!(NurbsCurve::new(3, vec![[0.0, 0.0], [1.0, 1.0]], Vec::new(), None).is_none());
        assert!(NurbsCurve::new(0, vec![[0.0, 0.0], [1.0, 1.0]], Vec::new(), None).is_none());
    }

    /// The general constructor refuses malformed knots and weights instead of
    /// quietly drawing a different curve: a wrong-length knot vector, an
    /// unsorted one and a zero weight all come back `None`. The empty knot
    /// vector and absent weights are the two requests for the default, and
    /// still build.
    #[test]
    fn the_constructor_refuses_malformed_knots_and_weights_rather_than_repairing_them() {
        let control = vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0], [3.0, 2.0]];
        assert!(
            NurbsCurve::new(2, control.clone(), vec![0.0, 1.0], None).is_none(),
            "a knot vector of the wrong length is refused"
        );
        assert!(
            NurbsCurve::new(2, control.clone(), vec![0.0, 0.0, 0.0, 1.0, 0.5, 1.0, 1.0], None)
                .is_none(),
            "an unsorted knot vector is refused"
        );
        assert!(
            NurbsCurve::new(2, control.clone(), Vec::new(), Some(vec![1.0, 0.0, 1.0, 1.0]))
                .is_none(),
            "a zero weight is refused"
        );
        assert!(
            NurbsCurve::new(2, control.clone(), Vec::new(), Some(vec![1.0, 1.0])).is_none(),
            "a weight list of the wrong length is refused"
        );
        let default = NurbsCurve::new(2, control, Vec::new(), None)
            .expect("an empty knot vector and absent weights build the default curve");
        assert!(close(default.point_at(0.0), [0.0, 0.0], 1e-9));
        assert!(close(default.point_at(1.0), [3.0, 2.0], 1e-9));
    }

    /// Weights that are not positive describe no curve, so the strict
    /// constructor refuses them rather than replacing them with ones.
    #[test]
    fn nonsense_weights_are_refused_by_the_strict_constructor() {
        let control = vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0]];
        let knots = clamped_uniform_knots(2, 3);
        assert!(
            NurbsCurve::new_strict(2, control.clone(), knots.clone(), vec![1.0, 0.0, 1.0]).is_none(),
            "a zero weight is refused"
        );
        assert!(
            NurbsCurve::new_strict(2, control, knots, vec![1.0, -2.0, 1.0]).is_none(),
            "a negative weight is refused"
        );
    }

    #[test]
    fn the_parameter_inverts_the_evaluation() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0], [8.0, -3.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        for i in 1..10 {
            let t = i as f64 / 10.0;
            let point = curve.point_at(t);
            let recovered = curve.parameter_at(point);
            assert!(
                (recovered - t).abs() < 1e-4,
                "asked for {t}, got back {recovered}"
            );
        }
    }

    #[test]
    fn a_point_off_the_curve_projects_onto_it() {
        let curve = linear();
        // Above the middle of the first, horizontal, segment and nearer to it
        // than to the vertical one.
        let t = curve.parameter_at([5.0, 3.0]);
        assert!(
            close(curve.point_at(t), [5.0, 0.0], 1e-3),
            "expected the foot of the perpendicular, got {:?}",
            curve.point_at(t)
        );
    }

    #[test]
    fn bernstein_isolation_keeps_two_roots_too_close_for_a_residual_cutoff() {
        let delta = 1e-7;
        // In Bernstein degree two this represents
        // (t - (0.5-delta)) (t - (0.5+delta)). The midpoint residual is below
        // the coefficient-roundoff bound, but it is not a root; both signed
        // branches must remain available through subdivision.
        let roots = isolate_bernstein_roots(&[
            0.25 - delta * delta,
            -0.25 - delta * delta,
            0.25 - delta * delta,
        ]);
        assert_eq!(roots.len(), 2, "roots={roots:?}");
        assert!((roots[0] - (0.5 - delta)).abs() < 2e-8, "roots={roots:?}");
        assert!((roots[1] - (0.5 + delta)).abs() < 2e-8, "roots={roots:?}");
    }

    #[test]
    fn nearest_query_keeps_source_spans_after_a_full_multiplicity_knot() {
        let curve = NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [4.0, 1.0]],
            vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        let parameter = curve.parameter_at([2.2, 1.1]);
        let nearest = curve.point_at(parameter);
        assert!((parameter - 0.7).abs() < 1e-12, "t={parameter}");
        assert!(close(nearest, [2.2, 1.0], 1e-12), "{nearest:?}");
        assert!((nearest[0] - 2.2).hypot(nearest[1] - 1.1) <= 0.1 + 1e-12);
    }

    #[test]
    fn nearest_query_can_return_the_representable_left_limit_at_a_jump() {
        let curve = NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [4.0, 1.0]],
            vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        let parameter = curve.parameter_at([1.0, 0.2]);
        let nearest = curve.point_at(parameter);
        assert!(parameter < 0.5, "left limit must stay on its source branch: t={parameter}");
        assert!(
            (nearest[0] - 1.0).hypot(nearest[1] - 0.2) <= 0.2 + 1e-12,
            "{nearest:?}"
        );
        assert!((nearest[0] - 1.0).abs() < 1e-12 && nearest[1].abs() < 1e-12);
        let feet = curve.stationary_parameters([1.0, 0.2], Stationarity::Distance);
        assert!(feet.iter().any(|root| *root < 0.5), "left endpoint missing: {feet:?}");
        assert!(feet.iter().any(|root| *root == 0.5), "right endpoint missing: {feet:?}");
    }

    #[test]
    fn full_multiplicity_knots_preserve_both_source_endpoints_and_elevation() {
        let curve = NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [4.0, 1.0]],
            vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        assert_eq!(
            curve.one_sided_discontinuity_endpoints(),
            Some(vec![(0.5, [1.0, 0.0], [1.0, 1.0])])
        );

        let raised = curve.elevated(1).unwrap();
        assert_eq!(raised.degree(), 2);
        assert_eq!(raised.point_at(0.25), [0.5, 0.0]);
        assert_eq!(raised.point_at(0.5), [1.0, 1.0]);
        assert_eq!(raised.point_at(0.75), [2.5, 1.0]);
        assert_eq!(
            raised.one_sided_discontinuity_endpoints(),
            Some(vec![(0.5, [1.0, 0.0], [1.0, 1.0])])
        );
    }

    #[test]
    fn splitting_or_trimming_at_a_full_multiplicity_knot_does_not_bridge_the_gap() {
        let curve = NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [4.0, 1.0]],
            vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        let (left, right) = curve.split_at(0.5).unwrap();
        assert_eq!(left.control_points(), &[[0.0, 0.0], [1.0, 0.0]]);
        assert_eq!(right.control_points(), &[[1.0, 1.0], [4.0, 1.0]]);
        assert_eq!(left.point_at(1.0), [1.0, 0.0]);
        assert_eq!(right.point_at(0.0), [1.0, 1.0]);

        let left_span = curve.trimmed(0.0, 0.5).unwrap();
        let right_span = curve.trimmed(0.5, 1.0).unwrap();
        assert_eq!(left_span.control_points(), left.control_points());
        assert_eq!(right_span.control_points(), right.control_points());
        assert_eq!(curve.control_hull_on_interval(0.0, 0.5), Some(([0.0, 0.0], [1.0, 0.0])));
        assert_eq!(curve.control_hull_on_interval(0.5, 1.0), Some(([1.0, 1.0], [4.0, 1.0])));
        assert_eq!(
            curve.flatness_bound_on_interval(0.0, 0.5, [0.0, 0.0], [1.0, 0.0]),
            Some(0.0)
        );
        assert_eq!(
            curve.flatness_bound_on_interval(0.5, 1.0, [1.0, 1.0], [4.0, 1.0]),
            Some(0.0)
        );
    }

    #[test]
    fn full_multiplicity_span_controls_contribute_both_bounds() {
        let curve = NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 20.0], [1.0, 0.0], [2.0, 1.0]],
            vec![0.0, 0.0, 0.5, 0.5, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        let endpoints = curve.one_sided_discontinuity_endpoints().unwrap();
        assert_eq!(endpoints, vec![(0.5, [1.0, 20.0], [1.0, 0.0])]);
        assert_eq!(
            curve.control_hull_on_interval(0.0, 1.0),
            Some(([0.0, 0.0], [2.0, 20.0]))
        );
    }

    #[test]
    fn nearest_projection_searches_a_short_rational_knot_span() {
        // The final source span is only 1e-6 of the parameter domain and
        // crosses the query exactly. The older global sample grid selected
        // the earlier horizontal span, one unit away.
        let curve = NurbsCurve::new(
            1,
            vec![[-10.0, 1.0], [10.0, 1.0], [-10.0, 10.0], [10.0, -10.0]],
            vec![0.0, 0.0, 0.5, 0.999_999, 1.0, 1.0],
            Some(vec![1.0, 2.0, 1.0, 3.0]),
        )
        .unwrap();
        let parameter = curve.parameter_at([0.0, 0.0]);
        let nearest = curve.point_at(parameter);
        let source_start = 0.999_999_f64;
        let expected = source_start + (1.0 - source_start) * 0.25;
        assert_eq!(parameter, expected, "t={parameter}, expected={expected}");
        let residual = nearest[0].hypot(nearest[1]);
        let source_speed = 26.666_666_666_666_7_f64.hypot(26.666_666_666_666_7)
            / (1.0 - source_start);
        // Around normalized t≈1, one parameter ULP already moves this source
        // span by several nanometres. A 1e-10 world-unit assertion is below
        // the representable parameter floor for this known source speed.
        assert!(residual <= 2.0 * f64::EPSILON * source_speed, "{residual}");
        assert!(residual < 1e-8, "{residual}");

        let feet = curve.stationary_parameters([0.0, 0.0], Stationarity::Distance);
        assert!(feet.iter().any(|t| (*t - parameter).abs() < 1e-12), "{feet:?}");
        for t in feet {
            let point = curve.point_at(t);
            let tangent = curve.derivative_at(t);
            let offset_length = point[0].hypot(point[1]);
            let tangent_length = tangent[0].hypot(tangent[1]);
            let residual = (point[0] * tangent[0] + point[1] * tangent[1]).abs();
            let source_coordinate_scale = curve
                .control_points()
                .iter()
                .flatten()
                .map(|value| value.abs())
                .fold(0.0_f64, f64::max);
            let coordinate_resolution = source_coordinate_scale * f64::EPSILON * 2.0;
            let parameter_resolution = t.abs().max(1.0) * f64::EPSILON;
            let position_resolution = parameter_resolution * tangent_length + coordinate_resolution;
            // Near an exact intersection of the source and query, the angle
            // ratio is ill-conditioned. Bound dot error by the relative
            // stationarity allowance plus position error from one parameter
            // ULP and coordinate representation.
            let residual_bound = 1e-8 * offset_length * tangent_length
                + position_resolution * tangent_length;
            assert!(
                residual <= residual_bound,
                "t={t}, residual={residual}, bound={residual_bound}"
            );
        }
    }

    #[test]
    fn projection_is_stable_for_scaled_and_translated_rational_curves() {
        let base = rational_quarter();
        let base_parameter = base.parameter_at([200.0, 200.0]);
        assert!((base_parameter - 0.5).abs() < 1e-10);

        let small = NurbsCurve::new(
            base.degree,
            base.control_points
                .iter()
                .map(|[x, y]| [x * 1e-14, y * 1e-14])
                .collect(),
            base.knots.clone(),
            Some(base.weights.clone()),
        )
        .unwrap();
        let small_parameter = small.parameter_at([2e-12, 2e-12]);
        assert!((small_parameter - 0.5).abs() < 1e-10, "t={small_parameter}");
        assert!(close(small.point_at(small_parameter), [100.0 / 2.0_f64.sqrt() * 1e-14; 2], 1e-24));

        let origin = [512_345.678, 4_512_345.678];
        let translated = NurbsCurve::new(
            base.degree,
            base.control_points
                .iter()
                .map(|[x, y]| [x + origin[0], y + origin[1]])
                .collect(),
            base.knots.clone(),
            Some(base.weights.clone()),
        )
        .unwrap();
        let translated_parameter = translated.parameter_at([origin[0] + 200.0, origin[1] + 200.0]);
        assert!((translated_parameter - 0.5).abs() < 1e-9, "t={translated_parameter}");
        let nearest = translated.point_at(translated_parameter);
        let expected = [
            origin[0] + 100.0 / 2.0_f64.sqrt(),
            origin[1] + 100.0 / 2.0_f64.sqrt(),
        ];
        assert!(close(nearest, expected, 2e-7), "{nearest:?} vs {expected:?}");
    }

    #[test]
    fn exact_interval_hulls_keep_representable_tiny_subcurves() {
        let curve = NurbsCurve::new(
            1,
            vec![[0.0, 0.0], [10.0, 0.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        let (minimum, maximum) = curve.control_hull_on_interval(1e-14, 2e-14).unwrap();
        assert!((minimum[0] - 1e-13).abs() < 1e-27, "{minimum:?}");
        assert!((maximum[0] - 2e-13).abs() < 1e-27, "{maximum:?}");
        assert!(curve.control_hull_on_interval(1e-14, 1e-14).is_none());
    }

    #[test]
    fn normalized_source_knot_spans_keep_bitwise_endpoint_evaluations() {
        let curve = NurbsCurve::new(
            1,
            vec![[0.0, 0.0], [1.0, 1.0], [2.0, 0.0], [3.0, 1.0]],
            vec![0.0, 0.0, 1.0, 2.0, 3.0, 3.0],
            None,
        )
        .unwrap();
        for knot_index in 1..=2 {
            let from = (knot_index - 1) as f64 / 3.0;
            let to = knot_index as f64 / 3.0;
            let source_start = curve.point_at(from);
            let source_end = curve.point_at(to);
            let span = curve.trimmed(from, to).unwrap();
            assert_eq!(span.point_at(0.0), source_start);
            assert_eq!(span.point_at(1.0), source_end);

            let (left, right) = curve.split_at(to).unwrap();
            assert_eq!(left.point_at(1.0), source_end);
            assert_eq!(right.point_at(0.0), source_end);
        }
    }

    #[test]
    fn tessellation_keeps_both_ends_and_stays_on_the_curve() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0], [8.0, -3.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        let points = curve.tessellate(8);
        assert!(close(points[0], curve.point_at(0.0), 1e-9));
        assert!(close(*points.last().unwrap(), curve.point_at(1.0), 1e-9));
        assert!(points.len() > 8, "expected a span per knot interval");
    }

    #[test]
    fn a_closed_curve_is_recognised() {
        let open = linear();
        assert!(!open.is_closed());

        let closed = NurbsCurve::new(
            1,
            vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 0.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        assert!(closed.is_closed());
    }

    #[test]
    fn a_tiny_open_spline_is_not_closed_by_a_world_unit_cutoff() {
        let curve = NurbsCurve::new_strict(
            2,
            vec![[1e-13, 0.0], [1e-13, 1e-13], [0.0, 1e-13]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![1.0, std::f64::consts::FRAC_1_SQRT_2, 1.0],
        )
        .unwrap();
        assert!(!curve.is_closed());
    }

    #[test]
    fn strict_source_rejects_a_zero_width_active_domain() {
        assert!(NurbsCurve::new_strict(
            1,
            vec![[0.0, 0.0], [1.0, 0.0]],
            vec![0.0, 1.0, 1.0, 2.0],
            vec![1.0, 1.0],
        )
        .is_none());
    }

    #[test]
    fn inserting_a_knot_leaves_the_shape_alone() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0], [8.0, -3.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        let before: Vec<[f64; 2]> = (0..=40).map(|i| curve.point_at(i as f64 / 40.0)).collect();

        let mut inserted = curve.clone();
        inserted.insert_knot(0.37);
        assert_eq!(inserted.control_points().len(), curve.control_points().len() + 1);

        for (i, expected) in before.iter().enumerate() {
            let got = inserted.point_at(i as f64 / 40.0);
            assert!(close(got, *expected, 1e-9), "moved at {i}: {got:?} vs {expected:?}");
        }
    }

    #[test]
    fn both_halves_of_a_split_lie_on_the_original() {
        let curve = NurbsCurve::new(
            3,
            vec![[0.0, 0.0], [1.0, 5.0], [4.0, 5.0], [5.0, 0.0], [8.0, -3.0]],
            Vec::new(),
            None,
        )
        .unwrap();
        let (left, right) = curve.split_at(0.4).expect("should split");

        // The halves meet where the cut was, and each covers its own stretch.
        assert!(close(left.point_at(0.0), curve.point_at(0.0), 1e-9));
        assert!(close(left.point_at(1.0), curve.point_at(0.4), 1e-9));
        assert!(close(right.point_at(0.0), curve.point_at(0.4), 1e-9));
        assert!(close(right.point_at(1.0), curve.point_at(1.0), 1e-9));

        for i in 0..=20 {
            let f = i as f64 / 20.0;
            assert!(
                close(left.point_at(f), curve.point_at(f * 0.4), 1e-9),
                "left half drifted at {f}"
            );
            assert!(
                close(right.point_at(f), curve.point_at(0.4 + f * 0.6), 1e-9),
                "right half drifted at {f}"
            );
        }
    }

    #[test]
    fn splitting_a_rational_curve_keeps_it_rational() {
        let weight = std::f64::consts::FRAC_1_SQRT_2;
        let curve = NurbsCurve::new(
            2,
            vec![[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            Some(vec![1.0, weight, 1.0]),
        )
        .unwrap();
        let (left, right) = curve.split_at(0.5).expect("should split");
        // Both halves must still trace the unit circle.
        for half in [&left, &right] {
            for i in 0..=10 {
                let p = half.point_at(i as f64 / 10.0);
                let radius = (p[0] * p[0] + p[1] * p[1]).sqrt();
                assert!(
                    (radius - 1.0).abs() < 1e-9,
                    "half left the unit circle: {radius}"
                );
            }
        }
    }

    #[test]
    fn splitting_at_an_end_has_nothing_to_divide() {
        let curve = linear();
        assert!(curve.split_at(0.0).is_none());
        assert!(curve.split_at(1.0).is_none());
    }

    #[test]
    fn an_interpolated_curve_passes_through_every_fit_point() {
        let fit = [[0.0, 0.0], [1.0, 2.0], [3.0, 1.0], [5.0, 4.0]];
        let curve =
            NurbsCurve::interpolate(&fit, None, None, Parameterization::Chord).unwrap();
        // Each fit point sits at the knot value its parameterisation gave it,
        // and the joins carry multiplicity 3, so they are knots in the vector.
        let (start, end) = curve.domain();
        assert!(close(curve.point_at_knot(start), fit[0], 1e-9));
        assert!(close(curve.point_at_knot(end), fit[3], 1e-9));
        for target in fit {
            let t = curve.parameter_at(target);
            assert!(
                close(curve.point_at(t), target, 1e-6),
                "missed {target:?}, nearest was {:?}",
                curve.point_at(t)
            );
        }
    }

    #[test]
    fn two_fit_points_with_tangents_make_one_cubic() {
        // The case a drawing produces most often for a simple curve, and the
        // one that has no interior fit point to lean on.
        let fit = [[0.0, 0.0], [10.0, 0.0]];
        let curve = NurbsCurve::interpolate(
            &fit,
            Some([0.0, 1.0]),
            Some([0.0, -1.0]),
            Parameterization::Chord,
        )
        .unwrap();
        assert_eq!(curve.degree(), 3);
        assert_eq!(curve.control_points().len(), 4, "a single Bezier span");
        assert!(close(curve.point_at(0.0), fit[0], 1e-9));
        assert!(close(curve.point_at(1.0), fit[1], 1e-9));
        // Leaves upward and arrives heading downward, so it arches over.
        assert!(curve.point_at(0.5)[1] > 0.0, "should bow upward");
    }

    #[test]
    fn the_stored_tangents_are_followed_at_the_ends() {
        let fit = [[0.0, 0.0], [5.0, 0.0], [10.0, 0.0]];
        let curve = NurbsCurve::interpolate(
            &fit,
            Some([1.0, 2.0]),
            Some([1.0, -2.0]),
            Parameterization::Chord,
        )
        .unwrap();
        // Direction leaving the start, by finite difference.
        let a = curve.point_at(0.0);
        let b = curve.point_at(0.001);
        let leaving = (b[1] - a[1]) / (b[0] - a[0]);
        assert!((leaving - 2.0).abs() < 0.05, "left along {leaving}, wanted 2");

        let c = curve.point_at(0.999);
        let d = curve.point_at(1.0);
        let arriving = (d[1] - c[1]) / (d[0] - c[0]);
        assert!((arriving + 2.0).abs() < 0.05, "arrived along {arriving}");
    }

    #[test]
    fn interpolation_without_tangents_still_passes_through() {
        let fit = [[0.0, 0.0], [2.0, 3.0], [4.0, -1.0]];
        for mode in [
            Parameterization::Uniform,
            Parameterization::Centripetal,
            Parameterization::Chord,
        ] {
            let curve = NurbsCurve::interpolate(&fit, None, None, mode).unwrap();
            for target in fit {
                let t = curve.parameter_at(target);
                assert!(close(curve.point_at(t), target, 1e-6), "{mode:?} missed {target:?}");
            }
        }
    }

    #[test]
    fn an_interpolated_curve_can_be_split_like_any_other() {
        let fit = [[0.0, 0.0], [1.0, 2.0], [3.0, 1.0], [5.0, 4.0]];
        let curve =
            NurbsCurve::interpolate(&fit, None, None, Parameterization::Chord).unwrap();
        let (left, right) = curve.split_at(0.45).expect("should split");
        assert!(close(left.point_at(1.0), right.point_at(0.0), 1e-9));
        for i in 0..=10 {
            let f = i as f64 / 10.0;
            assert!(close(left.point_at(f), curve.point_at(f * 0.45), 1e-9));
        }
    }

    #[test]
    fn fewer_than_two_fit_points_is_not_a_curve() {
        assert!(NurbsCurve::interpolate(&[], None, None, Parameterization::Chord).is_none());
        assert!(
            NurbsCurve::interpolate(&[[1.0, 1.0]], None, None, Parameterization::Chord)
                .is_none()
        );
    }

    #[test]
    fn survey_coordinates_evaluate_without_drift() {
        let origin = [512_345.678, 4_512_345.678];
        let curve = NurbsCurve::new(
            3,
            vec![
                origin,
                [origin[0] + 1.0, origin[1] + 5.0],
                [origin[0] + 4.0, origin[1] + 5.0],
                [origin[0] + 5.0, origin[1]],
            ],
            Vec::new(),
            None,
        )
        .unwrap();
        assert!(close(curve.point_at(0.0), origin, 1e-6));
        assert!(
            close(curve.point_at(1.0), [origin[0] + 5.0, origin[1]], 1e-6),
            "end drifted"
        );
    }

    #[test]
    fn clamped_endpoint_evaluation_returns_the_exact_source_control_point() {
        let controls = [
            [-1e12, -1e12],
            [1e12, 1e12],
            [-1e12, 1e12],
            [1e-5, -1e-5],
        ];
        let curve = NurbsCurve::new_strict(
            3,
            controls.to_vec(),
            vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            vec![1.0; 4],
        )
        .unwrap();
        assert_eq!(curve.point_at(0.0), controls[0]);
        assert_eq!(curve.point_at(1.0), controls[3]);
    }
}

#[cfg(test)]
mod extension_tests {
    use super::NurbsCurve;

    /// The quadratic Bézier `(0,0) (1,2) (2,0)` on `[0, 1]`, as a clamped spline.
    fn quadratic(weights: Option<Vec<f64>>) -> NurbsCurve {
        NurbsCurve::new(
            2,
            vec![[0.0, 0.0], [1.0, 2.0], [2.0, 0.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            weights,
        )
        .expect("a valid quadratic")
    }

    /// The Bernstein polynomial of `quadratic` at `s`, which the span extends as.
    fn quadratic_at(s: f64) -> [f64; 2] {
        let (b0, b1, b2) = ((1.0 - s) * (1.0 - s), 2.0 * (1.0 - s) * s, s * s);
        [b0 * 0.0 + b1 * 1.0 + b2 * 2.0, b0 * 0.0 + b1 * 2.0 + b2 * 0.0]
    }

    /// The rational quadratic with weights `(1, 2, 1)` at `s`.
    fn rational_at(s: f64) -> [f64; 2] {
        let (b0, b1, b2) = ((1.0 - s) * (1.0 - s), 2.0 * (1.0 - s) * s * 2.0, s * s);
        let w = b0 + b1 + b2;
        [(b1 * 1.0 + b2 * 2.0) / w, (b1 * 2.0) / w]
    }

    /// Continuing a polynomial span reproduces the same polynomial beyond its
    /// end, and leaves the original span exactly where it was.
    #[test]
    fn extension_continues_the_end_polynomial_exactly() {
        let extended = quadratic(None).extended_end(1.0).expect("extends");
        assert_eq!(extended.domain(), (0.0, 2.0));
        for i in 0..=40 {
            let s = 2.0 * i as f64 / 40.0;
            let (got, want) = (extended.point_at_knot(s), quadratic_at(s));
            assert!(
                (got[0] - want[0]).hypot(got[1] - want[1]) <= 1e-12,
                "at knot {s}: {got:?} vs {want:?}"
            );
        }
    }

    /// A rational span is continued in homogeneous coordinates: the same
    /// rational function beyond its end, with weights kept.
    #[test]
    fn extension_of_a_rational_span_keeps_its_weights() {
        // Denominator 1 + 2s - 2s² is positive up to s ≈ 1.37, so a quarter
        // unit of continuation stays clear of the pole.
        let extended = quadratic(Some(vec![1.0, 2.0, 1.0])).extended_end(0.25).expect("extends");
        assert!(extended.is_rational());
        assert_eq!(extended.weights().len(), extended.control_points().len());
        assert_eq!(extended.domain(), (0.0, 1.25));
        for i in 0..=40 {
            let s = 1.25 * i as f64 / 40.0;
            let (got, want) = (extended.point_at_knot(s), rational_at(s));
            assert!((got[0] - want[0]).hypot(got[1] - want[1]) <= 1e-12, "at knot {s}");
        }
    }

    /// A rational continuation whose denominator changes sign is not a curve
    /// beyond that point, so it is refused rather than run through a pole.
    #[test]
    fn extension_stops_before_a_rational_denominator_vanishes() {
        // Denominator 1 + 4s − 4s² vanishes at s ≈ 1.207.
        let curve = quadratic(Some(vec![1.0, 3.0, 1.0]));
        assert!(curve.extended_end(0.1).is_some());
        assert!(curve.extended_end(0.5).is_none());
    }

    /// Extending the start runs the same polynomial backwards: its far end is
    /// the continuation at `s = −1`, and the original start is `s = 0`.
    #[test]
    fn start_extension_continues_the_polynomial_backwards() {
        let extended = quadratic(None).extended_start(1.0).expect("extends");
        let (lo, hi) = extended.domain();
        let beyond = extended.point_at_knot(lo);
        let want = quadratic_at(-1.0);
        assert!((beyond[0] - want[0]).hypot(beyond[1] - want[1]) <= 1e-12, "{beyond:?}");
        let original_start = extended.point_at_knot(lo + 1.0);
        assert!(original_start[0].hypot(original_start[1]) <= 1e-12, "{original_start:?}");
        assert!(hi > lo);
    }

    /// Interpolating a drawing at a millionth of its size gives the same curve,
    /// scaled: the chord floor is relative to the points, not an absolute 1e-9
    /// that would flatten every parameter spacing of a tiny drawing.
    #[test]
    fn interpolation_does_not_depend_on_the_units_of_the_drawing() {
        let base = [[0.0, 0.0], [1.0, 2.0], [3.0, 1.0], [4.0, 4.0], [6.0, 3.0]];
        let scale = 1e-10;
        let small: Vec<[f64; 2]> = base.iter().map(|p| [p[0] * scale, p[1] * scale]).collect();
        use crate::space::spline::Parameterization;
        for parameterization in [Parameterization::Chord, Parameterization::Centripetal] {
            let big = NurbsCurve::interpolate(&base, None, None, parameterization).unwrap();
            let tiny = NurbsCurve::interpolate(&small, None, None, parameterization).unwrap();
            for i in 0..=20 {
                let t = i as f64 / 20.0;
                let (a, b) = (big.point_at(t), tiny.point_at(t));
                for axis in 0..2 {
                    assert!(
                        (b[axis] - a[axis] * scale).abs() <= 1e-9 * scale,
                        "{parameterization:?} at t={t}: {b:?} is not {a:?} scaled"
                    );
                }
            }
        }
    }
}
