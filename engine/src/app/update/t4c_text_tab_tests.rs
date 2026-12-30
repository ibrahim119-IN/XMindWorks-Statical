//! T4-C round 2: the Text Editor tab. It is shown while the in-place MTEXT editor is
//! open and goes when the editor closes, handing the selection back to the module tab
//! that was on show. Each control sends the message its editor handler takes, and the
//! value it changes is checked here through the app's update, as the controls send it.

use crate::app::mtext_editor::{MTextFmt, ParaAlign, ParaNumber};
use crate::app::{Message, OpenCADStudio};
use codec::entities::mtext_format::parse_mtext;
use codec::types::Color as AcadColor;
use glam::DVec3;

/// An app with the in-place editor open on `initial`, after one update, so the tab
/// has followed the editor the way it does in the running app.
fn open_editor(initial: &str) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.open_mtext_editor(DVec3::ZERO, None, initial, 2.5, None);
    let _ = app.update(Message::Noop);
    assert!(app.mtext_editor.is_some(), "the in-place editor opens");
    app
}

fn value(app: &OpenCADStudio) -> String {
    app.mtext_editor.as_ref().expect("editor open").build_mtext().value
}

fn plain(app: &OpenCADStudio) -> String {
    parse_mtext(&value(app), true).to_plain_text()
}

/// The properties of the first span of the first paragraph.
fn first_span(app: &OpenCADStudio) -> codec::entities::mtext_format::SpanProperties {
    parse_mtext(&value(app), true).paragraphs[0].spans[0].properties.clone()
}

fn type_text(app: &mut OpenCADStudio, text: &str) {
    for ch in text.chars() {
        let _ = app.update(Message::CommandAppendChar(ch.to_string()));
    }
}

fn select(app: &mut OpenCADStudio, from: usize, to: usize) {
    let _ = app.update(Message::MTextSelStart(from));
    let _ = app.update(Message::MTextSelTo(to));
}

fn tab(app: &OpenCADStudio) -> crate::ui::ribbon::text_tab::TextTab {
    app.ribbon.text_tab().expect("the Text Editor tab is showing").clone()
}

// The tab is on show while the editor is open, and goes when it closes; the module
// tab that was on show comes back, because its index never changed.
#[test]
fn the_text_editor_tab_is_shown_while_the_editor_is_open() {
    let mut app = open_editor("Note");
    assert!(app.ribbon.text_tab_selected(), "the tab is selected as it appears");
    let module_before = app.ribbon.active_index();
    let _ = app.update(Message::MTextOk);
    assert!(app.mtext_editor.is_none(), "Close Text Editor closes the editor");
    assert!(!app.ribbon.text_tab_selected(), "the tab goes with the editor");
    assert!(app.ribbon.text_tab().is_none());
    assert_eq!(app.ribbon.active_index(), module_before, "the module tab comes back");
}

// A module tab picked while the editor is open takes the selection; the Text Editor
// header takes it again.
#[test]
fn picking_a_module_tab_hands_the_selection_back() {
    let mut app = open_editor("Note");
    let _ = app.update(Message::RibbonSelectTab(0));
    assert!(!app.ribbon.text_tab_selected(), "a module tab gives the selection back");
    let _ = app.update(Message::RibbonSelectTextTab);
    assert!(app.ribbon.text_tab_selected(), "the header takes the selection again");
}

// The tab's values are the editor's, and follow every change.
#[test]
fn the_tab_follows_the_editor_values() {
    let mut app = open_editor("Note");
    let _ = app.update(Message::MTextHeight("3".into()));
    assert_eq!(tab(&app).height, "3", "the height field shows the editor's height");
    let _ = app.update(Message::MTextRuler(false));
    assert!(!tab(&app).ruler, "the Ruler option shows the editor's ruler");
}

// Style, Annotative, height and Mask change the editor's values.
#[test]
fn style_panel_controls_change_the_editor() {
    let mut app = open_editor("Note");
    let _ = app.update(Message::MTextStyle("Standard".into()));
    assert_eq!(app.mtext_editor.as_ref().unwrap().style, "Standard");
    let _ = app.update(Message::MTextAnnotative(true));
    assert!(app.mtext_editor.as_ref().unwrap().annotative);
    let _ = app.update(Message::MTextHeight("4".into()));
    assert_eq!(app.mtext_editor.as_ref().unwrap().build_mtext().height, 4.0);
    let _ = app.update(Message::MTextMask(true));
    assert!(
        app.mtext_editor.as_ref().unwrap().build_mtext().background_fill_flags & 0x02 != 0,
        "Mask sets the entity's mask bit"
    );
    let _ = app.update(Message::MTextMask(false));
    assert_eq!(app.mtext_editor.as_ref().unwrap().build_mtext().background_fill_flags & 0x02, 0);
}

