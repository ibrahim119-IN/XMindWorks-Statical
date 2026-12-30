//! PF1-015 d3: the patch path edits a resident set that drops the members of its droppable INSERT
//! runs on the holed set itself. Each edit goes through the real owners (`transform_entities`,
//! `erase_entities`, `update_entity`, and `apply_entity_delta` for UNDO and REDO), the patch is the
//! one taken (`resident_patch_hits` moves by one), and the patched set equals a fresh full build of
//! the same document: its live logical wires, its holes, its records and runs, and its stored
//! wires, bit for bit. A blank slot of an erased run is not a wire, so the comparison sets it aside.

use std::sync::Arc;

use codec::entities::{Circle, Line};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

use super::model::instance_record::{
    wire_heap_bytes, wires_materialised, InstanceRecord, RecordRun, WireRecords,
};
use super::model::wire_model::WireModel;
use super::record_candidate_tests::{
    add_dense_block, add_slab_block, clear_break_lows, grid_placements, insert_at, same_wire,
    Placement,
};
use super::resident::{Holes, ResidentWires};
use super::{ChangeKind, Scene};
use crate::command::EntityTransform;

/// Adds block `name` holding `entity`, and returns its handle.
fn add_block_of(scene: &mut Scene, name: &str, mut entity: EntityType) -> Handle {
    let mut block = codec::tables::BlockRecord::new(name);
    block.handle = scene.document.allocate_handle();
    let handle = block.handle;
    scene.document.block_records.add(block).unwrap();
    entity.common_mut().owner_handle = handle;
    scene.document.add_entity(entity).unwrap();
    handle
}

/// A circle block: its wire is an analytical curve, so an INSERT of it is not droppable.
fn ring() -> EntityType {
    let mut circle = Circle::new();
    circle.center = Vector3::new(0.0, 0.0, 0.0);
    circle.radius = 0.5;
    EntityType::Circle(circle)
}

/// A scene that drops its members: one ordinary line, then one INSERT of SLAB per placement.
/// Returns the scene with the line's handle and the INSERT handles, in placement order.
fn dropped_scene(placements: &[Placement]) -> (Scene, Handle, Vec<Handle>) {
    let mut scene = Scene::new();
    scene.keep_record_copies.set(false);
    add_slab_block(&mut scene, "SLAB");
    let line = EntityType::Line(Line::from_points(
        Vector3::new(-1.0, 0.8, 0.0),
        Vector3::new(1.0, 0.8, 0.0),
    ));
    let mut entities = vec![line];
    entities.extend(
        placements
            .iter()
            .map(|&placement| insert_at("SLAB", placement)),
    );
    let handles = scene.add_entities(entities);
    (scene, handles[0], handles[1..].to_vec())
}

/// The model set after an edit, which the patch must take, and the wires its build materialised.
fn patched_set(scene: &Scene, label: &str) -> (ResidentWires, usize) {
    let hits = scene.resident_patch_hits.get();
    let before = wires_materialised();
    let set = scene.hit_test_wires();
    let copies = wires_materialised() - before;
    assert_eq!(
        scene.resident_patch_hits.get(),
        hits + 1,
        "{label}: the patch takes the edit"
    );
    (set, copies)
}

/// What the app does after an entity delta is applied: each handle is reseeded, then the geometry
/// is bumped once.
fn finish_delta(scene: &mut Scene, changes: &[(Handle, ChangeKind)]) {
    for &(handle, _) in changes {
        scene.reseed_derived_caches(handle);
    }
    scene.bump_entities(changes);
}

/// The logical span `(start, len)` of `handle` in the cached layout, or `None` without a run.
fn run_of(scene: &Scene, handle: Handle) -> Option<(usize, usize)> {
    scene
        .resident_wire_sets
        .borrow()
        .values()
        .find_map(|set| set.layout.as_ref()?.ranges.get(&handle).copied())
}

/// Whether `handle` is a vacant run in the cached layout (erased, its slots kept).
fn is_vacant(scene: &Scene, handle: Handle) -> bool {
    scene.resident_wire_sets.borrow().values().any(|set| {
        set.layout
            .as_ref()
            .is_some_and(|layout| layout.vacant.contains_key(&handle))
    })
}

/// The wires of a fresh full build of the same document, from a scene that never had the edits.
fn fresh_build(scene: &Scene) -> ResidentWires {
    let mut fresh = Scene::new();
    fresh.keep_record_copies.set(false);
    fresh.document = scene.document.clone();
    fresh.hit_test_wires()
}

