//! U6: the command-line (dash) forms of STYLE, DIMSTYLE, UNITS and OSNAP, and
//! -LA. Each answer is typed one keystroke at a time through the messages the
//! window sends, then Enter, the way a person types.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{refused, succeeds};
use crate::snap::SnapType;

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

/// Types one line and presses Enter on it (an empty line is a bare Enter).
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

fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

#[test]
fn dash_la_runs_layer_and_la_is_the_layer_alias() {
    let mut app = app();
    assert_eq!(app.resolve_alias("LA").as_deref(), Some("LAYER"));
    run_line(&mut app, "-LA");
    assert_eq!(active_name(&app), Some("LAYER"), "error: {}", error(&app));
    assert!(prompt(&app).starts_with("LAYER  Enter an option"), "{}", prompt(&app));
}

#[test]
fn dash_style_makes_a_new_style_current_from_each_answer() {
    let mut app = app();
    run_line(&mut app, "-STYLE");
    assert!(prompt(&app).starts_with("STYLE  Enter name"), "{}", prompt(&app));
    run_line(&mut app, "U6 Wide");
    run_line(&mut app, "txt");
    run_line(&mut app, "0");
    run_line(&mut app, "0.8");
    run_line(&mut app, "15");
    run_line(&mut app, "Y");
    run_line(&mut app, "N");
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    let doc = &app.tabs[app.active_tab].scene.document;
    let style = doc.text_styles.get("U6 Wide").expect("the style was created");
    assert_eq!(style.font_file, "txt");
    assert_eq!(style.height, 0.0);
    assert!((style.width_factor - 0.8).abs() < 1e-12, "width {}", style.width_factor);
    assert!((style.oblique_angle.to_degrees() - 15.0).abs() < 1e-9);
    assert!(style.flags.backward && !style.flags.upside_down);
    assert_eq!(doc.header.current_text_style_name, "U6 Wide");
}

#[test]
fn dash_style_enter_on_every_prompt_keeps_an_existing_style() {
    let mut app = app();
    let before = app.tabs[app.active_tab]
        .scene
        .document
        .text_styles
        .get("Standard")
        .cloned()
        .expect("Standard exists");
    run_line(&mut app, "-STYLE");
    run_line(&mut app, "Standard");
    for _ in 0..6 {
        run_line(&mut app, "");
    }
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    let doc = &app.tabs[app.active_tab].scene.document;
    assert_eq!(doc.text_styles.get("Standard"), Some(&before));
    assert_eq!(doc.header.current_text_style_name, "Standard");
}

#[test]
fn dash_style_refuses_a_width_factor_out_of_range_and_keeps_its_prompt() {
    let mut app = app();
    run_line(&mut app, "-STYLE");
    run_line(&mut app, "U6Narrow");
    run_line(&mut app, "txt");
    run_line(&mut app, "0");
    run_line(&mut app, "0");
    assert!(error(&app).contains("width"), "error: {}", error(&app));
    assert!(prompt(&app).starts_with("STYLE  Width factor"), "{}", prompt(&app));
    let doc = &app.tabs[app.active_tab].scene.document;
    assert!(doc.text_styles.get("U6Narrow").is_none(), "nothing is created before the last answer");
}

