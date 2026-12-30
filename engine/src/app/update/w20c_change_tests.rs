//! W20-C: CHANGE (PA1-001), through the command line and the command object,
//! with the AutoCAD 2027 measurements the brief gives.

use crate::app::{Message, OpenCADStudio};
use crate::app::test_outcome::{refused, reply_ok, succeeds};
use crate::command::StepInput;
use codec::entities::{Arc, Circle, Insert, Line, Text};
use codec::tables::Layer;
use codec::types::{LineWeight, Transparency, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    app
}

fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// The last history line, without the "ⓘ " prompt marker that push_info adds.
fn last_line(app: &OpenCADStudio) -> String {
    let line = history(app).lines().last().unwrap_or_default().to_string();
    line.strip_prefix("ⓘ ").map(str::to_string).unwrap_or(line)
}

/// Types one line at the command line, as the user does.
fn submit_line(app: &mut OpenCADStudio, line: &str) {
    let _ = app.update(Message::CommandInput(line.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// A click at the change point or a prompt, in world coordinates.
fn click(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn add(app: &mut OpenCADStudio, entity: EntityType) -> Handle {
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(entity)
}

fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    for handle in handles {
        app.tabs[i].scene.selected.insert(*handle);
    }
}

fn entity(app: &OpenCADStudio, handle: Handle) -> EntityType {
    app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .cloned()
        .expect("the object is in the drawing")
}

fn line_of(app: &OpenCADStudio, handle: Handle) -> ((f64, f64, f64), (f64, f64, f64)) {
    match entity(app, handle) {
        EntityType::Line(line) => (
            (line.start.x, line.start.y, line.start.z),
            (line.end.x, line.end.y, line.end.z),
        ),
        other => panic!("expected a line, found {other:?}"),
    }
}

fn line(from: (f64, f64), to: (f64, f64)) -> EntityType {
    EntityType::Line(Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    ))
}

fn circle(center: (f64, f64), radius: f64) -> EntityType {
    EntityType::Circle(Circle::from_center_radius(Vector3::new(center.0, center.1, 0.0), radius))
}

fn radius_of(app: &OpenCADStudio, handle: Handle) -> f64 {
    match entity(app, handle) {
        EntityType::Circle(circle) => circle.radius,
        other => panic!("expected a circle, found {other:?}"),
    }
}

#[test]
fn change_point_moves_the_nearer_end_of_each_line() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let b = add(&mut app, line((0.0, 10.0), (10.0, 10.0)));
    select(&mut app, &[a, b]);
    submit_line(&mut app, "CHANGE");
    assert_eq!(last_line(&app), "Specify change point or [Properties]:");
    click(&mut app, 8.0, 5.0);
    assert_eq!(line_of(&app, a), ((0.0, 0.0, 0.0), (8.0, 5.0, 0.0)));
    assert_eq!(line_of(&app, b), ((0.0, 10.0, 0.0), (8.0, 5.0, 0.0)));
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "CHANGE ends after the point");
}

/// One UNDO restores every object a CHANGE changed.
#[test]
fn one_undo_restores_everything_a_change_point_moved() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let b = add(&mut app, line((0.0, 10.0), (10.0, 10.0)));
    select(&mut app, &[a, b]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 8.0, 5.0);
    let _ = app.update(Message::Undo);
    assert_eq!(line_of(&app, a), ((0.0, 0.0, 0.0), (10.0, 0.0, 0.0)));
    assert_eq!(line_of(&app, b), ((0.0, 10.0, 0.0), (10.0, 10.0, 0.0)));
}

