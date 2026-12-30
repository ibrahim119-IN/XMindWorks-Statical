//! T6-X6 regression tests: MTEXT typed after a list marker, driven through the messages
//! the keyboard and the Bullets and Numbering menu send.
use super::mtext_lists::ListChoice;
use super::{Message, OpenCADStudio};
use glam::DVec3;

/// An app with the in-place editor open on an empty value (text height 2.5).
fn open_editor() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.open_mtext_editor(DVec3::ZERO, None, "", 2.5, None);
    let _ = app.update(Message::Noop);
    assert!(app.mtext_editor.is_some(), "the in-place editor opens");
    app
}

fn value(app: &OpenCADStudio) -> String {
    app.mtext_editor.as_ref().expect("editor open").build_mtext().value
}

/// Type through the messages the keyboard sends: Enter as the Enter shortcut, other
/// characters as typed text.
fn type_keys(app: &mut OpenCADStudio, keys: &str) {
    for ch in keys.chars() {
        if ch == '\n' {
            let _ = app.update(Message::ShortcutPressed("ENTER".into()));
        } else {
            let _ = app.update(Message::CommandAppendChar(ch.to_string()));
        }
    }
}

#[test]
fn text_typed_after_a_bullet_is_not_in_the_bullet_symbol_font() {
    let mut app = open_editor();
    type_keys(&mut app, "Alpha");
    let _ = app.update(Message::MTextList(ListChoice::Bulleted));
    // Enter after a bulleted item starts the next bulleted item, and "Beta" is typed into it.
    type_keys(&mut app, "\nBeta");
    let text = value(&app);
    let beta = text.find("Beta").expect("Beta is in the value");
    // The bullet's Symbol span must close before the typed text.
    if let Some(open) = text[..beta].rfind("\\fSymbol") {
        assert!(
            text[open..beta].contains('}'),
            "Beta is written inside the Symbol span of the bullet: {text}"
        );
    }
}

#[test]
fn a_text_style_made_by_style_define_has_a_real_handle() {
    // AutoCAD refuses a DXF whose STYLE table entry has handle 0 ("Invalid database
    // handle 0" in the STYLE table), so the new style must get its own handle.
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let reply = app.automation_op(
        r#"{"op":"run","cmd":"STYLE DEFINE T6X6STY arial.ttf 2.5 0.8 15 0 0"}"#,
    );
    assert_eq!(reply["ok"], true, "{reply}");
    let i = app.active_tab;
    let style = app.tabs[i]
        .scene
        .document
        .text_styles
        .get("T6X6STY")
        .expect("STYLE DEFINE makes the style");
    assert!(
        !style.handle.is_null(),
        "a text style made by STYLE DEFINE has a real handle"
    );
}

/// A new dimension style made by `line` must have a real handle: AutoCAD refuses a
/// DXF whose DIMSTYLE table entry has handle 0.
fn assert_new_dim_style_has_a_handle(line: &str, name: &str) {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let reply = app.automation_op(&serde_json::json!({"op": "run", "cmd": line}).to_string());
    assert_eq!(reply["ok"], true, "{reply}");
    let i = app.active_tab;
    let style = app.tabs[i]
        .scene
        .document
        .dim_styles
        .get(name)
        .unwrap_or_else(|| panic!("{line} makes the dimension style {name}"));
    assert!(!style.handle.is_null(), "{line} gives {name} a real handle");
}

#[test]
fn a_dimension_style_made_by_dimstyle_new_has_a_real_handle() {
    assert_new_dim_style_has_a_handle("DIMSTYLE NEW T6X6DIM", "T6X6DIM");
}

#[test]
fn a_dimension_style_saved_from_the_current_settings_has_a_real_handle() {
    assert_new_dim_style_has_a_handle("DIMSTYLE SAVE T6X6SAVED", "T6X6SAVED");
}

#[test]
fn an_attached_image_definition_is_owned_by_acad_image_dict() {
    // AutoCAD keeps an image definition only when ACAD_IMAGE_DICT owns it. An IMAGEATTACH
    // definition left unowned is dropped on SAVEAS, and its image then has a dangling
    // definition reference.
    use codec::objects::ObjectType;
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let dir = crate::test_temp::TempPath::new("t6x6-image-owner");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("owner.png");
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]))
        .save(&path)
        .unwrap();
    let i = app.active_tab;
    let request = serde_json::json!({
        "protocol": 1, "op": "embed_image", "request_id": "t6x6-image",
        "document_id": app.tabs[i].id, "path": path.to_string_lossy(),
        "linked": true, "at": [0, 0, 0], "width": 4
    });
    let (reply, task) = app.control_request(request);
    let _ = app.drive_headless_task(task);
    assert_eq!(reply["ok"], true, "{reply}");

    let document = &app.tabs[i].scene.document;
    let root = document.header.named_objects_dict_handle;
    let Some(ObjectType::Dictionary(root_dict)) = document.objects.get(&root) else {
        panic!("the named-objects root dictionary exists");
    };
    let dictionary = root_dict
        .get("ACAD_IMAGE_DICT")
        .expect("ACAD_IMAGE_DICT is registered under the root");
    let (handle, owner) = document
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::ImageDefinition(definition) => Some((*handle, definition.owner)),
            _ => None,
        })
        .expect("the attached image has a definition");
    assert_eq!(owner, dictionary, "the definition is owned by ACAD_IMAGE_DICT");
    let Some(ObjectType::Dictionary(entries)) = document.objects.get(&dictionary) else {
        panic!("ACAD_IMAGE_DICT is a dictionary");
    };
    assert!(
        entries.entries.iter().any(|(_, value)| *value == handle),
        "ACAD_IMAGE_DICT names the definition"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
