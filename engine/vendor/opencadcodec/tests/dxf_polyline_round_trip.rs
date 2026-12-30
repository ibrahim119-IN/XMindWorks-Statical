//! DXF save and reopen of the polyline family.
//!
//! A heavy 2D POLYLINE stays POLYLINE with its VERTEX and SEQEND records at
//! every DXF version that has POLYLINE (AutoCAD 2000 and 2018 keep it so in
//! their own saves). A POLYLINE's own handle survives a save and a reopen, and
//! the handles a save writes for its child records never collide with each
//! other or with the owner.

use std::io::Cursor;

use opencadcodec::entities::{
    EntityType, Polyline, Polyline2D, Polyline3D, Vertex2D, Vertex3D, Vertex3DPolyline,
};
use opencadcodec::types::{DxfVersion, Vector3};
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

/// The ENTITIES section as (code, value) pairs, so a value that happens to read
/// `5` is never taken for a group code.
fn entity_pairs(text: &str) -> Vec<(String, String)> {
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
    lines[start + 1..end]
        .chunks_exact(2)
        .map(|pair| (pair[0].trim().to_string(), pair[1].to_string()))
        .collect()
}

/// The record names and handles (group 5) of the ENTITIES section, in order.
fn records(text: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for (code, value) in entity_pairs(text) {
        if code == "0" {
            out.push((value.clone(), String::new()));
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

fn record_names(text: &str) -> Vec<String> {
    records(text).into_iter().map(|(name, _)| name).collect()
}

/// Every handle the ENTITIES section writes must be unique: an owner, each of
/// its VERTEX records and its SEQEND each carry their own.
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

fn heavy_polyline() -> Polyline2D {
    let mut polyline = Polyline2D::new();
    polyline.start_width = 0.5;
    polyline.elevation = 2.0;
    polyline.close();
    let mut first = Vertex2D::new(Vector3::new(0.0, 0.0, 2.0));
    first.bulge = 0.5;
    polyline.add_vertex(first);
    let mut second = Vertex2D::new(Vector3::new(10.0, 0.0, 2.0));
    second.start_width = 1.0;
    second.end_width = 0.25;
    polyline.add_vertex(second);
    polyline.add_vertex(Vertex2D::new(Vector3::new(10.0, 10.0, 2.0)));
    polyline
}

#[test]
fn heavy_2d_polyline_stays_polyline_at_2000_and_2018() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1032] {
        let mut doc = CadDocument::with_version(version);
        let handle = doc
            .add_entity(EntityType::Polyline2D(heavy_polyline()))
            .expect("the drawing takes the polyline");

        let text = write_text(&doc);
        assert_eq!(
            record_names(&text),
            ["POLYLINE", "VERTEX", "VERTEX", "VERTEX", "SEQEND"],
            "{version:?}: a heavy 2D polyline is written as POLYLINE, VERTEX and SEQEND"
        );
        assert_entity_handles_unique(&text);

        let reopened = read_text(&text);
        let entities: Vec<&EntityType> = reopened.entities().collect();
        assert_eq!(entities.len(), 1, "{version:?}: one entity after reopen");
        match entities[0] {
            EntityType::Polyline2D(polyline) => {
                assert_eq!(
                    polyline.common.handle, handle,
                    "{version:?}: the polyline keeps its handle"
                );
                assert_eq!(polyline.vertices.len(), 3, "{version:?}: vertex count");
                assert_eq!(polyline.vertices[1].start_width, 1.0);
                assert_eq!(polyline.vertices[1].end_width, 0.25);
                assert_eq!(polyline.vertices[0].bulge, 0.5);
                assert!(polyline.is_closed(), "{version:?}: closed flag survives");
            }
            other => panic!("{version:?}: expected Polyline2D after reopen, got {other:?}"),
        }

        let again = write_text(&reopened);
        assert_eq!(
            record_names(&again),
            record_names(&text),
            "{version:?}: the reopened drawing writes the same records"
        );
        assert_entity_handles_unique(&again);
    }
}

#[test]
fn polyline3d_keeps_its_handle_and_child_handles_do_not_collide() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyline = Polyline3D::new();
    polyline.vertices = vec![
        Vertex3DPolyline::new(Vector3::new(0.0, 0.0, 0.0)),
        Vertex3DPolyline::new(Vector3::new(10.0, 5.0, 3.0)),
    ];
    let handle = doc
        .add_entity(EntityType::Polyline3D(polyline))
        .expect("the drawing takes the polyline");

    let first = write_text(&doc);
    assert_entity_handles_unique(&first);
    let reopened = read_text(&first);
    match reopened.entities().next().expect("one entity") {
        EntityType::Polyline3D(polyline) => {
            assert_eq!(polyline.common.handle, handle, "the owner keeps its handle");
        }
        other => panic!("expected Polyline3D after reopen, got {other:?}"),
    }

    // The second save reuses the vertex handles the first save wrote, so its
    // SEQEND must be allocated above them.
    let second = write_text(&reopened);
    assert_entity_handles_unique(&second);
    assert_eq!(record_names(&second), record_names(&first));
}

#[test]
fn legacy_polyline_keeps_its_handle_through_dxf() {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut polyline = Polyline::new();
    polyline.vertices = vec![
        Vertex3D::from_coords(0.0, 0.0, 0.0),
        Vertex3D::from_coords(10.0, 5.0, 3.0),
    ];
    let handle = doc
        .add_entity(EntityType::Polyline(polyline))
        .expect("the drawing takes the polyline");

    let first = write_text(&doc);
    assert_entity_handles_unique(&first);
    let reopened = read_text(&first);
    let entities: Vec<&EntityType> = reopened.entities().collect();
    assert_eq!(entities.len(), 1);
    assert_eq!(
        entities[0].common().handle,
        handle,
        "the owner keeps its handle"
    );

    let second = write_text(&reopened);
    assert_entity_handles_unique(&second);
    assert_eq!(record_names(&second), record_names(&first));
}
