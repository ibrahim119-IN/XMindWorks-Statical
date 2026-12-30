#[test]
fn oc03_parent_inline_focus_rebound_drawing_key_keeps_editor_owner() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
    app.open_text_inline(glam::DVec3::ZERO, None, "Original", 1.0,
        crate::app::text_inline::TextEntityField::Text, None);
    app.shortcut_bindings.insert("F6".into(), "LINE".into());
    let _ = app.update(Message::ShortcutFocusResolved {
        key: "F6".into(), focus: crate::app::PasteFocus::InlineText,
    });
    assert!(app.text_inline.is_some(), "drawing binding displaced the inline editor");
    assert!(app.tabs[0].active_cmd.is_none(), "focused inline editor leaked F6 into LINE");
}

#[test]
fn oc03_parent_client_palette_handover_drops_previous_owner_draft() {
    let mut leaked = Vec::new();
    for op in ["getpoint", "user_select"] {
        let mut app = oc03_r2_palette_app();
        let id = format!("parent-draft-{op}");
        let (accepted, task) = app.control_request(serde_json::json!({"op":op,"request_id":id}));
        assert_eq!(accepted["status"], "accepted");
        app.drive_headless_task(task).unwrap();
        let _ = app.update(Message::CommandInput("10,20".into()));
        assert_eq!(app.command_line.input, "10,20", "unsubmitted source-owner draft setup");
        app.start_block_placement("R2Owner");
        assert!(app.control.get_point.is_none() && app.control.user_select.is_none());
        assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c|c.name()), Some("-INSERT"));
        if !app.command_line.input.is_empty() { leaked.push((op,app.command_line.input.clone())); }
    }
    assert!(leaked.is_empty(), "old client-owner drafts survive palette handover: {leaked:?}");
}

#[test]
fn oc03_parent_r3_inline_live_actions_keep_editor_and_global_meanings() {
    use crate::app::PasteFocus;
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
    app.open_text_inline(glam::DVec3::ZERO, None, "Original", 1.,
        crate::app::text_inline::TextEntityField::Text, None);
    let _ = app.update(Message::TextInlineInput("Changed".into()));
    let history = app.tabs[0].history.undo_stack.len();
    for action in ["LINE", "CIRCLE", "DELETESELECTED"] {
        app.shortcut_bindings.insert("F6".into(), action.into());
        let task = app.update(Message::ShortcutFocusResolved { key:"F6".into(), focus:PasteFocus::InlineText });
        app.drive_headless_task(task).unwrap();
        assert!(app.tabs[0].active_cmd.is_none(), "{action}");
        assert_eq!(app.text_inline.as_ref().unwrap().value, "Changed");
    }
    let task = app.update(Message::ShortcutFocusResolved { key:"CTRL+Z".into(), focus:PasteFocus::InlineText });
    app.drive_headless_task(task).unwrap();
    assert_eq!(app.text_inline.as_ref().unwrap().value, "Original");
    let task = app.update(Message::ShortcutFocusResolved { key:"CTRL+Y".into(), focus:PasteFocus::InlineText });
    app.drive_headless_task(task).unwrap();
    assert_eq!(app.text_inline.as_ref().unwrap().value, "Changed");
    let snap = app.snapper.snap_enabled;
    let task = app.update(Message::ShortcutFocusResolved { key:"F3".into(), focus:PasteFocus::InlineText });
    app.drive_headless_task(task).unwrap();
    assert_ne!(app.snapper.snap_enabled, snap);
    app.shortcut_bindings.insert("F6".into(), "ORTHO".into());
    let ortho = app.ortho_mode;
    let task = app.update(Message::ShortcutFocusResolved { key:"F6".into(), focus:PasteFocus::InlineText });
    app.drive_headless_task(task).unwrap();
    assert_ne!(app.ortho_mode, ortho, "An approved rebound action is still allowed");
    assert_eq!(app.text_inline.as_ref().unwrap().value, "Changed");
    assert!(app.tabs[0].active_cmd.is_none());
    assert_eq!(app.tabs[0].history.undo_stack.len(), history);
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], 1);
    let task = app.update(Message::ShortcutFocusResolved { key:"ESCAPE".into(), focus:PasteFocus::InlineText });
    app.drive_headless_task(task).unwrap();
    assert!(app.text_inline.is_none());
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["total"], 1);
    // The same live drawing binding still works when the editor is absent.
    app.shortcut_bindings.insert("F6".into(), "LINE".into());
    let task = app.update(Message::ShortcutFocusResolved { key:"F6".into(), focus:PasteFocus::None });
    app.drive_headless_task(task).unwrap();
    assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c|c.name()), Some("LINE"));
}

