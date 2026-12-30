//! F6 Agent M: grip / app-layer regressions. Every case drives the real app
//! owners (`update`, grip menu, viewport move/release, typed submit, control
//! requests, Properties commit), not re-implemented geometry.

use crate::app::{GripPopup, Message, OpenCADStudio};
use crate::scene::model::object::{GripMenuAction, GripMenuItem};
use crate::ui::popup::context_menu::GripMenuCmd;
use crate::ui::properties::FieldKey;
use codec::entities::{Line, LwPolyline};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;
use iced::Point;
use serde_json::json;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

/// A polyline with durable path identity, added to the active tab.
fn add_path(app: &mut OpenCADStudio, points: &[(f64, f64)], closed: bool) -> Handle {
    let bulged: Vec<(f64, f64, f64)> = points.iter().map(|&(x, y)| (x, y, 0.0)).collect();
    add_path_with_bulges(app, &bulged, closed)
}

/// A polyline with durable path identity; each vertex carries its own bulge
/// (the arc from that vertex to the next).
fn add_path_with_bulges(
    app: &mut OpenCADStudio,
    vertices: &[(f64, f64, f64)],
    closed: bool,
) -> Handle {
    let i = app.active_tab;
    let mut path = LwPolyline::from_points(
        vertices
            .iter()
            .map(|&(x, y, _)| Vector2::new(x, y))
            .collect(),
    );
    for (vertex, &(_, _, bulge)) in path.vertices.iter_mut().zip(vertices) {
        vertex.bulge = bulge;
    }
    path.is_closed = closed;
    let mut entity = EntityType::LwPolyline(path);
    assert!(codec::entities::ensure_path_identity(&mut entity).is_some());
    let handle = app.tabs[i].scene.add_entity(entity);
    let identified = app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .unwrap()
        .clone();
    assert!(app.tabs[i].scene.update_entity(identified));
    handle
}

fn entity(app: &OpenCADStudio, handle: Handle) -> EntityType {
    app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("entity exists")
        .clone()
}

fn path_vertices(app: &OpenCADStudio, handle: Handle) -> Vec<Vector2> {
    match entity(app, handle) {
        EntityType::LwPolyline(path) => path.vertices.iter().map(|v| v.location).collect(),
        other => panic!("expected an LWPOLYLINE, found {other:?}"),
    }
}

fn path_bulges(app: &OpenCADStudio, handle: Handle) -> Vec<f64> {
    match entity(app, handle) {
        EntityType::LwPolyline(path) => path.vertices.iter().map(|v| v.bulge).collect(),
        other => panic!("expected an LWPOLYLINE, found {other:?}"),
    }
}

/// Screen point of a world point in the test viewport (the viewport's own
/// projection, as a real pointer would see it).
fn screen_of(app: &OpenCADStudio, world: DVec3) -> Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(
            world,
            iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
        )
        .expect("the point projects into the viewport");
    Point::new(p.x, p.y)
}

/// Select `handle`, engage `grip_id` and pick `action` from its grip menu,
/// exactly as the grip context menu does.
fn pick_grip_action(
    app: &mut OpenCADStudio,
    handle: Handle,
    grip_id: usize,
    action: GripMenuAction,
    label: &'static str,
) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.grip_popup = Some(GripPopup {
        handle,
        grip_id,
        anchor: Point::ORIGIN,
        items: vec![GripMenuItem { label, action }],
        selected: 0,
        pinned: false,
    });
    let _ = app.on_grip_menu_pick(0);
}

fn set_dyn_buffer(app: &mut OpenCADStudio, role: crate::command::DynRole, text: &str) {
    let i = app.active_tab;
    let field = app.tabs[i]
        .dyn_fields
        .iter_mut()
        .find(|field| field.role == role)
        .unwrap_or_else(|| panic!("no dynamic field for {role:?}"));
    field.buffer = Some(text.to_string());
}

