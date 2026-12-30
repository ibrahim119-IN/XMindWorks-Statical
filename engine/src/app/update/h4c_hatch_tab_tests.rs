//! H4-C item 1: the Pattern gallery. Its swatches send the controls the Hatch Creation tab always
//! sent, its scroll arrows move the strip within the catalog, and its gradient swatches answer the
//! gradient prompt as the typed name does. The tab also builds at narrow and wide widths.

use crate::app::{Message, OpenCADStudio};
use crate::modules::draw::draw::hatch::panel::{HatchControl, HatchField, HatchType};
use crate::scene::model::hatch_patterns::test_guard::SearchPathGuard;
use codec::entities::Line;
use codec::types::Vector3;
use codec::EntityType;
use iced::Size;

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

/// An app with HATCH running on the rectangle, so the Hatch Creation tab is on show.
fn hatch_running() -> OpenCADStudio {
    let mut app = fresh_app();
    add_rectangle(&mut app);
    let _ = app.update(Message::Command("HATCH".to_string()));
    app
}

fn press(app: &mut OpenCADStudio, control: HatchControl) {
    let _ = app.update(Message::HatchPanelControl(control));
}

fn prompt(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

#[test]
fn the_gallery_arrows_move_the_strip_within_the_catalog() {
    // The strip length reads the custom catalogue, which the H5 tests change under this lock.
    let _guard = SearchPathGuard::acquire();
    let mut app = hatch_running();
    assert!(app.ribbon.hatch_tab_selected(), "HATCH shows its tab");
    let len = app.ribbon.hatch_gallery_len();
    assert!(len > 6, "the catalog has more patterns than the strip shows");
    // The strip opens on the current pattern; the arrows are checked from the top.
    let _ = app.update(Message::HatchGalleryScroll(-10_000));
    assert_eq!(app.ribbon.hatch_gallery_first(), 0);

    let _ = app.update(Message::HatchGalleryScroll(-1));
    assert_eq!(app.ribbon.hatch_gallery_first(), 0, "the top arrow stops at the first swatch");

    let _ = app.update(Message::HatchGalleryScroll(1));
    assert_eq!(app.ribbon.hatch_gallery_first(), 1, "the down arrow moves the strip one swatch");

    let _ = app.update(Message::HatchGalleryScroll(10_000));
    assert_eq!(
        app.ribbon.hatch_gallery_first(),
        len - 6,
        "the strip stops with its last swatch at the end"
    );
}

#[test]
fn a_pattern_swatch_sends_the_same_pattern_control_as_the_typed_name() {
    let mut app = hatch_running();
    press(&mut app, HatchControl::Pattern("ANSI32".to_string()));
    let panel = app.ribbon.hatch_panel().expect("HATCH runs");
    assert_eq!(panel.pattern, "ANSI32", "the swatch picks the pattern");
    assert_eq!(panel.kind, HatchType::Pattern);

    // The swatch keeps the scale and the angle: the typed path answers those prompts with Enter.
    let mut typed = hatch_running();
    type_line(&mut typed, "P");
    type_line(&mut typed, "ANSI32");
    type_line(&mut typed, "");
    type_line(&mut typed, "");
    assert_eq!(
        typed.ribbon.hatch_panel().expect("HATCH runs").pattern,
        "ANSI32",
        "the typed name picks the same pattern"
    );
    assert_eq!(prompt(&app), prompt(&typed), "the swatch leaves the command where the typed name does");
}

#[test]
fn a_gradient_swatch_answers_the_gradient_prompt_as_the_typed_name_does() {
    let mut app = hatch_running();
    press(&mut app, HatchControl::Type(HatchType::Gradient));
    assert_eq!(app.ribbon.hatch_panel().expect("HATCH runs").kind, HatchType::Gradient);
    assert_eq!(app.ribbon.hatch_gallery_len(), 9, "a gradient hatch's gallery shows the nine gradients");

    press(&mut app, HatchControl::GradientName("GR_CYLIN".to_string()));

    let mut typed = hatch_running();
    press(&mut typed, HatchControl::Type(HatchType::Gradient));
    type_line(&mut typed, "GR_CYLIN");

    assert_eq!(prompt(&app), prompt(&typed), "the swatch and the typed gradient name lead to the same prompt");
    assert!(!prompt(&app).is_empty(), "the command takes the gradient");
}

#[test]
fn the_tab_builds_at_narrow_and_wide_widths() {
    let app = hatch_running();
    assert!(app.ribbon.hatch_tab_selected());
    for width in [320.0_f32, 640.0, 1600.0] {
        let ui = iced_test::simulator::Simulator::with_size(
            iced_test::core::Settings::default(),
            Size::new(width, 800.0),
            app.view_main(),
        );
        drop(ui);
    }
}

/// The transparency, angle, scale and colour the Properties panel shows for the running HATCH.
fn panel_values(app: &OpenCADStudio) -> (String, String, String, String) {
    let panel = app.ribbon.hatch_panel().expect("HATCH runs");
    (
        panel.transparency.clone(),
        panel.angle.clone(),
        panel.scale.clone(),
        panel.colour_word.clone(),
    )
}

#[test]
fn a_transparency_slider_applies_on_release_as_the_typed_value_does() {
    let mut app = hatch_running();
    // The slider drags the draft; its release submits it once.
    let before = app.ribbon.hatch_panel().expect("HATCH runs").transparency.clone();
    let _ = app.update(Message::HatchPanelDraft(HatchField::Transparency, "40".to_string()));
    assert_eq!(
        app.ribbon.hatch_panel().expect("HATCH runs").transparency,
        before,
        "a drag is not applied yet"
    );
    let _ = app.update(Message::HatchPanelSubmit(HatchField::Transparency));

    let mut typed = hatch_running();
    type_line(&mut typed, "T");
    type_line(&mut typed, "40");
    assert_eq!(
        app.ribbon.hatch_panel().expect("HATCH runs").transparency,
        typed.ribbon.hatch_panel().expect("HATCH runs").transparency,
        "the released slider is the typed transparency"
    );
}

#[test]
fn an_angle_slider_applies_on_release_as_the_typed_angle_does() {
    let mut app = hatch_running();
    let _ = app.update(Message::HatchPanelDraft(HatchField::Angle, "35".to_string()));
    let _ = app.update(Message::HatchPanelSubmit(HatchField::Angle));

    let mut typed = hatch_running();
    press(&mut typed, HatchControl::Field(HatchField::Angle, "35".to_string()));
    assert_eq!(panel_values(&app).1, panel_values(&typed).1, "the released slider is the typed angle");
}

#[test]
fn the_scale_spinner_steps_the_value_and_applies_it_as_the_typed_scale_does() {
    let mut app = hatch_running();
    let before = app.ribbon.hatch_panel().expect("HATCH runs").scale.clone();
    let _ = app.update(Message::HatchPanelStep(HatchField::Scale, 1));
    let stepped = app.ribbon.hatch_panel().expect("HATCH runs").scale.clone();
    assert_ne!(stepped, before, "the spinner changes the scale");

    let mut typed = hatch_running();
    let value: f64 = before.trim().parse().expect("the scale is a number");
    press(&mut typed, HatchControl::Field(HatchField::Scale, format!("{}", value * 1.1)));
    assert_eq!(
        stepped,
        typed.ribbon.hatch_panel().expect("HATCH runs").scale,
        "the spinner applies the scale a typed value of a tenth more gives"
    );
}

#[test]
fn the_colour_dropdown_opens_and_a_colour_item_sends_the_typed_colour() {
    let mut app = hatch_running();
    let _ = app.update(Message::ToggleRibbonDropdown("HATCH_COLOUR_DD".to_string()));
    assert_eq!(
        app.ribbon.open_dropdown.as_deref(),
        Some("HATCH_COLOUR_DD"),
        "the colour dropdown opens"
    );
    press(&mut app, HatchControl::Colour("red".to_string()));

    let mut typed = hatch_running();
    type_line(&mut typed, "CO");
    type_line(&mut typed, "red");
    assert_eq!(panel_values(&app).3, panel_values(&typed).3, "the colour item is the typed colour");
}

#[test]
fn a_transparency_choice_sends_the_typed_mode() {
    let mut app = hatch_running();
    press(&mut app, HatchControl::Field(HatchField::Transparency, "BYLAYER".to_string()));
    assert!(
        app.ribbon.hatch_panel().expect("HATCH runs").transparency.eq_ignore_ascii_case("ByLayer"),
        "the choice sets ByLayer"
    );
    let mut typed = hatch_running();
    type_line(&mut typed, "T");
    type_line(&mut typed, "BYLAYER");
    assert_eq!(
        app.ribbon.hatch_panel().expect("HATCH runs").transparency,
        typed.ribbon.hatch_panel().expect("HATCH runs").transparency,
        "the choice is the typed mode"
    );
}

#[test]
fn the_colour_window_answers_the_colour_prompt_with_the_picked_colour() {
    use crate::modules::draw::draw::hatch::panel::colour_answer;
    use codec::types::Color;
    assert_eq!(colour_answer(&Color::ByLayer).as_deref(), Some("BYLAYER"));
    assert_eq!(colour_answer(&Color::ByBlock).as_deref(), Some("BYBLOCK"));
    assert_eq!(colour_answer(&Color::Index(3)).as_deref(), Some("3"));
    assert_eq!(colour_answer(&Color::from_rgb(10, 20, 30)), None, "a truecolour has no answer at the prompt");
}

#[test]
fn a_gradient_colour_answer_outside_its_prompt_is_refused_and_changes_nothing() {
    let mut app = hatch_running();
    press(&mut app, HatchControl::Type(HatchType::Gradient));
    let before = app.ribbon.hatch_panel().expect("HATCH runs").clone();
    press(
        &mut app,
        HatchControl::GradientColour {
            second: false,
            answer: "red".to_string(),
        },
    );
    assert!(
        history_text(&app).contains("Set the gradient colours at the gradient prompts"),
        "{}",
        history_text(&app)
    );
    assert_eq!(app.ribbon.hatch_panel().expect("HATCH runs"), &before, "nothing changed");
}

fn history_text(app: &OpenCADStudio) -> String {
    app.command_line.history_plain_text()
}

/// An app with a hatch selected and no command, so the Hatch Editor tab is on show.
fn hatch_selected() -> OpenCADStudio {
    let mut app = fresh_app();
    add_rectangle(&mut app);
    let _ = app.update(Message::Command("HATCH".to_string()));
    type_line(&mut app, "50,30");
    type_line(&mut app, "");
    let i = app.active_tab;
    let hatch = app.tabs[i]
        .scene
        .document
        .entities()
        .find_map(|entity| match entity {
            EntityType::Hatch(_) => Some(entity.common().handle),
            _ => None,
        })
        .expect("the hatch");
    app.tabs[i].scene.deselect_all();
    app.tabs[i].scene.select_entity(hatch, false);
    app.refresh_properties();
    // A no-op message runs the panel syncs that follow every update.
    let _ = app.update(Message::Noop);
    app
}

#[test]
fn the_editor_tab_builds_at_narrow_and_wide_widths() {
    let app = hatch_selected();
    assert!(app.ribbon.hatch_panel().is_some(), "the Hatch Editor shows for the selected hatch");
    for width in [320.0_f32, 640.0, 1600.0] {
        let ui = iced_test::simulator::Simulator::with_size(
            iced_test::core::Settings::default(),
            Size::new(width, 800.0),
            app.view_main(),
        );
        drop(ui);
    }
}

#[test]
fn the_origin_position_use_current_sends_the_typed_origin_answer() {
    let mut app = hatch_running();
    press(&mut app, HatchControl::OriginCurrent);
    let mut typed = hatch_running();
    type_line(&mut typed, "O");
    type_line(&mut typed, "U");
    assert_eq!(prompt(&app), prompt(&typed), "Use current is the typed origin answer");
}

#[test]
fn close_ends_the_hatch_creation() {
    let mut app = hatch_running();
    assert!(app.tabs[app.active_tab].active_cmd.is_some(), "HATCH runs");
    press(&mut app, HatchControl::Close);
    assert!(app.tabs[app.active_tab].active_cmd.is_none(), "Close ends the HATCH command");
}

#[test]
fn the_gallery_opens_on_the_current_pattern() {
    let app = hatch_running();
    let index = crate::scene::model::hatch_patterns::catalog()
        .iter()
        .position(|entry| entry.name == "ANSI31")
        .expect("ANSI31 is in the catalog");
    assert_eq!(
        app.ribbon.hatch_gallery_first(),
        index.saturating_sub(1),
        "the strip opens with the current pattern second from the left"
    );
}

#[test]
fn use_current_transparency_shows_the_layers_effective_value() {
    let mut app = hatch_running();
    let panel = app.ribbon.hatch_panel().expect("HATCH runs");
    assert_eq!(panel.transparency, "use current", "the command takes the current transparency");
    assert_eq!(
        panel.transparency_effective.as_deref(),
        Some("0"),
        "the active layer's transparency is shown beside Use current"
    );

    // An explicit value replaces the current one, so there is no effective value beside it.
    press(&mut app, HatchControl::Field(HatchField::Transparency, "40".to_string()));
    assert_eq!(app.ribbon.hatch_panel().expect("HATCH runs").transparency_effective, None);
}
