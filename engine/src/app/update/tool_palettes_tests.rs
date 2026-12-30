//! Tests of the Tool Palettes through the app's own messages: running each kind
//! of tool, the block tool's stored scale, rotation and layer, refusals, the
//! palettes file, Design Center drops, and tools made from the selection.

use super::*;
use crate::app::test_outcome::{succeeds};
use crate::app::tool_palette_store::{default_palettes, load, ToolKind, ToolPalette};
use crate::app::update::design_center::tests::{
    add_fixture_content, add_layer, fresh, messages, scratch, write_drawing,
};
use crate::command::StepInput;
use crate::ui::window::design_center::{Category, DcItem, DcSource};
use crate::ui::window::tool_palettes::TpMsg;
use codec::entities::Insert;
use codec::types::Vector3;
use glam::DVec3;

fn one_palette(tools: Vec<Tool>) -> Vec<ToolPalette> {
    vec![ToolPalette {
        name: "Test".to_string(),
        tools,
    }]
}

fn tool(name: &str, kind: ToolKind) -> Tool {
    Tool {
        name: name.to_string(),
        description: String::new(),
        kind,
    }
}

fn activate(app: &mut OpenCADStudio, index: usize) {
    let _ = app.update(Message::ToolPalette(TpMsg::Activate(index)));
}

fn undo_len(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

#[test]
fn the_default_command_tools_start_their_commands() {
    let mut app = fresh();
    app.tool_palettes.palettes = default_palettes();
    app.tool_palettes.active = 0;
    let line = app.tool_palettes.palettes[0]
        .tools
        .iter()
        .position(|t| matches!(&t.kind, ToolKind::Command { command } if command == "LINE"))
        .expect("the default palette has a Line tool");
    activate(&mut app, line);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_some(),
        "LINE is running"
    );
}

#[test]
fn a_hatch_tool_starts_hatch_and_bad_settings_are_refused_with_the_reason() {
    let mut app = fresh();
    app.tool_palettes.palettes = one_palette(vec![
        tool(
            "Unknown",
            ToolKind::Hatch {
                pattern: "NOSUCHPATTERN".to_string(),
                scale: 1.0,
                angle: 0.0,
                layer: String::new(),
            },
        ),
        tool(
            "NoLayer",
            ToolKind::Hatch {
                pattern: "ANSI31".to_string(),
                scale: 1.0,
                angle: 0.0,
                layer: "NOLAYER".to_string(),
            },
        ),
        tool(
            "Brick",
            ToolKind::Hatch {
                pattern: "ANSI31".to_string(),
                scale: 2.0,
                angle: 45.0,
                layer: String::new(),
            },
        ),
    ]);
    app.tool_palettes.active = 0;
    activate(&mut app, 0);
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(
        messages(&app).contains("Unknown hatch pattern \"NOSUCHPATTERN\""),
        "{}",
        messages(&app)
    );
    activate(&mut app, 1);
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(
        messages(&app).contains("Layer \"NOLAYER\" is not in this drawing"),
        "{}",
        messages(&app)
    );
    activate(&mut app, 2);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_some(),
        "HATCH is running with the tool's pattern"
    );
}

#[test]
fn a_block_tool_places_the_block_with_its_stored_scale_rotation_and_layer_as_one_undo_step() {
    let mut app = fresh();
    let i = app.active_tab;
    app.tabs[i].scene.define_block_raw(
        "DCBLK",
        Vector3::ZERO,
        vec![codec::EntityType::Line(codec::entities::Line::new())],
    );
    add_layer(&mut app.tabs[i].scene.document, "DCWALL", "Continuous");
    app.tool_palettes.palettes = one_palette(vec![tool(
        "Door",
        ToolKind::Block {
            block: "DCBLK".to_string(),
            source: String::new(),
            scale: [2.0, 3.0, 1.0],
            rotation: 90.0,
            layer: "DCWALL".to_string(),
        },
    )]);
    app.tool_palettes.active = 0;
    let undo_before = undo_len(&app);
    activate(&mut app, 0);
    assert!(
        app.tabs[i].active_cmd.is_some(),
        "the block waits for its point"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(10.0, 20.0, 0.0))));
    let placed = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|e| match e {
            codec::EntityType::Insert(ins) if ins.block_name == "DCBLK" => Some(ins.clone()),
            _ => None,
        })
        .expect("the block is placed");
    assert_eq!(
        (placed.x_scale(), placed.y_scale(), placed.z_scale()),
        (2.0, 3.0, 1.0)
    );
    assert!(
        (placed.rotation - 90f64.to_radians()).abs() < 1e-9,
        "{}",
        placed.rotation
    );
    assert_eq!(placed.common.layer, "DCWALL");
    assert_eq!(
        undo_len(&app),
        undo_before + 1,
        "the placement is one undo step"
    );
}

