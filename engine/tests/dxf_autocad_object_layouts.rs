//! DXF object layouts AutoCAD rejects when they differ from its own: gradient
//! groups in pre-2004 hatches and "70 -9999" in a no-value block visibility
//! expression. Each test reads the written DXF through the real writer and
//! reader; the assertions are on the group-code layout AutoCAD expects.

use std::io::Cursor;

use codec::entities::{
    BoundaryEdge, BoundaryPath, BoundaryPathFlags, EntityType, GradientColorEntry, Hatch,
    LineEdge,
};
use codec::objects::{
    Assoc2dConstraintGroup, AssocAction, AssocConstraintNode, AssocConstraintNodeData,
    AssociativeData, AssociativeObject, BlockEvalExpression, BlockEvalValue, BlockGrip,
    BlockLinearConstraintParameter, BlockLookupParameter, BlockOnePointParameter, BlockOrientedGrip,
    BlockParameterValueSet, BlockVisibilityParameter, DynamicBlockData, DynamicBlockObject,
    ObjectContextData, ObjectContextKind, ObjectType,
};
use codec::types::{Color, DxfVersion, Handle, Vector2, Vector3};
use codec::{CadDocument, DxfReader, DxfWriter};

type Pairs = Vec<(i32, String)>;

fn write_pairs(doc: &CadDocument) -> Pairs {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("write dxf");
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let lines: Vec<&str> = text.lines().collect();
    lines
        .chunks(2)
        .filter(|chunk| chunk.len() == 2)
        .map(|chunk| {
            (
                chunk[0].trim().parse().unwrap_or(-1),
                chunk[1].trim_end().to_string(),
            )
        })
        .collect()
}

/// Groups of the record whose 5 group is `handle` (up to the next 0 group).
fn record(pairs: &Pairs, handle: codec::types::Handle) -> Pairs {
    let hex = format!("{:X}", handle.value());
    let start = pairs
        .iter()
        .position(|(code, value)| *code == 5 && value.trim() == hex)
        .unwrap_or_else(|| panic!("record {hex} not written"));
    pairs[start..]
        .iter()
        .take_while(|(code, _)| *code != 0)
        .cloned()
        .collect()
}

/// Group codes after the given subclass marker.
fn codes_after(rec: &Pairs, subclass: &str) -> Vec<i32> {
    let start = rec
        .iter()
        .position(|(code, value)| *code == 100 && value == subclass)
        .unwrap_or_else(|| panic!("subclass {subclass} missing"));
    rec[start + 1..].iter().map(|(code, _)| *code).collect()
}

fn gradient_hatch() -> Hatch {
    let mut hatch = Hatch::new();
    hatch.is_solid = true;
    let mut flags = BoundaryPathFlags::new();
    flags.set_external(true);
    let mut path = BoundaryPath::with_flags(flags);
    for (a, b) in [((0.0, 0.0), (1.0, 0.0)), ((1.0, 0.0), (0.0, 0.0))] {
        path.edges.push(BoundaryEdge::Line(LineEdge {
            start: Vector2::new(a.0, a.1),
            end: Vector2::new(b.0, b.1),
        }));
    }
    hatch.paths.push(path);
    hatch.gradient_color.enabled = true;
    hatch.gradient_color.name = "LINEAR".to_string();
    hatch.gradient_color.colors = vec![
        GradientColorEntry {
            value: 0.0,
            color: Color::Rgb { r: 255, g: 0, b: 0 },
        },
        GradientColorEntry {
            value: 1.0,
            color: Color::Rgb { r: 0, g: 0, b: 255 },
        },
    ];
    hatch
}

#[test]
fn hatch_gradient_groups_are_written_only_from_autocad_2004() {
    // Gradient fills (450-470) exist from R2004 on. An R2000 DXF carrying those
    // groups makes AutoCAD fail with "Premature end of object" in the HATCH.
    for (version, gradient_written) in [(DxfVersion::AC1015, false), (DxfVersion::AC1018, true)] {
        let mut doc = CadDocument::with_version(version);
        let handle = doc.add_entity(EntityType::Hatch(gradient_hatch())).unwrap();
        let rec = record(&write_pairs(&doc), handle);
        let has_450 = rec.iter().any(|(code, _)| *code == 450);
        let has_470 = rec
            .iter()
            .any(|(code, value)| *code == 470 && value == "LINEAR");
        assert_eq!(has_450, gradient_written, "{version:?} group 450");
        assert_eq!(has_470, gradient_written, "{version:?} group 470");
    }
}