/// Whether `p` lies on the arc from `a` to `b` with the given DXF bulge (CCW for
/// positive bulge). Independent of the app's arc code: the centre comes from the
/// chord and sagitta, and `p` must sit on that circle inside the swept range.
fn arc_passes_through(a: Vector2, b: Vector2, bulge: f64, p: (f64, f64), tol: f64) -> bool {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let chord = (dx * dx + dy * dy).sqrt();
    let s = bulge * chord * 0.5;
    let radius = (chord * chord * 0.25 + s * s) / (2.0 * s.abs());
    // Unit normal to the right of the chord; the apex lies at `s` along it.
    let (nx, ny) = (dy / chord, -dx / chord);
    let centre = (
        (a.x + b.x) * 0.5 + nx * (s - s.signum() * radius),
        (a.y + b.y) * 0.5 + ny * (s - s.signum() * radius),
    );
    let on_circle = ((p.0 - centre.0).hypot(p.1 - centre.1) - radius).abs() <= tol;
    let sweep = 4.0 * bulge.atan();
    let start = (a.y - centre.1).atan2(a.x - centre.0);
    let at = (p.1 - centre.1).atan2(p.0 - centre.0);
    let mut travelled = at - start;
    if sweep >= 0.0 {
        travelled = travelled.rem_euclid(std::f64::consts::TAU);
    } else {
        travelled = -((start - at).rem_euclid(std::f64::consts::TAU));
    }
    let within = if sweep >= 0.0 {
        travelled >= -1e-9 && travelled <= sweep + 1e-9
    } else {
        travelled <= 1e-9 && travelled >= sweep - 1e-9
    };
    on_circle && within
}

/// Centre and radius of the circle through `a` and `b` that bulges by `bulge`
/// (DXF convention). Independent of the app's arc code.
fn arc_circle(a: Vector2, b: Vector2, bulge: f64) -> ((f64, f64), f64) {
    let (dx, dy) = (b.x - a.x, b.y - a.y);
    let chord = (dx * dx + dy * dy).sqrt();
    let s = bulge * chord * 0.5;
    let radius = (chord * chord * 0.25 + s * s) / (2.0 * s.abs());
    let (nx, ny) = (dy / chord, -dx / chord);
    let centre = (
        (a.x + b.x) * 0.5 + nx * (s - s.signum() * radius),
        (a.y + b.y) * 0.5 + ny * (s - s.signum() * radius),
    );
    (centre, radius)
}

fn on_circle(p: Vector2, circle: ((f64, f64), f64), tol: f64) -> bool {
    let ((cx, cy), radius) = circle;
    ((p.x - cx).hypot(p.y - cy) - radius).abs() <= tol
}

/// A command-line entry typed and submitted, as the keyboard delivers it.
fn type_on_command_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.into()));
    let _ = app.update(Message::CommandSubmit);
}

fn assert_point_eq(actual: Vector2, expected: (f64, f64), tol: f64, what: &str) {
    assert!(
        (actual.x - expected.0).abs() <= tol && (actual.y - expected.1).abs() <= tol,
        "{what}: {actual:?} != {expected:?}"
    );
}

#[test]
fn typed_negative_width_grip_stretch_keeps_its_side_in_preview_and_commit() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)],
        true,
    );
    let original = path_vertices(&app, handle);
    pick_grip_action(
        &mut app,
        handle,
        0,
        GripMenuAction::RectangleResize,
        "Stretch corner",
    );
    let (opposite, width_axis, height_axis) = app.tabs[i]
        .active_grip
        .as_ref()
        .and_then(|grip| grip.rectangle_frame)
        .expect("a rectangle corner grip carries its frame");

    // The live pointer is on the positive width side; the typed W is -5.
    let cursor = opposite + width_axis * 10.0 + height_axis * 3.0;
    let _ = app.on_viewport_move(screen_of(&app, cursor));
    app.sync_dyn_fields();
    set_dyn_buffer(&mut app, crate::command::DynRole::Width, "-5");
    set_dyn_buffer(&mut app, crate::command::DynRole::Height, "3");
    let _ = app.on_viewport_move(screen_of(&app, cursor));

    let expected = opposite + width_axis * -5.0 + height_axis * 3.0;
    let preview = path_vertices(&app, handle);
    assert_point_eq(
        preview[0],
        (expected.x, expected.y),
        1e-9,
        "typed W -5 must stretch to the negative side in the grip preview",
    );

    let _ = app.on_viewport_left_release();
    let committed = path_vertices(&app, handle);
    assert_eq!(
        committed, preview,
        "commit must place exactly the previewed corner"
    );
    app.undo_steps(1);
    assert_eq!(
        path_vertices(&app, handle),
        original,
        "one undo restores the rectangle"
    );
}

