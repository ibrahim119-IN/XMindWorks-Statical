//! F3 Agent E: typed DYN values, the pointer candidate and the preview refresh,
//! driven through the update messages a keyboard and mouse send.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{reply_ok};
use crate::app::document::DynComponent;
use codec::EntityType;
use glam::{dvec3, DVec3};
use iced::mouse;

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800., 600.);
    app.dyn_input = true;
    app.sync_dyn_fields();
    app
}

fn send(app: &mut OpenCADStudio, message: Message) {
    let task = app.update(message);
    app.drive_headless_task(task).unwrap();
}

/// A command-line entry, typed and submitted.
fn submit(app: &mut OpenCADStudio, text: &str) {
    send(app, Message::CommandInput(text.into()));
    send(app, Message::CommandSubmit);
}

/// One DYN keystroke: TAB moves to the next box, BKSP edits, anything else is typed.
fn key(app: &mut OpenCADStudio, text: &str) {
    match text {
        "TAB" => send(app, Message::DynTabNext),
        "BKSP" => send(app, Message::CommandBackspace),
        typed => send(app, Message::CommandAppendChar(typed.into())),
    }
}

/// Screen point where `world` shows in the canvas (the same projection the
/// pointer tests use), so a test drives real pointer messages.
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

fn move_to(app: &mut OpenCADStudio, world: DVec3) {
    let at = screen_of(app, world);
    send(app, Message::ViewportMove(at));
}

fn click(app: &mut OpenCADStudio) {
    send(app, Message::ViewportLeftPress);
    send(app, Message::ViewportLeftRelease);
}

fn active_name(app: &OpenCADStudio) -> String {
    app.tabs[0]
        .active_cmd
        .as_ref()
        .map(|c| c.name().to_string())
        .unwrap_or_default()
}

fn dyn_components(app: &OpenCADStudio) -> Vec<DynComponent> {
    app.tabs[0]
        .dyn_fields
        .iter()
        .map(|field| field.component)
        .collect()
}

fn shape(entity: &EntityType) -> String {
    match entity {
        EntityType::Line(l) => format!(
            "line {:.6},{:.6} {:.6},{:.6}",
            l.start.x, l.start.y, l.end.x, l.end.y
        ),
        EntityType::Circle(c) => {
            format!(
                "circle {:.6},{:.6} r{:.6}",
                c.center.x, c.center.y, c.radius
            )
        }
        EntityType::Arc(a) => format!(
            "arc {:.6},{:.6} r{:.6} {:.6}..{:.6}",
            a.center.x, a.center.y, a.radius, a.start_angle, a.end_angle
        ),
        EntityType::LwPolyline(p) => format!(
            "pline {:?}",
            p.vertices
                .iter()
                .map(|v| format!("{:.6},{:.6}", v.location.x, v.location.y))
                .collect::<Vec<_>>()
        ),
        other => format!("{other:?}"),
    }
}

fn drawn(app: &OpenCADStudio) -> Vec<String> {
    app.tabs[0].scene.document.entities().map(shape).collect()
}

