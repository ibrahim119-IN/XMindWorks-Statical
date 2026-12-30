//! DIMOVERRIDE (DOV), driven through the app's own command path: the name and
//! value prompts, the selection, the inline form, undo and the DXF/DWG round
//! trips. The expected records follow AutoCAD 2027's headless probes: DIMTXT 0.5,
//! DIMTAD 1, DIMTOL 1, DIMPOST mm and DIMDEC 2 were written under codes 3, 71,
//! 72 (DIMLIM off, which DIMTOL on implies), 77, 140 and 271, in that order.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::dim_association_tests::{dimension_handles, new_dimension};
use super::OpenCADStudio;
use crate::command::StepInput;
use crate::entities::dim_override as dov;
use codec::entities::Line;
use codec::types::{Handle, Vector3};
use codec::xdata::{ExtendedData, XDataValue};
use codec::{CadDocument, EntityType};
use glam::DVec3;

const NAME_PROMPT: &str =
    "DIMOVERRIDE  Enter dimension variable name to override or [Clear overrides]:";
const LATER_NAME_PROMPT: &str = "DIMOVERRIDE  Enter dimension variable name to override:";
const SELECT_PROMPT: &str = "DIMOVERRIDE  Select objects:";

fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

fn p(x: f64, y: f64) -> DVec3 {
    DVec3::new(x, y, 0.0)
}

fn v(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

/// A horizontal linear dimension from (0,0) to (100,0), drawn through DIMLINEAR.
fn linear_dimension(app: &mut OpenCADStudio) -> Handle {
    let before = dimension_handles(app);
    succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(100.0, 0.0))));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(50.0, 20.0))));
    new_dimension(app, &before)
}

fn add_line(app: &mut OpenCADStudio) -> Handle {
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            v(0.0, 0.0),
            v(100.0, 0.0),
        )))
}

fn active(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

/// The message of the last error the command line reported, if any.
fn last_error(app: &OpenCADStudio) -> Option<String> {
    app.command_line.last_error.clone()
}

/// The current style's value of `name`, as the value prompt shows it.
fn current_value(app: &OpenCADStudio, name: &str) -> String {
    let document = &app.tabs[app.active_tab].scene.document;
    let style = document
        .dim_styles
        .get(&document.header.current_dimstyle_name)
        .expect("the current style");
    match name {
        "DIMTXT" => format!("{:.4}", style.dimtxt),
        "DIMTAD" => style.dimtad.to_string(),
        other => panic!("no prompt default for {other} in this test"),
    }
}

fn type_text(app: &mut OpenCADStudio, text: &str) {
    succeeds(app, |a| a.feed_command(StepInput::Text(text.to_string())));
}

/// `type_text` for an answer the command refuses, with `expected` in its message.
fn type_text_refused(app: &mut OpenCADStudio, text: &str, expected: &str) {
    refused(app, expected, |a| a.feed_command(StepInput::Text(text.to_string())));
}

fn xdata_of(document: &CadDocument, dimension: Handle) -> ExtendedData {
    document
        .get_entity(dimension)
        .expect("the dimension is in the drawing")
        .common()
        .extended_data
        .clone()
}

/// The (group code, value) overrides on `dimension`, in the order they are stored.
fn stored(document: &CadDocument, dimension: Handle) -> Vec<(i16, XDataValue)> {
    dov::pairs(&xdata_of(document, dimension))
}

fn reread(app: &OpenCADStudio) -> CadDocument {
    let bytes = codec::DxfWriter::new(&app.tabs[app.active_tab].scene.document)
        .write_to_vec()
        .expect("write DXF");
    codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF")
}

fn roundtrip(doc: &CadDocument, ext: &str) -> CadDocument {
    let bytes = crate::io::save_to_bytes(doc, ext, doc.version)
        .unwrap_or_else(|e| panic!("save to {ext}: {e}"));
    crate::io::load_bytes(&format!("rt.{ext}"), bytes)
        .unwrap_or_else(|e| panic!("reload {ext}: {e}"))
}

fn dimension_in(document: &CadDocument) -> Handle {
    document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Dimension(_) => Some(entity.common().handle),
            _ => None,
        })
        .expect("the drawing has a dimension")
}

