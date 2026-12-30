//! T6-P7 item 1: an object of a class TYREX does not model (an AEC object, say)
//! is kept as its record when a DWG is saved to another version, as AutoCAD keeps
//! it: AutoCAD writes it as a class-typed record holding the object's data as it
//! was read. TYREX used to leave these out of every cross-version save, so 300
//! AEC objects of an AutoCAD 2018 drawing were lost at 2010 (and at 2013, 2007,
//! and from 2004 drawings to 2018) with only a notice.

use std::io::Cursor;

use codec::classes::DxfClass;
use codec::objects::{
    ObjectType, ProxyObject, ProxyObjectReference, ProxyPayload, ProxyReferenceKind,
};
use codec::types::{DxfVersion, Handle};
use codec::{CadDocument, DwgReader, DwgWriter};
use OpenCADStudio::io::{load_bytes, save_to_bytes};

const CLASS: &str = "T6P7_UNMODELLED_CLASS";

/// A 2010 drawing holding one object of `CLASS` as a class-typed record: the
/// proxy record AutoCAD's 2010 form writes, which reads back as an unknown object.
fn drawing_with_unmodelled_object() -> (CadDocument, Handle) {
    let mut doc = CadDocument::with_version(DxfVersion::AC1024);
    let number = doc
        .classes
        .iter()
        .map(|c| c.class_number)
        .max()
        .unwrap_or(499)
        + 1;
    let mut class = DxfClass::new(CLASS, "T6P7UnmodelledClass");
    class.class_number = number;
    doc.classes.add_or_update(class);

    let owner = doc.header.named_objects_dict_handle;
    let handle = doc.allocate_handle();
    let referenced = doc.allocate_handle();
    doc.objects.insert(
        handle,
        ObjectType::ProxyObject(ProxyObject {
            handle,
            owner,
            class_id: i32::from(number),
            payload: ProxyPayload::from_bits(&[0xA5, 0x3C, 0x80], 17),
            object_ids: vec![ProxyObjectReference {
                handle: referenced,
                kind: ProxyReferenceKind::SoftPointer,
            }],
            ..ProxyObject::default()
        }),
    );
    (doc, handle)
}

fn read_dwg(bytes: Vec<u8>) -> CadDocument {
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read DWG")
}

/// The object `handle` after a read, which must still be the class's record.
fn assert_kept(doc: &CadDocument, handle: Handle, what: &str) {
    match doc.objects.get(&handle) {
        Some(ObjectType::Unknown { type_name, .. }) => {
            assert_eq!(type_name, CLASS, "{what}: the object keeps its class");
        }
        other => panic!("{what}: the object is not kept as its record: {other:?}"),
    }
}

#[test]
fn unmodelled_object_is_read_and_kept_through_cross_version_saves() {
    let (drawing, handle) = drawing_with_unmodelled_object();
    let read = read_dwg(DwgWriter::write_to_vec(&drawing).expect("write 2010 DWG"));
    assert_kept(&read, handle, "2010 read");

    for version in [DxfVersion::AC1032, DxfVersion::AC1027, DxfVersion::AC1021] {
        let saved = save_to_bytes(&read, "dwg", version).expect("save DWG");
        let reloaded = load_bytes("unmodelled.dwg", saved).expect("reload DWG");
        assert_kept(&reloaded, handle, &format!("saved at {version:?}"));
    }
}
