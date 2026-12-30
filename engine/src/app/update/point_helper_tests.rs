//! F2-B: FROM base + offset and coordinate filters, through the owners a
//! person, a script or the pointer reaches: the command line, DYN, the
//! `feed_active_cmd` token path and viewport messages.
use super::{Message, OpenCADStudio};
use codec::EntityType;
use glam::{dvec3, DVec3};

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app
}

fn send(app: &mut OpenCADStudio, message: Message) {
    let task = app.update(message);
    app.drive_headless_task(task).unwrap();
}

/// Typed line through the command line, as a person types it.
fn submit(app: &mut OpenCADStudio, text: &str) {
    send(app, Message::CommandInput(text.into()));
    send(app, Message::CommandSubmit);
}

/// One token through the script/control feeder.
fn token(app: &mut OpenCADStudio, text: &str) {
    let task = app.feed_active_cmd(text);
    app.drive_headless_task(task).unwrap();
}

fn line_started(app: &mut OpenCADStudio, start: &str) {
    let task = app.dispatch_command("LINE");
    app.drive_headless_task(task).unwrap();
    token(app, start);
    assert!(app.tabs[0].active_cmd.is_some(), "LINE did not take {start}");
}

fn active_name(app: &OpenCADStudio) -> String {
    app.tabs[0]
        .active_cmd
        .as_ref()
        .map(|c| c.name().to_string())
        .unwrap_or_default()
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[0]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
        .unwrap_or_default()
}

fn lines(app: &OpenCADStudio) -> Vec<(DVec3, DVec3)> {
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
        .collect()
}

fn rotated_ucs() -> codec::tables::Ucs {
    let mut ucs = codec::tables::Ucs::new("F2B");
    ucs.origin = codec::types::Vector3::new(100., 200., 7.);
    ucs.x_axis = codec::types::Vector3::new(0., 1., 0.);
    ucs.y_axis = codec::types::Vector3::new(-1., 0., 0.);
    ucs
}

fn ready_view(app: &mut OpenCADStudio) {
    app.tabs[0].scene.selection.borrow_mut().view.vp_size = (800., 600.);
}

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

#[test]
fn f2b_from_base_plus_offset_is_one_point_for_line_dyn_on_and_off() {
    for dyn_on in [false, true] {
        let mut app = app();
        app.dyn_input = dyn_on;
        app.sync_dyn_fields();
        line_started(&mut app, "10,10");
        submit(&mut app, "FROM");
        assert_eq!(active_name(&app), "FROM", "dyn {dyn_on}: FROM did not start");
        assert!(
            prompt(&app).contains("Base point"),
            "dyn {dyn_on}: base prompt {:?}",
            prompt(&app)
        );
        submit(&mut app, "20,0");
        assert!(
            prompt(&app).contains("<Offset>"),
            "dyn {dyn_on}: offset prompt {:?}",
            prompt(&app)
        );
        submit(&mut app, "@5,5");
        assert_eq!(
            lines(&app),
            vec![(dvec3(10., 10., 0.), dvec3(25., 5., 0.))],
            "dyn {dyn_on}: FROM did not give (25,5)"
        );
        assert_eq!(active_name(&app), "LINE", "dyn {dyn_on}: LINE did not resume");
        assert_eq!(
            app.accepted_snaps().len(),
            2,
            "dyn {dyn_on}: FROM's own points leaked into LINE's accepted points"
        );
    }
}

#[test]
fn f2b_from_offset_is_relative_to_the_active_ucs() {
    let mut app = app();
    app.tabs[0].active_ucs = Some(rotated_ucs());
    line_started(&mut app, "10,10");
    submit(&mut app, "FROM");
    submit(&mut app, "20,0");
    submit(&mut app, "@5,5");
    let xf = app.tabs[0].ucs_xform();
    let (start, end) = lines(&app)[0];
    assert!(xf.to_ucs(start).abs_diff_eq(dvec3(10., 10., 0.), 1e-9));
    assert!(
        xf.to_ucs(end).abs_diff_eq(dvec3(25., 5., 0.), 1e-9),
        "offset was not UCS-relative: {:?}",
        xf.to_ucs(end)
    );
}

