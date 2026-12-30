//! WALL through the app's own paths: the command line, the pointer, the Properties
//! panel, MOVE and the document (S1). The outline geometry itself is tested in
//! `modules::structure::wall`.

use codec::entities::hatch::{BoundaryEdge, BoundaryPathFlags};
use codec::entities::{Hatch, LwPolyline};
use codec::{DxfVersion, EntityType, Handle};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::structural::{BeamKind, ColumnState, PieceKind, StructKind, StructRecord};

const VP: (f32, f32) = (800.0, 600.0);

/// A new drawing in `insunits` units, with the snap aids the pointer tests use.
fn fresh_app(insunits: i16) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
    app.tabs[i].scene.document.header.insertion_units = insunits;
    app.snapper.snap_enabled = true;
    app.snapper.osnap_radius_px = 15.0;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn doc(app: &OpenCADStudio) -> &codec::CadDocument {
    &app.tabs[app.active_tab].scene.document
}

/// Type `text` at the command line and press Enter (an empty line is Enter).
fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
    let _ = app.feed_command(StepInput::Point(DVec3::new(x, y, 0.0)));
}

fn undo(app: &mut OpenCADStudio) {
    let _ = app.update(Message::Undo);
}

/// Zoom to the drawing. Only valid while no command runs.
fn fit(app: &mut OpenCADStudio) {
    let _ = app.run_command_line("ZOOM EXTENTS");
}

/// Move the pointer over a model point of the live view.
fn point_at(app: &mut OpenCADStudio, world: DVec3) {
    let i = app.active_tab;
    let at = {
        let cam = app.tabs[i].scene.camera.borrow();
        let pixel = cam
            .project(world, Rectangle::with_size(Size::new(VP.0, VP.1)))
            .expect("the point is in view");
        Point::new(pixel.x, pixel.y)
    };
    let _ = app.update(Message::ViewportMove(at));
}

fn click(app: &mut OpenCADStudio) {
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

fn active_name(app: &OpenCADStudio) -> Option<&'static str> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.name())
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

fn entity_count(app: &OpenCADStudio) -> usize {
    doc(app).entities().count()
}

fn last_error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn wall_record(thickness_cm: f64, state: ColumnState) -> StructRecord {
    StructRecord::Object(StructKind::Wall {
        thickness_cm,
        state,
    })
}

fn record_of(entity: &EntityType) -> Option<StructRecord> {
    StructRecord::from_xdata(&entity.common().extended_data)
        .ok()
        .flatten()
}

/// Every wall centreline in the drawing: handle, polyline and record.
fn walls(app: &OpenCADStudio) -> Vec<(Handle, LwPolyline, StructRecord)> {
    doc(app)
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(poly) => match record_of(entity) {
                Some(record @ StructRecord::Object(StructKind::Wall { .. })) => {
                    Some((poly.common.handle, poly.clone(), record))
                }
                _ => None,
            },
            _ => None,
        })
        .collect()
}

