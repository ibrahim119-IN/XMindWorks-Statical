//! `-PLOT`: AutoCAD's command-line plot prompts, asked in AutoCAD's order (CD1-016).
//! With "Detailed plot configuration" Yes every setting is asked; with No only the
//! layout, page setup, device, PDF file name, save and proceed answers are asked and
//! the rest stays as the dialog holds it. The typed answers go to the Plot dialog's
//! own fields when the last prompt is answered, and the plot the dialog would send
//! runs: a printer through the dialog's commit, a PDF to the file name the prompt
//! gave, through the same path handlers the save picker feeds. No dialog opens.

use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::io::paper_catalog::PaperUnits;
use crate::ui::window::plot::{
    PlotDialogState, PlotDlgMsg, PlotFlag, OUT_DEFAULT, OUT_PDF, STYLE_NONE,
};
use glam::DVec3;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// The shade settings AutoCAD's prompt names.
const SHADE_CHOICES: [&str; 5] = [
    "As displayed",
    "legacy Wireframe",
    "legacy Hidden",
    "Visual styles",
    "Rendered",
];
/// The model-space plot areas; a paper layout adds Layout first.
const AREA_CHOICES: [&str; 4] = ["Display", "Extents", "Limits", "Window"];
/// The area that needs a window picked on screen, which the command line cannot take.
const WINDOW_AREA: &str = "Window";

/// The prompts, in AutoCAD's order.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Detailed,
    Layout,
    PageSetup,
    Device,
    Paper,
    PaperUnits,
    Orientation,
    UpsideDown,
    Area,
    Scale,
    Offset,
    PlotStyles,
    StyleTable,
    Lineweights,
    Shade,
    FileName,
    SaveChanges,
    Proceed,
}

/// The plot offset: centred, or the offsets as typed.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
enum PlotOffset {
    Center,
    At { x: String, y: String },
}

/// What the prompts were answered with. `None` is a prompt left at its default, so
/// the dialog keeps what it holds.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct PlotAnswers {
    detailed: bool,
    layout: Option<String>,
    page_setup: Option<String>,
    device: Option<String>,
    paper: Option<String>,
    paper_units: Option<String>,
    orientation: Option<String>,
    upside_down: Option<bool>,
    area: Option<String>,
    scale: Option<String>,
    offset: Option<PlotOffset>,
    plot_styles: Option<bool>,
    style_table: Option<String>,
    lineweights: Option<bool>,
    shade: Option<String>,
    file: Option<String>,
    save_changes: Option<bool>,
    proceed: Option<bool>,
}

/// The dialog's values when `-PLOT` starts: what each prompt shows in its brackets.
struct PlotDefaults {
    layout: String,
    device: String,
    paper: String,
    paper_units: String,
    orientation: String,
    upside_down: bool,
    area: String,
    scale: String,
    offset: PlotOffset,
    plot_styles: bool,
    style_table: String,
    lineweights: bool,
    shade: String,
    stem: String,
}

/// What each prompt accepts.
struct PlotChoices {
    layouts: Vec<String>,
    page_setups: Vec<String>,
    devices: Vec<String>,
    papers: Vec<String>,
    model_areas: Vec<String>,
    paper_areas: Vec<String>,
    scales: Vec<String>,
    style_tables: Vec<String>,
}

/// The `-PLOT` prompt flow.
struct PlotFlow {
    step: Step,
    choices: PlotChoices,
    defaults: PlotDefaults,
    answers: PlotAnswers,
}

impl PlotFlow {
    fn new(choices: PlotChoices, defaults: PlotDefaults) -> Self {
        Self {
            step: Step::Detailed,
            choices,
            defaults,
            answers: PlotAnswers::default(),
        }
    }

    /// The layout the answers name, or the one the drawing is on.
    fn target_layout(&self) -> &str {
        self.answers
            .layout
            .as_deref()
            .unwrap_or(&self.defaults.layout)
    }

    fn device_is_pdf(&self) -> bool {
        match &self.answers.device {
            Some(device) => device == OUT_PDF,
            None => self.defaults.device == OUT_PDF,
        }
    }

