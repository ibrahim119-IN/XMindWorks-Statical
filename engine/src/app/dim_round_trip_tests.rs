//! Dimension association records written to DXF and read back (T5-C1). The
//! DIMARC, jogged and radial records are checked against AutoCAD 2027's DIMASSOC
//! objects (probes t4a-r2-a1, t5c1-dim-j2, t4a-p7). Every listed type is also
//! checked for a DXF round trip that keeps each record as it was in memory.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::dim_association_tests::{dimension_handles, new_dimension};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Arc, Circle, Line};
use codec::objects::{AssocDimensionAssociation, AssociativeData, ObjectType};
use codec::types::{Handle, Vector3};
use codec::EntityType;
use glam::DVec3;

fn fresh() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

fn v(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

fn p(x: f64, y: f64) -> DVec3 {
    DVec3::new(x, y, 0.0)
}

fn add_line(app: &mut OpenCADStudio, from: Vector3, to: Vector3) -> Handle {
    app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Line(Line::from_points(from, to)))
}

fn reread(app: &OpenCADStudio) -> codec::CadDocument {
    let bytes = codec::DxfWriter::new(&app.tabs[app.active_tab].scene.document)
        .write_to_vec()
        .expect("write DXF");
    codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF")
}

fn record_of(
    document: &codec::CadDocument,
    dimension: Handle,
) -> Option<AssocDimensionAssociation> {
    document.objects.values().find_map(|object| match object {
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
}

/// The dimension's record in memory and as read back from its DXF, equal slot by slot.
fn assert_dxf_keeps_records(app: &OpenCADStudio, dimension: Handle) -> AssocDimensionAssociation {
    let memory = app.tabs[app.active_tab]
        .scene
        .dimension_association(dimension)
        .expect("the dimension is associative")
        .clone();
    let read = record_of(&reread(app), dimension).expect("DIMASSOC survives the DXF round trip");
    assert_eq!(read.associativity, memory.associativity, "associativity");
    for (slot, (read_slot, memory_slot)) in
        read.references.iter().zip(&memory.references).enumerate()
    {
        assert_eq!(read_slot.len(), memory_slot.len(), "slot {slot} count");
        for (a, b) in read_slot.iter().zip(memory_slot) {
            assert_eq!(a.xrefs, b.xrefs, "slot {slot} xrefs");
            assert_eq!(a.osnap_type, b.osnap_type, "slot {slot} osnap");
            assert_eq!(a.main_subent_type, b.main_subent_type, "slot {slot} subent");
            assert_eq!(a.main_gs_marker, b.main_gs_marker, "slot {slot} marker");
            assert!(
                (a.osnap_distance - b.osnap_distance).abs() < 1e-9,
                "slot {slot} parameter"
            );
        }
    }
    memory
}

/// AutoCAD's record for a slot: the object, the osnap, subentity 2 and marker 0.
fn assert_autocad_slot(
    association: &AssocDimensionAssociation,
    slot: usize,
    object: Handle,
    osnap: u8,
    parameter: f64,
) {
    let references = &association.references[slot];
    assert_eq!(references.len(), 1, "slot {slot} holds one reference");
    let reference = &references[0];
    assert_eq!(reference.xrefs, vec![object], "slot {slot} object");
    assert_eq!(reference.osnap_type, osnap, "slot {slot} osnap");
    assert_eq!(reference.main_subent_type, 2, "slot {slot} subentity");
    assert_eq!(reference.main_gs_marker, 0, "slot {slot} gs marker");
    assert!(
        (reference.osnap_distance - parameter).abs() < 1e-9,
        "slot {slot} parameter {}",
        reference.osnap_distance
    );
}

#[test]
fn dimarc_records_follow_autocad_start_end_centre_with_associativity_seven() {
    // AutoCAD probe t4a-r2-a1: DIMARC on the arc (450,100) (400,150) (350,100),
    // centre (400,100), radius 50, picked at (400,150). Records: START 13 at 0,
    // END 1 at pi, CEN 3 at 0; associativity 7.
    let mut app = fresh();
    let i = app.active_tab;
    let mut arc = Arc::new();
    arc.center = v(400.0, 100.0);
    arc.radius = 50.0;
    arc.start_angle = 0.0;
    arc.end_angle = std::f64::consts::PI;
    let object = app.tabs[i].scene.add_entity(EntityType::Arc(arc));

    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMARC"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(object, p(400.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(450.0, 200.0))));
    let dimension = new_dimension(&app, &before);

    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(memory.associativity, 7);
    assert_autocad_slot(&memory, 0, object, 13, 0.0);
    assert_autocad_slot(&memory, 1, object, 1, std::f64::consts::PI);
    assert_autocad_slot(&memory, 2, object, 3, 0.0);
    assert!(memory.references[3].is_empty());
}

#[test]
fn jogged_radius_records_the_centre_in_slot_one_with_associativity_two() {
    // AutoCAD probe t5c1-dim-j2: DIMJOGGED on the circle (400,100) r50, the centre
    // override at 400,100. The record: CEN 3 at 0 in slot 1; associativity 2.
    let mut app = fresh();
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = v(400.0, 100.0);
    circle.radius = 50.0;
    let object = app.tabs[i].scene.add_entity(EntityType::Circle(circle));

    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMJOGGED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(object, p(400.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(400.0, 100.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(480.0, 220.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(520.0, 170.0))));
    let dimension = new_dimension(&app, &before);

    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(
        memory.associativity, 2,
        "AutoCAD writes 2 for a jogged radius"
    );
    assert!(memory.references[0].is_empty());
    assert_autocad_slot(&memory, 1, object, 3, 0.0);
}

#[test]
fn radius_records_the_centre_in_slot_one_with_associativity_two() {
    // AutoCAD probe t4a-p7: DIMRADIUS on a circle, the centre in slot 1, 90 = 2.
    let mut app = fresh();
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = v(400.0, 100.0);
    circle.radius = 50.0;
    let object = app.tabs[i].scene.add_entity(EntityType::Circle(circle));

    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMRADIUS"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(object, p(400.0, 150.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(480.0, 220.0))));
    let dimension = new_dimension(&app, &before);

    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(memory.associativity, 2);
    assert_autocad_slot(&memory, 1, object, 3, 0.0);
}

#[test]
fn angular_two_lines_keep_four_records_and_round_trip() {
    // AutoCAD probe t5c1-dim-a2: four records, associativity 15.
    let mut app = fresh();
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 0.0));
    let b = add_line(&mut app, v(0.0, 0.0), v(100.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    succeeds(&mut app, |s| s.feed_command(StepInput::EntityPick(a, p(150.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(b, p(50.0, 50.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(60.0, 20.0))));
    let dimension = new_dimension(&app, &before);

    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(memory.associativity, 15, "AutoCAD writes 15 for two lines");
    // AutoCAD (probe t5c1-dim-a2): START 13 and END 1 on each line, subentity 2.
    // AutoCAD stores the second line's ends first; TYREX keeps its first-line-first
    // convention, the geometry is unchanged.
    assert_autocad_slot(&memory, 0, a, 13, 0.0);
    assert_autocad_slot(&memory, 1, a, 1, 1.0);
    assert_autocad_slot(&memory, 2, b, 13, 0.0);
    assert_autocad_slot(&memory, 3, b, 1, 1.0);
    let objects: Vec<Vec<Handle>> = memory
        .references
        .iter()
        .map(|slot| slot.iter().flat_map(|r| r.xrefs.clone()).collect())
        .collect();
    assert_eq!(objects, vec![vec![a], vec![a], vec![b], vec![b]]);
}

#[test]
fn angular_three_points_keep_their_records_and_round_trip() {
    // AutoCAD probe t5c1-dim-a3 writes associativity 7 for three points. The slot
    // order of the points differs from AutoCAD (see the report); this checks the
    // records written are the ones read back.
    let mut app = fresh();
    let a = add_line(&mut app, v(0.0, 0.0), v(100.0, 0.0));
    let b = add_line(&mut app, v(0.0, 0.0), v(0.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMANGULAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 100.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(60.0, 60.0))));
    let dimension = new_dimension(&app, &before);
    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(memory.associativity, 7, "AutoCAD writes 7 for three points");
    // AutoCAD (probe t5c1-dim-a3): first endpoint END 1 on A, second endpoint END 1 on B,
    // the vertex START 13 on B (the later line, where the typed vertex is shared).
    assert_autocad_slot(&memory, 0, a, 1, 1.0);
    assert_autocad_slot(&memory, 1, b, 1, 1.0);
    assert_autocad_slot(&memory, 2, b, 13, 0.0);
}

#[test]
fn rotated_linear_keeps_its_records_through_the_dxf_round_trip() {
    // DIMLINEAR by object pick on a sloped line, the R option at 30 degrees.
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(line, p(100.0, 50.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("30".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, 150.0))));
    let dimension = new_dimension(&app, &before);
    let _ = i;
    let memory = assert_dxf_keeps_records(&app, dimension);
    // AutoCAD probe t5c1-dim-l2-rotated: START 13 then END 1 on the line, 90 = 3.
    assert_eq!(memory.associativity, 3);
    assert_autocad_slot(&memory, 0, line, 13, 0.0);
    assert_autocad_slot(&memory, 1, line, 1, 1.0);
}

#[test]
fn continued_dimension_keeps_its_records_through_the_dxf_round_trip() {
    let mut app = fresh();
    let i = app.active_tab;
    let first = add_line(&mut app, v(0.0, 0.0), v(200.0, 0.0));
    let corner = add_line(&mut app, v(200.0, 0.0), v(200.0, 150.0));
    let far = add_line(&mut app, v(200.0, 150.0), v(400.0, 150.0));
    let _ = (first, corner);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMLINEAR"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, -40.0))));
    let base = new_dimension(&app, &before);
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMCONTINUE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(400.0, 150.0))));
    let continued = new_dimension(&app, &before);
    let _ = (base, far);
    assert!(app.tabs[i].scene.dimension_association(continued).is_some());
    assert_dxf_keeps_records(&app, continued);
}

#[test]
fn ordinate_keeps_its_record_through_the_dxf_round_trip() {
    // AutoCAD probe t5c1-dim-o1: the feature END 1 of the line is in slot 1, 90 = 2.
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMORDINATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 100.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(260.0, 140.0))));
    let dimension = new_dimension(&app, &before);
    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_eq!(
        memory.associativity, 2,
        "AutoCAD writes 2 for an ordinate feature"
    );
    assert!(memory.references[0].is_empty());
    assert_autocad_slot(&memory, 1, line, 1, 1.0);
}

#[test]
fn shared_corner_typed_origins_bind_to_the_line_drawn_last_as_autocad_does() {
    // AutoCAD probe t5c1-dim-c2: the typed corner (200,0) is the END of A and the START
    // of B (drawn later). AutoCAD binds both origins: slot 0 START 13 on A, slot 1 START 13 on B.
    let mut app = fresh();
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 0.0));
    let b = add_line(&mut app, v(200.0, 0.0), v(400.0, 0.0));
    let before = dimension_handles(&app);
    succeeds(&mut app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(200.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(p(100.0, -40.0))));
    let dimension = new_dimension(&app, &before);
    let memory = assert_dxf_keeps_records(&app, dimension);
    assert_autocad_slot(&memory, 0, a, 13, 0.0);
    assert_autocad_slot(&memory, 1, b, 13, 0.0);
}
