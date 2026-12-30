#[test]
fn oc03_parent_closure_hidden_prose_preserves_whitespace_only() {
    let (mut app,handle)=app_with_cell_command("Original");
    let _=app.update(Message::CommandLineToggle);
    assert!(!app.command_line.visible,"Actual panel visibility owner must hide the panel");
    for _ in 0..3 {let _=app.update(Message::CommandSpace);}
    assert_eq!(app.command_line.input,"   ","Canvas Space must reach its free-text owner");
    let task=app.update(Message::CommandFinalize);
    app.drive_headless_task(task).unwrap();
    let actual=cell_text(&app,handle);
    println!("hidden canvas Enter: stored={actual:?}, expected three literal spaces");
    assert_eq!(actual,"   ","Whitespace-only free text must not be treated as bare/default Enter");
}

#[test]
fn oc03_parent_closure_palette_replacement_settles_client_owner() {
    fn prepare()->OpenCADStudio {
        let mut app=OpenCADStudio::new_for_test();
        app.main_window=Some(iced::window::Id::unique());
        app.automation_op(r#"{"op":"new"}"#);
        app.tabs[0].scene.define_block_raw("ParentOwner",Vector3::new(0.,0.,0.),
            vec![EntityType::Line(codec::entities::Line::from_points(Vector3::new(0.,0.,0.),Vector3::new(1.,0.,0.)))]);
        assert!(app.tabs[0].scene.document.block_records.get("ParentOwner").is_some());
        app.block_palette.options.insertion_point=true;
        app.block_palette.options.scale=false;
        app.block_palette.options.rotation=false;
        app.block_palette.options.repeat=false;
        app
    }
    let mut collisions=Vec::new();
    for operation in ["getpoint","user_select"] {
        let mut app=prepare();
        let (accepted,task)=app.control_request(serde_json::json!({"op":operation,"request_id":format!("parent-palette-{operation}")}));
        assert_eq!(accepted["status"],"accepted","Actual request must be accepted");
        app.drive_headless_task(task).unwrap();
        assert!(app.control.get_point.is_some()||app.control.user_select.is_some(),"Actual client owner must be running");
        app.start_block_placement("ParentOwner");
        let pending=app.control.get_point.is_some()||app.control.user_select.is_some();
        let command=app.tabs[0].active_cmd.as_ref().map(|c|c.name());
        println!("palette {operation}: pending={pending},command={command:?}");
        if pending&&command.is_some(){collisions.push(operation);}
    }
    let mut positive=prepare();
    positive.start_block_placement("ParentOwner");
    assert_eq!(positive.tabs[0].active_cmd.as_ref().map(|c|c.name()),Some("-INSERT"),"No-client palette behavior must stay enabled");
    assert!(collisions.is_empty(),"Palette left two input owners for {collisions:?}");
}

fn oc03_r2_palette_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.main_window = Some(iced::window::Id::unique());
    app.automation_op(r#"{"op":"new"}"#);
    app.tabs[0].scene.define_block_raw("R2Owner", Vector3::new(0., 0., 0.),
        vec![EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0., 0., 0.), Vector3::new(1., 0., 0.)))]);
    app.block_palette.options.insertion_point = true;
    app.block_palette.options.scale = false;
    app.block_palette.options.rotation = false;
    app.block_palette.options.repeat = false;
    app
}

