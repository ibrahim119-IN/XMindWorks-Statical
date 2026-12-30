//! IN1 typed input, units and UCS: each case drives the real owners (`update`,
//! the command line, the control request) and reads the result back.

use crate::app::{Message, OpenCADStudio};
use crate::ui::properties::FieldKey;
use codec::entities::Circle;
use codec::types::Vector3;
use codec::{EntityType, Handle};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

fn send(app: &mut OpenCADStudio, message: Message) {
    let task = app.update(message);
    app.drive_headless_task(task).unwrap();
}

/// A command-line entry, typed and submitted, as the keyboard delivers it. A
/// line with a space is submitted by that space (`CommandInput`), so no Enter
/// follows it: an Enter on the emptied line repeats the command (CD1-013).
fn submit(app: &mut OpenCADStudio, text: &str) {
    send(app, Message::CommandInput(text.into()));
    if !text.contains(' ') {
        send(app, Message::CommandSubmit);
    }
}

/// A typed command-line entry with no command active, as the keyboard runs it.
fn run_cmd(app: &mut OpenCADStudio, cmd: &str) {
    submit(app, cmd);
}

fn add_circle(app: &mut OpenCADStudio, radius: f64) -> Handle {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .add_entity(EntityType::Circle(Circle::from_center_radius(Vector3::ZERO, radius)))
}

/// A Properties commit of `text` into the geometry row `field`, as the panel sends it.
fn commit_geom_row(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let i = app.active_tab;
    app.tabs[i]
        .properties
        .edit_buf
        .insert(FieldKey::Geom(field), text.to_string());
    let _ = app.update(Message::PropGeomCommit(field));
    app.finish_pending_history(i);
}

fn add_linear_dim(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let mut dim = codec::entities::DimensionLinear::new(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    );
    dim.definition_point = Vector3::new(0.0, 5.0, 0.0);
    dim.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
    app.tabs[i]
        .scene
        .add_entity(EntityType::Dimension(codec::entities::Dimension::Linear(dim)))
}

fn dim_text_height(app: &OpenCADStudio, handle: Handle) -> Option<f64> {
    let i = app.active_tab;
    let entity = app.tabs[i].scene.document.get_entity(handle)?;
    crate::entities::dim_override::real(
        &entity.common().extended_data,
        crate::entities::dim_override::DIMTXT,
    )
}

#[test]
fn an_unreadable_dimension_row_is_refused_and_a_fraction_is_read() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_linear_dim(&mut app);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.command_line.last_error = None;

    commit_geom_row(&mut app, "dim_text_height", "abc");
    assert!(
        app.command_line.last_error.is_some(),
        "an unreadable text height is refused with a message"
    );
    assert_eq!(dim_text_height(&app, handle), None, "the height is unchanged");

    app.command_line.last_error = None;
    commit_geom_row(&mut app, "dim_text_height", "3/16");
    assert!(
        app.command_line.last_error.is_none(),
        "a fraction is read: {:?}",
        app.command_line.last_error
    );
    assert_eq!(dim_text_height(&app, handle), Some(0.1875));
}

#[test]
fn chprop_leaves_an_unchanged_architectural_length_alone() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.linear_unit_format = 4;
    app.tabs[i].scene.document.header.linear_unit_precision = 4;
    let handle = add_circle(&mut app, 66.5);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.tabs[i].dirty = false;
    let undo_before = app.tabs[i].history.undo_stack.len();
    app.command_line.last_error = None;

    commit_geom_row(&mut app, "radius", "5'-6 1/2\"");

    assert!(
        app.command_line.last_error.is_none(),
        "an unchanged architectural value is not refused: {:?}",
        app.command_line.last_error
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo entry");
    assert!(!app.tabs[i].dirty, "an unchanged value dirties nothing");
}

