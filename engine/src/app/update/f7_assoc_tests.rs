//! F7 Agent O: associative hatches and BOUNDARY reports. Every case drives the
//! real app owners (`update`, the command feed, the grip and move owners), not
//! re-implemented geometry. Hatch areas come from the area owner
//! (`entities::hatch::boundary_area`).

use crate::app::{Message, OpenCADStudio};
use crate::command::{EntityTransform, WorkingPlane};
use crate::scene::model::object::GripApply;
use crate::scene::pick::grip::GripEdit;
use crate::scene::ChangeKind;
use codec::entities::{Line, LwPolyline};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

const SQUARE: [(f64, f64); 4] = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
const HOLE: [(f64, f64); 4] = [(3.0, 3.0), (7.0, 3.0), (7.0, 7.0), (3.0, 7.0)];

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

fn closed_polyline(app: &mut OpenCADStudio, points: &[(f64, f64)]) -> Handle {
    let i = app.active_tab;
    let mut path =
        LwPolyline::from_points(points.iter().map(|&(x, y)| Vector2::new(x, y)).collect());
    path.is_closed = true;
    let mut entity = EntityType::LwPolyline(path);
    assert!(codec::entities::ensure_path_identity(&mut entity).is_some());
    let handle = app.tabs[i].scene.add_entity(entity);
    let identified = app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .expect("polyline exists")
        .clone();
    assert!(app.tabs[i].scene.update_entity(identified));
    handle
}

fn add_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(from.0, from.1, 0.0),
            Vector3::new(to.0, to.1, 0.0),
        )))
}

fn vertices(app: &OpenCADStudio, handle: Handle) -> Vec<(f64, f64)> {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::LwPolyline(path)) => path
            .vertices
            .iter()
            .map(|vertex| (vertex.location.x, vertex.location.y))
            .collect(),
        other => panic!("expected an LWPOLYLINE, found {other:?}"),
    }
}

/// Area of a simple polygon by the shoelace formula, independent of the app.
fn polygon_area(points: &[(f64, f64)]) -> f64 {
    let n = points.len();
    (0..n)
        .map(|k| {
            let (x0, y0) = points[k];
            let (x1, y1) = points[(k + 1) % n];
            x0 * y1 - x1 * y0
        })
        .sum::<f64>()
        .abs()
        / 2.0
}

fn ring(points: &[(f64, f64)]) -> Vec<[f64; 2]> {
    points.iter().map(|&(x, y)| [x, y]).collect()
}

/// An associative hatch built the way HATCH builds one: every ring's path
/// carries the source objects that bound it.
fn associative_hatch(app: &mut OpenCADStudio, rings: &[Vec<[f64; 2]>]) -> Handle {
    let i = app.active_tab;
    let scene = &mut app.tabs[i].scene;
    let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
    let depths = kernel::geom2d::ring_nesting_depths(rings);
    // `exact_hatch_paths` also records each ring's source handles.
    let paths = crate::scene::exact_hatch_paths(rings, &depths, &sources, 1.0e-6);
    let hatch = scene.add_entity(EntityType::Hatch(Default::default()));
    scene.replace_hatch_association(hatch, paths);
    hatch
}

fn hatch_area(app: &OpenCADStudio, hatch: Handle) -> f64 {
    match app.tabs[app.active_tab].scene.document.get_entity(hatch) {
        Some(EntityType::Hatch(hatch)) => crate::entities::hatch::boundary_area(hatch),
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

fn hatch_is_associative(app: &OpenCADStudio, hatch: Handle) -> bool {
    match app.tabs[app.active_tab].scene.document.get_entity(hatch) {
        Some(EntityType::Hatch(hatch)) => hatch.is_associative,
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1.0e-6,
        "{what}: area {actual} != {expected}"
    );
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

fn count_of(text: &str, needle: &str) -> usize {
    text.matches(needle).count()
}

/// A command-line entry typed and submitted, as the keyboard delivers it.
fn type_on_command_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.into()));
    let _ = app.update(Message::CommandSubmit);
}

