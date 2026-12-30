//! L1 layers: the current layer's spelling, layer-name rules, LAYDEL on a
//! locked layer, and QSELECT / SELECTSIMILAR keeping hidden objects out. Each
//! test drives the app through its command entry points and checks the
//! drawing and the history lines it prints.

use codec::entities::Line;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::app::test_outcome::{refused, reply_ok, succeeds};
use crate::app::{Message, OpenCADStudio, QSelectMode, QSelectOp, QSelectScope};
use crate::command::StepInput;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    reply_ok(&app.automation_op(r#"{"op":"new"}"#));
    app
}

fn add_line(app: &mut OpenCADStudio, layer: &str, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let mut line = Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    );
    line.common.layer = layer.to_string();
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

/// Draws one LINE on the current layer through the LINE command.
fn draw_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let before: Vec<Handle> = app.tabs[i]
        .scene
        .document
        .entities()
        .map(|e| e.common().handle)
        .collect();
    succeeds(app, |a| a.run_command_line("LINE"));
    succeeds(app, |a| {
        a.feed_command(StepInput::Point(DVec3::new(from.0, from.1, 0.0)))
    });
    succeeds(app, |a| {
        a.feed_command(StepInput::Point(DVec3::new(to.0, to.1, 0.0)))
    });
    succeeds(app, |a| a.feed_command(StepInput::Escape));
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .entities()
        .map(|e| e.common().handle)
        .find(|h| !before.contains(h))
        .expect("LINE drew one object")
}

fn layer_of(app: &OpenCADStudio, handle: Handle) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .map(|e| e.common().layer.clone())
        .unwrap_or_default()
}

fn live(app: &OpenCADStudio, handle: Handle) -> bool {
    let i = app.active_tab;
    app.tabs[i].scene.document.get_entity(handle).is_some()
}

fn has_layer(app: &OpenCADStudio, name: &str) -> bool {
    let i = app.active_tab;
    app.tabs[i].scene.document.layers.contains(name)
}

fn layer_names(app: &OpenCADStudio) -> Vec<String> {
    let i = app.active_tab;
    let mut names: Vec<String> = app.tabs[i]
        .scene
        .document
        .layers
        .iter()
        .map(|layer| layer.name.clone())
        .collect();
    names.sort();
    names
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

// ── L1-001 ──────────────────────────────────────────────────────────────────

#[test]
fn clayer_with_a_typed_spelling_makes_the_tables_layer_current_for_new_lines() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("CLAYER walls"));
    let i = app.active_tab;
    assert_eq!(app.tabs[i].active_layer, "Walls");
    assert_eq!(
        app.tabs[i].scene.document.header.current_layer_name,
        "Walls"
    );
    assert_eq!(app.ribbon.active_layer, "Walls");
    let line = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    assert_eq!(layer_of(&app, line), "Walls");
}

#[test]
fn layer_set_with_a_typed_spelling_makes_the_tables_layer_current_for_new_lines() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER SET walls"));
    let i = app.active_tab;
    assert_eq!(app.tabs[i].active_layer, "Walls");
    assert_eq!(
        app.tabs[i].scene.document.header.current_layer_name,
        "Walls"
    );
    let line = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    assert_eq!(layer_of(&app, line), "Walls");
}

// ── L1-007 ──────────────────────────────────────────────────────────────────

#[test]
fn layer_new_and_layer_make_refuse_a_name_autocad_forbids_and_say_why() {
    let mut app = fresh_app();
    let before = layer_names(&app);
    refused(&mut app, "not a valid layer name", |a| {
        a.run_command_line("LAYER NEW a/b")
    });
    assert_eq!(layer_names(&app), before, "LAYER NEW a/b adds nothing");
    assert!(
        messages(&app).contains("not a valid layer name"),
        "{}",
        messages(&app)
    );

    refused(&mut app, "not a valid layer name", |a| {
        a.run_command_line("LAYER MAKE \"Wall*\"")
    });
    assert_eq!(
        layer_names(&app),
        before,
        "LAYER MAKE \"Wall*\" adds nothing"
    );
    assert!(!has_layer(&app, "Wall*"));
    let i = app.active_tab;
    assert_eq!(app.tabs[i].scene.document.header.current_layer_name, "0");
}

