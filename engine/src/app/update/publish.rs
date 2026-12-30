//! PUBLISH: the sheets of a sheet list, in list order, written as one
//! multi-sheet PDF, one file per sheet, PNG images, or sent to the plotters
//! the sheets' page setups name. Each sheet is built by the page path PLOT
//! and PRINTALL use. A sheet of a drawing that is not open is read into a
//! temporary tab for the run and closed again afterwards.

use super::file::background_task;
use crate::app::document::DocumentTab;
use crate::app::{Message, ModalKind, OpenCADStudio};
use crate::io::dsd::{self, DsdFile, DsdSheet};
use crate::io::pdf_export::PdfPageInput;
use crate::io::print_to_printer::PrintOptions;
use crate::ui::window::plot::PlotDialogState;
use crate::ui::window::publish::{PublishMsg, PublishSheetRow, PublishTarget};
use iced::Task;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Resolution of PNG publish output, the PublishToWeb PNG device's default.
const PNG_DPI: f32 = 300.0;

/// A sheet to publish: the drawing it is in (`None` is the open drawing) and
/// its layout (or `Model`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PublishSheetRef {
    pub path: Option<PathBuf>,
    pub layout: String,
}

/// The settings of one publish run.
#[derive(Clone, Debug)]
pub(crate) struct PublishRun {
    pub target: PublishTarget,
    pub multi_sheet: bool,
    pub folder: PathBuf,
    /// The multi-sheet file's name, or the stem of per-sheet names.
    pub file_stem: String,
    pub copies: u32,
    pub plot_stamp: bool,
    pub merge_lines: bool,
    pub background: bool,
}

/// One built sheet, ready to write: its page, its drawing's name, and the
/// plot dialog it was built with (for the plotter it names).
pub(crate) struct BuiltSheet {
    pub page: PdfPageInput,
    pub layout: String,
    pub drawing_stem: String,
    pub print: PrintOptions,
}

/// Every sheet of a run, built on the UI thread, ready for the writer thread.
pub(crate) struct PublishPlan {
    pub sheets: Vec<BuiltSheet>,
    pub run: PublishRun,
    /// Sheets left out of the run, each with the reason, named in the result.
    pub skipped: Vec<String>,
}

/// The stem of a drawing's file name, or the default name of an unsaved drawing.
fn drawing_stem(path: Option<&Path>) -> String {
    path.and_then(Path::file_stem)
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Drawing1".into())
}

/// A file-name piece for a layout name: characters a file name cannot hold
/// become underscores.
fn safe_name(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == ' ' { c } else { '_' })
        .collect()
}

/// The page setup of a layout as the sheet list shows it: its plotter and sheet.
fn page_setup_label(setup: &codec::objects::PlotSettings) -> String {
    let device = if setup.printer_name.trim().is_empty() {
        "None".to_string()
    } else {
        setup.printer_name.clone()
    };
    if setup.paper_size.trim().is_empty() {
        device
    } else {
        format!("{device} · {}", setup.paper_size)
    }
}

impl OpenCADStudio {
    /// The drawing's name as the sheet list shows it.
    fn sheet_drawing_name(&self, tab: usize) -> String {
        match self.tabs[tab].current_path.as_deref() {
            Some(path) => drawing_stem(Some(path)),
            None => self.tabs[tab].tab_title.clone(),
        }
    }

    /// Rows for the layouts of an open tab: the paper layouts, or with `model`
    /// the Model layout too. `path` is `None` for the open drawing.
    fn rows_for_tab(&self, tab: usize, path: Option<PathBuf>, model: bool) -> Vec<PublishSheetRow> {
        let drawing = self.sheet_drawing_name(tab);
        self.tabs[tab]
            .scene
            .layout_names()
            .into_iter()
            .filter(|name| model || name != "Model")
            .map(|layout| {
                let page_setup = self.tabs[tab]
                    .scene
                    .plot_settings_for(&layout)
                    .map(|setup| page_setup_label(&setup))
                    .unwrap_or_else(|| "—".into());
                PublishSheetRow {
                    path: path.clone(),
                    drawing: drawing.clone(),
                    layout,
                    page_setup,
                    status: "Ready".into(),
                }
            })
            .collect()
    }

    /// The open tab of a drawing file, if the drawing is open.
    fn open_tab_for_path(&self, path: &Path) -> Option<usize> {
        self.tabs
            .iter()
            .position(|tab| tab.current_path.as_deref() == Some(path))
    }