#[test]
fn hole_hatch_keeps_subtracting_after_the_outline_is_stretched_and_the_hole_moved() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    let hole = closed_polyline(&mut app, &HOLE);
    let rings = [ring(&vertices(&app, outline)), ring(&vertices(&app, hole))];
    let hatch = associative_hatch(&mut app, &rings);
    assert_close(hatch_area(&app, hatch), 84.0, "square with a 3..7 hole");

    // Stretch the outline's right side to x = 20 with two grip edits.
    app.tabs[i]
        .scene
        .apply_grip(outline, 1, GripApply::Absolute(DVec3::new(20.0, 0.0, 0.0)));
    app.tabs[i]
        .scene
        .apply_grip(outline, 2, GripApply::Absolute(DVec3::new(20.0, 10.0, 0.0)));
    assert_eq!(
        vertices(&app, outline)[1],
        (20.0, 0.0),
        "grip moved the outline"
    );
    assert_close(
        hatch_area(&app, hatch),
        184.0,
        "outline stretched to 20 wide",
    );
    assert!(hatch_is_associative(&app, hatch));

    // Move the hole, still inside the outline.
    app.tabs[i].scene.transform_entities(
        &[hole],
        &EntityTransform::Translate(DVec3::new(2.0, 1.0, 0.0)),
    );
    assert_close(
        hatch_area(&app, hatch),
        184.0,
        "hole moved inside the outline",
    );

    // Move the whole outline; the hole still subtracts.
    app.tabs[i].scene.transform_entities(
        &[outline],
        &EntityTransform::Translate(DVec3::new(1.0, 1.0, 0.0)),
    );
    let expected = polygon_area(&vertices(&app, outline)) - polygon_area(&vertices(&app, hole));
    assert_close(hatch_area(&app, hatch), expected, "outline moved");
    assert_close(expected, 184.0, "expected net area");
}

#[test]
fn a_hole_added_to_the_outline_path_still_subtracts_through_stretch_and_move() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    let hole = closed_polyline(&mut app, &HOLE);
    let rings = [ring(&vertices(&app, outline)), ring(&vertices(&app, hole))];
    let hatch = associative_hatch(&mut app, &rings);

    // The outline's path lists the hole's object as well (HATCHEDIT "add
    // boundary objects", hole first), so its sources bound two faces. Handle
    // order is not meaningful: the outline must still be the outline.
    let mut paths = match app.tabs[i].scene.document.get_entity(hatch) {
        Some(EntityType::Hatch(hatch)) => hatch.paths.clone(),
        other => panic!("expected a HATCH, found {other:?}"),
    };
    paths[0].boundary_handles = vec![hole, outline];
    app.tabs[i].scene.replace_hatch_association(hatch, paths);
    assert_close(
        hatch_area(&app, hatch),
        84.0,
        "hole listed on the outline path",
    );

    app.tabs[i]
        .scene
        .apply_grip(outline, 1, GripApply::Absolute(DVec3::new(20.0, 0.0, 0.0)));
    app.tabs[i]
        .scene
        .apply_grip(outline, 2, GripApply::Absolute(DVec3::new(20.0, 10.0, 0.0)));
    assert_close(
        hatch_area(&app, hatch),
        184.0,
        "outline stretched to 20 wide",
    );

    app.tabs[i].scene.transform_entities(
        &[hole],
        &EntityTransform::Translate(DVec3::new(2.0, 1.0, 0.0)),
    );
    assert_close(
        hatch_area(&app, hatch),
        184.0,
        "hole moved inside the outline",
    );
}

