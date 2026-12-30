//! H1-A: HATCH boundary selection and island handling. Every case feeds the
//! command the tokens and picks one at a time, as the keyboard and the
//! selection window do, and reads the committed hatches back from the
//! document. Areas come from the boundary area owner.

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{succeeds};
use crate::command::StepInput;
use crate::entities::hatch::boundary_area;
use codec::entities::{Circle, Insert, Line, LwPolyline};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};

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

/// The four edges of an axis-aligned rectangle, as separate line objects.
fn add_rectangle(app: &mut OpenCADStudio, x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Handle> {
    let i = app.active_tab;
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    (0..4)
        .map(|index| {
            let (ax, ay) = corners[index];
            let (bx, by) = corners[(index + 1) % 4];
            app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
                Vector3::new(ax, ay, 0.0),
                Vector3::new(bx, by, 0.0),
            )))
        })
        .collect()
}

fn add_circle(app: &mut OpenCADStudio, centre: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(centre.0, centre.1, 0.0);
    circle.radius = radius;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

/// Every HATCH in the drawing, in document order.
fn hatches(app: &OpenCADStudio) -> Vec<codec::entities::Hatch> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect()
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1.0e-6,
        "{what}: area {actual} != {expected}"
    );
}

/// HATCH, `S` for select objects, the selected objects, optionally Advanced's
/// separate hatches (`A`, `H`, `Y`, Enter), then Enter to apply.
fn hatch_selected_objects(app: &mut OpenCADStudio, handles: Vec<Handle>, separate: bool) {
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("S"));
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
    if separate {
        succeeds(app, |a| a.feed_active_cmd("A"));
        succeeds(app, |a| a.feed_active_cmd("H"));
        succeeds(app, |a| a.feed_active_cmd("Y"));
        succeeds(app, |a| a.feed_command(StepInput::Enter));
    }
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

#[test]
fn select_objects_normal_hatches_the_ring_and_leaves_the_island_empty() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    handles.push(add_circle(&mut app, (10.0, 10.0), 4.0));

    hatch_selected_objects(&mut app, handles, false);

    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one ring hatch, nothing inside the circle");
    assert_eq!(committed[0].paths.len(), 2, "the rectangle with the circle as its hole");
    assert_close(
        boundary_area(&committed[0]),
        400.0 - 16.0 * std::f64::consts::PI,
        "normal ring",
    );
}

#[test]
fn select_objects_separate_keeps_the_ring_hole_and_adds_no_overlapping_disc() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    handles.push(add_circle(&mut app, (10.0, 10.0), 4.0));

    hatch_selected_objects(&mut app, handles, true);

    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "the ring is the only region, so one hatch");
    assert_eq!(committed[0].paths.len(), 2, "the ring keeps the circle as its hole");
    assert_close(
        boundary_area(&committed[0]),
        400.0 - 16.0 * std::f64::consts::PI,
        "separate ring",
    );
}

#[test]
fn select_objects_separate_gives_an_island_inside_the_circle_its_own_hatch() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    handles.push(add_circle(&mut app, (10.0, 10.0), 4.0));
    handles.extend(add_rectangle(&mut app, 8.0, 8.0, 12.0, 12.0));

    hatch_selected_objects(&mut app, handles, true);

    let mut areas: Vec<f64> = hatches(&app).iter().map(boundary_area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2, "the ring and the inner square: {areas:?}");
    assert_close(areas[0], 16.0, "inner square");
    assert_close(areas[1], 400.0 - 16.0 * std::f64::consts::PI, "ring with its hole");
}

#[test]
fn select_objects_separate_gives_each_disjoint_region_its_own_hatch() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 10.0, 10.0);
    handles.extend(add_rectangle(&mut app, 20.0, 0.0, 30.0, 10.0));

    hatch_selected_objects(&mut app, handles, true);

    let mut areas: Vec<f64> = hatches(&app).iter().map(boundary_area).collect();
    areas.sort_by(f64::total_cmp);
    assert_eq!(areas.len(), 2, "one hatch per disjoint region: {areas:?}");
    assert_close(areas[0], 100.0, "first rectangle");
    assert_close(areas[1], 100.0, "second rectangle");
}

/// Block TILE holds one closed 10 x 10 polyline. TILE is inserted at (100, 0),
/// so its boundary is the square from (100, 0) to (110, 10).
fn add_tile_insert(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let mut square = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
        Vector2::new(0.0, 10.0),
    ]);
    square.is_closed = true;
    app.tabs[i].scene.define_block_raw(
        "TILE",
        Vector3::new(0.0, 0.0, 0.0),
        vec![EntityType::LwPolyline(square)],
    );
    app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "TILE",
        Vector3::new(100.0, 0.0, 0.0),
    )))
}

/// Handles of the committed hatches, in document order.
fn hatch_handles(app: &OpenCADStudio) -> Vec<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Hatch(_)))
        .map(|entity| entity.common().handle)
        .collect()
}