    /// Read a drawing into a new, hidden tab, as the publish needs it. The
    /// returned index is the tab's position; the caller closes it again.
    #[cfg(not(target_arch = "wasm32"))]
    fn open_publish_tab(&mut self, path: &Path) -> Result<usize, String> {
        let bytes = std::fs::read(path).map_err(|error| format!("{}: {error}", path.display()))?;
        let (doc, _dropped) = crate::io::load_bytes_finalized(path, bytes)?;
        self.tab_counter += 1;
        let mut tab = DocumentTab::new_drawing(self.tab_counter);
        tab.current_path = Some(path.to_path_buf());
        tab.scene.material_base_dir = path.parent().map(Path::to_path_buf);
        tab.scene.document = doc;
        tab.scene.bump_layout_epoch();
        tab.scene.bump_scale_epoch();
        tab.scene.bump_ucs_epoch();
        tab.scene.load_named_parameters_from_document();
        tab.scene.load_parametric_constraints_from_document();
        tab.scene.rebuild_derived_caches();
        self.tabs.push(tab);
        Ok(self.tabs.len() - 1)
    }

    #[cfg(target_arch = "wasm32")]
    fn open_publish_tab(&mut self, _path: &Path) -> Result<usize, String> {
        Err(crate::t!("Publish needs drawings on disk; the web version has none.").into_owned())
    }

    /// The tab a sheet's drawing is read from: the open tab of that file, or a
    /// temporary tab (recorded in `opened`) for a drawing that is not open.
    fn tab_for_sheet(
        &mut self,
        path: Option<&Path>,
        opened: &mut Vec<usize>,
    ) -> Result<usize, String> {
        let Some(path) = path else {
            return Ok(self.active_tab);
        };
        if let Some(tab) = self.open_tab_for_path(path) {
            return Ok(tab);
        }
        let tab = self.open_publish_tab(path)?;
        opened.push(tab);
        Ok(tab)
    }

    /// Close the temporary tabs a publish opened, last first.
    fn close_publish_tabs(&mut self, opened: &mut Vec<usize>) {
        opened.sort_unstable();
        while let Some(tab) = opened.pop() {
            if tab < self.tabs.len() {
                self.tabs.remove(tab);
            }
        }
    }

    /// Build one sheet's page the way Print All builds a layout's page: the
    /// layout's stored page setup, then the page path PLOT uses. Model space
    /// plots the dialog's area, Extents when the dialog says Layout.
    fn build_publish_page(&mut self, layout: &str) -> Result<(PdfPageInput, PlotDialogState), String> {
        let i = self.active_tab;
        // Every sheet, Model included, plots with its own stored page setup, as
        // Print All does, so the dialog never carries the previous sheet's paper,
        // scale or area. Model is not a paper space: layout-only areas fall back
        // to Extents when the page setup is loaded.
        let is_model = layout == "Model";
        let page_setup = self.tabs[i]
            .scene
            .plot_settings_for(layout)
            .ok_or_else(|| crate::tf!("Layout '{layout}' has no page setup.", layout = layout).into_owned())?;
        {
            let scene = &mut self.tabs[i].scene;
            // The layout switch is the scene's own, so the wire and pick caches
            // of the layout it leaves are reset.
            scene.set_current_layout(layout.to_string());
            scene.active_viewport = None;
            scene.load_current_layout_state();
        }
        self.plot_dialog.paper_space = !is_model;
        self.plot_window = None;
        self.plot_dialog.window = None;
        self.load_plotsettings_into_dialog(&page_setup);
        let dialog = self.plot_dialog.clone();
        if let Some(message) = self.plot_dialog_refusal() {
            return Err(message);
        }
        if dialog.area == "Display" {
            self.tabs[i].scene.restore_saved_camera();
        }
        if dialog.style_missing && dialog.apply_plot_styles {
            return Err(crate::tf!(
                "Layout '{layout}' plot style table '{}' is not loaded.",
                dialog.style_name; layout = layout
            )
            .into_owned());
        }
        let page = match dialog.area.as_str() {
            "Layout" => Some(self.layout_plot_page_for("Layout")),
            "Display" => self.display_plot_job(),
            "Extents" => self.extents_plot_job(),
            "Limits" => self.limits_plot_job(),
            "Window" => self.window_plot_job(),
            area if area.starts_with("View: ") => {
                self.named_view_plot_job(area.trim_start_matches("View: "))
            }
            _ => None,
        }
        .ok_or_else(|| crate::tf!("Layout '{layout}' plot area is empty.", layout = layout).into_owned())?;
        Ok((page, dialog))
    }

