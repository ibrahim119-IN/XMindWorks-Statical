//! AC3-C part 2: the element labels, their switch and their follow, through the commands.

use codec::entities::text::TextHorizontalAlignment;
use codec::entities::Text;
use codec::{CadDocument, EntityType, Handle};
use glam::{DVec2, DVec3};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::modules::structure::column::test_support;
use crate::structural::marks::{self, MarkKey, Marks};
use crate::structural::{ColumnState, PieceKind, StructKind, StructRecord};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.snapper.snap_enabled = false;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn doc(app: &OpenCADStudio) -> &CadDocument {
    &app.tabs[app.active_tab].scene.document
}

fn line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_owned()));
    let _ = app.update(Message::CommandSubmit);
}

fn command(app: &mut OpenCADStudio, name: &str) {
    let _ = app.run_command_line(name);
}

fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
    let _ = app.feed_command(StepInput::Point(DVec3::new(x, y, 0.0)));
}

fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entities(handles);
    app.tabs[i].properties.source_handles = handles.to_vec();
}

fn steps(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab].history.undo_stack.len()
}

fn has_message(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line
        .history
        .iter()
        .any(|entry| entry.text.contains(text))
}

fn prompt_of(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

/// The whole drawing by handle, for comparing a drawing before and after.
fn drawing(app: &OpenCADStudio) -> Vec<(Handle, EntityType)> {
    let mut entities = doc(app)
        .entities()
        .map(|entity| {
            (
                entity.common().handle,
                crate::structural::without_path_ids(entity.clone()),
            )
        })
        .collect::<Vec<_>>();
    entities.sort_by_key(|(handle, _)| handle.value());
    entities
}

/// `mark section` of each type in the catalogue, in stored order, in millimetres; empty with
/// no catalogue.
fn listing(app: &OpenCADStudio) -> Vec<String> {
    match marks::read(doc(app)).expect("the catalogue reads") {
        Some(catalogue) => catalogue
            .entries()
            .iter()
            .map(|entry| format!("{} {}x{}", entry.text(), entry.key.a_mm, entry.key.b_mm))
            .collect(),
        None => Vec::new(),
    }
}

fn column(app: &mut OpenCADStudio, width: f64, depth: f64, x: f64, y: f64) -> Handle {
    test_support::draw(
        app,
        width,
        depth,
        ColumnState::Continuous,
        DVec3::new(x, y, 0.0),
        0.0,
    )
}

fn beam(app: &mut OpenCADStudio, section: &str, from: &str, to: &str) -> Handle {
    let before = objects(app, is_beam);
    for text in ["BEAM", section, from, to, "", ""] {
        line(app, text);
    }
    objects(app, is_beam)
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("a new beam")
}

fn is_column(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Column { .. })
}

fn is_beam(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Beam { .. })
}

fn is_wall(kind: &StructKind) -> bool {
    matches!(kind, StructKind::Wall { .. })
}

/// Draws a wall of `thickness` cm from `from` to `to` with the WALL command, as typed.
fn wall(app: &mut OpenCADStudio, thickness: &str, from: &str, to: &str) -> Handle {
    let before = objects(app, is_wall);
    command(app, "WALL");
    for text in [thickness, from, to, "", ""] {
        line(app, text);
    }
    objects(app, is_wall)
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("a new wall")
}

fn objects(app: &OpenCADStudio, wanted: fn(&StructKind) -> bool) -> Vec<Handle> {
    doc(app)
        .model_space_entities()
        .filter_map(
            |entity| match StructRecord::from_xdata(&entity.common().extended_data) {
                Ok(Some(StructRecord::Object(ref kind))) if wanted(kind) => {
                    Some(entity.common().handle)
                }
                _ => None,
            },
        )
        .collect()
}

fn is_group(kind: &StructKind) -> bool {
    matches!(kind, StructKind::ColumnGroup)
}

/// STRLABELS On over `handles` selected: their labels, theirs alone (the drawing's switch is the
/// beams'). One step. Nothing stays selected, so the next STRLABELS is the drawing's.
fn label_these(app: &mut OpenCADStudio, handles: &[Handle]) {
    select(app, handles);
    command(app, "STRLABELS on");
    select(app, &[]);
}

/// STRLABELS On over every column, wall and column group of model space.
fn label_objects(app: &mut OpenCADStudio) {
    let mut chosen = objects(app, is_column);
    chosen.extend(objects(app, is_wall));
    chosen.extend(objects(app, is_group));
    if !chosen.is_empty() {
        label_these(app, &chosen);
    }
}

/// What labels a whole plan now: On for the beams, then On over every column, wall and group.
fn label_everything(app: &mut OpenCADStudio) {
    select(app, &[]);
    command(app, "STRLABELS on");
    label_objects(app);
}

/// Every label of the drawing: its handle, its element and its text.
fn all_labels(app: &OpenCADStudio) -> Vec<(Handle, Handle, Text)> {
    let mut found = doc(app)
        .model_space_entities()
        .filter_map(|entity| {
            match (
                StructRecord::from_xdata(&entity.common().extended_data),
                entity,
            ) {
                (
                    Ok(Some(StructRecord::Piece {
                        part: PieceKind::ColumnMark | PieceKind::BeamMark | PieceKind::WallMark,
                        parent,
                    })),
                    EntityType::Text(text),
                ) => Some((entity.common().handle, parent, text.clone())),
                _ => None,
            }
        })
        .collect::<Vec<_>>();
    found.sort_by_key(|(handle, _, _)| handle.value());
    found
}

/// The labels of one element.
fn labels(app: &OpenCADStudio, element: Handle) -> Vec<(Handle, Text)> {
    all_labels(app)
        .into_iter()
        .filter(|(_, parent, _)| *parent == element)
        .map(|(label, _, text)| (label, text))
        .collect()
}

/// The one label of `element`.
fn label(app: &OpenCADStudio, element: Handle) -> (Handle, Text) {
    let mut found = labels(app, element);
    assert_eq!(found.len(), 1, "the element has one label");
    found.remove(0)
}

fn near(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
}

/// What a column type's label says in millimetres: its mark and its smaller and larger side,
/// as `C1 (300X600)`, whichever way the column was drawn.
fn column_text(mark: &str, side_cm: f64, other_cm: f64) -> String {
    let (small, large) = (side_cm.min(other_cm), side_cm.max(other_cm));
    format!("{mark} ({:.0}X{:.0})", small * 10.0, large * 10.0)
}

/// Where a column's label starts, and that it reads horizontally.
fn assert_column_label_at(text: &Text, x: f64, y: f64) {
    near(text.insertion_point.x, x);
    near(text.insertion_point.y, y);
    near(text.rotation, 0.0);
    assert_eq!(text.horizontal_alignment, TextHorizontalAlignment::Left);
}

/// The upper right corner of a column's outline, with the 5 cm the label starts from it.
fn label_corner_of(app: &OpenCADStudio, column: Handle) -> (f64, f64) {
    let outline = test_support::outline(doc(app), column);
    let corner = outline
        .vertices
        .iter()
        .fold(None::<(f64, f64)>, |best, vertex| {
            let (x, y) = (vertex.location.x, vertex.location.y);
            match best {
                Some((bx, by))
                    if (bx + by > x + y + 1e-9) || ((bx + by - x - y).abs() <= 1e-9 && by >= y) =>
                {
                    Some((bx, by))
                }
                _ => Some((x, y)),
            }
        })
        .expect("the outline has corners");
    (corner.0 + 0.05, corner.1 + 0.05)
}

// ---------------------------------------------------------------------------------------------
// Numbers are given when an element is drawn, whether or not the labels are on.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_switch_is_off_by_default_and_a_drawn_column_is_numbered_but_not_labelled() {
    let mut app = fresh_app();
    assert!(!marks::labels_on(doc(&app)));
    assert!(marks::read(doc(&app)).unwrap().is_none());
    let object = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    assert_eq!(listing(&app), ["C1 400x400"]);
    assert!(!marks::labels_on(doc(&app)));
    assert!(all_labels(&app).is_empty());
    assert!(!crate::modules::structure::labels::label_style_is_ready(doc(&app)));
    assert!(labels(&app, object).is_empty());
}

#[test]
fn types_are_numbered_in_the_order_they_are_drawn_and_never_move() {
    let mut app = fresh_app();
    let count = steps(&app);
    let first = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    column(&mut app, 35.0, 35.0, 3.0, 0.0);
    assert_eq!(steps(&app), count + 2);
    // 40x40 was drawn first, so it is C1 though it is the larger.
    assert_eq!(listing(&app), ["C1 400x400", "C2 350x350"]);
    // A column of a known type adds nothing.
    column(&mut app, 40.0, 40.0, 6.0, 0.0);
    assert_eq!(listing(&app), ["C1 400x400", "C2 350x350"]);
    // Erasing the last element of a type frees no number.
    select(&mut app, &[first]);
    command(&mut app, "ERASE");
    column(&mut app, 30.0, 30.0, 9.0, 0.0);
    assert_eq!(listing(&app), ["C1 400x400", "C2 350x350", "C3 300x300"]);
    // Beams number by their own prefix, in the order drawn.
    beam(&mut app, "30x70", "0,5", "6,5");
    beam(&mut app, "25x60", "0,8", "6,8");
    assert_eq!(
        listing(&app),
        [
            "C1 400x400",
            "C2 350x350",
            "C3 300x300",
            "B1 300x700",
            "B2 250x600"
        ]
    );
    // None of it drew a label.
    assert!(all_labels(&app).is_empty());
    assert!(!marks::labels_on(doc(&app)));
}

#[test]
fn undoing_the_first_drawing_step_takes_the_catalogue_with_the_column() {
    let mut app = fresh_app();
    column(&mut app, 40.0, 40.0, 0.0, 0.0);
    assert_eq!(listing(&app), ["C1 400x400"]);
    command(&mut app, "U");
    assert!(objects(&app, is_column).is_empty());
    assert!(marks::read(doc(&app)).unwrap().is_none());
    command(&mut app, "MREDO 1");
    assert_eq!(objects(&app, is_column).len(), 1);
    assert_eq!(listing(&app), ["C1 400x400"]);
}

// ---------------------------------------------------------------------------------------------
// STRLABELS.
// ---------------------------------------------------------------------------------------------

/// Three columns and a beam drawn with the switch off, then the catalogue taken out, as a
/// drawing opened from a file with no catalogue is.
fn unnumbered_drawing(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
    let big = column(app, 30.0, 60.0, 0.0, 0.0);
    let small = column(app, 25.0, 25.0, 3.0, 0.0);
    let girder = beam(app, "30x70", "0,5", "6,5");
    let i = app.active_tab;
    marks::forget(&mut app.tabs[i].scene.document);
    assert!(marks::read(doc(app)).unwrap().is_none());
    (big, small, girder)
}

