#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::*;

/// A selection window being given its corners at the Select objects prompt
/// (W, C, BOX or AUto). `crossing` is the sense the keyword fixed (`None`: by
/// the direction the corners are given). `auto_pick` is AUto, where a corner on
/// an object picks that object instead. `first` is the corner given so far.
#[derive(Clone, Copy)]
pub(in crate::app) struct SelectWindowPick {
    pub(in crate::app) crossing: Option<bool>,
    pub(in crate::app) auto_pick: bool,
    pub(in crate::app) first: Option<glam::DVec3>,
}

/// The selected objects as commands read them: each with its document entity
/// and, for a solid, its surface area and where that area came from.
pub(in crate::app) fn selection_entities(
    scene: &crate::scene::Scene,
    handles: &[Handle],
) -> Vec<SelectionEntity> {
    handles
        .iter()
        .filter_map(|handle| {
            scene.document.get_entity(*handle).cloned().map(|entity| {
                let surface_area = scene
                    .meshes
                    .get(handle)
                    .or_else(|| scene.block_meshes.get(handle))
                    .map(|mesh| (mesh.metrics.surface_area, mesh.metrics.surface_area_source));
                SelectionEntity { handle: *handle, entity, surface_area }
            })
        })
        .collect()
}

impl OpenCADStudio {
    /// Refuses an edit of `handle` when `is_layer_locked` reports it locked, and says
    /// why: a locked layer names its layer; reference content outside an open REFEDIT
    /// working set has no layer to unlock, so it gets the AutoCAD locked-object message.
    /// Returns true when the edit was refused.
    pub(in crate::app) fn reject_locked_edit(&mut self, i: usize, handle: Handle) -> bool {
        if !self.tabs[i].scene.is_layer_locked(handle) {
            return false;
        }
        if !self.tabs[i].scene.is_refedit_locked(handle) {
            if let Some(layer) = self.tabs[i].scene.locked_layer_name(handle) {
                self.command_line.push_info(
                    crate::tf!(
                        "Object is on locked layer \"{layer}\" — unlock the layer to edit it.",
                        layer = layer
                    )
                    .as_ref(),
                );
                return true;
            }
        }
        self.command_line
            .push_info(crate::t!("** 1 selected object is on a locked layer.").as_ref());
        true
    }

    /// Says how many objects an edit left alone because they sit on a locked
    /// layer. Nothing is said for zero.
    pub(in crate::app) fn report_locked_layer_skips(&mut self, count: usize) {
        if count == 0 {
            return;
        }
        let text = if count == 1 {
            crate::t!("1 was on a locked layer.").into_owned()
        } else {
            crate::tf!("{count} were on a locked layer.", count = count).into_owned()
        };
        self.command_line.push_info(&text);
    }

    /// Drops locked-layer objects from an edit's targets and reports how many
    /// went, so an edit never skips objects without saying so. Returns the
    /// number dropped.
    pub(in crate::app) fn retain_unlocked_targets(
        &mut self,
        i: usize,
        handles: &mut Vec<Handle>,
    ) -> usize {
        let before = handles.len();
        handles.retain(|handle| !self.tabs[i].scene.is_layer_locked(*handle));
        let skipped = before - handles.len();
        self.report_locked_layer_skips(skipped);
        skipped
    }

    /// The selected objects of the kind a command edits, with locked-layer
    /// ones dropped and reported. `None` when no selected object is of that
    /// kind (the command then says "select X first"). An empty list means the
    /// matching objects were all locked; the report already said so.
    pub(in crate::app) fn selected_edit_targets(
        &mut self,
        i: usize,
        kind: impl Fn(&codec::EntityType) -> bool,
    ) -> Option<Vec<codec::Handle>> {
        let mut handles: Vec<codec::Handle> = self.tabs[i]
            .scene
            .selected_entities()
            .iter()
            .filter(|(_, entity)| kind(entity))
            .map(|(handle, _)| *handle)
            .collect();
        if handles.is_empty() {
            return None;
        }
        self.retain_unlocked_targets(i, &mut handles);
        Some(handles)
    }

