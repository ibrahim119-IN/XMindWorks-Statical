//! AC3-F feature C: the slab level (STRLEVEL, the level mark and the sunk hatch) through the
//! command line, the Properties panel and the follow of edits.

use codec::entities::{Circle, Hatch, LwPolyline, Text};
use codec::types::Color;
use codec::{CadDocument, EntityType, Handle};
use glam::{DVec2, DVec3};
use iced::{Point, Rectangle, Size};

use crate::app::{Message, OpenCADStudio};
use crate::command::StepInput;
use crate::modules::structure::level::LevelFrame;
use crate::modules::structure::slab::outline_of;
use crate::scene::pick::grip::GripEdit;
use crate::structural::{MarkSpot, PieceKind, SlabLevel, StructKind, StructRecord};

/// A new drawing in `insunits` units with the snap aids off.
fn fresh_app(insunits: i16) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
    app.tabs[i].scene.document.header.insertion_units = insunits;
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

/// The undo steps so far; a step a command has begun is finished first (it is pending until
/// the next command or the next sync).
fn steps(app: &mut OpenCADStudio) -> usize {
    let i = app.active_tab;
    app.finish_pending_history(i);
    app.tabs[i].history.undo_stack.len()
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

fn is_running(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
}

fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
    let _ = app.update(Message::PropGeomInput {
        field,
        value: text.to_owned(),
    });
    let _ = app.update(Message::PropGeomCommit(field));
}

fn near(actual: f64, expected: f64) {
    assert!(
        (actual - expected).abs() < 1.0e-6,
        "{actual} != {expected}"
    );
}

/// A place the frame gives back: the stored fractions are kept to a millionth of the slab's
/// longest edge, so a picked point comes back within a few thousandths of a millimetre.
fn near_point(actual: DVec2, expected: DVec2) {
    assert!(
        (actual - expected).length() < 1.0e-4,
        "{actual:?} != {expected:?}"
    );
}

/// The slabs of the drawing, oldest first.
fn slabs(app: &OpenCADStudio) -> Vec<Handle> {
    let mut found: Vec<Handle> = doc(app)
        .entities()
        .filter_map(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
            .then_some(entity.common().handle)
        })
        .collect();
    found.sort_by_key(|handle| handle.value());
    found
}

/// A slab of `kind` (`Solid`, `Flat`, `X`) from the typed `points`, closed with Enter.
fn draw_slab(app: &mut OpenCADStudio, kind: &str, points: &[&str]) -> Handle {
    let before = slabs(app);
    command(app, "SLAB");
    line(app, "T");
    line(app, kind);
    for point in points {
        line(app, point);
    }
    line(app, "");
    line(app, "");
    slabs(app)
        .into_iter()
        .find(|handle| !before.contains(handle))
        .expect("a new slab")
}

const ROOM: [&str; 4] = ["0,0", "6,0", "6,4", "0,4"];
/// A slab no symmetry maps onto itself, with one longest edge (the bottom one).
const TRAPEZOID: [&str; 4] = ["0,0", "6,0", "5,4", "1,3"];

fn draw_beam(app: &mut OpenCADStudio, from: &str, to: &str) {
    for text in ["BEAM", "30x70", "K", "D", from, to, "", ""] {
        line(app, text);
    }
}

fn draw_bay(app: &mut OpenCADStudio) {
    draw_beam(app, "0,0", "6,0");
    draw_beam(app, "6,0", "6,4");
    draw_beam(app, "6,4", "0,4");
    draw_beam(app, "0,4", "0,0");
}

fn level_of(app: &OpenCADStudio, slab: Handle) -> Option<SlabLevel> {
    match StructRecord::read(doc(app), slab) {
        Ok(Some(StructRecord::Object(StructKind::Slab { level, .. }))) => level,
        other => panic!("not a readable slab: {other:?}"),
    }
}

/// The pieces of `slab` of one `part`, oldest first.
fn parts(app: &OpenCADStudio, slab: Handle, part: PieceKind) -> Vec<EntityType> {
    let mut found: Vec<EntityType> = doc(app)
        .entities()
        .filter(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Piece { part: found, parent })) if found == part && parent == slab
            )
        })
        .cloned()
        .collect();
    found.sort_by_key(|entity| entity.common().handle.value());
    found
}

/// The handles of every piece of `slab`.
fn all_pieces(app: &OpenCADStudio, slab: Handle) -> Vec<Handle> {
    doc(app)
        .entities()
        .filter(|entity| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Piece { parent, .. })) if parent == slab
            )
        })
        .map(|entity| entity.common().handle)
        .collect()
}

fn level_pieces(app: &OpenCADStudio, slab: Handle) -> Vec<EntityType> {
    parts(app, slab, PieceKind::SlabLevelMark)
}

fn circle_of(app: &OpenCADStudio, slab: Handle) -> Circle {
    level_pieces(app, slab)
        .into_iter()
        .find_map(|piece| match piece {
            EntityType::Circle(circle) => Some(circle),
            _ => None,
        })
        .expect("the level mark has its circle")
}

fn text_of(app: &OpenCADStudio, slab: Handle) -> Text {
    level_pieces(app, slab)
        .into_iter()
        .find_map(|piece| match piece {
            EntityType::Text(text) => Some(text),
            _ => None,
        })
        .expect("the level mark has its text")
}

fn centre_of(app: &OpenCADStudio, slab: Handle) -> DVec2 {
    let circle = circle_of(app, slab);
    DVec2::new(circle.center.x, circle.center.y)
}

