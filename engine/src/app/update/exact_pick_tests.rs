//! Exact region and click selection (F5, Agent J).
//!
//! Each case is one the display chords get wrong: a bulge that the window
//! leaves by less than the chord sagitta, or a bulge that enters a crossing
//! box between two chord points. Every test goes through the real owner —
//! `box_selection_handles`, the scene polygon/fence path, or the pointer
//! messages — and the tessellated answer for the same gesture is asserted as
//! a precondition, so the case is shown to be one the old path gets wrong.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{succeeds};
use crate::scene::pick::hit_test;
use crate::scene::Scene;
use codec::{
    entities::{Arc as ArcEnt, Ellipse as EllipseEnt, Spline as SplineEnt, XLine as XLineEnt},
    types::Vector3,
    EntityType, Handle,
};
use glam::DVec3;
use iced::{Point, Rectangle};
use std::f64::consts::PI;

const VP: (f32, f32) = (800.0, 600.0);

#[test]
fn structural_interiors_pick_column_then_beam_then_slab() {
    use crate::modules::structure::beam::STYLE_NAME;
    use crate::structural::{StructKind, StructRecord};

    let (mut app, _) = app_with(Vec::new());
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    for text in [
        "UCSICON OFF",
        // The column is off the slab's centre: the slab's thickness mark stands there, with the
        // end of its dividing radius at the centre, and a click on a drawn line is the mark's.
        "COLUMN",
        "4.5,2",
        "",
        "BEAM",
        "0,2",
        "6,2",
        "",
        "",
        "SLAB",
        "0,0",
        "6,0",
        "6,4",
        "0,4",
        "",
        "",
        "ZOOM EXTENTS",
    ] {
        let _ = app.update(Message::CommandInput(text.to_owned()));
        let _ = app.update(Message::CommandSubmit);
    }
    // The interior click is on a filled beam; unfilled beams pick on their rails.
    let _ = app.update(Message::MlStyleDialogOpen);
    let _ = app.update(Message::MlStyleDialogSelect(STYLE_NAME.to_owned()));
    let _ = app.update(Message::MlStyleToggle("fill"));
    let _ = app.update(Message::MlStyleApply);
    let _ = app.update(Message::MlStyleDialogClose);
    let i = app.active_tab;
    let objects: Vec<_> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| {
            match StructRecord::read(&app.tabs[i].scene.document, entity.common().handle) {
                Ok(Some(StructRecord::Object(kind))) => Some((entity.common().handle, kind)),
                _ => None,
            }
        })
        .collect();
    let column = objects
        .iter()
        .find(|(_, kind)| matches!(kind, StructKind::Column { .. }))
        .expect("column")
        .0;
    let beam = objects
        .iter()
        .find(|(_, kind)| matches!(kind, StructKind::Beam { .. }))
        .expect("beam")
        .0;
    let slab = objects
        .iter()
        .find(|(_, kind)| matches!(kind, StructKind::Slab { .. }))
        .expect("slab")
        .0;
    for (world, expected) in [
        (DVec3::new(4.5, 2.0, 0.0), column),
        (DVec3::new(1.0, 2.0, 0.0), beam),
        (DVec3::new(1.0, 1.0, 0.0), slab),
    ] {
        app.tabs[i].scene.deselect_all();
        let cursor = at(&app, world);
        let _ = app.update(Message::ViewportMove(cursor));
        let _ = app.update(Message::ViewportLeftPress);
        let _ = app.update(Message::ViewportLeftRelease);
        assert_eq!(
            app.tabs[i].scene.selected_handles_in_order(),
            vec![expected]
        );
    }
    // Two pixels beside the beam's rail, over the slab, the pick aperture still
    // reaches the beam, as it does a wall's edge.
    app.tabs[i].scene.deselect_all();
    let rail = at(&app, DVec3::new(1.0, 2.15, 0.0));
    let beside = iced::Point::new(rail.x, rail.y - 2.0);
    let _ = app.update(Message::ViewportMove(beside));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(app.tabs[i].scene.selected_handles_in_order(), vec![beam]);
}