// Bold, italic, underline and the case buttons change the selection's text.
#[test]
fn formatting_buttons_change_the_selection() {
    let mut app = open_editor("");
    type_text(&mut app, "hello world");
    select(&mut app, 0, 5);
    let _ = app.update(Message::MTextFmt(MTextFmt::Bold));
    assert!(first_span(&app).font.as_ref().is_some_and(|f| f.bold), "Bold makes the run bold");
    let _ = app.update(Message::MTextFmt(MTextFmt::Underline));
    assert!(first_span(&app).underline(), "Underline underlines the run");
    let _ = app.update(Message::MTextFmt(MTextFmt::Uppercase));
    assert_eq!(plain(&app), "HELLO world", "Uppercase changes the selected letters");
}

// The font and colour controls set the run they are given.
#[test]
fn font_and_colour_controls_change_the_selection() {
    let mut app = open_editor("");
    type_text(&mut app, "abc");
    select(&mut app, 0, 3);
    let _ = app.update(Message::MTextFont("Arial".into()));
    assert_eq!(
        first_span(&app).font.as_ref().map(|f| f.name.clone()).as_deref(),
        Some("Arial"),
        "the font control names the run's font"
    );
    let _ = app.update(Message::MTextColorChanged(AcadColor::Index(1)));
    assert_eq!(
        first_span(&app).color,
        Some(codec::entities::mtext_format::MTextColor::Index(1)),
        "the colour control colours the run"
    );
}

// Oblique, width and tracking are the editor's global values when nothing is selected.
#[test]
fn oblique_width_and_tracking_fields_set_the_text() {
    let mut app = open_editor("abc");
    let _ = app.update(Message::MTextOblique("15".into()));
    let _ = app.update(Message::MTextWidth("2".into()));
    let _ = app.update(Message::MTextCharSpace("0.5".into()));
    let v = value(&app);
    assert!(v.contains("\\Q15"), "oblique in {v:?}");
    assert!(v.contains("\\W2"), "width in {v:?}");
    assert!(v.contains("\\T0.5"), "tracking in {v:?}");
}

// Clear removes the formatting of the selection.
#[test]
fn clear_removes_the_selections_formatting() {
    let mut app = open_editor("");
    type_text(&mut app, "abc");
    select(&mut app, 0, 3);
    let _ = app.update(Message::MTextFmt(MTextFmt::Bold));
    assert!(first_span(&app).font.is_some());
    let _ = app.update(Message::MTextClearFormatting);
    assert!(first_span(&app).font.is_none(), "Clear takes the bold back off");
}

// Justification, alignment and line spacing change the paragraph and the editor.
#[test]
fn paragraph_controls_change_the_paragraph() {
    use codec::entities::mtext::AttachmentPoint;
    use codec::entities::mtext_format::MTextParagraphAlignment;
    let mut app = open_editor("abc");
    let _ = app.update(Message::MTextJustify(AttachmentPoint::MiddleCenter));
    assert_eq!(app.mtext_editor.as_ref().unwrap().attachment, AttachmentPoint::MiddleCenter);
    let _ = app.update(Message::MTextAlign(ParaAlign::Center));
    assert_eq!(
        parse_mtext(&value(&app), true).paragraphs[0].properties.alignment,
        Some(MTextParagraphAlignment::Center),
        "the alignment button centres the paragraph"
    );
    let _ = app.update(Message::MTextLineSpacing(2.0));
    assert_eq!(app.mtext_editor.as_ref().unwrap().line_spacing, 2.0);
}

// The indent fields set the paragraph; the box width and height set the box.
#[test]
fn paragraph_indent_and_box_controls_change_the_box() {
    let mut app = open_editor("abc");
    let _ = app.update(Message::MTextParagraphNumber(ParaNumber::FirstIndent, "2".into()));
    assert_eq!(
        parse_mtext(&value(&app), true).paragraphs[0].properties.first_line_indent,
        Some(2.0),
        "the first-line indent applies to the caret paragraph"
    );
    let _ = app.update(Message::MTextRectWidth(12.0));
    assert_eq!(app.mtext_editor.as_ref().unwrap().build_mtext().rectangle_width, 12.0);
    let _ = app.update(Message::MTextColumnHeight("9".into()));
    assert_eq!(app.mtext_editor.as_ref().unwrap().build_mtext().rectangle_height, Some(9.0));
}

// Columns, the symbol list, Find and Replace change the text.
#[test]
fn insert_and_tools_controls_change_the_text() {
    let mut app = open_editor("");
    let _ = app.update(Message::MTextColumnMode("Static".into()));
    assert_eq!(app.mtext_editor.as_ref().unwrap().column_type, 1, "Static columns");
    let _ = app.update(Message::MTextColumnCount("3".into()));
    assert_eq!(app.mtext_editor.as_ref().unwrap().column_count, "3");
    let _ = app.update(Message::MTextInsert("⌀".into()));
    assert!(plain(&app).contains('⌀'), "the symbol list inserts the symbol");

    let mut app = open_editor("");
    type_text(&mut app, "abc abc");
    let _ = app.update(Message::MTextFindText("abc".into()));
    let _ = app.update(Message::MTextReplaceText("X".into()));
    let _ = app.update(Message::MTextReplaceAll);
    assert_eq!(plain(&app), "X X", "Replace All replaces every match");
}

