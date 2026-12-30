//! U4: the command line after a refused entry, the POLYGON and ZOOM prompt
//! flows, and the LAYER option loop. Driven token by token through the
//! messages the window sends, the way a person types.
use super::{Message, OpenCADStudio};
use crate::app::test_outcome::{reply_ok};
use codec::{tables::Layer, EntityType};

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app
}

/// Types `text` the way the window does: the field is sent whole.
fn type_text(app: &mut OpenCADStudio, text: &str) {
    let value = format!("{}{}", app.command_line.input, text);
    let _ = app.update(Message::CommandInput(value));
}

/// Types `text` one keystroke at a time. Each keystroke sends the whole field.
/// With `select_first`, the first keystroke replaces a selected refused entry,
/// so the field reports only that character; otherwise it is appended.
fn type_keys(app: &mut OpenCADStudio, text: &str, select_first: bool) {
    for (n, ch) in text.chars().enumerate() {
        let value = if n == 0 && select_first {
            ch.to_string()
        } else {
            format!("{}{}", app.command_line.input, ch)
        };
        let _ = app.update(Message::CommandInput(value));
    }
}

fn press_space(app: &mut OpenCADStudio) {
    type_text(app, " ");
}

/// Enter on the command line.
fn press_enter(app: &mut OpenCADStudio) {
    let _ = app.update(Message::CommandSubmit);
}

fn prompt(app: &OpenCADStudio) -> String {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|cmd| cmd.prompt())
        .unwrap_or_default()
}

fn chips(app: &OpenCADStudio) -> Vec<String> {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|cmd| {
            cmd.options()
                .into_iter()
                .map(|option| option.keyword)
                .collect()
        })
        .unwrap_or_default()
}

fn error(app: &OpenCADStudio) -> String {
    app.command_line.last_error.clone().unwrap_or_default()
}

fn add_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let mut layer = Layer::new(name);
    layer.handle = app.tabs[i].scene.document.allocate_handle();
    let _ = app.tabs[i].scene.document.layers.add(layer);
}

fn current_layer(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .scene
        .document
        .header
        .current_layer_name
        .clone()
}

#[test]
fn refused_layer_name_is_replaced_by_the_next_typing() {
    // A refused name stays in the line for correction, but the next typed
    // character starts a fresh entry. Checked both when the field reports the
    // refused text selected (the window selects it) and when it is appended to.
    for select_first in [true, false] {
        let mut app = app();
        add_layer(&mut app, "Wall Layer");

        type_text(&mut app, "CLAYER");
        press_space(&mut app);
        assert!(
            prompt(&app).contains("new current layer name"),
            "{}",
            prompt(&app)
        );

        type_text(&mut app, "Wal Layer");
        press_enter(&mut app);
        assert!(error(&app).contains("Wal Layer"), "{}", error(&app));
        assert_eq!(
            app.command_line.input, "Wal Layer",
            "the refused name stays for correction"
        );
        assert!(
            prompt(&app).contains("new current layer name"),
            "same prompt: {}",
            prompt(&app)
        );

        type_keys(&mut app, "Wall Layer", select_first);
        assert_eq!(
            app.command_line.input, "Wall Layer",
            "select_first={select_first}"
        );
        press_enter(&mut app);
        assert_eq!(
            current_layer(&app),
            "Wall Layer",
            "select_first={select_first}"
        );
    }
}

/// Vertex (x, y) pairs of the last polyline committed to the drawing.
fn last_polyline(app: &OpenCADStudio) -> Vec<(f64, f64)> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::LwPolyline(polyline) => Some(
                polyline
                    .vertices
                    .iter()
                    .map(|v| (v.location.x, v.location.y))
                    .collect::<Vec<_>>(),
            ),
            _ => None,
        })
        .last()
        .expect("a committed POLYGON")
}

/// Types tokens as the window does: a space submits each token but the last,
/// which Enter submits.
fn type_tokens(app: &mut OpenCADStudio, tokens: &[&str]) {
    let last = tokens.len().saturating_sub(1);
    for (n, token) in tokens.iter().enumerate() {
        type_text(app, token);
        if n == last {
            press_enter(app);
        } else {
            press_space(app);
        }
    }
}

