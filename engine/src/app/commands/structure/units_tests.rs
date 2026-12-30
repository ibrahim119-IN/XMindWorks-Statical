//! Drawing units through the structural command prompt and SetDrawingUnits.

use codec::{CadDocument, EntityType, Handle};

use crate::app::test_outcome::{refused, succeeds};
use crate::app::{Message, OpenCADStudio};
use crate::structural::{PieceKind, StructKind, StructRecord};

fn fresh_app(insunits: i16) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = insunits;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn line(app: &mut OpenCADStudio, text: &str) {
    succeeds(app, |app| app.update(Message::CommandInput(text.to_owned())));
    succeeds(app, |app| app.update(Message::CommandSubmit));
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt()
}

fn objects(app: &OpenCADStudio) -> Vec<EntityType> {
    let mut entities: Vec<_> = doc(app).entities().cloned().collect();
    entities.sort_by_key(|entity| entity.common().handle.value());
    // A rebuilt column definition outline keeps its path IDs and their allocation floor
    // across undo (history.rs), so they are not part of the comparison.
    for entity in &mut entities {
        entity
            .common_mut()
            .extended_data
            .remove_record(codec::entities::PATH_ID_XDATA_APPLICATION);
        if let EntityType::LwPolyline(poly) = entity {
            poly.vertices.iter_mut().for_each(|vertex| vertex.vertex_id = 0);
        }
    }
    entities
}

fn columns(app: &OpenCADStudio) -> Vec<Handle> {
    doc(app).entities().filter_map(|entity| {
        matches!(StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. }))))
            .then_some(entity.common().handle)
    }).collect()
}

fn assert_column(app: &OpenCADStudio, handle: Handle, centre: (f64, f64), width: f64, depth: f64) {
    let poly = crate::modules::structure::column::test_support::outline(doc(app), handle);
    let xs: Vec<_> = poly.vertices.iter().map(|v| v.location.x).collect();
    let ys: Vec<_> = poly.vertices.iter().map(|v| v.location.y).collect();
    let min_x = xs.iter().copied().fold(f64::INFINITY, f64::min);
    let max_x = xs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    let min_y = ys.iter().copied().fold(f64::INFINITY, f64::min);
    let max_y = ys.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    // Rectangle width/depth are max-min; centre is the midpoint of each range.
    assert!((max_x - min_x - width).abs() < 1e-9);
    assert!((max_y - min_y - depth).abs() < 1e-9);
    assert!(((min_x + max_x) / 2.0 - centre.0).abs() < 1e-9);
    assert!(((min_y + max_y) / 2.0 - centre.1).abs() < 1e-9);
}

#[test]
fn column_units_prompt_defaults_to_metres_and_units_and_column_undo_separately() {
    let mut app = fresh_app(1);
    line(&mut app, "COLUMN");
    assert_eq!(prompt(&app), format!(
        "Drawing units are {}; structural sizes need metric units. Drawing units [Metres/Centimetres/Millimetres] <Metres>:",
        crate::modules::draw::units::label(1)
    ));
    assert_eq!(doc(&app).header.insertion_units, 1);
    assert!(columns(&app).is_empty());
    line(&mut app, "");
    assert_eq!(doc(&app).header.insertion_units, 6);
    assert!(prompt(&app).starts_with("Column"));
    for text in ["30x60", "10,10", ""] {
        line(&mut app, text);
    }
    // 30 cm / 100 = 0.30 m; 60 cm / 100 = 0.60 m.
    assert_column(&app, columns(&app)[0], (10.0, 10.0), 0.30, 0.60);
    succeeds(&mut app, |app| app.update(Message::Undo));
    assert!(columns(&app).is_empty());
    assert_eq!(doc(&app).header.insertion_units, 6);
    succeeds(&mut app, |app| app.update(Message::Undo));
    assert_eq!(doc(&app).header.insertion_units, 1);
}

#[test]
fn column_units_prompt_accepts_mm_reprompts_invalid_text_and_escape_changes_nothing() {
    let mut app = fresh_app(1);
    line(&mut app, "COLUMN");
    succeeds(&mut app, |app| app.update(Message::CommandInput("inches".to_owned())));
    refused(&mut app, "Choose Metres, Centimetres or Millimetres.", |app| app.update(Message::CommandSubmit));
    assert_eq!(doc(&app).header.insertion_units, 1);
    assert!(prompt(&app).contains("<Metres>"));
    line(&mut app, "mM");
    assert_eq!(doc(&app).header.insertion_units, 4);
    for text in ["30x60", "10,10", ""] {
        line(&mut app, text);
    }
    // 1 cm = 10 mm: 30x60 cm is 300x600 mm.
    assert_column(&app, columns(&app)[0], (10.0, 10.0), 300.0, 600.0);

    for tool in ["COLUMN", "BEAM", "WALL", "SLAB", "OPENING", "ETABSOUT", "STRUCTCHECK"] {
        let mut app = fresh_app(1);
        let i = app.active_tab;
        let before = objects(&app);
        let revision = app.tabs[i].edit_revision;
        let undo = app.tabs[i].history.undo_stack.len();
        line(&mut app, tool);
        assert!(prompt(&app).contains("Drawing units [Metres/Centimetres/Millimetres]"), "{tool}");
        succeeds(&mut app, |app| app.update(Message::CommandEscape));
        assert_eq!(doc(&app).header.insertion_units, 1);
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(objects(&app), before);
        assert_eq!(app.tabs[i].edit_revision, revision);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    }
}

