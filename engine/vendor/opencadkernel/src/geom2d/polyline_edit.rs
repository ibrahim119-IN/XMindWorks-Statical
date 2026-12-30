//! Shape-preserving edits for polyline segments.

use super::{circle_circle_points, fillet_between_rays, Polyline, Tolerance, Vec2};

const BULGE_EPSILON: f64 = 1.0e-9;
const TAU: f64 = std::f64::consts::TAU;

fn nearest_line_circle_intersection(
    line_point: Vec2,
    line_direction: Vec2,
    circle_center: Vec2,
    circle_radius: f64,
    near: Vec2,
) -> Option<Vec2> {
    let linear = Tolerance::default().linear();
    let aa = line_direction.dot(line_direction);
    if aa <= linear.powi(2) {
        return None;
    }
    let relative = line_point - circle_center;
    // The perpendicular distance from the centre to the line is a length, so it
    // is compared with the radius in length units. The discriminant of the
    // quadratic is a length to the fourth power and cannot be compared with a
    // length tolerance.
    let perpendicular = relative.cross(line_direction).abs() / aa.sqrt();
    if perpendicular > circle_radius + linear {
        return None;
    }
    if (perpendicular - circle_radius).abs() <= linear {
        // Tangent within the tolerance: the foot of the perpendicular is the
        // contact, whatever rounding does to the quadratic's discriminant.
        return Some(line_point - line_direction * (relative.dot(line_direction) / aa));
    }
    let bb = 2.0 * relative.dot(line_direction);
    let cc = relative.dot(relative) - circle_radius * circle_radius;
    let discriminant = bb * bb - 4.0 * aa * cc;
    let root = discriminant.max(0.0).sqrt();
    let first = line_point + line_direction * ((-bb - root) / (2.0 * aa));
    let second = line_point + line_direction * ((-bb + root) / (2.0 * aa));
    Some(if first.distance(near) <= second.distance(near) {
        first
    } else {
        second
    })
}

fn nearest_circle_circle_intersection(
    first_center: Vec2,
    first_radius: f64,
    second_center: Vec2,
    second_radius: f64,
    near: Vec2,
) -> Option<Vec2> {
    circle_circle_points(
        first_center.into(),
        first_radius,
        second_center.into(),
        second_radius,
    )
    .into_iter()
    .map(Vec2::from)
    .min_by(|a, b| a.distance(near).total_cmp(&b.distance(near)))
}

/// A bulge beyond this is a near-full circle of tiny radius, which a caller
/// cannot represent reliably; it is refused rather than written.
const MAXIMUM_BULGE: f64 = 1.0e6;

fn bulge_for_circle_arc(center: Vec2, start: Vec2, end: Vec2, direction: f64) -> Option<f64> {
    // A chord within the tolerance is a straight segment. Its sweep from the
    // endpoint angles is meaningless at that scale: a rounding can make it a
    // whole turn.
    if (end - start).length() <= Tolerance::default().linear() {
        return Some(0.0);
    }
    let start_angle = (start.y - center.y).atan2(start.x - center.x);
    let end_angle = (end.y - center.y).atan2(end.x - center.x);
    let sweep = if direction >= 0.0 {
        (end_angle - start_angle).rem_euclid(TAU)
    } else {
        -(start_angle - end_angle).rem_euclid(TAU)
    };
    let bulge = (sweep * 0.25).tan();
    (bulge.is_finite() && bulge.abs() <= MAXIMUM_BULGE).then_some(bulge)
}

/// Relative to the segment chord: a point this close to an end coincides with it.
const COINCIDENT_RELATIVE: f64 = 1.0e-12;
/// Relative to the larger of the two chord-to-point distances: a point this
/// close to the chord's line makes the segment straight.
const STRAIGHT_RELATIVE: f64 = 1.0e-12;
/// Relative to the points' own extent: how far apart polyline ends may be and
/// still count as one point.
const CLOSING_RELATIVE: f64 = 1.0e-9;