#[test]
fn erasing_a_hatch_boundary_keeps_the_hatch_non_associative_and_reports_once() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    let rings = [ring(&vertices(&app, outline))];
    let hatch = associative_hatch(&mut app, &rings);
    assert!(hatch_is_associative(&app, hatch));

    app.tabs[i].scene.select_entities(&[outline]);
    type_on_command_line(&mut app, "ERASE");

    assert!(app.tabs[i].scene.document.get_entity(outline).is_none());
    assert!(
        app.tabs[i].scene.document.get_entity(hatch).is_some(),
        "the hatch is kept"
    );
    assert!(
        !hatch_is_associative(&app, hatch),
        "the hatch is no longer associative"
    );
    assert_close(
        hatch_area(&app, hatch),
        100.0,
        "the kept hatch keeps its shape",
    );
    assert_eq!(
        count_of(&messages(&app), "1 hatch lost its boundary association."),
        1,
        "{}",
        messages(&app)
    );
}

#[test]
fn an_outline_that_no_longer_closes_detaches_its_hatch_and_reports_it() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    let rings = [ring(&vertices(&app, outline))];
    let hatch = associative_hatch(&mut app, &rings);

    if let Some(EntityType::LwPolyline(path)) = app.tabs[i].scene.document.get_entity_mut(outline) {
        path.is_closed = false;
    }
    app.tabs[i]
        .scene
        .bump_entities(&[(outline, ChangeKind::Modified)]);
    let _ = app.update(Message::Noop);

    assert!(
        !hatch_is_associative(&app, hatch),
        "no matching face detaches the hatch"
    );
    let Some(EntityType::Hatch(hatch_entity)) = app.tabs[i].scene.document.get_entity(hatch) else {
        panic!("the hatch is kept");
    };
    assert!(hatch_entity
        .paths
        .iter()
        .all(|path| path.boundary_handles.is_empty()));
    assert_eq!(
        count_of(&messages(&app), "1 hatch lost its boundary association."),
        1,
        "{}",
        messages(&app)
    );
}

#[test]
fn a_point_without_a_closed_loop_is_reported_and_an_empty_enter_says_nothing_was_made() {
    let mut app = fresh_app();
    let i = app.active_tab;
    // Three sides of a square: no closed loop around (5, 5).
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (10.0, 0.0), (10.0, 10.0));
    add_line(&mut app, (10.0, 10.0), (0.0, 10.0));

    type_on_command_line(&mut app, "BOUNDARY");
    type_on_command_line(&mut app, "5,5");
    assert!(
        messages(&app).contains("BOUNDARY: no closed boundary found at this point."),
        "{}",
        messages(&app)
    );
    assert!(
        app.tabs[i].active_cmd.is_some(),
        "BOUNDARY keeps waiting for a point"
    );

    type_on_command_line(&mut app, "");
    assert!(
        messages(&app).contains("BOUNDARY: no boundary was created."),
        "{}",
        messages(&app)
    );
    assert!(app.tabs[i].active_cmd.is_none(), "the command ended");
}

#[test]
fn erasing_a_centerline_source_detaches_the_centerline_and_reports_it() {
    use codec::entities::{CenterLineAssociation, CenterLineSource, CenterLineSourceKind};

    let mut app = fresh_app();
    let i = app.active_tab;
    let first = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let second = add_line(&mut app, (0.0, 4.0), (10.0, 4.0));
    let source = |handle: Handle, y: f64| CenterLineSource {
        handle,
        kind: CenterLineSourceKind::Line,
        segment_index: 0,
        pick_point: Vector3::new(5.0, y, 0.0),
    };
    let association = CenterLineAssociation {
        first: source(first, 0.0),
        second: source(second, 4.0),
        plane_origin: Vector3::ZERO,
        plane_x: Vector3::UNIT_X,
        plane_y: Vector3::UNIT_Y,
        start_extension: 0.0,
        end_extension: 0.0,
        start_length_adjustment: 0.0,
        end_length_adjustment: 0.0,
        associated: true,
    };
    let mut centre = crate::scene::centerline::construct_line(
        (DVec3::new(0.0, 0.0, 0.0), DVec3::new(10.0, 0.0, 0.0)),
        (DVec3::new(0.0, 4.0, 0.0), DVec3::new(10.0, 4.0, 0.0)),
        &association,
    )
    .expect("a centre line between the two lines");
    association.write(&mut centre.common.extended_data);
    let centre_handle = app.tabs[i].scene.add_entity(EntityType::Line(centre));

    app.tabs[i].scene.select_entities(&[first]);
    type_on_command_line(&mut app, "ERASE");

    let Some(EntityType::Line(line)) = app.tabs[i].scene.document.get_entity(centre_handle) else {
        panic!("the centre line is kept");
    };
    let kept = CenterLineAssociation::read(&line.common.extended_data)
        .expect("the association stays readable");
    assert!(!kept.associated, "the centre line lost its association");
    assert_eq!(
        count_of(&messages(&app), "1 centerline lost its association."),
        1,
        "{}",
        messages(&app)
    );
}

