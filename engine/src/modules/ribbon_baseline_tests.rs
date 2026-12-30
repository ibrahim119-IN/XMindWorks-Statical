//! Safety net for the UI rebrand. The rebrand may move, relabel or add ribbon
//! buttons; it may not drop a command the core ribbon offers today.
//!
//! The offered set is read from the real structures: every core module's
//! ribbon groups, the command buttons that `ui::ribbon::locate` enumerates for
//! each group (its items, dropdown submenus and the title slide-outs for Draw,
//! Modify, Block, Reference and Block Definition), and the manager commands of
//! the style combos. A command button is keyed by its upper-case command line;
//! a button that raises a non-command event is keyed `event:<name>`.
//!
//! Adding buttons passes. Removing the last button that offers a baseline entry
//! fails.

use std::collections::BTreeSet;

use crate::modules::registry::all_modules;
use crate::modules::{ModuleEvent, RibbonGroup, RibbonItem, ToolDef};
use crate::ui::ribbon::locate::group_entries;

/// Keys the core ribbon offers, sorted. Add an entry only for a button added on
/// purpose; never delete one to make a test pass.
const BASELINE: &[&str] = &[
    "-ATTEDIT",
    "3DORBIT",
    "ABOUT",
    "ADCENTER",
    "ADJUST",
    "ALIASEDIT",
    "ALIGN",
    "ALIGNBOTTOM",
    "ALIGNHCENTER",
    "ALIGNLEFT",
    "ALIGNRIGHT",
    "ALIGNTOP",
    "ALIGNVCENTER",
    "ANNORESET",
    "ARC_3P",
    "ARC_CONT",
    "ARC_CSA",
    "ARC_CSE",
    "ARC_CSL",
    "ARC_SCA",
    "ARC_SCE",
    "ARC_SCL",
    "ARC_SEA",
    "ARC_SED",
    "ARC_SER",
    "AREA",
    "ARRAYPATH",
    "ARRAYPOLAR",
    "ARRAYRECT",
    "ATTDEF",
    "ATTEDIT",
    "ATTMAN",
    "ATTMODE0",
    "ATTMODE1",
    "ATTMODE2",
    "ATTSYNC",
    "AUDIT",
    "AUTOCONSTRAIN",
    "BASE",
    "BEAM",
    "BEDIT",
    "BLEND",
    "BLOCK",
    "BLOCKPALETTE",
    "BOUNDARY",
    "BOX",
    "BREAK",
    "BREAKATPOINT",
    "CASCADE",
    "CCONSTRAINT",
    "CENTERDISASSOCIATE",
    "CENTERLINE",
    "CENTERMARK",
    "CENTERREASSOCIATE",
    "CENTERRESET",
    "CHAMFER",
    "CHAMFEREDGE",
    "CIRCLE",
    "CIRCLE_2P",
    "CIRCLE_3P",
    "CIRCLE_CD",
    "CIRCLE_TTR",
    "CIRCLE_TTT",
    "CLIP",
    "COLGROUP",
    "COLUMN",
    "CONE",
    "CONTENTBROWSER",
    "COPY",
    "COPYBASE",
    "COPYCLIP",
    "CUI",
    "CUIEXPORT",
    "CUIIMPORT",
    "CUILOAD",
    "CUTCLIP",
    "CYLINDER",
    "DATAEXTRACTION",
    "DATALINK",
    "DCALIGNED",
    "DCANGULAR",
    "DCCONVERT",
    "DCDIAMETER",
    "DCHIDE",
    "DCHIDEALL",
    "DCHORIZONTAL",
    "DCLINEAR",
    "DCRADIUS",
    "DCSHOW",
    "DCSHOWALL",
    "DCVERTICAL",
    "DDEDIT",
    "DDPTYPE",
    "DELCONSTRAINT",
    "DGNATTACH",
    "DIMALIGNED",
    "DIMANGULAR",
    "DIMARC",
    "DIMBASELINE",
    "DIMBREAK",
    "DIMCONTINUE",
    "DIMDIAMETER",
    "DIMEDIT",
    "DIMJOGGED",
    "DIMJOGLINE",
    "DIMLINEAR",
    "DIMORDINATE",
    "DIMRADIUS",
    "DIMSPACE",
    "DIMSTYLE",
    "DIMTEDIT",
    "DIST",
    "DIVIDE",
    "DONUT",
    "DRAWORDER_ABOVE",
    "DRAWORDER_BACK",
    "DRAWORDER_FRONT",
    "DRAWORDER_UNDER",
    "DWFATTACH",
    "ECONSTRAINT",
    "ELLIPSE",
    "ELLIPSE C",
    "ELLIPSE_ARC",
    "ERASE",
    "ETABSOUT",
    "EXPLODE",
    "EXPORT",
    "EXTEND",
    "EXTRUDE",
    "FILETAB",
    "FILLET",
    "FILLETEDGE",
    "FIND",
    "FINDNONPURGEABLE",
    "FRAMES0",
    "FRAMES1",
    "FRAMES2",
    "FRAMES3",
    "FXCONSTRAINT",
    "GCCONCENTRIC",
    "GCHIDE",
    "GCHIDEALL",
    "GCHORIZONTAL",
    "GCPERPENDICULAR",
    "GCRESET",
    "GCSHOW",
    "GCSHOWALL",
    "GCSMOOTH",
    "GRADIENT",
    "GROUP",
    "GROUPSELECTION",
    "HATCH",
    "HATCHEDIT",
    "HELIX",
    "HORIZONTAL",
    "ID",
    "INSERT",
    "INTERSECT",
    "JOIN",
    "LANDXMLIMPORT",
    "LAYFRZ",
    "LAYISO",
    "LAYLCK",
    "LAYMATCH",
    "LAYMCUR",
    "LAYOFF",
    "LAYON",
    "LAYOUTTAB",
    "LAYTHW",
    "LAYULK",
    "LAYUNISO",
    "LCONSTRAINT",
    "LEADER",
    "LENGTHEN",
    "LINE",
    "LIST",
    "LOFT",
    "MATCHPROP",
    "MEASURE",
    "MEASUREGEOM_ANGLE",
    "MEASUREGEOM_RADIUS",
    "MIRROR",
    "MLEADER",
    "MLEADERADD",
    "MLEADERALIGN",
    "MLEADERCOLLECT",
    "MLEADERREMOVE",
    "MLEADERSTYLE",
    "MLINE",
    "MOVE",
    "MTEXT",
    "MULTIPOINT",
    "MVIEW",
    "NAVVCUBE",
    "NCOPY",
    "OBJECTSCALE",
    "OBJECTSCALE ADD",
    "OBJECTSCALE DELETE",
    "OFFSET",
    "OPENING",
    "OPTIONS",
    "OVERKILL",
    "PAGESETUP",
    "PAN",
    "PARALLEL",
    "PARAMETERS",
    "PASTEBLOCK",
    "PASTECLIP",
    "PASTEORIG",
    "PASTESPEC",
    "PCONSTRAINT",
    "PDFATTACH",
    "PEDIT",
    "PERSP",
    "PLINE",
    "PLOT",
    "PLOTSTYLE",
    "PLUGINMANAGER",
    "POINT",
    "POINTCLOUDATTACH",
    "POLY",
    "POLYSOLID",
    "POLY_C",
    "POLY_E",
    "PRESSPULL",
    "PREVIEW",
    "PRINTALL",
    "PROPERTIES",
    "PUBLISH",
    "PURGE",
    "PYRAMID",
    "QDIM",
    "QSELECT",
    "RAY",
    "RECT",
    "RECT_CEN",
    "RECT_ROT",
    "REFEDIT",
    "REGION",
    "REVCLOUD",
    "REVERSE",
    "REVOLVE",
    "ROTATE",
    "SCALE",
    "SCALELISTEDIT",
    "SELECTALL",
    "SETBYLAYER",
    "SHELL",
    "SKETCH",
    "SLAB",
    "SPHERE",
    "SPLINE",
    "SPLINECV",
    "SPLINEDIT",
    "STRETCH",
    "STRLABELS",
    "STRLEVEL",
    "STRNUMBER",
    "STRPALETTE",
    "STRSCHEDULE",
    "STRSELECT",
    "STRUCTCHECK",
    "STYLE",
    "SUBTRACT",
    "SWEEP",
    "SYCONSTRAINT",
    "TABLE",
    "TABLESTYLE",
    "TCONSTRAINT",
    "TEXT",
    "TOLERANCE",
    "TOOLPALETTES",
    "TORUS",
    "TRIM",
    "UCSICON",
    "UNDERLAYLAYERS",
    "UNGROUP",
    "UNION",
    "UOSNAP0",
    "UOSNAP1",
    "VCONSTRAINT",
    "VERTICAL",
    "VIEW FRONT",
    "VIEW ISO",
    "VIEW RIGHT",
    "VIEW TOP",
    "VISUALSTYLES FLATSHADED",
    "VISUALSTYLES FLATSHADEDWITHEDGES",
    "VISUALSTYLES GOURAUDSHADED",
    "VISUALSTYLES GOURAUDSHADEDWITHEDGES",
    "VISUALSTYLES HIDDENLINE",
    "VISUALSTYLES WIREFRAME2D",
    "VISUALSTYLES WIREFRAME3D",
    "VPJOIN",
    "VPORTS",
    "WALL",
    "WEDGE",
    "WIPEOUT",
    "XATTACH",
    "XLINE",
    "ZOOM EXTENTS",
    "ZOOM IN",
    "ZOOM OUT",
    "ZOOM WINDOW",
    "_COUNTLISTTOGGLE",
    "_SSMTOGGLE",
    "event:OpenFileDialog",
    "event:ToggleLayers",
];