#[test]
fn change_point_with_orthomode_projects_the_moved_end() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.ortho_mode = true;
    let a = add(&mut app, line((100.0, 0.0), (110.0, 3.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 120.0, 8.0);
    assert_eq!(line_of(&app, a), ((100.0, 0.0, 0.0), (120.0, 0.0, 0.0)));
}

#[test]
fn change_point_on_a_circle_sets_the_radius_to_the_distance() {
    let mut app = fresh_app();
    let c = add(&mut app, circle((0.0, 0.0), 5.0));
    select(&mut app, &[c]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 8.0, 6.0);
    assert!((radius_of(&app, c) - 10.0).abs() < 1e-9, "radius {}", radius_of(&app, c));
}

/// With other objects in the set the point is used for them, the circle reports
/// "Change point ignored", and its radius is asked next.
#[test]
fn a_circle_with_other_objects_asks_for_its_radius_next() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let c = add(&mut app, circle((50.0, 0.0), 5.0));
    select(&mut app, &[a, c]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 8.0, 5.0);
    assert!(history(&app).contains("Change point ignored"), "{}", history(&app));
    assert_eq!(last_line(&app), "Specify new circle radius <no change>:");
    click(&mut app, 60.0, 0.0);
    assert!((radius_of(&app, c) - 10.0).abs() < 1e-9, "radius {}", radius_of(&app, c));
    assert_eq!(
        line_of(&app, a),
        ((0.0, 0.0, 0.0), (8.0, 5.0, 0.0)),
        "the line takes the point when the command ends"
    );
}

#[test]
fn an_arc_alone_has_no_changeable_object_and_nothing_changes() {
    let mut app = fresh_app();
    let mut arc = Arc::new();
    arc.center = Vector3::new(0.0, 0.0, 0.0);
    arc.radius = 5.0;
    arc.start_angle = 0.0;
    arc.end_angle = 1.0;
    let a = add(&mut app, EntityType::Arc(arc));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 8.0, 8.0);
    assert!(history(&app).contains("No changeable object selected"), "{}", history(&app));
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
}

fn text_object(value: &str, height: f64) -> EntityType {
    let mut text = Text::new();
    text.value = value.to_string();
    text.insertion_point = Vector3::new(0.0, 0.0, 0.0);
    text.height = height;
    text.style = "Standard".to_string();
    EntityType::Text(text)
}

/// Enter at the change point runs the text prompts in AutoCAD's order; Enter
/// keeps each value. The measured run moved the text, set height 4 and rotation
/// 30 degrees, and kept the string.
#[test]
fn enter_at_the_change_point_runs_the_text_prompts_in_order() {
    let mut app = fresh_app();
    let t = add(&mut app, text_object("ABC", 2.5));
    select(&mut app, &[t]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new text insertion point <no change>:");
    click(&mut app, 70.0, 70.0);
    assert_eq!(last_line(&app), "Enter new text style <Standard>:");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new height <2.5000>:");
    submit_line(&mut app, "4");
    assert_eq!(last_line(&app), "Specify new rotation angle <0>:");
    submit_line(&mut app, "30");
    assert_eq!(last_line(&app), "Enter new text <ABC>:");
    submit_line(&mut app, "");
    match entity(&app, t) {
        EntityType::Text(text) => {
            assert_eq!((text.insertion_point.x, text.insertion_point.y), (70.0, 70.0));
            assert_eq!(text.height, 4.0);
            assert!((text.rotation - 30.0_f64.to_radians()).abs() < 1e-12, "rotation {}", text.rotation);
            assert_eq!(text.value, "ABC");
        }
        other => panic!("expected text, found {other:?}"),
    }
}

/// Enter at the change point on one block reference asks its insertion point,
/// then its rotation in degrees. (20,20) and 45 give insertion (20,20) and
/// rotation 0.785398 radians.
#[test]
fn enter_at_the_change_point_runs_the_block_prompts() {
    let mut app = fresh_app();
    let b = add(&mut app, EntityType::Insert(Insert::new("BLKA", Vector3::new(0.0, 0.0, 0.0))));
    select(&mut app, &[b]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new block insertion point <no change>:");
    click(&mut app, 20.0, 20.0);
    assert_eq!(last_line(&app), "Specify new block rotation angle <0>:");
    submit_line(&mut app, "45");
    match entity(&app, b) {
        EntityType::Insert(insert) => {
            assert_eq!((insert.insert_point.x, insert.insert_point.y), (20.0, 20.0));
            assert!((insert.rotation - 0.785398).abs() < 1e-6, "rotation {}", insert.rotation);
        }
        other => panic!("expected insert, found {other:?}"),
    }
}

/// The Properties keyword: each measured property, then Enter, in one undo step.
#[test]
fn properties_set_the_measured_values_and_one_undo_takes_them_back() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "Properties");
    assert_eq!(
        last_line(&app),
        "Enter property to change [Color/Elev/LAyer/LType/ltScale/LWeight/Thickness/TRansparency/Material/Annotative]:"
    );
    submit_line(&mut app, "Color");
    assert_eq!(last_line(&app), "New color [Truecolor/COlorbook] <BYLAYER>:");
    submit_line(&mut app, "1");
    submit_line(&mut app, "Elev");
    submit_line(&mut app, "5");
    submit_line(&mut app, "ltScale");
    submit_line(&mut app, "2");
    submit_line(&mut app, "LWeight");
    submit_line(&mut app, "0.3");
    submit_line(&mut app, "Thickness");
    submit_line(&mut app, "3");
    submit_line(&mut app, "TRansparency");
    submit_line(&mut app, "40");
    submit_line(&mut app, "");
    let EntityType::Line(line) = entity(&app, a) else { panic!("expected a line") };
    assert_eq!(line.start.z, 5.0);
    assert_eq!(line.end.z, 5.0);
    assert_eq!(line.common.color, codec::types::Color::Index(1));
    assert_eq!(line.common.linetype_scale, 2.0);
    assert_eq!(line.common.line_weight, LineWeight::Value(30));
    assert_eq!(line.thickness, 3.0);
    assert_eq!(line.common.transparency, Transparency::from_percent(0.4));
    let _ = app.update(Message::Undo);
    let EntityType::Line(line) = entity(&app, a) else { panic!("expected a line") };
    assert_eq!(line.start.z, 0.0, "one undo takes back the elevation");
    assert_eq!(line.thickness, 0.0, "and the thickness");
    assert_eq!(line.common.color, codec::types::Color::ByLayer, "and the colour");
}

