//! A layout plots at the dialog's scale on the dialog's sheet, the way the
//! layout is drawn: no silent fit, the origin at the printable corner plus the
//! plot offset, or the layout centred on the sheet.

use super::OpenCADStudio;

fn layout_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.document = crate::io::load_bytes(
        "embedded-image-print.dxf",
        include_bytes!("../../tests/fixtures/embedded-image-print.dxf").to_vec(),
    )
    .expect("fixture DXF with a Layout1");
    app.tabs[i].scene.set_current_layout("Layout1".into());
    // A 420 x 297 mm sheet, which is not the fixture layout's own page.
    app.plot_dialog.area = "Layout".into();
    app.plot_dialog.paper_space = true;
    app.plot_dialog.paper = "ISO A3".into();
    app.plot_dialog.paper_width_mm = 420.0;
    app.plot_dialog.paper_height_mm = 297.0;
    app.plot_dialog.scale = "1:1".into();
    app.plot_dialog.fit_to_paper = false;
    app.plot_dialog.center = false;
    app.plot_dialog.offset_x = "0".into();
    app.plot_dialog.offset_y = "0".into();
    app
}

fn mm_per_unit(app: &OpenCADStudio) -> f64 {
    1.0 / app.tabs[app.active_tab].scene.paper_space_unit_factor()
}

fn sheet_area(page: &crate::io::pdf_export::PdfPageInput) -> f64 {
    page.paper_w * page.paper_h
}

#[test]
fn layout_plots_one_to_one_on_a_different_sheet_without_fitting() {
    let app = layout_app();
    let page = app.layout_plot_page_for("Layout");
    assert!(
        (sheet_area(&page) - 420.0 * 297.0).abs() < 1e-6,
        "the page is the dialog's sheet, got {} x {} mm",
        page.paper_w,
        page.paper_h
    );
    // 1:1 keeps the layout's own unit in paper mm; nothing is fitted to the sheet.
    assert!(
        (f64::from(page.scale) - mm_per_unit(&app)).abs() < 1e-6,
        "1:1 must not be fitted: scale {} vs {} mm per unit",
        page.scale,
        mm_per_unit(&app)
    );
}

#[test]
fn layout_scale_is_the_dialog_ratio() {
    let mut app = layout_app();
    app.plot_dialog.scale = "1:2".into();
    let page = app.layout_plot_page_for("Layout");
    assert!(
        (f64::from(page.scale) - 0.5 * mm_per_unit(&app)).abs() < 1e-6,
        "a 1:2 layout plot halves the paper size, got {}",
        page.scale
    );
}

#[test]
fn layout_offset_moves_the_origin_from_the_printable_corner() {
    let mut app = layout_app();
    app.plot_dialog.offset_x = "10".into();
    app.plot_dialog.offset_y = "5".into();
    let page = app.layout_plot_page_for("Layout");
    let (margin_left, margin_bottom, ..) = app.dialog_printable_margins_mm();
    let scale = f64::from(page.scale);
    // The page places layout unit u at scale * (u + offset); the origin lands
    // at the printable corner plus the typed offset.
    assert!(
        (page.offset_x * scale - (margin_left + 10.0)).abs() < 1e-6,
        "x origin {} should be the printable corner {margin_left} + 10",
        page.offset_x * scale
    );
    assert!(
        (page.offset_y * scale - (margin_bottom + 5.0)).abs() < 1e-6,
        "y origin {} should be the printable corner {margin_bottom} + 5",
        page.offset_y * scale
    );
}