#[test]
fn typed_negative_width_grip_stretch_keeps_its_side_on_typed_submit() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)],
        true,
    );
    pick_grip_action(
        &mut app,
        handle,
        0,
        GripMenuAction::RectangleResize,
        "Stretch corner",
    );
    let (opposite, width_axis, height_axis) = app.tabs[i]
        .active_grip
        .as_ref()
        .and_then(|grip| grip.rectangle_frame)
        .expect("a rectangle corner grip carries its frame");
    let cursor = opposite + width_axis * 10.0 + height_axis * 3.0;
    let _ = app.on_viewport_move(screen_of(&app, cursor));
    app.sync_dyn_fields();
    set_dyn_buffer(&mut app, crate::command::DynRole::Width, "-5");
    set_dyn_buffer(&mut app, crate::command::DynRole::Height, "3");
    let _ = app.update(Message::CommandSubmit);

    let expected = opposite + width_axis * -5.0 + height_axis * 3.0;
    assert_point_eq(
        path_vertices(&app, handle)[0],
        (expected.x, expected.y),
        1e-9,
        "typed submit must keep the typed negative W",
    );
    assert!(
        app.tabs[i].active_grip.is_none(),
        "a typed grip commit finishes the edit"
    );
}

#[test]
fn convert_to_arc_then_placement_through_typed_point_is_one_undo_group() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let line = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    // Segment 0 of an open 3-vertex path: grip ids 3.. are the segment midpoints.
    pick_grip_action(
        &mut app,
        handle,
        3,
        GripMenuAction::ConvertToArc,
        "Convert to Arc",
    );
    assert!(
        app.tabs[i].active_grip.is_some(),
        "Convert to Arc enters placement"
    );

    // Typed polar point from the converted arc's midpoint grip (apex (2,-1)):
    // straight up 1.75 gives the apex (2, 0.75), an exact f64 target.
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(2.0, -1.0, 0.0)));
    app.sync_dyn_fields();
    let origin = app.tabs[i].active_grip.as_ref().unwrap().origin_world;
    let (distance, angle_deg) = (1.75_f64, 90.0_f64);
    set_dyn_buffer(
        &mut app,
        crate::command::DynRole::Distance,
        &distance.to_string(),
    );
    set_dyn_buffer(
        &mut app,
        crate::command::DynRole::Angle,
        &angle_deg.to_string(),
    );
    let angle = angle_deg.to_radians();
    let target = DVec3::new(
        origin.x + distance * angle.cos(),
        origin.y + distance * angle.sin(),
        0.0,
    );
    let _ = app.update(Message::CommandSubmit);
    if app.tabs[i].active_grip.is_some() {
        let _ = app.commit_active_grip_edit();
    }

    let path = path_vertices(&app, handle);
    let bulges = path_bulges(&app, handle);
    assert!(
        arc_passes_through(path[0], path[1], bulges[0], (target.x, target.y), 1e-9),
        "the converted arc must pass through the placed point {target:?}: bulge {}",
        bulges[0]
    );

    app.undo_steps(1);
    assert_eq!(
        entity(&app, handle),
        line,
        "one undo restores the straight segment"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps,
        "convert + placement must not leave a second undo entry behind"
    );
}

#[test]
fn convert_to_arc_placement_through_an_off_apex_point_is_exact_and_one_undo_group() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let line = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(
        &mut app,
        handle,
        3,
        GripMenuAction::ConvertToArc,
        "Convert to Arc",
    );
    // Not the apex: the arc must pass through this point, wherever it lies on it.
    let through = (3.1_f64, 1.2_f64);
    let doc = app.tabs[i].id;
    let placed = app.automation_op(
        &json!({
            "protocol": 1, "request_id": "c1", "op": "grip_drag",
            "document_id": doc, "handle": format!("{:X}", handle.value()),
            "grip_id": 3, "point": [through.0, through.1, 0.0]
        })
        .to_string(),
    );
    assert_eq!(placed["ok"], true, "{placed}");

    let path = path_vertices(&app, handle);
    let bulges = path_bulges(&app, handle);
    assert!(
        arc_passes_through(path[0], path[1], bulges[0], through, 1e-9),
        "the arc must pass through the placed point {through:?}: bulge {}",
        bulges[0]
    );
    assert!(
        !arc_passes_through(
            path[0],
            path[1],
            bulges[0],
            (through.0 + 0.01, through.1),
            1e-9
        ),
        "negative control: the oracle must reject a point off the arc"
    );
    app.undo_steps(1);
    assert_eq!(
        entity(&app, handle),
        line,
        "one undo restores the straight segment"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), before_steps);
}