    fn plot_styles_on(&self) -> bool {
        self.answers
            .plot_styles
            .unwrap_or(self.defaults.plot_styles)
    }

    fn areas(&self) -> &[String] {
        if self.target_layout() == "Model" {
            &self.choices.model_areas
        } else {
            &self.choices.paper_areas
        }
    }

    /// The prompts this run asks, in AutoCAD's order. The answers given so far decide
    /// the rest: the detailed set, the style table, and the PDF file name.
    fn sequence(&self) -> Vec<Step> {
        let mut steps = vec![Step::Detailed, Step::Layout];
        if self.answers.detailed {
            steps.extend([
                Step::Device,
                Step::Paper,
                Step::PaperUnits,
                Step::Orientation,
                Step::UpsideDown,
                Step::Area,
                Step::Scale,
                Step::Offset,
                Step::PlotStyles,
            ]);
            if self.plot_styles_on() {
                steps.push(Step::StyleTable);
            }
            steps.extend([Step::Lineweights, Step::Shade]);
        } else {
            steps.extend([Step::PageSetup, Step::Device]);
        }
        if self.device_is_pdf() {
            steps.push(Step::FileName);
        }
        steps.extend([Step::SaveChanges, Step::Proceed]);
        steps
    }

    fn next_step(&self) -> Option<Step> {
        let steps = self.sequence();
        let at = steps.iter().position(|step| *step == self.step)?;
        steps.get(at + 1).copied()
    }

    /// The prompt's text, with the dialog's value for it in the brackets.
    fn prompt_text(&self) -> String {
        let d = &self.defaults;
        let word = |on: bool| if on { "Yes" } else { "No" };
        match self.step {
            Step::Detailed => "Detailed plot configuration? [Yes/No] <No>:".to_string(),
            Step::Layout => format!("Enter a layout name or [?] <{}>:", d.layout),
            Step::PageSetup => "Enter a page setup name <>:".to_string(),
            Step::Device => format!("Enter an output device name or [?] <{}>:", d.device),
            Step::Paper => format!("Enter paper size or [?] <{}>:", d.paper),
            Step::PaperUnits => format!("Enter paper units [Inches/Millimeters] <{}>:", d.paper_units),
            Step::Orientation => format!(
                "Enter drawing orientation [Portrait/Landscape] <{}>:",
                d.orientation
            ),
            Step::UpsideDown => format!("Plot upside down? [Yes/No] <{}>:", word(d.upside_down)),
            Step::Area => format!(
                "Enter plot area [Display/Extents/Limits/View/Window] <{}>:",
                d.area
            ),
            Step::Scale => format!(
                "Enter plot scale (Plotted Inches=Drawing Units) or [Fit] <{}>:",
                d.scale
            ),
            Step::Offset => format!(
                "Enter plot offset (x,y) or [Center] <{}>:",
                offset_text(&d.offset)
            ),
            Step::PlotStyles => format!(
                "Plot with plot styles? [Yes/No] <{}>:",
                word(d.plot_styles)
            ),
            Step::StyleTable => format!(
                "Enter plot style table name or [?] (enter . for none) <{}>:",
                d.style_table
            ),
            Step::Lineweights => format!(
                "Plot with lineweights? [Yes/No] <{}>:",
                word(d.lineweights)
            ),
            Step::Shade => format!(
                "Enter shade plot setting [As displayed/legacy Wireframe/legacy Hidden/Visual styles/Rendered] <{}>:",
                shade_word(&d.shade)
            ),
            Step::FileName => format!(
                "Enter file name <{}>:",
                default_file_name(&d.stem, self.target_layout())
            ),
            Step::SaveChanges => "Save changes to page setup [Yes/No]? <N>:".to_string(),
            Step::Proceed => "Proceed with plot [Yes/No] <Y>:".to_string(),
        }
    }

