//! MINSERT command — place a block reference as a rectangular array.
//!
//! Modeled on the plain INSERT command but simpler: there is no attribute
//! filling. The user picks a block name and an insertion point, then types the
//! array parameters (rows, columns, row spacing, column spacing). The committed
//! entity is a single [`Insert`] with its array fields set, which the renderer
//! replicates over `row_count × column_count` using the row/column spacing.

use codec::entities::Insert;
use codec::types::Vector3;
use codec::EntityType;
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::modules::{IconKind, ModuleEvent, ToolDef};

#[allow(dead_code)]
pub fn tool() -> ToolDef {
    ToolDef {
        id: "MINSERT",
        label: "Array Insert",
        icon: IconKind::Svg(include_bytes!("../../../assets/icons/minsert.svg")),
        event: ModuleEvent::Command("MINSERT".to_string()),
    }
}

/// Which step the command is currently collecting.
enum Step {
    /// Pick / type the block name from the available list.
    Name,
    /// Specify the insertion point for `name`.
    Point { name: String },
    /// Type the numeric array parameters, one per `ParamIdx`.
    Params {
        name: String,
        point: Vector3,
        idx: ParamIdx,
    },
}

/// The numeric array parameter currently being typed.
#[derive(Clone, Copy)]
enum ParamIdx {
    Rows,
    Columns,
    RowSpacing,
    ColumnSpacing,
}

impl ParamIdx {
    fn next(self) -> Option<ParamIdx> {
        match self {
            ParamIdx::Rows => Some(ParamIdx::Columns),
            ParamIdx::Columns => Some(ParamIdx::RowSpacing),
            ParamIdx::RowSpacing => Some(ParamIdx::ColumnSpacing),
            ParamIdx::ColumnSpacing => None,
        }
    }
}

pub struct MinsertCommand {
    picker: crate::modules::insert::picker::BlockPicker,
    step: Step,
    /// Collected array parameters (defaults applied as the user Enters through).
    rows: u16,
    columns: u16,
    row_spacing: f64,
    column_spacing: f64,
    plane: WorkingPlane,
}

impl MinsertCommand {
    pub fn new_with_usage(
        available: Vec<String>,
        usage_rank: rustc_hash::FxHashMap<String, (u32, usize)>,
        cliprompt_lines: u8,
    ) -> Self {
        let limit = (cliprompt_lines as usize).clamp(0, crate::modules::insert::picker::MAX_SUGGESTIONS);
        let picker = crate::modules::insert::picker::BlockPicker::new(available, usage_rank, limit);
        Self {
            picker,
            step: Step::Name,
            rows: 1,
            columns: 1,
            row_spacing: 0.0,
            column_spacing: 0.0,
            plane: WorkingPlane::default(),
        }
    }

    /// Build the array Insert from the collected parameters and finish.
    fn build(&self, name: &str, point: Vector3) -> CmdResult {
        let mut ins = Insert::new(name.to_string(), point);
        ins.row_count = self.rows.max(1);
        ins.column_count = self.columns.max(1);
        ins.row_spacing = self.row_spacing;
        ins.column_spacing = self.column_spacing;
        CmdResult::CommitAndExit(self.plane.place_entity(EntityType::Insert(ins)))
    }

    /// Advance from the parameter currently at `idx` to the next, or build the
    /// entity when the last parameter has been accepted.
    fn advance_param(&mut self, name: String, point: Vector3, idx: ParamIdx) -> CmdResult {
        match idx.next() {
            Some(next) => {
                self.step = Step::Params {
                    name,
                    point,
                    idx: next,
                };
                CmdResult::NeedPoint
            }
            None => self.build(&name, point),
        }
    }
}

