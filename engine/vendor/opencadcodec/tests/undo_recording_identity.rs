//! Undo recording follows the document, not its memory address. A recorder begun
//! on a document keeps recording after the document moves, a copy never records
//! into the live recording, a structure swap keeps the live recording, and the
//! registry holds a recorder only weakly, so its owner alone keeps it alive.

use std::sync::Arc;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::CadDocument;

fn a_line(x: f64) -> EntityType {
    EntityType::Line(Line::from_coords(x, 0.0, 0.0, x + 1.0, 0.0, 0.0))
}

#[test]
fn a_moved_document_keeps_recording_its_edits() {
    let mut doc = CadDocument::new();
    let recorder = doc.begin_entity_change_recording();
    let mut moved = doc;
    let new_handle = moved.add_entity(a_line(0.0)).expect("LINE is added");
    let images = recorder.take_before_images();
    assert_eq!(images.len(), 1, "the moved document's edit is recorded");
    assert_eq!(images[0].0, new_handle);
    assert!(images[0].1.is_none(), "the LINE did not exist before the edit");
    moved.end_entity_change_recording();
}

#[test]
fn a_clone_made_during_recording_records_nothing() {
    let mut doc = CadDocument::new();
    let recorder = doc.begin_entity_change_recording();
    let mut copy = doc.clone();
    copy.add_entity(a_line(0.0)).expect("LINE is added");
    assert!(recorder.take_before_images().is_empty());
    doc.end_entity_change_recording();
}

#[test]
fn a_structure_swap_keeps_the_live_recording() {
    let mut doc = CadDocument::new();
    let recorder = doc.begin_entity_change_recording();
    let snapshot = doc.snapshot_structure();
    let _displaced = doc.swap_structure(snapshot);
    let new_handle = doc.add_entity(a_line(0.0)).expect("LINE is added");
    let images = recorder.take_before_images();
    assert_eq!(images.len(), 1, "the live document still records after the swap");
    assert_eq!(images[0].0, new_handle);
    doc.end_entity_change_recording();
}

#[test]
fn a_new_document_does_not_record_into_an_earlier_recording() {
    let mut first = CadDocument::new();
    let recorder = first.begin_entity_change_recording();
    let mut second = CadDocument::new();
    second.add_entity(a_line(0.0)).expect("LINE is added");
    assert!(recorder.take_before_images().is_empty());
    first.end_entity_change_recording();
}

#[test]
fn the_registry_does_not_keep_a_recorder_alive() {
    let mut doc = CadDocument::new();
    let recorder = doc.begin_entity_change_recording();
    let released = Arc::downgrade(&recorder);
    drop(recorder);
    assert!(released.upgrade().is_none(), "the recorder lives only as long as its owner");
    doc.end_entity_change_recording();
}
