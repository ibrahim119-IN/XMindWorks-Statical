//! H3-B item 1: HATCH's draw order, colour, layer and transparency options, fed one
//! token at a time as the keyboard feeds them. The AutoCAD references (scripts in
//! plan/autocad/scripts/h3b-probe*.scr, DXF in plan/autocad/ref) gave: HPDRAWORDER
//! 0 do not assign, 1 send to back, 2 bring to front, 3 send behind boundary
//! (default), 4 bring in front of boundary; transparency 50 writes 440 = 0x02000000
//! | 127 and 30 writes 178; background index 2 writes HATCHBACKGROUNDCOLOR 1071 =
//! -1023410174; layer and colour write as the hatch's own 8 and 62/420.

use crate::app::OpenCADStudio;
use crate::app::test_outcome::{refused, succeeds};
use crate::command::StepInput;
use crate::entities::hatch::background_color;
use crate::modules::draw::draw::hatch::{remembered_appearance, HatchTransparency};
use codec::entities::Circle;
use codec::objects::ObjectType;
use codec::tables::Layer;
use codec::types::{Color, Transparency, Vector3};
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

fn add_circle(app: &mut OpenCADStudio, centre: (f64, f64), radius: f64) -> Handle {
    let i = app.active_tab;
    let mut circle = Circle::new();
    circle.center = Vector3::new(centre.0, centre.1, 0.0);
    circle.radius = radius;
    let handle = app.tabs[i].scene.add_entity(EntityType::Circle(circle));
    app.tabs[i].scene.fit_all();
    handle
}

fn add_layer(app: &mut OpenCADStudio, name: &str) {
    let i = app.active_tab;
    let doc = &mut app.tabs[i].scene.document;
    let mut layer = Layer::new(name);
    layer.handle = doc.allocate_handle();
    let _ = doc.layers.add(layer);
}

/// Every HATCH in the drawing, in document order.
fn hatches(app: &OpenCADStudio) -> Vec<codec::entities::Hatch> {
    app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect()
}

/// The option chips of the active command, as (label, keyword) pairs.
fn chips(app: &OpenCADStudio) -> Vec<(String, String)> {
    let i = app.active_tab;
    app.tabs[i]
        .active_cmd
        .as_ref()
        .map(|command| {
            command
                .options()
                .into_iter()
                .map(|option| (option.label, option.keyword))
                .collect()
        })
        .unwrap_or_default()
}

fn prompt_of(app: &OpenCADStudio) -> String {
    app.tabs[app.active_tab]
        .active_cmd
        .as_ref()
        .map(|command| command.prompt())
        .unwrap_or_default()
}

/// The command-line texts reported since `before` entries were in the history.
fn reported_since(app: &OpenCADStudio, before: usize) -> Vec<String> {
    app.command_line.history[before..]
        .iter()
        .map(|entry| entry.text.clone())
        .collect()
}

fn pick(app: &mut OpenCADStudio, x: f64, y: f64) {
    succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(x, y, 0.0))));
}

fn enter(app: &mut OpenCADStudio) {
    succeeds(app, |a| a.feed_command(StepInput::Enter));
}

fn chip(label: &str, keyword: &str) -> (String, String) {
    (label.to_string(), keyword.to_string())
}

/// The top prompt's chips with draw order, colour, layer and transparency added to
/// AutoCAD's -HATCH set (ANnotative joins in H3-B item 2).
fn top_chips() -> Vec<(String, String)> {
    [
        ("Properties", "P"),
        ("Select objects", "S"),
        ("Draw boundary", "W"),
        ("Remove boundaries", "B"),
        ("Advanced", "A"),
        ("Draw order", "DR"),
        ("Origin", "O"),
        ("ANnotative", "AN"),
        ("Hatch color", "CO"),
        ("Layer", "LA"),
        ("Transparency", "T"),
        ("Inherit", "I"),
    ]
    .map(|(label, keyword)| chip(label, keyword))
    .to_vec()
}

/// The handles of the drawing's entities in draw order, lowest (drawn first) first.
/// A SortEntitiesTable entry replaces an entity's own handle as its key, as DRAWORDER
/// writes it.
fn draw_order(app: &OpenCADStudio) -> Vec<Handle> {
    let i = app.active_tab;
    let doc = &app.tabs[i].scene.document;
    let block = app.tabs[i].scene.current_layout_block_handle_pub();
    let overrides: rustc_hash::FxHashMap<u64, u64> = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::SortEntitiesTable(table) if table.block_owner_handle == block => Some(
                table
                    .entries()
                    .map(|entry| (entry.entity_handle.value(), entry.sort_handle.value()))
                    .collect(),
            ),
            _ => None,
        })
        .unwrap_or_default();
    let mut keyed: Vec<(u64, Handle)> = doc
        .entities()
        .map(|entity| {
            let handle = entity.common().handle;
            (overrides.get(&handle.value()).copied().unwrap_or(handle.value()), handle)
        })
        .collect();
    keyed.sort_by_key(|(key, _)| *key);
    keyed.into_iter().map(|(_, handle)| handle).collect()
}

fn position(order: &[Handle], handle: Handle) -> usize {
    order.iter().position(|h| *h == handle).expect("the entity is in the drawing")
}

