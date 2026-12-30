//! DWG save and reopen for an empty Body, and for the sub-record handles of a
//! PolyfaceMesh and a PolygonMesh: the mesh's owner, its vertices, its faces and
//! its SEQEND keep the handles they were given.

use opencadcodec::{
    entities::{
        Body, EntityCommon, EntityType, PolyfaceFace, PolyfaceMesh, PolyfaceVertex,
        PolygonMeshEntity, PolygonMeshVertex,
    },
    types::{DxfVersion, Handle, Vector3},
    CadDocument, DwgReader, DwgWriter,
};
use std::io::Cursor;

fn reopen(document: &CadDocument) -> CadDocument {
    let bytes = DwgWriter::write_to_vec(document).expect("the DWG writer accepts the drawing");
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("the DWG reader reads the saved drawing back")
}

fn common_with(handle: u64) -> EntityCommon {
    let mut common = EntityCommon::new();
    common.handle = Handle::new(handle);
    common
}

fn polyface_vertex(handle: u64, x: f64) -> PolyfaceVertex {
    PolyfaceVertex {
        common: common_with(handle),
        ..PolyfaceVertex::new(Vector3::new(x, 0.0, 0.0))
    }
}

fn polyface_face(handle: u64) -> PolyfaceFace {
    PolyfaceFace {
        common: common_with(handle),
        flags: Default::default(),
        index1: 1,
        index2: 2,
        index3: 3,
        index4: 0,
        color: None,
    }
}

#[test]
fn empty_body_is_kept_by_a_dwg_round_trip() {
    for version in [
        DxfVersion::AC1015,
        DxfVersion::AC1018,
        DxfVersion::AC1024,
        DxfVersion::AC1027,
        DxfVersion::AC1032,
    ] {
        let mut document = CadDocument::with_version(version);
        document
            .add_entity(EntityType::Body(Body::new()))
            .expect("the drawing takes the body");
        let saved = reopen(&document);
        let bodies = saved
            .entities()
            .filter(|entity| matches!(entity, EntityType::Body(_)))
            .count();
        assert_eq!(
            bodies, 1,
            "{version:?}: the empty body is kept after a DWG save and reopen"
        );
    }
}

#[test]
fn polyface_mesh_keeps_its_owner_vertex_face_and_seqend_handles() {
    let mut document = CadDocument::with_version(DxfVersion::AC1032);
    let mut mesh = PolyfaceMesh::new();
    mesh.vertices = vec![
        polyface_vertex(0x40, 0.0),
        polyface_vertex(0x41, 1.0),
        polyface_vertex(0x42, 0.0),
    ];
    mesh.faces = vec![polyface_face(0x43)];
    mesh.seqend_handle = Some(Handle::new(0x44));
    let owner = document
        .add_entity(EntityType::PolyfaceMesh(mesh))
        .expect("the drawing takes the mesh");

    let saved = reopen(&document);
    let reopened = saved
        .entities()
        .find_map(|entity| match entity {
            EntityType::PolyfaceMesh(mesh) => Some(mesh),
            _ => None,
        })
        .expect("the mesh is kept after a DWG save and reopen");
    assert_eq!(reopened.common.handle, owner, "the mesh keeps its handle");
    let vertex_handles: Vec<Handle> = reopened
        .vertices
        .iter()
        .map(|vertex| vertex.common.handle)
        .collect();
    assert_eq!(
        vertex_handles,
        [Handle::new(0x40), Handle::new(0x41), Handle::new(0x42)],
        "the vertices keep their handles"
    );
    let face_handles: Vec<Handle> = reopened
        .faces
        .iter()
        .map(|face| face.common.handle)
        .collect();
    assert_eq!(
        face_handles,
        [Handle::new(0x43)],
        "the face keeps its handle"
    );
    assert_eq!(
        reopened.seqend_handle,
        Some(Handle::new(0x44)),
        "the SEQEND keeps its handle"
    );
}

#[test]
fn polygon_mesh_keeps_its_owner_vertex_and_seqend_handles() {
    let mut document = CadDocument::with_version(DxfVersion::AC1032);
    let mut mesh = PolygonMeshEntity::new();
    mesh.m_vertex_count = 2;
    mesh.n_vertex_count = 1;
    mesh.vertices = [0x40, 0x41]
        .into_iter()
        .map(|handle| PolygonMeshVertex {
            common: common_with(handle),
            location: Vector3::new(handle as f64, 0.0, 0.0),
            flags: 0,
        })
        .collect();
    mesh.seqend_handle = Some(Handle::new(0x42));
    let owner = document
        .add_entity(EntityType::PolygonMesh(mesh))
        .expect("the drawing takes the mesh");

    let saved = reopen(&document);
    let reopened = saved
        .entities()
        .find_map(|entity| match entity {
            EntityType::PolygonMesh(mesh) => Some(mesh),
            _ => None,
        })
        .expect("the mesh is kept after a DWG save and reopen");
    assert_eq!(reopened.common.handle, owner, "the mesh keeps its handle");
    let vertex_handles: Vec<Handle> = reopened
        .vertices
        .iter()
        .map(|vertex| vertex.common.handle)
        .collect();
    assert_eq!(
        vertex_handles,
        [Handle::new(0x40), Handle::new(0x41)],
        "the vertices keep their handles"
    );
    assert_eq!(
        reopened.seqend_handle,
        Some(Handle::new(0x42)),
        "the SEQEND keeps its handle"
    );
}

#[test]
fn meshes_without_vertices_keep_their_stored_seqend_handle() {
    let mut document = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyface = PolyfaceMesh::new();
    polyface.seqend_handle = Some(Handle::new(0x50));
    document
        .add_entity(EntityType::PolyfaceMesh(polyface))
        .expect("the drawing takes the mesh");
    let mut polygon = PolygonMeshEntity::new();
    polygon.seqend_handle = Some(Handle::new(0x51));
    document
        .add_entity(EntityType::PolygonMesh(polygon))
        .expect("the drawing takes the mesh");

    let saved = reopen(&document);
    let polyface_seqend = saved.entities().find_map(|entity| match entity {
        EntityType::PolyfaceMesh(mesh) => Some(mesh.seqend_handle),
        _ => None,
    });
    let polygon_seqend = saved.entities().find_map(|entity| match entity {
        EntityType::PolygonMesh(mesh) => Some(mesh.seqend_handle),
        _ => None,
    });
    assert_eq!(polyface_seqend, Some(Some(Handle::new(0x50))));
    assert_eq!(polygon_seqend, Some(Some(Handle::new(0x51))));
}
