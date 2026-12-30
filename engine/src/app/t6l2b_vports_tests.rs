//! T6-L2b: the VPORTS Viewports dialog in a paper layout. The dialog's messages,
//! OK, and the VPORTS command's window or Fit drive the viewports created, and the
//! checks read the layout's viewports as they are stored.
use super::t6l2_layout_tests::{app_with_units, history};
use super::{Message, ModalKind, OpenCADStudio};
use crate::command::StepInput;
use crate::ui::window::vports_dialog::{VportsDialogMsg, VportsTab};
use codec::entities::{Viewport, ViewportRenderMode};
use codec::objects::ObjectType;
use codec::tables::{VPort, View};
use codec::types::{Vector2, Vector3};
use codec::EntityType;
use iced::widget::pane_grid::{Axis, Configuration};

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

fn dialog(app: &mut OpenCADStudio, message: VportsDialogMsg) {
    let _ = app.update(Message::VportsDialog(message));
}

fn active_prompt(app: &OpenCADStudio) -> Option<String> {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|c| c.prompt())
}

/// The viewports the VPORTS command created in `name`: those past the layout's
/// own sheet (1) and default viewport (2), in id order.
fn created(app: &OpenCADStudio, name: &str) -> Vec<Viewport> {
    let scene = &app.tabs[app.active_tab].scene;
    let block = scene
        .document
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name == name => Some(layout.block_record),
            _ => None,
        })
        .expect("the layout exists");
    let mut viewports: Vec<Viewport> = scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Viewport(vp) if vp.common.owner_handle == block && vp.id > 2 => {
                Some(vp.clone())
            }
            _ => None,
        })
        .collect();
    viewports.sort_by_key(|vp| vp.id);
    viewports
}

fn geometry(vp: &Viewport) -> (f64, f64, f64, f64) {
    (vp.center.x, vp.center.y, vp.width, vp.height)
}

fn assert_geometry(actual: &[Viewport], expected: &[(f64, f64, f64, f64)]) {
    let actual: Vec<(f64, f64, f64, f64)> = actual.iter().map(geometry).collect();
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        for (x, y) in [(a.0, e.0), (a.1, e.1), (a.2, e.2), (a.3, e.3)] {
            assert!((x - y).abs() < 1e-6, "{actual:?} vs {expected:?}");
        }
    }
}

/// Opens the Viewports dialog in a fresh paper layout `name`.
fn open_dialog(name: &str) -> OpenCADStudio {
    let mut app = app_with_units(4);
    paper_layout(&mut app, name);
    run(&mut app, "VPORTS", &[]);
    assert_eq!(app.active_modal, Some(ModalKind::Viewports));
    app
}

#[test]
fn bare_vports_in_a_layout_opens_the_viewports_dialog_and_starts_no_command() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6LVD");
    run(&mut app, "VPORTS", &[]);
    assert_eq!(app.active_modal, Some(ModalKind::Viewports));
    assert!(app.vports_dialog.is_some());
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
}

#[test]
fn bare_vports_in_model_space_keeps_its_configuration_prompt() {
    let mut app = app_with_units(4);
    run(&mut app, "VPORTS", &[]);
    assert_eq!(app.active_modal, None);
    assert!(
        history(&app).contains("VPORTS  Configuration [SIngle/2H/2V/4]:"),
        "{}",
        history(&app)
    );
}

#[test]
fn the_dialog_creates_two_horizontal_viewports_after_the_window_and_fit_prompt() {
    let mut app = open_dialog("T6LVH");
    dialog(&mut app, VportsDialogMsg::Select(3));
    dialog(&mut app, VportsDialogMsg::Ok);
    assert_eq!(app.active_modal, None, "OK closes the dialog");
    assert_eq!(
        active_prompt(&app).as_deref(),
        Some("Specify first corner or [Fit/Layer] <Fit>:")
    );
    feed(&mut app, &["0,0", "200,100"]);
    assert_geometry(
        &created(&app, "T6LVH"),
        &[(100.0, 25.0, 200.0, 50.0), (100.0, 75.0, 200.0, 50.0)],
    );
}

#[test]
fn the_dialog_fit_takes_the_whole_printable_area_for_the_configuration() {
    let mut app = open_dialog("T6LVF");
    dialog(&mut app, VportsDialogMsg::Select(2));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &[""]);
    assert_geometry(
        &created(&app, "T6LVF"),
        &[(74.25, 105.0, 148.5, 210.0), (222.75, 105.0, 148.5, 210.0)],
    );
}

