//! BEAM through the app's own paths: the command line, the pointer and the
//! document (S1).

use codec::entities::{Line, LwPolyline, LwVertex, MLine};
use codec::objects::ObjectType;
use codec::types::{Color, LineWeight, Transparency, Vector2};
use codec::{DxfVersion, EntityType, Handle};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::modules::structure::beam::STYLE_NAME;
use crate::structural::{BeamKind, ColumnState, StructKind, StructRecord};

const VP: (f32, f32) = (800.0, 600.0);

#[test]
fn beam_preview_equals_commit_for_each_justification_close_and_tee() {
    for justification in ["Zero", "Top", "Bottom"] {
        for case in ["open", "close", "tee"] {
            let mut app = fresh_app(6);
            app.snapper.snap_enabled = false;
            if case == "tee" {
                draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
            }
            let _ = app.run_command_line("BEAM");
            for text in ["J", justification] {
                type_line(&mut app, text);
            }
            let cursor = if case == "tee" {
                type_line(&mut app, "3,4");
                // A 30 cm beam's face is 0.30 / 2 = 0.15 m from its centreline.
                DVec3::new(3.0, if justification == "Zero" { 0.0 } else { 0.15 }, 0.0)
            } else {
                for text in ["0,0", "6,0"] {
                    type_line(&mut app, text);
                }
                if case == "close" {
                    type_line(&mut app, "6,4");
                    DVec3::ZERO
                } else {
                    DVec3::new(6.0, 4.0, 0.0)
                }
            };
            let i = app.active_tab;
            let preview = app
                .dyn_command_preview_wires(i, cursor)
                .into_iter()
                .find(|wire| wire.name == "beam_preview")
                .expect("beam preview");
            if case == "close" {
                type_line(&mut app, "C");
            } else {
                type_line(&mut app, &format!("{},{}", cursor.x, cursor.y));
                type_line(&mut app, "");
            }
            let found = beams(&app);
            let mline = &found.last().expect("committed beam").1;
            let doc = &app.tabs[i].scene.document;
            let style =
                crate::entities::mline::resolved_mline_style(mline, doc).expect("beam style");
            let mut expected = Vec::new();
            for line in crate::entities::mline::mline_lines_with_style(mline, style) {
                if !expected.is_empty() {
                    expected.push([f64::NAN; 3]);
                }
                expected.extend(line.points);
            }
            assert_eq!(
                preview.points.len(),
                expected.len(),
                "{justification} {case}"
            );
            for (index, expected) in expected.into_iter().enumerate() {
                let high = preview.points[index];
                if expected[0].is_nan() {
                    assert!(high[0].is_nan());
                    continue;
                }
                let low = preview.points_low[index];
                for axis in 0..3 {
                    let actual = high[axis] as f64 + low[axis] as f64;
                    assert!(
                        (actual - expected[axis]).abs() < 1e-9,
                        "{justification} {case}"
                    );
                }
            }
        }
    }
}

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

/// Type `text` at the command line and press Enter (an empty line is Enter).
fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// Zoom to the drawing. Only valid while no command runs: a typed command name
/// ends the running one.
fn fit(app: &mut OpenCADStudio) {
    let _ = app.run_command_line("ZOOM EXTENTS");
}

/// Draw one beam (30x70) through the typed `points`, end BEAM, and zoom to the
/// drawing. A new BEAM then starts with the beams already drawn as its targets.
fn draw_beam_then_fit(app: &mut OpenCADStudio, points: &[&str]) {
    let _ = app.run_command_line("BEAM");
    type_line(app, "30x70");
    for point in points {
        type_line(app, point);
    }
    type_line(app, ""); // Enter ends the run
    type_line(app, ""); // Enter at the start ends BEAM
    fit(app);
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

/// Every beam in the drawing: its handle, MLINE and record.
fn beams(app: &OpenCADStudio) -> Vec<(Handle, MLine, StructRecord)> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| {
            let EntityType::MLine(mline) = entity else {
                return None;
            };
            let record = StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten()?;
            matches!(record, StructRecord::Object(StructKind::Beam { .. }))
                .then(|| (entity.common().handle, mline.clone(), record))
        })
        .collect()
}

fn vertex_points(mline: &MLine) -> Vec<DVec3> {
    mline
        .vertices
        .iter()
        .map(|v| DVec3::new(v.position.x, v.position.y, v.position.z))
        .collect()
}

fn beam_record(width_cm: f64, depth_cm: f64, kind: BeamKind) -> StructRecord {
    StructRecord::Object(StructKind::Beam {
        width_cm,
        depth_cm,
        kind,
        upper_cm: if kind == BeamKind::Inverted {
            crate::structural::DEFAULT_INVERTED_UPPER_CM.min(depth_cm)
        } else {
            0.0
        },
        rebar: None,
    })
}

fn style_handle(app: &OpenCADStudio) -> Option<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::MLineStyle(style) if style.name == STYLE_NAME => Some(*handle),
            _ => None,
        })
}

/// A closed rectangular column from `min` to `max` (metres), with its record.
fn add_column(app: &mut OpenCADStudio, min: (f64, f64), max: (f64, f64)) -> Handle {
    // In metres: section cm = (max-min)*100; centre = (min+max)/2.
    crate::modules::structure::column::test_support::draw(
        app,
        (max.0 - min.0) * 100.0,
        (max.1 - min.1) * 100.0,
        ColumnState::Continuous,
        DVec3::new((min.0 + max.0) / 2.0, (min.1 + max.1) / 2.0, 0.0),
        0.0,
    )
}

#[test]
fn a_typed_run_draws_one_beam_with_exact_vertices_scale_style_and_layer() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    assert_eq!(active_name(&app), Some("BEAM"));
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "5,4");
    type_line(&mut app, "");

    let beams = beams(&app);
    assert_eq!(beams.len(), 1, "one run, one beam");
    let (handle, mline, record) = &beams[0];
    assert_eq!(
        vertex_points(mline),
        vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(5.0, 0.0, 0.0),
            DVec3::new(5.0, 4.0, 0.0),
        ]
    );
    assert!((mline.scale_factor - 0.3).abs() < 1e-12, "30 cm is 0.3 m");
    assert_eq!(record, &beam_record(30.0, 70.0, BeamKind::Dropped));

    let doc = &app.tabs[i].scene.document;
    assert_eq!(doc.get_entity(*handle).unwrap().common().layer, "STR B 30x70");
    assert!(
        doc.layers.contains("STR B 30x70"),
        "the layer is created on first use"
    );
    let style = style_handle(&app).expect("the beam style exists");
    assert_eq!(mline.style_name, STYLE_NAME);
    assert_eq!(mline.style_handle, Some(style));
    let Some(ObjectType::MLineStyle(style)) = doc.objects.get(&style) else {
        panic!("the style is an MLINE style");
    };
    let offsets: Vec<f64> = style.elements.iter().map(|e| e.offset).collect();
    assert_eq!(offsets, vec![0.5, -0.5], "the outline is the beam faces");
}