    /// Build every sheet of a run in list order, switching tabs as the sheets
    /// need them. Temporary tabs are recorded in `opened`.
    fn build_publish_sheets(
        &mut self,
        sheets: &[PublishSheetRef],
        opened: &mut Vec<usize>,
        skipped: &mut Vec<String>,
    ) -> Vec<BuiltSheet> {
        let mut built = Vec::with_capacity(sheets.len());
        for sheet in sheets {
            // A sheet that cannot be read or plotted (an empty plot area, a
            // layout the drawing lacks) is left out and named; the others publish.
            let name = match sheet.path.as_deref() {
                Some(path) => format!("{} · {}", drawing_stem(Some(path)), sheet.layout),
                None => format!("{} · {}", self.tabs[self.active_tab].tab_title, sheet.layout),
            };
            let tab = match self.tab_for_sheet(sheet.path.as_deref(), opened) {
                Ok(tab) => tab,
                Err(error) => {
                    skipped.push(format!("{name}: {error}"));
                    continue;
                }
            };
            self.active_tab = tab;
            let (page, dialog) = match self.build_publish_page(&sheet.layout) {
                Ok(built_page) => built_page,
                Err(error) => {
                    skipped.push(format!("{name}: {error}"));
                    continue;
                }
            };
            let drawing_stem = drawing_stem(self.tabs[tab].current_path.as_deref());
            built.push(BuiltSheet {
                page,
                layout: sheet.layout.clone(),
                drawing_stem,
                print: self.plot_print_options(&dialog),
            });
        }
        built
    }

    /// Build a run's sheets, restoring the active drawing's plot and layout
    /// state afterwards exactly as Print All does, and closing the temporary
    /// tabs. The sheets come back in list order.
    pub(crate) fn publish_plan(
        &mut self,
        sheets: &[PublishSheetRef],
        run: PublishRun,
    ) -> Result<PublishPlan, String> {
        let original = self.active_tab;
        let original_dialog = self.plot_dialog.clone();
        let original_style = self.active_plot_style.clone();
        let original_window = self.plot_window;
        let original_setup = self.plot_setup_template.clone();
        let original_layout = self.tabs[original].scene.current_layout.clone();
        let original_viewport = self.tabs[original].scene.active_viewport;
        let original_camera = self.tabs[original].scene.camera.borrow().clone();
        let original_camera_generation = self.tabs[original].scene.camera_generation;
        let original_psltscale = self.tabs[original].scene.document.header.paper_space_linetype_scaling;
        let original_plimcheck = self.tabs[original].scene.document.header.paper_space_limit_check;

        let mut opened = Vec::new();
        let mut skipped = Vec::new();
        let built = self.build_publish_sheets(sheets, &mut opened, &mut skipped);
        self.close_publish_tabs(&mut opened);

        self.active_tab = original;
        self.tabs[original].scene.set_current_layout(original_layout);
        self.tabs[original].scene.active_viewport = original_viewport;
        self.tabs[original].scene.document.header.paper_space_linetype_scaling = original_psltscale;
        self.tabs[original].scene.document.header.paper_space_limit_check = original_plimcheck;
        *self.tabs[original].scene.camera.borrow_mut() = original_camera;
        self.tabs[original].scene.camera_generation = original_camera_generation;
        self.plot_dialog = original_dialog;
        self.active_plot_style = original_style;
        self.plot_window = original_window;
        self.plot_setup_template = original_setup;

        let mut sheets = built;
        if sheets.is_empty() {
            return Err(crate::tf!(
                "No sheet can be published: {}",
                skipped.join("; ")
            )
            .into_owned());
        }
        for sheet in &mut sheets {
            sheet.page.options.stamp = run.plot_stamp;
            sheet.page.options.merge_lines = run.merge_lines;
        }
        Ok(PublishPlan { sheets, run, skipped })
    }

    /// Publish sheets now: build them on the UI thread, then write them on a
    /// worker when the run is in the background.
    pub(crate) fn run_publish(&mut self, sheets: Vec<PublishSheetRef>, run: PublishRun) -> Task<Message> {
        if sheets.is_empty() {
            self.command_line
                .push_error(crate::t!("The sheet list is empty.").as_ref());
            return Task::none();
        }
        self.stamp_plot_fields();
        let plan = match self.publish_plan(&sheets, run) {
            Ok(plan) => plan,
            Err(error) => {
                self.command_line.push_error(&error);
                return Task::none();
            }
        };
        self.command_line
            .push_info(crate::tf!("Publishing {} sheets…", plan.sheets.len()).as_ref());
        let background = plan.run.background;
        let work = move || write_publish(plan);
        if background {
            background_task(crate::t!("Publish"), work, Message::PublishFinished)
        } else {
            Task::done(Message::PublishFinished(work()))
        }
    }

