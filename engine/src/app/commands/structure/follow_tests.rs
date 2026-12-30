//! S1-F through commands, Properties, control delete and the viewport grip owner.

use codec::entities::hatch::BoundaryEdge;
use codec::entities::Line;
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::scene::pick::grip::GripEdit;
use crate::structural::{ColumnState, PieceKind, StructKind, StructRecord};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_owned()));
    let _ = app.update(Message::CommandSubmit);
}

fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
    let _ = app.feed_command(StepInput::Point(DVec3::new(x, y, 0.0)));
}

fn command(app: &mut OpenCADStudio, name: &str) {
    let _ = app.run_command_line(name);
}

fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(handles);
    app.tabs[i].properties.source_handles = handles.to_vec();
}

fn steps(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

fn record(app: &OpenCADStudio, handle: Handle) -> StructRecord {
    StructRecord::read(doc(app), handle)
        .expect("readable record")
        .expect("structural entity")
}

fn objects(app: &OpenCADStudio, kind: fn(&StructKind) -> bool) -> Vec<Handle> {
    doc(app)
        .entities()
        .filter_map(
            |entity| match StructRecord::from_xdata(&entity.common().extended_data) {
                Ok(Some(StructRecord::Object(ref object))) if kind(object) => {
                    Some(entity.common().handle)
                }
                _ => None,
            },
        )
        .collect()
}

fn is_column(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Column { .. })
}
fn is_wall(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Wall { .. })
}
fn is_slab(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Slab { .. })
}
fn is_opening(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Opening)
}

fn pieces(app: &OpenCADStudio, object: Handle) -> Vec<(PieceKind, EntityType)> {
    let mut pieces = doc(app)
        .entities()
        .filter_map(
            |entity| match StructRecord::from_xdata(&entity.common().extended_data) {
                Ok(Some(StructRecord::Piece { part, parent })) if parent == object => {
                    Some((part, entity.clone()))
                }
                _ => None,
            },
        )
        .collect::<Vec<_>>();
    pieces.sort_by_key(|(_, entity)| entity.common().handle.value());
    pieces
}

fn drawing(app: &OpenCADStudio) -> Vec<(Handle, EntityType)> {
    let mut entities = doc(app)
        .entities()
        .map(|entity| (entity.common().handle, crate::structural::without_path_ids(entity.clone())))
        .collect::<Vec<_>>();
    entities.sort_by_key(|(handle, _)| handle.value());
    entities
}

fn has_message(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line
        .history
        .iter()
        .any(|entry| entry.text.contains(text))
}