fn face_lines(doc: &codec::CadDocument, mline: &MLine) -> Vec<([f64; 3], [f64; 3])> {
    crate::entities::mline::mline_lines(mline, doc)
        .into_iter()
        .flat_map(|line| {
            line.points
                .windows(2)
                .filter_map(|pair| {
                    (pair[0].iter().all(|v| v.is_finite()) && pair[1].iter().all(|v| v.is_finite()))
                        .then_some((pair[0], pair[1]))
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

fn assert_face_lines(actual: &[([f64; 3], [f64; 3])], expected: &[([f64; 3], [f64; 3])]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for ((a, b), (c, d)) in actual.iter().zip(expected) {
        for (actual, expected) in a.iter().chain(b).zip(c.iter().chain(d)) {
            assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
        }
    }
}

fn column_at(app: &mut OpenCADStudio, centre: &str, angle: &str) {
    let _ = app.run_command_line("COLUMN");
    for text in ["W", "30", "D", "60", "A", angle, centre, ""] {
        type_line(app, text);
    }
}

fn cut_bay(app: &mut OpenCADStudio) {
    for centre in ["0,0", "6,0", "6,4", "0,4"] {
        column_at(app, centre, "0");
    }
    draw_beam_then_fit(app, &["0,0", "6,0", "6,4", "0,4", "0,0"]);
}

#[test]
fn a_column_bay_cuts_each_drawn_element_without_moving_the_centreline() {
    let mut app = fresh_app(6);
    cut_bay(&mut app);
    let found = beams(&app);
    assert_eq!(found.len(), 1);
    assert_eq!(
        vertex_points(&found[0].1),
        vec![
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(6.0, 0.0, 0.0),
            DVec3::new(6.0, 4.0, 0.0),
            DVec3::new(0.0, 4.0, 0.0),
            DVec3::new(0.0, 0.0, 0.0),
        ]
    );
    // Column half width = .30/2 = .15; half depth = .60/2 = .30 m.
    assert_face_lines(
        &face_lines(&app.tabs[app.active_tab].scene.document, &found[0].1),
        &[
            ([0.15, 0.15, 0.0], [5.85, 0.15, 0.0]),
            ([5.85, 0.30, 0.0], [5.85, 3.70, 0.0]),
            ([5.85, 3.85, 0.0], [0.15, 3.85, 0.0]),
            ([0.15, 3.70, 0.0], [0.15, 0.30, 0.0]),
            ([0.15, -0.15, 0.0], [5.85, -0.15, 0.0]),
            ([6.15, 0.30, 0.0], [6.15, 3.70, 0.0]),
            ([5.85, 4.15, 0.0], [0.15, 4.15, 0.0]),
            ([-0.15, 3.70, 0.0], [-0.15, 0.30, 0.0]),
        ],
    );
}

#[test]
fn a_middle_column_cuts_both_elements_of_one_unsplit_beam() {
    let mut app = fresh_app(6);
    column_at(&mut app, "6,0", "0");
    draw_beam_then_fit(&mut app, &["0,0", "12,0"]);
    let found = beams(&app);
    assert_eq!(found.len(), 1);
    assert_eq!(
        vertex_points(&found[0].1),
        vec![DVec3::ZERO, DVec3::new(12.0, 0.0, 0.0)]
    );
    assert_face_lines(
        &face_lines(&app.tabs[app.active_tab].scene.document, &found[0].1),
        &[
            ([0.0, 0.15, 0.0], [5.85, 0.15, 0.0]),
            ([6.15, 0.15, 0.0], [12.0, 0.15, 0.0]),
            ([0.0, -0.15, 0.0], [5.85, -0.15, 0.0]),
            ([6.15, -0.15, 0.0], [12.0, -0.15, 0.0]),
        ],
    );

    // A 25 cm wall across the beam cuts both faces as a column does; a beam
    // ending on the wall's axis stops at its near face. The centreline stays.
    for (end, faces) in [
        (
            12.0,
            vec![
                ([0.0, 0.15, 0.0], [5.875, 0.15, 0.0]),
                ([6.125, 0.15, 0.0], [12.0, 0.15, 0.0]),
                ([0.0, -0.15, 0.0], [5.875, -0.15, 0.0]),
                ([6.125, -0.15, 0.0], [12.0, -0.15, 0.0]),
            ],
        ),
        (
            6.0,
            vec![
                ([0.0, 0.15, 0.0], [5.875, 0.15, 0.0]),
                ([0.0, -0.15, 0.0], [5.875, -0.15, 0.0]),
            ],
        ),
    ] {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("WALL");
        for text in ["25", "6,-2", "6,2", ""] {
            type_line(&mut app, text);
        }
        draw_beam_then_fit(&mut app, &["0,0", &format!("{end},0")]);
        let found = beams(&app);
        assert_eq!(found.len(), 1);
        assert_eq!(
            vertex_points(&found[0].1),
            vec![DVec3::ZERO, DVec3::new(end, 0.0, 0.0)]
        );
        assert_face_lines(
            &face_lines(&app.tabs[app.active_tab].scene.document, &found[0].1),
            &faces,
        );
    }
}

#[test]
fn an_oblique_beam_stops_both_elements_on_a_rotated_column_edge() {
    let mut app = fresh_app(6);
    column_at(&mut app, "0,0", "30");
    // In the column's frame the beam is (-6,0) -> (0,0). Rotating by 30°
    // gives (-3 sqrt(3),-3); its faces end at (-.15,+/-.15) in that frame.
    // cos(30) = sqrt(3)/2, sin(30) = .5, and .15 * .5 = .075.
    let root = 3.0_f64.sqrt();
    draw_beam_then_fit(&mut app, &[&format!("{},-3", -3.0 * root), "0,0"]);
    let found = beams(&app);
    assert_face_lines(
        &face_lines(&app.tabs[app.active_tab].scene.document, &found[0].1),
        &[
            (
                [-3.0 * root - 0.075, -3.0 + 0.075 * root, 0.0],
                [-0.075 * root - 0.075, -0.075 + 0.075 * root, 0.0],
            ),
            (
                [-3.0 * root + 0.075, -3.0 - 0.075 * root, 0.0],
                [-0.075 * root + 0.075, -0.075 - 0.075 * root, 0.0],
            ),
        ],
    );
}

#[test]
fn a_tee_cuts_only_the_secondary_faces_and_preview_matches_commit() {
    let mut app = fresh_app(6);
    app.snapper.snap_enabled = false;
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let main_before = beams(&app)[0].1.clone();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "3,4");
    let i = app.active_tab;
    let preview = app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM")
        .on_mouse_move(DVec3::new(3.0, 0.0, 0.0))
        .expect("beam preview");
    type_line(&mut app, "3,0");
    type_line(&mut app, "");
    type_line(&mut app, "");
    let found = beams(&app);
    assert_eq!(found[0].1, main_before, "the main beam is not cut");
    assert_eq!(vertex_points(&found[1].1)[1], DVec3::new(3.0, 0.0, 0.0));
    let expected = [
        ([3.15, 4.0, 0.0], [3.15, 0.15, 0.0]),
        ([2.85, 4.0, 0.0], [2.85, 0.15, 0.0]),
    ];
    assert_face_lines(
        &face_lines(&app.tabs[i].scene.document, &found[1].1),
        &expected,
    );
    let actual: Vec<_> = preview
        .points
        .iter()
        .enumerate()
        .filter_map(|(index, high)| {
            if high[0].is_nan() {
                return None;
            }
            let low = preview.points_low[index];
            Some([
                high[0] as f64 + low[0] as f64,
                high[1] as f64 + low[1] as f64,
                high[2] as f64 + low[2] as f64,
            ])
        })
        .collect();
    assert_eq!(actual.len(), 4);
    assert_face_lines(&[(actual[0], actual[1]), (actual[2], actual[3])], &expected);
}

#[test]
fn column_and_tee_cuts_survive_dxf_and_dwg_save_and_reopen() {
    let mut app = fresh_app(6);
    cut_bay(&mut app);
    draw_beam_then_fit(&mut app, &["3,4", "3,0"]);
    let i = app.active_tab;
    let found = beams(&app);
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(&app.tabs[i].scene.document, ext, DxfVersion::AC1032)
            .unwrap_or_else(|error| panic!("save {ext}: {error}"));
        let loaded = crate::io::load_bytes(&format!("beam-cuts.{ext}"), bytes)
            .unwrap_or_else(|error| panic!("reopen {ext}: {error}"));
        for (handle, before, record) in &found {
            let Some(EntityType::MLine(after)) = loaded.get_entity(*handle) else {
                panic!("{ext} keeps the beam");
            };
            assert_eq!(
                StructRecord::read(&loaded, *handle),
                Ok(Some(record.clone()))
            );
            assert_eq!(vertex_points(after), vertex_points(before));
            assert_face_lines(
                &face_lines(&loaded, after),
                &face_lines(&app.tabs[i].scene.document, before),
            );
            assert_eq!(
                after
                    .vertices
                    .iter()
                    .map(|v| &v.segments)
                    .collect::<Vec<_>>(),
                before
                    .vertices
                    .iter()
                    .map(|v| &v.segments)
                    .collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn skew_end_in_a_through_beam_is_cut_at_its_faces_survives_dxf_dwg_and_squares_when_it_moves_away() {
    let mut app = fresh_app(6);
    app.snapper.snap_enabled = false;
    // A through beam on x = 0 (faces at x = +-0.15) and a beam from (5,1) whose end is
    // typed at (0.08,3): inside the through beam, off its centreline and its face.
    draw_beam_then_fit(&mut app, &["0,0", "0,6"]);
    let carrier = beams(&app)[0].0;
    let _ = app.run_command_line("BEAM");
    for text in ["5,1", "0.08,3", "", ""] {
        type_line(&mut app, text);
    }
    let i = app.active_tab;
    let found = beams(&app);
    assert_eq!(found.len(), 2);
    let (handle, skew, _) = found
        .iter()
        .find(|(handle, ..)| *handle != carrier)
        .cloned()
        .expect("the second beam");
    let pieces = |mline: &MLine| {
        let faces = crate::entities::mline::mline_faces(mline, 1.0);
        assert_eq!(faces.len(), 2, "{faces:?}");
        faces
    };
    // Both side lines stop exactly at the through beam's face x = 0.15, and the
    // end's miter lies along the through beam.
    for face in pieces(&skew) {
        assert!((face.to.x - 0.15).abs() < 1e-9, "{face:?}");
    }
    let end = skew.vertices[1].miter;
    assert!(end.x.abs() < 1e-12 && (end.y.abs() - 1.0).abs() < 1e-12, "{end:?}");
    // Its whole MLINE (miter included) survives a DXF and a DWG save.
    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(&app.tabs[i].scene.document, ext, DxfVersion::AC1032)
            .unwrap_or_else(|error| panic!("save {ext}: {error}"));
        let loaded = crate::io::load_bytes(&format!("skew-end.{ext}"), bytes)
            .unwrap_or_else(|error| panic!("reopen {ext}: {error}"));
        let Some(EntityType::MLine(after)) = loaded.get_entity(handle) else {
            panic!("{ext} keeps the beam");
        };
        for (after, before) in after.vertices.iter().zip(&skew.vertices) {
            assert!((after.miter.x - before.miter.x).abs() < 1e-12, "{ext}");
            assert!((after.miter.y - before.miter.y).abs() < 1e-12, "{ext}");
            assert_eq!(after.segments, before.segments, "{ext}");
        }
    }
    // The through beam moves away: the beam it carried is cut again, square.
    select(&mut app, carrier);
    let _ = app.run_command_line("MOVE");
    type_line(&mut app, "0,0");
    type_line(&mut app, "-1,0");
    let moved = beams(&app)
        .into_iter()
        .find(|(found, ..)| *found == handle)
        .expect("the beam stays")
        .1;
    let direction = DVec3::new(
        moved.vertices[1].position.x - moved.vertices[0].position.x,
        moved.vertices[1].position.y - moved.vertices[0].position.y,
        0.0,
    )
    .normalize();
    let end = moved.vertices[1].miter;
    assert!(
        (end.x * direction.x + end.y * direction.y).abs() < 1e-9,
        "square again: {end:?}"
    );
    for face in pieces(&moved) {
        assert!((face.to - face.from).length() > 5.0, "{face:?}");
    }
}

#[test]
fn convert_adds_cuts_to_legacy_beams_and_a_far_line_edit_does_no_beam_work() {
    let mut app = fresh_app(6);
    cut_bay(&mut app);
    let i = app.active_tab;
    let (handle, before, record) = beams(&app).remove(0);
    // The old build stored just the offset and a zero start parameter.
    let Some(EntityType::MLine(old)) = app.tabs[i].scene.document.get_entity_mut(handle) else {
        panic!("beam");
    };
    for vertex in &mut old.vertices {
        for segment in &mut vertex.segments {
            segment.parameters.truncate(1);
            segment.parameters.push(0.0);
        }
    }
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "C");
    select(&mut app, handle);
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM")
        .on_selection_complete(vec![handle]);
    type_line(&mut app, "");
    type_line(&mut app, "");
    let (_, after, after_record) = beams(&app).remove(0);
    assert_eq!(after_record, record);
    assert_eq!(vertex_points(&after), vertex_points(&before));
    assert_face_lines(
        &face_lines(&app.tabs[i].scene.document, &after),
        &face_lines(&app.tabs[i].scene.document, &before),
    );
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("1 beam(s) cut at column and beam faces.")));
    let line = line_between(&mut app, (100.0, 100.0), (106.0, 100.0));
    select(&mut app, line);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    let _ = app.run_command_line("MOVE");
    type_line(&mut app, "0,0");
    type_line(&mut app, "0.1,0");
    assert_eq!(
        crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()),
        0
    );
    assert_eq!(beams(&app)[0].1, after);
}

#[test]
fn cut_beams_keep_etabs_lines_structcheck_and_slab_pick_on_centrelines() {
    for bay in [true, false] {
        let mut app = fresh_app(6);
        if bay {
            cut_bay(&mut app);
            let _ = app.run_command_line("SLAB");
            // Ribs along the short span (Y), as the rib rule gives a 6 x 4 bay: no warning.
            for text in ["T", "Y", "P", "3,2", ""] {
                type_line(&mut app, text);
            }
            let mut corners = slab_corners(&app);
            corners.sort_by(|a, b| a.partial_cmp(b).expect("finite corners"));
            assert_eq!(
                corners,
                vec![(0.0, 0.0), (0.0, 4.0), (6.0, 0.0), (6.0, 4.0)]
            );
        } else {
            draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
            draw_beam_then_fit(&mut app, &["3,4", "3,0"]);
        }
        let before = history_texts(&app).len();
        let _ = app.dispatch_command("STRUCTCHECK");
        let history = history_texts(&app)[before..].join("\n");
        if bay {
            assert!(history.contains("No structural warnings."), "{history}");
        } else {
            // The main beam has two loose ends and the secondary one: the
            // three warnings existed before face cuts; the T end is connected.
            assert!(history.contains("3 structural warning(s)."), "{history}");
        }
        let path = std::env::temp_dir().join(format!(
            "s1h2_beam_export_{}_{}.dxf",
            std::process::id(),
            bay
        ));
        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        let bytes = std::fs::read(&path).expect("ETABSOUT writes DXF");
        let loaded = crate::io::load_bytes("beam-export.dxf", bytes).expect("export reopens");
        std::fs::remove_file(&path).expect("remove owned export");
        let mut actual: Vec<_> = loaded
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => Some((
                    [line.start.x, line.start.y, line.start.z],
                    [line.end.x, line.end.y, line.end.z],
                )),
                _ => None,
            })
            .collect();
        let mut expected = if bay {
            vec![
                ([0.0, 0.0, 0.0], [6.0, 0.0, 0.0]),
                ([6.0, 0.0, 0.0], [6.0, 4.0, 0.0]),
                ([6.0, 4.0, 0.0], [0.0, 4.0, 0.0]),
                ([0.0, 4.0, 0.0], [0.0, 0.0, 0.0]),
            ]
        } else {
            vec![
                ([0.0, 0.0, 0.0], [6.0, 0.0, 0.0]),
                ([3.0, 4.0, 0.0], [3.0, 0.0, 0.0]),
            ]
        };
        actual.sort_by(|a, b| a.partial_cmp(b).expect("finite lines"));
        expected.sort_by(|a, b| a.partial_cmp(b).expect("finite lines"));
        assert_eq!(actual, expected, "export keeps the original exact nodes");
    }
}

