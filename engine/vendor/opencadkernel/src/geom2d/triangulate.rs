//! Filling a polygon with triangles.
//!
//! Every surface that has to be drawn or measured by area ends up needing
//! this: a face's boundary in its own parameter space is a ring of points,
//! and a renderer wants triangles.
//!
//! # Ear clipping, and why holes are bridged rather than special-cased
//!
//! The method is the simple one: find a corner whose triangle contains no
//! other vertex, cut it off, repeat. Candidate corners are selected by shape
//! score before testing containment, so the first valid candidate is the
//! preferred ear. Difficult rings can still require testing every candidate;
//! the worst case remains cubic in the number of vertices.
//!
//! Holes are joined to the outer ring by a bridge: a pair of coincident edges
//! run out to the hole, round it, and back. The result is one ring with a
//! slit in it, which ear clipping then handles with no cases of its own. The
//! slit's two edges are zero-width and vanish in the triangulation.
//!
//! # What it will not do
//!
//! A self-intersecting ring has no inside to fill, and no triangulation of it
//! is right. That returns nothing rather than a plausible mesh, on the
//! principle that a caller can draw nothing but cannot un-draw a wrong shape.

use super::vec::Vec2;

#[derive(Clone, Copy)]
struct RingBounds {
    min: Vec2,
    max: Vec2,
}

impl RingBounds {
    fn of(ring: &[[f64; 2]]) -> Option<Self> {
        let mut points = ring.iter().copied().map(Vec2::from);
        let first = points.next()?;
        let mut bounds = Self {
            min: first,
            max: first,
        };
        for point in points {
            bounds.min.x = bounds.min.x.min(point.x);
            bounds.min.y = bounds.min.y.min(point.y);
            bounds.max.x = bounds.max.x.max(point.x);
            bounds.max.y = bounds.max.y.max(point.y);
        }
        Some(bounds)
    }

    fn overlaps(self, other: Self) -> bool {
        self.max.x >= other.min.x
            && other.max.x >= self.min.x
            && self.max.y >= other.min.y
            && other.max.y >= self.min.y
    }
}

struct CheckedRing {
    points: Vec<[f64; 2]>,
    area: f64,
    bounds: RingBounds,
}

/// A validated polygon and its axis-aligned local frame.
#[derive(Clone, Debug, PartialEq)]
pub struct PolygonFrame {
    pub origin: [f64; 2],
    pub size: [f64; 2],
    pub points: Vec<[f64; 2]>,
}

/// Cleans and validates one simple polygon.
pub fn polygon_frame(input: &[[f64; 2]], tolerance: super::Tolerance) -> Option<PolygonFrame> {
    if input.iter().flatten().any(|value| !value.is_finite()) {
        return None;
    }
    let limit = tolerance.linear();
    let mut points = Vec::with_capacity(input.len());
    for &point in input {
        if points.last().is_none_or(|previous| {
            Vec2::from(*previous).distance(Vec2::from(point)) > limit
        }) {
            points.push(point);
        }
    }
    while points.len() > 1
        && Vec2::from(points[0]).distance(Vec2::from(*points.last().unwrap())) <= limit
    {
        points.pop();
    }
    let bounds = RingBounds::of(&points)?;
    let size = [bounds.max.x - bounds.min.x, bounds.max.y - bounds.min.y];
    let scale = size[0].max(size[1]);
    let area = signed_area_arrays(&points).abs();
    if size[0] <= limit
        || size[1] <= limit
        || area <= limit * scale.max(limit)
        || !simple(&points, limit)
    {
        return None;
    }
    Some(PolygonFrame {
        origin: [bounds.min.x, bounds.min.y],
        size,
        points,
    })
}

/// Containment depth of each input ring. Even depths are filled exteriors.
pub fn nesting_depths(input: &[Vec<[f64; 2]>]) -> Vec<usize> {
    let rings: Vec<Vec<[f64; 2]>> = input.iter().map(|ring| sanitize(ring)).collect();
    let areas: Vec<f64> = rings
        .iter()
        .map(|ring| signed_area_arrays(ring).abs())
        .collect();

    rings
        .iter()
        .enumerate()
        .map(|(index, ring)| {
            rings
                .iter()
                .enumerate()
                .filter(|(other, outer)| {
                    *other != index
                        && areas[*other] > areas[index]
                        && ring_strictly_contains(outer, ring)
                })
                .count()
        })
        .collect()
}

