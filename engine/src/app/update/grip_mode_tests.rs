//! Grip command modes on a hot grip (AutoCAD): Space and Enter cycle STRETCH,
//! MOVE, ROTATE, SCALE and MIRROR; the mode prompts, typed keywords, Copy,
//! Undo, Base point, Reference and Esc. Every case goes through the app's own
//! messages: grip press and release, mouse moves and clicks, Space and Enter,
//! and the command line. The drawing is checked after each step.

use crate::app::{Message, OpenCADStudio};
use crate::ui::popup::context_menu::GripMenuCmd;
use codec::entities::Line;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use iced::Point;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    // The UCS icon sits on the origin and takes a press there before the grip
    // does. These drawings put their grips on the origin, so the icon is hidden.
    app.show_ucs_icon = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

fn line(app: &mut OpenCADStudio, start: (f64, f64), end: (f64, f64)) -> Handle {
    app.tabs[0]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(start.0, start.1, 0.0),
            Vector3::new(end.0, end.1, 0.0),
        )))
}

/// Start and end of a line, in the drawing's own coordinates.
fn ends(app: &OpenCADStudio, handle: Handle) -> ((f64, f64), (f64, f64)) {
    match app.tabs[0].scene.document.get_entity(handle) {
        Some(EntityType::Line(l)) => ((l.start.x, l.start.y), (l.end.x, l.end.y)),
        other => panic!("expected a line, found {other:?}"),
    }
}

fn line_count(app: &OpenCADStudio) -> usize {
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter(|e| matches!(e, EntityType::Line(_)))
        .count()
}

/// Positions reached by pointer clicks come through f32 screen coordinates, so a
/// click lands within about 1e-5 drawing units of the world point it names.
fn assert_near(actual: (f64, f64), expected: (f64, f64), what: &str) {
    assert!(
        (actual.0 - expected.0).abs() < 1e-3 && (actual.1 - expected.1).abs() < 1e-3,
        "{what}: {actual:?} != {expected:?}"
    );
}

/// The active command's name (`None` while no command runs).
fn mode(app: &OpenCADStudio) -> Option<&'static str> {
    app.tabs[0].active_cmd.as_ref().map(|c| c.name())
}

/// The prompt the command line shows for the current step.
fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[0]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
        .unwrap_or_else(|| app.command_line.history_plain_text())
}

fn screen_of(app: &OpenCADStudio, world: DVec3) -> Point {
    let p = app.tabs[0]
        .scene
        .camera
        .borrow()
        .project(
            world,
            iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)),
        )
        .expect("the point projects into the viewport");
    Point::new(p.x, p.y)
}

fn move_to(app: &mut OpenCADStudio, world: DVec3) {
    let p = screen_of(app, world);
    let _ = app.update(Message::ViewportMove(p));
}

