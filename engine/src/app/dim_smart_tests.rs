//! DIM, the smart dimension command (T5-C1, round 2 to the AutoCAD 2027 GUI). Each
//! test feeds the command through the app's own path (dispatch, object picks,
//! hovers, points, text, selection and Enter) and reads back the committed dimension,
//! the prompt and the drawing.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::dim_association_tests::{dimension_handles, new_dimension};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Arc, Circle, Dimension, Line};
use codec::tables::Layer;
use codec::types::{Handle, Vector3};
use codec::EntityType;
use glam::DVec3;

const START_PROMPT: &str = "DIM  Select objects or specify first extension line origin or [Angular/Baseline/Continue/Ordinate/aliGn/Distribute/Layer/Undo]:";
const LINE_HOVER: &str = "Select line to specify extension lines origin:";
const CIRCLE_HOVER: &str = "Select circle to specify diameter or [Radius/Jogged/Angular]:";
const LINE_PLACEMENT: &str =
    "DIM  Specify dimension line location or second line for angle [Mtext/Text/text aNgle/Undo]:";
const CIRCLE_PLACEMENT: &str =
    "DIM  Specify diameter dimension location or [Radius/Mtext/Text/text aNgle/Undo]:";

fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

fn add_line(app: &mut OpenCADStudio, from: Vector3, to: Vector3) -> Handle {
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Line(Line::from_points(from, to)))
}

fn add_arc(app: &mut OpenCADStudio, centre: Vector3, radius: f64, start: f64, end: f64) -> Handle {
    let mut arc = Arc::new();
    arc.center = centre;
    arc.radius = radius;
    arc.start_angle = start;
    arc.end_angle = end;
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Arc(arc))
}

fn add_circle(app: &mut OpenCADStudio, centre: Vector3, radius: f64) -> Handle {
    let mut circle = Circle::new();
    circle.center = centre;
    circle.radius = radius;
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Circle(circle))
}

fn v(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

fn p(x: f64, y: f64) -> DVec3 {
    DVec3::new(x, y, 0.0)
}

fn prompt(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|cmd| cmd.prompt())
}

fn active(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
}

fn dimension(app: &OpenCADStudio, handle: Handle) -> Dimension {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Dimension(dimension)) => dimension.clone(),
        other => panic!("dimension expected, found {other:?}"),
    }
}

fn entity(app: &OpenCADStudio, handle: Handle) -> EntityType {
    app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .cloned()
        .expect("entity")
}

/// The command line's last error, empty when none.
fn error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

/// Hover `handle` at the start prompt, as the viewport does on a mouse move.
fn hover(app: &mut OpenCADStudio, handle: Handle, at: DVec3) {
    let i = app.active_tab;
    let object = entity(app, handle);
    let cmd = app.tabs[i].active_cmd.as_mut().expect("DIM is active");
    assert!(cmd.wants_hover_entity(handle));
    cmd.inject_borrowed_hover_entity(handle, &object, at);
    let _ = cmd.on_hover_entity(handle, at);
}

#[test]
fn the_prompt_is_the_gui_start_prompt() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    assert_eq!(prompt(&app).as_deref(), Some(START_PROMPT));
    assert!(active(&app));
}

#[test]
fn hovering_a_line_shows_its_prompt_and_an_aligned_preview() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, line, p(100.0, 50.0));
    assert_eq!(prompt(&app).as_deref(), Some(LINE_HOVER));
    let cmd = app.tabs[i].active_cmd.as_ref().expect("DIM");
    let preview = cmd
        .dimension_preview(p(100.0, 150.0))
        .expect("an aligned preview follows the cursor");
    assert!(!preview.is_empty());
}

