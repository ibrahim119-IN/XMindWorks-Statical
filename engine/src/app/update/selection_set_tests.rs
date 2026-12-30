//! Selection set policy (F5 Agent K): locked-layer edits report what they
//! skip, the previous selection set only holds live objects of the current
//! space, interaction state never refers to erased objects, hover and an open
//! window never change the committed selection, and frozen or other-space
//! objects stay out of every selection path.
//!
//! Every test drives the app through its real entry points (`update`, the
//! command feed, viewport press/move/release), not through re-implemented
//! selection logic.

use std::time::Instant;
use crate::app::test_outcome::{refused, succeeds};

use codec::entities::Line;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

use crate::app::{GripHover, Message, OpenCADStudio};
use crate::command::StepInput;

const VIEW: (f32, f32) = (800.0, 600.0);

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VIEW;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn add_layer(app: &mut OpenCADStudio, name: &str, locked: bool, frozen: bool) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = doc.allocate_handle();
    layer.flags.locked = locked;
    layer.flags.frozen = frozen;
    let _ = doc.layers.add(layer);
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

fn screen(app: &OpenCADStudio, world: (f64, f64)) -> Point {
    let i = app.active_tab;
    let bounds = Rectangle::with_size(Size::new(VIEW.0, VIEW.1));
    let at = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(DVec3::new(world.0, world.1, 0.0), bounds)
        .expect("point is on screen");
    Point::new(at.x, at.y)
}

fn selected(app: &OpenCADStudio) -> Vec<Handle> {
    let i = app.active_tab;
    let mut handles: Vec<Handle> = app.tabs[i].scene.selected.iter().copied().collect();
    handles.sort_by_key(|h| h.value());
    handles
}

fn sorted(mut handles: Vec<Handle>) -> Vec<Handle> {
    handles.sort_by_key(|h| h.value());
    handles
}

fn live(app: &OpenCADStudio, handle: Handle) -> bool {
    let i = app.active_tab;
    app.tabs[i].scene.document.get_entity(handle).is_some()
}

fn start_y(app: &OpenCADStudio, handle: Handle) -> f64 {
    let i = app.active_tab;
    match app.tabs[i].scene.document.get_entity(handle) {
        Some(EntityType::Line(line)) => line.start.y,
        other => panic!("expected a line, got {other:?}"),
    }
}

fn messages(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// Press at `from`, then immediately drag to `to` with the button still down.
fn press_and_drag(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) {
    // PICKDRAG 1: press-drag is the rectangle window, not the lasso.
    app.pick_drag_rect = true;
    let from = screen(app, from);
    let to = screen(app, to);
    let _ = app.update(Message::ViewportMove(from));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportMove(to));
}

fn previewed(app: &OpenCADStudio) -> Vec<Handle> {
    sorted(app.tabs[app.active_tab].scene.selection_preview_handles().into_iter().collect())
}

#[test]
fn an_immediate_five_pixel_move_starts_a_lasso() {
    let mut app = fresh_app();
    app.pick_drag_rect = false;
    // Off the view centre (the world origin); 305 - 300 = 5 > 3 px.
    let _ = app.update(Message::ViewportMove(Point::new(300.0, 200.0)));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportMove(Point::new(305.0, 200.0)));
    let selection = app.tabs[app.active_tab].scene.selection.borrow();
    assert!(selection.input.left_dragging);
    assert!(selection.gesture.poly_active);
}

#[test]
fn a_two_pixel_move_and_release_stays_a_click() {
    let mut app = fresh_app();
    app.pick_drag_rect = false;
    // (302 - 300)^2 = 4 < 3^2 = 9, so the release remains a click.
    let _ = app.update(Message::ViewportMove(Point::new(300.0, 200.0)));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportMove(Point::new(302.0, 200.0)));
    assert!(!app.tabs[app.active_tab].scene.selection.borrow().input.left_dragging);
    let _ = app.update(Message::ViewportLeftRelease);
    let selection = app.tabs[app.active_tab].scene.selection.borrow();
    assert!(!selection.gesture.poly_active);
    assert!(selection.gesture.box_anchor.is_some(), "empty-space click opens a window");
}

/// In [15,35] × [15,35], 15 < 20 < 30 < 35 puts the first line inside.
/// 10 < 15 < 35 < 40 and 15 < 25 < 35 make the second line cross the box.
/// The third line is outside because its y=40 > 35.
fn preview_lines(app: &mut OpenCADStudio) -> [Handle; 3] {
    [
        add_line(app, "0", (20.0, 20.0), (30.0, 20.0)),
        add_line(app, "0", (10.0, 25.0), (40.0, 25.0)),
        add_line(app, "0", (20.0, 40.0), (30.0, 40.0)),
    ]
}

fn start_preview_gesture(app: &mut OpenCADStudio, kind: &str, crossing: bool) {
    app.pick_drag_rect = kind != "lasso";
    let (left, right) = if crossing { (35.0, 15.0) } else { (15.0, 35.0) };
    let from = screen(app, (left, 35.0));
    let _ = app.update(Message::ViewportMove(from));
    let _ = app.update(Message::ViewportLeftPress);
    if kind == "click-click" {
        let _ = app.update(Message::ViewportLeftRelease);
    }
    let path = if kind == "lasso" {
        vec![(right, 35.0), (right, 15.0), (left, 15.0)]
    } else {
        vec![(right, 15.0)]
    };
    for point in path {
        let point = screen(app, point);
        let _ = app.update(Message::ViewportMove(point));
    }
}

fn release_preview_gesture(app: &mut OpenCADStudio, kind: &str) {
    if kind == "click-click" {
        let _ = app.update(Message::ViewportLeftPress);
    }
    let _ = app.update(Message::ViewportLeftRelease);
}

#[test]
fn window_crossing_and_lasso_preview_equal_the_released_selection() {
    for kind in ["rectangle", "click-click", "lasso"] {
        for crossing in [false, true] {
            let mut app = fresh_app();
            app.model_space.selection_preview = 1;
            let [inside, cut, _outside] = preview_lines(&mut app);
            start_preview_gesture(&mut app, kind, crossing);
            assert!(previewed(&app).is_empty(), "moves wait for the frame tick");
            let _ = app.update(Message::HoverDwellTick);
            let expected = if crossing { sorted(vec![inside, cut]) } else { vec![inside] };
            assert_eq!(previewed(&app), expected, "{kind} crossing={crossing}");
            assert!(selected(&app).is_empty());
            release_preview_gesture(&mut app, kind);
            assert_eq!(selected(&app), expected, "{kind} crossing={crossing}");
            assert!(previewed(&app).is_empty());
        }
    }
}

