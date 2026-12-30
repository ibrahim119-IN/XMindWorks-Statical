//! T6-L2 VPMAX / VPMIN, PSPACE, VPROTATEASSOC and viewport rotation, driven
//! through the command driver. Rotation expectations are AutoCAD's stored
//! data (headless AutoCAD 2027): a 30 degree ROTATE of a 100 x 80
//! viewport at (50, 40) about the origin leaves its centre at (23.30, 59.64)
//! with a 126.60 x 119.28 boundary (the bounding box of the turned rectangle),
//! turns the boundary whatever VPROTATEASSOC says, and turns the view (twist,
//! group 51) only when VPROTATEASSOC is 1.
use super::t6l2_layout_tests::{app_with_units, history, layout};
use super::OpenCADStudio;
use crate::command::StepInput;
use codec::entities::Viewport;
use codec::objects::ObjectType;
use codec::types::Handle;
use codec::{CadDocument, EntityType};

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

fn run(app: &mut OpenCADStudio, command: &str, tokens: &[&str]) {
    let task = app.dispatch_command(command);
    app.drive_headless_task(task).unwrap();
    feed(app, tokens);
}

fn paper_layout(app: &mut OpenCADStudio, name: &str) {
    run(app, "LAYOUT", &["N", name]);
    run(app, "LAYOUT", &["S", name]);
}

/// The viewport MVIEW drew (id 3: the layout's own default viewport is id 2).
fn drawn(app: &OpenCADStudio, name: &str) -> (Handle, Viewport) {
    let scene = &app.tabs[app.active_tab].scene;
    let block = layout(scene, name).block_record;
    scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.id == 3 && vp.common.owner_handle == block => {
                Some((vp.common.handle, vp.clone()))
            }
            _ => None,
        })
        .expect("the drawn viewport")
}

fn clip_of<'a>(document: &'a CadDocument, viewport: &Viewport) -> Option<&'a EntityType> {
    document.get_entity(viewport.clip_boundary_handle)
}

fn assert_close(actual: f64, expected: f64) {
    assert!((actual - expected).abs() < 1e-6, "{actual} != {expected}");
}

#[test]
fn vpmax_fills_the_drawing_area_and_vpmin_puts_the_viewport_back() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2VM");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    let (handle, _) = drawn(&app, "T6L2VM");

    // Selected, the drawn viewport is the one VPMAX maximizes.
    app.tabs[app.active_tab].scene.select_entity(handle, false);
    run(&mut app, "VPMAX", &[]);
    let scene = &app.tabs[app.active_tab].scene;
    assert_eq!(scene.maximized_viewport, Some(handle));
    assert_eq!(
        scene.active_viewport,
        Some(handle),
        "VPMAX works in the viewport"
    );
    let full = scene.viewport_screen_rect(handle, (800.0, 600.0)).unwrap();
    assert_eq!(
        (full.x, full.y, full.width, full.height),
        (0.0, 0.0, 800.0, 600.0)
    );
    let drawn_instances: Vec<_> = scene
        .active_viewports(
            800.0,
            600.0,
            codec::entities::ViewportRenderMode::Wireframe2D,
        )
        .into_iter()
        .map(|instance| {
            (
                instance.handle,
                instance.screen_rect.width,
                instance.screen_rect.height,
            )
        })
        .collect();
    assert_eq!(
        drawn_instances,
        vec![(handle, 800.0, 600.0)],
        "only the maximized viewport is drawn"
    );

    run(&mut app, "VPMIN", &[]);
    let scene = &app.tabs[app.active_tab].scene;
    assert_eq!(scene.maximized_viewport, None);
    assert_eq!(
        scene.active_viewport,
        Some(handle),
        "VPMIN restores the size and keeps the viewport"
    );
    let restored = scene.viewport_screen_rect(handle, (800.0, 600.0)).unwrap();
    assert!(
        restored.width < 800.0,
        "back on its place on the sheet: {restored:?}"
    );
}

#[test]
fn vpmax_in_model_space_is_refused() {
    let mut app = app_with_units(4);
    run(&mut app, "VPMAX", &[]);
    assert!(
        history(&app).contains("VPMAX: switch to a paper space layout first."),
        "{}",
        history(&app)
    );
    assert_eq!(app.tabs[app.active_tab].scene.maximized_viewport, None);
}

#[test]
fn pspace_leaves_a_maximized_viewport() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2PM");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    run(&mut app, "VPMAX", &[]);
    assert!(app.tabs[app.active_tab].scene.maximized_viewport.is_some());
    run(&mut app, "PSPACE", &[]);
    assert_eq!(app.tabs[app.active_tab].scene.maximized_viewport, None);
}

#[test]
fn vprotateassoc_is_one_by_default_and_set_by_setvar() {
    let mut app = app_with_units(4);
    assert!(app.vp_rotate_assoc, "AutoCAD's default is 1");
    let task = app.run_command_line("SETVAR VPROTATEASSOC");
    app.drive_headless_task(task).unwrap();
    let shown = history(&app);
    assert!(
        shown.contains("VPROTATEASSOC = 1") || shown.contains("VPROTATEASSOC <1>"),
        "{shown}"
    );
    let task = app.run_command_line("SETVAR VPROTATEASSOC 0");
    app.drive_headless_task(task).unwrap();
    assert!(!app.vp_rotate_assoc);
    let task = app.run_command_line("SETVAR LAYOUTCREATEVIEWPORT 0");
    app.drive_headless_task(task).unwrap();
    assert!(!app.layout_create_viewport);
}