/// The outline pieces of `object`, in the order they were drawn.
fn outlines_of(app: &OpenCADStudio, object: Handle) -> Vec<(Handle, LwPolyline)> {
    let mut found: Vec<(Handle, LwPolyline)> = doc(app)
        .entities()
        .filter_map(|entity| match (entity, record_of(entity)) {
            (EntityType::LwPolyline(poly), Some(StructRecord::Piece { part, parent }))
                if part == PieceKind::WallOutline && parent == object =>
            {
                Some((poly.common.handle, poly.clone()))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(handle, _)| handle.value());
    found
}

/// The state hatch pieces of `object`.
fn hatches_of(app: &OpenCADStudio, object: Handle) -> Vec<(Handle, Hatch)> {
    doc(app)
        .entities()
        .filter_map(|entity| match (entity, record_of(entity)) {
            (EntityType::Hatch(hatch), Some(StructRecord::Piece { part, parent }))
                if part == PieceKind::ColumnHatch && parent == object =>
            {
                Some((hatch.common.handle, hatch.clone()))
            }
            _ => None,
        })
        .collect()
}

fn corners(poly: &LwPolyline) -> Vec<(f64, f64)> {
    poly.vertices
        .iter()
        .map(|vertex| (vertex.location.x, vertex.location.y))
        .collect()
}

fn near(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1.0e-9 && (a.1 - b.1).abs() < 1.0e-9
}

/// Every expected corner is an actual corner, and there are no others.
fn assert_same_corners(actual: &[(f64, f64)], expected: &[(f64, f64)]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?} vs {expected:?}");
    for want in expected {
        assert!(
            actual.iter().any(|have| near(*have, *want)),
            "{want:?} is missing from {actual:?}"
        );
    }
}

/// Draw one beam (30x70) through the typed `points`, end BEAM, and zoom to the
/// drawing.
fn draw_beam_then_fit(app: &mut OpenCADStudio, points: &[&str]) {
    let _ = app.run_command_line("BEAM");
    type_line(app, "30x70");
    for typed in points {
        type_line(app, typed);
    }
    type_line(app, "");
    type_line(app, "");
    fit(app);
}

fn beam_vertices(app: &OpenCADStudio) -> Vec<DVec3> {
    doc(app)
        .entities()
        .filter_map(|entity| match entity {
            EntityType::MLine(mline) => match record_of(entity) {
                Some(StructRecord::Object(StructKind::Beam { .. })) => Some(
                    mline
                        .vertices
                        .iter()
                        .map(|v| DVec3::new(v.position.x, v.position.y, v.position.z))
                        .collect::<Vec<_>>(),
                ),
                _ => None,
            },
            _ => None,
        })
        .last()
        .expect("a beam is in the drawing")
}

/// Draw one wall of `thickness` cm through the typed `points`, closed for a core
/// when `close` is set, and end WALL.
fn draw_wall(app: &mut OpenCADStudio, thickness: &str, points: &[&str], close: bool) {
    let _ = app.run_command_line("WALL");
    type_line(app, thickness);
    for typed in points {
        type_line(app, typed);
    }
    if close {
        type_line(app, "C");
    } else {
        type_line(app, "");
    }
}

#[test]
fn a_typed_run_draws_the_centreline_its_outline_and_its_hatch() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("WALL");
    assert_eq!(
        prompt(&app),
        "Wall 25 Continuous. Specify start point or [Thickness/State]:"
    );
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);

    let walls = walls(&app);
    assert_eq!(walls.len(), 1, "one run, one wall");
    let (centre, poly, record) = &walls[0];
    assert_eq!(corners(poly), vec![(0.0, 0.0), (5.0, 0.0), (5.0, 3.0)]);
    assert!(!poly.is_closed, "an open wall");
    assert_eq!(poly.common.layer, "STR WALL 25");
    assert!(doc(&app).layers.contains("STR WALL 25"), "the layer is created");
    assert_eq!(record, &wall_record(25.0, ColumnState::Continuous));

    let outline = outlines_of(&app, *centre);
    assert_eq!(outline.len(), 1, "an open wall has one outline");
    let (outline_handle, outline_poly) = &outline[0];
    assert!(outline_poly.is_closed);
    assert_eq!(outline_poly.common.layer, "STR WALL OUTLINE");
    assert_same_corners(
        &corners(outline_poly),
        &[
            (0.0, 0.125),
            (4.875, 0.125),
            (4.875, 3.0),
            (5.125, 3.0),
            (5.125, -0.125),
            (0.0, -0.125),
        ],
    );

    let hatches = hatches_of(&app, *centre);
    assert_eq!(hatches.len(), 1);
    let (_, hatch) = &hatches[0];
    assert_eq!(hatch.common.layer, "STR COL HATCH");
    assert_eq!(hatch.pattern.name, "ANSI31");
    assert_eq!(
        hatch.paths[0].boundary_handles,
        vec![*outline_handle],
        "the hatch is associative to the outline, not the centreline"
    );
    assert!(
        prompt(&app).starts_with("Wall 25 Continuous."),
        "the command repeats: {}",
        prompt(&app)
    );
    assert_eq!(active_name(&app), Some("WALL"));
}

#[test]
fn the_same_wall_in_a_millimetre_drawing_has_millimetre_corners() {
    let mut app = fresh_app(4);
    draw_wall(&mut app, "25", &["0,0", "5000,0", "5000,3000"], false);
    let (centre, poly, _) = walls(&app).remove(0);
    assert_eq!(poly.common.layer, "STR WALL 25");
    let outline = outlines_of(&app, centre);
    assert_same_corners(
        &corners(&outline[0].1),
        &[
            (0.0, 125.0),
            (4875.0, 125.0),
            (4875.0, 3000.0),
            (5125.0, 3000.0),
            (5125.0, -125.0),
            (0.0, -125.0),
        ],
    );
}

#[test]
fn close_makes_a_core_with_an_outer_and_an_inner_outline_hatched_between_them() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);

    let walls = walls(&app);
    assert_eq!(walls.len(), 1);
    let (centre, poly, record) = &walls[0];
    assert!(poly.is_closed, "a closed core");
    assert_eq!(record, &wall_record(25.0, ColumnState::Continuous));

    let outlines = outlines_of(&app, *centre);
    assert_eq!(outlines.len(), 2, "outer and inner ring");
    let (outer, inner) = (&outlines[0], &outlines[1]);
    assert!(
        outer
            .1
            .vertices
            .iter()
            .any(|v| near((v.location.x, v.location.y), (-0.125, -0.125))),
        "the outer ring is the first outline"
    );
    assert!(
        inner
            .1
            .vertices
            .iter()
            .any(|v| near((v.location.x, v.location.y), (0.125, 0.125))),
        "the inner ring is the second outline"
    );

    let hatches = hatches_of(&app, *centre);
    assert_eq!(hatches.len(), 1);
    let (_, hatch) = &hatches[0];
    assert_eq!(hatch.paths.len(), 2, "one path per ring");
    assert_eq!(hatch.paths[0].boundary_handles, vec![outer.0]);
    assert_eq!(hatch.paths[1].boundary_handles, vec![inner.0]);
}

#[test]
fn each_state_draws_its_pattern_as_a_column_does() {
    for (state, name) in [
        ("Continuous", "ANSI31"),
        ("Stopped", "ANSI37"),
        ("Planted", "SOLID"),
        ("Rotated", "SQUARE"),
    ] {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("WALL");
        type_line(&mut app, "S");
        type_line(&mut app, state);
        type_line(&mut app, "0,0");
        type_line(&mut app, "5,0");
        type_line(&mut app, "");
        let (centre, _, record) = walls(&app).remove(0);
        assert_eq!(
            record,
            wall_record(25.0, ColumnState::from_label(state).unwrap()),
            "{state}"
        );
        let (_, hatch) = hatches_of(&app, centre).remove(0);
        assert_eq!(hatch.pattern.name, name, "{state}");
        assert_eq!(hatch.is_solid, state == "Planted", "{state}");
    }
}