#[test]
fn a_slab_hatch_click_selects_the_slab_with_its_outline_layer_off() {
    use crate::structural::{StructKind, StructRecord};

    let (mut app, _) = app_with(Vec::new());
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    for text in [
        "UCSICON OFF",
        "SLAB",
        "0,0",
        "6,0",
        "6,4",
        "0,4",
        "",
        "",
        "ZOOM EXTENTS",
    ] {
        let _ = app.update(Message::CommandInput(text.to_owned()));
        let _ = app.update(Message::CommandSubmit);
    }
    let slab = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|entity| {
            matches!(
                StructRecord::read(&app.tabs[i].scene.document, entity.common().handle),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
            .then_some(entity.common().handle)
        })
        .expect("slab");
    assert!(app.show_structural_slab_outlines(false) > 0);
    let cursor = at(&app, DVec3::new(1.0, 1.0, 0.0));
    let _ = app.update(Message::ViewportMove(cursor));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(app.tabs[i].scene.selected_handles_in_order(), vec![slab]);
}

#[test]
fn crossing_beams_keep_the_beam_hit_on_its_element_line() {
    use crate::structural::{StructKind, StructRecord};

    let (mut app, _) = app_with(Vec::new());
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    for text in [
        "UCSICON OFF",
        "BEAM",
        "0,0",
        "6,0",
        "",
        "",
        "BEAM",
        "3,-2",
        "3,2",
        "",
        "",
        "ZOOM EXTENTS",
    ] {
        let _ = app.update(Message::CommandInput(text.to_owned()));
        let _ = app.update(Message::CommandSubmit);
    }
    let beams: Vec<_> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| {
            matches!(
                StructRecord::read(&app.tabs[i].scene.document, entity.common().handle),
                Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
            )
            .then_some(entity.common().handle)
        })
        .collect();
    assert_eq!(beams.len(), 2);
    // The 30 cm beams' faces are 0.30 / 2 = 0.15 m from their centrelines.
    // Each click lies on one beam's face and inside the other beam's body.
    for (world, expected) in [
        (DVec3::new(3.0, 0.15, 0.0), beams[0]),
        (DVec3::new(3.15, 0.0, 0.0), beams[1]),
    ] {
        app.tabs[i].scene.deselect_all();
        let cursor = at(&app, world);
        assert_eq!(exact_click(&app, cursor), Some(expected));
        let _ = app.update(Message::ViewportMove(cursor));
        let _ = app.update(Message::ViewportLeftPress);
        let _ = app.update(Message::ViewportLeftRelease);
        assert_eq!(
            app.tabs[i].scene.selected_handles_in_order(),
            vec![expected]
        );
    }
}

#[test]
fn a_click_inside_a_non_structural_wide_mline_picks_its_body() {
    let (mut app, _) = app_with(Vec::new());
    for text in [
        "UCSICON OFF",
        "MLINE",
        "J",
        "Z",
        "S",
        "4",
        "0,0",
        "6,0",
        "",
        "ZOOM EXTENTS",
    ] {
        let _ = app.update(Message::CommandInput(text.to_owned()));
        let _ = app.update(Message::CommandSubmit);
    }
    let i = app.active_tab;
    let mline = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|entity| matches!(entity, EntityType::MLine(_)).then_some(entity.common().handle))
        .expect("MLINE");
    // STANDARD's offsets +/-0.5 times scale 4 put the faces at y = +/-2.
    // (3, 1) lies inside the body, one drawing unit from either nearby stroke.
    let cursor = at(&app, DVec3::new(3.0, 1.0, 0.0));
    let _ = app.update(Message::ViewportMove(cursor));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert!(app.tabs[i].scene.selected_handles_in_order().is_empty());
    let _ = app.update(Message::CommandEscape);
    let _ = app.update(Message::MlStyleDialogOpen);
    let _ = app.update(Message::MlStyleToggle("fill"));
    let _ = app.update(Message::MlStyleApply);
    let _ = app.update(Message::MlStyleDialogClose);
    let cursor = at(&app, DVec3::new(3.0, 1.0, 0.0));
    let _ = app.update(Message::ViewportMove(cursor));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(app.tabs[i].scene.selected_handles_in_order(), vec![mline]);
}