/// A click at `world`: the pointer moves there, then presses and releases.
fn click(app: &mut OpenCADStudio, world: DVec3) {
    move_to(app, world);
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

/// Selects the objects and clicks the grip at `world`, which leaves it hot in STRETCH.
fn hot_grip(app: &mut OpenCADStudio, handles: &[Handle], world: DVec3) {
    for (n, handle) in handles.iter().enumerate() {
        app.tabs[0].scene.select_entity(*handle, n == 0);
    }
    app.refresh_selected_grips();
    click(app, world);
    assert!(
        app.tabs[0].active_grip.is_some(),
        "the grip engages at {world:?}"
    );
}

fn type_and_submit(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

#[test]
fn space_and_enter_cycle_the_hot_grip_through_the_modes_and_back_to_stretch() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    assert!(
        app.command_line
            .history_plain_text()
            .contains("** STRETCH **"),
        "a hot grip announces STRETCH"
    );
    let steps = [
        (Message::CommandSpace, Some("MOVE"), "** MOVE **"),
        (Message::CommandFinalize, Some("ROTATE"), "** ROTATE **"),
        (Message::CommandSpace, Some("SCALE"), "** SCALE **"),
        (Message::CommandFinalize, Some("MIRROR"), "** MIRROR **"),
        (Message::CommandSpace, None, "** STRETCH **"),
    ];
    for (message, expected, header) in steps {
        let _ = app.update(message);
        assert_eq!(mode(&app), expected, "mode after the key");
        if expected.is_some() {
            assert!(
                app.tabs[0].grip_anchor.is_some(),
                "the grip stays hot in {header}"
            );
            assert!(
                prompt(&app).starts_with(header),
                "prompt {header}: {}",
                prompt(&app)
            );
        } else {
            assert!(
                app.tabs[0].active_grip.is_some(),
                "STRETCH re-engages the grip"
            );
            assert!(app.command_line.history_plain_text().contains(header));
        }
        assert_eq!(
            ends(&app, handle),
            ((0.0, 0.0), (10.0, 0.0)),
            "cycling changes no geometry"
        );
    }
}

#[test]
fn space_while_stretching_cancels_the_drag_and_starts_the_mode_from_the_same_grip() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    move_to(&mut app, DVec3::new(3.0, 4.0, 0.0));
    assert_near(
        ends(&app, handle).0,
        (3.0, 4.0),
        "the stretch preview follows the cursor",
    );
    let _ = app.update(Message::CommandFinalize);
    assert_eq!(mode(&app), Some("MOVE"));
    assert_near(
        ends(&app, handle).0,
        (0.0, 0.0),
        "the stretch preview is dropped",
    );
    let base = app.last_point.expect("the mode records its base point");
    assert_near((base.x, base.y), (0.0, 0.0), "base point");
}

#[test]
fn move_mode_moves_the_object_by_the_click_from_the_grip_as_one_undo_step() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    assert_eq!(mode(&app), Some("MOVE"));
    click(&mut app, DVec3::new(3.0, 4.0, 0.0));
    assert_near(
        ends(&app, handle).0,
        (3.0, 4.0),
        "start moved by the grip-to-click vector",
    );
    assert_near(
        ends(&app, handle).1,
        (13.0, 4.0),
        "end moved by the same vector",
    );
    assert!(mode(&app).is_none(), "a completed move ends the mode");
    assert!(app.tabs[0].grip_anchor.is_none(), "the grip goes cold");
    app.undo_steps(1);
    assert_near(
        ends(&app, handle).0,
        (0.0, 0.0),
        "one undo restores the start",
    );
    assert_near(
        ends(&app, handle).1,
        (10.0, 0.0),
        "one undo restores the end",
    );
}

#[test]
fn rotate_mode_turns_the_object_about_the_grip_by_the_clicked_angle() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    let _ = app.update(Message::CommandFinalize);
    assert_eq!(mode(&app), Some("ROTATE"));
    assert!(
        prompt(&app).contains("Specify rotation angle or [Base point/Copy/Undo/Reference/eXit]:")
    );
    click(&mut app, DVec3::new(0.0, 5.0, 0.0));
    assert_near(ends(&app, handle).0, (0.0, 0.0), "the grip is the centre");
    assert_near(
        ends(&app, handle).1,
        (0.0, 10.0),
        "a click straight up turns by 90 degrees",
    );
    app.undo_steps(1);
    assert_near(
        ends(&app, handle).1,
        (10.0, 0.0),
        "one undo restores the turn",
    );
}

#[test]
fn rotate_mode_turns_the_whole_selection_about_the_hot_grip() {
    let mut app = fresh_app();
    let a = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let b = line(&mut app, (20.0, 0.0), (30.0, 0.0));
    let c = line(&mut app, (40.0, 0.0), (50.0, 0.0));
    hot_grip(&mut app, &[a, b, c], DVec3::ZERO);
    type_and_submit(&mut app, "RO");
    click(&mut app, DVec3::new(0.0, 5.0, 0.0));
    // A quarter turn about (0,0) takes (x,0) to (0,x).
    for (handle, start, end) in [(a, 0.0, 10.0), (b, 20.0, 30.0), (c, 40.0, 50.0)] {
        assert_near(ends(&app, handle).0, (0.0, start), "selected start rotates");
        assert_near(ends(&app, handle).1, (0.0, end), "selected end rotates");
    }
}

