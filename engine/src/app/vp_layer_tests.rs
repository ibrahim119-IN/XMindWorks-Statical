//! VPLAYER and the per-viewport layer properties behind it: AutoCAD's storage,
//! the option flow, refusals, rendering and the DXF and DWG round trips.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::scene::vp_layer::VpLayerKind;
use crate::scene::Scene;
use codec::entities::{Line, Viewport};
use codec::objects::XRecordValue;
use codec::types::{Handle, Vector3};
use codec::EntityType;

/// AutoCAD's stored values for the same inputs (see plan/autocad probes V2-V9).
const ACI_RED_STORED: i32 = -1_023_410_175; // 0xC3000001
const TRUE_RED_STORED: i32 = -1_023_475_712; // 0xC2FF0000
const HALF_TRANSPARENT_STORED: i32 = 33_554_559; // 0x0200007F

/// A paper layout "Sheet" with one 100 x 70 viewport made active, and a layer
/// "L1" on which the tests put overrides.
fn sheet_app() -> (OpenCADStudio, Handle, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let mut scene = Scene::new();
    // A new drawing's document, with its standard tables and the Normal plot style.
    scene.document = app.tabs[app.active_tab].scene.document.clone();
    scene.document.add_layout("Sheet").unwrap();
    scene.set_current_layout("Sheet".into());
    let mut viewport = Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(50.0, 35.0, 0.0);
    viewport.width = 100.0;
    viewport.height = 70.0;
    viewport.view_height = 35.0;
    viewport.custom_scale = 0.5;
    viewport.view_direction = Vector3::UNIT_Z;
    viewport.status.is_on = true;
    let vp = scene.add_entity(EntityType::Viewport(viewport));
    scene.active_viewport = Some(vp);
    let mut layer = codec::tables::Layer::new("L1");
    layer.handle = scene.document.allocate_handle();
    let layer_handle = layer.handle;
    scene.document.layers.add(layer).unwrap();
    let i = app.active_tab;
    app.tabs[i].scene = scene;
    (app, vp, layer_handle)
}

fn scene(app: &OpenCADStudio) -> &Scene {
    &app.tabs[app.active_tab].scene
}

fn scene_mut(app: &mut OpenCADStudio) -> &mut Scene {
    let i = app.active_tab;
    &mut app.tabs[i].scene
}

/// Start VPLAYER and feed it the lines, then leave it at the option prompt and
/// end it with Enter.
fn vplayer(app: &mut OpenCADStudio, lines: &[&str]) {
    start_vplayer(app);
    for line in lines {
        type_line(app, line);
    }
    type_line(app, "");
}

/// Answer the active command as the user typing a line does: a word is an
/// answer to its prompt, never a new command, and an empty line is Enter.
fn type_line(app: &mut OpenCADStudio, line: &str) {
    let input = if line.is_empty() {
        StepInput::Enter
    } else {
        StepInput::Text(line.to_string())
    };
    succeeds(app, |a| a.feed_command(input));
}

/// `type_line` for an answer the command refuses, with `expected` in its message.
fn type_line_refused(app: &mut OpenCADStudio, line: &str, expected: &str) {
    let input = if line.is_empty() {
        StepInput::Enter
    } else {
        StepInput::Text(line.to_string())
    };
    refused(app, expected, |a| a.feed_command(input));
}

fn start_vplayer(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.run_command_line("VPLAYER"));
}

