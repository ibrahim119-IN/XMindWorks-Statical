//! Object-snap pipeline through the real pointer and key messages: the marker the
//! user sees is the point a click accepts (S1), and the aperture and Tab cycling
//! behave as the snap engine reports them (S3).
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{refused, succeeds};
use crate::app::PasteFocus;
use crate::snap::SnapType;
use codec::{
    entities::{
        Arc as ArcEnt, Circle as CircleEnt, Line as LineEnt, Point as PointEnt, Text as TextEnt,
    },
    types::Vector3,
    EntityType,
};
use glam::DVec3;
use iced::{Point, Rectangle, Size};

const VP: (f32, f32) = (800.0, 600.0);

/// A fresh drawing with `entities`, fitted to the view, and every snap aid
/// except the test's own mode set turned off.
fn app_with(entities: Vec<EntityType>) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.selection.borrow_mut().view.vp_size = VP;
    for entity in entities {
        app.tabs[i].scene.add_entity(entity);
    }
    succeeds(&mut app, |a| a.run_command_line("ZOOM EXTENTS"));
    app.snapper.snap_enabled = true;
    // The geometry below was laid out for a 15 px aperture. The default is now
    // AutoCAD's 10 px, which the APERTURE tests check on a fresh app instead.
    app.snapper.osnap_radius_px = 15.0;
    app.snapper.grid_snap_on = false;
    app.snapper.otrack_enabled = false;
    app.ortho_mode = false;
    app.polar_mode = false;
    app
}

fn line(a: [f64; 3], b: [f64; 3]) -> EntityType {
    let mut line = LineEnt::default();
    line.start = Vector3::new(a[0], a[1], a[2]);
    line.end = Vector3::new(b[0], b[1], b[2]);
    EntityType::Line(line)
}

fn arc(center: [f64; 3], radius: f64, start: f64, end: f64) -> EntityType {
    let mut arc = ArcEnt::default();
    arc.center = Vector3::new(center[0], center[1], center[2]);
    arc.radius = radius;
    arc.start_angle = start;
    arc.end_angle = end;
    EntityType::Arc(arc)
}

/// The canvas pixel of a model point through the live camera.
fn pixel(app: &OpenCADStudio, world: DVec3) -> Point {
    let i = app.active_tab;
    let cam = app.tabs[i].scene.camera.borrow();
    let at = cam
        .project(world, Rectangle::with_size(Size::new(VP.0, VP.1)))
        .expect("point is in view");
    Point::new(at.x, at.y)
}

fn move_to(app: &mut OpenCADStudio, at: Point) {
    let _ = app.update(Message::ViewportMove(at));
}

/// Move the pointer over a model point.
fn point_at(app: &mut OpenCADStudio, world: DVec3) {
    let at = pixel(app, world);
    move_to(app, at);
}

/// Tab as the canvas receives it: the key probe resolves to "no text field has
/// focus", so the shortcut runs. (The probe itself needs a rendered widget tree.)
fn press_tab(app: &mut OpenCADStudio) {
    let _ = app.update(Message::ShortcutFocusResolved {
        key: "TAB".into(),
        focus: PasteFocus::None,
    });
}

fn click(app: &mut OpenCADStudio) {
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

/// Point the cursor at `target`, then check the marker and the preview agree with
/// each other, and that the click commits exactly that point.
fn marker_commits(app: &mut OpenCADStudio, target: DVec3, expected: SnapType) {
    marker_commits_from(app, target, target, expected);
}

/// Point the cursor at `cursor`, a little off `target`, and check the snap found `target`:
/// the marker and the preview agree with each other, and the click commits that point.
fn marker_commits_from(app: &mut OpenCADStudio, cursor: DVec3, target: DVec3, expected: SnapType) {
    let i = app.active_tab;
    point_at(app, cursor);
    let marker = app.tabs[i]
        .snap_result
        .unwrap_or_else(|| panic!("no snap marker at {target:?}"));
    assert_eq!(marker.snap_type, expected, "marker kind at {target:?}");
    assert!(
        (marker.world - target).length() < 1e-6,
        "marker {:?} is not the target {target:?}",
        marker.world
    );
    let preview = app.tabs[i].last_cursor_world;
    click(app);
    let committed = app.last_point.expect("the click accepted no point");
    assert!(
        (committed - marker.world).length() < 1e-9,
        "click committed {committed:?}, but the marker showed {:?}",
        marker.world
    );
    assert!(
        (committed - preview).length() < 1e-9,
        "click committed {committed:?}, but the preview showed {preview:?}"
    );
}

/// A LINE whose first point is a free click at `start`.
fn line_started_at(app: &mut OpenCADStudio, start: DVec3) {
    succeeds(app, |a| a.run_command_line("LINE"));
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "LINE did not start");
    point_at(app, start);
    click(app);
    // The pixel is quantized, so the accepted point is only near `start`.
    let first = app.last_point.expect("the first point was not accepted");
    assert!((first - start).length() < 0.5, "first point {first:?}");
}

fn finish_snap_indexes(app: &mut OpenCADStudio, sources: &[crate::scene::resident::ResidentWires]) {
    use crate::scene::pick::interaction_index::InteractionIndex;
    use std::sync::Arc;

    while let Some((tab_id, epoch, source)) = app.active_interaction_index {
        let wires = sources
            .iter()
            .find(|wires| Arc::as_ptr(wires.ordinary_arc()) as usize == source)
            .expect("the pointer queued a resident source");
        let index = Arc::new(InteractionIndex::build_set(wires));
        index.prepare_screen();
        let _ = app.update(Message::InteractionIndexReady {
            tab_id,
            epoch,
            source,
            wires: Arc::downgrade(wires.ordinary_arc()),
            index,
            build_ms: 0.0,
        });
    }
}

fn large_snap_drawing() -> OpenCADStudio {
    let mut app = app_with(vec![
        line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0]),
        line([0.0, -40.0, 0.0], [60.0, 40.0, 0.0]),
    ]);
    let entities = (1..4_000)
        .map(|k| {
            line(
                [k as f64 * 50.0, 0.0, 0.0],
                [k as f64 * 50.0 + 20.0, 0.0, 0.0],
            )
        })
        .collect();
    app.tabs[app.active_tab].scene.add_entities(entities);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app
}

fn move_all_snap_entities(app: &mut OpenCADStudio) {
    let handles: Vec<_> = app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Line(_)))
        .map(|entity| format!("{:X}", entity.common().handle.value()))
        .collect();
    assert!(handles.len() >= 4_000);
    let result = control(
        app,
        serde_json::json!({
            "op": "entities_transform", "action": "move", "handles": handles,
            "vector": [0.0, 20.0, 0.0]
        }),
    );
    assert_eq!(result["ok"], true, "{result}");
}

#[test]
fn s1_u4b_command_move_queues_an_index_after_an_edit_beyond_the_overlay() {
    use crate::scene::pick::interaction_index::InteractionCandidates;

    let mut app = large_snap_drawing();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(30.0, 0.0, 0.0));
    assert!(app.active_interaction_index.is_some());
    let before = app.tabs[i].scene.hit_test_wires();
    finish_snap_indexes(&mut app, &[before.clone()]);
    let _ = app.update(Message::CommandEscape);
    move_all_snap_entities(&mut app);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    let target = DVec3::new(30.0, 20.0, 0.0);
    point_at(&mut app, target);
    assert!(app.tabs[i].active_cmd.is_some());
    assert!(
        app.active_interaction_index.is_some(),
        "a move queues the replacement without dwell"
    );
    let wires = app.tabs[i].scene.hit_test_wires();
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let (view, eye) = {
        let camera = app.tabs[i].scene.camera.borrow();
        (camera.view_proj_rte(bounds), camera.eye())
    };
    assert!(
        !app.tabs[i]
            .scene
            .interaction_candidates_near(
                before,
                target,
                view,
                eye,
                bounds,
                app.snapper.osnap_radius_px,
            )
            .is_indexed(),
        "an old source never uses its previous epoch's index"
    );
    assert!(
        !app.tabs[i]
            .scene
            .interaction_candidates_near(
                wires.clone(),
                target,
                view,
                eye,
                bounds,
                app.snapper.osnap_radius_px,
            )
            .is_indexed(),
        "the changed source cannot use the stale base beyond the overlay limit"
    );
    let active = app.active_interaction_index;
    point_at(&mut app, target);
    assert_eq!(app.active_interaction_index, active);
    assert!(app.queued_interaction_indices.is_empty());
    finish_snap_indexes(&mut app, &[wires.clone()]);
    point_at(&mut app, target);
    assert!(app.active_interaction_index.is_none());
    assert!(app.queued_interaction_indices.is_empty());
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let (view, eye) = {
        let camera = app.tabs[i].scene.camera.borrow();
        (camera.view_proj_rte(bounds), camera.eye())
    };
    let candidates = app.tabs[i].scene.interaction_candidates_near(
        wires.clone(),
        target,
        view,
        eye,
        bounds,
        app.snapper.osnap_radius_px,
    );
    assert!(candidates.is_indexed());
    let oracle = app
        .snapper
        .snap(
            target,
            pixel(&app, target),
            &InteractionCandidates::all(wires),
            view,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        )
        .unwrap();
    let hit = app.tabs[i].snap_result.unwrap();
    assert_eq!((hit.world, hit.snap_type), (oracle.world, oracle.snap_type));
}