fn property(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

fn column(app: &mut OpenCADStudio) -> Handle {
    command(app, "COLUMN");
    for text in ["W", "30", "D", "60", "0,0", ""] {
        type_line(app, text);
    }
    objects(app, is_column)[0]
}

fn wall(app: &mut OpenCADStudio) -> Handle {
    command(app, "WALL");
    for text in ["25", "0,0", "5,0", ""] {
        type_line(app, text);
    }
    objects(app, is_wall)[0]
}

fn beam(app: &mut OpenCADStudio, from: &str, to: &str) -> Handle {
    let before = objects(app, |kind| matches!(kind, StructKind::Beam { .. }));
    command(app, "BEAM");
    for text in ["30x70", "K", "D", from, to, "", ""] {
        type_line(app, text);
    }
    objects(app, |kind| matches!(kind, StructKind::Beam { .. }))
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("new beam")
}

fn slab(app: &mut OpenCADStudio) -> Handle {
    command(app, "SLAB");
    for text in ["0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(app, text);
    }
    objects(app, is_slab)[0]
}

fn two_bays(app: &mut OpenCADStudio) -> (Handle, Handle) {
    for (from, to) in [
        ("0,0", "6,0"),
        ("6,0", "6,4"),
        ("6,4", "0,4"),
        ("0,4", "0,0"),
    ] {
        beam(app, from, to);
    }
    let divider = beam(app, "3,0", "3,4");
    (divider, slab(app))
}

fn move_handles(app: &mut OpenCADStudio, handles: &[Handle], x: f64, y: f64) {
    select(app, handles);
    command(app, "MOVE");
    point(app, 0.0, 0.0);
    point(app, x, y);
}

fn copy_handles(app: &mut OpenCADStudio, handles: &[Handle]) {
    select(app, handles);
    command(app, "COPY");
    point(app, 0.0, 0.0);
    point(app, 5.0, 3.0);
    type_line(app, "");
}

fn assert_near(actual: f64, expected: f64) {
    // Same coordinate-comparison tolerance as wall_tests.rs and slab_tests.rs.
    assert!((actual - expected).abs() < 1.0e-9, "{actual} != {expected}");
}

#[test]
fn beam_cuts_follow_column_edits_erase_oops_and_main_beam_width_in_one_step() {
    use crate::modules::structure::ribbon::StructureField;
    let mut app = fresh_app();
    let col = column(&mut app);
    let member = beam(&mut app, "0,0", "6,0");
    let lines = |app: &OpenCADStudio, handle| {
        let Some(EntityType::MLine(mline)) = doc(app).get_entity(handle) else {
            panic!("beam");
        };
        crate::entities::mline::mline_lines(mline, doc(app))
            .into_iter()
            .map(|line| line.points)
            .collect::<Vec<_>>()
    };
    let vertices = |app: &OpenCADStudio, handle| {
        let Some(EntityType::MLine(mline)) = doc(app).get_entity(handle) else {
            panic!("beam");
        };
        mline
            .vertices
            .iter()
            .map(|v| v.position)
            .collect::<Vec<_>>()
    };
    let original_vertices = vertices(&app, member);
    let count = steps(&app);
    move_handles(&mut app, &[col], 0.1, 0.0);
    assert_eq!(steps(&app), count + 1);
    // The 30 cm column moved .1 m: its right face is .1 + .15 = .25 m.
    for line in lines(&app, member) {
        assert_near(line[0][0], 0.25);
    }
    assert_eq!(vertices(&app, member), original_vertices);
    // On the Structure tab, selected as a click does, so the ribbon shows the
    // column's Options.
    let structure = crate::modules::registry::all_modules()
        .iter()
        .position(|module| module.id() == "structure")
        .expect("the Structure tab");
    let _ = app.update(Message::RibbonSelectTab(structure));
    let request = serde_json::json!({
        "op": "select",
        "handles": [format!("{:X}", col.value())],
        "clear": false,
    });
    assert_eq!(app.automation_op(&request.to_string())["ok"], true);
    let _ = app.update(Message::Noop);
    let count = steps(&app);
    let _ = app.update(Message::StructurePanelDraft(
        StructureField::Width,
        "50".into(),
    ));
    let _ = app.update(Message::StructurePanelSubmit(StructureField::Width));
    assert_eq!(steps(&app), count + 1);
    // The new half width is .50/2 = .25, plus the .1 m move = .35 m.
    for line in lines(&app, member) {
        assert_near(line[0][0], 0.35);
    }
    command(&mut app, "U");
    for line in lines(&app, member) {
        assert_near(line[0][0], 0.25);
    }
    select(&mut app, &[col]);
    command(&mut app, "ERASE");
    for line in lines(&app, member) {
        assert_near(line[0][0], 0.0);
    }
    command(&mut app, "OOPS");
    for line in lines(&app, member) {
        assert_near(line[0][0], 0.25);
    }
    assert_eq!(vertices(&app, member), original_vertices);
    let secondary = beam(&mut app, "3,4", "3,0");
    for line in lines(&app, secondary) {
        assert_near(line[1][1], 0.15);
    }
    select(&mut app, &[member]);
    let count = steps(&app);
    property(&mut app, "struct_width", "50");
    assert_eq!(steps(&app), count + 1);
    for line in lines(&app, secondary) {
        assert_near(line[1][1], 0.25);
    }
    command(&mut app, "U");
    for line in lines(&app, secondary) {
        assert_near(line[1][1], 0.15);
    }
    select(&mut app, &[member]);
    command(&mut app, "ERASE");
    for line in lines(&app, secondary) {
        assert_near(line[1][1], 0.0);
    }

    // A 25 cm wall across a beam cuts both faces as a column does, and the cuts
    // follow its MOVE, ERASE and OOPS, each edit one undo step.
    let mut app = fresh_app();
    let member = beam(&mut app, "0,0", "12,0");
    let original_vertices = vertices(&app, member);
    let assert_drawn = |app: &OpenCADStudio, expected: &[(f64, f64)]| {
        for line in lines(app, member) {
            let drawn: Vec<_> = line
                .split(|point| !point.iter().all(|value| value.is_finite()))
                .filter(|piece| !piece.is_empty())
                .map(|piece| (piece[0][0], piece[piece.len() - 1][0]))
                .collect();
            assert_eq!(drawn.len(), expected.len(), "{drawn:?}");
            for ((start, end), (from, to)) in drawn.iter().zip(expected) {
                assert_near(*start, *from);
                assert_near(*end, *to);
            }
        }
    };
    let count = steps(&app);
    command(&mut app, "WALL");
    for text in ["25", "6,-2", "6,2", ""] {
        type_line(&mut app, text);
    }
    assert_eq!(steps(&app), count + 1);
    assert_drawn(&app, &[(0.0, 5.875), (6.125, 12.0)]);
    let wall = objects(&app, is_wall)[0];
    let count = steps(&app);
    move_handles(&mut app, &[wall], 1.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    assert_drawn(&app, &[(0.0, 6.875), (7.125, 12.0)]);
    let count = steps(&app);
    select(&mut app, &[wall]);
    command(&mut app, "ERASE");
    assert_eq!(steps(&app), count + 1);
    assert_drawn(&app, &[(0.0, 12.0)]);
    let count = steps(&app);
    command(&mut app, "OOPS");
    assert_eq!(steps(&app), count + 1);
    assert_drawn(&app, &[(0.0, 6.875), (7.125, 12.0)]);
    assert_eq!(vertices(&app, member), original_vertices);
}

fn assert_hatches_bound(app: &OpenCADStudio, object: Handle) {
    if let Some(EntityType::Insert(insert)) = doc(app).get_entity(object) {
        let outline =
            crate::modules::structure::column::test_support::outline_handle(doc(app), object);
        let (_, hatch) = crate::modules::structure::column::test_support::hatch(doc(app), object);
        assert!(hatch.is_associative);
        assert!(hatch
            .paths
            .iter()
            .all(|path| path.boundary_handles == vec![outline]));
        for entity in doc(app).entities_in_block(&insert.block_name) {
            assert_eq!(
                StructRecord::from_xdata(&entity.common().extended_data).unwrap(),
                None
            );
        }
        assert!(pieces(app, object).is_empty());
        return;
    }
    let owner = doc(app)
        .get_entity(object)
        .expect("object")
        .common()
        .owner_handle;
    let mut hatch_count = 0;
    for (part, piece) in pieces(app, object) {
        assert_eq!(piece.common().owner_handle, owner);
        if part == PieceKind::SlabArea {
            // The pick area is a plain solid fill: it is bound to no boundary entity.
            assert!(matches!(&piece, EntityType::Hatch(hatch) if hatch.is_solid && !hatch.is_associative));
            continue;
        }
        if let EntityType::Hatch(hatch) = piece {
            hatch_count += 1;
            assert!(hatch.is_associative);
            for path in hatch.paths {
                assert_eq!(path.boundary_handles.len(), 1);
                let boundary = path.boundary_handles[0];
                let Some(EntityType::LwPolyline(poly)) = doc(app).get_entity(boundary) else {
                    panic!("polyline boundary")
                };
                if boundary != object {
                    assert!(
                        matches!(record(app, boundary), StructRecord::Piece { parent, .. } if parent == object)
                    );
                }
                let vertices = path
                    .edges
                    .iter()
                    .flat_map(|edge| match edge {
                        BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
                        _ => panic!("structural polyline hatch path"),
                    })
                    .collect::<Vec<_>>();
                assert_eq!(vertices.len(), poly.vertices.len());
                for vertex in &vertices {
                    assert!(poly
                        .vertices
                        .iter()
                        .any(|point| (point.location.x - vertex.x).abs() < 1.0e-9
                            && (point.location.y - vertex.y).abs() < 1.0e-9));
                }
            }
        }
    }
    assert!(hatch_count > 0, "the object has its hatch pieces");
}

fn band_boxes(app: &OpenCADStudio, object: Handle) -> Vec<[f64; 4]> {
    let mut bands = pieces(app, object)
        .into_iter()
        .filter_map(|(part, entity)| match (part, entity) {
            (PieceKind::SolidBand, EntityType::LwPolyline(poly)) => {
                let xs = poly.vertices.iter().map(|vertex| vertex.location.x);
                let ys = poly.vertices.iter().map(|vertex| vertex.location.y);
                Some([
                    xs.clone().fold(f64::INFINITY, f64::min),
                    ys.clone().fold(f64::INFINITY, f64::min),
                    xs.fold(f64::NEG_INFINITY, f64::max),
                    ys.fold(f64::NEG_INFINITY, f64::max),
                ])
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    bands.sort_by(|a, b| a[0].total_cmp(&b[0]));
    bands
}

fn assert_boxes(actual: Vec<[f64; 4]>, expected: &[[f64; 4]]) {
    assert_eq!(actual.len(), expected.len());
    for (actual, expected) in actual.iter().zip(expected) {
        for (actual, expected) in actual.iter().zip(expected) {
            assert_near(*actual, *expected);
        }
    }
}

fn stretch_right_side(app: &mut OpenCADStudio, dx: f64, dy: f64) {
    select(app, &[]);
    command(app, "STRETCH");
    // A 30x60 cm column centred at zero has its right side at x=.15,
    // y=-.30..+.30. This crossing window includes just those two corners.
    point(app, 0.2, 0.4);
    point(app, 0.1, -0.4);
    type_line(app, "");
    point(app, 0.0, 0.0);
    point(app, dx, dy);
}

fn move_vertex_grip(app: &mut OpenCADStudio, handle: Handle, vertex: usize, to: DVec3) {
    let i = app.active_tab;
    let origin = match doc(app).get_entity(handle).expect("gripped entity") {
        EntityType::LwPolyline(poly) => {
            let from = poly.vertices[vertex].location;
            DVec3::new(from.x, from.y, poly.elevation)
        }
        EntityType::Insert(insert) => {
            assert_eq!(vertex, 0, "only the insertion grip");
            let p = codec::types::Matrix3::arbitrary_axis(insert.normal) * insert.insert_point;
            DVec3::new(p.x, p.y, p.z)
        }
        _ => panic!("polyline or INSERT"),
    };
    let _ = app.run_command_line("ZOOM EXTENTS");
    app.tabs[i].active_grip = Some(GripEdit::single(handle, vertex, false, origin));
    let cursor = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(to, Rectangle::with_size(Size::new(800.0, 600.0)))
        .expect("point in view");
    let _ = app.on_grip_move_exact(Point::new(cursor.x, cursor.y), to);
}

fn grip_vertex(app: &mut OpenCADStudio, handle: Handle, vertex: usize, to: DVec3) {
    move_vertex_grip(app, handle, vertex, to);
    let _ = app.update(Message::ViewportLeftRelease);
}

#[test]
fn move_column_follows_hatch_in_one_step_and_replays_exactly() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    let after = drawing(&app);
    assert_ne!(after, before);
    assert_hatches_bound(&app, object);
    let poly = crate::modules::structure::column::test_support::outline(doc(&app), object);
    // Centre (5,3), half sizes .15 and .30 metres.
    assert_near(poly.vertices[0].location.x, 4.85);
    assert_near(poly.vertices[0].location.y, 2.70);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    command(&mut app, "MREDO 1");
    assert_eq!(drawing(&app), after);
}

#[test]
fn move_polyline_and_line_walls_follows_outlines_and_bound_hatch() {
    for line_wall in [false, true] {
        let mut app = fresh_app();
        let object = if line_wall {
            // Synthetic imported LINE wall, committed through the app owner;
            // Properties regeneration supplies its initial drawing pieces.
            let mut line = Line::from_points(Vector3::ZERO, Vector3::new(5.0, 0.0, 0.0));
            line.common.layer = "STR WALL 25".to_owned();
            StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Continuous,
            })
            .write_xdata(&mut line.common.extended_data)
            .unwrap();
            let handle = app
                .commit_entity_handle(EntityType::Line(line))
                .expect("LINE wall");
            select(&mut app, &[handle]);
            property(&mut app, "struct_thickness", "25");
            handle
        } else {
            wall(&mut app)
        };
        let before = pieces(&app, object);
        assert_eq!(before.len(), 2, "one outline and one state hatch");
        let count = steps(&app);
        move_handles(&mut app, &[object], 5.0, 3.0);
        assert_eq!(steps(&app), count + 1);
        assert_eq!(pieces(&app, object).len(), before.len());
        for ((_, before), (_, after)) in before.iter().zip(pieces(&app, object)) {
            assert_eq!(before.common().handle, after.common().handle);
            if let (EntityType::LwPolyline(before), EntityType::LwPolyline(after)) = (before, after)
            {
                for (before, after) in before.vertices.iter().zip(after.vertices) {
                    assert_near(after.location.x, before.location.x + 5.0);
                    assert_near(after.location.y, before.location.y + 3.0);
                }
            }
        }
        assert_hatches_bound(&app, object);
    }
}

#[test]
fn move_opening_diagonals_and_multi_bay_slab_pieces_follow() {
    let mut app = fresh_app();
    command(&mut app, "OPENING");
    for text in ["0,0", "2,1", ""] {
        type_line(&mut app, text);
    }
    let opening = objects(&app, is_opening)[0];
    move_handles(&mut app, &[opening], 5.0, 3.0);
    let diagonals = pieces(&app, opening);
    assert_eq!(diagonals.len(), 2);
    // Commit diagonals (0,0)->(2,1) and (2,0)->(0,1), plus MOVE (5,3).
    for ((_, diagonal), (from, to)) in diagonals
        .into_iter()
        .zip([((5.0, 3.0), (7.0, 4.0)), ((7.0, 3.0), (5.0, 4.0))])
    {
        let EntityType::Line(line) = diagonal else {
            panic!("diagonal")
        };
        assert_near(line.start.x, from.0);
        assert_near(line.start.y, from.1);
        assert_near(line.end.x, to.0);
        assert_near(line.end.y, to.1);
    }
    let mut app = fresh_app();
    let (_, slab) = two_bays(&mut app);
    let all_objects = doc(&app)
        .entities()
        .filter_map(|entity| {
            StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten()
                .map(|_| entity.common().handle)
        })
        .collect::<Vec<_>>();
    let rib_marks = |app: &OpenCADStudio| -> Vec<EntityType> {
        pieces(app, slab)
            .into_iter()
            .filter(|(part, _)| *part == PieceKind::RibMark)
            .map(|(_, entity)| entity)
            .collect()
    };
    let rib_before = rib_marks(&app);
    assert_eq!(rib_before.len(), 2, "the rib type's label and its Z line");
    let count = steps(&app);
    move_handles(&mut app, &all_objects, 5.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    // Two bays: 2 pick areas (the interior beam's faces split the area) + 2 bands + 2 ribs + mark (7),
    // plus the rib type's label and its Z line (2) = 9.
    assert_eq!(pieces(&app, slab).len(), 9);
    // The label's alignment point and the Z's four vertices are where they were plus MOVE (5, 3).
    let rib_after = rib_marks(&app);
    assert_eq!(rib_after.len(), 2);
    // The pieces are regenerated by the move, so a mark is paired with its own kind.
    let (mut labels, mut lines) = (0, 0);
    for (before, after) in rib_before.iter().zip(&rib_after) {
        match (before, after) {
            (EntityType::Text(before), EntityType::Text(after)) => {
                let (before, after) = (
                    before.alignment_point.expect("a justified label"),
                    after.alignment_point.expect("a justified label"),
                );
                assert_near(after.x, before.x + 5.0);
                assert_near(after.y, before.y + 3.0);
                labels += 1;
            }
            (EntityType::LwPolyline(before), EntityType::LwPolyline(after)) => {
                assert_eq!(before.vertices.len(), 4);
                assert_eq!(after.vertices.len(), 4);
                for (before, after) in before.vertices.iter().zip(&after.vertices) {
                    assert_near(after.location.x, before.location.x + 5.0);
                    assert_near(after.location.y, before.location.y + 3.0);
                }
                lines += 1;
            }
            other => panic!("a rib mark is a text or a polyline: {other:?}"),
        }
    }
    assert_eq!((labels, lines), (1, 1));
    // Each face inset is .30/2 + .30 = .45 m; add MOVE (5,3).
    assert_boxes(
        band_boxes(&app, slab),
        &[[5.45, 3.45, 7.55, 6.55], [8.45, 3.45, 10.55, 6.55]],
    );
    assert_hatches_bound(&app, slab);
}

#[test]
fn move_beam_refuses_a_slab_subtraction_failure_without_changing_the_edit_state() {
    let mut app = fresh_app();
    let member = beam(&mut app, "0,0", "6,0");
    let object = slab(&mut app);
    assert!(pieces(&app, object)
        .iter()
        .any(|(part, _)| *part == PieceKind::SolidBand));
    let i = app.active_tab;
    // A repeated first vertex keeps the 6x4 region and centroid, but edge 0
    // has length zero: polygon subtraction must refuse ZeroLengthEdge { index: 0 }.
    if let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(object) {
        let first = poly.vertices[0].clone();
        poly.vertices.insert(0, first);
    }
    app.tabs[i].dirty = false;
    select(&mut app, &[member]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    // The state the refused commit must leave as it found it.
    let before = drawing(&app);
    let selected = app.tabs[i].scene.selected.clone();
    let count = steps(&app);
    let revision = app.tabs[i].edit_revision;
    let dirty = app.tabs[i].dirty;
    // MOVE (0,1) puts the support at (0,1)..(6,1), still inside the slab.
    point(&mut app, 0.0, 1.0);
    let reason = format!(
        "Slab {}: {}",
        crate::structural::model::tag(object),
        kernel::geom2d::InsetError::ZeroLengthEdge { index: 0 }
    );
    assert!(
        has_message(&app, &reason),
        "{:?}",
        app.command_line.last_error
    );
    assert_eq!(drawing(&app), before);
    // The rollback keeps the selection; ending MOVE then drops it into
    // "Previous" as every command end does.
    assert!(app.tabs[i].scene.selected.is_empty());
    assert_eq!(
        app.tabs[i].scene.prev_selection,
        selected.iter().copied().collect::<Vec<_>>()
    );
    assert_eq!(steps(&app), count);
    assert_eq!(app.tabs[i].edit_revision, revision);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn move_beam_keeps_a_slab_that_never_had_its_band() {
    let mut app = fresh_app();
    let member = beam(&mut app, "0,0", "6,0");
    let object = slab(&mut app);
    let i = app.active_tab;
    let band: Vec<Handle> = pieces(&app, object)
        .into_iter()
        .filter(|(part, _)| matches!(part, PieceKind::SolidBand | PieceKind::Ribs))
        .map(|(_, entity)| entity.common().handle)
        .collect();
    assert!(!band.is_empty());
    app.tabs[i].scene.erase_entities(&band);
    if let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(object) {
        let first = poly.vertices[0].clone();
        poly.vertices.insert(0, first);
    }
    let count = steps(&app);
    move_handles(&mut app, &[member], 0.0, 1.0);
    // Nothing would be lost, so the band failure does not refuse the move.
    assert_eq!(steps(&app), count + 1, "{:?}", app.command_line.last_error);
    assert!(doc(&app).get_entity(object).is_some());
    assert!(!pieces(&app, object)
        .iter()
        .any(|(part, _)| matches!(part, PieceKind::SolidBand | PieceKind::Ribs)));
}

#[test]
fn move_beam_among_unrelated_structural_objects_changes_only_its_slab_dependents() {
    let mut app = fresh_app();
    let (divider, object) = two_bays(&mut app);
    let handles = doc(&app)
        .entities()
        .filter_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(_)))
            )
            .then(|| format!("{:X}", entity.common().handle.value()))
        })
        .collect::<Vec<_>>();
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    // ARRAYRECT's 3x4 grid gives 12 frames: 5 beams + 1 slab each = 72 objects.
    // Spacing 100 keeps the other 11 frames clear of the 6x4 source frame.
    let request = serde_json::json!({
        "protocol":1, "op":"entities_transform", "request_id":"unrelated-structure",
        "document_id":state["document_id"], "handles":handles, "action":"array",
        "rows":3, "columns":4, "row_spacing":100, "column_spacing":100
    });
    let response = app.automation_op(&request.to_string());
    assert_eq!(response["ok"], true, "{response}");
    assert_eq!(objects(&app, is_slab).len(), 12);
    let before = drawing(&app)
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let old_pieces = pieces(&app, object)
        .into_iter()
        .map(|(_, entity)| entity.common().handle)
        .collect::<Vec<_>>();
    move_handles(&mut app, &[divider], 1.0, 0.0);
    let after = drawing(&app)
        .into_iter()
        .collect::<std::collections::BTreeMap<_, _>>();
    let new_pieces = pieces(&app, object)
        .into_iter()
        .map(|(_, entity)| entity.common().handle)
        .collect::<Vec<_>>();
    let removed = before
        .keys()
        .copied()
        .filter(|handle| !after.contains_key(handle))
        .collect::<Vec<_>>();
    let added = after
        .keys()
        .copied()
        .filter(|handle| !before.contains_key(handle))
        .collect::<Vec<_>>();
    let modified = before
        .iter()
        .filter_map(|(handle, entity)| {
            after
                .get(handle)
                .is_some_and(|current| current != entity)
                .then_some(*handle)
        })
        .collect::<Vec<_>>();
    assert_ne!(new_pieces, old_pieces);
    assert_eq!(removed, old_pieces);
    assert_eq!(added, new_pieces);
    assert_eq!(modified, vec![divider]);
}

