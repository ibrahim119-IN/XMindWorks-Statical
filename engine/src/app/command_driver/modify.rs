#[cfg(test)]
use crate::app::test_outcome::{reply_ok, succeeds};
use super::*;

impl OpenCADStudio {
    pub(super) fn handle_lengthen_entity(&mut self, handle: Handle, pick_pt: glam::DVec3, mode: crate::modules::draw::modify::lengthen::LenMode) -> Option<Task<Message>> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return Some(Task::none());
        }
        use crate::modules::draw::modify::lengthen::lengthen_entity;
        let result = self.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .and_then(|e| lengthen_entity(e, pick_pt.as_vec3(), &mode));
        match result {
            Some(new_entity) => {
                let label = self.history_label_from_active_cmd(i, "LENGTHEN");
                self.push_undo_snapshot(i, label);
                self.tabs[i].scene.erase_entities(&[handle]);
                self.tabs[i].scene.add_entity(new_entity);
                self.tabs[i].dirty = true;
                self.command_line
                    .push_output(crate::t!("LENGTHEN: applied.").as_ref());
                self.refresh_properties();
            }
            None => {
                self.command_line
                    .push_error(crate::t!("LENGTHEN: entity type not supported.").as_ref());
            }
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        None
    }

    pub(super) fn handle_divide_entity(&mut self, handle: Handle, n: usize, marker: Option<crate::command::CurveMarker>) {
        let i = self.active_tab;
        use crate::modules::draw::inquiry::divide::divide_entity;
        let pts = self.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .map(|e| divide_entity(e, n, marker.as_ref()))
            .unwrap_or_default();
        let count = pts.len();
        if count > 0 {
            self.push_undo_snapshot(i, "DIVIDE");
            let layer = self.tabs[i].active_layer.clone();
            for mut p in pts {
                p.as_entity_mut().set_layer(layer.clone());
                self.tabs[i].scene.add_entity(p);
            }
            self.tabs[i].dirty = true;
            self.command_line.push_output(
                crate::tf!("DIVIDE: {count} marker(s) placed.", count = count).as_ref(),
            );
        } else {
            self.command_line.push_error(
                crate::t!("DIVIDE: nothing placed; the object cannot be divided.").as_ref(),
            );
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
    }

    pub(super) fn handle_measure_entity(&mut self, result: CmdResult) {
        let i = self.active_tab;
        let CmdResult::MeasureEntity {
            handle,
            segment_length,
            pick_point,
            marker,
        } = result
        else {
            unreachable!("router only routes the matching variant");
        };
        use crate::modules::draw::inquiry::divide::measure_entity;
        let pts = self.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .map(|e| measure_entity(e, segment_length, pick_point, marker.as_ref()))
            .unwrap_or_default();
        let count = pts.len();
        if count > 0 {
            self.push_undo_snapshot(i, "MEASURE");
            let layer = self.tabs[i].active_layer.clone();
            for mut p in pts {
                p.as_entity_mut().set_layer(layer.clone());
                self.tabs[i].scene.add_entity(p);
            }
            self.tabs[i].dirty = true;
            self.command_line.push_output(
                crate::tf!("MEASURE: {count} marker(s) placed.", count = count).as_ref(),
            );
        } else {
            self.command_line.push_error(
                crate::t!("MEASURE: nothing placed; the object cannot be measured.").as_ref(),
            );
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
    }

    pub(super) fn handle_pedit_op(&mut self, handle: Handle, op: crate::modules::draw::modify::pedit::PeditOp) -> Task<Message> {
        let i = self.active_tab;
        self.apply_pedit_result(i, handle, op)
    }

    pub(super) fn handle_join_to_source(&mut self, source: Handle, handles: Vec<Handle>) -> Option<Task<Message>> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, source) {
            return Some(Task::none());
        }
        let candidate_count = handles.iter().filter(|handle| **handle != source).count();
        let mut unlocked: Vec<Handle> = handles
            .iter()
            .copied()
            .filter(|handle| *handle != source)
            .collect();
        self.retain_unlocked_targets(i, &mut unlocked);
        let joined = self.tabs[i]
            .scene
            .document
            .get_entity(source)
            .and_then(|entity| {
                let candidates: Vec<_> = unlocked
                    .iter()
                    .filter_map(|handle| {
                        self.tabs[i]
                            .scene
                            .document
                            .get_entity(*handle)
                            .map(|entity| (*handle, entity))
                    })
                    .collect();
                crate::modules::draw::modify::join::join_to_source(entity, &candidates)
            });
        if let Some((replacement, consumed)) = joined {
            self.push_undo_snapshot(i, "JOIN");
            if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(source) {
                *entity = replacement;
            }
            self.tabs[i].scene.erase_entities(&consumed);
            self.tabs[i].scene.refresh_fill_model(source);
            self.tabs[i]
                .scene
                .bump_entities(&[(source, crate::scene::ChangeKind::Modified)]);
            self.tabs[i].dirty = true;
            let cannot = candidate_count.saturating_sub(consumed.len());
            let summary = if cannot == 0 {
                format!("JOIN: {} objects joined.", consumed.len())
            } else {
                format!(
                    "JOIN: {} objects joined; {cannot} cannot be joined.",
                    consumed.len()
                )
            };
            self.command_line.push_output(&summary);
            self.refresh_properties();
        } else {
            self.command_line.push_info(&format!(
                "JOIN: {candidate_count} objects cannot be joined to source."
            ));
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        None
    }

    pub(super) fn handle_join_entities(&mut self, handles: Vec<Handle>) -> Option<Task<Message>> {
        let i = self.active_tab;
        if let Some(handle) = handles
            .iter()
            .find(|handle| self.tabs[i].scene.is_layer_locked(**handle))
        {
            self.reject_locked_edit(i, *handle);
            return Some(Task::none());
        }
        use crate::modules::draw::modify::join::join_selection;
        let pairs: Vec<_> = handles
            .iter()
            .filter_map(|&h| self.tabs[i].scene.document.get_entity(h).map(|e| (h, e)))
            .collect();
        let pedit = self.tabs[i].active_cmd.as_ref().is_some_and(|command| command.name() == "PEDIT");
        match join_selection(&pairs, pedit) {
            Some((to_remove, merged)) => {
                let polyline = matches!(merged.as_slice(),
                    [codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_) | codec::EntityType::Polyline3D(_)]);
                let label = self.history_label_from_active_cmd(i, "JOIN");
                self.push_undo_snapshot(i, label);
                self.tabs[i].scene.erase_entities(&to_remove);
                let count_in = to_remove.len();
                let cannot = handles.len().saturating_sub(count_in);
                for e in merged {
                    self.tabs[i].scene.add_entity(e);
                }
                self.tabs[i].dirty = true;
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.restore_pre_cmd_tangent();
                let mut summary = if polyline {
                    format!("JOIN: {count_in} objects converted to 1 polyline")
                } else {
                    format!("JOIN: {count_in} objects joined")
                };
                if cannot > 0 {
                    summary.push_str(&format!("; {cannot} cannot be joined"));
                }
                summary.push('.');
                self.command_line.push_output(&summary);
                self.refresh_properties();
            }
            None => {
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.restore_pre_cmd_tangent();
                self.command_line.push_error(&format!("JOIN: {} objects cannot be joined.", handles.len()));
            }
        }
        None
    }

    pub(super) fn handle_break_entity(&mut self, handle: Handle, p1: glam::DVec3, p2: glam::DVec3) -> Option<Task<Message>> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return Some(Task::none());
        }
        use crate::modules::draw::modify::break_cmd::break_entity;
        let replacement = self.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .and_then(|e| break_entity(e, p1, p2));
        match replacement {
            Some(frags) => {
                let unchanged = frags.len() == 1
                    && self.tabs[i].scene.document.get_entity(handle).is_some_and(
                        |original| {
                            let mut fragment = frags[0].clone();
                            fragment.common_mut().handle = handle;
                            &fragment == original
                        },
                    );
                if unchanged {
                    self.tabs[i].active_cmd = None;
                    self.tabs[i].snap_result = None;
                    self.tabs[i].scene.clear_preview_wire();
                    self.restore_pre_cmd_tangent();
                    self.command_line.push_output("BREAK: no geometry changed.");
                    return Some(Task::none());
                }
                let label = self.history_label_from_active_cmd(i, "BREAK");
                self.push_undo_snapshot(i, label);
                let count = frags.len();
                let owner = self.tabs[i]
                    .scene
                    .document
                    .get_entity(handle)
                    .map(|entity| entity.common().owner_handle);
                let mut fragments = frags.into_iter();
                if let Some(mut first) = fragments.next() {
                    first.common_mut().handle = handle;
                    self.tabs[i].scene.update_entity(first);
                    for mut fragment in fragments {
                        fragment.common_mut().handle = Handle::NULL;
                        if let Some(owner) = owner {
                            fragment.common_mut().owner_handle = owner;
                        }
                        self.tabs[i].scene.add_entity(fragment);
                    }
                } else {
                    self.tabs[i].scene.erase_entities(&[handle]);
                }
                self.tabs[i].dirty = true;
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.restore_pre_cmd_tangent();
                self.command_line
                    .push_output(crate::tf!("BREAK: {} fragment(s).", count).as_ref());
                self.refresh_properties();
            }
            None => {
                self.tabs[i].active_cmd = None;
                self.tabs[i].snap_result = None;
                self.tabs[i].scene.clear_preview_wire();
                self.restore_pre_cmd_tangent();
                let planar_refusal = matches!(
                    self.tabs[i].scene.document.get_entity(handle),
                    Some(codec::EntityType::Spline(_))
                );
                if planar_refusal {
                    self.command_line.push_error(
                        crate::t!(
                            "BREAK: this spline does not lie in one plane, so it cannot be broken exactly; nothing changed."
                        )
                        .as_ref(),
                    );
                } else {
                    self.command_line
                        .push_error(crate::t!("BREAK: entity type not supported.").as_ref());
                }
            }
        }
        None
    }


    /// One pick of HATCHEDIT's Pick points or Remove loop: the hatch changes at once and the
    /// command keeps asking. The run's first change opens its undo step, and the step closes when
    /// the run ends, so the whole run is one undo step. A refused pick changes nothing.
    fn apply_hatchedit_loop_pick(
        &mut self,
        i: usize,
        handle: Handle,
        operation: crate::command::HatchEditOperation,
    ) {
        use crate::command::HatchEditOperation;
        let mut paths = match self.tabs[i].scene.document.get_entity(handle) {
            Some(codec::EntityType::Hatch(hatch)) => hatch.paths.clone(),
            _ => return,
        };
        match operation {
            HatchEditOperation::AddLoops(loops) => {
                let available = loops.iter().all(|path| {
                    !path.boundary_handles.is_empty()
                        && path.boundary_handles.iter().all(|source| {
                            self.tabs[i].scene.document.get_entity(*source).is_some()
                        })
                });
                if !available {
                    self.command_line.push_error(
                        "HATCHEDIT: associated boundary is no longer available.",
                    );
                    return;
                }
                let same_sources = |a: &[Handle], b: &[Handle]| {
                    a.len() == b.len() && a.iter().all(|handle| b.contains(handle))
                };
                let mut added = 0;
                for path in loops {
                    let known = paths.iter().any(|existing| {
                        same_sources(&existing.boundary_handles, &path.boundary_handles)
                    });
                    if !known {
                        paths.push(path);
                        added += 1;
                    }
                }
                if added == 0 {
                    self.command_line.push_error(
                        "HATCHEDIT: that loop is already a boundary of the hatch.",
                    );
                    return;
                }
            }
            HatchEditOperation::RemoveLoopAt { point, pick } => {
                let Some(index) = self.hatchedit_loop_under_pick(i, handle, point, pick) else {
                    self.command_line.push_error(
                        "HATCHEDIT: pick a point on a boundary loop to remove it.",
                    );
                    return;
                };
                if paths.len() == 1 {
                    self.command_line.push_error(
                        "HATCHEDIT: a hatch keeps at least one boundary loop.",
                    );
                    return;
                }
                paths.remove(index);
            }
            _ => return,
        }
        if let Err(limit) = crate::scene::renest_loop_flags(&mut paths) {
            self.command_line
                .push_error(&crate::scene::chord_limit_message("HATCHEDIT", &limit));
            return;
        }
        if self.tabs[i].history.pending.is_none() {
            self.push_undo_snapshot(i, "HATCHEDIT");
        }
        self.tabs[i].scene.set_hatch_loops(handle, paths);
        self.tabs[i].dirty = true;
        self.tabs[i]
            .scene
            .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
        if let Some(prompt) = self.tabs[i].active_cmd.as_ref().map(|command| command.prompt()) {
            self.command_line.push_info(&prompt);
        }
    }

    /// The loop a Remove loop pick lies on: the nearest loop within the view's pick aperture.
    /// The aperture is the viewport's pick box, converted to the hatch plane at the pick point, and
    /// the distance is measured on the exact source curves. Without a view there is no aperture.
    fn hatchedit_loop_under_pick(
        &self,
        i: usize,
        handle: Handle,
        point: glam::DVec3,
        pick: Option<crate::command::PointPickContext>,
    ) -> Option<usize> {
        let context = pick?;
        let plane = self.hatchedit_plane(i, handle);
        let project = |world: glam::DVec3| {
            crate::scene::pick::hit_test::world_to_screen(
                world,
                context.view,
                context.eye,
                context.bounds,
            )
        };
        let at = project(point);
        let along = project(point + plane.x);
        let pixels_per_unit = (along.x - at.x).hypot(along.y - at.y) as f64;
        if !(pixels_per_unit.is_finite() && pixels_per_unit > 0.0) {
            return None;
        }
        let tolerance = context.aperture_px as f64 / pixels_per_unit;
        let local = plane.to_local(point);
        let paths = match self.tabs[i].scene.document.get_entity(handle) {
            Some(codec::EntityType::Hatch(hatch)) => &hatch.paths,
            _ => return None,
        };
        let mut best: Option<(usize, f64)> = None;
        for (index, path) in paths.iter().enumerate() {
            let distance = path
                .edges
                .iter()
                .filter_map(crate::entities::hatch::edge_curve)
                .map(|curve| {
                    kernel::geom2d::containment::distance_to(&curve, [local.x, local.y])
                })
                .fold(f64::INFINITY, f64::min);
            if distance.is_finite()
                && distance <= tolerance
                && best.map_or(true, |(_, best_distance)| distance < best_distance)
            {
                best = Some((index, distance));
            }
        }
        best.map(|(index, _)| index)
    }

    /// The plane HATCHEDIT reads its boundary picks on: the hatch's own plane, or the current
    /// UCS when the hatch is no longer there.
    fn hatchedit_plane(&self, i: usize, handle: Handle) -> crate::command::WorkingPlane {
        match self.tabs[i].scene.document.get_entity(handle) {
            Some(codec::EntityType::Hatch(h)) => {
                let storage = crate::entities::curve::ocs_plane(h.normal, h.elevation);
                crate::command::WorkingPlane::new(
                    glam::DVec3::from_array(storage.origin),
                    glam::DVec3::from_array(storage.x_axis),
                    glam::DVec3::from_array(storage.y_axis),
                )
            }
            _ => self.tabs[i].ucs_xform().working_plane(),
        }
    }

    pub(super) fn handle_hatchedit_apply(&mut self, result: CmdResult) -> Option<Task<Message>> {
        let i = self.active_tab;
        let CmdResult::HatcheditApply {
            handle,
            name,
            scale,
            angle,
            operation,
        } = result
        else {
            unreachable!("router only routes the matching variant");
        };
        if self.reject_locked_edit(i, handle) {
            return Some(Task::none());
        }
        if !matches!(
            self.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::Hatch(_))
        ) {
            self.command_line
                .push_error(crate::t!("HATCHEDIT: hatch entity not found.").as_ref());
        } else {
            use crate::command::{CadCommand, HatchEditOperation};
            // Pick points and Remove loop change the hatch at each pick and keep asking.
            if matches!(
                &operation,
                HatchEditOperation::AddLoops(_) | HatchEditOperation::RemoveLoopAt { .. }
            ) {
                self.apply_hatchedit_loop_pick(i, handle, operation);
                return Some(Task::none());
            }
            if matches!(&operation, HatchEditOperation::BeginAssociate) {
                let associative = matches!(self.tabs[i].scene.document.get_entity(handle),Some(codec::EntityType::Hatch(h)) if h.is_associative);
                if associative {
                    self.command_line
                        .push_info("HATCHEDIT: hatch is already associative.");
                    self.tabs[i].active_cmd = None;
                } else {
                    let plane = self.hatchedit_plane(i, handle);
                    let mut sources = match self.tabs[i].scene.boundary_sources_on_plane(plane, 1e-6) {
                        Ok(sources) => sources,
                        Err(limit) => {
                            self.command_line.push_error(&crate::scene::chord_limit_message(
                                "HATCHEDIT",
                                &limit,
                            ));
                            return Some(Task::none());
                        }
                    };
                    sources.remove(&handle);
                    let command=crate::modules::draw::draw::hatchedit::HatcheditCommand::for_association(handle,name,scale,angle,plane,sources);
                    self.tabs[i].scene.deselect_all();
                    self.command_line.push_info(&command.prompt());
                    self.tabs[i].active_cmd = Some(Box::new(command));
                }
                return Some(Task::none());
            }
            if matches!(&operation, HatchEditOperation::BeginAddLoops) {
                let plane = self.hatchedit_plane(i, handle);
                let mut sources = match self.tabs[i].scene.boundary_sources_on_plane(plane, 1e-6) {
                    Ok(sources) => sources,
                    Err(limit) => {
                        self.command_line.push_error(&crate::scene::chord_limit_message(
                            "HATCHEDIT",
                            &limit,
                        ));
                        return Some(Task::none());
                    }
                };
                sources.remove(&handle);
                // The hatch stays selected: the Hatch Editor shows for the whole run.
                let command=crate::modules::draw::draw::hatchedit::HatcheditCommand::for_add_loops(handle,name,scale,angle,plane,sources);
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
                return Some(Task::none());
            }
            if let HatchEditOperation::DrawOrderBoundary { above } = &operation {
                let references: Vec<_> =
                    match self.tabs[i].scene.document.get_entity(handle) {
                        Some(codec::EntityType::Hatch(h)) => h
                            .paths
                            .iter()
                            .flat_map(|p| p.boundary_handles.iter())
                            .filter(|h| {
                                self.tabs[i].scene.document.get_entity(**h).is_some()
                            })
                            .map(|h| format!("{:X}", h.value()))
                            .collect(),
                        _ => Vec::new(),
                    };
                self.tabs[i].active_cmd = None;
                if references.is_empty() {
                    self.command_line
                        .push_info("HATCHEDIT: no associated boundary objects.");
                    return Some(Task::none());
                }
                self.tabs[i].scene.deselect_all();
                self.tabs[i].scene.select_entity(handle, false);
                let command = format!(
                    "DRAWORDER {} {}",
                    if *above { "ABOVE" } else { "UNDER" },
                    references.join(" ")
                );
                return Some(self.dispatch_view(&command, i).unwrap_or_else(Task::none));
            }
            if matches!(
                &operation,
                HatchEditOperation::DrawOrderFront | HatchEditOperation::DrawOrderBack
            ) {
                let command = if matches!(&operation, HatchEditOperation::DrawOrderFront) {
                    "DRAWORDER FRONT"
                } else {
                    "DRAWORDER BACK"
                };
                self.tabs[i].scene.deselect_all();
                self.tabs[i].scene.select_entity(handle, false);
                self.tabs[i].active_cmd = None;
                return Some(self.dispatch_view(command, i).unwrap_or_else(Task::none));
            }
            // A HATCHEDIT that leaves the hatch as it was leaves no undo step.
            let before = self.tabs[i].scene.document.get_entity(handle).cloned();
            let mut unchanged = false;
            self.push_undo_snapshot(i, "HATCHEDIT");
            match operation {
                HatchEditOperation::Appearance {
                    color,
                    layer,
                    transparency,
                } => {
                    let layer = layer.map(|name| {
                        if name == "." {
                            self.tabs[i].active_layer.clone()
                        } else {
                            name
                        }
                    });
                    if layer.as_ref().is_some_and(|name| {
                        self.tabs[i].scene.document.layers.get(name).is_none()
                    }) {
                        self.discard_last_undo_entry(i);
                        self.command_line.push_error("HATCHEDIT: layer not found.");
                        return Some(Task::none());
                    }
                    if let Some(entity) = self.tabs[i].scene.document.get_entity_mut(handle)
                    {
                        let common = entity.common_mut();
                        if let Some(value) = color {
                            common.color = value;
                            common.color_name = None;
                            common.color_book_handle = None;
                        }
                        if let Some(value) = layer {
                            common.layer = value;
                        }
                        if let Some(value) = transparency {
                            common.transparency = value;
                        }
                    }
                    self.tabs[i]
                        .scene
                        .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                    self.refresh_properties();
                }
                HatchEditOperation::Update {
                    origin,
                    store_origin,
                    disassociate,
                    style,
                    annotative,
                } => {
                    if store_origin {
                        if let Some((x, y)) = origin {
                            if !self.tabs[i].scene.document.set_hatch_origin([x, y]) {
                                self.discard_last_undo_entry(i);
                                self.command_line
                                    .push_error("HATCHEDIT: cannot store default origin.");
                                return Some(Task::none());
                            }
                        }
                    }
                    if let Some(codec::EntityType::Hatch(hatch)) =
                        self.tabs[i].scene.document.get_entity_mut(handle)
                    {
                        crate::modules::draw::draw::hatchedit::apply_pattern_edit(
                            hatch, &name, scale, angle,
                        );
                        if let Some((x, y)) = origin {
                            hatch.set_pattern_origin(codec::types::Vector2::new(x, y));
                        }
                        if disassociate {
                            for path in &mut hatch.paths {
                                path.boundary_handles.clear();
                            }
                            hatch.is_associative = false;
                        }
                        if let Some(style) = style {
                            hatch.style = style;
                        }
                    }
                    if let Some(value) = annotative {
                        crate::scene::annotative::set_entity_annotative(
                            &mut self.tabs[i].scene.document,
                            handle,
                            value,
                        );
                        if value {
                            if let Some(scale_handle) =
                                self.tabs[i].scene.creation_annotation_scale_handle()
                            {
                                crate::scene::annotative::create_annotation_context(
                                    &mut self.tabs[i].scene.document,
                                    handle,
                                    scale_handle,
                                );
                            }
                        }
                    }
                    // The fill is rebuilt from the edited hatch, so the style and the
                    // pattern settings show in the render as they do in the document.
                    self.tabs[i].scene.refresh_fill_model(handle);
                    // Values that already match change nothing: the step goes.
                    unchanged = !store_origin
                        && annotative.is_none()
                        && self.tabs[i].scene.document.get_entity(handle) == before.as_ref();
                    if unchanged {
                        self.discard_last_undo_entry(i);
                    }
                    self.tabs[i]
                        .scene
                        .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                }
                HatchEditOperation::AddBoundaries(handles) => {
                    // A refused add leaves the hatch, history and revision as they were.
                    match self.tabs[i]
                        .scene
                        .add_hatch_boundary_objects(handle, &handles)
                    {
                        Ok((_, skipped)) => {
                            let note = crate::scene::skipped_objects_message(&skipped);
                            if !note.is_empty() {
                                self.command_line.push_info(&note);
                            }
                        }
                        Err(message) => {
                            self.discard_last_undo_entry(i);
                            self.command_line.push_error(&message);
                            return Some(Task::none());
                        }
                    }
                    self.tabs[i]
                        .scene
                        .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                }
                HatchEditOperation::RemoveBoundaries(handles) => {
                    if let Err(message) = self.tabs[i]
                        .scene
                        .remove_hatch_boundary_handles(handle, &handles)
                    {
                        self.discard_last_undo_entry(i);
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                    self.tabs[i]
                        .scene
                        .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                }
                HatchEditOperation::AssociatePaths(paths) => {
                    if paths.is_empty()
                        || paths.iter().any(|path| {
                            path.boundary_handles.is_empty()
                                || path.boundary_handles.iter().any(|source| {
                                    self.tabs[i]
                                        .scene
                                        .document
                                        .get_entity(*source)
                                        .is_none()
                                })
                        })
                    {
                        self.discard_last_undo_entry(i);
                        self.command_line.push_error(
                            "HATCHEDIT: associated boundary is no longer available.",
                        );
                        return Some(Task::none());
                    }
                    self.tabs[i].scene.replace_hatch_association(handle, paths);
                }
                HatchEditOperation::RecreateBoundary { associate, region } => {
                    let source = self.tabs[i].scene.document.get_entity(handle).cloned();
                    if let Some(codec::EntityType::Hatch(source)) = source {
                        let storage = crate::entities::curve::ocs_plane(
                            source.normal,
                            source.elevation,
                        );
                        let plane = crate::command::WorkingPlane::new(
                            glam::DVec3::from_array(storage.origin),
                            glam::DVec3::from_array(storage.x_axis),
                            glam::DVec3::from_array(storage.y_axis),
                        );
                        let (entities, path_groups) = if region {
                            let loops = source
                                .paths
                                .iter()
                                .map(|path| {
                                    path.edges
                                        .iter()
                                        .map(crate::entities::hatch::edge_curve)
                                        .collect::<Option<Vec<_>>>()
                                })
                                .collect::<Option<Vec<_>>>();
                            let Some(loops) = loops.filter(|loops| {
                                !loops.is_empty()
                                    && loops.iter().all(|ring| !ring.is_empty())
                            }) else {
                                self.discard_last_undo_entry(i);
                                self.command_line.push_error(
                                    "HATCHEDIT: boundary cannot form a region.",
                                );
                                return Some(Task::none());
                            };
                            let contained = loops
                                .iter()
                                .enumerate()
                                .map(|(inner, ring)| {
                                    let seed = ring[0].point_at(0.0);
                                    loops
                                        .iter()
                                        .enumerate()
                                        .map(|(outer, boundary)| {
                                            inner != outer
                                                && kernel::geom2d::contains(
                                                    boundary,
                                                    seed,
                                                    kernel::geom2d::Tolerance::new(1e-6),
                                                )
                                        })
                                        .collect::<Vec<_>>()
                                })
                                .collect::<Vec<_>>();
                            let depths = contained
                                .iter()
                                .map(|row| row.iter().filter(|inside| **inside).count())
                                .collect::<Vec<_>>();
                            let groups = depths
                                .iter()
                                .enumerate()
                                .filter(|(_, depth)| **depth % 2 == 0)
                                .map(|(outer, depth)| {
                                    let mut indices = vec![outer];
                                    indices.extend((0..loops.len()).filter(|inner| {
                                        depths[*inner] == *depth + 1
                                            && contained[*inner][outer]
                                    }));
                                    indices
                                })
                                .collect::<Vec<_>>();
                            let entities = groups
                                .iter()
                                .map(|indices| {
                                    let profiles = indices
                                        .iter()
                                        .map(|index| loops[*index].clone())
                                        .collect::<Vec<_>>();
                                    crate::scene::model::presspull_model::region_from_loops(
                                        &profiles, plane,
                                    )
                                })
                                .collect::<Option<Vec<_>>>();
                            let Some(entities) = entities else {
                                self.discard_last_undo_entry(i);
                                self.command_line.push_error(
                                    "HATCHEDIT: boundary cannot form a region.",
                                );
                                return Some(Task::none());
                            };
                            (entities, groups)
                        } else {
                            let entities = match crate::scene::hatch_boundary_polylines(&source, plane) {
                                Ok(Some(entities)) => entities,
                                Ok(None) => {
                                    self.discard_last_undo_entry(i);
                                    self.command_line.push_error(
                                        "HATCHEDIT: boundary cannot form a polyline.",
                                    );
                                    return Some(Task::none());
                                }
                                Err(limit) => {
                                    self.discard_last_undo_entry(i);
                                    self.command_line.push_error(
                                        &crate::scene::chord_limit_message("HATCHEDIT", &limit),
                                    );
                                    return Some(Task::none());
                                }
                            };
                            let groups =
                                (0..entities.len()).map(|index| vec![index]).collect();
                            (entities, groups)
                        };
                        let mut path_handles = vec![None; source.paths.len()];
                        for (entity, paths) in entities.into_iter().zip(path_groups) {
                            if let Some(boundary) = self.commit_entity_handle(entity) {
                                for path in paths {
                                    if let Some(slot) = path_handles.get_mut(path) {
                                        *slot = Some(boundary);
                                    }
                                }
                            }
                        }
                        if associate {
                            if let Some(codec::EntityType::Hatch(hatch)) =
                                self.tabs[i].scene.document.get_entity_mut(handle)
                            {
                                for (path, boundary) in
                                    hatch.paths.iter_mut().zip(path_handles.iter().copied())
                                {
                                    if let Some(boundary) = boundary {
                                        path.boundary_handles = vec![boundary];
                                    }
                                }
                                hatch.is_associative =
                                    path_handles.iter().all(Option::is_some);
                            }
                        }
                        self.tabs[i]
                            .scene
                            .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                    }
                }
                HatchEditOperation::Gradient { kind, invert, angle, centred } => {
                    if let Some(codec::EntityType::Hatch(hatch)) =
                        self.tabs[i].scene.document.get_entity_mut(handle)
                    {
                        hatch.gradient_color.name = kind.dxf_name(invert).to_string();
                        hatch.gradient_color.angle = angle;
                        hatch.gradient_color.shift = if centred { 0.0 } else { 1.0 };
                        hatch.pattern_angle = angle;
                    }
                    // The fill is rebuilt from the edited hatch, as the pattern edits are.
                    self.tabs[i].scene.refresh_fill_model(handle);
                    self.tabs[i]
                        .scene
                        .bump_entities(&[(handle, crate::scene::ChangeKind::Modified)]);
                }
                HatchEditOperation::Separate => {
                    let source = self.tabs[i].scene.document.get_entity(handle).cloned();
                    if let Some(codec::EntityType::Hatch(hatch)) = source {
                        let groups = match crate::scene::separated_hatch_path_groups(&hatch) {
                            Ok(groups) => groups,
                            Err(limit) => {
                                self.command_line.push_error(
                                    &crate::scene::chord_limit_message("HATCHEDIT", &limit),
                                );
                                return Some(Task::none());
                            }
                        };
                        if groups.len() > 1 {
                            for paths in groups {
                                let mut separated = hatch.clone();
                                separated.common.handle = codec::Handle::NULL;
                                separated.paths = paths;
                                separated.is_associative = separated
                                    .paths
                                    .iter()
                                    .any(|path| !path.boundary_handles.is_empty());
                                self.tabs[i]
                                    .scene
                                    .add_entity(codec::EntityType::Hatch(separated));
                            }
                            self.tabs[i].scene.erase_entities(&[handle]);
                        } else {
                            unchanged = true;
                            self.discard_last_undo_entry(i);
                            self.command_line
                                .push_info("HATCHEDIT: the hatch is one area; nothing to separate");
                        }
                    }
                }
                HatchEditOperation::DrawOrderFront
                | HatchEditOperation::DrawOrderBack
                | HatchEditOperation::DrawOrderBoundary { .. }
                | HatchEditOperation::BeginAssociate
                | HatchEditOperation::BeginAddLoops
                | HatchEditOperation::AddLoops(_)
                | HatchEditOperation::RemoveLoopAt { .. } => unreachable!(),
            }
            if !unchanged {
                self.tabs[i].dirty = true;
            }
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        None
    }

    fn apply_pedit_result(
        &mut self,
        tab: usize,
        handle: Handle,
        op: crate::modules::draw::modify::pedit::PeditOp,
    ) -> Task<Message> {
        use crate::modules::draw::modify::pedit::{apply_pedit, convert_to_polyline, PeditOp};

        if !matches!(
            &op,
            PeditOp::Multiple(_, _) | PeditOp::JoinSelection(_, _, _)
        ) && self.reject_locked_edit(tab, handle)
        {
            return Task::none();
        }
        match &op {
            PeditOp::JoinSelection(handles, fuzz, kind) => {
                let mut available = handles
                    .iter()
                    .filter_map(|handle| {
                        if self.tabs[tab].scene.is_layer_locked(*handle) {
                            return None;
                        }
                        self.tabs[tab]
                            .scene
                            .document
                            .get_entity(*handle)
                            .cloned()
                            .map(|entity| (*handle, entity))
                    })
                    .collect::<Vec<_>>();
                let connector_distance =
                    crate::modules::draw::modify::pedit::selection_connector_distance(
                        &available, *fuzz,
                    );
                let mut changes = Vec::new();
                let mut skipped = 0usize;
                while !available.is_empty() {
                    let (source_handle, source) = available.remove(0);
                    let candidates = available
                        .iter()
                        .map(|(handle, entity)| (*handle, entity))
                        .collect::<Vec<_>>();
                    if let Some((mut result, consumed)) =
                        crate::modules::draw::modify::pedit::join_selection_extend(
                            &source,
                            &candidates,
                            *fuzz,
                            *kind,
                            connector_distance,
                        )
                    {
                        *result.common_mut() = source.common().clone();
                        available.retain(|(handle, _)| !consumed.contains(handle));
                        changes.push((source_handle, result, consumed));
                    } else {
                        skipped += 1;
                    }
                }
                if !changes.is_empty() {
                    self.push_undo_snapshot(tab, "PEDIT");
                    // Every group's consumed objects leave in one erase. A consumed object
                    // is never the source of another group (a source leaves the candidates
                    // when it is picked), so the updates below do not depend on the order.
                    let consumed_all: Vec<Handle> = changes
                        .iter()
                        .flat_map(|(_, _, consumed)| consumed.iter().copied())
                        .collect();
                    self.tabs[tab].scene.erase_entities(&consumed_all);
                    for (source, replacement, consumed) in changes {
                        self.tabs[tab].scene.update_entity(replacement.clone());
                        if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                            for old in consumed {
                                command.on_entity_replaced(old, &[source]);
                            }
                            command.inject_picked_entity(replacement);
                        }
                    }
                    if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                        command.on_pedit_applied();
                    }
                    self.tabs[tab].dirty = true;
                    self.refresh_properties();
                }
                if skipped > 0 {
                    self.command_line.push_output(&format!("PEDIT: {skipped} object(s) cannot be joined."));
                }
            }
            PeditOp::Multiple(handles, operation) => {
                let locked = handles
                    .iter()
                    .filter(|handle| self.tabs[tab].scene.is_layer_locked(**handle))
                    .count();
                self.report_locked_layer_skips(locked);
                let mut applied_handles = Vec::new();
                if matches!(operation.as_ref(), PeditOp::ConvertToPolyline) {
                    let replacements: Vec<_> = handles
                        .iter()
                        .filter(|handle| !self.tabs[tab].scene.is_layer_locked(**handle))
                        .filter_map(|handle| {
                            let original = self.tabs[tab].scene.document.get_entity(*handle)?;
                            convert_to_polyline(original)
                                .map(|replacement| (*handle, replacement))
                        })
                        .collect();
                    if replacements.is_empty() {
                        self.command_line.push_error(
                            crate::t!(
                                "PEDIT: none of the selected objects can be converted to a polyline."
                            )
                            .as_ref(),
                        );
                        return Task::none();
                    }
                    let any_spline = handles.iter().any(|handle| {
                        matches!(
                            self.tabs[tab].scene.document.get_entity(*handle),
                            Some(codec::EntityType::Spline(_))
                        )
                    });
                    self.push_undo_snapshot(tab, "PEDIT");
                    // Every converted object leaves in one erase, then the polylines
                    // are added in the same order (one undo step, as before).
                    let replaced: Vec<Handle> =
                        replacements.iter().map(|(handle, _)| *handle).collect();
                    self.tabs[tab].scene.erase_entities(&replaced);
                    for (handle, replacement) in replacements {
                        let new_handle = self.tabs[tab].scene.add_entity(replacement);
                        if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                            command.on_entity_replaced(handle, &[new_handle]);
                        }
                        applied_handles.push(new_handle);
                    }
                    if any_spline {
                        self.command_line.push_output(&format!(
                            "PEDIT: the polyline approximates the spline at precision {}.",
                            crate::modules::draw::modify::pedit::SPLINE_TO_POLYLINE_PRECISION
                        ));
                    }
                } else {
                    let mut replacements = Vec::new();
                    let mut identity_before_images = Vec::new();
                    for handle in handles {
                        if self.tabs[tab].scene.is_layer_locked(*handle) {
                            continue;
                        }
                        let Some(original) = self.tabs[tab]
                            .scene
                            .document
                            .get_entity(*handle)
                            .cloned()
                        else {
                            continue;
                        };
                        if matches!(operation.as_ref(), PeditOp::Spline { .. }) {
                            if let Some(reason) =
                                crate::modules::draw::modify::pedit::spline_refusal(&original)
                            {
                                self.command_line.push_error(crate::t!(reason).as_ref());
                                return Task::none();
                            }
                        }
                        if let Some(reason) =
                            crate::modules::draw::modify::pedit::fit_refusal(&original, operation.as_ref())
                        {
                            self.command_line.push_error(crate::t!(reason).as_ref());
                            return Task::none();
                        }
                        let mut replacement = original.clone();
                        if !apply_pedit(&mut replacement, operation) {
                            continue;
                        }
                        if replacement.common().handle != *handle {
                            self.command_line
                                .push_error("PEDIT: selected entity identity changed.");
                            return Task::none();
                        }
                        if matches!(
                            &original,
                            codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_)
                        ) {
                            let mut identity_before = original;
                            if codec::entities::ensure_path_identity(&mut identity_before).is_none()
                            {
                                self.command_line.push_error(
                                    "PEDIT: durable path identity is unavailable for a selected polyline.",
                                );
                                return Task::none();
                            }
                            identity_before_images
                                .push((*handle, std::sync::Arc::new(identity_before)));
                        }
                        applied_handles.push(*handle);
                        replacements.push(replacement);
                    }
                    if replacements.is_empty() {
                        self.command_line.push_error(
                            crate::t!("PEDIT: none of the selected objects take this option.")
                                .as_ref(),
                        );
                        return Task::none();
                    }
                    let topology_before: Vec<_> = identity_before_images
                        .iter()
                        .map(|(handle, before)| (*handle, before.as_ref().clone()))
                        .collect();
                    if let Err(error) = self.apply_checked_entity_updates_with_before_images(
                        tab,
                        "PEDIT",
                        replacements,
                        identity_before_images,
                    ) {
                        self.command_line.push_error(&format!("PEDIT: {error}"));
                        return Task::none();
                    }
                    for (handle, before) in topology_before {
                        let after = self.tabs[tab].scene.document.get_entity(handle).cloned();
                        if let Some(after) = after {
                            self.remap_path_ui_refs(tab, handle, &before, &after);
                        }
                    }
                }
                for updated_handle in applied_handles {
                    let updated = self.tabs[tab]
                        .scene
                        .document
                        .get_entity(updated_handle)
                        .cloned();
                    if let (Some(command), Some(entity)) =
                        (self.tabs[tab].active_cmd.as_mut(), updated)
                    {
                        command.inject_picked_entity(entity);
                    }
                }
                if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                    command.on_pedit_applied();
                }
                self.tabs[tab].dirty = true;
                self.refresh_properties();
            }
            PeditOp::VertexRange { first, last, split } => {
                // A range edit does not regenerate a spline-fit polyline's curve from its
                // frame yet, so it is refused rather than leaving the curve stale.
                if matches!(
                    self.tabs[tab].scene.document.get_entity(handle),
                    Some(codec::EntityType::Polyline2D(p)) if p.flags.is_spline_fit()
                ) {
                    self.command_line.push_error(
                        "PEDIT: a spline-fit polyline's vertex range cannot be edited yet; nothing changed.",
                    );
                    return Task::none();
                }
                let pieces = self.tabs[tab]
                    .scene
                    .document
                    .get_entity(handle)
                    .and_then(|entity| {
                        crate::modules::draw::modify::pedit::edit_vertex_range(
                            entity, *first, *last, *split,
                        )
                    });
                if let Some(mut pieces) = pieces {
                    let source = pieces.remove(0);
                    if !split {
                        let Some(before) = self.tabs[tab]
                            .scene
                            .document
                            .get_entity(handle)
                            .cloned()
                        else {
                            self.command_line.push_error("PEDIT: selected entity no longer exists.");
                            return Task::none();
                        };
                        let mut replacement = source;
                        if let Err(error) = codec::entities::reconcile_path_replacement(
                            &before,
                            &mut replacement,
                        ) {
                            self.command_line.push_error(&format!("PEDIT: {error}"));
                            return Task::none();
                        }
                        let mut identity_before = before.clone();
                        if matches!(
                            &identity_before,
                            codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_)
                        ) && codec::entities::ensure_path_identity(&mut identity_before).is_none()
                        {
                            self.command_line.push_error("PEDIT: path identity baseline is malformed.");
                            return Task::none();
                        }
                        match self.apply_checked_entity_updates_with_before_images(
                            tab,
                            "PEDIT",
                            vec![replacement],
                            vec![(handle, std::sync::Arc::new(identity_before))],
                        ) {
                            Ok(()) => {
                                let updated = self.tabs[tab].scene.document.get_entity(handle).cloned();
                                if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                                    if let Some(entity) = updated {
                                        command.inject_picked_entity(entity);
                                    }
                                    command.on_pedit_applied();
                                }
                                self.refresh_properties();
                            }
                            Err(error) => self.command_line.push_error(&format!("PEDIT: {error}")),
                        }
                    } else {
                        let Some(before) = self.tabs[tab]
                            .scene
                            .document
                            .get_entity(handle)
                            .cloned()
                        else {
                            self.command_line
                                .push_error("PEDIT: selected entity no longer exists.");
                            return Task::none();
                        };
                        let mut identity_before = before.clone();
                        if matches!(&identity_before, codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_))
                            && codec::entities::ensure_path_identity(&mut identity_before).is_none()
                        {
                            self.command_line.push_error(
                                "PEDIT: path identity baseline is malformed.",
                            );
                            return Task::none();
                        }
                        let path_app_id_handle = self.tabs[tab]
                            .scene
                            .document
                            .app_ids
                            .get(codec::entities::PATH_ID_XDATA_APPLICATION)
                            .map(|app_id| app_id.handle.value());
                        let mut children = pieces;
                        for child in &mut children {
                            child.common_mut().handle = Handle::NULL;
                            if let codec::EntityType::Polyline3D(polyline) = child {
                                polyline.seqend_handle = None;
                                for vertex in &mut polyline.vertices {
                                    vertex.handle = Handle::NULL;
                                }
                            }
                            if let Some(path_app_id_handle) = path_app_id_handle {
                                child
                                    .common_mut()
                                    .extended_data
                                    .raw_dwg_eed
                                    .retain(|(app_id_handle, _)| {
                                        *app_id_handle != path_app_id_handle
                                    });
                            }
                            child
                                .common_mut()
                                .extended_data
                                .remove_record(codec::entities::PATH_ID_XDATA_APPLICATION);
                            if matches!(child, codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_))
                                && codec::entities::ensure_path_identity(child).is_none()
                            {
                                self.command_line.push_error(
                                    "PEDIT: split child path identity is unavailable.",
                                );
                                return Task::none();
                            }
                        }

                        match self.apply_checked_entity_updates_and_additions_with_before_images(
                            tab,
                            "PEDIT",
                            vec![source],
                            vec![(handle, std::sync::Arc::new(identity_before))],
                            children,
                        ) {
                            Ok(()) => {
                                let updated = self.tabs[tab]
                                    .scene
                                    .document
                                    .get_entity(handle)
                                    .cloned();
                                if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                                    if let Some(entity) = updated {
                                        command.inject_picked_entity(entity);
                                    }
                                    command.on_pedit_applied();
                                }
                                self.refresh_properties();
                            }
                            Err(error) => {
                                self.command_line.push_error(&format!("PEDIT: {error}"));
                            }
                        }
                    }
                } else {
                    self.command_line.push_error("PEDIT: invalid vertex range.");
                }
            }
            PeditOp::ConvertToPolyline => {
                let from_spline = matches!(
                    self.tabs[tab].scene.document.get_entity(handle),
                    Some(codec::EntityType::Spline(_))
                );
                let converted = self.tabs[tab]
                    .scene
                    .document
                    .get_entity(handle)
                    .and_then(convert_to_polyline);
                match converted {
                    Some(polyline) => {
                        let task = self
                            .apply_cmd_result(CmdResult::ReplaceEntity(handle, vec![polyline]));
                        if from_spline {
                            self.command_line.push_output(&format!(
                                "PEDIT: the polyline approximates the spline at precision {}.",
                                crate::modules::draw::modify::pedit::SPLINE_TO_POLYLINE_PRECISION
                            ));
                        }
                        return task;
                    }
                    None => self
                        .command_line
                        .push_error(crate::t!("PEDIT: cannot convert this entity.").as_ref()),
                }
            }
            _ => {
                let Some(source) = self.tabs[tab]
                    .scene
                    .document
                    .get_entity(handle)
                    .cloned()
                else {
                    self.command_line.push_error("PEDIT: selected entity no longer exists.");
                    return Task::none();
                };
                if source.common().handle != handle {
                    self.command_line.push_error("PEDIT: selected entity identity changed.");
                    return Task::none();
                }

                let mut identified_source = source.clone();
                let source_is_path = matches!(
                    &identified_source,
                    codec::EntityType::LwPolyline(_) | codec::EntityType::Polyline2D(_)
                );
                let target_vertex = match &op {
                    PeditOp::EditVertex { index, .. } if source_is_path => {
                        if codec::entities::ensure_path_identity(&mut identified_source).is_none() {
                            self.command_line.push_error(
                                "PEDIT: durable vertex identity is unavailable for this polyline.",
                            );
                            return Task::none();
                        }
                        let Some(reference) = codec::entities::path_reference(
                            &identified_source,
                            codec::entities::PathSubentityKind::Vertex,
                            *index,
                        ) else {
                            self.command_line.push_error("PEDIT: vertex target is out of range.");
                            return Task::none();
                        };
                        let Some(resolved) =
                            codec::entities::resolve_path_reference(&identified_source, reference)
                        else {
                            self.command_line.push_error("PEDIT: vertex target is invalidated.");
                            return Task::none();
                        };
                        if resolved != *index {
                            self.command_line.push_error("PEDIT: vertex ordinal changed during selection.");
                            return Task::none();
                        }
                        Some((reference, resolved))
                    }
                    _ => None,
                };

                if matches!(&op, PeditOp::Spline { .. }) {
                    if let Some(reason) =
                        crate::modules::draw::modify::pedit::spline_refusal(&identified_source)
                    {
                        self.command_line.push_error(crate::t!(reason).as_ref());
                        return Task::none();
                    }
                }
                if let Some(reason) = crate::modules::draw::modify::pedit::fit_refusal(&identified_source, &op) {
                    self.command_line.push_error(crate::t!(reason).as_ref());
                    return Task::none();
                }
                let mut candidate = identified_source.clone();
                if !apply_pedit(&mut candidate, &op) {
                    self.command_line.push_error(
                        crate::t!("PEDIT: operation not applicable to this entity.").as_ref(),
                    );
                    return Task::none();
                }

                let remap = match &op {
                    PeditOp::EditVertex {
                        index,
                        insert: true,
                        ..
                    } if source_is_path => codec::entities::insert_vertex_identity_remap(
                        &identified_source,
                        &mut candidate,
                        *index,
                    )
                    .map(Some),
                    _ if source_is_path => codec::entities::reconcile_path_replacement(
                        &identified_source,
                        &mut candidate,
                    ),
                    _ => Ok(None),
                };
                let remap = match remap {
                    Ok(remap) => remap,
                    Err(error) => {
                        self.command_line
                            .push_error(&format!("PEDIT: {error}"));
                        return Task::none();
                    }
                };
                if let (Some((reference, old_index)), Some(remap)) = (target_vertex, remap.as_ref()) {
                    if !matches!(
                        remap.vertices.get(old_index),
                        Some(codec::entities::PathRefOutcome::Mapped { id, .. })
                            if *id == reference.id
                    ) {
                        self.command_line.push_error("PEDIT: vertex target was invalidated.");
                        return Task::none();
                    }
                }

                let remap_before = identified_source.clone();
                match self.apply_checked_entity_updates_with_before_images(
                    tab,
                    "PEDIT",
                    vec![candidate],
                    vec![(handle, std::sync::Arc::new(identified_source))],
                ) {
                    Ok(()) => {
                        let updated = self.tabs[tab].scene.document.get_entity(handle).cloned();
                        if let Some(after) = updated.as_ref() {
                            self.remap_path_ui_refs(tab, handle, &remap_before, after);
                        }
                        if let Some(command) = self.tabs[tab].active_cmd.as_mut() {
                            if let Some(entity) = updated {
                                command.inject_picked_entity(entity);
                            }
                            command.on_pedit_applied();
                        }
                        self.refresh_properties();
                    }
                    Err(error) => {
                        self.command_line.push_error(&format!("PEDIT: {error}"));
                    }
                }
            }
        }
        if let Some(prompt) = self.tabs[tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
        {
            self.command_line.push_info(&prompt);
        }
        Task::none()
    }
}

