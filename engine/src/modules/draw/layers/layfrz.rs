use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "LAYFRZ",
        label: "Layer Freeze",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/layers/layfrz.svg")),
        event: ModuleEvent::Command("LAYFRZ".to_string()),
    }
}

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use codec::Handle;
use glam::DVec3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Select,
    Settings,
    Viewports,
}

pub struct LayFrzCommand {
    handles: Vec<Handle>,
    viewport: bool,
    vp_freeze: bool,
    step: Step,
}

impl LayFrzCommand {
    pub fn new(viewport: bool, vp_freeze: bool) -> Self {
        Self {
            handles: Vec::new(),
            viewport,
            vp_freeze,
            step: Step::Select,
        }
    }
}

impl CadCommand for LayFrzCommand {
    fn name(&self) -> &'static str {
        "LAYFRZ"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Settings => "LAYFRZ  Enter setting type [Viewports]:".into(),
            Step::Viewports => format!(
                "LAYFRZ  In viewports [Freeze/Vpfreeze] <{}>:",
                if self.vp_freeze { "Vpfreeze" } else { "Freeze" }
            ),
            // Settings holds only the viewport choice, so it is listed only
            // where it applies (a paper-space viewport).
            Step::Select if self.viewport => "LAYFRZ  Select objects or [Settings]:".into(),
            Step::Select => "LAYFRZ  Select objects:".into(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Settings => vec![CmdOption::new("Viewports", "V")],
            Step::Viewports => vec![
                CmdOption::new("Freeze", "F"),
                CmdOption::new("Vpfreeze", "V"),
            ],
            _ if self.viewport => vec![CmdOption::new("Settings", "S")],
            _ => Vec::new(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Select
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
        if self.step == Step::Select {
            InputKind::Point
        } else {
            InputKind::SingleToken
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
        match (self.step, text.trim().to_ascii_uppercase().as_str()) {
            (Step::Select, "S" | "SETTINGS") if self.viewport => self.step = Step::Settings,
            (Step::Settings, "V" | "VIEWPORTS") => self.step = Step::Viewports,
            (Step::Viewports, "F" | "FREEZE") => {
                self.vp_freeze = false;
                self.step = Step::Select;
            }
            (Step::Viewports, "V" | "VPFREEZE") => {
                self.vp_freeze = true;
                self.step = Step::Select;
            }
            _ => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.step != Step::Select {
            self.step = Step::Select;
            CmdResult::NeedPoint
        } else if self.handles.is_empty() {
            CmdResult::Cancel
        } else {
            CmdResult::FreezeObjectLayers {
                viewport: self.vp_freeze,
                handles: std::mem::take(&mut self.handles),
            }
        }
    }
}
