//! The handle checks on the add and read paths cost a constant number of
//! lookups per entity, so M entities with N block records cost O(M + N), not
//! O(M * N). The counters are thread-local, so parallel tests do not disturb
//! each other.

use std::collections::HashMap;

use crate::document::CadDocument;
use crate::entities::{EntityType, Line};
use crate::tables::{BlockRecord, Layer, HOLDER_LOOKUPS, INDEX_WORK, SCAN_VISITS};
use crate::types::Handle;

const BLOCKS: u64 = 2_000;
const ENTITIES: u64 = 20_000;

fn reset_counters() {
    HOLDER_LOOKUPS.with(|lookups| lookups.set(0));
    INDEX_WORK.with(|work| work.set(0));
    SCAN_VISITS.with(|visits| visits.set(0));
}

/// Every table operation the add and read paths perform: holder lookups, the
/// entries a rebuilt index covers, and the entries any table scan visits. A
/// scan of the block records per entity would make this grow with M * N.
fn counted_work() -> u64 {
    let lookups = HOLDER_LOOKUPS.with(|lookups| lookups.get());
    let index = INDEX_WORK.with(|work| work.get());
    let visits = SCAN_VISITS.with(|visits| visits.get());
    (lookups + index + visits) as u64
}

fn block_record_handle(i: u64) -> Handle {
    Handle::new(0x100_0000 + 4 * i)
}

/// Registers `BLOCKS` block records and returns their handles to names, the
/// owner map a DXF read builds.
fn register_blocks(doc: &mut CadDocument) -> HashMap<Handle, String> {
    let mut owners = HashMap::new();
    for i in 0..BLOCKS {
        let name = format!("BLOCK{i}");
        let mut record = BlockRecord::new(&name);
        record.handle = block_record_handle(i);
        record.block_entity_handle = Handle::new(0x100_0001 + 4 * i);
        record.block_end_handle = Handle::new(0x100_0002 + 4 * i);
        doc.block_records.add(record).expect("block record is added");
        owners.insert(block_record_handle(i), name);
    }
    owners
}

fn owned_line(handle: u64, owner: Handle) -> EntityType {
    let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    line.common.handle = Handle::new(handle);
    line.common.owner_handle = owner;
    EntityType::Line(line)
}

#[test]
fn adding_entities_to_many_block_records_costs_linear_holder_work() {
    let mut doc = CadDocument::new();
    register_blocks(&mut doc);
    reset_counters();

    for j in 0..ENTITIES {
        let owner = block_record_handle(j % BLOCKS);
        doc.add_entity(owned_line(0x2000_0000 + j, owner))
            .expect("the entity is added");
    }

    let bound = 16 * (ENTITIES + BLOCKS);
    let work = counted_work();
    assert!(
        work <= bound,
        "{work} holder operations for {ENTITIES} adds and {BLOCKS} block records; \
         the bound is {bound}"
    );
    let members = &doc.block_records.get("BLOCK7").expect("BLOCK7").entity_handles;
    assert_eq!(members.len() as u64, ENTITIES / BLOCKS, "each add lands in its block");
}

#[test]
fn reading_entities_with_many_block_records_costs_linear_holder_work() {
    let mut doc = CadDocument::new();
    let owners = register_blocks(&mut doc);
    reset_counters();

    for j in 0..ENTITIES {
        let owner = block_record_handle(j % BLOCKS);
        doc.add_read_entity(&owners, owned_line(0x2000_0000 + j, owner))
            .expect("the entity is read");
    }

    let bound = 16 * (ENTITIES + BLOCKS);
    let work = counted_work();
    assert!(
        work <= bound,
        "{work} holder operations for {ENTITIES} reads and {BLOCKS} block records; \
         the bound is {bound}"
    );
    let members = &doc.block_records.get("BLOCK7").expect("BLOCK7").entity_handles;
    assert_eq!(members.len() as u64, ENTITIES / BLOCKS, "each read lands in its block");
}

#[test]
fn a_handle_changed_through_a_mutable_entry_is_seen_by_the_next_check() {
    let mut doc = CadDocument::new();
    let mut layer = Layer::new("HOLDER-TEST");
    layer.handle = Handle::new(0x3000);
    doc.layers.add(layer).expect("layer is added");
    let line = |handle: u64| {
        let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
        line.common.handle = Handle::new(handle);
        EntityType::Line(line)
    };

    assert!(doc.add_entity(line(0x3000)).is_err(), "0x3000 is held by the layer");

    // A change through a mutable entry must not leave a stale index behind.
    doc.layers
        .get_mut("HOLDER-TEST")
        .expect("layer exists")
        .handle = Handle::new(0x3001);
    assert!(doc.add_entity(line(0x3000)).is_ok(), "0x3000 is free again");
    assert!(doc.add_entity(line(0x3001)).is_err(), "0x3001 is held now");
}
