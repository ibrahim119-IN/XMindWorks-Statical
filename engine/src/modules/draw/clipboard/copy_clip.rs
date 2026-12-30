use super::copy_base;
use crate::modules::{IconKind, ModuleEvent, ToolDef};

/// Shared icon for the Copy button and its dropdown entries.
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/copy_clip.svg"));

/// Copy-menu entries: (command id, label, icon). The first is the default
/// fired by clicking the button body; the rest open from the ▾.
pub const MENU_ITEMS: &[(&str, &str, IconKind)] = &[
    ("COPYCLIP", "Copy", ICON),
    ("COPYBASE", "Copy with Base Point", copy_base::ICON),
];

pub fn tool() -> ToolDef {
    ToolDef {
        id: "COPYCLIP",
        label: "Copy",
        icon: ICON,
        event: ModuleEvent::Command("COPYCLIP".to_string()),
    }
}