#[test]
fn chprop_refused_bulge_reports_a_message_before_any_undo_step() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (2.0, 0.0), (4.0, 1.0)], false);
    let original = entity(&app, handle);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.tabs[i].dirty = false;
    let undo_before = app.tabs[i].history.undo_stack.len();
    app.command_line.last_error = None;

    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("bulge"), "not-a-number".to_string());
    let _ = app.update(Message::PropGeomCommit("bulge"));
    app.finish_pending_history(i);

    assert!(
        app.command_line.last_error.is_some(),
        "a refused bulge must say why"
    );
    assert_eq!(
        entity(&app, handle),
        original,
        "the refused bulge changes nothing"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert!(!app.tabs[i].dirty);
}

#[test]
fn chprop_valid_width_records_one_undo_step_and_dirties_the_drawing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (2.0, 0.0), (4.0, 1.0)], false);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.tabs[i].dirty = false;
    let undo_before = app.tabs[i].history.undo_stack.len();

    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("global_width"), "2".to_string());
    let _ = app.update(Message::PropGeomCommit("global_width"));
    app.finish_pending_history(i);

    let EntityType::LwPolyline(path) = entity(&app, handle) else {
        panic!("expected an LWPOLYLINE");
    };
    assert_eq!(path.constant_width, 2.0, "a valid width is applied");
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before + 1,
        "one undo step"
    );
    assert!(app.tabs[i].dirty, "an applied edit dirties the drawing");
}

#[test]
fn escape_after_convert_to_arc_restores_the_straight_segment() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let line = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(
        &mut app,
        handle,
        3,
        GripMenuAction::ConvertToArc,
        "Convert to Arc",
    );
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(2.0, -1.5, 0.0)));
    assert_ne!(
        entity(&app, handle),
        line,
        "the preview shows the arc while placing"
    );
    let _ = app.update(Message::CommandEscape);

    assert!(app.tabs[i].active_grip.is_none(), "Escape ends placement");
    assert_eq!(
        entity(&app, handle),
        line,
        "Escape restores the straight segment"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), before_steps);
}

#[test]
fn grip_menu_undo_during_add_vertex_placement_cancels_and_never_moves_old_vertices() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0), (8.0, 2.0)],
        false,
    );
    let original = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(&mut app, handle, 1, GripMenuAction::AddVertex, "Add Vertex");
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(4.0, 3.0, 0.0)));
    assert_eq!(
        path_vertices(&app, handle).len(),
        5,
        "placement shows the provisional vertex"
    );

    let _ = app.on_grip_context_pick(GripMenuCmd::Undo);
    assert!(
        app.tabs[i].active_grip.is_none(),
        "Undo cancels the placement"
    );
    assert_eq!(
        entity(&app, handle),
        original,
        "Undo restores the original path"
    );

    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(4.0, -3.0, 0.0)));
    let _ = app.on_viewport_left_release();
    assert_eq!(
        entity(&app, handle),
        original,
        "moving after Undo must not move any existing vertex"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps,
        "no undo entry for a cancelled placement"
    );
}

#[test]
fn chprop_invalid_width_reports_a_message_and_leaves_no_undo_or_dirty_state() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (2.0, 0.0), (4.0, 1.0)], false);
    let original = entity(&app, handle);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.tabs[i].dirty = false;
    let undo_before = app.tabs[i].history.undo_stack.len();
    app.command_line.last_error = None;

    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom("global_width"), "-1".to_string());
    let _ = app.update(Message::PropGeomCommit("global_width"));
    app.finish_pending_history(i);

    assert!(
        app.command_line.last_error.is_some(),
        "an invalid width must report why it was refused"
    );
    assert_eq!(
        entity(&app, handle),
        original,
        "the refused width changes nothing"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "no undo entry for a refused edit"
    );
    assert!(
        !app.tabs[i].dirty,
        "a refused edit does not dirty the drawing"
    );
}

