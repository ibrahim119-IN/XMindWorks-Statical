// Dispatch entry points for entity editing.

use codec::types::{Color as AcadColor, LineWeight, Transparency};
use codec::{EntityType, Handle};

use crate::command::EntityTransform;
use crate::entities::traits::EntityTypeOps;
use crate::scene::model::object::{GripDef, PropSection};
use crate::scene::cache::properties;

thread_local! {
    /// Which vertex a multi-vertex entity's Properties panel is focused on
    /// (Current Vertex stepper). Set by the app from its `prop_vertex` state
    /// before building or editing a polyline's properties; read by the
    /// polyline `properties` / `apply_geom_prop` so the X/Y and per-vertex
    /// width rows target that vertex. A thread-local keeps the per-entity trait
    /// signatures unchanged (mirrors the curve-tolerance override).
    static PROP_CURRENT_VERTEX: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Focus the Properties panel on vertex `i` for the next properties build / edit.
pub fn set_prop_current_vertex(i: usize) {
    PROP_CURRENT_VERTEX.with(|c| c.set(i));
}

/// The vertex the Properties panel is focused on.
pub fn prop_current_vertex() -> usize {
    PROP_CURRENT_VERTEX.with(|c| c.get())
}

/// Extrusion normal of a planar entity whose grip code works in raw OCS field
/// space when it isn't the default +Z. `None` = the entity's grip code already
/// works in WCS (LINE, POINT, ARC, CIRCLE, SOLID, ELLIPSE, MTEXT, ...) or maps
/// its own OCS internally (INSERT), so grips pass through untouched. For the
/// kinds listed here the dispatch layer converts: display grips OCS→WCS,
/// incoming edits WCS→OCS.
fn planar_ocs_normal(entity: &EntityType) -> Option<(f64, f64, f64)> {
    let n = match entity {
        EntityType::LwPolyline(e) => e.normal,
        EntityType::Polyline2D(e) => e.normal,
        EntityType::Text(e) => e.normal,
        EntityType::AttributeDefinition(e) => e.normal,
        EntityType::Hatch(e) => e.normal,
        EntityType::Shape(e) => e.normal,
        _ => return None,
    };
    if n.x == 0.0 && n.y == 0.0 && n.z == 1.0 {
        None
    } else {
        Some((n.x, n.y, n.z))
    }
}

pub fn grips(entity: &EntityType) -> Vec<GripDef> {
    let mut grips = EntityTypeOps::grips(entity);
    if let Some(n) = planar_ocs_normal(entity) {
        for g in &mut grips {
            let (x, y, z) =
                super::transform::ocs_point_to_wcs((g.world.x, g.world.y, g.world.z), n);
            g.world = glam::DVec3::new(x, y, z);
        }
    }
    grips
}

pub fn properties_sectioned(
    handle: Handle,
    entity: &EntityType,
    text_style_names: &[String],
) -> Vec<PropSection> {
    let mut sections = vec![properties::general_section(entity)];
    if let Some(viz) = properties::visualization_section(entity) {
        sections.push(viz);
    }
    let groups = entity.geometry_properties(text_style_names);
    if groups.is_empty() {
        sections.push(properties::fallback_properties(handle, entity));
    } else {
        sections.extend(groups);
    }
    if let Some(thickness) = entity_thickness(entity) {
        let already_present = sections.iter().flat_map(|section| &section.props).any(|property| {
            property.field == "thickness"
                || property.field == "sl_thickness"
                || property.label == crate::t!("Thickness").as_ref()
        });
        if !already_present {
            if let Some(geometry) = sections
                .iter_mut()
                .find(|section| section.title == crate::t!("Geometry").as_ref())
            {
                geometry.props.push(crate::entities::common::edit_prop(
                    crate::t!("Thickness").as_ref(),
                    "thickness",
                    thickness,
                ));
            }
        }
    }
    sections
}

pub fn entity_in_working_plane(
    entity: &EntityType,
    plane: crate::command::WorkingPlane,
) -> EntityType {
    let mut local = entity.clone();
    if !plane.is_identity() {
        apply_transform(
            &mut local,
            &EntityTransform::Affine(plane.to_local_transform()),
        );
    }
    local
}

pub fn apply_geom_prop_in_working_plane(
    entity: &mut EntityType,
    field: &str,
    value: &str,
    plane: crate::command::WorkingPlane,
) {
    if plane.is_identity() {
        apply_geom_prop(entity, field, value);
        return;
    }
    let mut local = entity_in_working_plane(entity, plane);
    apply_geom_prop(&mut local, field, value);
    apply_transform(
        &mut local,
        &EntityTransform::Affine(plane.to_world_transform()),
    );
    *entity = local;
}

pub fn apply_common_prop(entity: &mut EntityType, field: &str, value: &str) {
    let e = entity.as_entity_mut();
    match field {
        "layer" => e.set_layer(value.to_string()),
        "linetype" => {
            entity.common_mut().linetype = if value == "ByLayer" {
                String::new()
            } else {
                value.to_string()
            };
        }
        "linetype_scale" => {
            // Only a finite positive scale is stored: "inf" parses and is > 0.
            if let Ok(v) = value.trim().parse::<f64>() {
                if v > 0.0 && v.is_finite() {
                    entity.common_mut().linetype_scale = v;
                }
            }
        }
        "transparency" => {
            let s = value.trim();
            if s.eq_ignore_ascii_case("ByLayer") {
                entity
                    .as_entity_mut()
                    .set_transparency(Transparency::BY_LAYER);
            } else if s.eq_ignore_ascii_case("ByBlock") {
                entity
                    .as_entity_mut()
                    .set_transparency(Transparency::BY_BLOCK);
            } else {
                let clean = s.trim_end_matches('%').trim();
                if let Ok(pct) = clean.parse::<f64>() {
                    let alpha = (pct.clamp(0.0, 90.0) / 100.0 * 255.0).round() as u8;
                    entity
                        .as_entity_mut()
                        .set_transparency(Transparency::new(alpha));
                }
            }
        }
        "material" => {
            let common = entity.common_mut();
            match value.trim() {
                "ByLayer" => {
                    common.material_flags = 0;
                    common.material_handle = None;
                }
                "ByBlock" => {
                    common.material_flags = 1;
                    common.material_handle = None;
                }
                "Global" => {
                    common.material_flags = 2;
                    common.material_handle = None;
                }
                _ => {}
            }
        }
        "plot_style" => {
            let common = entity.common_mut();
            match value.trim() {
                "ByLayer" => {
                    common.plotstyle_flags = 0;
                    common.plotstyle_handle = None;
                }
                "ByBlock" => {
                    common.plotstyle_flags = 1;
                    common.plotstyle_handle = None;
                }
                "Normal" => {
                    common.plotstyle_flags = 2;
                    common.plotstyle_handle = None;
                }
                _ => {}
            }
        }
        "thickness" => {
            if let Ok(v) = value.trim().parse::<f64>() {
                set_entity_thickness(entity, v);
            }
        }
        _ => {}
    }
}

/// Replace — or, when `values` is `None`, remove — the single XDATA record for
/// application `app` on the entity `handle`, leaving every other record intact.
///
/// This is document-level rather than entity-level for two DWG-correctness
/// reasons the entity alone can't satisfy:
///   * the writer skips a record whose application is not registered in the
///     APPID table, so a brand-new hyperlink/override would silently vanish —
///     register the app (with a real handle) first;
///   * on a DWG read each application's XDATA is captured verbatim in
///     `raw_dwg_eed`, and that verbatim blob *wins* over a structured record on
///     save. Editing an existing record therefore also has to drop that app's
///     stale verbatim block (matched by APPID handle) so the new value wins.
/// Other applications' verbatim blocks are preserved for round-trip fidelity.
pub fn set_entity_xdata(
    doc: &mut codec::CadDocument,
    handle: codec::Handle,
    app: &str,
    values: Option<Vec<codec::xdata::XDataValue>>,
) {
    if values.is_some() && !doc.app_ids.contains(app) {
        let mut a = codec::tables::AppId::new(app);
        a.handle = doc.allocate_handle();
        let _ = doc.app_ids.add(a);
    }
    let app_handle = doc.app_ids.get(app).map(|a| a.handle.value());
    let Some(entity) = doc.get_entity_mut(handle) else {
        return;
    };
    set_xdata_of(entity, app, app_handle, values);
}

/// [`set_entity_xdata`] on an entity the caller holds: replaces (or, with `None`,
/// removes) the `app` record and its raw DWG EED. `app_handle` is the APPID
/// handle of `app`, which the caller has already registered.
pub fn set_xdata_of(
    entity: &mut codec::EntityType,
    app: &str,
    app_handle: Option<u64>,
    values: Option<Vec<codec::xdata::XDataValue>>,
) {
    let common = entity.common_mut();
    let mut rebuilt = codec::xdata::ExtendedData::new();
    for r in common.extended_data.records() {
        if r.application_name != app {
            rebuilt.add_record(r.clone());
        }
    }
    if let Some(vals) = values {
        let mut rec = codec::xdata::ExtendedDataRecord::new(app);
        for v in vals {
            rec.add_value(v);
        }
        rebuilt.add_record(rec);
    }
    rebuilt.raw_dwg_eed = common
        .extended_data
        .raw_dwg_eed
        .iter()
        .filter(|(h, _)| Some(*h) != app_handle)
        .cloned()
        .collect();
    common.extended_data = rebuilt;
}

/// The extrusion thickness (DXF 39) of the entities that carry one, or `None`
/// for entity types that have none. The Properties panel uses this to append
/// the shared field to each entity's Geometry group.
pub fn entity_thickness(entity: &EntityType) -> Option<f64> {
    Some(match entity {
        EntityType::Arc(e) => e.thickness,
        EntityType::Circle(e) => e.thickness,
        EntityType::Line(e) => e.thickness,
        EntityType::LwPolyline(e) => e.thickness,
        EntityType::Point(e) => e.thickness,
        EntityType::PolyfaceMesh(e) => e.thickness,
        EntityType::Polyline2D(e) => e.thickness,
        EntityType::Shape(e) => e.thickness,
        EntityType::Solid(e) => e.thickness,
        EntityType::Text(e) => e.thickness,
        _ => return None,
    })
}

/// Set the extrusion thickness on the entity types that carry one; no-op for
/// the rest.
pub fn set_entity_thickness(entity: &mut EntityType, v: f64) {
    match entity {
        EntityType::Arc(e) => e.thickness = v,
        EntityType::Circle(e) => e.thickness = v,
        EntityType::Line(e) => e.thickness = v,
        EntityType::LwPolyline(e) => e.thickness = v,
        EntityType::Point(e) => e.thickness = v,
        EntityType::PolyfaceMesh(e) => e.thickness = v,
        EntityType::Polyline2D(e) => e.thickness = v,
        EntityType::Shape(e) => e.thickness = v,
        EntityType::Solid(e) => e.thickness = v,
        EntityType::Text(e) => e.thickness = v,
        _ => {}
    }
}

pub fn toggle_invisible(entity: &mut EntityType) {
    let cur = entity.as_entity_mut().is_invisible();
    entity.as_entity_mut().set_invisible(!cur);
}

pub fn apply_color(entity: &mut EntityType, color: AcadColor) {
    entity.as_entity_mut().set_color(color);
    let common = entity.common_mut();
    common.color_name = None;
    common.color_book_handle = None;
}

pub fn apply_line_weight(entity: &mut EntityType, lw: LineWeight) {
    entity.as_entity_mut().set_line_weight(lw);
}

pub fn apply_geom_prop(entity: &mut EntityType, field: &str, value: &str) {
    EntityTypeOps::apply_geom_prop(entity, field, value);
}

pub fn apply_grip(entity: &mut EntityType, grip_id: usize, apply: crate::scene::model::object::GripApply) {
    use crate::scene::model::object::GripApply;
    // Grip drags arrive in world space; per-entity apply code writes raw
    // fields, which for planar entities live in OCS — convert first (the
    // pure-rotation map handles points and deltas alike).
    let apply = match (planar_ocs_normal(entity), apply) {
        (Some(n), GripApply::Absolute(p)) => {
            let (x, y, z) = super::transform::wcs_point_to_ocs((p.x, p.y, p.z), n);
            GripApply::Absolute(glam::DVec3::new(x, y, z))
        }
        (Some(n), GripApply::Translate(d)) => {
            let (x, y, z) = super::transform::wcs_point_to_ocs((d.x, d.y, d.z), n);
            GripApply::Translate(glam::DVec3::new(x, y, z))
        }
        (None, a) => a,
    };
    EntityTypeOps::apply_grip(entity, grip_id, apply);
}

/// Rebuild an arc from its drag-start control points and the WCS points the
/// grips moved to. Returns `None` for non-arc entities and `Some(false)` when
/// the requested points are temporarily degenerate.
pub fn refit_arc_grips(
    entity: &mut EntityType,
    original: &EntityType,
    edits: &[(usize, glam::DVec3)],
) -> Option<bool> {
    let EntityType::Arc(arc) = entity else {
        return None;
    };
    let EntityType::Arc(original_arc) = original else {
        return None;
    };
    Some(crate::entities::arc::refit_grips(arc, original_arc, edits))
}

/// The value of an interactive grip-menu action for a WCS cursor point. The
/// entities that take one project the point through their own WCS plane.
pub fn grip_menu_point_value(
    entity: &EntityType,
    grip_id: usize,
    action: crate::scene::model::object::GripMenuAction,
    point: glam::DVec3,
) -> Option<f64> {
    EntityTypeOps::grip_menu_point_value(entity, grip_id, action, point)
}

pub fn apply_transform(entity: &mut EntityType, t: &EntityTransform) {
    EntityTypeOps::apply_transform(entity, t);
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::types::Vector3;

    /// E1-018 app side: a non-uniform map turns a circle into an ellipse through
    /// the app's own transform dispatch, with the stretched axes.
    #[test]
    fn a_non_uniform_affine_transform_turns_a_circle_into_an_ellipse() {
        let mut circle = codec::entities::Circle::new();
        circle.radius = 5.0;
        let mut entity = EntityType::Circle(circle);
        let stretch = codec::types::Transform::from_scaling_with_origin(
            Vector3::new(2.0, 1.0, 1.0),
            Vector3::new(0.0, 0.0, 0.0),
        );
        apply_transform(&mut entity, &EntityTransform::Affine(stretch));
        let EntityType::Ellipse(ellipse) = entity else {
            panic!("a non-uniform map turns the circle into an ellipse");
        };
        assert!(
            (ellipse.major_axis.length() - 10.0).abs() < 1e-9,
            "major axis"
        );
        assert!(
            (ellipse.minor_axis_ratio - 0.5).abs() < 1e-9,
            "minor axis ratio"
        );
    }

    #[test]
    fn line_thickness_follows_the_entity_geometry_rows() {
        let mut line = codec::entities::Line::from_points(Vector3::ZERO, Vector3::UNIT_X);
        line.thickness = 2.5;
        let sections = properties_sectioned(Handle::NULL, &EntityType::Line(line), &[]);

        assert!(!sections[0]
            .props
            .iter()
            .any(|property| property.field == "thickness"));
        let geometry = sections
            .iter()
            .find(|section| section.props.iter().any(|property| property.field == "start_x"))
            .unwrap();
        assert_eq!(geometry.props.last().unwrap().field, "thickness");
    }

    fn negative_normal() -> Vector3 {
        Vector3::new(0.0, 0.0, -1.0)
    }

    /// WCS position of the OCS point `local` for extrusion `normal`.
    fn wcs(local: Vector3, normal: Vector3) -> glam::DVec3 {
        let (x, y, z) = crate::scene::view::transform::ocs_point_to_wcs(
            (local.x, local.y, local.z),
            (normal.x, normal.y, normal.z),
        );
        glam::DVec3::new(x, y, z)
    }

    fn arc_centre_wcs(entity: &EntityType) -> glam::DVec3 {
        let EntityType::Arc(arc) = entity else {
            panic!("expected an arc");
        };
        wcs(arc.center, arc.normal)
    }

    /// Arc grips are WCS for a negative extrusion: the centre grip sits at WCS
    /// (-5,0,0) and a centre drag moves the centre by the WCS delta.
    #[test]
    fn arc_centre_grip_is_wcs_and_drags_by_the_wcs_delta() {
        let mut arc = codec::entities::Arc::default();
        arc.center = Vector3::new(5.0, 0.0, 0.0);
        arc.normal = negative_normal();
        arc.radius = 2.0;
        arc.end_angle = std::f64::consts::FRAC_PI_2;
        let mut entity = EntityType::Arc(arc);

        let grips = grips(&entity);
        assert!(grips[0].world.abs_diff_eq(glam::DVec3::new(-5.0, 0.0, 0.0), 1e-9));
        apply_grip(
            &mut entity,
            0,
            crate::scene::model::object::GripApply::Translate(glam::DVec3::new(-5.0, 0.0, 0.0)),
        );
        assert!(arc_centre_wcs(&entity).abs_diff_eq(glam::DVec3::new(-10.0, 0.0, 0.0), 1e-9));
    }

    /// A start-grip edit at the WCS point (-7,0,0), which lies on the arc,
    /// keeps the centre and radius: the arc is refitted through WCS points.
    #[test]
    fn arc_start_grip_edit_keeps_the_wcs_centre_and_radius() {
        let mut arc = codec::entities::Arc::default();
        arc.center = Vector3::new(5.0, 0.0, 0.0);
        arc.normal = negative_normal();
        arc.radius = 2.0;
        arc.end_angle = std::f64::consts::FRAC_PI_2;
        let mut entity = EntityType::Arc(arc);

        let grips = grips(&entity);
        assert!(grips[1].world.abs_diff_eq(glam::DVec3::new(-7.0, 0.0, 0.0), 1e-9));
        apply_grip(
            &mut entity,
            1,
            crate::scene::model::object::GripApply::Absolute(glam::DVec3::new(-7.0, 0.0, 0.0)),
        );
        assert!(arc_centre_wcs(&entity).abs_diff_eq(glam::DVec3::new(-5.0, 0.0, 0.0), 1e-9));
        let EntityType::Arc(arc) = &entity else {
            panic!("expected an arc");
        };
        assert!((arc.radius - 2.0).abs() < 1e-9);
    }

    /// Circle grips are WCS for a negative extrusion, and a quadrant drag to a
    /// WCS point 4 units from the centre gives radius 4. The menu radius of a
    /// WCS cursor at that point is also 4.
    #[test]
    fn circle_quadrant_grip_and_radius_menu_are_wcs_for_a_negative_normal() {
        let mut circle = codec::entities::Circle::default();
        circle.center = Vector3::new(5.0, 0.0, 0.0);
        circle.normal = negative_normal();
        circle.radius = 2.0;
        let mut entity = EntityType::Circle(circle);

        let grips = grips(&entity);
        assert!(grips[0].world.abs_diff_eq(glam::DVec3::new(-5.0, 0.0, 0.0), 1e-9));
        assert!(grips[1].world.abs_diff_eq(glam::DVec3::new(-7.0, 0.0, 0.0), 1e-9));

        let target = glam::DVec3::new(-9.0, 0.0, 0.0);
        let menu = grip_menu_point_value(
            &entity,
            1,
            crate::scene::model::object::GripMenuAction::Radius,
            target,
        );
        assert!((menu.expect("radius value") - 4.0).abs() < 1e-9);

        apply_grip(
            &mut entity,
            1,
            crate::scene::model::object::GripApply::Absolute(target),
        );
        let EntityType::Circle(circle) = &entity else {
            panic!("expected a circle");
        };
        assert!((circle.radius - 4.0).abs() < 1e-9);
    }

    /// SOLID corner grips are WCS for a negative extrusion: the grip sits on
    /// the WCS corner and a drag moves that corner by exactly the WCS delta.
    #[test]
    fn solid_corner_grip_is_wcs_and_drags_by_the_wcs_delta() {
        let mut solid = codec::entities::Solid::new(
            Vector3::new(1.0, 2.0, 0.0),
            Vector3::new(3.0, 2.0, 0.0),
            Vector3::new(1.0, 4.0, 0.0),
            Vector3::new(3.0, 4.0, 0.0),
        );
        solid.normal = negative_normal();
        let corners = crate::entities::solid::wcs_corners(&solid);
        let mut entity = EntityType::Solid(solid);

        let grips = grips(&entity);
        let first = glam::DVec3::from_array(corners[0]);
        assert!(grips[0].world.abs_diff_eq(first, 1e-9), "{:?}", grips[0].world);

        let delta = glam::DVec3::new(0.5, -0.25, 0.0);
        apply_grip(
            &mut entity,
            0,
            crate::scene::model::object::GripApply::Translate(delta),
        );
        let EntityType::Solid(solid) = &entity else {
            panic!("expected a solid");
        };
        let moved = crate::entities::solid::wcs_corners(solid);
        assert!(
            glam::DVec3::from_array(moved[0]).abs_diff_eq(first + delta, 1e-9),
            "{:?}",
            moved[0]
        );
    }

    /// The Radius menu value of a polyline arc segment is the distance from the
    /// WCS cursor to the arc's centre, for a polyline whose normal is -Z.
    /// The semicircle from OCS (0,0) to (2,0) has its centre at WCS (-1,0,0).
    #[test]
    fn lwpolyline_arc_radius_menu_takes_a_wcs_cursor_for_negative_normal() {
        let mut pl = codec::entities::LwPolyline::default();
        pl.normal = negative_normal();
        pl.vertices.push(codec::entities::LwVertex::new(codec::Vector2::new(0.0, 0.0)));
        pl.vertices.push(codec::entities::LwVertex::new(codec::Vector2::new(2.0, 0.0)));
        pl.vertices[0].bulge = 1.0;
        let entity = EntityType::LwPolyline(pl);

        // Segment 0 grip follows the two vertex grips.
        let segment_grip = 2;
        let cursor = glam::DVec3::new(-1.0, 5.0, 0.0);
        let radius = grip_menu_point_value(
            &entity,
            segment_grip,
            crate::scene::model::object::GripMenuAction::Radius,
            cursor,
        );
        assert!((radius.expect("radius value") - 5.0).abs() < 1e-9, "{radius:?}");
    }
}
