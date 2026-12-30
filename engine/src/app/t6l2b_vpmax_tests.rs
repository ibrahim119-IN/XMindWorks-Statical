//! T6-L2b: the maximize viewport controls (the status bar's pill, the Left and
//! Right arrows through a maximized layout) and the profile settings VPROTATEASSOC
//! and LAYOUTCREATEVIEWPORT, which round-trip through SETVAR and the user settings.
use super::t6l2_layout_tests::{app_with_units, history};
use super::{ArrowKey, Message, OpenCADStudio};
use crate::app::settings::UserSettings;
use crate::command::StepInput;
use crate::ui::statusbar::statusbar_config::{StatusBarConfig, StatusPill};
use codec::objects::ObjectType;
use codec::{EntityType, Handle};

fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

fn paper_layout(app: &mut OpenCADStudio, name: &str) {
    run(app, "LAYOUT", &["N", name]);
    run(app, "LAYOUT", &["S", name]);
}

/// The handle of the viewport with id `id` in the layout `name`.
fn viewport_handle(app: &OpenCADStudio, name: &str, id: i16) -> Handle {
    let scene = &app.tabs[app.active_tab].scene;
    let block = scene
        .document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == name => Some(layout.block_record),
            _ => None,
        })
        .expect("the layout exists");
    scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == block && vp.id == id => {
                Some(vp.common.handle)
            }
            _ => None,
        })
        .unwrap_or_else(|| panic!("viewport {id} is in {name}"))
}

/// A paper layout with its default viewport (id 2) and two arranged ones (3, 4).
fn layout_with_three_viewports(name: &str) -> OpenCADStudio {
    let mut app = app_with_units(4);
    paper_layout(&mut app, name);
    run(&mut app, "VPORTS 2V", &["0,0", "200,100"]);
    app
}

fn maximized(app: &OpenCADStudio) -> Option<Handle> {
    app.tabs[app.active_tab].scene.maximized_viewport
}

fn press(app: &mut OpenCADStudio, direction: ArrowKey) {
    let task = app.update(Message::ArrowKeyPressed {
        direction,
        shortcut: String::new(),
        extend_selection: false,
    });
    app.drive_headless_task(task).unwrap();
}

#[test]
fn the_status_bar_maximize_pill_is_shown_by_default() {
    assert!(StatusBarConfig::default().is_visible(StatusPill::MaxViewport));
}

#[test]
fn the_maximize_control_toggles_vpmax_and_vpmin() {
    let mut app = layout_with_three_viewports("T6LMX");
    let three = viewport_handle(&app, "T6LMX", 3);
    let task = app.update(Message::EnterViewport(three));
    app.drive_headless_task(task).unwrap();
    let task = app.update(Message::ViewportMaximize);
    app.drive_headless_task(task).unwrap();
    assert_eq!(maximized(&app), Some(three));
    let task = app.update(Message::ViewportRestore);
    app.drive_headless_task(task).unwrap();
    assert_eq!(maximized(&app), None);
}

#[test]
fn right_and_left_arrows_cycle_the_maximized_viewport_by_id_and_wrap() {
    let mut app = layout_with_three_viewports("T6LCY");
    let two = viewport_handle(&app, "T6LCY", 2);
    let three = viewport_handle(&app, "T6LCY", 3);
    let four = viewport_handle(&app, "T6LCY", 4);
    let task = app.update(Message::EnterViewport(three));
    app.drive_headless_task(task).unwrap();
    let task = app.update(Message::ViewportMaximize);
    app.drive_headless_task(task).unwrap();
    assert_eq!(maximized(&app), Some(three));

    press(&mut app, ArrowKey::Right);
    assert_eq!(maximized(&app), Some(four));
    press(&mut app, ArrowKey::Right);
    assert_eq!(
        maximized(&app),
        Some(two),
        "the cycle wraps to the first id"
    );
    press(&mut app, ArrowKey::Left);
    assert_eq!(maximized(&app), Some(four));
}

#[test]
fn the_arrows_only_cycle_while_a_viewport_is_maximized() {
    let mut app = layout_with_three_viewports("T6LCN");
    let three = viewport_handle(&app, "T6LCN", 3);
    let task = app.update(Message::EnterViewport(three));
    app.drive_headless_task(task).unwrap();
    assert_eq!(maximized(&app), None);
    press(&mut app, ArrowKey::Right);
    assert_eq!(
        maximized(&app),
        None,
        "no viewport is maximized, so nothing cycles"
    );
}

#[test]
fn layoutcreateviewport_and_vprotateassoc_are_set_by_setvar_and_kept_in_the_profile() {
    let mut app = app_with_units(4);
    let task = app.run_command_line("SETVAR LAYOUTCREATEVIEWPORT 0");
    app.drive_headless_task(task).unwrap();
    let task = app.run_command_line("SETVAR VPROTATEASSOC 0");
    app.drive_headless_task(task).unwrap();
    assert!(!app.layout_create_viewport);
    assert!(!app.vp_rotate_assoc);

    let task = app.run_command_line("SETVAR LAYOUTCREATEVIEWPORT");
    app.drive_headless_task(task).unwrap();
    assert!(
        history(&app).contains("LAYOUTCREATEVIEWPORT = 0"),
        "{}",
        history(&app)
    );

    // The profile carries the two values, as JSON, to the next session.
    let settings = app.current_settings();
    assert!(!settings.layout_create_viewport);
    assert!(!settings.vp_rotate_assoc);
    let json = serde_json::to_string(&settings).expect("the settings serialize");
    let restored: UserSettings = serde_json::from_str(&json).expect("the settings read back");
    let mut next_session = app_with_units(4);
    assert!(
        next_session.layout_create_viewport,
        "AutoCAD's default is 1"
    );
    next_session.apply_settings(&restored);
    assert!(!next_session.layout_create_viewport);
    assert!(!next_session.vp_rotate_assoc);
}

#[test]
fn a_profile_without_the_two_values_keeps_autocads_defaults() {
    let restored: UserSettings = serde_json::from_str("{}").expect("an empty profile reads");
    assert!(restored.layout_create_viewport);
    assert!(restored.vp_rotate_assoc);
}

#[test]
fn changing_the_profile_values_does_not_mark_the_drawing_changed() {
    let mut app = app_with_units(4);
    let i = app.active_tab;
    app.tabs[i].dirty = false;
    let task = app.run_command_line("SETVAR VPROTATEASSOC 0");
    app.drive_headless_task(task).unwrap();
    assert!(
        !app.tabs[i].dirty,
        "a profile value is not part of the drawing"
    );
}
