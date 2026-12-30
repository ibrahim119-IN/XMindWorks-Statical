//! UNDO and MREDO at the command line, worded as AutoCAD words them. Typed
//! UNDO asks for a count or an option, and each answer is handed to the inline
//! handler as `UNDO <argument>`; MREDO does the same as `MREDO <argument>`. The
//! history work itself lives in `app/history.rs`.

use super::*;
use crate::app::history::UndoStop;
use crate::command::{CadCommand, CmdResult, InputKind};
use glam::DVec3;

const UNDO_PROMPT: &str =
    "Enter the number of operations to undo or [Auto/Control/BEgin/End/Mark/Back] <1>:";
const UNDO_AUTO_PROMPT: &str = "Enter UNDO Auto mode [ON/OFF] <On>:";
const UNDO_CONTROL_PROMPT: &str =
    "Enter an UNDO control option [All/None/One/Combine/Layer] <All>:";
const REDO_PROMPT: &str = "Enter number of actions or [All/Last]:";
const COUNT_ERROR: &str = "Requires an integer between 1 and 32767, or option keyword.";
const INVALID_OPTION: &str = "Invalid option keyword.";

/// A count from 1 to 32767, AutoCAD's range for UNDO and MREDO.
fn count_of(word: &str) -> Option<usize> {
    word.parse::<usize>()
        .ok()
        .filter(|n| (1..=32767).contains(n))
}

/// The sub-prompt UNDO is at.
#[derive(Clone, Copy)]
enum UndoStep {
    Count,
    Auto,
    Control,
}

/// The UNDO prompt: a count, or an option that asks one more question.
pub(super) struct UndoCommand {
    step: UndoStep,
}

impl UndoCommand {
    pub(super) fn new() -> Self {
        Self {
            step: UndoStep::Count,
        }
    }
}

impl CadCommand for UndoCommand {
    fn name(&self) -> &'static str {
        "UNDO"
    }

    fn prompt(&self) -> String {
        match self.step {
            UndoStep::Count => UNDO_PROMPT,
            UndoStep::Auto => UNDO_AUTO_PROMPT,
            UndoStep::Control => UNDO_CONTROL_PROMPT,
        }
        .to_string()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_ascii_uppercase();
        if word.is_empty() {
            return Some(self.on_enter());
        }
        let dispatch = match self.step {
            UndoStep::Count => match word.as_str() {
                "A" | "AUTO" => {
                    self.step = UndoStep::Auto;
                    return Some(CmdResult::NeedPoint);
                }
                "C" | "CONTROL" => {
                    self.step = UndoStep::Control;
                    return Some(CmdResult::NeedPoint);
                }
                "M" | "MARK" => "UNDO MARK".to_string(),
                "B" | "BACK" => "UNDO BACK".to_string(),
                "BE" | "BEGIN" => "UNDO BEGIN".to_string(),
                "E" | "END" => "UNDO END".to_string(),
                _ => match count_of(&word) {
                    Some(count) => format!("UNDO {count}"),
                    None => return Some(CmdResult::ReportError(COUNT_ERROR.to_string())),
                },
            },
            UndoStep::Auto => match word.as_str() {
                "" | "ON" => "UNDO AUTO ON".to_string(),
                "OFF" => "UNDO AUTO OFF".to_string(),
                _ => return Some(CmdResult::ReportError(INVALID_OPTION.to_string())),
            },
            UndoStep::Control => match word.as_str() {
                "" | "ALL" => "UNDO CONTROL ALL".to_string(),
                "NONE" | "ONE" | "COMBINE" | "LAYER" => format!("UNDO CONTROL {word}"),
                _ => return Some(CmdResult::ReportError(INVALID_OPTION.to_string())),
            },
        };
        Some(CmdResult::Dispatch(dispatch))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    /// Enter takes the default at the prompt: one operation, Auto on, Control All.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch(
            match self.step {
                UndoStep::Count => "UNDO 1",
                UndoStep::Auto => "UNDO AUTO ON",
                UndoStep::Control => "UNDO CONTROL ALL",
            }
            .to_string(),
        )
    }
}

/// The MREDO prompt: a count, All, or Last.
pub(super) struct RedoCommand;

