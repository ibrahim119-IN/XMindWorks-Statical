#[cfg(test)]
mod command_replacement_tests {
    use super::super::*;
    use codec::entities::{Circle, Line};
    use codec::types::Vector3;

    #[test]
    fn one_to_one_edits_keep_identity_but_type_changes_do_not() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let tab = app.active_tab;
        let handle = app.tabs[tab]
            .scene
            .add_entity(codec::EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(1.0, 0.0, 0.0),
            )));
        let owner = app.tabs[tab]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .common()
            .owner_handle;

        let kept = app.replace_command_entity(
            tab,
            handle,
            vec![codec::EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(3.0, 0.0, 0.0),
            ))],
        );
        assert_eq!(kept, vec![handle]);
        let edited = app.tabs[tab].scene.document.get_entity(handle).unwrap();
        assert_eq!(edited.common().owner_handle, owner);
        assert!(matches!(edited, codec::EntityType::Line(line) if line.end.x == 3.0));

        let allocated = app.replace_command_entity(
            tab,
            handle,
            vec![codec::EntityType::Circle(Circle::from_coords(
                0.0, 0.0, 0.0, 2.0,
            ))],
        );
        assert_eq!(allocated.len(), 1);
        assert_ne!(allocated[0], handle);
        assert!(app.tabs[tab].scene.document.get_entity(handle).is_none());
    }

    #[test]
    fn live_geometry_updates_keep_document_identity_and_display_properties() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let tab = app.active_tab;
        let handle = app.tabs[tab]
            .scene
            .add_entity(codec::EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(1.0, 0.0, 0.0),
            )));
        let expected = {
            let entity = app.tabs[tab].scene.document.get_entity_mut(handle).unwrap();
            entity.common_mut().layer = "LIVE".to_string();
            entity.common_mut().invisible = true;
            entity.common_mut().linetype_scale = 2.5;
            entity.common().clone()
        };

        let _ = app.apply_cmd_result(CmdResult::UpdateLiveEntity {
            handle,
            entity: codec::EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(4.0, 0.0, 0.0),
            )),
            finish: false,
        });

        let updated = app.tabs[tab].scene.document.get_entity(handle).unwrap();
        assert_eq!(updated.common().handle, expected.handle);
        assert_eq!(updated.common().owner_handle, expected.owner_handle);
        assert_eq!(updated.common().layer, expected.layer);
        assert_eq!(updated.common().invisible, expected.invisible);
        assert_eq!(updated.common().linetype_scale, expected.linetype_scale);
        assert!(matches!(updated, codec::EntityType::Line(line) if line.end.x == 4.0));
    }
}

#[cfg(test)]
mod command_group_history_tests {
    use super::super::*;
    use codec::EntityType;
    use serde_json::json;

    fn new_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        app
    }

    fn run(app: &mut OpenCADStudio, command: &str) -> serde_json::Value {
        app.automation_op(&json!({ "op": "run", "cmd": command }).to_string())
    }

    fn line_segments(app: &OpenCADStudio) -> Vec<((f64, f64), (f64, f64))> {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => Some((
                    (line.start.x, line.start.y),
                    (line.end.x, line.end.y),
                )),
                _ => None,
            })
            .collect()
    }

    fn line_count(app: &OpenCADStudio) -> usize {
        line_segments(app).len()
    }

    #[test]
    fn line_escape_keeps_prefix_and_one_undo_redo_reverts_the_invocation() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let result = run(&mut app, "LINE 0,0 10,0 10,10 ESC");
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(result["added"], 2, "{result}");
        let segments = line_segments(&app);
        assert_eq!(segments.len(), 2, "Escape must preserve accepted segments");
        assert!(segments.contains(&((0.0, 0.0), (10.0, 0.0))));
        assert!(segments.contains(&((10.0, 0.0), (10.0, 10.0))));
        assert_eq!(
            app.tabs[tab].history.undo_stack.len(),
            undo_before + 1,
            "one completed LINE invocation is one undo group"
        );

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0, "one undo must remove the whole invocation");
        assert_eq!(app.tabs[tab].history.redo_stack.len(), 1);

        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        let redone = line_segments(&app);
        assert_eq!(redone.len(), segments.len());
        for segment in &segments {
            assert!(redone.contains(segment), "redo missed segment {segment:?}");
        }
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);
    }

    #[test]
    fn line_group_undo_redoes_a_layer_first_created_by_the_command() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();
        let layer = "LINE_GROUP_MISSING_LAYER";
        assert!(!app.tabs[tab].scene.document.layers.contains(layer));
        app.tabs[tab].active_layer = layer.to_string();

        let result = run(&mut app, "LINE 0,0 10,0 10,10 ESC");
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(line_count(&app), 2);
        assert!(app.tabs[tab].scene.document.layers.contains(layer));
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0);
        assert!(
            !app.tabs[tab].scene.document.layers.contains(layer),
            "undo must restore the pre-command layer table"
        );
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(line_count(&app), 2);
        assert!(app.tabs[tab].scene.document.layers.contains(layer));
    }

    #[test]
    fn line_local_undo_removes_only_the_last_segment_before_grouping() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let result = run(&mut app, "LINE 0,0 10,0 10,10 U 20,0 ESC");
        assert_eq!(result["status"], "completed", "{result}");
        let segments = line_segments(&app);
        assert_eq!(segments.len(), 2, "U should remove just the previous segment");
        assert!(segments.contains(&((0.0, 0.0), (10.0, 0.0))));
        assert!(segments.contains(&((10.0, 0.0), (20.0, 0.0))));
        assert!(!segments.contains(&((10.0, 0.0), (10.0, 10.0))));
        assert_eq!(
            app.tabs[tab].history.undo_stack.len(),
            undo_before + 1,
            "the surviving prefix after local U still forms one invocation group"
        );

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0, "undo after Escape removes the surviving group");
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        let redone = line_segments(&app);
        assert_eq!(redone.len(), segments.len());
        for segment in &segments {
            assert!(redone.contains(segment), "redo missed segment {segment:?}");
        }
    }

    #[test]
    fn line_local_undo_then_escape_cannot_redo_the_discarded_segment() {
        let mut app = new_app();
        let tab = app.active_tab;

        let result = run(&mut app, "LINE 0,0 10,0 10,10 U ESC");
        assert_eq!(result["status"], "completed", "{result}");
        let accepted = line_segments(&app);
        assert_eq!(accepted, vec![((0.0, 0.0), (10.0, 0.0))]);

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0, "Undo removes the accepted LINE prefix");
        assert_eq!(app.tabs[tab].history.redo_stack.len(), 1);

        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(line_segments(&app), accepted);
        assert!(app.tabs[tab].history.redo_stack.is_empty());

        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(
            line_segments(&app),
            accepted,
            "a second global Redo must not resurrect the segment discarded by local U"
        );
    }

    #[test]
    fn empty_line_command_preserves_an_unrelated_prior_redo() {
        let mut app = new_app();
        let tab = app.active_tab;

        assert_eq!(run(&mut app, "LINE 0,0 10,0 ESC")["status"], "completed");
        let accepted = line_segments(&app);
        assert_eq!(accepted.len(), 1);
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0);
        assert_eq!(app.tabs[tab].history.redo_stack.len(), 1);

        let result = run(&mut app, "LINE");
        assert_eq!(result["status"], "waiting_input", "{result}");
        let _ = app.update(Message::CommandEscape);
        assert_eq!(line_count(&app), 0, "an empty LINE invocation changes nothing");
        assert_eq!(
            app.tabs[tab].history.redo_stack.len(),
            1,
            "an empty invocation must retain an unrelated prior Redo entry"
        );

        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(line_segments(&app), accepted);
    }

    #[test]
    fn separate_line_invocations_keep_separate_undo_groups() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();

        assert_eq!(run(&mut app, "LINE 0,0 10,0 10,10 ESC")["status"], "completed");
        assert_eq!(run(&mut app, "LINE 20,0 30,0 ESC")["status"], "completed");
        assert_eq!(line_count(&app), 3);
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 2);

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 2, "undo must remove only the second invocation");
        let first_invocation = line_segments(&app);
        assert!(first_invocation.contains(&((0.0, 0.0), (10.0, 0.0))));
        assert!(first_invocation.contains(&((10.0, 0.0), (10.0, 10.0))));

        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(line_count(&app), 3);
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0, "the next undo removes the first invocation");
    }

    #[test]
    fn line_close_segment_is_in_the_same_invocation_group() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let result = run(&mut app, "LINE 0,0 10,0 10,10 C");
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(result["added"], 3, "the close segment is a committed result");
        assert_eq!(line_count(&app), 3);
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(line_count(&app), 0, "one undo must include the close segment");
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(line_count(&app), 3);
    }

    #[test]
    fn pline_prefix_and_single_result_tools_each_round_trip_as_one_step() {
        let mut app = new_app();
        let tab = app.active_tab;
        let undo_before = app.tabs[tab].history.undo_stack.len();

        let pline = run(&mut app, "PLINE 0,0 10,0 10,10 ESC");
        assert_eq!(pline["status"], "completed", "{pline}");
        let polylines: Vec<_> = app.tabs[tab]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::LwPolyline(polyline) => Some(polyline),
                _ => None,
            })
            .collect();
        assert_eq!(polylines.len(), 1, "Escape must preserve the accepted PLINE");
        assert_eq!(polylines[0].vertices.len(), 3);
        assert_eq!(app.tabs[tab].history.undo_stack.len(), undo_before + 1);

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(
            app.tabs[tab]
                .scene
                .document
                .entities()
                .filter(|entity| matches!(entity, EntityType::LwPolyline(_)))
                .count(),
            0
        );
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        let restored_vertices = app.tabs[tab]
            .scene
            .document
            .entities()
            .find_map(|entity| match entity {
                EntityType::LwPolyline(polyline) => Some(polyline.vertices.len()),
                _ => None,
            });
        assert_eq!(restored_vertices, Some(3));

        let circle_before = app.tabs[tab].history.undo_stack.len();
        let circle = run(&mut app, "CIRCLE 50,50 3");
        assert_eq!(circle["status"], "completed", "{circle}");
        assert_eq!(app.tabs[tab].history.undo_stack.len(), circle_before + 1);
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(
            app.tabs[tab]
                .scene
                .document
                .entities()
                .filter(|entity| matches!(entity, EntityType::Circle(_)))
                .count(),
            0
        );
        assert_eq!(
            app.tabs[tab]
                .scene
                .document
                .entities()
                .filter(|entity| matches!(entity, EntityType::LwPolyline(_)))
                .count(),
            1,
            "undo of the single-result circle must leave the prior PLINE group intact"
        );
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(
            app.tabs[tab]
                .scene
                .document
                .entities()
                .filter(|entity| matches!(entity, EntityType::Circle(_)))
                .count(),
            1
        );
    }
}