#[test]
fn material_is_refused_and_the_property_prompt_stays_up() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "Properties");
    submit_line(&mut app, "Material");
    assert!(
        history(&app).contains("CHANGE: Material is not kept on objects in TYREX."),
        "{}",
        history(&app)
    );
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "the prompt stays up");
}

/// A refused value changes nothing and asks again; Escape ends the command
/// with nothing changed.
#[test]
fn a_refused_property_value_changes_nothing_and_escape_cancels() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "Properties");
    submit_line(&mut app, "LTScale");
    submit_line(&mut app, "0");
    assert!(history(&app).contains("CHANGE: invalid value '0' for LTSCALE."), "{}", history(&app));
    let EntityType::Line(line) = entity(&app, a) else { panic!("expected a line") };
    assert_eq!(line.common.linetype_scale, 1.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    let EntityType::Line(line) = entity(&app, a) else { panic!("expected a line") };
    assert_eq!(line.common.linetype_scale, 1.0);
}

/// CHANGE Properties LAyer and CHPROP LAYER write the same layer name. The layer
/// handle is not checked: CHANGE's replacement loses it in the scene's shared
/// `preserve_storage_data_from` step, which is open (see the W20-C report).
#[test]
fn change_properties_layer_and_chprop_layer_reach_the_same_setter() {
    let mut app = fresh_app();
    let i = app.active_tab;
    {
        let doc = &mut app.tabs[i].scene.document;
        let mut layer = Layer::new("W20LAYER");
        layer.handle = doc.allocate_handle();
        doc.layers.add(layer).expect("layer added");
    }
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let b = add(&mut app, line((0.0, 5.0), (10.0, 5.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "Properties");
    submit_line(&mut app, "LAyer");
    submit_line(&mut app, "W20LAYER");
    submit_line(&mut app, "");
    select(&mut app, &[b]);
    submit_line(&mut app, "CHPROP LAYER W20LAYER");
    let layer_of = |app: &OpenCADStudio, h: Handle| entity(app, h).common().layer.clone();
    let handle_of = |app: &OpenCADStudio, h: Handle| entity(app, h).common().layer_handle;
    assert_eq!(layer_of(&app, a), "W20LAYER");
    assert_eq!(layer_of(&app, b), "W20LAYER");
    assert!(
        handle_of(&app, a).is_some(),
        "CHANGE keeps the layer's handle"
    );
    assert_eq!(
        handle_of(&app, a),
        handle_of(&app, b),
        "both carry the layer's handle"
    );
}

fn add_locked_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = Layer::new(name);
    layer.handle = doc.allocate_handle();
    layer.flags.locked = true;
    doc.layers.add(layer).expect("layer added");
}

/// CHPROP checks its value before it skips locked objects: an invalid colour on a
/// locked-only selection is refused, and the object, selection, revision and
/// history stay as they were.
#[test]
fn chprop_refuses_an_invalid_value_on_locked_only_objects_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_locked_layer(&mut app, "LOCKED");
    let mut locked_line = line((0.0, 0.0), (10.0, 0.0));
    locked_line.common_mut().layer = "LOCKED".to_string();
    let locked = add(&mut app, locked_line);
    select(&mut app, &[locked]);
    let model_before = format!("{:?}", entity(&app, locked));
    let selected_before = app.tabs[i].scene.selected.clone();
    let revision_before = app.tabs[i].scene.entity_revision;
    let undo_before = app.tabs[i].history.undo_stack.len();

    refused(&mut app, "CHPROP: invalid value 'banana' for COLOR.", |a| {
        a.run_command_line("CHPROP COLOR banana")
    });

    assert_eq!(format!("{:?}", entity(&app, locked)), model_before, "the object is unchanged");
    assert_eq!(app.tabs[i].scene.selected, selected_before, "the selection is unchanged");
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before, "no revision");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step");
}

