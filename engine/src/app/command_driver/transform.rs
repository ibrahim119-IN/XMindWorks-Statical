use super::*;
use crate::modules::draw::modify::stretch::{
    plan_readable_plane, point_in_stretch_windows, stretch_supports,
    stretch_touches, StretchRegion,
};
use crate::scene::parametric_constraints::ParametricRef;

impl OpenCADStudio {
    pub(super) fn handle_transform_selected(&mut self, mut handles: Vec<Handle>, transform: crate::command::EntityTransform) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.tabs[i].active_cmd = None;
            return Some(Task::none());
        }
        if matches!(&transform, crate::command::EntityTransform::Translate(_)) {
            let scope = self.tabs[i].current_parametric_scope();
            handles = self.tabs[i]
                .scene
                .parametric_connected_handles(scope, &handles, false);
            self.retain_unlocked_targets(i, &mut handles);
        }
        let changes_sections = match &transform {
            crate::command::EntityTransform::Scale { factor, .. } => *factor != 1.0,
            crate::command::EntityTransform::Affine(transform) => {
                let m = &transform.matrix.m;
                let columns = [
                    glam::DVec3::new(m[0][0], m[1][0], m[2][0]),
                    glam::DVec3::new(m[0][1], m[1][1], m[2][1]),
                    glam::DVec3::new(m[0][2], m[1][2], m[2][2]),
                ];
                !(columns.iter().all(|column| {
                    (column.x.hypot(column.y).hypot(column.z) - 1.0).abs() <= 1e-9
                }) && columns[0].dot(columns[1]).abs() <= 1e-9
                    && columns[0].dot(columns[2]).abs() <= 1e-9
                    && columns[1].dot(columns[2]).abs() <= 1e-9)
            }
            _ => false,
        };
        if changes_sections {
            let expanded = self.tabs[i].scene.handles_expanded_for_viewport_boundaries(&handles);
            if expanded.iter().any(|handle| {
                self.tabs[i].scene.document.get_entity(*handle).is_some_and(|entity| {
                    crate::structural::carries_record(entity.common(), &self.tabs[i].scene.document)
                })
            }) {
                self.command_line.push_error("SCALE does not change structural sections; use Properties to change a size.");
                self.tabs[i].scene.clear_preview_wire();
                self.tabs[i].active_cmd = None;
                return Some(Task::none());
            }
        }
        let label = self.history_label_from_active_cmd(i, "MOVE");
        // A translation carries its complete connected constraint
        // component so each member keeps its own dimensions. Other
        // transforms retain their selected-object behavior.
        // ROTATE turns a viewport's boundary with it, which the viewport's own rectangle
        // does not record as a delta; such a rotation takes one full undo step.
        let prepared = match &transform {
            crate::command::EntityTransform::Rotate { .. } => {
                self.tabs[i].scene.viewport_rotation_prepare(&handles)
            }
            _ => Vec::new(),
        };
        let pending = if prepared.is_empty() {
            self.begin_undo(i, label, handles.len(), true)
        } else {
            self.push_undo_snapshot(i, "ROTATE");
            None
        };
        self.tabs[i].scene.transform_entities(&handles, &transform);
        if !prepared.is_empty() {
            let turn_view = self.vp_rotate_assoc;
            self.tabs[i]
                .scene
                .viewport_rotation_finish(&prepared, &transform, turn_view);
        }
        self.apply_inferred_constraints(i, &handles);
        self.tabs[i].dirty = true;
        self.tabs[i].scene.clear_preview_wire();
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.restore_pre_cmd_tangent();
        self.refresh_properties();
        if let Some(p) = pending {
            self.commit_undo_delta(i, p);
        }
        None
    }

    pub(super) fn handle_copy_selected(&mut self, mut handles: Vec<Handle>, transform: crate::command::EntityTransform) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            return Some(Task::none());
        }
        if self.tabs[i]
            .active_cmd
            .as_ref()
            .and_then(|command| command.grip_mode_command())
            .is_some_and(|command| command.copy())
        {
            self.begin_grip_copy_history_group(i);
        }
        // Every placement of a COPY run is one undo step once the run ends.
        self.begin_line_history_group(i);
        let label = self.history_label_from_active_cmd(i, "COPY");
        // Copying a dimension clones a *D block record, so gate delta on
        // the selection being dimension-free.
        let delta_safe = self.delta_copy_safe(i, &handles);
        let pending = self.begin_undo(i, label, handles.len(), delta_safe);
        let new_handles = self.tabs[i].scene.copy_entities(&handles, &transform);
        self.tabs[i].dirty = true;
        self.tabs[i].scene.deselect_all();
        for h in new_handles {
            self.tabs[i].scene.select_entity(h, false);
        }
        self.tabs[i].scene.clear_preview_wire();
        let prompt = self.tabs[i].active_cmd.as_ref().map(|c| c.prompt());
        if let Some(p) = prompt {
            self.command_line.push_info(&p);
        }
        self.refresh_properties();
        if let Some(pd) = pending {
            self.commit_undo_delta(i, pd);
        }
        None
    }

    /// STRETCH's crossing-window stage. The feedback selection below replaces the
    /// live selection, so `selection_before` (the selection STRETCH began with) is
    /// carried to the command this stage leaves active, and from there to the undo
    /// step of the whole STRETCH.
    pub(super) fn handle_stretch_window(
        &mut self,
        mut handles: Vec<Handle>,
        windows: Vec<StretchRegion>,
        selection_before: Vec<Handle>,
    ) {
        let i = self.active_tab;
        // Accumulate what each area selects: a crossing window or polygon takes
        // what it touches, an enclosing window (W) takes what lies wholly inside
        // it. Keep STRETCH in its selection stage; Enter advances to the base point.
        for region in &windows {
            match region {
                StretchRegion::Window { min, max } => {
                    handles.extend(
                        self.tabs[i]
                            .scene
                            .interaction_handles_in_world_aabb([min.x, min.y, max.x, max.y])
                            .into_iter(),
                    );
                }
                StretchRegion::Enclosed { min, max } => {
                    // An enclosing window takes the objects whose whole extent lies inside
                    // it. The candidates come from the world box, as a crossing window's
                    // do, so an object off the visible canvas or on a locked layer is seen
                    // and reported; each candidate is kept only when its extent is inside.
                    let scene = &self.tabs[i].scene;
                    handles.extend(
                        scene
                            .interaction_handles_in_world_aabb([min.x, min.y, max.x, max.y])
                            .into_iter()
                            .filter(|handle| {
                                scene.document.get_entity(*handle).is_some_and(|entity| {
                                    let (lo, hi) =
                                        crate::scene::convert::tess::entity_bounds_in(
                                            &scene.document,
                                            entity,
                                        );
                                    lo[0] >= min.x
                                        && lo[1] >= min.y
                                        && hi[0] <= max.x
                                        && hi[1] <= max.y
                                })
                            }),
                    );
                }
                StretchRegion::Polygon(points) => {
                    handles.extend(self.path_hit_handles(points, true, true));
                }
            }
        }

        handles.sort_unstable_by_key(|handle| handle.value());
        handles.dedup();
        self.retain_unlocked_targets(i, &mut handles);

        if handles.is_empty() {
            self.command_line
                .push_output(crate::t!("STRETCH: nothing crosses the window.").as_ref());
        } else {
            // Visual feedback must only highlight entities that actually have a
            // stretchable point inside one of the crossing windows. `handles` can
            // contain the whole candidate/preselection set, while `windows` decides
            // which vertices will really move.
            let point_inside =
                |point: glam::DVec3| point_in_stretch_windows(&windows, point);

            let mut visual_handles = Vec::new();

            for &handle in &handles {
                let wires = self.tabs[i].scene.wire_models_for(&[handle]);

                // Vertices, and for whole-object kinds their anchor snap (not
                // quadrants or tessellated display points), decide the selection.
                let affected = stretch_touches(&wires, &windows);

                if affected {
                    visual_handles.push(handle);
                }
            }

            self.tabs[i].scene.deselect_all();
            self.tabs[i].scene.select_entities(&visual_handles);
            self.refresh_selected_grips();
            // STRETCH temporary grips: keep only the actual vertices/endpoints
            // that lie inside one of the accumulated crossing windows.
            //
            // Mid-segment grips are deliberately excluded: STRETCH moves vertices,
            // not the midpoint affordances used by normal grip editing.
            let mut stretch_grips = Vec::new();
            let mut stretch_grip_handles = Vec::new();

            for (handle, grip) in std::mem::take(&mut self.tabs[i].selected_grip_handles)
                .into_iter()
                .zip(std::mem::take(&mut self.tabs[i].selected_grips))
            {
                if !grip.is_midpoint && point_inside(grip.world) {
                    stretch_grip_handles.push(handle);
                    stretch_grips.push(grip);
                }
            }

            self.tabs[i].selected_grip_handles = stretch_grip_handles;
            self.tabs[i].selected_grips = stretch_grips;
        }

        use crate::command::CadCommand;
        use crate::modules::draw::modify::stretch::StretchCommand;

        let wires = self.tabs[i].scene.wire_models_for(&handles);
        let sources = crate::modules::draw::modify::stretch::stretch_sources(
            &self.tabs[i].scene.document,
            &handles,
        );

        let cmd = StretchCommand::with_windows(handles, wires, windows, selection_before)
            .with_sources(sources);

        self.command_line.push_info(&CadCommand::prompt(&cmd));
        self.tabs[i].active_cmd = Some(Box::new(cmd));
    }

    /// Test entry point for the entity stage with no crossing window before it. The
    /// selection at the call is the one the undo step starts from, as it was before
    /// the STRETCH command carried its own selection baseline.
    #[cfg(test)]
    pub(super) fn handle_stretch_entities(
        &mut self,
        handles: Vec<Handle>,
        windows: Vec<StretchRegion>,
        delta: glam::DVec3,
    ) -> Option<Task<Message>> {
        let selection_before: Vec<Handle> =
            self.tabs[self.active_tab].scene.selected.iter().copied().collect();
        self.handle_stretch_entities_with_selection(handles, windows, delta, selection_before)
    }

    /// STRETCH's entity stage. `selection_before` is the selection the command began
    /// with: the undo step restores it, not the crossing windows' feedback selection.
    pub(super) fn handle_stretch_entities_with_selection(
        &mut self,
        mut handles: Vec<Handle>,
        windows: Vec<StretchRegion>,
        delta: glam::DVec3,
        selection_before: Vec<Handle>,
    ) -> Option<Task<Message>> {
        let i = self.active_tab;
        self.retain_unlocked_targets(i, &mut handles);
        if handles.is_empty() {
            self.tabs[i].active_cmd = None;
            return Some(Task::none());
        }
        let structural = handles.iter().any(|handle| {
            matches!(
                self.tabs[i].scene.document.get_entity(*handle),
                Some(codec::EntityType::Dimension(_))
            )
        });
        let mut pending = self.begin_undo(i, "STRETCH", handles.len(), !structural);
        if let Some(pending) = pending.as_mut() {
            pending.selected_before = selection_before;
        }
        let mut count = 0usize;
        let mut changed_handles = Vec::new();
        let mut driven_refs = Vec::new();

        // Helper: is DXF point (x, y) inside the world-space window?
        // Drawing plane is world XY (= DXF XY).
        let in_win = |x: f64, y: f64| -> bool {
            windows.iter().any(|region| region.contains_xy(x, y))
        };

        // Dimensions whose points moved — their baked *D block is
        // stale afterwards and must be dropped (see #398 / #372).
        let mut stretched_dims: Vec<codec::Handle> = Vec::new();
        // Heavy polylines on a plane STRETCH cannot read in plan are left as they are.
        let mut refused_plan = 0usize;
        // Kinds STRETCH does not move that a window touches: left unchanged, reported.
        let mut unsupported = 0usize;
        for handle in &handles {
            let before = self.tabs[i].scene.document.get_entity_arc(*handle);
            let plan_readable = match before.as_deref() {
                Some(codec::EntityType::Polyline2D(p)) => {
                    plan_readable_plane(p.normal, p.elevation).is_some()
                }
                Some(codec::EntityType::LwPolyline(p)) => {
                    plan_readable_plane(p.normal, p.elevation).is_some()
                }
                _ => true,
            };
            if !plan_readable {
                refused_plan += 1;
                continue;
            }
            if let Some(entity) = before.as_deref() {
                use crate::scene::parametric_constraints::ParametricRef;
                match entity {
                    codec::EntityType::Line(line) => {
                        if in_win(line.start.x, line.start.y) {
                            driven_refs.push(ParametricRef::point(*handle, 0));
                        }
                        if in_win(line.end.x, line.end.y) {
                            driven_refs.push(ParametricRef::point(*handle, 1));
                        }
                    }
                    codec::EntityType::LwPolyline(polyline) => {
                        if let Some(plane) =
                            plan_readable_plane(polyline.normal, polyline.elevation)
                        {
                            for (index, vertex) in polyline.vertices.iter().enumerate() {
                                let world = plane.point_at([vertex.location.x, vertex.location.y]);
                                if in_win(world[0], world[1]) {
                                    driven_refs.push(ParametricRef::point(
                                        *handle,
                                        index as i32,
                                    ));
                                }
                            }
                        }
                    }
                    codec::EntityType::Polyline2D(polyline) => {
                        if let Some(plane) =
                            plan_readable_plane(polyline.normal, polyline.elevation)
                        {
                            for (index, vertex) in polyline.vertices.iter().enumerate() {
                                let world = plane.point_at([vertex.location.x, vertex.location.y]);
                                if in_win(world[0], world[1]) {
                                    driven_refs.push(ParametricRef::point(
                                        *handle,
                                        index as i32,
                                    ));
                                }
                            }
                        }
                    }
                    codec::EntityType::Circle(circle) => {
                        // The centre's world position, through the circle's own plane.
                        let plane = crate::entities::curve::ocs_plane(
                            circle.normal,
                            circle.center.z,
                        );
                        let world = plane.point_at([circle.center.x, circle.center.y]);
                        if in_win(world[0], world[1]) {
                            driven_refs.push(ParametricRef::center(*handle));
                        }
                    }
                    _ => {}
                }
            }
            let Some(entity) = self.tabs[i].scene.document.get_entity_mut(*handle) else {
                continue;
            };
            // The one STRETCH rule the preview also uses (see `stretch_entity`).
            let Some(moved) = crate::modules::draw::modify::stretch::stretch_entity(
                entity, &windows, delta,
            ) else {
                if !stretch_supports(entity) {
                    let wires = self.tabs[i].scene.wire_models_for(&[*handle]);
                    if stretch_touches(&wires, &windows) {
                        unsupported += 1;
                    }
                }
                continue;
            };
            if let (codec::EntityType::Arc(old), codec::EntityType::Arc(new)) =
                (&*entity, &moved)
            {
                if old.center != new.center {
                    driven_refs.push(ParametricRef::center(*handle));
                }
            }
            if matches!(moved, codec::EntityType::Dimension(_)) {
                stretched_dims.push(*handle);
            }
            *entity = moved;
            if let Some(before) = before {
                self.tabs[i].scene.record_undo_before(*handle, Some(before));
            }
            self.tabs[i].scene.mark_entity_dirty(*handle);
            changed_handles.push(*handle);
            count += 1;
        }
        // A stretched dimension renders through its baked *D block when
        // one exists (file roundtrip) — drop it so tessellation falls
        // back to the live points and the next save re-bakes. (#372)
        for h in stretched_dims {
            self.tabs[i].scene.invalidate_dim_block_recorded(h);
        }

        // Geometry was edited in place via get_entity_mut, which the
        // scene's tessellation cache doesn't observe. Re-tessellate the
        // moved entities so the viewport reflects the stretch right away
        // instead of only on the next unrelated redraw. See #95.
        if count > 0 {
            let changes: Vec<_> = changed_handles
                .iter()
                .map(|&handle| (handle, crate::scene::ChangeKind::Modified))
                .collect();
            self.tabs[i].scene.bump_entities_with_parametric_policy(
                &changes,
                &driven_refs,
                self.constraint_solve_mode && !driven_refs.is_empty(),
            );
            self.apply_inferred_constraints(i, &changed_handles);
        }
        self.tabs[i].dirty = true;
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].scene.clear_preview_wire();
        self.restore_pre_cmd_tangent();
        if refused_plan > 0 {
            self.command_line.push_error(
                crate::t!(
                    "STRETCH: a polyline whose plane is not parallel to the drawing plane cannot be stretched in plan; it is unchanged."
                )
                .as_ref(),
            );
        }
        if unsupported > 0 {
            self.command_line.push_error(
                crate::tf!(
                    "STRETCH: {unsupported} object(s) of a type STRETCH does not move are unchanged.", unsupported = unsupported
                )
                .as_ref(),
            );
        }
        // A solve the constraints refuse leaves the stretch unchanged: the commit
        // below rolls it back and reports why, so no success line is written.
        if !self.tabs[i].scene.parametric_solve_refused()
            && self.tabs[i].scene.structural_follow_refusal.is_none()
        {
            self.command_line.push_output(
                crate::tf!("STRETCH: {count} entity(ies) stretched.", count = count).as_ref(),
            );
        }
        self.refresh_properties();
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        None
    }
}