#[test]
fn layer_manager_rename_to_a_forbidden_name_keeps_the_old_name_and_says_why() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    app.refresh_layer_panel();
    let i = app.active_tab;
    let idx = app.tabs[i]
        .layers
        .layers
        .iter()
        .position(|layer| layer.name == "Walls")
        .expect("the layer panel lists Walls");
    app.tabs[i].layers.editing = Some(idx);
    app.tabs[i].layers.edit_buf = "Wall*".to_string();
    let _ = app.on_layer_rename_commit();
    assert!(has_layer(&app, "Walls"));
    assert!(!has_layer(&app, "Wall*"));
    assert!(
        messages(&app).contains("not a valid layer name"),
        "{}",
        messages(&app)
    );
}

// ── L1-009 ──────────────────────────────────────────────────────────────────

#[test]
fn dwgunits_scales_dimension_sizes_of_a_zero_dimscale_style_and_fixed_text_heights() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let factor = 1.0 / 25.4;
    {
        let doc = &mut app.tabs[i].scene.document;
        doc.header.insertion_units = 4; // Millimeters
        let style = doc
            .dim_styles
            .get_mut("Standard")
            .expect("the new drawing has a Standard dimension style");
        style.dimscale = 0.0;
        style.dimtxt = 2.5;
        style.dimasz = 2.5;
        let text = doc
            .text_styles
            .get_mut("Standard")
            .expect("the new drawing has a Standard text style");
        text.height = 2.5;
    }
    succeeds(&mut app, |a| a.run_command_line("DWGUNITS in"));
    let doc = &app.tabs[i].scene.document;
    let style = doc
        .dim_styles
        .get("Standard")
        .expect("Standard dimension style");
    assert!(
        (style.dimtxt - 2.5 * factor).abs() < 1e-9,
        "dimtxt {}",
        style.dimtxt
    );
    assert!(
        (style.dimasz - 2.5 * factor).abs() < 1e-9,
        "dimasz {}",
        style.dimasz
    );
    let text = doc
        .text_styles
        .get("Standard")
        .expect("Standard text style");
    assert!(
        (text.height - 2.5 * factor).abs() < 1e-9,
        "height {}",
        text.height
    );
}

// ── L1-010 ──────────────────────────────────────────────────────────────────

#[test]
fn laydel_on_a_locked_layer_is_refused_and_changes_nothing() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Hold"));
    let line = add_line(&mut app, "Hold", (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Hold"));
    refused(
        &mut app,
        "Layer \"Hold\" is locked and cannot be deleted.",
        |a| a.run_command_line("LAYDEL Hold"),
    );
    assert!(has_layer(&app, "Hold"), "the locked layer stays");
    assert!(live(&app, line), "its object stays");
    assert_eq!(layer_of(&app, line), "Hold");
    assert!(
        messages(&app).contains("Layer \"Hold\" is locked and cannot be deleted."),
        "{}",
        messages(&app)
    );
}

#[test]
fn laydel_on_an_unlocked_layer_deletes_its_objects_and_reports_the_true_count() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Hold"));
    let first = add_line(&mut app, "Hold", (0.0, 0.0), (10.0, 0.0));
    let second = add_line(&mut app, "Hold", (0.0, 5.0), (10.0, 5.0));
    succeeds(&mut app, |a| a.run_command_line("LAYDEL Hold"));
    assert!(!has_layer(&app, "Hold"));
    assert!(!live(&app, first) && !live(&app, second));
    assert!(
        messages(&app).contains("and 2 object(s)"),
        "{}",
        messages(&app)
    );
}

#[test]
fn laydel_erases_objects_on_a_layer_name_that_differs_only_in_case() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    let line = add_line(&mut app, "WALLS", (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("LAYDEL Walls"));
    assert!(!has_layer(&app, "Walls"));
    assert!(
        !live(&app, line),
        "an object on WALLS goes with the layer named Walls"
    );
    assert!(
        messages(&app).contains("and 1 object(s)"),
        "{}",
        messages(&app)
    );
}

