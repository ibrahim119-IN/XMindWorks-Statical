// GROUPEDIT — pick a group (or name it), then add objects to it, remove objects
// from it, or rename it. One change ends the command, as AutoCAD ends it.

use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};
use crate::modules::draw::groups::{
    check_name, find_group, name_error_message, not_defined_message, GroupChange, GroupInfo,
};
use crate::modules::draw::select::SelectObjectsCommand;
use crate::scene::model::wire_model::WireModel;
use crate::scene::GroupNameError;
use crate::t;

/// AutoCAD's answer to a word at `Select group or [Name]:` that is not an option.
const INVALID_GROUP_SELECTION: &str = "*Invalid selection*\nExpects a point or Previous";

enum Step {
    /// `Select group or [Name]:`: a pick on a member, or Name.
    Select,
    /// `Enter a group name or [?]:` after Name.
    Name,
    /// `Enter group name(s) to list <*>:` after `?` at the name prompt; the
    /// list returns to the name prompt.
    ListName,
    /// `Enter an option [Add objects/Remove objects/REName]:` for the group named.
    Option(String),
    /// Objects gathered to add to (`adding`) or remove from the group named.
    Gather { group: String, adding: bool },
    /// `Enter a new name for group or [?] <OLD>:` for the group named.
    Rename(String),
}

/// GROUPEDIT.
pub struct GroupEditCommand {
    step: Step,
    /// The drawing's groups: picks and names are looked up here.
    groups: Vec<GroupInfo>,
    gather: Option<SelectObjectsCommand>,
    /// Whether the gather takes objects away (Remove objects).
    removing: bool,
    /// The members a Remove takes objects out of.
    remove_targets: Vec<Handle>,
}

impl GroupEditCommand {
    pub fn new(groups: Vec<GroupInfo>) -> Self {
        Self {
            step: Step::Select,
            groups,
            gather: None,
            removing: false,
            remove_targets: Vec::new(),
        }
    }

    /// Starts the object gather. The objects gathered are the ones to add or to
    /// remove, so the gather always collects them; a Remove gather reads
    /// `Remove objects:`.
    fn start_gather(&mut self, adding: bool) {
        self.gather = Some(SelectObjectsCommand::new("GROUPEDIT"));
        self.removing = !adding;
    }

    /// The first group that holds one of `handles`, by name.
    fn group_holding(&self, handles: &[Handle]) -> Option<String> {
        self.groups
            .iter()
            .find(|group| group.members.iter().any(|member| handles.contains(member)))
            .map(|group| group.name.clone())
    }

    /// The list for `typed` (or `*`), and back to the name prompt.
    fn list_and_return(&mut self, typed: &str) -> CmdResult {
        self.step = Step::Name;
        let pattern = if typed.is_empty() { "*" } else { typed };
        CmdResult::ListGroups {
            pattern: pattern.to_string(),
            ends: false,
        }
    }
}

