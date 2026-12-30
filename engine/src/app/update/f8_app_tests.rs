//! F8 Agent Q: app-layer regressions. Locked-layer edits report what they
//! skip (once per edit), scalar grip prompts take typed lengths and points,
//! and control coordinates that do not parse are refused rather than
//! dropped. Every case drives the real app owners (`update`, the command
//! feed, grip menu, control requests).

use crate::app::{GripPopup, Message, OpenCADStudio};
use crate::app::test_outcome::{refused, succeeds, reply_ok};
use crate::scene::model::object::{GripMenuAction, GripMenuItem};
use codec::entities::{Circle, LwPolyline, Text};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use iced::Point;
use serde_json::{json, Value};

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

fn add_layer(app: &mut OpenCADStudio, name: &str, locked: bool) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = doc.allocate_handle();
    layer.flags.locked = locked;
    let _ = doc.layers.add(layer);
}

fn add_on_layer(app: &mut OpenCADStudio, layer: &str, mut entity: EntityType) -> Handle {
    let i = app.active_tab;
    entity.common_mut().layer = layer.to_string();
    app.tabs[i].scene.add_entity(entity)
}

fn entity(app: &OpenCADStudio, handle: Handle) -> EntityType {
    app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("entity exists")
        .clone()
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

fn count_of(haystack: &str, needle: &str) -> usize {
    haystack.matches(needle).count()
}

/// A command-line entry typed and submitted, as the keyboard delivers it.
fn type_on_command_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.into()));
    let _ = app.update(Message::CommandSubmit);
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

fn circle_radius(app: &OpenCADStudio, handle: Handle) -> f64 {
    match entity(app, handle) {
        EntityType::Circle(circle) => circle.radius,
        other => panic!("expected a circle, found {other:?}"),
    }
}

#[test]
fn tcase_on_locked_only_text_reports_once_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true);
    let mut text = Text::new();
    text.value = "hello world".to_string();
    let handle = add_on_layer(&mut app, "LOCKED", EntityType::Text(text));
    app.tabs[i].scene.select_entities(&[handle]);
    let undo_before = app.tabs[i].history.undo_stack.len();

    succeeds(&mut app, |a| a.run_command_line("TCASE UPPER"));

    match entity(&app, handle) {
        EntityType::Text(text) => {
            assert_eq!(text.value, "hello world", "the locked text is unchanged")
        }
        other => panic!("expected text, found {other:?}"),
    }
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "no undo step for an edit that changed nothing"
    );
    let log = messages(&app);
    assert_eq!(count_of(&log, "1 was on a locked layer."), 1, "{log}");
    assert!(!log.contains("select text objects first"), "{log}");
}

#[test]
fn tcase_with_nothing_selected_still_asks_for_text() {
    let mut app = fresh_app();
    refused(&mut app, "TCASE: select text objects first.", |a| a.run_command_line("TCASE UPPER"));
    let log = messages(&app);
    assert!(log.contains("TCASE: select text objects first."), "{log}");
    assert!(!log.contains("on a locked layer"), "{log}");
}

#[test]
fn properties_colour_on_locked_only_selection_reports_once() {
    let mut app = fresh_app();
    add_layer(&mut app, "LOCKED", true);
    let line = codec::entities::Line::from_points(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    );
    add_on_layer(&mut app, "LOCKED", EntityType::Line(line.clone()));
    add_on_layer(&mut app, "LOCKED", EntityType::Line(line));
    reply_ok(&app.automation_op(r#"{"op":"select","type":"Line"}"#));
    app.refresh_properties();

    let _ = app.update(Message::PropColorChanged(codec::types::Color::Index(9)));

    let log = messages(&app);
    assert_eq!(
        count_of(&log, "2 were on a locked layer."),
        1,
        "one Properties edit reports its skips once: {log}"
    );
}

#[test]
fn properties_layer_change_on_locked_only_selection_reports_once() {
    let mut app = fresh_app();
    add_layer(&mut app, "LOCKED", true);
    let line = codec::entities::Line::from_points(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    );
    let handle = add_on_layer(&mut app, "LOCKED", EntityType::Line(line));
    reply_ok(&app.automation_op(r#"{"op":"select","type":"Line"}"#));
    app.refresh_properties();

    let _ = app.update(Message::PropLayerChanged("0".to_string()));

    let log = messages(&app);
    assert_eq!(count_of(&log, "1 was on a locked layer."), 1, "{log}");
    assert_eq!(
        entity(&app, handle).common().layer,
        "LOCKED",
        "the locked line stays put"
    );
}

#[test]
fn properties_field_blur_without_an_entered_value_reports_nothing() {
    let mut app = fresh_app();
    add_layer(&mut app, "LOCKED", true);
    let line = codec::entities::Line::from_points(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    );
    add_on_layer(&mut app, "LOCKED", EntityType::Line(line));
    reply_ok(&app.automation_op(r#"{"op":"select","type":"Line"}"#));
    app.refresh_properties();

    let _ = app.update(Message::PropGeomCommit("start_x"));

    assert!(
        !messages(&app).contains("on a locked layer"),
        "a commit with nothing typed is not an edit: {}",
        messages(&app)
    );
}

#[test]
fn explode_with_one_locked_polyline_reports_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true);
    let path = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(5.0, 0.0),
        Vector2::new(5.0, 5.0),
    ]);
    let handle = add_on_layer(&mut app, "LOCKED", EntityType::LwPolyline(path));
    app.tabs[i].scene.select_entities(&[handle]);
    let undo_before = app.tabs[i].history.undo_stack.len();

    succeeds(&mut app, |a| a.run_command_line("EXPLODE"));

    assert!(
        matches!(entity(&app, handle), EntityType::LwPolyline(_)),
        "the locked polyline is not exploded"
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    let log = messages(&app);
    assert_eq!(count_of(&log, "1 was on a locked layer."), 1, "{log}");
    assert!(app.tabs[i].active_cmd.is_none(), "no select prompt follows");
}

#[test]
fn subtract_with_one_locked_solid_reports_and_starts_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true);
    let handle = add_on_layer(
        &mut app,
        "LOCKED",
        EntityType::Solid3D(codec::entities::Solid3D::new()),
    );
    app.tabs[i].scene.select_entities(&[handle]);

    succeeds(&mut app, |a| a.run_command_line("SUBTRACT"));

    let log = messages(&app);
    assert_eq!(count_of(&log, "1 was on a locked layer."), 1, "{log}");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "SUBTRACT does not start with no editable base"
    );
}

