//! PF1-015 B-D: candidates, picks, snaps and grips read repeated INSERTs through their
//! records. Each test compares the record-backed result with the flat copies it stands
//! in for, bit for bit, through the real owners (`interaction_candidates_near`,
//! `click_hit`, `click_hits_all`).

use std::sync::Arc;
use std::time::{Duration, Instant};

use codec::entities::{Insert, LwPolyline};
use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::{DVec3, Mat4};
use iced::{Point, Rectangle, Size};

use super::Scene;
use crate::scene::resident::{Holes, ResidentWires};
use crate::scene::model::instance_record::{
    record_views, reset_wires_live_peak, wire_heap_bytes, wires_live_peak, wires_materialised,
};
use crate::scene::model::wire_model::WireModel;
use crate::scene::pick::hit_test::{box_hit, click_hit, click_hits_all};
use crate::scene::pick::interaction_index::{CandidateWire, InteractionCandidates, InteractionIndex};
use crate::scene::pipeline::wire_arena::partition_wires;
use crate::scene::pipeline::wire_gpu::{
    block_member_groups, fast_parse_u64, BlockItem, BlockMember,
};
use crate::snap::{SnapResult, Snapper};

/// The survey-scale point the drawings are placed at.
pub(crate) const SURVEY: [f64; 3] = [9_876_543.25, 6_543_210.75, 0.0];
const BOUNDS: (f32, f32) = (1000.0, 1000.0);
const RADIUS_PX: f32 = 4.0;

/// (offset from SURVEY, rotation in radians, x/y/z scale; a negative scale mirrors).
pub(crate) type Placement = ([f64; 2], f64, [f64; 3]);

/// `count` INSERTs of block SLAB on a grid, cycling through plain, mirrored, scaled and
/// mirrored-and-scaled placements with a different rotation for each.
pub(crate) fn grid_placements(count: usize) -> Vec<Placement> {
    (0..count)
        .map(|k| {
            let offset = [(k % 70) as f64 * 3.0, (k / 70) as f64 * 3.0];
            let rotation = (k % 7) as f64 * 0.37;
            let scale = match k % 4 {
                0 => [1.0, 1.0, 1.0],
                1 => [-1.0, 1.0, 1.0],
                2 => [2.5, 2.5, 1.0],
                _ => [-0.5, 1.5, 1.0],
            };
            (offset, rotation, scale)
        })
        .collect()
}

/// Adds block `name`, an open polyline of three vertices, and returns its handle.
pub(crate) fn add_slab_block(scene: &mut Scene, name: &str) -> Handle {
    let mut block = codec::tables::BlockRecord::new(name);
    block.handle = scene.document.allocate_handle();
    let handle = block.handle;
    scene.document.block_records.add(block).unwrap();
    let mut outline = EntityType::LwPolyline(LwPolyline::from_points(vec![
        Vector2::new(0.0, -0.4),
        Vector2::new(0.5, 0.4),
        Vector2::new(1.0, -0.4),
    ]));
    outline.common_mut().owner_handle = handle;
    scene.document.add_entity(outline).unwrap();
    handle
}

pub(crate) fn insert_at(block: &str, placement: Placement) -> EntityType {
    let (offset, rotation, scale) = placement;
    let point = Vector3::new(SURVEY[0] + offset[0], SURVEY[1] + offset[1], SURVEY[2]);
    let mut insert = Insert::new(block, point).with_scale(scale[0], scale[1], scale[2]);
    insert.rotation = rotation;
    EntityType::Insert(insert)
}

/// A scene of one INSERT of SLAB per placement, with its resident model wires and an
/// interaction index over them, as a drawing reaches the pick path.
fn resident_scene(placements: &[Placement]) -> (Scene, ResidentWires) {
    resident_scene_with(placements, false)
}

/// As `resident_scene`; with `poisoned`, the set drops the flat copies of its INSERT members
/// (PF1-015 d2), so its members are read through their records only. Without it the set keeps the
/// copies, which is the copy path the dropped set is compared against.
fn resident_scene_with(placements: &[Placement], poisoned: bool) -> (Scene, ResidentWires) {
    let mut scene = Scene::new();
    scene.keep_record_copies.set(!poisoned);
    add_slab_block(&mut scene, "SLAB");
    let inserts = placements
        .iter()
        .map(|&placement| insert_at("SLAB", placement))
        .collect();
    scene.add_entities(inserts);
    let wires = scene.hit_test_wires();
    let index = Arc::new(InteractionIndex::build_set(&wires));
    scene.cache_interaction_index(scene.geometry_epoch, Arc::clone(wires.ordinary_arc()), index);
    (scene, wires)
}

/// The copies of every wire of `set` in logical order, as the copy path holds them: the flat
/// reference a dropped set is compared against (PF1-015 d2).
pub(crate) fn full_copies(set: &ResidentWires) -> ResidentWires {
    let copies: Vec<WireModel> = set.iter().map(|view| view.materialise()).collect();
    ResidentWires::new(Arc::new(copies))
}

/// The copies of the block wires of `set` in logical order: the flat reference a record path is
/// compared with. A member's copy is built from its record for this call alone.
fn block_copies(set: &ResidentWires) -> Vec<WireModel> {
    set.iter()
        .filter(|view| view.metadata().render_instance.is_some())
        .map(|view| view.wire().into_owned())
        .collect()
}

/// The point `local` of the SLAB outline as `placement` draws it, relative to SURVEY.
fn point_of(placement: Placement, local: [f64; 2]) -> [f64; 2] {
    let (offset, rotation, scale) = placement;
    let (x, y) = (scale[0] * local[0], scale[1] * local[1]);
    let (sin, cos) = rotation.sin_cos();
    [offset[0] + cos * x - sin * y, offset[1] + sin * x + cos * y]
}

/// The apex of the SLAB outline, a key vertex.
fn apex_of(placement: Placement) -> [f64; 2] {
    point_of(placement, [0.5, 0.4])
}

/// The world cursor for a probe at `relative` (from SURVEY). The eye sits on the cursor,
/// so the probe is the screen centre and survey-scale coordinates stay relative.
fn probe(relative: [f64; 2]) -> DVec3 {
    DVec3::new(SURVEY[0] + relative[0], SURVEY[1] + relative[1], SURVEY[2])
}

fn bounds() -> Rectangle {
    Rectangle::with_size(Size::new(BOUNDS.0, BOUNDS.1))
}

fn centre() -> Point {
    Point::new(BOUNDS.0 * 0.5, BOUNDS.1 * 0.5)
}

/// Whether two wire copies agree in every field the pick and draw paths read, bit for bit.
pub(crate) fn same_wire(copy: &WireModel, flat: &WireModel) -> bool {
    let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
        points.iter().map(|p| p.map(f32::to_bits)).collect()
    };
    copy.name == flat.name
        && bits(&copy.points) == bits(&flat.points)
        && bits(&copy.points_low) == bits(&flat.points_low)
        && bits(&copy.fill_tris) == bits(&flat.fill_tris)
        && bits(&copy.fill_tris_low) == bits(&flat.fill_tris_low)
        && bits(&copy.pick_tris) == bits(&flat.pick_tris)
        && bits(&copy.pick_tris_low) == bits(&flat.pick_tris_low)
        && copy.color.map(f32::to_bits) == flat.color.map(f32::to_bits)
        && copy.display_visible == flat.display_visible
        && copy.fill_is_3d == flat.fill_is_3d
        && copy.depth_override == flat.depth_override
        && format!("{:?}", copy.snap_pts) == format!("{:?}", flat.snap_pts)
        && copy
            .key_vertices
            .iter()
            .map(|v| v.map(f64::to_bits))
            .eq(flat.key_vertices.iter().map(|v| v.map(f64::to_bits)))
        && format!("{:?}", copy.tangent_geoms) == format!("{:?}", flat.tangent_geoms)
        && copy
            .render_instance
            .map(|i| (i.source_id, i.translation.map(f64::to_bits)))
            == flat
                .render_instance
                .map(|i| (i.source_id, i.translation.map(f64::to_bits)))
}

/// Every wire the candidates read is a flat copy, bit for bit: its owned copy, and each field
/// its view reads.
fn assert_read_wires_are_flat_copies(candidates: &InteractionCandidates, set: &ResidentWires) {
    let copies = full_copies(set);
    let wires = copies.ordinary();
    for index in 0..candidates.len() {
        let Some(view) = candidates.get(index) else {
            continue;
        };
        // A record names all of its INSERT's wires alike, so the flat wire is the one of
        // that name which the copy matches bit for bit.
        let copy = view.materialise();
        let flat = wires
            .iter()
            .filter(|flat| flat.name == view.source_name())
            .find(|flat| same_wire(&copy, flat))
            .unwrap_or_else(|| {
                panic!(
                    "candidate wire {} is not bit-identical to its flat copy",
                    view.source_name()
                )
            });
        assert_view_matches_flat(&view, flat);
    }
}

