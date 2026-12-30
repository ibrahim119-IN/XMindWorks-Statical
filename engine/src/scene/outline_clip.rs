//! Exact clipping of projected paper-space content to a non-rectangular
//! viewport outline.
//!
//! Plot and print output must stop at a viewport's true outline, as the screen
//! does (the screen stencils the same sampled outline, see
//! `Scene::viewport_clip_boundary_ndc`). Everything here is f64 arithmetic on
//! that sampled outline: a clipped segment ends exactly on the outline edge it
//! crosses, and a fill is split along the outline's own triangulation so no
//! area outside the outline survives.

use kernel::geom2d::Tolerance;

/// A simple closed outline in paper coordinates, prepared for clipping.
#[derive(Clone, Debug)]
pub(crate) struct Outline {
    /// Ring vertices in order, without a repeated closing vertex.
    ring: Vec<[f64; 2]>,
    /// Counter-clockwise triangles whose union is the outline's interior.
    pieces: Vec<Vec<[f64; 2]>>,
    /// `[min_x, min_y, max_x, max_y]`.
    bbox: [f64; 4],
}

fn cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

fn lerp(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    // Endpoints are returned exactly so that neighbouring clipped pieces of a
    // polyline share their joint bit-for-bit.
    if t <= 0.0 {
        a
    } else if t >= 1.0 {
        b
    } else {
        [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
    }
}

fn signed_area(ring: &[[f64; 2]]) -> f64 {
    let n = ring.len();
    0.5 * (0..n)
        .map(|i| cross(ring[i], ring[(i + 1) % n]))
        .sum::<f64>()
}

impl Outline {
    /// Build the outline from its sampled paper-space ring. Returns `None` for
    /// a ring that does not enclose area or cannot be triangulated; callers then
    /// plot nothing in that viewport, which is what the screen shows for a
    /// degenerate clip boundary.
    pub(crate) fn new(points: &[[f32; 3]]) -> Option<Self> {
        let mut ring: Vec<[f64; 2]> = Vec::with_capacity(points.len());
        for p in points {
            if !(p[0].is_finite() && p[1].is_finite()) {
                return None;
            }
            let q = [p[0] as f64, p[1] as f64];
            if ring
                .last()
                .is_none_or(|last| (last[0] - q[0]).hypot(last[1] - q[1]) > 1e-9)
            {
                ring.push(q);
            }
        }
        while ring.len() > 1 {
            let (first, last) = (ring[0], ring[ring.len() - 1]);
            if (first[0] - last[0]).hypot(first[1] - last[1]) <= 1e-9 {
                ring.pop();
            } else {
                break;
            }
        }
        if ring.len() < 3 || signed_area(&ring).abs() <= 1e-12 {
            return None;
        }
        let input: Vec<[f64; 3]> = ring.iter().map(|p| [p[0], p[1], 0.0]).collect();
        let flat = kernel::space::polygon::triangulate(&input, Tolerance::new(1e-9));
        if flat.len() < 3 || flat.len() % 3 != 0 {
            return None;
        }
        let mut pieces = Vec::with_capacity(flat.len() / 3);
        for tri in flat.chunks_exact(3) {
            let mut t = [
                [tri[0][0], tri[0][1]],
                [tri[1][0], tri[1][1]],
                [tri[2][0], tri[2][1]],
            ];
            let area = signed_area(&t);
            if area.abs() <= 1e-18 {
                continue;
            }
            if area < 0.0 {
                t.swap(1, 2);
            }
            pieces.push(t.to_vec());
        }
        if pieces.is_empty() {
            return None;
        }
        let mut bbox = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];
        for p in &ring {
            bbox[0] = bbox[0].min(p[0]);
            bbox[1] = bbox[1].min(p[1]);
            bbox[2] = bbox[2].max(p[0]);
            bbox[3] = bbox[3].max(p[1]);
        }
        Some(Self { ring, pieces, bbox })
    }

    /// Bounding box `[min_x, min_y, max_x, max_y]` of the outline.
    pub(crate) fn bbox(&self) -> [f64; 4] {
        self.bbox
    }

    /// The outline ring, f32, for a consumer that keeps its own copy (the PDF
    /// clip path of glyph runs).
    pub(crate) fn ring_f32(&self) -> Vec<[f32; 2]> {
        self.ring
            .iter()
            .map(|p| [p[0] as f32, p[1] as f32])
            .collect()
    }

    /// Counter-clockwise convex pieces that partition the interior. A fill is
    /// clipped against each piece; the pieces are disjoint, so the union is
    /// exact and a single fill operation paints it without seams.
    pub(crate) fn pieces(&self) -> &[Vec<[f64; 2]>] {
        &self.pieces
    }

    /// Whether a point lies inside the outline (even-odd rule on the ring).
    pub(crate) fn contains(&self, p: [f64; 2]) -> bool {
        if p[0] < self.bbox[0] || p[0] > self.bbox[2] || p[1] < self.bbox[1] || p[1] > self.bbox[3]
        {
            return false;
        }
        let n = self.ring.len();
        let mut inside = false;
        let mut j = n - 1;
        for i in 0..n {
            let (a, b) = (self.ring[j], self.ring[i]);
            if (a[1] > p[1]) != (b[1] > p[1]) {
                let x = a[0] + (p[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                if p[0] < x {
                    inside = !inside;
                }
            }
            j = i;
        }
        inside
    }

    /// Parameter intervals `(t0, t1)` of the segment `a → b` that lie inside the
    /// outline, in order. Intersections are taken against every outline edge, so
    /// each interval ends exactly where the segment meets the outline.
    pub(crate) fn clip_segment(&self, a: [f64; 2], b: [f64; 2]) -> Vec<(f64, f64)> {
        let (lo_x, hi_x) = (a[0].min(b[0]), a[0].max(b[0]));
        let (lo_y, hi_y) = (a[1].min(b[1]), a[1].max(b[1]));
        if hi_x < self.bbox[0] || lo_x > self.bbox[2] || hi_y < self.bbox[1] || lo_y > self.bbox[3]
        {
            return Vec::new();
        }
        let r = [b[0] - a[0], b[1] - a[1]];
        let len2 = r[0] * r[0] + r[1] * r[1];
        if len2 <= 0.0 {
            return if self.contains(a) {
                vec![(0.0, 1.0)]
            } else {
                Vec::new()
            };
        }
        let len = len2.sqrt();
        let n = self.ring.len();
        let mut ts = vec![0.0, 1.0];
        for i in 0..n {
            let c = self.ring[i];
            let d = self.ring[(i + 1) % n];
            let s = [d[0] - c[0], d[1] - c[1]];
            let slen = (s[0] * s[0] + s[1] * s[1]).sqrt();
            let ca = [c[0] - a[0], c[1] - a[1]];
            let denom = cross(r, s);
            if slen > 0.0 && denom.abs() > 1e-12 * len * slen {
                let t = cross(ca, s) / denom;
                let u = cross(ca, r) / denom;
                if (0.0..=1.0).contains(&t) && (0.0..=1.0).contains(&u) {
                    ts.push(t);
                }
            }
            // A vertex lying on the segment splits it even when the edges
            // through that vertex are parallel to the segment.
            if cross(ca, r).abs() <= 1e-9 * len {
                let t = (ca[0] * r[0] + ca[1] * r[1]) / len2;
                if (0.0..=1.0).contains(&t) {
                    ts.push(t);
                }
            }
        }
        ts.sort_by(f64::total_cmp);
        ts.dedup_by(|x, y| (*x - *y).abs() <= 1e-12);
        let mut out: Vec<(f64, f64)> = Vec::new();
        for w in ts.windows(2) {
            let (t0, t1) = (w[0], w[1]);
            if t1 - t0 <= 1e-12 {
                continue;
            }
            let mid = lerp(a, b, 0.5 * (t0 + t1));
            if self.contains(mid) {
                match out.last_mut() {
                    Some(last) if (last.1 - t0).abs() <= 1e-12 => last.1 = t1,
                    _ => out.push((t0, t1)),
                }
            }
        }
        out
    }

    /// `clip_segment` on f32 paper points, returning the inside pieces as f32
    /// endpoints (each endpoint lies on the outline where it was cut).
    pub(crate) fn clip_segment_f32(&self, a: [f32; 2], b: [f32; 2]) -> Vec<([f32; 2], [f32; 2])> {
        let (a64, b64) = ([a[0] as f64, a[1] as f64], [b[0] as f64, b[1] as f64]);
        self.clip_segment(a64, b64)
            .into_iter()
            .map(|(t0, t1)| {
                let p = lerp(a64, b64, t0);
                let q = lerp(a64, b64, t1);
                ([p[0] as f32, p[1] as f32], [q[0] as f32, q[1] as f32])
            })
            .collect()
    }

    /// Clip a projected polyline (NaN-separated runs, optional per-point
    /// pattern stations) to the outline. Each inside piece of a segment is
    /// emitted between NaN separators, joined to its neighbour when the pen can
    /// stay down across a vertex, exactly like the rectangle clip does.
    pub(crate) fn clip_polyline(
        &self,
        pts: &[[f32; 3]],
        stations: Option<&[f32]>,
        z: f32,
    ) -> (Vec<[f32; 3]>, Vec<f32>) {
        clip_polyline_by(pts, stations, z, |_, a, b| self.clip_segment(a, b))
    }

    /// Conservative test whether the box `[min, max]` can touch the outline:
    /// false only when the box is certainly outside. Used to keep text glyphs
    /// that straddle the outline, whose ink is then clipped by a clip path.
    pub(crate) fn box_may_overlap(&self, min: [f64; 2], max: [f64; 2]) -> bool {
        if max[0] < self.bbox[0]
            || min[0] > self.bbox[2]
            || max[1] < self.bbox[1]
            || min[1] > self.bbox[3]
        {
            return false;
        }
        let corners = [
            [min[0], min[1]],
            [max[0], min[1]],
            [max[0], max[1]],
            [min[0], max[1]],
        ];
        if corners.iter().any(|&c| self.contains(c)) {
            return true;
        }
        let n = self.ring.len();
        for i in 0..n {
            let (a, b) = (self.ring[i], self.ring[(i + 1) % n]);
            if (min[0]..=max[0]).contains(&a[0]) && (min[1]..=max[1]).contains(&a[1]) {
                return true;
            }
            for k in 0..4 {
                if segments_cross(a, b, corners[k], corners[(k + 1) % 4]) {
                    return true;
                }
            }
        }
        false
    }
}

/// Clips a projected polyline (NaN-separated runs, optional per-point pattern
/// stations) to the parameter intervals `segments` gives for each segment. The
/// `j`-th argument is the segment's first point index, and `a`, `b` its
/// endpoints; each returned `(t0, t1)` is an inside piece in [0, 1]. Pieces are
/// emitted between NaN separators, joined where the pen can stay down across a
/// vertex, and stations are interpolated along each piece.
pub(crate) fn clip_polyline_by(
    pts: &[[f32; 3]],
    stations: Option<&[f32]>,
    z: f32,
    mut segments: impl FnMut(usize, [f64; 2], [f64; 2]) -> Vec<(f64, f64)>,
) -> (Vec<[f32; 3]>, Vec<f32>) {
    const NAN3: [f32; 3] = [f32::NAN, f32::NAN, f32::NAN];
    let finite = |p: &[f32; 3]| p[0].is_finite() && p[1].is_finite();
    let mut result: Vec<[f32; 3]> = Vec::new();
    let mut result_stations: Vec<f32> = Vec::new();
    let mut pen_at_vertex = false;
    for j in 0..pts.len().saturating_sub(1) {
        let (p, q) = (pts[j], pts[j + 1]);
        if !finite(&p) || !finite(&q) {
            pen_at_vertex = false;
            continue;
        }
        let a = [p[0] as f64, p[1] as f64];
        let b = [q[0] as f64, q[1] as f64];
        let station = |t: f64| -> f32 {
            match stations {
                Some(values) if t <= 0.0 => values[j],
                Some(values) if t >= 1.0 => values[j + 1],
                Some(values) => {
                    let (s0, s1) = (values[j], values[j + 1]);
                    s0 + (s1 - s0) * t as f32
                }
                None => 0.0,
            }
        };
        let intervals = segments(j, a, b);
        let mut continues = pen_at_vertex;
        for &(t0, t1) in &intervals {
            let start = lerp(a, b, t0);
            let end = lerp(a, b, t1);
            if !(continues && t0 <= 0.0) {
                if !result.is_empty() {
                    result.push(NAN3);
                    if stations.is_some() {
                        result_stations.push(0.0);
                    }
                }
                result.push([start[0] as f32, start[1] as f32, z]);
                if stations.is_some() {
                    result_stations.push(station(t0));
                }
            }
            result.push([end[0] as f32, end[1] as f32, z]);
            if stations.is_some() {
                result_stations.push(station(t1));
            }
            continues = false;
        }
        pen_at_vertex = intervals.last().is_some_and(|&(_, t1)| t1 >= 1.0);
    }
    while result.last().is_some_and(|p| p[0].is_nan()) {
        result.pop();
        if stations.is_some() {
            result_stations.pop();
        }
    }
    (result, result_stations)
}

/// Whether two closed segments share a point (touching counts).
fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let side = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        cross([q[0] - p[0], q[1] - p[1]], [r[0] - p[0], r[1] - p[1]])
    };
    let (d1, d2) = (side(a, b, c), side(a, b, d));
    let (d3, d4) = (side(c, d, a), side(c, d, b));
    (d1 * d2 <= 0.0) && (d3 * d4 <= 0.0)
}

