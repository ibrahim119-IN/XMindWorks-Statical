//! Table-driven undo for the modify commands. Each command runs on a fixed drawing, given the
//! answers a user gives, and one undo must put back the drawing it started from: its entities and
//! tables, compared as DXF text, and its selection. A command that changes nothing fails too, and
//! so does one still running after its answers, because an undo would then act on the command
//! rather than the drawing. `$HANDSEED` is not compared, since undo keeps the handles a command
//! allocated; whether undo restores it is printed, not asserted.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use crate::app::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::{Circle, Line, LwPolyline, LwVertex};
use codec::types::Vector3;
use codec::{DxfWriter, EntityType, Handle};
use glam::DVec3;

/// One answer a user gives a command: a point fed to the command, a click in the viewport (which
/// picks the object under the cursor, as TRIM and EXTEND pick), typed text, a pick on one of the
/// drawing's entities (by its index in the drawing), or Enter.
enum Step {
    At(f64, f64),
    Click(f64, f64),
    Typed(&'static str),
    Pick(usize, f64, f64),
    Enter,
    Escape,
}

/// A viewport click on the world point, as the viewport receives it: the cursor moves there, then
/// the button is pressed and released.
fn click(app: &mut OpenCADStudio, world: (f64, f64)) {
    let i = app.active_tab;
    let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
    let at = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(DVec3::new(world.0, world.1, 0.0), bounds)
        .expect("the point is on screen");
    let _ = app.update(crate::app::Message::ViewportMove(iced::Point::new(
        at.x, at.y,
    )));
    let _ = app.update(crate::app::Message::ViewportLeftPress);
    let _ = app.update(crate::app::Message::ViewportLeftRelease);
}

/// The first line where two DXF texts differ, so a failure does not print two whole drawings.
fn first_difference(before: &str, after: &str) -> String {
    let before_lines: Vec<&str> = before.lines().collect();
    let after_lines: Vec<&str> = after.lines().collect();
    match before_lines
        .iter()
        .zip(after_lines.iter())
        .position(|(old, new)| old != new)
    {
        Some(at) => format!(
            "line {} is {:?} before and {:?} after",
            at + 1,
            before_lines[at],
            after_lines[at]
        ),
        None => format!(
            "the drawing has {} lines before and {} after",
            before_lines.len(),
            after_lines.len()
        ),
    }
}

/// A new drawing with the given entities in order, and the entities at `selected` selected. The
/// `setup` commands run first, for settings the drawing keeps (FILLETRAD, CHAMFERA): the command
/// is then judged by what it changes, not by the setting it reads.
fn drawing(
    entities: Vec<EntityType>,
    selected: &[usize],
    setup: &[&str],
) -> (OpenCADStudio, Vec<Handle>) {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    for line in setup {
        succeeds(&mut app, |a| a.run_command_line(line));
    }
    let handles: Vec<Handle> = entities
        .into_iter()
        .map(|entity| app.tabs[i].scene.add_entity(entity))
        .collect();
    let picked: Vec<Handle> = selected.iter().map(|&index| handles[index]).collect();
    app.tabs[i].scene.select_entities(&picked);
    (app, handles)
}

/// The fixture the transform commands run on: a line and a circle, both selected.
fn selected_fixture() -> (OpenCADStudio, Vec<Handle>) {
    drawing(
        vec![line((0.0, 0.0), (40.0, 0.0)), circle((20.0, 30.0), 10.0)],
        &[0, 1],
        &[],
    )
}

fn line(from: (f64, f64), to: (f64, f64)) -> EntityType {
    EntityType::Line(Line::from_points(
        Vector3::new(from.0, from.1, 0.0),
        Vector3::new(to.0, to.1, 0.0),
    ))
}

fn circle(center: (f64, f64), radius: f64) -> EntityType {
    let mut circle = Circle::new();
    circle.center = Vector3::new(center.0, center.1, 0.0);
    circle.radius = radius;
    EntityType::Circle(circle)
}

fn polyline(points: &[(f64, f64)]) -> EntityType {
    let mut polyline = LwPolyline::new();
    for &(x, y) in points {
        polyline.add_vertex(LwVertex::from_coords(x, y));
    }
    EntityType::LwPolyline(polyline)
}

/// What one undo must restore: the drawing as DXF text, the selection, and the handle seed,
/// which is reported and not compared.
struct Snapshot {
    drawing: String,
    selection: Vec<u64>,
    handle_seed: Option<String>,
}

fn snapshot(app: &OpenCADStudio) -> Snapshot {
    let scene = &app.tabs[app.active_tab].scene;
    let text = String::from_utf8(
        DxfWriter::new(&scene.document)
            .write_to_vec()
            .expect("DXF save"),
    )
    .expect("DXF is text");
    let mut selection: Vec<u64> = scene
        .selected_entities()
        .into_iter()
        .map(|(handle, _)| handle.value())
        .collect();
    selection.sort_unstable();
    Snapshot {
        drawing: without_handle_seed(&text),
        selection,
        handle_seed: handle_seed(&text),
    }
}

/// The DXF text with its `$HANDSEED` value removed. The seed only moves forward: an undo keeps
/// the handles a command allocated, so the seed is not restored by design. Every entity, layer and
/// table is still compared.
fn without_handle_seed(text: &str) -> String {
    const KEY: &str = "$HANDSEED\r\n";
    let Some(start) = text.find(KEY) else {
        return text.to_string();
    };
    let from = start + KEY.len();
    let to = text[from..]
        .match_indices("\r\n")
        .nth(1)
        .map_or(text.len(), |(at, _)| from + at + 2);
    format!("{}{}", &text[..from], &text[to..])
}

/// The `$HANDSEED` value: the line after the variable's name is its group code, the next its value.
fn handle_seed(text: &str) -> Option<String> {
    const KEY: &str = "$HANDSEED\r\n";
    let start = text.find(KEY)? + KEY.len();
    text[start..].split("\r\n").nth(1).map(str::to_string)
}

fn undo_restores_the_document(
    command: &str,
    (mut app, handles): (OpenCADStudio, Vec<Handle>),
    steps: &[Step],
) {
    let before = snapshot(&app);
    succeeds(&mut app, |a| a.run_command_line(command));
    for step in steps {
        match step {
            Step::Click(x, y) => click(&mut app, (*x, *y)),
            Step::At(x, y) => {
                succeeds(&mut app, |a| a.feed_command(StepInput::Point(DVec3::new(*x, *y, 0.0))));
            }
            Step::Typed(text) => {
                succeeds(&mut app, |a| a.feed_command(StepInput::Text((*text).to_string())));
            }
            Step::Pick(index, x, y) => {
                succeeds(&mut app, |a| {
                    a.feed_command(StepInput::EntityPick(
                        handles[*index],
                        DVec3::new(*x, *y, 0.0),
                    ))
                });
            }
            Step::Enter => {
                succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
            }
            Step::Escape => {
                succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
            }
        }
    }
    let still_running = app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|active| active.prompt());
    assert!(
        still_running.is_none(),
        "{command} is still running after its answers at {:?}, so one undo would act on the command",
        still_running.unwrap_or_default()
    );
    let during = snapshot(&app);
    assert!(
        during.drawing != before.drawing,
        "{command} changed nothing: the test drove it wrong"
    );
    app.undo_active_tab();
    let after = snapshot(&app);
    assert!(
        after.drawing == before.drawing,
        "one undo restores the drawing before {command}: {}",
        first_difference(&before.drawing, &after.drawing)
    );
    assert!(
        after.selection == before.selection,
        "one undo restores the selection before {command}: {:?} before, {:?} after",
        before.selection,
        after.selection
    );
    eprintln!(
        "undo matrix {command}: one undo restored $HANDSEED: {}",
        after.handle_seed == before.handle_seed
    );
}

