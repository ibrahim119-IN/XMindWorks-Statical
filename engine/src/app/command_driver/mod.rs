//! Command-result driver: routes [`CmdResult`]s from interactive commands into host state.
//!
//! # Router (no wildcard)
//!
//! `apply_cmd_result_inner` is a thin exhaustive `match` over [`CmdResult`]:
//! every variant has an explicit arm and there is intentionally NO wildcard arm,
//! so adding a variant fails to compile until it is routed here.
//!
//! # Handler signature rule (T5)
//!
//! Router arms stay thin: each forwards to a `handle_*` method on `OpenCADStudio`.
//! - Payloads with **3 or fewer fields** are destructured at the router and passed
//!   as individual arguments.
//! - **Wide payloads** (more than 3 fields) are passed whole via
//!   `result @ Variant { .. }` and destructured inside the handler with `let-else`.
//! - **Or-pattern** arms (e.g. `Cancel | CancelForSpaceChange`) pass the enum itself
//!   so the handler can tell the cases apart with `matches!`.
//! - Return type follows the arm's control flow so the router's post-match focus
//!   bookkeeping runs exactly when it used to: `()` when the arm falls through,
//!   `Task<Message>` when every path diverges with `return`, and
//!   `Option<Task<Message>>` (`Some` = return, `None` = fall through) when the arm
//!   mixes both. `Relaunch`/`Dispatch` instead produce the `dispatched` task that
//!   the router assigns.
//!
//! Handler bodies are verbatim 1:1 moves of the original match arms (plus the
//! mechanical `let i = self.active_tab;` prologue).
//!
//! # Adding a variant (T1 exhaustiveness guide)
//!
//! There is intentionally NO wildcard arm in the router, so adding a
//! [`CmdResult`] variant fails to compile until it is routed here. To add one:
//! 1. add an explicit arm in `apply_cmd_result_inner` following the T5 rule;
//! 2. put the `handle_*` body in the owning file below (extend the `impl`
//!    block there — never inline a body in the router);
//! 3. if no file owns the new concern, extend this list and document the new
//!    file here.
//!
//! # Router-only exception (T6)
//!
//! Only the router (`apply_cmd_result` / `apply_cmd_result_inner`), flow and
//! lifecycle arms, group/table arms, mleader arms, and helpers with callers in
//! more than one domain file live in `mod.rs`: `merge_dependencies` (also
//! called from `app::update::dialog`), `restore_pre_cmd_tangent` (called from
//! every domain file), and `entity_at_typed_point` (called from
//! `utilities.rs`). Everything else lives in its domain file.
//!
//! # File ownership map
//!
//! - `utilities.rs` — generic pre-match helpers.
//! - `parameters.rs` — parametric parameters, named-parameter editor rows,
//!   dynamic dimensions, and the constraint-inference entry points
//!   (`apply_continuous_constraints`, `apply_inferred_constraints`) shared by
//!   the `constraint.rs` arms.
//! - `property_match.rs` — MATCHPROP/LAYMATCH arms (special-prop kernels live
//!   in `crate::entities::match_props`).
//! - `entity_commit.rs` — entity/dimension/hatch/block commit arms.
//! - `solid3d.rs` — extrude/thicken/presspull/revolve/sweep/loft/shell/boolean/slice.
//! - `viewport.rs` — MVIEW/layout/plot/zoom/print arms.
//! - `transform.rs` — MOVE/COPY/ALIGN/STRETCH arms.
//! - `clipboard.rs` — COPYCLIP/PASTECLIP/PASTEORIG/PASTEBLOCK arms,
//!   clipboard merge + xdict helpers; re-exports
//!   `remap_ext_subtree_reference` and `copy_to_clipboard_kernel`
//!   for `app::commands::blocks`.
//! - `modify.rs` — LENGTHEN/DIVIDE/MEASURE/PEDIT/JOIN/BREAK/HATCHEDIT arms +
//!   `apply_pedit_result`. (Entity BREAK itself delegates to
//!   `break_cmd::break_entity`; the DIMBREAK free helpers live in `dim_edit`.)
//! - `text_edit.rs` — MTEXT/TEXT edit-session arms (incl. DDEDIT).
//! - `constraint.rs` — parametric/geometric constraint arms (moved LAST:
//!   active development area).
//! - `dim_edit.rs` — DIMBREAK/DIMJOGLINE/DIMSPACE arms + `apply_dimspace`,
//!   `dimension_auto_spacing`, and the dimbreak free helpers
//!   (`DimBreakResult`, `wire_segments`, `segment_intersection_xy`,
//!   `break_object_handle`, `remove/write_dimension_break_data`,
//!   `break_reference`, `apply_dimbreak`).
//! - mleader arms + `apply_mleader_align`/`collect` helpers live in `mod.rs`
//!   (router-only exception).

#[cfg(test)]
use crate::app::test_outcome::{reply_ok, succeeds};
use super::{Message, OpenCADStudio};
use crate::command::{CmdResult, SelectionEntity, StepInput};
use codec::Handle;
use iced::Task;
use crate::modules::draw::groups::GroupChange;

mod utilities;
pub(in crate::app) use utilities::{prompt_entries, SelectWindowPick};
mod parameters;
mod tests;
mod property_match;
mod entity_commit;
mod solid3d;
mod viewport;
mod layout;
mod transform;
mod clipboard;
mod associative_array;
mod modify;
mod text_edit;
mod constraint;
mod dim_edit;

pub(crate) use clipboard::{
    apply_clipboard_image_definitions, copy_to_clipboard_kernel, paste_entities_kernel,
    remap_block_pasted_links, remap_ext_subtree_reference, PasteSpace,
};