/// A dash mixed number in a DYN box (`1-3/2` is 2.5) is read as the length it
/// is, not as the arithmetic `1 - 3/2`, which would refuse it as not positive.
#[test]
fn dyn_donut_diameter_reads_a_mixed_number_as_the_command_line_does() {
    let mut app = fresh_app();
    app.dyn_input = true;
    submit(&mut app, "DONUT");
    app.sync_dyn_fields();
    let i = app.active_tab;
    assert!(
        !app.tabs[i].dyn_fields.is_empty(),
        "the donut's inside diameter shows a DYN box"
    );
    send(&mut app, Message::CommandAppendChar("1-3/2".into()));
    send(&mut app, Message::CommandSubmit);
    // The outside diameter is the next DYN box; the inside diameter is stored with it.
    send(&mut app, Message::CommandAppendChar("12".into()));
    send(&mut app, Message::CommandSubmit);

    assert!(
        app.command_line.last_error.is_none(),
        "a mixed number in a DYN box is read: {:?}",
        app.command_line.last_error
    );
    assert_eq!(crate::modules::draw::defaults::get_donut_inner_diameter(), 2.5);
}

#[test]
fn block_base_point_picked_keeps_the_full_coordinate() {
    use crate::ui::window::block_definition::BlockDefinitionState;
    let mut app = fresh_app();
    app.block_definition = Some(BlockDefinitionState::new(Vec::new(), Vec::new(), 0));
    run_cmd(&mut app, "BLOCK_POINT_PICKED 1.234567891 0 0");
    let base = app
        .block_definition
        .as_ref()
        .expect("block definition is open")
        .parse_base_point()
        .expect("the picked point reads");
    assert!((base.x - 1.234567891).abs() < 1e-12, "picked X kept: {base:?}");
}

#[test]
fn changing_the_tolerance_mode_keeps_a_typed_gap() {
    let mut app = fresh_app();
    app.ds_dimgap = "1/8".to_string();
    send(&mut app, Message::DsToleranceMode("basic".to_string()));
    assert_eq!(app.ds_dimgap, "-0.125", "the typed gap is kept, never a default");
}

#[test]
fn changing_the_center_mark_mode_keeps_a_typed_size() {
    let mut app = fresh_app();
    app.ds_dimcen = "1/8".to_string();
    send(&mut app, Message::DsCenterMarkMode("mark".to_string()));
    assert_eq!(app.ds_dimcen, "0.125", "the typed size is kept, never 0.09");
}

#[test]
fn an_unreadable_gap_is_kept_and_reported_when_the_mode_changes() {
    let mut app = fresh_app();
    app.ds_dimgap = "abc".to_string();
    app.command_line.last_error = None;
    send(&mut app, Message::DsToleranceMode("basic".to_string()));
    assert_eq!(app.ds_dimgap, "abc", "the text the user typed is left as typed");
    assert!(app.command_line.last_error.is_some(), "the unreadable gap is reported");
}

#[test]
fn ucs_z_reads_dms_grads_and_fractions_as_the_prompt_does() {
    let mut app = fresh_app();
    let i = app.active_tab;
    run_cmd(&mut app, "UCS Z 45d30'");
    let x = app.tabs[i].active_ucs.as_ref().expect("UCS is set").x_axis;
    let (sin, cos) = 45.5f64.to_radians().sin_cos();
    assert!(
        (x.x - cos).abs() < 1e-9 && (x.y - sin).abs() < 1e-9,
        "45d30' rotates the UCS 45.5 degrees: x axis {x:?}"
    );

    let mut app = fresh_app();
    let i = app.active_tab;
    run_cmd(&mut app, "UCS Z 360/8");
    let x = app.tabs[i].active_ucs.as_ref().expect("UCS is set").x_axis;
    let (sin, cos) = 45f64.to_radians().sin_cos();
    assert!(
        (x.x - cos).abs() < 1e-9 && (x.y - sin).abs() < 1e-9,
        "360/8 rotates the UCS 45 degrees: x axis {x:?}"
    );

    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.angular_unit_format = 2;
    run_cmd(&mut app, "UCS Z 50");
    let x = app.tabs[i].active_ucs.as_ref().expect("UCS is set").x_axis;
    let (sin, cos) = 45f64.to_radians().sin_cos();
    assert!(
        (x.x - cos).abs() < 1e-9 && (x.y - sin).abs() < 1e-9,
        "50 grads rotates the UCS 45 degrees: x axis {x:?}"
    );
    assert!(app.command_line.last_error.is_none());
}