#[test]
fn centred_layout_sits_in_the_middle_of_the_sheet() {
    let mut app = layout_app();
    app.plot_dialog.center = true;
    let page = app.layout_plot_page_for("Layout");
    let ((x0, y0), (x1, y1)) = app.tabs[app.active_tab]
        .scene
        .paper_limits()
        .expect("layout limits");
    let scale = f64::from(page.scale);
    let centre_x = scale * ((x0 + x1) * 0.5 + page.offset_x);
    let centre_y = scale * ((y0 + y1) * 0.5 + page.offset_y);
    assert!(
        (centre_x - page.paper_w / 2.0).abs() < 1e-3,
        "layout centre x {centre_x} should be at the sheet centre {}",
        page.paper_w / 2.0
    );
    assert!(
        (centre_y - page.paper_h / 2.0).abs() < 1e-3,
        "layout centre y {centre_y} should be at the sheet centre {}",
        page.paper_h / 2.0
    );
}

/// Clip paths and stroked segments of a PDF's content, in device points, after
/// each path's own `cm` matrix. A clip is a path closed by `W` and painted by `n`.
#[derive(Default)]
struct DrawnPaths {
    clips: Vec<Vec<[f64; 2]>>,
    strokes: Vec<Vec<[f64; 2]>>,
}

fn drawn_paths(stream: &str) -> DrawnPaths {
    const IDENTITY: [f64; 6] = [1.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let mut out = DrawnPaths::default();
    let mut matrix = IDENTITY;
    let mut stack: Vec<[f64; 6]> = Vec::new();
    let mut operands: Vec<f64> = Vec::new();
    let mut path: Vec<[f64; 2]> = Vec::new();
    let mut clip_pending = false;
    let device =
        |m: &[f64; 6], x: f64, y: f64| [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]];
    for token in stream.split_whitespace() {
        if let Ok(value) = token.parse::<f64>() {
            operands.push(value);
            continue;
        }
        let n = operands.len();
        match token {
            "q" => stack.push(matrix),
            "Q" => matrix = stack.pop().unwrap_or(IDENTITY),
            "cm" if n >= 6 => {
                let m = &operands[n - 6..];
                let old = matrix;
                matrix = [
                    m[0] * old[0] + m[1] * old[2],
                    m[0] * old[1] + m[1] * old[3],
                    m[2] * old[0] + m[3] * old[2],
                    m[2] * old[1] + m[3] * old[3],
                    m[4] * old[0] + m[5] * old[2] + old[4],
                    m[4] * old[1] + m[5] * old[3] + old[5],
                ];
            }
            "m" | "l" if n >= 2 => path.push(device(&matrix, operands[n - 2], operands[n - 1])),
            "re" if n >= 4 => {
                let (x, y, w, h) = (
                    operands[n - 4],
                    operands[n - 3],
                    operands[n - 2],
                    operands[n - 1],
                );
                path.extend([
                    device(&matrix, x, y),
                    device(&matrix, x + w, y),
                    device(&matrix, x + w, y + h),
                    device(&matrix, x, y + h),
                ]);
            }
            "W" | "W*" => clip_pending = true,
            "S" | "s" if !clip_pending => {
                if path.len() >= 2 {
                    out.strokes.push(std::mem::take(&mut path));
                }
                path.clear();
            }
            "n" if clip_pending => {
                out.clips.push(std::mem::take(&mut path));
                clip_pending = false;
            }
            "S" | "s" | "f" | "F" | "f*" | "B" | "B*" | "b" | "b*" | "n" => {
                path.clear();
                clip_pending = false;
            }
            _ => {}
        }
        operands.clear();
    }
    out
}