#[test]
fn polygon_typed_tokens_draw_six_vertices_on_radius_50() {
    let mut app = app();
    type_text(&mut app, "POLYGON");
    press_space(&mut app);
    assert!(prompt(&app).contains("number of sides"), "{}", prompt(&app));
    type_text(&mut app, "6");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("Specify center of polygon or [Edge]"),
        "{}",
        prompt(&app)
    );
    assert!(
        chips(&app).contains(&"EDGE".to_string()),
        "{:?}",
        chips(&app)
    );
    type_text(&mut app, "0,0");
    press_space(&mut app);
    assert!(prompt(&app).contains("Enter an option"), "{}", prompt(&app));
    assert!(
        chips(&app).contains(&"I".to_string())
            && chips(&app).contains(&"CIRCUMSCRIBED".to_string())
    );
    type_text(&mut app, "I");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("radius of circle"),
        "{}",
        prompt(&app)
    );
    type_text(&mut app, "50");
    press_enter(&mut app);

    let vertices = last_polyline(&app);
    assert_eq!(vertices.len(), 6, "{vertices:?}");
    for (x, y) in vertices {
        assert!(
            ((x * x + y * y).sqrt() - 50.0).abs() < 1e-9,
            "({x}, {y}) is off radius 50"
        );
    }
}

#[test]
fn polygon_circumscribed_token_puts_the_edges_on_radius_50() {
    let mut app = app();
    type_tokens(&mut app, &["POLYGON", "6", "0,0", "C", "50"]);
    let vertices = last_polyline(&app);
    assert_eq!(vertices.len(), 6, "{vertices:?}");
    // Circumscribed: the vertices sit at 50 / cos(30°), the edges touch radius 50.
    let vertex_radius = 50.0 / (std::f64::consts::PI / 6.0).cos();
    for (x, y) in vertices {
        assert!(
            ((x * x + y * y).sqrt() - vertex_radius).abs() < 1e-9,
            "({x}, {y})"
        );
    }
}

#[test]
fn polygon_edge_token_takes_two_endpoints_of_one_side() {
    let mut app = app();
    type_text(&mut app, "POLYGON");
    press_space(&mut app);
    type_text(&mut app, "6");
    press_space(&mut app);
    type_text(&mut app, "EDGE");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("first endpoint of edge"),
        "{}",
        prompt(&app)
    );
    type_text(&mut app, "0,0");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("second endpoint of edge"),
        "{}",
        prompt(&app)
    );
    type_text(&mut app, "10,0");
    press_enter(&mut app);
    let vertices = last_polyline(&app);
    assert_eq!(vertices.len(), 6, "{vertices:?}");
    assert!(vertices
        .iter()
        .any(|(x, y)| (x - 10.0).abs() < 1e-6 && y.abs() < 1e-6));
}

fn camera_distance(app: &OpenCADStudio) -> f32 {
    app.tabs[app.active_tab].scene.camera.borrow().distance
}

#[test]
fn zoom_prompt_lists_autocad_options_as_chips() {
    let mut app = app();
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    let prompt_text = prompt(&app);
    assert!(
        prompt_text.contains("Specify corner of window"),
        "{prompt_text}"
    );
    assert!(
        prompt_text.contains("[All/Center/Dynamic/Extents/Previous/Scale/Window/Object]"),
        "{prompt_text}"
    );
    let keys = chips(&app);
    for key in ["A", "C", "D", "E", "P", "S", "W", "O"] {
        assert!(keys.contains(&key.to_string()), "{key} is a chip: {keys:?}");
    }
}

/// The model view's centre and visible height, read through the app's camera.
fn view_centre_and_height(app: &OpenCADStudio) -> (glam::DVec3, f64) {
    let scene = &app.tabs[app.active_tab].scene;
    let camera = scene.camera.borrow();
    (camera.target, camera.ortho_size() as f64 * 2.0)
}

#[test]
fn zoom_center_token_by_token_sets_the_centre_and_the_height() {
    let mut app = app();
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "C");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("Specify center point"),
        "{}",
        prompt(&app)
    );
    type_text(&mut app, "50,30");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("Enter magnification or height"),
        "{}",
        prompt(&app)
    );
    type_text(&mut app, "100");
    press_enter(&mut app);
    assert!(!is_active(&app), "ZOOM Center ends after its height");

    let (centre, height) = view_centre_and_height(&app);
    assert!(
        (centre.x - 50.0).abs() < 1e-9 && (centre.y - 30.0).abs() < 1e-9,
        "{centre:?}"
    );
    assert!((height - 100.0).abs() < 1e-3, "view height {height}");
}