#[test]
fn f2b_from_polar_offset_through_control_tokens_is_one_point() {
    let mut app = app();
    line_started(&mut app, "10,10");
    token(&mut app, "FROM");
    token(&mut app, "20,0");
    token(&mut app, "@10<0");
    assert_eq!(lines(&app), vec![(dvec3(10., 10., 0.), dvec3(30., 0., 0.))]);
    assert_eq!(active_name(&app), "LINE");
}

#[test]
fn f2b_escape_inside_from_returns_to_the_same_line_step() {
    let mut app = app();
    line_started(&mut app, "10,10");
    let line_prompt = prompt(&app);
    let before = app.accepted_snaps().len();
    submit(&mut app, "FROM");
    submit(&mut app, "20,0");
    send(&mut app, Message::CommandEscape);
    assert_eq!(active_name(&app), "LINE", "Esc cancelled LINE as well");
    assert_eq!(prompt(&app), line_prompt, "Esc did not return to LINE's prompt");
    assert_eq!(
        app.accepted_snaps().len(),
        before,
        "the abandoned base point stayed in LINE's accepted points"
    );
    submit(&mut app, "@5,5");
    assert_eq!(
        lines(&app),
        vec![(dvec3(10., 10., 0.), dvec3(15., 15., 0.))],
        "Esc left LINE's last point at the abandoned base"
    );
}

#[test]
fn f2b_invalid_offset_stays_editable_and_commits_nothing() {
    let mut app = app();
    line_started(&mut app, "10,10");
    submit(&mut app, "FROM");
    submit(&mut app, "20,0");
    for bad in ["@abc", "#1,2", "@1,2,3,4"] {
        submit(&mut app, bad);
        assert!(app.command_line.last_error.is_some(), "{bad}: no error shown");
        // The command line upper-cases typed letters; the text must still be
        // there to correct.
        assert!(
            app.command_line.input.eq_ignore_ascii_case(bad),
            "{bad}: text was not kept editable: {:?}",
            app.command_line.input
        );
        assert_eq!(active_name(&app), "FROM", "{bad}: FROM ended on bad input");
        assert!(lines(&app).is_empty(), "{bad}: committed a point");
    }
    submit(&mut app, "@5,5");
    assert_eq!(lines(&app), vec![(dvec3(10., 10., 0.), dvec3(25., 5., 0.))]);
}

#[test]
fn f2b_pointer_pick_at_offset_is_the_final_point() {
    let mut app = app();
    ready_view(&mut app);
    app.snapper.snap_enabled = false;
    app.dyn_input = false;
    app.sync_dyn_fields();
    line_started(&mut app, "10,10");
    submit(&mut app, "FROM");
    let base = screen_of(&app, dvec3(20., 0., 0.));
    send(&mut app, Message::ViewportMove(base));
    send(&mut app, Message::ViewportLeftPress);
    send(&mut app, Message::ViewportLeftRelease);
    assert!(
        prompt(&app).contains("<Offset>"),
        "pointer base did not advance FROM: {:?}",
        prompt(&app)
    );
    let far = screen_of(&app, dvec3(40., 30., 0.));
    send(&mut app, Message::ViewportMove(far));
    send(&mut app, Message::ViewportLeftPress);
    send(&mut app, Message::ViewportLeftRelease);
    // AutoCAD takes a picked point at <Offset> as the point itself.
    assert_eq!(active_name(&app), "LINE", "pointer pick at <Offset> did not finish FROM");
    let drawn = lines(&app);
    assert_eq!(drawn.len(), 1, "pick at <Offset> committed {} lines", drawn.len());
    let (start, end) = drawn[0];
    assert!(start.abs_diff_eq(dvec3(10., 10., 0.), 1e-9));
    assert!(
        end.abs_diff_eq(dvec3(40., 30., 0.), 1e-6),
        "pick at <Offset> gave {end:?}, not the picked point"
    );
}

