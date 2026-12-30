//! DXF reader proof tests for file-supplied counts, codes, handles and
//! coordinates: every malformed input must end in a clear result (a value,
//! a skipped record with a notification) and never in a panic, a hang or an
//! allocation sized from the file.

use std::io::Cursor;

use opencadcodec::entities::hatch::BoundaryEdge;
use opencadcodec::entities::EntityType;
use opencadcodec::types::{Handle, Vector3};
use opencadcodec::{CadDocument, DxfReader, DxfReaderConfiguration, DxfWriter};

fn read_bytes(bytes: Vec<u8>) -> CadDocument {
    DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF")
}

fn read_text(text: &str) -> CadDocument {
    read_bytes(text.as_bytes().to_vec())
}

fn read_failsafe(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("create DXF reader")
        .with_configuration(DxfReaderConfiguration {
            failsafe: true,
            default_encoding: None,
        })
        .read()
        .expect("read DXF")
}

fn section(name: &str, body: &str) -> String {
    format!("0\nSECTION\n2\n{name}\n{body}0\nENDSEC\n")
}

fn dxf(sections: &[String]) -> String {
    let mut text = sections.concat();
    text.push_str("0\nEOF\n");
    text
}

fn entities(body: &str) -> String {
    section("ENTITIES", body)
}

fn notices(doc: &CadDocument) -> Vec<String> {
    doc.notifications
        .iter()
        .map(|n| n.message.clone())
        .collect()
}

fn lines(doc: &CadDocument) -> Vec<opencadcodec::entities::Line> {
    doc.entities()
        .filter_map(|e| match e {
            EntityType::Line(l) => Some(l.clone()),
            _ => None,
        })
        .collect()
}

fn hatches(doc: &CadDocument) -> Vec<opencadcodec::entities::hatch::Hatch> {
    doc.entities()
        .filter_map(|e| match e {
            EntityType::Hatch(h) => Some(h.clone()),
            _ => None,
        })
        .collect()
}

fn polyline_edges(hatch: &opencadcodec::entities::hatch::Hatch) -> Vec<usize> {
    hatch
        .paths
        .iter()
        .flat_map(|p| p.edges.iter())
        .filter_map(|e| match e {
            BoundaryEdge::Polyline(pl) => Some(pl.vertices.len()),
            _ => None,
        })
        .collect()
}

// ── HATCH counts (C1-001, C1-013) ─────────────────────────────────────────

#[test]
fn hatch_polyline_negative_vertex_count_is_reported_and_stream_stays_aligned() {
    let text = dxf(&[entities(
        "0\nHATCH\n5\n1A\n100\nAcDbHatch\n2\nSOLID\n70\n1\n71\n0\n91\n1\n92\n2\n72\n0\n73\n1\n93\n-1\n75\n0\n76\n1\n47\n1.0\n0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n",
    )]);
    let doc = read_text(&text);
    // The boundary is read with no vertices: nothing is invented from the rest of the record.
    for hatch in hatches(&doc) {
        assert!(polyline_edges(&hatch).iter().all(|&n| n == 0));
    }
    assert_eq!(lines(&doc).len(), 1, "the LINE after the HATCH must be read");
    assert!(!notices(&doc).is_empty(), "a negative vertex count must be reported");
}

#[test]
fn hatch_polyline_declared_count_beyond_the_file_keeps_the_vertices_present() {
    let text = dxf(&[entities(
        "0\nHATCH\n5\n1A\n100\nAcDbHatch\n2\nSOLID\n70\n1\n71\n0\n91\n1\n92\n2\n72\n0\n73\n1\n93\n2000000000\n10\n1\n20\n2\n10\n3\n20\n4\n0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n",
    )]);
    let doc = read_text(&text);
    let hatch = hatches(&doc).pop().expect("HATCH read");
    assert_eq!(polyline_edges(&hatch), vec![2]);
    assert_eq!(lines(&doc).len(), 1);
    assert!(!notices(&doc).is_empty(), "a short vertex list must be reported");
}