/// The key a button is recorded under: its upper-case command line, or a
/// stable name for a non-command event.
fn event_key(event: &ModuleEvent) -> String {
    match event {
        ModuleEvent::Command(command) => command.to_ascii_uppercase(),
        ModuleEvent::OpenFileDialog => "event:OpenFileDialog".to_string(),
        ModuleEvent::ClearModels => "event:ClearModels".to_string(),
        ModuleEvent::SetVisualStyle(style) => {
            format!("event:SetVisualStyle({})", style.to_ascii_uppercase())
        }
        ModuleEvent::ToggleLayers => "event:ToggleLayers".to_string(),
        ModuleEvent::PluginFileDialog { command, .. } => {
            format!("event:PluginFileDialog({})", command.to_ascii_uppercase())
        }
    }
}

/// The tool buttons an item shows directly. Dropdown submenus are not here:
/// `group_entries` supplies them with the slide-outs.
fn item_tools(item: &RibbonItem) -> Vec<&ToolDef> {
    match item {
        RibbonItem::Tool(t) | RibbonItem::LabeledTool(t) | RibbonItem::LargeTool(t) => vec![t],
        RibbonItem::PropertiesGroup { match_prop } => vec![match_prop],
        RibbonItem::Dropdown { .. }
        | RibbonItem::LabeledDropdown { .. }
        | RibbonItem::LargeDropdown { .. } => vec![],
        RibbonItem::ToolGrid { columns } => columns.iter().flatten().collect(),
        RibbonItem::StyleComboGroup { rows, .. } => rows.iter().flatten().collect(),
        RibbonItem::LayerComboGroup { row2, row3 } => row2.iter().chain(row3).collect(),
    }
}

