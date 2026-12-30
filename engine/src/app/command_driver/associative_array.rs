// Associative arrays from the array commands: making one (ARRAYRECT, ARRAYPOLAR,
// ARRAYPATH with Associative Yes) and regenerating it at the grip-edit prompt
// (and ARRAYEDIT). Each is one undo step; the command stays at its prompt.

use super::*;
use crate::modules::draw::modify::array_edit::{
    array_grip_defs, array_grip_menu, ArrayEditCommand, ArrayGripDrag, EditMode,
};
use crate::scene::array_assoc::ArrayLayout;
use crate::scene::model::object::{GripApply, GripMenuItem};

impl OpenCADStudio {
    /// The working plane the array commands work in: the UCS in model space.
    pub(in crate::app) fn array_working_plane(&self, i: usize) -> crate::command::WorkingPlane {
        if self.tabs[i].editing_model_space() {
            self.tabs[i].ucs_xform().working_plane()
        } else {
            crate::command::WorkingPlane::default()
        }
    }

    /// AutoCAD's line after the objects are selected: the array type and
    /// whether the array will be associative.
    pub(in crate::app) fn array_type_line(&mut self, _i: usize, kind: &str, associative: bool) {
        let assoc = if associative { "Yes" } else { "No" };
        self.command_line
            .push_output(&format!("Type = {kind}  Associative = {assoc}"));
    }

    /// Drops the undo entry an array attempt opened when the attempt failed. The
    /// refused attempt rolled its own work back, so it leaves no undo step; the
    /// handles it reserved do not count as a change.
    fn discard_failed_attempt_undo(&mut self, i: usize) {
        if self.graph_undo_open {
            return;
        }
        if self.tabs[i].history.pending.take().is_some() {
            self.tabs[i].scene.document.end_entity_change_recording();
        }
    }

