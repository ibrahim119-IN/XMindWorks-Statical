//! Recovery copies left by an earlier session: offered when a drawing opens,
//! and the four answers the user can give.

use super::{Message, ModalKind, OpenCADStudio};
use crate::io::autosave::{drawing_copy_path, session_tag};
use codec::entities::{EntityType, Line};
use codec::types::{DxfVersion, Vector3};
use codec::CadDocument;
use std::path::{Path, PathBuf};

fn scratch_dir(test: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocs_recovery_{test}_{}_{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn drawing_with_one_line() -> CadDocument {
    let mut doc = CadDocument::new();
    doc.version = DxfVersion::AC1032;
    doc.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::new(5.0, 0.0, 0.0),
    )))
    .expect("line");
    doc
}

fn write_drawing(doc: &CadDocument, path: &Path) {
    let bytes = codec::DwgWriter::write_to_vec(doc).expect("encode drawing");
    std::fs::write(path, bytes).expect("write drawing");
}

/// A drawing on disk with a recovery copy written after it, so the copy is newer.
fn drawing_with_newer_copy(test: &str) -> (PathBuf, PathBuf) {
    let dir = scratch_dir(test);
    let drawing = dir.join("plan.dwg");
    write_drawing(&CadDocument::new(), &drawing);
    std::thread::sleep(std::time::Duration::from_millis(30));
    let copy = drawing_copy_path(&drawing);
    write_drawing(&drawing_with_one_line(), &copy);
    (drawing, copy)
}

/// Open `drawing` through the real open path: the open starts, then the loaded
/// document arrives and is installed by `on_file_opened`.
fn open_through_owner(app: &mut OpenCADStudio, drawing: &Path, doc: CadDocument) {
    let _ = app.update(Message::OpenExternal(drawing.to_path_buf()));
    let open_id = app.opening.as_ref().expect("the open started").id;
    let caches = crate::scene::build_derived_caches_with_progress(&doc, &|_| {}, None);
    let name = drawing
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let _ = app.update(Message::FileOpened(
        open_id,
        Ok((name, drawing.to_path_buf(), doc, caches)),
    ));
}

fn tab_of(app: &OpenCADStudio, drawing: &Path) -> Option<usize> {
    app.tabs
        .iter()
        .position(|tab| tab.current_path.as_deref() == Some(drawing))
}