#[test]
fn radius_grip_takes_a_typed_fraction_length() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let circle = Circle::from_center_radius(Vector3::ZERO, 2.0);
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Radius, "Radius");
    assert!(
        app.tabs[i].active_grip.is_some(),
        "the radius grip is engaged"
    );

    type_on_command_line(&mut app, "9 1/2");

    assert!(
        (circle_radius(&app, handle) - 9.5).abs() < 1e-9,
        "a typed 9 1/2 is a length of 9.5, got {}",
        circle_radius(&app, handle)
    );
    assert!(
        app.tabs[i].active_grip.is_none(),
        "the value commits the grip"
    );
}

#[test]
fn radius_grip_takes_a_typed_point_as_the_point_on_the_circle() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let circle = Circle::from_center_radius(Vector3::ZERO, 2.0);
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Radius, "Radius");
    type_on_command_line(&mut app, "3,4");

    assert!(
        (circle_radius(&app, handle) - 5.0).abs() < 1e-9,
        "the typed point (3,4) sits 5 from the centre, got {}",
        circle_radius(&app, handle)
    );
    assert!(app.tabs[i].active_grip.is_none());
}

#[test]
fn radius_grip_refuses_invalid_text_and_keeps_the_grip() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let circle = Circle::from_center_radius(Vector3::ZERO, 2.0);
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));

    pick_grip_action(&mut app, handle, 1, GripMenuAction::Radius, "Radius");
    app.command_line.last_error = None;
    type_on_command_line(&mut app, "1/x");

    assert!(
        app.command_line.last_error.is_some(),
        "invalid text says why"
    );
    assert!(
        (circle_radius(&app, handle) - 2.0).abs() < 1e-12,
        "radius unchanged"
    );
    assert!(
        app.tabs[i].active_grip.is_some(),
        "the grip is kept for a retry"
    );
    type_on_command_line(&mut app, "4");
    assert!((circle_radius(&app, handle) - 4.0).abs() < 1e-9);
}

/// One UI action through the control request channel, addressed to the
/// active document the way a client does.
fn ui_action(app: &mut OpenCADStudio, request_id: &str, name: &str, value: &str) -> Value {
    let document_id = app.tabs[app.active_tab].id;
    app.control_request(json!({
        "op": "action",
        "request_id": request_id,
        "document_id": document_id,
        "name": name,
        "value": value,
    }))
    .0
}

#[test]
fn control_drop_refuses_a_malformed_coordinate_instead_of_dropping_it() {
    let mut app = fresh_app();
    let reply = ui_action(
        &mut app,
        "f8-drop-malformed",
        "blocks_palette",
        "drop=current:Missing@10,x,5",
    );
    // The coordinate is refused before the palette item is looked up.
    assert_eq!(reply["ok"], json!(false), "{reply}");
    assert!(
        reply["error"].as_str().unwrap_or("").starts_with("drop needs @x,y"),
        "{reply}"
    );
}

#[test]
fn control_drop_accepts_a_well_formed_coordinate_past_the_item_check() {
    let mut app = fresh_app();
    let reply = ui_action(
        &mut app,
        "f8-drop-wellformed",
        "blocks_palette",
        "drop=current:Missing@10,5,2",
    );
    // The coordinate parses; the failure is the missing block, not the point.
    assert_ne!(reply["error"], json!("drop needs @x,y"), "{reply}");
}

#[test]
fn control_pdf_page_select_refuses_a_malformed_page_index() {
    let mut app = fresh_app();
    let reply = ui_action(&mut app, "f8-pages-malformed", "pdf_page_select", "0,x");
    assert_eq!(reply["ok"], json!(false), "{reply}");
    assert_eq!(reply["code"], json!("invalid_value"), "{reply}");
}
