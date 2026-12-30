//! S1-K5 through structural and modify commands, export, Properties and DXF I/O.

use codec::entities::{Insert, Line};
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::modules::structure::column::test_support;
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

fn line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_owned()));
    let _ = app.update(Message::CommandSubmit);
}

fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
    let _ = app.feed_command(StepInput::Point(DVec3::new(x, y, 0.0)));
}

fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .replace_selection(handles.iter().copied().collect());
}

fn objects(app: &OpenCADStudio, group: bool) -> Vec<Handle> {
    doc(app)
        .model_space_entities()
        .filter_map(
            |entity| match StructRecord::from_xdata(&entity.common().extended_data) {
                Ok(Some(StructRecord::Object(StructKind::ColumnGroup))) if group => {
                    Some(entity.common().handle)
                }
                Ok(Some(StructRecord::Object(StructKind::Column { .. }))) if !group => {
                    Some(entity.common().handle)
                }
                _ => None,
            },
        )
        .collect()
}

fn insert(app: &OpenCADStudio, handle: Handle) -> &Insert {
    match doc(app).get_entity(handle).unwrap() {
        EntityType::Insert(insert) => insert,
        _ => panic!("INSERT"),
    }
}

fn group(app: &OpenCADStudio, family: &str) -> Handle {
    objects(app, true)
        .into_iter()
        .find(|handle| insert(app, *handle).block_name.contains(family))
        .unwrap()
}

fn four_columns(app: &mut OpenCADStudio) -> Vec<Handle> {
    // Two states, so COLGROUP makes two groups of two, the way the move,
    // mirror, copy and export cases below expect. The per-state split into
    // four groups is covered by colgroup_makes_one_group_per_column_state.
    [
        (0.0, 0.0, ColumnState::Continuous),
        (6.0, 0.0, ColumnState::Continuous),
        (0.0, 4.0, ColumnState::Stopped),
        (6.0, 4.0, ColumnState::Stopped),
    ]
    .into_iter()
    .map(|(x, y, state)| test_support::draw(app, 30.0, 60.0, state, DVec3::new(x, y, 0.0), 0.0))
    .collect()
}

fn group_all(app: &mut OpenCADStudio) {
    let columns = objects(app, false);
    select(app, &columns);
    line(app, "COLGROUP");
    assert!(objects(app, false).is_empty());
    assert_eq!(objects(app, true).len(), 2);
}

fn drawing(app: &OpenCADStudio) -> Vec<EntityType> {
    let mut entities = doc(app).entities().cloned().collect::<Vec<_>>();
    entities.sort_by_key(|entity| entity.common().handle.value());
    entities
}

fn steps(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

fn message(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line
        .history
        .iter()
        .any(|entry| entry.text.contains(text))
}

fn path(label: &str) -> std::path::PathBuf {
    std::path::Path::new("L:/TYREX_CAD/TYREX-CAD-build/logs")
        .join(format!("s1-k5-{}-{label}.dxf", std::process::id()))
}

fn export(app: &mut OpenCADStudio, label: &str) -> Vec<Vec<(f64, f64)>> {
    let path = path(label);
    let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
    let loaded = crate::io::load_file(&path).expect("ETABSOUT wrote DXF");
    std::fs::remove_file(path).unwrap();
    let mut columns = loaded
        .model_space_entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(poly) if poly.common.layer == "DXF Col" => {
                assert!(poly.is_closed);
                let mut points = poly
                    .vertices
                    .iter()
                    .map(|v| (v.location.x, v.location.y))
                    .collect::<Vec<_>>();
                points.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
                Some(points)
            }
            _ => None,
        })
        .collect::<Vec<_>>();
    columns.sort_by(|a, b| a[0].0.total_cmp(&b[0].0).then(a[0].1.total_cmp(&b[0].1)));
    columns
}

fn assert_corners(actual: &[Vec<(f64, f64)>], expected: &[Vec<(f64, f64)>]) {
    assert_eq!(actual.len(), expected.len());
    let mut remaining = actual.iter().collect::<Vec<_>>();
    for expected in expected {
        let index = remaining
            .iter()
            .position(|actual| {
                actual.len() == expected.len()
                    && expected.iter().all(|expected| {
                        // The coordinate tolerance used by follow_tests.rs.
                        actual.iter().any(|actual| {
                            (actual.0 - expected.0).abs() < 1e-9
                                && (actual.1 - expected.1).abs() < 1e-9
                        })
                    })
            })
            .unwrap_or_else(|| panic!("missing corners {expected:?} in {remaining:?}"));
        remaining.remove(index);
    }
}