#[test]
fn strlabels_on_numbers_what_has_no_mark_smallest_first_and_labels_only_the_beams_in_one_step() {
    let mut app = fresh_app();
    let (big, small, girder) = unnumbered_drawing(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    assert!(marks::labels_on(doc(&app)));
    // The smaller section is C1 though the 30x60 was drawn first; every type has its number.
    assert_eq!(listing(&app), ["C1 250x250", "C2 300x600", "B1 300x700"]);
    // With nothing selected On is the beams' switch: no column is labelled.
    assert_eq!(all_labels(&app).len(), 1);
    assert!(labels(&app, big).is_empty() && labels(&app, small).is_empty());
    assert!(has_message(&app, "STRLABELS: beam labels on."));
    assert!(has_message(&app, "STRLABELS: 1 label written."));

    let (_, text) = label(&app, girder);
    assert_eq!(text.value, "B1 (300X700)");
    assert_eq!(text.style, "Beam Mark Text EN");
    near(text.height, 0.25);
    near(text.rotation, 0.0);
    assert_eq!(text.horizontal_alignment, TextHorizontalAlignment::Middle);
    let anchor = text.alignment_point.expect("a middle-aligned text has its point");
    near(anchor.x, 3.0);
    near(anchor.y, 5.0 + 0.15 + 1.0 * 0.25);
    assert_eq!(text.common.layer, "STR BEAM LABEL");

    // The style is Segoe UI, as the slab text style is bound.
    let style = doc(&app)
        .text_styles
        .get("Beam Mark Text EN")
        .expect("the label style");
    assert!(style.font_file.to_ascii_lowercase().contains("segoeui"));

    // One undo step takes the label, the numbers and the switch back.
    let after = drawing(&app);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    assert!(marks::read(doc(&app)).unwrap().is_none());
    command(&mut app, "MREDO 1");
    assert_eq!(drawing(&app), after);
    assert_eq!(listing(&app), ["C1 250x250", "C2 300x600", "B1 300x700"]);

    // The columns are labelled by selecting them and answering On: theirs alone, in one more step.
    let beam_text = label(&app, girder).1;
    select(&mut app, &[big, small]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(all_labels(&app).len(), 3);
    assert!(has_message(&app, "STRLABELS: labels on for 2 selected objects."));
    let (_, text) = label(&app, big);
    assert_eq!(text.value, column_text("C2", 30.0, 60.0));
    assert_column_label_at(&text, 0.20, 0.35);
    assert_eq!(text.style, "Beam Mark Text EN");
    near(text.height, 0.25);
    assert_eq!(text.common.layer, "STR COL LABEL");
    let (_, text) = label(&app, small);
    assert_eq!(text.value, column_text("C1", 25.0, 25.0));
    assert_column_label_at(&text, 3.0 + 0.125 + 0.05, 0.125 + 0.05);
    assert_eq!(text.common.layer, "STR COL LABEL");
    // The beam's label is as it was.
    assert_eq!(label(&app, girder).1, beam_text);
}

#[test]
fn strlabels_off_erases_the_beam_labels_alone_and_a_selection_erases_its_own_keeping_the_numbers()
{
    let mut app = fresh_app();
    let (big, small, _) = unnumbered_drawing(&mut app);
    label_everything(&mut app);
    assert_eq!(all_labels(&app).len(), 3);
    let labelled = drawing(&app);
    let numbers = listing(&app);
    // Off with nothing selected is the beams' switch: only the beam's label goes.
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(all_labels(&app).len(), 2);
    assert!(!labels(&app, big).is_empty() && !labels(&app, small).is_empty());
    assert!(!marks::labels_on(doc(&app)));
    assert_eq!(listing(&app), numbers);
    assert!(has_message(&app, "STRLABELS: beam labels off."));
    assert!(has_message(&app, "STRLABELS: 1 label erased."));
    command(&mut app, "U");
    assert_eq!(drawing(&app), labelled);
    assert!(marks::labels_on(doc(&app)));
    // Off over the two columns erases theirs alone; the beam's label and the switch stay.
    select(&mut app, &[big, small]);
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(all_labels(&app).len(), 1);
    assert!(marks::labels_on(doc(&app)));
    assert_eq!(listing(&app), numbers);
    assert!(has_message(&app, "STRLABELS: labels off for 2 selected objects."));
    assert!(has_message(&app, "STRLABELS: 2 labels erased."));
    // Off again over them has nothing to erase: it says so and makes no step.
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count);
    assert!(has_message(&app, "the selected objects have no labels"));
    command(&mut app, "U");
    assert_eq!(drawing(&app), labelled);
    // The beams' off, and off again with nothing left to erase, says so and makes no step.
    select(&mut app, &[]);
    command(&mut app, "STRLABELS off");
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count);
    assert!(has_message(&app, "the beam labels are already off"));
}

#[test]
fn strlabels_asks_with_a_help_line_and_enter_keeps_the_state() {
    let mut app = fresh_app();
    let object = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    select(&mut app, &[]);
    command(&mut app, "STRLABELS");
    assert_eq!(prompt_of(&app), "Labels [On/Off/Units/Select] <Off>:");
    assert!(has_message(
        &app,
        "returns to its place the next time its element changes"
    ));
    assert!(has_message(&app, "move it to another layer and lock that layer"));
    // A wrong word is refused and the prompt stays.
    line(&mut app, "o");
    assert_eq!(prompt_of(&app), "Labels [On/Off/Units/Select] <Off>:");
    assert!(all_labels(&app).is_empty());
    // The line keeps a refused entry for correction; a longer word replaces it.
    line(&mut app, "on");
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(marks::labels_on(doc(&app)));
    // Nothing selected: it is the beams' switch, and the column has no label.
    assert!(all_labels(&app).is_empty());
    // The default is now On; Enter keeps it and changes nothing.
    command(&mut app, "STRLABELS");
    assert_eq!(prompt_of(&app), "Labels [On/Off/Units/Select] <On>:");
    let before = drawing(&app);
    line(&mut app, "");
    assert!(marks::labels_on(doc(&app)));
    assert_eq!(drawing(&app), before);
    // With the column selected the prompt says so, and Enter labels it.
    select(&mut app, &[object]);
    command(&mut app, "STRLABELS");
    assert_eq!(
        prompt_of(&app),
        "Labels of 1 selected object [On/Off/Units/Select] <On>:"
    );
    line(&mut app, "");
    assert_eq!(labels(&app, object).len(), 1);
    // Every selected object labelled, Enter takes the labels off them.
    command(&mut app, "STRLABELS");
    assert_eq!(
        prompt_of(&app),
        "Labels of 1 selected object [On/Off/Units/Select] <Off>:"
    );
    line(&mut app, "");
    assert!(labels(&app, object).is_empty());
    assert!(marks::labels_on(doc(&app)));
}

// ---------------------------------------------------------------------------------------------
// The labels follow their elements.
// ---------------------------------------------------------------------------------------------

/// A drawing with one 30x60 column at the origin, labelled: a column's label is its own, and the
/// beams' switch stays off.
fn labelled_column() -> (OpenCADStudio, Handle) {
    let mut app = fresh_app();
    let object = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    label_these(&mut app, &[object]);
    assert_eq!(labels(&app, object).len(), 1);
    assert!(!marks::labels_on(doc(&app)));
    (app, object)
}

#[test]
fn a_column_drawn_with_the_beam_labels_on_has_no_label_until_it_is_selected_and_labelled() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    assert!(marks::labels_on(doc(&app)));
    let count = steps(&app);
    let object = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    assert_eq!(steps(&app), count + 1);
    assert!(labels(&app, object).is_empty());
    // A second column of the type is as bare.
    let second = column(&mut app, 30.0, 60.0, 4.0, 0.0);
    assert!(all_labels(&app).is_empty());
    // Selected and answered On, the one selected has its label in one step; the other has none.
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    let (_, text) = label(&app, object);
    assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    assert_column_label_at(&text, 0.20, 0.35);
    assert!(labels(&app, second).is_empty());
    assert_eq!(all_labels(&app).len(), 1);
    // Undoing takes the label away and leaves the column.
    command(&mut app, "U");
    assert!(all_labels(&app).is_empty());
    assert!(doc(&app).get_entity(object).is_some());
}

#[test]
fn moving_a_column_moves_its_label_and_keeps_its_handle_in_one_step() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    let before = drawing(&app);
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    let (moved, text) = label(&app, object);
    assert_eq!(moved, handle);
    assert_column_label_at(&text, 5.20, 3.35);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn erasing_a_column_erases_its_label_and_oops_brings_it_back() {
    let (mut app, object) = labelled_column();
    let (handle, text) = label(&app, object);
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "ERASE");
    assert_eq!(steps(&app), count + 1);
    assert!(doc(&app).get_entity(object).is_none());
    assert!(doc(&app).get_entity(handle).is_none());
    assert!(all_labels(&app).is_empty());
    command(&mut app, "OOPS");
    assert!(doc(&app).get_entity(object).is_some());
    let (back, again) = label(&app, object);
    assert_eq!(back, handle);
    assert_eq!(again.value, text.value);
}

#[test]
fn copying_a_column_with_its_label_gives_the_copy_its_own_label_and_a_bare_one_stays_bare() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    select(&mut app, &[object, handle]);
    let count = steps(&app);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 3.0);
    line(&mut app, "");
    assert_eq!(steps(&app), count + 1);
    let copy = objects(&app, is_column)
        .into_iter()
        .find(|handle| *handle != object)
        .expect("the copy");
    assert_eq!(all_labels(&app).len(), 2);
    let (_, text) = label(&app, copy);
    assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    assert_column_label_at(&text, 5.20, 3.35);
    // The original's label is where it was.
    assert_column_label_at(&label(&app, object).1, 0.20, 0.35);
    // A column that has no label is copied bare, whatever the beams' switch.
    select(&mut app, &[]);
    command(&mut app, "STRLABELS on");
    let bare = column(&mut app, 40.0, 40.0, 10.0, 10.0);
    select(&mut app, &[bare]);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 0.0);
    line(&mut app, "");
    assert_eq!(objects(&app, is_column).len(), 4);
    assert_eq!(all_labels(&app).len(), 2);
    // A labelled column copied without its label gives a copy without one: a label is the
    // object's own, and nothing writes one on an object that did not come with it.
    select(&mut app, &[object]);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 0.0, 8.0);
    line(&mut app, "");
    assert_eq!(objects(&app, is_column).len(), 5);
    assert_eq!(all_labels(&app).len(), 2);
}

#[test]
fn a_column_pasted_with_its_label_keeps_the_label_on_the_copy() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    select(&mut app, &[object, handle]);
    command(&mut app, "COPYCLIP");
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = objects(&app, is_column)
        .into_iter()
        .find(|handle| *handle != object)
        .expect("the pasted column");
    assert_eq!(all_labels(&app).len(), 2);
    let (copy, text) = label(&app, pasted);
    assert_ne!(copy, handle);
    assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    let (x, y) = label_corner_of(&app, pasted);
    assert_column_label_at(&text, x, y);
    assert_eq!(label(&app, object).1.value, column_text("C1", 30.0, 60.0));
}

/// Opens a second drawing, in metres, and makes it the active one.
fn another_drawing(app: &mut OpenCADStudio) {
    let id = 100 + app.tabs.len() as u64;
    app.tabs
        .push(crate::app::document::DocumentTab::new_drawing(id as _));
    let i = app.tabs.len() - 1;
    app.active_tab = i;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
}

/// Copies `element` with its label to the clipboard, from the active drawing.
fn copy_with_label(app: &mut OpenCADStudio, element: Handle) {
    let (handle, _) = label(app, element);
    select(app, &[element, handle]);
    command(app, "COPYCLIP");
}

/// The element of `wanted` kind the drawing has besides `known`.
fn other_than(app: &OpenCADStudio, wanted: fn(&StructKind) -> bool, known: &[Handle]) -> Handle {
    objects(app, wanted)
        .into_iter()
        .find(|handle| !known.contains(handle))
        .expect("the pasted element")
}

#[test]
fn a_column_pasted_with_its_label_into_another_drawing_takes_that_drawings_mark() {
    // Drawing A: C1 is 40x40. Drawing B: C1 is 30x30.
    let mut app = fresh_app();
    let source = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    label_these(&mut app, &[source]);
    assert_eq!(label(&app, source).1.value, column_text("C1", 40.0, 40.0));
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    let own = column(&mut app, 30.0, 30.0, 0.0, 0.0);
    label_these(&mut app, &[own]);
    assert_eq!(listing(&app), ["C1 300x300"]);
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = other_than(&app, is_column, &[own]);
    // The catalogue learned the 40x40 type, after the number B had; the label says B's number,
    // not A's.
    assert_eq!(listing(&app), ["C1 300x300", "C2 400x400"]);
    assert_eq!(all_labels(&app).len(), 2);
    let (_, text) = label(&app, pasted);
    assert_eq!(text.value, column_text("C2", 40.0, 40.0));
    let (x, y) = label_corner_of(&app, pasted);
    assert_column_label_at(&text, x, y);
    assert_eq!(label(&app, own).1.value, column_text("C1", 30.0, 30.0));
    // One undo takes the pasted column, its label and the number it was given.
    command(&mut app, "U");
    assert_eq!(listing(&app), ["C1 300x300"]);
    assert_eq!(all_labels(&app).len(), 1);
    // Drawing A is as it was.
    app.active_tab = 0;
    assert_eq!(listing(&app), ["C1 400x400"]);
    assert_eq!(label(&app, source).1.value, column_text("C1", 40.0, 40.0));
}