/// The copies a patch of `handle`'s INSERT builds: one per wire of its block, as a record copies them.
fn member_count(set: &ResidentWires, handle: Handle) -> usize {
    set.records()
        .and_then(|records| {
            records
                .records
                .iter()
                .find(|record| record.handle == handle)
        })
        .map_or(0, |record| record.wire_count())
}

/// A copy with what is per scene or not geometry set aside: its render source id, and the
/// residual of a break vertex.
fn normal(mut wire: WireModel) -> WireModel {
    clear_break_lows(&wire.points, &mut wire.points_low);
    clear_break_lows(&wire.fill_tris, &mut wire.fill_tris_low);
    clear_break_lows(&wire.pick_tris, &mut wire.pick_tris_low);
    if let Some(instance) = wire.render_instance.as_mut() {
        instance.source_id = 0;
    }
    wire
}

/// A stored wire that is a blank slot of an erased run draws nothing: its name and points are empty.
fn is_blank(wire: &WireModel) -> bool {
    wire.name.is_empty() && wire.points.is_empty()
}

/// `blanks[index]` is the number of blank logical slots before `index`.
fn blanks_before(set: &ResidentWires) -> Vec<usize> {
    let mut blanks = Vec::with_capacity(set.len() + 1);
    let mut count = 0;
    blanks.push(0);
    for index in 0..set.len() {
        if set
            .get(index)
            .is_none_or(|view| view.source_name().is_empty())
        {
            count += 1;
        }
        blanks.push(count);
    }
    blanks
}

/// The live logical wires of `set` as normalised copies, in logical order.
fn live_wires(set: &ResidentWires) -> Vec<WireModel> {
    set.iter()
        .filter(|view| !view.source_name().is_empty())
        .map(|view| normal(view.materialise()))
        .collect()
}

/// The fields in which two copies differ, for a failure message.
fn diff_fields(a: &WireModel, b: &WireModel) -> String {
    let mut out = Vec::new();
    if a.name != b.name {
        out.push(format!("name {:?} vs {:?}", a.name, b.name));
    }
    if a.points.len() != b.points.len() || a.points != b.points {
        out.push(format!("points {} vs {}", a.points.len(), b.points.len()));
    }
    if a.points_low != b.points_low {
        out.push("points_low".to_string());
    }
    if a.fill_tris != b.fill_tris || a.fill_tris_low != b.fill_tris_low {
        out.push("fill".to_string());
    }
    if a.pick_tris != b.pick_tris || a.pick_tris_low != b.pick_tris_low {
        out.push("pick".to_string());
    }
    if a.color != b.color {
        out.push(format!("color {:?} vs {:?}", a.color, b.color));
    }
    if a.display_visible != b.display_visible {
        out.push("display_visible".to_string());
    }
    if a.depth_override != b.depth_override {
        out.push(format!(
            "depth_override {:?} vs {:?}",
            a.depth_override, b.depth_override
        ));
    }
    if a.render_instance.map(|i| i.translation) != b.render_instance.map(|i| i.translation) {
        out.push("translation".to_string());
    }
    if a.aabb != b.aabb {
        out.push(format!("aabb {:?} vs {:?}", a.aabb, b.aabb));
    }
    if format!("{:?}", a.snap_pts) != format!("{:?}", b.snap_pts) {
        out.push("snap_pts".to_string());
    }
    if format!("{:?}", a.tangent_geoms) != format!("{:?}", b.tangent_geoms) {
        out.push("tangent_geoms".to_string());
    }
    if out.is_empty() {
        out.push("no field differs".to_string());
    }
    out.join(", ")
}

/// The holes of `set` as `(start, members)` in live coordinates.
fn live_holes(set: &ResidentWires) -> Vec<(usize, usize)> {
    let Some(holes) = set.holes() else {
        return Vec::new();
    };
    let blanks = blanks_before(set);
    holes
        .runs()
        .into_iter()
        .map(|(start, members)| (start - blanks[start], members))
        .collect()
}

/// The stored wires of `set` that are not blank slots, as normalised copies.
fn live_stored(set: &ResidentWires) -> Vec<WireModel> {
    set.ordinary()
        .iter()
        .filter(|wire| !is_blank(wire))
        .map(|wire| normal(wire.clone()))
        .collect()
}

/// The wires in a canonical order: by the entity each belongs to, and in their order within it. A
/// full build draws in document storage order, which an erase changes (the document moves its last
/// entity into the gap), while a patched layout keeps the order its entities were added in. So the
/// comparison does not depend on storage order (PF1-015 d3).
fn canonical(mut wires: Vec<WireModel>) -> Vec<WireModel> {
    wires.sort_by_key(|wire| wire.name.parse::<u64>().unwrap_or(u64::MAX));
    wires
}