#[test]
fn justify_initials_offset_face_points_and_store_zero_justified_centrelines() {
    use codec::entities::MLineJustification;
    // Half of a 30 cm section is 0.15 m; Top lies on the right, Bottom on the left.
    for (keyword, y) in [("T", -0.15), ("Z", 0.0), ("B", 0.15)] {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("BEAM");
        for text in ["Justify", keyword, "0,0", "6,0", ""] {
            type_line(&mut app, text);
        }
        let found = beams(&app);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].1.justification, MLineJustification::Zero);
        assert_eq!(vertex_points(&found[0].1), vec![DVec3::new(0.0, y, 0.0), DVec3::new(6.0, y, 0.0)]);
    }
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    for text in ["J", "Top", "0,0", "6,0", "6,4", ""] {
        type_line(&mut app, text);
    }
    // The two right offsets are y=-.15 and x=6+.15; their exact intersection
    // is (6.15,-.15), with the last endpoint at (6.15,4).
    assert_eq!(vertex_points(&beams(&app)[0].1), vec![
        DVec3::new(0.0, -0.15, 0.0), DVec3::new(6.15, -0.15, 0.0), DVec3::new(6.15, 4.0, 0.0),
    ]);
}

#[test]
fn a_justified_face_end_attaches_on_the_through_beams_centreline() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let _ = app.run_command_line("BEAM");
    for text in ["J", "T", "3,4", "3,0.15", ""] {
        type_line(&mut app, text);
    }
    // The downward Top run offsets left by .15 m. Its end was on the main
    // beam's upper face y=.15, so the T continues to its centreline y=0.
    let branch = beams(&app).into_iter().max_by_key(|(handle, _, _)| handle.value()).expect("the branch");
    let points = vertex_points(&branch.1);
    assert_eq!(points[0], DVec3::new(2.85, 4.0, 0.0));
    assert!((points[1].x - 2.85).abs() < 1e-9);
    assert_eq!(points[1].y, 0.0, "exactly on the through centreline");
}

#[test]
fn a_justified_end_on_a_face_away_from_the_origin_still_reaches_the_centreline() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,3.7", "6,3.7"]);
    let _ = app.run_command_line("BEAM");
    // 3.85 is the upper face of the beam on y = 3.7, as rounded in f64.
    for text in ["J", "T", "3.3,8", "3.3,3.85", ""] {
        type_line(&mut app, text);
    }
    let branch = beams(&app).into_iter().max_by_key(|(handle, _, _)| handle.value()).expect("the branch");
    let points = vertex_points(&branch.1);
    assert!((points[1].x - 3.15).abs() < 1e-9);
    assert_eq!(points[1].y, 3.7, "exactly on the through centreline");
}

#[test]
fn a_justified_end_off_every_face_stays_where_it_was_typed() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let _ = app.run_command_line("BEAM");
    // Inside the main beam's band but not on its face: not a T, not moved.
    for text in ["J", "T", "3,4", "3,0.1", ""] {
        type_line(&mut app, text);
    }
    let branch = beams(&app).into_iter().max_by_key(|(handle, _, _)| handle.value()).expect("the branch");
    let points = vertex_points(&branch.1);
    assert!((points[1].x - 2.85).abs() < 1e-9);
    assert_eq!(points[1].y, 0.1);
}

#[test]
fn a_sharp_justified_turn_is_refused_and_the_run_is_kept() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    // Turning back by about 179 degrees would throw the mitre metres out.
    for text in ["J", "T", "0,0", "6,0", "0,0.1", ""] {
        type_line(&mut app, text);
    }
    assert!(beams(&app).is_empty());
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("cannot be offset to an exact mitred centreline")));
    // The run is still there: undo the last point and end it.
    type_line(&mut app, "U");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(
        vertex_points(&beams[0].1),
        vec![DVec3::new(0.0, -0.15, 0.0), DVec3::new(6.0, -0.15, 0.0)]
    );
}

#[test]
fn justified_dynamic_relative_and_absolute_points_stay_on_the_face_line() {
    let mut app = fresh_app(6);
    app.dyn_input = true;
    app.sync_dyn_fields();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "J");
    type_line(&mut app, "T");
    for text in ["#0,0", "6,0", "#6,4"] {
        for ch in text.chars() {
            let task = app.update(Message::CommandAppendChar(ch.to_string()));
            app.drive_headless_task(task).unwrap();
        }
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
    }
    type_line(&mut app, "");
    // Relative 6,0 ends at face (6,0); absolute #6,4 does not use the offset
    // centreline as its origin. The exact mitre is again (6.15,-.15).
    assert_eq!(vertex_points(&beams(&app)[0].1), vec![
        DVec3::new(0.0, -0.15, 0.0), DVec3::new(6.15, -0.15, 0.0), DVec3::new(6.15, 4.0, 0.0),
    ]);
}

