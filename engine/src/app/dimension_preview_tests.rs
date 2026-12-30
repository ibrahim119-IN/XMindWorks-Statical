//! Styled placement previews must show the text and geometry the command
//! commits at the same stage. Viewport measurement cases live in
//! `viewport_dimension_tests`; these cover the remaining creation commands
//! in model space, style inheritance, batches, and degenerate stages.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::viewport_dimension_tests::preview_text as text;
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Arc, Circle, Line};
use codec::types::{Handle, Vector3};
use codec::EntityType;
use glam::DVec3;

fn app() -> (OpenCADStudio, usize) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    (app, i)
}

fn style_name(entity: &EntityType) -> String {
    let EntityType::Dimension(dimension) = entity else {
        panic!("expected dimension")
    };
    dimension.base().style_name.clone()
}

fn committed(app: &OpenCADStudio) -> Vec<EntityType> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Dimension(_)))
        .cloned()
        .collect()
}

/// Styled preview entities at `cursor`, asserting they also tessellate.
fn preview(app: &OpenCADStudio, i: usize, cursor: DVec3) -> Vec<EntityType> {
    let entities = app.dimension_preview_entities(i, cursor).unwrap();
    assert!(!entities.is_empty(), "no styled preview at {cursor}");
    assert!(!app.dimension_preview_wires(i, cursor).unwrap().is_empty());
    entities
}

fn commit_and_compare(app: &mut OpenCADStudio, i: usize, cursor: DVec3) -> EntityType {
    let previewed = preview(app, i, cursor);
    assert_eq!(previewed.len(), 1);
    let before = committed(app).len();
    succeeds(app, |a| a.feed_command(StepInput::Point(cursor)));
    let after = committed(app);
    assert_eq!(after.len(), before + 1, "commit did not add one dimension");
    let entity = after.last().unwrap().clone();
    assert_eq!(text(app, &entity), text(app, &previewed[0]));
    assert_eq!(style_name(&entity), style_name(&previewed[0]));
    entity
}

#[test]
fn ordinate_preview_matches_commit() {
    let (mut app, i) = app();
    succeeds(&mut app, |a| a.dispatch_command("DIMORDINATE"));
    assert!(app.dimension_preview_entities(i, DVec3::ZERO).is_none());
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(12.5, 40.0, 0.0))));
    let entity = commit_and_compare(&mut app, i, DVec3::new(12.5, 90.0, 0.0));
    // A new drawing is metric and current on ISO-25, whose decimal separator
    // is a comma and whose trailing zeros are suppressed.
    assert_eq!(text(&app, &entity), "12,5");
}

#[test]
fn arc_length_preview_matches_commit_for_full_and_partial_arcs() {
    let (mut app, i) = app();
    let mut arc = Arc::new();
    arc.center = Vector3::ZERO;
    arc.radius = 50.0;
    arc.start_angle = 0.0;
    arc.end_angle = std::f64::consts::FRAC_PI_2;
    let handle = app.tabs[i].scene.add_entity(EntityType::Arc(arc));
    let on_arc = |degrees: f64| {
        let radians = degrees.to_radians();
        DVec3::new(50.0 * radians.cos(), 50.0 * radians.sin(), 0.0)
    };

    succeeds(&mut app, |a| a.dispatch_command("DIMARC"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, on_arc(45.0))));
    let full = commit_and_compare(&mut app, i, DVec3::new(60.0, 60.0, 0.0));

    succeeds(&mut app, |a| a.dispatch_command("DIMARC"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, on_arc(45.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("P".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(on_arc(10.0))));
    // While the second partial point is acquired the command has no
    // committable dimension; the plain arc preview stays in charge.
    assert!(app.dimension_preview_entities(i, on_arc(80.0)).is_none());
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(on_arc(80.0))));
    let partial = commit_and_compare(&mut app, i, DVec3::new(60.0, 60.0, 0.0));
    assert_ne!(text(&app, &full), text(&app, &partial));
}