#[test]
fn dash_dimstyle_save_restore_and_status_run_from_the_option_prompt() {
    let mut app = app();
    run_line(&mut app, "-DIMSTYLE");
    assert!(
        prompt(&app).starts_with("DIMSTYLE  Enter a dimension style option"),
        "{}",
        prompt(&app)
    );
    run_line(&mut app, "SAVE");
    run_line(&mut app, "U6DS");
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    assert_eq!(
        app.tabs[app.active_tab].scene.document.header.current_dimstyle_name,
        "U6DS"
    );
    // Saving under an existing name replaces that style with the current settings.
    // A typed Space at a bare prompt submits the word before it, so the inline
    // DIMSTYLE SET is run as a whole line through the same runner the scripts use.
    succeeds(&mut app, |a| a.run_command_line("DIMSTYLE SET U6DS dimtxt 7"));
    assert_eq!(
        app.tabs[app.active_tab].scene.document.dim_styles.get("U6DS").map(|s| s.dimtxt),
        Some(7.0),
        "history: {}",
        history(&app)
    );
    run_line(&mut app, "-DIMSTYLE");
    run_line(&mut app, "SAVE");
    run_line(&mut app, "Standard");
    let doc = &app.tabs[app.active_tab].scene.document;
    assert_eq!(doc.dim_styles.get("Standard").map(|s| s.dimtxt), Some(7.0), "history: {}", history(&app));
    assert_eq!(doc.header.current_dimstyle_name, "Standard");
    run_line(&mut app, "-DIMSTYLE");
    run_line(&mut app, "STATUS");
    assert!(history(&app).contains("DIMTXT"), "STATUS lists the variables");
    assert!(history(&app).contains("7.0000"), "STATUS shows the saved DIMTXT");
}

#[test]
fn dash_dimstyle_refuses_an_unknown_restore_name_and_keeps_its_prompt() {
    let mut app = app();
    run_line(&mut app, "-DIMSTYLE");
    run_line(&mut app, "RESTORE");
    assert!(prompt(&app).starts_with("DIMSTYLE  Enter a dimension style name"), "{}", prompt(&app));
    run_line(&mut app, "NoSuch");
    // A SingleToken answer arrives upper-cased, so the message is compared the same way.
    assert!(error(&app).to_uppercase().contains("NOSUCH"), "error: {}", error(&app));
    assert!(prompt(&app).starts_with("DIMSTYLE  Enter a dimension style name"), "{}", prompt(&app));
}

#[test]
fn dash_dimstyle_list_takes_a_wildcard_pattern() {
    let mut app = app();
    run_line(&mut app, "-DIMSTYLE");
    run_line(&mut app, "?");
    run_line(&mut app, "Stan*");
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    assert!(history(&app).contains("DimStyles: Standard("), "{}", history(&app));
    assert!(!history(&app).contains("U6"), "{}", history(&app));
}

#[test]
fn dash_units_sets_the_six_unit_variables() {
    let mut app = app();
    run_line(&mut app, "-UNITS");
    assert!(prompt(&app).starts_with("UNITS  Report format"), "{}", prompt(&app));
    run_line(&mut app, "3");
    run_line(&mut app, "2");
    run_line(&mut app, "3");
    run_line(&mut app, "1");
    run_line(&mut app, "90");
    run_line(&mut app, "Y");
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    let header = &app.tabs[app.active_tab].scene.document.header;
    assert_eq!(header.linear_unit_format, 3, "LUNITS");
    assert_eq!(header.linear_unit_precision, 2, "LUPREC");
    assert_eq!(header.angular_unit_format, 2, "AUNITS: choice 3 is Grads");
    assert_eq!(header.angular_unit_precision, 1, "AUPREC");
    assert!((header.angle_base - std::f64::consts::FRAC_PI_2).abs() < 1e-12, "ANGBASE");
    assert_eq!(header.angle_direction, 1, "ANGDIR");
}

#[test]
fn dash_units_refuses_a_precision_out_of_range_and_keeps_its_prompt() {
    let mut app = app();
    run_line(&mut app, "-UNITS");
    run_line(&mut app, "");
    run_line(&mut app, "9");
    assert!(error(&app).contains("0 to 8"), "error: {}", error(&app));
    assert!(prompt(&app).starts_with("UNITS  Digits"), "{}", prompt(&app));
}