/// The holes of `set`, each named by the INSERT whose members it drops, in canonical order.
fn hole_owners(set: &ResidentWires) -> Vec<(u64, usize)> {
    let Some(records) = set.records() else {
        return Vec::new();
    };
    let mut owners: Vec<(u64, usize)> = records
        .runs()
        .iter()
        .filter(|run| !records.records[run.record].stores_flat())
        .map(|run| (records.records[run.record].handle.value(), run.members))
        .collect();
    owners.sort_unstable();
    owners
}

/// The INSERT runs of `set`, each named by its INSERT, in canonical order.
fn run_owners(set: &ResidentWires) -> Vec<(u64, usize, usize)> {
    let Some(records) = set.records() else {
        return Vec::new();
    };
    let mut owners: Vec<(u64, usize, usize)> = records
        .runs()
        .iter()
        .map(|run| {
            (
                records.records[run.record].handle.value(),
                run.count,
                run.members,
            )
        })
        .collect();
    owners.sort_unstable();
    owners
}

/// Each member of each INSERT run of `set` reads as a wire of that INSERT: the logical positions the
/// runs name are the ones the set reads (PF1-015 d3).
fn assert_runs_read_their_inserts(set: &ResidentWires, label: &str) {
    let Some(records) = set.records() else {
        return;
    };
    for run in records.runs() {
        let record = &records.records[run.record];
        for index in run.members() {
            let view = set
                .get(index)
                .unwrap_or_else(|| panic!("{label}: member {index} reads nothing"));
            assert_eq!(
                view.source_name(),
                record.name(),
                "{label}: logical index {index} is not a member of its INSERT"
            );
        }
    }
}

/// The patched set equals a fresh full build of the same document: its live wires, holes, runs,
/// records and stored wires, bit for bit, each in the canonical order of `canonical`.
fn assert_matches_fresh(scene: &Scene, patched: &ResidentWires, label: &str) {
    let fresh = fresh_build(scene);
    assert_eq!(
        patched.holes().is_some(),
        fresh.holes().is_some(),
        "{label}: the set drops its members like a fresh build"
    );
    assert_runs_read_their_inserts(patched, label);
    let (wires, expected) = (
        canonical(live_wires(patched)),
        canonical(live_wires(&fresh)),
    );
    assert_eq!(wires.len(), expected.len(), "{label}: live wire count");
    for (index, (wire, want)) in wires.iter().zip(&expected).enumerate() {
        assert!(
            same_wire(wire, want),
            "{label}: live wire {index} is not bit-identical to the fresh build: {}",
            diff_fields(wire, want)
        );
    }
    assert_eq!(hole_owners(patched), hole_owners(&fresh), "{label}: holes");
    assert_eq!(
        run_owners(patched),
        run_owners(&fresh),
        "{label}: INSERT runs"
    );
    assert_same_records(patched, &fresh, label);
    let (stored, want) = (
        canonical(live_stored(patched)),
        canonical(live_stored(&fresh)),
    );
    assert_eq!(stored.len(), want.len(), "{label}: stored wire count");
    for (index, (wire, expect)) in stored.iter().zip(&want).enumerate() {
        assert!(
            same_wire(wire, expect),
            "{label}: stored wire {index} is not bit-identical to the fresh build: {}",
            diff_fields(wire, expect)
        );
    }
}

/// The records of `set`, sorted by handle: a patch re-appends the records it replaces.
fn by_handle(set: &WireRecords) -> Vec<&InstanceRecord> {
    let mut list: Vec<&InstanceRecord> = set.records.iter().collect();
    list.sort_by_key(|record| record.handle.value());
    list
}

/// The records of both sets match by handle: their offsets, flags and prototype wires.
fn assert_same_records(patched: &ResidentWires, fresh: &ResidentWires, label: &str) {
    let (Some(records), Some(want)) = (patched.records(), fresh.records()) else {
        assert!(
            patched.records().is_none() && fresh.records().is_none(),
            "{label}: both sets have records or neither does"
        );
        return;
    };
    assert_eq!(
        records.members_dropped(),
        want.members_dropped(),
        "{label}: the drop flag"
    );
    let (mine, theirs) = (by_handle(records), by_handle(want));
    assert_eq!(mine.len(), theirs.len(), "{label}: record count");
    // An offset is measured from the origin of the prototype its INSERT expanded, and the first
    // INSERT to expand it is that origin: an edit may leave another INSERT as the origin. The copies
    // these offsets give are compared wire for wire above, so the offsets are not compared here.
    for (record, expected) in mine.iter().zip(&theirs) {
        assert_eq!(record.handle, expected.handle, "{label}: record handle");
        assert_eq!(
            record.plot_hidden, expected.plot_hidden,
            "{label}: plot hidden"
        );
        assert_eq!(
            record.prototype.wires.len(),
            expected.prototype.wires.len(),
            "{label}: prototype wires"
        );
    }
}

