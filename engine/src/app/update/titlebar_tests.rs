//! UI4-2: the title row (application button and menu, Quick Access Toolbar, title)
//! and the custom title bar messages. Each control is driven through the real
//! view (iced simulator) and the real `update`: it must send the command or
//! message it sent before the title row existed.

use std::path::PathBuf;

use iced::widget::Id;
use iced::Size;
use iced_test::core::Settings;
use iced_test::simulator::Simulator;

use crate::app::test_outcome::succeeds;
use crate::app::{Message, ModalKind, OpenCADStudio, PendingClose};
use crate::command::StepInput;
use crate::ui::titlebar::{self, ChromeAction, QatItem, QAT};
use glam::DVec3;

fn app_ui(app: &OpenCADStudio) -> Simulator<'_, Message> {
    Simulator::with_size(
        Settings::default(),
        Size::new(1400.0, 900.0),
        app.view_main(),
    )
}

/// The messages a click on the widget with `id` sends in the real app view,
/// or `None` when no such widget is laid out.
fn clicked(app: &OpenCADStudio, id: &'static str) -> Option<Vec<Message>> {
    let mut ui = app_ui(app);
    ui.click(Id::new(id)).ok()?;
    Some(ui.into_messages().collect())
}

/// Opens a drawing tab, makes it the active tab, and returns its index.
fn open_drawing(app: &mut OpenCADStudio) -> usize {
    app.push_test_document();
    app.active_tab = app.tabs.len() - 1;
    app.active_tab
}

fn sends_command(messages: &[Message], command: &str) -> bool {
    messages
        .iter()
        .any(|m| matches!(m, Message::Command(c) if c == command))
}

fn runs_command_from_menu(messages: &[Message], command: &str) -> bool {
    messages.iter().any(|m| match m {
        Message::AppMenuRun(inner) => {
            matches!(inner.as_ref(), Message::Command(c) if c == command)
        }
        _ => false,
    })
}

#[test]
fn quick_access_toolbar_lists_its_seven_items_in_order() {
    let labels: Vec<&str> = QAT
        .iter()
        .map(|item| match item {
            QatItem::Command { label, .. } => *label,
            QatItem::Undo => "Undo",
            QatItem::Redo => "Redo",
        })
        .collect();
    assert_eq!(
        labels,
        ["New", "Open", "Save", "Save As", "Plot", "Undo", "Redo"]
    );
}

#[test]
fn quick_access_buttons_send_the_commands_they_sent_before() {
    let app = OpenCADStudio::new_for_test();
    for (id, command) in [
        ("tb-qat-qnew", "QNEW"),
        ("tb-qat-open", "OPEN"),
        ("tb-qat-save", "SAVE"),
        ("tb-qat-saveas", "SAVEAS"),
        ("tb-qat-print", "PRINT"),
    ] {
        let messages = clicked(&app, id).unwrap_or_else(|| panic!("{id} is not in the title row"));
        assert!(
            sends_command(&messages, command),
            "{id} did not send Command({command}): {messages:?}"
        );
    }
}

#[test]
fn quick_access_undo_and_redo_send_their_messages_only_when_steps_exist() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);

    let idle = clicked(&app, "tb-qat-undo").expect("undo is in the title row");
    assert!(
        !idle.iter().any(|m| matches!(m, Message::Undo)),
        "undo with no steps must not send Undo"
    );

    // A real edit: one line, drawn the way the history tests draw it.
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0)))
    });
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::Point(DVec3::new(10.0, 10.0, 0.0)))
    });
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
    let i = app.active_tab;
    assert!(
        !app.tabs[i].history.undo_stack.is_empty(),
        "LINE left no undo step"
    );

    let stepped = clicked(&app, "tb-qat-undo").expect("undo is in the title row");
    assert!(
        stepped.iter().any(|m| matches!(m, Message::Undo)),
        "undo with a step must send Undo"
    );
    let _ = app.update(Message::Undo);
    let after_undo = clicked(&app, "tb-qat-redo").expect("redo is in the title row");
    assert!(
        after_undo.iter().any(|m| matches!(m, Message::Redo)),
        "redo with a step to redo must send Redo"
    );
}

#[test]
fn app_button_opens_the_menu_on_the_start_tab_too() {
    let mut app = OpenCADStudio::new_for_test();
    assert!(app.tabs[app.active_tab].is_start);
    let messages = clicked(&app, "tb-app-button").expect("app button is in the title row");
    assert!(
        messages.iter().any(|m| matches!(m, Message::AppMenuToggle)),
        "{messages:?}"
    );
    let _ = app.update(Message::AppMenuToggle);
    assert!(app.app_menu_open);
    let _ = app.update(Message::AppMenuToggle);
    assert!(!app.app_menu_open);
}

