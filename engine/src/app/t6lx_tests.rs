//! T6-LX: layout and PDF defects found in a native GUI session. Driven through
//! the real command driver and the export owner (`Message::PlotExportPath`),
//! the same path the native save dialog hands its file to.
use super::{Message, OpenCADStudio};
use crate::command::StepInput;

fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

/// Starts a command by name and types `tokens` into it.
fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

/// The R12 DXF with no layout data the repro opens (INSUNITS mm, layer 0 only).
fn r12_document() -> codec::CadDocument {
    crate::io::load_bytes(
        "t6lx-r12-no-layouts.dxf",
        include_bytes!("../../tests/fixtures/t6lx-r12-no-layouts.dxf").to_vec(),
    )
    .expect("the R12 fixture reads")
}

/// An open drawing that is the R12 file with no layout data.
fn r12_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document = r12_document();
    app
}

/// The T6-LX repro drawing: a 4000 x 3000 rectangle and a radius-1000 circle
/// in the middle of it, one polygonal viewport on Layout1 shown at 1:40.
fn repro_in_viewport() -> OpenCADStudio {
    let mut app = r12_app();
    run(&mut app, "ERASE", &["ALL", ""]);
    run(&mut app, "RECTANG", &["0,0", "4000,3000"]);
    run(&mut app, "CIRCLE", &["2000,1500", "1000"]);
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    run(&mut app, "ZOOM", &["E"]);
    run(
        &mut app,
        "MVIEW",
        &["P", "20,20", "200,20", "200,150", "110,190", "20,150", "C"],
    );
    run(&mut app, "MSPACE", &[]);
    run(&mut app, "ZOOM", &["1/40XP"]);
    app
}

fn repro_app() -> OpenCADStudio {
    let mut app = repro_in_viewport();
    run(&mut app, "PSPACE", &[]);
    app
}

/// Exports the current layout through the EXPORTPDF owner and returns the PDF's
/// text: the raw bytes plus every decoded zlib stream.
fn exportpdf_text(app: &mut OpenCADStudio, name: &str) -> String {
    let path = std::env::temp_dir().join(format!("t6lx-{name}-{}.pdf", std::process::id()));
    let _ = std::fs::remove_file(&path);
    app.plot_dialog.background = false;
    let task = app.update(Message::PlotExportPath(Some(path.clone())));
    app.drive_headless_task(task).unwrap();
    let bytes = std::fs::read(&path).expect("EXPORTPDF wrote the PDF");
    let _ = std::fs::remove_file(&path);
    assert!(bytes.starts_with(b"%PDF"), "not a PDF");
    crate::io::pdf_export::pdf_stream_text(&bytes)
}

/// The stroked paths of a content stream, each as its points in stream units
/// (PDF points), after the stream's own `cm` matrix.
fn stroked_paths(stream: &str) -> Vec<Vec<[f64; 2]>> {
    let mut paths = Vec::new();
    let mut current: Vec<[f64; 2]> = Vec::new();
    let mut matrix = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut stack: Vec<[f64; 6]> = Vec::new();
    let mut operands: Vec<f64> = Vec::new();
    for token in stream.split_whitespace() {
        if let Ok(value) = token.parse::<f64>() {
            operands.push(value);
            continue;
        }
        match token {
            "q" => stack.push(matrix),
            "Q" => matrix = stack.pop().unwrap_or([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]),
            "cm" if operands.len() >= 6 => {
                let n = &operands[operands.len() - 6..];
                let m = [n[0], n[1], n[2], n[3], n[4], n[5]];
                matrix = [
                    m[0] * matrix[0] + m[1] * matrix[2],
                    m[0] * matrix[1] + m[1] * matrix[3],
                    m[2] * matrix[0] + m[3] * matrix[2],
                    m[2] * matrix[1] + m[3] * matrix[3],
                    m[4] * matrix[0] + m[5] * matrix[2] + matrix[4],
                    m[4] * matrix[1] + m[5] * matrix[3] + matrix[5],
                ];
            }
            "m" | "l" if operands.len() >= 2 => {
                let (x, y) = (operands[operands.len() - 2], operands[operands.len() - 1]);
                current.push([
                    matrix[0] * x + matrix[2] * y + matrix[4],
                    matrix[1] * x + matrix[3] * y + matrix[5],
                ]);
            }
            "S" | "s" => {
                if current.len() >= 2 {
                    paths.push(std::mem::take(&mut current));
                } else {
                    current.clear();
                }
            }
            // A path that is filled or ended without stroking is not a line.
            "n" | "f" | "f*" | "B" | "b" => current.clear(),
            _ => {}
        }
        operands.clear();
    }
    paths
}