/// Triangulates rings using even-odd containment.
///
/// Disjoint outer rings, holes, and nested islands may be mixed in any order.
/// Invalid intersecting components are omitted.
pub fn rings(input: &[Vec<[f64; 2]>]) -> (Vec<[f64; 2]>, Vec<[usize; 3]>) {
    let mut rings = Vec::new();
    let mut invalid = Vec::new();
    for raw in input {
        let points = sanitize(raw);
        let Some(bounds) = RingBounds::of(&points) else {
            continue;
        };
        let area = signed_area_arrays(&points);
        if !simple(&points, 0.0) || !area.is_finite() || area == 0.0 {
            invalid.push(CheckedRing {
                points,
                area: area.abs(),
                bounds,
            });
            continue;
        }
        rings.push(CheckedRing {
            points,
            area: area.abs(),
            bounds,
        });
    }

    let mut bad = vec![false; rings.len()];
    for first in 0..rings.len() {
        for second in first + 1..rings.len() {
            if rings[first].bounds.overlaps(rings[second].bounds)
                && ring_boundaries_properly_cross(&rings[first].points, &rings[second].points)
            {
                bad[first] = true;
                bad[second] = true;
            }
        }
    }
    for (index, ring) in rings.iter().enumerate() {
        if invalid.iter().any(|other| rings_interact(ring, other)) {
            bad[index] = true;
        }
    }
    loop {
        let active_bad: Vec<usize> = bad
            .iter()
            .enumerate()
            .filter_map(|(index, bad)| bad.then_some(index))
            .collect();
        let mut changed = false;
        for (index, ring) in rings.iter().enumerate() {
            if !bad[index]
                && active_bad
                    .iter()
                    .any(|other| rings_interact(ring, &rings[*other]))
            {
                bad[index] = true;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }

    let valid: Vec<CheckedRing> = rings
        .into_iter()
        .zip(bad)
        .filter_map(|(ring, bad)| (!bad).then_some(ring))
        .collect();
    let mut parent = vec![None; valid.len()];
    for index in 0..valid.len() {
        parent[index] = (0..valid.len())
            .filter(|other| {
                    *other != index
                        && valid[*other].area > valid[index].area
                    && ring_strictly_contains(&valid[*other].points, &valid[index].points)
            })
            .min_by(|a, b| valid[*a].area.total_cmp(&valid[*b].area));
    }
    let depth: Vec<usize> = (0..valid.len())
        .map(|index| {
            let mut depth = 0;
            let mut next = parent[index];
            while let Some(ancestor) = next {
                depth += 1;
                next = parent[ancestor];
            }
            depth
        })
        .collect();

    let mut points = Vec::new();
    let mut triangles = Vec::new();
    for root in (0..valid.len()).filter(|index| parent[*index].is_none()) {
        let members: Vec<usize> = (0..valid.len())
            .filter(|index| root_of(*index, &parent) == root)
            .collect();
        let mut component_points = Vec::new();
        let mut component_triangles = Vec::new();
        let mut complete = true;
        for outer in members.iter().copied().filter(|index| depth[*index] % 2 == 0) {
            let holes: Vec<Vec<[f64; 2]>> = members
                .iter()
                .copied()
                .filter(|index| parent[*index] == Some(outer) && depth[*index] % 2 == 1)
                .map(|index| valid[index].points.clone())
                .collect();
            let expected = valid[outer].area
                - holes.iter().map(|hole| signed_area_arrays(hole).abs()).sum::<f64>();
            let (local_points, local_triangles) = polygon(&valid[outer].points, &holes);
            if !triangulation_matches(&local_points, &local_triangles, expected) {
                complete = false;
                break;
            }
            let base = component_points.len();
            component_points.extend(local_points);
            component_triangles.extend(local_triangles.into_iter().map(|triangle| {
                [triangle[0] + base, triangle[1] + base, triangle[2] + base]
            }));
        }
        if complete {
            let base = points.len();
            points.extend(component_points);
            triangles.extend(component_triangles.into_iter().map(|triangle| {
                [triangle[0] + base, triangle[1] + base, triangle[2] + base]
            }));
        }
    }
    (points, triangles)
}

fn rings_interact(first: &CheckedRing, second: &CheckedRing) -> bool {
    first.bounds.overlaps(second.bounds)
        && (ring_boundaries_intersect(&first.points, &second.points)
            || ring_strictly_contains(&first.points, &second.points)
            || ring_strictly_contains(&second.points, &first.points))
}

fn sanitize(ring: &[[f64; 2]]) -> Vec<[f64; 2]> {
    if ring.iter().flatten().any(|value| !value.is_finite()) {
        return Vec::new();
    }
    let mut points = Vec::with_capacity(ring.len());
    for point in ring {
        if points.last() != Some(point) {
            points.push(*point);
        }
    }
    while points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    // A corner whose two edges fold back onto each other (a zero-area spike)
    // encloses nothing, but leaves the ring non-simple: drop it, and the
    // duplicate it may leave behind, until none remain.
    let mut index = 0;
    while points.len() >= 3 && index < points.len() {
        let count = points.len();
        let before = Vec2::from(points[(index + count - 1) % count]);
        let here = Vec2::from(points[index]);
        let after = Vec2::from(points[(index + 1) % count]);
        let incoming = before - here;
        let outgoing = after - here;
        let length = incoming.length().max(outgoing.length()).max(1.0);
        let epsilon = 64.0 * f64::EPSILON * length * length;
        if incoming.cross(outgoing).abs() > epsilon || incoming.dot(outgoing) <= 0.0 {
            index += 1;
            continue;
        }
        points.remove(index);
        let count = points.len();
        let previous = (index + count - 1) % count;
        if count > 1 && points[previous] == points[index % count] {
            points.remove(index % count);
        }
        index = index.saturating_sub(1);
    }
    points
}

fn signed_area_arrays(ring: &[[f64; 2]]) -> f64 {
    let points: Vec<Vec2> = ring.iter().copied().map(Vec2::from).collect();
    signed_area(&points)
}

/// Buckets items by the grid cells their boxes cover, so that the pairs that
/// could interact are the ones sharing a cell rather than every pair. Cells
/// are `cell` wide from `origin`; boxes are inclusive, so a shared edge or a
/// touching point still lands in a common cell.
fn grid_cells(
    boxes: &[([f64; 2], [f64; 2])],
    origin: [f64; 2],
    cell: f64,
) -> std::collections::HashMap<(i64, i64), Vec<usize>> {
    let index = |value: f64| (value / cell).floor() as i64;
    let mut cells: std::collections::HashMap<(i64, i64), Vec<usize>> =
        std::collections::HashMap::new();
    for (item, (low, high)) in boxes.iter().enumerate() {
        let (x0, x1) = (index(low[0] - origin[0]), index(high[0] - origin[0]));
        let (y0, y1) = (index(low[1] - origin[1]), index(high[1] - origin[1]));
        for x in x0..=x1 {
            for y in y0..=y1 {
                cells.entry((x, y)).or_default().push(item);
            }
        }
    }
    cells
}

/// Whether a ring is simple: no two vertices coincide within `tolerance`,
/// and no two non-adjacent segments meet. Near pairs come from a uniform grid,
/// so a large ring is checked in about linear time rather than all pairs.
pub(crate) fn simple(ring: &[[f64; 2]], tolerance: f64) -> bool {
    if ring.len() < 3 {
        return false;
    }
    let count = ring.len();
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for point in ring {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    let extent = (high[0] - low[0]).max(high[1] - low[1]);
    if !extent.is_finite() || !tolerance.is_finite() || tolerance < 0.0 {
        return false;
    }
    if extent == 0.0 {
        // Every vertex is the same point, so any two of them coincide.
        return false;
    }
    let cell = (extent / (count as f64).sqrt()).max(tolerance).max(f64::MIN_POSITIVE);
    let neighbours = |key: (i64, i64)| {
        (-1..=1).flat_map(move |dx| (-1..=1).map(move |dy| (key.0 + dx, key.1 + dy)))
    };
    // Vertices that coincide within the tolerance: a point and its neighbours.
    let points: Vec<([f64; 2], [f64; 2])> = ring
        .iter()
        .map(|point| (*point, *point))
        .collect();
    let vertices = grid_cells(&points, low, cell);
    for (index, point) in ring.iter().enumerate() {
        let key = (
            ((point[0] - low[0]) / cell).floor() as i64,
            ((point[1] - low[1]) / cell).floor() as i64,
        );
        for near in neighbours(key) {
            for &other in vertices.get(&near).into_iter().flatten() {
                if other != index
                    && Vec2::from(ring[index]).distance(Vec2::from(ring[other])) <= tolerance
                {
                    return false;
                }
            }
        }
    }
    let segments: Vec<([f64; 2], [f64; 2])> = (0..count)
        .map(|index| {
            let (a, b) = (ring[index], ring[(index + 1) % count]);
            (
                [a[0].min(b[0]) - tolerance, a[1].min(b[1]) - tolerance],
                [a[0].max(b[0]) + tolerance, a[1].max(b[1]) + tolerance],
            )
        })
        .collect();
    let edges = grid_cells(&segments, low, cell);
    for members in edges.values() {
        for (position, &first) in members.iter().enumerate() {
            for &second in &members[position + 1..] {
                let (first, second) = (first.min(second), first.max(second));
                let first_next = (first + 1) % count;
                let second_next = (second + 1) % count;
                if first_next == second || second_next == first {
                    continue;
                }
                if segments_intersect_with_tolerance(
                    ring[first],
                    ring[first_next],
                    ring[second],
                    ring[second_next],
                    tolerance,
                ) {
                    return false;
                }
            }
        }
    }
    for index in 0..ring.len() {
        let before = Vec2::from(ring[(index + ring.len() - 1) % ring.len()]);
        let here = Vec2::from(ring[index]);
        let after = Vec2::from(ring[(index + 1) % ring.len()]);
        let incoming = before - here;
        let outgoing = after - here;
        // A fold: the two edges leave the vertex the same way and the shorter
        // lies on the longer, its far end within `tolerance` of the longer
        // edge's line. The cross product is that distance times the longer
        // length, so the tolerance, a distance, scales with the longer edge
        // alone; only the rounding floor is held at unit scale. A short edge
        // square to its neighbour, as the end of a remnant a few tolerances
        // thin, is a corner.
        let longer = incoming.length().max(outgoing.length());
        let scale = longer.max(1.0);
        let epsilon = (64.0 * f64::EPSILON * scale * scale).max(tolerance * longer);
        if incoming.cross(outgoing).abs() <= epsilon && incoming.dot(outgoing) > 0.0 {
            return false;
        }
    }
    true
}

fn ring_boundaries_intersect(first: &[[f64; 2]], second: &[[f64; 2]]) -> bool {
    any_segment_pair(first, second, |a, b, c, d| segments_intersect(a, b, c, d)).0
}

fn ring_boundaries_properly_cross(first: &[[f64; 2]], second: &[[f64; 2]]) -> bool {
    any_segment_pair(first, second, segments_properly_cross).0
}

/// A segment with its ring of origin and its bounding box, for the sweep.
#[derive(Clone, Copy)]
struct SweepSegment {
    ring: usize,
    from: [f64; 2],
    to: [f64; 2],
    low: [f64; 2],
    high: [f64; 2],
}

/// Whether any segment of `first` and any segment of `second` satisfy `meets`,
/// and how many segment pairs were tested with `meets`.
///
/// A sweep along x: the segments of both rings are sorted by their left edge,
/// and each is tested only against the later segments whose left edge is still
/// within its own x-extent, and only where the boxes also overlap in y. Two
/// segments that meet have overlapping boxes, so no meeting is missed; the
/// boxes are inflated a little so a rounding at a box edge cannot hide one.
/// Rings of many segments cost about their own size, not the product of their
/// sizes.
fn any_segment_pair(
    first: &[[f64; 2]],
    second: &[[f64; 2]],
    meets: impl Fn([f64; 2], [f64; 2], [f64; 2], [f64; 2]) -> bool,
) -> (bool, usize) {
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for point in first.iter().chain(second) {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    let inflate = (high[0] - low[0]).max(high[1] - low[1]) * 1e-12;
    let mut segments: Vec<SweepSegment> = Vec::with_capacity(first.len() + second.len());
    for (ring, points) in [first, second].into_iter().enumerate() {
        for index in 0..points.len() {
            let (from, to) = (points[index], points[(index + 1) % points.len()]);
            segments.push(SweepSegment {
                ring,
                from,
                to,
                low: [from[0].min(to[0]) - inflate, from[1].min(to[1]) - inflate],
                high: [from[0].max(to[0]) + inflate, from[1].max(to[1]) + inflate],
            });
        }
    }
    segments.sort_by(|a, b| a.low[0].total_cmp(&b.low[0]));
    let mut tested = 0;
    for (index, segment) in segments.iter().enumerate() {
        for other in &segments[index + 1..] {
            if other.low[0] > segment.high[0] {
                break;
            }
            if other.ring == segment.ring
                || other.low[1] > segment.high[1]
                || segment.low[1] > other.high[1]
            {
                continue;
            }
            tested += 1;
            let meet = if segment.ring == 0 {
                meets(segment.from, segment.to, other.from, other.to)
            } else {
                meets(other.from, other.to, segment.from, segment.to)
            };
            if meet {
                return (true, tested);
            }
        }
    }
    (false, tested)
}

fn segments_properly_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let (a, b, c, d) = (Vec2::from(a), Vec2::from(b), Vec2::from(c), Vec2::from(d));
    let turn = |p: Vec2, q: Vec2, r: Vec2| (q - p).cross(r - p);
    let values = [turn(a, b, c), turn(a, b, d), turn(c, d, a), turn(c, d, b)];
    let scale = (b - a).length_squared().max((d - c).length_squared()).max(1.0);
    let epsilon = 64.0 * f64::EPSILON * scale;
    (values[0] > epsilon && values[1] < -epsilon
        || values[0] < -epsilon && values[1] > epsilon)
        && (values[2] > epsilon && values[3] < -epsilon
            || values[2] < -epsilon && values[3] > epsilon)
}

fn segments_intersect(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    segments_intersect_with_tolerance(a, b, c, d, 0.0)
}

fn segments_intersect_with_tolerance(
    a: [f64; 2],
    b: [f64; 2],
    c: [f64; 2],
    d: [f64; 2],
    tolerance: f64,
) -> bool {
    let (a, b, c, d) = (Vec2::from(a), Vec2::from(b), Vec2::from(c), Vec2::from(d));
    let turn = |p: Vec2, q: Vec2, r: Vec2| (q - p).cross(r - p);
    let values = [turn(a, b, c), turn(a, b, d), turn(c, d, a), turn(c, d, b)];
    // A turn is its own segment's length times the point's distance from that
    // segment's line. The tolerance is a distance, so each segment's turns
    // are held against the tolerance times its own length; the rounding floor
    // is shared and held at unit scale.
    let (first, second) = ((b - a).length(), (d - c).length());
    let scale = first.max(second).max(1.0);
    let floor = 64.0 * f64::EPSILON * scale * scale;
    let (ab, cd) = (floor.max(tolerance * first), floor.max(tolerance * second));
    let on = |p: Vec2, q: Vec2, r: Vec2, value: f64, epsilon: f64| {
        value.abs() <= epsilon
            && r.x >= p.x.min(q.x) - tolerance
            && r.x <= p.x.max(q.x) + tolerance
            && r.y >= p.y.min(q.y) - tolerance
            && r.y <= p.y.max(q.y) + tolerance
    };
    (values[0] > ab && values[1] < -ab || values[0] < -ab && values[1] > ab)
        && (values[2] > cd && values[3] < -cd || values[2] < -cd && values[3] > cd)
        || on(a, b, c, values[0], ab)
        || on(a, b, d, values[1], ab)
        || on(c, d, a, values[2], cd)
        || on(c, d, b, values[3], cd)
}

fn ring_contains(ring: &[[f64; 2]], point: [f64; 2]) -> bool {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .take(ring.len())
        .fold(false, |inside, (from, to)| {
            inside
                ^ ((from[1] > point[1]) != (to[1] > point[1])
                    && point[0]
                        < (to[0] - from[0]) * (point[1] - from[1]) / (to[1] - from[1])
                            + from[0])
        })
}

fn ring_strictly_contains(outer: &[[f64; 2]], inner: &[[f64; 2]]) -> bool {
    inner
        .iter()
        .copied()
        .find(|point| !point_on_boundary(outer, *point))
        .is_some_and(|point| ring_contains(outer, point))
}

fn point_on_boundary(ring: &[[f64; 2]], point: [f64; 2]) -> bool {
    ring.iter()
        .zip(ring.iter().cycle().skip(1))
        .take(ring.len())
        .any(|(&start, &end)| point_on_segment(start, end, point))
}

fn point_on_segment(start: [f64; 2], end: [f64; 2], point: [f64; 2]) -> bool {
    let (start, end, point) = (Vec2::from(start), Vec2::from(end), Vec2::from(point));
    let edge = end - start;
    let offset = point - start;
    let epsilon = 64.0 * f64::EPSILON * edge.length_squared().max(1.0);
    edge.cross(offset).abs() <= epsilon
        && point.x >= start.x.min(end.x) - epsilon
        && point.x <= start.x.max(end.x) + epsilon
        && point.y >= start.y.min(end.y) - epsilon
        && point.y <= start.y.max(end.y) + epsilon
}

fn root_of(mut index: usize, parent: &[Option<usize>]) -> usize {
    while let Some(next) = parent[index] {
        index = next;
    }
    index
}

fn triangulation_matches(
    points: &[[f64; 2]],
    triangles: &[[usize; 3]],
    expected: f64,
) -> bool {
    if triangles.is_empty() || !expected.is_finite() || expected <= 0.0 {
        return false;
    }
    let mut area = 0.0;
    for triangle in triangles {
        let Some((&a, &b, &c)) = points
            .get(triangle[0])
            .zip(points.get(triangle[1]))
            .zip(points.get(triangle[2]))
            .map(|((a, b), c)| (a, b, c))
        else {
            return false;
        };
        let twice = (Vec2::from(b) - Vec2::from(a)).cross(Vec2::from(c) - Vec2::from(a));
        if !twice.is_finite() || twice <= 0.0 {
            return false;
        }
        area += twice * 0.5;
    }
    (area - expected).abs() <= expected.max(1.0) * 1.0e-9
}

/// Triangles filling `outer`, with `holes` removed.
///
/// Each triangle is three indices into a single point list, which is returned
/// alongside: the outer ring first, then each hole in turn. A caller mapping
/// the result somewhere else — onto a surface, into a vertex buffer — then
/// transforms the points once rather than once per triangle.
///
/// Rings need not be closed by repeating their first point, and their winding
/// does not matter: the outer is taken counter-clockwise and holes clockwise,
/// whichever way they arrive.
pub fn polygon(outer: &[[f64; 2]], holes: &[Vec<[f64; 2]>]) -> (Vec<[f64; 2]>, Vec<[usize; 3]>) {
    let mut points: Vec<Vec2> = orient(outer, true);
    if points.len() < 3 {
        return (Vec::new(), Vec::new());
    }
    let mut ring: Vec<usize> = (0..points.len()).collect();

    // Holes are bridged into the outer ring in order of how far right they
    // reach, so an inner hole is joined to the ring the outer one already
    // became rather than to the original.
    let mut pending: Vec<Vec<Vec2>> = holes
        .iter()
        .map(|hole| orient(hole, false))
        .filter(|hole| hole.len() >= 3)
        .collect();
    pending.sort_by(|a, b| rightmost(b).1.x.total_cmp(&rightmost(a).1.x));
    for hole in pending {
        bridge(&mut points, &mut ring, hole);
    }

    let triangles = clip_ears(&points, ring);
    (points.into_iter().map(Vec2::to_array).collect(), triangles)
}

/// A ring as points, wound the way asked for.
fn orient(ring: &[[f64; 2]], counter_clockwise: bool) -> Vec<Vec2> {
    let mut points: Vec<Vec2> = ring.iter().copied().map(Vec2::from).collect();
    // A ring given closed carries its first point twice, which every step
    // below would treat as a zero-length edge.
    if points.len() > 1 && points[0] == points[points.len() - 1] {
        points.pop();
    }
    if (signed_area(&points) > 0.0) != counter_clockwise {
        points.reverse();
    }
    points
}

fn signed_area(points: &[Vec2]) -> f64 {
    if points.len() < 3 {
        return 0.0;
    }
    let origin = points[0];
    (1..points.len() - 1)
        .map(|index| (points[index] - origin).cross(points[index + 1] - origin))
        .sum::<f64>()
        * 0.5
}

/// The index and position of a ring's rightmost point.
fn rightmost(ring: &[Vec2]) -> (usize, Vec2) {
    let mut best = 0;
    for (index, point) in ring.iter().enumerate() {
        if point.x > ring[best].x {
            best = index;
        }
    }
    (best, ring[best])
}

/// Joins a hole into the ring with a two-edge bridge.
///
/// The bridge runs from the hole's rightmost point to a vertex of the ring
/// that can see it. Rightmost because every other vertex of the hole is to
/// its left, so nothing of the hole itself is in the way.
///
/// Finding the far end is the part that has to be done properly. "The nearest
/// vertex nothing crosses" is not enough: with two holes it happily picks a
/// vertex of the other one and runs the bridge straight through it, crossing
/// no edge and enclosing the wrong region — which shows up as a ring with no
/// ear anywhere and no triangles at all.
///
/// So cast a ray to the right, insert its first crossing into the ring, and
/// bridge straight to that point. Giving each hole its own crossing also keeps
/// aligned holes from sharing a distant ring vertex and producing overlapping
/// bridge slits.
fn bridge(points: &mut Vec<Vec2>, ring: &mut Vec<usize>, hole: Vec<Vec2>) {
    let (start, from) = rightmost(&hole);
    let Some(at) = bridge_target(points, ring, from) else {
        return;
    };

    let base = points.len();
    points.extend(hole.iter().copied());

    // Out along the bridge, once round the hole, and back. The two coincident
    // edges are a slit of no width, which ear clipping then treats like any
    // other part of the ring.
    let mut spliced: Vec<usize> = Vec::with_capacity(ring.len() + hole.len() + 2);
    spliced.extend_from_slice(&ring[..=at]);
    for step in 0..hole.len() {
        spliced.push(base + (start + step) % hole.len());
    }
    spliced.push(base + start);
    spliced.push(ring[at]);
    spliced.extend_from_slice(&ring[at + 1..]);
    *ring = spliced;
}

/// Inserts the first point where a ray to the right meets the ring.
fn bridge_target(points: &mut Vec<Vec2>, ring: &mut Vec<usize>, from: Vec2) -> Option<usize> {
    let count = ring.len();
    let mut nearest = f64::INFINITY;
    let mut hit_edge = None;
    for index in 0..count {
        let next = (index + 1) % count;
        let (a, b) = (points[ring[index]], points[ring[next]]);
        // Only an edge straddling the ray's height can be hit, and one lying
        // along it cannot be hit at a single place.
        if (a.y > from.y) == (b.y > from.y) {
            continue;
        }
        let along = (from.y - a.y) / (b.y - a.y);
        let x = a.x + (b.x - a.x) * along;
        if x >= from.x && x < nearest {
            nearest = x;
            hit_edge = Some((index, next));
        }
    }
    let (first, second) = hit_edge?;
    let crossing = Vec2::new(nearest, from.y);
    if points[ring[first]] == crossing {
        return Some(first);
    }
    if points[ring[second]] == crossing {
        return Some(second);
    }
    let index = points.len();
    points.push(crossing);
    ring.insert(first + 1, index);
    Some(first + 1)
}

/// Cuts corners off until nothing is left.
///
/// Each cut takes the convex corner with the smallest shape score, ties going
/// to the earlier ring position, whose triangle holds no other vertex. Corners
/// wait in a queue in that order. A corner whose triangle holds a vertex is
/// parked on that vertex, and comes back only when that vertex is cut or the
/// corner's own neighbours change, so no corner is re-tested while nothing
/// near it has changed.
fn clip_ears(points: &[Vec2], ring: Vec<usize>) -> Vec<[usize; 3]> {
    clip_ears_counted(points, ring).0
}

/// [`clip_ears`], also returning how many operations the containment tests
/// took: the k-d tree boxes they visited and the vertices they tested. The
/// count is what the tests hold to a small multiple of the ring.
fn clip_ears_counted(points: &[Vec2], ring: Vec<usize>) -> (Vec<[usize; 3]>, usize) {
    if ring.len() < 3 {
        return (Vec::new(), 0);
    }
    if ring.len() == 3 {
        return (vec![[ring[0], ring[1], ring[2]]], 0);
    }
    let mut clipper = Clipper::new(points, &ring);
    let out = clipper.run();
    (out, clipper.operations)
}

/// A corner waiting to be tested, in the order the clip takes them: lowest
/// score first, then earliest ring position.
#[derive(Clone, Copy)]
struct Candidate {
    score: f64,
    node: usize,
    version: u32,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other).is_eq()
    }
}

impl Eq for Candidate {}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        // Reversed, since a binary heap yields its largest element first.
        other
            .score
            .total_cmp(&self.score)
            .then_with(|| other.node.cmp(&self.node))
    }
}

