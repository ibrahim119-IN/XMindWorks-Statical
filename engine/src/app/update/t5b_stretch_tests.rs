//! T5-B item 2: STRETCH by a crossing polygon (CP), with AutoCAD 2027's prompts.
//! Every case drives the app the way a user does: the typed keyword, typed
//! points and Enter go through the command feed, and the result is read from
//! the document.

use codec::entities::{Circle, Line};
use crate::app::test_outcome::{succeeds};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::app::OpenCADStudio;
use crate::command::StepInput;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn add_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let line = Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    );
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

fn add_circle(app: &mut OpenCADStudio, center: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(center.0, center.1, 0.0);
    circle.radius = radius;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

fn line_ends(app: &OpenCADStudio, handle: Handle) -> ((f64, f64), (f64, f64)) {
    let i = app.active_tab;
    match app.tabs[i].scene.document.get_entity(handle) {
        Some(EntityType::Line(line)) => {
            ((line.start.x, line.start.y), (line.end.x, line.end.y))
        }
        other => panic!("expected a line, got {other:?}"),
    }
}

fn circle_center(app: &OpenCADStudio, handle: Handle) -> (f64, f64) {
    let i = app.active_tab;
    match app.tabs[i].scene.document.get_entity(handle) {
        Some(EntityType::Circle(circle)) => (circle.center.x, circle.center.y),
        other => panic!("expected a circle, got {other:?}"),
    }
}

fn prompt(app: &OpenCADStudio) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

fn point(x: f64, y: f64) -> StepInput {
    StepInput::Point(DVec3::new(x, y, 0.0))
}

/// The polygon used by most cases: x from -1 to 5, y from -2 to 2.
fn pick_polygon(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Text("CP".to_string())));
    succeeds(app, |a| a.feed_command(point(-1.0, -2.0)));
    succeeds(app, |a| a.feed_command(point(5.0, -2.0)));
    succeeds(app, |a| a.feed_command(point(5.0, 2.0)));
    succeeds(app, |a| a.feed_command(point(-1.0, 2.0)));
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

#[test]
fn stretch_moves_middle_text_alignment_and_insert_attributes() {
    use codec::entities::{AttributeEntity, Insert, Text};
    use codec::entities::text::TextHorizontalAlignment;
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut text = Text::new();
    text.value = "middle".to_string();
    text.horizontal_alignment = TextHorizontalAlignment::Middle;
    text.insertion_point = Vector3::ZERO;
    text.alignment_point = Some(Vector3::new(2.0, 0.0, 0.0));
    let text = app.tabs[i].scene.add_entity(EntityType::Text(text));
    let mut insert = Insert::new("STRETCH-ATTRIB".to_string(), Vector3::ZERO);
    let mut attribute = AttributeEntity::simple("TAG", "value");
    attribute.insertion_point = Vector3::new(20.0, 0.0, 0.0);
    attribute.alignment_point = Vector3::new(21.0, 0.0, 0.0);
    insert.attributes.push(attribute);
    let insert = app.tabs[i].scene.add_entity(EntityType::Insert(insert));
    app.tabs[i].scene.select_entities(&[text, insert]);
    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    pick_polygon(&mut app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));
    let Some(EntityType::Text(text)) = app.tabs[i].scene.document.get_entity(text) else { panic!("TEXT"); };
    // The crossing window contains both text points and the INSERT anchor.
    assert_eq!(text.insertion_point, Vector3::new(3.0, 0.0, 0.0));
    assert_eq!(text.alignment_point, Some(Vector3::new(5.0, 0.0, 0.0)));
    let Some(EntityType::Insert(insert)) = app.tabs[i].scene.document.get_entity(insert) else { panic!("INSERT"); };
    // Attributes follow their INSERT even outside the crossing window: 20+3, 21+3.
    assert_eq!(insert.attributes[0].insertion_point, Vector3::new(23.0, 0.0, 0.0));
    assert_eq!(insert.attributes[0].alignment_point, Vector3::new(24.0, 0.0, 0.0));
}

#[test]
fn partly_crossed_mtext_moves_when_its_insertion_point_is_inside() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut text = codec::entities::MText::new();
    text.value = "MTEXT extends beyond the crossing window".to_string();
    text.rectangle_width = 20.0;
    text.insertion_point = Vector3::ZERO;
    let handle = app.tabs[i].scene.add_entity(EntityType::MText(text));
    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    pick_polygon(&mut app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));
    let Some(EntityType::MText(text)) = app.tabs[i].scene.document.get_entity(handle) else { panic!("MTEXT"); };
    // The insertion (0,0) is inside x=-1..5; the 20-unit box is only crossed.
    assert_eq!(text.insertion_point, Vector3::new(3.0, 0.0, 0.0));
}

