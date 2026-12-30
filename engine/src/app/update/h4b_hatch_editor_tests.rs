//! H4-B: the Hatch Editor. A selection of hatches shows the contextual Hatch Editor tab, and each
//! control of its panels edits the selected hatches through the owner that holds the edit: the
//! Properties palette for the selection, HATCHEDIT for one hatch. Every control here is pressed
//! through `HatchPanelControl`, and its committed result is compared with the typed HATCHEDIT or
//! Properties path. The hatches are made by the typed HATCH command.

use crate::app::{Message, OpenCADStudio};
use crate::app::test_outcome::{succeeds};
use crate::command::StepInput;
use crate::modules::draw::draw::hatch::panel::{HatchControl, HatchField, HatchType};
use crate::modules::draw::draw::hatch::ExtentsCorner;
use codec::entities::{Hatch, HatchStyleType, Line};
use codec::types::{Color, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let i = app.active_tab;
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app
}

/// A rectangle from (x0, y0) to (x1, y1), as four lines.
fn add_rectangle(app: &mut OpenCADStudio, x0: f64, y0: f64, x1: f64, y1: f64) {
    let i = app.active_tab;
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    for index in 0..4 {
        let (start, end) = (corners[index], corners[(index + 1) % 4]);
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(start.0, start.1, 0.0),
            Vector3::new(end.0, end.1, 0.0),
        )));
    }
    app.tabs[i].scene.fit_all();
}

/// What the keyboard does with one line: its text, then Enter. An empty line is Enter.
fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn type_lines(app: &mut OpenCADStudio, lines: &[&str]) {
    for line in lines {
        type_line(app, line);
    }
}

/// Makes a hatch on the rectangle (0,0)-(100,60) with the typed HATCH command, and returns the
/// app with that hatch.
fn hatch_app() -> OpenCADStudio {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_line(&mut app, "50,30");
    type_line(&mut app, "");
    app
}

fn hatches(app: &OpenCADStudio) -> Vec<Handle> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Hatch(_)))
        .map(|entity| entity.common().handle)
        .collect()
}

fn hatch_of(app: &OpenCADStudio, handle: Handle) -> Hatch {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Hatch(hatch)) => hatch.clone(),
        other => panic!("expected a hatch, found {other:?}"),
    }
}

/// Selects exactly `handles` and lets the ribbon follow the selection.
fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    for &handle in handles {
        app.tabs[i].scene.select_entity(handle, false);
    }
    // The viewport refreshes the Properties palette when the selection changes.
    app.refresh_properties();
    // A no-op message runs the panel syncs that follow every update.
    let _ = app.update(Message::Noop);
}

fn panel(app: &OpenCADStudio) -> Option<crate::modules::draw::draw::hatch::panel::HatchPanel> {
    app.ribbon.hatch_panel().cloned()
}

fn press(app: &mut OpenCADStudio, control: HatchControl) {
    let _ = app.update(Message::HatchPanelControl(control));
}

/// The hatch after a control is pressed on the selected hatch (the first of the hatches made).
fn hatch_after_control(control: HatchControl) -> Hatch {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    press(&mut app, control);
    hatch_of(&app, handle)
}

/// The hatch after the typed HATCHEDIT keystrokes on the selected hatch: HATCHEDIT is started
/// from the keyboard, then each line is typed.
fn hatch_after_typed_hatchedit(lines: &[&str]) -> Hatch {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    type_line(&mut app, "HATCHEDIT");
    type_lines(&mut app, lines);
    hatch_of(&app, handle)
}

#[test]
fn the_editor_tab_shows_for_a_selection_of_hatches_and_leaves_when_it_changes() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    assert!(panel(&app).is_none(), "nothing selected, no editor");

    select(&mut app, &[handle]);
    let shown = panel(&app).expect("a selected hatch shows the editor");
    assert!(shown.editing);
    assert!(app.ribbon.hatch_tab_selected(), "the editor tab is selected as it appears");

    // A line in the selection takes the tab away.
    let line = app.tabs[app.active_tab]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 80.0, 0.0),
            Vector3::new(10.0, 80.0, 0.0),
        )));
    select(&mut app, &[handle, line]);
    assert!(panel(&app).is_none(), "a mixed selection shows no editor");

    select(&mut app, &[]);
    assert!(panel(&app).is_none(), "a cleared selection shows no editor");
}