fn error_text(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn history_has(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line
        .history
        .iter()
        .any(|entry| entry.text.contains(text))
}

fn stored(app: &OpenCADStudio, vp: Handle, kind: VpLayerKind) -> Option<XRecordValue> {
    scene(app).layer_viewport_value("L1", vp, kind)
}

fn frozen_in(app: &OpenCADStudio, vp: Handle, layer: Handle) -> bool {
    match scene(app).document.get_entity(vp) {
        Some(EntityType::Viewport(v)) => v.frozen_layers.contains(&layer),
        _ => false,
    }
}

#[test]
fn layfrz_vpfreeze_changes_only_the_active_layout_viewport() {
    let (mut app, vp, layer) = sheet_app();
    let other = scene_mut(&mut app).add_entity(EntityType::Viewport(Viewport::new()));
    let mut line = Line::new();
    line.common.layer = "L1".into();
    let handle = scene_mut(&mut app).add_entity(EntityType::Line(line));
    succeeds(&mut app, |a| a.run_command_line("LAYFRZ"));
    type_line(&mut app, "Settings");
    type_line(&mut app, "Viewports");
    type_line(&mut app, "Vpfreeze");
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![handle])));
    type_line(&mut app, "");
    assert!(frozen_in(&app, vp, layer));
    assert!(!frozen_in(&app, other, layer));
    assert!(!scene(&app).document.layers.get("L1").unwrap().is_frozen());
}

#[test]
fn colour_index_override_is_stored_the_way_autocad_stores_it() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["C", "1", "L1", ""]);
    assert!(
        matches!(stored(&app, vp, VpLayerKind::Color), Some(XRecordValue::Int32(v)) if v == ACI_RED_STORED),
        "{:?}",
        stored(&app, vp, VpLayerKind::Color)
    );
    // Rendered in the viewport the layer's entities take the override colour.
    let mut doc_line = Line::from_points(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
    doc_line.common.layer = "L1".into();
    let document = &scene(&app).document;
    let (_, _, _, _, aci) = crate::scene::view::render::render_style_for_viewport(
        document,
        &EntityType::Line(doc_line),
        Some(vp),
    );
    assert_eq!(aci, 1, "the viewport shows the layer in colour 1");
}

#[test]
fn truecolour_override_is_packed_as_autocad_packs_it() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["C", "T", "255,0,0", "L1", ""]);
    assert!(
        matches!(stored(&app, vp, VpLayerKind::Color), Some(XRecordValue::Int32(v)) if v == TRUE_RED_STORED),
        "{:?}",
        stored(&app, vp, VpLayerKind::Color)
    );
}

#[test]
fn transparency_and_lineweight_overrides_are_stored() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["TR", "50", "L1", "", "LW", "0.50", "L1", ""]);
    assert!(
        matches!(stored(&app, vp, VpLayerKind::Transparency), Some(XRecordValue::Int32(v)) if v == HALF_TRANSPARENT_STORED),
        "{:?}",
        stored(&app, vp, VpLayerKind::Transparency)
    );
    assert!(
        matches!(
            stored(&app, vp, VpLayerKind::LineWeight),
            Some(XRecordValue::Int32(50))
        ),
        "{:?}",
        stored(&app, vp, VpLayerKind::LineWeight)
    );
}

#[test]
fn linetype_override_names_a_loaded_linetype_and_refuses_others() {
    let (mut app, vp, _) = sheet_app();
    start_vplayer(&mut app);
    type_line(&mut app, "LT");
    type_line(&mut app, "NOPE");
    type_line(&mut app, "L1");
    type_line_refused(&mut app, "", "linetype \"NOPE\" is not loaded");
    type_line(&mut app, "");
    assert!(
        error_text(&app).contains("linetype \"NOPE\" is not loaded"),
        "{}",
        error_text(&app)
    );
    assert!(stored(&app, vp, VpLayerKind::Linetype).is_none());
    vplayer(&mut app, &["LT", "Continuous", "L1", ""]);
    assert!(matches!(
        stored(&app, vp, VpLayerKind::Linetype),
        Some(XRecordValue::Handle(_))
    ));
}

#[test]
fn freeze_and_thaw_change_only_the_viewport_freeze_list() {
    let (mut app, vp, layer) = sheet_app();
    start_vplayer(&mut app);
    type_line(&mut app, "F L1");
    type_line(&mut app, "");
    assert!(frozen_in(&app, vp, layer));
    start_vplayer(&mut app);
    type_line(&mut app, "T L1");
    type_line(&mut app, "");
    assert!(!frozen_in(&app, vp, layer));
}