#[test]
fn hovering_a_line_at_its_middle_previews_the_dimension_clear_of_the_line() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(100.0, 0.0));
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    // The cursor is on the line's middle, as it is when the pickbox covers the line.
    hover(&mut app, line, p(50.0, 0.0));
    assert_eq!(prompt(&app).as_deref(), Some(LINE_HOVER));
    let cmd = app.tabs[i].active_cmd.as_ref().expect("DIM");
    let previews = cmd
        .dimension_preview(p(50.0, 0.0))
        .expect("an aligned preview at the hovered middle");
    let [preview] = previews.as_slice() else {
        panic!("one aligned preview, got {}", previews.len());
    };
    let EntityType::Dimension(Dimension::Aligned(aligned)) = &preview.entity else {
        panic!("an aligned dimension preview");
    };
    assert!(
        aligned.definition_point.y > 1.0,
        "the dimension line must sit clear of the line, not over it (placed at y {})",
        aligned.definition_point.y
    );
}

#[test]
fn picking_a_line_asks_for_placement_and_a_second_line_is_angular() {
    let mut app = fresh();
    let a = add_line(&mut app, v(0.0, 0.0), v(300.0, 0.0));
    let b = add_line(&mut app, v(0.0, 0.0), v(100.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, a, p(150.0, 0.0));
    succeeds(&mut app, |s| s.feed_command(StepInput::EntityPick(a, p(150.0, 0.0))));
    assert_eq!(prompt(&app).as_deref(), Some(LINE_PLACEMENT));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(b, p(50.0, 50.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(60.0, 20.0))));
    let angular = new_dimension(&app, &before);
    assert!(matches!(dimension(&app, angular), Dimension::Angular2Ln(_)));
    assert_eq!(
        prompt(&app).as_deref(),
        Some(START_PROMPT),
        "DIM repeats until Enter"
    );
}

#[test]
fn a_line_placed_by_the_cursor_is_an_aligned_dimension_of_its_length() {
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(line, p(100.0, 50.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 150.0))));
    let aligned = new_dimension(&app, &before);
    match dimension(&app, aligned) {
        Dimension::Aligned(aligned) => {
            assert!((aligned.base.actual_measurement - 223.606797749979).abs() < 1e-6)
        }
        other => panic!("aligned expected, found {other:?}"),
    }
    assert_eq!(prompt(&app).as_deref(), Some(START_PROMPT));
}

#[test]
fn hovering_a_circle_prompts_the_diameter_choices_and_picking_it_asks_for_location() {
    let mut app = fresh();
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, circle, p(50.0, 0.0));
    assert_eq!(prompt(&app).as_deref(), Some(CIRCLE_HOVER));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, p(50.0, 0.0))));
    assert_eq!(prompt(&app).as_deref(), Some(CIRCLE_PLACEMENT));
}

#[test]
fn a_circle_picked_then_placed_is_a_diameter() {
    let mut app = fresh();
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, p(50.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(80.0, 80.0))));
    let diameter = new_dimension(&app, &before);
    assert!(matches!(dimension(&app, diameter), Dimension::Diameter(_)));
}

#[test]
fn r_on_a_hovered_circle_makes_a_radius() {
    let mut app = fresh();
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, circle, p(50.0, 0.0));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(80.0, 80.0))));
    let radius = new_dimension(&app, &before);
    assert!(matches!(dimension(&app, radius), Dimension::Radius(_)));
}

#[test]
fn r_after_the_circle_pick_switches_to_a_radius() {
    let mut app = fresh();
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(circle, p(50.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(80.0, 80.0))));
    let radius = new_dimension(&app, &before);
    assert!(matches!(dimension(&app, radius), Dimension::Radius(_)));
}

#[test]
fn an_arc_picked_is_a_radius() {
    let mut app = fresh();
    let arc = add_arc(&mut app, v(400.0, 100.0), 50.0, 0.0, std::f64::consts::PI);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(arc, p(400.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(470.0, 170.0))));
    let radius = new_dimension(&app, &before);
    assert!(matches!(dimension(&app, radius), Dimension::Radius(_)));
}

