//! What AutoCAD writes into the AC21 (R2007) section map, read in place from the
//! sample set. The sample set is Autodesk-produced and stays in the git-ignored
//! `plan/autocad` folder; these tests never copy it.

use std::collections::BTreeSet;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::io::dwg::dwg_reader::DwgFileHeaderInfo;
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter};

fn find_autocad_samples() -> Result<PathBuf, String> {
    let start = Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in start.ancestors() {
        let folder = dir.join("plan").join("autocad").join("samples");
        if folder.join("manifest.txt").is_file() {
            return Ok(folder);
        }
    }
    Err(format!(
        "the AutoCAD sample set is missing: there is no plan/autocad/samples/manifest.txt in {} \
         or any folder above it",
        start.display()
    ))
}

/// The file header of the AC21 sample, read in place.
fn sample_header() -> DwgFileHeaderInfo {
    sample_header_of("sample-ac1021.dwg")
}

/// The file header of an AC21 sample by file name, read in place.
fn sample_header_of(file_name: &str) -> DwgFileHeaderInfo {
    let folder = find_autocad_samples().expect("the AutoCAD sample set is present");
    let path = folder.join(file_name);
    let file =
        File::open(&path).unwrap_or_else(|error| panic!("cannot open {}: {error}", path.display()));
    DwgReader::from_stream(BufReader::new(file))
        .read_file_header()
        .expect("the AC21 sample header reads")
}

/// AutoCAD 2027 writes encryption 0 for every section of the AC21 sample. The sample
/// has no FileDepList or VBAProject section, so this does not measure those two.
/// Run with `cargo test --test ac21_sample_section_map -- --ignored`.
#[test]
#[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
fn autocad_ac21_sample_sections_are_written_unencrypted() {
    let header = sample_header();
    assert!(
        !header.section_descriptors.is_empty(),
        "the sample has sections"
    );
    for section in &header.section_descriptors {
        assert_eq!(
            section.encrypted, 0,
            "AutoCAD wrote {} with encryption {}",
            section.name, section.encrypted
        );
    }
}

/// AutoCAD 2027 saved `sample-ac1021-xref.dwg` as 2007 with an xref attached. Its
/// section map decodes in full and names 13 sections, the same set as the plain sample,
/// with XrefManifest and no FileDepList. So this sample does not give C4-015 a
/// FileDepList encryption to measure.
#[test]
#[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
fn autocad_ac21_xref_sample_names_no_file_dep_list() {
    let header = sample_header_of("sample-ac1021-xref.dwg");
    let names: Vec<&str> = header
        .section_descriptors
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    assert!(
        names.contains(&"AcDb:XrefManifest"),
        "the xref sample names XrefManifest: {names:?}"
    );
    assert!(
        !names.contains(&"AcDb:FileDepList"),
        "the xref sample's section map names no FileDepList (measured 2026-10-15): {names:?}"
    );
    let metadata = header
        .ac21_metadata
        .as_ref()
        .expect("an AC21 sample carries its metadata");
    assert_eq!(
        metadata.sections_amount as usize,
        names.len() + 1,
        "sections_amount: the named sections plus the closing entry"
    );
}

/// A TYREX AC21 save names the sample's 13 sections except AcDb:AppInfoHistory, and
/// stores each shared section with the encryption the sample stores (0). The
/// AppInfoHistory exception is the 32-byte prefix that TYREX cannot produce.
#[test]
#[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
fn tyrex_ac21_save_names_the_sample_sections_except_app_info_history() {
    let sample = sample_header();
    let sample_names: BTreeSet<String> = sample
        .section_descriptors
        .iter()
        .map(|section| section.name.clone())
        .collect();
    assert_eq!(sample_names.len(), 13, "the sample names 13 sections");

    let mut document = CadDocument::with_version(DxfVersion::AC1021);
    document
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        )))
        .expect("the drawing takes the line");
    let bytes = DwgWriter::write_to_vec(&document).expect("the DWG writer accepts the drawing");
    let saved = DwgReader::from_stream(Cursor::new(bytes))
        .read_file_header()
        .expect("the saved AC21 header reads back");

    let mut written: BTreeSet<String> = saved
        .section_descriptors
        .iter()
        .map(|section| section.name.clone())
        .collect();
    assert!(
        !written.contains("AcDb:AppInfoHistory"),
        "TYREX does not write AppInfoHistory"
    );
    written.insert("AcDb:AppInfoHistory".to_string());
    assert_eq!(
        written, sample_names,
        "the TYREX save names the sample's sections, with AppInfoHistory as the one exception"
    );

    for section in &saved.section_descriptors {
        let in_sample = sample
            .section_descriptors
            .iter()
            .find(|s| s.name == section.name)
            .expect("the sample names every section TYREX writes");
        assert_eq!(
            section.encrypted, in_sample.encrypted,
            "{}: encryption matches the sample's",
            section.name
        );
    }
}

/// AutoCAD declares one section more than its map names: the closing entry the map
/// ends with (C4-007). The sample names 13 sections and declares 14.
#[test]
#[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
fn autocad_ac21_sample_declares_one_section_more_than_its_map_names() {
    let header = sample_header();
    let metadata = header
        .ac21_metadata
        .as_ref()
        .expect("an AC21 sample carries its metadata");
    assert_eq!(
        metadata.sections_amount as usize,
        header.section_descriptors.len() + 1,
        "sections_amount: the named sections plus the closing entry"
    );
}