#[test]
fn f2b_coordinate_filter_takes_x_then_yz_as_one_point() {
    for via_tokens in [false, true] {
        let mut app = app();
        line_started(&mut app, "0,0");
        if via_tokens {
            token(&mut app, ".X");
            token(&mut app, "7,99");
            assert!(prompt(&app).contains("need YZ"), "prompt {:?}", prompt(&app));
            token(&mut app, "3,4");
        } else {
            submit(&mut app, ".X");
            assert!(prompt(&app).contains("of"), "prompt {:?}", prompt(&app));
            submit(&mut app, "7,99");
            assert!(prompt(&app).contains("need YZ"), "prompt {:?}", prompt(&app));
            submit(&mut app, "3,4");
        }
        assert_eq!(
            lines(&app),
            vec![(dvec3(0., 0., 0.), dvec3(7., 3., 4.))],
            "via_tokens {via_tokens}"
        );
        assert_eq!(active_name(&app), "LINE");
    }
}

#[test]
fn f2b_coordinate_filter_components_are_ucs_components() {
    let mut app = app();
    app.tabs[0].active_ucs = Some(rotated_ucs());
    line_started(&mut app, "10,10");
    submit(&mut app, ".X");
    submit(&mut app, "7,99");
    submit(&mut app, "3,4");
    let xf = app.tabs[0].ucs_xform();
    let (_, end) = lines(&app)[0];
    assert!(
        xf.to_ucs(end).abs_diff_eq(dvec3(7., 3., 4.), 1e-9),
        "UCS components {:?}",
        xf.to_ucs(end)
    );
}

#[test]
fn f2b_filter_escape_cancels_only_the_filter_and_xy_takes_z() {
    let mut app = app();
    line_started(&mut app, "10,10");
    let line_prompt = prompt(&app);
    submit(&mut app, ".XY");
    submit(&mut app, "1,2");
    assert!(prompt(&app).contains("need Z"), "prompt {:?}", prompt(&app));
    send(&mut app, Message::CommandEscape);
    assert_eq!(active_name(&app), "LINE", "Esc cancelled LINE as well");
    assert_eq!(prompt(&app), line_prompt);
    assert!(lines(&app).is_empty(), "the cancelled filter committed");
    submit(&mut app, ".XY");
    submit(&mut app, "1,2");
    submit(&mut app, "0,0,9");
    assert_eq!(
        lines(&app),
        vec![(dvec3(10., 10., 0.), dvec3(1., 2., 9.))],
        "XY filter did not take Z"
    );
}

#[test]
fn f2b_from_offset_typed_in_dyn_fields_is_relative_to_the_base() {
    use crate::app::document::DynComponent;
    let mut app = app();
    app.dyn_input = true;
    app.sync_dyn_fields();
    line_started(&mut app, "10,10");
    submit(&mut app, "FROM");
    submit(&mut app, "20,0");
    assert!(prompt(&app).contains("<Offset>"), "prompt {:?}", prompt(&app));
    app.sync_dyn_fields();
    for field in app.tabs[0].dyn_fields.iter_mut() {
        field.buffer = Some(match field.component {
            DynComponent::X | DynComponent::Y => "5".into(),
            DynComponent::Distance => "7.0710678118654755".into(),
            DynComponent::Angle => "45".into(),
            _ => "0".into(),
        });
    }
    // An empty command line with DYN values committed is the DYN point pick.
    send(&mut app, Message::CommandSubmit);
    let (start, end) = lines(&app)[0];
    assert!(start.abs_diff_eq(dvec3(10., 10., 0.), 1e-9));
    assert!(
        end.abs_diff_eq(dvec3(25., 5., 0.), 1e-9),
        "DYN offset gave {end:?}, not base (20,0) + (5,5)"
    );
    assert_eq!(active_name(&app), "LINE");
}

// ── F2-B R1–R3: DYN at FROM's <Offset>, pick at <Offset>, DYN in filters ─────

type Dyn = crate::app::document::DynComponent;

/// One key of the DYN overlay: `TAB` moves to the next box, anything else is typed.
fn press(app: &mut OpenCADStudio, key: &str) {
    match key {
        "TAB" => send(app, Message::DynTabNext),
        text => send(app, Message::CommandAppendChar(text.into())),
    }
}

fn dyn_components(app: &OpenCADStudio) -> Vec<Dyn> {
    app.tabs[0].dyn_fields.iter().map(|field| field.component).collect()
}

