//! Vector hidden-line removal for plotted 3-D content.
//!
//! In a Hidden viewport a plotted edge is cut where a 3-D face stands in front
//! of it, as seen down the view direction. The cut is exact. The face is
//! planar, so its depth is affine over the view plane; the edge is straight in
//! the view plane, so its depth is affine along itself. Their difference is
//! therefore affine in the edge parameter, and the stretch behind one face is a
//! single interval. Orthographic viewports only.

use std::sync::OnceLock;

use rustc_hash::FxHashMap;

/// The 3-D faces of one viewport, projected onto the view plane with the depth
/// of each corner. Depth grows toward the viewer.
#[derive(Debug, Default)]
pub(crate) struct HiddenLines {
    faces: Vec<Face>,
    /// An edge is hidden only where a face is nearer than it by more than this.
    tolerance: f64,
    /// The faces bucketed by view-plane cell. Built by the first query after the
    /// last face was added, and dropped by every `push_face` (SC1-005).
    grid: OnceLock<Grid>,
}

#[derive(Debug)]
struct Face {
    /// Counter-clockwise in the view plane.
    corners: [[f64; 2]; 3],
    /// Depth of the plane at `corners[0]` and its gradient over the view plane.
    base: f64,
    gradient: [f64; 2],
    min: [f64; 2],
    max: [f64; 2],
}

impl Face {
    fn depth_at(&self, p: [f64; 2]) -> f64 {
        let dx = p[0] - self.corners[0][0];
        let dy = p[1] - self.corners[0][1];
        self.base + self.gradient[0] * dx + self.gradient[1] * dy
    }
}

/// A face whose bounding box covers more cells than this is not bucketed. Every
/// query tests it, so one very large face costs its own test and nothing more.
const MAX_CELLS_PER_FACE: i64 = 64;

/// The grid is never finer than the drawing's extent over this many cells, so a
/// few tiny faces in a large drawing cannot make a query walk empty cells.
const MAX_AXIS_CELLS: f64 = 1024.0;

/// Faces bucketed into square view-plane cells. A cell holds the faces whose
/// bounding box covers it, in ascending index order.
#[derive(Debug)]
struct Grid {
    origin: [f64; 2],
    cell: f64,
    cols: i64,
    rows: i64,
    cells: FxHashMap<(i64, i64), Vec<u32>>,
    /// Faces too large to bucket, tested by every query.
    large: Vec<u32>,
}

impl Grid {
    /// The grid over `faces`. The cell is the median face extent, widened only
    /// when the faces span more than `MAX_AXIS_CELLS` cells across.
    fn build(faces: &[Face]) -> Grid {
        if faces.is_empty() {
            return Grid {
                origin: [0.0; 2],
                cell: 1.0,
                cols: 0,
                rows: 0,
                cells: FxHashMap::default(),
                large: Vec::new(),
            };
        }
        let mut min = [f64::INFINITY; 2];
        let mut max = [f64::NEG_INFINITY; 2];
        let mut extents: Vec<f64> = Vec::with_capacity(faces.len());
        for face in faces {
            for k in 0..2 {
                min[k] = min[k].min(face.min[k]);
                max[k] = max[k].max(face.max[k]);
            }
            extents.push((face.max[0] - face.min[0]).max(face.max[1] - face.min[1]));
        }
        extents.sort_unstable_by(f64::total_cmp);
        let median = extents[extents.len() / 2];
        let span = (max[0] - min[0]).max(max[1] - min[1]);
        let mut cell = median.max(span / MAX_AXIS_CELLS);
        if !(cell.is_finite() && cell > 0.0) {
            cell = 1.0;
        }
        let mut grid = Grid {
            origin: min,
            cell,
            cols: ((max[0] - min[0]) / cell).floor() as i64 + 1,
            rows: ((max[1] - min[1]) / cell).floor() as i64 + 1,
            cells: FxHashMap::default(),
            large: Vec::new(),
        };
        for (index, face) in faces.iter().enumerate() {
            let (x0, x1) = (grid.column(face.min[0]), grid.column(face.max[0]));
            let (y0, y1) = (grid.row(face.min[1]), grid.row(face.max[1]));
            if (x1 - x0 + 1) * (y1 - y0 + 1) > MAX_CELLS_PER_FACE {
                grid.large.push(index as u32);
                continue;
            }
            for col in x0..=x1 {
                for row in y0..=y1 {
                    grid.cells.entry((col, row)).or_default().push(index as u32);
                }
            }
        }
        grid
    }