    /// The choices the current prompt lists for `?`.
    fn choice_list(&self) -> Vec<String> {
        let c = &self.choices;
        let words =
            |list: &[&str]| -> Vec<String> { list.iter().map(|word| word.to_string()).collect() };
        match self.step {
            Step::Detailed
            | Step::UpsideDown
            | Step::PlotStyles
            | Step::Lineweights
            | Step::SaveChanges
            | Step::Proceed => words(&["Yes", "No"]),
            Step::Layout => c.layouts.clone(),
            Step::PageSetup => c.page_setups.clone(),
            Step::Device => c.devices.clone(),
            Step::Paper => c.papers.clone(),
            Step::PaperUnits => words(&["Inches", "Millimeters"]),
            Step::Orientation => words(&["Portrait", "Landscape"]),
            Step::Area => self.areas().to_vec(),
            Step::Scale => c.scales.clone(),
            Step::Offset => words(&["Center", "x,y"]),
            Step::StyleTable => c.style_tables.clone(),
            Step::Shade => words(&SHADE_CHOICES),
            Step::FileName => vec!["a file name; .pdf is added".to_string()],
        }
    }

    /// Takes the typed answer for the current prompt. A blank answer is the prompt's
    /// default and is left for the dialog to keep. An answer that is refused is an
    /// error, and the prompt asks again.
    fn store(&mut self, text: &str) -> Result<(), String> {
        match self.step {
            Step::Detailed => self.answers.detailed = yes_no(text, false)?,
            Step::Layout => {
                self.answers.layout = optional(text, &self.choices.layouts, "Layout")?;
            }
            Step::PageSetup => {
                self.answers.page_setup = optional(text, &self.choices.page_setups, "Page setup")?;
            }
            Step::Device => {
                let text = if text.eq_ignore_ascii_case("DWG To PDF.pc3") {
                    "PDF"
                } else {
                    text
                };
                if text.eq_ignore_ascii_case("None") {
                    return Err(crate::t!("Can not use None device for plotting.").into_owned());
                }
                self.answers.device = if text.eq_ignore_ascii_case("PDF") {
                    Some(OUT_PDF.to_string())
                } else {
                    optional(text, &self.choices.devices, "Output device")?
                };
            }
            Step::Paper => {
                self.answers.paper = paper_answer(text, &self.choices.papers)?;
            }
            Step::PaperUnits => {
                self.answers.paper_units =
                    optional(text, &["Inches", "Millimeters"], "Paper units")?;
            }
            Step::Orientation => {
                self.answers.orientation =
                    optional(text, &["Portrait", "Landscape"], "Orientation")?;
            }
            Step::UpsideDown => {
                self.answers.upside_down = Some(yes_no(text, self.defaults.upside_down)?);
            }
            Step::Area => {
                let area = optional(text, self.areas(), "Plot area")?;
                if area.as_deref() == Some(WINDOW_AREA) {
                    return Err(crate::t!(
                        "PLOT: the Window area needs a window picked on screen. Choose it in the Plot dialog."
                    )
                    .into_owned());
                }
                self.answers.area = area;
            }
            Step::Scale => {
                self.answers.scale = optional(text, &self.choices.scales, "Plot scale")?;
            }
            Step::Offset => self.answers.offset = offset_answer(text)?,
            Step::PlotStyles => {
                self.answers.plot_styles = Some(yes_no(text, self.defaults.plot_styles)?);
            }
            Step::StyleTable => {
                let table = match text {
                    "" => {
                        if self.defaults.style_table.is_empty() {
                            return Err(crate::t!("Type a plot style table name, or . for none.")
                                .into_owned());
                        }
                        self.defaults.style_table.clone()
                    }
                    "." => STYLE_NONE.to_string(),
                    _ => pick(&self.choices.style_tables, text)
                        .ok_or_else(|| refused("Plot style table", text))?,
                };
                self.answers.style_table = Some(table);
            }
            Step::Lineweights => {
                self.answers.lineweights = Some(yes_no(text, self.defaults.lineweights)?);
            }
            Step::Shade => {
                let shade = if text.is_empty() {
                    self.defaults.shade.clone()
                } else {
                    let choice =
                        pick(&SHADE_CHOICES, text).ok_or_else(|| refused("Shade plot", text))?;
                    dialog_shade(&choice)?
                };
                self.answers.shade = Some(shade);
            }
            Step::FileName => {
                self.answers.file = (!text.is_empty()).then(|| text.to_string());
            }
            Step::SaveChanges => self.answers.save_changes = Some(yes_no(text, false)?),
            Step::Proceed => self.answers.proceed = Some(yes_no(text, true)?),
        }
        Ok(())
    }