/// Width and height of a point set's bounding box, in mm.
fn bbox_mm(points: &[[f64; 2]]) -> (f64, f64, [f64; 2]) {
    const MM_TO_PT: f64 = 2.834645;
    let (mut x0, mut y0, mut x1, mut y1) = (f64::MAX, f64::MAX, f64::MIN, f64::MIN);
    for p in points {
        x0 = x0.min(p[0]);
        y0 = y0.min(p[1]);
        x1 = x1.max(p[0]);
        y1 = y1.max(p[1]);
    }
    (
        (x1 - x0) / MM_TO_PT,
        (y1 - y0) / MM_TO_PT,
        [(x0 + x1) / 2.0 / MM_TO_PT, (y0 + y1) / 2.0 / MM_TO_PT],
    )
}

#[test]
fn exportpdf_of_the_repro_writes_the_drawing_at_one_to_forty() {
    let mut app = repro_app();
    let text = exportpdf_text(&mut app, "repro");
    let paths = stroked_paths(&text);
    assert!(
        !paths.is_empty(),
        "EXPORTPDF wrote no stroked vectors: the page is blank"
    );
    assert!(text.contains("0 0 0 RG"), "ByLayer white plots black");
    assert!(!text.contains("1 1 1 RG"), "no white ink on the sheet");
    let boxes: Vec<(f64, f64, [f64; 2])> = paths.iter().map(|p| bbox_mm(p)).collect();
    // The rectangle is 4000 x 3000 units at 1:40: its horizontal edges are 100 mm
    // long, its vertical edges 75 mm, and they meet at the rectangle's centre.
    let horizontal: Vec<[f64; 2]> = boxes
        .iter()
        .filter(|(w, h, _)| (w - 100.0).abs() < 0.01 && *h < 0.01)
        .map(|(_, _, c)| *c)
        .collect();
    let vertical: Vec<[f64; 2]> = boxes
        .iter()
        .filter(|(w, h, _)| *w < 0.01 && (h - 75.0).abs() < 0.01)
        .map(|(_, _, c)| *c)
        .collect();
    assert_eq!(
        horizontal.len(),
        2,
        "the two 100 mm edges; boxes: {boxes:?}"
    );
    assert_eq!(vertical.len(), 2, "the two 75 mm edges; boxes: {boxes:?}");
    let rect_centre = [
        vertical.iter().map(|c| c[0]).sum::<f64>() / 2.0,
        horizontal.iter().map(|c| c[1]).sum::<f64>() / 2.0,
    ];
    // The circle of radius 1000 is 50 mm across, centred on the rectangle.
    let circle = boxes
        .iter()
        .find(|(w, h, _)| (w - 50.0).abs() < 0.05 && (h - 50.0).abs() < 0.05)
        .unwrap_or_else(|| panic!("no 50 mm circle in the export; boxes: {boxes:?}"));
    assert!(
        (rect_centre[0] - circle.2[0]).abs() < 0.01 && (rect_centre[1] - circle.2[1]).abs() < 0.01,
        "circle centre {:?} is not the rectangle centre {rect_centre:?}",
        circle.2
    );
}

fn current_layout(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab].scene.current_layout.clone()
}