/// The arc from `start` to `end` that passes through `through`.
enum ThroughPoint {
    /// `through` lies on the chord within rounding, so the arc is straight.
    Straight { fraction: f64 },
    /// A circular arc. `sign` is `+1` for counter-clockwise travel from
    /// `start` to `end`. `total` is the central angle of the whole arc and
    /// `first` the central angle from `start` to `through`, both in `(0, TAU)`.
    Arc { sign: f64, total: f64, first: f64 },
}

/// The arc through three points, with `through` placed by its side of the chord.
///
/// Travel from `start` to `end` is counter-clockwise exactly when `through` lies
/// to the right of the chord, which is the direction a positive bulge takes. The
/// central angles are measured in that direction, so a major arc keeps its full
/// sweep. `None` when an end coincides with `through`, a point is not finite, or
/// the chord has no length.
fn through_point(start: Vec2, through: Vec2, end: Vec2) -> Option<ThroughPoint> {
    let chord_vector = end - start;
    let chord = chord_vector.length();
    if !(chord.is_finite() && chord > 0.0) {
        return None;
    }
    let to_through = through - start;
    let from_through = end - through;
    let coincident = COINCIDENT_RELATIVE * chord;
    if to_through.length() <= coincident || from_through.length() <= coincident {
        return None;
    }
    let cross = chord_vector.cross(to_through);
    if !cross.is_finite() {
        return None;
    }
    let fraction = (to_through.dot(chord_vector) / (chord * chord)).clamp(0.0, 1.0);
    let reach = to_through.length().max(from_through.length());
    if cross.abs() <= STRAIGHT_RELATIVE * chord * reach {
        return Some(ThroughPoint::Straight { fraction });
    }

    // Circumcentre with `start` at the origin.
    let start_squared = chord_vector.length_squared();
    let through_squared = to_through.length_squared();
    let twice_cross = 2.0 * cross;
    let centre = Vec2::new(
        (start_squared * to_through.y - through_squared * chord_vector.y) / twice_cross,
        (chord_vector.x * through_squared - to_through.x * start_squared) / twice_cross,
    );
    let radius = centre.length();
    if !(centre.x.is_finite() && centre.y.is_finite() && radius.is_finite() && radius > 0.0) {
        return None;
    }

    let angle = |offset: Vec2| offset.y.atan2(offset.x);
    let sign = if cross < 0.0 { 1.0 } else { -1.0 };
    let swept = |from: f64, to: f64| {
        let turn = (if sign > 0.0 { to - from } else { from - to }).rem_euclid(TAU);
        if turn >= TAU {
            0.0
        } else {
            turn
        }
    };
    let theta_start = angle(-centre);
    let theta_through = angle(to_through - centre);
    let theta_end = angle(chord_vector - centre);
    let total = swept(theta_start, theta_end);
    let first = swept(theta_start, theta_through).min(total);
    (total.is_finite() && total > 0.0).then_some(ThroughPoint::Arc { sign, total, first })
}

/// The bulge of the single arc from `start` to `end` that passes through `through`.
///
/// Its sign follows the side of `through` relative to the chord: positive when
/// `through` lies to the right of `start → end`, the side a positive bulge bows
/// toward. Major arcs keep their full sweep, so the bulge can exceed one. A
/// `through` point on the chord gives a straight segment, `Some(0.0)`. `None`
/// when `through` coincides with an end or an input is not finite.
pub fn bulge_through_point(start: [f64; 2], through: [f64; 2], end: [f64; 2]) -> Option<f64> {
    match through_point(Vec2::from(start), Vec2::from(through), Vec2::from(end))? {
        ThroughPoint::Straight { .. } => Some(0.0),
        ThroughPoint::Arc { sign, total, .. } => {
            let bulge = sign * (total * 0.25).tan();
            bulge.is_finite().then_some(bulge)
        }
    }
}

