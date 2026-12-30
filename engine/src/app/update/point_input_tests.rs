//! Checked-point regressions through the real application input owners.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{refused, reply_ok, succeeds};
use crate::app::document::{DynComponent, DynFieldEntry};
use codec::{types::Vector3, EntityType};
use glam::{dvec3, DVec3};
use serde_json::{json, Value};

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app
}

fn submit(app: &mut OpenCADStudio, text: &str) {
    let task = app.update(Message::CommandInput(text.into()));
    app.drive_headless_task(task).unwrap();
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
}

fn start_line(app: &mut OpenCADStudio) {
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    let task = app.feed_active_cmd("0,0,7");
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[0].active_cmd.is_some());
    app.dyn_input = true;
    app.sync_dyn_fields();
    app.tabs[0].last_cursor_world = dvec3(3., 4., 7.);
}

fn last_line(app: &OpenCADStudio) -> (DVec3, DVec3) {
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter_map(|e| match e {
            EntityType::Line(l) => Some((
                dvec3(l.start.x, l.start.y, l.start.z),
                dvec3(l.end.x, l.end.y, l.end.z),
            )),
            _ => None,
        })
        .last()
        .expect("committed LINE")
}

#[test]
fn oc04_invalid_dyn_enter_preserves_draft_and_model() {
    for invalid in ["-", "1/0", "10000000000000000"] {
        let mut app = app();
        start_line(&mut app);
        app.tabs[0].dyn_fields[0].buffer = Some(invalid.into());
        let revision = app.tabs[0].edit_revision;
        let history = app.tabs[0].history.undo_stack.len();
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
        assert_eq!(
            app.tabs[0].scene.document.entities().count(),
            0,
            "invalid DYN {invalid} accepted cursor/default"
        );
        assert_eq!(app.tabs[0].edit_revision, revision);
        assert_eq!(app.tabs[0].history.undo_stack.len(), history);
        assert_eq!(app.tabs[0].dyn_fields[0].buffer.as_deref(), Some(invalid));
        assert!(app.tabs[0].active_cmd.is_some());
    }
}

#[test]
fn oc04_invalid_dyn_canvas_pick_preserves_draft_and_model() {
    let mut app = app();
    start_line(&mut app);
    app.tabs[0].dyn_fields[0].buffer = Some("-".into());
    app.cursor_pos = iced::Point::new(220., 180.);
    app.tabs[0].scene.selection.borrow_mut().input.last_move_pos = Some(app.cursor_pos);
    app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800., 600.);
    let revision = app.tabs[0].edit_revision;
    let task = app.update(Message::ViewportLeftPress);
    app.drive_headless_task(task).unwrap();
    assert_eq!(
        app.tabs[0].scene.document.entities().count(),
        0,
        "invalid DYN click accepted cursor"
    );
    assert_eq!(app.tabs[0].edit_revision, revision);
    assert_eq!(app.tabs[0].dyn_fields[0].buffer.as_deref(), Some("-"));
    app.tabs[0].dyn_fields[0].buffer = Some("12".into());
    let task = app.update(Message::ViewportLeftPress);
    app.drive_headless_task(task).unwrap();
    assert_eq!(
        app.tabs[0].scene.document.entities().count(),
        1,
        "positive canvas control did not accept"
    );
    let (start, end) = last_line(&app);
    assert!(
        start.abs_diff_eq(dvec3(0., 0., 7.), 1e-9),
        "base moved: {start:?}"
    );
    assert!(
        ((end - start).length() - 12.).abs() < 1e-9,
        "canvas DYN 12 committed {end:?}"
    );
}

#[test]
fn oc04_rejected_command_line_point_remains_editable() {
    let mut app = app();
    start_line(&mut app);
    app.dyn_input = false;
    submit(&mut app, "@1,");
    assert_eq!(
        app.command_line.input, "@1,",
        "rejected coordinates lost their draft"
    );
    assert_eq!(app.tabs[0].scene.document.entities().count(), 0);
    submit(&mut app, "@1,2,3");
    assert!(last_line(&app).1.abs_diff_eq(dvec3(1., 2., 10.), 1e-10));
}

/// Without a command point of its own, a typed relative point is relative to
/// LASTPOINT (IN1-018): with LASTPOINT at (10,20), `@2,3,4` lands on (12,23,4)
/// rather than being taken as an absolute point or refused.
#[test]
fn oc04_relative_typed_point_without_a_command_base_is_relative_to_lastpoint() {
    let mut app = app();
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    app.last_point = None;
    app.tabs[0].lastpoint = dvec3(10., 20., 0.);
    app.dyn_input = false;
    submit(&mut app, "@2,3,4");
    assert_eq!(
        app.last_point,
        Some(dvec3(12., 23., 4.)),
        "relative coordinates were not taken from LASTPOINT"
    );
    assert_eq!(app.tabs[0].scene.document.entities().count(), 0);
}

fn last_circle(app: &OpenCADStudio) -> (DVec3, f64) {
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter_map(|e| match e {
            EntityType::Circle(c) => Some((dvec3(c.center.x, c.center.y, c.center.z), c.radius)),
            _ => None,
        })
        .last()
        .expect("committed CIRCLE")
}

/// IN1-018: LASTPOINT is the last point a command accepted in this drawing. It
/// outlives the command, so the first prompt of the next command takes a bare `@`
/// relative to it: after LINE 10,20 - 30,20 and Esc, CIRCLE with centre `@` and
/// radius 5 is centred at (30,20).
#[test]
fn in1_018_lastpoint_outlives_the_command_and_anchors_a_bare_at() {
    let mut app = app();
    app.dyn_input = false;
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    submit(&mut app, "10,20");
    submit(&mut app, "30,20");
    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[0].active_cmd.is_none(), "LINE is still running");
    assert_eq!(app.tabs[0].lastpoint, dvec3(30., 20., 0.));

    let task = app.dispatch_command("CIRCLE");
    app.drive_headless_task(task).unwrap();
    submit(&mut app, "@");
    submit(&mut app, "5");
    let (centre, radius) = last_circle(&app);
    assert!(
        centre.abs_diff_eq(dvec3(30., 20., 0.), 1e-10),
        "centre {centre:?}"
    );
    assert!((radius - 5.0).abs() < 1e-10, "radius {radius}");
}

/// SETVAR LASTPOINT reads and writes the point as UCS coordinates; a relative or
/// polar form is refused and leaves the stored point alone.
#[test]
fn in1_018_setvar_lastpoint_round_trips_and_refuses_relative_forms() {
    let mut app = app();
    succeeds(&mut app, |a| a.run_command_line("SETVAR LASTPOINT 5,6,7"));
    assert_eq!(app.tabs[0].lastpoint, dvec3(5., 6., 7.));
    refused(&mut app, "SETVAR: LASTPOINT needs an absolute point, as x,y or x,y,z.", |a| {
        a.run_command_line("SETVAR LASTPOINT @1,1")
    });
    assert_eq!(app.tabs[0].lastpoint, dvec3(5., 6., 7.));
    assert!(
        app.command_line.history_plain_text().contains("needs an absolute point"),
        "the refusal was not reported"
    );
}

#[test]
fn oc04_control_points_chain_relative_in_rotated_ucs_and_keep_z() {
    let mut app = app();
    let mut ucs = codec::tables::Ucs::new("OC04");
    ucs.origin = Vector3::new(100., 200., 7.);
    ucs.x_axis = Vector3::new(0., 1., 0.);
    ucs.y_axis = Vector3::new(-1., 0., 0.);
    app.tabs[0].active_ucs = Some(ucs);
    let (reply, task) = app.control_request(json!({"op":"start","document_id":app.tabs[0].id,"request_id":"oc04-control-start","cmd":"LINE"}));
    assert_eq!(reply["ok"], true, "{reply}");
    app.drive_headless_task(task).unwrap();
    for mut req in [
        json!({"op":"input","request_id":"oc04-wcs","kind":"point","space":"wcs","point":[100.,200.,9.]}),
        json!({"op":"input","request_id":"oc04-relative","kind":"point","space":"relative","point":[2.,3.,4.]}),
    ] {
        req["document_id"] = json!(app.tabs[0].id);
        let (reply, task) = app.control_request(req);
        app.drive_headless_task(task).unwrap();
        assert_ne!(reply["ok"], false, "{reply}");
    }
    let (start, end) = last_line(&app);
    assert!(
        start.abs_diff_eq(dvec3(100., 200., 9.), 1e-10),
        "WCS transformed twice"
    );
    assert!(
        end.abs_diff_eq(dvec3(97., 202., 13.), 1e-10),
        "relative/control Z mismatch: {end:?}"
    );
    assert_eq!(app.last_point, Some(end));
}

