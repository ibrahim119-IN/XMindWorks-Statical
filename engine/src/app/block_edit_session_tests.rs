//! T6-D3 item 1: BSAVE and BCLOSE on an open block editor, through the command
//! dispatcher. BSAVE keeps the editor open and makes the current definition the
//! state Discard returns to. BCLOSE leaves the editor only when nothing is
//! unsaved; otherwise it refuses and the edits stay in the editor.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::OpenCADStudio;
use codec::entities::{AttributeDefinition, Insert, Line};
use codec::tables::BlockRecord;
use codec::types::Vector3;
use codec::{EntityType, Handle};

const BLOCK: &str = "T6D3_SESSION";

/// A block of two lines and one reference to it in model space.
fn fixture() -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let definition = app.tabs[i].scene.document.allocate_handle();
    let mut record = BlockRecord::new(BLOCK);
    record.handle = definition;
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(record)
        .unwrap();
    for from in [0.0, 10.0] {
        add_member(&mut app, definition, from);
    }
    let insert = Insert::new(BLOCK, Vector3::new(100.0, 0.0, 0.0));
    let insert = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Insert(insert))
        .unwrap();
    (app, insert)
}

/// An edit made inside the open block editor: a new member of the definition.
fn add_member(app: &mut OpenCADStudio, definition: Handle, from: f64) {
    let i = app.active_tab;
    let mut line = Line::new();
    line.start = Vector3::new(from, 0.0, 0.0);
    line.end = Vector3::new(from + 1.0, 0.0, 0.0);
    line.common.owner_handle = definition;
    app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Line(line))
        .unwrap();
}

fn members(app: &OpenCADStudio) -> usize {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .block_records
        .get(BLOCK)
        .expect("the block is defined")
        .entity_handles
        .len()
}

fn definition(app: &OpenCADStudio) -> Handle {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .block_records
        .get(BLOCK)
        .expect("the block is defined")
        .handle
}

fn editor_open(app: &OpenCADStudio) -> bool {
    let i = app.active_tab;
    app.tabs[i].active_block_edit.is_some() && !app.tabs[i].block_edits.is_empty()
}

fn begin(app: &mut OpenCADStudio, insert: Handle) {
    succeeds(app, |a| a.dispatch_command(&format!("BEDIT_BEGIN:{}", insert.value())));
    assert!(editor_open(app), "BEDIT opens the block editor");
}

/// BEDIT on a block whose editor is already open shows that editor. The switch is
/// the task BEDIT returns: a task that is dropped leaves the other editor showing.
#[test]
fn bedit_on_a_block_with_an_open_editor_switches_to_that_editor() {
    let (mut app, first) = fixture();
    begin(&mut app, first);
    let i = app.active_tab;
    // A second block, opened last, so its editor is the one showing.
    let other = app.tabs[i].scene.document.allocate_handle();
    let mut record = BlockRecord::new("T6D3_OTHER");
    record.handle = other;
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(record)
        .unwrap();
    add_member(&mut app, other, 0.0);
    let second = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Insert(Insert::new(
            "T6D3_OTHER",
            Vector3::new(200.0, 0.0, 0.0),
        )))
        .unwrap();
    begin(&mut app, second);
    let showing = |app: &OpenCADStudio| {
        let i = app.active_tab;
        app.tabs[i]
            .active_block_edit
            .map(|k| app.tabs[i].block_edits[k].block_name.clone())
    };
    assert_eq!(showing(&app).as_deref(), Some("T6D3_OTHER"));

    app.tabs[i].scene.select_entities(&[first]);
    let task = app.run_command_line("BEDIT");
    app.drive_headless_task(task)
        .expect("the switch to the open editor runs headless");
    assert_eq!(
        showing(&app).as_deref(),
        Some(BLOCK),
        "BEDIT on a block with an open editor shows that editor"
    );
}

#[test]
fn bsave_keeps_the_editor_open_and_discard_returns_to_the_saved_state() {
    let (mut app, insert) = fixture();
    begin(&mut app, insert);
    let block = definition(&app);
    add_member(&mut app, block, 20.0);
    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    assert!(editor_open(&app), "BSAVE keeps the block editor open");
    assert_eq!(members(&app), 3);

    add_member(&mut app, block, 30.0);
    assert_eq!(members(&app), 4);
    succeeds(&mut app, |a| a.dispatch_command("BEDIT_DISCARD"));
    assert!(!editor_open(&app));
    assert_eq!(
        members(&app),
        3,
        "Discard returns to the state BSAVE kept, not to the state on entry"
    );
}