/// Each field the view reads equals the flat copy's, bit for bit.
fn assert_view_matches_flat(view: &CandidateWire, flat: &WireModel) {
    let bits = |point: [f32; 3]| point.map(f32::to_bits);
    // Text vertices: the view's buffer is the copy's, vertex by vertex.
    let text = view.text_verts();
    assert_eq!(text.len(), flat.text_verts.len(), "text vertex count");
    for (index, (vertex, flat_vertex)) in text.iter().zip(&flat.text_verts).enumerate() {
        assert_eq!(
            format!("{vertex:?}"),
            format!("{flat_vertex:?}"),
            "text vertex {index}"
        );
    }
    assert_eq!(view.point_count(), flat.points.len());
    for index in 0..flat.points.len() {
        let low = flat.points_low.get(index).copied().unwrap_or([0.0; 3]);
        let (high, view_low) = view.point_pair(index).expect("point");
        assert_eq!(
            (bits(high), bits(view_low)),
            (bits(flat.points[index]), bits(low)),
            "point {index}"
        );
    }
    assert_eq!(view.fill_count(), flat.fill_tris.len());
    for index in 0..flat.fill_tris.len() {
        let low = flat.fill_tris_low.get(index).copied().unwrap_or([0.0; 3]);
        let (high, view_low) = view.fill_pair(index).expect("fill");
        assert_eq!((bits(high), bits(view_low)), (bits(flat.fill_tris[index]), bits(low)));
    }
    assert_eq!(view.pick_count(), flat.pick_tris.len());
    for index in 0..flat.pick_tris.len() {
        let low = flat.pick_tris_low.get(index).copied().unwrap_or([0.0; 3]);
        let (high, view_low) = view.pick_pair(index).expect("pick");
        assert_eq!((bits(high), bits(view_low)), (bits(flat.pick_tris[index]), bits(low)));
    }
    assert_eq!(view.key_vertex_count(), flat.key_vertices.len());
    for (index, key) in flat.key_vertices.iter().enumerate() {
        let read = view.key_vertex(index).expect("key vertex");
        assert_eq!(read.map(f64::to_bits), key.map(f64::to_bits), "key vertex {index}");
    }
    assert_eq!(view.snap_point_count(), flat.snap_pts.len());
    for (index, (point, hint)) in flat.snap_pts.iter().enumerate() {
        let (read, read_hint) = view.snap_point(index).expect("snap point");
        assert_eq!(
            (read.to_array().map(f64::to_bits), format!("{read_hint:?}")),
            (point.to_array().map(f64::to_bits), format!("{hint:?}")),
            "snap point {index}"
        );
    }
    assert_eq!(view.tangent_count(), flat.tangent_geoms.len());
    for (index, tangent) in flat.tangent_geoms.iter().enumerate() {
        let read = view.tangent_geom(index).expect("tangent");
        assert_eq!(format!("{read:?}"), format!("{tangent:?}"), "tangent {index}");
    }
    assert_eq!(view.aabb().map(f32::to_bits), flat.aabb.map(f32::to_bits), "aabb");
    assert_eq!(view.render_instance(), flat.render_instance, "render instance");
    assert_eq!(view.point_marker(), flat.point_marker, "point marker");
}

/// Picks at `cursor` through the real owner give the same wire, and the same ordered
/// list of wires, as the flat copies. Returns how many record-backed wires the candidates
/// read through their records.
fn assert_picks_match_flat(
    scene: &Scene,
    wires: &ResidentWires,
    view: Mat4,
    cursor: DVec3,
) -> usize {
    let bounds = bounds();
    let candidates = scene.interaction_candidates_near(
        wires.clone(),
        cursor,
        view,
        cursor,
        bounds,
        RADIUS_PX,
    );
    let flat = InteractionCandidates::all(full_copies(wires));
    let point = centre();
    let before = wires_materialised();
    let views_before = record_views();
    let overlay_hit = click_hit(
        point,
        &candidates,
        view,
        cursor,
        bounds,
        false,
        RADIUS_PX,
        &Default::default(),
        None,
    );
    let flat_hit = click_hit(
        point,
        &flat,
        view,
        cursor,
        bounds,
        false,
        RADIUS_PX,
        &Default::default(),
        None,
    );
    assert_eq!(
        overlay_hit, flat_hit,
        "the pick at {cursor:?} differs from the flat copies"
    );
    let overlay_all = click_hits_all(
        point,
        &candidates,
        view,
        cursor,
        bounds,
        false,
        RADIUS_PX,
        None,
    );
    let flat_all = click_hits_all(point, &flat, view, cursor, bounds, false, RADIUS_PX, None);
    assert_eq!(
        overlay_all, flat_all,
        "the pick order at {cursor:?} differs from the flat copies"
    );
    let built = wires_materialised() - before;
    assert_eq!(built, 0, "a pick builds no copy of a record-covered wire: built {built}");
    let read = record_views() - views_before;
    assert_read_wires_are_flat_copies(&candidates, wires);
    read
}

/// Survey-coordinate picks through records match the flat copies for rotated, mirrored
/// and scaled INSERTs, in the flat ortho view and in a tilted view.
#[test]
fn picks_through_records_match_the_flat_copies_at_survey_coordinates() {
    let placements = grid_placements(4_200);
    let (scene, wires) = resident_scene(&placements);
    assert!(
        wires.records().is_some(),
        "the resident set of plain INSERTs carries records"
    );
    assert!(
        scene.interaction_index_worthwhile(&wires),
        "the set is large enough to take the indexed path"
    );
    let ortho = Mat4::IDENTITY;
    let tilted = Mat4::from_rotation_x(0.6);
    let mut record_reads = 0;
    for placement in placements.iter().step_by(151) {
        let cursor = probe(apex_of(*placement));
        for view in [ortho, tilted] {
            let read = assert_picks_match_flat(&scene, &wires, view, cursor);
            assert!(read >= 1, "the probed INSERT is read through its record");
            record_reads += read;
        }
    }
    assert!(record_reads > 0);
}

/// A pick builds no copy of a record-covered wire, and reads through records only the
/// INSERTs it reaches (PF1-015 F3a).
#[test]
fn a_pick_builds_no_copy_and_reads_only_the_inserts_it_reaches() {
    let placements = grid_placements(4_200);
    let (scene, wires) = resident_scene(&placements);
    let cursor = probe(apex_of(placements[2_107]));

    let candidates = scene.interaction_candidates_near(
        wires.clone(),
        cursor,
        Mat4::IDENTITY,
        cursor,
        bounds(),
        RADIUS_PX,
    );
    let before = wires_materialised();
    let views_before = record_views();
    let _ = click_hits_all(
        centre(),
        &candidates,
        Mat4::IDENTITY,
        cursor,
        bounds(),
        false,
        RADIUS_PX,
        None,
    );
    let built = wires_materialised() - before;
    let read = record_views() - views_before;
    // A wire several segments name is read once for each of them, so a pick reads
    // more than one view of an INSERT it reaches; it never reads the whole set.
    assert_eq!(built, 0, "a pick builds no copy: built {built}");
    assert!(
        (1..placements.len() / 10).contains(&read),
        "a pick reads only the INSERTs it reaches, read {read}"
    );

    let far = probe([1.0e5, 1.0e5]);
    let far_candidates = scene.interaction_candidates_near(
        wires.clone(),
        far,
        Mat4::IDENTITY,
        far,
        bounds(),
        RADIUS_PX,
    );
    let before = record_views();
    let _ = click_hits_all(
        centre(),
        &far_candidates,
        Mat4::IDENTITY,
        far,
        bounds(),
        false,
        RADIUS_PX,
        None,
    );
    assert_eq!(record_views() - before, 0, "an empty spot reads no INSERT");

    let before = record_views();
    let _ = click_hits_all(
        centre(),
        &candidates,
        Mat4::IDENTITY,
        cursor,
        bounds(),
        false,
        RADIUS_PX,
        None,
    );
    assert_eq!(
        record_views() - before,
        read,
        "the same pick reads the same INSERTs again: no lasting cache"
    );
}

/// A set with a nested INSERT is recorded, but at the nested INSERTs' probes the overlay
/// reads no record-backed wire, so they are picked from flat copies. This checks that
/// those picks match the flat copies.
/// A scene of 8 OUTER INSERTs, each holding one nested SLAB, and 4100 plain SLAB INSERTs,
/// with its resident wires and interaction index. Returns the OUTER placements too.
fn nested_resident_scene() -> (Scene, Vec<Placement>, ResidentWires) {
    let mut scene = Scene::new();
    add_slab_block(&mut scene, "SLAB");
    let outer = {
        let mut block = codec::tables::BlockRecord::new("OUTER");
        block.handle = scene.document.allocate_handle();
        let handle = block.handle;
        scene.document.block_records.add(block).unwrap();
        handle
    };
    let mut nested = insert_at("SLAB", ([0.0, 0.0], 0.0, [1.0, 1.0, 1.0]));
    nested.common_mut().owner_handle = outer;
    scene.document.add_entity(nested).unwrap();

    let outer_places = grid_placements(8);
    let mut entities: Vec<EntityType> = outer_places
        .iter()
        .map(|&placement| insert_at("OUTER", placement))
        .collect();
    entities.extend(grid_placements(4_100).into_iter().map(|placement| {
        insert_at(
            "SLAB",
            (
                [placement.0[0] + 400.0, placement.0[1]],
                placement.1,
                placement.2,
            ),
        )
    }));
    scene.add_entities(entities);
    let wires = reindex(&mut scene);
    assert!(scene.interaction_index_worthwhile(&wires));
    (scene, outer_places, wires)
}

#[test]
fn nested_inserts_pick_like_the_flat_copies() {
    let (scene, outer_places, wires) = nested_resident_scene();
    for placement in outer_places.iter() {
        let cursor = probe(apex_of(*placement));
        assert_picks_match_flat(&scene, &wires, Mat4::IDENTITY, cursor);
    }
}

/// The bounds of a set's flat copies, folded the way the extents walk folds them.
fn flat_extents(wires: &[WireModel]) -> Option<(DVec3, DVec3)> {
    let mut bounds = None;
    for wire in wires {
        crate::scene::camera_ops::fold_sane_bounds(
            &mut bounds,
            crate::scene::camera_ops::rendered_wire_bounds(std::slice::from_ref(wire), 0.0),
        );
    }
    bounds
}

fn extents_bits(extents: Option<(DVec3, DVec3)>) -> Option<([u64; 3], [u64; 3])> {
    extents.map(|(min, max)| {
        (
            min.to_array().map(f64::to_bits),
            max.to_array().map(f64::to_bits),
        )
    })
}