fn frame_and_slab(app: &mut OpenCADStudio) -> Handle {
    frame_and_slab_of(app, "D")
}

/// The 6 x 4 m frame of 30x70 beams of kind `kind` (`D` dropped, `H` hidden) and its picked slab.
/// Columns on dropped beams take no band of their own (the engineer's rule, 2026-11-20); on hidden
/// beams alone they keep the band grown around them, so a moved, copied, turned or erased column
/// changes the band only with `H`.
fn frame_and_slab_of(app: &mut OpenCADStudio, kind: &str) -> Handle {
    for (from, to) in [
        ("0,0", "6,0"),
        ("6,0", "6,4"),
        ("6,4", "0,4"),
        ("0,4", "0,0"),
    ] {
        for text in ["BEAM", "30x70", "K", kind, from, to, "", ""] {
            line(app, text);
        }
    }
    for text in ["SLAB", "P", "3,2", ""] {
        line(app, text);
    }
    doc(app)
        .model_space_entities()
        .find_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
            .then_some(entity.common().handle)
        })
        .expect("picked slab")
}

fn bands(app: &OpenCADStudio, slab: Handle) -> Vec<Vec<(f64, f64)>> {
    let mut rings = doc(app)
        .model_space_entities()
        .filter_map(|entity| {
            if !matches!(StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Piece { parent, part: PieceKind::SolidBand })) if parent == slab)
            {
                return None;
            }
            let EntityType::LwPolyline(poly) = entity else {
                return None;
            };
            let mut ring = poly
                .vertices
                .iter()
                .map(|v| (v.location.x, v.location.y))
                .collect::<Vec<_>>();
            ring.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
            Some(ring)
        })
        .collect::<Vec<_>>();
    rings.sort_by(|a, b| a[0].0.total_cmp(&b[0].0).then(a[0].1.total_cmp(&b[0].1)));
    rings
}

