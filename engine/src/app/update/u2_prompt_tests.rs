//! U2: a name typed at a name prompt keeps its spaces and reaches the command
//! as one name, a misspelled name is refused by name and the same prompt stays,
//! and every keyword a prompt accepts is a chip. Driven token by token through
//! the messages the window sends.
use super::{Message, OpenCADStudio};
use codec::tables::{BlockRecord, Layer, LineType, TextStyle};

fn app() -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    app
}

/// Types `text` the way the window does: the field is sent whole, and a space
/// submits the token before it unless the prompt takes free text.
fn type_text(app: &mut OpenCADStudio, text: &str) {
    let value = format!("{}{}", app.command_line.input, text);
    let _ = app.update(Message::CommandInput(value));
}

fn press_space(app: &mut OpenCADStudio) {
    type_text(app, " ");
}

/// Enter on the command line.
fn press_enter(app: &mut OpenCADStudio) {
    let _ = app.update(Message::CommandSubmit);
}

fn clear_input(app: &mut OpenCADStudio) {
    let _ = app.update(Message::CommandInput(String::new()));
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
        .map(|cmd| cmd.options().into_iter().map(|option| option.keyword).collect())
        .unwrap_or_default()
}

fn is_active(app: &OpenCADStudio) -> bool {
    app.tabs[app.active_tab].active_cmd.is_some()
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

fn has_layer(app: &OpenCADStudio, name: &str) -> bool {
    let i = app.active_tab;
    app.tabs[i].scene.document.layers.get(name).is_some()
}

#[test]
fn text_style_name_keeps_its_space_and_a_wrong_name_keeps_the_prompt() {
    let mut app = app();
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .text_styles
        .add(TextStyle::new("My Style"))
        .expect("style added");

    type_text(&mut app, "TEXT");
    press_space(&mut app);
    assert!(prompt(&app).contains("start point"), "{}", prompt(&app));
    assert!(chips(&app).contains(&"ST".to_string()), "{:?}", chips(&app));

    type_text(&mut app, "ST");
    press_space(&mut app);
    assert!(app.is_free_text_active(), "the style name is free text");

    type_text(&mut app, "nosuch style");
    press_enter(&mut app);
    assert!(error(&app).contains("nosuch style"), "{}", error(&app));
    assert!(prompt(&app).contains("style name"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "my style");
    press_enter(&mut app);
    assert!(prompt(&app).contains("Current style: My Style"), "{}", prompt(&app));
    assert!(prompt(&app).contains("start point"), "{}", prompt(&app));
}

#[test]
fn block_name_with_a_space_is_one_name_and_a_wrong_one_keeps_the_prompt() {
    let mut app = app();
    let i = app.active_tab;
    let mut block = BlockRecord::new("Door Frame");
    block.handle = app.tabs[i].scene.document.allocate_handle();
    app.tabs[i]
        .scene
        .document
        .block_records
        .add(block)
        .expect("block added");

    type_text(&mut app, "-INSERT");
    press_space(&mut app);
    assert!(prompt(&app).contains("Enter block name"), "{}", prompt(&app));
    assert!(app.is_free_text_active(), "the block name is free text");

    type_text(&mut app, "door frmae");
    press_enter(&mut app);
    assert!(error(&app).contains("door frmae"), "{}", error(&app));
    assert!(prompt(&app).contains("Enter block name"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "door frame");
    press_enter(&mut app);
    assert!(prompt(&app).contains("insertion point"), "{}", prompt(&app));
}

#[test]
fn clayer_name_with_a_space_is_one_layer_and_a_wrong_one_keeps_the_prompt() {
    let mut app = app();
    let i = app.active_tab;
    add_layer(&mut app, "Wall Hatch");

    type_text(&mut app, "CLAYER");
    press_space(&mut app);
    assert!(prompt(&app).contains("new current layer name"), "{}", prompt(&app));

    type_text(&mut app, "Wal Hatch");
    press_enter(&mut app);
    assert!(error(&app).contains("Wal Hatch"), "{}", error(&app));
    assert!(prompt(&app).contains("new current layer name"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "wall hatch");
    press_enter(&mut app);
    assert_eq!(app.tabs[i].scene.document.header.current_layer_name, "Wall Hatch");
    assert!(!is_active(&app));
}

#[test]
fn rename_takes_spaced_names_and_refuses_a_wrong_type_or_name_and_keeps_asking() {
    let mut app = app();
    add_layer(&mut app, "Wall Hatch");
    add_layer(&mut app, "Walls");

    type_text(&mut app, "RENAME");
    press_space(&mut app);
    assert!(chips(&app).contains(&"LAYER".to_string()), "{:?}", chips(&app));

    type_text(&mut app, "LAYRE");
    press_space(&mut app);
    assert!(error(&app).contains("LAYRE"), "{}", error(&app));
    assert!(prompt(&app).contains("object type"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "LAYER");
    press_space(&mut app);
    assert!(prompt(&app).contains("current name"), "{}", prompt(&app));

    type_text(&mut app, "Wal Hatch");
    press_enter(&mut app);
    assert!(error(&app).contains("Wal Hatch"), "{}", error(&app));
    assert!(prompt(&app).contains("current name"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "Wall Hatch");
    press_enter(&mut app);
    assert!(prompt(&app).contains("\"Wall Hatch\" to:"), "{}", prompt(&app));

    type_text(&mut app, "Walls");
    press_enter(&mut app);
    assert!(error(&app).contains("Walls"), "{}", error(&app));
    assert!(prompt(&app).contains("to:"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "Wall Annex");
    press_enter(&mut app);
    assert!(has_layer(&app, "Wall Annex"));
    assert!(!has_layer(&app, "Wall Hatch"));
    assert!(!is_active(&app));
}

#[test]
fn linetype_set_takes_a_spaced_name_and_refuses_an_unloaded_one() {
    let mut app = app();
    let i = app.active_tab;
    app.tabs[i]
        .scene
        .document
        .line_types
        .add(LineType::new("Dash Dot"))
        .expect("linetype added");

    type_text(&mut app, "LINETYPE");
    press_space(&mut app);
    assert!(chips(&app).contains(&"SET".to_string()), "{:?}", chips(&app));

    type_text(&mut app, "SET");
    press_space(&mut app);
    assert!(prompt(&app).contains("linetype name"), "{}", prompt(&app));

    type_text(&mut app, "dash dott");
    press_enter(&mut app);
    assert!(error(&app).contains("dash dott"), "{}", error(&app));
    assert!(prompt(&app).contains("linetype name"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "dash dot");
    press_enter(&mut app);
    assert_eq!(app.tabs[i].scene.document.header.current_linetype_name, "Dash Dot");
    assert!(!is_active(&app));
}

#[test]
fn layer_name_prompts_refuse_a_wrong_layer_and_keep_asking() {
    let mut app = app();
    let i = app.active_tab;
    add_layer(&mut app, "Walls");
    add_layer(&mut app, "Wall Hatch");

    type_text(&mut app, "LAYER");
    press_space(&mut app);
    type_text(&mut app, "OFF");
    press_space(&mut app);
    assert!(prompt(&app).contains("layer name(s)"), "{}", prompt(&app));

    type_text(&mut app, "Walls, Wal");
    press_enter(&mut app);
    assert!(error(&app).contains("\"Wal\""), "{}", error(&app));
    assert!(prompt(&app).contains("layer name(s)"), "same prompt: {}", prompt(&app));
    let walls_off = app.tabs[i].scene.document.layers.get("Walls").expect("Walls").flags.off;
    assert!(!walls_off, "a refused list changes nothing");

    clear_input(&mut app);
    type_text(&mut app, "Walls, Wall Hatch");
    press_enter(&mut app);
    assert!(app.tabs[i].scene.document.layers.get("Walls").expect("Walls").flags.off);
    assert!(app.tabs[i].scene.document.layers.get("Wall Hatch").expect("Wall Hatch").flags.off);
    // The option is done and the menu asks again; only Enter ends LAYER.
    assert!(prompt(&app).contains("Enter an option"), "{}", prompt(&app));
    let _ = app.update(Message::CommandSubmit);
    assert!(!is_active(&app));
}

#[test]
fn wipeout_rectangular_is_a_chip_at_the_first_prompt_and_works() {
    let mut app = app();
    type_text(&mut app, "WIPEOUT");
    press_space(&mut app);
    assert!(prompt(&app).contains("Rectangular"), "{}", prompt(&app));
    assert!(chips(&app).contains(&"R".to_string()), "{:?}", chips(&app));

    type_text(&mut app, "R");
    press_space(&mut app);
    assert!(prompt(&app).contains("first corner"), "{}", prompt(&app));
}

#[test]
fn polygon_inscribed_is_a_chip_beside_circumscribed_and_edge() {
    // AutoCAD's order: the center prompt offers Edge, and the option prompt
    // that follows it offers Inscribed beside Circumscribed.
    let mut app = app();
    type_text(&mut app, "POLYGON");
    press_space(&mut app);
    type_text(&mut app, "6");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("center of polygon"),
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
    let keys = chips(&app);
    for key in ["I", "CIRCUMSCRIBED"] {
        assert!(keys.contains(&key.to_string()), "{key} is a chip: {keys:?}");
    }

    type_text(&mut app, "I");
    press_space(&mut app);
    assert!(
        prompt(&app).contains("radius of circle"),
        "{}",
        prompt(&app)
    );
}

#[test]
fn layer_lineweight_and_plot_answers_are_chips_and_a_wrong_value_keeps_the_prompt() {
    let mut app = app();
    let i = app.active_tab;
    add_layer(&mut app, "Walls");

    type_text(&mut app, "LAYER");
    press_space(&mut app);
    type_text(&mut app, "LWEIGHT");
    press_space(&mut app);
    assert!(prompt(&app).contains("lineweight"), "{}", prompt(&app));
    let keys = chips(&app);
    for key in ["Default", "0.25", "2.11"] {
        assert!(keys.contains(&key.to_string()), "{key} is a chip: {keys:?}");
    }

    type_text(&mut app, "0.33");
    press_space(&mut app);
    assert!(error(&app).contains("0.33"), "{}", error(&app));
    assert!(prompt(&app).contains("lineweight"), "same prompt: {}", prompt(&app));

    clear_input(&mut app);
    type_text(&mut app, "0.25");
    press_space(&mut app);
    type_text(&mut app, "Walls");
    press_enter(&mut app);
    let weight = app.tabs[i].scene.document.layers.get("Walls").expect("Walls").line_weight;
    assert_eq!(weight, codec::types::LineWeight::Value(25));
    // The answer is in: the menu asks again. Enter ends this LAYER.
    assert!(prompt(&app).contains("Enter an option"), "{}", prompt(&app));
    let _ = app.update(Message::CommandSubmit);

    type_text(&mut app, "LAYER");
    press_space(&mut app);
    type_text(&mut app, "PLOT");
    press_space(&mut app);
    let keys = chips(&app);
    for key in ["PLOT", "NO"] {
        assert!(keys.contains(&key.to_string()), "{key} is a chip: {keys:?}");
    }
    type_text(&mut app, "NO");
    press_space(&mut app);
    type_text(&mut app, "Walls");
    press_enter(&mut app);
    assert!(!app.tabs[i].scene.document.layers.get("Walls").expect("Walls").is_plottable);
    assert!(prompt(&app).contains("Enter an option"), "{}", prompt(&app));
    let _ = app.update(Message::CommandSubmit);
    assert!(!is_active(&app));
}

#[test]
fn a_bare_plus_or_minus_reaches_the_hatchedit_menu_as_typed() {
    // At a command prompt a typed + or - is not arithmetic: it is the menu's key.
    assert_eq!(crate::app::expr_eval::eval_to_string("+"), "+");
    assert_eq!(crate::app::expr_eval::eval_to_string("-"), "-");
}

/// A value prompt that takes a name or a search text keeps the whole answer,
/// spaces included, both typed and from a script line. The inline command then
/// reports the name it was given, not its first word.
#[test]
fn name_prompts_keep_their_spaces_typed_and_scripted() {
    for (command, answer) in [
        ("CDIMSTY", "Standard Metric"),
        ("LAYDEL", "Wall Lines"),
        ("ATTSYNC", "Door Frame"),
    ] {
        let mut typed = app();
        type_text(&mut typed, command);
        press_enter(&mut typed);
        assert!(is_active(&typed), "{command} opens its prompt");
        type_text(&mut typed, answer);
        press_enter(&mut typed);
        assert!(
            error(&typed).contains(answer),
            "typed {command}: {}",
            error(&typed)
        );

        let mut scripted = app();
        let _ = scripted.update(Message::ScriptLine(command.into()));
        let _ = scripted.update(Message::ScriptLine(answer.into()));
        assert!(error(&scripted).contains(answer), "scripted {command}: {}", error(&scripted));
    }
}