#[test]
fn reset_thaws_the_layer_and_keeps_the_overrides() {
    let (mut app, vp, layer) = sheet_app();
    vplayer(&mut app, &["C", "1", "L1", ""]);
    vplayer(&mut app, &["F", "L1", ""]);
    assert!(frozen_in(&app, vp, layer));
    vplayer(&mut app, &["R", "L1", ""]);
    assert!(!frozen_in(&app, vp, layer));
    assert!(
        stored(&app, vp, VpLayerKind::Color).is_some(),
        "Reset leaves the overrides"
    );
}

#[test]
fn remove_overrides_drops_the_records_as_autocad_does() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["C", "1", "L1", "", "LW", "0.50", "L1", ""]);
    assert!(stored(&app, vp, VpLayerKind::Color).is_some());
    vplayer(&mut app, &["M", "A", "L1", ""]);
    assert!(stored(&app, vp, VpLayerKind::Color).is_none());
    assert!(stored(&app, vp, VpLayerKind::LineWeight).is_none());
    let layer = scene(&app).document.layers.get("L1").unwrap().handle;
    let dictionary = scene(&app).document.extension_dictionary_handle(layer);
    let names: Vec<String> = dictionary
        .and_then(|h| match scene(&app).document.objects.get(&h) {
            Some(codec::objects::ObjectType::Dictionary(d)) => {
                Some(d.entries.iter().map(|(n, _)| n.clone()).collect())
            }
            _ => None,
        })
        .unwrap_or_default();
    assert!(
        !names.iter().any(|n| n.starts_with("ADSK_XREC_LAYER_")),
        "{names:?}"
    );
}

#[test]
fn newfrz_creates_a_layer_frozen_in_new_viewports_and_refuses_an_existing_name() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["N", "VPNEW", ""]);
    let created = scene(&app)
        .document
        .layers
        .get("VPNEW")
        .expect("created")
        .clone();
    assert!(created.flags.frozen_in_new_viewport);
    assert!(frozen_in(&app, vp, created.handle));
    start_vplayer(&mut app);
    type_line(&mut app, "N");
    type_line_refused(&mut app, "L1", "Layer \"L1\" already exists");
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(
        error_text(&app).contains("Layer \"L1\" already exists."),
        "{}",
        error_text(&app)
    );
}

#[test]
fn vpvisdflt_sets_and_clears_the_new_viewport_freeze_flag() {
    let (mut app, _, _) = sheet_app();
    vplayer(&mut app, &["V", "L1", "F", ""]);
    assert_eq!(scene(&app).layer_frozen_in_new_viewports("L1"), Some(true));
    vplayer(&mut app, &["V", "L1", "T", ""]);
    assert_eq!(scene(&app).layer_frozen_in_new_viewports("L1"), Some(false));
}

#[test]
fn refused_inputs_say_why_and_change_nothing() {
    let (mut app, vp, _) = sheet_app();
    let before = stored(&app, vp, VpLayerKind::LineWeight);
    start_vplayer(&mut app);
    type_line(&mut app, "C");
    type_line(&mut app, "1");
    type_line(&mut app, "NOSUCH");
    type_line_refused(&mut app, "", "layer \"NOSUCH\" does not exist");
    type_line(&mut app, "");
    assert!(
        error_text(&app).contains("layer \"NOSUCH\" does not exist"),
        "{}",
        error_text(&app)
    );
    start_vplayer(&mut app);
    type_line(&mut app, "TR");
    type_line_refused(&mut app, "95", "transparency value from 0 to 90");
    type_line_refused(&mut app, "L1", "transparency value from 0 to 90");
    type_line_refused(&mut app, "", "transparency value from 0 to 90");
    type_line_refused(&mut app, "", "transparency value from 0 to 90");
    assert!(
        error_text(&app).contains("transparency value from 0 to 90"),
        "{}",
        error_text(&app)
    );
    start_vplayer(&mut app);
    type_line(&mut app, "LW");
    type_line_refused(&mut app, "9", "lineweight");
    type_line_refused(&mut app, "L1", "lineweight");
    type_line_refused(&mut app, "", "lineweight");
    type_line_refused(&mut app, "", "lineweight");
    assert!(
        error_text(&app).contains("lineweight"),
        "{}",
        error_text(&app)
    );
    assert_eq!(stored(&app, vp, VpLayerKind::LineWeight), before);
    assert!(stored(&app, vp, VpLayerKind::Color).is_none());
}