// ── L1-012 ──────────────────────────────────────────────────────────────────

/// Selects one layer row in the Layer Manager, as a click on it would.
fn select_layer_rows(app: &mut OpenCADStudio, names: &[&str]) {
    let i = app.active_tab;
    app.refresh_layer_panel();
    let rows: Vec<usize> = names
        .iter()
        .map(|name| {
            app.tabs[i]
                .layers
                .layers
                .iter()
                .position(|layer| layer.name == *name)
                .expect("the layer is listed")
        })
        .collect();
    app.tabs[i].layers.selected = rows.first().copied();
    app.tabs[i].layers.selected_multi = rows;
}

#[test]
fn layer_manager_delete_refuses_a_layer_with_objects_whether_or_not_it_is_locked() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Hold"));
    let line = add_line(&mut app, "Hold", (0.0, 0.0), (10.0, 0.0));
    select_layer_rows(&mut app, &["Hold"]);
    let _ = app.update(Message::LayerDelete);
    assert!(has_layer(&app, "Hold") && live(&app, line));
    assert!(
        messages(&app).contains("Layer \"Hold\" has 1 object(s) and cannot be deleted"),
        "{}",
        messages(&app)
    );

    succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Hold"));
    select_layer_rows(&mut app, &["Hold"]);
    let _ = app.update(Message::LayerDelete);
    assert!(
        has_layer(&app, "Hold") && live(&app, line),
        "a locked layer with objects stays too"
    );
}

#[test]
fn layer_manager_delete_refuses_the_current_layer() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER SET Walls"));
    select_layer_rows(&mut app, &["Walls"]);
    let _ = app.update(Message::LayerDelete);
    assert!(has_layer(&app, "Walls"));
    assert!(
        messages(&app).contains("is the current layer and cannot be deleted"),
        "{}",
        messages(&app)
    );
}

#[test]
fn an_empty_layer_deleted_by_the_layer_manager_comes_back_with_one_undo() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Empty1"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Empty2"));
    let before = layer_names(&app);
    select_layer_rows(&mut app, &["Empty1", "Empty2"]);
    let _ = app.update(Message::LayerDelete);
    assert!(!has_layer(&app, "Empty1") && !has_layer(&app, "Empty2"));
    let _ = app.update(Message::Undo);
    assert_eq!(
        layer_names(&app),
        before,
        "one undo step restores both layers"
    );
}

#[test]
fn a_layer_used_only_inside_a_block_definition_is_refused_too() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Inside"));
    let i = app.active_tab;
    let _ = app.tabs[i]
        .scene
        .add_entity(EntityType::Block(codec::entities::Block::new(
            "BLKX",
            Vector3::new(0.0, 0.0, 0.0),
        )));
    let line = add_line(&mut app, "Inside", (0.0, 0.0), (1.0, 0.0));
    let _ = app.tabs[i]
        .scene
        .add_entity(EntityType::BlockEnd(codec::entities::BlockEnd::new()));
    select_layer_rows(&mut app, &["Inside"]);
    let _ = app.update(Message::LayerDelete);
    assert!(has_layer(&app, "Inside") && live(&app, line));
    assert!(
        messages(&app).contains("Layer \"Inside\" has 1 object(s)"),
        "{}",
        messages(&app)
    );
}

#[test]
fn qselect_and_selectsimilar_skip_frozen_objects_so_erase_keeps_them() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Old"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    let a = add_line(&mut app, "Walls", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "Old", (0.0, 5.0), (10.0, 5.0));
    succeeds(&mut app, |a| a.run_command_line("LAYER FREEZE Old"));
    let i = app.active_tab;

    let n = app.tabs[i].scene.qselect(
        QSelectScope::CurrentSpace,
        Some("Line"),
        None,
        QSelectOp::Any,
        "",
        QSelectMode::Include,
        false,
    );
    assert_eq!(n, 1, "QSELECT counts only the visible line");
    let selected: Vec<Handle> = app.tabs[i]
        .scene
        .selected_entities()
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    assert_eq!(selected, vec![a]);

    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[a]);
    let added = app.tabs[i].scene.select_similar(128);
    assert_eq!(added, 0, "SELECTSIMILAR by type adds no frozen line");

    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert!(!live(&app, a));
    assert!(live(&app, b), "the frozen line survives ERASE");
}