fn beam_vertices(app: &OpenCADStudio) -> Vec<Vec<codec::entities::mline::MLineVertex>> {
    doc(app)
        .model_space_entities()
        .filter_map(|entity| match entity {
            EntityType::MLine(beam) => Some(beam.vertices.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn colgroup_splits_families_keeps_members_and_undo_restores_one_step() {
    let mut app = fresh_app();
    let columns = four_columns(&mut app);
    let originals = columns
        .iter()
        .map(|h| insert(&app, *h).clone())
        .collect::<Vec<_>>();
    let before = drawing(&app);
    select(&mut app, &columns);
    let count = steps(&app);
    line(&mut app, "COLGROUP");
    assert_eq!(steps(&app), count + 1);
    assert!(objects(&app, false).is_empty());
    let groups = objects(&app, true);
    assert_eq!(groups.len(), 2);
    assert_eq!(app.tabs[app.active_tab].scene.selected.len(), 2);
    for (family, original) in [
        ("CONTINUOUS", &originals[..2]),
        ("STOPPED", &originals[2..]),
    ] {
        let handle = group(&app, family);
        let parent = insert(&app, handle);
        assert_eq!(parent.block_name, format!("STR COLGROUP {family} 1"));
        assert_eq!(parent.common.layer, "STR COL");
        assert_eq!(parent.insert_point, Vector3::ZERO);
        assert_eq!(
            (
                parent.rotation,
                parent.x_scale(),
                parent.y_scale(),
                parent.z_scale()
            ),
            (0.0, 1.0, 1.0, 1.0)
        );
        assert_eq!(parent.normal, Vector3::UNIT_Z);
        assert_eq!(
            StructRecord::read(doc(&app), handle).unwrap(),
            Some(StructRecord::Object(StructKind::ColumnGroup))
        );
        let record = doc(&app).block_records.get(&parent.block_name).unwrap();
        assert_eq!(record.base_point, Vector3::ZERO);
        let members = doc(&app)
            .entities_in_block(&parent.block_name)
            .collect::<Vec<_>>();
        assert_eq!(members.len(), 2);
        for (member, original) in members.into_iter().zip(original) {
            let EntityType::Insert(member) = member else {
                panic!("column INSERT")
            };
            assert_eq!(member.block_name, original.block_name);
            assert_eq!(member.insert_point, original.insert_point);
            assert_eq!(member.rotation, original.rotation);
            let mut common = member.common.clone();
            common.handle = original.common.handle;
            common.owner_handle = original.common.owner_handle;
            assert_eq!(common, original.common);
        }
    }
    let _ = app.update(Message::Undo);
    assert_eq!(drawing(&app), before);
    assert_eq!(objects(&app, false).len(), 4);
    assert!(objects(&app, true).is_empty());
    group_all(&mut app);
    let extra = [(0.0, 0.0), (6.0, 0.0)].map(|(x, y)| {
        test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(x, y, 0.0),
            0.0,
        )
    });
    select(&mut app, &extra);
    line(&mut app, "COLGROUP");
    assert!(objects(&app, true)
        .iter()
        .any(|h| insert(&app, *h).block_name == "STR COLGROUP CONTINUOUS 2"));
}

#[test]
fn colgroup_keeps_picked_slab_band_and_export_and_move_follows_in_one_step() {
    let mut app = fresh_app();
    four_columns(&mut app);
    // Hidden beams, so the columns keep the band grown around them and the band follows their move.
    let slab = frame_and_slab_of(&mut app, "H");
    let before_band = bands(&app, slab);
    let before_cuts = beam_vertices(&app);
    assert!(!before_band.is_empty());
    let original = export(&mut app, "band-before");
    group_all(&mut app);
    assert_corners(&bands(&app, slab), &before_band);
    assert_eq!(beam_vertices(&app), before_cuts);
    assert_corners(&export(&mut app, "band-grouped"), &original);
    let moved = group(&app, "CONTINUOUS");
    select(&mut app, &[moved]);
    let count = steps(&app);
    for text in ["MOVE", "0,0", "1,0"] {
        line(&mut app, text);
    }
    assert_eq!(steps(&app), count + 1);
    assert_ne!(bands(&app, slab), before_band);
    assert_ne!(beam_vertices(&app), before_cuts);
    // 30x60 cm means half extents (.15,.30). MOVE (1,0) maps the
    // lower centres (0,0),(6,0) to (1,0),(7,0); upper centres stay put.
    let expected = vec![
        vec![(-0.15, 3.7), (-0.15, 4.3), (0.15, 3.7), (0.15, 4.3)],
        vec![(0.85, -0.3), (0.85, 0.3), (1.15, -0.3), (1.15, 0.3)],
        vec![(5.85, 3.7), (5.85, 4.3), (6.15, 3.7), (6.15, 4.3)],
        vec![(6.85, -0.3), (6.85, 0.3), (7.15, -0.3), (7.15, 0.3)],
    ];
    assert_corners(&export(&mut app, "band-moved"), &expected);
    let _ = app.update(Message::Undo);
    assert_corners(&bands(&app, slab), &before_band);
    assert_eq!(beam_vertices(&app), before_cuts);
    assert_corners(&export(&mut app, "band-undone"), &original);
}

#[test]
fn mirrored_group_exports_literal_corners_and_explodes_to_plain_columns() {
    let mut app = fresh_app();
    four_columns(&mut app);
    let slab = frame_and_slab(&mut app);
    group_all(&mut app);
    let before_cuts = beam_vertices(&app);
    let before_band = bands(&app, slab);
    let mirrored = group(&app, "STOPPED");
    select(&mut app, &[mirrored]);
    for text in ["MIRROR", "10,0", "10,1", "Y"] {
        line(&mut app, text);
    }
    let mirrored = group(&app, "STOPPED");
    let parent = insert(&app, mirrored);
    // A reflection: one of the normal and the two in-plane scales is negative.
    assert!((parent.normal.z * parent.x_scale() * parent.y_scale()) < 0.0);
    assert_ne!(beam_vertices(&app), before_cuts);
    // The corner columns sit on the dropped beams and take no band of their own (the engineer's
    // rule, 2026-11-20), so removing them leaves this band unchanged.
    assert_corners(&bands(&app, slab), &before_band);
    // Reflection about x=10 gives x'=20-x: (0,4)->(20,4),
    // (6,4)->(14,4). Their half extents remain (.15,.30).
    let expected = vec![
        vec![(-0.15, -0.3), (-0.15, 0.3), (0.15, -0.3), (0.15, 0.3)],
        vec![(5.85, -0.3), (5.85, 0.3), (6.15, -0.3), (6.15, 0.3)],
        vec![(13.85, 3.7), (13.85, 4.3), (14.15, 3.7), (14.15, 4.3)],
        vec![(19.85, 3.7), (19.85, 4.3), (20.15, 3.7), (20.15, 4.3)],
    ];
    assert_corners(&export(&mut app, "mirrored"), &expected);
    select(&mut app, &[mirrored]);
    line(&mut app, "EXPLODE");
    let columns = objects(&app, false);
    assert_eq!(columns.len(), 2);
    for column in columns {
        let column = insert(&app, column);
        assert_eq!(
            (column.x_scale(), column.y_scale(), column.z_scale()),
            (1.0, 1.0, 1.0)
        );
        assert_eq!(column.normal, Vector3::UNIT_Z);
    }
    assert_corners(&export(&mut app, "mirror-exploded"), &expected);
}

#[test]
fn scale_of_a_group_is_refused_without_model_or_history_change() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    let handle = group(&app, "CONTINUOUS");
    select(&mut app, &[handle]);
    let before = drawing(&app);
    let count = steps(&app);
    for text in ["SCALE", "0,0", "2"] {
        line(&mut app, text);
    }
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(message(
        &app,
        "SCALE does not change structural sections; use Properties to change a size."
    ));
}

#[test]
fn explode_keeps_group_members_records_but_single_column_pieces_have_none() {
    let mut app = fresh_app();
    four_columns(&mut app);
    let original = export(&mut app, "explode-before");
    group_all(&mut app);
    let handle = group(&app, "CONTINUOUS");
    select(&mut app, &[handle]);
    let count = steps(&app);
    line(&mut app, "EXPLODE");
    assert_eq!(steps(&app), count + 1);
    let columns = objects(&app, false);
    assert_eq!(columns.len(), 2);
    assert_corners(&export(&mut app, "exploded"), &original);
    select(&mut app, &columns[..1]);
    let before = doc(&app)
        .model_space_entities()
        .map(|e| e.common().handle)
        .collect::<Vec<_>>();
    line(&mut app, "EXPLODE");
    let pieces = doc(&app)
        .model_space_entities()
        .filter(|e| !before.contains(&e.common().handle))
        .collect::<Vec<_>>();
    // The outline, the state hatch and the pick fill of the column's block.
    assert_eq!(pieces.len(), 3);
    assert!(pieces
        .iter()
        .any(|e| matches!(e, EntityType::LwPolyline(_))));
    assert_eq!(
        pieces
            .iter()
            .filter(|e| matches!(e, EntityType::Hatch(_)))
            .count(),
        2
    );
    assert!(pieces
        .iter()
        .all(|e| StructRecord::from_xdata(&e.common().extended_data)
            .unwrap()
            .is_none()));
}

#[test]
fn mixed_selection_groups_only_columns_and_reports_each_notice_once() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    let existing = group(&app, "CONTINUOUS");
    let columns = [(0.0, 0.0), (6.0, 0.0)].map(|(x, y)| {
        test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(x, y, 0.0),
            0.0,
        )
    });
    for text in ["LINE", "0,0", "6,0", ""] {
        line(&mut app, text);
    }
    let other = doc(&app)
        .model_space_entities()
        .find(|e| matches!(e, EntityType::Line(_)))
        .unwrap()
        .common()
        .handle;
    let untouched = doc(&app).get_entity(other).unwrap().clone();
    select(&mut app, &[columns[0], columns[1], other, existing]);
    line(&mut app, "COLGROUP");
    assert_eq!(doc(&app).get_entity(other), Some(&untouched));
    assert!(doc(&app).get_entity(existing).is_some());
    assert!(objects(&app, false).is_empty());
    assert_eq!(objects(&app, true).len(), 3);
    for notice in [
        "1 selected objects are not columns; they are not grouped.",
        "1 selected objects are already column groups.",
    ] {
        assert_eq!(
            app.command_line
                .history
                .iter()
                .filter(|e| e.text == notice)
                .count(),
            1
        );
    }
}