#[test]
fn block_visibility_without_a_value_writes_no_70_and_reads_back_as_no_value() {
    // AutoCAD writes nothing after the AcDbEvalExpr minor version for a
    // no-value expression. A "70 -9999" there makes it reject the drawing
    // ("Unexpected DXF group code: 70" inside BLOCKVISIBILITYPARAMETER).
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let object = BlockVisibilityParameter {
        handle,
        eval_major: 29,
        eval_minor: 5,
        eval_node_id: 9,
        eval_value_code: -9999,
        eval_value: BlockEvalValue::None,
        name: "Visibility1".to_string(),
        ..Default::default()
    };
    doc.objects
        .insert(handle, ObjectType::BlockVisibilityParameter(object));
    let rec = record(&write_pairs(&doc), handle);
    let codes = codes_after(&rec, "AcDbEvalExpr");
    let end = codes
        .iter()
        .position(|code| *code == 100)
        .expect("AcDbBlockElement follows the expression");
    assert_eq!(&codes[..end], &[90, 98, 99]);

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    let back = loaded
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::BlockVisibilityParameter(value) => Some(value),
            _ => None,
        })
        .expect("visibility parameter read back");
    assert_eq!(back.eval_value_code, -9999);
    assert_eq!(back.eval_value, BlockEvalValue::None);
    assert_eq!(back.eval_node_id, 9);
}

/// Subclass markers (group 100) of a record, in order.
fn subclass_markers(rec: &Pairs) -> Vec<String> {
    rec.iter()
        .filter(|(code, _)| *code == 100)
        .map(|(_, value)| value.clone())
        .collect()
}

fn dynamic_object(handle: Handle, dxf_name: &str, data: DynamicBlockData) -> ObjectType {
    ObjectType::DynamicBlock(DynamicBlockObject {
        handle,
        dxf_name: dxf_name.to_string(),
        cpp_class_name: "AcDbBlockLookupGrip".to_string(),
        data,
        ..Default::default()
    })
}

#[test]
fn dynamic_block_objects_use_the_subclass_markers_autocad_writes() {
    // AutoCAD writes "AcDbBlockLookUpParameter" / "AcDbBlockLookUpGrip" (capital U),
    // and no subclass of its own for the properties-table grip or the proxy node.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let lookup_handle = doc.allocate_handle();
    let lookup = BlockLookupParameter {
        parameter: BlockOnePointParameter {
            definition_point: Vector3::new(-18.0, 0.0, 0.0),
            ..Default::default()
        },
        index: 3,
        lookup_name: "Size".to_string(),
        lookup_description: "Nut size".to_string(),
    };
    doc.objects.insert(
        lookup_handle,
        dynamic_object(
            lookup_handle,
            "BLOCKLOOKUPPARAMETER",
            DynamicBlockData::LookupParameter(lookup),
        ),
    );
    let grip_handle = doc.allocate_handle();
    doc.objects.insert(
        grip_handle,
        dynamic_object(grip_handle, "BLOCKLOOKUPGRIP", DynamicBlockData::LookupGrip(BlockGrip::default())),
    );
    let table_grip_handle = doc.allocate_handle();
    doc.objects.insert(
        table_grip_handle,
        dynamic_object(
            table_grip_handle,
            "BLOCKPROPERTIESTABLEGRIP",
            DynamicBlockData::PropertiesTableGrip(BlockGrip::default()),
        ),
    );
    let proxy_handle = doc.allocate_handle();
    doc.objects.insert(
        proxy_handle,
        dynamic_object(
            proxy_handle,
            "ACDB_DYNAMICBLOCKPROXYNODE",
            DynamicBlockData::ProxyNode(BlockEvalExpression::default()),
        ),
    );

    let pairs = write_pairs(&doc);
    let markers = |handle| subclass_markers(&record(&pairs, handle));
    assert_eq!(
        markers(lookup_handle),
        [
            "AcDbEvalExpr",
            "AcDbBlockElement",
            "AcDbBlockParameter",
            "AcDbBlock1PtParameter",
            "AcDbBlockLookUpParameter",
        ]
    );
    assert_eq!(
        markers(grip_handle),
        ["AcDbEvalExpr", "AcDbBlockElement", "AcDbBlockGrip", "AcDbBlockLookUpGrip"]
    );
    assert_eq!(
        markers(table_grip_handle),
        ["AcDbEvalExpr", "AcDbBlockElement", "AcDbBlockGrip"]
    );
    assert_eq!(markers(proxy_handle), ["AcDbEvalExpr"]);

    // The lookup parameter reads back with its own fields.
    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    let back = match loaded.objects.get(&lookup_handle) {
        Some(ObjectType::DynamicBlock(object)) => match &object.data {
            DynamicBlockData::LookupParameter(value) => value.clone(),
            other => panic!("lookup parameter read back as {other:?}"),
        },
        other => panic!("lookup parameter missing: {other:?}"),
    };
    assert_eq!(back.index, 3);
    assert_eq!(back.lookup_name, "Size");
    assert_eq!(back.lookup_description, "Nut size");
}

