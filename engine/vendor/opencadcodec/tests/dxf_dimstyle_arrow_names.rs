//! An R12-R14 DIMSTYLE names its arrow block by name only. Saved as R2000 or
//! later, the arrow must reference the block record of that name, as AutoCAD
//! does with handles 342-344.

use std::io::Cursor;

use opencadcodec::tables::{BlockRecord, DimStyle, TableEntry};
use opencadcodec::types::{DxfVersion, Handle};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

#[test]
fn named_arrow_resolves_to_its_block_record_when_saved_as_r2000_or_later() {
    let mut document = CadDocument::with_version(DxfVersion::AC1024);
    let mut arrow = BlockRecord::new("_ARCHTICK");
    arrow.set_handle(document.allocate_handle());
    arrow.block_end_handle = document.allocate_handle();
    let arrow_handle = arrow.handle();
    document.block_records.add(arrow).expect("add block record");

    // The state a R14 read leaves: the name is kept, the handle is null.
    let mut style = DimStyle::new("Named");
    style.dimblk_name = "_ARCHTICK".to_string();
    style.dimblk = Handle::NULL;
    document.dim_styles.add(style).expect("add style");

    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");

    let saved = read
        .dim_styles
        .get("Named")
        .expect("the style is read back");
    assert_eq!(
        saved.dimblk, arrow_handle,
        "the arrow must reference the block record of its name"
    );
}