fn screen_of(app: &OpenCADStudio, world: DVec3) -> iced::Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(
            world,
            iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
        )
        .expect("the point projects into the viewport");
    iced::Point::new(p.x, p.y)
}

/// The square as four separate LINE objects, so dragging one line's endpoint
/// away from its neighbour opens the boundary.
fn square_of_lines(app: &mut OpenCADStudio) -> [Handle; 4] {
    [
        add_line(app, (0.0, 0.0), (10.0, 0.0)),
        add_line(app, (10.0, 0.0), (10.0, 10.0)),
        add_line(app, (10.0, 10.0), (0.0, 10.0)),
        add_line(app, (0.0, 10.0), (0.0, 0.0)),
    ]
}

fn line_start(app: &OpenCADStudio, handle: Handle) -> (f64, f64) {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Line(line)) => (line.start.x, line.start.y),
        other => panic!("expected a LINE, found {other:?}"),
    }
}

/// Pointer positions go through f32 screen coordinates, so compare loosely.
fn assert_near_point(actual: (f64, f64), expected: (f64, f64), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1.0e-4 && (actual.1 - expected.1).abs() < 1.0e-4,
        "{what}: {actual:?} != {expected:?}"
    );
}

/// Start a grip drag of `line`'s start point. Only that line is selected, so
/// its start is the grip's only target and the neighbouring lines stay put.
fn start_endpoint_grip(app: &mut OpenCADStudio, line: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[line]);
    app.refresh_selected_grips();
    let (x, y) = line_start(app, line);
    app.tabs[i].active_grip = Some(GripEdit::single(line, 0, false, DVec3::new(x, y, 0.0)));
}

/// Move the dragged grip to `world` through the app's own pointer message.
fn drag_grip_to(app: &mut OpenCADStudio, world: DVec3) {
    let _ = app.update(Message::ViewportMove(screen_of(app, world)));
}

/// Every line edge of a hatch, as sorted text keys: the outline's geometry
/// regardless of the order its edges are listed in.
fn edge_keys(entity: &EntityType) -> Vec<String> {
    let EntityType::Hatch(hatch) = entity else {
        panic!("expected a HATCH, found {entity:?}");
    };
    let mut keys: Vec<String> = hatch
        .paths
        .iter()
        .flat_map(|path| path.edges.iter())
        .map(|edge| match edge {
            codec::entities::BoundaryEdge::Line(line) => format!(
                "{:.6},{:.6}>{:.6},{:.6}",
                line.start.x, line.start.y, line.end.x, line.end.y
            ),
            other => panic!("expected line edges, found {other:?}"),
        })
        .collect();
    keys.sort();
    keys
}

/// The boundary objects a hatch's paths are associated with, in handle order.
fn boundary_handles(entity: &EntityType) -> Vec<Handle> {
    let EntityType::Hatch(hatch) = entity else {
        panic!("expected a HATCH, found {entity:?}");
    };
    let mut handles: Vec<Handle> = hatch
        .paths
        .iter()
        .flat_map(|path| path.boundary_handles.iter().copied())
        .collect();
    handles.sort_by_key(|handle| handle.value());
    handles
}