#[test]
fn move_interior_beam_regenerates_two_bays_and_undo_restores_pieces() {
    let mut app = fresh_app();
    let (divider, slab) = two_bays(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    move_handles(&mut app, &[divider], 1.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    // Divider moves x=3 -> 4; hollow-zone inset is .30/2+.30=.45 m.
    assert_boxes(
        band_boxes(&app, slab),
        &[[0.45, 0.45, 3.55, 3.55], [4.45, 0.45, 5.55, 3.55]],
    );
    assert_hatches_bound(&app, slab);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_rotated_opening_regenerates_its_exact_grown_cut() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    command(&mut app, "OPENING");
    for text in ["2.5,1.5", "3.5,2.5", ""] { type_line(&mut app, text); }
    let opening = objects(&app, is_opening)[0];
    let before = drawing(&app);
    let count = steps(&app);
    select(&mut app, &[opening]);
    command(&mut app, "ROTATE");
    point(&mut app, 3.0, 2.0);
    type_line(&mut app, "45");
    assert_eq!(steps(&app), count + 1);
    // The square's half-side .5 grows by .3. At 45 degrees its half-diagonal
    // is (.5+.3)*sqrt(2), about centre (3,2).
    let radius = 0.8 * 2.0_f64.sqrt();
    assert_boxes(band_boxes(&app, object), &[
        [0.0, 0.0, 6.0, 4.0], [3.0 - radius, 2.0 - radius, 3.0 + radius, 2.0 + radius],
    ]);
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn opening_edge_grip_and_stretch_resize_the_cut_in_one_step() {
    for grip in [false, true] {
        let mut app = fresh_app();
        let object = slab(&mut app);
        command(&mut app, "OPENING");
        for text in ["2,1", "3,2", ""] { type_line(&mut app, text); }
        let opening = objects(&app, is_opening)[0];
        let before = drawing(&app);
        let old_pieces = pieces(&app, object);
        let count = steps(&app);
        if grip {
            command(&mut app, "ZOOM EXTENTS");
            let i = app.active_tab;
            // Four vertex grips, then segment midpoints: 4+1 is the right edge.
            app.tabs[i].active_grip = Some(GripEdit::single(opening, 5, false, DVec3::new(3.0, 1.5, 0.0)));
            let to = DVec3::new(4.0, 1.5, 0.0);
            let at = app.tabs[i].scene.camera.borrow().project(to, Rectangle::with_size(Size::new(800.0, 600.0))).expect("the grip target");
            let _ = app.on_grip_move_exact(Point::new(at.x, at.y), to);
            assert_eq!(pieces(&app, object), old_pieces, "live grip keeps the pieces");
            let _ = app.update(Message::ViewportLeftRelease);
        } else {
            select(&mut app, &[]);
            command(&mut app, "STRETCH");
            // A .2 m margin around the right edge includes its two corners only.
            point(&mut app, 3.2, 2.2);
            point(&mut app, 2.8, 0.8);
            type_line(&mut app, "");
            point(&mut app, 0.0, 0.0);
            point(&mut app, 1.0, 0.0);
        }
        assert_eq!(steps(&app), count + 1);
        // Right edge 3+1=4; grow every face by .30: (1.7,.7)..(4.3,2.3).
        assert_boxes(band_boxes(&app, object), &[[0.0, 0.0, 6.0, 4.0], [1.7, 0.7, 4.3, 2.3]]);
        assert_hatches_bound(&app, object);
        command(&mut app, "U");
        assert_eq!(drawing(&app), before);
    }
}

#[test]
fn copying_an_opening_cuts_the_slab_and_links_its_own_diagonals() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    command(&mut app, "OPENING");
    for text in ["0.5,0.5", "1.5,1.5", ""] { type_line(&mut app, text); }
    let original = objects(&app, is_opening)[0];
    let before = drawing(&app);
    let count = steps(&app);
    copy_handles(&mut app, &[original]);
    assert_eq!(steps(&app), count + 1);
    let copy = objects(&app, is_opening).into_iter().find(|handle| *handle != original).expect("the copy");
    assert_eq!(pieces(&app, copy).len(), 2);
    let area: f64 = pieces(&app, object).into_iter().filter_map(|(part, entity)| match (part, entity) {
        (PieceKind::SolidBand, EntityType::LwPolyline(poly)) => Some(kernel::geom2d::signed_area(
            &poly.vertices.iter().map(|vertex| [vertex.location.x, vertex.location.y]).collect::<Vec<_>>()
        )),
        _ => None,
    }).sum();
    // COPY translates by (5,3): its grown cut is (5.2,3.2)..(6.8,4.8),
    // overlapping .8*.8 of the slab. Original grown hole is 1.6*1.6.
    // Remaining area = 6*4 - 1.6*1.6 - .8*.8 = 20.8 square metres.
    assert_near(area, 20.8);
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_slab_mark_insert_follows_move_erase_and_oops() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    let mark = |app: &OpenCADStudio| pieces(app, object).into_iter().find_map(|(part, entity)| match (part, entity) {
        (PieceKind::SlabMark, EntityType::Insert(insert)) => Some(insert),
        _ => None,
    }).expect("the mark INSERT");
    // The slab is hollow X of 25 cm under 7 cm: its mark has three texts, 250, 70 and 180.
    let original = mark(&app);
    let texts = |insert: &codec::entities::Insert| -> Vec<String> {
        insert.attributes.iter().map(|attribute| attribute.value.clone()).collect()
    };
    assert_eq!(texts(&original), ["250", "70", "180"]);
    let count = steps(&app);
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    let moved = mark(&app);
    // Slab centre (3,2) + MOVE (5,3) = (8,5), and every text of the mark moves with it.
    assert_eq!(moved.insert_point, Vector3::new(8.0, 5.0, 0.0));
    assert_eq!(texts(&moved), ["250", "70", "180"]);
    for (before, after) in original.attributes.iter().zip(&moved.attributes) {
        assert_near(after.alignment_point.x, before.alignment_point.x + 5.0);
        assert_near(after.alignment_point.y, before.alignment_point.y + 3.0);
        assert_near(after.insertion_point.x, before.insertion_point.x + 5.0);
        assert_near(after.insertion_point.y, before.insertion_point.y + 3.0);
        assert_eq!(after.height, before.height, "{}", before.tag);
    }
    select(&mut app, &[object]);
    command(&mut app, "ERASE");
    assert!(doc(&app).get_entity(moved.common.handle).is_none());
    command(&mut app, "OOPS");
    let restored = mark(&app);
    assert_eq!(restored.insert_point, moved.insert_point);
    assert_eq!(texts(&restored), ["250", "70", "180"]);
    for (before, after) in moved.attributes.iter().zip(&restored.attributes) {
        assert_eq!(after.alignment_point, before.alignment_point, "{}", before.tag);
        assert_eq!(after.insertion_point, before.insertion_point, "{}", before.tag);
    }
}

#[test]
fn move_erase_and_oops_of_an_opening_follow_the_slab_in_the_same_undo_step() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    let filled = pieces(&app, object);
    command(&mut app, "OPENING");
    for text in ["2.5,1.5", "3.5,2.5", ""] {
        type_line(&mut app, text);
    }
    let opening = objects(&app, is_opening)[0];
    assert_eq!(
        pieces(&app, object).len(),
        7,
        "pick area, outer band, opening band, ribs and mark, and the rib type's label and Z line"
    );
    assert_hatches_bound(&app, object);
    let before = drawing(&app);
    let count = steps(&app);
    move_handles(&mut app, &[opening], 1.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    // The opening moves to (3.5,1.5)..(4.5,2.5), then grows .30 m.
    assert_boxes(
        band_boxes(&app, object),
        &[[0.0, 0.0, 6.0, 4.0], [3.2, 1.2, 4.8, 2.8]],
    );
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(
        drawing(&app),
        before,
        "both the opening and exact old pieces return"
    );
    select(&mut app, &[opening]);
    let count = steps(&app);
    command(&mut app, "ERASE");
    assert_eq!(steps(&app), count + 1);
    assert!(doc(&app).get_entity(opening).is_none());
    assert_eq!(pieces(&app, object).len(), filled.len());
    assert_boxes(band_boxes(&app, object), &[[0.0, 0.0, 6.0, 4.0]]);
    command(&mut app, "OOPS");
    assert!(doc(&app).get_entity(opening).is_some());
    assert_boxes(
        band_boxes(&app, object),
        &[[0.0, 0.0, 6.0, 4.0], [2.2, 1.2, 3.8, 2.8]],
    );
    assert_hatches_bound(&app, object);
    select(&mut app, &[object]);
    command(&mut app, "ERASE");
    assert!(
        doc(&app).get_entity(opening).is_some(),
        "erasing a slab leaves openings"
    );
}

#[test]
fn moving_a_plain_line_far_from_a_slab_does_no_structural_follow_work() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    command(&mut app, "OPENING");
    for text in ["2.5,1.5", "3.5,2.5", ""] {
        type_line(&mut app, text);
    }
    command(&mut app, "LINE");
    for text in ["100,100", "101,100", ""] {
        type_line(&mut app, text);
    }
    let line = doc(&app)
        .entities()
        .find_map(|entity| {
            (matches!(entity, EntityType::Line(_))
                && StructRecord::from_xdata(&entity.common().extended_data) == Ok(None))
            .then_some(entity.common().handle)
        })
        .expect("plain LINE");
    let before = pieces(&app, object);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &[line], 5.0, 3.0);
    assert_eq!(
        crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()),
        0
    );
    assert_eq!(pieces(&app, object), before);
}