    /// The publish run the dialog describes.
    fn publish_run_from_dialog(&self) -> Result<(Vec<PublishSheetRef>, PublishRun), String> {
        let state = &self.publish;
        let folder = state.folder.trim();
        if folder.is_empty() {
            return Err(crate::t!("Choose an output folder for the publish.").into_owned());
        }
        let copies = state
            .copies
            .trim()
            .parse::<u32>()
            .map_err(|_| crate::t!("Copies must be a whole number.").into_owned())?
            .max(1);
        let sheets = state
            .sheets
            .iter()
            .map(|row| PublishSheetRef {
                path: row.path.clone(),
                layout: row.layout.clone(),
            })
            .collect();
        let file_stem = state.file_name.trim();
        Ok((
            sheets,
            PublishRun {
                target: state.target,
                multi_sheet: state.multi_sheet,
                folder: PathBuf::from(folder),
                file_stem: if file_stem.is_empty() {
                    "Publish".into()
                } else {
                    file_stem.to_string()
                },
                copies,
                plot_stamp: state.plot_stamp,
                merge_lines: state.merge_lines,
                background: state.background,
            },
        ))
    }

    /// The dialog's Publish button.
    pub(super) fn on_publish_run_dialog(&mut self) -> Task<Message> {
        match self.publish_run_from_dialog() {
            Ok((sheets, run)) => {
                self.active_modal = None;
                self.reset_modal_geometry();
                self.run_publish(sheets, run)
            }
            Err(error) => {
                self.command_line.push_error(&error);
                Task::none()
            }
        }
    }

    /// Publish Selected Layouts: the PUBLISH dialog with the selected layouts of
    /// the open drawing as its sheets, in tab order (it replaces the list).
    pub(super) fn on_layout_publish_selected(&mut self) -> Task<Message> {
        let i = self.active_tab;
        self.normalize_layout_selection(i);
        let selected = self.tabs[i].layout_selection.clone();
        if selected.is_empty() {
            self.command_line
                .push_error(crate::t!("No layouts are selected.").as_ref());
            return Task::none();
        }
        self.publish.sheets = self
            .rows_for_tab(i, None, false)
            .into_iter()
            .filter(|row| selected.contains(&row.layout))
            .collect();
        self.publish.selected = None;
        self.publish.add_sheets = None;
        self.on_publish_open()
    }

    /// PUBLISH: open the dialog. A new list starts with the open drawing's paper
    /// layouts, and its folder defaults to the drawing's folder.
    pub(super) fn on_publish_open(&mut self) -> Task<Message> {
        self.publish.add_sheets = None;
        if self.publish.sheets.is_empty() {
            let tab = self.active_tab;
            self.publish.sheets = self.rows_for_tab(tab, None, false);
        }
        if self.publish.folder.is_empty() {
            self.publish.folder = self.tabs[self.active_tab]
                .current_path
                .as_deref()
                .and_then(Path::parent)
                .map(|dir| dir.to_string_lossy().into_owned())
                .unwrap_or_default();
        }
        self.active_modal = Some(ModalKind::Publish);
        self.reset_modal_geometry();
        Task::none()
    }

    /// `-PUBLISH file.dsd`: publish a sheet list with its own options, without
    /// the dialog, as the command line does.
    pub(super) fn on_publish_dsd_file(&mut self, path: PathBuf) -> Task<Message> {
        let text = match std::fs::read(&path)
            .map_err(|error| error.to_string())
            .and_then(|bytes| dsd::decode_dsd_bytes(&bytes))
        {
            Ok(text) => text,
            Err(error) => {
                self.command_line.push_error(
                    crate::tf!("Could not read the sheet list {}: {error}", path.display(); error = error).as_ref(),
                );
                return Task::none();
            }
        };
        let file = match dsd::parse_dsd(&text) {
            Ok(file) => file,
            Err(error) => {
                self.command_line.push_error(
                    crate::tf!("Sheet list {} is not valid: {error}", path.display(); error = error).as_ref(),
                );
                return Task::none();
            }
        };
        let sheets: Vec<PublishSheetRef> = file
            .sheets
            .iter()
            .map(|sheet| PublishSheetRef {
                path: (!sheet.drawing.is_empty()).then(|| PathBuf::from(&sheet.drawing)),
                layout: sheet.layout.clone(),
            })
            .collect();
        let folder = if file.output_folder.is_empty() {
            path.parent().map(Path::to_path_buf).unwrap_or_default()
        } else {
            PathBuf::from(&file.output_folder)
        };
        let stem = path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Publish".into());
        let run = PublishRun {
            target: PublishTarget::Pdf,
            multi_sheet: file.multi_sheet,
            folder,
            file_stem: stem,
            copies: file.copies,
            plot_stamp: file.plot_stamp,
            merge_lines: false,
            background: false,
        };
        self.run_publish(sheets, run)
    }

