//! Editable keyboard shortcut table shared by the CUI dialog and key events.

use super::{Message, OpenCADStudio};
use iced::Task;
use rustc_hash::FxHashMap;
use std::collections::BTreeMap;

#[cfg(target_os = "macos")]
const ACCEL: &str = "CMD";
#[cfg(not(target_os = "macos"))]
const ACCEL: &str = "CTRL";

pub(super) fn command_line_toggle_key() -> String {
    format!("{ACCEL}+9")
}

/// Every active binding shipped with a fresh configuration. Values are command
/// names where possible; the small set of input actions is resolved below.
pub(super) fn default_bindings() -> BTreeMap<String, String> {
    [
        ("F1".to_string(), "HELP"),
        ("F2".to_string(), "COMMANDHISTORY"),
        ("F3".to_string(), "TOGGLEOSNAP"),
        ("F4".to_string(), "TOGGLE3DOSNAP"),
        ("F5".to_string(), "ISOPLANE"),
        ("F7".to_string(), "GRID"),
        ("F8".to_string(), "ORTHO"),
        ("F9".to_string(), "SNAP"),
        ("F10".to_string(), "POLAR"),
        ("F11".to_string(), "OTRACK"),
        ("F12".to_string(), "DYNINPUT"),
        (format!("{ACCEL}+0"), "CLEANSCREEN"),
        (format!("{ACCEL}+1"), "PROPERTIES"),
        // Toggles, as AutoCAD: Design Center and Tool Palettes show or hide.
        (format!("{ACCEL}+2"), "ADCENTERTOGGLE"),
        (format!("{ACCEL}+3"), "TOOLPALETTESTOGGLE"),
        (command_line_toggle_key(), "COMMANDLINETOGGLE"),
        // AutoCAD's Ctrl toggles: each does what its function key does (UI2-013).
        (format!("{ACCEL}+B"), "SNAP"),
        (format!("{ACCEL}+E"), "ISOPLANE"),
        (format!("{ACCEL}+F"), "TOGGLEOSNAP"),
        (format!("{ACCEL}+G"), "GRID"),
        // Group selection is PICKSTYLE's bit 1, the toggle AutoCAD puts on Ctrl+H.
        (format!("{ACCEL}+H"), "GROUPSELECTION"),
        (format!("{ACCEL}+L"), "ORTHO"),
        (format!("{ACCEL}+U"), "POLAR"),
        (format!("{ACCEL}+W"), "SELECTIONCYCLING"),
        (format!("{ACCEL}+N"), "QNEW"),
        (format!("{ACCEL}+O"), "OPEN"),
        (format!("{ACCEL}+P"), "PLOT"),
        (format!("{ACCEL}+Q"), "QUIT"),
        (format!("{ACCEL}+S"), "SAVE"),
        (format!("{ACCEL}+SHIFT+S"), "SAVEAS"),
        (format!("{ACCEL}+Z"), "UNDO"),
        (format!("{ACCEL}+SHIFT+Z"), "REDO"),
        (format!("{ACCEL}+Y"), "REDO"),
        (format!("{ACCEL}+A"), "SELECTALL"),
        (format!("{ACCEL}+C"), "COPYCLIP"),
        (format!("{ACCEL}+SHIFT+C"), "COPYBASE"),
        (format!("{ACCEL}+X"), "CUTCLIP"),
        (format!("{ACCEL}+V"), "PASTECLIP"),
        (format!("{ACCEL}+SHIFT+V"), "PASTEBLOCK"),
        (format!("{ACCEL}+SHIFT+A"), "GROUPSELECTION"),
        ("ENTER".to_string(), "FINALIZE"),
        ("SPACE".to_string(), "COMMANDSPACE"),
        ("ESCAPE".to_string(), "CANCEL"),
        ("DELETE".to_string(), "DELETESELECTED"),
        ("BACKSPACE".to_string(), "BACKSPACE"),
        ("TAB".to_string(), "DYNTAB"),
        ("UP".to_string(), "HISTORYPREV"),
        ("DOWN".to_string(), "HISTORYNEXT"),
        ("LEFT".to_string(), "CARETLEFT"),
        ("RIGHT".to_string(), "CARETRIGHT"),
    ]
    .into_iter()
    .map(|(key, action)| (key, action.to_string()))
    .collect()
}

