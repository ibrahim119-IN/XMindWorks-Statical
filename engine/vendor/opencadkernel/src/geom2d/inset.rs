//! Insetting a simple polygon by a distance per edge.
//!
//! A slab boundary is drawn on beam centrelines. Where a beam is dropped its
//! edge carries a solid band of fixed width; where a beam is hidden the hollow
//! zone reaches the edge. Both are one question: move each edge of the ring
//! inward by its own distance and report the ring that is left.
//!
//! # How
//!
//! Each edge moves along its inward normal, and each new vertex is where the
//! moved lines of the two edges around an input vertex meet. An edge whose
//! moved segment runs backwards has collapsed. The most reversed one is
//! dropped and the joins around it are recomputed, until nothing runs
//! backwards.
//!
//! Two edges that share an input vertex and run the same way (a collinear
//! split) do not meet at a point. They are joined by a step: a connector from
//! where the first move ends to where the second begins.
//!
//! # What is checked
//!
//! The input must be a simple ring. The result must enclose a region with the
//! input's orientation and must not cross itself; a result failing any of these
//! is an error. Collapses are resolved greedily rather than by a full straight
//! skeleton, so configurations with many interacting collapses are the ones to
//! check by hand. A corner where two moved lines meet farther from their vertex
//! than the longer of its edges is reported as [`InsetError::UnsupportedJoin`]
//! rather than guessed.

use super::arrangement::signed_area;
use super::triangulate::simple;
use super::vec::Vec2;
use super::Tolerance;

/// Why a ring could not be inset. Each variant names the defect, so a caller can
/// say what is wrong with the boundary instead of drawing nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InsetError {
    /// Fewer than three vertices, so there is no polygon.
    TooFewVertices {
        /// How many were given.
        count: usize,
    },
    /// `distances` must give one distance per edge, so one per vertex.
    DistanceCount {
        /// How many vertices were given.
        vertices: usize,
        /// How many distances were given.
        distances: usize,
    },
    /// A vertex, or the span from it to the next vertex, is not finite.
    NonFiniteVertex {
        /// Index of the vertex.
        index: usize,
    },
    /// The distance of an edge is NaN or infinite.
    NonFiniteDistance {
        /// Index of the edge.
        index: usize,
    },
    /// The distance of an edge is negative. An inset only moves inward.
    NegativeDistance {
        /// Index of the edge.
        index: usize,
    },
    /// Two consecutive vertices coincide within tolerance, so the edge starting
    /// at `index` has no direction.
    ZeroLengthEdge {
        /// Index of the edge.
        index: usize,
    },
    /// The input encloses no region within tolerance.
    Degenerate,
    /// The input crosses or touches itself, so it has no inside.
    SelfIntersecting,
    /// The inset vanishes: fewer than three edges survive, two survivors face each
    /// other across no width, or what remains encloses no region.
    Collapsed,
    /// Two surviving neighbours run the same way but were not adjacent in the
    /// input, or they meet too far outside both edges to form a corner. The inset
    /// is not defined there.
    UnsupportedJoin {
        /// Index of the later edge of the pair.
        edge: usize,
    },
    /// The inset turns the other way round, so an edge has passed through the
    /// region.
    OrientationFlip,
    /// The inset crosses itself.
    InsetSelfIntersecting,
}

impl std::fmt::Display for InsetError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::TooFewVertices { count } => {
                write!(f, "an inset needs at least three vertices, got {count}")
            }
            Self::DistanceCount {
                vertices,
                distances,
            } => write!(
                f,
                "an inset needs one distance per edge: {vertices} edges, {distances} distances"
            ),
            Self::NonFiniteVertex { index } => {
                write!(f, "vertex {index} or the span after it is not finite")
            }
            Self::NonFiniteDistance { index } => {
                write!(f, "the distance of edge {index} is not a finite number")
            }
            Self::NegativeDistance { index } => write!(
                f,
                "the distance of edge {index} is negative; an inset moves inward only"
            ),
            Self::ZeroLengthEdge { index } => {
                write!(f, "edge {index} has no length, so it has no direction")
            }
            Self::Degenerate => write!(f, "the boundary encloses no region"),
            Self::SelfIntersecting => write!(f, "the boundary crosses or touches itself"),
            Self::Collapsed => write!(f, "the inset collapses: nothing is left inside"),
            Self::UnsupportedJoin { edge } => write!(
                f,
                "the inset at edge {edge} is not defined: its neighbours do not meet at a corner"
            ),
            Self::OrientationFlip => write!(f, "the inset turns the other way round"),
            Self::InsetSelfIntersecting => write!(f, "the inset crosses itself"),
        }
    }
}

