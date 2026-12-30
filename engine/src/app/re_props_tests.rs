//! R-E item 7: a Properties length or angle field reads a typed unit form (9-1/2,
//! 45d30') whole, and plain arithmetic (9-1) still evaluates. Driven through the
//! Properties edit messages.

use crate::app::{expr_eval, Message, OpenCADStudio};
use codec::entities::{Arc, Circle};
use codec::types::Vector3;
use codec::{EntityType, Handle};

fn add_selected(app: &mut OpenCADStudio, entity: EntityType) -> Handle {
    let i = app.active_tab;
    let handle = app.tabs[i].scene.add_entity(entity);
    app.tabs[i].scene.select_entities(&[handle]);
    app.refresh_properties();
    handle
}

fn type_and_commit(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_string(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

fn circle_radius(app: &OpenCADStudio, handle: Handle) -> f64 {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Circle(circle)) => circle.radius,
        other => panic!("not a circle: {other:?}"),
    }
}

fn circle(radius: f64) -> EntityType {
    let mut circle = Circle::new();
    circle.center = Vector3::new(0.0, 0.0, 0.0);
    circle.radius = radius;
    EntityType::Circle(circle)
}

#[test]
fn a_typed_mixed_number_in_a_length_field_is_read_whole() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let handle = add_selected(&mut app, circle(3.0));

    type_and_commit(&mut app, "radius", "9-1/2");

    let expected = expr_eval::typed_length_value("9-1/2").expect("a length");
    assert!(
        (circle_radius(&app, handle) - expected).abs() < 1e-9,
        "radius {} is the length typed, not its arithmetic",
        circle_radius(&app, handle)
    );
    assert!(
        (expected - 8.5).abs() > 1e-6,
        "9-1/2 is not read as arithmetic here"
    );
}

#[test]
fn plain_arithmetic_in_a_length_field_still_evaluates() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let handle = add_selected(&mut app, circle(3.0));

    type_and_commit(&mut app, "radius", "9-1");

    assert!((circle_radius(&app, handle) - 8.0).abs() < 1e-9);
}

#[test]
fn a_dms_angle_in_an_angle_field_is_read_whole() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let mut arc = Arc::new();
    arc.center = Vector3::new(0.0, 0.0, 0.0);
    arc.radius = 5.0;
    arc.start_angle = 0.0;
    arc.end_angle = 1.0;
    let handle = add_selected(&mut app, EntityType::Arc(arc));

    type_and_commit(&mut app, "start_angle", "45d30'");

    let Some(EntityType::Arc(arc)) = app.tabs[app.active_tab].scene.document.get_entity(handle)
    else {
        panic!("the arc is still an arc");
    };
    let expected = expr_eval::typed_angle_value("45d30'").expect("an angle");
    assert!(
        (arc.start_angle - expected).abs() < 1e-9,
        "start angle {} rad, typed 45d30' is {expected} rad",
        arc.start_angle
    );
}
