//! Viewport scale: one lock-checked setter behind ZOOM nXP, the status-bar
//! scale list, Properties (Standard and Custom scale) and the sync pill.

#[cfg(test)]
use crate::app::test_outcome::{refused, succeeds};
use super::{Message, OpenCADStudio};
use crate::scene::{Scene, ViewportScaleRefusal};
use codec::entities::{Line, Viewport};
use codec::types::{Handle, Vector3};
use codec::EntityType;

/// A paper layout "Sheet" with one 100 x 70 paper-unit viewport, scale 1:2
/// (view height 35), made active.
fn sheet_app() -> (OpenCADStudio, Handle) {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    let mut scene = Scene::new();
    scene.document.add_layout("Sheet").unwrap();
    scene.set_current_layout("Sheet".into());
    let mut viewport = Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(50.0, 35.0, 0.0);
    viewport.width = 100.0;
    viewport.height = 70.0;
    viewport.view_height = 35.0;
    viewport.custom_scale = 0.5;
    viewport.view_direction = Vector3::UNIT_Z;
    viewport.status.is_on = true;
    let handle = scene.add_entity(EntityType::Viewport(viewport));
    scene.active_viewport = Some(handle);
    let i = app.active_tab;
    app.tabs[i].scene = scene;
    (app, handle)
}

fn viewport(app: &OpenCADStudio, handle: Handle) -> Viewport {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Viewport(vp)) => vp.clone(),
        _ => panic!("the viewport is still there"),
    }
}

fn lock(app: &mut OpenCADStudio, handle: Handle) {
    let i = app.active_tab;
    if let Some(EntityType::Viewport(vp)) = app.tabs[i].scene.document.get_entity_mut(handle) {
        vp.status.locked = true;
    }
}

fn last_error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn history_has(app: &OpenCADStudio, text: &str) -> bool {
    app.command_line
        .history
        .iter()
        .any(|entry| entry.text.contains(text))
}

fn last_info(app: &OpenCADStudio) -> String {
    app.command_line
        .history
        .iter()
        .rev()
        .map(|entry| entry.text.clone())
        .find(|text| !text.trim().is_empty())
        .unwrap_or_default()
}

fn sheet_view_distance(app: &OpenCADStudio) -> f32 {
    app.tabs[app.active_tab].scene.camera.borrow().distance
}

#[test]
fn zoom_nxp_in_an_active_viewport_sets_its_scale() {
    let (mut app, handle) = sheet_app();
    succeeds(&mut app, |a| a.run_command_line("ZOOM 2XP"));
    let vp = viewport(&app, handle);
    assert!(
        (vp.custom_scale - 2.0).abs() < 1e-12,
        "custom scale {}",
        vp.custom_scale
    );
    assert!(
        (vp.view_height - 35.0).abs() < 1e-9,
        "view height {}",
        vp.view_height
    );
    assert!(last_error(&app).is_empty(), "{}", last_error(&app));
}

#[test]
fn zoom_nxp_on_a_view_locked_viewport_is_refused_with_autocad_text() {
    let (mut app, handle) = sheet_app();
    lock(&mut app, handle);
    let before = viewport(&app, handle);
    let sheet_before = sheet_view_distance(&app);
    succeeds(&mut app, |a| a.run_command_line("ZOOM 2XP"));
    let after = viewport(&app, handle);
    assert_eq!(after.custom_scale, before.custom_scale);
    assert_eq!(after.view_height, before.view_height);
    assert!(
        history_has(&app, "Viewport is view-locked. Switching to Paper space."),
        "no view-lock message in the history"
    );
    // AutoCAD then scales the paper view by the same factor.
    assert!(
        (sheet_view_distance(&app) - sheet_before / 2.0).abs() < 1e-3 * sheet_before,
        "paper view {sheet_before} -> {}",
        sheet_view_distance(&app)
    );
}

#[test]
fn zoom_nxp_with_no_viewport_active_scales_the_paper_view_silently() {
    let (mut app, handle) = sheet_app();
    app.tabs[app.active_tab].scene.active_viewport = None;
    let before = viewport(&app, handle);
    let sheet_before = sheet_view_distance(&app);
    succeeds(&mut app, |a| a.run_command_line("ZOOM 2XP"));
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
    assert!((sheet_view_distance(&app) - sheet_before / 2.0).abs() < 1e-3 * sheet_before);
    assert!(last_error(&app).is_empty(), "{}", last_error(&app));
    assert!(
        !last_info(&app).contains("view-locked"),
        "{}",
        last_info(&app)
    );
}