/// Plots the layout's page with a segment along each edge of its printable
/// rectangle, then returns the first clip and the stroked segments in device
/// points, plus the printable rectangle on the sheet in page mm
/// `[x0, y0, x1, y1]`. The printable rectangle is a property of the sheet: the
/// content turns on it, the rectangle does not.
fn plot_with_printable_edges(
    app: &OpenCADStudio,
    mut page: crate::io::pdf_export::PdfPageInput,
) -> (Vec<[f64; 2]>, Vec<Vec<[f64; 2]>>, [f64; 4]) {
    use crate::io::pdf_export::{
        page_matrix, page_to_content, pdf_stream_text, plot_pdf_bytes, PlotWire, PlotWireItem,
    };
    use crate::scene::model::wire_model::WireModel;
    let (margin_left, margin_bottom, margin_right, margin_top) = app.dialog_printable_margins_mm();
    let rect = [
        margin_left,
        margin_bottom,
        page.paper_w - margin_right,
        page.paper_h - margin_top,
    ];
    let matrix = page_matrix(
        page.rotation_deg,
        page.paper_w,
        page.paper_h,
        f64::from(page.scale),
    );
    // Device mm back to layout units: undo the turn, the scale and the offset.
    let to_layout = |x: f64, y: f64| {
        let (cx, cy) = page_to_content(&matrix, (x, y)).expect("the page matrix is invertible");
        [cx - page.offset_x, cy - page.offset_y]
    };
    let corners = [
        [rect[0], rect[1]],
        [rect[2], rect[1]],
        [rect[2], rect[3]],
        [rect[0], rect[3]],
    ];
    let edges: Vec<PlotWire> = (0..4)
        .map(|i| {
            let (a, b) = (
                to_layout(corners[i][0], corners[i][1]),
                to_layout(corners[(i + 1) % 4][0], corners[(i + 1) % 4][1]),
            );
            PlotWire {
                wire: WireModel::solid_f64(
                    format!("printable-edge-{i}"),
                    vec![[a[0], a[1], 0.0], [b[0], b[1], 0.0]],
                    [0.0, 0.0, 0.0, 1.0],
                    false,
                ),
                draw_depth: 0.0,
            }
        })
        .collect();
    std::sync::Arc::make_mut(&mut page.content.wires)
        .extend(edges.into_iter().map(PlotWireItem::from));
    let (bytes, _) = plot_pdf_bytes(&[page], None).expect("layout PDF");
    let drawn = drawn_paths(&pdf_stream_text(&bytes));
    let first_clip = drawn.clips.first().cloned().unwrap_or_default();
    (first_clip, drawn.strokes, rect)
}

/// Asserts that the first clip of a layout PDF is the printable rectangle in
/// device points, and that a segment lies on each of its four edges.
fn assert_printable_clip_and_edges(app: &OpenCADStudio, label: &str) {
    assert_page_clip_and_edges(app, app.layout_plot_page_for("Layout"), label);
}

