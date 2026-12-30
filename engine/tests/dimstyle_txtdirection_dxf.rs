//! DIMTXTDIRECTION is DXF group 294 in a DIMSTYLE entry. AutoCAD writes the
//! same code in the DSTYLE override xdata of a dimension (`1070 294`, `1070 1`);
//! group 295 is DIMALTMZF, so it must never be read as the text direction.

use std::io::Cursor;

use codec::tables::DimStyle;
use codec::types::DxfVersion;
use codec::{CadDocument, DxfReader, DxfWriter};

/// The (code, value) groups of the DIMSTYLE entry called `name`.
fn dimstyle_groups(text: &str, name: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = text.lines().collect();
    let pairs: Vec<(String, String)> = lines
        .chunks_exact(2)
        .map(|pair| (pair[0].trim().to_string(), pair[1].trim().to_string()))
        .collect();
    let start = pairs
        .iter()
        .enumerate()
        .position(|(i, (code, value))| {
            code == "2"
                && value == name
                && i > 0
                && pairs[i - 1].1.starts_with("AcDbDimStyleTableRecord")
        })
        .expect("the DIMSTYLE entry is written");
    pairs[start + 1..]
        .iter()
        .take_while(|(code, _)| code != "0")
        .cloned()
        .collect()
}

fn document_with(style: DimStyle) -> CadDocument {
    let mut doc = CadDocument::new();
    doc.version = DxfVersion::AC1032;
    doc.dim_styles.add(style).expect("add style");
    doc
}

fn write_text(doc: &CadDocument) -> String {
    String::from_utf8(DxfWriter::new(doc).write_to_vec().expect("write")).expect("utf8")
}

#[test]
fn dimtxtdirection_is_written_as_group_294_and_read_back() {
    let mut style = DimStyle::new("Slanted");
    style.dimtxtdirection = true;
    let text = write_text(&document_with(style));

    let groups = dimstyle_groups(&text, "Slanted");
    assert!(
        groups.contains(&("294".to_string(), "1".to_string())),
        "DIMTXTDIRECTION is group 294, got {groups:?}"
    );
    assert!(
        !groups.iter().any(|(code, _)| code == "295"),
        "group 295 is DIMALTMZF and must not carry the text direction"
    );

    let loaded = DxfReader::from_reader(Cursor::new(text.into_bytes()))
        .expect("reader")
        .read()
        .expect("read");
    let style = loaded.dim_styles.get("Slanted").expect("Slanted survives");
    assert!(
        style.dimtxtdirection,
        "group 294 reads back as the text direction"
    );
}

#[test]
fn group_295_is_not_read_as_the_text_direction() {
    // A default style writes no text-direction group. Insert group 295 = 1 (the
    // DIMALTMZF code) into the entry, as a file written by another tool may.
    let style = DimStyle::new("Plain");
    let text = write_text(&document_with(style));
    let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
    let name_at = lines
        .windows(2)
        .position(|w| w[0].trim() == "2" && w[1].trim() == "Plain")
        .expect("the Plain entry is written");
    lines.insert(name_at + 2, "295".to_string());
    lines.insert(name_at + 3, "1".to_string());
    let edited = lines.join("\r\n");

    let loaded = DxfReader::from_reader(Cursor::new(edited.into_bytes()))
        .expect("reader")
        .read()
        .expect("read");
    let style = loaded.dim_styles.get("Plain").expect("Plain survives");
    assert!(
        !style.dimtxtdirection,
        "group 295 must not set DIMTXTDIRECTION"
    );
}
