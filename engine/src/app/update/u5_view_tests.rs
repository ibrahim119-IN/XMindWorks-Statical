//! U5: the Properties palette's View section follows the camera after every
//! view change, typed, wheeled or sent through the control route.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{reply_ok};
use crate::entities::common::format_length;
use crate::scene::model::object::PropValue;
use codec::entities::Circle;
use codec::types::Vector3;
use codec::EntityType;

/// A new drawing with its palette built, as the palette is once it is open. A
/// view change after that must reach the View section without a rebuild.
fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app.refresh_properties();
    assert!(
        view_value(&app, "Height").is_some(),
        "the drawing palette has its View section"
    );
    app
}

/// Types one command line the way the window does, then presses Enter.
fn run_line(app: &mut OpenCADStudio, line: &str) {
    let value = format!("{}{}", app.command_line.input, line);
    let _ = app.update(Message::CommandInput(value));
    let _ = app.update(Message::CommandSubmit);
}

/// The value the drawing palette's View section shows for `label`.
fn view_value(app: &OpenCADStudio, label: &str) -> Option<String> {
    let i = app.active_tab;
    let section = app.tabs[i]
        .properties
        .sections
        .iter()
        .find(|section| section.title == "View")?;
    section
        .props
        .iter()
        .find(|prop| prop.label == label)
        .and_then(|prop| match &prop.value {
            PropValue::ReadOnly(value) => Some(value.clone()),
            _ => None,
        })
}

/// The height the camera shows now, formatted as the palette formats it.
fn camera_height(app: &OpenCADStudio) -> String {
    let camera = app.tabs[app.active_tab].scene.camera.borrow();
    format_length(camera.ortho_size() as f64 * 2.0)
}

#[test]
fn zoom_center_moves_the_view_section_to_the_new_centre_and_height() {
    let mut app = app();
    run_line(&mut app, "ZOOM C 150,-60 130");
    assert_eq!(view_value(&app, "Center X").as_deref(), Some("150.0000"));
    assert_eq!(view_value(&app, "Center Y").as_deref(), Some("-60.0000"));
    assert_eq!(view_value(&app, "Height").as_deref(), Some("130.0000"));
}

#[test]
fn zoom_extents_moves_the_view_section_with_the_camera() {
    let mut app = app();
    let i = app.active_tab;
    let mut circle = Circle::default();
    circle.center = Vector3::new(100.0, 50.0, 0.0);
    circle.radius = 20.0;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let before = view_value(&app, "Height");
    run_line(&mut app, "ZOOM E");
    assert_ne!(
        view_value(&app, "Height"),
        before,
        "ZOOM E changed the view"
    );
    assert_eq!(view_value(&app, "Height"), Some(camera_height(&app)));
}

#[test]
fn a_wheel_notch_moves_the_view_section_with_the_camera() {
    let mut app = app();
    run_line(&mut app, "ZOOM C 150,-60 130");
    let before = view_value(&app, "Height");
    let _ = app.update(Message::ViewportScroll(iced::mouse::ScrollDelta::Lines {
        x: 0.0,
        y: 1.0,
    }));
    assert_ne!(
        view_value(&app, "Height"),
        before,
        "the wheel changed the view"
    );
    assert_eq!(view_value(&app, "Height"), Some(camera_height(&app)));
}

#[test]
fn a_zoom_through_the_control_route_moves_the_view_section_too() {
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"ZOOM C 150,-60 130"}"#));
    assert_eq!(view_value(&app, "Center X").as_deref(), Some("150.0000"));
    assert_eq!(view_value(&app, "Height").as_deref(), Some("130.0000"));
}

/// A new drawing whose palette was never built: the first typed view change
/// builds it, so the View section shows the camera as the change left it.
#[test]
fn the_first_typed_view_change_builds_the_drawing_palette() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    assert!(view_value(&app, "Height").is_none(), "no palette built yet");
    run_line(&mut app, "ZOOM C 150,-60 130");
    assert_eq!(view_value(&app, "Center X").as_deref(), Some("150.0000"));
    assert_eq!(view_value(&app, "Height").as_deref(), Some("130.0000"));
}
