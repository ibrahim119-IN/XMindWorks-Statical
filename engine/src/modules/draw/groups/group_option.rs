// -GROUP — the command-line group flow: an option, then its prompts one at a time.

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

/// The option the user chose at the option prompt.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Action {
    Create,
    Add,
    Remove,
    Explode,
    Selectable,
    Order,
}

enum Step {
    /// `Enter a group option [...] <Create>:`.
    Option,
    /// `Enter group name(s) to list <*>:` after `?`. `None` ends the command
    /// after the list; `Some` returns to that prompt.
    ListQuery(Option<Box<Step>>),
    /// `Enter a group name or [?]:` for the chosen option.
    Name(Action),
    /// `Enter a group name to rename or [?]:`.
    RenameFrom,
    /// `Enter a new name for group or [?] :` for the group named.
    RenameTo(String),
    /// `Redefine it? <N>` for the existing group named.
    Redefine(String),
    /// `Enter a group description:` after Create's name.
    Description(Option<String>),
    /// Objects gathered for Create, Add or Remove. `group` is Create's new
    /// name, or the group Add and Remove change.
    Gather {
        action: Action,
        group: Option<String>,
        description: String,
    },
    /// `This group is selectable, do you want to change it [Yes/No]? <Y>`.
    Selectable(String),
    /// `Enter position number of the object to reorder (0 - N) or [Reverse order]:`.
    OrderFrom(String),
    /// `Enter new position number for the object (0 - N):` after the position.
    OrderTo { group: String, from: usize },
}

/// `-GROUP`: the command-line form of GROUP, with its options.
pub struct GroupOptionCommand {
    step: Step,
    /// The drawing's groups, to check names and read each group's state.
    groups: Vec<GroupInfo>,
    /// The object gather of Create, Add and Remove.
    gather: Option<SelectObjectsCommand>,
    /// The gather is a Remove: its objects leave the group, and the count line
    /// and prompt say so. The gather itself collects them.
    removing: bool,
    /// The members a Remove takes objects out of.
    remove_targets: Vec<Handle>,
    /// Create answered Y to Redefine: the group replaces the one it names.
    redefining: bool,
}

/// The choice of an option keyword.
enum OptionChoice {
    Action(Action),
    List,
    Rename,
}

impl GroupOptionCommand {
    pub fn new(groups: Vec<GroupInfo>) -> Self {
        Self {
            step: Step::Option,
            groups,
            gather: None,
            removing: false,
            remove_targets: Vec::new(),
            redefining: false,
        }
    }

    /// The members of the named group, for the position prompt.
    fn member_count(&self, name: &str) -> usize {
        find_group(&self.groups, name).map_or(0, |group| group.members.len())
    }

    /// Starts the object gather for `action`. The objects gathered are the
    /// ones to add or to remove, so the gather always collects them (picks
    /// add); a Remove gather's prompt reads `Remove objects:`.
    fn start_gather(&mut self, action: Action) {
        self.gather = Some(SelectObjectsCommand::new("GROUP"));
        self.removing = action == Action::Remove;
    }

    /// The choice of an option keyword, or `None` when it is not one.
    fn option_for(word: &str) -> Option<OptionChoice> {
        Some(match word {
            "" => OptionChoice::Action(Action::Create),
            "?" => OptionChoice::List,
            "O" | "ORDER" => OptionChoice::Action(Action::Order),
            "A" | "ADD" => OptionChoice::Action(Action::Add),
            "R" | "REMOVE" => OptionChoice::Action(Action::Remove),
            "E" | "EXPLODE" => OptionChoice::Action(Action::Explode),
            "RE" | "RENAME" => OptionChoice::Rename,
            "S" | "SELECTABLE" => OptionChoice::Action(Action::Selectable),
            "C" | "CREATE" => OptionChoice::Action(Action::Create),
            _ => return None,
        })
    }

    /// The list named by a `?` answer, and where the command goes next.
    fn list_answered(&mut self, typed: &str) -> CmdResult {
        let pattern = if typed.is_empty() { "*" } else { typed }.to_string();
        let Step::ListQuery(back) = std::mem::replace(&mut self.step, Step::Option) else {
            return CmdResult::Cancel;
        };
        let ends = back.is_none();
        if let Some(back) = back {
            self.step = *back;
        }
        CmdResult::ListGroups { pattern, ends }
    }

    /// `?` at a prompt: the list, then back to the same prompt.
    fn ask_for_list(&mut self, back: Step) -> CmdResult {
        self.step = Step::ListQuery(Some(Box::new(back)));
        CmdResult::NeedPoint
    }