#[test]
fn each_transform_command_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "MOVE",
        selected_fixture(),
        &[Step::At(0.0, 0.0), Step::At(10.0, 5.0)],
    );
    undo_restores_the_document(
        "COPY",
        selected_fixture(),
        &[Step::At(0.0, 0.0), Step::At(5.0, 0.0), Step::Enter],
    );
    undo_restores_the_document(
        "ROTATE",
        selected_fixture(),
        &[Step::At(0.0, 0.0), Step::Typed("90")],
    );
    undo_restores_the_document(
        "SCALE",
        selected_fixture(),
        &[Step::At(0.0, 0.0), Step::Typed("2")],
    );
    undo_restores_the_document(
        "MIRROR",
        selected_fixture(),
        &[Step::At(0.0, 0.0), Step::At(0.0, 10.0), Step::Typed("N")],
    );
}

#[test]
fn trim_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "TRIM",
        drawing(
            vec![line((0.0, 0.0), (10.0, 0.0)), line((5.0, -5.0), (5.0, 5.0))],
            &[],
            &[],
        ),
        &[Step::Click(7.0, 0.0), Step::Enter],
    );
}

#[test]
fn extend_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "EXTEND",
        drawing(
            vec![
                line((0.0, 0.0), (5.0, 0.0)),
                line((10.0, -5.0), (10.0, 5.0)),
            ],
            &[],
            &[],
        ),
        &[Step::Click(4.0, 0.0), Step::Enter],
    );
}

