//! R2000 (AC1015) saves that AutoCAD 2027 opens with AUDIT 0 (C4-019).
//! The synthetic tests need no customer or Autodesk file; the ignored test reads
//! an AutoCAD-written R2000 reference from `plan/autocad/ref/` (not committed).
use opencadcodec::{
    entities::{EntityType, MultiLeader, Viewport},
    objects::{ObjectType, ProxyObject, ProxyPayload, XRecord},
    types::{DxfVersion, Handle, Vector3},
    CadDocument, DwgReader, DwgWriter,
};
use std::io::Cursor;

fn roundtrip(doc: &CadDocument) -> CadDocument {
    DwgReader::from_stream(Cursor::new(DwgWriter::write_to_vec(doc).unwrap()))
        .read()
        .unwrap()
}

/// Bit `index` of a proxy payload, most significant bit first.
fn payload_bit(payload: &ProxyPayload, index: u32) -> bool {
    let data = payload.data();
    (data[(index / 8) as usize] >> (7 - index % 8)) & 1 == 1
}

#[test]
fn ac1015_proxy_save_writes_the_strings_flag_and_keeps_it_stable() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1015);
    let class_number = doc.classes.iter().next().unwrap().class_number;
    let owner = doc.header.named_objects_dict_handle;
    let handle = doc.allocate_handle();
    let payload = ProxyPayload::from_bits(&[0b1011_0010, 0b1100_0000], 11);
    doc.objects.insert(
        handle,
        ObjectType::ProxyObject(ProxyObject {
            handle,
            owner,
            proxy_id: 499,
            class_id: i32::from(class_number),
            payload: payload.clone(),
            ..Default::default()
        }),
    );

    // The proxy has no strings, so the R2000 flag is written as 0 after its 11
    // bits; the read-back payload then carries that flag as its 12th bit.
    let saved = roundtrip(&doc);
    let Some(ObjectType::ProxyObject(back)) = saved.objects.get(&handle) else {
        panic!("proxy missing after save");
    };
    assert!(back.inline_strings);
    assert_eq!(back.payload.bit_count, 12);
    for index in 0..11 {
        assert_eq!(
            payload_bit(&back.payload, index),
            payload_bit(&payload, index)
        );
    }
    assert!(!payload_bit(&back.payload, 11), "strings flag must be 0");

    // A second save writes the payload as read, so it does not grow.
    let again = roundtrip(&saved);
    let Some(ObjectType::ProxyObject(back_again)) = again.objects.get(&handle) else {
        panic!("proxy missing after second save");
    };
    assert_eq!(back_again.payload, back.payload);
}

#[test]
fn ac1015_save_keeps_the_mleaderstyle_dictionary_for_the_leaders() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1015);
    let leader = doc
        .add_entity(EntityType::MultiLeader(Box::new(MultiLeader::with_text(
            "Synthetic leader",
            Vector3::new(3.0, 3.0, 0.0),
            vec![Vector3::ZERO, Vector3::UNIT_X],
        ))))
        .unwrap();

    let saved = roundtrip(&doc);
    let root = saved.header.named_objects_dict_handle;
    let Some(ObjectType::Dictionary(root_dict)) = saved.objects.get(&root) else {
        panic!("named objects dictionary missing");
    };
    let style_dictionary = root_dict
        .get("ACAD_MLEADERSTYLE")
        .expect("ACAD_MLEADERSTYLE kept for AC1015");
    assert!(matches!(
        saved.objects.get(&style_dictionary),
        Some(ObjectType::Dictionary(_))
    ));
    assert!(matches!(
        saved.get_entity(leader),
        Some(EntityType::MultiLeader(_))
    ));
}

#[test]
fn ac1018_save_keeps_the_mleaderstyle_dictionary_too() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1018);
    doc.add_entity(EntityType::MultiLeader(Box::new(MultiLeader::with_text(
        "Synthetic leader",
        Vector3::new(3.0, 3.0, 0.0),
        vec![Vector3::ZERO, Vector3::UNIT_X],
    ))))
    .unwrap();

    let saved = roundtrip(&doc);
    let root = saved.header.named_objects_dict_handle;
    let Some(ObjectType::Dictionary(root_dict)) = saved.objects.get(&root) else {
        panic!("named objects dictionary missing");
    };
    assert!(root_dict.get("ACAD_MLEADERSTYLE").is_some());
}

/// Adds a viewport whose extension dictionary holds an `ACAD_XREC_ROUNDTRIP`
/// record, and returns the viewport handle.
fn viewport_with_roundtrip_record(doc: &mut CadDocument) -> Handle {
    let viewport = doc
        .add_entity(EntityType::Viewport(Viewport::new()))
        .unwrap();
    let dictionary = doc.ensure_extension_dictionary(viewport);
    let record = doc.allocate_handle();
    doc.objects.insert(
        record,
        ObjectType::XRecord(XRecord {
            handle: record,
            owner: dictionary,
            ..XRecord::new()
        }),
    );
    if let Some(ObjectType::Dictionary(entries)) = doc.objects.get_mut(&dictionary) {
        entries.add_entry("ACAD_XREC_ROUNDTRIP", record);
    }
    viewport
}

#[test]
fn ac1015_save_drops_the_viewport_roundtrip_record() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1015);
    let viewport = viewport_with_roundtrip_record(&mut doc);

    let saved = roundtrip(&doc);
    let dictionary = saved
        .extension_dictionary_handle(viewport)
        .expect("viewport extension dictionary kept");
    let Some(ObjectType::Dictionary(entries)) = saved.objects.get(&dictionary) else {
        panic!("viewport extension dictionary missing");
    };
    assert!(entries.get("ACAD_XREC_ROUNDTRIP").is_none());
}

#[test]
fn ac1018_save_keeps_the_viewport_roundtrip_record() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1018);
    let viewport = viewport_with_roundtrip_record(&mut doc);

    let saved = roundtrip(&doc);
    let dictionary = saved
        .extension_dictionary_handle(viewport)
        .expect("viewport extension dictionary kept");
    let Some(ObjectType::Dictionary(entries)) = saved.objects.get(&dictionary) else {
        panic!("viewport extension dictionary missing");
    };
    assert!(entries.get("ACAD_XREC_ROUNDTRIP").is_some());
}

#[test]
#[ignore = "needs plan/autocad/ref, AutoCAD-written and not committed"]
fn autocad_ac1015_proxies_resave_with_their_flag_intact() {
    // TYREX_AUTOCAD_REF overrides the folder, for a worktree without plan/autocad.
    let folder = std::env::var("TYREX_AUTOCAD_REF").unwrap_or_else(|_| {
        concat!(env!("CARGO_MANIFEST_DIR"), "/../../plan/autocad/ref").to_string()
    });
    let path = format!("{folder}/c4-019-S102-acad-2000.dwg");
    let doc = DwgReader::from_file(&path).unwrap().read().unwrap();
    let proxies: Vec<&ProxyObject> = doc
        .objects
        .values()
        .filter_map(|object| match object {
            ObjectType::ProxyObject(proxy) => Some(proxy),
            _ => None,
        })
        .collect();
    assert!(!proxies.is_empty(), "reference has proxy objects");
    for proxy in &proxies {
        assert!(proxy.inline_strings);
    }
    let saved = roundtrip(&doc);
    for proxy in proxies {
        let Some(ObjectType::ProxyObject(back)) = saved.objects.get(&proxy.handle) else {
            panic!("proxy {:X} missing after save", proxy.handle.value());
        };
        assert_eq!(back.payload, proxy.payload);
    }
}
