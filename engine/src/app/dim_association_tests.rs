//! A dimension's association follows the feature each definition point was
//! picked on (T4-A). A snapped point keeps the object and the snap kind it was
//! accepted with; a typed point binds the way AutoCAD binds a typed point that
//! lies on an object (START/END at a line endpoint, NEAR otherwise); a typed point
//! on no object stays non-associative. Points go through the same
//! record / on_point / sync / apply sequence the click path uses.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::OpenCADStudio;
use crate::command::{DimensionAssociationSource, StepInput};
use crate::snap::{SnapResult, SnapType};
use codec::entities::{Arc, Circle, Dimension, Line};
use codec::objects::{AssociativeData, ObjectType};
use codec::types::{Handle, Vector3};
use codec::EntityType;
use glam::DVec3;

fn fixture() -> (OpenCADStudio, Handle, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    // `first` is drawn before `corner`, so document order alone would bind a
    // shared corner to `first`.
    let first = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::ZERO,
            Vector3::new(200.0, 0.0, 0.0),
        )));
    let corner = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(200.0, 0.0, 0.0),
            Vector3::new(200.0, 150.0, 0.0),
        )));
    (app, first, corner)
}

fn snap_hit(source: Handle, kind: SnapType, world: DVec3) -> SnapResult {
    SnapResult {
        world,
        model_point: Some(world),
        screen: iced::Point::ORIGIN,
        snap_type: kind,
        tangent_obj: None,
        extension_base: None,
        extension_base2: None,
        extension_origin: None,
        extension_dir: None,
        viewport: None,
        source: Some(DimensionAssociationSource::inferred(source)),
        secondary_source: None,
        perpendicular_obj: None,
        tooltip: None,
    }
}

/// A snapped point step, as the click path delivers it.
fn snapped_point(app: &mut OpenCADStudio, hit: SnapResult) {
    let i = app.active_tab;
    let world = hit.world;
    assert!(app.record_accepted_snap(i, Some(hit), None, world));
    let result = app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("active command")
        .on_point(world);
    app.sync_dimension_snaps(i);
    let _ = app.apply_cmd_result(result);
}

pub(super) fn dimension_handles(app: &OpenCADStudio) -> Vec<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Dimension(_) => Some(entity.common().handle),
            _ => None,
        })
        .collect()
}

pub(super) fn new_dimension(app: &OpenCADStudio, before: &[Handle]) -> Handle {
    let created: Vec<Handle> = dimension_handles(app)
        .into_iter()
        .filter(|handle| !before.contains(handle))
        .collect();
    assert_eq!(created.len(), 1, "one dimension committed");
    created[0]
}

fn aligned_first_point(app: &OpenCADStudio, dimension: Handle) -> DVec3 {
    match app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(dimension)
    {
        Some(EntityType::Dimension(Dimension::Aligned(aligned))) => DVec3::new(
            aligned.first_point.x,
            aligned.first_point.y,
            aligned.first_point.z,
        ),
        _ => panic!("aligned dimension expected"),
    }
}

fn translate_line(app: &mut OpenCADStudio, handle: Handle, offset: DVec3) {
    let i = app.active_tab;
    let Some(EntityType::Line(line)) = app.tabs[i].scene.document.get_entity(handle).cloned()
    else {
        panic!("line expected")
    };
    let mut moved = line;
    moved.start = Vector3::new(
        moved.start.x + offset.x,
        moved.start.y + offset.y,
        moved.start.z + offset.z,
    );
    moved.end = Vector3::new(
        moved.end.x + offset.x,
        moved.end.y + offset.y,
        moved.end.z + offset.z,
    );
    assert!(app.tabs[i].scene.update_entity(EntityType::Line(moved)));
}

fn assert_close(actual: DVec3, expected: DVec3) {
    assert!(
        (actual - expected).length() < 1e-9,
        "{actual:?} != {expected:?}"
    );
}