    /// Makes the associative array of `handles` as `layout`, then continues the
    /// command at the grip-edit prompt of the new array.
    pub(super) fn handle_create_associative_array(
        &mut self,
        command: &'static str,
        mut handles: Vec<Handle>,
        layout: ArrayLayout,
    ) -> Option<Task<Message>> {
        let i = self.active_tab;
        // The open undo group of the command ends with this array.
        let group_key = self.active_line_history_group_key(i);
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.finish_line_history_group(i, group_key);
            self.tabs[i].active_cmd = None;
            return Some(Task::none());
        }
        let label = self.history_label_from_active_cmd(i, command);
        self.push_undo_snapshot(i, label.clone());
        let Some(insert) = self.tabs[i]
            .scene
            .create_associative_array(&handles, &layout)
        else {
            self.discard_failed_attempt_undo(i);
            self.tabs[i].active_cmd = None;
            self.tabs[i].snap_result = None;
            self.command_line.push_error(
                crate::t!("The array could not be created; the objects are unchanged.").as_ref(),
            );
            self.finish_line_history_group(i, group_key);
            return None;
        };
        self.tabs[i].dirty = true;
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].snap_result = None;
        self.restore_pre_cmd_tangent();
        let items = layout.placements.len();
        self.command_line.push_output(
            crate::tf!(
                "{label}: associative array of {items} items created.",
                label = label,
                items = items
            )
            .as_ref(),
        );
        self.continue_at_array_grip(i, command, insert);
        self.refresh_properties();
        self.finish_line_history_group(i, group_key);
        None
    }

    /// Regenerates the associative array at `insert` as `layout`, one undo step.
    /// The array command stays active at its prompt.
    pub(super) fn handle_regenerate_associative_array(
        &mut self,
        command: &'static str,
        insert: Handle,
        layout: ArrayLayout,
    ) {
        let i = self.active_tab;
        if self.tabs[i].scene.is_layer_locked(insert) {
            self.reject_locked_edit(i, insert);
            return;
        }
        let label = self.history_label_from_active_cmd(i, command);
        self.push_undo_snapshot(i, label);
        if self.tabs[i]
            .scene
            .regenerate_associative_array(insert, &layout)
        {
            self.tabs[i].dirty = true;
            self.refresh_properties();
        } else if self.tabs[i].scene.associative_array(insert).is_none() {
            self.discard_failed_attempt_undo(i);
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object is not an associative array.").as_ref(),
            );
        } else {
            self.discard_failed_attempt_undo(i);
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the array could not be regenerated; the objects are unchanged.")
                    .as_ref(),
            );
        }
    }

    /// REPlace: the picked objects replace the items `targets` name in the array at
    /// `insert` (the source, for a Source target), as one undo step. The objects
    /// are placed by `base`, or by the centre of their extents. The array command
    /// stays at its prompt.
    pub(super) fn handle_replace_array_items(
        &mut self,
        command: &'static str,
        insert: Handle,
        objects: Vec<Handle>,
        base: Option<glam::DVec3>,
        targets: Vec<crate::scene::array_assoc::ArrayReplaceTarget>,
    ) {
        let i = self.active_tab;
        let mut objects = objects;
        self.retain_unlocked_targets(i, &mut objects);
        if objects.is_empty() {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the objects are on locked layers; nothing is replaced.")
                    .as_ref(),
            );
            return;
        }
        if self.reject_locked_edit(i, insert) {
            return;
        }
        if self.tabs[i].scene.associative_array(insert).is_none() {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object is not an associative array.").as_ref(),
            );
            return;
        }
        let base = match base {
            Some(base) => base,
            None => match self.objects_centre(i, &objects) {
                Some(centre) => centre,
                None => {
                    self.command_line.push_error(
                        crate::t!("ARRAYEDIT: the objects have no extent to place them by.")
                            .as_ref(),
                    );
                    return;
                }
            },
        };
        let label = self.history_label_from_active_cmd(i, command);
        self.push_undo_snapshot(i, label);
        if self.tabs[i]
            .scene
            .replace_associative_array_items(insert, &objects, base, &targets)
        {
            self.tabs[i].dirty = true;
            self.refresh_properties();
            let message =
                if targets.contains(&crate::scene::array_assoc::ArrayReplaceTarget::Source) {
                    crate::t!("ARRAYEDIT: the source of the array is replaced.").into_owned()
                } else {
                    let count = targets.len();
                    crate::tf!("ARRAYEDIT: {count} item(s) replaced.", count = count).into_owned()
                };
            self.command_line.push_output(&message);
        } else {
            self.discard_failed_attempt_undo(i);
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the items could not be replaced; the objects are unchanged.")
                    .as_ref(),
            );
        }
    }

    /// The centre of the extents of the objects `handles` in tab `i`, or `None`
    /// when none of them has an extent. This is the default base point of
    /// replacement objects. AutoCAD's prompt default is `<centroid>`. For one
    /// object the centroid and the extents centre agree (a line's midpoint, a
    /// circle's centre), but for a mixed set they may differ. That is not verified:
    /// the AutoCAD sample has one line, so only the extents centre is kept until a
    /// sample of a mixed set settles it.
    fn objects_centre(&self, i: usize, handles: &[Handle]) -> Option<glam::DVec3> {
        let document = &self.tabs[i].scene.document;
        let mut bounds: Option<([f64; 3], [f64; 3])> = None;
        for handle in handles {
            let Some(entity) = document.get_entity(*handle) else {
                continue;
            };
            let (min, max) = crate::scene::convert::tess::entity_bounds_in(document, entity);
            bounds = Some(match bounds {
                None => (min, max),
                Some((lo, hi)) => (
                    [lo[0].min(min[0]), lo[1].min(min[1]), lo[2].min(min[2])],
                    [hi[0].max(max[0]), hi[1].max(max[1]), hi[2].max(max[2])],
                ),
            });
        }
        bounds.map(|(lo, hi)| (glam::DVec3::from(lo) + glam::DVec3::from(hi)) * 0.5)
    }

    /// RESet: every replaced item of the array at `insert` draws the source again,
    /// as one undo step. The array command stays at its prompt.
    pub(super) fn handle_reset_array_items(&mut self, command: &'static str, insert: Handle) {
        let i = self.active_tab;
        if self.reject_locked_edit(i, insert) {
            return;
        }
        if self.tabs[i].scene.associative_array(insert).is_none() {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object is not an associative array.").as_ref(),
            );
            return;
        }
        let label = self.history_label_from_active_cmd(i, command);
        self.push_undo_snapshot(i, label);
        match self.tabs[i].scene.reset_associative_array_items(insert) {
            Some(0) => {
                self.discard_failed_attempt_undo(i);
                self.command_line
                    .push_output(crate::t!("ARRAYEDIT: no item is replaced.").as_ref());
            }
            Some(count) => {
                self.tabs[i].dirty = true;
                self.refresh_properties();
                self.command_line.push_output(
                    crate::tf!(
                        "ARRAYEDIT: {count} item(s) reset to the source.",
                        count = count
                    )
                    .as_ref(),
                );
            }
            None => {
                self.discard_failed_attempt_undo(i);
                self.command_line.push_error(
                    crate::t!("ARRAYEDIT: the items could not be reset; the array is unchanged.")
                        .as_ref(),
                );
            }
        }
    }

    /// Source: the source of the array at `insert` opens for editing, as the item at
    /// `location` shows it. The source edit runs on the REFEDIT machinery and ends at
    /// ARRAYCLOSE; `group` says whether the array's undo group carries on to it.
    pub(super) fn handle_edit_array_source(
        &mut self,
        insert: Handle,
        location: [i32; 3],
        group: bool,
    ) {
        let i = self.active_tab;
        if self.reject_locked_edit(i, insert) {
            if group {
                self.end_undo_group(i);
            }
            return;
        }
        let Some((source_block, forward, inverse)) =
            self.tabs[i].scene.array_source_placement(insert, location)
        else {
            self.command_line
                .push_error(crate::t!("ARRAYEDIT: the item is not in the array.").as_ref());
            return;
        };
        self.tabs[i].active_cmd = None;
        if !self.begin_refedit_session(i, &source_block, forward, inverse, Some((insert, group)))
            && group
        {
            self.end_undo_group(i);
        }
    }

    /// ASsociative No: the array at `insert` becomes its items as separate objects,
    /// as one undo step, and the array command ends with it.
    pub(super) fn handle_dissociate_associative_array(
        &mut self,
        command: &'static str,
        insert: Handle,
    ) {
        let i = self.active_tab;
        if self.tabs[i].scene.is_layer_locked(insert) {
            self.reject_locked_edit(i, insert);
            return;
        }
        if self.tabs[i].scene.associative_array(insert).is_none() {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object is not an associative array.").as_ref(),
            );
            return;
        }
        let group_key = self.active_line_history_group_key(i);
        let label = self.history_label_from_active_cmd(i, command);
        self.push_undo_snapshot(i, label);
        match self.tabs[i].scene.dissociate_associative_array(insert) {
            Some(count) => {
                self.tabs[i].dirty = true;
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.refresh_properties();
                self.command_line.push_output(
                    crate::tf!(
                        "{command}: the array is now {count} separate objects.",
                        command = command,
                        count = count
                    )
                    .as_ref(),
                );
            }
            None => {
                self.discard_failed_attempt_undo(i);
                self.command_line.push_error(
                    crate::t!("ARRAYEDIT: the array could not be made independent; the array is unchanged.")
                        .as_ref(),
                );
            }
        }
        self.finish_line_history_group(i, group_key);
    }

    /// ARRAYEDIT picked `handle`: an associative array starts its option prompt,
    /// anything else is reported and the pick stays.
    pub(crate) fn handle_edit_associative_array(&mut self, handle: Handle) {
        let i = self.active_tab;
        let Some(record) = self.tabs[i].scene.associative_array(handle) else {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object selected is not an associative array.").as_ref(),
            );
            return;
        };
        let path = match record.params {
            crate::scene::array_assoc::ArrayParams::Path { path, .. } => {
                self.tabs[i].scene.document.get_entity(path).cloned()
            }
            _ => None,
        };
        let Some(picks) = self.tabs[i].scene.array_item_picks(handle) else {
            self.command_line.push_error(
                crate::t!("ARRAYEDIT: the object selected is not an associative array.").as_ref(),
            );
            return;
        };
        // ARRAYEDIT is one undo step: the group it opens ends with the command.
        let owns_group = !self.undo_group_open(i);
        if owns_group {
            self.begin_undo_group(i);
        }
        let edit = ArrayEditCommand::new("ARRAYEDIT", EditMode::ArrayEdit, &record, path)
            .with_item_picks(picks, owns_group);
        self.command_line
            .push_info(&crate::command::CadCommand::prompt(&edit));
        self.tabs[i].active_cmd = Some(Box::new(edit));
    }

    /// Starts the grip-edit prompt of the array at `insert`.
    /// The grips an associative array shows, for the selection: `None` for an
    /// ordinary INSERT, which keeps its own grips.
    pub(in crate::app) fn array_grips_for(
        &self,
        i: usize,
        handle: Handle,
    ) -> Option<Vec<crate::scene::model::object::GripDef>> {
        let scene = &self.tabs[i].scene;
        let record = scene.associative_array(handle)?;
        let path = match &record.params {
            crate::scene::array_assoc::ArrayParams::Path { path, .. } => {
                scene.document.get_entity(*path).cloned()
            }
            _ => None,
        };
        Some(array_grip_defs(&record, path.as_ref()))
    }

    /// Applies one grip step to an associative array. Returns false when `handle`
    /// is not an associative array, so the caller moves the entity itself.
    pub(in crate::app) fn array_grip_step(
        &mut self,
        i: usize,
        handle: Handle,
        grip_id: usize,
        apply: &GripApply,
    ) -> bool {
        if self.array_grip.as_ref().map(|drag| drag.insert()) != Some(handle) {
            let Some(record) = self.tabs[i].scene.associative_array(handle) else {
                return false;
            };
            let path = match &record.params {
                crate::scene::array_assoc::ArrayParams::Path { path, .. } => {
                    self.tabs[i].scene.document.get_entity(*path).cloned()
                }
                _ => None,
            };
            self.array_grip = Some(ArrayGripDrag::new(record, path));
        }
        let Some(drag) = self.array_grip.as_mut() else {
            return false;
        };
        drag.step(grip_id, apply);
        let pieces = drag.preview_pieces(&self.tabs[i].scene.document);
        let wires = self.tabs[i].scene.wires_for_entities(&pieces);
        self.tabs[i].scene.set_preview_wires(wires);
        true
    }

    /// Releases an array grip drag: the candidate array is written as one undo
    /// step. A drag that changed nothing writes nothing. The array command stays
    /// at its grip prompt, which is printed again.
    pub(in crate::app) fn commit_array_grip(&mut self, i: usize) {
        let Some(drag) = self.array_grip.take() else {
            return;
        };
        self.cancel_active_grip_edit();
        if let Some(error) = drag.error.as_ref() {
            self.command_line.push_error(&format!("GRIP: {error}"));
        }
        if drag.changed() {
            let insert = drag.insert();
            self.push_undo_snapshot(i, "GRIP");
            if self.tabs[i]
                .scene
                .regenerate_associative_array(insert, &drag.candidate)
            {
                self.tabs[i].dirty = true;
                self.refresh_properties();
            } else if self.tabs[i].scene.associative_array(insert).is_none() {
                self.discard_failed_attempt_undo(i);
                self.command_line
                    .push_error("GRIP: the object is not an associative array.");
            } else {
                // The array is there; its regeneration failed before any change.
                self.discard_failed_attempt_undo(i);
                self.command_line.push_error(
                    "GRIP: the array could not be regenerated; the objects are unchanged.",
                );
            }
        }
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|cmd| cmd.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    /// Applies one Array tab control, or a value typed into a field, to the array. With no
    /// command active, the selected array is edited through ARRAYEDIT's grip prompt first.
    pub(in crate::app) fn array_tab_control(
        &mut self,
        action: crate::modules::draw::modify::array_edit::ArrayTabAction,
        text: &str,
    ) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].active_cmd.is_none() {
            let selected = self.tabs[i]
                .selected_handle
                .filter(|&handle| self.tabs[i].scene.associative_array(handle).is_some());
            let Some(insert) = selected else {
                return Task::none();
            };
            if matches!(
                action,
                crate::modules::draw::modify::array_edit::ArrayTabAction::Close
            ) {
                return Task::none();
            }
            self.continue_at_array_grip(i, "ARRAYEDIT", insert);
        }
        let result = self.tabs[i]
            .active_cmd
            .as_mut()
            .and_then(|command| command.array_tab_action(action, text));
        match result {
            Some(result) => self.apply_cmd_result(result),
            None => Task::none(),
        }
    }

    /// The multifunction menu of an associative array's grip; `None` for an
    /// ordinary INSERT, which keeps its own menu.
    pub(in crate::app) fn array_grip_menu_items(
        &self,
        i: usize,
        handle: Handle,
        grip_id: usize,
    ) -> Option<Vec<GripMenuItem>> {
        let record = self.tabs[i].scene.associative_array(handle)?;
        Some(array_grip_menu(&record, grip_id))
    }

    /// Starts an array option from a grip menu: at the grip prompt the array's
    /// command is already waiting at, or at a new grip prompt for the array.
    pub(in crate::app) fn array_grip_option(
        &mut self,
        i: usize,
        insert: Handle,
        keyword: &'static str,
    ) {
        let at_prompt = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|cmd| cmd.accepts_grip_pick());
        if !at_prompt {
            if self.tabs[i].active_cmd.is_some() {
                return;
            }
            self.continue_at_array_grip(i, "ARRAYEDIT", insert);
        }
        let _ = self.feed_active_cmd(keyword);
    }

    /// Whether a grip may be pressed now: no command is active, or the active
    /// command is at the grip prompt that accepts grip picks.
    pub(in crate::app) fn grip_pick_available(&self, i: usize) -> bool {
        self.tabs[i]
            .active_cmd
            .as_ref()
            .is_none_or(|cmd| cmd.accepts_grip_pick())
    }

    fn continue_at_array_grip(&mut self, i: usize, command: &'static str, insert: Handle) {
        let Some(record) = self.tabs[i].scene.associative_array(insert) else {
            self.tabs[i].active_cmd = None;
            return;
        };
        let path = match record.params {
            crate::scene::array_assoc::ArrayParams::Path { path, .. } => {
                self.tabs[i].scene.document.get_entity(path).cloned()
            }
            _ => None,
        };
        let edit = ArrayEditCommand::new(command, EditMode::Grip, &record, path);
        self.command_line
            .push_info(&crate::command::CadCommand::prompt(&edit));
        self.tabs[i].active_cmd = Some(Box::new(edit));
    }
}