#[test]
fn viewport_spacing_leaves_the_paper_gap_between_two_viewports() {
    let mut app = open_dialog("T6LVS");
    dialog(&mut app, VportsDialogMsg::Select(2));
    dialog(&mut app, VportsDialogMsg::Spacing("10".to_string()));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "200,100"]);
    // Each window gives up half of the 10 units on the side it shares.
    assert_geometry(
        &created(&app, "T6LVS"),
        &[(47.5, 50.0, 95.0, 100.0), (152.5, 50.0, 95.0, 100.0)],
    );
}

#[test]
fn a_spacing_that_is_not_a_number_keeps_the_dialog_open_with_the_reason() {
    let mut app = open_dialog("T6LVN");
    dialog(&mut app, VportsDialogMsg::Select(2));
    dialog(&mut app, VportsDialogMsg::Spacing("wide".to_string()));
    dialog(&mut app, VportsDialogMsg::Ok);
    assert_eq!(app.active_modal, Some(ModalKind::Viewports));
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(
        history(&app).contains("VPORTS: the viewport spacing is a distance of 0 or more"),
        "{}",
        history(&app)
    );
}

#[test]
fn spacing_is_not_taken_for_a_single_viewport() {
    let mut app = open_dialog("T6LVG");
    dialog(&mut app, VportsDialogMsg::Select(1));
    dialog(&mut app, VportsDialogMsg::Spacing("wide".to_string()));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "200,100"]);
    assert_geometry(&created(&app, "T6LVG"), &[(100.0, 50.0, 200.0, 100.0)]);
}

#[test]
fn the_active_model_configuration_takes_the_model_space_tiles() {
    // The model space shows one tile, so *Active Model Configuration* is Single.
    let mut app = open_dialog("T6LVA");
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "100,80"]);
    assert_geometry(&created(&app, "T6LVA"), &[(50.0, 40.0, 100.0, 80.0)]);
}

#[test]
fn a_model_configuration_that_is_not_standard_is_refused_and_the_dialog_stays() {
    let mut app = open_dialog("T6LVT");
    let i = app.active_tab;
    // Three tiles: a standard configuration has at most two side by side.
    app.tabs[i].scene.set_model_panes(Configuration::Split {
        axis: Axis::Vertical,
        ratio: 0.5,
        a: Box::new(Configuration::Pane(0)),
        b: Box::new(Configuration::Split {
            axis: Axis::Horizontal,
            ratio: 0.5,
            a: Box::new(Configuration::Pane(1)),
            b: Box::new(Configuration::Pane(2)),
        }),
    });
    dialog(&mut app, VportsDialogMsg::Ok);
    assert_eq!(app.active_modal, Some(ModalKind::Viewports));
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert!(
        history(&app).contains("VPORTS: the model space configuration is not a standard one"),
        "{}",
        history(&app)
    );
}

#[test]
fn a_named_view_is_shown_by_the_new_viewports_and_they_are_not_fitted() {
    let mut app = open_dialog("T6LVV");
    let i = app.active_tab;
    let mut view = View::new("T6VIEW");
    view.height = 50.0;
    view.target = Vector3::new(30.0, 20.0, 0.0);
    view.direction = Vector3::new(0.0, 0.0, 1.0);
    app.tabs[i]
        .scene
        .document
        .views
        .add(view)
        .expect("the view is added");
    dialog(&mut app, VportsDialogMsg::View("T6VIEW".to_string()));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "200,100"]);
    let made = created(&app, "T6LVV");
    assert_eq!(made.len(), 1);
    assert!(
        (made[0].view_height - 50.0).abs() < 1e-9,
        "{}",
        made[0].view_height
    );
    assert!((made[0].view_target.x - 30.0).abs() < 1e-9);
    assert!((made[0].view_target.y - 20.0).abs() < 1e-9);
    assert!((made[0].custom_scale - 2.0).abs() < 1e-9, "100 / 50");
}

#[test]
fn the_visual_style_is_set_on_the_new_viewports() {
    let mut app = open_dialog("T6LVY");
    dialog(
        &mut app,
        VportsDialogMsg::VisualStyle("Hidden Line".to_string()),
    );
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "200,100"]);
    assert_eq!(
        created(&app, "T6LVY")[0].render_mode,
        ViewportRenderMode::HiddenLine
    );
}