/// The chords of shipped bindings introduced after the first saved tables
/// existed: a saved table that predates one gets it on load.
fn later_default_chords() -> Vec<String> {
    let mut chords = vec![
        "F5".to_string(),
        command_line_toggle_key(),
        format!("{ACCEL}+2"),
        format!("{ACCEL}+3"),
    ];
    chords.extend(
        ["B", "E", "F", "G", "H", "L", "U", "W"].map(|letter| format!("{ACCEL}+{letter}")),
    );
    chords
}

/// The action an older shipped table bound to a chord that now carries a
/// different shipped binding. Ctrl+F and Ctrl+H shipped with Find (UI2-013); a
/// saved table still holding that shipped Find moves to the AutoCAD toggle. Any
/// other binding on the chord is the user's and is kept.
fn superseded_shipped_action(chord: &str) -> Option<&'static str> {
    (chord == format!("{ACCEL}+F") || chord == format!("{ACCEL}+H")).then_some("FIND")
}

/// Merge the later shipped bindings into a saved table, once per chord. A chord
/// the table lacks gets its shipped binding; a chord the table binds keeps the
/// user's binding, except a superseded shipped Find, which moves. Every later
/// chord is recorded in `merged` once decided, so a binding the user later
/// deletes is not added back.
pub(super) fn merge_later_defaults(
    bindings: &mut BTreeMap<String, String>,
    merged: &mut Vec<String>,
) {
    let shipped = default_bindings();
    for chord in later_default_chords() {
        if merged.iter().any(|done| *done == chord) {
            continue;
        }
        let bound = bindings.get(&chord).cloned();
        let moves = match bound.as_deref() {
            None => true,
            Some(action) => superseded_shipped_action(&chord) == Some(action),
        };
        if moves {
            if let Some(action) = shipped.get(&chord) {
                bindings.insert(chord.clone(), action.clone());
            }
        }
        merged.push(chord);
    }
    merged.sort();
    merged.dedup();
}

/// Canonical form used by the editor, command interface, config and key event
/// resolver. Modifier order is stable so equivalent user input shares one row.
pub(super) fn normalize_key(value: &str) -> String {
    let mut ctrl = false;
    let mut cmd = false;
    let mut alt = false;
    let mut shift = false;
    let mut key = String::new();

    for part in value.split('+').map(str::trim).filter(|part| !part.is_empty()) {
        match part.to_uppercase().as_str() {
            "CTRL" | "CONTROL" => ctrl = true,
            "CMD" | "COMMAND" | "META" | "SUPER" => cmd = true,
            "ALT" | "OPTION" => alt = true,
            "SHIFT" => shift = true,
            "ESC" => key = "ESCAPE".to_string(),
            "RETURN" => key = "ENTER".to_string(),
            "ARROWUP" => key = "UP".to_string(),
            "ARROWDOWN" => key = "DOWN".to_string(),
            "ARROWLEFT" => key = "LEFT".to_string(),
            "ARROWRIGHT" => key = "RIGHT".to_string(),
            other => key = other.to_string(),
        }
    }

    let mut parts = Vec::with_capacity(5);
    if ctrl {
        parts.push("CTRL");
    }
    if cmd {
        parts.push("CMD");
    }
    if alt {
        parts.push("ALT");
    }
    if shift {
        parts.push("SHIFT");
    }
    if !key.is_empty() {
        parts.push(&key);
    }
    parts.join("+")
}

/// Keys that used to bypass focused widgets. Clipboard and selection commands
/// intentionally stay out so text fields retain their native shortcuts.
pub(super) fn is_global_key(key: &str) -> bool {
    let base = key.rsplit('+').next().unwrap_or(key);
    // A captured native editing/submit key already belongs to the widget.
    // Modified named-key fallback must not dispatch that same action again.
    if is_named_key(base) && !base.starts_with('F') && base != "ESCAPE" {
        return false;
    }
    base.strip_prefix('F').is_some_and(|digits| {
        !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
    })
        || matches!(base, "ESCAPE")
        || (key.starts_with(ACCEL)
            && !matches!(
                key.rsplit('+').next(),
                Some("A" | "C" | "V" | "X")
            ))
}

