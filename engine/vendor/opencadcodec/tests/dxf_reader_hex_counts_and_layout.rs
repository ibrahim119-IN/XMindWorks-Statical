//! DXF reader proofs for binary chunks, file-supplied counts and the Model
//! layout. A binary value with any group that is not hex is dropped whole and
//! reported. A declared count that the file cannot back is bounded. A HELIX
//! with a corrupt coordinate is skipped. The Model layout finds `*Model_Space`.

use std::io::Cursor;

use opencadcodec::entities::EntityType;
use opencadcodec::objects::{DgnLineStyleData, DgnLsComponentData, DynamicBlockData, ObjectType};
use opencadcodec::xdata::XDataValue;
use opencadcodec::{CadDocument, DxfReader};

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("create DXF reader")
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

fn notices(doc: &CadDocument) -> Vec<String> {
    doc.notifications
        .iter()
        .map(|n| n.message.clone())
        .collect()
}

fn binary_values(values: &[XDataValue]) -> Vec<Vec<u8>> {
    values
        .iter()
        .filter_map(|value| match value {
            XDataValue::BinaryData(bytes) => Some(bytes.clone()),
            _ => None,
        })
        .collect()
}

// ── Binary chunks (C1-023) ─────────────────────────────────────────────────

#[test]
fn xdata_binary_value_with_a_bad_second_chunk_is_dropped_whole() {
    let text = dxf(&[section(
        "ENTITIES",
        "0\nLINE\n5\n1A\n8\n0\n10\n0\n20\n0\n11\n1\n21\n0\n1001\nMYAPP\n1004\n0102\n1004\n0G04\n\
         0\nLINE\n5\n1B\n8\n0\n10\n0\n20\n0\n11\n1\n21\n0\n1001\nMYAPP\n1004\n0102\n1004\n0304\n",
    )]);
    let doc = read_text(&text);
    let lines: Vec<_> = doc
        .entities()
        .filter_map(|e| match e {
            EntityType::Line(line) => Some(line.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(lines.len(), 2, "both LINEs are read");
    let corrupt = lines[0].common.extended_data.get_record("MYAPP").expect("record");
    assert!(
        binary_values(&corrupt.values).is_empty(),
        "a value with a bad chunk must not be attached, not even its good first chunk"
    );
    let sound = lines[1].common.extended_data.get_record("MYAPP").expect("record");
    assert_eq!(binary_values(&sound.values), vec![vec![1, 2, 3, 4]]);
    assert!(
        notices(&doc).iter().any(|m| m.contains("not valid hex")),
        "a bad chunk must be reported, got {:?}",
        notices(&doc)
    );
}

#[test]
fn acds_asm_data_with_a_bad_second_chunk_attaches_no_blob() {
    let text = dxf(&[
        section(
            "ENTITIES",
            "0\nBODY\n5\n1A\n8\n0\n",
        ),
        section(
            "ACDSDATA",
            "0\nACDSRECORD\n2\nASM_Data\n320\n1A\n310\n0102\n310\n0G\n",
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
    assert!(body.acis_data.sab_data.is_empty(), "a blob with a bad chunk must not attach");
    assert!(!notices(&doc).is_empty(), "a bad chunk must be reported");
}

// ── Bounded counts (C1-004) ────────────────────────────────────────────────

#[test]
fn block_lookup_action_columns_follow_the_supplied_values_not_the_declared_count() {
    let text = dxf(&[section(
        "OBJECTS",
        "0\nBLOCKLOOKUPACTION\n5\n1A\n100\nAcDbBlockLookupAction\n92\n1\n93\n2000000000\n94\nA\n94\nB\n",
    )]);
    let doc = read_text(&text);
    let columns = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::DynamicBlock(block) => match &block.data {
                DynamicBlockData::LookupAction(action) => Some(action.columns.len()),
                _ => None,
            },
            _ => None,
        })
        .expect("the lookup action is read");
    assert_eq!(columns, 2);
}

#[test]
fn dgn_point_line_style_symbol_count_is_capped_and_reported() {
    let text = dxf(&[section(
        "OBJECTS",
        "0\nLSPOINTCOMPONENT\n5\n1A\n100\nAcDbLSPointComponent\n93\n2000000000\n",
    )]);
    let doc = read_text(&text);
    let symbols = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::DgnLineStyle(style) => match &style.data {
                DgnLineStyleData::Component {
                    component: DgnLsComponentData::Point(point),
                    ..
                } => Some(point.symbols.len()),
                _ => None,
            },
            _ => None,
        })
        .expect("the point component is read");
    assert_eq!(symbols, 100_000, "the declared count is capped");
    assert!(
        notices(&doc).iter().any(|m| m.contains("DGN point line style declares")),
        "the cap must be reported, got {:?}",
        notices(&doc)
    );
}

// ── HELIX coordinates (C1-017) ─────────────────────────────────────────────

#[test]
fn helix_with_an_unparsable_axis_coordinate_is_reported_and_skipped() {
    let text = dxf(&[section(
        "ENTITIES",
        "0\nHELIX\n5\n1A\n8\n0\n100\nAcDbHelix\n10\n0\n20\nabc\n30\n0\n11\n1\n21\n0\n31\n0\n\
         12\n0\n22\n0\n32\n1\n40\n1\n41\n2\n42\n1\n",
    )]);
    let doc = read_text(&text);
    assert_eq!(
        doc.entities()
            .filter(|e| matches!(e, EntityType::Helix(_)))
            .count(),
        0,
        "a HELIX with a bad axis coordinate must not be built from defaults"
    );
    assert!(
        notices(&doc).iter().any(|m| m.contains("HELIX")),
        "the bad coordinate must be reported, got {:?}",
        notices(&doc)
    );
}

// ── Model layout (C1-010) ──────────────────────────────────────────────────

#[test]
fn model_layout_takes_the_named_model_space_record_when_its_handle_is_stale() {
    let text = dxf(&[
        section(
            "TABLES",
            "0\nTABLE\n2\nBLOCK_RECORD\n5\n1E\n100\nAcDbSymbolTable\n70\n2\n\
             0\nBLOCK_RECORD\n5\n1F\n100\nAcDbBlockTableRecord\n2\n*Model_Space\n\
             0\nBLOCK_RECORD\n5\n20\n100\nAcDbBlockTableRecord\n2\n*Paper_Space\n\
             0\nENDTAB\n",
        ),
        section(
            "OBJECTS",
            "0\nLAYOUT\n5\n77\n100\nAcDbPlotSettings\n1\nModel\n\
             100\nAcDbLayout\n1\nModel\n71\n1\n330\n99\n",
        ),
    ]);
    let doc = read_text(&text);
    let model = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == "Model" => Some(layout.clone()),
            _ => None,
        })
        .expect("the Model layout is read");
    assert_eq!(
        model.block_record.value(),
        0x1F,
        "the Model layout must name *Model_Space, not the stale handle"
    );
}