#[test]
fn a_block_tool_for_a_block_the_drawing_lacks_is_refused() {
    let mut app = fresh();
    app.tool_palettes.palettes = one_palette(vec![tool(
        "Missing",
        ToolKind::Block {
            block: "NOPE".to_string(),
            source: String::new(),
            scale: [1.0; 3],
            rotation: 0.0,
            layer: String::new(),
        },
    )]);
    app.tool_palettes.active = 0;
    activate(&mut app, 0);
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(messages(&app).contains("Block \"NOPE\" is not in this drawing"));
}

#[test]
fn a_new_command_tool_is_stored_and_saved_to_the_profile_file() {
    let mut app = fresh();
    let path = scratch("tp-save").join(crate::app::tool_palette_store::FILE_NAME);
    app.tool_palette_file = Some(path.clone());
    app.tool_palettes.palettes = one_palette(Vec::new());
    app.tool_palettes.active = 0;
    let _ = app.update(Message::ToolPalette(TpMsg::AddCommand));
    let _ = app.update(Message::ToolPalette(TpMsg::EditField(
        0,
        "Ellipse".to_string(),
    )));
    let _ = app.update(Message::ToolPalette(TpMsg::EditField(
        2,
        "ELLIPSE".to_string(),
    )));
    let _ = app.update(Message::ToolPalette(TpMsg::EditApply));
    assert_eq!(app.tool_palettes.palettes[0].tools.len(), 1);
    assert!(app.tool_palettes.draft.is_none(), "the editor closes");
    let saved = load(&path).expect("the palettes file is written");
    assert_eq!(saved[0].tools[0].name, "Ellipse");
    assert!(
        matches!(&saved[0].tools[0].kind, ToolKind::Command { command } if command == "ELLIPSE")
    );
}

#[test]
fn palettes_can_be_added_renamed_and_deleted_and_the_file_follows() {
    let mut app = fresh();
    let path = scratch("tp-palettes").join(crate::app::tool_palette_store::FILE_NAME);
    app.tool_palette_file = Some(path.clone());
    app.tool_palettes.palettes = one_palette(Vec::new());
    let _ = app.update(Message::ToolPalette(TpMsg::NewPalette));
    assert_eq!(app.tool_palettes.palettes.len(), 2);
    assert_eq!(app.tool_palettes.active, 1);
    let _ = app.update(Message::ToolPalette(TpMsg::RenameStart(1)));
    let _ = app.update(Message::ToolPalette(TpMsg::RenameInput(
        "Doors".to_string(),
    )));
    let _ = app.update(Message::ToolPalette(TpMsg::RenameCommit));
    assert_eq!(app.tool_palettes.palettes[1].name, "Doors");
    assert_eq!(load(&path).expect("saved")[1].name, "Doors");
    let _ = app.update(Message::ToolPalette(TpMsg::DeletePalette(1)));
    assert_eq!(app.tool_palettes.palettes.len(), 1);
    assert_eq!(load(&path).expect("saved").len(), 1);
}

#[test]
fn a_tool_with_a_bad_value_is_refused_and_nothing_is_stored() {
    let mut app = fresh();
    app.tool_palettes.palettes = one_palette(Vec::new());
    app.tool_palettes.active = 0;
    let _ = app.update(Message::ToolPalette(TpMsg::AddCommand));
    let _ = app.update(Message::ToolPalette(TpMsg::EditField(0, String::new())));
    let _ = app.update(Message::ToolPalette(TpMsg::EditApply));
    assert!(app.tool_palettes.palettes[0].tools.is_empty());
    assert!(
        app.tool_palettes.draft.is_some(),
        "the editor stays open to correct it"
    );
    assert!(
        messages(&app).contains("Name the tool."),
        "{}",
        messages(&app)
    );
}

#[test]
fn a_design_center_block_dropped_on_a_palette_becomes_a_block_tool() {
    let mut app = fresh();
    let path = scratch("tp-drop").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    app.tool_palettes.palettes = one_palette(Vec::new());
    app.tool_palettes.active = 0;
    app.design_center.pressed = Some(DcItem {
        source: DcSource::File(path.clone()),
        category: Category::Blocks,
        name: "DCBLK".to_string(),
    });
    let _ = app.update(Message::ToolPalette(TpMsg::DropRelease));
    let tools = &app.tool_palettes.palettes[0].tools;
    assert_eq!(tools.len(), 1);
    assert_eq!(tools[0].name, "DCBLK");
    assert!(matches!(
        &tools[0].kind,
        ToolKind::Block { block, source, .. } if block == "DCBLK" && source == &path.display().to_string()
    ));
}