#[test]
fn hatch_source_handle_count_stops_at_the_next_record() {
    // 97 declares three source objects but only one 330 is present; the
    // following LINE record must not be swallowed.
    let text = dxf(&[entities(
        "0\nHATCH\n5\n1A\n100\nAcDbHatch\n2\nSOLID\n70\n1\n71\n0\n91\n1\n92\n1\n97\n3\n330\nABC\n0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n",
    )]);
    let doc = read_text(&text);
    assert_eq!(lines(&doc).len(), 1, "the LINE after a short 330 list must be read");
}

// ── Tables (C1-002, C1-020) ───────────────────────────────────────────────

#[test]
fn ltype_negative_dash_count_does_not_panic() {
    let text = dxf(&[section(
        "TABLES",
        "0\nTABLE\n2\nLTYPE\n5\n5\n70\n0\n0\nLTYPE\n5\n17\n100\nAcDbSymbolTableRecord\n100\nAcDbLinetypeTableRecord\n2\nDASHED\n70\n0\n3\nDashed\n72\n65\n73\n-1\n40\n0.75\n49\n0.5\n49\n-0.25\n0\nENDTAB\n",
    )]);
    let doc = read_text(&text);
    let ltype = doc.line_types.get("DASHED").expect("LTYPE read");
    assert_eq!(ltype.elements.len(), 2);
}

#[test]
fn layer_colour_minimum_i16_does_not_panic() {
    let text = dxf(&[section(
        "TABLES",
        "0\nTABLE\n2\nLAYER\n5\n2\n70\n0\n0\nLAYER\n5\n10\n100\nAcDbSymbolTableRecord\n100\nAcDbLayerTableRecord\n2\nZLAYER\n70\n0\n62\n-32768\n6\nContinuous\n0\nENDTAB\n",
    )]);
    let doc = read_text(&text);
    let layer = doc.layers.get("ZLAYER").expect("LAYER read");
    assert!(layer.flags.off, "a negative colour index means the layer is off");
}

// ── Entities: counts, coordinates and normals (C1-003, C1-015, C1-017, C1-021)

#[test]
fn acad_table_huge_row_count_is_bounded_by_the_cells_present() {
    let text = dxf(&[entities(
        "0\nACAD_TABLE\n5\n1A\n100\nAcDbEntity\n8\n0\n100\nAcDbTable\n91\n2000000000\n92\n2\n0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n",
    )]);
    let doc = read_text(&text);
    let rows: usize = doc
        .entities()
        .map(|e| match e {
            EntityType::Table(t) => t.rows.len(),
            _ => 0,
        })
        .sum();
    assert!(rows <= 1, "rows are materialized from the cell stream only, got {rows}");
    assert_eq!(lines(&doc).len(), 1);
    assert!(!notices(&doc).is_empty(), "a row count beyond the cells must be reported");
}

#[test]
fn line_with_zero_extrusion_normal_uses_the_default_normal() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\n1\n20\n2\n11\n5\n21\n6\n210\n0\n220\n0\n230\n0\n",
    )]);
    let doc = read_text(&text);
    let line = lines(&doc).pop().expect("LINE read");
    assert_eq!(line.normal, Vector3::new(0.0, 0.0, 1.0));
    assert_eq!(line.start, Vector3::new(1.0, 2.0, 0.0));
    assert_eq!(line.end, Vector3::new(5.0, 6.0, 0.0));
}

#[test]
fn line_with_an_unparsable_coordinate_is_skipped_and_reported_not_drawn_from_the_origin() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\n1\n20\nabc\n11\n5\n21\n6\n0\nLINE\n5\n1B\n8\n0\n10\n1\n20\n2\n11\n5\n21\n6\n",
    )]);
    let doc = read_text(&text);
    let drawn = lines(&doc);
    assert_eq!(drawn.len(), 1, "only the valid LINE is drawn");
    assert_eq!(drawn[0].start, Vector3::new(1.0, 2.0, 0.0));
    assert!(!notices(&doc).is_empty(), "the skipped LINE must be reported");
}