#[test]
fn a_column_pasted_into_a_drawing_that_knows_its_type_takes_that_drawings_number() {
    let mut app = fresh_app();
    let source = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    label_these(&mut app, &[source]);
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    let small = column(&mut app, 30.0, 30.0, 0.0, 0.0);
    let big = column(&mut app, 40.0, 40.0, 4.0, 0.0);
    label_these(&mut app, &[small, big]);
    assert_eq!(listing(&app), ["C1 300x300", "C2 400x400"]);
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = other_than(&app, is_column, &[small, big]);
    // The catalogue is not touched; the copy is B's C2, not the C1 it was labelled in A.
    assert_eq!(listing(&app), ["C1 300x300", "C2 400x400"]);
    assert_eq!(label(&app, pasted).1.value, column_text("C2", 40.0, 40.0));
    assert_eq!(label(&app, big).1.value, column_text("C2", 40.0, 40.0));
}

#[test]
fn a_beam_pasted_with_its_label_into_another_drawing_takes_that_drawings_mark() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let source = beam(&mut app, "30x70", "0,5", "6,5");
    assert_eq!(label(&app, source).1.value, "B1 (300X700)");
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    command(&mut app, "STRLABELS on");
    let own = beam(&mut app, "25x60", "0,5", "6,5");
    assert_eq!(label(&app, own).1.value, "B1 (250X600)");
    command(&mut app, "PASTECLIP");
    point(&mut app, 0.0, 8.0);
    let pasted = other_than(&app, is_beam, &[own]);
    assert_eq!(listing(&app), ["B1 250x600", "B2 300x700"]);
    assert_eq!(label(&app, pasted).1.value, "B2 (300X700)");
    assert_eq!(label(&app, own).1.value, "B1 (250X600)");
}

#[test]
fn a_column_pasted_with_its_label_into_a_drawing_with_the_beam_labels_off_keeps_the_label() {
    let mut app = fresh_app();
    let source = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    label_these(&mut app, &[source]);
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    let own = column(&mut app, 30.0, 30.0, 0.0, 0.0);
    assert!(!marks::labels_on(doc(&app)));
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = other_than(&app, is_column, &[own]);
    assert!(doc(&app).get_entity(pasted).is_some());
    // The switch is the beams': the pasted column keeps the label it came with, written with
    // this drawing's mark, and the column drawn here has none.
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(label(&app, pasted).1.value, column_text("C2", 40.0, 40.0));
    assert!(labels(&app, own).is_empty());
    assert_eq!(listing(&app), ["C1 300x300", "C2 400x400"]);
}

#[test]
fn a_column_group_keeps_its_labels_at_the_new_units_height_when_the_units_change() {
    let mut app = fresh_app();
    let positions = [(0.0, 0.0), (6.0, 0.0), (0.0, 4.0), (6.0, 4.0)];
    let columns = positions
        .iter()
        .map(|(x, y)| column(&mut app, 30.0, 60.0, *x, *y))
        .collect::<Vec<_>>();
    label_objects(&mut app);
    select(&mut app, &columns);
    command(&mut app, "COLGROUP");
    let plain = column(&mut app, 30.0, 60.0, 12.0, 0.0);
    label_these(&mut app, &[plain]);
    assert_eq!(all_labels(&app).len(), 5);
    let before = drawing(&app);
    let count = steps(&app);
    let i = app.active_tab;
    app.change_structural_drawing_units(i, 4)
        .expect("the units change");
    assert_eq!(steps(&app), count + 1);
    // Every label, the group's included, is 250 mm high and starts 50 mm from its corner: the
    // geometry keeps its numbers, so the 300 x 600 mm member at (6, 0) has its upper right
    // corner at (156, 300).
    let found = all_labels(&app);
    assert_eq!(found.len(), 5);
    for (_, _, text) in &found {
        near(text.height, 250.0);
        assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    }
    let group = found
        .iter()
        .map(|(_, parent, _)| *parent)
        .find(|parent| *parent != plain)
        .expect("the group's labels");
    let mut starts = labels(&app, group)
        .iter()
        .map(|(_, text)| {
            (
                (text.insertion_point.x * 100.0).round() as i64,
                (text.insertion_point.y * 100.0).round() as i64,
            )
        })
        .collect::<Vec<_>>();
    starts.sort();
    assert_eq!(
        starts,
        [(20000, 35000), (20000, 35400), (20600, 35000), (20600, 35400)]
    );
    assert_column_label_at(&label(&app, plain).1, 212.0, 350.0);
    // One undo takes the whole units change back, the labels' height with it.
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_rotated_column_has_its_label_horizontal_at_its_upper_right_corner() {
    let mut app = fresh_app();
    for angle in [90.0, 30.0, 45.0, 135.0, 200.0] {
        let object = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(angle / 10.0, 0.0, 0.0),
            angle,
        );
        label_these(&mut app, &[object]);
        let (x, y) = label_corner_of(&app, object);
        let (_, text) = label(&app, object);
        assert_column_label_at(&text, x, y);
        assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    }
}

#[test]
fn a_mirrored_column_has_its_label_at_the_corner_of_its_mirrored_outline() {
    let mut app = fresh_app();
    let object = test_support::draw(
        &mut app,
        30.0,
        60.0,
        ColumnState::Continuous,
        DVec3::new(2.0, 1.0, 0.0),
        30.0,
    );
    label_these(&mut app, &[object]);
    let (label_handle, _) = label(&app, object);
    select(&mut app, &[object, label_handle]);
    for text in ["MIRROR", "10,0", "10,1", "N"] {
        line(&mut app, text);
    }
    let mirrored = objects(&app, is_column)
        .into_iter()
        .find(|handle| *handle != object)
        .expect("the mirrored column");
    let (x, y) = label_corner_of(&app, mirrored);
    let (_, text) = label(&app, mirrored);
    assert_column_label_at(&text, x, y);
    // The source keeps its own.
    let (x, y) = label_corner_of(&app, object);
    assert_column_label_at(&label(&app, object).1, x, y);
}

#[test]
fn changing_a_columns_section_rewrites_its_label_with_the_new_mark_in_one_step() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    select(&mut app, &[object]);
    let count = steps(&app);
    let _ = app.update(Message::PropGeomInput {
        field: "struct_width",
        value: "40".to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit("struct_width"));
    assert_eq!(steps(&app), count + 1);
    // 40x60 is a new type: C2, and its upper right corner is 5 cm further out.
    assert_eq!(listing(&app), ["C1 300x600", "C2 400x600"]);
    let (kept, text) = label(&app, object);
    assert_eq!(kept, handle);
    assert_eq!(text.value, column_text("C2", 40.0, 60.0));
    assert_column_label_at(&text, 0.25, 0.35);
    command(&mut app, "U");
    assert_eq!(label(&app, object).1.value, column_text("C1", 30.0, 60.0));
    assert_eq!(listing(&app), ["C1 300x600"]);
}

#[test]
fn a_beam_has_its_label_in_the_middle_and_it_follows_a_move_and_an_erase() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let girder = beam(&mut app, "30x70", "0,0", "6,0");
    let (handle, text) = label(&app, girder);
    assert_eq!(text.value, "B1 (300X700)");
    let anchor = text.alignment_point.expect("a middle-aligned text has its point");
    near(anchor.x, 3.0);
    near(anchor.y, 0.4);
    // A second beam of the section shares the mark.
    let other = beam(&mut app, "30x70", "0,4", "6,4");
    assert_eq!(label(&app, other).1.value, "B1 (300X700)");

    select(&mut app, &[girder]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 0.0, 2.0);
    assert_eq!(steps(&app), count + 1);
    let (moved, text) = label(&app, girder);
    assert_eq!(moved, handle);
    near(text.alignment_point.unwrap().y, 2.4);
    select(&mut app, &[girder]);
    command(&mut app, "ERASE");
    assert!(labels(&app, girder).is_empty());
    assert_eq!(all_labels(&app).len(), 1);
}

#[test]
fn a_vertical_beam_reads_upward_on_the_left_of_its_direction() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let girder = beam(&mut app, "30x70", "0,0", "0,6");
    let (_, text) = label(&app, girder);
    near(text.rotation, std::f64::consts::FRAC_PI_2);
    let anchor = text.alignment_point.unwrap();
    near(anchor.x, -0.4);
    near(anchor.y, 3.0);
    // Drawn downward it still reads upward, on the same side.
    let girder = beam(&mut app, "30x70", "4,6", "4,0");
    let (_, text) = label(&app, girder);
    near(text.rotation, std::f64::consts::FRAC_PI_2);
    let anchor = text.alignment_point.unwrap();
    near(anchor.x, 4.0 - 0.4);
    near(anchor.y, 3.0);
}

#[test]
fn grouping_columns_gives_one_label_per_member_on_the_group() {
    let mut app = fresh_app();
    let positions = [(0.0, 0.0), (6.0, 0.0), (0.0, 4.0), (6.0, 4.0)];
    let columns = positions
        .iter()
        .map(|(x, y)| column(&mut app, 30.0, 60.0, *x, *y))
        .collect::<Vec<_>>();
    label_objects(&mut app);
    assert_eq!(all_labels(&app).len(), 4);
    select(&mut app, &columns);
    let count = steps(&app);
    command(&mut app, "COLGROUP");
    assert_eq!(steps(&app), count + 1);
    assert!(objects(&app, is_column).is_empty());
    let groups = objects(&app, is_group);
    assert_eq!(groups.len(), 1);
    // One label per member, on the group, at the member's upper right corner.
    let found = all_labels(&app);
    assert_eq!(found.len(), 4);
    for (_, parent, text) in &found {
        assert_eq!(*parent, groups[0]);
        assert_eq!(text.value, column_text("C1", 30.0, 60.0));
    }
    let mut starts = found
        .iter()
        .map(|(_, _, text)| {
            (
                (text.insertion_point.x * 100.0).round() as i64,
                (text.insertion_point.y * 100.0).round() as i64,
            )
        })
        .collect::<Vec<_>>();
    starts.sort();
    assert_eq!(starts, [(20, 35), (20, 435), (620, 35), (620, 435)]);
    // Undoing the grouping brings the columns' own labels back.
    command(&mut app, "U");
    assert_eq!(objects(&app, is_column).len(), 4);
    assert_eq!(all_labels(&app).len(), 4);
    for column in objects(&app, is_column) {
        assert_eq!(labels(&app, column).len(), 1);
    }
}

// ---------------------------------------------------------------------------------------------
// STRLABELS units: the unit the labels write a section in, for the whole drawing.
// ---------------------------------------------------------------------------------------------

/// A drawing with the beams' labels on and, in the order drawn, a 30x60 column (labelled), a
/// 30x70 beam and a 25x60 beam; it starts in millimetres.
fn labelled_beams() -> (OpenCADStudio, Handle, Handle, Handle) {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let girder = beam(&mut app, "30x70", "0,5", "6,5");
    let joist = beam(&mut app, "25x60", "0,8", "6,8");
    label_these(&mut app, &[post]);
    (app, post, girder, joist)
}

fn unit_of(app: &OpenCADStudio) -> marks::LabelUnit {
    marks::label_unit(doc(app))
}

#[test]
fn the_labels_are_written_in_millimetres_with_a_capital_x_until_the_unit_is_chosen() {
    let (mut app, post, girder, joist) = labelled_beams();
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
    assert_eq!(label(&app, post).1.value, column_text("C1", 30.0, 60.0));
    assert_eq!(label(&app, girder).1.value, "B1 (300X700)");
    assert_eq!(label(&app, joist).1.value, "B2 (250X600)");
    // The record has no code 72 until a unit other than the default is chosen.
    let record = |app: &OpenCADStudio| {
        marks::read(doc(app))
            .unwrap()
            .expect("the catalogue")
            .xrecord_json()
            .unwrap()["entries"]
            .clone()
    };
    assert!(record(&app)
        .as_array()
        .unwrap()
        .iter()
        .all(|entry| entry["code"] != 72));
    command(&mut app, "STRLABELS units cm");
    assert!(record(&app)
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == &serde_json::json!({"code": 72, "i16": 1})));
}

