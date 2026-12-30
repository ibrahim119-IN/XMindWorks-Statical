// VPLAYER — per-viewport layer properties, in AutoCAD's option flow:
//
//   VPLAYER
//   Enter an option [?/Color/Ltype/LWeight/TRansparency/Freeze/Thaw/Reset/reMoveoverrides/Newfrz/Vpvisdflt]:
//
// Each option asks for its value (where it has one), then the layer names, then
// the viewports: Enter or Current (the active viewport), All, or eXcept current.
// Enter at the option prompt ends the command. A typed option with its
// arguments runs at once, as before: `F VPL1`, `F ALL VPL1`, `T VPL1`.
//
// Object selection of layers and the Select viewports choice are not offered
// yet; they are reported when typed.

use crate::t;
use codec::types::{Color, LineWeight, Transparency};
use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdResult, VpLayerEdit, VpTarget};
use crate::scene::model::wire_model::WireModel;
use crate::scene::vp_layer::{VpLayerKind, VpLayerValue};

/// The option the user chose, with what it still needs.
#[derive(Clone, Debug)]
enum Op {
    Value(VpLayerValue),
    Freeze,
    Thaw,
    Reset,
    Remove(Vec<VpLayerKind>),
    /// Vpvisdflt: the layers' default viewport visibility, asked after the layers.
    Visibility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    Option,
    /// Colour: `T` for true colour, or a colour number.
    ColorChoice,
    /// Colour: "Red,Green,Blue:".
    ColorRgb,
    Linetype,
    LineWeight,
    Transparency,
    /// reMoveoverrides: which kind to remove.
    RemoveChoice,
    Layers,
    Viewports,
    Visibility,
    /// Newfrz: names of new layers.
    NewLayers,
    /// PStyle: the plot style name for the layers.
    PlotStyleName,
    /// Select option: the viewports picked as objects.
    ViewportSelect,
    /// Blank layer answer: the layers of the objects picked.
    LayerSelect,
}

pub struct VplayerCommand {
    vp_handle: Handle,
    stage: Stage,
    op: Option<Op>,
    layers: Vec<String>,
    /// An ALL with no layer names still asks for them, and keeps All for the viewports.
    op_target_all: bool,
    /// Objects picked by object selection (a gathering stage), before they are used.
    selected: Vec<Handle>,
    /// Objects whose layers the edit names.
    layer_objects: Vec<Handle>,
}

impl VplayerCommand {
    fn gathering(&self) -> bool {
        matches!(self.stage, Stage::ViewportSelect | Stage::LayerSelect)
    }

    pub fn new(vp_handle: Handle) -> Self {
        Self {
            vp_handle,
            stage: Stage::Option,
            op: None,
            layers: Vec::new(),
            op_target_all: false,
            selected: Vec::new(),
            layer_objects: Vec::new(),
        }
    }

    fn reset(&mut self) {
        self.stage = Stage::Option;
        self.op = None;
        self.layers.clear();
        self.op_target_all = false;
        self.selected.clear();
        self.layer_objects.clear();
    }

    fn stage_prompt(&self) -> String {
        match self.stage {
            Stage::Option => t!("Enter an option [?/Color/Ltype/LWeight/TRansparency/Freeze/Thaw/Reset/reMoveoverrides/Newfrz/Vpvisdflt]:").into_owned(),
            Stage::ColorChoice => t!("New color [Truecolor/COlorbook]:").into_owned(),
            Stage::ColorRgb => t!("Red,Green,Blue:").into_owned(),
            Stage::Linetype => t!("Enter linetype name:").into_owned(),
            Stage::LineWeight => t!("Enter lineweight (0.0mm - 2.11mm):").into_owned(),
            Stage::Transparency => t!("Enter transparency value (0-90):").into_owned(),
            Stage::RemoveChoice => t!("Enter an option [Color/Ltype/LWeight/PStyle/TRansparency/All]:").into_owned(),
            Stage::Layers => match &self.op {
                Some(Op::Freeze) => t!("Enter layer name(s) to freeze or <specify layers by object selection>:").into_owned(),
                Some(Op::Thaw) => t!("Enter layer name(s) to thaw or <specify layers by object selection>:").into_owned(),
                Some(Op::Reset) => t!("Enter layer name(s) to reset or <specify layers by object selection>:").into_owned(),
                Some(Op::Visibility) => t!("Enter layer name(s) to change viewport visibility or <specify layers by object selection>:").into_owned(),
                _ => t!("Enter layer name(s) to receive VP property override or <specify layers by object selection>:").into_owned(),
            },
            Stage::Viewports => t!("Specify viewport(s) [All/Select/Current/eXcept current] <Current>:").into_owned(),
            Stage::Visibility => t!("Enter a viewport visibility option [Frozen/Thawed] <Thawed>:").into_owned(),
            Stage::NewLayers => t!("Enter name(s) of new layers frozen in all viewports:").into_owned(),
            Stage::ViewportSelect | Stage::LayerSelect => t!("Select objects:").into_owned(),
            Stage::PlotStyleName => t!("Enter Plot Style Name or [?] <Normal>:").into_owned(),
        }
    }