    /// The Name step's answer for `action`.
    fn name_answered(&mut self, action: Action, typed: &str) -> CmdResult {
        if action == Action::Create {
            if typed == "*" {
                self.step = Step::Description(None);
                return CmdResult::NeedPoint;
            }
            return match check_name(&self.groups, typed, None) {
                Ok(()) => {
                    self.step = Step::Description(Some(typed.to_string()));
                    CmdResult::NeedPoint
                }
                // A name in use asks before the group is replaced.
                Err(GroupNameError::InUse(existing)) => {
                    let message = crate::tf!("Group {} already exists.", existing).to_string();
                    self.step = Step::Redefine(existing);
                    CmdResult::ReportMeasurement(message)
                }
                Err(error) => CmdResult::RefuseEntry(name_error_message(&error)),
            };
        }
        let Some(group) = find_group(&self.groups, typed) else {
            return CmdResult::RefuseEntry(not_defined_message(typed));
        };
        let name = group.name.clone();
        let members = group.members.clone();
        match action {
            Action::Add => {
                self.start_gather(Action::Add);
                self.step = Step::Gather {
                    action: Action::Add,
                    group: Some(name),
                    description: String::new(),
                };
                CmdResult::ReportMeasurement(t!("Select objects to add to group...").into_owned())
            }
            Action::Remove => {
                self.start_gather(Action::Remove);
                self.remove_targets = members;
                self.step = Step::Gather {
                    action: Action::Remove,
                    group: Some(name),
                    description: String::new(),
                };
                CmdResult::ReportMeasurement(
                    t!("Select objects to remove from group...").into_owned(),
                )
            }
            Action::Explode => CmdResult::GroupChange(GroupChange::Explode { group: name }),
            Action::Selectable => {
                self.step = Step::Selectable(name);
                CmdResult::NeedPoint
            }
            Action::Order => {
                self.step = Step::OrderFrom(name);
                CmdResult::NeedPoint
            }
            Action::Create => CmdResult::Cancel,
        }
    }

    /// The gathered objects, as the change the chosen option makes.
    fn finish_gather(&mut self, handles: Vec<Handle>) -> CmdResult {
        let Step::Gather {
            action,
            group,
            description,
        } = std::mem::replace(&mut self.step, Step::Option)
        else {
            return CmdResult::Cancel;
        };
        if handles.is_empty() {
            return CmdResult::Cancel;
        }
        match (action, group) {
            (Action::Create, name) => CmdResult::GroupChange(GroupChange::Create {
                name,
                description,
                handles,
                redefine: std::mem::take(&mut self.redefining),
            }),
            (Action::Add, Some(group)) => {
                CmdResult::GroupChange(GroupChange::Add { group, handles })
            }
            (Action::Remove, Some(group)) => {
                CmdResult::GroupChange(GroupChange::Remove { group, handles })
            }
            _ => CmdResult::Cancel,
        }
    }
}