/// The HATCH whose boundary is the circle at `centre`, found by its boundary handle.
fn hatch_handle(app: &OpenCADStudio) -> Handle {
    let doc = &app.tabs[app.active_tab].scene.document;
    doc.entities()
        .find_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.common.handle),
            _ => None,
        })
        .expect("one hatch")
}

fn background_raw(hatch: &codec::entities::Hatch) -> Option<i32> {
    let record = hatch.common.extended_data.get_record("HATCHBACKGROUNDCOLOR")?;
    record.values.iter().find_map(|value| match value {
        codec::xdata::XDataValue::Integer32(n) => Some(*n),
        _ => None,
    })
}

// AutoCAD: the draw order prompt's keys and the default it shows. HPDRAWORDER is
// remembered for the next HATCH, and its prompt shows the remembered value.
#[test]
fn draw_order_keys_are_autocad_keys_and_are_remembered() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    assert_eq!(chips(&app), top_chips(), "the top prompt offers the new options");
    assert!(
        prompt_of(&app).contains("DRaw order/Origin/ANnotative/hatch COlor/LAyer/Transparency"),
        "{}",
        prompt_of(&app)
    );
    succeeds(&mut app, |a| a.feed_active_cmd("D"));
    assert!(prompt_of(&app).contains("Enter draw order"), "{}", prompt_of(&app));
    assert!(prompt_of(&app).contains("<Send behind boundary>"), "the default is AutoCAD's 3");
    assert_eq!(
        chips(&app),
        vec![
            chip("Do not assign", "N"),
            chip("Send to back", "B"),
            chip("Bring to front", "F"),
            chip("Send behind boundary", "H"),
            chip("Bring in front of boundary", "D"),
        ]
    );
    let before = app.command_line.history.len();
    refused(&mut app, "\"X\" is not a draw order.", |a| a.feed_active_cmd("X"));
    assert!(
        reported_since(&app, before).iter().any(|text| text.contains("draw order")),
        "an unknown draw order is refused by name"
    );
    assert!(prompt_of(&app).contains("Enter draw order"), "still at the draw order prompt");
    succeeds(&mut app, |a| a.feed_active_cmd("B"));
    assert_eq!(chips(&app), top_chips(), "back at the top prompt");
    assert_eq!(
        app.tabs[i].scene.document.drawing_variable("HPDRAWORDER"),
        Some("1"),
        "Send to back is AutoCAD's 1"
    );
    enter(&mut app);

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("D"));
    assert!(prompt_of(&app).contains("<Send to back>"), "the next HATCH remembers it: {}", prompt_of(&app));
}

// AutoCAD: `C 1 .` (red, no background), then `C T 255,128,0 2` (truecolor with
// background index 2). The background index 2 writes 1071 = -1023410174.
#[test]
fn colour_and_background_prompts_follow_autocad_and_commit_the_colours() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    assert!(prompt_of(&app).contains("New color"), "{}", prompt_of(&app));
    assert_eq!(
        chips(&app),
        vec![chip("Truecolor", "T"), chip("COlorbook", "CO"), chip("Use current", ".")]
    );
    succeeds(&mut app, |a| a.feed_active_cmd("red"));
    assert!(prompt_of(&app).contains("New background color"), "{}", prompt_of(&app));
    assert_eq!(
        chips(&app),
        vec![chip("Truecolor", "T"), chip("COlorbook", "CO"), chip("None", ".")]
    );
    succeeds(&mut app, |a| a.feed_active_cmd("."));
    assert_eq!(chips(&app), top_chips(), "the background answer returns to the top prompt");
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].common.color, Color::Index(1), "red is ACI 1");
    assert_eq!(background_color(&committed[0]), None, "background None writes no record");

    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(prompt_of(&app).contains("Red,Green,Blue"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("255,128,0"));
    assert!(prompt_of(&app).contains("New background color"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed[0].common.color, Color::Rgb { r: 255, g: 128, b: 0 });
    assert_eq!(background_color(&committed[0]), Some(Color::Index(2)));
    assert_eq!(
        background_raw(&committed[0]),
        Some(-1023410174),
        "AutoCAD's HATCHBACKGROUNDCOLOR 1071 for index 2"
    );
}

// AutoCAD accepts ByLayer and ByBlock at the colour prompt; the hatch takes them.
#[test]
fn colour_accepts_bylayer_and_byblock_words() {
    for (word, expected) in [("bylayer", Color::ByLayer), ("byblock", Color::ByBlock)] {
        let mut app = fresh_app();
        add_circle(&mut app, (0.0, 0.0), 50.0);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("C"));
        succeeds(&mut app, |a| a.feed_active_cmd(word));
        succeeds(&mut app, |a| a.feed_active_cmd("."));
        pick(&mut app, 0.0, 0.0);
        enter(&mut app);
        assert_eq!(hatches(&app)[0].common.color, expected, "{word}");
    }
}