#[test]
fn s1_u4b_tab_cycle_leaves_a_snap_path_build_for_the_task_owner() {
    use iced::futures::StreamExt;

    let (mut app, _) = endpoint_over_crossing();
    let i = app.active_tab;
    let at = app.tabs[i]
        .scene
        .selection
        .borrow()
        .input
        .last_move_pos
        .unwrap();
    let lines = (1..4_000)
        .map(|k| {
            line(
                [k as f64 * 50.0, 0.0, 0.0],
                [k as f64 * 50.0 + 20.0, 0.0, 0.0],
            )
        })
        .collect();
    app.tabs[i].scene.add_entities(lines);
    let _ = app.on_viewport_move_at(at, false);
    assert!(app.active_interaction_index.is_none());
    assert_eq!(app.queued_interaction_indices.len(), 1);
    let task = app.update(Message::ShortcutFocusResolved {
        key: "TAB".into(),
        focus: PasteFocus::None,
    });
    assert!(app.snap_cycle.is_some_and(|cycle| cycle.len > 1));
    assert!(
        app.active_interaction_index.is_some(),
        "the update owner starts the queued build"
    );
    assert!(app.queued_interaction_indices.is_empty());
    let active = app.active_interaction_index;
    move_to(&mut app, at);
    assert_eq!(app.active_interaction_index, active);
    assert!(app.queued_interaction_indices.is_empty());
    let mut stream = iced_runtime::task::into_stream(task).expect("Tab returns the build task");
    let ready = iced::futures::executor::block_on(async {
        while let Some(action) = stream.next().await {
            if let iced_runtime::Action::Output(message @ Message::InteractionIndexReady { .. }) =
                action
            {
                return message;
            }
        }
        panic!("the queued build never completed")
    });
    let _ = app.update(ready);
    move_to(&mut app, at);
    assert!(app.active_interaction_index.is_none());
    assert!(app.queued_interaction_indices.is_empty());
    let wires = app.tabs[i].scene.hit_test_wires();
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let camera = app.tabs[i].scene.camera.borrow();
    assert!(app.tabs[i]
        .scene
        .interaction_candidates_near(
            wires,
            DVec3::ZERO,
            camera.view_proj_rte(bounds),
            camera.eye(),
            bounds,
            app.snapper.osnap_radius_px,
        )
        .is_indexed());
}

#[test]
fn s1_u4b_paper_move_indexes_the_sheet_and_viewport_after_large_edits() {
    let mut app = large_snap_drawing();
    let i = app.active_tab;
    app.tabs[i].scene.document.add_layout("Snap").unwrap();
    app.tabs[i].scene.set_current_layout("Snap".into());
    let mut viewport = codec::entities::Viewport::new();
    viewport.id = 2;
    viewport.center = Vector3::new(50.0, 50.0, 0.0);
    viewport.width = 100.0;
    viewport.height = 100.0;
    viewport.view_height = 100.0;
    viewport.custom_scale = 1.0;
    viewport.view_direction = Vector3::UNIT_Z;
    viewport.status.is_on = true;
    let viewport = app.tabs[i].scene.add_entity(EntityType::Viewport(viewport));
    let paper_lines = (0..4_000)
        .map(|k| {
            line(
                [k as f64 * 50.0, -40.0, 0.0],
                [k as f64 * 50.0 + 20.0, -40.0, 0.0],
            )
        })
        .collect();
    app.tabs[i].scene.add_entities(paper_lines);
    let frame = app.tabs[i].scene.viewport_frame(viewport).unwrap();
    let paper = frame.model_to_paper(DVec3::new(30.0, 0.0, 0.0));
    app.tabs[i].scene.camera.borrow_mut().target = paper;
    let point = pixel(&app, paper);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    move_to(&mut app, point);
    let sheet = app.tabs[i].scene.hit_test_wires();
    let model = app.tabs[i]
        .scene
        .model_wires_for_viewport_arc(viewport, VP.1);
    assert!(app.active_interaction_index.is_some());
    assert!(
        !app.queued_interaction_indices.is_empty(),
        "both sheet and model are scheduled"
    );
    finish_snap_indexes(&mut app, &[sheet, model]);
    let _ = app.update(Message::CommandEscape);
    move_all_snap_entities(&mut app);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    let model_point = DVec3::new(30.0, 20.0, 0.0);
    let paper = frame.model_to_paper(model_point);
    let point = pixel(&app, paper);
    move_to(&mut app, point);
    let sheet = app.tabs[i].scene.hit_test_wires();
    let model = app.tabs[i]
        .scene
        .model_wires_for_viewport_arc(viewport, VP.1);
    finish_snap_indexes(&mut app, &[sheet.clone(), model.clone()]);
    move_to(&mut app, point);
    let hit = app.tabs[i]
        .snap_result
        .expect("snap through the paper viewport");
    assert_eq!(hit.viewport, Some(viewport));
    let (camera, rect) = app.tabs[i]
        .scene
        .viewport_edit_frame_for(viewport, VP)
        .unwrap();
    let bounds = Rectangle::with_size(Size::new(rect.width, rect.height));
    let view = camera.view_proj_rte(bounds);
    let eye = camera.eye();
    let candidates = app.tabs[i].scene.interaction_candidates_near(
        model.clone(),
        model_point,
        view,
        eye,
        bounds,
        app.snapper.osnap_radius_px,
    );
    assert!(candidates.is_indexed());
    let oracle = app
        .snapper
        .snap(
            model_point,
            Point::new(point.x - rect.x, point.y - rect.y),
            &crate::scene::pick::interaction_index::InteractionCandidates::all(model),
            view,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        )
        .unwrap();
    assert_eq!(hit.snap_type, oracle.snap_type);
    assert_eq!(hit.model_point, Some(oracle.world));
    let camera = app.tabs[i].scene.camera.borrow();
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    assert!(app.tabs[i]
        .scene
        .interaction_candidates_near(
            sheet,
            paper,
            camera.view_proj_rte(bounds),
            camera.eye(),
            bounds,
            app.snapper.osnap_radius_px
        )
        .is_indexed());
}

#[test]
fn s1_u4b_paper_small_edit_keeps_the_sheet_all_candidates_results() {
    use crate::scene::pick::interaction_index::InteractionCandidates;

    let mut app = large_snap_drawing();
    let i = app.active_tab;
    app.tabs[i].scene.document.add_layout("Snap").unwrap();
    for object in app.tabs[i].scene.document.objects.values_mut() {
        if let codec::objects::ObjectType::Layout(layout) = object {
            if layout.name == "Snap" {
                layout.plot_margin_left = f64::from(app.snapper.osnap_radius_px);
            }
        }
    }
    app.tabs[i].scene.set_current_layout("Snap".into());
    app.tabs[i].scene.ensure_sheet_viewport("Snap");
    let lines = (0..4_000)
        .map(|k| {
            line(
                [k as f64 * 50.0, -40.0, 0.0],
                [k as f64 * 50.0 + 20.0, -40.0, 0.0],
            )
        })
        .collect();
    let handles = app.tabs[i].scene.add_entities(lines);
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::ZERO);
    let sheet = app.tabs[i].scene.hit_test_wires();
    finish_snap_indexes(&mut app, &[sheet]);
    let _ = app.update(Message::CommandEscape);
    let sheet_viewport = app.tabs[i].scene.current_layout_sheet_viewport_handle();
    assert!(sheet_viewport.is_valid());
    let result = control(
        &mut app,
        serde_json::json!({
            "op": "entities_transform", "action": "move",
            "handles": [format!("{:X}", handles[0].value()), format!("{:X}", sheet_viewport.value())],
            "vector": [0.0, 20.0, 0.0]
        }),
    );
    assert_eq!(result["ok"], true, "{result}");
    let sheet = app.tabs[i].scene.hit_test_wires();
    let guide = sheet
        .iter()
        .find(|wire| wire.source_name() == "paper_printable_area")
        .expect("the sheet includes its printable guide")
        .point_world(0, 0.0);
    // The sheet viewport has no wire of its own; its moved corner is where its
    // border would snap if it came back as a candidate.
    let border = match app.tabs[i].scene.document.get_entity(sheet_viewport) {
        Some(codec::EntityType::Viewport(viewport)) => DVec3::new(
            viewport.center.x - viewport.width / 2.0,
            viewport.center.y - viewport.height / 2.0,
            0.0,
        ),
        _ => panic!("the sheet viewport is a viewport"),
    };
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Nearest]
        .into_iter()
        .collect();
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    for indexed in [false, true] {
        if indexed {
            finish_snap_indexes(&mut app, &[sheet.clone()]);
        }
        for target in [guide, border] {
            app.tabs[i].scene.camera.borrow_mut().target = target;
            point_at(&mut app, target);
            let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
            let camera = app.tabs[i].scene.camera.borrow();
            let (view, eye) = (camera.view_proj_rte(bounds), camera.eye());
            let candidates = app.tabs[i].scene.interaction_candidates_near(
                sheet.clone(),
                target,
                view,
                eye,
                bounds,
                app.snapper.osnap_radius_px,
            );
            assert_eq!(candidates.is_indexed(), indexed);
            let oracle = app.snapper.snap(
                target,
                pixel(&app, target),
                &InteractionCandidates::all(sheet.clone()),
                view,
                eye,
                bounds,
                DVec3::ZERO,
                (DVec3::X, DVec3::Y, DVec3::Z),
                None,
            );
            assert_eq!(
                app.tabs[i]
                    .snap_result
                    .map(|hit| (hit.world, hit.snap_type)),
                oracle.map(|hit| (hit.world, hit.snap_type))
            );
        }
    }
}