    fn column(&self, x: f64) -> i64 {
        (((x - self.origin[0]) / self.cell).floor() as i64).clamp(0, self.cols - 1)
    }

    fn row(&self, y: f64) -> i64 {
        (((y - self.origin[1]) / self.cell).floor() as i64).clamp(0, self.rows - 1)
    }

    /// The faces that may meet the segment `a → b`, in ascending index order and
    /// each once. The walk visits the columns the segment crosses and, in each,
    /// the rows its part of the segment spans. A column's slab is grown by a whole
    /// cell on each side, so rounding at a cell edge cannot drop a face.
    fn candidates(&self, a: [f64; 2], b: [f64; 2], out: &mut Vec<u32>) {
        out.extend_from_slice(&self.large);
        if self.cols == 0 {
            return;
        }
        let r = [b[0] - a[0], b[1] - a[1]];
        let first = ((a[0].min(b[0]) - self.origin[0]) / self.cell).floor() as i64 - 1;
        let last = ((a[0].max(b[0]) - self.origin[0]) / self.cell).floor() as i64 + 1;
        for col in first.max(0)..=last.min(self.cols - 1) {
            let slab_lo = self.origin[0] + (col - 1) as f64 * self.cell;
            let slab_hi = self.origin[0] + (col + 2) as f64 * self.cell;
            let (t_lo, t_hi) = if r[0] == 0.0 {
                if a[0] < slab_lo || a[0] > slab_hi {
                    continue;
                }
                (0.0, 1.0)
            } else {
                let ta = (slab_lo - a[0]) / r[0];
                let tb = (slab_hi - a[0]) / r[0];
                (ta.min(tb).max(0.0), ta.max(tb).min(1.0))
            };
            if t_lo > t_hi {
                continue;
            }
            let ya = a[1] + r[1] * t_lo;
            let yb = a[1] + r[1] * t_hi;
            let low = self.row(ya.min(yb) - self.cell);
            let high = self.row(ya.max(yb) + self.cell);
            for row in low..=high {
                if let Some(list) = self.cells.get(&(col, row)) {
                    out.extend_from_slice(list);
                }
            }
        }
    }
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

impl HiddenLines {
    pub(crate) fn new(tolerance: f64) -> Self {
        Self {
            faces: Vec::new(),
            tolerance: tolerance.max(0.0),
            grid: OnceLock::new(),
        }
    }

    /// Adds one face given as three view-plane corners with their depths. A face
    /// with no area in the view plane is seen edge-on and hides nothing.
    pub(crate) fn push_face(&mut self, corners: [([f64; 2], f64); 3]) {
        self.grid.take();
        if corners
            .iter()
            .any(|(p, d)| !p[0].is_finite() || !p[1].is_finite() || !d.is_finite())
        {
            return;
        }
        let mut c = [corners[0].0, corners[1].0, corners[2].0];
        let mut z = [corners[0].1, corners[1].1, corners[2].1];
        let area2 = cross(
            [c[1][0] - c[0][0], c[1][1] - c[0][1]],
            [c[2][0] - c[0][0], c[2][1] - c[0][1]],
        );
        if area2.abs() <= 1e-12 {
            return;
        }
        if area2 < 0.0 {
            c.swap(1, 2);
            z.swap(1, 2);
        }
        // Depth is affine over the plane: z = z0 + g · (p − p0). Solve for g from
        // the two edges leaving corner 0.
        let e1 = [c[1][0] - c[0][0], c[1][1] - c[0][1]];
        let e2 = [c[2][0] - c[0][0], c[2][1] - c[0][1]];
        let (f1, f2) = (z[1] - z[0], z[2] - z[0]);
        let det = cross(e1, e2);
        let gradient = [
            (f1 * e2[1] - f2 * e1[1]) / det,
            (-f1 * e2[0] + f2 * e1[0]) / det,
        ];
        let min = [
            c[0][0].min(c[1][0]).min(c[2][0]),
            c[0][1].min(c[1][1]).min(c[2][1]),
        ];
        let max = [
            c[0][0].max(c[1][0]).max(c[2][0]),
            c[0][1].max(c[1][1]).max(c[2][1]),
        ];
        self.faces.push(Face {
            corners: c,
            base: z[0],
            gradient,
            min,
            max,
        });
    }

