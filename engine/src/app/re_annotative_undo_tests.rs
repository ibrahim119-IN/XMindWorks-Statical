//! R-E item 1: MOVE, ROTATE and SCALE of an annotative object change every
//! annotation-scale representation. One undo must restore all of them, redo must
//! reapply them, and a scale switch after undo must show the original placement.
//! Driven through the real command driver and the undo owner.

use codec::entities::{Insert, Text};
use codec::objects::ObjectContextData;
use codec::types::Vector3;
use codec::{EntityType, Handle};

use crate::app::OpenCADStudio;
use crate::scene::annotative;

const BLOCK: &str = "RE_ANNO_BLOCK";

#[derive(Clone, Copy)]
enum Kind {
    Text,
    BlockReference,
}

fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    for token in tokens {
        let task = app.feed_active_cmd(token);
        app.drive_headless_task(task).unwrap();
    }
}

/// A model-space annotative TEXT or block reference at (10, 10) with its
/// displayed 1:1 and alternate 1:2 representations.
fn annotative_object(app: &mut OpenCADStudio, kind: Kind) -> Handle {
    let i = app.active_tab;
    let scene = &mut app.tabs[i].scene;
    let entity = match kind {
        Kind::Text => {
            let mut text = Text::new();
            text.value = "A".into();
            text.height = 10.0;
            text.insertion_point = Vector3::new(10.0, 10.0, 0.0);
            EntityType::Text(text)
        }
        Kind::BlockReference => {
            EntityType::Insert(Insert::new(BLOCK, Vector3::new(10.0, 10.0, 0.0)))
        }
    };
    let handle = scene.add_entity(entity);
    let displayed = scene.scale_handle_ensuring("1:1").expect("1:1 scale");
    let other = scene.scale_handle_ensuring("1:2").expect("1:2 scale");
    assert!(annotative::create_annotation_context(
        &mut scene.document,
        handle,
        displayed
    ));
    assert!(annotative::create_annotation_context(
        &mut scene.document,
        handle,
        other
    ));
    handle
}

/// The base entity and the per-scale context leaves, compared exactly.
fn state(app: &OpenCADStudio, handle: Handle) -> (EntityType, Vec<ObjectContextData>) {
    let doc = &app.tabs[app.active_tab].scene.document;
    let entity = doc.get_entity(handle).cloned().expect("text");
    let leaves = ["1:1", "1:2"]
        .iter()
        .map(|name| {
            let scale = annotative::scale_handle_by_name(doc, name).expect("scale");
            annotative::active_object_context_for_scale(doc, handle, Some(scale))
                .expect("context leaf")
                .clone()
        })
        .collect();
    (entity, leaves)
}

/// Insertion point the drawing shows for `handle` at the named scale.
fn insertion_at(app: &OpenCADStudio, handle: Handle, scale_name: &str) -> (f64, f64) {
    let doc = &app.tabs[app.active_tab].scene.document;
    let scale = annotative::scale_handle_by_name(doc, scale_name).expect("scale");
    let entity = doc.get_entity(handle).expect("object");
    match annotative::entity_for_annotation_context(doc, entity, Some(scale)).as_ref() {
        EntityType::Text(text) => (text.insertion_point.x, text.insertion_point.y),
        EntityType::Insert(insert) => (insert.insert_point.x, insert.insert_point.y),
        other => panic!("not a text or block reference: {other:?}"),
    }
}

fn undo_round_trip(kind: Kind, command: &str, tokens: &[&str]) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let handle = annotative_object(&mut app, kind);
    let i = app.active_tab;
    let before = state(&app, handle);
    let original_at_alternate = insertion_at(&app, handle, "1:2");
    app.tabs[i].scene.select_entities(&[handle]);

    run(&mut app, command, tokens);
    let after = state(&app, handle);
    assert!(before != after, "{command} changed the object");

    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        state(&app, handle) == before,
        "{command}: one undo restores the base entity and every scale representation"
    );

    app.automation_op(r#"{"op":"redo"}"#);
    assert!(
        state(&app, handle) == after,
        "{command}: redo reapplies every scale representation"
    );

    app.automation_op(r#"{"op":"undo"}"#);
    let _ = app.tabs[i].scene.set_annotation_scale_named("1:2");
    assert_eq!(
        insertion_at(&app, handle, "1:2"),
        original_at_alternate,
        "{command}: after undo the 1:2 representation shows its original place"
    );
}

#[test]
fn move_of_an_annotative_text_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::Text, "MOVE", &["0,0", "5,0"]);
}

#[test]
fn rotate_of_an_annotative_text_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::Text, "ROTATE", &["0,0", "30"]);
}

#[test]
fn scale_of_an_annotative_text_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::Text, "SCALE", &["0,0", "2"]);
}

#[test]
fn move_of_an_annotative_block_reference_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::BlockReference, "MOVE", &["0,0", "5,0"]);
}

#[test]
fn rotate_of_an_annotative_block_reference_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::BlockReference, "ROTATE", &["0,0", "30"]);
}

#[test]
fn scale_of_an_annotative_block_reference_undoes_and_redoes_every_scale() {
    undo_round_trip(Kind::BlockReference, "SCALE", &["0,0", "2"]);
}
