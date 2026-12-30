//! A file may repeat a handle. The read keeps the first record's handle, gives
//! the repeated entity a fresh one, and reports the remap, so both entities
//! survive the read.

use std::io::Cursor;

use opencadcodec::entities::EntityType;
use opencadcodec::types::Vector3;
use opencadcodec::DxfReader;

const TWO_LINES_SHARING_HANDLE_6F: &str = "0\nSECTION\n2\nENTITIES\n\
0\nLINE\n5\n6F\n8\n0\n10\n1\n20\n2\n30\n0\n11\n3\n21\n4\n31\n0\n\
0\nLINE\n5\n6F\n8\n0\n10\n9\n20\n9\n30\n0\n11\n8\n21\n8\n31\n0\n\
0\nENDSEC\n0\nEOF\n";

#[test]
fn a_repeated_handle_in_a_file_keeps_both_entities_and_reports_the_remap() {
    let doc = DxfReader::from_reader(Cursor::new(TWO_LINES_SHARING_HANDLE_6F.as_bytes().to_vec()))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");

    let lines: Vec<(u64, Vector3)> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some((line.common.handle.value(), line.start)),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "both LINE records must survive the read");

    let first = lines
        .iter()
        .find(|(_, start)| start.x == 1.0)
        .expect("the first record is read");
    let second = lines
        .iter()
        .find(|(_, start)| start.x == 9.0)
        .expect("the repeated record is read");
    assert_eq!(first.0, 0x6F, "the first record keeps its handle");
    assert_ne!(second.0, 0x6F, "the repeated record takes a fresh handle");

    assert!(
        doc.notifications
            .iter()
            .any(|n| n.message.contains("6F") && n.message.contains("already in use")),
        "the remap must be reported"
    );
}