#[cfg(test)]
mod copy_clipboard_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;

    fn line(app: &mut OpenCADStudio, y: f64) -> codec::Handle {
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, y, 0.0),
            Vector3::new(4.0, y, 0.0),
        )))
    }

    /// COPY places copies and never changes the Paste clipboard: copying bracket A
    /// with Ctrl+C and then COPY on bracket B keeps A on the clipboard, with its base
    /// point, and the command line does not claim a clipboard copy. (M3-005)
    #[test]
    fn copy_does_not_change_the_paste_clipboard() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let a = line(&mut app, 0.0);
        let b = line(&mut app, 10.0);
        app.copy_entities_to_clipboard(i, &[a], DVec3::ZERO);
        assert_eq!(app.clipboard.len(), 1);
        app.tabs[i].scene.deselect_all();
        app.tabs[i].scene.select_entities(&[b]);
        succeeds(&mut app, |a| a.run_command_line("COPY"));
        let _ = app.feed_active_cmd("2,10");
        assert_eq!(app.clipboard.len(), 1, "the clipboard still holds only A");
        assert_eq!(app.clipboard_base, DVec3::ZERO, "its base point is unchanged");
        assert!(
            !app.command_line.history_plain_text().contains("copied to clipboard"),
            "COPY does not report a clipboard copy"
        );
    }
}

