use super::{triangulate_rings, Curve};
use crate::tessellation::LimitReason;

/// Points a recovered boundary may hold, the ring and its resampled splines
/// together. Splines are sampled to the caller's chord tolerance, so this
/// budget must cover a fine (1e-5 of extent) boundary, not a coarse one.
const MAX_RECOVERY_POINTS: usize = 16_384;
/// Control points a spline in the boundary may have to be resampled.
const MAX_CONTROL_POINTS: usize = 512;
/// Chord deviation of a boundary, as a fraction of its own extent.
const BOUNDARY_CHORD_RELATIVE: f64 = 1.0e-5;
const MAX_PASSES: usize = 16;
const MAX_INTERSECTION_CHECKS: usize = 1_000_000;

/// Why a crossed spline boundary could not be resampled into a ring that
/// fills. Each variant names the cap or the defect that stopped recovery.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BoundaryRecoveryError {
    /// The boundary, or a spline in it, needs more than `limit` points.
    TooManyPoints { limit: usize },
    /// The resampling still crosses itself after `passes` splitting passes.
    TooManyPasses { passes: usize },
    /// The crossing checks ran past their work budget.
    IntersectionBudget,
    /// A spline has an empty domain, a bad trim or a non-finite coordinate,
    /// so it has no chords to sample.
    Degenerate,
    /// Splitting the splines did not separate the crossings, or the resampled
    /// ring still does not triangulate.
    Unresolved,
}

impl std::fmt::Display for BoundaryRecoveryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooManyPoints { limit } => {
                write!(f, "the spline boundary needs more than {limit} points")
            }
            Self::TooManyPasses { passes } => {
                write!(f, "the spline boundary still crosses itself after {passes} passes")
            }
            Self::IntersectionBudget => {
                write!(f, "the spline boundary is too tangled to check for crossings")
            }
            Self::Degenerate => write!(f, "a spline in the boundary has no usable extent"),
            Self::Unresolved => {
                write!(f, "the spline boundary crosses itself and could not be resampled")
            }
        }
    }
}

/// Chord deviation a boundary ring is resampled to: 1e-5 of its own extent,
/// so the chords follow the curve at any drawing scale.
pub fn boundary_chord_tolerance(ring: &[[f64; 2]]) -> f64 {
    let (lo, hi) = ring.iter().fold(
        ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        |(lo, hi), p| {
            (
                [lo[0].min(p[0]), lo[1].min(p[1])],
                [hi[0].max(p[0]), hi[1].max(p[1])],
            )
        },
    );
    (hi[0] - lo[0]).max(hi[1] - lo[1]) * BOUNDARY_CHORD_RELATIVE
}