#[test]
fn stretch_moves_fully_enclosed_hatch_and_mleader() {
    use codec::entities::{BoundaryEdge, BoundaryPath, Hatch, MultiLeader, PolylineEdge};
    use codec::types::Vector2;
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut hatch = Hatch::new();
    hatch.is_associative = false;
    let mut boundary = BoundaryPath::external();
    boundary.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(vec![Vector2::new(0.0, 0.0), Vector2::new(2.0, 0.0), Vector2::new(2.0, 1.0), Vector2::new(0.0, 1.0)], true)));
    hatch.paths.push(boundary);
    let hatch = app.tabs[i].scene.add_entity(EntityType::Hatch(hatch));
    let mleader = app.tabs[i].scene.add_entity(EntityType::MultiLeader(Box::new(MultiLeader::with_text("", Vector3::new(2.0, 1.0, 0.0), vec![Vector3::ZERO, Vector3::new(1.0, 1.0, 0.0)]))));
    let before_hatch = app.tabs[i].scene.document.get_entity(hatch).cloned().unwrap();
    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    succeeds(&mut app, |a| a.feed_command(point(-100.0, -100.0)));
    succeeds(&mut app, |a| a.feed_command(point(100.0, 100.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));
    let Some(EntityType::MultiLeader(leader)) = app.tabs[i].scene.document.get_entity(mleader) else { panic!("MLEADER"); };
    assert_eq!(leader.context.text_location, Vector3::new(5.0, 1.0, 0.0));
    let Some(EntityType::Hatch(moved)) = app.tabs[i].scene.document.get_entity(hatch) else { panic!("HATCH"); };
    let EntityType::Hatch(before) = before_hatch else { unreachable!() };
    let (BoundaryEdge::Polyline(moved), BoundaryEdge::Polyline(before)) = (&moved.paths[0].edges[0], &before.paths[0].edges[0]) else { panic!("polyline boundary"); };
    assert_eq!(moved.vertices[0].x, before.vertices[0].x + 3.0);
}