#[test]
fn typed_extension_origins_make_a_linear_dimension() {
    let mut app = fresh();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 50.0))));
    let linear = new_dimension(&app, &before);
    match dimension(&app, linear) {
        Dimension::Linear(linear) => assert!((linear.measurement() - 200.0).abs() < 1e-9),
        other => panic!("linear expected, found {other:?}"),
    }
}

#[test]
fn dim_repeats_until_enter_and_enter_ends_it() {
    let mut app = fresh();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    for location in [p(100.0, 50.0), p(100.0, 80.0)] {
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(location)));
    }
    assert_eq!(dimension_handles(&app).len(), before.len() + 2);
    assert!(active(&app), "DIM is still waiting after two dimensions");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!active(&app));
}

#[test]
fn escape_ends_dim() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
    assert!(!active(&app));
}

#[test]
fn the_angular_option_starts_the_angular_command() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("A".to_string())));
    assert!(
        prompt(&app).is_some_and(|p| p.contains("Select arc, circle, line")),
        "{:?}",
        prompt(&app)
    );
}

#[test]
fn an_unknown_option_is_refused_and_the_prompt_stays() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    refused(&mut app, "Invalid option keyword.", |a| a.feed_command(StepInput::Text("X".to_string())));
    assert_eq!(error(&app), "Invalid option keyword.");
    assert_eq!(prompt(&app).as_deref(), Some(START_PROMPT));
}

#[test]
fn undo_removes_the_last_dimension_made_in_dim_and_dim_keeps_running() {
    let mut app = fresh();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 50.0))));
    assert_eq!(dimension_handles(&app).len(), before.len() + 1);
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("U".to_string())));
    assert_eq!(
        dimension_handles(&app).len(),
        before.len(),
        "the dimension is undone"
    );
    assert!(active(&app), "DIM keeps running after Undo");
    assert_eq!(prompt(&app).as_deref(), Some(START_PROMPT));
}

#[test]
fn undo_with_no_dimension_made_in_dim_reports_nothing_to_undo() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    refused(&mut app, "Nothing to undo.", |a| a.feed_command(StepInput::Text("U".to_string())));
    assert_eq!(error(&app), "Nothing to undo.");
    assert!(active(&app));
}

#[test]
fn layer_option_puts_new_dimensions_on_the_named_layer_and_dot_restores_the_current_layer() {
    let mut app = fresh();
    let i = app.active_tab;
    let mut layer = Layer::new("Dims");
    layer.handle = app.tabs[i].scene.document.allocate_handle();
    let _ = app.tabs[i].scene.document.layers.add(layer);

    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("L".to_string())));
    assert!(prompt(&app).is_some_and(|p| p.contains("Enter default layer for new dimensions")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("Dims".to_string())));
    assert_eq!(app.tabs[i].scene.document.header.dim_layer, "Dims");
    assert_eq!(prompt(&app).as_deref(), Some(START_PROMPT));

    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 50.0))));
    let dimension = new_dimension(&app, &before);
    assert_eq!(entity(&app, dimension).as_entity().layer(), "Dims");

    succeeds(&mut app, |a| a.feed_command(StepInput::Text("L".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text(".".to_string())));
    assert_eq!(app.tabs[i].scene.document.header.dim_layer, "");
}

#[test]
fn layer_option_refuses_a_layer_that_does_not_exist() {
    let mut app = fresh();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("L".to_string())));
    refused(&mut app, "no layer named \"NoSuchLayer\".", |a| a.feed_command(StepInput::Text("NoSuchLayer".to_string())));
    assert!(error(&app).contains("no layer named \"NoSuchLayer\"."), "{}", error(&app));
    assert_eq!(app.tabs[i].scene.document.header.dim_layer, "");
}