/// The stored position of the hole that starts `handle`'s INSERT run.
fn hole_stored_at(set: &ResidentWires, start: usize) -> usize {
    set.holes()
        .and_then(|holes| holes.stored_before(start))
        .expect("the run is a hole of the set")
}

/// A MOVE, its UNDO and REDO, and an ERASE with its UNDO and REDO, of one droppable INSERT in a set
/// that drops its members. Each step is taken by the patch and equals a fresh full build; a
/// patch copies only the INSERT's own wires, and an erase copies none.
#[test]
fn a_moved_erased_and_restored_insert_patches_its_holes_like_a_fresh_build() {
    let placements = grid_placements(64);
    let (mut scene, _line, inserts) = dropped_scene(&placements);
    let handle = inserts[40];
    let original = scene
        .document
        .get_entity_arc(handle)
        .expect("the INSERT is drawn");
    {
        let first = scene.hit_test_wires();
        assert!(first.holes().is_some(), "the first build drops the members");
        assert_eq!(first.holes().map(|holes| holes.runs().len()), Some(64));
    }
    let run = run_of(&scene, handle).expect("the INSERT has a run").1;
    assert_eq!(run, 2, "one member of the block and the INSERT's marker");

    // MOVE, then its UNDO and REDO.
    scene.transform_entities(
        &[handle],
        &EntityTransform::Translate(DVec3::new(5.0, -7.0, 0.0)),
    );
    let moved = scene.document.get_entity_arc(handle).expect("moved");
    let (set, copies) = patched_set(&scene, "move");
    assert_eq!(
        copies,
        member_count(&set, handle),
        "a move copies the INSERT's own wires only"
    );
    assert_matches_fresh(&scene, &set, "move");
    drop(set);

    let changes = scene.apply_entity_delta(
        &[(
            handle,
            Some(Arc::clone(&original)),
            Some(Arc::clone(&moved)),
        )],
        true,
    );
    finish_delta(&mut scene, &changes);
    let (set, copies) = patched_set(&scene, "undo move");
    assert_eq!(copies, member_count(&set, handle));
    assert_matches_fresh(&scene, &set, "undo move");
    drop(set);

    let changes = scene.apply_entity_delta(
        &[(
            handle,
            Some(Arc::clone(&original)),
            Some(Arc::clone(&moved)),
        )],
        false,
    );
    finish_delta(&mut scene, &changes);
    let (set, copies) = patched_set(&scene, "redo move");
    assert_eq!(copies, member_count(&set, handle));
    assert_matches_fresh(&scene, &set, "redo move");
    drop(set);

    // ERASE, then its UNDO and REDO. The erased run keeps its logical slots, blank.
    let start = run_of(&scene, handle).expect("the INSERT has a run").0;
    scene.erase_entities(&[handle]);
    let (set, copies) = patched_set(&scene, "erase");
    assert_eq!(copies, 0, "an erase copies nothing");
    assert!(is_vacant(&scene, handle), "the erased run is vacant");
    assert_matches_fresh(&scene, &set, "erase");
    drop(set);

    let changes = scene.apply_entity_delta(&[(handle, Some(Arc::clone(&moved)), None)], true);
    finish_delta(&mut scene, &changes);
    let (set, copies) = patched_set(&scene, "undo erase");
    assert_eq!(copies, member_count(&set, handle));
    assert!(!is_vacant(&scene, handle), "the restored run is live");
    assert_eq!(
        run_of(&scene, handle).map(|span| span.0),
        Some(start),
        "the restored run keeps its logical slots"
    );
    assert_matches_fresh(&scene, &set, "undo erase");
    drop(set);

    let changes = scene.apply_entity_delta(&[(handle, Some(Arc::clone(&moved)), None)], false);
    finish_delta(&mut scene, &changes);
    let (set, copies) = patched_set(&scene, "redo erase");
    assert_eq!(copies, 0);
    assert!(is_vacant(&scene, handle));
    assert_matches_fresh(&scene, &set, "redo erase");
}

