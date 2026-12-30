//! DWG read integrity (C3-015, C3-023): checksum mismatches are read notices,
//! and damaged or truncated input is refused or reported, never a panic.
use opencadcodec::{
    entities::{EntityType, Line},
    types::{DxfVersion, Vector3},
    CadDocument, DwgReader, DwgWriter,
};
use std::io::Cursor;

fn written(version: DxfVersion) -> Vec<u8> {
    let mut doc = CadDocument::with_version(version);
    doc.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::UNIT_X,
    )))
    .unwrap();
    DwgWriter::write_to_vec(&doc).unwrap()
}

fn checksum_notices(bytes: Vec<u8>) -> Vec<String> {
    let doc = DwgReader::from_stream(Cursor::new(bytes)).read().unwrap();
    doc.notifications
        .iter()
        .map(|n| n.message.clone())
        .filter(|m| m.contains("CRC-16 is") || m.contains("checksum is"))
        .collect()
}

#[test]
fn intact_r2000_and_r2018_files_raise_no_checksum_notice() {
    assert!(checksum_notices(written(DxfVersion::AC1015)).is_empty());
    assert!(checksum_notices(written(DxfVersion::AC1032)).is_empty());
}

#[test]
fn ac15_header_crc_mismatch_is_a_notice_and_the_file_still_reads() {
    let mut bytes = written(DxfVersion::AC1015);
    // 0x13: code page, outside the locator records; only the header CRC changes.
    bytes[0x13] ^= 0x01;
    let notices = checksum_notices(bytes);
    assert_eq!(notices.len(), 1, "one header CRC notice: {notices:?}");
    assert!(notices[0].starts_with("AC15 file header CRC-16 is "));
}

/// A damaged file is either refused, or read with at least one error notice
/// naming what failed. Silently empty output is the case this rules out.
fn refused_or_reported(bytes: Vec<u8>) -> bool {
    match DwgReader::from_stream(Cursor::new(bytes)).read() {
        Err(_) => true,
        Ok(doc) => doc.notifications.error_count() > 0,
    }
}

#[test]
fn truncated_r2000_file_is_refused_or_reported_without_a_panic() {
    let bytes = written(DxfVersion::AC1015);
    for cut in [0x40, 0x80, bytes.len() / 2] {
        let truncated = bytes[..cut].to_vec();
        assert!(
            refused_or_reported(truncated),
            "a file cut at {cut:#x} must be refused or reported"
        );
    }
}

#[test]
fn oversized_declared_section_length_is_refused_or_reported_without_a_panic() {
    let mut bytes = written(DxfVersion::AC1015);
    // The first locator record (0x19) is the header section: its size field sits
    // at 0x1E and is set past the end of the file. It is bounded by what the file
    // holds, so no large buffer is allocated.
    bytes[0x1E..0x22].copy_from_slice(&0x7FFF_FFF0_u32.to_le_bytes());
    assert!(
        refused_or_reported(bytes),
        "a header section past the end of the file must be refused or reported"
    );
}
