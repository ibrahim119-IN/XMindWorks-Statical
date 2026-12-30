//! Nearest points, and what is inside what.
//!
//! Two questions that look unrelated and share their machinery. Snapping asks
//! the first — where on this curve is the cursor, how far. Hit testing,
//! selection and hatch filling ask the second — is this point inside that
//! boundary.
//!
//! Both are answered from the curve dispatch rather than by sampling. Nearest
//! points come from [`Curve::parameter_at`] pulled back into the curve's own
//! extent; containment comes from casting a ray and counting what it crosses,
//! which reuses the intersection dispatch and so inherits its exactness.

use super::cross::intersect;
use super::curve::{Curve, Extent, Ray};
use super::analytic_curve_bounds;
use super::vec::Vec2;
use super::Tolerance;

/// The point on a curve nearest to somewhere else.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Closest {
    /// Where it falls on the curve, in the curve's own parameter.
    pub t: f64,
    /// The point itself.
    pub point: [f64; 2],
    /// How far it was from what was asked about.
    pub distance: f64,
}

/// The point on `curve` nearest to `to`.
///
/// The result is always *on* the curve: a point past the end of a segment
/// comes back as that segment's endpoint rather than as somewhere on its
/// extension, which is what a snap or a hit test means by nearest. A ray keeps
/// its origin as a floor for the same reason, and an infinite line has no ends
/// to be pulled back to.
pub fn closest_point(curve: &Curve, to: [f64; 2]) -> Closest {
    let at = |t: f64| {
        let point = curve.point_at(t);
        Closest {
            t,
            point,
            distance: Vec2::from(point).distance(Vec2::from(to)),
        }
    };

    let raw = curve.parameter_at(to);
    match curve.extent() {
        Extent::Infinite => at(raw),
        Extent::Forward => at(raw.max(0.0)),
        Extent::Bounded => {
            // Pulling the parameter back into range is not enough on its own.
            // An arc reports a parameter that is already clamped, so a point
            // sitting just before its start comes back as the far end — near
            // in parameter, nowhere near in space. Whenever the answer is an
            // endpoint it has to be the nearer endpoint, so both are measured.
            let interior = at(raw.clamp(0.0, 1.0));
            [interior, at(0.0), at(1.0)]
                .into_iter()
                .reduce(|best, next| if next.distance < best.distance { next } else { best })
                .expect("three candidates")
        }
    }
}

/// How far `point` is from the nearest place on `curve`.
pub fn distance_to(curve: &Curve, point: [f64; 2]) -> f64 {
    closest_point(curve, point).distance
}

/// Whichever of `curves` passes nearest to `point`, with where on it.
///
/// `None` for an empty slice. Ties go to the earlier curve, so a caller that
/// has ordered its candidates by preference gets that preference back.
pub fn nearest_of<'a>(
    curves: impl IntoIterator<Item = &'a Curve>,
    point: [f64; 2],
) -> Option<(usize, Closest)> {
    curves
        .into_iter()
        .enumerate()
        .map(|(index, curve)| (index, closest_point(curve, point)))
        .reduce(|best, next| if next.1.distance < best.1.distance { next } else { best })
}

/// Directions tried when casting a containment ray, as unit vectors.
///
/// A ray that grazes a vertex or runs along a tangent counts a crossing twice
/// or not at all, and no single direction avoids that for every boundary. These
/// are mutually unrelated angles, so a boundary that is degenerate for one is
/// almost certainly not for the next.
const CAST_DIRECTIONS: [[f64; 2]; 4] = [
    [1.0, 0.0],
    [0.523_47, 0.852_04],
    [-0.707_106_781_186_547_5, 0.707_106_781_186_547_5],
    [0.317_37, -0.948_31],
];

