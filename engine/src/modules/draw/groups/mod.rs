//! Groups: GROUP, -GROUP, GROUPEDIT and UNGROUP. The commands here hold the
//! prompts and the answers; the change itself is a [`GroupChange`] the app
//! applies as one undo step, and it ends the command that asked for it.

pub mod group;
pub mod group_option;
pub mod groupedit;
pub mod ungroup;

use codec::Handle;

use crate::scene::{check_group_name_against, GroupNameError, Scene};
use crate::t;

/// A change to the drawing's groups, named by the group it changes.
#[derive(Debug, Clone, PartialEq)]
pub enum GroupChange {
    /// A new group of `handles`. `name: None` makes an unnamed group. With
    /// `redefine` the group already named `name` is replaced (-GROUP Redefine).
    Create {
        name: Option<String>,
        description: String,
        handles: Vec<Handle>,
        redefine: bool,
    },
    /// Objects join group `group`.
    Add { group: String, handles: Vec<Handle> },
    /// Objects leave group `group`.
    Remove { group: String, handles: Vec<Handle> },
    /// Group `group` is dissolved; its objects stay.
    Explode { group: String },
    /// Group `group` takes the name `new_name`.
    Rename { group: String, new_name: String },
    /// Group `group` becomes selectable or not as one object.
    SetSelectable { group: String, selectable: bool },
    /// The member order of group `group` is reversed.
    Reverse { group: String },
    /// The member at position `from` of group `group` moves to position `to`.
    MoveMember {
        group: String,
        from: usize,
        to: usize,
    },
}

/// A group as a group command sees it: what its prompts need, read when the
/// command started and kept up to date by the command's own changes.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupInfo {
    pub name: String,
    pub unnamed: bool,
    pub selectable: bool,
    pub members: Vec<Handle>,
}

/// Every group of the drawing, sorted by name.
pub fn group_infos(scene: &Scene) -> Vec<GroupInfo> {
    let mut infos: Vec<GroupInfo> = scene
        .groups()
        .map(|group| GroupInfo {
            name: group.name.clone(),
            unnamed: group.unnamed,
            selectable: group.selectable,
            members: group.entities.clone(),
        })
        .collect();
    infos.sort_by_key(|info| info.name.to_ascii_uppercase());
    infos
}

/// The group named `name` (ignoring case) among `groups`.
pub fn find_group<'a>(groups: &'a [GroupInfo], name: &str) -> Option<&'a GroupInfo> {
    groups.iter().find(|group| group.name.eq_ignore_ascii_case(name))
}

/// The name rules over the names of `groups`. The name the group already has
/// may be given back to it (`except`).
pub fn check_name(
    groups: &[GroupInfo],
    name: &str,
    except: Option<&str>,
) -> Result<(), GroupNameError> {
    check_group_name_against(
        name,
        groups
            .iter()
            .map(|group| group.name.as_str())
            .filter(|used| except.map_or(true, |own| !used.eq_ignore_ascii_case(own))),
    )
}

/// The command line's words for a refused group name.
pub fn name_error_message(error: &GroupNameError) -> String {
    match error {
        GroupNameError::Empty => t!("A group needs a name.").into_owned(),
        GroupNameError::ReservedStar(name) => {
            crate::tf!("Group name \"{}\" cannot start with *.", name).to_string()
        }
        GroupNameError::InUse(name) => {
            crate::tf!("Group {} already exists.", name).to_string()
        }
    }
}

/// `Group NAME is not defined.`, as AutoCAD reports a name no group has.
pub fn not_defined_message(name: &str) -> String {
    crate::tf!("Group {} is not defined.", name).to_string()
}

/// The `?` list: a header and one row per named group matching `pattern`
/// (`*` and `?` as wildcards, ignoring case). Unnamed groups are not listed.
pub fn group_list_text(groups: &[GroupInfo], pattern: &str) -> String {
    let mut lines = vec![format!("{:<32}{}", "Defined groups.", "Selectable")];
    for group in groups.iter().filter(|g| !g.unnamed && wildcard_match(pattern, &g.name)) {
        let selectable = if group.selectable { "Yes" } else { "No" };
        lines.push(format!("  {:<32}{}", group.name, selectable));
    }
    lines.join("\n")
}

/// Case-insensitive match of `name` against a pattern with `*` (any run) and
/// `?` (any one character).
pub fn wildcard_match(pattern: &str, name: &str) -> bool {
    let pattern: Vec<char> = pattern.to_ascii_uppercase().chars().collect();
    let name: Vec<char> = name.to_ascii_uppercase().chars().collect();
    let (mut p, mut n) = (0usize, 0usize);
    let (mut star, mut mark) = (None::<usize>, 0usize);
    while n < name.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == name[n]) {
            p += 1;
            n += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            mark = n;
            p += 1;
        } else if let Some(s) = star {
            p = s + 1;
            mark += 1;
            n = mark;
        } else {
            return false;
        }
    }
    while p < pattern.len() && pattern[p] == '*' {
        p += 1;
    }
    p == pattern.len()
}