    /// Takes a typed answer and moves to the next prompt. After the last one the flow
    /// ends with the inline `PLOT RUN` form, which carries every answer to the plot.
    fn answer(&mut self, text: &str) -> CmdResult {
        let text = text.trim();
        if text == "?" {
            let list = self.choice_list().join(", ");
            return CmdResult::ReportMeasurement(crate::tf!("Choices: {}", list).into_owned());
        }
        if let Err(message) = self.store(text) {
            return CmdResult::ReportError(message);
        }
        match self.next_step() {
            Some(next) => {
                self.step = next;
                CmdResult::NeedPoint
            }
            None => CmdResult::Dispatch(format!(
                "PLOT RUN {}",
                serde_json::to_string(&self.answers).unwrap_or_default()
            )),
        }
    }
}

/// A yes or no answer; blank is the default.
fn yes_no(text: &str, default: bool) -> Result<bool, String> {
    match text.to_ascii_uppercase().as_str() {
        "" => Ok(default),
        "Y" | "YES" => Ok(true),
        "N" | "NO" => Ok(false),
        _ => Err(crate::t!("Yes or No, please.").into_owned()),
    }
}

/// The choice a typed answer names: the one it matches exactly, or the only one it
/// starts. Case does not matter.
fn pick<S: AsRef<str>>(choices: &[S], text: &str) -> Option<String> {
    let typed = text.to_ascii_lowercase();
    if let Some(exact) = choices
        .iter()
        .find(|choice| choice.as_ref().eq_ignore_ascii_case(&typed))
    {
        return Some(exact.as_ref().to_string());
    }
    let mut starting = choices
        .iter()
        .filter(|choice| choice.as_ref().to_ascii_lowercase().starts_with(&typed));
    let first = starting.next()?;
    starting
        .next()
        .is_none()
        .then(|| first.as_ref().to_string())
}

/// A typed answer that names one of the choices; blank keeps the default.
fn optional<S: AsRef<str>>(
    text: &str,
    choices: &[S],
    what: &str,
) -> Result<Option<String>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    pick(choices, text)
        .map(Some)
        .ok_or_else(|| refused(what, text))
}

/// A paper size: the catalogue name, or its label with spaces for underscores.
fn paper_answer(text: &str, papers: &[String]) -> Result<Option<String>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    pick(papers, text)
        .or_else(|| pick(papers, &text.replace(' ', "_")))
        .map(Some)
        .ok_or_else(|| refused("Paper size", text))
}

/// `Center`, or two numbers `x,y`.
fn offset_answer(text: &str) -> Result<Option<PlotOffset>, String> {
    if text.is_empty() {
        return Ok(None);
    }
    if text.eq_ignore_ascii_case("Center") || text.eq_ignore_ascii_case("C") {
        return Ok(Some(PlotOffset::Center));
    }
    let refusal = || crate::t!("Plot offset is x,y or Center.").into_owned();
    let Some((x, y)) = text.split_once(',') else {
        return Err(refusal());
    };
    let finite = |value: &str| {
        value
            .trim()
            .parse::<f64>()
            .is_ok_and(|value| value.is_finite())
    };
    if !finite(x) || !finite(y) {
        return Err(refusal());
    }
    Ok(Some(PlotOffset::At {
        x: x.trim().to_string(),
        y: y.trim().to_string(),
    }))
}

fn offset_text(offset: &PlotOffset) -> String {
    match offset {
        PlotOffset::Center => "Center".to_string(),
        PlotOffset::At { x, y } => format!("{x},{y}"),
    }
}

/// The dialog's word for a shade setting: the prompt's word for the wireframe and
/// hidden modes, and the dialog's own name for the rest.
fn shade_word(dialog: &str) -> String {
    match dialog {
        "2D Wireframe" | "3D Wireframe" => "legacy Wireframe".to_string(),
        "Hidden Line" => "legacy Hidden".to_string(),
        other => other.to_string(),
    }
}