impl std::error::Error for InsetError {}

/// One edge of the input, with what the inset needs to move it.
#[derive(Clone, Copy)]
struct Edge {
    /// Unit vector from the edge's start towards its end.
    direction: Vec2,
    /// Unit normal pointing into the region the ring encloses.
    inward: Vec2,
    /// Length of the edge.
    length: f64,
    /// How far the edge moves inward.
    distance: f64,
}

/// Where two neighbouring moved edges meet. `end` lies on the earlier edge's
/// moved line and `start` on the later one's. They coincide at a corner and
/// differ across a step.
#[derive(Clone, Copy)]
struct Join {
    end: Vec2,
    start: Vec2,
}

/// Insets a simple ring by a distance per edge.
///
/// `ring` lists the vertices in order, and the last joins back to the first.
/// Edge `i` runs from `ring[i]` to the next vertex and moves inward by
/// `distances[i]`, which may be zero. The result lists the inset vertices in the
/// same order and orientation as `ring`. It may hold more vertices than the input
/// where a step was needed, and fewer where an edge collapsed.
///
/// # Errors
///
/// Returns an [`InsetError`] for input that cannot be inset. A result that fails
/// the checks is never returned in its place.
pub fn inset_polygon_per_edge(
    ring: &[[f64; 2]],
    distances: &[f64],
    tolerance: Tolerance,
) -> Result<Vec<[f64; 2]>, InsetError> {
    let count = ring.len();
    if count < 3 {
        return Err(InsetError::TooFewVertices { count });
    }
    if distances.len() != count {
        return Err(InsetError::DistanceCount {
            vertices: count,
            distances: distances.len(),
        });
    }
    if let Some(index) = ring
        .iter()
        .position(|p| !p[0].is_finite() || !p[1].is_finite())
    {
        return Err(InsetError::NonFiniteVertex { index });
    }
    for (index, &distance) in distances.iter().enumerate() {
        if !distance.is_finite() {
            return Err(InsetError::NonFiniteDistance { index });
        }
        if distance < 0.0 {
            return Err(InsetError::NegativeDistance { index });
        }
    }
    let tol = tolerance.linear();
    let points: Vec<Vec2> = ring.iter().copied().map(Vec2::from).collect();
    let mut edges = Vec::with_capacity(count);
    for index in 0..count {
        let span = points[(index + 1) % count] - points[index];
        let length = span.length();
        if !length.is_finite() {
            return Err(InsetError::NonFiniteVertex { index });
        }
        if length <= tol {
            return Err(InsetError::ZeroLengthEdge { index });
        }
        edges.push(Edge {
            direction: span / length,
            inward: Vec2::ZERO,
            length,
            distance: distances[index],
        });
    }
    if !simple(ring, tol) {
        return Err(InsetError::SelfIntersecting);
    }
    let area = signed_area(ring);
    let input_perimeter = perimeter(&points);
    if !area.is_finite() || !input_perimeter.is_finite() || area.abs() <= tol * input_perimeter {
        return Err(InsetError::Degenerate);
    }
    // Inside is on the left of a counter-clockwise ring and on the right of a clockwise one.
    let orientation = if area > 0.0 { 1.0 } else { -1.0 };
    for edge in &mut edges {
        edge.inward = edge.direction.perpendicular() * orientation;
    }

    let (active, joins) = settle(&points, &edges, tol)?;
    let survivors = active.len();
    let mut raw = Vec::with_capacity(2 * survivors);
    for position in 0..survivors {
        raw.push(joins[position].start);
        raw.push(joins[(position + 1) % survivors].end);
    }
    let mut inset_points: Vec<Vec2> = Vec::with_capacity(raw.len());
    for point in raw {
        if inset_points
            .last()
            .is_none_or(|last| last.distance(point) > tol)
        {
            inset_points.push(point);
        }
    }
    while inset_points.len() > 1
        && inset_points[inset_points.len() - 1].distance(inset_points[0]) <= tol
    {
        inset_points.pop();
    }
    if inset_points.len() < 3 {
        return Err(InsetError::Collapsed);
    }
    let inset: Vec<[f64; 2]> = inset_points.iter().map(|p| p.to_array()).collect();
    let inset_area = signed_area(&inset);
    if !inset_area.is_finite() || inset_area.abs() <= tol * perimeter(&inset_points) {
        return Err(InsetError::Collapsed);
    }
    if (inset_area > 0.0) != (orientation > 0.0) {
        return Err(InsetError::OrientationFlip);
    }
    if !simple(&inset, tol) {
        return Err(InsetError::InsetSelfIntersecting);
    }
    Ok(inset)
}