#[test]
fn groups_and_nested_records_survive_dxf_reload_with_identical_export() {
    let mut app = fresh_app();
    four_columns(&mut app);
    let original = export(&mut app, "reload-before");
    group_all(&mut app);
    let path = path("working");
    crate::io::save_as_version(doc(&app), &path, codec::DxfVersion::AC1032).unwrap();
    let loaded = crate::io::load_file(&path).unwrap();
    std::fs::remove_file(path).unwrap();
    let mut reopened = fresh_app();
    let i = reopened.active_tab;
    reopened.tabs[i].scene.document = loaded;
    reopened.tabs[i].scene.bump_geometry();
    assert_eq!(objects(&reopened, true).len(), 2);
    assert!(objects(&reopened, false).is_empty());
    for handle in objects(&reopened, true) {
        let name = &insert(&reopened, handle).block_name;
        let members = doc(&reopened).entities_in_block(name).collect::<Vec<_>>();
        assert_eq!(members.len(), 2);
        assert!(members.iter().all(|e| matches!(
            StructRecord::from_xdata(&e.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. })))
        )));
    }
    assert_corners(&export(&mut reopened, "reloaded"), &original);
}

#[test]
fn strselect_selects_groups_and_structcheck_names_stretched_member_and_group() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    select(&mut app, &[]);
    line(&mut app, "STRSELECT");
    let groups = objects(&app, true);
    assert_eq!(app.tabs[app.active_tab].scene.selected.len(), 2);
    assert!(groups
        .iter()
        .all(|h| app.tabs[app.active_tab].scene.selected.contains(h)));
    assert_eq!(
        crate::structural::model::Model::read(doc(&app))
            .unwrap()
            .inserts,
        0
    );
    let parent = group(&app, "CONTINUOUS");
    let member = doc(&app)
        .entities_in_block(&insert(&app, parent).block_name)
        .next()
        .unwrap();
    let nested = member.common().handle;
    let EntityType::Insert(member) = member else {
        panic!("member")
    };
    let outline = doc(&app)
        .entities_in_block(&member.block_name)
        .find(|e| matches!(e, EntityType::LwPolyline(_)))
        .unwrap()
        .common()
        .handle;
    let i = app.active_tab;
    let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(outline)
    else {
        panic!("outline")
    };
    // Double the definition's X coordinates: 30 cm becomes 60 cm,
    // while the nested INSERT still records 30x60.
    for vertex in &mut poly.vertices {
        vertex.location.x *= 2.0;
    }
    line(&mut app, "STRUCTCHECK");
    let note = format!(
        "Column group {}: Column {}:",
        crate::structural::model::tag(parent),
        crate::structural::model::tag(nested)
    );
    assert!(message(&app, &note));
}

