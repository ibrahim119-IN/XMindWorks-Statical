//! Associative structural hatch seeds through commands, structural follow and DXF I/O.

use codec::entities::Hatch;
use codec::{CadDocument, DxfVersion, EntityType, Handle};
use glam::DVec3;
use kernel::geom2d::{contains, distance_to, Curve, Tolerance};

use crate::app::{Message, OpenCADStudio};
use crate::modules::structure::column::test_support;
use crate::structural::{ColumnState, PieceKind, StructRecord};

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

fn associative_hatches(doc: &CadDocument) -> Vec<&Hatch> {
    doc.block_records
        .iter()
        .filter(|record| !record.is_paper_space())
        .flat_map(|record| record.entity_handles.iter())
        .filter_map(|handle| match doc.get_entity(*handle) {
            Some(EntityType::Hatch(hatch)) if hatch.is_associative => Some(hatch),
            _ => None,
        })
        .collect()
}

fn assert_hatch_seeds(doc: &CadDocument) {
    let hatches = associative_hatches(doc);
    assert!(!hatches.is_empty(), "the drawing has associative hatches");
    for hatch in hatches {
        assert!(!hatch.seed_points.is_empty(), "{:?}", hatch.common.handle);
        assert_eq!(
            hatch.seed_points.len(),
            hatch
                .paths
                .iter()
                .filter(|path| path.flags.is_external())
                .count(),
            "one seed per outermost path"
        );
        let paths: Vec<Vec<Curve>> = hatch
            .paths
            .iter()
            .map(|path| {
                path.edges
                    .iter()
                    .map(|edge| crate::entities::hatch::edge_curve(edge).expect("exact hatch edge"))
                    .collect()
            })
            .collect();
        for seed in &hatch.seed_points {
            let point = [seed.x, seed.y];
            let inside: Vec<_> = paths
                .iter()
                .map(|curves| contains(curves, point, Tolerance::new(1.0e-6)))
                .collect();
            assert_eq!(inside.iter().filter(|inside| **inside).count() % 2, 1);
            assert!(hatch
                .paths
                .iter()
                .zip(&inside)
                .any(|(path, inside)| path.flags.is_external() && *inside));
            assert!(hatch
                .paths
                .iter()
                .zip(&inside)
                .all(|(path, inside)| path.flags.is_external() || !*inside));
            for curve in paths.iter().flatten() {
                assert!(
                    distance_to(curve, point) > 1.0e-6,
                    "seed {point:?} is on hatch {:?}'s boundary",
                    hatch.common.handle
                );
            }
        }
    }
}

fn slab(app: &mut OpenCADStudio) {
    // The same 6 x 4 m bay and dropped 30x70 beams as slab_tests.rs.
    for (from, to) in [
        ("0,0", "6,0"),
        ("6,0", "6,4"),
        ("6,4", "0,4"),
        ("0,4", "0,0"),
    ] {
        for text in ["BEAM", "30x70", "K", "D", from, to, "", ""] {
            type_line(app, text);
        }
    }
    for text in ["SLAB", "T", "X", "0,0", "6,0", "6,4", "0,4", "", ""] {
        type_line(app, text);
    }
}

fn column(app: &mut OpenCADStudio, x: f64, y: f64) -> Handle {
    test_support::draw(
        app,
        30.0,
        70.0,
        ColumnState::Continuous,
        DVec3::new(x, y, 0.0),
        0.0,
    )
}

fn ribs(app: &OpenCADStudio) -> Hatch {
    let hatches: Vec<_> = doc(app)
        .model_space_entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch)
                if matches!(
                    StructRecord::from_xdata(&hatch.common.extended_data),
                    Ok(Some(StructRecord::Piece {
                        part: PieceKind::Ribs,
                        ..
                    }))
                ) =>
            {
                Some(hatch.clone())
            }
            _ => None,
        })
        .collect();
    assert_eq!(hatches.len(), 1, "one ribs hatch in the bay");
    hatches[0].clone()
}

