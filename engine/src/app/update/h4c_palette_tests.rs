//! H4-C item 4: the Properties palette follows the entities it shows. An edit that changes the
//! selected hatch while it stays selected (a Hatch Editor run, a typed HATCHEDIT, an undo) rebuilds
//! the palette's values at the end of the message, without a reselection.

use crate::app::{Message, OpenCADStudio};
use crate::modules::draw::draw::hatch::panel::HatchControl;
use crate::scene::model::object::PropValue;
use codec::entities::{Circle, Hatch, Line};
use codec::types::Vector3;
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

/// A rectangle from (0, 0) to (100, 60), as four lines.
fn add_rectangle(app: &mut OpenCADStudio) {
    let i = app.active_tab;
    let corners = [(0.0, 0.0), (100.0, 0.0), (100.0, 60.0), (0.0, 60.0)];
    for index in 0..4 {
        let (start, end) = (corners[index], corners[(index + 1) % 4]);
        app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(start.0, start.1, 0.0),
            Vector3::new(end.0, end.1, 0.0),
        )));
    }
    app.tabs[i].scene.fit_all();
}

/// What the keyboard does with one line: its text, then Enter.
fn type_line(app: &mut OpenCADStudio, text: &str) {
    let _ = app.update(Message::CommandInput(text.to_string()));
    let _ = app.update(Message::CommandSubmit);
}

/// The rectangle hatch, made with the typed HATCH command at (50, 30).
fn hatch_app() -> OpenCADStudio {
    let mut app = fresh_app();
    add_rectangle(&mut app);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_line(&mut app, "50,30");
    type_line(&mut app, "");
    app
}

fn hatches(app: &OpenCADStudio) -> Vec<Handle> {
    let doc = &app.tabs[app.active_tab].scene.document;
    doc.entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(_) => Some(entity.common().handle),
            _ => None,
        })
        .collect()
}

fn hatch_of(app: &OpenCADStudio, handle: Handle) -> Hatch {
    match app.tabs[app.active_tab].scene.document.get_entity(handle) {
        Some(EntityType::Hatch(hatch)) => hatch.clone(),
        other => panic!("not a hatch: {other:?}"),
    }
}

/// Selects the given entities, as the viewport does: the palette lists them.
fn select(app: &mut OpenCADStudio, handles: &[Handle]) {
    let i = app.active_tab;
    app.tabs[i].scene.deselect_all();
    for &handle in handles {
        app.tabs[i].scene.select_entity(handle, false);
    }
    app.refresh_properties();
    // A no-op message runs the panel syncs that follow every update.
    let _ = app.update(Message::Noop);
}

fn press(app: &mut OpenCADStudio, control: HatchControl) {
    let _ = app.update(Message::HatchPanelControl(control));
}

fn screen_of(app: &OpenCADStudio, world: DVec3) -> iced::Point {
    let i = app.active_tab;
    let p = app.tabs[i]
        .scene
        .camera
        .borrow()
        .project(world, iced::Rectangle::with_size(iced::Size::new(800.0, 600.0)))
        .expect("the point projects into the viewport");
    iced::Point::new(p.x, p.y)
}

/// A click on a model point, as the viewport delivers it.
fn click_at(app: &mut OpenCADStudio, x: f64, y: f64) {
    let at = screen_of(app, DVec3::new(x, y, 0.0));
    let _ = app.update(Message::ViewportMove(at));
    let _ = app.update(Message::ViewportLeftPress);
    let _ = app.update(Message::ViewportLeftRelease);
}

/// The Area the palette shows for the selection, as it was last built.
fn palette_area(app: &OpenCADStudio) -> f64 {
    let text = app.tabs[app.active_tab]
        .properties
        .sections
        .iter()
        .flat_map(|section| section.props.iter())
        .find(|property| property.field == "area")
        .map(|property| match &property.value {
            PropValue::ReadOnly(text) => text.clone(),
            other => panic!("the Area row is not read-only: {other:?}"),
        })
        .expect("the palette has an Area row");
    text.trim().replace(',', ".").parse::<f64>().expect("the Area is a number")
}

fn add_circle(app: &mut OpenCADStudio, x: f64, y: f64, radius: f64) -> Handle {
    let mut circle = Circle::new();
    circle.center = Vector3::new(x, y, 0.0);
    circle.radius = radius;
    let i = app.active_tab;
    app.tabs[i].scene.add_entity(EntityType::Circle(circle))
}

#[test]
fn the_palette_area_follows_a_hatch_editor_run_without_reselecting() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_circle(&mut app, 50.0, 30.0, 15.0);
    select(&mut app, &[hatch]);
    assert!((palette_area(&app) - 6000.0).abs() < 1e-3, "the rectangle hatch before the edit");

    // Pick points adds the circle as an island; the palette shows the island's area without a reselect.
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    type_line(&mut app, "");
    assert!((palette_area(&app) - 5293.1417).abs() < 1e-3, "the palette shows the island's area");

    // Remove loop takes the island out; the selection stays, and the palette shows the new area.
    press(&mut app, HatchControl::RemoveBoundaries);
    click_at(&mut app, 65.0, 30.0);
    type_line(&mut app, "");
    assert_eq!(hatch_of(&app, hatch).paths.len(), 1, "the island is gone");
    assert!(
        (palette_area(&app) - 6000.0).abs() < 1e-3,
        "the palette shows 6000 without reselecting: {}",
        palette_area(&app)
    );
}

#[test]
fn an_undo_that_changes_the_selected_hatch_refreshes_the_palette() {
    let mut app = hatch_app();
    let hatch = hatches(&app)[0];
    add_circle(&mut app, 50.0, 30.0, 15.0);
    select(&mut app, &[hatch]);
    press(&mut app, HatchControl::PickPoints);
    click_at(&mut app, 50.0, 30.0);
    type_line(&mut app, "");
    assert!((palette_area(&app) - 5293.1417).abs() < 1e-3);

    let _ = app.update(Message::Undo);
    assert!(
        (palette_area(&app) - 6000.0).abs() < 1e-3,
        "undo rebuilds the palette: {}",
        palette_area(&app)
    );
}
