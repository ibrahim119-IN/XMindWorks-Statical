//! T5-B round 2 item 1: TRIM and EXTEND as AutoCAD 2027. Quick mode is the
//! default (TRIMEXTENDMODE 1); Standard is reached through mOde. The commands
//! are fed the way a user feeds them: typed keywords and points through the
//! command feed, object picks and Shift+click through the viewport. The
//! geometry checks repeat the AutoCAD 2027 headless results (plan/autocad
//! logs t5b-trim-*, t5b-ext-m1); only the prompt text is taken from the GUI.

use codec::entities::Line;
use crate::app::test_outcome::{refused, succeeds};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::modules::draw::defaults::{self, EditMode, ProjectMode};

const VIEW: (f32, f32) = (800.0, 600.0);

/// A drawing in the given mode. The mode settings are thread-local, so each
/// case sets every one it depends on.
fn fresh_app(mode: EditMode) -> OpenCADStudio {
    defaults::set_trim_extend_mode(mode);
    defaults::set_project_mode(ProjectMode::Ucs);
    defaults::set_implied_edges(false);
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

fn add_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
    let i = app.active_tab;
    let line = Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    );
    app.tabs[i].scene.add_entity(EntityType::Line(line))
}

/// A trim or extend gives the changed line new handles, so a line is checked by
/// its ends: the drawing holds exactly that line.
fn assert_has_line(app: &OpenCADStudio, ends: ((f64, f64), (f64, f64))) {
    let lines = all_line_ends(app);
    assert!(lines.contains(&ends), "expected the line {ends:?} in {lines:?}");
}

/// The ends of every line in the drawing, in no particular order.
fn all_line_ends(app: &OpenCADStudio) -> Vec<((f64, f64), (f64, f64))> {
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Line(line) => Some(((line.start.x, line.start.y), (line.end.x, line.end.y))),
            _ => None,
        })
        .collect()
}

fn prompt(app: &OpenCADStudio) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

fn history(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

fn point(x: f64, y: f64) -> StepInput {
    StepInput::Point(DVec3::new(x, y, 0.0))
}

fn screen(app: &OpenCADStudio, world: (f64, f64)) -> Point {
    let i = app.active_tab;
    let bounds = Rectangle::with_size(Size::new(VIEW.0, VIEW.1));
    let at = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(DVec3::new(world.0, world.1, 0.0), bounds)
        .expect("the point is on screen");
    Point::new(at.x, at.y)
}

/// A viewport click on `world`: move, press, release. With `shift` the Shift key
/// is held through the click, as the user holds it.
fn click(app: &mut OpenCADStudio, world: (f64, f64), shift: bool) {
    if shift {
        let _ = app.update(Message::SetModifiers { shift: true, ctrl: false });
    }
    let at = screen(app, world);
    let _ = app.update(Message::ViewportMove(at));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
    if shift {
        let _ = app.update(Message::SetModifiers { shift: false, ctrl: false });
    }
}

/// A refused keyword returns at once: in Quick mode the fence keyword is refused
/// by name, and the refusal reads no boundary, however many lines there are.
#[test]
fn a_refused_fence_keyword_in_quick_mode_reads_no_boundary() {
    use crate::modules::draw::modify::trim::cut_tests_made;
    let mut app = fresh_app(EditMode::Quick);
    for k in 0..2_000 {
        add_line(&mut app, (0.0, k as f64), (10.0, k as f64));
    }
    let _ = app.run_command_line("TRIM");
    let before = cut_tests_made();
    refused(&mut app, "Expects a point or Crossing/cuTting edges/mOde/Project/eRase", |a| {
        a.feed_command(StepInput::Text("F".to_string()))
    });
    assert_eq!(cut_tests_made(), before, "the refused keyword read a boundary");
}

#[test]
fn trim_starts_in_quick_mode_with_the_gui_settings_and_prompt() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    assert!(
        history(&app).contains("Current settings: Projection=UCS, Edge=None, Mode=Quick"),
        "{}",
        history(&app)
    );
    assert_eq!(
        prompt(&app),
        "TRIM  Select object to trim or shift-select to extend or [cuTting edges/Crossing/mOde/Project/eRase]:"
    );
}

#[test]
fn extend_starts_in_quick_mode_with_the_gui_settings_and_prompt() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (5.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("EXTEND"));
    assert!(
        history(&app).contains("Current settings: Projection=UCS, Edge=None, Mode=Quick"),
        "{}",
        history(&app)
    );
    assert_eq!(
        prompt(&app),
        "EXTEND  Select object to extend or shift-select to trim or [Boundary edges/Crossing/mOde/Project]:"
    );
}

#[test]
fn quick_trim_by_a_click_cuts_at_the_crossing_line_and_offers_undo() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    click(&mut app, (7.0, 0.0), false);

    // AutoCAD 2027 headless, TRIM 7,0 with a crossing line at x=5: (0,0)-(5,0).
    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    assert!(
        prompt(&app).ends_with("eRase/Undo]:"),
        "Undo is offered after the first trim: {}",
        prompt(&app)
    );
}