/// A segment split at a point of its path.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentSplit {
    /// Bulge of the piece from the original start to the split point.
    pub first_bulge: f64,
    /// Bulge of the piece from the split point to the original end.
    pub second_bulge: f64,
    /// Where the split point sits along the original segment: its fraction of
    /// the arc's central angle, or of the chord for a straight segment.
    pub fraction: f64,
}

/// Splits the segment `start → end` with `bulge` at the point `through`.
///
/// A straight segment splits into two straight pieces, and the fraction is the
/// projection of `through` onto the chord. An arc segment splits into two arcs
/// on the one circle through `start`, `through` and `end`, so both pieces keep
/// the segment's travel direction, and the fraction is the angle fraction. A
/// `through` point at an end leaves a zero-length piece and the original bulge
/// on the other. `None` for a non-finite input or a zero-length chord.
pub fn split_segment_at_point(
    start: [f64; 2],
    through: [f64; 2],
    end: [f64; 2],
    bulge: f64,
) -> Option<SegmentSplit> {
    if !bulge.is_finite() || !through.iter().all(|value| value.is_finite()) {
        return None;
    }
    let (a, p, b) = (Vec2::from(start), Vec2::from(through), Vec2::from(end));
    let chord_vector = b - a;
    let chord = chord_vector.length();
    if !(chord.is_finite() && chord > 0.0) {
        return None;
    }
    let projected = ((p - a).dot(chord_vector) / (chord * chord)).clamp(0.0, 1.0);
    if bulge.abs() < BULGE_EPSILON {
        return Some(SegmentSplit {
            first_bulge: 0.0,
            second_bulge: 0.0,
            fraction: projected,
        });
    }
    let coincident = COINCIDENT_RELATIVE * chord;
    if (p - a).length() <= coincident {
        return Some(SegmentSplit {
            first_bulge: 0.0,
            second_bulge: bulge,
            fraction: 0.0,
        });
    }
    if (b - p).length() <= coincident {
        return Some(SegmentSplit {
            first_bulge: bulge,
            second_bulge: 0.0,
            fraction: 1.0,
        });
    }
    let split = match through_point(a, p, b)? {
        ThroughPoint::Straight { fraction } => SegmentSplit {
            first_bulge: 0.0,
            second_bulge: 0.0,
            fraction,
        },
        ThroughPoint::Arc { sign, total, first } => SegmentSplit {
            first_bulge: sign * (first * 0.25).tan(),
            second_bulge: sign * ((total - first) * 0.25).tan(),
            fraction: first / total,
        },
    };
    (split.first_bulge.is_finite() && split.second_bulge.is_finite()).then_some(split)
}

/// Whether the last point coincides with the first, within a tolerance relative
/// to the extent of the points. A polyline needs at least two points for this.
pub fn ends_coincide(points: &[[f64; 2]]) -> bool {
    let (Some(first), Some(last)) = (points.first(), points.last()) else {
        return false;
    };
    if points.len() < 2 || !points.iter().flatten().all(|value| value.is_finite()) {
        return false;
    }
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for point in points {
        for axis in 0..2 {
            min[axis] = min[axis].min(point[axis]);
            max[axis] = max[axis].max(point[axis]);
        }
    }
    let extent = Vec2::from(max).distance(Vec2::from(min));
    Vec2::from(*first).distance(Vec2::from(*last)) <= CLOSING_RELATIVE * extent
}

