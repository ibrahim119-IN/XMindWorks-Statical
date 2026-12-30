//! H4-A: the Hatch Creation tab. Each control sends the keystrokes its command-line
//! option takes. The tests press the controls with the ribbon's own messages
//! (`HatchPanelControl`, `HatchPanelDraft`, `HatchPanelSubmit`), type the same keys
//! through the keyboard path (`CommandInput` then `CommandSubmit`), and compare the
//! hatch each one commits.

use crate::app::{Message, OpenCADStudio};
use crate::modules::draw::draw::hatch::panel::{HatchControl, HatchField, HatchPanel, HatchType};
use crate::modules::draw::draw::hatch::{ExtentsCorner, HatchDrawOrder};
use codec::entities::{Circle, Hatch, HatchPatternType, HatchStyleType, Insert, Line, LwPolyline};
use codec::types::{Color, Vector2, Vector3};
use codec::{EntityType, Handle};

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
    app.tabs[i]
        .scene
        .add_entity(EntityType::Line(Line::from_points(
            Vector3::new(start.0, start.1, 0.0),
            Vector3::new(end.0, end.1, 0.0),
        )))
}

/// The 100 x 60 rectangle, as four lines, with its extents in view.
fn rectangle(app: &mut OpenCADStudio) {
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)];
    for index in 0..4 {
        add_line(app, corners[index], corners[(index + 1) % 4]);
    }
    let i = app.active_tab;
    app.tabs[i].scene.fit_all();
}

fn add_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = doc.allocate_handle();
    let _ = doc.layers.add(layer);
}

/// The rectangle drawing, with HATCH started the way the ribbon and the keyboard start it.
fn hatch_app() -> OpenCADStudio {
    let mut app = fresh_app();
    rectangle(&mut app);
    let _ = app.update(Message::Command("HATCH".to_string()));
    app
}

/// What the keyboard does with one line: the text, then Enter. An empty line is Enter.
fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

fn type_lines(app: &mut OpenCADStudio, lines: &[&str]) {
    for line in lines {
        type_line(app, line);
    }
}

fn press(app: &mut OpenCADStudio, control: HatchControl) {
    let _ = app.update(Message::HatchPanelControl(control));
}