#[test]
fn a_newer_recovery_copy_is_offered_when_its_drawing_opens() {
    let (drawing, copy) = drawing_with_newer_copy("offered");
    let mut app = OpenCADStudio::new_for_test();

    open_through_owner(&mut app, &drawing, CadDocument::new());

    assert_eq!(app.active_modal, Some(ModalKind::AutosaveRecovery));
    assert_eq!(app.autosave_offers.len(), 1, "one copy is offered");
    assert_eq!(app.autosave_offers[0].autosave, copy);
    assert_eq!(app.autosave_offers[0].drawing.as_deref(), Some(drawing.as_path()));
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

#[test]
fn an_older_recovery_copy_is_not_offered() {
    let dir = scratch_dir("older");
    let drawing = dir.join("plan.dwg");
    write_drawing(&CadDocument::new(), &drawing_copy_path(&drawing));
    std::thread::sleep(std::time::Duration::from_millis(30));
    write_drawing(&drawing_with_one_line(), &drawing);
    let mut app = OpenCADStudio::new_for_test();

    open_through_owner(&mut app, &drawing, drawing_with_one_line());

    assert_eq!(app.active_modal, None);
    assert!(app.autosave_offers.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Opening the recovered copy puts its content in the drawing's tab as unsaved
/// changes. The copy stays on disk until the drawing is saved.
#[test]
fn opening_the_recovered_copy_makes_it_unsaved_changes_of_the_drawing() {
    let (drawing, copy) = drawing_with_newer_copy("recover");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());

    let _ = app.update(Message::AutosaveRecoveryOpen);

    let i = tab_of(&app, &drawing).expect("the drawing has a tab");
    assert!(app.tabs[i].dirty, "recovered content is unsaved");
    assert_eq!(
        app.tabs[i].scene.document.entities().count(),
        1,
        "the copy's line is in the drawing"
    );
    assert!(copy.exists(), "the copy stays until the drawing is saved");
    assert_eq!(app.active_modal, None);
    assert!(app.autosave_offers.is_empty());
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

#[test]
fn discarding_the_copy_deletes_it() {
    let (drawing, copy) = drawing_with_newer_copy("discard");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());

    let _ = app.update(Message::AutosaveRecoveryDiscard);

    assert!(!copy.exists(), "discard removes the copy");
    assert_eq!(app.active_modal, None);
    assert!(app.autosave_offers.is_empty());
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// Declining leaves the copy and does not offer it again this session.
#[test]
fn a_declined_copy_is_not_offered_again_this_session() {
    let (drawing, copy) = drawing_with_newer_copy("declined");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());

    let _ = app.update(Message::AutosaveRecoveryLater);
    assert!(copy.exists(), "later keeps the copy");
    // Close the drawing's tab, so the same drawing opens again.
    let i = tab_of(&app, &drawing).expect("the drawing has a tab");
    app.tabs[i].current_path = None;

    open_through_owner(&mut app, &drawing, CadDocument::new());
    assert!(app.autosave_offers.is_empty(), "a declined copy is not offered again");
    assert_eq!(app.active_modal, None);
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// An untitled tab's copy carries this session's tag, so two sessions never
/// share a copy name.
#[test]
fn an_untitled_copy_name_carries_this_session() {
    let app = OpenCADStudio::new_for_test();
    let copy = app.autosave_target(app.active_tab);
    let name = copy.file_name().unwrap().to_string_lossy().into_owned();
    assert!(name.starts_with("OpenCADStudio_"), "{name}");
    assert!(
        name.contains(session_tag()),
        "the copy name lacks the session tag: {name}"
    );
}

/// An R12 drawing has no DWG writer. Its recovery copy is still written, in
/// the current DWG format (AutoCAD's .sv$ copy is a DWG), and reads back as one.
#[test]
fn an_r12_drawing_autosaves_a_dwg_copy_in_the_current_format() {
    let dir = scratch_dir("r12-autosave");
    let drawing = dir.join("old.dwg");
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.version = DxfVersion::AC1009;
    app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::new(5.0, 0.0, 0.0),
    )));
    app.tabs[i].current_path = Some(drawing.clone());
    app.tabs[i].dirty = true;

    let task = app.update(Message::AutoSave);
    app.drive_headless_task(task).unwrap();

    let copy = drawing_copy_path(&drawing);
    let bytes = std::fs::read(&copy).expect("an R12 drawing got no recovery copy");
    let read = codec::DwgReader::from_stream(std::io::Cursor::new(bytes))
        .read()
        .expect("the recovery copy reads back as a DWG");
    assert_eq!(read.version, DxfVersion::AC1032);
    assert_eq!(read.entities().count(), 1, "the copy keeps the line");
    let log = app.command_line.history_plain_text();
    assert!(!log.contains("Save failed"), "{log}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A contained panic cancels the running command, copies the dirty drawing to its
/// recovery file, and names the crash report on the command line. The drawing
/// itself is not written. Tests call the containment directly: a test build lets
/// a panic reach the test instead of containing it.
#[test]
fn a_contained_panic_cancels_the_command_saves_a_recovery_copy_and_names_the_report() {
    let dir = scratch_dir("panic-recovery");
    let drawing = dir.join("plan.dwg");
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::new(5.0, 0.0, 0.0),
    )));
    app.tabs[i].current_path = Some(drawing.clone());
    app.tabs[i].dirty = true;
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[i].active_cmd.is_some(), "setup: a command is running");

    let task = app.recover_from_panic("crash-20261014-1.log".to_string());
    app.drive_headless_task(task).unwrap();

    assert!(app.tabs[i].active_cmd.is_none(), "the running command is cancelled");
    assert!(
        drawing_copy_path(&drawing).exists(),
        "a recovery copy is written beside the drawing"
    );
    assert!(!drawing.exists(), "the drawing itself is not written");
    let log = app.command_line.history_plain_text();
    assert!(log.contains("Internal error"), "{log}");
    assert!(log.contains("Crash report: crash-20261014-1.log"), "{log}");
    let _ = std::fs::remove_dir_all(dir);
}