#[test]
fn line_with_a_nan_coordinate_is_skipped_and_reported() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\nNaN\n20\n0\n11\n1\n21\n1\n0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n",
    )]);
    let doc = read_text(&text);
    let drawn = lines(&doc);
    assert_eq!(drawn.len(), 1);
    assert!(drawn.iter().all(|l| l.start.x.is_finite() && l.start.y.is_finite()));
    assert!(!notices(&doc).is_empty());
}

#[test]
fn line_material_handle_code_347_is_read() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n347\nABCD\n",
    )]);
    let doc = read_text(&text);
    let line = doc
        .entities()
        .find_map(|e| match e {
            EntityType::Line(l) => Some(l.clone()),
            _ => None,
        })
        .expect("LINE read");
    assert_eq!(line.common.material_handle, Some(Handle::new(0xABCD)));
}

// ── Text chunks and code pages (C1-005, C1-007, C1-008, C1-023) ────────────

#[test]
fn xdata_binary_chunk_with_a_non_ascii_byte_does_not_panic() {
    let mut bytes = b"0\nSECTION\n2\nENTITIES\n0\nLINE\n5\n1A\n8\n0\n10\n0\n20\n0\n11\n1\n21\n1\n1001\nAPP\n1004\nA".to_vec();
    bytes.push(0xE9);
    bytes.extend_from_slice(b"\n0\nENDSEC\n0\nEOF\n");
    let doc = read_bytes(bytes);
    assert_eq!(lines(&doc).len(), 1);
}

#[test]
fn binary_dxf_before_2007_decodes_strings_with_the_declared_code_page() {
    fn bin_str(code: u8, s: &[u8]) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(s);
        v.push(0);
        v
    }
    fn bin_i16(code: u8, value: i16) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(&value.to_le_bytes());
        v
    }
    let mut bytes = b"AutoCAD Binary DXF\r\n\x1a\x00".to_vec();
    for part in [
        bin_str(0, b"SECTION"),
        bin_str(2, b"HEADER"),
        bin_str(9, b"$ACADVER"),
        bin_str(1, b"AC1015"),
        bin_str(9, b"$DWGCODEPAGE"),
        bin_str(3, b"ANSI_1252"),
        bin_str(0, b"ENDSEC"),
        bin_str(0, b"SECTION"),
        bin_str(2, b"TABLES"),
        bin_str(0, b"TABLE"),
        bin_str(2, b"LAYER"),
        bin_str(0, b"LAYER"),
        bin_str(2, &[0xE9]),
        bin_i16(70, 0),
        bin_i16(62, 7),
        bin_str(0, b"ENDTAB"),
        bin_str(0, b"ENDSEC"),
        bin_str(0, b"EOF"),
    ] {
        bytes.extend(part);
    }
    let doc = read_bytes(bytes);
    assert!(
        doc.layers.get("\u{e9}").is_some(),
        "a LAYER name in ANSI_1252 must decode to U+00E9"
    );
}

#[test]
fn text_dxf_before_2007_decodes_text_with_the_declared_code_page_not_utf8() {
    let mut bytes = b"0\nSECTION\n2\nHEADER\n9\n$ACADVER\n1\nAC1015\n9\n$DWGCODEPAGE\n3\nANSI_932\n0\nENDSEC\n0\nSECTION\n2\nENTITIES\n0\nTEXT\n8\n0\n10\n0\n20\n0\n40\n1\n1\n".to_vec();
    // Bytes C3 A9 are valid UTF-8 (e-acute), but under Shift_JIS they are two
    // half-width katakana.
    bytes.extend_from_slice(&[0xC3, 0xA9]);
    bytes.extend_from_slice(b"\n0\nENDSEC\n0\nEOF\n");
    let doc = read_bytes(bytes);
    let value = doc
        .entities()
        .find_map(|e| match e {
            EntityType::Text(t) => Some(t.value.clone()),
            _ => None,
        })
        .expect("TEXT read");
    assert_eq!(value, "\u{FF83}\u{FF69}");
}

