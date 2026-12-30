//! T4-C round 5: Bullets and Numbering in the in-place MTEXT editor. Each choice, the
//! auto lists, Enter, Backspace and the Allow switches are driven through the messages
//! the menu and the keyboard send, and the value they leave is read back as a document.

use crate::app::mtext_lists::ListChoice;
use crate::app::{Message, OpenCADStudio};
use codec::entities::mtext_format::parse_mtext;
use glam::DVec3;

/// An app with the in-place editor open on `initial` (text height 2.5).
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

/// The text of each paragraph, markers and tabs included.
fn paragraphs(app: &OpenCADStudio) -> Vec<String> {
    parse_mtext(&value(app), true)
        .paragraphs
        .iter()
        .map(|paragraph| paragraph.to_plain_text())
        .collect()
}

/// Type through the messages the keyboard sends: Enter as the Enter shortcut, Tab as
/// the Tab shortcut, and other characters as typed text.
fn type_keys(app: &mut OpenCADStudio, keys: &str) {
    for ch in keys.chars() {
        match ch {
            '\n' => {
                let _ = app.update(Message::ShortcutPressed("ENTER".into()));
            }
            '\t' => {
                let _ = app.update(Message::ShortcutPressed("TAB".into()));
            }
            _ => {
                let _ = app.update(Message::CommandAppendChar(ch.to_string()));
            }
        }
    }
}

/// Select cells `from..to` of the editor, as a drag does.
fn select(app: &mut OpenCADStudio, from: usize, to: usize) {
    let _ = app.update(Message::MTextSelStart(from));
    let _ = app.update(Message::MTextSelTo(to));
}

fn list(app: &mut OpenCADStudio, choice: ListChoice) {
    let _ = app.update(Message::MTextList(choice));
}

#[test]
fn numbered_items_count_on_as_they_are_typed() {
    let mut app = open_editor("");
    list(&mut app, ListChoice::Numbered);
    type_keys(&mut app, "First\nSecond\nThird");
    assert_eq!(paragraphs(&app), ["1.\tFirst", "2.\tSecond", "3.\tThird"]);
}

#[test]
fn a_list_is_written_with_the_hanging_indent_at_its_tab_stop() {
    let mut app = open_editor("A");
    list(&mut app, ListChoice::Numbered);
    // Height 2.5: the indent is 1.5 (0.6 of the height), as AutoCAD's reference is 3 at 5.
    assert!(value(&app).contains("\\pxi-1.5,l1.5,t1.5;"), "value: {}", value(&app));
    let parsed = parse_mtext(&value(&app), true);
    assert_eq!(parsed.paragraphs[0].properties.first_line_indent, Some(-1.5));
    assert_eq!(parsed.paragraphs[0].properties.left_margin, Some(1.5));
}

#[test]
fn lettered_and_bulleted_items_keep_their_markers() {
    let mut app = open_editor("Alpha\nBeta");
    select(&mut app, 0, 100);
    list(&mut app, ListChoice::UpperLetters);
    assert_eq!(paragraphs(&app), ["A.\tAlpha", "B.\tBeta"]);

    select(&mut app, 0, 100);
    list(&mut app, ListChoice::LowerLetters);
    assert_eq!(paragraphs(&app), ["a.\tAlpha", "b.\tBeta"]);

    select(&mut app, 0, 100);
    list(&mut app, ListChoice::Bulleted);
    assert_eq!(paragraphs(&app), ["\u{b7}\tAlpha", "\u{b7}\tBeta"]);
    assert!(value(&app).contains("\\fSymbol|b0|i0|c2|p18;"), "the bullet is in the Symbol font");
}

#[test]
fn off_removes_the_marker_the_tab_and_the_indents() {
    let mut app = open_editor("A\nB");
    select(&mut app, 0, 100);
    list(&mut app, ListChoice::Numbered);
    assert_eq!(paragraphs(&app), ["1.\tA", "2.\tB"]);
    select(&mut app, 0, 100);
    list(&mut app, ListChoice::Off);
    assert_eq!(paragraphs(&app), ["A", "B"]);
    let parsed = parse_mtext(&value(&app), true);
    assert!(parsed.paragraphs.iter().all(|p| p.properties.first_line_indent.is_none()));
    assert!(parsed.paragraphs.iter().all(|p| p.properties.tab_stops.is_empty()));
}

#[test]
fn start_restarts_the_count_and_continue_carries_on_after_a_plain_paragraph() {
    // Three numbered items, then Start on the third restarts at 1.
    let mut app = open_editor("A\nB\nC");
    select(&mut app, 0, 100);
    list(&mut app, ListChoice::Numbered);
    assert_eq!(paragraphs(&app), ["1.\tA", "2.\tB", "3.\tC"]);
    // Cells: "1.\tA" 0..4, break 4, "2.\tB" 5..9, break 9, "3.\tC" 10..14.
    select(&mut app, 10, 11);
    list(&mut app, ListChoice::Start);
    assert_eq!(paragraphs(&app), ["1.\tA", "2.\tB", "1.\tC"]);

    // A plain paragraph between two lists: Numbered starts again at 1, Continue carries
    // the count on across the plain paragraph.
    let mut app = open_editor("A\nX\nB");
    select(&mut app, 0, 1);
    list(&mut app, ListChoice::Numbered);
    // Cells now: "1.\tA" 0..4, break 4, "X" 5, break 6, "B" 7.
    select(&mut app, 7, 8);
    list(&mut app, ListChoice::Numbered);
    assert_eq!(paragraphs(&app), ["1.\tA", "X", "1.\tB"], "a new list starts at 1");
    // "B" has moved to 10 with its marker.
    select(&mut app, 10, 11);
    list(&mut app, ListChoice::Continue);
    assert_eq!(paragraphs(&app), ["1.\tA", "X", "2.\tB"], "Continue picks up the earlier count");
}

