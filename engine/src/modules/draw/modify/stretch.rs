// Stretch tool — ribbon definition + interactive command.
//
// Command:  STRETCH (SS)
//   Workflow:
//     1. Pick first corner of the crossing window (right-to-left = crossing).
//     2. Pick second corner.
//     3. Pick base point.
//     4. Pick new point → stretches only vertices inside the crossing window.
//
//   Entity behaviour (AutoCAD):
//     Line        : move start if inside, move end if inside, move both if both inside.
//     LwPolyline  : move each vertex independently.
//     Polyline/P2D: move each vertex independently.
//     Circle / Ellipse : move the whole entity if its center is inside the window.
//     Arc         : move the endpoints that are inside; with both inside the whole
//                   arc moves, with one inside the arc is redrawn through the moved
//                   endpoint keeping its bulge (included angle).
//     Spline      : move each control point and fit point that is inside.
//     Insert      : move the whole entity if its insertion point is inside.
//     Objects with no stretch points: move whole when fully enclosed.
//
// `stretch_entity` is the one rule for the curve entities above. The commit and
// the preview both call it, so the preview is the committed geometry.

use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use kernel::geom2d::BulgeArc;
use std::collections::HashSet;
use std::f64::consts::TAU;

use crate::command::{CadCommand, CmdResult};
use crate::modules::draw::fence::FencePick;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

/// One area a STRETCH is drawn with: the points inside it move. A crossing
/// window is a rectangle; a crossing polygon (CP) is the closed path picked
/// point by point.
#[derive(Clone, Debug, PartialEq)]
pub enum StretchRegion {
    /// A crossing window: selects what it touches, and moves the points inside it.
    Window { min: DVec3, max: DVec3 },
    /// An enclosing window (W): selects only what lies wholly inside it.
    Enclosed { min: DVec3, max: DVec3 },
    Polygon(Vec<[f64; 2]>),
}

impl StretchRegion {
    /// Whether the plan point `(x, y)` lies inside the area; a point on its
    /// edge counts as inside.
    pub fn contains_xy(&self, x: f64, y: f64) -> bool {
        match self {
            StretchRegion::Window { min, max } | StretchRegion::Enclosed { min, max } => {
                x >= min.x && x <= max.x && y >= min.y && y <= max.y
            }
            StretchRegion::Polygon(points) => polygon_contains(points, x, y),
        }
    }
}

/// Even-odd containment of `(x, y)` in the closed polygon `points`.
fn polygon_contains(points: &[[f64; 2]], x: f64, y: f64) -> bool {
    if points.len() < 3 {
        return false;
    }
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let [xi, yi] = points[i];
        let [xj, yj] = points[j];
        // On an edge: the cross product vanishes and the point lies in the box.
        let (ex, ey) = (xj - xi, yj - yi);
        let cross = ex * (y - yi) - ey * (x - xi);
        let scale = ex.hypot(ey).max(1.0);
        if cross.abs() <= 1e-12 * scale * scale
            && x >= xi.min(xj) - 1e-12
            && x <= xi.max(xj) + 1e-12
            && y >= yi.min(yj) - 1e-12
            && y <= yi.max(yj) + 1e-12
        {
            return true;
        }
        if (yi > y) != (yj > y) && x < ex * (y - yi) / ey + xi {
            inside = !inside;
        }
        j = i;
    }
    inside
}

/// Whether the plan point `(x, y)` lies inside one of the regions.
fn inside_regions(regions: &[StretchRegion], x: f64, y: f64) -> bool {
    regions.iter().any(|region| region.contains_xy(x, y))
}

/// Whether the world point lies inside one of the windows, in 3D: a window
/// without a Z range takes any Z. Points on a window edge count as inside.
pub fn point_in_stretch_windows(regions: &[StretchRegion], point: DVec3) -> bool {
    const EPS: f64 = 1.0e-9;
    regions.iter().any(|region| match region {
        StretchRegion::Window { min, max } | StretchRegion::Enclosed { min, max } => {
            point.x >= min.x - EPS
                && point.x <= max.x + EPS
                && point.y >= min.y - EPS
                && point.y <= max.y + EPS
                && point.z >= min.z - EPS
                && point.z <= max.z + EPS
        }
        StretchRegion::Polygon(_) => region.contains_xy(point.x, point.y),
    })
}

/// Whether an entity's drawn wires have a vertex, or a centre, insertion or node
/// anchor, inside one of the windows: the test that selects an entity for STRETCH.
pub fn stretch_touches(wires: &[WireModel], regions: &[StretchRegion]) -> bool {
    use crate::scene::model::wire_model::SnapHint;
    wires.iter().any(|wire| {
        wire.key_vertices
            .iter()
            .any(|point| point_in_stretch_windows(regions, DVec3::from_array(*point)))
            || wire.snap_pts.iter().any(|(point, hint)| {
                matches!(hint, SnapHint::Center | SnapHint::Insertion | SnapHint::Node)
                    && point_in_stretch_windows(regions, *point)
            })
    })
}

fn translated(point: Vector3, delta: DVec3) -> Vector3 {
    Vector3::new(point.x + delta.x, point.y + delta.y, point.z + delta.z)
}

/// Moves `point` by `delta` when its plan position is inside the regions.
fn move_if_inside(point: &mut Vector3, regions: &[StretchRegion], delta: DVec3) -> bool {
    if inside_regions(regions, point.x, point.y) {
        *point = translated(*point, delta);
        true
    } else {
        false
    }
}