#[test]
fn undo_drops_the_last_point_and_one_undo_removes_the_whole_wall() {
    let mut app = fresh_app(6);
    let before = entity_count(&app);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "5,3");
    type_line(&mut app, "U");
    type_line(&mut app, "");
    let (_, poly, _) = walls(&app).remove(0);
    assert_eq!(
        corners(&poly),
        vec![(0.0, 0.0), (5.0, 0.0)],
        "U dropped (5, 3)"
    );

    undo(&mut app);
    assert_eq!(entity_count(&app), before, "one undo removes the wall");
    assert!(walls(&app).is_empty());

    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    assert_eq!(
        entity_count(&app),
        before + 3,
        "centreline, outline and hatch"
    );
    undo(&mut app);
    assert_eq!(entity_count(&app), before, "one undo removes all three");
}

#[test]
fn an_invalid_thickness_is_refused_and_changes_nothing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("WALL");
    let entities = entity_count(&app);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].scene.entity_revision;

    for text in ["0", "-5", "abc"] {
        type_line(&mut app, text);
        assert_eq!(
            active_name(&app),
            Some("WALL"),
            "{text}: still at its prompt"
        );
    }
    type_line(&mut app, "T");
    type_line(&mut app, "0");
    assert_eq!(active_name(&app), Some("WALL"));

    assert_eq!(
        app.tabs[i].wall_settings.thickness_cm, 25.0,
        "the size is not taken"
    );
    assert_eq!(entity_count(&app), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].scene.entity_revision, revision);
    assert!(!app.tabs[i].scene.document.layers.contains("STR WALL 0"));
}

#[test]
fn a_centreline_that_turns_back_is_refused_and_its_points_are_kept() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "0,0");
    type_line(&mut app, "");

    assert_eq!(entity_count(&app), entities, "nothing is drawn");
    assert_eq!(active_name(&app), Some("WALL"), "the command stays");
    assert!(
        last_error(&app).contains("too sharp"),
        "{}",
        last_error(&app)
    );
    type_line(&mut app, "U");
    type_line(&mut app, "");
    assert_eq!(
        walls(&app).len(),
        1,
        "undoing the reversal lets the wall go on"
    );
}

#[test]
fn the_thickness_and_state_last_used_stay_for_the_next_wall() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "T");
    type_line(&mut app, "30");
    assert_eq!(app.tabs[i].wall_settings.thickness_cm, 30.0);
    type_line(&mut app, "S");
    type_line(&mut app, "Rotated");
    type_line(&mut app, "");
    assert_eq!(active_name(&app), None, "Enter at the start ends WALL");

    let _ = app.run_command_line("WALL");
    assert!(
        prompt(&app).starts_with("Wall 30 Rotated. Specify start point"),
        "prompt: {}",
        prompt(&app)
    );
}

#[test]
fn a_drawing_without_length_units_draws_nothing() {
    let mut app = fresh_app(0);
    let _ = app.run_command_line("WALL");
    assert_eq!(active_name(&app), Some("UNITS"));
    assert!(app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt().contains("Drawing units [Metres/Centimetres/Millimetres]"));
    assert_eq!(entity_count(&app), 0);
}

#[test]
fn a_wall_end_snaps_exactly_onto_the_beam_centreline_it_meets() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);

    app.snapper.enabled = [crate::snap::SnapType::Perpendicular].into_iter().collect();
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "5,5");
    point_at(&mut app, DVec3::new(5.002, 0.002, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Perpendicular
    );
    click(&mut app);
    type_line(&mut app, "");

    let (_, poly, _) = walls(&app).remove(0);
    let end = poly.vertices[1].location;
    assert_eq!(end.y, 0.0, "the wall end is exactly on the beam");
    assert_eq!(end.x, 5.0, "the perpendicular from (5,5)");
}

#[test]
fn a_beam_end_snaps_exactly_onto_a_wall_centreline() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "10,0"], false);
    fit(&mut app);

    app.snapper.enabled = [crate::snap::SnapType::Perpendicular].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "5,5");
    point_at(&mut app, DVec3::new(5.002, 0.002, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Perpendicular
    );
    click(&mut app);
    type_line(&mut app, "");

    let vertices = beam_vertices(&app);
    assert_eq!(vertices.len(), 2);
    assert_eq!(vertices[1].y, 0.0, "the beam end is exactly on the wall");
}

#[test]
fn a_beam_end_takes_the_closing_side_of_a_core() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    fit(&mut app);

    app.snapper.enabled = [crate::snap::SnapType::Perpendicular].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "-3,1.5");
    point_at(&mut app, DVec3::new(0.05, 1.5, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Perpendicular
    );
    click(&mut app);
    type_line(&mut app, "");

    let end = beam_vertices(&app)[1];
    assert!(end.x.abs() < 1.0e-9, "on the closing side x = 0: {end:?}");
    assert!((end.y - 1.5).abs() < 1.0e-9, "{end:?}");
}