#[test]
fn s1_u4b_otrack_acquisition_and_ray_crossing_use_one_candidate_pass_per_move() {
    let mut app = app_with(vec![
        line([0.0, 20.0, 0.0], [0.0, 60.0, 0.0]),
        line([50.0, 0.0, 0.0], [50.0, 40.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Intersection]
        .into_iter()
        .collect();
    app.snapper.otrack_enabled = true;
    line_started_at(&mut app, DVec3::new(-40.0, -40.0, 0.0));
    crate::snap::SNAP_CANDIDATE_PASSES.with(|count| count.set(0));
    point_at(&mut app, DVec3::new(0.0, 20.0, 0.0));
    assert_eq!(
        app.tabs[app.active_tab].snap_result.unwrap().snap_type,
        SnapType::Endpoint
    );
    crate::snap::SNAP_CANDIDATE_PASSES.with(|count| assert_eq!(count.get(), 1));
    // The existing dwell threshold is elapsed explicitly; no wall-clock assertion.
    app.snapper.dwell_since = Some(
        iced::time::Instant::now()
            - std::time::Duration::from_millis(u64::from(app.snapper.acquire_dwell_ms)),
    );
    crate::snap::SNAP_CANDIDATE_PASSES.with(|count| count.set(0));
    point_at(&mut app, DVec3::new(50.0, 20.5, 0.0));
    crate::snap::SNAP_CANDIDATE_PASSES.with(|count| assert_eq!(count.get(), 1));
    assert_eq!(
        app.snapper.tracking_points,
        vec![DVec3::new(0.0, 20.0, 0.0)]
    );
    let hit = app.tabs[app.active_tab].snap_result.unwrap();
    assert_eq!(hit.snap_type, SnapType::Intersection);
    // Horizontal tracking through (0,20) crosses x=50 at (50,20).
    assert_eq!(hit.world, DVec3::new(50.0, 20.0, 0.0));
    assert_eq!(
        hit.tooltip.map(|tip| tip.text()).as_deref(),
        Some("Endpoint: < 0°, Intersection")
    );
}

#[test]
fn s1_u4b_large_hot_grip_reference_snap_matches_the_linear_oracle() {
    let mut app = large_snap_drawing();
    // As in grip_mode_tests, the UCS icon must not take the origin grip's press.
    app.show_ucs_icon = false;
    // Zero disables the existing grip object limit for this large hot set.
    app.grip_object_limit = 0;
    let i = app.active_tab;
    let handles: Vec<_> = app.tabs[i]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Line(_)))
        .map(|entity| entity.common().handle)
        .collect();
    for (n, &handle) in handles.iter().enumerate() {
        app.tabs[i].scene.select_entity(handle, n == 0);
        app.tabs[i].hot_grips.insert((handle, 0));
    }
    app.refresh_selected_grips();
    point_at(&mut app, DVec3::ZERO);
    click(&mut app);
    assert!(app.tabs[i].active_grip.is_some());
    let target = DVec3::new(30.0, 0.0, 0.0);
    point_at(&mut app, target);
    let hit = app.tabs[i]
        .snap_result
        .expect("the frozen endpoint is offered");
    let examined = crate::snap::SNAP_LAST_CANDIDATE_COUNT.with(|count| count.get());
    assert!(examined < app.grip_reference_wires.len());
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let (view, eye) = {
        let camera = app.tabs[i].scene.camera.borrow();
        (camera.view_proj_rte(bounds), camera.eye())
    };
    let oracle = app
        .snapper
        .snap(
            target,
            pixel(&app, target),
            app.grip_reference_wires.wires.as_ref(),
            view,
            eye,
            bounds,
            DVec3::ZERO,
            (DVec3::X, DVec3::Y, DVec3::Z),
            None,
        )
        .unwrap();
    assert_eq!((hit.world, hit.snap_type), (oracle.world, oracle.snap_type));
    let candidates = crate::scene::Scene::interaction_candidates_with_index(
        crate::scene::resident::ResidentWires::new(app.grip_reference_wires.wires.clone()),
        &app.grip_reference_wires.index,
        target,
        view,
        eye,
        bounds,
        app.snapper.osnap_radius_px,
    );
    assert!(candidates.is_indexed());
    assert!(candidates.len() < app.grip_reference_wires.len());
}

// ── S1: the marker is the point a click accepts ──────────────────────────────

#[test]
fn s1_endpoint_marker_is_the_committed_point() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    line_started_at(&mut app, DVec3::new(30.0, 25.0, 0.0));
    marker_commits(&mut app, DVec3::new(30.0, 0.0, 0.0), SnapType::Endpoint);
}

#[test]
fn s1_arc_nearest_marker_is_the_committed_point() {
    let mut app = app_with(vec![arc([0.0, 0.0, 0.0], 20.0, 0.0, std::f64::consts::FRAC_PI_2)]);
    app.snapper.enabled = [SnapType::Nearest].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    // The cursor sits just outside the arc at 60 degrees; the nearest point on
    // the arc is the radial foot.
    let angle = std::f64::consts::PI / 3.0;
    let cursor = DVec3::new(angle.cos(), angle.sin(), 0.0) * 20.3;
    let foot = DVec3::new(angle.cos(), angle.sin(), 0.0) * 20.0;
    let i = app.active_tab;
    point_at(&mut app, cursor);
    let marker = app.tabs[i].snap_result.expect("nearest marker on the arc");
    assert_eq!(marker.snap_type, SnapType::Nearest);
    // The arc is stored in f32 parameters, so the foot is exact to about 1e-5.
    assert!((marker.world - foot).length() < 1e-5, "marker {:?}", marker.world);
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - marker.world).length() < 1e-9, "committed {committed:?}");
}

#[test]
fn s1_intersection_marker_is_the_committed_point() {
    let mut app = app_with(vec![
        line([-20.0, 0.0, 0.0], [20.0, 0.0, 0.0]),
        line([5.0, -20.0, 0.0], [5.0, 20.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Intersection].into_iter().collect();
    line_started_at(&mut app, DVec3::new(-15.0, 15.0, 0.0));
    marker_commits(&mut app, DVec3::new(5.0, 0.0, 0.0), SnapType::Intersection);
}

#[test]
fn s1_polar_tracked_point_commits_the_previewed_point() {
    let mut app = app_with(vec![line([100.0, 100.0, 0.0], [120.0, 100.0, 0.0])]);
    app.snapper.enabled.clear();
    app.polar_mode = true;
    app.polar_increment_deg = 90.0;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(5.0, 10.0, 0.0));
    let base = app.last_point.expect("base point");
    // Pull the cursor almost along the 0 degree polar ray from the base point.
    point_at(&mut app, base + DVec3::new(12.2, 0.3, 0.0));
    let preview = app.tabs[i].last_cursor_world;
    assert!((preview.y - base.y).abs() < 1e-9, "polar did not lock: {preview:?}");
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - preview).length() < 1e-9, "committed {committed:?}");
}

#[test]
fn s1_otrack_tracked_point_commits_the_previewed_point() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [20.0, 0.0, 0.0])]);
    app.snapper.enabled.clear();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(5.0, 10.0, 0.0));
    // Committing a point drops the tracking points, so the acquired point is
    // seeded after the first point: the origin, tracking along +X.
    app.snapper.tracking_points.push(DVec3::ZERO);
    app.snapper.tracking_dirs.push(vec![DVec3::X]);
    app.snapper.tracking_perp_dirs.push(Vec::new());
    point_at(&mut app, DVec3::new(17.0, 0.1, 0.0));
    let preview = app.tabs[i].last_cursor_world;
    assert!(preview.y.abs() < 1e-6, "OTRACK did not align to its ray: {preview:?}");
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - preview).length() < 1e-9, "committed {committed:?}");
}