#[test]
fn oc04_control_rejects_out_of_range_before_history() {
    let mut app = app();
    let (reply,task)=app.control_request(json!({"op":"start","document_id":app.tabs[0].id,"request_id":"oc04-range-start","cmd":"LINE"}));
    assert_eq!(reply["ok"], true, "{reply}");
    app.drive_headless_task(task).unwrap();
    let revision = app.tabs[0].edit_revision;
    let (reply,task)=app.control_request(json!({"op":"input","document_id":app.tabs[0].id,"request_id":"oc04-range","kind":"point","point":[1e100,0.,0.]}));
    app.drive_headless_task(task).unwrap();
    assert_eq!(
        reply["ok"], false,
        "out-of-range control point accepted: {reply}"
    );
    assert!(app.last_point.is_none());
    assert_eq!(app.tabs[0].edit_revision, revision);
}

#[test]
fn oc04_space_bearing_coordinate_keeps_one_numeric_input() {
    let mut app = app();
    start_line(&mut app);
    app.dyn_input = false;
    submit(&mut app, "#5'-6 1/2\",0,7");
    assert!(last_line(&app).1.abs_diff_eq(dvec3(66.5, 0., 7.), 1e-10));
}

#[test]
fn oc04_dyn_direction_uses_document_angle_conventions() {
    let mut app = app();
    start_line(&mut app);
    app.tabs[0].scene.document.header.angular_unit_format = 3;
    app.tabs[0].scene.document.header.angle_base = std::f64::consts::FRAC_PI_2;
    app.tabs[0].scene.document.header.angle_direction = 1;
    app.tabs[0].dyn_fields[0].buffer = Some("12".into());
    app.tabs[0].dyn_fields[1].buffer = Some("+0".into());
    // A written zero direction is UCS +Y for ANGBASE=90 degrees.
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    assert!(
        last_line(&app).1.abs_diff_eq(dvec3(0., 12., 7.), 1e-10),
        "DYN ignored ANGBASE/ANGDIR"
    );
}

#[test]
fn oc04_circle_nonfinite_radius_cannot_mutate_or_exit() {
    let mut app = app();
    let task = app.dispatch_command("CIRCLE");
    app.drive_headless_task(task).unwrap();
    let task = app.feed_active_cmd("0,0,7");
    app.drive_headless_task(task).unwrap();
    app.dyn_input = false;
    let revision = app.tabs[0].edit_revision;
    submit(&mut app, "inf");
    assert_eq!(
        app.tabs[0].scene.document.entities().count(),
        0,
        "nonfinite radius was committed"
    );
    assert_eq!(app.tabs[0].edit_revision, revision);
    assert!(app.tabs[0].active_cmd.is_some());
    assert_eq!(app.command_line.input, "INF");
}

fn rotated_ucs() -> codec::tables::Ucs {
    let mut ucs = codec::tables::Ucs::new("OC04");
    ucs.origin = Vector3::new(100., 200., 7.);
    ucs.x_axis = Vector3::new(0., 1., 0.);
    ucs.y_axis = Vector3::new(-1., 0., 0.);
    ucs
}

#[test]
fn oc04_dyn_preview_and_acceptance_consume_same_checked_context() {
    use crate::app::helpers::PointSource;
    let mut app = app();
    app.tabs[0].active_ucs = Some(rotated_ucs());
    start_line(&mut app);
    app.tabs[0].dyn_fields[0].buffer = Some("12".into());
    app.tabs[0].dyn_fields[1].buffer = Some("+30".into());
    app.refresh_active_cmd_preview(0);
    let preview = app.tabs[0].point_preview.expect("checked preview");
    assert_eq!(preview.source, PointSource::Dynamic);
    assert!(preview
        .world
        .abs_diff_eq(dvec3(94., 200. + 6. * 3f64.sqrt(), 14.), 1e-10));
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    let accepted = app.tabs[0].last_point_input.expect("checked acceptance");
    assert_eq!(accepted.world, preview.world);
    assert_eq!(accepted.source, preview.source);
    assert_eq!(accepted.context.ucs, preview.context.ucs);
    assert_eq!(accepted.context.base, preview.context.base);
    assert_eq!(accepted.context.plane.z, preview.context.plane.z);
    assert_eq!(accepted.context.units.aunits, preview.context.units.aunits);
    assert!(last_line(&app).1.abs_diff_eq(preview.world, 1e-10));
}

#[test]
fn oc04_dyn_cartesian_absolute_relative_z_and_polar_tokens() {
    for (text, expected) in [
        ("#2,3,4", dvec3(97., 202., 11.)),
        ("@2,3,4", dvec3(97., 202., 18.)),
        ("12<30", dvec3(94., 200. + 6. * 3f64.sqrt(), 14.)),
    ] {
        let mut app = app();
        app.tabs[0].active_ucs = Some(rotated_ucs());
        start_line(&mut app);
        for c in text.chars() {
            let task = app.update(Message::CommandAppendChar(c.to_string()));
            app.drive_headless_task(task).unwrap();
        }
        let task = app.update(Message::CommandSubmit);
        app.drive_headless_task(task).unwrap();
        assert!(
            last_line(&app).1.abs_diff_eq(expected, 1e-10),
            "{text}: {:?}",
            last_line(&app).1
        );
    }
}

#[test]
fn oc04_direct_distance_angle_override_stays_in_ucs_and_resets() {
    let mut app = app();
    app.tabs[0].active_ucs = Some(rotated_ucs());
    start_line(&mut app);
    app.dyn_input = false;
    submit(&mut app, "<30");
    assert_eq!(app.tabs[0].scene.document.entities().count(), 0);
    submit(&mut app, "12");
    assert!(last_line(&app)
        .1
        .abs_diff_eq(dvec3(94., 200. + 6. * 3f64.sqrt(), 14.), 1e-10));
    assert!(app.tabs[0].point_angle_override.is_none());
}

#[test]
fn oc04_ellipse_perpendicular_field_uses_tilted_working_plane() {
    let mut app = app();
    let mut ucs = codec::tables::Ucs::new("Tilted");
    ucs.origin = Vector3::new(100., 200., 7.);
    ucs.x_axis = Vector3::new(1., 0., 0.);
    ucs.y_axis = Vector3::new(0., 0., 1.);
    app.tabs[0].active_ucs = Some(ucs);
    // The Center entry: the test places the centre, then the axis endpoint.
    let task = app.dispatch_command("ELLIPSE C");
    app.drive_headless_task(task).unwrap();
    for text in ["#0,0", "#10,0"] {
        let task = app.feed_active_cmd(text);
        app.drive_headless_task(task).unwrap();
    }
    app.dyn_input = true;
    app.sync_dyn_fields();
    app.tabs[0].last_cursor_world = dvec3(100., 200., 11.);
    app.tabs[0].dyn_fields[0].buffer = Some("3".into());
    let point = app.dyn_checked_point().unwrap().unwrap();
    assert!(point.world.abs_diff_eq(dvec3(100., 200., 10.), 1e-10));
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    let ellipse = app.tabs[0]
        .scene
        .document
        .entities()
        .find_map(|e| {
            if let EntityType::Ellipse(e) = e {
                Some(e)
            } else {
                None
            }
        })
        .unwrap();
    assert!((ellipse.minor_axis_ratio - 0.3).abs() < 1e-10);
    assert_eq!(ellipse.normal, Vector3::new(0., -1., 0.));
}

