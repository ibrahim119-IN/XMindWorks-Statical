//! The outline of a footing that is not a rectangle: an L, a T or any rectilinear polygon (the engineer 2026-11-22,
//! «القاعدة اللي على شكل ال تتعمل دلوقتي»). Drafting geometry: no clause of ACI 318-25 or ECP 203-2025 applies to it.
//!
//! A footing's outline is stored in its record in the footing's own frame ([`FootingShape`]): centimetres from the centre
//! of the outline's bounding box, x along the footing's B (the direction of the outline's first edge) and y across it,
//! counter-clockwise. A rectangle is the four-corner polygon, and a rectangular footing keeps its B and L alone.
//!
//! Everything here works on polygons given as points, in the unit the caller uses.

use glam::DVec2;

/// Coordinates are kept to a tenth of a centimetre, as every size of a record is.
pub const SNAP_CM: f64 = 0.1;

/// A polygon's signed area: positive counter-clockwise.
pub fn signed_area(points: &[DVec2]) -> f64 {
    let count = points.len();
    (0..count)
        .map(|index| {
            let (a, b) = (points[index], points[(index + 1) % count]);
            a.x * b.y - b.x * a.y
        })
        .sum::<f64>()
        / 2.0
}

/// The polygon counter-clockwise, and without a closing point that repeats the first.
pub fn counter_clockwise(points: &[DVec2]) -> Vec<DVec2> {
    let mut points = points.to_vec();
    if points.len() > 1 && (points[0] - points[points.len() - 1]).length() <= 1.0e-12 {
        points.pop();
    }
    if signed_area(&points) < 0.0 {
        points.reverse();
    }
    points
}

/// The lowest-left and the highest-right corner of the polygon's box.
pub fn bounds(points: &[DVec2]) -> (DVec2, DVec2) {
    points.iter().fold((DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)), |(low, high), point| {
        (low.min(*point), high.max(*point))
    })
}

/// The polygon as an exactly rectilinear one: its edges alternate between horizontal and vertical (each within
/// `tolerance` of its direction), each vertical edge has one x and each horizontal edge one y (the mean of its two ends), so
/// the vertices are exact. Counter-clockwise. The polygon is then checked to be simple. The error says what is wrong.
pub fn regularize(points: &[DVec2], tolerance: f64) -> Result<Vec<DVec2>, String> {
    let points = counter_clockwise(points);
    let count = points.len();
    if count < 4 || count % 2 != 0 {
        return Err(format!("an outline of {count} corners is not a rectilinear polygon (an even number of corners, four at least)"));
    }
    // Edge `i` runs from point `i` to point `i + 1`.
    let horizontal = |index: usize| {
        let (a, b) = (points[index], points[(index + 1) % count]);
        (b.y - a.y).abs() <= tolerance && (b.x - a.x).abs() > tolerance
    };
    let vertical = |index: usize| {
        let (a, b) = (points[index], points[(index + 1) % count]);
        (b.x - a.x).abs() <= tolerance && (b.y - a.y).abs() > tolerance
    };
    let first_horizontal = horizontal(0);
    for index in 0..count {
        let expected = first_horizontal == (index % 2 == 0);
        let ok = if expected { horizontal(index) } else { vertical(index) };
        if !ok {
            return Err(format!(
                "edge {} of the outline is not horizontal or vertical (the edges of a rectilinear polygon alternate)",
                index + 1
            ));
        }
    }
    // Each corner takes the x of its vertical edge and the y of its horizontal edge.
    let coordinate = |index: usize, x: bool| {
        let (a, b) = (points[index], points[(index + 1) % count]);
        if x { (a.x + b.x) / 2.0 } else { (a.y + b.y) / 2.0 }
    };
    let mut exact = Vec::with_capacity(count);
    for index in 0..count {
        let before = (index + count - 1) % count;
        let (x, y) = if horizontal(index) {
            (coordinate(before, true), coordinate(index, false))
        } else {
            (coordinate(index, true), coordinate(before, false))
        };
        exact.push(DVec2::new(x, y));
    }
    check_simple(&exact)?;
    Ok(exact)
}