#[test]
fn erase_interior_beam_merges_bays_and_oops_and_undo_restore_support() {
    let mut app = fresh_app();
    let (divider, slab) = two_bays(&mut app);
    select(&mut app, &[divider]);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "ERASE");
    assert_eq!(steps(&app), count + 1);
    assert!(doc(&app).get_entity(divider).is_none());
    // Without the divider the single bay spans 6x4; exterior inset is .45 m.
    assert_boxes(band_boxes(&app, slab), &[[0.45, 0.45, 5.55, 3.55]]);
    command(&mut app, "OOPS");
    assert!(doc(&app).get_entity(divider).is_some());
    assert_eq!(band_boxes(&app, slab).len(), 2);
    assert_hatches_bound(&app, slab);
    command(&mut app, "U"); // Undo OOPS.
    assert_eq!(band_boxes(&app, slab).len(), 1);
    command(&mut app, "U"); // Undo ERASE, including the exact old piece handles.
    assert_eq!(drawing(&app), before);
}

#[test]
fn erase_column_wall_and_slab_takes_pieces_and_oops_restores_bindings() {
    for make in [column as fn(&mut OpenCADStudio) -> Handle, wall, slab] {
        let mut app = fresh_app();
        let object = make(&mut app);
        let originals = pieces(&app, object);
        assert_eq!(
            originals.is_empty(),
            is_column(match &record(&app, object) {
                StructRecord::Object(kind) => kind,
                _ => panic!("object"),
            })
        );
        select(&mut app, &[object]);
        let count = steps(&app);
        command(&mut app, "ERASE");
        assert_eq!(steps(&app), count + 1);
        assert!(doc(&app).get_entity(object).is_none());
        for (_, piece) in &originals {
            assert!(doc(&app).get_entity(piece.common().handle).is_none());
        }
        command(&mut app, "OOPS");
        assert!(doc(&app).get_entity(object).is_some());
        assert_eq!(pieces(&app, object), originals);
        assert_hatches_bound(&app, object);
    }
}