/// An autosave that cannot be written is noted once on the command line, not at
/// every interval; a successful autosave ends that run, so a later failure is
/// noted again.
#[test]
fn a_failed_autosave_is_noted_once_until_an_autosave_succeeds() {
    let dir = scratch_dir("autosave-fails");
    // The drawing's folder is missing, so its recovery copy cannot be written.
    let folder = dir.join("missing");
    let drawing = folder.join("plan.dwg");
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].current_path = Some(drawing);

    for _ in 0..3 {
        app.tabs[i].dirty = true;
        let task = app.update(Message::AutoSave);
        app.drive_headless_task(task).unwrap();
    }
    let log = app.command_line.history_plain_text();
    assert_eq!(log.matches("Autosave failed").count(), 1, "{log}");

    std::fs::create_dir_all(&folder).unwrap();
    app.tabs[i].dirty = true;
    let task = app.update(Message::AutoSave);
    app.drive_headless_task(task).unwrap();
    assert!(drawing_copy_path(&folder.join("plan.dwg")).exists());

    std::fs::remove_dir_all(&folder).unwrap();
    app.tabs[i].dirty = true;
    let task = app.update(Message::AutoSave);
    app.drive_headless_task(task).unwrap();
    let log = app.command_line.history_plain_text();
    assert_eq!(log.matches("Autosave failed").count(), 2, "{log}");
    let _ = std::fs::remove_dir_all(dir);
}

/// A drawing that also needs missing fonts is offered its recovery copy only
/// after the Missing SHX Files dialog closes.
#[test]
fn the_recovery_offer_appears_after_the_missing_fonts_dialog_closes() {
    let (drawing, copy) = drawing_with_newer_copy("fonts-first");
    let mut doc = drawing_with_one_line();
    let mut style = codec::TextStyle::new("GFSTYLE");
    style.font_file = "gf_txt.shx".into();
    let _ = doc.text_styles.add(style);
    let mut app = OpenCADStudio::new_for_test();

    open_through_owner(&mut app, &drawing, doc);

    assert_eq!(app.active_modal, Some(ModalKind::MissingFonts));
    assert_eq!(app.autosave_offers.len(), 1, "the offer waits behind the dialog");
    let _ = app.update(Message::MissingFontsDismiss);
    assert_eq!(
        app.active_modal,
        Some(ModalKind::AutosaveRecovery),
        "the offer appears once the fonts dialog closes"
    );
    assert_eq!(app.autosave_offers[0].autosave, copy);
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// Bare SAVETIME asks in AutoCAD's system-variable form, with the current value.
#[test]
fn bare_savetime_asks_for_the_value_as_a_system_variable_does() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app.savetime_min = 7;

    let task = app.dispatch_command("SAVETIME");
    app.drive_headless_task(task).unwrap();

    let log = app.command_line.history_plain_text();
    assert!(log.contains("Enter new value for SAVETIME <7>:"), "{log}");
    assert!(!log.contains("autosave interval"), "{log}");
    let _ = app.update(Message::CommandEscape);
}