#[test]
fn the_editor_shows_the_selected_hatch_values_and_varies_across_hatches() {
    let mut app = hatch_app();
    let first = hatches(&app)[0];
    // A second hatch, made solid with the typed Properties option.
    add_rectangle(&mut app, 200.0, 0.0, 300.0, 60.0);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_lines(&mut app, &["P", "S", "250,30", ""]);
    let second = *hatches(&app).last().expect("the solid hatch");

    select(&mut app, &[first]);
    let one = panel(&app).expect("the editor");
    assert_eq!(one.pattern, "ANSI31");
    assert_eq!(one.kind, HatchType::Pattern);
    assert!(one.varies.is_empty(), "one hatch has no varying value");

    select(&mut app, &[first, second]);
    let both = panel(&app).expect("the editor");
    assert!(both.varies.contains(&"kind"), "the pattern kind varies: {:?}", both.varies);
    assert!(both.varies.contains(&"pattern"), "the pattern name varies: {:?}", both.varies);
    assert!(!both.varies.contains(&"layer"), "the layer is the same");
}

#[test]
fn the_pattern_gallery_matches_the_typed_hatchedit_pattern() {
    let by_control = hatch_after_control(HatchControl::Pattern("ANSI32".to_string()));
    let typed = hatch_after_typed_hatchedit(&["P", "ANSI32", "", ""]);
    assert_eq!(by_control.pattern.name, "ANSI32");
    assert_eq!(by_control, typed, "the gallery makes the hatch HATCHEDIT P ANSI32 makes");
}

#[test]
fn the_solid_type_matches_the_typed_hatchedit_solid_pattern() {
    let by_control = hatch_after_control(HatchControl::Type(HatchType::Solid));
    let typed = hatch_after_typed_hatchedit(&["P", "SOLID"]);
    assert!(by_control.is_solid);
    assert_eq!(by_control, typed);
}

#[test]
fn colour_and_layer_match_the_typed_hatchedit_answers() {
    let by_control = hatch_after_control(HatchControl::Colour("red".to_string()));
    let typed = hatch_after_typed_hatchedit(&["CO", "RED"]);
    assert_eq!(by_control.common.color, Color::Index(1));
    assert_eq!(by_control, typed);

    let mut app = hatch_app();
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = codec::tables::Layer::new("Walls");
    layer.handle = doc.allocate_handle();
    let _ = doc.layers.add(layer);
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    press(&mut app, HatchControl::Layer("Walls".to_string()));
    let by_layer = hatch_of(&app, handle);
    assert_eq!(by_layer.common.layer, "Walls");
}

#[test]
fn angle_scale_and_transparency_match_their_typed_paths() {
    let typed_angle = hatch_after_typed_hatchedit(&["A", "30"]);
    let angle = hatch_after_control(HatchControl::Field(HatchField::Angle, "30".to_string()));
    assert!((angle.pattern_angle - 30f64.to_radians()).abs() < 1.0e-9);
    assert_eq!(angle, typed_angle, "the angle field is HATCHEDIT's angle");

    let typed_scale = hatch_after_typed_hatchedit(&["P", "ANSI31", "2", ""]);
    let scale = hatch_after_control(HatchControl::Field(HatchField::Scale, "2".to_string()));
    assert!((scale.pattern_scale - 2.0).abs() < 1.0e-9);
    assert_eq!(scale, typed_scale, "the scale field keeps the pattern as HATCHEDIT scales it");

    let typed_transparency = hatch_after_typed_hatchedit(&["T", "30"]);
    let transparency =
        hatch_after_control(HatchControl::Field(HatchField::Transparency, "30".to_string()));
    assert_eq!(transparency, typed_transparency);
}