#[test]
fn strlabels_units_rewrites_every_label_of_the_drawing_in_one_undo_step() {
    let (mut app, post, girder, joist) = labelled_beams();
    let millimetres = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS units cm");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    assert_eq!(label(&app, girder).1.value, "B1 (30X70)");
    assert_eq!(label(&app, joist).1.value, "B2 (25X60)");
    assert_eq!(label(&app, post).1.value, "C1 (30X60)");
    assert!(has_message(&app, "STRLABELS: label units cm."));
    assert!(has_message(&app, "STRLABELS: 3 labels written."));
    // Nothing but the text of the three labels changed.
    let centimetres = drawing(&app);
    assert_eq!(centimetres.len(), millimetres.len());
    let changed = centimetres
        .iter()
        .zip(&millimetres)
        .filter(|(after, before)| after != before)
        .count();
    assert_eq!(changed, 3);
    // The types and their numbers are the same.
    assert_eq!(listing(&app), ["C1 300x600", "B1 300x700", "B2 250x600"]);

    // Metres, then back to millimetres: one step each.
    command(&mut app, "STRLABELS units m");
    assert_eq!(steps(&app), count + 2);
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    assert_eq!(label(&app, girder).1.value, "B1 (0.30X0.70)");
    assert_eq!(label(&app, joist).1.value, "B2 (0.25X0.60)");
    assert_eq!(label(&app, post).1.value, "C1 (0.30X0.60)");
    command(&mut app, "STRLABELS units mm");
    assert_eq!(steps(&app), count + 3);
    assert_eq!(drawing(&app), millimetres);
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);

    // Each undo takes one change of unit back, the labels and the choice together.
    command(&mut app, "U");
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    assert_eq!(label(&app, girder).1.value, "B1 (0.30X0.70)");
    command(&mut app, "U");
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    assert_eq!(drawing(&app), centimetres);
    command(&mut app, "U");
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
    assert_eq!(drawing(&app), millimetres);
    command(&mut app, "MREDO 1");
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    assert_eq!(drawing(&app), centimetres);
}

#[test]
fn a_section_with_a_decimal_keeps_it_in_the_unit_that_needs_it() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let slim = beam(&mut app, "22.5x60", "0,5", "6,5");
    assert_eq!(label(&app, slim).1.value, "B1 (225X600)");
    command(&mut app, "STRLABELS units cm");
    assert_eq!(label(&app, slim).1.value, "B1 (22.5X60)");
    command(&mut app, "STRLABELS units m");
    assert_eq!(label(&app, slim).1.value, "B1 (0.225X0.60)");
}

#[test]
fn strlabels_units_with_the_labels_off_only_stores_the_choice_for_when_they_are_on() {
    let mut app = fresh_app();
    let (_, _, girder) = unnumbered_drawing(&mut app);
    // The drawing has no catalogue and the labels are off.
    assert!(marks::read(doc(&app)).unwrap().is_none());
    let entities = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS units m");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(drawing(&app), entities);
    assert!(all_labels(&app).is_empty());
    assert!(!marks::labels_on(doc(&app)));
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    assert!(listing(&app).is_empty());
    assert!(has_message(&app, "STRLABELS: label units m."));
    assert!(!has_message(&app, "labels written"));
    // Switched on, the labels take the stored unit (the 25x25 column is C1, smallest first).
    command(&mut app, "STRLABELS on");
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    assert_eq!(label(&app, girder).1.value, "B1 (0.30X0.70)");
    assert_eq!(listing(&app), ["C1 250x250", "C2 300x600", "B1 300x700"]);
    // One undo takes the labels back and leaves the stored choice.
    command(&mut app, "U");
    assert!(all_labels(&app).is_empty());
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    command(&mut app, "U");
    assert!(marks::read(doc(&app)).unwrap().is_none());
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
}

#[test]
fn the_unit_already_chosen_with_every_label_right_makes_no_step() {
    let (mut app, _, girder, _) = labelled_beams();
    let count = steps(&app);
    let before = drawing(&app);
    command(&mut app, "STRLABELS units mm");
    assert_eq!(steps(&app), count);
    assert_eq!(drawing(&app), before);
    command(&mut app, "STRLABELS units cm");
    assert_eq!(steps(&app), count + 1);
    command(&mut app, "STRLABELS units cm");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(label(&app, girder).1.value, "B1 (30X70)");
}

#[test]
fn the_unit_already_chosen_with_the_labels_off_says_so_and_makes_no_step() {
    let mut app = fresh_app();
    column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let count = steps(&app);
    let before = drawing(&app);
    command(&mut app, "STRLABELS units mm");
    assert_eq!(steps(&app), count);
    assert_eq!(drawing(&app), before);
    assert!(has_message(&app, "STRLABELS: the label units are already mm."));
    command(&mut app, "STRLABELS units cm");
    assert_eq!(steps(&app), count + 1);
    command(&mut app, "STRLABELS units cm");
    assert_eq!(steps(&app), count + 1);
    assert!(has_message(&app, "STRLABELS: the label units are already cm."));
}

#[test]
fn a_word_that_is_no_unit_is_refused_and_changes_nothing() {
    let (mut app, _, girder, _) = labelled_beams();
    let count = steps(&app);
    let before = drawing(&app);
    let seen = |app: &OpenCADStudio, text: &str| {
        app.command_line
            .history
            .iter()
            .filter(|entry| entry.text.contains(text))
            .count()
    };
    // Typed on one line, the words answer the prompts in turn: the word that is no unit is refused
    // by the prompt, and the closing Enter keeps the unit the drawing is in.
    for text in ["STRLABELS units km", "STRLABELS units 5"] {
        let refused = seen(&app, "Choose mm, cm or m.");
        command(&mut app, text);
        assert_eq!(seen(&app, "Choose mm, cm or m."), refused + 1, "{text}");
        assert!(app.tabs[app.active_tab].active_cmd.is_none(), "{text}");
    }
    // Dispatched whole, as the prompt hands it to the app, the app refuses the word itself.
    for text in [
        "STRLABELS_APPLY units",
        "STRLABELS_APPLY units km",
        "STRLABELS_APPLY units 5",
    ] {
        let refused = seen(&app, "STRLABELS: choose mm, cm or m for the label units.");
        let _ = app.dispatch_command(text);
        assert_eq!(
            seen(&app, "STRLABELS: choose mm, cm or m for the label units."),
            refused + 1,
            "{text}"
        );
        assert!(app.tabs[app.active_tab].active_cmd.is_none(), "{text}");
    }
    assert_eq!(steps(&app), count);
    assert_eq!(drawing(&app), before);
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
    assert_eq!(label(&app, girder).1.value, "B1 (300X700)");
}

#[test]
fn strlabels_asks_units_after_the_switch_prompt_and_enter_keeps_the_unit() {
    let (mut app, _, girder, _) = labelled_beams();
    command(&mut app, "STRLABELS");
    assert_eq!(prompt_of(&app), "Labels [On/Off/Units/Select] <On>:");
    line(&mut app, "units");
    assert_eq!(prompt_of(&app), "Label units [mm/cm/m] <mm>:");
    // A wrong word is refused and the prompt stays.
    line(&mut app, "feet");
    assert_eq!(prompt_of(&app), "Label units [mm/cm/m] <mm>:");
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
    line(&mut app, "cm");
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    assert_eq!(label(&app, girder).1.value, "B1 (30X70)");
    // The default of the next question is the unit the drawing is in; Enter keeps it.
    command(&mut app, "STRLABELS");
    line(&mut app, "u");
    assert_eq!(prompt_of(&app), "Label units [mm/cm/m] <cm>:");
    let count = steps(&app);
    line(&mut app, "");
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(steps(&app), count);
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    // Typed on one line, `units` answers the first prompt and the closing Enter keeps the unit.
    let count = steps(&app);
    command(&mut app, "STRLABELS units");
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(steps(&app), count);
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    // `STRLABELS units` dispatched whole (a script, a button) goes straight to the unit question.
    let _ = app.dispatch_command("STRLABELS units");
    assert_eq!(prompt_of(&app), "Label units [mm/cm/m] <cm>:");
    line(&mut app, "m");
    assert_eq!(unit_of(&app), marks::LabelUnit::Metres);
    assert_eq!(label(&app, girder).1.value, "B1 (0.30X0.70)");
}

#[test]
fn what_is_drawn_or_renumbered_after_the_unit_is_chosen_is_written_in_it() {
    let (mut app, _, girder, joist) = labelled_beams();
    command(&mut app, "STRLABELS units cm");
    // A beam drawn now is labelled in centimetres in the step that draws it.
    let count = steps(&app);
    let slim = beam(&mut app, "20x50", "0,11", "6,11");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(label(&app, slim).1.value, "B3 (20X50)");
    // STRNUMBER numbers smallest first and writes the new numbers in the same unit.
    for text in ["STRNUMBER", "Beams", "Ascending"] {
        line(&mut app, text);
    }
    assert_eq!(unit_of(&app), marks::LabelUnit::Centimetres);
    assert_eq!(label(&app, slim).1.value, "B1 (20X50)");
    assert_eq!(label(&app, joist).1.value, "B2 (25X60)");
    assert_eq!(label(&app, girder).1.value, "B3 (30X70)");
}

#[test]
fn an_unreadable_catalogue_refuses_a_change_of_unit_by_name() {
    let mut app = fresh_app();
    column(&mut app, 40.0, 40.0, 0.0, 0.0);
    let i = app.active_tab;
    marks::spoil(&mut app.tabs[i].scene.document);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS units cm");
    assert!(has_message(&app, "The mark catalogue"));
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&app), count);
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
}

// ---------------------------------------------------------------------------------------------
// STRNUMBER and the labels.
// ---------------------------------------------------------------------------------------------

#[test]
fn strnumber_refreshes_the_labels_in_the_same_step_when_they_are_on() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let first = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    let second = column(&mut app, 35.0, 35.0, 3.0, 0.0);
    label_these(&mut app, &[first, second]);
    assert_eq!(label(&app, first).1.value, column_text("C1", 40.0, 40.0));
    assert_eq!(label(&app, second).1.value, column_text("C2", 35.0, 35.0));
    let before = drawing(&app);
    let count = steps(&app);
    for text in ["STRNUMBER", "All", "Ascending"] {
        line(&mut app, text);
    }
    assert_eq!(steps(&app), count + 1);
    // Smallest first: the 35x35 is now C1.
    assert_eq!(listing(&app), ["C1 350x350", "C2 400x400"]);
    assert_eq!(label(&app, first).1.value, column_text("C2", 40.0, 40.0));
    assert_eq!(label(&app, second).1.value, column_text("C1", 35.0, 35.0));
    assert!(has_message(&app, "STRNUMBER: 2 types numbered."));
    assert!(has_message(&app, "STRNUMBER: 2 labels written."));
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    assert_eq!(listing(&app), ["C1 400x400", "C2 350x350"]);
}

#[test]
fn strnumber_with_the_labels_off_touches_no_element() {
    let mut app = fresh_app();
    column(&mut app, 40.0, 40.0, 0.0, 0.0);
    column(&mut app, 35.0, 35.0, 3.0, 0.0);
    let entities = drawing(&app);
    // `Both`, the word from before walls had a mark, still numbers everything.
    for text in ["STRNUMBER", "Both", "Ascending"] {
        line(&mut app, text);
    }
    assert_eq!(listing(&app), ["C1 350x350", "C2 400x400"]);
    assert_eq!(drawing(&app), entities);
    assert!(all_labels(&app).is_empty());
}

// ---------------------------------------------------------------------------------------------
// A label moved by hand, and a label a lock holds.
// ---------------------------------------------------------------------------------------------

/// Moves the label's text by hand, as an engineer dragging it would.
fn drag_label(app: &mut OpenCADStudio, label: Handle, dx: f64, dy: f64) {
    let i = app.active_tab;
    let Some(EntityType::Text(text)) = app.tabs[i].scene.document.get_entity_mut(label) else {
        panic!("the label is a text");
    };
    text.insertion_point.x += dx;
    text.insertion_point.y += dy;
}

#[test]
fn a_label_moved_by_hand_returns_to_its_place_when_its_element_next_changes() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    drag_label(&mut app, handle, 1.0, 1.0);
    assert_column_label_at(&label(&app, object).1, 1.20, 1.35);
    // An edit of another element does not touch it.
    column(&mut app, 40.0, 40.0, 8.0, 0.0);
    assert_column_label_at(&label(&app, object).1, 1.20, 1.35);
    // The next edit of its own element writes it again where the element wants it.
    select(&mut app, &[object]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 2.0, 0.0);
    let (kept, text) = label(&app, object);
    assert_eq!(kept, handle);
    assert_column_label_at(&text, 2.20, 0.35);
}