/// ZOOM EXTENTS and the other extents readers take a repeated set's box from its records,
/// in f64, at survey coordinates. The box equals the one the flat copies give to the bit,
/// and no copy is materialised. Rotated, scaled and mirrored INSERTs are in the grid; a
/// nested INSERT is in its own scene.
#[test]
fn extents_through_records_match_the_flat_copies_at_survey_coordinates() {
    let placements = grid_placements(4_200);
    let (mut scene, _) = resident_scene(&placements);
    let wires = scene.hit_test_wires();
    assert!(wires.records().is_some());

    let before = wires_materialised();
    let extents = scene.model_space_extents();
    assert_eq!(
        wires_materialised(),
        before,
        "extents read records and make no copy"
    );
    assert_eq!(
        extents_bits(extents),
        extents_bits(flat_extents(full_copies(&wires).ordinary()))
    );

    // The same box is what the flat copies give after the drawing moves: a MOVE of one
    // INSERT to the far side of the grid widens it, and the records still agree.
    let far = placements[0];
    let handle = insert_handle_at(&scene, far.0);
    scene.transform_entities(
        &[handle],
        &crate::command::EntityTransform::Translate(DVec3::new(900.0, 900.0, 0.0)),
    );
    let wires = reindex(&mut scene);
    assert!(wires.records().is_some());
    let before = wires_materialised();
    let moved = scene.model_space_extents();
    assert_eq!(wires_materialised(), before);
    assert_eq!(
        extents_bits(moved),
        extents_bits(flat_extents(full_copies(&wires).ordinary()))
    );
    assert_ne!(
        extents_bits(moved),
        extents_bits(extents),
        "the moved INSERT widens the box"
    );

    let (scene, _, wires) = nested_resident_scene();
    assert!(wires.records().is_some());
    let before = wires_materialised();
    let nested = scene.model_space_extents();
    assert_eq!(wires_materialised(), before);
    assert_eq!(
        extents_bits(nested),
        extents_bits(flat_extents(full_copies(&wires).ordinary()))
    );
}

/// Two snaps of the same cursor agree in kind, world point, screen point and tangent
/// object, bit for bit.
fn assert_same_snap(overlay: Option<&SnapResult>, flat: Option<&SnapResult>) {
    match (overlay, flat) {
        (None, None) => {}
        (Some(a), Some(b)) => {
            assert_eq!(a.snap_type, b.snap_type, "the snap kind differs");
            assert_eq!(
                a.world.to_array().map(f64::to_bits),
                b.world.to_array().map(f64::to_bits),
                "the snap point differs"
            );
            assert_eq!(a.screen.x.to_bits(), b.screen.x.to_bits());
            assert_eq!(a.screen.y.to_bits(), b.screen.y.to_bits());
            assert_eq!(
                format!("{:?}", a.tangent_obj),
                format!("{:?}", b.tangent_obj)
            );
        }
        (a, b) => panic!(
            "one snap found {:?}, the other {:?}",
            a.map(|s| s.snap_type),
            b.map(|s| s.snap_type)
        ),
    }
}

/// Snaps through records give the flat copies' snap kind, point and ranking, at a key
/// vertex and at an edge midpoint of rotated, mirrored and scaled INSERTs. The overlay
/// materialises only the INSERTs the snap reaches.
#[test]
fn snaps_through_records_match_the_flat_copies() {
    let placements = grid_placements(4_200);
    let (scene, wires) = resident_scene(&placements);
    let mut snapper = Snapper::default();
    snapper.enable_all();
    let axes = (DVec3::X, DVec3::Y, DVec3::Z);
    for placement in placements.iter().step_by(151) {
        for local in [[0.5, 0.4], [0.25, 0.0]] {
            let cursor = probe(point_of(*placement, local));
            let candidates = scene.interaction_candidates_near(
                wires.clone(),
                cursor,
                Mat4::IDENTITY,
                cursor,
                bounds(),
                RADIUS_PX,
            );

            let flat = InteractionCandidates::all(full_copies(&wires));
            let snap = |source: &InteractionCandidates| {
                snapper.snap(
                    cursor,
                    centre(),
                    source,
                    Mat4::IDENTITY,
                    cursor,
                    bounds(),
                    DVec3::ZERO,
                    axes,
                    None,
                )
            };
            // The broad phase's f32 aabbs cannot place INSERTs 3 units apart at 1e7, so a
            // few neighbours fall in the query box; the picks still equal the flat copies.
            let before = wires_materialised();
            let views_before = record_views();
            let overlay_snap = snap(&candidates);
            let built = wires_materialised() - before;
            let read = record_views() - views_before;
            assert_eq!(built, 0, "a snap builds no copy here: built {built}");
            assert!(
                (1..placements.len() / 10).contains(&read),
                "a snap reads only the INSERTs it reaches, read {read}"
            );
            assert!(overlay_snap.is_some(), "a snap is found at {local:?}");
            assert_same_snap(overlay_snap.as_ref(), snap(&flat).as_ref());

            let ranked = |source: &InteractionCandidates| {
                snapper.snap_candidates(
                    cursor,
                    centre(),
                    source,
                    Mat4::IDENTITY,
                    cursor,
                    bounds(),
                    DVec3::ZERO,
                    axes,
                    None,
                )
            };
            let (overlay_ranked, flat_ranked) = (ranked(&candidates), ranked(&flat));
            assert_eq!(
                overlay_ranked.len(),
                flat_ranked.len(),
                "the ranked snaps differ in number"
            );
            for (overlay, flat) in overlay_ranked.iter().zip(&flat_ranked) {
                assert_same_snap(Some(overlay), Some(flat));
            }
            assert_read_wires_are_flat_copies(&candidates, &wires);
        }
    }
}

/// The selection highlight's block members come through the records of their set. They
/// have the flat copies' handles, groups and translations bit for bit, and the highlight
/// makes no per-INSERT copy: it reads the prototypes.
#[test]
fn highlight_block_members_through_records_match_the_flat_copies() {
    let placements = grid_placements(4_200);
    let (_scene, wires) = resident_scene(&placements);
    let records = wires.records_arc().cloned().expect("the set carries records");
    let selected: Vec<u64> = wires
        .iter()
        .filter(|view| view.metadata().render_instance.is_some())
        .step_by(1_400)
        .filter_map(|view| fast_parse_u64(view.source_name()))
        .collect();
    // The copies of the selected INSERTs: the flat reference the highlight is compared with.
    let copies: Vec<WireModel> = wires
        .iter()
        .filter(|view| {
            view.metadata().render_instance.is_some()
                && fast_parse_u64(view.source_name()).is_some_and(|handle| selected.contains(&handle))
        })
        .map(|view| view.wire().into_owned())
        .collect();
    let refs: Vec<&WireModel> = copies.iter().collect();
    assert!(!refs.is_empty(), "the highlight has INSERTs to draw");

    let before = wires_materialised();
    let flat = block_member_groups(&BlockItem::from_copies(&refs, None), None);
    let through = block_member_groups(&BlockItem::from_copies(&refs, Some(&*records)), None);
    assert_eq!(
        wires_materialised(),
        before,
        "the highlight reads prototypes and makes no copies"
    );

    assert_eq!(
        flat.len(),
        through.len(),
        "the highlight draws the same groups"
    );
    let mut record_members = 0;
    for ((flat_edge, flat_group), (edge, group)) in flat.iter().zip(&through) {
        assert_eq!(flat_edge, edge);
        assert_eq!(flat_group.len(), group.len());
        for (copy, member) in flat_group.iter().zip(group) {
            assert_eq!(copy.handle, member.handle);
            assert_eq!(
                copy.translation.map(f64::to_bits),
                member.translation.map(f64::to_bits),
                "the placement of the highlighted INSERT differs"
            );
            assert_eq!(copy.wire.points.len(), member.wire.points.len());
            assert!(copy.record.is_none());
            assert!(
                member.record.is_some(),
                "a highlighted INSERT is drawn from its record"
            );
            record_members += 1;
        }
    }
    assert_eq!(record_members, refs.len());
}

/// The highlight gathers a block member as its record member and every other wire as its flat
/// wire, through the set's logical slots. A poisoned set (its members exist only as records)
/// gathers the same members and the same wires as the plain set (PF1-015 b4.3).
#[test]
fn a_poisoned_set_gathers_the_highlight_like_the_plain_set() {
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let plain_set = plain.hit_test_wires();
    let poisoned_set = poisoned.hit_test_wires();
    let slots: Vec<u32> = (0..plain_set.len() as u32).step_by(3).collect();

    let mut plain_wires = Vec::new();
    let mut plain_members = Vec::new();
    crate::scene::pipeline::Pipeline::gather_highlight(
        &plain_set,
        &slots,
        &mut plain_wires,
        &mut plain_members,
    );
    let mut poisoned_wires = Vec::new();
    let mut poisoned_members = Vec::new();
    crate::scene::pipeline::Pipeline::gather_highlight(
        &poisoned_set,
        &slots,
        &mut poisoned_wires,
        &mut poisoned_members,
    );

    assert!(!plain_members.is_empty(), "the slots reach INSERT members");
    assert!(!plain_wires.is_empty(), "the slots reach flat wires too");
    assert_eq!(poisoned_members.len(), plain_members.len());
    for (read, expected) in poisoned_members.iter().zip(&plain_members) {
        let (
            crate::scene::pipeline::wire_gpu::BlockItem::Member { record, member },
            crate::scene::pipeline::wire_gpu::BlockItem::Member {
                record: plain_record,
                member: plain_member,
            },
        ) = (read, expected)
        else {
            panic!("a gathered INSERT member is a record member");
        };
        assert_eq!(record.handle, plain_record.handle);
        assert_eq!(member, plain_member);
    }
    assert_eq!(poisoned_wires.len(), plain_wires.len());
    for (read, expected) in poisoned_wires.iter().zip(&plain_wires) {
        assert_eq!(read.name, expected.name);
        assert!(
            read.points.iter().all(|point| point.iter().all(|value| value.is_finite())),
            "a flat wire is read from its own storage"
        );
        assert!(same_wire(read, expected));
    }
}