#[test]
fn acds_hex_chunk_with_an_invalid_digit_is_not_attached() {
    let text = dxf(&[
        entities("0\nBODY\n5\n1A\n8\n0\n"),
        section(
            "ACDSDATA",
            "0\nACDSRECORD\n2\nASM_Data\n320\n1A\n310\n0G0102\n",
        ),
    ]);
    let doc = read_text(&text);
    let body = doc
        .entities()
        .find_map(|e| match e {
            EntityType::Body(b) => Some(b.clone()),
            _ => None,
        })
        .expect("BODY read");
    assert!(body.acis_data.sab_data.is_empty(), "a corrupt chunk must not attach");
    assert!(!notices(&doc).is_empty(), "a corrupt chunk must be reported");
}

// ── Entity identity and ownership (C1-011, C1-026) ─────────────────────────

#[test]
fn duplicate_entity_handles_are_remapped_and_both_entities_survive_a_save() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\n0\n20\n0\n11\n1\n21\n0\n0\nLINE\n5\n1A\n8\n0\n10\n5\n20\n5\n11\n6\n21\n5\n",
    )]);
    let doc = read_text(&text);
    let drawn = lines(&doc);
    assert_eq!(drawn.len(), 2, "both LINEs must survive the read");
    assert_ne!(drawn[0].common.handle, drawn[1].common.handle);
    assert!(!notices(&doc).is_empty(), "the remapped handle must be reported");

    let bytes = DxfWriter::new(&doc).write_to_vec().expect("write DXF");
    let again = read_bytes(bytes);
    assert_eq!(lines(&again).len(), 2, "both LINEs must be written and read back");
}

#[test]
fn entity_whose_owner_matches_no_block_is_reported_when_placed_in_model_space() {
    let text = dxf(&[entities(
        "0\nCIRCLE\n5\n1A\n8\n0\n330\n9999\n10\n0\n20\n0\n40\n1\n",
    )]);
    let doc = read_text(&text);
    let circle_count = doc
        .entities()
        .filter(|e| matches!(e, EntityType::Circle(_)))
        .count();
    assert_eq!(circle_count, 1);
    assert!(!notices(&doc).is_empty(), "the owner fallback must be reported");
}

#[test]
fn objects_without_a_handle_all_survive_the_read() {
    // Differential: the reader adds the same objects around the records, so one
    // null-handle DICTIONARY and two must differ by exactly one.
    fn dictionaries(doc: &CadDocument) -> usize {
        doc.objects
            .values()
            .filter(|o| matches!(o, opencadcodec::objects::ObjectType::Dictionary(_)))
            .count()
    }
    let one = read_text(&dxf(&[section(
        "OBJECTS",
        "0\nDICTIONARY\n100\nAcDbDictionary\n",
    )]));
    let two = read_text(&dxf(&[section(
        "OBJECTS",
        "0\nDICTIONARY\n100\nAcDbDictionary\n0\nDICTIONARY\n100\nAcDbDictionary\n",
    )]));
    assert_eq!(
        dictionaries(&two),
        dictionaries(&one) + 1,
        "both DICTIONARY records must survive"
    );
    assert!(!notices(&two).is_empty());
}

// ── Header variables (C1-016) ──────────────────────────────────────────────

#[test]
fn header_limits_with_a_missing_coordinate_do_not_consume_the_next_variable() {
    let text = dxf(&[section(
        "HEADER",
        "9\n$LIMMIN\n10\n0\n9\n$LIMMAX\n10\n5\n20\n6\n",
    )]);
    let doc = read_text(&text);
    assert_eq!(doc.header.model_space_limits_min.x, 0.0);
    assert_eq!(doc.header.model_space_limits_max.x, 5.0);
    assert_eq!(doc.header.model_space_limits_max.y, 6.0);
}

// ── Polyline and mesh classification (C1-014, C1-018) ─────────────────────