/// The smallest x of a hatch's boundary paths.
fn hatch_min_x(app: &OpenCADStudio, hatch: Handle) -> f64 {
    hatch_entity(app, hatch)
        .paths
        .iter()
        .filter_map(|path| crate::scene::hatch_path_ring(path).expect("no chord limit"))
        .flatten()
        .map(|point| point[0])
        .fold(f64::INFINITY, f64::min)
}

#[test]
fn block_content_picked_by_internal_point_makes_its_region() {
    let mut app = fresh_app();
    add_tile_insert(&mut app);

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(105.0, 5.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    let hatches = hatch_handles(&app);
    assert_eq!(hatches.len(), 1, "the block's square is one region");
    assert_close(hatch_min_x(&app, hatches[0]), 100.0, "min x of the block region");
    assert_close(boundary_area(&hatch_entity(&app, hatches[0])), 100.0, "block region");
}

#[test]
fn block_content_selected_as_the_insert_makes_its_region() {
    let mut app = fresh_app();
    let insert = add_tile_insert(&mut app);

    hatch_selected_objects(&mut app, vec![insert], false);

    let hatches = hatch_handles(&app);
    assert_eq!(hatches.len(), 1, "the block's square is one region");
    assert_close(hatch_min_x(&app, hatches[0]), 100.0, "min x of the block region");
    assert_close(boundary_area(&hatch_entity(&app, hatches[0])), 100.0, "block region");
}

#[test]
fn moving_the_insert_moves_its_associative_block_hatch() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let insert = add_tile_insert(&mut app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(105.0, 5.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let hatch = hatch_handles(&app)[0];
    assert!(hatch_entity(&app, hatch).is_associative, "a block hatch is associative");

    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(insert, false);
    succeeds(&mut app, |a| a.run_command_line("MOVE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(0.0, 0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(50.0, 0.0, 0.0))));

    let moved = hatch_entity(&app, hatch);
    assert!(moved.is_associative, "the hatch keeps its association");
    assert_close(hatch_min_x(&app, hatch), 150.0, "the hatch followed the insert");
    assert_close(boundary_area(&moved), 100.0, "the moved block region");
}

fn hatch_entity(app: &OpenCADStudio, handle: Handle) -> codec::entities::Hatch {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Hatch(hatch)) => hatch.clone(),
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

#[test]
fn block_content_inside_a_nested_insert_makes_its_region() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_tile_insert(&mut app);
    app.tabs[i].scene.define_block_raw(
        "OUTER",
        Vector3::new(0.0, 0.0, 0.0),
        vec![EntityType::Insert(Insert::new("TILE", Vector3::new(0.0, 20.0, 0.0)))],
    );
    app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "OUTER",
        Vector3::new(0.0, 0.0, 0.0),
    )));

    // The TILE square inside OUTER sits at (0, 20) to (10, 30).
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(5.0, 25.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    let hatches = hatch_handles(&app);
    assert_eq!(hatches.len(), 1, "the nested square is one region");
    assert_close(boundary_area(&hatch_entity(&app, hatches[0])), 100.0, "nested region");
}

#[test]
fn a_block_that_contains_itself_adds_no_boundary_and_does_not_hang() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let mut square = LwPolyline::from_points(vec![
        Vector2::new(0.0, 0.0),
        Vector2::new(10.0, 0.0),
        Vector2::new(10.0, 10.0),
        Vector2::new(0.0, 10.0),
    ]);
    square.is_closed = true;
    app.tabs[i].scene.define_block_raw(
        "LOOP",
        Vector3::new(0.0, 0.0, 0.0),
        vec![
            EntityType::LwPolyline(square),
            EntityType::Insert(Insert::new("LOOP", Vector3::new(0.0, 0.0, 0.0))),
        ],
    );
    app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "LOOP",
        Vector3::new(0.0, 0.0, 0.0),
    )));

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(5.0, 5.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    let hatches = hatch_handles(&app);
    assert_eq!(hatches.len(), 1, "the square is still one region");
    assert_close(boundary_area(&hatch_entity(&app, hatches[0])), 100.0, "square region");
}

#[test]
fn xref_block_content_makes_its_region_like_block_content() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_tile_insert(&mut app);
    // An attached xref keeps its content in the block definition, marked as an xref.
    app.tabs[i]
        .scene
        .document
        .block_records
        .get_mut("TILE")
        .expect("TILE is defined")
        .flags
        .is_xref = true;

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(glam::DVec3::new(105.0, 5.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    let hatches = hatch_handles(&app);
    assert_eq!(hatches.len(), 1, "the xref's square is one region");
    assert_close(hatch_min_x(&app, hatches[0]), 100.0, "min x of the xref region");
    assert_close(boundary_area(&hatch_entity(&app, hatches[0])), 100.0, "xref region");
}