#[test]
fn constraint_group_writes_no_group_marker_and_reads_back_its_nodes() {
    // AutoCAD continues the 2D constraint group fields under AcDbAssocAction and
    // writes no AcDbAssoc2dConstraintGroup marker of its own.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    doc.objects.insert(
        handle,
        ObjectType::Associative(AssociativeObject {
            handle,
            owner,
            dxf_name: "ASSOC2DCONSTRAINTGROUP".to_string(),
            cpp_class_name: "AcDbAssoc2dConstraintGroup".to_string(),
            data: AssociativeData::ConstraintGroup(Assoc2dConstraintGroup {
                action: AssocAction {
                    class_version: 2,
                    ..Default::default()
                },
                version: 2,
                nodes: vec![
                    AssocConstraintNode::default(),
                    AssocConstraintNode {
                        node_id: 1,
                        class_name: "AcFixedConstraint".to_string(),
                        data: AssocConstraintNodeData::Geometrical {
                            owner_id: 0,
                            is_implied: false,
                            is_active: true,
                        },
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }),
            ..Default::default()
        }),
    );
    let rec = record(&write_pairs(&doc), handle);
    assert!(!subclass_markers(&rec)
        .iter()
        .any(|marker| marker == "AcDbAssoc2dConstraintGroup"));

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    match loaded.objects.get(&handle) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ConstraintGroup(group),
            ..
        })) => {
            assert_eq!(group.nodes.len(), 2);
            assert_eq!(group.nodes[1].class_name, "AcFixedConstraint");
        }
        other => panic!("constraint group read back as {other:?}"),
    }
}

#[test]
fn alignment_grip_orientation_is_written_as_groups_140_141_142() {
    // AutoCAD writes the alignment grip orientation as a vector in 140/141/142
    // (the flip grip's layout), not as a point in 140/150/160.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let grip = BlockOrientedGrip {
        grip: BlockGrip::default(),
        orientation: Vector3::new(6.35, 0.0, 1.5),
    };
    doc.objects.insert(
        handle,
        dynamic_object(handle, "BLOCKALIGNMENTGRIP", DynamicBlockData::AlignmentGrip(grip)),
    );
    let pairs = write_pairs(&doc);
    let rec = record(&pairs, handle);
    let codes: Vec<i32> = codes_after(&rec, "AcDbBlockAlignmentGrip");
    assert_eq!(&codes[..3], &[140, 141, 142]);
    assert!(!rec.iter().any(|(code, _)| *code == 150 || *code == 160));

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    match loaded.objects.get(&handle) {
        Some(ObjectType::DynamicBlock(object)) => match &object.data {
            DynamicBlockData::AlignmentGrip(value) => {
                assert_eq!(value.orientation, Vector3::new(6.35, 0.0, 1.5));
            }
            other => panic!("alignment grip read back as {other:?}"),
        },
        other => panic!("alignment grip missing: {other:?}"),
    }
}