fn add_group_keys(group: &RibbonGroup, keys: &mut BTreeSet<String>) {
    // Command-keyed buttons, including dropdown submenus and slide-outs.
    for (_, command) in group_entries(group) {
        if let Some(command) = command {
            keys.insert(command.to_ascii_uppercase());
        }
    }
    // Every tool event, which covers the non-command buttons, and the manager
    // command each style combo opens.
    for item in &group.tools {
        for tool in item_tools(item) {
            keys.insert(event_key(&tool.event));
        }
        if let RibbonItem::StyleComboGroup {
            manager_cmd: Some(command),
            ..
        } = item
        {
            keys.insert(command.to_ascii_uppercase());
        }
    }
}

/// Every key the core ribbon offers today, read from the real structures.
fn offered_keys() -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for module in all_modules() {
        for group in module.ribbon_groups() {
            add_group_keys(group, &mut keys);
        }
    }
    keys
}

#[test]
fn every_baseline_entry_is_still_offered_by_the_core_ribbon() {
    let offered = offered_keys();
    let lost: Vec<&str> = BASELINE
        .iter()
        .copied()
        .filter(|key| !offered.contains(*key))
        .collect();
    assert!(
        lost.is_empty(),
        "the core ribbon no longer offers {} baseline entries: {lost:?}",
        lost.len()
    );
}

#[test]
fn baseline_is_sorted_and_unique() {
    assert!(
        BASELINE.windows(2).all(|pair| pair[0] < pair[1]),
        "BASELINE must stay sorted and free of duplicates"
    );
}

#[test]
fn quick_access_commands_are_registered_commands() {
    let registered = crate::command::all_registered_command_names();
    // Undo and redo send `Message::Undo` / `Message::Redo`, not a command, so
    // they have no command name to check.
    let commands = crate::ui::titlebar::QAT
        .iter()
        .filter_map(|item| match item {
            crate::ui::titlebar::QatItem::Command { command, .. } => Some(*command),
            crate::ui::titlebar::QatItem::Undo | crate::ui::titlebar::QatItem::Redo => None,
        });
    for command in commands {
        assert!(
            registered.contains(&command),
            "{command} is not a registered command"
        );
    }
}