#[test]
fn set_drawing_units_rebuilds_columns_beam_and_picked_slab_and_undo_restores_all() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    // Keep the numerical bay coordinates on a 6000x4000 rectangle (6x4 times
    // 1000), so both the metre and millimetre drawings have room for the band.
    for text in [
        "COLUMN",
        "30x60",
        "0,0",
        "6000,0",
        "6000,4000",
        "0,4000",
        "",
    ] {
        line(&mut app, text);
    }
    let column = columns(&app)[0];
    for (a, b) in [
        ("0,0", "6000,0"),
        ("6000,0", "6000,4000"),
        ("6000,4000", "0,4000"),
        ("0,4000", "0,0"),
    ] {
        for text in ["BEAM", "25x70", a, b, "", ""] {
            line(&mut app, text);
        }
    }
    for text in ["SLAB", "P", "3000,2000", "", ""] {
        line(&mut app, text);
    }
    let before = objects(&app);
    let undo = app.tabs[i].history.undo_stack.len();
    succeeds(&mut app, |app| app.update(Message::SetDrawingUnits(4)));
    assert_eq!(doc(&app).header.insertion_units, 4);
    assert_column(&app, column, (0.0, 0.0), 300.0, 600.0);
    for entity in doc(&app).entities() {
        if let EntityType::MLine(beam) = entity {
            // 25 cm * 10 = 250 mm. Vertices keep their coordinate numbers.
            assert_eq!(beam.scale_factor, 250.0);
            let old = before
                .iter()
                .find(|old| old.common().handle == beam.common.handle)
                .unwrap();
            let EntityType::MLine(old) = old else {
                panic!("the old beam");
            };
            assert_eq!(
                beam.vertices.iter().map(|v| v.position).collect::<Vec<_>>(),
                old.vertices.iter().map(|v| v.position).collect::<Vec<_>>()
            );
        }
    }
    let bands: Vec<_> = doc(&app)
        .entities()
        .filter_map(|entity| {
            if !matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::SolidBand,
                    ..
                }))
            ) {
                return None;
            }
            match entity {
                EntityType::LwPolyline(poly) => Some(poly),
                _ => None,
            }
        })
        .collect();
    assert_eq!(bands.len(), 1);
    // A 25 cm dropped beam: 250/2 + 30*10 = 125 + 300 = 425 mm.
    // The opposite edges are 6000-425=5575 and 4000-425=3575.
    // The 300x600 mm columns keep their centres' coordinate numbers, like the
    // beam vertices. They sit on the dropped beams, so they take no band of their
    // own (the engineer's rule, 2026-11-20): their raw half-sizes (150,300) stay
    // inside the 425 mm beam cut, and the band is the straight rectangle with no
    // step at any corner.
    let mut corners: Vec<_> = bands[0]
        .vertices
        .iter()
        .map(|v| (v.location.x, v.location.y))
        .collect();
    corners.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let expected = [
        (425.0, 425.0), (425.0, 3575.0), (5575.0, 425.0), (5575.0, 3575.0),
    ];
    assert_eq!(corners.len(), expected.len());
    for (actual, expected) in corners.iter().zip(expected) {
        assert!((actual.0 - expected.0).abs() < 1e-9 && (actual.1 - expected.1).abs() < 1e-9);
    }
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    succeeds(&mut app, |app| app.update(Message::Undo));
    assert_eq!(doc(&app).header.insertion_units, 6);
    assert_eq!(objects(&app), before);
}

#[test]
fn corrupt_structural_record_refuses_units_change_and_prompt_resume_without_any_edit() {
    let mut app = fresh_app(6);
    for text in ["COLUMN", "10,10", ""] { line(&mut app, text); }
    let i = app.active_tab;
    let handle = columns(&app)[0];
    let entity = app.tabs[i].scene.document.get_entity_mut(handle).unwrap();
    let mut payload = entity.common().extended_data.get_record(crate::structural::APP_NAME).unwrap().clone();
    payload.values.pop();
    entity.common_mut().extended_data.upsert_record(payload);
    let before = objects(&app);
    let revision = (app.tabs[i].scene.entity_revision, app.tabs[i].edit_revision);
    let undo = app.tabs[i].history.undo_stack.len();
    let message = format!("The drawing units were not changed: Column {handle}: The structural record is damaged or incomplete.");
    refused(&mut app, &message, |app| app.update(Message::SetDrawingUnits(4)));
    assert_eq!(doc(&app).header.insertion_units, 6);
    assert_eq!(objects(&app), before);
    assert_eq!((app.tabs[i].scene.entity_revision, app.tabs[i].edit_revision), revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);

    app.tabs[i].scene.document.header.insertion_units = 1;
    line(&mut app, "COLUMN");
    refused(&mut app, &message, |app| app.update(Message::CommandSubmit));
    assert_eq!(doc(&app).header.insertion_units, 1);
    assert!(app.tabs[i].active_cmd.is_none());
    assert_eq!(objects(&app), before);
    assert_eq!((app.tabs[i].scene.entity_revision, app.tabs[i].edit_revision), revision);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
}

#[test]
fn set_drawing_units_without_structural_objects_keeps_its_relabel_only_message() {
    let mut app = fresh_app(1);
    for text in ["LINE", "0,0", "10,10", ""] {
        line(&mut app, text);
    }
    let before = objects(&app);
    succeeds(&mut app, |app| app.update(Message::SetDrawingUnits(6)));
    let label = crate::modules::draw::units::label(6);
    assert!(app.command_line.history.iter().any(|entry| entry.text == format!(
        "Drawing unit is now {label}. Geometry unchanged — use DWGUNITS to convert it."
    )));
    assert!(!app.command_line.history.iter().any(|entry| entry.text.starts_with("Structural objects were rebuilt")));
    assert_eq!(objects(&app), before);
    assert_eq!(doc(&app).header.insertion_units, 6);
    succeeds(&mut app, |app| app.update(Message::Undo));
    assert_eq!(doc(&app).header.insertion_units, 1);
}