#[test]
fn ucs_origin_reads_a_mixed_number_pair() {
    let mut app = fresh_app();
    let i = app.active_tab;
    run_cmd(&mut app, "UCS ORIGIN 9 1/2,2");
    let origin = app.tabs[i]
        .active_ucs
        .as_ref()
        .unwrap_or_else(|| panic!("UCS is set; history: {}", app.command_line.history_plain_text()))
        .origin;
    assert!(
        (origin.x - 9.5).abs() < 1e-9 && (origin.y - 2.0).abs() < 1e-9 && origin.z.abs() < 1e-9,
        "origin read as 9 1/2,2: {origin:?}"
    );
    assert!(app.command_line.last_error.is_none());
}

#[test]
fn ucs_origin_refuses_a_relative_point_instead_of_taking_it_as_absolute() {
    let mut app = fresh_app();
    let i = app.active_tab;
    run_cmd(&mut app, "UCS ORIGIN 100,100");
    app.command_line.last_error = None;
    run_cmd(&mut app, "UCS ORIGIN @5,5");
    let origin = app.tabs[i].active_ucs.as_ref().expect("UCS is set").origin;
    assert!(
        (origin.x - 100.0).abs() < 1e-9 && (origin.y - 100.0).abs() < 1e-9,
        "the refused relative origin leaves the UCS where it was: {origin:?}"
    );
    assert!(app.command_line.last_error.is_some(), "the relative origin is refused with a message");
}

/// Sets the drawing's angular units as the UNITS command does, so the
/// Properties readers see the AUNITS the command line sees.
fn set_aunits(app: &mut OpenCADStudio, aunits: i16) {
    let i = app.active_tab;
    app.tabs[i].scene.document.header.angular_unit_format = aunits;
    crate::entities::common::set_unit_context(crate::entities::common::UnitContext::from_header(
        &app.tabs[i].scene.document.header,
    ));
}

/// A patterned (non-solid) hatch: only those show the pattern Angle row.
fn add_hatch(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let handle = app.tabs[i].scene.add_entity(EntityType::Hatch(Default::default()));
    if let Some(EntityType::Hatch(hatch)) = app.tabs[i].scene.document.get_entity_mut(handle) {
        hatch.is_solid = false;
    }
    handle
}

fn hatch_pattern_angle(app: &OpenCADStudio, handle: Handle) -> f64 {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Hatch(hatch)) => hatch.pattern_angle,
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

/// The text a Properties row currently shows, as the panel holds it.
fn shown_text(app: &OpenCADStudio, field: &str) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .properties
        .sections
        .iter()
        .flat_map(|section| section.props.iter())
        .find(|property| property.field == field)
        .and_then(|property| match &property.value {
            crate::scene::model::object::PropValue::EditText(text) => Some(text.clone()),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the panel shows an EditText row `{field}`"))
}

/// IN1-005: a bare number in a Properties angle row follows AUNITS, as at the
/// command line; `45d30'` reads 45.5 degrees whatever AUNITS is.
#[test]
fn hatch_pattern_angle_row_reads_a_bare_number_in_aunits() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_hatch(&mut app);
    app.tabs[i].scene.select_entity(handle, true);
    app.refresh_properties();
    app.finish_pending_history(i);

    set_aunits(&mut app, 2);
    commit_geom_row(&mut app, "pattern_angle", "50");
    assert!(
        (hatch_pattern_angle(&app, handle) - 45f64.to_radians()).abs() < 1e-9,
        "50 grads is 45 degrees: {}",
        hatch_pattern_angle(&app, handle)
    );

    app.refresh_properties();
    set_aunits(&mut app, 3);
    commit_geom_row(&mut app, "pattern_angle", "0.5");
    assert!(
        (hatch_pattern_angle(&app, handle) - 0.5).abs() < 1e-9,
        "0.5 radians is 0.5 radians: {}",
        hatch_pattern_angle(&app, handle)
    );

    app.refresh_properties();
    set_aunits(&mut app, 1);
    commit_geom_row(&mut app, "pattern_angle", "45d30'");
    assert!(
        (hatch_pattern_angle(&app, handle) - 45.5f64.to_radians()).abs() < 1e-9,
        "45d30' is 45.5 degrees: {}",
        hatch_pattern_angle(&app, handle)
    );
    assert!(app.command_line.last_error.is_none(), "{:?}", app.command_line.last_error);
}