fn committed(app: &OpenCADStudio) -> Vec<Hatch> {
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

fn panel(app: &OpenCADStudio) -> HatchPanel {
    app.ribbon
        .hatch_panel()
        .cloned()
        .expect("the Hatch Creation tab is showing")
}

/// The command-line texts reported since `before` entries were in the history.
fn reported_since(app: &OpenCADStudio, before: usize) -> Vec<String> {
    app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

/// Starts HATCH, types `setup` line by line, presses `press` if given, types `after`,
/// then picks the rectangle's inside point and commits with Enter. Returns the hatches.
fn run(setup: &[&str], press_control: Option<HatchControl>, after: &[&str]) -> Vec<Hatch> {
    let mut app = hatch_app();
    type_lines(&mut app, setup);
    if let Some(control) = press_control {
        press(&mut app, control);
    }
    type_lines(&mut app, after);
    type_line(&mut app, "50,30");
    type_line(&mut app, "");
    committed(&app)
}

/// Asserts that pressing `control` (then typing `after`) commits the same hatch as typing
/// `typed` does, and that exactly one hatch is made. Returns that hatch.
fn same_as_typed(control: HatchControl, after: &[&str], typed: &[&str]) -> Hatch {
    let by_control = run(&[], Some(control.clone()), after);
    let by_typing = run(typed, None, &[]);
    assert_eq!(by_control.len(), 1, "{control:?} makes one hatch");
    assert_eq!(
        by_control, by_typing,
        "{control:?} differs from typing {typed:?}"
    );
    by_control.into_iter().next().unwrap()
}

#[test]
fn the_tab_appears_selected_with_hatch_and_leaves_when_it_ends() {
    let mut app = fresh_app();
    rectangle(&mut app);
    app.ribbon.select(1);
    let _ = app.update(Message::Command("HATCH".to_string()));
    assert!(app.ribbon.hatch_panel().is_some(), "HATCH shows its tab");
    assert!(
        app.ribbon.hatch_tab_selected(),
        "the tab is selected as it appears"
    );
    let _ = app.update(Message::CommandEscape);
    assert!(
        app.ribbon.hatch_panel().is_none(),
        "the tab goes when HATCH ends"
    );
    assert!(!app.ribbon.hatch_tab_selected());
    assert_eq!(app.ribbon.active_index(), 1, "the previous tab comes back");
}

#[test]
fn the_tab_appears_and_leaves_with_gradient_too() {
    let mut app = fresh_app();
    rectangle(&mut app);
    let _ = app.update(Message::Command("GRADIENT".to_string()));
    let shown = panel(&app);
    assert!(shown.gradient, "GRADIENT shows the tab");
    assert!(app.ribbon.hatch_tab_selected());
    let _ = app.update(Message::CommandOptionPick(String::new()));
    assert!(
        app.ribbon.hatch_panel().is_none(),
        "Enter ends GRADIENT and its tab"
    );
}

#[test]
fn the_tab_shows_the_values_the_command_holds_and_follows_a_change() {
    let mut app = hatch_app();
    type_lines(&mut app, &["P", "ANSI32", "2", "30"]);
    let shown = panel(&app);
    assert_eq!(shown.kind, HatchType::Pattern);
    assert_eq!(shown.pattern, "ANSI32");
    assert_eq!(shown.scale, "2");
    assert!(
        shown.angle.starts_with("30"),
        "angle shows 30: {}",
        shown.angle
    );
    assert!(shown.at_top);

    press(
        &mut app,
        HatchControl::Field(HatchField::Angle, "45".to_string()),
    );
    let shown = panel(&app);
    assert!(
        shown.angle.starts_with("45"),
        "angle follows the change: {}",
        shown.angle
    );
    assert_eq!(shown.pattern, "ANSI32", "the pattern stays");
}

#[test]
fn a_pattern_from_the_gallery_is_the_properties_name_with_its_scale_and_angle_kept() {
    let hatch = same_as_typed(
        HatchControl::Pattern("ANSI32".to_string()),
        &[],
        &["P", "ANSI32", "", ""],
    );
    assert_eq!(hatch.pattern.name, "ANSI32");
}

#[test]
fn the_type_dropdown_matches_the_properties_options() {
    let solid = same_as_typed(HatchControl::Type(HatchType::Solid), &[], &["P", "S"]);
    assert!(solid.is_solid);

    let user = same_as_typed(
        HatchControl::Type(HatchType::UserDefined),
        &["45", "2", "N"],
        &["P", "U", "45", "2", "N"],
    );
    assert_eq!(user.pattern_type, HatchPatternType::UserDefined);
    assert!(!user.is_double);

    let mut app = hatch_app();
    press(&mut app, HatchControl::Type(HatchType::Gradient));
    assert!(
        prompt_of(&app).contains("gradient name"),
        "{}",
        prompt_of(&app)
    );
    assert_eq!(panel(&app).kind, HatchType::Gradient);
}

#[test]
fn colour_and_background_match_their_typed_answers() {
    let red = same_as_typed(
        HatchControl::Colour("red".to_string()),
        &[],
        &["CO", "red", ""],
    );
    assert_eq!(red.common.color, Color::Index(1));

    let back = same_as_typed(
        HatchControl::Background("yellow".to_string()),
        &[],
        &["CO", "", "yellow"],
    );
    assert_eq!(back.common.color, Color::ByLayer, "the colour stays");
}

#[test]
fn the_numeric_fields_match_their_typed_values() {
    let transparent = same_as_typed(
        HatchControl::Field(HatchField::Transparency, "30".to_string()),
        &[],
        &["T", "30"],
    );
    assert_ne!(
        transparent.common.transparency,
        codec::types::Transparency::ByLayer
    );

    // A catalog pattern's angle and scale are built into its lines, so the plain pattern is
    // the reference: the angle turns the lines by 45 degrees, the scale doubles their offsets.
    let plain = run(&["P", "", "", ""], None, &[]);
    let angled = same_as_typed(
        HatchControl::Field(HatchField::Angle, "45".to_string()),
        &[],
        &["P", "", "", "45"],
    );
    let turned = angled.pattern.lines[0].angle - plain[0].pattern.lines[0].angle;
    // The angle and scale are stored as f32, so the reference is compared at that precision.
    assert!(
        (turned - std::f64::consts::FRAC_PI_4).abs() < 1.0e-6,
        "turned {turned}"
    );

    let scaled = same_as_typed(
        HatchControl::Field(HatchField::Scale, "2".to_string()),
        &[],
        &["P", "", "2", ""],
    );
    let doubled = scaled.pattern.lines[0].offset.x / plain[0].pattern.lines[0].offset.x;
    assert!((doubled - 2.0).abs() < 1.0e-6, "doubled {doubled}");

    let gapped = same_as_typed(
        HatchControl::Field(HatchField::Gap, "1".to_string()),
        &[],
        &["G", "1"],
    );
    assert_eq!(gapped.paths.len(), 1);
}

#[test]
fn a_user_defined_pattern_takes_its_angle_spacing_and_double_as_typed() {
    let setup = ["P", "U", "45", "2", "N"];
    let double = run(&setup, Some(HatchControl::UserDouble(true)), &[]);
    assert_eq!(double, run(&["P", "U", "45", "2", "Y"], None, &[]));
    assert!(double[0].is_double);

    let spacing = run(
        &setup,
        Some(HatchControl::Field(HatchField::Spacing, "3".to_string())),
        &[],
    );
    assert_eq!(spacing, run(&["P", "U", "45", "3", "N"], None, &[]));

    let angle = run(
        &setup,
        Some(HatchControl::Field(HatchField::Angle, "30".to_string())),
        &[],
    );
    assert_eq!(angle, run(&["P", "U", "30", "2", "N"], None, &[]));

    let mut app = hatch_app();
    type_lines(&mut app, &setup);
    let shown = panel(&app);
    assert_eq!(shown.kind, HatchType::UserDefined);
    assert_eq!(shown.spacing, "2");
    assert!(!shown.double);
}

#[test]
fn a_scale_is_refused_for_a_user_defined_pattern() {
    let mut app = hatch_app();
    type_lines(&mut app, &["P", "U"]);
    let before = app.command_line.history.len();
    press(
        &mut app,
        HatchControl::Field(HatchField::Scale, "2".to_string()),
    );
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("takes spacing")),
        "{:?}",
        reported_since(&app, before)
    );
}