/// A valid colour on a locked-only selection still reports the lock and changes nothing.
#[test]
fn chprop_with_a_valid_value_on_locked_only_objects_reports_the_lock() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_locked_layer(&mut app, "LOCKED");
    let mut locked_line = line((0.0, 0.0), (10.0, 0.0));
    locked_line.common_mut().layer = "LOCKED".to_string();
    let locked = add(&mut app, locked_line);
    select(&mut app, &[locked]);
    let model_before = format!("{:?}", entity(&app, locked));
    let undo_before = app.tabs[i].history.undo_stack.len();

    succeeds(&mut app, |a| a.run_command_line("CHPROP COLOR red"));

    assert!(history(&app).contains("1 was on a locked layer."), "{}", history(&app));
    assert_eq!(format!("{:?}", entity(&app, locked)), model_before, "the object is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step");
}

/// A point given to a single TEXT moves it, then asks its style, height, rotation
/// and string in turn. There is no insertion-point prompt (AutoCAD 2027, pa1-001-more).
#[test]
fn a_point_on_a_single_text_moves_it_then_asks_its_properties() {
    let mut app = fresh_app();
    let t = add(&mut app, text_object("LEFT", 2.5));
    select(&mut app, &[t]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 20.0, 20.0);
    assert_eq!(last_line(&app), "Enter new text style <Standard>:");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new height <2.5000>:");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new rotation angle <0>:");
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Enter new text <LEFT>:");
    submit_line(&mut app, "");
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "CHANGE ends after the string"
    );
    match entity(&app, t) {
        EntityType::Text(text) => {
            assert_eq!(
                (text.insertion_point.x, text.insertion_point.y),
                (20.0, 20.0)
            );
            assert_eq!(text.value, "LEFT");
        }
        other => panic!("expected text, found {other:?}"),
    }
}

/// A justified TEXT given a point moves its alignment point there, and its start
/// point moves with it by the same offset: the offset depends on the text, not on
/// where it is.
#[test]
fn a_point_on_justified_text_moves_the_anchor_and_the_start_moves_with_it() {
    let mut app = fresh_app();
    let t = add(&mut app, justified_text("MID", 2.5, (50.0, 10.0)));
    change_text_at(&mut app, t, 50.0, 10.0);
    let (start, anchor) = justified_points(&app, t);
    assert_eq!(
        anchor,
        (50.0, 10.0),
        "the first point sets the alignment point"
    );
    change_text_at(&mut app, t, 60.0, 20.0);
    let (moved, anchor) = justified_points(&app, t);
    assert_eq!(
        anchor,
        (60.0, 20.0),
        "the alignment point moves to the point"
    );
    assert!(
        (moved.0 - start.0 - 10.0).abs() < 1e-9 && (moved.1 - start.1 - 10.0).abs() < 1e-9,
        "the start point moves by the same offset: {start:?} -> {moved:?}"
    );
    assert!(
        start != anchor,
        "the start point is offset from the alignment point"
    );
}