/// IN1-006: a length row refuses a compass letter or a bearing with the CHPROP
/// message and keeps the radius; an angle row reads the same bearing.
#[test]
fn length_row_refuses_a_bearing_and_angle_row_reads_it() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let circle = add_circle(&mut app, 66.5);
    app.tabs[i].scene.select_entity(circle, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    let radius = |app: &OpenCADStudio| {
        match app.tabs[app.active_tab].scene.document.get_entity(circle) {
            Some(EntityType::Circle(c)) => c.radius,
            other => panic!("expected a CIRCLE, found {other:?}"),
        }
    };

    for text in ["E", "N 45d E"] {
        app.command_line.last_error = None;
        commit_geom_row(&mut app, "radius", text);
        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(
            error.starts_with("CHPROP: invalid value"),
            "{text:?} is refused with the CHPROP message: {error:?}"
        );
        assert_eq!(radius(&app), 66.5, "{text:?} leaves the radius");
    }

    set_aunits(&mut app, 1);
    let hatch = add_hatch(&mut app);
    app.tabs[i].scene.select_entity(hatch, true);
    app.refresh_properties();
    app.finish_pending_history(i);
    app.command_line.last_error = None;
    commit_geom_row(&mut app, "pattern_angle", "N 45d E");
    assert!(app.command_line.last_error.is_none(), "{:?}", app.command_line.last_error);
    assert!(
        (hatch_pattern_angle(&app, hatch) - 45f64.to_radians()).abs() < 1e-9,
        "N 45d E is 45 degrees in an angle row"
    );
}

/// Committing the text an angle row already shows is no edit and no refusal,
/// whatever AUNITS shows it in, and records no undo entry.
#[test]
fn unchanged_angle_row_text_is_not_refused_in_any_aunits() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_hatch(&mut app);
    app.tabs[i].scene.select_entity(handle, true);
    for aunits in [0, 1, 2, 3, 4] {
        set_aunits(&mut app, aunits);
        app.tabs[i].scene.document.header.angular_unit_precision = 2;
        commit_geom_row(&mut app, "pattern_angle", "45");
        app.refresh_properties();
        let shown = shown_text(&app, "pattern_angle");
        let angle = hatch_pattern_angle(&app, handle);
        let undo_before = app.tabs[i].history.undo_stack.len();
        app.command_line.last_error = None;
        commit_geom_row(&mut app, "pattern_angle", &shown);
        assert!(
            app.command_line.last_error.is_none(),
            "AUNITS {aunits}: `{shown}` committed unchanged is refused: {:?}",
            app.command_line.last_error
        );
        assert_eq!(hatch_pattern_angle(&app, handle), angle, "AUNITS {aunits} keeps the angle");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "AUNITS {aunits}: no undo");
    }
}

/// The dimension size rows are read by the dimension owner with the unit-aware
/// length reader: a mixed number is a length, and an unreadable value is refused.
#[test]
fn dimension_size_rows_read_a_mixed_number_at_the_owner() {
    use crate::entities::dim_override;
    let mut app = fresh_app();
    let i = app.active_tab;
    let handle = add_linear_dim(&mut app);
    let doc = &mut app.tabs[i].scene.document;
    assert!(dim_override::set_property(doc, handle, "dim_center_size", "1-1/2"));
    assert!(dim_override::set_property(doc, handle, "dim_arrow_size", "2 1/2"));
    assert!(!dim_override::set_property(doc, handle, "dim_center_size", "abc"));
    let entity = app.tabs[i].scene.document.get_entity(handle).expect("dimension");
    assert_eq!(
        dim_override::real(&entity.common().extended_data, dim_override::DIMCEN),
        Some(1.5)
    );
    assert_eq!(
        dim_override::real(&entity.common().extended_data, dim_override::DIMASZ),
        Some(2.5)
    );
}
