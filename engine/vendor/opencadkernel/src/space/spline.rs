//! de Boor's algorithm, over whatever a control point happens to be.
//!
//! A B-spline is evaluated by repeatedly taking weighted averages of nearby
//! control points, and nothing in that depends on how many numbers a control
//! point holds. A plane curve averages `(x, y, w)`, a space curve
//! `(x, y, z, w)`, and a surface averages rows of either — so the algorithm is
//! written once here rather than once per dimension.
//!
//! Homogeneous throughout: a rational curve is a polynomial one in a space
//! with an extra coordinate, and dividing by that coordinate at the end is
//! what makes it rational. Keeping the division out of the recursion is what
//! makes a weighted curve come out exactly right rather than nearly.

/// The value of a B-spline at knot parameter `u`.
///
/// `points` are the control points in whatever space they live in, already
/// homogeneous if the curve is rational. `knots` must hold
/// `points.len() + degree + 1` entries; a caller that cannot promise that
/// should build the curve through a type that checks.
pub fn de_boor<const N: usize>(
    degree: usize,
    knots: &[f64],
    points: &[[f64; N]],
    u: f64,
) -> [f64; N] {
    de_boor_by(degree, knots, points.len(), u, |index| points[index])
}

pub(crate) fn de_boor_by<const N: usize, F>(
    degree: usize,
    knots: &[f64],
    point_count: usize,
    u: f64,
    mut point_at: F,
) -> [f64; N]
where
    F: FnMut(usize) -> [f64; N],
{
    if point_count == 0 {
        return [0.0; N];
    }
    if degree == 0 {
        let index = knots
            .iter()
            .rposition(|knot| *knot <= u)
            .unwrap_or(0)
            .min(point_count - 1);
        return point_at(index);
    }
    let last = point_count - 1;
    let span = span_of(degree, knots, last, u);
    const STACK_POINTS: usize = 16;
    if degree < STACK_POINTS {
        let mut working = [[0.0; N]; STACK_POINTS];
        for (step, slot) in working.iter_mut().enumerate().take(degree + 1) {
            *slot = point_at(span + step - degree);
        }
        return blend(degree, knots, span, u, &mut working[..=degree]);
    }
    let mut working = (0..=degree)
        .map(|step| point_at(span + step - degree))
        .collect::<Vec<_>>();
    blend(degree, knots, span, u, &mut working)
}

fn blend<const N: usize>(
    degree: usize,
    knots: &[f64],
    span: usize,
    u: f64,
    working: &mut [[f64; N]],
) -> [f64; N] {
    for round in 1..=degree {
        for step in (round..=degree).rev() {
            let index = span + step - degree;
            let lower = knots[index];
            let upper = knots[index + degree + 1 - round];
            let alpha = if upper == lower {
                0.0
            } else {
                (u - lower) / (upper - lower)
            };
            let (previous, current) = (working[step - 1], working[step]);
            for (slot, (before, after)) in working[step]
                .iter_mut()
                .zip(previous.iter().zip(current.iter()))
            {
                *slot = (1.0 - alpha) * before + alpha * after;
            }
        }
    }
    working[degree]
}

/// Which knot span `u` falls in, found by bisection.
///
/// Past the end it is the last span rather than none: a parameter at exactly
/// the domain's top is on the curve, and reporting it as outside would leave
/// every curve one point short.
pub fn span_of(degree: usize, knots: &[f64], last: usize, u: f64) -> usize {
    if u >= knots[last + 1] {
        return last;
    }
    let mut low = degree;
    let mut high = last + 1;
    while high - low > 1 {
        let middle = (low + high) / 2;
        if u < knots[middle] {
            high = middle;
        } else {
            low = middle;
        }
    }
    low
}

/// A clamped uniform knot vector: `degree + 1` zeros, evenly spaced interior
/// values, then `degree + 1` ones.
///
/// Clamped so the curve starts at its first control point and ends at its
/// last, which is what every drawing format assumes and what makes a spline
/// joinable to what comes before and after it.
pub fn clamped_uniform_knots(degree: usize, control_point_count: usize) -> Vec<f64> {
    let spans = control_point_count.saturating_sub(degree);
    let mut knots = Vec::with_capacity(control_point_count + degree + 1);
    knots.extend(std::iter::repeat_n(0.0, degree + 1));
    for step in 1..spans {
        knots.push(step as f64 / spans.max(1) as f64);
    }
    knots.extend(std::iter::repeat_n(1.0, degree + 1));
    knots
}

