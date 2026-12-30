//! Difference of a simple polygon and a union of simple polygons.

use std::collections::{HashMap, HashSet};

use super::arrangement::{split_tagged_at_crossings, TaggedLine};
use super::{
    contains, inset_polygon_per_edge, segment_lies_on, signed_area, Curve, InsetError, Line,
    Polyline, PolylineVertex, SegmentCoverage, Tolerance, Vec2,
};

/// Subtracts the union of `cuts` from `outer`, all simple straight-edged rings.
/// Returns every boundary loop, with the remaining region on its left: outer
/// loops counter-clockwise and islands clockwise. An empty result is complete
/// coverage. Inputs use the same ring errors as inset. Touching result walks
/// split into simple rings; remnants below tolerance vanish.
///
/// Crossings split the source edges. Each fragment is kept only when the
/// difference has different membership on its two sides; coincident cut edges
/// therefore belong to their union, never to overlapping independent holes.
pub fn subtract_polygon_union(
    outer: &[[f64; 2]],
    cuts: &[Vec<[f64; 2]>],
    tolerance: Tolerance,
) -> Result<Vec<Vec<[f64; 2]>>, InsetError> {
    let origin = outer
        .first()
        .copied()
        .ok_or(InsetError::TooFewVertices { count: 0 })?;
    let origin = Vec2::from(origin);
    let mut rings = Vec::new();
    let mut low = origin;
    let mut high = origin;
    for raw in std::iter::once(outer).chain(cuts.iter().map(Vec::as_slice)) {
        inset_polygon_per_edge(raw, &vec![0.0; raw.len()], tolerance)?;
        let mut ring = raw.to_vec();
        if signed_area(&ring) < 0.0 {
            ring.reverse();
        }
        for (index, point) in ring.iter_mut().enumerate() {
            let local = Vec2::from(*point) - origin;
            if !local.x.is_finite() || !local.y.is_finite() {
                return Err(InsetError::NonFiniteVertex { index });
            }
            low.x = low.x.min(point[0]);
            low.y = low.y.min(point[1]);
            high.x = high.x.max(point[0]);
            high.y = high.y.max(point[1]);
            *point = local.to_array();
        }
        rings.push(ring);
    }
    // Every span and dot/cross product is bounded by the drawing's diagonal
    // squared. Refuse an unrepresentable span before the intersection algebra.
    if !(high - low).length_squared().is_finite() {
        return Err(InsetError::Degenerate);
    }
    let curves: Vec<_> = rings
        .iter()
        .map(|ring| {
            Curve::Polyline(Polyline {
                vertices: ring.iter().copied().map(PolylineVertex::straight).collect(),
                closed: true,
            })
        })
        .collect();
    let segments: Vec<_> = rings
        .iter()
        .enumerate()
        .flat_map(|(tag, ring)| {
            ring.iter()
                .zip(ring.iter().cycle().skip(1))
                .map(move |(a, b)| TaggedLine {
                    line: Line { start: *a, end: *b },
                    tag,
                })
        })
        .collect();
    // The reused segment intersection treats a squared length at or below
    // EPSILON as degenerate. Refuse that input rather than miss its crossings.
    if let Some(index) = segments.iter().position(|segment| {
        (Vec2::from(segment.line.end) - Vec2::from(segment.line.start)).length_squared()
            <= f64::EPSILON
    }) {
        return Err(InsetError::ZeroLengthEdge { index });
    }
    let tol = tolerance.linear();
    let mut points = Vec::<Vec2>::new();
    let mut edges = HashSet::new();
    for piece in split_tagged_at_crossings(&segments, tol) {
        let start = Vec2::from(piece.line.start);
        let end = Vec2::from(piece.line.end);
        let middle = start + (end - start) * 0.5;
        if !middle.x.is_finite() || !middle.y.is_finite() {
            return Err(InsetError::Degenerate);
        }
        let mut sides = Vec::with_capacity(rings.len());
        for (index, ring) in rings.iter().enumerate() {
            let on_edge = if index == piece.tag {
                Some(true)
            } else {
                ring.iter()
                    .zip(ring.iter().cycle().skip(1))
                    .find_map(|(a, b)| {
                        (segment_lies_on(piece.line.start, piece.line.end, *a, *b, tolerance)
                            == SegmentCoverage::Covered)
                            .then(|| (Vec2::from(*b) - Vec2::from(*a)).dot(end - start) > 0.0)
                    })
            };
            sides.push(match on_edge {
                Some(left) => [left, !left],
                None => {
                    let inside = contains(
                        std::slice::from_ref(&curves[index]),
                        middle.to_array(),
                        tolerance,
                    );
                    [inside, inside]
                }
            });
        }
        let left = sides[0][0] && !sides[1..].iter().any(|side| side[0]);
        let right = sides[0][1] && !sides[1..].iter().any(|side| side[1]);
        if left == right {
            continue;
        }
        let from = weld(&mut points, if left { start } else { end }, tol);
        let to = weld(&mut points, if left { end } else { start }, tol);
        if from == to || edges.remove(&(to, from)) {
            continue;
        }
        edges.insert((from, to));
    }
    let mut outgoing = vec![Vec::new(); points.len()];
    let mut ordered: Vec<_> = edges.iter().copied().collect();
    ordered.sort_unstable();
    for &(from, to) in &ordered {
        outgoing[from].push(to);
    }
    let mut result = Vec::new();
    for first in ordered {
        if !edges.contains(&first) {
            continue;
        }
        let mut walk = Vec::new();
        let mut edge = first;
        loop {
            if !edges.remove(&edge) {
                return Err(InsetError::SelfIntersecting);
            }
            walk.push(edge.0);
            let back = (points[edge.0] - points[edge.1]).angle();
            let next = outgoing[edge.1]
                .iter()
                .copied()
                .min_by(|a, b| {
                    let turn = |to: usize| {
                        (back - (points[to] - points[edge.1]).angle())
                            .rem_euclid(std::f64::consts::TAU)
                    };
                    turn(*a).total_cmp(&turn(*b))
                })
                .ok_or(InsetError::SelfIntersecting)?;
            edge = (edge.1, next);
            if edge == first {
                break;
            }
        }
        // A boundary may visit a touching vertex more than once. Each closed
        // portion at that vertex is its own simple ring, with no duplicated edge.
        let mut walks = vec![walk];
        while let Some(walk) = walks.pop() {
            let mut visited = HashMap::new();
            let repeated = walk.iter().enumerate().find_map(|(index, vertex)| {
                visited.insert(*vertex, index).map(|before| (before, index))
            });
            if let Some((before, index)) = repeated {
                walks.push(walk[before..index].to_vec());
                walks.push(
                    walk[index..].iter().chain(walk[..before].iter()).copied().collect(),
                );
                continue;
            }
            let mut ring: Vec<_> = walk
                .into_iter()
                .map(|vertex| points[vertex].to_array())
                .collect();
            // Remove only split points lying between their neighbours.
            loop {
                let count = ring.len();
                if count < 3 {
                    break;
                }
                let redundant = (0..count).find(|&index| {
                    segment_lies_on(
                        ring[index],
                        ring[index],
                        ring[(index + count - 1) % count],
                        ring[(index + 1) % count],
                        tolerance,
                    ) == SegmentCoverage::Covered
                });
                match redundant {
                    Some(index) => {
                        ring.remove(index);
                    }
                    None => break,
                }
            }
            if ring.len() < 3 {
                continue;
            }
            match inset_polygon_per_edge(&ring, &vec![0.0; ring.len()], tolerance) {
                Ok(_) => {}
                Err(
                    InsetError::Degenerate
                    | InsetError::Collapsed
                    | InsetError::ZeroLengthEdge { .. },
                ) => continue,
                Err(error) => return Err(error),
            }
            let mut world = Vec::with_capacity(ring.len());
            for (index, point) in ring.into_iter().enumerate() {
                let point = Vec2::from(point) + origin;
                if !point.x.is_finite() || !point.y.is_finite() {
                    return Err(InsetError::NonFiniteVertex { index });
                }
                world.push(point.to_array());
            }
            result.push(world);
        }
    }
    Ok(result)
}

