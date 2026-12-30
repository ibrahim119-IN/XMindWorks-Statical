//! An xref's loaded state is its BLOCK record's unloaded flag. AutoCAD keeps it in
//! the DWG BLOCK_HEADER loaded bit (0 loaded, 1 unloaded) and in the DXF BLOCK code 70
//! (bit 32 resolved: 36 loaded, 4 unloaded). These tests read AutoCAD's references of
//! the xref `b1-xchild` (plan/autocad/ref/b1-xparent-*.dwg/.dxf) and check that the
//! state survives open, save and reopen. The references are AutoCAD output and are
//! not in the repository, so each test skips when they are absent.

use std::io::Cursor;
use std::path::PathBuf;

use opencadcodec::tables::BlockRecord;
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter, DxfReader, DxfWriter};

const XREF: &str = "b1-xchild";

/// The AutoCAD reference `name` in plan/autocad/ref, or None when it is absent.
fn reference(name: &str) -> Option<PathBuf> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../plan/autocad/ref")
        .join(name);
    if path.exists() {
        Some(path)
    } else {
        eprintln!("reference {name} missing — skipping");
        None
    }
}

fn dwg_open(path: &PathBuf) -> CadDocument {
    DwgReader::from_file(path)
        .expect("open DWG reference")
        .read()
        .expect("read DWG reference")
}

fn dwg_roundtrip(doc: &CadDocument) -> CadDocument {
    let bytes = DwgWriter::write_to_vec(doc).expect("DWG write failed");
    DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("DWG read failed")
}

fn dxf_open(path: &PathBuf) -> CadDocument {
    DxfReader::from_file(path)
        .expect("open DXF reference")
        .read()
        .expect("read DXF reference")
}

fn dxf_text(doc: &CadDocument) -> String {
    String::from_utf8(DxfWriter::new(doc).write_to_vec().expect("DXF write failed"))
        .expect("DXF is text")
}

fn dxf_roundtrip(doc: &CadDocument) -> CadDocument {
    let bytes = DxfWriter::new(doc).write_to_vec().expect("DXF write failed");
    DxfReader::from_reader(Cursor::new(bytes))
        .expect("DXF reader init failed")
        .read()
        .expect("DXF read failed")
}

/// Whether the xref block record is unloaded in `doc`.
fn xref_unloaded(doc: &CadDocument) -> bool {
    let record = doc
        .block_records
        .get(XREF)
        .expect("the xref block record is in the drawing");
    assert!(record.flags.is_xref, "{XREF} is an xref");
    record.flags.is_xref_unloaded
}

/// The code 70 flags of the BLOCK entity named `name` in DXF text, as written.
fn block_flags_in_dxf(text: &str, name: &str) -> Option<i32> {
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut in_block = false;
    let mut block_name: Option<&str> = None;
    let mut flags: Option<i32> = None;
    for pair in lines.chunks(2) {
        let [code, value] = pair else { break };
        match (*code, *value) {
            ("0", "BLOCK") => {
                in_block = true;
                block_name = None;
                flags = None;
            }
            ("0", "ENDBLK") => {
                if in_block && block_name == Some(name) {
                    return flags;
                }
                in_block = false;
            }
            ("2", value) if in_block && block_name.is_none() => block_name = Some(value),
            ("70", value) if in_block && flags.is_none() => flags = value.parse().ok(),
            _ => {}
        }
    }
    None
}

/// A drawing whose only block is the xref `XREF`, loaded or unloaded.
fn xref_document(unloaded: bool) -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    let mut record = BlockRecord::new(XREF);
    record.handle = doc.allocate_handle();
    record.block_entity_handle = doc.allocate_handle();
    record.block_end_handle = doc.allocate_handle();
    record.base_point = Vector3::ZERO;
    record.flags.is_xref = true;
    record.flags.is_xref_unloaded = unloaded;
    record.xref_path = format!(".\\{XREF}.dwg");
    doc.block_records.add(record).unwrap();
    doc
}

#[test]
fn dwg_reads_the_loaded_and_unloaded_xref_as_autocad_wrote_them() {
    let (Some(loaded), Some(unloaded)) = (
        reference("b1-xparent-loaded.dwg"),
        reference("b1-xparent-unloaded.dwg"),
    ) else {
        return;
    };
    assert!(!xref_unloaded(&dwg_open(&loaded)), "loaded: the bit is 0");
    assert!(xref_unloaded(&dwg_open(&unloaded)), "unloaded: the bit is 1");
}

#[test]
fn dwg_unloaded_xref_stays_unloaded_through_save_and_reopen() {
    let (Some(loaded), Some(unloaded)) = (
        reference("b1-xparent-loaded.dwg"),
        reference("b1-xparent-unloaded.dwg"),
    ) else {
        return;
    };
    assert!(xref_unloaded(&dwg_roundtrip(&dwg_open(&unloaded))));
    assert!(!xref_unloaded(&dwg_roundtrip(&dwg_open(&loaded))));
    assert!(xref_unloaded(&dwg_roundtrip(&xref_document(true))));
    assert!(!xref_unloaded(&dwg_roundtrip(&xref_document(false))));
}

#[test]
fn dxf_reads_the_loaded_and_unloaded_xref_as_autocad_wrote_them() {
    let (Some(loaded), Some(unloaded)) = (
        reference("b1-xparent-loaded.dxf"),
        reference("b1-xparent-unloaded.dxf"),
    ) else {
        return;
    };
    assert!(!xref_unloaded(&dxf_open(&loaded)), "loaded: 70 = 36");
    assert!(xref_unloaded(&dxf_open(&unloaded)), "unloaded: 70 = 4");
}

#[test]
fn dxf_writes_the_xref_state_as_autocad_does() {
    // The references' own BLOCK 70 values, read with the same helper as the output.
    if let (Some(loaded), Some(unloaded)) = (
        reference("b1-xparent-loaded.dxf"),
        reference("b1-xparent-unloaded.dxf"),
    ) {
        let loaded_text = std::fs::read_to_string(&loaded).expect("read DXF reference");
        let unloaded_text = std::fs::read_to_string(&unloaded).expect("read DXF reference");
        assert_eq!(block_flags_in_dxf(&loaded_text, XREF), Some(36));
        assert_eq!(block_flags_in_dxf(&unloaded_text, XREF), Some(4));
        // Written from AutoCAD's own reading, the codec gives the same codes.
        assert_eq!(block_flags_in_dxf(&dxf_text(&dxf_open(&loaded)), XREF), Some(36));
        assert_eq!(block_flags_in_dxf(&dxf_text(&dxf_open(&unloaded)), XREF), Some(4));
    }
    assert_eq!(block_flags_in_dxf(&dxf_text(&xref_document(false)), XREF), Some(36));
    assert_eq!(block_flags_in_dxf(&dxf_text(&xref_document(true)), XREF), Some(4));
}

#[test]
fn dxf_unloaded_xref_stays_unloaded_through_save_and_reopen() {
    assert!(xref_unloaded(&dxf_roundtrip(&xref_document(true))));
    assert!(!xref_unloaded(&dxf_roundtrip(&xref_document(false))));
    if let Some(unloaded) = reference("b1-xparent-unloaded.dxf") {
        assert!(xref_unloaded(&dxf_roundtrip(&dxf_open(&unloaded))));
    }
}