/// Fit-point spacing used by spline interpolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Parameterization {
    Uniform,
    Centripetal,
    Chord,
}

/// Natural or endpoint-clamped C² interpolation in any coordinate dimension.
/// The returned polynomial B-spline passes through every fit point; it is
/// not a polyline approximation. Parameter spans use the full source-space
/// distance, so a spatial fit never changes when viewed in another plane.
pub(crate) fn interpolate_open<const N: usize>(
    points: &[[f64; N]],
    start_tangent: Option<[f64; N]>,
    end_tangent: Option<[f64; N]>,
    parameterization: Parameterization,
) -> Option<(Vec<[f64; N]>, Vec<f64>)> {
    let count = points.len();
    if count < 2 || !points.iter().flatten().all(|value| value.is_finite())
        || start_tangent.iter().chain(end_tangent.iter()).flatten().any(|value| !value.is_finite())
    {
        return None;
    }
    // A tangent this short against the fit points is noise. The gate is the
    // length policy of the points' own size, so the tangents accepted do not
    // depend on the drawing's units (K3-014).
    let gate = crate::geom2d::length_tolerance(points_size(points));
    let usable = |tangent: Option<[f64; N]>| {
        tangent.filter(|vector| vector.iter().map(|value| value * value).sum::<f64>().sqrt() > gate)
    };
    let start_tangent = usable(start_tangent);
    let end_tangent = usable(end_tangent);
    let spans = points.windows(2).map(|pair| {
        let distance = (0..N).map(|axis| (pair[1][axis] - pair[0][axis]).powi(2))
            .sum::<f64>().sqrt().max(1e-9);
        match parameterization {
            Parameterization::Uniform => 1.0,
            Parameterization::Centripetal => distance.sqrt(),
            Parameterization::Chord => distance,
        }
    }).collect::<Vec<_>>();
    if !spans.iter().all(|span| span.is_finite()) { return None; }

    let mut lower = vec![0.0; count];
    let mut diagonal = vec![0.0; count];
    let mut upper = vec![0.0; count];
    let mut slopes = vec![[0.0; N]; count];
    if let Some(tangent) = start_tangent {
        diagonal[0] = 1.0;
        slopes[0] = tangent;
    } else {
        diagonal[0] = 2.0;
        upper[0] = 1.0;
        for axis in 0..N {
            slopes[0][axis] = 3.0 * (points[1][axis] - points[0][axis]) / spans[0];
        }
    }
    for index in 1..count - 1 {
        let before = spans[index - 1];
        let after = spans[index];
        lower[index] = after;
        diagonal[index] = 2.0 * (before + after);
        upper[index] = before;
        for axis in 0..N {
            let incoming = (points[index][axis] - points[index - 1][axis]) / before;
            let outgoing = (points[index + 1][axis] - points[index][axis]) / after;
            slopes[index][axis] = 3.0 * (after * incoming + before * outgoing);
        }
    }
    if let Some(tangent) = end_tangent {
        diagonal[count - 1] = 1.0;
        slopes[count - 1] = tangent;
    } else {
        lower[count - 1] = 1.0;
        diagonal[count - 1] = 2.0;
        for axis in 0..N {
            slopes[count - 1][axis] = 3.0 * (points[count - 1][axis] - points[count - 2][axis]) / spans[count - 2];
        }
    }
    solve_tridiagonal_system(&lower, &diagonal, &upper, &mut slopes)?;

    let mut controls = Vec::with_capacity(3 * count - 2);
    let mut knots = vec![0.0; 4];
    let mut parameter = 0.0;
    controls.push(points[0]);
    for index in 0..count - 1 {
        let mut after = points[index];
        let mut before = points[index + 1];
        for axis in 0..N {
            after[axis] += slopes[index][axis] * spans[index] / 3.0;
            before[axis] -= slopes[index + 1][axis] * spans[index] / 3.0;
        }
        controls.extend([after, before, points[index + 1]]);
        parameter += spans[index];
        if index + 1 < count - 1 { knots.extend([parameter; 3]); }
    }
    knots.extend([parameter; 4]);
    (controls.iter().flatten().all(|value| value.is_finite()) && parameter.is_finite())
        .then_some((controls, knots))
}

