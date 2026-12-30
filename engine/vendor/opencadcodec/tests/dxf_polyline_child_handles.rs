//! A 2D polyline keeps the handles of its VERTEX records and its SEQEND through
//! a DXF save and reopen, and a save never reissues a handle a drawing holds.

use std::io::Cursor;

use opencadcodec::entities::{
    EntityType, Polyline2D, Polyline3D, PolyfaceMesh, PolygonMeshEntity, Vertex2D, Vertex3DPolyline,
};
use opencadcodec::types::{DxfVersion, Handle, Vector3};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

fn write_text(doc: &CadDocument) -> String {
    String::from_utf8(
        DxfWriter::new(doc)
            .write_to_vec()
            .expect("DXF write failed"),
    )
    .expect("DXF is text")
}

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("DXF reader init failed")
        .read()
        .expect("DXF read failed")
}

/// The (record name, handle) pairs of the ENTITIES section, in order.
fn records(text: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.split("\r\n").collect();
    let start = lines
        .iter()
        .position(|line| *line == "ENTITIES")
        .expect("the DXF has an ENTITIES section");
    let end = start
        + lines[start..]
            .iter()
            .position(|line| *line == "ENDSEC")
            .expect("the ENTITIES section ends");
    let pairs: Vec<(String, String)> = lines[start + 1..end]
        .chunks_exact(2)
        .map(|pair| (pair[0].trim().to_string(), pair[1].to_string()))
        .collect();
    let mut out: Vec<(String, String)> = Vec::new();
    for (code, value) in pairs {
        if code == "0" {
            out.push((value, String::new()));
        } else if code == "5" {
            if let Some(last) = out.last_mut() {
                if last.1.is_empty() {
                    last.1 = value;
                }
            }
        }
    }
    out
}

/// Every handle the ENTITIES section writes is unique.
fn assert_entity_handles_unique(text: &str) {
    let handles: Vec<String> = records(text)
        .into_iter()
        .map(|(_, handle)| handle)
        .collect();
    let mut seen = std::collections::HashSet::new();
    for handle in &handles {
        assert!(
            seen.insert(handle.clone()),
            "handle {handle} is written by two entity records: {handles:?}"
        );
    }
}

fn polyline_with_stored_handles(first: u64) -> Polyline2D {
    let mut polyline = Polyline2D::new();
    for (offset, x) in [0.0, 10.0, 20.0].into_iter().enumerate() {
        let mut vertex = Vertex2D::new(Vector3::new(x, 0.0, 0.0));
        vertex.handle = Handle::new(first + offset as u64);
        polyline.add_vertex(vertex);
    }
    polyline.seqend_handle = Some(Handle::new(first + 3));
    polyline
}

#[test]
fn stored_vertex_and_seqend_handles_survive_a_dxf_save_and_reopen() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let owner = doc
        .add_entity(EntityType::Polyline2D(polyline_with_stored_handles(0x500)))
        .expect("the drawing takes the polyline");

    let text = write_text(&doc);
    assert_eq!(
        records(&text),
        [
            ("POLYLINE".to_string(), format!("{:X}", owner.value())),
            ("VERTEX".to_string(), "500".to_string()),
            ("VERTEX".to_string(), "501".to_string()),
            ("VERTEX".to_string(), "502".to_string()),
            ("SEQEND".to_string(), "503".to_string()),
        ],
        "the stored VERTEX and SEQEND handles are written as stored"
    );

    let reopened = read_text(&text);
    let entity = reopened.entities().next().expect("one entity");
    match entity {
        EntityType::Polyline2D(polyline) => {
            let kept: Vec<Handle> = polyline.vertices.iter().map(|v| v.handle).collect();
            assert_eq!(
                kept,
                [Handle::new(0x500), Handle::new(0x501), Handle::new(0x502)],
                "each VERTEX keeps its handle"
            );
            assert_eq!(
                polyline.seqend_handle,
                Some(Handle::new(0x503)),
                "the SEQEND keeps its handle"
            );
        }
        other => panic!("expected Polyline2D after reopen, got {other:?}"),
    }
}