#[test]
fn a_justified_pointer_preview_equals_the_committed_faces() {
    let mut app = fresh_app(6);
    app.snapper.snap_enabled = false;
    let _ = app.run_command_line("BEAM");
    for text in ["J", "T", "0,0", "6,0"] {
        type_line(&mut app, text);
    }
    point_at(&mut app, DVec3::new(6.0, 4.0, 0.0));
    let i = app.active_tab;
    let preview = app.tabs[i].scene.preview_wires.iter().find(|wire| wire.name == "beam_preview")
        .expect("the beam preview").clone();
    click(&mut app);
    type_line(&mut app, "");
    let found = beams(&app);
    let doc = &app.tabs[i].scene.document;
    let Some(ObjectType::MLineStyle(style)) = doc.objects.get(&found[0].1.style_handle.expect("the style")) else {
        panic!("the beam style");
    };
    let committed = crate::entities::mline::mline_lines_with_style(&found[0].1, style);
    let actual: Vec<_> = preview.points.iter().enumerate().filter_map(|(index, high)| {
        if high[0].is_nan() { return None; }
        let low = preview.points_low[index];
        Some([high[0] as f64 + low[0] as f64, high[1] as f64 + low[1] as f64, high[2] as f64 + low[2] as f64])
    }).collect();
    let expected: Vec<_> = committed.into_iter().flat_map(|line| line.points).filter(|point| point[0].is_finite()).collect();
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.into_iter().zip(expected) {
        for axis in 0..3 {
            assert!((actual[axis] - expected[axis]).abs() < 1e-9);
        }
    }
}

#[test]
fn a_dynamic_second_beam_point_is_relative_by_default() {
    let mut app = fresh_app(6);
    app.dyn_input = true;
    app.sync_dyn_fields();
    let _ = app.run_command_line("BEAM");
    for text in ["1,1", "5,0"] {
        for ch in text.chars() {
            let task = app.update(Message::CommandAppendChar(ch.to_string()));
            app.drive_headless_task(task).unwrap();
        }
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
    }
    type_line(&mut app, "");

    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(
        vertex_points(&beams[0].1),
        vec![DVec3::new(1.0, 1.0, 0.0), DVec3::new(6.0, 1.0, 0.0)]
    );
}

#[test]
fn a_millimetre_drawing_scales_the_beam_to_millimetres() {
    let mut app = fresh_app(4);
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "1000,0");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert!((beams[0].1.scale_factor - 300.0).abs() < 1e-9);
}

#[test]
fn a_hidden_beam_draws_on_the_hb_layer_with_its_kind() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "K");
    type_line(&mut app, "H");
    type_line(&mut app, "80x50");
    type_line(&mut app, "0,0");
    type_line(&mut app, "4,0");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(beams[0].2, beam_record(80.0, 50.0, BeamKind::Hidden));
    let doc = &app.tabs[i].scene.document;
    assert_eq!(
        doc.get_entity(beams[0].0).unwrap().common().layer,
        "STR HB 80x50"
    );
}

#[test]
fn an_inverted_beam_draws_on_the_ib_layer_with_its_upper_height() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "K");
    type_line(&mut app, "I");
    // Upper is an option of the inverted kind alone.
    type_line(&mut app, "U");
    type_line(&mut app, "40");
    type_line(&mut app, "25x80");
    type_line(&mut app, "0,0");
    type_line(&mut app, "4,0");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(
        beams[0].2,
        StructRecord::Object(StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 80.0,
            kind: BeamKind::Inverted,
            upper_cm: 40.0,
            rebar: None,
        })
    );
    let doc = &app.tabs[i].scene.document;
    assert_eq!(
        doc.get_entity(beams[0].0).unwrap().common().layer,
        "STR IB 25x80"
    );
}

#[test]
fn a_rib_under_wall_draws_on_the_rip_layer_without_an_upper_height() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    // An L of 25 cm walls over the ribs: a rib lying along a wall is not cut by it.
    let _ = app.run_command_line("WALL");
    for text in ["25", "0,0", "4,0", "4,3", ""] {
        type_line(&mut app, text);
    }
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "K");
    type_line(&mut app, "R");
    // Upper belongs to the inverted kind: it is refused here, and the kind is kept.
    type_line(&mut app, "U");
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("belongs to an inverted beam")));
    type_line(&mut app, "35x40");
    type_line(&mut app, "0,0");
    type_line(&mut app, "4,0");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(beams[0].2, beam_record(35.0, 40.0, BeamKind::RibUnderWall));
    let doc = &app.tabs[i].scene.document;
    assert_eq!(
        doc.get_entity(beams[0].0).unwrap().common().layer,
        "STR RIP 35x40"
    );
    assert_face_lines(
        &face_lines(doc, &beams[0].1),
        &[
            ([0.0, 0.175, 0.0], [4.0, 0.175, 0.0]),
            ([0.0, -0.175, 0.0], [4.0, -0.175, 0.0]),
        ],
    );

    // A second rib turning the corner under the L: each segment lies along a
    // wall, so its faces are the whole mitred lines, with no gap at the corner.
    for text in ["K", "R", "35x40", "0,0", "4,0", "4,3", ""] {
        type_line(&mut app, text);
    }
    let first = beams[0].0;
    let found = self::beams(&app);
    assert_eq!(found.len(), 2);
    let (_, second, _) = found
        .iter()
        .find(|(handle, ..)| *handle != first)
        .expect("the second rib");
    assert_face_lines(
        &face_lines(&app.tabs[i].scene.document, second),
        &[
            ([0.0, 0.175, 0.0], [3.825, 0.175, 0.0]),
            ([3.825, 0.175, 0.0], [3.825, 3.0, 0.0]),
            ([0.0, -0.175, 0.0], [4.175, -0.175, 0.0]),
            ([4.175, -0.175, 0.0], [4.175, 3.0, 0.0]),
        ],
    );
}

#[test]
fn the_kind_is_answered_by_its_word_and_the_panel_label_and_offers_five_kinds() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "K");
    let options: Vec<_> = app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .expect("BEAM runs")
        .options()
        .into_iter()
        .map(|option| (option.label, option.keyword))
        .collect();
    assert_eq!(
        options,
        [
            ("Dropped".to_owned(), "D".to_owned()),
            ("Hidden".to_owned(), "H".to_owned()),
            ("RibUnderWall".to_owned(), "R".to_owned()),
            ("Inverted".to_owned(), "I".to_owned()),
            ("Strap".to_owned(), "S".to_owned()),
        ]
    );
    // The label the Options panel sends is the answer; so is the typed word with spaces.
    type_line(&mut app, "RibUnderWall");
    type_line(&mut app, "K");
    type_line(&mut app, "rib under wall");
    type_line(&mut app, "K");
    type_line(&mut app, "Inverted");
    type_line(&mut app, "35x80");
    type_line(&mut app, "0,0");
    type_line(&mut app, "4,0");
    type_line(&mut app, "");
    assert_eq!(beams(&app)[0].2, beam_record(35.0, 80.0, BeamKind::Inverted));
}

#[test]
fn a_strap_beam_is_a_beam_of_the_strap_kind_on_its_own_layer() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    // The answers the Strap Beam button gives ahead of the prompts.
    for text in ["K", "Strap", "30x80", "0,0", "4,0", ""] {
        type_line(&mut app, text);
    }
    let found = beams(&app);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].2, beam_record(30.0, 80.0, BeamKind::Strap));
    assert_eq!(
        crate::structural::layer_for(&crate::structural::StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 80.0,
            kind: BeamKind::Strap,
            upper_cm: 0.0,
            rebar: None,
        }),
        "STR SB 30x80"
    );
}

#[test]
fn the_beam_tool_does_not_start_as_a_strap_because_its_last_beam_was_one() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    for text in ["K", "Strap", "30x80", "0,0", "4,0", "", ""] {
        type_line(&mut app, text);
    }
    // The Beam button afterwards: the section stays, the kind is a floor's beam again.
    let _ = app.run_command_line("BEAM");
    for text in ["0,2", "4,2", "", ""] {
        type_line(&mut app, text);
    }
    let kinds: Vec<StructRecord> = beams(&app).into_iter().map(|beam| beam.2).collect();
    assert_eq!(kinds.len(), 2);
    assert!(kinds.contains(&beam_record(30.0, 80.0, BeamKind::Strap)));
    assert!(kinds.contains(&beam_record(30.0, 80.0, BeamKind::Dropped)));
}

#[test]
fn an_inverted_beam_whose_upper_height_exceeds_its_depth_is_refused_and_nothing_is_drawn() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    // The tool's upper height is 50 cm; this beam is 30 cm deep.
    for text in ["K", "I", "25x30", "0,0", "4,0", ""] {
        type_line(&mut app, text);
    }
    assert!(beams(&app).is_empty());
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("Upper height 50 cm exceeds the depth 30 cm")));
    // The refusal names the way out, and the run keeps its two points: Upper is typed
    // at the next-point prompt, then Enter commits the same run with a smaller upper height.
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("Type Upper or Depth to change it")));
    for text in ["Upper", "30", ""] {
        type_line(&mut app, text);
    }
    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert_eq!(
        beams[0].2,
        StructRecord::Object(StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 30.0,
            kind: BeamKind::Inverted,
            upper_cm: 30.0,
            rebar: None,
        })
    );
}