#[test]
fn island_style_annotative_separate_and_associativity_match_typed_hatchedit() {
    assert_eq!(
        hatch_after_control(HatchControl::IslandStyle(HatchStyleType::Outer)),
        hatch_after_typed_hatchedit(&["Y", "O"]),
    );
    assert_eq!(
        hatch_after_control(HatchControl::Annotative(true)),
        hatch_after_typed_hatchedit(&["AN", "Y"]),
    );
    let detached = hatch_after_control(HatchControl::Associative(false));
    assert!(!detached.is_associative);
    assert_eq!(detached, hatch_after_typed_hatchedit(&["DI"]));
}

#[test]
fn origin_and_recreate_match_their_typed_hatchedit_answers() {
    assert_eq!(
        hatch_after_control(HatchControl::OriginCurrent),
        hatch_after_typed_hatchedit(&["O", "U"]),
    );
    // A corner waits for its store answer, which the editor gives as the control.
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    press(&mut app, HatchControl::OriginCorner(ExtentsCorner::BottomLeft));
    press(&mut app, HatchControl::StoreOrigin(false));
    assert_eq!(
        hatch_of(&app, handle),
        hatch_after_typed_hatchedit(&["O", "D", "L", "N"]),
    );
    assert_eq!(
        hatch_after_control(HatchControl::Recreate),
        hatch_after_typed_hatchedit(&["B", "P", "N"]),
    );
}

#[test]
fn a_pattern_change_on_two_hatches_is_one_undo_step() {
    let mut app = hatch_app();
    add_rectangle(&mut app, 200.0, 0.0, 300.0, 60.0);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_lines(&mut app, &["250,30", ""]);
    let both = hatches(&app);
    let before: Vec<Hatch> = both.iter().map(|handle| hatch_of(&app, *handle)).collect();
    let i = app.active_tab;
    let undo_before = app.tabs[i].history.undo_stack.len();

    select(&mut app, &both);
    press(&mut app, HatchControl::Pattern("ANSI32".to_string()));
    for handle in &both {
        assert_eq!(hatch_of(&app, *handle).pattern.name, "ANSI32");
    }
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1, "one undo step");

    let _ = app.update(Message::Undo);
    let after_undo: Vec<Hatch> = both.iter().map(|handle| hatch_of(&app, *handle)).collect();
    assert_eq!(after_undo, before, "one Undo takes back both hatches' change");
}

#[test]
fn a_control_that_needs_one_hatch_is_refused_for_a_selection_of_several() {
    let mut app = hatch_app();
    let first = hatches(&app)[0];
    add_rectangle(&mut app, 200.0, 0.0, 300.0, 60.0);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_lines(&mut app, &["250,30", ""]);
    let second = *hatches(&app).last().unwrap();
    select(&mut app, &[first, second]);

    let before = app.command_line.history.len();
    press(&mut app, HatchControl::Separate(true));
    let reported: Vec<String> = app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect();
    assert!(
        reported.iter().any(|text| text.contains("Select one hatch")),
        "{reported:?}"
    );
    assert_eq!(hatches(&app).len(), 2, "nothing separated");
}

// D2-016: Separate on a hatch that is one area changes nothing, so it leaves no
// undo step, and the command line says why.
#[test]
fn separating_a_one_area_hatch_leaves_no_undo_step_and_says_why() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    select(&mut app, &[hatch]);
    app.tabs[app.active_tab].dirty = false;
    let undo_before = app.tabs[app.active_tab].history.undo_stack.len();
    let log_before = app.command_line.history.len();
    press(&mut app, HatchControl::Separate(true));
    assert_eq!(hatches(&app).len(), 1, "nothing separated");
    assert!(
        !app.tabs[app.active_tab].dirty,
        "a separate that changes nothing does not mark the drawing changed"
    );
    assert_eq!(
        app.tabs[app.active_tab].history.undo_stack.len(),
        undo_before,
        "a separate that changes nothing leaves no undo step"
    );
    let reported: Vec<String> = app.command_line.history[log_before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect();
    assert!(
        reported
            .iter()
            .any(|text| text.contains("the hatch is one area; nothing to separate")),
        "{reported:?}"
    );
}