/// The dialog's shade value for a chosen setting. The visual styles are not available
/// yet, as MVIEW's shade prompt says.
fn dialog_shade(choice: &str) -> Result<String, String> {
    match choice {
        "As displayed" => Ok("As displayed".to_string()),
        "legacy Wireframe" => Ok("2D Wireframe".to_string()),
        "legacy Hidden" => Ok("Hidden Line".to_string()),
        _ => Err(
            crate::t!("PLOT Shade plot: Visual styles and Rendered are not available yet.")
                .into_owned(),
        ),
    }
}

fn default_file_name(stem: &str, layout: &str) -> String {
    format!("{stem}-{layout}.pdf")
}

/// The PDF file a typed name names: `.pdf` is added, and a relative name is kept in
/// the drawing's folder.
fn pdf_file_path(name: &str, drawing_dir: Option<&Path>) -> PathBuf {
    let name = name.trim();
    let name = if name.to_ascii_lowercase().ends_with(".pdf") {
        name.to_string()
    } else {
        format!("{name}.pdf")
    };
    let path = PathBuf::from(name);
    match drawing_dir {
        Some(dir) if path.is_relative() => dir.join(path),
        _ => path,
    }
}

fn refused(what: &str, text: &str) -> String {
    crate::tf!(
        "PLOT: {what} \"{text}\" is not one of the choices. Type ? for the list.",
        what = what,
        text = text
    )
    .into_owned()
}

impl CadCommand for PlotFlow {
    fn name(&self) -> &'static str {
        "PLOT"
    }

    fn prompt(&self) -> String {
        format!("PLOT  {}", self.prompt_text())
    }

    fn input_kind(&self) -> InputKind {
        // Layout, device and file names may hold spaces, so a prompt takes the line whole.
        InputKind::FreeText
    }

    fn options(&self) -> Vec<CmdOption> {
        vec![CmdOption::new("?", "?")]
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.answer("")
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(self.answer(text))
    }
}

impl OpenCADStudio {
    /// The drawing's file stem (Drawing1 when it has none) and its folder.
    fn drawing_stem_and_dir(&self) -> (String, Option<PathBuf>) {
        let path = self.tabs[self.active_tab].current_path.as_deref();
        let stem = path
            .and_then(|path| path.file_stem())
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Drawing1".to_string());
        let dir = path.and_then(|path| path.parent()).map(Path::to_path_buf);
        (stem, dir)
    }

    /// `-PLOT`: the dialog's values are loaded, and the prompts ask for the answers in
    /// its place. The dialog does not open.
    pub(super) fn start_plot_form(&mut self, name: &str, args: &str) -> Task<Message> {
        let i = self.active_tab;
        let loaded = self.on_plot_dialog_open();
        self.active_modal = None;
        self.reset_modal_geometry();
        let layout = self.tabs[i].scene.current_layout.clone();
        let layouts = self.tabs[i].scene.layout_names();
        let (stem, _) = self.drawing_stem_and_dir();
        let d = &self.plot_dialog;
        let mut model_areas: Vec<String> =
            AREA_CHOICES.iter().map(|area| area.to_string()).collect();
        model_areas.extend(d.plot_views.iter().map(|view| format!("View: {view}")));
        let mut paper_areas = vec!["Layout".to_string()];
        paper_areas.extend(model_areas.iter().cloned());
        let mut devices = vec![OUT_DEFAULT.to_string()];
        devices.extend(d.printers.iter().cloned());
        devices.push(OUT_PDF.to_string());
        let mut scales = vec!["Fit".to_string()];
        scales.extend(d.scales.iter().map(|(scale, _)| scale.clone()));
        let choices = PlotChoices {
            layouts,
            page_setups: d.page_setups.clone(),
            devices,
            papers: crate::io::paper_catalog::catalog()
                .iter()
                .map(|paper| paper.canonical.to_string())
                .collect(),
            model_areas,
            paper_areas,
            scales,
            style_tables: d.plot_styles.clone(),
        };
        let defaults = PlotDefaults {
            layout,
            device: if d.to_file {
                OUT_PDF.to_string()
            } else {
                d.printer.clone().unwrap_or_else(|| OUT_DEFAULT.to_string())
            },
            paper: d.paper.clone(),
            paper_units: match d.paper_units {
                PaperUnits::Inches => "Inches",
                PaperUnits::Millimeters => "Millimeters",
            }
            .to_string(),
            orientation: d.orientation.clone(),
            upside_down: d.upside_down,
            area: d.area.clone(),
            scale: if d.fit_to_paper {
                "Fit".to_string()
            } else {
                d.scale.clone()
            },
            offset: if d.center {
                PlotOffset::Center
            } else {
                PlotOffset::At {
                    x: d.offset_x.clone(),
                    y: d.offset_y.clone(),
                }
            },
            plot_styles: d.apply_plot_styles,
            style_table: d.style_name.clone(),
            lineweights: d.lineweights,
            shade: d.shade.clone(),
            stem,
        };
        let flow = PlotFlow::new(choices, defaults);
        Task::batch([loaded, self.begin_dash_flow(Box::new(flow), name, args)])
    }