#[test]
fn a_slip_on_the_closing_click_still_closes_the_window() {
    for pick_drag_rect in [false, true] {
        let mut app = fresh_app();
        let [inside, _cut, _outside] = preview_lines(&mut app);
        start_preview_gesture(&mut app, "click-click", false);
        app.pick_drag_rect = pick_drag_rect;
        // The closing press slips 5 px (> 3 px) before the button comes up.
        let corner = screen(&app, (35.0, 15.0));
        let _ = app.update(Message::ViewportLeftPress);
        let _ = app.update(Message::ViewportMove(Point::new(corner.x + 5.0, corner.y)));
        assert!(!app.tabs[app.active_tab].scene.selection.borrow().input.left_dragging);
        let _ = app.update(Message::ViewportLeftRelease);
        assert_eq!(selected(&app), vec![inside], "PICKDRAG {pick_drag_rect}");
        let selection = app.tabs[app.active_tab].scene.selection.borrow();
        assert!(selection.gesture.box_anchor.is_none() && !selection.gesture.poly_active);
    }
}

#[test]
fn a_command_selection_rule_shapes_the_preview() {
    // XCLIP keeps only block references, so a window over lines previews
    // nothing, as its release selects nothing.
    let mut app = fresh_app();
    app.model_space.selection_preview = 2;
    let _ = preview_lines(&mut app);
    succeeds(&mut app, |app| app.run_command_line("XCLIP"));
    assert!(app.tabs[app.active_tab].active_cmd.as_ref()
        .is_some_and(|command| command.is_selection_gathering()));
    start_preview_gesture(&mut app, "rectangle", true);
    let _ = app.update(Message::HoverDwellTick);
    assert!(previewed(&app).is_empty());
    release_preview_gesture(&mut app, "rectangle");
    assert!(selected(&app).is_empty());
}

#[test]
fn a_hover_clear_does_not_hide_a_standing_preview() {
    let mut app = fresh_app();
    app.model_space.selection_preview = 1;
    let [inside, _cut, _outside] = preview_lines(&mut app);
    start_preview_gesture(&mut app, "rectangle", false);
    let _ = app.update(Message::HoverDwellTick);
    assert_eq!(previewed(&app), vec![inside]);
    app.tabs[app.active_tab].scene.set_hover_highlight(None);
    assert!(previewed(&app).is_empty());
    let _ = app.update(Message::HoverDwellTick);
    assert_eq!(previewed(&app), vec![inside], "the still box shows its preview again");
}

#[test]
fn shift_preview_shows_removals_and_escape_clears_the_preview() {
    for kind in ["rectangle", "lasso"] {
        for escape in [false, true] {
            let mut app = fresh_app();
            app.model_space.selection_preview = 1;
            let [inside, cut, outside] = preview_lines(&mut app);
            app.tabs[app.active_tab].scene.select_entities(&[inside, outside]);
            let _ = app.update(Message::SetModifiers { shift: true, ctrl: false });
            start_preview_gesture(&mut app, kind, true);
            let _ = app.update(Message::HoverDwellTick);
            assert_eq!(previewed(&app), vec![inside], "the unselected crossing line is not removed");
            assert!(!previewed(&app).contains(&cut));
            if escape {
                let _ = app.update(Message::CommandEscape);
                assert!(previewed(&app).is_empty());
                assert_eq!(selected(&app), sorted(vec![inside, outside]));
            } else {
                release_preview_gesture(&mut app, kind);
                assert_eq!(selected(&app), vec![outside]);
                assert!(previewed(&app).is_empty());
            }
        }
    }
}

#[test]
fn selection_preview_bits_govern_idle_and_command_windows() {
    for command in [false, true] {
        for bits in [0, 1, 2, 3] {
            let mut app = fresh_app();
            app.model_space.selection_preview = bits;
            let [inside, _cut, _outside] = preview_lines(&mut app);
            if command {
                succeeds(&mut app, |app| app.run_command_line("ERASE"));
                assert!(app.tabs[app.active_tab].active_cmd.as_ref()
                    .is_some_and(|command| command.is_selection_gathering()));
            }
            start_preview_gesture(&mut app, "rectangle", false);
            let _ = app.update(Message::HoverDwellTick);
            let enabled = (bits & if command { 2 } else { 1 }) != 0;
            let expected = if enabled { vec![inside] } else { vec![] };
            assert_eq!(previewed(&app), expected);
            let point = app.tabs[app.active_tab].scene.selection.borrow().input.last_move_pos
                .expect("gesture cursor");
            let _ = app.update(Message::ViewportMove(point));
            let _ = app.update(Message::HoverDwellTick);
            assert_eq!(previewed(&app), expected, "stationary command preview remains visible");
            let _ = app.update(Message::CommandEscape);
            assert!(previewed(&app).is_empty());
            let _ = app.update(Message::HoverDwellTick);
            assert!(previewed(&app).is_empty(), "a cancelled command cannot re-arm idle preview");
        }
    }
}

/// Start a command that gathers objects, then take the previous selection set.
fn take_previous_at_select_prompt(app: &mut OpenCADStudio) {
    app.tabs[app.active_tab].scene.deselect_all();
    succeeds(app, |a| a.run_command_line("ERASE"));
    succeeds(app, |a| a.feed_command(StepInput::Text("P".to_string())));
}

/// Records `handles` as the previous selection set, the way a finished command
/// does (LINE with its objects selected, then Escape).
fn record_previous_set(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(handles);
    succeeds(app, |a| a.run_command_line("LINE"));
    succeeds(app, |a| a.feed_command(StepInput::Escape));
    app.tabs[i].scene.deselect_all();
}

#[test]
fn move_skips_locked_layer_objects_and_says_so() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let free = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[free, locked]);

    succeeds(&mut app, |a| a.run_command_line("MOVE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("D".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(0.0, 5.0, 0.0))));

    assert_eq!(start_y(&app, free), 25.0, "the unlocked object moves");
    assert_eq!(start_y(&app, locked), 40.0, "the locked object stays put");
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

#[test]
fn group_of_only_locked_objects_reports_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[locked]);
    let groups_before = app.tabs[i].scene.groups().count();
    let undo_before = app.tabs[i].history.undo_stack.len();

    succeeds(&mut app, |a| a.run_command_line("GROUP"));
    refused(&mut app, "No editable objects selected.", |a| a.feed_command(StepInput::Enter));

    assert_eq!(
        app.tabs[i].scene.groups().count(),
        groups_before,
        "no group created"
    );
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "history unchanged"
    );
    let text = messages(&app);
    assert!(text.contains("1 was on a locked layer."), "{text}");
    assert!(text.contains("No editable objects selected."), "{text}");
}