fn sunk_hatches(app: &OpenCADStudio, slab: Handle) -> Vec<Hatch> {
    parts(app, slab, PieceKind::SlabSunk)
        .into_iter()
        .map(|piece| match piece {
            EntityType::Hatch(hatch) => hatch,
            other => panic!("the sunk piece is a hatch, not {other:?}"),
        })
        .collect()
}

fn outline(app: &OpenCADStudio, slab: Handle) -> Vec<DVec2> {
    match doc(app).get_entity(slab) {
        Some(EntityType::LwPolyline(poly)) => outline_of(poly).expect("a straight outline"),
        _ => panic!("the slab is a polyline"),
    }
}

/// Where the thickness mark of `slab` stands.
fn thickness_mark_at(app: &OpenCADStudio, slab: Handle) -> DVec2 {
    match parts(app, slab, PieceKind::SlabMark).remove(0) {
        EntityType::Insert(insert) => DVec2::new(insert.insert_point.x, insert.insert_point.y),
        _ => panic!("the thickness mark is an insert"),
    }
}

/// STRLEVEL on `slab`: the typed level, then (for one slab with a level) the place of the mark:
/// the picked point, or Enter for the centre.
fn strlevel(app: &mut OpenCADStudio, slab: Handle, typed: &str, place: Option<(f64, f64)>) {
    select(app, &[slab]);
    command(app, "STRLEVEL");
    assert!(
        prompt_of(app).starts_with("Level relative to floor"),
        "{}",
        prompt_of(app)
    );
    line(app, typed);
    if is_running(app) {
        assert_eq!(prompt_of(app), "Mark position <Centre>:");
        match place {
            Some((x, y)) => point(app, x, y),
            None => line(app, ""),
        }
    }
    assert!(!is_running(app), "STRLEVEL ended: {}", prompt_of(app));
}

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

// STRLEVEL: the questions it asks and the one undo step it makes.

#[test]
fn one_slab_asks_the_level_then_the_mark_position_and_sets_both_in_one_undo_step() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    let before = drawing(&app);
    let count = steps(&mut app);
    select(&mut app, &[slab]);
    command(&mut app, "STRLEVEL");
    assert_eq!(
        prompt_of(&app),
        "Level relative to floor (m, 0 for none) <-0.30>:"
    );
    line(&mut app, "-0.45");
    assert_eq!(prompt_of(&app), "Mark position <Centre>:");
    assert_eq!(steps(&mut app), count, "nothing is written before the last answer");
    point(&mut app, 1.5, 1.0);
    assert!(!is_running(&app));
    assert_eq!(steps(&mut app), count + 1, "one undo step");
    let level = level_of(&app, slab).expect("the slab has a level");
    near(level.cm, -45.0);
    assert!(matches!(level.spot, MarkSpot::At { .. }));
    assert!(has_message(&app, "STRLEVEL: level -0.45 m set on 1 slab."));
    near_point(centre_of(&app, slab), DVec2::new(1.5, 1.0));
    assert_eq!(text_of(&app, slab).value, "-0.45");

    line(&mut app, "U");
    assert_eq!(drawing(&app), before, "one undo takes it all back");
    assert_eq!(level_of(&app, slab), None);
}

#[test]
fn enter_takes_the_default_level_and_the_centre_and_a_levelled_slab_offers_its_own_level() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    select(&mut app, &[slab]);
    command(&mut app, "STRLEVEL");
    line(&mut app, "");
    assert_eq!(prompt_of(&app), "Mark position <Centre>:");
    line(&mut app, "");
    let level = level_of(&app, slab).expect("the default level is set");
    near(level.cm, -30.0);
    assert_eq!(level.spot, MarkSpot::Centre);

    strlevel(&mut app, slab, "-0.45", None);
    select(&mut app, &[slab]);
    command(&mut app, "STRLEVEL");
    assert_eq!(
        prompt_of(&app),
        "Level relative to floor (m, 0 for none) <-0.45>:",
        "Enter keeps the level the slab has"
    );
}

#[test]
fn a_picked_point_inside_or_within_a_metre_is_stored_and_the_mark_stands_there() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    // 0.9 m above the top edge's end at (5,4): near enough.
    strlevel(&mut app, slab, "-0.30", Some((5.0, 4.9)));
    let level = level_of(&app, slab).expect("a level");
    let MarkSpot::At { u, v, edge } = level.spot else {
        panic!("a picked place is stored: {level:?}");
    };
    near_point(centre_of(&app, slab), DVec2::new(5.0, 4.9));
    let frame = LevelFrame::restored(&outline(&app, slab), edge).expect("a frame");
    near_point(frame.point_of(u, v), DVec2::new(5.0, 4.9));
    // Enter takes the centre again.
    strlevel(&mut app, slab, "-0.30", None);
    assert_eq!(level_of(&app, slab).expect("a level").spot, MarkSpot::Centre);
}

#[test]
fn a_point_farther_than_a_metre_is_refused_and_the_prompt_repeats() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    select(&mut app, &[slab]);
    command(&mut app, "STRLEVEL");
    line(&mut app, "-0.30");
    let before = drawing(&app);
    let count = steps(&mut app);
    point(&mut app, 3.0, 5.5);
    assert!(is_running(&app), "the command waits for another point");
    assert_eq!(prompt_of(&app), "Mark position <Centre>:");
    assert!(
        has_message(
            &app,
            "The mark must be within 1.00 m of the slab (this point is 1.50 m away)."
        ),
        "{:?}",
        app.command_line.history.iter().map(|e| e.text.clone()).collect::<Vec<_>>()
    );
    assert_eq!(drawing(&app), before);
    assert_eq!(steps(&mut app), count);
    point(&mut app, 3.0, 4.9);
    assert!(!is_running(&app));
    near_point(centre_of(&app, slab), DVec2::new(3.0, 4.9));
}

