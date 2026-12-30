//! A DWG save writes each handle once. The owner, VERTEX and SEQEND handles of
//! polylines and meshes stay distinct from one another and from every other
//! object, also when a SEQEND has no stored handle and the writer must issue one.

use std::io::Cursor;

use opencadcodec::entities::{
    EntityCommon, EntityType, PolyfaceFace, PolyfaceMesh, PolyfaceVertex, PolygonMeshEntity,
    PolygonMeshVertex, Polyline2D, Polyline3D, Vertex2D, Vertex3DPolyline,
};
use opencadcodec::types::{DxfVersion, Handle, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter};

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

/// The handle of every entity and every VERTEX, face and SEQEND a drawing holds.
fn every_handle(document: &CadDocument) -> Vec<Handle> {
    let mut handles = Vec::new();
    for entity in document.entities() {
        handles.push(entity.common().handle);
        match entity {
            EntityType::Polyline2D(polyline) => {
                handles.extend(polyline.vertices.iter().map(|vertex| vertex.handle));
                handles.extend(polyline.seqend_handle);
            }
            EntityType::Polyline3D(polyline) => {
                handles.extend(polyline.vertices.iter().map(|vertex| vertex.handle));
                handles.extend(polyline.seqend_handle);
            }
            EntityType::PolyfaceMesh(mesh) => {
                handles.extend(mesh.vertices.iter().map(|vertex| vertex.common.handle));
                handles.extend(mesh.faces.iter().map(|face| face.common.handle));
                handles.extend(mesh.seqend_handle);
            }
            EntityType::PolygonMesh(mesh) => {
                handles.extend(mesh.vertices.iter().map(|vertex| vertex.common.handle));
                handles.extend(mesh.seqend_handle);
            }
            _ => {}
        }
    }
    handles
}

fn assert_every_handle_is_set_and_unique(document: &CadDocument, context: &str) {
    let handles = every_handle(document);
    assert!(
        handles.iter().all(|handle| !handle.is_null()),
        "{context}: a record has no handle: {handles:?}"
    );
    let mut sorted = handles.clone();
    sorted.sort();
    sorted.dedup();
    assert_eq!(
        sorted.len(),
        handles.len(),
        "{context}: a handle names two records: {handles:?}"
    );
}

fn polyline2d_with_vertex_handles(vertex_handles: [u64; 2]) -> EntityType {
    let mut polyline = Polyline2D::new();
    polyline.vertices = vertex_handles
        .into_iter()
        .zip([(0.0, 0.0), (10.0, 5.0)])
        .map(|(handle, (x, y))| {
            let mut vertex = Vertex2D::new(Vector3::new(x, y, 0.0));
            vertex.handle = Handle::new(handle);
            vertex
        })
        .collect();
    polyline.seqend_handle = None;
    EntityType::Polyline2D(polyline)
}

fn polyline3d_with_vertex_handles(vertex_handles: [u64; 2]) -> EntityType {
    let mut polyline = Polyline3D::new();
    polyline.vertices = vertex_handles
        .into_iter()
        .zip([(0.0, 0.0, 0.0), (10.0, 5.0, 3.0)])
        .map(|(handle, (x, y, z))| Vertex3DPolyline {
            handle: Handle::new(handle),
            layer: "0".to_string(),
            position: Vector3::new(x, y, z),
            flags: 32,
        })
        .collect();
    polyline.seqend_handle = None;
    EntityType::Polyline3D(polyline)
}

fn polyface_mesh_with_vertex_handles(vertex_handles: [u64; 3]) -> EntityType {
    let mut mesh = PolyfaceMesh::new();
    mesh.vertices = vertex_handles
        .into_iter()
        .enumerate()
        .map(|(i, handle)| PolyfaceVertex {
            common: common_with(handle),
            ..PolyfaceVertex::new(Vector3::new(i as f64, 0.0, 0.0))
        })
        .collect();
    mesh.faces = vec![PolyfaceFace {
        common: common_with(0x70),
        flags: Default::default(),
        index1: 1,
        index2: 2,
        index3: 3,
        index4: 0,
        color: None,
    }];
    mesh.seqend_handle = None;
    EntityType::PolyfaceMesh(mesh)
}

fn polygon_mesh_with_vertex_handles(vertex_handles: [u64; 2]) -> EntityType {
    let mut mesh = PolygonMeshEntity::new();
    mesh.m_vertex_count = 2;
    mesh.n_vertex_count = 1;
    mesh.vertices = vertex_handles
        .into_iter()
        .map(|handle| PolygonMeshVertex {
            common: common_with(handle),
            location: Vector3::new(handle as f64, 0.0, 0.0),
            flags: 0,
        })
        .collect();
    mesh.seqend_handle = None;
    EntityType::PolygonMesh(mesh)
}

#[test]
fn polylines_and_meshes_without_stored_seqend_handles_get_unique_handles() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1018, DxfVersion::AC1032] {
        let mut document = CadDocument::with_version(version);
        // Owners and vertices carry the low handles, so a SEQEND the writer issues
        // from the allocator must not land on one of them.
        document
            .add_entity(polyline2d_with_vertex_handles([0x40, 0x41]))
            .expect("the drawing takes the 2D polyline");
        document
            .add_entity(polyline3d_with_vertex_handles([0x42, 0x43]))
            .expect("the drawing takes the 3D polyline");
        document
            .add_entity(polyface_mesh_with_vertex_handles([0x44, 0x45, 0x46]))
            .expect("the drawing takes the polyface mesh");
        document
            .add_entity(polygon_mesh_with_vertex_handles([0x47, 0x48]))
            .expect("the drawing takes the polygon mesh");

        let saved = reopen(&document);
        assert_every_handle_is_set_and_unique(&saved, &format!("{version:?} after save"));
        for entity in saved.entities() {
            match entity {
                EntityType::Polyline3D(polyline) => assert!(
                    polyline.seqend_handle.is_some(),
                    "{version:?}: the 3D polyline keeps a SEQEND"
                ),
                EntityType::PolyfaceMesh(mesh) => assert!(
                    mesh.seqend_handle.is_some(),
                    "{version:?}: the polyface mesh keeps a SEQEND"
                ),
                _ => {}
            }
        }
    }
}
