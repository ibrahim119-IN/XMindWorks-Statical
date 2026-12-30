//! A tolerant read (RECOVER) drops a record it cannot read, lists it with its handle,
//! type and reason, and reads the rest of the drawing. A strict read refuses the same
//! file, as OPEN always has.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{
    CadDocument, DwgReadOptions, DwgReader, DwgWriter, DxfReader, DxfReaderConfiguration,
    ReadOutcome,
};

/// Three LINEs. The middle one has a group code that is not a number where its start
/// point's code should be, so the record cannot be read.
const DXF_WITH_ONE_BAD_ENTITY: &str = "  0
SECTION
  2
ENTITIES
  0
LINE
  5
10
  8
0
  10
0.0
  20
0.0
  11
10.0
  21
0.0
  0
LINE
  5
11
  8
0
  1x
0.0
  20
0.0
  11
10.0
  21
0.0
  0
LINE
  5
12
  8
0
  10
5.0
  20
5.0
  11
15.0
  21
5.0
  0
ENDSEC
  0
EOF
";

fn read_tolerant(text: &str) -> ReadOutcome {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("the DXF text opens")
        .with_configuration(DxfReaderConfiguration {
            failsafe: true,
            ..Default::default()
        })
        .read_with_stats()
        .expect("a tolerant read reads the drawing")
}

#[test]
fn a_tolerant_dxf_read_drops_the_bad_entity_and_lists_it() {
    let outcome = read_tolerant(DXF_WITH_ONE_BAD_ENTITY);

    let lines: Vec<u64> = outcome
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some(line.common.handle.value()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "the two good LINEs are read: {lines:?}");
    assert!(!lines.contains(&0x11), "the bad LINE is not read");

    let dropped = &outcome.stats.dropped_records;
    assert_eq!(
        dropped.len(),
        1,
        "exactly one record is dropped: {dropped:?}"
    );
    assert_eq!(dropped[0].handle, Some(0x11), "the dropped record's handle");
    assert_eq!(dropped[0].record_type, "LINE", "the dropped record's type");
    assert!(
        dropped[0].reason.contains("Invalid DXF code"),
        "the reason names the bad group code: {}",
        dropped[0].reason
    );
    assert_eq!(
        outcome.stats.skipped_source_records, 1,
        "a dropped record is a skipped source record"
    );
}

fn line_handles(document: &CadDocument) -> Vec<u64> {
    document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some(line.common.handle.value()),
            _ => None,
        })
        .collect()
}

fn read_tolerant_dwg(bytes: &[u8]) -> ReadOutcome {
    let mut reader = DwgReader::from_stream(Cursor::new(bytes.to_vec()));
    reader.options = DwgReadOptions::failsafe();
    reader
        .read_with_stats()
        .expect("a tolerant DWG read reads the drawing")
}

#[test]
fn a_tolerant_dwg_read_drops_one_corrupt_object_record_and_keeps_the_rest() {
    let mut document = CadDocument::with_version(DxfVersion::AC1015);
    for x in [0.0, 20.0, 40.0] {
        document
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + 5.0, 5.0, 0.0),
            )))
            .expect("the drawing takes the line");
    }
    let bytes = DwgWriter::write_to_vec(&document).expect("the drawing saves to DWG");

    let clean = read_tolerant_dwg(&bytes);
    assert!(
        clean.stats.dropped_records.is_empty(),
        "a clean file drops nothing"
    );
    let clean_lines = line_handles(&clean.document);
    assert_eq!(clean_lines.len(), 3, "the saved lines read back");

    // Change one byte of the AcDbObjects section until a change drops exactly one record,
    // and that record is one of the lines. The section's first bytes hold the object
    // records, and a changed byte inside a record fails that record's CRC-16.
    let locators = DwgReader::from_stream(Cursor::new(bytes.clone()))
        .read_file_header()
        .expect("the saved header reads")
        .section_locators;
    let (objects_at, objects_size) = *locators
        .get("AcDb:AcDbObjects")
        .expect("the AcDbObjects section is located");
    let objects_at = objects_at as usize;
    let search_end = objects_at + objects_size as usize;
    let mut found = None;
    for at in objects_at..search_end {
        let mut patched = bytes.clone();
        patched[at] ^= 0xFF;
        let outcome = read_tolerant_dwg(&patched);
        let dropped = &outcome.stats.dropped_records;
        if dropped.len() == 1
            && dropped[0]
                .handle
                .is_some_and(|handle| clean_lines.contains(&handle))
        {
            found = Some((at, outcome));
            break;
        }
    }
    let (_, damaged) = found.expect("a byte of a LINE record drops that one record");

    let dropped = &damaged.stats.dropped_records;
    assert_eq!(
        dropped.len(),
        1,
        "exactly one record is dropped: {dropped:?}"
    );
    assert!(!dropped[0].reason.is_empty(), "the drop states its reason");
    let lines = line_handles(&damaged.document);
    assert_eq!(
        lines.len(),
        2,
        "the other two lines are read; the dropped line is missing: {dropped:?}"
    );
}

#[test]
fn a_strict_dxf_read_still_refuses_the_bad_entity() {
    let result = DxfReader::from_reader(Cursor::new(DXF_WITH_ONE_BAD_ENTITY.as_bytes().to_vec()))
        .expect("the DXF text opens")
        .read_with_stats();
    assert!(
        result.is_err(),
        "a strict read refuses a record it cannot read"
    );
}