#[test]
fn jogged_radius_preview_matches_commit_at_text_and_jog_stages() {
    let (mut app, i) = app();
    let mut circle = Circle::new();
    circle.center = Vector3::ZERO;
    circle.radius = 100.0;
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    succeeds(&mut app, |a| a.dispatch_command("DIMJOGGED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(100.0, 0.0, 0.0))));
    assert!(app
        .dimension_preview_entities(i, DVec3::new(30.0, 0.0, 0.0))
        .is_none());
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(30.0, 0.0, 0.0))));
    let text_position = DVec3::new(150.0, 40.0, 0.0);
    let staged = preview(&app, i, text_position);
    assert_eq!(staged.len(), 1);
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(text_position)));
    let entity = commit_and_compare(&mut app, i, DVec3::new(90.0, 20.0, 0.0));
    assert_eq!(text(&app, &entity), text(&app, &staged[0]));
    assert_eq!(text(&app, &entity), "R100");
}

#[test]
fn angular_three_point_preview_matches_commit() {
    let (mut app, i) = app();
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
    assert!(app
        .dimension_preview_entities(i, DVec3::new(0.0, 100.0, 0.0))
        .is_none());
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 100.0, 0.0))));
    let entity = commit_and_compare(&mut app, i, DVec3::new(70.0, 70.0, 0.0));
    assert_eq!(text(&app, &entity), "90°");
}

fn place_linear(app: &mut OpenCADStudio, first: DVec3, second: DVec3, line: DVec3) -> Handle {
    succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(app, |a| a.feed_command(StepInput::Point(first)));
    succeeds(app, |a| a.feed_command(StepInput::Point(second)));
    succeeds(app, |a| a.feed_command(StepInput::Point(line)));
    committed(app).last().unwrap().common().handle
}

#[test]
fn continue_and_baseline_previews_follow_style_inheritance() {
    let (mut app, i) = app();
    let default_style = app.tabs[i]
        .scene
        .document
        .header
        .current_dimstyle_name
        .clone();
    let mut style = codec::tables::DimStyle::new("Inherit");
    style.dimlfac = 2.0;
    app.tabs[i].scene.document.dim_styles.add(style).unwrap();
    app.tabs[i].scene.document.header.current_dimstyle_name = "Inherit".into();
    let base = place_linear(
        &mut app,
        DVec3::ZERO,
        DVec3::new(100.0, 0.0, 0.0),
        DVec3::new(50.0, -20.0, 0.0),
    );
    assert_eq!(text(&app, committed(&app).last().unwrap()), "200");
    app.tabs[i].scene.document.header.current_dimstyle_name = default_style;

    // DIMCONTINUEMODE=1 keeps the base dimension's style in the preview.
    app.dimension_continue_mode = 1;
    app.tabs[i].scene.last_created_dimension = Some(base);
    succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
    let inherited = commit_and_compare(&mut app, i, DVec3::new(250.0, 0.0, 0.0));
    assert_eq!(style_name(&inherited), "Inherit");
    assert_eq!(text(&app, &inherited), "300");

    // DIMCONTINUEMODE=0 runs the current creation defaults over the built
    // dimension instead; preview and commit must still agree.
    app.dimension_continue_mode = 0;
    app.tabs[i].scene.last_created_dimension = Some(inherited.common().handle);
    succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
    commit_and_compare(&mut app, i, DVec3::new(350.0, 0.0, 0.0));

    app.dimension_continue_mode = 1;
    app.tabs[i].scene.last_created_dimension = Some(base);
    succeeds(&mut app, |a| a.dispatch_command("DIMBASELINE"));
    let baseline = commit_and_compare(&mut app, i, DVec3::new(300.0, 0.0, 0.0));
    assert_eq!(style_name(&baseline), "Inherit");
    assert_eq!(text(&app, &baseline), "600");
}