/// Up to this many vertices share a leaf of the tree.
const LEAF_VERTICES: usize = 8;

/// The ring's vertices in a k-d tree. Each node holds the box of the vertices
/// under it and how many of them are still in the ring, so a candidate
/// triangle visits only the boxes it meets, and a box with none left is
/// skipped. A ring that is a thin curve, or one with dense and sparse parts,
/// costs what its neighbourhood costs, not what a fixed grid would.
struct Tree {
    nodes: Vec<TreeNode>,
    /// The ring positions, grouped so that each leaf's vertices are one run.
    order: Vec<usize>,
    /// The leaf that holds each ring position.
    leaf_of: Vec<usize>,
}

struct TreeNode {
    low: Vec2,
    high: Vec2,
    /// Vertices under this node still in the ring.
    alive: usize,
    /// `usize::MAX` for the root.
    parent: usize,
    /// For a split node, its two children.
    children: Option<(usize, usize)>,
    /// For a leaf, its run in `order`.
    run: (usize, usize),
}

impl Tree {
    /// The tree over the ring positions, which `at` gives their points.
    fn new(at: &[Vec2]) -> Self {
        let mut tree = Tree {
            nodes: Vec::new(),
            order: (0..at.len()).collect(),
            leaf_of: vec![0; at.len()],
        };
        tree.build(at, 0, at.len(), usize::MAX);
        tree
    }

