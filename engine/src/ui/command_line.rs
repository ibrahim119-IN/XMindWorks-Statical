//! OpenCADStudio-style command line — bottom panel with input and history

use iced::time::Instant;

use crate::app::Message;
use crate::command::CmdOption;
use crate::t;
use iced::theme::palette::{Pair, Palette};
use iced::widget::{
    button, column, container, mouse_area, opaque, row, rule, scrollable, stack, text, text_editor,
    text_input, tooltip, Space,
};
use iced::{Background, Border, Color, Element, Length, Padding, Theme};
use std::ops::Range;

use crate::ui::style::common::accessible_accent_threshold;

/// Maximum entries kept for the context menu's "Recent Input" list.
pub const RECENT_INPUT_CAP: usize = 10;

pub const CMD_INPUT_ID: &str = "cmd_input";
pub const HISTORY_SCROLL_ID: &str = "command_history_scroll";

/// How long a history entry stays visible on the overlay before fading
/// out. Picking the full archive happens through the dropdown button.
/// Default for `COMMANDLINEFADETIME` (ms); the live value lives on
/// [`CommandLine::fade_ms`] so it can be changed via SETVAR.
pub const DEFAULT_COMMANDLINE_FADE_MS: u32 = 3000;
/// COMMANDLINEFADETIME bounds in milliseconds: 0 means never fade,
/// 60000 keeps lines for a full minute.
pub const COMMANDLINE_FADE_MIN_MS: u32 = 0;
pub const COMMANDLINE_FADE_MAX_MS: u32 = 60000;

/// Resizable full-history editor bounds. The live upper bound also follows the
/// window height so the command input and a useful drawing area remain visible.
pub const HISTORY_HEIGHT_MIN: f32 = 72.0;
pub const HISTORY_HEIGHT_DEFAULT: f32 = 180.0;
pub const HISTORY_HEIGHT_MAX: f32 = 560.0;

pub fn history_max_height(window_height: f32) -> f32 {
    if window_height.is_finite() {
        (window_height * 0.60).clamp(HISTORY_HEIGHT_MIN, HISTORY_HEIGHT_MAX)
    } else {
        HISTORY_HEIGHT_DEFAULT
    }
}

/// How many autocomplete matches the suggestion popup shows at once.
const AUTOCOMPLETE_LIMIT: usize = 8;

/// Rows of the Recent commands list shown before it scrolls.
const RECENT_LIST_ROWS: usize = 10;
/// Height of one Recent commands row: text size 11 with its padding.
const RECENT_ROW_HEIGHT: f32 = 20.0;

fn cmd_input_id() -> iced::widget::Id {
    iced::widget::Id::new(CMD_INPUT_ID)
}

/// The MCP pill's state, as the palette category it wears.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum McpTone {
    Off,
    Waiting,
    Busy,
    Ready,
}

impl McpTone {
    /// The pill's fill and the text on it: the category's base colour and its on-colour.
    fn pair(self, palette: &Palette) -> Pair {
        match self {
            Self::Off => palette.danger.base,
            Self::Waiting => palette.primary.base,
            Self::Busy => palette.warning.base,
            Self::Ready => palette.success.base,
        }
    }
}

/// Footer pill state for the automation channel. `waiting` — a client
/// `user_select` / `getpoint` is parked and the person at the screen must
/// answer — outranks `busy`: the screen has to say "act now", not just
/// "something is running".
fn mcp_status(enabled: bool, busy: bool, waiting: bool) -> (&'static str, McpTone) {
    if !enabled {
        ("MCP control is off", McpTone::Off)
    } else if waiting {
        (
            "MCP is waiting for you to pick — Enter confirms, Esc cancels",
            McpTone::Waiting,
        )
    } else if busy {
        ("MCP is handling a request", McpTone::Busy)
    } else {
        ("MCP control is ready", McpTone::Ready)
    }
}

/// Drop a prompt's "[A / B / …]" option listing — used for the pinned line
/// when the same options render as clickable buttons beside it. Only a
/// bracket group that reads as a listing goes (several choices, or a single
/// choice that is one of `options`); an informational group such as
/// "[3 objects]" or "[base 1.0,2.0]" stays. Collapses the leftover double
/// spaces and the orphaned " :" the removal leaves behind.
fn strip_option_listing(s: &str, options: &[CmdOption]) -> String {
    let Some(a) = s.find('[') else {
        return s.to_string();
    };
    let Some(off) = s[a..].find(']') else {
        return s.to_string();
    };
    let inner = s[a + 1..a + off].trim();
    let is_listing = inner.contains('/')
        || inner.contains('|')
        || inner.contains('=')
        || options.iter().any(|o| {
            o.label.eq_ignore_ascii_case(inner) || o.keyword.eq_ignore_ascii_case(inner)
        });
    if !is_listing {
        return s.to_string();
    }
    let mut out = format!("{}{}", &s[..a], &s[a + off + 1..]);
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out.replace(" :", ":").trim().to_string()
}

// Font swaps must preserve U+276F, U+24D8, and U+2715.
const COMMAND_PREFIX: &str = "❯ ";
const INFO_PREFIX: &str = "ⓘ ";
const ERROR_PREFIX: &str = "✕ ";

fn format_info(msg: &str) -> String {
    if msg.starts_with(INFO_PREFIX) {
        msg.to_string()
    } else {
        format!("{INFO_PREFIX}{msg}")
    }
}

fn format_error(msg: &str) -> String {
    format!("{ERROR_PREFIX}{}: {msg}", t!("Invalid").to_uppercase())
}

/// Lines kept in the command history. A full DBLIST of a large drawing is
/// several hundred thousand lines; past this bound the oldest lines are dropped
/// and counted (see [`CommandLine::lines_left_out`]), never dropped silently.
pub const MAX_HISTORY: usize = 200_000;

#[derive(Clone)]
pub struct CommandLine {
    pub input: String,
    draft_undo: Vec<String>,
    draft_redo: Vec<String>,
    /// Hides the entire panel without discarding its input or history.
    pub visible: bool,
    /// Persistent literal-space mode (the `>` toggle button): while on, every
    /// line behaves as if it started with `>` — Space stays in the input
    /// instead of submitting. Saved in the user config.
    pub literal_spaces: bool,
    pub history: Vec<HistoryEntry>,
    /// Lines the history has dropped at its bound, since the session began.
    dropped_lines: usize,
    pub error_revision: u64,
    pub last_error: Option<String>,
    /// Tokens from the last multi-token command line that no prompt ever
    /// consumed — e.g. a trailing word after an in-place text step, or a typo'd
    /// extra argument (`CIRCLE 0,0 5 9`). The headless automation feeder reports
    /// them so a caller can tell "part of my line was silently dropped" from
    /// "the command ran exactly as typed". Cleared at the start of every
    /// `run_command_line`, not persisted.
    pub unconsumed: Vec<String>,
    /// Successfully dispatched commands used for ↑/↓ recall, newest last.
    /// Stored separately because recall also maintains its own cursor and draft.
    pub cmd_recall: Vec<String>,
    /// Commands actually dispatched, from any source (command line, ribbon,
    /// context menu, shortcuts), newest last. Drives the right-click "Repeat"
    /// menu so it reflects every command source, not only typed ones.
    pub recent_commands: Vec<String>,
    /// `true` while the Recent commands list is open above the input row. The
    /// list only presents `recent_commands`; it holds no history of its own.
    recent_open: bool,
    /// The pointer is over the Recent commands button. A left press there is
    /// part of using the list, not a press elsewhere.
    recent_pointer_on_button: bool,
    /// The pointer is over the open Recent commands list (see above).
    recent_pointer_on_list: bool,
    /// Tokens typed into a running command (points, distances, keywords),
    /// newest first, de-duplicated. Drives the context menu's "Recent Input"
    /// submenu so a value can be re-fed with one click. Not persisted.
    pub recent_inputs: Vec<String>,
    /// Current position in `cmd_recall` while navigating (None = not navigating).
    recall_cursor: Option<usize>,
    /// Saved draft input before the user started navigating history.
    recall_draft: String,
    /// When `true`, the dropdown showing the full backlog is open.
    pub history_open: bool,
    /// Persisted height of the full-history editor in logical pixels.
    pub history_height: f32,
    /// Index of the currently-highlighted autocomplete suggestion. `None`
    /// means the first match is pre-selected (highlighted) before keyboard
    /// navigation begins. Reset when input changes.
    pub autocomplete_cursor: Option<usize>,
    /// Command names contributed by loaded plugins, refreshed whenever the
    /// enabled-plugin set changes. Merged into autocomplete alongside the
    /// compile-time command registry, so runtime plugin commands are typeable
    /// and discoverable — not only reachable via ribbon buttons (#272).
    pub dynamic_commands: Vec<String>,
    /// Command aliases (uppercase `alias → command`), a copy of the app's alias
    /// table kept here for autocomplete. Aliases are hidden from suggestions
    /// (a terse `CC` never appears) while their target command (`COPYCLIP`)
    /// still does; and when the whole input is an alias, its target is surfaced
    /// as the top suggestion so the highlight matches what Enter runs. (#288)
    pub command_aliases: rustc_hash::FxHashMap<String, String>,
    /// The active command step's prompt, mirrored here so a step change
    /// can be detected and the pinned (non-fading) history line updated.
    step_prompt: Option<String>,
    /// The active command step's clickable options, mirrored here so they
    /// render as buttons above the input row. Empty when no command is
    /// active or the current step offers no options. (#304)
    step_options: Vec<CmdOption>,
    /// CLIPROMPTLINES: how many temporary prompt lines for a single command
    /// are displayed above the command window (0–50, default 3).
    cliprompt_lines: u8,
    /// COMMANDLINEFADETIME: how long overlay history lines stay visible,
    /// in milliseconds (0–60000, default 3000). 0 means history never fades;
    /// the pinned step prompt still shows.
    fade_ms: u32,
    /// The text a refused entry left in the line for correction. AutoCAD
    /// clears a refused line; here the text stays (so it can be corrected) but
    /// is selected, and the next typed character starts a fresh entry instead
    /// of extending it. Cleared by any other edit of the line.
    refused_entry: Option<String>,
}