#[test]
fn erase_viewport_keeps_its_clip_boundary_on_a_locked_layer() {
    let mut app = fresh_app();
    command(&mut app, "LAYOUT");
    for text in ["N", "Follow locks"] {
        type_line(&mut app, text);
    }
    command(&mut app, "LAYOUT");
    for text in ["S", "Follow locks"] {
        type_line(&mut app, text);
    }
    let i = app.active_tab;
    app.tabs[i].scene.ensure_layer("Engineer notes");
    // The clipped viewport setup from t6l2_layout_cmd_tests.rs.
    let mut circle = codec::entities::Circle::new();
    circle.center = Vector3::new(40.0, 40.0, 0.0);
    circle.radius = 20.0;
    circle.common.layer = "Engineer notes".to_owned();
    let boundary = app.tabs[i]
        .scene
        .document
        .add_entity_to_layout(EntityType::Circle(circle), "Follow locks")
        .unwrap();
    let mut viewport = codec::entities::Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(40.0, 40.0, 0.0);
    viewport.width = 40.0;
    viewport.height = 40.0;
    viewport.clip_boundary_handle = boundary;
    viewport.status.non_rectangular_clipping = true;
    let viewport = app.tabs[i]
        .scene
        .document
        .add_entity_to_layout(EntityType::Viewport(viewport), "Follow locks")
        .unwrap();
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut("Engineer notes")
        .unwrap()
        .lock();
    let before = doc(&app).get_entity(boundary).unwrap().clone();
    select(&mut app, &[viewport]);
    command(&mut app, "ERASE");
    assert!(doc(&app).get_entity(viewport).is_none());
    assert_eq!(doc(&app).get_entity(boundary), Some(&before));
}

#[test]
fn erase_column_on_a_locked_hatch_layer_keeps_its_shared_definition() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let (hatch, before) = crate::modules::structure::column::test_support::hatch(doc(&app), object);
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut("STR COL HATCH")
        .unwrap()
        .lock();
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "ERASE");
    assert!(doc(&app).get_entity(object).is_none());
    assert_eq!(steps(&app), count + 1);
    assert_eq!(
        doc(&app).get_entity(hatch),
        Some(&EntityType::Hatch(before))
    );
    command(&mut app, "OOPS");
    assert_hatches_bound(&app, object);
}

#[test]
fn control_delete_wall_erases_orphan_pieces_in_the_same_snapshot_step() {
    let mut app = fresh_app();
    let object = wall(&mut app);
    // WALL asks for the next wall after one is drawn; the control route refuses
    // to edit while a command is running, so the tool is closed first.
    type_line(&mut app, "");
    let before = drawing(&app);
    let count = steps(&app);
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let request = serde_json::json!({
        "protocol":1, "op":"entities_delete", "request_id":"delete-wall",
        "document_id":state["document_id"], "handles":[format!("{:X}", object.value())]
    });
    let reply = app.automation_op(&request.to_string());
    assert_eq!(reply["ok"], true, "{}", reply["error"]);
    assert_eq!(steps(&app), count + 1);
    assert!(pieces(&app, object).is_empty());
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn copy_and_array_link_pieces_to_each_copy_and_wall_alone_gets_pieces() {
    let mut app = fresh_app();
    let original = column(&mut app);
    copy_handles(&mut app, &[original]);
    let copy = objects(&app, is_column)
        .into_iter()
        .find(|handle| *handle != original)
        .expect("copy");
    let copied_pieces = pieces(&app, copy);
    assert!(copied_pieces.is_empty());
    assert_hatches_bound(&app, copy);
    select(&mut app, &[original]);
    let _ = app.update(Message::PropGeomChoiceChanged {
        field: "struct_state",
        value: "Rotated".to_owned(),
    });
    assert_eq!(pieces(&app, copy), copied_pieces);

    let mut app = fresh_app();
    let original = wall(&mut app);
    copy_handles(&mut app, &[original]);
    let copy = objects(&app, is_wall)
        .into_iter()
        .find(|handle| *handle != original)
        .expect("wall copy");
    assert_eq!(pieces(&app, copy).len(), 2);
    assert_hatches_bound(&app, copy);

    let mut app = fresh_app();
    let original = column(&mut app);
    command(&mut app, "SETVAR ARRAYASSOCIATIVITY 0");
    select(&mut app, &[original]);
    command(&mut app, "ARRAYRECT");
    command(&mut app, "SETVAR ARRAYASSOCIATIVITY 1");
    // ARRAYRECT's existing defaults: 4 columns * 3 rows, source included.
    assert_eq!(objects(&app, is_column).len(), 12);
    for object in objects(&app, is_column) {
        assert!(pieces(&app, object).is_empty());
        assert_hatches_bound(&app, object);
    }
}

#[test]
fn scale_is_refused_and_rotate_keeps_column_width_depth_identity() {
    let mut app = fresh_app();
    let object = column(&mut app);
    select(&mut app, &[object]);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "SCALE");
    point(&mut app, 0.0, 0.0);
    type_line(&mut app, "2");
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(has_message(
        &app,
        "SCALE does not change structural sections; use Properties to change a size."
    ));
    let original_record = record(&app, object);
    select(&mut app, &[object]);
    command(&mut app, "ROTATE");
    point(&mut app, 0.0, 0.0);
    type_line(&mut app, "90");
    assert_eq!(record(&app, object), original_record);
    assert_ne!(drawing(&app), before);
    let poly = crate::modules::structure::column::test_support::outline(doc(&app), object);
    // A positive quarter-turn maps (-.15,-.30) to (.30,-.15).
    assert_near(poly.vertices[0].location.x, 0.30);
    assert_near(poly.vertices[0].location.y, -0.15);
    assert_hatches_bound(&app, object);
}