impl OpenCADStudio {
    /// Applies one command result, then — when that result ended the active
    /// command — drops the selection. Editing tools (MOVE, COPY, ROTATE, …) and
    /// every other interactive command leave nothing selected once they finish,
    /// so a follow-up edit doesn't silently reuse the previous working set.
    ///
    /// `Relaunch`/`Dispatch` are excepted: they end the front-end command only
    /// to immediately start another and hand it a deliberate selection (the
    /// pick-first selector relaunching MOVE on the picked set works this way).
    /// Pure-selection commands (SELECTALL, QSELECT, …) run without an active
    /// command, so `was_active` is false and their selection is preserved.
    pub(super) fn apply_cmd_result(&mut self, result: CmdResult) -> Task<Message> {
        let i = self.active_tab;
        let mut pending = Some(result);
        loop {
            let Some(current) = pending.take() else {
                return Task::none();
            };
            match current {
                CmdResult::ReturnPoint(pt) => {
                    self.tabs[i].scene.clear_preview_wire();
                    if let Some(mut suspended) = self.take_suspended_command(i) {
                        self.set_accepted_point(i, pt);
                        let next_result = suspended.on_point(pt);
                        self.tabs[i].active_cmd = Some(suspended);
                        pending = Some(next_result);
                    } else {
                        self.clear_suspended_command_chain(i);
                        self.tabs[i].active_cmd = None;
                        self.tabs[i].snap_result = None;
                        self.restore_pre_cmd_tangent();
                        return Task::none();
                    }
                }
                CmdResult::Noted { result, note } => {
                    self.command_line.push_output(&note);
                    pending = Some(*result);
                }
                other => {
                    pending = Some(other);
                    break;
                }
            }
        }
        let Some(result) = pending else {
            return Task::none();
        };
        let settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.sketch_settings());
        if let Some((sketch_type, increment, tolerance)) = settings {
            let tab = &mut self.tabs[self.active_tab];
            let changed = tab.scene.document.header.sketch_type != sketch_type
                || (tab.scene.document.header.sketch_increment - increment).abs() > f64::EPSILON
                || (tab.scene.document.header.sketch_tolerance - tolerance).abs() > f64::EPSILON;
            if changed {
                crate::io::set_sketch_settings(
                    &mut tab.scene.document,
                    sketch_type,
                    increment,
                    tolerance,
                );
                tab.dirty = true;
            }
        }
        // FILLET and CHAMFER keep their sizes in the drawing (FILLETRAD, CHAMFERA to
        // CHAMFERD), so the next one starts from what this one last set.
        let fillet_radius = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.fillet_radius_setting());
        if let Some(radius) = fillet_radius {
            let header = &mut self.tabs[self.active_tab].scene.document.header;
            if header.fillet_radius != radius {
                header.fillet_radius = radius;
                self.tabs[self.active_tab].dirty = true;
            }
        }
        let chamfer_sizes = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.chamfer_sizes_setting());
        if let Some(sizes) = chamfer_sizes {
            let tab = &mut self.tabs[self.active_tab];
            let header = &mut tab.scene.document.header;
            if header.chamfer_distance_a != sizes.distance_a
                || header.chamfer_distance_b != sizes.distance_b
                || header.chamfer_length != sizes.length
                || header.chamfer_angle != sizes.angle
            {
                header.chamfer_distance_a = sizes.distance_a;
                header.chamfer_distance_b = sizes.distance_b;
                header.chamfer_length = sizes.length;
                header.chamfer_angle = sizes.angle;
                tab.dirty = true;
            }
        }
        let mline_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.mline_settings());
        if let Some((scale, justification, style_name, style_handle)) = mline_settings {
            let tab = &mut self.tabs[self.active_tab];
            let header = &mut tab.scene.document.header;
            let style_handle = style_handle.unwrap_or(codec::Handle::NULL);
            let changed = (header.multiline_scale - scale).abs() > f64::EPSILON
                || header.multiline_justification != justification
                || !header.multiline_style.eq_ignore_ascii_case(&style_name)
                || header.current_multiline_style_handle != style_handle;
            if changed {
                header.multiline_scale = scale;
                header.multiline_justification = justification;
                header.multiline_style = style_name;
                header.current_multiline_style_handle = style_handle;
                tab.dirty = true;
            }
        }
        // BEAM keeps its section and kind for the session of the tab, so the next
        // BEAM starts from what this one last set (a strap aside: BeamCommand::begin).
        let beam_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.beam_settings_setting());
        if let Some(settings) = beam_settings {
            self.tabs[self.active_tab].beam_settings = settings;
        }
        // WALL keeps its thickness and state for the session of the tab, the same way.
        let wall_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.wall_settings_setting());
        if let Some(settings) = wall_settings {
            self.tabs[self.active_tab].wall_settings = settings;
        }
        // COLUMN keeps its size, angle and state for the session of the tab, the
        // same way BEAM does.
        let column_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.column_settings_setting());
        if let Some(settings) = column_settings {
            self.tabs[self.active_tab].column_settings = settings;
        }
        // STRFOOTING keeps its sizes for the session of the tab, likewise.
        let footing_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.footing_settings_setting());
        if let Some(settings) = footing_settings {
            self.tabs[self.active_tab].footing_settings = settings;
        }
        // SLAB keeps its type and thickness for the session of the tab, likewise.
        let slab_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.slab_settings_setting());
        if let Some(settings) = slab_settings {
            self.tabs[self.active_tab].slab_settings = settings;
        }
        // HATCH keeps its gap tolerance (HPGAPTOL) and island style in the drawing,
        // so the next HATCH starts from what this one last set.
        let hatch_settings = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatch_settings());
        if let Some((gap, style)) = hatch_settings {
            use crate::modules::draw::draw::hatch::{
                remembered_island_style, set_remembered_island_style,
            };
            let tab = &mut self.tabs[self.active_tab];
            let mut changed = false;
            if tab.scene.document.hatch_gap_tolerance() != gap {
                changed |= tab.scene.document.set_hatch_gap_tolerance(gap);
            }
            if remembered_island_style(&tab.scene.document) != style {
                set_remembered_island_style(&mut tab.scene.document, style);
                changed = true;
            }
            if changed {
                tab.dirty = true;
            }
        }
        // HATCH keeps its draw order, colour, background, layer and transparency
        // in the drawing (HPDRAWORDER, HPCOLOR, HPBACKGROUNDCOLOR, HPLAYER,
        // HPTRANSPARENCY), so the next HATCH starts from what this one last set.
        let hatch_remembered = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatch_remembered());
        if let Some(remembered) = hatch_remembered {
            let tab = &mut self.tabs[self.active_tab];
            if crate::modules::draw::draw::hatch::store_remembered_appearance(
                &mut tab.scene.document,
                &remembered,
            ) {
                tab.dirty = true;
            }
        }
        // The origin HATCH set without storing it stays the current origin of the drawing
        // session, for the next HATCH (not saved). Only a HATCH that is made keeps it: a
        // cancelled HATCH leaves the session origin as it was (AutoCAD: the next HATCH
        // reads 0,0 after a cancelled O S 10,20 N).
        let makes_hatch = matches!(
            &result,
            CmdResult::CommitStyledHatch { .. }
                | CmdResult::CommitHatchWithBoundaries { .. }
                | CmdResult::CommitHatches { .. }
        );
        let session_origin = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .filter(|_| makes_hatch)
            .and_then(|command| command.hatch_session_origin());
        if let Some(origin) = session_origin {
            self.tabs[self.active_tab].hatch_session_origin = Some(origin);
        }
        // Store as default origin: HATCH keeps the origin it stored in HPORIGIN.
        let stored_origin = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatch_origin_to_store());
        if let Some(origin) = stored_origin {
            let tab = &mut self.tabs[self.active_tab];
            if tab.scene.document.hatch_origin() != origin
                && tab.scene.document.set_hatch_origin(origin)
            {
                tab.dirty = true;
            }
        }
        let was_active = self.tabs[self.active_tab].active_cmd.is_some();
        // HATCHEDIT keeps the hatch it edits selected, so the Hatch Editor stays open after its
        // edits and after Enter or Escape ends it.
        let hatchedit_ends = self.tabs[self.active_tab]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.name() == "HATCHEDIT")
            && matches!(&result, CmdResult::Cancel | CmdResult::Finish);
        let preserve_selection = hatchedit_ends
            || matches!(
                &result,
                CmdResult::Relaunch(..)
                    | CmdResult::Dispatch(..)
                    | CmdResult::HatcheditApply { .. }
                    | CmdResult::SolidEdgeBlend { .. }
                    | CmdResult::SolidSubtract { .. }
                    | CmdResult::SolidInterfere { .. }
                    | CmdResult::SliceEntities { .. }
                    | CmdResult::SliceSurfaceEntities { .. }
                    // The source edit selects the copies it opens for editing.
                    | CmdResult::EditArraySource { .. }
            );
        let task = self.apply_cmd_result_inner(result);
        let i = self.active_tab;
        // A transparent zoom that just finished hands control back to the
        // command it interrupted before the "command ended" bookkeeping below.
        self.resume_transparent_parent(i);
        let preview_hidden = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|command| command.preview_hidden_handles().to_vec())
            .unwrap_or_default();
        self.tabs[i]
            .scene
            .set_command_preview_hidden(&preview_hidden);
        if was_active
            && !preserve_selection
            && self.tabs[i].active_cmd.is_none()
            && !self.tabs[i].scene.selected.is_empty()
        {
            // Remember the working set for the "Previous" selection keyword
            // (#426) before dropping it.
            self.tabs[i].scene.prev_selection =
                self.tabs[i].scene.selected.iter().copied().collect();
            self.tabs[i].scene.deselect_all();
            self.refresh_properties();
        }
        // A command just ended (any terminal result) — if it was the draw
        // command an ADDSELECTED launched, revert the template-property override
        // so CLAYER / CECOLOR / … are left unchanged (#239). No-op otherwise.
        if was_active && self.tabs[i].active_cmd.is_none() {
            self.tabs[i].scene.set_hover_highlight(None);
            self.command_line.set_step_options(Vec::new());
            self.restore_add_selected_defaults();
            self.tabs[i].pending_pause_tokens = None;
            self.tabs[i].layer_menu_session = false;
        }
        if self.tabs[i].active_cmd.is_some() && self.tabs[i].pending_pause_tokens.is_some() {
            let drain_task = self.drain_pending_pause_tokens(i);
            Task::batch([task, drain_task])
        } else {
            task
        }
    }

    /// Resolve the cell under `click` on table `handle` (or any table in the drawing
    /// if `handle` is `Handle::NULL`), arm the cell indicator, and launch the cell
    /// editor unless the cell's content is locked. Shared by the double-click shortcut
    /// and the TABLEDIT point pick so both agree on grid coordinates and editor setup.
    pub(crate) fn begin_table_cell_edit(
        &mut self,
        i: usize,
        handle: codec::Handle,
        click: glam::DVec3,
    ) -> crate::modules::annotate::table_cmd::TableCellEditStart {
        use crate::modules::annotate::table_cmd::{table_cell_at, TableCellEditStart};
        let target = if handle != codec::Handle::NULL {
            self.tabs[i]
                .scene
                .document
                .get_entity(handle)
                .and_then(|entity| match entity {
                    codec::EntityType::Table(table) => Some((handle, table.clone())),
                    _ => None,
                })
        } else {
            // Find all tables whose grid contains `click`.
            // Iterating document.entities() visits entities in draw order;
            // taking the last match selects the table on top if they overlap.
            let mut matched = None;
            for entity in self.tabs[i].scene.document.entities() {
                if let codec::EntityType::Table(table) = entity {
                    let h = table.common.handle;
                    let style = table.table_style_handle.and_then(|style_handle| {
                        self.tabs[i]
                            .scene
                            .document
                            .objects
                            .get(&style_handle)
                            .and_then(|object| match object {
                                codec::objects::ObjectType::TableStyle(style) => Some(style),
                                _ => None,
                            })
                    });
                    if table_cell_at(table, style, click).is_some() {
                        matched = Some((h, table.clone()));
                    }
                }
            }
            matched
        };
        let Some((handle, table)) = target else {
            return TableCellEditStart::NoCell;
        };
        let style = table.table_style_handle.and_then(|style_handle| {
            self.tabs[i]
                .scene
                .document
                .objects
                .get(&style_handle)
                .and_then(|object| match object {
                    codec::objects::ObjectType::TableStyle(style) => Some(style),
                    _ => None,
                })
        });
        let Some(hit) = table_cell_at(&table, style, click) else {
            return TableCellEditStart::NoCell;
        };
        // Arm the Properties cell indicator whether or not the cell turns
        // out to be editable (matches the double-click behavior).
        let index = hit.index(&table);
        self.tabs[i].properties.prop_vertex = index;
        self.tabs[i].properties.prop_vertex_indicator_active = true;
        crate::entities::table::set_prop_current_cell(index);
        self.refresh_properties();
        if hit.locked {
            return TableCellEditStart::LockedCell;
        }
        if self.main_window.is_some() && !self.non_interactive_input {
            if self.open_table_cell_inline(handle, hit.row, hit.column) {
                self.tabs[i].active_cmd = None;
                return TableCellEditStart::Started;
            }
            return TableCellEditStart::LockedCell;
        }
        let command = crate::modules::annotate::table_cmd::TableCellEditCommand::new(
            handle, &table, hit.row, hit.column,
        );
        self.command_line
            .push_info(&crate::command::CadCommand::prompt(&command));
        self.tabs[i].active_cmd = Some(Box::new(command));
        TableCellEditStart::Started
    }

    /// Reports a refused command-line value and shows the prompt again.
    fn reprompt_active_command(&mut self, i: usize, message: &str) {
        self.command_line.push_error(message);
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|command| command.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    /// Bring back the command a transparent zoom parked, once the zoom is
    /// over (no command active any more). No-op otherwise.
    pub(in crate::app) fn resume_transparent_parent(&mut self, i: usize) {
        if !self.tabs[i].transparent_resume {
            return;
        }
        if self.tabs[i].active_cmd.is_some() {
            // The transparent prompt is still up (or the parent was already
            // restored by a Cancel).
            if self.tabs[i].suspended_cmd.is_none() {
                self.tabs[i].transparent_resume = false;
            }
            return;
        }
        self.tabs[i].transparent_resume = false;
        let Some(parent) = self.take_suspended_command(i) else {
            return;
        };
        self.tabs[i].active_cmd = Some(parent);
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
        let opts = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.options())
            .unwrap_or_default();
        self.command_line.set_step_options(opts);
        self.refresh_active_cmd_preview(i);
    }

    /// Park the active command as the immediate suspended parent, preserving
    /// any older parents below it.
    pub(in crate::app) fn suspend_active_command(&mut self, i: usize) {
        let Some(command) = self.tabs[i].active_cmd.take() else {
            return;
        };
        if let Some(previous) = self.tabs[i].suspended_cmd.replace(command) {
            let transparent = self.tabs[i].suspended_cmd_transparent;
            self.tabs[i].suspended_cmd_stack.push((previous, transparent));
        }
        self.tabs[i].suspended_cmd_transparent = self.tabs[i].transparent_resume;
        self.tabs[i].transparent_resume = false;
    }

    /// Restore the immediate suspended parent and expose its parent as the new
    /// top. The optional field remains the single-command fast path.
    pub(in crate::app) fn take_suspended_command(
        &mut self,
        i: usize,
    ) -> Option<Box<dyn crate::command::CadCommand>> {
        let tab = &mut self.tabs[i];
        let Some(command) = tab.suspended_cmd.take() else {
            tab.transparent_resume = false;
            return None;
        };
        tab.transparent_resume = tab.suspended_cmd_transparent;
        if let Some((parent, transparent)) = tab.suspended_cmd_stack.pop() {
            tab.suspended_cmd = Some(parent);
            tab.suspended_cmd_transparent = transparent;
        } else {
            tab.suspended_cmd_transparent = false;
        }
        Some(command)
    }

    /// Drop every parked command at a command replacement, file/space reset,
    /// or terminal cancellation boundary.
    pub(in crate::app) fn clear_suspended_command_chain(&mut self, i: usize) -> bool {
        let tab = &mut self.tabs[i];
        let had_suspended = tab.suspended_cmd.is_some() || !tab.suspended_cmd_stack.is_empty();
        tab.suspended_cmd = None;
        tab.suspended_cmd_stack.clear();
        tab.suspended_cmd_transparent = false;
        tab.transparent_resume = false;
        had_suspended
    }

    pub(in crate::app) fn start_mtp_modifier(&mut self, i: usize) {
        self.suspend_active_command(i);
        self.tabs[i].scene.clear_preview_wire();
        let cmd = crate::command::Mid2PointCommand::new();
        let prompt = crate::command::CadCommand::prompt(&cmd);
        self.tabs[i].active_cmd = Some(Box::new(cmd));
        self.command_line.push_info(&prompt);
        self.command_line.set_step_options(Vec::new());
        self.refresh_active_cmd_preview(i);
    }

    /// Start FROM or a coordinate filter (`.X`, `.XY`, …) from a token typed at
    /// a point prompt. The active command is parked as the suspended parent, as
    /// MTP is. Returns false when the token is not a helper or the prompt takes
    /// no points, so the caller reads the token as it always has.
    pub(in crate::app) fn start_point_helper_token(&mut self, i: usize, token: &str) -> bool {
        let word = token.trim().trim_start_matches('_');
        let Some(active) = self.tabs[i].active_cmd.as_ref() else {
            return false;
        };
        let point_step =
            !active.input_kind().wants_text() || active.point_step_accepts_keywords();
        if !point_step || active.needs_entity_pick() {
            return false;
        }
        let resume = self.last_point;
        let mark = self.accepted_snaps.len();
        let helper: Box<dyn crate::command::CadCommand> = if word.eq_ignore_ascii_case("FROM") {
            Box::new(crate::command::FromCommand::new(resume, mark))
        } else if word.eq_ignore_ascii_case("TT") || word.eq_ignore_ascii_case("TK") {
            Box::new(crate::command::TempTrackCommand::new(resume, mark))
        } else if let Some(axes) = crate::command::point_filter_axes(word) {
            Box::new(crate::command::PointFilterCommand::new(axes, resume, mark))
        } else {
            return false;
        };
        self.suspend_active_command(i);
        self.tabs[i].scene.clear_preview_wire();
        let prompt = helper.prompt();
        self.tabs[i].active_cmd = Some(helper);
        self.push_ucs_to_cmd(i);
        self.sync_dyn_fields();
        self.command_line.push_info(&prompt);
        self.command_line.set_step_options(Vec::new());
        self.refresh_active_cmd_preview(i);
        true
    }

    /// Give the suspended parent the point a point helper completed, as one
    /// checked point carrying the source of the input that completed it. A
    /// refused point leaves the helper active so the entry can be corrected.
    pub(in crate::app) fn complete_point_helper(
        &mut self,
        i: usize,
        world: glam::DVec3,
        source: crate::app::helpers::PointSource,
    ) -> Task<Message> {
        let Some(helper) = self.tabs[i].active_cmd.as_ref().and_then(|c| c.point_helper()) else {
            return Task::none();
        };
        let checked = match self.point_context(i).check_world(world, source) {
            Ok(point) => point,
            Err(error) => return self.reject_point_input(error),
        };
        if !self.command_point_allowed(i, world, source) {
            return Task::none();
        }
        let Some(parent) = self.take_suspended_command(i) else {
            return Task::none();
        };
        if helper.temporary_track {
            // A temporary tracking point gives the parent no point. It is the
            // reference the parent's next point aligns to, until that point is
            // accepted, and the parent resumes at its own prompt.
            self.accepted_snaps.truncate(helper.snap_mark);
            self.last_point = helper.resume_last_point;
            self.snapper.set_temporary_track(world);
            self.tabs[i].active_cmd = Some(parent);
            self.tabs[i].scene.clear_preview_wire();
            if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
                self.command_line.push_info(&prompt);
            }
            self.refresh_active_cmd_preview(i);
            return Task::none();
        }
        // The helper's own points (FROM's base, a filter's first point) are not
        // the parent's: drop them before the parent records its point.
        self.accepted_snaps.truncate(helper.snap_mark);
        self.tabs[i].active_cmd = Some(parent);
        self.tabs[i].scene.clear_preview_wire();
        let (task, _) = self.feed_command_consumed_point(
            crate::command::StepInput::Point(world),
            Some(checked),
        );
        self.refresh_active_cmd_preview(i);
        task
    }

    /// A cancelled point helper leaves its parent where it was: the parent's
    /// last point returns and the helper's accepted points are dropped.
    fn restore_after_point_helper(&mut self, helper: crate::command::PointHelperState) {
        self.last_point = helper.resume_last_point;
        self.accepted_snaps.truncate(helper.snap_mark);
    }

    /// Apply a command replacement without deleting a one-to-one entity edit.
    /// Splits and entity-type conversions still allocate replacement identities.
    fn replace_command_entity(
        &mut self,
        tab: usize,
        handle: Handle,
        mut entities: Vec<codec::EntityType>,
    ) -> Vec<Handle> {
        let same_type = entities.len() == 1
            && self.tabs[tab]
                .scene
                .document
                .get_entity(handle)
                .is_some_and(|original| {
                    std::mem::discriminant(original) == std::mem::discriminant(&entities[0])
                });
        let handles = if same_type {
            let mut entity = entities.pop().expect("one replacement");
            entity.common_mut().handle = handle;
            // Scene::update_entity also retains the live owning block and
            // refreshes dependent render caches without erase notifications.
            if self.tabs[tab].scene.update_entity(entity) {
                vec![handle]
            } else {
                Vec::new()
            }
        } else {
            let owner = self.tabs[tab]
                .scene
                .document
                .get_entity(handle)
                .map(|entity| entity.common().owner_handle);
            let pieces: Vec<Handle> = entities
                .into_iter()
                .map(|mut entity| {
                    entity.common_mut().handle = Handle::NULL;
                    if let Some(owner) = owner {
                        entity.common_mut().owner_handle = owner;
                    }
                    self.tabs[tab].scene.add_entity(entity)
                })
                .collect();
            // Hand the hatch associations over before the original goes.
            self.tabs[tab].scene.split_hatch_source(handle, &pieces);
            self.tabs[tab].scene.erase_entities(&[handle]);
            pieces
        };
        for &updated in &handles {
            if matches!(
                self.tabs[tab].scene.document.get_entity(updated),
                Some(codec::EntityType::Dimension(_))
            ) {
                self.tabs[tab].scene.invalidate_dim_block_recorded(updated);
            }
        }
        handles
    }


    fn apply_cmd_result_inner(&mut self, result: CmdResult) -> Task<Message> {
        let i = self.active_tab;
        if let Some(bind) = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.nested_copy_bind_setting())
        {
            if self.ncopy_bind != bind {
                self.ncopy_bind = bind;
                self.persist_settings_if_changed();
            }
        }
        let preserve_commit_style = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.preserve_commit_style());
        let preserve_commit_layer = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.preserve_commit_layer());
        // Task produced by a command the arm dispatches; it must reach the
        // runtime or messages such as a chosen render mode are dropped.
        let mut dispatched = Task::none();
        match result {
            CmdResult::OpenAutoConstrainSettings => {
                self.handle_open_auto_constrain_settings();
            }
            CmdResult::NeedPoint => {
                if let Some(task) = self.handle_need_point() {
                    return task;
                }
            }
            CmdResult::Preview(wire) => {
                self.handle_preview(wire);
            }
            CmdResult::InterimWire(wire) => {
                self.handle_interim_wire(wire);
            }
            CmdResult::CommitEntity(entity) => {
                if let Some(task) =
                    self.handle_commit_entity(entity, preserve_commit_style, preserve_commit_layer)
                {
                    return task;
                }
            }
            CmdResult::CommitEntities(entities) => {
                if let Some(task) = self.handle_commit_entities(
                    entities,
                    preserve_commit_style,
                    preserve_commit_layer,
                ) {
                    return task;
                }
            }
            CmdResult::CommitEntitiesAndExit(entities) => {
                self.handle_commit_entities_and_exit(
                    entities,
                    preserve_commit_style,
                    preserve_commit_layer,
                );
            }
            CmdResult::CommitStructural(commits) => {
                let _ = self.commit_structural(commits, &[]);
            }
            CmdResult::CommitStructuralReplacing(commits, erase) => {
                let _ = self.commit_structural(commits, &erase);
            }
            CmdResult::MviewCreate {
                viewport,
                preserve_view,
            } => {
                self.handle_mview_create(viewport, preserve_view);
            }
            CmdResult::MviewCreateClipped {
                boundary,
                boundary_handle,
                target,
            } => {
                if !target.is_null() {
                    self.handle_vpclip(target, boundary, boundary_handle);
                } else if let Some(task) = self.handle_mview_create_clipped(boundary, boundary_handle) {
                    return task;
                }
            }
            CmdResult::WipeoutFromPolyline {
                handle,
                erase_source,
            } => {
                if let Some(task) = self.handle_wipeout_from_polyline(handle, erase_source) {
                    return task;
                }
            }
            CmdResult::MviewSwitchLayout(layout) => return self.handle_mview_switch_layout(layout),
            CmdResult::LayoutOp(op) => return self.handle_layout_op(op),
            CmdResult::MviewViewports { handles, change } => {
                self.handle_mview_viewports(handles, change);
            }
            CmdResult::MviewCreateArrangement(viewports) => {
                self.handle_mview_arrangement(viewports);
            }
            CmdResult::MviewCancelToLayout(layout) => {
                return self.handle_mview_cancel_to_layout(layout)
            }
            CmdResult::TransformSelected(handles, transform) => {
                if let Some(task) = self.handle_transform_selected(handles, transform) {
                    return task;
                }
            }
            CmdResult::CopySelected(handles, transform) => {
                if let Some(task) = self.handle_copy_selected(handles, transform) {
                    return task;
                }
            }
            CmdResult::CommitAndExit(entity) => {
                if let Some(task) = self.handle_commit_and_exit(entity, preserve_commit_layer) {
                    return task;
                }
            }
            result @ CmdResult::CommitDimension { .. } => {
                if let Some(task) = self.handle_commit_dimension(result) {
                    return task;
                }
            }
            CmdResult::CommitDimensionsAndExit(dimensions) => {
                self.handle_commit_dimensions_and_exit(dimensions);
            }
            CmdResult::SetQuickDimensionSnapPriority(priority) => {
                self.handle_set_quick_dimension_snap_priority(priority);
            }
            CmdResult::AlignMLeaders { handles, from, to } => {
                self.handle_align_mleaders(handles, from, to);
            }
            CmdResult::CollectMLeaders { handles, point } => {
                self.handle_collect_mleaders(handles, point);
            }
            result @ CmdResult::CommitSolid { .. } => {
                self.handle_commit_solid(result);
            }
            CmdResult::CommitAndEditText(entity) => {
                if let Some(task) = self.handle_commit_and_edit_text(entity) {
                    return task;
                }
            }
            CmdResult::CommitManyAndEditText {
                entities,
                edit_index,
                open_editor,
            } => {
                if let Some(task) =
                    self.handle_commit_many_and_edit_text(entities, edit_index, open_editor)
                {
                    return task;
                }
            }
            CmdResult::CreateBlock {
                handles,
                name,
                base,
            } => {
                if let Some(task) = self.handle_create_block(handles, name, base) {
                    return task;
                }
            }
            CmdResult::CreateBlockWithOptions { options } => {
                if let Some(task) = self.handle_create_block_with_options(options) {
                    return task;
                }
            }
            CmdResult::CommitHatch(hatch) => {
                self.handle_commit_hatch(hatch);
            }
            CmdResult::CommitStyledHatch { hatch, style } => {
                self.handle_commit_styled_hatch(hatch, style);
            }
            CmdResult::CommitHatchWithBoundaries {
                hatch,
                boundaries,
                style,
            } => {
                self.handle_commit_hatch_with_boundaries(hatch, boundaries, style);
            }
            CmdResult::CommitHatches { hatches, style } => {
                self.handle_commit_hatches(hatches, style);
            }
            CmdResult::HatchInherit(handle) => {
                let source = crate::modules::draw::draw::hatch::inherit_source_of(
                    &self.tabs[i].scene,
                    handle,
                );
                let next = self.tabs[i]
                    .active_cmd
                    .as_mut()
                    .map(|command| command.inherit_hatch(source));
                if let Some(next) = next {
                    return self.apply_cmd_result(next);
                }
            }
            CmdResult::BatchCopy(handles, transforms) => {
                if let Some(task) = self.handle_batch_copy(handles, transforms) {
                    return task;
                }
            }
            CmdResult::CreateAssociativeArray {
                command,
                sources,
                layout,
            } => {
                if let Some(task) = self.handle_create_associative_array(command, sources, layout) {
                    return task;
                }
            }
            CmdResult::RegenerateAssociativeArray {
                command,
                insert,
                layout,
            } => {
                self.handle_regenerate_associative_array(command, insert, layout);
            }
            CmdResult::DissociateAssociativeArray { command, insert } => {
                self.handle_dissociate_associative_array(command, insert);
            }
            CmdResult::ReplaceArrayItems {
                command,
                insert,
                objects,
                base,
                targets,
            } => {
                self.handle_replace_array_items(command, insert, objects, base, targets);
            }
            CmdResult::ResetArrayItems { command, insert } => {
                self.handle_reset_array_items(command, insert);
            }
            CmdResult::EditArraySource {
                insert,
                location,
                group,
            } => {
                self.handle_edit_array_source(insert, location, group);
            }
            CmdResult::EditAssociativeArray(handle) => {
                self.handle_edit_associative_array(handle);
            }
            CmdResult::ReplaceMany(replacements, additions) => {
                if let Some(task) = self.handle_replace_many(replacements, additions) {
                    return task;
                }
            }
            CmdResult::Noted { result, note } => {
                self.command_line.push_output(&note);
                return self.apply_cmd_result(*result);
            }
            CmdResult::ReplaceManyContinue(replacements) => {
                if let Some(task) = self.handle_replace_many_continue(replacements) {
                    return task;
                }
            }
            CmdResult::XClip { inserts, action } => {
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.apply_xclip(i, inserts, action);
            }
            CmdResult::OpenPdfImportSettings => self.open_pdf_import_settings(),
            CmdResult::PdfImportFile(import) => {
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.run_pdf_import(
                    i,
                    crate::app::commands::pdf_import::PdfImportSource::File(import),
                );
            }
            CmdResult::AttachPointCloud { placement, message } => {
                let label = self.history_label_from_active_cmd(i, "POINTCLOUDATTACH");
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.command_line.push_output(&message);
                dispatched = self.attach_point_cloud(i, label, placement);
                self.restore_pre_cmd_tangent();
            }
            CmdResult::AttachPdfPages { kind, path, pages, relative_later } => {
                let label = self.history_label_from_active_cmd(i, "PDFATTACH");
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.attach_pdf_pages(i, label, kind, &path, pages, relative_later);
                self.restore_pre_cmd_tangent();
            }
            CmdResult::PdfImport(request) => {
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.run_pdf_import(
                    i,
                    crate::app::commands::pdf_import::PdfImportSource::Underlay(request),
                );
            }
            CmdResult::UpdateEntityAndFinish { handle, entity } => {
                if let Some(task) = self.handle_update_entity_and_finish(handle, entity) {
                    return task;
                }
            }
            result @ CmdResult::AddParametricConstraint { .. } => {
                if let Some(task) = self.handle_add_parametric_constraint(result) {
                    return task;
                }
            }
            result @ CmdResult::AddEqualConstraint { .. } => {
                if let Some(task) = self.handle_add_equal_constraint(result) {
                    return task;
                }
            }
            CmdResult::CheckConstraintPoint(pick) => {
                return self.handle_check_constraint_point(pick)
            }
            result @ CmdResult::AddDimensionalConstraint { .. } => {
                if let Some(task) = self.handle_add_dimensional_constraint(result) {
                    return task;
                }
            }
            CmdResult::CancelWithMessage(message) => {
                return self.handle_cancel_with_message(message)
            }
            result @ CmdResult::AddRadialConstraint { .. } => {
                if let Some(task) = self.handle_add_radial_constraint(result) {
                    return task;
                }
            }
            result @ CmdResult::AddAngularConstraint { .. } => {
                if let Some(task) = self.handle_add_angular_constraint(result) {
                    return task;
                }
            }
            result @ CmdResult::MakeParallel { .. } => return self.handle_make_parallel(result),
            CmdResult::AddFixedConstraint(pick) => return self.handle_add_fixed_constraint(pick),
            CmdResult::CheckHorizontalPoint { kind, pick } => {
                return self.handle_check_horizontal_point(kind, pick)
            }
            result @ CmdResult::AddHorizontalConstraint { .. } => {
                if let Some(task) = self.handle_add_horizontal_constraint(result) {
                    return task;
                }
            }
            CmdResult::AddSymmetricConstraint {
                selection,
                axis,
                label,
            } => {
                if let Some(task) = self.handle_add_symmetric_constraint(selection, axis, label) {
                    return task;
                }
            }
            result @ CmdResult::AddPerpendicularConstraint { .. } => {
                if let Some(task) = self.handle_add_perpendicular_constraint(result) {
                    return task;
                }
            }
            CmdResult::AddTangentConstraint {
                first,
                second,
                label,
            } => {
                if let Some(task) = self.handle_add_tangent_constraint(first, second, label) {
                    return task;
                }
            }
            CmdResult::AddConcentricConstraint {
                first,
                second,
                label,
            } => {
                if let Some(task) = self.handle_add_concentric_constraint(first, second, label) {
                    return task;
                }
            }
            result @ CmdResult::AddCoincidentConstraint { .. } => {
                if let Some(task) = self.handle_add_coincident_constraint(result) {
                    return task;
                }
            }
            CmdResult::AddAutoCoincidentConstraints { handles } => {
                self.handle_add_auto_coincident_constraints(handles);
            }
            result @ CmdResult::AddPointOnEntityConstraint { .. } => {
                if let Some(task) = self.handle_add_point_on_entity_constraint(result) {
                    return task;
                }
            }
            CmdResult::AddEqualDistanceConstraint { points, label } => {
                if let Some(task) = self.handle_add_equal_distance_constraint(points, label) {
                    return task;
                }
            }
            CmdResult::ReassociateCenterMark {
                target,
                source,
                point,
            } => {
                if let Some(task) = self.handle_reassociate_center_mark(target, source, point) {
                    return task;
                }
            }
            CmdResult::EditDimensionBreak {
                dimensions,
                operation,
            } => {
                self.handle_edit_dimension_break(dimensions, operation);
            }
            CmdResult::EditDimensionAssociation(edit) => {
                self.handle_edit_dimension_association(edit);
            }
            CmdResult::UndoLastStep => {
                // Undo ends the running command, as it does for any command. DIM's Undo
                // keeps DIM running at its prompt, so the command is kept across it.
                let i = self.active_tab;
                let saved = self.tabs[i].active_cmd.take();
                self.undo_steps(1);
                self.tabs[i].active_cmd = saved;
            }
            CmdResult::SetDimensionLayer(name) => {
                self.handle_set_dimension_layer(name);
            }
            CmdResult::ArrangeDimensions {
                base,
                others,
                spacing,
            } => {
                self.handle_arrange_dimensions(base, others, spacing);
            }
            CmdResult::EditDimensionJog { dimension, point } => {
                self.handle_edit_dimension_jog(dimension, point);
            }
            CmdResult::SpaceDimensions {
                base,
                others,
                spacing,
            } => {
                self.handle_space_dimensions(base, others, spacing);
            }
            CmdResult::ReplaceEntity(handle, new_entities) => {
                if let Some(task) = self.handle_replace_entity(handle, new_entities) {
                    return task;
                }
            }
            CmdResult::CommitExplodedInsert { insert, keep_going } => {
                let i = self.active_tab;
                if let codec::EntityType::Insert(ins) = &insert {
                    let name = ins.block_name.clone();
                    self.record_block_insert(&name);
                }
                let pieces = crate::modules::draw::modify::explode::explode_entity(
                    &insert,
                    &self.tabs[i].scene.document,
                );
                if keep_going {
                    if let Some(task) = self.handle_commit_entities(
                        pieces,
                        preserve_commit_style,
                        preserve_commit_layer,
                    ) {
                        return task;
                    }
                } else {
                    self.handle_commit_entities_and_exit(
                        pieces,
                        preserve_commit_style,
                        preserve_commit_layer,
                    );
                }
            }
            CmdResult::AttreqNeeded { block_name } => {
                if let Some(task) = self.handle_attreq_needed(block_name) {
                    return task;
                }
            }
            CmdResult::CommitLiveEntity(entity) => {
                self.handle_commit_live_entity(entity);
            }
            CmdResult::UpdateLiveEntity {
                handle,
                entity,
                finish,
            } => {
                self.handle_update_live_entity(handle, entity, finish);
            }
            CmdResult::FinalizeLiveEntity(handle) => {
                self.handle_finalize_live_entity(handle);
            }
            CmdResult::RemoveLiveEntity(handle) => {
                self.handle_remove_live_entity(handle);
            }
            cancel @ (CmdResult::Cancel | CmdResult::CancelForSpaceChange | CmdResult::Finish) => {
                self.handle_cancel(cancel);
            }
            CmdResult::SelectByPath {
                path,
                closed,
                crossing,
            } => return self.handle_select_by_path(path, closed, crossing),
            CmdResult::Relaunch(cmd, handles) => {
                dispatched = self.handle_relaunch(cmd, handles);
            }
            CmdResult::Dispatch(cmd) => {
                dispatched = self.handle_dispatch(cmd);
            }
            CmdResult::EditTableCell { handle, point } => {
                if let Some(task) = self.handle_edit_table_cell(handle, point) {
                    return task;
                }
            }
            CmdResult::MatchLayerName { handles, layer } => {
                let i = self.active_tab;
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.match_objects_to_layer(i, handles, layer);
            }
            CmdResult::IsolateLayers { handles, lock } => {
                let i = self.active_tab;
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.isolate_object_layers(i, handles, lock);
            }
            CmdResult::FreezeObjectLayers { handles, viewport } => {
                let i = self.active_tab;
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.freeze_object_layers(i, handles, viewport);
            }
            CmdResult::TurnOffLayers { names, layer_command } => {
                let i = self.active_tab;
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.apply_layer_off(i, &names, layer_command);
                if layer_command && self.tabs[i].layer_menu_session {
                    self.start_layer_option_menu(i);
                }
            }
            CmdResult::SetMatchPropertySettings(opts) => {
                self.handle_match_property_settings(opts);
            }
            CmdResult::MatchProperties { dest, src } => {
                if let Some(task) = self.handle_match_properties(dest, src) {
                    return task;
                }
            }
            CmdResult::PasteClipboard { base_pt } => {
                self.handle_paste_clipboard(base_pt);
            }
            CmdResult::GroupChange(change) => {
                if let Some(task) = self.handle_group_change(change) {
                    return task;
                }
            }
            CmdResult::ListGroups { pattern, ends } => {
                self.handle_list_groups(pattern, ends);
            }
            CmdResult::RefuseEntry(msg) => {
                self.handle_refuse_entry(msg);
            }
            CmdResult::DeleteGroups { handles } => {
                if let Some(task) = self.handle_delete_groups(handles) {
                    return task;
                }
            }
            CmdResult::VpLayerUpdate {
                vp_handle,
                freeze,
                thaw,
            } => {
                self.handle_vp_layer_update(vp_handle, freeze, thaw);
            }
            CmdResult::VpLayerEdit {
                target,
                edit,
                layers,
                layer_objects,
            } => {
                self.handle_vp_layer_edit(target, edit, layers, layer_objects);
            }
            CmdResult::ShowPrompt => {
                let i = self.active_tab;
                self.show_active_prompt(i);
            }

            CmdResult::ZoomToWindow { p1, p2 } => {
                self.handle_zoom_to_window(p1, p2);
            }
            CmdResult::ZoomCentered { center, height } => {
                self.handle_zoom_centered(center, height);
            }
            CmdResult::Measurement(msg) => {
                self.handle_measurement(msg);
            }
            CmdResult::ReportMeasurement(msg) => {
                self.handle_report_measurement(msg);
            }
            CmdResult::ReportError(msg) => {
                self.handle_report_error(msg);
            }
            CmdResult::ReportMeasurementAndDeselect(msg) => {
                self.handle_report_measurement_and_deselect(msg);
            }
            CmdResult::DeselectAndContinue => {
                self.handle_deselect_and_continue();
            }
            CmdResult::LengthenEntity { handle, pick_pt, mode } => {
                if let Some(task) = self.handle_lengthen_entity(handle, pick_pt, mode) {
                    return task;
                }
            }
            CmdResult::DivideEntity { handle, n, marker } => {
                self.handle_divide_entity(handle, n, marker);
            }
            result @ CmdResult::MeasureEntity { .. } => {
                self.handle_measure_entity(result);
            }
            CmdResult::PeditOp { handle, op } => return self.handle_pedit_op(handle, op),
            CmdResult::JoinToSource { source, handles } => {
                if let Some(task) = self.handle_join_to_source(source, handles) {
                    return task;
                }
            }
            CmdResult::JoinEntities(handles) => {
                if let Some(task) = self.handle_join_entities(handles) {
                    return task;
                }
            }
            CmdResult::BreakEntity { handle, p1, p2 } => {
                if let Some(task) = self.handle_break_entity(handle, p1, p2) {
                    return task;
                }
            }
            CmdResult::SetPlotWindow { p1, p2 } => {
                self.handle_set_plot_window(p1, p2);
            }
            CmdResult::QuickPrint(handles) => return self.handle_quick_print(handles),
            CmdResult::StretchWindow { handles, windows, selection_before } => {
                self.handle_stretch_window(handles, windows, selection_before);
            }
            CmdResult::StretchEntities { handles, windows, delta, selection_before } => {
                if let Some(task) =
                    self.handle_stretch_entities_with_selection(handles, windows, delta, selection_before)
                {
                    return task;
                }
            }
            // ── EXTRUDE ────────────────────────────────────────────────────
            result @ CmdResult::ExtrudeEntities { .. } => {
                if let Some(task) = self.handle_extrude_entities(result) {
                    return task;
                }
            }

            CmdResult::ThickenEntities { handles, distance } => {
                if let Some(task) = self.handle_thicken_entities(handles, distance) {
                    return task;
                }
            }

            result @ CmdResult::PresspullPick { .. } => {
                self.handle_presspull_pick(result);
            }
            CmdResult::PresspullApply { targets, distance, color: _ } => {
                self.handle_presspull_apply(targets, distance);
            }

            // ── REVOLVE ────────────────────────────────────────────────────
            result @ CmdResult::RevolveEntities { .. } => {
                if let Some(task) = self.handle_revolve_entities(result) {
                    return task;
                }
            }
            // ── SWEEP ─────────────────────────────────────────────────────
            result @ CmdResult::SweepEntities { .. } => {
                self.handle_sweep_entities(result);
            }

            // ── LOFT ──────────────────────────────────────────────────────
            result @ CmdResult::LoftEntities { .. } => {
                if let Some(task) = self.handle_loft_entities(result) {
                    return task;
                }
            }

            result @ CmdResult::SolidEdgeBlend { .. } => return self.handle_solid_edge_blend(result),

            CmdResult::SolidShell { handle, actions, distance } => return self.handle_solid_shell(handle, actions, distance),

            CmdResult::SolidSubtract { bases, cutters, convert_meshes } => return self.handle_solid_subtract(bases, cutters, convert_meshes),

            CmdResult::SolidInterfere { first, second } => {
                let i = self.active_tab;
                let task = self.solid_interfere_sets(&first, &second);
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.restore_pre_cmd_tangent();
                return task;
            }

            CmdResult::SliceEntities { targets, plane, keep_point } => return self.handle_slice_entities(targets, plane, keep_point),

            CmdResult::SliceSurfaceEntities { targets, cutter, keep_point } => return self.handle_slice_surface_entities(targets, cutter, keep_point),

            result @ CmdResult::HatcheditApply { .. } => {
                if let Some(task) = self.handle_hatchedit_apply(result) {
                    return task;
                }
            }
            result @ CmdResult::OpenMTextEditor { .. } => {
                self.handle_open_mtext_editor(result);
            }
            CmdResult::SuspendForMTextInput {
                pos,
                initial,
                height,
            } => {
                self.handle_suspend_for_mtext_input(pos, initial, height);
            }
            result @ CmdResult::OpenTextEditor { .. } => {
                self.handle_open_text_editor(result);
            }
            CmdResult::SuspendForTextInput { pos, entity } => {
                self.handle_suspend_for_text_input(pos, entity);
            }
            CmdResult::EditTextEntity { handle } => return self.handle_edit_text_entity(handle),
            CmdResult::SuspendForTextEdit { handle } => {
                return self.handle_suspend_for_text_edit(handle)
            }
            CmdResult::UndoDocument => {
                self.handle_undo_document();
            }
            CmdResult::SetTexteditMode(val) => {
                self.handle_set_textedit_mode(val);
            }
            CmdResult::EditDimensions { handles, operation } => {
                self.handle_edit_dimensions(handles, operation);
            }
            CmdResult::DdeditEntity { handle, new_text } => {
                if let Some(task) = self.handle_ddedit_entity(handle, new_text) {
                    return task;
                }
            }
            CmdResult::ReturnPoint(_) => {
                self.handle_return_point();
            }
            // Reached from a pointer pick. Typed and DYN completions are taken
            // in `feed_command_consumed_point` with the source of their input.
            CmdResult::ReturnCheckedPoint(world) => {
                dispatched = self.complete_point_helper(
                    i,
                    world,
                    crate::app::helpers::PointSource::Pointer,
                );
            }
        }
        // When no command is running the ribbon tool button still has to
        // visually deactivate. Keyboard focus is assigned below to whichever
        // editor currently owns typed input.
        if self.tabs[i].active_cmd.is_none() {
            self.ribbon.deactivate_tool();
        }
        // The rich text canvas owns keyboard editing itself. Leaving the
        // hidden command input focused would make it consume Left/Right before
        // the editor can handle them.
        let focus = if self.mtext_editor.is_some() {
            self.unfocus_widgets()
        } else if self.text_inline.is_some() {
            // The in-place TEXT editor needs keyboard focus on its own field.
            iced::widget::operation::focus(iced::widget::Id::new(super::view::TEXT_INLINE_ID))
        } else {
            self.focus_cmd_input()
        };
        Task::batch([dispatched, focus])
    }

    // --- C2a handlers: flow / lifecycle (thin-router targets, bodies moved verbatim) ---

    pub(in crate::app) fn handle_need_point(&mut self) -> Option<Task<Message>> {
        let i = self.active_tab;
        // ATTEDIT finished its entity pick: hand the chosen block off to
        // the attribute editor dialog and end the command (open_attribute
        // _editor reports "no attributes" / "select a block" as needed).
        let attedit_pick = self.tabs[i].active_cmd.as_ref().and_then(|c| {
            c.attedit_pending_handle()
                .map(|handle| (handle, c.name() == "EATTEDIT"))
        });
        if let Some((ins_handle, enhanced)) = attedit_pick {
            self.tabs[i].active_cmd = None;
            self.command_line.set_step_options(Vec::new());
            self.open_attribute_editor(ins_handle, !enhanced);
            return Some(Task::none());
        }
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
        let opts = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|c| c.options())
            .unwrap_or_default();
        self.command_line.set_step_options(opts);
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|c| c.entity_pick_highlights_hover())
        {
            self.tabs[i].scene.set_hover_highlight(None);
        }
        // The command may have advanced to a step with a different
        // dynamic-input shape (e.g. FILLET object-pick → radius entry).
        // Rebuild the fields now so the matching box appears immediately
        // and typed digits land in it rather than the command line,
        // instead of waiting for the next cursor move to resync.
        self.sync_dyn_fields();
        self.refresh_area_preview(i);
        None
    }

    fn handle_preview(&mut self, wire: crate::scene::model::wire_model::WireModel) {
        let i = self.active_tab;
        self.tabs[i].scene.set_preview_wires(vec![wire]);
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
    }

    fn handle_interim_wire(&mut self, wire: crate::scene::model::wire_model::WireModel) {
        let i = self.active_tab;
        self.tabs[i].scene.set_interim_wire(wire);
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
    }

    fn handle_cancel(&mut self, cancel: CmdResult) {
        let i = self.active_tab;
        self.finish_active_line_history_group(i);
        let space_changed = matches!(cancel, CmdResult::CancelForSpaceChange);
        self.tabs[i].scene.clear_preview_wire();
        if !space_changed {
            let helper = self.tabs[i].active_cmd.as_ref().and_then(|c| c.point_helper());
            if let Some(parent) = self.take_suspended_command(i) {
                self.tabs[i].active_cmd = Some(parent);
                if let Some(helper) = helper {
                    self.restore_after_point_helper(helper);
                }
                let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
                if let Some(p) = prompt {
                    self.command_line.push_info(&p);
                }
                let opts = self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .map(|c| c.options())
                    .unwrap_or_default();
                self.command_line.set_step_options(opts);
                self.refresh_active_cmd_preview(i);
                return;
            }
        }
        self.clear_suspended_command_chain(i);
        // ARRAYEDIT's session is one undo step: its group closes with the command.
        let owns_undo_group = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.owns_undo_group());
        self.tabs[i].active_cmd = None;
        if owns_undo_group {
            self.end_undo_group(i);
        }
        self.tabs[i].snap_result = None;
        self.restore_pre_cmd_tangent();
        if !matches!(cancel, CmdResult::Finish) {
            // A cancelled command is echoed as AutoCAD echoes it: *Cancel*.
            let message = if space_changed {
                crate::t!("Command cancelled because the active drawing space changed.")
            } else {
                crate::t!("*Cancel*")
            };
            self.command_line.push_info(message.as_ref());
        }
    }

    fn handle_cancel_with_message(&mut self, message: String) -> Task<Message> {
        for line in message.lines() {
            self.command_line.push_error(line);
        }
        self.apply_cmd_result(CmdResult::Cancel)
    }

    /// The handles a picked path hits in the active tab: what it crosses
    /// (`crossing`) or what it encloses, as a lasso does. The camera and the
    /// drawing's geometry are here, so the hit test lives here.
    pub(super) fn path_hit_handles(&self, path: &[[f64; 2]], closed: bool, crossing: bool) -> Vec<Handle> {
        let i = self.active_tab;
        let canvas = self.tabs[i].scene.selection.borrow().view.vp_size;
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: canvas.0,
            height: canvas.1,
        };
        let edit_cam = self.tabs[i]
            .scene
            .viewport_edit_frame(canvas)
            .map(|(cam, _)| cam);
        let (view_rot, eye, all_wires) = self.pick_view(i, &edit_cam, bounds);
        let screen: Vec<iced::Point> = path
            .iter()
            .map(|p| {
                crate::scene::pick::hit_test::world_to_screen(
                    glam::DVec3::new(p[0], p[1], 0.0),
                    view_rot,
                    eye,
                    bounds,
                )
            })
            .collect();
        self.tabs[i].scene.path_hit_handles(
            &screen,
            crossing,
            !closed,
            all_wires,
            view_rot,
            eye,
            bounds,
            |point| self.cursor_model_point(i, &edit_cam, point, bounds),
        )
    }

    fn handle_select_by_path(
        &mut self,
        path: Vec<[f64; 2]>,
        closed: bool,
        crossing: bool,
    ) -> Task<Message> {
        let i = self.active_tab;
        // The command picked the path; the hit test lives here, where
        // the camera and the drawing's geometry are. Everything after
        // matches what a lasso does, Remove included.
        let handles = self.path_hit_handles(&path, closed, crossing);
        let removing = self.select_remove_mode;
        if removing {
            for h in &handles {
                self.tabs[i].scene.deselect_entity(*h);
            }
        } else {
            for h in &handles {
                self.tabs[i].scene.select_entity(*h, false);
            }
            self.tabs[i].scene.expand_selection_for_groups(&handles);
        }
        self.refresh_properties();
        self.push_selection_action_count(i, &handles, removing);
        let selected: Vec<Handle> = self.tabs[i]
            .scene
            .selected_entities()
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        // A pick or a dragged window completes the gather itself, so no typed
        // corner is still waiting for its partner.
        self.select_window = None;
        self.feed_command(StepInput::SelectionComplete(selected))
    }

    fn handle_relaunch(&mut self, cmd: String, handles: Vec<Handle>) -> Task<Message> {
        let i = self.active_tab;
        self.tabs[i].scene.deselect_all();
        for h in &handles {
            self.tabs[i].scene.select_entity(*h, false);
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.continuing_command = true;
        let task = self.dispatch_command(&cmd);
        self.continuing_command = false;
        task
    }

    fn handle_dispatch(&mut self, cmd: String) -> Task<Message> {
        let i = self.active_tab;
        // End this interactive front-end, then run the assembled command
        // through the normal dispatcher. Selection is left untouched.
        // The option picked in DIMCONSTRAINT becomes its next default;
        // the same command run on its own leaves the default alone.
        let from_menu = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.name() == "DIMCONSTRAINT");
        if from_menu {
            match cmd.as_str() {
                "DCRADIUS" => self.dim_constraint_last = "Radius",
                "DCDIAMETER" => self.dim_constraint_last = "Diameter",
                "DCCONVERT" => self.dim_constraint_last = "Convert",
                _ => {}
            }
        }
        // An option answered at its LAYER step prompt (`LAYER MAKE "Wall Layer"`)
        // runs, and then the option menu opens again. A bare option word from the
        // menu only opens its own prompt, so it is not an answer.
        let layer_option_answered = self.tabs[i].layer_menu_session
            && self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.name() == "LAYER")
            && cmd.split_whitespace().count() > 2;
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.continuing_command = true;
        let task = self.dispatch_command(&cmd);
        self.continuing_command = false;
        if layer_option_answered && self.tabs[i].active_cmd.is_none() {
            self.start_layer_option_menu(i);
        }
        task
    }

    fn handle_measurement(&mut self, msg: String) {
        let i = self.active_tab;
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        self.command_line.push_output(&msg);
    }

    fn handle_report_measurement(&mut self, msg: String) {
        let i = self.active_tab;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.refresh_area_preview(i);
        self.command_line.push_output(&msg);
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    fn handle_report_error(&mut self, msg: String) {
        let i = self.active_tab;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.command_line.push_error(&msg);
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    fn handle_report_measurement_and_deselect(&mut self, msg: String) {
        let i = self.active_tab;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.clear_preview_wire();
        self.refresh_area_preview(i);
        self.refresh_properties();
        self.command_line.push_output(&msg);
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    fn handle_deselect_and_continue(&mut self) {
        let i = self.active_tab;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.clear_preview_wire();
        self.refresh_area_preview(i);
        self.refresh_properties();
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    fn handle_undo_document(&mut self) {
        let i = self.active_tab;
        let active = self.tabs[i].active_cmd.take();
        self.undo_active_tab();
        self.tabs[i].active_cmd = active;
        {
            let tab = &mut self.tabs[i];
            if let Some(command) = tab.active_cmd.as_mut() {
                command.on_document_undone(&tab.scene.document);
            }
        }
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
    }

    fn handle_return_point(&mut self) {
        let i = self.active_tab;
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        // A group's grips show again once no command is running.
        self.refresh_selected_grips();
    }
    // --- Group handlers (GROUP, -GROUP, GROUPEDIT, UNGROUP) ---
    /// Runs `op` on the scene of tab `i` as one undo step. The group objects
    /// and every member whose reactors the change touches are recorded, so one
    /// undo restores them all. An op that changes nothing leaves history alone.
    pub(in crate::app) fn group_change_step<T>(
        &mut self,
        i: usize,
        label: &str,
        op: impl FnOnce(&mut crate::scene::Scene) -> T,
    ) -> T {
        let pending = self.begin_undo(i, label, 0, true);
        let result = op(&mut self.tabs[i].scene);
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        result
    }

    /// Applies one change a group command asked for, as one undo step, and ends
    /// that command.
    fn handle_group_change(&mut self, mut change: GroupChange) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        if let GroupChange::Create { handles, .. } | GroupChange::Add { handles, .. } = &mut change {
            self.retain_unlocked_targets(i, handles);
        }
        let outcome = self.group_change_step(i, "GROUP", |scene| apply_group_change(scene, change));
        match outcome {
            Ok((changed, note)) => {
                if changed {
                    self.tabs[i].dirty = true;
                }
                if let Some(note) = note {
                    self.command_line.push_info(&note);
                }
            }
            Err(message) => self.command_line.push_error(&message),
        }
        None
    }

    /// A refused group name: the error, the same prompt again, and the line
    /// empty. The refused text is not kept for correction, as AutoCAD does.
    fn handle_refuse_entry(&mut self, msg: String) {
        self.command_line.input.clear();
        self.handle_report_error(msg);
    }

    /// `?` at a group prompt: the list of named groups for `pattern`. `ends`
    /// says the list ends the command (-GROUP `?`).
    fn handle_list_groups(&mut self, pattern: String, ends: bool) {
        let i = self.active_tab;
        let text = crate::modules::draw::groups::group_list_text(
            &crate::modules::draw::groups::group_infos(&self.tabs[i].scene),
            &pattern,
        );
        if ends {
            self.handle_measurement(text);
        } else {
            self.handle_report_measurement(text);
        }
    }

    fn handle_delete_groups(&mut self, mut handles: Vec<Handle>) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.retain_unlocked_targets(i, &mut handles);
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        if handles.is_empty() {
            self.command_line
                .push_info(crate::t!("No editable objects selected.").as_ref());
            return Some(Task::none());
        }
        let count = self.group_change_step(i, "UNGROUP", |scene| {
            scene.delete_groups_containing(&handles)
        });
        if count > 0 {
            self.tabs[i].dirty = true;
            self.command_line
                .push_info(crate::tf!("{} group(s) dissolved.", count).as_ref());
        } else {
            self.command_line
                .push_info(crate::t!("No groups found for selected objects.").as_ref());
        }
        None
    }

    fn handle_edit_table_cell(
        &mut self,
        handle: Handle,
        point: glam::DVec3,
    ) -> Option<Task<Message>> {
        let i = self.active_tab;
        // TABLEDIT's pick: end the pick phase and hand (table, point)
        // to the shared cell-edit launcher. A miss or a locked cell
        // re-prompts until a valid table cell is selected.
        use crate::modules::annotate::table_cmd::{table_cell_at, TableCellEditStart};
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();

        if handle == codec::Handle::NULL && self.selection_cycling {
            let mut candidates = Vec::new();
            for entity in self.tabs[i].scene.document.entities() {
                if let codec::EntityType::Table(table) = entity {
                    let h = table.common.handle;
                    let style = table.table_style_handle.and_then(|style_handle| {
                        self.tabs[i]
                            .scene
                            .document
                            .objects
                            .get(&style_handle)
                            .and_then(|object| match object {
                                codec::objects::ObjectType::TableStyle(style) => Some(style),
                                _ => None,
                            })
                    });
                    if table_cell_at(table, style, point).is_some() {
                        candidates.push(h);
                    }
                }
            }
            if candidates.len() >= 2 {
                self.cycle_candidates = Some((self.quick_properties_anchor, candidates));
                return Some(Task::none());
            }
        }

        match self.begin_table_cell_edit(i, handle, point) {
            TableCellEditStart::Started => {
                if self.text_inline.is_some() {
                    return Some(iced::widget::operation::focus(iced::widget::Id::new(
                        super::view::overlay::TEXT_INLINE_ID,
                    )));
                }
            }
            // Ignoring TABLEDIT's task is correct: it is only the command line focus,
            // which the focus below gives the command TABLEDIT starts.
            TableCellEditStart::LockedCell => {
                self.command_line
                    .push_error(crate::t!("The cell is content locked.").as_ref());
                if let Some(command) = self.tabs[i].active_cmd.as_ref() {
                    self.command_line.push_info(&command.prompt());
                }
            }
            TableCellEditStart::NoCell => {
                self.command_line
                    .push_error(crate::t!("No editable table cell picked.").as_ref());
                if let Some(command) = self.tabs[i].active_cmd.as_ref() {
                    self.command_line.push_info(&command.prompt());
                }
            }
        }
        None
    }
    // --- C2a handlers: mleader (thin-router targets, bodies moved verbatim) ---

    fn handle_set_quick_dimension_snap_priority(&mut self, priority: u8) {
        let i = self.active_tab;
        self.quick_dimension_snap_priority = priority.min(1);
        self.persist_settings_if_changed();
        let prompt = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt());
        if let Some(prompt) = prompt {
            self.command_line.push_info(&prompt);
        }
    }

    fn handle_align_mleaders(
        &mut self,
        mut handles: Vec<Handle>,
        from: glam::DVec3,
        to: glam::DVec3,
    ) {
        let i = self.active_tab;
        handles.retain(|handle| {
            matches!(
                self.tabs[i].scene.document.get_entity(*handle),
                Some(codec::EntityType::MultiLeader(_))
            )
        });
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.command_line.push_error(
                crate::t!("MLEADERALIGN needs at least one unlocked multileader in the selection.")
                    .as_ref(),
            );
        } else {
            self.push_undo_snapshot(i, "MLEADERALIGN");
            if apply_mleader_align(&mut self.tabs[i].scene, &handles, from, to) {
                self.tabs[i].dirty = true;
                self.command_line
                    .push_output(crate::t!("MLEADERALIGN  Leaders aligned.").as_ref());
            } else {
                self.discard_last_undo_entry(i);
            }
        }
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.restore_pre_cmd_tangent();
    }

    fn handle_collect_mleaders(&mut self, handles: Vec<Handle>, point: glam::DVec3) {
        let i = self.active_tab;
        let compatible = compatible_mleader_collect_handles(&self.tabs[i].scene, &handles);
        if compatible.len() >= 2 {
            self.push_undo_snapshot(i, "MLEADERCOLLECT");
            if apply_mleader_collect(&mut self.tabs[i].scene, &compatible, point) {
                self.tabs[i].dirty = true;
                self.command_line
                    .push_output(crate::t!("MLEADERCOLLECT  Leaders collected.").as_ref());
            } else {
                self.discard_last_undo_entry(i);
            }
        } else {
            self.command_line.push_error(
                crate::t!(
                    "MLEADERCOLLECT needs two or more multileaders with the same block content and style."
                )
                .as_ref(),
            );
        }
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.restore_pre_cmd_tangent();
    }
    // --- C2a handlers: property_match (thin-router targets, bodies moved verbatim) ---


    // --- C2a handlers: viewport (thin-router targets, bodies moved verbatim) ---


    // --- C2a handlers: text_edit (thin-router targets, bodies moved verbatim) ---


    // --- C2b handlers: entity_commit (thin-router targets, bodies moved verbatim) ---


    // --- C2b handlers: clipboard (thin-router targets, bodies moved verbatim) ---


    /// Restore the tangent-snap / ortho state that was in effect before the command started.
    /// Recreate clipboard-dependency records (layer / linetype / text + dim
    /// style) in tab `i`'s document for any the copied entities reference but
    /// this drawing doesn't already have. Each recreated record gets a fresh
    /// handle from the target document so it can't collide with an existing
    /// one. No-op for same-document pastes (the records already exist). (#129)
    pub(super) fn merge_dependencies(&mut self, i: usize, deps: &crate::app::ClipboardDeps) {
        if deps.is_empty() {
            return;
        }
        // Single shared copy — see `clipboard::merge_table_records`.
        clipboard::merge_table_records(&mut self.tabs[i].scene.document, deps);
    }


    // --- C2d handlers: constraint (thin-router targets, bodies moved verbatim) ---


    // --- C2d handlers: dim_edit (thin-router targets, bodies moved verbatim) ---


    pub(super) fn restore_pre_cmd_tangent(&mut self) {
        if let Some(was_on) = self.pre_cmd_tangent.take() {
            if !was_on {
                self.snapper.enabled.remove(&crate::snap::SnapType::Tangent);
            }
        }
        if self.rect_suppressed_ortho {
            self.rect_suppressed_ortho = false;
            self.ortho_mode = true;
            self.polar_mode = false;
        }
    }
}