#[test]
fn a_level_that_is_not_a_number_or_out_of_range_is_refused_and_asked_again() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    select(&mut app, &[slab]);
    command(&mut app, "STRLEVEL");
    let before = drawing(&app);
    for typed in ["abc", "11", "-10.01"] {
        line(&mut app, typed);
        assert!(
            prompt_of(&app).starts_with("Level relative to floor"),
            "{typed}: {}",
            prompt_of(&app)
        );
        assert_eq!(drawing(&app), before, "{typed}");
    }
    line(&mut app, "10");
    assert_eq!(prompt_of(&app), "Mark position <Centre>:", "10 m is the top of the range");
}

#[test]
fn several_slabs_take_the_level_with_the_default_place_in_one_undo_step() {
    let mut app = fresh_app(6);
    let a = draw_slab(&mut app, "Solid", &ROOM);
    let b = draw_slab(&mut app, "Flat", &["8,0", "14,0", "14,3", "8,3"]);
    let before = drawing(&app);
    let count = steps(&mut app);
    select(&mut app, &[a, b]);
    command(&mut app, "STRLEVEL");
    line(&mut app, "-0.15");
    assert!(!is_running(&app), "several slabs do not ask for a place");
    assert_eq!(steps(&mut app), count + 1);
    for slab in [a, b] {
        let level = level_of(&app, slab).expect("a level");
        near(level.cm, -15.0);
        assert_eq!(level.spot, MarkSpot::Centre);
        assert_eq!(text_of(&app, slab).value, "-0.15");
    }
    assert!(has_message(&app, "STRLEVEL: level -0.15 m set on 2 slabs."));
    line(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn level_zero_takes_the_level_and_its_pieces_off() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);
    assert!(!level_pieces(&app, slab).is_empty());
    assert!(!sunk_hatches(&app, slab).is_empty());
    let count = steps(&mut app);
    strlevel(&mut app, slab, "0", None);
    assert_eq!(steps(&mut app), count + 1);
    assert_eq!(level_of(&app, slab), None);
    assert!(level_pieces(&app, slab).is_empty());
    assert!(sunk_hatches(&app, slab).is_empty());
    assert!(has_message(&app, "STRLEVEL: the level is taken off 1 slab."));
}

#[test]
fn no_selected_slab_asks_for_slabs_and_enter_with_none_ends_it() {
    let mut app = fresh_app(6);
    let _slab = draw_slab(&mut app, "Solid", &ROOM);
    select(&mut app, &[]);
    command(&mut app, "STRLEVEL");
    assert_eq!(prompt_of(&app), "Select slabs:");
    line(&mut app, "");
    assert!(!is_running(&app));
    assert!(has_message(&app, "STRLEVEL: no slab selected."));
}

#[test]
fn objects_that_are_not_slabs_are_left_out_with_a_notice() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    for text in ["LINE", "10,0", "12,0", ""] {
        line(&mut app, text);
    }
    let other = doc(&app)
        .entities()
        .find(|entity| matches!(entity, EntityType::Line(_)))
        .expect("a line")
        .common()
        .handle;
    select(&mut app, &[slab, other]);
    command(&mut app, "STRLEVEL");
    assert!(has_message(
        &app,
        "1 selected object is not a slab; it is left out."
    ));
    line(&mut app, "-0.30");
    line(&mut app, "");
    assert!(level_of(&app, slab).is_some());
}

// The mark and the hatch the level draws.