#[test]
fn bclose_with_unsaved_edits_keeps_the_editor_until_a_choice_is_made() {
    let (mut app, insert) = fixture();
    begin(&mut app, insert);
    let block = definition(&app);
    add_member(&mut app, block, 20.0);

    succeeds(&mut app, |a| a.dispatch_command("BCLOSE"));
    assert!(
        editor_open(&app),
        "BCLOSE with unsaved edits leaves the editor open"
    );
    assert_eq!(members(&app), 3, "the unsaved edit stays in the block");

    succeeds(&mut app, |a| a.dispatch_command("BSAVE"));
    succeeds(&mut app, |a| a.dispatch_command("BCLOSE"));
    assert!(!editor_open(&app), "a saved editor closes");
    assert_eq!(members(&app), 3);
}

#[test]
fn bclose_of_an_untouched_editor_closes_it_and_keeps_the_block() {
    let (mut app, insert) = fixture();
    begin(&mut app, insert);
    succeeds(&mut app, |a| a.dispatch_command("BCLOSE"));
    assert!(!editor_open(&app));
    assert_eq!(members(&app), 2);
}

#[test]
fn bsave_and_bclose_without_an_open_editor_change_nothing() {
    let (mut app, _insert) = fixture();
    refused(&mut app, "BSAVE: no block editor is open.", |a| a.dispatch_command("BSAVE"));
    refused(&mut app, "BCLOSE: no block editor is open.", |a| a.dispatch_command("BCLOSE"));
    assert!(!editor_open(&app));
    assert_eq!(members(&app), 2);
}

/// BCLOSE with unsaved edits opens the save choice; each choice has its own path.
fn bclose_with_one_unsaved_edit() -> (OpenCADStudio, Handle) {
    let (mut app, insert) = fixture();
    begin(&mut app, insert);
    let block = definition(&app);
    add_member(&mut app, block, 20.0);
    succeeds(&mut app, |a| a.dispatch_command("BCLOSE"));
    (app, insert)
}

#[test]
fn the_save_choice_opens_for_unsaved_edits_and_save_closes_with_the_edits() {
    let (mut app, _insert) = bclose_with_one_unsaved_edit();
    assert_eq!(
        app.active_modal,
        Some(crate::app::ModalKind::BlockEditClose),
        "BCLOSE asks Save, Discard or Cancel"
    );
    assert!(editor_open(&app));
    let _ = app.update(crate::app::Message::BlockEditCloseSave);
    assert_eq!(app.active_modal, None, "the choice closes the dialog");
    assert!(
        !editor_open(&app),
        "Save the changes closes the Block Editor"
    );
    assert_eq!(members(&app), 3, "the edit is kept");
}

#[test]
fn the_discard_choice_closes_the_editor_and_restores_the_saved_state() {
    let (mut app, _insert) = bclose_with_one_unsaved_edit();
    let _ = app.update(crate::app::Message::BlockEditCloseDiscard);
    assert_eq!(app.active_modal, None);
    assert!(
        !editor_open(&app),
        "Discard the changes closes the Block Editor"
    );
    assert_eq!(members(&app), 2, "the unsaved edit is dropped");
}

#[test]
fn cancel_keeps_the_editor_open_with_its_edits() {
    let (mut app, _insert) = bclose_with_one_unsaved_edit();
    let _ = app.update(crate::app::Message::BlockEditCloseCancel);
    assert_eq!(app.active_modal, None);
    assert!(editor_open(&app), "Cancel keeps the Block Editor open");
    assert_eq!(members(&app), 3);
}

#[test]
fn escape_is_cancel_on_the_save_choice() {
    let (mut app, _insert) = bclose_with_one_unsaved_edit();
    let _ = app.update(crate::app::Message::CommandEscape);
    assert_eq!(app.active_modal, None, "Escape closes the choice");
    assert!(editor_open(&app), "Escape keeps the Block Editor open");
    assert_eq!(members(&app), 3);
}

// ── B1-001: REFEDIT / REFCLOSE Save keeps the block's attribute definitions ──

