//! `add_entity` and `add_paper_space_entity` refuse a non-null handle that a
//! live entity, object or table record already holds, and leave the document
//! unchanged. A BLOCK or BLOCKEND marker may take the handle its own block
//! record names for it while no entity holds that handle.

use opencadcodec::entities::{Block, BlockEnd, EntityType, Line, Text};
use opencadcodec::objects::{Dictionary, ObjectType};
use opencadcodec::tables::{BlockRecord, Layer};
use opencadcodec::types::{Handle, Vector3};
use opencadcodec::CadDocument;

fn line_with_handle(handle: u64) -> EntityType {
    let mut line = Line::from_coords(0.0, 0.0, 0.0, 1.0, 0.0, 0.0);
    line.common.handle = Handle::new(handle);
    EntityType::Line(line)
}

fn model_space_handles(doc: &CadDocument) -> Vec<Handle> {
    doc.block_records
        .get("*Model_Space")
        .expect("*Model_Space exists")
        .entity_handles
        .clone()
}

/// A block record with its marker handles, registered as block creation does.
fn register_block(doc: &mut CadDocument, name: &str, record: u64, begin: u64, end: u64) {
    let mut br = BlockRecord::new(name);
    br.handle = Handle::new(record);
    br.block_entity_handle = Handle::new(begin);
    br.block_end_handle = Handle::new(end);
    doc.block_records.add(br).expect("register block record");
}

#[test]
fn text_continuation_duplicate_is_refused_and_the_first_text_is_kept() {
    let mut doc = CadDocument::new();
    let mut first = Text::with_value("AAA", Vector3::new(1.0, 2.0, 0.0));
    first.common.handle = Handle::new(0x6F);
    doc.add_entity(EntityType::Text(first)).expect("first TEXT is added");

    // The continuation clone that kept the first TEXT's handle.
    let mut copy = Text::with_value("BBB", Vector3::new(1.0, 1.0, 0.0));
    copy.common.handle = Handle::new(0x6F);
    let error = doc
        .add_entity(EntityType::Text(copy))
        .expect_err("a second TEXT with the same handle is refused");
    let message = error.to_string();
    assert!(message.contains("6F"), "the message names the handle: {message}");
    assert!(message.contains("already in use"), "{message}");

    assert_eq!(doc.entities().count(), 1, "only the first TEXT is stored");
    match doc.get_entity(Handle::new(0x6F)) {
        Some(EntityType::Text(text)) => assert_eq!(text.value, "AAA"),
        other => panic!("the first TEXT keeps its handle, got {other:?}"),
    }
    assert_eq!(model_space_handles(&doc), vec![Handle::new(0x6F)]);
}

#[test]
fn a_handle_held_by_an_entity_is_refused_and_the_index_keeps_the_first_entity() {
    let mut doc = CadDocument::new();
    doc.add_entity(line_with_handle(0x1000)).expect("first LINE is added");
    doc.add_entity(line_with_handle(0x1001)).expect("second LINE is added");

    let mut again = Line::from_coords(5.0, 5.0, 0.0, 6.0, 6.0, 0.0);
    again.common.handle = Handle::new(0x1000);
    assert!(doc.add_entity(EntityType::Line(again)).is_err());

    assert_eq!(doc.entities().count(), 2);
    match doc.get_entity(Handle::new(0x1000)) {
        Some(EntityType::Line(line)) => assert_eq!(line.start, Vector3::new(0.0, 0.0, 0.0)),
        other => panic!("the first LINE keeps handle 1000, got {other:?}"),
    }
    assert_eq!(
        model_space_handles(&doc),
        vec![Handle::new(0x1000), Handle::new(0x1001)],
        "block membership gains no second copy"
    );
}

#[test]
fn a_handle_held_by_an_object_is_refused_and_the_object_is_unchanged() {
    let mut doc = CadDocument::new();
    let mut dictionary = Dictionary::new();
    dictionary.handle = Handle::new(0x80);
    doc.objects
        .insert(Handle::new(0x80), ObjectType::Dictionary(dictionary));
    let objects_before = doc.objects.len();

    assert!(doc.add_entity(line_with_handle(0x80)).is_err());

    assert_eq!(doc.objects.len(), objects_before);
    assert!(matches!(
        doc.objects.get(&Handle::new(0x80)),
        Some(ObjectType::Dictionary(_))
    ));
    assert_eq!(doc.entities().count(), 0);
    assert!(model_space_handles(&doc).is_empty());
}

