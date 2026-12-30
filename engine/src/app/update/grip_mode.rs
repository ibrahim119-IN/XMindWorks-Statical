//! AutoCAD grip command modes. A hot grip starts at STRETCH, and Space or Enter
//! cycles it through MOVE, ROTATE, SCALE and MIRROR and back. The stretch is the
//! grip's own drag (`active_grip`). The other modes run the MOVE, ROTATE, SCALE
//! and MIRROR constructions as a grip command (`GripModeCommand`) from the same
//! hot grip, which stays the base point. The grip stays hot while its mode runs.

use crate::app::{Message, OpenCADStudio};
use crate::command::{CmdOption, WorkingPlane};
use crate::modules::draw::modify::grip_mode::{
    keyword_names, GripCommandMode, GripModeCommand, GripModeSource,
};
use crate::scene::pick::grip::{GripAnchor, GripEditMode};
use crate::ui::popup::context_menu::GripMenuCmd;
use codec::Handle;
use iced::Task;

impl OpenCADStudio {
    pub(in crate::app) fn intercept_grip_session_message(
        &mut self,
        message: &Message,
    ) -> Option<Task<Message>> {
        let i = self.active_tab;
        let engaged = self.tabs[i].active_grip.is_some() || self.grip_command_mode().is_some();
        if (engaged || self.array_grip.is_some() || self.grip_pending.is_some())
            && matches!(
                message,
                Message::DeleteSelected | Message::CapturedDeleteResolved { .. }
            )
        {
            return Some(Task::none());
        }
        if !engaged {
            return None;
        }
        if matches!(message, Message::ViewportLeftPress | Message::ViewportLeftRelease)
            && self.shift_down
        {
            if let Some(command) = self.tabs[i]
                .active_cmd
                .as_mut()
                .and_then(|cmd| cmd.grip_mode_command_mut())
            {
                command.enable_copy();
            } else if self.tabs[i]
                .active_grip
                .as_ref()
                .is_some_and(|grip| grip.mode == GripEditMode::Stretch)
            {
                self.tabs[i].grip_copy = true;
            }
        }
        let copy = self.tabs[i].grip_copy
            || self.tabs[i]
                .active_cmd
                .as_ref()
                .and_then(|cmd| cmd.grip_mode_command())
                .is_some_and(GripModeCommand::copy);
        if copy
            && matches!(message, Message::CommandFinalize | Message::CommandSubmit)
            && self.command_line.input.trim().is_empty()
            && !self.grip_dyn_typed()
        {
            return Some(self.update(Message::CommandEscape));
        }
        None
    }

    /// The grip command mode the hot grip is in. `None` is STRETCH.
    pub(in crate::app) fn grip_command_mode(&self) -> Option<GripCommandMode> {
        self.tabs[self.active_tab]
            .active_cmd
            .as_ref()?
            .grip_mode_command()
            .map(GripModeCommand::mode)
    }

    /// Space and Enter cycle a hot grip that is a plain stretch or a grip command
    /// mode. Array grips, special grips (lengthen, radius, ...) and constrained
    /// grips keep their own Enter.
    pub(in crate::app) fn grip_cycle_available(&self) -> bool {
        if self.array_grip.is_some() || self.grip_pending.is_some() {
            return false;
        }
        if self.grip_command_mode().is_some() {
            return true;
        }
        let tab = &self.tabs[self.active_tab];
        if tab.active_cmd.is_some() {
            return false;
        }
        match tab.active_grip.as_ref() {
            Some(grip) if grip.mode.is_dynamic_parameter() => true,
            Some(grip) => {
                grip.mode == GripEditMode::Stretch
                    && grip.axis.is_none()
                    && grip.plane.is_none()
                    && !grip.gizmo
            }
            // Several grips made hot by Shift-click, with no stretch engaged.
            None => !self.hot_grip_targets(self.active_tab).is_empty(),
        }
    }