#[test]
fn a_run_end_snaps_exactly_onto_the_centreline_it_meets() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);

    app.snapper.enabled = [crate::snap::SnapType::Perpendicular].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "5,5");
    point_at(&mut app, DVec3::new(5.002, 0.002, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Perpendicular
    );
    click(&mut app);
    type_line(&mut app, "");

    let beams = beams(&app);
    assert_eq!(beams.len(), 2);
    let end = vertex_points(&beams[1].1)[1];
    assert_eq!(end.y, 0.0, "the end is exactly on the through beam");
    // The foot from (5,5) onto the horizontal centreline is (5,0).
    assert_eq!(end.x, 5.0);
    assert_eq!(
        beams[0].1.vertices.len(),
        2,
        "the through beam is not split"
    );
}

#[test]
fn a_cursor_near_a_beam_end_takes_that_end_exactly() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);

    app.snapper.enabled.clear();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "5,5");
    let _ = app.update(Message::SnapOverridePick(crate::snap::SnapType::Endpoint));
    point_at(&mut app, DVec3::new(10.002, 0.002, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Endpoint
    );
    click(&mut app);
    type_line(&mut app, "");

    let beams = beams(&app);
    assert_eq!(vertex_points(&beams[1].1)[1], DVec3::new(10.0, 0.0, 0.0));
}

#[test]
fn a_typed_coordinate_is_used_exactly_and_never_attached() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);

    // (5, 0.1) is within the beam's half width, so a pointer there would attach.
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "5,5");
    type_line(&mut app, "5,0.1");
    type_line(&mut app, "");
    let beams = beams(&app);
    assert_eq!(beams.len(), 2);
    assert_eq!(vertex_points(&beams[1].1)[1], DVec3::new(5.0, 0.1, 0.0));
}

#[test]
fn inside_a_column_the_point_stays_and_near_its_centre_it_is_the_centre() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    add_column(&mut app, (0.0, 0.0), (0.3, 0.7));
    fit(&mut app);

    app.snapper.snap_enabled = false;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "-1,0.35");
    point_at(&mut app, DVec3::new(0.1, 0.6, 0.0));
    assert!(app.tabs[i].snap_result.is_none());
    let raw = app.tabs[i].last_cursor_world;
    click(&mut app);
    assert_eq!(app.last_point, Some(raw));
    type_line(&mut app, "");
    // The cursor's own world point (resolved through the f32 view), kept as it is.
    let first = beams(&app);
    let kept = vertex_points(&first[0].1)[1];
    assert_eq!(kept, raw);
    assert!(
        (kept - DVec3::new(0.1, 0.6, 0.0)).length() < 1e-6,
        "the cursor point is kept: {kept:?}"
    );

    type_line(&mut app, "-1,0.35");
    let _ = app.update(Message::ToggleSnapEnabled);
    app.snapper.enabled = [crate::snap::SnapType::GeometricCenter]
        .into_iter()
        .collect();
    point_at(&mut app, DVec3::new(0.16, 0.36, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::GeometricCenter
    );
    assert_eq!(
        app.tabs[i].snap_result.unwrap().world,
        DVec3::new(0.15, 0.35, 0.0)
    );
    click(&mut app);
    type_line(&mut app, "");
    let second = beams(&app);
    assert_eq!(second.len(), 2);
    assert_eq!(vertex_points(&second[1].1)[1], DVec3::new(0.15, 0.35, 0.0));
}

#[test]
fn one_undo_removes_the_whole_run() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "10,0");
    type_line(&mut app, "5,4");
    type_line(&mut app, "");
    assert_eq!(beams(&app).len(), 1);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let _ = app.update(Message::Undo);
    assert!(beams(&app).is_empty(), "the run is gone after one undo");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before - 1);
}

#[test]
fn a_beam_clicked_eight_centimetres_outside_a_column_ends_on_its_face() {
    let mut app = fresh_app(6);
    add_column(&mut app, (0.0, 0.0), (0.3, 0.6));
    // Translate another 30 cm column by 6 m: its far face is 6 + .3 = 6.3 m.
    // Fitting both makes the screen aperture reach the click 8 cm off the face.
    add_column(&mut app, (6.0, 0.0), (6.3, 0.6));
    fit(&mut app);
    app.snapper.enabled = [crate::snap::SnapType::Nearest].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "1,0.2");
    point_at(&mut app, DVec3::new(0.38, 0.2, 0.0));
    assert_eq!(
        app.tabs[app.active_tab].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Nearest
    );
    // Nearest on a face inside the column block: the insert transform may round
    // the last bit.
    assert!((app.tabs[app.active_tab].snap_result.unwrap().world.x - 0.3).abs() < 1e-12);
    click(&mut app);
    type_line(&mut app, "");

    let drawn = beams(&app);
    let end = vertex_points(&drawn[0].1)[1];
    assert!((end.x - 0.3).abs() < 1e-12, "the end is on the face: {end:?}");
    assert!((end.y - 0.2).abs() < 1e-6, "pointer projection: {end:?}");
}

#[test]
fn a_pointer_cap_corner_touch_moves_inside_the_column_and_cuts_both_elements() {
    let mut app = fresh_app(6);
    column_at(&mut app, "0,0", "0");
    column_at(&mut app, "-2.73,4.39", "0");
    fit(&mut app);
    let _ = app.update(Message::ToggleSnapEnabled);
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "-2.73,4.39");
    // The former magnet's cap corner (.27,.39)-(.12,.09)=(.15,.30)
    // touches the column. With F3 off the accepted end stays at the cursor.
    point_at(&mut app, DVec3::new(0.27, 0.39, 0.0));
    let raw = app.tabs[app.active_tab].last_cursor_world;
    assert!(app.tabs[app.active_tab].snap_result.is_none());
    assert!((raw - DVec3::new(0.27, 0.39, 0.0)).length() < 1e-6);
    click(&mut app);
    assert_eq!(app.last_point, Some(raw));
    type_line(&mut app, "");
    assert_eq!(vertex_points(&beams(&app)[0].1)[1], raw);
}

#[test]
fn an_oblique_beam_ending_at_a_column_centre_cuts_both_faces_at_the_column() {
    let mut app = fresh_app(6);
    column_at(&mut app, "0,0", "0");
    column_at(&mut app, "-2.73,4.39", "0");
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "-2.73,4.39");
    type_line(&mut app, "0,0");
    type_line(&mut app, "");
    let drawn = beams(&app);
    assert_eq!(vertex_points(&drawn[0].1)[1], DVec3::ZERO);
    // Committed direction is (2.73,-4.39), length sqrt(2.73²+4.39²).
    // For n=.15*(4.39,2.73)/length, the + face enters at y=.30,
    // x=-2.73+n.x+2.73*(4.09+n.y)/4.39. The - face enters at
    // x=-.15, y=4.39-n.y-4.39*(2.58+n.x)/2.73.
    let length = (2.73_f64 * 2.73 + 4.39 * 4.39).sqrt();
    let (nx, ny) = (0.15 * 4.39 / length, 0.15 * 2.73 / length);
    let visible = face_lines(&app.tabs[app.active_tab].scene.document, &drawn[0].1);
    assert_eq!(visible.len(), 2);
    for (_, end) in &visible {
        let top = [-2.73 + nx + 2.73 * (4.09 + ny) / 4.39, 0.30, 0.0];
        let left = [-0.15, 4.39 - ny - 4.39 * (2.58 + nx) / 2.73, 0.0];
        assert!(
            [top, left].iter().any(|want| {
                end.iter()
                    .zip(want)
                    .all(|(got, want)| (got - want).abs() < 1e-9)
            }),
            "{end:?}"
        );
    }
}

#[test]
fn an_invalid_size_is_refused_and_changes_nothing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    let entities = app.tabs[i].scene.document.entities().count();
    let undo_before = app.tabs[i].history.undo_stack.len();

    type_line(&mut app, "0x70");
    assert_eq!(
        active_name(&app),
        Some("BEAM"),
        "the command stays at its prompt"
    );
    assert_eq!(
        app.tabs[i].beam_settings.width_cm, 30.0,
        "the size is not taken"
    );
    assert_eq!(app.tabs[i].scene.document.entities().count(), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    assert!(!app.tabs[i].scene.document.layers.contains("STR B 0x70"));
}

#[test]
fn a_drawing_without_length_units_draws_nothing() {
    let mut app = fresh_app(0);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    assert_eq!(active_name(&app), Some("UNITS"));
    assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Drawing units [Metres/Centimetres/Millimetres]"));
    assert!(app.tabs[i].scene.document.entities().next().is_none());
}

#[test]
fn convert_turns_lines_and_plain_polylines_into_beams_and_skips_bulges() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let mut line = Line::default();
    line.start = codec::types::Vector3::new(0.0, 0.0, 0.0);
    line.end = codec::types::Vector3::new(4.0, 0.0, 0.0);
    let line_handle = app.tabs[i].scene.add_entity(EntityType::Line(line));

    let mut plain = LwPolyline::new();
    for (x, y) in [(0.0, 2.0), (4.0, 2.0), (4.0, 4.0)] {
        plain.vertices.push(LwVertex::new(Vector2::new(x, y)));
    }
    let plain_handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(plain));

    let mut bulged = LwPolyline::new();
    bulged.vertices.push(LwVertex::new(Vector2::new(0.0, 6.0)));
    let mut arc_vertex = LwVertex::new(Vector2::new(4.0, 6.0));
    arc_vertex.bulge = 0.5;
    bulged.vertices.push(arc_vertex);
    let bulged_handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(bulged));

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "C");
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM is running")
        .on_selection_complete(vec![line_handle, plain_handle, bulged_handle]);
    type_line(&mut app, "");

    let doc = &app.tabs[i].scene.document;
    assert!(
        doc.get_entity(line_handle).is_none(),
        "the line is replaced"
    );
    assert!(
        doc.get_entity(plain_handle).is_none(),
        "the polyline is replaced"
    );
    assert!(
        doc.get_entity(bulged_handle).is_some(),
        "a bulged polyline is skipped"
    );
    assert_eq!(beams(&app).len(), 2);
}