/// Runs DIMOVERRIDE over `dimension` with the given answers: each name and value
/// in turn, then Enter for the selection, the dimension, and Enter to finish.
fn override_dimension(app: &mut OpenCADStudio, dimension: Handle, answers: &[&str]) {
    succeeds(app, |a| a.dispatch_command("DIMOVERRIDE"));
    for answer in answers {
        type_text(app, answer);
    }
    succeeds(app, |a| a.feed_command(StepInput::Enter));
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

#[test]
fn dimoverride_stores_autocad_records_in_code_order_and_round_trips() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);

    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    assert_eq!(prompt(&app), NAME_PROMPT);
    type_text(&mut app, "DIMTXT");
    assert_eq!(
        prompt(&app),
        format!(
            "DIMOVERRIDE  Enter new value for dimension variable <{}>:",
            current_value(&app, "DIMTXT")
        )
    );
    type_text(&mut app, "0.5");
    assert_eq!(
        prompt(&app),
        LATER_NAME_PROMPT,
        "the Clear option goes after the first override"
    );
    for (name, value) in [
        ("DIMTAD", "1"),
        ("DIMTOL", "1"),
        ("DIMPOST", "mm"),
        ("DIMDEC", "2"),
    ] {
        type_text(&mut app, name);
        type_text(&mut app, value);
    }
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(prompt(&app), SELECT_PROMPT);
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!active(&app), "Enter after the selection ends the command");

    let expected = vec![
        (3, XDataValue::String("mm".to_string())),
        (71, XDataValue::Integer16(1)),
        (72, XDataValue::Integer16(0)),
        (77, XDataValue::Integer16(1)),
        (140, XDataValue::Real(0.5)),
        (271, XDataValue::Integer16(2)),
    ];
    let document = &app.tabs[i].scene.document;
    assert_eq!(stored(document, dimension), expected);

    // The dimension is drawn with its overrides: the resolved style carries them.
    let Some(EntityType::Dimension(dim)) = document.get_entity(dimension) else {
        panic!("the dimension is in the drawing");
    };
    let style = document
        .dim_styles
        .get(&document.header.current_dimstyle_name)
        .expect("the current style");
    let resolved = crate::entities::dimension::resolved_dimension_style(style, dim, document);
    assert_eq!(resolved.dimtxt, 0.5);
    assert_eq!(resolved.dimpost, "mm");
    assert_eq!(resolved.dimdec, 2);
    assert_ne!(style.dimtxt, 0.5, "the style itself is not changed");

    // The same records survive a DXF and a DWG save and reload.
    let dxf = reread(&app);
    assert_eq!(stored(&dxf, dimension_in(&dxf)), expected);
    let dwg = roundtrip(&app.tabs[i].scene.document, "dwg");
    assert_eq!(stored(&dwg, dimension_in(&dwg)), expected);
}

#[test]
fn dimoverride_enter_at_the_first_prompt_ends_the_command_without_a_change() {
    let mut app = fresh();
    let dimension = linear_dimension(&mut app);
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!active(&app));
    assert!(stored(&app.tabs[app.active_tab].scene.document, dimension).is_empty());
}

#[test]
fn dimoverride_clear_removes_every_override_from_the_selected_dimensions() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    override_dimension(&mut app, dimension, &["DIMTXT", "0.5"]);
    assert_eq!(stored(&app.tabs[i].scene.document, dimension).len(), 1);

    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    assert_eq!(prompt(&app), NAME_PROMPT);
    type_text(&mut app, "C");
    assert_eq!(
        prompt(&app),
        SELECT_PROMPT,
        "Clear goes straight to the selection"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert!(!active(&app));
    let document = &app.tabs[i].scene.document;
    assert!(stored(document, dimension).is_empty());
    assert!(
        xdata_of(document, dimension).get_record("ACAD").is_none(),
        "the ACAD record is dropped once no override is left"
    );
}

#[test]
fn dimoverride_refuses_names_autocad_does_not_accept_and_keeps_asking() {
    let mut app = fresh();
    let dimension = linear_dimension(&mut app);
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    for name in [
        "DIMFOO",
        "DIMASSOC",
        "DIMARCSYM",
        "DIMFXL",
        "DIMFXLON",
        "DIMJOGANG",
        "DIMTFILL",
        "DIMTFILLCLR",
        "L",
    ] {
        type_text_refused(&mut app, name, &format!("Variable \"{name}\" not found."));
        assert_eq!(
            last_error(&app),
            Some(format!("Variable \"{name}\" not found."))
        );
        assert_eq!(prompt(&app), NAME_PROMPT, "{name} keeps the name prompt");
    }
    assert!(stored(&app.tabs[app.active_tab].scene.document, dimension).is_empty());
}

#[test]
fn dimoverride_refuses_a_value_it_cannot_take_and_asks_again() {
    let mut app = fresh();
    let dimension = linear_dimension(&mut app);
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    type_text(&mut app, "DIMTAD");
    type_text_refused(&mut app, "abc", "Requires a whole number.");
    assert_eq!(
        last_error(&app).as_deref(),
        Some("Requires a whole number.")
    );
    assert_eq!(
        prompt(&app),
        format!(
            "DIMOVERRIDE  Enter new value for dimension variable <{}>:",
            current_value(&app, "DIMTAD")
        ),
        "the value prompt stays up"
    );
    type_text(&mut app, "1");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(
        stored(&app.tabs[app.active_tab].scene.document, dimension),
        vec![(77, XDataValue::Integer16(1))]
    );
}