impl Default for CommandLine {
    fn default() -> Self {
        Self {
            input: String::new(),
            draft_undo: Vec::new(),
            draft_redo: Vec::new(),
            visible: true,
            literal_spaces: false,
            history: Vec::new(),
            dropped_lines: 0,
            error_revision: 0,
            last_error: None,
            unconsumed: Vec::new(),
            cmd_recall: Vec::new(),
            recent_commands: Vec::new(),
            recent_open: false,
            recent_pointer_on_button: false,
            recent_pointer_on_list: false,
            recent_inputs: Vec::new(),
            recall_cursor: None,
            recall_draft: String::new(),
            history_open: false,
            history_height: 0.0,
            autocomplete_cursor: None,
            dynamic_commands: Vec::new(),
            command_aliases: rustc_hash::FxHashMap::default(),
            step_prompt: None,
            step_options: Vec::new(),
            cliprompt_lines: 3,
            fade_ms: DEFAULT_COMMANDLINE_FADE_MS,
            refused_entry: None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct HistoryEntry {
    pub kind: EntryKind,
    pub text: String,
    /// When this entry was pushed. Used by the overlay to fade entries
    /// out after `fade_ms` (`COMMANDLINEFADETIME`). The dropdown popup
    /// ignores it and always shows the whole list.
    pub created_at: Instant,
    /// The active command step's prompt is pinned so it does not fade
    /// while the user is still working on that step. When the step
    /// completes the pin is cleared and the normal cooldown resumes.
    pub pinned: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum EntryKind {
    Command,
    Output,
    Error,
    Info,
}

/// Per-logical-line entry kinds for the selectable full-history editor.
/// Keeping this metadata beside the editor's plain text preserves drag
/// selection and copy while allowing the renderer to restore each entry's
/// original color.
#[derive(Clone, Debug, PartialEq, Eq)]
struct HistoryHighlightSettings {
    line_kinds: Vec<EntryKind>,
}

#[derive(Debug)]
struct HistoryHighlighter {
    settings: HistoryHighlightSettings,
    current_line: usize,
}

impl iced::advanced::text::Highlighter for HistoryHighlighter {
    type Settings = HistoryHighlightSettings;
    type Highlight = EntryKind;
    type Iterator<'a> = std::option::IntoIter<(Range<usize>, EntryKind)>;

    fn new(settings: &Self::Settings) -> Self {
        Self {
            settings: settings.clone(),
            current_line: 0,
        }
    }

    fn update(&mut self, settings: &Self::Settings) {
        self.settings = settings.clone();
        self.current_line = 0;
    }

    fn change_line(&mut self, line: usize) {
        self.current_line = line;
    }

    fn highlight_line(&mut self, line: &str) -> Self::Iterator<'_> {
        let kind = self
            .settings
            .line_kinds
            .get(self.current_line)
            .cloned()
            .unwrap_or(EntryKind::Output);
        self.current_line += 1;
        Some((0..line.len(), kind)).into_iter()
    }

    fn current_line(&self) -> usize {
        self.current_line
    }
}

impl CommandLine {
    pub fn edit_draft(&mut self, value: String) {
        if value != self.input {
            self.draft_undo.push(std::mem::replace(&mut self.input, value));
            self.draft_redo.clear();
        }
    }

    pub fn undo_draft(&mut self) {
        if let Some(value) = self.draft_undo.pop() {
            self.draft_redo.push(std::mem::replace(&mut self.input, value));
        }
    }

    pub fn redo_draft(&mut self) {
        if let Some(value) = self.draft_redo.pop() {
            self.draft_undo.push(std::mem::replace(&mut self.input, value));
        }
    }

    pub fn reset_draft_history(&mut self) {
        self.draft_undo.clear();
        self.draft_redo.clear();
    }

    pub fn new() -> Self {
        let mut cl = Self::default();
        cl.history_height = HISTORY_HEIGHT_DEFAULT;
        cl.push_info(&crate::tr!("command-line", "ready"));
        cl.push_info(&crate::tr!("command-line", "hint"));
        cl
    }

    /// Keep the line as a refused entry (see [`CommandLine::refused_entry`]).
    /// Returns `false`, keeping nothing, when the line is empty.
    pub fn keep_refused_entry(&mut self) -> bool {
        if self.input.is_empty() {
            self.refused_entry = None;
            return false;
        }
        self.refused_entry = Some(self.input.clone());
        true
    }

    /// The field's value after a keystroke. While a refused entry is kept, a
    /// keystroke that appended one character to it (the selection was not in
    /// effect) yields just that character; any other value is the typed text as
    /// the field reports it, so a selected refused entry is replaced.
    pub fn typed_value(&mut self, value: String) -> String {
        let Some(kept) = self.refused_entry.take() else {
            return value;
        };
        if self.input != kept {
            return value;
        }
        match value.strip_prefix(kept.as_str()) {
            Some(typed) if typed.chars().count() == 1 => typed.to_string(),
            _ => value,
        }
    }

    /// A keystroke that edits the line directly, not through the field, starts
    /// a fresh entry when a refused one is kept: the kept text is dropped first.
    pub fn begin_fresh_entry(&mut self) {
        if let Some(kept) = self.refused_entry.take() {
            if self.input == kept {
                self.input.clear();
            }
        }
    }

    pub fn submit(&mut self) -> Option<String> {
        self.refused_entry = None;
        let raw = self.input.trim().to_string();
        if raw.is_empty() {
            self.input.clear();
            return None;
        }
        // Uppercase only the command verb (the first token); keep arguments
        // verbatim so case-sensitive values survive — file paths on
        // case-sensitive filesystems, identifiers, plugin command arguments.
        // Dispatch matches verbs in uppercase and each sub-command handler
        // re-uppercases its own keywords, so only free-form args are affected.
        let cmd = match raw.split_once(char::is_whitespace) {
            Some((verb, rest)) => format!("{} {}", verb.to_uppercase(), rest),
            None => raw.to_uppercase(),
        };
        self.push_command(&self.input.clone());
        self.input.clear();
        Some(cmd)
    }

    /// Record a successfully dispatched command for both the right-click
    /// "Repeat" menu and ↑/↓ recall. Consecutive duplicates are skipped and
    /// both lists are capped. Called from the dispatch choke point so commands
    /// from every source are captured.
    pub fn record_recent(&mut self, cmd: &str) {
        let cmd = cmd.trim();
        if cmd.is_empty() {
            return;
        }
        if self.recent_commands.last().map(|s| s.as_str()) != Some(cmd) {
            self.recent_commands.push(cmd.to_string());
            if self.recent_commands.len() > 50 {
                self.recent_commands.remove(0);
            }
        }
        if self.cmd_recall.last().map(String::as_str) != Some(cmd) {
            self.cmd_recall.push(cmd.to_string());
            if self.cmd_recall.len() > 50 {
                self.cmd_recall.remove(0);
            }
        }
        self.cancel_history_navigation();
    }

    /// Entries for the Recent commands list: the commands `record_recent` holds,
    /// newest first, one entry per command. A command that was run more than
    /// once appears at its newest run, under the spelling of that run. Commands
    /// match case-insensitively, as they do when typed.
    pub fn recent_command_list(&self) -> Vec<String> {
        let mut seen = rustc_hash::FxHashSet::default();
        self.recent_commands
            .iter()
            .rev()
            .filter(|cmd| seen.insert(cmd.to_uppercase()))
            .cloned()
            .collect()
    }

    /// `true` while the Recent commands list is open.
    pub fn recent_list_open(&self) -> bool {
        self.recent_open
    }

    /// Open the Recent commands list, or close it when open. The input line and
    /// its focus are left as they are.
    pub fn toggle_recent_list(&mut self) {
        if self.recent_open {
            self.close_recent_list();
        } else {
            self.recent_open = true;
        }
    }

    /// Close the Recent commands list. The pointer flag for the list goes with
    /// it, because the list's widget is gone and cannot report leaving.
    pub fn close_recent_list(&mut self) {
        self.recent_open = false;
        self.recent_pointer_on_list = false;
    }

    /// Record that the pointer entered or left the Recent commands button.
    pub fn set_recent_button_hover(&mut self, over: bool) {
        self.recent_pointer_on_button = over;
    }

    /// Record that the pointer entered or left the open Recent commands list.
    pub fn set_recent_list_hover(&mut self, over: bool) {
        self.recent_pointer_on_list = over;
    }

    /// A left press anywhere closes the open list, unless the press is on the
    /// Recent commands button or on the list itself. Those presses use the list.
    pub fn close_recent_list_for_press_elsewhere(&mut self) {
        if self.recent_open && !self.recent_pointer_on_button && !self.recent_pointer_on_list {
            self.close_recent_list();
        }
    }

    /// Remember a token fed to a running command for the "Recent Input"
    /// submenu: newest first, case-insensitive move-to-front de-duplication,
    /// capped at `RECENT_INPUT_CAP`. Empty, overly long and entity-handle
    /// tokens are skipped (a handle is meaningless outside the pick it
    /// answered).
    pub fn record_recent_input(&mut self, token: &str) {
        let token = token.trim();
        if token.is_empty() || token.chars().count() > 40 {
            return;
        }
        let upper = token.to_uppercase();
        self.recent_inputs.retain(|t| t.to_uppercase() != upper);
        self.recent_inputs.insert(0, token.to_string());
        self.recent_inputs.truncate(RECENT_INPUT_CAP);
    }

    pub fn history_navigation_active(&self) -> bool {
        self.recall_cursor.is_some()
    }

    pub fn cancel_history_navigation(&mut self) {
        self.recall_cursor = None;
        self.recall_draft.clear();
        self.refused_entry = None;
    }

    /// Navigate to the previous command in recall history (↑).
    pub fn history_prev(&mut self) {
        self.refused_entry = None;
        if self.cmd_recall.is_empty() {
            return;
        }
        let cursor = match self.recall_cursor {
            None => {
                self.recall_draft = self.input.clone();
                self.cmd_recall.len() - 1
            }
            Some(c) if c > 0 => c - 1,
            Some(c) => c,
        };
        self.recall_cursor = Some(cursor);
        self.input = self.cmd_recall[cursor].clone();
    }

    /// Navigate to the next command in recall history (↓).
    pub fn history_next(&mut self) {
        self.refused_entry = None;
        match self.recall_cursor {
            None => {}
            Some(c) if c + 1 < self.cmd_recall.len() => {
                let next = c + 1;
                self.recall_cursor = Some(next);
                self.input = self.cmd_recall[next].clone();
            }
            Some(_) => {
                self.recall_cursor = None;
                self.input = self.recall_draft.clone();
            }
        }
    }

    pub fn push_command(&mut self, cmd: &str) {
        self.push(
            EntryKind::Command,
            format!("{COMMAND_PREFIX}{} {cmd}", t!("Command:")),
        );
    }
    pub fn push_output(&mut self, msg: &str) {
        self.push(EntryKind::Output, msg.to_string());
    }
    pub fn push_error(&mut self, msg: &str) {
        self.error_revision = self.error_revision.wrapping_add(1);
        self.last_error = Some(msg.to_owned());
        self.push(EntryKind::Error, format_error(msg));
    }
    /// Append an error unless it is already the latest history line. Repeated
    /// retry failures should refresh the concise message, not flood history
    /// with identical copies (#498).
    #[cfg(not(target_arch = "wasm32"))]
    pub fn push_error_once(&mut self, msg: &str) {
        self.error_revision = self.error_revision.wrapping_add(1);
        self.last_error = Some(msg.to_owned());
        let text = format_error(msg);
        if let Some(last) = self
            .history
            .last_mut()
            .filter(|entry| entry.kind == EntryKind::Error && entry.text == text)
        {
            last.created_at = Instant::now();
            return;
        }
        self.push(EntryKind::Error, text);
    }
    /// Append a warning about the session that no command caused (the
    /// renderer fell back to the CPU, say). Styled like an error so it is
    /// seen, but it must not touch `last_error` / `error_revision`:
    /// automation reads those to decide whether the command it just ran
    /// failed, and a warning is not a failed command.
    pub fn push_warning(&mut self, msg: &str) {
        self.push(EntryKind::Error, format!("*{}*  {msg}", t!("Warning")));
    }
    pub fn push_info(&mut self, msg: &str) {
        self.push(EntryKind::Info, format_info(msg));
    }
    fn push(&mut self, kind: EntryKind, text: String) {
        self.history.push(HistoryEntry {
            kind,
            text,
            created_at: Instant::now(),
            pinned: false,
        });
        if self.history.len() > MAX_HISTORY {
            // Trim an eighth at a time so a long listing does not shift the whole
            // history on every line.
            let drop = self.history.len() - MAX_HISTORY + MAX_HISTORY / 8;
            self.history.drain(..drop);
            self.dropped_lines += drop;
        }
    }

    /// Lines the history has dropped at its bound since the session began. A
    /// listing reads this before and after it writes, to say how much of it is
    /// no longer in the history.
    pub fn lines_left_out(&self) -> usize {
        self.dropped_lines
    }

    /// Mirror the active command step's prompt. While the step is current
    /// its history line is pinned so it does not fade; when the step
    /// changes (or the command ends, `prompt == None`) the previous line's
    /// cooldown restarts so it fades normally from now. The dispatch /
    /// step-transition code already pushes the prompt as an `Info` line, so
    /// the matching tail entry is pinned in place rather than duplicated.
    pub fn set_step_prompt(&mut self, prompt: Option<String>) {
        if prompt == self.step_prompt {
            return;
        }
        // Release the previous pin and let its cooldown start now.
        for e in self.history.iter_mut().filter(|e| e.pinned) {
            e.pinned = false;
            e.created_at = Instant::now();
        }
        if let Some(p) = &prompt {
            let formatted = format_info(p);
            // Reuse the prompt line dispatch/step-transition just pushed;
            // otherwise add it.
            if self.history.last().map(|e| &e.text) != Some(&formatted) {
                self.push(EntryKind::Info, formatted);
            }
            if let Some(last) = self.history.last_mut() {
                last.pinned = true;
            }
        }
        self.step_prompt = prompt;
    }

    /// Mirror the active command step's clickable options so `view` can render
    /// them as buttons. Called each frame alongside [`Self::set_step_prompt`].
    pub fn set_step_options(&mut self, opts: Vec<CmdOption>) {
        self.step_options = opts;
    }

    pub fn set_cliprompt_lines(&mut self, n: u8) {
        self.cliprompt_lines = n.min(50);
    }

    /// COMMANDLINEFADETIME mirror (ms, 0–60000). `0` means overlay history
    /// lines never fade; the pinned step prompt still shows.
    pub fn set_commandline_fade_ms(&mut self, ms: u32) {
        self.fade_ms = ms.min(COMMANDLINE_FADE_MAX_MS);
    }

    pub fn commandline_fade_ms(&self) -> u32 {
        self.fade_ms
    }

    fn fade_secs(&self) -> f32 {
        self.fade_ms as f32 / 1000.0
    }

    fn entry_visible(&self, e: &HistoryEntry) -> bool {
        e.pinned || self.fade_ms == 0 || e.created_at.elapsed().as_secs_f32() < self.fade_secs()
    }

    /// Height of the overlaid prompt lines currently shown above the input
    /// row (CLIPROMPTLINES, minus lines that have faded out), in pixels. Lets
    /// cursor-anchored panels stay clear of the whole command area, not just
    /// the input row.
    pub fn overlay_lines_height(&self) -> f32 {
        if self.cliprompt_lines == 0 || self.history_open {
            return 0.0;
        }
        let visible = self
            .history
            .iter()
            .filter(|e| self.entry_visible(e))
            .count()
            .min(self.cliprompt_lines as usize);
        // Text size 12 (line height ≈ 15.6) plus the 1 px padding each side.
        visible as f32 * 18.0
    }

    /// Visible overlay count respecting CLIPROMPTLINES (0–50). Used in tests.
    #[cfg(test)]
    pub fn visible_history_count(&self) -> usize {
        if self.cliprompt_lines == 0 {
            return 0;
        }
        let visible: Vec<&HistoryEntry> =
            self.history.iter().filter(|e| self.entry_visible(e)).collect();
        visible.len().min(self.cliprompt_lines as usize)
    }

    /// `true` while at least one history entry is currently visible in the
    /// overlay area (subject to CLIPROMPTLINES).
    pub fn has_visible_history(&self) -> bool {
        if self.cliprompt_lines == 0 {
            return false;
        }
        self.history.iter().any(|e| self.entry_visible(e))
    }

    /// `true` while at least one visible history entry is waiting to fade out.
    /// Used by the host app to drive an animation frame subscription only when
    /// an entry actually needs to be removed after its visible window expires.
    /// When `fade_ms == 0` (never fade) or entries are pinned, no tick is needed.
    pub fn has_expiring_history(&self) -> bool {
        if self.cliprompt_lines == 0 || self.fade_ms == 0 {
            return false;
        }
        self.history
            .iter()
            .any(|e| !e.pinned && e.created_at.elapsed().as_secs_f32() < self.fade_secs())
    }

    pub fn toggle_history(&mut self) {
        self.history_open = !self.history_open;
    }

    pub fn close_history(&mut self) {
        self.history_open = false;
    }

    /// The whole history flattened to plain text, one entry per line, for the
    /// clipboard-copy button (issue #232). Entries carry no per-line prefix
    /// beyond what `push_*` already baked into `text` (e.g. "Command: "), so
    /// the pasted block reads the same as the on-screen log.
    pub fn history_plain_text(&self) -> String {
        self.history
            .iter()
            .map(|e| e.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn history_highlight_settings(&self) -> HistoryHighlightSettings {
        let line_kinds = self
            .history
            .iter()
            .flat_map(|entry| {
                std::iter::repeat(entry.kind.clone()).take(entry.text.split('\n').count())
            })
            .collect();
        HistoryHighlightSettings { line_kinds }
    }

    /// Drop every history line. The step-prompt mirror is reset too so a
    /// later step still repins correctly.
    pub fn clear_history(&mut self) {
        self.history.clear();
        self.step_prompt = None;
    }

    /// Move the autocomplete highlight up one entry. With nothing highlighted
    /// yet it lands on the last match; wraps to the last match from the first.
    pub fn autocomplete_prev(&mut self) -> bool {
        let len = self.autocomplete_matches().len();
        if len == 0 {
            return false;
        }
        self.autocomplete_cursor = Some(match self.autocomplete_cursor {
            None => len - 1,
            Some(current) if current.min(len - 1) == 0 => len - 1,
            Some(current) => current.min(len - 1) - 1,
        });
        true
    }

    /// Move the autocomplete highlight down one entry. With nothing highlighted
    /// yet it lands on the first match; wraps to the first match from the last.
    pub fn autocomplete_next(&mut self) -> bool {
        let len = self.autocomplete_matches().len();
        if len == 0 {
            return false;
        }
        self.autocomplete_cursor = Some(match self.autocomplete_cursor {
            None => 0,
            Some(current) if current.min(len - 1) + 1 < len => current.min(len - 1) + 1,
            Some(_) => 0,
        });
        true
    }

    /// The suggestion the person highlighted in the autocomplete popup with the
    /// arrow keys or the mouse. `None` until they do: the list is shown while
    /// typing, but Enter never runs a suggestion nobody chose (a typed word that
    /// is not a command or alias reports "Unknown command").
    pub fn selected_suggestion(&self) -> Option<String> {
        let matches = self.autocomplete_matches();
        let index = self.autocomplete_cursor?;
        matches.get(index.min(matches.len().checked_sub(1)?)).cloned()
    }

    /// Autocomplete suggestions for the current input — see
    /// [`ranked_matches`]. Includes loaded plugins' commands (#272).
    pub fn autocomplete_matches(&self) -> Vec<String> {
        ranked_matches(
            self.input.trim(),
            &self.dynamic_commands,
            &self.command_aliases,
        )
    }

    pub fn view<'a>(
        &'a self,
        show_autocomplete: bool,
        dyn_capturing: bool,
        history_content: &'a text_editor::Content,
        window_height: f32,
        control_enabled: bool,
        control_busy: bool,
        pick_pending: bool,
        graph_open: bool,
    ) -> Element<'a, Message> {
        // Only the most recent entries pushed within COMMANDLINEFADETIME
        // show on the overlay (0 means never fade). The dropdown button
        // keeps the full backlog reachable when the user actually wants it.
        let mut visible: Vec<&HistoryEntry> =
            self.history.iter().filter(|e| self.entry_visible(e)).collect();
        // Keep the active prompt/options immediately above the input. Commands
        // may emit informational lines while waiting for the next option; those
        // lines belong above the pinned interaction row, not below it.
        if let Some(index) = visible.iter().position(|entry| entry.pinned) {
            let pinned = visible.remove(index);
            visible.push(pinned);
        }
        let clip = self.cliprompt_lines as usize;
        // CLIPROMPTLINES == 0 means no temporary prompt lines above command window.
        if clip == 0 {
            visible.clear();
        }
        let start = visible.len().saturating_sub(clip);
        let has_recent_history = start < visible.len();
        let history_rows = visible[start..]
            .iter()
            .fold(column![].spacing(0), |col, entry| {
                let kind = entry.kind.clone();
                let is_error = kind == EntryKind::Error;
                let entry_text = |value: String| {
                    let mut txt = text(value).size(11).style({
                        let kind = kind.clone();
                        move |theme: &Theme| iced::widget::text::Style {
                            color: Some(history_color(theme, &kind)),
                        }
                    });
                    if is_error {
                        txt = txt.font(iced::Font::DEFAULT.weight(iced::font::Weight::Bold));
                    }
                    txt
                };
                // The current step's prompt is the single pinned line. When the
                // step offers options, render them as clickable buttons inline
                // beside the prompt text — so options need never be typed and
                // don't clutter the prompt string itself. (#304) The buttons
                // already name every choice, so the prompt's own "[A / B / …]"
                // listing is dropped here (the history log keeps the full text).
                if entry.pinned && !self.step_options.is_empty() {
                    let shown = strip_option_listing(&entry.text, &self.step_options);
                    let mut r = row![entry_text(shown)].spacing(6).align_y(iced::Center);
                    for opt in &self.step_options {
                        let btn = button(text(opt.label.to_uppercase()).size(11))
                            .on_press(Message::CommandOptionPick(opt.keyword.clone()))
                            .padding([1, 6])
                            .style(|theme: &Theme, status| {
                                let palette = theme.palette();
                                let pair = if matches!(
                                    status,
                                    button::Status::Hovered | button::Status::Pressed
                                ) {
                                    palette.primary.weak
                                } else {
                                    palette.background.weakest
                                };
                                button::Style {
                                    background: Some(Background::Color(pair.color)),
                                    text_color: pair.text,
                                    border: Border {
                                        color: palette.background.neutral.color,
                                        width: 1.0,
                                        radius: 3.0.into(),
                                    },
                                    ..Default::default()
                                }
                            });
                        r = r.push(btn);
                    }
                    // Prompt text and chips wrap within the line's width, so a
                    // long option list (HATCHEDIT has 16) never clips a chip.
                    col.push(container(r.wrap().vertical_spacing(3)).padding([1, 8]))
                } else {
                    col.push(container(entry_text(entry.text.clone())).padding([1, 8]))
                }
            });
        let prompt = container(text(crate::tr!("command-line", "label")).size(11).style(
            |theme: &Theme| {
                let p = theme.palette();
                let color = accessible_accent_threshold(
                    p.success.base.color,
                    p.background.base.color,
                    p.background.base.text,
                    4.5,
                );
                iced::widget::text::Style {
                    color: Some(color),
                }
            },
        ))
        .padding([5, 8]);
        // Literal-space toggle: while active, every line behaves as if it
        // started with `>` — Space stays in the line instead of submitting, so
        // arguments with spaces (text strings, paths, `UCS Z 90` as one line)
        // can be typed. Persists until toggled off; a hand-typed leading `>`
        // lights the button too (same mode, one line only).
        let literal_active = self.literal_spaces || self.input.starts_with('>');
        let literal_btn = button(text(">").size(11))
            .on_press(Message::CommandLiteralToggle)
            .padding([2, 6])
            .style(move |theme: &Theme, status| {
                let palette = theme.palette();
                let pair = if literal_active {
                    palette.primary.weak
                } else if matches!(status, button::Status::Hovered | button::Status::Pressed) {
                    palette.background.weak
                } else {
                    palette.background.weakest
                };
                button::Style {
                    background: Some(Background::Color(pair.color)),
                    text_color: pair.text,
                    border: Border {
                        color: palette.background.neutral.color,
                        width: 1.0,
                        radius: 3.0.into(),
                    },
                    ..Default::default()
                }
            });
        let literal_tip = container(text(crate::tr!("command-line", "literal-spaces")).size(11))
            .padding([3, 6])
            .style(container::bordered_box);
        let literal_btn = tooltip(literal_btn, literal_tip, tooltip::Position::Top).gap(4);
        // While dynamic input is capturing keystrokes, the command-line
        // text field is left without an `on_input` handler so it can't
        // grab focus or swallow numeric keys — those flow through the
        // global key subscription into the dynamic-input fields instead.
        let mut input = text_input("", &self.input).id(cmd_input_id());
        if !dyn_capturing {
            input = input
                .on_input(Message::CommandInput)
                .on_submit(Message::CommandLineSubmit);
        }
        let input = input
            .size(11)
            .padding(Padding {
                top: 4.0,
                right: 30.0,
                bottom: 4.0,
                left: 6.0,
            })
            .style(|theme: &Theme, status| text_input::Style {
                value: text_color(theme),
                ..text_input::default(theme, status)
            });
        let input = crate::ui::text_util::CadInput::new(input)
            .command_submit(!dyn_capturing)
            .shortcut_chords(self.input.is_empty());
        // Autocomplete suggestions panel, shown above the input row
        // when the user has typed a prefix that matches at least one
        // command. Each row is a button — clicking it dispatches the
        // command directly.
        let autocomplete: Element<'_, Message> = if show_autocomplete {
            let matches = self.autocomplete_matches();
            if matches.is_empty() {
                container(column![]).height(0).into()
            } else {
                // Only a row the person highlighted is marked: Enter runs that
                // row, and nothing else in the list.
                let cursor = self.autocomplete_cursor;
                let mut col = column![].spacing(0).width(Length::Fill);
                for (idx, cmd) in matches.iter().enumerate() {
                    let is_selected = cursor == Some(idx);
                    // Every row keeps the icon's width so names line up.
                    let icon: Element<'_, Message> =
                        match crate::modules::registry::command_icon(cmd) {
                            Some(bytes) => crate::ui::icons::semantic(bytes, 14.0),
                            None => Space::new().width(14.0).into(),
                        };
                    let label = row![icon, text(cmd.clone()).size(11)]
                        .spacing(6)
                        .align_y(iced::Center);
                    let row = button(label)
                        .on_press(Message::CommandSuggestionPick(cmd.clone()))
                        .width(Length::Fill)
                        .padding([2, 8])
                        .style(move |theme: &Theme, status| {
                            let palette = theme.palette();
                            let pair = if is_selected {
                                palette.primary.weak
                            } else if matches!(
                                status,
                                button::Status::Hovered | button::Status::Pressed
                            ) {
                                palette.background.weak
                            } else {
                                palette.background.base
                            };
                            button::Style {
                                background: Some(Background::Color(pair.color)),
                                text_color: pair.text,
                                border: Border::default(),
                                ..Default::default()
                            }
                        });
                    col = col.push(row);
                }
                container(col)
                    .style(container::bordered_box)
                    .width(Length::Fill)
                    .into()
            }
        } else {
            container(column![]).height(0).into()
        };

        // Dropdown trigger next to the input. Clicking it pops up the
        // full backlog (everything pushed since the app started) so the
        // user can recover anything that has already faded off the
        // overlay.
        let dropdown_icon = if self.history_open {
            crate::ui::icons::themed_arrow_down(11.0)
        } else {
            crate::ui::icons::themed_arrow_right(11.0)
        };
        let dropdown_btn = button(dropdown_icon)
            .on_press(Message::CommandHistoryToggle)
            .style(button::text)
            .padding([4, 8]);
        let input_with_history = stack![
            input,
            container(dropdown_btn)
                .width(Length::Fill)
                .height(Length::Fill)
                .align_x(iced::alignment::Horizontal::Right)
                .align_y(iced::alignment::Vertical::Center),
        ]
        .width(Length::Fill);
        let (mcp_tooltip, mcp_tone) = mcp_status(control_enabled, control_busy, pick_pending);
        let mcp_btn = button(text("MCP").size(11))
            .on_press(Message::ControlToggle)
            .style(move |theme: &Theme, status| {
                let tone = mcp_tone.pair(&theme.palette());
                let mut style = button::subtle(theme, status);
                style.background = Some(Background::Color(tone.color));
                style.text_color = tone.text;
                style.border.color = tone.color;
                style.border.width = 1.0;
                style
            })
            .padding([2, 6]);
        let mcp_tip = container(text(t!(mcp_tooltip)).size(11))
            .padding([3, 6])
            .style(container::bordered_box);
        let mcp_btn = container(tooltip(mcp_btn, mcp_tip, tooltip::Position::Top).gap(4))
            .padding(Padding {
                top: 0.0,
                right: 6.0,
                bottom: 0.0,
                left: 0.0,
            });
        let graph_btn = button(crate::ui::icons::themed(crate::ui::icons::NODE_GRAPH, 13.0))
            .on_press(Message::Graph(crate::ui::node_graph::GraphMsg::Toggle))
            .style(move |theme: &Theme, status| {
                if graph_open {
                    button::primary(theme, status)
                } else {
                    button::subtle(theme, status)
                }
            })
            .padding([2, 6]);
        let graph_tip = container(text(t!("Node graph")).size(11))
            .padding([3, 6])
            .style(container::bordered_box);
        let graph_btn = tooltip(graph_btn, graph_tip, tooltip::Position::Top).gap(4);
        let hide_btn = tooltip(
            button(text("×").size(13))
                .on_press(Message::CommandLineToggle)
                .style(button::text)
                .padding([2, 6]),
            text(t!("Hide command line (Ctrl+9)")),
            tooltip::Position::Top,
        );
        // Recent commands: the button at the left of the prompt row opens the list
        // above the input row. Hover is reported for the button and for the list,
        // so a left press on either keeps the list open while a press elsewhere
        // closes it (see `close_recent_list_for_press_elsewhere`).
        let recent_entries = self.recent_command_list();
        let recent_open = self.recent_open;
        let recent_btn = button(crate::ui::icons::themed(crate::ui::icons::RECENT, 13.0))
            .on_press_maybe((!recent_entries.is_empty()).then_some(Message::CommandRecentToggle))
            .style(move |theme: &Theme, status| {
                if recent_open {
                    button::primary(theme, status)
                } else {
                    button::subtle(theme, status)
                }
            })
            .padding([2, 6]);
        let recent_btn = mouse_area(recent_btn)
            .on_enter(Message::CommandRecentHover(true))
            .on_exit(Message::CommandRecentHover(false));
        let recent_tip = container(text(t!("Recent commands")).size(11))
            .padding([3, 6])
            .style(container::bordered_box);
        let recent_btn = tooltip(recent_btn, recent_tip, tooltip::Position::Top).gap(4);
        let recent_list: Element<'a, Message> = if recent_open {
            let body: Element<'a, Message> = if recent_entries.is_empty() {
                container(
                    text(t!("No recent commands"))
                        .size(11)
                        .style(|theme: &Theme| iced::widget::text::Style {
                            color: Some(theme.palette().background.base.text.scale_alpha(0.72)),
                        }),
                )
                .padding([3, 8])
                .into()
            } else {
                let mut rows = column![].spacing(0).width(Length::Fill);
                for cmd in &recent_entries {
                    rows = rows.push(
                        button(text(cmd.clone()).size(11))
                            .on_press(Message::CommandRecentPick(cmd.clone()))
                            .width(Length::Fill)
                            .padding([2, 8])
                            .style(|theme: &Theme, status| {
                                let palette = theme.palette();
                                let pair = if matches!(
                                    status,
                                    button::Status::Hovered | button::Status::Pressed
                                ) {
                                    palette.background.weak
                                } else {
                                    palette.background.base
                                };
                                button::Style {
                                    background: Some(Background::Color(pair.color)),
                                    text_color: pair.text,
                                    border: Border::default(),
                                    ..Default::default()
                                }
                            }),
                    );
                }
                let shown = recent_entries.len().min(RECENT_LIST_ROWS) as f32;
                scrollable(rows)
                    .height(Length::Fixed(shown * RECENT_ROW_HEIGHT))
                    .into()
            };
            mouse_area(
                container(body)
                    .style(container::bordered_box)
                    .width(Length::Fill),
            )
            .on_enter(Message::CommandRecentListHover(true))
            .on_exit(Message::CommandRecentListHover(false))
            .into()
        } else {
            container(column![]).height(0).into()
        };
        let input_row = row![
            recent_btn,
            prompt,
            literal_btn,
            input_with_history,
            graph_btn,
            mcp_btn,
            hide_btn
        ]
        .spacing(4)
        .align_y(iced::Center);

        // Full backlog dropdown — appears ABOVE the input pill when open. The
        // whole log is rendered in ONE read-only `text_editor` (backed by
        // `history_content`) rather than per-line labels, so a single mouse
        // drag selects across lines and Ctrl+C copies the lot — issue #232.
        // Edits are dropped in the update handler, keeping it read-only. A
        // surrounding scrollable supplies the visible scrollbar while
        // `opaque` stops its mouse-wheel events reaching the drawing behind it.
        let dropdown: Element<'a, Message> = if self.history_open {
            let history_height = self
                .history_height
                .clamp(HISTORY_HEIGHT_MIN, history_max_height(window_height));
            let log = text_editor(history_content)
                .on_action(Message::CommandHistoryEdit)
                .size(11)
                .padding([2, 8])
                .height(Length::Shrink)
                .highlight_with::<HistoryHighlighter>(
                    self.history_highlight_settings(),
                    history_highlight_format,
                )
                .style(|theme: &Theme, _status| {
                    let palette = theme.palette();
                    text_editor::Style {
                        background: Background::Color(palette.background.base.color),
                        border: Border::default(),
                        placeholder: palette.background.base.text.scale_alpha(0.72),
                        value: palette.background.base.text,
                        selection: palette.primary.base.color.scale_alpha(0.5),
                    }
                });
            let log = scrollable(log)
                .id(iced::widget::Id::new(HISTORY_SCROLL_ID))
                .height(Length::Fixed(history_height))
                .direction(scrollable::Direction::Vertical(
                    scrollable::Scrollbar::new().width(8).scroller_width(6),
                ))
                .anchor_bottom();
            // Header strip: a Copy-all and a Clear button pinned above the log.
            let copy_btn = button(
                row![
                    crate::ui::icons::themed_success(crate::ui::icons::COPY, 11.0),
                    text(t!("Copy")).size(11),
                ]
                .spacing(4)
                .align_y(iced::Center),
            )
            .on_press(Message::CommandHistoryCopy)
            .style(header_btn_style)
            .padding([2, 6]);
            let clear_btn = button(
                row![
                    crate::ui::icons::themed_warning(crate::ui::icons::TRASH, 11.0),
                    text(t!("Clear")).size(11),
                ]
                .spacing(4)
                .align_y(iced::Center),
            )
            .on_press(Message::CommandHistoryClear)
            .style(header_btn_style)
            .padding([2, 6]);
            // Collapses the console back to the single input line (#1094).
            let collapse_btn = button(crate::ui::icons::themed_arrow_down(11.0))
                .on_press(Message::CommandHistoryToggle)
                .style(header_btn_style)
                .padding([2, 6]);
            let header = container(
                row![Space::new().width(Length::Fill), copy_btn, clear_btn, collapse_btn]
                    .spacing(6)
                    .align_y(iced::Center),
            )
            .width(Length::Fill)
            .padding([2, 8]);
            let panel = container(column![header, log])
                .width(Length::Fill)
                .padding(Padding { top: 2.0, right: 8.0, bottom: 4.0, left: 8.0 });
            let resize = iced::widget::mouse_area(
                container(crate::ui::icons::themed_primary(
                    crate::ui::icons::RESIZE,
                    15.0,
                ))
                .padding([0, 2]),
            )
            .on_press(Message::CommandHistoryResizeGrab)
            .on_double_click(Message::CommandHistoryHeightReset)
            .interaction(iced::mouse::Interaction::ResizingVertically);
            let panel = stack![
                panel,
                container(resize)
                    .width(Length::Fill)
                    .height(Length::Fill)
                    .align_x(iced::alignment::Horizontal::Left)
                    .align_y(iced::alignment::Vertical::Top),
            ];
            opaque(panel).into()
        } else {
            container(column![]).height(0).into()
        };