    /// Replace the dialog's list with the rows of a sheet list file.
    fn load_sheet_list(&mut self, path: &Path) -> Result<(), String> {
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let file = dsd::parse_dsd(&dsd::decode_dsd_bytes(&bytes)?)?;
        let mut rows = Vec::with_capacity(file.sheets.len());
        for sheet in &file.sheets {
            let row_path = (!sheet.drawing.is_empty()).then(|| PathBuf::from(&sheet.drawing));
            rows.push(self.describe_row(row_path, &sheet.layout));
        }
        self.publish.sheets = rows;
        self.publish.selected = None;
        self.publish.multi_sheet = file.multi_sheet;
        self.publish.copies = file.copies.to_string();
        self.publish.plot_stamp = file.plot_stamp;
        if !file.output_folder.is_empty() {
            self.publish.folder = file.output_folder;
        }
        self.publish.list_path = Some(path.to_path_buf());
        Ok(())
    }

    /// A list row for one layout: the page setup it names, and whether the
    /// sheet can be published at all.
    fn describe_row(&mut self, path: Option<PathBuf>, layout: &str) -> PublishSheetRow {
        let mut opened = Vec::new();
        let located = self.tab_for_sheet(path.as_deref(), &mut opened);
        let row = match located {
            Ok(tab) => {
                let drawing = match path.as_deref() {
                    Some(path) => drawing_stem(Some(path)),
                    None => self.sheet_drawing_name(tab),
                };
                let names = self.tabs[tab].scene.layout_names();
                let found = names.iter().any(|name| name == layout);
                let setup = self.tabs[tab].scene.plot_settings_for(layout);
                PublishSheetRow {
                    path: path.clone(),
                    drawing,
                    layout: layout.to_string(),
                    page_setup: setup
                        .as_ref()
                        .map(page_setup_label)
                        .unwrap_or_else(|| "—".into()),
                    status: if found {
                        "Ready".into()
                    } else {
                        crate::tf!("Layout '{layout}' is not in the drawing", layout = layout)
                            .into_owned()
                    },
                }
            }
            Err(error) => PublishSheetRow {
                path: path.clone(),
                drawing: path
                    .as_deref()
                    .map(|path| drawing_stem(Some(path)))
                    .unwrap_or_default(),
                layout: layout.to_string(),
                page_setup: "—".into(),
                status: error,
            },
        };
        self.close_publish_tabs(&mut opened);
        row
    }

    /// The sheet list as a `.dsd` file: its sheets and the options the dialog holds.
    fn sheet_list_file(&self) -> DsdFile {
        let open_path = self.tabs[self.active_tab]
            .current_path
            .as_deref()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default();
        DsdFile {
            sheets: self
                .publish
                .sheets
                .iter()
                .map(|row| DsdSheet {
                    drawing: match &row.path {
                        Some(path) => path.to_string_lossy().into_owned(),
                        None => open_path.clone(),
                    },
                    layout: row.layout.clone(),
                })
                .collect(),
            output_folder: self.publish.folder.clone(),
            multi_sheet: self.publish.multi_sheet,
            copies: self.publish.copies.trim().parse::<u32>().unwrap_or(1).max(1),
            plot_stamp: self.publish.plot_stamp,
        }
    }