fn slab_with_columns(app: &mut OpenCADStudio) -> Handle {
    slab(app);
    assert_eq!(ribs(app).paths.len(), 1);
    assert_hatch_seeds(doc(app));
    // A 30x70 cm column grown by .30 m has half-sizes (.45, .65).
    // At (2,2) its x range is 1.55..2.45; the slab centre (6/2,4/2)
    // is (3,2), whose island's x range is 2.55..3.45. Both are wholly
    // inside the beam inset .15+.30=.45, with separate island paths.
    column(app, 2.0, 2.0);
    assert_eq!(ribs(app).paths.len(), 2);
    assert_hatch_seeds(doc(app));
    let centre = column(app, 3.0, 2.0);
    assert_eq!(ribs(app).paths.len(), 3);
    assert_hatch_seeds(doc(app));
    centre
}

fn wall(app: &mut OpenCADStudio, closed: bool) {
    type_line(app, "WALL");
    type_line(app, "25");
    let points = if closed {
        &["0,0", "5,0", "5,3", "0,3"][..]
    } else {
        &["0,0", "5,0", "5,3"][..]
    };
    for point in points {
        type_line(app, point);
    }
    type_line(app, if closed { "C" } else { "" });
}

#[test]
fn column_hatch_seed_in_block_definition() {
    let mut app = fresh_app();
    let handle = column(&mut app, 0.0, 0.0);
    let (hatch_handle, _) = test_support::hatch(doc(&app), handle);
    assert!(!doc(&app)
        .model_space_entities()
        .any(|entity| entity.common().handle == hatch_handle));
    assert_hatch_seeds(doc(&app));
}

#[test]
fn slab_hatch_seed_avoids_column_islands() {
    let mut app = fresh_app();
    slab_with_columns(&mut app);
}

#[test]
fn wall_hatch_seed_in_state_hatch_and_closed_core() {
    for closed in [false, true] {
        let mut app = fresh_app();
        wall(&mut app, closed);
        let hatches = associative_hatches(doc(&app));
        assert_eq!(hatches.len(), 1);
        // An open run has one outline; a closed core has outer and inner rings.
        assert_eq!(hatches[0].paths.len(), if closed { 2 } else { 1 });
        assert_hatch_seeds(doc(&app));
    }
}

#[test]
fn slab_hatch_seed_recomputed_after_structural_follow() {
    let mut app = fresh_app();
    let centre = slab_with_columns(&mut app);
    let before = ribs(&app);
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[centre]);
    for text in ["MOVE", "0,0", "0,-1"] {
        type_line(&mut app, text);
    }
    // (3,2)+(0,-1)=(3,1); its grown y range is .35..1.65.
    // It now joins the bottom band at y=.45 instead of remaining an island.
    let after = ribs(&app);
    assert_ne!(after.paths, before.paths);
    assert_ne!(after.seed_points, before.seed_points);
    assert_hatch_seeds(doc(&app));
    let _ = app.update(Message::Undo);
    assert_eq!(ribs(&app), before, "undo restores the complete hatch image");
    assert_hatch_seeds(doc(&app));
    let _ = app.update(Message::Redo);
    assert_eq!(ribs(&app), after, "redo restores the regenerated hatch image");
    assert_hatch_seeds(doc(&app));
}

#[test]
fn slab_hatch_seed_recomputed_after_generic_boundary_move() {
    let mut app = fresh_app();
    slab(&mut app);
    let before = ribs(&app);
    assert_eq!(before.paths.len(), 1);
    assert_eq!(before.paths[0].boundary_handles.len(), 1);
    assert_hatch_seeds(doc(&app));
    let band = before.paths[0].boundary_handles[0];
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[band]);
    // The beam inset is .30/2+.30=.45 m, so the band boundary spans
    // x=.45..5.55. MOVE (6,0) puts it at 6.45..11.55, clear of every old seed.
    for text in ["MOVE", "0,0", "6,0"] {
        type_line(&mut app, text);
    }
    let after = ribs(&app);
    assert_eq!(after.common.handle, before.common.handle);
    assert_eq!(after.paths[0].boundary_handles, vec![band]);
    assert_ne!(after.paths, before.paths);
    assert_ne!(after.seed_points, before.seed_points);
    let curves: Vec<_> = after.paths[0]
        .edges
        .iter()
        .map(|edge| crate::entities::hatch::edge_curve(edge).expect("exact hatch edge"))
        .collect();
    for seed in &before.seed_points {
        assert!(!contains(&curves, [seed.x, seed.y], Tolerance::new(1.0e-6)));
    }
    assert_hatch_seeds(doc(&app));
}

