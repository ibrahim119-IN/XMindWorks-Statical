//! The DWG header HANDSEED is the next free handle. AutoCAD writes exactly the
//! largest written handle plus one; a stale, larger seed (carried over from a
//! DXF header or an earlier edit) makes AutoCAD reject drawings with a VPORT.

use std::io::Cursor;

use codec::entities::{EntityType, Line};
use codec::types::{DxfVersion, Handle, Vector3};
use codec::{CadDocument, DwgReader, DwgWriter, DxfWriter};

#[test]
fn vport_visual_style_pointer_to_a_missing_object_is_not_written() {
    // A VPORT that names a visual style absent from the drawing wrote a dangling
    // hard pointer (group 348); AutoCAD rejects the drawing for it, and the
    // minimal drawings that failed opened once the pointer was cleared.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let vport = doc
        .vports
        .get_mut("*Active")
        .expect("a new drawing has the *Active viewport");
    vport.visual_style_handle = Handle::new(0x961);

    let dxf = DxfWriter::new(&doc).write_to_vec().unwrap();
    let text = String::from_utf8_lossy(&dxf);
    assert!(!text.contains("\n961\n"), "dangling visual style pointer written");

    let bytes = DwgWriter::write_to_vec(&doc).unwrap();
    let loaded = DwgReader::from_stream(Cursor::new(bytes)).read().unwrap();
    let back = loaded
        .vports
        .iter()
        .find(|vport| vport.name == "*Active")
        .expect("*Active viewport read back");
    assert!(back.visual_style_handle.is_null());
}

#[test]
fn dwg_header_handseed_is_the_next_free_handle_not_a_stale_value() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let line = Line::from_points(Vector3::new(0.0, 0.0, 0.0), Vector3::new(10.0, 10.0, 0.0));
    let line_handle = doc.add_entity(EntityType::Line(line)).unwrap();
    // A seed far above every written handle is stale.
    doc.header.handle_seed = 0x4000;

    let bytes = DwgWriter::write_to_vec(&doc).unwrap();
    let loaded = DwgReader::from_stream(Cursor::new(bytes)).read().unwrap();

    let written_max = loaded
        .entities()
        .map(|entity| entity.common().handle.value())
        .chain(loaded.objects.keys().map(|handle| handle.value()))
        .max()
        .unwrap();
    assert!(written_max >= line_handle.value());
    assert_eq!(loaded.header.handle_seed, written_max + 1);
}
