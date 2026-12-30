//! H2: HATCH picking parity. Island detection, the gap tolerance and the hover
//! preview are driven one token and one pick at a time, as the keyboard and the
//! pointer drive them, and the committed hatches are read back from the
//! document. The expected areas are the LIST areas of the AutoCAD reference
//! drawings under plan/autocad/ref (b-*, b2-*, g-gap-tol-1).

use super::Message;
use crate::app::test_outcome::{refused, succeeds};
use crate::app::OpenCADStudio;
use crate::command::StepInput;
use crate::entities::hatch::boundary_area;
use crate::modules::draw::draw::hatch::remembered_island_style;
use crate::scene::model::hatch_model::{HatchModel, HatchPattern};
use codec::entities::{Circle, Line};
use codec::types::Vector3;
use codec::entities::HatchStyleType;
use codec::{EntityType, Handle};
use glam::DVec3;
use std::sync::Arc;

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

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1.0e-6 * expected.abs(),
        "{what}: area {actual} != {expected}"
    );
}

fn pick(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn hover(app: &mut OpenCADStudio, x: f64, y: f64) {
    let i = app.active_tab;
    if let Some(command) = app.tabs[i].active_cmd.as_mut() {
        let _ = command.on_mouse_move(DVec3::new(x, y, 0.0));
    }
    app.refresh_hover_hatch_preview(i);
}

fn preview_models(app: &OpenCADStudio) -> Vec<HatchModel> {
    app.tabs[app.active_tab]
        .scene
        .preview_hatches
        .iter()
        .cloned()
        .collect()
}

/// The 100 x 60 rectangle with the circle of radius 15 at (50,30), and a circle of
/// radius 5 at the same centre when `nested`. Both drawn as AutoCAD's references are.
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
/// whose bottom edge starts 0.5 short of it: the corner gap is 0.7071 along the
/// diagonal, and each open end misses the corner by 0.5.
fn gapped_rectangle(app: &mut OpenCADStudio) {
    add_line(app, (0.0, 60.0), (0.0, 0.5));
    add_line(app, (0.5, 0.0), (100.0, 0.0));
    add_line(app, (100.0, 0.0), (100.0, 60.0));
    add_line(app, (100.0, 60.0), (0.0, 60.0));
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
}

// The printed LIST areas of plan/autocad/ref/b-rect-island-*.dxf and
// b2-nested-*.dxf: the 100 x 60 rectangle, the circle R15 and the circle R5.
#[test]
fn island_styles_match_the_autocad_references() {
    let cases = [
        ("b normal", false, "Normal", 5293.1417),
        ("b outer", false, "Outer", 5293.1417),
        ("b ignore", false, "Ignore", 6000.0000),
        ("b2 normal", true, "Normal", 5371.6815),
        ("b2 outer", true, "Outer", 5293.1417),
    ];
    for (name, nested, style, expected) in cases {
        let mut app = fresh_app();
        island_drawing(&mut app, nested);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("Y"));
        succeeds(&mut app, |a| a.feed_active_cmd(style));
        pick(&mut app, 10.0, 10.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{name}: one hatch is committed");
        assert_close(boundary_area(&committed[0]), expected, name);
    }
}

// H3-A: island style and gap tolerance are Advanced's options, so the top prompt
// offers Advanced and the Advanced menu holds their chips.
#[test]
fn island_style_and_gap_are_chips_in_the_advanced_menu() {
    let mut app = fresh_app();
    island_drawing(&mut app, false);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    assert!(chips(&app).contains(&("Advanced".to_string(), "A".to_string())));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    let chips = chips(&app);
    assert!(
        chips.contains(&("Style: Normal".to_string(), "S".to_string())),
        "{chips:?}"
    );
    assert!(
        chips.contains(&("Gap tolerance: 0".to_string(), "G".to_string())),
        "{chips:?}"
    );
}

#[test]
fn island_style_is_remembered_by_the_drawing_for_the_next_hatch() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    succeeds(&mut app, |a| a.feed_active_cmd("Outer"));
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(
        remembered_island_style(&app.tabs[i].scene.document),
        HatchStyleType::Outer
    );

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    assert!(
        chips(&app).contains(&("Style: Outer".to_string(), "S".to_string())),
        "the next HATCH starts from the remembered style"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2);
    assert_close(boundary_area(&committed[1]), 5293.1417, "remembered outer");
}

#[test]
fn select_objects_follows_the_island_style() {
    let cases = [("Outer", 5293.1417), ("Ignore", 6000.0000)];
    for (style, expected) in cases {
        let mut app = fresh_app();
        let mut handles = add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
        handles.push(add_circle(&mut app, (50.0, 30.0), 15.0));
        handles.push(add_circle(&mut app, (50.0, 30.0), 5.0));
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("Y"));
        succeeds(&mut app, |a| a.feed_active_cmd(style));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(handles)));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{style}: one hatch");
        assert_close(boundary_area(&committed[0]), expected, style);
    }
}

// AutoCAD: -HATCH, Advanced, Gap tolerance 1, internal point 10,10 gives
// Area 6000.0000 (plan/autocad/logs/g-gap-tol-1.log). The corner closes through
// the implied corner, so no area is lost to a straight chord across it.
#[test]
fn gap_tolerance_closes_a_corner_gap_as_autocad_does() {
    let mut app = fresh_app();
    gapped_rectangle(&mut app);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    assert_eq!(app.tabs[i].scene.document.hatch_gap_tolerance(), 1.0);
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "the gap closes into one hatch");
    assert_close(boundary_area(&committed[0]), 6000.0000, "gap tolerance 1");
}

// AutoCAD refuses the same gapped rectangle at tolerance 0.2 ("Valid hatch
// boundary not found"); here the refusal names the gap and the tolerance.
#[test]
fn gap_larger_than_the_tolerance_is_refused_with_the_named_message() {
    let mut app = fresh_app();
    gapped_rectangle(&mut app);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.2"));
    assert_eq!(app.tabs[i].scene.document.hatch_gap_tolerance(), 0.2);
    let before = app.command_line.history.len();
    refused(&mut app, "HATCH: no closed boundary (gap larger than tolerance 0.2).", |a| {
        a.feed_command(StepInput::Point(DVec3::new(10.0, 10.0, 0.0)))
    });
    let reported: Vec<&str> = app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(
        reported
            .iter()
            .any(|text| text.contains("no closed boundary (gap larger than tolerance 0.2)")),
        "{reported:?}"
    );
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(hatches(&app).is_empty(), "nothing is committed");
}