#[test]
fn previous_set_after_erase_undo_redo_holds_only_live_objects() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let b = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    let _keep = add_line(&mut app, "0", (20.0, 30.0), (30.0, 30.0));
    record_previous_set(&mut app, &[a, b]);

    app.tabs[i].scene.select_entities(&[a, b]);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert!(!live(&app, a) && !live(&app, b), "ERASE removed both");

    // The erase deleted objects, which clears the previous set (AutoCAD's
    // rule). UNDO brings the objects back but does not restore that set.
    app.undo_steps(1);
    assert!(live(&app, a) && live(&app, b), "UNDO restored both");
    take_previous_at_select_prompt(&mut app);
    assert!(
        selected(&app).is_empty(),
        "P after the erase selected {:?}",
        selected(&app)
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));

    // A set recorded afterwards holds live objects; REDO erases them again,
    // and P then selects nothing erased.
    record_previous_set(&mut app, &[a, b]);
    app.redo_steps(1);
    assert!(!live(&app, a) && !live(&app, b), "REDO erased both again");
    take_previous_at_select_prompt(&mut app);
    assert!(
        selected(&app).iter().all(|h| live(&app, *h)),
        "P selected an erased object: {:?}",
        selected(&app)
    );
    assert!(
        selected(&app).is_empty(),
        "nothing live remains in the previous set"
    );
}

#[test]
fn erasing_the_hovered_object_clears_hover_and_pick_cycle_state() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let b = add_line(&mut app, "0", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.set_hover_highlight(Some(a));
    app.cycle_candidates = Some((Point::new(1.0, 1.0), vec![a, b]));
    app.grip_hover = Some(GripHover {
        handle: a,
        grip_id: 0,
        screen: Point::new(1.0, 1.0),
        started: Instant::now(),
    });
    app.tabs[i].scene.select_entities(&[a]);

    succeeds(&mut app, |a| a.run_command_line("ERASE"));

    assert!(!live(&app, a));
    assert_eq!(app.tabs[i].scene.hover_highlight, None, "hover cleared");
    assert!(
        app.cycle_candidates
            .as_ref()
            .is_none_or(|(_, handles)| !handles.contains(&a)),
        "pick cycle still refers to the erased object"
    );
    assert!(
        app.grip_hover
            .as_ref()
            .is_none_or(|hover| hover.handle != a),
        "grip hover still refers to the erased object"
    );
}

#[test]
fn hover_and_an_open_window_leave_selection_and_previous_set_unchanged() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.model_space.selection_preview = 3;
    let a = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let b = add_line(&mut app, "0", (20.0, 40.0), (30.0, 40.0));
    record_previous_set(&mut app, &[a]);
    app.tabs[i].scene.select_entities(&[a]);
    let previous = app.tabs[i].scene.prev_selection.clone();

    let _ = app.on_viewport_move(screen(&app, (25.0, 40.0)));
    assert_eq!(selected(&app), vec![a], "hover over another object");
    assert_eq!(
        app.tabs[i].scene.prev_selection, previous,
        "hover changed the previous set"
    );

    press_and_drag(&mut app, (15.0, 35.0), (35.0, 45.0));
    assert!(live(&app, b));
    assert_eq!(
        selected(&app),
        vec![a],
        "an open window changed the selection"
    );
    assert_eq!(
        app.tabs[i].scene.prev_selection, previous,
        "an open window changed the previous set"
    );
    let _ = app.on_viewport_left_release();
}

#[test]
fn escape_during_a_window_drag_keeps_the_selection_exactly() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let kept = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let _inside = add_line(&mut app, "0", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[kept]);

    press_and_drag(&mut app, (15.0, 35.0), (35.0, 45.0));
    assert_eq!(
        selected(&app),
        vec![kept],
        "the drag changed the selection before release"
    );
    let _ = app.update(Message::CommandEscape);
    assert_eq!(
        selected(&app),
        vec![kept],
        "Esc during the drag changed the selection"
    );

    let _ = app.on_viewport_left_release();
    assert_eq!(
        selected(&app),
        vec![kept],
        "releasing a cancelled drag changed the selection"
    );
}

#[test]
fn frozen_and_other_space_objects_are_never_caught_by_window_all_or_previous() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "FROZEN", false, true);
    let visible = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let frozen = add_line(&mut app, "FROZEN", (20.0, 25.0), (30.0, 25.0));
    let other_space = add_line(&mut app, "0", (20.0, 30.0), (30.0, 30.0));
    // An object owned by another space's block record is not part of this one.
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(other_space) {
        entity.common_mut().owner_handle = Handle::new(0xFFFF);
    }

    press_and_drag(&mut app, (15.0, 15.0), (35.0, 35.0));
    let _ = app.on_viewport_left_release();
    assert_eq!(
        selected(&app),
        vec![visible],
        "window caught a frozen or other-space object"
    );

    app.tabs[i].scene.deselect_all();
    succeeds(&mut app, |a| a.run_command_line("SELECTALL"));
    assert_eq!(
        selected(&app),
        vec![visible],
        "ALL caught a frozen or other-space object"
    );

    record_previous_set(&mut app, &[visible, frozen, other_space]);
    take_previous_at_select_prompt(&mut app);
    assert_eq!(
        selected(&app),
        vec![visible],
        "P brought back a frozen or other-space object"
    );
}

#[test]
fn frozen_and_other_space_objects_are_not_caught_by_a_crossing_window() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "FROZEN", false, true);
    let visible = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let _frozen = add_line(&mut app, "FROZEN", (20.0, 25.0), (30.0, 25.0));
    let other_space = add_line(&mut app, "0", (20.0, 30.0), (30.0, 30.0));
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(other_space) {
        entity.common_mut().owner_handle = Handle::new(0xFFFF);
    }

    // Dragged right to left: a crossing window, which takes anything it touches.
    press_and_drag(&mut app, (35.0, 35.0), (15.0, 15.0));
    let _ = app.on_viewport_left_release();
    assert_eq!(
        selected(&app),
        vec![visible],
        "crossing window caught a frozen or other-space object"
    );
}