#[test]
fn s1_parallel_marker_is_the_committed_point() {
    let mut app = app_with(vec![line([100.0, 100.0, 0.0], [120.0, 100.0, 0.0])]);
    app.snapper.enabled = [SnapType::Parallel].into_iter().collect();
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(0.0, 10.0, 0.0));
    // A parallel reference along +X, seeded after the first point because a
    // committed point drops it. Acquisition itself is time-based, not driven here.
    app.snapper.parallel_ref = Some((DVec3::X, DVec3::ZERO));
    let base = app.last_point.expect("base point");
    point_at(&mut app, base + DVec3::new(20.0, 0.3, 0.0));
    let marker = app.tabs[i].snap_result.expect("parallel marker");
    assert_eq!(marker.snap_type, SnapType::Parallel);
    // Locked onto the line through the base parallel to the reference.
    assert!((marker.world.y - base.y).abs() < 1e-9, "marker {:?}", marker.world);
    assert!((marker.world.x - (base.x + 20.0)).abs() < 0.5, "marker {:?}", marker.world);
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!(
        (committed - marker.world).length() < 1e-6,
        "the parallel marker showed {:?} but the click committed {committed:?}",
        marker.world
    );
}

// The remaining object-snap modes that can be shown as a marker: each one's marker is the point
// a click commits. The cursor starts a few tenths of a unit off the snapped point.

#[test]
fn s1_midpoint_marker_is_the_committed_point() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Midpoint].into_iter().collect();
    line_started_at(&mut app, DVec3::new(30.0, 25.0, 0.0));
    marker_commits_from(
        &mut app,
        DVec3::new(15.3, 0.3, 0.0),
        DVec3::new(15.0, 0.0, 0.0),
        SnapType::Midpoint,
    );
}

#[test]
fn s1_center_marker_is_the_committed_point() {
    let mut app = app_with(vec![circle([0.0, 0.0, 0.0], 20.0)]);
    app.snapper.enabled = [SnapType::Center].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    marker_commits_from(&mut app, DVec3::new(0.3, -0.2, 0.0), DVec3::ZERO, SnapType::Center);
}

#[test]
fn s1_quadrant_marker_is_the_committed_point() {
    let mut app = app_with(vec![circle([0.0, 0.0, 0.0], 20.0)]);
    app.snapper.enabled = [SnapType::Quadrant].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    marker_commits_from(
        &mut app,
        DVec3::new(0.3, 19.7, 0.0),
        DVec3::new(0.0, 20.0, 0.0),
        SnapType::Quadrant,
    );
}

// A single point or text has no extent, so the view would zoom to nothing; a reference line
// far from the target gives the view a scale. Only the mode under test is enabled.
fn reference_line() -> EntityType {
    line([-40.0, -40.0, 0.0], [60.0, -40.0, 0.0])
}

#[test]
fn s1_node_marker_is_the_committed_point() {
    let mut app = app_with(vec![point_entity([10.0, 10.0, 0.0]), reference_line()]);
    app.snapper.enabled = [SnapType::Node].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    marker_commits_from(
        &mut app,
        DVec3::new(10.2, 9.9, 0.0),
        DVec3::new(10.0, 10.0, 0.0),
        SnapType::Node,
    );
}

#[test]
fn s1_insertion_marker_is_the_committed_point() {
    let mut app = app_with(vec![text_at([10.0, 5.0, 0.0], "A"), reference_line()]);
    app.snapper.enabled = [SnapType::Insertion].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    marker_commits_from(
        &mut app,
        DVec3::new(10.2, 5.2, 0.0),
        DVec3::new(10.0, 5.0, 0.0),
        SnapType::Insertion,
    );
}

fn point_entity(location: [f64; 3]) -> EntityType {
    let mut point = PointEnt::default();
    point.location = Vector3::new(location[0], location[1], location[2]);
    EntityType::Point(point)
}

fn text_at(insertion: [f64; 3], value: &str) -> EntityType {
    let mut text = TextEnt::new();
    text.insertion_point = Vector3::new(insertion[0], insertion[1], insertion[2]);
    text.value = value.to_string();
    text.height = 2.5;
    EntityType::Text(text)
}

// ── S3: aperture and Tab cycling ─────────────────────────────────────────────

/// The aperture is a pixel setting: a target 10 px away is outside APERTURE 5 and
/// inside APERTURE 20.
#[test]
fn s3_aperture_setvar_controls_the_snap_radius() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [40.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    let i = app.active_tab;
    let end = pixel(&app, DVec3::new(40.0, 0.0, 0.0));
    let ten_px_away = Point::new(end.x - 10.0, end.y);

    succeeds(&mut app, |a| a.run_command_line("APERTURE 5"));
    assert_eq!(app.snapper.osnap_radius_px, 5.0, "APERTURE 5 was not applied");
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    move_to(&mut app, ten_px_away);
    assert!(
        app.tabs[i].snap_result.is_none(),
        "APERTURE 5 still snapped a target 10 px away"
    );

    // The aperture is typed between commands, so end the LINE first.
    let _ = app.update(Message::CommandEscape);
    succeeds(&mut app, |a| a.run_command_line("APERTURE 20"));
    assert_eq!(app.snapper.osnap_radius_px, 20.0, "APERTURE 20 was not applied");
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    move_to(&mut app, ten_px_away);
    let hit = app.tabs[i].snap_result.expect("APERTURE 20 must reach 10 px");
    assert_eq!(hit.snap_type, SnapType::Endpoint);
}

/// Two candidates inside the aperture: the endpoint at 2 px is the snap, the
/// crossing 12 px away is the next candidate. Tab moves the marker to the crossing
/// and a click commits the crossing it shows.
/// A LINE under way, with the pointer 2 px from a line's endpoint at the origin and
/// a crossing stroke 10 px above that endpoint, in the aperture too. Returns the
/// crossing point.
fn endpoint_over_crossing() -> (OpenCADStudio, DVec3) {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [0.0, 20.0, 0.0])]);
    let i = app.active_tab;
    // Measure the screen scale, then put a crossing stroke 10 px above the endpoint.
    let per_unit = (pixel(&app, DVec3::new(0.0, 1.0, 0.0)).y - pixel(&app, DVec3::ZERO).y).abs();
    let crossing = DVec3::new(0.0, 10.0 / per_unit as f64, 0.0);
    app.tabs[i].scene.add_entity(line([-3.0, crossing.y, 0.0], [3.0, crossing.y, 0.0]));
    app.snapper.enabled = [
        SnapType::Endpoint,
        SnapType::Intersection,
        SnapType::Midpoint,
        SnapType::Nearest,
    ]
    .into_iter()
    .collect();
    line_started_at(&mut app, DVec3::new(20.0, 20.0, 0.0));
    let end = pixel(&app, DVec3::ZERO);
    move_to(&mut app, Point::new(end.x, end.y + 2.0));
    let first = app.tabs[i].snap_result.expect("endpoint marker");
    assert_eq!(first.snap_type, SnapType::Endpoint);
    (app, crossing)
}

#[test]
fn s3_tab_cycles_the_snap_candidates_and_click_commits_the_shown_one() {
    let (mut app, crossing) = endpoint_over_crossing();
    let i = app.active_tab;

    press_tab(&mut app);
    let cycled = app.tabs[i].snap_result.expect("cycled marker");
    assert_eq!(cycled.snap_type, SnapType::Intersection, "Tab did not cycle to the crossing");
    assert!((cycled.world - crossing).length() < 1e-6, "marker {:?}", cycled.world);

    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!(
        (committed - cycled.world).length() < 1e-6,
        "click committed {committed:?} but the shown candidate was {:?}",
        cycled.world
    );
}

/// With a DYN value typed, Tab keeps its DYN meaning: it moves focus to the next
/// field and never cycles the snap candidate.
#[test]
fn s3_tab_keeps_dyn_meaning_while_a_dyn_field_holds_text() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [0.0, 20.0, 0.0])]);
    let i = app.active_tab;
    let per_unit = (pixel(&app, DVec3::new(0.0, 1.0, 0.0)).y - pixel(&app, DVec3::ZERO).y).abs();
    app.tabs[i].scene.add_entity(line(
        [-3.0, 10.0 / per_unit as f64, 0.0],
        [3.0, 10.0 / per_unit as f64, 0.0],
    ));
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Intersection].into_iter().collect();
    app.dyn_input = true;
    line_started_at(&mut app, DVec3::new(20.0, 20.0, 0.0));
    app.sync_dyn_fields();
    let _ = app.update(Message::CommandAppendChar("5".into()));
    let before = app.tabs[i].dyn_active;
    let end = pixel(&app, DVec3::ZERO);
    move_to(&mut app, Point::new(end.x, end.y + 2.0));
    press_tab(&mut app);
    assert_ne!(app.tabs[i].dyn_active, before, "Tab did not move the DYN field");
    let marker = app.tabs[i].snap_result.expect("marker kept");
    assert_eq!(marker.snap_type, SnapType::Endpoint, "Tab cycled the snap while DYN held focus");
}

/// One control request, as the client sends it (protocol and document fields filled in).
fn control(app: &mut OpenCADStudio, mut req: serde_json::Value) -> serde_json::Value {
    let state = app.control_state();
    req["protocol"] = serde_json::json!(1);
    req["document_id"] = state["document_id"].clone();
    req["revision"] = state["revision"].clone();
    req["client_id"] = serde_json::json!("test");
    req["request_id"] = serde_json::json!("gp-idle");
    app.control_request(req).0
}