#[test]
fn oc04_dyn_explicit_relative_requires_base_and_blank_keeps_enter_default() {
    let mut app = app();
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    app.dyn_input = true;
    app.sync_dyn_fields();
    for c in "@1,2".chars() {
        let task = app.update(Message::CommandAppendChar(c.to_string()));
        app.drive_headless_task(task).unwrap();
    }
    assert_eq!(app.tabs[0].dyn_fields[0].component, DynComponent::X);
    assert!(app.dyn_checked_point().is_err());
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    assert!(app.last_point.is_none());
    assert_eq!(app.tabs[0].dyn_fields[0].buffer.as_deref(), Some("1"));
    // A genuinely empty dynamic answer keeps ordinary LINE Enter semantics.
    let mut empty = self::app();
    start_line(&mut empty);
    empty.tabs[0].dyn_fields[0].buffer = Some("".into());
    let task = empty.update(Message::CommandSubmit);
    empty.drive_headless_task(task).unwrap();
    assert!(empty.tabs[0].active_cmd.is_none());
    assert_eq!(empty.tabs[0].scene.document.entities().count(), 0);
}

#[test]
fn oc04_explicit_accepted_point_cannot_inherit_live_snap_source() {
    use crate::app::helpers::PointSource;
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 20,20,7 25,20,7"}"#));
    start_line(&mut app);
    app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800., 600.);
    app.snapper.snap_enabled = true;
    let hit = app.snap_query(0, dvec3(20., 20., 7.), None);
    app.tabs[0].snap_result = hit;
    assert!(
        app.tabs[0].snap_result.is_some(),
        "actual nearby snap setup"
    );
    app.dyn_input = false;
    submit(&mut app, "#20.1,20.1,7");
    assert!(last_line(&app).1.abs_diff_eq(dvec3(20.1, 20.1, 7.), 1e-10));
    assert_eq!(
        app.tabs[0].last_point_input.unwrap().source,
        PointSource::CommandLine
    );
    assert!(app.accepted_snaps().last().unwrap().source.is_none());
}

#[test]
fn oc04_point_command_displaces_stale_inline_sysvar_value_prompt() {
    let mut app = app();
    let task = app.run_command_line("OSMODE 1");
    app.drive_headless_task(task).unwrap();
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    app.dyn_input = false;
    submit(&mut app, "#1,2,3");
    assert_eq!(
        app.tabs[0].active_cmd.as_ref().map(|c| c.name()),
        Some("LINE"),
        "stale sysvar owner intercepted point Enter"
    );
    assert_eq!(app.last_point, Some(dvec3(1., 2., 3.)));
    assert!(app.pending_setvar.is_none());
    assert_eq!(app.tabs[0].scene.document.entities().count(), 0);
}

// ── F1 required regressions ────────────────────────────────────────────────

fn ready_view(app: &mut OpenCADStudio) {
    app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800., 600.);
}

/// Screen point where `world` shows in the canvas (same projection as
/// `control_click`), so a test can drive real pointer messages.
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

fn send(app: &mut OpenCADStudio, message: Message) {
    let task = app.update(message);
    app.drive_headless_task(task).unwrap();
}

fn line_from(app: &mut OpenCADStudio, start: &str) {
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    let task = app.feed_active_cmd(start);
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[0].active_cmd.is_some());
}

fn control(app: &mut OpenCADStudio, mut req: Value) -> Value {
    let state = app.control_state();
    req["protocol"] = json!(1);
    req["document_id"] = state["document_id"].clone();
    req["revision"] = state["revision"].clone();
    req["client_id"] = json!("test");
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    req["request_id"] = json!(format!("f1-{serial}"));
    let (reply, task) = app.control_request(req);
    app.drive_headless_task(task).unwrap();
    reply
}

#[test]
fn f1_mouse_pick_with_live_snap_accepts_snap_point() {
    let mut app = app();
    ready_view(&mut app);
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 20,20,7 25,20,7"}"#));
    line_from(&mut app, "0,0,7");
    app.dyn_input = false;
    app.snapper.snap_enabled = true;
    let at = screen_of(&app, dvec3(20.1, 20.1, 7.));
    send(&mut app, Message::ViewportMove(at));
    assert!(app.tabs[0].snap_result.is_some(), "no live snap");
    send(&mut app, Message::ViewportLeftPress);
    send(&mut app, Message::ViewportLeftRelease);
    assert!(
        last_line(&app).1.abs_diff_eq(dvec3(20., 20., 7.), 1e-9),
        "mouse pick ignored the live snap: {:?}",
        last_line(&app).1
    );
}

#[test]
fn f1_dyn_locked_click_beside_snap_keeps_typed_distance() {
    let mut app = app();
    ready_view(&mut app);
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 20,20,7 25,20,7"}"#));
    line_from(&mut app, "0,0,7");
    app.snapper.snap_enabled = true;
    app.dyn_input = true;
    app.sync_dyn_fields();
    app.tabs[0].dyn_fields[0].buffer = Some("12".into());
    let at = screen_of(&app, dvec3(20., 20., 7.));
    send(&mut app, Message::ViewportMove(at));
    send(&mut app, Message::ViewportLeftPress);
    send(&mut app, Message::ViewportLeftRelease);
    let (start, end) = last_line(&app);
    assert!(start.abs_diff_eq(dvec3(0., 0., 7.), 1e-9));
    assert!(
        ((end - start).length() - 12.).abs() < 1e-9,
        "typed distance lost to the cursor/snap: {end:?}"
    );
    assert!(
        end.distance(dvec3(20., 20., 7.)) > 1.0,
        "snap won over typed DYN"
    );
}

#[test]
fn f1_dyn_typed_polar_matches_command_line_regardless_of_cursor_side() {
    for (angle_base, angle_direction) in [(0.0_f64, 0_i16), (std::f64::consts::FRAC_PI_2, 1)] {
        let set_header = |app: &mut OpenCADStudio| {
            app.tabs[0].scene.document.header.angle_base = angle_base;
            app.tabs[0].scene.document.header.angle_direction = angle_direction;
        };
        let mut reference = app();
        set_header(&mut reference);
        line_from(&mut reference, "10,20,7");
        reference.dyn_input = false;
        submit(&mut reference, "@12<30");
        let expected = last_line(&reference).1;
        for cursor in [dvec3(13., 16., 7.), dvec3(13., 24., 7.)] {
            let mut app = app();
            set_header(&mut app);
            line_from(&mut app, "10,20,7");
            app.dyn_input = true;
            app.sync_dyn_fields();
            app.tabs[0].last_cursor_world = cursor;
            app.tabs[0].dyn_fields[0].buffer = Some("12".into());
            app.tabs[0].dyn_fields[1].buffer = Some("30".into());
            send(&mut app, Message::CommandSubmit);
            assert!(
                last_line(&app).1.abs_diff_eq(expected, 1e-9),
                "DYN 12/30 at cursor {cursor:?} (angbase {angle_base}, angdir {angle_direction}) gave {:?}, command line gave {expected:?}",
                last_line(&app).1
            );
        }
    }
}

#[test]
fn f1_dyn_polar_token_typed_with_lt_previews_accepted_point() {
    let mut app = app();
    line_from(&mut app, "10,20,7");
    app.dyn_input = true;
    app.sync_dyn_fields();
    app.tabs[0].last_cursor_world = dvec3(13., 16., 7.);
    for c in ["1", "2", "<", "3", "0"] {
        send(&mut app, Message::CommandAppendChar(c.into()));
    }
    let preview = app.tabs[0].point_preview.expect("DYN preview for 12<30");
    let expected = dvec3(
        10. + 12. * 30f64.to_radians().cos(),
        20. + 12. * 30f64.to_radians().sin(),
        7.,
    );
    assert!(
        preview.world.abs_diff_eq(expected, 1e-9),
        "preview {:?}",
        preview.world
    );
    send(&mut app, Message::CommandSubmit);
    assert!(
        last_line(&app).1.abs_diff_eq(preview.world, 1e-9),
        "accepted {:?} differs from preview {:?}",
        last_line(&app).1,
        preview.world
    );
    assert_eq!(
        app.tabs[0].last_point_input.map(|p| p.world),
        Some(preview.world)
    );
}

