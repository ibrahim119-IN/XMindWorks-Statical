#[test]
fn oc03_parent_probe_free_text_undo_preserves_drawing() {
    let (mut app, _) = app_with_cell_command("Original");
    let cmd=app.tabs[0].active_cmd.take();
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
    app.tabs[0].active_cmd=cmd;
    app.command_line.input="New prose".into();
    let before=app.automation_op(r#"{"op":"entities"}"#)["total"].clone();
    let task=app.update(Message::ShortcutFocusResolved{
        key:"CTRL+Z".into(),focus:crate::app::PasteFocus::CommandLine});
    app.drive_headless_task(task).unwrap();
    let after=app.automation_op(r#"{"op":"entities"}"#)["total"].clone();
    println!("focused TABLECELL CtrlZ: before={before},after={after}");
    assert_eq!(after,before,"Free-text editing must not undo prior drawing geometry");
}

#[test]
fn oc03_parent_probe_client_and_ribbon_command_have_one_owner() {
    let mut app=OpenCADStudio::new_for_test();
    app.main_window=Some(iced::window::Id::unique());
    app.automation_op(r#"{"op":"new"}"#);
    let (_,task)=app.control_request(serde_json::json!({"protocol":1,"op":"getpoint","request_id":"parent-ribbon"}));
    app.drive_headless_task(task).unwrap();
    assert!(app.control.get_point.is_some(),"Getpoint setup must reach its actual running owner");
    let task=app.update(Message::Command("LINE".into()));
    app.drive_headless_task(task).unwrap();
    println!("after ribbon LINE: pick={},command={:?}",app.control.get_point.is_some(),app.tabs[0].active_cmd.as_ref().map(|c|c.name()));
    assert!(!(app.control.get_point.is_some()&&app.tabs[0].active_cmd.is_some()),
        "A live client pick and a separate active drafting command split pointer and Escape/Enter owners");
}

#[test]
fn oc03_parent_probe_ordinary_mmb_navigation_cannot_answer_getpoint() {
    let mut app=OpenCADStudio::new_for_test();
    app.main_window=Some(iced::window::Id::unique());
    app.automation_op(r#"{"op":"new"}"#);
    let (_,task)=app.control_request(serde_json::json!({"protocol":1,"op":"getpoint","request_id":"parent-mmb"}));
    app.drive_headless_task(task).unwrap();
    assert!(app.control.get_point.is_some(),"Getpoint setup must reach its actual running owner");
    app.tabs[0].scene.selection.borrow_mut().input.last_move_pos=Some(iced::Point::new(100.,100.));
    app.tabs[0].last_cursor_world=glam::DVec3::new(99.,88.,0.);
    let _=app.update(Message::ViewportMiddlePress);
    assert!(app.tabs[0].scene.selection.borrow().input.middle_down,"Actual MMB route must be active");
    let _=app.update(Message::ViewportLeftPress);
    assert!(app.control.get_point.is_some(),"MMB navigation committed a stale client point");
}

#[test]
fn oc03_parent_probe_focused_field_keeps_existing_global_toggle() {
    let mut app=OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let before=app.snapper.snap_enabled;
    let _=app.update(Message::ShortcutFocusResolved{key:"F3".into(),focus:crate::app::PasteFocus::Field});
    assert_ne!(app.snapper.snap_enabled,before,"Focused field swallowed the existing global drafting toggle");
}

#[test]
fn oc03_parent_probe_captured_ctrl_enter_advances_once() {
    let input=iced::widget::text_input("","LINE")
        .id(iced::widget::Id::new(crate::ui::command_line::CMD_INPUT_ID))
        .on_input(Message::CommandInput).on_submit(Message::CommandLineSubmit);
    let mut ui=iced_test::simulator(crate::ui::text_util::CadInput::new(input));
    ui.point_at(iced::Point::new(10.,10.));
    ui.simulate(iced_test::simulator::click());
    let statuses=ui.simulate([
        iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(iced::keyboard::Modifiers::CTRL)),
        iced_test::simulator::press_key(iced::keyboard::key::Named::Enter,None)]);
    assert_eq!(statuses.last(),Some(&iced::event::Status::Captured));
    let mut app=OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.command_line.input="LINE".into();
    for message in ui.into_messages(){let _=app.update(message);}
    if crate::app::shortcuts::is_global_key("CTRL+ENTER") {
        let _=app.update(Message::ShortcutFocusResolved{key:"CTRL+ENTER".into(),focus:crate::app::PasteFocus::CommandLine});
    }
    assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c|c.name()),Some("LINE"),"Captured Enter finalized twice");
    assert!(app.tabs[0].active_cmd.as_ref().unwrap().resolved_anchor().is_none(),"Second dispatch accepted a default first point");
}

#[test]
fn oc03_parent_r1_prose_draft_undo_redo_and_cancel_boundaries() {
    let (mut app, handle) = app_with_cell_command("Original");
    let before = app.automation_op(r#"{"op":"entities"}"#)["total"].clone();
    let history = app.tabs[0].history.undo_stack.len();
    let _ = app.update(Message::CommandInput(" A  b".into()));
    let _ = app.update(Message::ShortcutPressed("SHIFT+ENTER".into()));
    let _ = app.update(Message::CommandAppendChar("c".into()));
    let _ = app.update(Message::CommandBackspace);
    assert_eq!(app.command_line.input, " A  b\n");
    let _ = app.update(Message::ShortcutFocusResolved { key: "CTRL+Z".into(), focus: crate::app::PasteFocus::CommandLine });
    assert_eq!(app.command_line.input, " A  b\nc");
    let _ = app.update(Message::Redo);
    assert_eq!(app.command_line.input, " A  b\n");
    let _ = app.update(Message::CommandSpace);
    let _ = app.update(Message::Undo);
    assert_eq!(app.command_line.input, " A  b\n");
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], before);
    assert_eq!(app.tabs[0].history.undo_stack.len(), history);
    assert_eq!(cell_text(&app, handle), "Original");
    assert!(app.is_free_text_active());
    // Escape with a draft typed cancels the cell edit at once, as it cancels
    // any running command: the draft goes, the cell keeps its text.
    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[0].active_cmd.is_none(), "Escape cancels the cell edit");
    assert!(app.command_line.input.is_empty());
    assert_eq!(cell_text(&app, handle), "Original");
    let table: Table = match app.tabs[0].scene.document.get_entity(handle) {
        Some(EntityType::Table(table)) => (**table).clone(),
        _ => panic!("table entity missing"),
    };
    app.set_active_command(0, Box::new(TableCellEditCommand::new(handle, &table, 0, 0)));
    let _ = app.update(Message::CommandInput("Replacement".into()));
    let _ = app.update(Message::Undo);
    assert_eq!(app.command_line.input, "");
    let _ = app.update(Message::Redo);
    let _ = app.update(Message::CommandLineSubmit);
    assert_eq!(cell_text(&app, handle), "Replacement");
    assert!(app.tabs[0].active_cmd.is_none());
}