fn weld(points: &mut Vec<Vec2>, point: Vec2, tolerance: f64) -> usize {
    if let Some(index) = points
        .iter()
        .position(|other| other.distance(point) <= tolerance)
    {
        index
    } else {
        let index = points.len();
        points.push(point);
        index
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn difference_keeps_an_island_and_unites_overlapping_cuts() {
        let outer = rect(0.45, 0.45, 5.55, 3.55);
        let cuts = [rect(1.7, 1.2, 3.3, 2.8), rect(2.2, 1.2, 3.8, 2.8)];
        let rings = subtract_polygon_union(&outer, &cuts, Tolerance::new(1e-9)).unwrap();
        assert_eq!(rings.len(), 2);
        // Outer area = 5.1*3.1 = 15.81; union hole = 2.1*1.6 = 3.36.
        assert!((rings.iter().map(|ring| signed_area(ring)).sum::<f64>() - 12.45).abs() < 1e-9);
        assert!(rings
            .iter()
            .any(|ring| (signed_area(ring) + 3.36).abs() < 1e-9));
        for ring in rings {
            assert_eq!(ring.len(), 4, "union has no interior or duplicate edges");
        }
    }

    #[test]
    fn cuts_can_reach_the_edge_split_the_region_or_cover_it() {
        let outer = rect(0.45, 0.45, 5.55, 3.55);
        let tol = Tolerance::new(1e-9);
        let notch = subtract_polygon_union(&outer, &[rect(-0.8, 1.2, 0.8, 2.8)], tol).unwrap();
        assert_eq!(notch.len(), 1);
        assert_eq!(notch[0].len(), 8);
        // Removed overlap is (.8-.45)*(2.8-1.2) = .56 m².
        assert!((signed_area(&notch[0]) - 15.25).abs() < 1e-9);
        let split = subtract_polygon_union(&outer, &[rect(2.2, 0.0, 3.8, 4.0)], tol).unwrap();
        assert_eq!(split.len(), 2);
        // Two strips, each (2.2-.45)*3.1 = 5.425 m².
        assert!(split
            .iter()
            .all(|ring| (signed_area(ring) - 5.425).abs() < 1e-9));
        assert!(
            subtract_polygon_union(&outer, &[rect(0.0, 0.0, 6.0, 4.0)], tol)
                .unwrap()
                .is_empty()
        );
        let outside = subtract_polygon_union(&outer, &[rect(7.0, 1.0, 8.0, 2.0)], tol).unwrap();
        assert_eq!(outside.len(), 1);
        assert!((signed_area(&outside[0]) - 15.81).abs() < 1e-9);
    }

    #[test]
    fn difference_uses_straight_source_edges_and_refuses_degenerate_input() {
        let outer = rect(0.0, 0.0, 6.0, 4.0);
        let diamond = vec![[3.0, 1.0], [4.0, 2.0], [3.0, 3.0], [2.0, 2.0]];
        let tol = Tolerance::new(1e-9);
        let rings = subtract_polygon_union(&outer, &[diamond], tol).unwrap();
        // Diamond diagonals are 2 and 2, area = 2*2/2 = 2; 24-2 = 22.
        assert!((rings.iter().map(|ring| signed_area(ring)).sum::<f64>() - 22.0).abs() < 1e-9);
        assert!(subtract_polygon_union(&outer, &[rect(1.0, 1.0, 1.0, 2.0)], tol).is_err());
        let mut invalid = outer.clone();
        invalid[0][0] = f64::NAN;
        assert!(subtract_polygon_union(&invalid, &[], tol).is_err());
    }

    #[test]
    fn tangent_and_shared_edge_cuts_leave_simple_rings() {
        let outer = rect(0.0, 0.0, 6.0, 4.0);
        let tol = Tolerance::new(1e-9);
        let diamond = vec![[2.0, 0.0], [3.0, 1.0], [2.0, 2.0], [1.0, 1.0]];
        let rings = subtract_polygon_union(&outer, &[diamond], tol).unwrap();
        assert_eq!(rings.len(), 2);
        // The tangent diamond has diagonals 2 and 2: 24 - 2*2/2 = 22.
        assert!((rings.iter().map(|ring| signed_area(ring)).sum::<f64>() - 22.0).abs() < 1e-9);
        for ring in &rings {
            assert!(inset_polygon_per_edge(ring, &vec![0.0; ring.len()], tol).is_ok());
        }
        let rings = subtract_polygon_union(&outer, &[rect(0.0, 1.0, 2.0, 3.0)], tol).unwrap();
        assert_eq!(rings.len(), 1);
        // A shared edge opens a 2*2 notch: 24 - 4 = 20.
        assert!((signed_area(&rings[0]) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn shared_vertex_and_pinched_results_split_at_the_touch() {
        let tol = Tolerance::new(1e-9);
        let rings = subtract_polygon_union(
            &rect(0.0, 0.0, 6.0, 4.0),
            &[rect(1.0, 1.0, 2.0, 2.0), rect(2.0, 2.0, 3.0, 3.0)], tol,
        ).unwrap();
        assert_eq!(rings.len(), 3);
        // Two unit square holes share only a vertex: 24 - 1 - 1 = 22.
        assert!((rings.iter().map(|ring| signed_area(ring)).sum::<f64>() - 22.0).abs() < 1e-9);
        let diamond = vec![[0.0, 2.0], [2.0, 0.0], [4.0, 2.0], [2.0, 4.0]];
        let rings = subtract_polygon_union(&rect(0.0, 0.0, 4.0, 4.0), &[diamond], tol).unwrap();
        assert_eq!(rings.len(), 4);
        // Each corner is a right triangle with legs 2: 2*2/2 = 2.
        for ring in rings {
            assert_eq!(ring.len(), 3);
            assert!((signed_area(&ring) - 2.0).abs() < 1e-9);
            assert!(inset_polygon_per_edge(&ring, &vec![0.0; ring.len()], tol).is_ok());
        }
    }

    #[test]
    fn a_remaining_sliver_below_tolerance_vanishes() {
        let tolerance = 1e-6;
        // The strip is tolerance/2 wide, below the structural one-micron tolerance.
        let rings = subtract_polygon_union(
            &rect(0.0, 0.0, 6.0, 4.0),
            &[rect(0.0, 0.0, 6.0 - tolerance / 2.0, 4.0)],
            Tolerance::new(tolerance),
        ).unwrap();
        assert!(rings.is_empty());
    }
}