/// Clone one captured xdictionary subtree into `doc` with fresh handles,
/// remapping every internal reference (and the owning entity, when known),
/// returning the new root handle. `allocate_handle` advances the document's
/// handle counter — `next_handle()` only peeks, so reusing it would hand every
/// object the same handle and collapse the dictionary chain.
/// The entity a typed coordinate lands on while an object is asked for:
/// the nearest planar curve of the edited space within a small share of
/// that space's extent, the way a pick box takes the object under a click.
fn entity_at_typed_point(
    document: &codec::CadDocument,
    owner: Handle,
    point: glam::DVec3,
) -> Option<Handle> {
    let mut extent = 0.0f64;
    let mut nearest: Option<(f64, Handle)> = None;
    for entity in document.entities() {
        let common = entity.common();
        if common.owner_handle != owner {
            continue;
        }
        let bounds = entity.as_entity().bounding_box();
        extent = extent
            .max((bounds.max.x - bounds.min.x).abs())
            .max((bounds.max.y - bounds.min.y).abs());
        let distance = match crate::scene::viewport_dimension_pick::planar_pick_distance(entity, point) {
            Some(distance) => distance,
            // A text or an ellipse answers by its extent, the way a click
            // inside it picks it.
            None if matches!(
                entity,
                codec::EntityType::Text(_)
                    | codec::EntityType::MText(_)
                    | codec::EntityType::Ellipse(_)
            ) =>
            {
                let dx = (bounds.min.x - point.x).max(point.x - bounds.max.x).max(0.0);
                let dy = (bounds.min.y - point.y).max(point.y - bounds.max.y).max(0.0);
                dx.hypot(dy)
            }
            None => continue,
        };
        if nearest.is_none_or(|(best, _)| distance < best) {
            nearest = Some((distance, common.handle));
        }
    }
    let tolerance = (extent * 0.002).max(1.0e-9);
    nearest
        .filter(|(distance, _)| *distance <= tolerance)
        .map(|(_, handle)| handle)
}


