//! Structural construction targets and commit-time framing queries (S1).

use codec::entities::LwPolyline;
use codec::types::{Handle, Matrix3, Vector3};
use codec::{CadDocument, EntityType};
use glam::{DVec2, DVec3};
use kernel::geom2d::intersect::line_line;
use kernel::geom2d::{
    closest_point, contains, nearest_of, segment_crossing as kernel_crossing, Curve, Line, Polyline,
    PolylineVertex, SegmentCrossing, Tolerance, XLine,
};

use crate::structural::units::cm_to_drawing;
use crate::structural::{StructError, StructKind, StructRecord};

/// The smallest sine of a crossing angle at which a beam end is taken from the
/// crossing of the pointer line with the segment (15 degrees). Shallower crossings
/// move too much with the pointer, so the perpendicular foot is taken instead.
pub const MIN_CROSSING_SINE: f64 = 0.258_819_045_102_520_8;

/// A centreline a beam end can attach to: its vertices in drawing units, and half
/// the width of the beam or wall it belongs to.
#[derive(Debug, Clone, PartialEq)]
pub struct Centreline {
    /// The entity the centreline came from; `Handle::NULL` for a beam drawn by the
    /// running command, which has no handle until it is committed.
    pub handle: Handle,
    pub points: Vec<DVec3>,
    pub half_width: f64,
}

/// A closed column outline a beam end can land in or on.
#[derive(Debug, Clone, PartialEq)]
pub struct Outline {
    pub handle: Handle,
    pub vertices: Vec<DVec3>,
}

/// Everything a structural tool can attach to. `loops` are closed centrelines (the
/// cores of closed walls): their closing segment is part of them, and no vertex of
/// them is an end.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AttachTargets {
    pub centrelines: Vec<Centreline>,
    pub outlines: Vec<Outline>,
    pub loops: Vec<Centreline>,
    /// One mitred quad per straight wall segment: what cuts a beam's faces (never an attach target).
    pub walls: Vec<Outline>,
}

/// Every centreline with whether it is closed, open ones first.
fn lines(targets: &AttachTargets) -> impl Iterator<Item = (&Centreline, bool)> {
    targets
        .centrelines
        .iter()
        .map(|line| (line, false))
        .chain(targets.loops.iter().map(|line| (line, true)))
}

/// The segments of a centreline, including the closing one of a closed loop.
fn segments(points: &[DVec3], closed: bool) -> impl Iterator<Item = (DVec3, DVec3)> + '_ {
    let closing = (closed && points.len() >= 2).then(|| (points[points.len() - 1], points[0]));
    points
        .windows(2)
        .map(|pair| (pair[0], pair[1]))
        .chain(closing)
}

fn finite3(point: DVec3) -> bool {
    point.is_finite()
}

fn plan(point: DVec3) -> DVec2 {
    DVec2::new(point.x, point.y)
}

/// The point at parameter `t` along the segment `a`..`b`, in three dimensions.
fn along(a: DVec3, b: DVec3, t: f64) -> DVec3 {
    a + (b - a) * t
}

/// Whether `point` lies on a face line of a beam or wall, to within
/// `tolerance`: at its half width from one of its centreline segments, between
/// the segment's ends.
pub(crate) fn on_a_face(targets: &AttachTargets, point: DVec3, tolerance: f64) -> bool {
    if !finite3(point) || !(tolerance.is_finite() && tolerance >= 0.0) {
        return false;
    }
    let at = plan(point);
    lines(targets).any(|(line, closed)| {
        segments(&line.points, closed).any(|(a, b)| {
            let (a, b) = (plan(a), plan(b));
            let direction = b - a;
            let length_squared = direction.length_squared();
            if !(length_squared > 0.0 && length_squared.is_finite()) {
                return false;
            }
            let nearest = closest_point(
                &Curve::XLine(XLine {
                    base: a.to_array(),
                    direction: direction.to_array(),
                }),
                at.to_array(),
            );
            let t = nearest.t;
            let distance = nearest.distance;
            (0.0..=1.0).contains(&t) && (distance - line.half_width).abs() <= tolerance
        })
    })
}