        // The transient recent lines and the full archive are two views of the
        // same history. Showing both while the archive is open creates a fake
        // second history region and visually disconnects the input row (#555).
        let recent_history: Element<'a, Message> = if self.history_open || !has_recent_history {
            container(column![]).height(0).into()
        } else {
            container(history_rows)
                .style(|theme: &Theme| container::Style {
                    background: Some(Background::Color(theme.palette().background.base.color)),
                    ..Default::default()
                })
                .width(Length::Fill)
                .padding([2, 0])
                .into()
        };
        let history_divider: Element<'a, Message> = if self.history_open {
            rule::horizontal(1).into()
        } else {
            container(column![]).height(0).into()
        };

        let history_open = self.history_open;
        container(
            column![
                autocomplete,
                dropdown,
                recent_history,
                history_divider,
                recent_list,
                container(input_row)
                    .style(|theme: &Theme| {
                        let palette = theme.palette();
                        container::Style {
                            background: Some(Background::Color(palette.background.weakest.color)),
                            ..Default::default()
                        }
                    })
                    .width(Length::Fill)
                    // Match the drawing tab bar / status bar height, and vertically
                    // centre the prompt/input/dropdown within it (issue #216).
                    .center_y(Length::Fixed(30.0)),
            ]
            .width(Length::Fill),
        )
        .style(move |theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.base.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: if history_open { 1.0 } else { 0.0 },
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .width(Length::Fill.max(720.0))
        .into()
    }
}