#[cfg(test)]
mod pedit_insert_identity_tests {
    use super::*;
    use crate::scene::parametric_constraints::{
        ConstraintKind, ParametricRef, ParametricScope,
    };
    use codec::entities::{
        CenterLineAssociation, CenterLineSource, CenterLineSourceKind, CenterMarkAssociation,
        CenterMarkSource, CenterMarkSourceKind, Dimension, DimensionAligned, Line, LwPolyline,
        LwVertex,
    };
    use codec::types::{Vector2, Vector3};

    fn source_polyline() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        polyline.vertices = (0..6)
            .map(|index| {
                let mut vertex = LwVertex::new(Vector2::new(index as f64, 0.0));
                vertex.vertex_id = 31 + index;
                vertex
            })
            .collect();
        // Give the centre mark a real curved segment later in the same path.
        polyline.vertices[3].bulge = 1.0;
        polyline
    }

    #[test]
    fn pedit_insert_allocates_identity_and_remaps_consumed_references() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let tab = app.active_tab;

        let mut source = codec::EntityType::LwPolyline(source_polyline());
        codec::entities::ensure_path_identity(&mut source)
            .expect("fixture polyline identity should initialize");
        let polyline = app.tabs[tab].scene.add_entity(source);
        let source_entity = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        let untouched_segment_ref = codec::entities::path_reference(
            source_entity,
            codec::entities::PathSubentityKind::Segment,
            1,
        )
        .expect("fixture segment identity");
        let split_segment_ref = codec::entities::path_reference(
            source_entity,
            codec::entities::PathSubentityKind::Segment,
            0,
        )
        .expect("fixture split segment identity");
        let stable_vertex_ref = codec::entities::path_reference(
            source_entity,
            codec::entities::PathSubentityKind::Vertex,
            1,
        )
        .expect("fixture vertex identity");
        let original_vertex_ids: Vec<_> = match app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap()
        {
            codec::EntityType::LwPolyline(polyline) => {
                polyline.vertices.iter().map(|vertex| vertex.vertex_id).collect()
            }
            other => panic!("expected LWPOLYLINE, got {other:?}"),
        };

        let dimension = app.tabs[tab].scene.add_entity(codec::EntityType::Dimension(
            Dimension::Aligned(DimensionAligned::new(
                Vector3::new(1.0, 0.0, 0.0),
                Vector3::new(2.0, 0.0, 0.0),
            )),
        ));
        app.tabs[tab]
            .scene
            .attach_dimension_association_sources(
                dimension,
                vec![
                    Some(crate::command::DimensionAssociationSource::explicit(
                        polyline, 1, 0.0,
                    )),
                    Some(crate::command::DimensionAssociationSource::explicit(
                        polyline, 2, 1.0,
                    )),
                ],
            );

        let constraints = app.tabs[tab]
            .scene
            .parametric_constraint_set_mut(ParametricScope::ModelSpace);
        constraints.add(
            ConstraintKind::Horizontal,
            vec![ParametricRef::segment(polyline, 1)],
            None,
        );
        // Retain a real stored relation while keeping this identity test from
        // asking the geometric solver to alter the fixture.
        constraints.constraints.last_mut().unwrap().enabled = false;
        constraints.add(
            ConstraintKind::Horizontal,
            vec![ParametricRef::segment(polyline, 0)],
            None,
        );

        let reference_line = app.tabs[tab].scene.add_entity(codec::EntityType::Line(
            Line::from_points(
                Vector3::new(0.0, 3.0, 0.0),
                Vector3::new(5.0, 3.0, 0.0),
            ),
        ));
        let mut centerline = Line::from_points(
            Vector3::new(1.0, 1.0, 0.0),
            Vector3::new(2.0, 1.0, 0.0),
        );
        CenterLineAssociation {
            first: CenterLineSource {
                handle: polyline,
                kind: CenterLineSourceKind::LwPolylineSegment,
                segment_index: 1,
                pick_point: Vector3::new(1.5, 0.0, 0.0),
            },
            second: CenterLineSource {
                handle: reference_line,
                kind: CenterLineSourceKind::Line,
                segment_index: -1,
                pick_point: Vector3::new(1.5, 3.0, 0.0),
            },
            plane_origin: Vector3::ZERO,
            plane_x: Vector3::new(1.0, 0.0, 0.0),
            plane_y: Vector3::new(0.0, 1.0, 0.0),
            start_extension: 0.0,
            end_extension: 0.0,
            start_length_adjustment: 0.0,
            end_length_adjustment: 0.0,
            associated: true,
        }
        .write(&mut centerline.common.extended_data);
        let centerline = app
            .tabs[tab]
            .scene
            .add_entity(codec::EntityType::Line(centerline));

        let mut centermark = Line::from_points(
            Vector3::new(3.5, -0.25, 0.0),
            Vector3::new(3.5, 0.25, 0.0),
        );
        CenterMarkAssociation {
            source: CenterMarkSource {
                handle: polyline,
                kind: CenterMarkSourceKind::LwPolylineArcSegment,
                segment_index: 3,
                pick_point: Vector3::new(3.5, 0.5, 0.0),
            },
            plane_origin: Vector3::ZERO,
            plane_x: Vector3::new(1.0, 0.0, 0.0),
            plane_y: Vector3::new(0.0, 1.0, 0.0),
            center: Vector3::new(3.5, 0.0, 0.0),
            radius: 0.5,
            cross_size: 0.5,
            cross_gap: 0.1,
            cross_size_relative: false,
            cross_gap_relative: false,
            extension_length: 0.0,
            length_adjustments: [0.0; 4],
            overshoots: [0.0; 4],
            show_extensions: true,
            associated: true,
        }
        .write(&mut centermark.common.extended_data);
        let centermark = app
            .tabs[tab]
            .scene
            .add_entity(codec::EntityType::Line(centermark));

        // Dispatch through the same command-result handler PEDIT uses. The
        // insertion before old segment 1 shifts it to 2 and the arc at 3 to 4.
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: polyline,
            op: crate::modules::draw::modify::pedit::PeditOp::EditVertex {
                index: 0,
                point: glam::DVec3::new(0.5, 0.0, 0.0),
                insert: true,
            },
        });

        let edited_ids: Vec<_> = match app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap()
        {
            codec::EntityType::LwPolyline(polyline) => {
                polyline.vertices.iter().map(|vertex| vertex.vertex_id).collect()
            }
            other => panic!("expected LWPOLYLINE, got {other:?}"),
        };
        assert_eq!(edited_ids.len(), original_vertex_ids.len() + 1);
        assert!(original_vertex_ids
            .iter()
            .all(|id| edited_ids.contains(id)));
        let inserted_id = edited_ids[1];
        assert_ne!(inserted_id, 0, "inserted vertex must get a durable ID");
        assert!(
            !original_vertex_ids.contains(&inserted_id),
            "inserted vertex ID must be unique within its polyline"
        );
        let edited_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(edited_path, untouched_segment_ref),
            Some(2),
            "the untouched old segment should keep its durable identity after insertion"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(edited_path, split_segment_ref),
            None,
            "the split old segment must be explicitly invalidated"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(edited_path, stable_vertex_ref),
            Some(2),
            "the old vertex reference should follow its stable ID"
        );
        let first_insert_ref = codec::entities::path_reference(
            edited_path,
            codec::entities::PathSubentityKind::Vertex,
            1,
        )
        .expect("inserted vertex identity");
        let first_high_water = codec::entities::read_path_identity(edited_path)
            .expect("inserted path identity")
            .next_id;

        let dimension_ref = &app.tabs[tab]
            .scene
            .dimension_association(dimension)
            .expect("dimension association should remain attached")
            .references[0][0];
        assert_eq!(dimension_ref.main_gs_marker, 2);
        assert_eq!(
            app.tabs[tab]
                .scene
                .dimension_association(dimension)
                .unwrap()
                .references[1][0]
                .main_gs_marker,
            3,
            "the second dimension endpoint should follow its own vertex identity"
        );

        let constraint_ref = app.tabs[tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .expect("parametric relation should remain stored")
            .constraints[0]
            .refs[0];
        assert_eq!(constraint_ref.segment_index(), Some(2));
        let invalidated_constraint = &app.tabs[tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap()
            .constraints[1];
        assert!(!invalidated_constraint.enabled);
        assert!(invalidated_constraint.refs[0].is_invalidated());
        assert_eq!(
            invalidated_constraint.refs[0].marker,
            Some(ParametricRef::INVALIDATED_MARKER)
        );

        let centerline_ref = CenterLineAssociation::read(
            &app.tabs[tab]
                .scene
                .document
                .get_entity(centerline)
                .unwrap()
                .common()
                .extended_data,
        )
        .expect("centerline association should remain attached");
        assert_eq!(centerline_ref.first.segment_index, 2);

        let centermark_ref = CenterMarkAssociation::read(
            &app.tabs[tab]
                .scene
                .document
                .get_entity(centermark)
                .unwrap()
                .common()
                .extended_data,
        )
        .expect("centermark association should remain attached");
        assert_eq!(centermark_ref.source.segment_index, 4);

        app.undo_steps(1);
        let undone_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(undone_path, untouched_segment_ref),
            Some(1)
        );
        assert_eq!(
            codec::entities::resolve_path_reference(undone_path, split_segment_ref),
            Some(0)
        );
        assert_eq!(
            codec::entities::resolve_path_reference(undone_path, first_insert_ref),
            None
        );
        assert!(codec::entities::read_path_identity(undone_path)
            .unwrap()
            .next_id
            >= first_high_water);

        let undo_document = app.tabs[tab].scene.document.clone();
        let undo_bytes = crate::io::save_to_bytes(
            &undo_document,
            "dwg",
            undo_document.version,
        )
        .expect("save undo image");
        let undo_reloaded = crate::io::load_bytes("undo_image.dwg", undo_bytes)
            .expect("reload undo image");
        let mut reopened_app = OpenCADStudio::new_for_test();
        reply_ok(&reopened_app.automation_op(r#"{"op":"new"}"#));
        let reopened_tab = reopened_app.active_tab;
        reopened_app.tabs[reopened_tab].scene.document = undo_reloaded;
        reopened_app.tabs[reopened_tab]
            .scene
            .load_parametric_constraints_from_document();
        let reopened_before = reopened_app.tabs[reopened_tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(reopened_before, first_insert_ref),
            None
        );
        assert!(codec::entities::read_path_identity(reopened_before)
            .unwrap()
            .next_id
            >= first_high_water);
        let _ = reopened_app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: polyline,
            op: crate::modules::draw::modify::pedit::PeditOp::EditVertex {
                index: 0,
                point: glam::DVec3::new(0.375, 0.0, 0.0),
                insert: true,
            },
        });
        let reopened_after = reopened_app.tabs[reopened_tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        let reopened_insert_ref = codec::entities::path_reference(
            reopened_after,
            codec::entities::PathSubentityKind::Vertex,
            1,
        )
        .expect("inserted ID after undo save/reopen");
        assert_ne!(reopened_insert_ref.id, first_insert_ref.id);
        assert_eq!(
            codec::entities::resolve_path_reference(reopened_after, first_insert_ref),
            None,
            "a stale pre-undo ID must not bind after save/reopen and a new insert"
        );

        app.redo_steps(1);
        let redone_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(redone_path, first_insert_ref),
            Some(1)
        );
        assert_eq!(
            codec::entities::resolve_path_reference(redone_path, untouched_segment_ref),
            Some(2)
        );

        app.undo_steps(1);
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: polyline,
            op: crate::modules::draw::modify::pedit::PeditOp::EditVertex {
                index: 0,
                point: glam::DVec3::new(0.25, 0.0, 0.0),
                insert: true,
            },
        });
        let branch_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        let branch_insert_ref = codec::entities::path_reference(
            branch_path,
            codec::entities::PathSubentityKind::Vertex,
            1,
        )
        .expect("new branch inserted vertex identity");
        assert_ne!(branch_insert_ref.id, first_insert_ref.id);
        assert_eq!(
            codec::entities::resolve_path_reference(branch_path, first_insert_ref),
            None,
            "an abandoned insertion ID must not bind to a new edit after undo"
        );

        let branch_high_water = codec::entities::read_path_identity(branch_path)
            .expect("new branch path identity")
            .next_id;
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: polyline,
            op: crate::modules::draw::modify::pedit::PeditOp::VertexRange {
                first: 0,
                last: 2,
                split: false,
            },
        });
        let deleted_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(deleted_path, branch_insert_ref),
            None
        );
        assert!(codec::entities::read_path_identity(deleted_path)
            .unwrap()
            .next_id
            >= branch_high_water);

        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: polyline,
            op: crate::modules::draw::modify::pedit::PeditOp::EditVertex {
                index: 0,
                point: glam::DVec3::new(0.125, 0.0, 0.0),
                insert: true,
            },
        });
        let final_path = app.tabs[tab]
            .scene
            .document
            .get_entity(polyline)
            .unwrap();
        let final_insert_ref = codec::entities::path_reference(
            final_path,
            codec::entities::PathSubentityKind::Vertex,
            1,
        )
        .expect("serial insertion identity");
        assert_ne!(final_insert_ref.id, branch_insert_ref.id);
        assert_eq!(
            codec::entities::resolve_path_reference(final_path, branch_insert_ref),
            None,
            "a deleted insertion ID must not bind to a later insertion"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(final_path, untouched_segment_ref),
            Some(2)
        );

        for extension in ["dxf", "dwg"] {
            let source_document = app.tabs[tab].scene.document.clone();
            let bytes = crate::io::save_to_bytes(
                &source_document,
                extension,
                source_document.version,
            )
            .unwrap_or_else(|error| panic!("save {extension}: {error}"));
            let document = crate::io::load_bytes(
                &format!("path_identity.{extension}"),
                bytes,
            )
            .unwrap_or_else(|error| panic!("reload {extension}: {error}"));
            let mut restored = crate::scene::Scene::new();
            restored.document = document;
            restored.load_parametric_constraints_from_document();

            let restored_path = restored.document.get_entity(polyline).unwrap();
            assert_eq!(
                codec::entities::resolve_path_reference(restored_path, untouched_segment_ref),
                Some(2),
                "untouched segment identity after {extension} reopen"
            );
            for stale in [split_segment_ref, first_insert_ref, branch_insert_ref] {
                assert_eq!(
                    codec::entities::resolve_path_reference(restored_path, stale),
                    None,
                    "stale ID must not resolve after {extension} reopen"
                );
            }
            assert_eq!(
                CenterLineAssociation::read(
                    &restored.document.get_entity(centerline).unwrap().common().extended_data
                )
                .unwrap_or_else(|| panic!("centerline association after {extension} reopen"))
                .first
                .segment_index,
                2,
                "centerline target after {extension} reopen"
            );
            assert_eq!(
                CenterMarkAssociation::read(
                    &restored.document.get_entity(centermark).unwrap().common().extended_data
                )
                .unwrap_or_else(|| panic!("centermark association after {extension} reopen"))
                .source
                .segment_index,
                4,
                "centermark target after {extension} reopen"
            );
            let restored_constraint = restored
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap_or_else(|| panic!("native parametric ref after {extension} reopen"))
                .constraints[0]
                .refs[0];
            assert_eq!(
                restored_constraint.segment_index(),
                Some(2),
                "parametric target after {extension} reopen"
            );
            let restored_dimension = restored
                .dimension_association(dimension)
                .unwrap_or_else(|| panic!("dimension reference after {extension} reopen"));
            assert_eq!(
                restored_dimension.references[0][0].main_gs_marker,
                2,
                "dimension first target after {extension} reopen"
            );
            assert_eq!(
                restored_dimension.references[1][0].main_gs_marker,
                3,
                "dimension second target after {extension} reopen"
            );

            let restored_constraints = restored
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap_or_else(|| panic!("parametric refs after {extension} reopen"));
            assert_eq!(
                restored_constraints.constraints.len(),
                2,
                "constraint count after {extension} reopen"
            );
            assert!(
                !restored_constraints.constraints[1].enabled,
                "invalidated constraint must stay disabled after {extension} reopen"
            );
            let mut invalidated_ref = restored_constraints.constraints[1].refs[0];
            assert!(
                invalidated_ref.is_invalidated(),
                "invalidated marker after {extension} reopen"
            );
            assert_eq!(
                invalidated_ref.marker,
                Some(ParametricRef::INVALIDATED_MARKER),
                "invalidated marker value after {extension} reopen"
            );
            restored
                .parametric_constraint_set_mut(ParametricScope::ModelSpace)
                .constraints[1]
                .enabled = true;
            invalidated_ref = restored
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap()
                .constraints[1]
                .refs[0];
            assert!(
                restored
                    .parametric_constraint_set(ParametricScope::ModelSpace)
                    .unwrap()
                    .constraints[1]
                    .enabled,
                "re-enable fixture after {extension} reopen"
            );
            let restored_path = restored
                .document
                .get_entity(polyline)
                .unwrap()
                .clone();
            let codec::EntityType::LwPolyline(_) = &restored_path else {
                panic!("expected LWPOLYLINE after {extension} reopen")
            };
            assert_eq!(
                crate::scene::parametric_constraints::resolve_point(
                    &restored_path,
                    invalidated_ref.marker.unwrap(),
                ),
                None,
                "re-enabling an invalidated ref must not resolve to another segment after {extension} reopen"
            );
        }
    }
}