impl CadCommand for RedoCommand {
    fn name(&self) -> &'static str {
        "MREDO"
    }

    fn prompt(&self) -> String {
        REDO_PROMPT.to_string()
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_ascii_uppercase();
        let dispatch = match word.as_str() {
            "ALL" | "A" => "MREDO ALL".to_string(),
            "LAST" | "L" => "MREDO LAST".to_string(),
            _ => match count_of(&word) {
                Some(count) => format!("MREDO {count}"),
                None => return Some(CmdResult::ReportError(COUNT_ERROR.to_string())),
            },
        };
        Some(CmdResult::Dispatch(dispatch))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    /// Enter at the prompt ends MREDO without redoing anything.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Finish
    }
}

impl OpenCADStudio {
    /// Typed UNDO: report the current settings and ask for the count.
    pub(super) fn start_undo_prompt(&mut self, i: usize) -> Task<Message> {
        let auto = if self.tabs[i].history.undo_auto_off {
            "Off"
        } else {
            "On"
        };
        // Only the settings the history keeps: Control None, One, Combine and
        // Layer are refused when asked for (see `push_control_unsupported`).
        self.command_line
            .push_info(&format!("Current settings: Auto = {auto}, Control = All"));
        let command = UndoCommand::new();
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
        Task::none()
    }

    /// Typed MREDO: ask how many undone operations to redo.
    pub(super) fn start_redo_prompt(&mut self, i: usize) -> Task<Message> {
        let command = RedoCommand;
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
        Task::none()
    }

    /// `UNDO <argument>`: the inline form the prompt and typed options both use.
    pub(super) fn undo_inline(&mut self, i: usize, argument: &str) -> Task<Message> {
        let word = argument.trim().to_ascii_uppercase();
        let (keyword, rest) = match word.split_once(' ') {
            Some((keyword, rest)) => (keyword, rest.trim()),
            None => (word.as_str(), ""),
        };
        match keyword {
            "" => self.undo_count(i, 1),
            "M" | "MARK" => self.set_undo_mark(i),
            "B" | "BACK" => self.undo_back_to_mark(i),
            "BE" | "BEGIN" => self.begin_undo_group(i),
            "E" | "END" => self.end_undo_group(i),
            "AUTO" => match rest {
                "" | "ON" => self.tabs[i].history.undo_auto_off = false,
                "OFF" => self.tabs[i].history.undo_auto_off = true,
                _ => self.command_line.push_error(INVALID_OPTION),
            },
            "CONTROL" => match rest {
                "" | "ALL" => {}
                "NONE" => self.push_control_unsupported("None"),
                "ONE" => self.push_control_unsupported("One"),
                "COMBINE" => self.push_control_unsupported("Combine"),
                "LAYER" => self.push_control_unsupported("Layer"),
                _ => self.command_line.push_error(INVALID_OPTION),
            },
            _ => match count_of(keyword) {
                Some(count) => self.undo_count(i, count),
                None => self.command_line.push_error(COUNT_ERROR),
            },
        }
        Task::none()
    }

    /// `MREDO <argument>`: redo a count of undone operations, all of them, or the last.
    pub(super) fn redo_inline(&mut self, i: usize, argument: &str) -> Task<Message> {
        let word = argument.trim().to_ascii_uppercase();
        if self.tabs[i].history.redo_stack.is_empty() {
            self.command_line.push_info("Nothing to redo");
            return Task::none();
        }
        let steps = match word.as_str() {
            "ALL" | "A" => usize::MAX,
            "" | "LAST" | "L" => 1,
            _ => match count_of(&word) {
                Some(count) => count,
                None => {
                    self.command_line.push_error(COUNT_ERROR);
                    return Task::none();
                }
            },
        };
        let labels = self.redo_units(i, steps);
        if !labels.is_empty() {
            self.command_line.push_output(&labels.join(" "));
        }
        if self.tabs[i].history.redo_stack.is_empty() {
            self.command_line.push_info("Everything has been redone");
        }
        Task::none()
    }

    /// Undo `count` operations and print the names of those undone, as AutoCAD does.
    fn undo_count(&mut self, i: usize, count: usize) {
        let (labels, stop) = self.undo_units(i, count, 0);
        if !labels.is_empty() {
            self.command_line.push_output(&labels.join(" "));
        }
        match stop {
            UndoStop::Empty => self.command_line.push_info("Nothing to undo."),
            UndoStop::Barrier => self.push_group_barrier(),
            UndoStop::Done | UndoStop::Floor => {}
        }
    }

    /// The Control options the history does not keep: refused by name, not faked.
    fn push_control_unsupported(&mut self, option: &str) {
        self.command_line
            .push_error(&format!("UNDO control option {option} is not supported."));
    }
}
