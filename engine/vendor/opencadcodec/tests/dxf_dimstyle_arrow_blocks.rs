//! DIMSTYLE arrow block references on DXF read.
//!
//! R12-R14 files name the arrow blocks (groups 5, 6, 7) and carry no handles
//! for them: the reader resolves each name to its BLOCK_RECORD at read. A
//! leader block handle (group 341) that names no block record is dropped with
//! one notice.

use std::io::Cursor;

use opencadcodec::notification::NotificationType;
use opencadcodec::types::{DxfVersion, Handle};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

/// A hand-written R14-style drawing: one DIMSTYLE that names the arrow block
/// `_ARCHTICK` (group 5), and the BLOCK `_ARCHTICK` with its BLOCK_RECORD (handle
/// 20). `leader` is the DIMSTYLE leader block handle (group 341), if any, and
/// `dimblk` the DIMBLK handle (group 342), if any.
fn r14_drawing(leader: Option<&str>, dimblk: Option<&str>) -> String {
    let mut pairs: Vec<(&str, String)> = [
        ("0", "SECTION"),
        ("2", "HEADER"),
        ("9", "$ACADVER"),
        ("1", "AC1014"),
        ("0", "ENDSEC"),
        ("0", "SECTION"),
        ("2", "TABLES"),
        ("0", "TABLE"),
        ("2", "BLOCK_RECORD"),
        ("70", "3"),
        ("0", "BLOCK_RECORD"),
        ("2", "*Model_Space"),
        ("5", "1F"),
        ("340", "0"),
        ("70", "0"),
        ("0", "BLOCK_RECORD"),
        ("2", "*Paper_Space"),
        ("5", "1E"),
        ("340", "0"),
        ("70", "0"),
        ("0", "BLOCK_RECORD"),
        ("2", "_ARCHTICK"),
        ("5", "20"),
        ("340", "0"),
        ("70", "0"),
        ("0", "ENDTAB"),
        ("0", "TABLE"),
        ("2", "DIMSTYLE"),
        ("70", "1"),
        ("0", "DIMSTYLE"),
        ("2", "Standard"),
        ("70", "0"),
        ("5", "_ARCHTICK"),
        ("105", "21"),
    ]
    .into_iter()
    .map(|(code, value)| (code, value.to_string()))
    .collect();
    if let Some(leader) = leader {
        pairs.push(("341", leader.to_string()));
    }
    if let Some(dimblk) = dimblk {
        pairs.push(("342", dimblk.to_string()));
    }
    let tail = [
        ("0", "ENDTAB"),
        ("0", "ENDSEC"),
        ("0", "SECTION"),
        ("2", "BLOCKS"),
        ("0", "BLOCK"),
        ("5", "1E"),
        ("8", "0"),
        ("2", "*Paper_Space"),
        ("70", "0"),
        ("0", "ENDBLK"),
        ("5", "1D"),
        ("8", "0"),
        ("0", "BLOCK"),
        ("5", "20"),
        ("8", "0"),
        ("2", "_ARCHTICK"),
        ("70", "0"),
        ("0", "LINE"),
        ("5", "22"),
        ("8", "0"),
        ("10", "0.0"),
        ("20", "0.0"),
        ("30", "0.0"),
        ("11", "1.0"),
        ("21", "1.0"),
        ("31", "0.0"),
        ("0", "ENDBLK"),
        ("5", "23"),
        ("8", "0"),
        ("0", "ENDSEC"),
        ("0", "SECTION"),
        ("2", "ENTITIES"),
        ("0", "ENDSEC"),
        ("0", "EOF"),
    ];
    pairs.extend(
        tail.into_iter()
            .map(|(code, value)| (code, value.to_string())),
    );
    let mut text = String::new();
    for (code, value) in pairs {
        text.push_str(&format!("{code:>3}\n{value}\n"));
    }
    text
}

fn read_text(text: &str) -> CadDocument {
    DxfReader::from_reader(Cursor::new(text.as_bytes().to_vec()))
        .expect("DXF reader init failed")
        .read()
        .expect("DXF read failed")
}

