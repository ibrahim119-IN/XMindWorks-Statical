// Output module — plotting, preview, publishing and export. Every button runs
// a command that already exists; the tab only gathers them.

use crate::modules::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};

const PLOT_ICON: &[u8] = include_bytes!("../../../assets/icons/plot.svg");
const PRINTALL_ICON: &[u8] = include_bytes!("../../../assets/icons/printall.svg");
const PREVIEW_ICON: &[u8] = include_bytes!("../../../assets/icons/preview.svg");
const PAGESETUP_ICON: &[u8] = include_bytes!("../../../assets/icons/pagesetup.svg");
const PLOTSTYLE_ICON: &[u8] = include_bytes!("../../../assets/icons/plotstyle.svg");
const PUBLISH_ICON: &[u8] = include_bytes!("../../../assets/icons/publish.svg");
const EXPORT_ICON: &[u8] = include_bytes!("../../../assets/icons/export.svg");

/// A button that runs the command line `command`, which is also its id.
fn command_tool(id: &'static str, label: &'static str, icon: &'static [u8]) -> ToolDef {
    ToolDef {
        id,
        label,
        icon: IconKind::Svg(icon),
        event: ModuleEvent::Command(id.to_string()),
    }
}

pub struct OutputModule;

impl CadModule for OutputModule {
    fn id(&self) -> &'static str {
        "output"
    }
    fn title(&self) -> &'static str {
        "Output"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![
                RibbonGroup {
                    title: "Plot",
                    tools: vec![
                        RibbonItem::LargeTool(command_tool("PLOT", "Plot", PLOT_ICON)),
                        RibbonItem::LargeTool(command_tool("PREVIEW", "Preview", PREVIEW_ICON)),
                        RibbonItem::Tool(command_tool("PAGESETUP", "Page Setup", PAGESETUP_ICON)),
                        RibbonItem::Tool(command_tool("PRINTALL", "Print All", PRINTALL_ICON)),
                        RibbonItem::Tool(command_tool("PLOTSTYLE", "Plot Style", PLOTSTYLE_ICON)),
                        RibbonItem::LargeTool(command_tool("PUBLISH", "Publish", PUBLISH_ICON)),
                    ],
                },
                RibbonGroup {
                    title: "Export",
                    tools: vec![RibbonItem::LargeTool(command_tool(
                        "EXPORT",
                        "Export",
                        EXPORT_ICON,
                    ))],
                },
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::OutputModule;
    use crate::modules::{CadModule, IconKind, RibbonGroup, RibbonItem};
    use crate::ui::ribbon::locate::group_entries;

    fn panel<'a>(groups: &'a [RibbonGroup], title: &str) -> &'a RibbonGroup {
        groups
            .iter()
            .find(|group| group.title == title)
            .unwrap_or_else(|| panic!("the Output tab has no {title} panel"))
    }

    #[test]
    fn output_tab_has_plot_then_export_panels() {
        let module = OutputModule;
        let titles: Vec<&str> = module
            .ribbon_groups()
            .iter()
            .map(|group| group.title)
            .collect();
        assert_eq!(titles, ["Plot", "Export"]);
    }

    /// Plot and Preview large, then Page Setup, Print All and Plot Style as a
    /// small column, then Publish large.
    #[test]
    fn plot_panel_offers_plot_preview_page_setup_print_all_plot_style_and_publish() {
        let module = OutputModule;
        let plot = panel(module.ribbon_groups(), "Plot");
        let ids: Vec<&str> = plot
            .tools
            .iter()
            .filter_map(|item| match item {
                RibbonItem::Tool(t) | RibbonItem::LargeTool(t) => Some(t.id),
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            [
                "PLOT",
                "PREVIEW",
                "PAGESETUP",
                "PRINTALL",
                "PLOTSTYLE",
                "PUBLISH"
            ]
        );
        assert!(matches!(plot.tools[0], RibbonItem::LargeTool(_)));
        assert!(matches!(plot.tools[1], RibbonItem::LargeTool(_)));
        assert!(matches!(plot.tools[2], RibbonItem::Tool(_)));
        assert!(matches!(plot.tools[5], RibbonItem::LargeTool(_)));
    }

    /// Print All has a picture of its own, so it no longer shares Plot's sheet.
    #[test]
    fn print_all_has_its_own_picture_not_plot() {
        let module = OutputModule;
        let plot = panel(module.ribbon_groups(), "Plot");
        let picture = |id: &str| -> &'static [u8] {
            plot.tools
                .iter()
                .find_map(|item| match item {
                    RibbonItem::Tool(t) | RibbonItem::LargeTool(t) if t.id == id => match t.icon {
                        IconKind::Svg(bytes) => Some(bytes),
                        IconKind::Glyph(_) => None,
                    },
                    _ => None,
                })
                .unwrap_or_else(|| panic!("the Plot panel has no {id} picture"))
        };
        assert_ne!(picture("PRINTALL"), picture("PLOT"));
    }

    #[test]
    fn export_panel_offers_export() {
        let module = OutputModule;
        let export = panel(module.ribbon_groups(), "Export");
        let commands: Vec<String> = group_entries(export)
            .into_iter()
            .filter_map(|(_, command)| command.map(str::to_string))
            .collect();
        assert_eq!(commands, ["EXPORT"]);
    }

    /// Every Output button is its own command, with no slide-out of its own.
    #[test]
    fn every_output_button_runs_the_command_it_names() {
        let module = OutputModule;
        for group in module.ribbon_groups() {
            for (id, command) in group_entries(group) {
                if let Some(command) = command {
                    assert_eq!(id, command, "the button {id} runs {command}");
                }
            }
        }
    }
}