#[test]
fn overrides_and_freezes_survive_dxf_and_dwg_round_trips() {
    let (mut app, vp, _) = sheet_app();
    vplayer(
        &mut app,
        &["C", "1", "L1", "", "TR", "50", "L1", "", "F", "L1", ""],
    );
    let dxf = codec::DxfWriter::new(&scene(&app).document)
        .write_to_vec()
        .expect("write DXF");
    let read = codec::DxfReader::from_reader(std::io::Cursor::new(dxf))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_overrides(&read, vp);
    let dwg = codec::DwgWriter::write_to_vec(&scene(&app).document).expect("write DWG");
    let read = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    assert_overrides(&read, vp);
}

fn assert_overrides(document: &codec::CadDocument, vp: Handle) {
    let layer = document.layers.get("L1").expect("L1 survives").handle;
    let colour = document
        .layer_viewport_overrides(
            layer,
            codec::objects::KnownXRecordKind::LayerViewportColorOverride,
        )
        .into_iter()
        .find_map(|(h, v)| (h == vp).then_some(v));
    assert!(
        matches!(colour, Some(XRecordValue::Int32(v)) if v == ACI_RED_STORED),
        "{colour:?}"
    );
    let alpha = document
        .layer_viewport_overrides(
            layer,
            codec::objects::KnownXRecordKind::LayerViewportAlphaOverride,
        )
        .into_iter()
        .find_map(|(h, v)| (h == vp).then_some(v));
    assert!(
        matches!(alpha, Some(XRecordValue::Int32(v)) if v == HALF_TRANSPARENT_STORED),
        "{alpha:?}"
    );
    let frozen = match document.get_entity(vp) {
        Some(EntityType::Viewport(v)) => v.frozen_layers.contains(&layer),
        _ => false,
    };
    assert!(frozen, "the VP freeze survives");
}

#[test]
fn vplayer_needs_an_active_viewport_to_start() {
    let (mut app, _, _) = sheet_app();
    scene_mut(&mut app).active_viewport = None;
    refused(&mut app, "enter a viewport first", |a| a.run_command_line("VPLAYER"));
    assert!(
        error_text(&app).contains("enter a viewport first"),
        "{}",
        error_text(&app)
    );
}

/// A second paper viewport on the sheet, id 3, that is not the active one.
fn second_viewport(app: &mut OpenCADStudio) -> Handle {
    let mut viewport = Viewport::new();
    viewport.id = 3;
    viewport.center = Vector3::new(150.0, 35.0, 0.0);
    viewport.width = 60.0;
    viewport.height = 40.0;
    viewport.view_height = 20.0;
    viewport.custom_scale = 0.5;
    viewport.status.is_on = true;
    scene_mut(app).add_entity(EntityType::Viewport(viewport))
}

#[test]
fn vplayer_select_option_takes_the_picked_viewports_as_objects() {
    let (mut app, active, _) = sheet_app();
    let other = second_viewport(&mut app);
    start_vplayer(&mut app);
    for line in ["C", "1", "L1", "S"] {
        type_line(&mut app, line);
    }
    assert!(
        history_has(&app, "Select objects:"),
        "the Select option asks for objects"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![other])));
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(
        matches!(stored_on(&app, other, VpLayerKind::Color), Some(XRecordValue::Int32(v)) if v == ACI_RED_STORED),
        "{:?}; errors {:?}; history {:?}",
        stored_on(&app, other, VpLayerKind::Color),
        app.command_line.last_error,
        app.command_line
            .history
            .iter()
            .rev()
            .take(6)
            .map(|e| e.text.clone())
            .collect::<Vec<_>>()
    );
    assert!(
        stored_on(&app, active, VpLayerKind::Color).is_none(),
        "the active viewport is untouched"
    );
}