/// AutoCAD 2027 (pa1-001-more): MC "MID" at 50,10 with height 2.5, given 60,20,
/// takes the alignment point (60,20) and the start point (57.0833, 18.75). Needs
/// AutoCAD's txt.shx, as the other AutoCAD-measured text tests do.
#[test]
#[ignore = "needs AutoCAD's txt.shx"]
fn autocad_justified_mid_start_point_matches_the_log() {
    let mut app = fresh_app();
    let i = app.active_tab;
    {
        let doc = &mut app.tabs[i].scene.document;
        let mut style = codec::TextStyle::new("STXT");
        style.font_file = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\txt.shx".into();
        let _ = doc.text_styles.add(style);
    }
    let t = add(
        &mut app,
        justified_text_in("MID", 2.5, (50.0, 10.0), "STXT"),
    );
    change_text_at(&mut app, t, 60.0, 20.0);
    let (start, anchor) = justified_points(&app, t);
    assert_eq!(anchor, (60.0, 20.0));
    assert!(
        (start.0 - 57.0833).abs() < 1e-4 && (start.1 - 18.75).abs() < 1e-4,
        "start {start:?}"
    );
}

/// A point given to a single block reference moves its insertion point, then asks
/// its rotation in degrees (AutoCAD 2027, pa1-001-more: 30 gives 0.523599 radians).
#[test]
fn a_point_on_a_single_block_moves_it_then_asks_its_rotation() {
    let mut app = fresh_app();
    let b = add(
        &mut app,
        EntityType::Insert(Insert::new("BLKA", Vector3::new(0.0, 0.0, 0.0))),
    );
    select(&mut app, &[b]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 120.0, 120.0);
    assert_eq!(last_line(&app), "Specify new block rotation angle <0>:");
    submit_line(&mut app, "30");
    match entity(&app, b) {
        EntityType::Insert(insert) => {
            assert_eq!(
                (insert.insert_point.x, insert.insert_point.y),
                (120.0, 120.0)
            );
            assert!(
                (insert.rotation - 30.0_f64.to_radians()).abs() < 1e-9,
                "rotation {}",
                insert.rotation
            );
        }
        other => panic!("expected insert, found {other:?}"),
    }
}

/// With a LINE and an ARC, the point moves the line's near end, leaves the arc
/// unchanged, and prints no "Change point ignored" note (AutoCAD 2027, pa1-001-more).
#[test]
fn a_line_and_an_arc_take_the_point_without_a_note() {
    let mut app = fresh_app();
    let mut arc = Arc::new();
    arc.center = Vector3::new(25.0, 50.0, 0.0);
    arc.radius = 5.0;
    arc.start_angle = 0.0;
    arc.end_angle = std::f64::consts::PI;
    let a = add(&mut app, EntityType::Arc(arc));
    let l = add(&mut app, line((0.0, 50.0), (10.0, 50.0)));
    select(&mut app, &[l, a]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 15.0, 60.0);
    assert_eq!(line_of(&app, l), ((0.0, 50.0, 0.0), (15.0, 60.0, 0.0)));
    match entity(&app, a) {
        EntityType::Arc(arc) => {
            assert_eq!(
                (arc.center.x, arc.center.y),
                (25.0, 50.0),
                "the arc does not move"
            );
            assert_eq!(arc.radius, 5.0);
        }
        other => panic!("expected arc, found {other:?}"),
    }
    assert!(
        !history(&app).contains("Change point ignored"),
        "{}",
        history(&app)
    );
}

/// A typed number at the change point is the radius of a circle alone (AutoCAD
/// 2027, pa1-001-more: 7 gives radius 7).
#[test]
fn a_typed_number_at_the_change_point_is_the_radius_of_a_circle_alone() {
    let mut app = fresh_app();
    let c = add(&mut app, circle((200.0, 0.0), 5.0));
    select(&mut app, &[c]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "7");
    assert!(
        (radius_of(&app, c) - 7.0).abs() < 1e-9,
        "radius {}",
        radius_of(&app, c)
    );
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "CHANGE ends after the radius"
    );
}