#[cfg(test)]
mod stretch_commit_tests {
    use crate::app::OpenCADStudio;
    use crate::modules::draw::modify::stretch::StretchRegion;
    use codec::entities::{Arc as ArcEnt, Circle as CircleEnt, Spline as SplineEnt};
    use codec::types::Vector3;
    use codec::EntityType;
    use glam::DVec3;
    use std::f64::consts::{FRAC_PI_2, TAU};

    fn window(min: (f64, f64), max: (f64, f64)) -> StretchRegion {
        StretchRegion::Window {
            min: DVec3::new(min.0, min.1, -1.0e9),
            max: DVec3::new(max.0, max.1, 1.0e9),
        }
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn spline(controls: &[(f64, f64)]) -> SplineEnt {
        let mut spline = SplineEnt::new();
        spline.degree = 3;
        spline.control_points = controls.iter().map(|&(x, y)| Vector3::new(x, y, 0.0)).collect();
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        spline
    }

    /// STRETCH commit moves the control points inside the crossing window by
    /// the displacement and leaves the others where they are.
    #[test]
    fn spline_stretch_commit_moves_control_points_inside_the_window() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::Spline(spline(&[
            (0.0, 0.0),
            (1.0, 2.0),
            (2.0, -1.0),
            (3.0, 1.0),
            (4.0, 0.0),
        ])));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((0.5, -1.5), (2.5, 2.5))],
            DVec3::new(0.5, 0.5, 0.0),
        );
        let Some(EntityType::Spline(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the spline is still in the drawing");
        };
        let expected = [(0.0, 0.0), (1.5, 2.5), (2.5, -0.5), (3.0, 1.0), (4.0, 0.0)];
        assert_eq!(after.control_points.len(), expected.len());
        for (point, (x, y)) in after.control_points.iter().zip(expected) {
            assert!(
                (point.x - x).abs() <= 1e-9 && (point.y - y).abs() <= 1e-9,
                "control point ({}, {}) expected ({x}, {y})",
                point.x,
                point.y
            );
        }
    }

    /// An arc with one endpoint inside the window moves that endpoint and keeps
    /// its bulge: the sweep stays the same and the other end does not move.
    #[test]
    fn arc_stretch_moves_the_endpoint_inside_and_keeps_its_bulge() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut arc = ArcEnt::new();
        arc.radius = 1.0;
        arc.start_angle = 0.0;
        arc.end_angle = FRAC_PI_2;
        let handle = app.tabs[i].scene.add_entity(EntityType::Arc(arc));
        // Encloses the start point (1, 0) only.
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((0.9, -0.1), (1.1, 0.1))],
            DVec3::new(0.0, 0.5, 0.0),
        );
        let Some(EntityType::Arc(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the arc is still in the drawing");
        };
        let at = |angle: f64| {
            DVec3::new(
                after.center.x + after.radius * angle.cos(),
                after.center.y + after.radius * angle.sin(),
                0.0,
            )
        };
        let start = at(after.start_angle);
        let end = at(after.end_angle);
        assert!((start - DVec3::new(1.0, 0.5, 0.0)).length() <= 1e-9, "start moved to {start:?}");
        assert!((end - DVec3::new(0.0, 1.0, 0.0)).length() <= 1e-9, "other end stays at {end:?}");
        let sweep = (after.end_angle - after.start_angle).rem_euclid(TAU);
        assert!((sweep - FRAC_PI_2).abs() <= 1e-9, "bulge kept: sweep {sweep}");
    }

    /// An arc whose centre alone is inside the window has no endpoint there, so
    /// it does not move; only circles and ellipses move by their centre.
    #[test]
    fn arc_stretch_ignores_a_centre_inside_the_window() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut arc = ArcEnt::new();
        arc.radius = 1.0;
        arc.start_angle = 0.0;
        arc.end_angle = FRAC_PI_2;
        let handle = app.tabs[i].scene.add_entity(EntityType::Arc(arc));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((-0.1, -0.1), (0.1, 0.1))],
            DVec3::new(3.0, 0.0, 0.0),
        );
        let Some(EntityType::Arc(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the arc is still in the drawing");
        };
        assert!(
            after.center.x.abs() <= 1e-12 && after.center.y.abs() <= 1e-12,
            "centre moved to {:?}",
            after.center
        );
    }

    /// A circle whose centre is inside the window moves whole.
    #[test]
    fn circle_stretch_moves_whole_when_its_centre_is_inside() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut circle = CircleEnt::new();
        circle.radius = 1.0;
        let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((-0.1, -0.1), (0.1, 0.1))],
            DVec3::new(2.0, 0.0, 0.0),
        );
        let Some(EntityType::Circle(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the circle is still in the drawing");
        };
        assert!((after.center.x - 2.0).abs() <= 1e-12 && after.center.y.abs() <= 1e-12);
    }

    fn plan_points(points: &[(f64, f64, f64)]) -> Vec<Vector3> {
        points.iter().map(|&(x, y, z)| Vector3::new(x, y, z)).collect()
    }

    /// A LWPOLYLINE on a plane STRETCH cannot read in plan is refused and says
    /// so, as a heavy POLYLINE is; it is never skipped silently.
    #[test]
    fn lwpolyline_on_an_upright_plane_is_refused_and_unchanged() {
        use codec::entities::{LwPolyline, LwVertex};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = LwPolyline::new();
        pl.normal = Vector3::new(0.0, 1.0, 0.0);
        pl.vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(10.0, 0.0),
            LwVertex::from_coords(20.0, 0.0),
        ];
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(pl));
        let before = app.tabs[i].scene.document.get_entity(handle).cloned();
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(app.tabs[i].scene.document.get_entity(handle).cloned(), before);
        assert!(
            app.command_line.history_plain_text().contains("not parallel"),
            "STRETCH says why the polyline is unchanged"
        );
    }

    /// A LWPOLYLINE on a plane parallel to the drawing (normal -Z, elevation 5)
    /// moves its vertex in the window by the plan displacement, through its own
    /// plane: its normal and elevation are kept, not rewritten to world Z.
    #[test]
    fn lwpolyline_stretch_moves_through_its_plane_and_keeps_it() {
        use codec::entities::{LwPolyline, LwVertex};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = LwPolyline::new();
        pl.normal = Vector3::new(0.0, 0.0, -1.0);
        pl.elevation = 5.0;
        pl.vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(-10.0, 0.0),
            LwVertex::from_coords(-20.0, 0.0),
        ];
        let before = pl.clone();
        let plane = crate::entities::curve::ocs_plane(before.normal, before.elevation);
        // The window is around the second vertex's world position, whatever the
        // OCS axes of this normal are.
        let inside = plane.point_at([-10.0, 0.0]);
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(pl));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window(
                (inside[0] - 1.0, inside[1] - 1.0),
                (inside[0] + 1.0, inside[1] + 1.0),
            )],
            DVec3::new(0.0, 5.0, 0.0),
        );
        let Some(EntityType::LwPolyline(after)) = app.tabs[i].scene.document.get_entity(handle)
        else {
            panic!("the polyline is still in the drawing");
        };
        assert_eq!(after.normal, before.normal, "the normal is kept");
        assert_eq!(after.elevation, before.elevation, "the elevation is kept");
        let world = |v: &LwVertex| {
            crate::entities::curve::ocs_plane(after.normal, after.elevation)
                .point_at([v.location.x, v.location.y])
        };
        let moved = world(&after.vertices[1]);
        assert!(
            (moved[0] - inside[0]).abs() < 1e-9 && (moved[1] - (inside[1] + 5.0)).abs() < 1e-9,
            "the vertex in the window moved by the plan displacement: {moved:?}"
        );
        let expected = plane.point_at([before.vertices[0].location.x, before.vertices[0].location.y]);
        let kept = world(&after.vertices[0]);
        assert!(
            (kept[0] - expected[0]).abs() < 1e-9 && (kept[1] - expected[1]).abs() < 1e-9,
            "a vertex outside the window stays put"
        );
    }

    /// A heavy POLYLINE vertex inside the window moves by the whole
    /// displacement: (10, 0, 0) + (0, 5, 0) is (10, 5, 0).
    #[test]
    fn heavy_polyline_stretch_moves_the_vertex_by_the_full_displacement() {
        use codec::entities::{Polyline2D, Vertex2D};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = Polyline2D::new();
        pl.vertices = plan_points(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (20.0, 0.0, 0.0)])
            .into_iter()
            .map(Vertex2D::new)
            .collect();
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline2D(pl));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        let Some(EntityType::Polyline2D(after)) = app.tabs[i].scene.document.get_entity(handle)
        else {
            panic!("the polyline is still in the drawing");
        };
        let moved: Vec<_> = after.vertices.iter().map(|v| v.location).collect();
        assert_eq!(moved[1], Vector3::new(10.0, 5.0, 0.0));
        assert_eq!(moved[0], Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(moved[2], Vector3::new(20.0, 0.0, 0.0));
    }

    /// The plain POLYLINE entity is tested in the drawing plane (X and Y) and
    /// moved by the full displacement. Its vertex (10, 0, 0) is inside the window
    /// and must end at (10, 5, 0), not at (10, 0, 5).
    #[test]
    fn plain_polyline_stretch_tests_the_drawing_plane_and_moves_in_three_dimensions() {
        use codec::entities::Polyline;
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline(Polyline::from_points(
            plan_points(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (20.0, 0.0, 0.0)]),
        )));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        let Some(EntityType::Polyline(after)) = app.tabs[i].scene.document.get_entity(handle)
        else {
            panic!("the polyline is still in the drawing");
        };
        assert_eq!(after.vertices[1].location, Vector3::new(10.0, 5.0, 0.0));
        assert_eq!(after.vertices[0].location, Vector3::new(0.0, 0.0, 0.0));
    }

    /// A 3D polyline vertex inside the window moves by the 3D displacement, so
    /// a Z component of the displacement is applied too.
    #[test]
    fn polyline3d_stretch_moves_vertices_inside_the_window_in_three_dimensions() {
        use codec::entities::{Polyline3D, Vertex3DPolyline};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = Polyline3D::new();
        pl.vertices = plan_points(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (20.0, 0.0, 0.0)])
            .into_iter()
            .map(Vertex3DPolyline::new)
            .collect();
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline3D(pl));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 2.0),
        );
        let Some(EntityType::Polyline3D(after)) = app.tabs[i].scene.document.get_entity(handle)
        else {
            panic!("the 3D polyline is still in the drawing");
        };
        assert_eq!(after.vertices[1].position, Vector3::new(10.0, 5.0, 2.0));
        assert_eq!(after.vertices[0].position, Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(after.vertices[2].position, Vector3::new(20.0, 0.0, 0.0));
    }

    /// A heavy POLYLINE at elevation 5 has vertices on that plane, so a Z in the
    /// displacement does not move them off it: the vertex moves in plan, its Z and
    /// the entity's elevation stay 5.
    #[test]
    fn heavy_polyline_at_elevation_five_ignores_the_z_of_the_displacement() {
        use codec::entities::{Polyline2D, Vertex2D};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = Polyline2D::new();
        pl.elevation = 5.0;
        pl.normal = Vector3::new(0.0, 0.0, 1.0);
        pl.vertices = plan_points(&[(0.0, 0.0, 5.0), (10.0, 0.0, 5.0), (20.0, 0.0, 5.0)])
            .into_iter()
            .map(Vertex2D::new)
            .collect();
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline2D(pl));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 3.0),
        );
        let Some(EntityType::Polyline2D(after)) = app.tabs[i].scene.document.get_entity(handle)
        else {
            panic!("the polyline is still in the drawing");
        };
        assert_eq!(after.elevation, 5.0);
        assert_eq!(after.vertices[1].location, Vector3::new(10.0, 5.0, 5.0));
        assert_eq!(after.vertices[0].location, Vector3::new(0.0, 0.0, 5.0));
        assert_eq!(after.vertices[2].location, Vector3::new(20.0, 0.0, 5.0));
    }

    /// A heavy POLYLINE on a plane whose normal is not +/-Z has no plan view to be
    /// stretched in: STRETCH refuses it, says so, and leaves it unchanged.
    #[test]
    fn heavy_polyline_on_an_upright_plane_is_refused_and_unchanged() {
        use codec::entities::{Polyline2D, Vertex2D};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut pl = Polyline2D::new();
        pl.normal = Vector3::new(1.0, 0.0, 0.0);
        pl.vertices = plan_points(&[(0.0, 0.0, 0.0), (10.0, 0.0, 0.0), (20.0, 0.0, 0.0)])
            .into_iter()
            .map(Vertex2D::new)
            .collect();
        let handle = app.tabs[i].scene.add_entity(EntityType::Polyline2D(pl));
        let before = app.tabs[i].scene.document.get_entity(handle).cloned();
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((9.0, -1.0), (11.0, 1.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(app.tabs[i].scene.document.get_entity(handle).cloned(), before);
        assert!(
            app.command_line.history_plain_text().contains("not parallel"),
            "STRETCH says why the polyline is unchanged"
        );
    }

    /// The preview STRETCH shows for `handles` once the base point and the
    /// second point `pt` are picked, as the viewport asks the host for them.
    fn stretch_preview_points(
        app: &mut OpenCADStudio,
        handles: Vec<codec::Handle>,
        window: StretchRegion,
        base: DVec3,
        pt: DVec3,
    ) -> Vec<[f32; 3]> {
        use crate::command::CadCommand;
        use crate::modules::draw::modify::stretch::{stretch_sources, StretchCommand};
        let i = app.active_tab;
        let wires = app.tabs[i].scene.wire_models_for(&handles);
        let sources = stretch_sources(&app.tabs[i].scene.document, &handles);
        let mut cmd = StretchCommand::preselected(handles, wires, window).with_sources(sources);
        cmd.on_point(base);
        app.tabs[i].active_cmd = Some(Box::new(cmd));
        app.dyn_command_preview_wires(i, pt)
            .into_iter()
            .filter(|wire| wire.name != "rubber_band")
            .flat_map(|wire| wire.points.into_iter().chain(wire.text_verts.into_iter().map(|v| v.pos)))
            .collect()
    }

    /// The points of `handle` as the drawing holds it now.
    fn drawn_points(app: &OpenCADStudio, handle: codec::Handle) -> Vec<[f32; 3]> {
        let i = app.active_tab;
        let entity = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .expect("the entity is in the drawing")
            .clone();
        app.tabs[i]
            .scene
            .wires_for_entities(&[entity])
            .into_iter()
            .flat_map(|wire| wire.points.into_iter().chain(wire.text_verts.into_iter().map(|v| v.pos)))
            .collect()
    }

    /// Commits STRETCH of one entity by `pt - base` and checks that the preview
    /// shown before the commit has exactly the committed geometry. Returns the
    /// committed points for further checks.
    fn assert_stretch_preview_matches_commit(
        entity: EntityType,
        window: StretchRegion,
        base: DVec3,
        pt: DVec3,
    ) -> Vec<[f32; 3]> {
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(entity);
        let shown = stretch_preview_points(&mut app, vec![handle], window.clone(), base, pt);
        let original = drawn_points(&app, handle);
        let _ = app.handle_stretch_entities(vec![handle], vec![window], pt - base);
        let committed = drawn_points(&app, handle);
        assert!(!committed.is_empty(), "the entity has geometry to compare");
        assert_eq!(shown.len(), committed.len(), "preview and commit point counts");
        // A NaN is a pen-up separator in a wire: it matches the same separator.
        let same = |a: f32, b: f32| (a.is_nan() && b.is_nan()) || (a - b).abs() <= 1e-4;
        for (got, want) in shown.iter().zip(&committed) {
            assert!(
                same(got[0], want[0]) && same(got[1], want[1]) && same(got[2], want[2]),
                "preview point {got:?} differs from the commit {want:?}"
            );
        }
        assert_ne!(committed, original, "the commit moved the entity");
        committed
    }

    /// A POINT moves by its location, a SOLID by the corners inside the window
    /// and a LEADER by the vertices inside it: the commit writes what the
    /// preview shows.
    #[test]
    fn point_solid_and_leader_stretch_commit_moves_their_defining_points() {
        use codec::entities::{Leader, Point, Solid};
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut point = Point::new();
        point.location = Vector3::new(2.0, 2.0, 0.0);
        let point_handle = app.tabs[i].scene.add_entity(EntityType::Point(point));
        let solid = Solid::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(4.0, 0.0, 0.0),
            Vector3::new(4.0, 4.0, 0.0),
            Vector3::new(0.0, 4.0, 0.0),
        );
        let solid_handle = app.tabs[i].scene.add_entity(EntityType::Solid(solid));
        let mut leader = Leader::new();
        leader.vertices = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 5.0, 0.0),
            Vector3::new(10.0, 5.0, 0.0),
        ];
        let leader_handle = app.tabs[i].scene.add_entity(EntityType::Leader(leader));
        let _ = app.handle_stretch_entities(
            vec![point_handle, solid_handle, leader_handle],
            vec![window((1.0, 1.0), (6.0, 6.0))],
            DVec3::new(10.0, 0.0, 0.0),
        );
        let Some(EntityType::Point(after_point)) = app.tabs[i].scene.document.get_entity(point_handle)
        else {
            panic!("the point is still in the drawing");
        };
        assert_eq!(after_point.location, Vector3::new(12.0, 2.0, 0.0));
        let Some(EntityType::Solid(after_solid)) = app.tabs[i].scene.document.get_entity(solid_handle)
        else {
            panic!("the solid is still in the drawing");
        };
        assert_eq!(after_solid.third_corner, Vector3::new(14.0, 4.0, 0.0));
        assert_eq!(after_solid.second_corner, Vector3::new(4.0, 0.0, 0.0), "outside corners stay");
        let Some(EntityType::Leader(after_leader)) = app.tabs[i].scene.document.get_entity(leader_handle)
        else {
            panic!("the leader is still in the drawing");
        };
        assert_eq!(after_leader.vertices[1], Vector3::new(15.0, 5.0, 0.0));
        assert_eq!(after_leader.vertices[2], Vector3::new(10.0, 5.0, 0.0), "outside vertex stays");
    }

    /// The POINT, SOLID and LEADER previews are the committed geometry.
    #[test]
    fn point_solid_and_leader_stretch_preview_is_the_committed_geometry() {
        use codec::entities::{Leader, Point, Solid};
        let mut point = Point::new();
        point.location = Vector3::new(2.0, 2.0, 0.0);
        assert_stretch_preview_matches_commit(
            EntityType::Point(point),
            window((1.0, 1.0), (6.0, 6.0)),
            DVec3::ZERO,
            DVec3::new(10.0, 0.0, 0.0),
        );
        let solid = Solid::new(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(4.0, 0.0, 0.0),
            Vector3::new(4.0, 4.0, 0.0),
            Vector3::new(0.0, 4.0, 0.0),
        );
        assert_stretch_preview_matches_commit(
            EntityType::Solid(solid),
            window((1.0, 1.0), (6.0, 6.0)),
            DVec3::ZERO,
            DVec3::new(10.0, 0.0, 0.0),
        );
        let mut leader = Leader::new();
        leader.vertices = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 5.0, 0.0),
            Vector3::new(10.0, 5.0, 0.0),
        ];
        assert_stretch_preview_matches_commit(
            EntityType::Leader(leader),
            window((1.0, 1.0), (6.0, 6.0)),
            DVec3::ZERO,
            DVec3::new(0.0, 3.0, 0.0),
        );
    }

    /// A TEXT whose insertion point is outside the window moves nothing, even
    /// when some of its glyphs lie inside, and its preview says so.
    #[test]
    fn text_with_its_insertion_point_outside_the_window_is_not_torn_by_the_preview() {
        use codec::entities::Text;
        let mut text = Text::new();
        text.value = "TYREX CAD".to_string();
        text.height = 10.0;
        text.insertion_point = Vector3::new(0.0, 0.0, 0.0);
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::Text(text));
        let original = drawn_points(&app, handle);
        assert!(!original.is_empty(), "the text has glyphs to compare");
        // The window starts right of the insertion point and crosses the glyphs.
        let shown = stretch_preview_points(
            &mut app,
            vec![handle],
            window((5.0, -1.0), (12.0, 12.0)),
            DVec3::new(-5.0, -5.0, 0.0),
            DVec3::new(5.0, -5.0, 0.0),
        );
        assert_eq!(shown, original, "a text that does not move shows unchanged");
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((5.0, -1.0), (12.0, 12.0))],
            DVec3::new(10.0, 0.0, 0.0),
        );
        assert_eq!(drawn_points(&app, handle), original, "and the commit leaves it unchanged");
    }

    /// A window that crosses only the arc between two vertices of a bulged
    /// polyline moves no vertex, so the commit and the preview both leave the
    /// polyline as it is: the arc's sample points are not moved.
    #[test]
    fn curved_polyline_preview_does_not_move_arc_samples_the_commit_keeps() {
        use codec::entities::{LwPolyline, LwVertex};
        let mut arc_pl = LwPolyline::new();
        let mut first = LwVertex::from_coords(0.0, 0.0);
        first.bulge = 1.0;
        arc_pl.vertices = vec![first, LwVertex::from_coords(10.0, 0.0)];
        let mut app = fresh_app();
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(arc_pl));
        let original = drawn_points(&app, handle);
        let shown = stretch_preview_points(
            &mut app,
            vec![handle],
            window((4.0, 3.0), (6.0, 6.0)),
            DVec3::ZERO,
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(shown, original, "the preview does not move the arc interior");
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((4.0, 3.0), (6.0, 6.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(drawn_points(&app, handle), original, "the commit moves no vertex");
    }

    /// A vertex-moving LWPOLYLINE with a bulge: the preview is the committed
    /// curve, not the old curve with its sample points nudged.
    #[test]
    fn curved_polyline_stretch_preview_is_the_committed_curve() {
        use codec::entities::{LwPolyline, LwVertex};
        let mut pl = LwPolyline::new();
        let mut first = LwVertex::from_coords(0.0, 0.0);
        first.bulge = 1.0;
        pl.vertices = vec![first, LwVertex::from_coords(10.0, 0.0), LwVertex::from_coords(10.0, 10.0)];
        assert_stretch_preview_matches_commit(
            EntityType::LwPolyline(pl),
            window((9.0, -1.0), (11.0, 11.0)),
            DVec3::ZERO,
            DVec3::new(3.0, 0.0, 0.0),
        );
    }

    /// An ARC with normal (0,0,-1) keeps its OCS angles, so its world start is
    /// at world (-5,0) (OCS x points along world -X). A window around that
    /// world point stretches it: the start moves to world (-4,0) and the other
    /// end stays at world (0,5).
    #[test]
    fn negative_extrusion_arc_stretch_moves_its_endpoint_in_world() {
        use crate::entities::curve::ocs_plane;
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut arc = ArcEnt::new();
        arc.normal = Vector3::new(0.0, 0.0, -1.0);
        arc.radius = 5.0;
        arc.start_angle = 0.0;
        arc.end_angle = FRAC_PI_2;
        let handle = app.tabs[i].scene.add_entity(EntityType::Arc(arc));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((-6.0, -1.0), (-4.0, 1.0))],
            DVec3::new(1.0, 0.0, 0.0),
        );
        let Some(EntityType::Arc(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the arc is still in the drawing");
        };
        let plane = ocs_plane(after.normal, after.center.z);
        let world_at = |angle: f64| {
            let p = plane.point_at([
                after.center.x + after.radius * angle.cos(),
                after.center.y + after.radius * angle.sin(),
            ]);
            DVec3::new(p[0], p[1], p[2])
        };
        let start = world_at(after.start_angle);
        let end = world_at(after.end_angle);
        assert!((start - DVec3::new(-4.0, 0.0, 0.0)).length() <= 1e-9, "start at {start:?}");
        assert!((end - DVec3::new(0.0, 5.0, 0.0)).length() <= 1e-9, "other end at {end:?}");
        let sweep = (after.end_angle - after.start_angle).rem_euclid(TAU);
        assert!((sweep - FRAC_PI_2).abs() <= 1e-9, "the sweep is kept: {sweep}");
    }

    /// A CIRCLE with normal (0,0,-1) whose world centre is (-5,0) moves by its
    /// world centre: the window tests the world position, and the stored OCS
    /// centre becomes (4,0,0), world (-4,0).
    #[test]
    fn negative_extrusion_circle_stretch_moves_by_its_world_centre() {
        use crate::entities::curve::ocs_plane;
        let mut app = fresh_app();
        let i = app.active_tab;
        let mut circle = CircleEnt::new();
        circle.normal = Vector3::new(0.0, 0.0, -1.0);
        circle.radius = 1.0;
        circle.center = Vector3::new(5.0, 0.0, 0.0);
        let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((-6.0, -1.0), (-4.0, 1.0))],
            DVec3::new(1.0, 0.0, 0.0),
        );
        let Some(EntityType::Circle(after)) = app.tabs[i].scene.document.get_entity(handle) else {
            panic!("the circle is still in the drawing");
        };
        let world = ocs_plane(after.normal, after.center.z).point_at([after.center.x, after.center.y]);
        assert!(
            (world[0] + 4.0).abs() <= 1e-9 && world[1].abs() <= 1e-9,
            "world centre {world:?} expected (-4, 0)"
        );
        assert_eq!(after.normal, Vector3::new(0.0, 0.0, -1.0), "the normal is kept");
    }

    /// The spline preview is the committed spline: control points inside the
    /// window move and the curve is drawn from the moved control polygon.
    #[test]
    fn spline_stretch_preview_is_the_committed_spline() {
        assert_stretch_preview_matches_commit(
            EntityType::Spline(spline(&[
                (0.0, 0.0),
                (1.0, 2.0),
                (2.0, -1.0),
                (3.0, 1.0),
                (4.0, 0.0),
            ])),
            window((0.5, -1.5), (2.5, 2.5)),
            DVec3::ZERO,
            DVec3::new(0.5, 0.5, 0.0),
        );
    }

    /// A kind STRETCH does not move (a RAY here) is left unchanged, its preview
    /// shows it unchanged, and the command says so.
    #[test]
    fn ray_inside_a_stretch_window_is_left_unchanged_and_reported() {
        use codec::entities::Ray;
        let mut app = fresh_app();
        let i = app.active_tab;
        let ray = Ray::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        let handle = app.tabs[i].scene.add_entity(EntityType::Ray(ray));
        let original = drawn_points(&app, handle);
        let shown = stretch_preview_points(
            &mut app,
            vec![handle],
            window((-1.0, -1.0), (1.0, 1.0)),
            DVec3::ZERO,
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(shown, original, "the preview shows the ray unchanged");
        let _ = app.handle_stretch_entities(
            vec![handle],
            vec![window((-1.0, -1.0), (1.0, 1.0))],
            DVec3::new(0.0, 5.0, 0.0),
        );
        assert_eq!(drawn_points(&app, handle), original, "the commit leaves the ray unchanged");
        assert!(
            app.command_line.history_plain_text().contains("does not move"),
            "STRETCH reports the object it left unchanged"
        );
    }
}