/// Move a straight segment parallel and reconnect it to its neighboring lines or arcs.
pub fn move_polyline_segment_parallel(
    polyline: &mut Polyline,
    segment: usize,
    offset: f64,
) -> bool {
    let count = if polyline.closed {
        polyline.vertices.len()
    } else {
        polyline.vertices.len().saturating_sub(1)
    };
    if segment >= count || !offset.is_finite() {
        return false;
    }
    let vertex_count = polyline.vertices.len();
    let next_segment = (segment + 1) % vertex_count;
    if polyline.vertices[segment].bulge.abs() >= BULGE_EPSILON {
        return false;
    }
    let start = Vec2::from(polyline.vertices[segment].position);
    let end = Vec2::from(polyline.vertices[next_segment].position);
    let selected = end - start;
    let length = selected.length();
    if length <= Tolerance::default().linear() {
        return false;
    }
    let shifted_start = start + selected.perpendicular() * (offset / length);
    let line_intersection = |point: Vec2, direction: Vec2| -> Option<Vec2> {
        let cross = direction.cross(selected);
        if cross.abs() < BULGE_EPSILON * direction.length().max(1.0) * length.max(1.0) {
            return None;
        }
        Some(point + direction * ((shifted_start - point).cross(selected) / cross))
    };

    let mut previous_bulge = None;
    let new_start = if polyline.closed || segment > 0 {
        let previous = (segment + vertex_count - 1) % vertex_count;
        let outer = Vec2::from(polyline.vertices[previous].position);
        if let Some(neighbor) = polyline.segment_arc(previous) {
            let center = Vec2::from(neighbor.center);
            let Some(point) = nearest_line_circle_intersection(
                shifted_start,
                selected,
                center,
                neighbor.radius,
                start,
            ) else {
                return false;
            };
            let Some(bulge) = bulge_for_circle_arc(center, outer, point, neighbor.sweep.signum())
            else {
                return false;
            };
            previous_bulge = Some((previous, bulge));
            point
        } else {
            let Some(point) = line_intersection(outer, start - outer) else {
                return false;
            };
            point
        }
    } else {
        shifted_start
    };

    let mut next_bulge = None;
    let new_end = if polyline.closed || segment + 1 < count {
        let outer_index = (next_segment + 1) % vertex_count;
        let outer = Vec2::from(polyline.vertices[outer_index].position);
        if let Some(neighbor) = polyline.segment_arc(next_segment) {
            let center = Vec2::from(neighbor.center);
            let Some(point) = nearest_line_circle_intersection(
                shifted_start,
                selected,
                center,
                neighbor.radius,
                end,
            ) else {
                return false;
            };
            let Some(bulge) = bulge_for_circle_arc(center, point, outer, neighbor.sweep.signum())
            else {
                return false;
            };
            next_bulge = Some((next_segment, bulge));
            point
        } else {
            let Some(point) = line_intersection(end, outer - end) else {
                return false;
            };
            point
        }
    } else {
        end + selected.perpendicular() * (offset / length)
    };

    polyline.vertices[segment].position = new_start.into();
    polyline.vertices[next_segment].position = new_end.into();
    if let Some((index, bulge)) = previous_bulge {
        polyline.vertices[index].bulge = bulge;
    }
    if let Some((index, bulge)) = next_bulge {
        polyline.vertices[index].bulge = bulge;
    }
    true
}

