//! DIMTALN (tolerance alignment) is DIMSTYLE XDATA under `ACAD_DSTYLE_DIMTALN`,
//! written only away from its default, and read back onto the style in DXF and
//! DWG. The DXF layout (`1001 app`, `1070 392`, `1070 value`) is AutoCAD's.

use std::io::Cursor;

use opencadcodec::tables::DimStyle;
use opencadcodec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

fn document_with_styles() -> CadDocument {
    let mut doc = CadDocument::new();
    let mut operational = DimStyle::new("Operational");
    operational.dimtaln = 1;
    doc.dim_styles.add(operational).expect("add style");
    let mut annotative = DimStyle::new("Annotative Operational");
    annotative.dimtaln = 1;
    annotative.annotative = true;
    doc.dim_styles.add(annotative).expect("add style");
    doc.dim_styles
        .add(DimStyle::new("Decimal"))
        .expect("add style");
    doc
}

fn dxf_roundtrip(doc: &CadDocument) -> CadDocument {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("DXF write");
    DxfReader::from_reader(Cursor::new(bytes))
        .expect("DXF reader")
        .read()
        .expect("DXF read")
}

fn assert_styles(doc: &CadDocument) {
    assert_eq!(doc.dim_styles.get("Operational").expect("style").dimtaln, 1);
    let annotative = doc.dim_styles.get("Annotative Operational").expect("style");
    assert_eq!(
        annotative.dimtaln, 1,
        "next to AcadAnnotative, DIMTALN still reads"
    );
    assert!(
        annotative.annotative,
        "AcadAnnotative still reads with DIMTALN"
    );
    assert_eq!(doc.dim_styles.get("Decimal").expect("style").dimtaln, 0);
}

#[test]
fn dimtaln_round_trips_through_dxf_as_dimstyle_xdata() {
    let doc = document_with_styles();
    let text =
        String::from_utf8(DxfWriter::new(&doc).write_to_vec().expect("DXF write")).expect("utf8");
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    // The XDATA the DIMSTYLE records carry, as AutoCAD lays it out: the
    // application (group 1001), then 1070 392 and the value.
    let xdata: Vec<&[&str]> = lines
        .windows(6)
        .filter(|w| w[0] == "1001" && w[1] == "ACAD_DSTYLE_DIMTALN")
        .collect();
    assert_eq!(
        xdata.len(),
        2,
        "only the two styles away from the default carry it"
    );
    for window in xdata {
        assert_eq!(
            &window[2..],
            ["1070", "392", "1070", "1"],
            "DIMTALN XDATA layout"
        );
    }
    assert_styles(&dxf_roundtrip(&doc));
}

#[test]
fn dimtaln_round_trips_through_dwg() {
    let doc = document_with_styles();
    let bytes = DwgWriter::write_to_vec(&doc).expect("DWG write");
    let decoded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("DWG read");
    assert_styles(&decoded);
}

fn dimbreak_style_dxf(xdata: &str) -> CadDocument {
    let text = format!(
        "0\nSECTION\n2\nTABLES\n0\nTABLE\n2\nDIMSTYLE\n70\n1\n0\nDIMSTYLE\n2\nBreak\n70\n0\n1001\nACAD_DSTYLE_DIMBREAK\n{xdata}0\nENDTAB\n0\nENDSEC\n0\nEOF\n"
    );
    DxfReader::from_reader(Cursor::new(text.into_bytes()))
        .expect("reader")
        .read()
        .expect("read")
}

#[test]
fn dimbreak_size_reads_dimstyle_xdata() {
    let doc = dimbreak_style_dxf("1070\n391\n1040\n3.75\n");
    assert_eq!(
        doc.dim_styles.get("Break").expect("style").break_size,
        Some(3.75)
    );
}

#[test]
fn dimbreak_size_round_trips_through_dxf_and_dwg() {
    let mut doc = document_with_styles();
    doc.dim_styles
        .get_mut("Operational")
        .expect("style")
        .break_size = Some(3.75);
    doc.dim_styles
        .get_mut("Annotative Operational")
        .expect("style")
        .break_size = Some(0.125);
    let text =
        String::from_utf8(DxfWriter::new(&doc).write_to_vec().expect("write")).expect("utf8");
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let records: Vec<&[&str]> = lines
        .windows(6)
        .filter(|w| w[0] == "1001" && w[1] == "ACAD_DSTYLE_DIMBREAK")
        .collect();
    assert_eq!(records.len(), 2, "the style without a size emits no record");
    for record in records {
        assert_eq!(&record[2..5], ["1070", "391", "1040"]);
    }
    let bytes = DwgWriter::write_to_vec(&doc).expect("DWG write");
    let dwg = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("DWG read");
    for decoded in [dxf_roundtrip(&doc), dwg] {
        assert_eq!(
            decoded
                .dim_styles
                .get("Operational")
                .expect("style")
                .break_size,
            Some(3.75)
        );
        assert_eq!(
            decoded
                .dim_styles
                .get("Annotative Operational")
                .expect("style")
                .break_size,
            Some(0.125)
        );
        assert_eq!(
            decoded.dim_styles.get("Decimal").expect("style").break_size,
            None
        );
        assert_styles(&decoded);
    }
}

#[test]
fn dimbreak_size_ignores_malformed_dimstyle_xdata() {
    for values in [
        "1040\n3.75\n",
        "1070\n392\n1040\n3.75\n",
        "1070\n391\n",
        "1070\n391\n1040\n-3.75\n",
        "1070\n391\n1040\nNaN\n",
    ] {
        let doc = dimbreak_style_dxf(values);
        assert_eq!(doc.dim_styles.get("Break").expect("style").break_size, None);
    }
}
