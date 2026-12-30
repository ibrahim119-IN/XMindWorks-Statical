//! T6-L2b: the layout tab's right-click menu and the Move or Copy and From
//! Template actions, driven through the app's messages and the LAYOUT owners.
use super::t6l2_layout_tests::{app_with_units, history, layout_names};
use super::{Message, ModalKind, OpenCADStudio};
use crate::command::StepInput;
use crate::ui::statusbar::{
    layout_menu_message, layout_tab_menu_rows, previous_layout_tab, LayoutMenuAction, LayoutMenuRow,
};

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

/// A drawing with paper layouts `A`, `B`, `C` in that tab order. A new drawing's
/// own `Layout1` is deleted first, so the tests see only their three.
fn three_layouts() -> OpenCADStudio {
    let mut app = app_with_units(4);
    run(&mut app, "LAYOUT", &["D", "Layout1"]);
    for name in ["A", "B", "C"] {
        run(&mut app, "LAYOUT", &["N", name]);
    }
    app
}

fn labels(rows: &[LayoutMenuRow]) -> Vec<&'static str> {
    rows.iter()
        .filter_map(|row| match row {
            LayoutMenuRow::Item(label, _) => Some(*label),
            LayoutMenuRow::Separator => None,
        })
        .collect()
}

#[test]
fn the_tab_menu_lists_autocads_rows_in_order_with_separators() {
    let rows = layout_tab_menu_rows("A", "Model");
    assert_eq!(
        labels(&rows),
        vec![
            "New Layout",
            "From Template...",
            "Delete",
            "Rename",
            "Move or Copy...",
            "Select All Layouts",
            "Activate Previous Layout",
            "Activate Model Tab",
            "Page Setup Manager...",
            "Plot...",
            "Publish Selected Layouts",
            "Hide Layout and Model Tabs",
        ]
    );
    assert_eq!(
        rows.iter()
            .filter(|row| **row == LayoutMenuRow::Separator)
            .count(),
        4
    );
}

#[test]
fn the_tab_menu_rows_carry_the_layout_they_were_opened_on() {
    let rows = layout_tab_menu_rows("B", "A");
    assert!(rows.contains(&LayoutMenuRow::Item(
        "Delete",
        LayoutMenuAction::Delete("B".to_string())
    )));
    assert!(rows.contains(&LayoutMenuRow::Item(
        "Move or Copy...",
        LayoutMenuAction::MoveOrCopy("B".to_string())
    )));
    assert!(rows.contains(&LayoutMenuRow::Item(
        "Activate Previous Layout",
        LayoutMenuAction::ActivatePrevious("A".to_string())
    )));
}

#[test]
fn each_tab_menu_action_sends_the_message_its_owner_handles() {
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::NewLayout),
        Message::LayoutCreate
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::FromTemplate),
        Message::LayoutFromTemplate
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::Delete("A".to_string())),
        Message::LayoutDelete(name) if name == "A"
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::Rename("A".to_string())),
        Message::LayoutRenameStart(name) if name == "A"
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::MoveOrCopy("A".to_string())),
        Message::LayoutMoveCopyOpen(name) if name == "A"
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::ActivateModel),
        Message::LayoutSwitch(name) if name == "Model"
    ));
    assert!(matches!(
        layout_menu_message(LayoutMenuAction::HideTabs),
        Message::ToggleLayoutTabs
    ));
}

#[test]
fn move_or_copy_moves_a_layout_before_another_one() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("C".to_string()));
    assert_eq!(app.active_modal, Some(ModalKind::MoveOrCopyLayout));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("A".to_string())));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(app.active_modal, None, "OK closes the dialog");
    assert_eq!(paper_names(&app), vec!["C", "A", "B"]);
}

#[test]
fn move_or_copy_to_the_end_moves_the_layout_last() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("A".to_string()));
    let _ = app.update(Message::LayoutMoveCopyBefore(None));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(paper_names(&app), vec!["B", "C", "A"]);
}