fn polyline_vertices(app: &OpenCADStudio) -> Vec<DVec3> {
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter_map(|e| match e {
            EntityType::LwPolyline(p) => Some(
                p.vertices
                    .iter()
                    .map(|v| dvec3(v.location.x, v.location.y, 0.0))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .next()
        .expect("committed polyline")
}

/// Screen round-trips through the camera are exact to about 1e-7 world units.
const TOL: f64 = 1e-6;

/// The candidate point the active command resolves for its next point.
fn candidate(app: &OpenCADStudio) -> DVec3 {
    app.tabs[0].point_preview.expect("candidate point").world
}

/// End point of the first rubber-band wire the active command previews.
fn preview_end(app: &OpenCADStudio) -> DVec3 {
    let wire = app.tabs[0]
        .scene
        .preview_wires
        .first()
        .expect("preview wire");
    let p = wire.points.last().expect("preview point");
    dvec3(p[0] as f64, p[1] as f64, p[2] as f64)
}

// ── Item 1: a typed DYN value plus a click is the Enter commit ───────────────

#[test]
fn f3e_pline_typed_length_then_click_adds_one_vertex() {
    let mut app = app();
    submit(&mut app, "PLINE");
    submit(&mut app, "0,30");
    // DYN distance 10, TAB, angle 0, Enter: the second vertex is (10,30).
    key(&mut app, "1");
    key(&mut app, "0");
    key(&mut app, "TAB");
    key(&mut app, "0");
    send(&mut app, Message::CommandSubmit);
    assert!(app
        .last_point
        .unwrap()
        .abs_diff_eq(dvec3(10., 30., 0.), TOL));
    // L switches to a typed length; DYN 5 and a click at (40,45) is one segment
    // along the continuation tangent, the same as DYN 5 and Enter.
    submit(&mut app, "L");
    assert_eq!(dyn_components(&app), vec![DynComponent::Distance]);
    key(&mut app, "5");
    move_to(&mut app, dvec3(40., 45., 0.));
    click(&mut app);
    send(&mut app, Message::CommandSubmit);
    let vertices = polyline_vertices(&app);
    assert_eq!(
        vertices.len(),
        3,
        "a click with a typed length added more than one vertex: {vertices:?}"
    );
    assert!(
        vertices[2].abs_diff_eq(dvec3(15., 30., 0.), TOL),
        "{vertices:?}"
    );
}

/// One drawing from the same keys, committed either by Enter or by a click at
/// the same pointer. Both must draw exactly the same entities.
fn draw(app: &mut OpenCADStudio, keys: &[&str], finish: &str, pointer: DVec3) -> Vec<String> {
    for step in keys {
        match *step {
            text if text.starts_with('#') => submit(app, &text[1..]),
            text => key(app, text),
        }
    }
    move_to(app, pointer);
    match finish {
        "click" => click(app),
        _ => send(app, Message::CommandSubmit),
    }
    drawn(app)
}

#[test]
fn f3e_typed_dyn_then_click_draws_what_enter_draws() {
    let pointer = dvec3(40., 45., 0.);
    let cases: [(&str, &[&str]); 3] = [
        ("LINE", &["#LINE", "#0,0", "1", "2", "TAB", "3", "0"]),
        ("CIRCLE", &["#CIRCLE", "#0,0", "3"]),
        ("RECTANG", &["#RECTANG", "#0,0", "8", "TAB", "4"]),
    ];
    for (name, keys) in cases {
        let mut by_enter = app();
        let enter = draw(&mut by_enter, keys, "enter", pointer);
        let mut by_click = app();
        let clicked = draw(&mut by_click, keys, "click", pointer);
        assert!(!enter.is_empty(), "{name}: Enter drew nothing");
        assert_eq!(
            clicked, enter,
            "{name}: a click with typed DYN values differs from Enter"
        );
    }
}

// ── Item 2: a typed angle is explicit, on Enter and on a click ───────────────

#[test]
fn f3e_arc_typed_angle_is_explicit_on_enter_and_click() {
    // The reference is the command line: 45 is counter-clockwise. The cursor sits
    // on the clockwise side of the reference, which must not flip the typed 45.
    let mut reference = app();
    for text in ["ARC", "C", "0,0", "10,0", "A", "45"] {
        submit(&mut reference, text);
    }
    let expected = drawn(&reference);
    assert_eq!(expected.len(), 1, "command line drew {expected:?}");

    let steps = ["#ARC", "#C", "#0,0", "#10,0", "#A", "4", "5"];
    let mut by_enter = app();
    let enter = draw(&mut by_enter, &steps, "enter", dvec3(0., -10., 0.));
    assert_eq!(
        enter, expected,
        "DYN 45 on the clockwise side differs from the command line"
    );

    let mut by_click = app();
    let clicked = draw(&mut by_click, &steps, "click", dvec3(0., -10., 0.));
    assert_eq!(
        clicked, expected,
        "DYN 45 clicked on the clockwise side differs from the command line"
    );
}

#[test]
fn f3e_arc_typed_negative_angle_is_clockwise_on_enter_and_click() {
    let mut reference = app();
    for text in ["ARC", "C", "0,0", "10,0", "A", "-45"] {
        submit(&mut reference, text);
    }
    let expected = drawn(&reference);
    let steps = ["#ARC", "#C", "#0,0", "#10,0", "#A", "-", "4", "5"];
    let mut by_enter = app();
    assert_eq!(
        draw(&mut by_enter, &steps, "enter", dvec3(0., 10., 0.)),
        expected
    );
    let mut by_click = app();
    assert_eq!(
        draw(&mut by_click, &steps, "click", dvec3(0., 10., 0.)),
        expected
    );
}

// ── Item 3: the pointer stays the pointer; clearing a field returns to it ────

#[test]
fn f3e_typed_dyn_does_not_overwrite_the_pointer_and_clearing_returns_to_it() {
    let mut app = app();
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    move_to(&mut app, dvec3(5., 5., 0.));
    assert!(candidate(&app).abs_diff_eq(dvec3(5., 5., 0.), TOL));
    key(&mut app, "1");
    key(&mut app, "2");
    assert!(
        app.tabs[0]
            .last_cursor_world
            .abs_diff_eq(dvec3(5., 5., 0.), TOL),
        "typing overwrote the raw pointer: {:?}",
        app.tabs[0].last_cursor_world
    );
    assert!(
        !candidate(&app).abs_diff_eq(dvec3(5., 5., 0.), 1e-6),
        "12 did not move the candidate"
    );
    key(&mut app, "BKSP");
    key(&mut app, "BKSP");
    assert!(
        candidate(&app).abs_diff_eq(dvec3(5., 5., 0.), TOL),
        "clearing the field left the candidate at {:?}, not the live pointer",
        candidate(&app)
    );
}

// ── Item 4: the refresh keeps the tangent snap the pointer path uses ─────────

#[test]
fn f3e_refresh_keeps_the_tangent_snap_the_pointer_path_uses() {
    use crate::snap::SnapType;
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"CIRCLE 10,0 2"}"#));
    app.snapper.enabled = [SnapType::Tangent].into_iter().collect();
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    // The upper tangent point from (0,0) to the circle is (9.6, 1.9596).
    let near_tangent = dvec3(9.65, 1.96, 0.);
    move_to(&mut app, near_tangent);
    assert_eq!(
        app.tabs[0].snap_result.map(|s| s.snap_type),
        Some(SnapType::Tangent),
        "the pointer did not take the tangent snap"
    );
    let pointer_path = {
        key(&mut app, "5");
        move_to(&mut app, near_tangent);
        preview_end(&app)
    };
    // A DYN keystroke alone must preview the same end as the pointer path does.
    key(&mut app, "BKSP");
    key(&mut app, "5");
    assert!(
        preview_end(&app).abs_diff_eq(pointer_path, 1e-3),
        "the refresh previewed {:?}, the pointer path {:?}",
        preview_end(&app),
        pointer_path
    );
}

// ── Item 5: zoom, pan and drafting sysvars refresh the candidate ─────────────

#[test]
fn f3e_wheel_zoom_resolves_the_candidate_on_the_new_view() {
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 20,20 40,20"}"#));
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    let endpoint = dvec3(20., 20., 0.);
    // Two aperture radii from the endpoint on screen, so no snap at this zoom.
    let radius = app.snapper.osnap_radius_px as f64;
    let px_per_unit = screen_of(&app, endpoint + dvec3(1., 0., 0.)).x - screen_of(&app, endpoint).x;
    let pointer = endpoint - dvec3(2. * radius / px_per_unit as f64, 0., 0.);
    move_to(&mut app, pointer);
    assert!(
        app.tabs[0].snap_result.is_none(),
        "setup snapped before the zoom"
    );
    // Zoom out about the pointer: the endpoint comes inside the aperture.
    send(
        &mut app,
        Message::ViewportScroll(mouse::ScrollDelta::Lines { x: 0.0, y: -10.0 }),
    );
    let after_zoom = candidate(&app);
    move_to(&mut app, pointer);
    assert!(
        candidate(&app).abs_diff_eq(after_zoom, TOL),
        "zoom left the candidate {after_zoom:?}; the pointer path on the new view gives {:?}",
        candidate(&app)
    );
    assert!(
        after_zoom.abs_diff_eq(endpoint, 1e-6),
        "zoom did not snap to the endpoint: {after_zoom:?}"
    );
}

#[test]
fn f3e_setvar_angbase_refreshes_the_typed_direction_without_motion() {
    let mut app = app();
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    move_to(&mut app, dvec3(3., 1., 0.));
    key(&mut app, "1");
    key(&mut app, "0");
    key(&mut app, "TAB");
    key(&mut app, "3");
    key(&mut app, "0");
    let expected_before = dvec3(
        10. * 30f64.to_radians().cos(),
        10. * 30f64.to_radians().sin(),
        0.,
    );
    assert!(
        candidate(&app).abs_diff_eq(expected_before, TOL),
        "{:?}",
        candidate(&app)
    );
    send(&mut app, Message::Command("'SETVAR ANGBASE 90".into()));
    assert!(
        app.tabs[0].active_cmd.is_some(),
        "SETVAR ended the active LINE"
    );
    let expected_after = dvec3(
        10. * 120f64.to_radians().cos(),
        10. * 120f64.to_radians().sin(),
        0.,
    );
    assert!(
        candidate(&app).abs_diff_eq(expected_after, TOL),
        "ANGBASE 90 left the typed 30 at {:?}, not the 120 direction {expected_after:?}",
        candidate(&app)
    );
}

#[test]
fn f3e_setvar_orthomode_refreshes_the_pointer_candidate() {
    let mut app = app();
    app.dyn_input = false;
    app.sync_dyn_fields();
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    move_to(&mut app, dvec3(10., 5., 0.));
    assert!(candidate(&app).abs_diff_eq(dvec3(10., 5., 0.), TOL));
    send(&mut app, Message::Command("'SETVAR ORTHOMODE 1".into()));
    assert_eq!(
        active_name(&app),
        "LINE",
        "the drafting setting ended the LINE"
    );
    assert!(
        candidate(&app).abs_diff_eq(dvec3(10., 0., 0.), 1e-6),
        "ORTHOMODE 1 left the candidate at {:?}, not on the X axis",
        candidate(&app)
    );
}

#[test]
fn f3e_middle_drag_pan_keeps_the_candidate_on_the_pointer() {
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 20,20 40,20"}"#));
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    let start = screen_of(&app, dvec3(30., 25., 0.));
    send(&mut app, Message::ViewportMove(start));
    send(&mut app, Message::ViewportMiddlePress);
    send(
        &mut app,
        Message::ViewportMove(iced::Point::new(start.x + 40., start.y + 10.)),
    );
    let during_drag = candidate(&app);
    send(&mut app, Message::ViewportMiddleRelease);
    assert!(
        candidate(&app).abs_diff_eq(during_drag, 1e-6),
        "the candidate during the pan {during_drag:?} is not the one the pointer gives after it: {:?}",
        candidate(&app)
    );
}

#[test]
fn f3e_toggle_ortho_refreshes_the_pointer_candidate() {
    let mut app = app();
    app.dyn_input = false;
    app.sync_dyn_fields();
    submit(&mut app, "LINE");
    submit(&mut app, "0,0");
    move_to(&mut app, dvec3(10., 5., 0.));
    send(&mut app, Message::ToggleOrtho);
    assert!(app.ortho_mode);
    assert_eq!(active_name(&app), "LINE", "ORTHO ended the LINE");
    assert!(
        candidate(&app).abs_diff_eq(dvec3(10., 0., 0.), TOL),
        "ORTHO left the candidate at {:?}, not on the X axis",
        candidate(&app)
    );
}

/// A step that commits a typed DYN value as text and previews that same text.
struct TextStep {
    committed: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
}

impl crate::command::CadCommand for TextStep {
    fn name(&self) -> &'static str {
        "F3TEXT"
    }
    fn prompt(&self) -> String {
        "F3TEXT value:".into()
    }
    fn on_point(&mut self, _pt: DVec3) -> crate::command::CmdResult {
        crate::command::CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> crate::command::CmdResult {
        crate::command::CmdResult::Cancel
    }
    fn dyn_commit_as_text(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<crate::command::CmdResult> {
        self.committed.lock().unwrap().push(text.to_string());
        Some(crate::command::CmdResult::NeedPoint)
    }
    fn on_text_preview(&mut self, text: &str) -> Option<Vec<crate::scene::WireModel>> {
        Some(vec![crate::scene::WireModel::solid_f64(
            format!("f3_text:{text}"),
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            crate::scene::WireModel::PREVIEW,
            false,
        )])
    }
}

#[test]
fn f3e_a_typed_text_step_previews_the_value_it_commits() {
    let mut app = app();
    let committed = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    app.tabs[0].active_cmd = Some(Box::new(TextStep {
        committed: committed.clone(),
    }));
    app.sync_dyn_fields();
    let preview_name = |app: &OpenCADStudio| {
        app.tabs[0]
            .scene
            .preview_wires
            .first()
            .map(|w| w.name.clone())
            .unwrap_or_default()
    };
    key(&mut app, "7");
    assert_eq!(
        preview_name(&app),
        "f3_text:7",
        "the typed value did not preview"
    );
    // The pointer path keeps the typed value's preview, not the point's.
    move_to(&mut app, dvec3(3., 4., 0.));
    assert_eq!(
        preview_name(&app),
        "f3_text:7",
        "a pointer move dropped the typed preview"
    );
    send(&mut app, Message::CommandSubmit);
    assert_eq!(
        *committed.lock().unwrap(),
        vec!["7".to_string()],
        "the commit text differs from the preview"
    );
}

// ── F3 Agent G: typed values preview and commit the same construction ───────

/// Points of the first rubber-band wire, as f64 (preview geometry is f32).
fn preview_points(app: &OpenCADStudio) -> Vec<DVec3> {
    app.tabs[0]
        .scene
        .preview_wires
        .first()
        .map(|wire| {
            wire.points
                .iter()
                .map(|p| dvec3(p[0] as f64, p[1] as f64, p[2] as f64))
                .collect()
        })
        .unwrap_or_default()
}

/// The single committed arc: centre, radius and CCW start/end angles.
fn committed_arc(app: &OpenCADStudio) -> (DVec3, f64, f64, f64) {
    app.tabs[0]
        .scene
        .document
        .entities()
        .find_map(|e| match e {
            EntityType::Arc(a) => Some((
                dvec3(a.center.x, a.center.y, a.center.z),
                a.radius,
                a.start_angle,
                a.end_angle,
            )),
            _ => None,
        })
        .expect("committed arc")
}

fn on_circle(center: DVec3, radius: f64, angle: f64) -> DVec3 {
    center + dvec3(radius * angle.cos(), radius * angle.sin(), 0.0)
}

/// Preview and commit agree on an arc: the preview's ends are the committed
/// arc's ends and every preview point lies on the committed circle.
fn assert_preview_is_arc(previewed: &[DVec3], center: DVec3, radius: f64, sa: f64, ea: f64) {
    assert!(previewed.len() >= 2, "nothing previewed");
    let start = on_circle(center, radius, sa);
    let end = on_circle(center, radius, ea);
    assert!(
        previewed[0].abs_diff_eq(start, 1e-4),
        "preview starts at {:?}, the arc at {start:?}",
        previewed[0]
    );
    assert!(
        previewed[previewed.len() - 1].abs_diff_eq(end, 1e-4),
        "preview ends at {:?}, the arc at {end:?}",
        previewed[previewed.len() - 1]
    );
    for p in previewed {
        assert!(
            ((*p - center).length() - radius).abs() < 1e-4,
            "preview point {p:?} is off the committed circle"
        );
    }
}

#[test]
fn f3g_arc_typed_angle_preview_is_the_arc_enter_commits() {
    // A typed +90 sweeps counter-clockwise, -90 clockwise, from the start (10,0).
    for (typed, mid_deg) in [("90", 45.0_f64), ("-90", -45.0)] {
        let mut app = app();
        for text in ["ARC", "C", "0,0", "10,0", "A"] {
            submit(&mut app, text);
        }
        for ch in typed.chars() {
            key(&mut app, &ch.to_string());
        }
        let previewed = preview_points(&app);
        send(&mut app, Message::CommandSubmit);
        let (center, radius, sa, ea) = committed_arc(&app);
        let mid = on_circle(center, radius, (sa + ea) * 0.5);
        let expected_mid = on_circle(DVec3::ZERO, 10.0, mid_deg.to_radians());
        assert!(
            mid.abs_diff_eq(expected_mid, 1e-9),
            "{typed}: the committed arc's midpoint is {mid:?}, not {expected_mid:?}"
        );
        assert_preview_is_arc(&previewed, center, radius, sa, ea);
    }
}

#[test]
fn f3g_pline_typed_length_preview_is_the_segment_enter_commits() {
    let mut app = app();
    submit(&mut app, "PLINE");
    submit(&mut app, "0,0");
    submit(&mut app, "10,0");
    submit(&mut app, "L");
    // An off-tangent pointer: the typed length still runs along the tangent.
    move_to(&mut app, dvec3(15., 20., 0.));
    key(&mut app, "1");
    key(&mut app, "2");
    let previewed = preview_points(&app);
    send(&mut app, Message::CommandSubmit);
    let vertices = polyline_vertices(&app);
    assert_eq!(vertices.len(), 3, "{vertices:?}");
    assert!(
        vertices[2].abs_diff_eq(dvec3(22., 0., 0.), TOL),
        "{vertices:?}"
    );
    assert!(
        previewed
            .last()
            .is_some_and(|p| p.abs_diff_eq(vertices[2], 1e-4)),
        "the preview ends at {:?}, the commit at {:?}",
        previewed.last(),
        vertices[2]
    );
}

#[test]
fn f3g_pline_typed_arc_angle_preview_is_the_segment_enter_commits() {
    let mut app = app();
    for text in ["PLINE", "0,0", "10,0", "A", "CE", "10,10", "A"] {
        submit(&mut app, text);
    }
    key(&mut app, "9");
    key(&mut app, "0");
    let previewed = preview_points(&app);
    send(&mut app, Message::CommandSubmit);
    let vertices = polyline_vertices(&app);
    assert_eq!(vertices.len(), 3, "{vertices:?}");
    // 90 degrees counter-clockwise about (10,10) from the last vertex (10,0).
    assert!(
        vertices[2].abs_diff_eq(dvec3(20., 10., 0.), TOL),
        "{vertices:?}"
    );
    assert_preview_is_arc(
        &previewed,
        dvec3(10., 10., 0.),
        10.0,
        -std::f64::consts::FRAC_PI_2,
        0.0,
    );
}

/// A RECTANG rotated 30 degrees about its first corner (0,0), with the pointer
/// at `pointer` and the Opposite-corner step showing its W/H boxes.
fn rotated_rectangle_app(pointer: DVec3) -> OpenCADStudio {
    let mut app = app();
    submit(&mut app, "RECTANG");
    submit(&mut app, "0,0");
    submit(&mut app, "R");
    submit(&mut app, "30");
    move_to(&mut app, pointer);
    app
}

fn rotated_axes_30() -> (DVec3, DVec3) {
    let (s, c) = 30f64.to_radians().sin_cos();
    (dvec3(c, s, 0.0), dvec3(-s, c, 0.0))
}

#[test]
fn f3g_rotated_rectangle_typed_width_and_height_follow_its_axes() {
    let (u, v) = rotated_axes_30();
    // Typed 8 along the rectangle's width axis and 4 along its height axis.
    let mut app = rotated_rectangle_app(u * 5.0 + v * 3.0);
    key(&mut app, "8");
    key(&mut app, "TAB");
    key(&mut app, "4");
    let corner = u * 8.0 + v * 4.0;
    assert!(
        candidate(&app).abs_diff_eq(corner, 1e-12),
        "the preview corner is {:?}, not {corner:?}",
        candidate(&app)
    );
    // The rubber band draws the same corners the commit places.
    let drawn = preview_points(&app);
    for want in [u * 8.0, corner, v * 4.0] {
        assert!(
            drawn.iter().any(|p| p.abs_diff_eq(want, 1e-4)),
            "the rubber band lacks the corner {want:?}: {drawn:?}"
        );
    }
    send(&mut app, Message::CommandSubmit);
    let vertices = polyline_vertices(&app);
    let expected = [DVec3::ZERO, u * 8.0, corner, v * 4.0];
    assert_eq!(vertices.len(), 4, "{vertices:?}");
    for (got, want) in vertices.iter().zip(expected) {
        assert!(got.abs_diff_eq(want, 1e-12), "{vertices:?} != {expected:?}");
    }
}

#[test]
fn f3g_unsigned_rotated_rectangle_values_take_the_pointer_side() {
    // The pointer is behind the first corner along the width axis and above it
    // along the height axis, so unsigned 8 and 4 take those signs.
    let (u, v) = rotated_axes_30();
    let mut app = rotated_rectangle_app(u * -5.0 + v * 3.0);
    key(&mut app, "8");
    key(&mut app, "TAB");
    key(&mut app, "4");
    assert!(
        candidate(&app).abs_diff_eq(u * -8.0 + v * 4.0, 1e-12),
        "unsigned typed values ignored the pointer side: {:?}",
        candidate(&app)
    );
}

#[test]
fn f3g_circle_typed_radius_and_diameter_commit_exactly() {
    // The pointer direction changes the rounding of centre + radius * direction,
    // so each pointer must still commit the typed radius itself.
    for pointer in [
        dvec3(40., 45., 0.),
        dvec3(70., 25., 0.),
        dvec3(61., 43., 0.),
    ] {
        let mut app = app();
        submit(&mut app, "CIRCLE");
        submit(&mut app, "60,40");
        move_to(&mut app, pointer);
        key(&mut app, "3");
        let preview = app.tabs[0].scene.preview_wires.first().and_then(|wire| {
            wire.tangent_geoms.iter().find_map(|g| match g {
                crate::scene::model::wire_model::TangentGeom::PlanarCircle { radius, .. } => {
                    Some(*radius)
                }
                _ => None,
            })
        });
        assert_eq!(preview, Some(3.0), "pointer {pointer:?}: preview radius");
        send(&mut app, Message::CommandSubmit);
        let radius = app.tabs[0]
            .scene
            .document
            .entities()
            .find_map(|e| match e {
                EntityType::Circle(c) => Some(c.radius),
                _ => None,
            })
            .expect("committed circle");
        assert_eq!(radius, 3.0, "pointer {pointer:?}: committed radius");
    }

    let mut app = app();
    submit(&mut app, "CIRCLE");
    submit(&mut app, "60,40");
    submit(&mut app, "D");
    move_to(&mut app, dvec3(40., 45., 0.));
    key(&mut app, "6");
    send(&mut app, Message::CommandSubmit);
    let radius = app.tabs[0]
        .scene
        .document
        .entities()
        .find_map(|e| match e {
            EntityType::Circle(c) => Some(c.radius),
            _ => None,
        })
        .expect("committed circle");
    assert_eq!(radius, 3.0, "typed diameter 6 committed radius {radius:?}");
}

#[test]
fn f3g_line_typed_length_commits_along_the_typed_angle() {
    let mut app = app();
    submit(&mut app, "LINE");
    submit(&mut app, "60,40");
    key(&mut app, "1");
    key(&mut app, "2");
    key(&mut app, "TAB");
    key(&mut app, "3");
    key(&mut app, "0");
    send(&mut app, Message::CommandSubmit);
    let line = app.tabs[0]
        .scene
        .document
        .entities()
        .find_map(|e| match e {
            EntityType::Line(l) => Some((
                dvec3(l.start.x, l.start.y, l.start.z),
                dvec3(l.end.x, l.end.y, l.end.z),
            )),
            _ => None,
        })
        .expect("committed line");
    let (start, end) = line;
    assert!(start.abs_diff_eq(dvec3(60., 40., 0.), 1e-12), "{start:?}");
    assert!(((end - start).length() - 12.0).abs() < 1e-12, "{end:?}");
    let (s, c) = 30f64.to_radians().sin_cos();
    assert!(
        end.abs_diff_eq(start + dvec3(12. * c, 12. * s, 0.), 1e-12),
        "{end:?}"
    );
}

#[test]
fn f3g_arc_typed_radius_commits_exactly() {
    let mut app = app();
    for text in ["ARC", "0,0", "E", "4,0", "R"] {
        submit(&mut app, text);
    }
    key(&mut app, "5");
    let previewed = preview_points(&app);
    send(&mut app, Message::CommandSubmit);
    let (center, radius, sa, ea) = committed_arc(&app);
    assert_eq!(radius, 5.0, "typed radius 5 committed as {radius:?}");
    assert_preview_is_arc(&previewed, center, radius, sa, ea);
}

#[test]
fn f3g_arc_typed_chord_length_preview_is_the_arc_enter_commits() {
    let mut app = app();
    for text in ["ARC", "C", "0,0", "5,0", "L"] {
        submit(&mut app, text);
    }
    key(&mut app, "6");
    let previewed = preview_points(&app);
    send(&mut app, Message::CommandSubmit);
    let (center, radius, sa, ea) = committed_arc(&app);
    assert!((radius - 5.0).abs() < 1e-12, "{radius:?}");
    let chord = on_circle(center, radius, sa).distance(on_circle(center, radius, ea));
    assert!(
        (chord - 6.0).abs() < 1e-9,
        "the committed chord is {chord:?}"
    );
    assert_preview_is_arc(&previewed, center, radius, sa, ea);
}