/// LINE from (0,0) with DYN on, FROM taken, base typed as `#50,50`.
fn dyn_from_offset(app: &mut OpenCADStudio) {
    app.dyn_input = true;
    app.sync_dyn_fields();
    line_started(app, "0,0");
    submit(app, "FROM");
    submit(app, "#50,50");
    assert!(prompt(app).contains("<Offset>"), "prompt {:?}", prompt(app));
}

#[test]
fn f2b_r1_at_sign_at_from_offset_keeps_the_relative_polar_pair() {
    let mut app = app();
    dyn_from_offset(&mut app);
    assert!(
        matches!(dyn_components(&app).as_slice(), [Dyn::Distance, Dyn::Angle]),
        "after the base: {:?}",
        dyn_components(&app)
    );
    press(&mut app, "@");
    assert!(
        matches!(dyn_components(&app).as_slice(), [Dyn::Distance, Dyn::Angle]),
        "@ reshaped the offset fields to {:?}",
        dyn_components(&app)
    );
}

#[test]
fn f2b_r1_dyn_offset_keystrokes_complete_the_from_helper() {
    let sequences: [&[&str]; 5] = [
        &["5", "<", "0"],
        &["5", "TAB", "0"],
        &["@", "5", "<", "0"],
        &["@", "5", ",", "0"],
        &["5", ",", "0"],
    ];
    for keys in sequences {
        let mut app = app();
        dyn_from_offset(&mut app);
        for key in keys {
            press(&mut app, key);
        }
        send(&mut app, Message::CommandSubmit);
        assert_eq!(
            lines(&app),
            vec![(dvec3(0., 0., 0.), dvec3(55., 50., 0.))],
            "{keys:?} did not give base + (5,0)"
        );
        assert_eq!(active_name(&app), "LINE", "{keys:?} left FROM active");
    }
}

#[test]
fn f2b_r1_absolute_mark_at_from_offset_is_refused_and_keeps_the_distance() {
    let mut app = app();
    dyn_from_offset(&mut app);
    press(&mut app, "5");
    press(&mut app, "#");
    assert!(app.command_line.last_error.is_some(), "# at <Offset> was silent");
    assert_eq!(active_name(&app), "FROM");
    assert_eq!(app.tabs[0].dyn_fields[0].buffer.as_deref(), Some("5"));
    assert!(lines(&app).is_empty());
}

#[test]
fn f2b_r1_unresolvable_leftover_at_offset_reports_and_stays_editable() {
    let mut app = app();
    dyn_from_offset(&mut app);
    press(&mut app, "5");
    submit(&mut app, "@abc");
    assert!(app.command_line.last_error.is_some(), "leftover text gave no error");
    assert!(
        app.command_line.input.eq_ignore_ascii_case("@abc"),
        "leftover text was dropped: {:?}",
        app.command_line.input
    );
    assert_eq!(active_name(&app), "FROM");
    assert_eq!(app.tabs[0].dyn_fields[0].buffer.as_deref(), Some("5"));
    assert!(lines(&app).is_empty());
}

#[test]
fn f2b_r3_filter_dyn_fields_are_absolute_not_relative_to_the_last_point() {
    let mut app = app();
    app.dyn_input = true;
    app.sync_dyn_fields();
    line_started(&mut app, "10,10");
    submit(&mut app, ".X");
    assert!(
        matches!(dyn_components(&app).as_slice(), [Dyn::X, Dyn::Y, Dyn::Z]),
        "first stage was {:?}, not absolute X, Y, Z",
        dyn_components(&app)
    );
    submit(&mut app, "7,99");
    assert!(prompt(&app).contains("need YZ"), "prompt {:?}", prompt(&app));
    assert!(
        matches!(dyn_components(&app).as_slice(), [Dyn::Y, Dyn::Z]),
        "(need YZ) fields were {:?}, not absolute Y and Z",
        dyn_components(&app)
    );
    press(&mut app, "3");
    press(&mut app, "TAB");
    press(&mut app, "4");
    send(&mut app, Message::CommandSubmit);
    assert_eq!(
        lines(&app),
        vec![(dvec3(10., 10., 0.), dvec3(7., 3., 4.))],
        "DYN values were taken relative to the last point"
    );
    assert_eq!(active_name(&app), "LINE");
}