/// With no command running, a pending client point shows the point it would answer
/// with. A LINE whose first click lands on the same pixel must commit that point.
/// The base of a LINE that has ended must not leak into that idle answer.
#[test]
fn s1_idle_pending_point_is_the_point_a_command_first_click_commits() {
    let mut app = app_with(vec![line([0.0, 10.0, 0.0], [40.0, 10.0, 0.0])]);
    app.snapper.enabled = [SnapType::Perpendicular].into_iter().collect();
    app.main_window = Some(iced::window::Id::unique());
    let i = app.active_tab;

    // A LINE leaves its last base behind once it has ended.
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    line_started_at(&mut app, DVec3::new(30.0, 0.0, 0.0));
    point_at(&mut app, DVec3::new(60.0, -5.0, 0.0));
    let _ = app.update(Message::CommandEscape);
    assert!(app.tabs[i].active_cmd.is_none(), "LINE did not end");

    let asked = control(
        &mut app,
        serde_json::json!({"op":"getpoint","prompt":"pick a point"}),
    );
    assert_eq!(asked["ok"], true, "{asked}");
    point_at(&mut app, DVec3::new(30.0, 10.3, 0.0));
    let idle_point = app.tabs[i].last_cursor_world;

    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(30.0, 10.3, 0.0));
    click(&mut app);
    let first = app.last_point.expect("first point accepted");
    assert!(
        (first - idle_point).length() < 1e-9,
        "the idle pick answered {idle_point:?}, but the first point committed {first:?}"
    );
}

/// A pointer move ends the Tab cycle: the candidates it stepped through belonged
/// to the old spot, so the next pointer position starts from its own best candidate.
#[test]
fn s3_moving_the_pointer_resets_the_tab_cycle() {
    let (mut app, _crossing) = endpoint_over_crossing();
    let i = app.active_tab;
    press_tab(&mut app);
    assert_eq!(
        app.tabs[i].snap_result.map(|hit| hit.snap_type),
        Some(SnapType::Intersection),
        "Tab must cycle before the reset is checked"
    );
    assert!(app.snap_cycle.is_some(), "the cycle was not recorded");

    // Far from every candidate: nothing to show, and no cycle left behind.
    point_at(&mut app, DVec3::new(20.0, 20.0, 0.0));
    assert!(app.snap_cycle.is_none(), "a moved pointer kept the Tab cycle");
    assert!(
        app.tabs[i].snap_result.is_none(),
        "the cycled candidate stayed on the marker after the pointer moved"
    );
}

/// The aperture is a user setting: it is saved with the drafting preferences and
/// restored on the next start, like PICKBOX.
#[test]
fn s3_aperture_round_trips_through_the_user_settings() {
    let mut app = app_with(Vec::new());
    succeeds(&mut app, |a| a.run_command_line("APERTURE 7"));
    assert_eq!(app.current_settings().aperture, 7, "APERTURE is not saved");

    let saved = app.current_settings();
    let mut restored = OpenCADStudio::new_for_test();
    assert_eq!(restored.snapper.osnap_radius_px, 10.0, "the default aperture is 10 px");
    restored.apply_settings(&saved);
    assert_eq!(restored.snapper.osnap_radius_px, 7.0, "APERTURE is not restored");
}

// ── F2-D: temporary tracking point and deferred perpendicular / tangent ──────

fn circle(center: [f64; 3], radius: f64) -> EntityType {
    let mut circle = CircleEnt::default();
    circle.center = Vector3::new(center[0], center[1], center[2]);
    circle.radius = radius;
    EntityType::Circle(circle)
}

/// Whether the drawing holds a LINE joining `a` and `b`, in either direction.
fn has_line(app: &OpenCADStudio, a: DVec3, b: DVec3, tolerance: f64) -> bool {
    app.tabs[app.active_tab].scene.document.entities().any(|entity| {
        let EntityType::Line(line) = entity else {
            return false;
        };
        let start = DVec3::new(line.start.x, line.start.y, line.start.z);
        let end = DVec3::new(line.end.x, line.end.y, line.end.z);
        ((start - a).length() < tolerance && (end - b).length() < tolerance)
            || ((start - b).length() < tolerance && (end - a).length() < tolerance)
    })
}

fn line_count(app: &OpenCADStudio) -> usize {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter(|entity| matches!(entity, EntityType::Line(_)))
        .count()
}

/// TT at a point prompt takes a temporary tracking point. With OTRACK off, the next
/// point aligns to its horizontal through it, and the click commits the aligned point.
/// Once that point is accepted, the temporary point is gone.
#[test]
fn d_temporary_tracking_point_aligns_the_next_point() {
    let mut app = app_with(vec![line([100.0, 100.0, 0.0], [120.0, 100.0, 0.0])]);
    app.snapper.enabled.clear();
    app.snapper.otrack_enabled = false;
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    type_and_submit(&mut app, "TT");
    type_and_submit(&mut app, "10,10");
    assert_eq!(
        app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
        Some("LINE"),
        "TT did not return to the LINE that asked for it"
    );

    point_at(&mut app, DVec3::new(30.0, 10.2, 0.0));
    let preview = app.tabs[i].last_cursor_world;
    assert!((preview.y - 10.0).abs() < 1e-6, "TT did not align the point: {preview:?}");
    click(&mut app);
    let first = app.last_point.expect("first point accepted");
    assert!((first.y - 10.0).abs() < 1e-6, "the first point is {first:?}");

    // The temporary point ended with that point: a point near its column is not aligned to it.
    point_at(&mut app, DVec3::new(10.2, 40.0, 0.0));
    let next = app.tabs[i].last_cursor_world;
    assert!(
        (next.x - 10.2).abs() < 0.1,
        "the temporary point outlived the point it aligned: {next:?}"
    );
}

/// Type `text` at the command line of the running command, then press Enter.
fn type_and_submit(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// A LINE whose first point is perpendicular to a line starts on that line, and the
/// segment is perpendicular to it: the second point fixes the start at its foot.
#[test]
fn d_line_first_point_perpendicular_to_a_line_is_deferred_to_the_second_point() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [40.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Perpendicular].into_iter().collect();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(20.0, 0.3, 0.0));
    let marker = app.tabs[i]
        .snap_result
        .expect("a perpendicular marker on the line's first point");
    assert_eq!(marker.snap_type, SnapType::Perpendicular);
    click(&mut app);

    // The preview shows the resolved segment: from the foot (30,0) to the cursor.
    point_at(&mut app, DVec3::new(30.0, 10.0, 0.0));
    let before = line_count(&app);
    let cursor = app.tabs[i].last_cursor_world;
    let preview = app.tabs[i]
        .active_cmd
        .as_mut()
        .expect("LINE is active")
        .on_preview_wires_with_tangent(cursor, None);
    let [start, end] = [preview[0].points[0], preview[0].points[1]];
    assert!(
        (DVec3::new(start[0] as f64, start[1] as f64, start[2] as f64) - DVec3::new(30.0, 0.0, 0.0))
            .length()
            < 1e-3,
        "the preview starts at {start:?}, not the foot (30,0)"
    );
    assert!(
        (DVec3::new(end[0] as f64, end[1] as f64, end[2] as f64) - cursor).length() < 1e-3,
        "the preview ends at {end:?}, not the cursor"
    );

    click(&mut app);
    assert_eq!(line_count(&app), before + 1, "the segment was not committed");
    // The second point is a pixel, so the segment is within a pixel (0.05 units) of (30,10).
    assert!(
        has_line(&app, DVec3::new(30.0, 0.0, 0.0), DVec3::new(30.0, 10.0, 0.0), 0.1),
        "the committed line is not the perpendicular from (30,0) to (30,10)"
    );
}

/// The foot of the second point on the first point's line must lie on that line. When
/// it does not, nothing is committed and the LINE asks again.
#[test]
fn d_deferred_perpendicular_with_no_foot_on_the_line_is_refused() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [40.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Perpendicular].into_iter().collect();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(20.0, 0.3, 0.0));
    click(&mut app);

    // The foot of (50,10) on the line is (50,0), which is past the segment's end.
    let before = line_count(&app);
    point_at(&mut app, DVec3::new(50.0, 10.0, 0.0));
    click(&mut app);
    assert_eq!(line_count(&app), before, "a segment with no start on the line was committed");
    assert!(app.tabs[i].active_cmd.is_some(), "the LINE ended on a refused point");
}

/// A first point perpendicular to a circle is on the circle, on the radius through
/// the second point: from (20,0) the start is the circle's point (5,0).
#[test]
fn d_line_first_point_perpendicular_to_a_circle_lies_on_the_radius() {
    let mut app = app_with(vec![circle([0.0, 0.0, 0.0], 5.0)]);
    app.snapper.enabled = [SnapType::Perpendicular].into_iter().collect();
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(5.0, 0.3, 0.0));
    click(&mut app);
    point_at(&mut app, DVec3::new(20.0, 0.0, 0.0));
    click(&mut app);
    assert!(
        has_line(&app, DVec3::new(5.0, 0.0, 0.0), DVec3::new(20.0, 0.0, 0.0), 1e-3),
        "the segment does not run along the radius from the circle's point (5,0)"
    );
}