#[test]
fn offset_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "OFFSET",
        drawing(vec![line((0.0, 0.0), (10.0, 0.0))], &[], &[]),
        &[
            Step::Typed("1"),
            Step::Pick(0, 5.0, 0.0),
            Step::At(5.0, 3.0),
            Step::Enter,
        ],
    );
}

#[test]
fn fillet_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "FILLET",
        drawing(
            vec![line((0.0, 0.0), (10.0, 0.0)), line((0.0, 0.0), (0.0, 10.0))],
            &[],
            &["SETVAR FILLETRAD 2"],
        ),
        &[Step::Pick(0, 5.0, 0.0), Step::Pick(1, 0.0, 5.0)],
    );
}

#[test]
fn chamfer_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "CHAMFER",
        drawing(
            vec![line((0.0, 0.0), (10.0, 0.0)), line((0.0, 0.0), (0.0, 10.0))],
            &[],
            &["SETVAR CHAMFERA 2", "SETVAR CHAMFERB 2"],
        ),
        &[Step::Pick(0, 5.0, 0.0), Step::Pick(1, 0.0, 5.0)],
    );
}

#[test]
fn arrayrect_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "ARRAYRECT",
        drawing(
            vec![line((0.0, 0.0), (10.0, 0.0)), circle((5.0, 5.0), 3.0)],
            &[0, 1],
            &[],
        ),
        &[Step::Enter],
    );
}

#[test]
fn arraypolar_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "ARRAYPOLAR",
        drawing(
            vec![line((0.0, 0.0), (10.0, 0.0)), circle((5.0, 5.0), 3.0)],
            &[0, 1],
            &[],
        ),
        &[Step::At(0.0, 0.0), Step::Enter],
    );
}

#[test]
fn arraypath_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "ARRAYPATH",
        drawing(
            vec![
                line((0.0, 0.0), (4.0, 0.0)),
                line((0.0, 20.0), (30.0, 20.0)),
            ],
            &[0],
            &[],
        ),
        &[Step::Pick(1, 15.0, 20.0), Step::Enter],
    );
}

#[test]
fn explode_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "EXPLODE",
        drawing(
            vec![polyline(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)])],
            &[0],
            &[],
        ),
        &[],
    );
}

#[test]
fn join_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "JOIN",
        drawing(
            vec![line((0.0, 0.0), (5.0, 0.0)), line((5.0, 0.0), (10.0, 0.0))],
            &[0, 1],
            &[],
        ),
        &[],
    );
}

#[test]
fn break_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "BREAK",
        drawing(vec![line((0.0, 0.0), (10.0, 0.0))], &[0], &[]),
        &[Step::At(4.0, 0.0), Step::At(6.0, 0.0)],
    );
}

#[test]
fn stretch_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "STRETCH",
        drawing(vec![line((0.0, 0.0), (10.0, 0.0))], &[], &[]),
        &[
            Step::Typed("CP"),
            Step::At(-1.0, -2.0),
            Step::At(5.0, -2.0),
            Step::At(5.0, 2.0),
            Step::At(-1.0, 2.0),
            // The first Enter closes the polygon; the second ends the object selection.
            Step::Enter,
            Step::Enter,
            Step::At(0.0, 0.0),
            Step::At(3.0, 0.0),
            // STRETCH asks for the next base point after a stretch; Escape ends it.
            Step::Escape,
        ],
    );
}

#[test]
fn lengthen_is_undone_to_the_drawing_it_started_from() {
    undo_restores_the_document(
        "LENGTHEN",
        drawing(vec![line((0.0, 0.0), (10.0, 0.0))], &[], &[]),
        &[
            Step::Typed("DE"),
            Step::Typed("2"),
            Step::Pick(0, 10.0, 0.0),
            Step::Enter,
        ],
    );
}
