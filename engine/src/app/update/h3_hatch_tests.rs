//! H3-A: HATCH's command-line options at AutoCAD -HATCH parity. The top prompt,
//! Properties, Advanced and Origin are driven one token at a time, as the
//! keyboard drives them, and the committed hatches are read back. The AutoCAD
//! references are plan/autocad/ref/c-user-45-double.dxf (user-defined pattern,
//! double hatch), f-origin-3-4.dxf (origin 3,4) and the LIST logs in
//! plan/autocad/logs (areas, origins, gap, island detection, remove boundaries).

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{refused, succeeds};
use crate::command::StepInput;
use crate::entities::hatch::boundary_area;
use codec::entities::{Circle, HatchPatternType, Line};
use codec::types::Vector3;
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

fn add_line(app: &mut OpenCADStudio, start: (f64, f64), end: (f64, f64)) -> Handle {
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::new(start.0, start.1, 0.0),
        Vector3::new(end.0, end.1, 0.0),
    )))
}

/// The four edges of an axis-aligned rectangle, as separate line objects.
fn add_rectangle(app: &mut OpenCADStudio, x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<Handle> {
    let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
    (0..4)
        .map(|index| add_line(app, corners[index], corners[(index + 1) % 4]))
        .collect()
}

fn add_circle(app: &mut OpenCADStudio, centre: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(centre.0, centre.1, 0.0);
    circle.radius = radius;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

/// Every HATCH in the drawing, in document order.
fn hatches(app: &OpenCADStudio) -> Vec<codec::entities::Hatch> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect()
}

/// The option chips of the active command, as (label, keyword) pairs.
fn chips(app: &OpenCADStudio) -> Vec<(String, String)> {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|command| {
            command
                .options()
                .into_iter()
                .map(|option| (option.label, option.keyword))
                .collect()
        })
        .unwrap_or_default()
}

fn prompt_of(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

/// The command-line texts reported since `before` entries were in the history.
fn reported_since(app: &OpenCADStudio, before: usize) -> Vec<String> {
    app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1.0e-6 * expected.abs(),
        "{what}: area {actual} != {expected}"
    );
}