#[test]
fn a_properties_width_and_kind_edit_regenerates_the_beam() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "10,0");
    type_line(&mut app, "");
    let (handle, _, _) = beams(&app).remove(0);

    beam_record(40.0, 70.0, BeamKind::Dropped)
        .write(&mut app.tabs[i].scene.document, handle)
        .expect("the edited record is written");
    crate::structural::on_record_changed(&mut app.tabs[i].scene, handle)
        .expect("the record syncs");
    let (_, mline, _) = beams(&app).remove(0);
    assert!((mline.scale_factor - 0.4).abs() < 1e-12);
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .common()
            .layer,
        "STR B 40x70"
    );
    assert_eq!(
        vertex_points(&mline),
        vec![DVec3::new(0.0, 0.0, 0.0), DVec3::new(10.0, 0.0, 0.0)]
    );

    beam_record(40.0, 70.0, BeamKind::Hidden)
        .write(&mut app.tabs[i].scene.document, handle)
        .expect("the edited record is written");
    crate::structural::on_record_changed(&mut app.tabs[i].scene, handle)
        .expect("the record syncs");
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .common()
            .layer,
        "STR HB 40x70"
    );
}

#[test]
fn a_beam_keeps_its_mline_style_and_record_through_dxf_and_dwg() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "");

    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(&app.tabs[i].scene.document, ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("beam.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let kept: Vec<_> = loaded
            .entities()
            .filter_map(|entity| match entity {
                EntityType::MLine(mline) => Some((
                    mline.clone(),
                    entity.common().layer.clone(),
                    StructRecord::from_xdata(&entity.common().extended_data)
                        .ok()
                        .flatten(),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(kept.len(), 1, "{ext} keeps the beam");
        let (mline, layer, record) = &kept[0];
        assert_eq!(layer, "STR B 30x70", "{ext} keeps the layer");
        assert_eq!(
            record,
            &Some(beam_record(30.0, 70.0, BeamKind::Dropped)),
            "{ext} keeps the record"
        );
        assert_eq!(mline.style_name, STYLE_NAME, "{ext} keeps the style name");
        assert_eq!(vertex_points(mline).len(), 2);
        let style = loaded.objects.values().find_map(|object| match object {
            ObjectType::MLineStyle(style) if style.name == STYLE_NAME => Some(style),
            _ => None,
        });
        let style = style.unwrap_or_else(|| panic!("{ext} keeps the style"));
        assert_eq!(style.elements.len(), 2, "{ext} keeps both elements");
    }
}

#[test]
fn an_unlisted_beam_style_is_listed_again_on_save() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "5,0");
    type_line(&mut app, "");

    let beam_style_handle = style_handle(&app).expect("the beam style exists");
    let document = &mut app.tabs[i].scene.document;
    let dictionary_handle = match document
        .objects
        .get(&document.header.named_objects_dict_handle)
    {
        Some(ObjectType::Dictionary(root)) => root.get("ACAD_MLINESTYLE").expect("style dictionary"),
        _ => panic!("root dictionary"),
    };
    let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&dictionary_handle) else {
        panic!("mline style dictionary");
    };
    dictionary.entries.retain(|(name, _)| name != STYLE_NAME);
    let Some(ObjectType::MLineStyle(style)) = document.objects.get_mut(&beam_style_handle) else {
        panic!("beam style");
    };
    style.owner = Handle::NULL;

    for ext in ["dxf", "dwg"] {
        let bytes = crate::io::save_to_bytes(document, ext, DxfVersion::AC1032)
            .unwrap_or_else(|e| panic!("save {ext}: {e}"));
        let loaded = crate::io::load_bytes(&format!("beam.{ext}"), bytes)
            .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
        let dictionary_handle = match loaded.objects.get(&loaded.header.named_objects_dict_handle) {
            Some(ObjectType::Dictionary(root)) => {
                root.get("ACAD_MLINESTYLE").expect("style dictionary")
            }
            _ => panic!("root dictionary"),
        };
        let Some(ObjectType::Dictionary(dictionary)) = loaded.objects.get(&dictionary_handle) else {
            panic!("mline style dictionary");
        };
        let style_handle = dictionary.get(STYLE_NAME).expect("TYREX BEAM is listed");
        let mline = loaded
            .entities()
            .find_map(|entity| match entity {
                EntityType::MLine(mline) => Some(mline),
                _ => None,
            })
            .expect("reloaded beam");
        assert_eq!(
            mline.style_handle,
            Some(style_handle),
            "{ext} lists the beam's style"
        );
        let Some(ObjectType::MLineStyle(style)) = loaded.objects.get(&style_handle) else {
            panic!("beam style");
        };
        assert_eq!(style.owner, dictionary_handle, "{ext} keeps the style owner");
    }
}

#[test]
fn the_section_and_kind_last_used_stay_for_the_next_beam() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "W");
    type_line(&mut app, "40");
    assert_eq!(app.tabs[i].beam_settings.width_cm, 40.0);
    type_line(&mut app, "");
    assert_eq!(active_name(&app), None, "Enter at the start ends BEAM");

    let _ = app.run_command_line("BEAM");
    let prompt = app.tabs[i]
        .active_cmd
        .as_ref()
        .expect("BEAM is running")
        .prompt();
    assert!(
        prompt.contains("Beam B 40x70 (dropped, Zero)"),
        "prompt: {prompt}"
    );
}

#[test]
fn comma_and_capital_sizes_are_read_as_centimetres() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30,5X70");
    let prompt = app.tabs[i]
        .active_cmd
        .as_ref()
        .expect("BEAM is running")
        .prompt();
    assert!(
        prompt.contains("Beam B 30.5x70 (dropped, Zero)"),
        "prompt: {prompt}"
    );
}

#[test]
fn beam_width_and_section_use_the_shared_typed_number_reader() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "W");
    type_line(&mut app, "25+5");
    assert_eq!(app.tabs[i].beam_settings.width_cm, 30.0);
    type_line(&mut app, "W");
    type_line(&mut app, "30,5");
    assert_eq!(app.tabs[i].beam_settings.width_cm, 30.5);
    type_line(&mut app, "25+5x70");
    assert_eq!(app.tabs[i].beam_settings.width_cm, 30.0);
    assert_eq!(app.tabs[i].beam_settings.depth_cm, 70.0);
    type_line(&mut app, "W");
    type_line(&mut app, "9'");
    assert_eq!(app.tabs[i].beam_settings.width_cm, 30.0);
    let prompt = app.tabs[i]
        .active_cmd
        .as_ref()
        .expect("BEAM is running")
        .prompt();
    assert!(prompt.contains("Width must be a size in cm."), "{prompt}");
}

/// Select `handle` in the Properties panel, as a click does.
fn select(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.selected.insert(handle);
    app.tabs[i].properties.source_handles = vec![handle];
}

fn last_error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

#[test]
fn starting_beam_and_escaping_changes_nothing_in_the_drawing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let revision = app.tabs[i].scene.entity_revision;
    let dirty = app.tabs[i].dirty;
    let undo = app.tabs[i].history.undo_stack.len();
    let objects = app.tabs[i].scene.document.objects.len();

    let _ = app.run_command_line("BEAM");
    let _ = app.feed_command(crate::command::StepInput::Escape);

    assert_eq!(active_name(&app), None, "Escape ends BEAM");
    assert_eq!(app.tabs[i].scene.entity_revision, revision);
    assert_eq!(app.tabs[i].dirty, dirty, "dirty is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].scene.document.objects.len(), objects);
    assert!(
        style_handle(&app).is_none(),
        "no style until a beam is drawn"
    );
}

#[test]
fn undoing_the_first_beam_removes_the_style_that_commit_created() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "10,0");
    type_line(&mut app, "");
    assert!(
        style_handle(&app).is_some(),
        "the first beam creates the style"
    );
    assert!(app.tabs[i].scene.document.layers.contains("STR B 30x70"));

    let _ = app.update(Message::Undo);
    assert!(beams(&app).is_empty(), "the beam is gone");
    assert!(
        style_handle(&app).is_none(),
        "the style goes with the only beam"
    );
    assert!(
        !app.tabs[i].scene.document.layers.contains("STR B 30x70"),
        "the layer the commit created goes too"
    );
}

#[test]
fn undo_keeps_a_beam_style_that_already_existed() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let style = style_handle(&app).expect("the first beam created the style");

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "0,5");
    type_line(&mut app, "10,5");
    type_line(&mut app, "");
    assert_eq!(beams(&app).len(), 2);

    let _ = app.update(Message::Undo);
    assert_eq!(beams(&app).len(), 1, "only the second beam is undone");
    assert_eq!(
        style_handle(&app),
        Some(style),
        "the style that was already there stays"
    );
    assert!(app.tabs[i].scene.document.layers.contains("STR B 30x70"));
}