fn resize_arc_concentrically(polyline: &mut Polyline, segment: usize, radius: f64) -> bool {
    let count = if polyline.closed {
        polyline.vertices.len()
    } else {
        polyline.vertices.len().saturating_sub(1)
    };
    if segment >= count || !radius.is_finite() || radius <= Tolerance::default().linear() {
        return false;
    }
    let vertex_count = polyline.vertices.len();
    let next_segment = (segment + 1) % vertex_count;
    let start = Vec2::from(polyline.vertices[segment].position);
    let end = Vec2::from(polyline.vertices[next_segment].position);
    let Some(arc) = polyline.segment_arc(segment) else {
        return false;
    };
    let center = Vec2::from(arc.center);
    let linear_squared = Tolerance::default().linear().powi(2);

    let mut sync_previous = None;
    let mut previous_bulge = None;
    let new_start = if polyline.closed || segment > 0 {
        let previous = (segment + vertex_count - 1) % vertex_count;
        let outer = Vec2::from(polyline.vertices[previous].position);
        if let Some(neighbor) = polyline.segment_arc(previous) {
            let neighbor_center = Vec2::from(neighbor.center);
            let Some(point) = nearest_circle_circle_intersection(
                center,
                radius,
                neighbor_center,
                neighbor.radius,
                start,
            ) else {
                return false;
            };
            let Some(bulge) =
                bulge_for_circle_arc(neighbor_center, outer, point, neighbor.sweep.signum())
            else {
                return false;
            };
            previous_bulge = Some((previous, bulge));
            point
        } else if (start - outer).length_squared() <= linear_squared {
            sync_previous = Some(previous);
            center + (start - center) * (radius / arc.radius)
        } else {
            let Some(point) =
                nearest_line_circle_intersection(outer, start - outer, center, radius, start)
            else {
                return false;
            };
            point
        }
    } else {
        center + (start - center) * (radius / arc.radius)
    };

    let mut sync_next = None;
    let mut next_bulge = None;
    let new_end = if polyline.closed || segment + 1 < count {
        let outer_index = (next_segment + 1) % vertex_count;
        let outer = Vec2::from(polyline.vertices[outer_index].position);
        if let Some(neighbor) = polyline.segment_arc(next_segment) {
            let neighbor_center = Vec2::from(neighbor.center);
            let Some(point) = nearest_circle_circle_intersection(
                center,
                radius,
                neighbor_center,
                neighbor.radius,
                end,
            ) else {
                return false;
            };
            let Some(bulge) =
                bulge_for_circle_arc(neighbor_center, point, outer, neighbor.sweep.signum())
            else {
                return false;
            };
            next_bulge = Some((next_segment, bulge));
            point
        } else if (outer - end).length_squared() <= linear_squared {
            sync_next = Some(outer_index);
            center + (end - center) * (radius / arc.radius)
        } else {
            let Some(point) =
                nearest_line_circle_intersection(end, outer - end, center, radius, end)
            else {
                return false;
            };
            point
        }
    } else {
        center + (end - center) * (radius / arc.radius)
    };

    let Some(new_bulge) = bulge_for_circle_arc(center, new_start, new_end, arc.sweep.signum())
    else {
        return false;
    };
    polyline.vertices[segment].position = new_start.into();
    polyline.vertices[next_segment].position = new_end.into();
    if let Some(index) = sync_previous {
        polyline.vertices[index].position = new_start.into();
    }
    if let Some(index) = sync_next {
        polyline.vertices[index].position = new_end.into();
    }
    if let Some((index, bulge)) = previous_bulge {
        polyline.vertices[index].bulge = bulge;
    }
    if let Some((index, bulge)) = next_bulge {
        polyline.vertices[index].bulge = bulge;
    }
    polyline.vertices[segment].bulge = new_bulge;
    true
}

fn arc_fillet_frame(polyline: &Polyline, segment: usize) -> Option<(Vec2, Vec2, Vec2)> {
    let count = if polyline.closed {
        polyline.vertices.len()
    } else {
        polyline.vertices.len().checked_sub(1)?
    };
    if segment >= count || (!polyline.closed && (segment == 0 || segment + 1 == count)) {
        return None;
    }
    let vertex_count = polyline.vertices.len();
    let next_segment = (segment + 1) % vertex_count;
    let previous = (segment + vertex_count - 1) % vertex_count;
    let outer_index = (next_segment + 1) % vertex_count;
    if polyline.vertices[previous].bulge.abs() >= BULGE_EPSILON
        || polyline.vertices[next_segment].bulge.abs() >= BULGE_EPSILON
    {
        return None;
    }
    let outer_start = Vec2::from(polyline.vertices[previous].position);
    let tangent_start = Vec2::from(polyline.vertices[segment].position);
    let tangent_end = Vec2::from(polyline.vertices[next_segment].position);
    let outer_end = Vec2::from(polyline.vertices[outer_index].position);
    let incoming = (tangent_start - outer_start).normalize()?;
    let outgoing = (outer_end - tangent_end).normalize()?;
    let arc = polyline.segment_arc(segment)?;
    let center = Vec2::from(arc.center);
    let tangent_tolerance = (arc.radius * 1.0e-6).max(Tolerance::default().linear());
    if (tangent_start - center).dot(incoming).abs() > tangent_tolerance
        || (tangent_end - center).dot(outgoing).abs() > tangent_tolerance
    {
        return None;
    }
    let cross = incoming.cross(outgoing);
    if cross.abs() <= BULGE_EPSILON {
        return None;
    }
    let apex = outer_start + incoming * ((tangent_end - outer_start).cross(outgoing) / cross);
    Some((
        apex,
        (outer_start - apex).normalize()?,
        (outer_end - apex).normalize()?,
    ))
}