#[test]
fn snapped_corner_binds_to_the_line_it_was_snapped_on() {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    // The shared corner is an END snap on `corner` (its start), not on `first`.
    let at_corner = DVec3::new(200.0, 0.0, 0.0);
    snapped_point(&mut app, snap_hit(corner, SnapType::Endpoint, at_corner));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(120.0, -30.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, -60.0, 0.0))));
    let dimension = new_dimension(&app, &before);

    let association = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("the snapped corner is associative");
    let reference = &association.references[0];
    assert_eq!(reference.len(), 1);
    assert_eq!(
        reference[0].xrefs,
        vec![corner],
        "bound to the snapped line"
    );
    // Stored the way AutoCAD stores a line start: START (13), edge subentity,
    // gs marker 0, parameter 0.
    assert_eq!(reference[0].osnap_type, 13);
    assert_eq!(reference[0].main_subent_type, 2);
    assert_eq!(reference[0].main_gs_marker, 0);
    assert_eq!(reference[0].osnap_distance, 0.0);
    assert!(
        association.references[1].is_empty(),
        "typed point off objects"
    );
    assert_close(aligned_first_point(&app, dimension), at_corner);

    // The other line at the corner does not move the dimension.
    translate_line(&mut app, first, DVec3::new(0.0, 50.0, 0.0));
    assert_close(aligned_first_point(&app, dimension), at_corner);

    // The line the dimension is bound to does.
    translate_line(&mut app, corner, DVec3::new(30.0, 0.0, 0.0));
    assert_close(
        aligned_first_point(&app, dimension),
        DVec3::new(230.0, 0.0, 0.0),
    );
}

#[test]
fn typed_points_on_a_line_bind_as_autocad_binds_them() {
    let (mut app, _first, _corner) = fixture();
    let i = app.active_tab;
    let line = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 100.0, 0.0),
            Vector3::new(0.0, 300.0, 0.0),
        )));

    // Interior points: NEAR with the normalized line parameter.
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 120.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 280.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(250.0, 200.0, 0.0))));
    let interior = new_dimension(&app, &before);
    let association = app.tabs[i]
        .scene
        .dimension_association(interior)
        .expect("points on a line are associative");
    let first = &association.references[0][0];
    assert_eq!(first.xrefs, vec![line]);
    assert_eq!(
        (
            first.osnap_type,
            first.main_subent_type,
            first.main_gs_marker
        ),
        (10, 2, 0)
    );
    assert!((first.osnap_distance - 0.1).abs() < 1e-9);
    let second = &association.references[1][0];
    assert_eq!(second.osnap_type, 10);
    assert!((second.osnap_distance - 0.9).abs() < 1e-9);

    // Endpoints: START at the line start, END at its end.
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 100.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 300.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(250.0, 200.0, 0.0))));
    let ends = new_dimension(&app, &before);
    let association = app.tabs[i]
        .scene
        .dimension_association(ends)
        .expect("endpoints are associative");
    assert_eq!(association.references[0][0].osnap_type, 13);
    assert_eq!(association.references[1][0].osnap_type, 1);
    assert_eq!(association.references[1][0].osnap_distance, 1.0);
}