fn add_linear_dim(app: &mut OpenCADStudio, layer: &str, y: f64) -> Handle {
    let i = app.active_tab;
    let mut dim = codec::entities::DimensionLinear::new(
        Vector3::new(0.0, y, 0.0),
        Vector3::new(10.0, y, 0.0),
    );
    dim.definition_point = Vector3::new(0.0, y + 5.0, 0.0);
    dim.base.text_middle_point = Vector3::new(5.0, y + 5.0, 0.0);
    let handle =
        app.tabs[i]
            .scene
            .add_entity(EntityType::Dimension(codec::entities::Dimension::Linear(
                dim,
            )));
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(handle) {
        entity.common_mut().layer = layer.to_string();
    }
    handle
}

#[test]
fn dimspace_drops_locked_layer_dimensions_from_the_others_and_says_so() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let base = add_linear_dim(&mut app, "0", 0.0);
    let locked = add_linear_dim(&mut app, "LOCKED", 10.0);
    let free = add_linear_dim(&mut app, "0", 20.0);

    succeeds(&mut app, |a| a.run_command_line("DIMSPACE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(base, DVec3::ZERO)));
    app.tabs[i].scene.select_entities(&[locked, free]);
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![locked, free])));

    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
    assert!(
        !app.tabs[i].scene.selected.contains(&locked),
        "the locked dimension stayed selected"
    );
    assert!(app.tabs[i].scene.selected.contains(&free));
}

fn set_color(app: &mut OpenCADStudio, handle: Handle, index: i16) {
    let i = app.active_tab;
    if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(handle) {
        entity.common_mut().color = codec::types::Color::from_index(index);
    }
}

fn color_of(app: &OpenCADStudio, handle: Handle) -> codec::types::Color {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .expect("entity exists")
        .common()
        .color
        .clone()
}

#[test]
fn delete_key_erases_only_unlocked_objects_and_says_so() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let free = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[free, locked]);

    let _ = app.update(Message::DeleteSelected);

    assert!(!live(&app, free), "the unlocked object was not erased");
    assert!(live(&app, locked), "the locked object was erased");
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

/// The Delete key says how many objects it erased, as ERASE does, and says
/// how many it left alone on a locked layer.
#[test]
fn delete_key_reports_how_many_objects_it_erased() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let first = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let second = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[first, second, locked]);

    let _ = app.update(Message::DeleteSelected);

    assert!(!live(&app, first) && !live(&app, second), "the unlocked objects were erased");
    assert!(
        messages(&app).contains("2 object(s) erased."),
        "{}",
        messages(&app)
    );
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

#[test]
fn delete_key_with_only_locked_objects_erases_nothing_and_leaves_history_alone() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[locked]);
    let undo_before = app.tabs[i].history.undo_stack.len();

    let _ = app.update(Message::DeleteSelected);

    assert!(live(&app, locked), "the locked object was erased");
    assert_eq!(
        app.tabs[i].history.undo_stack.len(),
        undo_before,
        "history changed"
    );
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

/// The Delete key and the ERASE command run one erase: the same objects go, with
/// the same count, the same ERASE undo step and the same OOPS stash (CD1-015).
#[test]
fn delete_key_and_erase_command_erase_the_same_way() {
    let mut keyed = fresh_app();
    let i = keyed.active_tab;
    let a = add_line(&mut keyed, "0", (20.0, 20.0), (30.0, 20.0));
    let b = add_line(&mut keyed, "0", (20.0, 25.0), (30.0, 25.0));
    keyed.tabs[i].scene.select_entities(&[a, b]);
    let _ = keyed.update(Message::DeleteSelected);

    let mut typed = fresh_app();
    let j = typed.active_tab;
    let c = add_line(&mut typed, "0", (20.0, 20.0), (30.0, 20.0));
    let d = add_line(&mut typed, "0", (20.0, 25.0), (30.0, 25.0));
    typed.tabs[j].scene.select_entities(&[c, d]);
    succeeds(&mut typed, |a| a.dispatch_command("ERASE"));

    for (app, tab, first, second) in [(&keyed, i, a, b), (&typed, j, c, d)] {
        assert!(!live(app, first) && !live(app, second), "both objects are erased");
        assert!(messages(app).contains("2 object(s) erased."), "{}", messages(app));
        assert_eq!(
            app.tabs[tab].history.undo_stack.last().map(|step| step.label().to_string()),
            Some("ERASE".to_string()),
        );
        assert_eq!(app.tabs[tab].oops_cache.len(), 2, "OOPS keeps both");
    }
    assert_eq!(
        keyed.tabs[i].scene.document.entities().count(),
        typed.tabs[j].scene.document.entities().count(),
    );
}

#[test]
fn stretch_window_moves_only_unlocked_objects_and_says_so() {
    let mut app = fresh_app();
    add_layer(&mut app, "LOCKED", true, false);
    let free = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));

    // STRETCH with nothing selected: the crossing window picks the objects.
    succeeds(&mut app, |a| a.run_command_line("STRETCH"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(15.0, 15.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(35.0, 45.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(15.0, 15.0, 0.0))));
    succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(15.0, 20.0, 0.0))));

    assert_eq!(
        start_y(&app, free),
        25.0,
        "the unlocked object was not stretched"
    );
    assert_eq!(
        start_y(&app, locked),
        40.0,
        "the locked object was stretched"
    );
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

#[test]
fn match_properties_skips_locked_objects_and_says_so() {
    let mut app = fresh_app();
    add_layer(&mut app, "LOCKED", true, false);
    let source = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let free = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    set_color(&mut app, source, 1);
    set_color(&mut app, free, 5);
    set_color(&mut app, locked, 5);

    succeeds(&mut app, |a| a.run_command_line("MATCHPROP"));
    succeeds(&mut app, |a| a.feed_command(StepInput::EntityPick(source, DVec3::ZERO)));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![free, locked])));

    assert_eq!(
        color_of(&app, free),
        codec::types::Color::from_index(1),
        "the unlocked object did not take the source properties"
    );
    assert_eq!(
        color_of(&app, locked),
        codec::types::Color::from_index(5),
        "the locked object took the source properties"
    );
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

// A captured Delete reaches the app as CapturedDeleteProbe, and the command
// line's focus answer arrives as CapturedDeleteResolved. The probe itself only
// asks the focus question, so these tests send the answer the view would get.