#[test]
fn a_save_never_reissues_a_handle_a_polyline_keeps() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    // The first polyline holds the child handles 0x500..0x503; the second has none,
    // so the writer allocates its children. Those must not reuse the kept ones.
    doc.add_entity(EntityType::Polyline2D(polyline_with_stored_handles(0x500)))
        .expect("the drawing takes the first polyline");
    let mut bare = Polyline2D::new();
    bare.add_vertex(Vertex2D::new(Vector3::new(0.0, 0.0, 0.0)));
    bare.add_vertex(Vertex2D::new(Vector3::new(5.0, 0.0, 0.0)));
    doc.add_entity(EntityType::Polyline2D(bare))
        .expect("the drawing takes the second polyline");

    let text = write_text(&doc);
    assert_entity_handles_unique(&text);

    let reopened = read_text(&text);
    let mut kept_children = 0;
    for entity in reopened.entities() {
        if let EntityType::Polyline2D(polyline) = entity {
            for vertex in &polyline.vertices {
                if (0x500..=0x503).contains(&vertex.handle.value()) {
                    kept_children += 1;
                }
            }
        }
    }
    assert_eq!(
        kept_children, 3,
        "the first polyline's VERTEX handles are kept"
    );
}

/// A PolyfaceMesh and a PolygonMesh keep the handle of their SEQEND through a DXF save and
/// reopen: the writer writes the stored SEQEND and the reader restores it.
#[test]
fn stored_mesh_seqend_handles_survive_a_dxf_save_and_reopen() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyface = PolyfaceMesh::new();
    polyface.seqend_handle = Some(Handle::new(0x600));
    doc.add_entity(EntityType::PolyfaceMesh(polyface))
        .expect("the drawing takes the PolyfaceMesh");
    let mut mesh = PolygonMeshEntity::new();
    mesh.seqend_handle = Some(Handle::new(0x610));
    doc.add_entity(EntityType::PolygonMesh(mesh))
        .expect("the drawing takes the PolygonMesh");

    let text = write_text(&doc);
    let mut seqends: Vec<String> = records(&text)
        .into_iter()
        .filter(|(name, _)| name == "SEQEND")
        .map(|(_, handle)| handle)
        .collect();
    seqends.sort();
    assert_eq!(
        seqends,
        ["600".to_string(), "610".to_string()],
        "each mesh writes its stored SEQEND handle"
    );

    let reopened = read_text(&text);
    let mut kept: Vec<Option<Handle>> = Vec::new();
    for entity in reopened.entities() {
        match entity {
            EntityType::PolyfaceMesh(mesh) => kept.push(mesh.seqend_handle),
            EntityType::PolygonMesh(mesh) => kept.push(mesh.seqend_handle),
            _ => {}
        }
    }
    kept.sort_by_key(|handle| handle.map(|h| h.value()));
    assert_eq!(
        kept,
        [Some(Handle::new(0x600)), Some(Handle::new(0x610))],
        "each mesh keeps its SEQEND handle after reopen"
    );
}

/// A 3D polyline keeps the handles of its VERTEX records and its SEQEND through a DXF save and
/// reopen: the writer writes the stored SEQEND and the reader restores it.
#[test]
fn stored_polyline3d_seqend_survives_a_dxf_save_and_reopen() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyline = Polyline3D::new();
    for (offset, x) in [0.0, 10.0].into_iter().enumerate() {
        let mut vertex = Vertex3DPolyline::new(Vector3::new(x, 0.0, 0.0));
        vertex.handle = Handle::new(0x620 + offset as u64);
        polyline.vertices.push(vertex);
    }
    polyline.seqend_handle = Some(Handle::new(0x630));
    let owner = doc
        .add_entity(EntityType::Polyline3D(polyline))
        .expect("the drawing takes the 3D polyline");

    let text = write_text(&doc);
    assert_eq!(
        records(&text),
        [
            ("POLYLINE".to_string(), format!("{:X}", owner.value())),
            ("VERTEX".to_string(), "620".to_string()),
            ("VERTEX".to_string(), "621".to_string()),
            ("SEQEND".to_string(), "630".to_string()),
        ],
        "the stored VERTEX and SEQEND handles are written as stored"
    );

    let reopened = read_text(&text);
    let entity = reopened.entities().next().expect("one entity");
    match entity {
        EntityType::Polyline3D(polyline) => assert_eq!(
            polyline.seqend_handle,
            Some(Handle::new(0x630)),
            "the 3D polyline's SEQEND keeps its handle after reopen"
        ),
        other => panic!("expected Polyline3D after reopen, got {other:?}"),
    }
}
