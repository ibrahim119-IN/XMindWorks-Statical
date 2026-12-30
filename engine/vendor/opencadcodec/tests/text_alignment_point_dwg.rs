//! TEXT alignment point through DWG.
//!
//! DataFlags bit 0x02 marks the alignment point as zero (not stored). Otherwise
//! the point is stored, with the insertion point as its default. Left-aligned
//! TEXT therefore has no alignment point, while centred and right-aligned TEXT
//! keep their own. The AutoCAD references confirm this: the LEFT text has
//! DataFlags 0xFF (bit 0x02 set) and entget 11 = (0,0,0); the CENTER and RIGHT
//! texts have 0xBD and 0xB5 (bit 0x02 clear) and entget 11 = (50,10,0) and
//! (90,20,0).

use std::io::Cursor;
use std::path::Path;

use opencadcodec::entities::{EntityType, Text, TextHorizontalAlignment};
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter};

fn text(
    value: &str,
    insertion: Vector3,
    alignment: Option<Vector3>,
    horizontal: TextHorizontalAlignment,
) -> Text {
    let mut text = Text::with_value(value, insertion);
    text.alignment_point = alignment;
    text.horizontal_alignment = horizontal;
    text
}

fn texts(doc: &CadDocument) -> Vec<Text> {
    doc.entities()
        .filter_map(|entity| match entity {
            EntityType::Text(text) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn find<'a>(texts: &'a [Text], value: &str) -> &'a Text {
    texts
        .iter()
        .find(|text| text.value == value)
        .unwrap_or_else(|| panic!("no TEXT {value:?} in the document"))
}

fn close(a: Vector3, b: Vector3) -> bool {
    (a.x - b.x).abs() < 1e-4 && (a.y - b.y).abs() < 1e-4 && (a.z - b.z).abs() < 1e-4
}

#[test]
fn text_alignment_points_survive_a_dwg_round_trip() {
    for version in [DxfVersion::AC1015, DxfVersion::AC1018, DxfVersion::AC1032] {
        let origin = Vector3::new(10.0, 10.0, 0.0);
        let mut doc = CadDocument::with_version(version);
        doc.add_entity(EntityType::Text(text(
            "LEFT",
            origin,
            None,
            TextHorizontalAlignment::Left,
        )))
        .unwrap();
        doc.add_entity(EntityType::Text(text(
            "CENTER",
            Vector3::new(42.9167, 10.0, 0.0),
            Some(Vector3::new(50.0, 10.0, 0.0)),
            TextHorizontalAlignment::Center,
        )))
        .unwrap();
        doc.add_entity(EntityType::Text(text(
            "RIGHT",
            Vector3::new(80.6181, 14.5833, 0.0),
            Some(Vector3::new(90.0, 20.0, 0.0)),
            TextHorizontalAlignment::Right,
        )))
        .unwrap();

        let bytes = DwgWriter::write_to_vec(&doc).expect("write DWG");
        let read = DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("read DWG");
        let read = texts(&read);

        // A left-aligned text has no alignment point. It must not come back at
        // its insertion point, which is what a stored (10,10) would mean.
        let left = find(&read, "LEFT");
        assert!(close(left.insertion_point, origin), "{version:?}: LEFT insertion");
        assert!(
            left.alignment_point.is_none_or(|point| close(point, Vector3::ZERO)),
            "{version:?}: LEFT alignment is zero, got {:?}",
            left.alignment_point
        );

        let center = find(&read, "CENTER");
        assert_eq!(
            center.alignment_point.map(|p| (p.x, p.y, p.z)),
            Some((50.0, 10.0, 0.0)),
            "{version:?}: CENTER alignment"
        );
        let right = find(&read, "RIGHT");
        assert_eq!(
            right.alignment_point.map(|p| (p.x, p.y, p.z)),
            Some((90.0, 20.0, 0.0)),
            "{version:?}: RIGHT alignment"
        );
    }
}

/// Reads the AutoCAD 2004, 2007 and 2018 references of the three TEXT
/// entities. The references are git-ignored and exist only on the machine
/// that made them, so the test is run by hand.
#[test]
#[ignore = "reads AutoCAD-written references under plan/autocad/ref (git-ignored)"]
fn autocad_text_alignment_points_match_entget() {
    let dir = Path::new(r"L:\TYREX_CAD\TYREX-CAD\plan\autocad\ref");
    for name in [
        "c3-020-text-2004.dwg",
        "c3-020-text-2007.dwg",
        "c3-020-text-2018.dwg",
    ] {
        let doc = DwgReader::from_file(dir.join(name))
            .expect("open reference")
            .read()
            .expect("read reference");
        let read = texts(&doc);

        // AutoCAD entget: LEFT 10=(10,10,0) 11=(0,0,0) 72=0;
        // CENTER 10=(42.9167,10,0) 11=(50,10,0) 72=1;
        // RIGHT 10=(80.6181,14.5833,0) 11=(90,20,0) 72=2, rotation 30.
        let left = find(&read, "LEFT");
        assert!(close(left.insertion_point, Vector3::new(10.0, 10.0, 0.0)), "{name}: LEFT 10");
        assert!(
            left.alignment_point.is_none_or(|p| close(p, Vector3::ZERO)),
            "{name}: LEFT 11 is (0,0,0), got {:?}",
            left.alignment_point
        );

        let center = find(&read, "CENTER");
        assert!(close(center.insertion_point, Vector3::new(42.9167, 10.0, 0.0)), "{name}: CENTER 10");
        assert!(
            center.alignment_point.is_some_and(|p| close(p, Vector3::new(50.0, 10.0, 0.0))),
            "{name}: CENTER 11, got {:?}",
            center.alignment_point
        );

        let right = find(&read, "RIGHT");
        assert!(close(right.insertion_point, Vector3::new(80.6181, 14.5833, 0.0)), "{name}: RIGHT 10");
        assert!(
            right.alignment_point.is_some_and(|p| close(p, Vector3::new(90.0, 20.0, 0.0))),
            "{name}: RIGHT 11, got {:?}",
            right.alignment_point
        );
        assert!((right.rotation - std::f64::consts::FRAC_PI_6).abs() < 1e-6, "{name}: RIGHT rotation");
    }
}