    pub(super) fn on_publish_msg(&mut self, msg: PublishMsg) -> Task<Message> {
        match msg {
            PublishMsg::OpenAddSheets => {
                let tab = self.active_tab;
                let rows = self.rows_for_tab(tab, None, true);
                self.publish.add_sheets = Some(rows.into_iter().map(|row| (row, false)).collect());
                Task::none()
            }
            PublishMsg::AddSheetToggle(index, on) => {
                if let Some(item) = self
                    .publish
                    .add_sheets
                    .as_mut()
                    .and_then(|items| items.get_mut(index))
                {
                    item.1 = on;
                }
                Task::none()
            }
            PublishMsg::AddSheetsCommit => {
                if let Some(items) = self.publish.add_sheets.take() {
                    self.publish
                        .sheets
                        .extend(items.into_iter().filter(|(_, on)| *on).map(|(row, _)| row));
                }
                Task::none()
            }
            PublishMsg::AddSheetsCancel => {
                self.publish.add_sheets = None;
                Task::none()
            }
            PublishMsg::AddModel => {
                let tab = self.active_tab;
                let rows: Vec<PublishSheetRow> = self
                    .rows_for_tab(tab, None, true)
                    .into_iter()
                    .filter(|row| row.layout == "Model")
                    .collect();
                self.publish.sheets.extend(rows);
                Task::none()
            }
            PublishMsg::AddDrawings => Task::perform(
                async {
                    let files = crate::sys::file_dialog()
                        .set_title(crate::t!("Add drawings to the publish").as_ref())
                        .add_filter(crate::t!("Drawings").as_ref(), &["dwg", "dxf", "DWG", "DXF"])
                        .pick_files()
                        .await?;
                    Some(files.iter().map(crate::sys::handle_path).collect::<Vec<PathBuf>>())
                },
                Message::PublishDrawingsPicked,
            ),
            PublishMsg::Remove => {
                if let Some(index) = self.publish.selected.filter(|i| *i < self.publish.sheets.len()) {
                    self.publish.sheets.remove(index);
                    self.publish.selected = None;
                }
                Task::none()
            }
            PublishMsg::MoveUp => {
                if let Some(index) = self.publish.selected.filter(|i| *i > 0 && *i < self.publish.sheets.len()) {
                    self.publish.sheets.swap(index, index - 1);
                    self.publish.selected = Some(index - 1);
                }
                Task::none()
            }
            PublishMsg::MoveDown => {
                if let Some(index) = self.publish.selected.filter(|i| i + 1 < self.publish.sheets.len()) {
                    self.publish.sheets.swap(index, index + 1);
                    self.publish.selected = Some(index + 1);
                }
                Task::none()
            }
            PublishMsg::Select(index) => {
                self.publish.selected = Some(index);
                Task::none()
            }
            PublishMsg::LoadList => Task::perform(
                async {
                    let handle = crate::sys::file_dialog()
                        .set_title(crate::t!("Load sheet list").as_ref())
                        .add_filter(crate::t!("Sheet list").as_ref(), &["dsd", "DSD"])
                        .pick_file()
                        .await?;
                    Some(crate::sys::handle_path(&handle))
                },
                Message::PublishListPicked,
            ),
            PublishMsg::SaveList => {
                let name = self
                    .publish
                    .list_path
                    .as_deref()
                    .and_then(Path::file_name)
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "Publish.dsd".into());
                Task::perform(
                    async move {
                        let handle = crate::sys::file_dialog()
                            .set_title(crate::t!("Save sheet list").as_ref())
                            .set_file_name(&name)
                            .add_filter(crate::t!("Sheet list").as_ref(), &["dsd"])
                            .save_file()
                            .await?;
                        Some(crate::sys::handle_path(&handle))
                    },
                    Message::PublishListSavePicked,
                )
            }
            PublishMsg::Target(target) => {
                self.publish.target = target;
                Task::none()
            }
            PublishMsg::MultiSheet(on) => {
                self.publish.multi_sheet = on;
                Task::none()
            }
            PublishMsg::Folder(value) => {
                self.publish.folder = value;
                Task::none()
            }
            PublishMsg::BrowseFolder => Task::perform(
                async {
                    let handle = crate::sys::file_dialog()
                        .set_title(crate::t!("Publish output folder").as_ref())
                        .pick_folder()
                        .await?;
                    Some(crate::sys::handle_path(&handle))
                },
                Message::PublishFolderPicked,
            ),
            PublishMsg::FileName(value) => {
                self.publish.file_name = value;
                Task::none()
            }
            PublishMsg::Copies(value) => {
                self.publish.copies = value;
                Task::none()
            }
            PublishMsg::PlotStamp(on) => {
                self.publish.plot_stamp = on;
                Task::none()
            }
            PublishMsg::MergeLines(on) => {
                self.publish.merge_lines = on;
                Task::none()
            }
            PublishMsg::Background(on) => {
                self.publish.background = on;
                Task::none()
            }
            PublishMsg::Publish => self.on_publish_run_dialog(),
            PublishMsg::Close => {
                self.active_modal = None;
                self.reset_modal_geometry();
                Task::none()
            }
        }
    }

    /// Add the layouts of drawings picked in the dialog, each read for the run.
    pub(super) fn on_publish_drawings_picked(&mut self, paths: Option<Vec<PathBuf>>) -> Task<Message> {
        for path in paths.unwrap_or_default() {
            let mut opened = Vec::new();
            match self.tab_for_sheet(Some(path.as_path()), &mut opened) {
                Ok(tab) => {
                    let rows = self.rows_for_tab(tab, Some(path.clone()), false);
                    self.publish.sheets.extend(rows);
                }
                Err(error) => self.publish.sheets.push(PublishSheetRow {
                    path: Some(path.clone()),
                    drawing: drawing_stem(Some(path.as_path())),
                    layout: String::new(),
                    page_setup: "—".into(),
                    status: error,
                }),
            }
            self.close_publish_tabs(&mut opened);
        }
        Task::none()
    }

    pub(super) fn on_publish_list_picked(&mut self, path: Option<PathBuf>) -> Task<Message> {
        if let Some(path) = path {
            if let Err(error) = self.load_sheet_list(&path) {
                self.command_line.push_error(
                    crate::tf!("Could not load the sheet list: {error}", error = error).as_ref(),
                );
            }
        }
        Task::none()
    }

    pub(super) fn on_publish_list_save_picked(&mut self, path: Option<PathBuf>) -> Task<Message> {
        let Some(path) = path else {
            return Task::none();
        };
        let text = dsd::write_dsd(&self.sheet_list_file());
        match std::fs::write(&path, text.as_bytes()) {
            Ok(()) => {
                self.command_line
                    .push_info(crate::tf!("Sheet list saved: {}", path.display()).as_ref());
                self.publish.list_path = Some(path);
            }
            Err(error) => self.command_line.push_error(
                crate::tf!("Could not save the sheet list: {error}", error = error).as_ref(),
            ),
        }
        Task::none()
    }

    pub(super) fn on_publish_folder_picked(&mut self, path: Option<PathBuf>) -> Task<Message> {
        if let Some(path) = path {
            self.publish.folder = path.to_string_lossy().into_owned();
        }
        Task::none()
    }

    /// EXPORTPDF ALL: every paper layout of the open drawing as one multi-sheet
    /// PDF, through the PUBLISH run with the plot dialog's stamp and merge settings.
    /// Without a file the save dialog asks for one first.
    pub(super) fn on_plot_export_all(&mut self, path: Option<PathBuf>) -> Task<Message> {
        let Some(path) = path else {
            let stem = self.tabs[self.active_tab]
                .current_path
                .as_deref()
                .and_then(Path::file_stem)
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "drawing_layouts".into());
            return Task::perform(
                async move {
                    let handle = crate::sys::file_dialog()
                        .set_title(crate::t!("Export all layouts as PDF").as_ref())
                        .set_file_name(format!("{stem}.pdf"))
                        .add_filter(crate::t!("PDF Files").as_ref(), &["pdf"])
                        .add_filter(crate::t!("All Files").as_ref(), &["*"])
                        .save_file()
                        .await?;
                    Some(crate::sys::handle_path(&handle))
                },
                Message::PlotExportAllPicked,
            );
        };
        let sheets: Vec<PublishSheetRef> = self.tabs[self.active_tab]
            .scene
            .layout_names()
            .into_iter()
            .filter(|name| name != "Model")
            .map(|layout| PublishSheetRef { path: None, layout })
            .collect();
        let run = PublishRun {
            target: PublishTarget::Pdf,
            multi_sheet: true,
            folder: path.parent().map(Path::to_path_buf).unwrap_or_default(),
            file_stem: path
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_else(|| "layouts".into()),
            copies: 1,
            plot_stamp: self.plot_dialog.stamp,
            merge_lines: self.plot_dialog.merge_lines,
            background: self.plot_dialog.background_publish,
        };
        self.run_publish(sheets, run)
    }

    pub(super) fn on_plot_export_all_picked(&mut self, path: Option<PathBuf>) -> Task<Message> {
        match path {
            Some(path) => self.on_plot_export_all(Some(path)),
            None => Task::none(),
        }
    }

    pub(super) fn on_publish_finished(&mut self, result: Result<String, String>) -> Task<Message> {
        match result {
            Ok(message) => self.command_line.push_info(&message),
            Err(error) => self.command_line.push_error(&error),
        }
        Task::none()
    }
}