#[test]
fn block_reference_context_fields_sit_under_the_annotation_scale_subclass() {
    // AutoCAD writes the block-reference placement straight after the
    // AcDbAnnotScaleObjectContextData scale handle, with no subclass marker.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let context = ObjectContextData {
        handle,
        owner_handle: Handle::new(0x2),
        reactors: Vec::new(),
        xdictionary_handle: None,
        class_version: 4,
        is_default: true,
        scale: Handle::new(0x20D),
        kind: ObjectContextKind::BlkRef {
            rotation: 0.5,
            insertion: Vector3::new(36.0, 1278.0, 0.0),
            scale_factor: Vector3::new(1.0, 1.0, 1.0),
        },
    };
    doc.objects
        .insert(handle, ObjectType::ObjectContextData(context));

    let rec = record(&write_pairs(&doc), handle);
    assert_eq!(
        subclass_markers(&rec),
        ["AcDbObjectContextData", "AcDbAnnotScaleObjectContextData"]
    );
    assert_eq!(
        codes_after(&rec, "AcDbAnnotScaleObjectContextData"),
        [340, 50, 10, 20, 30, 41, 42, 43]
    );

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    match loaded.objects.get(&handle) {
        Some(ObjectType::ObjectContextData(back)) => match &back.kind {
            ObjectContextKind::BlkRef {
                rotation,
                insertion,
                scale_factor,
            } => {
                assert_eq!(*rotation, 0.5);
                assert_eq!(*insertion, Vector3::new(36.0, 1278.0, 0.0));
                assert_eq!(*scale_factor, Vector3::new(1.0, 1.0, 1.0));
            }
            other => panic!("block reference context read back as {other:?}"),
        },
        other => panic!("block reference context missing: {other:?}"),
    }
}

#[test]
fn linear_constraint_value_sets_use_autocad_groups_141_to_144() {
    // AutoCAD writes the linear, aligned, horizontal and vertical constraint
    // value sets as flags 96, range 141/142/143, count 175 and values 144. The
    // 128-based layout made AutoCAD reject the drawing ("Invalid group code 128").
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let linear = BlockLinearConstraintParameter {
        constraint: Default::default(),
        expression_name: "Ft".to_string(),
        expression_description: String::new(),
        value: 45.5,
        value_set: BlockParameterValueSet {
            description: String::new(),
            flags: 0,
            minimum: 1.0,
            maximum: 2.0,
            increment: 0.5,
            values: vec![3.0, 4.0],
        },
    };
    doc.objects.insert(
        handle,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle,
            dxf_name: "BLOCKVERTICALCONSTRAINTPARAMETER".to_string(),
            cpp_class_name: "AcDbBlockVerticalConstraintParameter".to_string(),
            data: DynamicBlockData::VerticalConstraintParameter(linear.clone()),
            ..Default::default()
        }),
    );

    let rec = record(&write_pairs(&doc), handle);
    let after = codes_after(&rec, "AcDbBlockLinearConstraintParameter");
    assert!(!after.contains(&128), "128-based value set written: {after:?}");
    let ranged = after.iter().filter(|code| (141..=144).contains(*code)).count();
    assert_eq!(ranged, 5, "range and values as 141/142/143/144: {after:?}");
    assert_eq!(
        rec.iter().filter(|(code, _)| *code == 144).count(),
        2,
        "two values in group 144"
    );

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    match loaded.objects.get(&handle) {
        Some(ObjectType::DynamicBlock(object)) => match &object.data {
            DynamicBlockData::VerticalConstraintParameter(back) => {
                assert_eq!(back.value_set, linear.value_set);
                assert_eq!(back.expression_name, "Ft");
                assert_eq!(back.value, 45.5);
            }
            other => panic!("vertical constraint read back as {other:?}"),
        },
        other => panic!("vertical constraint missing: {other:?}"),
    }
}

#[test]
fn insert_with_an_empty_attribute_sequence_keeps_its_seqend() {
    // AutoCAD writes group 66 = 1 and a bare SEQEND for an INSERT whose
    // attribute sequence holds no ATTRIB records. The sequence must survive
    // DXF and DWG round trips, or the SEQEND count drops by one per insert.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut insert = codec::entities::Insert::new("BLK", Vector3::new(1.0, 2.0, 0.0));
    insert.seqend_handle = Some(Handle::new(0x3E0));
    let insert_handle = doc
        .add_entity(EntityType::Insert(insert))
        .expect("insert added");
    let seqend = Handle::new(0x3E0);

    let pairs = write_pairs(&doc);
    let rec = record(&pairs, insert_handle);
    assert!(
        rec.iter().any(|(code, value)| *code == 66 && value.trim() == "1"),
        "group 66 = 1 for an empty attribute sequence: {rec:?}"
    );
    let seqend_at = pairs
        .iter()
        .position(|(code, value)| *code == 0 && value == "SEQEND")
        .expect("SEQEND written");
    let seqend_pairs: Pairs = pairs[seqend_at..]
        .iter()
        .take(12)
        .cloned()
        .collect();
    assert!(
        seqend_pairs.contains(&(5, format!("{:X}", seqend.value()))),
        "SEQEND keeps the source handle: {seqend_pairs:?}"
    );
    assert!(seqend_pairs.contains(&(330, format!("{:X}", insert_handle.value()))));

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    let back = loaded
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) => Some(insert.clone()),
            _ => None,
        })
        .expect("insert read back");
    assert!(back.attributes.is_empty());
    assert!(back.has_attribute_sequence(), "empty sequence read back");

    let dwg = codec::DwgWriter::write_to_vec(&doc).unwrap();
    let loaded = codec::DwgReader::from_stream(Cursor::new(dwg)).read().unwrap();
    let back = loaded
        .entities()
        .find_map(|entity| match entity {
            EntityType::Insert(insert) => Some(insert.clone()),
            _ => None,
        })
        .expect("insert read back from DWG");
    assert!(
        back.has_attribute_sequence(),
        "empty DWG sequence read back: seqend {:?} attributes {}",
        back.seqend_handle,
        back.attributes.len()
    );
}

