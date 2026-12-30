// LIST ribbon button — the properties of the selected objects, reported on the
// command line. The command itself runs in app/commands/inquiry.rs.

use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/list.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "LIST",
        label: "List",
        icon: ICON,
        event: ModuleEvent::Command("LIST".to_string()),
    }
}