#[test]
fn app_menu_rows_send_the_commands_the_menu_lists() {
    let mut app = OpenCADStudio::new_for_test();
    open_drawing(&mut app);
    app.app_menu_open = true;
    for (id, command) in [
        ("tb-menu-new", "QNEW"),
        ("tb-menu-open", "OPEN"),
        ("tb-menu-save", "SAVE"),
        ("tb-menu-saveas", "SAVEAS"),
        ("tb-menu-export", "EXPORT"),
        ("tb-menu-plot", "PLOT"),
        ("tb-menu-publish", "PUBLISH"),
        ("tb-menu-close", "CLOSE"),
        ("tb-menu-exit", "EXIT"),
    ] {
        assert!(
            crate::command::is_registered_command(command),
            "{command} is not a registered command"
        );
        let messages = clicked(&app, id).unwrap_or_else(|| panic!("{id} is not in the app menu"));
        assert!(
            runs_command_from_menu(&messages, command),
            "{id} did not run {command}: {messages:?}"
        );
    }
    let messages = clicked(&app, "tb-menu-options").expect("Options is in the app menu");
    assert!(
        messages
            .iter()
            .any(|m| matches!(m, Message::AppMenuRun(inner) if matches!(inner.as_ref(), Message::OptionsOpen))),
        "{messages:?}"
    );
}

#[test]
fn choosing_a_menu_row_closes_the_menu_before_it_runs() {
    let mut app = OpenCADStudio::new_for_test();
    app.app_menu_open = true;
    let _ = app.update(Message::AppMenuRun(Box::new(Message::Command(
        "QNEW".to_string(),
    ))));
    assert!(!app.app_menu_open);
}

#[test]
fn exit_from_the_app_menu_goes_through_the_unsaved_guard() {
    let mut app = OpenCADStudio::new_for_test();
    app.main_window = Some(iced::window::Id::unique());
    let i = open_drawing(&mut app);
    app.tabs[i].dirty = true;

    let task = app.update(Message::AppMenuRun(Box::new(Message::Command(
        "EXIT".to_string(),
    ))));
    // The dirty drawing must stop the close: the unsaved prompt opens and the
    // app does not exit (exit is an iced runtime action, which the headless
    // driver reports as an error). The error is ignored on purpose.
    let _ = app.drive_headless_task(task);
    assert!(
        matches!(app.pending_close, Some(PendingClose::Quit)),
        "Exit did not stop at the unsaved-changes guard"
    );
    assert!(matches!(app.active_modal, Some(ModalKind::Unsaved)));
}

#[test]
fn recent_documents_in_the_app_menu_send_the_open_path() {
    let mut app = OpenCADStudio::new_for_test();
    let path = PathBuf::from("L:/Drawings/Plan-A.dwg");
    app.recent_files = vec![path.clone()];
    app.app_menu_open = true;

    let messages = clicked(&app, "tb-menu-recent-0").expect("recent row is in the menu");
    assert!(
        messages.iter().any(|m| matches!(
            m,
            Message::AppMenuRun(inner)
                if matches!(inner.as_ref(), Message::OpenRecent(p) if *p == path)
        )),
        "{messages:?}"
    );
    let mut ui = app_ui(&app);
    assert!(
        ui.find("Plan-A.dwg").is_ok(),
        "recent file is not listed by name"
    );
}

#[test]
fn title_row_stays_without_title_text_when_clean_screen_hides_the_ribbon() {
    let mut app = OpenCADStudio::new_for_test();
    open_drawing(&mut app);
    {
        let mut ui = app_ui(&app);
        assert!(ui.find("Home").is_ok(), "ribbon tabs are missing");
    }
    assert!(clicked(&app, "tb-app-button").is_some(), "no title row");
    app.clean_screen = true;
    let mut ui = app_ui(&app);
    assert!(
        ui.find("Home").is_err(),
        "clean screen must hide the ribbon tabs"
    );
    assert!(
        clicked(&app, "tb-app-button").is_some(),
        "clean screen must keep the title row"
    );
}

#[test]
fn native_title_row_has_no_title_text_because_the_os_title_bar_shows_it() {
    assert_eq!(titlebar::title_text(false, Some("Drawing1")), None);
    assert_eq!(titlebar::title_text(false, None), None);
    let mut app = OpenCADStudio::new_for_test();
    open_drawing(&mut app);
    let mut ui = app_ui(&app);
    assert!(
        ui.find("TYREX CAD 2027").is_err(),
        "the title row repeats the window title"
    );
}

#[test]
fn custom_title_row_shows_the_display_title_once_with_its_separator() {
    assert_eq!(
        titlebar::title_text(true, Some("Plan.dwg")).as_deref(),
        Some("TYREX CAD 2027 - Plan.dwg")
    );
    assert_eq!(
        titlebar::title_text(true, None).as_deref(),
        Some("TYREX CAD 2027")
    );
}