#[test]
fn core_module_ids_keep_today_s_tabs_and_draw_leads() {
    const TODAY: &[&str] = &[
        "draw",
        "parametric",
        "model",
        "insert",
        "annotate",
        "view",
        "manage",
        "layout",
    ];
    let modules = all_modules();
    let ids: Vec<&str> = modules.iter().map(|module| module.id()).collect();
    for id in TODAY {
        assert!(
            ids.contains(id),
            "core module `{id}` is gone; ids are {ids:?}"
        );
    }
    assert_eq!(
        ids.first().copied(),
        Some("draw"),
        "Draw must stay the first tab; ids are {ids:?}"
    );
}

/// The Structure tab (S1-E2) is pinned whole: its place right after Annotate,
/// its panels, and for each button its size, button id, label and the command it
/// sends. Moving, relabelling or resizing one is a decision made here on purpose.
#[test]
fn the_structure_tab_is_pinned_after_annotate_with_its_panels_and_commands() {
    let modules = all_modules();
    let ids: Vec<&str> = modules.iter().map(|module| module.id()).collect();
    let annotate = ids
        .iter()
        .position(|id| *id == "annotate")
        .expect("the Annotate tab");
    assert_eq!(ids.get(annotate + 1), Some(&"structure"), "{ids:?}");
    let module = &modules[annotate + 1];
    assert_eq!(module.title(), "Structure");

    let layout: Vec<(String, Vec<String>)> = module
        .ribbon_groups()
        .iter()
        .map(|group| {
            let buttons = group
                .tools
                .iter()
                .map(|item| {
                    let (size, tool) = match item {
                        RibbonItem::LargeTool(tool) => ("large", tool),
                        RibbonItem::LabeledTool(tool) => ("small", tool),
                        _ => panic!("the Structure tab holds only plain buttons"),
                    };
                    format!(
                        "{size} {} \"{}\" -> {}",
                        tool.id,
                        tool.label,
                        event_key(&tool.event)
                    )
                })
                .collect();
            (group.title.to_string(), buttons)
        })
        .collect();
    let expected: Vec<(String, Vec<String>)> = [
        (
            "Vertical",
            &[
                "large COLUMN \"Column\" -> COLUMN",
                "large COLGROUP \"Group Columns\" -> COLGROUP",
                "large WALL \"Wall\" -> WALL",
            ][..],
        ),
        (
            "Horizontal",
            &[
                "large BEAM \"Beam\" -> BEAM",
                "large SLAB \"Slab\" -> SLAB",
                "large OPENING \"Opening\" -> OPENING",
            ][..],
        ),
        (
            "Check & Export",
            &[
                "large STRUCTCHECK \"Check\" -> STRUCTCHECK",
                "large ETABSOUT \"ETABS DXF\" -> ETABSOUT",
                "large STRSCHEDULE \"Schedule\" -> STRSCHEDULE",
            ][..],
        ),
        (
            "Select",
            &[
                "large STRSELECT \"Select All\" -> STRSELECT",
                "large STRPALETTE \"Properties\" -> STRPALETTE",
            ][..],
        ),
        (
            "Labels",
            &[
                "large STRLABELS \"Mark Labels\" -> STRLABELS",
                "large STRNUMBER \"Renumber\" -> STRNUMBER",
                "large STRLEVEL \"Slab Level\" -> STRLEVEL",
            ][..],
        ),
        ("Styles", &[][..]),
    ]
    .iter()
    .map(|(title, buttons)| {
        (
            title.to_string(),
            buttons.iter().map(|button| button.to_string()).collect(),
        )
    })
    .collect();
    assert_eq!(layout, expected);
}

/// Every command the Structure tab sends is a registered command, and none of
/// its button ids is also used on another tab (a shared id would light both).
#[test]
fn the_structure_buttons_send_registered_commands_and_own_their_ids() {
    let registered = crate::command::all_registered_command_names();
    let modules = all_modules();
    let mut own: Vec<&str> = Vec::new();
    let mut others: Vec<&str> = Vec::new();
    for module in &modules {
        for group in module.ribbon_groups() {
            for (id, command) in group_entries(group) {
                if module.id() == "structure" {
                    let command = command.expect("a Structure button sends a command");
                    assert!(
                        registered.contains(&command.to_ascii_uppercase().as_str()),
                        "{command} is not a registered command"
                    );
                    own.push(id);
                } else {
                    others.push(id);
                }
            }
        }
    }
    own.sort_unstable();
    assert_eq!(
        own,
        [
            "BEAM",
            "COLGROUP",
            "COLUMN",
            "ETABSOUT",
            "OPENING",
            "SLAB",
            "STRLABELS",
            "STRLEVEL",
            "STRNUMBER",
            "STRPALETTE",
            "STRSCHEDULE",
            "STRSELECT",
            "STRUCTCHECK",
            "WALL"
        ]
    );
    for id in own {
        assert!(
            !others.contains(&id),
            "{id} is also a button id on another tab"
        );
    }
}