#[test]
fn captured_delete_erases_the_selection_when_the_command_line_is_empty() {
    let mut app = fresh_app();
    let i = app.active_tab;
    add_layer(&mut app, "LOCKED", true, false);
    let free = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let locked = add_line(&mut app, "LOCKED", (20.0, 40.0), (30.0, 40.0));
    app.tabs[i].scene.select_entities(&[free, locked]);
    assert!(app.command_line.input.is_empty());

    let _ = app.update(Message::CapturedDeleteResolved { focused: true });

    assert!(!live(&app, free), "the captured Delete did not erase the selection");
    assert!(live(&app, locked), "the locked object was erased");
    assert!(
        messages(&app).contains("1 was on a locked layer."),
        "{}",
        messages(&app)
    );
}

#[test]
fn captured_delete_with_command_line_text_leaves_text_and_objects_alone() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let object = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    app.tabs[i].scene.select_entities(&[object]);
    app.command_line.edit_draft("AB".to_string());

    let _ = app.update(Message::CapturedDeleteResolved { focused: true });

    assert!(live(&app, object), "Delete erased objects while the command line had text");
    assert_eq!(app.command_line.input, "AB", "the command line text changed");
}

#[test]
fn captured_delete_during_a_command_does_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let object = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    app.tabs[i].scene.select_entities(&[object]);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    assert!(app.tabs[i].active_cmd.is_some(), "LINE did not start");

    let _ = app.update(Message::CapturedDeleteResolved { focused: true });

    assert!(live(&app, object), "Delete erased objects during a command");
    assert!(app.tabs[i].active_cmd.is_some(), "Delete ended the command");
}

#[test]
fn captured_delete_when_the_command_line_is_not_focused_does_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let object = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    app.tabs[i].scene.select_entities(&[object]);

    let _ = app.update(Message::CapturedDeleteResolved { focused: false });

    assert!(live(&app, object), "Delete erased objects while another widget had focus");
}

// AutoCAD's rule: an operation that deletes objects clears the previous
// selection set, so P afterwards selects nothing.

#[test]
fn erase_clears_the_previous_selection_set() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let erased = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let other = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    record_previous_set(&mut app, &[erased, other]);
    app.tabs[i].scene.select_entities(&[erased]);

    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert!(!live(&app, erased), "ERASE did not erase the selected object");
    succeeds(&mut app, |a| a.run_command_line("MOVE"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("P".to_string())));

    assert!(selected(&app).is_empty(), "P selected {:?}", selected(&app));
    assert!(
        messages(&app).contains("No previous selection set."),
        "{}",
        messages(&app)
    );
}

/// Asserts that the object link index of tab `i` equals one built from the whole
/// object table, as it stands now.
fn assert_object_links_match_rebuild(app: &mut OpenCADStudio, i: usize, step: &str) {
    let objects = &mut app.tabs[i].scene.document.objects;
    let links = objects.links().clone();
    assert_eq!(
        links,
        objects.rebuilt_links(),
        "the object links are exact {step}"
    );
}

/// PF1-006: the object link index stays equal to a full rebuild through a mixed
/// sequence: a group is made, an ERASE takes a member out, UNDO brings it back, a
/// PURGE removes a zero-length line, and the drawing is saved to DXF and loaded.
#[test]
fn object_links_stay_equal_to_a_full_rebuild_through_group_erase_undo_purge_and_dxf() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let b = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    let c = add_line(&mut app, "0", (20.0, 30.0), (30.0, 30.0));
    app.tabs[i]
        .scene
        .create_group("MIX".to_string(), vec![a, b, c])
        .expect("the group of three lines");
    assert_object_links_match_rebuild(&mut app, i, "after the group is made");

    app.tabs[i].scene.select_entities(&[a]);
    let _ = app.run_command_line("ERASE");
    assert!(!live(&app, a), "ERASE removed the member");
    assert_object_links_match_rebuild(&mut app, i, "after the erase");

    app.undo_steps(1);
    assert!(live(&app, a), "UNDO brought the member back");
    assert_object_links_match_rebuild(&mut app, i, "after the undo");

    let zero = add_line(&mut app, "0", (50.0, 50.0), (50.0, 50.0));
    let _ = app.run_command_line("PURGE");
    let _ = app.feed_active_cmd("Z");
    assert!(!live(&app, zero), "PURGE removed the zero-length line");
    assert_object_links_match_rebuild(&mut app, i, "after the purge");

    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let mut loaded = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let links = loaded.objects.links().clone();
    assert_eq!(
        links,
        loaded.objects.rebuilt_links(),
        "the object links are exact after DXF load"
    );
}

/// PF1-006: an ERASE of 1,000 selected lines makes no pass over the object table,
/// and OOPS keeps the group the erase took members out of, with its members as
/// they were before the erase.
#[test]
fn erase_of_a_thousand_selected_lines_makes_no_object_table_pass() {
    use crate::scene::OBJECT_TABLE_WALKS;

    let mut app = fresh_app();
    let i = app.active_tab;
    let lines: Vec<EntityType> = (0..1_000)
        .map(|k| {
            let x = k as f64;
            EntityType::Line(Line::from_points(
                Vector3::new(x, 0.0, 0.0),
                Vector3::new(x + 1.0, 0.0, 0.0),
            ))
        })
        .collect();
    let handles = app.tabs[i].scene.add_entities(lines);
    let members = vec![handles[3], handles[7], handles[11]];
    let group = app.tabs[i]
        .scene
        .create_group("ERASE_GROUP".to_string(), members.clone())
        .expect("the group of three lines");
    app.tabs[i].scene.select_entities(&handles);

    // The setup's whole-table walks leave one pending build; one read settles it
    // before the ERASE is measured.
    let _ = app.tabs[i].scene.document.objects.links();
    OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
    let builds = app.tabs[i].scene.document.objects.full_builds();
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    let walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());

    assert_eq!(
        walks, 0,
        "an ERASE of 1,000 selected lines makes no object-table pass"
    );
    assert_eq!(
        app.tabs[i].scene.document.objects.full_builds(),
        builds,
        "an ERASE of 1,000 selected lines rebuilds no object link"
    );
    assert!(handles.iter().all(|handle| !live(&app, *handle)), "every selected line is erased");
    assert_eq!(
        app.tabs[i].oops_groups,
        vec![(group, members)],
        "OOPS keeps the group as it was before the erase"
    );
}