/// With a line in the set the circle asks for its radius, and that prompt takes a
/// typed number as well as a point.
#[test]
fn the_radius_prompt_of_a_mixed_set_takes_a_typed_number() {
    let mut app = fresh_app();
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let c = add(&mut app, circle((50.0, 0.0), 5.0));
    select(&mut app, &[a, c]);
    submit_line(&mut app, "CHANGE");
    click(&mut app, 8.0, 5.0);
    assert_eq!(last_line(&app), "Specify new circle radius <no change>:");
    submit_line(&mut app, "6");
    assert!(
        (radius_of(&app, c) - 6.0).abs() < 1e-9,
        "radius {}",
        radius_of(&app, c)
    );
}

fn styled_text(value: &str, at: (f64, f64), height: f64, style: &str) -> EntityType {
    let mut text = Text::new();
    text.value = value.to_string();
    text.insertion_point = Vector3::new(at.0, at.1, 0.0);
    text.height = height;
    text.style = style.to_string();
    EntityType::Text(text)
}

fn text_insertion_of(app: &OpenCADStudio, handle: Handle) -> (f64, f64) {
    match entity(app, handle) {
        EntityType::Text(text) => (text.insertion_point.x, text.insertion_point.y),
        other => panic!("expected a text, found {other:?}"),
    }
}

fn insert_point_of(app: &OpenCADStudio, handle: Handle) -> (f64, f64) {
    match entity(app, handle) {
        EntityType::Insert(insert) => (insert.insert_point.x, insert.insert_point.y),
        other => panic!("expected a block reference, found {other:?}"),
    }
}

fn block_at(x: f64, y: f64) -> EntityType {
    EntityType::Insert(Insert::new("CB1", Vector3::new(x, y, 0.0)))
}

/// The end point of a line, in x and y.
fn end_of(app: &OpenCADStudio, handle: Handle) -> (f64, f64) {
    let (_, end) = line_of(app, handle);
    (end.0, end.1)
}

/// AutoCAD 2027's pa1-001-mixed, case A: a LINE and a block reference given 50,50.
/// The line's near end moves, the block reports "Change point ignored", asks its
/// insertion point and its rotation, and Enter keeps the block at 100,100.
#[test]
fn a_line_and_a_block_move_the_line_then_ask_the_block_prompts() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let l = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let b = add(&mut app, block_at(100.0, 100.0));
    select(&mut app, &[l, b]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "50,50");
    assert!(
        history(&app).contains("Change point ignored"),
        "{}",
        history(&app)
    );
    assert_eq!(
        last_line(&app),
        "Specify new block insertion point <no change>:"
    );
    submit_line(&mut app, "");
    assert_eq!(last_line(&app), "Specify new block rotation angle <0>:");
    submit_line(&mut app, "");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "CHANGE ends after the rotation"
    );
    assert_eq!(line_of(&app, l), ((0.0, 0.0, 0.0), (50.0, 50.0, 0.0)));
    assert_eq!(insert_point_of(&app, b), (100.0, 100.0));
}

/// AutoCAD 2027's pa1-001-mixed, case B: a LINE and a TEXT given 70,70. The line
/// moves; the text reports the ignored point, then asks its insertion point, style,
/// height, rotation and string. Enter keeps the text at 200,200.
#[test]
fn a_line_and_a_text_move_the_line_then_ask_the_text_prompts() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let l = add(&mut app, line((0.0, 20.0), (10.0, 20.0)));
    let t = add(&mut app, styled_text("TT", (200.0, 200.0), 2.5, "STXT"));
    select(&mut app, &[l, t]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "70,70");
    assert!(
        history(&app).contains("Change point ignored"),
        "{}",
        history(&app)
    );
    assert_eq!(
        last_line(&app),
        "Specify new text insertion point <no change>:"
    );
    for expected in [
        "Enter new text style <STXT>:",
        "Specify new height <2.5000>:",
        "Specify new rotation angle <0>:",
        "Enter new text <TT>:",
    ] {
        submit_line(&mut app, "");
        assert_eq!(last_line(&app), expected);
    }
    submit_line(&mut app, "");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "CHANGE ends after the string"
    );
    assert_eq!(line_of(&app, l), ((0.0, 20.0, 0.0), (70.0, 70.0, 0.0)));
    assert_eq!(text_insertion_of(&app, t), (200.0, 200.0));
}