#[test]
fn oc03_parent_r2_palette_click_drop_have_one_owner_and_keep_placement() {
    use crate::ui::window::block_palette::{BlockPaletteMsg, Item};
    for op in ["getpoint", "user_select", "none"] {
        for route in ["click", "drop"] {
            let mut app = oc03_r2_palette_app();
            let request_id = format!("r2-{op}-{route}");
            if op != "none" {
                let (accepted, task) = app.control_request(serde_json::json!({"op":op,"request_id":request_id}));
                assert_eq!(accepted["status"], "accepted");
                app.drive_headless_task(task).unwrap();
            }
            let item = Item::Current("R2Owner".into());
            let task = app.update(Message::BlockPalette(BlockPaletteMsg::Press(item.clone())));
            app.drive_headless_task(task).unwrap();
            app.tabs[0].last_cursor_world = glam::DVec3::new(3., 4., 0.);
            app.tabs[0].scene.selection.borrow_mut().input.last_move_pos = Some(iced::Point::new(100., 100.));
            // A drag originates in the palette; its release reaches the canvas.
            // A separate canvas press would instead be an intentional client pick.
            let message = if route == "click" {
                Message::BlockPalette(BlockPaletteMsg::Release(item))
            } else {
                Message::ViewportLeftRelease
            };
            let task = app.update(message);
            app.drive_headless_task(task).unwrap();
            assert!(app.control.get_point.is_none() && app.control.user_select.is_none(), "{op}/{route}");
            if op != "none" {
                let (result, _) = app.control_request(serde_json::json!({"op":"operation","request_id":request_id}));
                assert_eq!(result["status"], "cancelled", "{op}/{route}: {result}");
            }
            let mut expected_point = Vector3::new(3., 4., 0.);
            if route == "click" {
                assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c| c.name()), Some("-INSERT"));
                let task = app.update(Message::ViewportLeftPress);
                app.drive_headless_task(task).unwrap();
                expected_point = app.tabs[0].scene.document.entities().find_map(|e|
                    if let EntityType::Insert(i) = e { Some(i.insert_point) } else { None }
                ).expect("The canvas press places the block once");
                app.tabs[0].last_cursor_world = glam::DVec3::new(99., 88., 0.);
                let task = app.update(Message::ViewportLeftRelease);
                app.drive_headless_task(task).unwrap();
            }
            assert!(app.tabs[0].active_cmd.is_none(), "{op}/{route}");
            let summary = app.automation_op(r#"{"op":"entities"}"#);
            assert_eq!(summary["by_type"]["Block Reference"], 1, "{op}/{route}: {summary}");
            let inserts: Vec<_> = app.tabs[0].scene.document.entities()
                .filter_map(|e| if let EntityType::Insert(i) = e { Some(i) } else { None }).collect();
            assert_eq!(inserts.len(), 1);
            assert_eq!(inserts[0].insert_point, expected_point,
                "Release retains the click's accepted point; drop uses its explicit point");
        }
    }
}

#[test]
fn oc03_parent_r2_failed_palette_resolution_keeps_client_pending() {
    use crate::app::settings::PaletteBlockRef;
    use crate::ui::window::block_palette::Item;
    for op in ["getpoint", "user_select"] {
        let mut app = oc03_r2_palette_app();
        let (_, task) = app.control_request(serde_json::json!({"op":op,"request_id":"r2-invalid"}));
        app.drive_headless_task(task).unwrap();
        let task = app.palette_insert(Item::Ref(PaletteBlockRef {
            name: "MissingR2Block".into(), source: String::new(), time: 0, drawing: false,
        }), None);
        app.drive_headless_task(task).unwrap();
        assert!(app.control.get_point.is_some() || app.control.user_select.is_some());
        assert!(app.tabs[0].active_cmd.is_none());
        let (result, _) = app.control_request(serde_json::json!({"op":"operation","request_id":"r2-invalid"}));
        assert_eq!(result["status"], "running");
    }
}

#[test]
fn oc03_parent_r2_finalize_preserves_prose_and_true_empty_token_defaults() {
    for value in ["   ", "\n\n", " \n ", " A  b\n\nc ", "5*2"] {
        let (mut app, handle) = app_with_cell_command("Original");
        let _ = app.update(Message::CommandLineToggle);
        let _ = app.update(Message::CommandInput(value.into()));
        let task = app.update(Message::CommandFinalize);
        app.drive_headless_task(task).unwrap();
        assert_eq!(cell_text(&app, handle), value.replace('\n', "\\P"));
        assert!(app.tabs[0].active_cmd.is_none());
    }
    let (mut app, handle) = app_with_cell_command("Original");
    let _ = app.update(Message::CommandLineToggle);
    let task = app.update(Message::CommandFinalize);
    app.drive_headless_task(task).unwrap();
    assert_eq!(cell_text(&app, handle), "Original");
    assert!(app.tabs[0].active_cmd.is_none());
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let _ = app.update(Message::Command("CIRCLE".into()));
    let _ = app.update(Message::CommandInput("0,0".into()));
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[0].active_cmd.as_ref().unwrap().prompt().contains("radius"));
    app.command_line.input = "   ".into();
    let task = app.update(Message::CommandFinalize);
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[0].active_cmd.is_none());
    assert_eq!(app.automation_op(r#"{"op":"entities"}"#)["by_type"]["Circle"], 1);
    app.command_line.input = "   ".into();
    let task = app.update(Message::CommandFinalize);
    app.drive_headless_task(task).unwrap();
    assert_eq!(app.tabs[0].active_cmd.as_ref().map(|c| c.name()), Some("CIRCLE"));
    assert!(app.tabs[0].active_cmd.as_ref().unwrap().resolved_anchor().is_none());
}