// ── DIMSPACE helper ───────────────────────────────────────────────────────────


fn apply_mleader_align(
    scene: &mut crate::scene::Scene,
    handles: &[codec::Handle],
    from: glam::DVec3,
    to: glam::DVec3,
) -> bool {
    use kernel::geom2d::{closest_point, Curve, Vec2, XLine};

    let Some(direction) = Vec2::new(to.x - from.x, to.y - from.y).normalize() else {
        return false;
    };
    let line = Curve::XLine(XLine {
        base: [from.x, from.y],
        direction: direction.into(),
    });
    let mut changed = Vec::new();
    for &handle in handles {
        if let Some(codec::EntityType::MultiLeader(ml)) = scene.document.get_entity_mut(handle) {
            let old = ml.context.content_base_point;
            let projected = closest_point(&line, [old.x, old.y]).point;
            let new_x = projected[0];
            let new_y = projected[1];
            let shift_x = new_x - old.x;
            let shift_y = new_y - old.y;
            if shift_x.abs() <= 1.0e-12 && shift_y.abs() <= 1.0e-12 {
                continue;
            }
            ml.context.content_base_point.x = new_x;
            ml.context.content_base_point.y = new_y;
            ml.context.text_location.x += shift_x;
            ml.context.text_location.y += shift_y;
            ml.context.block_content_location.x += shift_x;
            ml.context.block_content_location.y += shift_y;
            for root in &mut ml.context.leader_roots {
                root.connection_point.x += shift_x;
                root.connection_point.y += shift_y;
            }
            changed.push((handle, crate::scene::ChangeKind::Modified));
        }
    }
    if !changed.is_empty() {
        scene.bump_entities(&changed);
    }
    !changed.is_empty()
}

