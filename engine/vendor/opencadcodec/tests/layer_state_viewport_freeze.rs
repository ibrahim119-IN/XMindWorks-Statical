//! L1-016: a layer state that holds the current viewport saves that viewport's layer freezes and
//! restores them, so a restore brings back the freezes a layout had.

use opencadcodec::entities::{EntityType, Viewport};
use opencadcodec::tables::Layer;
use opencadcodec::{CadDocument, Handle, LayerStateMask};

fn add_layer(document: &mut CadDocument, name: &str) -> Handle {
    let mut layer = Layer::new(name);
    layer.handle = document.allocate_handle();
    let handle = layer.handle;
    let _ = document.layers.add(layer);
    handle
}

fn add_viewport(document: &mut CadDocument) -> Handle {
    document
        .add_entity(EntityType::Viewport(Viewport::new()))
        .expect("the drawing takes the viewport")
}

fn set_viewport_freeze(document: &mut CadDocument, viewport: Handle, layer: Handle, frozen: bool) {
    match document.get_entity_mut(viewport) {
        Some(EntityType::Viewport(vp)) if frozen => vp.freeze_layer(layer),
        Some(EntityType::Viewport(vp)) => vp.thaw_layer(layer),
        _ => panic!("the drawing has no viewport {viewport:?}"),
    }
}

fn is_frozen_in_viewport(document: &CadDocument, viewport: Handle, layer: Handle) -> bool {
    match document.get_entity(viewport) {
        Some(EntityType::Viewport(vp)) => vp.frozen_layers.contains(&layer),
        _ => panic!("the drawing has no viewport {viewport:?}"),
    }
}

/// A drawing whose current layer is Doors, with Walls as the layer the viewport freezes.
fn drawing_with_viewport() -> (CadDocument, Handle, Handle) {
    let mut document = CadDocument::new();
    add_layer(&mut document, "Walls");
    let doors = add_layer(&mut document, "Doors");
    document.header.current_layer_name = "Doors".to_string();
    document.header.current_layer_handle = doors;
    let walls = document.layers.get("Walls").expect("Walls").handle;
    let viewport = add_viewport(&mut document);
    (document, viewport, walls)
}

#[test]
fn a_restore_with_the_current_viewport_freezes_the_layer_in_that_viewport_again() {
    let (mut document, viewport, walls) = drawing_with_viewport();
    set_viewport_freeze(&mut document, viewport, walls, true);
    document.capture_layer_state_in_viewport("Saved", "", Some(viewport));
    set_viewport_freeze(&mut document, viewport, walls, false);
    assert!(!is_frozen_in_viewport(&document, viewport, walls));

    let restored = document.restore_layer_state_in_viewport("Saved", Some(viewport));

    assert!(restored.is_some());
    assert!(
        document
            .layer_state("Saved")
            .is_some_and(|state| state.mask.contains(LayerStateMask::CURRENT_VIEWPORT)),
        "the state holds the current viewport"
    );
    assert!(
        is_frozen_in_viewport(&document, viewport, walls),
        "the viewport freezes Walls again"
    );
}

#[test]
fn a_restore_never_freezes_the_current_layer_in_the_viewport() {
    let (mut document, viewport, _walls) = drawing_with_viewport();
    let doors = document.layers.get("Doors").expect("Doors").handle;
    set_viewport_freeze(&mut document, viewport, doors, true);
    document.capture_layer_state_in_viewport("Saved", "", Some(viewport));
    set_viewport_freeze(&mut document, viewport, doors, false);

    let _ = document.restore_layer_state_in_viewport("Saved", Some(viewport));

    assert!(
        !is_frozen_in_viewport(&document, viewport, doors),
        "the layer that stays current is not frozen in the viewport"
    );
}

#[test]
fn a_state_captured_without_a_viewport_leaves_the_viewport_freezes_alone() {
    let (mut document, viewport, walls) = drawing_with_viewport();
    set_viewport_freeze(&mut document, viewport, walls, true);
    document.capture_layer_state("Saved", "");
    assert!(
        document
            .layer_state("Saved")
            .is_some_and(|state| !state.mask.contains(LayerStateMask::CURRENT_VIEWPORT)),
        "a state with no viewport leaves CURRENT_VIEWPORT out of its mask"
    );
    set_viewport_freeze(&mut document, viewport, walls, false);

    let _ = document.restore_layer_state_in_viewport("Saved", Some(viewport));

    assert!(
        !is_frozen_in_viewport(&document, viewport, walls),
        "a restore of a state with no viewport freezes does not change the viewport"
    );
}