#[test]
fn qselect_numeric_operators_compare_the_exact_length_not_its_display() {
    let mut app = fresh_app();
    let exact = add_line(&mut app, "0", (0.0, 0.0), (12.5, 0.0));
    let long = add_line(&mut app, "0", (0.0, 5.0), (100.00004, 5.0));
    let i = app.active_tab;
    let count = |app: &mut OpenCADStudio, op: QSelectOp, value: &str| {
        app.tabs[i].scene.qselect(
            QSelectScope::CurrentSpace,
            Some("Line"),
            Some("length"),
            op,
            value,
            QSelectMode::Include,
            false,
        )
    };
    assert_eq!(count(&mut app, QSelectOp::Eq, "12.5"), 1);
    let selected: Vec<Handle> = app.tabs[i]
        .scene
        .selected_entities()
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    assert_eq!(selected, vec![exact]);
    assert_eq!(count(&mut app, QSelectOp::Gt, "100.00002"), 1);
    let selected: Vec<Handle> = app.tabs[i]
        .scene
        .selected_entities()
        .into_iter()
        .map(|(h, _)| h)
        .collect();
    assert_eq!(selected, vec![long]);
    assert_eq!(count(&mut app, QSelectOp::Lt, "100.00002"), 1);
}

#[test]
fn qselect_by_length_over_many_lines_matches_a_brute_force_count() {
    let mut app = fresh_app();
    let mut expected = 0usize;
    for n in 0..2000 {
        let length = 90.0 + (n as f64) * 0.05;
        add_line(&mut app, "0", (0.0, n as f64), (length, n as f64));
        if length > 100.0 {
            expected += 1;
        }
    }
    let i = app.active_tab;
    let n = app.tabs[i].scene.qselect(
        QSelectScope::CurrentSpace,
        Some("Line"),
        Some("length"),
        QSelectOp::Gt,
        "100",
        QSelectMode::Include,
        false,
    );
    assert_eq!(n, expected);
}

#[test]
fn freezing_the_current_layer_is_refused_and_it_stays_thawed() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER SET Walls"));
    refused(&mut app, "Cannot freeze the current layer.", |a| {
        a.run_command_line("LAYER FREEZE Walls")
    });
    let i = app.active_tab;
    assert!(!app.tabs[i]
        .scene
        .document
        .layers
        .get("Walls")
        .unwrap()
        .is_frozen());
    assert!(
        messages(&app).contains("Cannot freeze the current layer."),
        "{}",
        messages(&app)
    );
}

#[test]
fn layoff_on_layer_zero_turns_it_off_and_names_it() {
    let mut app = fresh_app();
    let line = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[line]);
    succeeds(&mut app, |a| a.run_command_line("LAYOFF"));
    assert!(!app.tabs[i].scene.document.layers.get("0").unwrap().is_off());
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("Yes".into())));
    assert!(app.tabs[i].scene.document.layers.get("0").unwrap().is_off());
    assert!(
        messages(&app).contains("Layer(s) turned off: 0."),
        "{}",
        messages(&app)
    );
}

