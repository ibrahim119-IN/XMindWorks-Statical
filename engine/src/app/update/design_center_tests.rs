//! Tests of the Design Center through the app's own messages: double-clicks,
//! drops, copies with their records, undo, Find, and the palette commands.

use super::*;
use crate::app::test_outcome::{succeeds, reply_ok};
use codec::objects::{MultiLeaderStyle, TableStyle};
use codec::tables::{DimStyle, Layer, LineType, TextStyle};
use codec::types::Vector3;

pub(crate) fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tyrex-dc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("scratch folder");
    dir
}

/// Write a DXF drawing built by `build` to `path` (a TYREX-written fixture).
pub(crate) fn write_drawing(path: &Path, build: impl FnOnce(&mut Scene)) {
    let mut scene = Scene::new();
    build(&mut scene);
    let bytes = codec::DxfWriter::new(&scene.document)
        .write_to_vec()
        .expect("write DXF");
    std::fs::write(path, bytes).expect("write fixture");
}

/// Add a layer `name` on linetype `linetype` to `doc`.
pub(crate) fn add_layer(doc: &mut codec::CadDocument, name: &str, linetype: &str) {
    let mut layer = Layer::new(name);
    layer.handle = doc.allocate_handle();
    layer.line_type = linetype.to_string();
    doc.layers.add(layer).expect("layer");
}

/// The content of the fixture drawing: a block, a layer on a linetype, a text
/// style, a dimension style on it, a multileader and a table style, and a layout.
pub(crate) fn add_fixture_content(scene: &mut Scene) {
    {
        let doc = &mut scene.document;
        let mut linetype = LineType::new("DCDASH");
        linetype.handle = doc.allocate_handle();
        doc.line_types.add(linetype).expect("linetype");
        add_layer(doc, "DCWALL", "DCDASH");
        let mut text = TextStyle::new("DCTXT");
        text.handle = doc.allocate_handle();
        let text_handle = text.handle;
        doc.text_styles.add(text).expect("text style");
        let mut dim = DimStyle::new("DCDIM");
        dim.handle = doc.allocate_handle();
        // DXF names a dimension's text style by its handle (group 340).
        dim.dimtxsty = "DCTXT".to_string();
        dim.dimtxsty_handle = text_handle;
        doc.dim_styles.add(dim).expect("dim style");
        let mut mleader = MultiLeaderStyle::standard();
        mleader.name = "DCML".to_string();
        mleader.handle = doc.allocate_handle();
        doc.objects
            .insert(mleader.handle, ObjectType::MultiLeaderStyle(mleader));
        let mut table = TableStyle::new("DCTAB");
        table.handle = doc.allocate_handle();
        doc.objects
            .insert(table.handle, ObjectType::TableStyle(table));
    }
    scene.define_block_raw(
        "DCBLK",
        Vector3::ZERO,
        vec![codec::EntityType::Line(codec::entities::Line::new())],
    );
    scene.create_layout("DCLAY", "", false).expect("layout");
}

pub(crate) fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    app
}

pub(crate) fn messages(app: &OpenCADStudio) -> String {
    app.command_line
        .history
        .iter()
        .map(|e| e.text.as_str())
        .collect::<Vec<_>>()
        .join("\n")
}

fn file_source(path: &Path) -> DcSource {
    DcSource::File(path.to_path_buf())
}

fn item(source: &DcSource, category: Category, name: &str) -> DcItem {
    DcItem {
        source: source.clone(),
        category,
        name: name.to_string(),
    }
}

/// Two clicks on `item`: a double-click.
fn double_click(app: &mut OpenCADStudio, item: &DcItem) {
    for _ in 0..2 {
        let _ = app.update(Message::DesignCenter(DcMsg::Press(item.clone())));
        let _ = app.update(Message::DesignCenter(DcMsg::Release(item.clone())));
    }
}

fn select(app: &mut OpenCADStudio, source: &DcSource, category: Category) {
    let _ = app.update(Message::DesignCenter(DcMsg::Select(
        source.clone(),
        category,
    )));
}

#[test]
fn the_summary_lists_every_category_of_a_drawing() {
    let path = scratch("summary").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let doc = crate::io::load_file(&path).expect("read fixture");
    let s = summarize(&doc, |_| Vec::new());
    assert!(s.blocks.iter().any(|b| b.name == "DCBLK"));
    assert!(s.layers.iter().any(|n| n == "DCWALL"));
    assert!(s.linetypes.iter().any(|n| n == "DCDASH"));
    assert!(s.text_styles.iter().any(|n| n == "DCTXT"));
    assert!(s.dim_styles.iter().any(|n| n == "DCDIM"));
    assert!(s.mleader_styles.iter().any(|n| n == "DCML"));
    assert!(s.table_styles.iter().any(|n| n == "DCTAB"));
    assert!(s.layouts.iter().any(|n| n == "DCLAY"));
    assert!(!s.layouts.iter().any(|n| n.eq_ignore_ascii_case("Model")));
    assert!(!s.blocks.iter().any(|b| b.name.starts_with('*')));
}