/// Whether `point` lies inside the region `boundary` encloses.
///
/// The boundary is given as the curves that make it up, in any order — a
/// single closed curve, or the pieces of a hatch loop. A point on the boundary
/// itself counts as inside, since a pick that lands on the edge is asking to
/// be let in.
///
/// Works by counting how many times a ray from the point crosses the boundary:
/// an odd number means inside. If the ray runs into a degeneracy — through a
/// corner where two pieces meet, or along a tangent — the count is unreliable,
/// so another direction is tried.
pub fn contains(boundary: &[Curve], point: [f64; 2], tolerance: Tolerance) -> bool {
    if boundary.is_empty() {
        return false;
    }
    // On the edge is in.
    if boundary
        .iter()
        .any(|curve| distance_to(curve, point) <= tolerance.linear())
    {
        return true;
    }

    for direction in CAST_DIRECTIONS {
        if let Some(inside) = cast(boundary, point, direction, tolerance) {
            return inside;
        }
    }
    // Every direction was degenerate, which takes a boundary built to defeat
    // this. Outside is the safer answer: it declines to fill or select rather
    // than doing so wrongly.
    false
}

/// One ray cast. `None` when the result cannot be trusted.
fn cast(
    boundary: &[Curve],
    point: [f64; 2],
    direction: [f64; 2],
    tolerance: Tolerance,
) -> Option<bool> {
    let ray = Curve::Ray(Ray {
        origin: point,
        direction,
    });
    let mut hits: Vec<Vec2> = Vec::new();
    for curve in boundary {
        // Keep polyline corners visible to the endpoint-degeneracy check.
        let segments = curve.segments();
        let pieces = if matches!(curve, Curve::Polyline(_)) {
            segments.as_slice()
        } else {
            std::slice::from_ref(curve)
        };
        for piece in pieces {
            for crossing in intersect(&ray, piece, tolerance) {
                let at_end = crossing.t_b <= 1e-6 || crossing.t_b >= 1.0 - 1e-6;
                let tangent = Vec2::from(piece.tangent_at(crossing.t_b));
                // A corner or tangent touch needs a different casting direction.
                if (at_end && !piece.is_closed())
                    || tangent.cross(Vec2::from(direction)).abs() <= 1e-10 * tangent.length()
                {
                    return None;
                }
                hits.push(Vec2::from(crossing.point));
            }
        }
    }

    // Two pieces meeting at a corner both report the same point; counting it
    // once is right, but it also means the ray grazed rather than passed
    // through, so the parity is not to be trusted either.
    let mut unique: Vec<Vec2> = Vec::with_capacity(hits.len());
    for hit in hits {
        if unique
            .iter()
            .any(|kept| kept.distance(hit) <= tolerance.linear())
        {
            return None;
        }
        unique.push(hit);
    }

    Some(unique.len() % 2 == 1)
}

/// Most grid cells one piece may be binned into. A piece spanning more is kept
/// in the list every query tests, which bounds the index's memory.
const MAX_BINNED_CELLS: usize = 64;