#[test]
fn f1_invalid_dyn_text_keeps_cursor_tracking_on_mouse_move() {
    let mut reference = app();
    ready_view(&mut reference);
    start_line(&mut reference);
    let at = screen_of(&reference, dvec3(5., 6., 7.));
    send(&mut reference, Message::ViewportMove(at));
    let expected = reference.tabs[0].last_cursor_world;

    let mut app = app();
    ready_view(&mut app);
    start_line(&mut app);
    app.tabs[0].dyn_fields[0].buffer = Some("-".into());
    send(&mut app, Message::ViewportMove(at));
    assert_eq!(
        app.tabs[0].last_cursor_screen, at,
        "invalid DYN stopped screen tracking"
    );
    assert!(
        app.tabs[0].last_cursor_world.abs_diff_eq(expected, 1e-9),
        "invalid DYN stopped world tracking: {:?}",
        app.tabs[0].last_cursor_world
    );
    assert!(
        app.tabs[0].point_preview.is_none(),
        "invalid DYN kept a preview"
    );
}

#[test]
fn f1_angle_like_text_reaches_free_text_step_as_text() {
    for text in ["<b>Note</b>", "<1"] {
        let mut app = app();
        let started = control(&mut app, json!({"op":"start","cmd":"LEADER"}));
        assert_eq!(started["ok"], true, "{started}");
        app.dyn_input = false;
        for point in ["0,0,7", "10,0,7"] {
            let task = app.feed_active_cmd(point);
            app.drive_headless_task(task).unwrap();
        }
        let task = app.feed_active_cmd("A");
        app.drive_headless_task(task).unwrap();
        let reply = control(&mut app, json!({"op":"input","kind":"token","text":text}));
        assert_ne!(reply["ok"], false, "{text}: {reply}");
        send(&mut app, Message::CommandSubmit);
        let note = app.tabs[0].scene.document.entities().find_map(|e| match e {
            EntityType::MText(t) => Some(t.value.clone()),
            _ => None,
        });
        assert_eq!(
            note.as_deref(),
            Some(text),
            "annotation text was consumed as an angle"
        );
    }
}

#[test]
fn f1_invalid_dyn_shape_is_an_error_not_the_cursor() {
    let mut app = app();
    ready_view(&mut app);
    start_line(&mut app);
    app.tabs[0].dyn_fields = vec![DynFieldEntry::new(DynComponent::Scalar)];
    app.tabs[0].dyn_fields[0].buffer = Some("2".into());
    assert!(
        app.dyn_checked_point().is_err(),
        "unknown DYN shape resolved"
    );
    assert!(app.dyn_resolve_point().is_none());
}

#[test]
fn f1_empty_token_at_point_step_is_enter() {
    for token in ["", "ENTER"] {
        let mut app = app();
        let task = app.dispatch_command("LINE");
        app.drive_headless_task(task).unwrap();
        for point in ["0,0,7", "10,0,7"] {
            let task = app.feed_active_cmd(point);
            app.drive_headless_task(task).unwrap();
        }
        let task = app.feed_active_cmd(token);
        app.drive_headless_task(task).unwrap();
        assert!(
            app.tabs[0].active_cmd.is_none(),
            "{token:?} did not end LINE"
        );
        assert_eq!(app.tabs[0].scene.document.entities().count(), 1);
    }
}

#[test]
fn f1_nonpositive_ttr_radius_is_rejected_and_stays_editable() {
    use crate::command::{StepInput, TangentObject};
    let mut app = app();
    let task = app.dispatch_command("CIRCLE_TTR");
    app.drive_headless_task(task).unwrap();
    let line = |y: f64| TangentObject::Line {
        p1: dvec3(0., y, 0.),
        p2: dvec3(10., y, 0.),
    };
    for (object, hit) in [(line(0.), dvec3(5., 0., 0.)), (line(5.), dvec3(5., 5., 0.))] {
        let task = app.feed_command(StepInput::Tangent(object, hit));
        app.drive_headless_task(task).unwrap();
    }
    assert!(
        app.tabs[0].active_cmd.is_some(),
        "TTR did not reach its radius step"
    );
    app.dyn_input = false;
    let revision = app.tabs[0].edit_revision;
    for text in ["0", "-2"] {
        submit(&mut app, text);
        assert!(
            app.tabs[0].active_cmd.is_some(),
            "{text}: radius rejection ended TTR"
        );
        assert_eq!(
            app.tabs[0].scene.document.entities().count(),
            0,
            "{text} committed"
        );
        assert_eq!(
            app.tabs[0].edit_revision, revision,
            "{text} changed the model"
        );
        assert_eq!(app.command_line.input, text, "{text} was not kept editable");
    }
}