#[test]
fn a_double_click_on_a_block_brings_it_in_and_starts_placing_it() {
    let mut app = fresh();
    let path = scratch("dbl-block").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    select(&mut app, &source, Category::Blocks);
    double_click(&mut app, &item(&source, Category::Blocks, "DCBLK"));
    let i = app.active_tab;
    assert!(
        app.tabs[i]
            .scene
            .document
            .block_records
            .get("DCBLK")
            .is_some(),
        "the block definition comes into the drawing"
    );
    assert_eq!(app.block_palette.placing.as_deref(), Some("DCBLK"));
    assert!(
        app.tabs[i].active_cmd.is_some(),
        "the insert waits for a point"
    );
}

#[test]
fn a_block_dropped_in_the_drawing_is_placed_at_the_drop() {
    let mut app = fresh();
    let path = scratch("drop-block").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    select(&mut app, &source, Category::Blocks);
    app.design_center.pressed = Some(item(&source, Category::Blocks, "DCBLK"));
    let _ = app.on_viewport_left_release();
    let i = app.active_tab;
    assert!(
        app.tabs[i].scene.document.entities().any(|e| matches!(
            e,
            codec::EntityType::Insert(ins) if ins.block_name == "DCBLK"
        )),
        "the dropped block is inserted at the drop point"
    );
    assert!(
        app.design_center.pressed.is_none(),
        "the drop ends the press"
    );
}

#[test]
fn a_layer_double_click_copies_it_with_its_linetype_as_one_undo_step() {
    let mut app = fresh();
    let path = scratch("layer").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    select(&mut app, &source, Category::Layers);
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();
    double_click(&mut app, &item(&source, Category::Layers, "DCWALL"));
    let doc = &app.tabs[i].scene.document;
    assert!(doc.layers.contains("DCWALL"));
    assert!(
        doc.line_types.contains("DCDASH"),
        "the layer's linetype comes with it"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before + 1,
        "one undo step"
    );
    let _ = app.update(Message::Undo);
    assert!(
        !app.tabs[i].scene.document.layers.contains("DCWALL"),
        "undo removes the copy"
    );
    assert!(!app.tabs[i].scene.document.line_types.contains("DCDASH"));
}

#[test]
fn a_name_the_drawing_already_has_keeps_its_definition_and_is_reported() {
    let mut app = fresh();
    let i = app.active_tab;
    add_layer(&mut app.tabs[i].scene.document, "DCWALL", "Continuous");
    let path = scratch("dup-layer").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    select(&mut app, &source, Category::Layers);
    let undo_before = app.tabs[i].history.undo_stack.len();
    double_click(&mut app, &item(&source, Category::Layers, "DCWALL"));
    let doc = &app.tabs[i].scene.document;
    assert_eq!(
        doc.layers.get("DCWALL").map(|l| l.line_type.as_str()),
        Some("Continuous")
    );
    assert!(
        !doc.line_types.contains("DCDASH"),
        "a duplicate brings nothing with it"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "no undo step"
    );
    assert!(
        messages(&app).contains("duplicate definitions will be ignored"),
        "the duplicate is reported: {}",
        messages(&app)
    );
}

#[test]
fn dimension_multileader_and_table_styles_come_with_their_text_style() {
    let mut app = fresh();
    let path = scratch("styles").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    let i = app.active_tab;
    select(&mut app, &source, Category::Dimstyles);
    double_click(&mut app, &item(&source, Category::Dimstyles, "DCDIM"));
    assert!(app.tabs[i].scene.document.dim_styles.contains("DCDIM"));
    assert!(
        app.tabs[i].scene.document.text_styles.contains("DCTXT"),
        "the dimension style's text style comes with it"
    );
    select(&mut app, &source, Category::Multileaderstyles);
    double_click(
        &mut app,
        &item(&source, Category::Multileaderstyles, "DCML"),
    );
    assert!(app.style_exists(StyleKind::MLeader, "DCML"));
    select(&mut app, &source, Category::Tablestyles);
    double_click(&mut app, &item(&source, Category::Tablestyles, "DCTAB"));
    assert!(app.style_exists(StyleKind::Table, "DCTAB"));
}