// Undo and Redo step the editor's text; the Mask and Ruler options hold their values.
#[test]
fn options_undo_and_redo_step_the_text() {
    let mut app = open_editor("");
    type_text(&mut app, "xy");
    let _ = app.update(Message::MTextUndo);
    assert_eq!(plain(&app), "x", "Undo takes back the last letter");
    let _ = app.update(Message::MTextRedo);
    assert_eq!(plain(&app), "xy", "Redo puts it back");
}

// Match takes the formatting of the first selection and gives it to the next one.
#[test]
fn match_gives_the_source_formatting_to_the_target() {
    let mut app = open_editor("");
    type_text(&mut app, "one two");
    select(&mut app, 0, 3);
    let _ = app.update(Message::MTextFmt(MTextFmt::Bold));
    select(&mut app, 0, 3);
    let _ = app.update(Message::MTextMatch);
    assert!(tab(&app).match_armed, "the source is taken");
    select(&mut app, 4, 7);
    let _ = app.update(Message::MTextMatch);
    assert!(!tab(&app).match_armed, "the target takes it and Match is done");
    let words = parse_mtext(&value(&app), true);
    let two = words.paragraphs[0]
        .spans
        .iter()
        .find(|s| s.text.contains("two"))
        .expect("the target word is in the text");
    assert!(
        two.properties.font.as_ref().is_some_and(|f| f.bold),
        "the target word takes the source's bold"
    );
    let one = words.paragraphs[0].spans.iter().find(|s| s.text.contains("one")).expect("source word");
    assert!(one.properties.font.as_ref().is_some_and(|f| f.bold), "the source keeps its bold");
}

// Apply writes the text and keeps the editor open; Close Text Editor ends it.
#[test]
fn apply_keeps_the_editor_open_and_close_ends_it() {
    let mut app = open_editor("Applied");
    let before = app.automation_op(r#"{"op":"entities"}"#)["total"].as_u64().unwrap();
    let _ = app.update(Message::MTextApply);
    assert!(app.mtext_editor.is_some(), "Apply keeps the editor open");
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"].as_u64().unwrap(), before + 1);
    let _ = app.update(Message::MTextOk);
    assert!(app.mtext_editor.is_none(), "Close Text Editor ends the editor");
}

// The Symbol menu: a pick inserts its character and closes the menu.
#[test]
fn the_symbol_menu_inserts_a_symbol_and_closes() {
    let mut app = open_editor("");
    let _ = app.update(Message::MTextSymbolMenu(true));
    assert!(tab(&app).symbol_menu_open, "the menu opens");
    let _ = app.update(Message::MTextInsert("\u{2248}".into()));
    assert!(!tab(&app).symbol_menu_open, "a pick closes the menu");
    assert_eq!(plain(&app), "\u{2248}");
}

// "Other..." inserts the character its code point names and then closes the entry.
#[test]
fn other_inserts_the_character_of_a_code_point() {
    let mut app = open_editor("");
    let _ = app.update(Message::MTextSymbolOther);
    assert_eq!(tab(&app).symbol_other.as_deref(), Some(""), "the entry opens");
    let _ = app.update(Message::MTextSymbolOtherInput("U+2260".into()));
    let _ = app.update(Message::MTextSymbolOtherInsert);
    assert_eq!(plain(&app), "\u{2260}");
    assert!(tab(&app).symbol_other.is_none(), "an inserted code point closes the entry");
}

// A code point that names no character inserts nothing and keeps the entry open.
#[test]
fn other_refuses_a_code_point_that_names_no_character() {
    let mut app = open_editor("Note");
    let _ = app.update(Message::MTextSymbolOther);
    let _ = app.update(Message::MTextSymbolOtherInput("D800".into()));
    let _ = app.update(Message::MTextSymbolOtherInsert);
    assert_eq!(plain(&app), "Note", "a surrogate inserts nothing");
    assert_eq!(tab(&app).symbol_other.as_deref(), Some("D800"), "the entry stays open to correct");
}

#[test]
fn a_code_point_names_one_scalar_value() {
    use crate::app::mtext_editor::symbol_from_code_point;
    assert_eq!(symbol_from_code_point("2248"), Some('\u{2248}'));
    assert_eq!(symbol_from_code_point(" U+2248 "), Some('\u{2248}'));
    assert_eq!(symbol_from_code_point("\\U+2248"), Some('\u{2248}'));
    assert_eq!(symbol_from_code_point("0x2248"), Some('\u{2248}'));
    assert_eq!(symbol_from_code_point("1F600"), Some('\u{1F600}'));
    assert_eq!(symbol_from_code_point("D800"), None, "a surrogate is not a character");
    assert_eq!(symbol_from_code_point("110000"), None, "past U+10FFFF");
    assert_eq!(symbol_from_code_point(""), None);
    assert_eq!(symbol_from_code_point("xyz"), None);
}

// A selection that starts past the end of the text used to clamp only its end,
// then slice from the unclamped start and panic. It stacks nothing.
#[test]
fn stacking_a_selection_that_starts_past_the_text_leaves_it_unchanged() {
    let mut app = open_editor("1/2");
    app.mtext_editor.as_mut().expect("editor open").sel = Some((10, 20));
    app.mtext_stack_selection();
    assert_eq!(value(&app), "1/2");
}