    /// Builds the subtree over `order[start..end]`, returning its node.
    fn build(&mut self, at: &[Vec2], start: usize, end: usize, parent: usize) -> usize {
        let (low, high) = bounds(self.order[start..end].iter().map(|&node| at[node]));
        let index = self.nodes.len();
        self.nodes.push(TreeNode {
            low,
            high,
            alive: end - start,
            parent,
            children: None,
            run: (start, end),
        });
        if end - start > LEAF_VERTICES {
            // Split across the box's longer side, at the median.
            let across_x = high.x - low.x >= high.y - low.y;
            let middle = start + (end - start) / 2;
            self.order[start..end].select_nth_unstable_by(middle - start, |&a, &b| {
                if across_x {
                    at[a].x.total_cmp(&at[b].x)
                } else {
                    at[a].y.total_cmp(&at[b].y)
                }
            });
            let left = self.build(at, start, middle, index);
            let right = self.build(at, middle, end, index);
            self.nodes[index].children = Some((left, right));
        } else {
            for &node in &self.order[start..end] {
                self.leaf_of[node] = index;
            }
        }
        index
    }

    /// Takes `node` out of the counts on its way up to the root.
    fn remove(&mut self, node: usize) {
        let mut at = self.leaf_of[node];
        loop {
            self.nodes[at].alive -= 1;
            match self.nodes[at].parent {
                usize::MAX => break,
                parent => at = parent,
            }
        }
    }