    /// The layer names a line holds: commas or spaces separate them.
    fn layer_names(text: &str) -> Vec<String> {
        text.split(|c: char| c == ',' || c.is_whitespace())
            .map(str::trim)
            .filter(|name| !name.is_empty())
            .map(str::to_string)
            .collect()
    }

    /// Finish the pending operation: a layer edit that needs viewports asks
    /// for them first; the rest is ready now.
    fn ready_to_apply(&mut self, target: VpTarget) -> CmdResult {
        let op = self.op.take().unwrap_or(Op::Reset);
        let layers = std::mem::take(&mut self.layers);
        let layer_objects = std::mem::take(&mut self.layer_objects);
        self.reset();
        let edit = match op {
            Op::Value(value) => VpLayerEdit::Value(value),
            Op::Freeze => VpLayerEdit::Freeze(true),
            Op::Thaw => VpLayerEdit::Freeze(false),
            Op::Reset => VpLayerEdit::Reset,
            Op::Remove(kinds) => VpLayerEdit::Remove(kinds),
            Op::Visibility => unreachable!("visibility is applied without viewports"),
        };
        CmdResult::VpLayerEdit {
            target,
            edit,
            layers,
            layer_objects,
        }
    }

    fn target_from(&self, text: &str) -> Result<VpTarget, String> {
        let word = text.trim().to_ascii_uppercase();
        match word.as_str() {
            "" | "C" | "CURRENT" => Ok(VpTarget::Current(self.vp_handle)),
            "A" | "ALL" => Ok(VpTarget::All),
            "E" | "EXCEPT" | "EXCEPT CURRENT" => Ok(VpTarget::AllExcept(self.vp_handle)),
| "SELECT" => Err(t!("VPLAYER: choosing viewports by picking is not offered yet; use Current, All or eXcept current.").into_owned()),
            _ => Err(t!("VPLAYER: enter Current, All or eXcept current.").into_owned()),
        }
    }

    /// Start an option from the option prompt. A typed `F` or `T` with its layer
    /// names (and an optional ALL) runs at once.
    fn start_option(&mut self, text: &str) -> Option<CmdResult> {
        let trimmed = text.trim();
        let (first, rest) = match trimmed.split_once(char::is_whitespace) {
            Some((first, rest)) => (first, rest.trim().to_string()),
            None => (trimmed, String::new()),
        };
        let word = first.to_ascii_uppercase();
        let op = match word.as_str() {
            "C" | "COLOR" => {
                self.stage = Stage::ColorChoice;
                return None;
            }
            "LT" | "LTYPE" => {
                self.stage = Stage::Linetype;
                return None;
            }
            "LW" | "LWEIGHT" => {
                self.stage = Stage::LineWeight;
                return None;
            }
            "TR" | "TRANSPARENCY" => {
                self.stage = Stage::Transparency;
                return None;
            }
            "M" | "REMOVEOVERRIDES" => {
                self.stage = Stage::RemoveChoice;
                return None;
            }
            "N" | "NEWFRZ" => {
                self.op = None;
                self.stage = Stage::NewLayers;
                return None;
            }
            "V" | "VPVISDFLT" => Op::Visibility,
            "P" | "PSTYLE" => {
                self.stage = Stage::PlotStyleName;
                return None;
            }
            "F" | "FREEZE" => Op::Freeze,
            "T" | "THAW" => Op::Thaw,
            "R" | "RESET" => Op::Reset,
            "?" => return Some(CmdResult::ReportMeasurement(self.stage_prompt())),
            _ => {
                return Some(CmdResult::ReportError(
                    t!("VPLAYER: that is not an option; choose one from the list.").into_owned(),
                ))
            }
        };
        self.op = Some(op);
        // `F ALL VPL1` and `F VPL1` run at once; with no layer names the
        // layer prompt follows.
        if matches!(self.op, Some(Op::Freeze | Op::Thaw | Op::Reset)) {
            let (target, names) = match rest.split_whitespace().next() {
                Some(first) if first.eq_ignore_ascii_case("ALL") => {
                    (VpTarget::All, rest[first.len()..].trim().to_string())
                }
                _ => (VpTarget::Current(self.vp_handle), rest.clone()),
            };
            let layers = Self::layer_names(&names);
            if !layers.is_empty() {
                self.layers = layers;
                return Some(self.ready_to_apply(target));
            }
            if matches!(target, VpTarget::All) {
                // An ALL with no names still asks for them, keeping All.
                self.stage = Stage::Layers;
                self.layers.clear();
                self.op_target_all = true;
                return None;
            }
        }
        self.stage = Stage::Layers;
        None
    }
}