#[test]
fn a_filled_mline_with_no_style_handle_picks_its_body_by_style_name() {
    let (mut app, _) = app_with(Vec::new());
    for text in [
        "UCSICON OFF",
        "MLINE",
        "J",
        "Z",
        "S",
        "4",
        "0,0",
        "6,0",
        "",
        "ZOOM EXTENTS",
    ] {
        let _ = app.update(Message::CommandInput(text.to_owned()));
        let _ = app.update(Message::CommandSubmit);
    }
    let _ = app.update(Message::MlStyleDialogOpen);
    let _ = app.update(Message::MlStyleToggle("fill"));
    let _ = app.update(Message::MlStyleApply);
    let _ = app.update(Message::MlStyleDialogClose);
    let i = app.active_tab;
    let mut entity = app.tabs[i]
        .scene
        .document
        .entities()
        .find(|entity| matches!(entity, EntityType::MLine(_)))
        .expect("MLINE")
        .clone();
    let handle = entity.common().handle;
    let EntityType::MLine(mline) = &mut entity else {
        unreachable!()
    };
    mline.style_handle = None;
    assert!(
        crate::entities::mline::resolved_mline_style(mline, &app.tabs[i].scene.document)
            .is_some_and(|style| style.flags.fill_on)
    );
    assert!(app.tabs[i].scene.update_entity(entity));
    // STANDARD's offsets +/-0.5 times scale 4 put its rails at y=+/-2.
    // The point (3,1) lies inside, one drawing unit from the nearest rail.
    let cursor = at(&app, DVec3::new(3.0, 1.0, 0.0));
    let _ = app.update(Message::ViewportMove(cursor));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(app.tabs[i].scene.selected_handles_in_order(), vec![handle]);
}

/// A fresh drawing with `entities`, fitted to the view. Returns their handles
/// in the same order.
fn app_with(entities: Vec<EntityType>) -> (OpenCADStudio, Vec<Handle>) {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
    let handles = entities
        .into_iter()
        .map(|entity| app.tabs[i].scene.add_entity(entity))
        .collect();
    succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    (app, handles)
}

/// The pane rectangle the active model tab is drawn into.
fn pane(app: &OpenCADStudio) -> Rectangle {
    let scene = &app.tabs[app.active_tab].scene;
    let (vw, vh) = scene.selection.borrow().view.vp_size;
    let tile = scene.active_model_tile_bounds(vw, vh);
    Rectangle {
        width: tile.width,
        height: tile.height,
        ..Rectangle::default()
    }
}

/// The pixel a world point lands on in the active pane.
fn at(app: &OpenCADStudio, world: DVec3) -> Point {
    let at = app.tabs[app.active_tab]
        .scene
        .camera
        .borrow()
        .project(world, pane(app))
        .expect("the point is in view");
    Point::new(at.x, at.y)
}

/// Zooms the view in by `factor`, keeping the world point under `world` where
/// it is on screen.
fn zoom_in_on(app: &mut OpenCADStudio, world: DVec3, factor: f32) {
    let i = app.active_tab;
    let pixel = at(app, world);
    let bounds = pane(app);
    app.tabs[i].scene.camera.borrow_mut().zoom_about_point(
        pixel,
        bounds,
        crate::scene::view::camera::Camera::zoom_steps_for_ratio(1.0 / factor),
    );
}

/// The handles a window or crossing box takes, through the real box test.
fn box_takes(app: &OpenCADStudio, a: Point, p: Point, crossing: bool) -> Vec<Handle> {
    let i = app.active_tab;
    app.box_selection_handles(i, &None, pane(app), a, p, crossing)
        .0
}

/// The handles the tessellated wires alone give for the same box. Used only
/// to show that a case is one the old display test gets wrong.
fn tessellated_box_takes(app: &OpenCADStudio, a: Point, p: Point, crossing: bool) -> Vec<Handle> {
    let i = app.active_tab;
    let bounds = pane(app);
    let (view, eye, wires) = app.pick_view(i, &None, bounds);
    hit_test::box_hit(a, p, crossing, &wires, view, eye, bounds, None)
        .into_iter()
        .filter_map(Scene::handle_from_wire_name)
        .collect()
}

/// The handles the tessellated fence test gives for the same fence.
fn tessellated_fence_takes(app: &OpenCADStudio, fence: &[Point]) -> Vec<Handle> {
    let i = app.active_tab;
    let bounds = pane(app);
    let (view, eye, wires) = app.pick_view(i, &None, bounds);
    hit_test::poly_fence_hit(fence, &wires, view, eye, bounds, None)
        .into_iter()
        .filter_map(Scene::handle_from_wire_name)
        .collect()
}