#[test]
fn typed_points_on_no_object_stay_non_associative() {
    let (mut app, _first, _corner) = fixture();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(50.0, 50.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(60.0, 80.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(250.0, 200.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    assert!(
        app.tabs[i].scene.dimension_association(dimension).is_none(),
        "a typed point on no object writes no association"
    );
}

#[test]
fn snapped_association_round_trips_through_dxf_in_autocad_form() {
    let (mut app, _first, corner) = fixture();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    snapped_point(
        &mut app,
        snap_hit(corner, SnapType::Endpoint, DVec3::new(200.0, 0.0, 0.0)),
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(120.0, -30.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, -60.0, 0.0))));
    let dimension = new_dimension(&app, &before);

    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let document = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let association = document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Associative(object) => match &object.data {
                AssociativeData::DimensionAssociation(association)
                    if association.dimension == dimension =>
                {
                    Some(association.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("DIMASSOC survives the DXF round trip");
    let reference = &association.references[0][0];
    assert_eq!(reference.xrefs, vec![corner]);
    assert_eq!(
        (
            reference.osnap_type,
            reference.main_subent_type,
            reference.main_gs_marker
        ),
        (13, 2, 0)
    );
    assert_eq!(reference.osnap_distance, 0.0);
    assert_eq!(association.associativity, 1);
}

fn vector_dvec(v: Vector3) -> DVec3 {
    DVec3::new(v.x, v.y, v.z)
}

/// The two definition points of a linear or aligned dimension.
fn linear_points(app: &OpenCADStudio, dimension: Handle) -> (DVec3, DVec3) {
    match app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(dimension)
    {
        Some(EntityType::Dimension(Dimension::Linear(linear))) => (
            vector_dvec(linear.first_point),
            vector_dvec(linear.second_point),
        ),
        Some(EntityType::Dimension(Dimension::Aligned(aligned))) => (
            vector_dvec(aligned.first_point),
            vector_dvec(aligned.second_point),
        ),
        _ => panic!("linear or aligned dimension expected"),
    }
}

/// `fixture` plus `far`, a line from the corner's far end to (400,150), so a
/// continued dimension has a third object to snap to.
fn chain_fixture() -> (OpenCADStudio, Handle, Handle, Handle) {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let far = app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(200.0, 150.0, 0.0),
            Vector3::new(400.0, 150.0, 0.0),
        )));
    (app, first, corner, far)
}

/// A horizontal DIMLINEAR from the start of `first` to the start of `corner`.
fn base_linear(app: &mut OpenCADStudio, first: Handle, corner: Handle) -> Handle {
    let before = dimension_handles(app);
    succeeds(app, |a| a.dispatch_command("DIMLINEAR"));
    snapped_point(
        app,
        snap_hit(first, SnapType::Endpoint, DVec3::new(0.0, 0.0, 0.0)),
    );
    snapped_point(
        app,
        snap_hit(corner, SnapType::Endpoint, DVec3::new(200.0, 0.0, 0.0)),
    );
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, -40.0, 0.0))));
    new_dimension(app, &before)
}

#[test]
fn linear_snapped_corner_binds_to_the_line_it_was_snapped_on() {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let dimension = base_linear(&mut app, first, corner);
    let association = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("snapped points are associative");
    assert_eq!(association.references[0][0].xrefs, vec![first]);
    assert_eq!(association.references[1][0].xrefs, vec![corner]);
    assert_eq!(association.references[1][0].osnap_type, 13);
    // The first point is bound to the start of `first`, so it follows that line.
    translate_line(&mut app, first, DVec3::new(0.0, 50.0, 0.0));
    assert_close(linear_points(&app, dimension).0, DVec3::new(0.0, 50.0, 0.0));
    assert_close(
        linear_points(&app, dimension).1,
        DVec3::new(200.0, 0.0, 0.0),
    );
    translate_line(&mut app, corner, DVec3::new(0.0, 30.0, 0.0));
    assert_close(
        linear_points(&app, dimension).1,
        DVec3::new(200.0, 30.0, 0.0),
    );
}

#[test]
fn continued_dimension_inherits_the_previous_point_and_binds_its_new_one() {
    let (mut app, first, corner, far) = chain_fixture();
    let i = app.active_tab;
    let base = base_linear(&mut app, first, corner);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
    snapped_point(
        &mut app,
        snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)),
    );
    let continued = new_dimension(&app, &before);

    let base_association = app.tabs[i].scene.dimension_association(base).expect("base");
    let association = app.tabs[i]
        .scene
        .dimension_association(continued)
        .expect("continued dimension is associative");
    // The first point is the base's second point, inherited from its record.
    assert_eq!(
        association.references[0][0].xrefs,
        base_association.references[1][0].xrefs
    );
    assert_eq!(association.references[0][0].xrefs, vec![corner]);
    // The second point is the snap this step took on the far line's end.
    assert_eq!(association.references[1][0].xrefs, vec![far]);
    assert_eq!(association.references[1][0].osnap_type, 1);
    assert_eq!(association.references[1][0].main_gs_marker, 0);
    assert!(association.references[2].is_empty() && association.references[3].is_empty());

    // Moving the shared corner moves the continued dimension's first point.
    translate_line(&mut app, corner, DVec3::new(0.0, 30.0, 0.0));
    assert_close(
        linear_points(&app, continued).0,
        DVec3::new(200.0, 30.0, 0.0),
    );
    // Moving the far line moves only the second point.
    translate_line(&mut app, far, DVec3::new(50.0, 0.0, 0.0));
    let (start, end) = linear_points(&app, continued);
    assert_close(end, DVec3::new(450.0, 150.0, 0.0));
    assert_close(start, DVec3::new(200.0, 30.0, 0.0));
}