const REF_BLOCK: &str = "B1001_REF";

/// A block with one line and two attribute definitions, and one reference to it at the origin.
fn refedit_fixture() -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let definition = app.tabs[i].scene.document.allocate_handle();
    let mut record = BlockRecord::new(REF_BLOCK);
    record.handle = definition;
    app.tabs[i].scene.document.block_records.add(record).unwrap();
    let mut line = Line::new();
    line.start = Vector3::new(0.0, 0.0, 0.0);
    line.end = Vector3::new(5.0, 0.0, 0.0);
    line.common.owner_handle = definition;
    app.tabs[i].scene.document.add_entity(EntityType::Line(line)).unwrap();
    for (tag, prompt, default, x) in [("WIDTH", "Width?", "10", 2.0), ("NOTE", "Note?", "none", 8.0)] {
        let mut attdef = AttributeDefinition::new(tag.into(), prompt.into(), default.into());
        attdef.insertion_point = Vector3::new(x, 1.0, 0.0);
        attdef.alignment_point = attdef.insertion_point;
        attdef.height = 3.0;
        attdef.common.owner_handle = definition;
        app.tabs[i]
            .scene
            .document
            .add_entity(EntityType::AttributeDefinition(attdef))
            .unwrap();
    }
    let insert = Insert::new(REF_BLOCK, Vector3::ZERO);
    let insert = app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Insert(insert))
        .unwrap();
    (app, insert)
}

/// The attribute definitions of the block as (tag, prompt, default, insertion point, height).
fn attdefs_of(doc: &codec::CadDocument) -> Vec<(String, String, String, Vector3, f64)> {
    let record = doc
        .block_records
        .get(REF_BLOCK)
        .expect("the block is defined");
    let mut out: Vec<_> = record
        .entity_handles
        .iter()
        .filter_map(|h| match doc.get_entity(*h) {
            Some(EntityType::AttributeDefinition(a)) => Some((
                a.tag.clone(),
                a.prompt.clone(),
                a.default_value.clone(),
                a.insertion_point,
                a.height,
            )),
            _ => None,
        })
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

#[test]
fn refclose_save_keeps_the_attribute_definitions_and_folds_back_the_edited_line() {
    let (mut app, insert) = refedit_fixture();
    let i = app.active_tab;
    let before = attdefs_of(&app.tabs[i].scene.document);
    assert_eq!(before.len(), 2, "the fixture has two attribute definitions");

    succeeds(&mut app, |a| a.dispatch_command(&format!("REFEDIT_BEGIN:{}", insert.value())));
    let session = app.tabs[i]
        .refedit_session
        .clone()
        .expect("REFEDIT opens a session");
    let temp_line = session.temp_handles[0];
    let mut edited = app.tabs[i]
        .scene
        .document
        .get_entity(temp_line)
        .cloned()
        .expect("the block line is in model space");
    if let EntityType::Line(line) = &mut edited {
        line.end = Vector3::new(9.0, 4.0, 0.0);
    }
    assert!(app.tabs[i].scene.update_entity(edited));

    succeeds(&mut app, |a| a.dispatch_command("REFCLOSE_SAVE"));

    let doc = &app.tabs[i].scene.document;
    assert_eq!(
        attdefs_of(doc),
        before,
        "REFCLOSE Save keeps every attribute definition unchanged"
    );
    let record = doc.block_records.get(REF_BLOCK).unwrap();
    let line_end = record
        .entity_handles
        .iter()
        .find_map(|h| match doc.get_entity(*h) {
            Some(EntityType::Line(line)) => Some(line.end),
            _ => None,
        })
        .expect("the block keeps its line");
    assert_eq!(line_end, Vector3::new(9.0, 4.0, 0.0), "the edited line is folded back");

    // The saved drawing keeps the definitions through a DXF and a DWG round trip.
    let dxf = codec::DxfWriter::new(doc).write_to_vec().expect("write DXF");
    let from_dxf = codec::DxfReader::from_reader(std::io::Cursor::new(dxf))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_eq!(attdefs_of(&from_dxf), before, "DXF round trip keeps the definitions");
    let dwg = codec::DwgWriter::write_to_vec(doc).expect("write DWG");
    let from_dwg = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    assert_eq!(attdefs_of(&from_dwg), before, "DWG round trip keeps the definitions");
}