#[cfg(test)]
mod parametric_constraint_undo_tests {
    use super::super::*;
    use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};

    fn add_line(app: &mut OpenCADStudio, x1: f64, y1: f64, x2: f64, y2: f64) -> Handle {
        app.tabs[app.active_tab]
            .scene
            .add_entity(codec::EntityType::Line(
                codec::entities::Line::from_points(
                    codec::types::Vector3::new(x1, y1, 0.0),
                    codec::types::Vector3::new(x2, y2, 0.0),
                ),
            ))
    }

    fn line_angle_deg(app: &OpenCADStudio, handle: Handle) -> f64 {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(l)) => (l.end.y - l.start.y)
                .atan2(l.end.x - l.start.x)
                .to_degrees(),
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    /// Constraint state and solved geometry share one undo/redo transaction.
    #[test]
    fn adding_a_constraint_is_undoable_and_redoable_atomically() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 3.0);
        let original_angle = line_angle_deg(&app, line);
        assert!((original_angle - 16.699244).abs() < 1e-3);

        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Horizontal,
            refs: vec![ParametricRef::whole(line)],
            driving_param: None,
            label: "Horizontal constraint",
        });
        assert!(
            line_angle_deg(&app, line).abs() < 1e-6,
            "constraint should have leveled the line"
        );
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap()
                .constraints
                .len(),
            1
        );

        app.undo_steps(1);
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .map(|s| s.constraints.len())
                .unwrap_or(0),
            0,
            "undo should remove the constraint record"
        );
        assert!(
            (line_angle_deg(&app, line) - original_angle).abs() < 1e-3,
            "undo should restore the pre-constraint angle"
        );

        app.redo_steps(1);
        assert!(
            line_angle_deg(&app, line).abs() < 1e-6,
            "redo should re-level the line"
        );
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap()
                .constraints
                .len(),
            1,
            "redo should restore the constraint record"
        );
    }

    #[test]
    fn perpendicular_initial_solve_rotates_parallel_second_line_in_kernel() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let first = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let second = add_line(&mut app, 20.0, 0.0, 30.0, 0.0);

        let _ = app.apply_cmd_result(CmdResult::AddPerpendicularConstraint {
            first: ParametricRef::whole(first),
            second: ParametricRef::whole(second),
            first_fixed: ParametricRef::whole(first),
            second_start: ParametricRef::point(second, 0),
            label: "Perpendicular constraint",
        });

        let line = |handle| match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(line)) => line.clone(),
            other => panic!("expected a Line, got {other:?}"),
        };
        let fixed = line(first);
        let moving = line(second);
        assert_eq!(fixed.start, codec::types::Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(fixed.end, codec::types::Vector3::new(10.0, 0.0, 0.0));
        assert!((moving.start - codec::types::Vector3::new(20.0, 0.0, 0.0)).length() < 1.0e-9);
        assert!((moving.length() - 10.0).abs() < 1.0e-7);
        assert!(
            (fixed.end - fixed.start)
                .dot(&(moving.end - moving.start))
                .abs()
                < 1.0e-7,
            "fixed={fixed:?}, moving={moving:?}"
        );
    }

    #[test]
    fn horizontal_initial_solve_uses_the_captured_axis_in_kernel() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let handle = add_line(&mut app, 0.0, 0.0, 5.0, 2.0);
        let (original_start, original_end, original_length) = match app.tabs[app.active_tab]
            .scene
            .document
            .get_entity(handle)
        {
            Some(codec::EntityType::Line(line)) => (line.start, line.end, line.length()),
            other => panic!("expected a Line, got {other:?}"),
        };
        let direction = codec::types::Vector3::new(3.0, 4.0, 0.0).normalize();

        let _ = app.apply_cmd_result(CmdResult::AddHorizontalConstraint {
            kind: crate::scene::parametric_constraints::ConstraintKind::Horizontal,
            selection: crate::command::HorizontalConstraintSelection::Reference(
                ParametricRef::whole(handle),
            ),
            direction,
            label: "Horizontal constraint",
        });

        let line = match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(line)) => line,
            other => panic!("expected a Line, got {other:?}"),
        };
        let solved = (line.end - line.start).normalize();
        assert!(solved.cross(&direction).length() < 1.0e-7);
        assert!((line.length() - original_length).abs() < 1.0e-7);
        let constraint = &app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap()
            .constraints[0];
        assert_eq!(constraint.axis_direction, Some(direction));

        app.undo_steps(1);
        let line = match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(line)) => line,
            other => panic!("expected a Line after undo, got {other:?}"),
        };
        assert_eq!((line.start, line.end), (original_start, original_end));
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .map(|set| set.constraints.len())
                .unwrap_or(0),
            0
        );

        app.redo_steps(1);
        let line = match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(line)) => line,
            other => panic!("expected a Line after redo, got {other:?}"),
        };
        assert!((line.end - line.start).normalize().cross(&direction).length() < 1.0e-7);
    }

    #[test]
    fn horizontal_two_point_solve_keeps_the_first_point_fixed() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let first = add_line(&mut app, 0.0, 0.0, 0.0, 5.0);
        let second = add_line(&mut app, 8.0, 3.0, 8.0, 7.0);
        let pick = |handle, point| crate::command::CoincidentPick {
            handle: Some(handle),
            point,
            whole_curve: false,
        };

        let _ = app.apply_cmd_result(CmdResult::AddHorizontalConstraint {
            kind: crate::scene::parametric_constraints::ConstraintKind::Horizontal,
            selection: crate::command::HorizontalConstraintSelection::Points(
                pick(first, glam::DVec3::ZERO),
                pick(second, glam::DVec3::new(8.0, 3.0, 0.0)),
            ),
            direction: codec::types::Vector3::UNIT_X,
            label: "Horizontal constraint",
        });

        let line = |handle| match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Line(line)) => line,
            other => panic!("expected a Line, got {other:?}"),
        };
        assert_eq!(line(first).start, codec::types::Vector3::ZERO);
        assert!(line(second).start.y.abs() < 1.0e-8);
    }

    #[test]
    fn horizontal_minor_axis_rotates_an_ellipse_around_its_center() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let mut ellipse = codec::entities::Ellipse::default();
        ellipse.center = codec::types::Vector3::new(3.0, 7.0, 0.0);
        ellipse.major_axis = codec::types::Vector3::new(3.0, 4.0, 0.0);
        ellipse.minor_axis_ratio = 0.4;
        let handle = app.tabs[app.active_tab]
            .scene
            .add_entity(codec::EntityType::Ellipse(ellipse));

        let _ = app.apply_cmd_result(CmdResult::AddHorizontalConstraint {
            kind: crate::scene::parametric_constraints::ConstraintKind::Horizontal,
            selection: crate::command::HorizontalConstraintSelection::Reference(
                ParametricRef::ellipse_minor_axis(handle),
            ),
            direction: codec::types::Vector3::UNIT_X,
            label: "Horizontal constraint",
        });

        let ellipse = match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(codec::EntityType::Ellipse(ellipse)) => ellipse,
            other => panic!("expected an Ellipse, got {other:?}"),
        };
        assert!((ellipse.center - codec::types::Vector3::new(3.0, 7.0, 0.0)).length() < 1.0e-9);
        assert!(ellipse.major_axis.x.abs() < 1.0e-7);
        assert!((ellipse.major_axis.length() - 5.0).abs() < 1.0e-7);
        assert!((ellipse.minor_axis_ratio - 0.4).abs() < 1.0e-9);
    }

    /// Drawing commands must not create parametric constraints implicitly.
    #[test]
    fn drawing_a_line_onto_an_existing_endpoint_does_not_add_a_constraint() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let _existing = add_line(&mut app, 0.0, 0.0, 5.0, 0.0);

        let new_line = codec::EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::new(5.0, 0.0, 0.0), // exactly on `existing`'s end point
            codec::types::Vector3::new(10.0, 0.0, 0.0),
        ));
        app.tabs[app.active_tab].active_cmd = Some(Box::new(
            crate::modules::draw::draw::line::LineCommand::new(),
        ));
        let _ = app.apply_cmd_result(CmdResult::CommitEntity(new_line));

        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .map(|s| s.constraints.len())
                .unwrap_or(0),
            0,
            "a drawing command must not add an implicit constraint"
        );
    }

    /// Conflict resolution removes one flagged constraint and is undoable.
    #[test]
    fn resolve_one_parametric_conflict_removes_a_flagged_constraint_and_is_undoable() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 3.0);

        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Horizontal,
            refs: vec![ParametricRef::whole(line)],
            driving_param: None,
            label: "Horizontal constraint",
        });
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Horizontal,
            refs: vec![ParametricRef::whole(line)],
            driving_param: None,
            label: "Horizontal constraint",
        }); // exact duplicate — flagged redundant once bumped
        app.tabs[app.active_tab]
            .scene
            .bump_entities(&[(line, crate::scene::ChangeKind::Modified)]);

        let set = app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap();
        assert_eq!(set.constraints.len(), 2);
        assert_eq!(
            set.conflicts.len(),
            1,
            "the duplicate should have been flagged"
        );

        app.resolve_one_parametric_conflict();
        let set = app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap();
        assert_eq!(
            set.constraints.len(),
            1,
            "one of the two duplicates should have been removed"
        );

        app.undo_steps(1);
        let set = app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap();
        assert_eq!(
            set.constraints.len(),
            2,
            "undo should restore the removed constraint"
        );
    }

    #[test]
    fn deleting_one_parametric_constraint_is_undoable() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 3.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Horizontal,
            refs: vec![ParametricRef::whole(line)],
            driving_param: None,
            label: "Horizontal constraint",
        });
        let id = app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap()
            .constraints[0]
            .id;
        app.tabs[app.active_tab].scene.selected_constraint = Some(id);

        app.delete_parametric_constraint(id);
        assert!(app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .unwrap()
            .constraints
            .is_empty());
        assert_eq!(app.tabs[app.active_tab].scene.selected_constraint, None);

        app.undo_steps(1);
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .unwrap()
                .constraints
                .len(),
            1
        );
    }

    /// `named_parameters_design.md` stage 4: applying the PARAMETERS editor's
    /// working buffer both defines the parameter and re-solves whatever
    /// constraint already references it by name — the entire point of a
    /// *named* parameter, not just data plumbing.
    #[test]
    fn applying_named_parameter_rows_defines_and_resolves_referencing_constraints() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);

        // The constraint is added *before* the parameter exists -- allowed,
        // same as `ParameterTable::set`'s own forward-reference tolerance;
        // it just doesn't resolve to anything until the parameter is defined.
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(crate::scene::named_parameters::DrivingValue::Named(
                "target_len".to_string(),
            )),
            label: "Distance constraint",
        });

        app.named_parameter_editor_rows =
            vec![crate::ui::window::named_parameters::ParamEditorRow {
                name: "target_len".to_string(),
                formula: "8".to_string(),
            }];
        app.apply_named_parameter_editor_rows();

        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .named_parameters()
                .resolve("target_len"),
            Ok(8.0)
        );
        let (start, end) = match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.start, l.end),
            other => panic!("expected a Line, got {other:?}"),
        };
        let len = ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt();
        assert!(
            (len - 8.0).abs() < 1e-6,
            "length should track the applied parameter, got {len}"
        );

        // Redefining the parameter and re-applying should ripple again.
        app.named_parameter_editor_rows[0].formula = "3".to_string();
        app.apply_named_parameter_editor_rows();
        let (start, end) = match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.start, l.end),
            other => panic!("expected a Line, got {other:?}"),
        };
        let len = ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt();
        assert!(
            (len - 3.0).abs() < 1e-6,
            "length should track the redefined parameter, got {len}"
        );

        app.undo_steps(1);
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .named_parameters()
                .resolve("target_len"),
            Ok(8.0)
        );
        let length_after_undo = match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(line)) => line.length(),
            other => panic!("expected a Line, got {other:?}"),
        };
        assert!((length_after_undo - 8.0).abs() < 1e-6);

        app.redo_steps(1);
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .named_parameters()
                .resolve("target_len"),
            Ok(3.0)
        );
    }

    /// The no-selection page must expose the active drawing's named parameters.
    #[test]
    fn no_selection_properties_exposes_named_parameters() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app.tabs[app.active_tab]
            .scene
            .named_parameters_mut()
            .set("width", "12")
            .unwrap();

        app.refresh_properties();

        assert!(app.tabs[app.active_tab]
            .properties
            .sections
            .iter()
            .flat_map(|section| &section.props)
            .any(|property| matches!(
                &property.value,
                crate::scene::model::object::PropValue::ParamRow { name, .. }
                    if name == "width"
            )));
        assert!(app.tabs[app.active_tab]
            .properties
            .sections
            .iter()
            .flat_map(|section| &section.props)
            .any(|property| matches!(
                property.value,
                crate::scene::model::object::PropValue::ParamsVisibilityToggle(_)
            )));
    }

    /// End-to-end through the actual `Message` handlers a Properties-panel
    /// click/keystroke would fire — not `apply_named_parameter_editor_rows`
    /// directly — covering the whole Parameters-section lifecycle: add,
    /// rename, redefine, and confirm a referencing constraint re-solves
    /// after each commit (not just after a whole-table Apply, since this
    /// path commits per field).
    #[test]
    fn properties_panel_parameter_row_add_rename_redefine_and_delete() {
        use crate::ui::window::named_parameters::ParamField;

        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(crate::scene::named_parameters::DrivingValue::Named(
                "len".to_string(),
            )),
            label: "Distance constraint",
        });

        // Add: the first row is auto-named "param1".
        let _ = app.update(Message::PropParamAddNew);
        assert!(app.tabs[app.active_tab]
            .scene
            .named_parameters()
            .contains("param1"));
        let index = app.tabs[app.active_tab]
            .scene
            .named_parameters()
            .iter()
            .position(|p| p.name == "param1")
            .unwrap();

        // Rename param1 -> len (commit-on-submit, not per keystroke: input
        // alone must not touch the table yet).
        let _ = app.update(Message::PropParamInput {
            index,
            field: ParamField::Name,
            value: "len".to_string(),
        });
        assert!(
            app.tabs[app.active_tab]
                .scene
                .named_parameters()
                .contains("param1"),
            "typing alone must not commit"
        );
        let _ = app.update(Message::PropParamCommit {
            index,
            field: ParamField::Name,
        });
        assert!(!app.tabs[app.active_tab]
            .scene
            .named_parameters()
            .contains("param1"));
        assert!(app.tabs[app.active_tab]
            .scene
            .named_parameters()
            .contains("len"));

        // Redefine its formula to 8 and confirm the Distance constraint
        // (already referencing "len" by name, defined before this) re-solves.
        let _ = app.update(Message::PropParamInput {
            index,
            field: ParamField::Formula,
            value: "8".to_string(),
        });
        let _ = app.update(Message::PropParamCommit {
            index,
            field: ParamField::Formula,
        });
        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .named_parameters()
                .resolve("len"),
            Ok(8.0)
        );
        let (start, end) = match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.start, l.end),
            other => panic!("expected a Line, got {other:?}"),
        };
        let len = ((end.x - start.x).powi(2) + (end.y - start.y).powi(2)).sqrt();
        assert!(
            (len - 8.0).abs() < 1e-6,
            "length should track the redefined parameter, got {len}"
        );

        // Delete: the row is gone from the table.
        let _ = app.update(Message::PropParamDelete(index));
        assert!(!app.tabs[app.active_tab]
            .scene
            .named_parameters()
            .contains("len"));
    }

    /// A Constraints-section row click selects every entity the constraint
    /// references, replacing whatever was selected before.
    #[test]
    fn properties_panel_constraint_link_click_selects_its_entities() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let a = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let b = add_line(&mut app, 0.0, 5.0, 10.0, 5.0);
        let unrelated = add_line(&mut app, 20.0, 20.0, 30.0, 20.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Parallel,
            refs: vec![ParametricRef::whole(a), ParametricRef::whole(b)],
            driving_param: None,
            label: "Parallel constraint",
        });
        app.tabs[app.active_tab]
            .scene
            .select_entity(unrelated, true);

        let _ = app.update(Message::PropConstraintLinkClick(vec![a, b]));

        let selected: std::collections::HashSet<Handle> = app.tabs[app.active_tab]
            .scene
            .selected_entities()
            .into_iter()
            .map(|(h, _)| h)
            .collect();
        assert_eq!(selected, std::collections::HashSet::from([a, b]));
    }

    /// A row that fails to validate (here, a formula that doesn't parse)
    /// refuses the whole Apply, as the Parameters Manager does: the error is
    /// reported, nothing is committed, and the valid row alongside it waits
    /// for the row to be fixed.
    #[test]
    fn applying_a_row_with_a_malformed_formula_refuses_the_whole_apply() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));

        app.named_parameter_editor_rows = vec![
            crate::ui::window::named_parameters::ParamEditorRow {
                name: "good".to_string(),
                formula: "10".to_string(),
            },
            crate::ui::window::named_parameters::ParamEditorRow {
                name: "bad".to_string(),
                formula: "1 +".to_string(),
            },
        ];
        app.apply_named_parameter_editor_rows();

        assert!(
            app.tabs[app.active_tab].scene.named_parameters().is_empty(),
            "a refused Apply must not add any row"
        );
        assert!(
            app.command_line
                .history
                .iter()
                .any(|e| e.kind == crate::ui::command_line::EntryKind::Error),
            "a malformed row must be reported as an error, not silently dropped"
        );
    }

    /// Two rows typed with the same name must not silently collapse into
    /// "whichever `set` call happens last wins" — the whole Apply is refused,
    /// the unrelated row included.
    #[test]
    fn applying_rows_with_a_duplicate_name_refuses_the_whole_apply() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));

        app.named_parameter_editor_rows = vec![
            crate::ui::window::named_parameters::ParamEditorRow {
                name: "x".to_string(),
                formula: "1".to_string(),
            },
            crate::ui::window::named_parameters::ParamEditorRow {
                name: "x".to_string(),
                formula: "2".to_string(),
            },
            crate::ui::window::named_parameters::ParamEditorRow {
                name: "y".to_string(),
                formula: "3".to_string(),
            },
        ];
        app.apply_named_parameter_editor_rows();

        assert!(
            app.tabs[app.active_tab].scene.named_parameters().is_empty(),
            "a duplicated name must not be added at all, nor any other row"
        );
        assert!(app
            .command_line
            .history
            .iter()
            .any(|e| e.kind == crate::ui::command_line::EntryKind::Error));
    }

    /// Two endpoint picks resolve to a Coincident constraint.
    #[test]
    fn coincident_command_resolves_two_picked_points_into_a_constraint() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let a = add_line(&mut app, 0.0, 0.0, 5.0, 0.0);
        let b = add_line(&mut app, 20.0, 0.0, 20.0, 5.0); // deliberately far from `a`, so the two picks are unambiguous

        let _ = app.apply_cmd_result(CmdResult::AddCoincidentConstraint {
            first: crate::command::CoincidentPick {
                handle: Some(a),
                point: glam::DVec3::new(5.0, 0.0, 0.0),
                whole_curve: false,
            },
            second: crate::command::CoincidentPick {
                handle: Some(b),
                point: glam::DVec3::new(20.0, 0.0, 0.0),
                whole_curve: false,
            },
            multiple: false,
            label: "Coincident constraint",
        });

        let set = app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .expect("a constraint set should exist");
        assert_eq!(set.constraints.len(), 1);
        let c = &set.constraints[0];
        assert_eq!(c.kind, ConstraintKind::Coincident);
        let entities: Vec<Handle> = c.refs.iter().map(|r| r.entity).collect();
        assert!(
            entities.contains(&a) && entities.contains(&b),
            "the constraint should reference both lines"
        );
        let Some(codec::EntityType::Line(first)) =
            app.tabs[app.active_tab].scene.document.get_entity(a)
        else {
            panic!("expected first line");
        };
        let Some(codec::EntityType::Line(second)) =
            app.tabs[app.active_tab].scene.document.get_entity(b)
        else {
            panic!("expected second line");
        };
        assert!(
            (first.end - codec::types::Vector3::new(5.0, 0.0, 0.0)).length() < 1.0e-7
        );
        assert!((second.start - first.end).length() < 1.0e-7);
        assert!((second.length() - 5.0).abs() < 1.0e-7);
    }

    /// A pick that doesn't land near any real point (no object snap match)
    /// must not add a constraint — it should report an error and leave the
    /// scope untouched rather than silently constraining the wrong thing.
    #[test]
    fn coincident_command_reports_an_error_when_a_pick_misses() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let _a = add_line(&mut app, 0.0, 0.0, 5.0, 0.0);

        let _ = app.apply_cmd_result(CmdResult::AddCoincidentConstraint {
            first: crate::command::CoincidentPick {
                handle: Some(_a),
                point: glam::DVec3::new(5.0, 0.0, 0.0),
                whole_curve: false,
            },
            second: crate::command::CoincidentPick {
                handle: None,
                point: glam::DVec3::new(500.0, 500.0, 0.0),
                whole_curve: false,
            },
            multiple: false,
            label: "Coincident constraint",
        });

        assert_eq!(
            app.tabs[app.active_tab]
                .scene
                .parametric_constraint_set(ParametricScope::ModelSpace)
                .map(|s| s.constraints.len())
                .unwrap_or(0),
            0,
            "a missed pick must not add a constraint"
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod delobj_tests {
    use super::super::*;
    use codec::types::Vector3;

    fn sweep_source_presence(value: i16, mode: crate::command::ExtrudeMode) -> (bool, bool) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut circle = codec::Circle::new();
        circle.radius = 2.0;
        let profile = app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Circle(circle));
        let path =
            app.tabs[i]
                .scene
                .add_entity(codec::EntityType::Line(codec::Line::from_points(
                    Vector3::new(0.0, 0.0, 0.0),
                    Vector3::new(0.0, 0.0, 5.0),
                )));
        app.delete_objects = value;

        let _ = app.apply_cmd_result(CmdResult::SweepEntities {
            handles: vec![profile],
            path_handle: path,
            mode,
            options: crate::command::SweepOptions::default(),
            color: [1.0; 4],
            expressions: [None, None],
        });

        let created = app.tabs[i]
            .scene
            .document
            .entities()
            .any(|entity| match mode {
                crate::command::ExtrudeMode::Solid => {
                    matches!(entity, codec::EntityType::Solid3D(_))
                }
                crate::command::ExtrudeMode::Surface => {
                    matches!(entity, codec::EntityType::Surface(_))
                }
            });
        assert!(created, "SWEEP must produce the requested result");
        (
            app.tabs[i].scene.document.get_entity(profile).is_some(),
            app.tabs[i].scene.document.get_entity(path).is_some(),
        )
    }

    #[test]
    fn sweep_applies_all_four_source_deletion_modes() {
        let solid_expectations = [(true, true), (false, true), (false, false), (false, false)];
        for (value, expected) in solid_expectations.into_iter().enumerate() {
            assert_eq!(
                sweep_source_presence(value as i16, crate::command::ExtrudeMode::Solid),
                expected,
            );
        }
        assert_eq!(
            sweep_source_presence(2, crate::command::ExtrudeMode::Surface),
            (false, false),
        );
        assert_eq!(
            sweep_source_presence(3, crate::command::ExtrudeMode::Surface),
            (false, true),
        );
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod thicken_tests {
    use super::super::*;
    use codec::entities::{Surface, SurfaceKind};
    use kernel::geom2d::{Circle, Curve, NurbsCurve};
    use kernel::space::{Parameterization, Plane};

    #[test]
    fn thicken_preserves_sources_and_round_trips_results_with_one_undo() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let body = kernel::brep::planar_region(
            Plane::XY,
            &[vec![Curve::Circle(Circle {
                centre: [0.0; 2],
                radius: 3.0,
            })]],
        )
        .unwrap();
        let source = app.add_surface_model(
            codec::EntityType::Surface(Box::new(Surface::new(SurfaceKind::Plane))),
            body,
        );
        assert!(!source.is_null());
        let i = app.active_tab;
        let invalid = app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Surface(Box::new(Surface::new(
                SurfaceKind::Generic,
            ))));
        let original =
            serde_json::to_value(app.tabs[i].scene.document.get_entity(source).unwrap()).unwrap();
        let before = app.tabs[i].history.undo_stack.len();
        let _ = app.apply_cmd_result(CmdResult::ThickenEntities {
            handles: vec![source],
            distance: 0.0,
        });
        assert_eq!(app.tabs[i].history.undo_stack.len(), before);
        let _ = app.apply_cmd_result(CmdResult::ThickenEntities {
            handles: vec![invalid, source],
            distance: 2.0,
        });
        assert_eq!(app.tabs[i].history.undo_stack.len(), before + 1);
        let result = app.tabs[i]
            .scene
            .document
            .entities()
            .find_map(|entity| {
                matches!(entity, codec::EntityType::Solid3D(_)).then_some(entity.common().handle)
            })
            .unwrap();
        assert!(app.tabs[i]
            .scene
            .document
            .solid_history_operation(result)
            .is_some());
        assert_eq!(
            serde_json::to_value(app.tabs[i].scene.document.get_entity(source).unwrap()).unwrap(),
            original
        );
        let expected =
            kernel::brep::analytic_mass_properties(&app.tabs[i].scene.solid_models[&result])
                .unwrap()
                .volume;
        let bytes = crate::io::save_to_bytes(
            &app.tabs[i].scene.document,
            "dwg",
            app.tabs[i].scene.document.version,
        )
        .unwrap();
        let document = crate::io::load_bytes("thicken.dwg", bytes).unwrap();
        let mut restored = crate::scene::Scene::new();
        restored.document = document;
        restored.restore_solid_models(&[result]);
        let actual = kernel::brep::analytic_mass_properties(&restored.solid_models[&result])
            .unwrap()
            .volume;
        assert!((expected - actual).abs() < 1e-8);
        app.undo_active_tab();
        assert!(app.tabs[i].scene.document.get_entity(result).is_none());
        assert!(app.tabs[i]
            .scene
            .document
            .solid_history_operation(result)
            .is_none());
        assert!(app.tabs[i].scene.document.get_entity(source).is_some());
        assert!(app.tabs[i].scene.document.get_entity(invalid).is_some());
        app.redo_active_tab();
        assert!(app.tabs[i].scene.document.get_entity(result).is_some());
        assert!(app.tabs[i]
            .scene
            .document
            .solid_history_operation(result)
            .is_some());
        assert_eq!(
            serde_json::to_value(app.tabs[i].scene.document.get_entity(source).unwrap()).unwrap(),
            original
        );
    }

    #[test]
    fn thicken_creates_a_solid_from_a_free_form_surface() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .unwrap();
        let body =
            kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0])
                .unwrap();
        let source = app.add_surface_model(
            codec::EntityType::Surface(Box::new(Surface::new(SurfaceKind::Generic))),
            body,
        );
        let i = app.active_tab;

        let _ = app.apply_cmd_result(CmdResult::ThickenEntities {
            handles: vec![source],
            distance: 0.15,
        });

        let solids = app.tabs[i]
            .scene
            .document
            .entities()
            .filter_map(|entity| {
                matches!(entity, codec::EntityType::Solid3D(_)).then_some(entity.common().handle)
            })
            .collect::<Vec<_>>();
        assert_eq!(solids.len(), 1);
        let solid = &app.tabs[i].scene.solid_models[&solids[0]];
        assert!(solid.validate().is_empty());
        assert!(solid.edges.iter().all(|(_, edge)| edge.coedges.len() == 2));
        assert!(app.tabs[i]
            .scene
            .document
            .solid_history_operation(solids[0])
            .is_some());
        assert!(app.tabs[i].scene.document.get_entity(source).is_some());
    }

    /// A zero thickness is refused with a message, and the drawing keeps every
    /// entity it had.
    #[test]
    fn thicken_with_a_zero_distance_reports_it_and_changes_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .unwrap();
        let body =
            kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0])
                .unwrap();
        let source = app.add_surface_model(
            codec::EntityType::Surface(Box::new(Surface::new(SurfaceKind::Generic))),
            body,
        );
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.entities().count();

        let _ = app.apply_cmd_result(CmdResult::ThickenEntities {
            handles: vec![source],
            distance: 0.0,
        });

        assert!(
            app.command_line.last_error.is_some(),
            "no message for a zero thickness"
        );
        assert_eq!(app.tabs[i].scene.document.entities().count(), before);
        assert!(app.tabs[i].scene.document.get_entity(source).is_some());
    }

    /// A LOFT that fails ends its command: the error is shown, and no LOFT
    /// prompt or preview is left behind.
    #[test]
    fn a_loft_that_fails_ends_its_command() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut layer = codec::tables::Layer::new("Locked");
        layer.flags.locked = true;
        app.tabs[i].scene.document.layers.add_or_replace(layer);
        let mut section = |x: f64| {
            let mut line = codec::entities::Line::from_points(
                codec::types::Vector3::new(x, 0.0, 0.0),
                codec::types::Vector3::new(x + 1.0, 0.0, 0.0),
            );
            line.common.layer = "Locked".to_string();
            app.tabs[i].scene.add_entity(codec::EntityType::Line(line))
        };
        let first = section(0.0);
        let second = section(5.0);
        // Deleting the sections makes the locked layer a refusal.
        app.delete_objects = 1;
        app.tabs[i].active_cmd = Some(Box::new(
            crate::modules::draw::draw::line::LineCommand::new(),
        ));

        let _ = app.apply_cmd_result(CmdResult::LoftEntities {
            sections: vec![
                crate::command::LoftSectionSelection::Entity(first),
                crate::command::LoftSectionSelection::Entity(second),
            ],
            guides: Vec::new(),
            path: None,
            mode: crate::command::ExtrudeMode::Solid,
            options: crate::command::LoftOptions::default(),
            color: [1.0; 4],
        });

        assert!(
            app.command_line.last_error.is_some(),
            "no message for the refused LOFT"
        );
        assert!(
            app.tabs[i].active_cmd.is_none(),
            "a failed LOFT left its command active"
        );
        assert!(app.tabs[i].scene.preview_wires.is_empty());
    }
}