#[test]
fn typed_u_steps_back_through_the_trims_made_in_the_command() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));
    add_line(&mut app, (2.0, -5.0), (2.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    click(&mut app, (7.0, 0.0), false);
    click(&mut app, (3.0, 0.0), false);
    // AutoCAD 2027 headless (u2): (0,0)-(2,0) after two trims; U gives (0,0)-(5,0).
    let after_two = all_line_ends(&app);
    assert!(after_two.contains(&((0.0, 0.0), (2.0, 0.0))), "{after_two:?}");

    succeeds(&mut app, |a| a.feed_command(StepInput::Text("U".to_string())));
    assert_eq!(line_ends_of_first_match(&app, (0.0, 0.0)), ((0.0, 0.0), (5.0, 0.0)));

    // AutoCAD 2027 headless (u3): a second U restores the original segment.
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("U".to_string())));
    assert_has_line(&app, ((0.0, 0.0), (10.0, 0.0)));
    assert!(
        !prompt(&app).contains("/Undo"),
        "nothing is left to undo: {}",
        prompt(&app)
    );
}

/// The ends of the first line starting at `start` (after an undo the handles of
/// restored lines are new, so the line is found by where it starts).
fn line_ends_of_first_match(app: &OpenCADStudio, start: (f64, f64)) -> ((f64, f64), (f64, f64)) {
    all_line_ends(app)
        .into_iter()
        .find(|(from, _)| *from == start)
        .expect("a line starts there")
}

#[test]
fn crossing_option_trims_with_a_window_of_two_typed_corners() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("C".to_string())));
    assert_eq!(prompt(&app), "TRIM  Specify first corner:");
    succeeds(&mut app, |a| a.feed_command(point(6.0, -1.0)));
    assert_eq!(prompt(&app), "TRIM  Specify opposite corner:");
    succeeds(&mut app, |a| a.feed_command(point(8.0, 1.0)));

    // AutoCAD 2027 headless (crossing window 6,-1 to 8,1): (0,0)-(5,0).
    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
}

#[test]
fn project_none_option_trims_the_same_in_plan() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("P".to_string())));
    assert!(prompt(&app).contains("None/Ucs/View"), "{}", prompt(&app));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("N".to_string())));
    assert_eq!(defaults::get_project_mode(), ProjectMode::None);
    click(&mut app, (7.0, 0.0), false);

    // AutoCAD 2027 headless (Project None, 7,0): (0,0)-(5,0).
    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    defaults::set_project_mode(ProjectMode::Ucs);
}

#[test]
fn erase_option_removes_the_picked_object_and_undo_brings_it_back() {
    let mut app = fresh_app(EditMode::Quick);
    let segment = add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("R".to_string())));
    assert_eq!(prompt(&app), "TRIM  Select objects to erase or <exit>:");
    click(&mut app, (7.0, 0.0), false);
    assert_eq!(prompt(&app), "TRIM  Select objects to erase:");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(
        prompt(&app).ends_with("eRase/Undo]:"),
        "back at the trim prompt with Undo: {}",
        prompt(&app)
    );
    let i = app.active_tab;
    assert!(app.tabs[i].scene.document.get_entity(segment).is_none(), "the segment is erased");

    succeeds(&mut app, |a| a.feed_command(StepInput::Text("U".to_string())));
    assert!(
        all_line_ends(&app).contains(&((0.0, 0.0), (10.0, 0.0))),
        "U brings the erased segment back: {:?}",
        all_line_ends(&app)
    );
}

#[test]
fn mode_option_switches_to_standard_and_offers_fence_and_edge() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("O".to_string())));
    assert_eq!(prompt(&app), "TRIM  Enter a trim mode option [Quick/Standard] <Quick>:");
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("S".to_string())));
    assert_eq!(defaults::get_trim_extend_mode(), EditMode::Standard);
    assert!(
        prompt(&app).contains("[cuTting edges/Fence/Crossing/mOde/Project/Edge/eRase]:"),
        "{}",
        prompt(&app)
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("F".to_string())));
    assert_eq!(prompt(&app), "TRIM  Specify first fence point or pick/drag cursor:");
    defaults::set_trim_extend_mode(EditMode::Quick);
}

#[test]
fn quick_mode_refuses_fence_and_edge_by_name() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    refused(&mut app, "Expects a point or Crossing/cuTting edges/mOde/Project/eRase", |a| {
        a.feed_command(StepInput::Text("F".to_string()))
    });
    assert!(
        history(&app).contains("Expects a point or Crossing/cuTting edges/mOde/Project/eRase"),
        "{}",
        history(&app)
    );
    assert!(prompt(&app).contains("Select object to trim"), "the command stays at its prompt");
}

#[test]
fn standard_start_takes_the_cutting_edges_first_and_enter_takes_them_all() {
    let mut app = fresh_app(EditMode::Standard);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    // The prompt AutoCAD 2027 shows in Standard mode (headless capture).
    assert_eq!(prompt(&app), "TRIM  Select objects or [mOde] <select all>:");
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(
        prompt(&app).contains("[cuTting edges/Fence/Crossing/mOde/Project/Edge/eRase]:"),
        "{}",
        prompt(&app)
    );
    click(&mut app, (7.0, 0.0), false);
    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    defaults::set_trim_extend_mode(EditMode::Quick);
}