/// First activation of a layout the drawing never set up (Layout1 of a file with
/// no layout data, such as an R12 DXF): AutoCAD gives it the default page setup,
/// shows the whole sheet, and creates the default viewport (LAYOUTCREATEVIEWPORT).
#[test]
fn first_activation_of_a_layout_without_layout_data_sets_it_up_as_autocad_does() {
    let mut app = r12_app();
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    let scene = &app.tabs[app.active_tab].scene;
    assert_eq!(scene.current_layout, "Layout1");
    assert_eq!(
        scene.layout_paper_limits("Layout1"),
        Some(((0.0, 0.0), (297.0, 210.0))),
        "the default A4 sheet"
    );
    let viewports = super::t6l2_layout_tests::layout_viewports(scene, "Layout1");
    assert_eq!(
        viewports.len(),
        2,
        "the sheet viewport and the default viewport"
    );
    let sheet = viewports[0];
    assert_eq!((sheet.id, sheet.width, sheet.height), (1, 297.0, 210.0));
    // The sheet is framed whole: centred on the sheet, not the corner at the origin.
    assert_eq!((sheet.view_target.x, sheet.view_target.y), (148.5, 105.0));
    assert!(
        (sheet.view_height - 231.0).abs() < 1e-9,
        "the whole sheet with a 10% margin, got view height {}",
        sheet.view_height
    );
    let default = viewports[1];
    assert_eq!(default.id, 2);
    assert!(
        (default.width - 237.6).abs() < 1e-9 && (default.height - 168.0).abs() < 1e-9,
        "80% of the printable sheet, got {} x {}",
        default.width,
        default.height
    );
}

#[test]
fn first_activation_creates_no_viewport_when_laycreateviewport_is_off() {
    let mut app = r12_app();
    app.layout_create_viewport = false;
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    let viewports =
        super::t6l2_layout_tests::layout_viewports(&app.tabs[app.active_tab].scene, "Layout1");
    assert_eq!(viewports.len(), 1, "only the sheet viewport");
}

#[test]
fn a_layout_is_set_up_once_and_not_again_on_the_next_activation() {
    let mut app = r12_app();
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    run(&mut app, "MODEL", &[]);
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    let viewports =
        super::t6l2_layout_tests::layout_viewports(&app.tabs[app.active_tab].scene, "Layout1");
    assert_eq!(viewports.len(), 2, "no second default viewport");
}

/// MODEL switches to the Model tab, as clicking the Model tab does.
#[test]
fn the_model_command_switches_from_a_layout_to_the_model_tab() {
    let mut app = r12_app();
    run(&mut app, "LAYOUT", &["S", "Layout1"]);
    assert_eq!(current_layout(&app), "Layout1");
    run(&mut app, "MODEL", &[]);
    assert_eq!(current_layout(&app), "Model");
    let history = super::t6l2_layout_tests::history(&app);
    assert!(!history.contains("Unknown command"), "{history}");
}

/// The viewport border after PSPACE is a plain line in its layer's colour and
/// linetype, the way a paper-space line on the same layer draws.
#[test]
fn a_viewport_border_after_pspace_is_a_plain_line_in_its_layer_style() {
    let mut app = repro_in_viewport();
    let i = app.active_tab;
    assert!(
        app.tabs[i].scene.active_viewport.is_some(),
        "MSPACE entered the viewport"
    );
    // The screen draws the paper sheet while the viewport is active, before PSPACE.
    let _ = app.tabs[i].scene.entity_wires();
    run(&mut app, "PSPACE", &[]);
    run(&mut app, "LINE", &["0,0", "100,0", ""]);
    let scene = &app.tabs[app.active_tab].scene;
    assert!(scene.active_viewport.is_none(), "PSPACE left the viewport");
    let border_handle = scene.first_user_viewport().expect("the polygonal viewport");
    let wires = scene.entity_wires();
    let wire_of = |handle: codec::Handle| {
        wires
            .ordinary()
            .iter()
            .find(|w| w.name == handle.value().to_string())
            .cloned()
            .unwrap_or_else(|| panic!("a wire for {handle:?}"))
    };
    let border = wire_of(border_handle);
    let line = wires
        .ordinary()
        .iter()
        .find(|w| w.points.len() == 2 && w.name != border_handle.value().to_string())
        .cloned()
        .expect("the paper-space LINE");
    assert_eq!(
        border.color, line.color,
        "the border takes its layer's colour, as the LINE does"
    );
    assert_eq!(
        border.pattern_length, 0.0,
        "a viewport border is a solid line after PSPACE"
    );
}

