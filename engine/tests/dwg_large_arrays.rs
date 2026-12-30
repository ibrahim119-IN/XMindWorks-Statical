//! DWG arrays have no fixed count cap. A spline with more than 100,000 control
//! points used to be read as 100,000 points and then purged on open, so every
//! later record desynchronised. The count is now checked against the bits the
//! record holds, the same rule LWPOLYLINE uses.

use std::io::Cursor;

use codec::entities::{EntityType, Spline};
use codec::types::{DxfVersion, Vector3};
use codec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

/// A clamped cubic spline through `points` control points on a gentle wave.
fn long_spline(points: usize) -> Spline {
    let degree = 3usize;
    let mut spline = Spline::default();
    spline.degree = degree as i32;
    spline.control_points = (0..points)
        .map(|i| Vector3::new(i as f64, (i as f64 * 0.001).sin(), 0.0))
        .collect();
    // Clamped knots: degree + 1 zeros, the interior, then degree + 1 ones.
    let spans = points - degree;
    let mut knots = vec![0.0; degree + 1];
    knots.extend((1..spans).map(|k| k as f64 / spans as f64));
    knots.extend(std::iter::repeat(1.0).take(degree + 1));
    spline.knots = knots;
    spline
}

fn spline_points(doc: &CadDocument) -> Vec<Vector3> {
    doc.entities()
        .find_map(|entity| match entity {
            EntityType::Spline(spline) => Some(spline.control_points.clone()),
            _ => None,
        })
        .expect("the spline is kept")
}

fn assert_same_points(read: &[Vector3], written: &[Vector3]) {
    assert_eq!(read.len(), written.len(), "every control point is kept");
    for (i, (a, b)) in read.iter().zip(written).enumerate() {
        let gap = ((a.x - b.x).powi(2) + (a.y - b.y).powi(2) + (a.z - b.z).powi(2)).sqrt();
        assert!(gap <= 1e-12, "control point {i} moved by {gap:e}");
    }
}

#[test]
fn a_spline_with_more_than_100000_control_points_survives_a_dwg_round_trip() {
    const POINTS: usize = 120_000;
    let written = long_spline(POINTS);
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Spline(written.clone()))
        .expect("add spline");

    let bytes = DwgWriter::write_to_vec(&doc).expect("write dwg");
    let loaded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read dwg");

    assert_same_points(&spline_points(&loaded), &written.control_points);
}

#[test]
fn a_spline_with_more_than_100000_control_points_survives_a_dxf_round_trip() {
    const POINTS: usize = 120_000;
    let written = long_spline(POINTS);
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.add_entity(EntityType::Spline(written.clone()))
        .expect("add spline");

    let text = DxfWriter::new(&doc).write_to_vec().expect("write dxf");
    let loaded = DxfReader::from_reader(Cursor::new(text))
        .expect("reader")
        .read()
        .expect("read dxf");

    assert_same_points(&spline_points(&loaded), &written.control_points);
}

/// Bytes holding one BL (bit-long): the code `00`, then the value's four bytes
/// low byte first, each byte most significant bit first, padded to `len` bytes.
fn bit_long_bytes(value: u32, len: usize) -> Vec<u8> {
    let bits: String = std::iter::once("00".to_string())
        .chain(value.to_le_bytes().iter().map(|byte| format!("{byte:08b}")))
        .collect();
    let mut bytes: Vec<u8> = bits
        .as_bytes()
        .chunks(8)
        .map(|chunk| {
            let mut byte = 0u8;
            for (i, bit) in chunk.iter().enumerate() {
                if *bit == b'1' {
                    byte |= 0x80 >> i;
                }
            }
            byte
        })
        .collect();
    bytes.resize(len, 0);
    bytes
}

#[test]
fn a_count_its_record_cannot_hold_is_reported_and_reads_as_no_items() {
    use codec::io::dwg::dwg_stream_readers::merged_reader::DwgMergedReader;
    // Pre-R2007 layout with the handles from bit 64 on: 62 main-data bits after
    // the count, which 256 items of one bit each cannot fit.
    let mut reader = DwgMergedReader::new(bit_long_bytes(256, 16), DxfVersion::AC1015, 64);
    assert_eq!(reader.read_count(1), 0, "the count is not trusted");
    assert!(
        reader
            .count_problem()
            .is_some_and(|problem| problem.contains("256 items")),
        "the damage is reported, got {:?}",
        reader.count_problem()
    );
}

#[test]
fn a_count_its_record_holds_is_read_as_it_is() {
    use codec::io::dwg::dwg_stream_readers::merged_reader::DwgMergedReader;
    // 256 items of one bit each fit in the 1022 main-data bits that follow.
    let mut reader = DwgMergedReader::new(bit_long_bytes(256, 128), DxfVersion::AC1015, 1024);
    assert_eq!(reader.read_count(1), 256);
    assert!(reader.count_problem().is_none());
}
