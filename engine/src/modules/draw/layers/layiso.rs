use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "LAYISO",
        label: "Isolate Layer",
        icon: IconKind::Svg(include_bytes!(
            "../../../../assets/icons/layers/layiso.svg"
        )),
        event: ModuleEvent::Command("LAYISO".to_string()),
    }
}

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use codec::Handle;
use glam::DVec3;

pub struct LayIsoCommand {
    handles: Vec<Handle>,
    lock: bool,
    settings: bool,
}

impl LayIsoCommand {
    pub fn new(lock: bool) -> Self {
        Self {
            handles: Vec::new(),
            lock,
            settings: false,
        }
    }
}

impl CadCommand for LayIsoCommand {
    fn name(&self) -> &'static str {
        "LAYISO"
    }

    fn prompt(&self) -> String {
        if self.settings {
            format!(
                "LAYISO  Enter setting for layers not isolated [Off/Lock and fade] <{}>:",
                if self.lock { "Lock and fade" } else { "Off" }
            )
        } else {
            "LAYISO  Select objects on the layer(s) to be isolated or [Settings]:".into()
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.settings {
            vec![
                CmdOption::new("Off", "O"),
                CmdOption::new("Lock and fade", "L"),
            ]
        } else {
            vec![CmdOption::new("Settings", "S")]
        }
    }

    fn is_selection_gathering(&self) -> bool {
        !self.settings
    }
    fn selection_gather_set(&self) -> Option<Vec<Handle>> {
        Some(self.handles.clone())
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn point_step_accepts_keywords(&self) -> bool {
        true
    }
    fn input_kind(&self) -> InputKind {
        if self.settings {
            InputKind::SingleToken
        } else {
            InputKind::Point
        }
    }
    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.handles = handles;
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match (self.settings, text.trim().to_ascii_uppercase().as_str()) {
            (false, "S" | "SETTINGS") => self.settings = true,
            (true, "O" | "OFF") => {
                self.lock = false;
                self.settings = false;
            }
            (true, "L" | "LOCK" | "LOCK AND FADE") => {
                self.lock = true;
                self.settings = false;
            }
            _ => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.settings {
            self.settings = false;
            CmdResult::NeedPoint
        } else if self.handles.is_empty() {
            CmdResult::Cancel
        } else {
            CmdResult::IsolateLayers {
                lock: self.lock,
                handles: std::mem::take(&mut self.handles),
            }
        }
    }
}