#[test]
fn a_properties_thickness_edit_regenerates_the_outline_and_moves_the_layer() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");

    let (_, poly, record) = walls(&app).remove(0);
    assert_eq!(poly.common.layer, "STR WALL 30");
    assert_eq!(record, wall_record(30.0, ColumnState::Continuous));
    let outline = outlines_of(&app, object);
    assert!(
        outline[0]
            .1
            .vertices
            .iter()
            .any(|v| near((v.location.x, v.location.y), (5.15, -0.15))),
        "the outline follows the thickness"
    );
    let (_, hatch) = hatches_of(&app, object).remove(0);
    assert_eq!(hatch.paths[0].boundary_handles, vec![outline[0].0]);
}

#[test]
fn a_properties_state_edit_changes_the_wall_hatch() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0"], false);
    let (object, _, _) = walls(&app).remove(0);
    select(&mut app, object);
    choose(&mut app, "struct_state", "Rotated");
    let (_, hatch) = hatches_of(&app, object).remove(0);
    assert_eq!(hatch.pattern.name, "SQUARE");
    assert_eq!(walls(&app)[0].2, wall_record(25.0, ColumnState::Rotated));
}

#[test]
fn a_moved_wall_takes_its_outline_and_hatch_together() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    let outline_before = outlines_of(&app, object).remove(0);
    let before_edge = match &hatches_of(&app, object).remove(0).1.paths[0].edges[0] {
        BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
        _ => panic!("a polyline boundary"),
    };

    let i = app.active_tab;
    for handle in [object, outline_before.0]
        .into_iter()
        .chain(hatches_of(&app, object).iter().map(|(handle, _)| *handle))
    {
        app.tabs[i].scene.selected.insert(handle);
    }
    let _ = app.run_command_line("MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 3.0);

    let (_, poly, _) = walls(&app).remove(0);
    assert!(
        (poly.vertices[0].location.x - 5.0).abs() < 1.0e-9,
        "centreline moved"
    );
    let outline_after = outlines_of(&app, object).remove(0);
    let shifted: Vec<(f64, f64)> = corners(&outline_before.1)
        .into_iter()
        .map(|(x, y)| (x + 5.0, y + 3.0))
        .collect();
    assert_same_corners(&corners(&outline_after.1), &shifted);
    let (_, hatch) = hatches_of(&app, object).remove(0);
    let after_edge = match &hatch.paths[0].edges[0] {
        BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
        _ => panic!("a polyline boundary"),
    };
    assert_eq!(after_edge.len(), before_edge.len());
    for (moved, original) in after_edge.iter().zip(&before_edge) {
        assert!(
            (moved.x - (original.x + 5.0)).abs() < 1.0e-9,
            "hatch moved in x"
        );
        assert!(
            (moved.y - (original.y + 3.0)).abs() < 1.0e-9,
            "hatch moved in y"
        );
    }
    assert_eq!(hatch.paths[0].boundary_handles, vec![outline_before.0]);
}

#[test]
fn a_wall_with_its_outline_and_hatch_survives_dxf_and_dwg_saves() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);

    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(&app.tabs[i].scene.document, ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("wall.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let kept: Vec<_> = loaded
            .entities()
            .filter_map(|entity| match entity {
                EntityType::LwPolyline(poly) => match record_of(entity) {
                    Some(record @ StructRecord::Object(StructKind::Wall { .. })) => {
                        Some((poly.common.layer.clone(), record))
                    }
                    _ => None,
                },
                _ => None,
            })
            .collect();
        assert_eq!(kept.len(), 1, "{ext} keeps the wall");
        assert_eq!(kept[0].0, "STR WALL 25", "{ext} keeps the layer");
        assert_eq!(
            kept[0].1,
            wall_record(25.0, ColumnState::Continuous),
            "{ext} keeps the record"
        );

        let parts: Vec<PieceKind> = loaded
            .entities()
            .filter_map(|entity| match record_of(entity) {
                Some(StructRecord::Piece { part, .. }) => Some(part),
                _ => None,
            })
            .collect();
        assert!(
            parts.contains(&PieceKind::WallOutline),
            "{ext} keeps the outline"
        );
        assert!(
            parts.contains(&PieceKind::ColumnHatch),
            "{ext} keeps the hatch"
        );
    }
}

#[test]
fn wall_and_beam_kinds_stay_apart_in_the_drawing() {
    // A beam and a wall drawn together: each keeps its own record.
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0"], false);
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,4");
    type_line(&mut app, "5,4");
    type_line(&mut app, "");
    let beams = doc(&app)
        .entities()
        .filter(|entity| {
            matches!(
                record_of(entity),
                Some(StructRecord::Object(StructKind::Beam {
                    kind: BeamKind::Dropped,
                    ..
                }))
            )
        })
        .count();
    assert_eq!(beams, 1);
    assert_eq!(walls(&app).len(), 1);
}

/// Select `handle` for the Properties panel.
fn select(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(handle);
    app.tabs[i].properties.source_handles = vec![handle];
}

fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

fn choose(app: &mut OpenCADStudio, field: &'static str, value: &str) {
    let _ = app.update(Message::PropGeomChoiceChanged {
        field,
        value: value.to_owned(),
    });
}

#[test]
fn a_thin_wall_is_refused_at_the_prompt() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "0.5");
    assert_eq!(
        active_name(&app),
        Some("WALL"),
        "the command stays at its prompt"
    );
    assert!(prompt(&app).contains("at least 1 cm"), "{}", prompt(&app));
    assert!(
        prompt(&app).contains("Wall 25 Continuous."),
        "the thickness is not taken: {}",
        prompt(&app)
    );
}

