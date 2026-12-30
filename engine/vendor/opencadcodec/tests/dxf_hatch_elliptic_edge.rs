//! A HATCH elliptic-arc boundary edge (72=3) stores its start and end angles
//! in degrees in the DXF file, as circular-arc edges do. The model holds
//! radians. This is the layout AutoCAD 2027 writes for a half ellipse plus a
//! line (centre 110,0; major axis endpoint -10,0; ratio 0.5; 50=180.0;
//! 51=360.0; 73=1).

use std::f64::consts::{PI, TAU};
use std::io::Cursor;

use opencadcodec::entities::hatch::{BoundaryEdge, EllipticArcEdge};
use opencadcodec::entities::EntityType;
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

const HALF_ELLIPSE_HATCH: &str = "0\nSECTION\n2\nENTITIES\n\
0\nHATCH\n8\n0\n10\n0\n20\n0\n30\n0\n210\n0\n220\n0\n230\n1\n2\nSOLID\n70\n1\n71\n0\n\
91\n1\n92\n3\n93\n2\n\
72\n1\n10\n0\n20\n0\n11\n10\n21\n0\n\
72\n3\n10\n110\n20\n0\n11\n-10\n21\n0\n40\n0.5\n50\n180.0\n51\n360.0\n73\n1\n\
97\n0\n75\n0\n76\n1\n98\n0\n\
0\nENDSEC\n0\nEOF\n";

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("create DXF reader")
        .read()
        .expect("read DXF")
}

fn elliptic_edges(doc: &CadDocument) -> Vec<EllipticArcEdge> {
    doc.entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch),
            _ => None,
        })
        .flat_map(|hatch| hatch.paths.iter())
        .flat_map(|path| path.edges.iter())
        .filter_map(|edge| match edge {
            BoundaryEdge::EllipticArc(edge) => Some(edge.clone()),
            _ => None,
        })
        .collect()
}

fn assert_half_ellipse(edge: &EllipticArcEdge) {
    assert_eq!(edge.center.x, 110.0);
    assert_eq!(edge.center.y, 0.0);
    assert_eq!(edge.major_axis_endpoint.x, -10.0);
    assert_eq!(edge.major_axis_endpoint.y, 0.0);
    assert_eq!(edge.minor_axis_ratio, 0.5);
    assert!(
        (edge.start_angle - PI).abs() < 1e-12,
        "50=180.0 is pi radians, got {}",
        edge.start_angle
    );
    assert!(
        (edge.end_angle - TAU).abs() < 1e-12,
        "51=360.0 is 2pi radians, got {}",
        edge.end_angle
    );
    assert!(edge.counter_clockwise, "73=1 is counter-clockwise");
}

/// The values of every group `code` in the written text, parsed as numbers.
fn group_values(text: &str, code: &str) -> Vec<f64> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .windows(2)
        .filter(|pair| pair[0].trim() == code)
        .filter_map(|pair| pair[1].trim().parse::<f64>().ok())
        .collect()
}

#[test]
fn autocad_half_ellipse_edge_is_read_in_radians() {
    let doc = read_text(HALF_ELLIPSE_HATCH);
    let edges = elliptic_edges(&doc);
    assert_eq!(edges.len(), 1, "the half ellipse is read as one edge");
    assert_half_ellipse(&edges[0]);
}

#[test]
fn half_ellipse_edge_is_written_in_degrees_and_reads_back_unchanged() {
    let doc = read_text(HALF_ELLIPSE_HATCH);
    let bytes = DxfWriter::new(&doc).write_to_vec().expect("write DXF");
    let text = String::from_utf8_lossy(&bytes);

    // Only the HATCH entity: header variables also use codes 50 and 51.
    let start = text.find("\nHATCH").expect("the HATCH entity is written") + 1;
    let end = text[start..]
        .find("ENDSEC")
        .map_or(text.len(), |offset| start + offset);
    let hatch = &text[start..end];
    let starts = group_values(hatch, "50");
    let ends = group_values(hatch, "51");
    assert_eq!(starts.len(), 1, "one elliptic edge writes one start angle");
    assert_eq!(ends.len(), 1, "one elliptic edge writes one end angle");
    assert!(
        (starts[0] - 180.0).abs() < 1e-9,
        "the file holds 180 degrees, got {}",
        starts[0]
    );
    assert!(
        (ends[0] - 360.0).abs() < 1e-9,
        "the file holds 360 degrees, got {}",
        ends[0]
    );

    let back = read_text(&text);
    let edges = elliptic_edges(&back);
    assert_eq!(edges.len(), 1);
    assert_half_ellipse(&edges[0]);
}