#[test]
fn polygon_mesh_vertices_with_flag_64_stay_a_polygon_mesh() {
    let mut body = String::from("0\nPOLYLINE\n5\n1A\n8\n0\n66\n1\n10\n0\n20\n0\n30\n0\n70\n16\n71\n2\n72\n2\n");
    for (x, y) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        body.push_str(&format!(
            "0\nVERTEX\n8\n0\n10\n{x}\n20\n{y}\n30\n0\n70\n64\n"
        ));
    }
    body.push_str("0\nSEQEND\n8\n0\n");
    let doc = read_text(&dxf(&[entities(&body)]));
    assert!(
        doc.entities()
            .any(|e| matches!(e, EntityType::PolygonMesh(_))),
        "a POLYGON MESH must not read back as a PolyfaceMesh"
    );
    assert!(!doc
        .entities()
        .any(|e| matches!(e, EntityType::PolyfaceMesh(_))));
}

#[test]
fn polyface_mesh_flag_64_still_reads_as_polyface() {
    let body = "0\nPOLYLINE\n5\n1A\n8\n0\n66\n1\n10\n0\n20\n0\n30\n0\n70\n64\n71\n3\n72\n1\n0\nVERTEX\n8\n0\n10\n0\n20\n0\n30\n0\n70\n192\n0\nVERTEX\n8\n0\n10\n1\n20\n0\n30\n0\n70\n192\n0\nVERTEX\n8\n0\n10\n0\n20\n1\n30\n0\n70\n192\n0\nVERTEX\n8\n0\n70\n128\n71\n1\n72\n2\n73\n3\n74\n0\n0\nSEQEND\n8\n0\n";
    let doc = read_text(&dxf(&[entities(body)]));
    assert!(doc
        .entities()
        .any(|e| matches!(e, EntityType::PolyfaceMesh(_))));
}

#[test]
fn mesh_zero_vertex_face_closes_and_later_faces_stay_separate() {
    let text = dxf(&[entities(
        "0\nMESH\n5\n1A\n8\n0\n71\n2\n72\n0\n91\n0\n92\n3\n10\n0\n20\n0\n30\n0\n10\n1\n20\n0\n30\n0\n10\n0\n20\n1\n30\n0\n93\n2\n90\n0\n90\n3\n90\n0\n90\n1\n90\n2\n",
    )]);
    let doc = read_text(&text);
    let mesh = doc
        .entities()
        .find_map(|e| match e {
            EntityType::Mesh(m) => Some(m.clone()),
            _ => None,
        })
        .expect("MESH read");
    assert_eq!(mesh.faces.len(), 2, "the empty face must not swallow the next one");
    assert!(mesh.faces[0].vertices.is_empty());
    assert_eq!(mesh.faces[1].vertices, vec![0, 1, 2]);
}

// ── Coordinate-dependent entities and block definitions (C1-022, C1-017 partial)

#[test]
fn light_and_surface_inside_a_block_read_as_their_own_types() {
    let text = dxf(&[
        section(
            "BLOCKS",
            "0\nBLOCK\n5\n1A\n8\n0\n2\nBLK\n70\n0\n10\n0\n20\n0\n30\n0\n0\nLIGHT\n5\n1B\n8\n0\n100\nAcDbLight\n0\nENDBLK\n5\n1C\n8\n0\n",
        ),
    ]);
    let doc = read_text(&text);
    assert!(
        doc.entities().any(|e| matches!(e, EntityType::Light(_))),
        "a LIGHT inside a BLOCK must read as a Light, not an UnknownEntity"
    );
    assert!(!doc
        .entities()
        .any(|e| matches!(e, EntityType::Unknown(u) if u.dxf_name == "LIGHT")));
}

