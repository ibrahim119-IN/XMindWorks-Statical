// Add-ins module — the plugin manager. Plugins installed as add-on tabs appear
// after the core tabs; this tab only gathers the manager that lists them.

use crate::modules::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

pub struct AddinsModule;

impl CadModule for AddinsModule {
    fn id(&self) -> &'static str {
        "addins"
    }
    fn title(&self) -> &'static str {
        "Add-ins"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![RibbonGroup {
                title: "Plugins",
                tools: vec![RibbonItem::LargeTool(ToolDef {
                    id: "PLUGINMANAGER",
                    label: "Plugin Manager",
                    icon: IconKind::Svg(include_bytes!("../../../assets/icons/pluginmanager.svg")),
                    event: ModuleEvent::Command("PLUGINMANAGER".to_string()),
                })],
            }]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::AddinsModule;
    use crate::modules::{CadModule, RibbonItem};
    use crate::ui::ribbon::locate::group_entries;

    #[test]
    fn addins_tab_has_one_plugins_panel_with_the_plugin_manager() {
        let module = AddinsModule;
        assert_eq!(module.id(), "addins");
        assert_eq!(module.title(), "Add-ins");
        let groups = module.ribbon_groups();
        let titles: Vec<&str> = groups.iter().map(|group| group.title).collect();
        assert_eq!(titles, ["Plugins"]);
        let ids: Vec<&str> = groups[0]
            .tools
            .iter()
            .filter_map(|item| match item {
                RibbonItem::LargeTool(t) => Some(t.id),
                _ => None,
            })
            .collect();
        assert_eq!(ids, ["PLUGINMANAGER"]);
        let commands: Vec<String> = group_entries(&groups[0])
            .into_iter()
            .filter_map(|(_, command)| command.map(str::to_string))
            .collect();
        assert_eq!(commands, ["PLUGINMANAGER"]);
    }
}
