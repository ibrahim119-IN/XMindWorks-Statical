//! T6-X4 corpus generator. Env-guarded: nothing happens unless `TYREX_T6X4_CORPUS`
//! names an output folder. Run it with
//!   TYREX_T6X4_CORPUS=<folder> cargo test --lib t6x4_corpus -- --nocapture
//! It builds one drawing per area plus one "everything" drawing. Every drawing is
//! built only through TYREX's own paths: command lines (`run`), the control layer
//! (`start`/`input`, `entities_create`, `block_define`, `group_create`,
//! `layout_create`, `page_setup_set`) and the save op. No DXF or DWG is written by
//! hand. Each drawing is saved as DWG 2018, DWG 2010, DXF 2018 and DXF 2000 by the
//! save op; `manifest.tsv` records what each save reported as dropped, and every
//! command line or save that did not complete is listed when the run ends.
//!
//! Answers for a multi-step command (`steps`): `""` is Enter (the default), `"#<hex>:<x>,<y>"`
//! picks an entity at a point, `"=<text>"` types a whole text line, and any other
//! answer is typed as one token (a point, a value or a keyword).
use super::OpenCADStudio;
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};

/// Save targets: (name, extension, target version).
const FORMATS: [(&str, &str, &str); 4] = [
    ("dwg2018", "dwg", "AC1032"),
    ("dwg2010", "dwg", "AC1024"),
    ("dxf2018", "dxf", "AC1032"),
    ("dxf2000", "dxf", "AC1015"),
];