    /// Shows, on every cursor move, the fill a HATCH or GRADIENT pick would make
    /// under the cursor. Other commands keep the preview they have.
    pub(in crate::app) fn refresh_hover_hatch_preview(&mut self, i: usize) {
        let Some(hatches) = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatch_preview_models())
        else {
            return;
        };
        if hatches.is_empty() && self.tabs[i].scene.preview_hatches.is_empty() {
            return;
        }
        self.tabs[i].scene.set_command_preview_hatches(hatches);
    }

    pub(in crate::app) fn refresh_area_preview(&mut self, i: usize) {
        // HATCHEDIT's staged pattern shows on the hatch before Enter, built as the commit builds it.
        if let Some((handle, name, scale, angle)) = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatchedit_staged())
        {
            self.set_hatchedit_preview(i, handle, &name, scale, angle);
            return;
        }
        let hatches = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.hatch_preview_models());
        if let Some(hatches) = hatches {
            self.tabs[i].scene.set_command_preview_hatches(hatches);
            return;
        }
        let regions = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.area_preview_regions());
        if let Some(regions) = regions {
            self.tabs[i].scene.set_area_preview_regions(&regions);
        }
    }

    /// The hatch as HATCHEDIT would leave it with the staged pattern, previewed as the scene models it.
    fn set_hatchedit_preview(&mut self, i: usize, handle: Handle, name: &str, scale: f32, angle: f32) {
        let scene = &self.tabs[i].scene;
        let Some(codec::EntityType::Hatch(hatch)) = scene.document.get_entity(handle) else {
            return;
        };
        let mut edited = hatch.clone();
        crate::modules::draw::draw::hatchedit::apply_pattern_edit(&mut edited, name, scale, angle);
        let entity = codec::EntityType::Hatch(edited);
        let contextual = crate::scene::annotative::entity_for_annotation_context(
            &scene.document,
            &entity,
            scene.displayed_annotation_scale_handle(),
        );
        if let codec::EntityType::Hatch(dxf) = contextual.as_ref() {
            let color = crate::scene::convert::tess_util::aci_to_rgba(&dxf.common.color);
            let mut notices = Vec::new();
            let model = crate::scene::Scene::hatch_model_from_dxf_noting(dxf, color, &mut notices);
            if let Some(model) = model {
                self.tabs[i].scene.set_command_preview_hatches(vec![model]);
            }
            for notice in notices {
                self.command_line.push_warning(&notice);
            }
        }
    }

    /// Point supplied by a bare Enter before LINE/PLINE's first click. Prefer
    /// the current endpoint of the most recently created path drawable in the
    /// active space. A loaded drawing has no runtime anchor, so recover its
    /// newest line/arc/polyline endpoint. An empty space starts at the active
    /// UCS origin (0,0,0 in user coordinates).
    fn default_draw_start(&self, i: usize) -> glam::DVec3 {
        let tab = &self.tabs[i];
        let endpoint = |entity: &codec::EntityType| {
            let last_grip = match entity {
                codec::EntityType::Line(line) => {
                    return Some(glam::DVec3::new(line.end.x, line.end.y, line.end.z));
                }
                codec::EntityType::Arc(_) => Some(2),
                codec::EntityType::LwPolyline(polyline) => {
                    polyline.vertices.len().checked_sub(1)
                }
                codec::EntityType::Polyline(polyline) => polyline.vertices.len().checked_sub(1),
                codec::EntityType::Polyline2D(polyline) => {
                    polyline.vertices.len().checked_sub(1)
                }
                codec::EntityType::Polyline3D(polyline) => {
                    polyline.vertices.len().checked_sub(1)
                }
                _ => None,
            }?;
            crate::scene::view::dispatch::grips(entity)
                .into_iter()
                .find(|grip| grip.id == last_grip)
                .map(|grip| grip.world)
        };

        if let Some(handle) = tab.last_draw_anchor {
            if tab.scene.entity_belongs_to_active_space(handle) {
                if let Some(point) = tab.scene.document.get_entity(handle).and_then(endpoint) {
                    return point;
                }
            }
        }

        let recovered = tab
            .scene
            .document
            .entities()
            .filter_map(|entity| {
                let handle = entity.common().handle;
                tab.scene
                    .entity_belongs_to_active_space(handle)
                    .then(|| endpoint(entity).map(|point| (handle, point)))
                    .flatten()
            })
            .max_by_key(|(handle, _)| handle.value())
            .map(|(_, point)| point);

        recovered.unwrap_or_else(|| tab.ucs_origin_world())
    }

    /// Drop cursor-relative state that was computed in the drawing space being
    /// left. This is also used by MVIEW, whose command object survives its
    /// intentional paper/model round-trip while its old-space overlays cannot.
    pub(in crate::app) fn reset_space_interaction_state(&mut self) {
        let i = self.active_tab;
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].snap_result = None;
        self.last_point = None;
        self.snap_cycle = None;
        self.tabs[i].point_angle_override = None;
        self.tabs[i].dyn_coord_relative_explicit = false;
        self.tabs[i].point_preview = None;
        // Points collected in the space being left are meaningless in the new
        // one.
        self.clear_accepted_snaps();
        self.pending_click_snap = None;
        self.snapper.from_point = None;
        self.snapper.clear_tracking();
        self.otrack_active = None;
        self.otrack_cross = None;
        self.otrack_kind = None;
        self.snap_tooltip = None;
        self.axis_lock_dir = None;
        self.dyn_user_reshaped = false;
        self.dyn_coord_absolute = false;
        self.grip_hover = None;
        self.grip_popup = None;
        self.grip_pending = None;
        self.visibility_popup = None;
        self.hover_dwell = None;
        self.ucs_grip_drag = None;
        self.ucs_icon_selected = false;
        self.ucs_icon_hover = false;
        self.tabs[i].pan_mode = false;
        self.tabs[i].orbit_mode = false;
        self.tabs[i].zoom_dynamic_mode = false;
        let _ = self.on_viewport_exit();
    }

    pub(in crate::app) fn solve_grip_constraints(
        &mut self,
        i: usize,
        grip: &crate::scene::pick::grip::GripEdit,
    ) {
        let touched: Vec<_> = grip.targets.iter().map(|target| target.handle).collect();
        let connected = self.tabs[i].scene.parametric_connected_handles(
            self.tabs[i].current_parametric_scope(), &touched, true,
        );
        for handle in connected {
            if !self.grip_originals.iter().any(|(original, _)| *original == handle) {
                if let Some(entity) = self.tabs[i].scene.document.get_entity(handle).cloned() {
                    self.grip_originals.push((handle, entity));
                }
            }
            if !self.grip_preview_handles.contains(&handle) {
                self.grip_preview_handles.push(handle);
                if !self.tabs[i].scene.meshes.contains_key(&handle) {
                    self.tabs[i].scene.preview_hidden.insert(handle);
                }
            }
        }
        let driven_refs: Vec<_> = grip.targets.iter().flat_map(|target| {
            self.tabs[i].scene.document.get_entity(target.handle)
                .map(|entity| crate::scene::parametric_constraints::grip_solve_anchor_refs(
                    entity, target.handle, target.grip_id,
                )).unwrap_or_default()
        }).collect();
        let retain_size = self.constraint_solve_mode
            && !driven_refs.is_empty()
            && driven_refs.iter().all(|reference| reference.marker.is_some());
        let solved = self.tabs[i].scene.solve_parametric_constraints_preview(
            &touched,
            &driven_refs,
            retain_size,
            &self.grip_originals,
        );
        for (handle, entity) in solved {
            if let Some(slot) = self.tabs[i].scene.document.get_entity_mut(handle) {
                *slot = entity;
            }
        }
    }

    pub(in crate::app) fn capture_grip_history_originals(&mut self, i: usize, handles: &[Handle]) {
        if !self.grip_history_originals.is_empty() {
            return;
        }
        // A grip drag writes an annotative object's displayed per-scale leaf as it
        // moves, so those leaves are undone with the entity. (M3-017)
        self.grip_history_originals = handles
            .iter()
            .filter_map(|&handle| {
                let mut objects = self.tabs[i].scene.solid_history_objects(handle);
                objects.extend(crate::scene::annotative::annotation_context_objects(
                    &self.tabs[i].scene.document,
                    handle,
                ));
                (!objects.is_empty()).then_some((handle, objects))
            })
            .collect();
    }

    pub(in crate::app) fn cancel_active_grip_edit(&mut self) -> bool {
        let i = self.active_tab;
        self.finish_grip_copy_history_group(i);
        // A parameter grip drag of a dynamic reference goes back to where it began.
        if self.cancel_reference_grip_drag() {
            return true;
        }
        // Grip-menu toggles live only as long as the gesture.
        self.tabs[i].grip_copy = false;
        self.tabs[i].grip_base_pending = false;
        // An array grip drag left nothing in the drawing; its preview goes.
        let had_array_drag = self.array_grip.take().is_some();
        if had_array_drag {
            self.tabs[i].scene.clear_preview_wire();
        }
        let had_grip = had_array_drag
            || self.tabs[i].active_grip.take().is_some()
            || self.grip_add_provisional.is_some()
            || !self.grip_preview_handles.is_empty()
            || !self.grip_history_originals.is_empty();
        if !had_grip {
            return false;
        }

        // An Add-Leader arrow being placed is still provisional.
        if let Some((handle, grip_id)) = self.grip_add_provisional.take() {
            use crate::entities::traits::EntityTypeOps;
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
                entity.apply_grip_menu(
                    grip_id,
                    crate::scene::model::object::GripMenuAction::RemoveLeader,
                );
            }
            self.tabs[i]
                .scene
                .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
        }

        let handles = std::mem::take(&mut self.grip_preview_handles);
        let originals = std::mem::take(&mut self.grip_originals);
        let history_originals = std::mem::take(&mut self.grip_history_originals);
        let hatch_originals = std::mem::take(&mut self.grip_hatch_originals);
        let history_handles: rustc_hash::FxHashSet<_> = history_originals
            .iter()
            .map(|(handle, _)| *handle)
            .collect();
        for (_, objects) in history_originals {
            for (object_handle, object) in objects {
                self.tabs[i]
                    .scene
                    .document
                    .objects
                    .insert(object_handle, object);
            }
        }
        let mut changed_handles: rustc_hash::FxHashSet<_> = handles.iter().copied().collect();
        for (handle, original) in originals {
            changed_handles.insert(handle);
            if !history_handles.contains(&handle) {
                let current = self.tabs[i]
                    .scene
                    .document
                    .get_entity(handle)
                    .and_then(crate::entities::solid3d::point_of_reference)
                    .map(|point| [point.x, point.y, point.z]);
                let target = crate::entities::solid3d::point_of_reference(&original)
                    .map(|point| [point.x, point.y, point.z]);
                if let (Some(current), Some(target)) = (current, target) {
                    self.tabs[i].scene.translate_solid_geometry(
                        handle,
                        [
                            target[0] - current[0],
                            target[1] - current[1],
                            target[2] - current[2],
                        ],
                    );
                }
            }
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
                *entity = original;
            }
        }
        for handle in history_handles {
            let restored = self.tabs[i]
                .scene
                .document
                .solid_history_operation(handle)
                .cloned()
                .is_some_and(|operation| {
                    self.tabs[i].scene.rebuild_solid_history(handle, operation)
                });
            if !restored {
                self.tabs[i].scene.reseed_derived_caches(handle);
            }
        }
        for &handle in &handles {
            self.tabs[i].scene.preview_hidden.remove(&handle);
        }
        let changes: Vec<_> = changed_handles
            .into_iter()
            .map(|handle| (handle, crate::scene::ChangeKind::Modified))
            .collect();
        self.tabs[i].scene.bump_entities_after_parametric_solve(&changes);
        // Associative hatches go back exactly as they were before the drag. The
        // restored boundary refreshed them above, which may rebuild the same
        // outline in another edge order, so they are put back after that refresh.
        for (handle, original) in hatch_originals {
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle) {
                *entity = original;
            }
            self.tabs[i].scene.refresh_fill_model(handle);
        }
        if let Some(dirty_before) = self.grip_dirty_before.take() {
            self.tabs[i].dirty = dirty_before;
        }

        self.grip_reference_wires.clear();
        self.grip_text_verts.clear();
        self.grip_text_slide = false;
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].snap_result = None;
        self.refresh_selected_grips();
        self.refresh_properties();
        true
    }

    /// End an interactive command before its drawing coordinate context
    /// changes. This is a full interaction boundary, not only an `active_cmd`
    /// check: grip drags, suspended editor commands, snaps, tracking, dynamic
    /// input and pointer gestures all carry coordinates from the old space.
    pub(in crate::app) fn cancel_active_command_for_space_change(&mut self) -> Task<Message> {
        let i = self.active_tab;
        let mut tasks = Vec::new();
        let mut cancellation_reported = false;

        if let Some(result) = self.tabs[i]
            .active_cmd
            .as_mut()
            .map(|command| command.on_space_change())
        {
            let (result, message_pending) = match result {
                CmdResult::Cancel => (CmdResult::CancelForSpaceChange, false),
                other => (other, true),
            };
            tasks.push(self.apply_cmd_result(result));

            // `on_space_change` must be terminal. Force a plain cancellation
            // if an external/plugin command violates that contract.
            if self.tabs[i].active_cmd.is_some() {
                tasks.push(self.apply_cmd_result(CmdResult::CancelForSpaceChange));
            } else if message_pending {
                self.command_line.push_info(
                    crate::t!("Command cancelled because the active drawing space changed.")
                        .as_ref(),
                );
            }
            cancellation_reported = true;
        }

        let grip_cancelled = self.cancel_active_grip_edit();
        let suspended_cancelled = self.clear_suspended_command_chain(i);
        let editor_cancelled = self.text_inline.is_some() || self.mtext_editor.is_some();
        if editor_cancelled {
            self.text_inline_cancel();
            self.mtext_cancel();
        }
        if !cancellation_reported && (grip_cancelled || suspended_cancelled || editor_cancelled) {
            self.command_line.push_info(
                crate::t!("Command cancelled because the active drawing space changed.").as_ref(),
            );
        }

        self.command_line.input.clear();
        self.command_line.autocomplete_cursor = None;
        self.command_line.close_history();
        self.reset_space_interaction_state();
        if tasks.is_empty() {
            Task::none()
        } else {
            Task::batch(tasks)
        }
    }

    /// Apply LIMCHECK/PLIMCHECK to a point before an interactive command
    /// consumes it. LIMITS itself must be able to redefine a rectangle beyond
    /// the old boundary, so it is the sole bypass.
    pub(in crate::app) fn command_point_allowed(
        &mut self,
        i: usize,
        point: glam::DVec3,
        source: crate::app::helpers::PointSource,
    ) -> bool {
        if let Err(error) = self.point_context(i).check_world(point, source) {
            self.command_line.push_error(error);
            return false;
        }
        let checks_limits = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.name() != "LIMITS")
            && self.tabs[i].scene.drawing_limit_check_enabled();
        if checks_limits && !self.tabs[i].scene.point_inside_drawing_limits(point) {
            self.command_line
                .push_error(crate::t!("Outside limits.").as_ref());
            return false;
        }
        true
    }

    /// Refresh screen-space feature picking immediately before point dispatch.
    pub(in crate::app) fn refresh_command_point_pick_context(&mut self, i: usize) {
        if self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.wants_point_pick_context())
        {
            let scene = &self.tabs[i].scene;
            let size = scene.selection.borrow().view.vp_size;
            let edit = scene.viewport_edit_frame(size);
            let tile = edit
                .as_ref()
                .map(|(_, rect)| *rect)
                .unwrap_or_else(|| scene.active_model_tile_bounds(size.0, size.1));
            let bounds = iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: tile.width,
                height: tile.height,
            };
            let context = if bounds.width > 0.0 && bounds.height > 0.0 {
                let (view, eye) = if let Some((camera, _)) = edit {
                    (camera.view_proj_rte(bounds), camera.eye())
                } else {
                    let camera = scene.camera.borrow();
                    (camera.view_proj_rte(bounds), camera.eye())
                };
                Some(crate::command::PointPickContext {
                    view,
                    eye,
                    bounds,
                    aperture_px: crate::ui::overlay::pick_box_aperture_px(self.pick_box),
                })
            } else {
                None
            };
            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.set_point_pick_context(context);
            }
        }
    }

    /// Drive the active command's step machine with one [`StepInput`], then
    /// apply the result. This is the single entry point every input source
    /// (command line, headless, dynamic input, plugin API, viewport) funnels
    /// through, so the routing from input → `on_*` method → `apply_cmd_result`
    /// lives in exactly one place. No-op when no command is active.
    pub(in crate::app) fn feed_command(&mut self, input: StepInput) -> Task<Message> {
        self.feed_command_consumed(input).0
    }

    /// Whether the active command's completed-selection filters keep `handle`
    /// (associative dimensions, block references, locked point clouds). The
    /// live selection preview applies the same rules, so it equals the result;
    /// per-command `on_selection_complete` checks are not mirrored.
    pub(in crate::app) fn command_selection_keeps(&self, i: usize, handle: Handle) -> bool {
        let Some(command) = self.tabs[i].active_cmd.as_ref() else {
            return true;
        };
        (!command.selection_keeps_associative_dimensions()
            || self.convertible_associative_dimension(i, handle))
            && (!command.selection_keeps_block_references() || self.is_block_reference(i, handle))
            && (!command.selection_drops_locked_point_clouds()
                || !self.is_locked_point_cloud_entity(i, handle))
    }

    fn convertible_associative_dimension(&self, i: usize, handle: Handle) -> bool {
        // A dimension that already drives a constraint is not one to
        // convert either.
        crate::scene::parametric_constraints::dynamic_dimension_constraint(
            &self.tabs[i].scene.parametric_constraints,
            handle,
        )
        .is_none()
            && crate::scene::dimension_assoc::constraint_from_associative_dimension(
                &self.tabs[i].scene.document,
                handle,
            )
            .is_some()
    }

    fn is_block_reference(&self, i: usize, handle: Handle) -> bool {
        matches!(
            self.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::Insert(_))
        )
    }

    fn is_locked_point_cloud_entity(&self, i: usize, handle: Handle) -> bool {
        self.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .is_some_and(crate::scene::is_locked_point_cloud)
    }

    /// Keeps only associative dimensions in a completed selection when the
    /// active command asks for that, deselecting the rest and reporting how
    /// many objects were dropped.
    fn filter_associative_dimension_selection(&mut self, input: StepInput) -> StepInput {
        let StepInput::SelectionComplete(handles) = input else {
            return input;
        };
        let i = self.active_tab;
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.selection_keeps_associative_dimensions())
        {
            return StepInput::SelectionComplete(handles);
        }
        let (kept, dropped): (Vec<Handle>, Vec<Handle>) = handles
            .into_iter()
            .partition(|handle| self.convertible_associative_dimension(i, *handle));
        for handle in &dropped {
            self.tabs[i].scene.deselect_entity(*handle);
        }
        if !dropped.is_empty() {
            let count = dropped.len();
            self.command_line.push_info(
                if count == 1 {
                    crate::t!("1 was filtered out.")
                } else {
                    crate::tf!("{count} were filtered out.", count = count)
                }
                .as_ref(),
            );
            self.refresh_properties();
        }
        StepInput::SelectionComplete(kept)
    }

    /// Keeps only block references in a completed selection when the active
    /// command asks for that (XCLIP), deselecting the rest and saying how many
    /// were ineligible.
    fn filter_block_reference_selection(&mut self, input: StepInput) -> StepInput {
        let StepInput::SelectionComplete(handles) = input else {
            return input;
        };
        let i = self.active_tab;
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.selection_keeps_block_references())
        {
            return StepInput::SelectionComplete(handles);
        }
        let (kept, dropped): (Vec<Handle>, Vec<Handle>) =
            handles.into_iter().partition(|h| self.is_block_reference(i, *h));
        for handle in &dropped {
            self.tabs[i].scene.deselect_entity(*handle);
        }
        if !dropped.is_empty() {
            let count = dropped.len();
            self.command_line.push_info(&if count == 1 {
                "1 was ineligible for clipping.".to_string()
            } else {
                format!("{count} were ineligible for clipping.")
            });
            self.refresh_properties();
        }
        StepInput::SelectionComplete(kept)
    }

    /// Drops locked point clouds from a completed selection when the active
    /// command would move them, saying which were locked and how many went.
    fn filter_locked_point_cloud_selection(&mut self, input: StepInput) -> StepInput {
        let StepInput::SelectionComplete(handles) = input else {
            return input;
        };
        let i = self.active_tab;
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.selection_drops_locked_point_clouds())
        {
            return StepInput::SelectionComplete(handles);
        }
        let (dropped, kept): (Vec<Handle>, Vec<Handle>) =
            handles.into_iter().partition(|h| self.is_locked_point_cloud_entity(i, *h));
        for handle in &dropped {
            self.tabs[i].scene.deselect_entity(*handle);
        }
        if !dropped.is_empty() {
            let count = dropped.len();
            self.command_line.push_info(&if count == 1 {
                crate::t!("1 point cloud is locked.").into_owned()
            } else {
                crate::tf!("{count} point clouds are locked.", count = count).into_owned()
            });
            self.command_line.push_info(&if count == 1 {
                crate::t!("1 was filtered out.").into_owned()
            } else {
                crate::tf!("{count} were filtered out.", count = count).into_owned()
            });
            self.refresh_properties();
        }
        StepInput::SelectionComplete(kept)
    }

    /// Drops locked-layer objects from a completed selection when the active
    /// command excludes them (`selection_entities_exclude_locked`), deselecting
    /// them and saying how many were on a locked layer.
    fn filter_locked_layer_selection(&mut self, input: StepInput) -> StepInput {
        let StepInput::SelectionComplete(handles) = input else {
            return input;
        };
        let i = self.active_tab;
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.selection_entities_exclude_locked())
        {
            return StepInput::SelectionComplete(handles);
        }
        let (dropped, kept): (Vec<Handle>, Vec<Handle>) = handles
            .into_iter()
            .partition(|handle| self.tabs[i].scene.is_layer_locked(*handle));
        for handle in &dropped {
            self.tabs[i].scene.deselect_entity(*handle);
        }
        if !dropped.is_empty() {
            self.report_locked_layer_skips(dropped.len());
            self.refresh_properties();
        }
        StepInput::SelectionComplete(kept)
    }

    /// `feed_command`, also reporting whether the step actually took the input.
    /// Only a `Text` token can come back unclaimed (`on_text_input` returning
    /// `None`), which is what lets the caller read it as something else — a
    /// typed distance, say — instead of guessing beforehand.
    pub(in crate::app) fn feed_command_consumed(&mut self, input: StepInput) -> (Task<Message>, bool) {
        self.feed_command_consumed_point(input, None)
    }

    pub(in crate::app) fn feed_command_consumed_point(
        &mut self,
        input: StepInput,
        checked: Option<crate::app::helpers::CheckedPoint>,
    ) -> (Task<Message>, bool) {
        // The command reads the drawing's units when it places or commits, so it
        // is handed them as they are at this input.
        self.push_insunits_to_cmd(self.active_tab);
        crate::entities::common::set_unit_context(
            crate::entities::common::UnitContext::from_header(&self.tabs[self.active_tab].scene.document.header),
        );
        // A command that takes associative dimensions only keeps just those:
        // the rest leave the selection and the count of what went is reported,
        // as the reference does while gathering.
        let input = self.filter_associative_dimension_selection(input);
        let input = self.filter_block_reference_selection(input);
        let input = self.filter_locked_point_cloud_selection(input);
        let input = self.filter_locked_layer_selection(input);
        // XCLIP / CLIP learn which chosen references carry a clip already.
        {
            let i = self.active_tab;
            let tab = &mut self.tabs[i];
            if let Some(command) = tab.active_cmd.as_mut() {
                let document = &tab.scene.document;
                command.inject_clipped(&|h| {
                    crate::scene::pick::xclip::filter_handle(document, h).is_some()
                });
            }
        }
        // Selection keywords (P / PREVIOUS, L / LAST) consume the token
        // before it reaches the command (#426).
        if let StepInput::Text(s) = &input {
            let kw_input = s.clone();
            if let Some(task) = self.try_selection_keyword(&kw_input) {
                return (task, true);
            }
        }
        let i = self.active_tab;
        let mut fed_source = crate::app::helpers::PointSource::Pointer;
        let default_start = matches!(&input, StepInput::Enter)
            && self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.enter_accepts_default_start());
        let input = if default_start {
            StepInput::Point(self.default_draw_start(i))
        } else {
            input
        };
        if let StepInput::Point(point) = &input {
            let checked = match checked.map(Ok).unwrap_or_else(|| self.point_context(i).check_world(
                *point, crate::app::helpers::PointSource::Control,
            )) {
                Ok(point) => point,
                Err(error) => return (self.reject_point_input(error), true),
            };
            fed_source = checked.source;
            // The offset of an active FROM completes it here, with this input's
            // source; its base was taken by an earlier point.
            if self.offset_base(i).is_some() {
                return (self.complete_point_helper(i, *point, checked.source), true);
            }
            if !self.command_point_allowed(i, *point, checked.source) {
                return (Task::none(), true);
            }
            // Typed / dynamic-input / headless points carry no snap, but the
            // accepted-snap list must stay index-parallel with the points the
            // command collects. Interactive picks record themselves in
            // the click handler and never reach here.
            if !self.record_accepted_snap(i, None, None, *point) {
                return (Task::none(), true);
            }
            self.set_accepted_point(i, *point);
            self.tabs[i].last_point_input = Some(checked);
            self.tabs[i].point_preview = None;
            self.tabs[i].point_angle_override = None;
            self.tabs[i].dyn_coord_relative_explicit = false;
            for field in &mut self.tabs[i].dyn_fields { field.buffer = None; }
            self.tabs[i].dyn_active = 0;
            self.dyn_user_reshaped = false;
            self.dyn_coord_absolute = false;
            self.reset_tracking_after_point();
            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.set_working_plane(checked.context.plane);
            }
            self.sync_dyn_fields();
        }
        if let StepInput::EntityPick(handle, point) = &input {
            if !self.dimension_acquisition_allowed(i, None) {
                return (Task::none(), true);
            }
            // A command that edits the object it picks refuses a locked-layer
            // object here, and the pick prompt stays up.
            if self.tabs[i].active_cmd.as_ref().is_some_and(|command| command.pick_edits_object())
                && self.reject_locked_edit(i, *handle)
            {
                return (Task::none(), true);
            }
            let solid_pick = matches!(
                self.tabs[i].scene.document.get_entity(*handle),
                Some(
                    codec::EntityType::Solid3D(_)
                        | codec::EntityType::Surface(_)
                        | codec::EntityType::Region(_)
                        | codec::EntityType::Body(_)
                )
            );
            let direction = if solid_pick {
                self.tabs[i]
                    .scene
                    .solid_planar_face_normal_at(*handle, *point)
            } else {
                self.tabs[i]
                    .scene
                    .document
                    .get_entity(*handle)
                    .and_then(crate::entities::curve::entity_curve)
                    .and_then(|curve| curve.plane.normal())
                    .map(glam::DVec3::from_array)
            };
            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.set_entity_pick_direction(direction);
            }
            if self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.inject_before_entity_pick())
            {
                if let Some(entity) = self.tabs[i].scene.document.get_entity(*handle).cloned() {
                    if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                        command.inject_picked_entity(entity);
                    }
                }
            }
        }
        if let StepInput::SelectionComplete(handles) = &input {
            // Locked-layer objects were already dropped (and reported) by
            // `filter_locked_layer_selection`.
            let entities = selection_entities(&self.tabs[i].scene, handles);
            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.inject_selection_entities(entities);
            }
        }
        if matches!(&input, StepInput::Point(_)) {
            self.refresh_command_point_pick_context(i);
        }
        let ctrl = self.ctrl_down;
        let shift = self.shift_down;
        let picked_handle = if let StepInput::EntityPick(h, _) = &input {
            Some(*h)
        } else {
            None
        };
        let is_escape = matches!(&input, StepInput::Escape);
        let keyed = matches!(&input, StepInput::Text(_) | StepInput::Enter);
        let result: Option<CmdResult> = {
            let tab = &mut self.tabs[i];
            let Some(cmd) = tab.active_cmd.as_mut() else {
                return (Task::none(), false);
            };
            cmd.set_ctrl(ctrl);
            cmd.set_shift(shift);
            match input {
                StepInput::Point(p) => Some(cmd.on_point(p)),
                StepInput::Text(s) => cmd.on_text_input(&s),
                StepInput::EntityPick(h, p) => Some(cmd.on_entity_pick_in_document(
                    h, p, &tab.scene.document, tab.scene.creation_annotation_multiplier(),
                )),
                StepInput::StructurePick(h, p) => Some(cmd.on_structure_pick(h, p)),
                StepInput::SelectionComplete(hs) => Some(cmd.on_selection_complete(hs)),
                StepInput::Tangent(o, p) => Some(cmd.on_tangent_point(o, p)),
                StepInput::EditorClosed(c) => Some(cmd.on_editor_closed(c)),
                StepInput::Enter => Some(cmd.on_enter()),
                StepInput::Escape => Some(cmd.on_escape()),
            }
        };
        if let Some(handle) = picked_handle {
            self.record_dimension_entity_points(i, None, handle, Vec::new());
        }
        self.sync_dimension_snaps(i);
        if is_escape {
            self.tabs[i].pending_pause_tokens = None;
        }
        match result {
            // A coordinate filter's combined point takes the source of the
            // input that completed it, not the pointer default of the router.
            Some(CmdResult::ReturnCheckedPoint(world)) => {
                (self.complete_point_helper(i, world, fed_source), true)
            }
            Some(r) => {
                let task = self.apply_cmd_result(r);
                // A point helper's boxes follow the stage the point just moved
                // it to (a filter's second stage), which the sync above, made
                // before the point was taken, could not see.
                if self.tabs[i].active_cmd.as_ref().is_some_and(|c| c.point_helper().is_some()) {
                    self.sync_dyn_fields();
                }
                // A keyword can move the step without the cursor moving
                // (PEDIT Next vertex): redraw its preview now (#1628).
                if keyed && self.active_tab == i {
                    self.refresh_active_cmd_preview(i);
                }
                (task, true)
            }
            None => (Task::none(), false),
        }
    }

    /// Process queued tokens buffered after a PAUSE (or `\`) until the queue is
    /// empty or another PAUSE / cancellation is encountered.
    pub(in crate::app) fn drain_pending_pause_tokens(&mut self, tab_idx: usize) -> Task<Message> {
        let Some(mut tokens) = self.tabs[tab_idx].pending_pause_tokens.take() else {
            return Task::none();
        };
        let mut tasks = Vec::new();
        while !tokens.is_empty() {
            if self.tabs[tab_idx].active_cmd.is_none() {
                // The command ended with input still queued: nothing reads the rest,
                // so it is recorded as unconsumed rather than dropped (CD1-022).
                self.command_line.unconsumed = tokens;
                break;
            }
            let token = tokens.remove(0);
            let trimmed = token.trim();
            if trimmed.eq_ignore_ascii_case("PAUSE") || trimmed == "\\" {
                self.tabs[tab_idx].pending_pause_tokens = Some(tokens);
                break;
            }
            if trimmed.is_empty()
                || trimmed.eq_ignore_ascii_case("ENTER")
                || trimmed.eq_ignore_ascii_case("RETURN")
                || trimmed == "\n"
            {
                tasks.push(self.feed_command(StepInput::Enter));
            } else if trimmed.eq_ignore_ascii_case("ESC")
                || trimmed.eq_ignore_ascii_case("ESCAPE")
                || trimmed.eq_ignore_ascii_case("CANCEL")
            {
                self.tabs[tab_idx].pending_pause_tokens = None;
                tasks.push(self.feed_command(StepInput::Escape));
                // The Escape ends the queue; what it leaves is recorded (CD1-022).
                self.command_line.unconsumed = tokens;
                break;
            } else {
                tasks.push(self.feed_active_cmd(&token));
            }
        }
        Task::batch(tasks)
    }

    /// Run one whole command-line string. A single word or an inline-argument
    /// command (`PDMODE 3`, `LAYER Walls`, `UCS Z 90` pasted as one line)
    /// dispatches as-is; for a multi-token line whose first word starts an
    /// interactive tool (`LINE 0,0 10,10`) the first word starts the tool and the
    /// remaining tokens are fed as points / option keywords, then the command is
    /// terminated as if Enter were pressed. Shared by the GUI command line and
    /// the headless automation feeder so both behave identically.
    pub(in crate::app) fn run_command_line(&mut self, cmd: &str) -> Task<Message> {
        self.run_command_line_streaming(cmd, true)
    }

    /// `run_command_line`, with the trailing Enter left off when `finish` is
    /// false: the line is one instalment and the tool stays at its next prompt
    /// for the following one. Only a plugin streaming a command feeds it that
    /// way; the command line and the automation feeder always finish.
    pub(in crate::app) fn run_command_line_streaming(&mut self, cmd: &str, finish: bool) -> Task<Message> {
        let i = self.active_tab;
        self.command_line.unconsumed.clear();
        let tokens: Vec<&str> = cmd.split_whitespace().collect();
        if tokens.len() <= 1 {
            return self.dispatch_command(cmd);
        }
        // A typed transparent command (`'ZOOM W`) runs whole at a running prompt,
        // as it does at the command line, and does not split into the prompt's tokens.
        if self.tabs[i].active_cmd.is_some() && self.is_typed_transparent(cmd) {
            return self.dispatch_command(cmd);
        }
        // Plugin commands parse their own inline arguments from the whole line
        // (e.g. `HC_PIPE 2B 2C 1.25 0.013`), so offer the full command to plugin
        // dispatch first. A built-in interactive tool matches only its bare name
        // (`LINE`), so the full line is not a plugin command and falls through to
        // the first-word + fed-tokens path below. (#162)
        if !self.suppress_plugin_dispatch && crate::plugin::try_dispatch(self, i, cmd) {
            self.tabs[i].last_cmd = Some(cmd.to_string());
            self.command_line.record_recent(cmd);
            let toks: Vec<String> = tokens.iter().map(|s| s.to_string()).collect();
            return self.finish_active_command(&toks, finish);
        }
        // A bare LAYER opens its option menu, so probing the verb alone would
        // take the rest of the line as menu answers. An alias of LAYER counts.
        let verb = self
            .resolve_alias(tokens[0])
            .unwrap_or_else(|| tokens[0].to_string());
        // Bare XREF opens the External References palette, so probing the
        // verb alone would open it (and refresh every entry) before the
        // argument form `XREF Reload A` runs.
        if verb.split_whitespace().next().is_some_and(|word| word.eq_ignore_ascii_case("LAYER"))
            || tokens[0].eq_ignore_ascii_case("BACKGROUND")
            || tokens[0].eq_ignore_ascii_case("COLORSCHEME")
            || tokens[0].eq_ignore_ascii_case("XREF")
            // `FIND <text> [REPLACE <text>]` and `FINDALL …` take their text in one line.
            || tokens[0].eq_ignore_ascii_case("FIND")
            || tokens[0].eq_ignore_ascii_case("FINDALL")
            // `VIEW WINDOW <name> <x1,y1> <x2,y2>` takes its arguments in one line.
            || tokens[0].eq_ignore_ascii_case("VIEW")
            // A bare OPEN, NEW, SAVEAS or SCRIPT opens a file dialog, so the
            // inline form is not probed with the bare verb first (CD1-010).
            || matches!(
                tokens[0].trim_start_matches('_').to_ascii_uppercase().as_str(),
                "OPEN" | "NEW" | "SAVEAS" | "SCRIPT" | "SCR"
            )
            // GRID, SNAP and ORTHO take their values inline (`SNAP 0.5`, `ORTHO ON`);
            // the bare word opens its prompt, which would take those values as answers.
            || matches!(
                tokens[0].trim_start_matches('_').to_ascii_uppercase().as_str(),
                "GRID" | "SNAP" | "ORTHO"
            )
            // `UCS ORIGIN 9 1/2,2` and the angle options take a value that may hold spaces.
            || (tokens[0].eq_ignore_ascii_case("UCS")
                && tokens.len() > 2
                && matches!(
                    tokens[1].to_ascii_uppercase().as_str(),
                    "ORIGIN" | "O" | "ORIGINW" | "Z" | "X" | "Y"
                ))
        {
            return self.dispatch_command(cmd);
        }
        // Close an earlier step first so only what the probe opens is dropped below.
        self.finish_pending_history(i);
        let start_task = self.dispatch_command(tokens[0]);
        if self.tabs[i].active_cmd.is_none() {
            // Not an interactive tool — an inline-argument command (`PDMODE 3`).
            // The bare word only probed it: a step it kept without changing
            // anything is not an undo step of its own.
            self.drop_unchanged_pending_history(i);
            return self.dispatch_command(cmd);
        }
        // The verb, then the rest of the line as the command line splits it (a
        // value such as `@9 1/2<0` stays whole, CD1-012).
        let tail = cmd
            .trim()
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim());
        let mut toks = vec![tokens[0].to_string()];
        toks.extend(prompt_entries(tail, false));
        let finish_task = self.finish_active_command(&toks, finish);
        Task::batch([start_task, finish_task])
    }

    /// Feed `tokens[1..]` to the active interactive command as points / option
    /// keywords, then terminate it as if Enter were pressed. No-op when no
    /// command is active.
    ///
    /// Two things happen when the tokens run out mid-way, both needed so a
    /// headless caller can tell what actually happened:
    ///
    /// * If the in-place text editor took over (the `TEXT` content step — the
    ///   command itself has already ended by then, `active_cmd` is `None`), the
    ///   remaining tokens are that text: they are typed into the editor and
    ///   committed, the same messages the control surface's `text_input` /
    ///   `text_commit` actions dispatch. Without this the tail of the line was
    ///   silently dropped and `TEXT 0,0 5 0 hi` created nothing at all.
    /// * Anything still left over was never claimed by any prompt; it is
    ///   recorded in [`CommandLine::unconsumed`] instead of vanishing.
    pub(in crate::app) fn finish_active_command(&mut self, tokens: &[String], finish: bool) -> Task<Message> {
        let i = self.active_tab;
        if self.tabs[i].active_cmd.is_none() {
            return Task::none();
        }
        self.last_point = None;
        self.snap_cycle = None;
        // An editor that is *already* open belongs to someone else (an earlier
        // line that stopped at the content step). Only the editor this line
        // opens by feeding its own tokens may be handed the tail.
        let editor_was_open = self.text_inline.is_some();
        let mut tasks = Vec::new();
        // First token is the command verb itself; prompts start consuming after it.
        let mut consumed = 1;
        let mut paused = false;
        for (idx, tok) in tokens[1..].iter().enumerate() {
            if self.tabs[i].active_cmd.is_none() {
                break;
            }
            let trimmed = tok.trim();
            if trimmed.eq_ignore_ascii_case("PAUSE") || trimmed == "\\" {
                let mut remainder: Vec<String> = tokens[1 + idx + 1..].to_vec();
                // The line still ends with an Enter; it waits behind the pause
                // instead of being dropped with it.
                if finish {
                    remainder.push("ENTER".to_string());
                }
                self.tabs[i].pending_pause_tokens = Some(remainder);
                consumed = tokens.len();
                paused = true;
                break;
            }
            tasks.push(self.feed_active_cmd(tok));
            consumed += 1;
        }
        if !editor_was_open && self.text_inline.is_some() && consumed < tokens.len() {
            // Fill the editor the same way `Message::TextInlineInput` does, then
            // commit *synchronously* so the outcome is observable: dispatching
            // `TextInlineOk` as a task would hide whether the entity was really
            // created, and the tail token would be counted as consumed either
            // way — the caller would have no way to tell "text created" from
            // "text silently dropped".
            if let Some(editor) = self.text_inline.as_mut() {
                editor.value = tokens[consumed..].join(" ");
            }
            let committed = self.text_inline_commit();
            tasks.push(self.post_editor_closed(committed));
            if committed {
                consumed = tokens.len();
                // `TEXT` repeats by design: on a committed string it re-arms for
                // the next line (`open_next_line`), which re-opens the editor. A
                // batch line is a complete unit, and leaving that repeat armed
                // would make the *next* line get eaten as the next text position,
                // so end the command here, exactly as Esc does in the GUI.
                tasks.push(Task::done(Message::CommandEscape));
            }
            // On a failed commit the tokens stay unconsumed (assigned below), so
            // the caller still sees the text it passed in.
        }
        if consumed < tokens.len() {
            self.command_line.unconsumed = tokens[consumed..].to_vec();
        }
        if !paused && finish {
            tasks.push(self.feed_command(StepInput::Enter));
        }
        Task::batch(tasks)
    }

    /// Classify one typed token into a [`StepInput`] and route it through the
    /// shared [`Self::feed_command`]. An object-pick step takes a hex handle; a
    /// coordinate is parsed (and, like the GUI command line, interpreted in the
    /// active UCS); anything else is an option keyword / value. Used by both the
    /// GUI command line and headless automation.
    /// Standard selection keywords at a "Select objects:" prompt (#426):
    /// P / PREVIOUS re-selects the set the last command worked on, and
    /// L / LAST selects the most recently created object in the current
    /// space. Returns `Some` when the token was consumed as a keyword.
    /// Handled centrally so every gathering command gets them for free.
    pub(in crate::app) fn try_selection_keyword(&mut self, text: &str) -> Option<Task<Message>> {
        let i = self.active_tab;
        let gathering = self.tabs[i]
            .active_cmd
            .as_ref()
            .map_or(false, |c| c.is_selection_gathering());
        if !gathering {
            return None;
        }
        // The word after G is the group name, whatever it spells.
        if std::mem::take(&mut self.select_group_pending) {
            return Some(self.select_group_members(i, text.trim()));
        }
        let kw = text.trim().to_ascii_uppercase();

        // Modes that arm the next gesture rather than selecting anything now.
        // Dragging normally decides window-vs-crossing from the direction the
        // corner travels; asking for one by name has to override that, and hold
        // the override until the box is finished. (#596)
        if let "W" | "WINDOW" | "C" | "CROSSING" = kw.as_str() {
            let crossing = matches!(kw.as_str(), "C" | "CROSSING");
            {
                let mut selection = self.tabs[i].scene.selection.borrow_mut();
                selection.gesture.box_crossing = crossing;
                selection.gesture.box_crossing_locked = true;
            }
            self.select_window = Some(SelectWindowPick {
                crossing: Some(crossing),
                auto_pick: false,
                first: None,
            });
            self.command_line.push_info("Specify first corner:");
            return Some(Task::none());
        }

        // BOX and AUto hand the sense back to the drag: a box runs as a window
        // or a crossing by the direction its corner travels. AutoCAD says
        // nothing for AUto; BOX asks for the first corner.
        if let "BOX" | "AU" | "AUTO" = kw.as_str() {
            self.tabs[i]
                .scene
                .selection
                .borrow_mut()
                .gesture
                .box_crossing_locked = false;
            self.select_window = Some(SelectWindowPick {
                crossing: None,
                auto_pick: kw != "BOX",
                first: None,
            });
            if kw == "BOX" {
                self.command_line.push_info("Specify first corner:");
            }
            return Some(Task::none());
        }

        // G: the next word is a group's name, and the group's objects are
        // selected at once.
        if let "G" | "GROUP" = kw.as_str() {
            self.select_group_pending = true;
            self.command_line.push_info("Enter group name:");
            return Some(Task::none());
        }

        // U steps back to the set before the last change. With nothing to step
        // back to the command gets the word and passes it over silently.
        if let "U" | "UNDO" = kw.as_str() {
            let previous = self.tabs[i]
                .active_cmd
                .as_mut()
                .and_then(|command| command.undo_selection_step())?;
            {
                let scene = &mut self.tabs[i].scene;
                scene.deselect_all();
                scene.select_entities(&previous);
            }
            self.refresh_properties();
            return Some(self.feed_command(StepInput::SelectionComplete(previous)));
        }

        // Whether a pick adds to the set or takes away from it, for the rest of
        // this selection. Mirrors PICKADD, which the pick paths already read.
        if let "R" | "REMOVE" | "A" | "ADD" = kw.as_str() {
            // AutoCAD prints nothing for R or A; the prompt changes instead.
            let adding = matches!(kw.as_str(), "A" | "ADD");
            self.select_remove_mode = !adding;
            if let Some(command) = self.tabs[i].active_cmd.as_mut() {
                command.set_selection_remove(!adding);
            }
            return Some(Task::none());
        }

        // Multiple: each pick from here on reports the selection's size, as
        // AutoCAD's count line does. AutoCAD prints nothing for the keyword itself.
        if let "M" | "MULTIPLE" = kw.as_str() {
            self.select_multiple = true;
            return Some(Task::none());
        }

        let add: Vec<Handle> = match kw.as_str() {
            // Every selectable object of the current space.
            "ALL" => self.tabs[i]
                .scene
                .entity_wires()
                .iter()
                .filter_map(|w| crate::scene::Scene::handle_from_wire_name(&w.source_name()))
                .collect(),
            // The previous set as it is now: objects erased or undone away, or
            // belonging to another space or hidden by a frozen/off layer, are
            // not brought back.
            "P" | "PREVIOUS" => self.tabs[i]
                .scene
                .selectable_now(&self.tabs[i].scene.prev_selection),
            // Highest handle among the selectable wires of the current space —
            // handles are handed out monotonically, so that is the most
            // recently created object.
            "L" | "LAST" => self.tabs[i]
                .scene
                .entity_wires()
                .iter()
                .filter_map(|w| crate::scene::Scene::handle_from_wire_name(&w.source_name()))
                .max_by_key(|h| h.value())
                .into_iter()
                .collect(),
            _ => return None,
        };
        if add.is_empty() {
            self.command_line.push_info(
                crate::t!(match kw.as_str() {
                    "P" | "PREVIOUS" => "No previous selection set.",
                    "ALL" => "Nothing to select.",
                    _ => "No last object.",
                })
                .as_ref(),
            );
            return Some(Task::none());
        }
        Some(self.add_found_and_complete(i, add))
    }

    /// The G keyword's second step: the members of the group `name` (any case)
    /// go into the selection as one set, the way a window does. A name that
    /// is no group selects nothing and is reported.
    fn select_group_members(&mut self, i: usize, name: &str) -> Task<Message> {
        let members = self.tabs[i]
            .scene
            .groups()
            .find(|group| group.name.eq_ignore_ascii_case(name))
            .map(|group| group.entities.clone());
        let Some(members) = members else {
            self.command_line
                .push_error(&format!("Group \"{name}\" not found."));
            return Task::none();
        };
        let add = self.tabs[i].scene.selectable_now(&members);
        self.add_found_and_complete(i, add)
    }

    /// Adds `handles` to the selection and completes the gather with the whole
    /// selection, printing AutoCAD's count of what was found.
    fn add_found_and_complete(&mut self, i: usize, handles: Vec<Handle>) -> Task<Message> {
        let removing = self.select_remove_mode;
        for h in &handles {
            if removing {
                self.tabs[i].scene.deselect_entity(*h);
            } else {
                self.tabs[i].scene.select_entity(*h, false);
            }
        }
        self.refresh_properties();
        self.push_selection_action_count(i, &handles, removing);
        let selected: Vec<Handle> = self.tabs[i]
            .scene
            .selected_entities()
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        self.feed_command(StepInput::SelectionComplete(selected))
    }

    /// AutoCAD's count line after one selection action at a Select objects
    /// prompt. `hits` are the objects the action found; `removing` says it takes
    /// them away (Remove, or Shift). Multiple keeps its running "N selected, N
    /// found". Otherwise "N found" for the first objects of a set, "N found, M
    /// total" once the set holds some, and "N found, K removed, M total" when
    /// objects leave it. An action that found nothing says nothing.
    pub(in crate::app) fn push_selection_action_count(
        &mut self,
        i: usize,
        hits: &[Handle],
        removing: bool,
    ) {
        let total = self.tabs[i].scene.selected.len();
        if self.select_multiple {
            self.command_line
                .push_info(&format!("{total} selected, {total} found"));
            return;
        }
        if hits.is_empty() {
            return;
        }
        if let Some(line) = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.selection_count_line(hits))
        {
            self.command_line.push_info(&line);
            return;
        }
        let before: std::collections::HashSet<Handle> = self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.selection_gather_set())
            .unwrap_or_default()
            .into_iter()
            .collect();
        let found = hits.len();
        let line = if removing {
            let removed = hits.iter().filter(|h| before.contains(h)).count();
            format!("{found} found, {removed} removed, {total} total")
        } else if before.is_empty() {
            format!("{found} found")
        } else {
            format!("{found} found, {total} total")
        };
        self.command_line.push_info(&line);
    }

    /// The owner of a typed point while a selection window waits for corners
    /// (W, C, BOX, AUto): the first typed corner is kept, the second completes
    /// the window with the box test a dragged window uses. For AUto a corner on
    /// an object picks it. `None` when no window is being given corners, so the
    /// point takes its usual path.
    pub(in crate::app) fn select_window_corner(
        &mut self,
        i: usize,
        world: glam::DVec3,
    ) -> Option<Task<Message>> {
        let pick = self.select_window?;
        let gathering = self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|command| command.is_selection_gathering());
        if !gathering {
            self.select_window = None;
            return None;
        }
        match pick.first {
            None => {
                if pick.auto_pick {
                    let owner = self.tabs[i]
                        .current_parametric_scope()
                        .owner_handle(&self.tabs[i].scene.document);
                    let picked = entity_at_typed_point(&self.tabs[i].scene.document, owner, world)
                        .filter(|&h| self.tabs[i].scene.passes_selection_filter(h));
                    if let Some(handle) = picked {
                        self.select_window = None;
                        return Some(self.add_found_and_complete(i, vec![handle]));
                    }
                }
                if let Some(pending) = self.select_window.as_mut() {
                    pending.first = Some(world);
                }
                self.command_line.push_info("Specify opposite corner:");
                Some(Task::none())
            }
            Some(first) => {
                self.select_window = None;
                let handles = self.window_selection_handles(i, first, world, pick.crossing);
                Some(self.add_found_and_complete(i, handles))
            }
        }
    }

    /// The objects a window between two world corners takes, by the same box test
    /// a dragged window uses. The corners are projected to the pane the box test
    /// reads. Inside a viewport the corners are model points, so the viewport's own
    /// camera and screen rectangle take them, as a pointed window does (CD1-017).
    /// Without a fixed sense, corners given right to left make a crossing, as
    /// dragging does.
    fn window_selection_handles(
        &self,
        i: usize,
        a: glam::DVec3,
        b: glam::DVec3,
        crossing: Option<bool>,
    ) -> Vec<Handle> {
        let canvas = self.tabs[i].scene.selection.borrow().view.vp_size;
        let (edit_cam, bounds) = match self.tabs[i].scene.viewport_edit_frame(canvas) {
            // The pointer path reads a viewport at the origin of its own rectangle.
            Some((cam, full)) => (Some(cam), iced::Rectangle::with_size(full.size())),
            None => (
                None,
                iced::Rectangle::with_size(iced::Size::new(canvas.0, canvas.1)),
            ),
        };
        let (view_rot, eye, _) = self.pick_view(i, &edit_cam, bounds);
        let pa = crate::scene::pick::hit_test::world_to_screen(a, view_rot, eye, bounds);
        let pb = crate::scene::pick::hit_test::world_to_screen(b, view_rot, eye, bounds);
        let crossing = crossing.unwrap_or(pb.x < pa.x);
        let (mut handles, _) =
            self.box_selection_handles(i, &edit_cam, bounds, pa, pb, crossing);
        handles.retain(|&h| self.tabs[i].scene.passes_selection_filter(h));
        handles
    }

    pub(in crate::app) fn feed_active_cmd(&mut self, token: &str) -> Task<Message> {
        let i = self.active_tab;
        // Script lifecycle tokens have the same meaning as the existing
        // queued-PAUSE feeder. Names and free prose still own their text.
        let point_step = self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
            !command.input_kind().wants_text() || command.point_step_accepts_keywords()
        });
        if point_step {
            match token.trim().to_ascii_uppercase().as_str() {
                "ESC" | "ESCAPE" | "^C" => return self.feed_command(StepInput::Escape),
                "" | "ENTER" => return self.feed_command(StepInput::Enter),
                _ => {}
            }
        }
        // Object-pick step: the token is a handle (as returned by `query`).
        if self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|c| c.needs_entity_pick())
        {
            // Option keywords take precedence over the handle reading —
            // "F"/"C"/"E" are valid hex, but during TRIM/EXTEND they are the
            // Fence/Crossing/Edge options (#336). Only an unconsumed token
            // falls through to the handle interpretation.
            let consumed = self.tabs[i]
                .active_cmd
                .as_mut()
                .and_then(|c| c.on_text_input(token));
            if let Some(r) = consumed {
                return self.apply_cmd_result(r);
            }
            let accepts_points = self.tabs[i]
                .active_cmd
                .as_ref()
                .is_some_and(|command| command.entity_pick_accepts_points());
            if accepts_points {
                let checked = match self.resolve_typed_point(i, token) {
                    Ok(point) => point,
                    Err(error) => return self.reject_point_input(error),
                };
                if let Some(checked) = checked {
                    let wcs = checked.world;
                    if self.command_point_allowed(i, wcs, checked.source) {
                        self.set_accepted_point(i, wcs);
                        self.push_ucs_to_cmd(i);
                        // A typed coordinate at an object prompt is a pick at
                        // that point, as in the reference.
                        let picks_entity = self.tabs[i]
                            .active_cmd
                            .as_ref()
                            .is_some_and(|command| command.typed_point_picks_entity());
                        if picks_entity {
                            let owner = self.tabs[i]
                                .current_parametric_scope()
                                .owner_handle(&self.tabs[i].scene.document);
                            let handle =
                                entity_at_typed_point(&self.tabs[i].scene.document, owner, wcs)
                                    .unwrap_or(Handle::NULL);
                            return self.feed_command(StepInput::EntityPick(handle, wcs));
                        }
                        return self.accept_checked_point(checked);
                    }
                    return Task::none();
                }
            }
            // A hex token names an object that must exist: a pick of a missing
            // handle, with a made-up point, is refused (CD1-007).
            if let Ok(v) = u64::from_str_radix(token.trim_start_matches("0x"), 16) {
                let handle = Handle::new(v);
                if self.tabs[i].scene.document.get_entity(handle).is_none() {
                    self.command_line
                        .push_error(&format!("No object with handle {}.", token.trim()));
                    return Task::none();
                }
                let pt = self.tabs[i]
                    .scene
                    .document
                    .get_entity(handle)
                    .map(|e| {
                        let bb = e.as_entity().bounding_box();
                        glam::Vec3::new(
                            ((bb.min.x + bb.max.x) * 0.5) as f32,
                            ((bb.min.y + bb.max.y) * 0.5) as f32,
                            0.0,
                        )
                    })
                    .unwrap_or(glam::Vec3::ZERO);
                return self.feed_command(StepInput::EntityPick(handle, pt.as_dvec3()));
            }
            self.command_line
                .push_error(crate::t!("Point or option keyword required.").as_ref());
            return Task::none();
        }
        // Keywords, distances and points fed here (option buttons, the
        // context menu, scripts) join the Recent Input list like typed ones.
        self.command_line.record_recent_input(token);
        // `<angle` modifies a point only; text and keyword steps own their token.
        if point_step {
            if let Some(task) = self.try_point_angle_override(token) {
                return task;
            }
        }
        if self.start_point_helper_token(i, token) {
            return Task::none();
        }
        let is_mtp = token.trim_start_matches('_').eq_ignore_ascii_case("MTP")
            || token.trim_start_matches('_').eq_ignore_ascii_case("M2P");
        if is_mtp {
            let is_point_step = !self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.input_kind().wants_text())
                .unwrap_or(true)
                || self.tabs[i]
                    .active_cmd
                    .as_ref()
                    .map(|c| c.point_step_accepts_keywords())
                    .unwrap_or(false);
            let not_entity_pick = !self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.needs_entity_pick())
                .unwrap_or(false);
            if is_point_step && not_entity_pick {
                self.start_mtp_modifier(i);
                return Task::none();
            }
        }
        // The command line's rule (`offers_text_first`): a text step reads the
        // token first, unless the token is a typed point the step takes. A
        // decimal comma at a value-only step is a decimal mark.
        if self.offers_text_first(i, token) {
            let (task, consumed) = self.feed_command_consumed(StepInput::Text(token.to_string()));
            if consumed {
                return task;
            }
        }
        let checked = match self.resolve_typed_point(i, token) {
            Ok(point) => point,
            Err(error) => return self.reject_point_input(error),
        };
        if let Some(checked) = checked {
            return self.accept_checked_point(checked);
        } else {
            // The step reads the token first: at a great many point prompts a
            // bare number is the step's own value, not a distance — ROTATE's
            // angle, SCALE's factor, CIRCLE's radius. Only a token no step
            // claims becomes direct distance entry, measured along the cursor
            // direction from the command's anchor.
            let (task, consumed) = self.feed_command_consumed(StepInput::Text(token.to_string()));
            if consumed {
                return task;
            }
            if let Some(distance) = self.try_direct_distance_entry(token) {
                return distance;
            }
            return self.reject_point_input("Expected valid coordinates, a value or an applicable command option.");
        }
    }

    /// Feed one line from a command script (.scr) into the command pipeline.
    ///
    /// If an interactive command is active, the line (or its tokens) is routed to
    /// the active command's prompts (e.g. coordinates or options). If no command
    /// is active, the line starts a new command (supporting both bare verbs and
    /// inline single-line commands).
    pub(in crate::app) fn feed_script_line(&mut self, line: &str) -> Task<Message> {
        self.with_non_interactive_input(|app| app.feed_script_line_inner(line))
    }

    pub(in crate::app) fn with_non_interactive_input<T>(
        &mut self,
        action: impl FnOnce(&mut Self) -> T,
    ) -> T {
        let previous = std::mem::replace(&mut self.non_interactive_input, true);
        let result = action(self);
        self.non_interactive_input = previous;
        result
    }

    fn feed_script_line_inner(&mut self, line: &str) -> Task<Message> {
        let i = self.active_tab;
        let trimmed = line.trim();

        // 1. Text editor currently open (e.g. TEXT command content step).
        if self.text_inline.is_some() {
            if let Some(editor) = self.text_inline.as_mut() {
                editor.value = line.to_string();
            }
            let committed = self.text_inline_commit();
            let task = self.post_editor_closed(committed);
            return if committed {
                Task::batch([task, Task::done(Message::CommandEscape)])
            } else {
                task
            };
        }

        // 2. Blank line submits Enter to the active command (or repeats last).
        if trimmed.is_empty() {
            if self.tabs[i].active_cmd.is_some() {
                return self.feed_command(StepInput::Enter);
            }
            // Same repeat the command line's empty Enter gives.
            if let Some(cmd) = self.tabs[i].last_cmd.clone() {
                return self.dispatch_command(&cmd);
            }
            return Task::none();
        }

        // 3. A command is currently active: route to its prompt handlers.
        if self.tabs[i].active_cmd.is_some() {
            if self.tabs[i]
                .active_cmd
                .as_ref()
                .map(|c| c.input_kind().is_free_text())
                .unwrap_or(false)
            {
                return self.feed_command(StepInput::Text(trimmed.to_string()));
            }

            // A typed transparent command runs whole, as at the command line.
            if self.is_typed_transparent(trimmed) {
                return self.dispatch_command(trimmed);
            }
            // The line is split as the command line splits it: a value such as
            // `@9 1/2<0` stays whole (CD1-012).
            let entries = prompt_entries(trimmed, false);
            let mut tasks = Vec::new();
            for tok in &entries {
                if self.tabs[i].active_cmd.is_none() {
                    // Preceding token finished the active command; remaining tokens start a new one.
                    tasks.push(self.run_command_line(tok));
                } else {
                    tasks.push(self.feed_active_cmd(tok));
                }
            }
            return Task::batch(tasks);
        }

        // 4. No command is active: run as top-level command.
        self.run_command_line(trimmed)
    }
}