#[test]
fn baseline_dimension_keeps_the_base_origin_and_binds_its_new_point() {
    let (mut app, first, corner, far) = chain_fixture();
    let i = app.active_tab;
    let base = base_linear(&mut app, first, corner);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMBASELINE"));
    snapped_point(
        &mut app,
        snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)),
    );
    let baseline = new_dimension(&app, &before);

    let base_association = app.tabs[i].scene.dimension_association(base).expect("base");
    let association = app.tabs[i]
        .scene
        .dimension_association(baseline)
        .expect("baseline dimension is associative");
    assert_eq!(
        association.references[0][0].xrefs,
        base_association.references[0][0].xrefs
    );
    assert_eq!(association.references[0][0].xrefs, vec![first]);
    assert_eq!(association.references[1][0].xrefs, vec![far]);

    // The shared origin follows the base's first line.
    translate_line(&mut app, first, DVec3::new(0.0, 20.0, 0.0));
    assert_close(linear_points(&app, baseline).0, DVec3::new(0.0, 20.0, 0.0));
    assert_close(linear_points(&app, base).0, DVec3::new(0.0, 20.0, 0.0));
}

#[test]
fn source_removed_by_entity_replay_reports_the_dimension_association_loss() {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let dimension = base_linear(&mut app, first, corner);
    assert!(app.tabs[i].scene.take_association_losses().dimensions.is_empty());
    let before = app.tabs[i].scene.document.get_entity_arc(first);
    let changes = app.tabs[i].scene.apply_entity_delta(&[(first, before, None)], false);
    assert!(app.tabs[i].scene.document.get_entity(first).is_none());
    app.tabs[i].scene.bump_entities(&changes);
    assert!(app.tabs[i].scene.take_association_losses().dimensions.contains(&dimension));
}

#[test]
fn loaded_dimension_tracks_sources_without_association_reactors() {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let dimension = base_linear(&mut app, first, corner);
    for handle in [first, corner] {
        app.tabs[i].scene.document.get_entity_mut(handle).unwrap().common_mut().reactors.clear();
    }
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document).write_to_vec().unwrap();
    app.tabs[i].scene.document = crate::io::load_bytes("missing_dimension_reactors.dxf", bytes).unwrap();
    for handle in [first, corner] {
        assert!(app.tabs[i].scene.document.get_entity(handle).unwrap().common().reactors.is_empty());
    }
    assert!(app.tabs[i].scene.dimension_association(dimension).is_some());
    translate_line(&mut app, corner, DVec3::new(0.0, 30.0, 0.0));
    // The source's start moves from (200,0) to (200,30), so the second origin follows it.
    assert_close(linear_points(&app, dimension).1, DVec3::new(200.0, 30.0, 0.0));
}

#[test]
fn continue_select_older_dimension_inherits_the_extension_nearer_the_pick() {
    for (pick, inherited, expected) in [
        (DVec3::new(0.0, -40.0, 0.0), 0, DVec3::ZERO),
        (DVec3::new(200.0, -40.0, 0.0), 1, DVec3::new(200.0, 0.0, 0.0)),
    ] {
        let (mut app, first, corner, far) = chain_fixture();
        let i = app.active_tab;
        let older = base_linear(&mut app, first, corner);
        // A later dimension must not supply the inherited association after Select.
        succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(500.0, 0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(600.0, 0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(550.0, -80.0, 0.0))));
        let before = dimension_handles(&app);
        succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".into())));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(older, pick)));
        snapped_point(&mut app, snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)));
        let continued = new_dimension(&app, &before);
        assert_close(linear_points(&app, continued).0, expected);
        let source = app.tabs[i].scene.dimension_association(older).unwrap();
        let association = app.tabs[i].scene.dimension_association(continued).unwrap();
        assert_eq!(association.references[0], source.references[inherited]);
        assert_eq!(association.references[1][0].xrefs, vec![far]);
    }
}

