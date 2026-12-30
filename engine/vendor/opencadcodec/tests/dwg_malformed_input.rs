//! Malformed DWG input through the public reader: a damaged file must produce
//! an error or a recorded notification, never a panic or an abort.

use std::io::Cursor;
use std::path::Path;

use opencadcodec::io::dwg::checksum::apply_magic_sequence;
use opencadcodec::io::dwg::dwg_reader::DwgReader;
use opencadcodec::notification::NotificationType;

fn fixture(relative: &str) -> Vec<u8> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    std::fs::read(root.join(relative)).expect("fixture is in the repository")
}

/// A minimal AC1015 image: version, the six-record locator table and a
/// header locator whose declared size is `size`, padded to 200 bytes.
fn ac15_image_with_header_size(size: i32) -> Vec<u8> {
    let mut bytes = vec![0u8; 200];
    bytes[..6].copy_from_slice(b"AC1015");
    bytes[0x15..0x19].copy_from_slice(&6i32.to_le_bytes());
    // Six locators of nine bytes each: number, seeker, size. Only the Header
    // (number 0) carries the oversized value; the others are empty and distinct.
    for index in 0..6usize {
        let at = 0x19 + 9 * index;
        bytes[at] = index as u8;
        let (seeker, length) = if index == 0 { (0x61i32, size) } else { (0, 0) };
        bytes[at + 1..at + 5].copy_from_slice(&seeker.to_le_bytes());
        bytes[at + 5..at + 9].copy_from_slice(&length.to_le_bytes());
    }
    bytes
}

#[test]
fn ac15_section_declaring_more_bytes_than_the_file_holds_is_refused() {
    // i32::MAX is the largest declared size an AC15 locator can carry.
    let mut reader = DwgReader::from_stream(Cursor::new(ac15_image_with_header_size(i32::MAX)));
    let document = reader.read().expect("a damaged section is reported, not fatal");
    assert!(
        document
            .notifications
            .iter()
            .any(|n| n.notification_type == NotificationType::Error && n.message.contains("declares")),
        "the oversized header must be reported with its declared size; got {:?}",
        document.notifications.iter().map(|n| n.message.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn ac18_page_map_with_a_negative_decompressed_size_is_refused() {
    let mut bytes = fixture("tests/fixtures/dynamic-blocks/lookup.dwg");
    // Inner file header at 0x80 is masked; undo the mask to find the page map.
    let mut inner = bytes[0x80..0x80 + 0x6C].to_vec();
    apply_magic_sequence(&mut inner);
    let stored = u64::from_le_bytes(inner[0x54..0x5C].try_into().unwrap());
    let page_map = (stored + 0x100) as usize;
    // Page map system header: type(4), decompressed size(4), ...
    bytes[page_map + 4..page_map + 8].copy_from_slice(&(-1i32).to_le_bytes());

    let mut reader = DwgReader::from_stream(Cursor::new(bytes));
    let result = reader.read_file_header();
    assert!(result.is_err(), "a negative page-map size must not be decoded");
}

#[test]
fn truncated_dwg_reads_without_panicking() {
    let full = fixture("tests/fixtures/dynamic-blocks/lookup.dwg");
    for cut in [full.len() / 2, full.len() * 3 / 4, 0x200] {
        let bytes = full[..cut].to_vec();
        let mut reader = DwgReader::from_stream(Cursor::new(bytes));
        if let Ok(document) = reader.read() {
            assert!(
                document.notifications.has_type(NotificationType::Error)
                    || document.notifications.has_type(NotificationType::Warning),
                "a cut at {cut} bytes must leave a notification"
            );
        }
    }
}