#[test]
fn line_midpoint_has_no_hover_menu_but_end_and_polyline_vertex_have_their_actions() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let mut polyline = codec::LwPolyline::new();
    polyline.vertices = [(20.0, 0.0), (30.0, 0.0), (30.0, 10.0)]
        .into_iter()
        .map(|(x, y)| codec::entities::LwVertex::new(codec::types::Vector2::new(x, y)))
        .collect();
    let path = app.tabs[0].scene.add_entity(EntityType::LwPolyline(polyline));
    for (owner, world, labels) in [
        (handle, DVec3::new(5.0, 0.0, 0.0), Vec::new()),
        (handle, DVec3::ZERO, vec!["Stretch", "Lengthen"]),
        (path, DVec3::new(20.0, 0.0, 0.0), vec!["Stretch", "Add Vertex", "Remove Vertex"]),
    ] {
        app.tabs[0].scene.select_entity(owner, true);
        app.refresh_selected_grips();
        move_to(&mut app, world);
        // The hover owner opens the menu after HOVER_OPEN_MS = 1000.
        app.grip_hover.as_mut().expect("hovered grip").started -= std::time::Duration::from_millis(1000);
        move_to(&mut app, world);
        assert_eq!(app.grip_popup.is_some(), !labels.is_empty());
        if let Some(popup) = &app.grip_popup {
            assert_eq!(popup.items.iter().map(|item| item.label).collect::<Vec<_>>(), labels);
        }
        app.grip_popup = None;
        app.grip_hover = None;
    }
}

#[test]
fn shift_multi_copy_in_each_grip_mode_is_one_undo_group() {
    for keyword in ["ST", "MO", "RO", "SC", "MI"] {
        let mut app = fresh_app();
        let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
        let before = app.tabs[0].history.undo_stack.len();
        hot_grip(&mut app, &[handle], DVec3::ZERO);
        type_and_submit(&mut app, keyword);
        let _ = app.update(Message::SetModifiers { shift: true, ctrl: false });
        click(&mut app, DVec3::new(0.0, 3.0, 0.0));
        click(&mut app, DVec3::new(0.0, 6.0, 0.0));
        let _ = app.update(Message::SetModifiers { shift: false, ctrl: false });
        assert_eq!(line_count(&app), 3, "two copies in {keyword}");
        assert_near(ends(&app, handle).1, (10.0, 0.0), "source stays");
        let _ = app.update(Message::CommandFinalize);
        assert!(app.tabs[0].active_cmd.is_none() && app.tabs[0].active_grip.is_none());
        assert_eq!(app.tabs[0].history.undo_stack.len(), before + 1, "one session in {keyword}");
        assert!(matches!(app.tabs[0].history.undo_stack.last(),
            Some(crate::app::document::HistorySnapshot::Group(entries)) if entries.len() == 2));
        let _ = app.update(Message::Undo);
        assert_eq!(line_count(&app), 1, "undo removes both copies in {keyword}");
    }
}

#[test]
fn ctrl_z_with_a_hot_grip_undoes_the_previous_command() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    app.tabs[0].scene.select_entity(handle, true);
    for token in ["MOVE", "0,0", "2,0"] {
        type_and_submit(&mut app, token);
    }
    hot_grip(&mut app, &[handle], DVec3::new(2.0, 0.0, 0.0));
    let _ = app.update(Message::Undo);
    assert_eq!(ends(&app, handle), ((0.0, 0.0), (10.0, 0.0)));
    assert!(!app.command_line.history_plain_text().contains("Start of Group encountered"));
}