#[test]
fn a_label_moved_to_another_layer_that_is_locked_is_left_as_it_is() {
    let (mut app, object) = labelled_column();
    let (handle, _) = label(&app, object);
    let i = app.active_tab;
    {
        let document = &mut app.tabs[i].scene.document;
        let mut keep = codec::tables::Layer::new("KEEP");
        keep.lock();
        document.layers.add(keep).expect("the layer is added");
        let Some(EntityType::Text(text)) = document.get_entity_mut(handle) else {
            panic!("the label is a text");
        };
        text.common.layer = "KEEP".to_owned();
        text.insertion_point.x += 1.0;
    }
    select(&mut app, &[object]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 2.0, 0.0);
    // The column moved; its held label stayed, and no second one was drawn.
    assert_eq!(all_labels(&app).len(), 1);
    let (kept, text) = label(&app, object);
    assert_eq!(kept, handle);
    assert_eq!(text.common.layer, "KEEP");
    near(text.insertion_point.x, 1.20);
    near(text.insertion_point.y, 0.35);
}

#[test]
fn a_label_on_its_own_locked_layer_is_still_written_with_its_element() {
    let (mut app, object) = labelled_column();
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .layers
        .get_mut("STR COL LABEL")
        .unwrap()
        .lock();
    select(&mut app, &[object]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 2.0, 0.0);
    assert_column_label_at(&label(&app, object).1, 2.20, 0.35);
}

/// A drawing with two labelled columns, C1 = 40x40 and C2 = 35x35, the 40x40's label moved to a
/// locked layer of the engineer's own.
fn held_label_drawing() -> (OpenCADStudio, Handle, Handle) {
    let mut app = fresh_app();
    let first = column(&mut app, 40.0, 40.0, 0.0, 0.0);
    let second = column(&mut app, 35.0, 35.0, 3.0, 0.0);
    label_these(&mut app, &[first, second]);
    let (handle, _) = label(&app, first);
    let i = app.active_tab;
    let document = &mut app.tabs[i].scene.document;
    let mut keep = codec::tables::Layer::new("KEEP");
    keep.lock();
    document.layers.add(keep).expect("the layer is added");
    let Some(EntityType::Text(text)) = document.get_entity_mut(handle) else {
        panic!("the label is a text");
    };
    text.common.layer = "KEEP".to_owned();
    (app, first, second)
}

#[test]
fn strnumber_tells_when_a_held_label_is_left_showing_the_old_mark() {
    let (mut app, first, second) = held_label_drawing();
    for text in ["STRNUMBER", "All", "Ascending"] {
        line(&mut app, text);
    }
    assert_eq!(listing(&app), ["C1 350x350", "C2 400x400"]);
    // The held label still reads C1 beside the 40x40 column, which is C2 now.
    assert_eq!(label(&app, first).1.value, column_text("C1", 40.0, 40.0));
    assert_eq!(label(&app, second).1.value, column_text("C1", 35.0, 35.0));
    assert!(has_message(
        &app,
        crate::modules::structure::labels::HELD_LABEL_NOTICE
    ));
}

#[test]
fn a_held_label_that_still_reads_right_is_not_reported() {
    let (mut app, first, _) = held_label_drawing();
    select(&mut app, &[first]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 2.0, 0.0);
    assert!(!has_message(
        &app,
        crate::modules::structure::labels::HELD_LABEL_NOTICE
    ));
}

// ---------------------------------------------------------------------------------------------
// An unreadable catalogue.
// ---------------------------------------------------------------------------------------------

#[test]
fn an_unreadable_catalogue_is_told_and_the_column_is_still_drawn() {
    let mut app = fresh_app();
    column(&mut app, 40.0, 40.0, 0.0, 0.0);
    let i = app.active_tab;
    marks::spoil(&mut app.tabs[i].scene.document);
    let second = column(&mut app, 35.0, 35.0, 3.0, 0.0);
    assert!(doc(&app).get_entity(second).is_some());
    assert!(has_message(&app, "The mark catalogue"));
    assert!(all_labels(&app).is_empty());
    // STRLABELS refuses to switch on over a catalogue it cannot read.
    let before = drawing(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(drawing(&app), before);
    assert!(!marks::labels_on(doc(&app)));
}

// ---------------------------------------------------------------------------------------------
// Walls: the mark and the thickness, "W1 (250)", on the right of the reading direction.
// ---------------------------------------------------------------------------------------------

/// A wall label: a middle-aligned text of the wall label layer, in the label style.
fn assert_wall_label_at(text: &Text, x: f64, y: f64, rotation: f64) {
    assert_eq!(text.horizontal_alignment, TextHorizontalAlignment::Middle);
    let anchor = text
        .alignment_point
        .expect("a middle-aligned text has its point");
    near(anchor.x, x);
    near(anchor.y, y);
    near(text.rotation, rotation);
    assert_eq!(text.style, "Beam Mark Text EN");
    near(text.height, 0.25);
    assert_eq!(text.common.layer, "STR WALL LABEL");
}

/// The corners of the wall's centreline, as the drawing holds them.
fn wall_corners(app: &OpenCADStudio, wall: Handle) -> Vec<(f64, f64)> {
    let Some(EntityType::LwPolyline(polyline)) = doc(app).get_entity(wall) else {
        panic!("the wall is a polyline");
    };
    polyline
        .vertices
        .iter()
        .map(|vertex| (vertex.location.x, vertex.location.y))
        .collect()
}

#[test]
fn a_wall_drawn_has_no_label_until_it_is_selected_and_labelled_in_one_step() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let count = steps(&app);
    let object = wall(&mut app, "25", "0,0", "6,0");
    assert_eq!(steps(&app), count + 1);
    // The beams' switch does not label a wall; its type is numbered all the same.
    assert!(labels(&app, object).is_empty());
    assert_eq!(listing(&app), ["W1 250x0"]);
    assert!(all_labels(&app).is_empty());
    let before = drawing(&app);
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    let (handle, text) = label(&app, object);
    assert_eq!(text.value, "W1 (250)");
    // Below a wall read left to right: half its 25 cm and 25 cm of text height.
    assert_wall_label_at(&text, 3.0, -0.375, 0.0);
    assert_eq!(
        StructRecord::from_xdata(&text.common.extended_data),
        Ok(Some(StructRecord::Piece {
            part: PieceKind::WallMark,
            parent: object
        }))
    );
    assert_eq!(listing(&app), ["W1 250x0"]);
    assert_eq!(all_labels(&app).len(), 1);
    assert!(doc(&app).layers.contains("STR WALL LABEL"));
    // One undo takes the label and leaves the wall and its number.
    command(&mut app, "U");
    assert!(doc(&app).get_entity(object).is_some());
    assert!(doc(&app).get_entity(handle).is_none());
    assert!(all_labels(&app).is_empty());
    assert_eq!(listing(&app), ["W1 250x0"]);
    assert_eq!(drawing(&app), before);
    command(&mut app, "MREDO 1");
    assert_eq!(label(&app, object).1.value, "W1 (250)");
}

#[test]
fn a_wall_drawn_with_the_labels_off_is_numbered_and_not_labelled() {
    let mut app = fresh_app();
    let count = steps(&app);
    let object = wall(&mut app, "25", "0,0", "6,0");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(listing(&app), ["W1 250x0"]);
    assert!(labels(&app, object).is_empty());
    assert!(!marks::labels_on(doc(&app)));
    // The number is written beyond the entities: one undo takes it back with the wall.
    command(&mut app, "U");
    assert!(objects(&app, is_wall).is_empty());
    assert!(marks::read(doc(&app)).unwrap().is_none());
}

#[test]
fn walls_of_one_thickness_share_a_mark_and_each_new_thickness_takes_the_next() {
    let mut app = fresh_app();
    let a = wall(&mut app, "25", "0,0", "6,0");
    let b = wall(&mut app, "25", "0,3", "6,3");
    let c = wall(&mut app, "20", "0,6", "6,6");
    let d = wall(&mut app, "30", "0,9", "6,9");
    label_objects(&mut app);
    assert_eq!(label(&app, a).1.value, "W1 (250)");
    assert_eq!(label(&app, b).1.value, "W1 (250)");
    assert_eq!(label(&app, c).1.value, "W2 (200)");
    assert_eq!(label(&app, d).1.value, "W3 (300)");
    assert_eq!(listing(&app), ["W1 250x0", "W2 200x0", "W3 300x0"]);
    assert_eq!(all_labels(&app).len(), 4);
}

