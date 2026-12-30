//! Attribute editor tests: ATTEDIT (classic Edit Attributes dialog) and EATTEDIT
//! (enhanced editor). Every edit goes through the editor's messages, the command
//! line or the command host, so the real owners do the work.

use crate::app::{Message, ModalKind, OpenCADStudio};
use crate::app::test_outcome::{succeeds};
use codec::entities::{AttributeEntity, Insert};
use codec::types::{Color as AcadColor, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

/// Add an INSERT of block `BLKA` carrying one attribute `TAG` = "OLD" (height
/// 2.5), and select it.
fn attributed_insert(app: &mut OpenCADStudio) -> Handle {
    let mut attribute = AttributeEntity::new("TAG".to_string(), "OLD".to_string());
    attribute.insertion_point = Vector3::new(20.0, 20.0, 0.0);
    attribute.height = 2.5;
    let mut insert = Insert::new("BLKA", Vector3::new(0.0, 0.0, 0.0));
    insert.attributes.push(attribute);
    let i = app.active_tab;
    let handle = app.tabs[i].scene.add_entity(EntityType::Insert(insert));
    app.tabs[i].scene.select_entity(handle, true);
    handle
}

fn insert_of(app: &OpenCADStudio, handle: Handle) -> &Insert {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Insert(ins)) => ins,
        _ => panic!("expected an INSERT at the test handle"),
    }
}

fn attr_value(app: &OpenCADStudio, handle: Handle) -> String {
    insert_of(app, handle).attributes[0].get_value().to_string()
}

fn undo_len(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

#[test]
fn eattedit_opens_enhanced_editor_and_attedit_opens_classic() {
    let mut app = fresh_app();
    let _ = attributed_insert(&mut app);

    succeeds(&mut app, |a| a.run_command_line("EATTEDIT"));
    assert_eq!(app.active_modal, Some(ModalKind::AttributeEditor));
    assert!(
        !app.attr_editor_classic,
        "EATTEDIT must open the enhanced editor"
    );
    let _ = app.update(Message::AttrEditorCancel);

    succeeds(&mut app, |a| a.run_command_line("ATTEDIT"));
    assert_eq!(app.active_modal, Some(ModalKind::AttributeEditor));
    assert!(
        app.attr_editor_classic,
        "ATTEDIT must open the classic dialog"
    );
}

#[test]
fn double_click_opens_the_enhanced_editor() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    let _ = app.update(Message::AttrEditorOpen(h));
    assert_eq!(app.active_modal, Some(ModalKind::AttributeEditor));
    assert!(!app.attr_editor_classic);
}

#[test]
fn value_edit_ok_is_one_undo_step_and_undo_restores_it() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ATTEDIT"));
    let before = undo_len(&app);

    let _ = app.update(Message::AttrEditorInput {
        idx: 0,
        value: "NEW".into(),
    });
    let _ = app.update(Message::AttrEditorOk);

    assert_eq!(app.active_modal, None, "OK closes the dialog");
    assert_eq!(attr_value(&app, h), "NEW");
    assert_eq!(undo_len(&app), before + 1);
    let _ = app.update(Message::Undo);
    assert_eq!(attr_value(&app, h), "OLD");
}

#[test]
fn text_option_apply_keeps_the_dialog_open_and_undoes_as_one_step() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("EATTEDIT"));
    let before = undo_len(&app);

    let _ = app.update(Message::AttrEditorHeight("3.5".into()));
    let _ = app.update(Message::AttrEditorRotation("45".into()));
    let _ = app.update(Message::AttrEditorApply);

    assert_eq!(
        app.active_modal,
        Some(ModalKind::AttributeEditor),
        "Apply keeps it open"
    );
    let a = &insert_of(&app, h).attributes[0];
    assert!((a.height - 3.5).abs() < 1e-12);
    assert!((a.rotation - 45f64.to_radians()).abs() < 1e-12);
    assert_eq!(undo_len(&app), before + 1);

    // Keyboard undo is swallowed while a dialog is open (the modal guard), so
    // close the dialog first; Cancel keeps the applied edits.
    let _ = app.update(Message::AttrEditorCancel);
    let a = &insert_of(&app, h).attributes[0];
    assert!((a.height - 3.5).abs() < 1e-12, "Cancel keeps applied edits");
    let _ = app.update(Message::Undo);
    let a = &insert_of(&app, h).attributes[0];
    assert!((a.height - 2.5).abs() < 1e-12);
    assert!(a.rotation.abs() < 1e-12);
}

#[test]
fn property_and_annotative_edits_apply_on_ok() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("EATTEDIT"));

    let _ = app.update(Message::AttrEditorColor("Red".into()));
    let _ = app.update(Message::AttrEditorAnnotative(true));
    let _ = app.update(Message::AttrEditorOk);

    let a = &insert_of(&app, h).attributes[0];
    assert_eq!(a.common.color, AcadColor::Index(1));
    assert!(a.flags.annotative);
}

#[test]
fn invalid_number_is_refused_as_a_whole_and_the_dialog_stays_open() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ATTEDIT"));
    let before = undo_len(&app);

    let _ = app.update(Message::AttrEditorHeight("tall".into()));
    let _ = app.update(Message::AttrEditorInput {
        idx: 0,
        value: "NEW".into(),
    });
    let _ = app.update(Message::AttrEditorOk);

    assert_eq!(
        app.active_modal,
        Some(ModalKind::AttributeEditor),
        "refused edit keeps it open"
    );
    assert_eq!(
        attr_value(&app, h),
        "OLD",
        "no part of a refused edit is written"
    );
    assert!((insert_of(&app, h).attributes[0].height - 2.5).abs() < 1e-12);
    assert_eq!(undo_len(&app), before);
    let last = app
        .command_line
        .history
        .last()
        .map(|e| e.text.clone())
        .unwrap_or_default();
    assert!(
        last.contains("Height") && last.contains("tall"),
        "the refusal names the field and value, got: {last}"
    );
}

#[test]
fn cancel_discards_edits_and_adds_no_undo_step() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("EATTEDIT"));
    let before = undo_len(&app);

    let _ = app.update(Message::AttrEditorInput {
        idx: 0,
        value: "NEW".into(),
    });
    let _ = app.update(Message::AttrEditorCancel);

    assert_eq!(app.active_modal, None);
    assert_eq!(attr_value(&app, h), "OLD");
    assert_eq!(undo_len(&app), before);
}

#[test]
fn select_block_reopens_the_editor_on_the_picked_block_in_the_same_mode() {
    let mut app = fresh_app();
    let h = attributed_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("EATTEDIT"));

    let _ = app.update(Message::AttrEditorSelectBlock);
    let i = app.active_tab;
    assert_eq!(
        app.active_modal, None,
        "Select block closes the dialog for the pick"
    );
    assert_eq!(
        app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
        Some("EATTEDIT")
    );

    if let Some(cmd) = app.tabs[i].active_cmd.as_mut() {
        let _ = cmd.on_entity_pick(h, DVec3::ZERO);
    }
    let _ = app.handle_need_point();

    assert_eq!(app.active_modal, Some(ModalKind::AttributeEditor));
    assert!(
        !app.attr_editor_classic,
        "the picked block opens the enhanced editor"
    );
    assert_eq!(app.attr_editor_handle, Some(h));
}
