//! UI4-S: the status bar in AutoCAD order, with the Grid, Snap and Isodraft pills.
//!
//! These run through the whole app view. A pill is found by its widget id and
//! clicked as a user would, and the message the click sends is handed to the
//! app's own update, so each pill is checked against the state the existing
//! toggle path flips.

use crate::app::{Message, OpenCADStudio};
use crate::ui::statusbar::statusbar_config::StatusPill;
use iced::widget::Id;
use iced::Size;
use iced_test::core::Settings;
use iced_test::simulator::Simulator;

/// The status bar as saved before the Grid, Snap and Isodraft pills existed.
const SAVED_BEFORE_NEW_PILLS: &str =
    r#"{"hidden":["Coords","Lwt","Dyn","Space","Units","Transparency","SelCycle","Vp"]}"#;

/// Wide enough that the right-hand pills sit on one row.
fn window() -> Size {
    Size::new(2400.0, 900.0)
}

fn drawing() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    app.automation_op(r#"{"op":"new"}"#);
    app
}

fn use_config(app: &mut OpenCADStudio, json: &str) {
    app.statusbar_config = serde_json::from_str(json).expect("status bar settings");
}

/// The left edge of every pill the app view lays out, in view order.
fn laid_out_pills(app: &OpenCADStudio) -> Vec<(StatusPill, f32)> {
    let mut ui = Simulator::with_size(Settings::default(), window(), app.view_main());
    let mut found = Vec::new();
    for &pill in StatusPill::ALL {
        if let Ok(target) = ui.find(Id::new(pill.id())) {
            found.push((pill, target.bounds().x));
        }
    }
    found
}

fn shown_pills(app: &OpenCADStudio) -> Vec<StatusPill> {
    laid_out_pills(app)
        .into_iter()
        .map(|(pill, _)| pill)
        .collect()
}

/// Clicks the pill in the app view and returns the one message it sends.
fn click(app: &OpenCADStudio, pill: StatusPill) -> Message {
    let mut ui = Simulator::with_size(Settings::default(), window(), app.view_main());
    ui.click(Id::new(pill.id()))
        .unwrap_or_else(|error| panic!("{pill:?} is not on the bar: {error:?}"));
    let mut messages: Vec<Message> = ui.into_messages().collect();
    assert_eq!(
        messages.len(),
        1,
        "{pill:?} should send exactly one message"
    );
    messages.remove(0)
}

#[test]
fn the_bar_lays_the_pills_out_in_autocad_order() {
    let mut app = drawing();
    use_config(&mut app, r#"{"hidden":[]}"#);

    // On the Model tab MaxViewport, VpScaleSync and Vp have nothing to show, and
    // SpaceMouse only appears with a device, so those are absent here.
    let expected = [
        StatusPill::Coords,
        StatusPill::Space,
        StatusPill::Grid,
        StatusPill::Snap,
        StatusPill::Ortho,
        StatusPill::Polar,
        StatusPill::Isodraft,
        StatusPill::Dyn,
        StatusPill::Otrack,
        StatusPill::Osnap,
        StatusPill::Lwt,
        StatusPill::Transparency,
        StatusPill::SelFilter,
        StatusPill::SelCycle,
        StatusPill::AnnoVisibility,
        StatusPill::AnnoAutoAdd,
        StatusPill::Scale,
        StatusPill::Units,
        StatusPill::QuickProps,
        StatusPill::Isolate,
        StatusPill::CleanScreen,
    ];

    let mut found = laid_out_pills(&app);
    found.sort_by(|a, b| a.1.total_cmp(&b.1));
    let order: Vec<StatusPill> = found.iter().map(|(pill, _)| *pill).collect();
    assert_eq!(order, expected.to_vec());
}

#[test]
fn an_old_hidden_list_hides_the_same_pills_and_shows_the_new_ones() {
    let mut app = drawing();
    use_config(&mut app, SAVED_BEFORE_NEW_PILLS);
    let shown = shown_pills(&app);

    for pill in [StatusPill::Grid, StatusPill::Snap, StatusPill::Isodraft] {
        assert!(shown.contains(&pill), "{pill:?} is missing from an old bar");
    }
    for pill in [
        StatusPill::Coords,
        StatusPill::Lwt,
        StatusPill::Dyn,
        StatusPill::Space,
        StatusPill::Units,
        StatusPill::Transparency,
        StatusPill::SelCycle,
        StatusPill::Vp,
    ] {
        assert!(
            !shown.contains(&pill),
            "{pill:?} is shown although it was hidden"
        );
    }
}

#[test]
fn the_grid_pill_sends_the_grid_toggle_and_flips_the_grid() {
    let mut app = drawing();
    app.show_grid = false;

    let message = click(&app, StatusPill::Grid);
    assert!(
        matches!(message, Message::ToggleGrid),
        "Grid pill sent another message"
    );
    let _ = app.update(message);
    assert!(app.show_grid, "clicking Grid did not show the grid");

    let _ = app.update(click(&app, StatusPill::Grid));
    assert!(!app.show_grid, "a second click did not hide the grid");
}

#[test]
fn the_snap_pill_sends_the_grid_snap_toggle_and_flips_grid_snap() {
    let mut app = drawing();
    app.snapper.grid_snap_on = false;

    let message = click(&app, StatusPill::Snap);
    assert!(
        matches!(message, Message::ToggleGridSnap),
        "Snap pill sent another message"
    );
    let _ = app.update(message);
    assert!(
        app.snapper.grid_snap(),
        "clicking Snap did not turn grid snap on"
    );

    let _ = app.update(click(&app, StatusPill::Snap));
    assert!(
        !app.snapper.grid_snap(),
        "a second click did not turn grid snap off"
    );
}

#[test]
fn the_isodraft_pill_sends_the_isometric_toggle_and_flips_isometric_drafting() {
    let mut app = drawing();
    app.isometric_drafting = false;

    let message = click(&app, StatusPill::Isodraft);
    assert!(
        matches!(message, Message::ToggleIsometricDrafting),
        "Isodraft pill sent another message"
    );
    let _ = app.update(message);
    assert!(
        app.isometric_drafting,
        "clicking Isodraft did not turn isometric drafting on"
    );

    let _ = app.update(click(&app, StatusPill::Isodraft));
    assert!(
        !app.isometric_drafting,
        "a second click did not turn isometric drafting off"
    );
}