#[test]
fn vplayer_blank_layer_answer_takes_the_layers_of_the_objects_picked() {
    let (mut app, vp, _) = sheet_app();
    let mut line = Line::from_points(Vector3::new(20.0, 20.0, 0.0), Vector3::new(30.0, 20.0, 0.0));
    line.common.layer = "L1".into();
    let object = scene_mut(&mut app).add_entity(EntityType::Line(line));
    start_vplayer(&mut app);
    for line in ["C", "1", ""] {
        type_line(&mut app, line);
    }
    assert!(history_has(&app, "Select objects:"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![object])));
    type_line(&mut app, "");
    type_line(&mut app, "");
    assert!(
        matches!(stored(&app, vp, VpLayerKind::Color), Some(XRecordValue::Int32(v)) if v == ACI_RED_STORED),
        "{:?}",
        stored(&app, vp, VpLayerKind::Color)
    );
}

#[test]
fn vplayer_select_with_nothing_picked_goes_back_to_the_viewport_prompt() {
    let (mut app, vp, _) = sheet_app();
    start_vplayer(&mut app);
    for line in ["C", "1", "L1", "S"] {
        type_line(&mut app, line);
    }
    type_line(&mut app, "");
    assert!(
        history_has(&app, "Specify viewport(s)"),
        "back at the viewport prompt"
    );
    assert!(stored(&app, vp, VpLayerKind::Color).is_none());
}

fn stored_on(app: &OpenCADStudio, vp: Handle, kind: VpLayerKind) -> Option<XRecordValue> {
    scene(app).layer_viewport_value("L1", vp, kind)
}

/// The ACAD_PLOTSTYLENAME placeholder handle of a plot style name.
fn plot_style_placeholder(app: &OpenCADStudio, name: &str) -> Option<Handle> {
    scene(app).plot_style_handle(name)
}

#[test]
fn vplayer_pstyle_stores_the_plot_style_placeholder_as_autocad_does() {
    let (mut app, vp, _) = sheet_app();
    let placeholder = plot_style_placeholder(&app, "Normal").expect("the default Normal style");
    vplayer(&mut app, &["P", "Normal", "L1", ""]);
    assert!(
        matches!(stored(&app, vp, VpLayerKind::PlotStyle), Some(XRecordValue::Handle(h)) if h == placeholder),
        "{:?}",
        stored(&app, vp, VpLayerKind::PlotStyle)
    );
}

#[test]
fn vplayer_pstyle_refuses_a_name_the_drawing_does_not_have() {
    let (mut app, vp, _) = sheet_app();
    start_vplayer(&mut app);
    type_line(&mut app, "P");
    type_line(&mut app, "NoSuchStyle");
    type_line(&mut app, "L1");
    type_line_refused(&mut app, "", "Unknown plot style");
    type_line(&mut app, "");
    assert!(
        error_text(&app).contains("Unknown plot style."),
        "{}",
        error_text(&app)
    );
    assert!(stored(&app, vp, VpLayerKind::PlotStyle).is_none());
}

#[test]
fn remove_overrides_pstyle_removes_the_plot_style_override() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["P", "Normal", "L1", ""]);
    assert!(stored(&app, vp, VpLayerKind::PlotStyle).is_some());
    vplayer(&mut app, &["M", "PSTYLE", "L1", ""]);
    assert!(stored(&app, vp, VpLayerKind::PlotStyle).is_none());
}

#[test]
fn layer_manager_columns_show_the_active_viewports_overrides() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["C", "1", "L1", ""]);
    app.active_modal = Some(crate::app::ModalKind::Layers);
    app.refresh_layer_vp_views();
    let i = app.active_tab;
    assert_eq!(app.tabs[i].layers.vp_active, Some(vp));
    let view = scene(&app).layer_viewport_view("L1", vp);
    assert_eq!(view.color, Some(codec::types::Color::Index(1)));
    assert!(view.any());
}