#[test]
fn constraint_group_node_array_length_is_the_highest_node_id_plus_one() {
    // AutoCAD sizes the node array by its highest node id plus one: node ids with
    // no node are holes (Structural - Metric: 147 registered nodes, ids up to 155,
    // written as 156). A registered count there makes AutoCAD read "Premature end
    // of object". Ids 0 (root), 1, 2 and 5 are present; 3 and 4 are holes.
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    let registered = |node_id: i32, class: &str| AssocConstraintNode {
        node_id,
        class_name: class.to_string(),
        data: AssocConstraintNodeData::Geometrical {
            owner_id: 0,
            is_implied: false,
            is_active: true,
        },
        ..Default::default()
    };
    doc.objects.insert(
        handle,
        ObjectType::Associative(AssociativeObject {
            handle,
            owner,
            dxf_name: "ASSOC2DCONSTRAINTGROUP".to_string(),
            cpp_class_name: "AcDbAssoc2dConstraintGroup".to_string(),
            data: AssociativeData::ConstraintGroup(Assoc2dConstraintGroup {
                action: AssocAction {
                    class_version: 2,
                    ..Default::default()
                },
                version: 2,
                nodes: vec![
                    AssocConstraintNode::default(),
                    registered(1, "AcFixedConstraint"),
                    registered(2, "AcFixedConstraint"),
                    registered(5, "AcFixedConstraint"),
                ],
                ..Default::default()
            }),
            ..Default::default()
        }),
    );

    let rec = record(&write_pairs(&doc), handle);
    // Node array length follows the actions list (none here): group 90 = 6 after
    // the root node id 0 (root node write order: id, connections, status).
    let codes_after_group = codes_after(&rec, "AcDbAssocAction");
    assert!(codes_after_group.contains(&90));
    let counts: Vec<&str> = rec
        .iter()
        .filter(|(code, _)| *code == 90)
        .map(|(_, value)| value.trim())
        .collect();
    assert!(counts.contains(&"6"), "node array length 6 written: {counts:?}");
    assert_eq!(
        counts.iter().filter(|value| **value == "3").count(),
        1,
        "registered count 3 written once: {counts:?}"
    );

    let bytes = DxfWriter::new(&doc).write_to_vec().unwrap();
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    match loaded.objects.get(&handle) {
        Some(ObjectType::Associative(AssociativeObject {
            data: AssociativeData::ConstraintGroup(group),
            ..
        })) => {
            let ids: Vec<i32> = group.nodes.iter().map(|node| node.node_id).collect();
            assert_eq!(ids, vec![0, 1, 2, 5]);
        }
        other => panic!("constraint group read back as {other:?}"),
    }
}

#[test]
fn gradient_hatch_saved_to_r2000_is_reported_not_dropped_silently() {
    // DXF R2000 has no gradient fills: the writer drops the gradient groups, so
    // the save must report it (the warning comes from the same guard the writer uses).
    use codec::io::dxf::dxf_down_conversion_warnings;

    let mut doc = CadDocument::with_version(DxfVersion::AC1015);
    doc.add_entity(EntityType::Hatch(gradient_hatch())).unwrap();
    let warnings = dxf_down_conversion_warnings(&doc, DxfVersion::AC1015);
    assert_eq!(
        warnings,
        vec![
            "1 gradient hatch saved without the gradient (DXF R2000 has no gradient fills)"
                .to_string()
        ]
    );
    assert!(dxf_down_conversion_warnings(&doc, DxfVersion::AC1018).is_empty());
    assert!(dxf_down_conversion_warnings(&doc, DxfVersion::AC1032).is_empty());
}