#[test]
fn align_puts_the_selected_dimensions_on_the_base_dimension_line() {
    let mut app = fresh();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    // Two aligned dimensions of the same points, their lines offset from each other.
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 100.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 150.0))));
    let base = new_dimension(&app, &before);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 100.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(50.0, 40.0))));
    let other = new_dimension(&app, &before);

    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("G".to_string())));
    assert!(prompt(&app).is_some_and(|p| p.contains("Select base dimension to align to")));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, p(100.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![other])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(active(&app), "DIM keeps running after aliGn");

    let (Dimension::Aligned(base_dim), Dimension::Aligned(other_dim)) =
        (dimension(&app, base), dimension(&app, other))
    else {
        panic!("aligned dimensions expected");
    };
    let vector = |v: Vector3| DVec3::new(v.x, v.y, v.z);
    let along = (vector(base_dim.second_point) - vector(base_dim.first_point)).normalize();
    let offset = vector(other_dim.definition_point) - vector(base_dim.definition_point);
    let across = offset.x * along.y - offset.y * along.x;
    assert!(
        across.abs() < 1e-6,
        "the aligned dimension line lies on the base line: {across}"
    );
    let _ = i;
}

#[test]
fn distribute_offset_spaces_the_selected_dimensions_from_the_base() {
    let mut app = fresh();
    let i = app.active_tab;
    let mut handles = Vec::new();
    for location in [p(100.0, 150.0), p(100.0, 200.0), p(100.0, 250.0)] {
        let before = dimension_handles(&app);
        succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(location)));
        handles.push(new_dimension(&app, &before));
    }
    let (base, others) = (handles[0], handles[1..].to_vec());

    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("D".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, p(100.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(others.clone())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(prompt(&app).is_some_and(|p| p.contains("Enter distribution option [Equal/Offset]")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("O".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("10".to_string())));
    assert!(active(&app));

    let Dimension::Aligned(base_dim) = dimension(&app, base) else {
        panic!("aligned expected");
    };
    let normal = DVec3::new(0.0, 1.0, 0.0);
    let vector = |v: Vector3| DVec3::new(v.x, v.y, v.z);
    let base_point = vector(base_dim.definition_point);
    let signed = |handle: Handle| match dimension(&app, handle) {
        Dimension::Aligned(d) => (vector(d.definition_point) - base_point).dot(normal),
        _ => panic!("aligned expected"),
    };
    assert!(
        (signed(others[0]) - 10.0).abs() < 1e-6,
        "{}",
        signed(others[0])
    );
    assert!(
        (signed(others[1]) - 20.0).abs() < 1e-6,
        "{}",
        signed(others[1])
    );
    let _ = i;
}

/// The option chips the active DIM command shows, by label.
fn chips(app: &OpenCADStudio) -> Vec<String> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|cmd| {
            cmd.options()
                .into_iter()
                .map(|option| option.label)
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn the_chips_follow_the_hover_prompt() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    assert_eq!(
        chips(&app),
        [
            "Angular",
            "Baseline",
            "Continue",
            "Ordinate",
            "aliGn",
            "Distribute",
            "Layer",
            "Undo"
        ]
    );
    hover(&mut app, circle, p(50.0, 0.0));
    assert_eq!(chips(&app), ["Radius", "Jogged", "Angular"]);
    hover(&mut app, line, p(100.0, 50.0));
    assert!(chips(&app).is_empty(), "a hovered line offers no options");
    assert_eq!(prompt(&app).as_deref(), Some(LINE_HOVER));
    assert!(app.tabs[i].active_cmd.is_some());
}

#[test]
fn typed_keywords_follow_the_hover_prompt() {
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let circle = add_circle(&mut app, v(0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, line, p(100.0, 50.0));
    refused(&mut app, "Invalid option keyword.", |a| a.feed_command(StepInput::Text("A".to_string())));
    assert_eq!(
        error(&app),
        "Invalid option keyword.",
        "no keyword works over a line"
    );
    assert_eq!(prompt(&app).as_deref(), Some(LINE_HOVER));

    hover(&mut app, circle, p(50.0, 0.0));
    refused(&mut app, "Invalid option keyword.", |a| a.feed_command(StepInput::Text("B".to_string())));
    assert_eq!(
        error(&app),
        "Invalid option keyword.",
        "B is not a circle option"
    );
    assert_eq!(prompt(&app).as_deref(), Some(CIRCLE_HOVER));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("J".to_string())));
    assert!(
        !prompt(&app).unwrap_or_default().contains("Select objects"),
        "J switches the hovered circle to a jogged radius: {:?}",
        prompt(&app)
    );
}

#[test]
fn smart_dim_dimensions_a_rectangle_edge_and_keeps_typed_text() {
    let mut app = fresh();
    let mut rectangle = codec::entities::LwPolyline::new();
    for (x, y) in [(0.0, 0.0), (200.0, 0.0), (200.0, 100.0), (0.0, 100.0)] {
        rectangle.add_vertex(codec::entities::LwVertex::from_coords(x, y));
    }
    rectangle.is_closed = true;
    let handle = app.tabs[app.active_tab].scene.add_entity(EntityType::LwPolyline(rectangle));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, handle, p(100.0, 0.0));
    assert!(app.dimension_preview_entities(app.active_tab, p(100.0, -20.0)).is_some_and(|p| !p.is_empty()));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, p(100.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("T".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("Rectangle edge".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, -20.0))));
    let dim = dimension(&app, new_dimension(&app, &before));
    assert!(matches!(dim, Dimension::Linear(_) | Dimension::Aligned(_)));
    // The bottom edge's length is 200 - 0 = 200.
    assert!((dim.measurement() - 200.0).abs() < 1e-9);
    assert_eq!(dim.base().text_override(), Some("Rectangle edge"));
}