#[test]
fn remove_viewport_overrides_for_all_layers_in_this_viewport_clears_them() {
    let (mut app, vp, _) = sheet_app();
    vplayer(&mut app, &["C", "1", "L1", "", "TR", "50", "L1", ""]);
    assert!(stored(&app, vp, VpLayerKind::Color).is_some());
    app.active_modal = Some(crate::app::ModalKind::Layers);
    let _ = app.update(Message::LayerRemoveVpOverrides(
        crate::ui::window::layers::VpOverrideRemoval::AllThisViewport,
    ));
    assert!(stored(&app, vp, VpLayerKind::Color).is_none());
    assert!(stored(&app, vp, VpLayerKind::Transparency).is_none());
    assert!(!scene(&app).layer_viewport_view("L1", vp).any());
}

/// Open the Layer Manager on the sheet: its rows and the active viewport's overrides.
fn open_layer_manager(app: &mut OpenCADStudio) {
    app.active_modal = Some(crate::app::ModalKind::Layers);
    app.refresh_layer_panel();
    app.refresh_layer_vp_views();
}

/// Select the named rows of the open Layer Manager (the first one is the anchor).
fn select_rows(app: &mut OpenCADStudio, names: &[&str]) {
    let i = app.active_tab;
    let indexes: Vec<usize> = names
        .iter()
        .filter_map(|name| app.tabs[i].layers.layers.iter().position(|row| row.name == *name))
        .collect();
    app.tabs[i].layers.selected = indexes.first().copied();
    app.tabs[i].layers.selected_multi = indexes;
}

#[test]
fn vp_colour_column_writes_one_override_and_one_undo_step_removes_it() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpColorSet(codec::types::Color::Index(1)));
    assert_eq!(
        stored(&app, vp, VpLayerKind::Color),
        Some(XRecordValue::Int32(ACI_RED_STORED))
    );
    // Keystrokes are swallowed while a modal is open (#126), so undo runs with the manager closed.
    app.active_modal = None;
    let _ = app.update(Message::Undo);
    assert!(stored(&app, vp, VpLayerKind::Color).is_none(), "one undo step");
}

#[test]
fn choosing_the_layers_own_colour_removes_the_viewport_override() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpColorSet(codec::types::Color::Index(1)));
    assert!(stored(&app, vp, VpLayerKind::Color).is_some());
    let own = scene(&app).document.layers.get("L1").expect("L1").color;
    let _ = app.update(Message::LayerVpColorSet(own));
    assert!(stored(&app, vp, VpLayerKind::Color).is_none(), "the layer's own colour is no override");
}

#[test]
fn a_vp_column_edit_applies_to_every_selected_row_in_one_undo_step() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["0", "L1"]);
    let _ = app.update(Message::LayerVpColorSet(codec::types::Color::Index(1)));
    for name in ["0", "L1"] {
        assert_eq!(
            scene(&app).layer_viewport_value(name, vp, VpLayerKind::Color),
            Some(XRecordValue::Int32(ACI_RED_STORED)),
            "{name} gets the override"
        );
    }
    app.active_modal = None;
    let _ = app.update(Message::Undo);
    for name in ["0", "L1"] {
        assert!(scene(&app).layer_viewport_value(name, vp, VpLayerKind::Color).is_none());
    }
}

#[test]
fn vp_transparency_column_stores_a_percent_and_the_layers_own_value_removes_it() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpTransparencyEdit("L1".into(), "50".into()));
    assert_eq!(scene(&app).layer_viewport_view("L1", vp).transparency, Some(50));
    let _ = app.update(Message::LayerVpTransparencyEdit("L1".into(), "0".into()));
    assert!(
        !scene(&app).layer_viewport_view("L1", vp).any(),
        "0 is the layer's own transparency, so the override goes"
    );
}

