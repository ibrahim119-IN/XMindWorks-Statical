//! REFEDIT on an attached DWG xref: REFCLOSE Save writes the working set into the
//! xref's file in xref coordinates and reloads the xref; Discard writes nothing; a
//! read-only file refuses Save and keeps the session; undo does not pass a save.

use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Circle, Insert, Line};
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;
use std::path::{Path, PathBuf};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    let _ = app.automation_op(r#"{"op":"new"}"#);
    app
}

fn scratch_dir(name: &str) -> PathBuf {
    let dir =
        std::env::temp_dir().join(format!("tyrex-refedit-xref-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("the scratch directory is created");
    dir
}

/// Writes `xsrc.dwg`, holding one circle at the origin of its own coordinates.
fn write_xref_file(dir: &Path) -> PathBuf {
    let mut source = CadDocument::new();
    source
        .add_entity(EntityType::Circle(Circle::new()))
        .expect("the circle is added");
    let path = dir.join("xsrc.dwg");
    crate::io::save_as_version(&source, &path, codec::DxfVersion::AC1032)
        .expect("the xref file is written");
    path
}

/// A host drawing at `dir/host.dwg` with `file` attached as `xsrc` at (20,0), loaded the
/// way the XREF load loads it. Returns the host and the INSERT that references `xsrc`.
fn host_with_xref(dir: &Path, file: &Path) -> (OpenCADStudio, Handle) {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].current_path = Some(dir.join("host.dwg"));
    let block = app.tabs[i].scene.document.allocate_handle();
    let mut record = codec::tables::BlockRecord::new("xsrc");
    record.flags.is_xref = true;
    record.xref_path = file.to_string_lossy().into_owned();
    record.handle = block;
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(record)
        .expect("the xref is attached");
    let insert = app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "xsrc",
        Vector3::new(20.0, 0.0, 0.0),
    )));
    let _ = crate::io::xref::resolve_xrefs(&mut app.tabs[i].scene.document, dir);
    let entries = crate::io::xref::collect_entries_with_prev(
        &app.tabs[i].scene.document,
        dir,
        app.tabs[i].xref_unloaded.as_set(),
        &app.tabs[i].xref_stat_cache.0,
    );
    for entry in entries {
        if let Some(modified) = entry.modified {
            app.tabs[i].xref_stat_cache.insert(entry.key, modified);
        }
    }
    (app, insert)
}

/// REFEDIT on the reference: the xref's whole content in the working set.
fn open_xref_session(app: &mut OpenCADStudio, insert: Handle) {
    let _ = app.run_command_line("REFEDIT");
    let _ = app.feed_command(StepInput::EntityPick(insert, DVec3::new(25.0, 0.0, 0.0)));
    let _ = app.feed_active_cmd("OK");
    let _ = app.feed_active_cmd("A");
    let _ = app.feed_active_cmd("N");
}

/// Draws the line 20,0 to 30,10 in host coordinates, inside the session.
fn draw_line_in_session(app: &mut OpenCADStudio) {
    let i = app.active_tab;
    let _ = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(20.0, 0.0, 0.0),
            Vector3::new(30.0, 10.0, 0.0),
        )));
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// The objects in the model space of `document`, read back from the file.
fn model_space_objects(document: &CadDocument) -> Vec<EntityType> {
    let space = document.header.model_space_block_handle;
    document
        .entities()
        .filter(|entity| entity.common().owner_handle == space)
        .cloned()
        .collect()
}

fn is_line_from_to(entity: &EntityType, from: (f64, f64), to: (f64, f64)) -> bool {
    match entity {
        EntityType::Line(line) => {
            (line.start.x - from.0).abs() < 1e-9
                && (line.start.y - from.1).abs() < 1e-9
                && (line.end.x - to.0).abs() < 1e-9
                && (line.end.y - to.1).abs() < 1e-9
        }
        _ => false,
    }
}