#[test]
fn layer_matches_the_typed_layer_answer() {
    let mut by_control = fresh_app();
    rectangle(&mut by_control);
    add_layer(&mut by_control, "Walls");
    let _ = by_control.update(Message::Command("HATCH".to_string()));
    press(&mut by_control, HatchControl::Layer("Walls".to_string()));
    type_line(&mut by_control, "50,30");
    type_line(&mut by_control, "");

    let mut by_typing = fresh_app();
    rectangle(&mut by_typing);
    add_layer(&mut by_typing, "Walls");
    let _ = by_typing.update(Message::Command("HATCH".to_string()));
    type_lines(&mut by_typing, &["LA", "Walls"]);
    type_line(&mut by_typing, "50,30");
    type_line(&mut by_typing, "");

    let hatches = committed(&by_control);
    assert_eq!(hatches.len(), 1);
    assert_eq!(hatches[0].common.layer, "Walls");
    assert_eq!(hatches, committed(&by_typing));
}

#[test]
fn origin_choices_match_their_typed_answers() {
    same_as_typed(
        HatchControl::OriginSet,
        &["3,4", "N"],
        &["O", "S", "3,4", "N"],
    );
    same_as_typed(
        HatchControl::OriginCorner(ExtentsCorner::TopRight),
        &["Y"],
        &["O", "D", "I", "Y"],
    );
    same_as_typed(
        HatchControl::OriginCorner(ExtentsCorner::BottomLeft),
        &["N"],
        &["O", "D", "L", "N"],
    );
    same_as_typed(HatchControl::OriginCurrent, &[], &["O", "U"]);
}