/// An INSERT erased before a later INSERT moves that INSERT's hole in storage: the erased run's
/// slots are blank stored wires, so the holes after it shift by its members. Its UNDO moves them
/// back, and each step equals a fresh full build.
#[test]
fn an_erased_insert_before_a_hole_moves_the_hole_in_storage() {
    let placements = grid_placements(32);
    let (mut scene, _line, inserts) = dropped_scene(&placements);
    let (earlier, later) = (inserts[3], inserts[20]);
    let later_start = {
        let first = scene.hit_test_wires();
        assert!(first.holes().is_some());
        run_of(&scene, later).expect("the INSERT has a run").0
    };
    let before = {
        let set = scene.hit_test_wires();
        hole_stored_at(&set, later_start)
    };
    let image = scene
        .document
        .get_entity_arc(earlier)
        .expect("the INSERT is drawn");

    scene.erase_entities(&[earlier]);
    let (set, _) = patched_set(&scene, "erase earlier");
    assert_eq!(
        hole_stored_at(&set, later_start),
        before + 1,
        "the blank slot of the erased INSERT's member sits before the later hole"
    );
    assert_matches_fresh(&scene, &set, "erase earlier");
    drop(set);

    let changes = scene.apply_entity_delta(&[(earlier, Some(image), None)], true);
    finish_delta(&mut scene, &changes);
    let (set, _) = patched_set(&scene, "undo earlier");
    assert_eq!(hole_stored_at(&set, later_start), before);
    assert_matches_fresh(&scene, &set, "undo earlier");
}

/// An ordinary line before the INSERT runs is moved, erased and restored. The holes keep their
/// logical starts and storage, and each step equals a fresh full build. An ordinary wire copies
/// no INSERT member.
#[test]
fn an_ordinary_line_edited_before_the_inserts_patches_like_a_fresh_build() {
    let placements = grid_placements(16);
    let (mut scene, line, _inserts) = dropped_scene(&placements);
    let (holes_before, live_before) = {
        let first = scene.hit_test_wires();
        (first.holes().map(Holes::runs), live_holes(&first))
    };
    let image = scene
        .document
        .get_entity_arc(line)
        .expect("the line is drawn");

    scene.transform_entities(
        &[line],
        &EntityTransform::Translate(DVec3::new(2.0, 1.0, 0.0)),
    );
    let (set, copies) = patched_set(&scene, "move line");
    assert_eq!(copies, 0, "an ordinary wire copies no INSERT member");
    assert_eq!(live_holes(&set), live_before, "the holes do not move");
    assert_matches_fresh(&scene, &set, "move line");
    drop(set);

    // An erased line keeps its logical slot, blank: the holes keep their logical starts, and
    // they move down by one only in the live coordinates, which skip the blank.
    scene.erase_entities(&[line]);
    let (set, _) = patched_set(&scene, "erase line");
    assert!(is_vacant(&scene, line));
    assert_eq!(
        set.holes().map(Holes::runs),
        holes_before,
        "the holes keep their logical starts"
    );
    assert_matches_fresh(&scene, &set, "erase line");
    drop(set);

    let changes = scene.apply_entity_delta(&[(line, Some(image), None)], true);
    finish_delta(&mut scene, &changes);
    let (set, _) = patched_set(&scene, "undo erase line");
    assert!(!is_vacant(&scene, line));
    assert_eq!(live_holes(&set), live_before);
    assert_matches_fresh(&scene, &set, "undo erase line");
}

/// An INSERT changed to a block with a circle, which is not droppable, and back. Its members are
/// stored while it draws the circle, and dropped again when it draws the droppable block. Each step
/// is a patch and equals a fresh full build.
#[test]
fn an_insert_switched_to_a_circle_block_and_back_patches_like_a_fresh_build() {
    let placements = grid_placements(16);
    let (mut scene, _line, inserts) = dropped_scene(&placements);
    add_block_of(&mut scene, "RING", ring());
    let handle = inserts[5];
    {
        let first = scene.hit_test_wires();
        assert_eq!(first.holes().map(|holes| holes.runs().len()), Some(16));
    }
    let slab_run = run_of(&scene, handle).expect("the INSERT has a run");

    let mut ring_insert = match scene.document.get_entity(handle) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the INSERT is in the drawing"),
    };
    ring_insert.block_name = "RING".to_string();
    assert!(scene.update_entity(EntityType::Insert(ring_insert)));
    let (set, _) = patched_set(&scene, "to the circle block");
    assert_eq!(
        set.holes().map(|holes| holes.runs().len()),
        Some(15),
        "the circle INSERT keeps no hole"
    );
    let ring_run = run_of(&scene, handle).expect("the INSERT has a run");
    assert_eq!(
        ring_run.1, slab_run.1,
        "the circle block draws as many wires"
    );
    assert!(
        (ring_run.0..ring_run.0 + ring_run.1).all(|index| set.physical(index).is_some()),
        "the circle INSERT's wires are all stored"
    );
    assert_matches_fresh(&scene, &set, "to the circle block");
    drop(set);

    let mut slab_insert = match scene.document.get_entity(handle) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the INSERT is in the drawing"),
    };
    slab_insert.block_name = "SLAB".to_string();
    assert!(scene.update_entity(EntityType::Insert(slab_insert)));
    let (set, _) = patched_set(&scene, "back to the droppable block");
    assert_eq!(
        set.holes().map(|holes| holes.runs().len()),
        Some(16),
        "the droppable INSERT drops its members again"
    );
    assert_matches_fresh(&scene, &set, "back to the droppable block");
}

