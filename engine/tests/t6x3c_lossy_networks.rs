//! A save writes a copy without the lossy constraint networks and their
//! dependents (T6-X3c). The open drawing keeps everything, and the saved file
//! has no reference to a handle it does not contain.

use std::collections::HashSet;
use std::io::Cursor;

use codec::entities::{EntityType, Line};
use codec::objects::{
    AssocAction, AssocDependency, Assoc2dConstraintGroup, AssociativeData, AssociativeObject,
    BlockConstraintParameter, BlockLinearConstraintParameter, BlockScaleAction, Dictionary,
    DynamicBlockData, DynamicBlockObject, ObjectType, XRecord, XRecordEntry,
};
use codec::types::Handle;
use codec::{CadDocument, DwgReader, DwgWriter, DxfWriter};

struct Drawing {
    doc: CadDocument,
    network: Handle,
    dependency: Handle,
    parameter: Handle,
    dictionary: Handle,
    xrecord: Handle,
    line: Handle,
}

/// A network with a dependency it owns, a horizontal constraint parameter driven
/// by that dependency, and kept content that names the network or the dependency:
/// a dictionary entry, an XRECORD handle and a line reactor.
fn drawing() -> Drawing {
    let mut doc = CadDocument::new();
    let named = doc.header.named_objects_dict_handle;

    let network = doc.allocate_handle();
    doc.objects.insert(
        network,
        ObjectType::Associative(AssociativeObject {
            handle: network,
            owner: named,
            dxf_name: "ASSOC2DCONSTRAINTGROUP".to_string(),
            cpp_class_name: "AcDbAssoc2dConstraintGroup".to_string(),
            data: AssociativeData::ConstraintGroup(Assoc2dConstraintGroup {
                action: AssocAction {
                    class_version: 2,
                    ..Default::default()
                },
                version: 2,
                ..Default::default()
            }),
            ..Default::default()
        }),
    );

    let dependency = doc.allocate_handle();
    doc.objects.insert(
        dependency,
        ObjectType::Associative(AssociativeObject {
            handle: dependency,
            owner: network,
            dxf_name: "ASSOCDEPENDENCY".to_string(),
            cpp_class_name: "AcDbAssocDependency".to_string(),
            data: AssociativeData::Dependency(AssocDependency::default()),
            ..Default::default()
        }),
    );

    let parameter = doc.allocate_handle();
    doc.objects.insert(
        parameter,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle: parameter,
            owner: named,
            dxf_name: "BLOCKHORIZONTALCONSTRAINTPARAMETER".to_string(),
            cpp_class_name: "AcDbBlockHorizontalConstraintParameter".to_string(),
            data: DynamicBlockData::HorizontalConstraintParameter(BlockLinearConstraintParameter {
                constraint: BlockConstraintParameter {
                    dependency,
                    ..Default::default()
                },
                ..Default::default()
            }),
            ..Default::default()
        }),
    );

    let dictionary = doc.allocate_handle();
    doc.objects.insert(
        dictionary,
        ObjectType::Dictionary(Dictionary {
            handle: dictionary,
            owner: named,
            entries: vec![("NETWORK".to_string(), network)],
            hard_owner_entries: vec!["NETWORK".to_string()],
            ..Default::default()
        }),
    );

    let xrecord = doc.allocate_handle();
    let mut record = XRecord::new();
    record.handle = xrecord;
    record.owner = named;
    record.add_entry(XRecordEntry::handle(330, network));
    doc.objects.insert(xrecord, ObjectType::XRecord(record));

    let line = doc
        .add_entity(EntityType::Line(Line::new()))
        .expect("add line");
    if let Some(entity) = doc.get_entity_mut(line) {
        entity.common_mut().reactors.push(dependency);
    }

    doc.lossy_constraint_networks = vec![network];
    Drawing {
        doc,
        network,
        dependency,
        parameter,
        dictionary,
        xrecord,
        line,
    }
}

/// Handles the DXF text refers to in pointer groups (330-369) that are not
/// defined by any record's handle (group 5) in the same file.
fn dangling_handles(dxf: &str) -> Vec<String> {
    let lines: Vec<&str> = dxf.lines().collect();
    let pairs: Vec<(&str, &str)> = lines
        .chunks_exact(2)
        .map(|pair| (pair[0].trim(), pair[1].trim()))
        .collect();
    let mut defined: HashSet<String> = HashSet::new();
    for (code, value) in &pairs {
        if *code == "5" {
            defined.insert(value.to_ascii_uppercase());
        }
    }
    let mut dangling = Vec::new();
    for (code, value) in &pairs {
        let pointer = code
            .parse::<i32>()
            .map(|c| (330..=369).contains(&c))
            .unwrap_or(false);
        if pointer && !value.is_empty() && *value != "0" {
            let handle = value.to_ascii_uppercase();
            if !defined.contains(&handle) {
                dangling.push(handle);
            }
        }
    }
    dangling
}

fn dxf_text(doc: &CadDocument) -> String {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("write DXF");
    String::from_utf8(bytes).expect("DXF is text")
}