/// The handle the tessellated click test picks at `cursor`.
fn tessellated_click(app: &OpenCADStudio, cursor: Point) -> Option<Handle> {
    let i = app.active_tab;
    let bounds = pane(app);
    let (view, eye, wires) = app.pick_view(i, &None, bounds);
    let scene = &app.tabs[i].scene;
    hit_test::click_hit(
        cursor,
        &wires,
        view,
        eye,
        bounds,
        scene.document.header.lineweight_display,
        crate::ui::overlay::pick_box_aperture_px(app.pick_box),
        &scene.draw_depth_map(),
        None,
    )
    .and_then(Scene::handle_from_wire_name)
}

/// A polyline's broad-phase box must reach the apex of its bulge: a box is
/// only tested against wires whose box it touches.
#[test]
fn the_broad_phase_box_of_a_bulged_polyline_reaches_its_arc_apex() {
    use codec::entities::lwpolyline::LwVertex;
    use codec::entities::LwPolyline;
    use codec::types::Vector2;
    // A half circle of radius 100 from (-100, 0) to (100, 0), bulging up to
    // (0, 100). A negative bulge turns the arc to the left of its travel.
    let mut polyline = LwPolyline::default();
    polyline.normal = vec3(0.0, 0.0, 1.0);
    polyline.vertices = vec![
        LwVertex::with_bulge(Vector2::new(-100.0, 0.0), -1.0),
        LwVertex::from_coords(100.0, 0.0),
    ];
    let entity = EntityType::LwPolyline(polyline);
    let (_, max) = crate::scene::convert::tess::entity_bounds(&entity);
    assert!(max[1] >= 100.0 - 1e-9, "the box stops short of the apex: {max:?}");
}

fn vec3(x: f64, y: f64, z: f64) -> Vector3 {
    Vector3::new(x, y, z)
}

/// The upper half of a radius-100 circle. The sweep is split into an odd
/// number of tessellation steps and is not symmetric about the apex, so the
/// apex falls between two display chords instead of on a sample.
fn upper_arc() -> EntityType {
    let mut arc = ArcEnt::default();
    arc.center = vec3(0.0, 0.0, 0.0);
    arc.radius = 100.0;
    arc.start_angle = 0.3;
    arc.end_angle = PI - 0.1;
    arc.normal = vec3(0.0, 0.0, 1.0);
    EntityType::Arc(arc)
}

/// The upper half of an ellipse with a 100 by 50 axis, sampled as the arc is.
fn upper_ellipse() -> EntityType {
    let mut ellipse = EllipseEnt::default();
    ellipse.center = vec3(0.0, 0.0, 0.0);
    ellipse.major_axis = vec3(100.0, 0.0, 0.0);
    ellipse.minor_axis_ratio = 0.5;
    ellipse.start_parameter = 0.3;
    ellipse.end_parameter = PI - 0.1;
    ellipse.normal = vec3(0.0, 0.0, 1.0);
    EntityType::Ellipse(ellipse)
}

/// A spline whose bulge is not one of its fit points. Its fit points are not
/// symmetric, so the tessellation has no sample on the bulge's apex.
fn bulged_spline() -> EntityType {
    let mut spline = SplineEnt::default();
    spline.degree = 3;
    spline.fit_points = vec![
        vec3(-100.0, 0.0, 0.0),
        vec3(-40.0, 80.0, 0.0),
        vec3(50.0, 80.0, 0.0),
        vec3(100.0, 0.0, 0.0),
    ];
    spline.normal = vec3(0.0, 0.0, 1.0);
    EntityType::Spline(spline)
}

/// The highest point of a planar entity's own curve, in world coordinates.
/// Test geometry only: it places the boxes, it decides nothing.
fn highest_point(entity: &EntityType) -> DVec3 {
    let curve = crate::entities::curve::entity_curve(entity).expect("a planar curve");
    (0..=4000)
        .map(|k| {
            let p = curve.point_at(k as f64 / 4000.0);
            DVec3::new(p[0], p[1], p[2])
        })
        .max_by(|a, b| a.y.total_cmp(&b.y))
        .expect("a sample")
}

