//! PUBLISH through the app's own paths: the sheets are built by the plot page
//! path, written as PDF / PNG files, and read back from those files.

use super::*;
use serde_json::json;

/// The embedded-image fixture: its Layout1, plus a Layout2 on an A4 landscape sheet.
fn two_layout_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.document = crate::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("../../../tests/fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");
    app.tabs[i].scene.set_current_layout("Layout1".into());
    app.tabs[i]
        .scene
        .document
        .add_layout("Layout2")
        .expect("a second layout");
    let reply = app.control_request(json!({
        "op": "page_setup_set",
        "request_id": "t6l4-layout2-a4",
        "document_id": app.tabs[i].id,
        "layout": "Layout2",
        "paper": "ISO_A4_(297.00_x_210.00_MM)",
        "orientation": "landscape",
    }));
    assert_eq!(reply.0["ok"], true, "A4 page setup for Layout2: {}", reply.0);
    app
}

fn fixture_path() -> PathBuf {
    PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/embedded-image-print.dxf"
    ))
}

fn run_in(
    folder: &Path,
    target: PublishTarget,
    multi_sheet: bool,
    copies: u32,
    stem: &str,
) -> PublishRun {
    PublishRun {
        target,
        multi_sheet,
        folder: folder.to_path_buf(),
        file_stem: stem.into(),
        copies,
        plot_stamp: false,
        merge_lines: false,
        background: false,
    }
}

fn sheet(layout: &str) -> PublishSheetRef {
    PublishSheetRef {
        path: None,
        layout: layout.into(),
    }
}

/// A fresh scratch folder for one test's output.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "ocs-t6l4-{name}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// The size in millimetres of each page of a PDF.
fn pdf_page_sizes_mm(bytes: &[u8]) -> Vec<(f64, f64)> {
    let pdf = hayro::hayro_syntax::Pdf::new(std::sync::Arc::new(bytes.to_vec()))
        .expect("the output is a PDF");
    pdf.pages()
        .iter()
        .map(|page| {
            let (w, h) = page.render_dimensions();
            (f64::from(w) * 25.4 / 72.0, f64::from(h) * 25.4 / 72.0)
        })
        .collect()
}

fn assert_mm(actual: (f64, f64), expected: (f64, f64), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 0.5 && (actual.1 - expected.1).abs() < 0.5,
        "{what}: {:.1} x {:.1} mm, expected {:.1} x {:.1}",
        actual.0,
        actual.1,
        expected.0,
        expected.1
    );
}