impl CadCommand for VplayerCommand {
    fn name(&self) -> &'static str {
        "VPLAYER"
    }

    fn prompt(&self) -> String {
        self.stage_prompt()
    }

    fn wants_text_input(&self) -> bool {
        !self.gathering()
    }

    fn is_selection_gathering(&self) -> bool {
        self.gathering()
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        // The selection engine holds the picked set; Enter takes it.
        if self.gathering() {
            self.selected = handles;
        }
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let text = text.trim();
        match self.stage {
            Stage::Option => {
                if text.is_empty() {
                    return Some(CmdResult::Cancel);
                }
                self.start_option(text).or(Some(CmdResult::ShowPrompt))
            }
            Stage::ColorChoice => {
                if text.is_empty() {
                    return Some(CmdResult::ShowPrompt);
                }
                if text.eq_ignore_ascii_case("T") || text.eq_ignore_ascii_case("TRUECOLOR") {
                    self.stage = Stage::ColorRgb;
                    return Some(CmdResult::ShowPrompt);
                }
                match text.parse::<u8>() {
                    Ok(index @ 1..=255) => {
                        self.op = Some(Op::Value(VpLayerValue::Color(Color::Index(index))));
                        self.stage = Stage::Layers;
                        Some(CmdResult::ShowPrompt)
                    }
                    _ => Some(CmdResult::ReportError(
                        t!("A color number or standard color name is required.").into_owned(),
                    )),
                }
            }
            Stage::ColorRgb => {
                let parts: Vec<Result<u8, _>> =
                    text.split(',').map(|p| p.trim().parse::<u8>()).collect();
                match parts.as_slice() {
                    [Ok(r), Ok(g), Ok(b)] => {
                        let color = Color::from_rgb(*r, *g, *b);
                        self.op = Some(Op::Value(VpLayerValue::Color(color)));
                        self.stage = Stage::Layers;
                        Some(CmdResult::ShowPrompt)
                    }
                    _ => Some(CmdResult::ReportError(
                        t!("Enter red, green and blue values from 0 to 255, separated by commas.")
                            .into_owned(),
                    )),
                }
            }
            Stage::Linetype => {
                if text.is_empty() {
                    return Some(CmdResult::ShowPrompt);
                }
                self.op = Some(Op::Value(VpLayerValue::Linetype(text.to_string())));
                self.stage = Stage::Layers;
                Some(CmdResult::ShowPrompt)
            }
            Stage::LineWeight => match text.parse::<f64>() {
                Ok(mm) if mm.is_finite() && (0.0..=2.11).contains(&mm) => {
                    let hundredths = (mm * 100.0).round() as i16;
                    let weight = LineWeight::from_value(hundredths);
                    self.op = Some(Op::Value(VpLayerValue::LineWeight(weight)));
                    self.stage = Stage::Layers;
                    Some(CmdResult::ShowPrompt)
                }
                _ => Some(CmdResult::ReportError(
                    t!("Enter a lineweight from 0.0mm to 2.11mm.").into_owned(),
                )),
            },
            Stage::Transparency => match text.parse::<u32>() {
                Ok(percent) if percent <= 90 => {
                    let transparency = Transparency::from_percent(f64::from(percent) / 100.0);
                    self.op = Some(Op::Value(VpLayerValue::Transparency(transparency)));
                    self.stage = Stage::Layers;
                    Some(CmdResult::ShowPrompt)
                }
                _ => Some(CmdResult::ReportError(
                    t!("Enter a transparency value from 0 to 90.").into_owned(),
                )),
            },
            Stage::RemoveChoice => {
                let kinds = match text.to_ascii_uppercase().as_str() {
                    "C" | "COLOR" => vec![VpLayerKind::Color],
                    "LT" | "LTYPE" => vec![VpLayerKind::Linetype],
                    "LW" | "LWEIGHT" => vec![VpLayerKind::LineWeight],
                    "TR" | "TRANSPARENCY" => vec![VpLayerKind::Transparency],
                    "A" | "ALL" => vec![
                        VpLayerKind::Color,
                        VpLayerKind::Linetype,
                        VpLayerKind::LineWeight,
                        VpLayerKind::Transparency,
                    ],
                    "P" | "PSTYLE" => vec![VpLayerKind::PlotStyle],
                    _ => {
                        return Some(CmdResult::ReportError(
                            t!("VPLAYER: choose Color, Ltype, LWeight, TRansparency or All.")
                                .into_owned(),
                        ))
                    }
                };
                self.op = Some(Op::Remove(kinds));
                self.stage = Stage::Layers;
                Some(CmdResult::ShowPrompt)
            }
            Stage::Layers => {
                let layers = Self::layer_names(text);
                if layers.is_empty() {
                    // A blank answer asks for the layers of the objects picked.
                    self.selected.clear();
                    self.stage = Stage::LayerSelect;
                    return Some(CmdResult::ShowPrompt);
                }
                self.layers = layers;
                if matches!(self.op, Some(Op::Visibility)) {
                    self.stage = Stage::Visibility;
                    return Some(CmdResult::ShowPrompt);
                }
                self.stage = Stage::Viewports;
                if self.op_target_all {
                    self.op_target_all = false;
                    return Some(self.ready_to_apply(VpTarget::All));
                }
                Some(CmdResult::ShowPrompt)
            }
            Stage::Viewports => {
                if matches!(text.to_ascii_uppercase().as_str(), "S" | "SELECT") {
                    self.selected.clear();
                    self.stage = Stage::ViewportSelect;
                    return Some(CmdResult::ShowPrompt);
                }
                match self.target_from(text) {
                    Ok(target) => Some(self.ready_to_apply(target)),
                    Err(message) => Some(CmdResult::ReportError(message)),
                }
            }
            // Gathering stages take their objects from the selection engine, not text.
            Stage::ViewportSelect | Stage::LayerSelect => Some(CmdResult::ShowPrompt),
            Stage::PlotStyleName => {
                let word = text.trim();
                if word == "?" {
                    // The style names of the drawing, listed by the application; the step stays.
                    return Some(CmdResult::VpLayerEdit {
                        target: VpTarget::Current(self.vp_handle),
                        edit: VpLayerEdit::ListPlotStyles,
                        layers: Vec::new(),
                        layer_objects: Vec::new(),
                    });
                }
                let name = if word.is_empty() { "Normal" } else { word };
                self.op = Some(Op::Value(VpLayerValue::PlotStyle(name.to_string())));
                self.stage = Stage::Layers;
                Some(CmdResult::ShowPrompt)
            }
            Stage::Visibility => {
                let frozen = match text.to_ascii_uppercase().as_str() {
                    "" | "T" | "THAWED" => false,
                    "F" | "FROZEN" => true,
                    _ => {
                        return Some(CmdResult::ReportError(
                            t!("VPLAYER: enter Frozen or Thawed.").into_owned(),
                        ))
                    }
                };
                let layers = std::mem::take(&mut self.layers);
                let layer_objects = std::mem::take(&mut self.layer_objects);
                self.reset();
                Some(CmdResult::VpLayerEdit {
                    target: VpTarget::Current(self.vp_handle),
                    edit: VpLayerEdit::NewViewportFrozen(frozen),
                    layers,
                    layer_objects,
                })
            }
            Stage::NewLayers => {
                let layers = Self::layer_names(text);
                if layers.is_empty() {
                    return Some(CmdResult::ShowPrompt);
                }
                self.reset();
                Some(CmdResult::VpLayerEdit {
                    target: VpTarget::All,
                    edit: VpLayerEdit::NewLayers,
                    layers,
                    layer_objects: Vec::new(),
                })
            }
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.stage {
            Stage::Option => CmdResult::Cancel,
            Stage::ViewportSelect => {
                if self.selected.is_empty() {
                    self.stage = Stage::Viewports;
                    return CmdResult::ShowPrompt;
                }
                let picked = std::mem::take(&mut self.selected);
                self.ready_to_apply(VpTarget::Selected(picked))
            }
            Stage::LayerSelect => {
                if self.selected.is_empty() {
                    self.stage = Stage::Layers;
                    return CmdResult::ShowPrompt;
                }
                self.layer_objects = std::mem::take(&mut self.selected);
                self.stage = if matches!(self.op, Some(Op::Visibility)) {
                    Stage::Visibility
                } else {
                    Stage::Viewports
                };
                CmdResult::ShowPrompt
            }
            // Enter at a value prompt keeps the default (Current viewport, Thawed).
            _ => self.on_text_input("").unwrap_or(CmdResult::ShowPrompt),
        }
    }

    fn on_mouse_move(&mut self, _pt: DVec3) -> Option<WireModel> {
        None
    }
}

// ── Autocomplete registry ─────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["VPLAYER"]
}); // VplayerCommand