/// The lowest x and y over every edge point of a hatch's paths.
fn hatch_min_corner(app: &OpenCADStudio, hatch: Handle) -> (f64, f64) {
    let Some(EntityType::Hatch(hatch)) = app.tabs[app.active_tab].scene.document.get_entity(hatch)
    else {
        panic!("expected a HATCH");
    };
    hatch
        .paths
        .iter()
        .flat_map(|path| path.edges.iter())
        .flat_map(|edge| match edge {
            codec::entities::BoundaryEdge::Line(line) => {
                vec![(line.start.x, line.start.y), (line.end.x, line.end.y)]
            }
            other => panic!("expected line edges, found {other:?}"),
        })
        .fold((f64::INFINITY, f64::INFINITY), |(x, y), (px, py)| {
            (x.min(px), y.min(py))
        })
}

#[test]
fn a_boundary_opened_mid_drag_and_closed_before_release_keeps_its_hatch_silently() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let lines = square_of_lines(&mut app);
    let rings = [ring(&SQUARE)];
    let hatch = associative_hatch(&mut app, &rings);

    start_endpoint_grip(&mut app, lines[1]);
    drag_grip_to(&mut app, DVec3::new(12.0, 0.0, 0.0));
    assert_near_point(
        line_start(&app, lines[1]),
        (12.0, 0.0),
        "the grip moved the line",
    );
    assert!(
        hatch_is_associative(&app, hatch),
        "a live step keeps the association while the boundary is open"
    );

    drag_grip_to(&mut app, DVec3::new(10.0, 0.0, 0.0));
    let _ = app.update(Message::ViewportLeftRelease);

    assert!(
        app.tabs[i].active_grip.is_none(),
        "the release ends the grip"
    );
    assert!(
        hatch_is_associative(&app, hatch),
        "the closed boundary is associated"
    );
    assert!(
        (hatch_area(&app, hatch) - 100.0).abs() < 1.0e-4,
        "closed again"
    );
    assert_eq!(
        count_of(&messages(&app), "lost its boundary association"),
        0,
        "{}",
        messages(&app)
    );
}

#[test]
fn escape_with_the_boundary_open_leaves_the_hatch_unchanged_and_reports_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let lines = square_of_lines(&mut app);
    let rings = [ring(&SQUARE)];
    let hatch = associative_hatch(&mut app, &rings);
    let original = app.tabs[i]
        .scene
        .document
        .get_entity(hatch)
        .cloned()
        .expect("the hatch");

    start_endpoint_grip(&mut app, lines[1]);
    drag_grip_to(&mut app, DVec3::new(12.0, 0.0, 0.0));
    assert!(hatch_is_associative(&app, hatch));
    let _ = app.update(Message::CommandEscape);

    assert!(app.tabs[i].active_grip.is_none(), "Escape ends the grip");
    assert_near_point(
        line_start(&app, lines[1]),
        (10.0, 0.0),
        "Escape restores the line",
    );
    assert_eq!(
        app.tabs[i].scene.document.get_entity(hatch).cloned(),
        Some(original),
        "the hatch is exactly as it was before the drag"
    );
    assert!(hatch_is_associative(&app, hatch));
    assert_eq!(
        count_of(&messages(&app), "lost its boundary association"),
        0,
        "{}",
        messages(&app)
    );
}