fn compatible_mleader_collect_handles(
    scene: &crate::scene::Scene,
    handles: &[codec::Handle],
) -> Vec<codec::Handle> {
    let Some((base_block, base_style)) = handles.iter().find_map(|handle| {
        if scene.is_layer_locked(*handle) {
            return None;
        }
        let codec::EntityType::MultiLeader(leader) = scene.document.get_entity(*handle)? else {
            return None;
        };
        (leader.content_type == codec::entities::LeaderContentType::Block)
            .then_some((leader.block_content_handle, leader.style_handle))
    }) else {
        return Vec::new();
    };
    let mut compatible = Vec::new();
    for handle in handles.iter().copied() {
        if compatible.contains(&handle) {
            continue;
        }
        if !scene.is_layer_locked(handle)
            && matches!(
                scene.document.get_entity(handle),
                Some(codec::EntityType::MultiLeader(leader))
                    if leader.content_type == codec::entities::LeaderContentType::Block
                        && leader.block_content_handle == base_block
                        && leader.style_handle == base_style
            )
        {
            compatible.push(handle);
        }
    }
    compatible
}

fn apply_mleader_collect(
    scene: &mut crate::scene::Scene,
    handles: &[codec::Handle],
    point: glam::DVec3,
) -> bool {
    if handles.len() < 2 {
        return false;
    }
    let px = point.x;
    let py = point.y;
    let Some(codec::EntityType::MultiLeader(base)) = scene.document.get_entity(handles[0])
    else {
        return false;
    };
    let base_block = base.block_content_handle;
    let base_style = base.style_handle;

    let mut extra_roots: Vec<codec::entities::LeaderRoot> = Vec::new();
    let mut merged_handles = Vec::new();
    for &h in &handles[1..] {
        if let Some(codec::EntityType::MultiLeader(ml)) = scene.document.get_entity(h) {
            if ml.content_type == codec::entities::LeaderContentType::Block
                && ml.block_content_handle == base_block
                && ml.style_handle == base_style
            {
                let shift_x = px - ml.context.content_base_point.x;
                let shift_y = py - ml.context.content_base_point.y;
                extra_roots.extend(ml.context.leader_roots.iter().cloned().map(|mut root| {
                    root.connection_point.x += shift_x;
                    root.connection_point.y += shift_y;
                    root
                }));
                merged_handles.push(h);
            }
        }
    }
    if merged_handles.is_empty() {
        return false;
    }

    if let Some(codec::EntityType::MultiLeader(ml)) = scene.document.get_entity_mut(handles[0]) {
        let shift_x = px - ml.context.content_base_point.x;
        let shift_y = py - ml.context.content_base_point.y;
        for root in &mut ml.context.leader_roots {
            root.connection_point.x += shift_x;
            root.connection_point.y += shift_y;
        }
        ml.context.content_base_point.x = px;
        ml.context.content_base_point.y = py;
        ml.context.block_content_location.x = px;
        ml.context.block_content_location.y = py;
        ml.context.text_location.x = px;
        ml.context.text_location.y = py;
        for root in extra_roots {
            ml.context.leader_roots.push(root);
        }
    }

    scene.erase_entities(&merged_handles);
    scene.bump_entities(&[(handles[0], crate::scene::ChangeKind::Modified)]);
    true
}