    /// `PLOT RUN <answers>`: the flow's last step. The typed answers go to the dialog's
    /// fields, the save and proceed answers are honoured, and the plot runs.
    pub(super) fn run_plot_flow(&mut self, args: &str) -> Task<Message> {
        let Ok(answers) = serde_json::from_str::<PlotAnswers>(args) else {
            self.command_line
                .push_error(crate::t!("PLOT: the answers could not be read.").as_ref());
            return Task::none();
        };
        let i = self.active_tab;
        let (stem, drawing_dir) = self.drawing_stem_and_dir();
        let current = self.tabs[i].scene.current_layout.clone();
        let layout = answers.layout.clone().unwrap_or_else(|| current.clone());
        let mut tasks = Vec::new();
        if !layout.eq_ignore_ascii_case(&current) {
            tasks.push(self.on_layout_switch(layout.clone()));
        }
        if let Some(name) = answers.page_setup.clone() {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::SelectSetup(name)));
        }
        if let Some(device) = answers.device.clone() {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Printer(device)));
        }
        if answers.detailed {
            self.apply_detailed_answers(&answers, &mut tasks);
        }
        if answers.save_changes.unwrap_or(false) {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::SetCurrent));
        }
        if !answers.proceed.unwrap_or(true) {
            self.command_line.push_info(crate::t!("*Cancel*").as_ref());
            return Task::batch(tasks);
        }
        if self.plot_dialog.to_file {
            let file = answers
                .file
                .clone()
                .unwrap_or_else(|| default_file_name(&stem, &layout));
            let path = pdf_file_path(&file, drawing_dir.as_deref());
            if let Some(message) = self.plot_dialog_refusal() {
                self.command_line.push_error(&message);
                return Task::batch(tasks);
            }
            self.save_config();
            self.stamp_plot_fields();
            tasks.push(if self.plot_dialog.area == "Layout" {
                Task::done(Message::PlotExportPath(Some(path)))
            } else {
                Task::done(Message::PlotWindowExportPath(Some(path)))
            });
            return Task::batch(tasks);
        }
        tasks.push(self.on_plot_dlg(PlotDlgMsg::Commit));
        Task::batch(tasks)
    }

    /// Sets the dialog's fields to the detailed answers that were typed.
    fn apply_detailed_answers(&mut self, a: &PlotAnswers, tasks: &mut Vec<Task<Message>>) {
        if let Some(paper) = &a.paper {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Paper(paper.clone())));
        }
        if let Some(units) = &a.paper_units {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::PaperUnits(units.clone())));
        }
        if let Some(orientation) = &a.orientation {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Orientation(orientation.clone())));
        }
        if let Some(on) = a.upside_down {
            self.set_plot_flag(PlotFlag::UpsideDown, on, tasks);
        }
        if let Some(area) = &a.area {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Area(area.clone())));
        }
        if let Some(scale) = &a.scale {
            let fit = scale == "Fit";
            self.set_plot_flag(PlotFlag::FitToPaper, fit, tasks);
            if !fit {
                tasks.push(self.on_plot_dlg(PlotDlgMsg::Scale(scale.clone())));
            }
        }
        match &a.offset {
            Some(PlotOffset::Center) => self.set_plot_flag(PlotFlag::Center, true, tasks),
            Some(PlotOffset::At { x, y }) => {
                self.set_plot_flag(PlotFlag::Center, false, tasks);
                tasks.push(self.on_plot_dlg(PlotDlgMsg::OffsetX(x.clone())));
                tasks.push(self.on_plot_dlg(PlotDlgMsg::OffsetY(y.clone())));
            }
            None => {}
        }
        if a.plot_styles == Some(false) {
            self.set_plot_flag(PlotFlag::PlotStyles, false, tasks);
        }
        if let Some(table) = &a.style_table {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Style(table.clone())));
        }
        if let Some(on) = a.lineweights {
            self.set_plot_flag(PlotFlag::Lineweights, on, tasks);
        }
        if let Some(shade) = &a.shade {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Shade(shade.clone())));
        }
    }

    /// Sets one of the dialog's checkboxes. Its message toggles, so it is sent only when
    /// the box is not already in the answered state.
    fn set_plot_flag(&mut self, flag: PlotFlag, on: bool, tasks: &mut Vec<Task<Message>>) {
        let d: &PlotDialogState = &self.plot_dialog;
        let now = match flag {
            PlotFlag::UpsideDown => d.upside_down,
            PlotFlag::Lineweights => d.lineweights,
            PlotFlag::FitToPaper => d.fit_to_paper,
            PlotFlag::Center => d.center,
            PlotFlag::PlotStyles => d.apply_plot_styles,
            _ => return,
        };
        if now != on {
            tasks.push(self.on_plot_dlg(PlotDlgMsg::Flag(flag)));
        }
    }
}

