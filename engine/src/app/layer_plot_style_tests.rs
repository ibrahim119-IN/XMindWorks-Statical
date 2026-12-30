//! The Layer Manager's Plot Style column. In a named (STB) drawing a layer's plot
//! style is its ACAD_PLOTSTYLENAME entry: editable for the selected rows, one undo
//! step, kept by the DXF and DWG round trips. In a color-dependent (CTB) drawing the
//! column shows the layer's Color_N name and is read-only.

#[cfg(test)]
use crate::app::test_outcome::reply_ok;
use super::{Message, OpenCADStudio};
use crate::io::plot_style::{PlotStyleEntry, PlotStyleTable};
use crate::ui::window::layers::LayerSortCol;
use codec::objects::ObjectType;
use codec::types::Color;
use codec::{CadDocument, Handle};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    app
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

/// A named (STB) table with two styles, as the active plot style table.
fn named_table() -> PlotStyleTable {
    let mut table = PlotStyleTable::identity("named.stb");
    table.is_stb = true;
    for (name, rgb) in [("T6RED", [255, 0, 0]), ("T6BLUE", [0, 0, 255])] {
        table.named_entries.insert(
            name.into(),
            PlotStyleEntry {
                color: Some(rgb),
                ..Default::default()
            },
        );
    }
    table
}

/// A drawing with layer L1 of the given color. `named` selects named (STB) plot styles,
/// which PSTYLEMODE stores as 0 (color-dependent drawings store 1).
fn drawing(named: bool, color: Color) -> OpenCADStudio {
    let mut app = fresh_app();
    app.active_plot_style = Some(named_table());
    let i = app.active_tab;
    app.tabs[i].scene.document.header.plotstyle_mode = !named;
    add_layer(&mut app, "L1", color);
    app
}

fn add_layer(app: &mut OpenCADStudio, name: &str, color: Color) {
    let i = app.active_tab;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = app.tabs[i].scene.document.allocate_handle();
    layer.color = color;
    app.tabs[i]
        .scene
        .document
        .layers
        .add(layer)
        .expect("layer is added");
}

/// Give a layer the named style through the drawing's ACAD_PLOTSTYLENAME entry.
fn give_layer_style(app: &mut OpenCADStudio, layer: &str, style: &str) {
    let i = app.active_tab;
    let table = app.active_plot_style.clone();
    let handle = crate::app::style_ops::named_plot_style_handle(
        &mut app.tabs[i].scene.document,
        style,
        table.as_ref(),
    )
    .expect("the style is in the named table");
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut(layer)
        .expect("layer exists")
        .plotstyle_handle = handle;
}

/// The name a plot style handle has in a drawing's ACAD_PLOTSTYLENAME dictionary.
fn style_name_in(document: &CadDocument, handle: Handle) -> Option<String> {
    let dictionary = document
        .objects
        .get(&document.plot_style_name_dictionary_handle())?;
    let entries = match dictionary {
        ObjectType::Dictionary(dict) => &dict.entries,
        ObjectType::DictionaryWithDefault(dict) => &dict.entries,
        _ => return None,
    };
    entries
        .iter()
        .find(|(_, entry)| *entry == handle)
        .map(|(name, _)| name.clone())
}

fn open_layer_manager(app: &mut OpenCADStudio) {
    app.active_modal = Some(crate::app::ModalKind::Layers);
    app.refresh_layer_panel();
    app.refresh_layer_vp_views();
}

/// The Plot Style cell of a layer row in the open Layer Manager.
fn row_style(app: &OpenCADStudio, layer: &str) -> String {
    app.tabs[app.active_tab]
        .layers
        .layers
        .iter()
        .find(|row| row.name == layer)
        .map(|row| row.plot_style.clone())
        .unwrap_or_default()
}

fn select_rows(app: &mut OpenCADStudio, names: &[&str]) {
    let i = app.active_tab;
    let indexes: Vec<usize> = names
        .iter()
        .filter_map(|name| {
            app.tabs[i]
                .layers
                .layers
                .iter()
                .position(|row| row.name == *name)
        })
        .collect();
    app.tabs[i].layers.selected = indexes.first().copied();
    app.tabs[i].layers.selected_multi = indexes;
}

fn style_handle(app: &OpenCADStudio, layer: &str) -> Handle {
    doc(app)
        .layers
        .get(layer)
        .expect("layer exists")
        .plotstyle_handle
}