#[test]
fn move_or_copy_with_create_a_copy_adds_the_copy_before_the_target() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("A".to_string()));
    let _ = app.update(Message::LayoutMoveCopyCopy(true));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("B".to_string())));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(paper_names(&app), vec!["A", "A (2)", "B", "C"]);
    assert!(history(&app).contains("Layout \"A\" copied to \"A (2)\"."));
}

#[test]
fn a_move_before_the_layout_itself_changes_nothing_and_takes_no_undo_step() {
    let mut app = three_layouts();
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();
    let _ = app.update(Message::LayoutMoveCopyOpen("B".to_string()));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("B".to_string())));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(paper_names(&app), vec!["A", "B", "C"]);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
}

#[test]
fn a_move_takes_one_undo_step() {
    let mut app = three_layouts();
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();
    let _ = app.update(Message::LayoutMoveCopyOpen("C".to_string()));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("A".to_string())));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
}

#[test]
fn a_copy_takes_one_undo_step_for_the_copy_and_its_placement() {
    let mut app = three_layouts();
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();
    let _ = app.update(Message::LayoutMoveCopyOpen("A".to_string()));
    let _ = app.update(Message::LayoutMoveCopyCopy(true));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("B".to_string())));
    let _ = app.update(Message::LayoutMoveCopyOk);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
}

#[test]
fn cancel_leaves_the_tab_order_as_it_was() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("C".to_string()));
    let _ = app.update(Message::LayoutMoveCopyBefore(Some("A".to_string())));
    let _ = app.update(Message::LayoutMoveCopyCancel);
    assert_eq!(app.active_modal, None);
    assert!(app.layout_move_copy.is_none());
    assert_eq!(paper_names(&app), vec!["A", "B", "C"]);
}

#[test]
fn move_or_copy_of_a_missing_layout_is_refused_without_a_dialog() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("Nope".to_string()));
    assert_eq!(app.active_modal, None);
    assert!(history(&app).contains("Layout \"Nope\" does not exist."));
}

#[test]
fn move_or_copy_of_the_model_tab_is_refused() {
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutMoveCopyOpen("Model".to_string()));
    assert_eq!(app.active_modal, None);
    assert!(history(&app).contains("Cannot move the Model layout."));
}

#[test]
fn activate_previous_layout_is_the_tab_on_the_left_or_model_for_the_first() {
    let paper = vec!["A".to_string(), "B".to_string(), "C".to_string()];
    assert_eq!(previous_layout_tab(&paper, "C"), "B");
    assert_eq!(previous_layout_tab(&paper, "A"), "Model");

    // The menu row sends that layout, and the switch makes it current.
    let mut app = three_layouts();
    let _ = app.update(Message::LayoutSwitch("C".to_string()));
    let previous = previous_layout_tab(&paper_names(&app), "C");
    let _ = app.update(Message::LayoutSwitch(previous));
    assert_eq!(app.tabs[app.active_tab].scene.current_layout, "B");
}

#[test]
fn from_template_asks_the_names_of_the_picked_template() {
    // A template is a drawing with a layout of its own name.
    let mut source = app_with_units(4);
    run(&mut source, "LAYOUT", &["N", "T6TPL"]);
    let path = crate::test_temp::TempPath::new("t6l2b-template.dwg");
    crate::io::save(&source.tabs[source.active_tab].scene.document, &path)
        .expect("the template is written");

    let mut app = three_layouts();
    let _ = app.update(Message::LayoutFromTemplatePicked(Some(path.to_path_buf())));
    assert_eq!(
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt()),
        Some("LAYOUT Enter layout name(s) or [?]:".to_string()),
    );
    // The import reads the template again, so the file goes after it.
    feed(&mut app, &["T6TPL"]);
    let _ = std::fs::remove_file(&path);
    assert!(
        paper_names(&app).contains(&"T6TPL".to_string()),
        "{:?}\n{}",
        paper_names(&app),
        history(&app)
    );
}

#[test]
fn a_cancelled_from_template_pick_changes_nothing() {
    let mut app = three_layouts();
    let before = paper_names(&app);
    let _ = app.update(Message::LayoutFromTemplatePicked(None));
    assert_eq!(paper_names(&app), before);
}
