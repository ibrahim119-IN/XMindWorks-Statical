//! DIMDISASSOCIATE, DIMREASSOCIATE and DIMINSPECT (T5-C1), driven through the app's
//! own command path: dispatch, the selection gather, typed points, object picks
//! and Enter. Results are read from the drawing, the DXF round trip and the
//! command line, as the person sees them.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::dim_association_tests::{dimension_handles, new_dimension};
use super::OpenCADStudio;
use crate::command::StepInput;
use crate::entities::dim_inspect::{self, DimensionInspection, InspectionShape};
use codec::entities::{Circle, Dimension, Line};
use codec::objects::{AssociativeData, ObjectType};
use codec::types::{Handle, Vector3};
use codec::EntityType;
use glam::DVec3;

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

fn v(x: f64, y: f64) -> Vector3 {
    Vector3::new(x, y, 0.0)
}

fn p(x: f64, y: f64) -> DVec3 {
    DVec3::new(x, y, 0.0)
}

/// An aligned dimension whose origins are typed on the line `line` (START and END
/// of a line bind as AutoCAD binds them).
fn aligned_on_line(app: &mut OpenCADStudio, line: Handle) -> Handle {
    let before = dimension_handles(app);
    succeeds(app, |a| a.dispatch_command("DIMALIGNED"));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(0.0, 0.0))));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(200.0, 100.0))));
    succeeds(app, |a| a.feed_command(StepInput::Point(p(100.0, 150.0))));
    let dimension = new_dimension(app, &before);
    assert!(
        app.tabs[app.active_tab]
            .scene
            .dimension_association(dimension)
            .is_some_and(|assoc| assoc.references[0].iter().any(|r| r.xrefs == vec![line])),
        "the aligned dimension is bound to the line it measures"
    );
    dimension
}

fn last_message(app: &OpenCADStudio) -> String {
    app.command_line
        .history
        .last()
        .map(|entry| entry.text.clone())
        .unwrap_or_default()
}