#[test]
fn layoff_and_layer_off_default_to_no_on_the_current_layer() {
    for command in ["LAYOFF", "-LAYER"] {
        // -LAYER is typed step by step: on one line its closing Enter would
        // answer the question. It returns to its option prompt after OFF;
        // Enter ends it, as in AutoCAD.
        let start = |app: &mut OpenCADStudio| {
            succeeds(app, |a| a.run_command_line(command));
            if command == "-LAYER" {
                succeeds(app, |a| a.feed_command(StepInput::Text("OFF".into())));
                succeeds(app, |a| a.feed_command(StepInput::Text("0".into())));
            }
        };
        let finish = |app: &mut OpenCADStudio| {
            if app.tabs[app.active_tab].active_cmd.is_some() {
                succeeds(app, |a| a.feed_command(StepInput::Enter));
            }
        };
        let mut app = fresh_app();
        let line = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
        let i = app.active_tab;
        app.tabs[i].scene.select_entities(&[line]);
        start(&mut app);
        assert!(messages(&app).contains("Really want layer 0 (the CURRENT layer) off? <N>"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(!app.tabs[i].scene.document.layers.get("0").unwrap().is_off());
        finish(&mut app);
        // LAYOFF consumed the preselection; pick the object again.
        app.tabs[i].scene.select_entities(&[line]);
        start(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("No".into())));
        assert!(!app.tabs[i].scene.document.layers.get("0").unwrap().is_off());
        finish(&mut app);
        app.tabs[i].scene.select_entities(&[line]);
        start(&mut app);
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("Yes".into())));
        assert!(app.tabs[i].scene.document.layers.get("0").unwrap().is_off());
    }
}

#[test]
fn laymch_gathers_until_enter_and_matches_by_pick_or_existing_name() {
    for by_name in [false, true] {
        let mut app = fresh_app();
        for name in ["Walls", "Doors", "Locked"] {
            succeeds(&mut app, |a| a.run_command_line(&format!("LAYER NEW {name}")));
        }
        let first = add_line(&mut app, "Walls", (0.0, 0.0), (10.0, 0.0));
        let second = add_line(&mut app, "Walls", (0.0, 10.0), (10.0, 10.0));
        let locked = add_line(&mut app, "Locked", (0.0, 20.0), (10.0, 20.0));
        let source = add_line(&mut app, "Doors", (0.0, 30.0), (10.0, 30.0));
        succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Locked"));
        let i = app.active_tab;
        if by_name {
            app.tabs[i].scene.select_entities(&[first, second, locked]);
        }
        succeeds(&mut app, |a| a.run_command_line("LAYMCH"));
        if !by_name {
            succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![first])));
            assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Select objects to be changed:"));
            succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![first, second, locked])));
            succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        }
        assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Select object on destination layer or [Name]:"));
        if by_name {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("Name".into())));
            refused(&mut app, "does not exist", |a| a.feed_command(StepInput::Text("Missing".into())));
            assert_eq!(layer_of(&app, first), "Walls");
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("doors".into())));
        } else {
            succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(source, DVec3::ZERO)));
        }
        assert_eq!(layer_of(&app, first), "Doors");
        assert_eq!(layer_of(&app, second), "Doors");
        assert_eq!(layer_of(&app, locked), "Locked");
        assert!(messages(&app).contains("2 objects changed to layer \"Doors\"."));
        assert!(messages(&app).contains("1 was on a locked layer."));
        app.undo_steps(1);
        assert_eq!(layer_of(&app, first), "Walls");
        assert_eq!(layer_of(&app, second), "Walls");
    }
}

#[test]
fn layiso_gathers_and_restores_off_and_locked_states_in_both_modes() {
    for off in [false, true] {
        let mut app = fresh_app();
        for name in ["Walls", "Doors", "Hidden", "Locked"] {
            succeeds(&mut app, |a| a.run_command_line(&format!("LAYER NEW {name}")));
        }
        succeeds(&mut app, |a| a.run_command_line("LAYER OFF Hidden"));
        succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Locked"));
        let wall = add_line(&mut app, "Walls", (0.0, 0.0), (10.0, 0.0));
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("LAYISO"));
        assert!(app.tabs[i].active_cmd.as_ref().unwrap().prompt().contains("Select objects on the layer(s) to be isolated or [Settings]:"));
        if off {
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("Settings".into())));
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("Off".into())));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![wall])));
        assert!(!app.tabs[i].scene.document.layers.get("Doors").unwrap().is_off());
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let door = app.tabs[i].scene.document.layers.get("Doors").unwrap();
        assert_eq!(door.is_off(), off);
        assert_eq!(door.is_locked(), !off);
        succeeds(&mut app, |a| a.run_command_line("LAYUNISO"));
        let door = app.tabs[i].scene.document.layers.get("Doors").unwrap();
        assert!(!door.is_off());
        assert!(!door.is_locked());
        assert!(app.tabs[i].scene.document.layers.get("Hidden").unwrap().is_off());
        assert!(app.tabs[i].scene.document.layers.get("Locked").unwrap().is_locked());
    }
}