/// Parameter of each fit point, in the same spacing [`interpolate_open`] uses,
/// scaled to `[0, 1]`.
fn fit_parameters<const N: usize>(points: &[[f64; N]], parameterization: Parameterization) -> Vec<f64> {
    let mut parameters = vec![0.0];
    for pair in points.windows(2) {
        let distance = (0..N)
            .map(|axis| (pair[1][axis] - pair[0][axis]).powi(2))
            .sum::<f64>()
            .sqrt()
            .max(1e-9);
        let span = match parameterization {
            Parameterization::Uniform => 1.0,
            Parameterization::Centripetal => distance.sqrt(),
            Parameterization::Chord => distance,
        };
        let last = *parameters.last().unwrap_or(&0.0);
        parameters.push(last + span);
    }
    let total = *parameters.last().unwrap_or(&1.0);
    parameters.iter().map(|value| value / total).collect()
}

/// The `degree + 1` non-zero basis functions at `u`, placed in a row of
/// `control_count` entries (Piegl and Tiller, A2.2).
fn basis_row(degree: usize, knots: &[f64], control_count: usize, u: f64) -> Vec<f64> {
    let span = span_of(degree, knots, control_count - 1, u);
    let mut left = vec![0.0; degree + 1];
    let mut right = vec![0.0; degree + 1];
    let mut values = vec![0.0; degree + 1];
    values[0] = 1.0;
    for j in 1..=degree {
        left[j] = u - knots[span + 1 - j];
        right[j] = knots[span + j] - u;
        let mut saved = 0.0;
        for r in 0..j {
            let denominator = right[r + 1] + left[j - r];
            let temp = if denominator == 0.0 { 0.0 } else { values[r] / denominator };
            values[r] = saved + right[r + 1] * temp;
            saved = left[j - r] * temp;
        }
        values[j] = saved;
    }
    let mut row = vec![0.0; control_count];
    for (k, value) in values.iter().enumerate() {
        row[span + k - degree] = *value;
    }
    row
}