// The preview of the region under the cursor is the hatch a click then commits:
// the same rings, style and pattern. The nested case reads 5371.6815 for both.
#[test]
fn hover_preview_is_the_hatch_a_click_commits() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    hover(&mut app, 10.0, 10.0);
    let previews = preview_models(&app);
    assert_eq!(previews.len(), 1, "the region under the cursor is previewed");
    let preview = &previews[0];

    let before: Vec<Handle> = app.tabs[i].scene.hatches.keys().copied().collect();
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed_handle = app.tabs[i]
        .scene
        .hatches
        .keys()
        .copied()
        .find(|handle| !before.contains(handle))
        .expect("the click commits one hatch");
    // The scene re-derives a stored hatch's boundary, so the preview and the
    // commit are compared by what they enclose: the same paths, the same style
    // and the same area, through the same area owner.
    let committed = app.tabs[i].scene.hatches[&committed_handle].clone();
    assert_eq!(committed.style, preview.style);
    let preview_paths = preview
        .boundary_paths
        .as_ref()
        .expect("the preview carries its boundary paths");
    let mut previewed = codec::entities::Hatch::new();
    previewed.paths = preview_paths.as_ref().clone();
    previewed.style = preview.style;
    let committed_hatch = &hatches(&app)[0];
    assert_eq!(previewed.paths.len(), committed_hatch.paths.len(), "the same rings");
    assert_close(boundary_area(&previewed), 5371.6815, "the preview");
    assert_close(
        boundary_area(committed_hatch),
        boundary_area(&previewed),
        "the commit equals the preview",
    );
}

#[test]
fn hover_outside_every_region_shows_no_preview() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    hover(&mut app, 10.0, 10.0);
    assert_eq!(preview_models(&app).len(), 1);
    hover(&mut app, 200.0, 200.0);
    assert!(preview_models(&app).is_empty(), "no closed region under the cursor");
}

// A hover over the same region again reuses the ring geometry it built, so the
// exact boundary is not traced again for each cursor move.
#[test]
fn hover_over_the_same_region_reuses_its_ring_geometry() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    hover(&mut app, 10.0, 10.0);
    let first = preview_models(&app);
    hover(&mut app, 10.4, 10.2);
    let second = preview_models(&app);
    assert_eq!(first.len(), 1);
    assert_eq!(second.len(), 1);
    let (Some(a), Some(b)) = (&first[0].boundary_sources, &second[0].boundary_sources) else {
        panic!("the preview carries its sources");
    };
    assert!(Arc::ptr_eq(a, b), "the second hover reused the cached geometry");
}

/// The boundary paths of the one previewed hatch.
fn preview_paths(app: &OpenCADStudio) -> Vec<codec::entities::BoundaryPath> {
    let previews = preview_models(app);
    assert_eq!(
        previews.len(),
        1,
        "the region under the cursor is previewed"
    );
    previews[0]
        .boundary_paths
        .as_ref()
        .expect("the preview carries its boundary paths")
        .as_ref()
        .clone()
}

// A hover rebuilds the preview when the hovered region changes, and each rebuilt
// preview must be the hatch a click commits for that region. Hovering A, then B,
// then A again gives A's paths again, and the click commits them.
#[test]
fn alternating_hover_previews_are_the_committed_hatch_for_each_region() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    // (10, 10) lies in the outer region; (50, 40) in the ring between the two islands.
    hover(&mut app, 10.0, 10.0);
    let first = preview_paths(&app);
    hover(&mut app, 50.0, 40.0);
    let ring = preview_paths(&app);
    hover(&mut app, 10.0, 10.0);
    let again = preview_paths(&app);
    assert!(
        first == again,
        "the rebuilt preview of the first region has its paths again"
    );
    assert!(
        first != ring,
        "the two hovered regions preview different paths"
    );

    let before: Vec<Handle> = app.tabs[i].scene.hatches.keys().copied().collect();
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed_handle = app.tabs[i]
        .scene
        .hatches
        .keys()
        .copied()
        .find(|handle| !before.contains(handle))
        .expect("the click commits one hatch");
    assert!(
        app.tabs[i].scene.hatches.contains_key(&committed_handle),
        "the committed hatch is in the scene"
    );
    let committed_hatch = &hatches(&app)[0];
    let mut previewed = codec::entities::Hatch::new();
    previewed.paths = again;
    assert_eq!(
        previewed.paths.len(),
        committed_hatch.paths.len(),
        "the same rings"
    );
    assert_close(
        boundary_area(committed_hatch),
        boundary_area(&previewed),
        "the commit equals the rebuilt preview",
    );
}