#[test]
fn a_handle_held_by_a_table_record_is_refused() {
    let mut doc = CadDocument::new();
    let mut layer = Layer::new("WALLS");
    layer.handle = Handle::new(0x30);
    doc.layers.add(layer).expect("layer is added");

    assert!(doc.add_entity(line_with_handle(0x30)).is_err());
    assert_eq!(doc.entities().count(), 0);
    assert!(model_space_handles(&doc).is_empty());
}

#[test]
fn a_block_marker_takes_the_handles_its_own_record_names() {
    let mut doc = CadDocument::new();
    register_block(&mut doc, "Desk", 0x40, 0x41, 0x42);

    let mut block = Block::new("Desk", Vector3::ZERO);
    block.common.handle = Handle::new(0x41);
    block.common.owner_handle = Handle::new(0x40);
    doc.add_entity(EntityType::Block(block))
        .expect("the BLOCK marker takes the handle its record names");

    let mut end = BlockEnd::new();
    end.common.handle = Handle::new(0x42);
    end.common.owner_handle = Handle::new(0x40);
    doc.add_entity(EntityType::BlockEnd(end))
        .expect("the BLOCKEND marker takes the handle its record names");

    assert!(matches!(
        doc.get_entity(Handle::new(0x41)),
        Some(EntityType::Block(_))
    ));
    assert!(matches!(
        doc.get_entity(Handle::new(0x42)),
        Some(EntityType::BlockEnd(_))
    ));
}

#[test]
fn a_block_marker_is_refused_when_an_entity_already_holds_its_handle() {
    let mut doc = CadDocument::new();
    register_block(&mut doc, "Desk", 0x1040, 0x1041, 0x1042);
    doc.add_entity(line_with_handle(0x1043)).expect("LINE is added");

    // A LINE holds 1043 first, so the marker with that handle is refused.
    let mut block = Block::new("Desk", Vector3::ZERO);
    block.common.handle = Handle::new(0x1043);
    block.common.owner_handle = Handle::new(0x1040);
    assert!(doc.add_entity(EntityType::Block(block)).is_err());

    assert!(matches!(
        doc.get_entity(Handle::new(0x1043)),
        Some(EntityType::Line(_))
    ));
    assert_eq!(doc.entities().count(), 1);

    // A LINE may not take the handle the record names for its BLOCK marker.
    assert!(doc.add_entity(line_with_handle(0x1041)).is_err());
}

#[test]
fn a_block_marker_routed_to_another_record_is_refused() {
    let mut doc = CadDocument::new();
    register_block(&mut doc, "Desk", 0x40, 0x41, 0x42);

    // The marker names the Desk record's handle, but its owner is *Model_Space.
    let model_space = doc
        .block_records
        .get("*Model_Space")
        .expect("*Model_Space exists")
        .handle;
    let mut block = Block::new("Desk", Vector3::ZERO);
    block.common.handle = Handle::new(0x41);
    block.common.owner_handle = model_space;
    assert!(doc.add_entity(EntityType::Block(block)).is_err());
    assert!(doc.get_entity(Handle::new(0x41)).is_none());
}

#[test]
fn paper_space_add_refuses_a_held_handle_and_leaves_membership_unchanged() {
    let mut doc = CadDocument::new();
    doc.add_entity(line_with_handle(0x50)).expect("LINE is added");
    let paper_before = doc
        .block_records
        .get("*Paper_Space")
        .expect("*Paper_Space exists")
        .entity_handles
        .clone();

    let mut again = Line::from_coords(0.0, 0.0, 0.0, 2.0, 2.0, 0.0);
    again.common.handle = Handle::new(0x50);
    assert!(doc.add_paper_space_entity(EntityType::Line(again)).is_err());

    assert_eq!(doc.entities().count(), 1);
    assert_eq!(
        doc.block_records
            .get("*Paper_Space")
            .expect("*Paper_Space exists")
            .entity_handles,
        paper_before
    );
}

#[test]
fn a_refused_add_leaves_the_document_unchanged() {
    let mut doc = CadDocument::new();
    doc.add_entity(line_with_handle(0x60)).expect("LINE is added");
    let entities_before = doc.entities().count();
    let model_before = model_space_handles(&doc);
    let objects_before = doc.objects.len();
    let layers_before = doc.layers.len();

    let mut layer = Layer::new("TAKEN");
    layer.handle = Handle::new(0x61);
    doc.layers.add(layer).expect("layer is added");
    assert!(doc.add_entity(line_with_handle(0x60)).is_err());
    assert!(doc.add_entity(line_with_handle(0x61)).is_err());

    assert_eq!(doc.entities().count(), entities_before);
    assert_eq!(model_space_handles(&doc), model_before);
    assert_eq!(doc.objects.len(), objects_before);
    assert_eq!(doc.layers.len(), layers_before + 1, "only the layer was added");
}