#[test]
fn qdim_preview_matches_the_committed_batch() {
    let (mut app, i) = app();
    let segments = [(0.0, 40.0), (40.0, 100.0), (100.0, 130.0)];
    for (start, end) in segments {
        let line = Line::from_points(Vector3::new(start, 0.0, 0.0), Vector3::new(end, 0.0, 0.0));
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
        app.tabs[i].scene.select_entity(handle, false);
    }
    succeeds(&mut app, |a| a.dispatch_command("QDIM"));
    let cursor = DVec3::new(60.0, 40.0, 0.0);
    let previewed = preview(&app, i, cursor);
    assert_eq!(previewed.len(), segments.len());
    let mut preview_texts: Vec<String> = previewed.iter().map(|e| text(&app, e)).collect();
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(cursor)));
    let mut committed_texts: Vec<String> = committed(&app).iter().map(|e| text(&app, e)).collect();
    preview_texts.sort();
    committed_texts.sort();
    assert_eq!(committed_texts, preview_texts);
    assert_eq!(committed_texts, ["30", "40", "60"]);
}

#[test]
fn degenerate_linear_preview_defers_to_plain_rubber_band() {
    let (mut app, i) = app();
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    assert!(app.dimension_preview_entities(i, DVec3::ZERO).is_none());
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    assert!(app
        .dimension_preview_entities(i, DVec3::ZERO)
        .is_some_and(|entities| entities.is_empty()));
    assert!(app.dimension_preview_wires(i, DVec3::ZERO).is_none());
    assert!(committed(&app).is_empty());
    let cursor = DVec3::new(80.0, 0.0, 0.0);
    let styled = preview(&app, i, cursor);
    assert_eq!(text(&app, &styled[0]), "80");
    assert!(committed(&app).is_empty(), "hover must not commit");
}

fn linear_definition(app: &OpenCADStudio, handle: Handle) -> Vector3 {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Dimension(codec::entities::Dimension::Linear(dimension))) => {
            dimension.definition_point
        }
        _ => panic!("linear dimension expected"),
    }
}

#[test]
fn dimspace_window_selection_orders_each_side_and_carries_moved_text() {
    for (near_y, far_y, expected_near, expected_far) in [
        (-10.0, -30.0, -5.0, -10.0),
        (-10.0, 30.0, -5.0, 5.0),
    ] {
        for reverse in [false, true] {
            let (mut app, i) = app();
            let base = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::ZERO);
            let near = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * near_y);
            let far = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * far_y);
            succeeds(&mut app, |a| a.dispatch_command("DIMTEDIT"));
            succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(near, DVec3::Y * near_y)));
            succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(40.0, -50.0, 0.0))));
            let text_before = match app.tabs[i].scene.document.get_entity(near).unwrap() {
                EntityType::Dimension(dimension) => dimension.base().clone(),
                _ => panic!("dimension expected"),
            };
            let line_before = linear_definition(&app, near);
            let others = if reverse { vec![near, far] } else { vec![far, near] };
            succeeds(&mut app, |a| a.dispatch_command("DIMSPACE"));
            succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, DVec3::ZERO)));
            app.tabs[i].scene.select_entities(&others);
            succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(others)));
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("5".into())));
            // Base y=0: nearest on either side is 5 away; the next below is 2 * 5 = 10 away.
            assert_eq!(linear_definition(&app, near).y, expected_near);
            assert_eq!(linear_definition(&app, far).y, expected_far);
            let EntityType::Dimension(dimension) = app.tabs[i].scene.document.get_entity(near).unwrap() else {
                panic!("dimension expected")
            };
            let displacement = Vector3::new(0.0, expected_near - line_before.y, 0.0);
            assert!(dimension.base().text_user_positioned);
            assert_eq!(dimension.base().text_middle_point, text_before.text_middle_point + displacement);
            assert_eq!(dimension.base().insertion_point, text_before.insertion_point + displacement);
        }
    }
}

