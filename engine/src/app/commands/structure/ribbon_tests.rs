//! The Structure ribbon tab through the app's own paths (S1-E2): each button
//! reaches its command the way a click sends it, a typed command lights its
//! button, and the command-line suggestions and the shortcut list show the eight
//! commands with the tab's labels and icons. The tab's layout is pinned in
//! `modules::ribbon_baseline_tests`, its icons in `modules::ribbon_icon_tests`.

use crate::app::test_outcome::succeeds;
use crate::app::{Message, OpenCADStudio};
use crate::modules::registry::{click_event, command_icon, ribbon_commands};
use crate::modules::IconKind;
use crate::ui::command_line::ranked_matches;

/// Every Structure command with the label its button shows.
const COMMANDS: &[(&str, &str)] = &[
    ("COLUMN", "Column"),
    ("COLGROUP", "Group Columns"),
    ("WALL", "Wall"),
    ("BEAM", "Beam"),
    ("SLAB", "Slab"),
    ("OPENING", "Opening"),
    ("STRUCTCHECK", "Check"),
    ("ETABSOUT", "ETABS DXF"),
    ("STRSCHEDULE", "Schedule"),
    ("STRSELECT", "Select All"),
    ("STRPALETTE", "Properties"),
    ("STRLABELS", "Mark Labels"),
    ("STRNUMBER", "Renumber"),
    ("STRLEVEL", "Slab Level"),
];

/// A new drawing in metres, the unit the structural tools and the checks need.
fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app
}

/// A new drawing whose INSUNITS is 0 (unitless): structural tools ask its units.
fn unitless_app() -> OpenCADStudio {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 0;
    app
}

/// Click the ribbon button `tool_id` the way the interface sends it.
fn click_button(app: &mut OpenCADStudio, tool_id: &str) {
    let event = click_event(tool_id);
    succeeds(app, |a| {
        a.update(Message::RibbonToolClick {
            tool_id: tool_id.to_string(),
            event,
        })
    });
}

fn active_name(app: &OpenCADStudio) -> Option<&'static str> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.name())
}

#[test]
fn each_drawing_button_starts_its_tool_and_lights_itself() {
    for tool_id in ["COLUMN", "WALL", "BEAM", "SLAB", "OPENING"] {
        let mut app = fresh_app();
        click_button(&mut app, tool_id);
        assert_eq!(active_name(&app), Some(tool_id), "{tool_id} did not start");
        assert_eq!(
            app.ribbon.active_tool(),
            Some(tool_id),
            "{tool_id} is not lit while it runs"
        );
        let history = app.command_line.history_plain_text();
        assert!(!history.contains("Unknown command"), "{tool_id}: {history}");
    }
}

#[test]
fn a_drawing_button_in_a_unitless_drawing_asks_units_before_starting_the_tool() {
    for tool_id in ["BEAM", "WALL", "SLAB"] {
        let mut app = unitless_app();
        let i = app.active_tab;
        let entities = app.tabs[i].scene.document.entities().count();
        let event = click_event(tool_id);
        succeeds(&mut app, |a| {
            a.update(Message::RibbonToolClick {
                tool_id: tool_id.to_string(),
                event,
            })
        });
        assert_eq!(active_name(&app), Some("UNITS"));
        assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Drawing units [Metres/Centimetres/Millimetres]"));
        succeeds(&mut app, |a| a.update(Message::CommandEscape));
        assert_eq!(active_name(&app), None);
        assert_eq!(app.ribbon.active_tool(), None);
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities);
    }
}

#[test]
fn a_typed_structure_command_lights_the_button_that_runs_it() {
    for (command, _) in COMMANDS
        .iter()
        .filter(|(command, _)| {
            !matches!(*command, "STRUCTCHECK" | "ETABSOUT" | "STRSELECT" | "STRPALETTE")
        })
    {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.dispatch_command(command));
        assert_eq!(active_name(&app), Some(*command));
        assert_eq!(app.ribbon.active_tool(), Some(*command));
    }
}

#[test]
fn the_check_button_prints_its_result_and_leaves_nothing_running_or_lit() {
    let mut app = fresh_app();
    click_button(&mut app, "STRUCTCHECK");
    let history = app.command_line.history_plain_text();
    assert!(history.contains("No structural warnings."), "{history}");
    assert_eq!(active_name(&app), None);
    assert_eq!(app.ribbon.active_tool(), None);
}

/// The Schedule button is STRSCHEDULE: it asks the floor height like the typed command, lights itself while the
/// command runs, and a cancel leaves the drawing and the ribbon as they were.
#[test]
fn the_schedule_button_asks_the_floor_height_and_lights_itself() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let entities = app.tabs[i].scene.document.entities().count();
    click_button(&mut app, "STRSCHEDULE");
    assert_eq!(active_name(&app), Some("STRSCHEDULE"));
    assert_eq!(app.ribbon.active_tool(), Some("STRSCHEDULE"));
    let history = app.command_line.history_plain_text();
    assert!(history.contains("Floor height in metres"), "{history}");
    assert!(!history.contains("Unknown command"), "{history}");
    succeeds(&mut app, |a| a.update(Message::CommandEscape));
    assert_eq!(active_name(&app), None);
    assert_eq!(app.ribbon.active_tool(), None);
    assert_eq!(app.tabs[i].scene.document.entities().count(), entities);
}

#[test]
fn the_select_all_button_runs_strselect_and_cancels_a_running_command() {
    let mut app = fresh_app();
    click_button(&mut app, "COLUMN");
    assert_eq!(active_name(&app), Some("COLUMN"));
    click_button(&mut app, "STRSELECT");
    assert!(app.command_line.history_plain_text().contains(
        "STRSELECT: no selectable structural objects in this space."
    ));
    assert_eq!(active_name(&app), None);
    assert_eq!(app.ribbon.active_tool(), None);
}