#[test]
fn plain_grip_stretch_keeps_one_ordinary_history_entry() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let before = app.tabs[0].history.undo_stack.len();
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    click(&mut app, DVec3::new(0.0, 3.0, 0.0));
    assert_eq!(app.tabs[0].history.undo_stack.len(), before + 1);
    assert!(matches!(app.tabs[0].history.undo_stack.last(),
        Some(crate::app::document::HistorySnapshot::Delta(_))));
    let _ = app.update(Message::Undo);
    assert_eq!(ends(&app, handle), ((0.0, 0.0), (10.0, 0.0)));
}

#[test]
fn delete_and_backspace_during_grip_stretch_do_not_erase() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    for message in [Message::DeleteSelected, Message::CapturedDeleteResolved { focused: true }, Message::CommandBackspace] {
        let _ = app.update(message);
        assert_eq!(line_count(&app), 1);
        assert!(app.tabs[0].active_grip.is_some());
    }
    let _ = app.update(Message::CommandEscape);
    app.tabs[0].scene.select_entity(handle, true);
    let _ = app.update(Message::DeleteSelected);
    assert_eq!(line_count(&app), 0, "Delete erases after the edit ends");
}

#[test]
fn scale_mode_scales_about_the_grip_by_the_distance_to_the_click() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    let _ = app.update(Message::CommandFinalize);
    let _ = app.update(Message::CommandSpace);
    assert_eq!(mode(&app), Some("SCALE"));
    click(&mut app, DVec3::new(0.0, 2.0, 0.0));
    assert_near(ends(&app, handle).0, (0.0, 0.0), "the grip is the centre");
    assert_near(
        ends(&app, handle).1,
        (20.0, 0.0),
        "the factor is the distance: 2",
    );
}

#[test]
fn mirror_mode_flips_the_object_about_the_line_from_the_grip_to_the_second_point() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    for _ in 0..4 {
        let _ = app.update(Message::CommandSpace);
    }
    // Space x4 from STRETCH: MOVE, ROTATE, SCALE, MIRROR, so the fourth lands on MIRROR.
    assert_eq!(mode(&app), Some("MIRROR"));
    assert!(prompt(&app).contains("Specify second point or [Base point/Copy/Undo/eXit]:"));
    click(&mut app, DVec3::new(0.0, 5.0, 0.0));
    assert_near(
        ends(&app, handle).0,
        (0.0, 0.0),
        "the start is on the mirror line",
    );
    assert_near(
        ends(&app, handle).1,
        (-10.0, 0.0),
        "the end is mirrored across the grip's line",
    );
    assert_eq!(
        line_count(&app),
        1,
        "without Copy the original is flipped, not duplicated"
    );
}

#[test]
fn copy_in_move_mode_adds_one_copy_per_click_and_undo_takes_back_the_last() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    type_and_submit(&mut app, "C");
    assert!(
        prompt(&app).starts_with("** MOVE (multiple) **"),
        "Copy shows (multiple)"
    );
    click(&mut app, DVec3::new(0.0, 3.0, 0.0));
    assert_eq!(line_count(&app), 2, "the first copy");
    assert_eq!(mode(&app), Some("MOVE"), "Copy stays in the mode");
    assert!(app.tabs[0].grip_anchor.is_some(), "the grip stays hot");
    click(&mut app, DVec3::new(0.0, 6.0, 0.0));
    assert_eq!(line_count(&app), 3, "the second copy");
    assert_near(ends(&app, handle).0, (0.0, 0.0), "the original never moves");
    type_and_submit(&mut app, "U");
    assert_eq!(line_count(&app), 2, "Undo removes the last copy");
    app.undo_steps(1);
    assert_eq!(
        line_count(&app),
        1,
        "one undo step per copy: the first copy is still there"
    );
}