/// The file name of one per-sheet output: the drawing and layout, with the
/// copy number when a sheet has more than one copy.
fn sheet_file_name(stem: &str, layout: &str, copy: u32, copies: u32, extension: &str) -> String {
    let suffix = if copies > 1 {
        format!("-{copy}")
    } else {
        String::new()
    };
    format!("{}-{}{suffix}.{extension}", safe_name(stem), safe_name(layout))
}

/// Pick a file name that this run has not written yet.
fn unused_name(name: String, used: &mut HashSet<String>) -> String {
    if used.insert(name.to_ascii_lowercase()) {
        return name;
    }
    let (stem, extension) = name
        .rsplit_once('.')
        .map(|(stem, extension)| (stem.to_string(), format!(".{extension}")))
        .unwrap_or((name.clone(), String::new()));
    let mut n = 2;
    loop {
        let candidate = format!("{stem}-{n}{extension}");
        if used.insert(candidate.to_ascii_lowercase()) {
            return candidate;
        }
        n += 1;
    }
}

/// Write a plan's sheets. Runs on a worker thread: it touches no App state.
fn write_publish(plan: PublishPlan) -> Result<String, String> {
    let skipped_note = if plan.skipped.is_empty() {
        String::new()
    } else {
        format!(" Skipped: {}.", plan.skipped.join("; "))
    };
    write_sheets(plan).map(|message| format!("{message}{skipped_note}"))
}