#[test]
fn convert_creates_the_style_in_its_own_undo_step() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let mut line = Line::default();
    line.start = codec::types::Vector3::new(0.0, 0.0, 0.0);
    line.end = codec::types::Vector3::new(4.0, 0.0, 0.0);
    let line_handle = app.tabs[i].scene.add_entity(EntityType::Line(line));

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "C");
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM is running")
        .on_selection_complete(vec![line_handle]);
    type_line(&mut app, "");

    assert_eq!(beams(&app).len(), 1, "the line became a beam");
    assert!(style_handle(&app).is_some());
    let _ = app.update(Message::Undo);
    assert!(beams(&app).is_empty());
    assert!(
        style_handle(&app).is_none(),
        "the conversion's style goes with it"
    );
    assert!(
        app.tabs[i].scene.document.get_entity(line_handle).is_some(),
        "the line is back"
    );
}

#[test]
fn a_beam_edit_the_drawing_cannot_take_changes_nothing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let (handle, mline, record) = beams(&app).remove(0);
    let layer = app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .unwrap()
        .common()
        .layer
        .clone();
    let undo = app.tabs[i].history.undo_stack.len();
    let revision = app.tabs[i].scene.entity_revision;
    let dirty = app.tabs[i].dirty;
    select(&mut app, handle);

    app.tabs[i].scene.document.header.insertion_units = 0;
    let _ = app.update(Message::PropGeomInput {
        field: "struct_width",
        value: "40".to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit("struct_width"));
    assert!(last_error(&app).contains("UNITS"), "{}", last_error(&app));

    let (_, after, after_record) = beams(&app).remove(0);
    assert_eq!(after_record, record);
    assert_eq!(after.scale_factor, mline.scale_factor);
    assert_eq!(vertex_points(&after), vertex_points(&mline));
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .common()
            .layer,
        layer
    );
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert_eq!(app.tabs[i].scene.entity_revision, revision);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn a_units_change_while_beam_runs_is_used_by_the_beam_committed_next() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    app.tabs[i].scene.document.header.insertion_units = 4;
    type_line(&mut app, "1000,0");
    type_line(&mut app, "");

    let beams = beams(&app);
    assert_eq!(beams.len(), 1);
    assert!(
        (beams[0].1.scale_factor - 300.0).abs() < 1e-9,
        "30 cm in a millimetre drawing: {}",
        beams[0].1.scale_factor
    );
    assert_eq!(vertex_points(&beams[0].1)[1], DVec3::new(1000.0, 0.0, 0.0));
}

/// Whether an entity takes its colour, linetype, line weight, transparency and
/// linetype scale from its layer.
fn is_bylayer(common: &codec::entities::EntityCommon) -> bool {
    common.color == Color::ByLayer
        && common.linetype.is_empty()
        && common.line_weight == LineWeight::ByLayer
        && common.transparency == Transparency::ByLayer
        // His drawings' imperial linetypes in a metre drawing.
        && common.linetype_scale == 1.0 / 25.4
}

fn history_texts(app: &OpenCADStudio) -> Vec<String> {
    app.command_line
        .history
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

fn set_red(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(handle) {
        entity.common_mut().color = Color::Index(1);
    }
}

fn colour_of(app: &OpenCADStudio, handle: Handle) -> Color {
    app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("the entity is in the drawing")
        .common()
        .color
        .clone()
}

fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

/// A line on the active tab from `a` to `b` (metres), with no record.
fn line_between(app: &mut OpenCADStudio, a: (f64, f64), b: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let mut line = Line::default();
    line.start = codec::types::Vector3::new(a.0, a.1, 0.0);
    line.end = codec::types::Vector3::new(b.0, b.1, 0.0);
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

#[test]
fn drawn_and_converted_beams_take_their_look_from_the_layer() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.current_entity_color = Color::Index(1);
    let line = line_between(&mut app, (0.0, 0.0), (4.0, 0.0));
    set_red(&mut app, line);
    assert_eq!(colour_of(&app, line), Color::Index(1), "the line is red");

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "30x70");
    type_line(&mut app, "0,0");
    type_line(&mut app, "10,0");
    type_line(&mut app, "");
    let (drawn, _, _) = beams(&app).remove(0);
    assert!(
        is_bylayer(
            app.tabs[i]
                .scene
                .document
                .get_entity(drawn)
                .unwrap()
                .common()
        ),
        "a drawn beam is ByLayer whatever the current colour"
    );

    type_line(&mut app, "C");
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM is running")
        .on_selection_complete(vec![line]);
    type_line(&mut app, "");
    let converted: Vec<Handle> = beams(&app)
        .into_iter()
        .map(|(handle, _, _)| handle)
        .filter(|handle| *handle != drawn)
        .collect();
    assert_eq!(converted.len(), 1, "the red line became a beam");
    assert!(
        is_bylayer(
            app.tabs[i]
                .scene
                .document
                .get_entity(converted[0])
                .unwrap()
                .common()
        ),
        "a converted beam is ByLayer too"
    );
}

#[test]
fn convert_keeps_an_existing_beams_record_and_converts_a_plain_line() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let (beam, before, record) = beams(&app).remove(0);
    let line = line_between(&mut app, (0.0, 5.0), (10.0, 5.0));

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "C");
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM is running")
        .on_selection_complete(vec![beam, line]);
    type_line(&mut app, "");

    assert_eq!(beams(&app).len(), 2, "the line became a beam");
    assert!(
        beams(&app).iter().any(|(handle, _, _)| *handle == beam),
        "the structural beam keeps its handle and record"
    );
    let found = beams(&app);
    let (_, after, after_record) = found
        .iter()
        .find(|(handle, _, _)| *handle == beam)
        .expect("existing beam");
    assert_eq!(after_record, &record);
    assert_eq!(after, &before);
}

#[test]
fn a_convert_the_drawing_refuses_leaves_no_attach_target_behind() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    let mut layer = codec::tables::Layer::new("Locked");
    layer.flags.locked = true;
    app.tabs[i].scene.document.layers.add_or_replace(layer);
    let line = line_between(&mut app, (0.0, 0.0), (10.0, 0.0));
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(line) {
        entity.common_mut().layer = "Locked".to_owned();
    }
    fit(&mut app);

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "C");
    app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("BEAM is running")
        .on_selection_complete(vec![line]);
    type_line(&mut app, "");
    assert!(last_error(&app).contains("locked"), "{}", last_error(&app));
    assert!(beams(&app).is_empty(), "nothing was converted");

    app.snapper.enabled = [crate::snap::SnapType::Intersection].into_iter().collect();
    point_at(&mut app, DVec3::new(5.0, 0.1, 0.0));
    assert!(
        app.tabs[i].snap_result.is_none(),
        "the refused beam offers no centreline snap"
    );
}

#[test]
fn a_beam_on_an_existing_style_undoes_as_a_delta_step() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let first = app.tabs[i]
        .history
        .undo_stack
        .last()
        .expect("the first beam is an undo step");
    assert!(
        matches!(
            first,
            crate::app::document::HistorySnapshot::Delta(delta) if delta.structure.is_some()
        ),
        "the first beam creates the style and keeps a structure image"
    );

    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "0,5");
    type_line(&mut app, "10,5");
    type_line(&mut app, "");
    assert_eq!(beams(&app).len(), 2);
    let second = app.tabs[i]
        .history
        .undo_stack
        .last()
        .expect("the second beam is an undo step");
    assert!(
        matches!(
            second,
            crate::app::document::HistorySnapshot::Delta(delta) if delta.structure.is_none()
        ),
        "a beam on the existing style needs no structure image"
    );
}

#[test]
fn a_beam_size_edit_undoes_and_redoes_in_one_step_each() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let (handle, _, _) = beams(&app).remove(0);
    select(&mut app, handle);
    let undo_before = app.tabs[i].history.undo_stack.len();

    type_in(&mut app, "struct_width", "40");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
    assert!((beams(&app)[0].1.scale_factor - 0.4).abs() < 1e-12);

    let _ = app.update(Message::Undo);
    assert!((beams(&app)[0].1.scale_factor - 0.3).abs() < 1e-12);
    assert_eq!(beams(&app)[0].2, beam_record(30.0, 70.0, BeamKind::Dropped));

    let _ = app.update(Message::Redo);
    assert!((beams(&app)[0].1.scale_factor - 0.4).abs() < 1e-12);
    assert_eq!(beams(&app)[0].2, beam_record(40.0, 70.0, BeamKind::Dropped));
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before + 1,
        "the redo is the same single step"
    );
}

#[test]
fn the_beam_style_needs_no_rewrite_once_drawn_exact() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    assert!(
        !crate::modules::structure::beam::style_is_ready(&app.tabs[i].scene.document),
        "there is no style before a beam"
    );
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    assert!(
        crate::modules::structure::beam::style_is_ready(&app.tabs[i].scene.document),
        "the drawn style is exact"
    );
    // A style whose elements were changed is rewritten by the next beam, so it
    // is not ready and that commit keeps a structure image.
    let style = style_handle(&app).expect("the style exists");
    if let Some(ObjectType::MLineStyle(changed)) =
        app.tabs[i].scene.document.objects.get_mut(&style)
    {
        changed.elements.truncate(1);
    }
    assert!(
        !crate::modules::structure::beam::style_is_ready(&app.tabs[i].scene.document),
        "a changed style is not ready"
    );
}

#[test]
fn redo_brings_back_the_beam_style_with_its_first_beam() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    let style = style_handle(&app).expect("the first beam created the style");

    let _ = app.update(Message::Undo);
    assert!(style_handle(&app).is_none(), "undo removes the style");
    let _ = app.update(Message::Redo);
    assert_eq!(
        style_handle(&app),
        Some(style),
        "redo restores the same style"
    );
    assert_eq!(beams(&app).len(), 1);
    assert_eq!(
        beams(&app)[0].1.style_handle,
        Some(style),
        "the beam draws with the restored style"
    );
}