#[test]
fn committing_an_open_boundary_detaches_with_one_message_and_one_undo_restores_both() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let lines = square_of_lines(&mut app);
    let rings = [ring(&SQUARE)];
    let hatch = associative_hatch(&mut app, &rings);
    let original_hatch = app.tabs[i]
        .scene
        .document
        .get_entity(hatch)
        .cloned()
        .expect("the hatch");

    start_endpoint_grip(&mut app, lines[1]);
    drag_grip_to(&mut app, DVec3::new(12.0, 0.0, 0.0));
    let _ = app.update(Message::ViewportLeftRelease);

    assert!(
        !hatch_is_associative(&app, hatch),
        "the committed open boundary detaches"
    );
    assert_near_point(
        line_start(&app, lines[1]),
        (12.0, 0.0),
        "the commit keeps the line",
    );
    assert_eq!(
        count_of(&messages(&app), "1 hatch lost its boundary association."),
        1,
        "{}",
        messages(&app)
    );

    let _ = app.update(Message::Undo);

    assert_near_point(
        line_start(&app, lines[1]),
        (10.0, 0.0),
        "undo restores the line",
    );
    assert!(
        hatch_is_associative(&app, hatch),
        "undo restores the association"
    );
    let restored = app.tabs[i]
        .scene
        .document
        .get_entity(hatch)
        .cloned()
        .expect("the hatch");
    assert_eq!(
        boundary_handles(&restored),
        boundary_handles(&original_hatch),
        "undo restores the boundary objects"
    );
    assert_eq!(
        edge_keys(&restored),
        edge_keys(&original_hatch),
        "undo restores the outline (its edges may be listed in another order)"
    );
    assert_eq!(
        count_of(&messages(&app), "lost its boundary association"),
        1,
        "undo reports nothing more: {}",
        messages(&app)
    );

    // The restored association follows its boundary again.
    let before = hatch_min_corner(&app, hatch);
    app.tabs[i].scene.transform_entities(
        &lines,
        &EntityTransform::Translate(DVec3::new(1.0, 1.0, 0.0)),
    );
    let after = hatch_min_corner(&app, hatch);
    assert!(
        (after.0 - before.0 - 1.0).abs() < 1e-9 && (after.1 - before.1 - 1.0).abs() < 1e-9,
        "the restored hatch moves with its boundary: {before:?} -> {after:?}"
    );
}

#[test]
fn a_hatch_already_detached_is_not_reported_again_on_later_edits() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let lines = square_of_lines(&mut app);
    let rings = [ring(&SQUARE)];
    let hatch = associative_hatch(&mut app, &rings);

    start_endpoint_grip(&mut app, lines[1]);
    drag_grip_to(&mut app, DVec3::new(12.0, 0.0, 0.0));
    let _ = app.update(Message::ViewportLeftRelease);
    assert!(!hatch_is_associative(&app, hatch));

    // Edit the same line again, and another side of the detached hatch.
    app.tabs[i].scene.transform_entities(
        &[lines[1]],
        &EntityTransform::Translate(DVec3::new(0.0, 1.0, 0.0)),
    );
    app.tabs[i].scene.transform_entities(
        &[lines[2]],
        &EntityTransform::Translate(DVec3::new(0.0, 1.0, 0.0)),
    );
    let _ = app.update(Message::Noop);

    assert_eq!(
        count_of(&messages(&app), "lost its boundary association"),
        1,
        "the loss was reported once: {}",
        messages(&app)
    );
}