#[test]
fn layer_on_switches_a_layer_on_and_keeps_it_frozen() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW A"));
    succeeds(&mut app, |a| a.run_command_line("LAYER FREEZE A"));
    succeeds(&mut app, |a| a.run_command_line("LAYER OFF A"));
    succeeds(&mut app, |a| a.run_command_line("LAYER ON A"));
    let i = app.active_tab;
    let layer = app.tabs[i].scene.document.layers.get("A").unwrap();
    assert!(!layer.is_off());
    assert!(layer.is_frozen(), "LAYER ON does not thaw");
}

#[test]
fn layer_color_outside_the_aci_range_is_refused_and_the_color_kept() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    let i = app.active_tab;
    let before = app.tabs[i]
        .scene
        .document
        .layers
        .get("Walls")
        .unwrap()
        .color;
    for (typed, reason) in [
        ("300", "LAYER COLOR: 300 is not a layer color"),
        ("0", "LAYER COLOR: 0 is not a layer color"),
        ("256", "LAYER COLOR: 256 is not a layer color"),
        ("-256", "LAYER COLOR: -256 is not a layer color"),
        ("-300", "LAYER COLOR: -300 is not a layer color"),
        ("abc", "Usage: LAYER COLOR"),
    ] {
        refused(&mut app, reason, |a| {
            a.run_command_line(&format!("LAYER COLOR Walls {typed}"))
        });
        let layer = app.tabs[i].scene.document.layers.get("Walls").unwrap();
        assert_eq!(layer.color, before, "typed {typed}");
        assert!(!layer.is_off(), "typed {typed} leaves the layer on");
        assert!(
            messages(&app).contains(reason),
            "typed {typed}: {}",
            messages(&app)
        );
    }
    succeeds(&mut app, |a| a.run_command_line("LAYER COLOR Walls 1"));
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .layers
            .get("Walls")
            .unwrap()
            .color,
        codec::types::Color::Index(1)
    );
}

#[test]
fn a_negative_layer_color_sets_its_magnitude_and_turns_the_layer_off_as_autocad_does() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER COLOR Walls -3"));
    let i = app.active_tab;
    let layer = app.tabs[i].scene.document.layers.get("Walls").unwrap();
    assert_eq!(layer.color, codec::types::Color::Index(3));
    assert!(layer.is_off(), "a negative ACI turns the layer off");
    assert!(
        messages(&app).contains("color set to ACI 3 and turned off"),
        "{}",
        messages(&app)
    );
    // The drawing keeps the sign: DXF writes colour -3 for an off layer and reads it back as off.
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .unwrap();
    let decoded = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .unwrap()
        .read()
        .unwrap();
    let back = decoded.layers.get("Walls").unwrap();
    assert!(back.is_off());
    assert_eq!(back.color, codec::types::Color::Index(3));
}

#[test]
fn layunniso_after_an_undone_isolation_restores_nothing_and_keeps_later_changes() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Doors"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER SET Walls"));
    succeeds(&mut app, |a| a.run_command_line("LAYER SET 0"));
    let wall = add_line(&mut app, "Walls", (0.0, 0.0), (10.0, 0.0));
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(&[wall]);
    succeeds(&mut app, |a| a.run_command_line("LAYISO"));
    app.undo_steps(1);
    succeeds(&mut app, |a| a.run_command_line("LAYER OFF Doors"));
    succeeds(&mut app, |a| a.run_command_line("LAYUNISO"));
    assert!(
        messages(&app).contains("nothing is isolated"),
        "{}",
        messages(&app)
    );
    assert!(
        app.tabs[i]
            .scene
            .document
            .layers
            .get("Doors")
            .unwrap()
            .is_off(),
        "the change made after the undo stays"
    );
}