/// Command names matching `needle`, ranked for autocomplete: case-insensitive
/// substring match (typing `LEADER` surfaces `LEADER`, `MLEADER`, `QLEADER`),
/// prefix matches first, then alphabetical, capped at [`AUTOCOMPLETE_LIMIT`].
/// Shared by the suggestion popup and the Enter-key closest-match fallback so
/// both agree on the top suggestion.
///
/// Names come from `crate::command::all_registered_command_names()` — the
/// compile-time `inventory` registry — merged with `dynamic`, the command names
/// contributed by loaded plugins (runtime, so they can't be `&'static`; see
/// #272). Returns owned strings to carry both sources.
///
/// `aliases` is the `alias → command` table. Aliases themselves are dropped from
/// the results, so a terse `CC` is typeable and dispatches (via the alias table)
/// but never clutters the suggestions — only its target `COPYCLIP` is offered.
/// And when the whole input is an alias, its target command is forced to the top
/// so the highlighted suggestion matches what pressing Enter actually runs
/// (typing `AA` highlights `AREA`, `L` highlights `LINE`). (#288)
pub fn ranked_matches(
    needle: &str,
    dynamic: &[String],
    aliases: &rustc_hash::FxHashMap<String, String>,
) -> Vec<String> {
    let needle = needle.trim().to_uppercase();
    if needle.is_empty() {
        return Vec::new();
    }
    let mut matches: Vec<String> = crate::command::all_registered_command_names()
        .into_iter()
        .map(|cmd| cmd.to_string())
        // Plugin names are uppercased to match the built-ins and the needle,
        // so ranking and display stay consistent across both sources.
        .chain(dynamic.iter().map(|cmd| cmd.to_uppercase()))
        // The dash forms (`-PURGE`) are offered only once the line starts with a
        // dash, so an ordinary `L` or `P` never suggests `-LAYER`.
        .chain(if needle.starts_with('-') {
            crate::command::dash_form_names()
        } else {
            Vec::new()
        })
        // Hide aliases (keys of the table); their target command still shows.
        .filter(|cmd| cmd.contains(&needle) && !aliases.contains_key(cmd))
        .collect();
    matches.sort();
    matches.dedup();
    // Prefix matches rank above mid-string ones, then alphabetical so the
    // order is stable as the user keeps typing.
    matches.sort_by(|a, b| {
        (!a.starts_with(&needle))
            .cmp(&!b.starts_with(&needle))
            .then_with(|| a.cmp(b))
    });
    // If the entire input is an alias, its target is what Enter runs, so make it
    // the first (highlighted) suggestion — even when the target has no substring
    // overlap with the alias (`AA` → `AREA`) and so wouldn't otherwise appear.
    if let Some(target) = aliases.get(&needle) {
        matches.retain(|m| m != target);
        matches.insert(0, target.clone());
    }
    // A dash alias works the same way: `-L` leads with `-LINE`, the dash form of
    // the command the alias `L` names.
    if let Some(target) = needle.strip_prefix('-').and_then(|bare| aliases.get(bare)) {
        let dash = format!("-{target}");
        if matches.contains(&dash) {
            matches.retain(|m| *m != dash);
            matches.insert(0, dash);
        }
    }
    matches.truncate(AUTOCOMPLETE_LIMIT);
    matches
}