fn write_text(doc: &CadDocument, version: DxfVersion) -> String {
    let mut saved = doc.clone();
    saved.version = version;
    String::from_utf8(
        DxfWriter::new(&saved)
            .write_to_vec()
            .expect("DXF write failed"),
    )
    .expect("DXF is text")
}

fn block_handle(doc: &CadDocument, name: &str) -> Handle {
    doc.block_records
        .get(name)
        .expect("the drawing has the block record")
        .handle
}

#[test]
fn named_arrow_block_resolves_to_its_block_record_on_read() {
    let doc = read_text(&r14_drawing(None, None));
    let style = doc
        .dim_styles
        .get("Standard")
        .expect("the DIMSTYLE is read");
    let expected = block_handle(&doc, "_ARCHTICK");
    assert!(!expected.is_null(), "the block record has a handle");
    assert_eq!(style.dimblk_name, "_ARCHTICK");
    assert_eq!(
        style.dimblk, expected,
        "DIMBLK resolves to the block record of the same name, in memory after the read"
    );
}

#[test]
fn named_arrow_block_handle_is_written_and_kept_through_a_2018_save() {
    let doc = read_text(&r14_drawing(None, None));
    let expected = block_handle(&doc, "_ARCHTICK");
    let text = write_text(&doc, DxfVersion::AC1032);

    // Group 342 of the saved DIMSTYLE holds the block record's handle.
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let expected_hex = format!("{:X}", expected.value());
    let written = lines
        .windows(2)
        .any(|pair| pair[0] == "342" && pair[1] == expected_hex);
    assert!(
        written,
        "the saved DIMSTYLE writes group 342 = {expected_hex}"
    );

    let reopened = read_text(&text);
    let style = reopened
        .dim_styles
        .get("Standard")
        .expect("the DIMSTYLE survives the save");
    assert_eq!(
        style.dimblk, expected,
        "DIMBLK after reopening the saved file"
    );
    assert_eq!(
        block_handle(&reopened, "_ARCHTICK"),
        expected,
        "the block record keeps its handle"
    );
}

#[test]
fn leader_block_handle_naming_no_block_record_is_dropped_with_one_notice() {
    // ABC is not the handle of any BLOCK_RECORD in this drawing.
    let doc = read_text(&r14_drawing(Some("ABC"), None));
    let style = doc
        .dim_styles
        .get("Standard")
        .expect("the DIMSTYLE is read");
    assert!(
        style.dimldrblk.is_null(),
        "a leader block handle that names no block record is not kept"
    );
    let notices: Vec<_> = doc
        .notifications
        .iter()
        .filter(|notice| notice.notification_type == NotificationType::Warning)
        .filter(|notice| notice.message.contains("name no block record"))
        .collect();
    assert_eq!(notices.len(), 1, "exactly one read notice: {notices:?}");
}

#[test]
fn dimblk_handle_naming_no_block_record_is_dropped_with_one_notice_and_its_name_resolves() {
    // The DIMSTYLE names _ARCHTICK (group 5) and carries a DIMBLK handle (group 342)
    // that names no block record. The handle is dropped with one notice, and the name
    // then resolves the arrow to _ARCHTICK's record, as it does without a handle.
    let doc = read_text(&r14_drawing(None, Some("ABC")));
    let style = doc
        .dim_styles
        .get("Standard")
        .expect("the DIMSTYLE is read");
    assert_eq!(
        style.dimblk,
        block_handle(&doc, "_ARCHTICK"),
        "the name resolves once the dangling handle is gone"
    );
    let notices: Vec<_> = doc
        .notifications
        .iter()
        .filter(|notice| notice.notification_type == NotificationType::Warning)
        .filter(|notice| notice.message.contains("name no block record"))
        .collect();
    assert_eq!(notices.len(), 1, "exactly one read notice: {notices:?}");
}

#[test]
fn leader_block_handle_naming_a_block_record_is_kept() {
    let doc = read_text(&r14_drawing(Some("20"), None));
    let style = doc
        .dim_styles
        .get("Standard")
        .expect("the DIMSTYLE is read");
    assert_eq!(style.dimldrblk, block_handle(&doc, "_ARCHTICK"));
    assert!(
        !doc.notifications
            .iter()
            .any(|notice| notice.message.contains("name no block record")),
        "no notice for a valid leader block"
    );
}