#[test]
fn base_point_option_takes_the_next_click_as_the_base() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    type_and_submit(&mut app, "B");
    assert!(
        prompt(&app).contains("Specify base point:"),
        "{}",
        prompt(&app)
    );
    click(&mut app, DVec3::new(5.0, 5.0, 0.0));
    assert!(
        prompt(&app).starts_with("** MOVE **"),
        "back at the move prompt"
    );
    click(&mut app, DVec3::new(7.0, 5.0, 0.0));
    assert_near(
        ends(&app, handle).0,
        (2.0, 0.0),
        "moved by the vector from the new base",
    );
    assert_near(
        ends(&app, handle).1,
        (12.0, 0.0),
        "the end moved by the same vector",
    );
}

#[test]
fn escape_ends_the_mode_and_the_grip_goes_cold() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    assert_eq!(mode(&app), Some("MOVE"));
    let _ = app.update(Message::CommandEscape);
    assert_eq!(mode(&app), None);
    assert!(app.tabs[0].grip_anchor.is_none());
    assert!(app.tabs[0].hot_grips.is_empty(), "no grip stays hot");
    assert_near(ends(&app, handle).0, (0.0, 0.0), "Esc changes nothing");
}

#[test]
fn typed_mode_names_jump_straight_to_their_mode() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    type_and_submit(&mut app, "ro");
    assert_eq!(mode(&app), Some("ROTATE"));
    type_and_submit(&mut app, "st");
    assert_eq!(mode(&app), None, "ST is STRETCH");
    assert!(app.tabs[0].active_grip.is_some());
    type_and_submit(&mut app, "SC");
    assert_eq!(mode(&app), Some("SCALE"));
    type_and_submit(&mut app, "mi");
    assert_eq!(mode(&app), Some("MIRROR"));
    type_and_submit(&mut app, "MO");
    assert_eq!(mode(&app), Some("MOVE"));
    assert_near(
        ends(&app, handle).0,
        (0.0, 0.0),
        "jumping between modes changes nothing",
    );
}

#[test]
fn a_stretch_takes_its_own_copy_undo_and_exit_keywords() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    type_and_submit(&mut app, "c");
    assert!(app.tabs[0].grip_copy, "Copy turns on in the stretch");
    assert!(app
        .command_line
        .history_plain_text()
        .contains("** STRETCH (multiple) **"));
    type_and_submit(&mut app, "x");
    assert!(app.tabs[0].active_grip.is_none(), "eXit ends the stretch");
    assert_eq!(line_count(&app), 1);
}

#[test]
fn several_hot_grips_move_together_and_one_undo_restores_them() {
    let mut app = fresh_app();
    let a = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    let b = line(&mut app, (0.0, 0.0), (0.0, 10.0));
    hot_grip(&mut app, &[a, b], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    click(&mut app, DVec3::new(1.0, 1.0, 0.0));
    assert_near(ends(&app, a).0, (1.0, 1.0), "the first object moves");
    assert_near(
        ends(&app, b).0,
        (1.0, 1.0),
        "the second object moves with it",
    );
    app.undo_steps(1);
    assert_near(ends(&app, a).0, (0.0, 0.0), "one undo restores the first");
    assert_near(ends(&app, b).0, (0.0, 0.0), "one undo restores the second");
}

#[test]
fn rotate_reference_turns_by_the_new_angle_less_the_reference_angle() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.update(Message::CommandSpace);
    let _ = app.update(Message::CommandFinalize);
    type_and_submit(&mut app, "R");
    assert_eq!(mode(&app), Some("ROTATE"));
    assert!(
        !prompt(&app).contains("[Base point"),
        "the reference prompts take over"
    );
    // Reference angle from (5,0) to (5,5): 90 degrees. New angle to (-5,0): 180.
    click(&mut app, DVec3::new(5.0, 0.0, 0.0));
    click(&mut app, DVec3::new(5.0, 5.0, 0.0));
    click(&mut app, DVec3::new(-5.0, 0.0, 0.0));
    assert_near(
        ends(&app, handle).1,
        (0.0, 10.0),
        "turned by 180 - 90 = 90 degrees",
    );
    assert!(mode(&app).is_none());
}

