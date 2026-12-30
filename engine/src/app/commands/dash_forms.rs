//! The command-line (dash) forms of the dialog commands. `-STYLE`, `-DIMSTYLE`,
//! `-UNITS` and `-OSNAP` run AutoCAD's prompt flows instead of opening their
//! dialogs. Each flow takes its answers one prompt at a time and finishes by
//! running an inline form of the same command (`STYLE DEFINE`, `DIMSTYLE SAVE`,
//! `UNITS SET`) or the system variable it sets (`SETVAR OSMODE`), so the change
//! is made by the code those forms already use. This module holds the dispatch,
//! the shared answer helpers and the `-STYLE` flow; the other flows live in
//! `dash_dimstyle`, `dash_units` and `dash_osnap`.

use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use codec::tables::TextStyle;
use glam::DVec3;

/// Yes or No for a flow answer; an empty answer keeps `default`.
pub(super) fn yes_no_answer(answer: &str, default: bool) -> Option<bool> {
    match answer.to_ascii_uppercase().as_str() {
        "" => Some(default),
        "Y" | "YES" => Some(true),
        "N" | "NO" => Some(false),
        _ => None,
    }
}

pub(super) fn number_text(value: f64) -> String {
    format!("{value}")
}

impl OpenCADStudio {
    /// `-NAME args` for a dialog command runs its command-line form. `None` for
    /// any other name, which the caller runs as before.
    pub(super) fn start_dash_form(&mut self, name: &str, args: &str) -> Option<Task<Message>> {
        match name {
            "STYLE" => {
                let doc = &self.tabs[self.active_tab].scene.document;
                let flow = TextStyleFlow::new(
                    doc.text_styles.iter().cloned().collect(),
                    doc.header.current_text_style_name.clone(),
                );
                Some(self.begin_dash_flow(Box::new(flow), name, args))
            }
            "DIMSTYLE" => Some(self.start_dim_style_form(name, args)),
            // -XBIND: the symbol type and name prompts (see dash_xbind).
            "XBIND" => Some(self.start_xbind_form(name, args)),
            // -GROUP: the option prompt of the command-line group flow.
            "GROUP" => {
                use crate::modules::draw::groups::{group_infos, group_option::GroupOptionCommand};
                let flow = GroupOptionCommand::new(group_infos(&self.tabs[self.active_tab].scene));
                Some(self.begin_dash_flow(Box::new(flow), name, args))
            }
            "UNITS" => Some(self.start_units_form(name, args)),
            "OSNAP" => Some(self.start_osnap_form(name, args)),
            // -VPORTS in a paper layout: the command-line configuration prompt (VPORTS
            // alone opens the Viewports dialog). Model space keeps its own prompt.
            "VPORTS"
                if args.is_empty()
                    && self.tabs[self.active_tab].scene.current_layout != "Model" =>
            {
                self.start_vports_prompt();
                Some(Task::none())
            }
            // -PLOT asks its prompts in place of the dialog (see dash_plot).
            "PLOT" => Some(self.start_plot_form(name, args)),
            _ => None,
        }
    }

    /// Installs a command-line flow: its first prompt and chips, then the args
    /// fed to it one token at a time as typed answers.
    pub(super) fn begin_dash_flow(
        &mut self,
        flow: Box<dyn CadCommand>,
        name: &str,
        args: &str,
    ) -> Task<Message> {
        let i = self.active_tab;
        self.command_line.push_info(&flow.prompt());
        self.command_line.set_step_options(flow.options());
        self.tabs[i].active_cmd = Some(flow);
        let mut task = self.finish_dispatch(name);
        let tokens: Vec<&str> = args.split_whitespace().collect();
        for (index, token) in tokens.iter().enumerate() {
            if self.tabs[i].active_cmd.is_none() {
                // The flow finished on an earlier word: the rest is not read by
                // anything, so it is recorded as unconsumed (CD1-022).
                self.command_line.unconsumed =
                    tokens[index..].iter().map(|token| token.to_string()).collect();
                break;
            }
            task = Task::batch([task, self.feed_active_cmd(token)]);
        }
        task
    }