/// The rectangle and circle of a Model tab export, checked by proportion (the
/// plot scale is the sheet's own): the rectangle keeps its 4 : 3 shape and the
/// circle its size against the 4000-unit width. Returns the rectangle's width.
fn assert_model_drawing(text: &str) -> f64 {
    let boxes: Vec<(f64, f64, [f64; 2])> = stroked_paths(text).iter().map(|p| bbox_mm(p)).collect();
    let horizontal: Vec<f64> = boxes
        .iter()
        .filter(|(w, h, _)| *w > 1.0 && *h < 0.01)
        .map(|b| b.0)
        .collect();
    let vertical: Vec<f64> = boxes
        .iter()
        .filter(|(w, h, _)| *w < 0.01 && *h > 1.0)
        .map(|b| b.1)
        .collect();
    assert_eq!(
        horizontal.len(),
        2,
        "the two horizontal edges; boxes: {boxes:?}"
    );
    assert_eq!(
        vertical.len(),
        2,
        "the two vertical edges; boxes: {boxes:?}"
    );
    let width = horizontal[0];
    assert!(
        (vertical[0] / width - 0.75).abs() < 1e-3,
        "the rectangle is 4000 x 3000: {width} x {} mm",
        vertical[0]
    );
    let circle = boxes
        .iter()
        .find(|(w, h, _)| *w > 1.0 && (w - h).abs() < 1e-3)
        .unwrap_or_else(|| panic!("the circle; boxes: {boxes:?}"));
    assert!(
        (circle.0 / width - 0.5).abs() < 1e-3,
        "the circle is 2000 units across against 4000: {} mm",
        circle.0
    );
    width
}

/// EXPORTPDF on the Model tab plots the drawing's extents, as PLOT does, and
/// the layer-0 (ByLayer white) ink plots black.
#[test]
fn exportpdf_of_the_model_tab_writes_the_drawing_and_plots_white_as_black() {
    let mut app = r12_app();
    run(&mut app, "ERASE", &["ALL", ""]);
    run(&mut app, "RECTANG", &["0,0", "4000,3000"]);
    run(&mut app, "CIRCLE", &["2000,1500", "1000"]);
    let text = exportpdf_text(&mut app, "model");
    assert_model_drawing(&text);
    assert!(text.contains("0 0 0 RG"), "ByLayer white plots black");
    assert!(!text.contains("1 1 1 RG"), "no white ink on the sheet");
}

/// The layout export and then the Model tab export in one session: the Model
/// export still draws the drawing, not the layout's sheet state left in the dialog.
#[test]
fn exportpdf_of_the_model_tab_after_a_layout_export_still_writes_the_drawing() {
    let mut app = repro_app();
    let layout_text = exportpdf_text(&mut app, "layout-first");
    assert!(
        !stroked_paths(&layout_text).is_empty(),
        "the layout export draws"
    );
    run(&mut app, "MODEL", &[]);
    // The drawing is 4000 x 3000 mm: at 1:1 on A4 its circle lies wholly off the
    // printable sheet and is not plotted (P1-016), so fit the drawing to the sheet.
    app.plot_dialog.fit_to_paper = true;
    let text = exportpdf_text(&mut app, "model-after-layout");
    assert_model_drawing(&text);
}