// D2-013: a patterned hatch with paths plots its lines to the exact circle, not
// to the chords of its fill ring. A solid pattern line ends where it meets the
// boundary, so every line end must lie on the circle to 1e-9 R.
#[test]
fn a_patterned_circle_hatch_plots_its_lines_on_the_exact_circle() {
    let mut app = fresh_app();
    add_circle(&mut app, (50.0, 30.0), 100.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    hover(&mut app, 50.0, 30.0);
    let previews = preview_models(&app);
    assert_eq!(previews.len(), 1, "the circle's interior is previewed");
    let preview = &previews[0];
    assert!(
        matches!(preview.pattern, HatchPattern::Pattern(_)),
        "the default HATCH style is a pattern"
    );
    let raster = preview.pattern_raster();
    assert!(
        !raster.segments.is_empty(),
        "the pattern has lines inside the circle"
    );
    let tolerance = 1.0e-9 * 100.0;
    let worst = raster
        .segments
        .iter()
        .flat_map(|segment| segment.iter())
        .map(|point| ((point[0] - 50.0).hypot(point[1] - 30.0) - 100.0).abs())
        .fold(0.0_f64, f64::max);
    assert!(
        worst <= tolerance,
        "a line end is {worst} off the circle; the bound is {tolerance}"
    );
}

// D2-014: the saved boundary of a hatch on a circle is the exact circle: one
// CircularArc edge with the circle's centre and radius, enclosing pi R^2. The ring
// the preview draws is display only. It is tessellated to the hatch's chord
// tolerance and no finer, so a large circle keeps hundreds of chords, not thousands.
#[test]
fn a_circle_hatch_stores_one_exact_arc_and_its_display_ring_stays_at_the_chord_tolerance() {
    let (cx, cy, radius) = (50.0, 30.0, 1000.0);
    let mut app = fresh_app();
    add_circle(&mut app, (cx, cy), radius);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    hover(&mut app, cx, cy);
    let previews = preview_models(&app);
    assert_eq!(previews.len(), 1, "the circle's interior is previewed");
    let ring: Vec<[f64; 2]> = previews[0]
        .fill_plane_boundary
        .as_deref()
        .expect("the preview keeps its display ring")
        .clone();
    pick(&mut app, cx, cy);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch is committed");
    let hatch = &committed[0];
    assert_eq!(hatch.paths.len(), 1, "the circle is one boundary loop");
    let edges = &hatch.paths[0].edges;
    assert_eq!(edges.len(), 1, "the loop is one stored edge");
    let codec::entities::BoundaryEdge::CircularArc(arc) = &edges[0] else {
        panic!("the stored edge is not a circular arc: {:?}", edges[0]);
    };
    assert!(
        (arc.center.x - cx).abs() <= 1.0e-9 && (arc.center.y - cy).abs() <= 1.0e-9,
        "the stored centre is ({}, {})",
        arc.center.x,
        arc.center.y
    );
    assert!(
        (arc.radius - radius).abs() <= 1.0e-9,
        "the stored radius is {}",
        arc.radius
    );
    let sweep = (arc.end_angle - arc.start_angle).abs();
    assert!(
        (sweep - std::f64::consts::TAU).abs() <= 1.0e-9,
        "the stored arc turns {sweep} rad, not a whole circle"
    );
    let exact_area = std::f64::consts::PI * radius * radius;
    let area = boundary_area(hatch);
    assert!(
        (area - exact_area).abs() <= 1.0e-9 * exact_area,
        "the hatch area is {area}; a circle of radius {radius} encloses {exact_area}"
    );
    // The display tolerance is 1e-5 of the circle's extent, the chord tolerance the
    // hatch's display boundary is tessellated to. Each chord stays within it, at its
    // midpoint as well as at its ends, and no more chords than it needs are drawn.
    let tolerance = 2.0 * radius * 1.0e-5;
    let chords = (std::f64::consts::PI / (1.0 - tolerance / radius).acos()).ceil() as usize;
    assert!(
        ring.len() <= 2 * chords,
        "the display ring has {} points; the tolerance needs about {chords} chords",
        ring.len()
    );
    let mut worst = 0.0_f64;
    for index in 0..ring.len() {
        let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
        let mid = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
        for point in [a, mid] {
            worst = worst.max(((point[0] - cx).hypot(point[1] - cy) - radius).abs());
        }
    }
    assert!(
        worst <= tolerance,
        "a display point is {worst} off the circle; the chord tolerance is {tolerance}"
    );
}

// D2-014: an ellipse loop is stored as an exact elliptic arc, not as chords, and
// encloses pi a b.
#[test]
fn a_hatch_on_an_ellipse_stores_one_exact_elliptic_arc() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let ellipse = codec::entities::Ellipse::from_center_axes(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(100.0, 0.0, 0.0),
        0.5,
    );
    app.tabs[i].scene.add_entity(EntityType::Ellipse(ellipse));
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch is committed");
    let edges = &committed[0].paths[0].edges;
    assert_eq!(edges.len(), 1, "the loop is one stored edge");
    assert!(
        matches!(edges[0], codec::entities::BoundaryEdge::EllipticArc(_)),
        "the stored edge is not an elliptic arc: {:?}",
        edges[0]
    );
    let exact_area = std::f64::consts::PI * 100.0 * 50.0;
    let area = boundary_area(&committed[0]);
    assert!(
        (area - exact_area).abs() <= 1.0e-9 * exact_area,
        "the hatch area is {area}; the ellipse encloses {exact_area}"
    );
}

// D2-014: a spline loop is stored as its own spline, with its control points, not
// as chords. The loop may be stored reversed, so either order is accepted.
#[test]
fn a_hatch_on_a_spline_loop_stores_the_spline_not_its_chords() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let corners = [
        (0.0, 0.0),
        (100.0, 0.0),
        (100.0, 60.0),
        (50.0, 90.0),
        (0.0, 60.0),
        (0.0, 0.0),
    ];
    let control: Vec<Vector3> = corners
        .iter()
        .map(|&(x, y)| Vector3::new(x, y, 0.0))
        .collect();
    let spline = codec::entities::Spline::from_control_points(3, control.clone());
    app.tabs[i].scene.add_entity(EntityType::Spline(spline));
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 50.0, 40.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch is committed");
    let edges = &committed[0].paths[0].edges;
    assert_eq!(edges.len(), 1, "the loop is one stored edge");
    let codec::entities::BoundaryEdge::Spline(stored) = &edges[0] else {
        panic!("the stored edge is not a spline: {:?}", edges[0]);
    };
    let source: Vec<[f64; 2]> = control.iter().map(|point| [point.x, point.y]).collect();
    let mut reversed = source.clone();
    reversed.reverse();
    let kept: Vec<[f64; 2]> = stored
        .control_points
        .iter()
        .map(|point| [point.x, point.y])
        .collect();
    let same_points = |a: &[[f64; 2]], b: &[[f64; 2]]| {
        a.len() == b.len()
            && a.iter()
                .zip(b)
                .all(|(p, q)| (p[0] - q[0]).abs() <= 1.0e-9 && (p[1] - q[1]).abs() <= 1.0e-9)
    };
    assert!(
        same_points(&kept, &source) || same_points(&kept, &reversed),
        "the stored spline does not keep the control points: {:?}",
        stored.control_points
    );
}

