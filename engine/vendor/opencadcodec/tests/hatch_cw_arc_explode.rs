//! D2-006: a hatch arc edge with group 73 = 0 is clockwise, and AutoCAD stores
//! its angles negated. The hatch below holds the boundary AutoCAD 2027 wrote for
//! a line from the 30 degree point to the 120 degree point of a radius-10 arc at
//! the origin, followed by that arc back clockwise (plan/autocad/scripts/
//! d2-hatch-cw-arc.scr). Exploding the edge must give the counter-clockwise arc
//! from -end to -start, which is the arc the app reads (src/entities/hatch.rs).

use std::io::Cursor;

use opencadcodec::entities::hatch::{BoundaryEdge, CircularArcEdge, Hatch};
use opencadcodec::entities::{Arc, EntityType};
use opencadcodec::types::Vector3;
use opencadcodec::{CadDocument, DxfReader};

const TOLERANCE: f64 = 1e-9;

/// The HATCH entity as DXF text. Hatch arc angles are degrees in DXF; the reader
/// converts them to radians. Group 73 = 0 on the arc edge: clockwise.
const CLOCKWISE_ARC_HATCH: &str = "  0
SECTION
  2
ENTITIES
  0
HATCH
  5
25E
100
AcDbEntity
  8
0
100
AcDbHatch
 10
0.0
 20
0.0
 30
0.0
210
0.0
220
0.0
230
1.0
  2
SOLID
 70
     1
 71
     0
 91
        1
 92
        1
 93
        2
 72
     1
 10
8.660254037844387
 20
4.999999999999999
 11
-4.999999999999998
 21
8.660254037844387
 72
     2
 10
0.0
 20
0.0
 40
10.0
 50
240.0
 51
330.0000000000001
 73
     0
 97
        0
 75
     1
 76
     1
 98
        0
  0
ENDSEC
  0
EOF
";

fn read_hatch_document() -> CadDocument {
    DxfReader::from_reader(Cursor::new(CLOCKWISE_ARC_HATCH.as_bytes()))
        .expect("open the hatch DXF")
        .read()
        .expect("read the hatch DXF")
}

fn hatch_of(doc: &CadDocument) -> Hatch {
    doc.entities()
        .find_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .expect("the document holds one HATCH")
}

fn arc_edge_mut(hatch: &mut Hatch) -> &mut CircularArcEdge {
    for path in &mut hatch.paths {
        for edge in &mut path.edges {
            if let BoundaryEdge::CircularArc(arc) = edge {
                return arc;
            }
        }
    }
    panic!("the hatch has no arc edge");
}

fn exploded_arcs(doc: &mut CadDocument, hatch: &Hatch) -> Vec<Arc> {
    doc.explode_entity(&EntityType::Hatch(hatch.clone()))
        .into_iter()
        .filter_map(|part| match part {
            EntityType::Arc(arc) => Some(arc),
            _ => None,
        })
        .collect()
}

fn assert_angle(actual: f64, degrees: f64, what: &str) {
    let expected = degrees.to_radians();
    assert!(
        (actual - expected).abs() < TOLERANCE,
        "{what}: expected {degrees} degrees, got {} degrees",
        actual.to_degrees()
    );
}

#[test]
fn clockwise_arc_edge_explodes_to_the_counter_clockwise_arc_between_negated_angles() {
    let mut doc = read_hatch_document();
    let hatch = hatch_of(&doc);
    let mut probe = hatch.clone();
    let edge = arc_edge_mut(&mut probe);
    assert!(!edge.counter_clockwise, "73 = 0 reads as clockwise");
    // Stored as AutoCAD writes it: 50 = -120 and 51 = -30 degrees, shown as 240 and 330.
    assert_angle(edge.start_angle, 240.0, "stored start");
    assert_angle(edge.end_angle, 330.0, "stored end");

    let arcs = exploded_arcs(&mut doc, &hatch);
    assert_eq!(arcs.len(), 1, "one arc edge explodes to one arc");
    let arc = &arcs[0];
    assert_eq!(arc.center, Vector3::new(0.0, 0.0, 0.0));
    assert!((arc.radius - 10.0).abs() < TOLERANCE);
    assert_angle(arc.start_angle, 30.0, "exploded start");
    assert_angle(arc.end_angle, 120.0, "exploded end");
}

#[test]
fn counter_clockwise_arc_edge_explodes_with_its_stored_angles() {
    let mut doc = read_hatch_document();
    let mut hatch = hatch_of(&doc);
    arc_edge_mut(&mut hatch).counter_clockwise = true;

    let arcs = exploded_arcs(&mut doc, &hatch);
    assert_eq!(arcs.len(), 1);
    let arc = &arcs[0];
    assert_angle(arc.start_angle, 240.0, "stored start is kept");
    assert_angle(arc.end_angle, 330.0, "stored end is kept");
}