#[test]
fn oc03_parent_r1_replacement_settles_both_client_request_kinds() {
    for op in ["getpoint", "user_select"] {
        for command in ["LINE", "CIRCLE", "L", "'ZOOM WINDOW"] {
            let mut app = OpenCADStudio::new_for_test();
            app.main_window = Some(iced::window::Id::unique());
            app.automation_op(r#"{"op":"new"}"#);
            let (_, task) = app.control_request(serde_json::json!({"protocol":1,"op":op,"request_id":"replace-client"}));
            app.drive_headless_task(task).unwrap();
            let task = app.update(Message::Command(command.into()));
            app.drive_headless_task(task).unwrap();
            assert!(app.control.get_point.is_none() && app.control.user_select.is_none(), "{op}/{command}");
            assert!(app.tabs[0].active_cmd.is_some(), "{op}/{command}");
            let (status, _) = app.control_request(serde_json::json!({"protocol":1,"op":"operation","request_id":"replace-client"}));
            assert_eq!(status["status"], "cancelled", "{status}");
            let (_, task) = app.control_request(serde_json::json!({"protocol":1,"op":op,"request_id":"reverse-client"}));
            app.drive_headless_task(task).unwrap();
            assert!(app.control.get_point.is_none() && app.control.user_select.is_none());
            assert!(app.tabs[0].active_cmd.is_some());
        }
    }
}

#[test]
fn oc03_parent_r1_client_survives_aid_and_nested_navigation() {
    for op in ["getpoint", "user_select"] {
        let mut app = OpenCADStudio::new_for_test();
        app.main_window = Some(iced::window::Id::unique());
        app.automation_op(r#"{"op":"new"}"#);
        let (_, task) = app.control_request(serde_json::json!({"protocol":1,"op":op,"request_id":"nav-client"}));
        app.drive_headless_task(task).unwrap();
        let _ = app.update(Message::Command("ORTHO".into()));
        let _ = app.update(Message::Command("'ZOOM E".into()));
        let _ = app.update(Message::Command("'PAN".into()));
        assert!(app.tabs[0].pan_mode);
        let _ = app.update(Message::CommandEscape);
        assert!(!app.tabs[0].pan_mode);
        assert!(app.control.get_point.is_some() || app.control.user_select.is_some());
        let _ = app.update(Message::CommandEscape);
        assert!(app.control.get_point.is_none() && app.control.user_select.is_none());
    }
}

#[test]
fn oc03_parent_r1_mmb_release_refreshes_pick_and_chord_does_not_select() {
    for op in ["getpoint", "user_select", "none"] {
        let mut app = OpenCADStudio::new_for_test();
        app.main_window = Some(iced::window::Id::unique());
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
        if op != "none" {
            let (_, task) = app.control_request(serde_json::json!({"protocol":1,"op":op,"request_id":"mmb-client"}));
            app.drive_headless_task(task).unwrap();
        } else {
            let _ = app.update(Message::Command("LINE".into()));
        }
        app.tabs[0].scene.selection.borrow_mut().input.last_move_pos = Some(iced::Point::new(100., 100.));
        app.tabs[0].last_cursor_world = glam::DVec3::new(99., 88., 0.);
        let selected = app.tabs[0].scene.selected_handles_in_order();
        let _ = app.update(Message::ViewportMiddlePress);
        let _ = app.update(Message::ViewportMove(iced::Point::new(130., 120.)));
        let _ = app.update(Message::ViewportLeftPress);
        let _ = app.update(Message::ViewportLeftRelease);
        assert!(!app.tabs[0].scene.selection.borrow().input.left_down);
        assert_eq!(app.tabs[0].scene.selected_handles_in_order(), selected);
        assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], 1);
        if op == "none" {
            assert!(app.tabs[0].active_cmd.as_ref().unwrap().resolved_anchor().is_none());
        }
        let _ = app.update(Message::ViewportMiddleRelease);
        assert!(!app.tabs[0].scene.selection.borrow().input.middle_down);
        if op == "getpoint" {
            assert_ne!(app.tabs[0].last_cursor_world, glam::DVec3::new(99., 88., 0.));
            let _ = app.update(Message::ViewportLeftPress);
            assert!(app.control.get_point.is_none());
        } else if op == "user_select" {
            assert!(app.control.user_select.is_some());
            let _ = app.update(Message::CommandFinalize);
            assert!(app.control.user_select.is_none());
        }
    }
}

