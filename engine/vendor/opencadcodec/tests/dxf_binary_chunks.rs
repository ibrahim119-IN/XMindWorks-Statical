//! A binary payload longer than one DXF group is written as consecutive groups
//! of the same code. Read back, the groups are one value again.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::xdata::{ExtendedDataRecord, XDataValue};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

const PAYLOAD_LEN: usize = 300;

fn payload() -> Vec<u8> {
    (0..PAYLOAD_LEN).map(|i| (i * 7 % 256) as u8).collect()
}

fn document() -> CadDocument {
    let mut document = CadDocument::new();
    let mut line = Line::new();
    let mut record = ExtendedDataRecord::new("TESTAPP");
    record.add_value(XDataValue::BinaryData(payload()));
    line.common.extended_data.add_record(record);
    document
        .add_entity(EntityType::Line(line))
        .expect("line is added");
    document
}

fn binary_values_read_back(bytes: Vec<u8>) -> Vec<Vec<u8>> {
    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");
    read.entities()
        .flat_map(|entity| match entity {
            EntityType::Line(line) => line
                .common
                .extended_data
                .records()
                .iter()
                .flat_map(|record| record.values.iter())
                .filter_map(|value| match value {
                    XDataValue::BinaryData(bytes) => Some(bytes.clone()),
                    _ => None,
                })
                .collect::<Vec<_>>(),
            _ => Vec::new(),
        })
        .collect()
}

#[test]
fn long_xdata_binary_is_written_in_short_groups_and_read_as_one_value() {
    let document = document();
    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let text = String::from_utf8_lossy(&bytes);

    assert!(
        text.lines().all(|line| line.len() <= 255),
        "no group line may exceed 255 characters"
    );
    assert_eq!(binary_values_read_back(bytes), vec![payload()]);
}

#[test]
fn long_xdata_binary_round_trips_in_the_binary_format() {
    let document = document();
    let bytes = DxfWriter::new_binary(&document)
        .write_to_vec()
        .expect("write binary DXF");
    assert_eq!(binary_values_read_back(bytes), vec![payload()]);
}