fn is_named_key(key: &str) -> bool {
    matches!(
        key,
        "ENTER"
            | "SPACE"
            | "ESCAPE"
            | "DELETE"
            | "BACKSPACE"
            | "TAB"
            | "UP"
            | "DOWN"
            | "LEFT"
            | "RIGHT"
            | "HOME"
            | "END"
            | "PAGEUP"
            | "PAGEDOWN"
            | "INSERT"
    ) || key.strip_prefix('F').is_some_and(|digits| {
        !digits.is_empty() && digits.chars().all(|ch| ch.is_ascii_digit())
    })
}

/// Input actions `run_shortcut` resolves directly instead of routing through
/// the command dispatcher — valid shortcut commands that never appear in the
/// command registry. Used to validate the shortcut editor's command column.
pub(super) const INPUT_ACTIONS: &[&str] = &[
    "SPACEMOUSEFIT",
    "SPACEMOUSETOP",
    "FINALIZE",
    "COMMANDSPACE",
    "CANCEL",
    "DELETESELECTED",
    "BACKSPACE",
    "DYNTAB",
    "HISTORYPREV",
    "HISTORYNEXT",
    "CARETLEFT",
    "CARETRIGHT",
    "COMMANDHISTORY",
    "COMMANDLINETOGGLE",
    "TOGGLEOSNAP",
    "TOGGLE3DOSNAP",
    "OTRACK",
    "DYNINPUT",
    "SELECTALL",
    "PASTECLIP",
    "SELECTIONCYCLING",
];

/// These actions can run independently of a focused text field. Resolve the
/// live binding first: a rebound function key may instead start a drawing tool.
pub(super) fn field_global_action(action: &str) -> bool {
    matches!(action, "HELP" | "SAVE" | "QSAVE" | "SAVEAS" | "COMMANDHISTORY"
        | "COMMANDLINETOGGLE" | "TOGGLEOSNAP" | "TOGGLE3DOSNAP" | "ISOPLANE"
        | "GRID" | "ORTHO" | "SNAP" | "POLAR" | "OTRACK" | "DYNINPUT")
}

impl OpenCADStudio {
    /// Commit the working rows to the live bindings, discarding an
    /// unfinished draft and reporting duplicates. Shared by Apply and
    /// Apply-and-Exit.
    pub(super) fn finish_shortcut_editor(&mut self) {
        // An add must end in a complete shortcut or a cancellation;
        // applying with a half-filled draft discards the draft.
        if self.shortcut_pending_add {
            self.shortcut_editor_rows.remove(0);
            self.shortcut_pending_add = false;
            self.command_line
                .push_error(crate::tf!("Incomplete shortcut row discarded.").as_ref());
        }
        self.shortcut_capture_row = None;
        // Rows normalizing to the same key silently overwrite each other in
        // the binding map — surface the conflict instead.
        let mut seen = rustc_hash::FxHashSet::default();
        let mut duplicates = Vec::new();
        for (key, _) in &self.shortcut_editor_rows {
            let key = normalize_key(key);
            if key.is_empty() {
                continue;
            }
            if !seen.insert(key.clone()) {
                duplicates.push(key);
            }
        }
        if !duplicates.is_empty() {
            self.command_line.push_error(
                crate::tf!(
                    "Duplicate shortcut(s) ignored on Apply: {}",
                    duplicates.join(", ")
                )
                .as_ref(),
            );
        }
        self.apply_shortcut_editor_rows();
        self.command_line.push_info(
            crate::tf!("{} shortcut(s) applied.", self.shortcut_bindings.len()).as_ref(),
        );
    }

    /// Reset the working rows and live bindings to the shipped defaults.
    pub(super) fn reset_shortcuts_to_defaults(&mut self) {
        let mut rows: Vec<(String, String)> = default_bindings()
            .into_iter()
            .collect();
        rows.sort_by(|a, b| a.0.cmp(&b.0));
        self.shortcut_editor_rows = rows;
        self.shortcut_pending_add = false;
        self.shortcut_capture_row = None;
        self.shortcut_reset_confirm = false;
        self.apply_shortcut_editor_rows();
    }