#[test]
fn delete_key_clears_the_previous_selection_set() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let erased = add_line(&mut app, "0", (20.0, 20.0), (30.0, 20.0));
    let other = add_line(&mut app, "0", (20.0, 25.0), (30.0, 25.0));
    record_previous_set(&mut app, &[erased, other]);
    app.tabs[i].scene.select_entities(&[erased]);

    let _ = app.update(Message::DeleteSelected);
    assert!(!live(&app, erased), "Delete did not erase the selected object");
    take_previous_at_select_prompt(&mut app);

    assert!(selected(&app).is_empty(), "P selected {:?}", selected(&app));
}

// T5-A item 2: the Select objects keywords as AutoCAD answers them. Keywords
// are typed at the prompt; the picks that follow are completed selections.

const EXPECTS: &str = "Expects a point or Window/Last/Crossing/BOX/ALL/Fence/WPolygon/CPolygon/Group/Add/Remove/Multiple/Previous/Undo/AUto/SIngle";

fn type_at_select(app: &mut OpenCADStudio, word: &str) {
    succeeds(app, |a| a.feed_command(StepInput::Text(word.to_string())));
}

/// A word the Select objects prompt does not accept: refused as an invalid selection.
fn refuse_at_select(app: &mut OpenCADStudio, word: &str) {
    refused(app, "*Invalid selection*", |a| a.feed_command(StepInput::Text(word.to_string())));
}

/// A completed selection of `handles`, as a pick or a window delivers it.
fn complete_selection(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.select_entities(handles);
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(handles.to_vec())));
}

#[test]
fn an_unknown_word_at_select_objects_is_an_invalid_selection() {
    let mut app = fresh_app();
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    refuse_at_select(&mut app, "FOO");
    let log = messages(&app);
    assert!(log.contains("*Invalid selection*"), "{log}");
    assert!(log.contains(EXPECTS), "{log}");
    assert!(live(&app, a), "an unknown word erased an object");
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "ERASE ended on an unknown word");
}

#[test]
fn a_question_mark_lists_the_selection_options() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    refuse_at_select(&mut app, "?");
    let log = messages(&app);
    assert!(log.contains("*Invalid selection*"), "{log}");
    assert!(log.contains(EXPECTS), "{log}");
}

#[test]
fn box_and_auto_return_to_the_automatic_window_or_crossing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    type_at_select(&mut app, "W");
    assert!(app.tabs[i].scene.selection.borrow().gesture.box_crossing_locked);
    type_at_select(&mut app, "BOX");
    assert!(!app.tabs[i].scene.selection.borrow().gesture.box_crossing_locked);
    type_at_select(&mut app, "C");
    assert!(app.tabs[i].scene.selection.borrow().gesture.box_crossing_locked);
    type_at_select(&mut app, "AU");
    assert!(!app.tabs[i].scene.selection.borrow().gesture.box_crossing_locked);
    assert!(!messages(&app).contains("Invalid selection"), "{}", messages(&app));
}

#[test]
fn single_ends_the_selection_after_one_pick() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "0", (0.0, 5.0), (10.0, 5.0));
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    type_at_select(&mut app, "SI");
    assert!(
        !messages(&app).contains("Point or option keyword required"),
        "SINGLE printed an error: {}",
        messages(&app)
    );
    complete_selection(&mut app, &[a]);
    assert!(!live(&app, a), "SINGLE did not erase the one picked object");
    assert!(live(&app, b), "SINGLE erased an object it was not given");
    assert!(app.tabs[i].active_cmd.is_none(), "SINGLE left the selection open");
}

#[test]
fn undo_takes_back_the_last_selection_set() {
    let mut app = fresh_app();
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "0", (0.0, 5.0), (10.0, 5.0));
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    complete_selection(&mut app, &[a]);
    complete_selection(&mut app, &[a, b]);
    type_at_select(&mut app, "U");
    assert_eq!(selected(&app), vec![a], "U did not take back the last set");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!live(&app, a), "the set after U was not erased");
    assert!(live(&app, b), "the object U removed was erased");
}

#[test]
fn multiple_and_undo_without_a_set_print_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    let before = messages(&app);
    type_at_select(&mut app, "M");
    type_at_select(&mut app, "U");
    assert_eq!(messages(&app), before, "M or U printed something");
    assert!(app.tabs[i].active_cmd.is_some(), "M or U ended ERASE");
}

#[test]
fn group_selects_the_members_of_the_named_group() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "0", (0.0, 5.0), (10.0, 5.0));
    app.tabs[i].scene.create_group("G1".to_string(), vec![a]).expect("group");
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    type_at_select(&mut app, "G");
    type_at_select(&mut app, "G1");
    assert_eq!(selected(&app), vec![a], "G1 did not select its member");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(!live(&app, a), "the group's member was not erased");
    assert!(live(&app, b));
}

#[test]
fn an_unknown_group_name_selects_nothing_and_says_so() {
    let mut app = fresh_app();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    type_at_select(&mut app, "G");
    refused(&mut app, "Group \"NOSUCH\" not found.", |a| {
        a.feed_command(StepInput::Text("NOSUCH".to_string()))
    });
    assert!(selected(&app).is_empty());
    assert!(messages(&app).contains("NOSUCH"), "{}", messages(&app));
    assert!(app.tabs[i].active_cmd.is_some());
}

// Round 2: typed window corners. Typed at the command line, a coordinate after
// W, C, BOX or AUto is a corner of the selection window (AutoCAD), never a pick
// of the object under it.