fn error_text(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn undo_steps(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

#[test]
fn named_drawing_shows_each_layers_plot_style_and_normal_when_it_has_none() {
    let mut app = drawing(true, Color::Index(1));
    give_layer_style(&mut app, "L1", "T6RED");
    add_layer(&mut app, "L2", Color::Index(2));
    open_layer_manager(&mut app);
    assert!(app.tabs[app.active_tab].layers.plot_style_named);
    assert_eq!(row_style(&app, "L1"), "T6RED");
    assert_eq!(row_style(&app, "L2"), "Normal");
}

#[test]
fn named_drawing_edit_stores_the_style_as_the_layers_entry_in_one_undo_step() {
    let mut app = drawing(true, Color::Index(1));
    give_layer_style(&mut app, "L1", "T6RED");
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let _ = app.update(Message::LayerPlotStyleSet("L1".into(), "T6BLUE".into()));
    assert_eq!(
        style_name_in(doc(&app), style_handle(&app, "L1")).as_deref(),
        Some("T6BLUE")
    );
    assert_eq!(doc(&app).layers.get("L1").expect("L1").plot_style, "T6BLUE");
    assert_eq!(row_style(&app, "L1"), "T6BLUE");
    // Keystrokes are swallowed while a modal is open (#126), so undo runs with the manager closed.
    app.active_modal = None;
    let _ = app.update(Message::Undo);
    assert_eq!(
        style_name_in(doc(&app), style_handle(&app, "L1")).as_deref(),
        Some("T6RED"),
        "one undo step"
    );
}

#[test]
fn named_drawing_edit_applies_to_every_selected_row_in_one_undo_step() {
    let mut app = drawing(true, Color::Index(1));
    add_layer(&mut app, "L2", Color::Index(2));
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1", "L2"]);
    let _ = app.update(Message::LayerPlotStyleSet("L1".into(), "T6BLUE".into()));
    assert_eq!(row_style(&app, "L1"), "T6BLUE");
    assert_eq!(row_style(&app, "L2"), "T6BLUE");
    app.active_modal = None;
    let _ = app.update(Message::Undo);
    assert_eq!(style_handle(&app, "L1"), Handle::NULL);
    assert_eq!(style_handle(&app, "L2"), Handle::NULL);
}

#[test]
fn named_drawing_refuses_an_unknown_style_and_leaves_no_undo_step() {
    let mut app = drawing(true, Color::Index(1));
    open_layer_manager(&mut app);
    select_rows(&mut app, &["L1"]);
    let before = undo_steps(&app);
    let _ = app.update(Message::LayerPlotStyleSet(
        "L1".into(),
        "NoSuchStyle".into(),
    ));
    assert!(
        error_text(&app).contains("Unknown plot style."),
        "{}",
        error_text(&app)
    );
    assert_eq!(style_handle(&app, "L1"), Handle::NULL);
    assert_eq!(undo_steps(&app), before);
}

#[test]
fn color_dependent_drawing_shows_the_color_name_and_refuses_edits() {
    let mut app = drawing(false, Color::Index(3));
    open_layer_manager(&mut app);
    assert!(!app.tabs[app.active_tab].layers.plot_style_named);
    assert_eq!(row_style(&app, "L1"), "Color_3");
    select_rows(&mut app, &["L1"]);
    let before = undo_steps(&app);
    let _ = app.update(Message::LayerPlotStyleSet("L1".into(), "T6RED".into()));
    assert!(
        error_text(&app).contains("Color-Dependent (CTB)"),
        "{}",
        error_text(&app)
    );
    assert_eq!(style_handle(&app, "L1"), Handle::NULL);
    assert_eq!(undo_steps(&app), before);
}

#[test]
fn plot_style_column_sorts_by_the_style_name() {
    let mut app = drawing(true, Color::Index(1));
    give_layer_style(&mut app, "L1", "T6RED");
    add_layer(&mut app, "L2", Color::Index(2));
    give_layer_style(&mut app, "L2", "T6BLUE");
    open_layer_manager(&mut app);
    let i = app.active_tab;
    app.tabs[i].layers.sort_by(LayerSortCol::PlotStyle);
    let order: Vec<&str> = app.tabs[i]
        .layers
        .layers
        .iter()
        .map(|row| row.name.as_str())
        .collect();
    assert_eq!(
        order,
        ["0", "L2", "L1"],
        "Normal (layer 0) sorts before T6BLUE, which sorts before T6RED"
    );
}

#[test]
fn named_layer_plot_style_survives_dxf_and_dwg_round_trips() {
    let mut app = drawing(true, Color::Index(1));
    give_layer_style(&mut app, "L1", "T6BLUE");
    let dxf = codec::DxfWriter::new(doc(&app))
        .write_to_vec()
        .expect("write DXF");
    let read = codec::DxfReader::from_reader(std::io::Cursor::new(dxf))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let handle = read.layers.get("L1").expect("L1 survives").plotstyle_handle;
    assert_eq!(style_name_in(&read, handle).as_deref(), Some("T6BLUE"));
    let dwg = codec::DwgWriter::write_to_vec(doc(&app)).expect("write DWG");
    let read = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    let handle = read.layers.get("L1").expect("L1 survives").plotstyle_handle;
    assert_eq!(style_name_in(&read, handle).as_deref(), Some("T6BLUE"));
}