/// The scene change a group command asks for. Returns whether the drawing
/// changed, and a note for the command line. A refused change leaves the scene
/// unchanged.
fn apply_group_change(
    scene: &mut crate::scene::Scene,
    change: GroupChange,
) -> Result<(bool, Option<String>), String> {
    use crate::modules::draw::groups::{name_error_message, not_defined_message};
    use crate::scene::{GroupError, NewGroup, Scene};

    fn named(scene: &Scene, name: &str) -> Result<Handle, String> {
        scene
            .group_named(name)
            .map(|group| group.handle)
            .ok_or_else(|| not_defined_message(name))
    }
    fn refused(error: GroupError) -> String {
        match error {
            GroupError::Name(name) => name_error_message(&name),
            GroupError::NoObjects => crate::t!("No editable objects selected.").into_owned(),
            GroupError::NoSuchGroup => crate::t!("Group not found.").into_owned(),
        }
    }

    Ok(match change {
        GroupChange::Create {
            name,
            description,
            handles,
            redefine,
        } => {
            if handles.is_empty() {
                return Err(crate::t!("No editable objects selected.").into_owned());
            }
            // Redefine replaces the group the name belongs to: its members lose
            // the reactor, the new members get it, one undo step.
            if let (true, Some(name)) = (redefine, name.as_deref()) {
                if let Some(old) = scene.group_named(name).map(|group| group.handle) {
                    scene.dissolve_group(old);
                }
            }
            let unnamed = name.is_none();
            scene
                .insert_group(NewGroup {
                    name,
                    description,
                    selectable: true,
                    handles,
                })
                .map_err(refused)?;
            let note = unnamed.then(|| crate::t!("Unnamed group has been created.").into_owned());
            (true, note)
        }
        GroupChange::Add { group, handles } => {
            if handles.is_empty() {
                return Err(crate::t!("No editable objects selected.").into_owned());
            }
            let gh = named(scene, &group)?;
            (scene.group_add_members(gh, &handles) > 0, None)
        }
        GroupChange::Remove { group, handles } => {
            let gh = named(scene, &group)?;
            (scene.group_remove_members(gh, &handles) > 0, None)
        }
        GroupChange::Explode { group } => {
            let gh = named(scene, &group)?;
            (scene.dissolve_group(gh), None)
        }
        GroupChange::Rename { group, new_name } => {
            let gh = named(scene, &group)?;
            scene.group_rename(gh, &new_name).map_err(refused)?;
            (true, None)
        }
        GroupChange::SetSelectable { group, selectable } => {
            let gh = named(scene, &group)?;
            scene.group_set_selectable(gh, selectable).map_err(refused)?;
            (true, None)
        }
        GroupChange::Reverse { group } => {
            let gh = named(scene, &group)?;
            scene.group_reverse_order(gh).map_err(refused)?;
            (
                true,
                Some(crate::t!("Object order has been reversed.").into_owned()),
            )
        }
        GroupChange::MoveMember { group, from, to } => {
            let gh = named(scene, &group)?;
            if !scene.group_move_member(gh, from, to) {
                return Err(crate::t!("Position is outside the group.").into_owned());
            }
            (true, None)
        }
    })
}