#[test]
fn window_leaves_out_an_arc_whose_bulge_leaves_the_box_by_less_than_the_chord_sagitta() {
    let (app, handles) = app_with(vec![upper_arc()]);
    let arc = handles[0];
    let apex = at(&app, DVec3::new(0.0, 100.0, 0.0));
    let left = at(&app, DVec3::new(-150.0, 0.0, 0.0)).x;
    let right = at(&app, DVec3::new(150.0, 0.0, 0.0)).x;
    let bottom = at(&app, DVec3::new(0.0, -20.0, 0.0)).y;
    // The top edge sits 0.002 px below the apex: the true arc leaves the box
    // by that much, while every display chord stays inside.
    let a = Point::new(left, apex.y + 0.002);
    let p = Point::new(right, bottom);
    assert!(
        tessellated_box_takes(&app, a, p, false).contains(&arc),
        "precondition: the display chords lie inside the window"
    );
    assert!(
        !box_takes(&app, a, p, false).contains(&arc),
        "the exact arc leaves the window, so it is not window-selected"
    );
}

#[test]
fn window_takes_an_arc_that_lies_fully_inside() {
    let (app, handles) = app_with(vec![upper_arc()]);
    let apex = at(&app, DVec3::new(0.0, 100.0, 0.0));
    let left = at(&app, DVec3::new(-150.0, 0.0, 0.0)).x;
    let right = at(&app, DVec3::new(150.0, 0.0, 0.0)).x;
    let bottom = at(&app, DVec3::new(0.0, -20.0, 0.0)).y;
    let a = Point::new(left, apex.y - 5.0);
    let p = Point::new(right, bottom);
    assert!(box_takes(&app, a, p, false).contains(&handles[0]));
}

#[test]
fn crossing_takes_an_arc_whose_bulge_enters_the_box_between_chord_points() {
    let (mut app, handles) = app_with(vec![upper_arc()]);
    let arc = handles[0];
    zoom_in_on(&mut app, DVec3::new(0.0, 100.0, 0.0), 4.0);
    let apex = at(&app, DVec3::new(0.0, 100.0, 0.0));
    // The apex is inside the box; the display chords nearest it run below
    // the box's bottom edge.
    let a = Point::new(apex.x - 4.0, apex.y - 3.0);
    let p = Point::new(apex.x + 4.0, apex.y + 0.5);
    assert!(
        !tessellated_box_takes(&app, a, p, true).contains(&arc),
        "precondition: the display chords miss the box"
    );
    assert!(box_takes(&app, a, p, true).contains(&arc));
}

#[test]
fn crossing_takes_an_ellipse_whose_bulge_enters_the_box_between_chord_points() {
    let (mut app, handles) = app_with(vec![upper_ellipse()]);
    let ellipse = handles[0];
    let apex_world = DVec3::new(0.0, 50.0, 0.0);
    zoom_in_on(&mut app, apex_world, 4.0);
    let apex = at(&app, apex_world);
    let a = Point::new(apex.x - 4.0, apex.y - 3.0);
    let p = Point::new(apex.x + 4.0, apex.y + 0.5);
    assert!(
        !tessellated_box_takes(&app, a, p, true).contains(&ellipse),
        "precondition: the display chords miss the box"
    );
    assert!(box_takes(&app, a, p, true).contains(&ellipse));
}

#[test]
fn crossing_takes_a_spline_whose_bulge_enters_the_box_between_chord_points() {
    let spline = bulged_spline();
    let apex_world = highest_point(&spline);
    let (mut app, handles) = app_with(vec![spline]);
    let spline = handles[0];
    zoom_in_on(&mut app, apex_world, 40.0);
    let apex = at(&app, apex_world);
    let a = Point::new(apex.x - 4.0, apex.y - 3.0);
    let p = Point::new(apex.x + 4.0, apex.y + 0.5);
    assert!(
        !tessellated_box_takes(&app, a, p, true).contains(&spline),
        "precondition: the display chords miss the box"
    );
    assert!(box_takes(&app, a, p, true).contains(&spline));
}