#[test]
fn oc03_parent_r3_client_draft_click_drop_and_enter_have_new_owner() {
    use crate::ui::window::block_palette::{BlockPaletteMsg, Item};
    for op in ["getpoint", "user_select"] {
        for route in ["click", "drop"] {
            let mut app = oc03_r2_palette_app();
            let id = format!("r3-{op}-{route}");
            let (_, task) = app.control_request(serde_json::json!({"op":op,"request_id":id}));
            app.drive_headless_task(task).unwrap();
            let _ = app.update(Message::CommandInput("10,20".into()));
            app.command_line.autocomplete_cursor = Some(2);
            let item = Item::Current("R2Owner".into());
            let task = app.update(Message::BlockPalette(BlockPaletteMsg::Press(item.clone())));
            app.drive_headless_task(task).unwrap();
            app.tabs[0].last_cursor_world = glam::DVec3::new(3., 4., 0.);
            let task = app.update(if route == "click" {
                Message::BlockPalette(BlockPaletteMsg::Release(item))
            } else { Message::ViewportLeftRelease });
            app.drive_headless_task(task).unwrap();
            assert!(app.command_line.input.is_empty(), "{op}/{route}");
            assert!(app.command_line.autocomplete_cursor.is_none());
            assert!(app.control.get_point.is_none() && app.control.user_select.is_none());
            let (result, _) = app.control_request(serde_json::json!({"op":"operation","request_id":id}));
            assert_eq!(result["status"], "cancelled");
            let before = app.tabs[0].scene.document.entities().filter(|e| matches!(e,EntityType::Insert(_))).count();
            assert_eq!(before, usize::from(route == "drop"));
            let task = app.update(Message::CommandFinalize);
            app.drive_headless_task(task).unwrap();
            let inserts: Vec<_> = app.tabs[0].scene.document.entities().filter_map(|e|
                if let EntityType::Insert(i) = e {Some(i)} else {None}).collect();
            assert_eq!(inserts.len(), before, "Enter cannot consume the old draft");
            assert!(inserts.iter().all(|i| i.insert_point != Vector3::new(10.,20.,0.)));
            if route == "drop" { assert_eq!(inserts[0].insert_point, Vector3::new(3.,4.,0.)); }
        }
    }
}

#[test]
fn oc03_parent_r3_non_displacing_contexts_keep_the_client_draft() {
    use crate::app::settings::PaletteBlockRef;
    use crate::ui::window::block_palette::{BlockPaletteMsg, Item};
    for op in ["getpoint", "user_select"] {
        for route in ["click", "drop"] {
            let mut app = oc03_r2_palette_app();
            let (_,task) = app.control_request(serde_json::json!({"op":op,"request_id":"r3-preserve"}));
            app.drive_headless_task(task).unwrap();
            let _ = app.update(Message::CommandInput("10,20".into()));
            for command in ["ORTHO", "'ZOOM E", "'PAN"] {
                let task = app.update(Message::Command(command.into()));
                app.drive_headless_task(task).unwrap();
                assert_eq!(app.command_line.input, "10,20");
                assert!(app.control.get_point.is_some() || app.control.user_select.is_some());
            }
            let task = app.update(Message::CommandEscape);
            app.drive_headless_task(task).unwrap();
            assert_eq!(app.command_line.input, "10,20");
            let missing = Item::Ref(PaletteBlockRef {name:"MissingR3".into(),source:String::new(),time:0,drawing:false});
            let task = app.update(Message::BlockPalette(BlockPaletteMsg::Press(missing.clone())));
            app.drive_headless_task(task).unwrap();
            let task = app.update(if route == "click" {
                Message::BlockPalette(BlockPaletteMsg::Release(missing))
            } else { Message::ViewportLeftRelease });
            app.drive_headless_task(task).unwrap();
            assert_eq!(app.command_line.input, "10,20");
            assert!(app.control.get_point.is_some() || app.control.user_select.is_some());
            // The bare ORTHO the loop started is still at its mode prompt (PA1-006);
            // the palette must not have started any other command.
            assert!(app.tabs[0].active_cmd.as_ref().map_or(true, |c| c.name() == "ORTHO"));
            let (result,_) = app.control_request(serde_json::json!({"op":"operation","request_id":"r3-preserve"}));
            assert_eq!(result["status"], "running");
        }
    }
    let mut app = oc03_r2_palette_app();
    let _ = app.update(Message::CommandInput("10,20".into()));
    app.start_block_placement("R2Owner");
    assert_eq!(app.command_line.input, "10,20", "A client-only handover is not a global draft clear");
    assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c|c.name()), Some("-INSERT"));
}
