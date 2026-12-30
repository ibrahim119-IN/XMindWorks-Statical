// Draw module — Draw, Modify, Annotation and Layer tools.

mod changelog;
pub mod clipboard;
pub mod defaults;
pub mod draw;
pub mod fence;
pub mod units;
pub mod groups;
pub mod inquiry;
pub mod layers;
pub mod modify;
pub mod properties;
mod report;
pub mod select;

use crate::modules::{CadModule, RibbonGroup, RibbonItem};

pub struct DrawModule;

impl CadModule for DrawModule {
    fn id(&self) -> &'static str {
        "draw"
    }
    fn title(&self) -> &'static str {
        "Draw"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        use crate::modules::annotate::{leader_cmd, linear_dim, mleader_cmd, mtext, text};
        use crate::modules::insert::{attedit, create_block, edit_block, insert_block};
        use clipboard::{copy_clip, cut, paste};
        use draw::{arc, circle, ellipse, hatch, line, polyline, shapes};
        use groups::{group, ungroup};
        use layers::{
            layfrz, layiso, laylck, layoff, layon, laythw, layulk, layuniso, make_current,
            match_layer, panel,
        };
        use modify::{
            array, copy, delete, explode, fillet, mirror, offset, rotate, scale, stretch,
            translate, trim,
        };
        use inquiry::{area, dist, measuregeom};
        use properties::match_prop;

        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![
                RibbonGroup {
                    title: "Draw",
                    tools: vec![
                        RibbonItem::LargeTool(line::tool()),
                        RibbonItem::LargeTool(polyline::tool()),
                        RibbonItem::LargeDropdown {
                            id: circle::DROPDOWN_ID,
                            label: "Circle",
                            icon: circle::ICON,
                            items: circle::DROPDOWN_ITEMS.to_vec(),
                            default: "CIRCLE",
                        },
                        RibbonItem::LargeDropdown {
                            id: arc::DROPDOWN_ID,
                            label: "Arc",
                            icon: arc::ICON,
                            items: arc::DROPDOWN_ITEMS.to_vec(),
                            default: "ARC_3P",
                        },
                        // Small shape dropdowns, in AutoCAD's order. Revision
                        // Cloud, Wipeout, Multiline and Sketch sit in the Draw
                        // slide-out (ui/ribbon/draw_panel.rs).
                        RibbonItem::Dropdown {
                            id: shapes::DROPDOWN_ID,
                            icon: shapes::ICON,
                            items: shapes::DROPDOWN_ITEMS.to_vec(),
                            default: "RECT",
                        },
                        RibbonItem::Dropdown {
                            id: hatch::DROPDOWN_ID,
                            icon: hatch::ICON,
                            items: hatch::DROPDOWN_ITEMS.to_vec(),
                            default: "HATCH",
                        },
                        RibbonItem::Dropdown {
                            id: ellipse::DROPDOWN_ID,
                            icon: ellipse::ICON,
                            items: ellipse::DROPDOWN_ITEMS.to_vec(),
                            default: "ELLIPSE",
                        },
                    ],
                },
                RibbonGroup {
                    title: "Modify",
                    tools: vec![
                        translate::tool().into(),
                        copy::tool().into(),
                        stretch::tool().into(),
                        rotate::tool().into(),
                        mirror::tool().into(),
                        scale::tool().into(),
                        RibbonItem::Dropdown {
                            id: trim::DROPDOWN_ID,
                            icon: trim::ICON,
                            items: trim::DROPDOWN_ITEMS.to_vec(),
                            default: "TRIM",
                        },
                        RibbonItem::Dropdown {
                            id: fillet::DROPDOWN_ID,
                            icon: fillet::ICON,
                            items: fillet::DROPDOWN_ITEMS.to_vec(),
                            default: "FILLET",
                        },
                        RibbonItem::Dropdown {
                            id: array::DROPDOWN_ID,
                            icon: array::ICON,
                            items: array::DROPDOWN_ITEMS.to_vec(),
                            default: "ARRAYRECT",
                        },
                        delete::tool().into(),
                        explode::tool().into(),
                        offset::tool().into(),
                    ],
                },
                RibbonGroup {
                    title: "Annotation",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATION_TEXT",
                            label: "Text",
                            icon: text::ICON,
                            items: vec![
                                (text::tool().id, text::tool().label, text::tool().icon),
                                (mtext::tool().id, mtext::tool().label, mtext::tool().icon),
                            ],
                            default: "TEXT",
                        },
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATION_DIMENSIONS",
                            label: "Dimensions",
                            icon: linear_dim::ICON,
                            items: crate::modules::annotate::dimension_dropdown_items(),
                            default: "DIMLINEAR",
                        },
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATION_LEADER",
                            label: "Leader",
                            icon: leader_cmd::ICON,
                            items: vec![
                                (
                                    leader_cmd::tool().id,
                                    leader_cmd::tool().label,
                                    leader_cmd::tool().icon,
                                ),
                                (
                                    mleader_cmd::tool().id,
                                    mleader_cmd::tool().label,
                                    mleader_cmd::tool().icon,
                                ),
                            ],
                            default: "LEADER",
                        },
                        RibbonItem::LargeTool(crate::modules::annotate::table_cmd::tool()),
                    ],
                },
                RibbonGroup {
                    title: "Layers",
                    tools: vec![
                        RibbonItem::LargeTool(panel::tool()),
                        RibbonItem::LayerComboGroup {
                            row2: vec![
                                layoff::tool(),
                                layfrz::tool(),
                                laylck::tool(),
                                make_current::tool(),
                                layiso::tool(),
                            ],
                            row3: vec![
                                layon::tool(),
                                laythw::tool(),
                                layulk::tool(),
                                match_layer::tool(),
                                layuniso::tool(),
                            ],
                        },
                    ],
                },
                RibbonGroup {
                    title: "Block",
                    // Slide-out: Define / Manage / Synchronize Attributes and
                    // Set Base Point.
                    tools: vec![
                        insert_block::gallery(),
                        RibbonItem::Tool(create_block::tool()),
                        RibbonItem::Tool(edit_block::tool()),
                        RibbonItem::Tool(attedit::tool()),
                    ],
                },
                RibbonGroup {
                    title: "Properties",
                    tools: vec![
                        RibbonItem::PropertiesGroup {
                            match_prop: match_prop::tool(),
                        },
                        RibbonItem::Tool(inquiry::list::tool()),
                    ],
                },
                RibbonGroup {
                    title: "Groups",
                    tools: vec![
                        RibbonItem::LargeTool(group::tool()),
                        RibbonItem::LargeTool(ungroup::tool()),
                        RibbonItem::Tool(group::selection_tool()),
                    ],
                },
                // Utilities, renamed from Measure: the Measure dropdown beside
                // Quick Select, Select All and ID Point.
                RibbonGroup {
                    title: "Utilities",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "MEASURE_MENU",
                            label: "Measure",
                            icon: dist::ICON,
                            items: vec![
                                ("DIST", "Distance", dist::ICON),
                                (
                                    "MEASUREGEOM_RADIUS",
                                    "Radius",
                                    measuregeom::RADIUS_ICON,
                                ),
                                (
                                    "MEASUREGEOM_ANGLE",
                                    "Angle",
                                    measuregeom::ANGLE_ICON,
                                ),
                                ("AREA", "Area", area::ICON),
                            ],
                            default: "DIST",
                        },
                        RibbonItem::Tool(select::quick_select_tool()),
                        RibbonItem::Tool(select::select_all_tool()),
                        RibbonItem::Tool(inquiry::id::tool()),
                    ],
                },
                // Clipboard is the last Home panel.
                RibbonGroup {
                    title: "Clipboard",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "PASTE_MENU",
                            label: "Paste",
                            icon: paste::ICON,
                            items: paste::MENU_ITEMS.to_vec(),
                            default: "PASTECLIP",
                        },
                        RibbonItem::Dropdown {
                            id: "COPY_MENU",
                            icon: copy_clip::ICON,
                            items: copy_clip::MENU_ITEMS.to_vec(),
                            default: "COPYCLIP",
                        },
                        cut::tool().into(),
                    ],
                },
                // Support group lives on the Start tab now (see view.rs:
                // start_page_view). Removed from the Draw ribbon to declutter.
            ]
        })
    }
}