#[test]
fn zoom_center_enter_keeps_the_height_and_2x_halves_it() {
    let mut app = app();
    let (_, before) = view_centre_and_height(&app);

    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "C");
    press_space(&mut app);
    type_text(&mut app, "20,20");
    press_space(&mut app);
    press_enter(&mut app);
    let (centre, kept) = view_centre_and_height(&app);
    assert!(
        (centre.x - 20.0).abs() < 1e-9 && (centre.y - 20.0).abs() < 1e-9,
        "{centre:?}"
    );
    assert!(
        (kept - before).abs() < 1e-6,
        "Enter changed the height: {before} -> {kept}"
    );

    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "C");
    press_space(&mut app);
    type_text(&mut app, "20,20");
    press_space(&mut app);
    type_text(&mut app, "2X");
    press_enter(&mut app);
    let (_, halved) = view_centre_and_height(&app);
    assert!((halved - kept / 2.0).abs() < 1e-3, "2X: {kept} -> {halved}");
}

#[test]
fn zoom_enter_at_the_top_prompt_ends_quietly() {
    let mut app = app();
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    let revision = app.command_line.error_revision;
    press_enter(&mut app);
    assert!(!is_active(&app), "Enter ends ZOOM");
    assert_eq!(
        app.command_line.error_revision, revision,
        "Enter raised no error"
    );
}

#[test]
fn zoom_plain_number_scale_is_read_against_the_drawing_limits() {
    // Tall limits: the limits' height is the taller measure at this window's aspect.
    let mut app = app();
    {
        let header = &mut app.tabs[app.active_tab].scene.document.header;
        header.model_space_limits_min = codec::types::Vector2::new(0.0, 0.0);
        header.model_space_limits_max = codec::types::Vector2::new(100.0, 400.0);
    }
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "2");
    press_enter(&mut app);
    let (_, half) = view_centre_and_height(&app);
    assert!(
        (half - 200.0).abs() < 1e-3,
        "ZOOM 2 on limits 400 tall: {half}"
    );

    // Wide limits: the width over the window aspect is the taller measure.
    {
        let header = &mut app.tabs[app.active_tab].scene.document.header;
        header.model_space_limits_max = codec::types::Vector2::new(1000.0, 100.0);
    }
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "1");
    press_enter(&mut app);
    let (_, wide) = view_centre_and_height(&app);
    let aspect = 16.0 / 9.0; // the window's aspect when no frame has been drawn
    assert!(
        (wide - 1000.0 / aspect).abs() < 1e-3,
        "ZOOM 1 on wide limits: {wide}"
    );

    // nX stays relative to the current view.
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "2X");
    press_enter(&mut app);
    let (_, relative) = view_centre_and_height(&app);
    assert!(
        (relative - wide / 2.0).abs() < 1e-3,
        "2X relative: {wide} -> {relative}"
    );
}

#[test]
fn zoom_e_still_zooms_to_extents_and_2x_still_doubles_the_scale() {
    let mut app = app();
    reply_ok(&app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 100,100"}"#));
    // Zoom far out first, so ZOOM E has a visible change to make.
    app.tabs[app.active_tab].scene.zoom_camera(50.0);
    let zoomed_out = camera_distance(&app);

    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "E");
    press_enter(&mut app);
    assert!(!is_active(&app), "ZOOM E is one-shot");
    assert!(
        camera_distance(&app) < zoomed_out,
        "ZOOM E did not fit the extents"
    );

    let before = camera_distance(&app);
    type_text(&mut app, "ZOOM");
    press_space(&mut app);
    type_text(&mut app, "2X");
    press_enter(&mut app);
    assert!(!is_active(&app), "ZOOM 2X is one-shot");
    let after = camera_distance(&app);
    assert!(
        (after - before / 2.0).abs() < before * 1e-6,
        "2X: {before} -> {after}"
    );
}

fn is_active(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
}

fn has_layer(app: &OpenCADStudio, name: &str) -> bool {
    app.tabs[app.active_tab]
        .scene
        .document
        .layers
        .get(name)
        .is_some()
}