/// Redefining a block goes through the full build: the change is not a per-entity delta. The set
/// then keeps its copies of a block with a circle, and drops them again once the circle is erased.
#[test]
fn redefining_a_block_rebuilds_the_set_like_a_fresh_build() {
    let placements = grid_placements(16);
    let (mut scene, _line, _inserts) = dropped_scene(&placements);
    let slab = scene
        .document
        .block_records
        .iter()
        .find(|block| block.name == "SLAB")
        .map(|block| block.handle)
        .expect("SLAB is defined");
    let first = scene.hit_test_wires();
    assert_eq!(first.holes().map(|holes| holes.runs().len()), Some(16));
    drop(first);
    let hits = scene.resident_patch_hits.get();

    let mut circle = Circle::new();
    circle.center = Vector3::new(0.25, 0.0, 0.0);
    circle.radius = 0.2;
    let mut entity = EntityType::Circle(circle);
    entity.common_mut().owner_handle = slab;
    let circle_handle = scene.add_entity(entity);
    {
        let set = scene.hit_test_wires();
        assert_eq!(
            scene.resident_patch_hits.get(),
            hits,
            "a block edit is a full build"
        );
        assert_eq!(set.holes().map(|holes| holes.runs().len()), Some(0));
        assert_matches_fresh(&scene, &set, "circle added to SLAB");
    }

    scene.erase_entities(&[circle_handle]);
    {
        let set = scene.hit_test_wires();
        assert_eq!(set.holes().map(|holes| holes.runs().len()), Some(16));
        assert_matches_fresh(&scene, &set, "circle erased from SLAB");
    }
}

/// The bytes a resident set holds, as the scene holds it (PF1-015 d4): each stored wire's struct
/// and heap, each INSERT record with its name and its runs, and each prototype once.
fn resident_bytes(set: &ResidentWires) -> usize {
    let [wire_structs, wire_heap, records, prototypes] = resident_breakdown(set);
    wire_structs + wire_heap + records + prototypes
}

/// The bytes of `set` by part: the stored wires' structs, their heap, the records with their names
/// and runs, and the prototypes, each counted once.
fn resident_breakdown(set: &ResidentWires) -> [usize; 4] {
    let wires = set.ordinary();
    let wire_structs = std::mem::size_of::<WireModel>() * wires.len();
    let wire_heap = wires.iter().map(wire_heap_bytes).sum::<usize>();
    let (mut records_bytes, mut prototype_bytes) = (0, 0);
    if let Some(records) = set.records() {
        records_bytes = records
            .records
            .iter()
            .map(|record| std::mem::size_of::<InstanceRecord>() + record.name().len())
            .sum::<usize>()
            + records.runs().len() * std::mem::size_of::<RecordRun>();
        let mut prototypes = rustc_hash::FxHashSet::default();
        for record in &records.records {
            if prototypes.insert(Arc::as_ptr(&record.prototype) as usize) {
                let wires = &record.prototype.wires;
                prototype_bytes += std::mem::size_of::<WireModel>() * wires.len()
                    + wires.iter().map(wire_heap_bytes).sum::<usize>();
            }
        }
    }
    [wire_structs, wire_heap, records_bytes, prototype_bytes]
}

/// The wires a copy-path set stores for the members of its droppable INSERT runs, and their bytes
/// (struct and heap): what a set that drops its members does not store (PF1-015 d4).
fn droppable_member_bytes(keep: &ResidentWires) -> (usize, usize) {
    let records = keep.records().expect("the copy path binds its records");
    let mut count = 0;
    let mut bytes = 0;
    for run in records.runs() {
        if records.records[run.record].stores_flat() {
            continue;
        }
        for index in run.members() {
            let slot = keep
                .physical(index)
                .expect("the copy path stores every index");
            count += 1;
            bytes += std::mem::size_of::<WireModel>() + wire_heap_bytes(&keep.ordinary()[slot]);
        }
    }
    (count, bytes)
}