#[test]
fn dimoverride_turning_tolerances_on_records_limits_off_as_autocad_does() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    override_dimension(&mut app, dimension, &["DIMTOL", "1"]);
    assert_eq!(
        stored(&app.tabs[i].scene.document, dimension),
        vec![
            (71, XDataValue::Integer16(1)),
            (72, XDataValue::Integer16(0))
        ]
    );

    // Limits on, which AutoCAD takes as tolerances off.
    override_dimension(&mut app, dimension, &["DIMLIM", "1"]);
    assert_eq!(
        stored(&app.tabs[i].scene.document, dimension),
        vec![
            (71, XDataValue::Integer16(0)),
            (72, XDataValue::Integer16(1))
        ]
    );
}

#[test]
fn dimoverride_on_and_off_words_are_accepted_for_switches() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    override_dimension(&mut app, dimension, &["DIMSAH", "On", "DIMTIX", "Off"]);
    assert_eq!(
        stored(&app.tabs[i].scene.document, dimension),
        vec![
            (173, XDataValue::Integer16(1)),
            (174, XDataValue::Integer16(0))
        ]
    );
}

#[test]
fn dimoverride_block_and_text_style_must_already_exist_in_the_drawing() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    type_text(&mut app, "DIMBLK");
    type_text_refused(&mut app, "NoSuchBlock", "Block \"NoSuchBlock\" not defined");
    assert_eq!(
        last_error(&app).as_deref(),
        Some("Block \"NoSuchBlock\" not defined")
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(
        prompt(&app),
        NAME_PROMPT,
        "a blank value keeps the variable and goes back to the names"
    );
    type_text(&mut app, "DIMTXSTY");
    type_text_refused(&mut app, "NoSuchStyle", "Text style \"NoSuchStyle\" not found");
    assert_eq!(
        last_error(&app).as_deref(),
        Some("Text style \"NoSuchStyle\" not found")
    );
    type_text(&mut app, "standard");
    assert_eq!(prompt(&app), LATER_NAME_PROMPT);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(prompt(&app), SELECT_PROMPT);
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    let document = &app.tabs[i].scene.document;
    let style = document
        .text_styles
        .iter()
        .find(|style| style.name == "Standard")
        .expect("the Standard text style")
        .handle;
    assert_eq!(
        stored(document, dimension),
        vec![(340, XDataValue::Handle(style))]
    );
}

#[test]
fn dimoverride_with_no_dimension_selected_changes_nothing_and_reports_nothing() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app);
    let dimension = linear_dimension(&mut app);
    let revision = app.command_line.error_revision;
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
    type_text(&mut app, "DIMTXT");
    type_text(&mut app, "0.5");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![line])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert!(!active(&app));
    let document = &app.tabs[i].scene.document;
    assert!(stored(document, dimension).is_empty());
    assert!(xdata_of(document, line).get_record("ACAD").is_none());
    assert_eq!(
        app.command_line.error_revision, revision,
        "AutoCAD reports nothing here"
    );
}

#[test]
fn dimoverride_inline_form_checks_every_value_before_it_changes_anything() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    app.tabs[i].scene.select_entity(dimension, true);
    refused(&mut app, "Requires a whole number.", |a| a.dispatch_command("DIMOVERRIDE APPLY DIMTXT 0.5 DIMTAD abc"));
    assert_eq!(
        last_error(&app).as_deref(),
        Some("Requires a whole number.")
    );
    assert!(stored(&app.tabs[i].scene.document, dimension).is_empty());
}

#[test]
fn dimoverride_inline_form_takes_text_values_with_spaces() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    app.tabs[i].scene.select_entity(dimension, true);
    succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE APPLY DIMPOST \"m m\""));
    assert_eq!(
        stored(&app.tabs[i].scene.document, dimension),
        vec![(3, XDataValue::String("m m".to_string()))]
    );
}

#[test]
fn dimoverride_is_one_undo_step() {
    let mut app = fresh();
    let i = app.active_tab;
    let dimension = linear_dimension(&mut app);
    override_dimension(&mut app, dimension, &["DIMTXT", "0.5", "DIMDEC", "2"]);
    assert_eq!(stored(&app.tabs[i].scene.document, dimension).len(), 2);
    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        stored(&app.tabs[i].scene.document, dimension).is_empty(),
        "one undo removes both overrides"
    );
}