#[test]
fn qdim_baseline_steps_three_points_by_scaled_spacing_in_preview_and_commit() {
    let (mut app, i) = app();
    let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
    let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
    style.dimdli = 3.75;
    style.dimscale = 100.0;
    for (first, second) in [(10.0, 20.0), (20.0, 30.0)] {
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(first, 0.0, 0.0), Vector3::new(second, 0.0, 0.0),
        )));
        app.tabs[i].scene.select_entity(handle, false);
    }
    succeeds(&mut app, |a| a.dispatch_command("QDIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("B".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("P".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    let cursor = DVec3::new(20.0, 40.0, 0.0);
    let previewed = preview(&app, i, cursor);
    let coordinates = |entities: &[EntityType]| entities.iter().map(|entity| {
        let EntityType::Dimension(codec::entities::Dimension::Linear(dimension)) = entity else {
            panic!("linear baseline expected")
        };
        dimension.definition_point.y
    }).collect::<Vec<_>>();
    // DIMDLI * DIMSCALE = 3.75 * 100 = 375; y = 40 + index * 375.
    assert_eq!(coordinates(&previewed), vec![40.0, 415.0, 790.0]);
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(cursor)));
    assert_eq!(coordinates(&committed(&app)), vec![40.0, 415.0, 790.0]);
}

#[test]
fn qdim_d_p_t_and_full_keywords_reach_their_prompt_actions() {
    for (diameter, datum, settings) in [("D", "P", "T"), ("Diameter", "datumPoint", "seTtings")] {
        let (mut app, i) = app();
        let mut circle = Circle::new();
        circle.radius = 10.0;
        let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
        app.tabs[i].scene.select_entity(handle, false);
        succeeds(&mut app, |a| a.dispatch_command("QDIM"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(settings.into())));
        assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Endpoints/Intersections"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("E".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(datum.into())));
        assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Specify datum point"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(diameter.into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(20.0, 20.0, 0.0))));
        assert!(matches!(committed(&app).as_slice(), [EntityType::Dimension(codec::entities::Dimension::Diameter(_))]));
    }
}

#[test]
fn dimbaseline_uses_scaled_spacing_and_accepts_zero_dimdli() {
    for (dimdli, expected_y) in [(3.75, -395.0), (0.0, -20.0)] {
        let (mut app, i) = app();
        let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
        style.dimdli = dimdli;
        style.dimscale = 100.0;
        place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::new(50.0, -20.0, 0.0));
        succeeds(&mut app, |a| a.dispatch_command("DIMBASELINE"));
        let entity = commit_and_compare(&mut app, i, DVec3::X * 200.0);
        // Below the base: -20 - (3.75 * 100) = -395; DIMDLI=0 leaves -20.
        assert_eq!(linear_definition(&app, entity.common().handle).y, expected_y);
    }
}