/// Types `line` at the command line and presses Enter, as a person does.
fn submit_line(app: &mut OpenCADStudio, line: &str) {
    let _ = app.update(Message::CommandInput(line.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// Three objects: one fully inside (-5,-5)-(20,5), one crossing its boundary
/// without a corner inside, and one far away.
fn window_fixture(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
    let inside = add_line(app, "0", (0.0, 0.0), (10.0, 0.0));
    let crossing = add_line(app, "0", (5.0, -20.0), (5.0, 20.0));
    let outside = add_line(app, "0", (50.0, 50.0), (60.0, 50.0));
    (inside, crossing, outside)
}

#[test]
fn typed_window_corners_select_only_what_lies_inside() {
    let mut app = fresh_app();
    let (inside, crossing, outside) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "W");
    submit_line(&mut app, "-5,-5");
    submit_line(&mut app, "20,5");
    assert_eq!(selected(&app), vec![inside], "W took more than what lies inside: {}", messages(&app));
    assert!(messages(&app).contains("1 found"), "{}", messages(&app));
    let _ = app.update(Message::CommandSubmit);
    assert!(!live(&app, inside), "Enter did not erase the window's selection");
    assert!(live(&app, crossing) && live(&app, outside));
}

/// Inside a paper viewport the typed corners are model points: W takes the model
/// object they enclose (CD1-017), where it used to refuse the corners.
#[test]
fn typed_window_corners_inside_a_viewport_take_the_model_objects_they_enclose() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let inside = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let _outside = add_line(&mut app, "0", (50.0, 50.0), (60.0, 50.0));
    // A paper layout with one active viewport over the model, as MSPACE makes.
    let mut scene = crate::scene::Scene::new();
    scene.document = app.tabs[i].scene.document.clone();
    scene.document.add_layout("Sheet").unwrap();
    scene.set_current_layout("Sheet".into());
    let mut viewport = codec::entities::Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(50.0, 35.0, 0.0);
    viewport.width = 100.0;
    viewport.height = 70.0;
    viewport.view_height = 35.0;
    viewport.custom_scale = 0.5;
    viewport.view_direction = Vector3::UNIT_Z;
    viewport.status.is_on = true;
    let vp = scene.add_entity(EntityType::Viewport(viewport));
    scene.active_viewport = Some(vp);
    app.tabs[i].scene = scene;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VIEW;

    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "W");
    submit_line(&mut app, "-5,-5");
    submit_line(&mut app, "20,5");
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
    assert!(!messages(&app).contains("not supported"), "{}", messages(&app));
}

#[test]
fn typed_crossing_corners_take_what_touches_the_window() {
    let mut app = fresh_app();
    let (inside, crossing, outside) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "C");
    submit_line(&mut app, "-5,-5");
    submit_line(&mut app, "20,5");
    assert_eq!(
        selected(&app),
        sorted(vec![inside, crossing]),
        "C did not take the crossing object: {}",
        messages(&app)
    );
    assert!(!selected(&app).contains(&outside));
}

#[test]
fn a_typed_point_after_w_is_a_corner_not_a_pick() {
    let mut app = fresh_app();
    let (inside, _, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    // (0,0) is the start of the inside object: picked it would select the line.
    submit_line(&mut app, "W");
    submit_line(&mut app, "0,0");
    submit_line(&mut app, "1,1");
    assert!(
        !selected(&app).contains(&inside),
        "the typed corners picked the object under (0,0): {:?}",
        selected(&app)
    );
}

#[test]
fn box_with_typed_corners_is_a_window_left_to_right_and_crossing_right_to_left() {
    let mut app = fresh_app();
    let (inside, crossing, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "BOX");
    submit_line(&mut app, "-5,-5");
    submit_line(&mut app, "20,5");
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
    let _ = app.update(Message::CommandSubmit);
    assert!(!live(&app, inside));

    let mut app = fresh_app();
    let (inside, crossing2, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "BOX");
    submit_line(&mut app, "20,5");
    submit_line(&mut app, "-5,-5");
    assert_eq!(
        selected(&app),
        sorted(vec![inside, crossing2]),
        "right-to-left BOX is a crossing: {}",
        messages(&app)
    );
    let _ = crossing;
}

/// A left click on the drawing at the world point `(x, y)`, as a person makes it.
fn click_world(app: &mut OpenCADStudio, x: f64, y: f64) {
    let at = screen(app, (x, y));
    let _ = app.update(Message::ViewportMove(at));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

#[test]
fn a_typed_first_corner_and_a_picked_second_corner_make_the_window() {
    let mut app = fresh_app();
    let (inside, crossing, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "W");
    submit_line(&mut app, "-5,-5");
    click_world(&mut app, 20.0, 5.0);
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
    assert!(!selected(&app).contains(&crossing));
}

#[test]
fn a_picked_first_corner_and_a_typed_second_corner_make_the_window() {
    let mut app = fresh_app();
    let (inside, _, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "W");
    click_world(&mut app, -5.0, -5.0);
    submit_line(&mut app, "20,5");
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
}

#[test]
fn autopick_takes_the_object_under_a_typed_corner_and_otherwise_starts_a_window() {
    let mut app = fresh_app();
    let (inside, _, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "AU");
    // (0,0) is the start of the inside object: AUto picks it.
    submit_line(&mut app, "0,0");
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));

    let mut app = fresh_app();
    let (inside, _, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "AU");
    // Empty space: the two typed points are the window's corners.
    submit_line(&mut app, "-5,-5");
    assert!(messages(&app).contains("Specify opposite corner:"), "{}", messages(&app));
    submit_line(&mut app, "20,5");
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
}

// Round 2: PICKFIRST. With 0, a command that takes the current selection asks
// for its objects; a selection made before it is not used.

#[test]
fn pickfirst_defaults_to_one_and_round_trips_through_setvar() {
    let mut app = fresh_app();
    // A bare name asks for a new value, showing the current one (AutoCAD's prompt).
    submit_line(&mut app, "PICKFIRST");
    assert!(
        messages(&app).contains("Enter new value for PICKFIRST <1>:"),
        "{}",
        messages(&app)
    );
    submit_line(&mut app, "0");
    assert!(messages(&app).contains("PICKFIRST = 0"), "{}", messages(&app));
    submit_line(&mut app, "PICKFIRST");
    assert!(
        messages(&app).contains("Enter new value for PICKFIRST <0>:"),
        "{}",
        messages(&app)
    );
    submit_line(&mut app, "");
    submit_line(&mut app, "PICKFIRST 2");
    assert!(messages(&app).contains("0 or 1 required"), "{}", messages(&app));
    assert!(!app.pick_first, "a refused value changed PICKFIRST");
}

#[test]
fn pickfirst_zero_makes_erase_ask_for_its_objects() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    app.tabs[i].scene.select_entities(&[a]);
    submit_line(&mut app, "PICKFIRST 0");
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert!(live(&app, a), "ERASE used the selection made before it");
    assert!(app.tabs[i].active_cmd.is_some(), "ERASE did not ask for its objects");
    let _ = app.update(Message::CommandSubmit);
    assert!(live(&app, a), "Enter erased the object the selection before ERASE held");
}

#[test]
fn pickfirst_one_erases_the_selection_made_before_the_command() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    app.tabs[i].scene.select_entities(&[a]);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert!(!live(&app, a), "PICKFIRST 1 did not use the selection made before ERASE");
}

#[test]
fn pickfirst_zero_keeps_the_objects_a_command_is_continued_with() {
    let mut app = fresh_app();
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    submit_line(&mut app, "PICKFIRST 0");
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    complete_selection(&mut app, &[a]);
    let _ = app.update(Message::CommandSubmit);
    assert!(!live(&app, a), "the objects ERASE asked for were dropped on the way");
}