#[test]
fn align_with_scale_is_refused_on_a_column() {
    let mut app = fresh_app();
    let object = column(&mut app);
    select(&mut app, &[object]);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "ALIGN");
    // The source pair is one metre apart and the destination pair two: scale 2.
    for text in ["0,0", "0,0", "1,0", "2,0", "", "Y"] {
        type_line(&mut app, text);
    }
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(has_message(
        &app,
        "SCALE does not change structural sections; use Properties to change a size."
    ));
}

#[test]
fn control_scale_two_is_refused_and_scale_one_is_accepted_on_a_column() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let mut request = serde_json::json!({
        "protocol":1, "op":"entities_transform", "request_id":"scale-column",
        "document_id":state["document_id"], "handles":[format!("{:X}", object.value())],
        "action":"scale", "center":[0.0,0.0,0.0], "factor":2.0
    });
    let reply = app.automation_op(&request.to_string());
    assert_eq!(reply["ok"], false);
    assert_eq!(
        reply["error"],
        "SCALE does not change structural sections; use Properties to change a size."
    );
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    request["request_id"] = serde_json::json!("scale-column-one");
    request["factor"] = serde_json::json!(1.0);
    let reply = app.automation_op(&request.to_string());
    assert_eq!(reply["ok"], true, "{}", reply["error"]);
    assert_eq!(
        record(&app, object),
        StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
    );
    assert_hatches_bound(&app, object);
}

#[test]
fn column_has_only_its_insert_move_grip_and_stretch_does_not_resize_it() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let before = drawing(&app);
    let original_record = record(&app, object);
    let count = steps(&app);
    // The old right-edge window excludes the insertion point (0,0).
    stretch_right_side(&mut app, 0.0204, 0.0);
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    grip_vertex(&mut app, object, 0, DVec3::new(1.0, 0.0, 0.0));
    assert_eq!(record(&app, object), original_record);
    let Some(EntityType::Insert(insert)) = doc(&app).get_entity(object) else {
        panic!("column INSERT")
    };
    assert_eq!(insert.insert_point, Vector3::new(1.0, 0.0, 0.0));
    assert_eq!(steps(&app), count + 1);
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn column_outline_vertices_are_not_individual_edit_targets() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    stretch_right_side(&mut app, 0.0, 0.0204);
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    // A column is an INSERT: Properties offers no outline vertex to edit.
    select(&mut app, &[object]);
    app.refresh_properties();
    assert!(!app.tabs[app.active_tab]
        .properties
        .sections
        .iter()
        .flat_map(|section| section.props.iter())
        .any(|property| property.field.starts_with("vertex_")));
    assert_hatches_bound(&app, object);
}

#[test]
fn undo_redo_never_runs_follow_or_changes_piece_handles_and_count() {
    let mut app = fresh_app();
    let object = slab(&mut app);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert!(crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()) > 0);
    let after = pieces(&app, object);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    command(&mut app, "U");
    command(&mut app, "MREDO 1");
    assert_eq!(pieces(&app, object), after);
    assert_eq!(
        crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()),
        0
    );
}

#[test]
fn move_one_thousand_plain_lines_does_no_structural_work() {
    let mut app = fresh_app();
    // Lines have x=0..1; MOVE (5,3) must put their ends at x=5..6.
    let entities = (0..1000)
        .map(|index| {
            serde_json::json!({
                "type":"LINE", "start":[0.0,index as f64,0.0], "end":[1.0,index as f64,0.0]
            })
        })
        .collect::<Vec<_>>();
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let request = serde_json::json!({
        "protocol":1, "op":"entities_create", "request_id":"create-lines",
        "document_id":state["document_id"], "entities":entities
    });
    assert_eq!(app.automation_op(&request.to_string())["ok"], true);
    let handles = doc(&app)
        .entities()
        .filter_map(|entity| {
            matches!(entity, EntityType::Line(_)).then_some(entity.common().handle)
        })
        .collect::<Vec<_>>();
    assert_eq!(handles.len(), 1000);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &handles, 5.0, 3.0);
    assert_eq!(
        crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()),
        0
    );
    for handle in handles {
        let EntityType::Line(line) = doc(&app).get_entity(handle).unwrap() else {
            panic!("line")
        };
        assert_eq!(line.start.x, 5.0);
        assert_eq!(line.end.x, 6.0);
    }
    let object = column(&mut app);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert!(crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()) > 0);
}

#[test]
fn move_plain_line_among_two_thousand_lines_and_a_column_does_no_structural_work() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let entities = (0..2000)
        .map(|index| {
            serde_json::json!({
                "type":"LINE", "start":[0.0,index as f64,0.0], "end":[1.0,index as f64,0.0]
            })
        })
        .collect::<Vec<_>>();
    let state = app.automation_op(r#"{"protocol":1,"op":"state"}"#);
    let request = serde_json::json!({
        "protocol":1, "op":"entities_create", "request_id":"create-lines",
        "document_id":state["document_id"], "entities":entities
    });
    assert_eq!(app.automation_op(&request.to_string())["ok"], true);
    let handles = doc(&app)
        .entities()
        .filter_map(|entity| {
            matches!(entity, EntityType::Line(_)).then_some(entity.common().handle)
        })
        .collect::<Vec<_>>();
    assert_eq!(handles.len(), 2000);
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &handles[..1], 5.0, 3.0);
    assert_eq!(
        crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()),
        0
    );
    crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.set(0));
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert!(crate::structural::follow::STRUCTURAL_FOLLOW_WORK.with(|count| count.get()) > 0);
}

#[test]
fn no_op_stretch_with_a_column_keeps_undo_and_redo() {
    let mut app = fresh_app();
    let object = column(&mut app);
    move_handles(&mut app, &[object], 5.0, 3.0);
    let moved = drawing(&app);
    command(&mut app, "U");
    select(&mut app, &[object]);
    let before = drawing(&app);
    let count = steps(&app);
    let i = app.active_tab;
    let redo_count = app.tabs[i].history.redo_stack.len();
    assert!(redo_count > 0);
    command(&mut app, "STRETCH");
    // The window crosses the right edge at x=.15 but contains neither endpoint
    // (y=-.30 and +.30), so no column vertex moves.
    for text in ["0.2,0.1", "0.1,-0.1", "", "0,0", "5,3"] {
        type_line(&mut app, text);
    }
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert_eq!(app.tabs[i].history.redo_stack.len(), redo_count);
    command(&mut app, "MREDO 1");
    assert_eq!(drawing(&app), moved);
}

#[test]
fn properties_column_edit_switches_definition_without_hatch_pieces() {
    let mut app = fresh_app();
    let object = column(&mut app);
    let before = doc(&app).get_entity(object).unwrap().clone();
    let old_hatch = crate::modules::structure::column::test_support::hatch(doc(&app), object);
    select(&mut app, &[object]);
    let count = steps(&app);
    property(&mut app, "struct_width", "32");
    assert_eq!(steps(&app), count + 1);
    let Some(EntityType::Insert(insert)) = doc(&app).get_entity(object) else {
        panic!("same INSERT")
    };
    assert_eq!(insert.block_name, "STR COL 32x60 CONTINUOUS");
    assert!(pieces(&app, object).is_empty());
    assert_eq!(
        doc(&app).get_entity(old_hatch.0),
        Some(&EntityType::Hatch(old_hatch.1))
    );
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(doc(&app).get_entity(object), Some(&before));
}