/// [`regularize`] for an outline drawn at any angle: the polygon is turned so that its longest edge lies along x (exactly
/// when that edge is within `tolerance` of the drawing's own axes, so a polygon drawn square to the drawing keeps its
/// coordinates), made exact there, and turned back. Counter-clockwise, without collinear or repeated corners.
pub fn regularize_turned(points: &[DVec2], tolerance: f64) -> Result<Vec<DVec2>, String> {
    let points = simplified(&counter_clockwise(points), tolerance);
    let count = points.len();
    if count < 4 {
        return Err(format!("an outline of {count} corners is not a polygon"));
    }
    let length = |index: usize| (points[(index + 1) % count] - points[index]).length();
    let longest = (0..count).max_by(|a, b| length(*a).total_cmp(&length(*b))).unwrap_or(0);
    let mut along = (points[(longest + 1) % count] - points[longest]).normalize_or_zero();
    if along == DVec2::ZERO {
        return Err("the outline has no length".to_owned());
    }
    // Within `tolerance` over the edge of the drawing's own axis: that axis exactly.
    if along.y.abs() * length(longest) <= tolerance {
        along = DVec2::new(along.x.signum(), 0.0);
    } else if along.x.abs() * length(longest) <= tolerance {
        along = DVec2::new(0.0, along.y.signum());
    }
    let across = DVec2::new(-along.y, along.x);
    let local: Vec<DVec2> = points.iter().map(|point| DVec2::new(point.dot(along), point.dot(across))).collect();
    let exact = regularize(&local, tolerance)?;
    Ok(exact.into_iter().map(|point| along * point.x + across * point.y).collect())
}

/// The polygon without a corner that repeats the one before it (within `tolerance`) and without a corner that lies on the
/// straight line between its neighbours (within `tolerance`).
pub fn simplified(points: &[DVec2], tolerance: f64) -> Vec<DVec2> {
    let mut points = points.to_vec();
    loop {
        let count = points.len();
        if count < 3 {
            return points;
        }
        let remove = (0..count).find(|&index| {
            let (before, here, after) = (points[(index + count - 1) % count], points[index], points[(index + 1) % count]);
            let span = after - before;
            here.distance(before) <= tolerance
                || (span.length() > 0.0 && span.perp_dot(here - before).abs() / span.length() <= tolerance)
        });
        match remove {
            Some(index) => {
                points.remove(index);
            }
            None => return points,
        }
    }
}

/// A polygon whose edges alternate between horizontal and vertical, checked: no repeated corner, no edge touching another
/// edge but its two neighbours, and an area.
fn check_simple(points: &[DVec2]) -> Result<(), String> {
    let count = points.len();
    if signed_area(points).abs() <= 1.0e-12 {
        return Err("the outline has no area".to_owned());
    }
    let edge = |index: usize| (points[index], points[(index + 1) % count]);
    for first in 0..count {
        let (a0, a1) = edge(first);
        if (a1 - a0).length() <= 1.0e-12 {
            return Err("the outline repeats a corner".to_owned());
        }
        for second in first + 1..count {
            if second == first + 1 || (first == 0 && second == count - 1) {
                continue;
            }
            let (b0, b1) = edge(second);
            let (alow, ahigh) = (a0.min(a1), a0.max(a1));
            let (blow, bhigh) = (b0.min(b1), b0.max(b1));
            // Axis-aligned boxes of two segments that meet or cross: the edges touch.
            if alow.x <= bhigh.x + 1.0e-9 && blow.x <= ahigh.x + 1.0e-9 && alow.y <= bhigh.y + 1.0e-9 && blow.y <= ahigh.y + 1.0e-9 {
                return Err("the outline crosses or touches itself".to_owned());
            }
        }
    }
    Ok(())
}

/// The polygon with every coordinate rounded to `step`.
pub fn snapped(points: &[DVec2], step: f64) -> Vec<DVec2> {
    points.iter().map(|point| DVec2::new((point.x / step).round() * step, (point.y / step).round() * step)).collect()
}