#[test]
fn f1_points_survive_dwg_and_dxf_reopen() {
    for extension in ["dwg", "dxf"] {
        let mut app = app();
        app.tabs[0].active_ucs = Some(rotated_ucs());
        start_line(&mut app);
        app.dyn_input = false;
        submit(&mut app, "#2,3,4");
        submit(&mut app, "@12<30");
        let (start, end) = last_line(&app);
        let path =
            std::env::temp_dir().join(format!("f1-points-{}.{extension}", std::process::id()));
        let saved = app.automation_op(&json!({"op":"save","path":path}).to_string());
        assert_eq!(saved["ok"], true, "{extension} save: {saved}");
        send(&mut app, Message::CommandEscape);
        reply_ok(&app.automation_op(r#"{"op":"new"}"#));
        let opened = control(&mut app, json!({"op":"open","path":path}));
        assert_eq!(opened["ok"], true, "{extension} open: {opened}");
        let reopened = last_line(&app);
        let _ = std::fs::remove_file(&path);
        assert!(
            reopened.0.abs_diff_eq(start, 1e-9),
            "{extension} start {:?}",
            reopened.0
        );
        assert!(
            reopened.1.abs_diff_eq(end, 1e-9),
            "{extension} end {:?}",
            reopened.1
        );
    }
}

// ── Repair round 1 ─────────────────────────────────────────────────────────

#[test]
fn f1r1_unknown_keyword_at_center_prompt_reports_and_keeps_input_live() {
    for dyn_on in [true, false] {
        let mut app = app();
        // The Center entry: ELLIPSE already at the centre prompt.
        let task = app.dispatch_command("ELLIPSE C");
        app.drive_headless_task(task).unwrap();
        app.dyn_input = dyn_on;
        app.sync_dyn_fields();
        send(&mut app, Message::CommandAppendChar("C".into()));
        send(&mut app, Message::CommandSubmit);
        assert!(
            app.tabs[0].active_cmd.is_some(),
            "dyn {dyn_on}: unknown keyword ended ELLIPSE"
        );
        assert!(
            app.command_line.last_error.is_some(),
            "dyn {dyn_on}: unknown keyword gave no message"
        );
        assert!(
            app.command_line.input.is_empty(),
            "dyn {dyn_on}: bad token left in the command line: {:?}",
            app.command_line.input
        );
        for c in "0,0,0".chars() {
            send(&mut app, Message::CommandAppendChar(c.to_string()));
        }
        send(&mut app, Message::CommandSubmit);
        let prompt = app.tabs[0]
            .active_cmd
            .as_ref()
            .map(|c| c.prompt())
            .unwrap_or_default();
        assert!(
            prompt.contains("endpoint of axis"),
            "dyn {dyn_on}: Enter after the bad keyword was swallowed; prompt {prompt:?}"
        );
    }
}

#[test]
fn f1r2_angbase_and_angdir_take_angular_units_and_store_radians() {
    let mut app = app();
    let task = app.run_command_line("ANGBASE 90");
    app.drive_headless_task(task).unwrap();
    let task = app.run_command_line("ANGDIR 1");
    app.drive_headless_task(task).unwrap();
    let angle_base = app.tabs[0].scene.document.header.angle_base;
    assert!(
        (angle_base - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
        "ANGBASE 90 stored {angle_base} rad"
    );
    let task = app.run_command_line("ANGBASE");
    app.drive_headless_task(task).unwrap();
    let shown = app
        .command_line
        .history
        .iter()
        .rev()
        .find(|entry| entry.text.starts_with("ANGBASE"))
        .map(|entry| entry.text.clone())
        .unwrap_or_default();
    assert!(shown.contains("90"), "ANGBASE displayed {shown:?}");
    line_from(&mut app, "0,0");
    app.dyn_input = false;
    submit(&mut app, "@10<30");
    let end = last_line(&app).1;
    assert!(
        end.abs_diff_eq(dvec3(5., 8.660254037844386, 0.), 1e-12),
        "ANGBASE 90 ANGDIR 1 @10<30 ended {end:?}"
    );
}

#[test]
fn f1r2_angle_sysvars_read_the_current_angular_units() {
    let mut app = app();
    let task = app.run_command_line("AUNITS 2");
    app.drive_headless_task(task).unwrap();
    let task = app.run_command_line("ANGBASE 100");
    app.drive_headless_task(task).unwrap();
    assert!(
        (app.tabs[0].scene.document.header.angle_base - std::f64::consts::FRAC_PI_2).abs() < 1e-12,
        "ANGBASE 100 grads stored {}",
        app.tabs[0].scene.document.header.angle_base
    );
    let task = app.run_command_line("SNAPANG 100");
    app.drive_headless_task(task).unwrap();
    assert!(
        (app.snap_angle_deg - 90.0).abs() < 1e-4,
        "SNAPANG 100 grads stored {} degrees",
        app.snap_angle_deg
    );
}

#[test]
fn f1r3_ucs_x_rotation_and_typed_points_keep_full_precision() {
    let mut app = app();
    let task = app.run_command_line("UCS X 30");
    app.drive_headless_task(task).unwrap();
    let ucs = app.tabs[0]
        .active_ucs
        .clone()
        .expect("UCS X 30 set an active UCS");
    let y = ucs.y_axis;
    assert!(
        (y.x).abs() < 1e-14
            && (y.y - 0.866_025_403_784_438_6).abs() < 1e-14
            && (y.z - 0.5).abs() < 1e-14,
        "UCS Y axis after X 30: {y:?}"
    );
    let task = app.dispatch_command("ELLIPSE");
    app.drive_headless_task(task).unwrap();
    for text in ["0,0,0", "@10,0"] {
        let task = app.feed_active_cmd(text);
        app.drive_headless_task(task).unwrap();
    }
    let task = app.feed_active_cmd("5");
    app.drive_headless_task(task).unwrap();
    let normal = app.tabs[0]
        .scene
        .document
        .entities()
        .find_map(|e| match e {
            EntityType::Ellipse(e) => Some(e.normal),
            _ => None,
        })
        .expect("committed ELLIPSE");
    let expected = dvec3(0., -0.5, 0.866_025_403_784_438_6);
    assert!(
        dvec3(normal.x, normal.y, normal.z).abs_diff_eq(expected, 1e-14),
        "ellipse normal {normal:?} differs from UCS Z"
    );

    let mut line = app_with_ucs_x30();
    line_from(&mut line, "0,0,0");
    line.dyn_input = false;
    submit(&mut line, "0,10,0");
    let end = last_line(&line).1;
    assert!(
        end.abs_diff_eq(dvec3(0., 8.660_254_037_844_386, 5.), 1e-12),
        "typed UCS point 0,10,0 mapped to {end:?}"
    );
}

fn app_with_ucs_x30() -> OpenCADStudio {
    let mut app = app();
    let task = app.run_command_line("UCS X 30");
    app.drive_headless_task(task).unwrap();
    app
}

#[test]
fn f1r4_point_at_first_ucs_prompt_sets_the_origin() {
    for dyn_on in [false, true] {
        let mut app = app();
        let task = app.dispatch_command("UCS");
        app.drive_headless_task(task).unwrap();
        app.dyn_input = dyn_on;
        app.sync_dyn_fields();
        for c in "100,200,7".chars() {
            send(&mut app, Message::CommandAppendChar(c.to_string()));
        }
        send(&mut app, Message::CommandSubmit);
        assert!(
            app.tabs[0].active_cmd.is_none(),
            "dyn {dyn_on}: UCS still waiting"
        );
        let origin = app.tabs[0].active_ucs.as_ref().map(|u| u.origin);
        assert_eq!(
            origin.map(|o| (o.x, o.y, o.z)),
            Some((100., 200., 7.)),
            "dyn {dyn_on}: point at the first UCS prompt was dropped"
        );
    }
}

#[test]
fn t2g1_typed_corners_at_the_area_first_prompt_report_the_area() {
    for dyn_on in [false, true] {
        let mut app = app();
        submit(&mut app, "AREA");
        app.dyn_input = dyn_on;
        app.sync_dyn_fields();
        for corner in ["0,0", "10,0", "10,10"] {
            submit(&mut app, corner);
        }
        submit(&mut app, "");
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("50"),
            "dyn {dyn_on}: typed corners were swallowed, no area reported: {history}"
        );
    }
}

#[test]
fn t2g1_unknown_text_at_the_area_first_prompt_is_reported_and_asked_again() {
    let mut app = app();
    submit(&mut app, "AREA");
    submit(&mut app, "ZZ");
    let history = app.command_line.history_plain_text();
    assert!(
        history.contains("Point or option keyword required"),
        "unknown text was swallowed silently: {history}"
    );
    assert!(app.tabs[0].active_cmd.is_some(), "AREA stopped instead of asking again");
}

/// LENGTHEN refuses an object on a locked layer at the pick, with a message,
/// in Delta and in Dynamic mode, and the object keeps its geometry.
#[test]
fn t2g1_lengthen_refuses_a_locked_layer_object_at_the_pick() {
    for (label, keyword, value) in [("delta", "D", Some("10")), ("dynamic", "DY", None)] {
        let mut app = app();
        {
            let doc = &mut app.tabs[0].scene.document;
            let mut layer = codec::tables::Layer::new("Locked");
            layer.handle = doc.allocate_handle();
            layer.flags.locked = true;
            let _ = doc.layers.add(layer);
        }
        let mut line = EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ));
        line.common_mut().layer = "Locked".to_string();
        let handle = app.tabs[0].scene.add_entity(line);
        submit(&mut app, "LENGTHEN");
        submit(&mut app, keyword);
        if let Some(value) = value {
            submit(&mut app, value);
        }
        succeeds(&mut app, |a| {
            a.feed_command(crate::command::StepInput::EntityPick(handle, dvec3(5., 0., 0.)))
        });
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("locked layer"),
            "{label}: the locked object was accepted at the pick: {history}"
        );
        let (start, end) = last_line(&app);
        assert!(
            start.abs_diff_eq(dvec3(0., 0., 0.), 1e-9) && end.abs_diff_eq(dvec3(10., 0., 0.), 1e-9),
            "{label}: the locked object changed: {start:?} {end:?}"
        );
    }
}

/// A refused typed value stays in the command line for correction, with its
/// named message, and the command keeps asking: DONUT diameters.
#[test]
fn donut_refused_diameters_keep_the_typed_text_and_name_the_problem() {
    let mut app = app();
    let task = app.dispatch_command("DONUT");
    app.drive_headless_task(task).unwrap();
    assert!(app.tabs[0].active_cmd.is_some());
    submit(&mut app, "-2");
    assert_eq!(app.command_line.input, "-2", "the refused diameter stays editable");
    assert!(
        app.command_line.last_error.as_deref().unwrap_or("").contains("Inside diameter cannot be negative"),
        "{:?}",
        app.command_line.last_error
    );
    assert!(app.tabs[0].active_cmd.is_some(), "DONUT keeps asking");
    submit(&mut app, "2");
    submit(&mut app, "0");
    assert_eq!(app.command_line.input, "0", "the refused outside diameter stays editable");
    assert!(
        app.command_line.last_error.as_deref().unwrap_or("").contains("Outside diameter must be greater than zero"),
        "{:?}",
        app.command_line.last_error
    );
}