#[test]
fn laymrg_refuses_a_locked_source_layer_and_keeps_its_objects() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Src"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Dst"));
    let line = add_line(&mut app, "Src", (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Src"));
    refused(&mut app, "is locked", |a| {
        a.run_command_line("LAYMRG Src Dst")
    });
    assert!(has_layer(&app, "Src"));
    assert_eq!(layer_of(&app, line), "Src");
    assert!(messages(&app).contains("is locked"), "{}", messages(&app));
}

#[test]
fn merging_into_a_differently_spelled_layer_puts_objects_on_the_tables_spelling() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Src"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Walls"));
    let line = add_line(&mut app, "Src", (0.0, 0.0), (10.0, 0.0));
    let i = app.active_tab;
    crate::modules::draw::layers::laytrans::merge_layer(
        &mut app.tabs[i].scene,
        "Src",
        "walls",
        false,
    );
    assert_eq!(layer_of(&app, line), "Walls");
    assert!(!has_layer(&app, "Src"));
}

#[test]
fn translate_skips_the_objects_of_a_locked_layer_and_moves_them_once_unlocked() {
    use crate::modules::draw::layers::laytrans::{translate, Mapping, Options};

    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Src"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW Dst"));
    let line = add_line(&mut app, "Src", (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("LAYER LOCK Src"));
    let i = app.active_tab;
    let mappings = [Mapping {
        from: "Src".to_string(),
        to: "Dst".to_string(),
    }];

    let report = translate(
        &mut app.tabs[i].scene,
        &mappings,
        &[],
        "0",
        Options::default(),
    );
    assert_eq!(report.objects(), 0);
    assert!(
        report
            .skipped
            .iter()
            .any(|(from, reason)| from == "Src" && reason == "the layer is locked"),
        "{report:?}"
    );
    assert_eq!(
        layer_of(&app, line),
        "Src",
        "the locked layer keeps its object"
    );
    assert!(has_layer(&app, "Src"));

    succeeds(&mut app, |a| a.run_command_line("LAYER UNLOCK Src"));
    let report = translate(
        &mut app.tabs[i].scene,
        &mappings,
        &[],
        "0",
        Options::default(),
    );
    assert_eq!(report.objects(), 1);
    assert_eq!(layer_of(&app, line), "Dst");
}

// ── KN1-038 ─────────────────────────────────────────────────────────────────

#[test]
fn a_property_filter_shows_the_layers_its_expression_selects_and_says_when_it_cannot_read_it() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW E-WALLS"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW ARCH"));
    let i = app.active_tab;
    app.layer_filter_new(false);
    let filter = app.tabs[i]
        .layers
        .active_filter
        .clone()
        .expect("the new filter is shown");
    app.layer_filter_set_expression("NAME==\"E-*\"".to_string());
    let shown = |app: &OpenCADStudio| -> Vec<String> {
        app.tabs[app.active_tab]
            .layers
            .layers
            .iter()
            .filter(|layer| app.tabs[app.active_tab].layers.shows_filtered_layer(layer))
            .map(|layer| layer.name.clone())
            .collect()
    };
    assert_eq!(shown(&app), vec!["E-WALLS".to_string()]);
    assert!(app.tabs[i]
        .scene
        .document
        .layer_filters()
        .iter()
        .any(|f| f.name == filter));

    app.layer_filter_set_expression("NAME==\"E-*\" AND PLOTSTYLE==\"x\"".to_string());
    assert!(
        shown(&app).is_empty(),
        "an expression that cannot be read shows no layers"
    );
    let views = &app.tabs[i].layers.filters;
    assert!(views.iter().any(|view| matches!(
        &view.kind,
        crate::ui::window::layers::FilterViewKind::Property { expr: Err(reason), .. } if reason.contains("PLOTSTYLE")
    )));
}