/// AutoCAD 2027's pa1-001-mixed, case C: a CIRCLE and a LINE with a typed 7 at the
/// change point. The 7 is a distance from LASTPOINT (10,40) toward the cursor, so
/// the line's end moves 7 along that way. The circle then asks its radius, and
/// Enter keeps it at 5: a typed number in a mixed set is a point, not a radius.
#[test]
fn a_typed_number_in_a_mixed_set_is_a_distance_from_the_last_point() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let l = add(&mut app, line((0.0, 40.0), (10.0, 40.0)));
    let c = add(&mut app, circle((300.0, 0.0), 5.0));
    app.tabs[i].set_lastpoint(DVec3::new(10.0, 40.0, 0.0));
    app.tabs[i].last_cursor_world = DVec3::new(10.0, 30.0, 0.0);
    select(&mut app, &[c, l]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "7");
    assert!(
        history(&app).contains("Change point ignored"),
        "{}",
        history(&app)
    );
    assert_eq!(last_line(&app), "Specify new circle radius <no change>:");
    submit_line(&mut app, "");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "CHANGE ends after the radius"
    );
    let (x, y) = end_of(&app, l);
    assert!(
        (x - 10.0).abs() < 1e-9 && (y - 33.0).abs() < 1e-9,
        "the end is 7 below LASTPOINT, at {x},{y}"
    );
    assert_eq!(radius_of(&app, c), 5.0, "Enter keeps the radius");
}

/// AutoCAD 2027's pa1-001-mixed, case D: a TEXT and a block reference given 400,400.
/// The text reports the ignored point and asks its five prompts; the block reports it
/// again and asks its insertion point and rotation. Enter keeps both where they are.
#[test]
fn a_text_and_a_block_each_ask_their_prompts_after_the_ignored_point() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let t = add(&mut app, styled_text("UU", (500.0, 500.0), 2.5, "STXT"));
    let b = add(&mut app, block_at(600.0, 600.0));
    select(&mut app, &[t, b]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "400,400");
    assert_eq!(
        last_line(&app),
        "Specify new text insertion point <no change>:"
    );
    for expected in [
        "Enter new text style <STXT>:",
        "Specify new height <2.5000>:",
        "Specify new rotation angle <0>:",
        "Enter new text <UU>:",
        "Specify new block insertion point <no change>:",
        "Specify new block rotation angle <0>:",
    ] {
        submit_line(&mut app, "");
        assert_eq!(last_line(&app), expected);
    }
    submit_line(&mut app, "");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "CHANGE ends after the rotation"
    );
    assert_eq!(text_insertion_of(&app, t), (500.0, 500.0));
    assert_eq!(insert_point_of(&app, b), (600.0, 600.0));
    assert_eq!(
        history(&app).matches("Change point ignored").count(),
        2,
        "{}",
        history(&app)
    );
}

/// In a mixed set each TEXT and block takes a typed point at its own insertion prompt.
#[test]
fn a_point_at_each_mixed_insertion_prompt_moves_its_text_or_block() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let t = add(&mut app, styled_text("UU", (500.0, 500.0), 2.5, "STXT"));
    let b = add(&mut app, block_at(600.0, 600.0));
    select(&mut app, &[t, b]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "400,400");
    submit_line(&mut app, "450,450");
    for _ in 0..4 {
        submit_line(&mut app, "");
    }
    submit_line(&mut app, "650,650");
    submit_line(&mut app, "");
    assert!(
        app.tabs[i].active_cmd.is_none(),
        "CHANGE ends after the rotation"
    );
    assert_eq!(text_insertion_of(&app, t), (450.0, 450.0));
    assert_eq!(insert_point_of(&app, b), (650.0, 650.0));
}

/// Enter at the change point of a mixed set gives no point: the line stays, and the
/// text asks its insertion point.
#[test]
fn enter_at_the_change_point_of_a_mixed_set_keeps_the_line() {
    let mut app = fresh_app();
    let l = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    let t = add(&mut app, styled_text("TT", (200.0, 200.0), 2.5, "STXT"));
    select(&mut app, &[l, t]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "");
    assert_eq!(line_of(&app, l), ((0.0, 0.0, 0.0), (10.0, 0.0, 0.0)));
    assert_eq!(
        last_line(&app),
        "Specify new text insertion point <no change>:"
    );
}