/// The corners of the one slab in the drawing, in the order they were drawn.
fn slab_corners(app: &OpenCADStudio) -> Vec<(f64, f64)> {
    let slabs: Vec<LwPolyline> = app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| {
            let EntityType::LwPolyline(poly) = entity else {
                return None;
            };
            let record = StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten()?;
            matches!(record, StructRecord::Object(StructKind::Slab { .. })).then(|| poly.clone())
        })
        .collect();
    assert_eq!(slabs.len(), 1, "one slab in the drawing");
    slabs[0]
        .vertices
        .iter()
        .map(|v| (v.location.x, v.location.y))
        .collect()
}

/// Two beams that cross mid-span with no shared vertex: (0,0)-(10,0) and
/// (5,-5)-(5,5), crossing at (5,0).
fn draw_crossing_beams(app: &mut OpenCADStudio) {
    draw_beam_then_fit(app, &["0,0", "10,0"]);
    draw_beam_then_fit(app, &["5,-5", "5,5"]);
}

#[test]
fn a_beam_end_clicked_inside_the_overlap_of_two_beams_ends_exactly_on_their_crossing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    // The UTM origin is the existing plot regression's (500000.3,4500000.3).
    // Translating the two runs (0,0)-(10,0), (5,-5)-(5,5) gives (x+5,y).
    let (x, y) = (500_000.3_f64, 4_500_000.3_f64);
    draw_beam_then_fit(
        &mut app,
        &[&format!("{x},{y}"), &format!("{},{y}", x + 10.0)],
    );
    draw_beam_then_fit(
        &mut app,
        &[
            &format!("{},{}", x + 5.0, y - 5.0),
            &format!("{},{}", x + 5.0, y + 5.0),
        ],
    );
    app.snapper.enabled = [crate::snap::SnapType::Intersection].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, &format!("{},{}", x + 2.0, y + 4.0));
    let cursor = DVec3::new(x + 5.002, y + 0.002, 0.0);
    point_at(&mut app, cursor);
    let hit = app.tabs[i]
        .snap_result
        .expect("the centreline intersection");
    assert_eq!(hit.snap_type, crate::snap::SnapType::Intersection);
    assert!((hit.world - DVec3::new(x + 5.0, y, 0.0)).length() <= 1e-9);
    click(&mut app);
    type_line(&mut app, "");

    let found = beams(&app);
    assert_eq!(found.len(), 3);
    assert!((vertex_points(&found[2].1)[1] - DVec3::new(x + 5.0, y, 0.0)).length() <= 1e-9);
    assert_eq!(
        found[0].1.vertices.len(),
        2,
        "the through beams are not split"
    );
    assert_eq!(found[1].1.vertices.len(), 2);

    let _ = app.update(Message::ToggleSnapEnabled);
    point_at(&mut app, cursor);
    assert!(app.tabs[i].snap_result.is_none());
    let raw = app.tabs[i].last_cursor_world;
    assert!((raw - cursor).length() < 1e-6);
    assert_ne!(raw, hit.world);
    click(&mut app);
    assert_eq!(app.last_point, Some(raw));
}

#[test]
fn a_slab_corner_clicked_inside_the_overlap_of_two_beams_lands_exactly_on_their_crossing() {
    let mut app = fresh_app(6);
    let i = app.active_tab;
    draw_crossing_beams(&mut app);

    app.snapper.enabled = [crate::snap::SnapType::Intersection].into_iter().collect();
    let _ = app.run_command_line("SLAB");
    type_line(&mut app, "10,0");
    type_line(&mut app, "10,5");
    type_line(&mut app, "5,5");
    point_at(&mut app, DVec3::new(5.002, 0.002, 0.0));
    assert_eq!(
        app.tabs[i].snap_result.unwrap().snap_type,
        crate::snap::SnapType::Intersection
    );
    click(&mut app);
    type_line(&mut app, ""); // Enter closes the boundary
    type_line(&mut app, ""); // Enter at the prompt ends SLAB

    assert_eq!(
        slab_corners(&app),
        vec![(10.0, 0.0), (10.0, 5.0), (5.0, 5.0), (5.0, 0.0)],
        "the last corner is exactly the crossing"
    );
}

#[test]
fn mledit_leaves_structural_beams_to_the_structure_and_says_so() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let _ = app.run_command_line("MLEDIT");
    assert!(history_texts(&app)
        .iter()
        .any(|text| text.contains("MLEDIT does not edit them")));
}

#[test]
fn a_beam_second_point_obeys_ortho_with_a_centreline_nearby() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "10,0"]);
    app.snapper.enabled.clear();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "5,5");
    let _ = app.update(Message::ToggleOrtho);
    point_at(&mut app, DVec3::new(5.1, 0.1, 0.0));
    click(&mut app);
    let point = app.last_point.expect("the ortho point");
    // Vertical ortho through (5,5) keeps x=5 and the cursor's y=0.1.
    assert_eq!(point.x, 5.0);
    assert!((point.y - 0.1).abs() < 1e-6);
    type_line(&mut app, "");
    assert_eq!(vertex_points(&beams(&app)[1].1)[1], point);
}

#[test]
fn structural_centreline_pieces_are_hidden_unplotted_and_not_pickable() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let i = app.active_tab;
    let handle = beams(&app)[0].0;
    let wires = app.tabs[i].scene.wire_models_for(&[handle]);
    let pieces: Vec<_> = wires.iter().filter(|wire| wire.snap_only).collect();
    assert_eq!(pieces.len(), 1);
    for piece in pieces {
        assert!(
            !piece.display_visible,
            "the renderer must skip the centreline"
        );
        assert!(!piece.plot_visible);
        assert!(piece.fill_tris.is_empty());
        assert!(piece.pick_tris.is_empty());
        // The one source segment (0,0)-(6,0) has this exact XY box.
        assert_eq!(piece.aabb, [0.0, 0.0, 6.0, 0.0]);
    }
    let plot = app.extents_plot_job().expect("the beam plot");
    assert!(!plot.content.wires.is_empty(), "the beam faces still plot");
    assert!(plot
        .content
        .wires
        .iter()
        .all(|item| !item.wire().wire.snap_only));

    app.snapper.snap_enabled = false;
    point_at(&mut app, DVec3::new(3.0, 0.0, 0.0));
    click(&mut app);
    assert!(
        app.tabs[i].scene.selected.is_empty(),
        "a centreline click picks nothing"
    );
    let _ = app.update(Message::CommandEscape);

    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let project = |world| {
        let pixel = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(world, bounds)
            .expect("a box corner");
        Point::new(pixel.x, pixel.y)
    };
    // Both boxes exclude the faces y=+/-0.15. The window encloses the whole
    // centreline; the crossing box cuts only its middle (2,0)-(4,0).
    for (a, b, crossing) in [
        (
            DVec3::new(-1.0, 0.05, 0.0),
            DVec3::new(7.0, -0.05, 0.0),
            false,
        ),
        (
            DVec3::new(2.0, 0.05, 0.0),
            DVec3::new(4.0, -0.05, 0.0),
            true,
        ),
    ] {
        let (taken, _) =
            app.box_selection_handles(i, &None, bounds, project(a), project(b), crossing);
        assert!(
            taken.is_empty(),
            "a centreline-only box picks nothing: {taken:?}"
        );
    }
}

#[test]
fn an_off_beam_layer_offers_no_centreline_snap() {
    let mut app = fresh_app(6);
    draw_beam_then_fit(&mut app, &["0,0", "6,0"]);
    let i = app.active_tab;
    let handle = beams(&app)[0].0;
    let layer = app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .unwrap()
        .common()
        .layer
        .clone();
    app.snapper.enabled = [crate::snap::SnapType::Midpoint].into_iter().collect();
    let _ = app.run_command_line("BEAM");
    type_line(&mut app, "3,4");
    point_at(&mut app, DVec3::new(3.002, 0.002, 0.0));
    let hit = app.tabs[i]
        .snap_result
        .expect("the visible centreline midpoint");
    assert_eq!(hit.snap_type, crate::snap::SnapType::Midpoint);
    // Half of the source segment (0,0)-(6,0) is exactly (3,0).
    assert_eq!(hit.world, DVec3::new(3.0, 0.0, 0.0));
    let _ = app.update(Message::LayerToggleVisible(layer.clone()));
    assert!(
        app.tabs[i]
            .scene
            .document
            .layers
            .get(&layer)
            .unwrap()
            .flags
            .off
    );
    point_at(&mut app, DVec3::new(3.002, 0.002, 0.0));
    assert!(app.tabs[i].snap_result.is_none());
}

#[test]
fn an_inverted_beam_preview_draws_while_its_upper_height_exceeds_the_depth() {
    let mut app = fresh_app(6);
    let _ = app.run_command_line("BEAM");
    // Upper 50 cm over a 30 cm depth: the commit is refused, the rubber band still draws.
    for text in ["K", "I", "25x30", "0,0"] {
        type_line(&mut app, text);
    }
    let i = app.active_tab;
    let preview = app
        .dyn_command_preview_wires(i, DVec3::new(4.0, 0.0, 0.0))
        .into_iter()
        .find(|wire| wire.name == "beam_preview");
    assert!(preview.is_some());
    type_line(&mut app, "4,0");
    type_line(&mut app, "");
    assert!(beams(&app).is_empty());
}
