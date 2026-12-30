//! T6-L2 MVIEW options and VPORTS configurations, driven token by token through
//! the command driver. The geometry is AutoCAD's, read from the viewports AutoCAD
//! stores for each option (headless AutoCAD 2027, 200 x 100 windows): centres, sizes,
//! ids and status.
use super::t6l2_layout_tests::{app_with_units, history, layout, layout_viewports};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::Viewport;

fn feed(app: &mut OpenCADStudio, tokens: &[&str]) {
    for token in tokens {
        let task = if token.is_empty() {
            app.feed_command(StepInput::Enter)
        } else {
            app.feed_active_cmd(token)
        };
        app.drive_headless_task(task).unwrap();
    }
}

/// Starts a command by name and types `tokens` into it.
fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

/// Makes `name` a new paper layout and the current one (LAYOUT N, LAYOUT S).
fn paper_layout(app: &mut OpenCADStudio, name: &str) {
    run(app, "LAYOUT", &["N", name]);
    run(app, "LAYOUT", &["S", name]);
}

fn active_prompt(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
}

fn active_viewports(app: &OpenCADStudio, name: &str) -> Vec<Viewport> {
    let scene = &app.tabs[app.active_tab].scene;
    layout_viewports(scene, name).into_iter().cloned().collect()
}

/// The viewports added after id `after`, in id order: the sheet is 1 and the
/// layout's own default viewport 2.
fn created_after(app: &OpenCADStudio, name: &str, after: i16) -> Vec<(f64, f64, f64, f64)> {
    let mut viewports: Vec<Viewport> = active_viewports(app, name)
        .into_iter()
        .filter(|vp| vp.id > after)
        .collect();
    viewports.sort_by_key(|vp| vp.id);
    viewports
        .iter()
        .map(|vp| (vp.center.x, vp.center.y, vp.width, vp.height))
        .collect()
}

/// The viewports a test created after a new layout's own (id 2).
fn created(app: &OpenCADStudio, name: &str) -> Vec<(f64, f64, f64, f64)> {
    created_after(app, name, 2)
}

/// The viewport the test drew with MVIEW: the first after the layout's own.
fn drawn(app: &OpenCADStudio, name: &str) -> Viewport {
    active_viewports(app, name)
        .into_iter()
        .find(|vp| vp.id == 3)
        .expect("the drawn viewport")
}

fn assert_geometry(actual: &[(f64, f64, f64, f64)], expected: &[(f64, f64, f64, f64)]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        for (x, y) in [(a.0, e.0), (a.1, e.1), (a.2, e.2), (a.3, e.3)] {
            assert!((x - y).abs() < 1e-6, "{actual:?} vs {expected:?}");
        }
    }
}

#[test]
fn the_mview_top_prompt_is_autocads() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2P");
    run(&mut app, "MVIEW", &[]);
    assert!(
        history(&app).contains(
            "MVIEW Specify corner of viewport or [ON/OFF/Fit/Shadeplot/Lock/NEw/NAmed/Object/Polygonal/Restore/LAyeroverride/laYer/2/3/4] <Fit>:"
        ),
        "{}",
        history(&app)
    );
}

#[test]
fn mview_two_horizontal_stacks_the_two_windows_in_autocads_order() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2A2H");
    run(&mut app, "MVIEW", &["2", "H", "0,0", "200,100"]);
    assert!(
        app.tabs[app.active_tab].active_cmd.is_none(),
        "the arrangement ends the command"
    );
    assert_geometry(
        &created(&app, "T6L2A2H"),
        &[(100.0, 25.0, 200.0, 50.0), (100.0, 75.0, 200.0, 50.0)],
    );
}

#[test]
fn mview_two_default_is_vertical_side_by_side() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2A2V");
    run(&mut app, "MVIEW", &["2", "", "0,0", "200,100"]);
    assert_geometry(
        &created(&app, "T6L2A2V"),
        &[(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)],
    );
}

#[test]
fn mview_three_and_four_arrangements_match_autocad() {
    let cases: &[(&str, &[&str], &[(f64, f64, f64, f64)])] = &[
        (
            "3 Above",
            &["3", "Above", "0,0", "200,100"],
            &[
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (100.0, 75.0, 200.0, 50.0),
            ],
        ),
        (
            "3 Left",
            &["3", "L", "0,0", "200,100"],
            &[
                (150.0, 75.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (50.0, 50.0, 100.0, 100.0),
            ],
        ),
        (
            "3 default",
            &["3", "", "0,0", "200,100"],
            &[
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 50.0, 100.0, 100.0),
            ],
        ),
        (
            "4",
            &["4", "0,0", "200,100"],
            &[
                (150.0, 75.0, 100.0, 50.0),
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
            ],
        ),
    ];
    for (index, (label, tokens, expected)) in cases.iter().enumerate() {
        let mut app = app_with_units(4);
        let name = format!("T6L2M{index}");
        paper_layout(&mut app, &name);
        run(&mut app, "MVIEW", tokens);
        assert_geometry(&created(&app, &name), expected);
        assert!(
            app.tabs[app.active_tab].active_cmd.is_none(),
            "{label}: the command ends"
        );
    }
}

