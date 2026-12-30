//! Text that contains carets must read back exactly. A caret followed by a
//! space is user text too, and the reader drops that space.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Text};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

const CARET_TEXTS: [&str; 6] = ["x^ 2", "x^", "a^^b", "x^Cb", "^ ", "^J literal"];

fn document_with_texts() -> CadDocument {
    let mut document = CadDocument::new();
    for value in CARET_TEXTS {
        let mut text = Text::new();
        text.value = value.to_string();
        document
            .add_entity(EntityType::Text(text))
            .expect("text is added");
    }
    document
}

#[test]
fn caret_text_round_trips_through_dxf() {
    let document = document_with_texts();
    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");

    let mut values: Vec<String> = read
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) => Some(text.value.clone()),
            _ => None,
        })
        .collect();
    let mut expected: Vec<String> = CARET_TEXTS.iter().map(|s| s.to_string()).collect();
    values.sort();
    expected.sort();
    assert_eq!(values, expected);
}