/// Flat button style for the history dropdown's Copy / Clear strip: a subtle
/// filled pill that brightens on hover.
fn header_btn_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.palette();
    let pair = if matches!(status, button::Status::Hovered | button::Status::Pressed) {
        palette.background.weak
    } else {
        palette.background.weakest
    };
    button::Style {
        background: Some(Background::Color(pair.color)),
        text_color: pair.text,
        border: Border {
            color: palette.background.neutral.color,
            width: 1.0,
            radius: 3.0.into(),
        },
        ..Default::default()
    }
}

/// The user's command-line text colour, packed `0x01RRGGBB`; 0 keeps the
/// theme's. Global because the history highlighter takes a plain `fn`.
static TEXT_COLOR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn set_text_color(rgb: Option<[u8; 3]>) {
    let packed = rgb.map_or(0, |[r, g, b]| 1 << 24 | u32::from_be_bytes([0, r, g, b]));
    TEXT_COLOR.store(packed, std::sync::atomic::Ordering::Relaxed);
}

fn user_text_color() -> Option<Color> {
    match TEXT_COLOR.load(std::sync::atomic::Ordering::Relaxed) {
        0 => None,
        packed => {
            let [_, r, g, b] = packed.to_be_bytes();
            Some(Color::from_rgb8(r, g, b))
        }
    }
}

