//! T6-P4 item 1: an unused dynamic copy leaves a save together with the objects
//! that depend on it (its extension dictionary, evaluation graph and purge
//! preventer), and no kept object keeps a reference to any of them. A copy that
//! a representation record names as its definition is kept, as AutoCAD keeps it,
//! even when no INSERT names it. The saved DXF has no dangling handle.

use codec::entities::{EntityType, Insert, Line};
use codec::objects::{Dictionary, ObjectType, XRecord, XRecordEntry};
use codec::types::Handle;
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{BlockRecord, CadDocument, DxfWriter, Vector3};
use std::collections::HashSet;

/// The objects of one dynamic copy: its record, one tagged member, and the
/// dependents its record keeps.
struct Copy {
    record: Handle,
    member: Handle,
    dictionary: Handle,
    graph: Handle,
    node: Handle,
    preventer: Handle,
}

fn unknown(
    handle: Handle,
    owner: Handle,
    type_name: &str,
    codes: Vec<(i32, String)>,
) -> ObjectType {
    ObjectType::Unknown {
        type_name: type_name.to_string(),
        handle,
        owner,
        raw_dxf_codes: Some(codes),
        raw_dwg_data: None,
        raw_dwg_handle_bits: 0,
        raw_dwg_version: None,
    }
}

fn add_dictionary(doc: &mut CadDocument, owner: Handle, entries: &[(&str, Handle)]) -> Handle {
    let handle = doc.allocate_handle();
    doc.objects.insert(
        handle,
        ObjectType::Dictionary(Dictionary {
            handle,
            owner,
            entries: entries
                .iter()
                .map(|(name, target)| (name.to_string(), *target))
                .collect(),
            hard_owner_entries: entries.iter().map(|(name, _)| name.to_string()).collect(),
            ..Default::default()
        }),
    );
    handle
}

/// A dynamic copy named `name`: a record with one member tagged with `tag`, and
/// an extension dictionary holding an evaluation graph (with one node) and a
/// purge preventer.
fn dynamic_copy(doc: &mut CadDocument, name: &str, tag: i32) -> Copy {
    let mut record = BlockRecord::new(name);
    record.handle = doc.allocate_handle();
    record.block_entity_handle = doc.allocate_handle();
    record.block_end_handle = doc.allocate_handle();
    let record_handle = record.handle;

    let member = doc
        .add_entity(EntityType::Line(Line::new()))
        .expect("add member");
    let mut tagged = ExtendedDataRecord::new("AcDbBlockRepETag");
    tagged.add_value(XDataValue::Integer32(0));
    tagged.add_value(XDataValue::Integer32(tag));
    let mut xdata = ExtendedData::new();
    xdata.add_record(tagged);
    if let Some(entity) = doc.get_entity_mut(member) {
        entity.common_mut().extended_data = xdata;
    }
    record.entity_handles = vec![member];
    doc.block_records.add(record).expect("add copy record");

    let dictionary = doc.ensure_extension_dictionary(record_handle);
    let graph = doc.allocate_handle();
    let node = doc.allocate_handle();
    let preventer = doc.allocate_handle();
    doc.objects.insert(
        graph,
        unknown(
            graph,
            dictionary,
            "ACAD_EVALUATION_GRAPH",
            vec![(100, "AcDbEvalGraph".into())],
        ),
    );
    doc.objects.insert(
        node,
        unknown(
            node,
            graph,
            "BLOCKLINEARPARAMETER",
            vec![(100, "AcDbBlockLinearParameter".into())],
        ),
    );
    doc.objects.insert(
        preventer,
        unknown(
            preventer,
            dictionary,
            "ACDB_DYNAMICBLOCKPURGEPREVENTER_VERSION",
            vec![(70, "1".into())],
        ),
    );
    if let Some(ObjectType::Dictionary(dict)) = doc.objects.get_mut(&dictionary) {
        dict.entries.push(("ACAD_ENHANCEDBLOCK".to_string(), graph));
        dict.entries.push((
            "AcDbDynamicBlockRoundTripPurgePreventer".to_string(),
            preventer,
        ));
        dict.hard_owner_entries
            .push("ACAD_ENHANCEDBLOCK".to_string());
    }

    Copy {
        record: record_handle,
        member,
        dictionary,
        graph,
        node,
        preventer,
    }
}

/// The representation chain a reference keeps (AcDbBlockRepresentation, then
/// AcDbRepData, then the representation record that names `definition`).
/// Returns the representation record's handle.
fn representation(doc: &mut CadDocument, definition: Handle) -> Handle {
    let named = doc.header.named_objects_dict_handle;
    let outer = add_dictionary(doc, named, &[]);
    let inner = add_dictionary(doc, outer, &[]);
    let handle = doc.allocate_handle();
    doc.objects.insert(
        handle,
        unknown(
            handle,
            inner,
            "ACDB_BLOCKREPRESENTATION_DATA",
            vec![(70, "1".into()), (340, format!("{definition:X}"))],
        ),
    );
    doc.block_representations.insert(handle, definition);
    if let Some(ObjectType::Dictionary(dict)) = doc.objects.get_mut(&inner) {
        dict.entries.push(("AcDbRepData".to_string(), handle));
        dict.hard_owner_entries.push("AcDbRepData".to_string());
    }
    handle
}