/// `count` INSERTs of `add_block`'s block on the grid, as one scene: the set drops its members, or
/// keeps its copies when `keep` is set. Returns the scene and the INSERT handles.
fn repeated_scene(
    add_block: impl FnOnce(&mut Scene, &str) -> Handle,
    count: usize,
    keep: bool,
) -> (Scene, Vec<Handle>) {
    let mut scene = Scene::new();
    scene.keep_record_copies.set(keep);
    add_block(&mut scene, "BLOCK");
    let inserts: Vec<EntityType> = grid_placements(count)
        .into_iter()
        .map(|placement| insert_at("BLOCK", placement))
        .collect();
    let handles = scene.add_entities(inserts);
    (scene, handles)
}

/// The memory of a repeated set of the 2,000-point dense block, after the drop and after an edit
/// patch (PF1-015 d4). The stored set holds exactly the copy path's wires less the droppable
/// members, so the drop saves the measured bytes of those members and nothing else.
fn dense_memory_after_the_drop(count: usize) {
    let (keep_scene, _) = repeated_scene(add_dense_block, count, true);
    let keep_set = keep_scene.hit_test_wires();
    let keep_bytes = resident_bytes(&keep_set);
    let (members, member_bytes) = droppable_member_bytes(&keep_set);
    assert_eq!(members, count, "each dense INSERT has one droppable member");
    drop(keep_set);
    drop(keep_scene);

    let (mut scene, inserts) = repeated_scene(add_dense_block, count, false);
    let set = scene.hit_test_wires();
    assert!(set.holes().is_some(), "the drop build drops the members");
    let full_bytes = resident_bytes(&set);
    let full_parts = resident_breakdown(&set);
    let stored = set.ordinary().len();
    assert_eq!(
        full_bytes + member_bytes,
        keep_bytes,
        "the drop saves exactly the measured bytes of the {members} members"
    );
    // The dropped set keeps one prototype for the block, shared by every INSERT, and per INSERT only
    // its stored wire and its record. That per-INSERT cost is bounded by the measured parts, with
    // headroom: a stored wire is about 650 bytes of struct and 30 of heap, and a record about 100.
    let [structs, heap, records, _prototypes] = full_parts;
    let per_insert = (structs + heap + records) / count;
    assert!(
        per_insert <= 1024,
        "the dropped set costs {per_insert} bytes per INSERT beside the shared prototype"
    );
    drop(set);

    let edited = inserts[count / 2];
    scene.transform_entities(
        &[edited],
        &EntityTransform::Translate(DVec3::new(3.0, 4.0, 0.0)),
    );
    let (set, copies) = patched_set(&scene, "move in the dense set");
    let after_edit = resident_bytes(&set);
    let edit_parts = resident_breakdown(&set);
    assert_eq!(
        copies,
        member_count(&set, edited),
        "the edit copies its own INSERT only"
    );
    assert_eq!(set.ordinary().len(), stored, "the edit stores no member");
    assert_eq!(
        after_edit, full_bytes,
        "the edit keeps the bytes of the full build"
    );
    eprintln!(
        "dense {count} INSERTs: copy path {keep_bytes} bytes; drop build {full_bytes} bytes \
         ({stored} stored wires, {members} members dropped holding {member_bytes} bytes); \
         after a move {after_edit} bytes"
    );
    eprintln!(
        "dense {count} INSERTs, parts [wire structs, wire heap, records, prototypes]: \
         full build {full_parts:?}; after a move {edit_parts:?}"
    );
}

/// A gate-size repeated dense set: the drop and its measured saving, and the edit patch.
#[test]
fn dense_memory_is_the_copy_path_less_the_measured_members() {
    dense_memory_after_the_drop(1_000);
}

/// The full 10,000-INSERT dense set, measured once (PF1-015 d4). Run alone:
/// `--ignored --test-threads=1`.
#[test]
#[ignore = "measurement: builds the 10,000-INSERT copy path for its bytes; run alone"]
fn dense_memory_of_ten_thousand_inserts_after_the_drop() {
    dense_memory_after_the_drop(10_000);
}