#[cfg(test)]
mod dash_plot_tests {
    use crate::app::{Message, OpenCADStudio};

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        // A plot needs something to plot; the line is the only entity in the drawing.
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(codec::EntityType::Line(codec::entities::Line::from_points(
                codec::types::Vector3::new(0.0, 0.0, 0.0),
                codec::types::Vector3::new(100.0, 50.0, 0.0),
            )));
        app
    }

    /// Starts `-PLOT` and keeps the plot to a file the test can read: a background
    /// plot would finish on a worker thread.
    fn start_plot(app: &mut OpenCADStudio) {
        let task = app.dispatch_command("-PLOT");
        app.drive_headless_task(task).unwrap();
        app.plot_dialog.background = false;
    }

    fn history(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
    }

    /// One typed answer, as the command line submits it; what the answer starts is
    /// driven to completion.
    fn answer(app: &mut OpenCADStudio, line: &str) {
        let _ = app.update(Message::CommandInput(line.to_string()));
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
    }

    /// The text of each prompt in order, each with the answer it is given.
    fn run_answers(app: &mut OpenCADStudio, asked: &[(&str, &str)]) {
        for (expected, line) in asked {
            let shown = prompt(app).unwrap_or_else(|| panic!("no prompt for {expected}"));
            assert!(
                shown.starts_with(&format!("PLOT  {expected}")),
                "expected {expected}, got {shown}"
            );
            answer(app, line);
        }
    }

    /// The detailed prompts, in AutoCAD's order, through a PDF file name.
    #[test]
    fn detailed_plot_asks_autocads_prompts_and_writes_the_pdf_it_names() {
        let mut app = fresh_app();
        let path = std::env::temp_dir().join(format!("cd1016-detailed-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&path);
        start_plot(&mut app);
        let file = path.to_string_lossy().into_owned();
        run_answers(
            &mut app,
            &[
                ("Detailed plot configuration? [Yes/No]", "Yes"),
                ("Enter a layout name or [?]", ""),
                ("Enter an output device name or [?]", "PDF"),
                ("Enter paper size or [?]", ""),
                ("Enter paper units [Inches/Millimeters]", ""),
                (
                    "Enter drawing orientation [Portrait/Landscape]",
                    "Landscape",
                ),
                ("Plot upside down? [Yes/No]", ""),
                (
                    "Enter plot area [Display/Extents/Limits/View/Window]",
                    "Extents",
                ),
                (
                    "Enter plot scale (Plotted Inches=Drawing Units) or [Fit]",
                    "Fit",
                ),
                ("Enter plot offset (x,y) or [Center]", ""),
                ("Plot with plot styles? [Yes/No]", "No"),
                ("Plot with lineweights? [Yes/No]", ""),
                ("Enter shade plot setting", ""),
                ("Enter file name", file.as_str()),
                ("Save changes to page setup [Yes/No]?", ""),
                ("Proceed with plot [Yes/No]", ""),
            ],
        );
        assert!(prompt(&app).is_none(), "the flow ended: {}", history(&app));
        assert_eq!(app.plot_dialog.orientation, "Landscape");
        let bytes = std::fs::read(&path).expect("the PDF was written");
        assert!(bytes.starts_with(b"%PDF"));
        let _ = std::fs::remove_file(&path);
    }

    /// The short prompts: the page setup is asked, and a No at proceed plots nothing.
    #[test]
    fn quick_plot_asks_the_short_prompts_and_a_no_at_proceed_plots_nothing() {
        let mut app = fresh_app();
        let path = std::env::temp_dir().join(format!("cd1016-quick-{}.pdf", std::process::id()));
        let _ = std::fs::remove_file(&path);
        start_plot(&mut app);
        let file = path.to_string_lossy().into_owned();
        run_answers(
            &mut app,
            &[
                ("Detailed plot configuration? [Yes/No]", "No"),
                ("Enter a layout name or [?]", ""),
                ("Enter a page setup name <>:", ""),
                ("Enter an output device name or [?]", "PDF"),
                ("Enter file name", file.as_str()),
                ("Save changes to page setup [Yes/No]?", ""),
                ("Proceed with plot [Yes/No]", "No"),
            ],
        );
        assert!(prompt(&app).is_none(), "the flow ended: {}", history(&app));
        assert!(history(&app).contains("*Cancel*"), "{}", history(&app));
        assert!(!path.exists(), "no PDF was written");
    }

    /// `None` is refused by name with the prompt asked again.
    #[test]
    fn none_device_is_refused_and_the_prompt_asks_again() {
        let mut app = fresh_app();
        start_plot(&mut app);
        run_answers(
            &mut app,
            &[
                ("Detailed plot configuration? [Yes/No]", "Yes"),
                ("Enter a layout name or [?]", ""),
            ],
        );
        answer(&mut app, "None");
        assert!(
            history(&app).contains("Can not use None device for plotting."),
            "{}",
            history(&app)
        );
        assert!(
            prompt(&app).is_some_and(|p| p.starts_with("PLOT  Enter an output device name or [?]")),
            "the device prompt is asked again"
        );
    }

    /// A Yes or No prompt refuses any other answer and asks again.
    #[test]
    fn a_yes_or_no_prompt_refuses_other_answers() {
        let mut app = fresh_app();
        start_plot(&mut app);
        answer(&mut app, "MAYBE");
        assert!(
            history(&app).contains("Yes or No, please."),
            "{}",
            history(&app)
        );
        assert!(
            prompt(&app).is_some_and(|p| p.starts_with("PLOT  Detailed plot configuration?")),
            "the detailed prompt is asked again"
        );
    }

    /// The Window area needs a picked window, which the command line does not take.
    #[test]
    fn window_area_is_refused_on_the_command_line() {
        let mut app = fresh_app();
        start_plot(&mut app);
        run_answers(
            &mut app,
            &[
                ("Detailed plot configuration? [Yes/No]", "Yes"),
                ("Enter a layout name or [?]", ""),
                ("Enter an output device name or [?]", ""),
                ("Enter paper size or [?]", ""),
                ("Enter paper units [Inches/Millimeters]", ""),
                ("Enter drawing orientation [Portrait/Landscape]", ""),
                ("Plot upside down? [Yes/No]", ""),
            ],
        );
        answer(&mut app, "Window");
        assert!(
            history(&app).contains("needs a window picked on screen"),
            "{}",
            history(&app)
        );
        assert!(
            prompt(&app).is_some_and(|p| p.starts_with("PLOT  Enter plot area")),
            "the area prompt is asked again"
        );
    }
}