/// Radius selected by a cursor point for an arc segment.
pub fn polyline_arc_radius_from_point(
    polyline: &Polyline,
    segment: usize,
    point: [f64; 2],
) -> Option<f64> {
    let arc = polyline.segment_arc(segment)?;
    let point = Vec2::from(point);
    let radius = if let Some((apex, _, _)) = arc_fillet_frame(polyline, segment) {
        let midpoint = Vec2::from(arc.sample(0.5));
        let ray = midpoint - apex;
        arc.radius * (point - apex).dot(ray) / ray.dot(ray)
    } else {
        point.distance(Vec2::from(arc.center))
    };
    (radius > Tolerance::default().linear()).then_some(radius)
}

/// Signed parallel offset selected by a cursor point for a straight segment.
pub fn polyline_segment_parallel_offset(
    polyline: &Polyline,
    segment: usize,
    point: [f64; 2],
) -> Option<f64> {
    let count = if polyline.closed {
        polyline.vertices.len()
    } else {
        polyline.vertices.len().saturating_sub(1)
    };
    if segment >= count || polyline.vertices[segment].bulge.abs() >= BULGE_EPSILON {
        return None;
    }
    let start = Vec2::from(polyline.vertices[segment].position);
    let end = Vec2::from(polyline.vertices[(segment + 1) % polyline.vertices.len()].position);
    let direction = end - start;
    let length = direction.length();
    if length <= Tolerance::default().linear() {
        return None;
    }
    Some((Vec2::from(point) - start).dot(direction.perpendicular() / length))
}

