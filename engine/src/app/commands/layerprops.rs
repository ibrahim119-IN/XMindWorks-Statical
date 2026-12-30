use super::*;
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};

const LAYER_USAGE: &str = "Usage: LAYER LIST | NEW|MAKE <name> | ON|OFF|FREEZE|THAW|LOCK|UNLOCK <names> | LTYPE <linetype> <names> | LWEIGHT <weight> <names> | PLOT <Plot|No> <names> | COLOR <name> <aci> | SET <name> (quote names with spaces)";

/// A LAYER lineweight: "Default", or a standard size in mm ("0.25", "0.25 mm").
/// Only the standard sizes are accepted, so no value is rounded to a near one.
pub(crate) fn parse_layer_lineweight(value: &str) -> Option<codec::types::LineWeight> {
    use codec::types::LineWeight;
    if value.eq_ignore_ascii_case("Default") {
        return Some(LineWeight::Default);
    }
    let mm: f64 = value.trim().trim_end_matches("mm").trim().parse().ok()?;
    let hundredths = (mm * 100.0).round();
    if !(0.0..=211.0).contains(&hundredths) || (mm * 100.0 - hundredths).abs() > 1e-6 {
        return None;
    }
    let candidate = LineWeight::from_value(hundredths as i16);
    crate::ui::properties::lw_options()
        .iter()
        .any(|item| item.0 == candidate)
        .then_some(candidate)
}

/// A LAYER option by its keyword, as its one-line form names it. Accepts the
/// short forms the option menu shows. `None` for any other word.
fn layer_option_keyword(word: &str) -> Option<&'static str> {
    Some(match word.to_ascii_uppercase().as_str() {
        "MAKE" | "M" => "MAKE",
        "SET" | "S" | "CURRENT" => "SET",
        "NEW" | "N" => "NEW",
        "ON" => "ON",
        "OFF" => "OFF",
        "COLOR" | "C" => "COLOR",
        "LTYPE" | "L" => "LTYPE",
        "LWEIGHT" | "LW" => "LWEIGHT",
        "PLOT" | "P" => "PLOT",
        "FREEZE" | "FR" | "F" => "FREEZE",
        "THAW" | "TH" | "T" => "THAW",
        "LOCK" | "LO" => "LOCK",
        "UNLOCK" | "UL" | "U" => "UNLOCK",
        _ => return None,
    })
}

/// What one answer of a LAYER option is. Names are checked against the drawing
/// as they are typed, so a misspelled one is refused and its prompt stays up.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LayerAnswer {
    /// A layer name MAKE creates, or makes current when it already exists.
    Name,
    /// A new layer name; NEW refuses one the drawing already has.
    NewName,
    /// A layer the drawing has (SET, COLOR).
    Layer,
    /// A linetype the drawing has (LTYPE).
    Linetype,
    /// Layers the drawing has, separated by commas.
    Names,
    /// A standard lineweight (LWEIGHT).
    Lineweight,
    /// Plot or No (PLOT).
    PlotChoice,
    /// A colour number (COLOR).
    ColorIndex,
}

/// What a typed ACI does to a layer's colour: 1 to 255 sets the colour and leaves
/// the layer's on/off state; -1 to -255 sets the colour to its magnitude and turns
/// the layer off, as AutoCAD does (it keeps the sign in the drawing). Anything else
/// is not a layer colour and gives `None`.
pub(crate) fn layer_color_from_aci(index: i16) -> Option<(codec::types::Color, bool)> {
    match index {
        1..=255 => Some((codec::types::Color::from_index(index), false)),
        -255..=-1 => Some((codec::types::Color::from_index(index.abs()), true)),
        _ => None,
    }
}

/// The message for an ACI that is not a layer colour.
pub(crate) fn layer_color_refusal(index: i16) -> String {
    crate::tf!(
        "LAYER COLOR: {index} is not a layer color. Use an ACI number from 1 to 255, or from -1 to -255 to turn the layer off.", index = index
    )
    .into_owned()
}

pub(crate) fn is_layer_linetype(name: &str) -> bool {
    !matches!(name, "ByLayer" | "ByBlock")
}

/// The answers a LAYER option asks for, in the order it asks for them.
fn layer_option_answers(option: &str) -> &'static [LayerAnswer] {
    use LayerAnswer::{ColorIndex, Layer, Linetype, Lineweight, Name, NewName, Names, PlotChoice};
    match option {
        "MAKE" => &[Name],
        "NEW" => &[NewName],
        "SET" => &[Layer],
        "COLOR" => &[Layer, ColorIndex],
        "LTYPE" => &[Linetype, Names],
        "LWEIGHT" => &[Lineweight, Names],
        "PLOT" => &[PlotChoice, Names],
        // ON, OFF, FREEZE, THAW, LOCK and UNLOCK take a list of layers.
        _ => &[Names],
    }
}

/// Reads one name typed at a prompt. Quotes around it are optional; the name
/// keeps its spaces and its casing.
fn layer_name_answer(answer: &str) -> Result<String, String> {
    let name = answer
        .strip_prefix('"')
        .and_then(|inner| inner.strip_suffix('"'))
        .unwrap_or(answer)
        .trim();
    if name.contains('"') {
        return Err(crate::t!("LAYER: a quoted name needs a closing quote.").into_owned());
    }
    if name.is_empty() {
        return Err(crate::t!("LAYER: a layer name cannot be empty.").into_owned());
    }
    Ok(name.to_string())
}

/// Reads the layer names typed at a prompt: names separated by commas. A name
/// can be quoted to keep a comma inside it; spaces inside a name are kept.
fn layer_names_answer(answer: &str) -> Result<Vec<String>, String> {
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in answer.chars() {
        match ch {
            '"' => quoted = !quoted,
            ',' if !quoted => parts.push(std::mem::take(&mut current)),
            ch => current.push(ch),
        }
    }
    if quoted {
        return Err(crate::t!("LAYER: a quoted name needs a closing quote.").into_owned());
    }
    parts.push(current);
    parts
        .into_iter()
        .map(|part| {
            let name = part.trim();
            if name.is_empty() {
                Err(crate::t!("LAYER: a layer name cannot be empty.").into_owned())
            } else {
                Ok(name.to_string())
            }
        })
        .collect()
}

/// and the last one runs the whole option in its one-line form. Names are free
/// text, so their spaces and casing are kept; this is how the GUI reaches them,
/// since a Space at a Command prompt ends the entry.
struct LayerOptionPrompt {
    option: &'static str,
    /// The words each answer gave, in order. A list gives several.
    answers: Vec<Vec<String>>,
    /// The layer and linetype names the drawing holds when the prompt opened.
    layers: Vec<String>,
    linetypes: Vec<String>,
}

impl LayerOptionPrompt {
    fn new(option: &'static str, layers: Vec<String>, linetypes: Vec<String>) -> Self {
        Self {
            option,
            answers: Vec::new(),
            layers,
            linetypes,
        }
    }

    fn has_layer(&self, name: &str) -> bool {
        self.layers.iter().any(|layer| layer.eq_ignore_ascii_case(name))
    }

    /// Reads one answer and checks it against the drawing. A refusal names the
    /// bad entry, and the prompt stays up for a correction.
    fn check_answer(&self, kind: LayerAnswer, answer: &str) -> Result<Vec<String>, String> {
        let no_layer =
            |name: &str| crate::tf!("LAYER: no layer named \"{name}\".", name = name).into_owned();
        match kind {
            LayerAnswer::Name => layer_name_answer(answer).map(|name| vec![name]),
            LayerAnswer::NewName => {
                let name = layer_name_answer(answer)?;
                if self.has_layer(&name) {
                    return Err(crate::tf!("LAYER: '{}' already exists.", name).into_owned());
                }
                Ok(vec![name])
            }
            LayerAnswer::Layer => {
                let name = layer_name_answer(answer)?;
                if !self.has_layer(&name) {
                    return Err(no_layer(&name));
                }
                Ok(vec![name])
            }
            LayerAnswer::Names => {
                let names = layer_names_answer(answer)?;
                if let Some(missing) = names.iter().find(|name| !self.has_layer(name)) {
                    return Err(no_layer(missing));
                }
                Ok(names)
            }
            LayerAnswer::Linetype => {
                let name = layer_name_answer(answer)?;
                let loaded = self.linetypes.iter().any(|linetype| {
                    linetype.eq_ignore_ascii_case(&name)
                        && is_layer_linetype(linetype)
                });
                if !loaded {
                    let wanted = name;
                    return Err(crate::tf!(
                        "LAYER LTYPE: no linetype named \"{wanted}\".",
                        wanted = wanted
                    )
                    .into_owned());
                }
                Ok(vec![name])
            }
            LayerAnswer::Lineweight => {
                if parse_layer_lineweight(answer).is_none() {
                    let wanted = answer;
                    return Err(crate::tf!(
                        "LAYER LWEIGHT: \"{wanted}\" is not a standard lineweight. Use Default or a value such as 0.25.", wanted = wanted
                    )
                    .into_owned());
                }
                Ok(vec![answer.to_string()])
            }
            LayerAnswer::PlotChoice => {
                if matches!(answer.to_ascii_uppercase().as_str(), "PLOT" | "NO" | "NOPLOT") {
                    Ok(vec![answer.to_string()])
                } else {
                    let wanted = answer;
                    Err(crate::tf!(
                        "LAYER PLOT: use Plot or No, not \"{wanted}\".",
                        wanted = wanted
                    )
                    .into_owned())
                }
            }
            LayerAnswer::ColorIndex => match answer.parse::<i16>() {
                Ok(index) if layer_color_from_aci(index).is_some() => Ok(vec![answer.to_string()]),
                Ok(index) => Err(layer_color_refusal(index)),
                Err(_) => Err(crate::t!("Usage: LAYER COLOR <name> <aci_index>").into_owned()),
            },
        }
    }

    fn inline_form(&self) -> String {
        let words: Vec<String> = self
            .answers
            .iter()
            .flatten()
            .map(|word| crate::command::quote_name(word))
            .collect();
        format!("LAYER {} {}", self.option, words.join(" "))
    }
}

/// The option menu a bare `LAYER` opens. Each option is a button, and typing an
/// option's name or short form does the same.
struct LayerOptionMenu;

impl CadCommand for LayerOptionPrompt {
    fn name(&self) -> &'static str {
        "LAYER"
    }

    fn prompt(&self) -> String {
        let text = match (self.option, self.answers.len()) {
            ("MAKE", _) => crate::t!("LAYER MAKE  layer name:"),
            ("SET", _) => crate::t!("LAYER SET  layer name:"),
            ("NEW", _) => crate::t!("LAYER NEW  layer name:"),
            ("COLOR", 0) => crate::t!("LAYER COLOR  layer name:"),
            ("COLOR", _) => crate::t!("LAYER COLOR  color number (ACI):"),
            ("LTYPE", 0) => crate::t!("LAYER LTYPE  linetype name:"),
            ("LWEIGHT", 0) => crate::t!("LAYER LWEIGHT  lineweight, e.g. 0.25 or Default:"),
            ("PLOT", 0) => crate::t!("LAYER PLOT  Plot or No:"),
            _ => crate::t!("LAYER  layer name(s), separated by commas:"),
        };
        text.into_owned()
    }

    fn input_kind(&self) -> InputKind {
        match layer_option_answers(self.option).get(self.answers.len()) {
            Some(LayerAnswer::Lineweight | LayerAnswer::PlotChoice | LayerAnswer::ColorIndex) => {
                InputKind::SingleToken
            }
            _ => InputKind::FreeText,
        }
    }

    /// Plot / No for PLOT, and the standard lineweights for LWEIGHT, are chips.
    fn options(&self) -> Vec<CmdOption> {
        match layer_option_answers(self.option).get(self.answers.len()) {
            Some(LayerAnswer::PlotChoice) => vec![
                CmdOption::new("Plot", "PLOT"),
                CmdOption::new("No", "NO"),
            ],
            Some(LayerAnswer::Lineweight) => {
                let mut options = vec![CmdOption::new("Default", "Default")];
                for item in crate::ui::properties::lw_options() {
                    if let codec::types::LineWeight::Value(hundredths) = item.0 {
                        let mm = format!("{:.2}", hundredths as f64 / 100.0);
                        options.push(CmdOption::new(&format!("{mm} mm"), &mm));
                    }
                }
                options
            }
            _ => Vec::new(),
        }
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let answer = text.trim();
        if answer.is_empty() {
            return Some(CmdResult::Cancel);
        }
        let asks = layer_option_answers(self.option);
        let Some(kind) = asks.get(self.answers.len()).copied() else {
            return Some(CmdResult::Cancel);
        };
        match self.check_answer(kind, answer) {
            Ok(words) => self.answers.push(words),
            // A refused answer stays in the line, so it can be corrected.
            Err(message) => return Some(CmdResult::ReportError(message)),
        }
        if self.answers.len() < asks.len() {
            return Some(CmdResult::NeedPoint);
        }
        Some(CmdResult::Dispatch(self.inline_form()))
    }
}

impl CadCommand for LayerOptionMenu {
    fn name(&self) -> &'static str {
        "LAYER"
    }

    fn prompt(&self) -> String {
        crate::t!("LAYER  Enter an option [?/Make/Set/New/ON/OFF/Color/Ltype/LWeight/Plot/Freeze/Thaw/LOck/Unlock]:")
            .into_owned()
    }

    fn options(&self) -> Vec<CmdOption> {
        [
            ("?", "?"),
            ("Make", "MAKE"),
            ("Set", "SET"),
            ("New", "NEW"),
            ("ON", "ON"),
            ("OFF", "OFF"),
            ("Color", "COLOR"),
            ("Ltype", "LTYPE"),
            ("LWeight", "LWEIGHT"),
            ("Plot", "PLOT"),
            ("Freeze", "FREEZE"),
            ("Thaw", "THAW"),
            ("LOck", "LOCK"),
            ("Unlock", "UNLOCK"),
        ]
        .into_iter()
        .map(|(label, keyword)| CmdOption::new(label, keyword))
        .collect()
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let sub = text.trim();
        if sub.is_empty() {
            return Some(CmdResult::Cancel);
        }
        if sub == "?" || sub.eq_ignore_ascii_case("LIST") {
            return Some(CmdResult::Dispatch("LAYER ?".to_string()));
        }
        // The chosen option runs as its bare word, which starts its step prompts.
        Some(match layer_option_keyword(sub) {
            Some(option) => CmdResult::Dispatch(format!("LAYER {option}")),
            None => {
                CmdResult::ReportError(crate::tf!("LAYER: unknown option \"{sub}\".", sub = sub).into_owned())
            }
        })
    }
}