#[test]
fn structural_hatch_seed_dxf_round_trip() {
    let mut app = fresh_app();
    slab_with_columns(&mut app);
    // The wall_tests.rs core translated by (0,6): y=0,3 becomes y=6,9.
    for text in ["WALL", "25", "0,6", "5,6", "5,9", "0,9", "C"] {
        type_line(&mut app, text);
    }
    assert_hatch_seeds(doc(&app));
    let path = std::env::temp_dir()
        .join(format!("ac1-b4-hatch-seed-{}.dxf", std::process::id()));
    // Removed when the test ends, also when an assertion fails.
    struct RemoveOnDrop(std::path::PathBuf);
    impl Drop for RemoveOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }
    let _remove = RemoveOnDrop(path.clone());
    crate::io::save_as_version(doc(&app), &path, DxfVersion::AC1032).expect("save structural DXF");
    let bytes = std::fs::read(&path).expect("saved DXF bytes");
    let text = std::str::from_utf8(&bytes).expect("text DXF");
    let lines: Vec<_> = text.lines().collect();
    let pairs: Vec<_> = lines
        .chunks_exact(2)
        .map(|pair| {
            (
                pair[0].trim().parse::<i16>().expect("group code"),
                pair[1].trim(),
            )
        })
        .collect();
    let mut written = 0;
    for entity in pairs
        .split(|(code, _)| *code == 0)
        .filter(|entity| entity.iter().any(|pair| *pair == (100, "AcDbHatch")))
    {
        let handle = entity
            .iter()
            .find(|(code, _)| *code == 5)
            .expect("hatch handle")
            .1;
        let handle = Handle::new(u64::from_str_radix(handle, 16).expect("hex hatch handle"));
        let Some(EntityType::Hatch(hatch)) = doc(&app).get_entity(handle) else {
            panic!("saved hatch exists in the drawing");
        };
        let count = entity
            .iter()
            .position(|(code, _)| *code == 98)
            .expect("group 98");
        assert_eq!(
            entity[count].1.parse::<usize>().expect("seed count"),
            hatch.seed_points.len()
        );
        for (index, seed) in hatch.seed_points.iter().enumerate() {
            let x = entity[count + 1 + 2 * index];
            let y = entity[count + 2 + 2 * index];
            assert_eq!(x.0, 10);
            assert_eq!(y.0, 20);
            assert_eq!(x.1.parse::<f64>().expect("seed x"), seed.x);
            assert_eq!(y.1.parse::<f64>().expect("seed y"), seed.y);
        }
        if hatch.is_associative {
            written += 1;
        } else {
            // The only hatches bound to no boundary entity are the pick areas: a slab's and a column's.
            assert!(
                ["STR SLAB AREA", "STR COL AREA"].contains(&hatch.common.layer.as_str()),
                "{}",
                hatch.common.layer
            );
        }
    }
    assert_eq!(written, associative_hatches(doc(&app)).len());
    let (loaded, _) = crate::io::load_bytes_finalized(&path, bytes).expect("reload structural DXF");
    assert_eq!(associative_hatches(&loaded).len(), written);
    for before in associative_hatches(doc(&app)) {
        let Some(EntityType::Hatch(after)) = loaded.get_entity(before.common.handle) else {
            panic!("the hatch survived reload");
        };
        assert!(after.is_associative);
        assert_eq!(after.seed_points, before.seed_points);
    }
    assert_hatch_seeds(&loaded);
}

#[test]
fn hatch_seed_refresh_keeps_the_old_seeds_when_no_path_gives_one() {
    let old = vec![codec::types::Vector2::new(1.0, 1.0)];
    let mut hatch = Hatch {
        seed_points: old.clone(),
        ..Hatch::default()
    };
    // No external path, so the recompute finds no seed.
    crate::scene::Scene::refresh_hatch_seeds(&mut hatch);
    assert_eq!(hatch.seed_points, old);
    let mut unseeded = Hatch::default();
    crate::scene::Scene::refresh_hatch_seeds(&mut unseeded);
    assert!(unseeded.seed_points.is_empty());
}