/// A line tangent to two circles is their common tangent: the segment from (0,5) on
/// the first circle to (20,5) on the second, for picks on the upper sides.
#[test]
fn d_line_tangent_to_two_circles_is_their_common_tangent() {
    let mut app = app_with(vec![
        circle([0.0, 0.0, 0.0], 5.0),
        circle([20.0, 0.0, 0.0], 5.0),
    ]);
    app.snapper.enabled = [SnapType::Tangent].into_iter().collect();
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(0.0, 5.3, 0.0));
    click(&mut app);
    point_at(&mut app, DVec3::new(20.0, 5.3, 0.0));
    click(&mut app);
    assert!(
        has_line(&app, DVec3::new(0.0, 5.0, 0.0), DVec3::new(20.0, 5.0, 0.0), 1e-3),
        "the segment is not the common tangent y = 5"
    );
}

/// A Parallel lock along an oblique reference commits a point whose direction from
/// the base is the reference's direction, to 1e-9. The marker is the committed point.
#[test]
fn d_parallel_committed_direction_is_the_reference_direction() {
    let mut app = app_with(vec![line([100.0, 100.0, 0.0], [120.0, 100.0, 0.0])]);
    app.snapper.enabled = [SnapType::Parallel].into_iter().collect();
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(0.0, 10.0, 0.0));
    let dir = DVec3::new(3.0, 4.0, 0.0).normalize();
    app.snapper.parallel_ref = Some((dir, DVec3::ZERO));
    let base = app.last_point.expect("base point");
    point_at(&mut app, base + dir * 20.0 + DVec3::new(-dir.y, dir.x, 0.0) * 0.3);
    let marker = app.tabs[i].snap_result.expect("parallel marker");
    assert_eq!(marker.snap_type, SnapType::Parallel);
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    let off = (committed - base).normalize();
    assert!(
        (off.x * dir.y - off.y * dir.x).abs() < 1e-9,
        "committed {committed:?} is off the reference direction {dir:?}"
    );
    assert!(
        (committed - marker.world).length() < 1e-9,
        "the marker showed {:?}, the click committed {committed:?}",
        marker.world
    );
}

/// The arc's nearest point is the radial foot of the pick the snap actually used, to
/// 1e-9. The 1e-5 that the arc test above allows comes from the pixel pick, not the arc.
#[test]
fn d_arc_nearest_marker_is_the_radial_foot_of_the_pick() {
    let mut app = app_with(vec![arc([0.0, 0.0, 0.0], 20.0, 0.0, std::f64::consts::FRAC_PI_2)]);
    app.snapper.enabled = [SnapType::Nearest].into_iter().collect();
    line_started_at(&mut app, DVec3::new(50.0, 50.0, 0.0));
    let i = app.active_tab;
    let angle = std::f64::consts::PI / 3.0;
    let cursor = DVec3::new(angle.cos(), angle.sin(), 0.0) * 20.3;
    point_at(&mut app, cursor);
    let marker = app.tabs[i].snap_result.expect("nearest marker on the arc");
    assert_eq!(marker.snap_type, SnapType::Nearest);
    // The same model-plane pick the viewport makes for this pixel.
    let bounds = Rectangle::with_size(Size::new(VP.0, VP.1));
    let raw = app.tabs[i]
        .scene
        .camera
        .borrow()
        .pick_on_plane(pixel(&app, cursor), bounds, glam::Vec3::Z, DVec3::ZERO)
        .expect("the test view is not edge-on to the drawing plane");
    let foot = DVec3::new(raw.x, raw.y, 0.0).normalize() * 20.0;
    assert!(
        (marker.world - foot).length() < 1e-9,
        "marker {:?} is not the radial foot {foot:?} of the pick {raw:?}",
        marker.world
    );
}

/// `TK` and `_TT` start the temporary tracking point, and Escape returns to the LINE.
#[test]
fn d_temporary_track_accepts_the_tk_and_underscore_spellings() {
    let mut app = app_with(Vec::new());
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    type_and_submit(&mut app, "_TT");
    assert_eq!(
        app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
        Some("TT"),
        "_TT did not start the temporary tracking point"
    );
    let _ = app.update(Message::CommandEscape);
    assert_eq!(
        app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
        Some("LINE"),
        "Escape did not return to the LINE"
    );
    type_and_submit(&mut app, "TK");
    assert_eq!(
        app.tabs[i].active_cmd.as_ref().map(|c| c.name()),
        Some("TT"),
        "TK did not start the temporary tracking point"
    );
}

// ── S-A: acquisition, extension and path intersections through the pointer ──

/// Hold the pointer over `world` for the dwell time, then move off it. A still
/// pointer sends no move events, so the acquisition is taken when it leaves.
fn pause_over(app: &mut OpenCADStudio, world: DVec3) {
    point_at(app, world);
    std::thread::sleep(std::time::Duration::from_millis(650));
}

/// Ibrahim's case: LINE from (220,-60), pause over (100,0) and (150,40), then
/// move near (150,0). The two extension paths cross at exactly (150,0).
#[test]
fn sa_pause_acquisitions_make_the_extension_crossing_exact() {
    let mut app = app_with(vec![
        line([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]),
        line([150.0, 40.0, 0.0], [150.0, 120.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(220.0, -60.0, 0.0));
    pause_over(&mut app, DVec3::new(100.0, 0.0, 0.0));
    pause_over(&mut app, DVec3::new(150.0, 40.0, 0.0));
    point_at(&mut app, DVec3::new(150.0, 0.5, 0.0));
    let preview = app.tabs[i].last_cursor_world;
    assert!(
        (preview - DVec3::new(150.0, 0.0, 0.0)).length() < 1e-9,
        "the crossing is not (150,0): {preview:?}"
    );
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!(
        (committed - DVec3::new(150.0, 0.0, 0.0)).length() < 1e-9,
        "click committed {committed:?}"
    );
}

/// Move the pointer `dx`, `dy` pixels from a model point.
fn offset_from(app: &OpenCADStudio, world: DVec3, dx: f32, dy: f32) -> Point {
    let at = pixel(app, world);
    Point::new(at.x + dx, at.y + dy)
}

/// The tracking points the pointer has acquired, as model points.
fn acquired(app: &OpenCADStudio) -> Vec<DVec3> {
    app.snapper.tracking_points.clone()
}

/// Pausing over an endpoint acquires it once the dwell time has passed. The pointer
/// stays still for the dwell, so the acquisition happens on the next move that is
/// still on the point, and the point is then tracked.
#[test]
fn sa_pause_over_an_endpoint_acquires_it_after_the_dwell() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    line_started_at(&mut app, DVec3::new(60.0, 40.0, 0.0));
    point_at(&mut app, DVec3::new(30.0, 0.0, 0.0));
    assert!(acquired(&app).is_empty(), "acquired before the dwell time");
    std::thread::sleep(std::time::Duration::from_millis(650));
    let near = offset_from(&app, DVec3::new(30.0, 0.0, 0.0), 1.0, 0.0);
    move_to(&mut app, near);
    let points = acquired(&app);
    assert_eq!(points.len(), 1, "the pause did not acquire the endpoint");
    assert!((points[0] - DVec3::new(30.0, 0.0, 0.0)).length() < 1e-9);
}

/// A fast sweep of the pointer across an endpoint: samples a few milliseconds apart,
/// one of them on the endpoint. As AutoCAD, a sweep does not acquire the point.
#[test]
fn sa_fast_sweep_across_an_endpoint_acquires_nothing() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(60.0, 40.0, 0.0));
    let end = DVec3::new(30.0, 0.0, 0.0);
    let on = pixel(&app, end);
    move_to(&mut app, Point::new(on.x - 30.0, on.y));
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, on);
    // The sweep engages the endpoint, so the test is about the sweep, not a miss.
    let engaged = app.tabs[i]
        .snap_result
        .expect("the sweep reached the endpoint");
    assert_eq!(engaged.snap_type, SnapType::Endpoint);
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, Point::new(on.x + 30.0, on.y));
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, Point::new(on.x + 60.0, on.y));
    assert!(
        acquired(&app).is_empty(),
        "a fast sweep acquired the endpoint: {:?}",
        acquired(&app)
    );
}

/// A fast sweep across a point that is already acquired keeps it: a sweep neither
/// releases nor re-acquires.
#[test]
fn sa_fast_sweep_across_an_acquired_point_keeps_it() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(60.0, 40.0, 0.0));
    pause_over(&mut app, DVec3::new(30.0, 0.0, 0.0));
    point_at(&mut app, DVec3::new(60.0, 20.0, 0.0));
    assert_eq!(
        acquired(&app).len(),
        1,
        "the pause did not acquire the endpoint"
    );
    let end = DVec3::new(30.0, 0.0, 0.0);
    let on = pixel(&app, end);
    move_to(&mut app, Point::new(on.x - 30.0, on.y));
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, on);
    let engaged = app.tabs[i]
        .snap_result
        .expect("the sweep reached the endpoint");
    assert_eq!(engaged.snap_type, SnapType::Endpoint);
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, Point::new(on.x + 30.0, on.y));
    std::thread::sleep(std::time::Duration::from_millis(4));
    move_to(&mut app, Point::new(on.x + 60.0, on.y));
    let points = acquired(&app);
    assert_eq!(points.len(), 1, "a fast sweep released the acquired point");
    assert!((points[0] - end).length() < 1e-9);
}