#[test]
fn dash_osnap_sets_the_running_modes_the_list_names() {
    let mut app = app();
    run_line(&mut app, "-OSNAP");
    assert!(prompt(&app).starts_with("OSNAP  Enter list"), "{}", prompt(&app));
    run_line(&mut app, "END,MID,CEN");
    assert!(active_name(&app).is_none(), "error: {}", error(&app));
    assert_eq!(app.snapper.enabled.len(), 3);
    assert!(app.snapper.enabled.contains(&SnapType::Endpoint));
    assert!(app.snapper.enabled.contains(&SnapType::Midpoint));
    assert!(app.snapper.enabled.contains(&SnapType::Center));
    assert!(app.snapper.snap_enabled);
    assert_eq!(app.tabs[app.active_tab].scene.document.header.object_snap_mode, 7);

    run_line(&mut app, "-OSNAP");
    run_line(&mut app, "NONE");
    assert!(app.snapper.enabled.is_empty());
    assert_eq!(app.tabs[app.active_tab].scene.document.header.object_snap_mode, 0);

    run_line(&mut app, "-OSNAP");
    run_line(&mut app, "GCEN,APPINT");
    assert!(app.snapper.enabled.contains(&SnapType::GeometricCenter));
    assert!(app.snapper.enabled.contains(&SnapType::ApparentIntersection));
    assert_eq!(app.tabs[app.active_tab].scene.document.header.object_snap_mode, 1024 + 2048);

    run_line(&mut app, "-OSNAP");
    run_line(&mut app, "OFF");
    assert!(app.snapper.enabled.is_empty(), "OFF clears the list as AutoCAD does");
}

#[test]
fn dash_osnap_refuses_an_unknown_mode_and_keeps_its_prompt() {
    let mut app = app();
    run_line(&mut app, "-OSNAP");
    run_line(&mut app, "END,BOGUS");
    assert!(error(&app).contains("BOGUS"), "error: {}", error(&app));
    assert!(prompt(&app).starts_with("OSNAP  Enter list"), "{}", prompt(&app));
}

/// -PLOT asks its first prompt instead of refusing; no dialog opens until the
/// flow ends (CD1-016).
#[test]
fn dash_plot_asks_its_first_prompt_and_opens_no_dialog() {
    let mut app = app();
    run_line(&mut app, "-PLOT");
    assert!(prompt(&app).starts_with("PLOT  Detailed plot configuration?"), "{}", prompt(&app));
    assert_eq!(active_name(&app), Some("PLOT"));
    assert!(app.active_modal.is_none(), "no plot dialog opened");
}


/// `STYLE SET <name>` makes the named style current, as -STYLE and the STYLE dialog
/// do: the name is matched without case, spaces are kept, and TEXT shows it.
#[test]
fn style_set_makes_the_named_style_current_and_text_shows_it() {
    let mut app = app();
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .text_styles
        .add(codec::tables::TextStyle::new("My Style"))
        .expect("style added");
    succeeds(&mut app, |a| a.run_command_line("STYLE SET my style"));
    assert!(error(&app).is_empty(), "error: {}", error(&app));
    assert_eq!(app.tabs[i].scene.document.header.current_text_style_name, "My Style");
    assert!(
        app.command_line.history_plain_text().contains("Current text style: My Style"),
        "{}",
        app.command_line.history_plain_text()
    );
    run_line(&mut app, "TEXT");
    assert!(prompt(&app).contains("Current style: My Style"), "{}", prompt(&app));
}

/// An unknown name is refused by name, and the current style does not change.
#[test]
fn style_set_refuses_an_unknown_name_by_name_and_changes_nothing() {
    let mut app = app();
    let i = app.active_tab;
    let before = app.tabs[i].scene.document.header.current_text_style_name.clone();
    refused(&mut app, "STYLE: style 'Nosuch Style' not found.", |a| {
        a.run_command_line("STYLE SET Nosuch Style")
    });
    assert!(error(&app).contains("Nosuch Style"), "{}", error(&app));
    assert_eq!(app.tabs[i].scene.document.header.current_text_style_name, before);
}