#[test]
fn a_near_reversal_has_no_outline_and_nothing_is_drawn() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "0,0.01");
    let ghosts = app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .expect("WALL is running")
        .preview_entities(DVec3::new(0.0, 0.01, 0.0));
    assert!(
        ghosts.is_empty(),
        "a mitre about 125 m long draws no outline"
    );
    type_line(&mut app, "");
    assert!(walls(&app).is_empty(), "nothing is drawn");
    assert_eq!(entity_count(&app), entities);
    assert!(
        last_error(&app).contains("too sharp"),
        "{}",
        last_error(&app)
    );
    assert_eq!(active_name(&app), Some("WALL"), "the command stays");
}

#[test]
fn a_segment_too_short_for_the_corners_it_carries_is_refused() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    for typed in ["0,0", "0.1,0", "0.1,3"] {
        type_line(&mut app, typed);
    }
    type_line(&mut app, "");
    assert!(walls(&app).is_empty(), "nothing is drawn");
    assert_eq!(entity_count(&app), entities);
    assert!(
        last_error(&app).contains("too sharp"),
        "{}",
        last_error(&app)
    );
}

#[test]
fn a_core_thicker_than_its_clear_inside_is_refused_and_nothing_is_drawn() {
    let mut app = fresh_app(6);
    let entities = entity_count(&app);
    draw_wall(&mut app, "400", &["0,0", "5,0", "5,3", "0,3"], true);
    assert!(walls(&app).is_empty(), "nothing is drawn");
    assert_eq!(entity_count(&app), entities);
    assert!(
        last_error(&app).contains("clear inside"),
        "{}",
        last_error(&app)
    );
}

#[test]
fn clicking_the_start_point_closes_an_open_run() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    for typed in ["0,0", "5,0", "5,3"] {
        type_line(&mut app, typed);
    }
    point(&mut app, 0.0, 0.0);
    let (object, poly, _) = walls(&app).remove(0);
    assert!(poly.is_closed, "the run closed on its start point");
    assert_eq!(
        corners(&poly),
        vec![(0.0, 0.0), (5.0, 0.0), (5.0, 3.0)],
        "the start point is not repeated"
    );
    assert_eq!(
        outlines_of(&app, object).len(),
        2,
        "a closed core has two outlines"
    );
}

#[test]
fn a_bulged_centreline_is_not_straightened_by_a_properties_edit() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    let before = corners(&outlines_of(&app, object)[0].1);
    if let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(object) {
        poly.vertices[0].bulge = 0.5;
    }
    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");
    assert_eq!(
        corners(&outlines_of(&app, object)[0].1),
        before,
        "the outline is left as it was"
    );
    assert!(last_error(&app).contains("arcs"), "{}", last_error(&app));
}

#[test]
fn the_core_hatch_holds_its_inner_ring_as_an_island() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    let (object, _, _) = walls(&app).remove(0);
    let (_, hatch) = hatches_of(&app, object).remove(0);
    let external = BoundaryPathFlags::EXTERNAL.bits();
    let outermost = BoundaryPathFlags::OUTERMOST.bits();
    assert!(
        hatch.paths[0].flags.bits() & external != 0,
        "the outer ring is external"
    );
    assert!(
        hatch.paths[1].flags.bits() & external == 0,
        "the inner ring is not an external loop"
    );
    assert!(
        hatch.paths[1].flags.bits() & outermost != 0,
        "the inner ring is an island directly inside the outer"
    );
}

#[test]
fn a_thickness_at_which_the_band_would_meet_itself_is_refused_and_nothing_changes() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(
        &mut app,
        "25",
        &["0,0", "10,0", "10,10", "0,10", "0,0.5"],
        false,
    );
    let (object, _, _) = walls(&app).remove(0);
    let before = corners(&outlines_of(&app, object)[0].1);
    select(&mut app, object);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision_before = app.tabs[i].scene.entity_revision;
    type_in(&mut app, "struct_thickness", "120");
    assert!(last_error(&app).contains("overlap"), "{}", last_error(&app));
    let outlines = outlines_of(&app, object);
    assert_eq!(outlines.len(), 1, "the outline is left as it was");
    assert_eq!(corners(&outlines[0].1), before);
    let (_, hatch) = hatches_of(&app, object).remove(0);
    assert_eq!(hatch.paths.len(), 1);
    assert_eq!(
        app.tabs[i].scene.document.entities().count(),
        3,
        "centreline, outline, hatch"
    );
    // A refused edit writes nothing: the record, its layer, the history and the
    // revision are as they were before it.
    let (_, centre, record) = walls(&app).remove(0);
    assert_eq!(record, wall_record(25.0, ColumnState::Continuous));
    assert_eq!(centre.common.layer, "STR WALL 25");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
}