#[test]
fn hot_grip_stays_on_the_same_vertex_when_add_vertex_inserts_before_it() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0), (8.0, 2.0)],
        false,
    );
    let original = path_vertices(&app, handle);

    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.tabs[i].hot_grips.insert((handle, 3));
    pick_grip_action(&mut app, handle, 1, GripMenuAction::AddVertex, "Add Vertex");
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(4.0, 3.0, 0.0)));
    let _ = app.on_viewport_left_release();

    let vertices = path_vertices(&app, handle);
    assert_eq!(vertices.len(), 5);
    assert_eq!(
        vertices[4], original[3],
        "the inserted vertex is before the old vertex 3"
    );
    assert!(
        app.tabs[i].hot_grips.contains(&(handle, 4)),
        "the hot grip follows its physical vertex to index 4: {:?}",
        app.tabs[i].hot_grips
    );
    assert!(
        !app.tabs[i].hot_grips.contains(&(handle, 3)),
        "the hot grip must not stay on the shifted index"
    );
}

#[test]
fn add_vertex_on_a_straight_segment_keeps_both_halves_straight() {
    let mut app = fresh_app();
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0), (8.0, 2.0)],
        false,
    );

    pick_grip_action(&mut app, handle, 1, GripMenuAction::AddVertex, "Add Vertex");
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(4.0, 3.0, 0.0)));
    let _ = app.on_viewport_left_release();

    let bulges = path_bulges(&app, handle);
    assert_eq!(bulges.len(), 5);
    assert!(
        bulges.iter().all(|bulge| *bulge == 0.0),
        "a straight segment split by Add Vertex stays straight: {bulges:?}"
    );
}

#[test]
fn undo_and_redo_keep_the_hot_grip_on_its_physical_vertex() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0), (8.0, 2.0)],
        false,
    );

    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.tabs[i].hot_grips.insert((handle, 3));
    pick_grip_action(&mut app, handle, 1, GripMenuAction::AddVertex, "Add Vertex");
    let _ = app.on_viewport_move(screen_of(&app, DVec3::new(4.0, 3.0, 0.0)));
    let _ = app.on_viewport_left_release();
    assert!(app.tabs[i].hot_grips.contains(&(handle, 4)));

    let _ = app.update(Message::Undo);
    assert_eq!(path_vertices(&app, handle).len(), 4);
    assert!(
        app.tabs[i].hot_grips.contains(&(handle, 3)),
        "undo restores the hot grip on the same physical vertex: {:?}",
        app.tabs[i].hot_grips
    );
    let _ = app.update(Message::Redo);
    assert_eq!(path_vertices(&app, handle).len(), 5);
    assert!(
        app.tabs[i].hot_grips.contains(&(handle, 4)),
        "redo follows the vertex again"
    );
}

#[test]
fn removing_a_vertex_remaps_hot_grip_and_properties_vertex_by_identity() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0), (8.0, 2.0)],
        false,
    );
    let original = path_vertices(&app, handle);

    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.refresh_properties();
    app.tabs[i].hot_grips.insert((handle, 3));
    app.tabs[i].properties.prop_vertex = 2;
    pick_grip_action(
        &mut app,
        handle,
        0,
        GripMenuAction::RemoveVertex,
        "Remove Vertex",
    );

    let vertices = path_vertices(&app, handle);
    assert_eq!(vertices.len(), 3, "the first vertex is removed");
    assert_eq!(vertices[0], original[1]);
    assert!(
        app.tabs[i].hot_grips.contains(&(handle, 2)),
        "hot grip stays on vertex (8,2)"
    );
    assert!(!app.tabs[i].hot_grips.contains(&(handle, 3)));
    assert_eq!(
        app.tabs[i].properties.prop_vertex, 1,
        "the Current Vertex follows (6,0)"
    );
}

#[test]
fn remove_vertex_on_a_two_vertex_path_reports_why_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (5.0, 0.0)], false);
    let original = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();
    app.tabs[i].dirty = false;
    app.command_line.last_error = None;

    pick_grip_action(
        &mut app,
        handle,
        0,
        GripMenuAction::RemoveVertex,
        "Remove Vertex",
    );
    app.finish_pending_history(i);

    assert!(
        app.command_line.last_error.is_some(),
        "the refusal must say why"
    );
    assert_eq!(entity(&app, handle), original);
    assert_eq!(app.tabs[i].history.undo_stack.len(), before_steps);
    assert!(!app.tabs[i].dirty);
}

#[test]
fn one_shot_grip_action_that_changes_nothing_pushes_no_undo() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (2.0, 0.0), (6.0, 0.0)], false);
    let original = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();
    app.tabs[i].dirty = false;

    // Segment 0 is already straight: Convert to Line changes nothing.
    pick_grip_action(
        &mut app,
        handle,
        3,
        GripMenuAction::ConvertToLine,
        "Convert to Line",
    );
    app.finish_pending_history(i);

    assert_eq!(entity(&app, handle), original);
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps,
        "a no-op grip action records no undo"
    );
    assert!(!app.tabs[i].dirty);
}