#[test]
fn oc03_parent_r1_field_actions_follow_bindings_and_save_real_drawing() {
    use crate::app::PasteFocus;
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let path = std::env::temp_dir().join(format!("oc03-parent-r1-save-{}-{stamp}.dwg", std::process::id()));
    app.tabs[0].current_path = Some(path.clone());
    let _ = app.update(Message::Command("CIRCLE".into()));
    let task = app.update(Message::ShortcutFocusResolved { key: "CTRL+S".into(), focus: PasteFocus::Field });
    app.drive_headless_task(task).unwrap();
    assert!(path.is_file());
    assert_eq!(app.tabs[0].active_cmd.as_ref().unwrap().name(), "CIRCLE");
    let mut reopened = OpenCADStudio::new_for_test();
    assert_eq!(reopened.automation_op(&serde_json::json!({"op":"open","path":path}).to_string())["ok"], true);
    assert_eq!(reopened.automation_op(r#"{"op":"entities"}"#)["total"], 1);
    app.shortcut_bindings.insert("F3".into(), "LINE".into());
    let _ = app.update(Message::ShortcutFocusResolved { key: "F3".into(), focus: PasteFocus::Field });
    assert_eq!(app.tabs[0].active_cmd.as_ref().unwrap().name(), "CIRCLE");
    app.shortcut_bindings.insert("CTRL+K".into(), "ORTHO".into());
    let before = app.ortho_mode;
    let task = app.update(Message::ShortcutFocusResolved { key: "CTRL+K".into(), focus: PasteFocus::Field });
    app.drive_headless_task(task).unwrap();
    assert_ne!(app.ortho_mode, before);
    assert_eq!(app.shortcut_action("F1"), Some("HELP"));
    assert!(crate::app::shortcuts::field_global_action(app.shortcut_action("F1").unwrap()));
    assert!(crate::app::commands::is_transparent("HELP"));
    // The Help URL itself is intentionally not opened by an offline test.
    std::fs::remove_file(path).unwrap();
}

#[test]
fn oc03_parent_r1_captured_submit_ownership_covers_both_native_inputs() {
    for (id, inline) in [(crate::ui::command_line::CMD_INPUT_ID, false),
        (crate::app::view::overlay::TEXT_INLINE_ID, true)] {
        for modifiers in [iced::keyboard::Modifiers::empty(), iced::keyboard::Modifiers::CTRL] {
            let submit = if inline { Message::TextInlineOk } else { Message::CommandLineSubmit };
            let input = iced::widget::text_input("", if inline { "Text" } else { "LINE" })
                .id(iced::widget::Id::new(id)).on_input(Message::CommandInput).on_submit(submit);
            let mut ui = iced_test::simulator(crate::ui::text_util::CadInput::new(input));
            ui.point_at(iced::Point::new(10., 10.));
            ui.simulate(iced_test::simulator::click());
            let statuses = ui.simulate([
                iced::Event::Keyboard(iced::keyboard::Event::ModifiersChanged(modifiers)),
                iced_test::simulator::press_key(iced::keyboard::key::Named::Enter, None)]);
            assert_eq!(statuses.last(), Some(&iced::event::Status::Captured));
            let messages: Vec<_> = ui.into_messages().collect();
            assert_eq!(messages.len(), 1);
            let mut app = OpenCADStudio::new_for_test();
            app.automation_op(r#"{"op":"new"}"#);
            if inline {
                app.open_text_inline(glam::DVec3::ZERO, None, "Text", 1.0,
                    crate::app::text_inline::TextEntityField::Text, None);
                app.tabs[0].last_cmd = Some("LINE".into());
            } else {
                app.command_line.input = "LINE".into();
            }
            for message in messages { let _ = app.update(message); }
            let chord = if modifiers.control() { "CTRL+ENTER" } else { "ENTER" };
            if crate::app::shortcuts::is_global_key(chord) {
                let _ = app.update(Message::ShortcutFocusResolved { key: chord.into(),
                    focus: if inline { crate::app::PasteFocus::InlineText } else { crate::app::PasteFocus::CommandLine } });
            }
            if inline {
                assert!(app.text_inline.is_none());
                assert!(app.tabs[0].active_cmd.is_none(), "text submit repeated LINE");
                assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], 1);
            } else {
                assert!(app.tabs[0].active_cmd.as_ref().unwrap().resolved_anchor().is_none());
            }
        }
    }
    assert!(!crate::app::shortcuts::is_global_key("CTRL+SPACE"));
    assert!(!crate::app::shortcuts::is_global_key("CTRL+BACKSPACE"));
    assert!(crate::app::shortcuts::is_global_key("CTRL+Z"));
    assert!(crate::app::shortcuts::is_global_key("CTRL+S"));
    assert!(crate::app::shortcuts::is_global_key("F3"));
}

#[test]
fn oc03_parent_r1_hidden_panel_retains_context_and_canvas_lifecycle() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let _ = app.update(Message::CommandHistoryToggle);
    app.command_line.history_height = 220.;
    let _ = app.update(Message::CommandAppendChar("li".into()));
    let history: Vec<_> = app.command_line.history.iter().map(|e| e.text.clone()).collect();
    let _ = app.update(Message::ShortcutPressed("CTRL+9".into()));
    assert!(!app.command_line.visible);
    assert_eq!(app.command_line.input, "LI");
    assert_eq!(app.command_line.history.iter().map(|e| e.text.clone()).collect::<Vec<_>>(), history);
    assert!(app.command_line.history_open);
    assert_eq!(app.command_line.history_height, 220.);
    let _ = app.update(Message::CommandAppendChar("ne".into()));
    let _ = app.update(Message::CommandSpace);
    assert_eq!(app.tabs[0].active_cmd.as_ref().unwrap().name(), "LINE");
    for value in ["0,0", "10,0"] {
        let _ = app.update(Message::CommandAppendChar(value.into()));
        let _ = app.update(Message::CommandFinalize);
    }
    let _ = app.update(Message::CommandEscape);
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], 1);
    let _ = app.update(Message::CommandFinalize);
    assert_eq!(app.tabs[0].active_cmd.as_ref().unwrap().name(), "LINE");
    let _ = app.update(Message::CommandEscape);
    let _ = app.update(Message::CommandLineToggle);
    assert!(app.command_line.visible);
    app.main_window = Some(iced::window::Id::unique());
    let (_, task) = app.control_request(serde_json::json!({"protocol":1,"op":"getpoint","request_id":"hidden-client"}));
    app.drive_headless_task(task).unwrap();
    let _ = app.update(Message::CommandLineToggle);
    assert!(app.control.get_point.is_some());
    let _ = app.update(Message::CommandFinalize);
    assert!(app.control.get_point.is_some());
    let _ = app.update(Message::CommandEscape);
    assert!(app.control.get_point.is_none());
}