#[test]
fn a_group_filter_holds_the_selected_layers_and_deleting_it_keeps_the_layers() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW A"));
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW B"));
    let i = app.active_tab;
    app.refresh_layer_panel();
    let row = app.tabs[i]
        .layers
        .layers
        .iter()
        .position(|layer| layer.name == "A")
        .expect("A is listed");
    app.tabs[i].layers.selected = Some(row);
    app.tabs[i].layers.selected_multi = vec![row];
    app.layer_filter_new(true);
    let group = app.tabs[i]
        .layers
        .active_filter
        .clone()
        .expect("the group is shown");
    let members = app.tabs[i]
        .layers
        .filters
        .iter()
        .find_map(|view| match &view.kind {
            crate::ui::window::layers::FilterViewKind::Group { members } => Some(members.clone()),
            _ => None,
        })
        .expect("a group filter");
    assert_eq!(members, vec!["A".to_string()]);
    app.layer_filter_delete();
    assert!(app.tabs[i].layers.active_filter.is_none());
    assert!(has_layer(&app, "A") && has_layer(&app, "B"));
    assert!(app.tabs[i]
        .scene
        .document
        .layer_filters()
        .iter()
        .all(|f| f.name != group));
}

#[test]
fn a_filter_nested_under_another_keeps_its_reference_through_edits_and_is_listed_flat() {
    use codec::layer_filters::{LayerFilter, LayerFilterKind};

    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("LAYER NEW E-WALLS"));
    let i = app.active_tab;
    app.layer_filter_new(false);
    let parent = app.tabs[i]
        .layers
        .active_filter
        .clone()
        .expect("the new filter is shown");
    // A filter nested under the parent: a record of its own, referenced by the parent.
    let child = app.tabs[i].scene.document.store_layer_filter(LayerFilter {
        name: "LIGHTS".to_string(),
        kind: LayerFilterKind::Property {
            expression: "NAME==\"L-*\"".to_string(),
        },
        nested: Vec::new(),
    });
    let mut stored = app.tabs[i]
        .scene
        .document
        .layer_filters()
        .into_iter()
        .find(|f| f.name == parent)
        .expect("the parent is stored");
    stored.nested = vec![child];
    app.tabs[i].scene.document.store_layer_filter(stored);
    let nested_of_parent = |app: &OpenCADStudio| -> Vec<codec::Handle> {
        app.tabs[app.active_tab]
            .scene
            .document
            .layer_filters()
            .into_iter()
            .find(|f| f.name == parent)
            .map(|f| f.nested)
            .unwrap_or_default()
    };

    app.layer_filter_set_expression("NAME==\"E-*\"".to_string());
    assert_eq!(
        nested_of_parent(&app),
        vec![child],
        "an edit keeps the nesting"
    );
    assert!(
        app.tabs[i]
            .layers
            .filters
            .iter()
            .any(|view| view.name == "LIGHTS"),
        "the nested filter is listed in the strip"
    );

    app.tabs[i].layers.filter_name_edit = "Nested parent".to_string();
    app.layer_filter_rename();
    assert_eq!(
        app.tabs[i]
            .scene
            .document
            .layer_filters()
            .iter()
            .filter(|f| f.name == "Nested parent")
            .count(),
        1
    );
    let renamed = app.tabs[i]
        .scene
        .document
        .layer_filters()
        .into_iter()
        .find(|f| f.name == "Nested parent")
        .expect("the parent is renamed");
    assert_eq!(renamed.nested, vec![child], "a rename keeps the nesting");
}

#[test]
fn setvar_pickauto_reads_and_sets_zero_or_one() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKAUTO 0"));
    assert!(
        messages(&app).contains("PICKAUTO = 0"),
        "{}",
        messages(&app)
    );
    // The live flag the pick reads, and the profile kept for the person, both change.
    assert!(!app.pick_auto, "SETVAR PICKAUTO 0 turns the pick flag off");
    assert!(!app.profile_variables.pickauto, "and the profile keeps it");
    succeeds(&mut app, |a| a.run_command_line("SETVAR PICKAUTO"));
    assert!(
        messages(&app).contains("PICKAUTO = 0"),
        "{}",
        messages(&app)
    );
    refused(&mut app, "0 or 1 required", |a| {
        a.run_command_line("SETVAR PICKAUTO 2")
    });
    assert!(
        messages(&app).contains("0 or 1 required"),
        "{}",
        messages(&app)
    );
}
