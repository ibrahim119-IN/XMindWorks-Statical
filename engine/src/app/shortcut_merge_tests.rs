//! Shipped shortcut bindings that a saved table predates: each later default
//! is merged into the table once, never over a binding the user has, and a
//! default the user deleted stays deleted across saves.

use super::config::AppConfig;
use super::{Message, OpenCADStudio};

/// The chord the shipped table binds to `action`.
fn shipped_chord(action: &str) -> String {
    crate::app::shortcuts::default_bindings()
        .into_iter()
        .find(|(_, bound)| bound == action)
        .map(|(chord, _)| chord)
        .expect("the shipped table binds this action")
}

/// The shipped table without the bindings introduced after the first saved
/// tables: what a settings file written before they existed holds.
fn legacy_bindings() -> std::collections::BTreeMap<String, String> {
    const LATER: [&str; 4] = [
        "ISOPLANE",
        "COMMANDLINETOGGLE",
        "ADCENTERTOGGLE",
        "TOOLPALETTESTOGGLE",
    ];
    crate::app::shortcuts::default_bindings()
        .into_iter()
        .filter(|(_, action)| !LATER.contains(&action.as_str()))
        .collect()
}

/// Write the config to JSON and read it back, as the settings file does.
fn round_trip(app: &OpenCADStudio) -> AppConfig {
    let json = serde_json::to_string(&app.current_config()).expect("config serializes");
    serde_json::from_str(&json).expect("config reads back")
}

#[test]
fn a_saved_table_without_ctrl_2_gets_the_design_center_toggle_and_it_runs() {
    let chord = shipped_chord("ADCENTERTOGGLE");
    let mut cfg = AppConfig::default();
    cfg.shortcuts.bindings.remove(&chord);
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(cfg);
    assert_eq!(app.shortcut_action(&chord), Some("ADCENTERTOGGLE"));
    assert!(app
        .current_config()
        .shortcuts
        .merged_defaults
        .contains(&chord));

    let before = app.show_design_center;
    let _ = app.update(Message::ShortcutPressed(chord));
    assert_ne!(
        app.show_design_center, before,
        "the merged chord toggles the palette"
    );
}

#[test]
fn a_legacy_settings_file_gets_every_later_default_it_lacks() {
    let mut cfg = AppConfig::default();
    cfg.shortcuts.bindings = legacy_bindings();
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(cfg);
    for action in [
        "ISOPLANE",
        "COMMANDLINETOGGLE",
        "ADCENTERTOGGLE",
        "TOOLPALETTESTOGGLE",
    ] {
        let chord = shipped_chord(action);
        assert_eq!(
            app.shortcut_action(&chord),
            Some(action),
            "{action} is merged"
        );
    }
}

#[test]
fn a_chord_the_user_bound_is_never_overridden_by_a_later_default() {
    let chord = shipped_chord("ADCENTERTOGGLE");
    let mut cfg = AppConfig::default();
    cfg.shortcuts.bindings.remove(&chord);
    cfg.shortcuts.bindings.insert(chord.clone(), "LINE".into());
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(cfg);
    assert_eq!(app.shortcut_action(&chord), Some("LINE"));
    assert!(
        app.current_config().shortcuts.merged_defaults.contains(&chord),
        "the chord is decided, so a later deletion of the user's binding does not bring the default back"
    );
}

#[test]
fn a_later_default_the_user_deleted_stays_deleted_across_saves() {
    let chord = shipped_chord("ADCENTERTOGGLE");
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(AppConfig::default());
    // The first save writes the table with the decided chords. The user then
    // deletes Ctrl+2 from the table and saves again.
    let mut saved = round_trip(&app);
    saved.shortcuts.bindings.remove(&chord);
    let mut restarted = OpenCADStudio::new_for_test();
    restarted.apply_config(saved);
    assert_eq!(restarted.shortcut_action(&chord), None);
    let again = round_trip(&restarted);
    let mut third = OpenCADStudio::new_for_test();
    third.apply_config(again);
    assert_eq!(
        third.shortcut_action(&chord),
        None,
        "the deleted default is not re-added"
    );
}

#[test]
fn defaults_outside_the_later_set_are_not_re_added_once_deleted() {
    let mut cfg = AppConfig::default();
    cfg.shortcuts.bindings.remove("F1");
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(cfg);
    assert_eq!(app.shortcut_action("F1"), None);
}