#[test]
fn the_grip_menu_switches_the_mode_in_place_and_keeps_the_grip_hot() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let _ = app.on_grip_context_pick(GripMenuCmd::Rotate);
    assert_eq!(mode(&app), Some("ROTATE"));
    assert!(app.tabs[0].grip_anchor.is_some(), "the grip stays hot");
    let _ = app.on_grip_context_pick(GripMenuCmd::Stretch);
    assert_eq!(mode(&app), None);
    assert!(
        app.tabs[0].active_grip.is_some(),
        "Stretch re-engages the grip"
    );
}

#[test]
fn a_special_grip_keeps_enter_as_its_commit() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    app.tabs[0].scene.select_entity(handle, true);
    app.refresh_selected_grips();
    app.tabs[0].active_grip = Some(crate::scene::pick::grip::GripEdit::lengthen(
        handle,
        0,
        DVec3::ZERO,
    ));
    let _ = app.update(Message::CommandFinalize);
    assert_eq!(mode(&app), None, "a lengthen grip does not start a mode");
    assert!(app.tabs[0].grip_anchor.is_none());
    assert!(
        app.tabs[0].active_grip.is_some(),
        "an unmoved special grip stays hot on Enter, as before"
    );
    assert_eq!(ends(&app, handle), ((0.0, 0.0), (10.0, 0.0)));
}

/// A key delivered the way the window delivers it: the shortcut route, with the
/// command line focused.
fn physical_key(app: &mut OpenCADStudio, key: &str) {
    let _ = app.update(Message::NativeShortcutPressed(key.to_string()));
    let _ = app.update(Message::ShortcutFocusResolved {
        key: key.to_string(),
        focus: crate::app::PasteFocus::CommandLine,
    });
}

/// Whether a stretch or a grip command mode holds the hot grip.
fn grip_held(app: &OpenCADStudio) -> bool {
    app.tabs[0].active_grip.is_some() || app.tabs[0].grip_anchor.is_some()
}

#[test]
fn space_and_enter_run_the_full_loop_twice_through_the_real_key_routes() {
    let mut app = fresh_app();
    let handle = line(&mut app, (0.0, 0.0), (10.0, 0.0));
    hot_grip(&mut app, &[handle], DVec3::ZERO);
    let steps: [(&str, Option<&str>, &str); 10] = [
        ("SPACE", Some("MOVE"), "** MOVE **"),
        ("ENTER", Some("ROTATE"), "** ROTATE **"),
        ("SPACE", Some("SCALE"), "** SCALE **"),
        ("ENTER", Some("MIRROR"), "** MIRROR **"),
        ("SPACE", None, "** STRETCH **"),
        ("ENTER", Some("MOVE"), "** MOVE **"),
        ("SPACE", Some("ROTATE"), "** ROTATE **"),
        ("ENTER", Some("SCALE"), "** SCALE **"),
        ("SPACE", Some("MIRROR"), "** MIRROR **"),
        ("ENTER", None, "** STRETCH **"),
    ];
    let pointer = [
        DVec3::new(30.0, 30.0, 0.0),
        DVec3::new(-5.0, 9.0, 0.0),
        DVec3::new(0.0, 0.0, 0.0),
    ];
    for (n, (key, expected, header)) in steps.into_iter().enumerate() {
        move_to(&mut app, pointer[n % pointer.len()]);
        physical_key(&mut app, key);
        assert_eq!(mode(&app), expected, "press {} ({key})", n + 1);
        assert!(
            grip_held(&app),
            "press {} ({key}) keeps the grip hot",
            n + 1
        );
        assert!(
            app.tabs[0].hot_grips.contains(&(handle, 0)),
            "press {} ({key}) keeps the start grip hot",
            n + 1
        );
        if expected.is_none() {
            assert!(
                app.command_line.history_plain_text().contains(header),
                "press {} ({key}) wraps to {header}",
                n + 1
            );
        } else {
            assert!(
                prompt(&app).starts_with(header),
                "{header}: {}",
                prompt(&app)
            );
        }
    }
    assert_eq!(
        ends(&app, handle),
        ((0.0, 0.0), (10.0, 0.0)),
        "cycling changes no geometry"
    );
}