/// The Properties button is STRPALETTE: in the standalone app it shows the Properties panel (the AutoCAD plugin's
/// properties window) and never hides it, starts no command and lights no button.
#[test]
fn the_properties_button_shows_the_properties_panel_and_leaves_nothing_running_or_lit() {
    for shown in [false, true] {
        let mut app = fresh_app();
        succeeds(&mut app, |a| a.update(Message::ToggleProperties));
        assert_eq!(app.show_properties, false);
        if shown {
            succeeds(&mut app, |a| a.update(Message::ToggleProperties));
            assert!(app.show_properties);
        }
        click_button(&mut app, "STRPALETTE");
        assert!(app.show_properties, "STRPALETTE did not show the Properties panel (shown before: {shown})");
        let history = app.command_line.history_plain_text();
        assert!(!history.contains("Unknown command"), "{history}");
        assert!(history.contains("STRPALETTE: the Properties panel is shown."), "{history}");
        assert_eq!(active_name(&app), None);
        assert_eq!(app.ribbon.active_tool(), None);
    }
}

/// ETABS DXF asks for the file in the save dialog (a task the test does not
/// run), so a click alone leaves the drawing, its history and the ribbon as they
/// were. Writing is covered by the ETABSOUT tests in `structure_export`.
#[test]
fn the_etabs_button_only_asks_for_the_file() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let entities = app.tabs[i].scene.document.entities().count();
    let undo = app.tabs[i].history.undo_stack.len();
    click_button(&mut app, "ETABSOUT");
    assert_eq!(active_name(&app), None);
    assert_eq!(app.ribbon.active_tool(), None);
    assert_eq!(app.tabs[i].scene.document.entities().count(), entities);
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo);
    assert!(!app.tabs[i].dirty);
}

#[test]
fn the_ribbon_commands_list_names_the_eight_commands_with_their_icons() {
    let commands = ribbon_commands();
    for (command, label) in COMMANDS {
        let (listed, icon) = commands
            .get(*command)
            .unwrap_or_else(|| panic!("{command} is not in the ribbon command list"));
        assert_eq!(listed, label, "{command} is listed under another label");
        assert!(
            matches!(icon, IconKind::Svg(_)),
            "{command} has no SVG icon"
        );
        assert!(command_icon(command).is_some(), "{command} has no icon");
        // A transparent-use quote and lower case find the same icon.
        assert_eq!(
            command_icon(&format!("'{}", command.to_ascii_lowercase())),
            command_icon(command)
        );
    }
}

#[test]
fn the_command_line_suggests_each_command_with_its_icon() {
    let app = fresh_app();
    for (command, _) in COMMANDS {
        let suggestions = ranked_matches(
            command,
            &app.command_line.dynamic_commands,
            &app.command_line.command_aliases,
        );
        assert_eq!(
            suggestions.first().map(String::as_str),
            Some(*command),
            "typing {command} does not suggest it first: {suggestions:?}"
        );
        assert!(
            command_icon(command).is_some(),
            "the {command} suggestion row has no icon"
        );
    }
}

#[test]
fn the_shortcut_list_offers_each_command_under_the_ribbon_label() {
    let actions = crate::app::navigation::actions();
    for (command, label) in COMMANDS {
        let action = actions
            .iter()
            .find(|action| action.id == *command)
            .unwrap_or_else(|| panic!("{command} is not in the shortcut list"));
        assert_eq!(action.label, *label);
        assert!(action.icon.is_some(), "{command} has no icon in the list");
    }
}

#[test]
fn styles_pick_beam_color_and_toggle_slab_outlines_through_the_app() {
    use crate::structural::style::Element;
    use codec::types::Color;

    let mut app = fresh_app();
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[app.active_tab].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    let structure = crate::modules::registry::all_modules().iter()
        .position(|module| module.id() == "structure").expect("the Structure tab");
    succeeds(&mut app, |app| app.update(Message::RibbonSelectTab(structure)));
    for text in ["BEAM", "0,0", "6,0", "", "", "SLAB", "T", "Solid", "TH", "20", "0,0", "6,0", "6,4", "0,4", "", ""] {
        succeeds(&mut app, |app| app.update(Message::CommandInput(text.to_owned())));
        succeeds(&mut app, |app| app.update(Message::CommandSubmit));
    }
    succeeds(&mut app, |app| app.update(Message::StructureStyleElement(Element::DroppedBeam)));
    assert_eq!(app.ribbon.structure_element(), Element::DroppedBeam);
    let i = app.active_tab;
    let undo = app.tabs[i].history.undo_stack.len();
    succeeds(&mut app, |app| app.update(Message::StructuralStyleColor(Element::DroppedBeam, Color::Index(5))));
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo + 1);
    let doc = &app.tabs[i].scene.document;
    let beams = Element::DroppedBeam.governed_layers(doc);
    assert!(!beams.is_empty());
    for name in &beams {
        assert!(name.starts_with("STR B "));
        assert_eq!(doc.layers.get(name).expect("a beam layer").color, Color::Index(5));
    }
    let slabs = Element::SlabOutline.governed_layers(doc);
    assert!(!slabs.is_empty());
    assert!(app.ribbon.structure_slab_outlines());
    for shown in [false, true] {
        succeeds(&mut app, |app| app.update(Message::StructuralSlabOutlines(shown)));
        assert_eq!(app.ribbon.structure_slab_outlines(), shown);
        for name in &slabs {
            assert_eq!(app.tabs[i].scene.document.layers.get(name).expect("a slab layer").is_off(), !shown);
        }
    }
}
