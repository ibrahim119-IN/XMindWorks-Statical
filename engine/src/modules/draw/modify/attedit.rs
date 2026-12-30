// ATTEDIT / EATTEDIT command — pick a block reference with attributes, then
// open the attribute editor dialog on it. ATTEDIT opens the classic Edit
// Attributes dialog; EATTEDIT opens the enhanced attribute editor (three tabs).
//
// This command only performs the entity pick. Once a block is chosen it
// reports the handle through `attedit_pending_handle`; the command host
// (`command_driver`) ends the command and opens the editor dialog in the mode
// this command was started in. When a suitable block is already selected, the
// dispatch opens the dialog directly and never starts this command (see
// `app::commands::inquiry`).

use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult};
use crate::scene::model::wire_model::WireModel;

pub struct AtteditCommand {
    /// The picked block reference, once the user clicks one.
    picked: Option<codec::Handle>,
    /// True for EATTEDIT (enhanced editor), false for ATTEDIT (classic dialog).
    enhanced: bool,
}

impl AtteditCommand {
    /// The classic ATTEDIT pick.
    pub fn new() -> Self {
        Self { picked: None, enhanced: false }
    }

    /// The EATTEDIT pick: the picked block opens the enhanced editor.
    pub fn new_enhanced() -> Self {
        Self { picked: None, enhanced: true }
    }
}