#[test]
fn moving_a_wall_moves_its_label_and_a_new_thickness_rewrites_the_text() {
    let mut app = fresh_app();
    let object = wall(&mut app, "25", "0,0", "6,0");
    label_these(&mut app, &[object]);
    let (handle, _) = label(&app, object);
    let before = drawing(&app);
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    let (moved, text) = label(&app, object);
    assert_eq!(moved, handle);
    assert_eq!(text.value, "W1 (250)");
    assert_wall_label_at(&text, 8.0, 3.0 - 0.375, 0.0);
    assert_eq!(all_labels(&app).len(), 1);
    // A thicker wall is a new type with the next number, and its label sits further out.
    select(&mut app, &[object]);
    let count = steps(&app);
    let _ = app.update(Message::PropGeomInput {
        field: "struct_thickness",
        value: "30".to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit("struct_thickness"));
    assert_eq!(steps(&app), count + 1);
    let (kept, text) = label(&app, object);
    assert_eq!(kept, handle);
    assert_eq!(text.value, "W2 (300)");
    assert_wall_label_at(&text, 8.0, 3.0 - 0.4, 0.0);
    assert_eq!(listing(&app), ["W1 250x0", "W2 300x0"]);
    command(&mut app, "U");
    assert_eq!(label(&app, object).1.value, "W1 (250)");
    assert_eq!(listing(&app), ["W1 250x0"]);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_wall_state_change_keeps_exactly_one_label_with_the_same_mark() {
    let mut app = fresh_app();
    let object = wall(&mut app, "25", "0,0", "6,0");
    label_these(&mut app, &[object]);
    let (handle, _) = label(&app, object);
    select(&mut app, &[object]);
    for state in ["Rotated", "Planted", "Stopped", "Continuous"] {
        let _ = app.update(Message::PropGeomChoiceChanged {
            field: "struct_state",
            value: state.to_owned(),
        });
        assert_eq!(all_labels(&app).len(), 1, "{state}");
        let (kept, text) = label(&app, object);
        assert_eq!(kept, handle, "{state}");
        // The state is the hatch, not a type of its own: one wall mark.
        assert_eq!(text.value, "W1 (250)", "{state}");
    }
    assert_eq!(listing(&app), ["W1 250x0"]);
}

#[test]
fn erasing_a_wall_erases_its_label_and_undo_brings_both_back() {
    let mut app = fresh_app();
    let object = wall(&mut app, "25", "0,0", "6,0");
    label_these(&mut app, &[object]);
    let (handle, text) = label(&app, object);
    let before = drawing(&app);
    select(&mut app, &[object]);
    let count = steps(&app);
    command(&mut app, "ERASE");
    assert_eq!(steps(&app), count + 1);
    assert!(doc(&app).get_entity(object).is_none());
    assert!(doc(&app).get_entity(handle).is_none());
    assert!(all_labels(&app).is_empty());
    // The number stays: erasing the last wall of a type frees none.
    assert_eq!(listing(&app), ["W1 250x0"]);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    let (back, again) = label(&app, object);
    assert_eq!(back, handle);
    assert_eq!(again.value, text.value);
    assert_eq!(listing(&app), ["W1 250x0"]);
}

#[test]
fn a_wall_pasted_with_its_label_into_another_drawing_takes_that_drawings_mark() {
    // Drawing A: W1 is 25 cm. Drawing B: W1 is 30 cm.
    let mut app = fresh_app();
    let source = wall(&mut app, "25", "0,0", "6,0");
    label_these(&mut app, &[source]);
    assert_eq!(label(&app, source).1.value, "W1 (250)");
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    let own = wall(&mut app, "30", "0,0", "6,0");
    label_these(&mut app, &[own]);
    assert_eq!(listing(&app), ["W1 300x0"]);
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = other_than(&app, is_wall, &[own]);
    // B learned the 25 cm type after the number it had: this drawing's W2, not A's W1.
    assert_eq!(listing(&app), ["W1 300x0", "W2 250x0"]);
    assert_eq!(all_labels(&app).len(), 2);
    let (copy, text) = label(&app, pasted);
    assert_eq!(text.value, "W2 (250)");
    // Its piece names the pasted wall, not the one it was copied from.
    assert_eq!(
        StructRecord::from_xdata(&text.common.extended_data),
        Ok(Some(StructRecord::Piece {
            part: PieceKind::WallMark,
            parent: pasted
        }))
    );
    assert_ne!(copy, label(&app, own).0);
    let corners = wall_corners(&app, pasted);
    let (from, to) = (corners[0], corners[1]);
    assert_wall_label_at(&text, (from.0 + to.0) / 2.0, from.1 - 0.375, 0.0);
    assert_eq!(label(&app, own).1.value, "W1 (300)");
    // One undo takes the pasted wall, its label and its number.
    command(&mut app, "U");
    assert_eq!(listing(&app), ["W1 300x0"]);
    assert_eq!(all_labels(&app).len(), 1);
    // Drawing A is as it was.
    app.active_tab = 0;
    assert_eq!(listing(&app), ["W1 250x0"]);
    assert_eq!(label(&app, source).1.value, "W1 (250)");
}

#[test]
fn a_wall_pasted_with_its_label_into_a_drawing_with_the_beam_labels_off_keeps_the_label() {
    let mut app = fresh_app();
    let source = wall(&mut app, "25", "0,0", "6,0");
    label_these(&mut app, &[source]);
    copy_with_label(&mut app, source);
    another_drawing(&mut app);
    let own = wall(&mut app, "30", "0,0", "6,0");
    assert!(!marks::labels_on(doc(&app)));
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let pasted = other_than(&app, is_wall, &[own]);
    assert!(doc(&app).get_entity(pasted).is_some());
    // The switch is the beams': the pasted wall keeps the label it came with, written with this
    // drawing's mark, and the wall drawn here has none.
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(label(&app, pasted).1.value, "W2 (250)");
    assert!(labels(&app, own).is_empty());
    assert_eq!(listing(&app), ["W1 300x0", "W2 250x0"]);
}

#[test]
fn a_mirrored_wall_has_its_label_upright_at_the_middle_of_its_longest_segment() {
    let mut app = fresh_app();
    let object = wall(&mut app, "25", "0,0", "6,3");
    label_these(&mut app, &[object]);
    // Up and to the right: the label reads along it and sits below it.
    let slope = (0.5f64).atan();
    let (label_handle, text) = label(&app, object);
    assert_wall_label_at(
        &text,
        3.0 + 0.375 * slope.sin(),
        1.5 - 0.375 * slope.cos(),
        slope,
    );
    select(&mut app, &[object, label_handle]);
    for text in ["MIRROR", "10,0", "10,1", "N"] {
        line(&mut app, text);
    }
    let mirrored = other_than(&app, is_wall, &[object]);
    let corners = wall_corners(&app, mirrored);
    assert_eq!(corners.len(), 2);
    let (_, text) = label(&app, mirrored);
    // Mirrored, the wall runs down and to the right; its label reads along it, never upside
    // down, and sits below it again (the right of the reading direction).
    assert!(
        text.rotation > -std::f64::consts::FRAC_PI_2
            && text.rotation <= std::f64::consts::FRAC_PI_2
    );
    near(text.rotation, -slope);
    let middle = (
        (corners[0].0 + corners[1].0) / 2.0,
        (corners[0].1 + corners[1].1) / 2.0,
    );
    assert_wall_label_at(
        &text,
        middle.0 + 0.375 * (-slope).sin(),
        middle.1 - 0.375 * (-slope).cos(),
        -slope,
    );
    // The source keeps its own.
    assert_wall_label_at(
        &label(&app, object).1,
        3.0 + 0.375 * slope.sin(),
        1.5 - 0.375 * slope.cos(),
        slope,
    );
}

/// A drawing with a 30x60 column, a 25 cm wall and a 20 cm wall drawn with the labels off, then
/// the catalogue taken out, as a drawing opened from a file with no catalogue is.
fn unnumbered_walled_drawing(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
    let post = column(app, 30.0, 60.0, 0.0, 0.0);
    let thick = wall(app, "30", "0,5", "6,5");
    let thin = wall(app, "20", "0,8", "6,8");
    let i = app.active_tab;
    marks::forget(&mut app.tabs[i].scene.document);
    assert!(marks::read(doc(app)).unwrap().is_none());
    (post, thick, thin)
}

#[test]
fn strlabels_on_numbers_walls_thinnest_first_and_a_selection_labels_and_unlabels_them_keeping_the_numbers(
) {
    let mut app = fresh_app();
    let (post, thick, thin) = unnumbered_walled_drawing(&mut app);
    let before = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    // The 20 cm wall is W1 though the 30 cm one was drawn first; no label is drawn.
    assert_eq!(listing(&app), ["C1 300x600", "W1 200x0", "W2 300x0"]);
    assert!(all_labels(&app).is_empty());
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    command(&mut app, "MREDO 1");
    // Selected, the column and the walls are labelled in one step.
    select(&mut app, &[post, thick, thin]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(label(&app, thin).1.value, "W1 (200)");
    assert_eq!(label(&app, thick).1.value, "W2 (300)");
    assert_eq!(label(&app, post).1.value, column_text("C1", 30.0, 60.0));
    assert_eq!(all_labels(&app).len(), 3);
    assert!(has_message(&app, "STRLABELS: 3 labels written."));
    // Off erases the three and keeps the numbers; on writes them again.
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count + 1);
    assert!(all_labels(&app).is_empty());
    assert_eq!(listing(&app), ["C1 300x600", "W1 200x0", "W2 300x0"]);
    command(&mut app, "STRLABELS on");
    assert_eq!(label(&app, thin).1.value, "W1 (200)");
    assert_eq!(all_labels(&app).len(), 3);
}

#[test]
fn strnumber_numbers_walls_thinnest_first_and_the_columns_scope_leaves_them_alone() {
    let mut app = fresh_app();
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let thick = wall(&mut app, "30", "0,5", "6,5");
    let thin = wall(&mut app, "20", "0,8", "6,8");
    label_objects(&mut app);
    assert_eq!(listing(&app), ["C1 300x600", "W1 300x0", "W2 200x0"]);
    assert_eq!(label(&app, thick).1.value, "W1 (300)");
    assert_eq!(label(&app, thin).1.value, "W2 (200)");
    // Columns and Beams leave the walls as they are.
    for scope in ["Columns", "Beams"] {
        let before = drawing(&app);
        for text in ["STRNUMBER", scope, "Descending"] {
            line(&mut app, text);
        }
        assert_eq!(
            listing(&app),
            ["C1 300x600", "W1 300x0", "W2 200x0"],
            "{scope}"
        );
        assert_eq!(drawing(&app), before, "{scope}");
    }
    // Walls, ascending: the thinnest first, the labels rewritten in the same step.
    let count = steps(&app);
    for text in ["STRNUMBER", "Walls", "Ascending"] {
        line(&mut app, text);
    }
    assert_eq!(steps(&app), count + 1);
    assert_eq!(listing(&app), ["C1 300x600", "W1 200x0", "W2 300x0"]);
    assert_eq!(label(&app, thick).1.value, "W2 (300)");
    assert_eq!(label(&app, thin).1.value, "W1 (200)");
    assert_eq!(label(&app, post).1.value, column_text("C1", 30.0, 60.0));
    assert!(has_message(&app, "STRNUMBER: 2 types numbered."));
    // Descending: the thickest first. Enter at both prompts is All and Ascending again.
    for text in ["STRNUMBER", "walls", "d"] {
        line(&mut app, text);
    }
    assert_eq!(listing(&app), ["C1 300x600", "W1 300x0", "W2 200x0"]);
    for text in ["STRNUMBER", "", ""] {
        line(&mut app, text);
    }
    assert_eq!(listing(&app), ["C1 300x600", "W1 200x0", "W2 300x0"]);
    assert_eq!(label(&app, thin).1.value, "W1 (200)");
    command(&mut app, "U");
    assert_eq!(label(&app, thin).1.value, "W2 (200)");
}

#[test]
fn the_units_rewrite_reaches_walls_and_columns() {
    let mut app = fresh_app();
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let object = wall(&mut app, "25", "0,5", "6,5");
    label_objects(&mut app);
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert_eq!(label(&app, object).1.value, "W1 (250)");
    command(&mut app, "STRLABELS units cm");
    assert_eq!(label(&app, post).1.value, "C1 (30X60)");
    assert_eq!(label(&app, object).1.value, "W1 (25)");
    command(&mut app, "STRLABELS units m");
    assert_eq!(label(&app, post).1.value, "C1 (0.30X0.60)");
    assert_eq!(label(&app, object).1.value, "W1 (0.25)");
    command(&mut app, "STRLABELS units mm");
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert_eq!(label(&app, object).1.value, "W1 (250)");
    // A wall that is not a whole number of centimetres keeps its decimals where they are needed.
    let thin = wall(&mut app, "22.5", "0,8", "6,8");
    label_these(&mut app, &[thin]);
    assert_eq!(label(&app, thin).1.value, "W2 (225)");
    command(&mut app, "STRLABELS units cm");
    assert_eq!(label(&app, thin).1.value, "W2 (22.5)");
    command(&mut app, "STRLABELS units m");
    assert_eq!(label(&app, thin).1.value, "W2 (0.225)");
}

// ---------------------------------------------------------------------------------------------
// A drawing an older build left: labels on, columns labelled without their size, no wall mark.
// ---------------------------------------------------------------------------------------------

/// A drawing as the build before this one left it: the labels on, a 30x60 column labelled "C1"
/// with no size, a 25 cm wall with no mark and no label, and a catalogue with no wall entry.
fn an_older_drawing() -> (OpenCADStudio, Handle, Handle) {
    let mut app = fresh_app();
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let object = wall(&mut app, "25", "0,5", "6,5");
    label_objects(&mut app);
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert_eq!(label(&app, object).1.value, "W1 (250)");
    let (post_label, _) = label(&app, post);
    let (wall_label, _) = label(&app, object);
    let i = app.active_tab;
    let document = &mut app.tabs[i].scene.document;
    let Some(EntityType::Text(text)) = document.get_entity_mut(post_label) else {
        panic!("the label is a text");
    };
    text.value = "C1".to_owned();
    document.remove_entity(wall_label);
    let post_key = MarkKey::of(&StructKind::Column {
        width_cm: 30.0,
        depth_cm: 60.0,
        state: ColumnState::Continuous,
        rebar: None,
    })
    .unwrap();
    let mut older = Marks::default();
    older.mark_for(post_key).unwrap();
    older.set_labels_on(true);
    marks::write(document, &older).expect("the catalogue is written");
    assert_eq!(listing(&app), ["C1 300x600"]);
    assert!(labels(&app, object).is_empty());
    (app, post, object)
}

#[test]
fn strlabels_on_while_already_on_brings_an_older_drawings_labels_up_to_date() {
    let (mut app, post, object) = an_older_drawing();
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    // The column label gains its size and the wall gets its number; the wall had no label and
    // the switch is the beams', so it is not given one.
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert!(labels(&app, object).is_empty());
    assert_eq!(listing(&app), ["C1 300x600", "W1 250x0"]);
    // Once more has nothing left to do.
    let after = drawing(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(drawing(&app), after);
    // One undo takes the refresh back.
    command(&mut app, "U");
    assert_eq!(label(&app, post).1.value, "C1");
    assert!(labels(&app, object).is_empty());
    assert_eq!(listing(&app), ["C1 300x600"]);
}

#[test]
fn choosing_the_unit_the_labels_already_have_refreshes_an_older_drawing_too() {
    let (mut app, post, object) = an_older_drawing();
    assert_eq!(unit_of(&app), marks::LabelUnit::Millimetres);
    let count = steps(&app);
    command(&mut app, "STRLABELS units mm");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert!(labels(&app, object).is_empty());
    assert_eq!(listing(&app), ["C1 300x600", "W1 250x0"]);
    assert!(has_message(&app, "STRLABELS: label units mm."));
    // Nothing is stale now: the same choice again makes no step.
    let after = drawing(&app);
    command(&mut app, "STRLABELS units mm");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(drawing(&app), after);
}

#[test]
fn an_older_catalogue_without_walls_opens_and_a_wall_drawn_later_gets_w1() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let beam_object = beam(&mut app, "30x70", "0,5", "6,5");
    assert_eq!(listing(&app), ["C1 300x600", "B1 300x700"]);
    let object = wall(&mut app, "25", "0,8", "6,8");
    label_objects(&mut app);
    // The entries it had keep their numbers and their place; the wall's is appended last.
    assert_eq!(listing(&app), ["C1 300x600", "B1 300x700", "W1 250x0"]);
    assert_eq!(label(&app, object).1.value, "W1 (250)");
    assert_eq!(label(&app, post).1.value, "C1 (300X600)");
    assert_eq!(label(&app, beam_object).1.value, "B1 (300X700)");
    // The wall mark is a piece an element carries: erasing the wall leaves the others alone.
    select(&mut app, &[object]);
    command(&mut app, "ERASE");
    assert_eq!(all_labels(&app).len(), 2);
}

// ---------------------------------------------------------------------------------------------
// A column's label keeps clear of the labels and the outlines of the beams and the walls.
// ---------------------------------------------------------------------------------------------

/// The corners of the ink of a label, from its own place, size and words: Segoe UI at 0.70 text
/// heights a character, a little under what the plan keeps clear by (0.713 for a 12 character
/// mark), from 0.227 heights below the baseline to 1.017 above it.
fn ink_of(text: &Text) -> [DVec2; 4] {
    let height = text.height;
    let width = 0.70 * height * text.value.chars().count() as f64;
    let along = DVec2::new(text.rotation.cos(), text.rotation.sin());
    let up = DVec2::new(-along.y, along.x);
    let base = if text.horizontal_alignment == TextHorizontalAlignment::Middle {
        let middle = text.alignment_point.expect("a centred text has its middle");
        DVec2::new(middle.x, middle.y) - along * (width / 2.0) - up * (0.622 * height)
    } else {
        DVec2::new(text.insertion_point.x, text.insertion_point.y) - up * (0.227 * height)
    };
    let tall = up * (1.244 * height);
    [base, base + along * width, base + along * width + tall, base + tall]
}

/// Whether two convex four-corner shapes share an area (touching does not count).
fn shapes_overlap(a: &[DVec2; 4], b: &[DVec2; 4]) -> bool {
    [a, b].iter().all(|shape| {
        (0..4).all(|index| {
            let edge = shape[(index + 1) % 4] - shape[index];
            let axis = DVec2::new(-edge.y, edge.x).normalize();
            let span = |points: &[DVec2; 4]| {
                points.iter().map(|point| point.dot(axis)).fold(
                    (f64::MAX, f64::MIN),
                    |(low, high), value| (low.min(value), high.max(value)),
                )
            };
            let (a_low, a_high) = span(a);
            let (b_low, b_high) = span(b);
            a_low < b_high - 1e-9 && b_low < a_high - 1e-9
        })
    })
}

/// The grid of the screenshot in a drawing whose unit is `units` (4 millimetres, 5 centimetres,
/// 6 metres), with the labels off: bays of 7.2 x 4 and 6 x 6 m side by side, 30x60 columns at
/// their corners, 25x60 beams between them (the middle one, 6 m, runs on through the middle
/// column) and a 25 cm wall over the top beam of the right bay. Returns the app and the drawing
/// units in a metre.
fn two_bays(units: i16) -> (OpenCADStudio, f64) {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = units;
    let per_metre = match units {
        4 => 1000.0,
        5 => 100.0,
        _ => 1.0,
    };
    // Whole millimetres in, so the typed text is the same number in every unit.
    let at = |mm: f64| mm * per_metre / 1000.0;
    let spot = |x: f64, y: f64| format!("{},{}", at(x), at(y));
    for (x, y) in [
        (0.0, 0.0),
        (0.0, 4000.0),
        (7200.0, 0.0),
        (7200.0, 4000.0),
        (7200.0, 6000.0),
        (13200.0, 0.0),
        (13200.0, 6000.0),
    ] {
        column(&mut app, 30.0, 60.0, at(x), at(y));
    }
    for (from, to) in [
        ((0.0, 0.0), (7200.0, 0.0)),
        ((0.0, 4000.0), (7200.0, 4000.0)),
        ((0.0, 0.0), (0.0, 4000.0)),
        ((7200.0, 0.0), (7200.0, 6000.0)),
        ((7200.0, 0.0), (13200.0, 0.0)),
        ((13200.0, 0.0), (13200.0, 6000.0)),
        ((7200.0, 6000.0), (13200.0, 6000.0)),
    ] {
        beam(
            &mut app,
            "25x60",
            &spot(from.0, from.1),
            &spot(to.0, to.1),
        );
    }
    wall(&mut app, "25", &spot(7200.0, 6000.0), &spot(13200.0, 6000.0));
    (app, per_metre)
}

/// The column whose outline is centred on (`x`, `y`) metres.
fn column_at(app: &OpenCADStudio, per_metre: f64, x: f64, y: f64) -> Handle {
    objects(app, is_column)
        .into_iter()
        .find(|column| {
            let outline = test_support::outline(doc(app), *column);
            let count = outline.vertices.len() as f64;
            let (cx, cy) = outline
                .vertices
                .iter()
                .fold((0.0, 0.0), |(sx, sy), vertex| {
                    (sx + vertex.location.x, sy + vertex.location.y)
                });
            (cx / count / per_metre - x).abs() < 1e-6 && (cy / count / per_metre - y).abs() < 1e-6
        })
        .expect("a column there")
}

/// Every label's start and words, in metres, in handle order.
fn placed(app: &OpenCADStudio, per_metre: f64) -> Vec<(String, f64, f64)> {
    all_labels(app)
        .into_iter()
        .map(|(_, _, text)| {
            (
                text.value.clone(),
                text.insertion_point.x / per_metre,
                text.insertion_point.y / per_metre,
            )
        })
        .collect()
}

/// That no two labels of the drawing share an area, and no column's label shares one with a
/// beam of the drawing (every beam 25 cm wide).
fn assert_labels_apart(app: &OpenCADStudio, per_metre: f64) {
    let found = all_labels(app);
    for (index, (_, _, a)) in found.iter().enumerate() {
        for (_, _, b) in &found[index + 1..] {
            assert!(
                !shapes_overlap(&ink_of(a), &ink_of(b)),
                "{} at ({:.2}, {:.2}) and {} at ({:.2}, {:.2}) overlap",
                a.value,
                a.insertion_point.x / per_metre,
                a.insertion_point.y / per_metre,
                b.value,
                b.insertion_point.x / per_metre,
                b.insertion_point.y / per_metre,
            );
        }
    }
    for beam in objects(app, is_beam) {
        let Some(EntityType::MLine(mline)) = doc(app).get_entity(beam) else {
            panic!("the beam is a multiline");
        };
        let points: Vec<DVec2> = mline
            .vertices
            .iter()
            .map(|vertex| DVec2::new(vertex.position.x, vertex.position.y))
            .collect();
        let half = 0.125 * per_metre;
        let along = (points[1] - points[0]).normalize();
        let side = DVec2::new(-along.y, along.x) * half;
        let strip = [
            points[0] - side,
            points[1] - side,
            points[1] + side,
            points[0] + side,
        ];
        for (_, parent, text) in &found {
            if objects(app, is_column).contains(parent) {
                assert!(
                    !shapes_overlap(&ink_of(text), &strip),
                    "{} at ({:.2}, {:.2}) runs over a beam",
                    text.value,
                    text.insertion_point.x / per_metre,
                    text.insertion_point.y / per_metre,
                );
            }
        }
    }
}

#[test]
fn the_two_bay_grid_has_no_overlapping_labels_after_strlabels_on_in_metres_centimetres_and_millimetres(
) {
    let mut plans = Vec::new();
    for units in [6i16, 5, 4] {
        let (mut app, per_metre) = two_bays(units);
        assert!(all_labels(&app).is_empty());
        let before = drawing(&app);
        let count = steps(&app);
        // The beams by the switch, then the columns and the wall by selecting them: two steps.
        label_everything(&mut app);
        assert_eq!(steps(&app), count + 2, "units {units}");
        // Seven columns, seven beams and the wall.
        assert_eq!(all_labels(&app).len(), 15, "units {units}");
        assert_labels_apart(&app, per_metre);
        // Where the beams' labels would have run into the columns' they are in the clear: the
        // column under the 6 m beam's start hangs its label below, the one at the end of the
        // wall hangs it to the left; the rest keep the upper right.
        let lower = column_at(&app, per_metre, 7.2, 0.0);
        let upper = column_at(&app, per_metre, 7.2, 6.0);
        let corner = column_at(&app, per_metre, 0.0, 0.0);
        let below = label(&app, lower).1;
        assert!(below.insertion_point.y < 0.0, "units {units}");
        assert!(below.insertion_point.x > 7.2 * per_metre, "units {units}");
        let left = label(&app, upper).1;
        assert!(left.insertion_point.x < 7.2 * per_metre, "units {units}");
        assert!(left.insertion_point.y > 6.0 * per_metre, "units {units}");
        let (_, text) = label(&app, corner);
        near(text.insertion_point.x / per_metre, 0.20);
        near(text.insertion_point.y / per_metre, 0.35);
        // The same labels again change nothing: the plan is a function of the drawing.
        let after = drawing(&app);
        command(&mut app, "STRLABELS units mm");
        assert_eq!(steps(&app), count + 2, "units {units}");
        assert_eq!(drawing(&app), after, "units {units}");
        plans.push(placed(&app, per_metre));
        // Two undos take every label back.
        command(&mut app, "U");
        command(&mut app, "U");
        assert_eq!(drawing(&app), before, "units {units}");
    }
    // The drawing's unit changes nothing of the plan, in metres.
    for other in &plans[1..] {
        assert_eq!(other.len(), plans[0].len());
        for ((text, x, y), (first, fx, fy)) in other.iter().zip(&plans[0]) {
            assert_eq!(text, first);
            assert!((x - fx).abs() < 1e-6 && (y - fy).abs() < 1e-6, "{text}");
        }
    }
}

#[test]
fn the_labels_of_the_grid_stay_apart_through_a_new_unit_and_a_renumbering() {
    let (mut app, per_metre) = two_bays(6);
    label_everything(&mut app);
    command(&mut app, "STRLABELS units cm");
    assert_labels_apart(&app, per_metre);
    command(&mut app, "STRLABELS units m");
    assert_labels_apart(&app, per_metre);
    command(&mut app, "STRNUMBER all descending");
    assert_eq!(all_labels(&app).len(), 15);
    assert_labels_apart(&app, per_metre);
    // The plan is the drawing's: a second run of it changes nothing.
    let after = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS units m");
    assert_eq!(steps(&app), count);
    assert_eq!(drawing(&app), after);
}

#[test]
fn a_lone_column_keeps_its_label_at_the_upper_right_corner_in_every_unit() {
    for (units, per_metre) in [(6i16, 1.0), (5, 100.0), (4, 1000.0)] {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = units;
        let object = column(&mut app, 30.0, 60.0, 0.0, 0.0);
        label_these(&mut app, &[object]);
        let (_, text) = label(&app, object);
        near(text.insertion_point.x / per_metre, 0.20);
        near(text.insertion_point.y / per_metre, 0.35);
        near(text.rotation, 0.0);
    }
}

/// A drawing with the beams' labels on and two 30x60 columns, at the origin and 30 m along, each
/// labelled at the upper right; returns the two.
fn two_far_columns() -> (OpenCADStudio, Handle, Handle) {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let near_one = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let far_one = column(&mut app, 30.0, 60.0, 30.0, 0.0);
    label_these(&mut app, &[near_one, far_one]);
    assert_column_label_at(&label(&app, near_one).1, 0.20, 0.35);
    assert_column_label_at(&label(&app, far_one).1, 30.20, 0.35);
    (app, near_one, far_one)
}

/// The start the label of the 30x60 column at the origin has at its lower right corner.
const LOWER_RIGHT: (f64, f64) = (0.20, -0.5475);

#[test]
fn moving_a_beam_next_to_a_column_places_only_that_columns_label_again_and_undo_restores() {
    let (mut app, near_one, far_one) = two_far_columns();
    let girder = beam(&mut app, "25x60", "0,10", "8,10");
    let (near_label, _) = label(&app, near_one);
    let far_before = label(&app, far_one);
    let before = drawing(&app);
    select(&mut app, &[girder]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 10.0);
    point(&mut app, 0.0, 0.45);
    assert_eq!(steps(&app), count + 1);
    // The girder lies where the label ran: that label is placed again, in the same piece, at
    // the lower right; the other column's label is as it was.
    let (kept, moved) = label(&app, near_one);
    assert_eq!(kept, near_label);
    assert_column_label_at(&moved, LOWER_RIGHT.0, LOWER_RIGHT.1);
    assert_eq!(label(&app, far_one), far_before);
    assert_eq!(all_labels(&app).len(), 3);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
    assert_column_label_at(&label(&app, near_one).1, 0.20, 0.35);
}

#[test]
fn moving_a_wall_next_to_a_column_places_only_that_columns_label_again() {
    let (mut app, near_one, far_one) = two_far_columns();
    let barrier = wall(&mut app, "25", "0,10", "8,10");
    let far_before = label(&app, far_one);
    let before = drawing(&app);
    select(&mut app, &[barrier]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 10.0);
    point(&mut app, 0.0, 0.45);
    assert_column_label_at(&label(&app, near_one).1, LOWER_RIGHT.0, LOWER_RIGHT.1);
    assert_eq!(label(&app, far_one), far_before);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_beam_drawn_across_a_column_label_places_that_label_again_in_the_same_step() {
    let (mut app, near_one, far_one) = two_far_columns();
    let far_before = label(&app, far_one);
    let before = drawing(&app);
    let count = steps(&app);
    beam(&mut app, "25x60", "0,0.45", "8,0.45");
    assert_eq!(steps(&app), count + 1);
    assert_column_label_at(&label(&app, near_one).1, LOWER_RIGHT.0, LOWER_RIGHT.1);
    assert_eq!(label(&app, far_one), far_before);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn a_beam_that_stays_clear_of_a_column_label_leaves_it_alone() {
    let (mut app, near_one, _) = two_far_columns();
    let girder = beam(&mut app, "25x60", "0,10", "8,10");
    let (_, before) = label(&app, near_one);
    select(&mut app, &[girder]);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 10.0);
    point(&mut app, 0.0, 6.0);
    assert_eq!(label(&app, near_one).1, before);
}

#[test]
fn a_column_moved_next_to_a_beams_label_takes_a_corner_that_is_free() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    // The girder's label is in the middle of it, on the left of its direction: above it.
    beam(&mut app, "25x60", "0,5", "6,5");
    label_these(&mut app, &[post]);
    let before = drawing(&app);
    select(&mut app, &[post]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 2.0, 4.8);
    assert_eq!(steps(&app), count + 1);
    // Its upper right corner is at (2.15, 5.1), under the girder's label: the lower right is
    // free.
    let (_, moved) = label(&app, post);
    assert_column_label_at(&moved, 2.0 + LOWER_RIGHT.0, 4.8 + LOWER_RIGHT.1);
    command(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

// ---------------------------------------------------------------------------------------------
// Labels are per object: the switch is the beams', a selection labels columns, walls and groups.
// ---------------------------------------------------------------------------------------------

#[test]
fn drawing_wide_on_draws_the_beam_labels_only_and_leaves_the_labels_objects_have() {
    let mut app = fresh_app();
    let post = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let other = column(&mut app, 30.0, 60.0, 4.0, 0.0);
    let barrier = wall(&mut app, "25", "0,5", "6,5");
    let girder = beam(&mut app, "30x70", "0,9", "6,9");
    label_these(&mut app, &[post]);
    assert_eq!(all_labels(&app).len(), 1);
    command(&mut app, "STRLABELS on");
    // The beam is labelled; the column that had a label keeps it; nothing else gets one.
    assert_eq!(all_labels(&app).len(), 2);
    assert_eq!(labels(&app, girder).len(), 1);
    assert_eq!(labels(&app, post).len(), 1);
    assert!(labels(&app, other).is_empty());
    assert!(labels(&app, barrier).is_empty());
    assert!(has_message(&app, "STRLABELS: beam labels on."));
    // Off takes the beams' alone: the column's label is the engineer's own.
    command(&mut app, "STRLABELS off");
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(labels(&app, post).len(), 1);
    assert!(labels(&app, girder).is_empty());
    assert!(!marks::labels_on(doc(&app)));
}

#[test]
fn a_selection_on_labels_exactly_the_selected_columns_and_walls_and_off_removes_only_theirs() {
    let mut app = fresh_app();
    let a = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let b = column(&mut app, 30.0, 60.0, 4.0, 0.0);
    let c = column(&mut app, 40.0, 40.0, 8.0, 0.0);
    let first_wall = wall(&mut app, "25", "0,5", "6,5");
    let second_wall = wall(&mut app, "25", "0,8", "6,8");
    let girder = beam(&mut app, "30x70", "0,12", "6,12");
    // A beam in the selection is left out and said so.
    select(&mut app, &[a, c, first_wall, girder]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    assert!(!marks::labels_on(doc(&app)));
    assert_eq!(all_labels(&app).len(), 3);
    for object in [a, c, first_wall] {
        assert_eq!(labels(&app, object).len(), 1);
    }
    for object in [b, second_wall, girder] {
        assert!(labels(&app, object).is_empty());
    }
    assert!(has_message(&app, "STRLABELS: labels on for 3 selected objects."));
    assert!(has_message(
        &app,
        "STRLABELS: 1 other selected object (beams, slabs, openings) left out."
    ));
    // Off over the first column, the first wall and a column that has none removes theirs alone.
    select(&mut app, &[a, first_wall, b]);
    let after_on = drawing(&app);
    let count = steps(&app);
    command(&mut app, "STRLABELS off");
    assert_eq!(steps(&app), count + 1);
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(labels(&app, c).len(), 1);
    assert!(has_message(&app, "STRLABELS: labels off for 3 selected objects."));
    // The labels left are untouched by it and one undo brings the other two back.
    command(&mut app, "U");
    assert_eq!(drawing(&app), after_on);
    // The selection's own On again writes nothing new: the labels are current.
    select(&mut app, &[a, c, first_wall]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count);
    assert_eq!(drawing(&app), after_on);
}

#[test]
fn strlabels_select_asks_for_the_objects_then_labels_them_and_a_beam_alone_is_refused() {
    let mut app = fresh_app();
    let a = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let b = column(&mut app, 30.0, 60.0, 4.0, 0.0);
    let girder = beam(&mut app, "30x70", "0,9", "6,9");
    select(&mut app, &[]);
    let _ = app.dispatch_command("STRLABELS select");
    assert_eq!(prompt_of(&app), "Select columns, walls or column groups:");
    let _ = app.feed_command(StepInput::SelectionComplete(vec![b]));
    line(&mut app, "");
    assert_eq!(
        prompt_of(&app),
        "Labels of 1 selected object [On/Off/Units/Select] <On>:"
    );
    line(&mut app, "on");
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(labels(&app, b).len(), 1);
    assert!(labels(&app, a).is_empty());
    assert!(!marks::labels_on(doc(&app)));
    // A beam is not an object whose label this chooses: the command says so and stops.
    select(&mut app, &[]);
    let _ = app.dispatch_command("STRLABELS select");
    let _ = app.feed_command(StepInput::SelectionComplete(vec![girder]));
    line(&mut app, "");
    assert!(has_message(
        &app,
        "STRLABELS: no column, wall or column group selected."
    ));
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(all_labels(&app).len(), 1);
}

#[test]
fn moving_and_copying_keep_the_labelled_state_and_give_a_bare_object_none() {
    let mut app = fresh_app();
    command(&mut app, "STRLABELS on");
    let a = column(&mut app, 30.0, 60.0, 0.0, 0.0);
    let b = column(&mut app, 30.0, 60.0, 4.0, 0.0);
    label_these(&mut app, &[a]);
    let (label_handle, _) = label(&app, a);
    // Moved with its label, the labelled column keeps it (the same piece, moved with it), and
    // the bare one is still bare though the beams' labels are on.
    select(&mut app, &[a, b]);
    let count = steps(&app);
    command(&mut app, "MOVE");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 0.0, 3.0);
    assert_eq!(steps(&app), count + 1);
    let (kept, text) = label(&app, a);
    assert_eq!(kept, label_handle);
    assert_column_label_at(&text, 0.20, 3.35);
    assert!(labels(&app, b).is_empty());
    assert_eq!(all_labels(&app).len(), 1);
    // Copied with its label, the copy has its own; copied without it, the copy has none.
    select(&mut app, &[a, label_handle, b]);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 10.0, 0.0);
    line(&mut app, "");
    let copies = objects(&app, is_column)
        .into_iter()
        .filter(|handle| ![a, b].contains(handle))
        .collect::<Vec<_>>();
    assert_eq!(copies.len(), 2);
    assert_eq!(all_labels(&app).len(), 2);
    assert_eq!(copies.iter().filter(|copy| !labels(&app, **copy).is_empty()).count(), 1);
    // Undo takes the copy and its label away, then the move.
    command(&mut app, "U");
    assert_eq!(all_labels(&app).len(), 1);
    assert_eq!(objects(&app, is_column).len(), 2);
    command(&mut app, "U");
    assert_column_label_at(&label(&app, a).1, 0.20, 0.35);
}

#[test]
fn a_column_group_is_labelled_in_model_space_outside_its_block_and_a_second_insert_has_none() {
    let mut app = fresh_app();
    let positions = [(0.0, 0.0), (6.0, 0.0), (0.0, 4.0), (6.0, 4.0)];
    let columns = positions
        .iter()
        .map(|(x, y)| column(&mut app, 30.0, 60.0, *x, *y))
        .collect::<Vec<_>>();
    select(&mut app, &columns);
    command(&mut app, "COLGROUP");
    let groups = objects(&app, is_group);
    assert_eq!(groups.len(), 1);
    let group = groups[0];
    let block = match doc(&app).get_entity(group) {
        Some(EntityType::Insert(insert)) => insert.block_name.clone(),
        _ => panic!("the group is an insert"),
    };
    let definition = |app: &OpenCADStudio| {
        doc(app)
            .entities_in_block(&block)
            .cloned()
            .collect::<Vec<EntityType>>()
    };
    let members = definition(&app);
    assert_eq!(members.len(), 4);
    assert!(all_labels(&app).is_empty());
    let model = doc(&app)
        .block_records
        .get("*Model_Space")
        .expect("the model space")
        .handle;
    // On over the group: one label per member, in model space, owned by the group's insert.
    select(&mut app, &[group]);
    let count = steps(&app);
    command(&mut app, "STRLABELS on");
    assert_eq!(steps(&app), count + 1);
    let found = all_labels(&app);
    assert_eq!(found.len(), 4);
    for (handle, parent, text) in &found {
        assert_eq!(*parent, group);
        assert_eq!(text.value, column_text("C1", 30.0, 60.0));
        assert_eq!(
            doc(&app).get_entity(*handle).unwrap().common().owner_handle,
            model
        );
    }
    // The block definition is as it was: no label in it, and nothing else changed.
    assert_eq!(definition(&app), members);
    // A second insert of the same block is bare: nothing labels it.
    select(&mut app, &[group]);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 0.0, 12.0);
    line(&mut app, "");
    let second = objects(&app, is_group)
        .into_iter()
        .find(|handle| *handle != group)
        .expect("the second insert");
    assert!(labels(&app, second).is_empty());
    assert_eq!(all_labels(&app).len(), 4);
    assert_eq!(definition(&app), members);
    // Selected and answered On, it gets its own four in model space and the block stays as is.
    select(&mut app, &[second]);
    command(&mut app, "STRLABELS on");
    assert_eq!(labels(&app, second).len(), 4);
    assert_eq!(labels(&app, group).len(), 4);
    assert_eq!(all_labels(&app).len(), 8);
    assert_eq!(definition(&app), members);
    for (handle, _, _) in all_labels(&app) {
        assert_eq!(
            doc(&app).get_entity(handle).unwrap().common().owner_handle,
            model
        );
    }
    // Off over the second insert takes its labels alone; one undo brings them back.
    command(&mut app, "STRLABELS off");
    assert_eq!(labels(&app, second).len(), 0);
    assert_eq!(labels(&app, group).len(), 4);
    command(&mut app, "U");
    assert_eq!(labels(&app, second).len(), 4);
    assert_eq!(definition(&app), members);
}
