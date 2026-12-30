//! The AC21 (R2007) section map a DWG save writes is read back against the sections
//! the save wrote: it names each section once, counts the sections the metadata
//! declares, and places each section's pages in the page map.

use std::io::Cursor;

use opencadcodec::entities::{EntityType, Line};
use opencadcodec::types::{DxfVersion, Vector3};
use opencadcodec::{CadDocument, DwgReader, DwgWriter};

#[test]
fn ac21_section_map_lists_the_sections_the_save_wrote_and_their_pages() {
    let mut document = CadDocument::with_version(DxfVersion::AC1021);
    document
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        )))
        .expect("the drawing takes the line");
    let bytes = DwgWriter::write_to_vec(&document).expect("the DWG writer accepts the drawing");
    let header = DwgReader::from_stream(Cursor::new(bytes))
        .read_file_header()
        .expect("the saved AC21 header reads back");

    let names: Vec<&str> = header
        .section_descriptors
        .iter()
        .map(|section| section.name.as_str())
        .collect();
    for required in [
        "AcDb:Header",
        "AcDb:Classes",
        "AcDb:Handles",
        "AcDb:AcDbObjects",
    ] {
        assert!(
            names.contains(&required),
            "{required} is in the section map: {names:?}"
        );
    }
    let mut unique = names.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(
        unique.len(),
        names.len(),
        "each section is named once: {names:?}"
    );

    // The sections a TYREX AC21 save writes, as AutoCAD's sample-ac1021.dwg names them:
    // all 13 of the sample's sections except AcDb:AppInfoHistory, which TYREX does not
    // write because its 32-byte prefix is an Autodesk signature TYREX cannot produce.
    // The ignored test in ac21_sample_section_map.rs checks this list against the sample.
    let mut expected = [
        "AcDb:AcDbObjects",
        "AcDb:AppInfo",
        "AcDb:AuxHeader",
        "AcDb:Classes",
        "AcDb:Handles",
        "AcDb:Header",
        "AcDb:ObjFreeSpace",
        "AcDb:Preview",
        "AcDb:RevHistory",
        "AcDb:SummaryInfo",
        "AcDb:Template",
        "AcDb:XrefManifest",
    ];
    expected.sort_unstable();
    let mut written = names.clone();
    written.sort_unstable();
    assert_eq!(
        written, expected,
        "a TYREX AC21 save names the sample's sections except AppInfoHistory"
    );
    for section in &header.section_descriptors {
        assert_eq!(
            section.encrypted, 0,
            "{}: stored unencrypted, the table's value for it",
            section.name
        );
    }

    let metadata = header
        .ac21_metadata
        .as_ref()
        .expect("an AC21 file carries its metadata");
    // AutoCAD declares the named sections plus one closing entry (see
    // ac21_sample_section_map.rs).
    assert_eq!(
        metadata.sections_amount as usize,
        names.len() + 1,
        "the metadata declares the named sections and the closing entry"
    );

    for section in &header.section_descriptors {
        assert_eq!(
            section.pages.len() as u64,
            section.page_count,
            "{}: the map counts its pages",
            section.name
        );
        for page in &section.pages {
            assert!(
                header.page_records.contains_key(&(page.page_number as i32)),
                "{}: page {} is in the page map",
                section.name,
                page.page_number
            );
        }
    }
}
