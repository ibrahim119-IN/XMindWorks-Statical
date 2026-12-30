//! A layout's typed plot settings are what the saved DXF holds. An edit made
//! after the file was read must reach the file even though raw plot codes
//! are stored, and raw codes the typed fields do not model must survive.

use std::io::Cursor;

use opencadcodec::objects::{Layout, ObjectType};
use opencadcodec::{CadDocument, DxfReader, DxfWriter};

fn layout_named<'a>(document: &'a mut CadDocument, name: &str) -> &'a mut Layout {
    document
        .objects
        .values_mut()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == name => Some(layout),
            _ => None,
        })
        .expect("layout exists")
}

#[test]
fn typed_plot_edit_reaches_the_file_over_stored_raw_codes() {
    // A new drawing already holds the paper layout "Layout1".
    let mut document = CadDocument::new();
    let layout = layout_named(&mut document, "Layout1");
    layout.raw_plot_settings_codes = Some(vec![
        (1, "Layout1".to_string()),
        (3, "kept".to_string()),
        (4, "ISO_A4_(297.00_x_210.00_MM)".to_string()),
        (7, "acad.ctb".to_string()),
    ]);
    // The edit made after the read: the typed fields change, the raw codes do not.
    layout.paper_size = "ANSI_A_(8.50_x_11.00_Inches)".to_string();
    layout.plot_style_sheet = "monochrome.ctb".to_string();

    let bytes = DxfWriter::new(&document).write_to_vec().expect("write DXF");
    let read = DxfReader::from_reader(Cursor::new(bytes))
        .expect("create DXF reader")
        .read()
        .expect("read DXF");

    let saved = read
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == "Layout1" => Some(layout),
            _ => None,
        })
        .expect("layout is read back");
    assert_eq!(saved.plot_style_sheet, "monochrome.ctb");
    assert_eq!(saved.paper_size, "ANSI_A_(8.50_x_11.00_Inches)");
    assert!(
        saved
            .raw_plot_settings_codes
            .as_ref()
            .is_some_and(|codes| codes.contains(&(3, "kept".to_string()))),
        "a raw code the typed fields do not model must be kept"
    );
}