/// The block items of a poisoned set are the plain set's, member for member: the block text
/// reads each INSERT member through its record (PF1-015 b4.3).
#[test]
fn a_poisoned_set_lists_the_same_block_items_as_the_plain_set() {
    use crate::scene::pipeline::wire_gpu::{block_items_of, BlockItem};
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let plain_set = plain.hit_test_wires();
    let poisoned_set = poisoned.hit_test_wires();
    let plain_items = block_items_of(&plain_set);
    let poisoned_items = block_items_of(&poisoned_set);
    assert!(plain_items.len() >= placements.len(), "every INSERT's members are listed");
    assert_eq!(poisoned_items.len(), plain_items.len());
    for (read, expected) in poisoned_items.iter().zip(&plain_items) {
        let (
            BlockItem::Member { record, member },
            BlockItem::Member {
                record: plain_record,
                member: plain_member,
            },
        ) = (read, expected)
        else {
            panic!("a block member is a record member in both sets");
        };
        assert_eq!(record.handle, plain_record.handle);
        assert_eq!(member, plain_member);
    }
}

/// Clears the low residual of every break vertex (a NaN point). Such a vertex has no position, so
/// its residual is not geometry; the two scenes' copies may keep different residual bits there.
pub(crate) fn clear_break_lows(points: &[[f32; 3]], lows: &mut [[f32; 3]]) {
    for (point, low) in points.iter().zip(lows.iter_mut()) {
        for axis in 0..3 {
            if point[axis].is_nan() {
                low[axis] = 0.0;
            }
        }
    }
}

/// The wires `set` reads, in logical order, as copies comparable across scenes: a copy's
/// render-instance source id is a per-scene number, and a break vertex's residual is not
/// geometry, so both are set aside (PF1-015 b4.6).
fn read_wires(set: &ResidentWires) -> Vec<WireModel> {
    let mut read = Vec::new();
    set.for_each_wire(|wire| {
        let mut copy = wire.clone();
        clear_break_lows(&copy.points, &mut copy.points_low);
        clear_break_lows(&copy.fill_tris, &mut copy.fill_tris_low);
        clear_break_lows(&copy.pick_tris, &mut copy.pick_tris_low);
        if let Some(instance) = copy.render_instance.as_mut() {
            instance.source_id = 0;
        }
        read.push(copy);
    });
    read
}

/// A poisoned set rebuilt past a dropped wire reads like a plain set rebuilt the same way, and
/// like a scene that never had that wire: the dropped wire is one no INSERT run covers, and the
/// runs move to their new logical starts (PF1-015 b4.last).
#[test]
fn a_poisoned_set_rebuilt_past_a_dropped_wire_reads_like_the_plain_set() {
    use codec::entities::Line;
    let placements = grid_placements(8);
    let build = |poisoned: bool, with_line: bool| {
        let mut scene = Scene::new();
        scene.keep_record_copies.set(!poisoned);
        add_slab_block(&mut scene, "SLAB");
        let mut entities = Vec::new();
        if with_line {
            // First in the set, so every INSERT run starts after the dropped wire.
            entities.push(EntityType::Line(Line::from_points(
                Vector3::new(-1.0, 0.8, 0.0),
                Vector3::new(1.0, 0.8, 0.0),
            )));
        }
        entities.extend(placements.iter().map(|&placement| insert_at("SLAB", placement)));
        let handles = scene.add_entities(entities);
        (scene, handles)
    };
    let (poisoned, handles) = build(true, true);
    let name = handles[0].value().to_string();
    let (plain, _) = build(false, true);
    let (bare, _) = build(false, false);
    // The handles differ between the scenes, so the copies' names are set aside.
    let named_aside = |mut wires: Vec<WireModel>| {
        for wire in &mut wires {
            wire.name.clear();
        }
        wires
    };
    let rebuilt = |scene: &Scene| {
        scene
            .hit_test_wires()
            .rebuilt(|view| view.source_name() == name, Vec::new())
    };
    let poisoned_read = named_aside(read_wires(&rebuilt(&poisoned)));
    let plain_read = named_aside(read_wires(&rebuilt(&plain)));
    let expected = named_aside(read_wires(&bare.hit_test_wires()));
    assert_eq!(plain_read.len(), expected.len(), "the dropped line leaves the INSERTs' copies");
    assert_eq!(poisoned_read.len(), plain_read.len());
    for (at, (read, plain)) in poisoned_read.iter().zip(&plain_read).enumerate() {
        assert!(same_wire(read, plain), "wire {at} is read differently from the plain set");
    }
    for (at, (read, bare)) in plain_read.iter().zip(&expected).enumerate() {
        assert!(same_wire(read, bare), "wire {at} is not the copy of a scene without the line");
    }
}

/// The paper projection reads a poisoned set wire for wire as the plain set: each copy a record
/// covers is built from its record, and no flat member slot is read (PF1-015 b4.6). The render
/// instance's source id is a per-scene number, so it is set aside.
#[test]
fn a_poisoned_set_projects_the_plain_set_wire_for_wire() {
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let plain_read = read_wires(&plain.hit_test_wires());
    let poisoned_read = read_wires(&poisoned.hit_test_wires());
    assert!(plain_read.len() >= placements.len(), "every INSERT's copies are read");
    assert_eq!(poisoned_read.len(), plain_read.len());
    for (at, (read, expected)) in poisoned_read.iter().zip(&plain_read).enumerate() {
        assert!(same_wire(read, expected), "wire {at} is read differently from the plain set");
    }
}

/// The interaction index's size gate and work estimate of a poisoned set are the plain set's: a
/// copy counts what its prototype does (PF1-015 b4.last).
#[test]
fn a_poisoned_set_is_as_worth_indexing_as_the_plain_set() {
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let plain_set = plain.hit_test_wires();
    let poisoned_set = poisoned.hit_test_wires();
    assert_eq!(poisoned_set.len(), plain_set.len());
    assert_eq!(
        InteractionIndex::estimated_work(&poisoned_set),
        InteractionIndex::estimated_work(&plain_set),
    );
    assert!(InteractionIndex::estimated_work(&plain_set) > 0, "the INSERTs carry work");
}

/// The boundary sources of a poisoned set are the plain set's: an INSERT's edges come from its
/// copies, read through their records, and no flat member slot is read (PF1-015 b4.7).
#[test]
fn a_poisoned_set_gives_the_plain_boundary_sources() {
    use crate::command::WorkingPlane;
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let plain_sources = plain
        .boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6)
        .expect("no chord limit");
    let poisoned_sources = poisoned
        .boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6)
        .expect("no chord limit");
    assert!(!plain_sources.is_empty(), "the INSERTs' edges are boundary candidates");
    assert_eq!(poisoned_sources.len(), plain_sources.len());
    for (handle, expected) in &plain_sources {
        let read = poisoned_sources.get(handle).expect("the same boundary sources");
        assert_eq!(format!("{:?}", read.segments), format!("{:?}", expected.segments));
    }
}

/// The arena's partition, split and handle index of a poisoned set are the plain set's: a block
/// member is read through its record, and every other wire as itself (PF1-015 b4.4).
#[test]
fn a_poisoned_set_partitions_splits_and_indexes_like_the_plain_set() {
    use crate::scene::pipeline::wire_arena::{build_handle_index, partition_wires, split_wires};
    let placements = grid_placements(64);
    let (_plain, plain_wires) = resident_scene(&placements);
    let (_poisoned, poisoned_wires) = resident_scene_with(&placements, true);
    let depths = rustc_hash::FxHashMap::default();

    let plain_part = partition_wires(&plain_wires, &depths);
    let poisoned_part = partition_wires(&poisoned_wires, &depths);
    assert_eq!(poisoned_part.instanced.len(), plain_part.instanced.len());
    assert!(!plain_part.instanced.is_empty(), "the INSERTs are block members");
    for (read, expected) in poisoned_part.instanced.iter().zip(&plain_part.instanced) {
        let (
            BlockItem::Member { record, member },
            BlockItem::Member {
                record: plain_record,
                member: plain_member,
            },
        ) = (read, expected)
        else {
            panic!("a block member is a record member in both sets");
        };
        assert_eq!(record.handle, plain_record.handle);
        assert_eq!(member, plain_member);
    }
    assert_eq!(poisoned_part.regular.len(), plain_part.regular.len());
    assert_eq!(poisoned_part.mesh.len(), plain_part.mesh.len());
    assert_eq!(poisoned_part.contributors, plain_part.contributors);
    assert_eq!(
        poisoned_part.circle_instances.len(),
        plain_part.circle_instances.len()
    );

    let (plain_regular, plain_mesh) = split_wires(&plain_wires);
    let (poisoned_regular, poisoned_mesh) = split_wires(&poisoned_wires);
    assert_eq!(poisoned_regular.len(), plain_regular.len());
    assert_eq!(poisoned_mesh.len(), plain_mesh.len());
    for (read, expected) in poisoned_regular.iter().zip(&plain_regular) {
        assert!(same_wire(read, expected), "a regular wire is read from its own storage");
    }

    let plain_index = build_handle_index(&plain_wires);
    let poisoned_index = build_handle_index(&poisoned_wires);
    assert_eq!(*poisoned_index, *plain_index, "the handle index names the same slots");
}

/// The drawing extents of a poisoned set are the plain set's, to the bit: each INSERT member is
/// folded from its record (PF1-015 b4.5).
#[test]
fn a_poisoned_set_has_the_plain_set_extents() {
    let placements = grid_placements(64);
    let (plain, _) = resident_scene(&placements);
    let (poisoned, _) = resident_scene_with(&placements, true);
    let expected = extents_bits(plain.model_space_extents());
    assert!(expected.is_some(), "the INSERTs have extents");
    assert_eq!(extents_bits(poisoned.model_space_extents()), expected);
}

/// The extents fit of a poisoned set frames the camera as the plain set's: the block's copies
/// are read through their records (PF1-015 b4.10).
#[test]
fn a_poisoned_set_fits_the_camera_like_the_plain_set() {
    let placements = grid_placements(64);
    let (mut plain, _) = resident_scene(&placements);
    let (mut poisoned, _) = resident_scene_with(&placements, true);
    let before = plain.camera.borrow().target;
    plain.fit_paper_space_extents();
    poisoned.fit_paper_space_extents();
    let fitted = plain.camera.borrow().clone();
    let read = poisoned.camera.borrow().clone();
    assert!(fitted.target != before, "the fit moves the camera to the INSERTs");
    let target = |c: &crate::scene::view::camera::Camera| c.target.to_array().map(f64::to_bits);
    let rotation = |c: &crate::scene::view::camera::Camera| c.rotation.to_array().map(f32::to_bits);
    assert_eq!(target(&read), target(&fitted));
    assert_eq!(read.distance.to_bits(), fitted.distance.to_bits());
    assert_eq!(rotation(&read), rotation(&fitted));
}