#[test]
fn a_wall_drawn_with_wall_exports_as_dxf_wall_lines_that_share_their_nodes() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let model = crate::structural::model::Model::read(&app.tabs[i].scene.document)
        .expect("the drawing has units");
    let export = crate::structural::etabs::export(&model).expect("the drawing exports");
    let lines: Vec<(String, [f64; 2], [f64; 2])> = export
        .document
        .model_space_entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some((
                line.common.layer.clone(),
                [line.start.x, line.start.y],
                [line.end.x, line.end.y],
            )),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "one LINE per segment: {lines:?}");
    assert!(
        lines.iter().all(|(layer, _, _)| layer == "DXF Wall 25"),
        "{lines:?}"
    );
    // The wall bends at (5, 0): each LINE has exactly that node as one end (bit for
    // bit, not merely near), and the other ends are the wall's own two free ends.
    let middle = [5.0, 0.0];
    let mut free: Vec<[f64; 2]> = Vec::new();
    for (_, start, end) in &lines {
        assert!(
            *start == middle || *end == middle,
            "each segment ends exactly on the middle node: {lines:?}"
        );
        free.push(if *start == middle { *end } else { *start });
    }
    free.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
    assert_eq!(free, vec![[0.0, 0.0], [5.0, 3.0]], "{lines:?}");
}

#[test]
fn a_wall_is_committed_by_layer_with_its_outline_and_hatch() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    let mut looks = vec![app.tabs[i]
        .scene
        .document
        .get_entity(object)
        .unwrap()
        .common()
        .clone()];
    looks.push(outlines_of(&app, object)[0].1.common.clone());
    looks.push(hatches_of(&app, object)[0].1.common.clone());
    for look in looks {
        assert_eq!(look.color, codec::types::Color::ByLayer);
        assert_eq!(look.line_weight, codec::types::LineWeight::ByLayer);
        assert_eq!(look.linetype_scale, 1.0 / 25.4);
    }
}

#[test]
fn a_regeneration_adds_a_missing_outline_and_erases_an_extra_one_through_the_scene() {
    use codec::entities::LwVertex;
    use codec::types::Vector2;
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    let (object, _, _) = walls(&app).remove(0);
    let outlines = outlines_of(&app, object);
    assert_eq!(outlines.len(), 2);

    // The drawing lost the inner outline: the regeneration draws it again.
    app.tabs[i].scene.erase_entities(&[outlines[1].0]);
    assert_eq!(outlines_of(&app, object).len(), 1);
    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");
    let restored = outlines_of(&app, object);
    assert_eq!(restored.len(), 2, "the missing ring is drawn again");
    assert_eq!(restored[1].1.common.layer, "STR WALL OUTLINE");
    assert!(
        restored[1]
            .1
            .vertices
            .iter()
            .any(|v| near((v.location.x, v.location.y), (4.85, 0.15))),
        "the restored ring is at the new thickness"
    );
    let (_, hatch) = hatches_of(&app, object).remove(0);
    assert_eq!(hatch.paths.len(), 2);
    assert_eq!(hatch.paths[1].boundary_handles, vec![restored[1].0]);

    // An outline the wall no longer has is erased.
    let mut extra = LwPolyline::new();
    extra.vertices = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0)]
        .iter()
        .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
        .collect();
    extra.is_closed = true;
    StructRecord::Piece {
        part: PieceKind::WallOutline,
        parent: object,
    }
    .write_xdata(&mut extra.common.extended_data)
    .expect("the piece record is written");
    let extra_handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(extra));
    assert_eq!(outlines_of(&app, object).len(), 3);
    type_in(&mut app, "struct_thickness", "25");
    assert_eq!(
        outlines_of(&app, object).len(),
        2,
        "the extra outline is erased"
    );
    assert!(app.tabs[i]
        .scene
        .document
        .get_entity(extra_handle)
        .is_none());
}

#[test]
fn a_point_with_another_z_is_flattened_onto_the_first_points_plane() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("WALL");
    type_line(&mut app, "25");
    point(&mut app, 0.0, 0.0);
    let _ = app.feed_command(StepInput::Point(DVec3::new(5.0, 0.0, 2.0)));
    point(&mut app, 5.0, 3.0);
    type_line(&mut app, "");
    let (object, poly, _) = walls(&app).remove(0);
    assert_eq!(
        poly.elevation, 0.0,
        "the wall lies on the first point's plane"
    );
    assert_eq!(corners(&poly), vec![(0.0, 0.0), (5.0, 0.0), (5.0, 3.0)]);
    assert_same_corners(
        &corners(&outlines_of(&app, object)[0].1),
        &[
            (0.0, 0.125),
            (4.875, 0.125),
            (4.875, 3.0),
            (5.125, 3.0),
            (5.125, -0.125),
            (0.0, -0.125),
        ],
    );
}

/// Every entity of the drawing, in handle order.
fn all_entities(app: &OpenCADStudio) -> Vec<EntityType> {
    let mut all: Vec<EntityType> = doc(app)
        .entities()
        .cloned()
        .map(crate::structural::without_path_ids)
        .collect();
    all.sort_by_key(|entity| entity.common().handle.value());
    all
}

fn lock_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut(name)
        .unwrap_or_else(|| panic!("the layer {name} exists"))
        .lock();
}

/// Opens or closes the centreline of `object`, as PEDIT or a grip would.
fn set_closed(app: &mut OpenCADStudio, object: Handle, closed: bool) {
    // Through the shared checked write, as the Properties Closed field writes it.
    let i = app.active_tab;
    let Some(EntityType::LwPolyline(mut poly)) = app.tabs[i].scene.document.get_entity(object).cloned() else {
        panic!("the wall is a polyline");
    };
    poly.is_closed = closed;
    app.tabs[i]
        .scene
        .update_entities_checked(vec![EntityType::LwPolyline(poly)])
        .expect("the wall closes or opens");
}

