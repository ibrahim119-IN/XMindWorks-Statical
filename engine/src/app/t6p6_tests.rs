//! T6-P6 regression tests: a proxy object or entity saved as DWG 2010 is written
//! the way AutoCAD writes it there (a record typed by its class, carrying the
//! payload only), and the class it was proxied from keeps its place in the
//! shrunk class table. Saves for 2018 keep the proxy header.
use codec::classes::DxfClass;
use codec::entities::{
    EntityCommon, EntityType, ExtendedEntity, ExtendedEntityData, ProxyEntityData,
};
use codec::objects::{
    AssocDimensionAssociation, AssocDimensionReference, AssociativeData, AssociativeObject,
    ObjectType, ProxyObject, ProxyPayload,
};
use codec::{CadDocument, DwgReader, DwgWriter, DxfVersion, Handle};
use std::io::Cursor;

const PROXY_OBJECT: u64 = 0x2A0;

/// Two classes the 2010 profile drops, the proxied object class at a number that
/// the renumbering moves, DIMASSOC (kept by the profile) before it, and the
/// proxied entity class after it.
fn document_with_proxied_classes() -> CadDocument {
    let mut document = CadDocument::new();
    document.classes.clear();
    let names = [
        ("T6P6FILLERONE", "CT6P6FillerOne", 499, false),
        ("T6P6FILLERTWO", "CT6P6FillerTwo", 499, false),
        ("DIMASSOC", "AcDbDimAssoc", 499, false),
        ("GRTCLAYERRULE", "GRTCLayerRule", 499, false),
        ("GRTCSCHEMA", "GRTCSchema", 498, true),
    ];
    for (index, (dxf, cpp, item, entity)) in names.into_iter().enumerate() {
        let mut class = DxfClass::new(dxf, cpp);
        class.class_number = 500 + index as i16;
        class.item_class_id = item;
        class.is_an_entity = entity;
        document.classes.push_preserving(class);
    }
    document
}

fn proxy_object(class_id: i32) -> ProxyObject {
    ProxyObject {
        handle: Handle::from(PROXY_OBJECT),
        owner: Handle::NULL,
        reactors: Vec::new(),
        xdictionary_handle: None,
        proxy_id: 499,
        class_id,
        dxf_subclass: String::new(),
        version: 13500445,
        dwg_version: 29,
        maintenance_version: 206,
        from_dxf: false,
        payload: ProxyPayload::from_bits(&[0x40, 0x90, 0x3E], 23),
        text_payload: ProxyPayload::from_bits(&[0x42, 0xCF, 0x40], 20),
        object_ids: Vec::new(),
        inline_strings: false,
    }
}

fn proxy_entity(class_id: i32) -> ExtendedEntity {
    ExtendedEntity {
        common: EntityCommon::new(),
        data: ExtendedEntityData::Proxy(ProxyEntityData {
            proxy_id: 498,
            class_id,
            dxf_subclass: String::new(),
            version: 13500445,
            dwg_version: 29,
            maintenance_version: 206,
            from_dxf: false,
            graphics: ProxyPayload::from_bytes(&[0x08, 0, 0, 0, 0, 0, 0, 0]),
            payload: ProxyPayload::from_bits(&[0x43, 0xEA, 0x6A], 24),
            text_payload: ProxyPayload::default(),
            object_ids: Vec::new(),
            inline_strings: false,
        }),
    }
}

fn round_trip(document: &CadDocument) -> CadDocument {
    let bytes = DwgWriter::write_to_vec(document).expect("DWG write");
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("DWG read")
}

#[test]
fn a_2010_dwg_writes_a_proxy_object_as_a_record_typed_by_its_class() {
    let mut document = document_with_proxied_classes();
    document.version = DxfVersion::AC1024;
    document.objects.insert(
        Handle::from(PROXY_OBJECT),
        ObjectType::ProxyObject(proxy_object(503)),
    );

    let back = round_trip(&document);

    assert!(
        !back
            .objects
            .values()
            .any(|object| matches!(object, ObjectType::ProxyObject(_))),
        "a 2010 save writes ACAD_PROXY_OBJECT records, which AutoCAD refuses"
    );
    match back.objects.get(&Handle::from(PROXY_OBJECT)) {
        Some(ObjectType::Unknown { type_name, .. }) => {
            assert_eq!(
                type_name, "GRTCLAYERRULE",
                "the record names the proxied class"
            );
        }
        other => panic!("the proxy object is missing or has another type: {other:?}"),
    }
}