/// Handles the DXF text refers to in pointer groups (330-369) that no record
/// defines (group 5) in the same file.
fn dangling_handles(dxf: &str) -> Vec<String> {
    let lines: Vec<&str> = dxf.lines().collect();
    let pairs: Vec<(&str, &str)> = lines
        .chunks_exact(2)
        .map(|pair| (pair[0].trim(), pair[1].trim()))
        .collect();
    let defined: HashSet<String> = pairs
        .iter()
        .filter(|(code, _)| *code == "5")
        .map(|(_, value)| value.to_ascii_uppercase())
        .collect();
    pairs
        .iter()
        .filter(|(code, value)| {
            code.parse::<i32>().is_ok_and(|c| (330..=369).contains(&c))
                && !value.is_empty()
                && *value != "0"
                && !defined.contains(&value.to_ascii_uppercase())
        })
        .map(|(_, value)| value.to_ascii_uppercase())
        .collect()
}

fn dxf_text(doc: &CadDocument) -> String {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("write DXF");
    String::from_utf8(bytes).expect("DXF is text")
}

#[test]
fn the_unused_copy_and_its_dependents_leave_the_save() {
    let mut doc = CadDocument::new();
    let named = doc.header.named_objects_dict_handle;
    let unused = dynamic_copy(&mut doc, "*U5", 1);
    let used = dynamic_copy(&mut doc, "*U6", 2);
    doc.add_entity(EntityType::Insert(Insert::new("*U6", Vector3::ZERO)))
        .expect("insert of the used copy");
    let used_representation = representation(&mut doc, used.record);

    // Kept objects that name the unused copy's dependents.
    let line = doc
        .add_entity(EntityType::Line(Line::new()))
        .expect("kept line");
    doc.get_entity_mut(line)
        .expect("line")
        .common_mut()
        .reactors
        .extend([unused.graph, unused.dictionary]);
    let xrecord = doc.allocate_handle();
    let mut record = XRecord::new();
    record.handle = xrecord;
    record.owner = named;
    record.add_entry(XRecordEntry::handle(330, unused.node));
    doc.objects.insert(xrecord, ObjectType::XRecord(record));

    let dropped = doc.prune_unused_dynamic_copies();

    assert_eq!(dropped, 1, "only the unreferenced copy is dropped");
    assert!(doc.block_records.get("*U5").is_none());
    assert!(doc.block_records.get("*U6").is_some());
    assert!(
        doc.get_entity(unused.member).is_none(),
        "the member is removed"
    );
    for handle in [
        unused.dictionary,
        unused.graph,
        unused.node,
        unused.preventer,
    ] {
        assert!(!doc.objects.contains_key(&handle), "{handle:X} removed");
    }
    assert!(doc.extension_dictionary_handle(unused.record).is_none());

    // The used copy keeps its record, member, dependents and representation.
    assert!(doc.get_entity(used.member).is_some());
    for handle in [
        used.dictionary,
        used.graph,
        used.node,
        used.preventer,
        used_representation,
    ] {
        assert!(doc.objects.contains_key(&handle), "{handle:X} kept");
    }

    // Kept objects keep no reference to a removed object.
    let kept_line = doc.get_entity(line).expect("line kept");
    assert!(
        kept_line.common().reactors.is_empty(),
        "the reactors are cleared"
    );
    match doc.objects.get(&xrecord) {
        Some(ObjectType::XRecord(kept)) => assert!(kept.entries.is_empty()),
        other => panic!("record kept: {other:?}"),
    }
    assert!(dangling_handles(&dxf_text(&doc)).is_empty());
}

#[test]
fn a_definition_that_a_representation_names_is_kept_without_an_insert() {
    let mut doc = CadDocument::new();
    let definition = dynamic_copy(&mut doc, "*U7", 1);
    let definition_representation = representation(&mut doc, definition.record);
    let before = doc.objects.len();

    assert_eq!(doc.prune_unused_dynamic_copies(), 0);
    assert!(doc.block_records.get("*U7").is_some());
    assert!(doc.get_entity(definition.member).is_some());
    assert!(doc.objects.contains_key(&definition.graph));
    assert!(doc.objects.contains_key(&definition_representation));
    assert_eq!(doc.objects.len(), before);
    assert!(dangling_handles(&dxf_text(&doc)).is_empty());
}

#[test]
fn a_drawing_without_an_unused_copy_is_unchanged() {
    let mut doc = CadDocument::new();
    let used = dynamic_copy(&mut doc, "*U6", 2);
    doc.add_entity(EntityType::Insert(Insert::new("*U6", Vector3::ZERO)))
        .expect("insert of the used copy");
    let before = doc.objects.len();

    assert_eq!(doc.prune_unused_dynamic_copies(), 0);
    assert_eq!(doc.objects.len(), before);
    assert!(doc.objects.contains_key(&used.graph));
    assert!(dangling_handles(&dxf_text(&doc)).is_empty());
}

#[test]
fn an_object_without_an_owner_is_not_taken_with_the_copy() {
    let mut doc = CadDocument::new();
    let unused = dynamic_copy(&mut doc, "*U5", 1);
    let loose = doc.allocate_handle();
    doc.objects.insert(
        loose,
        unknown(
            loose,
            Handle::NULL,
            "ACAD_PROXY_OBJECT",
            vec![(100, "AcDbProxy".into())],
        ),
    );

    assert_eq!(doc.prune_unused_dynamic_copies(), 1);
    assert!(!doc.objects.contains_key(&unused.graph));
    assert!(
        doc.objects.contains_key(&loose),
        "an object with no owner is kept"
    );
}