/// The entries a typed line feeds to a running command's prompts, split the way
/// the command line splits it (CD1-012). A line that reads as one value stays one
/// entry, read as the command line reads it: a coordinate (`@9 1/2<0`) as typed,
/// a length or an expression (`9 1/2`, `5 + 3`) as its value text. Any other line
/// splits on its spaces. A free-text prompt takes the line whole.
pub(in crate::app) fn prompt_entries(raw: &str, free_text: bool) -> Vec<String> {
    if free_text {
        return vec![raw.to_string()];
    }
    let words: Vec<String> = raw.split_whitespace().map(String::from).collect();
    if words.len() <= 1 {
        return words;
    }
    if crate::app::helpers::parse_coord(raw).is_some() {
        return vec![raw.trim().to_string()];
    }
    if crate::entities::common::parse_typed_length(raw).is_some()
        || crate::app::expr_eval::eval_number(raw).is_some()
    {
        return vec![crate::app::expr_eval::typed_scalar_text(raw)];
    }
    words
}

#[cfg(test)]
mod prompt_line_tests {
    use crate::app::test_outcome::{refused};
    use super::*;
    use crate::command::StepInput;
    use glam::DVec3;

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        app
    }

    fn active(app: &OpenCADStudio) -> Option<&'static str> {
        app.tabs[app.active_tab].active_cmd.as_deref().map(|cmd| cmd.name())
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    /// A hex token at an object prompt names an object that must exist (CD1-007).
    #[test]
    fn a_pick_of_a_missing_handle_is_refused_and_the_prompt_stays() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("TRIM"));
        assert_eq!(active(&app), Some("TRIM"));

        let _ = app.feed_active_cmd("DEAD");
        assert!(history(&app).contains("No object with handle DEAD."), "{}", history(&app));
        assert_eq!(active(&app), Some("TRIM"));

        let _ = app.feed_active_cmd("ZZ");
        assert!(history(&app).contains("Point or option keyword required."), "{}", history(&app));
        assert_eq!(active(&app), Some("TRIM"));
    }

    /// A line that reads as one value stays one entry in a script, as at the
    /// command line: `@9 1/2<0` is one polar point, not two tokens (CD1-012).
    #[test]
    fn a_script_line_with_one_value_is_read_whole() {
        let mut app = fresh();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        let _ = app.feed_script_line("@9 1/2<0");
        let _ = app.feed_script_line("");
        let end = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Line(line) => Some(line.end),
                _ => None,
            })
            .last()
            .expect("the line was drawn");
        assert!((end.x - 9.5).abs() < 1e-9 && end.y.abs() < 1e-9, "end at {end:?}");
    }

    /// The queued words a finished command leaves are recorded, not dropped (CD1-022).
    #[test]
    fn queued_words_after_an_escape_are_recorded_as_unconsumed() {
        let mut app = fresh();
        let i = app.active_tab;
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        app.tabs[i].pending_pause_tokens =
            Some(vec!["ESC".to_string(), "5,5".to_string(), "7,7".to_string()]);
        let _ = app.drain_pending_pause_tokens(i);
        assert_eq!(active(&app), None);
        assert_eq!(app.command_line.unconsumed, vec!["5,5", "7,7"]);
    }

    /// The flow of a dash form that finishes early records its extra words (CD1-022).
    #[test]
    fn extra_words_after_a_dash_flow_finishes_are_recorded() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("-UNITS 2 4 1 2 0 N EXTRA"));
        assert_eq!(active(&app), None);
        assert_eq!(app.command_line.unconsumed, vec!["EXTRA"]);
    }

    /// A keyword the prompt does not offer is refused with its own message, and the
    /// prompt stays for the next answer (CD1-006).
    #[test]
    fn an_unknown_option_keyword_is_refused_and_the_prompt_stays() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("TCASE"));
        assert_eq!(active(&app), Some("TCASE"));
        let _ = app.update(crate::app::Message::CommandInput("Q".into()));
        let _ = app.update(crate::app::Message::CommandSubmit);
        assert!(history(&app).contains("Invalid option keyword."), "{}", history(&app));
        assert_eq!(active(&app), Some("TCASE"));
    }

    /// `OPEN missing.dwg` names a file to open, so the inline form runs and no
    /// unknown-command line appears (CD1-010).
    #[test]
    fn open_with_a_path_runs_its_inline_form_and_names_no_unknown_command() {
        let mut app = fresh();
        refused(&mut app, "OPEN: cannot open \"missing.dwg\"", |a| a.run_command_line("OPEN missing.dwg"));
        assert!(!history(&app).contains("Unknown command"), "{}", history(&app));
        assert!(history(&app).contains("missing.dwg"), "{}", history(&app));
    }

    /// A path prompt takes the whole typed line, so a path with spaces is read whole
    /// (CD1-011).
    #[test]
    fn a_cuiimport_path_with_spaces_is_read_whole() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.dispatch_command("CUIIMPORT"));
        let kind = app.tabs[app.active_tab].active_cmd.as_ref().map(|cmd| cmd.input_kind());
        assert!(matches!(kind, Some(crate::command::InputKind::FreeText)), "the path prompt takes the whole line");
        let _ = app.update(crate::app::Message::CommandInput("C:\\My Files\\no-such-file.cui".into()));
        let _ = app.update(crate::app::Message::CommandSubmit);
        assert!(
            history(&app).contains("cannot read \"C:\\My Files\\no-such-file.cui\""),
            "{}",
            history(&app)
        );
    }
}