#[test]
fn a_2010_dwg_writes_a_proxy_entity_as_a_record_typed_by_its_class() {
    let mut document = document_with_proxied_classes();
    document.version = DxfVersion::AC1024;
    document
        .add_entity(EntityType::Extended(Box::new(proxy_entity(504))))
        .expect("add proxy entity");

    let back = round_trip(&document);

    assert!(
        !back
            .entities()
            .any(|entity| matches!(entity, EntityType::Extended(extended) if matches!(extended.data, ExtendedEntityData::Proxy(_)))),
        "a 2010 save writes ACAD_PROXY_ENTITY records, which AutoCAD refuses"
    );
    let names: Vec<&str> = back
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Unknown(unknown) => Some(unknown.dxf_name.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(names, ["GRTCSCHEMA"], "the record names the proxied class");
}

#[test]
fn a_2018_dwg_keeps_the_proxy_object_header_and_class_number() {
    let mut document = document_with_proxied_classes();
    document.version = DxfVersion::AC1032;
    document.objects.insert(
        Handle::from(PROXY_OBJECT),
        ObjectType::ProxyObject(proxy_object(503)),
    );

    let back = round_trip(&document);

    match back.objects.get(&Handle::from(PROXY_OBJECT)) {
        Some(ObjectType::ProxyObject(value)) => {
            assert_eq!(value.class_id, 503);
            assert_eq!(value.dwg_version, 29);
            assert_eq!(value.maintenance_version, 206);
            assert_eq!(value.payload.bit_count, 23);
            assert_eq!(value.payload.data(), vec![0x40, 0x90, 0x3E]);
        }
        other => panic!("the 2018 proxy object was not kept as a proxy: {other:?}"),
    }
}

/// A DIMASSOC reference as AutoCAD lays it out: the main-subentity block only with
/// xref handles and the intersection block only for osnap 6 and 11 with
/// intersection objects. Fields a layout omits stay at their defaults.
fn osnap_reference(
    osnap_type: u8,
    with_xref: bool,
    with_intersection: bool,
    has_last_point_reference: bool,
) -> AssocDimensionReference {
    let (xrefs, main_subent_type, main_gs_marker, xref_paths) = if with_xref {
        (
            vec![Handle::from(0x1DAE1A)],
            2,
            3,
            vec!["XREF-A.DWG".to_string()],
        )
    } else {
        (Vec::new(), 0, 0, Vec::new())
    };
    let (
        intersection_objects,
        intersection_subent_type,
        intersection_gs_marker,
        intersection_xref_paths,
    ) = if with_intersection && matches!(osnap_type, 6 | 11) {
        (
            vec![Handle::from(0x1E321F), Handle::from(0x1E3220)],
            2,
            1,
            vec!["XREF-B.DWG".to_string()],
        )
    } else {
        (Vec::new(), 0, 0, Vec::new())
    };
    AssocDimensionReference {
        class_name: "AcDbOsnapPointRef".to_string(),
        osnap_type,
        xrefs,
        main_subent_type,
        main_gs_marker,
        xref_paths,
        osnap_distance: 1.25,
        osnap_point: codec::Vector3::new(4.0, 5.0, 6.0),
        intersection_objects,
        intersection_subent_type,
        intersection_gs_marker,
        intersection_xref_paths,
        has_last_point_reference,
    }
}

/// One DIMASSOC object per osnap type, with and without an xref and intersection
/// objects, then one object whose two slots hold a chain of references.
fn every_osnap_document() -> (CadDocument, Vec<(Handle, AssocDimensionAssociation)>) {
    let mut document = CadDocument::new();
    document.classes.clear();
    let mut class = DxfClass::new("DIMASSOC", "AcDbDimAssoc");
    class.class_number = 500;
    class.item_class_id = 499;
    document.classes.push_preserving(class);
    let mut expected = Vec::new();
    let mut handle = 0x3A0u64;
    for osnap_type in [0u8, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13] {
        for with_xref in [false, true] {
            for with_intersection in [false, true] {
                let association = AssocDimensionAssociation {
                    associativity: 1,
                    trans_space: false,
                    rotated_type: 0,
                    dimension: Handle::from(0x2B0),
                    references: [
                        vec![osnap_reference(
                            osnap_type,
                            with_xref,
                            with_intersection,
                            false,
                        )],
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                    ],
                };
                expected.push((Handle::from(handle), association));
                handle += 1;
            }
        }
    }
    let chained = AssocDimensionAssociation {
        associativity: 3,
        trans_space: true,
        rotated_type: 1,
        dimension: Handle::from(0x2B1),
        references: [
            vec![
                osnap_reference(8, true, false, true),
                osnap_reference(1, false, false, false),
            ],
            vec![osnap_reference(11, true, true, false)],
            Vec::new(),
            Vec::new(),
        ],
    };
    expected.push((Handle::from(handle), chained));
    for (object_handle, association) in &expected {
        document.objects.insert(
            *object_handle,
            ObjectType::Associative(AssociativeObject {
                handle: *object_handle,
                owner: Handle::NULL,
                reactors: Vec::new(),
                xdictionary_handle: None,
                dxf_name: "DIMASSOC".to_string(),
                cpp_class_name: "AcDbDimAssoc".to_string(),
                data: AssociativeData::DimensionAssociation(association.clone()),
                source_version: None,
            }),
        );
    }
    (document, expected)
}

/// Asserts every expected DIMASSOC object reads back equal, naming the first one
/// that does not.
fn assert_dimassocs_read_back(
    back: &CadDocument,
    expected: &[(Handle, AssocDimensionAssociation)],
    label: &str,
) {
    for (object_handle, association) in expected {
        match back.objects.get(object_handle) {
            Some(ObjectType::Associative(object)) => assert_eq!(
                object.data,
                AssociativeData::DimensionAssociation(association.clone()),
                "{label}: DIMASSOC {object_handle:?} changed on the way back"
            ),
            other => panic!("{label}: DIMASSOC {object_handle:?} is {other:?}"),
        }
    }
}

#[test]
fn every_osnap_type_round_trips_through_dwg_2018_and_2010() {
    let (mut document, expected) = every_osnap_document();
    document.version = DxfVersion::AC1032;
    assert_dimassocs_read_back(&round_trip(&document), &expected, "DWG 2018");
    document.version = DxfVersion::AC1024;
    assert_dimassocs_read_back(&round_trip(&document), &expected, "DWG 2010");
}

#[test]
fn every_osnap_type_round_trips_through_dxf() {
    let (document, expected) = every_osnap_document();
    let bytes = codec::DxfWriter::new(&document)
        .write_to_vec()
        .expect("write DXF");
    let back = codec::DxfReader::from_reader(Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_dimassocs_read_back(&back, &expected, "DXF");
}

/// AutoCAD's DXF writes the main-subentity codes (73, 91, 301) only with xref
/// handles and the intersection codes (74, 92, 302) only with intersection
/// objects, whatever the osnap type. The document holds 30 references with an
/// xref (30 handles, code 331) and 5 with intersection objects (10 handles, 332).
#[test]
fn dimassoc_dxf_writes_optional_blocks_only_with_their_handles_as_autocad() {
    let (document, _) = every_osnap_document();
    let bytes = codec::DxfWriter::new(&document)
        .write_to_vec()
        .expect("write DXF");
    let text = String::from_utf8(bytes).expect("DXF is text");
    // DXF is written as code/value pairs. Count the codes inside the DIMASSOC
    // objects only (other objects also use 73, 74 and 331).
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut codes_in_dimassoc: Vec<&str> = Vec::new();
    let mut inside = false;
    for pair in lines.chunks(2) {
        let [code, value] = pair else { break };
        if *code == "0" {
            inside = *value == "DIMASSOC";
        }
        if inside {
            codes_in_dimassoc.push(code);
        }
    }
    let count = |code: &str| codes_in_dimassoc.iter().filter(|c| **c == code).count();
    assert_eq!(count("331"), 30, "xref handles");
    assert_eq!(
        count("73"),
        30,
        "main-subentity codes follow the xref handles"
    );
    assert_eq!(count("332"), 10, "intersection handles");
    assert_eq!(
        count("74"),
        5,
        "intersection codes follow the intersection objects"
    );
}

const ACTION: u64 = 0x500;
const ARRAY_BODY: u64 = 0x501;
const OWNED_PARAMETER: u64 = 0x502;

/// A class-2 array action (AutoCAD 2018) with one owned parameter and one value, its
/// array action body and the owned vertex parameter.
fn array_action_document(action_body: u64) -> CadDocument {
    use codec::objects::{
        AssocAction, AssocActionBody, AssocActionParam, AssocArrayActionBody,
        AssocParamBasedActionBody, AssocSingleDependencyActionParam, AssocValueParam,
        AssocVertexActionParam,
    };
    let mut document = CadDocument::new();
    document.classes.clear();
    for (index, name) in [
        "ACDBASSOCACTION",
        "ACDBASSOCARRAYACTIONBODY",
        "ACDBASSOCVERTEXACTIONPARAM",
    ]
    .into_iter()
    .enumerate()
    {
        let mut class = DxfClass::new(name, name);
        class.class_number = 500 + index as i16;
        class.item_class_id = 499;
        document.classes.push_preserving(class);
    }
    let associative = |handle: u64, data: AssociativeData, dxf_name: &str| {
        ObjectType::Associative(AssociativeObject {
            handle: Handle::from(handle),
            owner: Handle::NULL,
            reactors: Vec::new(),
            xdictionary_handle: None,
            dxf_name: dxf_name.to_string(),
            cpp_class_name: dxf_name.to_string(),
            data,
            source_version: None,
        })
    };
    let value = AssocValueParam {
        name: "AlignItems".to_string(),
        ..Default::default()
    };
    document.objects.insert(
        Handle::from(ACTION),
        associative(
            ACTION,
            AssociativeData::Action(AssocAction {
                class_version: 2,
                action_body: Handle::from(action_body),
                owned_parameters: vec![Handle::from(OWNED_PARAMETER)],
                values: vec![value],
                ..Default::default()
            }),
            "ACDBASSOCACTION",
        ),
    );
    document.objects.insert(
        Handle::from(ARRAY_BODY),
        associative(
            ARRAY_BODY,
            AssociativeData::ArrayActionBody(AssocArrayActionBody {
                action_body: AssocActionBody { version: 2 },
                parameter_body: AssocParamBasedActionBody::default(),
                version: 1,
                parameter_block: "AcDbAssocArrayRectangularParameters".to_string(),
                item_list_version: 0,
                item_class: "AcDbAssocArrayItem".to_string(),
                items: Vec::new(),
                transform: [0.0; 16],
            }),
            "ACDBASSOCARRAYACTIONBODY",
        ),
    );
    document.objects.insert(
        Handle::from(OWNED_PARAMETER),
        associative(
            OWNED_PARAMETER,
            AssociativeData::VertexActionParam(AssocVertexActionParam {
                single_dependency: AssocSingleDependencyActionParam {
                    action_param: AssocActionParam {
                        is_r2013: 1,
                        version: 0,
                        name: "BaseNormal".to_string(),
                    },
                    ..Default::default()
                },
                point: codec::Vector3::new(0.0, 0.0, 1.0),
            }),
            "ACDBASSOCVERTEXACTIONPARAM",
        ),
    );
    document
}

fn associative_data(document: &CadDocument, handle: u64) -> AssociativeData {
    match document.objects.get(&Handle::from(handle)) {
        Some(ObjectType::Associative(object)) => object.data.clone(),
        other => panic!("associative object {handle:#X} is {other:?}"),
    }
}

#[test]
fn a_2010_dwg_moves_action_parameters_into_the_array_body_as_autocad() {
    let mut document = array_action_document(ARRAY_BODY);
    document.version = DxfVersion::AC1024;
    let back = round_trip(&document);

    let AssociativeData::Action(action) = associative_data(&back, ACTION) else {
        panic!("the action is not an action")
    };
    assert_eq!(
        action.class_version, 1,
        "AutoCAD's 2010 layout has no class-2 action"
    );
    assert!(action.owned_parameters.is_empty() && action.values.is_empty());

    let AssociativeData::ArrayActionBody(body) = associative_data(&back, ARRAY_BODY) else {
        panic!("the array body is not an array body")
    };
    assert_eq!(body.action_body.version, 1);
    assert_eq!(
        body.parameter_body.dependencies,
        vec![Handle::from(OWNED_PARAMETER)]
    );
    assert_eq!(body.parameter_body.values.len(), 1);
    assert_eq!(body.parameter_body.values[0].name, "AlignItems");

    let AssociativeData::VertexActionParam(param) = associative_data(&back, OWNED_PARAMETER) else {
        panic!("the parameter is not a vertex parameter")
    };
    assert_eq!(param.single_dependency.action_param.is_r2013, 0);
}

#[test]
fn a_2018_dwg_keeps_action_parameters_in_the_action() {
    let mut document = array_action_document(ARRAY_BODY);
    document.version = DxfVersion::AC1032;
    let back = round_trip(&document);

    let AssociativeData::Action(action) = associative_data(&back, ACTION) else {
        panic!("the action is not an action")
    };
    assert_eq!(action.class_version, 2);
    assert_eq!(action.owned_parameters, vec![Handle::from(OWNED_PARAMETER)]);
    assert_eq!(action.values.len(), 1);
    let AssociativeData::VertexActionParam(param) = associative_data(&back, OWNED_PARAMETER) else {
        panic!("the parameter is not a vertex parameter")
    };
    assert_eq!(param.single_dependency.action_param.is_r2013, 1);
}

#[test]
fn a_2010_save_reports_action_parameters_with_no_array_body_to_keep() {
    // The action's body is not in the document: its parameters have no block to move to.
    let mut document = array_action_document(0x600);
    document.version = DxfVersion::AC1024;
    assert_eq!(
        codec::DwgWriter::associative_parameters_left_out(&document),
        1
    );
    assert_eq!(
        crate::io::dropped_on_save_count(&document, DxfVersion::AC1024, false),
        1
    );
    assert_eq!(
        codec::DwgWriter::associative_parameters_left_out(&array_action_document(ARRAY_BODY)),
        0,
        "an action of an array body keeps its parameters"
    );
}