#[test]
fn purge_preventer_is_written_with_its_flags_and_no_block_handle_as_autocad_does() {
    // AutoCAD writes the purge preventer as subclass + 70 flags, with no 340 block
    // handle, and reads it back. TYREX used to skip it in DXF saves.
    use codec::objects::{BlockRepresentationData, DynamicBlockData, DynamicBlockObject};

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    doc.objects.insert(
        handle,
        ObjectType::DynamicBlock(DynamicBlockObject {
            handle,
            owner,
            dxf_name: "ACDB_DYNAMICBLOCKPURGEPREVENTER_VERSION".to_string(),
            cpp_class_name: "AcDbDynamicBlockPurgePreventer".to_string(),
            data: DynamicBlockData::Representation(BlockRepresentationData {
                flags: 1,
                block: Handle::new(0xE8),
            }),
            ..Default::default()
        }),
    );
    let pairs = write_pairs(&doc);
    let rec = record(&pairs, handle);
    assert_eq!(codes_after(&rec, "AcDbDynamicBlockPurgePreventer"), vec![70]);
    assert!(rec.iter().any(|(code, value)| *code == 70 && value.trim() == "1"));
    assert!(!rec.iter().any(|(code, _)| *code == 340));

    let bytes = DxfWriter::new(&doc).write_to_vec().expect("write dxf");
    let loaded = DxfReader::from_reader(Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    let back = loaded
        .objects
        .get(&handle)
        .expect("purge preventer should read back");
    match back {
        ObjectType::DynamicBlock(object) => match &object.data {
            DynamicBlockData::Representation(value) => assert_eq!(value.flags, 1),
            other => panic!("expected representation data, got {other:?}"),
        },
        other => panic!("expected a dynamic block object, got {other:?}"),
    }
}

#[test]
fn builtin_materials_write_the_projection_groups_autocad_writes() {
    // AutoCAD's ByBlock, ByLayer and Global materials carry the six map projection
    // groups (73, 78, 172, 176, 270, 274) and the channel flags (94) only.
    use codec::objects::{Material, MaterialMap};

    let map = MaterialMap {
        projection: 1,
        ..Default::default()
    };
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    doc.objects.insert(
        handle,
        ObjectType::Material(Material {
            handle,
            owner,
            name: "ByBlock".to_string(),
            diffuse_map: map.clone(),
            specular_map: map.clone(),
            reflection_map: map.clone(),
            opacity_map: map.clone(),
            bump_map: map.clone(),
            refraction_map: map,
            channel_flags: 63,
            ..Default::default()
        }),
    );
    let pairs = write_pairs(&doc);
    let rec = record(&pairs, handle);
    assert_eq!(
        codes_after(&rec, "AcDbMaterial"),
        vec![1, 73, 78, 172, 176, 270, 274, 94]
    );
    assert!(rec.iter().any(|(code, value)| *code == 94 && value.trim() == "63"));
    assert_eq!(
        rec.iter()
            .filter(|(code, value)| *code == 73 && value.trim() == "1")
            .count(),
        1
    );
}

#[test]
fn dwg_only_objects_are_named_in_the_dxf_warnings_not_dropped_silently() {
    // An object read from a DWG with no modeled DXF form is kept in DWG saves only.
    // A DXF save must say so, not leave it out silently.
    use codec::io::dxf::dxf_down_conversion_warnings;

    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let handle = doc.allocate_handle();
    let owner = doc.header.named_objects_dict_handle;
    doc.objects.insert(
        handle,
        ObjectType::Unknown {
            type_name: "BLOCKPROPERTIESTABLE".to_string(),
            handle,
            owner,
            raw_dxf_codes: None,
            raw_dwg_data: Some(vec![1, 2, 3]),
            raw_dwg_handle_bits: 0,
            raw_dwg_version: Some(DxfVersion::AC1032),
        },
    );
    let warnings = dxf_down_conversion_warnings(&doc, DxfVersion::AC1032);
    assert_eq!(
        warnings,
        vec![
            "1 BLOCKPROPERTIESTABLE object not saved to DXF (no DXF form is modeled; DWG saves keep it)"
                .to_string()
        ]
    );
    let pairs = write_pairs(&doc);
    assert!(!pairs.iter().any(|(code, value)| *code == 5 && value == &format!("{:X}", handle.value())));
}