#[cfg(test)]
mod dispatched_command_task_tests {
    use super::super::*;
    use crate::command::CmdResult;
    use codec::entities::ViewportRenderMode as Mode;

    /// `CmdResult::Dispatch` and `CmdResult::Relaunch` run the assembled line
    /// through `dispatch_command`, and the Task it returns must reach the
    /// runtime: the render mode a VSCURRENT keyword picker chooses is applied
    /// by a message that Task carries.
    #[test]
    fn dispatch_and_relaunch_keep_the_task_the_command_returns() {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let i = app.active_tab;

        app.tabs[i].render_mode = Mode::Wireframe2D;
        let task = app.apply_cmd_result(CmdResult::Dispatch("VSCURRENT GOURAUDSHADED".into()));
        app.drive_headless_task(task).unwrap();
        assert_eq!(
            app.tabs[i].render_mode,
            Mode::GouraudShaded,
            "Dispatch dropped the dispatched command's task"
        );

        app.tabs[i].render_mode = Mode::Wireframe2D;
        let task = app.apply_cmd_result(CmdResult::Relaunch(
            "VSCURRENT GOURAUDSHADED".into(),
            Vec::new(),
        ));
        app.drive_headless_task(task).unwrap();
        assert_eq!(
            app.tabs[i].render_mode,
            Mode::GouraudShaded,
            "Relaunch dropped the dispatched command's task"
        );
    }
}