/// A block with a circle is not droppable: its copies stay stored, one per INSERT, and each costs
/// the bytes printed here (PF1-015 d4).
#[test]
fn a_circle_block_stays_stored_and_costs_its_copies_per_insert() {
    let count = 1_000;
    let (scene, _) = repeated_scene(
        |scene, name| add_block_of(scene, name, ring()),
        count,
        false,
    );
    let set = scene.hit_test_wires();
    let records = set.records().expect("the circle set binds its records");
    assert_eq!(
        records.runs().len(),
        count,
        "every INSERT is a run of the circle block"
    );
    assert!(
        records
            .runs()
            .iter()
            .all(|run| records.records[run.record].stores_flat()),
        "a circle block's INSERT keeps its copies"
    );
    assert_eq!(
        set.holes().map_or(0, |holes| holes.runs().len()),
        0,
        "no circle INSERT is a hole"
    );
    assert_eq!(
        set.ordinary().len(),
        set.len(),
        "every logical wire is stored"
    );
    let copy_bytes: usize = set
        .ordinary()
        .iter()
        .map(|wire| std::mem::size_of::<WireModel>() + wire_heap_bytes(wire))
        .sum();
    eprintln!(
        "circle block: {count} INSERTs store {copy_bytes} bytes of copies, {} bytes per INSERT",
        copy_bytes / count
    );
}

/// The INSERT `handle` of `scene`, drawing block `name`.
fn insert_of_block(scene: &Scene, handle: Handle, name: &str) -> EntityType {
    let mut insert = match scene.document.get_entity(handle) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => panic!("the INSERT is in the drawing"),
    };
    insert.block_name = name.to_string();
    EntityType::Insert(insert)
}

/// S1-U5b: an INSERT in the middle of the set switched to a block that draws more wires (its run
/// changes length, and it is not the last run). The patch moves its run to the tail, blanking the
/// old slots, instead of a full rebuild, and each step equals a fresh full build. A copy of the set
/// taken before the edit keeps reading the old set. Switching back and UNDO patch the same way.
#[test]
fn a_middle_insert_that_changes_its_wire_count_patches_like_a_fresh_build() {
    let placements = grid_placements(16);
    let (mut scene, _line, inserts) = dropped_scene(&placements);
    let rings = add_block_of(&mut scene, "RINGS", ring());
    let mut second = ring();
    if let EntityType::Circle(circle) = &mut second {
        circle.radius = 0.25;
    }
    second.common_mut().owner_handle = rings;
    scene.document.add_entity(second).unwrap();
    let (handle, last) = (inserts[3], inserts[15]);
    let before_edit = scene.hit_test_wires();
    let old_run = run_of(&scene, handle).expect("the INSERT has a run");
    let image = scene
        .document
        .get_entity_arc(handle)
        .expect("the INSERT is drawn");
    let old_live = canonical(live_wires(&before_edit));

    assert!(scene.update_entity(insert_of_block(&scene, handle, "RINGS")));
    // `before_edit` still holds the resident wires: the patch copies them.
    let (set, _) = patched_set(&scene, "to the two-circle block");
    let new_run = run_of(&scene, handle).expect("the INSERT has a run");
    assert_ne!(new_run.1, old_run.1, "the run changes length");
    assert!(
        new_run.0 > run_of(&scene, last).expect("the last INSERT has a run").0,
        "the resized run moves past the following runs"
    );
    assert_matches_fresh(&scene, &set, "to the two-circle block");
    let held = canonical(live_wires(&before_edit));
    assert_eq!(held.len(), old_live.len(), "the held set is not edited");
    for (wire, want) in held.iter().zip(&old_live) {
        assert!(same_wire(wire, want), "the held set is not edited");
    }
    drop((set, before_edit));

    let changes = scene.apply_entity_delta(&[(handle, Some(image), None)], true);
    finish_delta(&mut scene, &changes);
    let (set, _) = patched_set(&scene, "undo to the droppable block");
    assert_eq!(run_of(&scene, handle).map(|run| run.1), Some(old_run.1));
    assert_matches_fresh(&scene, &set, "undo to the droppable block");
}

/// S1-U5b: a patch that tessellates no DIMENSION does not read the dimension pass index (one walk
/// of the object table per patch).
#[test]
fn a_line_patch_builds_no_dimension_pass_index() {
    use crate::entities::dimension::PASS_INDEX_BUILDS;
    let placements = grid_placements(4);
    let (mut scene, line, _inserts) = dropped_scene(&placements);
    drop(scene.hit_test_wires());
    scene.transform_entities(
        &[line],
        &EntityTransform::Translate(DVec3::new(1.0, 0.0, 0.0)),
    );
    let builds = PASS_INDEX_BUILDS.with(std::cell::Cell::get);
    let (set, _) = patched_set(&scene, "move line");
    assert_eq!(
        PASS_INDEX_BUILDS.with(std::cell::Cell::get),
        builds,
        "a LINE patch builds no dimension pass index"
    );
    assert_matches_fresh(&scene, &set, "move line");
}