/// Resample a crossed spline boundary without changing ordinary boundaries.
///
/// `tolerance` is the chord deviation the resampled spline pieces must hold,
/// in the ring's own coordinates. `project` must use the same coordinate frame
/// as the eventual fill mesh. `Ok(None)` means the ring needs no recovery; an
/// error names the cap or defect that stopped it.
pub fn refine_spline_boundary(
    ring: &[[f64; 2]],
    curves: impl FnOnce() -> Vec<Curve>,
    project: impl Fn([f64; 2]) -> [f64; 2],
    tolerance: f64,
) -> Result<Option<Vec<[f64; 2]>>, BoundaryRecoveryError> {
    if !(tolerance.is_finite() && tolerance > 0.0) {
        return Err(BoundaryRecoveryError::Degenerate);
    }
    if ring.len() > MAX_RECOVERY_POINTS {
        return Err(BoundaryRecoveryError::TooManyPoints {
            limit: MAX_RECOVERY_POINTS,
        });
    }
    let mut work_left = MAX_INTERSECTION_CHECKS;
    if !crossings(&[ring], &project, &mut work_left)?[0] {
        return Ok(None);
    }
    let projected = ring.iter().copied().map(&project).collect();
    if !triangulate_rings(&[projected]).1.is_empty() {
        return Ok(None);
    }
    let limit = MAX_RECOVERY_POINTS;
    let mut spans = Vec::new();
    for curve in curves() {
        if let Curve::Nurbs(spline) = curve {
            let (start, end) = spline.domain();
            if end <= start {
                return Err(BoundaryRecoveryError::Degenerate);
            }
            if spline.control_points().len() > MAX_CONTROL_POINTS {
                return Err(BoundaryRecoveryError::TooManyPoints {
                    limit: MAX_CONTROL_POINTS,
                });
            }
            for pair in spline.knots().windows(2) {
                if pair[0] >= start && pair[1] <= end && pair[0] < pair[1] {
                    spans.push(Curve::Nurbs(
                        spline
                            .trimmed(
                                (pair[0] - start) / (end - start),
                                (pair[1] - start) / (end - start),
                            )
                            .ok_or(BoundaryRecoveryError::Degenerate)?,
                    ));
                }
            }
        } else {
            spans.push(curve);
        }
    }
    let mut remaining = limit;
    let mut points: Vec<_> = spans
        .iter()
        .map(|curve| sample(curve, tolerance, &mut remaining, limit))
        .collect::<Result<_, _>>()?;
    for _ in 0..MAX_PASSES {
        let marked = crossings(&points, &project, &mut work_left)?;
        if !marked.iter().any(|marked| *marked) {
            let ring = chain_samples(points).ok_or(BoundaryRecoveryError::Degenerate)?;
            let projected = ring.iter().copied().map(&project).collect();
            return if triangulate_rings(&[projected]).1.is_empty() {
                Err(BoundaryRecoveryError::Unresolved)
            } else {
                Ok(Some(ring))
            };
        }
        let mut next = Vec::new();
        let mut sampled = Vec::new();
        let mut changed = false;
        let mut remaining = limit;
        for ((curve, points), marked) in spans.into_iter().zip(points).zip(marked) {
            if marked {
                if let Curve::Nurbs(spline) = &curve {
                    let (a, b) = spline.split_at(0.5).ok_or(BoundaryRecoveryError::Degenerate)?;
                    for part in [Curve::Nurbs(a), Curve::Nurbs(b)] {
                        sampled.push(sample(&part, tolerance, &mut remaining, limit)?);
                        next.push(part);
                    }
                    changed = true;
                    continue;
                }
            }
            remaining = remaining
                .checked_sub(points.len())
                .ok_or(BoundaryRecoveryError::TooManyPoints { limit })?;
            next.push(curve);
            sampled.push(points);
        }
        if !changed {
            return Err(BoundaryRecoveryError::Unresolved);
        }
        spans = next;
        points = sampled;
    }
    Err(BoundaryRecoveryError::TooManyPasses {
        passes: MAX_PASSES,
    })
}

/// The samples of one boundary piece, to chord deviation `tolerance`, charged
/// against the point budget `remaining` of a ring that may hold `limit`.
fn sample(
    curve: &Curve,
    tolerance: f64,
    remaining: &mut usize,
    limit: usize,
) -> Result<Vec<[f64; 2]>, BoundaryRecoveryError> {
    let points = curve
        .tessellate_within_checked(tolerance)
        .map_err(|stopped| match stopped.reason {
            LimitReason::SegmentCap { limit } | LimitReason::PointBudget { limit } => {
                BoundaryRecoveryError::TooManyPoints { limit }
            }
            // A span that does not flatten within the tolerance cannot be
            // resampled to it, so the boundary stays unresolved.
            LimitReason::DepthLimit => BoundaryRecoveryError::Unresolved,
        })?;
    if points.iter().any(|point| !point.iter().all(|value| value.is_finite())) {
        return Err(BoundaryRecoveryError::Degenerate);
    }
    *remaining = remaining
        .checked_sub(points.len())
        .ok_or(BoundaryRecoveryError::TooManyPoints { limit })?;
    Ok(points)
}