#[test]
fn light_surface_and_registered_class_read_the_same_types_in_a_block_and_in_entities() {
    // C1-022: BLOCK definitions and ENTITIES share one entity dispatch, so the
    // same record reads as the same type wherever it appears.
    let records = "0\nLIGHT\n5\n1A\n8\n0\n100\nAcDbLight\n0\nPLANESURFACE\n5\n1B\n8\n0\n100\nAcDbModelerGeometry\n0\nWALL\n5\n1C\n8\n0\n";
    let in_block = dxf(&[section(
        "BLOCKS",
        &format!("0\nBLOCK\n5\n1D\n8\n0\n2\nBLK\n70\n0\n10\n0\n20\n0\n30\n0\n{records}0\nENDBLK\n5\n1E\n8\n0\n"),
    )]);
    let in_entities = dxf(&[entities(records)]);
    let kinds = |doc: &CadDocument| -> Vec<&'static str> {
        doc.entities()
            .filter_map(|e| match e {
                EntityType::Light(_) => Some("light"),
                EntityType::Surface(_) => Some("surface"),
                EntityType::Extended(_) => Some("extended"),
                EntityType::Unknown(_) => Some("unknown"),
                _ => None,
            })
            .collect()
    };
    let entity_kinds = kinds(&read_text(&in_entities));
    assert_eq!(entity_kinds, vec!["light", "surface", "extended"]);
    assert_eq!(kinds(&read_text(&in_block)), entity_kinds);
}

fn circle_radii(doc: &CadDocument) -> Vec<f64> {
    doc.entities()
        .filter_map(|entity| match entity {
            EntityType::Circle(circle) => Some(circle.radius),
            _ => None,
        })
        .collect()
}

#[test]
fn circle_with_an_infinite_radius_is_refused_and_reported_not_drawn_on_a_default() {
    // C1-006: an infinite value has no typed value, so the CIRCLE would be built
    // on a default radius. The record is refused with a notice that names it.
    let text = dxf(&[entities(
        "0\nCIRCLE\n5\n1A\n8\n0\n10\n0\n20\n0\n40\n1e400\n0\nCIRCLE\n5\n1B\n8\n0\n10\n0\n20\n0\n40\n2\n",
    )]);
    let doc = read_text(&text);
    assert_eq!(circle_radii(&doc), vec![2.0]);
    assert!(
        notices(&doc)
            .iter()
            .any(|n| n.contains("CIRCLE 1A") && n.contains("group 40")),
        "{:?}",
        notices(&doc)
    );
}

#[test]
fn binary_circle_with_a_nan_radius_is_refused_and_reported() {
    fn bin_str(code: u8, s: &[u8]) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(s);
        v.push(0);
        v
    }
    fn bin_f64(code: u8, value: f64) -> Vec<u8> {
        let mut v = vec![code];
        v.extend_from_slice(&value.to_le_bytes());
        v
    }
    let mut bytes = b"AutoCAD Binary DXF\r\n\x1a\x00".to_vec();
    for part in [
        bin_str(0, b"SECTION"),
        bin_str(2, b"ENTITIES"),
        bin_str(0, b"CIRCLE"),
        bin_str(5, b"1A"),
        bin_str(8, b"0"),
        bin_f64(10, 0.0),
        bin_f64(20, 0.0),
        bin_f64(40, f64::NAN),
        bin_str(0, b"CIRCLE"),
        bin_str(5, b"1B"),
        bin_str(8, b"0"),
        bin_f64(10, 0.0),
        bin_f64(20, 0.0),
        bin_f64(40, 2.0),
        bin_str(0, b"ENDSEC"),
        bin_str(0, b"EOF"),
    ] {
        bytes.extend(part);
    }
    let doc = read_bytes(bytes);
    assert_eq!(circle_radii(&doc), vec![2.0]);
    assert!(
        notices(&doc)
            .iter()
            .any(|n| n.contains("CIRCLE 1A") && n.contains("group 40")),
        "{:?}",
        notices(&doc)
    );
}

#[test]
fn failsafe_read_keeps_the_entities_that_follow_a_bad_one() {
    let text = dxf(&[entities(
        "0\nLINE\n5\n1A\n8\n0\n10\n1\n20\nabc\n11\n5\n21\n6\n0\nLINE\n5\n1B\n8\n0\n10\n3\n20\n4\n11\n5\n21\n6\n",
    )]);
    let doc = read_failsafe(&text);
    assert_eq!(lines(&doc).len(), 1);
}