#[test]
fn store_as_default_answers_the_store_prompt_after_an_origin() {
    let mut app = hatch_app();
    let before = app.command_line.history.len();
    press(&mut app, HatchControl::StoreOrigin(true));
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("Set an origin first")),
        "{:?}",
        reported_since(&app, before)
    );

    press(
        &mut app,
        HatchControl::OriginCorner(ExtentsCorner::TopRight),
    );
    assert!(panel(&app).store_pending, "the origin asks to be stored");
    press(&mut app, HatchControl::StoreOrigin(true));
    assert!(!panel(&app).store_pending);
    assert_eq!(panel(&app).origin, ExtentsCorner::TopRight.label());
}

#[test]
fn associative_annotative_and_separate_match_their_typed_answers() {
    let not_associative =
        same_as_typed(HatchControl::Associative(false), &[], &["A", "A", "N", ""]);
    assert!(!not_associative.is_associative);

    same_as_typed(HatchControl::Annotative(true), &[], &["AN", "Y"]);
    same_as_typed(HatchControl::Separate(true), &[], &["A", "H", "Y", ""]);
}

#[test]
fn island_detection_and_draw_order_match_their_typed_answers() {
    same_as_typed(
        HatchControl::IslandDetection(false),
        &[],
        &["A", "I", "N", "N", ""],
    );
    same_as_typed(
        HatchControl::IslandStyle(HatchStyleType::Outer),
        &[],
        &["Y", "O"],
    );
    same_as_typed(
        HatchControl::DrawOrder(HatchDrawOrder::SendToBack),
        &[],
        &["DR", "B"],
    );
}

#[test]
fn island_style_turns_island_detection_back_on() {
    let mut app = hatch_app();
    press(&mut app, HatchControl::IslandDetection(false));
    assert!(!panel(&app).island_detection);
    press(&mut app, HatchControl::IslandStyle(HatchStyleType::Normal));
    assert!(
        panel(&app).island_detection,
        "choosing a style detects islands again"
    );
    assert_eq!(panel(&app).island_style, HatchStyleType::Normal);
}

#[test]
fn close_commits_the_picked_regions_as_enter_does() {
    let mut closed = hatch_app();
    type_line(&mut closed, "50,30");
    press(&mut closed, HatchControl::Close);
    let mut entered = hatch_app();
    type_line(&mut entered, "50,30");
    type_line(&mut entered, "");
    assert_eq!(committed(&closed).len(), 1);
    assert_eq!(committed(&closed), committed(&entered));
    assert!(
        closed.ribbon.hatch_panel().is_none(),
        "Close ends the command"
    );
}

#[test]
fn boundary_controls_open_their_prompts_and_pick_points_is_a_no_op_at_the_top() {
    let mut app = hatch_app();
    press(&mut app, HatchControl::SelectObjects);
    assert!(
        prompt_of(&app).contains("Select objects"),
        "{}",
        prompt_of(&app)
    );
    type_line(&mut app, "");

    let before = app.command_line.history.len();
    press(&mut app, HatchControl::RemoveBoundaries);
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("No boundaries")),
        "{:?}",
        reported_since(&app, before)
    );

    let mut matching = hatch_app();
    press(&mut matching, HatchControl::Match);
    assert!(
        prompt_of(&matching).contains("inherit"),
        "{}",
        prompt_of(&matching)
    );

    let mut picking = hatch_app();
    let before = picking.command_line.history.len();
    press(&mut picking, HatchControl::PickPoints);
    assert!(reported_since(&picking, before).is_empty());
    assert!(panel(&picking).at_top);
}