/// Quitting while an offer is unanswered keeps its copy: the user has not seen
/// the content yet.
#[test]
fn quitting_with_an_unanswered_offer_keeps_its_copy() {
    let (drawing, copy) = drawing_with_newer_copy("exit-offered");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());
    assert_eq!(app.autosave_offers.len(), 1);

    let _ = app.exit_app();

    assert!(copy.exists(), "an offer that was never answered keeps the copy");
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// Quitting after Later keeps the copy too, as the dialog promised.
#[test]
fn quitting_after_later_keeps_the_declined_copy() {
    let (drawing, copy) = drawing_with_newer_copy("exit-later");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());
    let _ = app.update(Message::AutosaveRecoveryLater);

    let _ = app.exit_app();

    assert!(copy.exists(), "Later keeps the copy through quitting");
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// Saving the drawing while its copy is still waiting in the offer queue must
/// not delete the copy: the user has not seen what it holds.
#[test]
fn saving_the_drawing_keeps_a_copy_the_user_has_not_been_offered() {
    let (drawing, copy) = drawing_with_newer_copy("save-unoffered");
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());
    assert_eq!(app.autosave_offers.len(), 1);

    // The synchronous save (the automation and control save) is the owner of
    // the save-time copy removal.
    let p = drawing.to_string_lossy().replace('\\', "\\\\");
    let saved = app.automation_op(&format!(r#"{{"op":"save","path":"{p}"}}"#));
    assert_eq!(saved["ok"], true, "{saved}");

    assert!(copy.exists(), "a save does not delete an offer still waiting");
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// A read-only session never writes a recovery copy beside a drawing.
#[test]
fn a_read_only_session_writes_no_recovery_copy() {
    let dir = scratch_dir("read-only-autosave");
    let drawing = dir.join("plan.dwg");
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.read_only = true;
    app.tabs[i].current_path = Some(drawing.clone());
    app.tabs[i].dirty = true;

    let task = app.update(Message::AutoSave);
    app.drive_headless_task(task).unwrap();

    assert!(!drawing_copy_path(&drawing).exists(), "no copy beside the drawing");
    let _ = std::fs::remove_dir_all(dir);
}

/// A recovery copy is not a drawing: saving it asks for a new file and leaves
/// the copy as it was.
#[test]
fn saving_an_opened_recovery_copy_does_not_write_into_it() {
    let (drawing, copy) = drawing_with_newer_copy("save-copy");
    let before = std::fs::read(&copy).unwrap();
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &copy, drawing_with_one_line());
    let i = app.active_tab;
    assert!(app.tabs[i].current_path.is_none(), "the copy is not the tab's drawing");
    assert!(app.tabs[i].recovery_save_as_required);

    let _ = app.update(Message::SaveFile);

    assert_eq!(std::fs::read(&copy).unwrap(), before, "the copy was not written");
    let _ = std::fs::remove_dir_all(drawing.parent().unwrap());
}

/// Reload from Disk on a drawing with unsaved edits keeps those edits in the
/// recovery copy before the tab is replaced, and offers them back.
#[test]
fn reload_from_disk_keeps_the_unsaved_edits_in_the_recovery_copy() {
    let dir = scratch_dir("reload-dirty");
    let drawing = dir.join("plan.dwg");
    write_drawing(&CadDocument::new(), &drawing);
    std::thread::sleep(std::time::Duration::from_millis(30));
    let mut app = OpenCADStudio::new_for_test();
    open_through_owner(&mut app, &drawing, CadDocument::new());
    let i = tab_of(&app, &drawing).expect("the drawing has a tab");
    app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::new(5.0, 0.0, 0.0),
    )));
    app.tabs[i].dirty = true;
    let tab_id = app.tabs[i].id;
    // The drawing changed on disk after it was opened. Another program writes
    // it, so this session's edit lease (which refuses writes) is released first.
    app.tabs[i].edit_lease = None;
    std::thread::sleep(std::time::Duration::from_millis(30));
    write_drawing(&CadDocument::new(), &drawing);
    app.pending_external_change = Some(crate::app::PendingExternalChange {
        tab_id,
        path: drawing.clone(),
        version: DxfVersion::AC1032,
        purpose: crate::app::SavePurpose::Manual,
        continuation: crate::app::SaveContinuation::None,
        set_current_path: true,
    });
    app.active_modal = Some(ModalKind::ExternalChange);

    let task = app.update(Message::ExternalChangeReload);
    app.drive_headless_task(task).unwrap();

    let copy = drawing_copy_path(&drawing);
    let bytes = std::fs::read(&copy).expect("the unsaved edits were kept in the copy");
    let kept = codec::DwgReader::from_stream(std::io::Cursor::new(bytes))
        .read()
        .expect("the kept copy reads back");
    assert_eq!(kept.entities().count(), 1, "the local line is in the copy");
    assert_eq!(app.autosave_offers.len(), 1, "the kept edits are offered back");
    assert_eq!(app.autosave_offers[0].autosave, copy);
    let _ = std::fs::remove_dir_all(dir);
}
