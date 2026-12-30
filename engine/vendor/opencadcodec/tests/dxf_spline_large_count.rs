//! A SPLINE with more points than a 16-bit DXF count holds is written the way
//! AutoCAD writes it: the count wraps to i16 and every group is written. The
//! reader takes the groups that are present, not the count.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Spline};
use opencadcodec::types::Vector3;
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

const CONTROL_POINTS: usize = 40_000;
const KNOTS: usize = 40_002;

fn document() -> CadDocument {
    let mut document = CadDocument::new();
    let mut spline = Spline::new();
    spline.degree = 3;
    spline.knots = (0..KNOTS).map(|i| i as f64).collect();
    spline.control_points = (0..CONTROL_POINTS)
        .map(|i| Vector3::new(i as f64, (i % 7) as f64, 0.0))
        .collect();
    document
        .add_entity(EntityType::Spline(spline))
        .expect("spline is added");
    document
}

/// The values written after `code` as a whole group, paired with the line
/// that follows it.
fn values_after(text: &str, code: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .windows(2)
        .filter(|pair| pair[0].trim() == code)
        .map(|pair| pair[1].trim().to_string())
        .collect()
}

#[test]
fn spline_counts_wrap_as_autocad_writes_them_and_every_group_reads_back() {
    let document = document();
    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let text = String::from_utf8_lossy(&bytes);

    // AutoCAD's DXFOUT writes 40000 control points as 73 = -25536 and 40002
    // knots as 72 = -25534.
    assert!(
        values_after(&text, "73").iter().any(|value| value == "-25536"),
        "the control-point count wraps to 16 bits"
    );
    assert!(
        values_after(&text, "72").iter().any(|value| value == "-25534"),
        "the knot count wraps to 16 bits"
    );

    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");
    let spline = read
        .entities()
        .find_map(|entity| match entity {
            EntityType::Spline(spline) => Some(spline.clone()),
            _ => None,
        })
        .expect("the spline is read back");
    assert_eq!(spline.control_points.len(), CONTROL_POINTS);
    assert_eq!(spline.knots.len(), KNOTS);
    assert_eq!(spline.control_points[CONTROL_POINTS - 1].x, (CONTROL_POINTS - 1) as f64);
}