#[test]
fn status_bar_scale_without_a_viewport_says_how_to_get_one() {
    let (mut app, handle) = sheet_app();
    app.tabs[app.active_tab].scene.active_viewport = None;
    app.tabs[app.active_tab].scene.selected.clear();
    let before = viewport(&app, handle);
    let _ = app.update(Message::SetViewportScale("1:10".into()));
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
    assert!(
        last_error(&app).contains("enter a viewport first"),
        "{}",
        last_error(&app)
    );
}

#[test]
fn status_bar_scale_on_a_locked_viewport_is_refused() {
    let (mut app, handle) = sheet_app();
    lock(&mut app, handle);
    let before = viewport(&app, handle);
    let _ = app.update(Message::SetViewportScale("1:10".into()));
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
    assert_eq!(viewport(&app, handle).view_height, before.view_height);
    assert_eq!(last_error(&app), "Viewport is view-locked.");
}

#[test]
fn status_bar_scale_on_an_unlocked_viewport_links_the_named_scale() {
    let (mut app, handle) = sheet_app();
    let _ = app.update(Message::SetViewportScale("1:10".into()));
    let vp = viewport(&app, handle);
    assert!(
        (vp.custom_scale - 0.1).abs() < 1e-12,
        "custom scale {}",
        vp.custom_scale
    );
    assert!(last_error(&app).is_empty(), "{}", last_error(&app));
}

#[test]
fn the_scene_setters_refuse_a_locked_viewport_and_create_nothing() {
    let (mut app, handle) = sheet_app();
    lock(&mut app, handle);
    let before = viewport(&app, handle);
    let scene = &mut app.tabs[app.active_tab].scene;
    let scales_before = scene.document.objects.len();
    assert_eq!(
        scene.set_viewport_scale_named_for(handle, "1:50"),
        Err(ViewportScaleRefusal::Locked)
    );
    assert_eq!(
        scene.set_viewport_custom_scale(handle, 3.0),
        Err(ViewportScaleRefusal::Locked)
    );
    assert_eq!(
        scene.set_viewport_scale_factor(3.0),
        Err(ViewportScaleRefusal::Locked)
    );
    assert_eq!(
        scene.sync_viewport_annotation_scale(),
        Err(ViewportScaleRefusal::Locked)
    );
    assert_eq!(
        scene.document.objects.len(),
        scales_before,
        "no scale object is created"
    );
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
}

#[test]
fn the_scene_setters_report_no_viewport_and_invalid_factors() {
    let (mut app, handle) = sheet_app();
    let scene = &mut app.tabs[app.active_tab].scene;
    scene.active_viewport = None;
    scene.selected.clear();
    assert_eq!(
        scene.set_viewport_scale_factor(2.0),
        Err(ViewportScaleRefusal::NoViewport)
    );
    scene.active_viewport = Some(handle);
    assert_eq!(
        scene.set_viewport_scale_factor(0.0),
        Err(ViewportScaleRefusal::InvalidScale)
    );
    assert_eq!(
        scene.set_viewport_custom_scale(handle, f64::NAN),
        Err(ViewportScaleRefusal::InvalidScale)
    );
    assert!((viewport(&app, handle).custom_scale - 0.5).abs() < 1e-12);
}

#[test]
fn properties_custom_scale_on_a_locked_viewport_changes_nothing() {
    let (mut app, handle) = sheet_app();
    lock(&mut app, handle);
    let before = viewport(&app, handle);
    let i = app.active_tab;
    app.apply_custom_viewport_scale(i, &[handle], "3");
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
    assert_eq!(viewport(&app, handle).view_height, before.view_height);
    assert_eq!(last_error(&app), "Viewport is view-locked.");
}

#[test]
fn properties_custom_scale_on_an_unlocked_viewport_sets_it() {
    let (mut app, handle) = sheet_app();
    let i = app.active_tab;
    app.apply_custom_viewport_scale(i, &[handle], "4");
    let vp = viewport(&app, handle);
    assert!(
        (vp.custom_scale - 4.0).abs() < 1e-12,
        "custom scale {}",
        vp.custom_scale
    );
    assert!((vp.view_height - 70.0 / 4.0).abs() < 1e-12);
    assert!(last_error(&app).is_empty(), "{}", last_error(&app));
}

