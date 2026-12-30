//! R-E item 2: a dimension's baked `*D` block is removed with it. A grip edit
//! removes the block inside the grip's own undo step, an erase removes it with
//! the dimension, and one undo brings the block record and its sub-entities
//! back. Esc during a grip drag leaves the drawing untouched. Driven through the
//! app's pointer messages, the grip owner functions and the ERASE command.

use crate::app::{Message, OpenCADStudio};
use crate::scene::pick::grip::GripEdit;
use codec::entities::DimensionLinear;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

const VIEW: (f32, f32) = (800.0, 600.0);

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VIEW;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app
}

/// A horizontal linear dimension from (0, 0) to (10, 0), with its baked block.
fn baked_linear_dimension(app: &mut OpenCADStudio) -> Handle {
    let i = app.active_tab;
    let mut dim = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 0.0, 0.0));
    dim.definition_point = Vector3::new(0.0, 5.0, 0.0);
    dim.base.text_middle_point = Vector3::new(5.0, 5.0, 0.0);
    let handle =
        app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(codec::entities::Dimension::Linear(
                dim,
            )));
    crate::modules::draw::modify::explode::bake_dimension_blocks(&mut app.tabs[i].scene.document);
    handle
}

fn block_name(app: &OpenCADStudio, handle: Handle) -> String {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Dimension(dimension)) => dimension.base().block_name.clone(),
        other => panic!("not a dimension: {other:?}"),
    }
}

fn block_record_exists(app: &OpenCADStudio, name: &str) -> bool {
    app.tabs[app.active_tab]
        .scene
        .document
        .block_records
        .get(name)
        .is_some()
}

/// Start a grip drag of the linear dimension's text grip (grip 3).
fn start_text_grip(app: &mut OpenCADStudio, dimension: Handle) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[dimension]);
    app.refresh_selected_grips();
    app.tabs[i].active_grip = Some(GripEdit::single(
        dimension,
        3,
        false,
        DVec3::new(5.0, 5.0, 0.0),
    ));
}

fn screen_of(app: &OpenCADStudio, world: DVec3) -> iced::Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(
            world,
            iced::Rectangle::with_size(iced::Size::new(VIEW.0, VIEW.1)),
        )
        .expect("the point projects into the viewport");
    iced::Point::new(p.x, p.y)
}

fn drag_grip_to(app: &mut OpenCADStudio, world: DVec3) {
    let _ = app.update(Message::ViewportMove(screen_of(app, world)));
}

/// The drawing by content: every table, object and entity, block sub-entities
/// included, looked up by handle. The raw storage order of the entity list is
/// not compared, since undo re-inserts a restored entity at the end of it.
fn same_drawing(now: &codec::CadDocument, before: &codec::CadDocument) -> bool {
    let mut handles: Vec<Handle> = Vec::new();
    for doc in [now, before] {
        handles.extend(doc.entities().map(|entity| entity.common().handle));
        for record in doc.block_records.iter() {
            handles.push(record.block_entity_handle);
            handles.push(record.block_end_handle);
            handles.extend(record.entity_handles.iter().copied());
        }
    }
    handles.sort();
    handles.dedup();
    handles
        .iter()
        .all(|handle| now.get_entity(*handle) == before.get_entity(*handle))
        && now.header == before.header
        && now.block_records == before.block_records
        && now.layers == before.layers
        && now.text_styles == before.text_styles
        && now.dim_styles == before.dim_styles
        && now.line_types == before.line_types
        && now.app_ids == before.app_ids
        && now.views == before.views
        && now.vports == before.vports
        && now.ucss == before.ucss
        && now.objects == before.objects
}

#[test]
fn grip_drag_of_a_baked_dimension_commits_and_one_undo_restores_its_block() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let dimension = baked_linear_dimension(&mut app);
    let block = block_name(&app, dimension);
    assert!(block.starts_with("*D"), "the dimension is baked: {block}");
    assert!(block_record_exists(&app, &block));
    let before = app.tabs[i].scene.document.clone();

    start_text_grip(&mut app, dimension);
    drag_grip_to(&mut app, DVec3::new(5.0, 9.0, 0.0));
    let _ = app.commit_active_grip_edit();

    assert!(
        !block_record_exists(&app, &block),
        "the committed grip removes the dimension's block"
    );
    assert_eq!(block_name(&app, dimension), "", "the reference is cleared");

    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        same_drawing(&app.tabs[i].scene.document, &before),
        "one undo restores the grip-edited dimension and its block exactly"
    );
    assert!(block_record_exists(&app, &block));
}

#[test]
fn escape_during_a_dimension_grip_drag_leaves_the_drawing_identical() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let dimension = baked_linear_dimension(&mut app);
    let block = block_name(&app, dimension);
    let before = app.tabs[i].scene.document.clone();

    start_text_grip(&mut app, dimension);
    drag_grip_to(&mut app, DVec3::new(5.0, 9.0, 0.0));
    assert!(app.cancel_active_grip_edit(), "the drag was active");

    assert!(
        same_drawing(&app.tabs[i].scene.document, &before),
        "Esc restores the dimension, its reference and its block"
    );
    assert_eq!(block_name(&app, dimension), block);
    assert!(block_record_exists(&app, &block));
}

#[test]
fn erasing_a_baked_dimension_removes_its_block_and_one_undo_restores_it() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let dimension = baked_linear_dimension(&mut app);
    let block = block_name(&app, dimension);
    let before = app.tabs[i].scene.document.clone();
    app.tabs[i].scene.select_entities(&[dimension]);

    app.automation_op(r#"{"op":"run","cmd":"ERASE"}"#);
    assert!(
        app.tabs[i].scene.document.get_entity(dimension).is_none(),
        "the dimension is erased"
    );
    assert!(
        !block_record_exists(&app, &block),
        "erasing the dimension removes its anonymous block"
    );

    app.automation_op(r#"{"op":"undo"}"#);
    assert!(
        same_drawing(&app.tabs[i].scene.document, &before),
        "one undo restores the dimension and its block"
    );
}