/// [`assert_printable_clip_and_edges`] for any page the dialog plots.
fn assert_page_clip_and_edges(
    app: &OpenCADStudio,
    page: crate::io::pdf_export::PdfPageInput,
    label: &str,
) {
    const MM_TO_PT: f64 = 2.834645;
    let (clip, strokes, rect) = plot_with_printable_edges(app, page);
    assert!(!clip.is_empty(), "{label}: the layout PDF has no page clip");
    let (x0, y0, x1, y1) = clip.iter().fold(
        (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
        |(a, b, c, d), p| (a.min(p[0]), b.min(p[1]), c.max(p[0]), d.max(p[1])),
    );
    let want = [
        rect[0] * MM_TO_PT,
        rect[1] * MM_TO_PT,
        rect[2] * MM_TO_PT,
        rect[3] * MM_TO_PT,
    ];
    let tol = 0.01;
    assert!(
        (x0 - want[0]).abs() < tol
            && (y0 - want[1]).abs() < tol
            && (x1 - want[2]).abs() < tol
            && (y1 - want[3]).abs() < tol,
        "{label}: clip [{x0:.3}, {y0:.3}]-[{x1:.3}, {y1:.3}] pt is not the printable rectangle {want:?} pt"
    );
    let corners = [
        [want[0], want[1]],
        [want[2], want[1]],
        [want[2], want[3]],
        [want[0], want[3]],
    ];
    for i in 0..4 {
        let (a, b) = (corners[i], corners[(i + 1) % 4]);
        let found = strokes.iter().any(|s| {
            let (p, q) = (s[0], s[s.len() - 1]);
            let same =
                |u: [f64; 2], v: [f64; 2]| (u[0] - v[0]).abs() < tol && (u[1] - v[1]).abs() < tol;
            (same(p, a) && same(q, b)) || (same(p, b) && same(q, a))
        });
        assert!(
            found,
            "{label}: printable edge {i} {a:?}-{b:?} is missing from the content"
        );
    }
}

/// The layout app plotting to the PDF driver, whose ISO margins are non-zero
/// and asymmetric, so the clip has a printable rectangle smaller than the sheet.
fn pdf_layout_app() -> OpenCADStudio {
    let mut app = layout_app();
    app.plot_dialog.to_file = true;
    let (left, bottom, right, top) = app.dialog_printable_margins_mm();
    assert!(
        left > 0.0 && bottom > 0.0 && right > 0.0 && top > 0.0 && left != right,
        "the PDF driver's sheet needs real, asymmetric margins, got {left} {bottom} {right} {top}"
    );
    app
}

#[test]
fn layout_pdf_clips_to_the_printable_rectangle() {
    let app = pdf_layout_app();
    assert_printable_clip_and_edges(&app, "zero offset");
}

#[test]
fn layout_pdf_clip_stays_on_the_printable_rectangle_with_a_plot_offset() {
    let mut app = pdf_layout_app();
    app.plot_dialog.offset_x = "10".into();
    app.plot_dialog.offset_y = "5".into();
    assert_printable_clip_and_edges(&app, "plot offset 10, 5");
}

#[test]
fn upside_down_layout_pdf_clips_to_the_printable_rectangle() {
    let mut app = pdf_layout_app();
    app.plot_dialog.upside_down = true;
    app.plot_dialog.offset_x = "10".into();
    assert_printable_clip_and_edges(&app, "upside down with a plot offset");
}

#[test]
fn a_landscape_layout_plotted_portrait_turns_its_content_onto_the_sheet() {
    use crate::io::pdf_export::{
        pdf_stream_text, plot_pdf_bytes, PlotContent, PlotWire, PlotWireItem,
    };
    use crate::scene::model::wire_model::WireModel;
    const MM_TO_PT: f64 = 2.834645;
    let mut app = pdf_layout_app();
    app.plot_dialog.paper = "ISO A4".into();
    app.plot_dialog.paper_width_mm = 210.0;
    app.plot_dialog.paper_height_mm = 297.0;
    app.plot_dialog.orientation = "Portrait".into();
    // Fitted and centred: the frame must fit the printable rectangle once turned.
    app.plot_dialog.fit_to_paper = true;
    app.plot_dialog.center = true;
    let ((x0, y0), (x1, y1)) = app.tabs[app.active_tab]
        .scene
        .paper_limits()
        .expect("the fixture layout has a paper frame");
    let mm = mm_per_unit(&app);
    assert!(
        (x1 - x0) * mm > (y1 - y0) * mm,
        "the fixture layout frame must be landscape for this test"
    );
    let mut page = app.layout_plot_page_for("Layout");
    assert!(
        (page.paper_w - 210.0).abs() < 1e-6 && (page.paper_h - 297.0).abs() < 1e-6,
        "the page is the portrait A4 sheet, got {} x {} mm",
        page.paper_w,
        page.paper_h
    );
    // The frame turns a quarter onto the portrait sheet. Unturned, the fitted
    // frame would be drawn landscape on the portrait sheet and not turned.
    assert!(
        page.rotation_deg == 90 || page.rotation_deg == 270,
        "a landscape frame on a portrait sheet turns a quarter, got {}",
        page.rotation_deg
    );
    // The frame alone on the page: each edge must land inside the sheet.
    let corners = [[x0, y0], [x1, y0], [x1, y1], [x0, y1]];
    let edges: Vec<PlotWire> = (0..4)
        .map(|i| PlotWire {
            wire: WireModel::solid_f64(
                format!("frame-edge-{i}"),
                vec![
                    [corners[i][0], corners[i][1], 0.0],
                    [corners[(i + 1) % 4][0], corners[(i + 1) % 4][1], 0.0],
                ],
                [0.0, 0.0, 0.0, 1.0],
                false,
            ),
            draw_depth: 0.0,
        })
        .collect();
    page.content = PlotContent {
        wires: std::sync::Arc::new(edges.into_iter().map(PlotWireItem::from).collect()),
        ..Default::default()
    };
    let (bytes, _) = plot_pdf_bytes(&[page], None).expect("layout PDF");
    let drawn = drawn_paths(&pdf_stream_text(&bytes));
    assert_eq!(drawn.strokes.len(), 4, "the frame is four edges");
    let tol = 0.01;
    for stroke in &drawn.strokes {
        for p in stroke {
            assert!(
                p[0] > -tol && p[0] < 210.0 * MM_TO_PT + tol && p[1] > -tol && p[1] < 297.0 * MM_TO_PT + tol,
                "a frame point {p:?} pt is off the A4 sheet"
            );
        }
    }
    assert_printable_clip_and_edges(&app, "landscape layout plotted portrait");
}

/// An upside-down landscape plot on a portrait medium is stored as rotation 270
/// (a quarter for the medium's orientation, a half for upside-down). The half
/// turn is the content's alone, so the printable rectangle on the landscape
/// sheet is the medium's margins moved by the quarter (P1-019; the exact
/// rectangle for every stored code is checked in file.rs's
/// layout_clip_margin_tests).
#[test]
fn upside_down_landscape_on_a_portrait_medium_clips_to_its_printable_rectangle() {
    let mut app = pdf_layout_app();
    app.plot_dialog.paper = "ISO A4".into();
    app.plot_dialog.paper_width_mm = 210.0;
    app.plot_dialog.paper_height_mm = 297.0;
    app.plot_dialog.orientation = "Landscape".into();
    app.plot_dialog.upside_down = true;
    app.plot_dialog.offset_x = "10".into();
    let (left, bottom, right, top) = app.dialog_printable_margins_mm();
    assert!(
        left != right && bottom != top,
        "the medium's margins must be asymmetric on both axes, got {left} {bottom} {right} {top}"
    );
    assert_printable_clip_and_edges(&app, "upside-down landscape on a portrait A4 medium");
}

/// A window plot clips to the printable rectangle, not only to its own edge: a
/// window larger than the sheet's printable area prints inside the device
/// margins and no stroke lies in the margin strip (P1-016).
#[test]
fn a_window_plot_clips_to_the_printable_rectangle() {
    let mut app = pdf_layout_app();
    app.plot_dialog.area = "Window".into();
    app.plot_dialog.center = true;
    app.plot_window = Some((-1000.0, -1000.0, 1000.0, 1000.0));
    let page = app.window_plot_job().expect("the window plots");
    assert_page_clip_and_edges(&app, page, "a window larger than the printable area");
}

/// A centred window plot sits in the middle of the printable rectangle, not in
/// the middle of the sheet, and keeps its own size (P1-016).
#[test]
fn a_centred_window_plot_sits_in_the_middle_of_the_printable_rectangle() {
    use crate::io::pdf_export::{pdf_stream_text, plot_pdf_bytes};
    const MM_TO_PT: f64 = 2.834645;
    let mut app = pdf_layout_app();
    app.plot_dialog.area = "Window".into();
    app.plot_dialog.center = true;
    // A 60 x 40 mm window, in the layout's own units (1:1 plots it at that size).
    let unit = mm_per_unit(&app);
    app.plot_window = Some((0.0, 0.0, 60.0 / unit, 40.0 / unit));
    let page = app.window_plot_job().expect("the window plots");
    let (left, bottom, right, top) = app.dialog_printable_margins_mm();
    let want = [
        (left + (page.paper_w - right)) / 2.0,
        (bottom + (page.paper_h - top)) / 2.0,
    ];
    let (bytes, _) = plot_pdf_bytes(&[page], None).expect("window PDF");
    let drawn = drawn_paths(&pdf_stream_text(&bytes));
    let clip = drawn.clips.first().expect("the window plot has a clip");
    let (x0, y0, x1, y1) = clip.iter().fold(
        (f64::MAX, f64::MAX, f64::MIN, f64::MIN),
        |(a, b, c, d), p| (a.min(p[0]), b.min(p[1]), c.max(p[0]), d.max(p[1])),
    );
    let (x0, y0, x1, y1) = (x0 / MM_TO_PT, y0 / MM_TO_PT, x1 / MM_TO_PT, y1 / MM_TO_PT);
    let centre = ((x0 + x1) / 2.0, (y0 + y1) / 2.0);
    assert!(
        (centre.0 - want[0]).abs() < 0.01 && (centre.1 - want[1]).abs() < 0.01,
        "the window's centre {centre:?} mm is not the printable centre {want:?} mm"
    );
    assert!(
        ((x1 - x0) - 60.0).abs() < 0.01 && ((y1 - y0) - 40.0).abs() < 0.01,
        "the window keeps its 60 x 40 mm size, got {:.3} x {:.3} mm",
        x1 - x0,
        y1 - y0
    );
}

/// Sets the named layout's plot margins `[left, bottom, right, top]` in mm and
/// its plot rotation code, as a saved page setup does.
fn set_layout_margins(app: &mut OpenCADStudio, name: &str, margins: [f64; 4], rotation: i16) {
    let i = app.active_tab;
    for object in app.tabs[i].scene.document.objects.values_mut() {
        if let codec::objects::ObjectType::Layout(layout) = object {
            if layout.name == name {
                layout.plot_margin_left = margins[0];
                layout.plot_margin_bottom = margins[1];
                layout.plot_margin_right = margins[2];
                layout.plot_margin_top = margins[3];
                layout.plot_rotation = rotation;
            }
        }
    }
}

/// A medium's margins turn with the layout: at 90° its top margin is the
/// layout's left one and its left margin the layout's bottom one, and so on for
/// 180° and 270°. The printable area is the sheet inset by the turned margins.
#[test]
fn printable_area_turns_the_plot_margins_with_the_layout() {
    // Medium margins left 5, bottom 17, right 6, top 18 mm.
    let medium = [5.0, 17.0, 6.0, 18.0];
    for (rotation, turned) in [
        (0_i16, [5.0, 17.0, 6.0, 18.0]),
        (1, [18.0, 5.0, 17.0, 6.0]),
        (2, [6.0, 18.0, 5.0, 17.0]),
        (3, [17.0, 6.0, 18.0, 5.0]),
    ] {
        let mut app = layout_app();
        set_layout_margins(&mut app, "Layout1", medium, rotation);
        let scene = &app.tabs[app.active_tab].scene;
        let ((x0, y0), (x1, y1)) = scene.paper_limits().expect("sheet limits");
        let factor = scene.paper_space_unit_factor();
        let ((px0, py0), (px1, py1)) = scene
            .layout_printable_limits("Layout1")
            .expect("printable limits");
        let want = [
            x0 + turned[0] * factor,
            y0 + turned[1] * factor,
            x1 - turned[2] * factor,
            y1 - turned[3] * factor,
        ];
        let got = [px0, py0, px1, py1];
        for (g, w) in got.iter().zip(want) {
            assert!(
                (g - w).abs() < 1e-6,
                "rotation {rotation}: printable {got:?} should be {want:?}"
            );
        }
    }
}

/// VPORTS Fit makes its viewport over the printable area of a turned layout.
#[test]
fn vports_fit_covers_the_turned_printable_area() {
    let mut app = layout_app();
    // The medium's margins turned by 90°: left 18, bottom 5, right 17, top 6.
    set_layout_margins(&mut app, "Layout1", [5.0, 17.0, 6.0, 18.0], 1);
    let (px0, py0, px1, py1) = {
        let scene = &app.tabs[app.active_tab].scene;
        let ((x0, y0), (x1, y1)) = scene.paper_limits().expect("sheet limits");
        let factor = scene.paper_space_unit_factor();
        (
            x0 + 18.0 * factor,
            y0 + 5.0 * factor,
            x1 - 17.0 * factor,
            y1 - 6.0 * factor,
        )
    };
    let before =
        super::t6l2_layout_tests::layout_viewports(&app.tabs[app.active_tab].scene, "Layout1")
            .len();
    let task = app.dispatch_command("-VPORTS");
    app.drive_headless_task(task).unwrap();
    for token in ["", ""] {
        let task = if token.is_empty() {
            app.feed_command(crate::command::StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
    let scene = &app.tabs[app.active_tab].scene;
    let viewports = super::t6l2_layout_tests::layout_viewports(scene, "Layout1");
    assert_eq!(viewports.len(), before + 1, "Fit makes one viewport");
    let made = viewports.last().expect("the new viewport");
    let want = ((px0 + px1) / 2.0, (py0 + py1) / 2.0, px1 - px0, py1 - py0);
    let got = (made.center.x, made.center.y, made.width, made.height);
    assert!(
        (got.0 - want.0).abs() < 1e-6
            && (got.1 - want.1).abs() < 1e-6
            && (got.2 - want.2).abs() < 1e-6
            && (got.3 - want.3).abs() < 1e-6,
        "VPORTS Fit {got:?} should cover the printable area {want:?}"
    );
}

/// A scale the dialog cannot read is refused, not plotted at 1:1.
#[test]
fn a_plot_with_an_unknown_scale_is_refused_not_plotted_one_to_one() {
    let mut app = layout_app();
    app.plot_dialog.scale = "bogus".into();
    let Err(message) = app.dialog_plot_page() else {
        panic!("the unknown scale is refused");
    };
    assert!(message.contains("bogus"), "{message}");
}

/// A sheet the dialog cannot name is refused, not plotted on A4 portrait.
#[test]
fn a_plot_on_an_unknown_sheet_is_refused_not_plotted_on_a4() {
    let mut app = layout_app();
    app.plot_dialog.paper = "No Such Sheet".into();
    app.plot_dialog.paper_width_mm = 0.0;
    app.plot_dialog.paper_height_mm = 0.0;
    let Err(message) = app.dialog_plot_page() else {
        panic!("the unknown sheet is refused");
    };
    assert!(message.contains("No Such Sheet"), "{message}");
}

/// C2-005: a layout's plot style table chosen in the properties is saved to DXF
/// and reopened as that table, with its plot style flags on.
#[test]
fn a_layout_plot_style_table_choice_is_saved_to_dxf_and_reopened() {
    let mut app = layout_app();
    let i = app.active_tab;
    let _ = app.update(crate::app::Message::PropGeomChoiceChanged {
        field: "view_plot_style_table",
        value: "monochrome.ctb".into(),
    });
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write the DXF");
    let reopened = crate::io::load_bytes("layout-plot-style.dxf", bytes).expect("reopen the DXF");
    let layout = reopened
        .objects
        .values()
        .find_map(|object| match object {
            codec::objects::ObjectType::Layout(layout) if layout.name == "Layout1" => Some(layout),
            _ => None,
        })
        .expect("Layout1 is in the reopened drawing");
    assert_eq!(layout.plot_style_sheet, "monochrome.ctb");
    assert!(layout.plot_flags.plot_plot_styles);
    assert!(layout.plot_flags.show_plot_styles);
}