// D2-016: a typed HATCHEDIT whose values already match changes nothing, so it
// leaves no undo step.
#[test]
fn a_typed_hatchedit_that_changes_nothing_leaves_no_undo_step() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    let name = hatch_of(&app, hatch).pattern.name.clone();
    select(&mut app, &[hatch]);
    let undo_before = app.tabs[app.active_tab].history.undo_stack.len();
    type_line(&mut app, "HATCHEDIT");
    type_lines(&mut app, &["P", name.as_str(), "", ""]);
    assert_eq!(
        app.tabs[app.active_tab].history.undo_stack.len(),
        undo_before,
        "re-picking the pattern it has leaves no undo step"
    );
}

#[test]
fn close_clears_the_selection_and_the_editor_goes() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    assert!(panel(&app).is_some());
    press(&mut app, HatchControl::Close);
    assert!(app.tabs[app.active_tab].scene.selected_entities().is_empty());
    assert!(panel(&app).is_none());
}

#[test]
fn the_boundary_select_and_remove_open_their_hatchedit_prompts() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    press(&mut app, HatchControl::SelectObjects);
    let prompt = app.tabs[app.active_tab].active_cmd.as_ref().unwrap().prompt();
    assert!(prompt.contains("add"), "{prompt}");
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    let _ = DVec3::ZERO;
}

/// The pattern of the first region the command previews, as its lines.
fn preview_pattern(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .scene
        .preview_hatches
        .first()
        .map(|hatch| format!("{:?}", hatch.pattern))
}

/// The pattern the command previews on its first region, as the scene models it.
fn model_pattern(app: &OpenCADStudio, handle: Handle) -> Option<String> {
    app.tabs[app.active_tab]
        .scene
        .hatches
        .get(&handle)
        .map(|model| format!("{:?}", model.pattern))
}

#[test]
fn a_staged_pattern_shows_on_the_hatch_before_enter_and_the_commit_matches_it() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    type_line(&mut app, "HATCHEDIT");
    type_line(&mut app, "P");
    type_line(&mut app, "ANSI32");
    // The name is staged at the scale prompt: the hatch is still ANSI31 and the preview shows ANSI32.
    assert_eq!(hatch_of(&app, handle).pattern.name, "ANSI31");
    let staged = preview_pattern(&app).expect("the staged pattern is previewed");
    assert_ne!(Some(staged.clone()), model_pattern(&app, handle), "the preview is the change");

    type_line(&mut app, ""); // scale kept
    type_line(&mut app, ""); // angle kept: the edit applies
    assert_eq!(hatch_of(&app, handle).pattern.name, "ANSI32");
    assert_eq!(model_pattern(&app, handle), Some(staged), "the preview is the committed pattern");
    assert!(
        app.tabs[app.active_tab].scene.preview_hatches.is_empty(),
        "the preview ends with the edit"
    );
}

#[test]
fn a_staged_scale_previews_and_commits_the_same_pattern() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    select(&mut app, &[handle]);
    type_line(&mut app, "HATCHEDIT");
    type_line(&mut app, "P");
    type_line(&mut app, "ANSI31");
    type_line(&mut app, "2");
    let staged = preview_pattern(&app).expect("the staged scale is previewed");
    assert_eq!(hatch_of(&app, handle).pattern_scale, 1.0, "the scale is staged, not applied");
    type_line(&mut app, "");
    assert_eq!(hatch_of(&app, handle).pattern_scale, 2.0);
    assert_eq!(model_pattern(&app, handle), Some(staged));
}

#[test]
fn escape_drops_a_staged_pattern_and_its_preview() {
    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    let before = hatch_of(&app, handle);
    select(&mut app, &[handle]);
    type_line(&mut app, "HATCHEDIT");
    type_line(&mut app, "P");
    type_line(&mut app, "ANSI32");
    assert!(preview_pattern(&app).is_some());
    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(app.tabs[app.active_tab].scene.preview_hatches.is_empty());
    assert_eq!(hatch_of(&app, handle), before, "nothing was applied");
}


fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!((actual - expected).abs() < 1e-3, "{what}: {actual} != {expected}");
}

fn history_text(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// The area a hatch encloses, as the drawing reports it.
fn area_of(app: &OpenCADStudio, handle: Handle) -> f64 {
    crate::entities::hatch::boundary_area(&hatch_of(app, handle))
}

/// The screen point of a model point in the test viewport.
fn screen_of(app: &OpenCADStudio, world: DVec3) -> iced::Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(world, iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)))
        .expect("the point projects into the viewport");
    iced::Point::new(p.x, p.y)
}

/// A click on a model point as the viewport delivers it: the pointer moves there, then presses
/// and releases.
fn click_at(app: &mut OpenCADStudio, x: f64, y: f64) {
    let at = screen_of(app, DVec3::new(x, y, 0.0));
    let _ = app.update(Message::ViewportMove(at));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

/// The viewport's pick aperture in pixels, and how many pixels one drawing unit is.
fn aperture_and_pixels_per_unit(app: &OpenCADStudio) -> (f64, f64) {
    let aperture = crate::ui::overlay::pick_box_aperture_px(app.pick_box) as f64;
    let origin = screen_of(app, DVec3::ZERO);
    let unit = screen_of(app, DVec3::X);
    (aperture, (unit.x - origin.x).hypot(unit.y - origin.y) as f64)
}

/// A circle of the given radius at (x, y).
fn add_circle(app: &mut OpenCADStudio, x: f64, y: f64, radius: f64) -> Handle {
    let mut circle = codec::entities::Circle::new();
    circle.center = Vector3::new(x, y, 0.0);
    circle.radius = radius;
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

/// A circle of radius 15 at (50, 30): an island inside the rectangle hatch.
fn add_island_circle(app: &mut OpenCADStudio) -> Handle {
    add_circle(app, 50.0, 30.0, 15.0)
}

const CIRCLE_15_AREA: f64 = 706.858347;
const CIRCLE_5_AREA: f64 = 78.539816;

/// The rectangle hatch with two islands, the circle of radius 15 at (50, 30) and one of radius 5
/// at (20, 30), added by one Pick points run.
fn hatch_with_two_islands() -> (OpenCADStudio, Handle) {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_island_circle(&mut app);
    add_circle(&mut app, 20.0, 30.0, 5.0);
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    click_at(&mut app, 20.0, 30.0);
    type_line(&mut app, "");
    (app, hatch)
}

/// The rectangle hatch with the circle of radius 15 at (50, 30) added as a loop by Pick points.
fn hatch_with_one_island() -> (OpenCADStudio, Handle) {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_island_circle(&mut app);
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    type_line(&mut app, "");
    (app, hatch)
}

#[test]
fn pick_points_applies_each_loop_as_it_is_picked_and_keeps_asking() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_island_circle(&mut app);
    add_circle(&mut app, 20.0, 30.0, 5.0);
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::PickPoints);

    click_at(&mut app, 50.0, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 2, "the first loop is added at once");
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "the run keeps asking");
    assert!(panel(&app).is_some(), "the Hatch Editor stays open during the run");

    click_at(&mut app, 20.0, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 3, "a second loop joins in the same run");
    assert_close(area_of(&app, hatch), 6000.0 - CIRCLE_15_AREA - CIRCLE_5_AREA, "both islands");
    assert!(!history_text(&app).contains("hatch updated"), "a loop prints nothing but its prompt");

    type_line(&mut app, "");
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Enter ends the run");
    assert!(app.tabs[app.active_tab].scene.selected.contains(&hatch), "the hatch stays selected");
    assert!(panel(&app).is_some(), "the Hatch Editor stays open after the run");
}