/// The rectangles a rectilinear polygon is made of, `[x0, y0, x1, y1]`: its horizontal slabs between the corners' heights,
/// slabs one above the other with the same width joined. The polygon must be rectilinear ([`regularize`]).
pub fn rects(points: &[DVec2]) -> Vec<[f64; 4]> {
    let count = points.len();
    let mut ys: Vec<f64> = points.iter().map(|point| point.y).collect();
    ys.sort_by(f64::total_cmp);
    ys.dedup_by(|a, b| (*a - *b).abs() <= 1.0e-9);
    let mut found: Vec<[f64; 4]> = Vec::new();
    for pair in ys.windows(2) {
        let (y0, y1) = (pair[0], pair[1]);
        let middle = (y0 + y1) / 2.0;
        let mut xs: Vec<f64> = (0..count)
            .filter_map(|index| {
                let (a, b) = (points[index], points[(index + 1) % count]);
                ((a.x - b.x).abs() <= 1.0e-9 && a.y.min(b.y) < middle && a.y.max(b.y) > middle).then_some(a.x)
            })
            .collect();
        xs.sort_by(f64::total_cmp);
        for span in xs.chunks_exact(2) {
            found.push([span[0], y0, span[1], y1]);
        }
    }
    // Slabs of one width stacked on each other are one rectangle.
    loop {
        let join = (0..found.len()).find_map(|first| {
            (0..found.len()).find_map(|second| {
                let (a, b) = (found[first], found[second]);
                (first != second
                    && (a[0] - b[0]).abs() <= 1.0e-9
                    && (a[2] - b[2]).abs() <= 1.0e-9
                    && (a[3] - b[1]).abs() <= 1.0e-9)
                    .then_some((first, second))
            })
        });
        match join {
            Some((first, second)) => {
                found[first][3] = found[second][3];
                found.remove(second);
            }
            None => break,
        }
    }
    found.sort_by(|a, b| (a[1], a[0]).partial_cmp(&(b[1], b[0])).unwrap_or(std::cmp::Ordering::Equal));
    found
}