#[test]
fn oc03_parent_r1_legacy_shortcuts_get_panel_toggle_without_overwriting_custom_binding() {
    let mut cfg = crate::app::config::AppConfig::default();
    let key = crate::app::shortcuts::command_line_toggle_key();
    cfg.shortcuts.bindings.remove(&key);
    let mut app = OpenCADStudio::new_for_test();
    app.apply_config(cfg.clone());
    let _ = app.update(Message::ShortcutPressed(key.clone()));
    assert!(!app.command_line.visible);
    cfg.shortcuts.bindings.insert(key.clone(), "ORTHO".into());
    app.apply_config(cfg);
    assert_eq!(app.shortcut_action(&key), Some("ORTHO"));
}

#[test]
fn oc03_parent_r1_native_shift_enter_owns_modifier_before_subscription() {
    let (mut app, handle) = app_with_cell_command("Original");
    let _ = app.update(Message::CommandInput("A  b".into()));
    assert!(!app.shift_down, "No subscription modifier message is delivered yet");
    let input = iced::widget::text_input("", "A  b")
        .on_input(Message::CommandInput).on_submit(Message::CommandLineSubmit);
    let mut ui = iced_test::simulator(crate::ui::text_util::CadInput::new(input).command_submit(true));
    ui.point_at(iced::Point::new(10., 10.));
    ui.simulate(iced_test::simulator::click());
    let mut event = iced_test::simulator::press_key(iced::keyboard::key::Named::Enter, None);
    if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed { modifiers, .. }) = &mut event {
        *modifiers = iced::keyboard::Modifiers::SHIFT;
    }
    assert_eq!(ui.simulate([event]).last(), Some(&iced::event::Status::Captured));
    let messages: Vec<_> = ui.into_messages().collect();
    assert_eq!(messages.len(), 1);
    for message in messages { let _ = app.update(message); }
    assert!(app.is_free_text_active());
    assert_eq!(app.command_line.input, "A  b\n");
    assert_eq!(cell_text(&app, handle), "Original");
    // Modifier release can race the next ordinary Enter in the other direction.
    let _ = app.update(Message::SetModifiers { shift: true, ctrl: false });
    let _ = app.update(Message::CommandLineSubmitModified(false));
    assert!(app.tabs[0].active_cmd.is_none());
    assert_eq!(cell_text(&app, handle), "A  b\\P");
}