fn text_color(theme: &Theme) -> Color {
    user_text_color().unwrap_or(theme.palette().background.base.text)
}

fn history_color(theme: &Theme, kind: &EntryKind) -> Color {
    let palette = theme.palette();
    match kind {
        EntryKind::Command => text_color(theme),
        EntryKind::Output => text_color(theme).scale_alpha(0.72),
        EntryKind::Error => palette.danger.base.color,
        EntryKind::Info => user_text_color().unwrap_or_else(|| {
            accessible_accent_threshold(
                palette.primary.base.color,
                palette.background.base.color,
                palette.background.base.text,
                4.5,
            )
        }),
    }
}

fn history_highlight_format(
    kind: &EntryKind,
    theme: &Theme,
) -> iced::advanced::text::highlighter::Format<iced::Font> {
    iced::advanced::text::highlighter::Format {
        color: Some(history_color(theme, kind)),
        font: match kind {
            EntryKind::Error => Some(iced::Font::DEFAULT.weight(iced::font::Weight::Bold)),
            _ => None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::{
        format_error, history_highlight_format, mcp_status, ranked_matches, CommandLine, EntryKind,
        ERROR_PREFIX, INFO_PREFIX,
    };
    use crate::t;
    use iced::Color;
    use rustc_hash::FxHashMap;

    fn aliases(pairs: &[(&str, &str)]) -> FxHashMap<String, String> {
        pairs
            .iter()
            .map(|(a, c)| (a.to_string(), c.to_string()))
            .collect()
    }

    #[test]
    fn a_warning_is_shown_without_counting_as_a_failed_command() {
        let mut line = CommandLine::new();
        let revision = line.error_revision;
        line.push_warning("GPU unavailable");
        let last = line.history.last().expect("warning must be appended");
        assert_eq!(last.kind, super::EntryKind::Error);
        assert!(last.text.ends_with("GPU unavailable"), "{}", last.text);
        assert_eq!(line.error_revision, revision);
        assert!(line.last_error.is_none());
    }

    #[test]
    fn mcp_status_distinguishes_off_ready_and_busy() {
        assert_eq!(mcp_status(false, false, false).0, "MCP control is off");
        assert_eq!(mcp_status(true, false, false).0, "MCP control is ready");
        assert_eq!(mcp_status(true, true, false).0, "MCP is handling a request");
        // A parked pick outranks the plain busy state: the person must act.
        assert_eq!(
            mcp_status(true, true, true).0,
            "MCP is waiting for you to pick — Enter confirms, Esc cancels"
        );
    }

    #[test]
    fn mcp_pill_fill_and_text_come_from_its_palette_category() {
        use crate::ui::style::graphite_theme::{graphite_amber, graphite_light};
        fn rgb(hex: u32) -> Color {
            Color::from_rgb8((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
        }
        let (amber_theme, light_theme) = (graphite_amber(), graphite_light());
        let (amber, light) = (amber_theme.palette(), light_theme.palette());
        // Each state with its category's fill and text on Graphite Amber and on
        // Graphite Light, from the token table.
        let cases = [
            (mcp_status(false, false, false).1, (0xFF7B6B, 0x0F1114), (0xC93A2E, 0xFFFFFF)),
            (mcp_status(true, true, true).1, (0xFFB020, 0x1A1405), (0x1F6FD1, 0xFFFFFF)),
            (mcp_status(true, true, false).1, (0xFF8A3D, 0x0F1114), (0xA35F00, 0xFFFFFF)),
            (mcp_status(true, false, false).1, (0x4CC38A, 0x0F1114), (0x1E8E5A, 0xFFFFFF)),
        ];
        for (tone, (amber_fill, amber_text), (light_fill, light_text)) in cases {
            let a = tone.pair(amber);
            assert_eq!((a.color, a.text), (rgb(amber_fill), rgb(amber_text)), "{tone:?} on Amber");
            let l = tone.pair(light);
            assert_eq!((l.color, l.text), (rgb(light_fill), rgb(light_text)), "{tone:?} on Light");
        }
    }

    #[test]
    fn dynamic_plugin_commands_surface_in_autocomplete() {
        let none = FxHashMap::default();
        // No built-in command contains the plugin prefix, so an empty pool
        // yields nothing — reproducing the #272 bug's blind autocomplete.
        assert!(ranked_matches("LS_", &[], &none).is_empty());
        // A loaded plugin's commands become typeable, case-insensitively, and
        // the prefix substring surfaces every one of them.
        let pool = vec!["LS_LABEL".to_string(), "ls_autolabel".to_string()];
        let m = ranked_matches("LS_", &pool, &none);
        assert!(m.contains(&"LS_LABEL".to_string()), "got {m:?}");
        assert!(m.contains(&"LS_AUTOLABEL".to_string()), "got {m:?}");
    }

    #[test]
    fn builtin_commands_still_match_with_an_empty_pool() {
        let m = ranked_matches("LINE", &[], &FxHashMap::default());
        assert!(m.iter().any(|c| c == "LINE"), "got {m:?}");
    }

    #[test]
    fn aliases_are_hidden_but_their_command_survives() {
        // The alias `L` is dropped from suggestions while `LINE` (its target)
        // still appears. (#288)
        let a = aliases(&[("L", "LINE")]);
        let m = ranked_matches("L", &[], &a);
        assert!(
            !m.iter().any(|c| c == "L"),
            "alias L should be hidden: {m:?}"
        );
        assert!(m.iter().any(|c| c == "LINE"), "LINE should remain: {m:?}");
    }

    #[test]
    fn exact_alias_forces_its_target_to_the_top() {
        // Typing a full alias highlights the command Enter will run, even when
        // the target shares no substring with the alias (`AA` → `AREA`). (#288)
        let a = aliases(&[("AA", "AREA"), ("L", "LINE")]);
        let m = ranked_matches("AA", &[], &a);
        assert_eq!(m.first().map(String::as_str), Some("AREA"), "got {m:?}");
        let m = ranked_matches("L", &[], &a);
        assert_eq!(m.first().map(String::as_str), Some("LINE"), "got {m:?}");
    }

    #[test]
    fn a_suggestion_is_not_chosen_until_the_person_highlights_it() {
        // Typing `LT` with no alias table lists `LTSCALE` first. Enter must not
        // run it on its own: AutoCAD runs only the suggestion the person
        // highlights with the arrow keys or the mouse. The first Down press
        // highlights the first row.
        let mut line = CommandLine::new();
        line.clear_history();
        line.command_aliases = FxHashMap::default();
        line.input = "LT".to_string();
        line.autocomplete_cursor = None;
        let matches = line.autocomplete_matches();
        assert_eq!(
            matches.first().map(String::as_str),
            Some("LTSCALE"),
            "got {matches:?}"
        );
        assert_eq!(line.selected_suggestion(), None);
        assert!(line.autocomplete_next());
        assert_eq!(
            line.selected_suggestion().as_deref(),
            Some("LTSCALE"),
            "the highlighted row is what Enter runs"
        );
    }

    #[test]
    fn an_alias_target_is_not_chosen_until_highlighted() {
        // With the `LT` → `LINETYPE` alias the target leads the list, but the
        // alias itself runs through the alias table on Enter, never through a
        // highlight the person did not make.
        let mut line = CommandLine::new();
        line.clear_history();
        line.command_aliases = aliases(&[("LT", "LINETYPE"), ("LTS", "LTSCALE")]);
        line.input = "LT".to_string();
        line.autocomplete_cursor = None;
        assert_eq!(
            line.autocomplete_matches().first().map(String::as_str),
            Some("LINETYPE"),
            "got {:?}",
            line.autocomplete_matches()
        );
        assert_eq!(line.selected_suggestion(), None);
    }

    #[test]
    fn no_preselection_without_matches_or_input() {
        let mut line = CommandLine::new();
        line.clear_history();
        line.input = String::new();
        line.autocomplete_cursor = None;
        assert_eq!(line.selected_suggestion(), None);
        line.input = "ZZZ_NO_SUCH_COMMAND".to_string();
        assert_eq!(line.selected_suggestion(), None);
    }

    #[test]
    fn history_markers_and_copy_text_are_clean() {
        let mut line = CommandLine::new();
        line.clear_history();
        let command = "LINE";
        let info = "Object selected.";
        let error = "Unable to save: file is in use.";
        let output = "12.5, 7.0\nraw output";

        line.push_command(command);
        line.push_info(info);
        line.push_error(error);
        line.push_output(output);

        let expected = vec![
            format!("❯ {} {command}", t!("Command:")),
            format!("{INFO_PREFIX}{info}"),
            format!("{ERROR_PREFIX}{}: {error}", t!("Invalid").to_uppercase()),
            output.to_string(),
        ];
        let actual = line
            .history
            .iter()
            .map(|entry| entry.text.as_str())
            .collect::<Vec<_>>();
        assert_eq!(
            actual,
            expected.iter().map(String::as_str).collect::<Vec<_>>()
        );
        assert_eq!(
            line.history
                .iter()
                .map(|entry| entry.kind.clone())
                .collect::<Vec<_>>(),
            vec![
                EntryKind::Command,
                EntryKind::Info,
                EntryKind::Error,
                EntryKind::Output,
            ]
        );

        let plain = line.history_plain_text();
        assert!(!plain.contains('*'));
        assert_eq!(plain, expected.join("\n"));
        assert_eq!(line.history[3].text.as_bytes(), output.as_bytes());
    }

    #[test]
    fn error_history_uses_bold_highlight_format() {
        let theme = iced::Theme::Light;
        let bold = iced::Font::DEFAULT.weight(iced::font::Weight::Bold);
        assert_eq!(
            history_highlight_format(&EntryKind::Error, &theme).font,
            Some(bold)
        );
        for kind in [EntryKind::Command, EntryKind::Info, EntryKind::Output] {
            assert_eq!(history_highlight_format(&kind, &theme).font, None);
        }
    }

    #[test]
    fn issue_498_repeated_save_error_is_not_duplicated() {
        let mut line = CommandLine::new();
        let initial_len = line.history.len();
        let message = t!("Unable to save: file is in use.");
        let expected_error = format_error(message.as_ref());
        line.push_error_once(message.as_ref());
        line.push_error_once(message.as_ref());
        assert_eq!(line.history.len(), initial_len + 1);
        assert_eq!(
            line.history.last().map(|entry| entry.text.as_str()),
            Some(expected_error.as_str())
        );
        assert!(!line.history_plain_text().contains('*'));
    }

    #[test]
    fn command_recall_walks_both_directions_and_restores_the_draft() {
        let mut line = CommandLine::new();
        for command in ["LINE", "LINE", "CIRCLE"] {
            line.record_recent(command);
        }
        line.input = "PARTIAL".to_string();

        line.history_prev();
        assert_eq!(line.input, "CIRCLE");
        line.history_prev();
        assert_eq!(line.input, "LINE");
        line.history_prev();
        assert_eq!(line.input, "LINE");
        line.history_next();
        assert_eq!(line.input, "CIRCLE");
        line.history_next();
        assert_eq!(line.input, "PARTIAL");
        assert_eq!(
            line.cmd_recall,
            vec!["LINE".to_string(), "CIRCLE".to_string()]
        );
    }

    #[test]
    fn recalled_command_can_be_edited_before_submit() {
        let mut line = CommandLine::new();
        line.record_recent("MOVE");
        line.history_prev();
        line.input.push_str(" 0,0 10,0");
        let submitted = line.submit().expect("edited command");
        assert_eq!(submitted, "MOVE 0,0 10,0");
        line.record_recent(&submitted);
        assert_eq!(
            line.cmd_recall.last().map(String::as_str),
            Some("MOVE 0,0 10,0")
        );
    }

    #[test]
    fn commandline_fade_defaults_to_3000ms() {
        let line = CommandLine::new();
        assert_eq!(line.commandline_fade_ms(), 3000);
    }

    #[test]
    fn commandline_fade_zero_never_fades() {
        let mut line = CommandLine::new();
        line.push_info("transient");
        assert!(line.has_visible_history());
        assert!(line.has_expiring_history());
        line.set_commandline_fade_ms(0);
        // At 0, entries never fade so history stays visible, but no timer tick is needed.
        assert!(line.has_visible_history());
        assert_eq!(line.visible_history_count(), 3);
        assert!(!line.has_expiring_history());
        // Pinned step prompt still shows at 0.
        line.set_step_prompt(Some("Specify point:".to_string()));
        assert!(line.has_visible_history());
        assert!(!line.has_expiring_history());
    }

    #[test]
    fn info_entries_carry_prefix_marker() {
        let mut line = CommandLine::new();
        line.push_info("Object selected.");
        assert_eq!(
            line.history.last().map(|entry| entry.text.as_str()),
            Some("ⓘ Object selected.")
        );
        assert_eq!(
            line.history.last().map(|entry| &entry.kind),
            Some(&EntryKind::Info)
        );
    }

    #[test]
    fn every_option_chip_of_a_long_step_stays_inside_the_line_and_clickable() {
        // HATCHEDIT offers 16 keys; the line is at most 720 px wide. Each chip
        // must be laid out inside that width (wrapping onto more rows) and
        // still click through to its keyword.
        let keywords = [
            "ADD",
            "REMOVE",
            "IGNORE",
            "OUTER",
            "NORMAL",
            "PATTERN",
            "SOLID",
            "GRADIENT",
            "SCALE",
            "ANGLE",
            "ORIGIN",
            "ASSOCIATIVE",
            "BOUNDARY",
            "BACKGROUND",
            "TRANSPARENCY",
            "UNDO",
        ];
        let options: Vec<crate::command::CmdOption> = keywords
            .iter()
            .map(|k| crate::command::CmdOption::new(&k.to_lowercase(), k))
            .collect();
        let mut line = CommandLine::new();
        line.clear_history();
        line.set_step_prompt(Some("Select hatch to edit:".to_string()));
        line.set_step_options(options);
        let content = iced::widget::text_editor::Content::new();
        let element = line.view(false, false, &content, 768.0, false, false, false, false);
        let mut ui = iced_test::simulator(element);

        let mut rows = std::collections::BTreeSet::new();
        for label in keywords {
            let label = label.to_string();
            let target = ui
                .find(label.clone())
                .unwrap_or_else(|e| panic!("chip {label} is not in the line: {e:?}"));
            let bounds = iced_test::selector::Bounded::bounds(&target);
            assert!(
                bounds.x >= 0.0 && bounds.x + bounds.width <= 720.5,
                "chip {label} is outside the 720 px line: {bounds:?}"
            );
            assert!(
                iced_test::selector::Bounded::visible_bounds(&target).is_some(),
                "chip {label} is clipped out of view"
            );
            rows.insert(bounds.y as i32);
        }
        assert!(
            rows.len() >= 2,
            "16 chips must wrap onto more than one row: {rows:?}"
        );

        for label in keywords {
            ui.click(label.to_string())
                .unwrap_or_else(|e| panic!("chip {label} cannot be clicked: {e:?}"));
        }
        let picked: Vec<String> = ui
            .into_messages()
            .filter_map(|message| match message {
                crate::app::Message::CommandOptionPick(keyword) => Some(keyword),
                _ => None,
            })
            .collect();
        assert_eq!(picked, keywords.map(str::to_string).to_vec());
    }

    #[test]
    fn set_step_prompt_reuses_push_info_entry() {
        let mut line = CommandLine::new();
        let initial_len = line.history.len();
        line.push_info("Specify first point:");
        assert_eq!(line.history.len(), initial_len + 1);
        line.set_step_prompt(Some("Specify first point:".to_string()));
        assert_eq!(
            line.history.len(),
            initial_len + 1,
            "prompt must reuse push_info entry without duplicating"
        );
        let last = line.history.last().unwrap();
        assert!(last.pinned);
        assert_eq!(last.text, "ⓘ Specify first point:");
    }

    /// Q1-005: the history keeps every line up to its bound, then drops the oldest
    /// in chunks and counts what it dropped, so a listing can say what is missing.
    #[test]
    fn history_counts_the_lines_it_drops_at_its_bound() {
        use super::MAX_HISTORY;
        let mut line = CommandLine::default();
        for n in 0..MAX_HISTORY {
            line.push_output(&format!("line {n}"));
        }
        assert_eq!(line.lines_left_out(), 0);
        assert_eq!(line.history.len(), MAX_HISTORY);
        line.push_output("one more");
        let dropped = line.lines_left_out();
        assert!(dropped > 0, "the oldest lines are counted as dropped");
        assert_eq!(line.history.len() + dropped, MAX_HISTORY + 1, "every line is kept or counted");
        assert_eq!(line.history.last().unwrap().text, "one more");
        assert!(line.history.iter().all(|entry| entry.text != "line 0"), "the oldest line is the one dropped");
    }

    /// A command line holding the given recorded commands (oldest first).
    fn recorded(names: &[&str]) -> CommandLine {
        let mut line = CommandLine::new();
        line.clear_history();
        for name in names {
            line.record_recent(name);
        }
        line
    }

    #[test]
    fn recent_list_is_newest_first_and_one_entry_per_command() {
        let line = recorded(&["LINE", "CIRCLE", "LINE", "MOVE"]);
        assert_eq!(line.recent_command_list(), vec!["MOVE", "LINE", "CIRCLE"]);
    }

    #[test]
    fn recent_list_matches_commands_case_insensitively_and_keeps_the_newest_spelling() {
        let line = recorded(&["line", "CIRCLE", "LINE"]);
        assert_eq!(line.recent_command_list(), vec!["LINE", "CIRCLE"]);
        let line = recorded(&["LINE", "CIRCLE", "line"]);
        assert_eq!(line.recent_command_list(), vec!["line", "CIRCLE"]);
    }

    #[test]
    fn recent_list_holds_no_more_than_the_recorded_commands() {
        let names: Vec<String> = (0..60).map(|n| format!("CMD{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let line = recorded(&refs);
        let list = line.recent_command_list();
        assert_eq!(list.len(), 50, "the recorded history keeps 50 commands");
        assert_eq!(list.first().map(String::as_str), Some("CMD59"));
        assert_eq!(list.last().map(String::as_str), Some("CMD10"));
    }

    #[test]
    fn the_open_list_shows_newest_first_and_choosing_an_entry_picks_it() {
        let mut line = recorded(&["LINE", "CIRCLE", "LINE", "MOVE"]);
        line.toggle_recent_list();
        let content = iced::widget::text_editor::Content::new();
        let element = line.view(false, false, &content, 768.0, false, false, false, false);
        let mut ui = iced_test::simulator(element);
        let moved =
            iced_test::selector::Bounded::bounds(&ui.find("MOVE").expect("MOVE is listed")).y;
        let lined =
            iced_test::selector::Bounded::bounds(&ui.find("LINE").expect("LINE is listed")).y;
        let circled =
            iced_test::selector::Bounded::bounds(&ui.find("CIRCLE").expect("CIRCLE is listed")).y;
        assert!(
            moved < lined && lined < circled,
            "newest first: MOVE {moved}, LINE {lined}, CIRCLE {circled}"
        );
        ui.click("LINE").expect("LINE can be chosen");
        let picked: Vec<String> = ui
            .into_messages()
            .filter_map(|message| match message {
                crate::app::Message::CommandRecentPick(cmd) => Some(cmd),
                _ => None,
            })
            .collect();
        assert_eq!(picked, vec!["LINE".to_string()]);
    }

    #[test]
    fn an_open_list_with_no_recent_commands_shows_the_empty_state() {
        let mut line = recorded(&[]);
        line.toggle_recent_list();
        assert!(line.recent_list_open());
        assert!(line.recent_command_list().is_empty());
        let content = iced::widget::text_editor::Content::new();
        let element = line.view(false, false, &content, 768.0, false, false, false, false);
        let mut ui = iced_test::simulator(element);
        let empty = t!("No recent commands").into_owned();
        assert!(ui.find(empty.as_str()).is_ok(), "the empty state is shown");
    }

    /// A drawing with the command line focused and empty.
    fn drawing() -> crate::app::OpenCADStudio {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    /// Type a command name and press Enter, as the person at the keyboard does.
    fn type_and_enter(app: &mut crate::app::OpenCADStudio, text: &str) {
        let _ = app.update(crate::app::Message::CommandInput(text.to_string()));
        let _ = app.update(crate::app::Message::CommandLineSubmit);
    }

    /// What a submitted command leaves behind: the command that is running, the
    /// newest history line, and the text left in the input.
    fn submit_outcome(
        app: &crate::app::OpenCADStudio,
    ) -> (Option<&'static str>, Option<String>, String) {
        let line = app.command_line_for_test();
        (
            app.active_command_name_for_test(),
            line.history.last().map(|entry| entry.text.clone()),
            line.input.clone(),
        )
    }

    #[test]
    fn the_list_holds_the_commands_the_drawing_ran_newest_first() {
        let mut app = drawing();
        for name in ["CIRCLE", "LINE", "CIRCLE"] {
            type_and_enter(&mut app, name);
            let _ = app.update(crate::app::Message::CommandEscape);
        }
        assert_eq!(
            app.command_line_for_test().recent_command_list(),
            vec!["CIRCLE", "LINE"]
        );
    }

    #[test]
    fn choosing_an_entry_runs_it_exactly_as_typing_it_and_pressing_enter() {
        let mut typed = drawing();
        type_and_enter(&mut typed, "CIRCLE");
        let _ = typed.update(crate::app::Message::CommandEscape);
        type_and_enter(&mut typed, "CIRCLE");
        let typed_outcome = submit_outcome(&typed);

        let mut picked = drawing();
        type_and_enter(&mut picked, "CIRCLE");
        let _ = picked.update(crate::app::Message::CommandEscape);
        let _ = picked.update(crate::app::Message::CommandRecentToggle);
        let _ = picked.update(crate::app::Message::CommandRecentPick("CIRCLE".to_string()));

        assert_eq!(picked.active_command_name_for_test(), Some("CIRCLE"));
        assert_eq!(submit_outcome(&picked), typed_outcome);
        assert!(
            !picked.command_line_for_test().recent_list_open(),
            "choosing an entry closes the list"
        );
    }

    #[test]
    fn escape_closes_the_recent_list_and_leaves_the_running_command() {
        let mut app = drawing();
        type_and_enter(&mut app, "LINE");
        let _ = app.update(crate::app::Message::CommandRecentToggle);
        assert!(app.command_line_for_test().recent_list_open());

        let _ = app.update(crate::app::Message::CommandEscape);
        assert!(!app.command_line_for_test().recent_list_open());
        assert_eq!(
            app.active_command_name_for_test(),
            Some("LINE"),
            "Escape only closes the list"
        );

        let _ = app.update(crate::app::Message::CommandRecentToggle);
        let _ = app.update(crate::app::Message::CapturedEscape);
        assert!(!app.command_line_for_test().recent_list_open());
        assert_eq!(app.active_command_name_for_test(), Some("LINE"));

        let _ = app.update(crate::app::Message::CommandEscape);
        assert_eq!(
            app.active_command_name_for_test(),
            None,
            "with the list closed, Escape cancels as before"
        );
    }

    #[test]
    fn a_press_elsewhere_closes_the_list_but_presses_on_the_button_or_list_keep_it_open() {
        let mut app = drawing();
        type_and_enter(&mut app, "CIRCLE");
        let _ = app.update(crate::app::Message::CommandEscape);
        let _ = app.update(crate::app::Message::CommandRecentToggle);

        let _ = app.update(crate::app::Message::CommandRecentHover(true));
        let _ = app.update(crate::app::Message::PropPointerPressed);
        assert!(
            app.command_line_for_test().recent_list_open(),
            "a press on the button keeps the list"
        );
        let _ = app.update(crate::app::Message::CommandRecentHover(false));

        let _ = app.update(crate::app::Message::CommandRecentListHover(true));
        let _ = app.update(crate::app::Message::PropPointerPressed);
        assert!(
            app.command_line_for_test().recent_list_open(),
            "a press on the list keeps it open"
        );
        let _ = app.update(crate::app::Message::CommandRecentListHover(false));

        let _ = app.update(crate::app::Message::PropPointerPressed);
        assert!(
            !app.command_line_for_test().recent_list_open(),
            "a press elsewhere closes the list"
        );
    }

    #[test]
    fn pressing_the_button_again_closes_the_list() {
        let mut app = drawing();
        type_and_enter(&mut app, "CIRCLE");
        let _ = app.update(crate::app::Message::CommandEscape);
        let _ = app.update(crate::app::Message::CommandRecentToggle);
        assert!(app.command_line_for_test().recent_list_open());

        let _ = app.update(crate::app::Message::CommandRecentHover(true));
        let _ = app.update(crate::app::Message::PropPointerPressed);
        let _ = app.update(crate::app::Message::CommandRecentToggle);
        assert!(!app.command_line_for_test().recent_list_open());
    }

    #[test]
    fn typing_still_reaches_the_command_line_while_the_list_is_open() {
        let mut app = drawing();
        type_and_enter(&mut app, "CIRCLE");
        let _ = app.update(crate::app::Message::CommandEscape);

        let task = app.update(crate::app::Message::CommandRecentToggle);
        assert!(
            task.units() > 0,
            "opening the list asks for the command line's focus"
        );
        let _ = app.update(crate::app::Message::CommandInput("MO".to_string()));
        assert_eq!(app.command_line_for_test().input, "MO");
        assert!(
            app.command_line_for_test().recent_list_open(),
            "typing leaves the list open"
        );
    }

    #[test]
    fn hiding_the_command_line_closes_the_list() {
        let mut app = drawing();
        let _ = app.update(crate::app::Message::CommandRecentToggle);
        assert!(app.command_line_for_test().recent_list_open());
        let _ = app.update(crate::app::Message::CommandLineToggle);
        assert!(!app.command_line_for_test().recent_list_open());
    }
}