/// A circle on `layer`, added to the drawing.
fn add_circle(app: &mut OpenCADStudio, layer: &str, center: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = codec::entities::Circle::from_center_radius(
        Vector3::new(center.0, center.1, 0.0),
        radius,
    );
    circle.common.layer = layer.to_string();
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

// Round 2: SELECTSIMILAR and SELECTSIMILARMODE. The default mode is 130 (Layer and
// Name, the object type); SEttings is the command-line form of the settings.

#[test]
fn selectsimilar_matches_the_layer_and_the_type_by_default() {
    let mut app = fresh_app();
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let b = add_line(&mut app, "0", (0.0, 5.0), (10.0, 5.0));
    let circle = add_circle(&mut app, "0", (50.0, 50.0), 2.0);
    add_layer(&mut app, "X", false, false);
    let other_layer = add_line(&mut app, "X", (0.0, 10.0), (10.0, 10.0));

    submit_line(&mut app, "SELECTSIMILARMODE");
    assert!(
        messages(&app).contains("Enter new value for SELECTSIMILARMODE <130>:"),
        "{}",
        messages(&app)
    );
    submit_line(&mut app, "");

    succeeds(&mut app, |a| a.run_command_line("SELECTSIMILAR"));
    complete_selection(&mut app, &[a]);
    let _ = app.update(Message::CommandSubmit);
    assert_eq!(selected(&app), sorted(vec![a, b]), "{}", messages(&app));
    assert!(!selected(&app).contains(&circle), "another type matched by default");
    assert!(!selected(&app).contains(&other_layer), "another layer matched by default");
}

#[test]
fn selectsimilar_by_layer_alone_takes_the_other_types_on_the_layer() {
    let mut app = fresh_app();
    let a = add_line(&mut app, "0", (0.0, 0.0), (10.0, 0.0));
    let circle = add_circle(&mut app, "0", (50.0, 50.0), 2.0);
    submit_line(&mut app, "SELECTSIMILARMODE 2");
    assert!(messages(&app).contains("SELECTSIMILARMODE = 2"), "{}", messages(&app));

    succeeds(&mut app, |a| a.run_command_line("SELECTSIMILAR"));
    complete_selection(&mut app, &[a]);
    let _ = app.update(Message::CommandSubmit);
    assert_eq!(selected(&app), sorted(vec![a, circle]), "{}", messages(&app));
}

#[test]
fn selectsimilar_settings_asks_for_the_mode_in_the_command_line() {
    let mut app = fresh_app();
    succeeds(&mut app, |a| a.run_command_line("SELECTSIMILAR"));
    assert!(
        messages(&app).contains("Select objects or [SEttings]:"),
        "{}",
        messages(&app)
    );
    submit_line(&mut app, "SE");
    assert!(
        messages(&app).contains("Enter new value for SELECTSIMILARMODE <130>:"),
        "{}",
        messages(&app)
    );
    submit_line(&mut app, "2");
    assert!(messages(&app).contains("SELECTSIMILARMODE = 2"), "{}", messages(&app));
}

#[test]
fn multiple_reports_the_selection_size_after_each_pick() {
    let mut app = fresh_app();
    let (inside, crossing, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "M");
    click_world(&mut app, 2.0, 0.0);
    assert!(messages(&app).contains("1 selected, 1 found"), "{}", messages(&app));
    click_world(&mut app, 5.0, 10.0);
    assert!(messages(&app).contains("2 selected, 2 found"), "{}", messages(&app));
    assert_eq!(selected(&app), sorted(vec![inside, crossing]));
}

#[test]
fn a_dragged_window_ends_the_wait_for_corners() {
    let mut app = fresh_app();
    let (inside, _, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    submit_line(&mut app, "M");
    submit_line(&mut app, "W");
    press_and_drag(&mut app, (-5.0, -5.0), (20.0, 5.0));
    let _ = app.on_viewport_left_release();
    assert_eq!(selected(&app), vec![inside], "{}", messages(&app));
    let prompts_before = messages(&app).matches("Specify opposite corner:").count();
    submit_line(&mut app, "20,5");
    let prompts_after = messages(&app).matches("Specify opposite corner:").count();
    assert_eq!(
        prompts_after, prompts_before,
        "a typed point after a dragged window was taken as a window corner: {}",
        messages(&app)
    );
}

/// The prompt the active command shows, as the command line reads it.
fn select_prompt(app: &OpenCADStudio) -> Option<String> {
    let i = app.active_tab;
    app.tabs[i].active_cmd.as_ref().map(|c| c.prompt())
}

/// T5-C2b item 2: the Select objects prompt stays AutoCAD's plain prompt after
/// each pick; the count goes to the history as "N found" and then
/// "N found, M total" once the set holds objects.
#[test]
fn each_pick_reports_its_count_and_the_prompt_stays_plain() {
    let mut app = fresh_app();
    let (inside, crossing, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Select objects:"));
    click_world(&mut app, 2.0, 0.0);
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Select objects:"));
    assert!(messages(&app).contains("1 found"), "{}", messages(&app));
    assert!(!messages(&app).contains("Enter to apply"), "{}", messages(&app));
    click_world(&mut app, 5.0, 10.0);
    assert!(messages(&app).contains("1 found, 2 total"), "{}", messages(&app));
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Select objects:"));
    assert_eq!(selected(&app), sorted(vec![inside, crossing]));
}

/// R changes the prompt to "Remove objects:" and the count line reports what
/// left the set; A brings back the plain prompt.
#[test]
fn remove_and_add_change_the_prompt_and_report_what_left() {
    let mut app = fresh_app();
    let (inside, crossing, _) = window_fixture(&mut app);
    succeeds(&mut app, |a| a.run_command_line("ERASE"));
    click_world(&mut app, 2.0, 0.0);
    click_world(&mut app, 5.0, 10.0);
    submit_line(&mut app, "R");
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Remove objects:"));
    click_world(&mut app, 2.0, 0.0);
    assert!(
        messages(&app).contains("1 found, 1 removed, 1 total"),
        "{}",
        messages(&app)
    );
    assert_eq!(selected(&app), vec![crossing]);
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Remove objects:"));
    assert!(!messages(&app).contains("Remove mode:"), "{}", messages(&app));
    submit_line(&mut app, "A");
    assert_eq!(select_prompt(&app).as_deref(), Some("ERASE  Select objects:"));
    assert!(live(&app, inside) && live(&app, crossing));
}