/// Pausing again over an acquired point releases it.
#[test]
fn sa_pausing_again_over_an_acquired_point_releases_it() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0])]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    app.snapper.acquire_dwell_ms = 60;
    line_started_at(&mut app, DVec3::new(60.0, 40.0, 0.0));
    pause_over(&mut app, DVec3::new(30.0, 0.0, 0.0));
    point_at(&mut app, DVec3::new(60.0, 20.0, 0.0));
    assert_eq!(acquired(&app).len(), 1, "the first pause did not acquire");
    pause_over(&mut app, DVec3::new(30.0, 0.0, 0.0));
    point_at(&mut app, DVec3::new(60.0, 20.0, 0.0));
    assert!(
        acquired(&app).is_empty(),
        "the second pause did not release"
    );
}

/// No more than seven points are tracked; acquiring an eighth drops the oldest.
#[test]
fn sa_at_most_seven_tracking_points_and_the_oldest_is_dropped() {
    let lines: Vec<EntityType> = (0..8)
        .map(|k| {
            line(
                [k as f64 * 50.0, 0.0, 0.0],
                [k as f64 * 50.0 + 20.0, 0.0, 0.0],
            )
        })
        .collect();
    let mut app = app_with(lines);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    app.snapper.acquire_dwell_ms = 60;
    line_started_at(&mut app, DVec3::new(-60.0, 60.0, 0.0));
    for k in 0..8 {
        let end = DVec3::new(k as f64 * 50.0 + 20.0, 0.0, 0.0);
        pause_over(&mut app, end);
        point_at(&mut app, DVec3::new(k as f64 * 50.0 + 20.0, -60.0, 0.0));
    }
    let points = acquired(&app);
    assert_eq!(points.len(), 7, "the cap is seven points");
    let first = DVec3::new(20.0, 0.0, 0.0);
    assert!(
        points.iter().all(|p| (*p - first).length() > 1e-9),
        "the oldest point was not dropped"
    );
    let last = DVec3::new(7.0 * 50.0 + 20.0, 0.0, 0.0);
    assert!(points.iter().any(|p| (*p - last).length() < 1e-9));
}

/// An extension snap names its distance from the acquired endpoint and its angle.
#[test]
fn sa_extension_snap_names_its_distance_and_angle() {
    // The far line widens the view so the extension point (50,0) stays on screen.
    let mut app = app_with(vec![
        line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0]),
        line([0.0, -40.0, 0.0], [60.0, -40.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Extension]
        .into_iter()
        .collect();
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(60.0, 40.0, 0.0));
    pause_over(&mut app, DVec3::new(30.0, 0.0, 0.0));
    point_at(&mut app, DVec3::new(50.0, 0.5, 0.0));
    let marker = app.tabs[i].snap_result.expect("extension marker");
    assert_eq!(marker.snap_type, SnapType::Extension);
    // The extension point is the cursor's projection onto the line.
    let on_line = DVec3::new(app.tabs[i].last_cursor_world.x, 0.0, 0.0);
    assert!(
        (marker.world - on_line).length() < 1e-9,
        "marker {:?}",
        marker.world
    );
    assert_eq!(
        marker.tooltip.map(|t| t.text()).as_deref(),
        Some("Extension: 20.0000 < 0°")
    );
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - on_line).length() < 1e-9);
}

/// The two extension paths of Ibrahim's case name both sources, and the crossing
/// stays exact while the pointer moves inside the aperture.
#[test]
fn sa_extension_crossing_names_both_sources_and_is_stable_in_the_aperture() {
    let mut app = app_with(vec![
        line([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]),
        line([150.0, 40.0, 0.0], [150.0, 120.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Extension]
        .into_iter()
        .collect();
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(220.0, -60.0, 0.0));
    pause_over(&mut app, DVec3::new(100.0, 0.0, 0.0));
    pause_over(&mut app, DVec3::new(150.0, 40.0, 0.0));
    for offset in [(0.0, 0.5), (-0.4, -0.4), (0.3, 0.2)] {
        point_at(&mut app, DVec3::new(150.0 + offset.0, offset.1, 0.0));
        let marker = app.tabs[i].snap_result.expect("crossing marker");
        assert_eq!(marker.snap_type, SnapType::Intersection);
        assert!((marker.world - DVec3::new(150.0, 0.0, 0.0)).length() < 1e-9);
        assert_eq!(
            marker.tooltip.map(|t| t.text()).as_deref(),
            Some("Extension: 50.0000 < 0°, Extension: 40.0000 < 270°")
        );
    }
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - DVec3::new(150.0, 0.0, 0.0)).length() < 1e-9);
}

/// Ibrahim's case with OTRACK: the tracking crossing names both alignment paths,
/// and the crossing is shown in the app's tooltip state.
#[test]
fn sa_otrack_crossing_names_both_alignment_paths() {
    let mut app = app_with(vec![
        line([0.0, 0.0, 0.0], [100.0, 0.0, 0.0]),
        line([150.0, 40.0, 0.0], [150.0, 120.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint].into_iter().collect();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(220.0, -60.0, 0.0));
    pause_over(&mut app, DVec3::new(100.0, 0.0, 0.0));
    pause_over(&mut app, DVec3::new(150.0, 40.0, 0.0));
    point_at(&mut app, DVec3::new(150.0, 0.5, 0.0));
    assert_eq!(
        app.snap_tooltip.map(|t| t.text()).as_deref(),
        Some("Endpoint: < 0°, Endpoint: < 90°")
    );
    assert!(
        app.tabs[i].snap_result.is_none(),
        "a tracking lock is not an object snap"
    );
}

/// An alignment path from an acquired endpoint crossing a real line: the crossing
/// is an exact Intersection and its tooltip names the path and the object.
#[test]
fn sa_tracking_path_crossing_a_line_is_an_exact_intersection_naming_both() {
    let mut app = app_with(vec![
        line([0.0, 20.0, 0.0], [0.0, 60.0, 0.0]),
        line([50.0, 0.0, 0.0], [50.0, 40.0, 0.0]),
    ]);
    app.snapper.enabled = [SnapType::Endpoint, SnapType::Intersection]
        .into_iter()
        .collect();
    app.snapper.otrack_enabled = true;
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(-40.0, -40.0, 0.0));
    pause_over(&mut app, DVec3::new(0.0, 20.0, 0.0));
    point_at(&mut app, DVec3::new(50.0, 20.5, 0.0));
    let marker = app.tabs[i].snap_result.expect("crossing marker");
    assert_eq!(marker.snap_type, SnapType::Intersection);
    assert!((marker.world - DVec3::new(50.0, 20.0, 0.0)).length() < 1e-9);
    assert_eq!(
        marker.tooltip.map(|t| t.text()).as_deref(),
        Some("Endpoint: < 0°, Intersection")
    );
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - DVec3::new(50.0, 20.0, 0.0)).length() < 1e-9);
}

// ── S-A item 3: polar tracking ───────────────────────────────────────────────

/// Turn polar tracking on with a 90 degree increment, for the points that follow.
fn polar_on(app: &mut OpenCADStudio) {
    app.polar_mode = true;
    app.polar_increment_deg = 90.0;
}

/// Entities that keep the test base points inside the view.
fn polar_drawing() -> Vec<EntityType> {
    vec![
        line([0.0, 0.0, 0.0], [30.0, 0.0, 0.0]),
        line([0.0, -40.0, 0.0], [60.0, -40.0, 0.0]),
    ]
}

/// POLARADDANG: a 45 degree additional angle locks a point the increment (90) does
/// not reach, and the tooltip names the distance and the angle.
#[test]
fn sa_polar_additional_angle_locks_the_point_and_is_named() {
    let mut app = app_with(polar_drawing());
    app.snapper.enabled.clear();
    polar_on(&mut app);
    let i = app.active_tab;
    app.polar_additional_on = true;
    app.polar_additional_deg = vec![45.0];
    line_started_at(&mut app, DVec3::new(10.0, 20.0, 0.0));
    let base = app.last_point.expect("base point");
    let step = std::f64::consts::FRAC_PI_4;
    let cursor =
        base + DVec3::new(step.cos(), step.sin(), 0.0) * 15.0 + DVec3::new(0.02, -0.02, 0.0);
    point_at(&mut app, cursor);
    let preview = app.tabs[i].last_cursor_world;
    let along = preview - base;
    assert!(
        (along.y.atan2(along.x).to_degrees() - 45.0).abs() < 1e-6,
        "the additional angle did not lock: {preview:?}"
    );
    match app.snap_tooltip {
        Some(crate::snap::SnapTooltip::Path(crate::snap::PathTag::Polar {
            distance,
            angle_deg,
        })) => {
            assert!((angle_deg - 45.0).abs() < 1e-6, "tooltip angle {angle_deg}");
            assert!(
                (distance - along.length()).abs() < 1e-6,
                "tooltip distance {distance}"
            );
        }
        other => panic!("no polar tooltip: {other:?}"),
    }
    click(&mut app);
    let committed = app.last_point.expect("point accepted");
    assert!((committed - preview).length() < 1e-9);
}