/// The distance from `point` to the polygon's outline.
fn edge_distance(points: &[DVec2], point: DVec2) -> f64 {
    let count = points.len();
    (0..count)
        .map(|index| {
            let (a, b) = (points[index], points[(index + 1) % count]);
            let span = b - a;
            let along = if span.length_squared() > 0.0 { ((point - a).dot(span) / span.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
            (point - (a + span * along)).length()
        })
        .fold(f64::INFINITY, f64::min)
}

/// Whether `point` is inside the polygon (even-odd rule), strictly.
fn strictly_inside(points: &[DVec2], point: DVec2) -> bool {
    let count = points.len();
    let mut inside = false;
    for index in 0..count {
        let (a, b) = (points[index], points[(index + count - 1) % count]);
        if (a.y > point.y) != (b.y > point.y) && point.x < (b.x - a.x) * (point.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

/// Whether `point` is inside the polygon or on its outline, within `slack`.
pub fn contains(points: &[DVec2], point: DVec2, slack: f64) -> bool {
    strictly_inside(points, point) || edge_distance(points, point) <= slack
}

/// How far `point` is outside the polygon: 0 inside it or on its outline.
pub fn distance_outside(points: &[DVec2], point: DVec2) -> f64 {
    if strictly_inside(points, point) { 0.0 } else { edge_distance(points, point) }
}

/// The polygon grown outward by `distance` on every side (mitred corners: the polygon's Minkowski sum with the square of
/// half side `distance`); counter-clockwise rectilinear input. A negative distance shrinks it.
pub fn offset(points: &[DVec2], distance: f64) -> Vec<DVec2> {
    let count = points.len();
    // The outward normal of a counter-clockwise edge runs to its right.
    let normal = |index: usize| {
        let (a, b) = (points[index], points[(index + 1) % count]);
        let direction = (b - a).normalize_or_zero();
        DVec2::new(direction.y, -direction.x)
    };
    (0..count).map(|index| points[index] + (normal((index + count - 1) % count) + normal(index)) * distance).collect()
}

/// The stretches of the polygon along the line `x = at` (`vertical`) or `y = at`: each as `(from, to)` along the line,
/// separate stretches where a notch cuts it, in order.
pub fn chords(points: &[DVec2], vertical: bool, at: f64) -> Vec<(f64, f64)> {
    let mut spans: Vec<(f64, f64)> = rects(points)
        .into_iter()
        .filter_map(|rect| {
            let (lo, hi, from, to) = if vertical { (rect[0], rect[2], rect[1], rect[3]) } else { (rect[1], rect[3], rect[0], rect[2]) };
            (lo - 1.0e-9 <= at && at <= hi + 1.0e-9).then_some((from, to))
        })
        .collect();
    spans.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (from, to) in spans {
        match merged.last_mut() {
            Some(last) if from <= last.1 + 1.0e-9 => last.1 = last.1.max(to),
            _ => merged.push((from, to)),
        }
    }
    merged
}

/// A point well inside the polygon: the middle of its largest rectangle.
pub fn interior_point(points: &[DVec2]) -> DVec2 {
    rects(points)
        .into_iter()
        .max_by(|a, b| ((a[2] - a[0]) * (a[3] - a[1])).total_cmp(&((b[2] - b[0]) * (b[3] - b[1]))))
        .map_or_else(|| bounds(points).0, |rect| DVec2::new((rect[0] + rect[2]) / 2.0, (rect[1] + rect[3]) / 2.0))
}

/// Where the polygon stands in the drawing: its box's centre and the direction of the local x axis.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    pub centre: DVec2,
    pub along: DVec2,
}

impl Pose {
    pub fn across(self) -> DVec2 {
        DVec2::new(-self.along.y, self.along.x)
    }

    /// The drawing's point of the local point `local`.
    pub fn world(self, local: DVec2) -> DVec2 {
        self.centre + self.along * local.x + self.across() * local.y
    }

    /// The local point of the drawing's point `world`.
    pub fn local(self, world: DVec2) -> DVec2 {
        let offset = world - self.centre;
        DVec2::new(offset.dot(self.along), offset.dot(self.across()))
    }
}

/// The polygon `world` (counter-clockwise, rectilinear) seen from the frame that starts its corner `start`: the local x
/// axis is the direction of the edge that leaves that corner, the origin the centre of the box in that frame. Returns the
/// pose and the local corners in the order of `world` from `start`.
pub fn local_from(world: &[DVec2], start: usize) -> (Pose, Vec<DVec2>) {
    let count = world.len();
    let ordered: Vec<DVec2> = (0..count).map(|index| world[(start + index) % count]).collect();
    let along = (ordered[1] - ordered[0]).normalize_or_zero();
    let across = DVec2::new(-along.y, along.x);
    let raw: Vec<DVec2> = ordered.iter().map(|point| DVec2::new(point.dot(along), point.dot(across))).collect();
    let (low, high) = bounds(&raw);
    let middle = (low + high) / 2.0;
    let centre = along * middle.x + across * middle.y;
    (Pose { centre, along }, raw.into_iter().map(|point| point - middle).collect())
}

/// The rectangles of a rectilinear polygon in the drawing (`world`, counter-clockwise): [`rects`] of its local polygon,
/// each as four corners in the drawing, in order.
pub fn world_rects(world: &[DVec2]) -> Vec<[DVec2; 4]> {
    let (pose, local) = local_from(world, 0);
    rects(&local)
        .into_iter()
        .map(|rect| {
            [
                pose.world(DVec2::new(rect[0], rect[1])),
                pose.world(DVec2::new(rect[2], rect[1])),
                pose.world(DVec2::new(rect[2], rect[3])),
                pose.world(DVec2::new(rect[0], rect[3])),
            ]
        })
        .collect()
}

/// The corner a polygon's frame starts at so that the same shape gives the same local polygon wherever and however it is
/// drawn: of the corners, the one whose local polygon (rounded to a millionth of the polygon's size, so no unit is needed) is
/// the smallest, compared corner by corner. `world` is counter-clockwise. A shape with a half-turn symmetry has two such
/// corners whose frames give the same polygon: either stands for it.
pub fn canonical_start(world: &[DVec2]) -> usize {
    let (low, high) = bounds(world);
    let step = ((high - low).max_element() * 1.0e-6).max(f64::MIN_POSITIVE);
    let key = |start: usize| -> Vec<(i64, i64)> {
        local_from(world, start).1.iter().map(|point| ((point.x / step).round() as i64, (point.y / step).round() as i64)).collect()
    };
    (0..world.len()).min_by(|a, b| key(*a).cmp(&key(*b))).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    pub fn l_shape() -> Vec<DVec2> {
        // 300 wide, 200 high, the top-right 150 x 100 cut away: counter-clockwise from the lower left.
        [(0.0, 0.0), (300.0, 0.0), (300.0, 100.0), (150.0, 100.0), (150.0, 200.0), (0.0, 200.0)]
            .iter()
            .map(|(x, y)| DVec2::new(*x, *y))
            .collect()
    }

    #[test]
    fn an_l_is_a_rectilinear_polygon_and_a_crooked_one_is_refused() {
        let l = regularize(&l_shape(), 0.5).expect("an L");
        assert_eq!(l.len(), 6);
        assert!((signed_area(&l) - (300.0 * 100.0 + 150.0 * 100.0)).abs() < 1.0e-9);
        // Clockwise input is turned counter-clockwise; a corner a little off is made exact.
        let mut clockwise = l_shape();
        clockwise.reverse();
        clockwise[2].x += 0.2;
        let again = regularize(&clockwise, 0.5).expect("within the tolerance");
        assert!(signed_area(&again) > 0.0);
        assert!(again.iter().all(|point| [0.0, 150.0, 300.0, 100.0, 200.0].iter().any(|v| (point.x - v).abs() < 0.2 || (point.y - v).abs() < 0.2)));
        // A skew edge and a self-touching outline are refused.
        let mut skew = l_shape();
        skew[3].x += 10.0;
        assert!(regularize(&skew, 0.5).is_err());
        let bow_tie: Vec<DVec2> = [(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (50.0, 50.0), (50.0, -50.0), (0.0, -50.0)]
            .iter()
            .map(|(x, y)| DVec2::new(*x, *y))
            .collect();
        assert!(regularize(&bow_tie, 0.5).is_err());
    }

    #[test]
    fn an_l_drawn_at_any_angle_is_made_exact_in_its_own_axes() {
        // The L turned 37 degrees and moved, each corner a little off (a millionth of its size).
        let turn = |point: &DVec2| {
            let (s, c) = 37.0_f64.to_radians().sin_cos();
            DVec2::new(c * point.x - s * point.y, s * point.x + c * point.y) + DVec2::new(1000.0, -400.0)
        };
        let drawn: Vec<DVec2> = l_shape().iter().map(turn).collect();
        let mut noisy = drawn.clone();
        noisy[1] += DVec2::new(1.0e-5, -1.0e-5);
        let exact = regularize_turned(&noisy, 1.0e-4).expect("a turned L");
        assert_eq!(exact.len(), 6);
        assert!((signed_area(&exact) - 45000.0).abs() < 0.1);
        for (a, b) in exact.iter().zip(&drawn) {
            assert!((*a - *b).length() < 1.0e-4, "{a:?} {b:?}");
        }
        // Collinear corners on an edge are dropped, a polygon square to the drawing keeps its coordinates exactly.
        let mut with_middle = l_shape();
        with_middle.insert(1, DVec2::new(150.0, 0.0));
        let flat = regularize_turned(&with_middle, 0.5).unwrap();
        assert_eq!(flat, regularize(&l_shape(), 0.5).unwrap());
    }

    #[test]
    fn an_l_splits_into_two_rectangles_and_a_t_into_two() {
        let found = rects(&l_shape());
        assert_eq!(found, vec![[0.0, 0.0, 300.0, 100.0], [0.0, 100.0, 150.0, 200.0]]);
        // A T: a 300 x 100 flange on a 100 x 150 stem.
        let t: Vec<DVec2> = [(100.0, 0.0), (200.0, 0.0), (200.0, 150.0), (300.0, 150.0), (300.0, 250.0), (0.0, 250.0), (0.0, 150.0), (100.0, 150.0)]
            .iter()
            .map(|(x, y)| DVec2::new(*x, *y))
            .collect();
        let t = regularize(&t, 0.5).unwrap();
        assert_eq!(rects(&t), vec![[100.0, 0.0, 200.0, 150.0], [0.0, 150.0, 300.0, 250.0]]);
    }

    #[test]
    fn a_point_in_the_notch_is_outside_and_the_distance_is_measured_to_the_outline() {
        let l = regularize(&l_shape(), 0.5).unwrap();
        assert!(contains(&l, DVec2::new(75.0, 150.0), 0.0));
        assert!(contains(&l, DVec2::new(250.0, 50.0), 0.0));
        assert!(!contains(&l, DVec2::new(250.0, 150.0), 0.0), "the notch");
        assert!(contains(&l, DVec2::new(300.0, 50.0), 1.0e-6), "on the outline");
        assert!((distance_outside(&l, DVec2::new(250.0, 150.0)) - 50.0).abs() < 1.0e-9);
        assert_eq!(distance_outside(&l, DVec2::new(10.0, 10.0)), 0.0);
    }

    #[test]
    fn a_chord_of_an_l_changes_by_zone_and_is_cut_by_the_notch() {
        let l = regularize(&l_shape(), 0.5).unwrap();
        assert_eq!(chords(&l, false, 50.0), vec![(0.0, 300.0)], "a line along x in the lower arm");
        assert_eq!(chords(&l, false, 150.0), vec![(0.0, 150.0)], "in the upper arm");
        assert_eq!(chords(&l, true, 75.0), vec![(0.0, 200.0)], "a line along y through both arms");
        assert_eq!(chords(&l, true, 250.0), vec![(0.0, 100.0)], "under the notch");
        // A line through the notch of a U-shaped outline is cut in two.
        let u: Vec<DVec2> = [(0.0, 0.0), (300.0, 0.0), (300.0, 200.0), (200.0, 200.0), (200.0, 100.0), (100.0, 100.0), (100.0, 200.0), (0.0, 200.0)]
            .iter()
            .map(|(x, y)| DVec2::new(*x, *y))
            .collect();
        let u = regularize(&u, 0.5).unwrap();
        assert_eq!(chords(&u, false, 150.0), vec![(0.0, 100.0), (200.0, 300.0)]);
    }

    #[test]
    fn the_offset_of_an_l_is_the_l_grown_by_the_distance_on_every_side() {
        let l = regularize(&l_shape(), 0.5).unwrap();
        let grown = offset(&l, 10.0);
        let area = signed_area(&grown);
        // The Minkowski sum with a square of half side 10: the area of the L, its perimeter times 10, and the four 10 x 10
        // convex corners less the one reflex corner's 10 x 10 (four corner squares: 5 convex, 1 reflex).
        let perimeter = 300.0 + 100.0 + 150.0 + 100.0 + 150.0 + 200.0;
        let expected = signed_area(&l) + perimeter * 10.0 + (5.0 - 1.0) * 100.0;
        assert!((area - expected).abs() < 1.0e-6, "{area} {expected}");
        assert!(grown.iter().any(|point| (point.x + 10.0).abs() < 1.0e-9 && (point.y + 10.0).abs() < 1.0e-9));
        // The reflex corner (150, 100) moves to (160, 110): towards the notch.
        assert!(grown.iter().any(|point| (point.x - 160.0).abs() < 1.0e-9 && (point.y - 110.0).abs() < 1.0e-9));
    }

    #[test]
    fn the_frame_of_an_l_is_the_same_wherever_it_is_drawn_and_turned() {
        let l = regularize(&l_shape(), 0.5).unwrap();
        let reference = {
            let start = canonical_start(&l);
            local_from(&l, start).1
        };
        // The same L turned 37 degrees and moved, its outline starting at another corner.
        let turn = |point: &DVec2| {
            let (s, c) = 37.0_f64.to_radians().sin_cos();
            DVec2::new(c * point.x - s * point.y, s * point.x + c * point.y) + DVec2::new(1000.0, -400.0)
        };
        let moved: Vec<DVec2> = l.iter().map(turn).collect();
        let shifted: Vec<DVec2> = (0..moved.len()).map(|index| moved[(index + 3) % moved.len()]).collect();
        let start = canonical_start(&shifted);
        let (pose, local) = local_from(&shifted, start);
        assert_eq!(local.len(), reference.len());
        for (a, b) in local.iter().zip(&reference) {
            assert!((*a - *b).length() < 1.0e-6, "{a:?} {b:?}");
        }
        // The local polygon is centred on its box and the pose maps it back onto the drawing.
        let (low, high) = bounds(&local);
        assert!((low + high).length() < 1.0e-6);
        for (point, world) in local.iter().zip((0..shifted.len()).map(|index| shifted[(start + index) % shifted.len()])) {
            assert!((pose.world(*point) - world).length() < 1.0e-6);
            assert!((pose.local(world) - *point).length() < 1.0e-6);
        }
    }
}