#[test]
fn vports_keywords_create_each_standard_configuration_and_never_erase_the_layouts_viewports() {
    let cases: &[(&str, &[(f64, f64, f64, f64)])] = &[
        ("SINGLE", &[(100.0, 50.0, 200.0, 100.0)]),
        (
            "2H",
            &[(100.0, 25.0, 200.0, 50.0), (100.0, 75.0, 200.0, 50.0)],
        ),
        (
            "2V",
            &[(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)],
        ),
        (
            "3R",
            &[
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 50.0, 100.0, 100.0),
            ],
        ),
        (
            "3L",
            &[
                (150.0, 75.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (50.0, 50.0, 100.0, 100.0),
            ],
        ),
        (
            "3A",
            &[
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
                (100.0, 75.0, 200.0, 50.0),
            ],
        ),
        (
            "3B",
            &[
                (150.0, 75.0, 100.0, 50.0),
                (50.0, 75.0, 100.0, 50.0),
                (100.0, 25.0, 200.0, 50.0),
            ],
        ),
        (
            "3H",
            &[
                (100.0, 100.0 / 6.0, 200.0, 100.0 / 3.0),
                (100.0, 50.0, 200.0, 100.0 / 3.0),
                (100.0, 500.0 / 6.0, 200.0, 100.0 / 3.0),
            ],
        ),
        (
            "3V",
            &[
                (200.0 / 6.0, 50.0, 200.0 / 3.0, 100.0),
                (100.0, 50.0, 200.0 / 3.0, 100.0),
                (1000.0 / 6.0, 50.0, 200.0 / 3.0, 100.0),
            ],
        ),
        (
            "4",
            &[
                (150.0, 75.0, 100.0, 50.0),
                (50.0, 75.0, 100.0, 50.0),
                (50.0, 25.0, 100.0, 50.0),
                (150.0, 25.0, 100.0, 50.0),
            ],
        ),
    ];
    for (index, (keyword, expected)) in cases.iter().enumerate() {
        let mut app = app_with_units(4);
        let name = format!("T6L2V{index}");
        paper_layout(&mut app, &name);
        // A viewport that is already in the layout must survive the configuration.
        run(&mut app, "MVIEW", &["0,0", "50,50"]);
        let before = active_viewports(&app, &name).len();
        run(&mut app, &format!("VPORTS {keyword}"), &["0,0", "200,100"]);
        assert_eq!(
            active_viewports(&app, &name).len(),
            before + expected.len(),
            "{keyword}: the configuration is added, nothing is erased"
        );
        // The drawn viewport is id 3, so the configuration's viewports start at 4.
        assert_geometry(&created_after(&app, &name, 3), expected);
    }
}

#[test]
fn bare_vports_asks_for_the_configuration_then_the_window_or_fit() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2VB");
    run(&mut app, "-VPORTS", &[]);
    assert!(
        history(&app).contains("VPORTS Configuration [SIngle/2H/2V/3R/3L/3A/3B/3H/3V/4] <Single>:"),
        "{}",
        history(&app)
    );
    feed(&mut app, &["2V"]);
    assert_eq!(
        active_prompt(&app).as_deref(),
        Some("Specify first corner or [Fit/Layer] <Fit>:")
    );
    feed(&mut app, &["0,0", "200,100"]);
    assert_geometry(
        &created(&app, "T6L2VB"),
        &[(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)],
    );
}

#[test]
fn vports_fit_covers_the_printable_area_and_enter_takes_single() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2VF");
    run(&mut app, "-VPORTS", &[]);
    feed(&mut app, &[""]);
    assert_eq!(
        active_prompt(&app).as_deref(),
        Some("Specify first corner or [Fit/Layer] <Fit>:")
    );
    feed(&mut app, &[""]);
    let made = created(&app, "T6L2VF");
    assert_eq!(made.len(), 1, "Enter at the configuration takes Single");
    assert_geometry(&made, &[(148.5, 105.0, 297.0, 210.0)]);
}

