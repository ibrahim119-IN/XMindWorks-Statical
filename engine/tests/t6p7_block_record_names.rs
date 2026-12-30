//! T6-P7 item 2: a bare anonymous block record ("*U") whose BLOCK begin marker
//! holds a real name (an xref-dependent definition such as
//! "164 - TOP OF ROOF$0$...$0$door") is named by that marker when a DWG is read,
//! as AutoCAD names it. The reader used to rename such a record "*U<n>"; the
//! save then took it for an unused dynamic copy and left it out, so 164-AS-101
//! lost one of its 355 block records with no notice.

use std::io::Cursor;

use codec::entities::{Block, EntityType, Line};
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{BlockRecord, CadDocument, DwgReader, DwgWriter, DxfVersion};
use OpenCADStudio::io::{load_bytes, save_to_bytes};

const MARKER_NAME: &str = "164 - TOP OF ROOF$0$164 - SITE$0$00 8F BASEPLAN$0$door";

/// A drawing whose only block record is bare "*U" with a BLOCK marker named
/// `MARKER_NAME`, and one member tagged as a dynamic block element.
fn xref_dependent_drawing() -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);

    let begin = Block::new(MARKER_NAME, codec::Vector3::new(0.0, 0.0, 0.0));
    let begin_handle = doc
        .add_entity(EntityType::Block(begin))
        .expect("add block marker");

    let member = doc
        .add_entity(EntityType::Line(Line::new()))
        .expect("add member");
    let mut tagged = ExtendedDataRecord::new("AcDbBlockRepETag");
    tagged.add_value(XDataValue::Integer32(0));
    tagged.add_value(XDataValue::Integer32(1));
    let mut xdata = ExtendedData::new();
    xdata.add_record(tagged);
    if let Some(entity) = doc.get_entity_mut(member) {
        entity.common_mut().extended_data = xdata;
    }

    let mut record = BlockRecord::new("*U");
    record.handle = doc.allocate_handle();
    record.flags.anonymous = true;
    record.block_entity_handle = begin_handle;
    record.block_end_handle = doc.allocate_handle();
    record.entity_handles = vec![member];
    doc.block_records.add(record).expect("add block record");
    doc
}

#[test]
fn bare_anonymous_record_takes_its_marker_name_on_read_and_keeps_it_on_save() {
    // The file as AutoCAD writes this definition: header name "*U", marker name
    // the definition's real name. Written without the app's save preparation.
    let bytes = DwgWriter::write_to_vec(&xref_dependent_drawing()).expect("write DWG");
    let read = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read DWG");

    let named = read
        .block_records
        .get(MARKER_NAME)
        .expect("the record takes the name its BLOCK marker gives it");
    assert_eq!(named.entity_handles.len(), 1, "its member is still in it");
    assert!(
        !named.flags.anonymous,
        "a definition named by its marker is not an anonymous block"
    );
    assert!(
        read.block_records
            .iter()
            .all(|record| !record.name.starts_with("*U")),
        "no record is renumbered as an anonymous copy"
    );

    // A save of the open drawing keeps the record: it is not an unused copy.
    let saved = save_to_bytes(&read, "dwg", DxfVersion::AC1032).expect("save DWG");
    let reloaded = load_bytes("block-record-names.dwg", saved).expect("reload DWG");
    let kept = reloaded
        .block_records
        .get(MARKER_NAME)
        .expect("the saved drawing keeps the record");
    assert_eq!(kept.entity_handles.len(), 1);
}