#[test]
fn a_multi_sheet_pdf_has_one_page_per_sheet_in_list_order_at_each_sheets_size() {
    let mut app = two_layout_app();
    let folder = scratch("order");
    let sheets = [sheet("Layout2"), sheet("Layout1")];
    let plan = app
        .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, true, 1, "order"))
        .expect("both sheets build");
    let expected: Vec<(f64, f64)> = plan
        .sheets
        .iter()
        .map(|sheet| (sheet.page.paper_w, sheet.page.paper_h))
        .collect();
    assert_mm(expected[0], (297.0, 210.0), "Layout2 is the A4 sheet");
    let message = write_publish(plan).expect("the sheets write");
    assert!(message.contains("Published 2 sheets"), "{message}");
    let bytes = std::fs::read(folder.join("order.pdf")).expect("the multi-sheet file");
    let pages = pdf_page_sizes_mm(&bytes);
    assert_eq!(pages.len(), 2, "one page per sheet");
    for (page, size) in pages.iter().zip(&expected) {
        assert_mm(*page, *size, "a page keeps its sheet's size and list position");
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn copies_repeat_each_sheet_and_one_file_per_sheet_is_named_by_drawing_and_layout() {
    let mut app = two_layout_app();
    let folder = scratch("copies");
    let sheets = [sheet("Layout2"), sheet("Layout1")];
    let plan = app
        .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, true, 2, "copies"))
        .unwrap();
    write_publish(plan).unwrap();
    let pages = pdf_page_sizes_mm(&std::fs::read(folder.join("copies.pdf")).unwrap());
    assert_eq!(pages.len(), 4, "two copies of two sheets");

    let plan = app
        .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, false, 1, "copies"))
        .unwrap();
    write_publish(plan).unwrap();
    let stem = drawing_stem(app.tabs[app.active_tab].current_path.as_deref());
    for layout in ["Layout2", "Layout1"] {
        let name = format!("{stem}-{layout}.pdf");
        assert!(folder.join(&name).is_file(), "per-sheet file {name}");
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_drawing_that_is_not_open_is_read_for_the_run_and_closed_again() {
    let mut app = two_layout_app();
    let tabs_before = app.tabs.len();
    let active_before = app.active_tab;
    let folder = scratch("headless");
    let sheets = [PublishSheetRef {
        path: Some(fixture_path()),
        layout: "Layout1".into(),
    }];
    let plan = app
        .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, true, 1, "other"))
        .expect("the other drawing's layout builds");
    assert_eq!(app.tabs.len(), tabs_before, "the temporary tab is closed again");
    assert_eq!(app.active_tab, active_before, "the open drawing stays active");
    assert_eq!(plan.sheets.len(), 1);
    write_publish(plan).unwrap();
    assert_eq!(
        pdf_page_sizes_mm(&std::fs::read(folder.join("other.pdf")).unwrap()).len(),
        1
    );
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_png_publish_writes_one_image_per_sheet_at_the_sheets_size() {
    let mut app = two_layout_app();
    let folder = scratch("png");
    let plan = app
        .publish_plan(
            &[sheet("Layout2")],
            run_in(&folder, PublishTarget::Png, true, 1, "png"),
        )
        .unwrap();
    write_publish(plan).unwrap();
    let name = format!(
        "{}-Layout2.png",
        drawing_stem(app.tabs[app.active_tab].current_path.as_deref())
    );
    let (w, h) = image::image_dimensions(folder.join(name)).expect("a PNG image");
    // A4 landscape at 300 dpi: 297 x 210 mm.
    assert!((f64::from(w) - 297.0 / 25.4 * 300.0).abs() < 2.0, "width {w}px");
    assert!((f64::from(h) - 210.0 / 25.4 * 300.0).abs() < 2.0, "height {h}px");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_png_publish_reports_the_notices_a_sheet_plot_reports() {
    let mut app = two_layout_app();
    let folder = scratch("png-notice");
    let mut plan = app
        .publish_plan(
            &[sheet("Layout2")],
            run_in(&folder, PublishTarget::Png, true, 1, "png-notice"),
        )
        .unwrap();
    plan.sheets[0]
        .page
        .content
        .notices
        .push("Hatch cut short on the test sheet.".into());
    let message = write_publish(plan).expect("the sheet writes");
    assert!(
        message.contains("Hatch cut short on the test sheet."),
        "the PNG publish names the notice: {message}"
    );
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_sheet_list_file_publishes_its_sheets_with_its_own_options() {
    let mut app = two_layout_app();
    let folder = scratch("dsd");
    let list = folder.join("set.dsd");
    let file = DsdFile {
        sheets: vec![
            DsdSheet {
                drawing: String::new(),
                layout: "Layout2".into(),
            },
            DsdSheet {
                drawing: fixture_path().to_string_lossy().into_owned(),
                layout: "Layout1".into(),
            },
        ],
        output_folder: String::new(),
        multi_sheet: true,
        copies: 1,
        plot_stamp: false,
    };
    std::fs::write(&list, dsd::write_dsd(&file)).unwrap();
    let _ = app.on_publish_dsd_file(list.clone());
    let pages = pdf_page_sizes_mm(&std::fs::read(folder.join("set.pdf")).expect("the DSD's output"));
    assert_eq!(pages.len(), 2, "both listed sheets are published");
    assert_mm(pages[0], (297.0, 210.0), "the first listed sheet is Layout2");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn the_dialog_lists_the_paper_layouts_and_keeps_its_list_order_and_file() {
    let mut app = two_layout_app();
    let _ = app.on_publish_open();
    let layouts: Vec<&str> = app.publish.sheets.iter().map(|row| row.layout.as_str()).collect();
    assert_eq!(layouts, ["Layout1", "Layout2"], "a new list starts with the paper layouts");
    assert!(app.publish.sheets.iter().all(|row| row.status == "Ready"));
    assert_eq!(app.active_modal, Some(ModalKind::Publish));

    let _ = app.on_publish_msg(PublishMsg::Select(0));
    let _ = app.on_publish_msg(PublishMsg::MoveDown);
    let layouts: Vec<&str> = app.publish.sheets.iter().map(|row| row.layout.as_str()).collect();
    assert_eq!(layouts, ["Layout2", "Layout1"], "Move down swaps the selected sheet");

    let folder = scratch("list");
    app.publish.folder = folder.to_string_lossy().into_owned();
    let saved = folder.join("set.dsd");
    let _ = app.on_publish_list_save_picked(Some(saved.clone()));
    let before = app.publish.sheets.clone();
    app.publish.sheets.clear();
    let _ = app.on_publish_list_picked(Some(saved));
    assert_eq!(app.publish.sheets, before, "a saved list loads back the same sheets");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn publishing_needs_an_output_folder() {
    let mut app = two_layout_app();
    let _ = app.on_publish_open();
    app.publish.folder.clear();
    assert!(app.publish_run_from_dialog().is_err());
}

#[test]
fn export_all_writes_every_paper_layout_into_one_pdf() {
    let mut app = two_layout_app();
    let folder = scratch("export-all");
    app.plot_dialog.background_publish = false;
    let _ = app.on_plot_export_all(Some(folder.join("everything.pdf")));
    let pages = pdf_page_sizes_mm(&std::fs::read(folder.join("everything.pdf")).expect("the PDF"));
    assert_eq!(pages.len(), 2, "Layout1 and Layout2, one page each");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_png_name_in_the_plot_export_writes_an_image_of_the_plot() {
    let mut app = two_layout_app();
    let folder = scratch("plot-png");
    app.plot_dialog.background = false;
    app.plot_dialog.background_publish = false;
    let _ = app.on_plot_export_path_some(folder.join("sheet.png"));
    let (w, h) = image::image_dimensions(folder.join("sheet.png")).expect("a PNG image");
    assert!(w > 0 && h > w / 2, "a sheet-sized raster: {w} x {h}");
    assert!(is_png_path(Path::new("x.PNG")) && !is_png_path(Path::new("x.pdf")));
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn publish_and_preview_are_registered_commands_for_the_dash_forms_too() {
    for name in ["PUBLISH", "PREVIEW", "EXPORTPDF"] {
        assert!(crate::command::is_registered_command(name), "{name} is registered");
    }
}

#[test]
fn a_sheet_that_cannot_be_plotted_is_skipped_and_named_while_the_others_publish() {
    let mut app = two_layout_app();
    let folder = scratch("skip");
    // The fixture's model space is empty, so its Model sheet has no plot area.
    let sheets = [sheet("Layout2"), sheet("Model"), sheet("Layout1")];
    let plan = app
        .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, true, 1, "skip"))
        .expect("the plottable sheets build");
    let layouts: Vec<&str> = plan.sheets.iter().map(|sheet| sheet.layout.as_str()).collect();
    assert_eq!(layouts, ["Layout2", "Layout1"], "the plottable sheets keep their order");
    assert_eq!(plan.skipped.len(), 1, "the empty Model sheet is skipped: {:?}", plan.skipped);
    assert!(plan.skipped[0].contains("Model"), "the skip names the sheet: {}", plan.skipped[0]);
    let message = write_publish(plan).expect("the plottable sheets write");
    assert!(message.contains("Skipped:") && message.contains("Model"), "{message}");
    let pages = pdf_page_sizes_mm(&std::fs::read(folder.join("skip.pdf")).expect("the PDF"));
    assert_eq!(pages.len(), 2, "the skipped sheet has no page");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_run_with_no_plottable_sheet_is_refused_with_the_reasons() {
    let mut app = two_layout_app();
    let folder = scratch("refused");
    let result = app.publish_plan(&[sheet("Model")], run_in(&folder, PublishTarget::Pdf, true, 1, "none"));
    let error = result.err().expect("nothing to publish is an error");
    assert!(error.contains("Model"), "the refusal names the sheet: {error}");
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn add_sheets_offers_the_layouts_and_model_and_adds_only_the_checked_ones() {
    let mut app = two_layout_app();
    let _ = app.on_publish_msg(PublishMsg::OpenAddSheets);
    let items = app.publish.add_sheets.clone().expect("the picker is open");
    let names: Vec<&str> = items.iter().map(|(row, _)| row.layout.as_str()).collect();
    assert_eq!(names, ["Model", "Layout1", "Layout2"], "the drawing's layouts and Model");
    assert!(items.iter().all(|(_, checked)| !*checked), "nothing is checked yet");
    assert!(app.publish.sheets.is_empty(), "opening the picker adds nothing");

    let _ = app.on_publish_msg(PublishMsg::AddSheetToggle(2, true));
    let _ = app.on_publish_msg(PublishMsg::AddSheetToggle(0, true));
    let _ = app.on_publish_msg(PublishMsg::AddSheetToggle(0, false));
    let _ = app.on_publish_msg(PublishMsg::AddSheetsCommit);
    assert!(app.publish.add_sheets.is_none(), "committing closes the picker");
    let layouts: Vec<&str> = app.publish.sheets.iter().map(|row| row.layout.as_str()).collect();
    assert_eq!(layouts, ["Layout2"], "only the checked layout is added");
}

#[test]
fn cancelling_the_add_sheets_picker_adds_nothing() {
    let mut app = two_layout_app();
    let _ = app.on_publish_msg(PublishMsg::OpenAddSheets);
    let _ = app.on_publish_msg(PublishMsg::AddSheetToggle(1, true));
    let _ = app.on_publish_msg(PublishMsg::AddSheetsCancel);
    assert!(app.publish.add_sheets.is_none(), "cancelling closes the picker");
    assert!(app.publish.sheets.is_empty(), "nothing is added");
}

#[test]
fn opening_publish_again_does_not_keep_a_stale_add_sheets_picker() {
    let mut app = two_layout_app();
    let _ = app.on_publish_msg(PublishMsg::OpenAddSheets);
    let _ = app.on_publish_open();
    assert!(app.publish.add_sheets.is_none());
}

/// The sorted wire names of the Model sheet PUBLISH plots, after a Model line
/// is drawn and the drawing is switched to Layout1 and back the way PUBLISH
/// does. With `read_layout_picks_first` the layout's pick set is read before
/// the publish, which fills the wire cache for that layout.
fn model_sheet_wire_names(read_layout_picks_first: bool) -> Vec<String> {
    let mut app = two_layout_app();
    let i = app.active_tab;
    app.tabs[i].scene.set_current_layout("Model".into());
    app.tabs[i].scene.add_entity(codec::EntityType::Line(
        codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(100.0, 50.0, 0.0),
        ),
    ));
    app.tabs[i].scene.set_current_layout("Layout1".into());
    if read_layout_picks_first {
        let _ = app.tabs[i].scene.entity_wires();
    }
    app.plot_dialog.area = "Extents".into();
    let folder = scratch("model-sheet");
    let plan = app
        .publish_plan(
            &[sheet("Model")],
            run_in(&folder, PublishTarget::Pdf, false, 1, "model-sheet"),
        )
        .expect("the Model sheet builds");
    let mut names: Vec<String> = plan.sheets[0]
        .page
        .content
        .wires
        .iter()
        .map(|wire| wire.wire().name.clone())
        .collect();
    names.sort();
    let _ = std::fs::remove_dir_all(folder);
    names
}

/// PUBLISH switches the layouts it plots, Model among them. The switch must
/// reset the wire cache the paper layout filled: a Model sheet published after
/// a layout's pick set was read must plot the same Model wires as one published
/// without that read.
#[test]
fn a_model_sheet_published_from_a_layout_plots_the_model_wires() {
    let fresh = model_sheet_wire_names(false);
    assert!(!fresh.is_empty(), "the Model sheet plots the Model line");
    assert_eq!(
        model_sheet_wire_names(true),
        fresh,
        "the Model sheet plotted the layout's wires after the layout's picks were read"
    );
}

/// PUBLISH gives a Model sheet its own page setup, as Print All does, whatever
/// sheet comes before it: the Model tab's A3 landscape 1:100 Window, not the
/// A4 sheet the dialog held from the layout before.
#[test]
fn a_model_sheet_publishes_with_its_own_page_setup_in_either_order() {
    let mut app = two_layout_app();
    let i = app.active_tab;
    let reply = app.control_request(json!({
        "op": "page_setup_set",
        "request_id": "p1-005-model",
        "document_id": app.tabs[i].id,
        "layout": "Model",
        "paper": "ISO_A3_(420.00_x_297.00_MM)",
        "orientation": "landscape",
        "scale": "1:100",
        "center": false,
        "window": [0.0, 0.0, 1000.0, 500.0],
    }));
    assert_eq!(reply.0["ok"], true, "the Model page setup: {}", reply.0);
    app.tabs[i].scene.set_current_layout("Model".into());
    app.tabs[i].scene.add_entity(codec::EntityType::Line(
        codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(100.0, 50.0, 0.0),
        ),
    ));
    app.tabs[i].scene.set_current_layout("Layout1".into());
    // The Model sheet published alone is the reference: its page setup, and so its
    // sheet and scale, must not depend on the sheets published before it.
    let model_page = |app: &mut OpenCADStudio, order: &[&str]| {
        let sheets: Vec<PublishSheetRef> = order.iter().map(|layout| sheet(layout)).collect();
        let folder = scratch("model-order");
        let plan = app
            .publish_plan(&sheets, run_in(&folder, PublishTarget::Pdf, true, 1, "model-order"))
            .expect("the sheets build");
        let _ = std::fs::remove_dir_all(folder);
        let model = plan
            .sheets
            .into_iter()
            .find(|built| built.layout == "Model")
            .unwrap_or_else(|| panic!("the Model sheet is not dropped, order {order:?}"));
        model.page
    };
    let alone = model_page(&mut app, &["Model"]);
    assert_mm(
        (alone.paper_w, alone.paper_h),
        (420.0, 297.0),
        "the Model tab's own A3 sheet",
    );
    assert!(!alone.content.wires.is_empty(), "the Model line is plotted");
    // Layout2 holds 1:1 on A4; the Model sheet must not inherit that dialog.
    assert!((f64::from(alone.scale) - 1.0).abs() > 1e-6, "the Model scale is its own");
    for order in [["Layout2", "Model"], ["Model", "Layout2"]] {
        let page = model_page(&mut app, &order);
        assert_mm(
            (page.paper_w, page.paper_h),
            (420.0, 297.0),
            "the Model sheet in a run keeps its own A3 sheet",
        );
        assert!(
            (f64::from(page.scale) - f64::from(alone.scale)).abs() < 1e-9,
            "the Model scale is {} in order {order:?}, {} alone",
            page.scale,
            alone.scale
        );
    }
}

/// A sheet that is left out is named with a plain separator and its reason.
#[test]
fn a_skipped_sheet_is_named_with_a_plain_separator() {
    let mut app = two_layout_app();
    let folder = scratch("label");
    let Err(error) = app.publish_plan(
        &[sheet("Model")],
        run_in(&folder, PublishTarget::Pdf, false, 1, "label"),
    ) else {
        panic!("the empty Model sheet is skipped");
    };
    assert!(error.contains("· Model") && !error.contains('Â'), "{error}");
    let _ = std::fs::remove_dir_all(folder);
}