#[cfg(test)]
mod home_panel_tests {
    use super::DrawModule;
    use crate::modules::{CadModule, RibbonGroup, RibbonItem};
    use crate::ui::ribbon::locate::group_entries;

    /// The id of each item of `group` in order: a tool's id, a dropdown's id.
    fn item_ids(group: &RibbonGroup) -> Vec<&'static str> {
        group
            .tools
            .iter()
            .filter_map(|item| match item {
                RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => {
                    Some(t.id)
                }
                RibbonItem::PropertiesGroup { match_prop } => Some(match_prop.id),
                RibbonItem::Dropdown { id, .. }
                | RibbonItem::LabeledDropdown { id, .. }
                | RibbonItem::LargeDropdown { id, .. } => Some(*id),
                _ => None,
            })
            .collect()
    }

    /// Every command the panel offers, its buttons and its slide-out.
    fn commands_of(group: &RibbonGroup) -> Vec<String> {
        group_entries(group)
            .into_iter()
            .filter_map(|(_, command)| command.map(str::to_string))
            .collect()
    }

    fn panel<'a>(groups: &'a [RibbonGroup], title: &str) -> &'a RibbonGroup {
        groups
            .iter()
            .find(|group| group.title == title)
            .unwrap_or_else(|| panic!("the Home tab has no {title} panel"))
    }

    #[test]
    fn home_panels_follow_the_autocad_order() {
        let module = DrawModule;
        let titles: Vec<&str> = module.ribbon_groups().iter().map(|group| group.title).collect();
        assert_eq!(
            titles,
            [
                "Draw",
                "Modify",
                "Annotation",
                "Layers",
                "Block",
                "Properties",
                "Groups",
                "Utilities",
                "Clipboard",
            ]
        );
    }

    /// Large Line, Polyline, Circle and Arc, then the three small shape
    /// dropdowns. The Draw tab has no DRAW_EXTRA slot any more.
    #[test]
    fn draw_panel_holds_the_large_tools_then_the_small_shape_dropdowns() {
        let module = DrawModule;
        let groups = module.ribbon_groups();
        let draw = panel(groups, "Draw");
        assert_eq!(
            item_ids(draw),
            ["LINE", "PLINE", "CIRCLE", "ARC", "SHAPES", "HATCH", "ELLIPSE"]
        );
        for item in &draw.tools[..4] {
            assert!(
                matches!(item, RibbonItem::LargeTool(_) | RibbonItem::LargeDropdown { .. }),
                "the first four Draw buttons are large"
            );
        }
        for item in &draw.tools[4..] {
            assert!(
                matches!(item, RibbonItem::Dropdown { .. }),
                "Rectangle, Hatch and Ellipse are small dropdowns"
            );
        }
    }

    /// AutoCAD's Arc dropdown order: 3-Point, the Start-Center and
    /// Start-End families, Continue last.
    #[test]
    fn arc_dropdown_lists_the_autocad_order() {
        let commands: Vec<&str> = crate::modules::draw::draw::arc::DROPDOWN_ITEMS
            .iter()
            .map(|(command, _, _)| *command)
            .collect();
        assert_eq!(
            commands,
            [
                "ARC_3P",
                "ARC_SCE",
                "ARC_SCA",
                "ARC_SCL",
                "ARC_SEA",
                "ARC_SER",
                "ARC_SED",
                "ARC_CSE",
                "ARC_CSA",
                "ARC_CSL",
                "ARC_CONT",
            ]
        );
    }

    #[test]
    fn modify_panel_keeps_its_grid() {
        let module = DrawModule;
        assert_eq!(
            item_ids(panel(module.ribbon_groups(), "Modify")),
            [
                "MOVE",
                "COPY",
                "STRETCH",
                "ROTATE",
                "MIRROR",
                "SCALE",
                "trim_extend",
                "fillet_chamfer",
                "array_type",
                "ERASE",
                "EXPLODE",
                "OFFSET",
            ]
        );
    }

    #[test]
    fn annotation_panel_adds_table_after_text_dimension_and_leader() {
        let module = DrawModule;
        assert_eq!(
            item_ids(panel(module.ribbon_groups(), "Annotation")),
            [
                "ANNOTATION_TEXT",
                "ANNOTATION_DIMENSIONS",
                "ANNOTATION_LEADER",
                "TABLE",
            ]
        );
    }

    #[test]
    fn properties_panel_adds_list_beside_match_properties() {
        let module = DrawModule;
        assert_eq!(
            item_ids(panel(module.ribbon_groups(), "Properties")),
            ["MATCHPROP", "LIST"]
        );
    }

    #[test]
    fn utilities_panel_holds_measure_then_quick_select_select_all_and_id() {
        let module = DrawModule;
        assert_eq!(
            item_ids(panel(module.ribbon_groups(), "Utilities")),
            ["MEASURE_MENU", "QSELECT", "SELECTALL", "ID"]
        );
    }

    /// Revision Cloud, Wipeout, Multiline and Sketch moved from the old Draw
    /// extra dropdown into the Draw slide-out.
    #[test]
    fn draw_slide_out_holds_revcloud_wipeout_multiline_and_sketch() {
        let module = DrawModule;
        let commands = commands_of(panel(module.ribbon_groups(), "Draw"));
        for command in ["REVCLOUD", "WIPEOUT", "MLINE", "SKETCH"] {
            assert!(
                commands.iter().any(|c| c.as_str() == command),
                "{command} is not in the Draw slide-out: {commands:?}"
            );
        }
    }

    #[test]
    fn modify_slide_out_offers_overkill() {
        let module = DrawModule;
        let commands = commands_of(panel(module.ribbon_groups(), "Modify"));
        assert!(
            commands.iter().any(|c| c.as_str() == "OVERKILL"),
            "{commands:?}"
        );
    }
}
