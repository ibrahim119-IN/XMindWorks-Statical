//! Object record CRC-16 checks on the AutoCAD-made DWG fixtures: a file that has
//! not been damaged must read without any CRC warning.

use std::io::Cursor;
use std::path::Path;

use opencadcodec::io::dwg::dwg_reader::DwgReader;

const FIXTURES: &[&str] = &[
    "tests/anonymous-names.dwg",
    "tests/datatable/point_object_id.dwg",
    "tests/fixtures/dynamic-blocks/lookup.dwg",
    "tests/fixtures/dynamic-blocks/point.dwg",
    "tests/fixtures/dynamic-blocks/polar.dwg",
    "tests/fixtures/dynamic-blocks/xy.dwg",
    "tests/mpolygon-fixture.dwg",
];

#[test]
fn unmodified_autocad_fixtures_report_no_crc_mismatch() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for relative in FIXTURES {
        let bytes = std::fs::read(root.join(relative)).expect("fixture is in the repository");
        let mut reader = DwgReader::from_stream(Cursor::new(bytes));
        let document = reader.read().expect("a fixture reads");
        let crc_notes: Vec<String> = document
            .notifications
            .iter()
            .filter(|note| note.message.contains("CRC-16"))
            .map(|note| note.message.clone())
            .collect();
        assert!(crc_notes.is_empty(), "{relative}: {crc_notes:?}");
    }
}