#[test]
fn smart_dim_previews_and_dimensions_a_polyline_arc_segment() {
    let mut app = fresh();
    let mut polyline = codec::entities::LwPolyline::new();
    // Bulge 1 = tan(180°/4); the chord (-50,0)..(50,0) has radius 50.
    polyline.add_point_with_bulge(codec::types::Vector2::new(-50.0, 0.0), 1.0);
    polyline.add_vertex(codec::entities::LwVertex::from_coords(50.0, 0.0));
    let handle = app.tabs[app.active_tab].scene.add_entity(EntityType::LwPolyline(polyline));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIM"));
    hover(&mut app, handle, p(0.0, -50.0));
    let preview = app.dimension_preview_entities(app.active_tab, p(70.0, -70.0)).expect("radius preview");
    assert!(matches!(&preview[0], EntityType::Dimension(Dimension::Radius(_))));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(handle, p(0.0, -50.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(70.0, -70.0))));
    let dim = dimension(&app, new_dimension(&app, &before));
    assert!(matches!(dim, Dimension::Radius(_)));
    assert!((dim.measurement() - 50.0).abs() < 1e-9);
}

#[test]
fn angular_arc_measures_its_270_degree_sweep_and_round_trips() {
    let mut app = fresh();
    let arc = add_arc(&mut app, v(0.0, 0.0), 50.0, 0.0, 3.0 * std::f64::consts::FRAC_PI_2);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(arc, p(-50.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(70.0, -70.0))));
    let handle = new_dimension(&app, &before);
    assert!((dimension(&app, handle).measurement() - 270.0).abs() < 1e-9);
    for extension in ["dxf", "dwg"] {
        let document = &app.tabs[app.active_tab].scene.document;
        let bytes = crate::io::save_to_bytes(document, extension, document.version).expect("save");
        let reread = crate::io::load_bytes(&format!("angular.{extension}"), bytes).expect("load");
        let dim = reread.entities().find_map(|entity| match entity {
            EntityType::Dimension(dim) => Some(dim),
            _ => None,
        }).expect("angular dimension");
        assert!((dim.measurement() - 270.0).abs() < 1e-9, "{extension}");
    }
}

#[test]
fn angular_three_point_arc_location_selects_the_reflex_sector() {
    let mut app = fresh();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    for point in [p(0.0, 0.0), p(100.0, 0.0), p(0.0, 100.0), p(-70.0, -70.0)] {
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(point)));
    }
    // The +X and +Y rays enclose 90°; (-70,-70) selects 360° - 90° = 270°.
    assert!((dimension(&app, new_dimension(&app, &before)).measurement() - 270.0).abs() < 1e-9);
}