#[test]
fn gradient_hover_fills_the_region_with_the_gradient() {
    let mut app = fresh_app();
    add_rectangle(&mut app, 0.0, 0.0, 100.0, 60.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    assert!(
        prompt_of(&app).starts_with("GRADIENT  Pick internal point or [Select objects/remove Boundaries]:"),
        "{}",
        prompt_of(&app)
    );
    hover(&mut app, 10.0, 10.0);
    let previews = preview_models(&app);
    assert_eq!(previews.len(), 1, "the gradient shows where it would fill");
    assert!(matches!(previews[0].pattern, HatchPattern::Gradient { .. }));
    hover(&mut app, 200.0, 200.0);
    assert!(preview_models(&app).is_empty());
}

/// The prompt text of the active command, when one is running.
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

// H2-R item 1: the island prompt offers Ignore (I), Outer (O) and Normal (N) as
// chips, takes the letters and the full words in any case, and each choice
// fills the nested drawing as AutoCAD does.
#[test]
fn island_prompt_offers_chips_and_takes_letters_and_words() {
    let cases = [
        ("I", 6000.0000),
        ("o", 5293.1417),
        ("N", 5371.6815),
        ("ignore", 6000.0000),
        ("Outer", 5293.1417),
        ("normal", 5371.6815),
    ];
    for (text, expected) in cases {
        let mut app = fresh_app();
        island_drawing(&mut app, true);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("Y"));
        assert_eq!(
            chips(&app),
            vec![
                ("Ignore".to_string(), "I".to_string()),
                ("Outer".to_string(), "O".to_string()),
                ("Normal".to_string(), "N".to_string()),
            ],
            "the island prompt offers its three style chips"
        );
        succeeds(&mut app, |a| a.feed_active_cmd(text));
        assert!(
            chips(&app).contains(&("Properties".to_string(), "P".to_string())),
            "{text}: the main prompt is back after the style is chosen"
        );
        pick(&mut app, 10.0, 10.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{text}: one hatch");
        assert_close(boundary_area(&committed[0]), expected, text);
    }
}

// Enter at the island prompt keeps the style the hatch uses now.
#[test]
fn enter_at_the_island_prompt_keeps_the_current_style() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert!(
        chips(&app).contains(&("Properties".to_string(), "P".to_string())),
        "Enter keeps Normal and returns to the top prompt: {:?}",
        chips(&app)
    );
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    assert_eq!(
        remembered_island_style(&app.tabs[i].scene.document),
        HatchStyleType::Normal
    );
    assert_close(boundary_area(&hatches(&app)[0]), 5371.6815, "Enter keeps Normal");
}

// A refused island value is named and the island prompt stays up with its chips.
#[test]
fn a_refused_island_value_keeps_the_island_prompt_open() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    let before = app.command_line.history.len();
    refused(&mut app, "\"X\" is not an island detection style.", |a| a.feed_active_cmd("X"));
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("\"X\" is not an island detection style.")),
        "{:?}",
        reported_since(&app, before)
    );
    assert!(
        prompt_of(&app).contains("hatching style"),
        "still at the style prompt: {}",
        prompt_of(&app)
    );
    assert_eq!(chips(&app).len(), 3, "the chips stay up");
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    assert!(
        chips(&app).contains(&("Properties".to_string(), "P".to_string())),
        "Outer is taken and the top prompt is back: {:?}",
        chips(&app)
    );
    assert_eq!(app.tabs[i].active_cmd.as_ref().map(|c| c.name()), Some("HATCH"));
}

// P, A, L and G keep their value on Enter, and a refused value keeps its prompt.
#[test]
fn hatch_value_prompts_keep_the_value_on_enter_and_the_prompt_on_refusal() {
    // H3-A: A and L are AutoCAD's Advanced and LAyer keys, so their value prompts
    // are not reached by those letters any more; the pattern's scale and angle
    // follow its name, and their Enters are part of the Properties prompt.
    let cases = [
        ("P", "NO SUCH PATTERN", "pattern name", 2, "Unknown hatch pattern \"NO SUCH PATTERN\"."),
        ("G", "-1", "gap tolerance", 0, "\"-1\" is not a gap tolerance of zero or more."),
    ];
    for (keyword, value, marker, extra_enters, expected) in cases {
        let mut app = fresh_app();
        island_drawing(&mut app, true);
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd(keyword));
        assert!(prompt_of(&app).contains(marker), "{keyword}: {}", prompt_of(&app));
        let before = app.command_line.history.len();
        refused(&mut app, expected, |a| a.feed_active_cmd(value));
        assert!(
            prompt_of(&app).contains(marker),
            "{keyword}: a refused value keeps the prompt: {}",
            prompt_of(&app)
        );
        assert!(!reported_since(&app, before).is_empty(), "{keyword}: the refusal is named");
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(
            !prompt_of(&app).contains(marker),
            "{keyword}: Enter leaves the value prompt: {}",
            prompt_of(&app)
        );
        for _ in 0..extra_enters {
            succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        }
        pick(&mut app, 10.0, 10.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{keyword}: one hatch");
        assert_eq!(committed[0].pattern.name, "ANSI31", "{keyword}: pattern kept");
        assert_eq!(committed[0].pattern_angle, 0.0, "{keyword}: angle kept");
        assert_eq!(committed[0].pattern_scale, 1.0, "{keyword}: scale kept");
        assert_eq!(app.tabs[i].scene.document.hatch_gap_tolerance(), 0.0, "{keyword}: gap kept");
    }
}

/// The stored hatch handles of the active drawing, in document order.
fn hatch_handles(app: &OpenCADStudio) -> Vec<Handle> {
    let i = app.active_tab;
    let mut handles: Vec<Handle> = app.tabs[i].scene.hatches.keys().copied().collect();
    handles.sort();
    handles
}

/// The number of rings the render boundary of a hatch fills, read from its
/// NaN-separated boundary.
fn rendered_rings(app: &OpenCADStudio, handle: Handle) -> usize {
    let model = &app.tabs[app.active_tab].scene.hatches[&handle];
    if model.boundary.is_empty() {
        return 0;
    }
    model.boundary.iter().filter(|point| point[0].is_nan()).count() + 1
}

