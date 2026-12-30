//! T6-X5: base-point dynamic actions are written under the class names AutoCAD
//! registers. AutoCAD drops a DWG rotate action whose CLASSES record carries the
//! object subclass spelling (AcDbBlockRotationAction); its own CLASS record for
//! BLOCKROTATEACTION is AcDbBlockRotateAction.

use codec::CadDocument;

#[test]
fn base_point_action_classes_use_the_autocad_cpp_names() {
    let document = CadDocument::new();
    let rotate = document
        .classes
        .get_by_name("BLOCKROTATEACTION")
        .expect("BLOCKROTATEACTION class is registered by default");
    assert_eq!(rotate.cpp_class_name, "AcDbBlockRotateAction");
    let scale = document
        .classes
        .get_by_name("BLOCKSCALEACTION")
        .expect("BLOCKSCALEACTION class is registered by default");
    assert_eq!(scale.cpp_class_name, "AcDbBlockScaleAction");
}