#[test]
fn fence_takes_a_spline_crossed_only_at_its_bulge_between_chord_points() {
    let spline = bulged_spline();
    let apex_world = highest_point(&spline);
    let (mut app, handles) = app_with(vec![spline]);
    let spline = handles[0];
    zoom_in_on(&mut app, apex_world, 40.0);
    let apex = at(&app, apex_world);
    // A short fence that crosses the curve just below its apex, where the
    // display chords are further away.
    let fence = [
        Point::new(apex.x - 2.0, apex.y - 1.0),
        Point::new(apex.x + 2.0, apex.y + 0.5),
    ];
    let i = app.active_tab;
    let bounds = pane(&app);
    let (view, eye, wires) = app.pick_view(i, &None, bounds);
    let hits = app.tabs[i].scene.path_hit_handles(
        &fence,
        false,
        true,
        wires,
        view,
        eye,
        bounds,
        |point| app.cursor_model_point(i, &None, point, bounds),
    );
    assert!(
        !tessellated_fence_takes(&app, &fence).contains(&spline),
        "precondition: the display chords miss the fence"
    );
    assert!(
        hits.contains(&spline),
        "the fence crosses the spline's bulge"
    );
}

#[test]
fn xline_is_never_window_selected_but_is_crossing_selected() {
    let mut xline = XLineEnt::default();
    xline.base_point = vec3(0.0, 0.0, 0.0);
    xline.direction = vec3(1.0, 0.25, 0.0);
    let (app, handles) = app_with(vec![EntityType::XLine(xline)]);
    let xline = handles[0];
    let whole_pane = (
        Point::new(0.0, 0.0),
        Point::new(pane(&app).width, pane(&app).height),
    );
    assert!(
        !box_takes(&app, whole_pane.0, whole_pane.1, false).contains(&xline),
        "an infinite line has no extent a window can hold"
    );
    let centre = at(&app, DVec3::new(0.0, 0.0, 0.0));
    let a = Point::new(centre.x - 6.0, centre.y - 6.0);
    let p = Point::new(centre.x + 6.0, centre.y + 6.0);
    assert!(box_takes(&app, a, p, true).contains(&xline));
}

#[test]
fn click_picks_an_arc_within_aperture_of_the_true_curve_outside_its_chords() {
    let (mut app, handles) = app_with(vec![upper_arc()]);
    let arc = handles[0];
    let apex_world = DVec3::new(0.0, 100.0, 0.0);
    // At this zoom the chord sagitta is far larger than the pick aperture, so
    // the apex is only within reach of the exact arc.
    zoom_in_on(&mut app, apex_world, 40.0);
    let apex = at(&app, apex_world);
    assert!(
        tessellated_click(&app, apex) != Some(arc),
        "precondition: the display chords are out of the pick aperture"
    );
    let _ = app.update(Message::ViewportMove(apex));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    let scene = &app.tabs[app.active_tab].scene;
    assert!(
        scene.selected.contains(&arc),
        "the click lies on the arc, so the arc is picked"
    );
}

/// TRIM refuses a pick on a locked-layer line and leaves the drawing as it was.
/// The command then still treats that line as a cutting edge, so a pick on an
/// unlocked crossing line is trimmed against the real locked line.
#[test]
fn trim_refuses_a_locked_layer_object_and_still_cuts_against_it() {
    let (mut app, locked) = app_with_line_on_layer(true);
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Line(codec::entities::Line::from_coords(
        10.0, -5.0, 0.0, 10.0, 5.0, 0.0,
    )));
    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    let _ = app.update(Message::ViewportMove(at(&app, DVec3::new(15.0, 0.0, 0.0))));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert!(history_has(&app, "locked layer"), "the refusal names the locked layer");
    assert!(app.tabs[i].scene.document.get_entity(locked).is_some());
    assert_eq!(app.tabs[i].scene.document.entities().count(), 2, "nothing was replaced");

    let _ = app.update(Message::ViewportMove(at(&app, DVec3::new(10.0, 3.0, 0.0))));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    let kept = app.tabs[i].scene.document.entities().any(|e| {
        matches!(e, EntityType::Line(l)
            if (l.start.x - 10.0).abs() < 1e-6
                && (l.end.x - 10.0).abs() < 1e-6
                && (l.start.y.min(l.end.y) + 5.0).abs() < 1e-6
                && l.start.y.max(l.end.y).abs() < 1e-6)
    });
    assert!(kept, "the crossing keeps the part below the locked line, from y = -5 to y = 0");
}