    /// True when the working rows differ from the live bindings — the editor
    /// has un-applied changes a close would discard.
    pub(super) fn shortcut_editor_dirty(&self) -> bool {
        let rows: FxHashMap<String, String> = self
            .shortcut_editor_rows
            .iter()
            .filter_map(|(key, action)| {
                let key = normalize_key(key);
                let action = action.trim().to_uppercase();
                (!key.is_empty() && !action.is_empty()).then_some((key, action))
            })
            .collect();
        rows != self.shortcut_bindings
    }

    /// A pending add finishes successfully once its draft row (row 0) has
    /// both a key and a command; it then becomes a regular row of the table.
    /// Called after each edit while a draft is pending.
    pub(super) fn finish_pending_add(&mut self) {
        if !self.shortcut_pending_add {
            return;
        }
        if let Some((key, command)) = self.shortcut_editor_rows.first() {
            if !key.trim().is_empty() && !command.trim().is_empty() {
                self.shortcut_pending_add = false;
                self.shortcut_capture_row = None;
            }
        }
    }

    pub(super) fn apply_shortcut_editor_rows(&mut self) {
        let bindings: FxHashMap<String, String> = self
            .shortcut_editor_rows
            .iter()
            .filter_map(|(key, action)| {
                let key = normalize_key(key);
                let action = action.trim().to_uppercase();
                (!key.is_empty() && !action.is_empty()).then_some((key, action))
            })
            .collect();
        self.shortcut_bindings = bindings;
        self.persist_settings_if_changed();
    }

    pub(super) fn run_shortcut(&mut self, key: &str) -> Task<Message> {
        if key == "SHIFT+ENTER" && self.is_free_text_active() {
            return self.append_free_text_line_break();
        }
        // The open in-place MText editor takes its own navigation keys first.
        if self.mtext_editor.is_some() {
            if let Some(task) = self.mtext_editor_key(key) {
                return task;
            }
        }
        let Some(action) = self.shortcut_action(key).map(str::to_owned) else {
            return Task::none();
        };
        self.run_action(&action)
    }

    pub(super) fn shortcut_action(&self, key: &str) -> Option<&str> {
        self.shortcut_bindings.get(key).or_else(|| {
            let base = key.rsplit('+').next()?;
            is_named_key(base).then(|| self.shortcut_bindings.get(base)).flatten()
        }).map(String::as_str)
    }