/// ROTATE of a viewport: 30 degrees about the origin, with the given flag.
fn rotate_viewport(vp_rotate_assoc: bool) -> OpenCADStudio {
    let mut app = app_with_units(4);
    app.vp_rotate_assoc = vp_rotate_assoc;
    paper_layout(&mut app, "T6L2RV");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    run(&mut app, "ROTATE", &["ALL", "", "0,0", "30"]);
    app
}

#[test]
fn rotating_a_viewport_turns_its_boundary_and_with_vprotateassoc_its_view() {
    let app = rotate_viewport(true);
    let i = app.active_tab;
    let (handle, vp) = drawn(&app, "T6L2RV");
    let document = &app.tabs[i].scene.document;
    let block = layout(&app.tabs[i].scene, "T6L2RV").block_record;

    // AutoCAD's stored centre and bounding box for this rotation.
    assert_close(vp.center.x, 23.301_270_189_221_93);
    assert_close(vp.center.y, 59.641_016_151_377_54);
    assert_close(vp.width, 126.602_540_378_443_86);
    assert_close(vp.height, 119.282_032_302_755_09);
    assert!(
        vp.status.non_rectangular_clipping,
        "the turned boundary is a clip"
    );
    assert_close(vp.twist_angle, 30f64.to_radians());

    let Some(EntityType::LwPolyline(clip)) = clip_of(document, &vp) else {
        panic!("the boundary is a polygon");
    };
    assert!(clip.is_closed);
    assert_eq!(clip.vertices.len(), 4);
    assert_eq!(
        clip.common.owner_handle, block,
        "the boundary is in the layout"
    );
    assert!(
        clip.common.reactors.contains(&handle),
        "the boundary is linked to its viewport"
    );
    let xs: Vec<f64> = clip.vertices.iter().map(|v| v.location.x).collect();
    let ys: Vec<f64> = clip.vertices.iter().map(|v| v.location.y).collect();
    let width =
        xs.iter().cloned().fold(f64::MIN, f64::max) - xs.iter().cloned().fold(f64::MAX, f64::min);
    let height =
        ys.iter().cloned().fold(f64::MIN, f64::max) - ys.iter().cloned().fold(f64::MAX, f64::min);
    assert_close(width, vp.width);
    assert_close(height, vp.height);
}

#[test]
fn rotating_a_viewport_with_vprotateassoc_off_turns_the_boundary_but_not_the_view() {
    let app = rotate_viewport(false);
    let (_, vp) = drawn(&app, "T6L2RV");
    assert_close(vp.center.x, 23.301_270_189_221_93);
    assert_close(vp.width, 126.602_540_378_443_86);
    assert!(vp.status.non_rectangular_clipping);
    assert_close(vp.twist_angle, 0.0);
}

#[test]
fn a_rotated_viewport_survives_a_dxf_round_trip() {
    let app = rotate_viewport(true);
    let i = app.active_tab;
    let (_, vp) = drawn(&app, "T6L2RV");
    let block = layout(&app.tabs[i].scene, "T6L2RV").block_record;
    let path = crate::test_temp::TempPath::new("t6l2-vp-rotate-roundtrip.dxf");
    crate::io::save(&app.tabs[i].scene.document, &path).expect("DXF written");
    let reloaded = crate::io::load_file(&path).expect("DXF read");
    let _ = std::fs::remove_file(&path);

    let stored = reloaded
        .entities()
        .find_map(|entity| match entity {
            EntityType::Viewport(stored)
                if stored.id == 3 && stored.common.owner_handle == block =>
            {
                Some(stored.clone())
            }
            _ => None,
        })
        .expect("the viewport is in the file");
    assert_close(stored.center.x, vp.center.x);
    assert_close(stored.width, vp.width);
    assert_close(stored.twist_angle, 30f64.to_radians());
    assert!(stored.status.non_rectangular_clipping);
    assert!(matches!(
        clip_of(&reloaded, &stored),
        Some(EntityType::LwPolyline(_))
    ));
}

#[test]
fn a_layout_switch_leaves_the_maximized_state() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6L2VS");
    run(&mut app, "MVIEW", &["0,0", "100,80"]);
    run(&mut app, "VPMAX", &[]);
    assert!(app.tabs[app.active_tab].scene.maximized_viewport.is_some());
    paper_layout(&mut app, "T6L2VT");
    assert_eq!(app.tabs[app.active_tab].scene.maximized_viewport, None);
}

#[test]
fn a_rotated_viewport_survives_a_dwg_round_trip() {
    // DWG keeps no viewport ids and renumbers handles, so the layout is found by name
    // and the drawn viewport by its turned centre (the ALL selection turned the default one too).
    let app = rotate_viewport(true);
    let i = app.active_tab;
    let path = crate::test_temp::TempPath::new("t6l2-vp-rotate-roundtrip.dwg");
    crate::io::save(&app.tabs[i].scene.document, &path).expect("DWG written");
    let reloaded = crate::io::load_file(&path).expect("DWG read");
    let _ = std::fs::remove_file(&path);
    let block = reloaded
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == "T6L2RV" => Some(layout.block_record),
            _ => None,
        })
        .expect("the layout is in the file");
    let stored = reloaded
        .entities()
        .find_map(|entity| match entity {
            EntityType::Viewport(stored)
                if stored.common.owner_handle == block
                    && stored.status.non_rectangular_clipping
                    && (stored.center.x - 23.301_270_189_221_93).abs() < 1e-6 =>
            {
                Some(stored.clone())
            }
            _ => None,
        })
        .expect("the rotated viewport is in the file");
    assert_close(stored.width, 126.602_540_378_443_86);
    assert_close(stored.twist_angle, 30f64.to_radians());
    assert!(matches!(
        clip_of(&reloaded, &stored),
        Some(EntityType::LwPolyline(_))
    ));
}