/// Total length of a closed ring.
fn perimeter(ring: &[Vec2]) -> f64 {
    let count = ring.len();
    (0..count)
        .map(|index| ring[index].distance(ring[(index + 1) % count]))
        .sum()
}

/// Drops collapsed edges one at a time, the most reversed first, until every edge
/// left runs forwards. Returns the surviving edges, by input index, and the joins
/// around them in order.
fn settle(
    points: &[Vec2],
    edges: &[Edge],
    tol: f64,
) -> Result<(Vec<usize>, Vec<Join>), InsetError> {
    let count = edges.len();
    let mut active: Vec<usize> = (0..count).collect();
    loop {
        let survivors = active.len();
        if survivors < 3 {
            return Err(InsetError::Collapsed);
        }
        let mut joins = Vec::with_capacity(survivors);
        for position in 0..survivors {
            let before = active[(position + survivors - 1) % survivors];
            let after = active[position];
            let adjacent = after == (before + 1) % count;
            joins.push(join(points, edges, before, after, adjacent, tol)?);
        }
        // Edge `active[position]` runs from `joins[position].start` to
        // `joins[position + 1].end`.
        let mut worst: Option<(usize, f64)> = None;
        for position in 0..survivors {
            let edge = edges[active[position]];
            let end = joins[(position + 1) % survivors].end;
            let advance = (end - joins[position].start).dot(edge.direction);
            if advance <= tol && worst.is_none_or(|(_, least)| advance < least) {
                worst = Some((position, advance));
            }
        }
        match worst {
            None => return Ok((active, joins)),
            Some((position, _)) => {
                active.remove(position);
            }
        }
    }
}

