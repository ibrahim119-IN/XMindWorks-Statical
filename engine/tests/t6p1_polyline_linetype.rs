//! T6-P1 item 2: the vertices and SEQEND of a polyline are written with the
//! owning polyline's linetype. AutoCAD audits a vertex whose linetype differs
//! from its owner's ("AcDb2dVertex linetype != owner's").

use codec::entities::{EntityType, Polyline2D, Polyline3D, Vertex2D};
use codec::io::dwg::dwg_stream_readers::object_reader::DwgObjectReader;
use codec::io::dwg::dwg_stream_writers::object_writer::DwgObjectWriter;
use codec::tables::LineType;
use codec::{CadDocument, DxfVersion, Vector3};

const OBJ_SEQEND: i16 = 6;
const OBJ_VERTEX_2D: i16 = 10;
const OBJ_VERTEX_3D: i16 = 11;
const OBJ_POLYLINE_2D: i16 = 15;
const OBJ_POLYLINE_3D: i16 = 16;

/// Linetype flags as the DWG common data stores them: 00 ByLayer, 11 handle.
const BYLAYER: u8 = 0b00;
const BY_HANDLE: u8 = 0b11;

/// The common linetype fields of one object record in a written DWG.
#[derive(Debug, PartialEq)]
struct Linetype {
    flags: u8,
    handle: u64,
}

/// Writes the document's objects and returns the linetype of the owner and of
/// every child record (vertex or SEQEND) whose owner is the owner.
fn owner_and_children(
    document: &CadDocument,
    owner: u64,
    owner_kind: i16,
) -> (Linetype, Vec<(i16, Linetype)>) {
    let (bytes, handles, _, _) = DwgObjectWriter::new(document).unwrap().write().unwrap();
    let reader = DwgObjectReader::new(
        bytes,
        document.version,
        handles
            .into_iter()
            .map(|(handle, offset)| (handle, i64::from(offset)))
            .collect(),
    )
    .unwrap();
    let mut owner_linetype = None;
    let mut children = Vec::new();
    for handle in reader.handles() {
        let offset = reader.offset_for(handle).unwrap() as usize;
        let (kind, mut record) = reader.read_record_at(offset).unwrap();
        let is_child = matches!(kind, OBJ_VERTEX_2D | OBJ_VERTEX_3D | OBJ_SEQEND);
        if !is_child && kind != owner_kind {
            continue;
        }
        let common = reader.read_common_entity_data(&mut record, kind);
        let linetype = Linetype {
            flags: common.linetype_flags,
            handle: common.linetype_handle,
        };
        if handle == owner {
            owner_linetype = Some(linetype);
        } else if is_child && common.owner_handle == owner {
            children.push((kind, linetype));
        }
    }
    (
        owner_linetype.expect("the owner polyline is written"),
        children,
    )
}

fn dashed_document(version: DxfVersion) -> (CadDocument, u64) {
    let mut document = CadDocument::with_version(version);
    let mut dashed = LineType::new("DASHED");
    dashed.handle = document.allocate_handle();
    let handle = dashed.handle;
    document.line_types.add(dashed).unwrap();
    (document, handle.value())
}

#[test]
fn polyline2d_vertices_and_seqend_take_the_owner_linetype() {
    for version in [
        DxfVersion::AC1015,
        DxfVersion::AC1018,
        DxfVersion::AC1021,
        DxfVersion::AC1024,
        DxfVersion::AC1032,
    ] {
        let (mut document, dashed) = dashed_document(version);
        let mut polyline = Polyline2D::new();
        for point in [(0.0, 0.0), (5.0, 0.0), (5.0, 5.0)] {
            polyline.add_vertex(Vertex2D::new(Vector3::new(point.0, point.1, 0.0)));
        }
        polyline.common.linetype = "DASHED".to_string();
        polyline.common.linetype_handle = Some(codec::Handle::new(dashed));
        let owner = document
            .add_entity(EntityType::Polyline2D(polyline))
            .unwrap()
            .value();

        let (owner_linetype, children) = owner_and_children(&document, owner, OBJ_POLYLINE_2D);
        assert_eq!(
            owner_linetype,
            Linetype {
                flags: BY_HANDLE,
                handle: dashed
            },
            "owner for {version:?}"
        );
        assert_eq!(children.len(), 4, "3 vertices and a SEQEND for {version:?}");
        for (kind, linetype) in children {
            assert_eq!(
                linetype,
                Linetype {
                    flags: BY_HANDLE,
                    handle: dashed
                },
                "child kind {kind} for {version:?}"
            );
        }
    }
}

#[test]
fn polyline3d_vertices_and_seqend_take_the_owner_linetype() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1032] {
        let (mut document, dashed) = dashed_document(version);
        let mut polyline = Polyline3D::from_points(vec![
            Vector3::new(1.0, 2.0, 3.0),
            Vector3::new(4.0, 5.0, 6.0),
            Vector3::new(7.0, 8.0, 9.0),
        ]);
        polyline.common.linetype = "DASHED".to_string();
        polyline.common.linetype_handle = Some(codec::Handle::new(dashed));
        let owner = document
            .add_entity(EntityType::Polyline3D(polyline))
            .unwrap()
            .value();

        let (owner_linetype, children) = owner_and_children(&document, owner, OBJ_POLYLINE_3D);
        assert_eq!(
            owner_linetype,
            Linetype {
                flags: BY_HANDLE,
                handle: dashed
            },
            "owner for {version:?}"
        );
        assert_eq!(children.len(), 4, "3 vertices and a SEQEND for {version:?}");
        for (kind, linetype) in children {
            assert_eq!(
                linetype,
                Linetype {
                    flags: BY_HANDLE,
                    handle: dashed
                },
                "child kind {kind} for {version:?}"
            );
        }
    }
}

#[test]
fn bylayer_polyline_children_stay_bylayer() {
    let mut document = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyline = Polyline2D::new();
    polyline.add_vertex(Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)));
    polyline.add_vertex(Vertex2D::new(Vector3::new(1.0, 0.0, 0.0)));
    let owner = document
        .add_entity(EntityType::Polyline2D(polyline))
        .unwrap()
        .value();

    let (owner_linetype, children) = owner_and_children(&document, owner, OBJ_POLYLINE_2D);
    assert_eq!(owner_linetype.flags, BYLAYER);
    assert_eq!(children.len(), 3);
    for (kind, linetype) in children {
        assert_eq!(linetype.flags, BYLAYER, "child kind {kind}");
    }
}
