//! A DWG save keeps the VERTEX and SEQEND handles a polyline stores, and a polyline that stores
//! none gets its handles on the first save and keeps them on the next. A 3D polyline vertex keeps
//! the layer it names.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Polyline2D, Polyline3D, Vertex2D, Vertex3DPolyline};
use opencadcodec::tables::Layer;
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter, Handle};

fn save_and_reopen(document: &CadDocument) -> CadDocument {
    let bytes = DwgWriter::write_to_vec(document).expect("the drawing saves to DWG");
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("the DWG reads back")
}

fn polyline2d(vertex_handles: [Handle; 2], seqend: Option<Handle>) -> EntityType {
    let mut polyline = Polyline2D::new();
    polyline.vertices = vertex_handles
        .into_iter()
        .zip([(0.0, 0.0), (10.0, 5.0)])
        .map(|(handle, (x, y))| {
            let mut vertex = Vertex2D::new(Vector3::new(x, y, 0.0));
            vertex.handle = handle;
            vertex
        })
        .collect();
    polyline.seqend_handle = seqend;
    EntityType::Polyline2D(polyline)
}

fn first_polyline2d(document: &CadDocument) -> &Polyline2D {
    document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Polyline2D(polyline) => Some(polyline),
            _ => None,
        })
        .expect("the drawing holds a 2D polyline")
}

fn first_polyline3d(document: &CadDocument) -> &Polyline3D {
    document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Polyline3D(polyline) => Some(polyline),
            _ => None,
        })
        .expect("the drawing holds a 3D polyline")
}

fn vertex_handles(polyline: &Polyline2D) -> Vec<Handle> {
    polyline
        .vertices
        .iter()
        .map(|vertex| vertex.handle)
        .collect()
}

#[test]
fn stored_2d_polyline_handles_survive_a_save_and_reopen() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1018] {
        let mut document = CadDocument::with_version(version);
        document
            .add_entity(polyline2d(
                [Handle::new(0x40), Handle::new(0x41)],
                Some(Handle::new(0x42)),
            ))
            .expect("the drawing takes the polyline");

        let reopened = save_and_reopen(&document);
        let polyline = first_polyline2d(&reopened);
        assert_eq!(
            vertex_handles(polyline),
            vec![Handle::new(0x40), Handle::new(0x41)],
            "{version:?}: the VERTEX handles changed"
        );
        assert_eq!(
            polyline.seqend_handle,
            Some(Handle::new(0x42)),
            "{version:?}: the SEQEND handle changed"
        );
    }
}

#[test]
fn a_2d_polyline_without_handles_gets_them_on_the_first_save_and_keeps_them() {
    let mut document = CadDocument::with_version(DxfVersion::AC1015);
    document
        .add_entity(polyline2d([Handle::NULL, Handle::NULL], None))
        .expect("the drawing takes the polyline");

    let first = save_and_reopen(&document);
    let polyline = first_polyline2d(&first);
    let assigned = vertex_handles(polyline);
    let seqend = polyline
        .seqend_handle
        .expect("the first save writes a SEQEND handle");
    assert!(
        assigned.iter().all(|handle| !handle.is_null()) && !seqend.is_null(),
        "every VERTEX and the SEQEND get a handle"
    );

    let second = save_and_reopen(&first);
    let polyline = first_polyline2d(&second);
    assert_eq!(
        vertex_handles(polyline),
        assigned,
        "VERTEX handles changed on the second save"
    );
    assert_eq!(
        polyline.seqend_handle,
        Some(seqend),
        "SEQEND changed on the second save"
    );
}

#[test]
fn a_3d_polyline_keeps_its_seqend_handle_and_vertex_layer() {
    let mut document = CadDocument::with_version(DxfVersion::AC1015);
    document
        .layers
        .add(Layer::new("WALLS"))
        .expect("the drawing takes the layer");
    let mut polyline = Polyline3D::new();
    polyline.vertices = vec![
        Vertex3DPolyline {
            handle: Handle::new(0x40),
            layer: "WALLS".to_string(),
            position: Vector3::new(0.0, 0.0, 0.0),
            flags: 32,
        },
        Vertex3DPolyline {
            handle: Handle::new(0x41),
            layer: "0".to_string(),
            position: Vector3::new(10.0, 5.0, 3.0),
            flags: 32,
        },
    ];
    polyline.seqend_handle = Some(Handle::new(0x42));
    document
        .add_entity(EntityType::Polyline3D(polyline))
        .expect("the drawing takes the polyline");

    let reopened = save_and_reopen(&document);
    let polyline = first_polyline3d(&reopened);
    assert_eq!(polyline.seqend_handle, Some(Handle::new(0x42)));
    assert_eq!(polyline.vertices[0].handle, Handle::new(0x40));
    assert_eq!(polyline.vertices[0].layer, "WALLS");
}
