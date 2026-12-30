// Annotate module — dimension, text, leader, table, and markup tools.

pub mod aligned_dim;
pub mod annotation_scale;
pub mod arc_length_dim;
pub mod angular_dim;
pub mod data_extract;
pub mod data_link;
pub mod ddedit;
pub mod field_cmd;
pub mod count_cmd;
pub mod diameter_dim;
pub mod dim_baseline;
pub mod dim_continue;
pub mod dim_assoc_cmds;
pub mod dim_override_cmd;
pub mod dim_smart;
pub mod dimbreak;
pub mod dimedit;
pub mod dimjogline;
pub mod dimspace;
pub mod dimtedit;
pub mod leader_cmd;
pub mod linear_dim;
pub mod jogged_radius_dim;
pub mod mleader_cmd;
pub mod mleader_edit;
pub mod mtext;
pub mod ordinate_dim;
pub mod qdim;
pub mod radius_dim;
pub mod table_cmd;
pub mod text;
pub mod textedit;
pub mod tolerance_cmd;

use crate::modules::{CadModule, IconKind, RibbonGroup, RibbonItem, StyleKey};

/// The Dimensions dropdown's entries, shared by the Annotate tab and the Draw
/// tab's Annotation group: AutoCAD's dimension commands that exist here.
pub fn dimension_dropdown_items() -> Vec<(&'static str, &'static str, IconKind)> {
    [
        linear_dim::tool(),
        aligned_dim::tool(),
        angular_dim::tool(),
        arc_length_dim::tool(),
        radius_dim::tool(),
        diameter_dim::tool(),
        jogged_radius_dim::tool(),
        ordinate_dim::tool(),
        qdim::tool(),
    ]
    .into_iter()
    .map(|tool| (tool.id, tool.label, tool.icon))
    .collect()
}

pub struct AnnotateModule;