#[cfg(test)]
mod command_tests {
    //! Array commands through the app: a failed creation or regeneration leaves the
    //! drawing, the sources, the array and the undo stack as they were (M3-008),
    //! and ASsociative No makes the items separate objects in one undo step (PA1-012).
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use crate::scene::array_assoc::{
        item_insert_failure, rectangular_placements, ArrayLayout, ArrayParams,
    };
    use codec::entities::{Circle, Line};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};
    use glam::DVec3;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app
    }

    /// The line (0,0)-(10,0) and the circle of radius 3 at (5,5), both selected.
    fn selected_probe_drawing(app: &mut OpenCADStudio) -> (Handle, Handle) {
        let i = app.active_tab;
        let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
        let mut circle = Circle::new();
        circle.center = Vector3::new(5.0, 5.0, 0.0);
        circle.radius = 3.0;
        let line = app.tabs[i].scene.add_entity(EntityType::Line(line));
        let circle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        for handle in [line, circle] {
            app.tabs[i].scene.select_entity(handle, false);
        }
        (line, circle)
    }

    fn last_messages(app: &OpenCADStudio, count: usize) -> String {
        app.command_line
            .history
            .iter()
            .rev()
            .take(count)
            .map(|entry| entry.text.clone())
            .collect::<Vec<_>>()
            .join(" | ")
    }

    /// The undo steps the drawing holds once the open command entry is closed.
    fn undo_steps(app: &mut OpenCADStudio) -> usize {
        let i = app.active_tab;
        app.finish_pending_history(i);
        app.tabs[i].history.undo_stack.len()
    }

    fn model_space_inserts(app: &OpenCADStudio) -> Vec<Handle> {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Insert(_) => Some(entity.common().handle),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_failed_array_creation_changes_nothing_and_says_so() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let (line, circle) = selected_probe_drawing(&mut app);
        let entities_before = app.tabs[i].scene.document.entities().count();
        let undo_before = undo_steps(&mut app);

        item_insert_failure::fail_at(2);
        refused(&mut app, "The array could not be created; the objects are unchanged.", |a| a.run_command_line("ARRAYRECT"));

        assert!(app.tabs[i].scene.document.get_entity(line).is_some(), "the line stays");
        assert!(app.tabs[i].scene.document.get_entity(circle).is_some(), "the circle stays");
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities_before);
        assert!(model_space_inserts(&app).is_empty(), "no array INSERT is left");
        assert!(
            last_messages(&app, 2).contains("could not be created; the objects are unchanged"),
            "{}",
            last_messages(&app, 2)
        );
        assert_eq!(undo_steps(&mut app), undo_before, "no undo step for a failed array");
    }

    #[test]
    fn a_failed_regeneration_keeps_the_old_items_and_says_so() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_probe_drawing(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
        let insert = model_space_inserts(&app)[0];
        let record = app.tabs[i].scene.associative_array(insert).expect("associative");
        let undo_before = undo_steps(&mut app);

        // Columns 3 at the grip prompt: nine items are built, the fourth fails.
        item_insert_failure::fail_at(3);
        let _ = app.feed_active_cmd("C");
        let _ = app.feed_active_cmd("3");
        refused(&mut app, "ARRAYEDIT: the array could not be regenerated; the objects are unchanged.", |a| a.feed_command(StepInput::Enter));

        let after = app.tabs[i].scene.associative_array(insert).expect("still associative");
        assert_eq!(after.params, record.params, "the array keeps its parameters");
        assert_eq!(after.placements.len(), 12, "the old items stay");
        assert!(
            last_messages(&app, 2).contains("could not be regenerated; the objects are unchanged"),
            "{}",
            last_messages(&app, 2)
        );
        assert_eq!(undo_steps(&mut app), undo_before, "no undo step for a failed regeneration");
    }

    #[test]
    fn replace_source_objects_takes_the_picked_object_as_the_source_and_keeps_the_items() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_probe_drawing(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
        let insert = model_space_inserts(&app)[0];
        let before = app.tabs[i]
            .scene
            .associative_array(insert)
            .expect("associative");
        let picked = app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(2.0, 0.0, 0.0),
            )));

        // REPlace is an ARRAYEDIT option, so the array is picked again with the command:
        // the object, Enter for the centre base point, then Source objects.
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(insert, glam::DVec3::ZERO)));
        let _ = app.feed_active_cmd("RE");
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(picked, glam::DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let _ = app.feed_active_cmd("S");

        let after = app.tabs[i]
            .scene
            .associative_array(insert)
            .expect("still associative");
        assert_eq!(
            after.placements, before.placements,
            "the items keep their placements"
        );
        assert!(
            app.tabs[i].scene.document.get_entity(picked).is_none(),
            "the picked object moved"
        );
        let members = block_objects(&app, &after.source_block);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(_)]),
            "the source is the one picked object: {members:?}"
        );
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "the array command stays at its prompt"
        );
    }

    /// The objects of the anonymous block `name` in the active drawing.
    fn block_objects(app: &OpenCADStudio, name: &str) -> Vec<EntityType> {
        let document = &app.tabs[app.active_tab].scene.document;
        document
            .block_records
            .get(name)
            .map(|block| {
                block
                    .entity_handles
                    .iter()
                    .filter_map(|handle| document.get_entity(*handle).cloned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// A 4 by 2 array of the circle of radius 2 at the origin, spacing 10, based at
    /// the origin. Returns its model-space INSERT.
    fn circle_array(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let mut circle = Circle::new();
        circle.center = Vector3::new(0.0, 0.0, 0.0);
        circle.radius = 2.0;
        let source = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        let params = ArrayParams::Rectangular {
            columns: 4,
            rows: 2,
            levels: 1,
            column_spacing: 10.0,
            row_spacing: 10.0,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements = rectangular_placements(4, 10.0, 0.0, params.stacking(), DVec3::ZERO);
        let layout = ArrayLayout {
            params,
            base: DVec3::ZERO,
            anchor: DVec3::ZERO,
            placements,
        };
        app.tabs[i]
            .scene
            .create_associative_array(&[source], &layout)
            .expect("the array is created")
    }

    /// Adds the line from `from` to `to` to the active drawing.
    fn add_line(app: &mut OpenCADStudio, from: [f64; 3], to: [f64; 3]) -> Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(from[0], from[1], from[2]),
                Vector3::new(to[0], to[1], to[2]),
            )))
    }

    /// The block the item at column `column`, row 0 draws.
    fn item_block(app: &OpenCADStudio, insert: Handle, column: i32) -> String {
        let record = app.tabs[app.active_tab]
            .scene
            .associative_array(insert)
            .expect("associative");
        let slot = record
            .placements
            .iter()
            .position(|p| p.location == [column, 0, 0])
            .expect("the item is in the array");
        record.item_blocks[slot].clone()
    }

    /// A pointer click at `world` as the viewport receives it: move, press, release.
    /// The click is an entity pick when the command asks for one.
    fn click_world(app: &mut OpenCADStudio, world: DVec3) {
        let i = app.active_tab;
        let (vw, vh) = app.tabs[i].scene.selection.borrow().view.vp_size;
        let tile = app.tabs[i].scene.active_model_tile_bounds(vw, vh);
        let local = iced::Rectangle {
            width: tile.width,
            height: tile.height,
            ..iced::Rectangle::default()
        };
        let projected = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(world, local)
            .expect("the click point is in view");
        let at = iced::Point::new(projected.x + tile.x, projected.y + tile.y);
        for message in [
            crate::app::Message::ViewportMove(at),
            crate::app::Message::ViewportLeftPress,
            crate::app::Message::ViewportLeftRelease,
        ] {
            let task = app.update(message);
            app.drive_headless_task(task).expect("the click is handled");
        }
    }

    /// Opens ARRAYEDIT on `insert` and answers REPlace with `line` as the object,
    /// based at (100,0), and the item at column 1, row 0 clicked on its outline at (12,0).
    fn replace_column_one_with(app: &mut OpenCADStudio, insert: Handle, line: Handle) {
        succeeds(app, |a| a.run_command_line("ARRAYEDIT"));
        succeeds(app, |a| a.feed_command(StepInput::EntityPick(insert, DVec3::ZERO)));
        let _ = app.feed_active_cmd("RE");
        succeeds(app, |a| a.feed_command(StepInput::EntityPick(line, DVec3::ZERO)));
        succeeds(app, |a| a.feed_command(StepInput::Enter));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
        click_world(app, DVec3::new(12.0, 0.0, 0.0));
        succeeds(app, |a| a.feed_command(StepInput::Enter));
    }

    #[test]
    fn replace_one_item_erases_the_object_and_draws_it_at_the_items_place() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let line = add_line(&mut app, [100.0, 0.0, 0.0], [103.0, 0.0, 0.0]);

        replace_column_one_with(&mut app, insert, line);

        assert!(
            app.tabs[i].scene.document.get_entity(line).is_none(),
            "the line is erased"
        );
        let replacement = item_block(&app, insert, 1);
        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        assert_ne!(replacement, source, "the item draws its replacement");
        let members = block_objects(&app, &replacement);
        assert!(
            matches!(
                members.as_slice(),
                [EntityType::Line(line)]
                    if (line.start.x).abs() < 1e-9 && (line.end.x - 3.0).abs() < 1e-9
            ),
            "the replacement is the line relative to the base point: {members:?}"
        );
        assert_eq!(
            item_block(&app, insert, 0),
            source,
            "the other items are unchanged"
        );
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "the array command stays at its prompt"
        );
        assert!(
            last_messages(&app, 2).contains("1 item(s) replaced"),
            "{}",
            last_messages(&app, 2)
        );
    }

    #[test]
    fn replace_source_objects_through_the_command_changes_every_item() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let line = add_line(&mut app, [100.0, 0.0, 0.0], [103.0, 0.0, 0.0]);

        succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(insert, DVec3::ZERO)));
        let _ = app.feed_active_cmd("RE");
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(line, DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
        let _ = app.feed_active_cmd("S");

        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        for column in 0..4 {
            assert_eq!(
                item_block(&app, insert, column),
                source,
                "column {column} draws the source"
            );
        }
        let members = block_objects(&app, &source);
        assert!(
            matches!(members.as_slice(), [EntityType::Line(_)]),
            "{members:?}"
        );
        assert!(app.tabs[i].scene.document.get_entity(line).is_none());
    }

    #[test]
    fn reset_through_the_command_restores_the_item_and_stays_at_the_prompt() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let line = add_line(&mut app, [100.0, 0.0, 0.0], [103.0, 0.0, 0.0]);
        replace_column_one_with(&mut app, insert, line);
        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        assert_ne!(item_block(&app, insert, 1), source);

        let _ = app.feed_active_cmd("RES");

        assert_eq!(
            item_block(&app, insert, 1),
            source,
            "the item draws the source again"
        );
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "the array command stays at its prompt"
        );
    }

    /// A row of three text items: the text "A" of height 2 at the origin, its
    /// copies 10 apart along X.
    fn text_array(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let mut text = codec::entities::Text::new();
        text.value = "A".to_string();
        text.insertion_point = Vector3::new(0.0, 0.0, 0.0);
        text.height = 2.0;
        let source = app.tabs[i].scene.add_entity(EntityType::Text(text));
        let params = ArrayParams::Rectangular {
            columns: 3,
            rows: 1,
            levels: 1,
            column_spacing: 10.0,
            row_spacing: 10.0,
            row_elevation: 0.0,
            level_spacing: 1.0,
            angle: 0.0,
        };
        let placements = rectangular_placements(3, 10.0, 0.0, params.stacking(), DVec3::ZERO);
        let layout = ArrayLayout {
            params,
            base: DVec3::ZERO,
            anchor: DVec3::ZERO,
            placements,
        };
        let insert = app.tabs[i]
            .scene
            .create_associative_array(&[source], &layout)
            .expect("the text array is created");
        app.tabs[i].scene.fit_all();
        insert
    }

    #[test]
    fn an_item_that_is_text_is_picked_by_a_click_on_its_glyphs() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = text_array(&mut app);
        let line = add_line(&mut app, [100.0, 0.0, 0.0], [103.0, 0.0, 0.0]);

        succeeds(&mut app, |a| a.run_command_line("ARRAYEDIT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(insert, DVec3::ZERO)));
        let _ = app.feed_active_cmd("RE");
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(line, DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
        // The glyph of the item at column 1 stands from x=10 to about x=11.5, y=0 to 2.
        click_world(&mut app, DVec3::new(10.7, 1.0, 0.0));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        assert_ne!(
            item_block(&app, insert, 1),
            source,
            "the click on the text picks its item: {}",
            last_messages(&app, 3)
        );
        assert_eq!(item_block(&app, insert, 0), source);
        assert_eq!(item_block(&app, insert, 2), source);
    }

    /// Source edit: ARRAYEDIT, Source, the item at column 1, row 0 picked, and a line
    /// drawn in the source at (12,0)-(13,0), which is (2,0)-(3,0) in the source.
    fn edit_source_and_draw_a_line(app: &mut OpenCADStudio, insert: Handle) {
        succeeds(app, |a| a.run_command_line("ARRAYEDIT"));
        succeeds(app, |a| a.feed_command(StepInput::EntityPick(insert, DVec3::ZERO)));
        let _ = app.feed_active_cmd("S");
        click_world(app, DVec3::new(12.0, 0.0, 0.0));
        let i = app.active_tab;
        let session = app.tabs[i]
            .refedit_session
            .clone()
            .expect("the source opens for editing");
        assert_eq!(session.array_insert, Some(insert), "the session belongs to the array");
        assert!(
            session
                .temp_handles
                .iter()
                .all(|h| app.tabs[i].scene.selected.contains(h)),
            "the source copies stay selected for editing"
        );
        add_line(app, [12.0, 0.0, 0.0], [13.0, 0.0, 0.0]);
    }

    #[test]
    fn arrayclose_yes_saves_the_source_edit_and_every_item_draws_it() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;

        edit_source_and_draw_a_line(&mut app, insert);
        succeeds(&mut app, |a| a.dispatch_command("ARRAYCLOSE"));
        let _ = app.feed_active_cmd("Y");

        assert!(
            app.tabs[i].refedit_session.is_none(),
            "the source edit ends"
        );
        let members = block_objects(&app, &source);
        assert!(
            members
                .iter()
                .any(|m| matches!(m, EntityType::Line(line) if (line.start.x - 2.0).abs() < 1e-9)),
            "the drawn line is in the source, relative to the base point: {members:?}"
        );
        for column in 0..4 {
            assert_eq!(
                item_block(&app, insert, column),
                source,
                "column {column} draws the source"
            );
        }
    }

    #[test]
    fn arrayclose_no_discards_the_source_edit_and_changes_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        let before = block_objects(&app, &source);

        edit_source_and_draw_a_line(&mut app, insert);
        succeeds(&mut app, |a| a.dispatch_command("ARRAYCLOSE"));
        let _ = app.feed_active_cmd("N");

        assert!(
            app.tabs[i].refedit_session.is_none(),
            "the source edit ends"
        );
        assert_eq!(
            block_objects(&app, &source),
            before,
            "the source is unchanged"
        );
        assert_eq!(
            app.tabs[i]
                .scene
                .document
                .entities()
                .filter(|e| matches!(e, EntityType::Line(_)))
                .count(),
            0,
            "the drawn line is discarded"
        );
        for column in 0..4 {
            assert_eq!(
                item_block(&app, insert, column),
                source,
                "column {column} is unchanged"
            );
        }
    }

    #[test]
    fn arrayclose_without_a_source_edit_says_so() {
        let mut app = fresh_app();
        refused(&mut app, "ARRAYCLOSE: no array source is being edited.", |a| a.dispatch_command("ARRAYCLOSE"));
        assert!(
            last_messages(&app, 1).contains("no array source is being edited"),
            "{}",
            last_messages(&app, 1)
        );
    }

    #[test]
    fn one_arrayedit_session_is_one_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let insert = circle_array(&mut app);
        let line = add_line(&mut app, [100.0, 0.0, 0.0], [103.0, 0.0, 0.0]);
        let source = app.tabs[i]
            .scene
            .associative_array(insert)
            .unwrap()
            .source_block;
        let undo_before = undo_steps(&mut app);

        // A replacement and a reset in one ARRAYEDIT session, ended by Enter.
        replace_column_one_with(&mut app, insert, line);
        let _ = app.feed_active_cmd("RES");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        assert_eq!(
            undo_steps(&mut app),
            undo_before + 1,
            "the session is one undo step"
        );
        app.automation_op(r#"{"op":"undo"}"#);
        assert!(
            app.tabs[i].scene.document.get_entity(line).is_some(),
            "the line is back"
        );
        assert_eq!(
            item_block(&app, insert, 1),
            source,
            "the items are as before the session"
        );
    }

    #[test]
    fn asassociative_no_makes_the_items_separate_objects_and_one_undo_restores_the_array() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_probe_drawing(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYRECT"));
        let insert = model_space_inserts(&app)[0];

        let _ = app.feed_active_cmd("AS");
        let _ = app.feed_active_cmd("N");

        assert!(
            app.tabs[i].scene.associative_array(insert).is_none(),
            "the array definition is gone"
        );
        assert!(model_space_inserts(&app).is_empty(), "no array INSERT is left");
        let objects = app
            .tabs[i]
            .scene
            .document
            .entities()
            .filter(|entity| matches!(entity, EntityType::Line(_) | EntityType::Circle(_)))
            .count();
        assert_eq!(objects, 24, "twelve items of the two sources, each a separate object");
        assert!(app.tabs[i].active_cmd.is_none(), "the array command ends");

        app.automation_op(r#"{"op":"undo"}"#);
        assert!(
            app.tabs[i].scene.associative_array(insert).is_some(),
            "one undo restores the array record"
        );
    }

    /// The circle of radius 3 at (10,0,0), selected.
    fn selected_circle_at_ten(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let mut circle = Circle::new();
        circle.center = Vector3::new(10.0, 0.0, 0.0);
        circle.radius = 3.0;
        let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        app.tabs[i].scene.select_entity(handle, false);
        handle
    }

    /// Each item INSERT of the array as the drawing stores it: its WCS insertion
    /// point, its normal, and its rotation about the normal in [0, 2π). The
    /// insertion point is stored in the OCS of the normal, as AutoCAD does.
    fn item_frames(app: &OpenCADStudio, insert: Handle) -> Vec<(DVec3, DVec3, f64)> {
        let i = app.active_tab;
        let document = &app.tabs[i].scene.document;
        let record = app.tabs[i]
            .scene
            .associative_array(insert)
            .expect("an associative array");
        let dvec = |v: Vector3| DVec3::new(v.x, v.y, v.z);
        let block = document
            .block_records
            .get(&record.item_block)
            .expect("the item block");
        block
            .entity_handles
            .iter()
            .map(|handle| {
                let Some(EntityType::Insert(item)) = document.get_entity(*handle) else {
                    panic!("an item is an INSERT");
                };
                let world = codec::types::Matrix3::arbitrary_axis(item.normal) * item.insert_point;
                (
                    record.anchor + dvec(world),
                    dvec(item.normal),
                    item.rotation.rem_euclid(std::f64::consts::TAU),
                )
            })
            .collect()
    }

    /// Whether two angles in radians are the same turn.
    fn same_turn(a: f64, b: f64) -> bool {
        let difference = (a - b).rem_euclid(std::f64::consts::TAU);
        difference < 1e-9 || difference > std::f64::consts::TAU - 1e-9
    }

    /// M3-009: the measured 4-item axis test. The circle at (10,0,0) is turned about
    /// the axis (0,0,0)-(0,1,0), four items, as AutoCAD measured: centres (10,0,0),
    /// (0,0,10), (-10,0,0), (0,0,-10) and normals (0,0,1), (-1,0,0), (0,0,-1),
    /// (1,0,0). The item INSERTs are stored as AutoCAD stores them, and the axis
    /// reads back from the BaseNormal (0,1,0) as (0,-1,0), the turn direction.
    #[test]
    fn polar_about_the_y_axis_places_four_items_as_autocad_measured() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_circle_at_ten(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
        let _ = app.feed_active_cmd("A");
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 1.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let insert = model_space_inserts(&app)[0];
        let _ = app.feed_active_cmd("I");
        let _ = app.feed_active_cmd("4");

        let frames = item_frames(&app, insert);
        assert_eq!(frames.len(), 4, "{frames:?}");
        // (centre, normal, rotation of the item INSERT): AutoCAD's measured items.
        let expected = [
            (DVec3::new(10.0, 0.0, 0.0), DVec3::Z, 0.0),
            (
                DVec3::new(0.0, 0.0, 10.0),
                DVec3::new(-1.0, 0.0, 0.0),
                std::f64::consts::FRAC_PI_2,
            ),
            (DVec3::new(-10.0, 0.0, 0.0), DVec3::new(0.0, 0.0, -1.0), 0.0),
            (
                DVec3::new(0.0, 0.0, -10.0),
                DVec3::new(1.0, 0.0, 0.0),
                3.0 * std::f64::consts::FRAC_PI_2,
            ),
        ];
        for (centre, normal, turn) in expected {
            let found = frames.iter().any(|(c, n, r)| {
                (*c - centre).length() < 1e-9
                    && (*n - normal).length() < 1e-9
                    && same_turn(*r, turn)
            });
            assert!(
                found,
                "no item at {centre:?} with normal {normal:?} turned {turn}: {frames:?}"
            );
        }
        let record = app.tabs[i]
            .scene
            .associative_array(insert)
            .expect("the array");
        match record.params {
            crate::scene::array_assoc::ArrayParams::Polar { axis, .. } => {
                assert!(
                    (axis - DVec3::new(0.0, -1.0, 0.0)).length() < 1e-9,
                    "axis {axis:?}"
                );
            }
            other => panic!("a polar array expected: {other:?}"),
        }
    }

    /// The fill is the master value: Items keeps the fill, so F 270 and then I 4 put
    /// the items at 0, 90, 180 and 270 degrees.
    #[test]
    fn items_keep_the_fill_angle_set_by_fill() {
        let mut app = fresh_app();
        selected_circle_at_ten(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let insert = model_space_inserts(&app)[0];
        let _ = app.feed_active_cmd("F");
        let _ = app.feed_active_cmd("270");
        let _ = app.feed_active_cmd("I");
        let _ = app.feed_active_cmd("4");

        let frames = item_frames(&app, insert);
        let mut turns: Vec<f64> = frames
            .iter()
            .map(|(_, _, r)| r.to_degrees().round())
            .collect();
        turns.sort_by(f64::total_cmp);
        assert_eq!(turns, vec![0.0, 90.0, 180.0, 270.0], "{frames:?}");
    }

    /// The ASsociative option of a polar array asks AutoCAD's own question.
    #[test]
    fn polar_associative_option_asks_create_associative_array() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_circle_at_ten(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let _ = app.feed_active_cmd("AS");
        let prompt = app.tabs[i]
            .active_cmd
            .as_ref()
            .map(|cmd| cmd.prompt())
            .unwrap_or_default();
        assert_eq!(
            prompt,
            "ARRAYPOLAR  Create associative array [Yes/No] <Yes>:"
        );
    }

    /// Angle between sets the fill: A 45 with six items fills 225 degrees, and a
    /// negative fill turns clockwise.
    #[test]
    fn angle_between_sets_the_fill_and_a_negative_fill_turns_clockwise() {
        let mut app = fresh_app();
        let i = app.active_tab;
        selected_circle_at_ten(&mut app);
        succeeds(&mut app, |a| a.run_command_line("ARRAYPOLAR"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let insert = model_space_inserts(&app)[0];
        let fill_of = |app: &OpenCADStudio| match app.tabs[i]
            .scene
            .associative_array(insert)
            .expect("the array")
            .params
        {
            crate::scene::array_assoc::ArrayParams::Polar { fill_angle, .. } => {
                fill_angle.to_degrees()
            }
            other => panic!("a polar array expected: {other:?}"),
        };
        let _ = app.feed_active_cmd("A");
        let _ = app.feed_active_cmd("45");
        assert!(
            (fill_of(&app) - 225.0).abs() < 1e-9,
            "fill {}",
            fill_of(&app)
        );
        let _ = app.feed_active_cmd("F");
        let _ = app.feed_active_cmd("-90");
        assert!(
            (fill_of(&app) + 90.0).abs() < 1e-9,
            "fill {}",
            fill_of(&app)
        );
    }
}