#[test]
fn setup_3d_keeps_the_model_views_direction_for_the_current_view() {
    let mut app = open_dialog("T6LV3");
    dialog(&mut app, VportsDialogMsg::Setup3d(true));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "200,100"]);
    let i = app.active_tab;
    let expected = {
        let camera = app.tabs[i].scene.camera.borrow();
        (camera.eye() - camera.target).normalize()
    };
    let made = created(&app, "T6LV3");
    assert_eq!(made.len(), 1);
    let direction = made[0].view_direction;
    assert!(
        (direction.x - expected.x).abs() < 1e-9
            && (direction.y - expected.y).abs() < 1e-9
            && (direction.z - expected.z).abs() < 1e-9,
        "{direction:?} vs {expected:?}"
    );
}

/// Adds a named model configuration `name` of two tiles, left and right, to the
/// drawing's VPORT table.
fn add_named_configuration(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    for (lower, upper) in [((0.0, 0.0), (0.5, 1.0)), ((0.5, 0.0), (1.0, 1.0))] {
        let mut tile = VPort::new(name);
        tile.lower_left = Vector2::new(lower.0, lower.1);
        tile.upper_right = Vector2::new(upper.0, upper.1);
        tile.view_height = 40.0;
        tile.view_target = Vector3::new(10.0, 10.0, 0.0);
        tile.view_direction = Vector3::new(0.0, 0.0, 1.0);
        app.tabs[i].scene.document.vports.add_allow_duplicate(tile);
    }
}

#[test]
fn the_named_tab_creates_the_tiles_of_the_named_configuration() {
    let mut app = app_with_units(4);
    paper_layout(&mut app, "T6LVNM");
    add_named_configuration(&mut app, "T6NAMED");
    run(&mut app, "VPORTS", &[]);
    dialog(&mut app, VportsDialogMsg::Tab(VportsTab::Named));
    dialog(
        &mut app,
        VportsDialogMsg::SelectNamed("T6NAMED".to_string()),
    );
    dialog(&mut app, VportsDialogMsg::Ok);
    assert_eq!(
        active_prompt(&app).as_deref(),
        Some("Specify first corner or [Fit/Layer] <Fit>:")
    );
    feed(&mut app, &["0,0", "200,100"]);
    let made = created(&app, "T6LVNM");
    assert_geometry(
        &made,
        &[(50.0, 50.0, 100.0, 100.0), (150.0, 50.0, 100.0, 100.0)],
    );
    // A named configuration shows the view its tiles keep, not a fitted one.
    assert!((made[0].view_height - 40.0).abs() < 1e-9);
    assert!((made[0].custom_scale - 2.5).abs() < 1e-9, "100 / 40");
}

#[test]
fn the_named_tab_without_a_choice_reports_it_and_keeps_the_dialog() {
    let mut app = open_dialog("T6LVNC");
    dialog(&mut app, VportsDialogMsg::Tab(VportsTab::Named));
    dialog(&mut app, VportsDialogMsg::Ok);
    assert_eq!(app.active_modal, Some(ModalKind::Viewports));
    assert!(
        history(&app).contains("VPORTS: choose a named viewport configuration."),
        "{}",
        history(&app)
    );
}

#[test]
fn cancel_closes_the_dialog_and_creates_nothing() {
    let mut app = open_dialog("T6LVC");
    let before = created(&app, "T6LVC").len();
    dialog(&mut app, VportsDialogMsg::Select(4));
    dialog(&mut app, VportsDialogMsg::Cancel);
    assert_eq!(app.active_modal, None);
    assert!(app.vports_dialog.is_none());
    assert!(app.tabs[app.active_tab].active_cmd.is_none());
    assert_eq!(created(&app, "T6LVC").len(), before);
}

#[test]
fn a_spacing_too_large_for_the_window_reports_and_keeps_the_window_prompt() {
    let mut app = open_dialog("T6LVL");
    dialog(&mut app, VportsDialogMsg::Select(2));
    dialog(&mut app, VportsDialogMsg::Spacing("30".to_string()));
    dialog(&mut app, VportsDialogMsg::Ok);
    feed(&mut app, &["0,0", "10,10"]);
    assert!(
        history(&app).contains("VPORTS: the viewport spacing is too large for this window."),
        "{}",
        history(&app)
    );
    assert_eq!(
        active_prompt(&app).as_deref(),
        Some("Specify opposite corner:"),
        "the command stays for another window"
    );
    assert!(created(&app, "T6LVL").is_empty());
}