/// The same rule for INSERT: a refused scale factor stays in the line and the
/// message names it.
#[test]
fn insert_refused_scale_keeps_the_typed_text_and_names_the_factor() {
    use crate::modules::insert::insert_block::InsertBlockCommand;
    let mut app = app();
    let cmd = InsertBlockCommand::new_for_block("BLK".into(), Vec::new(), glam::Vec3::ZERO);
    app.tabs[0].active_cmd = Some(Box::new(cmd));
    submit(&mut app, "S");
    submit(&mut app, "abc");
    assert!(
        app.command_line.input.eq_ignore_ascii_case("abc"),
        "the refused factor stays editable: {:?}",
        app.command_line.input
    );
    assert!(
        app.command_line.last_error.as_deref().unwrap_or("").to_ascii_lowercase().contains("\"abc\""),
        "{:?}",
        app.command_line.last_error
    );
    assert!(app.tabs[0].active_cmd.is_some(), "INSERT keeps asking");
}

// ── U1 typed points and values reach the command ───────────────────────────

fn u1_prompt(app: &OpenCADStudio) -> String {
    app.tabs[0]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
        .unwrap_or_default()
}

fn u1_error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn u1_add_line(app: &mut OpenCADStudio) -> codec::Handle {
    let line = EntityType::Line(codec::entities::Line::from_points(
        Vector3::new(0.0, 0.0, 0.0),
        Vector3::new(10.0, 0.0, 0.0),
    ));
    app.tabs[0].scene.add_entity(line)
}

fn u1_pick(app: &mut OpenCADStudio, handle: codec::Handle, at: DVec3) {
    let task = app.feed_command(crate::command::StepInput::EntityPick(handle, at));
    app.drive_headless_task(task).unwrap();
}

/// OFFSET's distance step: a typed point is the first reference point, and the
/// second point gives the distance. The comma is never read as a decimal mark.
#[test]
fn u1_offset_typed_point_at_the_distance_step_is_a_reference_point() {
    let mut app = app();
    let _ = u1_add_line(&mut app);
    submit(&mut app, "OFFSET");
    app.dyn_input = false;
    submit(&mut app, "100,50");
    assert!(
        u1_prompt(&app).contains("second reference point"),
        "typed point swallowed: prompt {:?}, error {:?}",
        u1_prompt(&app),
        u1_error(&app)
    );
    submit(&mut app, "100,60");
    assert!(
        app.command_line.history_plain_text().contains("distance = 10.0000"),
        "second point did not give the distance"
    );
    assert!(u1_prompt(&app).contains("Select object"), "{}", u1_prompt(&app));
}

#[test]
fn u1_offset_decimal_length_at_the_distance_step_still_sets_the_distance() {
    let mut app = app();
    let _ = u1_add_line(&mut app);
    submit(&mut app, "OFFSET");
    app.dyn_input = false;
    submit(&mut app, "2.5");
    assert!(u1_prompt(&app).contains("Select object"), "{}", u1_prompt(&app));
    assert!(app.command_line.history_plain_text().contains("distance = 2.5000"));
}

#[test]
fn u1_offset_unknown_text_at_the_distance_step_is_named_and_asked_again() {
    let mut app = app();
    let _ = u1_add_line(&mut app);
    submit(&mut app, "OFFSET");
    app.dyn_input = false;
    submit(&mut app, "ZZ");
    assert!(u1_error(&app).contains("Through"), "silent refusal: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("offset distance"), "{}", u1_prompt(&app));
}

/// At the side step a typed point is the through point, not a distance: the
/// comma pair used to lock a 100.5-style distance and place nothing.
#[test]
fn u1_offset_typed_point_at_the_side_step_is_the_through_point() {
    let mut app = app();
    let handle = u1_add_line(&mut app);
    submit(&mut app, "OFFSET");
    app.dyn_input = false;
    submit(&mut app, "T");
    u1_pick(&mut app, handle, dvec3(5., 0., 0.));
    assert!(u1_prompt(&app).contains("Click through point"), "{}", u1_prompt(&app));
    submit(&mut app, "5,5");
    let (start, end) = last_line(&app);
    assert!(
        start.abs_diff_eq(dvec3(0., 5., 0.), 1e-9) && end.abs_diff_eq(dvec3(10., 5., 0.), 1e-9),
        "through point 5,5 did not place the offset: {start:?} {end:?}"
    );
}

#[test]
fn u1_offset_unknown_text_at_the_side_step_is_refused_by_name() {
    let mut app = app();
    let handle = u1_add_line(&mut app);
    submit(&mut app, "OFFSET");
    app.dyn_input = false;
    submit(&mut app, "T");
    u1_pick(&mut app, handle, dvec3(5., 0., 0.));
    submit(&mut app, "ZZ");
    assert!(u1_error(&app).contains("distance or a point"), "silent refusal: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("Click through point"), "{}", u1_prompt(&app));
}

/// With a tracking ray active, a typed coordinate is still a point. It used to
/// be read as the distance 10.2 along the ray for `10,20`.
#[test]
fn u1_typed_coordinate_with_a_tracking_ray_is_a_point_not_a_distance() {
    let mut app = app();
    submit(&mut app, "LINE");
    app.dyn_input = false;
    app.otrack_active = Some((dvec3(0., 0., 0.), dvec3(1., 0., 0.)));
    submit(&mut app, "100,50");
    submit(&mut app, "120,50");
    let (start, end) = last_line(&app);
    assert!(
        start.abs_diff_eq(dvec3(100., 50., 0.), 1e-9) && end.abs_diff_eq(dvec3(120., 50., 0.), 1e-9),
        "typed coordinates became distances along the ray: {start:?} {end:?}"
    );
}

/// DIMBASELINE's origin prompt: a typed point commits the next dimension.
#[test]
fn u1_dimbaseline_typed_origin_commits_the_dimension() {
    let mut app = app();
    let base = codec::EntityType::Dimension(codec::entities::Dimension::Linear(
        codec::entities::DimensionLinear::horizontal(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ),
    ));
    let handle = app.tabs[0].scene.add_entity(base);
    app.tabs[0].scene.last_created_dimension = Some(handle);
    submit(&mut app, "DIMBASELINE");
    app.dyn_input = false;
    let dimensions = |app: &OpenCADStudio| {
        app.tabs[0]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Dimension(_)))
            .count()
    };
    let before = dimensions(&app);
    submit(&mut app, "5,20");
    assert_eq!(
        dimensions(&app),
        before + 1,
        "typed origin swallowed: error {:?}",
        u1_error(&app)
    );
}

/// ALIGN's scale question takes only Yes or No; a typed point is refused by name.
#[test]
fn u1_align_scale_question_refuses_typed_points_and_names_yes_no() {
    let mut app = app();
    let handle = u1_add_line(&mut app);
    app.tabs[0].active_cmd = Some(Box::new(
        crate::modules::draw::modify::align::AlignCommand::with_selection(vec![handle]),
    ));
    app.dyn_input = false;
    for point in ["0,0", "0,5", "10,0", "10,5"] {
        submit(&mut app, point);
    }
    // Enter at the third-point prompt moves on to the scale question.
    submit(&mut app, "");
    assert!(u1_prompt(&app).to_lowercase().contains("scale"), "{}", u1_prompt(&app));
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("Y (Yes)"), "silent refusal: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).to_lowercase().contains("scale"), "{}", u1_prompt(&app));
}