fn active(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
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

fn associations_for(document: &codec::CadDocument, dimension: Handle) -> usize {
    document
        .objects
        .values()
        .filter(|object| {
            matches!(
                object,
                ObjectType::Associative(object)
                    if matches!(&object.data, AssociativeData::DimensionAssociation(a) if a.dimension == dimension)
            )
        })
        .count()
}

#[test]
fn dimdisassociate_removes_the_association_and_reports_the_count() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, line);
    assert_eq!(associations_for(&reread(&app), dimension), 1);

    succeeds(&mut app, |a| a.dispatch_command("DIMDISASSOCIATE"));
    assert!(app.tabs[i]
        .active_cmd
        .as_ref()
        .is_some_and(|c| c.prompt().contains("Select objects:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert_eq!(last_message(&app), "1 disassociated.");
    assert!(!active(&app), "the command ends");
    assert!(app.tabs[i].scene.dimension_association(dimension).is_none());
    // The dimension keeps its geometry; only the association is gone.
    assert_eq!(associations_for(&reread(&app), dimension), 0);
}

#[test]
fn dimdisassociate_with_nothing_selected_reports_zero_and_changes_nothing() {
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, line);
    succeeds(&mut app, |a| a.dispatch_command("DIMDISASSOCIATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(last_message(&app), "0 disassociated.");
    assert!(app.tabs[app.active_tab]
        .scene
        .dimension_association(dimension)
        .is_some());
}

#[test]
fn dimreassociate_binds_the_dimension_to_the_picked_line_as_autocad_does() {
    // AutoCAD probe R14: a dimension on line A, reassociated by picking line B at
    // (0,120). Both origins move to the nearer ends of B: (0,0) START and (0,200)
    // END, and both associations are on B.
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, a);
    // Drawn after the dimension, so the typed origin (0,0) was bound to A alone.
    let b = add_line(&mut app, v(0.0, 0.0), v(0.0, 200.0));

    succeeds(&mut app, |a| a.dispatch_command("DIMREASSOCIATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(app.tabs[i].active_cmd.as_ref().is_some_and(|c| c
        .prompt()
        .contains("Specify first extension line origin or [Select object] <next>:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".to_string())));
    assert!(app.tabs[i]
        .active_cmd
        .as_ref()
        .is_some_and(|c| c.prompt().contains("Select object:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(b, p(0.0, 120.0))));

    assert!(!active(&app), "the walk ends after the pick");
    let Some(EntityType::Dimension(Dimension::Aligned(aligned))) =
        app.tabs[i].scene.document.get_entity(dimension).cloned()
    else {
        panic!("aligned dimension expected");
    };
    assert_eq!((aligned.first_point.x, aligned.first_point.y), (0.0, 0.0));
    assert_eq!(
        (aligned.second_point.x, aligned.second_point.y),
        (0.0, 200.0)
    );
    let association = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .expect("associated");
    assert_eq!(association.associativity, 3);
    assert_eq!(association.references[0][0].xrefs, vec![b]);
    assert_eq!(association.references[0][0].osnap_type, 13);
    assert_eq!(association.references[1][0].xrefs, vec![b]);
    assert_eq!(association.references[1][0].osnap_type, 1);
    assert_eq!(associations_for(&reread(&app), dimension), 1);
}

#[test]
fn dimreassociate_enter_through_both_points_keeps_the_association() {
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, a);
    let before = app.tabs[i]
        .scene
        .dimension_association(dimension)
        .map(|x| x.dimension);
    succeeds(&mut app, |a| a.dispatch_command("DIMREASSOCIATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!active(&app));
    assert_eq!(
        app.tabs[i]
            .scene
            .dimension_association(dimension)
            .map(|x| x.dimension),
        before
    );
    assert_eq!(associations_for(&reread(&app), dimension), 1);
}

#[test]
fn dimreassociate_refuses_an_object_that_is_not_a_line() {
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let mut circle = Circle::new();
    circle.center = v(400.0, 0.0);
    circle.radius = 50.0;
    let c = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let dimension = aligned_on_line(&mut app, a);
    succeeds(&mut app, |a| a.dispatch_command("DIMREASSOCIATE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".to_string())));
    refused(&mut app, "DIMREASSOCIATE: only a line can be selected yet.", |a| a.feed_command(StepInput::EntityPick(c, p(450.0, 0.0))));
    let error = app.command_line.last_error.clone().unwrap_or_default();
    assert!(error.contains("only a line can be selected"), "{error}");
    assert!(active(&app), "the command waits for a line");
    assert!(app.tabs[i].scene.dimension_association(dimension).is_some());
}

#[test]
fn diminspect_add_stores_the_inspection_and_remove_reports_the_count() {
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, a);

    // Add: Enter keeps Add, the dimension, Round, no label, rate 50.
    succeeds(&mut app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(app.tabs[i].active_cmd.as_ref().is_some_and(|c| c
        .prompt()
        .contains("Enter shape option [Round/Angular/None] <Round>:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(app.tabs[i]
        .active_cmd
        .as_ref()
        .is_some_and(|c| c.prompt().contains("Enter label data or <None>:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(app.tabs[i]
        .active_cmd
        .as_ref()
        .is_some_and(|c| c.prompt().contains("Enter inspection rate <100%>:")));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("50".to_string())));
    assert!(!active(&app));
    let stored = app.tabs[i]
        .scene
        .document
        .get_entity(dimension)
        .map(|e| dim_inspect::inspection(&e.common().extended_data));
    assert_eq!(
        stored,
        Some(Some(DimensionInspection {
            shape: InspectionShape::Round,
            label: None,
            rate: "50".to_string(),
        }))
    );
    // Round trip: the XDATA record is written and read back as it was.
    let reread_doc = reread(&app);
    let back = reread_doc
        .get_entity(dimension)
        .map(|e| dim_inspect::inspection(&e.common().extended_data));
    assert_eq!(back, stored, "the inspection survives the DXF round trip");

    // Remove: R, the dimension, Enter.
    succeeds(&mut app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(last_message(&app), "1 of inspection removed");
    let cleared = app.tabs[i]
        .scene
        .document
        .get_entity(dimension)
        .map(|e| dim_inspect::inspection(&e.common().extended_data));
    assert_eq!(cleared, Some(None));
}

#[test]
fn diminspect_label_and_rate_are_stored_as_typed() {
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, a);
    succeeds(&mut app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("A".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("INSP-1".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("25%".to_string())));
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .get_entity(dimension)
            .map(|e| dim_inspect::inspection(&e.common().extended_data)),
        Some(Some(DimensionInspection {
            shape: InspectionShape::Angular,
            label: Some("INSP-1".to_string()),
            rate: "25%".to_string(),
        }))
    );
}

#[test]
fn diminspect_refuses_an_unknown_shape_and_a_bad_rate() {
    let mut app = fresh();
    let i = app.active_tab;
    let a = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, a);
    succeeds(&mut app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    refused(&mut app, "Invalid option keyword.", |a| a.feed_command(StepInput::Text("X".to_string())));
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("Invalid option keyword.")
    );
    assert!(active(&app));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("N".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    refused(&mut app, "Invalid inspection rate.", |a| a.feed_command(StepInput::Text("lots".to_string())));
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("Invalid inspection rate.")
    );
    assert!(active(&app));
    assert!(app.tabs[i]
        .scene
        .document
        .get_entity(dimension)
        .is_some_and(|e| dim_inspect::inspection(&e.common().extended_data).is_none()));
}

/// The lines, arcs and texts EXPLODE gives for the dimension `dimension`.
fn exploded(app: &OpenCADStudio, dimension: Handle) -> (usize, usize, Vec<String>) {
    let document = &app.tabs[app.active_tab].scene.document;
    let entity = document.get_entity(dimension).cloned().expect("dimension");
    let parts = crate::modules::draw::modify::explode::explode_entity(&entity, document);
    let lines = parts.iter().filter(|e| matches!(e, EntityType::Line(_))).count();
    let arcs = parts.iter().filter(|e| matches!(e, EntityType::Arc(_))).count();
    let texts = parts
        .iter()
        .filter_map(|e| match e {
            EntityType::Text(t) => Some(t.value.clone()),
            _ => None,
        })
        .collect();
    (lines, arcs, texts)
}

/// DIMINSPECT Add with `shape`, the label INSP-1 and the rate 50, answered at the prompts.
fn add_inspection(app: &mut OpenCADStudio, dimension: Handle, shape: &str, label: &str) {
    succeeds(app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(app, |a| a.feed_command(StepInput::Enter));
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(app, |a| a.feed_command(StepInput::Enter));
    succeeds(app, |a| a.feed_command(StepInput::Text(shape.to_string())));
    succeeds(app, |a| a.feed_command(StepInput::Text(label.to_string())));
    succeeds(app, |a| a.feed_command(StepInput::Text("50".to_string())));
}

#[test]
fn diminspect_draws_the_frame_and_explode_emits_it() {
    let mut app = fresh();
    let i = app.active_tab;
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, line);
    let (base_lines, base_arcs, base_texts) = exploded(&app, dimension);
    assert_eq!(base_arcs, 0);
    assert!(!base_texts.contains(&"INSP-1".to_string()));

    add_inspection(&mut app, dimension, "R", "INSP-1");
    let (lines, arcs, texts) = exploded(&app, dimension);
    // Round: the top and bottom edges, two dividers (label | value | rate), two end arcs.
    assert_eq!(lines, base_lines + 4, "round frame segments");
    assert_eq!(arcs, 2, "round ends");
    assert!(texts.contains(&"INSP-1".to_string()), "label text: {texts:?}");
    assert!(texts.contains(&"50".to_string()), "rate text: {texts:?}");
    assert!(app.tabs[i].scene.document.get_entity(dimension).is_some());
}

#[test]
fn diminspect_angular_ends_are_points_and_none_draws_no_frame() {
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, line);
    let (base_lines, _, _) = exploded(&app, dimension);

    add_inspection(&mut app, dimension, "A", "INSP-1");
    let (lines, arcs, _) = exploded(&app, dimension);
    assert_eq!(arcs, 0, "angular ends are points, not arcs");
    assert_eq!(lines, base_lines + 8, "angular frame segments");

    add_inspection(&mut app, dimension, "N", "INSP-1");
    let (lines_none, arcs_none, texts_none) = exploded(&app, dimension);
    assert_eq!((lines_none, arcs_none), (base_lines, 0));
    assert!(!texts_none.contains(&"INSP-1".to_string()));
}

#[test]
fn diminspect_remove_takes_the_frame_away_again() {
    let mut app = fresh();
    let line = add_line(&mut app, v(0.0, 0.0), v(200.0, 100.0));
    let dimension = aligned_on_line(&mut app, line);
    let (base_lines, base_arcs, base_texts) = exploded(&app, dimension);
    add_inspection(&mut app, dimension, "R", "INSP-1");
    succeeds(&mut app, |a| a.dispatch_command("DIMINSPECT"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![dimension])));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(last_message(&app), "1 of inspection removed");
    assert_eq!(exploded(&app, dimension), (base_lines, base_arcs, base_texts));
}