#[test]
fn a_layout_is_copied_once_and_a_second_copy_is_ignored() {
    let mut app = fresh();
    let path = scratch("layout").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let source = file_source(&path);
    let i = app.active_tab;
    select(&mut app, &source, Category::Layouts);
    double_click(&mut app, &item(&source, Category::Layouts, "DCLAY"));
    assert!(app.tabs[i]
        .scene
        .layout_names()
        .iter()
        .any(|n| n == "DCLAY"));
    let count = app.tabs[i].scene.layout_names().len();
    double_click(&mut app, &item(&source, Category::Layouts, "DCLAY"));
    assert_eq!(
        app.tabs[i].scene.layout_names().len(),
        count,
        "the second copy is ignored"
    );
    assert!(messages(&app).contains("duplicate definitions will be ignored"));
}

#[test]
fn find_matches_names_in_a_folder_and_its_sub_folders_but_not_hidden_ones() {
    let root = scratch("find");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    std::fs::create_dir_all(root.join(".hidden")).unwrap();
    write_drawing(&root.join("a.dxf"), add_fixture_content);
    write_drawing(&root.join("sub").join("b.dxf"), |s| {
        add_layer(&mut s.document, "DCWALLB", "Continuous");
    });
    write_drawing(&root.join(".hidden").join("c.dxf"), |s| {
        add_layer(&mut s.document, "DCWALLC", "Continuous");
    });
    let outcome = find_in_folder(&root, "DCWALL*").expect("find");
    assert_eq!(outcome.drawings, 2, "the hidden folder is skipped");
    let names: Vec<&str> = outcome.items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"DCWALL") && names.contains(&"DCWALLB"),
        "{names:?}"
    );
    assert!(!names.contains(&"DCWALLC"));
    assert!(outcome.unreadable.is_empty());
}

/// A folder link (a junction on Windows, a symbolic link elsewhere) to an
/// ancestor, made the way a user profile can have one.
fn make_dir_link(link: &Path, target: &Path) -> bool {
    #[cfg(windows)]
    {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }
    #[cfg(not(windows))]
    {
        std::os::unix::fs::symlink(target, link).is_ok()
    }
}

#[test]
fn find_ends_on_a_folder_link_back_to_an_ancestor_and_counts_each_drawing_once() {
    // UI1-013: a folder link back to an ancestor used to make Find walk forever.
    let root = scratch("find-cycle");
    std::fs::create_dir_all(root.join("sub")).unwrap();
    write_drawing(&root.join("a.dxf"), add_fixture_content);
    let link = root.join("sub").join("back");
    assert!(make_dir_link(&link, &root), "a folder link can be made for the test");
    let outcome = find_in_folder(&root, "DCWALL*").expect("find");
    assert_eq!(outcome.drawings, 1, "the drawing is counted once");
    assert!(outcome.unreadable.is_empty());
    // Remove the link itself before the tree, so the cleanup never follows it.
    let _ = std::fs::remove_dir(&link);
    let _ = std::fs::remove_dir_all(&root);
}