/// TCOUNT's number and placement answers are checked, and a bad answer is named.
#[test]
fn u1_tcount_bad_numbers_and_placement_are_named_and_asked_again() {
    let mut app = app();
    app.tabs[0].active_cmd = Some(Box::new(crate::command::TCountCommand::new(true)));
    app.dyn_input = false;
    submit(&mut app, "1,5");
    assert!(u1_error(&app).contains("whole number"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("starting number"), "{}", u1_prompt(&app));
    submit(&mut app, "3");
    submit(&mut app, "1.5");
    assert!(u1_error(&app).contains("whole number"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("increment"), "{}", u1_prompt(&app));
    submit(&mut app, "1");
    submit(&mut app, "Q");
    assert!(u1_error(&app).contains("placement must be"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("placement"), "{}", u1_prompt(&app));
}

#[test]
fn u1_tcount_command_line_bad_start_is_named_not_defaulted() {
    let mut app = app();
    // The `TCOUNT <start> <increment> <placement>` dispatch the interactive
    // command builds: a value that is not a whole number is refused, not 1.
    let task = app.dispatch_command("TCOUNT abc");
    app.drive_headless_task(task).unwrap();
    assert!(u1_error(&app).contains("whole number"), "silent: {:?}", u1_error(&app));
}

/// SOLIDEDIT's option steps refuse typed points and unknown text by name.
#[test]
fn u1_solidedit_refuses_typed_points_and_names_the_options() {
    let mut app = app();
    submit(&mut app, "SOLIDEDIT");
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("B (Body)"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("solid editing option"), "{}", u1_prompt(&app));
    submit(&mut app, "B");
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("S (Shell)"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("body editing option"), "{}", u1_prompt(&app));
}

/// SHELL's face steps are pointer picks: a typed point is refused by name.
#[test]
fn u1_shell_face_steps_refuse_typed_points_and_name_the_options() {
    use crate::modules::model::shell_cmd::ShellCommand;
    let mut app = app();
    app.tabs[0].active_cmd = Some(Box::new(ShellCommand::direct(Some(codec::Handle::new(42)))));
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("U (Undo)"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("faces to remove"), "{}", u1_prompt(&app));
    submit(&mut app, "A");
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("R (Remove)"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("faces to add"), "{}", u1_prompt(&app));
}

/// EDGE's toggle and display steps are pointer picks: a typed point or an
/// unknown word is refused with the options named.
#[test]
fn u1_edge_refuses_typed_points_and_names_the_options() {
    let mut app = app();
    submit(&mut app, "EDGE");
    submit(&mut app, "5,5");
    assert!(u1_error(&app).contains("D (Display)"), "silent: {:?}", u1_error(&app));
    assert!(u1_prompt(&app).contains("Select edge"), "{}", u1_prompt(&app));
    submit(&mut app, "D");
    submit(&mut app, "Q");
    assert!(
        u1_error(&app).contains("A (All)") && u1_error(&app).contains("S (Select)"),
        "silent: {:?}",
        u1_error(&app)
    );
    assert!(u1_prompt(&app).contains("Display invisible edges"), "{}", u1_prompt(&app));
}

// U3 item 3: one rule for every typed token. A coordinate-looking token (`a,b`)
// is a point at a step that takes points; at a value-only step a comma is a
// decimal mark. The command line (`submit`) and the token feeder both read it.

fn u3_last_circle_radius(app: &OpenCADStudio) -> f64 {
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter_map(|e| match e {
            EntityType::Circle(c) => Some(c.radius),
            _ => None,
        })
        .last()
        .expect("committed CIRCLE")
}

fn u3_feed(app: &mut OpenCADStudio, token: &str) {
    let task = app.feed_active_cmd(token);
    app.drive_headless_task(task).unwrap();
}

/// The CIRCLE radius prompt takes a point: `30,40` typed on the command line is
/// the point (30,40), so the radius is its distance from the centre, 50.
#[test]
fn u3_circle_radius_typed_point_on_the_command_line_is_its_distance() {
    let mut app = app();
    app.dyn_input = false;
    submit(&mut app, "CIRCLE");
    submit(&mut app, "0,0");
    submit(&mut app, "30,40");
    assert!(app.tabs[0].active_cmd.is_none(), "{}", u1_prompt(&app));
    assert!((u3_last_circle_radius(&app) - 50.0).abs() < 1e-9);
}

#[test]
fn u3_circle_radius_typed_point_token_by_token_is_its_distance() {
    let mut app = app();
    let task = app.dispatch_command("CIRCLE");
    app.drive_headless_task(task).unwrap();
    u3_feed(&mut app, "0,0");
    u3_feed(&mut app, "30,40");
    assert!(app.tabs[0].active_cmd.is_none(), "{}", u1_prompt(&app));
    assert!((u3_last_circle_radius(&app) - 50.0).abs() < 1e-9);
}

/// FILLET's radius is a value: `2,5` there is 2.5, on the command line and token
/// by token.
#[test]
fn u3_fillet_radius_decimal_comma_on_the_command_line_is_a_decimal_mark() {
    let mut app = app();
    app.dyn_input = false;
    submit(&mut app, "FILLET");
    submit(&mut app, "R");
    assert!(u1_prompt(&app).contains("radius"), "{}", u1_prompt(&app));
    submit(&mut app, "2,5");
    assert!((app.tabs[0].scene.document.header.fillet_radius - 2.5).abs() < 1e-12);
}

#[test]
fn u3_fillet_radius_decimal_comma_token_by_token_is_a_decimal_mark() {
    let mut app = app();
    let task = app.dispatch_command("FILLET");
    app.drive_headless_task(task).unwrap();
    u3_feed(&mut app, "R");
    assert!(u1_prompt(&app).contains("radius"), "{}", u1_prompt(&app));
    u3_feed(&mut app, "2,5");
    assert!((app.tabs[0].scene.document.header.fillet_radius - 2.5).abs() < 1e-12);
}

/// OFFSET's distance takes a point too, and token by token the typed point is
/// the first reference point, as on the command line.
#[test]
fn u3_offset_typed_point_token_by_token_is_a_reference_point() {
    let mut app = app();
    let _ = u1_add_line(&mut app);
    let task = app.dispatch_command("OFFSET");
    app.drive_headless_task(task).unwrap();
    app.dyn_input = false;
    u3_feed(&mut app, "100,50");
    assert!(u1_prompt(&app).contains("second reference point"), "{}", u1_prompt(&app));
    u3_feed(&mut app, "100,60");
    assert!(app.command_line.history_plain_text().contains("distance = 10.0000"));
}

/// A closed polyline whose top edge is an arc: its corner at (10, 6) joins the
/// right side (a line) to the arc, and the corner is convex.
fn arc_topped_polyline() -> codec::entities::LwPolyline {
    let mut poly = codec::entities::LwPolyline::new();
    for (corner, bulge) in [
        ([0.0, 0.0], 0.0),
        ([10.0, 0.0], 0.0),
        ([10.0, 6.0], 0.5),
        ([0.0, 6.0], 0.0),
    ] {
        let mut vertex = codec::entities::LwVertex::from_coords(corner[0], corner[1]);
        vertex.bulge = bulge;
        poly.add_vertex(vertex);
    }
    poly.is_closed = true;
    poly
}

/// Offsets the arc-topped polyline outward by 1 through the real OFFSET command,
/// after `setting` (a SETVAR or typed system variable line), and returns the new
/// polyline.
fn offset_arc_topped_polyline(setting: &str) -> codec::entities::LwPolyline {
    let mut app = app();
    app.dyn_input = false;
    submit(&mut app, setting);
    let handle = app.tabs[0]
        .scene
        .add_entity(EntityType::LwPolyline(arc_topped_polyline()));
    let task = app.dispatch_command("OFFSET");
    app.drive_headless_task(task).unwrap();
    u3_feed(&mut app, "1");
    u1_pick(&mut app, handle, dvec3(10.0, 3.0, 0.0));
    u3_feed(&mut app, "20,3");
    app.tabs[0]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(p) if p.common.handle != handle => Some(p.clone()),
            _ => None,
        })
        .last()
        .expect("OFFSET draws the offset polyline")
}

/// The bulges of the polyline's segments that join two points one unit from
/// `corner`: the join piece a convex corner gets. None for a sharp corner.
fn join_bulges(poly: &codec::entities::LwPolyline, corner: [f64; 2]) -> Vec<f64> {
    let count = poly.vertices.len();
    let distance = |v: &codec::entities::LwVertex| {
        (v.location.x - corner[0]).hypot(v.location.y - corner[1])
    };
    (0..count)
        .filter(|&k| poly.is_closed || k + 1 < count)
        .filter_map(|k| {
            let (from, to) = (&poly.vertices[k], &poly.vertices[(k + 1) % count]);
            ((distance(from) - 1.0).abs() < 1e-6 && (distance(to) - 1.0).abs() < 1e-6)
                .then_some(from.bulge)
        })
        .collect()
}

/// OFFSETGAPTYPE chooses how OFFSET closes a convex arc-line corner, through the
/// real command: 0 (the default) extends the pieces to a sharp corner, 1 closes
/// the corner with an arc about it, and 2 with a straight chamfer.
#[test]
fn offsetgaptype_closes_a_convex_arc_line_corner_as_the_setting_asks() {
    let corner = [10.0, 6.0];

    let sharp = offset_arc_topped_polyline("SETVAR OFFSETGAPTYPE 0");
    assert!(join_bulges(&sharp, corner).is_empty(), "extend leaves no join piece");

    let arc = offset_arc_topped_polyline("SETVAR OFFSETGAPTYPE 1");
    let arc_joins = join_bulges(&arc, corner);
    assert_eq!(arc_joins.len(), 1, "one join arc at the corner");
    assert!(arc_joins[0].abs() > 0.1, "the join is an arc, bulge {}", arc_joins[0]);

    let chamfer = offset_arc_topped_polyline("OFFSETGAPTYPE 2");
    let chamfer_joins = join_bulges(&chamfer, corner);
    assert_eq!(chamfer_joins.len(), 1, "one chamfer segment at the corner");
    assert!(chamfer_joins[0].abs() < 1e-9, "the chamfer is straight, bulge {}", chamfer_joins[0]);
}

#[test]
fn offsetgaptype_takes_zero_to_two_and_refuses_more() {
    let mut app = app();
    submit(&mut app, "SETVAR OFFSETGAPTYPE 2");
    assert_eq!(app.offset_gap_type, 2);
    submit(&mut app, "SETVAR OFFSETGAPTYPE 3");
    assert_eq!(app.offset_gap_type, 2, "a value past 2 is refused");
    assert!(app.command_line.last_error.as_deref().unwrap_or_default().contains("0 to 2"));
}

// ── R-A item 1: typed distances and angles keep their unit meaning ─────────
//
// Typed values reach the drawing's own unit parsers whole. The arithmetic
// evaluator never reads a fraction, feet-inch, DMS or grad form first.

fn ra1_angle_end(start: DVec3, length: f64, degrees: f64) -> DVec3 {
    let radians = degrees.to_radians();
    start + dvec3(length * radians.cos(), length * radians.sin(), 0.)
}

#[test]
fn ra1_line_distance_typed_on_the_command_line_reads_drawing_units() {
    for (typed, length) in [
        ("6 1/2", 6.5),
        ("9-1/2", 9.5),
        ("9'6-1/2\"", 114.5),
        ("10*5", 50.0),
        ("6+1/2", 6.5),
    ] {
        let mut app = app();
        start_line(&mut app);
        app.dyn_input = false;
        submit(&mut app, typed);
        let (start, end) = last_line(&app);
        let committed = (end - start).length();
        assert!(
            (committed - length).abs() < 1e-9,
            "LINE typed {typed}: committed length {committed}"
        );
        assert!(
            (end - start).normalize().abs_diff_eq(dvec3(0.6, 0.8, 0.), 1e-9),
            "LINE typed {typed}: not along the cursor direction"
        );
    }
}

#[test]
fn ra1_circle_radius_typed_on_the_command_line_reads_drawing_units() {
    for (typed, radius) in [("6 1/2", 6.5), ("9-1/2", 9.5), ("9'6-1/2\"", 114.5)] {
        let mut app = app();
        app.dyn_input = false;
        submit(&mut app, "CIRCLE");
        submit(&mut app, "0,0");
        assert!(u1_prompt(&app).contains("radius"), "{}", u1_prompt(&app));
        submit(&mut app, typed);
        let circles = app.tabs[0]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Circle(_)))
            .count();
        assert_eq!(circles, 1, "CIRCLE typed {typed}: {}", u1_prompt(&app));
        assert!(
            (u3_last_circle_radius(&app) - radius).abs() < 1e-9,
            "CIRCLE typed {typed}: radius {}",
            u3_last_circle_radius(&app)
        );
    }
}