    /// Appends to `near` the live vertices of the leaves that the triangle
    /// `corners` meets, and adds to `visits` the boxes looked at.
    fn collect(
        &self,
        index: usize,
        corners: [Vec2; 3],
        alive: &[bool],
        near: &mut Vec<usize>,
        visits: &mut usize,
    ) {
        let node = &self.nodes[index];
        *visits += 1;
        if node.alive == 0 || !box_meets_triangle(node.low, node.high, corners) {
            return;
        }
        match node.children {
            Some((left, right)) => {
                self.collect(left, corners, alive, near, visits);
                self.collect(right, corners, alive, near, visits);
            }
            None => near.extend(
                self.order[node.run.0..node.run.1]
                    .iter()
                    .copied()
                    .filter(|&other| alive[other]),
            ),
        }
    }
}

/// Whether the box `low..high` and the convex triangle `corners`, which is
/// counter-clockwise, share a point. Exact for a convex pair, which is tested
/// on the box's axes and on the triangle's edges.
fn box_meets_triangle(low: Vec2, high: Vec2, corners: [Vec2; 3]) -> bool {
    let (triangle_low, triangle_high) = bounds(corners.iter().copied());
    if triangle_high.x < low.x
        || triangle_low.x > high.x
        || triangle_high.y < low.y
        || triangle_low.y > high.y
    {
        return false;
    }
    let box_corners = [
        low,
        Vec2::new(high.x, low.y),
        high,
        Vec2::new(low.x, high.y),
    ];
    // Each edge keeps the triangle on its left. The pair is separated when
    // every box corner lies strictly to the right of some edge.
    (0..3).all(|index| {
        let (from, to) = (corners[index], corners[(index + 1) % 3]);
        box_corners
            .iter()
            .any(|&corner| (to - from).cross(corner - from) >= 0.0)
    })
}