#[cfg(test)]
mod pedit_multiple_identity_regressions {
    use super::*;
    use crate::scene::parametric_constraints::{
        ConstraintKind, ParametricRef, ParametricScope,
    };
    use codec::entities::{LwPolyline, PathSubentityKind};
    use codec::types::Vector2;
    use codec::xdata::{ExtendedDataRecord, XDataValue};

    fn app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app
    }

    fn path(app: &mut OpenCADStudio, offset: f64) -> codec::Handle {
        let points = [
            Vector2::new(offset, 0.0),
            Vector2::new(offset + 2.0, 0.0),
            Vector2::new(offset + 6.0, 0.0),
            Vector2::new(offset + 8.0, 2.0),
        ];
        let mut entity = codec::EntityType::LwPolyline(LwPolyline::from_points(points.to_vec()));
        codec::entities::ensure_path_identity(&mut entity)
            .expect("fixture path identity should initialize");
        app.tabs[app.active_tab].scene.add_entity(entity)
    }

    fn path_xy(entity: &codec::EntityType) -> Vec<(f64, f64)> {
        let codec::EntityType::LwPolyline(polyline) = entity else {
            panic!("expected LWPOLYLINE")
        };
        polyline
            .vertices
            .iter()
            .map(|vertex| (vertex.location.x, vertex.location.y))
            .collect()
    }

    fn without_path_identity_record(entity: &codec::EntityType) -> codec::EntityType {
        let mut copy = entity.clone();
        copy.common_mut()
            .extended_data
            .remove_record(codec::entities::PATH_ID_XDATA_APPLICATION);
        copy
    }

    fn stored_constraint_refs(app: &OpenCADStudio) -> Vec<ParametricRef> {
        app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .expect("model-space constraint set")
            .constraints
            .iter()
            .flat_map(|constraint| constraint.refs.iter().copied())
            .collect()
    }

    #[test]
    fn multiple_reverse_remaps_dependents_and_is_one_undo_redo_group() {
        let mut app = app();
        let tab = app.active_tab;
        let first = path(&mut app, 0.0);
        let second = path(&mut app, 20.0);
        let first_before = app.tabs[tab]
            .scene
            .document
            .get_entity(first)
            .unwrap()
            .clone();
        let first_identity_before = codec::entities::read_path_identity(&first_before)
            .expect("first original path identity");
        let second_before = app.tabs[tab]
            .scene
            .document
            .get_entity(second)
            .unwrap()
            .clone();
        let second_identity_before = codec::entities::read_path_identity(&second_before)
            .expect("second original path identity");
        let first_segment = codec::entities::path_reference(
            &first_before,
            PathSubentityKind::Segment,
            0,
        )
        .expect("first path segment identity");
        let second_segment = codec::entities::path_reference(
            &second_before,
            PathSubentityKind::Segment,
            2,
        )
        .expect("second path last segment identity");
        let constraints = app.tabs[tab]
            .scene
            .parametric_constraint_set_mut(ParametricScope::ModelSpace);
        for reference in [
            ParametricRef::segment(first, 0),
            ParametricRef::segment(second, 2),
        ] {
            constraints.add(ConstraintKind::Horizontal, vec![reference], None);
            constraints.constraints.last_mut().unwrap().enabled = false;
        }
        let original_constraint_refs = stored_constraint_refs(&app);
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: first,
            op: crate::modules::draw::modify::pedit::PeditOp::Multiple(
                vec![first, second],
                Box::new(crate::modules::draw::modify::pedit::PeditOp::Reverse),
            ),
        });
        app.finish_pending_history(tab);

        assert_eq!(
            app.tabs[tab].history.undo_stack.len(),
            undo_before + 1,
            "all accepted Multiple replacements must form one history step"
        );
        let first_after = app.tabs[tab].scene.document.get_entity(first).unwrap();
        let second_after = app.tabs[tab].scene.document.get_entity(second).unwrap();
        assert_eq!(path_xy(first_after), vec![(8.0, 2.0), (6.0, 0.0), (2.0, 0.0), (0.0, 0.0)]);
        assert_eq!(path_xy(second_after), vec![(28.0, 2.0), (26.0, 0.0), (22.0, 0.0), (20.0, 0.0)]);
        assert!(codec::entities::read_path_identity(first_after).is_some());
        assert!(codec::entities::read_path_identity(second_after).is_some());
        let first_identity_after = codec::entities::read_path_identity(first_after).unwrap();
        let second_identity_after = codec::entities::read_path_identity(second_after).unwrap();
        let after_refs = stored_constraint_refs(&app);
        assert_eq!(after_refs.len(), 2, "Multiple must retain both dependent references");
        for (reference, (old_segment, expected_index, original_index)) in after_refs
            .iter()
            .zip([(first_segment, 2, 0), (second_segment, 0, 2)])
        {
            let target = app.tabs[tab]
                .scene
                .document
                .get_entity(reference.entity)
                .expect("constraint target remains in the drawing");
            let original = if reference.entity == first {
                &first_before
            } else {
                &second_before
            };
            match codec::entities::resolve_path_reference(target, old_segment) {
                Some(index) => {
                    assert_eq!(index, expected_index);
                    assert_eq!(reference.segment_index(), Some(expected_index));
                    let old_points = path_xy(original);
                    let new_points = path_xy(target);
                    assert_eq!(
                        [new_points[index], new_points[index + 1]],
                        [old_points[original_index + 1], old_points[original_index]],
                        "a mapped constraint must still address the same physical segment"
                    );
                }
                None => assert!(
                    reference.is_invalidated(),
                    "a non-resolving segment reference must be explicitly invalidated: {reference:?}"
                ),
            }
        }

        app.undo_steps(1);
        let first_undone = app.tabs[tab].scene.document.get_entity(first).unwrap();
        let second_undone = app.tabs[tab].scene.document.get_entity(second).unwrap();
        assert_eq!(
            without_path_identity_record(first_undone),
            without_path_identity_record(&first_before),
            "one Undo restores the first path geometry and common payload"
        );
        assert_eq!(
            without_path_identity_record(second_undone),
            without_path_identity_record(&second_before),
            "the same Undo restores the second path geometry and common payload"
        );
        let first_identity_undone = codec::entities::read_path_identity(first_undone).unwrap();
        let second_identity_undone = codec::entities::read_path_identity(second_undone).unwrap();
        assert_eq!(first_identity_undone.vertex_ids, first_identity_before.vertex_ids);
        assert_eq!(first_identity_undone.segment_ids, first_identity_before.segment_ids);
        assert!(first_identity_undone.next_id >= first_identity_after.next_id);
        assert_eq!(second_identity_undone.vertex_ids, second_identity_before.vertex_ids);
        assert_eq!(second_identity_undone.segment_ids, second_identity_before.segment_ids);
        assert!(second_identity_undone.next_id >= second_identity_after.next_id);
        assert_eq!(stored_constraint_refs(&app), original_constraint_refs);
        assert_eq!(
            codec::entities::resolve_path_reference(
                app.tabs[tab].scene.document.get_entity(first).unwrap(),
                first_segment,
            ),
            Some(0)
        );
        assert_eq!(
            codec::entities::resolve_path_reference(
                app.tabs[tab].scene.document.get_entity(second).unwrap(),
                second_segment,
            ),
            Some(2)
        );

        app.redo_steps(1);
        assert_eq!(
            path_xy(app.tabs[tab].scene.document.get_entity(first).unwrap()),
            vec![(8.0, 2.0), (6.0, 0.0), (2.0, 0.0), (0.0, 0.0)]
        );
        assert_eq!(
            path_xy(app.tabs[tab].scene.document.get_entity(second).unwrap()),
            vec![(28.0, 2.0), (26.0, 0.0), (22.0, 0.0), (20.0, 0.0)]
        );
        assert_eq!(stored_constraint_refs(&app), after_refs);
        if codec::entities::resolve_path_reference(
            app.tabs[tab].scene.document.get_entity(first).unwrap(),
            first_segment,
        )
        .is_none()
        {
            assert!(stored_constraint_refs(&app)[0].is_invalidated());
        }
        if codec::entities::resolve_path_reference(
            app.tabs[tab].scene.document.get_entity(second).unwrap(),
            second_segment,
        )
        .is_none()
        {
            assert!(stored_constraint_refs(&app)[1].is_invalidated());
        }
    }

    #[test]
    fn multiple_reverse_second_actual_write_failure_restores_complete_edit_state() {
        let mut app = app();
        let tab = app.active_tab;
        let first = path(&mut app, 0.0);
        let second = path(&mut app, 20.0);
        let constraints = app.tabs[tab]
            .scene
            .parametric_constraint_set_mut(ParametricScope::ModelSpace);
        for reference in [
            ParametricRef::segment(first, 0),
            ParametricRef::segment(second, 2),
        ] {
            constraints.add(ConstraintKind::Horizontal, vec![reference], None);
            constraints.constraints.last_mut().unwrap().enabled = false;
        }
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: first,
            op: crate::modules::draw::modify::pedit::PeditOp::SetWidth(2.0),
        });
        app.undo_steps(1);
        assert_eq!(app.tabs[tab].history.redo_stack.len(), 1);

        let document_before = app.tabs[tab].scene.document.clone();
        let constraint_refs_before = stored_constraint_refs(&app);
        let selected_before = app.tabs[tab].scene.selected.clone();
        let dirty_before = app.tabs[tab].dirty;
        let edit_revision_before = app.tabs[tab].edit_revision;
        let geometry_epoch_before = app.tabs[tab].scene.geometry_epoch;
        let undo_before = app.tabs[tab].history.undo_stack.len();
        let redo_before = app.tabs[tab].history.redo_stack.len();
        let pending_before = app.tabs[tab].history.pending.is_some();

        crate::scene::fail_entity_write_for_test(2);
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: first,
            op: crate::modules::draw::modify::pedit::PeditOp::Multiple(
                vec![first, second],
                Box::new(crate::modules::draw::modify::pedit::PeditOp::Reverse),
            ),
        });
        let write_attempts = crate::scene::entity_write_attempts_for_test();
        crate::scene::fail_entity_write_for_test(0);

        assert_eq!(write_attempts, 2, "the failure must occur at the second actual model write");
        assert_eq!(app.tabs[tab].scene.document, document_before);
        assert_eq!(stored_constraint_refs(&app), constraint_refs_before);
        assert_eq!(app.tabs[tab].scene.selected, selected_before);
        assert_eq!(app.tabs[tab].dirty, dirty_before);
        assert_eq!(app.tabs[tab].edit_revision, edit_revision_before);
        assert_eq!(app.tabs[tab].scene.geometry_epoch, geometry_epoch_before);
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[tab].history.redo_stack.len(), redo_before);
        assert_eq!(app.tabs[tab].history.pending.is_some(), pending_before);
    }

    #[test]
    fn split_child_gets_valid_identity_preserves_payload_and_supports_later_edits() {
        let mut app = app();
        let tab = app.active_tab;
        let mut polyline = LwPolyline::from_points(vec![
            Vector2::new(0.0, 0.0),
            Vector2::new(2.0, 0.0),
            Vector2::new(6.0, 0.0),
            Vector2::new(8.0, 2.0),
        ]);
        polyline.vertices[2].bulge = 0.25;
        polyline.vertices[2].start_width = 2.5;
        polyline.vertices[2].end_width = 3.5;
        polyline.vertices[3].start_width = 4.5;
        polyline.vertices[3].end_width = 5.5;
        polyline.elevation = 1.25;
        polyline.thickness = -0.75;
        let mut source = codec::EntityType::LwPolyline(polyline);
        source.common_mut().layer = "PEDIT_SPLIT_PAYLOAD".to_string();
        source.common_mut().linetype_scale = 1.75;
        let mut unrelated_xdata = ExtendedDataRecord::new("UNRELATED_TEST_APP");
        unrelated_xdata.add_value(XDataValue::String("keep this record".to_string()));
        source
            .common_mut()
            .extended_data
            .add_record(unrelated_xdata.clone());
        codec::entities::ensure_path_identity(&mut source)
            .expect("source identity should initialize");
        let handle = app.tabs[tab].scene.add_entity(source);
        app.tabs[tab]
            .scene
            .ensure_app_id("UNRELATED_RAW_TEST_APP");
        let path_app_id_handle = app.tabs[tab]
            .scene
            .document
            .app_ids
            .get(codec::entities::PATH_ID_XDATA_APPLICATION)
            .expect("path identity AppID")
            .handle
            .value();
        let unrelated_raw_app_id_handle = app.tabs[tab]
            .scene
            .document
            .app_ids
            .get("UNRELATED_RAW_TEST_APP")
            .expect("unrelated raw AppID")
            .handle
            .value();
        let path_raw_eed = vec![0x04, 0x02, 0xAA, 0xBB];
        let unrelated_raw_eed = vec![0x04, 0x03, 0x31, 0x32, 0x33];
        let source_with_raw_eed = app.tabs[tab]
            .scene
            .document
            .get_entity_mut(handle)
            .expect("source path after add");
        source_with_raw_eed.common_mut().extended_data.raw_dwg_eed = vec![
            (path_app_id_handle, path_raw_eed.clone()),
            (unrelated_raw_app_id_handle, unrelated_raw_eed.clone()),
        ];
        let original_path = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .clone();
        let original = original_path.clone();
        let stable_segment = codec::entities::path_reference(
            &original_path,
            PathSubentityKind::Segment,
            0,
        )
        .expect("stable source segment identity");
        let removed_segment = codec::entities::path_reference(
            &original_path,
            PathSubentityKind::Segment,
            1,
        )
        .expect("segment removed by the split");
        let constraints = app.tabs[tab]
            .scene
            .parametric_constraint_set_mut(ParametricScope::ModelSpace);
        for index in [0, 1] {
            constraints.add(
                ConstraintKind::Horizontal,
                vec![ParametricRef::segment(handle, index)],
                None,
            );
            constraints.constraints.last_mut().unwrap().enabled = false;
        }
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle,
            op: crate::modules::draw::modify::pedit::PeditOp::VertexRange {
                first: 1,
                last: 2,
                split: true,
            },
        });
        app.finish_pending_history(tab);

        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);
        let child_handle = app.tabs[tab]
            .scene
            .document
            .entities()
            .find(|entity| {
                entity.common().handle != handle
                    && matches!(entity, codec::EntityType::LwPolyline(_))
            })
            .map(|entity| entity.common().handle)
            .expect("PEDIT split child");
        let child = app.tabs[tab]
            .scene
            .document
            .get_entity(child_handle)
            .unwrap()
            .clone();
        let codec::EntityType::LwPolyline(child_polyline) = &child else {
            unreachable!()
        };
        assert_eq!(path_xy(&child), vec![(6.0, 0.0), (8.0, 2.0)]);
        assert_eq!(child.common().layer, "PEDIT_SPLIT_PAYLOAD");
        assert_eq!(child.common().linetype_scale, 1.75);
        assert_eq!(child_polyline.elevation, 1.25);
        assert_eq!(child_polyline.thickness, -0.75);
        assert_eq!(child_polyline.vertices[0].bulge, 0.25);
        assert_eq!(child_polyline.vertices[0].start_width, 2.5);
        assert_eq!(child_polyline.vertices[0].end_width, 3.5);
        assert_eq!(child_polyline.vertices[1].start_width, 4.5);
        assert_eq!(child_polyline.vertices[1].end_width, 5.5);
        assert_eq!(
            child.common().extended_data.get_record("UNRELATED_TEST_APP"),
            Some(&unrelated_xdata)
        );
        assert_eq!(
            child.common().extended_data.raw_dwg_eed,
            vec![(unrelated_raw_app_id_handle, unrelated_raw_eed.clone())],
            "only the stale reserved path EED blob is removed from the child"
        );
        let child_identity = codec::entities::read_path_identity(&child)
            .expect("new split child must have a valid identity namespace");
        assert_eq!(child_identity.vertex_ids.len(), 2);
        assert_eq!(child_identity.segment_ids.len(), 1);
        let child_vertex = codec::entities::path_reference(
            &child,
            PathSubentityKind::Vertex,
            0,
        )
        .expect("child vertex reference");
        assert_eq!(child_vertex.entity, child_handle);
        assert_eq!(codec::entities::resolve_path_reference(&child, child_vertex), Some(0));

        let split_document = app.tabs[tab].scene.document.clone();
        let split_bytes = crate::io::save_to_bytes(
            &split_document,
            "dwg",
            split_document.version,
        )
        .expect("save split child DWG");
        let reopened = crate::io::load_bytes("pedit_split_child.dwg", split_bytes)
            .expect("reopen split child DWG");
        let reopened_child = reopened
            .get_entity(child_handle)
            .expect("split child keeps its entity handle after DWG reopen");
        assert!(codec::entities::read_path_identity(reopened_child).is_some());
        assert_eq!(
            codec::entities::resolve_path_reference(reopened_child, child_vertex),
            Some(0),
            "the child identity remains usable after DWG reopen"
        );
        assert_eq!(
            reopened_child
                .common()
                .extended_data
                .get_record("UNRELATED_TEST_APP"),
            Some(&unrelated_xdata)
        );
        let reopened_raw_values = reopened_child
            .common()
            .extended_data
            .get_record("UNRELATED_RAW_TEST_APP")
            .map(|record| record.values.clone());
        assert_eq!(
            reopened_raw_values,
            Some(vec![XDataValue::BinaryData(vec![0x31, 0x32, 0x33])]),
            "unrelated raw EED is still decoded after DWG reopen"
        );

        let updated_source = app.tabs[tab].scene.document.get_entity(handle).unwrap();
        assert_eq!(
            codec::entities::resolve_path_reference(updated_source, stable_segment),
            Some(0),
            "the retained source segment keeps its identity"
        );
        assert!(
            stored_constraint_refs(&app)[0].segment_index() == Some(0),
            "the retained source constraint must follow the source remap"
        );
        assert!(
            stored_constraint_refs(&app)[1].is_invalidated(),
            "the removed source segment constraint must be invalidated"
        );

        let split_history_len = app.tabs[tab].history.undo_stack.len();
        let _ = app.apply_cmd_result(crate::command::CmdResult::PeditOp {
            handle: child_handle,
            op: crate::modules::draw::modify::pedit::PeditOp::EditVertex {
                index: 0,
                point: glam::DVec3::new(7.0, 1.0, 1.25),
                insert: true,
            },
        });
        assert_eq!(app.tabs[tab].history.undo_stack.len(), split_history_len + 1);
        let edited_child = app.tabs[tab]
            .scene
            .document
            .get_entity(child_handle)
            .unwrap();
        assert_eq!(path_xy(edited_child).len(), 3);
        assert!(codec::entities::read_path_identity(edited_child).is_some());

        app.undo_steps(1);
        let child_after_undo = app.tabs[tab]
            .scene
            .document
            .get_entity(child_handle)
            .expect("the child remains after undoing its later edit");
        assert_eq!(path_xy(child_after_undo), path_xy(&child));
        assert_eq!(child_after_undo.common().layer, child.common().layer);
        assert_eq!(
            child_after_undo
                .common()
                .extended_data
                .get_record("UNRELATED_TEST_APP"),
            Some(&unrelated_xdata)
        );
        let child_identity_after_undo = codec::entities::read_path_identity(child_after_undo)
            .expect("child identity remains valid after undoing its later edit");
        assert!(
            child_identity_after_undo.next_id >= child_identity.next_id,
            "undo must preserve the child's allocator high-water"
        );
        assert_eq!(
            codec::entities::resolve_path_reference(
                child_after_undo,
                child_vertex,
            ),
            Some(0)
        );
        app.undo_steps(1);
        assert!(app.tabs[tab].scene.document.get_entity(child_handle).is_none());
        let source_after_undo = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .expect("undoing the split restores the original source");
        assert_eq!(path_xy(source_after_undo), path_xy(&original));
        assert_eq!(
            codec::entities::read_path_identity(source_after_undo),
            codec::entities::read_path_identity(&original),
            "undoing the split restores the original path identity"
        );
        assert_eq!(stored_constraint_refs(&app)[0].segment_index(), Some(0));
        assert_eq!(stored_constraint_refs(&app)[1].segment_index(), Some(1));

        app.redo_steps(1);
        let redone_child = app.tabs[tab]
            .scene
            .document
            .get_entity(child_handle)
            .unwrap();
        assert!(codec::entities::read_path_identity(redone_child).is_some());
        assert!(stored_constraint_refs(&app)[1].is_invalidated());
        app.redo_steps(1);
        let redone_child = app.tabs[tab]
            .scene
            .document
            .get_entity(child_handle)
            .unwrap();
        assert_eq!(path_xy(redone_child).len(), 3);
        assert!(codec::entities::read_path_identity(redone_child).is_some());
        assert_eq!(
            codec::entities::resolve_path_reference(redone_child, child_vertex),
            Some(0)
        );
        assert_eq!(
            codec::entities::resolve_path_reference(
                app.tabs[tab].scene.document.get_entity(handle).unwrap(),
                removed_segment,
            ),
            None,
            "a removed source segment must not retarget after redo"
        );
    }
}