// The layer prompt takes a name with spaces; an unknown name is refused, and the
// refused answer changes neither the prompt nor the remembered layer.
#[test]
fn layer_prompt_takes_a_layer_name_and_refuses_an_unknown_one() {
    let mut app = fresh_app();
    add_layer(&mut app, "Sand layer");
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    assert!(prompt_of(&app).contains("Specify layer"), "{}", prompt_of(&app));
    let before = app.command_line.history.len();
    refused(&mut app, "HATCH: layer \"Nope\" does not exist.", |a| a.feed_active_cmd("Nope"));
    assert!(
        reported_since(&app, before).iter().any(|text| text.contains("does not exist")),
        "an unknown layer is refused by name"
    );
    assert!(prompt_of(&app).contains("Specify layer"), "still at the layer prompt");
    assert_eq!(app.tabs[i].scene.document.drawing_variable("HPLAYER"), None);
    succeeds(&mut app, |a| a.feed_active_cmd("sand LAYER"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    assert_eq!(hatches(&app)[0].common.layer, "Sand layer");
}

// AutoCAD: transparency 50 writes 440 = 0x02000000 | 127; 30 writes 178. The
// codec's from_percent rounds the same way AutoCAD does.
#[test]
fn transparency_takes_0_to_90_percent_as_autocad_writes_it() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(prompt_of(&app).contains("transparency value (0-90)"), "{}", prompt_of(&app));
    let before = app.command_line.history.len();
    refused(
        &mut app,
        "\"95\" is not a transparency: use ByLayer, ByBlock, 0 to 90, or . for use current.",
        |a| a.feed_active_cmd("95"),
    );
    assert!(
        reported_since(&app, before).iter().any(|text| text.contains("0 to 90")),
        "a value above 90 is refused"
    );
    succeeds(&mut app, |a| a.feed_active_cmd("50"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed[0].common.transparency, Transparency::from_percent(0.5));
    assert_eq!(Transparency::from_alpha_value(33554559), Transparency::Explicit(128), "AutoCAD 50");
    assert_eq!(Transparency::from_alpha_value(33554610), Transparency::Explicit(77), "AutoCAD 30");
}

// The hatch carries the layer, colour, transparency and background it was given,
// and HPDRAWORDER 1 (send to back) puts it under its circle.
#[test]
fn committed_hatch_takes_its_options_and_send_to_back_orders_it() {
    let mut app = fresh_app();
    add_layer(&mut app, "Sandlayer");
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    succeeds(&mut app, |a| a.feed_active_cmd("Sandlayer"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("."));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("50"));
    succeeds(&mut app, |a| a.feed_active_cmd("D"));
    succeeds(&mut app, |a| a.feed_active_cmd("B"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_eq!(committed[0].common.layer, "Sandlayer");
    assert_eq!(committed[0].common.color, Color::Index(1));
    assert_eq!(committed[0].common.transparency, Transparency::from_percent(0.5));
    let order = draw_order(&app);
    assert!(
        position(&order, hatch_handle(&app)) < position(&order, circle),
        "send to back draws the hatch first"
    );
    let doc = &app.tabs[i].scene.document;
    assert_eq!(doc.drawing_variable("HPLAYER"), Some("Sandlayer"));
    assert_eq!(doc.drawing_variable("HPDRAWORDER"), Some("1"));
}

// Behind boundary (AutoCAD's default) puts the hatch under its circle, and bring to
// front puts it over the circle again.
#[test]
fn behind_boundary_and_front_order_the_hatch_against_its_circle() {
    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let order = draw_order(&app);
    assert!(
        position(&order, hatch_handle(&app)) < position(&order, circle),
        "the default is send behind boundary"
    );

    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("D"));
    succeeds(&mut app, |a| a.feed_active_cmd("F"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let order = draw_order(&app);
    assert!(
        position(&order, hatch_handle(&app)) > position(&order, circle),
        "bring to front draws the hatch last"
    );
}

// Do not assign writes no draw order: the hatch stays where it was created.
#[test]
fn do_not_assign_leaves_the_draw_order_alone() {
    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("D"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let order = draw_order(&app);
    assert!(
        position(&order, hatch_handle(&app)) > position(&order, circle),
        "the hatch keeps its creation order"
    );
}

// A refused answer changes nothing: no drawing variable, no hatch.
#[test]
fn a_refused_option_changes_nothing() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    refused(&mut app, "HATCH: layer \"Nope\" does not exist.", |a| a.feed_active_cmd("Nope"));
    // The refused name keeps the layer prompt open; "." takes the current
    // layer and returns to the options.
    succeeds(&mut app, |a| a.feed_active_cmd("."));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    refused(
        &mut app,
        "\"abc\" is not a transparency",
        |a| a.feed_active_cmd("abc"),
    );
    assert_eq!(app.tabs[i].scene.document.drawing_variable("HPLAYER"), None);
    assert_eq!(app.tabs[i].scene.document.drawing_variable("HPTRANSPARENCY"), None);
    assert!(hatches(&app).is_empty());
}

// The next HATCH offers the colour, background, layer and transparency the last one
// set, as AutoCAD's system variables do.
#[test]
fn remembered_appearance_is_offered_at_the_next_hatch() {
    let mut app = fresh_app();
    add_layer(&mut app, "Sandlayer");
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    succeeds(&mut app, |a| a.feed_active_cmd("Sandlayer"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("50"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    assert!(prompt_of(&app).contains("<1 (red)>"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("1"));
    assert!(prompt_of(&app).contains("<2 (yellow)>"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    assert!(prompt_of(&app).contains("<Sandlayer>"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_active_cmd("Sandlayer"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    assert!(prompt_of(&app).contains("<50>"), "{}", prompt_of(&app));
}

// AutoCAD: `bylayer` at the transparency prompt writes no 440; `byblock` writes
// 440 = 0x01000000.
#[test]
fn transparency_words_take_bylayer_and_byblock_as_autocad() {
    for (word, expected) in [
        ("bylayer", Transparency::ByLayer),
        ("byblock", Transparency::ByBlock),
    ] {
        let mut app = fresh_app();
        add_circle(&mut app, (0.0, 0.0), 50.0);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("T"));
        succeeds(&mut app, |a| a.feed_active_cmd(word));
        assert_eq!(chips(&app), top_chips(), "{word}: back at the top prompt");
        pick(&mut app, 0.0, 0.0);
        enter(&mut app);
        assert_eq!(hatches(&app)[0].common.transparency, expected, "{word}");
    }
    assert_eq!(Transparency::from_alpha_value(16777216), Transparency::ByBlock, "AutoCAD byblock 440");
}

// The committed hatch's layer, colour, transparency, background and order survive a
// DXF and a DWG round trip, the drawing's remembered settings too, and the order
// table is written.
#[test]
fn committed_appearance_round_trips_through_dxf() {
    let mut app = fresh_app();
    add_layer(&mut app, "Sandlayer");
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("LA"));
    succeeds(&mut app, |a| a.feed_active_cmd("Sandlayer"));
    succeeds(&mut app, |a| a.feed_active_cmd("C"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("255,128,0"));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("T"));
    succeeds(&mut app, |a| a.feed_active_cmd("50"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let bytes = codec::DxfWriter::new(&app.tabs[i].scene.document)
        .write_to_vec()
        .expect("write DXF");
    let doc = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    let back: Vec<codec::entities::Hatch> = doc
        .entities()
        .filter_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .collect();
    assert_eq!(back.len(), 1);
    assert_eq!(back[0].common.layer, "Sandlayer");
    assert_eq!(back[0].common.color, Color::Rgb { r: 255, g: 128, b: 0 });
    assert_eq!(back[0].common.transparency, Transparency::from_percent(0.5));
    assert_eq!(background_color(&back[0]), Some(Color::Index(2)));
    assert!(
        doc.objects.values().any(|object| matches!(object, ObjectType::SortEntitiesTable(_))),
        "the draw order table is written"
    );
    let remembered = remembered_appearance(&doc);
    assert_eq!(remembered, remembered_appearance(&app.tabs[i].scene.document));
    assert_eq!(remembered.layer.as_deref(), Some("Sandlayer"));
    assert_eq!(remembered.transparency, Some(HatchTransparency::Percent(50.0)));

    let dwg = codec::DwgWriter::write_to_vec(&app.tabs[i].scene.document).expect("write DWG");
    let dwg = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    assert_eq!(remembered_appearance(&dwg), remembered, "the remembered settings in DWG");
    let dwg_hatch = dwg
        .entities()
        .find_map(|entity| match entity {
            EntityType::Hatch(hatch) => Some(hatch.clone()),
            _ => None,
        })
        .expect("the hatch in DWG");
    assert_eq!(dwg_hatch.common.layer, "Sandlayer");
    assert_eq!(dwg_hatch.common.color, Color::Rgb { r: 255, g: 128, b: 0 });
    assert_eq!(background_color(&dwg_hatch), Some(Color::Index(2)));
    assert_eq!(dwg_hatch.common.transparency, Transparency::from_percent(0.5));
}

/// A HATCH of the circle at the origin with ANSI31 at scale 2 and angle 30, on layer
/// Sandlayer in red, 50% transparent. The origin is set first when `origin` is given.
fn source_hatch(app: &mut OpenCADStudio, origin: Option<&str>) -> Handle {
    add_layer(app, "Sandlayer");
    add_circle(app, (0.0, 0.0), 50.0);
    succeeds(app, |a| a.run_command_line("HATCH"));
    succeeds(app, |a| a.feed_active_cmd("P"));
    succeeds(app, |a| a.feed_active_cmd("ANSI31"));
    succeeds(app, |a| a.feed_active_cmd("2"));
    succeeds(app, |a| a.feed_active_cmd("30"));
    succeeds(app, |a| a.feed_active_cmd("LA"));
    succeeds(app, |a| a.feed_active_cmd("Sandlayer"));
    succeeds(app, |a| a.feed_active_cmd("C"));
    succeeds(app, |a| a.feed_active_cmd("red"));
    succeeds(app, |a| a.feed_active_cmd("."));
    succeeds(app, |a| a.feed_active_cmd("T"));
    succeeds(app, |a| a.feed_active_cmd("50"));
    if let Some(point) = origin {
        succeeds(app, |a| a.feed_active_cmd("O"));
        succeeds(app, |a| a.feed_active_cmd("S"));
        succeeds(app, |a| a.feed_active_cmd(point));
        succeeds(app, |a| a.feed_active_cmd("N"));
    }
    pick(app, 0.0, 0.0);
    enter(app);
    hatch_handle(app)
}

fn hatch_pattern_origin_of(hatch: &codec::entities::Hatch) -> [f64; 2] {
    let origin = hatch.pattern_origin();
    [origin.x, origin.y]
}

// Inherit picks a hatch: the target takes its pattern, scale, angle, layer, colour and
// transparency. The origin answer that follows is "Use current origin" here.
#[test]
fn inherit_takes_the_picked_hatch_pattern_layer_colour_and_transparency() {
    let mut app = fresh_app();
    let source = source_hatch(&mut app, None);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("I"));
    assert!(prompt_of(&app).contains("Select a hatch to inherit"), "{}", prompt_of(&app));
    succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![source])));
    assert!(prompt_of(&app).contains("Use source hatch origin"), "{}", prompt_of(&app));
    assert_eq!(
        chips(&app),
        vec![chip("Use current origin", "U"), chip("Use source hatch origin", "S")]
    );
    succeeds(&mut app, |a| a.feed_active_cmd("U"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2);
    let target = &committed[1];
    assert_eq!(target.pattern.name, "ANSI31");
    assert!((target.pattern_scale - 2.0).abs() < 1.0e-9, "scale {}", target.pattern_scale);
    assert!(
        (target.pattern_angle - 30f64.to_radians()).abs() < 1.0e-6,
        "angle {}",
        target.pattern_angle
    );
    assert_eq!(target.common.layer, "Sandlayer");
    assert_eq!(target.common.color, Color::Index(1));
    assert_eq!(target.common.transparency, Transparency::from_percent(0.5));
}

// The origin answer decides whether the pattern keeps the source hatch's origin (5,5)
// or the current one (9,9, set in the command before the inherit).
#[test]
fn inherit_source_origin_keeps_the_source_hatch_origin() {
    for (answer, expected) in [("U", [9.0, 9.0]), ("S", [5.0, 5.0])] {
        let mut app = fresh_app();
        let source = source_hatch(&mut app, Some("5,5"));
        add_circle(&mut app, (200.0, 0.0), 50.0);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        succeeds(&mut app, |a| a.feed_active_cmd("O"));
        succeeds(&mut app, |a| a.feed_active_cmd("S"));
        succeeds(&mut app, |a| a.feed_active_cmd("9,9"));
        succeeds(&mut app, |a| a.feed_active_cmd("N"));
        succeeds(&mut app, |a| a.feed_active_cmd("I"));
        succeeds(&mut app, |a| a.feed_command(StepInput::SelectionComplete(vec![source])));
        succeeds(&mut app, |a| a.feed_active_cmd(answer));
        pick(&mut app, 200.0, 0.0);
        enter(&mut app);
        let committed = hatches(&app);
        assert_eq!(hatch_pattern_origin_of(&committed[1]), expected, "{answer}");
    }
}

// Inherit refuses a selection that holds no hatch, and stays at the top prompt.
#[test]
fn inherit_refuses_a_selection_without_a_hatch() {
    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("I"));
    let before = app.command_line.history.len();
    refused(&mut app, "Select a hatch object to inherit properties from.", |a| {
        a.feed_command(StepInput::SelectionComplete(vec![circle]))
    });
    assert!(
        reported_since(&app, before)
            .iter()
            .any(|text| text.contains("Select a hatch object")),
        "the refusal is named"
    );
    assert_eq!(chips(&app), top_chips());
}

// AutoCAD (plan/autocad/logs/h3a-q-originNo2.log): an origin set without storing it is the
// origin of the next HATCH in the same drawing session, and HPORIGIN stays 0,0.
#[test]
fn origin_set_without_storing_is_kept_for_the_next_hatch_in_the_session() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("10,20"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    succeeds(&mut app, |a| a.feed_active_cmd("U"));
    assert_eq!(chips(&app), top_chips(), "Use current origin keeps the session origin");
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2);
    for (index, hatch) in committed.iter().enumerate() {
        assert_eq!(hatch_pattern_origin_of(hatch), [10.0, 20.0], "hatch {index}");
    }
    assert_eq!(app.tabs[i].scene.document.hatch_origin(), [0.0, 0.0], "HPORIGIN stays");
}

// Undo takes back a HATCH that was given a draw order: the hatch goes and the order
// table is as it was (the commit keeps a structure snapshot for it).
#[test]
fn undo_takes_back_a_hatch_with_its_draw_order() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let before = draw_order(&app);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    assert_eq!(hatches(&app).len(), 1);
    app.undo_active_tab();
    assert!(hatches(&app).is_empty(), "undo removes the hatch");
    assert_eq!(draw_order(&app), before, "undo restores the draw order");
}

// AutoCAD: `AN` asks "Create annotative hatch [Yes/No]" (HPANNOTATIVE, default No); Yes
// makes the hatch annotative, and the next HATCH offers Yes.
#[test]
fn annotative_option_makes_the_hatch_annotative_and_is_remembered() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("AN"));
    assert!(prompt_of(&app).contains("Create annotative hatch"), "{}", prompt_of(&app));
    assert!(prompt_of(&app).contains("<No>"), "{}", prompt_of(&app));
    assert_eq!(chips(&app), vec![chip("Yes", "Y"), chip("No", "N")]);
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    assert_eq!(chips(&app), top_chips());
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let doc = &app.tabs[i].scene.document;
    let hatch = doc
        .entities()
        .find(|entity| matches!(entity, EntityType::Hatch(_)))
        .expect("one hatch");
    assert!(crate::scene::annotative::is_annotative(doc, hatch), "the hatch is annotative");
    assert_eq!(doc.drawing_variable("HPANNOTATIVE"), Some("1"));

    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("AN"));
    assert!(prompt_of(&app).contains("<Yes>"), "the next HATCH offers Yes: {}", prompt_of(&app));
}

/// The value the palette shows for `field` on `handle`, as the Properties panel builds
/// its sections.
fn palette_text(app: &OpenCADStudio, handle: Handle, field: &str) -> String {
    let entity = app.tabs[app.active_tab]
        .scene
        .document
        .get_entity(handle)
        .expect("the hatch");
    let sections = crate::scene::view::dispatch::properties_sectioned(handle, entity, &[]);
    sections
        .iter()
        .flat_map(|section| section.props.iter())
        .find(|property| property.field == field)
        .map(|property| match &property.value {
            crate::scene::model::object::PropValue::EditText(text) => text.clone(),
            other => panic!("{field} is not an edit row: {other:?}"),
        })
        .unwrap_or_else(|| panic!("the palette has no {field} row"))
}

fn palette_number(app: &OpenCADStudio, handle: Handle, field: &str) -> f64 {
    let text = palette_text(app, handle, field);
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .unwrap_or_else(|_| panic!("{field} shows {text:?}, not a number"))
}

// The palette's Origin X/Y show the hatch origin (what LIST and DXF give), and an edit
// moves the pattern with it: origin 200,0 by tokens, then X 205 puts the base at 205,0.
#[test]
fn palette_origin_shows_the_hatch_origin_and_an_edit_moves_the_pattern() {
    let mut app = fresh_app();
    add_circle(&mut app, (200.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("200,0"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let handle = hatch_handle(&app);
    assert_eq!(palette_number(&app, handle, "origin_x"), 200.0, "Origin X");
    assert_eq!(palette_number(&app, handle, "origin_y"), 0.0, "Origin Y");

    // The hatch is selected as a click selects it; the palette then shows its rows.
    app.tabs[i].scene.select_entity(handle, false);
    app.refresh_properties();
    app.tabs[i]
        .properties
        .edit_buf
        .insert(crate::ui::properties::FieldKey::Geom("origin_x"), "205".to_string());
    let _ = app.update(crate::app::Message::PropGeomCommit("origin_x"));
    assert_eq!(palette_number(&app, handle, "origin_x"), 205.0, "Origin X after the edit");
    let Some(EntityType::Hatch(hatch)) = app.tabs[i].scene.document.get_entity(handle) else {
        panic!("the hatch is stored")
    };
    assert_eq!(hatch_pattern_origin_of(hatch), [205.0, 0.0]);
    assert!(
        hatch.pattern.lines.iter().all(|line| (line.base_point.x - 205.0).abs() < 1.0e-9
            && line.base_point.y.abs() < 1.0e-9),
        "every pattern line is based at 205,0"
    );
}

/// The pattern lines of a hatch as (angle, base x, base y, offset x, offset y).
fn pattern_lines(hatch: &codec::entities::Hatch) -> Vec<(f64, f64, f64, f64, f64)> {
    hatch
        .pattern
        .lines
        .iter()
        .map(|line| {
            (
                line.angle,
                line.base_point.x,
                line.base_point.y,
                line.offset.x,
                line.offset.y,
            )
        })
        .collect()
}

// AutoCAD remembers HPNAME, HPANG, HPSCALE, HPSPACE and HPDOUBLE: after P U 45 2 Y and a
// commit, the next HATCH's prompts show _USER, 45, 2 and Yes, and Enter through them
// makes the same lines.
#[test]
fn user_defined_settings_are_remembered_and_enter_through_makes_the_same_lines() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("U"));
    succeeds(&mut app, |a| a.feed_active_cmd("45"));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("Y"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let first = hatches(&app)[0].clone();
    assert_eq!(first.pattern.name, "_USER");
    assert!(first.is_double);
    assert_eq!(pattern_lines(&first).len(), 2);

    let doc = &app.tabs[i].scene.document;
    assert_eq!(doc.drawing_variable("HPNAME"), Some("_USER"));
    assert_eq!(doc.drawing_variable("HPSPACE"), Some("2"));
    assert_eq!(doc.drawing_variable("HPDOUBLE"), Some("1"));
    assert!(
        (doc.drawing_variable("HPANG").unwrap().parse::<f64>().unwrap() - 45f64.to_radians()).abs()
            < 1.0e-6
    );

    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    assert!(prompt_of(&app).contains("<_USER>"), "{}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("<45"), "the angle: {}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("<2>"), "the spacing: {}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("<Yes>"), "the double: {}", prompt_of(&app));
    enter(&mut app);
    assert_eq!(chips(&app), top_chips(), "back at the top prompt");
    pick(&mut app, 200.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 2);
    assert_eq!(pattern_lines(&committed[1]), pattern_lines(&first), "the same lines");
    assert_eq!(committed[1].pattern.name, "_USER");
    assert!(committed[1].is_double);

    // The drawing keeps the remembered settings through DXF and DWG.
    let doc = &app.tabs[i].scene.document;
    let remembered = crate::modules::draw::draw::hatch::remembered_appearance(doc);
    let bytes = codec::DxfWriter::new(doc).write_to_vec().expect("write DXF");
    let back = codec::DxfReader::from_reader(std::io::Cursor::new(bytes))
        .expect("open DXF")
        .read()
        .expect("read DXF");
    assert_eq!(crate::modules::draw::draw::hatch::remembered_appearance(&back), remembered);
    let dwg = codec::DwgWriter::write_to_vec(doc).expect("write DWG");
    let dwg = codec::DwgReader::from_stream(std::io::Cursor::new(dwg))
        .read()
        .expect("read DWG");
    assert_eq!(crate::modules::draw::draw::hatch::remembered_appearance(&dwg), remembered);
}

// A catalog pattern's scale and angle are remembered too: the next HATCH's prompts show
// ANSI31, 2 and 30.
#[test]
fn catalog_pattern_settings_are_remembered_for_the_next_hatch() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    succeeds(&mut app, |a| a.feed_active_cmd("ANSI31"));
    succeeds(&mut app, |a| a.feed_active_cmd("2"));
    succeeds(&mut app, |a| a.feed_active_cmd("30"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("P"));
    assert!(prompt_of(&app).contains("<ANSI31>"), "{}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("<2>"), "the scale: {}", prompt_of(&app));
    enter(&mut app);
    assert!(prompt_of(&app).contains("<30"), "the angle: {}", prompt_of(&app));
}

// AutoCAD (cancel probe): O S 10,20 N, then the HATCH is cancelled; the next HATCH reads
// 0,0, so a cancelled HATCH does not keep the origin it set.
#[test]
fn origin_set_by_a_cancelled_hatch_is_not_kept_for_the_next_one() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_circle(&mut app, (200.0, 0.0), 50.0);
    let i = app.active_tab;
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("O"));
    succeeds(&mut app, |a| a.feed_active_cmd("S"));
    succeeds(&mut app, |a| a.feed_active_cmd("10,20"));
    succeeds(&mut app, |a| a.feed_active_cmd("N"));
    succeeds(&mut app, |a| a.feed_command(StepInput::Escape));
    assert!(app.tabs[i].active_cmd.is_none(), "the cancelled HATCH is gone");
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1);
    assert_eq!(hatch_pattern_origin_of(&committed[0]), [0.0, 0.0], "the origin is not kept");
}

// H3-C item 0: every top-level keyword takes AutoCAD's capital-letter abbreviation
// and its one-word full name, typed on the command line and submitted with Enter (a
// space would submit a multi-word name in two steps, as AutoCAD does). A region is
// picked first so Remove boundaries has something to remove. Each word opens its
// prompt (or runs its action) without a refusal.
#[test]
fn top_prompt_keywords_take_their_capital_letters_and_words() {
    for word in [
        "P", "PROPERTIES", "S", "SELECT", "W", "BOUNDARY", "B", "REMOVE", "A", "ADVANCED",
        "DR", "DRAWORDER", "O", "ORIGIN", "AN", "ANNOTATIVE", "CO", "COLOR", "COLOUR", "LA",
        "LAYER", "T", "TRANSPARENCY",
    ] {
        let mut app = fresh_app();
        let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
        // The circle is selected, so it is the object boundary Remove boundaries takes.
        let i = app.active_tab;
        app.tabs[i].scene.select_entity(circle, false);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        pick(&mut app, 0.0, 0.0);
        let top = prompt_of(&app);
        // The picked region is what Undo offers (the prompt does not count regions).
        assert!(chips(&app).contains(&chip("Undo", "U")), "{top}");
        app.command_line.last_error = None;
        let _ = app.update(crate::app::Message::CommandInput(word.into()));
        let _ = app.update(crate::app::Message::CommandSubmit);
        assert_eq!(app.command_line.last_error, None, "{word} is refused");
        assert_ne!(prompt_of(&app), top, "{word} opens its prompt");
    }
}

// The chip keywords are the capital letters the prompt shows, so a click and a typed
// letter take the same path.
#[test]
fn top_chips_carry_the_capital_letters() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    let keywords: Vec<String> = chips(&app).into_iter().map(|(_, keyword)| keyword).collect();
    for expected in ["P", "S", "W", "B", "A", "DR", "O", "AN", "CO", "LA", "T", "I", "U"] {
        assert!(keywords.iter().any(|keyword| keyword == expected), "{expected} in {keywords:?}");
    }
}

/// A chip click, as the button sends it: `Message::CommandOptionPick`.
fn click_chip(app: &mut OpenCADStudio, keyword: &str) {
    let _ = app.update(crate::app::Message::CommandOptionPick(keyword.to_string()));
}

// H3-C item 0 (GUI path): every top-level chip opens its sub-prompt when clicked.
// The chips are read from the running command, so a chip cannot be listed without
// working. Accept (Enter) is left out: it finishes the command.
#[test]
fn every_top_chip_click_opens_its_sub_prompt() {
    let offered: Vec<(String, String)> = {
        let mut app = fresh_app();
        let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
        let i = app.active_tab;
        app.tabs[i].scene.select_entity(circle, false);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        pick(&mut app, 0.0, 0.0);
        chips(&app)
    };
    assert!(offered.len() >= 12, "{offered:?}");
    for (label, keyword) in offered {
        if keyword.is_empty() {
            continue;
        }
        let mut app = fresh_app();
        let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
        let i = app.active_tab;
        app.tabs[i].scene.select_entity(circle, false);
        succeeds(&mut app, |a| a.run_command_line("HATCH"));
        pick(&mut app, 0.0, 0.0);
        // A chip's click changes the prompt or the chips. Undo changes neither (the prompt does
        // not count the regions, and the object region stays), so it is checked by the region
        // it takes back: a second Undo finds nothing left.
        let top = (prompt_of(&app), chips(&app));
        app.command_line.last_error = None;
        click_chip(&mut app, &keyword);
        assert_eq!(app.command_line.last_error, None, "{label} ({keyword}) click is refused");
        if keyword == "U" {
            click_chip(&mut app, &keyword);
            assert_eq!(
                app.command_line.last_error.as_deref(),
                Some("Nothing to undo."),
                "{label} takes back the picked region"
            );
        } else {
            assert_ne!((prompt_of(&app), chips(&app)), top, "{label} ({keyword}) click does nothing");
        }
    }
}

// H3-C item 0 (GUI path): the Draw order chip is DR and opens the draw order prompt.
#[test]
fn draw_order_chip_opens_the_draw_order_prompt() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    assert!(chips(&app).contains(&chip("Draw order", "DR")), "{:?}", chips(&app));
    click_chip(&mut app, "DR");
    assert!(prompt_of(&app).contains("Enter draw order"), "{}", prompt_of(&app));
    assert!(chips(&app).contains(&chip("Send to back", "B")), "{:?}", chips(&app));
}

// H3-C item 0 (command-line path): a layer name with a space is one name. Typed
// letter by letter through the command line, the Space is a character of the name
// and Enter takes the whole of it.
#[test]
fn hatch_layer_name_with_a_space_is_typed_as_one_name() {
    let mut app = fresh_app();
    add_circle(&mut app, (0.0, 0.0), 50.0);
    add_layer(&mut app, "Wall Layer");
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    pick(&mut app, 0.0, 0.0);
    let _ = app.update(crate::app::Message::CommandInput("LA".into()));
    let _ = app.update(crate::app::Message::CommandSubmit);
    assert!(prompt_of(&app).contains("Specify layer"), "{}", prompt_of(&app));
    for letter in "Wall".chars() {
        let typed = format!("{}{letter}", app.command_line.input);
        let _ = app.update(crate::app::Message::CommandInput(typed));
    }
    let _ = app.update(crate::app::Message::CommandSpace);
    assert_eq!(app.command_line.input, "Wall ", "the space stays in the name");
    for letter in "Layer".chars() {
        let typed = format!("{}{letter}", app.command_line.input);
        let _ = app.update(crate::app::Message::CommandInput(typed));
    }
    let _ = app.update(crate::app::Message::CommandSubmit);
    assert!(chips(&app).starts_with(&top_chips()), "the layer answer returns to the top prompt: {:?}", chips(&app));
    enter(&mut app);
    assert_eq!(hatches(&app).len(), 1);
    assert_eq!(hatches(&app)[0].common.layer, "Wall Layer");
}

// HATCH's draw order placement is not the DRAWORDER command: after a HATCH is committed the command
// line has no DRAWORDER line, and the hatch still sits behind its boundary (HPDRAWORDER 3).
#[test]
fn hatch_creation_is_silent_about_draw_order_and_stays_behind_the_boundary() {
    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    succeeds(&mut app, |a| a.run_command_line("HATCH"));
    succeeds(&mut app, |a| a.feed_active_cmd("0,0"));
    enter(&mut app);
    let committed = hatches(&app);
    assert_eq!(committed.len(), 1, "one hatch");
    let hatch = committed[0].common.handle;
    let echoed: Vec<String> = app
        .command_line
        .history
        .iter()
        .map(|entry| entry.text.clone())
        .filter(|text| text.contains("DRAWORDER"))
        .collect();
    assert!(echoed.is_empty(), "no DRAWORDER line after HATCH: {echoed:?}");
    let order = draw_order(&app);
    let position = |handle| order.iter().position(|h| *h == handle).expect("in the draw order");
    assert!(position(hatch) < position(circle), "behind the boundary");
}

// The DRAWORDER command still reports what it did.
#[test]
fn drawOrder_command_still_reports_its_move() {
    let mut app = fresh_app();
    let circle = add_circle(&mut app, (0.0, 0.0), 50.0);
    let i = app.active_tab;
    app.tabs[i].scene.select_entity(circle, false);
    succeeds(&mut app, |a| a.run_command_line("DRAWORDER B"));
    let texts: Vec<String> = app.command_line.history.iter().map(|entry| entry.text.clone()).collect();
    assert!(
        texts.iter().any(|text| text.ends_with("DRAWORDER: moved 1 entities to back.")),
        "the DRAWORDER command echoes its move: {texts:?}"
    );
}
