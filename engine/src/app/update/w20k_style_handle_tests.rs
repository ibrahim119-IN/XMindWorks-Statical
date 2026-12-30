//! KN1-077: a table record created by its command has a real handle before any
//! save. Each test runs the command through the app (`automation_op`) and then
//! reads the record the document holds.

use crate::app::OpenCADStudio;
use codec::objects::ObjectType;

fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

#[test]
fn mleaderstyle_new_gives_its_record_a_handle_before_save() {
    let mut app = fresh();
    app.automation_op(r#"{"op":"run","cmd":"MLEADERSTYLE NEW W20KML"}"#);
    let i = app.active_tab;
    let handle = app.tabs[i]
        .scene
        .document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::MultiLeaderStyle(style) if style.name == "W20KML" => Some(style.handle),
            _ => None,
        })
        .expect("MLEADERSTYLE NEW created the style");
    assert!(!handle.is_null(), "the style has a real handle before any save");
}

#[test]
fn tablestyle_new_gives_its_record_a_handle_before_save() {
    let mut app = fresh();
    app.automation_op(r#"{"op":"run","cmd":"TABLESTYLE NEW W20KTS"}"#);
    let i = app.active_tab;
    let handle = app.tabs[i]
        .scene
        .document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::TableStyle(style) if style.name == "W20KTS" => Some(style.handle),
            _ => None,
        })
        .expect("TABLESTYLE NEW created the style");
    assert!(!handle.is_null(), "the style has a real handle before any save");
}

#[test]
fn style_new_gives_its_record_a_handle_before_save() {
    let mut app = fresh();
    app.automation_op(r#"{"op":"run","cmd":"STYLE NEW W20KST"}"#);
    let i = app.active_tab;
    let style = app.tabs[i]
        .scene
        .document
        .text_styles
        .get("W20KST")
        .expect("STYLE NEW created the style");
    assert!(!style.handle.is_null(), "the text style has a real handle before any save");
}
