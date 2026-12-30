//! T6-P8 item 2: a proxy object whose strings sit in the R2007+ string stream
//! gets the R2004 inline-strings flag bit when a drawing is saved as R2004.
//! AutoCAD's own R2004 saves carry that bit after the object data (0 when the
//! object has no strings); without it AutoCAD refuses the whole drawing (ErrorStatus
//! 53). A proxy read from an R2004 drawing already carries the bit in its payload,
//! so saving it again to R2004 must not add a second one.

use std::io::Cursor;

use codec::classes::DxfClass;
use codec::objects::{
    ObjectType, ProxyObject, ProxyObjectReference, ProxyPayload, ProxyReferenceKind,
};
use codec::types::{DxfVersion, Handle};
use codec::{CadDocument, DwgReader, DwgWriter};

const CLASS: &str = "T6P8_PROXIED_CLASS";

/// A 2018 drawing holding one proxy of `CLASS`: 17 payload bits and 9 bits of
/// separately stored text.
fn drawing_with_proxy() -> (CadDocument, Handle) {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let number = doc
        .classes
        .iter()
        .map(|c| c.class_number)
        .max()
        .unwrap_or(499)
        + 1;
    let mut class = DxfClass::new(CLASS, "T6P8ProxiedClass");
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
            dxf_subclass: "cn:T6P8ProxiedClass".to_string(),
            payload: ProxyPayload::from_bits(&[0xA5, 0x3C, 0x80], 17),
            text_payload: ProxyPayload::from_bits(&[0x5A, 0x80], 9),
            object_ids: vec![ProxyObjectReference {
                handle: referenced,
                kind: ProxyReferenceKind::SoftPointer,
            }],
            ..ProxyObject::default()
        }),
    );
    (doc, handle)
}

fn proxy_payload_bits(doc: &CadDocument, handle: Handle) -> (usize, usize, bool) {
    match doc.objects.get(&handle) {
        Some(ObjectType::ProxyObject(proxy)) => (
            proxy.payload.bit_count as usize,
            proxy.text_payload.bit_count as usize,
            proxy.inline_strings,
        ),
        other => panic!("the object is not kept as a proxy: {other:?}"),
    }
}

fn save_2004(doc: &mut CadDocument) -> CadDocument {
    doc.version = DxfVersion::AC1018;
    let bytes = DwgWriter::write_to_vec(doc).expect("write R2004 DWG");
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read R2004 DWG")
}

#[test]
fn proxy_with_separate_strings_gets_the_inline_flag_when_saved_as_r2004() {
    let (mut drawing, handle) = drawing_with_proxy();
    let read = save_2004(&mut drawing);
    // 17 data bits, the strings flag (set: strings follow), then the 9 text bits.
    let (payload, text, inline) = proxy_payload_bits(&read, handle);
    assert_eq!(payload, 17 + 1 + 9, "data, flag and inline strings");
    assert_eq!(text, 0, "R2004 keeps no separate text stream");
    assert!(inline, "a proxy read from R2004 keeps its strings inline");
}

#[test]
fn proxy_read_from_r2004_is_not_given_a_second_flag_when_saved_again() {
    let (mut drawing, handle) = drawing_with_proxy();
    let mut once = save_2004(&mut drawing);
    let (first, _, _) = proxy_payload_bits(&once, handle);
    let twice = save_2004(&mut once);
    let (second, text, inline) = proxy_payload_bits(&twice, handle);
    assert_eq!(second, first, "a second R2004 save keeps the payload as read");
    assert_eq!(text, 0);
    assert!(inline);
}