impl CadModule for AnnotateModule {
    fn id(&self) -> &'static str {
        "annotate"
    }
    fn title(&self) -> &'static str {
        "Annotate"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        use crate::modules::draw::draw::{centerline, dimcenter, revcloud, wipeout};

        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![
                // ── Text ─────────────────────────────────────────────────────
                RibbonGroup {
                    title: "Text",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATE_TEXT",
                            label: "Multiline\nText",
                            icon: mtext::ICON,
                            items: vec![
                                (mtext::tool().id, mtext::tool().label, mtext::tool().icon),
                                (text::tool().id, text::tool().label, text::tool().icon),
                                (ddedit::tool().id, ddedit::tool().label, ddedit::tool().icon),
                            ],
                            default: "MTEXT",
                        },
                        RibbonItem::StyleComboGroup {
                            style_key: StyleKey::TextStyle,
                            combo_id: "TEXT_STYLE_COMBO",
                            manager_cmd: Some("STYLE"),
                            rows: vec![vec![crate::modules::ToolDef {
                                id: "FIND",
                                label: "Find",
                                icon: crate::modules::IconKind::Svg(include_bytes!(
                                    "../../../assets/icons/find.svg"
                                )),
                                event: crate::modules::ModuleEvent::Command("FIND".to_string()),
                            }]],
                        },
                    ],
                },
                // ── Dimensions ───────────────────────────────────────────────
                RibbonGroup {
                    title: "Dimensions",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATE_DIM",
                            label: "Dimension",
                            icon: linear_dim::ICON,
                            items: dimension_dropdown_items(),
                            default: "DIMLINEAR",
                        },
                        RibbonItem::StyleComboGroup {
                            style_key: StyleKey::DimStyle,
                            combo_id: "DIM_STYLE_COMBO",
                            manager_cmd: Some("DIMSTYLE"),
                            rows: vec![
                                vec![qdim::tool(), dim_continue::tool(), dim_baseline::tool()],
                                vec![
                                    tolerance_cmd::tool(),
                                    dimedit::tool(),
                                    dimtedit::tool(),
                                    dimbreak::tool(),
                                    dimspace::tool(),
                                    dimjogline::tool(),
                                ],
                            ],
                        },
                    ],
                },
                // ── Centerlines ───────────────────────────────────────────────
                RibbonGroup {
                    title: "Centerlines",
                    tools: vec![
                        RibbonItem::LargeTool(dimcenter::tool()),
                        RibbonItem::LargeTool(centerline::tool()),
                        RibbonItem::Dropdown {
                            id: "ANNOTATE_CENTER_ASSOCIATIVITY",
                            icon: crate::modules::IconKind::Svg(include_bytes!(
                                "../../../assets/icons/center_reassoc.svg"
                            )),
                            items: vec![
                                (
                                    "CENTERREASSOCIATE",
                                    "Reassociate Center Object",
                                    crate::modules::IconKind::Svg(include_bytes!(
                                        "../../../assets/icons/center_reassoc.svg"
                                    )),
                                ),
                                (
                                    "CENTERDISASSOCIATE",
                                    "Disassociate Center Object",
                                    crate::modules::IconKind::Svg(include_bytes!(
                                        "../../../assets/icons/center_disassoc.svg"
                                    )),
                                ),
                                (
                                    "CENTERRESET",
                                    "Reset Center Object",
                                    crate::modules::IconKind::Svg(include_bytes!(
                                        "../../../assets/icons/center_reset.svg"
                                    )),
                                ),
                            ],
                            default: "CENTERREASSOCIATE",
                        },
                    ],
                },
                // ── Leaders ──────────────────────────────────────────────────
                RibbonGroup {
                    title: "Leaders",
                    tools: vec![
                        RibbonItem::LargeDropdown {
                            id: "ANNOTATE_LEADER",
                            label: "Multileader",
                            icon: mleader_cmd::ICON,
                            items: vec![
                                (
                                    mleader_cmd::tool().id,
                                    mleader_cmd::tool().label,
                                    mleader_cmd::tool().icon,
                                ),
                                (
                                    leader_cmd::tool().id,
                                    leader_cmd::tool().label,
                                    leader_cmd::tool().icon,
                                ),
                            ],
                            default: "MLEADER",
                        },
                        RibbonItem::StyleComboGroup {
                            style_key: StyleKey::MLeaderStyle,
                            combo_id: "MLEADER_STYLE_COMBO",
                            manager_cmd: Some("MLEADERSTYLE"),
                            rows: vec![
                                vec![mleader_edit::tool_add(), mleader_edit::tool_remove()],
                                vec![mleader_edit::tool_align(), mleader_edit::tool_collect()],
                            ],
                        },
                    ],
                },
                // ── Tables ───────────────────────────────────────────────────
                RibbonGroup {
                    title: "Tables",
                    tools: vec![
                        RibbonItem::LargeTool(table_cmd::tool()),
                        RibbonItem::StyleComboGroup {
                            style_key: StyleKey::TableStyle,
                            combo_id: "TABLE_STYLE_COMBO",
                            manager_cmd: Some("TABLESTYLE"),
                            rows: vec![vec![data_extract::tool(), data_link::tool()]],
                        },
                    ],
                },
                // ── Markup ───────────────────────────────────────────────────
                RibbonGroup {
                    title: "Markup",
                    tools: vec![
                        RibbonItem::LargeTool(wipeout::tool()),
                        RibbonItem::LargeTool(revcloud::tool()),
                    ],
                },
                // ── Annotation Scaling ───────────────────────────────────────
                RibbonGroup {
                    title: "Annotation Scaling",
                    tools: vec![
                        RibbonItem::LabeledDropdown {
                            id: "ANNOTATION_CURRENT_SCALE",
                            label: "Add Current Scale",
                            icon: crate::modules::IconKind::Svg(include_bytes!(
                                "../../../assets/icons/add_scale.svg"
                            )),
                            items: vec![
                                (
                                    "OBJECTSCALE ADD",
                                    "Add Current Scale",
                                    crate::modules::IconKind::Svg(include_bytes!(
                                        "../../../assets/icons/add_scale.svg"
                                    )),
                                ),
                                (
                                    "OBJECTSCALE DELETE",
                                    "Delete Current Scale",
                                    crate::modules::IconKind::Svg(include_bytes!(
                                        "../../../assets/icons/delete_scale.svg"
                                    )),
                                ),
                            ],
                            default: "OBJECTSCALE ADD",
                        },
                        RibbonItem::Tool(crate::modules::ToolDef {
                            id: "SCALELISTEDIT",
                            label: "Scale List",
                            icon: crate::modules::IconKind::Svg(include_bytes!(
                                "../../../assets/icons/scale_list_edit.svg"
                            )),
                            event: crate::modules::ModuleEvent::Command(
                                "SCALELISTEDIT".to_string(),
                            ),
                        }),
                        RibbonItem::Tool(crate::modules::ToolDef {
                            id: "OBJECTSCALE",
                            label: "Add/Delete Scales",
                            icon: crate::modules::IconKind::Svg(include_bytes!(
                                "../../../assets/icons/add_scale.svg"
                            )),
                            event: crate::modules::ModuleEvent::Command(
                                "OBJECTSCALE".to_string(),
                            ),
                        }),
                        RibbonItem::Tool(crate::modules::ToolDef {
                            id: "ANNORESET",
                            label: "Sync Scale Positions",
                            icon: crate::modules::IconKind::Svg(include_bytes!(
                                "../../../assets/icons/annoreset.svg"
                            )),
                            event: crate::modules::ModuleEvent::Command(
                                "ANNORESET".to_string(),
                            ),
                        }),
                    ],
                },
            ]
        })
    }
}