#[test]
fn vp_lineweight_column_removes_an_override_equal_to_the_layers_own_weight() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpLineweightSet(codec::types::LineWeight::Value(50)));
    assert!(scene(&app).layer_viewport_view("L1", vp).lineweight.is_some());
    let own = scene(&app).document.layers.get("L1").expect("L1").line_weight;
    let _ = app.update(Message::LayerVpLineweightSet(own));
    assert!(scene(&app).layer_viewport_view("L1", vp).lineweight.is_none());
}

#[test]
fn vp_plot_style_column_refuses_an_unknown_style_and_skips_the_layers_own() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpPlotStyleSet("L1".into(), "NoSuchStyle".into()));
    assert!(error_text(&app).contains("Unknown plot style."), "{}", error_text(&app));
    assert!(stored(&app, vp, VpLayerKind::PlotStyle).is_none());
    let _ = app.update(Message::LayerVpPlotStyleSet("L1".into(), "Normal".into()));
    assert!(
        stored(&app, vp, VpLayerKind::PlotStyle).is_none(),
        "Normal is the layer's own plot style, so no override is stored"
    );
}

#[test]
fn vp_plot_style_compares_with_the_layers_own_named_style_from_its_plot_style_entry() {
    use crate::io::plot_style::{PlotStyleEntry, PlotStyleTable};
    let (mut app, vp, _) = sheet_app();
    let mut table = PlotStyleTable::identity("named.stb");
    table.is_stb = true;
    table.named_entries.insert(
        "T6RED".into(),
        PlotStyleEntry { color: Some([255, 0, 0]), ..Default::default() },
    );
    app.active_plot_style = Some(table.clone());
    let i = app.active_tab;
    app.tabs[i].scene.document.header.plotstyle_mode = false;
    let own = crate::app::style_ops::named_plot_style_handle(
        &mut app.tabs[i].scene.document,
        "T6RED",
        Some(&table),
    )
    .expect("T6RED is in the named table");
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut("L1")
        .expect("L1")
        .plotstyle_handle = own;
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpPlotStyleSet("L1".into(), "T6RED".into()));
    assert!(
        stored(&app, vp, VpLayerKind::PlotStyle).is_none(),
        "T6RED is the layer's own named style, so no override is stored"
    );
    let _ = app.update(Message::LayerVpPlotStyleSet("L1".into(), "Normal".into()));
    assert!(
        stored(&app, vp, VpLayerKind::PlotStyle).is_some(),
        "Normal differs from the layer's own T6RED, so the override is stored"
    );
}

#[test]
fn vp_linetype_column_refuses_a_linetype_the_drawing_does_not_load() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpLinetypeSet("NoSuchLinetype".into()));
    assert!(error_text(&app).contains("is not loaded"), "{}", error_text(&app));
    assert!(stored(&app, vp, VpLayerKind::Linetype).is_none());
}

#[test]
fn a_vp_column_edit_without_an_active_viewport_changes_nothing() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    open_layer_manager(&mut app);
    let before = app.tabs[app.active_tab].history.undo_stack.len();
    let _ = app.update(Message::LayerVpColorSet(codec::types::Color::Index(1)));
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), before);
}

#[test]
fn bylayer_choices_remove_the_lineweight_and_linetype_overrides() {
    let (mut app, vp, _) = sheet_app();
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerVpLineweightSet(codec::types::LineWeight::Value(50)));
    assert!(scene(&app).layer_viewport_view("L1", vp).lineweight.is_some());
    let _ = app.update(Message::LayerVpLineweightSet(codec::types::LineWeight::ByLayer));
    assert!(scene(&app).layer_viewport_view("L1", vp).lineweight.is_none());
    let _ = app.update(Message::LayerVpLinetypeSet("ByLayer".into()));
    assert!(stored(&app, vp, VpLayerKind::Linetype).is_none());
    assert!(!error_text(&app).contains("not loaded"), "{}", error_text(&app));
}