impl OpenCADStudio {
    pub(super) fn dispatch_layerprops(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        match cmd {
            // ── LAYER management ─────────────────────────────────────────
            cmd if cmd == "LAYER" || cmd.starts_with("LAYER ") || cmd.starts_with("LA ") => {
                use codec::tables::Layer;
                let raw_rest = if cmd.starts_with("LAYER ") {
                    cmd.trim_start_matches("LAYER ").trim()
                } else if cmd.starts_with("LA ") {
                    cmd.trim_start_matches("LA ").trim()
                } else {
                    ""
                };
                let Some(parts) = crate::command::split_quoted_words(raw_rest) else {
                    self.command_line
                        .push_error(crate::t!("LAYER: a quoted name needs a closing quote.").as_ref());
                    return Some(self.finish_dispatch(cmd));
                };
                let sub = parts.get(0).map(|s| s.to_uppercase()).unwrap_or_default();
                // A bare option word (`LAYER ON`, `LAYER MAKE`) asks for its answers
                // on step prompts, the same as picking it from the menu.
                if let [word] = parts.as_slice() {
                    if let Some(option) = layer_option_keyword(word) {
                        self.start_layer_option_prompt(i, option);
                        return Some(self.finish_dispatch(cmd));
                    }
                }
                match sub.as_str() {
                    "" => self.start_layer_option_menu(i),
                    "LIST" | "?" => {
                        let info: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .layers
                            .iter()
                            .map(|l| {
                                let state = if l.flags.frozen {
                                    "frozen"
                                } else if l.flags.off {
                                    "off"
                                } else if l.flags.locked {
                                    "locked"
                                } else {
                                    "on"
                                };
                                format!("{}({})", l.name, state)
                            })
                            .collect();
                        self.command_line
                            .push_output(crate::tf!("Layers: {}", info.join(", ")).as_ref());
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: LAYER NEW <name>").as_ref());
                        } else if self.tabs[i].scene.document.layers.contains(&name) {
                            self.command_line
                                .push_error(crate::tf!("LAYER: '{}' already exists.", name).as_ref());
                        } else if let Some(refusal) = crate::app::layers::layer_name_refusal(&name) {
                            self.command_line.push_error(&refusal);
                        } else {
                            let mut layer = Layer::new(&name);
                            // Allocate a unique handle so the layer survives a
                            // DWG save (handle-based format; issue #67).
                            layer.handle = self.tabs[i].scene.document.allocate_handle();
                            self.push_undo_snapshot(i, "LAYER NEW");
                            let _ = self.tabs[i].scene.document.layers.add(layer);
                            self.tabs[i].dirty = true;
                            self.command_line
                                .push_output(crate::tf!("LAYER: '{}' created.", name).as_ref());
                        }
                    }
                    "ON" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            // LAYER ON only turns layers on; freezing stays with
                            // LAYER FREEZE and LAYER THAW.
                            self.layer_option_change(i, "LAYER ON", &targets, |layer| {
                                layer.flags.off = false;
                            });
                            self.command_line.push_output(crate::t!("LAYER: layers turned on.").as_ref());
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "OFF" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            self.request_layer_off(i, targets, true);
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "FREEZE" | "FR" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            let targets = self.freezable_layers(i, targets);
                            if !targets.is_empty() {
                                self.layer_option_change(i, "LAYER FREEZE", &targets, |layer| layer.flags.frozen = true);
                                self.command_line.push_output(crate::t!("LAYER: layers frozen.").as_ref());
                            }
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "THAW" | "TH" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            self.layer_option_change(i, "LAYER THAW", &targets, |layer| layer.flags.frozen = false);
                            self.command_line.push_output(crate::t!("LAYER: layers thawed.").as_ref());
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "LOCK" | "LO" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            self.layer_option_change(i, "LAYER LOCK", &targets, |layer| layer.flags.locked = true);
                            self.command_line.push_output(crate::t!("LAYER: layers locked.").as_ref());
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "UNLOCK" | "UL" => match self.layer_option_targets(i, &parts[1..]) {
                        Ok(targets) => {
                            self.layer_option_change(i, "LAYER UNLOCK", &targets, |layer| layer.flags.locked = false);
                            self.command_line.push_output(crate::t!("LAYER: layers unlocked.").as_ref());
                        }
                        Err(message) => self.command_line.push_error(&message),
                    },
                    "COLOR" | "C" => self.layer_color_command(i, &parts),
                    "SET" | "S" | "CURRENT" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if self.tabs[i].scene.document.layers.contains(&name) {
                            // The same current layer MAKE sets: the header, the
                            // layer new entities take, and the ribbon all follow.
                            self.make_layer_current(i, &name);
                            self.tabs[i].dirty = true;
                            self.refresh_layer_panel();
                            self.command_line
                                .push_output(crate::tf!("LAYER: current layer set to '{}'.", name).as_ref());
                        } else {
                            self.command_line
                                .push_error(crate::tf!("LAYER: '{}' not found.", name).as_ref());
                        }
                    }
                    // LAYER MAKE "<name>" — create the layer if it is missing, then make it current.
                    "MAKE" => match parts.as_slice() {
                        [_, requested] => {
                            let existing = self.tabs[i]
                                .scene
                                .document
                                .layers
                                .iter()
                                .find(|layer| layer.name.eq_ignore_ascii_case(requested))
                                .map(|layer| layer.name.clone());
                            if existing.is_none() {
                                if let Some(refusal) = crate::app::layers::layer_name_refusal(requested) {
                                    self.command_line.push_error(&refusal);
                                    return Some(Task::none());
                                }
                            }
                            self.push_undo_snapshot(i, "LAYER MAKE");
                            let name = match existing {
                                Some(name) => name,
                                None => {
                                    let mut layer = codec::tables::Layer::new(requested);
                                    layer.handle = self.tabs[i].scene.document.allocate_handle();
                                    let _ = self.tabs[i].scene.document.layers.add(layer);
                                    requested.clone()
                                }
                            };
                            self.make_layer_current(i, &name);
                            self.tabs[i].dirty = true;
                            self.refresh_layer_panel();
                            self.command_line.push_output(
                                crate::tf!("LAYER: \"{name}\" is now the current layer.", name = name).as_ref(),
                            );
                        }
                        _ => self.command_line.push_error(
                            crate::t!("LAYER MAKE: put a name with spaces in quotes, e.g. LAYER MAKE \"Wall Hatch\".")
                                .as_ref(),
                        ),
                    },
                    // LAYER LTYPE <linetype> <layers…> — the linetype must exist and
                    // every layer must be in the drawing; either refusal changes nothing.
                    "LTYPE" => {
                        let wanted = parts.get(1).map(String::as_str).unwrap_or("");
                        let linetype = self.tabs[i]
                            .scene
                            .document
                            .line_types
                            .iter()
                            .find(|lt| {
                                lt.name.eq_ignore_ascii_case(wanted)
                                    && is_layer_linetype(&lt.name)
                            })
                            .map(|lt| lt.name.clone());
                        let targets = self.layer_option_targets(i, parts.get(2..).unwrap_or(&[]));
                        match (linetype, targets) {
                            (Some(linetype), Ok(targets)) => {
                                let count = targets.len();
                                self.layer_option_change(i, "LAYER LTYPE", &targets, |layer| {
                                    layer.line_type = linetype.clone()
                                });
                                self.command_line.push_output(
                                    crate::tf!("LAYER: linetype set on {count} layer(s).", count = count).as_ref(),
                                );
                            }
                            (None, _) => self.command_line.push_error(
                                crate::tf!("LAYER LTYPE: no linetype named \"{wanted}\".", wanted = wanted).as_ref(),
                            ),
                            (_, Err(message)) => self.command_line.push_error(&message),
                        }
                    }
                    // LAYER LWEIGHT <weight> <layers…>
                    "LWEIGHT" => {
                        let wanted = parts.get(1).map(String::as_str).unwrap_or("");
                        let weight = parse_layer_lineweight(wanted);
                        let targets = self.layer_option_targets(i, parts.get(2..).unwrap_or(&[]));
                        match (weight, targets) {
                            (Some(weight), Ok(targets)) => {
                                let count = targets.len();
                                self.layer_option_change(i, "LAYER LWEIGHT", &targets, |layer| {
                                    layer.line_weight = weight
                                });
                                self.command_line.push_output(
                                    crate::tf!("LAYER: lineweight set on {count} layer(s).", count = count).as_ref(),
                                );
                            }
                            (None, _) => self.command_line.push_error(
                                crate::tf!(
                                    "LAYER LWEIGHT: \"{wanted}\" is not a standard lineweight. Use Default or a value such as 0.25.", wanted = wanted
                                )
                                .as_ref(),
                            ),
                            (_, Err(message)) => self.command_line.push_error(&message),
                        }
                    }
                    // LAYER PLOT <Plot|No> <layers…>
                    "PLOT" => {
                        let wanted = parts.get(1).map(String::as_str).unwrap_or("");
                        let plot = match wanted.to_ascii_uppercase().as_str() {
                            "PLOT" => Some(true),
                            "NO" | "NOPLOT" => Some(false),
                            _ => None,
                        };
                        let targets = self.layer_option_targets(i, parts.get(2..).unwrap_or(&[]));
                        match (plot, targets) {
                            (Some(plot), Ok(targets)) => {
                                let count = targets.len();
                                let state = if plot { "Plot" } else { "No" };
                                self.layer_option_change(i, "LAYER PLOT", &targets, |layer| {
                                    layer.is_plottable = plot
                                });
                                self.command_line.push_output(
                                    crate::tf!("LAYER: plot set to {state} on {count} layer(s).", state = state, count = count).as_ref(),
                                );
                            }
                            (None, _) => self.command_line.push_error(
                                crate::tf!("LAYER PLOT: use Plot or No, not \"{wanted}\".", wanted = wanted).as_ref(),
                            ),
                            (_, Err(message)) => self.command_line.push_error(&message),
                        }
                    }
                    _ => {
                        self.command_line
                            .push_error(crate::tf!("LAYER: unknown option \"{sub}\".", sub = sub).as_ref());
                        self.command_line.push_info(crate::t!(LAYER_USAGE).as_ref());
                    }
                }
            }

            // Bare UCS → interactive front-end (option then value as steps), so
            // `UCS Z 90` is typable in the command line and works headlessly.
            // The front-end delegates back to the inline handler below. (#169)
            "UCS" => {
                use crate::modules::view::ucs_cmd::UcsCommand;
                let cmd_obj = UcsCommand::new();
                self.command_line.push_info(&cmd_obj.prompt());
                self.tabs[i].active_cmd = Some(Box::new(cmd_obj));
            }