/// CHANGE Properties LAyer to another layer: the entity carries that layer's handle,
/// and after a DXF and a DWG save and open it is on that layer.
#[test]
fn a_changed_layer_keeps_its_handle_through_dxf_and_dwg() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let target = {
        let doc = &mut app.tabs[i].scene.document;
        let mut layer = Layer::new("W20LAYER");
        layer.handle = doc.allocate_handle();
        let handle = layer.handle;
        doc.layers.add(layer).expect("layer added");
        handle
    };
    let a = add(&mut app, line((0.0, 0.0), (10.0, 0.0)));
    select(&mut app, &[a]);
    submit_line(&mut app, "CHANGE");
    submit_line(&mut app, "Properties");
    submit_line(&mut app, "LAyer");
    submit_line(&mut app, "W20LAYER");
    submit_line(&mut app, "");
    assert_eq!(
        entity(&app, a).common().layer_handle,
        Some(target),
        "the layer's handle"
    );
    for ext in ["dxf", "dwg"] {
        let path =
            std::env::temp_dir().join(format!("ocs_w20c_layer_{}.{ext}", std::process::id()));
        let drawing = app.tabs[i].scene.document.clone();
        crate::io::save_as_version(&drawing, &path, codec::DxfVersion::AC1032).expect("save");
        let bytes = std::fs::read(&path).expect("read the saved drawing");
        let _ = std::fs::remove_file(&path);
        let (opened, _) = crate::io::load_bytes_finalized(&path, bytes).expect("open");
        let opened_handle = opened
            .layers
            .iter()
            .find(|layer| layer.name == "W20LAYER")
            .map(|layer| layer.handle)
            .expect("the layer comes back");
        let on_layer = opened.entities().find_map(|entity| match entity {
            EntityType::Line(line) if line.common.layer == "W20LAYER" => {
                Some(line.common.layer_handle)
            }
            _ => None,
        });
        assert!(
            on_layer.is_some(),
            "{ext}: the line is on the layer W20LAYER"
        );
        // DXF names an entity's layer and its reader does not resolve a handle; DWG
        // stores the handle, so the handle comes back with the name.
        if ext == "dwg" {
            assert_eq!(
                on_layer.flatten(),
                Some(opened_handle),
                "dwg: the line's layer handle"
            );
        }
    }
}

/// A TEXT built with a justified alignment and a start point at the alignment
/// point's offset, in the drawing's Standard style.
fn justified_text(value: &str, height: f64, alignment: (f64, f64)) -> EntityType {
    justified_text_in(value, height, alignment, "Standard")
}

fn justified_text_in(value: &str, height: f64, alignment: (f64, f64), style: &str) -> EntityType {
    let mut text = Text::new();
    text.value = value.to_string();
    text.height = height;
    text.style = style.to_string();
    text.horizontal_alignment = codec::entities::TextHorizontalAlignment::Center;
    text.vertical_alignment = codec::entities::TextVerticalAlignment::Middle;
    text.alignment_point = Some(Vector3::new(alignment.0, alignment.1, 0.0));
    text.insertion_point = Vector3::new(alignment.0, alignment.1, 0.0);
    EntityType::Text(text)
}

/// Gives the change point at (x, y) to one TEXT, and takes every prompt at its
/// current value, so the command ends.
fn change_text_at(app: &mut OpenCADStudio, t: Handle, x: f64, y: f64) {
    select(app, &[t]);
    submit_line(app, "CHANGE");
    click(app, x, y);
    for _ in 0..4 {
        submit_line(app, "");
    }
}

/// The start point and the alignment point of a justified TEXT, in x and y.
fn justified_points(app: &OpenCADStudio, t: Handle) -> ((f64, f64), (f64, f64)) {
    match entity(app, t) {
        EntityType::Text(text) => {
            let anchor = text
                .alignment_point
                .expect("the justified text has an alignment point");
            (
                (text.insertion_point.x, text.insertion_point.y),
                (anchor.x, anchor.y),
            )
        }
        other => panic!("expected text, found {other:?}"),
    }
}