/// Two lines whose start grips are made hot by Shift-click; nothing is engaged.
/// Returns the handles of the lines.
fn two_lines_hot_by_shift_click(app: &mut OpenCADStudio) -> (Handle, Handle) {
    let a = line(app, (0.0, 0.0), (10.0, 0.0));
    let b = line(app, (20.0, 5.0), (30.0, 5.0));
    app.tabs[0].scene.select_entity(a, true);
    app.tabs[0].scene.select_entity(b, false);
    app.refresh_selected_grips();
    app.shift_down = true;
    click(app, DVec3::ZERO);
    click(app, DVec3::new(20.0, 5.0, 0.0));
    app.shift_down = false;
    assert_eq!(app.tabs[0].hot_grips.len(), 2, "both start grips are hot");
    assert!(
        app.tabs[0].active_grip.is_none(),
        "Shift-click engages no stretch"
    );
    (a, b)
}

#[test]
fn space_on_shift_clicked_grips_starts_move_from_the_grip_picked_last() {
    let mut app = fresh_app();
    let (a, b) = two_lines_hot_by_shift_click(&mut app);
    assert!(
        app.command_line
            .history_plain_text()
            .contains("** STRETCH **"),
        "hot grips announce STRETCH"
    );
    physical_key(&mut app, "SPACE");
    assert_eq!(mode(&app), Some("MOVE"));
    // The base point is the start grip of B, the grip Shift-clicked last.
    click(&mut app, DVec3::new(23.0, 9.0, 0.0));
    assert_near(
        ends(&app, a).0,
        (3.0, 4.0),
        "A moves by the vector from B's grip",
    );
    assert_near(ends(&app, a).1, (13.0, 4.0), "A's end moves with it");
    assert_near(ends(&app, b).0, (23.0, 9.0), "B moves by the same vector");
    assert_near(ends(&app, b).1, (33.0, 9.0), "B's end moves with it");
    app.undo_steps(1);
    assert_near(ends(&app, a).0, (0.0, 0.0), "one undo restores A");
    assert_near(ends(&app, b).0, (20.0, 5.0), "one undo restores B");
}

#[test]
fn the_loop_runs_from_shift_clicked_grips_and_keeps_them_hot_until_escape() {
    let mut app = fresh_app();
    let (a, b) = two_lines_hot_by_shift_click(&mut app);
    let steps: [(&str, Option<&str>); 6] = [
        ("ENTER", Some("MOVE")),
        ("SPACE", Some("ROTATE")),
        ("ENTER", Some("SCALE")),
        ("SPACE", Some("MIRROR")),
        ("ENTER", None),
        ("SPACE", Some("MOVE")),
    ];
    for (n, (key, expected)) in steps.into_iter().enumerate() {
        physical_key(&mut app, key);
        assert_eq!(mode(&app), expected, "press {} ({key})", n + 1);
        assert_eq!(
            app.tabs[0].hot_grips.len(),
            2,
            "press {} ({key}) keeps both grips hot",
            n + 1
        );
    }
    let _ = app.update(Message::CommandEscape);
    assert!(mode(&app).is_none());
    assert!(
        app.tabs[0].hot_grips.is_empty(),
        "Esc ends the mode and the grips go cold"
    );
    assert_near(ends(&app, a).0, (0.0, 0.0), "the loop changed no geometry");
    assert_near(ends(&app, b).0, (20.0, 5.0), "the loop changed no geometry");
}

#[test]
fn exit_on_shift_clicked_grips_clears_them() {
    let mut app = fresh_app();
    let _ = two_lines_hot_by_shift_click(&mut app);
    type_and_submit(&mut app, "x");
    assert!(
        app.tabs[0].hot_grips.is_empty(),
        "eXit clears the hot grips"
    );
    assert!(app.tabs[0].active_grip.is_none());
    assert!(mode(&app).is_none());
}