#[test]
fn properties_column_edit_reports_a_slab_follow_refusal_and_rolls_back() {
    let mut app = fresh_app();
    let slab = slab(&mut app);
    let object = column(&mut app);
    let i = app.active_tab;
    // The existing curved-boundary refusal fixture in slab_tests.rs.
    if let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(slab) {
        poly.vertices[0].bulge = 0.4;
    }
    select(&mut app, &[object]);
    let before = drawing(&app);
    let count = steps(&app);
    let selected = app.tabs[i].scene.selected.clone();
    let dirty = app.tabs[i].dirty;
    let errors = app.command_line.error_revision;
    let _ = app.update(Message::PropGeomInput {
        field: "struct_width",
        value: "32".to_owned(),
    });
    // Inspect the Properties owner's result before update closes pending history:
    // the refusal must be reported by the commit itself.
    assert!(app.on_structural_text_commit("struct_width"));
    assert_ne!(app.command_line.error_revision, errors);
    let reason = format!(
        "Slab {}: {}",
        crate::structural::model::tag(slab),
        crate::structural::StructError::CurvedBoundary
    );
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some(reason.as_str())
    );
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert_eq!(app.tabs[i].scene.selected, selected);
    assert_eq!(app.tabs[i].dirty, dirty);
}

#[test]
fn locked_foreign_wall_outline_stays_and_gets_a_replacement_and_notice() {
    let mut app = fresh_app();
    let object = wall(&mut app);
    let outline = pieces(&app, object)
        .into_iter()
        .find(|(part, _)| *part == PieceKind::WallOutline)
        .expect("outline")
        .1
        .common()
        .handle;
    let i = app.active_tab;
    app.tabs[i].scene.ensure_layer("Engineer notes");
    select(&mut app, &[outline]);
    let _ = app.update(Message::PropLayerChanged("Engineer notes".to_owned()));
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut("Engineer notes")
        .expect("foreign layer")
        .lock();
    let original = doc(&app).get_entity(outline).unwrap().clone();
    move_handles(&mut app, &[object], 5.0, 3.0);
    assert_eq!(doc(&app).get_entity(outline), Some(&original));
    assert_eq!(
        pieces(&app, object)
            .iter()
            .filter(|(part, _)| *part == PieceKind::WallOutline)
            .count(),
        2
    );
    assert!(has_message(
        &app,
        "1 piece on locked layer Engineer notes was left as it is."
    ));
    let fresh = pieces(&app, object)
        .into_iter()
        .find(|(part, piece)| *part == PieceKind::WallOutline && piece.common().handle != outline)
        .expect("fresh outline")
        .1
        .common()
        .handle;
    for (_, piece) in pieces(&app, object) {
        if let EntityType::Hatch(hatch) = piece {
            for path in hatch.paths {
                assert_eq!(path.boundary_handles, vec![fresh]);
            }
        }
    }
    assert_hatches_bound(&app, object);
}

#[test]
fn wall_vertex_grip_regenerates_at_commit_in_one_step_and_undo_restores() {
    let mut app = fresh_app();
    let object = wall(&mut app);
    let before = drawing(&app);
    let before_pieces = pieces(&app, object);
    let count = steps(&app);
    move_vertex_grip(&mut app, object, 1, DVec3::new(5.0, 1.0, 0.0));
    assert_eq!(
        pieces(&app, object),
        before_pieces,
        "live frames keep the pieces"
    );
    let _ = app.update(Message::ViewportLeftRelease);
    assert_eq!(steps(&app), count + 1);
    assert_ne!(drawing(&app), before);
    assert_ne!(pieces(&app, object), before_pieces);
    assert_hatches_bound(&app, object);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

fn is_footing(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Footing { .. })
}

/// A 30 x 60 column at `at` ("x,y", metres).
fn column_at(app: &mut OpenCADStudio, at: &str) -> Handle {
    let before = objects(app, is_column);
    command(app, "COLUMN");
    for text in ["W", "30", "D", "60", at, ""] {
        type_line(app, text);
    }
    objects(app, is_column)
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("new column")
}

/// A footing of `size_cm` square under each of the columns at `places`, placed by STRFOOTING; the
/// footings in order of handle.
fn footings_under(app: &mut OpenCADStudio, size_cm: f64, places: &[&str]) -> Vec<Handle> {
    let i = app.active_tab;
    app.tabs[i].footing_settings.width_cm = size_cm;
    app.tabs[i].footing_settings.length_cm = size_cm;
    app.tabs[i].footing_settings.founding_m = Some(-1.5);
    let columns: Vec<Handle> = places.iter().map(|at| column_at(app, at)).collect();
    select(app, &columns);
    command(app, "STRFOOTING");
    type_line(app, "");
    let mut footings = objects(app, is_footing);
    footings.sort_by_key(|handle| handle.value());
    footings
}

/// The merged PC outlines the drawing shows: their owner and vertex count, in order of handle.
fn pc_outlines(app: &OpenCADStudio) -> Vec<(Handle, usize)> {
    let mut found: Vec<(Handle, Handle, usize)> = doc(app)
        .entities()
        .filter_map(|entity| match (entity, StructRecord::from_xdata(&entity.common().extended_data)) {
            (EntityType::LwPolyline(poly), Ok(Some(StructRecord::Piece { part: PieceKind::FootingPc, parent }))) => {
                Some((poly.common.handle, parent, poly.vertices.len()))
            }
            _ => None,
        })
        .collect();
    found.sort_by_key(|(handle, _, _)| handle.value());
    found.into_iter().map(|(_, parent, count)| (parent, count)).collect()
}

#[test]
fn footings_whose_pc_meets_draw_one_pc_outline_that_follows_move_erase_and_undo() {
    let mut app = fresh_app();
    // 1 m footings with a 10 cm PC: the reinforced outlines touch at x = 0.5, the PC outlines
    // (1.2 m) overlap by 0.2 m, so the PC is one 2.2 m by 1.2 m rectangle owned by the first footing.
    let before = drawing(&app);
    let footings = footings_under(&mut app, 100.0, &["0,0", "1,0"]);
    assert_eq!(footings.len(), 2);
    assert_eq!(pc_outlines(&app), vec![(footings[0], 4)], "one outline, owned by the lowest handle");
    // Moving the second footing far away splits the outline in one undo step.
    let merged = drawing(&app);
    let count = steps(&app);
    move_handles(&mut app, &[footings[1]], 5.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    assert_eq!(pc_outlines(&app), vec![(footings[0], 4), (footings[1], 4)], "each footing has its own again");
    command(&mut app, "U");
    assert_eq!(drawing(&app), merged, "undo brings the one outline back");
    // Erasing the second footing leaves the first with its own rectangle.
    select(&mut app, &[footings[1]]);
    command(&mut app, "ERASE");
    assert_eq!(pc_outlines(&app), vec![(footings[0], 4)]);
    command(&mut app, "U");
    assert_eq!(drawing(&app), merged);
    // Erasing the first (the owner) hands the outline to the second.
    select(&mut app, &[footings[0]]);
    command(&mut app, "ERASE");
    assert_eq!(pc_outlines(&app), vec![(footings[1], 4)]);
    command(&mut app, "U");
    assert_eq!(drawing(&app), merged);
    assert_ne!(merged, before);
}

#[test]
fn combine_footings_makes_one_footing_of_the_overlapping_ones_in_one_undo_step() {
    let mut app = fresh_app();
    // 1.5 m footings under columns 1 m apart: the reinforced outlines overlap by 0.5 m.
    let footings = footings_under(&mut app, 150.0, &["0,0", "1,0"]);
    assert_eq!(footings.len(), 2);
    let before = drawing(&app);
    let count = steps(&app);
    select(&mut app, &footings);
    command(&mut app, "STRFOOTCOMBINE");
    let i = app.active_tab;
    app.finish_pending_history(i);
    assert_eq!(steps(&app), count + 1, "one undo step");
    let now = objects(&app, is_footing);
    assert_eq!(now, vec![footings[0]], "the lowest handle stays and the other is erased");
    let StructRecord::Object(StructKind::Footing { width_cm, length_cm, name, .. }) = record(&app, footings[0]) else {
        panic!("a footing");
    };
    // The centres are 1 m apart along x: L = 2.5 m along x, B = 1.5 m across.
    assert_eq!((width_cm, length_cm, name.as_str()), (150.0, 250.0, "CF1"));
    assert_eq!(pc_outlines(&app), vec![(footings[0], 4)]);
    assert!(pieces(&app, footings[1]).is_empty(), "the erased footing leaves no piece");
    command(&mut app, "U");
    assert_eq!(drawing(&app), before, "undo restores both footings and their pieces");
}

#[test]
fn a_strip_footing_stands_under_a_row_of_columns_with_the_same_projection_all_round() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].footing_settings.width_cm = 150.0;
    app.tabs[i].footing_settings.founding_m = Some(-1.5);
    // Three 30 x 60 columns 3 m apart along x: the row is 60 cm wide across it, so a 150 cm B
    // projects 45 cm on each side, and the ends project the same: L = 6.3 m + 2 x 0.45 m.
    let columns: Vec<Handle> = ["0,0", "3,0", "6,0"].iter().map(|at| column_at(&mut app, at)).collect();
    let count = steps(&app);
    select(&mut app, &columns);
    command(&mut app, "STRFOOTSTRIP");
    app.finish_pending_history(i);
    assert_eq!(steps(&app), count + 1, "one undo step");
    let footings = objects(&app, is_footing);
    assert_eq!(footings.len(), 1, "one strip under the row");
    let StructRecord::Object(StructKind::Footing { width_cm, length_cm, name, .. }) = record(&app, footings[0]) else {
        panic!("a footing");
    };
    assert_eq!((width_cm, length_cm, name.as_str()), (150.0, 720.0, "SF1"));
    // The strip is a neighbour footing like any other: its left end flush with the first column.
    // The strip runs along x with B across it, so the picture's left is its west end.
    select(&mut app, &footings);
    let selected = app.tabs[i].scene.selected_handles_in_order();
    app.apply_footing_projection(i, selected, 0, 0.0).unwrap();
    app.finish_pending_history(i);
    let StructRecord::Object(StructKind::Footing { width_cm, length_cm, .. }) = record(&app, footings[0]) else {
        panic!("a footing");
    };
    assert_eq!((width_cm, length_cm), (150.0, 675.0), "only the end moved");
}