#[cfg(test)]
mod pedit_spline_app_tests {
    use super::*;
    use crate::app::Message;
    use crate::command::CmdResult;
    use crate::modules::draw::modify::pedit::PeditOp;
    use codec::entities::{LwPolyline, LwVertex, Spline as SplineEnt};
    use codec::types::{Vector2, Vector3};
    use kernel::space::NurbsCurve3;

    const CORNERS: [(f64, f64); 4] = [(0.0, 0.0), (4.0, 0.0), (8.0, 3.0), (12.0, 0.0)];

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    /// An open LWPOLYLINE whose second segment is an arc (bulge 1).
    fn arc_polyline() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        let mut arc_start = LwVertex::new(Vector2::new(CORNERS[1].0, CORNERS[1].1));
        arc_start.bulge = 1.0;
        polyline.vertices = vec![
            LwVertex::new(Vector2::new(CORNERS[0].0, CORNERS[0].1)),
            arc_start,
            LwVertex::new(Vector2::new(CORNERS[2].0, CORNERS[2].1)),
            LwVertex::new(Vector2::new(CORNERS[3].0, CORNERS[3].1)),
        ];
        polyline
    }

    /// PF1-006: PEDIT converting 300 selected lines makes one erase of them: the
    /// passes are those of adding the 300 polylines plus one, and the step is one
    /// undo. Each line becomes one polyline.
    #[test]
    fn converting_many_lines_to_polylines_erases_them_in_one_pass() {
        use crate::command::CmdResult;
        use crate::modules::draw::modify::pedit::PeditOp;
        use crate::scene::OBJECT_TABLE_WALKS;

        let mut app = fresh_app();
        let tab = app.active_tab;
        let lines: Vec<codec::EntityType> = (0..300)
            .map(|k| {
                let x = k as f64;
                codec::EntityType::Line(codec::entities::Line::from_points(
                    codec::types::Vector3::new(x, 0.0, 0.0),
                    codec::types::Vector3::new(x + 1.0, 0.0, 0.0),
                ))
            })
            .collect();
        let polylines: Vec<codec::EntityType> = lines
            .iter()
            .map(|line| {
                crate::modules::draw::modify::pedit::convert_to_polyline(line)
                    .expect("a plain line converts")
            })
            .collect();
        let handles = app.tabs[tab].scene.add_entities(lines);
        let undo_before = app.tabs[tab].history.undo_stack.len();

        // The same 300 polylines added to an empty drawing, with nothing erased, make
        // the passes that the additions make. PEDIT's erase makes none (PF1-006).
        let mut additions_only = fresh_app();
        let other = additions_only.active_tab;
        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        for polyline in polylines {
            additions_only.tabs[other].scene.add_entity(polyline);
        }
        let addition_walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());

        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let _ = app.apply_cmd_result(CmdResult::PeditOp {
            handle: handles[0],
            op: PeditOp::Multiple(handles.clone(), Box::new(PeditOp::ConvertToPolyline)),
        });
        let walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());
        app.finish_pending_history(tab);

        assert_eq!(
            walks, addition_walks,
            "converting 300 lines makes the passes of adding 300 polylines, and no erase pass"
        );
        assert_eq!(
            app.tabs[tab].history.undo_stack.len(),
            undo_before + 1,
            "the conversion of 300 lines is one undo step"
        );
        let entities: Vec<&codec::EntityType> = app.tabs[tab].scene.document.entities().collect();
        assert_eq!(
            entities
                .iter()
                .filter(|entity| matches!(entity, codec::EntityType::LwPolyline(_)))
                .count(),
            300,
            "each converted line is a polyline in the drawing"
        );
        assert!(
            !entities
                .iter()
                .any(|entity| matches!(entity, codec::EntityType::Line(_))),
            "no line is left"
        );
    }

    /// PEDIT's join of several groups of polylines erases the polylines the groups
    /// consume in one erase, not one per group, under one undo step. Each group keeps
    /// one of its polylines, which takes the joined one, and the other is gone.
    #[test]
    fn joining_several_groups_of_lines_erases_them_without_rebuilding_object_links() {
        let mut app = fresh_app();
        let i = app.active_tab;
        // Each group sits on its own line, so no group can join another.
        let mut handles = Vec::new();
        for y in [0.0, 10.0, 20.0] {
            for (from, to) in [(0.0, 1.0), (1.0, 2.0)] {
                let mut polyline = LwPolyline::new();
                polyline.vertices = [(from, y), (to, y)]
                    .iter()
                    .map(|&(px, py)| LwVertex::new(Vector2::new(px, py)))
                    .collect();
                handles.push(
                    app.tabs[i]
                        .scene
                        .add_entity(codec::EntityType::LwPolyline(polyline)),
                );
            }
        }
        app.tabs[i].scene.select_entities(&handles);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("J");
        // The setup's whole-table walks leave one pending build; one read settles it
        // before the join is measured.
        let _ = app.tabs[i].scene.document.objects.links();
        let builds = app.tabs[i].scene.document.objects.full_builds();
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("0.25".to_string())));
        let rebuilt = app.tabs[i].scene.document.objects.full_builds();
        app.finish_pending_history(i);

        assert_eq!(
            rebuilt, builds,
            "joining three groups rebuilds no object link"
        );
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            undo_before + 1,
            "the join of three groups is one undo step"
        );
        for (group, first) in [0usize, 2, 4].into_iter().enumerate() {
            let survivors = [first, first + 1]
                .iter()
                .filter(|index| app.tabs[i].scene.document.get_entity(handles[**index]).is_some())
                .count();
            assert_eq!(survivors, 1, "group {group} keeps one polyline, the joined one");
        }
        assert_eq!(app.tabs[i].scene.document.entities().count(), 3, "one line per group");
    }

    /// A native cubic spline whose control polygon is the corners, as a drawing
    /// holds one.
    fn native_spline() -> SplineEnt {
        let mut spline = SplineEnt::new();
        spline.degree = 3;
        spline.control_points = CORNERS.iter().map(|&(x, y)| Vector3::new(x, y, 0.0)).collect();
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, CORNERS.len());
        spline
    }

    fn reference(spline: &SplineEnt) -> NurbsCurve3 {
        NurbsCurve3::new_strict(
            spline.degree as usize,
            spline.control_points.iter().map(|p| [p.x, p.y, p.z]).collect(),
            spline.knots.clone(),
            vec![1.0; spline.control_points.len()],
        )
        .expect("the native spline is a valid cubic")
    }

    fn distance_to_curve(curve: &NurbsCurve3, point: [f64; 3]) -> f64 {
        let on = curve.point_at_knot(curve.parameter_at(point));
        ((on[0] - point[0]).powi(2) + (on[1] - point[1]).powi(2) + (on[2] - point[2]).powi(2))
            .sqrt()
    }

    /// PEDIT Spline is one undo group: one UNDO puts the original polyline back,
    /// arc segment included.
    #[test]
    fn pedit_spline_is_one_undo_step_back_to_the_original_polyline() {
        let mut app = fresh_app();
        let tab = app.active_tab;
        let handle = app.tabs[tab]
            .scene
            .add_entity(codec::EntityType::LwPolyline(arc_polyline()));
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let _ = app.apply_cmd_result(CmdResult::PeditOp {
            handle,
            op: PeditOp::Spline { spline_type: 6, segments: 8 },
        });
        assert!(
            matches!(
                app.tabs[tab].scene.document.get_entity(handle),
                Some(codec::EntityType::Polyline2D(p)) if p.flags.is_spline_fit()
            ),
            "PEDIT Spline keeps a spline-fit POLYLINE"
        );
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);

        let _ = app.update(Message::Undo);
        let Some(codec::EntityType::LwPolyline(back)) =
            app.tabs[tab].scene.document.get_entity(handle)
        else {
            panic!("UNDO restores the polyline");
        };
        assert_eq!(back.vertices.len(), CORNERS.len());
        for (vertex, (x, y)) in back.vertices.iter().zip(CORNERS) {
            assert!(
                (vertex.location.x - x).abs() <= 1e-12 && (vertex.location.y - y).abs() <= 1e-12
            );
        }
        assert_eq!(back.vertices[1].bulge, 1.0, "the arc segment comes back");
    }

    /// PEDIT on a native spline converts it to a polyline that lies on the
    /// original curve within the precision rule (precision 10), is not the
    /// control polygon, and says so on the command line.
    #[test]
    fn pedit_on_a_native_spline_converts_to_a_polyline_on_the_curve() {
        let mut app = fresh_app();
        let tab = app.active_tab;
        let spline = native_spline();
        let curve = reference(&spline);
        let handle = app.tabs[tab]
            .scene
            .add_entity(codec::EntityType::Spline(spline));

        let _ = app.handle_pedit_op(handle, PeditOp::ConvertToPolyline);

        // The conversion replaces the spline, so the polyline has a new handle.
        let polyline = app.tabs[tab]
            .scene
            .document
            .entities()
            .find_map(|entity| match entity {
                codec::EntityType::LwPolyline(polyline) => Some(polyline.clone()),
                _ => None,
            })
            .expect("the spline converts to a polyline");
        assert!(
            app.tabs[tab].scene.document.get_entity(handle).is_none(),
            "the spline it replaced is gone"
        );
        assert!(
            polyline.vertices.len() > CORNERS.len(),
            "the polyline approximates the curve, it is not the control polygon"
        );
        let points: Vec<[f64; 3]> = polyline
            .vertices
            .iter()
            .map(|v| [v.location.x, v.location.y, polyline.elevation])
            .collect();
        for point in &points {
            assert!(
                distance_to_curve(&curve, *point) <= 1e-7,
                "vertex {point:?} is on the curve"
            );
        }
        // Precision 10: a segment stays within control-box diagonal / (32 * 11^2).
        let (low, high) = CORNERS.iter().fold(
            ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
            |(lo, hi), &(x, y)| ([lo[0].min(x), lo[1].min(y)], [hi[0].max(x), hi[1].max(y)]),
        );
        let diagonal = (high[0] - low[0]).hypot(high[1] - low[1]);
        let tolerance = diagonal / (32.0 * 11.0 * 11.0);
        for pair in points.windows(2) {
            let mid = [
                (pair[0][0] + pair[1][0]) / 2.0,
                (pair[0][1] + pair[1][1]) / 2.0,
                (pair[0][2] + pair[1][2]) / 2.0,
            ];
            assert!(
                distance_to_curve(&curve, mid) <= tolerance + 1e-9,
                "the segment midpoint {mid:?} is within the precision tolerance"
            );
        }
        assert!(
            app.command_line.history_plain_text().contains("precision 10"),
            "the conversion says the polyline approximates the spline at precision 10"
        );
    }

    /// PEDIT Spline refuses a polyline with width, or with thickness, through the
    /// app path: the drawing is unchanged, nothing enters the undo history, and
    /// the reason is printed.
    #[test]
    fn pedit_spline_refusals_leave_the_drawing_unchanged_through_the_app() {
        let mut app = fresh_app();
        let tab = app.active_tab;
        let mut wide = arc_polyline();
        wide.constant_width = 2.0;
        let mut thick = arc_polyline();
        thick.thickness = 1.5;
        for (polyline, reason) in [(wide, "width"), (thick, "thickness")] {
            let handle = app.tabs[tab]
                .scene
                .add_entity(codec::EntityType::LwPolyline(polyline));
            let before = app.tabs[tab].scene.document.get_entity(handle).cloned();
            let undo_before = app.tabs[tab].history.undo_stack.len();

            let _ = app.handle_pedit_op(handle, PeditOp::Spline { spline_type: 6, segments: 8 });

            assert_eq!(app.tabs[tab].scene.document.get_entity(handle).cloned(), before);
            assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before);
            assert!(
                app.command_line.history_plain_text().contains(reason),
                "the refusal names the {reason}"
            );
        }
    }

    /// The five-vertex frame the spline tests use, as a lightweight polyline.
    fn spline_frame() -> LwPolyline {
        let mut polyline = LwPolyline::new();
        polyline.vertices = [(0.0, 0.0), (100.0, 0.0), (120.0, 80.0), (40.0, 120.0), (-30.0, 60.0)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        polyline
    }

    /// PEDIT Spline typed token by token on a selected polyline: the option
    /// prompt offers each AutoCAD option, Spline makes a spline-fit POLYLINE and
    /// it is one undo step back to the lightweight polyline.
    #[test]
    fn pedit_spline_typed_token_by_token_is_one_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let labels: Vec<String> = app.tabs[i]
            .active_cmd
            .as_ref()
            .expect("PEDIT is running on the selected polyline")
            .options()
            .into_iter()
            .map(|option| option.label)
            .collect();
        assert!(!labels.iter().any(|label| label == "Open"), "an open polyline offers Close: {labels:?}");
        for wanted in ["Close", "Join", "Width", "Edit vertex", "Fit", "Spline", "Decurve", "Ltype gen", "Reverse", "Undo"] {
            assert!(labels.iter().any(|label| label == wanted), "missing {wanted} in {labels:?}");
        }
        let _ = app.feed_active_cmd("S");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        assert!(
            matches!(
                app.tabs[i].scene.document.get_entity(handle),
                Some(codec::EntityType::Polyline2D(p)) if p.flags.is_spline_fit()
            ),
            "PEDIT Spline keeps a spline-fit POLYLINE"
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
        let _ = app.update(Message::Undo);
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::LwPolyline(_))
        ));
    }

    /// PEDIT Spline then Decurve, each one undo group: UNDO takes back the
    /// Decurve (the spline-fit polyline returns), a second UNDO the Spline.
    #[test]
    fn pedit_decurve_after_spline_is_its_own_undo_group() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("S");
        let _ = app.feed_active_cmd("D");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 2);
        let Some(codec::EntityType::LwPolyline(restored)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("PEDIT Decurve leaves a lightweight polyline");
        };
        assert_eq!(restored.vertices.len(), 5);

        let _ = app.update(Message::Undo);
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::Polyline2D(p)) if p.flags.is_spline_fit()
        ));
        let _ = app.update(Message::Undo);
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::LwPolyline(_))
        ));
    }

    /// PEDIT, F, Enter typed token by token on a selected polyline: the frame
    /// becomes AutoCAD's curve-fit POLYLINE in one undo step, and UNDO brings
    /// the lightweight polyline back.
    #[test]
    fn pedit_fit_typed_token_by_token_is_one_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("F");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        let Some(codec::EntityType::Polyline2D(fitted)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("PEDIT Fit makes a curve-fit POLYLINE");
        };
        assert_eq!(fitted.flags.bits(), codec::entities::polyline::PolylineFlags::CURVE_FIT.bits());
        assert_eq!(fitted.vertices.len(), 9, "five frame vertices and four fit points");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);

        let _ = app.update(Message::Undo);
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::LwPolyline(_))
        ));
    }

    /// PEDIT Fit on a frame with S-curve segments fits through the app like any
    /// other frame: seven AutoCAD vertices in one undo step.
    #[test]
    fn pedit_fit_s_curve_frame_fits_through_the_app_in_one_undo_step() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut frame = LwPolyline::new();
        frame.vertices = [(0.0, 0.0), (100.0, 0.0), (120.0, 80.0), (140.0, 100.0)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(frame));
        app.tabs[i].scene.select_entities(&[handle]);
        let undo_before = app.tabs[i].history.undo_stack.len();

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("F");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        let Some(codec::EntityType::Polyline2D(fitted)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("PEDIT Fit makes a curve-fit POLYLINE");
        };
        assert_eq!(fitted.vertices.len(), 7, "four frame vertices and three fit points");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    }

    /// The Properties palette's Length and Area for a spline-fit polyline are
    /// the drawn curve's, read from the app's own palette sections: for the
    /// frame (300,200) (400,200) (420,280) (340,320) (270,260) AutoCAD's LIST
    /// reads length 292.23095862 and area 9381.73828125.
    #[test]
    fn pedit_spline_palette_length_and_area_are_the_drawn_curve() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut frame = LwPolyline::new();
        frame.vertices = [(300.0, 200.0), (400.0, 200.0), (420.0, 280.0), (340.0, 320.0), (270.0, 260.0)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(frame));
        app.tabs[i].scene.select_entities(&[handle]);

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("S");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        let source = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .cloned()
            .expect("the spline-fit polyline");
        let (sections, _) = app.entity_property_sections(i, handle, &source, &Vec::new(), None, 0);
        let value = |field: &str| -> f64 {
            let text = sections
                .iter()
                .flat_map(|section| section.props.iter())
                .find(|property| property.field == field)
                .map(|property| match &property.value {
                    crate::scene::model::object::PropValue::ReadOnly(text) => text.clone(),
                    other => panic!("{field} is not a read-only row: {other:?}"),
                })
                .unwrap_or_else(|| panic!("the palette has no {field} row"));
            crate::entities::common::parse_f64(&text).unwrap_or_else(|| panic!("{field} is {text}"))
        };
        assert!((value("pl2_length") - 292.23095862).abs() <= 1e-3, "length {}", value("pl2_length"));
        assert!((value("pl2_area") - 9381.73828125).abs() <= 1e-3, "area {}", value("pl2_area"));
    }

    /// The Properties palette's Length and Area for a curve-fit polyline are the
    /// drawn curve's (its arcs): AutoCAD's LIST reads length 391.32831083 and
    /// area 16443.85251542 for the same frame.
    #[test]
    fn pedit_fit_palette_length_and_area_are_the_drawn_arcs() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut frame = LwPolyline::new();
        frame.vertices = [(300.0, 200.0), (400.0, 200.0), (420.0, 280.0), (340.0, 320.0), (270.0, 260.0)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(frame));
        app.tabs[i].scene.select_entities(&[handle]);

        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("F");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

        let source = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .cloned()
            .expect("the curve-fit polyline");
        let (sections, _) = app.entity_property_sections(i, handle, &source, &Vec::new(), None, 0);
        let value = |field: &str| -> f64 {
            let text = sections
                .iter()
                .flat_map(|section| section.props.iter())
                .find(|property| property.field == field)
                .map(|property| match &property.value {
                    crate::scene::model::object::PropValue::ReadOnly(text) => text.clone(),
                    other => panic!("{field} is not a read-only row: {other:?}"),
                })
                .unwrap_or_else(|| panic!("the palette has no {field} row"));
            crate::entities::common::parse_f64(&text).unwrap_or_else(|| panic!("{field} is {text}"))
        };
        assert!((value("pl2_length") - 391.32831083).abs() <= 1e-3, "length {}", value("pl2_length"));
        assert!((value("pl2_area") - 16443.85251542).abs() <= 1e-3, "area {}", value("pl2_area"));
    }

    /// The PEDIT selection prompt with nothing selected is AutoCAD's text.
    #[test]
    fn pedit_selection_prompt_is_autocad_text() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let prompt = app.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        assert_eq!(prompt.as_deref(), Some("Select polyline or [Multiple]:"));
    }

    /// The option prompts, typed token by token on a selected polyline, are
    /// AutoCAD's text: Close for an open polyline, the vertex prompt with Regen
    /// and eXit, and Open for a closed polyline.
    #[test]
    fn pedit_option_prompts_are_autocad_text_token_by_token() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        let prompt = |app: &OpenCADStudio| app.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        assert_eq!(
            prompt(&app).as_deref(),
            Some("Enter an option [Close/Join/Width/Edit vertex/Fit/Spline/Decurve/Ltype gen/Reverse/Undo]:")
        );
        let _ = app.feed_active_cmd("E");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("Enter a vertex editing option [Next/Previous/Break/Insert/Move/Regen/Straighten/Tangent/Width/eXit] <N>:")
        );
        let _ = app.feed_active_cmd("X");
        let _ = app.feed_active_cmd("C");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].active_cmd.is_none(), "Enter ends the command");
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        assert_eq!(
            prompt(&app).as_deref(),
            Some("Enter an option [Open/Join/Width/Edit vertex/Fit/Spline/Decurve/Ltype gen/Reverse/Undo]:"),
            "a closed polyline offers Open, not Close"
        );
    }

    /// Enter at the option prompt ends PEDIT quietly: no "Command cancelled." and
    /// no "PEDIT: applied." after a Fit.
    #[test]
    fn pedit_enter_ends_quietly_with_no_applied_or_cancelled_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("F");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(app.tabs[i].active_cmd.is_none());
        let log = app.command_line.history_plain_text();
        assert!(!log.contains("PEDIT: applied."), "{log}");
        assert!(!log.contains("Command cancelled."), "{log}");
    }

    /// An unknown keyword at the PEDIT option prompt is refused with AutoCAD's
    /// message, and the prompt stays up.
    #[test]
    fn pedit_unknown_option_is_invalid_option_keyword_token_by_token() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("ZZ");
        assert!(app.command_line.history_plain_text().contains("Invalid option keyword."));
        assert!(app.tabs[i].active_cmd.is_some(), "the option prompt stays up");
    }

    /// Join on a closed polyline is refused with AutoCAD's reason, and the option
    /// prompt stays up.
    #[test]
    fn pedit_join_on_a_closed_polyline_is_refused_with_autocad_text() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut frame = spline_frame();
        frame.is_closed = true;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(frame));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("J");
        assert!(app.command_line.history_plain_text().contains("Can't join to a closed polyline"));
        assert!(app.tabs[i].active_cmd.is_some(), "the option prompt stays up");
    }

    /// A vertex range edit of a spline-fit polyline is refused with a message, and
    /// the polyline is unchanged, rather than leaving its fitted curve stale.
    #[test]
    fn vertex_range_of_a_spline_fit_polyline_is_refused_and_unchanged() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        let _ = app.handle_pedit_op(handle, PeditOp::Spline { spline_type: 6, segments: 8 });
        let before = app.tabs[i].scene.document.get_entity(handle).cloned();
        assert!(
            matches!(before, Some(codec::EntityType::Polyline2D(ref p)) if p.flags.is_spline_fit()),
            "the polyline is spline-fit"
        );
        let _ = app.handle_pedit_op(
            handle,
            PeditOp::VertexRange { first: 1, last: 2, split: false },
        );
        assert!(
            app.command_line.history_plain_text().contains("cannot be edited yet"),
            "the refusal says the range is not editable yet"
        );
        assert_eq!(app.tabs[i].scene.document.get_entity(handle).cloned(), before);
    }

    /// U after the only operation of the command says AutoCAD's completed-undo
    /// line, and the drawing is back to the polyline it was.
    #[test]
    fn pedit_undo_of_the_only_operation_says_the_command_is_completely_undone() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(codec::EntityType::LwPolyline(spline_frame()));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("PEDIT"));
        let _ = app.feed_active_cmd("F");
        let _ = app.feed_active_cmd("U");
        assert!(
            app.command_line.history_plain_text().contains("Command has been completely undone."),
            "{}",
            app.command_line.history_plain_text()
        );
        assert!(matches!(
            app.tabs[i].scene.document.get_entity(handle),
            Some(codec::EntityType::LwPolyline(_))
        ));
    }
}