#[test]
fn the_level_mark_is_a_circle_a_cross_two_solid_quadrants_and_the_level_text() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);
    let pieces = level_pieces(&app, slab);
    assert_eq!(pieces.len(), 5, "circle, two cross lines, one hatch, one text");
    for piece in &pieces {
        assert_eq!(piece.common().layer, "STR SLAB LEVEL");
    }
    // The default place: 0.67 m above the thickness mark, at the slab's centre.
    let at = DVec2::new(3.0, 2.0);
    near_point(thickness_mark_at(&app, slab), at);
    let centre = at + DVec2::new(0.0, 0.67);
    let circle = circle_of(&app, slab);
    near_point(DVec2::new(circle.center.x, circle.center.y), centre);
    near(circle.radius, 0.15);
    let crosses: Vec<LwPolyline> = pieces
        .iter()
        .filter_map(|piece| match piece {
            EntityType::LwPolyline(poly) => Some(poly.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(crosses.len(), 2);
    let ends = |poly: &LwPolyline| -> Vec<DVec2> {
        poly.vertices
            .iter()
            .map(|v| DVec2::new(v.location.x, v.location.y))
            .collect()
    };
    near_point(ends(&crosses[0])[0], centre + DVec2::new(-0.30, 0.0));
    near_point(ends(&crosses[0])[1], centre + DVec2::new(0.30, 0.0));
    near_point(ends(&crosses[1])[0], centre + DVec2::new(0.0, -0.30));
    near_point(ends(&crosses[1])[1], centre + DVec2::new(0.0, 0.30));
    let hatch = pieces
        .iter()
        .find_map(|piece| match piece {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .expect("the quadrants");
    assert!(hatch.is_solid, "the quadrants are SOLID");
    assert_eq!(hatch.paths.len(), 2, "top-right and bottom-left");
    let text = text_of(&app, slab);
    assert_eq!(text.value, "-0.30");
    near(text.height, 0.25);
    assert_eq!(text.style, "Beam Mark Text EN");
    near(text.insertion_point.x, centre.x + 0.30);
    near(text.insertion_point.y, centre.y + 0.15);

    // The layers: the mark takes the thickness mark's colour, the sunk hatch grey 8.
    assert_eq!(
        doc(&app).layers.get("STR SLAB LEVEL").expect("level layer").color,
        doc(&app).layers.get("STR SLAB-MARK").expect("mark layer").color
    );
    assert_eq!(
        doc(&app).layers.get("STR SLAB SUNK").expect("sunk layer").color,
        Color::Index(8)
    );
}

#[test]
fn the_mark_is_sized_in_the_drawing_s_own_units() {
    for (insunits, scale) in [(4_i16, 1000.0), (5, 100.0), (6, 1.0)] {
        let mut app = fresh_app(insunits);
        let side = |metres: f64| format!("{}", metres * scale);
        let points = [
            "0,0".to_owned(),
            format!("{},0", side(6.0)),
            format!("{},{}", side(6.0), side(4.0)),
            format!("0,{}", side(4.0)),
        ];
        let points: Vec<&str> = points.iter().map(String::as_str).collect();
        let slab = draw_slab(&mut app, "Solid", &points);
        strlevel(&mut app, slab, "-0.30", None);
        let circle = circle_of(&app, slab);
        let centre = DVec2::new(circle.center.x, circle.center.y);
        near_point(centre, DVec2::new(3.0 * scale, (2.0 + 0.67) * scale));
        near(circle.radius, 0.15 * scale);
        let text = text_of(&app, slab);
        near(text.height, 0.25 * scale);
        near(text.insertion_point.x, centre.x + 0.30 * scale);
        near(text.insertion_point.y, centre.y + 0.15 * scale);
        assert_eq!(text.value, "-0.30", "the text is in metres in every unit");
    }
}

#[test]
fn solid_and_flat_slabs_get_the_sunk_hatch_and_a_hollow_slab_does_not() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let solid = draw_slab(&mut app, "Solid", &["0,0", "6,0", "6,4", "0,4"]);
    let flat = draw_slab(&mut app, "Flat", &["8,0", "14,0", "14,4", "8,4"]);
    let hollow = draw_slab(&mut app, "X", &["16,0", "22,0", "22,4", "16,4"]);
    for slab in [solid, flat, hollow] {
        strlevel(&mut app, slab, "-0.30", None);
        assert_eq!(level_pieces(&app, slab).len(), 5);
    }
    for slab in [solid, flat] {
        let sunk = sunk_hatches(&app, slab);
        assert_eq!(sunk.len(), 1, "one sunk hatch");
        assert_eq!(sunk[0].common.layer, "STR SLAB SUNK");
        assert!(!sunk[0].is_associative, "it is not bound to the outline");
        assert!(!sunk[0].is_solid, "a pattern, not a fill");
    }
    assert!(sunk_hatches(&app, hollow).is_empty(), "its ribs show a hollow slab");
    assert!(
        !parts(&app, hollow, PieceKind::Ribs).is_empty(),
        "the ribs of the hollow slab stay"
    );
    // Back to no level: the hatch goes with the mark.
    strlevel(&mut app, solid, "0", None);
    assert!(sunk_hatches(&app, solid).is_empty());
}

/// The extent of a hatch's outer loop: its lowest and highest corner.
fn extent_of(hatch: &Hatch) -> (DVec2, DVec2) {
    let Some(codec::entities::BoundaryEdge::Polyline(edge)) = hatch.paths[0].edges.first() else {
        panic!("the outer loop is a polyline");
    };
    edge.vertices.iter().fold(
        (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
        |(low, high), v| {
            let corner = DVec2::new(v.x, v.y);
            (low.min(corner), high.max(corner))
        },
    )
}

/// The slab's boundary stays on the beams' centre lines; its hatches (the sunk hatch and the pick
/// area) stop at the beams' faces, half the 30 cm beam width inside the centre lines.
#[test]
fn the_sunk_hatch_and_the_pick_area_stop_at_the_beam_faces_not_the_centre_lines() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);

    // The boundary is still on the centre lines.
    let boundary = outline(&app, slab);
    for corner in [(0.0, 0.0), (6.0, 0.0), (6.0, 4.0), (0.0, 4.0)] {
        assert!(
            boundary.iter().any(|p| (*p - DVec2::new(corner.0, corner.1)).length() < 1.0e-6),
            "{corner:?} in {boundary:?}"
        );
    }

    let sunk = sunk_hatches(&app, slab);
    assert_eq!(sunk.len(), 1);
    let (low, high) = extent_of(&sunk[0]);
    near_point(low, DVec2::new(0.15, 0.15));
    near_point(high, DVec2::new(5.85, 3.85));

    let areas = parts(&app, slab, PieceKind::SlabArea);
    assert_eq!(areas.len(), 1);
    let EntityType::Hatch(area) = &areas[0] else {
        panic!("the pick area is a hatch");
    };
    let (low, high) = extent_of(area);
    near_point(low, DVec2::new(0.15, 0.15));
    near_point(high, DVec2::new(5.85, 3.85));
}

#[test]
fn the_sunk_hatch_keeps_an_opening_clear_whether_it_comes_before_or_after_the_level() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    for text in ["OPENING", "2.5,1.5", "3.5,2.5", ""] {
        line(&mut app, text);
    }
    strlevel(&mut app, slab, "-0.30", None);
    let sunk = sunk_hatches(&app, slab);
    assert_eq!(sunk.len(), 1);
    assert_eq!(sunk[0].paths.len(), 2, "the outline and the opening's island");
    // The default mark stays out of the opening.
    let centre = centre_of(&app, slab);
    assert!(
        !(centre.x > 2.4 && centre.x < 3.6 && centre.y > 1.4 && centre.y < 2.6),
        "{centre:?}"
    );

    // An opening added to a levelled slab cuts the hatch too.
    let other = draw_slab(&mut app, "Solid", &["8,0", "14,0", "14,4", "8,4"]);
    strlevel(&mut app, other, "-0.20", None);
    assert_eq!(sunk_hatches(&app, other)[0].paths.len(), 1);
    for text in ["OPENING", "10,1", "11,2", ""] {
        line(&mut app, text);
    }
    assert_eq!(sunk_hatches(&app, other)[0].paths.len(), 2);
}

#[test]
fn the_default_mark_is_above_the_thickness_mark_and_clear_of_the_rib_label() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let slab = draw_slab(&mut app, "X", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);
    let mark = thickness_mark_at(&app, slab);
    let centre = centre_of(&app, slab);
    near_point(centre, mark + DVec2::new(0.0, 0.67));
    let reach = 0.30;
    for piece in parts(&app, slab, PieceKind::RibMark) {
        let ys: Vec<f64> = match piece {
            EntityType::Text(text) => vec![text.insertion_point.y, text.insertion_point.y + text.height],
            EntityType::LwPolyline(poly) => poly.vertices.iter().map(|v| v.location.y).collect(),
            other => panic!("unexpected rib mark piece {other:?}"),
        };
        for y in ys {
            assert!(y < centre.y - reach, "the rib label at y {y} is below the level mark");
        }
    }
}