/// The moved anchor of an entity that moves whole by its one insertion point or
/// location: `Some` only when the anchor is inside the regions.
fn moved_anchor(anchor: Vector3, regions: &[StretchRegion], delta: DVec3) -> Option<Vector3> {
    inside_regions(regions, anchor.x, anchor.y).then(|| translated(anchor, delta))
}

/// Whether STRETCH moves this kind of entity by its defining points. The others
/// are left unchanged, and the command reports the ones a window touches.
pub fn stretch_supports(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::Point(_)
            | EntityType::Line(_)
            | EntityType::Polyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Polyline3D(_)
            | EntityType::LwPolyline(_)
            | EntityType::Arc(_)
            | EntityType::Circle(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_)
            | EntityType::Insert(_)
            | EntityType::Text(_)
            | EntityType::MText(_)
            | EntityType::AttributeDefinition(_)
            | EntityType::AttributeEntity(_)
            | EntityType::Hatch(_)
            | EntityType::MultiLeader(_)
            | EntityType::Underlay(_)
            | EntityType::Shape(_)
            | EntityType::Ole2Frame(_)
            | EntityType::Light(_)
            | EntityType::SectionSymbol(_)
            | EntityType::ViewBorder(_)
            | EntityType::Table(_)
            | EntityType::Tolerance(_)
            | EntityType::Wipeout(_)
            | EntityType::RasterImage(_)
            | EntityType::Solid(_)
            | EntityType::Face3D(_)
            | EntityType::Leader(_)
            | EntityType::Viewport(_)
            | EntityType::Dimension(_)
    )
}

fn whole_object_bounds(entity: &EntityType) -> Option<([f64; 3], [f64; 3])> {
    if let EntityType::Hatch(hatch) = entity {
        let plane = crate::entities::curve::ocs_plane(hatch.normal, hatch.elevation);
        let mut low = [f64::INFINITY; 3];
        let mut high = [f64::NEG_INFINITY; 3];
        for edge in hatch.paths.iter().flat_map(|path| &path.edges) {
            let curve = crate::entities::hatch::edge_curve(edge)?;
            let (lo, hi) = kernel::space::PlanarCurve::new(plane, curve).bounds()?;
            for axis in 0..3 {
                low[axis] = low[axis].min(lo[axis]);
                high[axis] = high[axis].max(hi[axis]);
            }
        }
        return low
            .iter()
            .chain(high.iter())
            .all(|value| value.is_finite())
            .then_some((low, high));
    }
    let bounds = crate::scene::convert::tess::entity_bounds(entity);
    bounds.0.iter().chain(bounds.1.iter())
        .all(|value| value.is_finite()).then_some(bounds)
}