/// Rebuilds the interaction index over the scene's current resident set and returns it.
fn reindex(scene: &mut Scene) -> ResidentWires {
    let wires = scene.hit_test_wires();
    let index = Arc::new(InteractionIndex::build_set(&wires));
    scene.cache_interaction_index(scene.geometry_epoch, Arc::clone(wires.ordinary_arc()), index);
    wires
}

/// The handle of the INSERT whose insertion point is SURVEY plus `offset`.
fn insert_handle_at(scene: &Scene, offset: [f64; 2]) -> Handle {
    let x = SURVEY[0] + offset[0];
    let y = SURVEY[1] + offset[1];
    scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert)
                if insert.insert_point.x == x && insert.insert_point.y == y =>
            {
                Some(insert.common.handle)
            }
            _ => None,
        })
        .expect("the INSERT is in the drawing")
}

/// The handle of the wire a pick at `cursor` returns, through the real owners.
fn pick_handle_at(scene: &Scene, wires: &ResidentWires, cursor: DVec3) -> Option<u64> {
    let candidates = scene.interaction_candidates_near(
        wires.clone(),
        cursor,
        Mat4::IDENTITY,
        cursor,
        bounds(),
        RADIUS_PX,
    );
    click_hit(
        centre(),
        &candidates,
        Mat4::IDENTITY,
        cursor,
        bounds(),
        false,
        RADIUS_PX,
        &Default::default(),
        None,
    )
    .and_then(fast_parse_u64)
}

/// A MOVE of one INSERT in a repeated set goes through the scene's move owner
/// (`transform_entities`, which the MOVE command applies). The set is patched and its
/// records registered again: the moved INSERT picks at its new place, the old place is
/// empty, and its record carries the new translation, never the old one.
#[test]
fn a_moved_insert_reads_its_new_place_through_its_records() {
    let placements = grid_placements(4_200);
    let (mut scene, wires_before) = resident_scene(&placements);
    let k = 2_107;
    let placement = placements[k];
    let handle = insert_handle_at(&scene, placement.0);
    let old_translation = wires_before
        .iter()
        .find(|view| {
            fast_parse_u64(view.source_name()) == Some(handle.value())
                && view.metadata().render_instance.is_some()
        })
        .and_then(|view| view.wire().render_instance)
        .expect("the INSERT has a copy")
        .translation;

    let delta = [5.0, -7.0];
    scene.transform_entities(
        &[handle],
        &crate::command::EntityTransform::Translate(DVec3::new(delta[0], delta[1], 0.0)),
    );
    let moved = (
        [placement.0[0] + delta[0], placement.0[1] + delta[1]],
        placement.1,
        placement.2,
    );
    let wires = reindex(&mut scene);

    // (a) picks through the records match the flat copies at the new place; the old
    // place is empty.
    let new_cursor = probe(apex_of(moved));
    assert_picks_match_flat(&scene, &wires, Mat4::IDENTITY, new_cursor);
    assert_eq!(
        pick_handle_at(&scene, &wires, new_cursor),
        Some(handle.value()),
        "the moved INSERT picks at its new place"
    );
    assert_eq!(
        pick_handle_at(&scene, &wires, probe(apex_of(placement))),
        None,
        "the old place is empty"
    );

    // (b) the moved INSERT's record gives the new translation, and it is the flat copy's.
    let records = wires.records_arc().cloned().expect("the patched set carries records");
    let copies = block_copies(&wires);
    let refs: Vec<&WireModel> = copies
        .iter()
        .filter(|wire| fast_parse_u64(&wire.name) == Some(handle.value()))
        .collect();
    assert_eq!(refs.len(), 1, "the INSERT has one copy");
    let flat_translation = refs[0].render_instance.expect("a block copy").translation;
    let members = block_member_groups(&BlockItem::from_copies(&refs, Some(&*records)), None);
    let member = members
        .iter()
        .flat_map(|(_, group)| group.iter())
        .find(|member| member.handle == Some(handle.value()))
        .expect("the moved INSERT is drawn");
    assert!(
        member.record.is_some(),
        "the moved INSERT is drawn from its re-registered record"
    );
    assert_eq!(
        member.translation.map(f64::to_bits),
        flat_translation.map(f64::to_bits),
        "the record carries the moved INSERT's new translation"
    );
    assert_ne!(
        flat_translation.map(f64::to_bits),
        old_translation.map(f64::to_bits),
        "the INSERT did move"
    );
    // The patched set keeps its runs bound to their layout, and reads the copy path's members.
    assert_runs_follow_the_layout(&scene, &wires);
    assert_block_members_follow_the_copies(&scene, &wires);
}

/// An ERASE of one INSERT in a repeated set goes through the scene's erase owner
/// (`erase_entities`). Its place is empty, no copy or member of it remains, and the
/// records of the INSERTs left behind still read their own placements.
#[test]
fn an_erased_insert_leaves_no_record_behind() {
    let placements = grid_placements(4_200);
    let (mut scene, _) = resident_scene(&placements);
    let k = 2_107;
    let handle = insert_handle_at(&scene, placements[k].0);

    scene.erase_entities(&[handle]);
    let wires = reindex(&mut scene);

    assert_eq!(
        pick_handle_at(&scene, &wires, probe(apex_of(placements[k]))),
        None,
        "the erased INSERT no longer picks"
    );
    for neighbour in [k - 1, k + 1] {
        assert_picks_match_flat(
            &scene,
            &wires,
            Mat4::IDENTITY,
            probe(apex_of(placements[neighbour])),
        );
    }

    let records = wires.records_arc().cloned().expect("the set still carries records");
    let copies = block_copies(&wires);
    let refs: Vec<&WireModel> = copies.iter().collect();
    assert!(
        refs.iter()
            .all(|wire| fast_parse_u64(&wire.name) != Some(handle.value())),
        "no copy of the erased INSERT remains"
    );
    let members = block_member_groups(&BlockItem::from_copies(&refs, Some(&*records)), None);
    let mut record_members = 0;
    for member in members.iter().flat_map(|(_, group)| group.iter()) {
        assert_ne!(
            member.handle,
            Some(handle.value()),
            "no member of the erased INSERT"
        );
        let flat = refs
            .iter()
            .find(|wire| fast_parse_u64(&wire.name) == member.handle)
            .expect("each member has its flat copy")
            .render_instance
            .expect("a block copy");
        assert_eq!(
            member.translation.map(f64::to_bits),
            flat.translation.map(f64::to_bits),
            "a surviving record reads its own placement"
        );
        if member.record.is_some() {
            record_members += 1;
        }
    }
    assert_eq!(
        record_members,
        refs.len(),
        "every survivor is drawn from its record"
    );
    // The erased INSERT's run is gone from the layout and from the bound runs.
    assert_runs_follow_the_layout(&scene, &wires);
    assert_block_members_follow_the_copies(&scene, &wires);
}

/// A block of an outline and a TEXT entity, placed at every `placements` entry.
fn text_block_scene(placements: &[Placement]) -> Scene {
    let mut scene = Scene::new();
    let block = add_slab_block(&mut scene, "TAGGED");
    let mut text = EntityType::Text(
        codec::entities::Text::with_value("TAG-07", codec::types::Vector3::new(0.3, 0.9, 0.0))
            .with_height(0.25),
    );
    text.common_mut().owner_handle = block;
    scene
        .document
        .add_entity(text)
        .expect("the text joins the block");
    let inserts = placements
        .iter()
        .map(|&placement| insert_at("TAGGED", placement))
        .collect();
    scene.add_entities(inserts);
    scene
}

/// Text inside a repeated INSERT (PF1-015 A3): the record's bounds of each text copy, and the
/// model extents, are the bounds of the flat copies to the bit, at survey coordinates.
#[test]
fn text_inside_repeated_inserts_has_the_flat_copy_bounds() {
    let placements = grid_placements(64);
    let scene = text_block_scene(&placements);
    let wires = scene.hit_test_wires();
    let records = wires.records().expect("the repeated block is covered by records");

    let mut text_copies = 0;
    for copy in wires.ordinary().iter().filter(|wire| !wire.text_verts.is_empty()) {
        let (record, index) = records
            .record_of(copy)
            .expect("each text copy is covered by its record");
        assert_eq!(
            extents_bits(record.wire_bounds(index, 0.0)),
            extents_bits(flat_extents(std::slice::from_ref(copy))),
            "a text copy's record bounds are its flat copy's bounds"
        );
        text_copies += 1;
    }
    assert_eq!(text_copies, placements.len(), "one text copy per INSERT");

    let before = wires_materialised();
    let extents = scene.model_space_extents();
    assert_eq!(wires_materialised(), before, "extents make no copy");
    assert_eq!(
        extents_bits(extents),
        extents_bits(flat_extents(full_copies(&wires).ordinary()))
    );
}