#[cfg(test)]
mod nested_command_suspension_tests {
    use super::super::*;
    use crate::command::StepInput;
    use glam::DVec3;

    fn new_line_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        succeeds(&mut app, |a| a.dispatch_command("LINE"));
        assert_eq!(active(&app), Some("LINE"));
        app
    }

    fn active(app: &OpenCADStudio) -> Option<&'static str> {
        app.tabs[app.active_tab]
            .active_cmd
            .as_deref()
            .map(|command| command.name())
    }

    fn submit_mtp(app: &mut OpenCADStudio) {
        let _ = app.update(Message::CommandInput("MTP".to_string()));
        let _ = app.update(Message::CommandSubmit);
        assert_eq!(active(app), Some("MTP"));
    }

    fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
    }

    fn line_anchor(app: &OpenCADStudio) -> Option<DVec3> {
        app.tabs[app.active_tab]
            .active_cmd
            .as_deref()
            .and_then(|command| command.resolved_anchor())
    }

    #[test]
    fn nested_mtp_returns_to_the_original_line_command() {
        let mut app = new_line_app();
        submit_mtp(&mut app);
        point(&mut app, 0.0, 0.0);

        // MTP is also a valid point-entry modifier inside MTP. Completing the
        // inner midpoint must feed the outer MTP, then return its result to LINE.
        submit_mtp(&mut app);
        point(&mut app, 2.0, 2.0);
        point(&mut app, 4.0, 4.0);

        assert_eq!(active(&app), Some("LINE"));
        assert_eq!(line_anchor(&app), Some(DVec3::new(1.5, 1.5, 0.0)));
        assert!(app.tabs[app.active_tab].suspended_cmd.is_none());
    }

    #[test]
    fn transparent_zoom_completion_preserves_the_outer_mtp_parent() {
        let mut app = new_line_app();
        submit_mtp(&mut app);
        point(&mut app, 0.0, 0.0);

        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        assert_eq!(active(&app), Some("ZOOM WINDOW"));
        assert!(app.tabs[app.active_tab].transparent_resume);
        point(&mut app, -5.0, -5.0);
        point(&mut app, 5.0, 5.0);
        assert_eq!(active(&app), Some("MTP"));
        assert!(!app.tabs[app.active_tab].transparent_resume);

        point(&mut app, 10.0, 0.0);
        assert_eq!(active(&app), Some("LINE"));
        assert_eq!(line_anchor(&app), Some(DVec3::new(5.0, 0.0, 0.0)));
        assert!(app.tabs[app.active_tab].suspended_cmd.is_none());
    }

    #[test]
    fn transparent_zoom_escape_preserves_the_outer_mtp_parent() {
        let mut app = new_line_app();
        submit_mtp(&mut app);
        point(&mut app, 0.0, 0.0);

        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        assert_eq!(active(&app), Some("ZOOM WINDOW"));
        let _ = app.update(Message::CommandEscape);
        assert_eq!(active(&app), Some("MTP"));
        assert!(!app.tabs[app.active_tab].transparent_resume);

        point(&mut app, 10.0, 0.0);
        assert_eq!(active(&app), Some("LINE"));
        assert_eq!(line_anchor(&app), Some(DVec3::new(5.0, 0.0, 0.0)));
        assert!(app.tabs[app.active_tab].suspended_cmd.is_none());
    }

    #[test]
    fn nested_transparent_zoom_restores_both_continuations() {
        let mut app = new_line_app();
        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        point(&mut app, -5.0, -5.0);
        point(&mut app, 5.0, 5.0);
        assert_eq!(active(&app), Some("ZOOM WINDOW"));
        assert!(app.tabs[0].transparent_resume);
        point(&mut app, -10.0, -10.0);
        point(&mut app, 10.0, 10.0);
        assert_eq!(active(&app), Some("LINE"));
        assert!(!app.tabs[0].transparent_resume);
        assert!(app.tabs[0].suspended_cmd.is_none());
    }

    #[test]
    fn nested_transparent_zoom_escape_restores_outer_zoom_then_line() {
        let mut app = new_line_app();
        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        succeeds(&mut app, |a| a.dispatch_command("'ZOOM W"));
        let _ = app.update(Message::CommandEscape);
        assert_eq!(active(&app), Some("ZOOM WINDOW"));
        assert!(app.tabs[0].transparent_resume);
        point(&mut app, -5.0, -5.0);
        point(&mut app, 5.0, 5.0);
        assert_eq!(active(&app), Some("LINE"));
        assert!(!app.tabs[0].transparent_resume);
        assert!(app.tabs[0].suspended_cmd.is_none());
    }

    fn fresh_drawing() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        app
    }

    fn run_command(app: &mut OpenCADStudio, command: &str) {
        let line = serde_json::json!({ "op": "run", "cmd": command }).to_string();
        reply_ok(&app.automation_op(&line));
    }

    /// The last Line committed to the active tab.
    fn last_line(app: &OpenCADStudio) -> codec::entities::Line {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter_map(|e| match e {
                codec::EntityType::Line(l) => Some(l.clone()),
                _ => None,
            })
            .last()
            .expect("a Line was committed")
    }

    /// Commit one new Line the way the LINE command does, with `selected`
    /// selected beforehand, and return it as stored.
    fn commit_new_line_over_selection(
        app: &mut OpenCADStudio,
        selected: codec::Handle,
    ) -> codec::entities::Line {
        let i = app.active_tab;
        app.tabs[i].scene.replace_selection([selected].into_iter().collect());
        app.sync_ribbon_from_selection();
        app.tabs[i].active_cmd = Some(Box::new(
            crate::modules::draw::draw::line::LineCommand::new(),
        ));
        let new_line = codec::EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::new(10.0, 0.0, 0.0),
            codec::types::Vector3::new(20.0, 0.0, 0.0),
        ));
        let _ = app.apply_cmd_result(crate::command::CmdResult::CommitEntity(new_line));
        last_line(app)
    }

    /// New objects take CECOLOR and CELWEIGHT from the drawing, not from the
    /// red line that is still selected (V1-002).
    #[test]
    fn a_new_line_takes_the_creation_defaults_not_the_selection() {
        let mut app = fresh_drawing();
        let mut red = codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(5.0, 0.0, 0.0),
        );
        red.common.color = codec::types::Color::Index(1);
        red.common.line_weight = codec::types::LineWeight::from_value(50);
        let red_handle = app.tabs[app.active_tab]
            .scene
            .add_entity(codec::EntityType::Line(red));
        app.tabs[app.active_tab].scene.document.header.current_entity_color =
            codec::types::Color::ByLayer;
        app.tabs[app.active_tab].scene.document.header.current_line_weight = -1;

        let committed = commit_new_line_over_selection(&mut app, red_handle);

        assert_eq!(
            committed.common.color,
            codec::types::Color::ByLayer,
            "the drawing's CECOLOR is ByLayer, so the new line is ByLayer"
        );
        assert_eq!(
            committed.common.line_weight,
            codec::types::LineWeight::from_value(-1),
            "CELWEIGHT, not the selected line's weight"
        );
    }

    /// LINETYPE SET changes the linetype the next new object takes, without
    /// waiting for a selection change (V1-003).
    #[test]
    fn linetype_set_is_what_the_next_new_line_takes() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        crate::io::linetypes::populate_document(&mut app.tabs[i].scene.document);
        run_command(&mut app, "LINETYPE SET DASHED");
        app.tabs[i].active_cmd = Some(Box::new(
            crate::modules::draw::draw::line::LineCommand::new(),
        ));
        let new_line = codec::EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(5.0, 0.0, 0.0),
        ));
        let _ = app.apply_cmd_result(crate::command::CmdResult::CommitEntity(new_line));

        assert_eq!(last_line(&app).common.linetype, "DASHED");
    }

    /// An OFFSET copy keeps its source's colour, linetype and lineweight even
    /// when the drawing's current values are ByLayer (V1-001).
    #[test]
    fn an_offset_copy_keeps_the_source_colour_linetype_and_lineweight() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        crate::io::linetypes::populate_document(&mut app.tabs[i].scene.document);
        let mut source = codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(10.0, 0.0, 0.0),
        );
        source.common.color = codec::types::Color::Index(1);
        source.common.linetype = "DASHED".to_string();
        source.common.line_weight = codec::types::LineWeight::from_value(35);
        app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Line(source.clone()));
        {
            let header = &mut app.tabs[i].scene.document.header;
            header.current_entity_color = codec::types::Color::ByLayer;
            header.current_line_weight = -1;
            header.current_linetype_name = "ByLayer".to_string();
        }
        app.sync_ribbon_from_selection();

        // The copy is the source moved 5 units up, as OFFSET makes it.
        let mut copy = source;
        copy.start.y += 5.0;
        copy.end.y += 5.0;
        app.tabs[i].active_cmd = Some(Box::new(
            crate::modules::draw::modify::offset::OffsetCommand::new(),
        ));
        let _ = app.apply_cmd_result(crate::command::CmdResult::CommitEntity(
            codec::EntityType::Line(copy),
        ));

        let committed = last_line(&app);
        assert_eq!(committed.common.color, codec::types::Color::Index(1));
        assert_eq!(committed.common.linetype, "DASHED");
        assert_eq!(
            committed.common.line_weight,
            codec::types::LineWeight::from_value(35)
        );
    }
}