/// Where the moved lines of edge `before` and edge `after` meet, given that they
/// are neighbours in the input when `adjacent` is set.
fn join(
    points: &[Vec2],
    edges: &[Edge],
    before: usize,
    after: usize,
    adjacent: bool,
    tol: f64,
) -> Result<Join, InsetError> {
    let (first, second) = (edges[before], edges[after]);
    let turn = first.direction.cross(second.direction);
    let along = first.direction.dot(second.direction);
    let reach = first.length.max(second.length);
    let shared = points[after];
    if turn.abs() * reach <= tol {
        // Parallel to within tolerance along the longer edge.
        return if along < 0.0 {
            Err(InsetError::Collapsed)
        } else if adjacent {
            Ok(step(shared, first, second))
        } else {
            let midpoint = (points[(before + 1) % points.len()] + points[after]) * 0.5;
            let end = points[before] + first.inward * first.distance;
            let start = points[after] + second.inward * second.distance;
            let join = Join {
                end: end + first.direction * (midpoint - end).dot(first.direction),
                start: start + first.direction * (midpoint - start).dot(first.direction),
            };
            if join.end.x.is_finite()
                && join.end.y.is_finite()
                && join.start.x.is_finite()
                && join.start.y.is_finite()
            {
                Ok(join)
            } else {
                Err(InsetError::UnsupportedJoin { edge: after })
            }
        };
    }
    // Each moved line is `inward . x = inward . start + distance`. Solve for the
    // point on both, relative to `shared`, by Cramer's rule. The determinant is
    // the turn between the two directions, because both normals share the same
    // orientation sign.
    let r = first.inward.dot(points[before] - shared) + first.distance;
    let q = second.distance;
    let offset = Vec2::new(
        r * second.inward.y - first.inward.y * q,
        first.inward.x * q - second.inward.x * r,
    ) / turn;
    if !offset.x.is_finite() || !offset.y.is_finite() {
        return Err(InsetError::UnsupportedJoin { edge: after });
    }
    if adjacent && offset.length() > reach {
        // The moved lines meet well outside both edges. Where the edges run on
        // (a shallow bend with unequal moves) the connector is a step. Where they
        // double back it is an acute corner, which is not drawn.
        return if along > 0.0 {
            Ok(step(shared, first, second))
        } else {
            Err(InsetError::UnsupportedJoin { edge: after })
        };
    }
    let corner = shared + offset;
    Ok(Join {
        end: corner,
        start: corner,
    })
}

