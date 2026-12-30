use crate::modules::{IconKind, ModuleEvent, ToolDef};
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/attedit.svg"));
/// -ATTEDIT: the Multiple variant, drawn for several block references.
pub const MULTI_ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../assets/icons/attedit_multi.svg"));
pub fn tool() -> ToolDef {
    ToolDef {
        id: "ATTEDIT",
        label: "Edit\nAttribute",
        icon: ICON,
        event: ModuleEvent::Command("ATTEDIT".to_string()),
    }
}