/// HATCH on the nested drawing with island style `letter`, one pick at (10,10).
fn nested_hatch(app: &mut OpenCADStudio, letter: &str) {
    island_drawing(app, true);
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("Y"));
    succeeds(app, |a| a.feed_active_cmd(letter));
    pick(app, 10.0, 10.0);
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

/// HATCHEDIT picks the hatch at `handle` and chooses style `letter` at its
/// Style prompt, one token at a time.
fn hatchedit_style(app: &mut OpenCADStudio, handle: Handle, letter: &str) {
    succeeds(app, |a| a.run_command_line("HATCHEDIT"));
    succeeds(app, |a| a.feed_command(StepInput::EntityPick(handle, DVec3::new(10.0, 10.0, 0.0))));
    succeeds(app, |a| a.feed_active_cmd("S"));
    succeeds(app, |a| a.feed_active_cmd(letter));
}

// H2-R item 2: HATCH keeps every island loop whatever the style, and the style
// decides the fill. Each style fills the nested drawing as AutoCAD does, the
// stored loops carry AutoCAD's nesting bits, and the render boundary carries
// only the rings the style fills.
#[test]
fn every_island_loop_is_stored_and_the_style_decides_the_fill() {
    let cases = [
        ("I", HatchStyleType::Ignore, 6000.0000, 1),
        ("O", HatchStyleType::Outer, 5293.1417, 2),
        ("N", HatchStyleType::Normal, 5371.6815, 3),
    ];
    for (letter, style, expected, rendered) in cases {
        let mut app = fresh_app();
        nested_hatch(&mut app, letter);
        let committed = hatches(&app);
        assert_eq!(committed.len(), 1, "{letter}: one hatch");
        let hatch = &committed[0];
        assert_eq!(hatch.style, style, "{letter}: the style is stored");
        assert_eq!(hatch.paths.len(), 3, "{letter}: all three loops are stored");
        assert_close(boundary_area(hatch), expected, letter);
        let handle = hatch_handles(&app)[0];
        assert_eq!(rendered_rings(&app, handle), rendered, "{letter}: the render fills");

        // AutoCAD's nesting bits: one External outer loop, one Outermost island
        // directly inside it, and the loops all Derived from their objects.
        let flags: Vec<_> = hatch.paths.iter().map(|path| path.flags).collect();
        assert_eq!(flags.iter().filter(|f| f.is_external()).count(), 1, "{letter}");
        assert_eq!(flags.iter().filter(|f| f.is_outermost()).count(), 1, "{letter}");
        assert!(flags.iter().all(|f| f.is_derived()), "{letter}: every loop is derived");
    }
}

// HATCHEDIT's Style re-fills the stored hatch from the loops it keeps: Outer to
// Normal fills the inner island, Normal to Ignore drops the islands.
#[test]
fn hatchedit_style_refills_the_stored_loops() {
    let mut app = fresh_app();
    nested_hatch(&mut app, "O");
    let handle = hatch_handles(&app)[0];
    assert_eq!(rendered_rings(&app, handle), 2);

    hatchedit_style(&mut app, handle, "N");
    let hatch = &hatches(&app)[0];
    assert_eq!(hatch.style, HatchStyleType::Normal);
    assert_eq!(hatch.paths.len(), 3, "the loops are kept");
    assert_close(boundary_area(hatch), 5371.6815, "Outer to Normal");
    assert_eq!(rendered_rings(&app, handle), 3, "the render fills the island too");

    hatchedit_style(&mut app, handle, "I");
    let hatch = &hatches(&app)[0];
    assert_eq!(hatch.style, HatchStyleType::Ignore);
    assert_close(boundary_area(hatch), 6000.0000, "Normal to Ignore");
    assert_eq!(rendered_rings(&app, handle), 1, "the render fills the outer loop only");
}

// The stored loops, their nesting bits and the style survive a DXF write and
// read, and the area and the fill are the same afterwards.
#[test]
fn dxf_round_trip_keeps_the_loops_flags_style_and_area() {
    let mut app = fresh_app();
    nested_hatch(&mut app, "O");
    let i = app.active_tab;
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
    assert_eq!(reread.len(), 1, "one hatch after the round trip");
    let hatch = &reread[0];
    let stored = &hatches(&app)[0];
    assert_eq!(hatch.style, HatchStyleType::Outer);
    assert_eq!(hatch.paths.len(), 3, "every loop survives the round trip");
    let flags: Vec<u32> = hatch.paths.iter().map(|path| path.flags.bits()).collect();
    let stored_flags: Vec<u32> = stored.paths.iter().map(|path| path.flags.bits()).collect();
    assert_eq!(flags, stored_flags, "the flags survive the round trip, in order");
    assert_close(boundary_area(hatch), 5293.1417, "the area after the round trip");
}

/// Screen point where `world` shows in the canvas, as the pointer tests project it.
fn screen_of(app: &OpenCADStudio, world: DVec3) -> iced::Point {
    let i = app.active_tab;
    let (vw, vh) = app.tabs[i].scene.selection.borrow().view.vp_size;
    let tile = app.tabs[i].scene.active_model_tile_bounds(vw, vh);
    let local = iced::Rectangle {
        width: tile.width,
        height: tile.height,
        ..iced::Rectangle::default()
    };
    let s = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(world, local)
        .expect("test point is in view");
    iced::Point::new(s.x + tile.x, s.y + tile.y)
}

/// A pointer click at `world` as the viewport receives it: move, press, release.
fn click_world(app: &mut OpenCADStudio, world: DVec3) {
    let at = screen_of(app, world);
    let task = app.update(Message::ViewportMove(at));
    app.drive_headless_task(task).unwrap();
    let task = app.update(Message::ViewportLeftPress);
    app.drive_headless_task(task).unwrap();
    let task = app.update(Message::ViewportLeftRelease);
    app.drive_headless_task(task).unwrap();
}