impl CadCommand for AtteditCommand {
    fn name(&self) -> &'static str {
        if self.enhanced {
            "EATTEDIT"
        } else {
            "ATTEDIT"
        }
    }

    fn prompt(&self) -> String {
        if self.enhanced {
            t!("EATTEDIT  Select block with attributes:").into_owned()
        } else {
            t!("ATTEDIT  Select block with attributes:").into_owned()
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.picked.is_none()
    }

    fn on_entity_pick(&mut self, handle: codec::Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        // Record the pick and yield: the host reads `attedit_pending_handle`
        // and opens the editor dialog for this block.
        self.picked = Some(handle);
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_preview_wires(&mut self, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }

    fn attedit_pending_handle(&self) -> Option<codec::Handle> {
        self.picked
    }
}

/// -ATTEDIT on the command line: pick a block reference, then answer each of its
/// attributes in turn — `Value for TAG <current>:` — with a new value, or Enter to
/// keep it. The changed values go back as one edit of the block reference when
/// its last attribute is answered, so one undo step covers the block. Escape
/// leaves the block as it was.
pub struct AtteditWalkCommand {
    /// The block reference picked, handed in by the host before the pick is
    /// reported.
    picked: Option<codec::EntityType>,
    /// The block reference being walked: its handle and a working copy.
    walking: Option<(codec::Handle, codec::entities::Insert)>,
    /// The attribute the next answer is for.
    next: usize,
    /// Attributes whose value was changed while walking this block.
    changed: usize,
}

impl AtteditWalkCommand {
    pub fn new() -> Self {
        Self { picked: None, walking: None, next: 0, changed: 0 }
    }

    /// The attribute the walk is on, if a block is being walked.
    fn current_tag_and_value(&self) -> Option<(String, String)> {
        let (_, insert) = self.walking.as_ref()?;
        let attribute = insert.attributes.get(self.next)?;
        Some((attribute.tag.clone(), attribute.get_value().to_string()))
    }

    /// Move to the next attribute; after the last one the block reference goes
    /// back as one edit, or the walk reports that nothing changed.
    fn answer_current(&mut self) -> CmdResult {
        let Some((handle, insert)) = self.walking.as_ref() else {
            return CmdResult::NeedPoint;
        };
        self.next += 1;
        if self.next < insert.attributes.len() {
            return CmdResult::NeedPoint;
        }
        let handle = *handle;
        let Some((_, insert)) = self.walking.take() else {
            return CmdResult::NeedPoint;
        };
        let changed = self.changed;
        self.next = 0;
        self.changed = 0;
        if changed == 0 {
            return CmdResult::ReportMeasurement(
                crate::t!("ATTEDIT: no attribute value was changed.").into_owned(),
            );
        }
        CmdResult::ReplaceEntity(handle, vec![codec::EntityType::Insert(insert)])
    }
}

impl CadCommand for AtteditWalkCommand {
    fn name(&self) -> &'static str {
        "-ATTEDIT"
    }

    fn prompt(&self) -> String {
        match self.current_tag_and_value() {
            Some((tag, value)) => crate::tf!(
                "-ATTEDIT  Value for {tag} <{value}>:",
                tag = tag,
                value = value
            )
            .into_owned(),
            None => crate::t!("-ATTEDIT  Select block references:").into_owned(),
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.walking.is_none()
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: codec::EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: codec::Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match self.picked.take() {
            Some(codec::EntityType::Insert(insert)) if !insert.attributes.is_empty() => {
                self.walking = Some((handle, insert));
                self.next = 0;
                self.changed = 0;
                CmdResult::NeedPoint
            }
            Some(codec::EntityType::Insert(_)) => CmdResult::ReportError(
                crate::t!("-ATTEDIT: this block reference has no attributes.").into_owned(),
            ),
            _ => CmdResult::ReportError(
                crate::t!("-ATTEDIT: select a block reference.").into_owned(),
            ),
        }
    }

    fn wants_text_input(&self) -> bool {
        self.walking.is_some()
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let value = text.trim();
        if self.walking.is_none() {
            return None;
        }
        if !value.is_empty() {
            if let Some((_, insert)) = self.walking.as_mut() {
                if let Some(attribute) = insert.attributes.get_mut(self.next) {
                    attribute.set_value(value);
                    self.changed += 1;
                }
            }
        }
        Some(self.answer_current())
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.walking.is_some() {
            // Enter keeps the attribute's value and moves on.
            return self.answer_current();
        }
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_preview_wires(&mut self, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["ATTEDIT", "EATTEDIT"] });

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{AttributeEntity, Insert};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    fn block_with_two_attributes() -> Insert {
        let mut insert = Insert::new("BLK", Vector3::new(0.0, 0.0, 0.0));
        insert.attributes.push(AttributeEntity::new("A".to_string(), "1".to_string()));
        insert.attributes.push(AttributeEntity::new("B".to_string(), "2".to_string()));
        insert
    }

    /// B1-020: -ATTEDIT asks for each attribute in turn. Enter keeps a value, a
    /// typed value replaces it, and the block goes back as one edit at the end.
    #[test]
    fn the_walk_keeps_a_value_on_enter_and_replaces_the_one_typed() {
        let mut cmd = AtteditWalkCommand::new();
        assert!(cmd.prompt().contains("Select block references"), "{}", cmd.prompt());
        cmd.inject_picked_entity(EntityType::Insert(block_with_two_attributes()));
        assert!(matches!(cmd.on_entity_pick(Handle::new(7), DVec3::ZERO), CmdResult::NeedPoint));
        assert_eq!(cmd.prompt(), "-ATTEDIT  Value for A <1>:");
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        assert_eq!(cmd.prompt(), "-ATTEDIT  Value for B <2>:");
        let Some(CmdResult::ReplaceEntity(handle, entities)) = cmd.on_text_input("42") else {
            panic!("the answered block goes back as one edit");
        };
        assert_eq!(handle, Handle::new(7));
        let EntityType::Insert(insert) = &entities[0] else { panic!("an insert comes back") };
        assert_eq!(insert.attributes[0].get_value(), "1");
        assert_eq!(insert.attributes[1].get_value(), "42");
        assert!(cmd.prompt().contains("Select block references"), "{}", cmd.prompt());
    }

    /// Answering every attribute with Enter changes nothing and says so.
    #[test]
    fn a_walk_that_changes_nothing_reports_it() {
        let mut cmd = AtteditWalkCommand::new();
        cmd.inject_picked_entity(EntityType::Insert(block_with_two_attributes()));
        let _ = cmd.on_entity_pick(Handle::new(7), DVec3::ZERO);
        let _ = cmd.on_enter();
        let CmdResult::ReportMeasurement(message) = cmd.on_enter() else {
            panic!("the walk reports that nothing changed");
        };
        assert!(message.contains("no attribute value was changed"), "{message}");
    }
}