#[test]
fn a_group_with_a_line_is_named_and_refused_by_check_export_and_slab() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    let parent = group(&app, "CONTINUOUS");
    let owner = doc(&app)
        .block_records
        .get(&insert(&app, parent).block_name)
        .unwrap()
        .handle;
    let mut extra = Line::from_points(Vector3::ZERO, Vector3::UNIT_X);
    extra.common.owner_handle = owner;
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .add_entity(EntityType::Line(extra))
        .unwrap();
    let name = format!("Column group {}:", crate::structural::model::tag(parent));
    line(&mut app, "STRUCTCHECK");
    assert!(message(&app, &name));
    let path = path("bad-group");
    let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
    assert!(!path.exists());
    assert!(message(&app, "ETABSOUT: nothing was written."));
    select(&mut app, &[]);
    let before = drawing(&app);
    let count = steps(&app);
    let history = app.command_line.history.len();
    line(&mut app, "SLAB");
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(message(&app, &name));
    assert!(app
        .command_line
        .history
        .iter()
        .skip(history)
        .any(|e| e.text.contains(&name)));
}

#[test]
fn copy_shares_group_definition_and_rotate_and_erase_follow_the_slab() {
    let mut app = fresh_app();
    four_columns(&mut app);
    // Hidden beams, so the columns keep the band grown around them and the band follows each
    // copy, turn and erase of the group.
    let slab = frame_and_slab_of(&mut app, "H");
    group_all(&mut app);
    let original_band = bands(&app, slab);
    let lower = group(&app, "CONTINUOUS");
    let name = insert(&app, lower).block_name.clone();
    let definitions = doc(&app).block_records.len();
    select(&mut app, &[lower]);
    line(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 1.0, 0.0);
    line(&mut app, "");
    assert_eq!(objects(&app, true).len(), 3);
    assert_eq!(doc(&app).block_records.len(), definitions);
    assert_eq!(
        objects(&app, true)
            .iter()
            .filter(|h| insert(&app, **h).block_name == name)
            .count(),
        2
    );
    assert_ne!(bands(&app, slab), original_band);
    // COPY (1,0) keeps four originals and adds centres (1,0),(7,0),
    // each with the same half extents (.15,.30).
    let copied = vec![
        vec![(-0.15, -0.3), (-0.15, 0.3), (0.15, -0.3), (0.15, 0.3)],
        vec![(-0.15, 3.7), (-0.15, 4.3), (0.15, 3.7), (0.15, 4.3)],
        vec![(0.85, -0.3), (0.85, 0.3), (1.15, -0.3), (1.15, 0.3)],
        vec![(5.85, -0.3), (5.85, 0.3), (6.15, -0.3), (6.15, 0.3)],
        vec![(5.85, 3.7), (5.85, 4.3), (6.15, 3.7), (6.15, 4.3)],
        vec![(6.85, -0.3), (6.85, 0.3), (7.15, -0.3), (7.15, 0.3)],
    ];
    assert_corners(&export(&mut app, "copied"), &copied);
    let _ = app.update(Message::Undo);
    assert_corners(&bands(&app, slab), &original_band);
    select(&mut app, &[lower]);
    for text in ["MOVE", "0,0", "1,0"] {
        line(&mut app, text);
    }
    let moved_band = bands(&app, slab);
    assert_ne!(moved_band, original_band);
    select(&mut app, &[lower]);
    for text in ["ROTATE", "0,0", "90"] {
        line(&mut app, text);
    }
    assert_ne!(bands(&app, slab), moved_band);
    // MOVE (1,0), then a quarter-turn (x,y)->(-y,x), puts the lower
    // centres at (0,1),(0,7); their half extents swap to (.30,.15).
    let rotated = vec![
        vec![(-0.3, 0.85), (-0.3, 1.15), (0.3, 0.85), (0.3, 1.15)],
        vec![(-0.3, 6.85), (-0.3, 7.15), (0.3, 6.85), (0.3, 7.15)],
        vec![(-0.15, 3.7), (-0.15, 4.3), (0.15, 3.7), (0.15, 4.3)],
        vec![(5.85, 3.7), (5.85, 4.3), (6.15, 3.7), (6.15, 4.3)],
    ];
    assert_corners(&export(&mut app, "rotated"), &rotated);
    let _ = app.update(Message::Undo);
    assert_corners(&bands(&app, slab), &moved_band);
    select(&mut app, &[lower]);
    line(&mut app, "ERASE");
    assert_eq!(objects(&app, true).len(), 1);
    assert_ne!(bands(&app, slab), moved_band);
    assert_corners(&export(&mut app, "erased"), &rotated[2..]);
    let _ = app.update(Message::Undo);
    assert_corners(&bands(&app, slab), &moved_band);
}