fn pick(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn enter(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

/// The 100 x 60 rectangle with the circle of radius 15 at (50,30), and a circle of
/// radius 5 at the same centre when `nested`.
fn island_drawing(app: &mut OpenCADStudio, nested: bool) {
    add_rectangle(app, 0.0, 0.0, 100.0, 60.0);
    add_circle(app, (50.0, 30.0), 15.0);
    if nested {
        add_circle(app, (50.0, 30.0), 5.0);
    }
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
}

/// The rectangle whose left edge stops 0.5 short of its bottom-left corner and
/// whose bottom edge starts 0.5 short of it.
fn gapped_rectangle(app: &mut OpenCADStudio) {
    add_line(app, (0.0, 60.0), (0.0, 0.5));
    add_line(app, (0.5, 0.0), (100.0, 0.0));
    add_line(app, (100.0, 0.0), (100.0, 60.0));
    add_line(app, (100.0, 60.0), (0.0, 60.0));
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
}

/// The top prompt's chips, as AutoCAD's -HATCH offers them.
fn top_chips() -> Vec<(String, String)> {
    [
        ("Properties", "P"),
        ("Select objects", "S"),
        ("Draw boundary", "W"),
        ("Remove boundaries", "B"),
        ("Advanced", "A"),
        ("Draw order", "DR"),
        ("Origin", "O"),
        ("ANnotative", "AN"),
        ("Hatch color", "CO"),
        ("Layer", "LA"),
        ("Transparency", "T"),
        ("Inherit", "I"),
    ]
    .map(|(label, keyword)| (label.to_string(), keyword.to_string()))
    .to_vec()
}

fn chip(label: &str, keyword: &str) -> (String, String) {
    (label.to_string(), keyword.to_string())
}

fn hatch_pattern_origin(hatch: &codec::entities::Hatch) -> [f64; 2] {
    let origin = hatch.pattern_origin();
    [origin.x, origin.y]
}

// H3-A item 1. AutoCAD (plan/autocad/scripts/c-user-45-double.scr): a circle R50,
// `P U 45 2 Y` (user-defined, angle 45, spacing 2, double), internal point 0,0.
// The committed hatch is the reference's _USER pattern: two lines, at 45 and 135
// degrees, both based at the origin, offset by the spacing across the line, and
// the area of the circle (LIST: Area 7853.9816).
#[test]
fn user_defined_double_hatch_matches_the_autocad_reference() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    assert_eq!(chips(&app), top_chips(), "the top prompt offers AutoCAD's options");
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    assert!(prompt_of(&app).contains("Enter a pattern name"), "{}", prompt_of(&app));
    assert_eq!(
        chips(&app),
        vec![
            chip("?", "?"),
            chip("Solid", "S"),
            chip("User defined", "U"),
            chip("Gradient", "G"),
        ],
        "the pattern prompt's chips"
    );
    succeeds(&mut app, |a| a.feed_active_cmd("U"));
    assert!(prompt_of(&app).contains("angle for crosshatch lines"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("45"));
    assert!(prompt_of(&app).contains("spacing between the lines"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    assert!(prompt_of(&app).contains("Double hatch area"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    assert_eq!(chips(&app), top_chips(), "back at the top prompt after Double");
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("Normal"));
    enter(&mut app);
    assert_eq!(chips(&app), top_chips(), "Enter leaves Advanced for the top prompt");
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);

    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    let hatch = &committed[0];
    assert_close(boundary_area(hatch), 7853.9816, "the circle's area");
    assert_eq!(hatch.pattern.name, "_USER");
    assert_eq!(hatch.pattern_type, HatchPatternType::UserDefined);
    assert!(hatch.is_double, "the double flag (DXF 77) is set");
    assert_eq!(hatch.pattern_scale, 2.0);
    // Angles, spacings and offsets are held in the model's f32 pattern fields, so
    // they are compared to 1e-6; base points are the origin exactly.
    assert!((hatch.pattern_angle - 45f64.to_radians()).abs() < 1.0e-6);
    assert_eq!(hatch.pattern.lines.len(), 2, "two families, as the reference");
    let root2 = 2f64.sqrt();
    let expected: [(f64, [f64; 2], [f64; 2]); 2] = [
        (45.0, [0.0, 0.0], [-root2, root2]),
        (135.0, [0.0, 0.0], [-root2, -root2]),
    ];
    for (line, (angle, base, offset)) in hatch.pattern.lines.iter().zip(expected) {
        assert!((line.angle - angle.to_radians()).abs() < 1.0e-6, "angle {}", line.angle);
        assert!((line.base_point.x - base[0]).abs() < 1.0e-9);
        assert!((line.base_point.y - base[1]).abs() < 1.0e-9);
        assert!((line.offset.x - offset[0]).abs() < 1.0e-6, "offset x {}", line.offset.x);
        assert!((line.offset.y - offset[1]).abs() < 1.0e-6, "offset y {}", line.offset.y);
        assert!(line.dash_lengths.is_empty(), "solid lines have no dashes");
    }
    assert_eq!(hatch_pattern_origin(hatch), [0.0, 0.0]);

    // The DXF round trip keeps the pattern type, the double flag and the lines.
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let doc = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let reread: Vec<codec::entities::Hatch> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(reread.len(), 1);
    let back = &reread[0];
    assert_eq!(back.pattern_type, HatchPatternType::UserDefined);
    assert!(back.is_double);
    assert_eq!(back.pattern.lines.len(), 2);
    assert_close(boundary_area(back), 7853.9816, "the area after the round trip");
}

// AutoCAD (plan/autocad/scripts/f-origin-3-4.scr): ANSI31 at scale 1 angle 0, the
// origin set to 3,4 without storing it, internal point 0,0. The reference's line
// is at 45 degrees, based at 3,4, offset 0.0884 across; the area is 7853.9816.
#[test]
fn origin_set_to_a_point_becomes_the_pattern_base_as_autocad() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("ANSI31"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("0"));
    assert_eq!(chips(&app), top_chips());
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    assert_eq!(
        chips(&app),
        vec![
            chip("Use current origin", "U"),
            chip("Set new origin", "S"),
            chip("Default to boundary extents", "D"),
        ],
        "the origin prompt's chips"
    );
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    assert!(prompt_of(&app).contains("Select point"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("3,4"));
    assert!(prompt_of(&app).contains("Store as default origin"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    assert_eq!(chips(&app), top_chips());
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("Normal"));
    enter(&mut app);
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);

    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    let hatch = &committed[0];
    assert_close(boundary_area(hatch), 7853.9816, "the circle's area");
    assert_eq!(hatch.pattern.name, "ANSI31");
    assert_eq!(hatch.pattern_type, HatchPatternType::Predefined);
    assert_eq!(hatch.pattern.lines.len(), 1, "ANSI31 has one family");
    let line = &hatch.pattern.lines[0];
    // The reference is an imperial drawing (spacing 0.125, offset 0.0884); TYREX's
    // ANSI31 is the metric catalog entry, 25.4 times larger, so the offset is
    // compared in the same units. The base point is the origin, exactly.
    const METRIC_PER_IMPERIAL: f64 = 25.4;
    assert!((line.angle - 45f64.to_radians()).abs() < 1.0e-6);
    assert!((line.base_point.x - 3.0).abs() < 1.0e-9, "base x {}", line.base_point.x);
    assert!((line.base_point.y - 4.0).abs() < 1.0e-9, "base y {}", line.base_point.y);
    let offset = 0.0883883476483185 * METRIC_PER_IMPERIAL;
    assert!((line.offset.x + offset).abs() < 1.0e-6, "{}", line.offset.x);
    assert!((line.offset.y - offset).abs() < 1.0e-6, "{}", line.offset.y);
    assert_eq!(hatch_pattern_origin(hatch), [3.0, 4.0]);
    assert_eq!(
        app.tabs[i].scene.document.hatch_origin(),
        [0.0, 0.0],
        "Store as default origin No leaves HPORIGIN"
    );
}

// AutoCAD's default-to-extents origin is the lower-left corner of the boundary
// (LIST: Origin X=10 Y=20 for a rectangle from 10,20 to 110,80). Store as default
// origin Yes updates HPORIGIN; No leaves it.
#[test]
fn default_to_extents_sets_the_corner_and_store_decides_hporigin() {
    for (answer, stored) in [("Y", [10.0, 20.0]), ("N", [0.0, 0.0])] {
        let mut app = fresh_app();
        add_rectangle(&mut app, 10.0, 20.0, 110.0, 80.0);
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("O"));
        succeeds(&mut app, |a| a.feed_active_cmd("D"));
        assert!(
            prompt_of(&app).contains("bottom Left/bottom Right"),
            "{answer}: {}",
            prompt_of(&app)
        );
        assert_eq!(
            chips(&app),
            vec![
                chip("bottom Left", "L"),
                chip("bottom Right", "R"),
                chip("top rIght", "I"),
                chip("top lEft", "E"),
                chip("Center", "C"),
            ]
        );
        succeeds(&mut app, |a| a.feed_active_cmd("L"));
        succeeds(&mut app, |a| a.feed_active_cmd(answer));
        assert_eq!(chips(&app), top_chips(), "{answer}: back at the top prompt");
        pick(&mut app, 50.0, 50.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{answer}: one hatch");
        assert_eq!(hatch_pattern_origin(&committed[0]), [10.0, 20.0], "{answer}: the hatch origin");
        assert_eq!(
            app.tabs[i].scene.document.hatch_origin(),
            stored,
            "{answer}: HPORIGIN"
        );
    }
}

// Advanced's menu lists its options with their current values, and Enter goes
// back to the top prompt.
#[test]
fn advanced_menu_lists_its_options_with_their_values() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    assert!(prompt_of(&app).contains("Enter an option"), "{}", prompt_of(&app));
    assert_eq!(
        chips(&app),
        vec![
            chip("Boundary set: Everything", "B"),
            chip("Retain boundary: No", "R"),
            chip("Island detection: Yes", "I"),
            chip("Style: Normal", "S"),
            chip("Associativity: Yes", "A"),
            chip("Gap tolerance: 0", "G"),
            chip("Separate hatches: No", "H"),
            chip("Back", ""),
        ]
    );
    enter(&mut app);
    assert_eq!(chips(&app), top_chips());
}

// AutoCAD: `A S Normal` then Enter, on the nested drawing, internal point 10,10.
// Normal fills the ring and the island R5 (LIST 5371.6815); Outer does not.
#[test]
fn advanced_style_then_enter_returns_and_fills_as_autocad() {
    for (style, expected) in [("Normal", 5371.6815), ("Outer", 5293.1417)] {
        let mut app = fresh_app();
        island_drawing(&mut app, true);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("A"));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        assert!(prompt_of(&app).contains("hatching style"), "{}", prompt_of(&app));
        succeeds(&mut app, |a| a.feed_active_cmd(style));
        assert!(prompt_of(&app).contains("Enter an option"), "{style}: back to Advanced");
        enter(&mut app);
        pick(&mut app, 10.0, 10.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{style}: one hatch");
        assert_close(boundary_area(&committed[0]), expected, style);
    }
}

// AutoCAD: `A G 1` then Enter on the gapped rectangle, internal point 10,10 gives
// Area 6000.0000 (plan/autocad/logs/g-gap-tol-1.log).
#[test]
fn advanced_gap_tolerance_closes_the_gapped_rectangle_as_autocad() {
    let mut app = fresh_app();
    gapped_rectangle(&mut app);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    assert!(prompt_of(&app).contains("gap tolerance"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    enter(&mut app);
    assert_eq!(app.tabs[i].scene.document.hatch_gap_tolerance(), 1.0);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "the gap closes into one hatch");
    assert_close(boundary_area(&committed[0]), 6000.0000, "gap tolerance 1");
}

// AutoCAD (plan/autocad/logs/h2r-retain-nested-outer.log): Retain derived
// boundaries on the Outer hatch of the nested drawing keeps three boundary
// polylines and the hatch area is 5293.1417.
#[test]
fn advanced_retain_boundary_keeps_one_polyline_per_loop() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let before = polyline_count(&app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("R"));
    assert!(prompt_of(&app).contains("Retain derived boundaries"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("Outer"));
    enter(&mut app);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_close(boundary_area(&committed[0]), 5293.1417, "Outer with boundaries kept");
    assert_eq!(polyline_count(&app) - before, 3, "one boundary per loop, islands included");
}

/// The polylines in the active drawing.
fn polyline_count(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::LwPolyline(_)))
        .count()
}

// AutoCAD (plan/autocad/logs/q-islandN2.log): Island detection No finds no
// island, so the internal point 10,10 fills the outer loop alone: 6000.0000.
#[test]
fn island_detection_no_fills_the_outer_loop_only_as_autocad() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("I"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    assert!(prompt_of(&app).contains("ray casting"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    assert!(prompt_of(&app).contains("Enter an option"), "{}", prompt_of(&app));
    enter(&mut app);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_close(boundary_area(&committed[0]), 6000.0000, "island detection No");
}

// Advanced's Associativity answer reaches the hatch: No makes it non-associative.
#[test]
fn advanced_associativity_answer_reaches_the_hatch() {
    let mut app = fresh_app();
    island_drawing(&mut app, false);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    assert!(prompt_of(&app).contains("associativity"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    enter(&mut app);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert!(!committed[0].is_associative, "No leaves the hatch unassociated");
}

// AutoCAD (plan/autocad/logs/r-remove-a.log and s-remove-all.log): Remove
// Boundaries takes the boundary objects of a selection. Selecting the nested
// drawing and removing the island R5 at 55,30 leaves the Outer result 5293.1417.
#[test]
fn remove_boundaries_drops_the_picked_island_from_a_selection() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
    handles.push(add_circle(&mut app, (50.0, 30.0), 15.0));
    let island = add_circle(&mut app, (50.0, 30.0), 5.0);
    handles.push(island);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
    assert!(prompt_of(&app).contains("Specify internal point"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("R"));
    assert!(prompt_of(&app).contains("Select objects to remove"), "{}", prompt_of(&app));
    pick(&mut app, 55.0, 30.0);
    enter(&mut app);
    assert!(prompt_of(&app).contains("Specify internal point"), "{}", prompt_of(&app));
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    assert_close(boundary_area(&committed[0]), 5293.1417, "the island is removed");
}

// AutoCAD: Remove Boundaries on internal-point regions changes nothing (the hatch
// stays 5371.6815); TYREX names why nothing is removed.
#[test]
fn remove_boundaries_on_internal_point_regions_is_named_and_changes_nothing() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 10.0, 10.0);
    let before = app.command_line.history.len();
    refused(&mut app, "No boundaries have been created to remove.", |a| a.feed_active_cmd("R"));
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("No boundaries have been created to remove.")),
        "{:?}",
        reported_since(&app, before)
    );
    assert!(prompt_of(&app).contains("Specify internal point"), "{}", prompt_of(&app));
    enter(&mut app);
    assert_close(boundary_area(&hatches(&app)[0]), 5371.6815, "nothing removed");
}

// Undo at the pick prompt drops the last picked region: two picks, then Undo, leave
// the first region, which is the 5371.6815 Normal hatch.
#[test]
fn undo_after_two_picks_leaves_one_region() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 10.0, 10.0);
    pick(&mut app, 50.0, 30.0);
    // The prompt no longer counts the regions (AutoCAD shows none), so Undo is offered
    // while there is a region to undo, and the committed hatch shows what is left.
    assert!(chips(&app).contains(&chip("Undo", "U")), "{:?}", chips(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("U"));
    assert!(chips(&app).contains(&chip("Undo", "U")), "{:?}", chips(&app));
    enter(&mut app);
    assert_close(boundary_area(&hatches(&app)[0]), 5371.6815, "the first region remains");
}

// Properties: `?` lists the pattern names on the command line and keeps the prompt;
// Gradient opens the gradient name prompt (H3-C item 1); Solid returns to the top
// prompt at once.
#[test]
fn properties_question_gradient_and_solid() {
    let mut app = fresh_app();
    island_drawing(&mut app, false);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    let before = app.command_line.history.len();
    succeeds(&mut app, |a| a.feed_active_cmd("?"));
    let listed = reported_since(&app, before).join(" ");
    assert!(listed.contains("ANSI31") && listed.contains("SOLID"), "{listed}");
    assert!(prompt_of(&app).contains("Enter a pattern name"), "{}", prompt_of(&app));

    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    assert!(prompt_of(&app).contains("Enter a gradient name"), "{}", prompt_of(&app));

    let mut app = fresh_app();
    island_drawing(&mut app, false);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    assert_eq!(chips(&app), top_chips(), "Solid returns to the top prompt");
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert!(committed[0].is_solid, "Solid makes a solid hatch");
}

// The one-line script form `P name` still sets the pattern and stays at the top
// prompt, without the scale and angle prompts.
#[test]
fn one_line_pattern_form_stays_at_the_top_prompt() {
    let mut app = fresh_app();
    island_drawing(&mut app, false);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P ANSI31"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    assert_eq!(hatches(&app)[0].pattern.name, "ANSI31");
}

// Draw boundary asks Retain polyline boundary first. Yes keeps the polygon as a
// polyline boundary with the hatch; the area is the polygon's.
#[test]
fn draw_boundary_retains_its_polyline_when_asked() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("W"));
    assert!(prompt_of(&app).contains("Retain polyline boundary"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    let before = polyline_count(&app);
    pick(&mut app, 0.0, 0.0);
    pick(&mut app, 100.0, 0.0);
    pick(&mut app, 100.0, 60.0);
    pick(&mut app, 0.0, 60.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_close(boundary_area(&committed[0]), 6000.0, "the drawn polygon");
    assert_eq!(polyline_count(&app) - before, 1, "the polyline boundary is kept");
}

// Select objects is answered by the selection, and Enter at the top prompt makes
// the hatch from it: the default island style, Normal, fills the ring of the
// rectangle with the circle as its hole.
#[test]
fn select_objects_chips_and_selection_make_the_hatch() {
    let mut app = fresh_app();
    let mut handles = add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    handles.push(add_circle(&mut app, (10.0, 10.0), 4.0));
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
    assert!(chips(&app).contains(&chip("Advanced", "A")), "{:?}", chips(&app));
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_close(boundary_area(&committed[0]), 400.0 - 16.0 * std::f64::consts::PI, "ring");
}

// Boundary set New in Advanced selects the objects and returns to Advanced; Everything
// clears the selection.
#[test]
fn boundary_set_new_selects_and_returns_to_advanced() {
    let mut app = fresh_app();
    let handles = add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("B"));
    assert_eq!(chips(&app), vec![chip("New", "N"), chip("Everything", "E")]);
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
    assert!(prompt_of(&app).contains("Enter an option"), "{}", prompt_of(&app));
    enter(&mut app);
    assert!(
        chips(&app).starts_with(&top_chips()),
        "Enter returns to the top prompt: {:?}",
        chips(&app)
    );
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_close(boundary_area(&committed[0]), 400.0, "the selected rectangle");
}

// Typed origin prompts reject a value that is not a point or a corner by name.
#[test]
fn origin_refuses_what_it_cannot_read() {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 20.0, 20.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    let before = app.command_line.history.len();
    refused(&mut app, "\"TEN\" is not a point.", |a| a.feed_active_cmd("ten"));
    assert!(
        reported_since(&app, before).iter().any(|text| text.contains("\"TEN\" is not a point.")),
        "{:?}",
        reported_since(&app, before)
    );
    assert!(prompt_of(&app).contains("Select point"), "{}", prompt_of(&app));
    assert_eq!(app.tabs[i].scene.document.hatch_origin(), [0.0, 0.0]);
}

/// A single-line TEXT entity at `at`, of `height`, as TEXT makes it.
fn add_text(app: &mut OpenCADStudio, value: &str, at: (f64, f64), height: f64) {
    let i = app.active_tab;
    let mut text = codec::entities::Text::new();
    text.value = value.to_string();
    text.insertion_point = codec::types::Vector3::new(at.0, at.1, 0.0);
    text.height = height;
    app.tabs[i].scene.add_entity(EntityType::Text(text));
}

// AutoCAD 2027 (plan/autocad/logs/h3c-i3-text-normal2.log, h3c-i3-text-ignore.log): a 100 x 60
// rectangle with TEXT ABC (height 5 at 20,20) inside gives Area 6000.0000 in Normal, Outer and
// Ignore. AutoCAD also keeps the text box as a loop (92 = 24), which its area does not take off.
#[test]
fn text_inside_the_region_keeps_the_hatch_area_in_each_style_as_autocad() {
    for (style, keyword) in [("Normal", "N"), ("Outer", "O"), ("Ignore", "I")] {
        let mut app = fresh_app();
        add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
        add_text(&mut app, "ABC", (20.0, 20.0), 5.0);
        let i = app.active_tab;
        app.tabs[i].scene.fit_all();
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("A"));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        succeeds(&mut app, |a| a.feed_active_cmd(keyword));
        enter(&mut app);
        pick(&mut app, 10.0, 10.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{style}: one hatch");
        assert_close(
            boundary_area(&committed[0]),
            6000.0,
            style,
        );
    }
}

/// The rings of a render model: NaN marks the gap between two rings.
fn ring_count(boundary: &[[f32; 2]]) -> usize {
    if boundary.is_empty() {
        return 0;
    }
    boundary.iter().filter(|point| point[0].is_nan()).count() + 1
}

/// The render model the committed hatch draws.
fn drawn_rings(app: &OpenCADStudio, handle: Handle) -> usize {
    ring_count(&app.tabs[app.active_tab].scene.hatches[&handle].boundary)
}

/// The text box loop of a committed hatch: its four edge corners, in the order the edges give.
fn text_box_corners(hatch: &codec::entities::Hatch) -> Vec<[f64; 2]> {
    hatch.paths[1]
        .edges
        .iter()
        .filter_map(|edge| match edge {
            codec::entities::BoundaryEdge::Line(line) => Some([line.start.x, line.start.y]),
            _ => None,
        })
        .collect()
}

// AutoCAD 2027 (plan/autocad/logs/h3c-c2-c-glyphs.log): a TEXT box loop has a margin of a quarter
// of the ink height on every side, stored with flags 24. TYREX's own I is a zero-width stroke at
// the insertion, so the box is 2.5 each side of it and 2.5 above and below the 10 high ink
// (AutoCAD's I is 3.88 wide; the glyphs differ, the margin rule does not).
#[test]
fn text_island_loop_is_stored_with_autocads_textbox_flags_and_margin() {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
    add_text(&mut app, "I", (20.0, 20.0), 10.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    enter(&mut app);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    assert_eq!(committed[0].paths.len(), 2, "the region and its text box");
    assert_eq!(committed[0].paths[1].flags.bits(), 24, "AutoCAD's TEXTBOX | OUTERMOST");
    let corners = text_box_corners(&committed[0]);
    assert_eq!(corners.len(), 4, "four line edges");
    let (low, high) = (
        corners.iter().fold([f64::MAX; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]),
        corners.iter().fold([f64::MIN; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]),
    );
    assert_close(low[1], 17.5, "box bottom: 2.5 below the baseline");
    assert_close(high[1], 32.5, "box top: 2.5 above the cap");
    assert_close(low[0], 17.5, "box left: 2.5 left of the insertion");
    assert_close(high[0], 22.5, "box right: 2.5 right of the zero-width ink");
    assert_close(boundary_area(&committed[0]), 6000.0, "the text box is not in the area");
}

// The drawn gap follows the style: Normal and Outer leave the text box empty, Ignore fills
// through it; the reloaded DXF draws the same rings.
#[test]
fn text_island_is_a_gap_in_normal_and_outer_and_filled_in_ignore() {
    for (keyword, rings) in [("N", 2), ("O", 2), ("I", 1)] {
        let mut app = fresh_app();
        add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
        add_text(&mut app, "I", (20.0, 20.0), 10.0);
        let i = app.active_tab;
        app.tabs[i].scene.fit_all();
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("A"));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        succeeds(&mut app, |a| a.feed_active_cmd(keyword));
        enter(&mut app);
        pick(&mut app, 10.0, 10.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{keyword}: one hatch");
        let handle = committed[0].common.handle;
        assert_eq!(drawn_rings(&app, handle), rings, "{keyword}: rings drawn");
        let reloaded = crate::scene::Scene::hatch_model_from_dxf(&committed[0], [0.0; 4])
            .expect("the hatch reloads");
        assert_eq!(ring_count(&reloaded.boundary), rings, "{keyword}: rings reloaded");
    }
}

/// A TEXT entity of `value` at `at`, `height` high, turned `degrees` (counter-clockwise).
fn add_turned_text(app: &mut OpenCADStudio, value: &str, at: (f64, f64), height: f64, degrees: f64) {
    let i = app.active_tab;
    let mut text = codec::entities::Text::new();
    text.value = value.to_string();
    text.insertion_point = codec::types::Vector3::new(at.0, at.1, 0.0);
    text.height = height;
    text.rotation = degrees.to_radians();
    app.tabs[i].scene.add_entity(EntityType::Text(text));
}

// AutoCAD 2027 (plan/autocad/logs/h3c-c2-b-wg-rot30.log): the same text rotated 30 degrees has the
// box of the unrotated text turned with it about the insertion point. TYREX's text box turns the same
// way: the corners of Wg at 30 degrees are those of Wg at 0 degrees turned by 30 degrees.
#[test]
fn text_island_box_turns_with_the_text_as_autocad() {
    let island = |degrees: f64| {
        let mut app = fresh_app();
        add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
        add_turned_text(&mut app, "Wg", (30.0, 15.0), 10.0, degrees);
        let i = app.active_tab;
        app.tabs[i].scene.fit_all();
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("A"));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        succeeds(&mut app, |a| a.feed_active_cmd("N"));
        enter(&mut app);
        pick(&mut app, 10.0, 10.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(committed[0].paths.len(), 2, "the text box is a loop");
        text_box_corners(&committed[0])
    };
    let flat = island(0.0);
    let turned = island(30.0);
    let (sin, cos) = 30f64.to_radians().sin_cos();
    for (corner, expected) in turned.iter().zip(flat.iter()) {
        let (dx, dy) = (expected[0] - 30.0, expected[1] - 15.0);
        let want = [30.0 + dx * cos - dy * sin, 15.0 + dx * sin + dy * cos];
        assert!(
            (corner[0] - want[0]).abs() < 1e-6 && (corner[1] - want[1]).abs() < 1e-6,
            "corner {corner:?} is {want:?}"
        );
    }
}

/// An MTEXT of `value` with its insertion point at `at`, `height` high, in a frame 100 wide; `set`
/// picks the attachment, rotation and spacing.
fn add_mtext(
    app: &mut OpenCADStudio,
    value: &str,
    at: (f64, f64),
    height: f64,
    set: impl FnOnce(&mut codec::entities::MText),
) {
    let i = app.active_tab;
    let mut mtext = codec::entities::MText::new();
    mtext.value = value.to_string();
    mtext.insertion_point = Vector3::new(at.0, at.1, 0.0);
    mtext.height = height;
    mtext.rectangle_width = 100.0;
    set(&mut mtext);
    app.tabs[i].scene.add_entity(EntityType::MText(mtext));
}

/// HATCH Normal with the internal point (10,10) in a 0..500 x 0..200 rectangle holding one MTEXT, as
/// the keyboard types it. Returns the text box loop it leaves.
/// The text box loop of an MTEXT's HATCH, and the hatch area (the text box is not taken off it).
fn mtext_box_loop(
    value: &str,
    set: impl FnOnce(&mut codec::entities::MText),
    at: (f64, f64),
) -> (Vec<[f64; 2]>, f64) {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 500.0, 200.0);
    add_mtext(&mut app, value, at, 10.0, set);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    enter(&mut app);
    pick(&mut app, 10.0, 10.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    assert_eq!(committed[0].paths.len(), 2, "the region and its text box");
    assert_eq!(
        committed[0].paths[1].flags.bits(),
        24,
        "AutoCAD's TEXTBOX | OUTERMOST"
    );
    (
        text_box_corners(&committed[0]),
        boundary_area(&committed[0]),
    )
}

/// The bounds of a text box loop: (x low, x high, y low, y high).
fn loop_bounds(corners: &[[f64; 2]]) -> (f64, f64, f64, f64) {
    let low = corners
        .iter()
        .fold([f64::MAX; 2], |a, p| [a[0].min(p[0]), a[1].min(p[1])]);
    let high = corners
        .iter()
        .fold([f64::MIN; 2], |a, p| [a[0].max(p[0]), a[1].max(p[1])]);
    (low[0], high[0], low[1], high[1])
}

fn assert_near(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1.0e-4,
        "{what}: {actual} != {expected}"
    );
}

fn attached_at(
    set_attachment: codec::entities::AttachmentPoint,
) -> impl FnOnce(&mut codec::entities::MText) {
    move |m| m.attachment_point = set_attachment
}

// AutoCAD 2027 (plan/autocad/logs/h3c-c3-m3-options.log, m4-content.log, m5-justify.log): an MTEXT box
// loop is placed by its attachment point, and its height follows the text height, the line count and
// the line pitch, not the glyphs. These y bounds are AutoCAD's for "I" content, at height 10. TYREX's
// glyphs give the same box for TL-attached text, which is checked here.
#[test]
fn mtext_box_height_follows_the_attachment_and_the_lines_as_autocad() {
    use codec::entities::AttachmentPoint as A;
    // MC "I" at (70, 35): AutoCAD y 24.539563 to 45.146658.
    let (corners, _) = mtext_box_loop("I", attached_at(A::MiddleCenter), (70.0, 35.0));
    let (_, _, low, high) = loop_bounds(&corners);
    assert_near(low, 24.539563, "MC I: bottom");
    assert_near(high, 45.146658, "MC I: top");
    // TL "I" and TL "II\PI" at 2x spacing from (410, 50): AutoCAD y 1.206230 to 55.146658.
    let (corners, _) = mtext_box_loop("I\\PI", |m| m.line_spacing_factor = 2.0, (410.0, 50.0));
    let (_, _, low, high) = loop_bounds(&corners);
    assert_near(low, 1.206230, "TL I\\PI 2x: bottom");
    assert_near(high, 55.146658, "TL I\\PI 2x: top");
    // "I I I I" wrapped into a frame 8 wide is four lines: AutoCAD y 44.539563 to 115.146658.
    let (corners, _) = mtext_box_loop("I I I I", |m| m.rectangle_width = 8.0, (150.0, 110.0));
    let (_, _, low, high) = loop_bounds(&corners);
    assert_near(low, 44.539563, "wrapped to four lines: bottom");
    assert_near(high, 115.146658, "wrapped to four lines: top");
    // Ten "I" on one line: AutoCAD y 94.539563 to 115.146658.
    let (corners, _) = mtext_box_loop("IIIIIIIIII", |_| {}, (280.0, 110.0));
    let (_, _, low, high) = loop_bounds(&corners);
    assert_near(low, 94.539563, "one line: bottom");
    assert_near(high, 115.146658, "one line: top");
}

// The same box for TL-attached "g" and "I": AutoCAD's box at the top attachment ignores the
// descender. The bottom attachment includes it: AutoCAD's "g" descends 2.94 at height 10 (0.294 h),
// TYREX's "g" descends 3.333 (0.333 h), so TYREX's box for "g" sits 0.3934 higher than AutoCAD's.
#[test]
fn mtext_box_vertical_ignores_the_descender_at_the_top_attachment() {
    let (i_box, _) = mtext_box_loop("I", |_| {}, (410.0, 110.0));
    let (g_box, _) = mtext_box_loop("g", |_| {}, (410.0, 110.0));
    let (_, _, i_low, i_high) = loop_bounds(&i_box);
    let (_, _, g_low, g_high) = loop_bounds(&g_box);
    assert_near(g_low, i_low, "TL g and I: bottom");
    assert_near(g_high, i_high, "TL g and I: top");
}

#[test]
fn mtext_box_bottom_attachment_adds_the_descender_depth_of_tyrexs_g() {
    use codec::entities::AttachmentPoint as A;
    // BR "g" in a frame whose bottom right is (120, 80): TYREX box 77.87 to 98.48. AutoCAD's own
    // descender is shallower (77.479536 to 98.086630), see the note above.
    let (corners, _) = mtext_box_loop("g", attached_at(A::BottomRight), (120.0, 80.0));
    let (_, _, low, high) = loop_bounds(&corners);
    assert_near(low, 77.872896, "BR g: bottom");
    assert_near(high, 98.479991, "BR g: top");
}

// The horizontal box is the drawn ink of the line, grown by a quarter of the text height each side
// (as TEXT's box is). TYREX's "I" is a zero-width stroke on its origin with a 0.667 h advance, so the
// ink of "I" at 70 is at 68.333 and the box 5 wide; ten of them span 60 of ink plus the 5 of margin.
#[test]
fn mtext_box_width_is_the_drawn_ink_plus_a_quarter_height_each_side() {
    use codec::entities::AttachmentPoint as A;
    let (corners, _) = mtext_box_loop("I", attached_at(A::MiddleCenter), (70.0, 35.0));
    let (x_low, x_high, _, _) = loop_bounds(&corners);
    assert_near(x_low, 65.833332, "MC I: left");
    assert_near(x_high, 70.833332, "MC I: right");
    let (corners, _) = mtext_box_loop("IIIIIIIIII", |_| {}, (280.0, 110.0));
    let (x_low, x_high, _, _) = loop_bounds(&corners);
    assert_near(x_low, 277.5, "ten I: left");
    assert_near(x_high, 342.5, "ten I: right");
}

// A centred MTEXT's box does not depend on the frame's defined width: the line is centred on the
// insertion point, whatever the frame is 100 or 300 wide.
#[test]
fn mtext_box_does_not_depend_on_the_defined_width_when_centred() {
    use codec::entities::AttachmentPoint as A;
    let (narrow, _) = mtext_box_loop("I", attached_at(A::MiddleCenter), (70.0, 35.0));
    let (wide, _) = mtext_box_loop(
        "I",
        |m| {
            m.attachment_point = A::MiddleCenter;
            m.rectangle_width = 300.0;
        },
        (70.0, 35.0),
    );
    for (a, b) in narrow.iter().zip(wide.iter()) {
        assert_near(a[0], b[0], "defined width: x");
        assert_near(a[1], b[1], "defined width: y");
    }
}

// The box of a rotated MTEXT turns with the text about its insertion point, as the TEXT box does.
#[test]
fn mtext_box_turns_with_the_text_about_its_insertion_point() {
    let (flat, flat_area) = mtext_box_loop("I", |_| {}, (280.0, 20.0));
    let (turned, turned_area) =
        mtext_box_loop("I", |m| m.rotation = 30f64.to_radians(), (280.0, 20.0));
    let (sin, cos) = 30f64.to_radians().sin_cos();
    for corner in &flat {
        let (dx, dy) = (corner[0] - 280.0, corner[1] - 20.0);
        let want = [280.0 + dx * cos - dy * sin, 20.0 + dx * sin + dy * cos];
        assert!(
            turned
                .iter()
                .any(|p| (p[0] - want[0]).abs() < 1e-4 && (p[1] - want[1]).abs() < 1e-4),
            "turned corner {want:?} is missing from {turned:?}"
        );
    }
    assert_near(
        flat_area,
        100000.0,
        "flat: the box is not taken off the area",
    );
    assert_near(
        turned_area,
        100000.0,
        "turned: the box is not taken off the area",
    );
}

/// An INSERT of block `BLKA` at (0,0) carrying one attribute `value` at (20,20), 10 high, in a 100 x 60
/// rectangle, with HATCH Normal picked from (10,50). `invisible` and `constant` set the attribute's flags.
fn attribute_insert_hatch(value: &str, invisible: bool, constant: bool) -> OpenCADStudio {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
    let mut attribute = codec::entities::AttributeEntity::new("TAG".to_string(), value.to_string());
    attribute.insertion_point = Vector3::new(20.0, 20.0, 0.0);
    attribute.height = 10.0;
    attribute.flags.invisible = invisible;
    attribute.flags.constant = constant;
    let mut insert = codec::entities::Insert::new("BLKA", Vector3::new(0.0, 0.0, 0.0));
    insert.attributes.push(attribute);
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Insert(insert));
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    enter(&mut app);
    pick(&mut app, 10.0, 50.0);
    enter(&mut app);
    app
}