fn chain_samples(mut samples: Vec<Vec<[f64; 2]>>) -> Option<Vec<[f64; 2]>> {
    let distance_squared = |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2);
    samples.retain(|points| !points.is_empty());
    let first = samples.pop()?;
    let mut chain: std::collections::VecDeque<_> = first.into();
    while !samples.is_empty() {
        let head = *chain.front()?;
        let tail = *chain.back()?;
        let mut best = (f64::MAX, 0usize, false, false);
        for (index, points) in samples.iter().enumerate() {
            let start = points[0];
            let end = *points.last()?;
            for candidate in [
                (distance_squared(tail, start), index, false, false),
                (distance_squared(tail, end), index, true, false),
                (distance_squared(head, end), index, false, true),
                (distance_squared(head, start), index, true, true),
            ] {
                if candidate.0 < best.0 {
                    best = candidate;
                }
            }
        }
        let (_, index, reverse, at_front) = best;
        let mut points = samples.swap_remove(index);
        if reverse {
            points.reverse();
        }
        if at_front {
            if distance_squared(*points.last()?, head) < 1e-18 {
                points.pop();
            }
            for point in points.into_iter().rev() {
                chain.push_front(point);
            }
        } else {
            let mut points = points.into_iter();
            if let Some(first) = points.next() {
                if distance_squared(first, tail) >= 1e-18 {
                    chain.push_back(first);
                }
            }
            chain.extend(points);
        }
    }
    Some(chain.into())
}

