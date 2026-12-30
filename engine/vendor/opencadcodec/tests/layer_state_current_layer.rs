use opencadcodec::tables::Layer;
use opencadcodec::CadDocument;

fn add_layer(document: &mut CadDocument, name: &str) -> opencadcodec::Handle {
    let mut layer = Layer::new(name);
    layer.handle = document.allocate_handle();
    let handle = layer.handle;
    let _ = document.layers.add(layer);
    handle
}

#[test]
fn a_restore_leaves_the_current_layer_on_and_thawed() {
    let mut document = CadDocument::new();
    add_layer(&mut document, "Walls");
    let doors = add_layer(&mut document, "Doors");
    document.header.current_layer_name = "Doors".to_string();
    document.header.current_layer_handle = doors;
    document.layers.get_mut("Doors").unwrap().freeze();
    document.capture_layer_state("Saved", "");
    document.layers.get_mut("Doors").unwrap().thaw();

    let restored = document.restore_layer_state("Saved");

    assert!(restored.is_some());
    assert!(
        !document.layers.get("Doors").unwrap().is_frozen(),
        "the layer that stays current is not frozen by the restore"
    );
    assert_eq!(document.header.current_layer_name, "Doors");
}

#[test]
fn a_restore_still_freezes_a_layer_that_is_not_current() {
    let mut document = CadDocument::new();
    add_layer(&mut document, "Walls");
    let doors = add_layer(&mut document, "Doors");
    document.header.current_layer_name = "Doors".to_string();
    document.header.current_layer_handle = doors;
    document.layers.get_mut("Walls").unwrap().freeze();
    document.capture_layer_state("Saved", "");
    document.layers.get_mut("Walls").unwrap().thaw();

    let _ = document.restore_layer_state("Saved");

    assert!(document.layers.get("Walls").unwrap().is_frozen());
}