#[test]
fn the_copy_loses_the_network_and_its_dependents_but_the_drawing_keeps_them() {
    let fixture = drawing();
    let mut copy = fixture.doc.clone();
    let report = copy.prune_for_save();

    assert_eq!(report.networks, 1);
    assert_eq!(report.dependents, 2, "the dependency and the parameter it drives");
    assert_eq!(
        report.dependent_types,
        vec![
            ("ASSOCDEPENDENCY".to_string(), 1),
            ("BLOCKHORIZONTALCONSTRAINTPARAMETER".to_string(), 1),
        ]
    );
    assert_eq!(
        report.notice().as_deref(),
        Some(
            "1 geometric constraint network could not be preserved and was removed from the saved file with 2 dependent objects (ASSOCDEPENDENCY 1, BLOCKHORIZONTALCONSTRAINTPARAMETER 1); geometry is unchanged."
        )
    );

    assert!(!copy.objects.contains_key(&fixture.network));
    assert!(!copy.objects.contains_key(&fixture.dependency));
    assert!(!copy.objects.contains_key(&fixture.parameter));
    match copy.objects.get(&fixture.dictionary) {
        Some(ObjectType::Dictionary(dict)) => {
            assert!(dict.entries.is_empty(), "the dictionary entry is cleared");
            assert!(dict.hard_owner_entries.is_empty());
        }
        other => panic!("dictionary kept: {other:?}"),
    }
    match copy.objects.get(&fixture.xrecord) {
        Some(ObjectType::XRecord(record)) => assert!(record.entries.is_empty()),
        other => panic!("record kept: {other:?}"),
    }
    let line = copy.get_entity(fixture.line).expect("line kept");
    assert!(line.common().reactors.is_empty(), "the reactor is cleared");
    assert!(copy.lossy_constraint_networks.is_empty());

    // The open drawing is untouched.
    assert!(fixture.doc.objects.contains_key(&fixture.network));
    assert!(fixture.doc.objects.contains_key(&fixture.parameter));
    assert_eq!(fixture.doc.lossy_constraint_networks, vec![fixture.network]);
    let open_line = fixture.doc.get_entity(fixture.line).expect("line");
    assert_eq!(open_line.common().reactors, vec![fixture.dependency]);
}

#[test]
fn the_saved_dxf_refers_to_no_missing_handle() {
    let fixture = drawing();
    let mut copy = fixture.doc.clone();
    copy.prune_for_save();
    let text = dxf_text(&copy);
    assert_eq!(dangling_handles(&text), Vec::<String>::new());
}

#[test]
fn the_dangling_check_detects_a_reference_left_to_a_removed_object() {
    // Self-check of the checker: removing only the network leaves references.
    let fixture = drawing();
    let mut raw = fixture.doc.clone();
    raw.objects.remove(&fixture.network);
    let text = dxf_text(&raw);
    assert!(!dangling_handles(&text).is_empty());
}

#[test]
fn a_drawing_without_lossy_networks_is_not_pruned() {
    let mut fixture = drawing();
    fixture.doc.lossy_constraint_networks.clear();
    let mut copy = fixture.doc.clone();
    let report = copy.prune_for_save();
    assert_eq!(report.notice(), None);
    assert!(copy.objects.contains_key(&fixture.network));
    assert!(copy.objects.contains_key(&fixture.parameter));
}

#[test]
fn a_dwg_copy_keeps_scale_actions_and_drops_only_the_network() {
    let mut fixture = drawing();
    let named = fixture.doc.header.named_objects_dict_handle;
    let action = fixture.doc.allocate_handle();
    fixture.doc.objects.insert(
        action,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle: action,
            owner: named,
            dxf_name: "BLOCKSCALEACTION".to_string(),
            cpp_class_name: "AcDbBlockScaleAction".to_string(),
            data: DynamicBlockData::ScaleAction(BlockScaleAction::default()),
            ..Default::default()
        }),
    );

    let mut dxf_copy = fixture.doc.clone();
    dxf_copy.prune_for_save();
    assert!(dxf_copy.objects.contains_key(&action));

    let mut dwg_copy = fixture.doc.clone();
    let dwg_report = dwg_copy.prune_for_save();
    assert_eq!(dwg_report.networks, 1);
    assert!(dwg_copy.objects.contains_key(&action));
    assert!(!dwg_copy.objects.contains_key(&fixture.network));
    assert!(dangling_handles(&dxf_text(&dwg_copy)).is_empty());
}

#[test]
fn a_dwg_read_network_is_marked_lossy_and_its_copy_is_clean() {
    let fixture = drawing();
    let bytes = DwgWriter::write_to_vec(&fixture.doc).expect("write DWG");
    let read = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read DWG");
    assert_eq!(
        read.lossy_constraint_networks.len(),
        1,
        "the DWG network is flagged lossy"
    );

    let mut copy = read.clone();
    let report = copy.prune_for_save();
    assert_eq!(report.networks, 1);
    assert!(dangling_handles(&dxf_text(&copy)).is_empty());
}