// H2-R item 3: a click inside a hatch's area, off its pattern lines, picks the
// hatch at HATCHEDIT's Select hatch prompt, as the same click selects it with no
// command running. A SOLID hatch has no pattern line at all; the default ANSI31
// hatch is the pattern case.
#[test]
fn hatchedit_picks_a_hatch_by_a_click_inside_its_area() {
    for pattern in [Some("SOLID"), None] {
        let mut app = fresh_app();
        island_drawing(&mut app, false);
        let i = app.active_tab;
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        if let Some(name) = pattern {
            succeeds(&mut app, |a| a.feed_active_cmd("P"));
            succeeds(&mut app, |a| a.feed_active_cmd(name));
        }
        pick(&mut app, 10.0, 10.0);
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        let handle = hatch_handles(&app)[0];
        let label = pattern.unwrap_or("ANSI31");

        click_world(&mut app, DVec3::new(20.0, 20.0, 0.0));
        assert!(
            app.tabs[i].scene.selected.contains(&handle),
            "{label}: with no command the click selects the hatch"
        );
        app.tabs[i].scene.deselect_all();

        let before = app.command_line.history.len();
        succeeds(&mut app, |a| a.run_command_line("HATCHEDIT"));
        click_world(&mut app, DVec3::new(20.0, 20.0, 0.0));
        let reported: Vec<String> = app.command_line.history[before..]
            .iter()
            .map(|entry| entry.text.clone())
            .collect();
        assert!(
            !reported.iter().any(|text| text.contains("Nothing found at that point.")),
            "{label}: {reported:?}"
        );
        assert!(
            chips(&app).contains(&("Style".to_string(), "S".to_string())),
            "{label}: HATCHEDIT chose the hatch and offers its edit options: {:?}",
            chips(&app)
        );
    }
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

// AutoCAD (plan/autocad/logs/h2r-retain-nested-outer.log): Retain boundary on an
// Outer hatch of the nested drawing leaves one boundary polyline per loop, the
// outer rectangle, R15 and R5, three in all, and the hatch area is unchanged.
#[test]
fn keep_boundaries_on_an_outer_hatch_retains_every_loop_as_autocad() {
    let mut app = fresh_app();
    island_drawing(&mut app, true);
    let before = polyline_count(&app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("A"));
    succeeds(&mut app, |a| a.feed_active_cmd("R"));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("Outer"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    assert_close(boundary_area(&committed[0]), 5293.1417, "Outer with boundaries kept");
    assert_eq!(
        polyline_count(&app) - before,
        3,
        "AutoCAD keeps one boundary per loop, islands included"
    );
}

// D2-009: a hatch the GPU path leaves out is named on the command line after the
// message that drew the scene, not only in the log.
#[test]
fn a_hatch_the_gpu_leaves_out_is_named_on_the_command_line() {
    let mut app = fresh_app();
    crate::scene::pipeline::queue_refused_hatch_notice(
        crate::scene::pipeline::refused_hatch_notice(
            "D2009-FILL",
            [1.0, 2.0],
            "its fill exceeds the device buffer limits",
        ),
    );
    let before = app.command_line.history.len();
    let _ = app.update(Message::ViewportMove(iced::Point::new(10.0, 10.0)));
    let reported = reported_since(&app, before);
    assert!(
        reported.iter().any(|text| text.contains("D2009-FILL")
            && text.contains("its fill exceeds the device buffer limits")),
        "{reported:?}"
    );
}

// D2-004: HATCHEDIT Recreate boundary as a polyline keeps a circle exact. The
// boundary of a circle of radius 100 is two bulge-1 vertices, every vertex on the
// circle, and the enclosed area is pi R^2 (not the 7.5 degree chord polygon).
#[test]
fn recreate_boundary_as_polyline_keeps_a_circle_exact() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 100.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 10.0, 10.0);
    succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
    let handle = hatch_handles(&app)[0];
    succeeds(&mut app, |a| a.run_command_line("HATCHEDIT"));
    succeeds(&mut app, |a| {
        a.feed_command(StepInput::EntityPick(handle, DVec3::new(10.0, 10.0, 0.0)))
    });
    succeeds(&mut app, |a| a.feed_active_cmd("B"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    let polylines: Vec<codec::entities::LwPolyline> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(polyline) => Some(polyline.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(polylines.len(), 1, "one boundary polyline is made");
    let polyline = &polylines[0];
    assert!(polyline.is_closed);
    assert_eq!(polyline.vertices.len(), 2, "a full circle is two half arcs");
    for vertex in &polyline.vertices {
        assert!((vertex.bulge - 1.0).abs() < 1.0e-12, "bulge {}", vertex.bulge);
        let radius = vertex.location.x.hypot(vertex.location.y);
        assert!((radius - 100.0).abs() <= 1.0e-6 * 100.0, "radius {radius}");
    }
    // Enclosed area from the polyline's own vertices: the shoelace polygon plus
    // each bulge segment's circular segment, (R^2 / 2)(theta - sin theta).
    let count = polyline.vertices.len();
    let mut area = 0.0;
    for k in 0..count {
        let a = &polyline.vertices[k];
        let b = &polyline.vertices[(k + 1) % count];
        area += 0.5 * (a.location.x * b.location.y - b.location.x * a.location.y);
        let theta = 4.0 * a.bulge.atan();
        area += 0.5 * 100.0 * 100.0 * (theta - theta.sin());
    }
    let circle = std::f64::consts::PI * 100.0 * 100.0;
    assert!((area - circle).abs() <= 1.0e-6 * circle, "area {area} != {circle}");
}

// D2-001: a missed pick with a gap tolerance runs the refusal probe, which closes
// every open end. On a drawing of 20000 loose segments far from the gapped
// rectangle, the probe must still name the gap and return at once.
#[test]
fn refusal_probe_on_a_large_open_drawing_names_the_gap_without_scanning_every_pair() {
    let mut app = fresh_app();
    gapped_rectangle(&mut app);
    let mut state: u64 = 7;
    let mut unit = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    for _ in 0..20_000 {
        let x = 1000.0 + unit() * 5000.0;
        let y = 1000.0 + unit() * 5000.0;
        add_line(&mut app, (x, y), (x + 0.5, y + 0.3));
    }
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.2"));
    assert_eq!(app.tabs[i].scene.document.hatch_gap_tolerance(), 0.2);
    let before = app.command_line.history.len();
    refused(&mut app, "HATCH: no closed boundary (gap larger than tolerance 0.2).", |a| {
        a.feed_command(StepInput::Point(DVec3::new(10.0, 10.0, 0.0)))
    });
    let reported: Vec<&str> = app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(
        reported
            .iter()
            .any(|text| text.contains("no closed boundary (gap larger than tolerance 0.2)")),
        "{reported:?}"
    );
    let before = app.command_line.history.len();
    // Outside the field's bounds, so no closure of the field can enclose it.
    pick(&mut app, -500.0, -500.0);
    let reported_empty: Vec<&str> = app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.as_str())
        .collect();
    assert!(
        !reported_empty.iter().any(|text| text.contains("no closed boundary")),
        "ground inside no loop is not a gap refusal: {reported_empty:?}"
    );
}

// D2-012: HATCHEDIT's Add boundaries appends a loop for each selected closed object, each with its
// own association. AutoCAD 2027 (measured headless): a rectangle hatch with one circle island, plus
// a separate circle added, has three loops with one source each.
fn closed_square(app: &mut OpenCADStudio, x0: f64, y0: f64, x1: f64, y1: f64) -> Handle {
    let i = app.active_tab;
    let mut path = codec::entities::LwPolyline::from_points(vec![
        codec::types::Vector2::new(x0, y0),
        codec::types::Vector2::new(x1, y0),
        codec::types::Vector2::new(x1, y1),
        codec::types::Vector2::new(x0, y1),
    ]);
    path.is_closed = true;
    let mut entity = EntityType::LwPolyline(path);
    assert!(codec::entities::ensure_path_identity(&mut entity).is_some());
    let handle = app.tabs[i].scene.add_entity(entity);
    let identified = app.tabs[i]
        .scene
        .document
        .get_entity(handle)
        .expect("polyline exists")
        .clone();
    assert!(app.tabs[i].scene.update_entity(identified));
    handle
}

/// The associative hatch of the closed square and its island circle, made by HATCH.
fn square_with_island_hatch(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
    let square = closed_square(app, 0.0, 0.0, 100.0, 60.0);
    let island = add_circle(app, (50.0, 30.0), 15.0);
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("Y"));
    succeeds(app, |a| a.feed_active_cmd("N"));
    pick(app, 10.0, 10.0);
    succeeds(app, |a| a.feed_command(StepInput::Enter));
    let hatch = hatch_handles(app)[0];
    (square, island, hatch)
}

fn hatch_paths(app: &OpenCADStudio, hatch: Handle) -> Vec<codec::entities::BoundaryPath> {
    match app.tabs[app.active_tab].scene.document.get_entity(hatch) {
        Some(EntityType::Hatch(hatch)) => hatch.paths.clone(),
        other => panic!("expected a HATCH, found {other:?}"),
    }
}

/// HATCHEDIT on `hatch`, then `+`: the Add prompt is waiting for objects.
fn enter_hatchedit_add(app: &mut OpenCADStudio, hatch: Handle) {
    succeeds(app, |a| a.run_command_line("HATCHEDIT"));
    succeeds(app, |a| a.feed_command(StepInput::EntityPick(hatch, DVec3::new(10.0, 10.0, 0.0))));
    succeeds(app, |a| a.feed_active_cmd("+"));
}

/// HATCHEDIT on `hatch`, then `+`, then the objects `picked` as the selection.
fn hatchedit_add_boundaries(app: &mut OpenCADStudio, hatch: Handle, picked: Vec<Handle>) {
    enter_hatchedit_add(app, hatch);
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(picked)));
}