#[test]
fn colgroup_selection_prompt_finishes_on_enter_and_properties_are_read_only() {
    let mut app = fresh_app();
    let columns = four_columns(&mut app);
    select(&mut app, &[]);
    line(&mut app, "COLGROUP");
    assert_eq!(
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .unwrap()
            .prompt(),
        "Select columns:"
    );
    let _ = app.feed_command(StepInput::SelectionComplete(columns[..2].to_vec()));
    assert!(objects(&app, true).is_empty());
    line(&mut app, "");
    let groups = objects(&app, true);
    assert_eq!(groups.len(), 1);
    assert_eq!(objects(&app, false).len(), 2);
    select(&mut app, &groups);
    app.refresh_properties();
    let section = app.tabs[app.active_tab]
        .properties
        .sections
        .iter()
        .find(|section| section.title == "Structural")
        .unwrap();
    assert_eq!(section.props.len(), 1);
    assert_eq!(section.props[0].label, "Type");
    assert_eq!(
        section.props[0].value,
        crate::scene::model::object::PropValue::ReadOnly("Column group".to_owned())
    );
    let before = drawing(&app);
    let count = steps(&app);
    line(&mut app, "COLGROUP");
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(message(
        &app,
        "1 selected objects are already column groups."
    ));
}

#[test]
fn colgroup_locked_layer_and_handle_exhaustion_leave_the_drawing_unchanged() {
    for locked in [true, false] {
        let mut app = fresh_app();
        let columns = four_columns(&mut app);
        let i = app.active_tab;
        if locked {
            app.tabs[i]
                .scene
                .document
                .layers
                .get_mut("STR COL")
                .unwrap()
                .flags
                .locked = true;
        } else {
            app.tabs[i].scene.document.header.handle_seed = u64::MAX;
        }
        select(&mut app, &columns);
        let before = drawing(&app);
        let structure = app.tabs[i].scene.document.snapshot_structure();
        let selected = app.tabs[i].scene.selected.clone();
        let count = steps(&app);
        let revision = app.tabs[i].edit_revision;
        let scene_revision = app.tabs[i].scene.entity_revision;
        line(&mut app, "COLGROUP");
        assert_eq!(drawing(&app), before);
        assert!(app.tabs[i].scene.document.structure_matches(&structure));
        assert_eq!(steps(&app), count);
        assert_eq!(app.tabs[i].edit_revision, revision);
        assert_eq!(app.tabs[i].scene.entity_revision, scene_revision);
        assert_eq!(app.tabs[i].scene.selected, selected);
        assert!(message(
            &app,
            if locked {
                "Layer \"STR COL\" is locked."
            } else {
                "no free handle"
            }
        ));
    }
}