#[test]
fn qdim_baseline_restarts_spacing_on_each_side_of_a_middle_datum() {
    let (mut app, i) = app();
    let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
    let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
    style.dimdli = 3.75;
    style.dimscale = 100.0;
    for (start, end) in [(0.0, 10.0), (10.0, 20.0), (20.0, 30.0), (30.0, 40.0)] {
        let handle = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(start, 0.0, 0.0), Vector3::new(end, 0.0, 0.0),
        )));
        app.tabs[i].scene.select_entity(handle, false);
    }
    succeeds(&mut app, |a| a.dispatch_command("QDIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("B".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("P".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(20.0, 0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(20.0, 40.0, 0.0))));
    let mut placed: Vec<_> = committed(&app).iter().map(|entity| {
        let EntityType::Dimension(codec::entities::Dimension::Linear(dimension)) = entity else {
            panic!("linear baseline expected")
        };
        (dimension.second_point.x, dimension.definition_point.y)
    }).collect();
    placed.sort_by(|first, second| first.0.total_cmp(&second.0));
    // From datum x=20: x=10 and 30 are nearest on their sides at y=40;
    // x=0 and 40 are next at y=40 + 3.75 * 100 = 415.
    assert_eq!(placed, vec![(0.0, 415.0), (10.0, 40.0), (30.0, 40.0), (40.0, 415.0)]);
}

#[test]
fn dimspace_filters_control_targets_and_leaves_noop_history_unchanged() {
    let (mut app, i) = app();
    let base = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::ZERO);
    let other = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * -20.0);
    let vertical = place_linear(&mut app, DVec3::ZERO, DVec3::Y * 100.0, DVec3::new(50.0, 50.0, 0.0));
    let vertical_before = app.tabs[i].scene.document.get_entity(vertical).unwrap().clone();
    let spacing = || crate::command::CmdResult::SpaceDimensions {
        base, others: vec![base, other, other, vertical], spacing: Some(5.0),
    };
    succeeds(&mut app, |a| a.apply_cmd_result(spacing()));
    // The base and duplicate consume no stack positions; the one parallel target below y=0 goes to -5.
    assert_eq!(linear_definition(&app, base).y, 0.0);
    assert_eq!(linear_definition(&app, other).y, -5.0);
    assert_eq!(app.tabs[i].scene.document.get_entity(vertical), Some(&vertical_before));
    assert!(app.command_line.history.iter().any(|entry| entry.text.contains("non-parallel")));
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision_before = app.tabs[i].scene.entity_revision;
    succeeds(&mut app, |a| a.apply_cmd_result(spacing()));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
    succeeds(&mut app, |a| a.apply_cmd_result(crate::command::CmdResult::SpaceDimensions {
        base, others: vec![base], spacing: Some(5.0),
    }));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    let mut circle = Circle::new();
    circle.radius = 10.0;
    let invalid = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    refused(&mut app, "select a linear or aligned dimension", |a| {
        a.apply_cmd_result(crate::command::CmdResult::SpaceDimensions {
            base: invalid, others: vec![other], spacing: Some(5.0),
        })
    });
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
}

#[test]
fn dimspace_missing_style_uses_scaled_measurement_fallback() {
    for (measurement, expected) in [(1, -375.0), (0, -38.0)] {
        let (mut app, i) = app();
        let base = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::ZERO);
        let other = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * -20.0);
        let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        app.tabs[i].scene.document.dim_styles.remove(&name);
        app.tabs[i].scene.document.header.measurement = measurement;
        app.tabs[i].scene.document.header.dim_scale = 100.0;
        succeeds(&mut app, |a| a.apply_cmd_result(crate::command::CmdResult::SpaceDimensions {
            base, others: vec![other], spacing: None,
        }));
        // Below y=0: metric -(3.75 * 100) = -375; imperial -(0.38 * 100) = -38.
        assert_eq!(linear_definition(&app, other).y, expected);
    }
}

#[test]
fn dimbaseline_picked_base_uses_the_same_style_for_spacing_and_commit() {
    for (inherit, expected_y) in [(false, -395.0), (true, -40.0)] {
        let (mut app, i) = app();
        let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
        style.dimdli = 3.75;
        style.dimscale = 100.0;
        let base = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::new(50.0, -20.0, 0.0));
        succeeds(&mut app, |a| a.dispatch_command("DIMOVERRIDE"));
        for entry in ["DIMDLI", "10", "DIMSCALE", "2"] {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text(entry.into())));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![base])));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        app.dimension_continue_mode = if inherit { 1 } else { 0 };
        succeeds(&mut app, |a| a.dispatch_command("DIMBASELINE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, DVec3::new(0.0, -20.0, 0.0))));
        let entity = commit_and_compare(&mut app, i, DVec3::X * 200.0);
        // Current style: -20 - 3.75 * 100 = -395; inherited overrides: -20 - 10 * 2 = -40.
        assert_eq!(linear_definition(&app, entity.common().handle).y, expected_y);
        let data = &entity.common().extended_data;
        assert_eq!(crate::entities::dim_override::real(data, crate::entities::dim_override::DIMDLI), inherit.then_some(10.0));
        assert_eq!(crate::entities::dim_override::real(data, crate::entities::dim_override::DIMSCALE), inherit.then_some(2.0));
    }
}