#[test]
fn hatchedit_add_boundaries_appends_one_loop_per_selected_object() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (square, island, hatch) = square_with_island_hatch(&mut app);
    let before = hatch_paths(&app, hatch);
    assert_eq!(before.len(), 2, "the square and the island are the two loops");
    assert_eq!(before[0].boundary_handles, vec![square]);
    assert_eq!(before[1].boundary_handles, vec![island]);

    let outside = add_circle(&mut app, (80.0, 15.0), 5.0);
    hatchedit_add_boundaries(&mut app, hatch, vec![outside]);

    let after = hatch_paths(&app, hatch);
    assert_eq!(after.len(), 3, "the added circle is a third loop");
    assert_eq!(after[0], before[0], "the square's loop is unchanged");
    assert_eq!(after[1], before[1], "the island's loop is unchanged");
    assert_eq!(after[2].boundary_handles, vec![outside], "its own association");
    assert!(
        matches!(app.tabs[i].scene.document.get_entity(hatch), Some(EntityType::Hatch(h)) if h.is_associative),
        "the hatch stays associative"
    );
}

#[test]
fn moving_an_added_boundary_regenerates_only_its_loop() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (_, _, hatch) = square_with_island_hatch(&mut app);
    let outside = add_circle(&mut app, (80.0, 15.0), 5.0);
    hatchedit_add_boundaries(&mut app, hatch, vec![outside]);
    let before = hatch_paths(&app, hatch);

    app.tabs[i].scene.transform_entities(
        &[outside],
        &crate::command::EntityTransform::Translate(DVec3::new(10.0, 0.0, 0.0)),
    );

    let after = hatch_paths(&app, hatch);
    assert_eq!(after.len(), 3);
    assert_eq!(after[0], before[0], "the square's loop does not regenerate");
    assert_eq!(after[1], before[1], "the island's loop does not regenerate");
    assert_ne!(after[2], before[2], "the added loop follows the moved circle");
    let bounds = |path: &codec::entities::BoundaryPath| {
        let curves: Vec<_> = path
            .edges
            .iter()
            .filter_map(crate::entities::hatch::edge_curve)
            .collect();
        kernel::geom2d::analytic_curve_bounds(&curves).expect("loop has bounds")
    };
    let (low, high) = bounds(&after[2]);
    // The circle of radius 5 at (80, 15) moved 10 along x: x 85..95, y 10..20.
    assert!((low[0] - 85.0).abs() < 1.0e-9 && (high[0] - 95.0).abs() < 1.0e-9, "{low:?} {high:?}");
    assert!((low[1] - 10.0).abs() < 1.0e-9 && (high[1] - 20.0).abs() < 1.0e-9, "{low:?} {high:?}");
}