/// The ring being clipped. Its nodes are the ring's positions as given, so a
/// tie in the queue falls to the ring's own order, and the output names the
/// points the nodes came from.
struct Clipper {
    at: Vec<Vec2>,
    id: Vec<usize>,
    prev: Vec<usize>,
    next: Vec<usize>,
    alive: Vec<bool>,
    /// Bumped when a node's neighbours change, which makes anything queued or
    /// parked for its old corner stale.
    version: Vec<u32>,
    /// For each node, the corners whose triangle holds it, with the version
    /// each was parked at.
    parked: Vec<Vec<(usize, u32)>>,
    queue: std::collections::BinaryHeap<Candidate>,
    tree: Tree,
    scale: [f64; 2],
    remaining: usize,
    /// Operations spent on containment: boxes visited and vertices tested.
    operations: usize,
}

impl Clipper {
    fn new(points: &[Vec2], ring: &[usize]) -> Self {
        let at: Vec<Vec2> = ring.iter().map(|&index| points[index]).collect();
        let count = at.len();
        let (low, high) = bounds(at.iter().copied());
        // The shape score is normalised by the ring's extent as it was given.
        // A fixed scale is what keeps the queue in order as the ring shrinks.
        let scale = [
            (high.x - low.x).max(f64::MIN_POSITIVE),
            (high.y - low.y).max(f64::MIN_POSITIVE),
        ];
        Clipper {
            tree: Tree::new(&at),
            id: ring.to_vec(),
            prev: (0..count).map(|node| (node + count - 1) % count).collect(),
            next: (0..count).map(|node| (node + 1) % count).collect(),
            alive: vec![true; count],
            version: vec![0; count],
            parked: vec![Vec::new(); count],
            queue: std::collections::BinaryHeap::new(),
            scale,
            remaining: count,
            operations: 0,
            at,
        }
    }

    fn run(&mut self) -> Vec<[usize; 3]> {
        let mut out = Vec::with_capacity(self.remaining.saturating_sub(2));
        for node in 0..self.at.len() {
            self.enqueue(node);
        }
        while self.remaining > 3 {
            let Some(candidate) = self.queue.pop() else {
                // No ear anywhere: the ring crosses itself, so there is
                // nothing to fill.
                return Vec::new();
            };
            let node = candidate.node;
            if !self.alive[node] || candidate.version != self.version[node] {
                continue;
            }
            match self.blocker(node) {
                None => self.cut(node, &mut out),
                Some(by) => self.parked[by].push((node, self.version[node])),
            }
        }
        let rest: Vec<usize> = (0..self.at.len())
            .filter(|&node| self.alive[node])
            .collect();
        out.push([self.id[rest[0]], self.id[rest[1]], self.id[rest[2]]]);
        out
    }

    /// Queues `node` if its corner is convex; a reflex corner is never an ear.
    fn enqueue(&mut self, node: usize) {
        let corners = self.corners(node);
        if convex_corner(corners) {
            let score = ear_score(corners, self.scale);
            self.queue.push(Candidate {
                score,
                node,
                version: self.version[node],
            });
        }
    }

    /// The corner at `node`: its previous vertex, itself, and its next.
    fn corners(&self, node: usize) -> [Vec2; 3] {
        [
            self.at[self.prev[node]],
            self.at[node],
            self.at[self.next[node]],
        ]
    }

    /// A live vertex inside the triangle that cutting `node` would make, or
    /// `None` when there is none, which makes `node` an ear.
    fn blocker(&mut self, node: usize) -> Option<usize> {
        let (before, after) = (self.prev[node], self.next[node]);
        let corners = self.corners(node);
        let mut near = Vec::new();
        let mut visits = 0;
        self.tree.collect(0, corners, &self.alive, &mut near, &mut visits);
        self.operations += visits;
        for other in near {
            if other == before || other == node || other == after {
                continue;
            }
            let point = self.at[other];
            if corners.contains(&point) {
                continue;
            }
            self.operations += 1;
            if inside(corners[0], corners[1], corners[2], point) {
                return Some(other);
            }
        }
        None
    }

    fn cut(&mut self, node: usize, out: &mut Vec<[usize; 3]>) {
        let (before, after) = (self.prev[node], self.next[node]);
        out.push([self.id[before], self.id[node], self.id[after]]);
        self.alive[node] = false;
        self.tree.remove(node);
        self.remaining -= 1;
        self.next[before] = after;
        self.prev[after] = before;
        // Only the two neighbours changed shape, so only they are re-queued.
        for corner in [before, after] {
            self.version[corner] += 1;
            self.enqueue(corner);
        }
        // The corners parked on this vertex may be ears now.
        for (corner, version) in std::mem::take(&mut self.parked[node]) {
            if self.alive[corner] && self.version[corner] == version {
                self.enqueue(corner);
            }
        }
    }
}

/// The corners of the box holding `points`, or the origin for none.
fn bounds(mut points: impl Iterator<Item = Vec2>) -> (Vec2, Vec2) {
    let Some(first) = points.next() else {
        return (Vec2::new(0.0, 0.0), Vec2::new(0.0, 0.0));
    };
    points.fold((first, first), |(low, high), point| {
        (
            Vec2::new(low.x.min(point.x), low.y.min(point.y)),
            Vec2::new(high.x.max(point.x), high.y.max(point.y)),
        )
    })
}

/// How far a corner is from equilateral in the ring's own scale: its longest
/// side, squared. Smaller is the preferred ear.
fn ear_score(corners: [Vec2; 3], scale: [f64; 2]) -> f64 {
    (0..3)
        .map(|index| {
            let next = (index + 1) % 3;
            let dx = (corners[next].x - corners[index].x) / scale[0];
            let dy = (corners[next].y - corners[index].y) / scale[1];
            dx * dx + dy * dy
        })
        .fold(0.0, f64::max)
}

fn convex_corner([a, b, c]: [Vec2; 3]) -> bool {
    (b - a).cross(c - b) > 0.0
}