/// BEAM's face T rule at commit: an end put on another beam's or wall's face goes
/// on along its own segment from `previous` to that centreline, or to the
/// perpendicular foot when the crossing is shallow. Pointer points are resolved
/// by the shared snapper before this; `aperture` is the commit tolerance.
pub(crate) fn attach_point(
    targets: &AttachTargets,
    cursor: DVec3,
    previous: Option<DVec3>,
    aperture: f64,
) -> Option<DVec3> {
    if !finite3(cursor) || !(aperture.is_finite() && aperture >= 0.0) {
        return None;
    }
    centreline_attach(targets, cursor, previous, aperture)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum EndSupport {
    Column(usize),
    Beam(Handle),
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct FramedEnd {
    pub point: DVec3,
    pub support: EndSupport,
    pub gap: f64,
}

pub(crate) fn inside_outline(point: DVec2, polygon: &[DVec2], tolerance: Tolerance) -> bool {
    contains(&[polygon_curve(polygon)], point.to_array(), tolerance)
}

fn body(a: DVec2, b: DVec2, half_width: f64) -> Option<[DVec2; 4]> {
    let span = b - a;
    let length = span.length();
    if !(length.is_finite() && length > 0.0 && half_width.is_finite() && half_width >= 0.0) {
        return None;
    }
    let normal = span.perp() * (half_width / length);
    let corners = [a + normal, b + normal, b - normal, a - normal];
    corners
        .iter()
        .all(|point| point.is_finite())
        .then_some(corners)
}

pub(crate) fn polygons_touch(first: &[DVec2], second: &[DVec2], tolerance: Tolerance) -> bool {
    if first
        .iter()
        .any(|point| inside_outline(*point, second, tolerance))
        || second
            .iter()
            .any(|point| inside_outline(*point, first, tolerance))
    {
        return true;
    }
    (0..first.len()).any(|i| {
        (0..second.len()).any(|j| {
            kernel_crossing(
                Line {
                    start: first[i].to_array(),
                    end: first[(i + 1) % first.len()].to_array(),
                },
                Line {
                    start: second[j].to_array(),
                    end: second[(j + 1) % second.len()].to_array(),
                },
                tolerance,
            ) != SegmentCrossing::None
        })
    })
}

fn into_column(end: DVec2, dir: DVec2, polygon: &[DVec2], tolerance: Tolerance) -> Option<DVec2> {
    let (low, high) = polygon.iter().fold(
        (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
        |(low, high), point| (low.min(*point), high.max(*point)),
    );
    let centre = (low + high) * 0.5;
    let foot = DVec2::from_array(
        closest_point(
            &Curve::XLine(XLine {
                base: end.to_array(),
                direction: dir.to_array(),
            }),
            centre.to_array(),
        )
        .point,
    );
    let point = if inside_outline(foot, polygon, tolerance) {
        foot
    } else {
        centre
    };
    point.is_finite().then_some(point)
}

/// One rule for a free end: its last section-width of body meets columns,
/// then member bodies, then (for arrangements only) what is ahead.
pub(crate) fn frame_end(
    targets: &AttachTargets,
    previous: DVec3,
    end: DVec3,
    half_width: f64,
    own: Handle,
    tolerance: f64,
    extend: bool,
) -> Result<Option<FramedEnd>, StructError> {
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let (from, at) = (plan(previous), plan(end));
    let length = (at - from).length();
    if !previous.is_finite()
        || !end.is_finite()
        || !(length.is_finite()
            && half_width.is_finite()
            && half_width > 0.0
            && tolerance.is_finite()
            && tolerance >= 0.0)
    {
        return Err(StructError::Malformed);
    }
    if length <= tolerance {
        return Ok(None);
    }
    let dir = (at - from) / length;
    let polygons: Vec<Vec<DVec2>> = targets
        .outlines
        .iter()
        .map(|outline| outline.vertices.iter().map(|point| plan(*point)).collect())
        .collect();
    if polygons.iter().flatten().any(|point| !point.is_finite()) {
        return Err(StructError::Malformed);
    }
    if polygons
        .iter()
        .any(|polygon| inside_outline(at, polygon, slack))
    {
        return Ok(None);
    }
    let members: Vec<_> = lines(targets)
        .filter(|(line, _)| own.is_null() || line.handle != own)
        .flat_map(|(line, closed)| segments(&line.points, closed).map(move |(a, b)| (line, a, b)))
        .collect();
    if members.iter().any(|(member, a, b)| {
        !a.is_finite()
            || !b.is_finite()
            || !(plan(*b) - plan(*a)).length_squared().is_finite()
            || !(member.half_width.is_finite() && member.half_width >= 0.0)
    }) {
        return Err(StructError::Malformed);
    }
    if members.iter().any(|(_, a, b)| {
        polygon_edge_nearest(at, &[plan(*a), plan(*b)]).is_some_and(|(gap, _)| gap <= tolerance)
    }) {
        return Ok(None);
    }
    let cap = body(at - dir * (2.0 * half_width).min(length), at, half_width)
        .ok_or(StructError::Malformed)?;
    let framed = |point: DVec2, support: EndSupport, gap: f64| {
        if !point.is_finite() || !gap.is_finite() {
            Err(StructError::Malformed)
        } else {
            Ok(Some(FramedEnd {
                point: DVec3::new(point.x, point.y, end.z),
                support,
                gap,
            }))
        }
    };
    for (index, polygon) in polygons.iter().enumerate() {
        if polygons_touch(&cap, polygon, slack) {
            let point = into_column(at, dir, polygon, slack).ok_or(StructError::Malformed)?;
            return framed(point, EndSupport::Column(index), (point - at).length());
        }
    }
    for (member, a, b) in &members {
        let (a, b) = (plan(*a), plan(*b));
        let Some(outline) = body(a, b, member.half_width) else {
            continue;
        };
        if !polygons_touch(&cap, &outline, slack) {
            continue;
        }
        let span = b - a;
        let sine = dir.perp_dot(span) / span.length();
        let point = if sine.abs() <= 2.0_f64.to_radians().sin() {
            DVec2::from_array(
                closest_point(
                    &Curve::XLine(XLine {
                        base: a.to_array(),
                        direction: span.to_array(),
                    }),
                    at.to_array(),
                )
                .point,
            )
        } else {
            let (parameter, _) =
                line_line(at.to_array(), dir.to_array(), a.to_array(), span.to_array())
                    .ok_or(StructError::Malformed)?;
            at + dir * parameter
        };
        return framed(
            point,
            EndSupport::Beam(member.handle),
            (point - at).length(),
        );
    }
    if !extend {
        return Ok(None);
    }
    // All target points lie within this radius, so it contains every forward
    // intersection without imposing a drawing-size limit.
    let reach = polygons
        .iter()
        .flatten()
        .copied()
        .chain(members.iter().flat_map(|(_, a, b)| [plan(*a), plan(*b)]))
        .map(|point| (point - at).length())
        .fold(0.0_f64, f64::max);
    let ray_end = at + dir * reach;
    if !reach.is_finite() || !ray_end.is_finite() {
        return Err(StructError::Malformed);
    }
    let ray = Line {
        start: at.to_array(),
        end: ray_end.to_array(),
    };
    let mut best: Option<(f64, DVec2, EndSupport)> = None;
    let mut consider = |a: DVec2, b: DVec2, support: EndSupport| {
        let target = Line {
            start: a.to_array(),
            end: b.to_array(),
        };
        let parameter = match kernel_crossing(ray, target, slack) {
            SegmentCrossing::None => return,
            SegmentCrossing::Point { b, .. } => b.clamp(0.0, 1.0),
            SegmentCrossing::Overlap { b, .. } => b[0].clamp(0.0, 1.0),
        };
        let point = a + (b - a) * parameter;
        let gap = (point - at).length();
        if gap > tolerance && best.is_none_or(|(known, _, _)| gap < known) {
            best = Some((gap, point, support));
        }
    };
    for (index, polygon) in polygons.iter().enumerate() {
        for i in 0..polygon.len() {
            consider(
                polygon[i],
                polygon[(i + 1) % polygon.len()],
                EndSupport::Column(index),
            );
        }
    }
    for (member, a, b) in members {
        consider(plan(a), plan(b), EndSupport::Beam(member.handle));
    }
    let Some((gap, mut point, support)) = best else {
        return Ok(None);
    };
    // An end drawn a little short reaches what is ahead; a stub that stops in the
    // open is not run across the bay: the reach is at most twice the beam's width.
    if gap > 4.0 * half_width + tolerance {
        return Ok(None);
    }
    if let EndSupport::Column(index) = support {
        point = into_column(at, dir, &polygons[index], slack).ok_or(StructError::Malformed)?;
    }
    framed(point, support, gap)
}

fn centreline_attach(
    targets: &AttachTargets,
    cursor: DVec3,
    previous: Option<DVec3>,
    aperture: f64,
) -> Option<DVec3> {
    let plan_cursor = plan(cursor);
    // The nearest segment within reach: (distance, a, b, parameter of the foot).
    let mut best: Option<(f64, DVec3, DVec3, f64)> = None;
    for (line, closed) in lines(targets) {
        let reach = line.half_width + aperture;
        if !(reach.is_finite() && reach >= 0.0) {
            continue;
        }
        for (a, b) in segments(&line.points, closed) {
            if !finite3(a) || !finite3(b) {
                continue;
            }
            let direction = plan(b) - plan(a);
            let length_squared = direction.length_squared();
            // A zero-length segment has no direction to attach to.
            if !(length_squared > 0.0 && length_squared.is_finite()) {
                continue;
            }
            let nearest = closest_point(
                &Curve::XLine(XLine {
                    base: plan(a).to_array(),
                    direction: direction.to_array(),
                }),
                plan_cursor.to_array(),
            );
            let t = nearest.t;
            if !(0.0..=1.0).contains(&t) {
                continue;
            }
            let distance = nearest.distance;
            if !distance.is_finite() || distance > reach {
                continue;
            }
            if best.is_none_or(|(known, ..)| distance < known) {
                best = Some((distance, a, b, t));
            }
        }
    }
    let (_, a, b, t) = best?;
    let crossing =
        previous.and_then(|prev| crossing_parameter(plan(prev), plan_cursor, plan(a), plan(b)));
    let point = along(a, b, crossing.unwrap_or(t));
    finite3(point).then_some(point)
}

/// The parameter `r` in `[0, 1]` along `a`..`b` where the line from `previous`
/// through `cursor` crosses it, when the crossing lies ahead of `previous`, the
/// crossing angle is not shallow and the segment is not degenerate.
fn crossing_parameter(previous: DVec2, cursor: DVec2, a: DVec2, b: DVec2) -> Option<f64> {
    let pointer = cursor - previous;
    let segment = b - a;
    let pointer_length = pointer.length();
    let segment_length = segment.length();
    if !(pointer_length > 0.0 && segment_length > 0.0) {
        return None;
    }
    let denominator = pointer.perp_dot(segment);
    if !denominator.is_finite()
        || denominator.abs() < MIN_CROSSING_SINE * pointer_length * segment_length
    {
        return None;
    }
    let (s, r) = line_line(
        previous.to_array(),
        pointer.to_array(),
        a.to_array(),
        segment.to_array(),
    )?;
    (s.is_finite() && r.is_finite() && s > 0.0 && (0.0..=1.0).contains(&r)).then_some(r)
}

fn polygon_curve(polygon: &[DVec2]) -> Curve {
    Curve::Polyline(Polyline {
        vertices: polygon
            .iter()
            .map(|point| PolylineVertex::straight(point.to_array()))
            .collect(),
        closed: true,
    })
}

/// The distance and nearest point on the edges of the closed polygon.
fn polygon_edge_nearest(point: DVec2, polygon: &[DVec2]) -> Option<(f64, DVec2)> {
    let mut previous = *polygon.last()?;
    let edges: Vec<Curve> = polygon
        .iter()
        .map(|next| {
            let line = Curve::Line(Line {
                start: previous.to_array(),
                end: next.to_array(),
            });
            previous = *next;
            line
        })
        .collect();
    let (index, nearest) = nearest_of(&edges, point.to_array())?;
    let Curve::Line(line) = &edges[index] else {
        return None;
    };
    let (a, b) = (DVec2::from_array(line.start), DVec2::from_array(line.end));
    let direction = b - a;
    let at = if direction.x == 0.0 {
        DVec2::new(a.x, point.y.clamp(a.y.min(b.y), a.y.max(b.y)))
    } else if direction.y == 0.0 {
        DVec2::new(point.x.clamp(a.x.min(b.x), a.x.max(b.x)), a.y)
    } else {
        DVec2::from_array(nearest.point)
    };
    let distance = (point - at).length();
    (at.is_finite() && distance.is_finite()).then_some((distance, at))
}

/// The vertices of a polyline in world coordinates. They are stored in the polyline's
/// own frame, at its elevation, so a polyline drawn on a working plane is read where
/// the drawing shows it.
pub(crate) fn polyline_wcs(polyline: &LwPolyline) -> Vec<DVec3> {
    let frame = Matrix3::arbitrary_axis(polyline.normal);
    polyline
        .vertices
        .iter()
        .map(|vertex| {
            let world =
                frame * Vector3::new(vertex.location.x, vertex.location.y, polyline.elevation);
            DVec3::new(world.x, world.y, world.z)
        })
        .collect()
}

/// The straight runs of a wall centreline, each with whether it is a closed loop. An
/// arc (a non-zero bulge) is not a straight segment: it is left out, and the straight
/// runs on either side of it stay attachable, so no chord stands in for the arc. A
/// closed centreline without arcs is one loop.
pub(crate) fn wall_centrelines(polyline: &LwPolyline) -> Vec<(Vec<DVec3>, bool)> {
    let points = polyline_wcs(polyline);
    let count = points.len();
    if count < 2 {
        return Vec::new();
    }
    let bulges: Vec<f64> = polyline
        .vertices
        .iter()
        .map(|vertex| vertex.bulge)
        .collect();
    if polyline.is_closed && bulges.iter().all(|bulge| *bulge == 0.0) {
        return vec![(points, true)];
    }
    let segments = if polyline.is_closed { count } else { count - 1 };
    let mut runs = Vec::new();
    let mut current: Vec<DVec3> = Vec::new();
    for index in 0..segments {
        if bulges[index] != 0.0 {
            if current.len() >= 2 {
                runs.push((std::mem::take(&mut current), false));
            }
            current.clear();
            continue;
        }
        if current.is_empty() {
            current.push(points[index]);
        }
        current.push(points[(index + 1) % count]);
    }
    if current.len() >= 2 {
        runs.push((current, false));
    }
    runs
}

/// The quads of a wall centreline: one per segment, mitred at each vertex the
/// segments share. A segment with no plan length is left out, and its neighbours
/// meet as if it were absent; a quad with a corner that is not finite is left out.
/// No mitre limit is applied: a wall our tools stored has its corners within it.
pub(crate) fn wall_quads(line: &Centreline, closed: bool) -> Vec<Outline> {
    let half = line.half_width;
    let kept: Vec<(DVec3, DVec3, DVec2)> = segments(&line.points, closed)
        .filter_map(|(start, end)| {
            let delta = plan(end) - plan(start);
            let length = delta.length();
            (length.is_finite() && length > 0.0)
                .then(|| (start, end, DVec2::new(-delta.y, delta.x) / length))
        })
        .collect();
    let count = kept.len();
    // Both faces at a shared vertex lie half a width from each segment along the
    // mitre of the two normals; at a reversal the segment keeps its own normal, so
    // no quad is twisted.
    let offset = |own: DVec2, other: Option<DVec2>| match other {
        Some(other) if 1.0 + own.dot(other) > 1.0e-9 => {
            (own + other) * (half / (1.0 + own.dot(other)))
        }
        _ => own * half,
    };
    let moved = |point: DVec3, by: DVec2| DVec3::new(point.x + by.x, point.y + by.y, point.z);
    (0..count)
        .filter_map(|k| {
            let (start, end, normal) = kept[k];
            let wraps = closed && count > 1;
            let previous = match k {
                0 if wraps => Some(kept[count - 1].2),
                0 => None,
                _ => Some(kept[k - 1].2),
            };
            let next = if k + 1 < count {
                Some(kept[k + 1].2)
            } else if wraps {
                Some(kept[0].2)
            } else {
                None
            };
            let (at_start, at_end) = (offset(normal, previous), offset(normal, next));
            let vertices = vec![
                moved(start, at_start),
                moved(end, at_end),
                moved(end, -at_end),
                moved(start, -at_start),
            ];
            vertices.iter().all(|vertex| vertex.is_finite()).then(|| Outline {
                handle: line.handle,
                vertices,
            })
        })
        .collect()
}

/// The attach targets of a drawing: beam centrelines (MLINE vertices, half the
/// section width), wall centrelines (half the thickness; closed ones as loops) and
/// closed column outlines. Objects whose size cannot be turned into drawing units
/// are left out.
pub fn collect_targets(doc: &CadDocument) -> Result<AttachTargets, crate::structural::StructError> {
    let mut targets = AttachTargets::default();
    for entity in doc.model_space_entities() {
        let common = entity.common();
        let record = StructRecord::from_xdata(&common.extended_data)
            .ok()
            .flatten();
        match (entity, record) {
            (
                EntityType::MLine(mline),
                Some(StructRecord::Object(StructKind::Beam { width_cm, .. })),
            ) => {
                let Ok(width) = cm_to_drawing(doc, width_cm) else {
                    continue;
                };
                let points = mline
                    .vertices
                    .iter()
                    .map(|v| DVec3::new(v.position.x, v.position.y, v.position.z))
                    .collect();
                targets.centrelines.push(Centreline {
                    handle: common.handle,
                    points,
                    half_width: width / 2.0,
                });
            }
            (
                EntityType::LwPolyline(polyline),
                Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. })),
            ) => {
                let Ok(width) = cm_to_drawing(doc, thickness_cm) else {
                    continue;
                };
                for (points, closed) in wall_centrelines(polyline) {
                    let line = Centreline {
                        handle: common.handle,
                        points,
                        half_width: width / 2.0,
                    };
                    targets.walls.extend(wall_quads(&line, closed));
                    if closed {
                        targets.loops.push(line);
                    } else {
                        targets.centrelines.push(line);
                    }
                }
            }
            _ => {}
        }
    }
    for column in super::column::column_instances(doc)? {
        let elevation = match doc.get_entity(column.entity) {
            Some(EntityType::Insert(insert)) if column.nested.is_none() => {
                (Matrix3::arbitrary_axis(insert.normal) * insert.insert_point).z
            }
            _ => 0.0,
        };
        targets.outlines.push(Outline {
            handle: column.entity,
            vertices: column
                .corners
                .iter()
                .map(|p| DVec3::new(p.x, p.y, elevation))
                .collect(),
        });
    }
    Ok(targets)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn beam(points: &[(f64, f64)], half_width: f64) -> Centreline {
        Centreline {
            handle: Handle::NULL,
            points: points
                .iter()
                .map(|(x, y)| DVec3::new(*x, *y, 0.0))
                .collect(),
            half_width,
        }
    }

    fn targets(lines: Vec<Centreline>) -> AttachTargets {
        AttachTargets {
            centrelines: lines,
            ..Default::default()
        }
    }

    fn column(min: (f64, f64), max: (f64, f64)) -> Outline {
        Outline {
            handle: Handle::NULL,
            vertices: vec![
                DVec3::new(min.0, min.1, 0.0),
                DVec3::new(max.0, min.1, 0.0),
                DVec3::new(max.0, max.1, 0.0),
                DVec3::new(min.0, max.1, 0.0),
            ],
        }
    }

    fn at(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    #[test]
    fn a_bend_is_a_joint_not_an_end() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0), (10.0, 5.0)], 0.15)]);
        let hit = attach_point(&t, at(10.01, 0.0), None, 0.1).expect("attached");
        assert_eq!(hit, at(10.0, 0.0));
    }

    #[test]
    fn the_first_point_of_a_run_takes_the_perpendicular_foot() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        let hit = attach_point(&t, at(5.1, 0.1), None, 0.05).expect("attached");

        assert_eq!(hit.y, 0.0, "exactly on the centreline");
        assert!((hit.x - 5.1).abs() < 1e-12);
    }

    #[test]
    fn a_later_point_takes_the_crossing_of_the_pointer_line() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        let hit = attach_point(&t, at(5.1, 0.1), Some(at(5.0, 5.0)), 0.05).expect("attached");

        assert_eq!(hit.y, 0.0);
        assert!((hit.x - 5.0 - 0.1 * 5.0 / 4.9).abs() < 1e-9);
    }

    #[test]
    fn a_shallow_crossing_falls_back_to_the_perpendicular_foot() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        // The pointer runs almost along the beam: the crossing is too shallow.
        let hit = attach_point(&t, at(5.0, 0.1), Some(at(0.0, 0.0)), 0.05).expect("attached");

        assert_eq!(hit.y, 0.0);
    }

    #[test]
    fn a_crossing_behind_the_previous_point_is_not_taken() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        // The previous point sits just below the beam and the pointer runs away
        // from the beam, so the line through the cursor meets it behind the start.
        let hit = attach_point(&t, at(5.1, -0.15), Some(at(5.0, -0.05)), 0.05).expect("attached");

        assert_eq!(hit, at(5.1, 0.0));
    }

    #[test]
    fn the_face_of_a_beam_counts_as_its_centreline_within_half_the_width() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        // 0.1 from the centreline is inside the 0.15 half width.
        let hit = attach_point(&t, at(4.0, 0.1), None, 0.0).expect("attached");
        assert_eq!(hit, at(4.0, 0.0));
        assert!(attach_point(&t, at(4.0, 0.3), None, 0.0).is_none());
    }

    #[test]
    fn a_zero_length_segment_is_skipped_without_a_non_finite_point() {
        let t = targets(vec![beam(&[(3.0, 3.0), (3.0, 3.0), (10.0, 0.0)], 0.15)]);
        let hit = attach_point(&t, at(3.0, 3.1), None, 0.0);
        assert!(hit.is_none_or(|h| h.is_finite()));
    }

    #[test]
    fn a_beam_end_wins_over_a_column_it_lies_in() {
        let t = AttachTargets {
            centrelines: vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)],
            outlines: vec![column((-1.0, -1.0), (1.0, 1.0))],
            ..Default::default()
        };
        let hit = attach_point(&t, at(0.0, 0.0), None, 0.05).expect("attached");
        assert_eq!(hit, at(0.0, 0.0));
    }

    #[test]
    fn nothing_within_reach_is_no_attach() {
        let t = targets(vec![beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15)]);
        assert!(attach_point(&t, at(5.0, 5.0), None, 0.2).is_none());
        assert!(attach_point(&t, at(f64::NAN, 0.0), None, 0.2).is_none());
        assert!(attach_point(&t, at(5.0, 0.0), None, f64::NAN).is_none());
    }

    #[test]
    fn a_crossing_past_the_end_of_both_beams_is_on_neither_centreline_and_is_not_taken() {
        // The lines cross at (10, 0), 0.1 past the end of each beam: that point is
        // on neither centreline, so the cursor keeps the single centreline.
        let first = beam(&[(0.0, 0.0), (9.9, 0.0)], 0.15);
        let second = beam(&[(10.0, 0.1), (10.0, 5.0)], 0.15);
        for lines in [
            vec![first.clone(), second.clone()],
            vec![second.clone(), first.clone()],
        ] {
            let hit = attach_point(&targets(lines), at(9.85, 0.05), None, 0.02).expect("attached");

            assert_eq!(hit.y, 0.0);
            assert!((hit.x - 9.85).abs() < 1e-12, "{:?}", hit);
        }
    }

    #[test]
    fn parallel_beams_side_by_side_have_no_crossing() {
        let t = targets(vec![
            beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15),
            beam(&[(0.0, 0.2), (10.0, 0.2)], 0.15),
        ]);
        // Inside both bands: the nearest centreline, not a crossing.
        let hit = attach_point(&t, at(5.0, 0.09), None, 0.0).expect("attached");

        assert_eq!(hit, at(5.0, 0.0));
        let upper = attach_point(&t, at(5.0, 0.12), None, 0.0).expect("attached");
        assert_eq!(upper, at(5.0, 0.2));
        // Collinear beams that overlap are not a crossing either.
        let line = targets(vec![
            beam(&[(0.0, 0.0), (6.0, 0.0)], 0.15),
            beam(&[(4.0, 0.0), (10.0, 0.0)], 0.15),
        ]);
        let hit = attach_point(&line, at(5.0, 0.05), None, 0.0).expect("attached");
        assert_eq!(hit, at(5.0, 0.0));
    }

    #[test]
    fn a_near_parallel_pair_is_not_a_crossing() {
        // 10 degrees: below the shallow-crossing limit. Both beams are in reach of
        // the cursor and their crossing (0, 0) is within the distance bound, but it
        // is not taken.
        let angle = 10.0_f64.to_radians();
        let t = targets(vec![
            beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15),
            beam(
                &[(0.0, 0.0), (10.0 * angle.cos(), 10.0 * angle.sin())],
                0.15,
            ),
        ]);
        let hit = attach_point(&t, at(0.2, 0.02), None, 0.0).expect("attached");

        assert!(hit.is_finite());
        assert_ne!(hit, at(0.0, 0.0));
    }

    #[test]
    fn degenerate_and_non_finite_segments_never_produce_a_crossing() {
        let t = targets(vec![
            beam(&[(0.0, 0.0), (10.0, 0.0)], 0.15),
            beam(&[(5.0, 0.0), (5.0, 0.0)], 0.15),
            beam(&[(5.0, f64::NAN), (5.0, 5.0)], 0.15),
            beam(&[(5.0, f64::INFINITY), (5.0, -5.0)], 0.15),
        ]);
        let hit = attach_point(&t, at(5.1, 0.1), None, 0.02).expect("the beam is attachable");

        assert!(hit.is_finite());
        assert!(attach_point(&t, at(5.1, 0.1), None, f64::NAN).is_none());
    }

    #[test]
    fn a_polyline_in_another_frame_is_read_in_world_coordinates() {
        use codec::entities::{LwPolyline, LwVertex};
        use codec::types::Vector2;
        let mut poly = LwPolyline::new();
        poly.vertices.push(LwVertex::new(Vector2::new(1.0, 2.0)));
        // A frame whose normal is -Z: its X axis points to -X and its Y to +Y.
        poly.normal = Vector3::new(0.0, 0.0, -1.0);
        assert_eq!(polyline_wcs(&poly)[0], DVec3::new(-1.0, 2.0, 0.0));
    }

    #[test]
    fn a_wall_with_an_arc_is_attachable_only_along_its_straight_runs() {
        use codec::entities::{LwPolyline, LwVertex};
        use codec::types::Vector2;
        let mut poly = LwPolyline::new();
        for (x, y) in [(0.0, 0.0), (4.0, 0.0), (6.0, 2.0), (8.0, 0.0), (12.0, 0.0)] {
            poly.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        // The arc runs from (4, 0) to (6, 2): no chord stands in for it.
        poly.vertices[1].bulge = 0.5;
        let runs = wall_centrelines(&poly);
        assert_eq!(runs.len(), 2, "one run on each side of the arc");
        assert_eq!(
            runs[0],
            (
                vec![DVec3::new(0.0, 0.0, 0.0), DVec3::new(4.0, 0.0, 0.0)],
                false
            )
        );
        assert_eq!(
            runs[1],
            (
                vec![
                    DVec3::new(6.0, 2.0, 0.0),
                    DVec3::new(8.0, 0.0, 0.0),
                    DVec3::new(12.0, 0.0, 0.0),
                ],
                false
            )
        );
    }
}