#[test]
fn a_slab_with_no_free_place_beside_its_mark_draws_the_level_on_it_with_a_notice() {
    let mut app = fresh_app(6);
    // 0.8 m wide: the mark does not fit above or below the thickness mark.
    let slab = draw_slab(&mut app, "Solid", &["0,0", "6,0", "6,0.5", "0,0.5"]);
    strlevel(&mut app, slab, "-0.30", None);
    near_point(centre_of(&app, slab), thickness_mark_at(&app, slab));
    assert!(has_message(&app, "no free place beside the slab mark for the level mark"));
}

// What happens to the pieces when the slab is edited.

#[test]
fn erasing_the_slab_removes_its_level_pieces_and_undo_brings_them_back() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);
    let before = drawing(&app);
    select(&mut app, &[slab]);
    command(&mut app, "ERASE");
    assert!(slabs(&app).is_empty());
    assert!(
        doc(&app).entities().all(|entity| !matches!(
            StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Piece { .. }))
        )),
        "no piece is left"
    );
    line(&mut app, "U");
    assert_eq!(drawing(&app), before);
}

#[test]
fn the_level_text_stays_when_the_labels_are_switched_on_and_off() {
    let mut app = fresh_app(6);
    draw_bay(&mut app);
    let slab = draw_slab(&mut app, "X", &ROOM);
    strlevel(&mut app, slab, "-0.30", None);
    let before = level_pieces(&app, slab).len();
    command(&mut app, "STRLABELS on");
    assert_eq!(text_of(&app, slab).value, "-0.30");
    command(&mut app, "STRLABELS off");
    assert_eq!(text_of(&app, slab).value, "-0.30", "STRLABELS does not switch the level mark");
    assert_eq!(level_pieces(&app, slab).len(), before);
}

#[test]
fn the_level_text_style_is_created_in_the_same_undo_step_as_the_level() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    let had_style = doc(&app).text_styles.contains("Beam Mark Text EN");
    let before = drawing(&app);
    strlevel(&mut app, slab, "-0.30", None);
    assert!(doc(&app).text_styles.contains("Beam Mark Text EN"));
    line(&mut app, "U");
    assert_eq!(drawing(&app), before);
    assert_eq!(
        doc(&app).text_styles.contains("Beam Mark Text EN"),
        had_style,
        "the style the level created goes with the undo"
    );
    let _ = app.update(Message::Redo);
    assert_eq!(text_of(&app, slab).value, "-0.30");
    assert!(doc(&app).text_styles.contains("Beam Mark Text EN"));
}

/// A trapezoid slab with a mark picked at (2, 1.5), run through `edit`; the mark must stand at
/// `map(2, 1.5)` and be rebuilt upright at its usual size.
fn follows(edit: impl Fn(&mut OpenCADStudio, Handle), map: impl Fn(DVec2) -> DVec2) {
    follows_in(&TRAPEZOID, (2.0, 1.5), edit, map);
}

/// The slab through the typed `points`, with a mark picked at `pick`, run through `edit`; the
/// mark must stand at `map(pick)`, upright and at its usual size.
fn follows_in(
    points: &[&str],
    pick: (f64, f64),
    edit: impl Fn(&mut OpenCADStudio, Handle),
    map: impl Fn(DVec2) -> DVec2,
) {
    let pick = DVec2::new(pick.0, pick.1);
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", points);
    strlevel(&mut app, slab, "-0.30", Some((pick.x, pick.y)));
    near_point(centre_of(&app, slab), pick);
    edit(&mut app, slab);
    let slab = slabs(&app).into_iter().last().expect("the slab is still there");
    let expected = map(pick);
    let circle = circle_of(&app, slab);
    near_point(DVec2::new(circle.center.x, circle.center.y), expected);
    near(circle.radius, 0.15);
    let text = text_of(&app, slab);
    near(text.height, 0.25);
    near(text.rotation, 0.0);
    near_point(
        DVec2::new(text.insertion_point.x, text.insertion_point.y),
        expected + DVec2::new(0.30, 0.15),
    );
    assert_eq!(sunk_hatches(&app, slab).len(), 1);
    assert_eq!(level_pieces(&app, slab).len(), 5);
    assert!(matches!(
        level_of(&app, slab).map(|level| level.spot),
        Some(MarkSpot::At { .. })
    ));
}

