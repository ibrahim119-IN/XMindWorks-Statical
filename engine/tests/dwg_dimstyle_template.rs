//! A DWG drawing holds only the dimension styles it defines. A new document
//! starts with a template "Standard" dimension style whose DIMTXSTY is the
//! template text style; a drawing without its own "Standard" must not come
//! back with that entry, and no saved drawing may point a dimension style at a
//! text style it does not contain. AutoCAD refuses a drawing whose
//! dimension-style table points at a missing text style.

use std::io::Cursor;

use codec::tables::DimStyle;
use codec::types::{DxfVersion, Handle};
use codec::{CadDocument, DwgReader, DwgWriter, DxfWriter};

/// A drawing whose dimension-style table has no "Standard", like the Floor
/// Plan sample (its only dimension style is RGA1-8).
fn drawing_without_standard_dimstyle() -> CadDocument {
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.dim_styles.remove("Standard");
    let text_style = doc
        .text_styles
        .get("Standard")
        .expect("a new drawing has the Standard text style")
        .handle;
    let handle = doc.allocate_handle();
    let mut rga = DimStyle::new("RGA1-8");
    rga.handle = handle;
    rga.dimtxsty_handle = text_style;
    doc.dim_styles.add(rga).expect("add RGA1-8");
    doc.header.current_dimstyle_handle = handle;
    doc
}

#[test]
fn a_drawing_without_a_standard_dimstyle_does_not_come_back_with_one() {
    let doc = drawing_without_standard_dimstyle();
    let bytes = DwgWriter::write_to_vec(&doc).expect("write dwg");
    let loaded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read dwg");

    assert!(
        loaded.dim_styles.get("RGA1-8").is_some(),
        "the drawing's own dimension style is lost"
    );
    assert!(
        loaded.dim_styles.get("Standard").is_none(),
        "the template Standard dimension style came back although the drawing does not define it"
    );
    for style in loaded.dim_styles.iter() {
        assert!(
            style.dimtxsty_handle.is_null()
                || loaded
                    .text_styles
                    .iter()
                    .any(|text| text.handle == style.dimtxsty_handle),
            "dimension style {} points at text style {:?} that the drawing does not contain",
            style.name,
            style.dimtxsty_handle,
        );
    }
}

#[test]
fn a_dimension_style_never_points_at_a_text_style_the_drawing_lacks() {
    // A handle no object of the drawing uses.
    let missing = Handle::new(0x9D1);
    let mut doc = CadDocument::with_version(DxfVersion::AC1032);
    doc.dim_styles
        .get_mut("Standard")
        .expect("a new drawing has the Standard dimension style")
        .dimtxsty_handle = missing;

    // DXF: no 340 (DIMTXSTY) pair carries the missing handle.
    let dxf = DxfWriter::new(&doc).write_to_vec().expect("write dxf");
    let text = String::from_utf8_lossy(&dxf);
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    assert!(
        !lines
            .windows(2)
            .any(|pair| pair[0] == "340" && pair[1] == "9D1"),
        "a DXF dimension style carries 340 pointing at a missing text style"
    );

    // DWG: the saved dimension style does not point at the missing handle, and
    // any handle it keeps is a text style the drawing contains.
    let bytes = DwgWriter::write_to_vec(&doc).expect("write dwg");
    let loaded = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .expect("read dwg");
    let standard = loaded
        .dim_styles
        .get("Standard")
        .expect("the drawing keeps its Standard dimension style");
    assert_ne!(
        standard.dimtxsty_handle, missing,
        "a saved dimension style points at a text style the drawing does not contain"
    );
    assert!(
        standard.dimtxsty_handle.is_null()
            || loaded
                .text_styles
                .iter()
                .any(|text| text.handle == standard.dimtxsty_handle),
        "a saved dimension style points at a text style the drawing does not contain"
    );
}