    /// `STYLE DEFINE <name> <font> <height> <width> <oblique> <backwards> <upside>`:
    /// the `-STYLE` flow's last step. Creates the style or sets it, makes it the
    /// current text style, and leaves every other field of an existing style.
    pub(super) fn define_text_style(&mut self, i: usize, args: &str) {
        let Some(words) = crate::command::split_quoted_words(args) else {
            self.command_line
                .push_error(crate::t!("STYLE: a quoted name needs a closing quote.").as_ref());
            return;
        };
        let [name, font, height, width, oblique, backwards, upside] = words.as_slice() else {
            self.command_line.push_error(
                crate::t!("Usage: STYLE DEFINE <name> <font> <height> <width> <oblique> <backwards 0|1> <upside 0|1>")
                    .as_ref(),
            );
            return;
        };
        let (Ok(height), Ok(width), Ok(oblique)) = (
            height.parse::<f64>(),
            width.parse::<f64>(),
            oblique.parse::<f64>(),
        ) else {
            self.command_line
                .push_error(crate::t!("STYLE: height, width and oblique must be numbers.").as_ref());
            return;
        };
        let backward = backwards.as_str() == "1";
        let upside_down = upside.as_str() == "1";
        if !height.is_finite()
            || height < 0.0
            || !(0.01..=100.0).contains(&width)
            || !(-85.0..=85.0).contains(&oblique)
        {
            self.command_line.push_error(
                crate::t!("STYLE: height 0 or more, width factor 0.01 to 100, oblique angle -85 to 85.")
                    .as_ref(),
            );
            return;
        }
        let undo = self.begin_text_style_undo(i, "STYLE", std::slice::from_ref(name));
        let doc = &mut self.tabs[i].scene.document;
        if let Some(style) = doc.text_styles.get_mut(name) {
            style.font_file = font.clone();
            style.height = height;
            style.width_factor = width;
            style.oblique_angle = oblique.to_radians();
            style.flags.backward = backward;
            style.flags.upside_down = upside_down;
        } else {
            let mut style = TextStyle::new(name.clone());
            // A table entry under the null handle is refused by AutoCAD's DXF reader.
            style.handle = doc.allocate_handle();
            style.font_file = font.clone();
            style.height = height;
            style.width_factor = width;
            style.oblique_angle = oblique.to_radians();
            style.flags.backward = backward;
            style.flags.upside_down = upside_down;
            if let Err(message) = doc.text_styles.add(style) {
                self.command_line.push_error(&message);
                return;
            }
        }
        // The style was just created or updated, so it is found and made current here.
        let _ = self.set_current_text_style(i, name);
        self.tabs[i].scene.invalidate_text_style_dependencies(name);
        self.tabs[i].dirty = true;
        self.commit_text_style_undo(i, undo);
        self.command_line
            .push_output(&format!("STYLE: \"{name}\" is now the current text style."));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StyleStep {
    Name,
    Font,
    Height,
    Width,
    Oblique,
    Backwards,
    UpsideDown,
}

/// `-STYLE`: AutoCAD's text style prompts, in order: name, font, height, width
/// factor, obliquing angle, backwards, upside-down. The style it names is made
/// current.
struct TextStyleFlow {
    step: StyleStep,
    styles: Vec<TextStyle>,
    current: String,
    name: String,
    font: String,
    height: f64,
    width_factor: f64,
    oblique_deg: f64,
    backwards: bool,
    upside_down: bool,
}

impl TextStyleFlow {
    fn new(styles: Vec<TextStyle>, current: String) -> Self {
        let mut flow = Self {
            step: StyleStep::Name,
            styles,
            name: current.clone(),
            current,
            font: "txt".to_string(),
            height: 0.0,
            width_factor: 1.0,
            oblique_deg: 0.0,
            backwards: false,
            upside_down: false,
        };
        flow.load_defaults();
        flow
    }

    /// The answers a prompt offers by default: the named style's values when it
    /// exists, otherwise a new style's.
    fn load_defaults(&mut self) {
        match self
            .styles
            .iter()
            .find(|style| style.name.eq_ignore_ascii_case(&self.name))
        {
            Some(style) => {
                self.name = style.name.clone();
                self.font = if style.font_file.is_empty() {
                    "txt".to_string()
                } else {
                    style.font_file.clone()
                };
                self.height = style.height;
                self.width_factor = style.width_factor;
                self.oblique_deg = style.oblique_angle.to_degrees();
                self.backwards = style.flags.backward;
                self.upside_down = style.flags.upside_down;
            }
            None => {
                self.font = "txt".to_string();
                self.height = 0.0;
                self.width_factor = 1.0;
                self.oblique_deg = 0.0;
                self.backwards = false;
                self.upside_down = false;
            }
        }
    }

    fn answer(&mut self, text: &str) -> CmdResult {
        let answer = text.trim();
        match self.step {
            StyleStep::Name => {
                if answer == "?" {
                    return CmdResult::Dispatch("STYLE LIST".to_string());
                }
                let name = if answer.is_empty() {
                    self.current.clone()
                } else {
                    answer.to_string()
                };
                if name.contains('"') {
                    return CmdResult::ReportError(
                        crate::t!("STYLE: a style name cannot contain a double quote.").into_owned(),
                    );
                }
                self.name = name;
                self.load_defaults();
                self.step = StyleStep::Font;
            }
            StyleStep::Font => {
                if !answer.is_empty() {
                    self.font = answer.to_string();
                }
                self.step = StyleStep::Height;
            }
            StyleStep::Height => {
                if !answer.is_empty() {
                    match crate::entities::common::parse_typed_length(answer) {
                        Some(value) if value.is_finite() && value >= 0.0 => self.height = value,
                        _ => {
                            return CmdResult::ReportError(
                                crate::t!("STYLE: text height must be 0 or more.").into_owned(),
                            )
                        }
                    }
                }
                self.step = StyleStep::Width;
            }
            StyleStep::Width => {
                if !answer.is_empty() {
                    match answer.parse::<f64>() {
                        Ok(value) if (0.01..=100.0).contains(&value) => self.width_factor = value,
                        _ => {
                            return CmdResult::ReportError(
                                crate::t!("STYLE: width factor must be from 0.01 to 100.").into_owned(),
                            )
                        }
                    }
                }
                self.step = StyleStep::Oblique;
            }
            StyleStep::Oblique => {
                if !answer.is_empty() {
                    match answer.parse::<f64>() {
                        Ok(value) if (-85.0..=85.0).contains(&value) => self.oblique_deg = value,
                        _ => {
                            return CmdResult::ReportError(
                                crate::t!("STYLE: obliquing angle must be from -85 to 85 degrees.").into_owned(),
                            )
                        }
                    }
                }
                self.step = StyleStep::Backwards;
            }
            StyleStep::Backwards => {
                match yes_no_answer(answer, self.backwards) {
                    Some(value) => self.backwards = value,
                    None => {
                        return CmdResult::ReportError(
                            crate::t!("STYLE: answer Yes or No.").into_owned(),
                        )
                    }
                }
                self.step = StyleStep::UpsideDown;
            }
            StyleStep::UpsideDown => {
                match yes_no_answer(answer, self.upside_down) {
                    Some(value) => self.upside_down = value,
                    None => {
                        return CmdResult::ReportError(
                            crate::t!("STYLE: answer Yes or No.").into_owned(),
                        )
                    }
                }
                return CmdResult::Dispatch(format!(
                    "STYLE DEFINE {} {} {} {} {} {} {}",
                    crate::command::quote_name(&self.name),
                    crate::command::quote_name(&self.font),
                    number_text(self.height),
                    number_text(self.width_factor),
                    number_text(self.oblique_deg),
                    u8::from(self.backwards),
                    u8::from(self.upside_down),
                ));
            }
        }
        CmdResult::NeedPoint
    }
}

impl CadCommand for TextStyleFlow {
    fn name(&self) -> &'static str {
        "STYLE"
    }

    fn prompt(&self) -> String {
        match self.step {
            StyleStep::Name => format!(
                "STYLE  Enter name of text style or [?] <{}>:",
                self.current
            ),
            StyleStep::Font => format!("STYLE  Font name or font file <{}>:", self.font),
            StyleStep::Height => format!(
                "STYLE  Text height, 0 for variable height <{}>:",
                number_text(self.height)
            ),
            StyleStep::Width => format!("STYLE  Width factor <{}>:", number_text(self.width_factor)),
            StyleStep::Oblique => format!(
                "STYLE  Obliquing angle in degrees <{}>:",
                number_text(self.oblique_deg)
            ),
            StyleStep::Backwards => format!(
                "STYLE  Display text backwards? [Yes/No] <{}>:",
                if self.backwards { "Yes" } else { "No" }
            ),
            StyleStep::UpsideDown => format!(
                "STYLE  Display text upside-down? [Yes/No] <{}>:",
                if self.upside_down { "Yes" } else { "No" }
            ),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            StyleStep::Name | StyleStep::Font => InputKind::FreeText,
            _ => InputKind::SingleToken,
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            StyleStep::Backwards | StyleStep::UpsideDown => {
                vec![CmdOption::new("Yes", "YES"), CmdOption::new("No", "NO")]
            }
            StyleStep::Name => vec![CmdOption::new("?", "?")],
            _ => Vec::new(),
        }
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