impl CadCommand for GroupEditCommand {
    fn name(&self) -> &'static str {
        "GROUPEDIT"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Select => t!("GROUPEDIT  Select group or [Name]:").into_owned(),
            Step::Name => t!("GROUPEDIT  Enter a group name or [?]:").into_owned(),
            Step::ListName => t!("GROUPEDIT  Enter group name(s) to list <*>:").into_owned(),
            Step::Option(_) => {
                t!("GROUPEDIT  Enter an option [Add objects/Remove objects/REName]:").into_owned()
            }
            Step::Gather { .. } if self.removing => t!("GROUPEDIT  Remove objects:").into_owned(),
            Step::Gather { .. } => match &self.gather {
                Some(gather) => gather.prompt(),
                None => String::new(),
            },
            Step::Rename(old) => t!(
                "GROUPEDIT  Enter a new name for group or [?] <%{old}>:",
                old = old
            )
            .into_owned(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        match &self.step {
            Step::Select => true,
            Step::Gather { .. } => self
                .gather
                .as_ref()
                .is_some_and(|gather| gather.is_selection_gathering()),
            _ => false,
        }
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        match &self.step {
            Step::Select => {
                if handles.is_empty() {
                    return CmdResult::NeedPoint;
                }
                match self.group_holding(&handles) {
                    Some(group) => {
                        self.step = Step::Option(group);
                        CmdResult::NeedPoint
                    }
                    None => CmdResult::ReportError(t!("Object is not in a group.").into_owned()),
                }
            }
            Step::Gather { .. } => match self.gather.as_mut() {
                Some(gather) => match gather.on_selection_complete(handles) {
                    CmdResult::Relaunch(_, _) => CmdResult::NeedPoint,
                    other => other,
                },
                None => CmdResult::NeedPoint,
            },
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.gather.as_mut() {
            Some(gather) => gather.on_point(pt),
            None => CmdResult::NeedPoint,
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim();
        let word = typed.to_ascii_uppercase();
        let result = match &self.step {
            Step::Select => match word.as_str() {
                "N" | "NAME" => {
                    self.step = Step::Name;
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError(INVALID_GROUP_SELECTION.to_string()),
            },
            Step::Name => {
                if typed.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                if typed == "?" {
                    self.step = Step::ListName;
                    return Some(CmdResult::NeedPoint);
                }
                match find_group(&self.groups, typed) {
                    Some(group) => {
                        self.step = Step::Option(group.name.clone());
                        CmdResult::NeedPoint
                    }
                    None => CmdResult::RefuseEntry(not_defined_message(typed)),
                }
            }
            Step::ListName => self.list_and_return(typed),
            Step::Option(group) => {
                let group = group.clone();
                match word.as_str() {
                    "" => CmdResult::Cancel,
                    "A" | "ADD" | "ADD OBJECTS" => {
                        self.start_gather(true);
                        self.step = Step::Gather {
                            group,
                            adding: true,
                        };
                        CmdResult::ReportMeasurement(
                            t!("Select objects to add to group...").into_owned(),
                        )
                    }
                    "R" | "REMOVE" | "REMOVE OBJECTS" => {
                        self.remove_targets = find_group(&self.groups, &group)
                            .map(|g| g.members.clone())
                            .unwrap_or_default();
                        self.start_gather(false);
                        self.step = Step::Gather {
                            group,
                            adding: false,
                        };
                        CmdResult::ReportMeasurement(
                            t!("Select objects to remove from group...").into_owned(),
                        )
                    }
                    "RE" | "REN" | "RENAME" => {
                        self.step = Step::Rename(group);
                        CmdResult::NeedPoint
                    }
                    _ => CmdResult::ReportError(t!("Invalid option keyword.").into_owned()),
                }
            }
            Step::Gather { .. } => return self.gather.as_mut()?.on_text_input(text),
            Step::Rename(old) => {
                let old = old.clone();
                if typed.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                if typed == "?" {
                    return Some(CmdResult::ListGroups {
                        pattern: "*".to_string(),
                        ends: false,
                    });
                }
                match check_name(&self.groups, typed, Some(old.as_str())) {
                    Ok(()) => CmdResult::GroupChange(GroupChange::Rename {
                        group: old,
                        new_name: typed.to_string(),
                    }),
                    // A name in use ends the command silently, nothing changed.
                    Err(GroupNameError::InUse(_)) => CmdResult::Finish,
                    Err(error) => CmdResult::RefuseEntry(name_error_message(&error)),
                }
            }
        };
        Some(result)
    }

    fn on_enter(&mut self) -> CmdResult {
        match &self.step {
            Step::ListName => self.list_and_return(""),
            Step::Gather { group, adding } => {
                let (group, adding) = (group.clone(), *adding);
                let handles = self
                    .gather
                    .as_ref()
                    .and_then(|gather| gather.selection_gather_set())
                    .unwrap_or_default();
                if handles.is_empty() {
                    return CmdResult::Cancel;
                }
                if adding {
                    CmdResult::GroupChange(GroupChange::Add { group, handles })
                } else {
                    CmdResult::GroupChange(GroupChange::Remove { group, handles })
                }
            }
            _ => CmdResult::Cancel,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn set_selection_remove(&mut self, remove: bool) {
        if let Some(gather) = self.gather.as_mut() {
            gather.set_selection_remove(remove);
        }
    }

    fn undo_selection_step(&mut self) -> Option<Vec<Handle>> {
        self.gather.as_mut()?.undo_selection_step()
    }

    fn selection_gather_set(&self) -> Option<Vec<Handle>> {
        self.gather.as_ref()?.selection_gather_set()
    }

    fn selection_count_line(&self, hits: &[Handle]) -> Option<String> {
        if !(self.removing && matches!(self.step, Step::Gather { .. })) {
            return None;
        }
        let removed = hits
            .iter()
            .filter(|h| self.remove_targets.contains(h))
            .count();
        Some(format!("{} found, {} removed", hits.len(), removed))
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        match self.gather.as_mut() {
            Some(gather) => gather.on_preview_wires(pt),
            None => Vec::new(),
        }
    }

    fn on_hover_entity(&mut self, _handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["GROUPEDIT"]
}); // GroupEditCommand