    /// Whether a typed Dynamic Input value is waiting in one of the boxes.
    pub(in crate::app) fn grip_dyn_typed(&self) -> bool {
        self.tabs[self.active_tab]
            .dyn_fields
            .iter()
            .any(|field| field.buffer.is_some())
    }

    /// Space or Enter on a cyclable hot grip (see `grip_cycle_available`): the next
    /// mode in the order STRETCH, MOVE, ROTATE, SCALE, MIRROR, STRETCH.
    pub(in crate::app) fn cycle_grip_mode(&mut self) -> Task<Message> {
        let next = match self.grip_command_mode() {
            None => Some(GripCommandMode::Move),
            Some(GripCommandMode::Move) => Some(GripCommandMode::Rotate),
            Some(GripCommandMode::Rotate) => Some(GripCommandMode::Scale),
            Some(GripCommandMode::Scale) => Some(GripCommandMode::Mirror),
            Some(GripCommandMode::Mirror) => None,
        };
        self.set_grip_mode(next)
    }

    /// Puts the hot grip into `mode`; `None` is STRETCH. The grip stays hot.
    pub(in crate::app) fn set_grip_mode(&mut self, mode: Option<GripCommandMode>) -> Task<Message> {
        let i = self.active_tab;
        match (self.grip_command_mode(), mode) {
            (None, None) => Task::none(),
            (None, Some(mode)) => self.start_grip_command_mode(i, mode),
            (Some(current), Some(mode)) if current == mode => Task::none(),
            (Some(_), Some(mode)) => self.switch_grip_command_mode(i, mode),
            (Some(_), None) => self.return_grip_to_stretch(i),
        }
    }

    /// Starts a grip command mode from the engaged stretch grip. The stretch drag
    /// is dropped first; nothing has moved yet, so the mode previews from the same
    /// hot grip. Every grip the stretch covers stays hot.
    fn start_grip_command_mode(&mut self, i: usize, mode: GripCommandMode) -> Task<Message> {
        if self.tabs[i].active_cmd.is_some() {
            return Task::none();
        }
        let copy = self.tabs[i].grip_copy;
        // The grips the mode runs from: the engaged stretch, or the grips made hot
        // by Shift-click, whose base point is the one picked last.
        let (anchor, targets) = match self.tabs[i].active_grip.clone() {
            Some(grip) => {
                let is_translate = grip.targets.iter().any(|target| {
                    target.handle == grip.handle
                        && target.grip_id == grip.grip_id
                        && target.is_translate
                });
                let anchor = GripAnchor {
                    handle: grip.handle,
                    grip_id: grip.grip_id,
                    is_translate,
                    world: grip.origin_world,
                };
                let targets: Vec<GripAnchor> = grip
                    .targets
                    .iter()
                    .map(|target| GripAnchor {
                        handle: target.handle,
                        grip_id: target.grip_id,
                        is_translate: target.is_translate,
                        world: target.last_world,
                    })
                    .collect();
                // The stretch drag is dropped first; nothing has moved yet, so the
                // mode previews from the same hot grip.
                let owns_group = std::mem::take(&mut self.tabs[i].grip_owns_history_group);
                self.cancel_active_grip_edit();
                self.tabs[i].grip_owns_history_group = owns_group;
                (anchor, targets)
            }
            None => {
                let targets = self.hot_grip_targets(i);
                let Some(anchor) = self.hot_grip_base(i, &targets) else {
                    return Task::none();
                };
                (anchor, targets)
            }
        };
        self.grip_pending = None;
        let handles: Vec<Handle> = self.tabs[i]
            .scene
            .selected_entities()
            .into_iter()
            .map(|(handle, _)| handle)
            .collect();
        for target in &targets {
            self.tabs[i]
                .hot_grips
                .insert((target.handle, target.grip_id));
        }
        self.tabs[i].grip_anchor = Some(anchor);
        self.last_point = Some(anchor.world);
        let source = self.grip_mode_source(i, &handles, mode);
        let plane = self.grip_working_plane(i);
        self.tabs[i].active_cmd = Some(Box::new(GripModeCommand::new(
            mode,
            source,
            anchor.world,
            copy,
            plane,
        )));
        self.sync_dyn_fields();
        Task::none()
    }