#[test]
fn save_writes_the_line_into_the_xref_file_at_xref_coordinates_and_the_host_reloads_it() {
    let dir = scratch_dir("save");
    let file = write_xref_file(&dir);
    let (mut app, insert) = host_with_xref(&dir, &file);
    let i = app.active_tab;
    open_xref_session(&mut app, insert);
    draw_line_in_session(&mut app);

    let _ = app.run_command_line("REFCLOSE");
    let _ = app.feed_active_cmd("S");

    assert!(app.tabs[i].refedit_session.is_none(), "the session ends");
    let text = messages(&app);
    for expected in [
        "Regenerating model.",
        "1 object added to xsrc",
        "1 xref instance updated",
        "xsrc redefined and reloaded.",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in {text}");
    }

    let saved = crate::io::load_file(&file).expect("the xref file reads back");
    let objects = model_space_objects(&saved);
    assert_eq!(objects.len(), 2, "the circle and the line are in the file");
    assert!(
        objects
            .iter()
            .any(|entity| is_line_from_to(entity, (0.0, 0.0), (10.0, 10.0))),
        "the line is at xref coordinates (0,0) to (10,10)"
    );

    let block = app.tabs[i]
        .scene
        .document
        .block_records
        .get("xsrc")
        .expect("the xref block is still there");
    let reloaded = app.tabs[i]
        .scene
        .document
        .entities()
        .filter(|entity| entity.common().owner_handle == block.handle)
        .count();
    assert_eq!(reloaded, 2, "the host reloads the xref with both objects");
}

#[test]
fn discard_leaves_the_xref_file_byte_identical() {
    let dir = scratch_dir("discard");
    let file = write_xref_file(&dir);
    let before = std::fs::read(&file).expect("the file reads");
    let (mut app, insert) = host_with_xref(&dir, &file);
    let i = app.active_tab;
    open_xref_session(&mut app, insert);
    draw_line_in_session(&mut app);

    let _ = app.run_command_line("REFCLOSE");
    let _ = app.feed_active_cmd("D");

    assert!(app.tabs[i].refedit_session.is_none(), "the session ends");
    assert_eq!(
        std::fs::read(&file).expect("the file reads"),
        before,
        "discard writes nothing"
    );
}

#[test]
fn a_read_only_xref_file_refuses_save_and_keeps_the_session_open() {
    let dir = scratch_dir("readonly");
    let file = write_xref_file(&dir);
    let before = std::fs::read(&file).expect("the file reads");
    let (mut app, insert) = host_with_xref(&dir, &file);
    let i = app.active_tab;
    open_xref_session(&mut app, insert);
    draw_line_in_session(&mut app);
    let mut permissions = std::fs::metadata(&file)
        .expect("the file exists")
        .permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&file, permissions.clone()).expect("the file is made read-only");

    let _ = app.run_command_line("REFCLOSE");
    let _ = app.feed_active_cmd("S");

    assert!(
        app.tabs[i].refedit_session.is_some(),
        "a refused save keeps the session open"
    );
    assert!(
        messages(&app).contains("xsrc.dwg is read-only"),
        "{}",
        messages(&app)
    );
    assert_eq!(std::fs::read(&file).expect("the file reads"), before);

    permissions.set_readonly(false);
    let _ = std::fs::set_permissions(&file, permissions);
}

#[test]
fn undo_does_not_go_back_past_a_save_that_wrote_the_xref_file() {
    let dir = scratch_dir("undo");
    let file = write_xref_file(&dir);
    let (mut app, insert) = host_with_xref(&dir, &file);
    let i = app.active_tab;
    app.push_undo_snapshot(i, "EARLIER");
    open_xref_session(&mut app, insert);
    draw_line_in_session(&mut app);
    let _ = app.run_command_line("REFCLOSE");
    let _ = app.feed_active_cmd("S");
    assert!(app.tabs[i].history.xref_floor > 0, "the save is a floor");

    app.undo_active_tab();

    assert!(
        messages(&app).contains("Undo stops at the REFEDIT Save"),
        "{}",
        messages(&app)
    );
    let saved = crate::io::load_file(&file).expect("the xref file reads back");
    assert_eq!(
        model_space_objects(&saved).len(),
        2,
        "the file keeps the save: undo cannot restore it"
    );
    let block = app.tabs[i]
        .scene
        .document
        .block_records
        .get("xsrc")
        .expect("the xref block is still there");
    let reloaded = app.tabs[i]
        .scene
        .document
        .entities()
        .filter(|entity| entity.common().owner_handle == block.handle)
        .count();
    assert_eq!(reloaded, 2, "the host still shows the saved xref");
}