/// Whether a point is within a triangle, edges included.
fn inside(a: Vec2, b: Vec2, c: Vec2, point: Vec2) -> bool {
    let side = |p: Vec2, q: Vec2| (q - p).cross(point - p);
    side(a, b) >= 0.0 && side(b, c) >= 0.0 && side(c, a) >= 0.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn area(points: &[[f64; 2]], triangles: &[[usize; 3]]) -> f64 {
        triangles
            .iter()
            .map(|triangle| {
                let a = Vec2::from(points[triangle[0]]);
                let b = Vec2::from(points[triangle[1]]);
                let c = Vec2::from(points[triangle[2]]);
                (b - a).cross(c - a).abs() * 0.5
            })
            .sum()
    }

    fn square(size: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [size, 0.0], [size, size], [0.0, size]]
    }

    fn circle_ring(count: usize, radius: f64, centre: [f64; 2]) -> Vec<[f64; 2]> {
        (0..count)
            .map(|index| {
                let angle = std::f64::consts::TAU * index as f64 / count as f64;
                [
                    centre[0] + radius * angle.cos(),
                    centre[1] + radius * angle.sin(),
                ]
            })
            .collect()
    }

    /// Two large rings are checked against each other in about their own
    /// size: the operation counter holds the segment pairs tested to a small
    /// multiple of the segments, where the all-pairs check tests their product.
    #[test]
    fn large_rings_are_checked_in_about_their_own_size() {
        let count = 20_000;
        let outer = circle_ring(count, 100.0, [0.0, 0.0]);
        // A hole that nearly touches the outer ring everywhere, so that many
        // segments are close, but does not cross it.
        let near = circle_ring(count, 99.9, [0.0, 0.0]);
        let (crossing, tested) = any_segment_pair(&outer, &near, segments_properly_cross);
        assert!(!crossing, "concentric rings do not cross");
        assert!(
            tested < 20 * 2 * count,
            "{tested} segment pairs tested for {count} segments a side"
        );
        // And a ring that does cross is found: the same circle shifted by half
        // a unit meets the outer one at two places.
        let crossing_ring = circle_ring(count, 100.0, [0.5, 0.0]);
        assert!(ring_boundaries_properly_cross(&outer, &crossing_ring));
    }

    /// A star whose vertices alternate between two radii, so half of its
    /// corners are reflex and each cut has to look inside its neighbours'
    /// triangles.
    fn star_ring(count: usize) -> Vec<[f64; 2]> {
        (0..count)
            .map(|index| {
                let angle = std::f64::consts::TAU * index as f64 / count as f64;
                let radius = if index % 2 == 0 { 100.0 } else { 60.0 };
                [radius * angle.cos(), radius * angle.sin()]
            })
            .collect()
    }

    /// Ear clipping does a bounded amount of containment work per vertex,
    /// rather than the whole ring for every cut: the counter shows the tests per
    /// vertex do not grow from 5000 to 20000 vertices, on a convex ring and on
    /// one with half its corners reflex, and the triangles still tile the ring.
    /// Quadratic clipping would grow that count by four times.
    #[test]
    fn ear_clipping_tests_a_bounded_amount_per_vertex() {
        let count = 20_000;
        let rings: [fn(usize) -> Vec<[f64; 2]>; 2] = [
            |n| circle_ring(n, 100.0, [0.0, 0.0]),
            star_ring,
        ];
        for ring_of in rings {
            let per_vertex = |n: usize| {
                let ring = ring_of(n);
                let points: Vec<Vec2> = ring.iter().copied().map(Vec2::from).collect();
                let (triangles, tested) = clip_ears_counted(&points, (0..n).collect());
                assert_eq!(triangles.len(), n - 2, "every cut is an ear");
                (ring, triangles, tested as f64 / n as f64)
            };
            let (_, _, small) = per_vertex(count / 4);
            let (ring, triangles, large) = per_vertex(count);
            assert!(large < 64.0, "{large} tests per vertex at {count} vertices");
            assert!(
                large < 1.5 * small,
                "{small} tests per vertex at {} vertices, {large} at {count}",
                count / 4
            );
            let outline = 0.5
                * (0..count)
                    .map(|index| {
                        let (a, b) = (ring[index], ring[(index + 1) % count]);
                        a[0] * b[1] - b[0] * a[1]
                    })
                    .sum::<f64>()
                    .abs();
            let filled = area(&ring, &triangles);
            assert!(
                (filled - outline).abs() <= 1e-9 * outline,
                "the triangles cover {filled} of {outline}"
            );
        }
    }

    #[test]
    fn a_square_becomes_two_triangles_covering_it() {
        let (points, triangles) = polygon(&square(10.0), &[]);
        assert_eq!(triangles.len(), 2);
        assert!((area(&points, &triangles) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn equal_scores_keep_the_first_valid_ear() {
        let points: Vec<Vec2> = square(10.0).into_iter().map(Vec2::from).collect();
        assert_eq!(
            clip_ears(&points, vec![0, 1, 2, 3]),
            vec![[3, 0, 1], [1, 2, 3]]
        );
        // Check the complete output, including the final triangle/quad scan.
        let corners = square(10.0);
        let points: Vec<Vec2> = (0..4)
            .flat_map(|side| {
                let a = corners[side];
                let b = corners[(side + 1) % 4];
                (0..5).map(move |i| {
                    Vec2::from([
                        a[0] + (b[0] - a[0]) * i as f64 / 5.0,
                        a[1] + (b[1] - a[1]) * i as f64 / 5.0,
                    ])
                })
            })
            .collect();
        assert_eq!(
            clip_ears(&points, (0..20).collect()),
            [
                [19, 0, 1],
                [4, 5, 6],
                [9, 10, 11],
                [14, 15, 16],
                [19, 1, 2],
                [3, 4, 6],
                [8, 9, 11],
                [13, 14, 16],
                [3, 6, 7],
                [8, 11, 12],
                [13, 16, 17],
                [18, 19, 2],
                [18, 2, 3],
                [3, 7, 8],
                [8, 12, 13],
                [13, 17, 18],
                [18, 3, 8],
                [8, 13, 18],
            ]
        );
    }

    #[test]
    fn winding_does_not_matter() {
        let mut backwards = square(10.0);
        backwards.reverse();
        let (points, triangles) = polygon(&backwards, &[]);
        assert!((area(&points, &triangles) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_ring_closed_by_repeating_its_first_point_is_not_counted_twice() {
        let mut closed = square(10.0);
        closed.push(closed[0]);
        let (points, triangles) = polygon(&closed, &[]);
        assert_eq!(triangles.len(), 2, "a repeated point is not a vertex");
        assert!((area(&points, &triangles) - 100.0).abs() < 1e-9);
    }

    #[test]
    fn a_concave_polygon_is_filled_without_leaving_its_outline() {
        // An L, whose reflex corner is not an ear and must not be cut.
        let shape = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        let (points, triangles) = polygon(&shape, &[]);
        assert_eq!(triangles.len(), 4, "six vertices, four triangles");
        assert!((area(&points, &triangles) - 64.0).abs() < 1e-9);
    }

    #[test]
    fn a_hole_is_left_empty() {
        let hole = vec![[3.0, 3.0], [7.0, 3.0], [7.0, 7.0], [3.0, 7.0]];
        let (points, triangles) = polygon(&square(10.0), &[hole]);
        assert!(!triangles.is_empty());
        // A hundred less the sixteen the hole takes out.
        assert!(
            (area(&points, &triangles) - 84.0).abs() < 1e-9,
            "{}",
            area(&points, &triangles)
        );
    }

    #[test]
    fn two_holes_are_both_left_empty() {
        let holes = vec![
            vec![[1.0, 1.0], [3.0, 1.0], [3.0, 3.0], [1.0, 3.0]],
            vec![[6.0, 6.0], [9.0, 6.0], [9.0, 9.0], [6.0, 9.0]],
        ];
        let (points, triangles) = polygon(&square(10.0), &holes);
        assert!((area(&points, &triangles) - (100.0 - 4.0 - 9.0)).abs() < 1e-9);
    }

    #[test]
    fn two_aligned_holes_fit_inside_a_narrow_concave_arm() {
        let outer = vec![
            [0.0, 0.0],
            [12.0, 0.0],
            [12.0, 8.0],
            [11.0, 8.0],
            [11.0, 2.0],
            [2.0, 2.0],
            [1.8, 2.1],
            [1.8, 12.0],
            [0.0, 12.0],
        ];
        let circle = |centre: [f64; 2]| {
            (0..24)
                .map(|step| {
                    let angle = std::f64::consts::TAU * step as f64 / 24.0;
                    [centre[0] + 0.08 * angle.cos(), centre[1] + 0.08 * angle.sin()]
                })
                .collect::<Vec<_>>()
        };
        let holes = vec![circle([1.68, 6.0]), circle([1.68, 9.0])];
        let expected = signed_area_arrays(&outer).abs()
            - holes
                .iter()
                .map(|hole| signed_area_arrays(hole).abs())
                .sum::<f64>();

        let (points, triangles) = polygon(&outer, &holes);

        assert!(!triangles.is_empty());
        assert!((area(&points, &triangles) - expected).abs() < 1e-9);
    }

    #[test]
    fn every_triangle_stays_inside_the_polygon() {
        // The property area alone would not catch: a triangulation can have
        // the right total and still put a triangle outside and another twice
        // over.
        let shape = vec![
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 4.0],
            [4.0, 4.0],
            [4.0, 10.0],
            [0.0, 10.0],
        ];
        let (points, triangles) = polygon(&shape, &[]);
        for triangle in &triangles {
            let centre = (Vec2::from(points[triangle[0]])
                + Vec2::from(points[triangle[1]])
                + Vec2::from(points[triangle[2]]))
                / 3.0;
            let inside_l = (centre.x <= 10.0 && centre.y <= 4.0)
                || (centre.x <= 4.0 && centre.y <= 10.0);
            assert!(inside_l && centre.x >= 0.0 && centre.y >= 0.0, "{centre:?}");
        }
    }

    #[test]
    fn a_self_crossing_ring_terminates_rather_than_spinning() {
        // A bowtie has no inside, so no triangulation of it is right. What
        // matters is that ear clipping stops looking rather than searching a
        // ring it can never reduce — the loop counts its failures for this.
        let bowtie = vec![[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        let (points, triangles) = polygon(&bowtie, &[]);
        for triangle in &triangles {
            let a = Vec2::from(points[triangle[0]]);
            let b = Vec2::from(points[triangle[1]]);
            let c = Vec2::from(points[triangle[2]]);
            assert!((b - a).cross(c - a).abs() > 0.0, "a collapsed triangle");
        }
    }

    #[test]
    fn too_few_points_is_no_polygon() {
        assert_eq!(polygon(&[], &[]).1.len(), 0);
        assert_eq!(polygon(&[[0.0, 0.0], [1.0, 0.0]], &[]).1.len(), 0);
    }

    #[test]
    fn a_polygon_at_survey_coordinates_still_covers_itself() {
        let origin = [512_345.678, 4_512_345.678];
        let shifted: Vec<[f64; 2]> = square(10.0)
            .iter()
            .map(|p| [origin[0] + p[0], origin[1] + p[1]])
            .collect();
        let (points, triangles) = polygon(&shifted, &[]);
        assert!((area(&points, &triangles) - 100.0).abs() < 1e-6);
    }

    #[test]
    fn a_many_sided_ring_is_fully_triangulated() {
        // A circle's worth of vertices, which is what a curved face's
        // boundary comes in as.
        let ring: Vec<[f64; 2]> = (0..64)
            .map(|step| {
                let angle = std::f64::consts::TAU * step as f64 / 64.0;
                [10.0 * angle.cos(), 10.0 * angle.sin()]
            })
            .collect();
        let (points, triangles) = polygon(&ring, &[]);
        assert_eq!(triangles.len(), 62, "n − 2 triangles");
        let expected = 0.5 * 64.0 * 100.0 * (std::f64::consts::TAU / 64.0).sin();
        assert!((area(&points, &triangles) - expected).abs() < 1e-6);
    }

    #[test]
    fn the_grid_simplicity_check_finds_repeats_and_crossings_as_the_pairs_did() {
        let square = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        assert!(simple(&square, 0.0));
        // Vertex 2 repeats vertex 5, which is not next to it in the ring.
        let repeated = [[0.0, 0.0], [10.0, 0.0], [5.0, 5.0], [10.0, 10.0], [0.0, 10.0], [5.0, 5.0]];
        assert!(!simple(&repeated, 0.0));
        // A bow-tie: its two opposite edges cross at (5, 5).
        let bow_tie = [[0.0, 0.0], [10.0, 10.0], [10.0, 0.0], [0.0, 10.0]];
        assert!(!simple(&bow_tie, 0.0));
    }

    #[test]
    fn the_simplicity_tolerance_is_a_distance_whatever_the_edge_lengths() {
        // A strip 0.1 long and seven tolerances thin, its ends a hair off
        // square: four corners, though every edge is shorter than a unit.
        let thin = [[0.0, 0.0], [0.1, 0.0], [0.1 - 1.0e-9, 7.0e-6], [1.0e-9, 7.0e-6]];
        assert!(simple(&thin, 1.0e-6));
        // The edge back from (0.1, 0) lies along the one that came to it,
        // half a tolerance off its line.
        let fold = [[0.0, 0.0], [0.1, 0.0], [0.05, 5.0e-7]];
        assert!(!simple(&fold, 1.0e-6));
        // A vertex three tolerances off the short slanted edge it faces does
        // not touch it; half a tolerance off, it does.
        let notch = |gap: f64| {
            let away = gap / 2.0_f64.sqrt();
            [[0.2, 0.0], [0.0, 0.2], [0.0, 0.4], [0.1 + away, 0.1 + away], [0.4, 0.0]]
        };
        assert!(simple(&notch(3.0e-6), 1.0e-6));
        assert!(!simple(&notch(5.0e-7), 1.0e-6));
    }

    #[test]
    fn a_twenty_thousand_vertex_ring_fills_to_its_own_area() {
        let count = 20_000;
        let ring: Vec<[f64; 2]> = (0..count)
            .map(|i| {
                let angle = std::f64::consts::TAU * i as f64 / count as f64;
                [1000.0 * angle.cos(), 1000.0 * angle.sin()]
            })
            .collect();
        let (points, triangles) = rings(std::slice::from_ref(&ring));
        assert_eq!(triangles.len(), count - 2, "n − 2 triangles");
        let expected: f64 = (0..count)
            .map(|i| {
                let (a, b) = (ring[i], ring[(i + 1) % count]);
                0.5 * (a[0] * b[1] - b[0] * a[1])
            })
            .sum::<f64>()
            .abs();
        let filled = area(&points, &triangles);
        assert!((filled - expected).abs() <= 1e-9 * expected, "{filled} vs {expected}");
    }
}