    /// The grips made hot by Shift-click that are on the selection.
    fn hot_grip_targets(&self, i: usize) -> Vec<GripAnchor> {
        let tab = &self.tabs[i];
        tab.selected_grip_handles
            .iter()
            .copied()
            .zip(tab.selected_grips.iter())
            .filter(|(owner, grip)| {
                !crate::app::dynamic_params::is_reference_grip(grip.id)
                    && tab.hot_grips.contains(&(*owner, grip.id))
            })
            .map(|(owner, grip)| GripAnchor {
                handle: owner,
                grip_id: grip.id,
                is_translate: grip.is_midpoint,
                world: grip.world,
            })
            .collect()
    }

    /// The base point of a mode started from hot grips: the grip Shift-clicked
    /// last, or the first one when that grip is no longer hot.
    fn hot_grip_base(&self, i: usize, targets: &[GripAnchor]) -> Option<GripAnchor> {
        let last = self.tabs[i].hot_grip_last;
        targets
            .iter()
            .copied()
            .find(|target| last == Some((target.handle, target.grip_id)))
            .or_else(|| targets.first().copied())
    }

    /// Engages the stretch on the grips made hot by Shift-click, as a click on
    /// their base grip does.
    fn engage_hot_grips(&mut self, i: usize) {
        let targets = self.hot_grip_targets(i);
        let Some(anchor) = self.hot_grip_base(i, &targets) else {
            return;
        };
        let edit = self.grip_edit_for_hit(
            i,
            anchor.handle,
            anchor.grip_id,
            anchor.is_translate,
            anchor.world,
        );
        self.tabs[i].active_grip = Some(edit);
        self.sync_dyn_fields();
    }