#[test]
fn angular_chains_associate_the_vertex_of_extended_base_lines() {
    for (command, second_extension) in [
        ("DIMCONTINUE", false), ("DIMCONTINUE", true),
        ("DIMBASELINE", false), ("DIMBASELINE", true),
    ] {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let first = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(10.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0),
        )));
        let second = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 10.0, 0.0), Vector3::new(0.0, 100.0, 0.0),
        )));
        let before = dimension_handles(&app);
        succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(first, DVec3::new(50.0, 0.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(second, DVec3::new(0.0, 50.0, 0.0))));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(20.0, 20.0, 0.0))));
        let base = new_dimension(&app, &before);
        let before = dimension_handles(&app);
        succeeds(&mut app, |a| a.dispatch_command(command));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".into())));
        let pick = if second_extension { DVec3::new(0.0, 50.0, 0.0) } else { DVec3::new(50.0, 0.0, 0.0) };
        succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, pick)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(-50.0, 50.0, 0.0))));
        let dimension = new_dimension(&app, &before);
        let vertex_slot = if command == "DIMBASELINE" && second_extension { 0 } else { 2 };
        assert!(!app.tabs[i].scene.dimension_association(dimension).unwrap().references[vertex_slot].is_empty());
        move_dimension_sources(&mut app, vec![first, second], DVec3::new(20.0, 30.0, 0.0));
        let Some(EntityType::Dimension(Dimension::Angular2Ln(angular))) = app.tabs[i].scene.document.get_entity(dimension) else {
            panic!("two-line angular dimension expected")
        };
        // The extended base lines cross at (0,0); translating them by (20,30)
        // moves the vertex to (20,30). The new ray to (-50,50) is (-70,20).
        let vertex = if vertex_slot == 0 { angular.first_point } else { angular.angle_vertex };
        assert_close(vector_dvec(vertex), DVec3::new(20.0, 30.0, 0.0));
        // The selected fixed ray is +X (0 degrees) or +Y (90 degrees).
        let expected = 20.0_f64.atan2(-70.0).to_degrees() - if second_extension { 90.0 } else { 0.0 };
        assert!((angular.measurement_degrees() - expected).abs() < 1e-9);
    }
}

fn move_dimension_sources(app: &mut OpenCADStudio, handles: Vec<Handle>, offset: DVec3) {
    succeeds(app, |a| a.dispatch_command("MOVE"));
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
    succeeds(app, |a| a.feed_command(StepInput::Enter));
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    succeeds(app, |a| a.feed_command(StepInput::Point(offset)));
}

#[test]
fn moving_associative_angular_sources_carries_the_placed_arc() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let first = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO, Vector3::new(100.0, 0.0, 0.0),
    )));
    let second = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO, Vector3::new(0.0, 100.0, 0.0),
    )));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    snapped_point(&mut app, snap_hit(first, SnapType::Endpoint, DVec3::ZERO));
    snapped_point(&mut app, snap_hit(first, SnapType::Endpoint, DVec3::X * 100.0));
    snapped_point(&mut app, snap_hit(second, SnapType::Endpoint, DVec3::Y * 100.0));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(40.0, 30.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    let Some(EntityType::Dimension(Dimension::Angular3Pt(old))) = app.tabs[i].scene.document.get_entity(dimension).cloned() else {
        panic!("angular dimension expected")
    };
    move_dimension_sources(&mut app, vec![first, second], DVec3::new(50.0, 30.0, 0.0));
    let Some(EntityType::Dimension(Dimension::Angular3Pt(new))) = app.tabs[i].scene.document.get_entity(dimension) else {
        panic!("angular dimension expected")
    };
    // Translating both rays by (50,30) translates the arc by (50,30), keeping sqrt(40^2 + 30^2) = 50.
    assert_close(vector_dvec(new.definition_point), vector_dvec(old.definition_point) + DVec3::new(50.0, 30.0, 0.0));
    assert!((new.definition_point.distance(&new.angle_vertex) - 50.0).abs() < 1e-9);
}

