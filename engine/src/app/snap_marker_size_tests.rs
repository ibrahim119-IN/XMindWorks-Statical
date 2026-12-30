//! The object-snap marker size: an Options slider (1..=20 px) that the overlay
//! draws the osnap boxes from, and that the profile keeps.

use super::{Message, OpenCADStudio};
use crate::app::settings::{UserSettings, SNAP_MARKER_SIZE_DEFAULT};

fn fresh_app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    // The slider persists the profile; these tests check the value through the
    // settings snapshot instead, so no file is written.
    app.config_hold_saves = true;
    app
}

#[test]
fn the_slider_sets_the_size_the_overlay_draws_the_marker_at() {
    let mut app = fresh_app();
    let _ = app.update(Message::SnapMarkerSizeChanged(20));
    assert_eq!(app.snap_marker_size, 20);
    let across = 2.0 * crate::ui::overlay::snap_marker_half_px(app.snap_marker_size);
    assert_eq!(across, 20.0, "the osnap box is the size the slider sets");

    let _ = app.update(Message::SnapMarkerSizeChanged(10));
    let across = 2.0 * crate::ui::overlay::snap_marker_half_px(app.snap_marker_size);
    assert_eq!(across, 10.0, "a smaller setting draws a smaller box");
}

#[test]
fn a_size_outside_the_slider_range_is_clamped_to_it() {
    let mut app = fresh_app();
    let _ = app.update(Message::SnapMarkerSizeChanged(99));
    assert_eq!(app.snap_marker_size, 20);
    let _ = app.update(Message::SnapMarkerSizeChanged(0));
    assert_eq!(app.snap_marker_size, 1);
}

#[test]
fn the_marker_size_persists_through_the_profile_and_an_older_profile_keeps_the_default() {
    let mut app = fresh_app();
    let _ = app.update(Message::SnapMarkerSizeChanged(16));
    let json = serde_json::to_string(&app.current_settings()).expect("settings serialize");
    let restored: UserSettings = serde_json::from_str(&json).expect("settings read back");
    let mut reopened = fresh_app();
    reopened.apply_settings(&restored);
    assert_eq!(reopened.snap_marker_size, 16);

    // A profile written before the setting existed has no such key.
    let mut older: serde_json::Value = serde_json::from_str(&json).expect("json value");
    older
        .as_object_mut()
        .expect("settings are an object")
        .remove("snap_marker_size");
    let older: UserSettings = serde_json::from_value(older).expect("older profile loads");
    assert_eq!(older.snap_marker_size, SNAP_MARKER_SIZE_DEFAULT);
}