#[test]
fn a_strip_footing_takes_the_place_of_the_footings_under_its_columns_and_undo_brings_them_back() {
    let mut app = fresh_app();
    let footings = footings_under(&mut app, 100.0, &["0,0", "3,0"]);
    let third = column_at(&mut app, "6,0");
    let before = drawing(&app);
    let mut columns = objects(&app, is_column);
    columns.sort_by_key(|handle| handle.value());
    assert!(columns.contains(&third));
    select(&mut app, &columns);
    command(&mut app, "STRFOOTSTRIP");
    let i = app.active_tab;
    app.finish_pending_history(i);
    assert_eq!(objects(&app, is_footing), vec![footings[0]], "the lowest footing becomes the strip");
    let StructRecord::Object(StructKind::Footing { name, .. }) = record(&app, footings[0]) else {
        panic!("a footing");
    };
    assert_eq!(name, "SF1");
    assert!(pieces(&app, footings[1]).is_empty(), "the replaced footing leaves no piece");
    command(&mut app, "U");
    assert_eq!(drawing(&app), before, "undo restores the footings");
}

#[test]
fn columns_not_in_one_row_narrower_than_b_are_refused_for_a_strip() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].footing_settings.width_cm = 150.0;
    let columns: Vec<Handle> = ["0,0", "3,2"].iter().map(|at| column_at(&mut app, at)).collect();
    let mut third = vec![column_at(&mut app, "6,0")];
    let mut all = columns.clone();
    all.append(&mut third);
    let before = drawing(&app);
    select(&mut app, &all);
    command(&mut app, "STRFOOTSTRIP");
    app.finish_pending_history(i);
    assert!(has_message(&app, "wide across their row"), "the refusal says so");
    assert_eq!(drawing(&app), before);
}

#[test]
fn combine_footings_refuses_footings_that_do_not_overlap_and_changes_nothing() {
    let mut app = fresh_app();
    // 1 m footings 1 m apart only touch.
    let footings = footings_under(&mut app, 100.0, &["0,0", "1,0"]);
    let before = drawing(&app);
    let count = steps(&app);
    select(&mut app, &footings);
    command(&mut app, "STRFOOTCOMBINE");
    assert!(has_message(&app, "does not overlap"), "the refusal says so");
    let i = app.active_tab;
    app.finish_pending_history(i);
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count, "no undo step");
}

/// A footing's name and reinforcement as its record holds them.
fn footing_name_and_bars(app: &OpenCADStudio, handle: Handle) -> (String, Option<crate::structural::record::FootingBars>) {
    match record(app, handle) {
        StructRecord::Object(StructKind::Footing { name, bars, .. }) => (name, bars),
        other => panic!("not a footing: {other:?}"),
    }
}

#[test]
fn a_footing_takes_its_mesh_from_the_palette_and_its_name_follows_its_type() {
    use crate::structural::record::{FootingBarShape, FootingBars, FootingMesh, DEFAULT_FOOTING_COVER_MM};
    let mut app = fresh_app();
    let footings = footings_under(&mut app, 150.0, &["0,0", "4,0"]);
    assert_eq!(footings.len(), 2);
    assert_eq!(footing_name_and_bars(&app, footings[0]), ("F1".to_owned(), None));
    assert_eq!(footing_name_and_bars(&app, footings[1]).0, "F1", "the same sizes are one type");
    let mesh = |diameter_mm: f64, spacing_mm: f64| FootingMesh { diameter_mm, spacing_mm };
    // A bottom mesh gives the footing its bars with the default cover. It is a new type, so it
    // takes the next free name while the other footing keeps F1.
    select(&mut app, &[footings[0]]);
    app.refresh_properties();
    property(&mut app, "struct_footing_bottom", "T16@150");
    let bars = FootingBars {
        bottom: [mesh(16.0, 150.0); 2],
        top: None,
        cover_mm: DEFAULT_FOOTING_COVER_MM,
        shape: FootingBarShape::Auto,
        tie_mm: None,
        tie_split: false,
    };
    assert_eq!(footing_name_and_bars(&app, footings[0]), ("F2".to_owned(), Some(bars)));
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), None));
    // The other footing given the same bars is of the same type and takes its name.
    select(&mut app, &[footings[1]]);
    app.refresh_properties();
    property(&mut app, "struct_footing_bottom", "T16@150");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F2".to_owned(), Some(bars)));
    // Another mesh the other way is a new type: the least free name, F1 now no one holds.
    property(&mut app, "struct_footing_bottom", "T16@150 / T14@200");
    property(&mut app, "struct_footing_top", "T12@200");
    property(&mut app, "struct_footing_cover", "60");
    let changed = FootingBars {
        bottom: [mesh(16.0, 150.0), mesh(14.0, 200.0)],
        top: Some([mesh(12.0, 200.0); 2]),
        cover_mm: 60.0,
        shape: FootingBarShape::Auto,
        tie_mm: None,
        tie_split: false,
    };
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(changed)));
    assert_eq!(footing_name_and_bars(&app, footings[0]), ("F2".to_owned(), Some(bars)));
    // A cover out of range is refused and changes nothing.
    property(&mut app, "struct_footing_cover", "5");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(changed)));
    // The bar shape is typed as Auto, L or U and is part of the reinforcement, so of the type (this footing
    // is the only one of its type, so the name follows it). Anything else is refused and changes nothing.
    property(&mut app, "struct_footing_shape", "u");
    let shaped = FootingBars { shape: FootingBarShape::U, ..changed };
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(shaped)));
    property(&mut app, "struct_footing_shape", "Z");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(shaped)));
    property(&mut app, "struct_footing_shape", "Auto");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(changed)));
    // The perimeter tie's diameter is typed as 12 or T12, is part of the type, and empty takes it off; a bar that is
    // no whole diameter is refused and changes nothing.
    property(&mut app, "struct_footing_tie", "T12");
    let tied = FootingBars { tie_mm: Some(12.0), ..changed };
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(tied)));
    property(&mut app, "struct_footing_tie", "12.5");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(tied)));
    property(&mut app, "struct_footing_tie", "");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), Some(changed)));
    // An empty bottom mesh takes the reinforcement off.
    property(&mut app, "struct_footing_bottom", "");
    assert_eq!(footing_name_and_bars(&app, footings[1]), ("F1".to_owned(), None));
}