fn make_grip_dimension(app: &mut OpenCADStudio) -> Handle {
    let before = dimension_handles(app);
    succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
    for point in [p(0.0, 0.0), p(100.0, 0.0), p(50.0, 20.0)] {
        succeeds(app, |a| a.feed_command(StepInput::Point(point)));
    }
    new_dimension(app, &before)
}

fn pick_dimension_grip_menu(app: &mut OpenCADStudio, handle: Handle, grip_id: usize, label: &str) {
    use crate::entities::traits::Grippable;
    let items = dimension(app, handle).grip_menu(grip_id);
    let index = items.iter().position(|item| item.label == label).expect("menu item");
    app.tabs[app.active_tab].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.grip_popup = Some(super::GripPopup {
        handle, grip_id, anchor: iced::Point::ORIGIN, items, selected: 0, pinned: false,
    });
    succeeds(app, |a| a.update(super::Message::GripMenuPick(index)));
}

#[test]
fn extension_grips_offer_continue_baseline_and_flip_one_arrow_through_dwg_and_dxf() {
    use crate::entities::traits::Grippable;
    let mut app = fresh();
    let handle = make_grip_dimension(&mut app);
    for grip in [0, 1] {
        let labels: Vec<_> = dimension(&app, handle).grip_menu(grip).into_iter().map(|item| item.label).collect();
        assert_eq!(labels, ["Stretch", "Continue Dimension", "Baseline Dimension", "Flip Arrow"]);
    }
    let labels: Vec<_> = dimension(&app, handle).grip_menu(2).into_iter().map(|item| item.label).collect();
    assert_eq!(labels, ["Stretch", "Reverse Arrows"]);
    pick_dimension_grip_menu(&mut app, handle, 1, "Flip Arrow");
    let dim = dimension(&app, handle);
    assert!(!dim.base().flip_arrow1);
    assert!(dim.base().flip_arrow2);
    let doc = &app.tabs[app.active_tab].scene.document;
    let bytes = crate::io::save_to_bytes(doc, "dwg", doc.version).expect("save");
    let reread = crate::io::load_bytes("flip.dwg", bytes).expect("load");
    let Some(EntityType::Dimension(dim)) = reread.get_entity(handle) else { panic!("dimension") };
    assert!(!dim.base().flip_arrow1);
    assert!(dim.base().flip_arrow2);
    let original = dimension(&app, handle);
    let bytes = crate::io::save_to_bytes(doc, "dxf", doc.version).expect("save DXF");
    let reread = crate::io::load_bytes("flip.dxf", bytes).expect("load DXF");
    let Some(EntityType::Dimension(reread)) = reread.get_entity(handle) else { panic!("dimension") };
    // DXF 74/75 carry the flips, as AutoCAD writes them.
    assert!(!reread.base().flip_arrow1);
    assert!(reread.base().flip_arrow2);
    let (Dimension::Linear(original), Dimension::Linear(reread)) = (original, reread) else { panic!("linear") };
    assert_eq!(
        (reread.first_point, reread.second_point, reread.definition_point, reread.rotation,
            reread.ext_line_rotation, reread.base.text_override(), reread.measurement(), &reread.base.style_name),
        (original.first_point, original.second_point, original.definition_point, original.rotation,
            original.ext_line_rotation, original.base.text_override(), original.measurement(), &original.base.style_name),
    );
}

#[test]
fn continue_from_an_extension_grip_chains_from_that_dimension_and_end() {
    let mut app = fresh();
    let handle = make_grip_dimension(&mut app);
    let before = dimension_handles(&app);
    pick_dimension_grip_menu(&mut app, handle, 1, "Continue Dimension");
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(250.0, 0.0))));
    let Dimension::Linear(dim) = dimension(&app, new_dimension(&app, &before)) else { panic!("linear") };
    // The base ends at x=100; continuing to x=250 starts at 100 and ends at 250.
    assert_eq!(dim.first_point, v(100.0, 0.0));
    assert_eq!(dim.second_point, v(250.0, 0.0));
}