impl CadCommand for GroupOptionCommand {
    fn name(&self) -> &'static str {
        "GROUP"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Option => t!(
                "GROUP  Enter a group option [?/Order/Add/Remove/Explode/REName/Selectable/Create] <Create>:"
            )
            .into_owned(),
            Step::ListQuery(_) => t!("GROUP  Enter group name(s) to list <*>:").into_owned(),
            Step::Name(_) => t!("GROUP  Enter a group name or [?]:").into_owned(),
            Step::RenameFrom => t!("GROUP  Enter a group name to rename or [?]:").into_owned(),
            Step::RenameTo(_) => t!("GROUP  Enter a new name for group or [?] :").into_owned(),
            Step::Redefine(_) => t!("GROUP  Redefine it? <N>").into_owned(),
            Step::Description(_) => t!("GROUP  Enter a group description:").into_owned(),
            Step::Gather { .. } if self.removing => {
                t!("GROUP  Remove objects:").into_owned()
            }
            Step::Gather { .. } => match &self.gather {
                Some(gather) => gather.prompt(),
                None => String::new(),
            },
            Step::Selectable(name) => {
                let selectable = find_group(&self.groups, name).is_some_and(|g| g.selectable);
                if selectable {
                    t!("GROUP  This group is selectable, do you want to change it [Yes/No]? <Y>")
                        .into_owned()
                } else {
                    t!("GROUP  This group is not selectable. do you want to change it [Yes/No]? <Y>")
                        .into_owned()
                }
            }
            Step::OrderFrom(name) => {
                let last = self.member_count(name).saturating_sub(1);
                format!(
                    "{}\n{}",
                    t!(
                        "GROUP  Enter position number of the object to reorder (0 - %{last}) or",
                        last = last
                    ),
                    t!("[Reverse order]:")
                )
            }
            Step::OrderTo { group, .. } => {
                let last = self.member_count(group).saturating_sub(1);
                t!(
                    "GROUP  Enter new position number for the object (0 - %{last}):",
                    last = last
                )
                .into_owned()
            }
        }
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.step, Step::Gather { .. })
            && self
                .gather
                .as_ref()
                .is_some_and(|gather| gather.is_selection_gathering())
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        let Some(gather) = self.gather.as_mut() else {
            return CmdResult::NeedPoint;
        };
        match gather.on_selection_complete(handles) {
            CmdResult::Relaunch(_, _) => CmdResult::NeedPoint,
            other => other,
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
            Step::Option => match Self::option_for(&word) {
                Some(OptionChoice::Action(action)) => {
                    self.step = Step::Name(action);
                    CmdResult::NeedPoint
                }
                Some(OptionChoice::List) => {
                    self.step = Step::ListQuery(None);
                    CmdResult::NeedPoint
                }
                Some(OptionChoice::Rename) => {
                    self.step = Step::RenameFrom;
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError(t!("Invalid option keyword.").into_owned()),
            },
            Step::ListQuery(_) => self.list_answered(typed),
            Step::Name(action) => {
                let action = *action;
                if typed.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                if typed == "?" {
                    return Some(self.ask_for_list(Step::Name(action)));
                }
                self.name_answered(action, typed)
            }
            Step::RenameFrom => {
                if typed.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                if typed == "?" {
                    return Some(self.ask_for_list(Step::RenameFrom));
                }
                match find_group(&self.groups, typed) {
                    Some(group) => {
                        self.step = Step::RenameTo(group.name.clone());
                        CmdResult::NeedPoint
                    }
                    None => CmdResult::RefuseEntry(not_defined_message(typed)),
                }
            }
            Step::RenameTo(old) => {
                let old = old.clone();
                if typed.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                if typed == "?" {
                    return Some(self.ask_for_list(Step::RenameTo(old)));
                }
                match check_name(&self.groups, typed, Some(old.as_str())) {
                    Ok(()) => CmdResult::GroupChange(GroupChange::Rename {
                        group: old,
                        new_name: typed.to_string(),
                    }),
                    // AutoCAD refuses a name in use silently: the command ends.
                    Err(GroupNameError::InUse(_)) => CmdResult::Finish,
                    Err(error) => CmdResult::RefuseEntry(name_error_message(&error)),
                }
            }
            Step::Redefine(name) => {
                let name = name.clone();
                match word.as_str() {
                    "" | "N" | "NO" => CmdResult::Finish,
                    "Y" | "YES" => {
                        self.redefining = true;
                        self.step = Step::Description(Some(name));
                        CmdResult::NeedPoint
                    }
                    _ => CmdResult::ReportError(t!("Yes or No, please.").into_owned()),
                }
            }
            Step::Description(name) => {
                let name = name.clone();
                self.step = Step::Gather {
                    action: Action::Create,
                    group: name,
                    description: typed.to_string(),
                };
                self.start_gather(Action::Create);
                CmdResult::NeedPoint
            }
            Step::Gather { .. } => return self.gather.as_mut()?.on_text_input(text),
            Step::Selectable(name) => {
                let name = name.clone();
                let selectable = find_group(&self.groups, &name).is_some_and(|g| g.selectable);
                match word.as_str() {
                    "" | "Y" | "YES" => CmdResult::GroupChange(GroupChange::SetSelectable {
                        group: name,
                        selectable: !selectable,
                    }),
                    "N" | "NO" => CmdResult::Finish,
                    _ => CmdResult::ReportError(t!("Yes or No, please.").into_owned()),
                }
            }
            Step::OrderFrom(name) => {
                let name = name.clone();
                let count = self.member_count(&name);
                if word == "R" || word == "REVERSE" {
                    return Some(CmdResult::GroupChange(GroupChange::Reverse { group: name }));
                }
                match typed.parse::<usize>() {
                    Ok(from) if from < count => {
                        self.step = Step::OrderTo { group: name, from };
                        CmdResult::NeedPoint
                    }
                    _ => CmdResult::ReportError(
                        crate::tf!(
                            "Position must be between 0 and {}.",
                            count.saturating_sub(1)
                        )
                        .to_string(),
                    ),
                }
            }
            Step::OrderTo { group, from } => {
                let (group, from) = (group.clone(), *from);
                let count = self.member_count(&group);
                match typed.parse::<usize>() {
                    Ok(to) if to < count => {
                        CmdResult::GroupChange(GroupChange::MoveMember { group, from, to })
                    }
                    _ => CmdResult::ReportError(
                        crate::tf!(
                            "Position must be between 0 and {}.",
                            count.saturating_sub(1)
                        )
                        .to_string(),
                    ),
                }
            }
        };
        Some(result)
    }

    fn on_enter(&mut self) -> CmdResult {
        match &self.step {
            Step::Option => {
                self.step = Step::Name(Action::Create);
                CmdResult::NeedPoint
            }
            Step::ListQuery(_) => self.list_answered(""),
            Step::Redefine(_) => CmdResult::Finish,
            Step::Gather { .. } => {
                let handles = self
                    .gather
                    .as_ref()
                    .and_then(|gather| gather.selection_gather_set())
                    .unwrap_or_default();
                self.finish_gather(handles)
            }
            Step::Description(name) => {
                let name = name.clone();
                self.step = Step::Gather {
                    action: Action::Create,
                    group: name,
                    description: String::new(),
                };
                self.start_gather(Action::Create);
                CmdResult::NeedPoint
            }
            Step::Selectable(name) => {
                let name = name.clone();
                let selectable = find_group(&self.groups, &name).is_some_and(|g| g.selectable);
                CmdResult::GroupChange(GroupChange::SetSelectable {
                    group: name,
                    selectable: !selectable,
                })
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