/// A window select over every INSERT of 10,000 reads each INSERT through its record and
/// builds no copy of one (PF1-015 F3a): the window selects what the flat copies select, in
/// the same order, and no copy is alive during the select.
#[test]
fn a_window_select_over_every_insert_builds_no_copy() {
    let placements = grid_placements(10_000);
    let (scene, wires) = resident_scene(&placements);
    // A view of 250 model units to the half-screen, centred over the whole grid.
    let eye = DVec3::new(SURVEY[0] + 105.0, SURVEY[1] + 213.0, SURVEY[2]);
    let view = Mat4::from_scale(glam::Vec3::splat(1.0 / 250.0));
    let window = [
        SURVEY[0] - 10.0,
        SURVEY[1] - 10.0,
        SURVEY[0] + 220.0,
        SURVEY[1] + 440.0,
    ];
    let candidates = scene.interaction_candidates_in_aabb(
        wires.clone(),
        window,
        [0.0, 0.0, BOUNDS.0, BOUNDS.1],
        view,
        eye,
        bounds(),
    );
    let corner_a = Point::new(0.0, 0.0);
    let corner_b = Point::new(BOUNDS.0, BOUNDS.1);

    let before = wires_materialised();
    let views_before = record_views();
    reset_wires_live_peak();
    let selected = box_hit(corner_a, corner_b, false, &candidates, view, eye, bounds(), None);
    let peak = wires_live_peak();
    let built = wires_materialised() - before;
    let read = record_views() - views_before;

    let flat = InteractionCandidates::all(full_copies(&wires));
    let flat_selected = box_hit(corner_a, corner_b, false, &flat, view, eye, bounds(), None);
    assert_eq!(
        selected, flat_selected,
        "the window selects what the flat copies select, in order"
    );
    assert_eq!(
        selected.len(),
        placements.len(),
        "every INSERT lies inside the window"
    );
    assert!(
        read >= placements.len(),
        "every INSERT is read through its record: {read} reads"
    );
    assert_eq!(built, 0, "a window select builds no copy: built {built}");
    assert_eq!(peak, 0, "no copy is alive during the select: peak {peak}");
}

/// A block of 2,000 zigzag points, so a cursor over its centre reaches many of its segments.
pub(crate) fn add_dense_block(scene: &mut Scene, name: &str) -> Handle {
    let mut block = codec::tables::BlockRecord::new(name);
    block.handle = scene.document.allocate_handle();
    let handle = block.handle;
    scene.document.block_records.add(block).unwrap();
    let points = (0..2_000)
        .map(|k| {
            let t = f64::from(k);
            Vector2::new(t * 0.003, 0.5 * (t * 0.37).sin())
        })
        .collect();
    let mut outline = EntityType::LwPolyline(LwPolyline::from_points(points));
    outline.common_mut().owner_handle = handle;
    scene.document.add_entity(outline).unwrap();
    handle
}

/// The resident set of one INSERT of the dense block per placement, with its interaction index.
fn dense_scene(placements: &[Placement]) -> (Scene, ResidentWires) {
    let mut scene = Scene::new();
    add_dense_block(&mut scene, "DENSE");
    let inserts = placements
        .iter()
        .map(|&placement| insert_at("DENSE", placement))
        .collect();
    scene.add_entities(inserts);
    let wires = scene.hit_test_wires();
    let index = Arc::new(InteractionIndex::build_set(&wires));
    scene.cache_interaction_index(scene.geometry_epoch, Arc::clone(wires.ordinary_arc()), index);
    (scene, wires)
}

/// Timing of the hover path and a snap at survey-coordinate cursors over the dense centre of
/// 10,000 INSERTs of a 2,000-point block (PF1-015 F2.1). Both paths query one index with the
/// same box; the flat path reads the flat copies, the record path reads the records through
/// their reuse slot. Prints the averages per cursor. Run alone with `--test-threads=1`.
#[test]
#[ignore = "measurement: prints timings, run alone with --test-threads=1"]
fn dense_hover_and_snap_timings_through_records_against_flat_copies() {
    let placements = grid_placements(10_000);
    let (scene, wires) = dense_scene(&placements);
    assert!(wires.records().is_some(), "the resident set carries records");
    let index = InteractionIndex::build_set(&wires);
    let view = Mat4::IDENTITY;
    let mut snapper = Snapper::default();
    snapper.enable_all();
    let axes = (DVec3::X, DVec3::Y, DVec3::Z);
    // A world aperture of RADIUS_PX at this view: the bounds are 1000 px wide, so one unit is 500 px.
    let radius = f64::from(RADIUS_PX) / 500.0;
    let cursors: Vec<DVec3> = placements
        .iter()
        .step_by(500)
        .map(|&placement| probe(point_of(placement, [3.0, 0.0])))
        .collect();
    let query = |cursor: DVec3| {
        [
            cursor.x - radius,
            cursor.y - radius,
            cursor.x + radius,
            cursor.y + radius,
        ]
    };
    // Warm-up on the first cursor, not timed.
    let warm = cursors[0];
    let _ = index.query_xy(wires.clone(), query(warm));

    let mut time = [Duration::ZERO; 8];
    let mut copies = [0usize; 2];
    for &cursor in &cursors {
        let started = Instant::now();
        let flat = index.query_xy(full_copies(&wires), query(cursor));
        time[0] += started.elapsed();
        let started = Instant::now();
        let through = index.query_xy(wires.clone(), query(cursor));
        time[1] += started.elapsed();

        let started = Instant::now();
        let flat_handles = scene.interaction_candidate_handles(&flat);
        time[2] += started.elapsed();
        let before = wires_materialised();
        let started = Instant::now();
        let record_handles = scene.interaction_candidate_handles(&through);
        time[3] += started.elapsed();
        copies[0] += wires_materialised() - before;
        assert_eq!(record_handles, flat_handles, "hover handles at {cursor:?}");

        let started = Instant::now();
        let flat_hit = click_hit(
            centre(),
            &flat,
            view,
            cursor,
            bounds(),
            false,
            RADIUS_PX,
            &Default::default(),
            None,
        );
        time[4] += started.elapsed();
        let before = wires_materialised();
        let started = Instant::now();
        let record_hit = click_hit(
            centre(),
            &through,
            view,
            cursor,
            bounds(),
            false,
            RADIUS_PX,
            &Default::default(),
            None,
        );
        time[5] += started.elapsed();
        copies[1] += wires_materialised() - before;
        assert_eq!(record_hit, flat_hit, "the hover pick at {cursor:?}");

        let started = Instant::now();
        let flat_snap = snapper.snap(
            cursor,
            centre(),
            &flat,
            view,
            cursor,
            bounds(),
            DVec3::ZERO,
            axes,
            None,
        );
        time[6] += started.elapsed();
        let started = Instant::now();
        let record_snap = snapper.snap(
            cursor,
            centre(),
            &through,
            view,
            cursor,
            bounds(),
            DVec3::ZERO,
            axes,
            None,
        );
        time[7] += started.elapsed();
        assert_same_snap(record_snap.as_ref(), flat_snap.as_ref());
    }
    let per = |total: Duration| total.as_secs_f64() * 1e3 / cursors.len() as f64;
    eprintln!(
        "dense timings over {} cursors, {} INSERTs of a 2,000-point block (ms per cursor):",
        cursors.len(),
        placements.len()
    );
    eprintln!(
        "  candidates  flat {:.3}  records {:.3}",
        per(time[0]),
        per(time[1])
    );
    eprintln!(
        "  hover handles  flat {:.3}  records {:.3}  (records built {} copies)",
        per(time[2]),
        per(time[3]),
        copies[0]
    );
    eprintln!(
        "  pick  flat {:.3}  records {:.3}  (records built {} copies)",
        per(time[4]),
        per(time[5]),
        copies[1]
    );
    eprintln!(
        "  snap  flat {:.3}  records {:.3}",
        per(time[6]),
        per(time[7])
    );
}

/// Resident bytes of a 10,000-INSERT set of a 2,000-point block (PF1-015 F3b measurement): the
/// flat copies the resident set holds, against the one prototype the records share.
#[test]
#[ignore = "measurement: prints resident bytes, run alone with --test-threads=1"]
fn dense_resident_bytes_of_flat_copies() {
    let placements = grid_placements(10_000);
    let (_scene, wires) = dense_scene(&placements);
    let copies: usize = wires.ordinary().iter().map(wire_heap_bytes).sum();
    let prototype = wires.ordinary().first().map_or(0, wire_heap_bytes);
    eprintln!(
        "resident at {} INSERTs: {} flat wires, {} bytes ({:.1} MiB) in copies, \
         {} bytes per copy, one prototype {} bytes, {} records",
        placements.len(),
        wires.len(),
        copies,
        copies as f64 / f64::from(1_u32 << 20),
        copies / wires.len().max(1),
        prototype,
        placements.len(),
    );
}

/// A view built from an INSERT record member, with no flat copy, is the view of the flat copy it
/// stands for: every covered logical index, field for field and bit for bit (PF1-015 F3b b1).
#[test]
fn a_record_member_view_is_the_flat_copy_view_bit_for_bit() {
    let placements = grid_placements(64);
    let (_scene, wires) = resident_scene(&placements);
    let records = wires.records().expect("the repeated block is covered by records");
    let mut covered = 0;
    for index in 0..wires.len() {
        // The stored copy of this logical index (the set keeps its copies here).
        let Some(slot) = wires.physical(index) else {
            continue;
        };
        let flat = &wires.ordinary()[slot];
        let Some((record_index, _)) = records.record_index_of(flat) else {
            continue;
        };
        let (record, member) = records.record_of(flat).expect("a covered member has a record");
        covered += 1;
        let view = CandidateWire::from_record(index, record_index, record, member)
            .expect("a covered member");
        assert_eq!(view.index(), index);
        assert_eq!(view.source_name(), flat.name, "the name is the copy's");
        assert_eq!(view.aabb(), flat.aabb, "the aabb is the copy's");
        assert_view_matches_flat(&view, flat);
        assert!(
            same_wire(&view.materialise(), flat),
            "candidate wire {index} is not bit-identical to its flat copy"
        );
    }
    assert!(covered >= placements.len(), "every INSERT's members are covered: {covered}");
}

/// A repeated set whose INSERT members exist only as records (PF1-015 b4.2): the index, picks
/// and windows read it through the records, and they answer as the plain set does. The
/// poisoned flat slots are checked first, so the comparison cannot pass by reading them.
#[test]
fn a_poisoned_resident_set_picks_like_the_plain_set() {
    let placements = grid_placements(64);
    let (plain, plain_wires) = resident_scene(&placements);
    let (poisoned, poisoned_wires) = resident_scene_with(&placements, true);
    // The members of the poisoned set have no flat slot: each is read through its record alone.
    let dropped_slots = poisoned_wires.len() - poisoned_wires.ordinary().len();
    assert!(dropped_slots >= placements.len(), "every member has no flat slot");
    let mut picked = 0;
    for placement in placements.iter().step_by(7) {
        let cursor = probe(apex_of(*placement));
        let expected = pick_handle_at(&plain, &plain_wires, cursor);
        assert!(expected.is_some(), "the apex picks an INSERT");
        assert_eq!(pick_handle_at(&poisoned, &poisoned_wires, cursor), expected);
        picked += 1;
    }
    assert!(picked > 0);
}