#[cfg(test)]
thread_local! {
    /// Test-only count of piece intersection tests run through a [`BoundaryIndex`].
    pub(crate) static PIECE_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn count_piece_test() {
    PIECE_TESTS.with(|count| count.set(count.get() + 1));
}

#[cfg(not(test))]
pub(crate) fn count_piece_test() {}

/// The boundary's pieces binned on a uniform grid, for many containment and
/// clipping queries against one boundary: a hatch tests each of its pattern
/// lines against the same loop. A query visits only the cells its line or ray
/// crosses, so a piece it cannot reach is never tested. A piece without analytic
/// bounds, or one spanning too many cells, is tested by every query. Results are
/// those of the free functions [`contains`] and `inside_spans`, which scan every
/// piece.
pub struct BoundaryIndex {
    /// The boundary's pieces, a polyline split into its segments as [`cast`] sees them.
    pub(crate) pieces: Vec<Curve>,
    origin: [f64; 2],
    cell: [f64; 2],
    dims: [usize; 2],
    /// Piece indices per cell, row by row.
    cells: Vec<Vec<u32>>,
    /// Pieces every query tests.
    always: Vec<u32>,
    /// The grid spans the pieces' bounds, grown by this much on each side.
    pad: f64,
}

fn grid_coord(value: f64, origin: f64, cell: f64, count: usize) -> usize {
    ((value - origin) / cell)
        .floor()
        .clamp(0.0, (count - 1) as f64) as usize
}

impl BoundaryIndex {
    /// Bin `boundary`'s pieces for queries at `tolerance`.
    pub fn new(boundary: &[Curve], tolerance: Tolerance) -> Self {
        let mut pieces: Vec<Curve> = Vec::new();
        for curve in boundary {
            if matches!(curve, Curve::Polyline(_)) {
                pieces.extend(curve.segments());
            } else {
                pieces.push(curve.clone());
            }
        }
        let pad = 2.0 * tolerance.linear();
        let bounds: Vec<Option<([f64; 2], [f64; 2])>> = pieces
            .iter()
            .map(|piece| {
                analytic_curve_bounds(std::slice::from_ref(piece))
                    .map(|(min, max)| ([min[0] - pad, min[1] - pad], [max[0] + pad, max[1] + pad]))
            })
            .collect();

        let mut lo = [f64::INFINITY; 2];
        let mut hi = [f64::NEG_INFINITY; 2];
        let mut bounded = 0usize;
        for (min, max) in bounds.iter().flatten() {
            bounded += 1;
            for axis in 0..2 {
                lo[axis] = lo[axis].min(min[axis]);
                hi[axis] = hi[axis].max(max[axis]);
            }
        }
        let side = if bounded == 0 {
            1
        } else {
            ((bounded as f64).sqrt().ceil() as usize).clamp(1, 512)
        };
        let dims = [side, side];
        let mut origin = [0.0; 2];
        let mut cell = [1.0; 2];
        if bounded > 0 {
            origin = lo;
            for axis in 0..2 {
                let span = hi[axis] - lo[axis];
                cell[axis] = if span > 0.0 { span / side as f64 } else { 1.0 };
            }
        }

        let mut cells = vec![Vec::new(); dims[0] * dims[1]];
        let mut always = Vec::new();
        for (index, bound) in bounds.iter().enumerate() {
            let Some((min, max)) = bound else {
                always.push(index as u32);
                continue;
            };
            let x0 = grid_coord(min[0], origin[0], cell[0], dims[0]);
            let x1 = grid_coord(max[0], origin[0], cell[0], dims[0]);
            let y0 = grid_coord(min[1], origin[1], cell[1], dims[1]);
            let y1 = grid_coord(max[1], origin[1], cell[1], dims[1]);
            if (x1 - x0 + 1) * (y1 - y0 + 1) > MAX_BINNED_CELLS {
                always.push(index as u32);
                continue;
            }
            for y in y0..=y1 {
                for x in x0..=x1 {
                    cells[y * dims[0] + x].push(index as u32);
                }
            }
        }
        Self {
            pieces,
            origin,
            cell,
            dims,
            cells,
            always,
            pad,
        }
    }

    /// Whether the index has no pieces at all.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// Append to `out` every piece a line or ray can reach: those binned in a cell
    /// it crosses within `range` of its parameter, and the pieces every query
    /// tests. Every piece the line meets is among them, so a caller that tests
    /// only these gets the same crossings as one that tests all pieces.
    pub(crate) fn candidates(
        &self,
        origin: [f64; 2],
        direction: [f64; 2],
        range: [f64; 2],
        out: &mut Vec<u32>,
    ) {
        out.extend_from_slice(&self.always);
        let grid_lo = [self.origin[0] - self.pad, self.origin[1] - self.pad];
        let grid_hi = [
            self.origin[0] + self.dims[0] as f64 * self.cell[0] + self.pad,
            self.origin[1] + self.dims[1] as f64 * self.cell[1] + self.pad,
        ];
        // A point, not a line: the cell it lies in.
        if direction == [0.0, 0.0] {
            if (0..2).all(|axis| origin[axis] >= grid_lo[axis] && origin[axis] <= grid_hi[axis]) {
                let x = grid_coord(origin[0], self.origin[0], self.cell[0], self.dims[0]);
                let y = grid_coord(origin[1], self.origin[1], self.cell[1], self.dims[1]);
                out.extend_from_slice(&self.cells[y * self.dims[0] + x]);
            }
            return;
        }

        // Clip the parameter range to the grid.
        let (mut t0, mut t1) = (range[0], range[1]);
        for axis in 0..2 {
            let (point, step) = (origin[axis], direction[axis]);
            if step == 0.0 {
                if point < grid_lo[axis] || point > grid_hi[axis] {
                    return;
                }
                continue;
            }
            let enter = (grid_lo[axis] - point) / step;
            let leave = (grid_hi[axis] - point) / step;
            t0 = t0.max(enter.min(leave));
            t1 = t1.min(enter.max(leave));
        }
        if !(t0 <= t1) {
            return;
        }

        // Walk the cells the line passes through, in order along it.
        let mut cell_index = [0usize; 2];
        let mut step_cell = [0isize; 2];
        let mut next_cross = [f64::INFINITY; 2];
        let mut cross_gap = [f64::INFINITY; 2];
        for axis in 0..2 {
            let step = direction[axis];
            let at = origin[axis] + t0 * step;
            cell_index[axis] = grid_coord(at, self.origin[axis], self.cell[axis], self.dims[axis]);
            if step > 0.0 {
                step_cell[axis] = 1;
                let edge = self.origin[axis] + (cell_index[axis] + 1) as f64 * self.cell[axis];
                next_cross[axis] = (edge - origin[axis]) / step;
                cross_gap[axis] = self.cell[axis] / step;
            } else if step < 0.0 {
                step_cell[axis] = -1;
                let edge = self.origin[axis] + cell_index[axis] as f64 * self.cell[axis];
                next_cross[axis] = (edge - origin[axis]) / step;
                cross_gap[axis] = -self.cell[axis] / step;
            }
        }
        loop {
            out.extend_from_slice(&self.cells[cell_index[1] * self.dims[0] + cell_index[0]]);
            let axis = if step_cell[1] == 0
                || (step_cell[0] != 0 && next_cross[0] < next_cross[1])
            {
                0
            } else {
                1
            };
            if next_cross[axis] > t1 {
                break;
            }
            let next = cell_index[axis] as isize + step_cell[axis];
            if next < 0 || next >= self.dims[axis] as isize {
                break;
            }
            cell_index[axis] = next as usize;
            next_cross[axis] += cross_gap[axis];
        }
    }

    /// Candidates for a line-like curve; every piece for any other curve.
    pub(crate) fn curve_candidates(&self, curve: &Curve) -> Vec<u32> {
        let mut out = Vec::new();
        match curve.as_ray() {
            Some((origin, direction)) => {
                let range = match curve.extent() {
                    Extent::Bounded => [0.0, 1.0],
                    Extent::Forward => [0.0, f64::INFINITY],
                    Extent::Infinite => [f64::NEG_INFINITY, f64::INFINITY],
                };
                self.candidates(origin, direction, range, &mut out);
            }
            None => out.extend(0..self.pieces.len() as u32),
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Whether `point` lies inside the region, as [`contains`] judges it for
    /// the same boundary.
    pub fn contains(&self, point: [f64; 2], tolerance: Tolerance) -> bool {
        if self.pieces.is_empty() {
            return false;
        }
        // On the edge is in: a piece within tolerance of the point is binned in
        // the point's cell.
        let mut near = Vec::new();
        self.candidates(point, [0.0, 0.0], [0.0, 0.0], &mut near);
        for index in near {
            count_piece_test();
            if distance_to(&self.pieces[index as usize], point) <= tolerance.linear() {
                return true;
            }
        }
        for direction in CAST_DIRECTIONS {
            if let Some(inside) = self.cast(point, direction, tolerance) {
                return inside;
            }
        }
        false
    }

    /// [`cast`] over the pieces a ray can reach.
    fn cast(&self, point: [f64; 2], direction: [f64; 2], tolerance: Tolerance) -> Option<bool> {
        let ray = Curve::Ray(Ray {
            origin: point,
            direction,
        });
        let mut candidates = Vec::new();
        self.candidates(point, direction, [0.0, f64::INFINITY], &mut candidates);
        candidates.sort_unstable();
        candidates.dedup();
        let mut hits: Vec<Vec2> = Vec::new();
        for index in candidates {
            let piece = &self.pieces[index as usize];
            count_piece_test();
            for crossing in intersect(&ray, piece, tolerance) {
                let at_end = crossing.t_b <= 1e-6 || crossing.t_b >= 1.0 - 1e-6;
                let tangent = Vec2::from(piece.tangent_at(crossing.t_b));
                if (at_end && !piece.is_closed())
                    || tangent.cross(Vec2::from(direction)).abs() <= 1e-10 * tangent.length()
                {
                    return None;
                }
                hits.push(Vec2::from(crossing.point));
            }
        }
        let mut unique: Vec<Vec2> = Vec::with_capacity(hits.len());
        for hit in hits {
            if unique
                .iter()
                .any(|kept| kept.distance(hit) <= tolerance.linear())
            {
                return None;
            }
            unique.push(hit);
        }
        Some(unique.len() % 2 == 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::curve::{Arc, Circle, Line, XLine};
    use crate::geom2d::polyline::{Polyline, PolylineVertex};
    use std::f64::consts::FRAC_PI_2;

    fn tol() -> Tolerance {
        Tolerance::new(1e-6)
    }

    fn segment(start: [f64; 2], end: [f64; 2]) -> Curve {
        Curve::Line(Line { start, end })
    }

    /// A 10 x 6 rectangle at the origin, as one closed polyline.
    fn rectangle() -> Curve {
        Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([10.0, 0.0]),
                PolylineVertex::straight([10.0, 6.0]),
                PolylineVertex::straight([0.0, 6.0]),
            ],
            closed: true,
        })
    }

    #[test]
    fn the_nearest_point_on_a_segment_is_the_foot_of_the_perpendicular() {
        let found = closest_point(&segment([0.0, 0.0], [10.0, 0.0]), [4.0, 3.0]);
        assert!((found.point[0] - 4.0).abs() < 1e-12 && found.point[1].abs() < 1e-12);
        assert!((found.distance - 3.0).abs() < 1e-12);
        assert!((found.t - 0.4).abs() < 1e-12);
    }

    #[test]
    fn a_point_past_a_segment_snaps_to_its_end() {
        // Not to somewhere on the line's extension, which is what a snap or a
        // hit test would find useless.
        let found = closest_point(&segment([0.0, 0.0], [10.0, 0.0]), [50.0, 0.0]);
        assert_eq!(found.t, 1.0);
        assert!((found.point[0] - 10.0).abs() < 1e-12);
        assert!((found.distance - 40.0).abs() < 1e-12);
    }

    #[test]
    fn a_ray_keeps_its_origin_as_a_floor_but_no_ceiling() {
        let ray = Curve::Ray(Ray {
            origin: [0.0, 0.0],
            direction: [1.0, 0.0],
        });
        // Behind the origin: pulled back to it.
        assert_eq!(closest_point(&ray, [-5.0, 0.0]).t, 0.0);
        // Far ahead: kept, since a ray goes there.
        assert!((closest_point(&ray, [500.0, 0.0]).t - 500.0).abs() < 1e-9);
    }

    #[test]
    fn an_infinite_line_has_no_end_to_be_pulled_back_to() {
        let line = Curve::XLine(XLine {
            base: [0.0, 0.0],
            direction: [1.0, 0.0],
        });
        assert!(closest_point(&line, [-500.0, 3.0]).t < 0.0);
        assert!((distance_to(&line, [-500.0, 3.0]) - 3.0).abs() < 1e-9);
    }

    #[test]
    fn the_nearest_point_on_a_circle_is_along_the_radius() {
        let circle = Curve::Circle(Circle {
            centre: [0.0, 0.0],
            radius: 5.0,
        });
        assert!((distance_to(&circle, [10.0, 0.0]) - 5.0).abs() < 1e-9);
        // Inside counts as near too — three units short of the rim.
        assert!((distance_to(&circle, [2.0, 0.0]) - 3.0).abs() < 1e-9);
    }

    #[test]
    fn a_point_beyond_an_arc_snaps_to_the_nearer_end() {
        // Quarter arc in the first quadrant; the point sits below the start.
        let arc = Curve::Arc(Arc {
            centre: [0.0, 0.0],
            radius: 5.0,
            start_angle: 0.0,
            end_angle: FRAC_PI_2,
        });
        let found = closest_point(&arc, [5.0, -10.0]);
        assert!((found.point[0] - 5.0).abs() < 1e-6 && found.point[1].abs() < 1e-6);
    }

    #[test]
    fn the_nearest_of_several_curves_is_reported_with_its_index() {
        let curves = [
            segment([0.0, 10.0], [10.0, 10.0]),
            segment([0.0, 0.0], [10.0, 0.0]),
            segment([0.0, -20.0], [10.0, -20.0]),
        ];
        let (index, found) = nearest_of(curves.iter(), [5.0, 1.0]).unwrap();
        assert_eq!(index, 1);
        assert!((found.distance - 1.0).abs() < 1e-12);
        assert!(nearest_of([].iter(), [0.0, 0.0]).is_none());
    }

    #[test]
    fn a_point_inside_a_rectangle_is_inside() {
        assert!(contains(&[rectangle()], [5.0, 3.0], tol()));
        assert!(contains(&[rectangle()], [0.5, 0.5], tol()));
    }

    #[test]
    fn a_point_outside_a_rectangle_is_outside() {
        assert!(!contains(&[rectangle()], [-1.0, 3.0], tol()));
        assert!(!contains(&[rectangle()], [5.0, 20.0], tol()));
        assert!(!contains(&[rectangle()], [50.0, 50.0], tol()));
    }

    #[test]
    fn a_point_on_the_boundary_counts_as_inside() {
        // A pick that lands on the edge is asking to be let in.
        assert!(contains(&[rectangle()], [5.0, 0.0], tol()));
        assert!(contains(&[rectangle()], [0.0, 0.0], tol()), "a corner too");
    }

    #[test]
    fn a_boundary_given_as_separate_pieces_works_the_same() {
        // The same rectangle, as four segments rather than one polyline —
        // which is how a hatch loop arrives.
        let pieces = [
            segment([0.0, 0.0], [10.0, 0.0]),
            segment([10.0, 0.0], [10.0, 6.0]),
            segment([10.0, 6.0], [0.0, 6.0]),
            segment([0.0, 6.0], [0.0, 0.0]),
        ];
        assert!(contains(&pieces, [5.0, 3.0], tol()));
        assert!(!contains(&pieces, [15.0, 3.0], tol()));
    }

    #[test]
    fn a_circle_contains_what_is_within_its_radius() {
        let circle = Curve::Circle(Circle {
            centre: [3.0, 4.0],
            radius: 2.0,
        });
        assert!(contains(std::slice::from_ref(&circle), [3.0, 4.0], tol()));
        assert!(contains(std::slice::from_ref(&circle), [4.5, 4.0], tol()));
        assert!(!contains(std::slice::from_ref(&circle), [6.0, 4.0], tol()));
        assert!(!contains(std::slice::from_ref(&circle), [-1.0, 6.0], tol()), "a tangent ray does not enter the circle");
    }

    #[test]
    fn a_point_level_with_a_corner_is_still_judged_correctly() {
        // A ray cast straight out from here grazes two corners at once, which
        // is exactly the case a single fixed direction gets wrong.
        assert!(contains(&[rectangle()], [5.0, 6.0 - 1e-9], tol()));
        assert!(!contains(&[rectangle()], [-5.0, 6.0], tol()));
        assert!(!contains(&[rectangle()], [-5.0, 0.0], tol()));
    }

    #[test]
    fn a_concave_boundary_excludes_its_notch() {
        // An L shape: the notch in the top right is outside.
        let l_shape = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight([0.0, 0.0]),
                PolylineVertex::straight([10.0, 0.0]),
                PolylineVertex::straight([10.0, 4.0]),
                PolylineVertex::straight([4.0, 4.0]),
                PolylineVertex::straight([4.0, 10.0]),
                PolylineVertex::straight([0.0, 10.0]),
            ],
            closed: true,
        });
        assert!(contains(std::slice::from_ref(&l_shape), [2.0, 8.0], tol()), "in the arm");
        assert!(contains(std::slice::from_ref(&l_shape), [8.0, 2.0], tol()), "in the foot");
        assert!(!contains(std::slice::from_ref(&l_shape), [8.0, 8.0], tol()), "in the notch");
        assert!(!contains(std::slice::from_ref(&l_shape), [-1.0, 4.0], tol()), "outside, level with the notch");
    }

    #[test]
    fn an_empty_boundary_contains_nothing() {
        assert!(!contains(&[], [0.0, 0.0], tol()));
    }

    #[test]
    fn survey_coordinates_are_judged_the_same() {
        let origin = [512_345.678, 4_512_345.678];
        let far = Curve::Polyline(Polyline {
            vertices: vec![
                PolylineVertex::straight(origin),
                PolylineVertex::straight([origin[0] + 10.0, origin[1]]),
                PolylineVertex::straight([origin[0] + 10.0, origin[1] + 6.0]),
                PolylineVertex::straight([origin[0], origin[1] + 6.0]),
            ],
            closed: true,
        });
        assert!(contains(std::slice::from_ref(&far), [origin[0] + 5.0, origin[1] + 3.0], tol()));
        assert!(!contains(std::slice::from_ref(&far), [origin[0] - 5.0, origin[1] + 3.0], tol()));
    }

    /// A regular `sides`-gon of `radius` about the origin, one segment per side.
    fn ring_segments(sides: usize, radius: f64) -> Vec<Curve> {
        let vertex = |i: usize| {
            let angle = std::f64::consts::TAU * i as f64 / sides as f64;
            [radius * angle.cos(), radius * angle.sin()]
        };
        (0..sides)
            .map(|i| segment(vertex(i), vertex((i + 1) % sides)))
            .collect()
    }

    /// Values in `[0, 1)` from a fixed seed, so the random queries repeat.
    fn unit_randoms(seed: u64) -> impl Iterator<Item = f64> {
        let mut state = seed;
        std::iter::from_fn(move || {
            state = state
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            Some((state >> 11) as f64 / (1u64 << 53) as f64)
        })
    }

    /// A line through the ring's region at a random place and angle.
    fn random_line(randoms: &mut impl Iterator<Item = f64>) -> crate::geom2d::curve::XLine {
        let base = [
            (randoms.next().unwrap() - 0.5) * 2_400.0,
            (randoms.next().unwrap() - 0.5) * 2_400.0,
        ];
        let angle = randoms.next().unwrap() * std::f64::consts::PI;
        crate::geom2d::curve::XLine {
            base,
            direction: [angle.cos(), angle.sin()],
        }
    }

    #[test]
    fn the_index_judges_points_as_the_scan_does() {
        let boundary = ring_segments(2_000, 1_000.0);
        let index = BoundaryIndex::new(&boundary, tol());
        let mut randoms = unit_randoms(7);
        for _ in 0..300 {
            let point = [
                (randoms.next().unwrap() - 0.5) * 2_400.0,
                (randoms.next().unwrap() - 0.5) * 2_400.0,
            ];
            assert_eq!(
                index.contains(point, tol()),
                contains(&boundary, point, tol()),
                "{point:?}"
            );
        }
    }

    #[test]
    fn the_index_clips_lines_as_the_scan_does() {
        use crate::geom2d::clip::inside_spans;
        let boundary = ring_segments(2_000, 1_000.0);
        let index = BoundaryIndex::new(&boundary, tol());
        let mut randoms = unit_randoms(11);
        for _ in 0..200 {
            let line = Curve::XLine(random_line(&mut randoms));
            assert_eq!(
                index.inside_spans(&line, tol()),
                inside_spans(&boundary, &line, tol()),
                "{line:?}"
            );
        }
    }

    /// Through a 20,000-edge boundary a line tests the pieces it reaches, not all
    /// of them: the scan intersects 20,000 edges per line and per containment
    /// test, the index a few hundred.
    #[test]
    fn the_index_tests_only_the_pieces_a_line_reaches() {
        let boundary = ring_segments(20_000, 1_000.0);
        let index = BoundaryIndex::new(&boundary, tol());
        let mut randoms = unit_randoms(23);
        let lines = 200;
        PIECE_TESTS.with(|count| count.set(0));
        for _ in 0..lines {
            let line = Curve::XLine(random_line(&mut randoms));
            index.inside_spans(&line, tol());
        }
        let tested = PIECE_TESTS.with(|count| count.get());
        assert!(
            tested / lines < 2_000,
            "{tested} piece tests for {lines} lines through 20,000 edges"
        );
    }
}