#[test]
fn a_picked_mark_follows_a_move() {
    follows(
        |app, slab| {
            select(app, &[slab]);
            command(app, "MOVE");
            point(app, 0.0, 0.0);
            point(app, 5.0, 3.0);
        },
        |p| p + DVec2::new(5.0, 3.0),
    );
}

#[test]
fn a_picked_mark_follows_a_rotation() {
    follows(
        |app, slab| {
            select(app, &[slab]);
            command(app, "ROTATE");
            point(app, 0.0, 0.0);
            line(app, "90");
        },
        |p| DVec2::new(-p.y, p.x),
    );
}

// A rectangle has two equal longest edges and equal neighbours: its frame must not jump to the
// point-symmetric place (the slab's centre mirrored) when it is turned or mirrored.

fn rectangle_follows(edit: impl Fn(&mut OpenCADStudio, Handle), map: impl Fn(DVec2) -> DVec2) {
    // 0.7 m and 0.6 m from the corner (0, 0) of the 6 x 4 m slab.
    follows_in(&ROOM, (0.7, 0.6), edit, map);
}

fn rotate_about_origin(degrees: &'static str) -> impl Fn(&mut OpenCADStudio, Handle) {
    move |app, slab| {
        select(app, &[slab]);
        command(app, "ROTATE");
        point(app, 0.0, 0.0);
        line(app, degrees);
    }
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_rotate_90() {
    rectangle_follows(rotate_about_origin("90"), |p| DVec2::new(-p.y, p.x));
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_rotate_180() {
    rectangle_follows(rotate_about_origin("180"), |p| DVec2::new(-p.x, -p.y));
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_rotate_270() {
    rectangle_follows(rotate_about_origin("270"), |p| DVec2::new(p.y, -p.x));
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_a_mirror_about_the_x_axis() {
    rectangle_follows(
        |app, slab| {
            select(app, &[slab]);
            for text in ["MIRROR", "0,0", "10,0", "Y"] {
                line(app, text);
            }
        },
        |p| DVec2::new(p.x, -p.y),
    );
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_a_mirror_about_the_y_axis() {
    rectangle_follows(
        |app, slab| {
            select(app, &[slab]);
            for text in ["MIRROR", "0,0", "0,10", "Y"] {
                line(app, text);
            }
        },
        |p| DVec2::new(-p.x, p.y),
    );
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_a_move() {
    rectangle_follows(
        |app, slab| {
            select(app, &[slab]);
            command(app, "MOVE");
            point(app, 0.0, 0.0);
            point(app, 5.0, 3.0);
        },
        |p| p + DVec2::new(5.0, 3.0),
    );
}

#[test]
fn a_rectangles_mark_keeps_its_corner_after_a_rotate_180_of_the_slab_with_its_pieces_kept_as_a_copy() {
    // The copy comes with its pieces, and the level pieces are built again for it.
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", Some((0.7, 0.6)));
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    command(&mut app, "ROTATE");
    point(&mut app, 0.0, 0.0);
    line(&mut app, "C");
    line(&mut app, "180");
    let found = slabs(&app);
    assert_eq!(found.len(), 2);
    near_point(centre_of(&app, found[1]), DVec2::new(-0.7, -0.6));
    near_point(centre_of(&app, found[0]), DVec2::new(0.7, 0.6));
}

#[test]
fn a_scale_of_a_slab_with_a_level_is_refused_and_changes_nothing() {
    // SCALE does not change structural sections, a slab included; the frame's own scaling (the mark
    // keeps its fractions of the longest edge) is pinned in `level.rs`.
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let before = drawing(&app);
    select(&mut app, &[slab]);
    command(&mut app, "SCALE");
    point(&mut app, 0.0, 0.0);
    line(&mut app, "2");
    assert_eq!(drawing(&app), before);
    assert!(
        has_message(&app, "SCALE does not change structural sections"),
        "{:?}",
        app.command_line.history.iter().map(|e| e.text.clone()).collect::<Vec<_>>()
    );
}

#[test]
fn a_picked_mark_follows_a_mirror_that_replaces_the_slab() {
    follows(
        |app, slab| {
            select(app, &[slab]);
            for text in ["MIRROR", "10,0", "10,1", "Y"] {
                line(app, text);
            }
        },
        |p| DVec2::new(20.0 - p.x, p.y),
    );
}

#[test]
fn a_picked_mark_follows_a_reversed_outline() {
    follows(
        |app, slab| {
            select(app, &[slab]);
            command(app, "REVERSE");
        },
        |p| p,
    );
}

#[test]
fn a_picked_mark_follows_a_grip_that_moves_the_first_vertex() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let MarkSpot::At { u, v, edge } = level_of(&app, slab).expect("a level").spot else {
        panic!("a picked place");
    };
    grip_vertex(&mut app, slab, 0, DVec3::new(-0.4, -0.3, 0.0));
    let frame = LevelFrame::restored(&outline(&app, slab), edge).expect("a frame");
    let expected = frame.point_of(u, v);
    near_point(centre_of(&app, slab), expected);
    // The stored place is the one the engineer picked; the edit did not rewrite it.
    assert_eq!(
        level_of(&app, slab).expect("a level").spot,
        MarkSpot::At { u, v, edge }
    );
}

#[test]
fn a_mark_that_drifted_beyond_a_metre_falls_back_to_its_usual_place_with_a_notice() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 3.9)));
    let MarkSpot::At { u, v, edge } = level_of(&app, slab).expect("a level").spot else {
        panic!("a picked place");
    };
    // The two top corners drop to y = 2.2: the picked place, which keeps its offset from the slab's
    // centre, is now 1.08 m above the slab; the slab is still tall enough for the usual place.
    grip_vertex(&mut app, slab, 2, DVec3::new(5.0, 2.2, 0.0));
    grip_vertex(&mut app, slab, 3, DVec3::new(1.0, 2.2, 0.0));
    assert!(
        has_message(&app, "the level mark's place is too far from the slab now"),
        "{:?}",
        app.command_line.history.iter().map(|e| e.text.clone()).collect::<Vec<_>>()
    );
    near_point(
        centre_of(&app, slab),
        thickness_mark_at(&app, slab) + DVec2::new(0.0, 0.67),
    );
    assert_eq!(
        level_of(&app, slab).expect("a level").spot,
        MarkSpot::At { u, v, edge },
        "the record is not rewritten"
    );
}

#[test]
fn a_copy_that_comes_with_its_pieces_keeps_its_level_pieces_once() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 5.0, 3.0);
    line(&mut app, "");
    let found = slabs(&app);
    assert_eq!(found.len(), 2, "the original and its copy");
    let copy = found[1];
    near_point(centre_of(&app, copy), DVec2::new(7.0, 4.5));
    near_point(centre_of(&app, slab), DVec2::new(2.0, 1.5));
    assert_eq!(level_pieces(&app, copy).len(), 5, "no duplicate marks");
    assert_eq!(sunk_hatches(&app, copy).len(), 1);
    assert_eq!(level_pieces(&app, slab).len(), 5);
    assert_eq!(sunk_hatches(&app, slab).len(), 1);
}