    /// Moves a running grip command mode to another mode. The objects, base point
    /// and Copy setting carry over.
    fn switch_grip_command_mode(&mut self, i: usize, mode: GripCommandMode) -> Task<Message> {
        let Some((handles, base, copy, plane)) = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.grip_mode_command())
            .map(|cmd| {
                (
                    cmd.source().handles.clone(),
                    cmd.base(),
                    cmd.copy(),
                    cmd.plane(),
                )
            })
        else {
            return Task::none();
        };
        let source = self.grip_mode_source(i, &handles, mode);
        self.tabs[i].active_cmd = Some(Box::new(GripModeCommand::new(
            mode, source, base, copy, plane,
        )));
        self.sync_dyn_fields();
        Task::none()
    }

    /// Ends a grip command mode and engages the grip's stretch again on the same
    /// hot grip.
    fn return_grip_to_stretch(&mut self, i: usize) -> Task<Message> {
        let Some(anchor) = self.tabs[i].grip_anchor else {
            return Task::none();
        };
        let copy = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.grip_mode_command())
            .is_some_and(GripModeCommand::copy);
        self.tabs[i].active_cmd = None;
        self.tabs[i].grip_copy = copy;
        self.tabs[i].grip_base_pending = false;
        self.tabs[i]
            .hot_grips
            .insert((anchor.handle, anchor.grip_id));
        let edit = self.grip_edit_for_hit(
            i,
            anchor.handle,
            anchor.grip_id,
            anchor.is_translate,
            anchor.world,
        );
        self.tabs[i].active_grip = Some(edit);
        self.sync_dyn_fields();
        Task::none()
    }

    /// The objects a grip mode works on, with the ghosts its command previews.
    fn grip_mode_source(
        &self,
        i: usize,
        handles: &[Handle],
        mode: GripCommandMode,
    ) -> GripModeSource {
        let scene = &self.tabs[i].scene;
        let mirror_text = scene.document.header.mirror_text;
        let (wires, text_ghosts) = if mode == GripCommandMode::Mirror {
            scene.mirror_preview_parts(handles)
        } else {
            (scene.wire_models_for(handles), Vec::new())
        };
        GripModeSource {
            handles: handles.to_vec(),
            wires,
            text_ghosts,
            mirror_text,
        }
    }

    fn grip_working_plane(&self, i: usize) -> WorkingPlane {
        if self.tabs[i].editing_model_space() {
            self.tabs[i].ucs_xform().working_plane()
        } else {
            WorkingPlane::default()
        }
    }

    /// A typed word while a grip is hot. A mode name (MO, RO, SC, MI, ST, or the
    /// whole name) sets the mode. A stretch also takes Base point, Copy, Undo and
    /// eXit. A grip command mode takes those from its own command.
    pub(in crate::app) fn grip_session_keyword(&mut self, text: &str) -> Option<Task<Message>> {
        if !self.grip_cycle_available() {
            return None;
        }
        let word = text.trim();
        if word.is_empty() {
            return None;
        }
        // A parameter grip takes only its own keywords (Base point, Undo, eXit):
        // a grip command mode would move the reference by other means.
        let dynamic = self.tabs[self.active_tab]
            .active_grip
            .as_ref()
            .is_some_and(|grip| grip.mode.is_dynamic_parameter());
        let mode_target = if dynamic {
            None
        } else if keyword_names(word, "STRETCH") {
            Some(None)
        } else {
            GripCommandMode::from_keyword(word).map(Some)
        };
        if let Some(target) = mode_target {
            self.command_line.input.clear();
            return Some(self.set_grip_mode(target));
        }
        if self.grip_command_mode().is_some() {
            return None;
        }
        // The stretch options act on a stretch: grips made hot by Shift-click
        // engage it first.
        if self.tabs[self.active_tab].active_grip.is_none() {
            self.engage_hot_grips(self.active_tab);
        }
        let pick = match word.to_ascii_uppercase().as_str() {
            "B" | "BASE" => GripMenuCmd::BasePoint,
            "C" | "COPY" => GripMenuCmd::CopyToggle,
            "U" | "UNDO" => GripMenuCmd::Undo,
            "X" | "EXIT" => GripMenuCmd::Exit,
            _ => return None,
        };
        self.command_line.input.clear();
        Some(self.on_grip_context_pick(pick))
    }

    /// Whether a stretch is engaged on a hot grip, or grips are hot by Shift-click,
    /// with no command running.
    fn grip_stretch_engaged(&self) -> bool {
        let tab = &self.tabs[self.active_tab];
        tab.active_cmd.is_none()
            && self.array_grip.is_none()
            && self.grip_pending.is_none()
            && match tab.active_grip.as_ref() {
                Some(grip) => {
                    grip.mode == GripEditMode::Stretch || grip.mode.is_dynamic_parameter()
                }
                None => !self.hot_grip_targets(self.active_tab).is_empty(),
            }
    }

    /// The prompt of an engaged stretch, shown while the grip is hot.
    pub(in crate::app) fn grip_stretch_prompt(&self) -> Option<String> {
        if !self.grip_stretch_engaged() {
            return None;
        }
        let tab = &self.tabs[self.active_tab];
        if tab.grip_base_pending {
            return Some(crate::t!("Specify base point:").into_owned());
        }
        if tab
            .active_grip
            .as_ref()
            .is_some_and(|grip| grip.mode.is_dynamic_parameter())
        {
            return Some(
                crate::t!("Specify point location or [Base point/Undo/eXit]:").into_owned(),
            );
        }
        let header = if tab.grip_copy {
            "** STRETCH (multiple) **"
        } else {
            "** STRETCH **"
        };
        Some(format!(
            "{header}\n{}",
            crate::t!("Specify stretch point or [Base point/Copy/Undo/eXit]:")
        ))
    }

    /// The options of an engaged stretch, shown as buttons under its prompt.
    pub(in crate::app) fn grip_stretch_options(&self) -> Vec<CmdOption> {
        if !self.grip_stretch_engaged() || self.tabs[self.active_tab].grip_base_pending {
            return Vec::new();
        }
        if self.tabs[self.active_tab]
            .active_grip
            .as_ref()
            .is_some_and(|grip| grip.mode.is_dynamic_parameter())
        {
            return vec![
                CmdOption::new("Base point", "B"),
                CmdOption::new("Undo", "U"),
                CmdOption::new("eXit", "X"),
            ];
        }
        vec![
            CmdOption::new("Base point", "B"),
            CmdOption::new("Copy", "C"),
            CmdOption::new("Undo", "U"),
            CmdOption::new("eXit", "X"),
        ]
    }

    pub(in crate::app) fn begin_grip_copy_history_group(&mut self, i: usize) {
        if !self.undo_group_open(i) {
            self.begin_undo_group(i);
            self.tabs[i].grip_owns_history_group = true;
        }
    }

    pub(in crate::app) fn finish_grip_copy_history_group(&mut self, i: usize) {
        if self.tabs[i].grip_owns_history_group {
            self.end_undo_group(i);
            self.tabs[i].grip_owns_history_group = false;
        }
    }

    /// Keeps a grip command mode consistent after each message. While the mode
    /// runs, its sources stay selected (a copy leaves the copies selected), so
    /// their grips stay hot. Once the mode has ended (completed, cancelled or
    /// exited) and no stretch has taken over, the grip goes cold.
    pub(in crate::app) fn sync_grip_session(&mut self) {
        let i = self.active_tab;
        let engaged = self.tabs[i].active_grip.is_some() || self.grip_command_mode().is_some();
        if !engaged {
            self.finish_grip_copy_history_group(i);
        }
        if self.tabs[i].grip_anchor.is_none() {
            return;
        }
        let mode_handles = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.grip_mode_command())
            .map(|cmd| cmd.source().handles.clone());
        if let Some(handles) = mode_handles {
            let selected = &self.tabs[i].scene.selected;
            if !handles.iter().all(|handle| selected.contains(handle)) {
                self.tabs[i].scene.deselect_all();
                for handle in &handles {
                    self.tabs[i].scene.select_entity(*handle, false);
                }
                self.refresh_selected_grips();
            }
            if let Some(anchor) = self.tabs[i].grip_anchor {
                self.tabs[i]
                    .hot_grips
                    .insert((anchor.handle, anchor.grip_id));
            }
            return;
        }
        if self.tabs[i].active_grip.is_some() {
            return;
        }
        self.tabs[i].grip_anchor = None;
        self.tabs[i].hot_grips.clear();
        self.tabs[i].grip_copy = false;
        self.tabs[i].grip_base_pending = false;
    }
}