#[test]
fn properties_custom_scale_rejects_a_value_that_is_not_a_positive_number() {
    let (mut app, handle) = sheet_app();
    let i = app.active_tab;
    app.apply_custom_viewport_scale(i, &[handle], "-2");
    assert!((viewport(&app, handle).custom_scale - 0.5).abs() < 1e-12);
    assert!(
        last_error(&app).contains("greater than zero"),
        "{}",
        last_error(&app)
    );
}

#[test]
fn properties_standard_scale_on_a_locked_viewport_changes_nothing() {
    let (mut app, handle) = sheet_app();
    lock(&mut app, handle);
    let before = viewport(&app, handle);
    let i = app.active_tab;
    app.set_viewports_scale(i, &[handle], |scene, vp| {
        scene.set_viewport_scale_named_for(vp, "1:10").map(|_| ())
    });
    assert_eq!(viewport(&app, handle).custom_scale, before.custom_scale);
    assert_eq!(last_error(&app), "Viewport is view-locked.");
}

#[test]
fn a_mixed_selection_changes_only_the_unlocked_viewports() {
    let (mut app, locked) = sheet_app();
    lock(&mut app, locked);
    let free = {
        let scene = &mut app.tabs[app.active_tab].scene;
        let mut vp = Viewport::new();
        vp.id = 3;
        vp.width = 50.0;
        vp.height = 40.0;
        vp.view_height = 20.0;
        vp.custom_scale = 0.5;
        scene.add_entity(EntityType::Viewport(vp))
    };
    let i = app.active_tab;
    app.apply_custom_viewport_scale(i, &[locked, free], "2");
    assert!((viewport(&app, locked).custom_scale - 0.5).abs() < 1e-12);
    assert!((viewport(&app, free).custom_scale - 2.0).abs() < 1e-12);
    assert_eq!(last_error(&app), "Viewport is view-locked.");
}

#[test]
fn auto_fit_keeps_the_exact_ratio_beyond_the_old_thousand_cap() {
    let (mut app, handle) = sheet_app();
    let scene = &mut app.tabs[app.active_tab].scene;
    scene.set_current_layout("Model".into());
    scene.add_entity(EntityType::Line(Line::from_points(
        Vector3::ZERO,
        Vector3::new(0.01, 0.0, 0.0),
    )));
    scene.set_current_layout("Sheet".into());
    scene.auto_fit_viewport(handle);
    let vp = viewport(&app, handle);
    // 100 paper units wide, content 0.01 wide with a 1.1 margin.
    let expected = 100.0 / (0.01 * 1.1);
    assert!(vp.custom_scale > 1000.0, "scale {}", vp.custom_scale);
    assert!(
        (vp.custom_scale - expected).abs() < 1e-6 * expected,
        "scale {}",
        vp.custom_scale
    );
}

#[test]
fn annotation_sysvars_are_set_through_setvar_and_refused_when_out_of_range() {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    succeeds(&mut app, |a| a.dispatch_command("SETVAR ANNOAUTOSCALE 3"));
    assert_eq!(app.annotation_auto_scale, 3, "{}", recent_history(&app));
    refused(&mut app, "ANNOAUTOSCALE: enter an integer from -4 through 4.", |a| a.dispatch_command("SETVAR ANNOAUTOSCALE 9"));
    assert_eq!(app.annotation_auto_scale, 3);
    assert!(
        last_error(&app).contains("-4 through 4"),
        "{}",
        last_error(&app)
    );
    succeeds(&mut app, |a| a.dispatch_command("SETVAR SELECTIONANNODISPLAY 0"));
    assert!(!app.selection_anno_display, "{}", recent_history(&app));
    refused(&mut app, "SELECTIONANNODISPLAY: enter 0 or 1.", |a| a.dispatch_command("SETVAR SELECTIONANNODISPLAY 2"));
    assert!(!app.selection_anno_display);
    assert!(last_error(&app).contains("0 or 1"), "{}", last_error(&app));
    succeeds(&mut app, |a| a.dispatch_command("SETVAR SELECTIONANNODISPLAY 1"));
    assert!(app.selection_anno_display);
}

