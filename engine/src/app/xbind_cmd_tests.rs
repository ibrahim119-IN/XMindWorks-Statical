//! XBIND (-XBIND), driven through the app's command path against a real attached
//! drawing: a source DWG written to disk, attached as the reference PLAN, resolved
//! so its dependent symbols (PLAN|WALLS, PLAN|DASHED, ...) exist, then bound. The
//! expected names follow AutoCAD 2027's headless probes: the bound symbol is
//! `PLAN$0$name`, a layer brings its linetype, a dimension style its text style, a
//! block its layers and linetypes, and the layer still on a renamed linetype follows.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Circle, Line};
use codec::tables::{BlockRecord, DimStyle, Layer, LineType, TextStyle};
use codec::types::Vector3;
use codec::{CadDocument, EntityType};
use std::path::Path;

const LAYER_PROMPT: &str = "XBIND  Enter dependent Layer name(s):";

/// The symbols XBIND binds: layer WALLS on linetype DASHED, text style STY1, the
/// dimension style DS1 (text style STY1), and block DOOR (a circle on WALLS).
fn source_drawing() -> CadDocument {
    let mut doc = CadDocument::new();
    let mut linetype = LineType::new("DASHED");
    linetype.handle = doc.allocate_handle();
    doc.line_types.add(linetype).unwrap();
    let mut layer = Layer::new("WALLS");
    layer.line_type = "DASHED".to_string();
    layer.handle = doc.allocate_handle();
    doc.layers.add(layer).unwrap();
    let mut style = TextStyle::new("STY1");
    let style_handle = doc.allocate_handle();
    style.handle = style_handle;
    doc.text_styles.add(style).unwrap();
    let mut dim_style = DimStyle::new("DS1");
    dim_style.dimtxsty = "STY1".to_string();
    dim_style.dimtxsty_handle = style_handle;
    dim_style.handle = doc.allocate_handle();
    doc.dim_styles.add(dim_style).unwrap();
    let mut door = BlockRecord::new("DOOR");
    door.handle = doc.allocate_handle();
    let door_handle = door.handle;
    doc.block_records.add(door).unwrap();
    let mut circle = Circle::new();
    circle.common.layer = "WALLS".to_string();
    circle.common.owner_handle = door_handle;
    doc.add_entity(EntityType::Circle(circle)).unwrap();
    let mut line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0));
    line.common.layer = "WALLS".to_string();
    doc.add_entity(EntityType::Line(line)).unwrap();
    doc
}

/// A new drawing with the reference PLAN attached from `dir/plan.dwg` and resolved.
fn host_with_plan(dir: &Path) -> OpenCADStudio {
    let source = source_drawing();
    let bytes =
        crate::io::save_to_bytes(&source, "dwg", source.version).expect("save the source drawing");
    let plan = dir.join("plan.dwg");
    std::fs::write(&plan, &bytes).unwrap();
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].current_path = Some(dir.join("host.dwg"));
    let doc = &mut app.tabs[i].scene.document;
    let mut reference = BlockRecord::new("PLAN");
    reference.flags.is_xref = true;
    reference.xref_path = plan.to_string_lossy().into_owned();
    reference.handle = doc.allocate_handle();
    doc.block_records.add(reference).unwrap();
    let _ = crate::io::xref::resolve_xrefs(doc, dir);
    assert!(
        app.tabs[i]
            .scene
            .document
            .layers
            .get("PLAN|WALLS")
            .is_some(),
        "the attached reference brings its dependent layer"
    );
    app
}

