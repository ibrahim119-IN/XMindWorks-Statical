//! T6-P1 item 1: a dynamic-block scale action is written to and read from DWG
//! with the byte AutoCAD writes after its three scale connections, and a DWG
//! save keeps it instead of removing it.

use codec::objects::{
    BlockConnection, BlockScaleAction, DynamicBlockData, DynamicBlockObject, ObjectType,
};
use codec::types::Handle;
use codec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter, Vector3};
use std::io::Cursor;

/// Adds a TYREX-built scale action with the given trailing byte to the
/// document's named objects dictionary, as an action of a block definition.
fn add_scale_action(document: &mut CadDocument, flags: u8) -> (Handle, BlockScaleAction) {
    let owner = document.header.named_objects_dict_handle;
    let handle = document.allocate_handle();
    let mut action = BlockScaleAction::default();
    action.action.action.element.name = "ScaleGrip".to_string();
    action.action.action.parameter_ids = vec![3, 7];
    action.action.base_point = Vector3::new(1.5, -2.25, 0.0);
    action.action.offset = Vector3::new(0.5, 0.0, 0.0);
    action.action.dependent = true;
    // The base point connections (UpdatedBaseX/Y) always come in pairs in a DWG.
    action.action.connections = ["UpdatedBaseX", "UpdatedBaseY"]
        .iter()
        .enumerate()
        .map(|(index, name)| BlockConnection {
            code: 20 + index as i32,
            name: (*name).to_string(),
        })
        .collect();
    action.connections = ["Scale", "XScale", "YScale"]
        .iter()
        .enumerate()
        .map(|(index, name)| BlockConnection {
            code: 10 + index as i32,
            name: (*name).to_string(),
        })
        .collect();
    action.flags = flags;
    document.objects.insert(
        handle,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle,
            owner,
            dxf_name: "BLOCKSCALEACTION".to_string(),
            cpp_class_name: "AcDbBlockScaleAction".to_string(),
            data: DynamicBlockData::ScaleAction(action.clone()),
            ..Default::default()
        }),
    );
    (handle, action)
}

fn scale_data(document: &CadDocument, handle: Handle) -> &BlockScaleAction {
    match &document.objects[&handle] {
        ObjectType::DynamicBlock(object) => match &object.data {
            DynamicBlockData::ScaleAction(value) => value,
            other => panic!("expected a scale action, found {other:?}"),
        },
        other => panic!("expected a dynamic block object, found {other:?}"),
    }
}

#[test]
fn scale_action_keeps_its_trailing_byte_through_dwg() {
    let mut document = CadDocument::new();
    let (handle, expected) = add_scale_action(&mut document, 0x5A);
    let bytes = DwgWriter::write_to_vec(&document).expect("write DWG");
    let read = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read DWG");
    let actual = scale_data(&read, handle);
    assert_eq!(actual.flags, 0x5A);
    assert_eq!(actual, &expected);
}

#[test]
fn scale_action_read_from_dxf_has_no_trailing_byte() {
    let mut document = CadDocument::new();
    let (handle, expected) = add_scale_action(&mut document, 0x5A);
    let dxf = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let read = DxfReader::from_reader(Cursor::new(dxf))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let actual = scale_data(&read, handle);
    assert_eq!(actual.flags, 0, "DXF carries no scale action byte");
    assert_eq!(actual.connections, expected.connections);
    assert_eq!(actual.action, expected.action);
}

#[test]
fn tyrex_authored_scale_action_is_kept_by_a_dwg_copy() {
    let mut document = CadDocument::new();
    let (handle, _) = add_scale_action(&mut document, 0);
    let mut copy = document.clone();
    let report = copy.prune_for_save();
    assert!(
        copy.objects.contains_key(&handle),
        "a DWG copy keeps the scale action"
    );
    assert_eq!(report.notice(), None, "nothing was removed");
}