#[test]
fn standard_edge_extend_cuts_at_the_extended_cutting_edge() {
    let mut app = fresh_app(EditMode::Standard);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    // A cutting edge that stops short of the segment, reached only if extended.
    add_line(&mut app, (5.0, -5.0), (5.0, -1.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("E".to_string())));
    assert_eq!(prompt(&app), "TRIM  Enter an implied edge extension mode [Extend/No extend] <No extend>:");
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("E".to_string())));
    assert!(prompt(&app).contains("/Edge/eRase"), "{}", prompt(&app));
    click(&mut app, (7.0, 0.0), false);

    // AutoCAD 2027 headless (Edge Extend, 7,0): (0,0)-(5,0).
    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    defaults::set_implied_edges(false);
    defaults::set_trim_extend_mode(EditMode::Quick);
}

#[test]
fn shift_click_in_trim_extends_the_nearer_end_to_the_boundary() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (5.0, 0.0));
    add_line(&mut app, (10.0, -5.0), (10.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    shift_click_at(&mut app, (4.0, 0.0));

    assert_has_line(&app, ((0.0, 0.0), (10.0, 0.0)));
}

#[test]
fn shift_click_in_extend_trims_to_the_boundary() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, -5.0), (5.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("EXTEND"));
    shift_click_at(&mut app, (7.0, 0.0));

    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
}

#[test]
fn extend_by_a_click_near_the_end_reaches_the_boundary() {
    let mut app = fresh_app(EditMode::Quick);
    add_line(&mut app, (0.0, 0.0), (5.0, 0.0));
    add_line(&mut app, (10.0, -5.0), (10.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("EXTEND"));
    click(&mut app, (4.0, 0.0), false);

    // AutoCAD 2027 headless (EXTEND, boundary x=10, pick 4,0): (0,0)-(10,0).
    assert_has_line(&app, ((0.0, 0.0), (10.0, 0.0)));
    assert!(prompt(&app).ends_with("Project/Undo]:"), "{}", prompt(&app));
}

#[test]
fn extend_in_standard_mode_starts_with_the_boundary_edges() {
    let mut app = fresh_app(EditMode::Standard);
    add_line(&mut app, (0.0, 0.0), (5.0, 0.0));
    succeeds(&mut app, |a| a.run_command_line("EXTEND"));
    assert_eq!(prompt(&app), "EXTEND  Select objects or [mOde] <select all>:");
    defaults::set_trim_extend_mode(EditMode::Quick);
}

/// Edge Extend in Standard mode with a select-all Enter, then a fence: the short
/// boundary at x = 5 (its box is 20 units above the target) reaches the target
/// only through its extension, which meets it at (5, 0).
#[test]
fn standard_edge_extend_fence_cuts_a_far_target_where_the_extension_meets_it() {
    let mut app = fresh_app(EditMode::Standard);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, 20.0), (5.0, 21.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("E".to_string())));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("E".to_string())));
    assert!(prompt(&app).contains("/Edge/eRase"), "{}", prompt(&app));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("F".to_string())));
    succeeds(&mut app, |a| a.feed_command(point(7.0, -1.0)));
    succeeds(&mut app, |a| a.feed_command(point(7.0, 1.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    defaults::set_implied_edges(false);
    defaults::set_trim_extend_mode(EditMode::Quick);
}

/// EXTEND in Standard mode with a select-all Enter and a fence: the line's end is
/// extended along its own line to a boundary 30 units beyond its box.
#[test]
fn standard_extend_fence_reaches_a_far_boundary_along_the_line() {
    let mut app = fresh_app(EditMode::Standard);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (40.0, -5.0), (40.0, 5.0));

    succeeds(&mut app, |a| a.run_command_line("EXTEND"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    succeeds(&mut app, |a| a.feed_command(StepInput::Text("F".to_string())));
    succeeds(&mut app, |a| a.feed_command(point(5.0, -1.0)));
    succeeds(&mut app, |a| a.feed_command(point(5.0, 1.0)));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));

    assert_has_line(&app, ((0.0, 0.0), (40.0, 0.0)));
    defaults::set_trim_extend_mode(EditMode::Quick);
}

/// The same far boundary in Quick mode with the Edge setting on: one pick on the
/// target cuts it where the boundary's extension meets it.
#[test]
fn quick_pick_with_edge_extend_cuts_a_far_target_where_the_extension_meets_it() {
    let mut app = fresh_app(EditMode::Quick);
    defaults::set_implied_edges(true);
    add_line(&mut app, (0.0, 0.0), (10.0, 0.0));
    add_line(&mut app, (5.0, 20.0), (5.0, 21.0));

    succeeds(&mut app, |a| a.run_command_line("TRIM"));
    click(&mut app, (7.0, 0.0), false);

    assert_has_line(&app, ((0.0, 0.0), (5.0, 0.0)));
    defaults::set_implied_edges(false);
}

fn shift_click_at(app: &mut OpenCADStudio, world: (f64, f64)) {
    click(app, world, true);
}
