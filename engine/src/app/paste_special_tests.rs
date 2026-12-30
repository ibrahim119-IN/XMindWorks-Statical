//! PASTESPEC, through the app's own message path: the dialog opens, the system
//! clipboard's answers are injected as the dialog receives them, OK pastes the
//! picked format through its owner (PASTECLIP, PASTEBLOCK, the text placement, the
//! embedded picture), and Cancel leaves the drawing as it was.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::OpenCADStudio;
use crate::app::{Message, ModalKind};
use crate::command::StepInput;
use crate::modules::draw::clipboard::paste_special::{
    mtext_value, picture_from_rgba, PasteFormat, PasteSpecialRead,
};
use crate::ui::window::paste_special_dialog::PasteSpecialMsg;
use codec::entities::Line;
use codec::types::Vector3;
use codec::EntityType;
use glam::DVec3;

fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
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

fn send(app: &mut OpenCADStudio, message: Message) {
    let _ = app.update(message);
}

fn dialog(app: &mut OpenCADStudio, read: Option<PasteSpecialRead>) {
    succeeds(app, |a| a.dispatch_command("PASTESPEC"));
    if let Some(read) = read {
        send(app, Message::PasteSpecialRead(read));
    }
}

fn picture() -> crate::io::ole_embed::EmbeddedImage {
    picture_from_rgba(4, 3, vec![200; 4 * 3 * 4]).expect("a picture from RGBA pixels")
}

fn line() -> EntityType {
    EntityType::Line(Line::from_points(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    ))
}

#[test]
fn pastespec_opens_the_dialog_and_takes_the_clipboard_text() {
    let mut app = fresh();
    dialog(
        &mut app,
        Some(PasteSpecialRead::Text(Some("Hello".to_string()))),
    );
    assert_eq!(app.active_modal, Some(ModalKind::PasteSpecial));
    let state = app.paste_special.as_ref().expect("the dialog's state");
    assert!(state.available(PasteFormat::Text));
    assert!(
        !state.available(PasteFormat::Entities),
        "nothing copied in the drawing"
    );
    assert_eq!(
        state.selected,
        Some(PasteFormat::Text),
        "the clipboard's text is picked by default"
    );
}

#[test]
fn text_format_places_a_multiline_mtext_at_the_picked_point() {
    let mut app = fresh();
    let i = app.active_tab;
    dialog(
        &mut app,
        Some(PasteSpecialRead::Text(Some("A\nB {x}".to_string()))),
    );
    send(
        &mut app,
        Message::PasteSpecial(PasteSpecialMsg::Select(PasteFormat::Text)),
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Ok));
    assert!(app.active_modal.is_none(), "OK closes the dialog");
    assert_eq!(prompt(&app), "PASTESPEC  Pick insertion point:");

    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 20.0, 0.0))));
    assert!(!active(&app));
    let header = app.tabs[i].scene.document.header.clone();
    let mtext = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::MText(text) => Some(text.clone()),
            _ => None,
        })
        .expect("the text is placed as an MTEXT");
    assert_eq!(
        mtext.value, "A\\PB \\{x\\}",
        "line breaks and braces are MTEXT-escaped"
    );
    assert_eq!(
        (mtext.insertion_point.x, mtext.insertion_point.y),
        (10.0, 20.0)
    );
    assert_eq!(mtext.height, header.text_height);
    assert_eq!(mtext.style, header.current_text_style_name);
    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        !app.tabs[i]
            .scene
            .document
            .entities()
            .any(|entity| matches!(entity, EntityType::MText(_))),
        "one undo step takes the text away"
    );
}

#[test]
fn picture_format_embeds_the_clipboard_picture_as_an_ole_frame() {
    let mut app = fresh();
    let i = app.active_tab;
    dialog(&mut app, Some(PasteSpecialRead::Picture(Some(picture()))));
    send(
        &mut app,
        Message::PasteSpecial(PasteSpecialMsg::Select(PasteFormat::Image)),
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Ok));
    assert!(
        prompt(&app).contains("Specify insertion point"),
        "got: {:?}",
        prompt(&app)
    );

    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(40.0, 0.0, 0.0))));
    assert!(!active(&app));
    assert!(
        app.tabs[i]
            .scene
            .document
            .entities()
            .any(|entity| matches!(entity, EntityType::Ole2Frame(_))),
        "the picture is embedded in the drawing"
    );
}

#[test]
fn entities_format_pastes_the_copied_objects_as_pasteclip_does() {
    let mut app = fresh();
    app.clipboard = vec![line()];
    dialog(&mut app, Some(PasteSpecialRead::Text(None)));
    assert_eq!(
        app.paste_special.as_ref().and_then(|state| state.selected),
        Some(PasteFormat::Entities),
        "copied objects are picked by default"
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Ok));
    assert!(
        prompt(&app).starts_with("PASTECLIP"),
        "got: {:?}",
        prompt(&app)
    );
}

#[test]
fn block_format_wraps_the_copied_objects_as_pasteblock_does() {
    let mut app = fresh();
    app.clipboard = vec![line()];
    dialog(&mut app, Some(PasteSpecialRead::Text(None)));
    send(
        &mut app,
        Message::PasteSpecial(PasteSpecialMsg::Select(PasteFormat::Block)),
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Ok));
    assert!(active(&app), "PASTEBLOCK then asks where the block goes");
    assert!(app
        .command_line
        .history
        .iter()
        .all(|entry| !entry.text.contains("clipboard is empty")));
}

#[test]
fn a_format_the_clipboard_cannot_supply_is_refused_and_nothing_changes() {
    let mut app = fresh();
    let i = app.active_tab;
    dialog(&mut app, Some(PasteSpecialRead::Text(None)));
    send(
        &mut app,
        Message::PasteSpecial(PasteSpecialMsg::Select(PasteFormat::Text)),
    );
    assert_eq!(
        app.paste_special.as_ref().and_then(|state| state.selected),
        None
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Ok));
    assert!(!active(&app));
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("PASTESPEC: the clipboard holds nothing to paste.")
    );
    assert!(app.tabs[i].scene.document.entities().next().is_none());
}

#[test]
fn cancel_closes_the_dialog_without_pasting() {
    let mut app = fresh();
    app.clipboard = vec![line()];
    dialog(
        &mut app,
        Some(PasteSpecialRead::Text(Some("text".to_string()))),
    );
    send(&mut app, Message::PasteSpecial(PasteSpecialMsg::Cancel));
    assert!(app.active_modal.is_none());
    assert!(app.paste_special.is_none());
    assert!(!active(&app));
}

#[test]
fn picture_read_answers_are_kept_until_the_dialog_closes() {
    let mut app = fresh();
    dialog(&mut app, Some(PasteSpecialRead::Text(None)));
    assert!(app
        .paste_special
        .as_ref()
        .is_some_and(|state| state.text_read && !state.picture_read));
    send(
        &mut app,
        Message::PasteSpecialRead(PasteSpecialRead::PictureUnsupported),
    );
    let state = app.paste_special.as_ref().expect("the dialog's state");
    assert!(state.picture_read && state.picture_unsupported);
    assert_eq!(
        state.unavailable_reason(PasteFormat::Image),
        Some("This build cannot read a picture from the clipboard.")
    );
}

#[test]
fn mtext_value_escapes_the_control_characters_of_plain_text() {
    assert_eq!(
        mtext_value("one\r\ntwo\\three {four}"),
        "one\\Ptwo\\\\three \\{four\\}"
    );
    assert_eq!(mtext_value("plain"), "plain");
}
