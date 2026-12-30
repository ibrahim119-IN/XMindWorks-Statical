//! An entity's plot style (named plot style mode) survives a DXF save and
//! reload: its handle into the ACAD_PLOTSTYLENAME dictionary is written as DXF
//! group 390 and read back, with the dictionary entry it names.
#![cfg(not(target_arch = "wasm32"))]

use codec::entities::Line;
use codec::objects::ObjectType;
use codec::types::Vector3;
use codec::EntityType;
use OpenCADStudio::scene::Scene;

#[test]
fn entity_plot_style_survives_a_dxf_round_trip() {
    let mut scene = Scene::new();
    // A new drawing carries the ACAD_PLOTSTYLENAME dictionary, with Normal.
    let style = scene.document.allocate_handle();
    // Each named style is a placeholder object the dictionary points at.
    let mut placeholder = codec::objects::PlaceHolder::new();
    placeholder.handle = style;
    placeholder.owner = scene.document.header.acad_plotstylename_dict_handle;
    scene.document.objects.insert(style, ObjectType::PlaceHolder(placeholder));
    let dictionary = scene.document.header.acad_plotstylename_dict_handle;
    match scene.document.objects.get_mut(&dictionary) {
        Some(ObjectType::DictionaryWithDefault(dict)) => {
            dict.entries.push(("T6RED".into(), style))
        }
        Some(ObjectType::Dictionary(dict)) => dict.entries.push(("T6RED".into(), style)),
        _ => panic!("a new drawing has no ACAD_PLOTSTYLENAME dictionary"),
    }

    scene.set_current_layout("Model".into());
    let mut line = Line::new();
    line.start = Vector3::new(0.0, 0.0, 0.0);
    line.end = Vector3::new(10.0, 0.0, 0.0);
    let handle = scene.add_entity(EntityType::Line(line));
    // The layer's own style (ByLayer entities take it).
    if let Some(layer) = scene.document.layers.get_mut("0") {
        layer.plotstyle_handle = style;
    }
    if let Some(entity) = scene.document.get_entity_mut(handle) {
        entity.common_mut().plotstyle_handle = Some(style);
    }

    let bytes = OpenCADStudio::io::save_to_bytes(
        &scene.document,
        "dxf",
        codec::DxfVersion::AC1027,
    )
    .expect("save DXF");
    let reloaded = OpenCADStudio::io::load_bytes("t6l1-plotstyle.dxf", bytes).expect("reload");

    let entity = reloaded
        .get_entity(handle)
        .expect("the line keeps its handle");
    assert_eq!(
        reloaded.layers.get("0").map(|layer| layer.plotstyle_handle),
        Some(style),
        "the layer keeps its plot style (group 390 on the LAYER record)"
    );
    assert_eq!(
        entity.common().plotstyle_handle,
        Some(style),
        "group 390 must carry the plot style handle"
    );
    let entries = match reloaded
        .objects
        .get(&reloaded.header.acad_plotstylename_dict_handle)
    {
        Some(ObjectType::Dictionary(dict)) => dict.entries.clone(),
        Some(ObjectType::DictionaryWithDefault(dict)) => dict.entries.clone(),
        _ => panic!("the reloaded drawing has no ACAD_PLOTSTYLENAME dictionary"),
    };
    assert!(
        entries.iter().any(|(name, h)| name == "T6RED" && *h == style),
        "the dictionary keeps the T6RED entry: {entries:?}"
    );
}