/// One step of an area: a command line run as one (`Line`), a command answered
/// step by step (`Steps`), or one control request (`Control`).
enum Step {
    Line(&'static str),
    Steps(&'static str, Vec<&'static str>),
    Control(Value),
    Table,
    /// One step through the app's own messages (a layer-panel selection, a
    /// Properties colour pick). Returns the failure to record, if any.
    Ui(fn(&mut OpenCADStudio) -> Result<(), String>),
}

/// The areas, each the steps that build one drawing. The "everything" drawing runs
/// all of them in one drawing, in this order.
fn areas() -> Vec<(&'static str, Vec<Step>)> {
    vec![
        (
            "geometry",
            vec![
                Step::Line("LINE 0,0 100,0 100,80"),
                Step::Line("ARC 150,0 175,25 200,0"),
                Step::Line("CIRCLE 250,40 30"),
                Step::Line("ELLIPSE 320,40 380,40 320,58"),
                Step::Line("SPLINE 420,0 440,30 470,10 500,40"),
                Step::Line("PLINE 520,0 W 2 2 600,0 A 620,20 L 600,40 520,40 C"),
            ],
        ),
        (
            "layers",
            vec![
                Step::Line("LAYER NEW WALLS"),
                Step::Line("LAYER NEW DIMS"),
                Step::Line("LAYER NEW HATCH"),
                Step::Line("LAYER NEW HIDDEN"),
                Step::Line("LAYER COLOR WALLS 1"),
                Step::Line("LAYER COLOR DIMS 3"),
                Step::Line("LAYER COLOR HATCH 4"),
                Step::Line("LAYER LWEIGHT 0.50 WALLS"),
                Step::Line("LAYER LTYPE DASHED HIDDEN"),
            ],
        ),
        (
            "hatch",
            vec![
                Step::Line("CIRCLE 0,0 40"),
                Step::Line("CIRCLE 0,0 15"),
                Step::Steps("HATCH", vec!["30,0", "ANSI31", "2", "45"]),
                Step::Line("CIRCLE 120,0 20"),
                Step::Steps("HATCH", vec!["120,0", "SOLID"]),
            ],
        ),
        (
            "text",
            vec![
                Step::Control(json!({"op": "entities_create", "entities": [
                    {"type": "TEXT", "position": [0, 0, 0], "value": "Hello TYREX", "height": 2.5}
                ]})),
                Step::Control(json!({"op": "entities_create", "entities": [
                    {"type": "MTEXT", "position": [0, -20, 0], "value": "Line one\\PLine two", "height": 2.5, "width": 60}
                ]})),
            ],
        ),
        (
            "dimensions",
            vec![
                Step::Line("LINE 0,0 100,0"),
                Step::Line("LINE 100,0 100,60"),
                Step::Line("CIRCLE 50,30 20"),
                Step::Steps("DIMALIGNED", vec!["0,0", "100,60", "70,-20"]),
                Step::Steps("DIMLINEAR", vec!["#1:50,0", "50,-15"]),
                Step::Steps("DIMRADIUS", vec!["#3:50,30", "40,60"]),
            ],
        ),
        (
            "blocks",
            vec![
                Step::Line("LINE 0,0 10,0"),
                Step::Line("CIRCLE 5,5 4"),
                Step::Control(
                    json!({"op": "block_define", "name": "T6X4TILE", "handles": ["#1", "#2"], "base": [0, 0, 0]}),
                ),
                Step::Steps("-INSERT", vec!["T6X4TILE", "200,0"]),
            ],
        ),
        (
            "groups",
            vec![
                Step::Line("LINE 0,0 10,0"),
                Step::Line("LINE 10,0 10,10"),
                Step::Control(
                    json!({"op": "group_create", "name": "T6X4GROUP", "handles": ["#1", "#2"]}),
                ),
            ],
        ),
        (
            "layouts",
            vec![
                Step::Control(json!({"op": "layout_create", "name": "T6X4A4"})),
                Step::Control(
                    json!({"op": "page_setup_set", "layout": "T6X4A4", "paper": "ISO_A4_(210.00_x_297.00_MM)", "scale": "1:1"}),
                ),
            ],
        ),
        (
            "views",
            vec![Step::Line("UCS O 10,10"), Step::Line("VIEW S T6X4VIEW")],
        ),
        (
            "regions",
            vec![
                Step::Line("CIRCLE 0,0 20"),
                Step::Steps("REGION", vec!["#1:0,0"]),
                Step::Steps("WIPEOUT", vec!["40,0", "70,0", "70,30", "40,30", "C"]),
            ],
        ),
        (
            "leaders",
            vec![
                Step::Steps("LEADER", vec!["10,10", "30,30", "40,30", "", "=Note"]),
                Step::Steps("MLEADER", vec!["10,60", "30,80"]),
            ],
        ),
        ("tables", vec![Step::Table]),
        (
            "attributes",
            vec![
                Step::Steps("-ATTDEF", vec!["", "TAG1", "Value", "", "0,0", "2.5", "0"]),
                Step::Line("CIRCLE 10,10 5"),
                Step::Control(
                    json!({"op": "block_define", "name": "T6X4ATTR", "handles": ["#1", "#2"], "base": [0, 0, 0]}),
                ),
                Step::Steps("-INSERT", vec!["T6X4ATTR", "200,0", "", "", "=A1"]),
            ],
        ),
        (
            "nested",
            vec![
                Step::Line("LINE 0,0 10,0"),
                Step::Control(
                    json!({"op": "block_define", "name": "T6X4LEAF", "handles": ["#1"], "base": [0, 0, 0]}),
                ),
                Step::Steps("-INSERT", vec!["T6X4LEAF", "0,20"]),
                Step::Control(
                    json!({"op": "block_define", "name": "T6X4NEST", "handles": ["#2"], "base": [0, 0, 0]}),
                ),
                Step::Steps("-INSERT", vec!["T6X4NEST", "100,0"]),
            ],
        ),
        (
            "dynamic",
            vec![
                Step::Line("LINE 0,0 10,0"),
                Step::Control(
                    json!({"op": "block_define", "name": "T6X4DYN", "handles": ["#1"], "base": [0, 0, 0]}),
                ),
                Step::Steps("-INSERT", vec!["T6X4DYN", "0,0"]),
                Step::Line("BEDIT_BEGIN:#insert"), // BEDIT_BEGIN takes the decimal handle
                Step::Line("BPARAMETER LINEAR 0,0 600,0 300,60"),
                Step::Line("BPARAMETER VISIBILITY N Size 0,40"),
                Step::Line("BSAVE"),
                Step::Line("BEDIT_DISCARD"),
            ],
        ),
        (
            "layer_colours",
            vec![
                Step::Line("LAYER NEW T6X6TINT"),
                Step::Line("LAYER NEW T6X6ACI"),
                Step::Line("LAYER COLOR T6X6ACI 3"),
                Step::Ui(|app| layer_true_colour(app, "T6X6TINT", 0x0033_66CC)),
                Step::Ui(|app| layer_transparency(app, "T6X6TINT", "40")),
                Step::Line("LAYER SET T6X6TINT"),
                Step::Line("LINE 0,0 60,0"),
                Step::Line("LINE 0,10 60,10"),
                Step::Control(json!({"op": "select", "handles": ["#1"]})),
                Step::Ui(|app| entity_true_colour(app, 0x00CC_3300)),
            ],
        ),
        (
            "images",
            vec![Step::Control(json!({
                "op": "embed_image", "path": "{IMAGE}", "linked": true,
                "at": [0, 0, 0], "width": 40
            }))],
        ),
        (
            "mtext",
            vec![
                Step::Steps("MTEXT", vec!["0,0", "C", "S", "2", "30", "5", "60,40"]),
                Step::Ui(|app| type_mtext(app, &["Static column one", "Static column two"])),
                Step::Steps("MTEXT", vec!["100,0", "C", "D", "3", "20", "4", "160,40"]),
                Step::Ui(|app| type_mtext(app, &["Dynamic column one"])),
                Step::Steps("MTEXT", vec!["200,0", "240,40"]),
                Step::Ui(|app| type_mtext_lists(app)),
                Step::Control(json!({"op": "entities_create", "entities": [
                    {"type": "MTEXT", "position": [0, -60, 0], "value": "Date %<\\AcVar Date \\f \"%tc4\">%", "height": 2.5, "width": 60}
                ]})),
            ],
        ),
        (
            "styles",
            vec![
                Step::Line("STYLE DEFINE T6X6STY arial.ttf 2.5 0.8 15 0 0"),
                Step::Line("DIMSTYLE NEW T6X6DIM"),
                Step::Line("DIMSTYLE SET T6X6DIM DIMTXT 3.5"),
                Step::Line("DIMSTYLE SET T6X6DIM DIMASZ 3"),
                Step::Line("DIMSTYLE SET T6X6DIM DIMSCALE 2"),
                Step::Line("DIMSTYLE SET T6X6DIM DIMEXO 1"),
                Step::Line("DIMSTYLE SET T6X6DIM DIMGAP 0.8"),
                Step::Line("LINE 0,0 100,0"),
                Step::Line("LINE 100,0 100,60"),
                Step::Line("CIRCLE 50,30 20"),
                Step::Steps("DIMLINEAR", vec!["#1:50,0", "50,-15"]),
                Step::Line("DIMSTYLE RESTORE T6X6DIM"),
                Step::Steps("DIMLINEAR", vec!["#2:100,30", "120,-15"]),
                Step::Control(json!({"op": "select", "handles": ["#dim2"]})),
                Step::Control(json!({"op": "property", "field": "style_name", "value": "T6X6DIM"})),
                Step::Control(json!({"op": "entities_create", "entities": [
                    {"type": "TEXT", "position": [0, 0, 0], "value": "Styled text", "height": 2.5, "style": "T6X6STY"}
                ]})),
            ],
        ),
        (
            "dims_more",
            vec![
                Step::Line("LINE 300,0 360,50"),
                Step::Line("LINE 300,0 360,-30"),
                Step::Steps("DIMANGULAR", vec!["#last2:330,25", "#last:330,-15", "380,20"]),
                Step::Steps("DIMANGULAR", vec!["0,-80", "60,-40", "60,-120", "80,-80"]),
                Step::Line("LINE 0,-200 100,-200"),
                Step::Steps("DIMORDINATE", vec!["0,-200", "60,-240"]),
                Step::Line("CIRCLE 500,0 30"),
                Step::Steps("DIMRADIUS", vec!["#circle:500,30", "540,-50"]),
                Step::Line("CIRCLE 500,-120 20"),
                Step::Steps("DIMJOGGED", vec!["#circle:500,-100", "500,-120", "560,-80", "590,-100"]),
                Step::Steps("DIMLINEAR", vec!["0,-320", "100,-320", "50,-340"]),
                Step::Steps("DIMCONTINUE", vec!["160,-320"]),
                Step::Steps("DIMBASELINE", vec!["0,-360"]),
            ],
        ),
        (
            "viewports",
            vec![
                Step::Line("LAYER NEW T6X6FRZ"),
                Step::Control(json!({"op": "layout_create", "name": "T6X6VP"})),
                Step::Line("LAYOUT S T6X6VP"),
                Step::Steps("MVIEW", vec!["0,0", "100,80"]),
                Step::Steps("MVIEW", vec!["P", "120,0", "180,0", "180,40", "140,60", "C"]),
                Step::Line("MSPACE"),
                Step::Steps("VPLAYER", vec!["F", "T6X6FRZ", ""]),
                Step::Line("ZOOM 1/50XP"),
                Step::Line("PSPACE"),
                Step::Control(json!({
                    "op": "page_setup_set", "layout": "T6X6VP", "plot_style": "monochrome.ctb",
                    "paper": "ISO_A4_(210.00_x_297.00_MM)", "scale": "1:1"
                })),
            ],
        ),
    ]
}

/// Makes `name` the selected layer-panel row and sets its true colour (the
/// layer panel's colour pick, `LayerColorSet`).
fn layer_true_colour(app: &mut OpenCADStudio, name: &str, rgb: i32) -> Result<(), String> {
    ui(app, super::Message::LayerSelect(name.to_string()));
    ui(
        app,
        super::Message::LayerColorSet(codec::types::Color::from_true_color_value(rgb)),
    );
    let i = app.active_tab;
    match app.tabs[i].scene.document.layers.get(name) {
        Some(layer) if layer.color == codec::types::Color::from_true_color_value(rgb) => Ok(()),
        _ => Err(format!("layer {name} did not take the true colour {rgb:06X}")),
    }
}

/// Sets the layer panel's transparency edit (percent) for the selected layer.
fn layer_transparency(app: &mut OpenCADStudio, name: &str, percent: &str) -> Result<(), String> {
    ui(
        app,
        super::Message::LayerTransparencyEdit(name.to_string(), percent.to_string()),
    );
    let i = app.active_tab;
    let wanted: f64 = percent.parse().unwrap_or(-1.0);
    match app.tabs[i].scene.document.layers.get(name) {
        Some(layer) if (layer.transparency.as_percent() * 100.0 - wanted).abs() < 0.5 => Ok(()),
        _ => Err(format!("layer {name} did not take transparency {percent}")),
    }
}

/// Sets a true colour on the selected entities through the Properties colour
/// row, the same message the panel sends for a colour pick.
fn entity_true_colour(app: &mut OpenCADStudio, rgb: i32) -> Result<(), String> {
    ui(
        app,
        super::Message::PropColorChanged(codec::types::Color::from_true_color_value(rgb)),
    );
    Ok(())
}

/// Runs one app message the way the user's click would, driving its task.
fn ui(app: &mut OpenCADStudio, message: super::Message) {
    let task = app.update(message);
    let _ = app.drive_headless_task(task);
}

/// Types `lines` into the open in-place MTEXT editor, one paragraph each, and
/// commits it with OK (`MTextOk`).
fn type_mtext(app: &mut OpenCADStudio, lines: &[&str]) -> Result<(), String> {
    if app.mtext_editor.is_none() {
        return Err("the MTEXT editor is not open".to_string());
    }
    for (index, line) in lines.iter().enumerate() {
        if index > 0 {
            app.mtext_type("\n");
        }
        app.mtext_type(line);
    }
    ui(app, super::Message::MTextOk);
    if app.mtext_editor.is_some() {
        return Err("the MTEXT editor did not close on OK".to_string());
    }
    Ok(())
}

/// Two paragraphs in the in-place editor: a bulleted item and a numbered item,
/// each through the Bullets and Numbering choice, then OK.
fn type_mtext_lists(app: &mut OpenCADStudio) -> Result<(), String> {
    use crate::app::mtext_lists::ListChoice;
    if app.mtext_editor.is_none() {
        return Err("the MTEXT editor is not open".to_string());
    }
    app.mtext_type("Alpha");
    app.mtext_apply_list(ListChoice::Bulleted);
    app.mtext_type("\n");
    app.mtext_type("Beta");
    app.mtext_apply_list(ListChoice::Numbered);
    ui(app, super::Message::MTextOk);
    if app.mtext_editor.is_some() {
        return Err("the MTEXT editor did not close on OK".to_string());
    }
    Ok(())
}

/// The raster image the `images` area attaches, written next to the drawings.
fn sample_image_path() -> String {
    let folder = std::env::var_os("TYREX_T6X4_CORPUS").unwrap_or_default();
    PathBuf::from(folder)
        .join("t6x6-sample.png")
        .to_string_lossy()
        .into_owned()
}

/// A small 64 x 48 PNG the `images` area attaches.
fn write_sample_png(path: &Path) {
    let image = image::RgbaImage::from_fn(64, 48, |x, y| {
        image::Rgba([(x * 4) as u8, (y * 5) as u8, 128, 255])
    });
    image.save(path).expect("the sample PNG is written");
}

/// Sends one control request, with a request id unique in this process, and drives
/// the task it returns.
fn control(app: &mut OpenCADStudio, mut request: Value) -> Value {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    if let Value::Object(map) = &mut request {
        let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        map.entry("request_id")
            .or_insert(json!(format!("t6x4-{serial}")));
        map.entry("document_id")
            .or_insert(json!(app.tabs[app.active_tab].id));
    }
    let (reply, task) = app.control_request(request);
    let _ = app.drive_headless_task(task);
    reply
}

/// Answers the prompts of `command` one by one, then finishes it with Enter while a
/// prompt still waits. A refused answer or a command that will not finish is recorded.
pub(super) fn steps(
    app: &mut OpenCADStudio,
    area: &str,
    command: &str,
    answers: &[&str],
    failures: &mut Vec<String>,
) {
    let started = control(app, json!({"op": "start", "cmd": command}));
    if started["ok"] != true {
        failures.push(format!("{area}: start {command} -> {started}"));
        return;
    }
    feed(app, area, command, answers, failures);
}

/// Answers the prompts of the command already running (see `steps`).
fn feed(
    app: &mut OpenCADStudio,
    area: &str,
    command: &str,
    answers: &[&str],
    failures: &mut Vec<String>,
) {
    for answer in answers {
        let request = if answer.is_empty() {
            json!({"op": "input", "kind": "enter"})
        } else if let Some(text) = answer.strip_prefix('=') {
            json!({"op": "input", "kind": "text", "text": text})
        } else if let Some(pick) = answer.strip_prefix('#') {
            let (hex, point) = pick.split_once(':').unwrap_or((pick, "0,0"));
            let mut xy = point.split(',').map(|v| v.parse::<f64>().unwrap_or(0.0));
            let point = json!([xy.next().unwrap_or(0.0), xy.next().unwrap_or(0.0), 0.0]);
            let handle = resolve_handle(app, hex);
            json!({"op": "input", "kind": "entity", "handle": handle, "point": point})
        } else {
            json!({"op": "input", "kind": "token", "text": answer})
        };
        let reply = control(app, request);
        if reply["ok"] != true {
            failures.push(format!("{area}: {command} answer `{answer}` -> {reply}"));
            let _ = control(app, json!({"op": "cancel"}));
            return;
        }
    }
    for _ in 0..40 {
        if app.tabs[app.active_tab].active_cmd.is_none() {
            return;
        }
        control(app, json!({"op": "input", "kind": "enter"}));
    }
    failures.push(format!("{area}: {command} still waiting after its answers"));
    let _ = control(app, json!({"op": "cancel"}));
}

/// `#1` is the first entity of the drawing, `#2` the second, and so on, so the
/// corpus can pick what the steps before it created. A hex handle is used as is.
fn resolve_handle(app: &OpenCADStudio, hex: &str) -> String {
    match hex.parse::<usize>() {
        Ok(n) if n >= 1 => entity_handles(app).get(n - 1).cloned().unwrap_or_default(),
        _ => match relative_handle(app, hex) {
            Some(handle) => handle,
            None => hex.to_string(),
        },
    }
}

/// Relative names that do not depend on how many entities the drawing holds, so
/// one step works in its own area and in the "everything" drawing: `last` and
/// `last2` are the newest and second newest entity, `dim` and `dim2` the newest
/// and second newest dimension, `circle` the newest circle.
fn relative_handle(app: &OpenCADStudio, name: &str) -> Option<String> {
    let (kind, back) = match name {
        "last" => ("any", 0),
        "last2" => ("any", 1),
        "dim" => ("dimension", 0),
        "dim2" => ("dimension", 1),
        "circle" => ("circle", 0),
        _ => return None,
    };
    let document = &app.tabs[app.active_tab].scene.document;
    let mut handles: Vec<(u64, &codec::EntityType)> = document
        .entities()
        .map(|entity| (entity.common().handle.value(), entity))
        .collect();
    handles.sort_unstable_by_key(|(handle, _)| *handle);
    handles
        .iter()
        .rev()
        .filter(|(_, entity)| match kind {
            "dimension" => matches!(entity, codec::EntityType::Dimension(_)),
            "circle" => matches!(entity, codec::EntityType::Circle(_)),
            _ => true,
        })
        .nth(back)
        .map(|(handle, _)| format!("{handle:X}"))
}

/// A control request with every `#n` string replaced by that entity's hex handle.
fn resolve_request(app: &OpenCADStudio, value: Value) -> Value {
    match value {
        Value::String(text) if text == "{IMAGE}" => Value::String(sample_image_path()),
        Value::String(text) if text.starts_with('#') => {
            Value::String(resolve_handle(app, &text[1..]))
        }
        Value::Array(items) => Value::Array(
            items
                .into_iter()
                .map(|item| resolve_request(app, item))
                .collect(),
        ),
        Value::Object(map) => Value::Object(
            map.into_iter()
                .map(|(key, item)| (key, resolve_request(app, item)))
                .collect(),
        ),
        other => other,
    }
}

/// Hex handles of the drawing's entities in creation order.
fn entity_handles(app: &OpenCADStudio) -> Vec<String> {
    let mut handles: Vec<u64> = app.tabs[app.active_tab]
        .scene
        .document
        .entities()
        .map(|entity| entity.common().handle.value())
        .collect();
    handles.sort_unstable();
    handles.iter().map(|h| format!("{h:X}")).collect()
}

/// `text` with each `#n` replaced by the hex handle of entity n (see `resolve_handle`).
fn resolve_text(app: &OpenCADStudio, text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find('#') {
        out.push_str(&rest[..at]);
        if rest[at + 1..].starts_with("insert") {
            let insert = app.tabs[app.active_tab]
                .scene
                .document
                .entities()
                .filter(|entity| matches!(entity, codec::EntityType::Insert(_)))
                .map(|entity| entity.common().handle.value())
                .max()
                .map(|h| format!("{h}"))
                .unwrap_or_default();
            out.push_str(&insert);
            rest = &rest[at + 7..];
            continue;
        }
        if rest[at + 1..].starts_with("last") {
            out.push_str(&entity_handles(app).pop().unwrap_or_default());
            rest = &rest[at + 5..];
            continue;
        }
        let digits: String = rest[at + 1..]
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if digits.is_empty() {
            out.push('#');
            rest = &rest[at + 1..];
            continue;
        }
        out.push_str(&resolve_handle(app, &digits));
        rest = &rest[at + 1 + digits.len()..];
    }
    out.push_str(rest);
    out
}

/// TABLE: the insert dialog's own apply (`Message::TableInsertApply`) starts the
/// table command, which then takes its insertion point.
fn table_insert(app: &mut OpenCADStudio, area: &str, failures: &mut Vec<String>) {
    app.open_table_insert();
    app.table_insert.columns = "3".to_string();
    app.table_insert.data_rows = "2".to_string();
    app.table_insert.column_width = "10".to_string();
    app.table_insert.row_height = "5".to_string();
    let task = app.update(super::Message::TableInsertApply);
    let _ = app.drive_headless_task(task);
    if app.tabs[app.active_tab].active_cmd.is_none() {
        failures.push(format!(
            "{area}: TABLE did not start its command: {}",
            app.table_insert.error
        ));
        return;
    }
    // The point goes straight to the table command: the control layer refuses input
    // while the dialog's command is starting.
    let task = app.feed_active_cmd("0,0");
    let _ = app.drive_headless_task(task);
    if app.tabs[app.active_tab].active_cmd.is_some() {
        failures.push(format!(
            "{area}: TABLE still waiting after its insertion point"
        ));
        let _ = control(app, json!({"op": "cancel"}));
    }
}

/// Runs one step, recording a line that does not complete instead of stopping.
fn run_step(app: &mut OpenCADStudio, area: &str, step: &Step, failures: &mut Vec<String>) {
    match step {
        Step::Line(line) => {
            let line = resolve_text(app, line);
            let reply = app.automation_op(&json!({"op": "run", "cmd": line}).to_string());
            let unconsumed = reply["unconsumed"].as_array().map_or(0, Vec::len);
            if !(reply["ok"] == true && reply["status"] == "completed" && unconsumed == 0) {
                failures.push(format!("{area}: `{line}` -> {reply}"));
            }
        }
        Step::Steps(command, answers) => steps(app, area, command, answers, failures),
        Step::Table => table_insert(app, area, failures),
        Step::Ui(action) => {
            if let Err(message) = action(app) {
                failures.push(format!("{area}: {message}"));
            }
        }
        Step::Control(request) => {
            let request = resolve_request(app, request.clone());
            let reply = control(app, request.clone());
            if reply["ok"] != true {
                failures.push(format!("{area}: {request} -> {reply}"));
            }
        }
    }
}

/// Builds `steps` in a new drawing and returns the app.
fn build(area: &str, steps: &[Step], failures: &mut Vec<String>) -> OpenCADStudio {
    let mut app = OpenCADStudio::new_for_test();
    assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
    let i = app.active_tab;
    app.tabs[i].scene.document.header.insertion_units = 4;
    app.backup_on_save = false;
    for step in steps {
        run_step(&mut app, area, step, failures);
    }
    app
}

/// Saves `app` in every format under `folder`, recording one manifest row each.
fn save_all(
    app: &mut OpenCADStudio,
    folder: &Path,
    stem: &str,
    manifest: &mut impl Write,
    failures: &mut Vec<String>,
) {
    // What the drawing holds, by entity type, so a run shows what each area made.
    eprintln!(
        "t6x4 corpus {stem}: {}",
        app.automation_op(r#"{"op":"entities"}"#)
    );
    for (name, extension, version) in FORMATS {
        let path: PathBuf = folder.join(format!("{stem}-{name}.{extension}"));
        let reply: Value = app.automation_op(
            &json!({
                "op": "save",
                "path": path.to_string_lossy(),
                "target_version": version,
                "allow_lossy": true,
            })
            .to_string(),
        );
        let dropped = reply["dropped_on_save"].as_u64().unwrap_or(0);
        let ok = reply["ok"] == true;
        let note = if ok {
            String::new()
        } else {
            reply["error"].as_str().unwrap_or("").to_string()
        };
        writeln!(
            manifest,
            "{stem}\t{name}\t{}\t{dropped}\t{}",
            if ok { "saved" } else { "failed" },
            note.replace(['\t', '\n'], " ")
        )
        .unwrap();
        if !ok {
            failures.push(format!("save {stem} {name}: {reply}"));
        }
    }
}

#[ignore = "set TYREX_T6X4_CORPUS and run with --ignored"]
#[test]
fn t6x4_corpus() {
    let Some(folder) = std::env::var_os("TYREX_T6X4_CORPUS") else {
        return;
    };
    let folder = PathBuf::from(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let mut manifest = std::fs::File::create(folder.join("manifest.tsv")).unwrap();
    writeln!(manifest, "drawing	format	status	dropped_on_save	detail").unwrap();
    write_sample_png(&folder.join("t6x6-sample.png"));

    let mut failures: Vec<String> = Vec::new();
    let mut everything: Vec<Step> = Vec::new();
    for (name, steps) in areas() {
        let mut app = build(name, &steps, &mut failures);
        save_all(&mut app, &folder, name, &mut manifest, &mut failures);
        everything.extend(steps);
    }
    let mut app = build("everything", &everything, &mut failures);
    save_all(
        &mut app,
        &folder,
        "everything",
        &mut manifest,
        &mut failures,
    );
    assert!(
        failures.is_empty(),
        "corpus steps that did not complete:
{}",
        failures.join(
            "
"
        )
    );
}