/// An annotative TEXT at (10, 10) with a 1:1 and a 1:2 representation.
fn annotative_text(app: &mut OpenCADStudio) -> Handle {
    use crate::scene::annotative;
    use codec::entities::Text;
    let i = app.active_tab;
    let scene = &mut app.tabs[i].scene;
    let mut text = Text::new();
    text.value = "A".into();
    text.height = 10.0;
    text.insertion_point = Vector3::new(10.0, 10.0, 0.0);
    let handle = scene.add_entity(EntityType::Text(text));
    for name in ["1:1", "1:2"] {
        let scale = scene.scale_handle_ensuring(name).expect("scale");
        assert!(annotative::create_annotation_context(
            &mut scene.document,
            handle,
            scale
        ));
    }
    handle
}

/// The entity and the objects of its annotation contexts (every per-scale
/// leaf), compared exactly by the annotative grip tests.
fn annotated_state(
    app: &OpenCADStudio,
    handle: Handle,
) -> (EntityType, Vec<codec::objects::ObjectType>) {
    use crate::scene::annotative;
    let doc = &app.tabs[app.active_tab].scene.document;
    let entity = doc.get_entity(handle).cloned().expect("entity");
    let leaves = annotative::annotation_context_leaves(doc, handle)
        .into_iter()
        .filter_map(|leaf| doc.objects.get(&leaf).cloned())
        .collect();
    (entity, leaves)
}

#[test]
fn grip_stretch_of_an_annotative_text_undoes_every_scale_representation() {
    let mut app = fresh_app();
    let handle = annotative_text(&mut app);
    let before = annotated_state(&app, handle);
    hot_grip(&mut app, &[handle], DVec3::new(10.0, 10.0, 0.0));
    let _ = app.place_active_grip_at_typed_point(DVec3::new(15.0, 10.0, 0.0));
    let after = annotated_state(&app, handle);
    assert!(
        after.1 != before.1,
        "the stretch moved the displayed scale's placement"
    );
    app.undo_steps(1);
    assert!(
        annotated_state(&app, handle) == before,
        "one undo restores the text and every scale placement"
    );
}

#[test]
fn grip_copy_of_an_annotative_text_gives_the_copy_its_own_scale_placements() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let source = annotative_text(&mut app);
    let source_before = annotated_state(&app, source);
    hot_grip(&mut app, &[source], DVec3::new(10.0, 10.0, 0.0));
    type_and_submit(&mut app, "c");
    assert!(app.tabs[i].grip_copy, "Copy is on in the stretch");
    let _ = app.place_active_grip_at_typed_point(DVec3::new(15.0, 10.0, 0.0));
    let copy = app.tabs[i]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Text(_)))
        .map(|entity| entity.common().handle)
        .find(|handle| *handle != source)
        .expect("the grip Copy adds a text");
    assert_eq!(
        annotated_state(&app, source),
        source_before,
        "the source is restored where it was"
    );
    let xdict = |handle: Handle| {
        app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .and_then(|entity| entity.common().xdictionary_handle)
    };
    assert!(xdict(copy).is_some(), "the copy has its own annotation contexts");
    assert_ne!(xdict(copy), xdict(source), "the copy does not share the source's contexts");
    // Moving the copy must leave the source's per-scale placements alone. The
    // Copy grip stays armed and the source is still selected, so both are cleared.
    let _ = app.cancel_active_grip_edit();
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(&[copy]);
    let task = app.dispatch_command("MOVE");
    app.drive_headless_task(task).unwrap();
    for token in ["0,0", "5,0"] {
        let task = app.feed_active_cmd(token);
        app.drive_headless_task(task).unwrap();
    }
    assert_eq!(
        annotated_state(&app, source),
        source_before,
        "moving the copy leaves the source's scale placements unchanged"
    );
}