fn instance_bounds(app: &OpenCADStudio) -> Vec<(f64, f64, f64, f64)> {
    let mut bounds = crate::modules::structure::column::column_instances(doc(app))
        .unwrap()
        .into_iter()
        .map(|instance| {
            let xs = instance.corners.map(|p| p.x);
            let ys = instance.corners.map(|p| p.y);
            let min = |v: [f64; 4]| v.into_iter().fold(f64::INFINITY, f64::min);
            let max = |v: [f64; 4]| v.into_iter().fold(f64::NEG_INFINITY, f64::max);
            let round = |v: f64| (v * 1e9).round() / 1e9;
            (
                round(min(xs)),
                round(min(ys)),
                round(max(xs)),
                round(max(ys)),
            )
        })
        .collect::<Vec<_>>();
    bounds.sort_by(|a, b| a.partial_cmp(b).unwrap());
    bounds
}

fn point_at(app: &mut OpenCADStudio, world: DVec3) {
    let i = app.active_tab;
    let at = {
        let cam = app.tabs[i].scene.camera.borrow();
        let pixel = cam
            .project(
                world,
                iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
            )
            .expect("the point is in view");
        iced::Point::new(pixel.x, pixel.y)
    };
    let _ = app.update(Message::ViewportMove(at));
}

fn click(app: &mut OpenCADStudio) {
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

#[test]
fn a_units_change_rebuilds_grouped_columns_and_keeps_group_and_member_positions() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    let before = instance_bounds(&app);
    let count = steps(&app);
    let _ = app.update(Message::SetDrawingUnits(4));
    assert_eq!(doc(&app).header.insertion_units, 4);
    assert_eq!(objects(&app, true).len(), 2);
    // The centres keep their numbers (0,0),(6,0),(0,4),(6,4); a 30x60 cm
    // column is now 300x600 mm, half extents (150,300).
    assert_eq!(
        instance_bounds(&app),
        vec![
            (-150.0, -300.0, 150.0, 300.0),
            (-150.0, -296.0, 150.0, 304.0),
            (-144.0, -300.0, 156.0, 300.0),
            (-144.0, -296.0, 156.0, 304.0),
        ]
    );
    assert_eq!(steps(&app), count + 1);
    // Undo keeps path identities by design, so compare what the columns read.
    let _ = app.update(Message::Undo);
    assert_eq!(doc(&app).header.insertion_units, 6);
    assert_eq!(instance_bounds(&app), before);
}