#[test]
fn layer_option_returns_to_the_option_prompt_until_enter_ends_it() {
    let mut app = app();
    type_text(&mut app, "LAYER");
    press_space(&mut app);
    assert!(prompt(&app).contains("Enter an option"), "{}", prompt(&app));

    type_text(&mut app, "M");
    press_space(&mut app);
    assert!(prompt(&app).contains("layer name"), "{}", prompt(&app));
    type_text(&mut app, "Wall Layer");
    press_enter(&mut app);
    assert!(has_layer(&app, "Wall Layer"));
    assert!(is_active(&app), "Make does not end the command");
    assert!(
        prompt(&app).contains("Enter an option"),
        "back at the option prompt: {}",
        prompt(&app)
    );

    type_text(&mut app, "S");
    press_space(&mut app);
    type_text(&mut app, "0");
    press_enter(&mut app);
    assert_eq!(app.tabs[app.active_tab].active_layer, "0");
    assert!(
        prompt(&app).contains("Enter an option"),
        "back at the option prompt: {}",
        prompt(&app)
    );

    press_enter(&mut app);
    assert!(!is_active(&app), "Enter at the option prompt ends LAYER");
    assert!(has_layer(&app, "Wall Layer"));
    assert_eq!(app.tabs[app.active_tab].active_layer, "0");
}

/// Escape with text typed on the command line while LINE runs cancels LINE at
/// once, clears the typed text and prints AutoCAD's `*Cancel*`, not the first
/// Escape clearing the text and a second one cancelling.
#[test]
fn esc_with_typed_text_cancels_the_running_command_at_once() {
    let mut app = app();
    type_text(&mut app, "LINE");
    press_space(&mut app);
    assert!(is_active(&app), "LINE is running");
    type_text(&mut app, "abc");
    assert!(!app.command_line.input.is_empty());

    let _ = app.update(Message::CommandEscape);

    assert!(!is_active(&app), "one Escape cancels LINE");
    assert!(app.command_line.input.is_empty(), "the typed text is cleared");
    let log = app.command_line.history_plain_text();
    assert!(log.contains("*Cancel*"), "{log}");
    assert!(!log.contains("Command cancelled."), "{log}");
}

/// A plain Escape while a command runs prints `*Cancel*` as well.
#[test]
fn esc_cancel_prints_autocad_star_cancel() {
    let mut app = app();
    type_text(&mut app, "LINE");
    press_space(&mut app);
    let _ = app.update(Message::CommandEscape);
    assert!(!is_active(&app));
    let log = app.command_line.history_plain_text();
    assert!(log.contains("*Cancel*"), "{log}");
    assert!(!log.contains("Command cancelled."), "{log}");
}

/// With nothing running, Escape over typed text only clears the text; it does
/// not print a cancel and does not touch the selection.
#[test]
fn esc_with_typed_text_and_no_command_only_clears_the_text() {
    let mut app = app();
    let i = app.active_tab;
    let handle = app.tabs[i].scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
        codec::types::Vector3::new(0.0, 0.0, 0.0),
        codec::types::Vector3::new(10.0, 0.0, 0.0),
    )));
    app.tabs[i].scene.select_entity(handle, false);
    type_text(&mut app, "abc");

    let _ = app.update(Message::CommandEscape);

    assert!(app.command_line.input.is_empty());
    assert!(!app.command_line.history_plain_text().contains("*Cancel*"));
    assert!(
        app.tabs[i].scene.selected.contains(&handle),
        "the selection survives an Escape that only clears text"
    );
}

/// Cancelling MOVE with typed text drops the pickfirst set, as the AutoCAD
/// capture shows (esc-after-move-clears-selection.png).
#[test]
fn esc_with_typed_text_cancels_move_and_clears_the_pickfirst_set() {
    let mut app = app();
    let i = app.active_tab;
    let handle = app.tabs[i].scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
        codec::types::Vector3::new(0.0, 0.0, 0.0),
        codec::types::Vector3::new(10.0, 0.0, 0.0),
    )));
    app.tabs[i].scene.select_entity(handle, false);
    type_text(&mut app, "MOVE");
    press_space(&mut app);
    assert!(is_active(&app), "MOVE is running: {}", prompt(&app));
    type_text(&mut app, "Dis");

    let _ = app.update(Message::CommandEscape);

    assert!(!is_active(&app));
    assert!(app.command_line.input.is_empty());
    assert!(app.tabs[i].scene.selected.is_empty(), "pickfirst set cleared");
    assert!(app.command_line.history_plain_text().contains("*Cancel*"));
}