#[test]
fn json_grip_drag_places_the_grip_at_the_exact_f64_target_and_reports_a_no_op() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(2.0, 0.0, 0.0),
        )));
    let hex = format!("{:X}", handle.value());
    let doc = app.tabs[i].id;

    let moved = app.automation_op(
        &json!({
            "protocol": 1, "request_id": "g1", "op": "grip_drag", "document_id": doc,
            "handle": hex, "grip_id": 1, "point": [10.123456789, 5.0, 0.0]
        })
        .to_string(),
    );
    assert_eq!(moved["ok"], true, "{moved}");
    let EntityType::Line(line) = entity(&app, handle) else {
        panic!("expected a LINE");
    };
    assert_eq!(line.end.x, 10.123456789, "x lands on the exact f64 target");
    assert_eq!(line.end.y, 5.0, "y lands on the exact f64 target");
    assert!(app.tabs[i].active_grip.is_none());

    let before = entity(&app, handle);
    let noop = app.automation_op(
        &json!({
            "protocol": 1, "request_id": "g2", "op": "grip_drag", "document_id": doc,
            "handle": hex, "grip_id": 1, "point": [10.123456789, 5.0, 0.0]
        })
        .to_string(),
    );
    assert_eq!(noop["ok"], false, "a no-op target is not a success: {noop}");
    assert!(
        app.tabs[i].active_grip.is_none(),
        "a no-op target clears the grip"
    );
    assert_eq!(entity(&app, handle), before);
}

#[test]
fn add_vertex_typed_point_places_the_new_vertex_exactly_as_two_arc_pieces() {
    let mut app = fresh_app();
    let i = app.active_tab;
    // Segment 1 (from vertex 1 to vertex 2) is an arc; Add Vertex splits it.
    let handle = add_path_with_bulges(
        &mut app,
        &[(0.0, 0.0, 0.0), (4.0, 0.0, 0.5), (8.0, 0.0, 0.0)],
        false,
    );
    let original_vertices = path_vertices(&app, handle);
    let original_bulges = path_bulges(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(&mut app, handle, 1, GripMenuAction::AddVertex, "Add Vertex");
    assert!(
        app.tabs[i].active_grip.is_some(),
        "Add Vertex enters placement"
    );
    type_on_command_line(&mut app, "30,-60");

    assert!(
        app.tabs[i].active_grip.is_none(),
        "a typed point places and commits the grip"
    );
    let vertices = path_vertices(&app, handle);
    let bulges = path_bulges(&app, handle);
    assert_eq!(vertices.len(), 4, "one vertex was inserted");
    assert_point_eq(
        vertices[2],
        (30.0, -60.0),
        1e-9,
        "the new vertex is the typed point",
    );
    assert_point_eq(vertices[1], (4.0, 0.0), 1e-9, "the arc start is unchanged");
    assert_point_eq(vertices[3], (8.0, 0.0), 1e-9, "the arc end is unchanged");
    assert_eq!(bulges[0], 0.0, "the straight segment stays straight");
    assert!(
        bulges[1] != 0.0 && bulges[2] != 0.0,
        "both pieces stay arcs: {bulges:?}"
    );
    // One circle through A, P and B: each piece's circle carries the other
    // piece's ends.
    let first = arc_circle(vertices[1], vertices[2], bulges[1]);
    let second = arc_circle(vertices[2], vertices[3], bulges[2]);
    assert!(
        on_circle(vertices[3], first, 1e-9),
        "the first piece passes through B"
    );
    assert!(
        on_circle(vertices[1], second, 1e-9),
        "the second piece passes through A"
    );
    assert!(
        (first.0 .0 - second.0 .0).abs() <= 1e-9 && (first.0 .1 - second.0 .1).abs() <= 1e-9,
        "both pieces lie on one circle: {first:?} vs {second:?}"
    );

    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps + 1,
        "insert + placement is one undo group"
    );
    // The path identity counter never moves backwards (ids are not reused after
    // undo), so the oracle is the path geometry, not the identity record.
    app.undo_steps(1);
    assert_eq!(
        path_vertices(&app, handle),
        original_vertices,
        "one undo restores the arc's vertices"
    );
    assert_eq!(
        path_bulges(&app, handle),
        original_bulges,
        "one undo restores the arc's bulges"
    );
}