#[test]
fn rotating_associative_aligned_source_keeps_the_placed_offset() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    let line = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO, Vector3::new(100.0, 0.0, 0.0),
    )));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    snapped_point(&mut app, snap_hit(line, SnapType::Endpoint, DVec3::ZERO));
    snapped_point(&mut app, snap_hit(line, SnapType::Endpoint, DVec3::X * 100.0));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(100.0, 20.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    succeeds(&mut app, |a| a.dispatch_command("ROTATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![line])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::ZERO)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("90".into())));
    let Some(EntityType::Dimension(Dimension::Aligned(aligned))) = app.tabs[i].scene.document.get_entity(dimension) else {
        panic!("aligned dimension expected")
    };
    // A +90 degree rotation sends the line's +Y offset 20 to -X, so (100,20) -> (-20,100).
    assert_close(vector_dvec(aligned.definition_point), DVec3::new(-20.0, 100.0, 0.0));
}

#[test]
fn ordinate_binds_the_feature_point_it_was_snapped_on() {
    let (mut app, first, corner) = fixture();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMORDINATE"));
    snapped_point(
        &mut app,
        snap_hit(corner, SnapType::Endpoint, DVec3::new(200.0, 0.0, 0.0)),
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(250.0, -60.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    let association = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("the snapped feature point is associative");
    // AutoCAD stores the ordinate's feature in slot 1 (probe t5c1-dim-o1).
    assert_eq!(association.references[1][0].xrefs, vec![corner]);
    assert_eq!(association.references[1][0].osnap_type, 13);

    // The other line at the origin does not move the ordinate.
    translate_line(&mut app, first, DVec3::new(0.0, 50.0, 0.0));
    let Some(EntityType::Dimension(Dimension::Ordinate(ordinate))) =
        app.tabs[i].scene.document.get_entity(dimension).cloned()
    else {
        panic!("ordinate expected")
    };
    assert_close(
        vector_dvec(ordinate.feature_location),
        DVec3::new(200.0, 0.0, 0.0),
    );
    translate_line(&mut app, corner, DVec3::new(0.0, 30.0, 0.0));
    let Some(EntityType::Dimension(Dimension::Ordinate(ordinate))) =
        app.tabs[i].scene.document.get_entity(dimension).cloned()
    else {
        panic!("ordinate expected")
    };
    assert_close(
        vector_dvec(ordinate.feature_location),
        DVec3::new(200.0, 30.0, 0.0),
    );
}

#[test]
fn three_point_angular_binds_each_snapped_point() {
    let (mut app, first, corner, far) = chain_fixture();
    let i = app.active_tab;
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    snapped_point(
        &mut app,
        snap_hit(corner, SnapType::Endpoint, DVec3::new(200.0, 0.0, 0.0)),
    );
    snapped_point(
        &mut app,
        snap_hit(first, SnapType::Endpoint, DVec3::new(0.0, 0.0, 0.0)),
    );
    snapped_point(
        &mut app,
        snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)),
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(200.0, -100.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    let association = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("snapped angular points are associative");
    // AutoCAD's slot order: first endpoint, second endpoint, vertex (probe t5c1-dim-a3).
    assert_eq!(association.references[2][0].xrefs, vec![corner], "vertex");
    assert_eq!(association.references[0][0].xrefs, vec![first], "first ray");
    assert_eq!(association.references[1][0].xrefs, vec![far], "second ray");

    translate_line(&mut app, far, DVec3::new(0.0, 50.0, 0.0));
    let Some(EntityType::Dimension(Dimension::Angular3Pt(angular))) =
        app.tabs[i].scene.document.get_entity(dimension).cloned()
    else {
        panic!("three-point angular expected")
    };
    assert_close(
        vector_dvec(angular.second_point),
        DVec3::new(400.0, 200.0, 0.0),
    );
    assert_close(vector_dvec(angular.first_point), DVec3::ZERO);
    assert_round_trips(&app, dimension);
}

fn circle_at(app: &mut OpenCADStudio, centre: Vector3, radius: f64) -> Handle {
    let mut circle = Circle::new();
    circle.center = centre;
    circle.radius = radius;
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Circle(circle))
}

fn set_circle(app: &mut OpenCADStudio, handle: Handle, centre: Vector3, radius: f64) {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.common.handle = handle;
    circle.center = centre;
    circle.radius = radius;
    assert!(app.tabs[i].scene.update_entity(EntityType::Circle(circle)));
}

/// A radial dimension picked on `object` at `pick`, placed at `location`.
fn radial_dim(
    app: &mut OpenCADStudio,
    command: &str,
    object: Handle,
    pick: DVec3,
    location: DVec3,
) -> Handle {
    let before = dimension_handles(app);
    succeeds(app, |a| a.dispatch_command(command));
    succeeds(app, |a| a.feed_command(StepInput::EntityPick(object, pick)));
    succeeds(app, |a| a.feed_command(StepInput::Point(location)));
    new_dimension(app, &before)
}

/// The centre and the chord point of a radius or diameter dimension.
fn radial_centre_and_chord(app: &OpenCADStudio, dimension: Handle) -> (DVec3, DVec3) {
    match app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(dimension)
    {
        Some(EntityType::Dimension(Dimension::Radius(radius))) => (
            vector_dvec(radius.angle_vertex),
            vector_dvec(radius.definition_point),
        ),
        Some(EntityType::Dimension(Dimension::Diameter(diameter))) => (
            vector_dvec(diameter.center()),
            vector_dvec(diameter.angle_vertex),
        ),
        _ => panic!("radius or diameter expected"),
    }
}

fn assert_centre_reference(app: &OpenCADStudio, dimension: Handle, object: Handle) {
    let association = app.tabs[app.active_tab]
        .scene
        .dimension_association(dimension)
        .expect("a radial dimension is associative");
    let reference = &association.references[1][0];
    assert_eq!(reference.xrefs, vec![object]);
    // AutoCAD: the circle or arc centre, subentity 2, gs marker 0, parameter 0.
    assert_eq!(reference.osnap_type, 3);
    assert_eq!(reference.main_subent_type, 2);
    assert_eq!(reference.main_gs_marker, 0);
    assert_eq!(reference.osnap_distance, 0.0);
}

/// The chord keeps its direction from the centre, at the circle's current radius.
fn assert_chord_on_circle(
    centre: DVec3,
    chord: DVec3,
    old_centre: DVec3,
    old_chord: DVec3,
    radius: f64,
) {
    let direction = (chord - centre).normalize();
    let old_direction = (old_chord - old_centre).normalize();
    assert!(
        (direction - old_direction).length() < 1e-9,
        "{direction:?} vs {old_direction:?}"
    );
    assert!(((chord - centre).length() - radius).abs() < 1e-9);
}

#[test]
fn radius_references_the_circle_centre_and_follows_move_and_resize() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let circle = circle_at(&mut app, Vector3::new(400.0, 100.0, 0.0), 50.0);
    let dimension = radial_dim(
        &mut app,
        "DIMRADIUS",
        circle,
        DVec3::new(400.0, 150.0, 0.0),
        DVec3::new(480.0, 220.0, 0.0),
    );
    assert_centre_reference(&app, dimension, circle);
    let (centre, chord) = radial_centre_and_chord(&app, dimension);
    assert_close(centre, DVec3::new(400.0, 100.0, 0.0));

    // Moved: the centre and the chord point move together.
    set_circle(&mut app, circle, Vector3::new(500.0, 100.0, 0.0), 50.0);
    let (centre_moved, chord_moved) = radial_centre_and_chord(&app, dimension);
    assert_close(centre_moved, DVec3::new(500.0, 100.0, 0.0));
    assert_close(chord_moved, chord + DVec3::new(100.0, 0.0, 0.0));

    // Resized about its centre: the chord stays in its direction at the new radius.
    set_circle(&mut app, circle, Vector3::new(500.0, 100.0, 0.0), 100.0);
    let (centre_resized, chord_resized) = radial_centre_and_chord(&app, dimension);
    assert_chord_on_circle(
        centre_resized,
        chord_resized,
        centre_moved,
        chord_moved,
        100.0,
    );
    let Some(EntityType::Dimension(Dimension::Radius(radius))) = app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(dimension)
        .cloned()
    else {
        panic!("radius expected")
    };
    assert!((radius.measurement() - 100.0).abs() < 1e-9);
    assert_round_trips(&app, dimension);
}

#[test]
fn diameter_references_the_circle_centre_and_follows_move_and_resize() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let circle = circle_at(&mut app, Vector3::new(400.0, 100.0, 0.0), 50.0);
    let dimension = radial_dim(
        &mut app,
        "DIMDIAMETER",
        circle,
        DVec3::new(400.0, 150.0, 0.0),
        DVec3::new(560.0, 40.0, 0.0),
    );
    assert_centre_reference(&app, dimension, circle);
    let (centre, chord) = radial_centre_and_chord(&app, dimension);
    set_circle(&mut app, circle, Vector3::new(500.0, 100.0, 0.0), 50.0);
    let (centre_moved, chord_moved) = radial_centre_and_chord(&app, dimension);
    assert_close(centre_moved, centre + DVec3::new(100.0, 0.0, 0.0));
    assert_close(chord_moved, chord + DVec3::new(100.0, 0.0, 0.0));
    set_circle(&mut app, circle, Vector3::new(500.0, 100.0, 0.0), 100.0);
    let (centre_resized, chord_resized) = radial_centre_and_chord(&app, dimension);
    assert_chord_on_circle(
        centre_resized,
        chord_resized,
        centre_moved,
        chord_moved,
        100.0,
    );
    assert_round_trips(&app, dimension);
}

#[test]
fn radius_on_an_arc_references_the_arc_centre() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let mut arc = Arc::new();
    arc.center = Vector3::new(400.0, 100.0, 0.0);
    arc.radius = 50.0;
    arc.start_angle = 0.0;
    arc.end_angle = std::f64::consts::PI;
    let object = app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Arc(arc));
    let dimension = radial_dim(
        &mut app,
        "DIMRADIUS",
        object,
        DVec3::new(400.0, 150.0, 0.0),
        DVec3::new(480.0, 220.0, 0.0),
    );
    assert_centre_reference(&app, dimension, object);
    assert_round_trips(&app, dimension);
}