/// Write the sheets of a plan; the skipped sheets are named by the caller.
fn write_sheets(plan: PublishPlan) -> Result<String, String> {
    let PublishPlan { sheets, run, .. } = plan;
    let copies = run.copies.max(1);
    let count = sheets.len();
    let folder = run.folder.clone();
    std::fs::create_dir_all(&folder)
        .map_err(|error| crate::tf!("Could not create {}: {error}", folder.display(); error = error).into_owned())?;
    match run.target {
        PublishTarget::Pdf if run.multi_sheet => {
            let mut pages = Vec::with_capacity(count * copies as usize);
            for sheet in &sheets {
                for _ in 0..copies {
                    pages.push(sheet.page.clone());
                }
            }
            let path = folder.join(format!("{}.pdf", safe_name(&run.file_stem)));
            let notices = crate::io::pdf_export::export_pdf_pages(&pages, &path, None)?;
            Ok(crate::io::pdf_export::export_message(
                crate::tf!("Published {count} sheets to {}", path.display(); count = count)
                    .into_owned(),
                &notices,
            ))
        }
        PublishTarget::Pdf => {
            let mut used = HashSet::new();
            let mut notices = Vec::new();
            let mut written = 0;
            for sheet in &sheets {
                for copy in 1..=copies {
                    let name = unused_name(
                        sheet_file_name(&sheet.drawing_stem, &sheet.layout, copy, copies, "pdf"),
                        &mut used,
                    );
                    let path = folder.join(name);
                    notices.extend(crate::io::pdf_export::export_pdf_pages(
                        std::slice::from_ref(&sheet.page),
                        &path,
                        None,
                    )?);
                    written += 1;
                }
            }
            Ok(crate::io::pdf_export::export_message(
                crate::tf!("Published {written} sheet files to {}", folder.display(); written = written).into_owned(),
                &notices,
            ))
        }
        PublishTarget::Png => {
            let mut used = HashSet::new();
            let mut notices = Vec::new();
            let mut written = 0;
            for sheet in &sheets {
                for copy in 1..=copies {
                    let name = unused_name(
                        sheet_file_name(&sheet.drawing_stem, &sheet.layout, copy, copies, "png"),
                        &mut used,
                    );
                    let path = folder.join(name);
                    notices.extend(write_png(&sheet.page, &path)?);
                    written += 1;
                }
            }
            Ok(crate::io::pdf_export::export_message(
                crate::tf!("Published {written} PNG images to {}", folder.display(); written = written).into_owned(),
                &notices,
            ))
        }
        PublishTarget::Plotter => {
            // Sheets group by the plotter their page setup names; each group is
            // one job to that plotter, with the run's copies.
            let mut groups: Vec<(Option<String>, Vec<&BuiltSheet>)> = Vec::new();
            for sheet in &sheets {
                match groups.iter_mut().find(|(printer, _)| *printer == sheet.print.printer) {
                    Some((_, members)) => members.push(sheet),
                    None => groups.push((sheet.print.printer.clone(), vec![sheet])),
                }
            }
            let mut printed = Vec::new();
            for (printer, members) in groups {
                let pages: Vec<PdfPageInput> = members.iter().map(|sheet| sheet.page.clone()).collect();
                let temp = crate::io::print_to_printer::temp_pdf_path("publish");
                let notices = crate::io::pdf_export::export_pdf_pages(&pages, &temp, None)?;
                let mut options = members[0].print.clone();
                options.copies = copies;
                let target = crate::io::print_to_printer::print_existing_pdf(&temp, &options)?;
                printed.push(format!(
                    "{} sheets to {}{}",
                    pages.len(),
                    printer.unwrap_or(target),
                    if notices.is_empty() { String::new() } else { format!(" {}", notices.join(" ")) }
                ));
            }
            Ok(crate::tf!("Published {}", printed.join("; ")).into_owned())
        }
    }
}

/// Whether an export file name asks for an image rather than a PDF.
pub(crate) fn is_png_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("png"))
}

/// One sheet as a PNG image at [`PNG_DPI`], rasterised from the sheet's own
/// plot PDF. Returns the notices the plot reported, as the PDF export does.
pub(crate) fn write_png(page: &PdfPageInput, path: &Path) -> Result<Vec<String>, String> {
    let (bytes, notices) = crate::io::pdf_export::plot_pdf_bytes(std::slice::from_ref(page), None)?;
    let raster = crate::scene::model::pdf_raster::rasterize_pdf_first_page(
        std::sync::Arc::new(bytes),
        PNG_DPI,
    )?;
    let image = image::RgbaImage::from_raw(raster.width, raster.height, raster.rgba)
        .ok_or_else(|| "the sheet raster has the wrong size".to_string())?;
    image
        .save_with_format(path, image::ImageFormat::Png)
        .map_err(|error| crate::tf!("Could not write {}: {error}", path.display(); error = error).into_owned())?;
    Ok(notices)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[path = "publish_tests.rs"]
mod tests;