    /// Shared by keyboard bindings and exported device actions. In particular,
    /// Undo retains its command-local behavior during PLINE and SPLINE.
    pub(super) fn run_action(&mut self, action: &str) -> Task<Message> {
        let message = match action {
            "ADCENTERTOGGLE" => {
                let open = !self.show_design_center;
                self.set_design_center_palette(open);
                return Task::none();
            }
            "TOOLPALETTESTOGGLE" => {
                let open = !self.show_tool_palettes;
                self.set_tool_palettes_palette(open);
                return Task::none();
            }
            "SPACEMOUSEFIT" => {
                let i = self.active_tab;
                self.clear_navigation_hover(i);
                self.tabs[i].scene.remember_current_view();
                self.tabs[i].scene.fit_all();
                self.arm_hover_after_navigation(i);
                return Task::none();
            }
            "SPACEMOUSETOP" => Message::ViewCubeHome,
            "SPACEMOUSE" => Message::SpaceMousePreferences,
            "SPACEMOUSEPAUSE" => Message::SpaceMousePause,
            "SPACEMOUSEPAN" => {
                Message::SpaceMouseMode(crate::input::spacemouse::NavigationMode::PanOnly)
            }
            "SPACEMOUSEPANZOOM" => {
                Message::SpaceMouseMode(crate::input::spacemouse::NavigationMode::PanZoom)
            }
            "SPACEMOUSEAUTO" => {
                Message::SpaceMouseMode(crate::input::spacemouse::NavigationMode::Auto)
            }
            "SPACEMOUSE3D" => {
                Message::SpaceMouseMode(crate::input::spacemouse::NavigationMode::Full3D)
            }
            "FINALIZE" => Message::CommandFinalize,
            "COMMANDSPACE" => Message::CommandSpace,
            "CANCEL" => Message::CommandEscape,
            "DELETESELECTED" => Message::DeleteSelected,
            "BACKSPACE" => Message::CommandBackspace,
            "DYNTAB" => Message::DynTabNext,
            "HISTORYPREV" => Message::CommandHistoryPrev,
            "HISTORYNEXT" => Message::CommandHistoryNext,
            "CARETLEFT" => Message::MTextCaretMove(-1),
            "CARETRIGHT" => Message::MTextCaretMove(1),
            "COMMANDHISTORY" => Message::CommandHistoryToggle,
            "COMMANDLINETOGGLE" => Message::CommandLineToggle,
            "TOGGLEOSNAP" => Message::ToggleSnapEnabled,
            "TOGGLE3DOSNAP" => Message::ToggleSnap3dEnabled,
            "OTRACK" => Message::ToggleOTrack,
            "DYNINPUT" => Message::ToggleDynInput,
            "SELECTALL" => Message::SelectAllShortcut,
            "PASTECLIP" => Message::PasteShortcut,
            "SELECTIONCYCLING" => Message::ToggleSelectionCycling,
            // F7, F8, F9 and their Ctrl twins flip the aid itself; the bare
            // GRID, SNAP and ORTHO words ask for a value instead.
            "GRID" => Message::ToggleGrid,
            "ORTHO" => Message::ToggleOrtho,
            "SNAP" => Message::ToggleGridSnap,

            "UNDO" => {
                if self.mtext_editor.is_some() || self.text_inline.is_some() || self.is_free_text_active() {
                    return self.update(Message::Undo);
                }
                let i = self.active_tab;

                // Multi-step drawing commands may consume Ctrl+Z themselves.
                // For example PLINE/SPLINE should remove only the last entered
                // point instead of cancelling the whole in-progress command.
                let command_result = self.tabs[i]
                    .active_cmd
                    .as_mut()
                    .and_then(|cmd| cmd.on_undo_step());

                if let Some(result) = command_result {
                    return self.apply_cmd_result(result);
                }

                Message::Undo
            }

            "REDO" => Message::Redo,

            other => Message::Command(other.to_string()),
            };

            self.update(message)
    }
}

#[cfg(test)]
mod tests {
    use super::{default_bindings, merge_later_defaults, ACCEL};
    use crate::app::{Message, OpenCADStudio};
    use std::collections::BTreeMap;

    /// The Ctrl chord for a letter, in the form the keyboard sends it.
    fn ctrl(letter: &str) -> String {
        format!("{ACCEL}+{letter}")
    }

    /// Presses `chord` through the key message the keyboard sends, and runs what
    /// it returns, as the window does.
    fn press(app: &mut OpenCADStudio, chord: &str) {
        let task = app.update(Message::ShortcutPressed(chord.to_string()));
        app.drive_headless_task(task).unwrap();
    }

    #[test]
    fn each_ctrl_toggle_is_bound_to_the_action_of_its_function_key() {
        let shipped = default_bindings();
        for (letter, function_key) in [
            ("B", "F9"),
            ("E", "F5"),
            ("F", "F3"),
            ("G", "F7"),
            ("L", "F8"),
            ("U", "F10"),
        ] {
            assert_eq!(
                shipped.get(&ctrl(letter)),
                shipped.get(function_key),
                "Ctrl+{letter} runs what {function_key} runs"
            );
        }
        assert_eq!(shipped.get(&ctrl("W")).map(String::as_str), Some("SELECTIONCYCLING"));
        assert_eq!(shipped.get(&ctrl("H")).map(String::as_str), Some("GROUPSELECTION"));
    }

    /// Find stays on its ribbon and command entry: no Ctrl chord opens it (UI2-013).
    #[test]
    fn no_chord_opens_find_and_find_stays_a_command() {
        let shipped = default_bindings();
        assert!(!shipped.values().any(|action| action == "FIND"));
        assert!(crate::command::is_registered_command("FIND"));
    }