            // ── UCS management (inline `UCS <option> …`) ─────────────────────
            cmd if cmd.starts_with("UCS ") => {
                use super::super::helpers::{ucs_rotated_z, ucs_to_wcs, ucs_z_axis};
                use codec::tables::Ucs;
                use codec::types::Vector3;
                let parts: Vec<&str> = cmd.splitn(4, ' ').collect();
                let sub = parts.get(1).map(|s| s.to_uppercase()).unwrap_or_default();
                // Everything after the option, so a value with spaces (`9 1/2,2`,
                // `45d30'`, `360 / 8`) reaches its reader whole.
                let value = cmd.splitn(3, ' ').nth(2).unwrap_or("").trim();
                let mut active_changed = false;
                match sub.as_str() {
                    "" | "LIST" | "?" => {
                        let active_name = self.tabs[i]
                            .active_ucs
                            .as_ref()
                            .map(|u| u.name.clone())
                            .unwrap_or_else(|| "WCS".into());
                        let names: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .ucss
                            .iter()
                            .map(|u| u.name.clone())
                            .collect();
                        if names.is_empty() {
                            self.command_line.push_output(crate::tf!(
                                "Active UCS: {}  |  No named UCSs defined.",
                                active_name
                            ).as_ref());
                        } else {
                            self.command_line.push_output(crate::tf!(
                                "Active UCS: {}  |  Named: {}",
                                active_name,
                                names.join(", ")
                            ).as_ref());
                        }
                    }
                    "SAVE" | "S" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: UCS SAVE <name>").as_ref());
                        } else {
                            // Save the current active UCS under this name.
                            let mut ucs = match &self.tabs[i].active_ucs {
                                Some(u) => {
                                    let mut saved = u.clone();
                                    saved.name = name.clone();
                                    saved
                                }
                                None => Ucs::new(&name), // save WCS (identity)
                            };
                            ucs.handle = self.tabs[i]
                                .scene
                                .document
                                .ucss
                                .get(&name)
                                .map(|existing| existing.handle)
                                .filter(|handle| !handle.is_null())
                                .unwrap_or_else(|| {
                                    self.tabs[i].scene.document.allocate_handle()
                                });
                            self.tabs[i]
                                .scene
                                .document
                                .ucss
                                .add_or_replace(ucs.clone());
                            self.tabs[i].scene.bump_ucs_epoch();
                            self.tabs[i].active_ucs = Some(ucs);
                            active_changed = true;
                            self.tabs[i].dirty = true;
                            self.command_line
                                .push_output(crate::tf!("UCS '{}' saved.", name).as_ref());
                        }
                    }
                    "DELETE" | "DEL" | "D" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: UCS DELETE <name>").as_ref());
                        } else if let Some(removed) =
                            self.tabs[i].scene.document.ucss.remove(&name)
                        {
                            self.tabs[i].scene.bump_ucs_epoch();
                            let removed_handle = removed.handle;
                            for entity in self.tabs[i].scene.document.entities_mut() {
                                if let codec::EntityType::Viewport(viewport) = entity {
                                    if viewport.ucs_handle == removed_handle {
                                        viewport.ucs_handle = codec::Handle::NULL;
                                    }
                                }
                            }
                            let active_matches = self.tabs[i].active_ucs.as_ref().is_some_and(|ucs| {
                                (!removed_handle.is_null() && ucs.handle == removed_handle)
                                    || ucs.name.eq_ignore_ascii_case(&name)
                            });
                            if active_matches {
                                if let Some(active) = self.tabs[i].active_ucs.as_mut() {
                                    active.name = "*ACTIVE*".to_string();
                                    active.handle = codec::Handle::NULL;
                                    active.named_ucs_handle = codec::Handle::NULL;
                                    active.base_ucs_handle = codec::Handle::NULL;
                                }
                                active_changed = true;
                            }
                            self.tabs[i].dirty = true;
                            self.command_line
                                .push_output(crate::tf!("UCS '{}' deleted.", name).as_ref());
                        } else {
                            self.command_line
                                .push_error(crate::tf!("UCS '{}' not found.", name).as_ref());
                        }
                    }
                    "W" | "WORLD" => {
                        self.tabs[i].active_ucs = None;
                        active_changed = true;
                        self.command_line
                            .push_output(crate::t!("UCS reset to World Coordinate System.").as_ref());
                    }
                    "VIEW" | "V" => {
                        let rotation = self.tabs[i].scene.active_camera_rotation();
                        let origin = self.tabs[i]
                            .active_ucs
                            .as_ref()
                            .map(|ucs| ucs.origin)
                            .unwrap_or(Vector3::ZERO);
                        let x = rotation * glam::Vec3::X;
                        let y = rotation * glam::Vec3::Y;
                        let mut ucs = Ucs::new("*VIEW*");
                        ucs.origin = origin;
                        ucs.x_axis = Vector3::new(x.x as f64, x.y as f64, x.z as f64);
                        ucs.y_axis = Vector3::new(y.x as f64, y.y as f64, y.z as f64);
                        self.tabs[i].active_ucs = Some(ucs);
                        active_changed = true;
                        self.command_line
                            .push_output(crate::t!("UCS aligned to the current view.").as_ref());
                    }
                    // UCS FACE <handle> <x,y,z> — adopt a solid's planar face
                    // as the drawing plane. This is the move Fusion calls
                    // "create sketch on a face": pick the face, draw flat on
                    // it, extrude. The pick comes from a surface pick, so it
                    // already lies on the face and serves as the origin.
                    "FACE" | "F" => {
                        let target = parts
                            .get(2)
                            .and_then(|token| {
                                u64::from_str_radix(token.trim().trim_start_matches("0x"), 16).ok()
                            })
                            .map(codec::Handle::new)
                            .zip(
                                parts
                                    .get(3)
                                    .and_then(|value| super::super::helpers::parse_coord(value))
                                    .map(|(point, _)| point),
                            );
                        match target {
                            // Bare `UCS FACE` starts the pick. The click comes
                            // back through this same arm with a handle and a
                            // surface point, so both entry points share the
                            // plane construction below.
                            None => {
                                let picker = crate::command::UcsPickCommand { face: true };
                                self.command_line.push_info(&picker.prompt());
                                self.tabs[i].active_cmd = Some(Box::new(picker));
                            }
                            Some((handle, pick)) => {
                                self.tabs[i].scene.restore_solid_models(&[handle]);
                                let built = self.tabs[i]
                                    .scene
                                    .solid_models
                                    .get(&handle)
                                    .and_then(|body| {
                                        use crate::scene::model::solid_model;
                                        let face =
                                            solid_model::nearest_planar_face(body, pick.to_array())?;
                                        solid_model::planar_face_ucs(body, face, pick.to_array())
                                    });
                                match built {
                                    Some(ucs) => {
                                        self.tabs[i].active_ucs = Some(ucs);
                                        active_changed = true;
                                        self.command_line.push_output(
                                            crate::t!("UCS aligned to the selected face.").as_ref(),
                                        );
                                    }
                                    None => self.command_line.push_error(
                                        crate::t!("UCS FACE: no planar face at that point.")
                                            .as_ref(),
                                    ),
                                }
                            }
                        }
                    }
                    // UCS OBJECT <handle> — adopt the plane of a planar
                    // entity. Reuses the profile extraction EXTRUDE already
                    // runs, so anything extrudable can also be sketched on.
                    "OBJECT" | "OB" => {
                        let target = parts
                            .get(2)
                            .and_then(|token| {
                                u64::from_str_radix(token.trim().trim_start_matches("0x"), 16).ok()
                            })
                            .map(codec::Handle::new);
                        match target {
                            // Bare `UCS OBJECT` starts the pick; the click
                            // comes back through this arm with the handle.
                            None => {
                                let picker = crate::command::UcsPickCommand { face: false };
                                self.command_line.push_info(&picker.prompt());
                                self.tabs[i].active_cmd = Some(Box::new(picker));
                            }
                            Some(handle) => {
                                let built = self.tabs[i]
                                    .scene
                                    .document
                                    .get_entity(handle)
                                    .and_then(crate::scene::model::sweep_model::extrusion_profile_of)
                                    .and_then(|(profile, _)| {
                                        // The profile plane already carries the
                                        // entity's own in-plane axes, so adopt
                                        // them rather than re-deriving X from
                                        // the normal: a sketch started on a
                                        // circle then lines up with how that
                                        // circle is stored, not with an
                                        // arbitrary reference direction.
                                        let plane = profile.plane;
                                        let x = glam::DVec3::from_array(plane.x_axis);
                                        let y = glam::DVec3::from_array(plane.y_axis);
                                        if x.length_squared() < 1e-12
                                            || y.length_squared() < 1e-12
                                        {
                                            return None;
                                        }
                                        let mut ucs = Ucs::new("*ACTIVE*");
                                        ucs.origin = Vector3::new(
                                            plane.origin[0],
                                            plane.origin[1],
                                            plane.origin[2],
                                        );
                                        ucs.x_axis =
                                            Vector3::new(x.x, x.y, x.z);
                                        ucs.y_axis =
                                            Vector3::new(y.x, y.y, y.z);
                                        Some(ucs)
                                    });
                                match built {
                                    Some(ucs) => {
                                        self.tabs[i].active_ucs = Some(ucs);
                                        active_changed = true;
                                        self.command_line.push_output(
                                            crate::t!("UCS aligned to the selected object.")
                                                .as_ref(),
                                        );
                                    }
                                    None => self.command_line.push_error(
                                        crate::t!("UCS OBJECT: entity defines no plane.").as_ref(),
                                    ),
                                }
                            }
                        }
                    }
                    "3POINTW" => {
                        let raw = parts.get(2).copied().unwrap_or("");
                        let points: Vec<glam::DVec3> = raw
                            .split('|')
                            .filter_map(|value| {
                                super::super::helpers::parse_coord(value).map(|(point, _)| point)
                            })
                            .collect();
                        if points.len() == 3 {
                            let x = (points[1] - points[0]).normalize_or_zero();
                            let toward_y = points[2] - points[0];
                            let z = x.cross(toward_y).normalize_or_zero();
                            let y = z.cross(x).normalize_or_zero();
                            if x.length_squared() > 1e-12
                                && y.length_squared() > 1e-12
                                && z.length_squared() > 1e-12
                            {
                                let mut ucs = Ucs::new("*ACTIVE*");
                                ucs.origin = Vector3::new(points[0].x, points[0].y, points[0].z);
                                ucs.x_axis = Vector3::new(x.x, x.y, x.z);
                                ucs.y_axis = Vector3::new(y.x, y.y, y.z);
                                self.tabs[i].active_ucs = Some(ucs);
                                active_changed = true;
                                self.command_line.push_output(
                                    crate::t!("UCS defined from three points.").as_ref(),
                                );
                            } else {
                                self.command_line.push_error(
                                    crate::t!("UCS points must define two non-collinear axes.")
                                        .as_ref(),
                                );
                            }
                        } else {
                            self.command_line.push_error(
                                crate::t!("UCS requires origin, X-axis point and XY-plane point.")
                                    .as_ref(),
                            );
                        }
                    }
                    // UCS ORIGIN x,y,z  — shift the active UCS origin, keep axes
                    "ORIGIN" | "O" | "ORIGINW" => {
                        match super::super::helpers::parse_coord(value) {
                            // A relative origin (`@`) has no meaning this command
                            // defines yet, so it is refused, never taken as absolute.
                            Some((_, super::super::helpers::CoordKind::Relative)) => {
                                self.command_line.push_error(
                                    "UCS ORIGIN takes an absolute point; a relative origin (@) is not applied.",
                                );
                            }
                            // `pt` is in current UCS space; convert to WCS.
                            Some((pt, _)) => {
                                let wcs_origin = if sub == "ORIGINW" {
                                    pt
                                } else if let Some(ref ucs) = self.tabs[i].active_ucs {
                                    ucs_to_wcs(pt, ucs)
                                } else {
                                    pt
                                };
                                let ucs = self.tabs[i]
                                    .active_ucs
                                    .get_or_insert_with(|| Ucs::new("*ACTIVE*"));
                                ucs.origin = Vector3::new(
                                    wcs_origin.x as f64,
                                    wcs_origin.y as f64,
                                    wcs_origin.z as f64,
                                );
                                active_changed = true;
                                // The numbers take the drawing's LUPREC, as LIST does; the
                                // wording is the catalog's, keyed by its template.
                                let rendered = format!(
                                    "UCS origin set to ({}, {}, {}).",
                                    crate::i18n::FormatValue(
                                        &crate::entities::common::format_length(
                                            wcs_origin.x as f64
                                        )
                                    ),
                                    crate::i18n::FormatValue(
                                        &crate::entities::common::format_length(
                                            wcs_origin.y as f64
                                        )
                                    ),
                                    crate::i18n::FormatValue(
                                        &crate::entities::common::format_length(
                                            wcs_origin.z as f64
                                        )
                                    ),
                                );
                                self.command_line.push_output(
                                    crate::i18n::translate_format(
                                        "UCS origin set to ({:.4}, {:.4}, {:.4}).",
                                        rendered,
                                    )
                                    .as_ref(),
                                );
                            }
                            None => {
                                self.command_line.push_error(crate::t!("Usage: UCS ORIGIN x,y,z").as_ref());
                            }
                        }
                    }
                    // UCS Z angle  — rotate active UCS around its Z axis by degrees
                    "Z" => {
                        // An angle is read as the prompt reads it: AUNITS, DMS, grads,
                        // radians and arithmetic all apply.
                        let typed = crate::app::expr_eval::typed_angle_value(value);
                        if let Some(rad) = typed {
                            let angle_deg = rad.to_degrees();
                            let current = self.tabs[i].active_ucs.as_ref();
                            let origin = current
                                .map(|u| {
                                    glam::DVec3::new(u.origin.x, u.origin.y, u.origin.z)
                                })
                                .unwrap_or(glam::DVec3::ZERO);
                            let mut new_ucs = ucs_rotated_z(origin, rad);
                            // If already had axes, compose rotation on top
                            if let Some(ref ucs) = self.tabs[i].active_ucs {
                                let old_x = glam::DVec3::new(ucs.x_axis.x, ucs.x_axis.y, ucs.x_axis.z);
                                let old_y = glam::DVec3::new(ucs.y_axis.x, ucs.y_axis.y, ucs.y_axis.z);
                                let rot = glam::DQuat::from_axis_angle(ucs_z_axis(ucs), rad);
                                let nx = rot * old_x;
                                let ny = rot * old_y;
                                new_ucs.x_axis = Vector3::new(nx.x, nx.y, nx.z);
                                new_ucs.y_axis = Vector3::new(ny.x, ny.y, ny.z);
                            }
                            self.tabs[i].active_ucs = Some(new_ucs);
                            active_changed = true;
                            self.command_line
                                .push_output(crate::tf!("UCS rotated {:.2}° around Z.", angle_deg).as_ref());
                        } else {
                            self.command_line.push_error(crate::t!("Usage: UCS Z <angle_degrees>").as_ref());
                        }
                    }
                    // UCS X angle  — rotate around current UCS X axis
                    "X" => {
                        let typed = crate::app::expr_eval::typed_angle_value(value);
                        if let Some(rad) = typed {
                            let angle_deg = rad.to_degrees();
                            let ucs = self.tabs[i]
                                .active_ucs
                                .get_or_insert_with(|| Ucs::new("*ACTIVE*"));
                            let x_ax = glam::DVec3::new(ucs.x_axis.x, ucs.x_axis.y, ucs.x_axis.z);
                            let old_y = glam::DVec3::new(ucs.y_axis.x, ucs.y_axis.y, ucs.y_axis.z);
                            let rot = glam::DQuat::from_axis_angle(x_ax, rad);
                            let ny = rot * old_y;
                            ucs.y_axis = Vector3::new(ny.x, ny.y, ny.z);
                            active_changed = true;
                            self.command_line
                                .push_output(crate::tf!("UCS rotated {:.2}° around X.", angle_deg).as_ref());
                        } else {
                            self.command_line.push_error(crate::t!("Usage: UCS X <angle_degrees>").as_ref());
                        }
                    }
                    // UCS Y angle  — rotate around current UCS Y axis
                    "Y" => {
                        let typed = crate::app::expr_eval::typed_angle_value(value);
                        if let Some(rad) = typed {
                            let angle_deg = rad.to_degrees();
                            let ucs = self.tabs[i]
                                .active_ucs
                                .get_or_insert_with(|| Ucs::new("*ACTIVE*"));
                            let y_ax = glam::DVec3::new(ucs.y_axis.x, ucs.y_axis.y, ucs.y_axis.z);
                            let old_x = glam::DVec3::new(ucs.x_axis.x, ucs.x_axis.y, ucs.x_axis.z);
                            let rot = glam::DQuat::from_axis_angle(y_ax, rad);
                            let nx = rot * old_x;
                            ucs.x_axis = Vector3::new(nx.x, nx.y, nx.z);
                            active_changed = true;
                            self.command_line
                                .push_output(crate::tf!("UCS rotated {:.2}° around Y.", angle_deg).as_ref());
                        } else {
                            self.command_line.push_error(crate::t!("Usage: UCS Y <angle_degrees>").as_ref());
                        }
                    }
                    _ => {
                        // UCS <name> — activate a named UCS
                        let name = sub.clone();
                        if let Some(named) = self.tabs[i].scene.document.ucss.get(&name).cloned() {
                            self.tabs[i].active_ucs = Some(named);
                            active_changed = true;
                            self.command_line
                                .push_output(crate::tf!("UCS '{}' activated.", name).as_ref());
                        } else {
                            self.command_line.push_error(crate::tf!(
                                "UCS '{}' not found.  Usage: UCS LIST | SAVE <name> | DELETE <name> | W | ORIGIN x,y,z | X/Y/Z <angle>",
                                name
                            ).as_ref());
                        }
                    }
                }
                if active_changed {
                    self.commit_active_ucs_change(i, "UCS");
                }
            }

            // ── Named Views (VIEW command) ────────────────────────────────
            // PLAN — plan view of a UCS (#326). Shows its options right on
            // activation instead of flipping the view like a cube click; the
            // view only changes once an option (or the Current default) runs.
            // ── Sketch mode ──────────────────────────────────────────────
            // Fusion's sketch loop, assembled from pieces that already exist:
            // a UCS for the plane, PLAN for the square-on view, the snapper
            // for the drafting aids. A sketch is a mode, not a document
            // object, so what it produces is ordinary model-space geometry
            // and the file stays a DWG every other program can still open.
            cmd if cmd == "CREATESKETCH" || cmd.starts_with("CREATESKETCH ") => {
                if self.tabs[i].sketch_session.is_some() {
                    self.command_line.push_error(
                        crate::t!("A sketch is already open — FINISHSKETCH closes it.")
                            .as_ref(),
                    );
                    return Some(Task::none());
                }
                let arg = cmd["CREATESKETCH".len()..].trim().to_uppercase();
                // The three origin planes. Without them the first sketch in
                // an empty drawing would have no face to land on.
                let origin_plane = match arg.as_str() {
                    "XY" => Some(glam::DVec3::Z),
                    "XZ" => Some(glam::DVec3::NEG_Y),
                    "YZ" => Some(glam::DVec3::X),
                    _ => None,
                };
                if let Some(normal) = origin_plane {
                    self.tabs[i].active_ucs =
                        super::super::helpers::ucs_from_normal(glam::DVec3::ZERO, normal);
                    self.commit_active_ucs_change(i, "CREATESKETCH");
                } else if !arg.is_empty() {
                    self.command_line.push_error(
                        crate::t!(
                            "Usage: CREATESKETCH [XY|XZ|YZ]; bare uses the current UCS."
                        )
                        .as_ref(),
                    );
                    return Some(Task::none());
                }
                self.open_sketch(i);
            }
            // BROWSER — toggle the docked outline of planes, sketch and bodies.
            "BROWSER" => {
                self.show_browser ^= true;
                if self.show_browser {
                    // Dock it on first use rather than shipping it in the
                    // default layout: an existing user's edges should not
                    // rearrange themselves on upgrade for a panel they have
                    // not asked for.
                    let id = crate::ui::dock::PanelId::Browser;
                    if self.dock.location(id).is_none() {
                        // dock() clamps an out-of-range index to the end of
                        // the edge, so this appends below whatever is there.
                        self.dock
                            .dock(id, crate::app::config::DockSide::Right, usize::MAX);
                    }
                    // Open expanded so it is usable straight away; the pin
                    // button still collapses it.
                    self.dock_expanded = Some(id);
                    self.command_line
                        .push_output(crate::t!("Browser opened.").as_ref());
                } else {
                    self.command_line
                        .push_output(crate::t!("Browser closed.").as_ref());
                }
            }
            "FINISHSKETCH" => {
                self.finish_sketch(i);
            }
            "PLAN" => {
                use crate::command::KeywordCommand;
                let c = KeywordCommand::new(
                    "PLAN",
                    "PLAN  [Current ucs / Ucs / World] <Current>:",
                    vec![
                        ("Current ucs", "CURRENT", None),
                        ("Ucs", "UCS", Some("PLAN UCS  ucs name:")),
                        ("World", "WORLD", None),
                    ],
                )
                .with_default("CURRENT");
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("PLAN ") => {
                let parts: Vec<&str> = cmd.splitn(3, ' ').collect();
                let sub = parts.get(1).map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "CURRENT" | "C" => {
                        let r = self.tabs[i].scene.viewcube_ucs_mat();
                        self.plan_snap(i, r);
                        self.command_line.push_output(crate::t!("PLAN: current UCS plan view.").as_ref());
                    }
                    "WORLD" | "W" => {
                        self.plan_snap(i, glam::Mat4::IDENTITY);
                        self.command_line.push_output(crate::t!("PLAN: world plan view.").as_ref());
                    }
                    "UCS" | "U" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("");
                        if name.is_empty() {
                            self.command_line.push_info(crate::t!("Usage: PLAN UCS <name>").as_ref());
                        } else {
                            let ucs = self.tabs[i]
                                .scene
                                .document
                                .ucss
                                .iter()
                                .find(|u| u.name.eq_ignore_ascii_case(name))
                                .cloned();
                            match ucs {
                                Some(u) => {
                                    let r = crate::app::helpers::UcsXform::from_ucs(&u)
                                        .rotation_mat();
                                    self.plan_snap(i, r);
                                    self.command_line.push_output(crate::tf!(
                                        "PLAN: plan view of UCS '{}'.",
                                        u.name
                                    ).as_ref());
                                }
                                None => self.command_line.push_error(
                                    crate::tf!("UCS '{name}' not found.", name = name).as_ref(),
                                ),
                            }
                        }
                    }
                    _ => self
                        .command_line
                        .push_info(crate::t!("Usage: PLAN [CURRENT / UCS <name> / WORLD]").as_ref()),
                }
            }

            "VIEW" => {
                use crate::command::KeywordCommand;
                let c = KeywordCommand::new(
                    "VIEW",
                    "VIEW  [List / Save / Restore / Delete]:",
                    vec![
                        ("List", "LIST", None),
                        ("Save", "SAVE", Some("VIEW SAVE  new view name:")),
                        ("Restore", "RESTORE", Some("VIEW RESTORE  view name:")),
                        ("Delete", "DELETE", Some("VIEW DELETE  view name:")),
                    ],
                );
                self.command_line.push_info(&c.prompt());
                self.tabs[i].active_cmd = Some(Box::new(c));
            }
            cmd if cmd.starts_with("VIEW ") => {
                let parts: Vec<&str> = cmd.splitn(3, ' ').collect();
                let sub = parts.get(1).map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "LIST" | "?" => {
                        let views: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .views
                            .iter()
                            .map(|v| v.name.clone())
                            .collect();
                        if views.is_empty() {
                            self.command_line.push_output(crate::t!("No named views saved.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("Named views: {}", views.join(", ")).as_ref());
                        }
                    }
                    "SAVE" | "S" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: VIEW SAVE <name>").as_ref());
                        } else {
                            let new_view = self.tabs[i].scene.current_as_named_view(&name);
                            self.tabs[i].scene.document.store_named_view(new_view);
                            self.command_line
                                .push_output(crate::tf!("View '{}' saved.", name).as_ref());
                        }
                    }
                    "WINDOW" | "W" => {
                        // A plan view of the window between two corners.
                        let args: Vec<&str> = parts.get(2).map(|s| s.split_whitespace().collect()).unwrap_or_default();
                        let corner = |s: &str| {
                            let mut c = s.split(',');
                            Some((c.next()?.trim().parse::<f64>().ok()?, c.next()?.trim().parse::<f64>().ok()?))
                        };
                        match (args.first(), args.get(1).and_then(|s| corner(s)), args.get(2).and_then(|s| corner(s))) {
                            (Some(name), Some(a), Some(b)) if a.0 != b.0 && a.1 != b.1 => {
                                use codec::types::Vector3;
                                let mut view = self.tabs[i].scene.current_as_named_view(name);
                                view.target = Vector3 { x: (a.0 + b.0) / 2.0, y: (a.1 + b.1) / 2.0, z: 0.0 };
                                view.direction = Vector3 { x: 0.0, y: 0.0, z: 1.0 };
                                view.width = (b.0 - a.0).abs();
                                view.height = (b.1 - a.1).abs();
                                self.tabs[i].scene.document.store_named_view(view);
                                self.command_line.push_output(crate::tf!("View '{}' saved.", name).as_ref());
                            }
                            _ => self
                                .command_line
                                .push_error(crate::t!("Usage: VIEW WINDOW <name> <x1,y1> <x2,y2>").as_ref()),
                        }
                    }
                    "DELETE" | "DEL" | "D" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: VIEW DELETE <name>").as_ref());
                        } else {
                            if self.tabs[i].scene.document.views.remove(&name).is_some() {
                                self.command_line
                                    .push_output(crate::tf!("View '{}' deleted.", name).as_ref());
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("View '{}' not found.", name).as_ref());
                            }
                        }
                    }
                    "RESTORE" | "R" => {
                        let name = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: VIEW RESTORE <name>").as_ref());
                        } else {
                            let found = self.tabs[i].scene.document.views.get(&name).cloned();
                            if let Some(v) = found {
                                self.tabs[i].scene.restore_named_view(&v);
                                self.command_line
                                    .push_output(crate::tf!("View '{}' restored.", v.name).as_ref());
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("View '{}' not found.", name).as_ref());
                            }
                        }
                    }
                    // Standard orientation presets — snap the camera to a world
                    // axis view (these names take precedence over a same-named
                    // saved view, matching the standard orientation behaviour).
                    "TOP" | "FRONT" | "BACK" | "LEFT" | "RIGHT" | "BOTTOM" => {
                        use crate::scene::pipeline::viewcube::{
                            FACE_BACK, FACE_BOTTOM, FACE_FRONT, FACE_LEFT, FACE_RIGHT, FACE_TOP,
                        };
                        let face = match sub.as_str() {
                            "TOP" => FACE_TOP,
                            "BOTTOM" => FACE_BOTTOM,
                            "FRONT" => FACE_FRONT,
                            "BACK" => FACE_BACK,
                            "RIGHT" => FACE_RIGHT,
                            _ => FACE_LEFT,
                        };
                        return Some(
                            self.on_view_preset(crate::scene::CubeRegion::Face(face), false),
                        );
                    }
                    // Isometric presets snap to the matching ViewCube corner;
                    // ISO alone is the south-west one.
                    "ISO" | "ISOMETRIC" | "SWISO" | "SEISO" | "NEISO" | "NWISO" => {
                        let (x, y) = match sub.as_str() {
                            "SEISO" => (1.0, -1.0),
                            "NEISO" => (1.0, 1.0),
                            "NWISO" => (-1.0, 1.0),
                            _ => (-1.0, -1.0),
                        };
                        let want = glam::Vec3::new(x, y, 1.0).normalize();
                        let corner = (18..26)
                            .map(crate::scene::CubeRegion::Corner)
                            .max_by(|a, b| {
                                a.snap_direction()
                                    .dot(want)
                                    .total_cmp(&b.snap_direction().dot(want))
                            })
                            .expect("the cube has corners");
                        return Some(self.on_view_preset(corner, true));
                    }
                    // VIEW <name> shortcut for restore
                    _ => {
                        let name = sub.clone();
                        let found = self.tabs[i].scene.document.views.get(&name).cloned();
                        if let Some(v) = found {
                            self.tabs[i].scene.restore_named_view(&v);
                            self.command_line
                                .push_output(crate::tf!("View '{}' restored.", v.name).as_ref());
                        } else {
                            self.command_line.push_error(
                                crate::t!("Usage: VIEW LIST | VIEW SAVE <name> | VIEW RESTORE <name> | VIEW DELETE <name>").as_ref()
                            );
                        }
                    }
                }
            }

            // ── DimStyle management ───────────────────────────────────────
            // TABLESTYLE — Table Style Manager.
            cmd if cmd == "TABLESTYLE" || cmd == "TS" || cmd.starts_with("TABLESTYLE ") => {
                use codec::objects::{ObjectType, TableStyle};
                let raw_rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
                let parts: Vec<&str> = raw_rest.split_whitespace().collect();
                let sub = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "DIALOG" | "UI" => {
                        return Some(Task::done(Message::TableStyleDialogOpen));
                    }
                    "LIST" | "?" => {
                        let doc = &self.tabs[i].scene.document;
                        let styles: Vec<String> = doc
                            .objects
                            .values()
                            .filter_map(|o| {
                                if let ObjectType::TableStyle(s) = o {
                                    Some(s)
                                } else {
                                    None
                                }
                            })
                            .map(|s| {
                                crate::tf!(
                                    "{}  (h_margin:{:.2} v_margin:{:.2})",
                                    s.name, s.horizontal_margin, s.vertical_margin
                                ).into_owned()
                            })
                            .collect();
                        if styles.is_empty() {
                            self.command_line.push_output(crate::t!("No table styles.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("TableStyles:\n  {}", styles.join("\n  ")).as_ref());
                        }
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).copied().unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: TABLESTYLE NEW <name>").as_ref());
                        } else {
                            let doc = &self.tabs[i].scene.document;
                            let exists = doc.objects.values().any(|o| {
                                matches!(o, ObjectType::TableStyle(s) if s.name.eq_ignore_ascii_case(&name))
                            });
                            if exists {
                                self.command_line
                                    .push_error(crate::tf!("TABLESTYLE: '{}' already exists.", name).as_ref());
                            } else {
                                self.push_undo_snapshot(i, "TABLESTYLE NEW");
                                let mut style = TableStyle::standard();
                                style.name = name.clone();
                                let nh = self.tabs[i].scene.document.allocate_handle();
                                style.handle = nh;
                                self.tabs[i]
                                    .scene
                                    .document
                                    .objects
                                    .insert(nh, ObjectType::TableStyle(style));
                                self.tabs[i].dirty = true;
                                self.command_line
                                    .push_output(crate::tf!("TABLESTYLE: '{}' created.", name).as_ref());
                            }
                        }
                    }
                    _ => {
                        self.command_line
                            .push_error(crate::t!("Usage: TABLESTYLE [LIST|NEW <name>]").as_ref());
                    }
                }
            }

            // MLSTYLE — Multiline Style Manager.
            // Usage:
            //   MLSTYLE                — open dialog
            //   MLSTYLE LIST / ?       — list all multiline styles
            //   MLSTYLE NEW <name>     — create a new style
            //   MLSTYLE SET <name>     — set current multiline style
            //   MLSTYLE DEL <name>     — delete a style (not Standard)
            cmd if cmd == "MLSTYLE" || cmd.starts_with("MLSTYLE ") => {
                use codec::objects::{MLineStyle, ObjectType};
                let raw_rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
                let parts: Vec<&str> = raw_rest.split_whitespace().collect();
                let sub = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "DIALOG" | "UI" => {
                        return Some(Task::done(Message::MlStyleDialogOpen));
                    }
                    "LIST" | "?" => {
                        let doc = &self.tabs[i].scene.document;
                        let current = &doc.header.multiline_style;
                        let styles: Vec<String> = doc
                            .objects
                            .values()
                            .filter_map(|o| {
                                if let ObjectType::MLineStyle(s) = o {
                                    Some(s)
                                } else {
                                    None
                                }
                            })
                            .map(|s| {
                                let cur = if &s.name == current { " (current)" } else { "" };
                                format!("{}  [{}]{}", s.name, s.elements.len(), cur)
                            })
                            .collect();
                        if styles.is_empty() {
                            self.command_line.push_output(crate::t!("No multiline styles.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("MLineStyles:\n  {}", styles.join("\n  ")).as_ref());
                        }
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).copied().unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: MLSTYLE NEW <name>").as_ref());
                        } else {
                            let doc = &self.tabs[i].scene.document;
                            let exists = doc.objects.values().any(|o| {
                                matches!(o, ObjectType::MLineStyle(s) if s.name.eq_ignore_ascii_case(&name))
                            });
                            if exists {
                                self.command_line
                                    .push_error(crate::tf!("MLSTYLE: '{}' already exists.", name).as_ref());
                            } else {
                                self.push_undo_snapshot(i, "MLSTYLE NEW");
                                let mut style = MLineStyle::standard();
                                style.name = name.clone();
                                let nh = self.tabs[i].scene.document.allocate_handle();
                                style.handle = nh;
                                self.tabs[i]
                                    .scene
                                    .document
                                    .objects
                                    .insert(nh, ObjectType::MLineStyle(style));
                                self.tabs[i].dirty = true;
                                self.command_line
                                    .push_output(crate::tf!("MLSTYLE: '{}' created.", name).as_ref());
                            }
                        }
                    }
                    "SET" | "S" => {
                        let name = parts.get(1).copied().unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: MLSTYLE SET <name>").as_ref());
                        } else {
                            let doc = &self.tabs[i].scene.document;
                            let exists = doc.objects.values().any(|o| {
                                matches!(o, ObjectType::MLineStyle(s) if s.name.eq_ignore_ascii_case(&name))
                            });
                            if exists {
                                self.push_undo_snapshot(i, "MLSTYLE SET");
                                self.tabs[i].scene.document.header.multiline_style = name.clone();
                                self.tabs[i].dirty = true;
                                self.command_line.push_output(crate::tf!(
                                    "MLSTYLE: current style set to '{}'.",
                                    name
                                ).as_ref());
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("MLSTYLE: '{}' not found.", name).as_ref());
                            }
                        }
                    }
                    "DEL" | "DELETE" => {
                        let name = parts.get(1).copied().unwrap_or("").to_string();
                        if name.is_empty() || name.eq_ignore_ascii_case("Standard") {
                            self.command_line
                                .push_error(crate::t!("Cannot delete the Standard style.").as_ref());
                        } else {
                            let doc = &self.tabs[i].scene.document;
                            let handle = doc.objects.iter().find_map(|(&h, o)| {
                                if let ObjectType::MLineStyle(s) = o {
                                    if s.name.eq_ignore_ascii_case(&name) {
                                        Some(h)
                                    } else {
                                        None
                                    }
                                } else {
                                    None
                                }
                            });
                            if let Some(h) = handle {
                                self.push_undo_snapshot(i, "MLSTYLE DEL");
                                self.tabs[i].scene.document.objects.remove(&h);
                                self.tabs[i].dirty = true;
                                self.command_line
                                    .push_output(crate::tf!("MLSTYLE: '{}' deleted.", name).as_ref());
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("MLSTYLE: '{}' not found.", name).as_ref());
                            }
                        }
                    }
                    _ => {
                        self.command_line
                            .push_error(crate::t!("Usage: MLSTYLE [LIST|NEW <name>|SET <name>|DEL <name>]").as_ref());
                    }
                }
            }

            cmd if cmd == "DIMSTYLE"
                || cmd == "DDIM"
                || cmd.starts_with("DIMSTYLE ")
                || cmd.starts_with("DDIM ") =>
            {
                use codec::tables::DimStyle;
                let raw_rest = cmd.split_once(' ').map(|(_, r)| r.trim()).unwrap_or("");
                let parts: Vec<&str> = raw_rest.split_whitespace().collect();
                let sub = parts.get(0).map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    // No sub-command or "DIALOG" → open the DimStyle Manager dialog
                    "" | "DIALOG" | "UI" => {
                        return Some(Task::done(Message::DimStyleDialogOpen));
                    }
                    "LIST" | "?" => {
                        // `DIMSTYLE LIST <pattern>` lists the styles whose names match
                        // the pattern (`*` any run, `?` one character); all by default.
                        let pattern = crate::command::split_quoted_words(
                            raw_rest.split_once(char::is_whitespace).map(|(_, a)| a).unwrap_or(""),
                        )
                        .and_then(|words| words.into_iter().next())
                        .unwrap_or_else(|| "*".to_string());
                        let styles: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .dim_styles
                            .iter()
                            .filter(|s| crate::io::xref_model::wildcard_match(&s.name, &pattern))
                            .map(|s| crate::tf!("{}(txt:{:.2} asz:{:.2})", s.name, s.dimtxt, s.dimasz).into_owned())
                            .collect();
                        if styles.is_empty() {
                            self.command_line.push_output(crate::t!("No dim styles defined.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("DimStyles: {}", styles.join(", ")).as_ref());
                        }
                    }
                    // The dash flow's options and their inline forms (see dash_forms.rs).
                    "SAVE" | "RESTORE" | "STATUS" | "VARIABLES" | "APPLY" => {
                        let args = raw_rest.split_once(char::is_whitespace).map(|(_, a)| a.trim()).unwrap_or("");
                        self.dim_style_line(i, sub.as_str(), args);
                        return Some(self.finish_dispatch(cmd));
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(crate::t!("Usage: DIMSTYLE NEW <name>").as_ref());
                        } else if self.tabs[i].scene.document.dim_styles.contains(&name) {
                            self.command_line
                                .push_error(crate::tf!("DIMSTYLE: '{}' already exists.", name).as_ref());
                        } else {
                            let undo = self.begin_dim_style_undo(
                                i,
                                "DIMSTYLE NEW",
                                std::slice::from_ref(&name),
                            );
                            let mut style = DimStyle::new(&name);
                            // A table entry under the null handle is refused by AutoCAD's DXF reader.
                            style.handle = self.tabs[i].scene.document.allocate_handle();
                            let _ = self.tabs[i].scene.document.dim_styles.add(style);
                            self.tabs[i].dirty = true;
                            self.commit_dim_style_undo(i, undo);
                            self.command_line
                                .push_output(crate::tf!("DIMSTYLE: '{}' created.", name).as_ref());
                        }
                    }
                    "SET" | "S" => {
                        // DIMSTYLE SET <name> <property> <value>
                        // e.g. DIMSTYLE SET Standard dimtxt 2.5
                        let style_name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        let prop = parts.get(2).map(|s| s.to_lowercase()).unwrap_or_default();
                        let val_str = parts.get(3).map(|s| s.trim()).unwrap_or("");
                        if let Ok(val) = val_str.parse::<f64>() {
                            let undo = self.begin_dim_style_undo(
                                i,
                                "DIMSTYLE SET",
                                std::slice::from_ref(&style_name),
                            );
                            if let Some(ds) =
                                self.tabs[i].scene.document.dim_styles.get_mut(&style_name)
                            {
                                match prop.as_str() {
                                    "dimtxt" => {
                                        ds.dimtxt = val;
                                    }
                                    "dimasz" => {
                                        ds.dimasz = val;
                                    }
                                    "dimdli" => {
                                        ds.dimdli = val;
                                    }
                                    "dimexo" => {
                                        ds.dimexo = val;
                                    }
                                    "dimexe" => {
                                        ds.dimexe = val;
                                    }
                                    "dimgap" => {
                                        ds.dimgap = val;
                                    }
                                    "dimscale" => {
                                        ds.dimscale = val;
                                    }
                                    "dimlfac" => {
                                        ds.dimlfac = val;
                                    }
                                    "dimdle" => {
                                        ds.dimdle = val;
                                    }
                                    "dimtvp" => {
                                        ds.dimtvp = val;
                                    }
                                    "dimcen" => {
                                        ds.dimcen = val;
                                    }
                                    "dimtsz" => {
                                        ds.dimtsz = val;
                                    }
                                    "dimfxl" => {
                                        ds.dimfxl = val;
                                    }
                                    _ => {
                                        self.command_line.push_error(crate::tf!(
                                            "DIMSTYLE: unknown property '{}'. Try: dimtxt dimasz dimdli dimexo dimexe dimgap dimscale dimlfac dimdle dimcen dimtsz", prop
                                        ).as_ref());
                                        return Some(Task::none());
                                    }
                                }
                                self.tabs[i].dirty = true;
                                self.tabs[i].scene
                                    .invalidate_dim_style_dependencies(&style_name);
                                self.commit_dim_style_undo(i, undo);
                                self.command_line.push_output(
                                    crate::tf!(
                                        "DIMSTYLE: '{style_name}'.{prop} = {val:.3}",
                                        style_name = style_name,
                                        prop = prop,
                                        val = val
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("DIMSTYLE: '{}' not found.", style_name).as_ref());
                            }
                        } else {
                            self.command_line
                                .push_error(crate::t!("Usage: DIMSTYLE SET <name> <property> <value>").as_ref());
                        }
                    }
                    _ => {
                        self.command_line.push_info(
                            crate::t!("Usage: DIMSTYLE LIST | NEW <name> | SET <name> <prop> <val>").as_ref(),
                        );
                    }
                }
            }

            // ── MLeader Style management ──────────────────────────────────
            cmd if cmd == "MLEADERSTYLE" || cmd.starts_with("MLEADERSTYLE ") => {
                use codec::objects::{MultiLeaderStyle, ObjectType};
                let raw_rest = cmd.trim_start_matches("MLEADERSTYLE").trim();
                let parts: Vec<&str> = raw_rest.split_whitespace().collect();
                let sub = parts.first().map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "DIALOG" | "UI" => {
                        return Some(Task::done(Message::MLeaderStyleDialogOpen));
                    }
                    "LIST" | "?" => {
                        let styles: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .objects
                            .values()
                            .filter_map(|o| {
                                if let ObjectType::MultiLeaderStyle(s) = o {
                                    Some(crate::tf!(
                                        "{}(txt:{:.2} asz:{:.2})",
                                        s.name, s.text_height, s.arrowhead_size
                                    ).into_owned())
                                } else {
                                    None
                                }
                            })
                            .collect();
                        let current = &self.tabs[i].active_mleader_style;
                        if styles.is_empty() {
                            self.command_line.push_output(
                                crate::tf!(
                                    "MLeader styles: (none)  active: {current}",
                                    current = current
                                )
                                .as_ref(),
                            );
                        } else {
                            self.command_line.push_output(
                                crate::tf!(
                                    "MLeader styles: {}  active: {current}",
                                    styles.join(", "); current = current
                                )
                                .as_ref(),
                            );
                        }
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line
                                .push_error(crate::t!("Usage: MLEADERSTYLE NEW <name>").as_ref());
                        } else {
                            let already_exists = self.tabs[i].scene.document.objects.values().any(
                                |o| matches!(o, ObjectType::MultiLeaderStyle(s) if s.name.eq_ignore_ascii_case(&name)),
                            );
                            if already_exists {
                                self.command_line.push_error(crate::tf!(
                                    "MLEADERSTYLE: '{}' already exists.",
                                    name
                                ).as_ref());
                            } else {
                                let handle = self.tabs[i].scene.document.allocate_handle();
                                let mut style = MultiLeaderStyle::new(&name);
                                style.handle = handle;
                                self.tabs[i]
                                    .scene
                                    .document
                                    .objects
                                    .insert(handle, ObjectType::MultiLeaderStyle(style));
                                self.push_undo_snapshot(i, "MLEADERSTYLE NEW");
                                self.tabs[i].dirty = true;
                                self.command_line
                                    .push_output(crate::tf!("MLEADERSTYLE: '{}' created.", name).as_ref());
                            }
                        }
                    }
                    "SET" | "S" => {
                        // MLEADERSTYLE SET <name> <property> <value>
                        // Properties: text_height arrowhead_size landing_distance landing_gap
                        let style_name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        let prop = parts.get(2).map(|s| s.to_lowercase()).unwrap_or_default();
                        let val_str = parts.get(3).map(|s| s.trim()).unwrap_or("");
                        if let Ok(val) = val_str.parse::<f64>() {
                            let style_entry = self.tabs[i]
                                .scene
                                .document
                                .objects
                                .values_mut()
                                .find_map(|o| {
                                    if let ObjectType::MultiLeaderStyle(s) = o {
                                        if s.name == style_name {
                                            Some(s)
                                        } else {
                                            None
                                        }
                                    } else {
                                        None
                                    }
                                });
                            if let Some(s) = style_entry {
                                match prop.as_str() {
                                    "text_height" | "textheight" | "txth" => {
                                        s.text_height = val;
                                    }
                                    "arrowhead_size" | "arrowsize" | "asz" => {
                                        s.arrowhead_size = val;
                                    }
                                    "landing_distance" | "landing" | "dogleg" => {
                                        s.landing_distance = val;
                                    }
                                    "landing_gap" | "gap" => {
                                        s.landing_gap = val;
                                    }
                                    _ => {
                                        self.command_line.push_error(crate::tf!(
                                            "MLEADERSTYLE: unknown property '{}'. Try: text_height arrowhead_size landing_distance landing_gap", prop
                                        ).as_ref());
                                        return Some(Task::none());
                                    }
                                }
                                self.push_undo_snapshot(i, "MLEADERSTYLE SET");
                                self.tabs[i].dirty = true;
                                self.command_line.push_output(
                                    crate::tf!(
                                        "MLEADERSTYLE: '{style_name}'.{prop} = {val:.3}",
                                        style_name = style_name,
                                        prop = prop,
                                        val = val
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line.push_error(crate::tf!(
                                    "MLEADERSTYLE: '{}' not found.",
                                    style_name
                                ).as_ref());
                            }
                        } else {
                            self.command_line
                                .push_error(crate::t!("Usage: MLEADERSTYLE SET <name> <property> <value>").as_ref());
                        }
                    }
                    "CURRENT" | "C" | "ACTIVE" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_output(crate::tf!(
                                "Current MLeader style: {}",
                                self.tabs[i].active_mleader_style
                            ).as_ref());
                        } else {
                            let exists = name == "Standard" || self.tabs[i].scene.document.objects.values()
                                .any(|o| matches!(o, ObjectType::MultiLeaderStyle(s) if s.name.eq_ignore_ascii_case(&name)));
                            if exists {
                                self.tabs[i].active_mleader_style = name.clone();
                                self.command_line.push_output(
                                    crate::tf!(
                                        "MLEADERSTYLE: current style set to '{name}'.",
                                        name = name
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line
                                    .push_error(crate::tf!("MLEADERSTYLE: '{}' not found.", name).as_ref());
                            }
                        }
                    }
                    _ => {
                        self.command_line.push_info(
                            crate::t!("Usage: MLEADERSTYLE LIST | NEW <name> | SET <name> <prop> <val> | CURRENT [<name>]").as_ref()
                        );
                    }
                }
            }

            // ── TextStyle / Style management ──────────────────────────────
            cmd if cmd == "STYLE"
                || cmd == "TEXTSTYLE"
                || cmd.starts_with("STYLE ")
                || cmd.starts_with("TEXTSTYLE ") =>
            {
                let (prefix, rest) = if cmd.starts_with("TEXTSTYLE") {
                    ("TEXTSTYLE", cmd.trim_start_matches("TEXTSTYLE").trim())
                } else {
                    ("STYLE", cmd.trim_start_matches("STYLE").trim())
                };
                let parts: Vec<&str> = rest.splitn(3, ' ').collect();
                let sub = parts.get(0).map(|s| s.to_uppercase()).unwrap_or_default();
                match sub.as_str() {
                    "" | "DIALOG" | "UI" => {
                        return Some(Task::done(Message::TextStyleDialogOpen));
                    }
                    // STYLE DEFINE — the `-STYLE` flow's last step (see dash_forms.rs).
                    "DEFINE" => {
                        let args = rest.split_once(char::is_whitespace).map(|(_, a)| a.trim()).unwrap_or("");
                        self.define_text_style(i, args);
                        return Some(Task::none());
                    }
                    "LIST" | "?" => {
                        let styles: Vec<String> = self.tabs[i]
                            .scene
                            .document
                            .text_styles
                            .iter()
                            .map(|s| {
                                crate::tf!(
                                    "{} (font: {}, w: {:.2}, oblique: {:.1}°)",
                                    s.name,
                                    s.font_file,
                                    s.width_factor,
                                    s.oblique_angle.to_degrees()
                                ).into_owned()
                            })
                            .collect();
                        if styles.is_empty() {
                            self.command_line.push_output(crate::t!("No text styles defined.").as_ref());
                        } else {
                            self.command_line
                                .push_output(crate::tf!("Text styles: {}", styles.join(" | ")).as_ref());
                        }
                    }
                    "SET" | "S" => {
                        // STYLE SET <name> makes the style current, through the same owner
                        // as -STYLE and the STYLE dialog. A name with spaces is one name.
                        let name = rest.split_once(char::is_whitespace).map(|(_, a)| a.trim()).unwrap_or("");
                        if name.is_empty() {
                            self.command_line.push_error(
                                crate::tf!("Usage: {prefix} SET <name>", prefix = prefix).as_ref(),
                            );
                        } else {
                            // Snapshot first, so a refused name can be dropped from history.
                            self.push_undo_snapshot(i, "STYLE SET");
                            match self.set_current_text_style(i, name) {
                                Some(current) => {
                                    self.command_line
                                        .push_output(crate::tf!("Current text style: {}", current).as_ref());
                                }
                                None => {
                                    self.discard_last_undo_entry(i);
                                    self.command_line.push_error(
                                        crate::tf!(
                                            "{prefix}: style '{name}' not found.",
                                            prefix = prefix,
                                            name = name
                                        )
                                        .as_ref(),
                                    );
                                }
                            }
                        }
                    }
                    "NEW" | "N" => {
                        let name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        if name.is_empty() {
                            self.command_line.push_error(
                                crate::tf!("Usage: {prefix} NEW <name>", prefix = prefix).as_ref(),
                            );
                        } else if self.tabs[i].scene.document.text_styles.contains(&name) {
                            self.command_line.push_error(
                                crate::tf!(
                                    "{prefix}: style '{name}' already exists.",
                                    prefix = prefix,
                                    name = name
                                )
                                .as_ref(),
                            );
                        } else {
                            let undo = self.begin_text_style_undo(
                                i,
                                "STYLE NEW",
                                std::slice::from_ref(&name),
                            );
                            let mut style = codec::tables::TextStyle::new(&name);
                            // A table entry under the null handle is refused by AutoCAD's DXF reader.
                            style.handle = self.tabs[i].scene.document.allocate_handle();
                            let _ = self.tabs[i].scene.document.text_styles.add(style);
                            self.tabs[i].dirty = true;
                            self.commit_text_style_undo(i, undo);
                            self.command_line.push_output(
                                crate::tf!(
                                    "{prefix}: style '{name}' created.",
                                    prefix = prefix,
                                    name = name
                                )
                                .as_ref(),
                            );
                        }
                    }
                    "FONT" | "F" => {
                        // STYLE FONT <name> <font_file>
                        let style_name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        let font = parts.get(2).map(|s| s.trim()).unwrap_or("").to_string();
                        if style_name.is_empty() || font.is_empty() {
                            self.command_line.push_error(
                                crate::tf!(
                                    "Usage: {prefix} FONT <style> <font_file>",
                                    prefix = prefix
                                )
                                .as_ref(),
                            );
                        } else {
                            let undo = self.begin_text_style_undo(
                                i,
                                "STYLE FONT",
                                std::slice::from_ref(&style_name),
                            );
                            if let Some(style) =
                            self.tabs[i].scene.document.text_styles.get_mut(&style_name)
                        {
                                style.font_file = font.clone();
                            self.tabs[i].dirty = true;
                                self.tabs[i]
                                    .scene
                                    .invalidate_text_style_dependencies(&style_name);
                                self.commit_text_style_undo(i, undo);
                                self.command_line.push_output(
                                    crate::tf!(
                                        "{prefix}: '{style_name}' font set to '{font}'.",
                                        prefix = prefix,
                                        style_name = style_name,
                                        font = font
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line.push_error(
                                    crate::tf!(
                                        "{prefix}: style '{style_name}' not found.",
                                        prefix = prefix,
                                        style_name = style_name
                                    )
                                    .as_ref(),
                                );
                            }
                        }
                    }
                    "WIDTH" | "W" => {
                        // STYLE WIDTH <name> <factor>
                        let style_name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        let factor_str = parts.get(2).map(|s| s.trim()).unwrap_or("");
                        if let Ok(factor) = factor_str.parse::<f64>() {
                            let undo = self.begin_text_style_undo(
                                i,
                                "STYLE WIDTH",
                                std::slice::from_ref(&style_name),
                            );
                            if let Some(style) =
                                self.tabs[i].scene.document.text_styles.get_mut(&style_name)
                            {
                                style.width_factor = factor;
                                self.tabs[i].dirty = true;
                                self.tabs[i]
                                    .scene
                                    .invalidate_text_style_dependencies(&style_name);
                                self.commit_text_style_undo(i, undo);
                                self.command_line.push_output(
                                    crate::tf!(
                                        "{prefix}: '{style_name}' width factor set to {factor:.3}.",
                                        prefix = prefix,
                                        style_name = style_name,
                                        factor = factor
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line.push_error(
                                    crate::tf!(
                                        "{prefix}: style '{style_name}' not found.",
                                        prefix = prefix,
                                        style_name = style_name
                                    )
                                    .as_ref(),
                                );
                            }
                        } else {
                            self.command_line.push_error(
                                crate::tf!(
                                    "Usage: {prefix} WIDTH <style> <factor>",
                                    prefix = prefix
                                )
                                .as_ref(),
                            );
                        }
                    }
                    "OBLIQUE" => {
                        // STYLE OBLIQUE <name> <angle_degrees>
                        let style_name = parts.get(1).map(|s| s.trim()).unwrap_or("").to_string();
                        let angle_str = parts.get(2).map(|s| s.trim()).unwrap_or("");
                        if let Ok(deg) = angle_str.parse::<f64>() {
                            let undo = self.begin_text_style_undo(
                                i,
                                "STYLE OBLIQUE",
                                std::slice::from_ref(&style_name),
                            );
                            if let Some(style) =
                                self.tabs[i].scene.document.text_styles.get_mut(&style_name)
                            {
                                style.oblique_angle = deg.to_radians();
                                self.tabs[i].dirty = true;
                                self.tabs[i]
                                    .scene
                                    .invalidate_text_style_dependencies(&style_name);
                                self.commit_text_style_undo(i, undo);
                                self.command_line.push_output(
                                    crate::tf!(
                                        "{prefix}: '{style_name}' oblique angle set to {deg:.1}°.",
                                        prefix = prefix,
                                        style_name = style_name,
                                        deg = deg
                                    )
                                    .as_ref(),
                                );
                            } else {
                                self.command_line.push_error(
                                    crate::tf!(
                                        "{prefix}: style '{style_name}' not found.",
                                        prefix = prefix,
                                        style_name = style_name
                                    )
                                    .as_ref(),
                                );
                            }
                        } else {
                            self.command_line.push_error(
                                crate::tf!(
                                    "Usage: {prefix} OBLIQUE <style> <angle_degrees>",
                                    prefix = prefix
                                )
                                .as_ref(),
                            );
                        }
                    }
                    _ => {
                        self.command_line.push_info(crate::tf!(
                            "Usage: {prefix} LIST | NEW <name> | FONT <style> <file> | WIDTH <style> <factor> | OBLIQUE <style> <angle>", prefix = prefix
                        ).as_ref());
                    }
                }
            }

            _ => return None,
        }
        Some(self.finish_dispatch(cmd))
    }

    /// Snap to the plan view of the UCS whose rotation is `r_ucs`, straight —
    /// no "already there → flip to the opposite face" cube behaviour (#326).
    /// Enter sketch mode on the current UCS.
    ///
    /// Squaring the view up is not cosmetic: drawing on a plane seen nearly
    /// edge-on is the main way geometry ends up somewhere the user did not
    /// mean, because a few pixels of cursor travel cover a long way in
    /// world space.
    fn open_sketch(&mut self, i: usize) {
        let opened_with: std::collections::HashSet<codec::Handle> = self.tabs[i]
            .scene
            .document
            .entities()
            .map(|entity| entity.common().handle)
            .collect();
        self.tabs[i].sketch_count += 1;
        let name = format!("Sketch{}", self.tabs[i].sketch_count);
        self.tabs[i].sketch_session = Some(crate::app::document::SketchSession {
            name: name.clone(),
            previous_ucs: self.tabs[i].active_ucs.clone(),
            previous_snap_enabled: self.snapper.snap_enabled,
            opened_with,
        });
        let rotation = self.tabs[i].scene.viewcube_ucs_mat();
        self.plan_snap(i, rotation);
        self.snapper.snap_enabled = true;
        self.command_line.push_output(
            crate::tf!("{} open. Draw on the plane, then FINISHSKETCH.", name).as_ref(),
        );
    }

    /// Leave sketch mode, restoring what the sketch borrowed.
    ///
    /// Whatever was drawn becomes the "Previous" selection set, so the next
    /// EXTRUDE can take it with the Previous keyword instead of making the
    /// user reselect a profile they just finished drawing.
    fn finish_sketch(&mut self, i: usize) {
        let Some(session) = self.tabs[i].sketch_session.take() else {
            self.command_line
                .push_error(crate::t!("No sketch is open.").as_ref());
            return;
        };
        let created: Vec<codec::Handle> = self.tabs[i]
            .scene
            .document
            .entities()
            .map(|entity| entity.common().handle)
            .filter(|handle| !session.opened_with.contains(handle))
            .collect();
        self.tabs[i].active_ucs = session.previous_ucs;
        self.snapper.snap_enabled = session.previous_snap_enabled;
        self.commit_active_ucs_change(i, "FINISHSKETCH");
        if created.is_empty() {
            self.command_line.push_output(
                crate::tf!("{} closed; nothing was drawn.", session.name).as_ref(),
            );
        } else {
            let count = created.len();
            self.tabs[i].scene.prev_selection = created;
            self.command_line.push_output(
                crate::tf!(
                    "{} closed with {} object(s). EXTRUDE then Previous uses them.",
                    session.name,
                    count
                )
                .as_ref(),
            );
        }
    }

    fn plan_snap(&mut self, i: usize, r_ucs: glam::Mat4) {
        let eye_dir = r_ucs.transform_vector3(
            crate::scene::CubeRegion::Face(crate::scene::pipeline::viewcube::FACE_TOP)
                .snap_direction(),
        );
        if self.tabs[i].scene.active_viewport.is_some() {
            self.tabs[i]
                .scene
                .mutate_active_viewport_camera(|c| c.snap_to_face(eye_dir, r_ucs));
        } else {
            self.tabs[i].scene.refresh_projection_bounds();
            self.tabs[i]
                .scene
                .camera
                .borrow_mut()
                .snap_to_face(eye_dir, r_ucs);
        }
        self.tabs[i].scene.camera_generation += 1;
    }
}

impl OpenCADStudio {
    /// The drawing's own spelling of each layer a LAYER option names. A name the
    /// drawing does not have, or no name at all, is refused before anything
    /// changes.
    /// LAYER COLOR <name> <aci_index>. A negative ACI sets the colour to its magnitude
    /// and turns the layer off. Kept out of the dispatcher, whose stack frame would
    /// otherwise grow with every arm.
    fn layer_color_command(&mut self, i: usize, parts: &[String]) {
        let targets = self.layer_option_targets(i, parts.get(1..2).unwrap_or(&[]));
        match (
            parts.get(2).and_then(|value| value.trim().parse::<i16>().ok()),
            targets,
        ) {
            (Some(idx), Ok(targets)) => match layer_color_from_aci(idx) {
                None => self.command_line.push_error(&layer_color_refusal(idx)),
                Some((color, off)) => {
                    self.layer_option_change(i, "LAYER COLOR", &targets, |layer| {
                        layer.color = color;
                        layer.color_name = None;
                        layer.book_name = None;
                        if off {
                            layer.turn_off();
                        }
                    });
                    let layer_name = targets.join(", ");
                    let text = if off {
                        crate::tf!(
                            "LAYER: '{}' color set to ACI {} and turned off.",
                            layer_name,
                            idx.abs()
                        )
                    } else {
                        crate::tf!("LAYER: '{}' color set to ACI {}.", layer_name, idx)
                    };
                    self.command_line.push_output(text.as_ref());
                }
            },
            (None, Ok(_)) => {
                self.command_line
                    .push_error(crate::t!("Usage: LAYER COLOR <name> <aci_index>").as_ref());
            }
            (_, Err(message)) => self.command_line.push_error(&message),
        }
    }

    fn layer_option_targets(&self, i: usize, names: &[String]) -> Result<Vec<String>, String> {
        if names.is_empty() {
            return Err(crate::t!(LAYER_USAGE).into_owned());
        }
        names
            .iter()
            .map(|name| {
                self.tabs[i]
                    .scene
                    .document
                    .layers
                    .iter()
                    .find(|layer| layer.name.eq_ignore_ascii_case(name))
                    .map(|layer| layer.name.clone())
                    .ok_or_else(|| crate::tf!("LAYER: no layer named \"{name}\".", name = name).into_owned())
            })
            .collect()
    }

    /// The layers a freeze may change. The current layer cannot be frozen, as
    /// in AutoCAD: it is dropped from `targets` and the refusal is reported.
    pub(in crate::app) fn freezable_layers(
        &mut self,
        i: usize,
        targets: Vec<String>,
    ) -> Vec<String> {
        let current = self.tabs[i]
            .scene
            .document
            .header
            .current_layer_name
            .clone();
        if targets
            .iter()
            .any(|name| name.eq_ignore_ascii_case(&current))
        {
            self.command_line
                .push_error(crate::t!("Cannot freeze the current layer.").as_ref());
        }
        targets
            .into_iter()
            .filter(|name| !name.eq_ignore_ascii_case(&current))
            .collect()
    }

    pub(in crate::app) fn layer_change_is_visibility_only(
        before: &codec::tables::Layer,
        after: &codec::tables::Layer,
    ) -> bool {
        let mut flags_only = before.clone();
        flags_only.flags.off = after.flags.off;
        flags_only.flags.frozen = after.flags.frozen;
        flags_only == *after
    }

    /// Applies one change to the named layers as one undo step, then refreshes
    /// everything that shows them.
    fn layer_option_change(
        &mut self,
        i: usize,
        label: &str,
        targets: &[String],
        change: impl Fn(&mut codec::tables::Layer),
    ) {
        let undo = self.begin_layer_undo(i, label, targets);
        for name in targets {
            if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                change(layer);
            }
        }
        self.tabs[i].scene.invalidate_layer_visibility(targets);
        if !matches!(
            label,
            "LAYER ON" | "LAYER OFF" | "LAYER FREEZE" | "LAYER THAW"
        ) {
            self.tabs[i].scene.invalidate_layer_dependencies(targets);
        }
        self.tabs[i].dirty = true;
        self.commit_layer_undo(i, undo);
        self.refresh_layer_panel();
        self.refresh_properties();
    }

    /// Makes `name` the drawing's current layer, the same way LAYMCUR does.
    fn make_layer_current(&mut self, i: usize, name: &str) {
        // Store the table's own spelling (lookups ignore case), so new objects
        // land on the layer the table names.
        let (name, handle) = match self.tabs[i].scene.document.layers.get(name) {
            Some(layer) => (layer.name.clone(), layer.handle),
            None => (name.to_string(), codec::types::Handle::NULL),
        };
        self.tabs[i].scene.document.header.current_layer_name = name.clone();
        self.tabs[i].scene.document.header.current_layer_handle = handle;
        self.tabs[i].active_layer = name.clone();
        self.ribbon.active_layer = name.clone();
        self.tabs[i].layers.current_layer = name;
    }

    /// Opens the LAYER option menu, which a bare `LAYER` opens, and the session
    /// that returns to it after each option.
    pub(in crate::app) fn start_layer_option_menu(&mut self, i: usize) {
        let menu = LayerOptionMenu;
        self.command_line.push_info(&menu.prompt());
        self.command_line.set_step_options(menu.options());
        self.tabs[i].active_cmd = Some(Box::new(menu));
        self.tabs[i].layer_menu_session = true;
    }

    /// Starts the step prompts of a LAYER option typed without its answers.
    fn start_layer_option_prompt(&mut self, i: usize, option: &'static str) {
        let document = &self.tabs[i].scene.document;
        let layers = document.layers.iter().map(|layer| layer.name.clone()).collect();
        let linetypes = document.line_types.iter().map(|lt| lt.name.clone()).collect();
        let prompt = LayerOptionPrompt::new(option, layers, linetypes);
        self.command_line.push_info(&prompt.prompt());
        self.command_line.set_step_options(prompt.options());
        self.tabs[i].active_cmd = Some(Box::new(prompt));
    }
}

#[cfg(test)]
mod tests {
    use crate::app::test_outcome::{reply_ok, reply_refused, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;

    fn run(app: &mut OpenCADStudio, cmd: &str) {
        let line = serde_json::json!({ "op": "run", "cmd": cmd }).to_string();
        reply_ok(&app.automation_op(&line));
    }

    fn run_refused(app: &mut OpenCADStudio, cmd: &str, expected: &str) {
        let line = serde_json::json!({ "op": "run", "cmd": cmd }).to_string();
        reply_refused(&app.automation_op(&line), expected);
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        app
    }

    fn add_layer(app: &mut OpenCADStudio, name: &str) {
        let i = app.active_tab;
        let mut layer = codec::tables::Layer::new(name);
        layer.handle = app.tabs[i].scene.document.allocate_handle();
        let _ = app.tabs[i].scene.document.layers.add(layer);
    }

    fn layer(app: &OpenCADStudio, name: &str) -> codec::tables::Layer {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .get(name)
            .expect("layer exists")
            .clone()
    }

    fn has_layer(app: &OpenCADStudio, name: &str) -> bool {
        let i = app.active_tab;
        app.tabs[i].scene.document.layers.get(name).is_some()
    }

    fn last_error(app: &OpenCADStudio) -> String {
        app.command_line.last_error.clone().unwrap_or_default()
    }

    #[test]
    fn layer_make_takes_a_quoted_name_and_makes_it_current() {
        let mut app = fresh_app();
        let i = app.active_tab;

        run(&mut app, r#"LAYER MAKE "Wall Hatch""#);

        assert!(has_layer(&app, "Wall Hatch"), "the quoted name keeps its space");
        assert_eq!(app.tabs[i].active_layer, "Wall Hatch");
        assert_eq!(
            app.tabs[i].scene.document.header.current_layer_name,
            "Wall Hatch",
            "the header's current layer follows MAKE"
        );
    }

    #[test]
    fn layer_ltype_lweight_and_plot_apply_to_a_quoted_layer_list() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "Wall Hatch");
        add_layer(&mut app, "Walls");
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("Walls")
            .expect("Walls")
            .line_type = "Other".to_string();

        run(&mut app, r#"LAYER LTYPE Continuous "Wall Hatch" Walls"#);
        run(&mut app, r#"LAYER LWEIGHT 0.25 "Wall Hatch" Walls"#);
        run(&mut app, r#"LAYER PLOT No "Wall Hatch""#);

        for name in ["Wall Hatch", "Walls"] {
            assert_eq!(layer(&app, name).line_type, "Continuous", "{name} linetype");
            assert_eq!(
                layer(&app, name).line_weight,
                codec::types::LineWeight::from_value(25),
                "{name} lineweight"
            );
        }
        assert!(!layer(&app, "Wall Hatch").is_plottable, "PLOT No stops plotting");
        assert!(layer(&app, "Walls").is_plottable, "a layer not named keeps its plot setting");
    }

    #[test]
    fn layer_refusals_are_named_and_change_nothing() {
        let mut app = fresh_app();
        add_layer(&mut app, "Walls");
        let before = layer(&app, "Walls");

        run_refused(&mut app, "LAYER OFF Walls Ghost", "no layer named \"Ghost\"");
        assert!(last_error(&app).contains("Ghost"), "{}", last_error(&app));
        assert_eq!(layer(&app, "Walls").is_off(), before.is_off(), "validate every name first");

        run_refused(&mut app, "LAYER LTYPE NoSuchLine Walls", "no linetype named \"NoSuchLine\"");
        assert!(last_error(&app).contains("NoSuchLine"), "{}", last_error(&app));

        run_refused(&mut app, "LAYER LWEIGHT 0.33 Walls", "is not a standard lineweight");
        assert!(last_error(&app).contains("0.33"), "{}", last_error(&app));
        assert_eq!(layer(&app, "Walls").line_weight, before.line_weight);

        run_refused(&mut app, "LAYER PLOT Maybe Walls", "use Plot or No, not \"Maybe\"");
        assert!(last_error(&app).contains("Maybe"), "{}", last_error(&app));

        run_refused(&mut app, "LAYER FROB Walls", "unknown option \"FROB\"");
        assert!(last_error(&app).contains("FROB"), "{}", last_error(&app));

        run_refused(&mut app, r#"LAYER MAKE "Wall"#, "a quoted name needs a closing quote");
        assert!(last_error(&app).contains("quote"), "{}", last_error(&app));
        assert!(!has_layer(&app, "Wall"), "an unclosed quote creates nothing");
    }

    #[test]
    fn layer_option_is_one_undo_step() {
        let mut app = fresh_app();
        add_layer(&mut app, "Walls");
        assert!(!layer(&app, "Walls").is_off());

        run(&mut app, "LAYER OFF Walls");
        assert!(layer(&app, "Walls").is_off());

        let _ = app.update(Message::Undo);
        assert!(!layer(&app, "Walls").is_off(), "one undo brings the layer back on");
    }

    #[test]
    fn layer_flag_commands_and_history_keep_memos_and_patch_residents() {
        use crate::scene::layer_visibility_index_tests::{assert_layer_caches, warm_layer_caches};
        use codec::{entities::Line, types::Vector3, EntityType};
        for command in [
            "-LAYER OFF Walls",
            "-LAYER FREEZE Walls",
            "-LAYER LOCK Walls",
            "-LAYER COLOR Walls 1",
        ] {
            let mut app = fresh_app();
            let i = app.active_tab;
            add_layer(&mut app, "Walls");
            let mut line = Line::from_points(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
            line.common.layer = "Walls".to_string();
            let handle = app.tabs[i].scene.add_entity(EntityType::Line(line));
            // One of three lines disappears: 1/3 stays below the resident
            // patcher's half-capacity compaction threshold.
            for y in [2.0, 4.0] {
                app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
                    Vector3::new(0.0, y, 0.0), Vector3::new(10.0, y, 0.0),
                )));
            }
            app.tabs[i].scene.replace_selection_exact(&[handle]);
            let before = warm_layer_caches(&app.tabs[i].scene, handle);
            // LOCK fades the layer's wires (tess `fade_if_locked`), so it restyles.
            let visibility_only = command.contains("OFF") || command.contains("FREEZE");
            run(&mut app, command);
            assert_layer_caches(&app.tabs[i].scene, handle, &before, visibility_only);
            let hidden = command.contains("OFF") || command.contains("FREEZE");
            if hidden {
                assert!(!app.tabs[i].scene.selected.contains(&handle), "a hidden layer leaves the selection");
            }

            let before = warm_layer_caches(&app.tabs[i].scene, handle);
            succeeds(&mut app, |app| app.update(Message::Undo));
            assert_layer_caches(&app.tabs[i].scene, handle, &before, visibility_only);
            assert!(app.tabs[i].scene.selected.contains(&handle));

            let before = warm_layer_caches(&app.tabs[i].scene, handle);
            succeeds(&mut app, |app| app.update(Message::Redo));
            assert_layer_caches(&app.tabs[i].scene, handle, &before, visibility_only);
            if hidden {
                assert!(!app.tabs[i].scene.selected.contains(&handle), "a hidden layer leaves the selection");
            }
        }
    }

    #[test]
    fn layer_step_prompts_take_each_answer_on_its_own_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "Walls");

        succeeds(&mut app, |a| a.run_command_line("LAYER MAKE"));
        assert!(app.tabs[i].active_cmd.is_some(), "LAYER MAKE asks for the name");
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("Wall Hatch".to_string())));
        assert!(app.tabs[i].active_cmd.is_none());
        assert!(has_layer(&app, "Wall Hatch"));

        // Both layers start on another linetype, so the change is visible.
        for name in ["Walls", "Wall Hatch"] {
            app.tabs[i]
                .scene
                .document
                .layers
                .get_mut(name)
                .expect("layer exists")
                .line_type = "Other".to_string();
        }

        succeeds(&mut app, |a| a.run_command_line("LAYER LTYPE"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("Continuous".to_string())));
        assert!(app.tabs[i].active_cmd.is_some(), "LAYER LTYPE then asks for the layers");
        // The layer list is comma-separated, as its prompt says.
        succeeds(&mut app, |a| a.feed_command(StepInput::Text(r#""Wall Hatch", Walls"#.to_string())));
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(layer(&app, "Walls").line_type, "Continuous");
        assert_eq!(layer(&app, "Wall Hatch").line_type, "Continuous");
    }

    /// Types `text` the way the window does: each change sends the whole field.
    /// A space typed at a Command prompt submits the token before it, and a
    /// space at a free-text prompt stays in the name.
    fn type_text(app: &mut OpenCADStudio, text: &str) {
        let value = format!("{}{}", app.command_line.input, text);
        let _ = app.update(Message::CommandInput(value));
    }

    fn press_space(app: &mut OpenCADStudio) {
        type_text(app, " ");
    }

    fn press_enter(app: &mut OpenCADStudio) {
        let _ = app.update(Message::CommandLineSubmit);
    }

    fn clear_input(app: &mut OpenCADStudio) {
        let _ = app.update(Message::CommandInput(String::new()));
    }

    fn active_prompt(app: &OpenCADStudio) -> String {
        let i = app.active_tab;
        app.tabs[i]
            .active_cmd
            .as_ref()
            .map(|cmd| cmd.prompt())
            .unwrap_or_default()
    }

    /// Types a bare `LAYER` and Space, which opens the option menu.
    fn open_layer_menu(app: &mut OpenCADStudio) {
        type_text(app, "LAYER");
        press_space(app);
        assert!(
            active_prompt(app).contains("Enter an option"),
            "{}",
            active_prompt(app)
        );
    }

    /// Picks a menu option by typing its word and Space, as the window does.
    fn pick_option(app: &mut OpenCADStudio, word: &str) {
        type_text(app, word);
        press_space(app);
    }

    #[test]
    fn layer_menu_takes_a_name_with_a_space_typed_on_the_command_line() {
        let mut app = fresh_app();
        let i = app.active_tab;

        type_text(&mut app, "LAYER");
        press_space(&mut app);
        assert!(
            active_prompt(&app).contains("Enter an option"),
            "bare LAYER opens the option menu"
        );
        let keywords: Vec<String> = app.tabs[i]
            .active_cmd
            .as_ref()
            .expect("the menu is active")
            .options()
            .into_iter()
            .map(|option| option.keyword)
            .collect();
        for keyword in [
            "?", "MAKE", "SET", "NEW", "ON", "OFF", "COLOR", "LTYPE", "LWEIGHT", "PLOT", "FREEZE",
            "THAW", "LOCK", "UNLOCK",
        ] {
            assert!(
                keywords.iter().any(|k| k == keyword),
                "{keyword} is a menu button"
            );
        }

        type_text(&mut app, "MAKE");
        press_space(&mut app);
        assert!(app.is_free_text_active(), "the name is typed as free text");
        assert!(
            active_prompt(&app).contains("layer name"),
            "{}",
            active_prompt(&app)
        );

        type_text(&mut app, "Wall");
        press_space(&mut app);
        type_text(&mut app, "Hatch");
        press_enter(&mut app);

        assert!(has_layer(&app, "Wall Hatch"), "the name keeps its space");
        assert_eq!(app.tabs[i].active_layer, "Wall Hatch");
        assert!(
            active_prompt(&app).contains("Enter an option"),
            "the option is done and the menu asks again: {}",
            active_prompt(&app)
        );
        press_enter(&mut app);
        assert!(
            app.tabs[i].active_cmd.is_none(),
            "only Enter at the option prompt ends LAYER"
        );
    }

    #[test]
    fn layer_option_lists_take_comma_separated_names_with_quotes() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "Wall Hatch");
        add_layer(&mut app, "Walls");
        add_layer(&mut app, "Hatch, Old");

        open_layer_menu(&mut app);
        pick_option(&mut app, "OFF");
        type_text(&mut app, "\"Wall Hatch\", \"Hatch, Old\"");
        press_enter(&mut app);
        assert!(
            layer(&app, "Wall Hatch").is_off(),
            "a quoted name keeps its space"
        );
        assert!(
            layer(&app, "Hatch, Old").is_off(),
            "a quoted name keeps its comma"
        );
        assert!(
            !layer(&app, "Walls").is_off(),
            "a layer not in the list keeps its state"
        );
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);
        assert!(app.tabs[i].active_cmd.is_none());

        open_layer_menu(&mut app);
        pick_option(&mut app, "ON");
        type_text(&mut app, "Wall Hatch, Walls");
        press_enter(&mut app);
        assert!(
            !layer(&app, "Wall Hatch").is_off(),
            "unquoted names separated by a comma"
        );
        assert!(!layer(&app, "Walls").is_off());
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);
        assert!(app.tabs[i].active_cmd.is_none());
    }

    #[test]
    fn layer_options_with_two_answers_take_both_from_the_command_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "Walls");
        add_layer(&mut app, "Wall Hatch");
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("Walls")
            .expect("Walls")
            .line_type = "Other".to_string();

        open_layer_menu(&mut app);
        pick_option(&mut app, "LTYPE");
        type_text(&mut app, "Continuous");
        press_enter(&mut app);
        assert!(
            active_prompt(&app).contains("layer name(s)"),
            "{}",
            active_prompt(&app)
        );
        type_text(&mut app, "Walls, Wall Hatch");
        press_enter(&mut app);
        assert_eq!(layer(&app, "Walls").line_type, "Continuous");
        assert_eq!(layer(&app, "Wall Hatch").line_type, "Continuous");
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);
        assert!(app.tabs[i].active_cmd.is_none());

        open_layer_menu(&mut app);
        pick_option(&mut app, "COLOR");
        type_text(&mut app, "Wall Hatch");
        press_enter(&mut app);
        assert!(
            active_prompt(&app).contains("color number"),
            "{}",
            active_prompt(&app)
        );
        type_text(&mut app, "3");
        press_space(&mut app);
        assert_eq!(
            layer(&app, "Wall Hatch").color,
            codec::types::Color::from_index(3)
        );
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);
        assert!(app.tabs[i].active_cmd.is_none());

        open_layer_menu(&mut app);
        pick_option(&mut app, "NEW");
        type_text(&mut app, "Annotations");
        press_enter(&mut app);
        assert!(has_layer(&app, "Annotations"));
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);

        open_layer_menu(&mut app);
        pick_option(&mut app, "SET");
        type_text(&mut app, "Annotations");
        press_enter(&mut app);
        assert_eq!(app.tabs[i].layers.current_layer, "Annotations");
    }

    #[test]
    fn layer_menu_lists_on_question_mark_and_stays_open_on_a_wrong_word() {
        let mut app = fresh_app();
        let i = app.active_tab;
        add_layer(&mut app, "Walls");

        type_text(&mut app, "LAYER");
        press_space(&mut app);
        type_text(&mut app, "FROB");
        press_space(&mut app);
        assert!(last_error(&app).contains("FROB"), "{}", last_error(&app));
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "a wrong option keeps the menu open"
        );

        clear_input(&mut app);
        type_text(&mut app, "?");
        press_enter(&mut app);
        assert!(
            app.tabs[i].active_cmd.is_none(),
            "? lists the layers and ends"
        );
        assert!(
            app.command_line
                .history
                .iter()
                .any(|entry| entry.text.contains("Walls(on)")),
            "the list names Walls"
        );

        type_text(&mut app, "LAYER");
        press_space(&mut app);
        press_enter(&mut app);
        assert!(
            app.tabs[i].active_cmd.is_none(),
            "Enter at the option prompt ends the command"
        );
    }

    #[test]
    fn layer_name_prompts_refuse_a_broken_name_and_keep_asking() {
        let mut app = fresh_app();
        let i = app.active_tab;

        type_text(&mut app, "LAYER");
        press_space(&mut app);
        type_text(&mut app, "MAKE");
        press_space(&mut app);

        type_text(&mut app, "\"Wall");
        press_enter(&mut app);
        assert!(last_error(&app).contains("quote"), "{}", last_error(&app));
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "the name prompt stays open"
        );
        assert!(!has_layer(&app, "Wall"), "an unclosed quote makes nothing");

        clear_input(&mut app);
        type_text(&mut app, "\"\"");
        press_enter(&mut app);
        assert!(last_error(&app).contains("empty"), "{}", last_error(&app));
        assert!(
            app.tabs[i].active_cmd.is_some(),
            "an empty name keeps the prompt open"
        );

        clear_input(&mut app);
        type_text(&mut app, "Walls");
        press_enter(&mut app);
        assert!(has_layer(&app, "Walls"));
        assert!(active_prompt(&app).contains("Enter an option"));
        press_enter(&mut app);
        assert!(app.tabs[i].active_cmd.is_none());
    }

    #[test]
    fn layer_one_line_forms_and_aliases_still_run_as_one_line() {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.command_aliases
            .insert("LY".to_string(), "LAYER".to_string());

        succeeds(&mut app, |a| a.run_command_line(r#"LY MAKE "Wall Hatch""#));
        assert!(
            has_layer(&app, "Wall Hatch"),
            "an alias of LAYER runs the whole line"
        );
        assert!(app.tabs[i].active_cmd.is_none());

        succeeds(&mut app, |a| a.run_command_line("LAYER NEW"));
        assert!(
            active_prompt(&app).contains("layer name"),
            "a bare option word asks for its answers"
        );
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("Annotations".to_string())));
        assert!(has_layer(&app, "Annotations"));
        assert!(app.tabs[i].active_cmd.is_none());
    }

    #[test]
    fn new_table_and_mline_styles_keep_their_handles_from_being_reissued() {
        use codec::objects::{ObjectType, TableStyle};
        let mut app = fresh_app();
        let i = app.active_tab;

        run(&mut app, "TABLESTYLE NEW Bar");
        run(&mut app, "MLSTYLE NEW Foo");

        let doc = &mut app.tabs[i].scene.document;
        let style_handles: Vec<codec::Handle> = doc
            .objects
            .iter()
            .filter(|(_, o)| match o {
                ObjectType::TableStyle(s) => s.name == "Bar",
                ObjectType::MLineStyle(s) => s.name == "Foo",
                _ => false,
            })
            .map(|(h, _)| *h)
            .collect();
        assert_eq!(style_handles.len(), 2, "both new styles are stored");

        let next = doc.allocate_handle();
        assert!(
            !style_handles.contains(&next),
            "the allocator must not hand out a handle that a new style already holds"
        );
        let before = doc.objects.len();
        doc.objects.insert(next, ObjectType::TableStyle(TableStyle::standard()));
        assert_eq!(doc.objects.len(), before + 1, "the insert adds a record");
        for handle in &style_handles {
            assert!(doc.objects.contains_key(handle), "a style was replaced by a later insert");
        }
    }

    #[test]
    fn a_multileader_style_name_that_differs_only_in_case_is_a_duplicate() {
        let mut app = fresh_app();
        run(&mut app, "MLEADERSTYLE NEW Foo");
        run_refused(&mut app, "MLEADERSTYLE NEW FOO", "'FOO' already exists");
        assert!(
            last_error(&app).contains("already exists"),
            "FOO is refused as a second copy of Foo: {:?}",
            app.command_line.last_error
        );
        let i = app.active_tab;
        let count = app.tabs[i]
            .scene
            .document
            .objects
            .values()
            .filter(|o| matches!(o, codec::objects::ObjectType::MultiLeaderStyle(s) if s.name.eq_ignore_ascii_case("foo")))
            .count();
        assert_eq!(count, 1, "only one style of that name exists");
    }

    #[test]
    fn new_table_style_on_a_loaded_drawing_stays_above_handle_seed() {
        use codec::objects::{ObjectType, TableStyle};
        let mut app = fresh_app();
        let i = app.active_tab;

        // A DWG-loaded object sits at the handle the old peek would return,
        // and HANDSEED is above it.
        let doc = &mut app.tabs[i].scene.document;
        let peeked = doc.next_handle();
        let mut loaded = TableStyle::standard();
        loaded.name = "Loaded".to_string();
        loaded.handle = codec::Handle::new(peeked);
        doc.objects
            .insert(codec::Handle::new(peeked), ObjectType::TableStyle(loaded));
        doc.header.handle_seed = peeked + 10;

        run(&mut app, "TABLESTYLE NEW Bar");

        let doc = &app.tabs[i].scene.document;
        match doc.objects.get(&codec::Handle::new(peeked)) {
            Some(ObjectType::TableStyle(s)) => assert_eq!(s.name, "Loaded"),
            _ => panic!("the loaded object at the peeked handle was replaced"),
        }
        let bar = doc
            .objects
            .values()
            .find_map(|o| match o {
                ObjectType::TableStyle(s) if s.name == "Bar" => Some(s.handle),
                _ => None,
            })
            .expect("TABLESTYLE NEW stores Bar");
        assert!(
            bar.value() >= peeked + 10,
            "the new style takes a handle at or above HANDSEED"
        );
    }

    /// IN1-020: the UCS origin echo takes the drawing's LUPREC, not a fixed four
    /// decimals.
    #[test]
    fn ucs_origin_echo_uses_luprec() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        succeeds(&mut app, |a| a.run_command_line("SETVAR LUPREC 2"));
        succeeds(&mut app, |a| a.run_command_line("UCS ORIGIN 1.5,2.25,0"));
        let text = app.command_line.history_plain_text();
        assert!(
            text.contains("UCS origin set to (1.50, 2.25, 0.00)."),
            "{text}"
        );
    }
}