#[test]
fn custom_title_row_text_is_the_window_title_of_a_clean_drawing() {
    let mut app = OpenCADStudio::new_for_test();
    let i = open_drawing(&mut app);
    app.tabs[i].dirty = false;
    let name = app.tabs[i].tab_display_name();
    assert_eq!(
        titlebar::title_text(true, Some(&name)).as_deref(),
        Some(app.window_title().as_str())
    );
}

#[test]
fn quick_access_is_not_part_of_the_ribbon_tab_row() {
    let app = OpenCADStudio::new_for_test();
    let mut ribbon = Simulator::with_size(
        Settings::default(),
        Size::new(1400.0, 900.0),
        app.ribbon.view(false, true, false),
    );
    assert!(
        ribbon.click(Id::new("tb-qat-qnew")).is_err(),
        "the ribbon tab row still carries the Quick Access Toolbar"
    );
}

#[test]
fn window_title_names_the_product_and_marks_unsaved_drawings() {
    let mut app = OpenCADStudio::new_for_test();
    let i = open_drawing(&mut app);
    app.tabs[i].dirty = false;
    assert!(app.window_title().starts_with("TYREX CAD 2027 - "));
    app.tabs[i].dirty = true;
    assert!(app.window_title().starts_with("● TYREX CAD 2027 - "));
    assert!(!app.window_title().contains("Open CAD Studio"));
}

/// The first runtime action a task produces. Window tasks are runtime actions,
/// which the headless driver cannot run, so the test reads them here.
fn first_action(task: iced::Task<Message>) -> Option<iced_runtime::Action<Message>> {
    use iced::futures::StreamExt;
    let mut stream = iced_runtime::task::into_stream(task)?;
    iced::futures::executor::block_on(stream.next())
}

#[test]
fn custom_title_bar_chrome_sends_the_matching_window_task() {
    use iced_runtime::window::Action as WindowAction;
    let mut app = OpenCADStudio::new_for_test();
    let window = iced::window::Id::unique();
    app.main_window = Some(window);
    for action in [
        ChromeAction::Drag,
        ChromeAction::ToggleMaximize,
        ChromeAction::Minimize,
        ChromeAction::Resize(iced::window::Direction::East),
    ] {
        let task = app.update(Message::TitleBarChrome(action));
        let matched = match (action, first_action(task)) {
            (ChromeAction::Drag, Some(iced_runtime::Action::Window(WindowAction::Drag(w)))) => {
                w == window
            }
            (
                ChromeAction::ToggleMaximize,
                Some(iced_runtime::Action::Window(WindowAction::ToggleMaximize(w))),
            ) => w == window,
            (
                ChromeAction::Minimize,
                Some(iced_runtime::Action::Window(WindowAction::Minimize(w, true))),
            ) => w == window,
            (
                ChromeAction::Resize(_),
                Some(iced_runtime::Action::Window(WindowAction::DragResize(w, _))),
            ) => w == window,
            _ => false,
        };
        assert!(matched, "{action:?} did not send its window task");
    }
}

#[test]
fn custom_title_bar_close_goes_through_the_unsaved_guard() {
    let mut app = OpenCADStudio::new_for_test();
    app.main_window = Some(iced::window::Id::unique());
    let i = open_drawing(&mut app);
    app.tabs[i].dirty = true;
    let task = app.update(Message::TitleBarChrome(ChromeAction::Close));
    let _ = app.drive_headless_task(task);
    assert!(matches!(app.pending_close, Some(PendingClose::Quit)));
    assert!(matches!(app.active_modal, Some(ModalKind::Unsaved)));
}

#[test]
fn escape_closes_the_application_menu_and_keeps_a_running_command() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    assert_eq!(app.active_command_name_for_test(), Some("LINE"));

    let _ = app.update(Message::AppMenuToggle);
    assert!(app.app_menu_open);

    let _ = app.update(Message::CommandEscape);
    assert!(
        !app.app_menu_open,
        "Escape did not close the application menu"
    );
    assert_eq!(
        app.active_command_name_for_test(),
        Some("LINE"),
        "closing the menu with Escape cancelled the running command"
    );

    // With the menu closed, Escape cancels the command as it always has.
    let _ = app.update(Message::CommandEscape);
    assert_eq!(app.active_command_name_for_test(), None);
}

#[test]
fn tyrex_mark_is_a_literal_brand_asset_outside_the_icon_set() {
    let mark = include_str!("../../../assets/brand/tyrex_mark.svg");
    assert!(
        mark.contains("#FFB020"),
        "the tile is not the literal amber"
    );
    assert!(mark.contains("#14110A"), "the mark is not the literal dark");
    assert!(
        !mark.contains("#6db7ed"),
        "the mark uses the themed accent token"
    );
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    assert!(
        !root.join("assets/icons/ui/tyrex_mark.svg").exists(),
        "the brand mark is still in the themed icon set"
    );
}

#[test]
fn window_keeps_its_decorations_until_custom_title_bar_is_verified() {
    assert!(!titlebar::CUSTOM_TITLE_BAR);
    assert!(titlebar::decorations());
}