// AutoCAD 2027 (plan/autocad/logs/h3c-c2-h-attrib.log, plan/autocad/logs/h3c-c3-a2-variants.log): a
// visible or constant ATTRIB in a block reference leaves two loops, the attribute box as a derived
// polyline (flags 22) that takes its area off the hatch, then the TEXTBOX loop (flags 24) that does not.
// AutoCAD's box for "I" at height 10 is 8.88 wide, so its area is 6000 - 133.2196. TYREX's "I" is a
// zero-width stroke (TEXT's box differs from AutoCAD's in the same way), so the box here is 5 wide and
// the area is 6000 - 75.
#[test]
fn visible_attribute_leaves_a_derived_polyline_that_takes_its_area_and_a_textbox_that_does_not() {
    for constant in [false, true] {
        let app = attribute_insert_hatch("I", false, constant);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "constant {constant}: one hatch");
        assert_eq!(
            committed[0].paths.len(),
            3,
            "constant {constant}: the region, derived box, TEXTBOX"
        );
        assert_eq!(
            committed[0].paths[1].flags.bits(),
            22,
            "constant {constant}: derived polyline"
        );
        assert_eq!(
            committed[0].paths[2].flags.bits(),
            24,
            "constant {constant}: TEXTBOX | OUTERMOST"
        );
        assert_close(
            boundary_area(&committed[0]),
            5925.0,
            "the derived box is taken off the area",
        );
        let handle = committed[0].common.handle;
        assert_eq!(drawn_rings(&app, handle), 2, "constant {constant}: one island drawn, not two");
    }
}

// AutoCAD 2027 (plan/autocad/logs/h3c-c3-a2-variants.log, the invisible attribute R3): an invisible
// attribute leaves no box at all, so the hatch keeps its whole area.
#[test]
fn invisible_attribute_leaves_no_box() {
    let app = attribute_insert_hatch("I", true, false);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    assert_eq!(committed[0].paths.len(), 1, "the region only");
    assert_close(boundary_area(&committed[0]), 6000.0, "no area is taken off");
}