/// The connector between two neighbours that share `shared`: the first edge's
/// move ends at `end`, and the second's begins at `start`.
fn step(shared: Vec2, first: Edge, second: Edge) -> Join {
    Join {
        end: shared + first.inward * first.distance,
        start: shared + second.inward * second.distance,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tol() -> Tolerance {
        Tolerance::new(1.0e-9)
    }

    /// Asserts two rings match vertex for vertex, in order, to within `1e-9`.
    fn assert_ring(actual: &[[f64; 2]], expected: &[[f64; 2]]) {
        assert_eq!(actual.len(), expected.len(), "actual={actual:?}");
        for (got, want) in actual.iter().zip(expected) {
            assert!(
                (got[0] - want[0]).abs() < 1e-9 && (got[1] - want[1]).abs() < 1e-9,
                "actual={actual:?} expected={expected:?}"
            );
        }
    }

    /// Corners at (0,0), (width,0), (width,height), (0,height), counter-clockwise.
    fn rectangle(width: f64, height: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [width, 0.0], [width, height], [0.0, height]]
    }

    #[test]
    fn rectangle_with_one_distance_moves_every_side_in() {
        let inset = inset_polygon_per_edge(&rectangle(10.0, 6.0), &[0.3; 4], tol()).unwrap();
        assert_ring(&inset, &[[0.3, 0.3], [9.7, 0.3], [9.7, 5.7], [0.3, 5.7]]);
    }

    #[test]
    fn rectangle_with_two_sides_at_zero_keeps_those_sides_in_place() {
        // Bottom and top 0.3, right and left 0.
        let inset =
            inset_polygon_per_edge(&rectangle(10.0, 6.0), &[0.3, 0.0, 0.3, 0.0], tol()).unwrap();
        assert_ring(&inset, &[[0.0, 0.3], [10.0, 0.3], [10.0, 5.7], [0.0, 5.7]]);
    }

    #[test]
    fn zero_distances_return_the_same_polygon() {
        let ring = rectangle(10.0, 6.0);
        let inset = inset_polygon_per_edge(&ring, &[0.0; 4], tol()).unwrap();
        assert_ring(&inset, &ring);
    }

    #[test]
    fn l_shape_with_mixed_distances_insets_each_arm_by_its_own_edges() {
        let l_shape = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 5.0],
            [5.0, 5.0],
            [5.0, 10.0],
            [0.0, 10.0],
        ];
        // The lower arm's top edge (index 2) stays on its line; the rest move 0.5.
        let distances = [0.5, 0.5, 0.0, 0.5, 0.5, 0.5];
        let inset = inset_polygon_per_edge(&l_shape, &distances, tol()).unwrap();
        assert_ring(
            &inset,
            &[
                [0.5, 0.5],
                [9.5, 0.5],
                [9.5, 5.0],
                [4.5, 5.0],
                [4.5, 9.5],
                [0.5, 9.5],
            ],
        );
    }

    #[test]
    fn chamfer_at_forty_five_degrees_moves_along_its_own_normal() {
        let s = 2f64.sqrt();
        // Square 10 x 10 with the top-left corner cut from (0, 8) to (2, 10).
        let chamfered = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [2.0, 10.0],
            [0.0, 8.0],
        ];
        let inset = inset_polygon_per_edge(&chamfered, &[0.3; 5], tol()).unwrap();
        assert_ring(
            &inset,
            &[
                [0.3, 0.3],
                [9.7, 0.3],
                [9.7, 9.7],
                [1.7 + 0.3 * s, 9.7],
                [0.3, 8.3 - 0.3 * s],
            ],
        );
    }

    #[test]
    fn clockwise_input_gives_the_same_region_in_its_own_orientation() {
        let s = 2f64.sqrt();
        // The chamfered square again, listed clockwise.
        let clockwise = [
            [0.0, 0.0],
            [0.0, 8.0],
            [2.0, 10.0],
            [10.0, 10.0],
            [10.0, 0.0],
        ];
        let inset = inset_polygon_per_edge(&clockwise, &[0.3; 5], tol()).unwrap();
        assert_ring(
            &inset,
            &[
                [0.3, 0.3],
                [0.3, 8.3 - 0.3 * s],
                [1.7 + 0.3 * s, 9.7],
                [9.7, 9.7],
                [9.7, 0.3],
            ],
        );
        assert!(
            signed_area(&inset) < 0.0,
            "clockwise input must stay clockwise"
        );
    }

    #[test]
    fn collinear_split_edge_with_different_distances_gets_a_step() {
        // Bottom edge split at (5, 0). Left half 0.3, right half 0, others 0.3.
        let split = [
            [0.0, 0.0],
            [5.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let inset = inset_polygon_per_edge(&split, &[0.3, 0.0, 0.3, 0.3, 0.3], tol()).unwrap();
        assert_ring(
            &inset,
            &[
                [0.3, 0.3],
                [5.0, 0.3],
                [5.0, 0.0],
                [9.7, 0.0],
                [9.7, 9.7],
                [0.3, 9.7],
            ],
        );
    }

    #[test]
    fn collinear_split_edge_with_equal_distances_adds_no_vertex() {
        let split = [
            [0.0, 0.0],
            [5.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
        ];
        let inset = inset_polygon_per_edge(&split, &[0.3; 5], tol()).unwrap();
        assert_ring(
            &inset,
            &[[0.3, 0.3], [5.0, 0.3], [9.7, 0.3], [9.7, 9.7], [0.3, 9.7]],
        );
    }

    #[test]
    fn distances_past_half_the_width_collapse_and_are_refused() {
        let result = inset_polygon_per_edge(&rectangle(1.0, 3.0), &[0.6; 4], tol());
        assert_eq!(result, Err(InsetError::Collapsed));
    }

    #[test]
    fn a_short_edge_that_collapses_is_dropped_and_its_neighbours_rejoin() {
        // Corner cut by a 0.2 chamfer. The top moves in by 1.0, so the chamfer
        // is swallowed; top and left must then meet directly at (0.3, 9.0).
        let ring = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.2, 10.0],
            [0.0, 9.8],
        ];
        // Distances by edge: bottom, right, top (index 2), chamfer (3), left.
        let inset = inset_polygon_per_edge(&ring, &[0.3, 0.3, 1.0, 0.3, 0.3], tol()).unwrap();
        assert_ring(&inset, &[[0.3, 0.3], [9.7, 0.3], [9.7, 9.0], [0.3, 9.0]]);
    }

    #[test]
    fn parallel_neighbours_left_across_a_removed_notch_edge_get_a_midpoint_step() {
        // A 0.2 notch in the left wall. Its outer wall (index 3) and inner wall
        // (index 5) run the same way once the 0.2 notch floor (index 4) collapses.
        let notched = [
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 10.0],
            [0.0, 6.0],
            [0.2, 6.0],
            [0.2, 4.0],
            [0.0, 4.0],
        ];
        let distances = [0.3, 0.3, 0.3, 0.3, 0.3, 0.0, 0.3, 0.1];
        // Outer inset lines: y=.3, x=9.7, y=9.7, x=.3. The removed
        // floor (0,6)..(.2,6) has midpoint (.1,6), so its perpendicular
        // step is (.3,6)..(.2,6). The inner wall stays at x=.2 until
        // y=4-.3=3.7, then the lower floor meets the inset x=.1 wall.
        let result = inset_polygon_per_edge(&notched, &distances, tol()).unwrap();
        assert_ring(
            &result,
            &[
                [0.1, 0.3],
                [9.7, 0.3],
                [9.7, 9.7],
                [0.3, 9.7],
                [0.3, 6.0],
                [0.2, 6.0],
                [0.2, 3.7],
                [0.1, 3.7],
            ],
        );
    }

    #[test]
    fn self_intersecting_input_is_refused() {
        let bowtie = [[0.0, 0.0], [1.0, 1.0], [1.0, 0.0], [0.0, 1.0]];
        let result = inset_polygon_per_edge(&bowtie, &[0.1; 4], tol());
        assert_eq!(result, Err(InsetError::SelfIntersecting));
    }

    #[test]
    fn non_finite_vertices_and_distances_are_refused_with_their_index() {
        let nan_vertex = [[0.0, 0.0], [f64::NAN, 0.0], [1.0, 1.0]];
        assert_eq!(
            inset_polygon_per_edge(&nan_vertex, &[0.1; 3], tol()),
            Err(InsetError::NonFiniteVertex { index: 1 })
        );
        let infinite_vertex = [[0.0, 0.0], [f64::INFINITY, 0.0], [1.0, 1.0]];
        assert_eq!(
            inset_polygon_per_edge(&infinite_vertex, &[0.1; 3], tol()),
            Err(InsetError::NonFiniteVertex { index: 1 })
        );
        assert_eq!(
            inset_polygon_per_edge(&rectangle(10.0, 6.0), &[0.3, f64::NAN, 0.3, 0.3], tol()),
            Err(InsetError::NonFiniteDistance { index: 1 })
        );
    }

    #[test]
    fn malformed_arguments_are_refused_with_the_offending_index() {
        assert_eq!(
            inset_polygon_per_edge(&[[0.0, 0.0], [1.0, 0.0]], &[0.1, 0.1], tol()),
            Err(InsetError::TooFewVertices { count: 2 })
        );
        assert_eq!(
            inset_polygon_per_edge(&rectangle(10.0, 6.0), &[0.3; 3], tol()),
            Err(InsetError::DistanceCount {
                vertices: 4,
                distances: 3
            })
        );
        assert_eq!(
            inset_polygon_per_edge(&rectangle(10.0, 6.0), &[0.3, 0.3, -0.1, 0.3], tol()),
            Err(InsetError::NegativeDistance { index: 2 })
        );
        let doubled = [[0.0, 0.0], [0.0, 0.0], [10.0, 0.0], [10.0, 6.0], [0.0, 6.0]];
        assert_eq!(
            inset_polygon_per_edge(&doubled, &[0.3; 5], tol()),
            Err(InsetError::ZeroLengthEdge { index: 0 })
        );
    }

    #[test]
    fn a_sliver_that_encloses_no_region_is_refused() {
        // Simple within tolerance, but its area (1e-8) is under tolerance times its perimeter.
        let sliver = [[0.0, 0.0], [10.0, 0.0], [5.0, 2.0e-9]];
        let result = inset_polygon_per_edge(&sliver, &[0.1; 3], tol());
        assert_eq!(result, Err(InsetError::Degenerate));
    }
}