/// The grip-menu row that shows a grip command mode.
pub(in crate::app) fn grip_menu_command(mode: GripCommandMode) -> GripMenuCmd {
    match mode {
        GripCommandMode::Move => GripMenuCmd::Move,
        GripCommandMode::Rotate => GripMenuCmd::Rotate,
        GripCommandMode::Scale => GripMenuCmd::Scale,
        GripCommandMode::Mirror => GripMenuCmd::Mirror,
    }
}

/// The grip command mode a grip-menu row starts, if the row is one of the four.
pub(in crate::app) fn grip_menu_mode(pick: GripMenuCmd) -> Option<GripCommandMode> {
    match pick {
        GripMenuCmd::Move => Some(GripCommandMode::Move),
        GripMenuCmd::Rotate => Some(GripCommandMode::Rotate),
        GripMenuCmd::Scale => Some(GripCommandMode::Scale),
        GripMenuCmd::Mirror => Some(GripCommandMode::Mirror),
        _ => None,
    }
}

/// The typed option a grip-menu row feeds to a running grip command mode.
pub(in crate::app) fn grip_menu_option_text(pick: GripMenuCmd) -> Option<&'static str> {
    match pick {
        GripMenuCmd::BasePoint => Some("B"),
        GripMenuCmd::CopyToggle => Some("C"),
        GripMenuCmd::Undo => Some("U"),
        GripMenuCmd::Exit => Some("X"),
        _ => None,
    }
}