/// Every logical index of a resident set reads as its flat copy, bit for bit: a render-instance
/// member through its record, every other wire as the flat wire it stands on. `iter` yields the
/// same views in the same order. Until members leave storage, each logical index is stored at
/// itself (PF1-015 F3b b4.1).
#[test]
fn every_logical_index_of_a_resident_set_reads_as_its_flat_copy() {
    let placements = grid_placements(64);
    let mut scene = Scene::new();
    // The flat copies this compares each index with are the set's own stored copies.
    scene.keep_record_copies.set(true);
    add_slab_block(&mut scene, "SLAB");
    let inserts = placements
        .iter()
        .map(|&placement| insert_at("SLAB", placement))
        .collect();
    scene.add_entities(inserts);
    let set = scene.hit_test_wires();
    let flat = set.ordinary();
    let records = set
        .records()
        .expect("the repeated block is covered by records");
    let mut members = 0;
    for index in 0..set.len() {
        let view = set.get(index).expect("every logical index reads");
        assert_eq!(view.index(), index);
        let slot = set.physical(index).expect("stored until the members are dropped");
        let copy = &flat[slot];
        assert_view_matches_flat(&view, copy);
        assert!(
            same_wire(&view.materialise(), copy),
            "logical index {index} is not bit-identical to its flat copy"
        );
        if records
            .run_at(index)
            .is_some_and(|run| run.members().contains(&index))
        {
            members += 1;
        }
    }
    assert!(set.get(set.len()).is_none(), "no index past the set");
    assert!(members >= placements.len(), "every INSERT's members are read: {members}");
    for run in records.runs() {
        assert_eq!(
            ResidentWires::members_of(run).len(),
            records.records[run.record].wire_count(),
            "a run's members are its record's wires"
        );
        assert_eq!(ResidentWires::extras_of(run).len(), run.count - run.members);
    }
    let mut viewed = 0;
    for (index, view) in set.iter().enumerate() {
        assert_eq!(view.index(), index, "iter reads in logical order");
        let read = set.get(index).expect("every logical index reads");
        assert_eq!(view.source_name(), read.source_name());
        assert_eq!(view.aabb().map(f32::to_bits), read.aabb().map(f32::to_bits));
        viewed += 1;
    }
    assert_eq!(viewed, set.len(), "iter yields every logical index");
}

/// The stored wires of `set` without its droppable INSERT members, and the holes that drop them:
/// the runs whose records draw without a copy (PF1-015 d1).
fn without_droppable_members(set: &ResidentWires) -> (Vec<WireModel>, Holes) {
    let records = set.records().expect("the set has records");
    let mut dropped = vec![false; set.len()];
    let mut runs = Vec::new();
    for run in records.runs() {
        if records.records[run.record].stores_flat() {
            continue;
        }
        for index in run.members() {
            dropped[index] = true;
        }
        runs.push((run.start, run.members));
    }
    let stored = (0..set.len())
        .filter(|&index| !dropped[index])
        .filter_map(|index| set.physical(index))
        .map(|slot| set.ordinary()[slot].clone())
        .collect();
    let holes = Holes::new(set.len(), &runs).expect("the runs are a span of the set");
    (stored, holes)
}

/// A set that drops the members of its droppable INSERT runs reads every logical index as the
/// full set does, bit for bit: a dropped member through its record, and each stored wire at its
/// slot (PF1-015 d1).
#[test]
fn a_set_without_its_droppable_members_reads_as_the_full_set() {
    let placements = grid_placements(64);
    let (scene, _) = resident_scene(&placements);
    let full = scene.hit_test_wires();
    let (stored, holes) = without_droppable_members(&full);
    let stored_count = stored.len();
    assert!(stored_count < full.len(), "some members are dropped");
    let records = Arc::clone(full.records_arc().expect("the repeated block has records"));
    let set = ResidentWires::with_holes(Arc::new(stored), Some(records), holes)
        .expect("the stored wires are the set's");
    assert_eq!(set.len(), full.len());
    let mut dropped = 0;
    for index in 0..full.len() {
        let read = set.get(index).expect("every logical index reads");
        assert_eq!(read.index(), index);
        let expected = full.get(index).expect("the full set reads it").materialise();
        assert!(
            same_wire(&read.materialise(), &expected),
            "logical index {index} is not bit-identical to the full set"
        );
        assert_view_matches_flat(&read, &expected);
        if set.physical(index).is_none() {
            dropped += 1;
        }
    }
    assert_eq!(dropped, full.len() - stored_count, "each dropped member has no slot");
    assert!(set.get(set.len()).is_none(), "no index past the set");
    assert_eq!(set.iter().count(), full.len(), "iter yields every logical index");
}

/// A set with dropped members, rebuilt past a dropped wire and with a tail, reads like the same
/// rebuild of the full set: its holes and runs move to their new logical starts (PF1-015 d1).
#[test]
fn a_set_with_dropped_members_rebuilt_reads_like_the_full_set() {
    use codec::entities::Line;
    let placements = grid_placements(8);
    let mut scene = Scene::new();
    add_slab_block(&mut scene, "SLAB");
    // First in the set, so every INSERT run starts after the dropped wire.
    let mut entities = vec![EntityType::Line(Line::from_points(
        Vector3::new(-1.0, 0.8, 0.0),
        Vector3::new(1.0, 0.8, 0.0),
    ))];
    entities.extend(placements.iter().map(|&placement| insert_at("SLAB", placement)));
    let handles = scene.add_entities(entities);
    let name = handles[0].value().to_string();
    let full = scene.hit_test_wires();
    let (stored, holes) = without_droppable_members(&full);
    let records = Arc::clone(full.records_arc().expect("the repeated block has records"));
    let set = ResidentWires::with_holes(Arc::new(stored), Some(records), holes)
        .expect("the stored wires are the set's");
    let tail = || {
        vec![WireModel::solid(
            "tail".to_string(),
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            [1.0, 0.0, 0.0, 1.0],
            false,
        )]
    };
    let rebuilt_full = full.rebuilt(|view| view.source_name() == name, tail());
    let rebuilt_set = set.rebuilt(|view| view.source_name() == name, tail());
    assert_eq!(rebuilt_set.len(), rebuilt_full.len());
    // The line leaves and the one-wire tail joins, so the set keeps its length.
    assert_eq!(rebuilt_full.len(), full.len(), "one wire leaves, one joins");
    for index in 0..rebuilt_full.len() {
        let read = rebuilt_set.get(index).expect("every logical index reads");
        let expected = rebuilt_full.get(index).expect("the rebuilt full set reads it").materialise();
        assert!(
            same_wire(&read.materialise(), &expected),
            "rebuilt index {index} is not bit-identical to the rebuilt full set"
        );
        assert_view_matches_flat(&read, &expected);
    }
}

/// Every INSERT of a repeated set is an Instance run of the layout: its record is the one of
/// its own handle, and its members are that record's wires at the start of its run. The
/// records are bound to those runs (PF1-015 F3b b1, b2).
#[test]
fn a_repeated_insert_is_an_instance_run_of_the_layout() {
    let placements = grid_placements(64);
    let (scene, wires) = resident_scene(&placements);
    let records = wires.records().expect("the repeated block is covered by records");
    let sets = scene.resident_wire_sets.borrow();
    let layout = sets
        .values()
        .filter_map(|set| set.layout.as_ref())
        .find(|layout| layout.ranges.len() >= placements.len())
        .expect("a full build keeps its layout");
    let mut instances = 0;
    for (handle, kind) in &layout.kinds {
        let super::RunKind::Instance { members } = *kind else {
            continue;
        };
        instances += 1;
        let record = records
            .records
            .iter()
            .find(|record| record.handle == *handle)
            .expect("the run's record is its INSERT's");
        assert_eq!(members, record.wire_count(), "the members are the record's wires");
        let (start, count) = layout.ranges[handle];
        assert!(members <= count, "the members lie inside the run");
        let bound = records.runs().iter().any(|run| {
            run.start == start
                && run.members == members
                && records.records[run.record].handle == *handle
        });
        assert!(bound, "the record is bound to its run");
    }
    assert_eq!(instances, placements.len(), "every INSERT is an Instance run");
    assert_eq!(records.runs().len(), placements.len(), "every INSERT run is bound");
}

/// The block members of `wires` that the partition reads through its records draw the copy
/// path's groups, in the same order and to the bit (PF1-015 F3b b2).
fn assert_block_members_follow_the_copies(scene: &Scene, wires: &ResidentWires) {
    assert!(wires.records().is_some(), "the set carries records");
    let depths = scene.draw_depth_map();
    let through = partition_wires(wires, &depths).instanced;
    // The copy path: every member as its own flat wire, with no records.
    let copy_set = full_copies(wires);
    let copies = partition_wires(&copy_set, &depths).instanced;
    assert!(
        through
            .iter()
            .any(|item| matches!(item, BlockItem::Member { .. })),
        "the INSERTs are read as record members"
    );
    let through_groups = block_member_groups(&through, None);
    let copy_groups = block_member_groups(&copies, None);
    assert_eq!(through_groups.len(), copy_groups.len(), "the same groups");
    let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
        points.iter().map(|p| p.map(f32::to_bits)).collect()
    };
    let geometry = |member: &BlockMember| match member.record {
        Some((record, index)) => record
            .wire_copy(index)
            .expect("the record's prototype wire"),
        None => member.wire.clone(),
    };
    for ((mesh_edge, members), (copy_mesh_edge, copy_members)) in
        through_groups.iter().zip(&copy_groups)
    {
        assert_eq!(mesh_edge, copy_mesh_edge, "the same mesh-edge flag");
        assert_eq!(members.len(), copy_members.len(), "the same members");
        for (member, copy) in members.iter().zip(copy_members) {
            assert_eq!(member.handle, copy.handle, "the same INSERT");
            assert_eq!(
                member.translation.map(f64::to_bits),
                copy.translation.map(f64::to_bits),
                "the same placement"
            );
            let (a, b) = (geometry(member), geometry(copy));
            assert_eq!(a.name, b.name, "the same name");
            assert_eq!(bits(&a.points), bits(&b.points), "the same points");
            assert_eq!(bits(&a.points_low), bits(&b.points_low), "the same low points");
            assert_eq!(bits(&a.fill_tris), bits(&b.fill_tris), "the same fill");
            assert_eq!(bits(&a.pick_tris), bits(&b.pick_tris), "the same pick triangles");
        }
    }
}