#[cfg(test)]
mod mleader_selection_tests {
    use crate::app::test_outcome::{refused, reply_ok, succeeds};
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::{LeaderContentType, MultiLeader, Text};
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;

    fn app_with_one_block_leader() -> (OpenCADStudio, codec::Handle) {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let mut leader = MultiLeader::new();
        leader.content_type = LeaderContentType::Block;
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::MultiLeader(Box::new(leader)));
        (app, handle)
    }

    #[test]
    fn mleadercollect_with_one_leader_says_why_and_adds_no_undo_step() {
        let (mut app, leader) = app_with_one_block_leader();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();
        succeeds(&mut app, |a| a.run_command_line("MLEADERCOLLECT"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![leader])));
        refused(&mut app, "MLEADERCOLLECT needs two or more multileaders with the same block content and style.", |a| a.feed_command(StepInput::Point(DVec3::new(5.0, 5.0, 0.0))));
        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(
            error.contains("MLEADERCOLLECT"),
            "unexpected message: {error}"
        );
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before);
        assert!(app.tabs[tab].history.pending.is_none());
    }

    #[test]
    fn mleaderalign_with_no_leader_in_the_selection_says_why() {
        let (mut app, _) = app_with_one_block_leader();
        let tab = app.active_tab;
        let text = app.tabs[tab]
            .scene
            .add_entity(EntityType::Text(Text::new()));
        let undo_before = app.tabs[tab].history.undo_stack.len();
        succeeds(&mut app, |a| a.run_command_line("MLEADERALIGN"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![text])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
        refused(&mut app, "MLEADERALIGN needs at least one unlocked multileader in the selection.", |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 0.0, 0.0))));
        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(
            error.contains("MLEADERALIGN"),
            "unexpected message: {error}"
        );
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before);
        assert!(app.tabs[tab].history.pending.is_none());
    }

    #[test]
    fn mleaderalign_that_moves_nothing_adds_no_undo_step() {
        let (mut app, leader) = app_with_one_block_leader();
        let tab = app.active_tab;
        if let Some(EntityType::MultiLeader(ml)) =
            app.tabs[tab].scene.document.get_entity_mut(leader)
        {
            ml.context.content_base_point = Vector3::new(5.0, 0.0, 0.0);
        }
        let undo_before = app.tabs[tab].history.undo_stack.len();
        succeeds(&mut app, |a| a.run_command_line("MLEADERALIGN"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![leader])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 0.0, 0.0))));
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before);
        assert!(app.tabs[tab].history.pending.is_none());
    }
}