#[test]
fn linear_continue_and_baseline_chains_round_trip_through_dxf() {
    let (mut app, first, corner, far) = chain_fixture();
    let i = app.active_tab;
    let base = base_linear(&mut app, first, corner);
    assert_round_trips(&app, base);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
    snapped_point(
        &mut app,
        snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)),
    );
    let continued = new_dimension(&app, &before);
    assert_round_trips(&app, continued);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMBASELINE"));
    snapped_point(
        &mut app,
        snap_hit(far, SnapType::Endpoint, DVec3::new(400.0, 150.0, 0.0)),
    );
    let baseline = new_dimension(&app, &before);
    assert_round_trips(&app, baseline);
    assert!(app.tabs[i].scene.dimension_association(baseline).is_some());
}

#[test]
fn ordinate_round_trips_through_dxf() {
    let (mut app, _first, corner) = fixture();
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMORDINATE"));
    snapped_point(
        &mut app,
        snap_hit(corner, SnapType::Endpoint, DVec3::new(200.0, 0.0, 0.0)),
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(250.0, -60.0, 0.0))));
    let dimension = new_dimension(&app, &before);
    assert_round_trips(&app, dimension);
}

/// The association of `dimension`, written to DXF and read back, matches the
/// one TYREX holds: same slots, objects, osnap codes, subentities and parameters.
fn assert_round_trips(app: &OpenCADStudio, dimension: Handle) {
    let i = app.active_tab;
    let original = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("associative before the DXF write")
        .clone();
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let document = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let read = document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Associative(object) => match &object.data {
                AssociativeData::DimensionAssociation(association)
                    if association.dimension == dimension =>
                {
                    Some(association.clone())
                }
                _ => None,
            },
            _ => None,
        })
        .expect("DIMASSOC survives the DXF round trip");
    assert_eq!(read.associativity, original.associativity);
    for slot in 0..4 {
        assert_eq!(
            read.references[slot].len(),
            original.references[slot].len(),
            "slot {slot} count"
        );
        for (read, original) in read.references[slot]
            .iter()
            .zip(original.references[slot].iter())
        {
            assert_eq!(read.osnap_type, original.osnap_type, "slot {slot} osnap");
            assert_eq!(read.xrefs, original.xrefs, "slot {slot} objects");
            assert_eq!(
                read.main_subent_type, original.main_subent_type,
                "slot {slot} subentity"
            );
            assert_eq!(
                read.main_gs_marker, original.main_gs_marker,
                "slot {slot} gs marker"
            );
            assert!(
                (read.osnap_distance - original.osnap_distance).abs() < 1e-9,
                "slot {slot} parameter"
            );
        }
    }
}