/// The selection AREA reads (X1-026): a solid carries its area and where it
/// came from, the kernel's or the display mesh's.
#[cfg(test)]
mod selection_area_tests {
    use super::selection_entities;
    use crate::app::OpenCADStudio;
    use crate::scene::model::mesh_model::SurfaceAreaSource;
    use crate::scene::model::solid_model::area_fixtures::nurbs_wall;

    #[test]
    fn a_selected_solid_carries_its_area_and_where_it_came_from() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let run = app.automation_op(r#"{"op":"run","cmd":"SPHERE 0,0,0 3"}"#);
        assert_eq!(run["ok"], true, "{run}");
        let i = app.active_tab;
        let solid = app.tabs[i]
            .scene
            .document
            .entities()
            .find(|e| matches!(e, codec::EntityType::Solid3D(_) | codec::EntityType::Body(_)))
            .map(|e| e.common().handle)
            .expect("the sphere command makes a solid");

        let exact = selection_entities(&app.tabs[i].scene, &[solid]);
        let (area, source) = exact[0].surface_area.expect("a solid has an area");
        assert_eq!(source, SurfaceAreaSource::Kernel);
        let expected = 36.0 * std::f64::consts::PI;
        assert!((area - expected).abs() <= 1e-9 * expected, "{area}");

        let body = nurbs_wall();
        let scene = &mut app.tabs[i].scene;
        let (display, _, _) = scene.prepare_solid_model_display(solid, &body).expect("a display");
        scene.solid_models.insert(solid, body);
        scene.meshes.insert(solid, display);
        let approximate = selection_entities(&app.tabs[i].scene, &[solid]);
        let (_, source) = approximate[0].surface_area.expect("a solid has an area");
        assert_eq!(source, SurfaceAreaSource::DisplayMesh(Some("NURBS surface")));
    }
}