    /// The parameter intervals of the segment `a → b` (depths `da`, `db`) that no
    /// face hides, in order. `[(0.0, 1.0)]` when nothing hides it.
    pub(crate) fn visible(&self, a: [f64; 2], da: f64, b: [f64; 2], db: f64) -> Vec<(f64, f64)> {
        if !(a[0].is_finite() && a[1].is_finite() && b[0].is_finite() && b[1].is_finite()) {
            return Vec::new();
        }
        let grid = self.grid.get_or_init(|| Grid::build(&self.faces));
        let mut candidates = Vec::new();
        grid.candidates(a, b, &mut candidates);
        candidates.sort_unstable();
        candidates.dedup();
        self.visible_among(candidates.iter().map(|&i| i as usize), a, da, b, db)
    }

    /// The intervals of `a → b` that the faces at `indices` leave visible. The
    /// per-face test is the one `visible` has always run; `visible` only chooses
    /// which faces to offer it.
    fn visible_among(
        &self,
        indices: impl Iterator<Item = usize>,
        a: [f64; 2],
        da: f64,
        b: [f64; 2],
        db: f64,
    ) -> Vec<(f64, f64)> {
        let r = [b[0] - a[0], b[1] - a[1]];
        let mut hidden: Vec<(f64, f64)> = Vec::new();
        for index in indices {
            let face = &self.faces[index];
            if a[0].max(b[0]) < face.min[0]
                || a[0].min(b[0]) > face.max[0]
                || a[1].max(b[1]) < face.min[1]
                || a[1].min(b[1]) > face.max[1]
            {
                continue;
            }
            let Some((t0, t1)) = clip_to_triangle(a, r, &face.corners) else {
                continue;
            };
            // g(t) = face depth − segment depth = g0 + g1·t; hidden where g > tolerance.
            let fa = face.depth_at(a);
            let fb = face.depth_at(b);
            let g0 = fa - da;
            let g1 = (fb - fa) - (db - da);
            let (mut lo, mut hi) = (t0, t1);
            if g1 == 0.0 {
                if g0 <= self.tolerance {
                    continue;
                }
            } else {
                let root = (self.tolerance - g0) / g1;
                if g1 > 0.0 {
                    lo = lo.max(root);
                } else {
                    hi = hi.min(root);
                }
            }
            if hi - lo > 1e-12 {
                hidden.push((lo, hi));
            }
        }
        hidden.sort_by(|x, y| x.0.total_cmp(&y.0));
        let mut visible = Vec::new();
        let mut cursor = 0.0_f64;
        for (lo, hi) in hidden {
            if lo > cursor {
                visible.push((cursor, lo));
            }
            cursor = cursor.max(hi);
        }
        if cursor < 1.0 {
            visible.push((cursor, 1.0));
        }
        visible.retain(|(lo, hi)| hi - lo > 1e-12);
        visible
    }
}

/// The parameter range of `a + r·t` (t in [0, 1]) inside a counter-clockwise
/// triangle, or `None` when the segment misses it.
fn clip_to_triangle(a: [f64; 2], r: [f64; 2], corners: &[[f64; 2]; 3]) -> Option<(f64, f64)> {
    let (mut lo, mut hi) = (0.0_f64, 1.0_f64);
    for k in 0..3 {
        let u = corners[k];
        let v = corners[(k + 1) % 3];
        let e = [v[0] - u[0], v[1] - u[1]];
        // Inside this edge: c0 + c1·t >= 0.
        let c0 = cross(e, [a[0] - u[0], a[1] - u[1]]);
        let c1 = cross(e, r);
        if c1 == 0.0 {
            if c0 < 0.0 {
                return None;
            }
        } else {
            let t = -c0 / c1;
            if c1 > 0.0 {
                lo = lo.max(t);
            } else {
                hi = hi.min(t);
            }
        }
    }
    (hi - lo > 1e-12).then_some((lo, hi))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A square face in the view plane at depth `z`, spanning 0..10 in x and y.
    fn square(z: f64) -> HiddenLines {
        let mut hidden = HiddenLines::new(1e-9);
        let p = |x: f64, y: f64| ([x, y], z);
        hidden.push_face([p(0.0, 0.0), p(10.0, 0.0), p(10.0, 10.0)]);
        hidden.push_face([p(0.0, 0.0), p(10.0, 10.0), p(0.0, 10.0)]);
        hidden
    }

    fn assert_intervals(got: &[(f64, f64)], want: &[(f64, f64)]) {
        assert_eq!(got.len(), want.len(), "{got:?} vs {want:?}");
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g.0 - w.0).abs() < 1e-9 && (g.1 - w.1).abs() < 1e-9,
                "{got:?} vs {want:?}"
            );
        }
    }

    #[test]
    fn an_edge_behind_a_face_is_hidden_where_it_crosses_it() {
        // Face at depth 5, edge at depth 0 (behind). Along y = 5 the edge runs
        // from x = -2 to x = 18, so the face covers x in [0, 10]: t in [0.1, 0.6].
        let hidden = square(5.0);
        let got = hidden.visible([-2.0, 5.0], 0.0, [18.0, 5.0], 0.0);
        assert_intervals(&got, &[(0.0, 0.1), (0.6, 1.0)]);
    }

    #[test]
    fn an_edge_in_front_of_a_face_is_not_hidden() {
        let hidden = square(-5.0);
        let got = hidden.visible([-2.0, 5.0], 0.0, [18.0, 5.0], 0.0);
        assert_intervals(&got, &[(0.0, 1.0)]);
    }

    #[test]
    fn a_sloping_edge_is_cut_where_it_sinks_behind_the_face() {
        // Face at depth 5. The edge drops from depth 10 (in front) to 0 (behind)
        // while it crosses the face; depth 5 is reached at t = 0.5.
        let hidden = square(5.0);
        let got = hidden.visible([2.0, 5.0], 10.0, [8.0, 5.0], 0.0);
        assert_intervals(&got, &[(0.0, 0.5)]);
    }

    #[test]
    fn an_edge_that_misses_every_face_is_fully_visible() {
        let hidden = square(5.0);
        let got = hidden.visible([20.0, 5.0], 0.0, [30.0, 5.0], 0.0);
        assert_intervals(&got, &[(0.0, 1.0)]);
    }

    #[test]
    fn an_edge_on_the_plane_of_the_face_is_not_hidden_by_it() {
        let hidden = square(5.0);
        let got = hidden.visible([-2.0, 5.0], 5.0, [18.0, 5.0], 5.0);
        assert_intervals(&got, &[(0.0, 1.0)]);
    }

    #[test]
    fn an_edge_seen_edge_on_hides_nothing_and_is_never_split_by_a_degenerate_face() {
        let mut hidden = HiddenLines::new(1e-9);
        hidden.push_face([([0.0, 0.0], 5.0), ([5.0, 5.0], 5.0), ([10.0, 10.0], 5.0)]);
        let got = hidden.visible([-2.0, -2.0], 0.0, [12.0, 12.0], 0.0);
        assert_intervals(&got, &[(0.0, 1.0)]);
    }

    /// A deterministic stream of numbers in [0, 1), so the random oracle is the same
    /// on every run.
    struct Lcg(u64);

    impl Lcg {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (self.0 >> 11) as f64 / (1_u64 << 53) as f64
        }

        fn span(&mut self, lo: f64, hi: f64) -> f64 {
            lo + (hi - lo) * self.next()
        }
    }

    /// A random corner near `(cx, cy)` within `size`, at a depth in [-10, 10).
    fn random_corner(rng: &mut Lcg, cx: f64, cy: f64, size: f64) -> ([f64; 2], f64) {
        let x = cx + rng.span(-0.5, 0.5) * size;
        let y = cy + rng.span(-0.5, 0.5) * size;
        ([x, y], rng.span(-10.0, 10.0))
    }

    /// SC1-005: 2,000 pseudo-random triangles (every fiftieth one spans the field,
    /// so the large-face path runs too) and 2,000 pseudo-random segments. The grid
    /// answer equals the brute-force loop over every face, interval for interval.
    #[test]
    fn the_grid_gives_the_brute_force_intervals_for_random_faces_and_segments() {
        let mut rng = Lcg(0x5EED_1DEA);
        let mut hidden = HiddenLines::new(1e-9);
        for index in 0..2000 {
            let cx = rng.span(0.0, 100.0);
            let cy = rng.span(0.0, 100.0);
            let size = if index % 50 == 0 {
                120.0
            } else {
                rng.span(0.5, 6.0)
            };
            let c = [
                random_corner(&mut rng, cx, cy, size),
                random_corner(&mut rng, cx, cy, size),
                random_corner(&mut rng, cx, cy, size),
            ];
            hidden.push_face(c);
        }
        let mut cut = 0;
        for _ in 0..2000 {
            let a = [rng.span(-20.0, 120.0), rng.span(-20.0, 120.0)];
            let b = [rng.span(-20.0, 120.0), rng.span(-20.0, 120.0)];
            let (da, db) = (rng.span(-10.0, 10.0), rng.span(-10.0, 10.0));
            let got = hidden.visible(a, da, b, db);
            let want = hidden.visible_among(0..hidden.faces.len(), a, da, b, db);
            assert_eq!(got, want, "segment {a:?} to {b:?}");
            if got != [(0.0, 1.0)] {
                cut += 1;
            }
        }
        // The comparison is not vacuous: many segments are cut by some face.
        assert!(cut > 500, "only {cut} of 2000 segments were cut");
    }

    /// The point of the grid: a short segment is offered only the faces near it.
    #[test]
    fn a_short_segment_is_offered_only_the_faces_near_it() {
        let mut hidden = HiddenLines::new(1e-9);
        // 2,000 small triangles, each 5 units in front of the segment's depth, on a
        // 50 x 40 lattice.
        for i in 0..2000 {
            let (x, y) = ((i % 50) as f64 * 2.0, (i / 50) as f64 * 2.0);
            hidden.push_face([([x, y], 5.0), ([x + 1.5, y], 5.0), ([x, y + 1.5], 5.0)]);
        }
        let grid = Grid::build(&hidden.faces);
        let (a, b) = ([10.0, 10.0], [10.5, 10.5]);
        let mut offered = Vec::new();
        grid.candidates(a, b, &mut offered);
        offered.sort_unstable();
        offered.dedup();
        assert!(
            offered.len() < 40,
            "{} of 2000 faces offered",
            offered.len()
        );
        // Every face that hides part of the segment is among the offered ones.
        let mut hiding = 0;
        for index in 0..hidden.faces.len() {
            let got = hidden.visible_among(std::iter::once(index), a, 0.0, b, 0.0);
            if got != [(0.0, 1.0)] {
                hiding += 1;
                assert!(
                    offered.contains(&(index as u32)),
                    "face {index} hides the segment"
                );
            }
        }
        assert!(hiding > 0, "the segment is hidden by some face");
    }

    /// A face pushed after a query is seen by the next query: the grid built for the
    /// first query is dropped when the face is added.
    #[test]
    fn a_face_added_after_a_query_is_seen_by_the_next_query() {
        let mut hidden = HiddenLines::new(1e-9);
        // The triangle (0,0) (10,0) (10,10) covers x in [5, 10] on the line y = 5.
        hidden.push_face([([0.0, 0.0], 5.0), ([10.0, 0.0], 5.0), ([10.0, 10.0], 5.0)]);
        let before = hidden.visible([-2.0, 5.0], 0.0, [12.0, 5.0], 0.0);
        assert_intervals(&before, &[(0.0, 0.5), (12.0 / 14.0, 1.0)]);
        // The triangle (0,0) (10,10) (0,10) adds x in [0, 5] on the same line.
        hidden.push_face([([0.0, 0.0], 5.0), ([10.0, 10.0], 5.0), ([0.0, 10.0], 5.0)]);
        let after = hidden.visible([-2.0, 5.0], 0.0, [12.0, 5.0], 0.0);
        assert_intervals(&after, &[(0.0, 1.0 / 7.0), (12.0 / 14.0, 1.0)]);
    }
}