#[test]
fn create_tool_palette_makes_one_block_tool_per_block_of_the_drawing() {
    let mut app = fresh();
    let path = scratch("tp-from-drawing").join("source.dxf");
    write_drawing(&path, add_fixture_content);
    let _ = app.update(Message::DesignCenter(
        crate::ui::window::design_center::DcMsg::CreateToolPalette(DcSource::File(path.clone())),
    ));
    let palette = app
        .tool_palettes
        .palettes
        .last()
        .expect("a palette was made");
    assert_eq!(palette.name, "source");
    assert_eq!(palette.tools.len(), 1, "one block in the fixture");
    assert_eq!(palette.tools[0].name, "DCBLK");
    assert!(matches!(
        &palette.tools[0].kind,
        ToolKind::Block { source, .. } if source == &path.display().to_string()
    ));
}

#[test]
fn add_selected_object_makes_a_block_tool_from_the_selected_insert() {
    let mut app = fresh();
    let i = app.active_tab;
    app.tabs[i].scene.define_block_raw(
        "DCBLK",
        Vector3::ZERO,
        vec![codec::EntityType::Line(codec::entities::Line::new())],
    );
    let mut insert = Insert::new("DCBLK".to_string(), Vector3::new(5.0, 6.0, 0.0));
    insert.set_x_scale(2.0);
    insert.set_y_scale(3.0);
    insert.rotation = std::f64::consts::FRAC_PI_2;
    let handle = app.tabs[i]
        .scene
        .add_entity(codec::EntityType::Insert(insert));
    app.tabs[i].scene.select_entity(handle, true);
    app.tool_palettes.palettes = one_palette(Vec::new());
    app.tool_palettes.active = 0;
    let _ = app.update(Message::ToolPalette(TpMsg::AddSelected));
    let draft = app
        .tool_palettes
        .draft
        .clone()
        .expect("the selected insert opens as a tool");
    assert_eq!(draft.values[0], "DCBLK");
    let _ = app.update(Message::ToolPalette(TpMsg::EditApply));
    let made = &app.tool_palettes.palettes[0].tools[0];
    assert!(
        matches!(
            &made.kind,
            ToolKind::Block { block, scale, rotation, .. }
                if block == "DCBLK" && scale[0] == 2.0 && scale[1] == 3.0 && (*rotation - 90.0).abs() < 1e-9
        ),
        "{:?}",
        made.kind
    );
}

#[test]
fn add_selected_object_refuses_when_nothing_suitable_is_selected() {
    let mut app = fresh();
    app.tool_palettes.palettes = one_palette(Vec::new());
    app.tool_palettes.active = 0;
    let _ = app.update(Message::ToolPalette(TpMsg::AddSelected));
    assert!(app.tool_palettes.draft.is_none());
    assert!(
        messages(&app).contains("Select one block reference or one hatch"),
        "{}",
        messages(&app)
    );
}

#[test]
fn toolpalettes_opens_and_closes_the_window() {
    let mut app = fresh();
    succeeds(&mut app, |a| a.run_command_line("TOOLPALETTES"));
    assert!(app.show_tool_palettes);
    assert_eq!(
        app.dock_expanded,
        Some(crate::ui::dock::PanelId::ToolPalettes)
    );
    assert!(app
        .dock
        .location(crate::ui::dock::PanelId::ToolPalettes)
        .is_some());
    succeeds(&mut app, |a| a.run_command_line("TOOLPALETTESCLOSE"));
    assert!(!app.show_tool_palettes);
}

#[test]
fn ctrl_2_and_ctrl_3_toggle_the_design_center_and_the_tool_palettes() {
    let mut app = fresh();
    let _ = app.update(Message::ShortcutPressed("CTRL+2".to_string()));
    assert!(app.show_design_center, "Ctrl+2 shows the Design Center");
    let _ = app.update(Message::ShortcutPressed("CTRL+2".to_string()));
    assert!(!app.show_design_center, "Ctrl+2 again hides it");
    let _ = app.update(Message::ShortcutPressed("CTRL+3".to_string()));
    assert!(app.show_tool_palettes, "Ctrl+3 shows the Tool Palettes");
    let _ = app.update(Message::ShortcutPressed("CTRL+3".to_string()));
    assert!(!app.show_tool_palettes, "Ctrl+3 again hides it");
}

#[test]
fn the_folders_added_to_the_design_center_are_kept_in_the_settings() {
    let mut app = fresh();
    let root = scratch("dc-settings");
    app.dc_add_root(root.clone());
    let saved = app.current_config().settings.design_center_folders;
    assert!(saved.contains(&root.display().to_string()), "{saved:?}");
}

#[test]
fn the_default_hatch_tools_name_patterns_the_app_knows() {
    for palette in default_palettes() {
        for tool in palette.tools {
            if let ToolKind::Hatch { pattern, .. } = &tool.kind {
                let known = matches!(
                    crate::scene::model::hatch_patterns::resolve(pattern),
                    Ok(Some(_))
                );
                assert!(
                    known,
                    "the default tool {} names an unknown pattern {pattern}",
                    tool.name
                );
            }
        }
    }
}