#[cfg(test)]
mod parameter_apply_tests {
    use super::super::*;
    use crate::scene::named_parameters::DrivingValue;
    use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
    use crate::ui::window::named_parameters::{ParamEditorRow, ParamField};

    fn row(name: &str, formula: &str) -> ParamEditorRow {
        ParamEditorRow {
            name: name.to_string(),
            formula: formula.to_string(),
        }
    }

    fn fresh_drawing() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn has_error(app: &OpenCADStudio) -> bool {
        app.command_line
            .history
            .iter()
            .any(|e| e.kind == crate::ui::command_line::EntryKind::Error)
    }

    fn add_line(app: &mut OpenCADStudio, x1: f64, y1: f64, x2: f64, y2: f64) -> Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Line(
                codec::entities::Line::from_points(
                    codec::types::Vector3::new(x1, y1, 0.0),
                    codec::types::Vector3::new(x2, y2, 0.0),
                ),
            ))
    }

    /// The start point of a line, as (x, y).
    fn start_of(app: &OpenCADStudio, line: Handle) -> (f64, f64) {
        match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.start.x, l.start.y),
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    fn constraint_count(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .map_or(0, |set| set.constraints.len())
    }

    fn undo_count(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab].history.undo_stack.len()
    }

    /// Two dimensions that cannot both hold (3 + 4 < 10 between two fixed
    /// points) refuse the second edit: the constraint is not added, the point
    /// stays where the first one put it, no undo step is kept, and the reason
    /// is reported (K5-001).
    #[test]
    fn a_constraint_that_cannot_hold_is_refused_and_the_edit_is_rolled_back() {
        let mut app = fresh_drawing();
        let a = add_line(&mut app, 0.0, 0.0, 1.0, 0.0);
        let b = add_line(&mut app, 10.0, 0.0, 11.0, 0.0);
        let p = add_line(&mut app, 3.0, 0.5, 4.0, 0.5);
        for line in [a, b] {
            let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
                kind: ConstraintKind::Fixed,
                refs: vec![ParametricRef::point(line, 0)],
                driving_param: None,
                label: "Fixed constraint",
            });
        }
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(a, 0), ParametricRef::point(p, 0)],
            driving_param: Some(DrivingValue::Literal(3.0)),
            label: "Distance constraint",
        });
        let count = constraint_count(&app);
        let p_before = start_of(&app, p);
        let undo = undo_count(&app);

        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(b, 0), ParametricRef::point(p, 0)],
            driving_param: Some(DrivingValue::Literal(4.0)),
            label: "Distance constraint",
        });

        assert_eq!(constraint_count(&app), count, "the refused constraint is not added");
        assert_eq!(start_of(&app, p), p_before, "the point keeps its solved position");
        assert_eq!(undo_count(&app), undo, "a refused edit keeps no undo step");
        assert!(has_error(&app), "the refusal must be reported");
    }

    /// A dimension whose parameter cannot be evaluated is refused at the
    /// Properties palette: the formula is rejected and the parameter and the
    /// dimension it drives keep their values (K5-003).
    #[test]
    fn a_formula_that_gives_no_value_is_refused_and_the_dimension_still_holds() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "4"), row("b", "2")];
        app.apply_named_parameter_editor_rows();
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(DrivingValue::Named("b".to_string())),
            label: "Distance constraint",
        });
        let index_b = 1;

        let _ = app.update(Message::PropParamInput {
            index: index_b,
            field: ParamField::Formula,
            value: "sqrt(a-5)".to_string(),
        });
        let _ = app.update(Message::PropParamCommit {
            index: index_b,
            field: ParamField::Formula,
        });

        let table = app.tabs[i].scene.named_parameters();
        assert_eq!(table.get("b").map(|p| p.source.as_str()), Some("2"));
        assert_eq!(table.resolve("b"), Ok(2.0));
        let (start, end) = match app.tabs[i].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.start, l.end),
            other => panic!("expected a Line, got {other:?}"),
        };
        assert!(
            ((end - start).length() - 2.0).abs() < 1e-6,
            "the dimension still holds at 2"
        );
        assert!(has_error(&app));
    }

    /// Typing 'new=formula' into a parameter whose formula is invalid changes
    /// nothing: the parameter keeps its name and value, the constraint it
    /// drives still names it, and no undo step is kept (K5-005).
    #[test]
    fn a_rename_with_an_invalid_formula_changes_nothing() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("d1", "10")];
        app.apply_named_parameter_editor_rows();
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(DrivingValue::Named("d1".to_string())),
            label: "Distance constraint",
        });
        let undo = undo_count(&app);

        app.apply_parameter_input(i, "d1", "hole=1 +");

        let table = app.tabs[i].scene.named_parameters();
        assert_eq!(table.resolve("d1"), Ok(10.0));
        assert!(!table.contains("hole"));
        assert_eq!(undo_count(&app), undo, "a failed edit keeps no undo step");
        assert!(has_error(&app));
        let driven = app.tabs[i]
            .scene
            .parametric_constraint_set(ParametricScope::ModelSpace)
            .and_then(|set| set.constraints.first())
            .and_then(|c| c.driving_param.clone());
        assert_eq!(driven, Some(DrivingValue::Named("d1".to_string())));
    }

    /// Renaming a parameter in the Properties palette rewrites the formulas
    /// that use it, as the command line rename does, so a dimension driven by
    /// a dependent parameter keeps its value (K5-007).
    #[test]
    fn renaming_a_parameter_in_the_palette_rewrites_the_formulas_that_use_it() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "5"), row("b", "a*2")];
        app.apply_named_parameter_editor_rows();
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(DrivingValue::Named("b".to_string())),
            label: "Distance constraint",
        });

        let _ = app.update(Message::PropParamInput {
            index: 0,
            field: ParamField::Name,
            value: "x".to_string(),
        });
        let _ = app.update(Message::PropParamCommit {
            index: 0,
            field: ParamField::Name,
        });

        let table = app.tabs[i].scene.named_parameters();
        assert!(!table.contains("a"));
        assert_eq!(table.resolve("x"), Ok(5.0));
        assert_eq!(table.resolve("b"), Ok(10.0));
        assert_eq!(table.get("b").map(|p| p.source.as_str()), Some("x*2"));
        assert!(!has_error(&app));
    }

    /// An existing parameter typed into a typo refuses the whole Apply: the
    /// table, the other parameters and the description stay as they were.
    #[test]
    fn apply_with_a_typo_in_an_existing_parameter_is_refused_as_a_whole() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "10"), row("b", "2")];
        app.apply_named_parameter_editor_rows();
        app.tabs[i]
            .scene
            .named_parameters_mut()
            .set_description("a", "wall");
        let before = app.tabs[i].scene.named_parameters().clone();

        app.named_parameter_editor_rows = vec![row("a", "1 +"), row("c", "5")];
        app.apply_named_parameter_editor_rows();

        let table = app.tabs[i].scene.named_parameters();
        assert_eq!(table, &before, "a refused Apply must not change the table");
        assert_eq!(table.resolve("a"), Ok(10.0));
        assert_eq!(table.description("a"), "wall");
        assert!(table.contains("b"), "a row left out of a refused Apply stays");
        assert!(!table.contains("c"));
        assert!(has_error(&app), "the bad row must be reported");
    }

    /// A valid Apply keeps the description of every parameter it keeps.
    #[test]
    fn a_valid_apply_keeps_each_kept_parameters_description() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "10")];
        app.apply_named_parameter_editor_rows();
        app.tabs[i]
            .scene
            .named_parameters_mut()
            .set_description("a", "wall");

        app.named_parameter_editor_rows = vec![row("a", "3"), row("c", "a*2")];
        app.apply_named_parameter_editor_rows();

        let table = app.tabs[i].scene.named_parameters();
        assert_eq!(table.resolve("a"), Ok(3.0));
        assert_eq!(table.description("a"), "wall");
        assert_eq!(table.resolve("c"), Ok(6.0));
        assert_eq!(table.description("c"), "");
        assert!(!has_error(&app));
    }

    /// A name typed on two rows refuses the whole Apply, and the existing
    /// table is untouched.
    #[test]
    fn apply_with_a_duplicated_name_is_refused_as_a_whole() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("x", "1")];
        app.apply_named_parameter_editor_rows();
        let before = app.tabs[i].scene.named_parameters().clone();

        app.named_parameter_editor_rows = vec![row("x", "2"), row("x", "3"), row("y", "4")];
        app.apply_named_parameter_editor_rows();

        assert_eq!(app.tabs[i].scene.named_parameters(), &before);
        assert_eq!(app.tabs[i].scene.named_parameters().resolve("x"), Ok(1.0));
        assert!(!app.tabs[i].scene.named_parameters().contains("y"));
        assert!(has_error(&app));
    }

    /// A formula with no name is refused; a blank row from "Add parameter"
    /// (no name and no formula yet) is simply not a parameter.
    #[test]
    fn a_nameless_formula_is_refused_and_a_blank_added_row_is_ignored() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("", "5")];
        app.apply_named_parameter_editor_rows();
        assert!(app.tabs[i].scene.named_parameters().is_empty());
        assert!(has_error(&app));

        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![ParamEditorRow::default(), row("a", "7")];
        app.apply_named_parameter_editor_rows();
        assert_eq!(app.tabs[i].scene.named_parameters().resolve("a"), Ok(7.0));
        assert!(!has_error(&app));
    }

    /// The length of a line, from its end points.
    fn length_of(app: &OpenCADStudio, line: Handle) -> f64 {
        match app.tabs[app.active_tab].scene.document.get_entity(line) {
            Some(codec::EntityType::Line(l)) => (l.end - l.start).length(),
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    /// One undo transaction with two bumps. The first refuses (a distance from
    /// `b` to `p` that cannot hold with the fixed distance from `a` to `p`); the
    /// second is an ordinary edit of an unrelated line. The refusal is kept for
    /// the whole transaction, so all of it is rolled back: the refused
    /// constraint is not kept, the point and the second line keep their
    /// positions, no undo step is kept, and the refusal is shown (K5-001).
    #[test]
    fn a_refusal_in_one_bump_rolls_back_the_whole_transaction() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        let a = add_line(&mut app, 0.0, 0.0, 1.0, 0.0);
        let b = add_line(&mut app, 10.0, 0.0, 11.0, 0.0);
        let p = add_line(&mut app, 3.0, 0.5, 4.0, 0.5);
        let other = add_line(&mut app, 20.0, 20.0, 21.0, 20.0);
        for line in [a, b] {
            let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
                kind: ConstraintKind::Fixed,
                refs: vec![ParametricRef::point(line, 0)],
                driving_param: None,
                label: "Fixed constraint",
            });
        }
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(a, 0), ParametricRef::point(p, 0)],
            driving_param: Some(DrivingValue::Literal(3.0)),
            label: "Distance constraint",
        });
        let count = constraint_count(&app);
        let undo = undo_count(&app);
        let p_before = start_of(&app, p);
        let other_before = start_of(&app, other);

        let pending = app
            .begin_undo(i, "Two bumps", 0, true)
            .expect("a recording is opened");
        // Bump 1: the distance from b to p, which cannot hold.
        let scope = ParametricScope::ModelSpace;
        let before = app.tabs[i]
            .scene
            .parametric_constraint_set(scope)
            .cloned()
            .unwrap_or_else(|| crate::scene::parametric_constraints::ParametricConstraintSet::new(scope));
        app.tabs[i]
            .scene
            .record_undo_parametric_constraints_before(scope, before);
        app.tabs[i]
            .scene
            .parametric_constraint_set_mut(scope)
            .add(
                ConstraintKind::Distance,
                vec![ParametricRef::point(b, 0), ParametricRef::point(p, 0)],
                Some(DrivingValue::Literal(4.0)),
            );
        app.tabs[i].scene.bump_entities_with_parametric_policy(
            &[
                (b, crate::scene::ChangeKind::Modified),
                (p, crate::scene::ChangeKind::Modified),
            ],
            &[],
            false,
        );
        // Bump 2: an ordinary edit of the unrelated line, which holds.
        let before = app.tabs[i].scene.document.get_entity_arc(other);
        app.tabs[i].scene.record_undo_before(other, before);
        if let Some(codec::EntityType::Line(line)) =
            app.tabs[i].scene.document.get_entity_mut(other)
        {
            line.start.x += 5.0;
            line.end.x += 5.0;
        }
        app.tabs[i].scene.mark_entity_dirty(other);
        app.tabs[i].scene.bump_entities_with_parametric_policy(
            &[(other, crate::scene::ChangeKind::Modified)],
            &[],
            false,
        );
        app.commit_undo_delta(i, pending);

        assert_eq!(constraint_count(&app), count, "the refused constraint is not kept");
        assert_eq!(start_of(&app, p), p_before, "the point keeps its position");
        assert_eq!(
            start_of(&app, other),
            other_before,
            "the second bump of the transaction is rolled back too"
        );
        assert_eq!(undo_count(&app), undo, "a refused transaction keeps no undo step");
        assert!(
            app.command_line.history.iter().any(|entry| {
                entry.kind == crate::ui::command_line::EntryKind::Error
                    && entry.text.contains("cannot be satisfied")
            }),
            "the refusal is shown"
        );
    }

    /// Deleting `a` from the Parameters Manager while `b = a * 2` drives a
    /// dimension is accepted, as AutoCAD accepts it: `b` becomes the constant 10
    /// and the dimension keeps 10. One undo step restores `a` and `b = a * 2`
    /// (K5-006).
    #[test]
    fn deleting_a_parameter_from_the_manager_gives_its_dependents_their_values() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "5"), row("b", "a * 2")];
        app.apply_named_parameter_editor_rows();
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(DrivingValue::Named("b".to_string())),
            label: "Distance constraint",
        });
        let undo = undo_count(&app);
        let index_a = app.tabs[i]
            .scene
            .named_parameters()
            .iter()
            .position(|p| p.name == "a")
            .expect("a is defined");

        let _ = app.update(Message::PropParamDelete(index_a));

        let table = app.tabs[i].scene.named_parameters();
        assert!(!table.contains("a"));
        assert_eq!(table.get("b").map(|p| p.source.as_str()), Some(""));
        assert_eq!(table.resolve("b"), Ok(10.0));
        assert!((length_of(&app, line) - 10.0).abs() < 1e-9, "the dimension keeps 10");
        assert_eq!(undo_count(&app), undo + 1, "the delete is one undo step");
        assert!(!has_error(&app));

        app.undo_steps(1);
        let table = app.tabs[i].scene.named_parameters();
        assert!(table.contains("a"));
        assert_eq!(table.get("b").map(|p| p.source.as_str()), Some("a * 2"));
        assert_eq!(table.resolve("b"), Ok(10.0));
    }

    /// The same delete from the command line (-PARAMETERS Delete), which gives
    /// the same result: `b` is the constant 10 and the dimension keeps it (K5-006).
    #[test]
    fn deleting_a_parameter_from_the_command_line_gives_its_dependents_their_values() {
        let mut app = fresh_drawing();
        let i = app.active_tab;
        app.named_parameter_editor_rows = vec![row("a", "5"), row("b", "a * 2")];
        app.apply_named_parameter_editor_rows();
        let line = add_line(&mut app, 0.0, 0.0, 10.0, 0.0);
        let _ = app.apply_cmd_result(CmdResult::AddParametricConstraint {
            kind: ConstraintKind::Distance,
            refs: vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
            driving_param: Some(DrivingValue::Named("b".to_string())),
            label: "Distance constraint",
        });
        let undo = undo_count(&app);

        app.delete_parameter(i, "a");

        let table = app.tabs[i].scene.named_parameters();
        assert!(!table.contains("a"));
        assert_eq!(table.resolve("b"), Ok(10.0));
        assert!((length_of(&app, line) - 10.0).abs() < 1e-9, "the dimension keeps 10");
        assert_eq!(undo_count(&app), undo + 1, "the delete is one undo step");
        assert!(!has_error(&app));
    }
}
