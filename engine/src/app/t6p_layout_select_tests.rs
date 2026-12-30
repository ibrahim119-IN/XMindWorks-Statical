//! T6-P: the layout tab selection (Ctrl/Shift-click and Select All Layouts),
//! Delete of a selection after confirmation, and Publish Selected Layouts,
//! driven through the app's messages and the LAYOUT owners.

use super::t6l2_layout_tests::{app_with_units, layout_names};
use super::{Message, ModalKind, OpenCADStudio};
use crate::command::StepInput;

fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

/// The paper layouts in tab order (Model is not one).
fn paper_names(app: &OpenCADStudio) -> Vec<String> {
    layout_names(app)
        .into_iter()
        .filter(|name| name != "Model")
        .collect()
}

/// A drawing with four paper layouts A, B, C, D in tab order. The new drawing's
/// own Layout1 is deleted first, so the tests see only their four.
fn four_layouts() -> OpenCADStudio {
    let mut app = app_with_units(4);
    run(&mut app, "LAYOUT", &["D", "Layout1"]);
    for name in ["A", "B", "C", "D"] {
        run(&mut app, "LAYOUT", &["N", name]);
    }
    assert_eq!(paper_names(&app), ["A", "B", "C", "D"]);
    app
}

fn selection(app: &OpenCADStudio) -> Vec<String> {
    app.tabs[app.active_tab].layout_selection.clone()
}

/// A tab click with Ctrl held, as the user's modifier state.
fn ctrl_click(app: &mut OpenCADStudio, name: &str) {
    app.ctrl_down = true;
    let _ = app.update(Message::LayoutTabClick(name.to_string()));
    app.ctrl_down = false;
}

/// A tab click with Shift held.
fn shift_click(app: &mut OpenCADStudio, name: &str) {
    app.shift_down = true;
    let _ = app.update(Message::LayoutTabClick(name.to_string()));
    app.shift_down = false;
}

#[test]
fn a_plain_tab_click_switches_the_layout_and_clears_the_selection() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutSelectAll);
    assert_eq!(selection(&app), ["A", "B", "C", "D"]);
    let _ = app.update(Message::LayoutTabClick("B".to_string()));
    assert!(selection(&app).is_empty(), "a plain click clears the selection");
    assert_eq!(app.tabs[app.active_tab].scene.current_layout, "B");
}

#[test]
fn ctrl_click_toggles_a_tab_and_the_selection_stays_in_tab_order() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutTabClick("A".to_string()));
    ctrl_click(&mut app, "C");
    ctrl_click(&mut app, "B");
    assert_eq!(selection(&app), ["B", "C"], "in tab order, whatever the click order");
    ctrl_click(&mut app, "C");
    assert_eq!(selection(&app), ["B"], "a second Ctrl-click removes the tab");
    assert_eq!(app.tabs[app.active_tab].scene.current_layout, "A", "Ctrl-click does not switch");
}

#[test]
fn shift_click_selects_the_range_from_the_anchor_and_model_never_joins() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutTabClick("A".to_string()));
    shift_click(&mut app, "C");
    assert_eq!(selection(&app), ["A", "B", "C"]);
    shift_click(&mut app, "B");
    assert_eq!(selection(&app), ["A", "B"], "the range runs from the anchor A to B");
    ctrl_click(&mut app, "Model");
    shift_click(&mut app, "Model");
    assert_eq!(selection(&app), ["A", "B"], "Model is not a paper layout");
}

#[test]
fn select_all_layouts_selects_every_paper_layout_but_not_model() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutSelectAll);
    assert_eq!(selection(&app), paper_names(&app));
}

#[test]
fn delete_of_a_selected_tab_asks_first_and_deletes_the_selection_on_confirm() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutTabClick("A".to_string()));
    ctrl_click(&mut app, "B");
    ctrl_click(&mut app, "C");
    let _ = app.update(Message::LayoutDelete("B".to_string()));
    assert_eq!(app.active_modal, Some(ModalKind::LayoutDeleteConfirm), "confirmation first");
    assert_eq!(paper_names(&app), ["A", "B", "C", "D"], "nothing is deleted before the answer");

    let _ = app.update(Message::LayoutDeleteConfirm);
    assert_eq!(app.active_modal, None);
    assert_eq!(paper_names(&app), ["A", "D"], "the selected layouts are deleted");
    assert!(selection(&app).is_empty(), "the deleted tabs leave the selection");

    let _ = app.update(Message::Undo);
    assert_eq!(paper_names(&app), ["A", "B", "C", "D"], "one undo step restores them");
}

#[test]
fn cancelling_the_selection_delete_keeps_every_layout_and_the_selection() {
    let mut app = four_layouts();
    ctrl_click(&mut app, "A");
    ctrl_click(&mut app, "B");
    let _ = app.update(Message::LayoutDelete("A".to_string()));
    assert_eq!(app.active_modal, Some(ModalKind::LayoutDeleteConfirm));
    let _ = app.update(Message::CloseModal);
    assert_eq!(app.active_modal, None);
    assert_eq!(paper_names(&app), ["A", "B", "C", "D"]);
    assert_eq!(selection(&app), ["A", "B"]);
}

#[test]
fn delete_of_a_tab_outside_the_selection_deletes_only_that_layout_without_asking() {
    let mut app = four_layouts();
    ctrl_click(&mut app, "A");
    ctrl_click(&mut app, "B");
    let _ = app.update(Message::LayoutDelete("D".to_string()));
    assert_eq!(app.active_modal, None, "a tab outside the selection is deleted at once");
    assert_eq!(paper_names(&app), ["A", "B", "C"]);
    assert_eq!(selection(&app), ["A", "B"], "the selection is unchanged");
}

#[test]
fn renaming_a_selected_tab_keeps_it_selected_under_its_new_name() {
    let mut app = four_layouts();
    ctrl_click(&mut app, "A");
    ctrl_click(&mut app, "B");
    let _ = app.update(Message::LayoutRenameStart("B".to_string()));
    let _ = app.update(Message::LayoutRenameEdit("BEE".to_string()));
    let _ = app.update(Message::LayoutRenameCommit);
    assert_eq!(paper_names(&app), ["A", "BEE", "C", "D"]);
    assert_eq!(selection(&app), ["A", "BEE"]);
}

#[test]
fn publish_selected_layouts_puts_the_selected_layouts_in_tab_order_into_the_dialog() {
    let mut app = four_layouts();
    ctrl_click(&mut app, "A");
    ctrl_click(&mut app, "D");
    ctrl_click(&mut app, "C");
    let _ = app.update(Message::LayoutPublishSelected);
    assert_eq!(app.active_modal, Some(ModalKind::Publish));
    let sheets: Vec<&str> = app.publish.sheets.iter().map(|row| row.layout.as_str()).collect();
    assert_eq!(sheets, ["A", "C", "D"], "the sheets are the selection, in tab order");
}

#[test]
fn publish_selected_with_no_selection_says_so_and_opens_nothing() {
    let mut app = four_layouts();
    let _ = app.update(Message::LayoutPublishSelected);
    assert_eq!(app.active_modal, None);
    assert!(app.command_line.last_error.as_deref().unwrap_or_default().contains("No layouts are selected."));
}