#[test]
fn stretch_by_crossing_polygon_moves_only_the_vertices_inside_it() {
    let mut app = fresh_app();
    let line = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let circle = add_circle(&mut app, (20.0, 0.0), 2.0);

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    assert!(
        prompt(&app).ends_with("Select objects:"),
        "STRETCH starts at the selection prompt, got {:?}",
        prompt(&app)
    );
    pick_polygon(&mut app);
    assert_eq!(
        prompt(&app),
        "Select objects:",
        "closing the polygon returns to the selection prompt"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(prompt(&app), "Specify base point or [Displacement]:");
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    assert_eq!(
        prompt(&app),
        "Specify second point or <use first point as displacement>:"
    );
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    // The start point lies inside the polygon and moves; the end point and the
    // circle lie outside and stay.
    assert_eq!(line_ends(&app, line), ((3.0, 0.0), (10.0, 0.0)));
    assert_eq!(circle_center(&app, circle), (20.0, 0.0));
}

#[test]
fn crossing_polygon_selects_a_line_it_crosses_but_moves_nothing_it_does_not_enclose() {
    let mut app = fresh_app();
    // Both ends are outside the polygon, which the line crosses in the middle.
    let line = add_line(&mut app, (-5.0, 0.0), (20.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    pick_polygon(&mut app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    assert_eq!(line_ends(&app, line), ((-5.0, 0.0), (20.0, 0.0)));
}

#[test]
fn polygon_undo_removes_the_last_vertex_before_closing() {
    let mut app = fresh_app();
    let line = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("CP".to_string())));
    assert_eq!(prompt(&app), "First polygon point or pick/drag cursor:");
    succeeds(&mut app, |a| a.feed_command(point(-100.0, -100.0)));
    succeeds(&mut app, |a| a.feed_command(point(100.0, -100.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("U".to_string())));
    assert_eq!(prompt(&app), "Specify endpoint of line or [Undo]:");
    // One vertex is left, which is not a polygon: Enter selects nothing.
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(line_ends(&app, line), ((0.0, 0.0), (10.0, 0.0)));
}

#[test]
fn typed_displacement_moves_the_selected_vertices_by_that_vector() {
    let mut app = fresh_app();
    let line = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    pick_polygon(&mut app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("D".to_string())));
    assert_eq!(prompt(&app), "Specify displacement:");
    succeeds(&mut app, |a| a.feed_command(point(2.0, 1.0)));

    assert_eq!(line_ends(&app, line), ((2.0, 1.0), (10.0, 0.0)));
}

#[test]
fn enter_at_the_second_point_uses_the_base_point_as_the_displacement() {
    let mut app = fresh_app();
    let line = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    pick_polygon(&mut app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(2.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert_eq!(line_ends(&app, line), ((2.0, 0.0), (10.0, 0.0)));
}

/// Two lines: `inside` lies wholly within the window (15,-5)-(35,5); `across`
/// starts outside it and ends at (20,0), inside.
fn window_fixture(app: &mut OpenCADStudio) -> (Handle, Handle) {
    let inside = add_line(app, (20.0, 0.0), (30.0, 0.0));
    let across = add_line(app, (0.0, 0.0), (20.0, 0.0));
    (inside, across)
}

#[test]
fn enclosing_window_w_moves_only_objects_wholly_inside_it() {
    let mut app = fresh_app();
    let (inside, across) = window_fixture(&mut app);

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("W".to_string())));
    assert_eq!(prompt(&app), "Specify first corner:");
    succeeds(&mut app, |a| a.feed_command(point(15.0, -5.0)));
    assert_eq!(prompt(&app), "Specify opposite corner:");
    succeeds(&mut app, |a| a.feed_command(point(35.0, 5.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(prompt(&app), "Specify base point or [Displacement]:");
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    // The wholly enclosed line moves as a whole; the line that only reaches into
    // the window is not selected by an enclosing window and stays.
    assert_eq!(line_ends(&app, inside), ((23.0, 0.0), (33.0, 0.0)));
    assert_eq!(line_ends(&app, across), ((0.0, 0.0), (20.0, 0.0)));
}

#[test]
fn typed_c_selects_what_crosses_the_window_and_moves_its_inside_end() {
    let mut app = fresh_app();
    let (inside, across) = window_fixture(&mut app);

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("C".to_string())));
    assert_eq!(prompt(&app), "Specify first corner:");
    succeeds(&mut app, |a| a.feed_command(point(15.0, -5.0)));
    succeeds(&mut app, |a| a.feed_command(point(35.0, 5.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    // Crossing takes the line that reaches into the window: only its end inside
    // the window moves. The enclosed line moves as a whole.
    assert_eq!(line_ends(&app, across), ((0.0, 0.0), (23.0, 0.0)));
    assert_eq!(line_ends(&app, inside), ((23.0, 0.0), (33.0, 0.0)));
}

/// KN1-049: with no keyword, a window drawn left to right encloses, so the line
/// wholly inside moves whole and the line that only reaches in does not move.
#[test]
fn a_window_drawn_left_to_right_encloses_without_a_keyword() {
    let mut app = fresh_app();
    let (inside, across) = window_fixture(&mut app);

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(point(15.0, -5.0)));
    succeeds(&mut app, |a| a.feed_command(point(35.0, 5.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    assert_eq!(line_ends(&app, inside), ((23.0, 0.0), (33.0, 0.0)));
    assert_eq!(line_ends(&app, across), ((0.0, 0.0), (20.0, 0.0)));
}

/// KN1-049: a window drawn right to left crosses, so the line it reaches into
/// stretches at its inside end and the wholly inside line moves whole.
#[test]
fn a_window_drawn_right_to_left_crosses_without_a_keyword() {
    let mut app = fresh_app();
    let (inside, across) = window_fixture(&mut app);

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(point(35.0, 5.0)));
    succeeds(&mut app, |a| a.feed_command(point(15.0, -5.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    assert_eq!(line_ends(&app, across), ((0.0, 0.0), (23.0, 0.0)));
    assert_eq!(line_ends(&app, inside), ((23.0, 0.0), (33.0, 0.0)));
}

/// KN1-049: an enclosing window reports an object on a locked layer that it wholly
/// contains, as a crossing window does, and moves the unlocked objects inside it.
#[test]
fn an_enclosed_window_reports_a_locked_object_it_contains() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut layer = codec::tables::Layer::new("LOCKED");
    layer.handle = app.tabs[i].scene.document.allocate_handle();
    layer.flags.locked = true;
    let _ = app.tabs[i].scene.document.layers.add(layer);
    let (inside, _across) = window_fixture(&mut app);
    let mut locked_line = Line::from_points(
        Vector3::new(20.0, 40.0, 0.0),
        Vector3::new(30.0, 40.0, 0.0),
    );
    locked_line.common.layer = "LOCKED".to_string();
    let locked = app.tabs[i].scene.add_entity(EntityType::Line(locked_line));

    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(point(15.0, -5.0)));
    succeeds(&mut app, |a| a.feed_command(point(35.0, 45.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
    succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));

    assert_eq!(line_ends(&app, inside), ((23.0, 0.0), (33.0, 0.0)));
    assert_eq!(line_ends(&app, locked), ((20.0, 40.0), (30.0, 40.0)));
    assert!(
        app.command_line.history_plain_text().contains("1 was on a locked layer."),
        "{}",
        app.command_line.history_plain_text()
    );
}
