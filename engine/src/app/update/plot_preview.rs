//! The plot preview: what a plot would print, rendered from the very PDF bytes
//! the plot writes (`plot_pdf_bytes`), then shown in the preview window with
//! Plot and Close. PREVIEW and the Plot dialog's Preview button both come here.

use super::file::background_task;
use crate::app::{Message, ModalKind, OpenCADStudio};
use crate::io::pdf_export::PdfPageInput;
use crate::ui::window::plot_preview::PlotPreview;
use iced::Task;
use std::sync::Arc;

/// Longest side of the preview raster in pixels. The window shows the sheet
/// at 100 % at a fixed width; the raster is sharp enough for zooming in.
const PREVIEW_LONGEST_PX: f64 = 1400.0;
/// Preview zoom limits, as factors of the fitted sheet.
const ZOOM_MIN: f32 = 0.25;
const ZOOM_MAX: f32 = 8.0;

/// Zoom the preview by `factor` (clamped to the zoom limits) about `cursor`, an
/// offset from the window centre: the sheet point under `cursor` stays there.
/// `pan` is the sheet centre's offset, so the sheet point under the cursor is
/// `(cursor - pan) / zoom`, and it maps back to `cursor` at the new zoom.
fn zoom_preview_about(preview: &mut PlotPreview, factor: f32, cursor: (f32, f32)) {
    let target = (preview.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let ratio = target / preview.zoom;
    preview.zoom = target;
    preview.pan = (
        cursor.0 - (cursor.0 - preview.pan.0) * ratio,
        cursor.1 - (cursor.1 - preview.pan.1) * ratio,
    );
}

/// What a finished preview render hands back to the update loop.
#[derive(Clone, Debug)]
pub struct PlotPreviewRender {
    pub width_px: u32,
    pub height_px: u32,
    pub rgba: Vec<u8>,
    pub pdf: Arc<Vec<u8>>,
    pub sheet_mm: (f64, f64),
    pub notices: Vec<String>,
}

/// The raster resolution of a sheet: the longest side lands near
/// [`PREVIEW_LONGEST_PX`] pixels, clamped to a sane DPI range.
pub(crate) fn preview_dpi(sheet_longest_mm: f64) -> f32 {
    let inches = (sheet_longest_mm / 25.4).max(1e-3);
    (PREVIEW_LONGEST_PX / inches).clamp(40.0, 300.0) as f32
}

/// Render a plot's sheet for the preview: the plot's own PDF bytes, and the
/// raster of their first page. Pure work, so the window and the tests share it.
pub(crate) fn render_plot_preview(
    page: &PdfPageInput,
    style: Option<&crate::io::plot_style::PlotStyleTable>,
) -> Result<PlotPreviewRender, String> {
    let (bytes, notices) =
        crate::io::pdf_export::plot_pdf_bytes(std::slice::from_ref(page), style)?;
    let pdf = Arc::new(bytes);
    let dpi = preview_dpi(page.paper_w.max(page.paper_h));
    let raster = crate::scene::model::pdf_raster::rasterize_pdf_first_page(pdf.clone(), dpi)?;
    Ok(PlotPreviewRender {
        width_px: raster.width,
        height_px: raster.height,
        rgba: raster.rgba,
        pdf,
        sheet_mm: (page.paper_w, page.paper_h),
        notices,
    })
}

impl OpenCADStudio {
    /// The page the Plot dialog would plot now: the layout's sheet, or the
    /// area the dialog names. The same choice the plot itself makes.
    pub(in crate::app) fn dialog_plot_page(&self) -> Result<PdfPageInput, String> {
        if let Some(message) = self.plot_dialog_refusal() {
            return Err(message);
        }
        if self.plot_dialog.area == "Layout" {
            return Ok(self.layout_plot_page());
        }
        let job = match self.plot_dialog.area.as_str() {
            "Display" => self.display_plot_job(),
            "Extents" => self.extents_plot_job(),
            "Limits" => self.limits_plot_job(),
            "Window" => self.window_plot_job(),
            area if area.starts_with("View: ") => {
                self.named_view_plot_job(area.trim_start_matches("View: "))
            }
            _ => None,
        };
        job.ok_or_else(|| crate::t!("Plot area is empty. Pick a larger window.").into_owned())
    }

    /// Render the dialog's plot as a preview on a worker thread, then open the
    /// preview window. `return_to_dialog` reopens the Plot dialog on Close.
    pub(in crate::app) fn open_plot_preview(&mut self, return_to_dialog: bool) -> Task<Message> {
        let page = match self.dialog_plot_page() {
            Ok(page) => page,
            Err(error) => {
                self.command_line.push_error(&error);
                if return_to_dialog {
                    self.active_modal = Some(ModalKind::Plot);
                    self.reset_modal_geometry();
                }
                return Task::none();
            }
        };
        let style = self.dialog_plot_style(&self.plot_dialog);
        background_task(
            crate::t!("Plot preview"),
            move || render_plot_preview(&page, style.as_ref()),
            move |result| Message::PlotPreviewReady(result, return_to_dialog),
        )
    }

    pub(super) fn on_plot_preview_ready(
        &mut self,
        result: Result<PlotPreviewRender, String>,
        return_to_dialog: bool,
    ) -> Task<Message> {
        match result {
            Ok(render) => {
                self.plot_preview = Some(PlotPreview {
                    image: iced::widget::image::Handle::from_rgba(
                        render.width_px,
                        render.height_px,
                        render.rgba,
                    ),
                    width_px: render.width_px,
                    height_px: render.height_px,
                    sheet_mm: render.sheet_mm,
                    zoom: 1.0,
                    pan: (0.0, 0.0),
                    notices: render.notices,
                    pdf: render.pdf,
                    return_to_dialog,
                });
                self.active_modal = Some(ModalKind::PlotPreview);
                self.reset_modal_geometry();
            }
            Err(error) => {
                self.command_line
                    .push_error(crate::tf!("Preview failed: {error}", error = error).as_ref());
                if return_to_dialog {
                    self.active_modal = Some(ModalKind::Plot);
                    self.reset_modal_geometry();
                }
            }
        }
        Task::none()
    }

    /// PREVIEW: seed the dialog from the current layout the way PLOT does, then
    /// preview it without showing the dialog.
    pub(in crate::app) fn on_plot_preview_open(&mut self) -> Task<Message> {
        let seed = self.on_plot_dialog_open();
        self.active_modal = None;
        self.reset_modal_geometry();
        Task::batch([seed, self.open_plot_preview(false)])
    }

    /// The Zoom in / Zoom out buttons: zoom about the centre of the window.
    pub(super) fn on_plot_preview_zoom(&mut self, factor: f32) -> Task<Message> {
        if factor.is_finite() && factor > 0.0 {
            if let Some(preview) = self.plot_preview.as_mut() {
                zoom_preview_about(preview, factor, (0.0, 0.0));
            }
        }
        Task::none()
    }

    /// Mouse wheel: each wheel line zooms by a quarter about the cursor, so the
    /// sheet point under the cursor stays under it (AutoCAD's preview zoom).
    pub(super) fn on_plot_preview_wheel(&mut self, lines: f32, cursor: (f32, f32)) -> Task<Message> {
        if !(lines.is_finite() && cursor.0.is_finite() && cursor.1.is_finite()) || lines == 0.0 {
            return Task::none();
        }
        if let Some(preview) = self.plot_preview.as_mut() {
            zoom_preview_about(preview, 1.25f32.powf(lines), cursor);
        }
        Task::none()
    }

    /// Drag: move the sheet by the pointer's offset.
    pub(super) fn on_plot_preview_pan(&mut self, dx: f32, dy: f32) -> Task<Message> {
        if !(dx.is_finite() && dy.is_finite()) {
            return Task::none();
        }
        if let Some(preview) = self.plot_preview.as_mut() {
            preview.pan = (preview.pan.0 + dx, preview.pan.1 + dy);
        }
        Task::none()
    }

    /// Fit: the sheet at its fitted size, centred in the window.
    pub(super) fn on_plot_preview_fit(&mut self) -> Task<Message> {
        if let Some(preview) = self.plot_preview.as_mut() {
            preview.zoom = 1.0;
            preview.pan = (0.0, 0.0);
        }
        Task::none()
    }

    /// Plot from the preview: the same plot the dialog would send.
    pub(super) fn on_plot_preview_plot(&mut self) -> Task<Message> {
        self.plot_preview = None;
        self.active_modal = None;
        self.reset_modal_geometry();
        self.on_plot_dlg_commit(false)
    }

    pub(super) fn on_plot_preview_close(&mut self) -> Task<Message> {
        let return_to_dialog = self
            .plot_preview
            .take()
            .is_some_and(|preview| preview.return_to_dialog);
        self.active_modal = return_to_dialog.then_some(ModalKind::Plot);
        self.reset_modal_geometry();
        Task::none()
    }

    /// The preview's PDF in the system PDF viewer, for a closer look at text.
    pub(super) fn on_plot_preview_viewer(&mut self) -> Task<Message> {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let Some(pdf) = self.plot_preview.as_ref().map(|preview| preview.pdf.clone()) else {
                return Task::none();
            };
            let tmp = crate::io::print_to_printer::temp_pdf_path("preview");
            let result = std::fs::write(&tmp, pdf.as_slice())
                .map_err(|error| error.to_string())
                .and_then(|()| crate::io::print_to_printer::open_in_viewer(&tmp));
            match result {
                Ok(()) => self
                    .command_line
                    .push_info(crate::t!("Opened plot preview.").as_ref()),
                Err(error) => self
                    .command_line
                    .push_error(crate::tf!("Preview failed: {error}", error = error).as_ref()),
            }
        }
        Task::none()
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::app::OpenCADStudio;

    /// A layout of the embedded-image fixture on an A3 landscape sheet.
    fn layout_page() -> PdfPageInput {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document = crate::io::load_bytes(
            "embedded-image-print.dxf",
            include_bytes!("../../../tests/fixtures/embedded-image-print.dxf").to_vec(),
        )
        .expect("fixture DXF with a Layout1");
        app.tabs[i].scene.set_current_layout("Layout1".into());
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
        app.layout_plot_page_for("Layout")
    }

    fn render_of(app_page: &PdfPageInput) -> PlotPreviewRender {
        render_plot_preview(app_page, None).expect("the plot output renders")
    }

    #[test]
    fn the_preview_is_the_plots_pdf_rasterised_at_the_sheets_aspect() {
        let page = layout_page();
        let render = render_of(&page);
        assert!(render.pdf.starts_with(b"%PDF"), "the preview renders the plot's own PDF");
        assert_eq!(render.sheet_mm, (page.paper_w, page.paper_h));
        let aspect = f64::from(render.width_px) / f64::from(render.height_px);
        let sheet = page.paper_w / page.paper_h;
        assert!(
            (aspect - sheet).abs() / sheet < 0.01,
            "raster {}x{} keeps the sheet's {sheet:.3} aspect",
            render.width_px,
            render.height_px
        );
        assert_eq!(
            render.rgba.len(),
            render.width_px as usize * render.height_px as usize * 4
        );
        let inked = render
            .rgba
            .chunks_exact(4)
            .filter(|px| px[0] < 200 && px[1] < 200 && px[2] < 200)
            .count();
        assert!(inked > 0, "the layout's ink reaches the preview raster");
    }

    #[test]
    fn preview_resolution_lands_near_the_longest_side_target() {
        // A3 landscape: 420 mm is 16.5 in, so about 85 dpi reaches 1400 px.
        let dpi = preview_dpi(420.0);
        assert!((f64::from(dpi) * 420.0 / 25.4 - PREVIEW_LONGEST_PX).abs() < 1.0);
        assert!(preview_dpi(10_000.0) >= 40.0, "very large sheets stay within the DPI floor");
        assert!(preview_dpi(1.0) <= 300.0, "tiny sheets stay within the DPI ceiling");
    }

    #[test]
    fn zoom_is_clamped_and_fit_returns_to_the_sheet_size() {
        let mut app = OpenCADStudio::new_for_test();
        let render = render_of(&layout_page());
        let _ = app.on_plot_preview_ready(Ok(render), false);
        assert_eq!(app.plot_preview.as_ref().map(|p| p.zoom), Some(1.0));
        let _ = app.on_plot_preview_zoom(1.25);
        assert!((app.plot_preview.as_ref().unwrap().zoom - 1.25).abs() < 1e-6);
        for _ in 0..40 {
            let _ = app.on_plot_preview_zoom(1.25);
        }
        assert_eq!(app.plot_preview.as_ref().unwrap().zoom, ZOOM_MAX);
        for _ in 0..40 {
            let _ = app.on_plot_preview_zoom(0.8);
        }
        assert_eq!(app.plot_preview.as_ref().unwrap().zoom, ZOOM_MIN);
        let _ = app.on_plot_preview_fit();
        assert_eq!(app.plot_preview.as_ref().unwrap().zoom, 1.0);
    }

    #[test]
    fn close_returns_to_the_plot_dialog_only_when_the_preview_came_from_it() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), true);
        assert_eq!(app.active_modal, Some(ModalKind::PlotPreview));
        let _ = app.on_plot_preview_close();
        assert_eq!(app.active_modal, Some(ModalKind::Plot));
        assert!(app.plot_preview.is_none());

        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), false);
        let _ = app.on_plot_preview_close();
        assert_eq!(app.active_modal, None, "a PREVIEW command closes to the sheet");
    }

    #[test]
    fn a_failed_render_is_reported_and_the_dialog_comes_back() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Err("boom".into()), true);
        assert!(app.plot_preview.is_none());
        assert_eq!(app.active_modal, Some(ModalKind::Plot));
    }

    /// The sheet point under a window offset: the point the wheel must keep fixed.
    fn sheet_point_under(preview: &PlotPreview, at: (f32, f32)) -> (f32, f32) {
        (
            (at.0 - preview.pan.0) / preview.zoom,
            (at.1 - preview.pan.1) / preview.zoom,
        )
    }

    #[test]
    fn the_wheel_zooms_about_the_cursor_and_keeps_the_sheet_point_under_it() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), false);
        let _ = app.update(Message::PlotPreviewPan(30.0, -20.0));
        let cursor = (120.0_f32, -60.0_f32);
        let before = sheet_point_under(app.plot_preview.as_ref().unwrap(), cursor);
        let _ = app.update(Message::PlotPreviewWheel { lines: 2.0, cursor });
        let preview = app.plot_preview.as_ref().unwrap();
        assert!((preview.zoom - 1.25f32.powi(2)).abs() < 1e-5, "two lines zoom by 1.25 each");
        let after = sheet_point_under(preview, cursor);
        assert!(
            (after.0 - before.0).abs() < 1e-3 && (after.1 - before.1).abs() < 1e-3,
            "{before:?} moved to {after:?}"
        );
    }

    #[test]
    fn wheel_zoom_out_is_clamped_and_a_wheel_step_at_the_centre_scales_the_pan() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), false);
        let _ = app.update(Message::PlotPreviewPan(40.0, 10.0));
        let _ = app.update(Message::PlotPreviewWheel { lines: 1.0, cursor: (0.0, 0.0) });
        let preview = app.plot_preview.as_ref().unwrap();
        assert!((preview.pan.0 - 40.0 * 1.25).abs() < 1e-4, "the centre zooms, so the pan scales");
        assert!((preview.pan.1 - 10.0 * 1.25).abs() < 1e-4);
        for _ in 0..60 {
            let _ = app.update(Message::PlotPreviewWheel { lines: -1.0, cursor: (5.0, 5.0) });
        }
        let preview = app.plot_preview.as_ref().unwrap();
        assert_eq!(preview.zoom, ZOOM_MIN, "zoom is clamped at the floor");
        assert!(preview.pan.0.is_finite() && preview.pan.1.is_finite());
    }

    #[test]
    fn non_finite_wheel_or_pan_input_is_ignored() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), false);
        let _ = app.update(Message::PlotPreviewWheel { lines: f32::NAN, cursor: (0.0, 0.0) });
        let _ = app.update(Message::PlotPreviewWheel { lines: 1.0, cursor: (f32::INFINITY, 0.0) });
        let _ = app.update(Message::PlotPreviewPan(f32::NAN, 1.0));
        let preview = app.plot_preview.as_ref().unwrap();
        assert_eq!(preview.zoom, 1.0);
        assert_eq!(preview.pan, (0.0, 0.0));
    }

    #[test]
    fn drag_pans_the_sheet_and_fit_recentres_it() {
        let mut app = OpenCADStudio::new_for_test();
        let _ = app.on_plot_preview_ready(Ok(render_of(&layout_page())), false);
        let _ = app.update(Message::PlotPreviewPan(10.0, -4.0));
        let _ = app.update(Message::PlotPreviewPan(5.0, 1.0));
        assert_eq!(app.plot_preview.as_ref().unwrap().pan, (15.0, -3.0));
        let _ = app.update(Message::PlotPreviewZoom(1.25));
        let preview = app.plot_preview.as_ref().unwrap();
        assert!((preview.pan.0 - 15.0 * 1.25).abs() < 1e-4, "the Zoom in button zooms about the centre");
        let _ = app.update(Message::PlotPreviewFit);
        let preview = app.plot_preview.as_ref().unwrap();
        assert_eq!((preview.zoom, preview.pan), (1.0, (0.0, 0.0)));
    }
}