/// UI1-013: a cancel that lands after the first folder stops the walk at the next
/// folder. The first folder's drawing stays in the result; no later folder is read.
#[test]
fn a_find_cancelled_after_the_first_folder_keeps_that_folder_and_reads_no_more() {
    let root = scratch("find-cancel-midway");
    std::fs::create_dir_all(root.join("sub-a")).unwrap();
    std::fs::create_dir_all(root.join("sub-b")).unwrap();
    write_drawing(&root.join("top.dxf"), add_fixture_content);
    write_drawing(&root.join("sub-a").join("a.dxf"), |s| {
        add_layer(&mut s.document, "DCWALLA", "Continuous");
    });
    write_drawing(&root.join("sub-b").join("b.dxf"), |s| {
        add_layer(&mut s.document, "DCWALLB", "Continuous");
    });
    let cancel = AtomicBool::new(false);
    let outcome = find_in_folder_until(&root, "DCWALL*", &cancel, || {
        cancel.store(true, Ordering::Relaxed)
    })
    .expect("find");
    assert!(outcome.cancelled, "the walk reports that it stopped early");
    assert_eq!(
        outcome.drawings, 1,
        "only the root folder's drawing was read"
    );
    let names: Vec<&str> = outcome.items.iter().map(|i| i.name.as_str()).collect();
    assert!(
        names.contains(&"DCWALL"),
        "the first folder's match stays: {names:?}"
    );
    assert!(
        !names
            .iter()
            .any(|n| n.starts_with("DCWALLA") || n.starts_with("DCWALLB")),
        "no match from a later folder: {names:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn a_find_cancelled_before_it_starts_reads_nothing() {
    let root = scratch("find-cancel-first");
    write_drawing(&root.join("a.dxf"), add_fixture_content);
    let cancel = AtomicBool::new(true);
    let outcome = find_in_folder_until(&root, "DCWALL*", &cancel, || {}).expect("find");
    assert!(outcome.cancelled);
    assert_eq!(outcome.drawings, 0);
    assert!(outcome.items.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// UI1-013: Cancel on a running Find tells the walk to stop; its result keeps what
/// it found, and the searching state clears when the result arrives.
#[test]
fn cancel_on_a_running_find_keeps_what_it_found_and_clears_the_searching_state() {
    let mut app = fresh();
    let cancel = Arc::new(AtomicBool::new(false));
    app.design_center.searching = true;
    app.design_center.search_cancel = Some(Arc::clone(&cancel));
    let _ = app.update(Message::DesignCenter(DcMsg::CancelFind));
    assert!(cancel.load(Ordering::Relaxed), "the walk is told to stop");
    assert!(
        app.design_center.searching,
        "the walk is still running until it reports"
    );

    let source = file_source(Path::new("a.dxf"));
    let partial = FindOutcome {
        items: vec![item(&source, Category::Layers, "DCWALL")],
        drawings: 1,
        unreadable: Vec::new(),
        cancelled: true,
    };
    let _ = app.update(Message::DesignCenter(DcMsg::FindFinished(Ok(partial))));
    assert!(
        !app.design_center.searching,
        "the searching indicator clears"
    );
    assert!(app.design_center.search_cancel.is_none());
    assert_eq!(
        app.design_center.found.as_ref().map(Vec::len),
        Some(1),
        "the match found before the cancel stays"
    );
    assert!(
        messages(&app).contains("Find cancelled"),
        "{}",
        messages(&app)
    );
}

/// UI1-013: Escape with a Find running stops the walk, and the Find keeps its place
/// until its result arrives.
#[test]
fn escape_cancels_a_running_find() {
    let mut app = fresh();
    let cancel = Arc::new(AtomicBool::new(false));
    app.design_center.searching = true;
    app.design_center.search_cancel = Some(Arc::clone(&cancel));
    let _ = app.update(Message::CommandEscape);
    assert!(
        cancel.load(Ordering::Relaxed),
        "Escape tells the walk to stop"
    );
    assert!(
        app.design_center.searching,
        "the walk reports before the indicator clears"
    );
}

#[test]
fn an_open_drawing_lists_the_content_of_the_live_drawing() {
    let mut app = fresh();
    let i = app.active_tab;
    let id = app.tabs[i].id;
    add_layer(&mut app.tabs[i].scene.document, "DCLIVE", "Continuous");
    let source = DcSource::Open(id);
    select(&mut app, &source, Category::Layers);
    let summary = app
        .design_center
        .summary(&source)
        .expect("summary of the open drawing");
    assert!(summary.layers.iter().any(|n| n == "DCLIVE"));
    assert!(app.design_center.open.iter().any(|o| o.id == id));
}

#[test]
fn a_folder_added_to_the_tree_lists_its_drawings_and_is_remembered() {
    let mut app = fresh();
    let root = scratch("roots");
    write_drawing(&root.join("a.dxf"), add_fixture_content);
    app.dc_add_root(root.clone());
    assert!(app.design_center.roots.contains(&root));
    let entries = app
        .design_center
        .folder_entries
        .get(&root)
        .expect("entries");
    assert!(entries
        .iter()
        .any(|e| !e.folder && e.path.ends_with("a.dxf")));
}

#[test]
fn adcenter_opens_and_closes_the_palette_and_ctrl_2_toggles_it() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.run_command_line("ADCENTER"));
    assert!(app.show_design_center);
    assert_eq!(
        app.dock_expanded,
        Some(crate::ui::dock::PanelId::DesignCenter)
    );
    assert!(app
        .dock
        .location(crate::ui::dock::PanelId::DesignCenter)
        .is_some());
    succeeds(&mut app, |a| a.run_command_line("ADCENTERCLOSE"));
    assert!(!app.show_design_center);
    let _ = app.run_action("ADCENTERTOGGLE");
    assert!(app.show_design_center);
    let _ = app.run_action("ADCENTERTOGGLE");
    assert!(!app.show_design_center);
}

#[test]
fn the_palette_views_build_with_and_without_content() {
    use crate::ui::window::{design_center, tool_palettes};
    let mut app = fresh();
    let path = scratch("views").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let _ = design_center::view(&app.design_center, 300.0, false);
    let source = file_source(&path);
    select(&mut app, &source, Category::Blocks);
    app.design_center.found = Some(vec![item(&source, Category::Layers, "DCWALL")]);
    let _ = design_center::view(&app.design_center, 300.0, false);
    app.design_center.found = None;
    app.design_center.tab = design_center::DcTab::History;
    let _ = design_center::view(&app.design_center, 300.0, false);
    let _ = tool_palettes::view(&app.tool_palettes, 260.0, false);
}
