//! A DWG save adds a layer that an entity uses but the layer table lacks, so the
//! entity keeps its layer name instead of being written on layer 0.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter};

fn line_on(layer: &str) -> EntityType {
    let mut line = Line::new();
    line.start = Vector3::new(0.0, 0.0, 0.0);
    line.end = Vector3::new(10.0, 0.0, 0.0);
    line.common.layer = layer.to_string();
    EntityType::Line(line)
}

#[test]
fn a_line_on_a_layer_missing_from_the_table_keeps_its_layer_after_a_save() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1018, DxfVersion::AC1027] {
        let mut document = CadDocument::with_version(version);
        document
            .add_entity(line_on("Missing"))
            .expect("the drawing takes the line");

        let bytes = DwgWriter::write_to_vec(&document).expect("the drawing saves to DWG");
        let reopened = DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("the DWG reads back");

        let layer = reopened
            .entities()
            .find_map(|entity| match entity {
                EntityType::Line(line) => Some(line.common.layer.clone()),
                _ => None,
            })
            .expect("the drawing holds the line");
        assert_eq!(
            layer, "Missing",
            "{version:?}: the line moved off its layer"
        );
        assert!(
            reopened.layers.contains("Missing"),
            "{version:?}: the layer is not in the reopened table"
        );
        assert_eq!(
            DwgWriter::entity_layers_added_on_save(&document),
            vec!["Missing".to_string()],
            "{version:?}: the save reports the layer it adds"
        );
    }
}