/// Clip a closed ring against a convex counter-clockwise polygon
/// (Sutherland–Hodgman, one half-plane per convex edge).
pub(crate) fn clip_ring_to_convex(ring: &[[f64; 2]], convex: &[[f64; 2]]) -> Vec<[f64; 2]> {
    let mut output = ring.to_vec();
    let m = convex.len();
    for e in 0..m {
        if output.is_empty() {
            break;
        }
        let (a, b) = (convex[e], convex[(e + 1) % m]);
        let edge = [b[0] - a[0], b[1] - a[1]];
        let side = |p: [f64; 2]| cross(edge, [p[0] - a[0], p[1] - a[1]]);
        let input = std::mem::take(&mut output);
        let mut prev = input[input.len() - 1];
        let mut prev_side = side(prev);
        for cur in input {
            let cur_side = side(cur);
            if (cur_side >= 0.0) != (prev_side >= 0.0) {
                let t = prev_side / (prev_side - cur_side);
                output.push([
                    prev[0] + (cur[0] - prev[0]) * t,
                    prev[1] + (cur[1] - prev[1]) * t,
                ]);
            }
            if cur_side >= 0.0 {
                output.push(cur);
            }
            prev = cur;
            prev_side = cur_side;
        }
    }
    output
}

/// The convex pieces of a rectangle, in the same form `Outline::pieces` uses.
pub(crate) fn rect_pieces(xmin: f64, ymin: f64, xmax: f64, ymax: f64) -> Vec<Vec<[f64; 2]>> {
    vec![vec![[xmin, ymin], [xmax, ymin], [xmax, ymax], [xmin, ymax]]]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(x0: f32, y0: f32, x1: f32, y1: f32) -> Outline {
        Outline::new(&[[x0, y0, 0.0], [x1, y0, 0.0], [x1, y1, 0.0], [x0, y1, 0.0]])
            .expect("square outline")
    }

    #[test]
    fn segment_clip_ends_on_the_outline() {
        let sq = square(0.0, 0.0, 10.0, 10.0);
        let parts = sq.clip_segment([-5.0, 5.0], [15.0, 5.0]);
        assert_eq!(parts.len(), 1);
        let (t0, t1) = parts[0];
        assert!((lerp([-5.0, 5.0], [15.0, 5.0], t0)[0] - 0.0).abs() < 1e-12);
        assert!((lerp([-5.0, 5.0], [15.0, 5.0], t1)[0] - 10.0).abs() < 1e-12);
    }

    #[test]
    fn concave_outline_splits_a_segment_into_two_inside_runs() {
        // A U shape open at the top: the segment at y = 8 crosses both arms.
        let u = Outline::new(&[
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [7.0, 10.0, 0.0],
            [7.0, 3.0, 0.0],
            [3.0, 3.0, 0.0],
            [3.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
        ])
        .expect("U outline");
        // At y = 8 the interior is x in [0, 3] and [7, 10].
        let (a, b) = ([-1.0, 8.0], [11.0, 8.0]);
        let xs: Vec<(f64, f64)> = u
            .clip_segment(a, b)
            .into_iter()
            .map(|(t0, t1)| (lerp(a, b, t0)[0], lerp(a, b, t1)[0]))
            .collect();
        assert_eq!(xs.len(), 2, "two arms: {xs:?}");
        for ((x0, x1), (ex0, ex1)) in xs.iter().zip([(0.0, 3.0), (7.0, 10.0)]) {
            assert!((x0 - ex0).abs() < 1e-9 && (x1 - ex1).abs() < 1e-9, "{xs:?}");
        }
    }

    #[test]
    fn polyline_leaves_no_point_outside_and_keeps_pen_across_inside_vertices() {
        let sq = square(0.0, 0.0, 10.0, 10.0);
        let path = [[-5.0f32, 5.0, 0.0], [5.0, 5.0, 0.0], [5.0, 20.0, 0.0]];
        let (pts, stations) = sq.clip_polyline(&path, None, 0.0);
        assert!(stations.is_empty());
        let finite: Vec<[f32; 3]> = pts.iter().copied().filter(|p| p[0].is_finite()).collect();
        assert!(finite
            .iter()
            .all(|p| p[0] >= -1e-4 && p[0] <= 10.0 + 1e-4 && p[1] >= -1e-4 && p[1] <= 10.0 + 1e-4));
        // First run enters at (0,5) and reaches (5,5) and on up to (5,10).
        assert!(pts
            .iter()
            .any(|p| (p[0] - 0.0).abs() < 1e-5 && (p[1] - 5.0).abs() < 1e-5));
        assert!(pts
            .iter()
            .any(|p| (p[0] - 5.0).abs() < 1e-5 && (p[1] - 10.0).abs() < 1e-5));
    }

    #[test]
    fn convex_clip_of_a_ring_keeps_only_the_inside_area() {
        let tri = [[0.0, 0.0], [10.0, 0.0], [0.0, 10.0]];
        let ring = [[-5.0, -5.0], [20.0, -5.0], [20.0, 20.0], [-5.0, 20.0]];
        let out = clip_ring_to_convex(&ring, &tri);
        let area = signed_area(&out).abs();
        assert!((area - 50.0).abs() < 1e-9, "triangle area 50, got {area}");
    }

    #[test]
    fn pieces_partition_the_outline_area() {
        let u = Outline::new(&[
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [10.0, 10.0, 0.0],
            [7.0, 10.0, 0.0],
            [7.0, 3.0, 0.0],
            [3.0, 3.0, 0.0],
            [3.0, 10.0, 0.0],
            [0.0, 10.0, 0.0],
        ])
        .expect("U outline");
        let total: f64 = u.pieces().iter().map(|p| signed_area(p)).sum();
        // 10x10 minus the 4x7 notch.
        assert!((total - (100.0 - 28.0)).abs() < 1e-9, "area {total}");
    }
}