#[test]
fn a_control_that_does_not_apply_now_is_refused_with_the_reason() {
    let mut app = hatch_app();
    type_line(&mut app, "A");
    let before = app.command_line.history.len();
    press(&mut app, HatchControl::PickPoints);
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("waiting for an answer")),
        "{:?}",
        reported_since(&app, before)
    );
    assert!(!panel(&app).at_top);
}

#[test]
fn gradient_offers_only_its_own_controls() {
    let mut app = fresh_app();
    rectangle(&mut app);
    let _ = app.update(Message::Command("GRADIENT".to_string()));
    let before = app.command_line.history.len();
    press(&mut app, HatchControl::Type(HatchType::Solid));
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("GRADIENT takes only")),
        "{:?}",
        reported_since(&app, before)
    );
}

#[test]
fn a_typed_field_applies_on_enter_once() {
    let typed = run(&["T", "40"], None, &[]);
    let mut app = hatch_app();
    let _ = app.update(Message::HatchPanelDraft(
        HatchField::Transparency,
        "40".to_string(),
    ));
    let _ = app.update(Message::HatchPanelSubmit(HatchField::Transparency));
    type_line(&mut app, "50,30");
    type_line(&mut app, "");
    assert_eq!(committed(&app), typed);
    // A second Enter in the field, with nothing typed, changes nothing.
    let _ = app.update(Message::HatchPanelSubmit(HatchField::Transparency));
}

#[test]
fn a_change_updates_the_region_preview() {
    let mut app = hatch_app();
    type_line(&mut app, "50,30");
    let before = preview_pattern(&app);
    assert!(before.is_some(), "the region is previewed");
    press(&mut app, HatchControl::Pattern("ANSI32".to_string()));
    let after = preview_pattern(&app);
    assert_ne!(before, after, "the preview follows the pattern");

    let mut typed = hatch_app();
    type_lines(&mut typed, &["P", "ANSI32", "", ""]);
    type_line(&mut typed, "50,30");
    assert_eq!(
        after,
        preview_pattern(&typed),
        "the preview is the one the typed pattern shows"
    );
}

/// The pattern of the first region the command previews, as its lines.
fn preview_pattern(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .scene
        .preview_hatches
        .first()
        .map(|hatch| format!("{:?}", hatch.pattern))
}

#[test]
fn the_circle_island_drawing_still_commits_through_the_controls() {
    let mut app = fresh_app();
    rectangle(&mut app);
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(50.0, 30.0, 0.0);
    circle.radius = 15.0;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    let _ = app.update(Message::Command("HATCH".to_string()));
    press(&mut app, HatchControl::IslandStyle(HatchStyleType::Ignore));
    type_line(&mut app, "10,10");
    press(&mut app, HatchControl::Close);
    assert_eq!(committed(&app).len(), 1);
}

// Item 3: a derived loop that is one closed polyline keeps the polyline bit. AutoCAD writes it
// with flags 7 (external) or 22 (island), and the DXF carries those flags.

fn closed_square(x0: f64, y0: f64, x1: f64, y1: f64) -> LwPolyline {
    let mut square = LwPolyline::from_points(vec![
        Vector2::new(x0, y0),
        Vector2::new(x1, y0),
        Vector2::new(x1, y1),
        Vector2::new(x0, y1),
    ]);
    square.is_closed = true;
    square
}

/// Block PLATE holds a closed 40 x 30 polyline with a closed 10 x 10 polyline inside it, inserted at
/// (100, 0): the outer loop runs from (100, 0) to (140, 30), the island from (115, 10) to (125, 20).
fn add_plate_insert(app: &mut OpenCADStudio) {
    let i = app.active_tab;
    app.tabs[i].scene.define_block_raw(
        "PLATE",
        Vector3::new(0.0, 0.0, 0.0),
        vec![
            EntityType::LwPolyline(closed_square(0.0, 0.0, 40.0, 30.0)),
            EntityType::LwPolyline(closed_square(15.0, 10.0, 25.0, 20.0)),
        ],
    );
    app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "PLATE",
        Vector3::new(100.0, 0.0, 0.0),
    )));
    app.tabs[i].scene.fit_all();
}