#[test]
fn convert_to_arc_placement_takes_a_typed_relative_point_from_the_grip_base() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let line = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(
        &mut app,
        handle,
        3,
        GripMenuAction::ConvertToArc,
        "Convert to Arc",
    );
    let base = app.tabs[i].active_grip.as_ref().unwrap().origin_world;
    type_on_command_line(&mut app, "@0,-10");

    assert!(
        app.tabs[i].active_grip.is_none(),
        "a typed point places and commits the arc"
    );
    let path = path_vertices(&app, handle);
    let bulges = path_bulges(&app, handle);
    assert!(
        arc_passes_through(path[0], path[1], bulges[0], (base.x, base.y - 10.0), 1e-9),
        "the arc must pass through base + (0,-10) = ({}, {}): bulge {}",
        base.x,
        base.y - 10.0,
        bulges[0]
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps + 1,
        "convert + placement is one undo group"
    );
    app.undo_steps(1);
    assert_eq!(entity(&app, handle), line, "one undo restores the line");
}

#[test]
fn stretch_vertex_grip_takes_a_typed_absolute_point_exactly() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let original = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Stretch, "Stretch");
    assert!(
        app.tabs[i].active_grip.is_some(),
        "Stretch engages the vertex grip"
    );
    type_on_command_line(&mut app, "10,5");

    assert!(
        app.tabs[i].active_grip.is_none(),
        "the typed point commits the grip"
    );
    assert_point_eq(
        path_vertices(&app, handle)[1],
        (10.0, 5.0),
        1e-9,
        "the vertex lands on the typed point",
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        before_steps + 1,
        "one undo group"
    );
    app.undo_steps(1);
    assert_eq!(
        entity(&app, handle),
        original,
        "one undo restores the vertex"
    );
}

#[test]
fn stretch_vertex_grip_takes_a_typed_polar_point_from_the_grip_base() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Stretch, "Stretch");
    let base = app.tabs[i].active_grip.as_ref().unwrap().origin_world;
    type_on_command_line(&mut app, "@2<90");

    assert!(
        app.tabs[i].active_grip.is_none(),
        "the typed point commits the grip"
    );
    assert_point_eq(
        path_vertices(&app, handle)[1],
        (base.x, base.y + 2.0),
        1e-9,
        "@2<90 is two units up from the grip base",
    );
}

#[test]
fn rectangle_corner_takes_a_typed_point_from_the_command_line() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(
        &mut app,
        &[(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)],
        true,
    );
    let original = path_vertices(&app, handle);
    pick_grip_action(
        &mut app,
        handle,
        0,
        GripMenuAction::RectangleResize,
        "Stretch corner",
    );
    assert!(app.tabs[i].active_grip.is_some());

    type_on_command_line(&mut app, "-2,-3");

    assert!(
        app.tabs[i].active_grip.is_none(),
        "the typed corner commits the grip"
    );
    assert_point_eq(
        path_vertices(&app, handle)[0],
        (-2.0, -3.0),
        1e-9,
        "the corner lands on the typed point",
    );
    assert_ne!(path_vertices(&app, handle), original);
    app.undo_steps(1);
    assert_eq!(
        path_vertices(&app, handle),
        original,
        "one undo restores the rectangle"
    );
}

#[test]
fn invalid_typed_text_reports_why_and_keeps_the_grip_edit_alive() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_path(&mut app, &[(0.0, 0.0), (4.0, 0.0), (4.0, 3.0)], false);
    let original = entity(&app, handle);
    let before_steps = app.tabs[i].history.undo_stack.len();

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Stretch, "Stretch");
    app.command_line.last_error = None;
    type_on_command_line(&mut app, "abc");

    assert!(
        app.command_line.last_error.is_some(),
        "invalid text must say why it was refused"
    );
    assert!(
        app.tabs[i].active_grip.is_some(),
        "invalid text keeps the grip edit alive"
    );
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "invalid text is not dispatched as a command"
    );
    assert_eq!(entity(&app, handle), original, "the model is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), before_steps);

    // The same grip still takes a valid point afterwards.
    type_on_command_line(&mut app, "10,5");
    assert!(app.tabs[i].active_grip.is_none());
    assert_point_eq(
        path_vertices(&app, handle)[1],
        (10.0, 5.0),
        1e-9,
        "a corrected point places",
    );
}