/// A drawing with one line on layer LOCKED, locked or not as asked.
fn app_with_line_on_layer(locked: bool) -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
    {
        let doc = &mut app.tabs[i].scene.document;
        let mut layer = codec::tables::Layer::new("LOCKED");
        layer.handle = doc.allocate_handle();
        layer.flags.locked = locked;
        let _ = doc.layers.add(layer);
    }
    let mut line = codec::entities::Line::from_coords(0.0, 0.0, 0.0, 20.0, 0.0, 0.0);
    line.common.layer = "LOCKED".into();
    let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
    succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    (app, handle)
}

fn prompt_of(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .expect("BREAK is still active")
        .prompt()
}

fn history_has(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line.history.iter().any(|entry| entry.text.contains(text))
}

/// BREAK picks a locked-layer object, refuses it with the locked-layer message,
/// leaves the line whole, and keeps asking for an object.
#[test]
fn break_refuses_a_locked_layer_object_at_the_pick_and_keeps_asking() {
    let (mut app, line) = app_with_line_on_layer(true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("BREAK"));
    let _ = app.update(Message::ViewportMove(at(&app, DVec3::new(10.0, 0.0, 0.0))));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(prompt_of(&app), "BREAK  Select object:");
    assert!(history_has(&app, "locked layer"), "the refusal names the locked layer");
    assert!(app.tabs[i].scene.document.get_entity(line).is_some());
    assert_eq!(app.tabs[i].scene.document.entities().count(), 1);
}

/// The same pick on an unlocked layer takes the object, with the pick point as
/// the first break point, and asks for the second, so the locked refusal is the
/// only difference.
#[test]
fn break_takes_an_unlocked_object_at_the_pick() {
    let (mut app, _) = app_with_line_on_layer(false);
    succeeds(&mut app, |a| a.run_command_line("BREAK"));
    let _ = app.update(Message::ViewportMove(at(&app, DVec3::new(10.0, 0.0, 0.0))));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    // The pick point is taken as the first break point, so BREAK asks for the second.
    assert_eq!(prompt_of(&app), "BREAK  Specify second break point or [First point]:");
    assert!(!history_has(&app, "locked layer"));
}

/// A locked object that is preselected is refused when BREAK starts, and BREAK
/// asks for an object instead of a break point.
#[test]
fn break_with_a_locked_preselection_refuses_and_asks_for_an_object() {
    let (mut app, line) = app_with_line_on_layer(true);
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(line);
    succeeds(&mut app, |a| a.run_command_line("BREAK"));
    assert_eq!(prompt_of(&app), "BREAK  Select object:");
    assert!(history_has(&app, "locked layer"));
    assert!(app.tabs[i].scene.document.get_entity(line).is_some());
}

/// An unlocked preselection still goes straight to the first break point.
#[test]
fn break_with_an_unlocked_preselection_asks_for_the_first_break_point() {
    let (mut app, line) = app_with_line_on_layer(false);
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(line);
    succeeds(&mut app, |a| a.run_command_line("BREAK"));
    assert_eq!(prompt_of(&app), "BREAK  Specify first break point:");
    assert!(!history_has(&app, "locked layer"));
}

/// PK1-004: with two model tiles, a double-click reads its tile-local point in the
/// tile's own frame. The LOCKED-layer LINE under the pointer in the second tile is
/// the object the double-click resolves, and it is refused with the locked-layer
/// message only then.
#[test]
fn a_double_click_in_the_second_model_tile_resolves_the_object_under_the_pointer() {
    let (mut app, _line) = app_with_line_on_layer(true);
    let i = app.active_tab;
    {
        let scene = &mut app.tabs[i].scene;
        // Two side-by-side Model tiles: the left one as it is, the right a copy.
        let live = scene.camera.borrow().clone();
        {
            let mut tiles = scene.model_tiles.borrow_mut();
            tiles[0].camera = live;
            let mut right = tiles[0].clone();
            tiles[0].rect = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            };
            right.rect = iced::Rectangle {
                x: 0.5,
                y: 0.0,
                width: 0.5,
                height: 1.0,
            };
            tiles.push(right);
        }
        assert!(scene.set_active_model_tile(1), "the second model tile is active");
    }
    succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
    let tile = app.tabs[i].scene.active_model_tile_bounds(VP.0, VP.1);
    assert!((tile.width - VP.0 / 2.0).abs() < 1.0, "the tile is half the canvas: {tile:?}");
    let tile_frame = Rectangle {
        x: 0.0,
        y: 0.0,
        width: tile.width,
        height: tile.height,
    };
    // The middle of the LINE, which runs from (0,0) to (20,0), in the second tile.
    let local = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(DVec3::new(10.0, 0.0, 0.0), tile_frame)
        .expect("the line is in front of the eye");
    let canvas = Point::new(tile.x + local.x, tile.y + local.y);

    let _ = app.update(Message::ViewportMove(canvas));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert!(
        !history_has(&app, "locked layer"),
        "a single click does not resolve the locked object"
    );
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    assert!(
        history_has(&app, "locked layer"),
        "the double-click resolves the locked LINE under the pointer in the second tile"
    );
}