/// The flags of the committed hatch's boundary paths, sorted.
fn committed_path_flags(app: &OpenCADStudio) -> Vec<u32> {
    let hatches = committed(app);
    assert_eq!(hatches.len(), 1, "one hatch");
    let mut flags: Vec<u32> = hatches[0]
        .paths
        .iter()
        .map(|path| path.flags.bits())
        .collect();
    flags.sort_unstable();
    flags
}

/// The boundary path flags (group 92) of the HATCH in the drawing's DXF, sorted.
fn dxf_hatch_path_flags(app: &OpenCADStudio) -> Vec<i32> {
    let bytes = codec::DxfWriter::new(&app.tabs[app.active_tab].scene.document)
        .write_to_vec()
        .unwrap();
    let text = String::from_utf8(bytes).unwrap();
    let lines: Vec<&str> = text.lines().map(str::trim).collect();
    let mut flags = Vec::new();
    let mut in_hatch = false;
    for pair in lines.chunks(2) {
        let [code, value] = pair else { break };
        if *code == "0" {
            in_hatch = *value == "HATCH";
        } else if in_hatch && *code == "92" {
            flags.push(value.parse().unwrap());
        }
    }
    flags.sort_unstable();
    flags
}

#[test]
fn a_block_polyline_with_an_island_is_written_as_polyline_loops_at_7_and_22() {
    let mut app = fresh_app();
    add_plate_insert(&mut app);
    let _ = app.update(Message::Command("HATCH".to_string()));
    // Inside the outer loop and outside the island: the island is a loop of the hatch.
    type_line(&mut app, "120,5");
    type_line(&mut app, "");
    assert_eq!(
        committed_path_flags(&app),
        vec![7, 22],
        "outer 7, island 22"
    );
    assert!(committed(&app)[0]
        .paths
        .iter()
        .all(|path| path.is_polyline()));
    assert_eq!(
        dxf_hatch_path_flags(&app),
        vec![7, 22],
        "the DXF carries the same flags"
    );
}

#[test]
fn a_block_of_lines_keeps_its_loop_without_the_polyline_bit() {
    let mut app = fresh_app();
    let i = app.active_tab;
    let corners = [(0.0, 0.0), (40.0, 0.0), (40.0, 30.0), (0.0, 30.0)];
    let lines: Vec<EntityType> = (0..4)
        .map(|index| {
            let (start, end) = (corners[index], corners[(index + 1) % 4]);
            EntityType::Line(Line::from_points(
                Vector3::new(start.0, start.1, 0.0),
                Vector3::new(end.0, end.1, 0.0),
            ))
        })
        .collect();
    app.tabs[i]
        .scene
        .define_block_raw("LINES", Vector3::new(0.0, 0.0, 0.0), lines);
    app.tabs[i].scene.add_entity(EntityType::Insert(Insert::new(
        "LINES",
        Vector3::new(100.0, 0.0, 0.0),
    )));
    app.tabs[i].scene.fit_all();
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_line(&mut app, "120,15");
    type_line(&mut app, "");
    assert_eq!(
        committed_path_flags(&app),
        vec![5],
        "external and derived, no polyline"
    );
    assert_eq!(dxf_hatch_path_flags(&app), vec![5]);
}

#[test]
fn a_model_space_polyline_loop_is_written_with_the_polyline_bit() {
    let mut app = fresh_app();
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .add_entity(EntityType::LwPolyline(closed_square(0.0, 0.0, 40.0, 30.0)));
    app.tabs[i].scene.fit_all();
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_line(&mut app, "20,15");
    type_line(&mut app, "");
    assert_eq!(committed_path_flags(&app), vec![7]);
    assert_eq!(dxf_hatch_path_flags(&app), vec![7]);
}