#[test]
fn a_refused_hatchedit_add_leaves_hatch_history_and_revision_unchanged() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (square, island, hatch) = square_with_island_hatch(&mut app);
    // An open line bounds no closed region: nothing can be added, so the Add prompt refuses it and keeps asking.
    let open = add_line(&mut app, (200.0, 0.0), (240.0, 0.0));
    let before = hatch_paths(&app, hatch);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision_before = app.tabs[i].scene.entity_revision;

    let reported_at = app.command_line.history.len();
    enter_hatchedit_add(&mut app, hatch);
    refused(&mut app, "HATCHEDIT: no selected object can be added", |a| {
        a.feed_command(StepInput::SelectionComplete(vec![open]))
    });
    let reported = reported_since(&app, reported_at);
    assert!(
        reported.iter().any(|text| text.contains("no selected object can be added")),
        "{reported:?}"
    );
    assert!(app.tabs[i].active_cmd.is_some(), "HATCHEDIT keeps asking after a refusal");
    assert_eq!(hatch_paths(&app, hatch), before, "the hatch is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step");
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before, "no revision");

    // Objects that are already boundaries add nothing, and say so.
    let reported_at = app.command_line.history.len();
    refused(&mut app, "HATCHEDIT: no selected object can be added", |a| {
        a.feed_command(StepInput::SelectionComplete(vec![island, square]))
    });
    let reported = reported_since(&app, reported_at);
    assert!(
        reported.iter().any(|text| text.contains("no selected object can be added")),
        "{reported:?}"
    );
    assert_eq!(hatch_paths(&app, hatch), before, "the hatch is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step");
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before, "no revision");
}

/// HATCHEDIT on `hatch`, then `-`: the Remove prompt is waiting for objects.
fn enter_hatchedit_remove(app: &mut OpenCADStudio, hatch: Handle) {
    succeeds(app, |a| a.run_command_line("HATCHEDIT"));
    succeeds(app, |a| a.feed_command(StepInput::EntityPick(hatch, DVec3::new(10.0, 10.0, 0.0))));
    succeeds(app, |a| a.feed_active_cmd("-"));
}

/// HATCHEDIT's Remove boundaries on `hatch`: `-`, then the objects `picked`.
fn hatchedit_remove_boundaries(app: &mut OpenCADStudio, hatch: Handle, picked: Vec<Handle>) {
    enter_hatchedit_remove(app, hatch);
    succeeds(app, |a| a.feed_command(StepInput::SelectionComplete(picked)));
}

// D2-012 repair: Remove deletes the island loop whose source is picked, so the area grows by the
// island's area. The square with its island is 5293.1417 (AutoCAD), the square alone 6000.
#[test]
fn hatchedit_remove_takes_an_island_loop_and_the_area_grows_by_its_area() {
    let mut app = fresh_app();
    let (_, island, hatch) = square_with_island_hatch(&mut app);
    assert_close(boundary_area(&hatches(&app)[0]), 5293.1417, "square with island");
    hatchedit_remove_boundaries(&mut app, hatch, vec![island]);
    let committed = hatches(&app);
    assert_eq!(committed[0].paths.len(), 1, "the island loop is gone");
    assert_close(boundary_area(&committed[0]), 6000.0, "square alone");
}

// An island added by Add boundaries is removed again, and the loops that remain stay as they were.
#[test]
fn an_added_island_is_removed_again_and_the_remaining_loops_stay() {
    let mut app = fresh_app();
    let (_, island, hatch) = square_with_island_hatch(&mut app);
    let outside = add_circle(&mut app, (80.0, 15.0), 5.0);
    hatchedit_add_boundaries(&mut app, hatch, vec![outside]);
    assert_eq!(hatch_paths(&app, hatch).len(), 3);
    hatchedit_remove_boundaries(&mut app, hatch, vec![outside]);
    let after = hatch_paths(&app, hatch);
    assert_eq!(after.len(), 2, "the added island is gone");
    assert_eq!(after[1].boundary_handles, vec![island], "the first island stays");
    assert_close(boundary_area(&hatches(&app)[0]), 5293.1417, "square with its own island");
}

// Remove refuses the outer boundary: the message is AutoCAD's, and nothing changes.
#[test]
fn hatchedit_remove_refuses_the_outer_loop_and_changes_nothing() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let (square, _, hatch) = square_with_island_hatch(&mut app);
    let before = hatch_paths(&app, hatch);
    let undo_before = app.tabs[i].history.undo_stack.len();
    let revision_before = app.tabs[i].scene.entity_revision;
    let reported_at = app.command_line.history.len();
    enter_hatchedit_remove(&mut app, hatch);
    refused(&mut app, "Object selected is not a derived island.", |a| {
        a.feed_command(StepInput::SelectionComplete(vec![square]))
    });
    let reported = reported_since(&app, reported_at);
    assert!(
        reported.iter().any(|text| text.contains("Object selected is not a derived island.")),
        "{reported:?}"
    );
    assert_eq!(hatch_paths(&app, hatch), before, "the hatch is unchanged");
    assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo step");
    assert_eq!(app.tabs[i].scene.entity_revision, revision_before, "no revision");
}

// A mixed Add adds the closed circle and names the open line it skips.
#[test]
fn hatchedit_add_takes_the_closed_objects_and_names_the_skipped_line() {
    let mut app = fresh_app();
    let (_, _, hatch) = square_with_island_hatch(&mut app);
    let outside = add_circle(&mut app, (80.0, 15.0), 5.0);
    let open = add_line(&mut app, (200.0, 0.0), (240.0, 0.0));
    let reported_at = app.command_line.history.len();
    hatchedit_add_boundaries(&mut app, hatch, vec![outside, open]);
    let after = hatch_paths(&app, hatch);
    assert_eq!(after.len(), 3, "the circle is added");
    assert_eq!(after[2].boundary_handles, vec![outside]);
    let reported = reported_since(&app, reported_at);
    let skipped = format!("{:X}", open.value());
    assert!(
        reported
            .iter()
            .any(|text| text.contains("Skipped 1 object(s)") && text.contains(&skipped)),
        "{reported:?}"
    );
}