/// Solves a small dense system by Gaussian elimination with partial pivoting.
fn solve_dense(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Option<Vec<f64>> {
    let size = rhs.len();
    for column in 0..size {
        let pivot = (column..size)
            .max_by(|&a, &b| matrix[a][column].abs().total_cmp(&matrix[b][column].abs()))?;
        if matrix[pivot][column].abs() < 1e-14 {
            return None;
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        for row in column + 1..size {
            let factor = matrix[row][column] / matrix[column][column];
            if factor == 0.0 {
                continue;
            }
            for k in column..size {
                matrix[row][k] -= factor * matrix[column][k];
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    let mut solution = vec![0.0; size];
    for row in (0..size).rev() {
        let tail: f64 = (row + 1..size).map(|k| matrix[row][k] * solution[k]).sum();
        solution[row] = (rhs[row] - tail) / matrix[row][row];
    }
    solution.iter().all(|value| value.is_finite()).then_some(solution)
}

/// Least-squares cubic with `control_count` control points through the fit
/// points at their parameters. The first and last control points are the first
/// and last fit points; interior knots are the averaged parameters (Piegl and
/// Tiller, 9.68). Returns the control points, the knots, and the largest
/// distance from a fit point to the curve at its parameter.
fn least_squares_fit<const N: usize>(
    points: &[[f64; N]],
    parameters: &[f64],
    control_count: usize,
) -> Option<(Vec<[f64; N]>, Vec<f64>, f64)> {
    const DEGREE: usize = 3;
    let count = points.len();
    let mut knots = vec![0.0; DEGREE + 1];
    for j in 1..=control_count - DEGREE - 1 {
        let mean = (parameters[j..j + DEGREE].iter().sum::<f64>()) / DEGREE as f64;
        knots.push(mean);
    }
    knots.extend(std::iter::repeat_n(1.0, DEGREE + 1));
    let rows: Vec<Vec<f64>> = parameters
        .iter()
        .map(|&u| basis_row(DEGREE, &knots, control_count, u))
        .collect();

    // The end control points are fixed; the interior ones solve the normal
    // equations of the residual after removing the fixed ends.
    let interior = control_count - 2;
    let mut normal = vec![vec![0.0; interior]; interior];
    let mut rhs = vec![[0.0; N]; interior];
    for (i, row) in rows.iter().enumerate() {
        let (first, last) = (row[0], row[control_count - 1]);
        for a in 0..interior {
            let row_a = row[a + 1];
            if row_a == 0.0 {
                continue;
            }
            for b in 0..interior {
                normal[a][b] += row_a * row[b + 1];
            }
            for axis in 0..N {
                rhs[a][axis] += row_a
                    * (points[i][axis] - first * points[0][axis] - last * points[count - 1][axis]);
            }
        }
    }
    let mut controls = vec![[0.0; N]; control_count];
    controls[0] = points[0];
    controls[control_count - 1] = points[count - 1];
    for axis in 0..N {
        let column: Vec<f64> = rhs.iter().map(|value| value[axis]).collect();
        let solved = solve_dense(normal.clone(), column)?;
        for (index, value) in solved.iter().enumerate() {
            controls[index + 1][axis] = *value;
        }
    }

    let mut worst = 0.0_f64;
    for (i, row) in rows.iter().enumerate() {
        let mut at = [0.0; N];
        for (k, weight) in row.iter().enumerate() {
            for axis in 0..N {
                at[axis] += weight * controls[k][axis];
            }
        }
        let gap = (0..N).map(|axis| (at[axis] - points[i][axis]).powi(2)).sum::<f64>().sqrt();
        worst = worst.max(gap);
    }
    worst.is_finite().then_some((controls, knots, worst))
}

/// A cubic open spline through `points` within `tolerance`: the fewest control
/// points whose least-squares fit keeps every fit point within `tolerance` of
/// the curve at its parameter. The count is searched by bisection, and the
/// result of every accepted count is checked against the tolerance. With as
/// many control points as fit points the fit is the interpolation. `None` for
/// fewer than four fit points (a cubic has no least-squares freedom there) or
/// when no count meets the tolerance.
pub(crate) fn approximate_open<const N: usize>(
    points: &[[f64; N]],
    tolerance: f64,
    parameterization: Parameterization,
) -> Option<(Vec<[f64; N]>, Vec<f64>, f64)> {
    let count = points.len();
    if !tolerance.is_finite() || tolerance <= 0.0 || count < 4
        || !points.iter().flatten().all(|value| value.is_finite())
    {
        return None;
    }
    let parameters = fit_parameters(points, parameterization);
    let mut best = least_squares_fit(points, &parameters, count)?;
    let (mut low, mut high) = (4, count);
    while low < high {
        let middle = (low + high) / 2;
        match least_squares_fit(points, &parameters, middle) {
            Some(candidate) if candidate.2 <= tolerance => {
                best = candidate;
                high = middle;
            }
            _ => low = middle + 1,
        }
    }
    (best.2 <= tolerance).then_some(best)
}

/// The largest extent of the points along any one axis: the size that the
/// length tolerances of an interpolation are taken from (K3-014).
fn points_size<const N: usize>(points: &[[f64; N]]) -> f64 {
    (0..N)
        .map(|axis| {
            let (low, high) = points
                .iter()
                .fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), point| {
                    (low.min(point[axis]), high.max(point[axis]))
                });
            high - low
        })
        .fold(0.0, f64::max)
}

pub(crate) fn interpolate_periodic<const N: usize>(
    points: &[[f64; N]],
    parameterization: Parameterization,
) -> Option<(Vec<[f64; N]>, Vec<f64>)> {
    let mut points = points.to_vec();
    if points.len() > 1 {
        let distance = (0..N)
            .map(|axis| (points[points.len() - 1][axis] - points[0][axis]).powi(2))
            .sum::<f64>()
            .sqrt();
        // Closed when the last point is the first within the length policy of
        // the points' size (K3-014).
        if distance <= crate::geom2d::length_tolerance(points_size(&points)) {
            points.pop();
        }
    }
    let count = points.len();
    if count < 3 {
        return None;
    }

    let spans: Vec<f64> = (0..count)
        .map(|index| {
            let next = (index + 1) % count;
            let chord = (0..N)
                .map(|axis| (points[next][axis] - points[index][axis]).powi(2))
                .sum::<f64>()
                .sqrt()
                .max(1e-9);
            match parameterization {
                Parameterization::Uniform => 1.0,
                Parameterization::Centripetal => chord.sqrt(),
                Parameterization::Chord => chord,
            }
        })
        .collect();

    let mut lower = vec![0.0; count];
    let mut diagonal = vec![0.0; count];
    let mut upper = vec![0.0; count];
    let mut right = vec![[0.0; N]; count];
    for index in 0..count {
        let previous = (index + count - 1) % count;
        let next = (index + 1) % count;
        let before = spans[previous];
        let after = spans[index];
        lower[index] = after;
        diagonal[index] = 2.0 * (before + after);
        upper[index] = before;
        for axis in 0..N {
            let previous_slope = (points[index][axis] - points[previous][axis]) / before;
            let next_slope = (points[next][axis] - points[index][axis]) / after;
            right[index][axis] =
                3.0 * (after * previous_slope + before * next_slope);
        }
    }
    let alpha = lower[0];
    let beta = upper[count - 1];
    lower[0] = 0.0;
    upper[count - 1] = 0.0;
    let slopes = solve_cyclic_system(&lower, &diagonal, &upper, alpha, beta, right)?;

    let mut control_points = Vec::with_capacity(3 * count + 1);
    let mut boundaries = Vec::with_capacity(count + 1);
    control_points.push(points[0]);
    boundaries.push(0.0);
    let mut parameter = 0.0;
    for index in 0..count {
        let next = (index + 1) % count;
        let span = spans[index];
        let mut after = points[index];
        let mut before = points[next];
        for axis in 0..N {
            after[axis] += slopes[index][axis] * span / 3.0;
            before[axis] -= slopes[next][axis] * span / 3.0;
        }
        control_points.extend([after, before, points[next]]);
        parameter += span;
        boundaries.push(parameter);
    }

    let mut knots = vec![0.0; 4];
    for boundary in boundaries.iter().take(count).skip(1) {
        knots.extend([*boundary; 3]);
    }
    knots.extend([parameter; 4]);
    Some((control_points, knots))
}

fn solve_cyclic_system<const N: usize>(
    lower: &[f64],
    diagonal: &[f64],
    upper: &[f64],
    alpha: f64,
    beta: f64,
    mut right: Vec<[f64; N]>,
) -> Option<Vec<[f64; N]>> {
    let count = right.len();
    let gamma = -diagonal[0];
    if gamma.abs() < 1e-14 {
        return None;
    }
    let mut adjusted = diagonal.to_vec();
    adjusted[0] -= gamma;
    adjusted[count - 1] -= alpha * beta / gamma;
    solve_tridiagonal_system(lower, &adjusted, upper, &mut right)?;

    let mut correction = vec![[0.0; N]; count];
    correction[0] = [gamma; N];
    correction[count - 1] = [alpha; N];
    solve_tridiagonal_system(lower, &adjusted, upper, &mut correction)?;
    for axis in 0..N {
        let denominator = 1.0
            + correction[0][axis]
            + beta * correction[count - 1][axis] / gamma;
        if denominator.abs() < 1e-14 {
            return None;
        }
        let factor =
            (right[0][axis] + beta * right[count - 1][axis] / gamma) / denominator;
        for row in 0..count {
            right[row][axis] -= factor * correction[row][axis];
        }
    }
    right
        .iter()
        .flatten()
        .all(|value| value.is_finite())
        .then_some(right)
}

fn solve_tridiagonal_system<const N: usize>(
    lower: &[f64],
    diagonal: &[f64],
    upper: &[f64],
    right: &mut [[f64; N]],
) -> Option<()> {
    let count = right.len();
    let mut modified_upper = vec![0.0; count];
    let first = diagonal[0];
    if first.abs() < 1e-14 {
        return None;
    }
    modified_upper[0] = upper[0] / first;
    for value in &mut right[0] {
        *value /= first;
    }
    for row in 1..count {
        let pivot = diagonal[row] - lower[row] * modified_upper[row - 1];
        if pivot.abs() < 1e-14 {
            return None;
        }
        modified_upper[row] = upper[row] / pivot;
        for axis in 0..N {
            right[row][axis] =
                (right[row][axis] - lower[row] * right[row - 1][axis]) / pivot;
        }
    }
    for row in (0..count - 1).rev() {
        for axis in 0..N {
            right[row][axis] -= modified_upper[row] * right[row + 1][axis];
        }
    }
    Some(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn nonzero_source_knot_spans_are_evaluated_in_every_dimension() {
        let end = 2_f64.powi(-50);
        let knots = [0., 0., end, end];
        assert_eq!(super::de_boor(1, &knots, &[[0., 0.], [2., 4.]], end * 0.5), [1., 2.]);
        assert_eq!(super::de_boor(1, &knots, &[[0., 0., 0.], [2., 4., 6.]], end * 0.5), [1., 2., 3.]);
    }
    use super::*;

    #[test]
    fn a_clamped_curve_starts_and_ends_on_its_own_control_points() {
        let points = [[0.0, 0.0, 1.0], [1.0, 4.0, 1.0], [5.0, 4.0, 1.0], [6.0, 0.0, 1.0]];
        let knots = clamped_uniform_knots(3, 4);
        let start = de_boor(3, &knots, &points, 0.0);
        let end = de_boor(3, &knots, &points, 1.0);
        assert!((start[0]).abs() < 1e-12 && (start[1]).abs() < 1e-12, "{start:?}");
        assert!((end[0] - 6.0).abs() < 1e-12 && (end[1]).abs() < 1e-12, "{end:?}");
    }

    #[test]
    fn the_same_curve_evaluates_alike_however_many_coordinates_it_carries() {
        // The reason this is generic: a plane curve and the same curve with a
        // zero z must agree, and they only do if one algorithm evaluates both.
        let flat = [[0.0, 0.0, 1.0], [2.0, 6.0, 1.0], [8.0, 6.0, 1.0], [10.0, 0.0, 1.0]];
        let spatial: Vec<[f64; 4]> = flat
            .iter()
            .map(|point| [point[0], point[1], 0.0, point[2]])
            .collect();
        let knots = clamped_uniform_knots(3, 4);
        for step in 0..=10 {
            let t = step as f64 / 10.0;
            let here = de_boor(3, &knots, &flat, t);
            let there = de_boor(3, &knots, &spatial, t);
            assert!((here[0] - there[0]).abs() < 1e-12, "t={t}");
            assert!((here[1] - there[1]).abs() < 1e-12, "t={t}");
            assert!(there[2].abs() < 1e-12, "t={t}");
        }
    }

    #[test]
    fn a_weighted_curve_bends_towards_the_heavier_point() {
        // Degree two, three points, the middle one weighted. In homogeneous
        // coordinates that is one control point further out, and dividing at
        // the end is what makes it rational.
        let knots = clamped_uniform_knots(2, 3);
        let plain = [[0.0, 0.0, 1.0], [1.0, 1.0, 1.0], [2.0, 0.0, 1.0]];
        let heavy = [[0.0, 0.0, 1.0], [5.0, 5.0, 5.0], [2.0, 0.0, 1.0]];
        let middle = |points: &[[f64; 3]; 3]| {
            let raw = de_boor(2, &knots, points, 0.5);
            [raw[0] / raw[2], raw[1] / raw[2]]
        };
        assert!(middle(&heavy)[1] > middle(&plain)[1]);
    }

    #[test]
    fn a_degree_one_curve_is_the_polyline_through_its_points() {
        let points = [[0.0, 0.0, 1.0], [10.0, 0.0, 1.0], [10.0, 10.0, 1.0]];
        let knots = clamped_uniform_knots(1, 3);
        let half = de_boor(1, &knots, &points, 0.25);
        assert!((half[0] - 5.0).abs() < 1e-12, "{half:?}");
        assert!(half[1].abs() < 1e-12, "{half:?}");
    }

    #[test]
    fn a_span_past_the_end_is_the_last_one_rather_than_none() {
        let knots = clamped_uniform_knots(3, 6);
        assert_eq!(span_of(3, &knots, 5, 1.0), 5);
        assert_eq!(span_of(3, &knots, 5, 2.0), 5);
        assert_eq!(span_of(3, &knots, 5, 0.0), 3);
    }
}

#[cfg(test)]
mod approximation_tests {
    use super::*;
    use crate::space::NurbsCurve3;

    /// Fit points along a gentle wave, with a deterministic wobble.
    fn wave(count: usize) -> Vec<[f64; 3]> {
        (0..count)
            .map(|i| {
                let x = i as f64 * 0.5;
                let wobble = if i % 2 == 0 { 0.03 } else { -0.03 };
                [x, (x * 0.7).sin() * 3.0 + wobble, 0.0]
            })
            .collect()
    }

    #[test]
    fn approximation_keeps_every_fit_point_within_tolerance_on_the_curve() {
        let points = wave(24);
        let tolerance = 0.05;
        let (curve, deviation) =
            NurbsCurve3::approximate_fit(&points, tolerance, Parameterization::Chord)
                .expect("a wave of 24 points approximates within 0.05");
        assert!(deviation <= tolerance, "deviation {deviation} above {tolerance}");
        assert!(
            curve.control_points().len() < points.len(),
            "the approximation uses fewer control points than fit points"
        );
        // Measured on the curve itself, at each fit point's parameter.
        let parameters = fit_parameters(&points, Parameterization::Chord);
        for (point, parameter) in points.iter().zip(parameters) {
            let on_curve = curve.point_at(parameter);
            let gap = (0..3)
                .map(|axis| (on_curve[axis] - point[axis]).powi(2))
                .sum::<f64>()
                .sqrt();
            assert!(gap <= tolerance + 1e-9, "fit point {point:?} is {gap} from the curve");
        }
    }

    #[test]
    fn a_zero_tolerance_or_fewer_than_four_points_is_not_approximated() {
        let points = wave(10);
        assert!(approximate_open(&points, 0.0, Parameterization::Chord).is_none());
        assert!(approximate_open(&wave(3), 0.1, Parameterization::Chord).is_none());
    }

    /// K3-014: the tangent gate and the closing test follow the fit points'
    /// size. A tangent of 1e-10 of the extent is noise, and so is a closing gap
    /// of 1e-10 of the extent, at 1e-3, 1 and 1e6 alike, so the same curve comes
    /// out at every scale. The old absolute gates (a squared 1e-18, so 1e-9
    /// units) read the 1e6 wave's noise as real and closed nothing at 1e6.
    #[test]
    fn the_tangent_and_closing_gates_follow_the_points_size() {
        for scale in [1e-3, 1.0, 1e6] {
            let points: Vec<[f64; 3]> = (0..8)
                .map(|i| {
                    let x = i as f64 * 0.5;
                    let wobble = if i % 2 == 0 { 0.03 } else { -0.03 };
                    [x * scale, ((x * 0.7).sin() * 3.0 + wobble) * scale, 0.0]
                })
                .collect();
            let size = points_size(&points);
            let noise = Some([1e-10 * size, 0.0, 0.0]);
            assert_eq!(
                interpolate_open(&points, noise, None, Parameterization::Chord),
                interpolate_open(&points, None, None, Parameterization::Chord),
                "a tangent 1e-10 of the extent is noise at scale {scale}"
            );
            let mut closing = points.clone();
            closing.push([points[0][0] + 1e-10 * size, points[0][1], 0.0]);
            assert_eq!(
                interpolate_periodic(&closing, Parameterization::Chord),
                interpolate_periodic(&points, Parameterization::Chord),
                "a closing gap 1e-10 of the extent closes at scale {scale}"
            );
        }
    }
}