/// Moves the piece `handle` to `layer`, creating the layer, as LAYMRG or office
/// standards do.
fn move_to_layer(app: &mut OpenCADStudio, handle: Handle, layer: &str) {
    let i = app.active_tab;
    app.tabs[i].scene.ensure_layer(layer);
    app.tabs[i]
        .scene
        .document
        .get_entity_mut(handle)
        .expect("the piece exists")
        .common_mut()
        .layer = layer.to_owned();
}

#[test]
fn a_piece_moved_to_an_unlocked_layer_is_replaced_not_added_beside() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    let (object, _, _) = walls(&app).remove(0);
    let old: Vec<Handle> = outlines_of(&app, object).iter().map(|(h, _)| *h).collect();
    assert_eq!(old.len(), 2);
    move_to_layer(&mut app, old[1], "Office outline");

    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");

    let now = outlines_of(&app, object);
    assert_eq!(
        now.iter().map(|(h, _)| *h).collect::<Vec<_>>(),
        old,
        "the same two outlines, rewritten: no second set"
    );
    assert_eq!(
        now[1].1.common.layer, "Office outline",
        "and it keeps its layer"
    );
    assert!(
        now[1]
            .1
            .vertices
            .iter()
            .any(|v| near((v.location.x, v.location.y), (4.85, 0.15))),
        "the moved outline is at the new thickness"
    );
}

#[test]
fn a_piece_moved_to_a_locked_layer_is_left_as_it_is_and_the_edit_says_so() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    let (object, _, _) = walls(&app).remove(0);
    let old = outlines_of(&app, object);
    let held = old[1].0;
    move_to_layer(&mut app, held, "Office outline");
    lock_layer(&mut app, "Office outline");

    select(&mut app, object);
    type_in(&mut app, "struct_thickness", "30");

    let kept = doc(&app)
        .get_entity(held)
        .expect("the held piece is not erased");
    let EntityType::LwPolyline(kept) = kept else {
        panic!("the outline is a polyline");
    };
    assert_eq!(kept.vertices, old[1].1.vertices, "and not rewritten");
    assert!(
        app.command_line.history.iter().any(|entry| entry
            .text
            .contains("1 piece on locked layer Office outline was left as it is.")),
        "{:?}",
        app.command_line
            .history
            .iter()
            .map(|e| &e.text)
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_regeneration_that_changes_the_ring_count_works_on_locked_piece_layers() {
    for locked in [
        vec!["STR WALL OUTLINE"],
        vec!["STR COL HATCH"],
        vec!["STR WALL OUTLINE", "STR COL HATCH"],
    ] {
        let mut app = fresh_app(6);
        draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
        let (object, _, _) = walls(&app).remove(0);
        let rings = outlines_of(&app, object);
        assert_eq!(rings.len(), 2, "a core has an outer and an inner ring");
        for layer in &locked {
            lock_layer(&mut app, layer);
        }

        // The core is opened: one ring is left, and the inner one must go.
        set_closed(&mut app, object, false);
        select(&mut app, object);
        type_in(&mut app, "struct_thickness", "30");
        let opened = outlines_of(&app, object);
        assert_eq!(
            opened.len(),
            1,
            "{locked:?} locked: the inner ring is erased"
        );
        assert!(
            doc(&app).get_entity(rings[1].0).is_none(),
            "{locked:?} locked: the extra outline is gone"
        );
        let (_, hatch) = hatches_of(&app, object).remove(0);
        assert_eq!(
            hatch.paths.len(),
            1,
            "{locked:?} locked: the hatch has one path"
        );
        assert_eq!(hatch.paths[0].boundary_handles, vec![opened[0].0]);

        // Closed again: the inner ring is drawn again beside the locked ones.
        set_closed(&mut app, object, true);
        type_in(&mut app, "struct_thickness", "25");
        let closed = outlines_of(&app, object);
        assert_eq!(closed.len(), 2, "{locked:?} locked: both rings again");
        let (_, hatch) = hatches_of(&app, object).remove(0);
        assert_eq!(hatch.paths.len(), 2);
        assert_eq!(hatch.paths[1].boundary_handles, vec![closed[1].0]);
    }
}

#[test]
fn a_properties_edit_that_regenerates_a_wall_undoes_and_redoes_exactly() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    select(&mut app, object);
    let before = all_entities(&app);

    type_in(&mut app, "struct_thickness", "30");
    let thicker = all_entities(&app);
    assert_ne!(
        thicker, before,
        "the outline, the hatch and the layer changed"
    );
    undo(&mut app);
    assert_eq!(
        all_entities(&app),
        before,
        "one undo restores the wall and its pieces"
    );
    let _ = app.update(Message::Redo);
    assert_eq!(
        all_entities(&app),
        thicker,
        "redo regenerates them again, exactly"
    );

    choose(&mut app, "struct_state", "Rotated");
    let wrapped = all_entities(&app);
    assert_ne!(wrapped, thicker);
    undo(&mut app);
    assert_eq!(all_entities(&app), thicker);
    let _ = app.update(Message::Redo);
    assert_eq!(all_entities(&app), wrapped);
}