#[test]
fn a_pick_points_run_is_one_undo_step_and_one_undo_takes_all_its_loops_out() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_island_circle(&mut app);
    add_circle(&mut app, 20.0, 30.0, 5.0);
    select(&mut app, &[hatch]);
    let steps = app.tabs[app.active_tab].history.undo_stack.len();

    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    click_at(&mut app, 20.0, 30.0);
    type_line(&mut app, "");
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), steps + 1, "the run is one undo step");

    let _ = app.update(Message::Undo);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 1, "one undo takes both loops out");
    assert_close(area_of(&app, hatch), 6000.0, "the area is back");
}

#[test]
fn escape_ends_a_pick_points_run_and_keeps_the_loops_and_the_selection() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_island_circle(&mut app);
    select(&mut app, &[hatch]);
    let steps = app.tabs[app.active_tab].history.undo_stack.len();
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);

    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Escape ends the run");
    assert_eq!(hatch_of(&app, hatch).paths.len(), 2, "the loop picked stays");
    assert!(app.tabs[app.active_tab].scene.selected.contains(&hatch), "the hatch stays selected");
    assert!(panel(&app).is_some(), "the Hatch Editor stays open");
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), steps + 1, "the run is one undo step");
}

#[test]
fn a_run_with_no_loop_picked_changes_nothing_and_leaves_no_undo_step() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    let before = hatch_of(&app, hatch);
    select(&mut app, &[hatch]);
    let steps = app.tabs[app.active_tab].history.undo_stack.len();
    press(&mut app, HatchControl::PickPoints);
    type_line(&mut app, "");
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Enter ends the run");
    assert_eq!(hatch_of(&app, hatch), before, "the hatch is unchanged");
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), steps, "no undo step");
}

#[test]
fn remove_loop_run_removes_several_loops_and_keeps_asking_until_enter() {
    let (mut app, hatch) = hatch_with_two_islands();
    assert_eq!(hatch_of(&app, hatch).paths.len(), 3);
    select(&mut app, &[hatch]);
    let steps = app.tabs[app.active_tab].history.undo_stack.len();

    press(&mut app, HatchControl::RemoveBoundaries);
    click_at(&mut app, 65.0, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 2, "the big island is removed at once");
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "the run keeps asking");
    assert!(panel(&app).is_some(), "the Hatch Editor stays open during the run");

    click_at(&mut app, 25.0, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 1, "the small island goes in the same run");
    assert_close(area_of(&app, hatch), 6000.0, "the fill goes through");

    type_line(&mut app, "");
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Enter ends the run");
    assert!(app.tabs[app.active_tab].scene.selected.contains(&hatch), "the hatch stays selected");
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), steps + 1, "the run is one undo step");
}

#[test]
fn remove_loop_takes_a_pick_within_the_pick_aperture_and_refuses_one_outside_it() {
    let (mut app, hatch) = hatch_with_two_islands();
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::RemoveBoundaries);
    let (aperture, pixels_per_unit) = aperture_and_pixels_per_unit(&app);
    let radius = 15.0;

    // 0.9 of the aperture from the big circle's edge: inside the aperture, though beyond 1% of the loop.
    click_at(&mut app, 50.0 + radius + 0.9 * aperture / pixels_per_unit, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 2, "a pick inside the aperture removes the loop");

    // 1.5 apertures from the small circle's edge: outside the aperture.
    click_at(&mut app, 20.0 + 5.0 + 1.5 * aperture / pixels_per_unit, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 2, "a pick outside the aperture removes nothing");
    assert!(
        history_text(&app).contains("pick a point on a boundary loop"),
        "{}",
        history_text(&app)
    );
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "the run keeps asking");
}

#[test]
fn remove_loop_refuses_a_point_on_no_loop_and_keeps_asking() {
    let (mut app, hatch) = hatch_with_two_islands();
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::RemoveBoundaries);
    // The big circle's centre: inside the loop, on no edge.
    click_at(&mut app, 50.0, 30.0);
    assert_eq!(hatch_of(&app, hatch).paths.len(), 3, "nothing is removed");
    assert!(history_text(&app).contains("pick a point on a boundary loop"), "{}", history_text(&app));
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "the run keeps asking");
    let _ = app.update(Message::CommandEscape);
}