#[test]
fn a_beam_attaches_to_a_grouped_column_and_a_click_on_it_picks_the_group() {
    let mut app = fresh_app();
    four_columns(&mut app);
    group_all(&mut app);
    let lower = group(&app, "CONTINUOUS");
    select(&mut app, &[]);
    let _ = app.run_command_line("ZOOM EXTENTS");
    app.snapper.snap_enabled = true;
    app.snapper.enabled = [crate::snap::SnapType::GeometricCenter]
        .into_iter()
        .collect();
    let _ = app.run_command_line("BEAM");
    line(&mut app, "30x70");
    line(&mut app, "3,-2");
    point_at(&mut app, DVec3::new(6.01, 0.02, 0.0));
    assert_eq!(
        app.tabs[app.active_tab].snap_result.unwrap().snap_type,
        crate::snap::SnapType::GeometricCenter
    );
    click(&mut app);
    line(&mut app, "");
    line(&mut app, "");
    let end = doc(&app)
        .model_space_entities()
        .find_map(|entity| match entity {
            EntityType::MLine(beam) => beam.vertices.last().map(|v| v.position),
            _ => None,
        })
        .expect("the beam");
    assert_eq!((end.x, end.y), (6.0, 0.0));
    select(&mut app, &[]);
    // On the right face of the column at (0,0), half width .15.
    point_at(&mut app, DVec3::new(0.15, 0.1, 0.0));
    click(&mut app);
    assert!(app.tabs[app.active_tab].scene.selected.contains(&lower));
}

#[test]
fn an_elevated_column_is_refused_and_nothing_changes() {
    let mut app = fresh_app();
    let columns = four_columns(&mut app);
    let i = app.active_tab;
    if let Some(EntityType::Insert(insert)) = app.tabs[i].scene.document.get_entity_mut(columns[1])
    {
        insert.insert_point.z = 3.0;
    }
    app.tabs[i].scene.bump_geometry();
    select(&mut app, &columns);
    let before = drawing(&app);
    let count = steps(&app);
    line(&mut app, "COLGROUP");
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert!(message(
        &app,
        &format!(
            "Column {} is not at plan level (its insertion point has a Z value); nothing was grouped.",
            crate::structural::model::tag(columns[1])
        )
    ));
}

#[test]
fn colgroup_makes_one_group_per_column_state() {
    let mut app = fresh_app();
    // One column of each state, so COLGROUP must make four groups, one per
    // state (Continuous, Stopped, Planted, Rotated), named by the state alone.
    let columns = [
        (0.0, 0.0, ColumnState::Continuous),
        (6.0, 0.0, ColumnState::Stopped),
        (0.0, 4.0, ColumnState::Planted),
        (6.0, 4.0, ColumnState::Rotated),
    ]
    .into_iter()
    .map(|(x, y, state)| test_support::draw(&mut app, 30.0, 60.0, state, DVec3::new(x, y, 0.0), 0.0))
    .collect::<Vec<_>>();
    select(&mut app, &columns);
    line(&mut app, "COLGROUP");
    assert!(objects(&app, false).is_empty());
    let groups = objects(&app, true);
    assert_eq!(groups.len(), 4);
    let mut names = groups
        .iter()
        .map(|handle| insert(&app, *handle).block_name.clone())
        .collect::<Vec<_>>();
    names.sort();
    assert_eq!(
        names,
        vec![
            "STR COLGROUP CONTINUOUS 1".to_owned(),
            "STR COLGROUP PLANTED 1".to_owned(),
            "STR COLGROUP ROTATED 1".to_owned(),
            "STR COLGROUP STOPPED 1".to_owned(),
        ]
    );
    // Every state keeps its one column, so each group holds exactly one member.
    for handle in &groups {
        let name = insert(&app, *handle).block_name.clone();
        assert_eq!(doc(&app).entities_in_block(&name).count(), 1);
    }
}