#[test]
fn a_mirrored_copy_with_its_pieces_has_its_level_mark_built_again_upright() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    for text in ["MIRROR", "10,0", "10,1", "N"] {
        line(&mut app, text);
    }
    let found = slabs(&app);
    assert_eq!(found.len(), 2);
    let copy = found[1];
    let expected = DVec2::new(18.0, 1.5);
    near_point(centre_of(&app, copy), expected);
    let text = text_of(&app, copy);
    near(text.rotation, 0.0);
    near_point(
        DVec2::new(text.insertion_point.x, text.insertion_point.y),
        expected + DVec2::new(0.30, 0.15),
    );
    assert_eq!(level_pieces(&app, copy).len(), 5);
    assert_eq!(sunk_hatches(&app, copy).len(), 1);
}

#[test]
fn a_rotated_copy_with_its_pieces_has_its_level_mark_built_again_upright() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    command(&mut app, "ROTATE");
    point(&mut app, 0.0, 0.0);
    line(&mut app, "C");
    line(&mut app, "90");
    let found = slabs(&app);
    assert_eq!(found.len(), 2);
    let copy = found[1];
    let expected = DVec2::new(-1.5, 2.0);
    near_point(centre_of(&app, copy), expected);
    let text = text_of(&app, copy);
    near(text.rotation, 0.0);
    near_point(
        DVec2::new(text.insertion_point.x, text.insertion_point.y),
        expected + DVec2::new(0.30, 0.15),
    );
    assert_eq!(level_pieces(&app, copy).len(), 5);
}

#[test]
fn a_copy_of_an_old_slab_with_a_curved_outline_and_no_level_is_not_looked_at_again() {
    // An older drawing's slab (no level, no level piece) came with its pieces and is copied: as
    // before, nothing is rebuilt for it, so an outline the level code cannot frame does not stop
    // the copy.
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    let i = app.active_tab;
    match app.tabs[i].scene.document.get_entity_mut(slab) {
        Some(EntityType::LwPolyline(poly)) => poly.vertices[0].bulge = 0.2,
        _ => panic!("the slab is a polyline"),
    }
    app.tabs[i].scene.bump_geometry();
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    command(&mut app, "COPY");
    point(&mut app, 0.0, 0.0);
    point(&mut app, 8.0, 0.0);
    line(&mut app, "");
    assert_eq!(slabs(&app).len(), 2, "the original and its copy");
}

/// A new drawing next to the others, in metres, with no label style, made the active one.
fn another_drawing(app: &mut OpenCADStudio) {
    let id = 100 + app.tabs.len() as u64;
    app.tabs
        .push(crate::app::document::DocumentTab::new_drawing(id as _));
    let i = app.tabs.len() - 1;
    app.active_tab = i;
    app.tabs[i].scene.document.header.insertion_units = 6;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
}

