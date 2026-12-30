//! DIMOVERRIDE (DOV): AutoCAD's prompts for overriding dimension variables on the
//! dimensions the person selects.
//!
//! - "Enter dimension variable name to override or [Clear overrides]:". Clear is
//!   offered until the first override is typed. Enter with no override ends the
//!   command; Enter after one goes to the selection.
//! - "Enter new value for dimension variable <current>:". A blank answer keeps the
//!   variable and goes back to the names.
//! - "Select objects:". Enter applies the overrides, or clears them after Clear.
//!   Objects other than dimensions in the selection are left alone.
//!
//! The prompts follow AutoCAD 2027's headless probes. The command ends with the
//! inline form `DIMOVERRIDE APPLY <name> <value> ...` or `DIMOVERRIDE CLEAR`, which
//! runs on the selection and makes the change (`app::commands::dim`), so every
//! value is checked there before anything changes.

use codec::types::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::entities::dim_override::{self, DimVar, DimVarNames};

enum Step {
    /// The name of the next variable, Clear, or Enter.
    Name,
    /// The value of `DimVar`.
    Value(DimVar),
    /// The dimensions to change.
    Select,
}

pub struct DimOverrideCommand {
    step: Step,
    /// The current style's value of each variable, as the value prompt shows it.
    current: Vec<(String, String)>,
    names: DimVarNames,
    /// The overrides typed so far, in order, each with the text typed for it.
    pending: Vec<(DimVar, String)>,
    clear: bool,
    selected: Vec<Handle>,
}

impl DimOverrideCommand {
    pub fn new(current: Vec<(String, String)>, names: DimVarNames) -> Self {
        Self {
            step: Step::Name,
            current,
            names,
            pending: Vec::new(),
            clear: false,
            selected: Vec::new(),
        }
    }

    fn current_value(&self, name: &str) -> String {
        self.current
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
            .unwrap_or_default()
    }
}

/// The inline form that applies `pending`: `DIMOVERRIDE APPLY <name> <value> ...`.
fn apply_form(pending: &[(DimVar, String)]) -> String {
    let mut form = String::from("DIMOVERRIDE APPLY");
    for (var, value) in pending {
        form.push(' ');
        form.push_str(var.name);
        form.push(' ');
        form.push_str(&crate::command::quote_name(value));
    }
    form
}

impl CadCommand for DimOverrideCommand {
    fn name(&self) -> &'static str {
        "DIMOVERRIDE"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Name if self.pending.is_empty() => crate::t!(
                "DIMOVERRIDE  Enter dimension variable name to override or [Clear overrides]:"
            )
            .into_owned(),
            Step::Name => {
                crate::t!("DIMOVERRIDE  Enter dimension variable name to override:").into_owned()
            }
            Step::Value(var) => {
                let value = self.current_value(var.name);
                crate::tf!(
                    "DIMOVERRIDE  Enter new value for dimension variable <{value}>:",
                    value = value
                )
                .into_owned()
            }
            Step::Select => crate::t!("DIMOVERRIDE  Select objects:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Name if self.pending.is_empty() => vec![CmdOption::new("Clear overrides", "C")],
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Name => InputKind::SingleToken,
            Step::Value(_) => InputKind::FreeText,
            Step::Select => InputKind::Point,
        }
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.step, Step::Select)
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected = handles;
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Name => {
                if self.pending.is_empty() {
                    return CmdResult::Cancel;
                }
                self.step = Step::Select;
                CmdResult::NeedPoint
            }
            Step::Value(_) => {
                self.step = Step::Name;
                CmdResult::NeedPoint
            }
            Step::Select => {
                if self.selected.is_empty() {
                    return CmdResult::Cancel;
                }
                let command = if self.clear {
                    "DIMOVERRIDE CLEAR".to_string()
                } else {
                    apply_form(&self.pending)
                };
                CmdResult::Relaunch(command, std::mem::take(&mut self.selected))
            }
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let answer = text.trim();
        match self.step {
            Step::Name => {
                if answer.is_empty() {
                    return Some(self.on_enter());
                }
                if self.pending.is_empty()
                    && (answer.eq_ignore_ascii_case("C") || answer.eq_ignore_ascii_case("CLEAR"))
                {
                    self.clear = true;
                    self.step = Step::Select;
                    return Some(CmdResult::NeedPoint);
                }
                match dim_override::dim_var(answer) {
                    Some(var) => {
                        self.step = Step::Value(var);
                        Some(CmdResult::NeedPoint)
                    }
                    None => Some(CmdResult::ReportError(
                        crate::tf!("Variable \"{answer}\" not found.", answer = answer)
                            .into_owned(),
                    )),
                }
            }
            Step::Value(var) => {
                if answer.is_empty() {
                    return Some(self.on_enter());
                }
                match dim_override::value_from_text(var, answer, &self.names) {
                    Ok(_) => {
                        self.pending.push((var, answer.to_string()));
                        self.step = Step::Name;
                        Some(CmdResult::NeedPoint)
                    }
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            // Selection keywords are read by the selection itself.
            Step::Select => None,
        }
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["DIMOVERRIDE"]
});