/// PK1-008: a pick of an excluded type yields to the nearest object that passes the
/// selection filter. A LINE is excluded and a CIRCLE crosses it at (5,0), so the
/// click selects the CIRCLE rather than nothing.
#[test]
fn a_click_on_an_excluded_object_selects_the_next_pickable_one() {
    let mut circle = codec::entities::Circle::default();
    circle.center = Vector3::new(0.0, 0.0, 0.0);
    circle.radius = 5.0;
    let line = codec::entities::Line::from_coords(-10.0, 0.0, 0.0, 10.0, 0.0, 0.0);
    let (mut app, handles) = app_with(vec![EntityType::Line(line), EntityType::Circle(circle)]);
    let i = app.active_tab;
    app.tabs[i].scene.selection_filter.insert("LINE".to_string());
    let crossing = at(&app, DVec3::new(5.0, 0.0, 0.0));

    let _ = app.update(Message::ViewportMove(crossing));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);

    let scene = &app.tabs[i].scene;
    assert!(scene.selected.contains(&handles[1]), "the CIRCLE is picked");
    assert!(!scene.selected.contains(&handles[0]), "the excluded LINE is not");
}

/// The handle the click test picks at `cursor` with the viewport's own exact
/// screen picks, as a click in a perspective view is taken.
fn exact_click(app: &OpenCADStudio, cursor: Point) -> Option<Handle> {
    let i = app.active_tab;
    let bounds = pane(app);
    let (view, eye, wires) = app.pick_view(i, &None, bounds);
    let scene = &app.tabs[i].scene;
    let picks = scene.screen_picks(view, eye, bounds);
    hit_test::click_hit(
        cursor,
        &wires,
        view,
        eye,
        bounds,
        scene.document.header.lineweight_display,
        crate::ui::overlay::pick_box_aperture_px(app.pick_box),
        &scene.draw_depth_map(),
        Some(&picks),
    )
    .and_then(Scene::handle_from_wire_name)
}

/// KN1-064: in a perspective view a click on a large arc's true curve, where the
/// display chords lie farther away than the pick box, picks the arc. The click
/// sits at the middle of the first display chord, where the chord sags most.
#[test]
fn a_click_on_the_true_curve_of_a_large_arc_in_perspective_picks_it() {
    let (mut app, handles) = app_with(vec![upper_arc()]);
    let arc = handles[0];
    let i = app.active_tab;
    assert!(app.tabs[i]
        .scene
        .set_projection_preserving_frame(crate::scene::Projection::Perspective));
    let bounds = pane(&app);
    let (_, _, wires) = app.pick_view(i, &None, bounds);
    let wire = wires
        .iter()
        .find(|wire| wire.source_name() == arc.value().to_string())
        .expect("the arc has a wire");
    let point = |k: usize| {
        let (high, low) = wire.point_pair(k).expect("the arc's point");
        let [x, y, z] = high;
        let [lx, ly, lz] = low;
        DVec3::new(
            x as f64 + lx as f64,
            y as f64 + ly as f64,
            z as f64 + lz as f64,
        )
    };
    let (first, second) = (point(0), point(1));
    let mid_angle = (first.y.atan2(first.x) + second.y.atan2(second.x)) * 0.5;
    let true_point = DVec3::new(100.0 * mid_angle.cos(), 100.0 * mid_angle.sin(), 0.0);
    zoom_in_on(&mut app, true_point, 16.0);
    let cursor = at(&app, true_point);
    assert!(
        exact_click(&app, cursor) == Some(arc),
        "the arc's true curve is under the cursor"
    );
    assert!(
        tessellated_click(&app, cursor) != Some(arc),
        "precondition: the display chords miss the pick box at this point"
    );
}