#[test]
fn a_slab_pasted_with_its_level_pieces_into_another_drawing_has_them_built_there_in_one_undo_step() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.45", Some((2.0, 1.5)));
    let source = drawing(&app);
    let mut everything = all_pieces(&app, slab);
    everything.push(slab);
    select(&mut app, &everything);
    command(&mut app, "COPYCLIP");
    another_drawing(&mut app);
    assert!(!doc(&app).text_styles.contains("Beam Mark Text EN"));
    let empty = drawing(&app);
    let count = steps(&mut app);
    command(&mut app, "PASTECLIP");
    point(&mut app, 10.0, 0.0);
    let found = slabs(&app);
    assert_eq!(found.len(), 1, "the pasted slab");
    let pasted = found[0];
    let level = level_of(&app, pasted).expect("the level came with the slab");
    near(level.cm, -45.0);
    assert!(matches!(level.spot, MarkSpot::At { .. }));
    assert_eq!(level_pieces(&app, pasted).len(), 5, "one mark, not two");
    assert_eq!(sunk_hatches(&app, pasted).len(), 1);
    assert_eq!(text_of(&app, pasted).value, "-0.45");
    assert_eq!(text_of(&app, pasted).style, "Beam Mark Text EN");
    assert!(
        doc(&app).text_styles.contains("Beam Mark Text EN"),
        "the text style the mark needs is in the drawing it was pasted into"
    );
    let frame = LevelFrame::restored(
        &outline(&app, pasted),
        match level.spot {
            MarkSpot::At { edge, .. } => edge,
            MarkSpot::Centre => unreachable!(),
        },
    )
    .expect("a frame");
    let MarkSpot::At { u, v, .. } = level.spot else {
        unreachable!()
    };
    near_point(centre_of(&app, pasted), frame.point_of(u, v));
    assert_eq!(steps(&mut app), count + 1, "one undo step");
    line(&mut app, "U");
    assert_eq!(drawing(&app), empty, "the paste, its marks and the style are all taken back");
    assert!(!doc(&app).text_styles.contains("Beam Mark Text EN"));
    // The drawing it came from is as it was.
    app.active_tab = 0;
    assert_eq!(drawing(&app), source);
}

#[test]
fn changing_the_slab_type_moves_the_sunk_hatch_with_it_and_keeps_the_level_mark() {
    use crate::structural::SlabType;
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    strlevel(&mut app, slab, "-0.30", Some((0.7, 0.6)));
    assert_eq!(sunk_hatches(&app, slab).len(), 1);
    assert!(parts(&app, slab, PieceKind::Ribs).is_empty());
    for (kind, sunk, ribbed) in [
        (SlabType::HollowX, 0, true),
        (SlabType::Flat, 1, false),
        (SlabType::HollowXY, 0, true),
        (SlabType::Solid, 1, false),
    ] {
        select(&mut app, &[slab]);
        let _ = app.update(Message::PropGeomChoiceChanged {
            field: "struct_slab_type",
            value: kind.label().to_owned(),
        });
        assert_eq!(sunk_hatches(&app, slab).len(), sunk, "{kind:?}");
        assert_eq!(!parts(&app, slab, PieceKind::Ribs).is_empty(), ribbed, "{kind:?}");
        assert_eq!(level_pieces(&app, slab).len(), 5, "{kind:?}: one level mark");
        assert_eq!(text_of(&app, slab).value, "-0.30", "{kind:?}");
        near_point(centre_of(&app, slab), DVec2::new(0.7, 0.6));
        assert_eq!(level_of(&app, slab).map(|level| level.cm), Some(-30.0), "{kind:?}");
    }
}

fn grip_vertex(app: &mut OpenCADStudio, handle: Handle, vertex: usize, to: DVec3) {
    let i = app.active_tab;
    let origin = match doc(app).get_entity(handle).expect("gripped entity") {
        EntityType::LwPolyline(poly) => {
            let from = poly.vertices[vertex].location;
            DVec3::new(from.x, from.y, poly.elevation)
        }
        _ => panic!("a polyline"),
    };
    let _ = app.run_command_line("ZOOM EXTENTS");
    app.tabs[i].active_grip = Some(GripEdit::single(handle, vertex, false, origin));
    let cursor = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(to, Rectangle::with_size(Size::new(800.0, 600.0)))
        .expect("point in view");
    let _ = app.on_grip_move_exact(Point::new(cursor.x, cursor.y), to);
    let _ = app.update(Message::ViewportLeftRelease);
}

// The Properties level edit keeps a mark place; the ribbon and the panel are in options_tests.

#[test]
fn a_properties_level_edit_keeps_the_marks_place_and_one_undo_step() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &TRAPEZOID);
    strlevel(&mut app, slab, "-0.30", Some((2.0, 1.5)));
    let spot = level_of(&app, slab).expect("a level").spot;
    select(&mut app, &[slab]);
    let count = steps(&mut app);
    type_in(&mut app, "struct_level", "-0.45");
    assert_eq!(steps(&mut app), count + 1);
    let level = level_of(&app, slab).expect("a level");
    near(level.cm, -45.0);
    assert_eq!(level.spot, spot, "the mark keeps its place");
    near_point(centre_of(&app, slab), DVec2::new(2.0, 1.5));
    assert_eq!(text_of(&app, slab).value, "-0.45");
    type_in(&mut app, "struct_level", "0");
    assert_eq!(level_of(&app, slab), None);
    assert!(level_pieces(&app, slab).is_empty());
}

/// A slab's pick area stands for the slab when STRLEVEL looks for the selected slabs: alone it is the slab, with the
/// slab or twice it still counts the slab once.
#[test]
fn a_slabs_pick_area_stands_for_the_slab_in_the_level_selection() {
    let mut app = fresh_app(6);
    let slab = draw_slab(&mut app, "Solid", &ROOM);
    let area = all_pieces(&app, slab)
        .into_iter()
        .find(|handle| {
            matches!(
                StructRecord::read(doc(&app), *handle),
                Ok(Some(StructRecord::Piece { part: PieceKind::SlabArea, .. }))
            )
        })
        .expect("the slab has its pick area");
    let scene = &app.tabs[app.active_tab].scene;
    use crate::modules::structure::level::slabs_of;
    assert_eq!(slabs_of(scene, &[area]), vec![(slab, None)]);
    assert_eq!(slabs_of(scene, &[area, slab, area]), vec![(slab, None)]);
    // Another piece of the slab is no slab.
    let mark = all_pieces(&app, slab).into_iter().find(|handle| *handle != area).expect("another piece");
    assert!(slabs_of(scene, &[mark]).is_empty());
}
