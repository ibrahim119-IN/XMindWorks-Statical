//! A coordinate that is missing or unparsable is reported, and the entity that
//! needs it is skipped. It is never drawn about the origin, and a SPLINE never
//! loses a control point silently.

use std::io::Cursor;

use opencadcodec::entities::EntityType;
use opencadcodec::{CadDocument, DxfReader};

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("create DXF reader")
        .read()
        .expect("read DXF")
}

fn entities_dxf(body: &str) -> String {
    format!("0\nSECTION\n2\nENTITIES\n{body}0\nENDSEC\n0\nEOF\n")
}

fn notices(doc: &CadDocument) -> Vec<String> {
    doc.notifications
        .iter()
        .map(|n| n.message.clone())
        .collect()
}

fn count_kind(doc: &CadDocument, kind: fn(&EntityType) -> bool) -> usize {
    doc.entities().filter(|e| kind(*e)).count()
}

#[test]
fn arc_with_an_unparsable_centre_is_reported_and_skipped() {
    let doc = read_text(&entities_dxf(
        "0\nARC\n8\n0\n10\n1\n20\nabc\n30\n0\n40\n5\n50\n0\n51\n90\n",
    ));
    assert_eq!(count_kind(&doc, |e| matches!(e, EntityType::Arc(_))), 0);
    assert!(
        notices(&doc).iter().any(|m| m.contains("ARC")),
        "a bad centre must be reported, got {:?}",
        notices(&doc)
    );
}

#[test]
fn arc_with_a_valid_centre_is_read() {
    let doc = read_text(&entities_dxf(
        "0\nARC\n8\n0\n10\n1\n20\n2\n30\n0\n40\n5\n50\n0\n51\n90\n",
    ));
    let arc = doc
        .entities()
        .find_map(|e| match e {
            EntityType::Arc(arc) => Some(arc.clone()),
            _ => None,
        })
        .expect("the ARC is read");
    assert_eq!(arc.center.x, 1.0);
    assert_eq!(arc.center.y, 2.0);
}

#[test]
fn circle_with_a_missing_centre_is_reported_and_skipped() {
    let doc = read_text(&entities_dxf("0\nCIRCLE\n8\n0\n40\n5\n"));
    assert_eq!(count_kind(&doc, |e| matches!(e, EntityType::Circle(_))), 0);
    assert!(
        notices(&doc).iter().any(|m| m.contains("CIRCLE")),
        "a missing centre must be reported, got {:?}",
        notices(&doc)
    );
}

#[test]
fn spline_with_one_bad_control_point_y_is_reported_and_skipped() {
    let doc = read_text(&entities_dxf(
        "0\nSPLINE\n8\n0\n71\n3\n72\n4\n73\n4\n\
         10\n0\n20\n0\n30\n0\n\
         10\n1\n20\nabc\n30\n0\n\
         10\n2\n20\n0\n30\n0\n\
         10\n3\n20\n0\n30\n0\n",
    ));
    assert_eq!(count_kind(&doc, |e| matches!(e, EntityType::Spline(_))), 0);
    assert!(
        notices(&doc).iter().any(|m| m.contains("SPLINE")),
        "a bad control point must be reported, got {:?}",
        notices(&doc)
    );
}
