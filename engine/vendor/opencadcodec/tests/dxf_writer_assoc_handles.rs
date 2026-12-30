//! Associative objects reference only objects that the DXF file writes. A
//! reactor or dependency handle to a dropped object must not reach the file.

use std::io::Cursor;

use opencadcodec::objects::{AssociativeData, AssociativeObject, ObjectType};
use opencadcodec::types::Handle;
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

const DANGLING: u64 = 0x7A3C1;

fn document_with_dangling_reactor() -> CadDocument {
    let mut document = CadDocument::new();
    let handle = document.allocate_handle();
    let owner = document.header.named_objects_dict_handle;
    document.objects.insert(
        handle,
        ObjectType::Associative(AssociativeObject {
            handle,
            owner,
            reactors: vec![owner, Handle::new(DANGLING)],
            xdictionary_handle: Some(Handle::new(DANGLING)),
            dxf_name: "ASSOCACTION".to_string(),
            cpp_class_name: "AcDbAssocAction".to_string(),
            data: AssociativeData::default(),
            source_version: None,
        }),
    );
    document
}

#[test]
fn dangling_reactor_and_xdictionary_are_not_written() {
    let document = document_with_dangling_reactor();
    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let text = String::from_utf8_lossy(&bytes);

    assert!(
        !text.lines().any(|line| line.trim() == "7A3C1"),
        "a handle the file does not write must not be referenced"
    );
}

#[test]
fn associative_reactors_round_trip_without_dangling_handles() {
    let document = document_with_dangling_reactor();
    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");

    let reactors: Vec<Handle> = read
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Associative(assoc) if assoc.dxf_name == "ASSOCACTION" => {
                Some(assoc.reactors.clone())
            }
            _ => None,
        })
        .expect("the associative object is read back");

    assert!(
        !reactors.contains(&Handle::new(DANGLING)),
        "the dangling reactor must not survive a write and read, got {reactors:?}"
    );
}