#[test]
fn qdim_refuses_nonfinite_spacing_and_accepts_zero() {
    // f64::MAX * 2 exceeds the largest finite f64 even though both inputs are finite.
    for (dimdli, dimscale) in [(f64::NAN, 1.0), (f64::INFINITY, 1.0), (1.0, f64::NAN), (f64::MAX, 2.0)] {
        let (mut app, i) = app();
        let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
        let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
        style.dimdli = dimdli;
        style.dimscale = dimscale;
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].scene.entity_revision;
        refused(&mut app, "Requires a numeric value.", |a| a.dispatch_command("QDIM"));
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
        assert!(committed(&app).is_empty());
    }
    let (mut app, i) = app();
    let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
    app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap().dimdli = 0.0;
    succeeds(&mut app, |a| a.dispatch_command("QDIM"));
    assert!(app.tabs[i].active_cmd.is_some());
}

#[test]
fn two_dimension_previews_without_an_edit_build_the_pass_index_once() {
    let (mut app, i) = app();
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
    app.tabs[i].scene.clear_dimension_pass_cache_for_test();
    crate::entities::dimension::PASS_INDEX_BUILDS.with(|count| count.set(0));
    assert!(!app.dimension_preview_wires(i, DVec3::new(50.0, 20.0, 0.0)).unwrap().is_empty());
    assert!(!app.dimension_preview_wires(i, DVec3::new(50.0, 40.0, 0.0)).unwrap().is_empty());
    crate::entities::dimension::PASS_INDEX_BUILDS.with(|count| assert_eq!(count.get(), 1));
}

#[test]
fn a_style_edit_reaches_the_next_preview_without_a_drawn_dimension() {
    let (mut app, i) = app();
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 0.0, 0.0))));
    let cursor = DVec3::new(50.0, 20.0, 0.0);
    let before = app.dimension_preview_wires(i, cursor).unwrap();
    let name = app.tabs[i].scene.document.header.current_dimstyle_name.clone();
    let style = app.tabs[i].scene.document.dim_styles.get_mut(&name).unwrap();
    style.dimexe *= 4.0;
    style.dimexe += 5.0;
    let after = app.dimension_preview_wires(i, cursor).unwrap();
    let top = |wires: &[crate::scene::WireModel]| {
        wires.iter().flat_map(|wire| wire.points.iter()).map(|p| p[1]).fold(f32::MIN, f32::max)
    };
    assert!(top(&after) > top(&before) + 4.0, "the longer extension reaches the preview");
}

// The preview draws the moved text live, but the commit still names the
// dimension's baked *D block, so the edit removes that block with it.
#[test]
fn dimtedit_removes_the_old_baked_block_on_commit() {
    let (mut app, i) = app();
    let handle = place_linear(&mut app, DVec3::ZERO, DVec3::X * 100.0, DVec3::Y * 10.0);
    let document = &mut app.tabs[i].scene.document;
    let mut record = codec::tables::BlockRecord::new("*D77");
    record.handle = document.allocate_handle();
    let owner = record.handle;
    document.block_records.add(record).unwrap();
    let mut line = Line::from_points(Vector3::ZERO, Vector3::new(5.0, 0.0, 0.0));
    line.common.owner_handle = owner;
    let member = document.add_entity(EntityType::Line(line)).unwrap();
    let Some(EntityType::Dimension(dimension)) = document.get_entity_mut(handle) else { panic!("dimension") };
    dimension.base_mut().block_name = "*D77".to_string();
    succeeds(&mut app, |a| a.dispatch_command("DIMTEDIT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(50.0, 10.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(40.0, 30.0, 0.0))));
    let document = &app.tabs[i].scene.document;
    assert!(document.block_records.get("*D77").is_none(), "the old *D block is removed");
    assert!(document.get_entity(member).is_none(), "with its members");
    let Some(EntityType::Dimension(dimension)) = document.get_entity(handle) else { panic!("dimension") };
    assert!(dimension.base().block_name.is_empty());
    assert!(dimension.base().text_user_positioned);
}