    #[test]
    fn ctrl_g_toggles_the_grid_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        let before = app.show_grid;
        press(&mut app, &ctrl("G"));
        assert_ne!(app.show_grid, before);
    }

    #[test]
    fn ctrl_b_toggles_grid_snap_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        let before = app.snapper.grid_snap_on;
        press(&mut app, &ctrl("B"));
        assert_ne!(app.snapper.grid_snap_on, before);
    }

    #[test]
    fn ctrl_f_toggles_running_object_snap_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        let before = app.snapper.snap_enabled;
        press(&mut app, &ctrl("F"));
        assert_ne!(app.snapper.snap_enabled, before);
    }

    #[test]
    fn ctrl_l_and_ctrl_u_toggle_ortho_and_polar_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        let ortho = app.ortho_mode;
        press(&mut app, &ctrl("L"));
        assert_ne!(app.ortho_mode, ortho);
        let polar = app.polar_mode;
        press(&mut app, &ctrl("U"));
        assert_ne!(app.polar_mode, polar);
    }

    #[test]
    fn ctrl_e_turns_isometric_drafting_on_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        app.isometric_drafting = false;
        press(&mut app, &ctrl("E"));
        assert!(app.isometric_drafting);
    }

    #[test]
    fn ctrl_w_toggles_selection_cycling_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        let before = app.selection_cycling;
        press(&mut app, &ctrl("W"));
        assert_ne!(app.selection_cycling, before);
    }

    #[test]
    fn ctrl_h_toggles_group_selection_through_the_key_message() {
        let mut app = OpenCADStudio::new_for_test();
        // GROUPSELECTION edits a drawing, which the Start tab refuses, so a new drawing is opened first.
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.header.pick_style & 1;
        press(&mut app, &ctrl("H"));
        assert_ne!(app.tabs[i].scene.document.header.pick_style & 1, before);
    }

    /// A table saved before Ctrl+G existed gets it; a table that binds the chord
    /// keeps the user's binding (UI2-013).
    #[test]
    fn merge_adds_a_missing_ctrl_chord_and_keeps_a_bound_one() {
        let mut lacking: BTreeMap<String, String> = BTreeMap::new();
        let mut merged = Vec::new();
        merge_later_defaults(&mut lacking, &mut merged);
        assert_eq!(lacking.get(&ctrl("G")).map(String::as_str), Some("GRID"));

        let mut own: BTreeMap<String, String> = BTreeMap::new();
        own.insert(ctrl("G"), "LINE".to_string());
        let mut merged = Vec::new();
        merge_later_defaults(&mut own, &mut merged);
        assert_eq!(own.get(&ctrl("G")).map(String::as_str), Some("LINE"));
    }

    /// A saved table still holding the Find that Ctrl+F and Ctrl+H shipped with
    /// moves to the AutoCAD toggle; any other binding on those chords is kept.
    #[test]
    fn merge_moves_the_superseded_find_chords_and_keeps_other_bindings() {
        let mut legacy: BTreeMap<String, String> = BTreeMap::new();
        legacy.insert(ctrl("F"), "FIND".to_string());
        legacy.insert(ctrl("H"), "FIND".to_string());
        let mut merged = Vec::new();
        merge_later_defaults(&mut legacy, &mut merged);
        assert_eq!(legacy.get(&ctrl("F")).map(String::as_str), Some("TOGGLEOSNAP"));
        assert_eq!(legacy.get(&ctrl("H")).map(String::as_str), Some("GROUPSELECTION"));

        let mut own: BTreeMap<String, String> = BTreeMap::new();
        own.insert(ctrl("F"), "LINE".to_string());
        let mut merged = Vec::new();
        merge_later_defaults(&mut own, &mut merged);
        assert_eq!(own.get(&ctrl("F")).map(String::as_str), Some("LINE"));
    }

    /// A chord the user deleted after the merge is not added back on the next load.
    #[test]
    fn a_deleted_ctrl_chord_stays_deleted_after_a_merge() {
        let mut table: BTreeMap<String, String> = BTreeMap::new();
        let mut merged = Vec::new();
        merge_later_defaults(&mut table, &mut merged);
        table.remove(&ctrl("G"));
        merge_later_defaults(&mut table, &mut merged);
        assert!(!table.contains_key(&ctrl("G")));
    }
}