/// The bound runs of the set's records are exactly its layout's INSERT runs: in logical
/// order, each at its layout range, naming the record of its own INSERT, never overlapping
/// (PF1-015 F3b b3).
fn assert_runs_follow_the_layout(scene: &Scene, wires: &ResidentWires) {
    let records = wires.records().expect("the set carries records");
    let sets = scene.resident_wire_sets.borrow();
    let layout = sets
        .values()
        .find(|set| Arc::ptr_eq(&set.wires, wires.ordinary_arc()))
        .and_then(|set| set.layout.as_ref())
        .expect("the set keeps its layout");
    let mut expected: Vec<(usize, usize, Handle)> = layout
        .kinds
        .iter()
        .filter_map(|(handle, kind)| match *kind {
            super::RunKind::Instance { members } => layout
                .ranges
                .get(handle)
                .map(|&(start, _)| (start, members, *handle)),
            super::RunKind::Ordinary => None,
        })
        .collect();
    expected.sort_by_key(|entry| entry.0);
    let runs = records.runs();
    assert_eq!(runs.len(), expected.len(), "every INSERT run is bound");
    for (run, &(start, members, handle)) in runs.iter().zip(&expected) {
        assert_eq!(
            (run.start, run.members),
            (start, members),
            "the run sits at its layout range"
        );
        assert_eq!(
            records.records[run.record].handle, handle,
            "the run names its own INSERT's record"
        );
    }
    for pair in runs.windows(2) {
        assert!(
            pair[0].start + pair[0].members <= pair[1].start,
            "the runs do not overlap"
        );
    }
}

/// A repeated set is read in layout order: its INSERT runs are bound, and the members the
/// partition reads draw the copy path's groups to the bit (PF1-015 F3b b2, b3).
#[test]
fn a_repeated_set_is_read_as_members_in_layout_order() {
    let placements = grid_placements(64);
    let (scene, wires) = resident_scene(&placements);
    assert_runs_follow_the_layout(&scene, &wires);
    assert_block_members_follow_the_copies(&scene, &wires);
}

/// Erasing every INSERT of a repeated set, and then closing the drawing, releases its block
/// prototype and its records (PF1-015 F3b release bound): no cache keeps them alive.
#[test]
fn erasing_every_insert_and_closing_the_drawing_releases_the_prototype_and_records() {
    let placements = grid_placements(64);
    let (mut scene, wires) = resident_scene(&placements);
    let records = wires
        .records_arc()
        .cloned()
        .expect("the repeated block is covered by records");
    let prototype = Arc::downgrade(&records.records[0].prototype);
    let record_set = Arc::downgrade(&records);
    drop(records);
    drop(wires);
    let handles: Vec<Handle> = placements
        .iter()
        .map(|placement| insert_handle_at(&scene, placement.0))
        .collect();
    scene.erase_entities(&handles);
    let _ = reindex(&mut scene);
    assert!(
        record_set.upgrade().is_none(),
        "the erased set's records are released once it is replaced"
    );
    assert!(
        prototype.upgrade().is_none(),
        "the prototype is released once no INSERT draws it"
    );
    drop(scene);
    assert!(prototype.upgrade().is_none(), "closing the drawing releases the prototype");
}

/// A record member takes the colour its copy takes under the scene's background. The copies
/// are resolved against it after the build, so the records must be resolved the same way
/// (PF1-015 F3b b4). The block is ACI 7, which takes its background's contrast colour.
#[test]
fn record_members_take_the_background_resolution_of_their_copies() {
    for bg in [[33.0 / 255.0, 40.0 / 255.0, 48.0 / 255.0, 1.0], [1.0, 1.0, 1.0, 1.0]] {
        let mut scene = Scene::new();
        // The copies this compares against are the copy path's, so the set keeps them.
        scene.keep_record_copies.set(true);
        scene.bg_color = bg;
        let mut block = codec::tables::BlockRecord::new("SEVEN");
        block.handle = scene.document.allocate_handle();
        let block_handle = block.handle;
        scene.document.block_records.add(block).unwrap();
        let mut outline = EntityType::LwPolyline(LwPolyline::from_points(vec![
            Vector2::new(0.0, -0.4),
            Vector2::new(0.5, 0.4),
            Vector2::new(1.0, -0.4),
        ]));
        outline.common_mut().owner_handle = block_handle;
        outline.common_mut().color = codec::types::Color::Index(7);
        scene.document.add_entity(outline).unwrap();
        let inserts = grid_placements(16)
            .iter()
            .map(|&placement| insert_at("SEVEN", placement))
            .collect();
        scene.add_entities(inserts);
        let wires = scene.hit_test_wires();
        let records = wires.records().expect("the INSERTs keep their records");
        assert!(
            wires.ordinary().iter().any(|wire| wire.bg_adapt.is_some()),
            "the block's colour takes its background's contrast"
        );
        let mut compared = 0;
        for wire in wires.ordinary() {
            let (Some(instance), Some(handle)) =
                (wire.render_instance, fast_parse_u64(&wire.name))
            else {
                continue;
            };
            let Some((record, index)) = records.lookup(handle, instance.source_id) else {
                continue;
            };
            let member = record.wire_copy(index).expect("the record's prototype wire");
            assert_eq!(
                member.color.map(f32::to_bits),
                wire.color.map(f32::to_bits),
                "the member takes its copy's colour under this background"
            );
            compared += 1;
        }
        assert!(compared > 0, "the records cover copies to compare");
    }
}

/// The drawing workflow at survey coordinates (PF1-015 c): an INSERT array is placed, one
/// INSERT is moved and another erased. Every survivor picks as its flat copy does, the moved
/// INSERT picks at its new place, and the model extents are the flat copies' box, read through
/// the records with no copy made.
#[test]
fn an_insert_array_moved_and_erased_at_survey_coordinates_picks_and_extents_like_the_copies() {
    let placements = grid_placements(64);
    let (mut scene, _) = resident_scene(&placements);
    let (moved_k, erased_k) = (9, 40);
    let moved = insert_handle_at(&scene, placements[moved_k].0);
    let erased = insert_handle_at(&scene, placements[erased_k].0);
    let delta = [3.5, -2.25];
    scene.transform_entities(
        &[moved],
        &crate::command::EntityTransform::Translate(DVec3::new(delta[0], delta[1], 0.0)),
    );
    scene.erase_entities(&[erased]);
    let wires = reindex(&mut scene);
    assert!(
        wires.records().is_some(),
        "the edited set keeps its records"
    );

    for (index, placement) in placements.iter().enumerate() {
        if index != erased_k {
            assert_picks_match_flat(&scene, &wires, Mat4::IDENTITY, probe(apex_of(*placement)));
        }
    }
    let moved_place = (
        [placements[moved_k].0[0] + delta[0], placements[moved_k].0[1] + delta[1]],
        placements[moved_k].1,
        placements[moved_k].2,
    );
    assert_eq!(
        pick_handle_at(&scene, &wires, probe(apex_of(moved_place))),
        Some(moved.value()),
        "the moved INSERT picks at its new place"
    );
    assert_eq!(
        pick_handle_at(&scene, &wires, probe(apex_of(placements[erased_k]))),
        None,
        "the erased INSERT's place is empty"
    );

    let before = wires_materialised();
    let extents = scene.model_space_extents();
    assert_eq!(
        wires_materialised(),
        before,
        "extents read records and make no copy"
    );
    assert_eq!(
        extents_bits(extents),
        extents_bits(flat_extents(full_copies(&wires).ordinary())),
        "the extents are the flat copies' box"
    );
}

/// An INSERT on a layer that does not plot is plot-hidden through its records, as its copies
/// are: each logical index reads the plot flag its stored copy holds (PF1-015 d2).
#[test]
fn a_member_of_a_non_plottable_insert_layer_is_plot_hidden_like_its_copy() {
    let placements = grid_placements(16);
    let build = |keep: bool| {
        let mut scene = Scene::new();
        scene.keep_record_copies.set(keep);
        add_slab_block(&mut scene, "SLAB");
        let mut layer = codec::tables::Layer::new("NOPLOT");
        layer.handle = scene.document.allocate_handle();
        layer.is_plottable = false;
        scene.document.layers.add(layer).expect("the layer is added");
        let inserts = placements
            .iter()
            .map(|&placement| {
                let mut entity = insert_at("SLAB", placement);
                entity.common_mut().layer = "NOPLOT".to_string();
                entity
            })
            .collect();
        scene.add_entities(inserts);
        let wires = scene.hit_test_wires();
        (scene, wires)
    };
    let (_kept_scene, kept) = build(true);
    let (_dropped_scene, dropped) = build(false);
    assert!(
        dropped.ordinary().len() < dropped.len(),
        "the set drops the INSERT members it reads through their records"
    );

    let mut hidden = 0;
    for index in 0..kept.len() {
        let slot = kept.physical(index).expect("the copies are kept");
        let copy_visible = kept.ordinary()[slot].plot_visible;
        let read = dropped.get(index).expect("every logical index reads");
        assert_eq!(
            read.plot_visible(),
            copy_visible,
            "logical index {index} is plotted as its copy is"
        );
        if !copy_visible {
            hidden += 1;
        }
    }
    assert!(
        hidden >= placements.len(),
        "every member of the non-plottable layer is plot-hidden: {hidden}"
    );
}