/// Change an arc segment's radius while preserving its connected geometry.
pub fn resize_polyline_arc(polyline: &mut Polyline, segment: usize, radius: f64) -> bool {
    if radius <= Tolerance::default().linear() || !radius.is_finite() {
        return false;
    }
    if polyline.segment_arc(segment).is_none() {
        return false;
    }
    if let Some((apex, keep_start, keep_end)) = arc_fillet_frame(polyline, segment) {
        let Some(fillet) =
            fillet_between_rays(apex.into(), keep_start.into(), keep_end.into(), radius)
        else {
            return false;
        };
        let new_start = Vec2::from(fillet.tangent1);
        let new_end = Vec2::from(fillet.tangent2);
        let center = Vec2::from(fillet.centre);
        let Some(bulge) = bulge_for_circle_arc(
            center,
            new_start,
            new_end,
            polyline.vertices[segment].bulge.signum(),
        ) else {
            return false;
        };
        let next = (segment + 1) % polyline.vertices.len();
        polyline.vertices[segment].position = new_start.into();
        polyline.vertices[next].position = new_end.into();
        polyline.vertices[segment].bulge = bulge;
        true
    } else {
        resize_arc_concentrically(polyline, segment, radius)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom2d::{BulgeArc, PolylineVertex};

    #[test]
    fn a_collapsed_arc_is_straight_not_a_near_full_circle() {
        // A chord of 1e-14 on a radius-1000 arc, its endpoints a rounding apart.
        // The sweep from the endpoint angles comes out as a whole turn, which
        // gave a bulge of about 1.6e16.
        let bulge = bulge_for_circle_arc(
            Vec2::new(0.0, 0.0),
            Vec2::new(1_000.0, 0.0),
            Vec2::new(1_000.0, -1e-14),
            1.0,
        );
        assert_eq!(bulge, Some(0.0));
    }

    #[test]
    fn an_exact_tangent_meets_its_circle_at_survey_coordinates() {
        // A line tangent to a radius-5 circle to within 1e-10, which is what
        // rounding leaves at coordinates near 1e6, and 2000 long. Its
        // discriminant is then about -1.6e8 times the offset, beyond the
        // length tolerance, so a discriminant test refuses a real contact.
        for step in 0..20 {
            let centre = Vec2::new(
                1_000_000.0 + 0.1 * step as f64 + 0.3,
                1_000_000.0 + 0.7 * step as f64 / 3.0 + 0.3,
            );
            let line_point = Vec2::new(centre.x - 1_000.0, centre.y + 5.0 + 1e-10);
            let tangent = Vec2::new(centre.x, centre.y + 5.0);
            let hit = nearest_line_circle_intersection(
                line_point,
                Vec2::new(2_000.0, 0.0),
                centre,
                5.0,
                tangent,
            );
            let hit = hit.unwrap_or_else(|| panic!("tangent refused at step {step}"));
            assert!(hit.distance(tangent) < 1e-6, "step {step}: {hit:?} against {tangent:?}");
        }
    }

    fn polyline(points: &[[f64; 2]], closed: bool) -> Polyline {
        Polyline {
            vertices: points
                .iter()
                .copied()
                .map(PolylineVertex::straight)
                .collect(),
            closed,
        }
    }

    #[test]
    fn moving_an_internal_segment_reconnects_its_neighboring_lines() {
        let mut shape = polyline(&[[0.0, 0.0], [2.0, 2.0], [8.0, 2.0], [10.0, 0.0]], false);
        assert!(move_polyline_segment_parallel(&mut shape, 1, 2.0));
        assert_eq!(shape.vertices[1].position, [4.0, 4.0]);
        assert_eq!(shape.vertices[2].position, [6.0, 4.0]);
    }

    #[test]
    fn resizing_an_open_arc_keeps_its_center() {
        let mut shape = polyline(&[[0.0, 0.0], [10.0, 0.0]], false);
        shape.vertices[0].bulge = 1.0;
        assert!(resize_polyline_arc(&mut shape, 0, 8.0));
        let arc = shape.segment_arc(0).unwrap();
        assert!((arc.radius - 8.0).abs() < 1.0e-9);
        assert!(Vec2::from(arc.center).distance(Vec2::new(5.0, 0.0)) < 1.0e-9);
    }

    #[test]
    fn an_impossible_parallel_edit_leaves_the_polyline_unchanged() {
        let mut shape = polyline(&[[0.0, 0.0], [2.0, 0.0], [5.0, 0.0], [6.0, 2.0]], false);
        let original = shape.clone();
        assert!(!move_polyline_segment_parallel(&mut shape, 1, 1.0));
        assert_eq!(shape, original);
    }

    /// Whether `point` lies on `arc`, and where along the arc it is.
    fn parameter_on_arc(arc: &BulgeArc, point: [f64; 2]) -> Option<f64> {
        let offset = Vec2::from(point) - Vec2::from(arc.center);
        if (offset.length() - arc.radius).abs() > 1e-9 * arc.radius.max(1.0) {
            return None;
        }
        let travel = arc.sweep.signum();
        let along = ((offset.y.atan2(offset.x) - arc.start_angle) * travel).rem_euclid(TAU);
        let along = if along > arc.sweep.abs() + 1e-9 && along > TAU - 1e-9 {
            0.0
        } else {
            along
        };
        (along <= arc.sweep.abs() + 1e-9).then_some(along / arc.sweep.abs())
    }

    #[test]
    fn bulge_through_a_point_reproduces_that_point_for_minor_major_and_negative_arcs() {
        let (start, end) = ([0.0, 0.0], [10.0, 3.0]);
        for expected in [0.4, -0.4, 1.0, -2.5, 3.0, 0.05] {
            let point = BulgeArc::from_bulge(start, end, expected)
                .unwrap()
                .sample(0.3);
            let bulge = bulge_through_point(start, point, end).unwrap_or_else(|| {
                panic!("a point off the chord defines an arc (bulge {expected})")
            });
            assert!(
                (bulge - expected).abs() <= 1e-9 * expected.abs().max(1.0),
                "bulge {expected}: got {bulge}"
            );
            let arc = BulgeArc::from_bulge(start, end, bulge).unwrap();
            let parameter = parameter_on_arc(&arc, point)
                .unwrap_or_else(|| panic!("point not on the arc of bulge {bulge}"));
            let reproduced = arc.sample(parameter);
            assert!(
                Vec2::from(reproduced).distance(Vec2::from(point)) < 1e-9,
                "bulge {bulge}: arc reproduces {reproduced:?}, not {point:?}"
            );
        }
    }

    #[test]
    fn a_point_on_the_chord_is_straight_and_a_point_on_an_end_defines_no_arc() {
        assert_eq!(
            bulge_through_point([0.0, 0.0], [5.0, 0.0], [10.0, 0.0]),
            Some(0.0)
        );
        // Straightness is judged relative to the size of the segment.
        assert_eq!(
            bulge_through_point([0.0, 0.0], [5.0e5, 1.0e-7], [1.0e6, 0.0]),
            Some(0.0)
        );
        assert!(bulge_through_point([0.0, 0.0], [10.0, 0.0], [10.0, 0.0]).is_none());
        assert!(bulge_through_point([0.0, 0.0], [0.0, 0.0], [10.0, 0.0]).is_none());
        assert!(bulge_through_point([0.0, 0.0], [f64::NAN, 0.0], [10.0, 0.0]).is_none());
    }

    #[test]
    fn splitting_an_arc_at_a_point_on_it_keeps_its_circle_and_parameter() {
        let (start, end) = ([0.0, 0.0], [10.0, 3.0]);
        let source = BulgeArc::from_bulge(start, end, -2.5).unwrap();
        let point = source.sample(0.3);
        let split = split_segment_at_point(start, point, end, -2.5).unwrap();
        assert!(
            (split.fraction - 0.3).abs() < 1e-9,
            "fraction {}",
            split.fraction
        );
        let first = BulgeArc::from_bulge(start, point, split.first_bulge).unwrap();
        let second = BulgeArc::from_bulge(point, end, split.second_bulge).unwrap();
        for t in [0.25, 0.5, 0.75] {
            assert!(
                Vec2::from(first.sample(t)).distance(Vec2::from(source.sample(0.3 * t))) < 1e-9
            );
            assert!(
                Vec2::from(second.sample(t)).distance(Vec2::from(source.sample(0.3 + 0.7 * t)))
                    < 1e-9
            );
        }
    }

    #[test]
    fn splitting_a_straight_segment_is_a_plain_split_at_the_projected_parameter() {
        let split = split_segment_at_point([0.0, 0.0], [4.0, 3.0], [10.0, 0.0], 0.0).unwrap();
        assert_eq!((split.first_bulge, split.second_bulge), (0.0, 0.0));
        assert!((split.fraction - 0.4).abs() < 1e-12);
    }

    #[test]
    fn ends_coincide_within_a_tolerance_relative_to_the_polyline_size() {
        assert!(ends_coincide(&[
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 0.0]
        ]));
        // Survey-scale coordinates: a 1e-9 rounding difference is coincident.
        assert!(ends_coincide(&[
            [5.0e6, 4.0e6],
            [5.0e6 + 10.0, 4.0e6],
            [5.0e6 + 10.0, 4.0e6 + 10.0],
            [5.0e6 + 1.0e-9, 4.0e6],
        ]));
        assert!(!ends_coincide(&[
            [0.0, 0.0],
            [10.0, 0.0],
            [10.0, 10.0],
            [0.0, 1.0e-3]
        ]));
        assert!(!ends_coincide(&[[0.0, 0.0]]));
    }
}