#[test]
fn deleting_an_item_renumbers_the_items_after_it() {
    let mut app = open_editor("A\nB\nC");
    select(&mut app, 0, 100);
    list(&mut app, ListChoice::Numbered);
    assert_eq!(paragraphs(&app), ["1.\tA", "2.\tB", "3.\tC"]);
    // Cells: "1.\tA" 0..4, break 4, "2.\tB" 5..9, break 9, "3.\tC" 10..14.
    select(&mut app, 5, 10);
    let _ = app.update(Message::ShortcutPressed("BACKSPACE".into()));
    assert_eq!(paragraphs(&app), ["1.\tA", "2.\tC"]);
}

#[test]
fn enter_starts_the_next_item_and_enter_on_an_empty_item_ends_the_list() {
    let mut app = open_editor("");
    list(&mut app, ListChoice::Numbered);
    type_keys(&mut app, "First\n");
    assert_eq!(paragraphs(&app), ["1.\tFirst", "2.\t"], "Enter starts item 2");
    type_keys(&mut app, "\n");
    assert_eq!(paragraphs(&app), ["1.\tFirst"], "Enter on the empty item ends the list");
    type_keys(&mut app, "Next");
    assert_eq!(paragraphs(&app), ["1.\tFirst", "Next"], "the next paragraph has no marker");
    // The format the list carried is reset on the paragraph, not inherited.
    let parsed = parse_mtext(&value(&app), true);
    assert_eq!(parsed.paragraphs[1].properties.first_line_indent.unwrap_or(0.0), 0.0);
    assert!(parsed.paragraphs[1].properties.tab_stops.is_empty());
}

#[test]
fn a_typed_marker_and_a_tab_or_space_make_an_auto_list() {
    let mut app = open_editor("");
    // Enter after an item starts the next one; Enter on that empty item ends the list,
    // and the typed "- " then makes a bullet of the paragraph.
    type_keys(&mut app, "1.\tAlpha\n\n- Beta");
    assert_eq!(paragraphs(&app), ["1.\tAlpha", "\u{b7}\tBeta"]);
}

#[test]
fn auto_lists_follow_the_letter_and_bullet_markers() {
    let mut app = open_editor("");
    // The Enter after "first" starts item "b.", the next Enter ends the list.
    type_keys(&mut app, "a.\tfirst\n\n*\tsecond");
    assert_eq!(paragraphs(&app), ["a.\tfirst", "\u{b7}\tsecond"]);
}

#[test]
fn allow_bullets_and_lists_off_disables_the_list_choices_and_auto_lists() {
    let mut app = open_editor("");
    let _ = app.update(Message::MTextListAllowed(false));
    list(&mut app, ListChoice::Numbered);
    assert!(paragraphs(&app).iter().all(|p| p.is_empty()), "the choice does nothing");
    type_keys(&mut app, "1.\tPlain");
    assert_eq!(paragraphs(&app), ["1.\tPlain"], "no auto list either");
}

#[test]
fn allow_auto_bullets_and_numbering_off_keeps_typed_markers_as_text() {
    let mut app = open_editor("");
    let _ = app.update(Message::MTextListAuto(false));
    type_keys(&mut app, "1.\tPlain");
    assert_eq!(paragraphs(&app), ["1.\tPlain"]);
    let parsed = parse_mtext(&value(&app), true);
    assert_eq!(parsed.paragraphs[0].properties.first_line_indent, None);
}

/// The frame is drawn outside the text box by a margin, so its border never covers a
/// glyph: every glyph of the laid-out text sits inside the drawn frame by the margin.
#[test]
fn the_text_starts_inside_the_drawn_frame_by_the_margin() {
    use crate::app::view::overlay::{drawn_frame, MTEXT_FRAME_MARGIN_PX};
    let app = open_editor("Item");
    let ed = app.mtext_editor.as_ref().expect("editor open");
    assert!(!ed.glyph_boxes.is_empty(), "the preview lays out the text");
    let text_box = ed.frame();
    // A margin of 3 px at 0.05 units per px.
    let margin = f64::from(MTEXT_FRAME_MARGIN_PX) * 0.05;
    let border = drawn_frame(text_box, margin);
    assert!((text_box.left - border.left - margin).abs() < 1e-12, "the border is outside the box");
    assert!((border.top - text_box.top - margin).abs() < 1e-12);
    for item in &ed.glyph_boxes {
        let [l, b, r, t] = item.local.map(f64::from);
        assert!(l >= border.left + margin - 1e-6, "glyph left {l} clears the border {}", border.left);
        assert!(r <= border.right - margin + 1e-6, "glyph right {r} clears the right border");
        assert!(b >= border.bottom + margin - 1e-6, "glyph bottom {b} clears the bottom border");
        assert!(t <= border.top - margin + 1e-6, "glyph top {t} clears the top border");
    }
}