fn crossings(
    edges: &[impl AsRef<[[f64; 2]]>],
    project: &impl Fn([f64; 2]) -> [f64; 2],
    work_left: &mut usize,
) -> Result<Vec<bool>, BoundaryRecoveryError> {
    let mut marked = vec![false; edges.len()];
    for projected in [false, true] {
        let mut segments = Vec::new();
        for (edge, points) in edges.iter().enumerate() {
            for pair in points.as_ref().windows(2) {
                let [a, b] = [pair[0], pair[1]].map(|p| if projected { project(p) } else { p });
                if !a.into_iter().chain(b).all(f64::is_finite) {
                    return Err(BoundaryRecoveryError::Degenerate);
                }
                segments.push((a[0].min(b[0]), a[0].max(b[0]), edge, a, b));
            }
        }
        segments.sort_unstable_by(|a, b| a.0.total_cmp(&b.0));
        for (index, &(_, right, edge, a, b)) in segments.iter().enumerate() {
            for &(left, _, other, c, d) in &segments[index + 1..] {
                if left > right {
                    break;
                }
                *work_left = work_left
                    .checked_sub(1)
                    .ok_or(BoundaryRecoveryError::IntersectionBudget)?;
                if a[1].max(b[1]) < c[1].min(d[1]) || c[1].max(d[1]) < a[1].min(b[1]) {
                    continue;
                }
                let cross = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| {
                    (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0])
                };
                let opposite = |a: f64, b: f64| (a < 0.0 && b > 0.0) || (a > 0.0 && b < 0.0);
                let inside = |p: [f64; 2], a: [f64; 2], b: [f64; 2]| {
                    cross(a, b, p) == 0.0
                        && (0..2).any(|axis| {
                            p[axis] > a[axis].min(b[axis]) && p[axis] < a[axis].max(b[axis])
                        })
                };
                if opposite(cross(a, b, c), cross(a, b, d))
                    && opposite(cross(c, d, a), cross(c, d, b))
                    || inside(a, c, d)
                    || inside(b, c, d)
                    || inside(c, a, b)
                    || inside(d, a, b)
                    || a != b && (a == c && b == d || a == d && b == c)
                {
                    marked[edge] = true;
                    marked[other] = true;
                }
            }
        }
    }
    Ok(marked)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::NurbsCurve;
    use crate::tessellation::DEFAULT_ANGLE;

    fn narrow(clearance: f64) -> NurbsCurve {
        let line = |a: [f64; 2], b: [f64; 2]| {
            [
                a,
                std::array::from_fn(|i| a[i] + (b[i] - a[i]) / 3.0),
                std::array::from_fn(|i| a[i] + 2.0 * (b[i] - a[i]) / 3.0),
                b,
            ]
        };
        let [a, b, c, d, e, f] = [
            [-1.0, -1.0],
            [0.0, -1.0],
            [0.0, 1.0],
            [clearance, 0.999],
            [-0.5, 1.5],
            [-1.0, 1.5],
        ];
        let spans = [
            line(a, b),
            line(b, c),
            line(c, d),
            [d, [clearance, 1.1], [-0.3, 1.5], e],
            line(e, f),
            line(f, a),
        ];
        let mut controls = vec![a];
        for span in spans {
            controls.extend_from_slice(&span[1..]);
        }
        let mut knots = vec![0.0; 4];
        for index in 1..6 {
            knots.extend([index as f64; 3]);
        }
        knots.extend([6.0; 4]);
        NurbsCurve::new(3, controls, knots, None).unwrap()
    }

    /// `spline` with every control point multiplied by `factor`.
    fn scaled(spline: &NurbsCurve, factor: f64) -> NurbsCurve {
        let controls = spline
            .control_points()
            .iter()
            .map(|p| [p[0] * factor, p[1] * factor])
            .collect();
        NurbsCurve::new(spline.degree(), controls, spline.knots().to_vec(), None).unwrap()
    }

    #[test]
    fn crossed_spline_samples_are_refined_in_the_kernel() {
        let spline = narrow(0.00001);
        let curve = Curve::Nurbs(spline.clone());
        let original = curve.tessellate_angle(DEFAULT_ANGLE);
        assert!(triangulate_rings(std::slice::from_ref(&original)).1.is_empty());
        let refined = refine_spline_boundary(&original, || vec![curve], |point| point, 1e-5)
            .unwrap()
            .expect("a crossed spline is refined");
        assert!(!triangulate_rings(std::slice::from_ref(&refined)).1.is_empty());
        for index in 0..=6 {
            assert!(refined.contains(&spline.point_at(index as f64 / 6.0)));
        }
    }

    #[test]
    fn valid_and_oversized_boundaries_are_not_changed() {
        let curve = Curve::Nurbs(narrow(0.01));
        assert_eq!(
            refine_spline_boundary(
                &curve.tessellate_angle(DEFAULT_ANGLE),
                || panic!("valid path resampled"),
                |point| point,
                1e-5,
            ),
            Ok(None)
        );
        assert_eq!(
            refine_spline_boundary(
                &vec![[0.0; 2]; MAX_RECOVERY_POINTS + 1],
                || panic!("size cap ignored"),
                |point| point,
                1e-5,
            ),
            Err(BoundaryRecoveryError::TooManyPoints {
                limit: MAX_RECOVERY_POINTS
            })
        );
    }

    #[test]
    fn a_crossed_boundary_with_a_spline_over_the_control_cap_names_the_cap() {
        let crossed = narrow(0.00001);
        let original = Curve::Nurbs(crossed.clone()).tessellate_angle(DEFAULT_ANGLE);
        let count = 600;
        let controls: Vec<[f64; 2]> = (0..count)
            .map(|i| [i as f64 / count as f64, 0.0])
            .collect();
        let mut knots = vec![0.0; 4];
        knots.extend((1..count - 3).map(|i| i as f64));
        knots.extend([(count - 3) as f64; 4]);
        let long = NurbsCurve::new(3, controls, knots, None).unwrap();
        assert_eq!(
            refine_spline_boundary(&original, || vec![Curve::Nurbs(long)], |point| point, 1e-5),
            Err(BoundaryRecoveryError::TooManyPoints {
                limit: MAX_CONTROL_POINTS
            })
        );
    }

    #[test]
    fn a_refused_tolerance_is_not_read_as_a_boundary_to_leave_alone() {
        let curve = Curve::Nurbs(narrow(0.00001));
        let original = curve.tessellate_angle(DEFAULT_ANGLE);
        assert_eq!(
            refine_spline_boundary(&original, || vec![curve], |point| point, 0.0),
            Err(BoundaryRecoveryError::Degenerate)
        );
    }

    #[test]
    fn a_crossed_spline_of_extent_a_thousand_is_sampled_to_its_own_tolerance() {
        // The narrow loop scaled to extent 1000, sampled to 1e-5 of that
        // extent: every chord of the recovered boundary must sag within it.
        let spline = scaled(&narrow(0.00001), 1000.0);
        let tolerance = 1e-5 * 1000.0;
        let curve = Curve::Nurbs(spline);
        let original = curve.tessellate_angle(DEFAULT_ANGLE);
        let refined = refine_spline_boundary(&original, || vec![curve.clone()], |point| point, tolerance)
            .unwrap()
            .expect("a crossed spline is refined");
        assert!(refined.len() > original.len());
        for pair in refined.windows(2) {
            let middle = [(pair[0][0] + pair[1][0]) / 2.0, (pair[0][1] + pair[1][1]) / 2.0];
            assert!(
                crate::geom2d::distance_to(&curve, middle) <= tolerance,
                "a chord sags {} past its tolerance",
                crate::geom2d::distance_to(&curve, middle)
            );
        }
    }
}