#[test]
fn rotated_dimension_typed_angle_uses_angbase_and_clockwise_angdir() {
    let mut app = fresh();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.angle_base = std::f64::consts::FRAC_PI_2;
    app.tabs[i].scene.document.header.angle_direction = 1;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    for point in [p(0.0, 0.0), p(100.0, 0.0)] {
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(point)));
    }
    for value in ["R", "30"] {
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(value.into())));
    }
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(50.0, 80.0))));
    let Dimension::Linear(dim) = dimension(&app, new_dimension(&app, &before)) else { panic!("linear") };
    // ANGBASE 90° - clockwise written 30° = world 60°; 100*cos(60°) = 50.
    assert!((dim.rotation - 60.0_f64.to_radians()).abs() < 1e-9);
    assert!((dim.measurement() - 50.0).abs() < 1e-9);
}

// The obliquing angle is the extension lines' direction (AutoCAD 2027:
// DIMEDIT Oblique 30 on a horizontal dimension draws them at 30°, and at
// 120° with ANGBASE 90); one along the dimension line changes nothing.
#[test]
fn dimedit_oblique_sets_the_extension_line_direction() {
    let mut app = fresh();
    let handle = make_grip_dimension(&mut app);
    let oblique = |app: &mut OpenCADStudio, angle: &str| {
        succeeds(app, |a| a.dispatch_command("DIMEDIT"));
        succeeds(app, |a| a.feed_command(StepInput::Text("O".into())));
        succeeds(app, |a| a.feed_command(StepInput::Text(angle.into())));
        let _ = app.feed_command(StepInput::SelectionComplete(vec![handle]));
        if app.tabs[app.active_tab].active_cmd.is_some() {
            let _ = app.feed_command(StepInput::Enter);
        }
    };
    // Stored from the perpendicular: a 30° direction is -60°, 150° is +60°.
    for (angle, stored) in [("30", -60.0_f64), ("150", 60.0), ("90", 0.0)] {
        oblique(&mut app, angle);
        let Dimension::Linear(dim) = dimension(&app, handle) else { panic!("linear") };
        assert!(
            (dim.ext_line_rotation - stored.to_radians()).abs() < 1e-9,
            "{angle}: {}",
            dim.ext_line_rotation.to_degrees()
        );
    }
    let i = app.active_tab;
    app.tabs[i].scene.document.header.angle_base = std::f64::consts::FRAC_PI_2;
    oblique(&mut app, "30");
    let Dimension::Linear(dim) = dimension(&app, handle) else { panic!("linear") };
    assert!((dim.ext_line_rotation - 30.0_f64.to_radians()).abs() < 1e-9);
    app.tabs[i].scene.document.header.angle_base = 0.0;
    oblique(&mut app, "180");
    let Dimension::Linear(dim) = dimension(&app, handle) else { panic!("linear") };
    assert!(
        (dim.ext_line_rotation - 30.0_f64.to_radians()).abs() < 1e-9,
        "a direction along the line changes nothing"
    );
    assert!(app.command_line.history_plain_text().contains("their extension lines would run along the dimension line"));
    // Enter takes the obliquing off: extension lines perpendicular again.
    succeeds(&mut app, |a| a.dispatch_command("DIMEDIT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("O".into())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let _ = app.feed_command(StepInput::SelectionComplete(vec![handle]));
    if app.tabs[app.active_tab].active_cmd.is_some() {
        let _ = app.feed_command(StepInput::Enter);
    }
    let Dimension::Linear(dim) = dimension(&app, handle) else { panic!("linear") };
    assert_eq!(dim.ext_line_rotation, 0.0, "Enter is none");
}