/// Without POLARMODE bit 4 the additional angle is not tracked: the point takes the
/// nearest increment instead, which here is the 90 degree line.
#[test]
fn sa_polar_additional_angle_is_off_until_polarmode_turns_it_on() {
    let mut app = app_with(polar_drawing());
    app.snapper.enabled.clear();
    polar_on(&mut app);
    let i = app.active_tab;
    app.polar_additional_deg = vec![45.0];
    line_started_at(&mut app, DVec3::new(10.0, 20.0, 0.0));
    let base = app.last_point.expect("base point");
    let step = std::f64::consts::FRAC_PI_4;
    let cursor = base + DVec3::new(step.cos(), step.sin(), 0.0) * 15.0;
    point_at(&mut app, cursor);
    let preview = app.tabs[i].last_cursor_world;
    let along = preview - base;
    // Off, the 45 degree direction is not a polar direction, so the pointer stays free.
    let angle = along.y.atan2(along.x).to_degrees();
    assert!(
        (angle - 45.0).abs() < 1e-3,
        "the cursor was locked: {angle}"
    );
    assert!(
        app.snap_tooltip.is_none(),
        "a free point names no polar distance"
    );
}

/// POLARMODE relative: the increment is measured from the last segment, so a
/// point 90 degrees to a 30 degree segment locks at 120 degrees.
#[test]
fn sa_polar_relative_measures_from_the_last_segment() {
    let mut app = app_with(polar_drawing());
    app.snapper.enabled.clear();
    let i = app.active_tab;
    line_started_at(&mut app, DVec3::new(10.0, 20.0, 0.0));
    // The second point is drawn at 30 degrees with polar off, so the segment is 30.
    let p0 = app.last_point.expect("first point");
    let second = p0 + DVec3::new(30f64.to_radians().cos(), 30f64.to_radians().sin(), 0.0) * 20.0;
    point_at(&mut app, second);
    click(&mut app);
    let base = app.last_point.expect("second point");
    polar_on(&mut app);
    app.polar_relative = true;
    // The segment is the one the command stored, so the reference is read from it.
    let segment = base - p0;
    let want = segment.y.atan2(segment.x).to_degrees() + 90.0;
    let angle = want.to_radians();
    let cursor =
        base + DVec3::new(angle.cos(), angle.sin(), 0.0) * 15.0 + DVec3::new(0.02, -0.02, 0.0);
    point_at(&mut app, cursor);
    let preview = app.tabs[i].last_cursor_world;
    let along = preview - base;
    let measured = along.y.atan2(along.x).to_degrees();
    let off = (measured - want + 540.0).rem_euclid(360.0) - 180.0;
    assert!(
        off.abs() < 1e-6,
        "relative polar did not lock at {want}: {measured}"
    );
    match app.snap_tooltip {
        Some(crate::snap::SnapTooltip::Path(crate::snap::PathTag::Polar { angle_deg, .. })) => {
            assert!(
                (angle_deg - 90.0).abs() < 1e-6,
                "relative tooltip angle {angle_deg}"
            );
        }
        other => panic!("no polar tooltip: {other:?}"),
    }
}

/// KN1-063: PLINE records its last segment for POLARMODE relative too. The first
/// segment runs at about 30 degrees; a point 90 degrees to it locks the next
/// segment at about 120 degrees, measured from the stored segment.
#[test]
fn sa_pline_polar_relative_measures_from_the_last_segment() {
    let mut app = app_with(polar_drawing());
    app.snapper.enabled.clear();
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("PLINE"));
    assert!(app.tabs[i].active_cmd.is_some(), "PLINE did not start");
    point_at(&mut app, DVec3::new(10.0, 20.0, 0.0));
    click(&mut app);
    let p0 = app.last_point.expect("start point");
    // The second vertex is drawn at 30 degrees with polar off.
    let second = p0 + DVec3::new(30f64.to_radians().cos(), 30f64.to_radians().sin(), 0.0) * 20.0;
    point_at(&mut app, second);
    click(&mut app);
    let base = app.last_point.expect("second vertex");
    let segment = base - p0;
    let segment_deg = segment.y.atan2(segment.x).to_degrees();
    assert!(
        (segment_deg - 30.0).abs() < 1.0,
        "first PLINE segment is not at 30 degrees: {segment_deg}"
    );
    polar_on(&mut app);
    app.polar_relative = true;
    let want = segment_deg + 90.0;
    let angle = want.to_radians();
    let cursor =
        base + DVec3::new(angle.cos(), angle.sin(), 0.0) * 15.0 + DVec3::new(0.02, -0.02, 0.0);
    point_at(&mut app, cursor);
    let preview = app.tabs[i].last_cursor_world;
    let along = preview - base;
    let measured = along.y.atan2(along.x).to_degrees();
    let off = (measured - want + 540.0).rem_euclid(360.0) - 180.0;
    assert!(
        off.abs() < 1e-6,
        "PLINE relative polar did not lock at {want}: {measured}"
    );
    match app.snap_tooltip {
        Some(crate::snap::SnapTooltip::Path(crate::snap::PathTag::Polar { angle_deg, .. })) => {
            assert!(
                (angle_deg - 90.0).abs() < 1e-6,
                "relative tooltip angle {angle_deg}"
            );
        }
        other => panic!("no polar tooltip: {other:?}"),
    }
}

/// POLARADDANG and POLARMODE are set and read back through SETVAR; the bits POLARMODE
/// cannot yet honour are refused rather than ignored.
#[test]
fn sa_polar_setvars_round_trip_and_refuse_unsupported_bits() {
    let mut app = app_with(Vec::new());
    succeeds(&mut app, |a| a.run_command_line("SETVAR POLARADDANG 19;38"));
    assert_eq!(app.polar_additional_deg, vec![19.0, 38.0]);
    succeeds(&mut app, |a| a.run_command_line("SETVAR POLARMODE 5"));
    assert!(app.polar_relative && app.polar_additional_on);
    refused(
        &mut app,
        "SETVAR: POLARMODE bits 2 and 8 are not supported yet; use 0, 1, 4 or 5.",
        |a| a.run_command_line("SETVAR POLARMODE 2"),
    );
    assert!(
        app.polar_relative && app.polar_additional_on,
        "bit 2 must be refused, not applied"
    );
    refused(&mut app, "the angle 400 must be above 0 and below 360", |a| {
        a.run_command_line("SETVAR POLARADDANG 400")
    });
    assert_eq!(
        app.polar_additional_deg,
        vec![19.0, 38.0],
        "an angle of 400 must be refused"
    );
}

// ── SN1: snap spacing is a double, and the APERTURE default is AutoCAD's ─────

/// SNAPUNIT is a double end to end: with SNAP 0.1 on, a cursor near (0.3, 0.7)
/// commits exactly `k * 0.1` in f64, the same value a typed 3 * 0.1 gives.
#[test]
fn sn_grid_snap_commits_k_times_the_double_snap_spacing() {
    let mut app = app_with(vec![line([0.0, 0.0, 0.0], [10.0, 10.0, 0.0])]);
    app.snapper.enabled.clear();
    succeeds(&mut app, |a| a.run_command_line("SETVAR SNAPUNIT 0.1"));
    assert_eq!(app.snapper.snap_spacing_x, 0.1, "SNAPUNIT is not stored as a double");
    assert_eq!(app.snapper.snap_spacing_y, 0.1);
    succeeds(&mut app, |a| a.run_command_line("SETVAR SNAPMODE 1"));
    succeeds(&mut app, |a| a.run_command_line("LINE"));
    point_at(&mut app, DVec3::new(0.3, 0.7, 0.0));
    click(&mut app);
    let committed = app.last_point.expect("the click accepted no point");
    assert_eq!(committed.x.to_bits(), (3.0f64 * 0.1).to_bits(), "x is {}", committed.x);
    assert_eq!(committed.y.to_bits(), (7.0f64 * 0.1).to_bits(), "y is {}", committed.y);
}

/// APERTURE defaults to 10 px, as AutoCAD's does, and SETVAR reads that default.
#[test]
fn sn_aperture_defaults_to_ten_pixels_and_reads_back() {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    assert_eq!(app.snapper.osnap_radius_px, 10.0);
    succeeds(&mut app, |a| a.run_command_line("SETVAR APERTURE"));
    assert!(
        app.command_line
            .history_plain_text()
            .contains("Enter new value for APERTURE <10>:"),
        "APERTURE did not read back 10"
    );
}
