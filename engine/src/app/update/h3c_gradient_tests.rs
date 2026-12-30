//! H3-C item 1: HATCH's Properties → Gradient, fed one token at a time as the
//! keyboard feeds them. The AutoCAD references (plan/autocad/scripts/h3c-*.scr, DXF in
//! plan/autocad/ref) gave: `P G S 1 0.5` one colour (452 = 1, 462 = 0.5, both 463
//! entries the colour, centred 461 = 0); `P G T 1 5` two colours (452 = 0, 463 0.0 red,
//! 463 1.0 blue, 462 = 1.0); `P G GR_CYLIN 45 No` (470 CYLINDER, 460 = 0.7854, 461 = 1.0);
//! Enter at the name prompt asks the angle and the centring (30 and Yes gives 460 =
//! 0.5236, 461 = 0.0); the name prompt takes the GR_ codes only ("CYLINDER" is unknown).

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{refused, succeeds};
use crate::command::StepInput;
use crate::scene::model::hatch_model::{GradientKind, HatchPattern};
use codec::entities::Circle;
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

fn add_circle(app: &mut OpenCADStudio, centre: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(centre.0, centre.1, 0.0);
    circle.radius = radius;
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    app.tabs[i].scene.fit_all();
    handle
}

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

fn pick(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn enter(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

/// Starts HATCH on a circle of radius 50 at the origin and answers Properties → Gradient.
fn hatch_gradient_started() -> OpenCADStudio {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    app
}

fn committed_gradient(app: &OpenCADStudio) -> codec::entities::hatch::HatchGradientPattern {
    let hatches = hatches(app);
    assert_eq!(hatches.len(), 1, "one gradient hatch is committed");
    hatches[0].gradient_color.clone()
}

fn rgb(colour: &Color) -> (u8, u8, u8) {
    colour.rgb().expect("a gradient colour is a colour")
}

#[test]
fn gradient_name_list_names_the_nine_gradients() {
    let mut app = hatch_gradient_started();
    let before = app.command_line.history.len();
    succeeds(&mut app, |a| a.feed_active_cmd("?"));
    let listed = reported_since(&app, before).join(" ");
    for code in ["GR_LINEAR", "GR_CYLIN", "GR_INVCYL", "GR_SPHER", "GR_HEMISP", "GR_CURVED", "GR_INVSPH", "GR_INVHEM", "GR_INVCUR"] {
        assert!(listed.contains(code), "{code} in {listed}");
    }
    assert!(prompt_of(&app).contains("Enter a gradient name"), "{}", prompt_of(&app));
}

#[test]
fn one_colour_gradient_is_stored_as_autocad_writes_it() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    assert!(prompt_of(&app).contains("New gradient color"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    assert!(prompt_of(&app).contains("shade or tint value"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("0.5"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    // AutoCAD 2027, e-one probe: 452 = 1, 462 = 0.5, two 463 entries both red, 461 = 0.
    let gradient = committed_gradient(&app);
    assert!(gradient.enabled);
    assert!(gradient.is_single_color, "452 = 1");
    assert_eq!(gradient.color_tint, 0.5, "462");
    assert_eq!(gradient.shift, 0.0, "461 centred");
    assert_eq!(gradient.angle, 0.0, "460");
    assert_eq!(gradient.name, "LINEAR", "470");
    assert_eq!(gradient.colors.len(), 2, "453 = 2");
    assert!(gradient.colors.iter().all(|entry| rgb(&entry.color) == (255, 0, 0)));
    assert_eq!(gradient.colors[0].value, 0.0);
    assert_eq!(gradient.colors[1].value, 1.0);
}

#[test]
fn two_colour_gradient_stores_colour_one_at_zero_and_colour_two_at_one() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(prompt_of(&app).contains("New gradient color"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    assert!(prompt_of(&app).contains("second color"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    // AutoCAD 2027, e-gradient-2c probe: 452 = 0, 462 = 1.0, 463 0.0 red, 463 1.0 blue.
    let gradient = committed_gradient(&app);
    assert!(!gradient.is_single_color, "452 = 0");
    assert_eq!(gradient.color_tint, 1.0, "462");
    assert_eq!(gradient.name, "LINEAR");
    assert_eq!(gradient.colors.len(), 2);
    assert_eq!(rgb(&gradient.colors[0].color), (255, 0, 0));
    assert_eq!(rgb(&gradient.colors[1].color), (0, 0, 255));
}

#[test]
fn gradient_name_angle_and_centring_follow_the_name_prompt() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("GR_CYLIN"));
    assert!(prompt_of(&app).contains("angle for the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("45"));
    assert!(prompt_of(&app).contains("Center the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("No"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    // AutoCAD 2027, g9 probe: 470 CYLINDER, 460 = 0.7854, 461 = 1.0, 453 = 2.
    let gradient = committed_gradient(&app);
    assert_eq!(gradient.name, "CYLINDER");
    assert!((gradient.angle - 45f64.to_radians()).abs() < 1e-12, "460 = {}", gradient.angle);
    assert_eq!(gradient.shift, 1.0, "461 not centred");
    assert_eq!(gradient.colors.len(), 2);
}

#[test]
fn enter_at_the_name_prompt_keeps_the_gradient_and_asks_angle_then_centring() {
    let mut app = hatch_gradient_started();
    enter(&mut app);
    assert!(prompt_of(&app).contains("angle for the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("30"));
    succeeds(&mut app, |a| a.feed_active_cmd("Yes"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    // AutoCAD 2027, g7 probe: 460 = 0.5236, 461 = 0.0, default blue and yellow.
    let gradient = committed_gradient(&app);
    assert!((gradient.angle - 30f64.to_radians()).abs() < 1e-12);
    assert_eq!(gradient.shift, 0.0);
    assert_eq!(gradient.name, "LINEAR");
    assert_eq!(rgb(&gradient.colors[0].color), (0, 0, 255), "default colour 1 is blue");
    assert_eq!(rgb(&gradient.colors[1].color), (255, 255, 0), "default colour 2 is yellow");
}

#[test]
fn unknown_gradient_name_is_refused_and_asked_again() {
    let mut app = hatch_gradient_started();
    app.command_line.last_error = None;
    refused(&mut app, "Unknown gradient name.", |a| a.feed_active_cmd("CYLINDER"));
    assert_eq!(app.command_line.last_error.as_deref(), Some("Unknown gradient name."));
    assert!(prompt_of(&app).contains("Enter a gradient name"), "{}", prompt_of(&app));
}

#[test]
fn truecolour_gradient_entries_take_red_green_blue() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(prompt_of(&app).contains("Red,Green,Blue"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("255,0,0"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0,255"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let gradient = committed_gradient(&app);
    assert_eq!(rgb(&gradient.colors[0].color), (255, 0, 0));
    assert_eq!(rgb(&gradient.colors[1].color), (0, 0, 255));
}

#[test]
fn shade_or_tint_outside_zero_to_one_is_refused() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    app.command_line.last_error = None;
    refused(
        &mut app,
        "\"2\" is not a shade or tint value from 0 to 1.",
        |a| a.feed_active_cmd("2"),
    );
    assert!(app.command_line.last_error.is_some(), "2 is refused");
    assert!(prompt_of(&app).contains("shade or tint value"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("0.25"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    assert_eq!(committed_gradient(&app).color_tint, 0.25);
}

#[test]
fn preview_fills_with_the_gradient_being_committed() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    let i = app.active_tab;
    let previews = app.tabs[i]
        .active_cmd
        .as_mut()
        .map(|command| {
            command.on_mouse_move(DVec3::new(0.0, 0.0, 0.0));
            command.hatch_preview_models().unwrap_or_default()
        })
        .unwrap_or_default();
    assert_eq!(previews.len(), 1, "the gradient shows under the cursor");
    match &previews[0].pattern {
        HatchPattern::Gradient { kind, invert, tint, .. } => {
            assert_eq!(*kind, GradientKind::Linear);
            assert!(!invert);
            assert_eq!(*tint, None, "a two-colour preview has no tint");
        }
        other => panic!("expected a gradient preview, got {other:?}"),
    }
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    assert_eq!(hatches(&app).len(), 1);
}

/// HATCHEDIT on the gradient hatch, token by token as the e-gradient-2c-30 probe types
/// it: `L P Enter Enter 30 No`.
#[test]
fn hatchedit_p_on_a_gradient_takes_the_angle_and_centring_as_autocad() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let handle = {
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .document
            .entities()
            .find_map(|entity| match entity {
                EntityType::Hatch(hatch) => Some(hatch.common.handle),
                _ => None,
            })
            .expect("the gradient hatch is in the drawing");
        app.tabs[i].scene.select_entity(handle, false);
        handle
    };
    succeeds(&mut app, |a| a.run_command_line("HATCHEDIT"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    assert!(prompt_of(&app).contains("Enter a pattern name"), "{}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("Enter a gradient name"), "{}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("angle for the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("30"));
    assert!(prompt_of(&app).contains("Center the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("No"));
    let gradient = committed_gradient(&app);
    assert!((gradient.angle - 30f64.to_radians()).abs() < 1e-12, "460 = {}", gradient.angle);
    assert_eq!(gradient.shift, 1.0, "461 not centred");
    assert_eq!(gradient.name, "LINEAR");
    assert_eq!(gradient.colors.len(), 2, "the colours are kept");
    assert_eq!(rgb(&gradient.colors[0].color), (255, 0, 0));
    assert_eq!(rgb(&gradient.colors[1].color), (0, 0, 255));
    // The drawn fill follows the edit: the render model is rebuilt from the entity.
    let i = app.active_tab;
    match app.tabs[i].scene.hatches.get(&handle).map(|model| model.pattern.clone()) {
        Some(HatchPattern::Gradient { angle_deg, shift, .. }) => {
            assert!((angle_deg - 30.0).abs() < 1e-3, "{angle_deg}");
            assert_eq!(shift, 1.0);
        }
        other => panic!("the fill is a gradient: {other:?}"),
    }
}

/// The gradient angle takes two points as AutoCAD's -HATCH does: the angle of the line
/// from the first to the second point. AutoCAD 2027 (plan/autocad/logs/h3c-i1-angle-45.log):
/// `GR_LINEAR`, 0,0, 10,10 gives 460 = 0.7853981633974483 (45 degrees), 461 = 0.
#[test]
fn gradient_angle_takes_two_points_as_the_line_angle() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("GR_LINEAR"));
    assert!(prompt_of(&app).contains("angle for the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    assert!(prompt_of(&app).contains("Specify second point"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("10,10"));
    assert!(prompt_of(&app).contains("Center the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Yes"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let gradient = committed_gradient(&app);
    assert!((gradient.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-12, "460 = {}", gradient.angle);
    assert_eq!(gradient.shift, 0.0, "461 centred");
}

/// The second point must differ from the first, and a refused second point keeps the
/// first point and asks again; a value typed at the second point is refused too.
#[test]
fn gradient_angle_second_point_equal_to_the_first_is_refused() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("GR_LINEAR"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    app.command_line.last_error = None;
    refused(
        &mut app,
        "The second point must differ from the first point.",
        |a| a.feed_active_cmd("0,0"),
    );
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("The second point must differ from the first point.")
    );
    assert!(prompt_of(&app).contains("Specify second point"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("0,10"));
    assert!(prompt_of(&app).contains("Center the gradient"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Yes"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    // 0,0 to 0,10 is 90 degrees.
    assert!((committed_gradient(&app).angle - std::f64::consts::FRAC_PI_2).abs() < 1e-12);
}

/// Enter at the second point is refused by name; the angle prompt keeps a typed number.
#[test]
fn enter_at_the_second_point_is_refused_and_a_typed_angle_still_works() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("GR_LINEAR"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    app.command_line.last_error = None;
    refused(&mut app, "Specify second point: pick a point or type its coordinates.", |a| {
        a.feed_command(StepInput::Enter)
    });
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("Specify second point: pick a point or type its coordinates.")
    );
    assert!(prompt_of(&app).contains("Specify second point"), "{}", prompt_of(&app));
}

/// The one-colour gradient, stored as AutoCAD stores it (plan/autocad/ref/h3c-*.dxf probes):
/// SOLID as the pattern name (code 2), 70 = 1, 76 = 1, 450 = 1, 451 = 0, 460 = 0, 461 = 0,
/// 452 = 1, 462 = 0.5, 453 = 2 entries of colour 1, 470 = LINEAR, area 7853.9816.
#[test]
fn one_colour_gradient_round_trips_through_dxf_and_dwg() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.5"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let i = app.active_tab;
    let dxf = {
        let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .expect("write DXF");
        codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF")
    };
    let dwg = {
        let bytes = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("write DWG");
        codec::DwgReader::from_stream(std::io::Cursor::new(bytes)).read().expect("read DWG")
    };
    for (format, document) in [("DXF", &dxf), ("DWG", &dwg)] {
        let hatch = first_gradient_hatch(document);
        assert_eq!(hatch.pattern.name, "SOLID", "{format}: code 2 is SOLID as AutoCAD writes it");
        assert!(hatch.is_solid, "{format}: 70 = 1");
        assert_eq!(hatch.pattern_type, codec::entities::HatchPatternType::Predefined, "{format}: 76 = 1");
        let gradient = &hatch.gradient_color;
        assert!(gradient.enabled, "{format}: 450");
        assert_eq!(gradient.reserved, 0, "{format}: 451");
        assert_eq!(gradient.angle, 0.0, "{format}: 460");
        assert_eq!(gradient.shift, 0.0, "{format}: 461 centred");
        assert!(gradient.is_single_color, "{format}: 452 = 1");
        assert_eq!(gradient.color_tint, 0.5, "{format}: 462");
        assert_eq!(gradient.name, "LINEAR", "{format}: 470");
        assert_eq!(gradient.colors.len(), 2, "{format}: 453 = 2");
        assert_eq!(gradient.colors[0].value, 0.0, "{format}: 463 first value");
        assert_eq!(gradient.colors[1].value, 1.0, "{format}: 463 second value");
        assert!(gradient.colors.iter().all(|entry| rgb(&entry.color) == (255, 0, 0)), "{format}: colour 1");
        assert_close(crate::entities::hatch::boundary_area(&hatch), 7853.9816, format);
    }
}

/// The two-colour gradient at 45 degrees, not centred, as AutoCAD stores it: 452 = 0,
/// 462 = 1.0, 460 = 0.7853981633974483, 461 = 1.0, 463 0.0 blue and 1.0 yellow, 470 CYLINDER.
#[test]
fn two_colour_gradient_round_trips_angle_and_centring_through_dxf_and_dwg() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("GR_CYLIN"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    succeeds(&mut app, |a| a.feed_active_cmd("10,10"));
    succeeds(&mut app, |a| a.feed_active_cmd("No"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let i = app.active_tab;
    let dxf = {
        let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
            .write_to_vec()
            .expect("write DXF");
        codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
            .expect("open DXF")
            .read()
            .expect("read DXF")
    };
    let dwg = {
        let bytes = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("write DWG");
        codec::DwgReader::from_stream(std::io::Cursor::new(bytes)).read().expect("read DWG")
    };
    for (format, document) in [("DXF", &dxf), ("DWG", &dwg)] {
        let hatch = first_gradient_hatch(document);
        assert_eq!(hatch.pattern.name, "SOLID", "{format}: code 2");
        let gradient = &hatch.gradient_color;
        assert!(gradient.enabled, "{format}: 450");
        assert!(!gradient.is_single_color, "{format}: 452 = 0");
        assert_eq!(gradient.color_tint, 1.0, "{format}: 462");
        assert!(
            (gradient.angle - std::f64::consts::FRAC_PI_4).abs() < 1e-12,
            "{format}: 460 = {}",
            gradient.angle
        );
        assert_eq!(gradient.shift, 1.0, "{format}: 461 not centred");
        assert_eq!(gradient.name, "CYLINDER", "{format}: 470");
        assert_eq!(gradient.colors.len(), 2, "{format}: 453 = 2");
        assert_eq!(rgb(&gradient.colors[0].color), (0, 0, 255), "{format}: colour 1 blue");
        assert_eq!(rgb(&gradient.colors[1].color), (255, 255, 0), "{format}: colour 2 yellow");
        assert_close(crate::entities::hatch::boundary_area(&hatch), 7853.9816, format);
    }
}

/// The first gradient hatch of a document read back from a file.
fn first_gradient_hatch(document: &codec::CadDocument) -> codec::entities::Hatch {
    document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Hatch(hatch) if hatch.gradient_color.enabled => Some(hatch.clone()),
            _ => None,
        })
        .expect("the gradient hatch is in the file")
}

fn assert_close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() <= 1.0e-4,
        "{what}: area {actual} != {expected}"
    );
}

/// AutoCAD 2027 (plan/autocad/ref/h3c-i2-gradient-gf2.dxf, one-colour block at tint 0.25):
/// 463 0.0 is colour 1 (63 5, 421 255 blue) and 463 1.0 is its shade (421 128, navy);
/// 452 = 1 and 462 = 0.25.
#[test]
fn one_colour_gradient_second_stop_is_its_shade_as_autocad() {
    let mut app = hatch_gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.25"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let gradient = committed_gradient(&app);
    assert!(gradient.is_single_color, "452 = 1");
    assert_eq!(gradient.color_tint, 0.25, "462");
    assert_eq!(rgb(&gradient.colors[0].color), (0, 0, 255), "463 at 0 is colour 1");
    assert_eq!(rgb(&gradient.colors[1].color), (0, 0, 128), "463 at 1 is the shade");
}

/// The chips of the active command: each label and its keyword.
fn option_pairs(app: &OpenCADStudio) -> Vec<(String, String)> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| {
            command.options().into_iter().map(|option| (option.label, option.keyword)).collect()
        })
        .unwrap_or_default()
}

/// The prompt AutoCAD 2027 shows for GRADIENT (plan/autocad/logs/h3c-i2-gradient-cmd.log).
const GRADIENT_PROMPT: &str = "GRADIENT  Pick internal point or [Select objects/remove Boundaries]:";

/// GRADIENT started from the command line, as the keyboard types it.
fn gradient_started() -> OpenCADStudio {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    app
}

#[test]
fn gradient_command_prompt_and_chips_are_autocads() {
    let app = gradient_started();
    assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{}", prompt_of(&app));
    assert_eq!(
        option_pairs(&app),
        vec![
            ("Select objects".to_string(), "S".to_string()),
            ("Remove boundaries".to_string(), "B".to_string()),
        ],
        "AutoCAD's GRADIENT prompt offers Select objects and remove Boundaries only"
    );
}

/// The ribbon's Gradient button sends this message: a command event for GRADIENT.
#[test]
fn gradient_ribbon_button_starts_the_gradient_command() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let _ = app.update(crate::app::Message::RibbonToolClick {
        tool_id: "GRADIENT".to_string(),
        event: crate::modules::ModuleEvent::Command("GRADIENT".to_string()),
    });
    assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{}", prompt_of(&app));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    assert_eq!(hatches(&app).len(), 1, "the button's gradient is committed");
}

/// GRADIENT takes only S and B at its prompt: a keyword of HATCH's top prompt is refused
/// and the prompt and its chips stay as they were.
#[test]
fn gradient_command_refuses_the_keywords_it_does_not_take() {
    let mut app = gradient_started();
    let before = option_pairs(&app);
    for keyword in ["P", "A", "O", "CO", "LA"] {
        app.command_line.last_error = None;
        refused(
            &mut app,
            "Expected valid coordinates, a value or an applicable command option.",
            |a| a.feed_active_cmd(keyword),
        );
        assert!(app.command_line.last_error.is_some(), "{keyword} is refused");
        assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{keyword}: {}", prompt_of(&app));
        assert_eq!(option_pairs(&app), before, "{keyword} leaves the chips");
    }
}

/// Select objects asks its prompt and Enter returns to the pick, as HATCH's does. Remove
/// Boundaries has nothing to remove before an object is selected, and says so by name.
#[test]
fn gradient_command_select_objects_and_remove_boundaries_return_to_the_pick() {
    let mut app = gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    assert_eq!(prompt_of(&app), "GRADIENT  Select objects:");
    enter(&mut app);
    assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{}", prompt_of(&app));
    app.command_line.last_error = None;
    refused(&mut app, "No boundaries have been created to remove.", |a| a.feed_active_cmd("B"));
    assert_eq!(
        app.command_line.last_error.as_deref(),
        Some("No boundaries have been created to remove.")
    );
    assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{}", prompt_of(&app));
}

/// Several regions picked before Enter commit as one gradient hatch with a loop for each,
/// and the preview shows both regions before the commit.
#[test]
fn gradient_command_takes_several_regions_before_enter_as_one_hatch() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    let i = app.active_tab;
    pick(&mut app, 0.0, 0.0);
    pick(&mut app, 200.0, 0.0);
    assert!(prompt_of(&app).starts_with(GRADIENT_PROMPT), "{}", prompt_of(&app));
    let previews = app.tabs[i]
        .active_cmd
        .as_mut()
        .map(|command| {
            command.on_mouse_move(DVec3::new(900.0, 900.0, 0.0));
            command.hatch_preview_models().unwrap_or_default()
        })
        .unwrap_or_default();
    assert_eq!(previews.len(), 1, "the two regions are one preview");
    assert_eq!(previews[0].boundary_paths.as_ref().map(|paths| paths.len()), Some(2));
    assert_eq!(hatches(&app).len(), 0, "nothing is committed before Enter");
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch for both regions");
    assert_eq!(committed[0].paths.len(), 2, "a loop for each region");
    assert_eq!(committed[0].gradient_color.name, "LINEAR");
}

/// Enter with no region picked makes nothing and ends the command.
#[test]
fn gradient_command_enter_without_a_region_makes_nothing() {
    let mut app = gradient_started();
    enter(&mut app);
    assert!(hatches(&app).is_empty());
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "the command ends");
}

/// The gradient HATCH P G sets is the one GRADIENT takes next: name, angle and centring,
/// as AutoCAD's GFNAME, GFANG and GFSHIFT (plan/autocad/ref/h3c-i2-gradient-gf2.dxf:
/// GFNAME 2 is CYLINDER, GFANG 30 gives 460 = 0.5236, GFSHIFT 1 gives 461 = 1.0).
#[test]
fn gradient_command_takes_the_remembered_gradient() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("GR_CYLIN"));
    succeeds(&mut app, |a| a.feed_active_cmd("45"));
    succeeds(&mut app, |a| a.feed_active_cmd("No"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2);
    let gradient = &committed[1].gradient_color;
    assert_eq!(gradient.name, "CYLINDER", "GFNAME 2");
    assert!((gradient.angle - 45f64.to_radians()).abs() < 1e-12, "GFANG 45");
    assert_eq!(gradient.shift, 1.0, "GFSHIFT 1 is not centred");
    assert_eq!(gradient.colors.len(), 2, "two colours, as remembered");
}

/// One colour remembered by HATCH P G (GFCLRSTATE 1, GFCLRLUM 0.25) is the one GRADIENT
/// takes, its second stop the shade (plan/autocad/ref/h3c-i2-gradient-gf2.dxf).
#[test]
fn gradient_command_takes_the_remembered_one_colour_shade() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.25"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    let gradient = &committed[1].gradient_color;
    assert!(gradient.is_single_color, "GFCLRSTATE 1");
    assert_eq!(gradient.color_tint, 0.25, "GFCLRLUM 0.25");
    assert_eq!(rgb(&gradient.colors[1].color), (0, 0, 128), "the shade");
}

/// The gradient the drawing remembers is stored as AutoCAD's GF variables, and comes back
/// through DXF and DWG.
#[test]
fn gradient_settings_are_stored_as_gf_variables_and_round_trip() {
    use crate::modules::draw::draw::hatch::remembered_appearance;
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("GR_CYLIN"));
    succeeds(&mut app, |a| a.feed_active_cmd("30"));
    succeeds(&mut app, |a| a.feed_active_cmd("No"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let i = app.active_tab;
    let document = &app.tabs[i].scene.document;
    assert_eq!(document.drawing_variable("GFNAME"), Some("2"));
    assert_eq!(document.drawing_variable("GFANG"), Some("30"));
    assert_eq!(document.drawing_variable("GFSHIFT"), Some("1"));
    assert_eq!(document.drawing_variable("GFCLRSTATE"), Some("0"));
    assert_eq!(document.drawing_variable("GFCLR1"), Some("5"));
    assert_eq!(document.drawing_variable("GFCLR2"), Some("2"));
    let remembered = remembered_appearance(document);
    let bytes = codec::DxfWriter::new(document).write_to_vec().expect("write DXF");
    let back = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_eq!(remembered_appearance(&back).gradient, remembered.gradient, "kept by DXF");
    let bytes = codec::DwgWriter::write_to_vec(document).expect("write DWG");
    let back = codec::DwgReader::from_stream(std::io::Cursor::new(bytes))
        .read()
        .expect("read DWG");
    assert_eq!(remembered_appearance(&back).gradient, remembered.gradient, "kept by DWG");
}

/// GRADIENT makes no pattern, so the HATCH pattern the drawing remembers stays.
#[test]
fn gradient_command_keeps_the_remembered_hatch_pattern() {
    use crate::modules::draw::draw::hatch::remembered_appearance;
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("ANSI37"));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("30"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let pattern = remembered_appearance(&app.tabs[app.active_tab].scene.document)
        .pattern
        .expect("the pattern is remembered");
    assert_eq!(pattern.name, "ANSI37", "HPNAME is not changed by GRADIENT");
    assert_eq!(pattern.scale, 2.0);
}

/// The preview of the region under the cursor is the gradient the click commits.
#[test]
fn gradient_command_preview_is_the_committed_gradient() {
    let mut app = gradient_started();
    let i = app.active_tab;
    let preview = app.tabs[i]
        .active_cmd
        .as_mut()
        .map(|command| {
            command.on_mouse_move(DVec3::new(0.0, 0.0, 0.0));
            command.hatch_preview_models().unwrap_or_default()
        })
        .unwrap_or_default();
    assert_eq!(preview.len(), 1, "the region under the cursor shows");
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    match &preview[0].pattern {
        HatchPattern::Gradient { kind, invert, shift, angle_deg, tint, .. } => {
            assert_eq!(*kind, GradientKind::Linear);
            assert!(!invert);
            assert_eq!(*shift, 0.0);
            assert_eq!(*angle_deg, 0.0);
            assert_eq!(*tint, None, "a two-colour preview has no tint");
        }
        other => panic!("expected a gradient preview, got {other:?}"),
    }
    let gradient = &committed[0].gradient_color;
    assert_eq!(gradient.name, "LINEAR");
    assert_eq!(gradient.shift, 0.0);
    assert!(!gradient.is_single_color);
}

/// The picked point is in the UCS plane: `0,0` typed in a UCS whose origin is 100,200 is
/// the world point 100,200, so the circle there is the region picked.
#[test]
fn gradient_command_picks_in_the_ucs_plane() {
    let mut app = fresh_app();
    add_circle(&mut app, (100.0, 200.0), 50.0);
    let i = app.active_tab;
    let mut ucs = codec::tables::Ucs::new("GR01");
    ucs.origin = Vector3::new(100.0, 200.0, 0.0);
    ucs.x_axis = Vector3::new(1.0, 0.0, 0.0);
    ucs.y_axis = Vector3::new(0.0, 1.0, 0.0);
    app.tabs[i].active_ucs = Some(ucs);
    succeeds(&mut app, |a| a.run_command_line("GRADIENT"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "the UCS point finds the circle");
    assert_close(crate::entities::hatch::boundary_area(&committed[0]), 7853.9816, "UCS circle");
}

/// Select objects, once ended, leaves the chips as they were at the GRADIENT prompt.
#[test]
fn gradient_command_chips_return_after_select_objects() {
    let mut app = gradient_started();
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    enter(&mut app);
    assert_eq!(
        option_pairs(&app),
        vec![
            ("Select objects".to_string(), "S".to_string()),
            ("Remove boundaries".to_string(), "B".to_string()),
        ]
    );
}

/// AutoCAD 2027 (plan/autocad/logs/h3c-i2-gradient-gf2.log, one-colour then two-colour at GFCLRLUM
/// 0.25): a two-colour gradient keeps GFCLRLUM, and 462 holds that tint.
#[test]
fn two_colour_gradient_keeps_gfclrlum_and_writes_it_to_462() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.25"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("3"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2, "two gradient hatches");
    let two_colour = &committed[1].gradient_color;
    assert!(!two_colour.is_single_color, "452 = 0");
    assert_eq!(two_colour.color_tint, 0.25, "462 holds GFCLRLUM");
    assert_eq!(
        app.tabs[app.active_tab].scene.document.drawing_variable("GFCLRLUM"),
        Some("0.25"),
        "GFCLRLUM is kept"
    );
}

/// AutoCAD keeps GFCLR2 through a one-colour gradient: the next two-colour gradient offers it.
#[test]
fn one_colour_gradient_keeps_gfclr2() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("3"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.5"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let document = &app.tabs[app.active_tab].scene.document;
    assert_eq!(document.drawing_variable("GFCLR2"), Some("3"), "GFCLR2 survives a one-colour gradient");
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    assert!(prompt_of(&app).contains("3 (green)"), "the second colour offers GFCLR2: {}", prompt_of(&app));
}

/// The Properties palette's tint field (gradient_tint), edited through the app's update: one-colour
/// gradient S 5 0.5 is blue at 0.0 and blue at 1.0 (tint 0.5 is neutral); the palette sets the tint
/// to 0.25 and the second stop becomes the navy shade (0, 0, 128) of AutoCAD (462 = 0.25, 463 1.0 =
/// 421 128). HATCHEDIT's command line has no tint prompt: its gradient path is name, angle and centring.
#[test]
fn palette_tint_edit_refreshes_the_second_stop() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("G"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("5"));
    succeeds(&mut app, |a| a.feed_active_cmd("0.5"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(rgb(&committed[0].gradient_color.colors[1].color), (0, 0, 255), "neutral tint 0.5");
    let handle = committed[0].common.handle;
    let i = app.active_tab;
    app.tabs[i].scene.select_entity(handle, false);
    app.refresh_properties();
    let _ = app.update(crate::app::Message::PropGeomInput {
        field: "gradient_tint",
        value: "0.25".to_string(),
    });
    let _ = app.update(crate::app::Message::PropGeomCommit("gradient_tint"));
    let edited = hatches(&app);
    assert_eq!(edited.len(), 1);
    assert_eq!(edited[0].gradient_color.color_tint, 0.25, "462");
    assert_eq!(rgb(&edited[0].gradient_color.colors[1].color), (0, 0, 128), "the shade at 0.25");
    assert_eq!(rgb(&edited[0].gradient_color.colors[0].color), (0, 0, 255), "colour 1 is kept");
}