fn temp_dir(tag: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocs_xbind_{tag}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Runs a command line that must be refused with `expected`, and returns the text it added.
fn run_capture_refused(app: &mut OpenCADStudio, cmd: &str, expected: &str) -> String {
    let start = app.command_line.history.len();
    refused(app, expected, |a| a.run_command_line(cmd));
    app.command_line.history[start..]
        .iter()
        .map(|entry| entry.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Runs a command line and returns the text it added to the history.
fn run_capture(app: &mut OpenCADStudio, cmd: &str) -> String {
    let start = app.command_line.history.len();
    succeeds(app, |a| a.run_command_line(cmd));
    app.command_line.history[start..]
        .iter()
        .map(|entry| entry.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn document(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

#[test]
fn xbind_block_binds_the_block_with_its_layer_and_linetype() {
    let dir = temp_dir("block");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND BLOCK PLAN|DOOR");
    assert!(out.contains("1 Block(s) bound."), "got: {out:?}");

    let doc = document(&app);
    let door = doc
        .block_records
        .get("PLAN$0$DOOR")
        .expect("the bound block");
    assert!(
        doc.block_records.get("PLAN|DOOR").is_none(),
        "the dependent name is gone"
    );
    let layer = doc
        .layers
        .get("PLAN$0$WALLS")
        .expect("the layer comes along");
    assert!(
        !layer.flags.xref_dependent,
        "the bound layer is a normal one"
    );
    assert_eq!(
        layer.line_type, "PLAN$0$DASHED",
        "the layer's linetype is bound too"
    );
    assert!(doc.line_types.get("PLAN$0$DASHED").is_some());
    let circle = doc
        .entities()
        .find(|entity| entity.common().owner_handle == door.handle)
        .expect("the bound block keeps its circle");
    assert_eq!(
        circle.common().layer,
        "PLAN$0$WALLS",
        "references follow the rename"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_layer_renames_it_and_brings_its_linetype() {
    let dir = temp_dir("layer");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND LAYER PLAN|WALLS");
    assert!(out.contains("1 Layer(s) bound."), "got: {out:?}");
    let doc = document(&app);
    assert!(doc.layers.get("PLAN|WALLS").is_none());
    assert_eq!(
        doc.layers
            .get("PLAN$0$WALLS")
            .expect("bound layer")
            .line_type,
        "PLAN$0$DASHED"
    );
    assert!(doc.line_types.get("PLAN$0$DASHED").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_linetype_renames_it_and_the_layer_still_using_it_follows() {
    let dir = temp_dir("ltype");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND LT PLAN|DASHED");
    assert!(out.contains("1 Linetype(s) bound."), "got: {out:?}");
    let doc = document(&app);
    assert!(doc.line_types.get("PLAN|DASHED").is_none());
    assert!(doc.line_types.get("PLAN$0$DASHED").is_some());
    assert_eq!(
        doc.layers
            .get("PLAN|WALLS")
            .expect("the dependent layer stays")
            .line_type,
        "PLAN$0$DASHED",
        "the layer's linetype reference follows the rename"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_dimstyle_brings_its_text_style() {
    let dir = temp_dir("dimstyle");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND D PLAN|DS1");
    assert!(out.contains("1 Dimstyle(s) bound."), "got: {out:?}");
    let doc = document(&app);
    let style = doc
        .dim_styles
        .get("PLAN$0$DS1")
        .expect("bound dimension style");
    assert_eq!(
        style.dimtxsty, "PLAN$0$STY1",
        "the dimension style's text style follows"
    );
    assert!(doc.text_styles.get("PLAN$0$STY1").is_some());
    assert!(doc.text_styles.get("PLAN|STY1").is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_style_renames_the_text_style() {
    let dir = temp_dir("style");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND S PLAN|STY1");
    assert!(out.contains("1 Style(s) bound."), "got: {out:?}");
    assert!(document(&app).text_styles.get("PLAN$0$STY1").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_takes_the_next_counter_when_the_name_is_taken() {
    let dir = temp_dir("taken");
    let mut app = host_with_plan(&dir);
    let i = app.active_tab;
    let mut taken = Layer::new("PLAN$0$WALLS");
    taken.handle = app.tabs[i].scene.document.allocate_handle();
    app.tabs[i].scene.document.layers.add(taken).unwrap();
    let out = run_capture(&mut app, "XBIND LAYER PLAN|WALLS");
    assert!(out.contains("1 Layer(s) bound."), "got: {out:?}");
    assert!(document(&app).layers.get("PLAN$1$WALLS").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_a_name_without_its_reference_matches_nothing_and_changes_nothing() {
    let dir = temp_dir("nomatch");
    let mut app = host_with_plan(&dir);
    let before: Vec<String> = document(&app).layers.names().map(str::to_string).collect();
    let out = run_capture_refused(&mut app, "XBIND LAYER DOOR", "No matching Layer names found.");
    assert!(
        out.contains("No matching Layer names found."),
        "got: {out:?}"
    );
    let after: Vec<String> = document(&app).layers.names().map(str::to_string).collect();
    assert_eq!(before, after);
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_wildcard_binds_every_dependent_name_it_matches() {
    let dir = temp_dir("wild");
    let mut app = host_with_plan(&dir);
    let out = run_capture(&mut app, "XBIND LA PLAN|*");
    assert!(out.contains("1 Layer(s) bound."), "got: {out:?}");
    assert!(document(&app).layers.get("PLAN$0$WALLS").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_refuses_an_unknown_symbol_type() {
    let dir = temp_dir("keyword");
    let mut app = host_with_plan(&dir);
    let out = run_capture_refused(&mut app, "XBIND Q PLAN|WALLS", "Invalid option keyword.");
    assert!(out.contains("Invalid option keyword."), "got: {out:?}");
    assert!(document(&app).layers.get("PLAN$0$WALLS").is_none());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn dash_xbind_asks_for_the_type_then_the_names() {
    let dir = temp_dir("dash");
    let mut app = host_with_plan(&dir);
    succeeds(&mut app, |a| a.dispatch_command("-XBIND"));
    let prompt = |app: &OpenCADStudio| {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
            .unwrap_or_default()
    };
    assert_eq!(
        prompt(&app),
        "XBIND  Enter symbol type to bind [Block/Dimstyle/LAyer/LType/Style]:"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("LA".to_string())));
    assert_eq!(prompt(&app), LAYER_PROMPT);
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("PLAN|WALLS".to_string())));
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "binding ends the command"
    );
    assert!(document(&app).layers.get("PLAN$0$WALLS").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn plain_xbind_runs_the_same_prompts() {
    let dir = temp_dir("plain");
    let mut app = host_with_plan(&dir);
    succeeds(&mut app, |a| a.dispatch_command("XBIND"));
    assert_eq!(
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
            .unwrap_or_default(),
        "XBIND  Enter symbol type to bind [Block/Dimstyle/LAyer/LType/Style]:"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("B".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("PLAN|DOOR".to_string())));
    assert!(document(&app).block_records.get("PLAN$0$DOOR").is_some());
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_is_one_undo_step() {
    let dir = temp_dir("undo");
    let mut app = host_with_plan(&dir);
    let _ = run_capture(&mut app, "XBIND BLOCK PLAN|DOOR");
    assert!(document(&app).block_records.get("PLAN$0$DOOR").is_some());
    app.automation_op(r#"{"op":"undo"}"#);
    let doc = document(&app);
    assert!(
        doc.block_records.get("PLAN|DOOR").is_some(),
        "undo restores the dependent block"
    );
    assert!(doc.block_records.get("PLAN$0$DOOR").is_none());
    assert!(
        doc.layers.get("PLAN$0$WALLS").is_none(),
        "and the layer it brought"
    );
    std::fs::remove_dir_all(&dir).ok();
}

#[test]
fn xbind_names_survive_a_dwg_save_and_reload() {
    let dir = temp_dir("dwg");
    let mut app = host_with_plan(&dir);
    let _ = run_capture(&mut app, "XBIND BLOCK PLAN|DOOR");
    let bytes =
        crate::io::save_to_bytes(document(&app), "dwg", document(&app).version).expect("save DWG");
    let reloaded = crate::io::load_bytes("host.dwg", bytes).expect("reload DWG");
    assert!(reloaded.block_records.get("PLAN$0$DOOR").is_some());
    assert!(reloaded.layers.get("PLAN$0$WALLS").is_some());
    assert!(reloaded.line_types.get("PLAN$0$DASHED").is_some());
    std::fs::remove_dir_all(&dir).ok();
}