#[test]
fn ra1_rotate_angle_typed_on_the_command_line_reads_drawing_units() {
    for (typed, degrees) in [
        ("45d30'", 45.5),
        ("N45d30'E", 44.5),
        ("100g", 90.0),
        ("0.5r", 0.5_f64.to_degrees()),
    ] {
        let mut app = app();
        let _ = u1_add_line(&mut app);
        app.dyn_input = false;
        submit(&mut app, "ROTATE");
        submit(&mut app, "ALL");
        submit(&mut app, "");
        submit(&mut app, "0,0");
        submit(&mut app, typed);
        let (_, end) = last_line(&app);
        let turned = end.y.atan2(end.x).to_degrees();
        assert!(
            (turned - degrees).abs() < 1e-9,
            "ROTATE typed {typed}: turned {turned} deg"
        );
        assert!((end.length() - 10.0).abs() < 1e-9, "ROTATE typed {typed}: length");
    }
}

#[test]
fn ra1_polar_distance_with_dms_angle_on_the_command_line_reads_whole() {
    let mut app = app();
    start_line(&mut app);
    app.dyn_input = false;
    submit(&mut app, "@10<45d30'");
    let (start, end) = last_line(&app);
    assert!(
        end.abs_diff_eq(ra1_angle_end(start, 10.0, 45.5), 1e-9),
        "polar DMS committed {end:?}"
    );
}

#[test]
fn ra1_dyn_distance_and_angle_fields_read_unit_forms() {
    let mut app = app();
    start_line(&mut app);
    app.tabs[0].dyn_fields[0].buffer = Some("9-1/2".into());
    app.tabs[0].dyn_fields[1].buffer = Some("45d30'".into());
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    let (start, end) = last_line(&app);
    assert!(
        end.abs_diff_eq(ra1_angle_end(start, 9.5, 45.5), 1e-9),
        "DYN 9-1/2 at 45d30' committed {end:?}"
    );
}

#[test]
fn ra1_dyn_distance_field_fraction_reads_whole() {
    let mut app = app();
    start_line(&mut app);
    app.tabs[0].dyn_fields[0].buffer = Some("6 1/2".into());
    app.tabs[0].dyn_fields[1].buffer = Some("0".into());
    let task = app.update(Message::CommandSubmit);
    app.drive_headless_task(task).unwrap();
    let (start, end) = last_line(&app);
    assert!(
        end.abs_diff_eq(start + dvec3(6.5, 0., 0.), 1e-9),
        "DYN 6 1/2 committed {end:?}"
    );
}

#[test]
fn ra1_angle_form_at_a_length_prompt_is_rejected_not_evaluated() {
    let mut app = app();
    app.dyn_input = false;
    submit(&mut app, "CIRCLE");
    submit(&mut app, "0,0");
    assert!(u1_prompt(&app).contains("radius"), "{}", u1_prompt(&app));
    let revision = app.tabs[0].edit_revision;
    submit(&mut app, "45d30'");
    assert_eq!(
        app.tabs[0].scene.document.entities().count(),
        0,
        "an angle was accepted as a radius"
    );
    assert_eq!(app.tabs[0].edit_revision, revision);
    assert!(app.tabs[0].active_cmd.is_some());
}

// ── R-A item 2: the typed polar increment is validated and read in one step ─

#[test]
fn ra2_polar_custom_increment_out_of_range_is_rejected_with_a_message() {
    let mut app = app();
    let before = app.polar_increment_deg;
    for bad in ["0", "-5", "400", "nan", "inf"] {
        app.polar_custom_input = bad.into();
        let task = app.update(Message::SubmitPolarCustom);
        app.drive_headless_task(task).unwrap();
        assert_eq!(app.polar_increment_deg, before, "POLARANG {bad} was accepted");
        assert!(
            app.command_line.history_plain_text().contains("Polar increment"),
            "POLARANG {bad} was rejected silently"
        );
    }
}

#[test]
fn ra2_polar_custom_increment_in_range_is_accepted_however_small() {
    let mut app = app();
    app.polar_custom_input = "0.000002".into();
    let task = app.update(Message::SubmitPolarCustom);
    app.drive_headless_task(task).unwrap();
    assert_eq!(app.polar_increment_deg, 0.000002_f32);
    assert!(app.polar_mode);
}