impl CadCommand for MinsertCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "MINSERT"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Name => {
                if self.picker.is_empty() {
                    return t!("MINSERT  Enter block name:").into_owned();
                }
                let needle = self.picker.needle();
                let filtered = self.picker.filtered();
                if !needle.is_empty() && filtered.is_empty() {
                    return t!("MINSERT  No matching blocks for \"%{needle}\"", needle = needle).into_owned();
                }
                if needle.is_empty() {
                    let total = self.picker.total();
                    let shown = filtered.len();
                    if total <= shown {
                        t!("MINSERT  Enter block name:").into_owned()
                    } else {
                        t!("MINSERT  Enter block name:  [%{shown} of %{total} — type to search]", shown = shown, total = total).into_owned()
                    }
                } else {
                    t!("MINSERT  Enter block name:  \"%{needle}\"  [%{shown} matches]", needle = needle, shown = filtered.len()).into_owned()
                }
            }
            Step::Point { name } => {
                t!(
                    "MINSERT  Specify insertion point for \"%{name}\":",
                    name = name
                )
                .into_owned()
            }
            Step::Params { idx, .. } => match idx {
                ParamIdx::Rows => t!(
                    "MINSERT  Enter number of rows <%{rows}>:",
                    rows = self.rows
                )
                .into_owned(),
                ParamIdx::Columns => t!(
                    "MINSERT  Enter number of columns <%{cols}>:",
                    cols = self.columns
                )
                .into_owned(),
                ParamIdx::RowSpacing => t!(
                    "MINSERT  Enter row spacing <%{val}>:",
                    val = self.row_spacing
                )
                .into_owned(),
                ParamIdx::ColumnSpacing => t!(
                    "MINSERT  Enter column spacing <%{val}>:",
                    val = self.column_spacing
                )
                .into_owned(),
            },
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            Step::Name => CmdResult::NeedPoint,
            Step::Point { name } => {
                let name = name.clone();
                let point = self.plane.to_local(pt);
                let point = Vector3::new(point.x, point.y, point.z);
                self.step = Step::Params {
                    name,
                    point,
                    idx: ParamIdx::Rows,
                };
                CmdResult::NeedPoint
            }
            // Numeric-parameter steps ignore stray clicks and keep prompting.
            Step::Params { .. } => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match &self.step {
            // Bare Enter at a parameter step accepts the current default and
            // advances (or commits after the last one).
            Step::Params { name, point, idx } => {
                let (name, point, idx) = (name.clone(), *point, *idx);
                self.advance_param(name, point, idx)
            }
            // Enter before a block / point is supplied cancels the command.
            Step::Name | Step::Point { .. } => CmdResult::Cancel,
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        match &self.step {
            Step::Name => self.picker.filtered().iter().map(|n| crate::command::CmdOption::new(n, n)).collect(),
            _ => Vec::new(),
        }
    }

    fn on_live_input(&mut self, input: &str) -> bool {
        if !matches!(self.step, Step::Name) {
            return false;
        }
        let needle = input.trim();
        if needle == self.picker.needle() {
            return false;
        }
        self.picker.set_needle(needle.to_string());
        true
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, Step::Name | Step::Params { .. })
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match &self.step {
            Step::Name => {
                let typed = text.trim();
                if typed.is_empty() {
                    self.picker.set_needle(String::new());
                    return Some(CmdResult::NeedPoint);
                }
                if let Some(matched) = self.picker.contains_name(typed) {
                    self.step = Step::Point { name: matched };
                    return Some(CmdResult::NeedPoint);
                }
                self.picker.set_needle(typed.to_string());
                Some(CmdResult::NeedPoint)
            }
            Step::Point { .. } => None,
            Step::Params { name, point, idx } => {
                let (name, point, idx) = (name.clone(), *point, *idx);
                let typed = text.trim();
                // Empty input keeps the default; otherwise parse and store.
                // A typed value that does not parse is refused and the step stays (B1-014).
                if !typed.is_empty() {
                    let refusal = match idx {
                        ParamIdx::Rows => match typed.parse::<u16>() {
                            Ok(v) => {
                                self.rows = v.max(1);
                                None
                            }
                            Err(_) => Some(format!("MINSERT: \"{typed}\" is not a whole number of rows.")),
                        },
                        ParamIdx::Columns => match typed.parse::<u16>() {
                            Ok(v) => {
                                self.columns = v.max(1);
                                None
                            }
                            Err(_) => Some(format!("MINSERT: \"{typed}\" is not a whole number of columns.")),
                        },
                        ParamIdx::RowSpacing => match crate::entities::common::parse_typed_length(typed) {
                            Some(v) => {
                                self.row_spacing = v;
                                None
                            }
                            None => Some(format!(
                                "MINSERT: \"{typed}\" is not a distance for the row spacing."
                            )),
                        },
                        ParamIdx::ColumnSpacing => match crate::entities::common::parse_typed_length(typed) {
                            Some(v) => {
                                self.column_spacing = v;
                                None
                            }
                            None => Some(format!(
                                "MINSERT: \"{typed}\" is not a distance for the column spacing."
                            )),
                        },
                    };
                    if let Some(message) = refusal {
                        return Some(CmdResult::ReportError(message));
                    }
                }
                Some(self.advance_param(name, point, idx))
            }
        }
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["MINSERT"]
});

#[cfg(test)]
mod b1014_tests {
    use super::*;

    /// A MINSERT at the point 0,0 that has taken the name and the point.
    fn at_parameters() -> MinsertCommand {
        let mut cmd = MinsertCommand::new_with_usage(
            vec!["Door".to_string()],
            rustc_hash::FxHashMap::default(),
            0,
        );
        cmd.on_text_input("Door");
        cmd.on_point(DVec3::ZERO);
        cmd
    }

    /// B1-014: a row count that is not a whole number is refused with the field named, and
    /// the rows prompt stays up; nothing is placed.
    #[test]
    fn a_row_count_that_is_not_a_number_is_refused_and_the_rows_prompt_stays() {
        let mut cmd = at_parameters();
        let refusal = cmd.on_text_input("two");
        assert!(
            matches!(&refusal, Some(CmdResult::ReportError(msg)) if msg.contains("rows")),
            "the refusal names the rows"
        );
        assert!(cmd.prompt().contains("number of rows"), "{}", cmd.prompt());
        assert!(!matches!(cmd.on_enter(), CmdResult::CommitAndExit(_)));
    }

    /// B1-014: a column count that is not a number names the columns.
    #[test]
    fn a_column_count_that_is_not_a_number_names_the_columns() {
        let mut cmd = at_parameters();
        cmd.on_text_input("2");
        let refusal = cmd.on_text_input("many");
        assert!(
            matches!(&refusal, Some(CmdResult::ReportError(msg)) if msg.contains("columns")),
            "the refusal names the columns"
        );
        assert!(cmd.prompt().contains("number of columns"), "{}", cmd.prompt());
    }

    /// B1-014: a row spacing that is not a distance names the row spacing and places nothing.
    #[test]
    fn a_row_spacing_that_is_not_a_distance_names_the_row_spacing() {
        let mut cmd = at_parameters();
        cmd.on_text_input("2");
        cmd.on_text_input("2");
        let refusal = cmd.on_text_input("far");
        assert!(
            matches!(&refusal, Some(CmdResult::ReportError(msg)) if msg.contains("row spacing")),
            "the refusal names the row spacing"
        );
        assert!(!matches!(cmd.on_enter(), CmdResult::CommitAndExit(_)));
    }
}