#[test]
fn an_unknown_vports_configuration_is_refused_and_asked_again() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2VU");
    run(&mut app, "-VPORTS", &[]);
    feed(&mut app, &["7Z"]);
    assert!(
        history(&app).contains("VPORTS: use SIngle, 2H, 2V, 3R, 3L, 3A, 3B, 3H, 3V or 4."),
        "{}",
        history(&app)
    );
    assert!(
        active_prompt(&app).is_some(),
        "the configuration is asked again"
    );
    assert!(created(&app, "T6L2VU").is_empty());
}

#[test]
fn mview_on_and_off_change_only_the_viewports_picked() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2ON");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    run(&mut app, "MVIEW", &["OFF", "ALL", ""]);
    let sheet = active_viewports(&app, "T6L2ON")
        .into_iter()
        .find(|vp| vp.id == 1)
        .unwrap();
    assert!(
        sheet.status.is_on,
        "the sheet viewport is not one of the picks"
    );
    assert!(
        !drawn(&app, "T6L2ON").status.is_on,
        "the picked viewport is off"
    );
    run(&mut app, "MVIEW", &["ON", "ALL", ""]);
    assert!(drawn(&app, "T6L2ON").status.is_on);
}

#[test]
fn mview_lock_sets_the_view_locking_of_the_picked_viewports() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2LK");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    run(&mut app, "MVIEW", &["L", "ON", "ALL", ""]);
    assert!(drawn(&app, "T6L2LK").status.locked);
    run(&mut app, "MVIEW", &["L", "OFF", "ALL", ""]);
    assert!(!drawn(&app, "T6L2LK").status.locked);
}

#[test]
fn mview_shadeplot_stores_autocads_shade_plot_codes() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2SP");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    // AutoCAD stores Wireframe as 1 and Hidden as 2 (group 170); As Displayed as 0.
    run(&mut app, "MVIEW", &["SHADEPLOT", "H", "ALL", ""]);
    let mode = |app: &OpenCADStudio| drawn(app, "T6L2SP").shade_plot_mode;
    assert_eq!(mode(&app), 2);
    run(&mut app, "MVIEW", &["SHADEPLOT", "W", "ALL", ""]);
    assert_eq!(mode(&app), 1);
    run(&mut app, "MVIEW", &["SHADEPLOT", "", "ALL", ""]);
    assert_eq!(mode(&app), 0, "Enter takes As Displayed");
}

#[test]
fn mview_options_not_available_yet_are_refused_and_change_nothing() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2NA");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    let before = active_viewports(&app, "T6L2NA").len();
    run(&mut app, "MVIEW", &["RESTORE"]);
    assert!(
        history(&app).contains("MVIEW: this option is not available yet."),
        "{}",
        history(&app)
    );
    run(&mut app, "MVIEW", &["LAYER"]);
    assert_eq!(active_viewports(&app, "T6L2NA").len(), before);
}

#[test]
fn mview_arrangement_and_flags_survive_a_dxf_round_trip() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2RT");
    run(&mut app, "MVIEW", &["3", "R", "0,0", "200,100"]);
    run(&mut app, "MVIEW", &["SHADEPLOT", "H", "ALL", ""]);
    run(&mut app, "MVIEW", &["OFF", "ALL", ""]);
    let i = app.active_tab;
    let path = crate::test_temp::TempPath::new("t6l2-mview-roundtrip.dxf");
    crate::io::save(&app.tabs[i].scene.document, &path).expect("DXF written");
    let reloaded = crate::io::load_file(&path).expect("DXF read");
    let _ = std::fs::remove_file(&path);
    let block = layout(&app.tabs[i].scene, "T6L2RT").block_record;
    let mut stored: Vec<Viewport> = reloaded
        .entities()
        .filter_map(|entity| match entity {
            codec::EntityType::Viewport(vp) if vp.common.owner_handle == block && vp.id > 2 => {
                Some(vp.clone())
            }
            _ => None,
        })
        .collect();
    stored.sort_by_key(|vp| vp.id);
    assert_eq!(
        stored.len(),
        3,
        "the three arrangement viewports are in the file"
    );
    for vp in &stored {
        assert_eq!(vp.shade_plot_mode, 2, "Hidden survives");
        assert!(!vp.status.is_on, "off survives");
    }
    assert_geometry(
        &stored
            .iter()
            .map(|vp| (vp.center.x, vp.center.y, vp.width, vp.height))
            .collect::<Vec<_>>(),
        &[
            (50.0, 75.0, 100.0, 50.0),
            (50.0, 25.0, 100.0, 50.0),
            (150.0, 50.0, 100.0, 100.0),
        ],
    );
}
