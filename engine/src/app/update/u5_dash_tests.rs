//! U5: the `-NAME` command-line forms, and the dash forms autocomplete offers.
//! Driven one character at a time through the messages the window sends, the
//! way a person types.
use super::{Message, OpenCADStudio};
use crate::ui::command_line::ranked_matches;
use rustc_hash::FxHashMap;

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app
}

/// Types `text` one keystroke at a time, each keystroke sending the whole field.
fn type_keys(app: &mut OpenCADStudio, text: &str) {
    for ch in text.chars() {
        let value = format!("{}{}", app.command_line.input, ch);
        let _ = app.update(Message::CommandInput(value));
    }
}

/// Types one command line and presses Enter on it.
fn run_line(app: &mut OpenCADStudio, line: &str) {
    type_keys(app, line);
    let _ = app.update(Message::CommandSubmit);
}

fn prompt(app: &OpenCADStudio) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|cmd| cmd.prompt())
        .unwrap_or_default()
}

fn active_name(app: &OpenCADStudio) -> Option<&'static str> {
    let i = app.active_tab;
    app.tabs[i].active_cmd.as_ref().map(|cmd| cmd.name())
}

fn error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

#[test]
fn dash_purge_opens_the_purge_prompt_and_la_reaches_the_names_prompt() {
    let mut app = app();
    run_line(&mut app, "-PURGE");
    assert_eq!(active_name(&app), Some("PURGE"), "error: {}", error(&app));
    assert!(
        prompt(&app).starts_with("PURGE  Enter type of unused objects"),
        "{}",
        prompt(&app)
    );
    run_line(&mut app, "LA");
    assert_eq!(
        prompt(&app),
        "PURGE  Enter name(s) to purge <*>:",
        "error: {}",
        error(&app)
    );
}

#[test]
fn dash_layer_gives_the_layer_option_prompt_not_the_layer_manager() {
    let mut app = app();
    run_line(&mut app, "-LAYER");
    assert_eq!(active_name(&app), Some("LAYER"), "error: {}", error(&app));
    assert!(
        prompt(&app).starts_with("LAYER  Enter an option"),
        "{}",
        prompt(&app)
    );
}

#[test]
fn dash_hatch_starts_the_hatch_command() {
    let mut app = app();
    run_line(&mut app, "-HATCH");
    assert_eq!(active_name(&app), Some("HATCH"), "error: {}", error(&app));
}

#[test]
fn a_dash_alias_runs_its_command_as_the_command_line_does() {
    assert_eq!(
        app().resolve_alias("L").as_deref(),
        Some("LINE"),
        "L expands"
    );
    let mut full = app();
    run_line(&mut full, "-LINE");
    assert_eq!(
        active_name(&full),
        Some("LINE"),
        "-LINE history: {}",
        full.command_line.history_plain_text()
    );
    let mut short = app();
    run_line(&mut short, "-L");
    assert_eq!(
        active_name(&short),
        Some("LINE"),
        "-L history: {}",
        short.command_line.history_plain_text()
    );
}

#[test]
fn an_unregistered_dash_name_is_refused_by_its_dash_name() {
    let mut app = app();
    run_line(&mut app, "-FOO");
    assert_eq!(error(&app), "Unknown command \"-FOO\".  Press F1 for help.");
    assert!(active_name(&app).is_none());
}

#[test]
fn autocomplete_offers_dash_forms_only_once_the_line_starts_with_a_dash() {
    let none = FxHashMap::default();
    assert!(ranked_matches("-PU", &[], &none).contains(&"-PURGE".to_string()));
    assert!(ranked_matches("-LA", &[], &none).contains(&"-LAYER".to_string()));
    assert!(
        !ranked_matches("L", &[], &none)
            .iter()
            .any(|m| m.starts_with('-')),
        "a plain L must not suggest a dash form"
    );
}

#[test]
fn every_typed_dash_form_whose_command_is_registered_is_offered() {
    let offered = crate::command::dash_form_names();
    for name in [
        "PURGE", "HATCH", "LAYER", "INSERT", "LINETYPE", "STYLE", "DIMSTYLE", "BOUNDARY", "ARRAY",
        "PLOT", "VIEW", "RENAME", "OSNAP", "UNITS", "WBLOCK", "XREF",
    ] {
        assert!(
            crate::command::is_registered_command(name),
            "{name} is not registered"
        );
        assert!(
            offered.contains(&format!("-{name}")),
            "-{name} is not offered"
        );
    }
}

/// Enter runs the highlighted suggestion when no command is active, so a dash
/// alias and a typed dash form must each be the first suggestion they name.
#[test]
fn a_dash_alias_and_a_typed_dash_form_lead_the_suggestions() {
    let aliases = app().command_line.command_aliases.clone();
    assert_eq!(
        ranked_matches("-L", &[], &aliases)
            .first()
            .map(String::as_str),
        Some("-LINE")
    );
    assert_eq!(
        ranked_matches("-LINE", &[], &aliases)
            .first()
            .map(String::as_str),
        Some("-LINE")
    );
}