fn recent_history(app: &OpenCADStudio) -> String {
    let n = app.command_line.history.len();
    app.command_line.history[n.saturating_sub(6)..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// A model-space TEXT with two scale representations, 1:1 (displayed) and 1:2,
/// selected in a scene that has SELECTIONANNODISPLAY on.
fn annotative_text_scene(display: bool) -> (Scene, codec::Handle) {
    use crate::scene::annotative;
    let mut scene = Scene::new();
    let mut text = codec::entities::Text::new();
    text.value = "A".into();
    text.height = 10.0;
    let handle = scene.add_entity(EntityType::Text(text));
    let displayed = scene.scale_handle_ensuring("1:1").expect("1:1 scale");
    let other = scene.scale_handle_ensuring("1:2").expect("1:2 scale");
    assert!(annotative::create_annotation_context(
        &mut scene.document,
        handle,
        displayed
    ));
    assert!(annotative::create_annotation_context(
        &mut scene.document,
        handle,
        other
    ));
    scene.selected.insert(handle);
    scene.selection_anno_display = display;
    (scene, handle)
}

#[test]
fn selection_anno_display_draws_the_other_scale_dimmed_and_only_for_selected_objects() {
    let (mut scene, handle) = annotative_text_scene(true);
    let before = scene.document.entities().count();
    let wires = scene.annotative_alternate_wires();
    assert!(!wires.is_empty(), "the 1:2 representation is drawn");
    for wire in &wires {
        assert!(
            wire.color[3] < 1.0 && wire.color[3] > 0.0,
            "dimmed alpha {}",
            wire.color[3]
        );
    }
    assert_eq!(
        scene.document.entities().count(),
        before,
        "nothing is added to the drawing"
    );
    scene.selected.clear();
    assert!(
        scene.annotative_alternate_wires().is_empty(),
        "an unselected object shows nothing"
    );
    scene.selected.insert(handle);
    scene.selection_anno_display = false;
    assert!(
        scene.annotative_alternate_wires().is_empty(),
        "SELECTIONANNODISPLAY 0 shows nothing"
    );
}

/// Model-space annotative TEXT with only the displayed 1:1 representation.
fn annotative_text_at_1_1(layer: &str) -> (Scene, codec::Handle) {
    use crate::scene::annotative;
    let mut scene = Scene::new();
    let mut text = codec::entities::Text::new();
    text.value = "A".into();
    text.height = 10.0;
    text.common.layer = layer.into();
    let handle = scene.add_entity(EntityType::Text(text));
    let displayed = scene.scale_handle_ensuring("1:1").expect("1:1 scale");
    assert!(annotative::create_annotation_context(
        &mut scene.document,
        handle,
        displayed
    ));
    (scene, handle)
}

fn scale_names(app: &OpenCADStudio, handle: codec::Handle) -> Vec<String> {
    crate::scene::annotative::object_scale_memberships(
        &app.tabs[app.active_tab].scene.document,
        handle,
    )
    .into_iter()
    .map(|(name, _)| name)
    .collect()
}

#[test]
fn setvar_cannoscale_adds_the_new_scale_by_annotation_auto_scale_and_layer_state() {
    use crate::scene::annotative;
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    // A text on an unlocked layer: mode 4 adds the new scale to it.
    let (scene, text) = annotative_text_at_1_1("0");
    let i = app.active_tab;
    app.tabs[i].scene = scene;
    app.annotation_auto_scale = 4;
    succeeds(&mut app, |a| a.dispatch_command("SETVAR CANNOSCALE 1:2"));
    assert!(
        scale_names(&app, text).iter().any(|n| n == "1:2"),
        "{:?}",
        scale_names(&app, text)
    );
    // Mode 0 adds nothing on the next change.
    app.annotation_auto_scale = 0;
    succeeds(&mut app, |a| a.dispatch_command("SETVAR CANNOSCALE 1:5"));
    assert!(
        !scale_names(&app, text).iter().any(|n| n == "1:5"),
        "{:?}",
        scale_names(&app, text)
    );
    // Mode 1 skips an object on a layer that is off.
    let mut off = codec::tables::Layer::new("OFFLAYER");
    off.handle = app.tabs[i].scene.document.allocate_handle();
    off.flags.off = true;
    app.tabs[i].scene.document.layers.add(off).unwrap();
    let object = {
        let scene = &mut app.tabs[i].scene;
        let mut text = codec::entities::Text::new();
        text.value = "B".into();
        text.height = 10.0;
        text.common.layer = "OFFLAYER".into();
        let handle = scene.add_entity(EntityType::Text(text));
        let displayed = scene.scale_handle_ensuring("1:2").expect("1:2 scale");
        assert!(annotative::create_annotation_context(
            &mut scene.document,
            handle,
            displayed
        ));
        handle
    };
    app.annotation_auto_scale = 1;
    succeeds(&mut app, |a| a.dispatch_command("SETVAR CANNOSCALE 1:10"));
    assert!(
        !scale_names(&app, object).iter().any(|n| n == "1:10"),
        "an off layer is skipped by mode 1: {:?}",
        scale_names(&app, object)
    );
}
