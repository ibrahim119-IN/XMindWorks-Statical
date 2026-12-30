use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "LAYOFF",
        label: "Layer Off",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/layers/layoff.svg")),
        event: ModuleEvent::Command("LAYOFF".to_string()),
    }
}

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use glam::DVec3;

pub struct LayerOffConfirm {
    current: String,
    names: Vec<String>,
    layer_command: bool,
}

impl LayerOffConfirm {
    pub fn new(current: String, names: Vec<String>, layer_command: bool) -> Self {
        Self {
            current,
            names,
            layer_command,
        }
    }

    fn apply(&mut self, current_off: bool) -> CmdResult {
        let mut names = std::mem::take(&mut self.names);
        if !current_off {
            names.retain(|name| !name.eq_ignore_ascii_case(&self.current));
        }
        CmdResult::TurnOffLayers {
            names,
            layer_command: self.layer_command,
        }
    }
}

impl CadCommand for LayerOffConfirm {
    fn name(&self) -> &'static str {
        if self.layer_command { "LAYER" } else { "LAYOFF" }
    }
    fn prompt(&self) -> String {
        format!(
            "Really want layer {} (the CURRENT layer) off? <N>",
            self.current
        )
    }
    fn options(&self) -> Vec<CmdOption> {
        vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")]
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }
    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "Y" | "YES" => Some(self.apply(true)),
            "N" | "NO" => Some(self.apply(false)),
            _ => None,
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        self.apply(false)
    }
}
