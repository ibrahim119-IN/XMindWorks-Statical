// ID command — report coordinates of a picked point.

use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::modules::{IconKind, ModuleEvent, ToolDef};

/// The ribbon button for ID (Utilities panel).
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/id.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "ID",
        label: "ID Point",
        icon: ICON,
        event: ModuleEvent::Command("ID".to_string()),
    }
}

pub struct IdCommand {
    plane: WorkingPlane,
}

impl IdCommand {
    pub fn new() -> Self {
        Self {
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for IdCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "ID"
    }

    fn prompt(&self) -> String {
        t!("ID  Specify point:").into_owned()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let local = self.plane.to_local(pt);
        let x = local.x;
        let y = local.y;
        let z = local.z;
        let x_s = crate::entities::common::format_length(x);
        let y_s = crate::entities::common::format_length(y);
        let z_s = crate::entities::common::format_length(z);
        let msg = t!(
            "X = %{x},  Y = %{y},  Z = %{z}",
            x = x_s,
            y = y_s,
            z = z_s
        )
        .into_owned();
        CmdResult::Measurement(msg)
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["ID"] });  // IdCommand
