// Group tool — ribbon definition + CadCommand implementation.

use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "GROUP",
        label: "Group",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/group.svg")),
        event: ModuleEvent::Command("GROUP".to_string()),
    }
}

// ── CadCommand implementation ─────────────────────────────────────────────

use crate::t;
use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult};
use crate::modules::draw::groups::{check_name, name_error_message, GroupChange, GroupInfo};
use crate::modules::draw::select::SelectObjectsCommand;
use crate::scene::model::wire_model::WireModel;

/// Where the GROUP command is: gathering objects, or asking for the name, the
/// description, or the list pattern `?` asks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Gather,
    Name,
    Description,
    /// `Enter group name(s) to list <*>:` after `?` at the name prompt; the
    /// list returns to the name prompt.
    ListName,
}

/// The GROUP command: `Select objects or [Name/Description]:`. Objects gather
/// as at any Select objects prompt; Enter makes the group, unnamed unless the
/// Name option gave it one.
pub struct GroupCommand {
    gather: SelectObjectsCommand,
    step: Step,
    name: Option<String>,
    description: String,
    /// The drawing's groups, to refuse a name in use before the group is made.
    groups: Vec<GroupInfo>,
}

impl GroupCommand {
    /// `preselected` is the selection the command starts with (may be empty).
    pub fn new(preselected: Vec<Handle>, groups: Vec<GroupInfo>) -> Self {
        let mut gather = SelectObjectsCommand::with_prompt(
            "GROUP",
            "GROUP",
            "Select objects or [Name/Description]:",
        );
        if !preselected.is_empty() {
            let _ = gather.on_selection_complete(preselected);
        }
        Self {
            gather,
            step: Step::Gather,
            name: None,
            description: String::new(),
            groups,
        }
    }

    /// The list of named groups for `pattern`, and back to the name prompt.
    fn list_and_return(&mut self, typed: &str) -> CmdResult {
        self.step = Step::Name;
        let pattern = if typed.is_empty() { "*" } else { typed };
        CmdResult::ListGroups {
            pattern: pattern.to_string(),
            ends: false,
        }
    }
}

impl CadCommand for GroupCommand {
    fn name(&self) -> &'static str {
        "GROUP"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Gather => self.gather.prompt(),
            Step::Name => t!("GROUP  Enter a group name or [?]:").into_owned(),
            Step::Description => t!("GROUP  Enter a group description:").into_owned(),
            Step::ListName => t!("GROUP  Enter group name(s) to list <*>:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Gather => vec![
                CmdOption::new(t!("Name").as_ref(), "N"),
                CmdOption::new(t!("Description").as_ref(), "D"),
            ],
            _ => Vec::new(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Gather && self.gather.is_selection_gathering()
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        match self.gather.on_selection_complete(handles) {
            CmdResult::Relaunch(_, _) => CmdResult::NeedPoint,
            other => other,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        self.gather.on_point(pt)
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            Step::Gather => match text.trim().to_ascii_uppercase().as_str() {
                "N" | "NAME" => {
                    self.step = Step::Name;
                    Some(CmdResult::NeedPoint)
                }
                "D" | "DESCRIPTION" => {
                    self.step = Step::Description;
                    Some(CmdResult::NeedPoint)
                }
                _ => self.gather.on_text_input(text),
            },
            Step::Name => {
                let typed = text.trim();
                if typed == "?" {
                    self.step = Step::ListName;
                    return Some(CmdResult::NeedPoint);
                }
                if typed.is_empty() || typed == "*" {
                    // An empty name, or `*`, leaves the group unnamed.
                    self.name = None;
                    self.step = Step::Gather;
                    return Some(CmdResult::NeedPoint);
                }
                match check_name(&self.groups, typed, None) {
                    Ok(()) => {
                        self.name = Some(typed.to_string());
                        self.step = Step::Gather;
                        Some(CmdResult::NeedPoint)
                    }
                    Err(error) => Some(CmdResult::RefuseEntry(name_error_message(&error))),
                }
            }
            Step::Description => {
                self.description = text.trim().to_string();
                self.step = Step::Gather;
                Some(CmdResult::NeedPoint)
            }
            Step::ListName => Some(self.list_and_return(text.trim())),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Gather => {
                let handles = self.gather.selection_gather_set().unwrap_or_default();
                if handles.is_empty() {
                    return CmdResult::Cancel;
                }
                CmdResult::GroupChange(GroupChange::Create {
                    name: self.name.take(),
                    description: std::mem::take(&mut self.description),
                    handles,
                    redefine: false,
                })
            }
            Step::ListName => self.list_and_return(""),
            Step::Name | Step::Description => {
                self.step = Step::Gather;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Gather => CmdResult::Cancel,
            Step::Name | Step::Description | Step::ListName => {
                self.step = Step::Gather;
                CmdResult::NeedPoint
            }
        }
    }

    fn set_selection_remove(&mut self, remove: bool) {
        self.gather.set_selection_remove(remove);
    }

    fn undo_selection_step(&mut self) -> Option<Vec<Handle>> {
        self.gather.undo_selection_step()
    }

    fn selection_gather_set(&self) -> Option<Vec<Handle>> {
        self.gather.selection_gather_set()
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        self.gather.on_preview_wires(pt)
    }

    fn on_hover_entity(&mut self, _handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}

// Group selection on/off is a command of its own: the ribbon button and Ctrl+Shift+A run it.
inventory::submit!(crate::command::CommandRegistration {
    names: &["GROUPSELECTION"]
}); // group selection toggle

/// The Groups panel's Group Selection On/Off button (PICKSTYLE bit 1).
pub fn selection_tool() -> ToolDef {
    ToolDef {
        id: "GROUPSELECTION",
        label: "Group Selection On/Off",
        icon: IconKind::Svg(include_bytes!(
            "../../../../assets/icons/group_selection.svg"
        )),
        event: ModuleEvent::Command("GROUPSELECTION".to_string()),
    }
}