#[test]
fn a_locked_wall_piece_regenerates_and_one_undo_restores_its_before_state() {
    let mut app = fresh_app(6);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    lock_layer(&mut app, "STR WALL OUTLINE");
    lock_layer(&mut app, "STR COL HATCH");
    select(&mut app, object);
    let before = all_entities(&app);
    let outline = outlines_of(&app, object).remove(0);
    let i = app.active_tab;
    let steps = app.tabs[i].history.undo_stack.len();

    type_in(&mut app, "struct_thickness", "30");

    let regenerated = outlines_of(&app, object).remove(0);
    assert_eq!(regenerated.0, outline.0);
    assert_ne!(regenerated.1.vertices, outline.1.vertices);
    assert_eq!(walls(&app)[0].2, wall_record(30.0, ColumnState::Continuous));
    assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 1);
    undo(&mut app);
    assert_eq!(all_entities(&app), before);
}

#[test]
fn a_refused_structural_write_keeps_the_drawing_selection_revision_and_history() {
    let mut app = fresh_app(6);
    let before_draw = all_entities(&app);
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    select(&mut app, object);
    let before = all_entities(&app);
    let i = app.active_tab;
    app.tabs[i].dirty = false;
    let revision = app.tabs[i].scene.entity_revision;
    let edit_revision = app.tabs[i].edit_revision;
    let dirty = app.tabs[i].dirty;
    let steps = app.tabs[i].history.undo_stack.len();
    let redo = app.tabs[i].history.redo_stack.len();
    let selected = app.tabs[i].scene.selected.clone();
    let properties = app.tabs[i].properties.source_handles.clone();
    let record = wall_record(25.0, ColumnState::Rotated);
    let change = crate::structural::plan_record_change(&app.tabs[i].scene, object, &record)
        .expect("the record change is planned");
    // The object write succeeds; the next replacement is refused.
    crate::scene::fail_entity_write_for_test(2);
    let result = crate::structural::apply_record_change(&mut app.tabs[i].scene, object, change);
    crate::scene::fail_entity_write_for_test(0);

    assert!(result
        .unwrap_err()
        .to_string()
        .contains("could not be written"));
    assert_eq!(all_entities(&app), before);
    assert_eq!(app.tabs[i].scene.entity_revision, revision);
    assert_eq!(app.tabs[i].edit_revision, edit_revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    assert_eq!(app.tabs[i].history.redo_stack.len(), redo);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].properties.source_handles, properties);

    // Properties reports the same refusal; its history rollback owns revisions.
    crate::scene::fail_entity_write_for_test(2);
    choose(&mut app, "struct_state", "Rotated");
    crate::scene::fail_entity_write_for_test(0);
    assert_eq!(all_entities(&app), before);
    assert_eq!(app.tabs[i].edit_revision, edit_revision);
    assert_eq!(app.tabs[i].dirty, dirty);
    assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    assert_eq!(app.tabs[i].history.redo_stack.len(), redo);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].properties.source_handles, properties);
    assert!(
        last_error(&app).contains("could not be written"),
        "{}",
        last_error(&app)
    );
    undo(&mut app);
    assert_eq!(all_entities(&app), before_draw, "undo still removes the wall");
}

#[test]
fn a_regeneration_leaves_the_fill_model_of_the_hatch_right_for_any_caller() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3"], false);
    let (object, _, _) = walls(&app).remove(0);
    let hatch = hatches_of(&app, object).remove(0).0;
    let stale = app.tabs[i]
        .scene
        .hatches
        .get(&hatch)
        .expect("the hatch is cached")
        .boundary
        .clone();

    // Not through the Properties panel, which refreshes the fills itself: a caller
    // that has only the scene.
    wall_record(30.0, ColumnState::Rotated)
        .write(&mut app.tabs[i].scene.document, object)
        .expect("the record is written");
    crate::structural::on_record_changed_report(&mut app.tabs[i].scene, object)
        .expect("the change applies");

    let model = app.tabs[i]
        .scene
        .hatches
        .get(&hatch)
        .expect("the hatch is still cached")
        .clone();
    assert_ne!(
        *model.boundary, *stale,
        "the fill follows the thicker outline"
    );
    app.tabs[i].scene.refresh_fill_model(hatch);
    assert_eq!(
        *model.boundary, *app.tabs[i].scene.hatches[&hatch].boundary,
        "the cached model is the one a rebuild gives"
    );
}

#[test]
fn a_wall_piece_the_drawing_refuses_leaves_the_wall_and_its_pieces_as_they_were() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_wall(&mut app, "25", &["0,0", "5,0", "5,3", "0,3"], true);
    let (object, _, _) = walls(&app).remove(0);
    // Opened and closed again outside the panel, the wall's second ring is missing.
    let rings = outlines_of(&app, object);
    app.tabs[i].scene.erase_entities(&[rings[1].0]);
    select(&mut app, object);
    let before = all_entities(&app);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let dirty_before = app.tabs[i].dirty;

    // The regeneration draws the missing ring again, and the drawing has no handle
    // left for it.
    let document = &mut app.tabs[i].scene.document;
    document.set_next_handle(u64::MAX);
    document.header.handle_seed = u64::MAX;
    type_in(&mut app, "struct_thickness", "30");

    assert!(
        last_error(&app).contains("could not be added"),
        "{}",
        last_error(&app)
    );
    assert_eq!(all_entities(&app), before);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert_eq!(app.tabs[i].dirty, dirty_before);
}