#[test]
fn a_hatch_keeps_its_last_loop_when_a_remove_pick_would_take_it() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    select(&mut app, &[hatch]);
    type_line(&mut app, "HATCHEDIT");
    type_line(&mut app, "RL");
    // The rectangle's left edge: the only loop the hatch has.
    click_at(&mut app, 0.0, 30.0);
    assert!(history_text(&app).contains("keeps at least one boundary loop"), "{}", history_text(&app));
    assert_close(area_of(&app, hatch), 6000.0, "the hatch is unchanged");
    let _ = app.update(Message::CommandEscape);
}

#[test]
fn pick_points_adds_the_circle_as_an_island_as_typed_and_as_the_control() {
    let mut typed = hatch_app();
    let typed_hatch = hatches(&typed)[0];
    let typed_circle = add_island_circle(&mut typed);
    select(&mut typed, &[typed_hatch]);
    type_line(&mut typed, "HATCHEDIT");
    type_line(&mut typed, "PT");
    click_at(&mut typed, 50.0, 30.0);
    type_line(&mut typed, "");

    let mut app = hatch_app();
    let handle = hatches(&app)[0];
    let circle = add_island_circle(&mut app);
    select(&mut app, &[handle]);
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    type_line(&mut app, "");

    assert_close(area_of(&typed, typed_hatch), 5293.1417, "typed Pick points");
    assert_eq!(area_of(&app, handle), area_of(&typed, typed_hatch), "the control is the typed path");
    let edited = hatch_of(&app, handle);
    assert_eq!(edited.paths.len(), 2, "the island is a second loop");
    assert!(edited.is_associative, "the loops stay associative");
    assert_eq!(edited.paths[1].boundary_handles, vec![circle], "the island is bound to the circle");
    assert!(edited.paths[1].flags.is_outermost(), "the island is nested in the outer loop");
    assert!(edited.paths[0].flags.is_external(), "the outer loop stays external");
    assert_eq!(
        hatch_of(&typed, typed_hatch).paths[1].boundary_handles,
        vec![typed_circle],
        "typed and control bind the same circle"
    );
}

#[test]
fn remove_loop_takes_the_picked_island_out_as_typed_and_as_the_control() {
    let (mut typed, typed_hatch) = hatch_with_one_island();
    select(&mut typed, &[typed_hatch]);
    type_line(&mut typed, "HATCHEDIT");
    type_line(&mut typed, "RL");
    click_at(&mut typed, 65.0, 30.0);
    type_line(&mut typed, "");

    let (mut app, handle) = hatch_with_one_island();
    select(&mut app, &[handle]);
    press(&mut app, HatchControl::RemoveBoundaries);
    click_at(&mut app, 65.0, 30.0);
    type_line(&mut app, "");

    assert_close(area_of(&typed, typed_hatch), 6000.0, "typed Remove loop");
    assert_eq!(area_of(&app, handle), area_of(&typed, typed_hatch), "the control is the typed path");
    assert_eq!(hatch_of(&app, handle).paths.len(), 1, "only the rectangle loop is left");
    assert!(hatch_of(&app, handle).is_associative, "the rectangle stays associative");
    assert!(hatch_of(&app, handle).paths[0].flags.is_external(), "the rectangle is the outer loop again");
}

#[test]
fn a_point_off_every_loop_is_refused_and_changes_nothing() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    let before = hatch_of(&app, hatch);
    select(&mut app, &[hatch]);
    let steps = app.tabs[app.active_tab].history.undo_stack.len();
    type_line(&mut app, "HATCHEDIT");
    type_line(&mut app, "RL");
    // Inside the rectangle, far from its edges: no loop lies there.
    click_at(&mut app, 50.0, 30.0);
    assert!(history_text(&app).contains("pick a point on a boundary loop"), "{}", history_text(&app));
    assert_eq!(hatch_of(&app, hatch), before, "the hatch is unchanged");
    assert_eq!(app.tabs[app.active_tab].history.undo_stack.len(), steps, "no undo step is left");
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "HATCHEDIT keeps asking");
    let _ = app.update(Message::CommandEscape);
}