#[test]
fn erasing_the_circle_under_a_center_mark_detaches_the_mark_and_reports_it() {
    use codec::entities::{CenterMarkAssociation, CenterMarkSource, CenterMarkSourceKind};

    let mut app = fresh_app();
    let i = app.active_tab;
    let circle = app.tabs[i].scene.add_entity(EntityType::Circle(
        codec::entities::Circle::from_center_radius(Vector3::ZERO, 5.0),
    ));
    let mut mark = Line::from_points(Vector3::new(-0.5, 0.0, 0.0), Vector3::new(0.5, 0.0, 0.0));
    CenterMarkAssociation {
        source: CenterMarkSource {
            handle: circle,
            kind: CenterMarkSourceKind::Circle,
            segment_index: -1,
            pick_point: Vector3::new(5.0, 0.0, 0.0),
        },
        plane_origin: Vector3::ZERO,
        plane_x: Vector3::UNIT_X,
        plane_y: Vector3::UNIT_Y,
        center: Vector3::ZERO,
        radius: 5.0,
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
    .write(&mut mark.common.extended_data);
    let mark = app.tabs[i].scene.add_entity(EntityType::Line(mark));

    app.tabs[i].scene.select_entities(&[circle]);
    type_on_command_line(&mut app, "ERASE");

    let Some(EntityType::Line(line)) = app.tabs[i].scene.document.get_entity(mark) else {
        panic!("the center mark is kept");
    };
    let kept = CenterMarkAssociation::read(&line.common.extended_data)
        .expect("the association stays readable");
    assert!(!kept.associated, "the center mark lost its association");
    assert_eq!(
        count_of(&messages(&app), "1 center mark lost its association."),
        1,
        "{}",
        messages(&app)
    );
}

/// D2-002: one grip edit on a shared outline refreshes every hatch bounded by
/// it, and each hatch follows the moved outline. Unrelated lines make the
/// drawing's boundary source build cost real.
#[test]
fn a_grip_edit_refreshes_every_hatch_on_a_shared_outline() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    for k in 0..300 {
        let x = 100.0 + k as f64;
        add_line(&mut app, (x, 100.0), (x, 101.0));
    }
    let rings = [ring(&vertices(&app, outline))];
    let hatches: Vec<Handle> = (0..200)
        .map(|_| associative_hatch(&mut app, &rings))
        .collect();
    for &hatch in &hatches {
        assert_close(hatch_area(&app, hatch), 100.0, "square before the edit");
    }
    app.tabs[i]
        .scene
        .apply_grip(outline, 1, GripApply::Absolute(DVec3::new(20.0, 0.0, 0.0)));
    app.tabs[i]
        .scene
        .apply_grip(outline, 2, GripApply::Absolute(DVec3::new(20.0, 10.0, 0.0)));
    for &hatch in &hatches {
        assert!(hatch_is_associative(&app, hatch));
        assert_close(hatch_area(&app, hatch), 200.0, "every hatch follows the outline");
    }
}

/// The boundary paths of a hatch in the active tab.
fn hatch_paths(app: &OpenCADStudio, hatch: Handle) -> Vec<codec::entities::BoundaryPath> {
    match app.tabs[app.active_tab].scene.document.get_entity(hatch) {
        Some(EntityType::Hatch(hatch)) => hatch.paths.clone(),
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

/// D2-017: a hatch bounded by a closed polyline keeps the polyline bit only while
/// its path is one polyline edge. The outline is then replaced, on the same
/// handle, by a circle: the associative refresh traces the circle instead, and
/// the bit must clear together with the polyline edge it no longer has.
#[test]
fn a_refresh_that_traces_the_outline_as_a_circle_clears_the_polyline_bit() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let outline = closed_polyline(&mut app, &SQUARE);
    let rings = [ring(&vertices(&app, outline))];
    let hatch = associative_hatch(&mut app, &rings);
    let before = hatch_paths(&app, hatch);
    assert!(
        before[0].is_polyline(),
        "the traced square is one polyline edge"
    );
    assert!(
        before[0].flags.is_polyline(),
        "and carries the polyline bit"
    );

    // The source edit: the same handle now holds a circle inside the square.
    let mut circle = codec::entities::Circle::new();
    circle.center = Vector3::new(5.0, 5.0, 0.0);
    circle.radius = 5.0;
    let mut replacement = EntityType::Circle(circle);
    replacement.common_mut().handle = outline;
    assert!(app.tabs[i].scene.update_entity(replacement));
    let _ = app.tabs[i]
        .scene
        .refresh_associative_hatches(&[(outline, ChangeKind::Modified)]);

    let after = hatch_paths(&app, hatch);
    assert_eq!(after[0].edges.len(), 1, "the refresh traced one loop edge");
    assert!(
        !after[0]
            .edges
            .iter()
            .any(|edge| matches!(edge, codec::entities::BoundaryEdge::Polyline(_))),
        "the traced loop is no longer a polyline"
    );
    assert!(
        !after[0].is_polyline(),
        "the path is no longer one polyline edge"
    );
    assert!(
        !after[0].flags.is_polyline(),
        "the polyline bit clears with the edges it describes"
    );
}