/// The entity STRETCH makes from `entity` by `delta`, moving its defining points
/// that lie in a crossing window. This is the one rule the commit and the preview
/// both use. `None` when nothing moves, when the kind is not stretched (see
/// [`stretch_supports`]), or when a polyline's plane is not plan-readable.
pub fn stretch_entity(
    entity: &EntityType,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<EntityType> {
    if !delta.is_finite() {
        return None;
    }
    // These objects have no independently stretchable vertices. An enclosed
    // object moves through its existing transform owner; a crossing alone does not.
    if matches!(
        entity,
        EntityType::Hatch(_) | EntityType::MultiLeader(_)
            | EntityType::Point(_) | EntityType::Underlay(_)
            | EntityType::Shape(_) | EntityType::Ole2Frame(_) | EntityType::Light(_)
            | EntityType::SectionSymbol(_) | EntityType::ViewBorder(_)
    ) {
        if matches!(entity, EntityType::Hatch(hatch) if hatch.is_associative) {
            return None;
        }
        let (lo, hi) = whole_object_bounds(entity)?;
        if !regions.iter().any(|region| {
            [lo[0], hi[0]].into_iter().all(|x| {
                [lo[1], hi[1]].into_iter().all(|y| region.contains_xy(x, y))
            })
        }) {
            return None;
        }
        let mut moved = entity.clone();
        crate::scene::view::dispatch::apply_transform(
            &mut moved,
            &crate::command::EntityTransform::Translate(delta),
        );
        whole_object_bounds(&moved)?;
        return Some(moved);
    }
    match entity {
        EntityType::Line(line) => stretch_line(line, regions, delta).map(EntityType::Line),
        EntityType::Polyline(polyline) => {
            stretch_polyline(polyline, regions, delta).map(EntityType::Polyline)
        }
        EntityType::Polyline2D(polyline) => {
            stretch_heavy_polyline(polyline, regions, delta).map(EntityType::Polyline2D)
        }
        EntityType::Polyline3D(polyline) => {
            stretch_polyline3d(polyline, regions, delta).map(EntityType::Polyline3D)
        }
        EntityType::LwPolyline(polyline) => {
            stretch_lwpolyline_in_plan(polyline, regions, delta).map(EntityType::LwPolyline)
        }
        EntityType::Circle(circle) => stretch_circle(circle, regions, delta).map(EntityType::Circle),
        EntityType::Ellipse(ellipse)
            if inside_regions(regions, ellipse.center.x, ellipse.center.y) =>
        {
            let mut moved = ellipse.clone();
            moved.center = translated(ellipse.center, delta);
            Some(EntityType::Ellipse(moved))
        }
        EntityType::Arc(arc) => stretch_arc(arc, regions, delta).map(EntityType::Arc),
        EntityType::Spline(spline) => {
            stretch_spline(spline, regions, delta).map(EntityType::Spline)
        }
        EntityType::Insert(insert) => {
            if !inside_regions(regions, insert.insert_point.x, insert.insert_point.y) {
                return None;
            }
            let mut moved = entity.clone();
            crate::scene::view::dispatch::apply_transform(
                &mut moved,
                &crate::command::EntityTransform::Translate(delta),
            );
            Some(moved)
        }
        EntityType::Text(text) => {
            use codec::entities::text::{TextHorizontalAlignment as H, TextVerticalAlignment as V};
            let mut moved = text.clone();
            let two_points = matches!(text.horizontal_alignment, H::Fit | H::Aligned);
            let nondefault = text.horizontal_alignment != H::Left || text.vertical_alignment != V::Baseline;
            let hit = if two_points {
                let first = move_if_inside(&mut moved.insertion_point, regions, delta);
                let second = moved.alignment_point.as_mut().is_some_and(|p| move_if_inside(p, regions, delta));
                first || second
            } else {
                let anchor = if nondefault { text.alignment_point.unwrap_or(text.insertion_point) } else { text.insertion_point };
                if inside_regions(regions, anchor.x, anchor.y) {
                    moved.insertion_point = translated(text.insertion_point, delta);
                    if nondefault { moved.alignment_point = text.alignment_point.map(|p| translated(p, delta)); }
                    true
                } else { false }
            };
            hit.then_some(EntityType::Text(moved))
        }
        EntityType::AttributeEntity(attribute) => {
            use codec::entities::attribute_definition::{HorizontalAlignment as H, VerticalAlignment as V};
            let mut moved = attribute.clone();
            let two_points = matches!(attribute.horizontal_alignment, H::Fit | H::Aligned);
            let nondefault = attribute.horizontal_alignment != H::Left || attribute.vertical_alignment != V::Baseline;
            let hit = if two_points {
                let first = move_if_inside(&mut moved.insertion_point, regions, delta);
                let second = move_if_inside(&mut moved.alignment_point, regions, delta);
                first || second
            } else {
                let anchor = if nondefault { attribute.alignment_point } else { attribute.insertion_point };
                if inside_regions(regions, anchor.x, anchor.y) {
                    use codec::Entity;
                    moved.translate(Vector3::new(delta.x, delta.y, delta.z));
                    true
                } else { false }
            };
            hit.then_some(EntityType::AttributeEntity(moved))
        }
        EntityType::MText(text) => moved_anchor(text.insertion_point, regions, delta).map(|p| {
            let mut moved = text.clone();
            moved.insertion_point = p;
            EntityType::MText(moved)
        }),
        EntityType::AttributeDefinition(attdef) => {
            moved_anchor(attdef.insertion_point, regions, delta).map(|p| {
                let mut moved = attdef.clone();
                moved.insertion_point = p;
                EntityType::AttributeDefinition(moved)
            })
        }
        EntityType::Table(table) => moved_anchor(table.insertion_point, regions, delta).map(|p| {
            let mut moved = table.clone();
            moved.insertion_point = p;
            EntityType::Table(moved)
        }),
        EntityType::Tolerance(tolerance) => {
            moved_anchor(tolerance.insertion_point, regions, delta).map(|p| {
                let mut moved = tolerance.clone();
                moved.insertion_point = p;
                EntityType::Tolerance(moved)
            })
        }
        EntityType::Wipeout(wipeout) => moved_anchor(wipeout.insertion_point, regions, delta).map(|p| {
            let mut moved = wipeout.clone();
            moved.insertion_point = p;
            EntityType::Wipeout(moved)
        }),
        EntityType::RasterImage(image) => {
            moved_anchor(image.insertion_point, regions, delta).map(|p| {
                let mut moved = image.clone();
                moved.insertion_point = p;
                EntityType::RasterImage(moved)
            })
        }
        EntityType::Solid(solid) => {
            let mut moved = solid.clone();
            let hit = [
                &mut moved.first_corner,
                &mut moved.second_corner,
                &mut moved.third_corner,
                &mut moved.fourth_corner,
            ]
            .into_iter()
            .fold(false, |hit, corner| move_if_inside(corner, regions, delta) | hit);
            hit.then_some(EntityType::Solid(moved))
        }
        EntityType::Face3D(face) => {
            let mut moved = face.clone();
            let hit = [
                &mut moved.first_corner,
                &mut moved.second_corner,
                &mut moved.third_corner,
                &mut moved.fourth_corner,
            ]
            .into_iter()
            .fold(false, |hit, corner| move_if_inside(corner, regions, delta) | hit);
            hit.then_some(EntityType::Face3D(moved))
        }
        EntityType::Leader(leader) => {
            let mut moved = leader.clone();
            let hit = moved
                .vertices
                .iter_mut()
                .fold(false, |hit, vertex| move_if_inside(vertex, regions, delta) | hit);
            hit.then_some(EntityType::Leader(moved))
        }
        EntityType::Viewport(viewport) => {
            let mut moved = viewport.clone();
            let hit = regions.iter().any(|region| {
                crate::entities::viewport::stretch_where(
                    &mut moved,
                    &|x, y| region.contains_xy(x, y),
                    delta,
                )
            });
            hit.then_some(EntityType::Viewport(moved))
        }
        EntityType::Dimension(dimension) => {
            stretch_dimension(dimension, regions, delta).map(EntityType::Dimension)
        }
        _ => None,
    }
}

/// A LINE: each endpoint inside the window moves by the displacement.
fn stretch_line(
    line: &codec::entities::Line,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Line> {
    let mut moved = line.clone();
    let start = move_if_inside(&mut moved.start, regions, delta);
    let end = move_if_inside(&mut moved.end, regions, delta);
    (start || end).then_some(moved)
}

/// A POLYLINE (heavy 3D): each vertex inside the window moves by the full
/// displacement, Z included.
fn stretch_polyline(
    polyline: &codec::entities::Polyline,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Polyline> {
    let mut moved = polyline.clone();
    let hit = moved
        .vertices
        .iter_mut()
        .fold(false, |hit, vertex| move_if_inside(&mut vertex.location, regions, delta) | hit);
    hit.then_some(moved)
}

/// A 3D POLYLINE: each vertex inside the window moves by the full displacement.
fn stretch_polyline3d(
    polyline: &codec::entities::Polyline3D,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Polyline3D> {
    let mut moved = polyline.clone();
    let hit = moved
        .vertices
        .iter_mut()
        .fold(false, |hit, vertex| move_if_inside(&mut vertex.position, regions, delta) | hit);
    hit.then_some(moved)
}

/// The plane a 2D polyline's vertices lie on (a heavy POLYLINE or a LWPOLYLINE),
/// when its normal is +/-Z so that plan view shows it true. `None` for any other
/// normal: STRETCH refuses it.
pub fn plan_readable_plane(normal: Vector3, elevation: f64) -> Option<kernel::space::Plane> {
    let n = normal;
    (n.x.abs() <= 1e-12 && n.y.abs() <= 1e-12 && n.z.abs() > 1e-12)
        .then(|| crate::entities::curve::ocs_plane(normal, elevation))
}

/// Where each vertex inside the window goes, as (index, new OCS position). The
/// vertices are read in world plan coordinates through `plane`, and the plan
/// displacement is applied there. They all share the plane's elevation, so the
/// Z of the displacement does not apply. Every new position is computed before
/// any vertex changes. `None` when a position is not finite.
fn plan_vertex_moves(
    plane: &kernel::space::Plane,
    locations: impl Iterator<Item = [f64; 2]>,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<Vec<(usize, [f64; 2])>> {
    let mut moves = Vec::new();
    for (index, location) in locations.enumerate() {
        let world = plane.point_at(location);
        if inside_regions(regions, world[0], world[1]) {
            let target = plane.project([
                world[0] + delta.x,
                world[1] + delta.y,
                world[2],
            ])?;
            moves.push((index, [target[0], target[1]]));
        }
    }
    Some(moves)
}

/// A heavy 2D POLYLINE: its vertices move in plan through its plane. `None` when
/// the plane is not plan-readable or no vertex is inside.
fn stretch_heavy_polyline(
    polyline: &codec::entities::Polyline2D,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Polyline2D> {
    let plane = plan_readable_plane(polyline.normal, polyline.elevation)?;
    let moves = plan_vertex_moves(
        &plane,
        polyline.vertices.iter().map(|v| [v.location.x, v.location.y]),
        regions,
        delta,
    )?;
    if moves.is_empty() {
        return None;
    }
    let mut moved = polyline.clone();
    for (index, [x, y]) in moves {
        moved.vertices[index].location.x = x;
        moved.vertices[index].location.y = y;
    }
    Some(moved)
}

/// The LWPOLYLINE counterpart of [`stretch_heavy_polyline`]: its vertices move
/// through its own plane, so its normal, elevation and bulges are kept.
fn stretch_lwpolyline_in_plan(
    polyline: &codec::entities::LwPolyline,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::LwPolyline> {
    let plane = plan_readable_plane(polyline.normal, polyline.elevation)?;
    let moves = plan_vertex_moves(
        &plane,
        polyline.vertices.iter().map(|v| [v.location.x, v.location.y]),
        regions,
        delta,
    )?;
    if moves.is_empty() {
        return None;
    }
    let mut moved = polyline.clone();
    for (index, [x, y]) in moves {
        moved.vertices[index].location.x = x;
        moved.vertices[index].location.y = y;
    }
    Some(moved)
}

/// A DIMENSION: every definition point inside the window moves, and the stored
/// measurement is refreshed from the moved points.
fn stretch_dimension(
    dimension: &codec::entities::Dimension,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Dimension> {
    use codec::entities::Dimension;
    let mut moved = dimension.clone();
    let mut stretched = false;
    match &mut moved {
        Dimension::Linear(d) => {
            stretched |= move_if_inside(&mut d.first_point, regions, delta);
            stretched |= move_if_inside(&mut d.second_point, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Aligned(d) => {
            stretched |= move_if_inside(&mut d.first_point, regions, delta);
            stretched |= move_if_inside(&mut d.second_point, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Radius(d) => {
            stretched |= move_if_inside(&mut d.angle_vertex, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Diameter(d) => {
            stretched |= move_if_inside(&mut d.angle_vertex, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Angular2Ln(d) => {
            stretched |= move_if_inside(&mut d.angle_vertex, regions, delta);
            stretched |= move_if_inside(&mut d.first_point, regions, delta);
            stretched |= move_if_inside(&mut d.second_point, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Angular3Pt(d) => {
            stretched |= move_if_inside(&mut d.angle_vertex, regions, delta);
            stretched |= move_if_inside(&mut d.first_point, regions, delta);
            stretched |= move_if_inside(&mut d.second_point, regions, delta);
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
        }
        Dimension::Ordinate(d) => {
            stretched |= move_if_inside(&mut d.feature_location, regions, delta);
            stretched |= move_if_inside(&mut d.leader_endpoint, regions, delta);
        }
        Dimension::Arc(d) => {
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
            stretched |= move_if_inside(&mut d.first_extension_point, regions, delta);
            stretched |= move_if_inside(&mut d.second_extension_point, regions, delta);
            stretched |= move_if_inside(&mut d.center_point, regions, delta);
            if d.has_leader {
                stretched |= move_if_inside(&mut d.first_leader_point, regions, delta);
                stretched |= move_if_inside(&mut d.second_leader_point, regions, delta);
            }
        }
        Dimension::LargeRadial(d) => {
            stretched |= move_if_inside(&mut d.definition_point, regions, delta);
            stretched |= move_if_inside(&mut d.chord_point, regions, delta);
            stretched |= move_if_inside(&mut d.override_center, regions, delta);
            stretched |= move_if_inside(&mut d.jog_point, regions, delta);
        }
    }
    // Pinned text follows too; the zero sentinel means "auto placement" and must
    // not be captured by a window that happens to cover the origin.
    let text = moved.base().text_middle_point;
    if text.x * text.x + text.y * text.y + text.z * text.z > 1e-16 {
        let mut text = text;
        if move_if_inside(&mut text, regions, delta) {
            moved.base_mut().text_middle_point = text;
            stretched = true;
        }
    }
    if !stretched {
        return None;
    }
    moved.base_mut().actual_measurement = moved.measurement();
    Some(moved)
}

/// The OCS centre and elevation of a point on an arc's or circle's plane, after a
/// move: plan position from the plane, elevation along its normal.
fn ocs_centre_at(plane: &kernel::space::Plane, world: [f64; 3]) -> Option<Vector3> {
    let uv = plane.project(world)?;
    let normal = plane.normal()?;
    let elevation = world[0] * normal[0] + world[1] * normal[1] + world[2] * normal[2];
    Some(Vector3::new(uv[0], uv[1], elevation))
}

/// Circle rule: the window tests the world centre, which the circle's OCS centre
/// gives through its own plane (a negative-extrusion circle is not at its OCS
/// coordinates in world). The moved centre is stored back in that OCS.
fn stretch_circle(
    circle: &codec::entities::Circle,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Circle> {
    let plane = crate::entities::curve::ocs_plane(circle.normal, circle.center.z);
    let world = plane.point_at([circle.center.x, circle.center.y]);
    if !inside_regions(regions, world[0], world[1]) {
        return None;
    }
    let mut moved = circle.clone();
    moved.center = ocs_centre_at(
        &plane,
        [world[0] + delta.x, world[1] + delta.y, world[2] + delta.z],
    )?;
    Some(moved)
}

/// Arc rule: endpoints decide, in the arc's own plane. Both inside, the arc
/// translates. One inside, that endpoint moves and the arc is redrawn through it
/// with the same included angle (so the same shape up to scale). The displacement
/// component along the normal is dropped for a partial stretch, since the arc must
/// stay in its plane. The centre alone does not move an arc.
fn stretch_arc(
    arc: &codec::entities::Arc,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Arc> {
    let plane = crate::entities::curve::ocs_plane(arc.normal, arc.center.z);
    let (cx, cy, radius) = (arc.center.x, arc.center.y, arc.radius);
    // Endpoints in the arc's OCS, and their world positions for the window test.
    let at = |angle: f64| [cx + radius * angle.cos(), cy + radius * angle.sin()];
    let (start_uv, end_uv) = (at(arc.start_angle), at(arc.end_angle));
    let (start_world, end_world) = (plane.point_at(start_uv), plane.point_at(end_uv));
    let start_in = inside_regions(regions, start_world[0], start_world[1]);
    let end_in = inside_regions(regions, end_world[0], end_world[1]);
    if !start_in && !end_in {
        return None;
    }
    let mut moved = arc.clone();
    if start_in && end_in {
        let centre = plane.point_at([cx, cy]);
        moved.center = ocs_centre_at(
            &plane,
            [centre[0] + delta.x, centre[1] + delta.y, centre[2] + delta.z],
        )?;
        return Some(moved);
    }
    let sweep = (arc.end_angle - arc.start_angle).rem_euclid(TAU);
    let moved_uv = |world: [f64; 3]| {
        plane.project([world[0] + delta.x, world[1] + delta.y, world[2] + delta.z])
    };
    let new_start = if start_in { moved_uv(start_world)? } else { start_uv };
    let new_end = if end_in { moved_uv(end_world)? } else { end_uv };
    // A bulge of tan(sweep / 4) is the included angle; the OCS arc from the moved
    // start to the moved end with that bulge is the stretched arc, CCW in its
    // plane as every OCS arc is.
    let shape = BulgeArc::from_bulge(new_start, new_end, (sweep / 4.0).tan())?;
    moved.center = Vector3::new(shape.center[0], shape.center[1], arc.center.z);
    moved.radius = shape.radius;
    moved.start_angle = shape.start_angle.rem_euclid(TAU);
    moved.end_angle = (shape.start_angle + shape.sweep).rem_euclid(TAU);
    Some(moved)
}

/// Spline rule: every control point and fit point inside the window moves by
/// the displacement; the rest stay, so the curve is what the commit writes.
fn stretch_spline(
    spline: &codec::entities::Spline,
    regions: &[StretchRegion],
    delta: DVec3,
) -> Option<codec::entities::Spline> {
    let mut moved = spline.clone();
    let mut changed = false;
    for point in moved
        .control_points
        .iter_mut()
        .chain(moved.fit_points.iter_mut())
    {
        if inside_regions(regions, point.x, point.y) {
            *point = translated(*point, delta);
            changed = true;
        }
    }
    changed.then_some(moved)
}

/// The entities of `handles` that [`stretch_supports`] stretches, cloned. A command
/// needs them to preview what its commit will produce.
pub fn stretch_sources(document: &codec::CadDocument, handles: &[Handle]) -> Vec<EntityType> {
    handles
        .iter()
        .filter_map(|handle| document.get_entity(*handle))
        .filter(|entity| stretch_supports(entity))
        .cloned()
        .collect()
}

// ── Ribbon definition ──────────────────────────────────────────────────────

pub fn tool() -> ToolDef {
    ToolDef {
        id: "STRETCH",
        label: "Stretch",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/stretch.svg")),
        event: ModuleEvent::Command("STRETCH".to_string()),
    }
}

// ── Command implementation ─────────────────────────────────────────────────

/// AutoCAD's STRETCH selection prompt, printed before the first object is chosen.
const STRETCH_HEADER: &str = "Select objects to stretch by crossing-window or crossing-polygon...";
const SELECT_PROMPT: &str = "Select objects:";

enum Step {
    /// Selection stage: a crossing-window corner, CP, or Enter.
    WindowCorner1,
    /// Waiting for the opposite corner of a crossing window.
    WindowCorner2(DVec3),
    /// CPolygon: the vertices picked so far; Enter closes the polygon.
    Polygon(Vec<[f64; 2]>),
    /// Waiting for the base point of the displacement (or D for a typed one).
    Base,
    /// After D: waiting for the displacement vector.
    Displacement,
    /// Waiting for the second point of the displacement.
    Target {
        base: DVec3,
    },
}

pub struct StretchCommand {
    handles: Vec<Handle>,
    wire_models: Vec<WireModel>,
    /// Independent crossing windows and polygons accumulated during the selection stage.
    regions: Vec<StretchRegion>,
    step: Step,
    /// Entities STRETCH moves by their defining points (see [`stretch_entity`]),
    /// so the preview shows the geometry the commit writes.
    sources: Vec<EntityType>,
    /// The wire hook hands its moved copies to the host's tessellation hook.
    preview_moved: std::cell::RefCell<Option<(DVec3, Vec<EntityType>)>>,
    /// The kind of the next window as typed: `Some(true)` for W (enclosing),
    /// `Some(false)` for C (crossing). `None` when no keyword was typed, and the
    /// corner order decides: a window drawn left to right encloses.
    window_mode: Option<bool>,
    /// C or W was typed, so the next picks are corners and the prompt asks for them.
    corner_keyword: bool,
    /// The selection the command began with. Crossing windows replace the live
    /// selection with their feedback, so the undo step of the whole STRETCH
    /// restores this instead of that feedback selection.
    selection_before: Vec<Handle>,
}

#[cfg(test)]
thread_local! {
    pub(crate) static PREVIEW_SOURCE_CLONES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

impl StretchCommand {
    pub fn new(handles: Vec<Handle>, wire_models: Vec<WireModel>) -> Self {
        Self {
            selection_before: handles.clone(),
            handles,
            wire_models,
            regions: Vec::new(),
            sources: Vec::new(),
            preview_moved: std::cell::RefCell::new(None),
            step: Step::WindowCorner1,
            window_mode: None,
            corner_keyword: false,
        }
    }

    /// A selection made by a crossing window before the command: that window
    /// marks what moves, so the command goes straight to the base point.
    pub fn preselected(
        handles: Vec<Handle>,
        wire_models: Vec<WireModel>,
        window: StretchRegion,
    ) -> Self {
        Self {
            selection_before: handles.clone(),
            handles,
            wire_models,
            regions: vec![window],
            sources: Vec::new(),
            preview_moved: std::cell::RefCell::new(None),
            window_mode: None,
            corner_keyword: false,
            step: Step::Base,
        }
    }

    /// Continue gathering crossing windows and polygons after the host has
    /// resolved the entities touched by the latest one. `selection_before` is the
    /// selection the command began with, carried from the command it continues.
    pub fn with_windows(
        handles: Vec<Handle>,
        wire_models: Vec<WireModel>,
        regions: Vec<StretchRegion>,
        selection_before: Vec<Handle>,
    ) -> Self {
        Self {
            handles,
            wire_models,
            regions,
            step: Step::WindowCorner1,
            sources: Vec::new(),
            preview_moved: std::cell::RefCell::new(None),
            window_mode: None,
            corner_keyword: false,
            selection_before,
        }
    }

    /// The selection's stretch sources (see [`stretch_sources`]), so the
    /// preview of an arc, circle, ellipse or spline is the committed geometry.
    pub fn with_sources(mut self, sources: Vec<EntityType>) -> Self {
        self.sources = sources;
        *self.preview_moved.get_mut() = None;
        self
    }

    /// The entities this STRETCH moves by `delta`, exactly as its commit writes
    /// them (one rule, [`stretch_entity`]). A dimension's baked picture is left
    /// out of the moved copy, so the preview is drawn live from its points as
    /// the committed dimension is.
    fn moved_entities(&self, delta: DVec3) -> Vec<EntityType> {
        self.sources
            .iter()
            .filter_map(|source| stretch_entity(source, &self.regions, delta))
            .map(|mut moved| {
                #[cfg(test)]
                PREVIEW_SOURCE_CLONES.with(|count| count.set(count.get() + 1));
                if let EntityType::Dimension(dimension) = &mut moved {
                    dimension.base_mut().block_name.clear();
                }
                moved
            })
            .collect()
    }

    /// A window enclosing every vertex of the current selection, or `None`
    /// when nothing is selected. Padded so a vertex exactly on the boundary
    /// counts as inside rather than depending on the comparison's edge.
    fn selection_bounds(&self) -> Option<(DVec3, DVec3)> {
        let mut min = DVec3::splat(f64::INFINITY);
        let mut max = DVec3::splat(f64::NEG_INFINITY);
        let mut any = false;
        for wire in &self.wire_models {
            for index in 0..wire.points.len() {
                let point = wire_point(wire, index);
                if !point.is_finite() {
                    continue;
                }
                min = min.min(point);
                max = max.max(point);
                any = true;
            }
        }
        if !any {
            return None;
        }
        let pad = (max - min).length().max(1.0) * 1e-6;
        Some((min - DVec3::splat(pad), max + DVec3::splat(pad)))
    }
}

/// A wire vertex rebuilt from its double-single halves.
fn wire_point(wire: &WireModel, index: usize) -> DVec3 {
    let high = wire.points[index];
    let low = wire.points_low.get(index).copied().unwrap_or([0.0; 3]);
    DVec3::new(
        high[0] as f64 + low[0] as f64,
        high[1] as f64 + low[1] as f64,
        high[2] as f64 + low[2] as f64,
    )
}

impl CadCommand for StretchCommand {
    fn name(&self) -> &'static str {
        "STRETCH"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::WindowCorner1 => {
                if self.corner_keyword {
                    "Specify first corner:".to_string()
                } else if self.regions.is_empty() && self.handles.is_empty() {
                    format!("{STRETCH_HEADER}\n{SELECT_PROMPT}")
                } else {
                    SELECT_PROMPT.to_string()
                }
            }
            Step::WindowCorner2(_) => "Specify opposite corner:".to_string(),
            Step::Polygon(points) => {
                if points.is_empty() {
                    "First polygon point or pick/drag cursor:".to_string()
                } else {
                    "Specify endpoint of line or [Undo]:".to_string()
                }
            }
            Step::Base => "Specify base point or [Displacement]:".to_string(),
            Step::Displacement => "Specify displacement:".to_string(),
            Step::Target { .. } => {
                "Specify second point or <use first point as displacement>:".to_string()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.step {
            Step::WindowCorner1 => vec![
                CmdOption::new("Window", "W"),
                CmdOption::new("Crossing", "C"),
                CmdOption::new("CPolygon", "CP"),
            ],
            Step::Base => vec![CmdOption::new("Displacement", "D")],
            _ => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, Step::WindowCorner1 | Step::Base | Step::Polygon(_))
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::WindowCorner1 | Step::Base)
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let answer = text.trim().to_uppercase();
        let at_selection = matches!(self.step, Step::WindowCorner1);
        let at_base = matches!(self.step, Step::Base);
        let in_polygon = matches!(self.step, Step::Polygon(_));
        if at_selection && matches!(answer.as_str(), "CP" | "CPOLYGON") {
            self.step = Step::Polygon(Vec::new());
            return Some(CmdResult::NeedPoint);
        }
        if at_selection && matches!(answer.as_str(), "W" | "WINDOW") {
            self.window_mode = Some(true);
            self.corner_keyword = true;
            return Some(CmdResult::NeedPoint);
        }
        if at_selection && matches!(answer.as_str(), "C" | "CROSSING") {
            self.window_mode = Some(false);
            self.corner_keyword = true;
            return Some(CmdResult::NeedPoint);
        }
        if at_base && matches!(answer.as_str(), "D" | "DISPLACEMENT") {
            self.step = Step::Displacement;
            return Some(CmdResult::NeedPoint);
        }
        if in_polygon && matches!(answer.as_str(), "U" | "UNDO") {
            if let Step::Polygon(points) = &mut self.step {
                points.pop();
            }
            return Some(CmdResult::NeedPoint);
        }
        None
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Step::WindowCorner1 => {
                self.step = Step::WindowCorner2(pt);
                CmdResult::NeedPoint
            }
            Step::WindowCorner2(first) => {
                // Hand the accumulated selection back to the host. The host
                // resolves the entities touched by this window and relaunches
                // STRETCH still in the selection stage.
                let mut regions = self.regions.clone();
                let (min, max) = (first.min(pt), first.max(pt));
                // A window drawn left to right encloses (W) and moves the objects
                // wholly inside it; drawn right to left it crosses (C). A typed W or
                // C decides instead.
                let enclosed = self.window_mode.unwrap_or(first.x < pt.x);
                regions.push(if enclosed {
                    StretchRegion::Enclosed { min, max }
                } else {
                    StretchRegion::Window { min, max }
                });
                self.window_mode = None;
                self.corner_keyword = false;
                CmdResult::StretchWindow {
                    handles: self.handles.clone(),
                    windows: regions,
                    selection_before: self.selection_before.clone(),
                }
            }
            Step::Polygon(_) => {
                if let Step::Polygon(points) = &mut self.step {
                    points.push([pt.x, pt.y]);
                }
                CmdResult::NeedPoint
            }
            Step::Base => {
                self.step = Step::Target { base: pt };
                CmdResult::NeedPoint
            }
            Step::Displacement => CmdResult::StretchEntities {
                handles: self.handles.clone(),
                windows: self.regions.clone(),
                delta: pt,
                selection_before: self.selection_before.clone(),
            },
            Step::Target { base } => CmdResult::StretchEntities {
                handles: self.handles.clone(),
                windows: self.regions.clone(),
                delta: pt - base,
                selection_before: self.selection_before.clone(),
            },
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::WindowCorner1 => {
                // A typed W or C that got no corner is dropped with the prompt.
                self.corner_keyword = false;
                self.window_mode = None;
                // Preserve the existing preselection behaviour: if STRETCH started
                // from a selected set and no explicit crossing window was drawn,
                // treat its complete bounds as the stretch window.
                if self.regions.is_empty() {
                    if let Some((min, max)) = self.selection_bounds() {
                        self.regions.push(StretchRegion::Window { min, max });
                    }
                }
                if !self.handles.is_empty() && !self.regions.is_empty() {
                    self.step = Step::Base;
                    return CmdResult::NeedPoint;
                }
                CmdResult::Cancel
            }
            Step::Polygon(ref points) => {
                if points.len() < 3 {
                    return CmdResult::NeedPoint;
                }
                let mut regions = self.regions.clone();
                regions.push(StretchRegion::Polygon(points.clone()));
                CmdResult::StretchWindow {
                    handles: self.handles.clone(),
                    windows: regions,
                    selection_before: self.selection_before.clone(),
                }
            }
            // Enter at the second point uses the base point as the displacement,
            // as AutoCAD's <use first point as displacement> does.
            Step::Target { base } => CmdResult::StretchEntities {
                handles: self.handles.clone(),
                windows: self.regions.clone(),
                delta: base,
                selection_before: self.selection_before.clone(),
            },
            Step::WindowCorner2(_) | Step::Base | Step::Displacement => CmdResult::NeedPoint,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn window_corner_pick(&self) -> bool {
        // The corners and polygon vertices are free points; Ortho/Polar must not
        // pin them to an axis or the window becomes a line (#291).
        matches!(
            self.step,
            Step::WindowCorner1 | Step::WindowCorner2(_) | Step::Polygon(_)
        )
    }

    fn selects_by_window(&self) -> bool {
        // Crossing windows and polygons select what stretches; dynamic input
        // has nothing to enter there (#657).
        self.window_corner_pick()
    }

    fn window_first_corner(&self) -> Option<DVec3> {
        // Expose the first corner so the host draws a filled crossing marquee to
        // the cursor, matching a normal box selection instead of a bare outline.
        match &self.step {
            Step::WindowCorner2(c1) => Some(*c1),
            _ => None,
        }
    }

    fn preview_moved_entities(&self, pt: DVec3) -> Vec<EntityType> {
        match &self.step {
            Step::Target { base } => {
                let delta = pt - *base;
                if let Some((cached_delta, moved)) = self.preview_moved.borrow_mut().take() {
                    if cached_delta == delta {
                        return moved;
                    }
                }
                self.moved_entities(delta)
            }
            _ => Vec::new(),
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        match &self.step {
            // The crossing-window rectangle is drawn as a filled selection
            // marquee by the host (via window_first_corner) so it matches a
            // normal box selection — nothing to draw here. (#291)
            Step::WindowCorner2(_) => vec![],
            Step::Polygon(points) => {
                let pick = FencePick {
                    points: points.clone(),
                    closed: true,
                };
                if pick.is_empty() {
                    vec![]
                } else {
                    vec![pick.preview([pt.x, pt.y], "select_fence")]
                }
            }
            Step::Target { base } => {
                let delta = pt - *base;
                // An entity STRETCH moves is previewed by the host from its moved
                // copy (see `preview_moved_entities`); the others keep their wires.
                let entities = self.moved_entities(delta);
                let moved: HashSet<u64> = entities
                    .iter()
                    .map(|entity| entity.common().handle.value())
                    .collect();
                *self.preview_moved.borrow_mut() = Some((delta, entities));
                let mut out: Vec<WireModel> = self
                    .wire_models
                    .iter()
                    .filter(|wire| {
                        wire.name
                            .parse::<u64>()
                            .map_or(true, |handle| !moved.contains(&handle))
                    })
                    .map(|wire| wire.stretched_where(&|_, _| false, delta))
                    .collect();

                out.push(WireModel::solid_f64(
                    "rubber_band".into(),
                    vec![base.to_array(), pt.to_array()],
                    WireModel::PREVIEW,
                    false,
                ));

                out
            }
            _ => vec![],
        }
    }
}

