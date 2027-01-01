//! The process-wide app worker and its current AutoCAD drawing session.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Mutex, OnceLock};
use std::time::Instant;

use codec::types::Color;
use codec::xdata::XDataValue;
use codec::{CadDocument, EntityType, Handle};
use ecad::app::Headless;
use ecad::modules::structure::ribbon::{
    StructureControl, StructureField, StructureKind, StructurePanel,
};
use ecad::scene::ChangeKind;
use ecad::structural::style;
use ecad::structural::{
    BeamKind, ColumnState, SlabType, StructKind, StructRecord, DEFAULT_INVERTED_UPPER_CM,
};
use serde_json::{json, Value};

use crate::snapshot;
use crate::style_rows;

pub(crate) enum Request {
    Begin(String, String),
    Changed(String, String),
    Property(String, String),
    Input(String),
    Preview([f64; 3]),
    End,
}

struct Job {
    request: Request,
    reply: mpsc::Sender<Value>,
}

/// A selection edit ExtremeCAD refuses: its Error line, and no change.
fn refused(mut lines: Vec<Value>, error: &str) -> Value {
    lines.push(json!({"kind":"Error","text":error}));
    json!({"status":"refused","lines":lines,"command":null,"panel":null,"commit":null,
        "error":error})
}

pub(crate) fn failed(error: impl ToString) -> Value {
    json!({"status":"failed","lines":[],"command":null,"panel":null,"commit":null,"error":error.to_string()})
}

/// The typed fields of a structural panel: the field, its name on the wire and its label,
/// in ExtremeCAD's ribbon order. The sizes are numbers; the rib type's name and
/// reinforcement are text, which the panel shows with no choices like any typed field. The slab's
/// level is a signed number of metres, typed as text and read by the core (`parse_level`); the
/// panel of a tool never has it, only the panel of drawn slabs. The topping is a size like the
/// thickness it sits beside; its row shows only while every slab is a hollow one.
const FIELDS: [(StructureField, &str, &str); 21] = [
    (StructureField::Width, "Width", "Width (cm)"),
    (StructureField::Depth, "Depth", "Depth (cm)"),
    (StructureField::Upper, "Upper", "Upper height (cm)"),
    (StructureField::Angle, "Angle", "Angle (°)"),
    (StructureField::Thickness, "Thickness", "Thickness (cm)"),
    (StructureField::Topping, "Topping", "Topping (cm)"),
    (StructureField::Band, "Band", "Band (cm)"),
    (StructureField::Level, "Level", "Level (m)"),
    (StructureField::RibName, "RibName", "Rib type"),
    (StructureField::RibWidth, "RibWidth", "Rib width (cm)"),
    (StructureField::RibReinforcement, "RibReinforcement", "Rib reinforcement"),
    (StructureField::PcProjection, "PcProjection", "PC projection (cm)"),
    (StructureField::PcThickness, "PcThickness", "PC thickness (cm)"),
    (StructureField::FootingName, "FootingName", "Footing name"),
    (StructureField::Founding, "Founding", "Founding level (m)"),
    (StructureField::FootingBottom, "FootingBottom", "Bottom mesh"),
    (StructureField::FootingTop, "FootingTop", "Top mesh"),
    (StructureField::FootingCover, "FootingCover", "Bottom cover (mm)"),
    (StructureField::FootingShape, "FootingShape", "Bar shape (Auto, L, U)"),
    (StructureField::FootingTie, "FootingTie", "Perimeter tie (mm)"),
    (StructureField::FootingTieSplit, "FootingTieSplit", "Perimeter tie in two bars (Yes, No)"),
];

/// The label of a field in a panel: a footing's rows are B, L and its depth (its record's own
/// words), where a column's are width and depth and a slab's thickness.
fn field_label(kind: StructureKind, field: StructureField, text: &'static str) -> &'static str {
    match (kind, field) {
        (StructureKind::Footing, StructureField::Width) => "B (cm)",
        (StructureKind::Footing, StructureField::Depth) => "L (cm)",
        (StructureKind::Footing, StructureField::Thickness) => "Footing depth (cm)",
        _ => text,
    }
}

/// Every choice of a choice row, by the row's name on the wire, in ExtremeCAD's order.
fn choices(row: &str) -> Option<Vec<StructureControl>> {
    use codec::entities::MLineJustification::{Bottom, Top, Zero};
    use ecad::modules::structure::column::ColumnBasePoint;
    Some(match row {
        "State" => ColumnState::ALL.iter().copied().map(StructureControl::State).collect(),
        "BasePoint" => ColumnBasePoint::ALL
            .iter()
            .copied()
            .map(StructureControl::BasePoint)
            .collect(),
        "Kind" => BeamKind::ALL.iter().copied().map(StructureControl::Kind).collect(),
        "Justify" => [Top, Zero, Bottom].into_iter().map(StructureControl::Justify).collect(),
        "Type" => SlabType::ALL.iter().copied().map(StructureControl::Type).collect(),
        _ => return None,
    })
}

/// The choice rows the Options panel draws for `panel` (`options()` in ExtremeCAD's
/// `ui/ribbon/structure_tab.rs`): each row's name and its current choice.
fn choice_rows(panel: &StructurePanel) -> Vec<(&'static str, Option<StructureControl>)> {
    let mut rows = Vec::new();
    if panel.has_state() {
        rows.push(("State", panel.state.map(StructureControl::State)));
    } else if panel.kind == StructureKind::Beam {
        rows.push(("Kind", panel.beam_kind.map(StructureControl::Kind)));
    } else if panel.kind == StructureKind::Slab {
        rows.push(("Type", panel.slab_type.map(StructureControl::Type)));
    }
    if panel.kind == StructureKind::Column && panel.creating {
        rows.push((
            "BasePoint",
            panel.column_base_point.map(StructureControl::BasePoint),
        ));
    }
    if matches!(panel.kind, StructureKind::Beam | StructureKind::Wall) && panel.creating {
        rows.push((
            "Justify",
            panel.beam_justification.map(StructureControl::Justify),
        ));
    }
    rows
}

/// The string a choice shows and is chosen by: the answer the tool's option reads,
/// which is also the label ExtremeCAD's Options panel shows.
fn label(control: &StructureControl) -> Option<String> {
    let kind = match control {
        StructureControl::State(_) | StructureControl::BasePoint(_) => StructureKind::Column,
        StructureControl::Kind(_) | StructureControl::Justify(_) => StructureKind::Beam,
        StructureControl::Type(_) => StructureKind::Slab,
        StructureControl::Field(..) => return None,
    };
    control.keys(kind)?.pop()
}

/// The panel on the wire: its kind and the rows ExtremeCAD's Options panel draws for
/// it, in order. A null value is one the objects do not share.
fn panel_json(panel: &StructurePanel) -> Value {
    let kind = match panel.kind {
        StructureKind::Column => "Column",
        StructureKind::Beam => "Beam",
        StructureKind::Wall => "Wall",
        StructureKind::Slab => "Slab",
        StructureKind::Footing => "Footing",
        StructureKind::Mixed => "Mixed",
    };
    let mut controls = Vec::new();
    for (field, name, text) in FIELDS {
        if panel.has_field(field) {
            controls.push(json!({"field":name,"label":field_label(panel.kind, field, text),
                "value":panel.shown(field),"choices":null}));
        }
    }
    for (name, current) in choice_rows(panel) {
        let value = current.as_ref().and_then(label);
        let choices: Vec<_> = choices(name)
            .unwrap_or_default()
            .iter()
            .filter_map(label)
            .collect();
        let display_label = match name {
            "BasePoint" => "Base point",
            _ => name,
        };
        controls.push(json!({"field":name,"label":display_label,"value":value,"choices":choices}));
    }
    json!({"kind":kind,"controls":controls})
}

/// The running tool's panel: the Options rows, then the Style rows of what the tool draws. The
/// panel of selected objects (`struct_properties`) has no Style rows: a style belongs to the
/// tool's kind and state, not to one drawn object.
fn panel(app: &Headless) -> Option<Value> {
    let panel = app.structure_panel()?;
    (panel.kind != StructureKind::Mixed).then(|| {
        let mut json = panel_json(&panel);
        if let Some(controls) = json["controls"].as_array_mut() {
            controls.extend(style_rows::rows(app, &panel));
        }
        json
    })
}

/// The ribbon control a palette change stands for, built as ExtremeCAD's ribbon builds it:
/// a numeric field takes the typed text, a choice field one of the panel's `choices`.
fn control_for(app: &Headless, field: &str, value: &str) -> Result<StructureControl, String> {
    let panel = app
        .structure_panel()
        .filter(|panel| panel.kind != StructureKind::Mixed)
        .ok_or_else(|| "no structural tool is waiting for a size".to_owned())?;
    if let Some((field, _, _)) = FIELDS
        .iter()
        .find(|(known, name, _)| *name == field && panel.has_field(*known))
    {
        return Ok(StructureControl::Field(*field, value.to_owned()));
    }
    let (row, _) = choice_rows(&panel)
        .into_iter()
        .find(|(name, _)| *name == field)
        .ok_or_else(|| format!("this tool has no {field}"))?;
    choices(row)
        .unwrap_or_default()
        .into_iter()
        .find(|control| label(control).as_deref() == Some(value))
        .ok_or_else(|| format!("{value} is not a {field} choice"))
}

/// The sets of a `rebar` request (STRCOLREBAR, STRBEAMREBAR, Read Schedule):
/// `{"sets":[{"handles":["<hex>",..],"bars":{..}|null},..]}`, each set the columns that take one
/// value of bars as the check (`sb_acad_col_rebar_check`) gave it, `null` taking the bars off.
/// A set written `{"handles":[..],"beam":{..}|null}` is the beams that take one value of beam
/// bars in the same way; a set with neither member is a column set taking the bars off, and one
/// with both is the plugin's fault. A set whose bars break a sanity rule is the engineer's
/// refusal (`Ok(Err(..))`), a request that is not that shape is the plugin's fault (`Err`).
/// The request may also carry `"names":[{"handle":"<hex>","name":"CA"},..]`: the type each
/// column or beam has after the sets are written takes that name (the types windows; an empty
/// name takes the type's name off), all as one mapping. And `"erase":["<hex>",..]`: the plan
/// labels of another office that the types now carry (Read Schedule), erased after the names.
/// `sets` may be empty when there are names or labels to erase; a request with none of the
/// three is the plugin's fault.
type RebarSets = (
    Vec<(Vec<Handle>, Option<ecad::structural::rebar::ColumnBars>)>,
    Vec<(Vec<Handle>, Option<ecad::structural::rebar::BeamBars>)>,
    Vec<(Handle, String)>,
    Vec<Handle>,
);

fn rebar_sets(request: &Value) -> Result<Result<RebarSets, String>, String> {
    let mut names = Vec::new();
    if let Some(values) = request.get("names").filter(|names| !names.is_null()) {
        for value in values
            .as_array()
            .ok_or_else(|| "Expected rebar names array".to_owned())?
        {
            let handle = value["handle"]
                .as_str()
                .and_then(|text| u64::from_str_radix(text, 16).ok())
                .ok_or_else(|| "Expected hexadecimal handle".to_owned())?;
            let name = value["name"]
                .as_str()
                .ok_or_else(|| "Expected a rebar name".to_owned())?;
            names.push((Handle::new(handle), name.to_owned()));
        }
    }
    let sets = request["sets"]
        .as_array()
        .ok_or_else(|| "Expected rebar sets array".to_owned())?;
    let mut parsed = Vec::new();
    let mut beam_sets = Vec::new();
    for set in sets {
        let picked: Vec<Handle> = handles(set, "handles")?.into_iter().map(Handle::new).collect();
        if picked.is_empty() {
            return Err("A rebar set needs handles".to_owned());
        }
        if let Some(beam) = set.get("beam") {
            if set.get("bars").is_some() {
                return Err("A rebar set has bars or beam, not both".to_owned());
            }
            let bars = if beam.is_null() {
                None
            } else {
                let bars: ecad::structural::rebar::BeamBars = serde_json::from_value(beam.clone())
                    .map_err(|error| format!("invalid rebar beam bars: {error}"))?;
                if let Err(reason) = bars.validate() {
                    return Ok(Err(reason));
                }
                Some(bars)
            };
            beam_sets.push((picked, bars));
            continue;
        }
        let bars = match set.get("bars").filter(|bars| !bars.is_null()) {
            None => None,
            Some(bars) => {
                let bars: ecad::structural::rebar::ColumnBars = serde_json::from_value(bars.clone())
                    .map_err(|error| format!("invalid rebar bars: {error}"))?;
                if let Err(reason) = bars.validate() {
                    return Ok(Err(reason));
                }
                Some(bars)
            }
        };
        parsed.push((picked, bars));
    }
    let erase = match request.get("erase").filter(|erase| !erase.is_null()) {
        None => Vec::new(),
        Some(_) => handles(request, "erase")?,
    };
    if parsed.is_empty() && beam_sets.is_empty() && names.is_empty() && erase.is_empty() {
        return Err("A rebar request needs at least one set, name or erase.".to_owned());
    }
    Ok(Ok((parsed, beam_sets, names, erase.into_iter().map(Handle::new).collect())))
}

/// What the `plan` form of a property request (Read Plan) applies: the floor read again
/// from the whole drawing copy with the engineer's choices, then checked against the read he
/// reviewed. The copy is read unfiltered, since the session's snapshot keeps none of the plan
/// drawn by others. A copy that cannot be read and a plan that is not the form (a `shift`
/// The Options-panel control a selection edit stands for: a size row takes the typed
/// text, a choice row the label its panel shows. `Err` is a field the selection rows
/// never have; `Ok(Err)` is ExtremeCAD's refusal of a label no choice shows.
fn selection_control(
    field: &str,
    value: &str,
) -> Result<Result<StructureControl, String>, String> {
    if let Some((field, _, _)) = FIELDS.iter().find(|(_, name, _)| *name == field) {
        return Ok(Ok(StructureControl::Field(*field, value.to_owned())));
    }
    if !matches!(field, "State" | "Kind" | "Type") {
        return Err(format!("Unknown field: {field}"));
    }
    Ok(choices(field)
        .unwrap_or_default()
        .into_iter()
        .find(|control| label(control).as_deref() == Some(value))
        .ok_or_else(|| format!("\"{value}\" is not an option for this row.")))
}

/// One object selected in AutoCAD as the Structure tab reads it: its handle, its
/// record (`None` for none, or for one that cannot be read) and its insert rotation in
/// radians.
type Selected = (u64, Option<StructRecord>, Option<f64>);

fn selected_objects(request: &Value, key: &str) -> Result<Vec<Selected>, String> {
    let Some(values) = request.get(key).filter(|values| !values.is_null()) else {
        return Ok(Vec::new());
    };
    values
        .as_array()
        .ok_or_else(|| format!("Expected {key} array"))?
        .iter()
        .map(|object| {
            let handle = object["handle"]
                .as_str()
                .and_then(|text| u64::from_str_radix(text, 16).ok())
                .ok_or_else(|| "Expected hexadecimal handle".to_owned())?;
            let xdata = match object.get("xdata") {
                None | Some(Value::Null) => codec::xdata::ExtendedData::new(),
                Some(values) => crate::before::struct_xdata(values)
                    .ok_or_else(|| format!("bad xdata for {handle:X}"))?,
            };
            let record = StructRecord::from_xdata(&xdata).ok().flatten();
            let rotation = match object.get("rotation") {
                None | Some(Value::Null) => None,
                Some(value) => Some(
                    value
                        .as_f64()
                        .ok_or_else(|| format!("bad rotation for {handle:X}"))?,
                ),
            };
            Ok((handle, record, rotation))
        })
        .collect()
}

/// ExtremeCAD's Structure tab Options panel for objects selected in AutoCAD
/// (`Headless::selection_panel`). Request:
/// `{"objects":[{"handle","xdata"?,"rotation"?}],"parents":[...]?}`. A piece stands
/// for its parent, so a piece whose parent is in neither list replies
/// `{"status":"needs","parents":[hex]}`; the caller asks again with them in
/// `parents`, which only resolve pieces and are not part of the selection. A parent
/// sent with no `xdata` has no record and hides the panel, as ExtremeCAD hides it for
/// a piece whose parent is gone; a caller that cannot read a parent shows no panel.
pub(crate) fn struct_properties(request: &str) -> Value {
    let reply = (|| {
        let request: Value =
            serde_json::from_str(request).map_err(|error| format!("invalid JSON: {error}"))?;
        if request.get("objects").and_then(Value::as_array).is_none() {
            return Err("Expected objects array".to_owned());
        }
        let selected = selected_objects(&request, "objects")?;
        let parents = selected_objects(&request, "parents")?;
        // A plain object, or a record that cannot be read, hides the panel.
        if selected.iter().any(|(_, record, _)| record.is_none()) {
            return Ok(json!({"status":"completed","panel":null,"error":null}));
        }
        let known: BTreeMap<u64, Option<(StructRecord, Option<f64>)>> = parents
            .into_iter()
            .chain(selected.iter().cloned())
            .map(|(handle, record, rotation)| (handle, record.map(|record| (record, rotation))))
            .collect();
        let mut needs = Vec::new();
        for (_, record, _) in &selected {
            if let Some(StructRecord::Piece { parent, .. }) = record {
                let parent = parent.value();
                if !known.contains_key(&parent) && !needs.contains(&parent) {
                    needs.push(parent);
                }
            }
        }
        if !needs.is_empty() {
            let needs: Vec<_> = needs.iter().map(|handle| format!("{handle:X}")).collect();
            return Ok(json!({"status":"needs","parents":needs,"error":null}));
        }
        let panel = Headless::selection_panel(
            selected.iter().map(|(handle, _, _)| Handle::new(*handle)),
            |handle| known.get(&handle.value()).cloned().flatten(),
        );
        Ok(json!({"status":"completed","panel":panel.as_ref().map(panel_json),"error":null}))
    })();
    reply.unwrap_or_else(|error: String| json!({"status":"failed","panel":null,"error":error}))
}

fn spawn() -> Result<mpsc::Sender<Job>, String> {
    let (sender, receiver) = mpsc::channel::<Job>();
    std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || {
            let mut worker = Worker {
                app: None,
                session: None,
                commit_files: Vec::new(),
            };
            while let Ok(job) = receiver.recv() {
                let reply = match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    worker.handle(job.request)
                })) {
                    Ok(reply) => reply,
                    Err(payload) => {
                        if let Some(session) = worker.session.take() {
                            worker.commit_files.extend(session.commit_files);
                        }
                        worker.app = None;
                        failed(format!(
                            "internal error: {}",
                            crate::panic_message(payload.as_ref())
                        ))
                    }
                };
                let _ = job.reply.send(reply);
            }
        })
        .map_err(|error| error.to_string())?;
    Ok(sender)
}

pub(crate) fn dispatch(request: Request) -> Value {
    static WORKER: OnceLock<Mutex<Option<mpsc::Sender<Job>>>> = OnceLock::new();
    let mut worker = WORKER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if worker.is_none() {
        match spawn() {
            Ok(sender) => *worker = Some(sender),
            Err(error) => return failed(error),
        }
    }
    let (reply, receiver) = mpsc::channel();
    let job = Job { request, reply };
    let sent = match worker.as_ref() {
        Some(sender) => sender.send(job),
        None => return failed("internal error: worker unavailable"),
    };
    if let Err(error) = sent {
        *worker = None;
        match spawn() {
            Ok(sender) => {
                if let Err(error) = sender.send(error.0) {
                    return failed(error);
                }
                *worker = Some(sender);
            }
            Err(error) => return failed(error),
        }
    }
    match receiver.recv() {
        Ok(reply) => reply,
        Err(error) => {
            *worker = None;
            failed(error)
        }
    }
}

static NEXT_SESSION: AtomicU64 = AtomicU64::new(1);

struct Session {
    snapshot: Vec<u8>,
    work_dir: PathBuf,
    history: usize,
    serial: u64,
    commits: usize,
    commit_files: Vec<PathBuf>,
    command_waiting: bool,
    converted: BTreeSet<u64>,
    converted_blocks: BTreeSet<String>,
}

struct Worker {
    app: Option<Headless>,
    session: Option<Session>,
    commit_files: Vec<PathBuf>,
}

fn protocol(app: &mut Headless, mut request: Value) -> Value {
    request["protocol"] = json!(1);
    app.request(request)
}

fn handles(request: &Value, key: &str) -> Result<Vec<u64>, String> {
    let Some(values) = request.get(key) else {
        return Ok(Vec::new());
    };
    let values = values
        .as_array()
        .ok_or_else(|| "Expected hexadecimal handle".to_owned())?;
    values
        .iter()
        .map(|value| {
            value
                .as_str()
                .and_then(|value| u64::from_str_radix(value, 16).ok())
                .ok_or_else(|| "Expected hexadecimal handle".to_owned())
        })
        .collect()
}

fn present(app: &Headless, handles: &[u64]) -> Vec<String> {
    handles
        .iter()
        .filter(|handle| {
            app.document()
                .is_some_and(|doc| doc.get_entity(Handle::new(**handle)).is_some())
        })
        .map(|handle| format!("{handle:X}"))
        .collect()
}

impl Worker {
    fn handle(&mut self, request: Request) -> Value {
        match request {
            Request::Begin(path, request) => {
                let mut reply = self.begin(&path, &request).unwrap_or_else(failed);
                // A follow notice (a combined footing takes the deepest depth, ...) is an Error
                // line, so the step reads as failed although the drawing changed and a command
                // that has finished applied: the commit is kept and the Error line is shown,
                // as the property path below does (a step that changed nothing stays a failure).
                if reply["status"] == "failed" && !reply["commit"].is_null() && reply["command"].is_null() {
                    reply["status"] = json!("completed");
                    reply["error"] = Value::Null;
                }
                if reply["status"] == "failed" {
                    self.end();
                    reply["command"] = Value::Null;
                    reply["panel"] = Value::Null;
                    reply["commit"] = Value::Null;
                }
                reply
            }
            Request::Changed(path, request) => self.changed(&path, &request).unwrap_or_else(failed),
            Request::Property(path, request) => self.property(&path, &request).unwrap_or_else(failed),
            Request::Input(input) => match self.input(&input) {
                Ok(reply) => reply,
                Err(error) => {
                    let mut reply = failed(error);
                    if let (Some(session), Some(app)) =
                        (self.session.as_mut(), self.app.as_mut())
                    {
                        let (command, lines) = session.command_and_lines(app, &reply);
                        reply["command"] = command;
                        reply["panel"] = json!(panel(app));
                        reply["lines"] = json!(lines);
                    }
                    reply
                }
            },
            Request::Preview(world) => {
                if self
                    .session
                    .as_ref()
                    .is_some_and(|session| session.command_waiting)
                    && !world
                        .iter()
                        .all(|value| ecad::entities::common::typed_value_in_range(*value))
                {
                    return failed(
                        "Expected finite coordinates within the supported numeric range",
                    );
                }
                json!({"polylines":if self.session.is_some() {
                    self.app.as_mut().map(|app| app.preview(world)).unwrap_or_default()
                } else { Vec::<Vec<[f64; 3]>>::new() }})
            }
            Request::End => self.end(),
        }
    }

    fn end(&mut self) -> Value {
        if let Some(session) = self.session.take() {
            self.commit_files.extend(session.commit_files);
        }
        if let Some(app) = self.app.as_mut() {
            let state = protocol(app, json!({"op":"state"}));
            if !state["command"].is_null() {
                protocol(app, json!({"op":"cancel"}));
            }
        }
        json!({"status":"ended"})
    }

    fn begin(&mut self, path: &str, request: &str) -> Result<Value, String> {
        self.end();
        for path in self.commit_files.drain(..) {
            let _ = std::fs::remove_file(path);
        }
        let request: Value =
            serde_json::from_str(request).map_err(|error| format!("invalid JSON: {error}"))?;
        let convert_only = request["convert_v1_beams"].as_bool() == Some(true);
        let command = if convert_only {
            None
        } else {
            Some(
                request["command"]
                    .as_str()
                    .filter(|value| !value.is_empty())
                    .ok_or_else(|| "Missing command".to_owned())?,
            )
        };
        // Public structural commands exposed to the AutoCAD bundle (including SBLABELS / SBNUMBER).
        if let Some(name) = command {
            if !matches!(name, "COLUMN" | "BEAM" | "WALL" | "SLAB" | "OPENING" | "COLGROUP" |
                "STRLEVEL" | "STRFOOTING" | "STRFOOTCOMBINE" | "STRFOOTSTRIP" | "STRNUMBER" | "STRLABELS") {
                return Err(format!("Statical Builder does not offer the command {name}."));
            }
        }
        let work_dir = PathBuf::from(
            request["work_dir"]
                .as_str()
                .ok_or_else(|| "Missing work_dir".to_owned())?,
        );
        if !work_dir.is_dir() {
            return Err(format!(
                "work_dir is not an existing folder: {}",
                work_dir.display()
            ));
        }
        let selection = handles(&request, "selection")?;
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let started = Instant::now();
        let filtered = snapshot::filter(&bytes, &selection.iter().copied().collect())?;
        let filter_ms = started.elapsed().as_secs_f64() * 1000.0;
        let app = self.app.get_or_insert_with(Headless::new);
        let started = Instant::now();
        app.open_bytes(Path::new(path), filtered, false)?;
        let open_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut session = Session {
            snapshot: bytes,
            work_dir,
            history: app.history_len(),
            serial: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        };
        if !selection.is_empty() {
            let selection = present(app, &selection);
            let selected = protocol(app, json!({"op":"select","handles":selection}));
            if selected["ok"] != true {
                return Err(selected["error"]
                    .as_str()
                    .unwrap_or("selection failed")
                    .to_owned());
            }
        }
        let (reply, start_ms) = if let Some(command) = command {
            session.convert_old_beams(app)?;
            let before = Image::capture(app.document());
            let started = Instant::now();
            let reply = protocol(app, json!({"op":"start","cmd":command}));
            let start_ms = started.elapsed().as_secs_f64() * 1000.0;
            (session.reply(app, reply, before), start_ms)
        } else {
            let started = Instant::now();
            let reply = session.conversion_reply(app);
            (reply, started.elapsed().as_secs_f64() * 1000.0)
        };
        let mut reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                self.commit_files.extend(session.commit_files);
                self.end();
                return Err(error);
            }
        };
        reply["timing_ms"] = json!({"filter":filter_ms,"open":open_ms,"start":start_ms});
        self.session = Some(session);
        Ok(reply)
    }

    fn changed(&mut self, path: &str, request: &str) -> Result<Value, String> {
        let request: Value =
            serde_json::from_str(request).map_err(|error| format!("invalid JSON: {error}"))?;
        let work_dir = PathBuf::from(
            request["work_dir"]
                .as_str()
                .ok_or_else(|| "Missing work_dir".to_owned())?,
        );
        if !work_dir.is_dir() {
            return Err(format!(
                "work_dir is not an existing folder: {}",
                work_dir.display()
            ));
        }
        let change_handles = |key: &str| {
            request
                .get(key)
                .and_then(Value::as_array)
                .ok_or_else(|| format!("Expected {key} array"))?;
            handles(&request, key).map_err(|error| format!("{key}: {error}"))
        };
        let added = change_handles("added")?;
        let modified = change_handles("modified")?;
        let removed = change_handles("removed")?;
        let keep: HashSet<_> = added
            .iter()
            .chain(&modified)
            .chain(&removed)
            .copied()
            .collect();
        let images = request["before"]
            .as_array()
            .ok_or_else(|| "Expected before array".to_owned())?;
        let before = images
            .iter()
            .map(crate::before::parse)
            .collect::<Result<Vec<_>, _>>()?;
        let mut imaged = HashSet::new();
        for (handle, _) in &before {
            let handle = handle.value();
            if !imaged.insert(handle) {
                return Err(format!("duplicate before-image for {handle:X}"));
            }
            if !keep.contains(&handle) {
                return Err(format!("before-image for {handle:X} is in no change list"));
            }
        }
        for handle in &removed {
            if !imaged.contains(handle) {
                return Err(format!("no before-image for {handle:X}"));
            }
        }
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let (filtered, structural_modified) =
            snapshot::filter_checking_structural(&bytes, &keep, &modified)?;
        for handle in &modified {
            if structural_modified.contains(handle) && !imaged.contains(handle) {
                return Err(format!("no before-image for {handle:X}"));
            }
        }
        let mut before: Vec<_> = before
            .into_iter()
            .map(|(handle, entity)| (handle, Some(entity)))
            .collect();
        before.extend(added.iter().map(|handle| (Handle::new(*handle), None)));
        let changes: Vec<_> = added
            .iter()
            .map(|handle| (Handle::new(*handle), ChangeKind::Added))
            .chain(
                modified
                    .iter()
                    .map(|handle| (Handle::new(*handle), ChangeKind::Modified)),
            )
            .chain(
                removed
                    .iter()
                    .map(|handle| (Handle::new(*handle), ChangeKind::Removed)),
            )
            .collect();
        self.end();
        for path in self.commit_files.drain(..) {
            let _ = std::fs::remove_file(path);
        }
        let app = self.app.get_or_insert_with(Headless::new);
        app.open_bytes(Path::new(path), filtered, false)?;
        let mut session = Session {
            snapshot: bytes,
            work_dir,
            history: app.history_len(),
            serial: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        };
        session.convert_old_beams(app)?;
        let image = Image::capture(app.document());
        let notices = match app.refresh_structural_dependents(&changes, before) {
            Ok(notices) => notices,
            Err(refusal) => {
                return Ok(json!({"status":"refused",
                "lines":[{"kind":"Error","text":refusal}],"command":null,"panel":null,
                "commit":null,"error":refusal}))
            }
        };
        let after = Image::capture(app.document());
        let commit = session.commit(app, image, after);
        self.commit_files.extend(session.commit_files);
        let lines: Vec<_> = notices
            .into_iter()
            .map(|text| json!({"kind":"Error","text":text}))
            .collect();
        Ok(
            json!({"status":"completed","lines":lines,"command":null,"panel":null,
            "commit":commit?,"error":null}),
        )
    }

    fn property(&mut self, path: &str, request: &str) -> Result<Value, String> {
        let request: Value =
            serde_json::from_str(request).map_err(|error| format!("invalid JSON: {error}"))?;
        let work_dir = PathBuf::from(
            request["work_dir"]
                .as_str()
                .ok_or_else(|| "Missing work_dir".to_owned())?,
        );
        if !work_dir.is_dir() {
            return Err(format!(
                "work_dir is not an existing folder: {}",
                work_dir.display()
            ));
        }
        request["handles"]
            .as_array()
            .ok_or_else(|| "Expected handles array".to_owned())?;
        let selection = handles(&request, "handles")?;
        // `from` (a source object's handle) stands for the field and the value: the edit is
        // the source's own choices and sizes, matched onto the selection.
        let from = match request.get("from").filter(|from| !from.is_null()) {
            None => None,
            Some(from) => Some(
                from.as_str()
                    .and_then(|text| u64::from_str_radix(text, 16).ok())
                    .ok_or_else(|| "Expected hexadecimal handle".to_owned())?,
            ),
        };
        // Read Plan is not part of XMindWorks Statical.
        if request.get("plan").is_some_and(|plan| !plan.is_null()) {
            return Ok(refused(
                Vec::new(),
                "Read Plan is not included in XMindWorks Statical.",
            ));
        }
        // `rebar` (STRCOLREBAR, STRBEAMREBAR, Read Schedule) is a third form: the bars of the
        // picked columns and beams, in sets, the names of their types and the labels those names
        // make redundant.
        let rebar = match request.get("rebar").filter(|rebar| !rebar.is_null()) {
            None => None,
            Some(rebar) => {
                if from.is_some()
                    || ["field", "value"]
                        .iter()
                        .any(|key| request.get(*key).is_some_and(|value| !value.is_null()))
                {
                    return Err("rebar replaces field, value and from".to_owned());
                }
                let parsed = rebar_sets(rebar)?;
                // The labels to erase come from the same reply as the handles the plugin sends.
                if let Ok((_, _, _, erase)) = &parsed {
                    if let Some(stray) = erase.iter().find(|handle| !selection.contains(&handle.value())) {
                        return Err(format!(
                            "The rebar erase handle {:X} is not among the request handles",
                            stray.value()
                        ));
                    }
                }
                Some(parsed)
            }
        };
        // `footing` (the footing types window) is a form of its own: the whole reinforcement of the
        // selected footings in one write, `{"bottom":"T16@150","top":"","cover":"75","shape":"Auto","tie":"12"}`
        // as the window's cells read (`tie` is the perimeter tie's diameter in mm, empty for none; left out is none;
        // `tie_split` a JSON boolean, true cutting that tie in two bars when it is longer than a stock bar, left out is
        // false and dropped without a tie), an empty bottom mesh taking the reinforcement off.
        let footing = match request.get("footing").filter(|footing| !footing.is_null()) {
            None => None,
            Some(footing) => {
                if from.is_some()
                    || rebar.is_some()
                    || ["field", "value"]
                        .iter()
                        .any(|key| request.get(*key).is_some_and(|value| !value.is_null()))
                {
                    return Err("footing replaces field, value, from and rebar".to_owned());
                }
                let text = |key: &str| footing[key].as_str().unwrap_or_default();
                Some(ecad::structural::record::FootingBars::from_texts(
                    text("bottom"),
                    text("top"),
                    text("cover"),
                    text("shape"),
                    text("tie"),
                    footing["tie_split"].as_bool().unwrap_or(false),
                ))
            }
        };
        // `Projection` (the palette's footing picture) is its own form: `Side=cm` of one footing.
        let projection = match request["field"].as_str() {
            Some("Projection") if from.is_none() && rebar.is_none() => Some(
                ecad::modules::structure::footing::parse_projection(request["value"].as_str().unwrap_or_default()),
            ),
            _ => None,
        };
        let control = if from.is_some() {
            if ["field", "value"]
                .iter()
                .any(|key| request.get(*key).is_some_and(|value| !value.is_null()))
            {
                return Err("from replaces field and value".to_owned());
            }
            None
        } else if rebar.is_some() || projection.is_some() || footing.is_some() {
            None
        } else {
            let field = request["field"]
                .as_str()
                .ok_or_else(|| "Missing field".to_owned())?;
            let value = request["value"]
                .as_str()
                .ok_or_else(|| "Missing value".to_owned())?;
            Some(selection_control(field, value)?)
        };
        let bytes = std::fs::read(path).map_err(|error| error.to_string())?;
        let mut keep: HashSet<u64> = selection.iter().copied().collect();
        keep.extend(from);
        let filtered = snapshot::filter(&bytes, &keep)?;
        // A valid request ends any session, refused or not, as `changed` does.
        self.end();
        for path in self.commit_files.drain(..) {
            let _ = std::fs::remove_file(path);
        }
        let control = match control.transpose() {
            Ok(control) => control,
            Err(error) => return Ok(refused(Vec::new(), &error)),
        };
        let rebar = match rebar.transpose() {
            Ok(rebar) => rebar,
            Err(error) => return Ok(refused(Vec::new(), &error)),
        };
        let projection = match projection.transpose() {
            Ok(projection) => projection,
            Err(error) => return Ok(refused(Vec::new(), &error)),
        };
        let footing = match footing.transpose() {
            Ok(footing) => footing,
            Err(error) => return Ok(refused(Vec::new(), &error)),
        };
        // The destinations of a match are the selection less the source, which stays as it is.
        let targets: Vec<u64> = selection
            .iter()
            .copied()
            .filter(|handle| Some(*handle) != from)
            .collect();
        if from.is_some() && targets.is_empty() {
            return Ok(refused(Vec::new(), "There are no destination objects to match."));
        }
        let app = self.app.get_or_insert_with(Headless::new);
        app.open_bytes(Path::new(path), filtered, false)?;
        let mut session = Session {
            snapshot: bytes,
            work_dir,
            history: app.history_len(),
            serial: NEXT_SESSION.fetch_add(1, Ordering::Relaxed),
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        };
        session.convert_old_beams(app)?;
        let selected = match from {
            Some(_) => protocol(
                app,
                json!({"op":"select","handles":targets.iter()
                    .map(|handle| format!("{handle:X}")).collect::<Vec<_>>()}),
            ),
            None => protocol(app, json!({"op":"select","handles":request["handles"]})),
        };
        let before = Image::capture(app.document());
        let grid_record: Option<Value> = None;
        // A handle the snapshot lacks, or a row the selection's panel does not draw,
        // is refused before anything is edited.
        let refusal = if selected["ok"] != true {
            Some(
                selected["error"]
                    .as_str()
                    .unwrap_or("selection failed")
                    .to_owned(),
            )
        } else if let Some(from) = from {
            // All or nothing: one refused row refuses the whole match, and nothing is committed.
            if let Err(error) = match_properties(app, from, &targets) {
                return Ok(refused(Vec::new(), &error));
            }
            None
        } else if let Some((sets, beam_sets, names, erase)) = rebar {
            let bars = if sets.is_empty() {
                Ok(())
            } else {
                app.structure_column_rebar(sets)
            };
            match bars {
                Err(error) => Some(error),
                Ok(()) => {
                    // All or nothing: refused beam bars, a refused name or a refused label
                    // refuses the column bars with it, and nothing is committed.
                    if !beam_sets.is_empty() {
                        if let Err(error) = app.structure_beam_rebar(beam_sets) {
                            return Ok(refused(Vec::new(), &error));
                        }
                    }
                    if let Err(error) = app.structure_name_column_types(names) {
                        return Ok(refused(Vec::new(), &error));
                    }
                    if !erase.is_empty() {
                        if let Err(error) = app.structure_erase_labels(erase) {
                            return Ok(refused(Vec::new(), &error));
                        }
                    }
                    None
                }
            }
        } else if let Some(bars) = footing {
            app.structure_footing_bars(bars).err()
        } else if let Some((side, cm)) = projection {
            app.structure_footing_projection(side, cm).err()
        } else {
            control.and_then(|control| app.structure_selection_control(control).err())
        };
        let after = Image::capture(app.document());
        let commit = session.commit(app, before, after);
        let (_, mut lines) = session.command_and_lines(app, &json!({}));
        self.commit_files.extend(session.commit_files);
        let mut commit = commit?;
        if let (Some(record), true) = (grid_record, refusal.is_none() && !commit.is_null()) {
            match commit["xrecords"].as_array_mut() {
                Some(records) => records.push(record),
                None => commit["xrecords"] = json!([record]),
            }
        }
        if let Some(error) = &refusal {
            lines.push(json!({"kind":"Error","text":error}));
        }
        // ExtremeCAD refuses an edit on its Error line and changes nothing. Follow
        // notices also use Error lines, so an edit that changed the drawing applied.
        if commit.is_null() {
            let error = lines
                .iter()
                .find(|line| line["kind"] == "Error")
                .and_then(|line| line["text"].as_str())
                .map(str::to_owned);
            if let Some(error) = error {
                return Ok(json!({"status":"refused","lines":lines,"command":null,
                    "panel":null,"commit":null,"error":error}));
            }
        }
        Ok(json!({"status":"completed","lines":lines,"command":null,"panel":null,
            "commit":commit,"error":null}))
    }

    fn input(&mut self, input: &str) -> Result<Value, String> {
        let session = self
            .session
            .as_mut()
            .ok_or_else(|| "no session".to_owned())?;
        let app = self.app.as_mut().ok_or_else(|| "no session".to_owned())?;
        let input: Value =
            serde_json::from_str(input).map_err(|error| format!("invalid JSON: {error}"))?;
        let kind = input["kind"]
            .as_str()
            .ok_or_else(|| "Unknown input kind".to_owned())?;
        if kind == "control" {
            let text = |key: &str| {
                input[key]
                    .as_str()
                    .ok_or_else(|| format!("a control needs a {key}"))
            };
            let (field, value) = (text("field")?, text("value")?);
            // A Style row edits the drawing's styles, not the tool's settings: the host's own
            // style code runs, and a refusal is an Error line of the reply (the tool goes on).
            let control = if style_rows::is_style_field(field) {
                None
            } else {
                Some(control_for(app, field, value)?)
            };
            let before = Image::capture(app.document());
            match control {
                Some(control) => app.structure_control(control),
                None => {
                    if let Err(message) = style_rows::apply(app, field, value) {
                        app.push_error(&message);
                    }
                }
            }
            let state = protocol(app, json!({"op":"state"}));
            let status = if state["command"].is_null() {
                "completed"
            } else {
                "waiting_input"
            };
            let reply = session.reply(app, json!({"status":status,"state":state}), before);
            if reply.is_err() {
                self.end();
            }
            return reply;
        }
        let request = match kind {
            "point" => json!({"op":"input","kind":"point","point":input["point"],"space":"wcs"}),
            "token" | "text" => json!({"op":"input","kind":kind,"text":input["text"]}),
            "enter" => json!({"op":"input","kind":"enter"}),
            "cancel" => json!({"op":"cancel"}),
            "selection" => {
                let requested = handles(&input, "handles")?;
                let missing: HashSet<_> = requested
                    .iter()
                    .copied()
                    .filter(|handle| {
                        app.document()
                            .is_none_or(|doc| doc.get_entity(Handle::new(*handle)).is_none())
                    })
                    .collect();
                if !missing.is_empty() {
                    let filtered = snapshot::filter_selection(&session.snapshot, &missing)?;
                    let (document, _) = ecad::io::load_bytes_finalized_with_mline_conversion(
                        Path::new("snapshot.dxf"),
                        filtered,
                        false,
                    )?;
                    let entities = document
                        .entities()
                        .filter(|entity| missing.contains(&entity.common().handle.value()))
                        .cloned()
                        .collect();
                    app.add_entities(entities);
                    session.convert_old_beams(app)?;
                }
                let requested = present(app, &requested);
                let selected = protocol(app, json!({"op":"select","handles":requested}));
                if selected["ok"] != true {
                    return Err(selected["error"]
                        .as_str()
                        .unwrap_or("selection failed")
                        .to_owned());
                }
                json!({"op":"input","kind":"selection"})
            }
            _ => return Err(format!("Unknown input kind: {kind}")),
        };
        let before = Image::capture(app.document());
        let reply = protocol(app, request);
        let reply = session.reply(app, reply, before);
        if reply.is_err() {
            self.end();
        }
        reply
    }
}

/// A match of the source on `from` onto `targets`, which are selected: its choices first (State, Kind,
/// Type), then its sizes (so a beam made Inverted takes its Upper), each through the Options panel path
/// of the selection. One refused row (ExtremeCAD's Error line with the drawing unchanged by that row)
/// refuses the whole match, `Err` its message: the caller commits nothing, so the rows before it are
/// not kept.
fn match_properties(app: &mut Headless, from: u64, targets: &[u64]) -> Result<(), String> {
    let controls = match_controls(app, from, targets)?;
    for control in controls {
        let before = Image::capture(app.document());
        let history = app.history_len();
        app.structure_selection_control(control)?;
        let refusal = app
            .history_since(history)
            .into_iter()
            .find_map(|(kind, text)| (kind == "Error").then_some(text));
        // Follow notices also use Error lines, so a row that changed the drawing applied.
        if let Some(error) = refusal {
            if !before.differs(&Image::capture(app.document())) {
                return Err(error);
            }
        }
    }
    Ok(())
}

/// The controls that give the destinations the source's properties, in the order they are applied: the
/// source's panel rows as ExtremeCAD's Options panel shows them, choices first, then the sizes. Angle is
/// not copied (a column keeps its own), and a slab with no rib type has no rib width or reinforcement to
/// give. `Err` is the refusal of a source that has no panel, or of destinations that are not all of the
/// source's kind.
fn match_controls(
    app: &Headless,
    from: u64,
    targets: &[u64],
) -> Result<Vec<StructureControl>, String> {
    let document = app.document().ok_or_else(|| "no session".to_owned())?;
    let read = |handle: Handle| {
        let record = StructRecord::read(document, handle).ok()??;
        let rotation = match document.get_entity(handle) {
            Some(EntityType::Insert(insert)) => Some(insert.rotation),
            _ => None,
        };
        Some((record, rotation))
    };
    let source_record = read(Handle::new(from)).map(|(record, _)| record);
    let destination_records: Vec<Option<StructRecord>> = targets
        .iter()
        .map(|handle| read(Handle::new(*handle)).map(|(record, _)| record))
        .collect();
    let source = Headless::selection_panel([Handle::new(from)], read)
        .ok_or_else(|| "The source object has no properties to match.".to_owned())?;
    let destinations = Headless::selection_panel(targets.iter().map(|handle| Handle::new(*handle)), read);
    if destinations.map(|panel| panel.kind) != Some(source.kind) {
        return Err("The destination objects are not all of the same kind as the source.".to_owned());
    }
    let mut controls: Vec<StructureControl> = choice_rows(&source)
        .into_iter()
        .filter_map(|(_, current)| current)
        .collect();
    let ribbed = source
        .rib_name
        .as_deref()
        .is_some_and(|name| !name.trim().is_empty());
    for (field, name, _) in FIELDS {
        let rib_detail = matches!(
            field,
            StructureField::RibWidth | StructureField::RibReinforcement
        );
        if name == "Angle" || !source.has_field(field) || (rib_detail && !ribbed) {
            continue;
        }
        if let Some(text) = source.shown(field) {
            controls.push(StructureControl::Field(field, text));
        }
    }
    order_inverted_heights(&mut controls, &source_record, &destination_records);
    order_slab_rows(&mut controls, &source_record, &destination_records);
    Ok(controls)
}

/// A hollow slab is valid only while its topping is thinner than its thickness (the rib depth
/// under it is the difference), and each row is applied alone, so Type then Thickness then Topping
/// can pass through a state no slab may be in: a solid slab of 6 cm made hollow while it still
/// stores the 7 cm topping, or a hollow slab given a thickness not over the topping it has. When
/// some destination would be in such a state, the rows are put in an order in which none is: the
/// Thickness row first, then Type, then Topping, and, when every destination is hollow already, a
/// first Topping row of 0.1 cm (the least a topping is) so the Thickness row cannot meet a thick
/// topping. Otherwise the rows keep their order, and a destination no order can take is refused
/// by the row that cannot be applied, with its reason.
fn order_slab_rows(
    controls: &mut Vec<StructureControl>,
    source: &Option<StructRecord>,
    destinations: &[Option<StructRecord>],
) {
    let Some(StructRecord::Object(StructKind::Slab {
        slab_type: source_type,
        thickness_cm: source_thickness,
        topping_cm: source_topping,
        ..
    })) = source
    else {
        return;
    };
    if !source_type.is_hollow() {
        return;
    }
    let type_row = controls
        .iter()
        .position(|control| matches!(control, StructureControl::Type(_)));
    let thickness_row = controls.iter().position(|control| {
        matches!(control, StructureControl::Field(StructureField::Thickness, _))
    });
    let topping_row = controls.iter().position(|control| {
        matches!(control, StructureControl::Field(StructureField::Topping, _))
    });
    let (Some(type_row), Some(thickness_row), Some(topping_row)) =
        (type_row, thickness_row, topping_row)
    else {
        return;
    };
    // Each destination slab as (hollow, thickness, topping); what a row does to it is applied
    // the way the Options panel applies it: a Topping row takes only a hollow slab.
    let slabs: Vec<(bool, f64, f64)> = destinations
        .iter()
        .filter_map(|record| match record {
            Some(StructRecord::Object(StructKind::Slab {
                slab_type,
                thickness_cm,
                topping_cm,
                ..
            })) => Some((slab_type.is_hollow(), *thickness_cm, *topping_cm)),
            _ => None,
        })
        .collect();
    #[derive(Clone, Copy)]
    enum Row {
        Type,
        Thickness,
        Topping(f64),
    }
    let valid = |order: &[Row]| {
        slabs.iter().all(|&(hollow, thickness, topping)| {
            let (mut hollow, mut thickness, mut topping) = (hollow, thickness, topping);
            order.iter().all(|row| {
                match *row {
                    Row::Type => hollow = true,
                    Row::Thickness => thickness = *source_thickness,
                    Row::Topping(value) if hollow => topping = value,
                    Row::Topping(_) => {}
                }
                !hollow || topping < thickness
            })
        })
    };
    let source_topping = *source_topping;
    let default = [Row::Type, Row::Thickness, Row::Topping(source_topping)];
    if valid(&default) {
        return;
    }
    let all_hollow = slabs.iter().all(|&(hollow, ..)| hollow);
    let reordered = [
        Row::Topping(0.1),
        Row::Thickness,
        Row::Type,
        Row::Topping(source_topping),
    ];
    let plain = [Row::Thickness, Row::Type, Row::Topping(source_topping)];
    let rows: Vec<StructureControl> = if all_hollow && valid(&reordered) {
        vec![
            StructureControl::Field(StructureField::Topping, "0.1".to_owned()),
            controls[thickness_row].clone(),
            controls[type_row].clone(),
            controls[topping_row].clone(),
        ]
    } else if valid(&plain) {
        vec![
            controls[thickness_row].clone(),
            controls[type_row].clone(),
            controls[topping_row].clone(),
        ]
    } else {
        return;
    };
    let mut taken = [type_row, thickness_row, topping_row];
    taken.sort_unstable();
    // The three rows leave their places and the new order goes in at the first of them, so
    // any row between (none today) keeps its place after them.
    let first = taken[0];
    for index in taken.into_iter().rev() {
        controls.remove(index);
    }
    for (offset, row) in rows.into_iter().enumerate() {
        controls.insert(first + offset, row);
    }
}

/// An inverted beam is valid only while its upper height does not exceed its depth, and each row is
/// planned alone, so the Depth row followed by the Upper row can pass through a state that no beam may
/// be in: a destination that goes inverted with the default upper height (at most 50 cm) and then takes
/// a smaller depth, or one that is inverted already with an upper height above the depth of the source.
/// When some destination would be in that state, the depth first goes to the largest upper height the
/// destinations then hold (which is above the source's depth, so the source's upper height fits), then
/// the Upper row, then the source's depth: Depth(bound), Upper, Depth(source). Otherwise the rows keep
/// their order, which is safe because every upper height is then at most the source's depth.
fn order_inverted_heights(
    controls: &mut Vec<StructureControl>,
    source: &Option<StructRecord>,
    destinations: &[Option<StructRecord>],
) {
    let find = |controls: &[StructureControl], wanted: StructureField| {
        controls.iter().position(|control| {
            matches!(control, StructureControl::Field(field, _) if *field == wanted)
        })
    };
    let (Some(depth_row), Some(upper_row)) = (
        find(controls, StructureField::Depth),
        find(controls, StructureField::Upper),
    ) else {
        return;
    };
    let Some(StructRecord::Object(StructKind::Beam { depth_cm: source_depth, .. })) = source else {
        return;
    };
    // The upper height each destination holds once the Kind row has run.
    let bound = destinations
        .iter()
        .filter_map(|record| match record {
            Some(StructRecord::Object(StructKind::Beam { depth_cm, kind, upper_cm, .. })) => {
                Some(if *kind == BeamKind::Inverted {
                    *upper_cm
                } else {
                    DEFAULT_INVERTED_UPPER_CM.min(*depth_cm)
                })
            }
            _ => None,
        })
        .fold(0.0f64, f64::max);
    if bound <= *source_depth || upper_row < depth_row {
        return;
    }
    let upper = controls.remove(upper_row);
    controls.insert(depth_row, StructureControl::Field(StructureField::Depth, format!("{bound}")));
    controls.insert(depth_row + 1, upper);
}

/// A layer's colour as the commit carries it: `{"name":..,"aci":3}` or `{"name":..,"rgb":[r,g,b]}`.
/// A colour a layer cannot have (ByLayer, ByBlock) is not carried.
fn layer_json(name: &str, color: Color) -> Option<Value> {
    match color {
        Color::Index(index) => Some(json!({"name":name,"aci":index})),
        Color::Rgb { r, g, b } => Some(json!({"name":name,"rgb":[r, g, b]})),
        _ => None,
    }
}

struct Image {
    entities: BTreeMap<u64, Arc<EntityType>>,
    blocks: BTreeMap<String, BTreeMap<u64, Arc<EntityType>>>,
    insunits: Option<i16>,
    /// The drawing's mark catalogue, `None` with no catalogue or one that cannot be read.
    marks: Option<ecad::structural::marks::Marks>,
    /// The colour of every layer by name: a style edit changes layers, which no entity carries.
    layers: BTreeMap<String, Color>,
    /// The entries of the structural style record (layer and hatch looks, as stored), empty with
    /// none: the commit carries the record whole when a step changed them.
    style: Vec<(i16, String)>,
}

impl Image {
    /// Whether `after` differs from this image in anything a commit carries.
    fn differs(&self, after: &Image) -> bool {
        self.entities.len() != after.entities.len()
            || after.entities.iter().any(|(handle, entity)| {
                self.entities
                    .get(handle)
                    .is_none_or(|before| !Arc::ptr_eq(before, entity))
            })
            || self.blocks.len() != after.blocks.len()
            || !changed_blocks(self, after).is_empty()
            || self.insunits != after.insunits
            || self.marks != after.marks
            || self.layers != after.layers
            || self.style != after.style
    }

    fn capture(document: Option<&CadDocument>) -> Self {
        let entities = document
            .into_iter()
            .flat_map(|doc| {
                doc.model_space_entities().filter_map(move |entity| {
                    let handle = entity.common().handle;
                    doc.get_entity_arc(handle)
                        .map(|entity| (handle.value(), entity))
                })
            })
            .collect();
        let blocks = document
            .into_iter()
            .flat_map(|doc| {
                doc.block_records
                    .iter()
                    .filter(|block| {
                        !block.is_model_space()
                            && !block.is_paper_space()
                            && !block.is_layout()
                            && !block.is_anonymous()
                            && !block.flags.is_xref
                            && !block.flags.is_xref_overlay
                            && !block.name.contains('|')
                    })
                    .map(move |block| {
                        let entities = block
                            .entity_handles
                            .iter()
                            .filter_map(|handle| {
                                doc.get_entity_arc(*handle)
                                    .map(|entity| (handle.value(), entity))
                            })
                            .collect();
                        (block.name.clone(), entities)
                    })
            })
            .collect();
        Self {
            entities,
            blocks,
            insunits: document.map(|doc| doc.header.insertion_units),
            marks: document.and_then(|doc| ecad::structural::marks::read(doc).ok().flatten()),
            layers: document
                .into_iter()
                .flat_map(|doc| doc.layers.iter().map(|layer| (layer.name.clone(), layer.color)))
                .collect(),
            style: document.map(style::stored_entries).unwrap_or_default(),
        }
    }
}

fn changed_blocks(before: &Image, after: &Image) -> Vec<String> {
    after
        .blocks
        .iter()
        .filter(|(name, entities)| {
            before.blocks.get(*name).is_none_or(|before| {
                before.len() != entities.len()
                    || entities.iter().any(|(handle, entity)| {
                        before
                            .get(handle)
                            .is_none_or(|before| !Arc::ptr_eq(before, entity))
                    })
            })
        })
        .map(|(name, _)| name.clone())
        .collect()
}

impl Session {
    fn conversion_reply(&mut self, app: &mut Headless) -> Result<Value, String> {
        let before = Image::capture(app.document());
        self.convert_old_beams(app)?;
        self.reply(app, json!({"status":"completed"}), before)
    }

    fn convert_old_beams(&mut self, app: &mut Headless) -> Result<(), String> {
        let before = Image::capture(app.document());
        let handles = before
            .entities
            .keys()
            .chain(before.blocks.values().flat_map(|entities| entities.keys()))
            .map(|handle| Handle::new(*handle))
            .collect();
        app.convert_v1_mline_breaks(&handles)?;
        let after = Image::capture(app.document());
        self.converted
            .extend(after.entities.iter().filter_map(|(handle, entity)| {
                before.entities.get(handle)
                    .is_some_and(|before| !Arc::ptr_eq(before, entity))
                    .then_some(*handle)
            }));
        self.converted_blocks.extend(changed_blocks(&before, &after));
        Ok(())
    }

    fn commit(&mut self, app: &Headless, before: Image, after: Image) -> Result<Value, String> {
        if app.document().is_none() {
            return Err("no session".to_owned());
        }
        let added: Vec<_> = after
            .entities
            .keys()
            .filter(|handle| !before.entities.contains_key(*handle))
            .copied()
            .collect();
        let removed: Vec<_> = before
            .entities
            .keys()
            .filter(|handle| !after.entities.contains_key(*handle))
            .copied()
            .collect();
        let mut modified: Vec<_> = after
            .entities
            .iter()
            .filter(|(handle, entity)| {
                before
                    .entities
                    .get(*handle)
                    .is_some_and(|before| !Arc::ptr_eq(before, entity))
            })
            .map(|(handle, _)| *handle)
            .collect();
        let insunits = (before.insunits != after.insunits)
            .then_some(after.insunits)
            .flatten();
        let mut blocks = changed_blocks(&before, &after);
        // The mark catalogue is a record of the drawing, not an entity: the commit carries
        // it whole, only when this step changed it, so the plugin writes it in the same
        // transaction as the entities.
        let mut xrecords = match &after.marks {
            Some(marks) if before.marks != after.marks => vec![marks.xrecord_json()?],
            _ => Vec::new(),
        };
        // The styles are a record too, and a style edit changes layers no entity carries: the
        // record travels whole (the plugin keeps the floor height it holds itself), and only the
        // layers whose colour this step changed.
        if before.style != after.style {
            xrecords.push(style::stored_entries_json(&after.style));
        }
        let layers: Vec<_> = after
            .layers
            .iter()
            .filter(|(name, color)| before.layers.get(*name).is_some_and(|old| old != *color))
            .filter_map(|(name, color)| layer_json(name, *color))
            .collect();
        let mut commit = Value::Null;
        if !added.is_empty()
            || !removed.is_empty()
            || !modified.is_empty()
            || insunits.is_some()
            || !blocks.is_empty()
            || !xrecords.is_empty()
            || !layers.is_empty()
        {
            // Conversion alone does not commit a tool step. Carry it into the
            // first real commit, including beams merged through selection.
            modified.extend(self.converted.iter().copied().filter(|handle| {
                after.entities.contains_key(handle) && !added.contains(handle)
            }));
            modified.sort_unstable();
            modified.dedup();
            blocks.extend(self.converted_blocks.iter().cloned());
            blocks.sort();
            blocks.dedup();
            let changed: BTreeSet<_> = added.iter().chain(&modified).copied().collect();
            let mut links = serde_json::Map::new();
            for handle in &changed {
                if let Some(record) = after.entities[handle]
                    .common()
                    .extended_data
                    .get_record(ecad::structural::APP_NAME)
                {
                    let handles: Vec<_> = record
                        .values
                        .iter()
                        .filter_map(|value| match value {
                            XDataValue::Handle(handle) => Some(format!("{:X}", handle.value())),
                            _ => None,
                        })
                        .collect();
                    if !handles.is_empty() {
                        links.insert(format!("{handle:X}"), json!(handles));
                    }
                }
            }
            self.commits += 1;
            let dxf = if !changed.is_empty() || !blocks.is_empty() {
                let mut document = app
                    .document()
                    .ok_or_else(|| "no session".to_owned())?
                    .clone();
                let layout_owners: HashSet<_> = document
                    .block_records
                    .iter()
                    .filter(|block| {
                        block.is_model_space() || block.is_paper_space() || block.is_layout()
                    })
                    .map(|block| block.handle)
                    .collect();
                let layout_entities: HashSet<_> = document
                    .entities()
                    .filter(|entity| layout_owners.contains(&entity.common().owner_handle))
                    .map(|entity| entity.common().handle)
                    .collect();
                let erased: Vec<_> = document
                    .entities()
                    .filter(|entity| {
                        layout_entities.contains(&entity.common().handle)
                            && !changed.contains(&entity.common().handle.value())
                    })
                    .map(|entity| entity.common().handle)
                    .collect();
                for handle in erased {
                    document.remove_entity(handle);
                }
                let path = self
                    .work_dir
                    .join(format!("commit-{}-{}.dxf", self.serial, self.commits));
                self.commit_files.push(path.clone());
                ecad::io::save_as_version(&document, &path, codec::DxfVersion::AC1032)?;
                Some(path)
            } else {
                None
            };
            let hex = |handles: &[u64]| {
                handles
                    .iter()
                    .map(|handle| format!("{handle:X}"))
                    .collect::<Vec<_>>()
            };
            commit = json!({"dxf":dxf,"added":hex(&added),"modified":hex(&modified),"removed":hex(&removed),
                "links":links,"insunits":insunits,"blocks":blocks});
            if !xrecords.is_empty() {
                commit["xrecords"] = json!(xrecords);
            }
            if !layers.is_empty() {
                commit["layers"] = json!(layers);
            }
            self.converted.clear();
            self.converted_blocks.clear();
        }
        Ok(commit)
    }

    fn reply(&mut self, app: &mut Headless, reply: Value, before: Image) -> Result<Value, String> {
        let after = Image::capture(app.document());
        let commit = self.commit(app, before, after)?;
        let (command, lines) = self.command_and_lines(app, &reply);
        Ok(
            json!({"status":reply["status"],"lines":lines,"command":command,"panel":panel(app),
                "commit":commit,"error":reply["error"]}),
        )
    }

    fn command_and_lines(&mut self, app: &mut Headless, reply: &Value) -> (Value, Vec<Value>) {
        let lines: Vec<_> = app
            .history_since(self.history)
            .into_iter()
            .filter(|(kind, _)| kind != "Command")
            .map(|(kind, text)| json!({"kind":kind,"text":text}))
            .collect();
        self.history = app.history_len();
        let state = if reply.get("state").is_none() {
            protocol(app, json!({"op":"state"}))
        } else {
            reply["state"].clone()
        };
        let command = &state["command"];
        let command = if command.is_null() {
            Value::Null
        } else {
            json!({"name":command["name"],"prompt":command["prompt"],"accepts":command["accepts"],
                "base":command["base"],
                "options":command["options"].as_array().map(|options| options.iter().map(|option| {
                    json!({"label":option["label"],"keyword":option["keyword"]})
                }).collect::<Vec<_>>()).unwrap_or_default()})
        };
        self.command_waiting = !command.is_null();
        (command, lines)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::{CStr, CString};
    use std::sync::MutexGuard;
    use std::time::{SystemTime, UNIX_EPOCH};

    use codec::entities::{Block, BlockEnd, Insert, Line, LwPolyline, LwVertex};
    use codec::tables::BlockRecord;
    use codec::types::Vector3;
    use ecad::structural::{StructKind, StructRecord};

    pub(crate) struct Folder(pub(crate) PathBuf);

    impl Folder {
        pub(crate) fn new(name: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let folder = Self(std::env::temp_dir().join(format!(
                "ocs-acad-session-{}-{name}-{stamp}",
                std::process::id()
            )));
            std::fs::create_dir(&folder.0).expect("the test folder is created");
            folder
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    pub(crate) struct Calls {
        _guard: MutexGuard<'static, ()>,
    }

    pub(crate) fn calls() -> Calls {
        static SERIAL: Mutex<()> = Mutex::new(());
        let guard = Calls {
            _guard: SERIAL
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        };
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
        guard
    }

    impl Drop for Calls {
        fn drop(&mut self) {
            unsafe { crate::sb_acad_free(crate::sb_acad_session_end()) };
        }
    }

    fn take(pointer: *mut std::ffi::c_char) -> Value {
        assert!(!pointer.is_null());
        let text = unsafe { CStr::from_ptr(pointer) }
            .to_str()
            .expect("the reply is UTF-8")
            .to_owned();
        unsafe { crate::sb_acad_free(pointer) };
        serde_json::from_str(&text).expect("the reply is JSON")
    }

    pub(crate) fn begin(
        path: &Path,
        folder: &Folder,
        command: &str,
        selection: &[String],
    ) -> Value {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let request = CString::new(
            json!({"command":command,"work_dir":folder.0,"selection":selection}).to_string(),
        )
        .unwrap();
        take(unsafe { crate::sb_acad_session_begin(path.as_ptr(), request.as_ptr()) })
    }

    pub(crate) fn input(value: Value) -> Value {
        input_text(&value.to_string())
    }

    fn input_text(text: &str) -> Value {
        let input = CString::new(text).unwrap();
        take(unsafe { crate::sb_acad_session_input(input.as_ptr()) })
    }

    pub(crate) fn save(document: &CadDocument, folder: &Folder, name: &str) -> PathBuf {
        let path = folder.0.join(name);
        ecad::io::save_as_version(document, &path, codec::DxfVersion::AC1032)
            .expect("the drawing saves");
        path
    }

    pub(crate) fn load(path: &Path) -> CadDocument {
        ecad::io::load_bytes_finalized(path, std::fs::read(path).expect("the drawing is read"))
            .expect("the drawing loads")
            .0
    }

    pub(crate) fn oracle(path: &Path) -> Headless {
        let mut app = Headless::new();
        let reply = app.request(json!({"op":"open","path":path,"discard":true}));
        assert_eq!(reply["ok"], true, "{reply}");
        app
    }

    fn empty(folder: &Folder, insunits: i16) -> PathBuf {
        let mut document = CadDocument::new();
        document.header.insertion_units = insunits;
        save(&document, folder, "drawing.dxf")
    }

    /// Sends a palette change through the session.
    fn control(field: &str, value: &str) -> Value {
        input(json!({"kind":"control","field":field,"value":value}))
    }

    /// Puts a tool setting back when a test ends, also after a failed assertion: the worker is
    /// process-wide and keeps tool settings across sessions, as ExtremeCAD keeps them per
    /// drawing tab, so a changed setting would reach every later test.
    struct Restore(&'static str, &'static str, &'static str);

    impl Drop for Restore {
        fn drop(&mut self) {
            let Restore(command, field, value) = *self;
            let folder = Folder::new("restore");
            let path = empty(&folder, 6);
            let begun = begin(&path, &folder, command, &[]);
            let reply = control(field, value);
            let ended = take(crate::sb_acad_session_end());
            if !std::thread::panicking() {
                assert_eq!(begun["status"], "waiting_input", "{begun}");
                assert_eq!(reply["status"], "waiting_input", "{reply}");
                assert_eq!(ended["status"], "ended", "{ended}");
            }
        }
    }

    /// Every choice-based control shows one of its own choices.
    fn assert_choice_values(panel: &Value) {
        for control in panel["controls"].as_array().unwrap() {
            if let Some(choices) = control["choices"].as_array() {
                assert!(choices.contains(&control["value"]), "{control}");
            }
        }
    }

    /// A panel split in two: its Options rows (the ones the ribbon panel gives) and its Style
    /// rows (the Style group of the palette, which follow them).
    fn split_style(panel: &Value) -> (Value, Vec<Value>) {
        let (style, options): (Vec<Value>, Vec<Value>) = panel["controls"]
            .as_array()
            .unwrap()
            .iter()
            .cloned()
            .partition(|control| control["field"].as_str().unwrap().starts_with("Style"));
        (json!({"kind": panel["kind"], "controls": options}), style)
    }

    /// A Style row that is typed, not chosen.
    fn style_row(field: &str, label: &str, value: &str) -> Value {
        json!({"field":field,"label":label,"value":value,"choices":null})
    }

    /// The pattern row: a ComboBox of SOLID (once) and the catalogue names, on `pattern`.
    fn assert_pattern_row(row: &Value, pattern: &str) {
        assert_eq!(row["field"], "StylePattern", "{row}");
        assert_eq!(row["label"], "Hatch pattern", "{row}");
        assert_eq!(row["value"], pattern, "{row}");
        let choices = row["choices"].as_array().expect("the pattern row has choices");
        assert_eq!(choices[0], "SOLID", "{row}");
        assert!(choices.contains(&json!(pattern)), "{row}");
        assert_eq!(choices.iter().filter(|name| *name == "SOLID").count(), 1, "{row}");
    }

    /// The oracle app given the same ribbon control: the session's reply shows its prompt,
    /// its new lines and its panel.
    fn assert_control_matches(
        reply: &Value,
        app: &mut Headless,
        control: StructureControl,
        status: &str,
    ) {
        let history = app.history_len();
        app.structure_control(control);
        let state = protocol(app, json!({"op":"state"}));
        assert_command(reply, &json!({"status":status,"state":state}));
        assert_lines(reply, app, history);
        assert_eq!(reply["panel"], json!(panel(app)), "{reply}");
        assert_choice_values(&reply["panel"]);
    }

    #[test]
    fn column_control_at_the_first_prompt_matches_the_ribbon() {
        let _calls = calls();
        let _restore = Restore("COLUMN", "Width", "30");
        let folder = Folder::new("column-panel");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        let started = protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_command(&reply, &started);
        // ColumnSettings::DEFAULT supplies 30 x 60 cm, angle 0, Continuous.
        let (options, style) = split_style(&reply["panel"]);
        assert_eq!(
            options,
            json!({"kind":"Column","controls":[
                {"field":"Width","label":"Width (cm)","value":"30","choices":null},
                {"field":"Depth","label":"Depth (cm)","value":"60","choices":null},
                {"field":"Angle","label":"Angle (°)","value":"0","choices":null},
                {"field":"State","label":"State","value":"Continuous",
                    "choices":["Continuous","Stopped","Planted","Rotated"]},
                {"field":"BasePoint","label":"Base point","value":"Center",
                    "choices":["Center","TL","TC","TR","ML","MR","BL","BC","BR"]}
            ]})
        );
        // The Style group after them: the column layer colour, then the Continuous state hatch
        // (ANSI31 at scale 1, angle 0, in the hatch layer colour 8).
        assert_eq!(style.len(), 5, "{style:?}");
        assert_eq!(style[0], style_row("StyleColour", "Layer colour", "30"));
        assert_eq!(style[1], style_row("StyleHatchColour", "Hatch colour", "8"));
        assert_pattern_row(&style[2], "ANSI31");
        assert_eq!(style[3], style_row("StyleScale", "Hatch scale", "1"));
        assert_eq!(style[4], style_row("StyleAngle", "Hatch angle (\u{b0})", "0"));
        assert_eq!(reply["panel"], json!(panel(&app)));
        let prompt = reply["command"]["prompt"].clone();
        // 40 cm is the changed width used by the existing COLUMN tests.
        let reply = control("Width", "40");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["panel"]["controls"][0]["value"], "40");
        assert!(reply["command"]["prompt"]
            .as_str()
            .unwrap()
            .contains("Column 40x60 Continuous, angle 0, base Center."));
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Field(StructureField::Width, "40".to_owned()),
            "waiting_input",
        );
        // The tool still takes the AutoCAD client's input after a palette change.
        let before = app.document().unwrap().clone();
        let expected = protocol(
            &mut app,
            json!({"op":"input","kind":"point","point":[5,5,0],"space":"wcs"}),
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(placed["status"], "waiting_input", "{placed}");
        assert_command(&placed, &expected);
        assert_commit(&placed, &before, &app);
        assert_eq!(placed["commit"]["blocks"], json!(["STR COL 40x60 CONTINUOUS"]));
        let reply = control("Width", "30");
        assert_eq!(reply["panel"]["controls"][0]["value"], "30", "{reply}");
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Field(StructureField::Width, "30".to_owned()),
            "waiting_input",
        );
        assert_eq!(reply["command"]["prompt"], prompt);
        let ended = input(json!({"kind":"cancel"}));
        assert!(ended["command"].is_null());
        assert_eq!(ended.get("panel"), Some(&Value::Null));
    }

    #[test]
    fn rubber_band_origin_beam_reply_carries_the_first_point() {
        let _calls = calls();
        let folder = Folder::new("beam-base");
        let path = empty(&folder, 6);
        let started = begin(&path, &folder, "BEAM", &[]);
        assert_eq!(started["status"], "waiting_input", "{started}");
        assert_eq!(started["command"].get("base"), Some(&Value::Null));
        let reply = input(json!({"kind":"point","point":[5.0,5.0,0.0]}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["base"], json!([5.0,5.0,0.0]));
    }

    #[test]
    fn beam_control_mid_run_keeps_the_next_point_prompt() {
        let _calls = calls();
        let _restore = Restore("BEAM", "Width", "30");
        let folder = Folder::new("beam-control");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        let started = protocol(&mut app, json!({"op":"start","cmd":"BEAM"}));
        let reply = begin(&path, &folder, "BEAM", &[]);
        assert_command(&reply, &started);
        let expected = protocol(
            &mut app,
            json!({"op":"input","kind":"point","point":[0,0,0],"space":"wcs"}),
        );
        let reply = input(json!({"kind":"point","point":[0,0,0]}));
        assert_command(&reply, &expected);
        let prompt = reply["command"]["prompt"].clone();
        let reply = control("Width", "40");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["prompt"], prompt);
        assert_eq!(reply["panel"]["controls"][0]["value"], "40");
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Field(StructureField::Width, "40".to_owned()),
            "waiting_input",
        );
        let before = app.document().unwrap().clone();
        let expected = protocol(
            &mut app,
            json!({"op":"input","kind":"point","point":[6,0,0],"space":"wcs"}),
        );
        let placed = input(json!({"kind":"point","point":[6,0,0]}));
        assert_eq!(placed["status"], "waiting_input", "{placed}");
        assert_command(&placed, &expected);
        assert_commit(&placed, &before, &app);
        // Enter draws the run at the width the palette gave it, as ExtremeCAD does.
        let expected = protocol(&mut app, json!({"op":"input","kind":"enter"}));
        let drawn = input(json!({"kind":"enter"}));
        assert_command(&drawn, &expected);
        assert_commit(&drawn, &before, &app);
        assert!(!drawn["commit"]["added"].as_array().unwrap().is_empty(), "{drawn}");
    }

    #[test]
    fn beam_panel_lists_kind_and_justification_choices() {
        let _calls = calls();
        let _restore = Restore("BEAM", "Kind", "Dropped");
        let folder = Folder::new("beam-panel");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        protocol(&mut app, json!({"op":"start","cmd":"BEAM"}));
        let reply = begin(&path, &folder, "BEAM", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        // BeamSettings::default supplies 30 x 70 cm, Dropped, Zero.
        let (options, style) = split_style(&reply["panel"]);
        assert_eq!(
            options,
            json!({"kind":"Beam","controls":[
                {"field":"Width","label":"Width (cm)","value":"30","choices":null},
                {"field":"Depth","label":"Depth (cm)","value":"70","choices":null},
                {"field":"Kind","label":"Kind","value":"Dropped",
                    "choices":["Dropped","Hidden","RibUnderWall","Inverted","Strap"]},
                {"field":"Justify","label":"Justify","value":"Zero",
                    "choices":["Top","Zero","Bottom"]}
            ]})
        );
        // A beam has no hatch: its Style group is the colour of the layer of its kind.
        assert_eq!(style, [style_row("StyleColour", "Layer colour", "3")]);
        assert!(reply["command"]["prompt"]
            .as_str()
            .unwrap()
            .contains("(dropped, Zero)"));
        let reply = control("Kind", "Hidden");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["panel"]["controls"][2]["value"], "Hidden");
        // The kind row picks the layer the colour row shows.
        assert_eq!(
            split_style(&reply["panel"]).1,
            [style_row("StyleColour", "Layer colour", "6")]
        );
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Kind(BeamKind::Hidden),
            "waiting_input",
        );
        // The inverted kind adds the Upper field, which the palette sets like a size.
        let reply = control("Kind", "Inverted");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["panel"]["controls"][2],
            json!({"field":"Upper","label":"Upper height (cm)","value":"50","choices":null}),
            "{reply}"
        );
        assert_eq!(reply["panel"]["controls"][3]["value"], "Inverted", "{reply}");
        assert_eq!(
            split_style(&reply["panel"]).1,
            [style_row("StyleColour", "Layer colour", "40")]
        );
        let reply = control("Upper", "40");
        assert_eq!(reply["panel"]["controls"][2]["value"], "40", "{reply}");
        let _ = control("Upper", "50");
        let reply = control("Kind", "Dropped");
        assert_eq!(reply["panel"]["controls"][2]["value"], "Dropped", "{reply}");
    }

    #[test]
    fn slab_panel_lists_type_thickness_topping_and_band() {
        let _calls = calls();
        let _restore = Restore("SLAB", "Type", "X");
        let folder = Folder::new("slab-panel");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        protocol(&mut app, json!({"op":"start","cmd":"SLAB"}));
        let reply = begin(&path, &folder, "SLAB", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        // SlabSettings::default supplies HollowX, thickness 25 cm, topping 7 cm, band 30 cm.
        let (options, style) = split_style(&reply["panel"]);
        assert_eq!(
            options,
            json!({"kind":"Slab","controls":[
                {"field":"Thickness","label":"Thickness (cm)","value":"25","choices":null},
                {"field":"Topping","label":"Topping (cm)","value":"7","choices":null},
                {"field":"Band","label":"Band (cm)","value":"30","choices":null},
                {"field":"Type","label":"Type","value":"X",
                    "choices":["X","Y","XY","Solid","Flat"]}
            ]})
        );
        // A hollow slab: the outline layer colour and the hatch of the ribs (ANSI32 at 1.5, 315 degrees).
        assert_eq!(style.len(), 5, "{style:?}");
        assert_eq!(style[0], style_row("StyleColour", "Layer colour", "253"));
        assert_eq!(style[1], style_row("StyleHatchColour", "Rib colour", "8"));
        assert_pattern_row(&style[2], "ANSI32");
        assert_eq!(style[3], style_row("StyleScale", "Hatch scale", "1.5"));
        assert_eq!(style[4], style_row("StyleAngle", "Hatch angle (\u{b0})", "315"));
        let reply = control("Type", "Solid");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["panel"]["controls"][2]["value"], "Solid");
        // A solid slab draws no ribs: only the outline colour is left of the Style group, and it
        // has no topping row (that row is the hollow slab's).
        assert_eq!(
            split_style(&reply["panel"]).1,
            [style_row("StyleColour", "Layer colour", "253")]
        );
        let fields: Vec<_> = split_style(&reply["panel"]).0["controls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|control| control["field"].clone())
            .collect();
        assert_eq!(fields, [json!("Thickness"), json!("Band"), json!("Type")]);
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Type(SlabType::Solid),
            "waiting_input",
        );
        // The type row picks the look the hatch rows show: the XY ribs are squares at angle 0.
        let reply = control("Type", "XY");
        let style = split_style(&reply["panel"]).1;
        assert_eq!(style[1], style_row("StyleHatchColour", "Rib colour", "8"));
        assert_pattern_row(&style[2], "SQUARE");
        assert_eq!(style[4], style_row("StyleAngle", "Hatch angle (\u{b0})", "0"));
        let reply = control("Type", "X");
        assert_eq!(reply["panel"]["controls"][3]["value"], "X", "{reply}");
    }

    /// The value of the panel row `field` of a reply, or `None` when the panel has no such row.
    fn reply_row(reply: &Value, field: &str) -> Option<Value> {
        reply["panel"]["controls"]
            .as_array()?
            .iter()
            .find(|control| control["field"] == field)
            .map(|control| control["value"].clone())
    }

    /// The text of the first Error line of a reply.
    fn error_line(reply: &Value) -> String {
        reply["lines"]
            .as_array()
            .unwrap()
            .iter()
            .find(|line| line["kind"] == "Error")
            .unwrap_or_else(|| panic!("no Error line in {reply}"))["text"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    #[test]
    fn slab_topping_row_is_edited_in_the_palette_and_refused_at_the_thickness() {
        let _calls = calls();
        let _restore_type = Restore("SLAB", "Type", "X");
        let _restore_topping = Restore("SLAB", "Topping", "7");
        let folder = Folder::new("slab-topping");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        protocol(&mut app, json!({"op":"start","cmd":"SLAB"}));
        let reply = begin(&path, &folder, "SLAB", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply_row(&reply, "Topping"), Some(json!("7")), "{reply}");
        // A valid topping is the row the ribbon sets: the same prompt, lines and panel.
        let reply = control("Topping", "10");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply_row(&reply, "Topping"), Some(json!("10")), "{reply}");
        assert_control_matches(
            &reply,
            &mut app,
            StructureControl::Field(StructureField::Topping, "10".to_owned()),
            "waiting_input",
        );
        // A topping that is not less than the thickness (25 cm), not over 0 or not a number is
        // refused on the Error line, which is where the palette footer reads it; the row and
        // the tool keep what they had.
        for (value, reason) in [
            ("25", "must be less than the slab thickness 25 cm"),
            ("40", "must be less than the slab thickness 25 cm"),
            ("0", "more than 0"),
            ("-3", "more than 0"),
            ("abc", "must be a number"),
        ] {
            let reply = control("Topping", value);
            assert_eq!(reply["status"], "waiting_input", "{reply}");
            assert_eq!(reply_row(&reply, "Topping"), Some(json!("10")), "{reply}");
            assert_eq!(reply_row(&reply, "Thickness"), Some(json!("25")), "{reply}");
            assert!(error_line(&reply).contains(reason), "{value}: {reply}");
        }
        // A thickness not over the topping is refused too, and the thickness stays.
        let reply = control("Thickness", "10");
        assert_eq!(reply_row(&reply, "Thickness"), Some(json!("25")), "{reply}");
        assert!(
            error_line(&reply).contains("must be less than the slab thickness 10 cm"),
            "{reply}"
        );
        // A solid slab has no topping: the row is gone and a Topping control is refused.
        let reply = control("Type", "Solid");
        assert_eq!(reply_row(&reply, "Topping"), None, "{reply}");
        let reply = control("Topping", "5");
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["error"], "this tool has no Topping");
        // Every hollow type has it, with the value the tool kept.
        for slab_type in ["XY", "Y", "X"] {
            let reply = control("Type", slab_type);
            assert_eq!(reply_row(&reply, "Topping"), Some(json!("10")), "{reply}");
        }
    }

    #[test]
    fn wall_panel_lists_thickness_and_state() {
        let _calls = calls();
        let folder = Folder::new("wall-panel");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        protocol(&mut app, json!({"op":"start","cmd":"WALL"}));
        let reply = begin(&path, &folder, "WALL", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["panel"], json!(panel(&app)));
        let (options, style) = split_style(&reply["panel"]);
        let controls = options["controls"].as_array().unwrap();
        let fields: Vec<_> = controls
            .iter()
            .map(|control| (control["field"].clone(), control["label"].clone()))
            .collect();
        assert_eq!(
            fields,
            [
                (json!("Thickness"), json!("Thickness (cm)")),
                (json!("State"), json!("State")),
                (json!("Justify"), json!("Justify")),
            ]
        );
        assert_eq!(reply["panel"]["kind"], "Wall");
        // The wall layer colour and the hatch of the state, in the hatch layer colour.
        assert_eq!(style[0], style_row("StyleColour", "Layer colour", "25"));
        assert_eq!(style[1], style_row("StyleHatchColour", "Hatch colour", "8"));
        assert_eq!(style[2]["field"], "StylePattern");
        assert_eq!(
            controls[1]["choices"],
            json!(["Continuous", "Stopped", "Planted", "Rotated"])
        );
        assert_choice_values(&reply["panel"]);
    }

    #[test]
    fn refused_controls_keep_the_waiting_command() {
        let _calls = calls();
        let folder = Folder::new("control-refused");
        let path = empty(&folder, 6);
        let started = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(started["status"], "waiting_input", "{started}");
        for (field, value, error) in [
            ("Band", "5", "this tool has no Band"),
            ("Topping", "5", "this tool has no Topping"),
            ("Thickness", "5", "this tool has no Thickness"),
            ("State", "Bogus", "Bogus is not a State choice"),
            ("Kind", "Hidden", "this tool has no Kind"),
        ] {
            let reply = control(field, value);
            assert_eq!(reply["status"], "failed", "{reply}");
            assert_eq!(reply["error"], error);
            assert_eq!(reply["command"], started["command"]);
            assert_eq!(reply["panel"], started["panel"]);
        }
        let reply = input(json!({"kind":"control","field":"Width"}));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["error"], "a control needs a value");
        assert_eq!(reply["command"], started["command"]);
        let ended = input(json!({"kind":"cancel"}));
        assert!(ended["command"].is_null(), "{ended}");
        let reply = control("Width", "40");
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["error"], "no structural tool is waiting for a size");
        assert!(reply["command"].is_null());
        let opening = begin(&path, &folder, "OPENING", &[]);
        assert_eq!(opening["status"], "waiting_input", "{opening}");
        let reply = control("Width", "40");
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["command"], opening["command"]);
        assert!(reply["panel"].is_null());
    }

    #[test]
    fn commands_without_a_structure_panel_report_null() {
        let _calls = calls();
        let folder = Folder::new("no-panel");
        let path = empty(&folder, 6);
        for command in ["OPENING", "COLGROUP"] {
            let reply = begin(&path, &folder, command, &[]);
            assert_ne!(reply["status"], "failed", "{reply}");
            assert_eq!(reply.get("panel"), Some(&Value::Null), "{reply}");
        }
    }

    fn metadata(reply: &Value) -> Value {
        let command = &reply["state"]["command"];
        if command.is_null() {
            return Value::Null;
        }
        json!({"name":command["name"],"prompt":command["prompt"],"accepts":command["accepts"],
            "base":command["base"],
            "options":command["options"].as_array().unwrap().iter().map(|option| {
                json!({"label":option["label"],"keyword":option["keyword"]})
            }).collect::<Vec<_>>()})
    }

    fn assert_command(actual: &Value, expected: &Value) {
        assert_eq!(actual["status"], expected["status"], "{actual}");
        assert_eq!(actual["command"], metadata(expected));
        assert_eq!(actual["error"], expected["error"]);
    }

    fn assert_lines(reply: &Value, app: &Headless, from: usize) {
        let lines: Vec<_> = app
            .history_since(from)
            .into_iter()
            .filter(|(kind, _)| kind != "Command")
            .map(|(kind, text)| json!({"kind":kind,"text":text}))
            .collect();
        assert_eq!(reply["lines"], json!(lines));
    }

    fn entity_handles(document: &CadDocument) -> BTreeSet<u64> {
        document
            .model_space_entities()
            .map(|entity| entity.common().handle.value())
            .collect()
    }

    fn assert_insert(
        actual: &Insert,
        expected: &Insert,
        document: &CadDocument,
        source: &CadDocument,
    ) {
        assert_eq!(actual, expected);
        assert!(document.block_records.contains(&actual.block_name));
        let actual_content: Vec<_> = document.entities_in_block(&actual.block_name).collect();
        let expected_content: Vec<_> = source.entities_in_block(&expected.block_name).collect();
        assert!(!actual_content.is_empty());
        assert_eq!(actual_content.len(), expected_content.len());
        for (actual, expected) in actual_content.into_iter().zip(expected_content) {
            match (actual, expected) {
                (EntityType::Insert(actual), EntityType::Insert(expected)) => {
                    assert_insert(actual, expected, document, source)
                }
                _ => assert_eq!(actual, expected),
            }
        }
    }

    fn assert_commit(reply: &Value, before: &CadDocument, app: &Headless) -> Option<CadDocument> {
        let after = app.document().unwrap();
        let old = entity_handles(before);
        let new = entity_handles(after);
        let added: Vec<_> = new.difference(&old).copied().collect();
        let removed: Vec<_> = old.difference(&new).copied().collect();
        let modified: Vec<_> = old
            .intersection(&new)
            .copied()
            .filter(|handle| {
                !Arc::ptr_eq(
                    &before.get_entity_arc(Handle::new(*handle)).unwrap(),
                    &after.get_entity_arc(Handle::new(*handle)).unwrap(),
                )
            })
            .collect();
        let insunits = (before.header.insertion_units != after.header.insertion_units)
            .then_some(after.header.insertion_units);
        let commit = &reply["commit"];
        if added.is_empty() && removed.is_empty() && modified.is_empty() && insunits.is_none() {
            assert!(commit.is_null(), "{reply}");
            return None;
        }
        let hex = |values: &[u64]| {
            json!(values
                .iter()
                .map(|handle| format!("{handle:X}"))
                .collect::<Vec<_>>())
        };
        assert_eq!(commit["added"], hex(&added), "{reply}");
        assert_eq!(commit["removed"], hex(&removed));
        assert_eq!(commit["modified"], hex(&modified));
        assert_eq!(commit["insunits"], json!(insunits));
        let changed: BTreeSet<_> = added.iter().chain(&modified).copied().collect();
        let mut links = serde_json::Map::new();
        for handle in &changed {
            let entity = after.get_entity(Handle::new(*handle)).unwrap();
            if let Some(record) = entity
                .common()
                .extended_data
                .get_record(ecad::structural::APP_NAME)
            {
                let parents: Vec<_> = record
                    .values
                    .iter()
                    .filter_map(|value| match value {
                        XDataValue::Handle(handle) => Some(format!("{:X}", handle.value())),
                        _ => None,
                    })
                    .collect();
                if !parents.is_empty() {
                    links.insert(format!("{handle:X}"), json!(parents));
                }
            }
        }
        assert_eq!(commit["links"], Value::Object(links));
        if changed.is_empty() {
            assert!(commit["dxf"].is_null());
            return None;
        }
        let path = Path::new(commit["dxf"].as_str().expect("a commit file is returned"));
        assert!(path.is_file());
        let document = load(path);
        let expected_path = path.with_file_name("expected.dxf");
        ecad::io::save_as_version(after, &expected_path, codec::DxfVersion::AC1032)
            .expect("the reference drawing saves");
        let expected_document = load(&expected_path);
        assert_eq!(entity_handles(&document), changed);
        for handle in changed {
            let actual = document.get_entity(Handle::new(handle)).unwrap();
            let expected = expected_document.get_entity(Handle::new(handle)).unwrap();
            match (actual, expected) {
                (EntityType::Insert(actual), EntityType::Insert(expected)) => {
                    assert_insert(actual, expected, &document, &expected_document)
                }
                _ => assert_eq!(actual, expected),
            }
        }
        Some(document)
    }

    pub(crate) fn draw_column(app: &mut Headless, point: [f64; 3]) -> u64 {
        let old = entity_handles(app.document().unwrap());
        let started = protocol(app, json!({"op":"start","cmd":"COLUMN"}));
        assert_eq!(started["status"], "waiting_input", "{started}");
        let placed = protocol(
            app,
            json!({"op":"input","kind":"point","point":point,"space":"wcs"}),
        );
        assert_ne!(placed["status"], "failed", "{placed}");
        let ended = protocol(app, json!({"op":"input","kind":"enter"}));
        assert_eq!(ended["status"], "completed", "{ended}");
        app.document()
            .unwrap()
            .model_space_entities()
            .find(|entity| {
                !old.contains(&entity.common().handle.value())
                    && matches!(entity, EntityType::Insert(_))
            })
            .expect("COLUMN added an INSERT")
            .common()
            .handle
            .value()
    }

    fn block_line(document: &mut CadDocument, name: &str) -> Handle {
        let owner = document.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = owner;
        record.block_entity_handle = document.allocate_handle();
        record.block_end_handle = document.allocate_handle();
        let mut start = Block::new(name, Vector3::ZERO);
        start.common.handle = record.block_entity_handle;
        start.common.owner_handle = owner;
        let mut end = BlockEnd::new();
        end.common.handle = record.block_end_handle;
        end.common.owner_handle = owner;
        document.block_records.add(record).unwrap();
        document.add_entity(EntityType::Block(start)).unwrap();
        // The same origin-to-(5,5,0) line as the snapshot filter tests.
        let mut line = Line::from_points(Vector3::ZERO, Vector3::new(5.0, 5.0, 0.0));
        line.common.owner_handle = owner;
        let handle = document.add_entity(EntityType::Line(line)).unwrap();
        document.add_entity(EntityType::BlockEnd(end)).unwrap();
        handle
    }

    #[test]
    fn changed_blocks_tracks_entity_edits_additions_and_removals() {
        let mut document = CadDocument::new();
        let line = block_line(&mut document, "CHAIR");
        let before = Image::capture(Some(&document));
        let Some(EntityType::Line(entity)) = document.get_entity_mut(line) else {
            panic!("the block contains its line");
        };
        // Project the fixture's (5,5,0) endpoint onto the x axis: (5,0,0).
        entity.end = Vector3::new(5.0, 0.0, 0.0);
        assert_eq!(
            changed_blocks(&before, &Image::capture(Some(&document))),
            vec!["CHAIR".to_owned()]
        );
        let before = Image::capture(Some(&document));
        let mut added = document.get_entity(line).unwrap().clone();
        added.common_mut().handle = Handle::NULL;
        let added = document.add_entity(added).unwrap();
        assert_eq!(
            changed_blocks(&before, &Image::capture(Some(&document))),
            vec!["CHAIR".to_owned()]
        );
        let before = Image::capture(Some(&document));
        document.remove_entity(added).unwrap();
        assert_eq!(
            changed_blocks(&before, &Image::capture(Some(&document))),
            vec!["CHAIR".to_owned()]
        );
    }

    #[test]
    fn changed_blocks_ignores_member_order_and_empty_definitions() {
        let mut document = CadDocument::new();
        let line = block_line(&mut document, "CHAIR");
        let mut other = document.get_entity(line).unwrap().clone();
        other.common_mut().handle = Handle::NULL;
        document.add_entity(other).unwrap();
        let mut empty = BlockRecord::new("EMPTY");
        empty.handle = document.allocate_handle();
        document.block_records.add(empty).unwrap();
        let before = Image::capture(Some(&document));
        document
            .block_records
            .get_mut("CHAIR")
            .unwrap()
            .entity_handles
            .reverse();
        assert!(changed_blocks(&before, &Image::capture(Some(&document))).is_empty());
    }

    #[test]
    fn changed_blocks_excludes_layouts_anonymous_and_xref_definitions() {
        let mut document = CadDocument::new();
        for name in [
            "*U", "*D", "*A", "*X", "*T", "ANONYMOUS", "XREF", "OVERLAY", "xref|CHAIR", "LAYOUT",
        ] {
            block_line(&mut document, name);
        }
        document.block_records.get_mut("ANONYMOUS").unwrap().flags.anonymous = true;
        document.block_records.get_mut("XREF").unwrap().flags.is_xref = true;
        document.block_records.get_mut("OVERLAY").unwrap().flags.is_xref_overlay = true;
        let layout = document.allocate_handle();
        document.block_records.get_mut("LAYOUT").unwrap().layout = layout;
        for name in ["*Model_Space", "*Paper_Space"] {
            let owner = document.block_records.get(name).unwrap().handle;
            let mut line = Line::from_points(Vector3::ZERO, Vector3::new(5.0, 5.0, 0.0));
            line.common.owner_handle = owner;
            document.add_entity(EntityType::Line(line)).unwrap();
        }
        let before = Image::capture(Some(&document));
        let lines: Vec<_> = document
            .entities()
            .filter(|entity| matches!(entity, EntityType::Line(_)))
            .map(|entity| entity.common().handle)
            .collect();
        for handle in lines {
            let Some(EntityType::Line(line)) = document.get_entity_mut(handle) else {
                panic!("the block contains its line");
            };
            // Project each fixture endpoint onto the x axis, as above.
            line.end = Vector3::new(5.0, 0.0, 0.0);
        }
        assert!(changed_blocks(&before, &Image::capture(Some(&document))).is_empty());
    }

    #[test]
    fn blocks_only_commit_writes_the_changed_definition_with_empty_entity_lists() {
        let folder = Folder::new("blocks-only");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let line = block_line(&mut document, "CHAIR");
        let before = Image::capture(Some(&document));
        let Some(EntityType::Line(entity)) = document.get_entity_mut(line) else {
            panic!("the block contains its line");
        };
        // Project the fixture's (5,5,0) endpoint onto the x axis: (5,0,0).
        entity.end = Vector3::new(5.0, 0.0, 0.0);
        let path = save(&document, &folder, "changed-block.dxf");
        let mut app = oracle(&path);
        let mut session = Session {
            snapshot: Vec::new(),
            work_dir: folder.0.clone(),
            history: app.history_len(),
            serial: 1,
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        };
        let state = protocol(&mut app, json!({"op":"state"}));
        let reply = session.reply(&mut app, state, before).unwrap();
        for key in ["added", "modified", "removed"] {
            assert_eq!(reply["commit"][key], json!([]));
        }
        assert_eq!(reply["commit"]["blocks"], json!(["CHAIR"]));
        let committed = load(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        assert!(committed.model_space_entities().next().is_none());
        assert!(committed.block_records.contains("CHAIR"));
        let Some(EntityType::Line(entity)) = committed.get_entity(line) else {
            panic!("the changed block line is written");
        };
        assert_eq!(entity.end, Vector3::new(5.0, 0.0, 0.0));
    }

    /// The control for the test above: the same drawing, nothing changed, the image taken
    /// from the session's own document as `begin` and `input` take it.
    #[test]
    fn an_unchanged_block_gives_no_commit() {
        let folder = Folder::new("blocks-unchanged");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        block_line(&mut document, "CHAIR");
        let path = save(&document, &folder, "unchanged-block.dxf");
        let mut app = oracle(&path);
        let before = Image::capture(app.document());
        let mut session = Session {
            snapshot: Vec::new(),
            work_dir: folder.0.clone(),
            history: app.history_len(),
            serial: 1,
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        };
        let state = protocol(&mut app, json!({"op":"state"}));
        let reply = session.reply(&mut app, state, before).unwrap();
        assert_eq!(reply["commit"], Value::Null);
    }

    #[test]
    fn column_matches_the_unfiltered_app_and_writes_its_block() {
        let _calls = calls();
        let folder = Folder::new("column");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        let history = app.history_len();
        let started = protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_command(&reply, &started);
        assert_lines(&reply, &app, history);
        assert_eq!(reply["status"], "waiting_input");
        eprintln!(
            "COLUMN begin: {} bytes, timing_ms={}",
            std::fs::metadata(&path).unwrap().len(),
            reply["timing_ms"]
        );
        let step_history = app.history_len();
        let before = app.document().unwrap().clone();
        let expected = protocol(
            &mut app,
            json!({"op":"input","kind":"point","point":[5,5,0],"space":"wcs"}),
        );
        let reply = input(json!({"kind":"point","point":[5,5,0]}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, step_history);
        let commit = assert_commit(&reply, &before, &app).unwrap();
        assert_eq!(reply["commit"]["added"].as_array().unwrap().len(), 1);
        assert!(matches!(
            commit.model_space_entities().next(),
            Some(EntityType::Insert(_))
        ));
        let step_history = app.history_len();
        let before = app.document().unwrap().clone();
        let expected = protocol(&mut app, json!({"op":"input","kind":"enter"}));
        let reply = input(json!({"kind":"enter"}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, step_history);
        assert_eq!(reply["status"], "completed");
        assert_commit(&reply, &before, &app);
        let kinds: BTreeSet<_> = app
            .history_since(history)
            .into_iter()
            .map(|(kind, _)| kind)
            .collect();
        eprintln!("COLUMN history kinds: {kinds:?}");
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn column_reports_only_new_definitions_in_blocks_and_never_layouts() {
        let _calls = calls();
        let folder = Folder::new("column-blocks");
        let path = empty(&folder, 6);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let first = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(first["status"], "waiting_input", "{first}");
        let document = load(Path::new(first["commit"]["dxf"].as_str().unwrap()));
        let Some(EntityType::Insert(insert)) = document.model_space_entities().next() else {
            panic!("COLUMN added an INSERT");
        };
        let name = &insert.block_name;
        assert_eq!(first["commit"]["blocks"], json!([name]));
        let second = input(json!({"kind":"point","point":[0,0,0]}));
        assert_eq!(second["status"], "waiting_input", "{second}");
        assert!(!second["commit"].is_null());
        let second_document = load(Path::new(second["commit"]["dxf"].as_str().unwrap()));
        let Some(EntityType::Insert(second_insert)) = second_document.model_space_entities().next()
        else {
            panic!("the second COLUMN added an INSERT");
        };
        assert_eq!(&second_insert.block_name, name);
        assert_eq!(second["commit"]["blocks"], json!([]));
        for (reply, document) in [(&first, &document), (&second, &second_document)] {
            for name in reply["commit"]["blocks"].as_array().unwrap() {
                let block = document.block_records.get(name.as_str().unwrap()).unwrap();
                assert!(!block.is_model_space());
                assert!(!block.is_paper_space());
                assert!(!block.is_layout());
            }
        }
    }

    #[test]
    fn refused_point_keeps_the_waiting_command_and_a_later_point_works() {
        let _calls = calls();
        let folder = Folder::new("refused-point");
        let path = empty(&folder, 6);
        let started = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(started["status"], "waiting_input", "{started}");
        let reply = input(json!({"kind":"point"}));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["error"], "Expected three finite coordinates");
        assert_eq!(reply["command"], started["command"]);
        assert!(reply["commit"].is_null());
        let reply = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["name"], "COLUMN");
        let document = load(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        assert!(matches!(
            document.model_space_entities().next(),
            Some(EntityType::Insert(_))
        ));
    }

    #[test]
    fn unknown_input_kind_keeps_the_waiting_command_and_a_later_point_works() {
        let _calls = calls();
        let folder = Folder::new("unknown-kind");
        let path = empty(&folder, 6);
        let started = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(started["status"], "waiting_input", "{started}");
        let reply = input(json!({"kind":"unknown"}));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["command"], started["command"]);
        assert_eq!(reply["lines"], json!([]));
        assert!(reply["commit"].is_null());
        let reply = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["name"], "COLUMN");
        let document = load(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        assert!(matches!(
            document.model_space_entities().next(),
            Some(EntityType::Insert(_))
        ));
    }

    #[test]
    fn refused_begin_ends_the_session_and_the_next_begin_works() {
        let folder = Folder::new("refused-begin");
        let path = empty(&folder, 6);
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let reply = worker.handle(Request::Begin(
            path.to_str().unwrap().to_owned(),
            json!({"command":"UNKNOWN","work_dir":folder.0}).to_string(),
        ));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert!(reply["command"].is_null());
        assert!(reply["commit"].is_null());
        assert!(worker.session.is_none());
        // An unregistered command must be refused before loading a drawing.
        // Exercise both a cold refusal and a refusal during a valid active tool.
        assert!(worker.app.is_none(), "a rejected command must not open the drawing");
        assert!(!folder.0.join("snapshot.dxf").exists());
        assert!(reply["error"].as_str().unwrap().contains("does not offer the command UNKNOWN"));
        let valid = worker.handle(Request::Begin(
            path.to_str().unwrap().to_owned(),
            json!({"command":"COLUMN","work_dir":folder.0}).to_string(),
        ));
        assert_eq!(valid["command"]["name"], "COLUMN");
        assert!(worker.session.is_some());
        let denied = worker.handle(Request::Begin(
            path.to_str().unwrap().to_owned(),
            json!({"command":"STRBEAMDETAIL","work_dir":folder.0}).to_string(),
        ));
        assert_eq!(denied["status"], "failed", "{denied}");
        assert!(denied["command"].is_null() && denied["commit"].is_null());
        assert!(worker.session.is_none());
        let state = protocol(worker.app.as_mut().unwrap(), json!({"op":"state"}));
        assert!(state["command"].is_null(), "{state}");
        let reply = worker.handle(Request::Begin(
            path.to_str().unwrap().to_owned(),
            json!({"command":"COLUMN","work_dir":folder.0}).to_string(),
        ));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["name"], "COLUMN");
        assert_eq!(worker.handle(Request::End)["status"], "ended");
    }

    #[test]
    fn commit_write_failure_ends_the_session_and_the_next_begin_works() {
        let folder = Folder::new("commit-failure");
        let path = empty(&folder, 6);
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let request = json!({"command":"COLUMN","work_dir":folder.0}).to_string();
        let started = worker.handle(Request::Begin(
            path.to_str().unwrap().to_owned(),
            request.clone(),
        ));
        assert_eq!(started["status"], "waiting_input", "{started}");
        let session = worker.session.as_ref().unwrap();
        let blocked = session.work_dir.join(format!(
            "commit-{}-{}.dxf",
            session.serial,
            session.commits + 1
        ));
        std::fs::create_dir(&blocked).expect("the next commit path is a directory");
        let reply = worker.handle(Request::Input(
            json!({"kind":"point","point":[5,5,0]}).to_string(),
        ));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert!(reply["error"].as_str().is_some_and(|error| !error.is_empty()));
        assert!(reply["command"].is_null());
        assert!(reply["commit"].is_null());
        assert!(worker.session.is_none());
        let state = protocol(worker.app.as_mut().unwrap(), json!({"op":"state"}));
        assert!(state["command"].is_null(), "{state}");
        let reply = worker.handle(Request::Begin(path.to_str().unwrap().to_owned(), request));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["name"], "COLUMN");
        assert!(worker
            .app
            .as_ref()
            .unwrap()
            .document()
            .unwrap()
            .model_space_entities()
            .next()
            .is_none());
        let reply = worker.handle(Request::Input(
            json!({"kind":"point","point":[5,5,0]}).to_string(),
        ));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let committed = Path::new(reply["commit"]["dxf"].as_str().unwrap());
        assert_ne!(committed, blocked.as_path());
        assert!(committed.is_file());
        assert_eq!(worker.handle(Request::End)["status"], "ended");
    }

    #[test]
    fn end_without_a_session_cancels_the_apps_active_command() {
        let folder = Folder::new("end-without-session");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        let started = protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        assert_eq!(started["status"], "waiting_input", "{started}");
        let mut worker = Worker {
            app: Some(app),
            session: None,
            commit_files: Vec::new(),
        };
        assert_eq!(worker.handle(Request::End)["status"], "ended");
        let state = protocol(worker.app.as_mut().unwrap(), json!({"op":"state"}));
        assert!(state["command"].is_null(), "{state}");
    }

    #[test]
    fn sessions_use_unique_commit_names_and_begin_removes_previous_commits() {
        let _calls = calls();
        let folder = Folder::new("commit-names");
        let path = empty(&folder, 6);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let mut previous = Vec::new();
        for point in [[5, 5, 0], [0, 0, 0]] {
            let reply = input(json!({"kind":"point","point":point}));
            assert_eq!(reply["status"], "waiting_input", "{reply}");
            let commit = PathBuf::from(reply["commit"]["dxf"].as_str().unwrap());
            assert!(commit.is_file());
            assert!(!previous.contains(&commit));
            previous.push(commit);
        }
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
        assert!(previous.iter().all(|path| path.is_file()));
        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert!(previous.iter().all(|path| !path.exists()));
        let reply = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let commit = PathBuf::from(reply["commit"]["dxf"].as_str().unwrap());
        assert!(commit.is_file());
        assert!(!previous.contains(&commit));
    }

    #[test]
    fn opening_returns_its_outline_diagonals_and_links() {
        let _calls = calls();
        let folder = Folder::new("opening");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        let expected = protocol(&mut app, json!({"op":"start","cmd":"OPENING"}));
        assert_command(&begin(&path, &folder, "OPENING", &[]), &expected);
        // The specified COLUMN point supplies one corner; the origin supplies the other.
        for point in [[0, 0, 0], [5, 5, 0]] {
            let before = app.document().unwrap().clone();
            let expected = protocol(
                &mut app,
                json!({"op":"input","kind":"point","point":point,"space":"wcs"}),
            );
            let reply = input(json!({"kind":"point","point":point}));
            assert_command(&reply, &expected);
            if let Some(document) = assert_commit(&reply, &before, &app) {
                assert_eq!(
                    document
                        .model_space_entities()
                        .filter(|e| matches!(e, EntityType::LwPolyline(_)))
                        .count(),
                    1
                );
                assert_eq!(
                    document
                        .model_space_entities()
                        .filter(|e| matches!(e, EntityType::Line(_)))
                        .count(),
                    2
                );
                let outline = document
                    .model_space_entities()
                    .find(|e| matches!(e, EntityType::LwPolyline(_)))
                    .unwrap();
                let parent = format!("{:X}", outline.common().handle.value());
                for line in document
                    .model_space_entities()
                    .filter(|e| matches!(e, EntityType::Line(_)))
                {
                    assert_eq!(
                        reply["commit"]["links"][format!("{:X}", line.common().handle.value())],
                        json!([parent])
                    );
                }
            }
        }
        assert_eq!(app.document().unwrap().model_space_entities().count(), 3);
    }

    #[test]
    fn old_beam_record_converts_autocad_session_snapshot_load() {
        let folder = Folder::new("old-beam-record");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut mline = codec::entities::MLine::from_points(&[
            Vector3::ZERO, Vector3::new(0.0, 4.0, 0.0),
        ]);
        for vertex in &mut mline.vertices {
            for element in &mut vertex.segments {
                element.parameters = vec![0.15, 0.25, 3.5];
            }
        }
        let handle = document.add_entity(EntityType::MLine(mline)).expect("legacy beam");
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: ecad::structural::BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        }).encode().expect("beam record");
        values[1] = codec::xdata::XDataValue::Integer16(1);
        ecad::scene::view::dispatch::set_entity_xdata(
            &mut document, handle, ecad::structural::APP_NAME, Some(values),
        );
        let path = folder.0.join("legacy.dxf");
        std::fs::write(&path, codec::DxfWriter::new(&document).write_to_vec()
            .expect("legacy snapshot")).expect("write snapshot");
        let mut worker = Worker { app: None, session: None, commit_files: Vec::new() };
        let reply = worker.begin(path.to_str().expect("test path"),
            &json!({"command":"COLUMN","work_dir":folder.0}).to_string())
            .expect("session opens the snapshot");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert!(reply["commit"].is_null());
        let document = worker.app.as_ref().expect("headless app").document().expect("drawing");
        let EntityType::MLine(beam) = document.get_entity(handle).expect("beam") else {
            panic!("beam");
        };
        for vertex in &beam.vertices {
            for element in &vertex.segments {
                assert_eq!(element.parameters, vec![0.15, 0.25, 3.75]);
            }
        }
        let record = beam.common.extended_data.get_record(ecad::structural::APP_NAME)
            .expect("beam record");
        assert_eq!(record.values[1], codec::xdata::XDataValue::Integer16(2));
        let cancelled = worker.input(&json!({"kind":"cancel"}).to_string()).unwrap();
        assert!(cancelled["commit"].is_null(), "{cancelled}");
        assert_eq!(worker.session.as_ref().unwrap().commits, 0);
        let original = load_unconverted(&path);
        assert_eq!(
            original.get_entity(handle).unwrap().common().extended_data
                .get_record(ecad::structural::APP_NAME).unwrap().values[1],
            XDataValue::Integer16(1),
        );
        worker.end();
    }

    fn legacy_beam(document: &mut CadDocument) -> Handle {
        let owner = document.header.model_space_block_handle;
        legacy_beam_in(document, owner)
    }

    fn legacy_beam_in(document: &mut CadDocument, owner: Handle) -> Handle {
        let mut mline = codec::entities::MLine::from_points(&[
            Vector3::ZERO,
            Vector3::new(0.0, 4.0, 0.0),
        ]);
        mline.common.owner_handle = owner;
        for vertex in &mut mline.vertices {
            for element in &mut vertex.segments {
                element.parameters = vec![0.15, 0.25, 3.5];
            }
        }
        let handle = document.add_entity(EntityType::MLine(mline)).unwrap();
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .encode()
        .unwrap();
        values[1] = XDataValue::Integer16(1);
        ecad::scene::view::dispatch::set_entity_xdata(
            document,
            handle,
            ecad::structural::APP_NAME,
            Some(values),
        );
        handle
    }

    fn legacy_snapshot(folder: &Folder) -> (PathBuf, Vec<Handle>) {
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let handles = vec![legacy_beam(&mut document), legacy_beam(&mut document)];
        let path = folder.0.join("legacy.dxf");
        std::fs::write(&path, codec::DxfWriter::new(&document).write_to_vec().unwrap()).unwrap();
        (path, handles)
    }

    fn load_unconverted(path: &Path) -> CadDocument {
        ecad::io::load_bytes_finalized_with_mline_conversion(
            path,
            std::fs::read(path).unwrap(),
            false,
        )
        .unwrap()
        .0
    }

    fn assert_converted_beams(reply: &Value, handles: &[Handle]) -> CadDocument {
        let modified: Vec<_> = handles
            .iter()
            .map(|handle| format!("{:X}", handle.value()))
            .collect();
        assert_eq!(reply["commit"]["modified"], json!(modified), "{reply}");
        // Read without conversion: the commit itself must already hold version 2.
        let document = load_unconverted(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        for handle in handles {
            let EntityType::MLine(beam) = document.get_entity(*handle).unwrap() else {
                panic!("the committed beam is an MLINE");
            };
            assert_eq!(
                beam.common.extended_data.get_record(ecad::structural::APP_NAME)
                    .unwrap().values[1],
                XDataValue::Integer16(2),
            );
            for vertex in &beam.vertices {
                for element in &vertex.segments {
                    // The first value is unchanged; 0.25 + 3.5 = 3.75.
                    assert_eq!(element.parameters, vec![0.15, 0.25, 3.75]);
                }
            }
        }
        document
    }

    #[test]
    fn old_beams_reach_autocad_in_the_first_commit() {
        let folder = Folder::new("old-beams-first-commit");
        let (path, handles) = legacy_snapshot(&folder);
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let begun = worker.begin(
            path.to_str().unwrap(),
            &json!({"command":"COLUMN","work_dir":folder.0}).to_string(),
        ).unwrap();
        assert_eq!(begun["status"], "waiting_input", "{begun}");
        assert!(begun["commit"].is_null());
        let placed = worker
            .input(&json!({"kind":"point","point":[5.0,5.0,0.0]}).to_string())
            .unwrap();
        assert_ne!(placed["status"], "failed", "{placed}");
        assert_converted_beams(&placed, &handles);
        let ended = worker.input(&json!({"kind":"enter"}).to_string()).unwrap();
        assert!(ended["commit"].is_null(), "{ended}");
        worker.end();
    }

    #[test]
    fn a_converted_drawing_has_nothing_left_to_convert() {
        let folder = Folder::new("converted-beams");
        let (path, handles) = legacy_snapshot(&folder);
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let request = json!({"convert_v1_beams":true,"work_dir":folder.0}).to_string();
        let first = worker.begin(path.to_str().unwrap(), &request).unwrap();
        let converted = assert_converted_beams(&first, &handles);
        let path = save(&converted, &folder, "converted.dxf");
        let second = worker.begin(path.to_str().unwrap(), &request).unwrap();
        assert_eq!(second["status"], "completed", "{second}");
        assert!(second["commit"].is_null(), "{second}");
        assert!(worker.session.as_ref().unwrap().commit_files.is_empty());
        worker.end();
    }

    #[test]
    fn old_beams_from_the_selection_path_are_converted_and_reported() {
        let folder = Folder::new("selected-old-beams");
        let (path, handles) = legacy_snapshot(&folder);
        let snapshot = std::fs::read(&path).unwrap();
        let mut initial = load_unconverted(&path);
        for handle in &handles {
            initial.remove_entity(*handle);
        }
        let initial = save(&initial, &folder, "initial.dxf");
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let begun = worker.begin(
            initial.to_str().unwrap(),
            &json!({"command":"COLUMN","work_dir":folder.0}).to_string(),
        ).unwrap();
        assert!(begun["commit"].is_null());
        // Keep the old beams outside the initial app so selection must merge them.
        worker.session.as_mut().unwrap().snapshot = snapshot;
        let reply = worker
            .input(&json!({"kind":"token","text":"C"}).to_string())
            .unwrap();
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let selection: Vec<_> = handles
            .iter()
            .map(|handle| format!("{:X}", handle.value()))
            .collect();
        let reply = worker
            .input(&json!({"kind":"selection","handles":selection}).to_string())
            .unwrap();
        assert!(reply["commit"].is_null(), "snapshot merging is not an edit: {reply}");
        let reply = worker.input(&json!({"kind":"cancel"}).to_string()).unwrap();
        assert!(reply["commit"].is_null(), "{reply}");
        let placed = worker
            .input(&json!({"kind":"point","point":[5.0,5.0,0.0]}).to_string())
            .unwrap();
        assert_converted_beams(&placed, &handles);
        worker.end();
    }

    #[test]
    fn conversion_only_reports_converted_beams() {
        let folder = Folder::new("convert-only");
        let (path, handles) = legacy_snapshot(&folder);
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let reply = worker
            .begin(
                path.to_str().unwrap(),
                &json!({"convert_v1_beams":true,"work_dir":folder.0}).to_string(),
            )
            .unwrap();
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(reply["command"].is_null());
        assert_eq!(reply["commit"]["added"], json!([]));
        assert_eq!(reply["commit"]["removed"], json!([]));
        assert_converted_beams(&reply, &handles);
        worker.end();
    }

    #[test]
    fn old_beams_in_named_blocks_are_converted_and_reported() {
        let folder = Folder::new("old-beam-block");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let line = block_line(&mut document, "CHAIR");
        let owner = document.get_entity(line).unwrap().common().owner_handle;
        let handle = legacy_beam_in(&mut document, owner);
        let paper_owner = document.block_records.get("*Paper_Space").unwrap().handle;
        let paper = legacy_beam_in(&mut document, paper_owner);
        let path = save(&document, &folder, "legacy-block.dxf");
        let mut worker = Worker {
            app: None,
            session: None,
            commit_files: Vec::new(),
        };
        let reply = worker.begin(
            path.to_str().unwrap(),
            &json!({"convert_v1_beams":true,"work_dir":folder.0}).to_string(),
        ).unwrap();
        assert_eq!(reply["status"], "completed", "{reply}");
        for key in ["added", "modified", "removed"] {
            assert_eq!(reply["commit"][key], json!([]), "{reply}");
        }
        assert_eq!(reply["commit"]["blocks"], json!(["CHAIR"]));
        let committed = load_unconverted(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        let block = committed.block_records.get("CHAIR").unwrap();
        assert!(block.entity_handles.contains(&handle));
        assert!(block.entity_handles.contains(&line), "the block keeps its other entities");
        let EntityType::MLine(beam) = committed.get_entity(handle).unwrap() else {
            panic!("the block contains its beam");
        };
        assert_eq!(beam.common.owner_handle, block.handle);
        assert_eq!(
            beam.common.extended_data.get_record(ecad::structural::APP_NAME)
                .unwrap().values[1],
            XDataValue::Integer16(2),
        );
        for vertex in &beam.vertices {
            for element in &vertex.segments {
                // The first value is unchanged; 0.25 + 3.5 = 3.75.
                assert_eq!(element.parameters, vec![0.15, 0.25, 3.75]);
            }
        }
        let opened = worker.app.as_ref().unwrap().document().unwrap();
        assert_eq!(
            opened.get_entity(paper).unwrap().common().extended_data
                .get_record(ecad::structural::APP_NAME).unwrap().values[1],
            XDataValue::Integer16(1),
        );
        assert!(committed.get_entity(paper).is_none());
        worker.end();
    }

    #[test]
    fn colgroup_removes_selected_columns_and_defines_the_group() {
        let _calls = calls();
        let folder = Folder::new("colgroup");
        let path = empty(&folder, 6);
        let mut builder = oracle(&path);
        let columns = [
            draw_column(&mut builder, [0.0, 0.0, 0.0]),
            draw_column(&mut builder, [5.0, 5.0, 0.0]),
        ];
        let path = save(builder.document().unwrap(), &folder, "columns.dxf");
        let mut app = oracle(&path);
        let selection: Vec<_> = columns.iter().map(|handle| format!("{handle:X}")).collect();
        let selected = protocol(&mut app, json!({"op":"select","handles":selection}));
        assert_ne!(selected["status"], "failed", "{selected}");
        let before = app.document().unwrap().clone();
        let expected = protocol(&mut app, json!({"op":"start","cmd":"COLGROUP"}));
        let reply = begin(&path, &folder, "COLGROUP", &selection);
        assert_command(&reply, &expected);
        let document = assert_commit(&reply, &before, &app).unwrap();
        assert_eq!(reply["commit"]["removed"].as_array().unwrap().len(), 2);
        for entity in document.model_space_entities() {
            let EntityType::Insert(insert) = entity else {
                panic!("a group INSERT is returned");
            };
            assert!(document.block_records.contains(&insert.block_name));
        }
    }

    #[test]
    fn column_convert_merges_a_selected_rectangle_from_the_snapshot() {
        let _calls = calls();
        let folder = Folder::new("convert");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut rectangle = LwPolyline::new();
        // The brief's rectangle: width 0.3, height 0.5, from the origin.
        rectangle.vertices = [[0.0, 0.0], [0.3, 0.0], [0.3, 0.5], [0.0, 0.5]]
            .into_iter()
            .map(|point| LwVertex::from_coords(point[0], point[1]))
            .collect();
        rectangle.is_closed = true;
        let rectangle = document
            .add_entity(EntityType::LwPolyline(rectangle))
            .unwrap();
        let path = save(&document, &folder, "rectangle.dxf");
        let mut app = oracle(&path);
        let expected = protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        assert_command(&begin(&path, &folder, "COLUMN", &[]), &expected);
        let expected = protocol(&mut app, json!({"op":"input","kind":"token","text":"C"}));
        assert_command(&input(json!({"kind":"token","text":"C"})), &expected);
        let selection = vec![format!("{:X}", rectangle.value())];
        protocol(&mut app, json!({"op":"select","handles":selection}));
        let expected = protocol(&mut app, json!({"op":"input","kind":"selection"}));
        let reply = input(json!({"kind":"selection","handles":selection}));
        assert_command(&reply, &expected);
        assert!(reply["commit"].is_null(), "snapshot merging is not an edit");
        let before = app.document().unwrap().clone();
        let expected = protocol(&mut app, json!({"op":"input","kind":"enter"}));
        let reply = input(json!({"kind":"enter"}));
        assert_command(&reply, &expected);
        assert_commit(&reply, &before, &app).unwrap();
        assert_eq!(
            reply["commit"]["removed"],
            json!([format!("{:X}", rectangle.value())])
        );
    }

    #[test]
    fn beam_convert_merges_a_selected_line_from_the_snapshot() {
        let _calls = calls();
        let folder = Folder::new("beam-convert");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        // The same origin-to-(5,5,0) line as the snapshot filter tests.
        let line = document
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 5.0, 0.0),
            )))
            .unwrap();
        let path = save(&document, &folder, "line.dxf");
        let commit = convert_from_snapshot(&path, &folder, "BEAM", line);
        assert!(commit.model_space_entities().any(|entity| {
            matches!(entity, EntityType::MLine(_))
                && matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
                )
        }));
    }

    #[test]
    fn slab_convert_merges_a_selected_closed_polyline_from_the_snapshot() {
        let _calls = calls();
        let folder = Folder::new("slab-convert");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut outline = LwPolyline::new();
        // The same 6 x 4 m slab boundary as hatch_seed_tests.rs.
        outline.vertices = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0]]
            .into_iter()
            .map(|point| LwVertex::from_coords(point[0], point[1]))
            .collect();
        outline.is_closed = true;
        let outline = document.add_entity(EntityType::LwPolyline(outline)).unwrap();
        let path = save(&document, &folder, "outline.dxf");
        let commit = convert_from_snapshot(&path, &folder, "SLAB", outline);
        let entity = commit.get_entity(outline).unwrap();
        assert!(matches!(entity, EntityType::LwPolyline(_)));
        assert!(matches!(
            StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
        ));
    }

    fn convert_from_snapshot(
        path: &Path,
        folder: &Folder,
        command: &str,
        handle: Handle,
    ) -> CadDocument {
        let mut app = oracle(path);
        let history = app.history_len();
        let expected = protocol(&mut app, json!({"op":"start","cmd":command}));
        let reply = begin(path, folder, command, &[]);
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, history);
        let history = app.history_len();
        let expected = protocol(&mut app, json!({"op":"input","kind":"token","text":"C"}));
        let reply = input(json!({"kind":"token","text":"C"}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, history);
        let selection = vec![format!("{:X}", handle.value())];
        protocol(&mut app, json!({"op":"select","handles":selection}));
        let history = app.history_len();
        let expected = protocol(&mut app, json!({"op":"input","kind":"selection"}));
        let reply = input(json!({"kind":"selection","handles":selection}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, history);
        assert!(reply["commit"].is_null(), "snapshot merging is not an edit");
        let history = app.history_len();
        let before = app.document().unwrap().clone();
        let expected = protocol(&mut app, json!({"op":"input","kind":"enter"}));
        let reply = input(json!({"kind":"enter"}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, history);
        let commit = assert_commit(&reply, &before, &app).unwrap();
        assert_ne!(
            app.document().unwrap().get_entity(handle),
            before.get_entity(handle),
            "Convert removes or modifies the selected source"
        );
        commit
    }

    #[test]
    fn unitless_column_reports_the_units_commit_then_the_column_prompt() {
        let _calls = calls();
        let folder = Folder::new("units");
        let path = empty(&folder, 0);
        let mut app = oracle(&path);
        let expected = protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        let reply = begin(&path, &folder, "COLUMN", &[]);
        assert_command(&reply, &expected);
        assert_eq!(reply["command"]["name"], "UNITS");
        let before = app.document().unwrap().clone();
        let expected = protocol(&mut app, json!({"op":"input","kind":"enter"}));
        let reply = input(json!({"kind":"enter"}));
        assert_command(&reply, &expected);
        assert_commit(&reply, &before, &app);
        assert_eq!(
            reply["commit"]["insunits"],
            app.document().unwrap().header.insertion_units
        );
        assert_eq!(reply["command"]["name"], "COLUMN");
    }

    #[test]
    fn column_preview_has_wires_without_lines_or_a_commit() {
        let _calls = calls();
        let folder = Folder::new("preview");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        protocol(&mut app, json!({"op":"start","cmd":"COLUMN"}));
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let history = app.history_len();
        let before = app.document().unwrap().clone();
        let expected = app.preview([5.0, 5.0, 0.0]);
        assert_eq!(app.history_len(), history);
        assert_eq!(
            entity_handles(app.document().unwrap()),
            entity_handles(&before)
        );
        let reply = take(crate::sb_acad_session_preview(5.0, 5.0, 0.0));
        assert_eq!(reply["polylines"], json!(expected));
        assert!(reply["polylines"]
            .as_array()
            .unwrap()
            .iter()
            .any(|line| line.as_array().unwrap().len() >= 4));
        assert!(reply.get("lines").is_none());
        assert!(reply.get("commit").is_none());
        let expected = protocol(&mut app, json!({"op":"cancel"}));
        let reply = input(json!({"kind":"cancel"}));
        assert_command(&reply, &expected);
        assert_lines(&reply, &app, history);
        assert_commit(&reply, &before, &app);
        assert_ne!(reply["status"], "waiting_input");
        assert_eq!(
            take(crate::sb_acad_session_preview(5.0, 5.0, 0.0)),
            json!({"polylines":[]})
        );
    }

    #[test]
    fn property_column_width_then_depth_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-column");
        let (path, column, _) = changed_frame(&folder);
        let mut app = oracle(&path);
        // A 30 x 50 column, so the width and depth rows differ.
        structure_edit(&mut app, &[column], size(StructureField::Depth, "50"));
        let path = save(app.document().unwrap(), &folder, "column.dxf");
        let mut expected = oracle(&path);
        let mut actual = load(&path);
        for (field, name, value) in [
            (StructureField::Width, "Width", "40"),
            (StructureField::Depth, "Depth", "80"),
        ] {
            let lines = structure_edit(&mut expected, &[column], size(field, value));
            let reply = property_call(&path, &folder, &[column], name, value);
            assert_eq!(reply["status"], "completed", "{reply}");
            assert!(!reply["commit"].is_null(), "{reply}");
            assert_eq!(reply["lines"], json!(lines));
            changed_apply(&reply, &mut actual);
            changed_assert_content(&actual, expected.document().unwrap());
            save(&actual, &folder, "column.dxf");
        }
    }

    #[test]
    fn property_beam_hidden_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-beam");
        let (path, _, beam) = changed_frame(&folder);
        let mut expected = oracle(&path);
        let lines = structure_edit(
            &mut expected,
            &[beam],
            StructureControl::Kind(BeamKind::Hidden),
        );
        let reply = property_call(&path, &folder, &[beam], "Kind", "Hidden");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
    }

    #[test]
    fn property_slab_thickness_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-slab");
        let (path, slab) = property_slab(&folder);
        property_slab_thickness(&path, &folder, slab);
    }

    #[test]
    fn property_slab_topping_matches_the_structure_tab_and_a_thick_one_is_refused() {
        let _calls = calls();
        let folder = Folder::new("property-slab-topping");
        // The tool's slab: hollow X, 25 cm thick, with the 7 cm topping.
        let (path, slab) = property_slab(&folder);
        let mut expected = oracle(&path);
        let lines = structure_edit(&mut expected, &[slab], size(StructureField::Topping, "10"));
        let reply = property_call(&path, &folder, &[slab], "Topping", "10");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert!(
            matches!(
                record_of(&actual, slab),
                StructRecord::Object(StructKind::Slab { thickness_cm, topping_cm, .. })
                    if thickness_cm == 25.0 && topping_cm == 10.0
            ),
            "{:?}",
            record_of(&actual, slab)
        );
        // A topping that is not less than the thickness, and a thickness that is not over the topping
        // (7 cm), are ExtremeCAD's own refusals with their reasons: no commit and the file untouched.
        let bytes = std::fs::read(&path).unwrap();
        for (field, value, reason) in [
            ("Topping", "25", "must be less than the slab thickness 25 cm"),
            ("Topping", "0", "more than 0"),
            ("Thickness", "7", "must be less than the slab thickness 7 cm"),
        ] {
            let control = size(
                if field == "Topping" { StructureField::Topping } else { StructureField::Thickness },
                value,
            );
            let mut expected = oracle(&path);
            let lines = structure_edit(&mut expected, &[slab], control);
            let error = lines
                .iter()
                .find(|line| line["kind"] == "Error")
                .and_then(|line| line["text"].as_str())
                .unwrap_or_else(|| panic!("ExtremeCAD refuses {field} {value}: {lines:?}"))
                .to_owned();
            assert!(error.contains(reason), "{field} {value}: {error}");
            let reply = property_call(&path, &folder, &[slab], field, value);
            assert_eq!(
                reply,
                json!({"status":"refused","lines":lines,"command":null,"panel":null,
                    "commit":null,"error":error})
            );
            assert_eq!(std::fs::read(&path).unwrap(), bytes);
        }
    }

    #[test]
    fn property_slab_through_its_piece_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-slab-piece");
        let (path, slab) = property_slab(&folder);
        let piece = changed_object_and_pieces(&load(&path), slab)
            .into_iter()
            .find(|handle| *handle != slab)
            .expect("the slab has a model-space piece");
        property_slab_thickness(&path, &folder, piece);
    }

    #[test]
    fn property_slab_through_its_rib_mark_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-slab-rib-mark");
        let (path, slab) = property_slab(&folder);
        // A hollow X slab's rib type draws a label and a Z line: either one selects the slab.
        let document = load(&path);
        let marks: Vec<Handle> = changed_object_and_pieces(&document, slab)
            .into_iter()
            .filter(|handle| {
                matches!(
                    StructRecord::read(&document, *handle),
                    Ok(Some(StructRecord::Piece {
                        part: ecad::structural::PieceKind::RibMark,
                        ..
                    }))
                )
            })
            .collect();
        assert_eq!(marks.len(), 2, "the label and the Z line");
        for mark in marks {
            property_slab_thickness(&path, &folder, mark);
        }
    }

    #[test]
    fn slab_convert_gives_a_hollow_slab_its_rib_type_label_and_z_line() {
        let _calls = calls();
        let folder = Folder::new("slab-convert-rib");
        // property_slab saves the document the SLAB Convert commit gives.
        let (path, slab) = property_slab(&folder);
        let document = load(&path);
        // The tool's slab is a hollow X slab: it carries the rib type R -1 (10 cm wide, no
        // reinforcement) and the 2 RibMark pieces of its X direction.
        assert!(matches!(
            StructRecord::read(&document, slab),
            Ok(Some(StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                rib: Some(ref rib),
                ..
            }))) if rib.name == "R -1" && rib.width_cm == 10.0 && rib.reinforcement.is_empty()
        ));
        let marks: Vec<&EntityType> = document
            .model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Piece {
                        part: ecad::structural::PieceKind::RibMark,
                        parent,
                    })) if parent == slab
                )
            })
            .collect();
        assert_eq!(marks.len(), 2, "the label and one Z line");
        let texts: Vec<_> = marks
            .iter()
            .filter_map(|entity| match entity {
                EntityType::Text(text) => Some(text),
                _ => None,
            })
            .collect();
        let lines: Vec<_> = marks
            .iter()
            .filter_map(|entity| match entity {
                EntityType::LwPolyline(line) => Some(line),
                _ => None,
            })
            .collect();
        assert_eq!((texts.len(), lines.len()), (1, 1));
        assert_eq!(texts[0].value, "R -1");
        assert_eq!(lines[0].vertices.len(), 4, "a tick, the shaft and a tick");
        assert!(!lines[0].is_closed, "a Z line is open");
    }

    #[test]
    fn property_slab_level_matches_the_structure_tab_and_fills_its_row() {
        let _calls = calls();
        let folder = Folder::new("property-slab-level");
        let (path, slab) = property_slab(&folder);
        let mut expected = oracle(&path);
        // A slab with no level shows an empty row.
        let plain = panel_oracle(&mut expected, &[slab]);
        assert_eq!(panel_value(&plain, "Level"), json!(""), "{plain}");
        let lines = structure_edit(&mut expected, &[slab], size(StructureField::Level, "-0.30"));
        let reply = property_call(&path, &folder, &[slab], "Level", "-0.30");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert!(matches!(
            record_of(&actual, slab),
            StructRecord::Object(StructKind::Slab { level: Some(level), .. }) if level.cm == -30.0
        ));
        let leveled = panel_oracle(&mut expected, &[slab]);
        assert_eq!(panel_value(&leveled, "Level"), json!("-0.30"), "{leveled}");
    }

    #[test]
    fn property_slab_level_out_of_range_is_refused() {
        property_refusal("Level", "11", Some(size(StructureField::Level, "11")));
    }

    #[test]
    fn strlevel_asks_the_level_then_the_mark_position_and_commits_one_change() {
        let _calls = calls();
        let folder = Folder::new("strlevel");
        let (path, slab) = property_slab(&folder);
        let handle = format!("{:X}", slab.value());
        let reply = begin(&path, &folder, "STRLEVEL", &[handle.clone()]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Level relative to floor (m, 0 for none) <-0.30>:"
        );
        assert_eq!(reply["commit"], Value::Null);
        let reply = input(json!({"kind":"token","text":"-0.45"}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["prompt"], "Mark position <Centre>:");
        assert_eq!(reply["commit"], Value::Null);
        // A point more than a metre from the slab is refused and the prompt stays.
        let reply = input(json!({"kind":"point","point":[3.0,6.0,0.0]}));
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["command"]["prompt"], "Mark position <Centre>:");
        assert_eq!(reply["commit"], Value::Null);
        assert!(
            reply["error"].as_str().unwrap().contains("The mark must be within 1.00 m of the slab"),
            "{reply}"
        );
        let reply = input(json!({"kind":"point","point":[1.5,1.0,0.0]}));
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        match record_of(&actual, slab) {
            StructRecord::Object(StructKind::Slab { level: Some(level), .. }) => {
                assert_eq!(level.cm, -45.0);
                assert!(matches!(level.spot, ecad::structural::MarkSpot::At { .. }), "{level:?}");
            }
            other => panic!("the slab has no level: {other:?}"),
        }
        // The drawing is the one the Structure tab makes (the oracle takes the level as typed, at the centre,
        // and the pieces it draws are the same kinds).
        let level_pieces = changed_object_and_pieces(&actual, slab)
            .into_iter()
            .filter(|handle| {
                matches!(
                    StructRecord::read(&actual, *handle),
                    Ok(Some(StructRecord::Piece {
                        part: ecad::structural::PieceKind::SlabLevelMark,
                        ..
                    }))
                )
            })
            .count();
        assert_eq!(level_pieces, 5, "circle, cross, quadrants and text");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn strlevel_with_no_slab_selected_asks_for_slabs_and_ends_with_a_message() {
        let _calls = calls();
        let folder = Folder::new("strlevel-none");
        let (path, _) = property_slab(&folder);
        let reply = begin(&path, &folder, "STRLEVEL", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["prompt"], "Select slabs:");
        let reply = input(json!({"kind":"enter"}));
        assert_eq!(reply["commit"], Value::Null, "{reply}");
        assert!(reply["lines"].to_string().contains("STRLEVEL: no slab selected."), "{reply}");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn match_gives_a_slab_the_level_but_not_the_mark_place() {
        let _calls = calls();
        let folder = Folder::new("match-slab-level");
        let (path, slabs) = match_slabs(&folder);
        // The source has a level with a mark the engineer placed.
        let mut document = load(&path);
        let picked = ecad::structural::SlabLevel {
            cm: -45.0,
            spot: ecad::structural::MarkSpot::At {
                u: 0.1,
                v: 0.2,
                edge: ecad::structural::FrameEdge {
                    corners: 4,
                    index: 0,
                    reversed: false,
                    clockwise: false,
                },
            },
        };
        let StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            ..
        }) = record_of(&document, slabs[0])
        else {
            panic!("a slab");
        };
        StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            level: Some(picked),
        })
        .write(&mut document, slabs[0])
        .unwrap();
        let path = save(&document, &folder, "level-source.dxf");
        let before = load(&path);
        let expected = match_oracle(&path, &slabs[1..], vec![size(StructureField::Level, "-0.45")]);
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        match record_of(&actual, slabs[1]) {
            StructRecord::Object(StructKind::Slab { level: Some(level), .. }) => {
                assert_eq!(level.cm, -45.0);
                assert_eq!(level.spot, ecad::structural::MarkSpot::Centre, "the mark's place is not matched");
            }
            other => panic!("the matched slab has no level: {other:?}"),
        }
        assert!(matches!(
            record_of(&actual, slabs[0]),
            StructRecord::Object(StructKind::Slab { level: Some(level), .. }) if level == picked
        ));
        changed_assert_content(&actual, expected.document().unwrap());
    }

    /// The slab `handle` written again as a slab of `slab_type`, `thickness_cm` and `topping_cm`, with
    /// the band, rib type and level it had. Its pieces stay as they were: the next edit draws them again.
    fn set_slab(
        document: &mut CadDocument,
        handle: Handle,
        slab_type: SlabType,
        thickness_cm: f64,
        topping_cm: f64,
    ) {
        let StructRecord::Object(StructKind::Slab { band_cm, rib, level, .. }) =
            record_of(document, handle)
        else {
            panic!("a slab");
        };
        StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            level,
        })
        .write(document, handle)
        .unwrap();
    }

    fn slab_sizes(document: &CadDocument, handle: Handle) -> (SlabType, f64, f64) {
        match record_of(document, handle) {
            StructRecord::Object(StructKind::Slab { slab_type, thickness_cm, topping_cm, .. }) => {
                (slab_type, thickness_cm, topping_cm)
            }
            other => panic!("not a slab: {other:?}"),
        }
    }

    #[test]
    fn match_gives_a_hollow_slab_the_topping_of_the_source() {
        let _calls = calls();
        let folder = Folder::new("match-slab-topping");
        let (path, slabs) = match_slabs(&folder);
        let mut document = load(&path);
        set_slab(&mut document, slabs[0], SlabType::HollowX, 25.0, 10.0);
        let path = save(&document, &folder, "topping-source.dxf");
        let before = load(&path);
        assert_eq!(slab_sizes(&before, slabs[1]), (SlabType::HollowX, 25.0, 7.0));
        let expected = match_oracle(&path, &slabs[1..], vec![size(StructureField::Topping, "10")]);
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert_eq!(slab_sizes(&actual, slabs[1]), (SlabType::HollowX, 25.0, 10.0));
        assert_eq!(slab_sizes(&actual, slabs[0]), (SlabType::HollowX, 25.0, 10.0), "the source is untouched");
        changed_assert_content(&actual, expected.document().unwrap());
    }

    #[test]
    fn match_puts_the_topping_row_where_no_slab_meets_a_topping_not_under_its_thickness() {
        let _calls = calls();
        let folder = Folder::new("match-slab-topping-order");
        let (path, slabs) = match_slabs(&folder);
        // The destination is thick with a thick topping: the source's thickness (25 cm) alone would
        // meet its own 30 cm topping, so a first topping row of 0.1 cm lets the thickness row through.
        let mut document = load(&path);
        set_slab(&mut document, slabs[1], SlabType::HollowX, 40.0, 30.0);
        let path = save(&document, &folder, "topping-order.dxf");
        let before = load(&path);
        let expected = match_oracle(
            &path,
            &slabs[1..],
            vec![
                size(StructureField::Topping, "0.1"),
                size(StructureField::Thickness, "25"),
                size(StructureField::Topping, "7"),
            ],
        );
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert_eq!(slab_sizes(&actual, slabs[1]), (SlabType::HollowX, 25.0, 7.0));
        changed_assert_content(&actual, expected.document().unwrap());
        // A solid destination of 6 cm gets the thickness before it becomes hollow: as a hollow slab of
        // 6 cm it would meet its 7 cm topping.
        let mut document = load(&path);
        set_slab(&mut document, slabs[1], SlabType::Solid, 6.0, 7.0);
        let path = save(&document, &folder, "topping-solid.dxf");
        let before = load(&path);
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert_eq!(slab_sizes(&actual, slabs[1]), (SlabType::HollowX, 25.0, 7.0));
        // A solid destination of 20 cm that still keeps a 30 cm topping cannot become a hollow slab by
        // any order of the rows (a Topping row takes only a hollow slab, and the Type row would make it
        // one with that topping): ExtremeCAD's refusal by the Type row, with its reason, the file untouched.
        let mut document = load(&path);
        set_slab(&mut document, slabs[1], SlabType::Solid, 20.0, 30.0);
        let path = save(&document, &folder, "topping-refused.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_match_refused(&reply, &path, &bytes, "Topping 30 cm must be less than the slab thickness 20 cm");
    }

    #[test]
    fn property_slab_rib_type_matches_the_structure_tab_and_fills_its_rows() {
        let _calls = calls();
        let folder = Folder::new("property-slab-rib");
        let (path, slab) = property_slab(&folder);
        let mut expected = oracle(&path);
        // A converted hollow slab is named R -1 already: 10 cm wide, no reinforcement.
        let plain = panel_oracle(&mut expected, &[slab]);
        assert_eq!(panel_value(&plain, "RibName"), json!("R -1"), "{plain}");
        assert_eq!(panel_value(&plain, "RibWidth"), json!("10"), "{plain}");
        assert_eq!(panel_value(&plain, "RibReinforcement"), json!(""), "{plain}");
        let lines = structure_edit(&mut expected, &[slab], size(StructureField::RibName, "R1"));
        let reply = property_call(&path, &folder, &[slab], "RibName", "R1");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        // Renaming keeps the rib type's width and reinforcement.
        let ribbed = panel_oracle(&mut expected, &[slab]);
        assert_eq!(panel_value(&ribbed, "RibName"), json!("R1"), "{ribbed}");
        assert_eq!(panel_value(&ribbed, "RibWidth"), json!("10"), "{ribbed}");
        assert_eq!(panel_value(&ribbed, "RibReinforcement"), json!(""), "{ribbed}");
    }

    #[test]
    fn property_invalid_width_is_refused() {
        property_refusal("Width", "abc", Some(size(StructureField::Width, "abc")));
    }

    #[test]
    fn property_zero_width_is_refused() {
        property_refusal("Width", "0", Some(size(StructureField::Width, "0")));
    }

    #[test]
    fn property_unknown_label_is_refused() {
        // ExtremeCAD's refusal of a choice no row lists (`on_structural_choice`).
        property_refusal("State", "Blue", None);
    }

    #[test]
    fn property_slab_field_on_column_is_refused() {
        property_refusal(
            "Type",
            "Solid",
            Some(StructureControl::Type(SlabType::Solid)),
        );
    }

    #[test]
    fn property_upper_on_a_column_is_refused() {
        // The ribbon's Upper keyword is offered for any selection; the core refuses it where
        // the selection's panel has no Upper row.
        property_refusal("Upper", "40", Some(size(StructureField::Upper, "40")));
    }

    #[test]
    fn property_upper_on_a_dropped_beam_is_refused() {
        let _calls = calls();
        let folder = Folder::new("property-upper-dropped");
        let (path, _, beam) = changed_frame(&folder);
        let bytes = std::fs::read(&path).unwrap();
        let mut expected = oracle(&path);
        let lines = structure_edit(&mut expected, &[beam], size(StructureField::Upper, "40"));
        let error = lines
            .iter()
            .find(|line| line["kind"] == "Error")
            .and_then(|line| line["text"].as_str())
            .expect("ExtremeCAD refuses the edit")
            .to_owned();
        let reply = property_call(&path, &folder, &[beam], "Upper", "40");
        assert_eq!(
            reply,
            json!({"status":"refused","lines":lines,"command":null,"panel":null,
                "commit":null,"error":error})
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn property_upper_on_an_inverted_beam_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("property-upper-inverted");
        let (path, _, beam) = changed_frame(&folder);
        let mut app = oracle(&path);
        structure_edit(
            &mut app,
            &[beam],
            StructureControl::Kind(BeamKind::Inverted),
        );
        let path = save(app.document().unwrap(), &folder, "inverted.dxf");
        let mut expected = oracle(&path);
        let lines = structure_edit(&mut expected, &[beam], size(StructureField::Upper, "40"));
        assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        let reply = property_call(&path, &folder, &[beam], "Upper", "40");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
    }

    #[test]
    fn property_absent_handle_is_refused() {
        let _calls = calls();
        let folder = Folder::new("property-absent");
        let (path, column, _) = changed_frame(&folder);
        let bytes = std::fs::read(&path).unwrap();
        let absent = Handle::new(0xFFFFF);
        let mut app = oracle(&path);
        assert!(app.document().unwrap().get_entity(absent).is_none());
        let selected = protocol(
            &mut app,
            json!({"op":"select","handles":[format!("{:X}", column.value()), "FFFFF"]}),
        );
        assert_ne!(selected["ok"], true, "{selected}");
        let error = selected["error"].as_str().unwrap();
        let reply = property_call(&path, &folder, &[column, absent], "Width", "40");
        assert_eq!(
            reply,
            json!({"status":"refused","lines":[{"kind":"Error","text":error}],
                "command":null,"panel":null,"commit":null,"error":error})
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    #[test]
    fn property_unknown_field_fails() {
        let _calls = calls();
        let folder = Folder::new("property-unknown-field");
        let (path, column, _) = changed_frame(&folder);
        for field in ["Justify", "struct_width", ""] {
            let reply = property_call(&path, &folder, &[column], field, "40");
            assert_eq!(reply["status"], "failed", "{reply}");
            assert_eq!(reply["commit"], Value::Null);
        }
    }

    #[test]
    fn property_leaves_a_locked_piece_and_says_so() {
        let _calls = calls();
        let folder = Folder::new("property-locked-piece");
        let (path, column, _, piece) = changed_frame_with_column_piece(&folder);
        let mut document = load(&path);
        let mut layer = codec::tables::Layer::new("HELD");
        layer.lock();
        document.layers.add(layer).unwrap();
        let mut held = document.get_entity(piece).unwrap().clone();
        held.common_mut().layer = "HELD".to_owned();
        document.replace_entity_arc(piece, Arc::new(held)).unwrap();
        let path = save(&document, &folder, "held.dxf");
        let mut expected = oracle(&path);
        let lines = structure_edit(&mut expected, &[column], size(StructureField::Width, "40"));
        assert!(
            lines.iter().any(|line| line["kind"] == "Error"),
            "ExtremeCAD says it left the piece: {lines:?}"
        );
        let reply = property_call(&path, &folder, &[column], "Width", "40");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
    }

    #[test]
    fn property_follow_refusal_is_refused_with_no_change() {
        let _calls = calls();
        let folder = Folder::new("property-follow-refusal");
        let (path, column, beam) = changed_frame(&folder);
        let mut document = load(&path);
        let layer = document.get_entity(beam).unwrap().common().layer.clone();
        document.layers.get_mut(&layer).unwrap().lock();
        let path = save(&document, &folder, "locked-beam.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let mut expected = oracle(&path);
        let lines = structure_edit(&mut expected, &[column], size(StructureField::Width, "60"));
        changed_assert_content(expected.document().unwrap(), &load(&path));
        let error = lines
            .iter()
            .find(|line| line["kind"] == "Error")
            .and_then(|line| line["text"].as_str())
            .expect("ExtremeCAD refuses the edit")
            .to_owned();
        assert!(error.contains("locked layer"), "{error}");
        let reply = property_call(&path, &folder, &[column], "Width", "60");
        assert_eq!(
            reply,
            json!({"status":"refused","lines":lines,"command":null,"panel":null,
                "commit":null,"error":error})
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    /// A row of four columns (30 x 60, Continuous) and two dropped beams (30 x 70) apart from them: the
    /// drawing the match tests edit.
    fn match_frame(folder: &Folder) -> (PathBuf, [Handle; 4], [Handle; 2]) {
        let mut app = oracle(&empty(folder, 6));
        let mut columns = [Handle::NULL; 4];
        for (index, column) in columns.iter_mut().enumerate() {
            *column = changed_draw(&mut app, "COLUMN", &[[index as f64 * 2.0, 10.0, 0.0]]);
        }
        let mut beams = [Handle::NULL; 2];
        for (index, beam) in beams.iter_mut().enumerate() {
            let y = 20.0 + index as f64 * 10.0;
            *beam = changed_draw(&mut app, "BEAM", &[[0.0, y, 0.0], [6.0, y, 0.0]]);
        }
        let path = save(app.document().unwrap(), folder, "match.dxf");
        (path, columns, beams)
    }

    /// Two slabs (6 x 4 m and 3 x 3 m, hollow X with the rib type R -1) converted from closed polylines.
    fn match_slabs(folder: &Folder) -> (PathBuf, [Handle; 2]) {
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut outlines = Vec::new();
        for (x, width, height) in [(0.0, 6.0, 4.0), (10.0, 3.0, 3.0)] {
            let mut outline = LwPolyline::new();
            outline.vertices = [[x, 0.0], [x + width, 0.0], [x + width, height], [x, height]]
                .into_iter()
                .map(|point| LwVertex::from_coords(point[0], point[1]))
                .collect();
            outline.is_closed = true;
            outlines.push(document.add_entity(EntityType::LwPolyline(outline)).unwrap());
        }
        let path = save(&document, folder, "outlines.dxf");
        let mut app = oracle(&path);
        for outline in &outlines {
            protocol(&mut app, json!({"op":"start","cmd":"SLAB"}));
            protocol(&mut app, json!({"op":"input","kind":"token","text":"C"}));
            protocol(
                &mut app,
                json!({"op":"select","handles":[format!("{:X}", outline.value())]}),
            );
            protocol(&mut app, json!({"op":"input","kind":"selection"}));
            let reply = protocol(&mut app, json!({"op":"input","kind":"enter"}));
            assert_ne!(reply["status"], "failed", "{reply}");
        }
        let mut slabs: Vec<Handle> = app
            .document()
            .unwrap()
            .model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
                )
            })
            .map(|entity| entity.common().handle)
            .collect();
        slabs.sort_by_key(|handle| handle.value());
        assert_eq!(slabs.len(), 2, "both outlines became slabs");
        let path = save(app.document().unwrap(), folder, "slabs.dxf");
        (path, [slabs[0], slabs[1]])
    }

    /// The match request of the plugin: the destinations and the source.
    fn match_call(path: &Path, folder: &Folder, from: Handle, handles: &[Handle]) -> Value {
        match_request(
            path,
            json!({"work_dir":folder.0,
                "handles":handles.iter().map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>(),
                "from":format!("{:X}", from.value())}),
        )
    }

    fn match_request(path: &Path, request: Value) -> Value {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let request = CString::new(request.to_string()).unwrap();
        take(unsafe { crate::sb_acad_session_property(path.as_ptr(), request.as_ptr()) })
    }

    /// ExtremeCAD's own way to the same result: each row, one after the other, on the destinations.
    fn match_oracle(path: &Path, targets: &[Handle], controls: Vec<StructureControl>) -> Headless {
        let mut app = oracle(path);
        for control in controls {
            let lines = structure_edit(&mut app, targets, control);
            assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        }
        app
    }

    fn record_of(document: &CadDocument, handle: Handle) -> StructRecord {
        StructRecord::read(document, handle)
            .expect("the record reads")
            .expect("the object has a record")
    }

    /// A match that is refused: ExtremeCAD's refusal shape, no commit and the drawing file untouched.
    fn assert_match_refused(reply: &Value, path: &Path, bytes: &[u8], within: &str) {
        assert_eq!(reply["status"], "refused", "{reply}");
        assert_eq!(reply["commit"], Value::Null, "{reply}");
        let error = reply["error"].as_str().expect("the refusal has its message");
        assert!(error.contains(within), "{error}");
        assert_eq!(reply["lines"], json!([{"kind":"Error","text":error}]));
        assert_eq!(std::fs::read(path).unwrap(), bytes);
    }

    #[test]
    fn match_gives_three_columns_the_size_of_the_source_in_one_commit() {
        let _calls = calls();
        let folder = Folder::new("match-columns");
        let (path, columns, _) = match_frame(&folder);
        let destinations = &columns[1..];
        let small = match_oracle(
            &path,
            destinations,
            vec![size(StructureField::Width, "25"), size(StructureField::Depth, "25")],
        );
        let path = save(small.document().unwrap(), &folder, "small.dxf");
        let before = load(&path);
        for column in destinations {
            assert_eq!(
                record_of(&before, *column),
                StructRecord::Object(StructKind::Column {
                    width_cm: 25.0,
                    depth_cm: 25.0,
                    state: ColumnState::Continuous,
                    rebar: None,
                })
            );
        }
        let expected = match_oracle(
            &path,
            destinations,
            vec![
                StructureControl::State(ColumnState::Continuous),
                size(StructureField::Width, "30"),
                size(StructureField::Depth, "60"),
            ],
        );
        let reply = match_call(&path, &folder, columns[0], destinations);
        assert_eq!(reply["status"], "completed", "{reply}");
        // One reply, one commit: AutoCAD applies it in one transaction, which is one UNDO step.
        let modified = handles(&reply["commit"], "modified").unwrap();
        for column in destinations {
            assert!(modified.contains(&column.value()), "{reply}");
        }
        assert!(!modified.contains(&columns[0].value()), "the source is not edited");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        for column in destinations {
            assert_eq!(record_of(&actual, *column), record_of(&actual, columns[0]));
        }
    }

    #[test]
    fn match_gives_a_stopped_column_the_state_of_the_source() {
        let _calls = calls();
        let folder = Folder::new("match-state");
        let (path, columns, _) = match_frame(&folder);
        let stopped = match_oracle(
            &path,
            &columns[1..2],
            vec![StructureControl::State(ColumnState::Stopped)],
        );
        let path = save(stopped.document().unwrap(), &folder, "stopped.dxf");
        let before = load(&path);
        assert!(matches!(
            record_of(&before, columns[1]),
            StructRecord::Object(StructKind::Column { state: ColumnState::Stopped, .. })
        ));
        let expected = match_oracle(
            &path,
            &columns[1..2],
            vec![
                StructureControl::State(ColumnState::Continuous),
                size(StructureField::Width, "30"),
                size(StructureField::Depth, "60"),
            ],
        );
        let reply = match_call(&path, &folder, columns[0], &columns[1..2]);
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert!(matches!(
            record_of(&actual, columns[1]),
            StructRecord::Object(StructKind::Column { state: ColumnState::Continuous, .. })
        ));
    }

    #[test]
    fn match_does_not_copy_the_angle_of_a_column() {
        let _calls = calls();
        let folder = Folder::new("match-angle");
        let (path, columns, _) = match_frame(&folder);
        let mut app = match_oracle(
            &path,
            &columns[1..2],
            vec![size(StructureField::Width, "25"), size(StructureField::Depth, "25")],
        );
        let lines = structure_edit(&mut app, &columns[..1], size(StructureField::Angle, "45"));
        assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        let path = save(app.document().unwrap(), &folder, "angled.dxf");
        let before = load(&path);
        let rotation = |document: &CadDocument, column: Handle| match document.get_entity(column) {
            Some(EntityType::Insert(insert)) => insert.rotation,
            other => panic!("a column is an insert: {other:?}"),
        };
        assert!((rotation(&before, columns[0]) - 45f64.to_radians()).abs() < 1e-9);
        assert!(rotation(&before, columns[1]).abs() < 1e-9);
        let reply = match_call(&path, &folder, columns[0], &columns[1..2]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert!(
            rotation(&actual, columns[1]).abs() < 1e-9,
            "the destination keeps its own angle"
        );
        assert_eq!(record_of(&actual, columns[1]), record_of(&actual, columns[0]));
    }

    #[test]
    fn match_gives_a_dropped_beam_the_inverted_kind_before_its_upper_height() {
        let _calls = calls();
        let folder = Folder::new("match-inverted");
        let (path, _, beams) = match_frame(&folder);
        let source = match_oracle(
            &path,
            &beams[..1],
            vec![
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Upper, "40"),
            ],
        );
        let path = save(source.document().unwrap(), &folder, "inverted.dxf");
        let before = load(&path);
        // The Upper row exists only once the destination is inverted: the kind goes first.
        let expected = match_oracle(
            &path,
            &beams[1..],
            vec![
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Width, "30"),
                size(StructureField::Depth, "70"),
                size(StructureField::Upper, "40"),
            ],
        );
        let reply = match_call(&path, &folder, beams[0], &beams[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert_eq!(
            record_of(&actual, beams[1]),
            StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Inverted,
                upper_cm: 40.0,
                rebar: None
            })
        );
        assert_eq!(record_of(&actual, beams[1]), record_of(&actual, beams[0]));
    }

    /// A beam the match sources and one it matches onto, each made the way ExtremeCAD allows it
    /// (the depth, then the kind, then the upper height), saved as one drawing.
    fn inverted_pair(
        folder: &Folder,
        source: Vec<StructureControl>,
        destination: Vec<StructureControl>,
    ) -> (PathBuf, [Handle; 2]) {
        let (path, _, beams) = match_frame(folder);
        let app = match_oracle(&path, &beams[..1], source);
        let path = save(app.document().unwrap(), folder, "pair-source.dxf");
        let app = match_oracle(&path, &beams[1..], destination);
        (save(app.document().unwrap(), folder, "pair.dxf"), beams)
    }

    fn assert_inverted_match(
        folder: &Folder,
        path: &Path,
        beams: [Handle; 2],
        expected: Vec<StructureControl>,
        depth: f64,
    ) {
        let before = load(path);
        let expected = match_oracle(path, &beams[1..], expected);
        let reply = match_call(path, folder, beams[0], &beams[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert_eq!(
            record_of(&actual, beams[1]),
            StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: depth,
                kind: BeamKind::Inverted,
                upper_cm: 30.0,
                rebar: None
            })
        );
        assert_eq!(record_of(&actual, beams[1]), record_of(&actual, beams[0]));
    }

    #[test]
    fn match_takes_a_smaller_depth_than_the_default_upper_height_of_a_dropped_beam() {
        let _calls = calls();
        let folder = Folder::new("match-inverted-shallow");
        // The source: inverted 30 x 40 with an upper height of 30. The destination: a dropped 30 x 70
        // beam, which goes inverted with the default 50 cm upper height, more than the source's depth.
        let (path, beams) = inverted_pair(
            &folder,
            vec![
                size(StructureField::Width, "30"),
                size(StructureField::Depth, "40"),
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Upper, "30"),
            ],
            vec![size(StructureField::Width, "30"), size(StructureField::Depth, "70")],
        );
        assert_inverted_match(
            &folder,
            &path,
            beams,
            vec![
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Width, "30"),
                size(StructureField::Upper, "30"),
                size(StructureField::Depth, "40"),
            ],
            40.0,
        );
    }

    #[test]
    fn match_takes_a_smaller_depth_than_the_upper_height_of_an_inverted_beam() {
        let _calls = calls();
        let folder = Folder::new("match-inverted-upper");
        // The destination is inverted already, with an upper height of 60 above the source's depth.
        let (path, beams) = inverted_pair(
            &folder,
            vec![
                size(StructureField::Width, "30"),
                size(StructureField::Depth, "50"),
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Upper, "30"),
            ],
            vec![
                size(StructureField::Depth, "70"),
                StructureControl::Kind(BeamKind::Inverted),
                size(StructureField::Upper, "60"),
            ],
        );
        assert_inverted_match(
            &folder,
            &path,
            beams,
            vec![
                size(StructureField::Width, "30"),
                size(StructureField::Upper, "30"),
                size(StructureField::Depth, "50"),
            ],
            50.0,
        );
    }

    #[test]
    fn match_gives_a_wall_the_state_and_thickness_of_the_source() {
        let _calls = calls();
        let folder = Folder::new("match-wall");
        let mut app = oracle(&empty(&folder, 6));
        let walls = [
            changed_draw(&mut app, "WALL", &[[0.0, 5.0, 0.0], [5.0, 5.0, 0.0]]),
            changed_draw(&mut app, "WALL", &[[0.0, 15.0, 0.0], [5.0, 15.0, 0.0]]),
        ];
        let path = save(app.document().unwrap(), &folder, "walls.dxf");
        let source = match_oracle(
            &path,
            &walls[..1],
            vec![
                StructureControl::State(ColumnState::Stopped),
                size(StructureField::Thickness, "30"),
            ],
        );
        let path = save(source.document().unwrap(), &folder, "stopped-wall.dxf");
        let before = load(&path);
        let expected = match_oracle(
            &path,
            &walls[1..],
            vec![
                StructureControl::State(ColumnState::Stopped),
                size(StructureField::Thickness, "30"),
            ],
        );
        let reply = match_call(&path, &folder, walls[0], &walls[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
        assert_eq!(record_of(&actual, walls[1]), record_of(&actual, walls[0]));
    }

    #[test]
    fn match_gives_a_solid_slab_to_a_ribbed_one_and_takes_the_rib_off() {
        let _calls = calls();
        let folder = Folder::new("match-slab-solid");
        let (path, slabs) = match_slabs(&folder);
        // The source: a solid slab with no rib type, 25 cm thick.
        let source = match_oracle(
            &path,
            &slabs[..1],
            vec![
                StructureControl::Type(SlabType::Solid),
                size(StructureField::RibName, ""),
                size(StructureField::Thickness, "25"),
            ],
        );
        let path = save(source.document().unwrap(), &folder, "solid-slab.dxf");
        let before = load(&path);
        assert!(matches!(
            record_of(&before, slabs[0]),
            StructRecord::Object(StructKind::Slab { rib: None, slab_type: SlabType::Solid, .. })
        ));
        assert!(matches!(
            record_of(&before, slabs[1]),
            StructRecord::Object(StructKind::Slab { rib: Some(_), .. })
        ));
        let expected = match_oracle(
            &path,
            &slabs[1..],
            vec![
                StructureControl::Type(SlabType::Solid),
                size(StructureField::Thickness, "25"),
                size(StructureField::RibName, ""),
            ],
        );
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert_eq!(record_of(&actual, slabs[1]), record_of(&actual, slabs[0]));
        changed_assert_content(&actual, expected.document().unwrap());
    }

    #[test]
    fn match_gives_a_ribbed_slab_its_rib_type_width_and_reinforcement() {
        let _calls = calls();
        let folder = Folder::new("match-slab-ribbed");
        let (path, slabs) = match_slabs(&folder);
        // The source keeps its hollow X type and gets a 12 cm rib with reinforcement; the destination
        // is a solid slab with no rib type.
        let mut app = match_oracle(
            &path,
            &slabs[..1],
            vec![
                size(StructureField::RibWidth, "12"),
                size(StructureField::RibReinforcement, "2T10"),
            ],
        );
        for control in [
            StructureControl::Type(SlabType::Solid),
            size(StructureField::RibName, ""),
        ] {
            let lines = structure_edit(&mut app, &slabs[1..], control);
            assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        }
        let path = save(app.document().unwrap(), &folder, "ribbed-slab.dxf");
        let before = load(&path);
        let StructRecord::Object(StructKind::Slab { rib: Some(rib), .. }) =
            record_of(&before, slabs[0])
        else {
            panic!("the source has its rib type");
        };
        assert_eq!((rib.width_cm, rib.reinforcement.as_str()), (12.0, "2T10"));
        let reply = match_call(&path, &folder, slabs[0], &slabs[1..]);
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = before;
        changed_apply(&reply, &mut actual);
        assert_eq!(record_of(&actual, slabs[1]), record_of(&actual, slabs[0]));
    }

    #[test]
    fn match_refuses_destinations_of_another_kind_and_changes_nothing() {
        let _calls = calls();
        let folder = Folder::new("match-other-kind");
        let (path, columns, beams) = match_frame(&folder);
        let bytes = std::fs::read(&path).unwrap();
        for (from, targets) in [
            (columns[0], vec![beams[0]]),
            (columns[0], vec![columns[1], beams[0]]),
            (beams[0], vec![beams[1], columns[1]]),
        ] {
            let reply = match_call(&path, &folder, from, &targets);
            assert_match_refused(&reply, &path, &bytes, "same kind");
        }
    }

    #[test]
    fn match_refuses_a_source_that_has_no_properties_and_no_destinations() {
        let _calls = calls();
        let folder = Folder::new("match-no-source");
        let (path, columns, _) = match_frame(&folder);
        let mut document = load(&path);
        let line = document
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 5.0, 0.0),
            )))
            .unwrap();
        let path = save(&document, &folder, "with-a-line.dxf");
        let bytes = std::fs::read(&path).unwrap();
        let reply = match_call(&path, &folder, line, &columns[1..]);
        assert_match_refused(&reply, &path, &bytes, "no properties");
        // The source is not a destination of itself, and nothing else is left.
        for targets in [vec![columns[0]], Vec::new()] {
            let reply = match_call(&path, &folder, columns[0], &targets);
            assert_match_refused(&reply, &path, &bytes, "no destination");
        }
    }

    #[test]
    fn match_refused_on_a_later_row_changes_nothing() {
        let _calls = calls();
        let folder = Folder::new("match-later-row");
        let (path, column, beam) = changed_frame(&folder);
        // The source: a second column, away from the frame, Stopped and 60 wide.
        let mut app = oracle(&path);
        let source = changed_draw(&mut app, "COLUMN", &[[3.0, 10.0, 0.0]]);
        structure_edit(
            &mut app,
            &[source],
            StructureControl::State(ColumnState::Stopped),
        );
        structure_edit(&mut app, &[source], size(StructureField::Width, "60"));
        // The frame's beam follows its column, and its layer is locked.
        let mut document = app.document().unwrap().clone();
        let layer = document.get_entity(beam).unwrap().common().layer.clone();
        document.layers.get_mut(&layer).unwrap().lock();
        let path = save(&document, &folder, "locked-beam.dxf");
        let bytes = std::fs::read(&path).unwrap();
        // ExtremeCAD alone: the state row goes through, the width row is refused.
        let mut expected = oracle(&path);
        let lines = structure_edit(
            &mut expected,
            &[column],
            StructureControl::State(ColumnState::Stopped),
        );
        assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        let lines = structure_edit(&mut expected, &[column], size(StructureField::Width, "60"));
        let error = lines
            .iter()
            .find(|line| line["kind"] == "Error")
            .and_then(|line| line["text"].as_str())
            .expect("ExtremeCAD refuses the width row")
            .to_owned();
        assert!(error.contains("locked layer"), "{error}");
        let reply = match_call(&path, &folder, source, &[column]);
        assert_eq!(
            reply,
            json!({"status":"refused","lines":[{"kind":"Error","text":error}],
                "command":null,"panel":null,"commit":null,"error":error})
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        // The refusal leaves nothing of the state row behind: the same request is refused again.
        assert_eq!(match_call(&path, &folder, source, &[column]), reply);
    }

    #[test]
    fn match_needs_a_source_instead_of_a_field_and_the_old_request_still_works() {
        let _calls = calls();
        let folder = Folder::new("match-request");
        let (path, columns, _) = match_frame(&folder);
        let handles = json!([format!("{:X}", columns[1].value())]);
        let from = format!("{:X}", columns[0].value());
        // A source replaces the field and the value, so both together are a bad request.
        let reply = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":handles,"from":from,"field":"Width","value":"40"}),
        );
        assert_eq!(reply["status"], "failed", "{reply}");
        let reply = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":handles,"from":"not hex"}),
        );
        assert_eq!(reply["status"], "failed", "{reply}");
        // A null source is no source: the request is the old field and value one.
        let reply = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":handles,"from":null,"field":"Width","value":"40"}),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        assert!(matches!(
            record_of(&actual, columns[1]),
            StructRecord::Object(StructKind::Column { width_cm, .. }) if width_cm == 40.0
        ));
    }

    #[test]
    fn struct_properties_rotated_column_matches_the_structure_tab() {
        let _calls = calls();
        let folder = Folder::new("properties-column");
        let (path, column, _) = changed_frame(&folder);
        let mut app = oracle(&path);
        structure_edit(&mut app, &[column], size(StructureField::Angle, "30"));
        let expected = panel_oracle(&mut app, &[column]);
        assert_eq!(expected["kind"], "Column", "{expected}");
        assert_eq!(panel_rows(&expected), ["Width", "Depth", "Angle", "State"]);
        assert_eq!(panel_value(&expected, "Angle"), "30");
        let object = panel_object(app.document().unwrap(), column);
        let reply = struct_properties_call(json!({"objects":[object]}));
        assert_eq!(reply, json!({"status":"completed","panel":expected,"error":null}));
    }

    #[test]
    fn struct_properties_different_widths_vary_only_width() {
        let _calls = calls();
        let folder = Folder::new("properties-varies");
        let mut app = oracle(&empty(&folder, 6));
        let first = changed_draw(&mut app, "COLUMN", &[[0.0, 0.0, 0.0]]);
        let second = changed_draw(&mut app, "COLUMN", &[[5.0, 5.0, 0.0]]);
        structure_edit(&mut app, &[second], size(StructureField::Width, "40"));
        let one = panel_oracle(&mut app, &[first]);
        let expected = panel_oracle(&mut app, &[first, second]);
        let document = app.document().unwrap();
        let reply = struct_properties_call(json!({"objects":[
            panel_object(document, first), panel_object(document, second)
        ]}));
        assert_eq!(reply, json!({"status":"completed","panel":expected,"error":null}));
        for (row, one) in reply["panel"]["controls"]
            .as_array()
            .unwrap()
            .iter()
            .zip(one["controls"].as_array().unwrap())
        {
            if row["field"] == "Width" {
                assert_eq!(row["value"], Value::Null);
            } else {
                assert_eq!(row, one);
            }
        }
    }

    #[test]
    fn struct_properties_column_and_beam_are_mixed() {
        let _calls = calls();
        let folder = Folder::new("properties-mixed");
        let (path, column, beam) = changed_frame(&folder);
        let mut app = oracle(&path);
        let expected = panel_oracle(&mut app, &[column, beam]);
        assert_eq!(expected["kind"], "Mixed", "{expected}");
        assert_eq!(panel_rows(&expected), ["Width", "Depth"]);
        let document = app.document().unwrap();
        let reply = struct_properties_call(json!({"objects":[
            panel_object(document, column), panel_object(document, beam)
        ]}));
        assert_eq!(reply, json!({"status":"completed","panel":expected,"error":null}));
    }

    #[test]
    fn struct_properties_rows_are_the_options_rows() {
        let _calls = calls();
        let folder = Folder::new("properties-rows");
        let (path, column, beam) = changed_frame(&folder);
        let mut app = oracle(&path);
        let wall = changed_draw(&mut app, "WALL", &[[0.0, 5.0, 0.0], [5.0, 5.0, 0.0]]);
        let document = app.document().unwrap().clone();
        let slab_folder = Folder::new("properties-rows-slab");
        let (slab_path, slab) = property_slab(&slab_folder);
        let mut slab_app = oracle(&slab_path);
        let slab_document = slab_app.document().unwrap().clone();
        // The rows `options()` in ExtremeCAD's ui/ribbon/structure_tab.rs draws: no
        // Justify for a selected beam, which only a running tool shows.
        for (on_slab, handles, kind, rows) in [
            (false, vec![beam], "Beam", vec!["Width", "Depth", "Kind"]),
            (false, vec![wall], "Wall", vec!["Thickness", "State"]),
            (false, vec![column, wall], "Mixed", vec!["State"]),
            (
                true,
                vec![slab],
                "Slab",
                vec![
                    "Thickness",
                    "Topping",
                    "Band",
                    "Level",
                    "RibName",
                    "RibWidth",
                    "RibReinforcement",
                    "Type",
                ],
            ),
        ] {
            let (app, document) = if on_slab {
                (&mut slab_app, &slab_document)
            } else {
                (&mut app, &document)
            };
            let expected = panel_oracle(app, &handles);
            assert_eq!(expected["kind"], kind, "{expected}");
            assert_eq!(panel_rows(&expected), rows);
            let objects: Vec<_> = handles
                .iter()
                .map(|handle| panel_object(document, *handle))
                .collect();
            let reply = struct_properties_call(json!({"objects":objects}));
            assert_eq!(reply, json!({"status":"completed","panel":expected,"error":null}));
        }
        let beam_rows = &panel_oracle(&mut app, &[beam])["controls"];
        assert_eq!(
            beam_rows[2]["choices"],
            json!(["Dropped", "Hidden", "RibUnderWall", "Inverted", "Strap"])
        );
        assert_eq!(
            panel_oracle(&mut slab_app, &[slab])["controls"][7]["choices"],
            json!(["X", "Y", "XY", "Solid", "Flat"])
        );
        assert_eq!(
            panel_oracle(&mut app, &[wall])["controls"][1]["choices"],
            json!(["Continuous", "Stopped", "Planted", "Rotated"])
        );
    }

    #[test]
    fn struct_properties_column_and_plain_line_have_no_panel() {
        let _calls = calls();
        let folder = Folder::new("properties-plain-line");
        let mut app = oracle(&empty(&folder, 6));
        let column = changed_draw(&mut app, "COLUMN", &[[5.0, 5.0, 0.0]]);
        let created = protocol(
            &mut app,
            json!({"op":"entities_create","entities":[
                {"type":"LINE","start":[0,0,0],"end":[1,0,0]}
            ]}),
        );
        assert_ne!(created["status"], "failed", "{created}");
        let line = app
            .document()
            .unwrap()
            .model_space_entities()
            .find(|entity| matches!(entity, EntityType::Line(_)))
            .unwrap()
            .common()
            .handle;
        assert!(panel_oracle(&mut app, &[column, line]).is_null());
        let document = app.document().unwrap();
        let reply = struct_properties_call(json!({"objects":[
            panel_object(document, column), panel_object(document, line)
        ]}));
        assert_eq!(reply, json!({"status":"completed","panel":null,"error":null}));
    }

    #[test]
    fn struct_properties_piece_needs_its_parent_then_stands_for_it() {
        let _calls = calls();
        let folder = Folder::new("properties-piece");
        let (path, column, _, piece) = changed_frame_with_column_piece(&folder);
        let mut app = oracle(&path);
        let expected = panel_oracle(&mut app, &[piece]);
        assert_eq!(expected, panel_oracle(&mut app, &[column]));
        assert!(!expected.is_null());
        let document = app.document().unwrap();
        let object = panel_object(document, piece);
        let reply = struct_properties_call(json!({"objects":[object]}));
        assert_eq!(
            reply,
            json!({"status":"needs","parents":[format!("{:X}", column.value())],"error":null})
        );
        let reply = struct_properties_call(json!({"objects":[object],
            "parents":[panel_object(document, column)]}));
        assert_eq!(reply, json!({"status":"completed","panel":expected,"error":null}));
    }

    #[test]
    fn struct_properties_bad_request_fails() {
        for request in [
            json!({}),
            json!({"objects":null}),
            json!({"objects":[{"handle":"zz"}]}),
            json!({"objects":[{"handle":"71","xdata":[[9999,1]]}]}),
            json!({"objects":[{"handle":"71","rotation":"x"}]}),
            json!({"objects":[],"parents":{}}),
        ] {
            let reply = struct_properties_call(request);
            assert_eq!(reply["status"], "failed", "{reply}");
            assert_eq!(reply["panel"], Value::Null, "{reply}");
            assert!(reply["error"].is_string(), "{reply}");
        }
        assert_eq!(
            struct_properties_call(json!({"objects":[]})),
            json!({"status":"completed","panel":null,"error":null})
        );
    }

    fn size(field: StructureField, typed: &str) -> StructureControl {
        StructureControl::Field(field, typed.to_owned())
    }

    fn property_select(app: &mut Headless, handles: &[Handle]) {
        let selected = protocol(
            app,
            json!({"op":"select","handles":handles.iter()
                .map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>()}),
        );
        assert_eq!(selected["ok"], true, "{selected}");
    }

    /// ExtremeCAD's Structure tab edit of `handles`, and the lines it writes, as the
    /// session reports them.
    fn structure_edit(
        app: &mut Headless,
        handles: &[Handle],
        control: StructureControl,
    ) -> Vec<Value> {
        property_select(app, handles);
        let history = app.history_len();
        let refusal = app.structure_selection_control(control).err();
        let mut lines: Vec<_> = app
            .history_since(history)
            .into_iter()
            .filter(|(kind, _)| kind != "Command")
            .map(|(kind, text)| json!({"kind":kind,"text":text}))
            .collect();
        if let Some(error) = refusal {
            lines.push(json!({"kind":"Error","text":error}));
        }
        lines
    }

    fn property_call(
        path: &Path,
        folder: &Folder,
        handles: &[Handle],
        field: &str,
        value: &str,
    ) -> Value {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let request = CString::new(
            json!({"work_dir":folder.0,
                "handles":handles.iter().map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>(),
                "field":field,"value":value}).to_string(),
        )
        .unwrap();
        take(unsafe { crate::sb_acad_session_property(path.as_ptr(), request.as_ptr()) })
    }

    /// A refused edit of the frame's column: ExtremeCAD's Error line (from its own
    /// Structure tab edit when `control` is given), no commit, and no change.
    fn property_refusal(field: &str, value: &str, control: Option<StructureControl>) {
        let _calls = calls();
        let folder = Folder::new("property-refusal");
        let (path, column, _) = changed_frame(&folder);
        let bytes = std::fs::read(&path).unwrap();
        let lines = match control {
            Some(control) => {
                let mut expected = oracle(&path);
                let lines = structure_edit(&mut expected, &[column], control);
                changed_assert_content(expected.document().unwrap(), &load(&path));
                lines
            }
            None => vec![json!({"kind":"Error",
                "text":format!("\"{value}\" is not an option for this row.")})],
        };
        let error = lines
            .iter()
            .find(|line| line["kind"] == "Error")
            .and_then(|line| line["text"].as_str())
            .expect("ExtremeCAD refuses the edit")
            .to_owned();
        let reply = property_call(&path, &folder, &[column], field, value);
        assert_eq!(
            reply,
            json!({"status":"refused","lines":lines,"command":null,"panel":null,
                "commit":null,"error":error})
        );
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
    }

    /// A 6 x 4 m slab converted from a closed polyline.
    fn property_slab(folder: &Folder) -> (PathBuf, Handle) {
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let mut outline = LwPolyline::new();
        // The boundary used by slab_convert_merges_a_selected_closed_polyline_from_the_snapshot.
        outline.vertices = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0]]
            .into_iter()
            .map(|point| LwVertex::from_coords(point[0], point[1]))
            .collect();
        outline.is_closed = true;
        let slab = document.add_entity(EntityType::LwPolyline(outline)).unwrap();
        let path = save(&document, folder, "outline.dxf");
        let document = convert_from_snapshot(&path, folder, "SLAB", slab);
        (save(&document, folder, "slab.dxf"), slab)
    }

    /// The slab's thickness set to 20 cm from `selected` (the slab or its piece).
    fn property_slab_thickness(path: &Path, folder: &Folder, selected: Handle) {
        let mut expected = oracle(path);
        let lines = structure_edit(
            &mut expected,
            &[selected],
            size(StructureField::Thickness, "20"),
        );
        let reply = property_call(path, folder, &[selected], "Thickness", "20");
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!(lines));
        let mut actual = load(path);
        changed_apply(&reply, &mut actual);
        changed_assert_content(&actual, expected.document().unwrap());
    }

    /// ExtremeCAD's Structure tab Options panel for `handles`, on the wire.
    fn panel_oracle(app: &mut Headless, handles: &[Handle]) -> Value {
        property_select(app, handles);
        app.selection_structure_panel()
            .as_ref()
            .map_or(Value::Null, panel_json)
    }

    fn panel_rows(panel: &Value) -> Vec<String> {
        panel["controls"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["field"].as_str().unwrap().to_owned())
            .collect()
    }

    fn panel_value(panel: &Value, field: &str) -> Value {
        panel["controls"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["field"] == field)
            .map(|row| row["value"].clone())
            .unwrap()
    }

    /// An AutoCAD object as the plugin sends it: XDATA only when it carries a
    /// structural record, the rotation only for a block reference.
    fn panel_object(document: &CadDocument, handle: Handle) -> Value {
        let entity = document.get_entity(handle).unwrap();
        let image = crate::before::tests::image(entity);
        let mut object = json!({"handle":image["handle"],"layer":image["layer"]});
        if StructRecord::from_xdata(&entity.common().extended_data)
            .unwrap()
            .is_some()
        {
            object["xdata"] = image["xdata"].clone();
        }
        if let EntityType::Insert(insert) = entity {
            object["rotation"] = json!(insert.rotation);
        }
        object
    }

    fn struct_properties_call(request: Value) -> Value {
        let request = CString::new(request.to_string()).unwrap();
        take(unsafe { crate::sb_acad_struct_properties(request.as_ptr()) })
    }

    #[test]
    fn changed_move_column_with_its_pieces() {
        let _calls = calls();
        let folder = Folder::new("changed-move-column-pieces");
        let (path, column, beam, piece) = changed_frame_with_column_piece(&folder);
        let before = load(&path);
        let modified = [column, piece];
        let mut expected = oracle(&path);
        changed_edit_handles(
            &mut expected,
            &modified,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,0,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        for handle in modified {
            after
                .get_entity_mut(handle)
                .unwrap()
                .translate(Vector3::new(5.0, 0.0, 0.0));
        }
        let after_path = save(&after, &folder, "after.dxf");
        let request = changed_request(&folder, &[], &modified, &[], &before);
        assert_eq!(request["before"].as_array().unwrap().len(), modified.len());
        let reply = changed_call(&after_path, request);
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(handles(&reply["commit"], "modified")
            .unwrap()
            .contains(&beam.value()));
        changed_apply(&reply, &mut after);
        assert!(after.get_entity(piece).is_some());
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_erase_column_only_erases_its_pieces() {
        let _calls = calls();
        let folder = Folder::new("changed-erase-column-only");
        let (path, column, beam, piece) = changed_frame_with_column_piece(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(&mut expected, column, "ERASE", &[]);
        let mut after = before.clone();
        after.remove_entity(column).unwrap();
        assert!(after.get_entity(piece).is_some());
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[], &[column], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert_eq!(
            handles(&reply["commit"], "removed").unwrap(),
            vec![piece.value()]
        );
        assert!(handles(&reply["commit"], "modified")
            .unwrap()
            .contains(&beam.value()));
        changed_apply(&reply, &mut after);
        assert!(after.get_entity(piece).is_none());
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_copy_column() {
        let _calls = calls();
        let folder = Folder::new("changed-copy-column");
        let (path, column, _, piece) = changed_frame_with_column_piece(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "COPY",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                json!({"kind":"enter"}),
            ],
        );
        let mut after = before.clone();
        let copy = after.allocate_handle();
        let mut added = Vec::new();
        for handle in [column, piece] {
            let mut entity = before.get_entity(handle).unwrap().clone();
            entity.translate(Vector3::new(5.0, 3.0, 0.0));
            entity.common_mut().handle = if handle == column {
                copy
            } else {
                after.allocate_handle()
            };
            if let Some(StructRecord::Piece { part, .. }) =
                StructRecord::from_xdata(&entity.common().extended_data).unwrap()
            {
                StructRecord::Piece { part, parent: copy }
                    .write_xdata(&mut entity.common_mut().extended_data)
                    .unwrap();
            }
            added.push(after.add_entity(entity).unwrap());
        }
        let copied_piece = added[1];
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &added, &[], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert_eq!(
            handles(&reply["commit"], "removed").unwrap(),
            vec![copied_piece.value()]
        );
        changed_apply(&reply, &mut after);
        assert!(after.get_entity(piece).is_some());
        assert!(after.get_entity(copied_piece).is_none());
        assert_eq!(changed_object_and_pieces(&after, copy), vec![copy]);
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_move_beam() {
        let _calls = calls();
        let folder = Folder::new("changed-move-beam");
        let (path, _, beam) = changed_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            beam,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(beam)
            .unwrap()
            .translate(Vector3::new(5.0, 3.0, 0.0));
        let uncut = changed_geometry(&after, after.get_entity(beam).unwrap());
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[beam], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(handles(&reply["commit"], "modified")
            .unwrap()
            .contains(&beam.value()));
        changed_apply(&reply, &mut after);
        assert_ne!(
            uncut,
            changed_geometry(&after, after.get_entity(beam).unwrap())
        );
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_plain_line_with_empty_xdata_image() {
        let _calls = calls();
        let folder = Folder::new("changed-line-empty-xdata");
        let mut app = oracle(&empty(&folder, 6));
        // Keep the structural pass active so a spurious record on the LINE's
        // before-image cannot be hidden by an empty structural index.
        changed_draw(&mut app, "COLUMN", &[[5.0, 5.0, 0.0]]);
        let reply = protocol(
            &mut app,
            json!({"op":"entities_create","entities":[
                {"type":"LINE","start":[0,0,0],"end":[1,0,0]}
            ]}),
        );
        assert_ne!(reply["status"], "failed", "{reply}");
        let path = save(app.document().unwrap(), &folder, "before.dxf");
        let before = load(&path);
        let line = before
            .model_space_entities()
            .find(|entity| matches!(entity, EntityType::Line(_)))
            .unwrap()
            .common()
            .handle;
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            line,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(line)
            .unwrap()
            .translate(Vector3::new(5.0, 3.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let mut request = changed_request(&folder, &[], &[line], &[], &before);
        request["before"] = json!([crate::before::tests::image(
            before.get_entity(line).unwrap()
        )]);
        assert_eq!(request["before"][0]["xdata"], json!([]));
        let reply = changed_call(&after_path, request);
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(reply["commit"].is_null(), "{reply}");
        assert_eq!(reply["lines"], json!([]));
        assert_eq!(
            changed_geometry(&after, after.get_entity(line).unwrap()),
            changed_geometry(
                expected.document().unwrap(),
                expected.document().unwrap().get_entity(line).unwrap()
            )
        );
    }

    #[test]
    fn changed_move_column_recuts_old_and_new_supports() {
        let _calls = calls();
        let folder = Folder::new("changed-move-column");
        let (path, column, beam) = changed_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,0,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(column)
            .unwrap()
            .translate(Vector3::new(5.0, 0.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(reply["commit"]["modified"]
            .as_array()
            .unwrap()
            .contains(&json!(format!("{:X}", beam.value()))));
        changed_apply(&reply, &mut after);
        changed_assert_content(&after, expected.document().unwrap());
        assert_ne!(
            changed_geometry(&before, before.get_entity(beam).unwrap()),
            changed_geometry(&after, after.get_entity(beam).unwrap())
        );
        assert_eq!(input(json!({"kind":"enter"}))["error"], "no session");
    }

    #[test]
    fn changed_erase_column_closes_beam() {
        let _calls = calls();
        let folder = Folder::new("changed-erase-column");
        let (path, column, beam) = changed_frame(&folder);
        let before = load(&path);
        let erased = changed_object_and_pieces(&before, column);
        let mut expected = oracle(&path);
        changed_edit(&mut expected, column, "ERASE", &[]);
        let mut after = before.clone();
        for handle in &erased {
            after.remove_entity(*handle).unwrap();
        }
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[], &erased, &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        changed_apply(&reply, &mut after);
        changed_assert_content(&after, expected.document().unwrap());
        assert_ne!(
            changed_geometry(&before, before.get_entity(beam).unwrap()),
            changed_geometry(&after, after.get_entity(beam).unwrap())
        );
    }

    #[test]
    fn changed_copy_wall_replaces_copied_pieces() {
        let _calls = calls();
        let folder = Folder::new("changed-copy-wall");
        let mut app = oracle(&empty(&folder, 6));
        let wall = changed_draw(&mut app, "WALL", &[[0.0, 0.0, 0.0], [5.0, 0.0, 0.0]]);
        let path = save(app.document().unwrap(), &folder, "before.dxf");
        let before = load(&path);
        let original = changed_object_and_pieces(&before, wall);
        assert_eq!(original.len(), 3);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            wall,
            "COPY",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                json!({"kind":"enter"}),
            ],
        );
        let mut after = before.clone();
        let copy = after.allocate_handle();
        let mut added = Vec::new();
        for handle in original {
            let mut entity = before.get_entity(handle).unwrap().clone();
            entity.translate(Vector3::new(5.0, 3.0, 0.0));
            entity.common_mut().handle = if handle == wall {
                copy
            } else {
                after.allocate_handle()
            };
            if let Some(StructRecord::Piece { part, .. }) =
                StructRecord::from_xdata(&entity.common().extended_data).unwrap()
            {
                StructRecord::Piece { part, parent: copy }
                    .write_xdata(&mut entity.common_mut().extended_data)
                    .unwrap();
            }
            added.push(after.add_entity(entity).unwrap());
        }
        let copied_pieces: Vec<_> = added
            .iter()
            .copied()
            .filter(|handle| *handle != copy)
            .collect();
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &added, &[], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        for handle in &copied_pieces {
            assert!(reply["commit"]["removed"]
                .as_array()
                .unwrap()
                .contains(&json!(format!("{:X}", handle.value()))));
        }
        changed_apply(&reply, &mut after);
        assert_eq!(changed_object_and_pieces(&after, copy).len(), 3);
        assert!(copied_pieces
            .iter()
            .all(|handle| after.get_entity(*handle).is_none()));
        changed_assert_content(&after, expected.document().unwrap());
    }

    /// A 6 x 4 m slab, hollow or solid, with a level of -0.30 m (the mark at its default place) and its pieces.
    fn leveled_slab(folder: &Folder, solid: bool) -> (PathBuf, Handle) {
        let (path, slab) = property_slab(folder);
        let mut app = oracle(&path);
        if solid {
            let lines = structure_edit(&mut app, &[slab], StructureControl::Type(SlabType::Solid));
            assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        }
        let lines = structure_edit(&mut app, &[slab], size(StructureField::Level, "-0.30"));
        assert!(lines.iter().all(|line| line["kind"] != "Error"), "{lines:?}");
        (save(app.document().unwrap(), folder, "leveled.dxf"), slab)
    }

    fn level_mark_pieces(document: &CadDocument, slab: Handle) -> usize {
        changed_object_and_pieces(document, slab)
            .iter()
            .filter(|handle| {
                matches!(
                    StructRecord::from_xdata(&document.get_entity(**handle).unwrap().common().extended_data),
                    Ok(Some(StructRecord::Piece {
                        part: ecad::structural::PieceKind::SlabLevelMark,
                        ..
                    }))
                )
            })
            .count()
    }

    /// The slab with a level edited as AutoCAD reports it, against the same command in ExtremeCAD:
    /// the mark and the sunk hatch end where the command puts them.
    fn changed_slab_level(edit: &str, solid: bool) {
        let _calls = calls();
        let folder = Folder::new(&format!("changed-slab-level-{edit}-{solid}"));
        let (path, slab) = leveled_slab(&folder, solid);
        let before = load(&path);
        let pieces = changed_object_and_pieces(&before, slab);
        assert_eq!(
            level_mark_pieces(&before, slab),
            5,
            "circle, cross, quadrants and text: {pieces:?}"
        );
        let mut expected = oracle(&path);
        let mut after = before.clone();
        let (added, modified, copy) = match edit {
            "MOVE" => {
                changed_edit(
                    &mut expected,
                    slab,
                    "MOVE",
                    &[
                        json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                        json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                    ],
                );
                after
                    .get_entity_mut(slab)
                    .unwrap()
                    .translate(Vector3::new(5.0, 3.0, 0.0));
                (Vec::new(), vec![slab], slab)
            }
            "MIRROR" => {
                // About the line y = -1, the source kept: the copy's outline runs the other way round.
                changed_edit(
                    &mut expected,
                    slab,
                    "MIRROR",
                    &[
                        json!({"kind":"point","point":[0,-1,0],"space":"wcs"}),
                        json!({"kind":"point","point":[1,-1,0],"space":"wcs"}),
                        json!({"kind":"enter"}),
                    ],
                );
                let copy = after.allocate_handle();
                let mut entity = before.get_entity(slab).unwrap().clone();
                entity.apply_transform(&codec::types::Transform::from_mirror_line(
                    Vector3::new(0.0, -1.0, 0.0),
                    Vector3::new(1.0, -1.0, 0.0),
                ));
                entity.common_mut().handle = copy;
                (vec![after.add_entity(entity).unwrap()], Vec::new(), copy)
            }
            "COPY" => {
                // The slab copied with all its pieces: the level mark and the sunk hatch are made again for it.
                changed_edit(
                    &mut expected,
                    slab,
                    "COPY",
                    &[
                        json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                        json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                        json!({"kind":"enter"}),
                    ],
                );
                let copy = after.allocate_handle();
                let mut added = Vec::new();
                for handle in &pieces {
                    let mut entity = before.get_entity(*handle).unwrap().clone();
                    entity.translate(Vector3::new(5.0, 3.0, 0.0));
                    entity.common_mut().handle = if *handle == slab {
                        copy
                    } else {
                        after.allocate_handle()
                    };
                    if let Some(StructRecord::Piece { part, .. }) =
                        StructRecord::from_xdata(&entity.common().extended_data).unwrap()
                    {
                        StructRecord::Piece { part, parent: copy }
                            .write_xdata(&mut entity.common_mut().extended_data)
                            .unwrap();
                    }
                    added.push(after.add_entity(entity).unwrap());
                }
                (added, Vec::new(), copy)
            }
            other => panic!("{other}"),
        };
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &added, &modified, &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        changed_apply(&reply, &mut after);
        assert_eq!(
            level_mark_pieces(&after, copy),
            5,
            "the slab's level mark is whole after {edit}"
        );
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_move_a_hollow_slab_with_a_level_matches_the_command() {
        changed_slab_level("MOVE", false);
    }

    #[test]
    fn changed_move_a_solid_slab_with_a_level_matches_the_command() {
        changed_slab_level("MOVE", true);
    }

    #[test]
    fn changed_mirror_a_hollow_slab_with_a_level_matches_the_command() {
        changed_slab_level("MIRROR", false);
    }

    #[test]
    fn changed_mirror_a_solid_slab_with_a_level_matches_the_command() {
        changed_slab_level("MIRROR", true);
    }

    #[test]
    fn changed_copy_a_hollow_slab_with_its_pieces_and_a_level_matches_the_command() {
        changed_slab_level("COPY", false);
    }

    #[test]
    fn changed_copy_a_solid_slab_with_its_pieces_and_a_level_matches_the_command() {
        changed_slab_level("COPY", true);
    }

    #[test]
    fn changed_rotate_column_matches_command() {
        let _calls = calls();
        let folder = Folder::new("changed-rotate-column");
        let (path, column, _) = changed_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "ROTATE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"token","text":"90"}),
            ],
        );
        let mut after = before.clone();
        after.get_entity_mut(column).unwrap().apply_transform(
            &codec::types::Transform::from_rotation(Vector3::UNIT_Z, std::f64::consts::FRAC_PI_2),
        );
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        changed_apply(&reply, &mut after);
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_scale_column_keeps_its_size() {
        let _calls = calls();
        let folder = Folder::new("changed-scale-column");
        let (path, column, _) = changed_frame(&folder);
        let before = load(&path);
        let mut after = before.clone();
        // Scaling by 2 about (5,3) moves the centre (0,0) to (-5,-3).
        after.get_entity_mut(column).unwrap().apply_transform(
            &codec::types::Transform::from_scaling_with_origin(
                Vector3::new(2.0, 2.0, 2.0),
                Vector3::new(5.0, 3.0, 0.0),
            ),
        );
        let after_path = save(&after, &folder, "after.dxf");
        let mut expected = oracle(&after_path);
        let notices = expected
            .refresh_structural_dependents(
                &[(column, ChangeKind::Modified)],
                vec![(column, before.get_entity_arc(column))],
            )
            .expect("the pass keeps the section");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert_eq!(
            reply["lines"],
            json!(notices
                .iter()
                .map(|text| json!({"kind":"Error","text":text}))
                .collect::<Vec<_>>())
        );
        assert!(notices.iter().any(|text| text
            == &format!(
                "Column {:X}: its scale is kept at 1; its size is set in Properties.",
                column.value()
            )));
        changed_apply(&reply, &mut after);
        changed_assert_content(&after, expected.document().unwrap());
        let EntityType::Insert(insert) = after.get_entity(column).unwrap() else {
            panic!("column");
        };
        assert_eq!(
            [insert.x_scale(), insert.y_scale(), insert.z_scale()],
            [1.0; 3]
        );
        assert_eq!(insert.insert_point, Vector3::new(-5.0, -3.0, 0.0));
        assert_eq!(
            StructRecord::read(&after, column).unwrap(),
            StructRecord::read(&before, column).unwrap()
        );
    }

    #[test]
    fn changed_tilted_column_is_refused() {
        let _calls = calls();
        let folder = Folder::new("changed-refusal");
        let (path, column, _) = changed_frame(&folder);
        let before = load(&path);
        let mut after = before.clone();
        let EntityType::Insert(insert) = after.get_entity_mut(column).unwrap() else {
            panic!("column");
        };
        insert.normal = Vector3::UNIT_X;
        let after_path = save(&after, &folder, "after.dxf");
        let mut expected = oracle(&after_path);
        let refusal = expected
            .refresh_structural_dependents(
                &[(column, ChangeKind::Modified)],
                vec![(column, before.get_entity_arc(column))],
            )
            .expect_err("a tilted column is unsupported");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "refused", "{reply}");
        assert_eq!(reply["lines"][0]["text"], refusal);
        assert_eq!(reply["error"], refusal);
        assert!(reply["commit"].is_null());
    }

    #[test]
    fn changed_missing_before_image_fails() {
        let _calls = calls();
        let folder = Folder::new("changed-missing-before");
        let (path, column, _) = changed_frame(&folder);
        let mut after = load(&path);
        after
            .get_entity_mut(column)
            .unwrap()
            .translate(Vector3::new(5.0, 0.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let mut request = changed_request(&folder, &[], &[column], &[], &load(&path));
        request["before"] = json!([]);
        let reply = changed_call(&after_path, request);
        assert_eq!(reply["status"], "failed");
        assert_eq!(
            reply["error"],
            format!("no before-image for {:X}", column.value())
        );
        assert!(reply["commit"].is_null());
        let before = load(&path);
        let mut after = before.clone();
        after.remove_entity(column).unwrap();
        let after_path = save(&after, &folder, "erased-after.dxf");
        let mut request = changed_request(&folder, &[], &[], &[column], &before);
        request["before"] = json!([]);
        let reply = changed_call(&after_path, request);
        assert_eq!(reply["status"], "failed");
        assert_eq!(
            reply["error"],
            format!("no before-image for {:X}", column.value())
        );
        assert!(reply["commit"].is_null());
    }

    #[test]
    fn changed_bad_request_fails() {
        let _calls = calls();
        let folder = Folder::new("changed-bad-request");
        let (path, column, _) = changed_frame(&folder);
        let before = load(&path);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        let previous_commit = PathBuf::from(placed["commit"]["dxf"].as_str().unwrap());
        let path_text = CString::new(path.to_str().unwrap()).unwrap();
        let invalid = CString::new("{").unwrap();
        let reply =
            take(unsafe { crate::sb_acad_session_changed(path_text.as_ptr(), invalid.as_ptr()) });
        assert_eq!(reply["status"], "failed");
        assert!(reply["error"].as_str().unwrap().contains("JSON"));
        assert!(reply["commit"].is_null());
        let valid = changed_request(&folder, &[], &[column], &[], &before);
        let mut cases = Vec::new();
        for key in ["before", "added", "modified", "removed", "work_dir"] {
            let mut missing = valid.clone();
            missing.as_object_mut().unwrap().remove(key);
            cases.push((missing, key.to_owned()));
            let mut invalid = valid.clone();
            invalid[key] = Value::Null;
            cases.push((invalid, key.to_owned()));
        }
        let mut invalid_dir = valid.clone();
        invalid_dir["work_dir"] = json!(path);
        cases.push((invalid_dir, "work_dir".to_owned()));
        let mut invalid_handles = valid.clone();
        invalid_handles["added"] = json!(["not hex"]);
        cases.push((invalid_handles, "added".to_owned()));
        let mut bad_image = valid.clone();
        bad_image["before"] = json!([{"handle":"1A2"}]);
        cases.push((bad_image, "1A2".to_owned()));
        let tag = format!("{:X}", column.value());
        let mut duplicate = valid.clone();
        duplicate["before"] = json!([valid["before"][0], valid["before"][0]]);
        cases.push((duplicate, tag.clone()));
        let mut unlisted = valid.clone();
        unlisted["modified"] = json!([]);
        cases.push((unlisted, tag.clone()));
        let mut missing_modified = valid.clone();
        missing_modified["before"] = json!([]);
        cases.push((missing_modified, tag.clone()));
        let mut missing_removed = changed_request(&folder, &[], &[], &[column], &before);
        missing_removed["before"] = json!([]);
        cases.push((missing_removed, tag));
        for (request, expected) in cases {
            let reply = changed_call(&path, request);
            assert_eq!(reply["status"], "failed", "{reply}");
            assert!(
                reply["error"].as_str().unwrap().contains(&expected),
                "{reply}"
            );
            assert!(reply["commit"].is_null());
            assert!(previous_commit.is_file());
        }
        let next = input(json!({"kind":"point","point":[0,0,0]}));
        assert_eq!(next["status"], "waiting_input", "{next}");
        assert_eq!(next["command"]["name"], "COLUMN");
    }

    #[test]
    fn changed_nothing_structural() {
        let _calls = calls();
        let folder = Folder::new("changed-plain-line");
        let mut app = oracle(&empty(&folder, 6));
        let reply = protocol(
            &mut app,
            json!({"op":"entities_create","entities":[
                {"type":"LINE","start":[0,0,0],"end":[1,0,0]}
            ]}),
        );
        assert_ne!(reply["status"], "failed", "{reply}");
        let path = save(app.document().unwrap(), &folder, "before.dxf");
        let before = load(&path);
        let line = before
            .model_space_entities()
            .next()
            .unwrap()
            .common()
            .handle;
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            line,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(line)
            .unwrap()
            .translate(Vector3::new(5.0, 3.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[line], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(reply["commit"].is_null());
        assert_eq!(reply["lines"], json!([]));
        assert_eq!(
            changed_geometry(&after, after.get_entity(line).unwrap()),
            changed_geometry(
                expected.document().unwrap(),
                expected.document().unwrap().get_entity(line).unwrap()
            )
        );
    }

    #[test]
    fn changed_carries_old_beam_conversion() {
        let _calls = calls();
        let folder = Folder::new("changed-old-beam");
        let mut app = oracle(&empty(&folder, 6));
        // The column's old and new bounds are away from this beam, so only
        // conversion changes the beam and the converted carry must report it.
        let column = changed_draw(&mut app, "COLUMN", &[[5.0, 5.0, 0.0]]);
        let beam = changed_draw(&mut app, "BEAM", &[[0.0, 0.0, 0.0], [0.0, 4.0, 0.0]]);
        let path = save(app.document().unwrap(), &folder, "before.dxf");
        let mut before = load(&path);
        let mut values = before
            .get_entity(beam)
            .unwrap()
            .common()
            .extended_data
            .get_record(ecad::structural::APP_NAME)
            .unwrap()
            .values
            .clone();
        values[1] = XDataValue::Integer16(1);
        ecad::scene::view::dispatch::set_entity_xdata(
            &mut before,
            beam,
            ecad::structural::APP_NAME,
            Some(values),
        );
        let EntityType::MLine(mline) = before.get_entity_mut(beam).unwrap() else {
            panic!("beam");
        };
        for vertex in &mut mline.vertices {
            for segment in &mut vertex.segments {
                segment.parameters = vec![0.15, 0.25, 3.5];
            }
        }
        // As in legacy_snapshot, write without the save path's version conversion.
        std::fs::write(
            &path,
            codec::DxfWriter::new(&before).write_to_vec().unwrap(),
        )
        .unwrap();
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,0,0],"space":"wcs"}),
            ],
        );
        let mut after = load_unconverted(&path);
        after
            .get_entity_mut(column)
            .unwrap()
            .translate(Vector3::new(5.0, 0.0, 0.0));
        let after_path = folder.0.join("after.dxf");
        std::fs::write(
            &after_path,
            codec::DxfWriter::new(&after).write_to_vec().unwrap(),
        )
        .unwrap();
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(reply["commit"]["modified"]
            .as_array()
            .unwrap()
            .contains(&json!(format!("{:X}", beam.value()))));
        let commit = load_unconverted(Path::new(reply["commit"]["dxf"].as_str().unwrap()));
        assert_eq!(
            commit
                .get_entity(beam)
                .unwrap()
                .common()
                .extended_data
                .get_record(ecad::structural::APP_NAME)
                .unwrap()
                .values[1],
            XDataValue::Integer16(2)
        );
        changed_apply(&reply, &mut after);
        changed_assert_content(&after, expected.document().unwrap());
    }

    fn changed_call(path: &Path, request: Value) -> Value {
        let path = CString::new(path.to_str().unwrap()).unwrap();
        let request = CString::new(request.to_string()).unwrap();
        take(unsafe { crate::sb_acad_session_changed(path.as_ptr(), request.as_ptr()) })
    }

    fn changed_request(
        folder: &Folder,
        added: &[Handle],
        modified: &[Handle],
        erased: &[Handle],
        before: &CadDocument,
    ) -> Value {
        let hex = |handles: &[Handle]| {
            handles
                .iter()
                .map(|handle| format!("{:X}", handle.value()))
                .collect::<Vec<_>>()
        };
        let images: Vec<_> = modified
            .iter()
            .chain(erased)
            .filter_map(|handle| {
                before
                    .get_entity(*handle)
                    .filter(|entity| {
                        entity
                            .common()
                            .extended_data
                            .get_record(ecad::structural::APP_NAME)
                            .is_some()
                    })
                    .map(crate::before::tests::image)
            })
            .collect();
        json!({"work_dir":folder.0,"added":hex(added),"modified":hex(modified),"removed":hex(erased),"before":images})
    }

    fn changed_draw(app: &mut Headless, command: &str, points: &[[f64; 3]]) -> Handle {
        let before = entity_handles(app.document().unwrap());
        let reply = protocol(app, json!({"op":"start","cmd":command}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let fields: &[(StructureField, &str)] = match command {
            "COLUMN" => &[
                (StructureField::Width, "30"),
                (StructureField::Depth, "60"),
                (StructureField::Angle, "0"),
            ],
            "BEAM" => &[(StructureField::Width, "30"), (StructureField::Depth, "70")],
            "WALL" => &[(StructureField::Thickness, "25")],
            _ => panic!("structural fixture tool"),
        };
        for (field, value) in fields {
            app.structure_control(StructureControl::Field(*field, (*value).to_owned()));
        }
        if command == "BEAM" {
            app.structure_control(StructureControl::Kind(BeamKind::Dropped));
            app.structure_control(StructureControl::Justify(
                codec::entities::MLineJustification::Zero,
            ));
        } else {
            app.structure_control(StructureControl::State(ColumnState::Continuous));
        }
        for point in points {
            let reply = protocol(
                app,
                json!({"op":"input","kind":"point","point":point,"space":"wcs"}),
            );
            assert_ne!(reply["status"], "failed", "{reply}");
        }
        let reply = protocol(app, json!({"op":"input","kind":"enter"}));
        assert_ne!(reply["status"], "failed", "{reply}");
        if !protocol(app, json!({"op":"state"}))["command"].is_null() {
            let reply = protocol(app, json!({"op":"input","kind":"enter"}));
            assert_eq!(reply["status"], "completed", "{reply}");
        }
        app.document()
            .unwrap()
            .model_space_entities()
            .find_map(|entity| {
                let handle = entity.common().handle;
                (!before.contains(&handle.value())
                    && matches!(
                        StructRecord::from_xdata(&entity.common().extended_data),
                        Ok(Some(StructRecord::Object(_)))
                    ))
                .then_some(handle)
            })
            .expect("the tool added an object")
    }

    fn changed_frame(folder: &Folder) -> (PathBuf, Handle, Handle) {
        let mut app = oracle(&empty(folder, 6));
        let column = changed_draw(&mut app, "COLUMN", &[[0.0, 0.0, 0.0]]);
        let beam = changed_draw(&mut app, "BEAM", &[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]]);
        let path = save(app.document().unwrap(), folder, "before.dxf");
        (path, column, beam)
    }

    fn changed_frame_with_column_piece(folder: &Folder) -> (PathBuf, Handle, Handle, Handle) {
        let (path, column, beam) = changed_frame(folder);
        let mut app = oracle(&path);
        let document = app.document().unwrap();
        let EntityType::Insert(insert) = document.get_entity(column).unwrap() else {
            panic!("column");
        };
        // COLUMN embeds its hatch in the shared definition. A synthetic imported
        // model-space ColumnHatch exercises changed and orphan piece handles.
        let mut piece = document
            .entities_in_block(&insert.block_name)
            .find(|entity| matches!(entity, EntityType::Hatch(_)))
            .unwrap()
            .clone();
        piece.common_mut().handle = document.clone().allocate_handle();
        piece.common_mut().owner_handle = Handle::NULL;
        StructRecord::Piece {
            part: ecad::structural::PieceKind::ColumnHatch,
            parent: column,
        }
        .write_xdata(&mut piece.common_mut().extended_data)
        .unwrap();
        let EntityType::Hatch(hatch) = &mut piece else {
            panic!("column hatch");
        };
        hatch.is_associative = false;
        for path in &mut hatch.paths {
            path.boundary_handles.clear();
        }
        assert_eq!(app.add_entities(vec![piece]), 1);
        let pieces = changed_object_and_pieces(app.document().unwrap(), column);
        assert_eq!(pieces.len(), 2);
        let piece = pieces.into_iter().find(|handle| *handle != column).unwrap();
        let path = save(app.document().unwrap(), folder, "before-with-pieces.dxf");
        (path, column, beam, piece)
    }

    fn changed_edit(app: &mut Headless, handle: Handle, command: &str, inputs: &[Value]) {
        changed_edit_handles(app, &[handle], command, inputs);
    }

    fn changed_edit_handles(
        app: &mut Headless,
        handles: &[Handle],
        command: &str,
        inputs: &[Value],
    ) {
        let selected = protocol(
            app,
            json!({"op":"select","handles":handles.iter().map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>()}),
        );
        assert_ne!(selected["status"], "failed", "{selected}");
        let history = app.history_len();
        let reply = protocol(app, json!({"op":"start","cmd":command}));
        assert_ne!(reply["status"], "failed", "{reply}");
        for input in inputs {
            let mut request = input.clone();
            request["op"] = json!("input");
            let reply = protocol(app, request);
            assert_ne!(reply["status"], "failed", "{reply}");
        }
        assert!(protocol(app, json!({"op":"state"}))["command"].is_null());
        assert!(app
            .history_since(history)
            .iter()
            .all(|(kind, _)| kind != "Error"));
    }

    fn changed_object_and_pieces(document: &CadDocument, object: Handle) -> Vec<Handle> {
        document
            .model_space_entities()
            .filter_map(|entity| {
                let handle = entity.common().handle;
                (handle == object
                    || matches!(
                        StructRecord::from_xdata(&entity.common().extended_data),
                        Ok(Some(StructRecord::Piece { parent, .. })) if parent == object
                    ))
                .then_some(handle)
            })
            .collect()
    }

    fn changed_apply(reply: &Value, document: &mut CadDocument) {
        let commit = &reply["commit"];
        if commit.is_null() {
            return;
        }
        for handle in handles(commit, "removed").unwrap() {
            document
                .remove_entity(Handle::new(handle))
                .expect("the removed entity exists");
        }
        if let Some(path) = commit["dxf"].as_str() {
            let source = load_unconverted(Path::new(path));
            for name in commit["blocks"].as_array().unwrap() {
                let name = name.as_str().unwrap();
                document.remove_block_definition(name);
                // The DXF reader keeps a definition's BLOCK and ENDBLK markers on its
                // record (handles, base point, description), not as entities, so the
                // record and its member entities are the whole definition.
                let mut block = source.block_records.get(name).unwrap().clone();
                let members: Vec<_> = source.entities_in_block(name).cloned().collect();
                assert_eq!(members.len(), block.entity_handles.len(), "{name} members");
                block.entity_handles.clear();
                document.block_records.add(block).unwrap();
                for entity in members {
                    document.add_entity(entity).unwrap();
                }
                assert_eq!(
                    document.block_records.get(name).unwrap().entity_handles.len(),
                    source.block_records.get(name).unwrap().entity_handles.len(),
                    "{name} members applied"
                );
            }
            for handle in handles(commit, "added")
                .unwrap()
                .into_iter()
                .chain(handles(commit, "modified").unwrap())
            {
                let handle = Handle::new(handle);
                let entity = source
                    .get_entity_arc(handle)
                    .expect("the commit contains its entity");
                if document.get_entity(handle).is_some() {
                    document.replace_entity_arc(handle, entity).unwrap();
                } else {
                    document.add_entity((*entity).clone()).unwrap();
                }
            }
        }
        if let Some(units) = commit["insunits"].as_i64() {
            document.header.insertion_units = i16::try_from(units).unwrap();
        }
    }

    fn changed_geometry(document: &CadDocument, entity: &EntityType) -> Value {
        let mut entity = entity.clone();
        *entity.common_mut() = codec::entities::EntityCommon::default();
        let mut block = Value::Null;
        match &mut entity {
            EntityType::LwPolyline(polyline) => {
                for vertex in &mut polyline.vertices {
                    vertex.vertex_id = 0;
                }
            }
            EntityType::MLine(mline) => mline.style_handle = None,
            EntityType::Hatch(hatch) => {
                // DXF carries the pattern name and lines, not its description.
                hatch.pattern.description.clear();
                for path in &mut hatch.paths {
                    path.boundary_handles.clear();
                }
            }
            EntityType::Insert(insert) => {
                block = json!(document.entities_in_block(&insert.block_name)
                    .filter(|entity| !matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_)))
                    .map(|entity| json!({"layer":entity.common().layer,"geometry":changed_geometry(document, entity)}))
                    .collect::<Vec<_>>());
                for attribute in &mut insert.attributes {
                    let layer = attribute.common.layer.clone();
                    attribute.common = codec::entities::EntityCommon::default();
                    attribute.common.layer = layer;
                    // A handle, like the ones `common` holds: the DXF reader does not
                    // link an attribute to its ATTDEF.
                    attribute.attdef_handle = Handle::NULL;
                }
                insert.seqend_handle = None;
                insert.view_rep_handle = None;
            }
            _ => {}
        }
        json!({"entity":entity,"block":block})
    }

    fn changed_content(document: &CadDocument) -> Vec<Value> {
        document.model_space_entities().filter_map(|entity| {
            let record = StructRecord::from_xdata(&entity.common().extended_data).unwrap()?;
            let record = match record {
                StructRecord::Object(_) => json!({"object":record.encode().unwrap()}),
                StructRecord::Piece { part, parent } => {
                    let parent = document.get_entity(parent).expect("a piece has its own object");
                    json!({"part":format!("{part:?}"),"parent":changed_geometry(document, parent),
                        "parent_record":StructRecord::from_xdata(&parent.common().extended_data).unwrap().unwrap().encode().unwrap()})
                }
            };
            Some(json!({"record":record,"layer":entity.common().layer,"geometry":changed_geometry(document, entity)}))
        }).collect()
    }

    fn changed_same(actual: &Value, expected: &Value) -> bool {
        match (actual, expected) {
            // The geometry-comparison tolerance used by follow_tests.rs.
            (Value::Number(actual), Value::Number(expected)) => {
                (actual.as_f64().unwrap() - expected.as_f64().unwrap()).abs() < 1.0e-9
            }
            (Value::Array(actual), Value::Array(expected)) => {
                actual.len() == expected.len()
                    && actual
                        .iter()
                        .zip(expected)
                        .all(|(actual, expected)| changed_same(actual, expected))
            }
            (Value::Object(actual), Value::Object(expected)) => {
                actual.len() == expected.len()
                    && actual.iter().all(|(key, actual)| {
                        expected
                            .get(key)
                            .is_some_and(|expected| changed_same(actual, expected))
                    })
            }
            _ => actual == expected,
        }
    }

    fn changed_assert_content(actual: &CadDocument, expected: &CadDocument) {
        let mut actual = changed_content(actual);
        let expected = changed_content(expected);
        assert_eq!(actual.len(), expected.len(), "structural entity count");
        for expected in expected {
            let index = actual
                .iter()
                .position(|actual| changed_same(actual, &expected))
                .unwrap_or_else(|| {
                    panic!("missing structural content: {expected}; actual: {actual:?}")
                });
            actual.remove(index);
        }
    }

    /// A drawing with a column and a wall, both in the Continuous state: the column hatch is in
    /// the block definition of the column and the wall hatch is a piece of the wall.
    fn style_frame(folder: &Folder) -> PathBuf {
        let mut app = oracle(&empty(folder, 6));
        changed_draw(&mut app, "COLUMN", &[[0.0, 0.0, 0.0]]);
        changed_draw(&mut app, "WALL", &[[0.0, 5.0, 0.0], [5.0, 5.0, 0.0]]);
        save(app.document().unwrap(), folder, "styled.dxf")
    }

    #[test]
    fn a_colour_row_commits_its_layer_and_the_style_record_and_the_next_step_neither() {
        let _calls = calls();
        let folder = Folder::new("style-colour");
        let path = style_frame(&folder);
        let started = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(started["status"], "waiting_input", "{started}");
        let reply = control("StyleColour", "3");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let commit = &reply["commit"];
        // One layer changed, the layer of the column, and nothing else of the drawing did: the
        // record and the layer colour travel in the JSON, with no drawing file.
        assert_eq!(commit["layers"], json!([{"name":"STR COL","aci":3}]), "{reply}");
        for key in ["added", "modified", "removed", "blocks"] {
            assert_eq!(commit[key], json!([]), "{key}: {reply}");
        }
        assert_eq!(commit["dxf"], Value::Null);
        // The style record travels whole, and tells the plugin to keep the floor height it holds.
        assert_eq!(commit["xrecords"].as_array().unwrap().len(), 1, "{reply}");
        let record = &commit["xrecords"][0];
        assert_eq!(record["name"], "TYREX_STRUCTURAL_STYLE");
        assert_eq!(record["keep"], json!([40]));
        let entries = record["entries"].as_array().unwrap();
        assert!(!entries.is_empty(), "{record}");
        for entry in entries {
            assert!(
                matches!(entry["code"].as_i64(), Some(1 | 2)) && entry["s"].is_string(),
                "{entry}"
            );
        }
        assert_eq!(
            split_style(&reply["panel"]).1[0],
            style_row("StyleColour", "Layer colour", "3")
        );
        // A true colour, on the layer of the hatch.
        let reply = control("StyleHatchColour", "10,20,30");
        assert_eq!(
            reply["commit"]["layers"],
            json!([{"name":"STR COL HATCH","rgb":[10, 20, 30]}]),
            "{reply}"
        );
        assert_eq!(
            split_style(&reply["panel"]).1[1],
            style_row("StyleHatchColour", "Hatch colour", "10,20,30")
        );
        // The same colour again changes nothing: the step carries no commit at all.
        let reply = control("StyleHatchColour", "10,20,30");
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["commit"], Value::Null, "{reply}");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn pattern_scale_and_angle_rows_restyle_the_hatches_as_the_styles_group_does() {
        let _calls = calls();
        let _restore = Restore("COLUMN", "State", "Continuous");
        let folder = Folder::new("style-hatch");
        let path = style_frame(&folder);
        let mut expected = oracle(&path);
        let mut actual = load(&path);
        assert_eq!(begin(&path, &folder, "COLUMN", &[])["status"], "waiting_input");
        for (field, value) in [
            ("StylePattern", "ANSI32"),
            ("StyleScale", "2.5"),
            ("StyleAngle", "45"),
        ] {
            let reply = control(field, value);
            assert_eq!(reply["status"], "waiting_input", "{field}: {reply}");
            let commit = &reply["commit"];
            // The column hatch is in one block definition, the wall hatch is a changed piece.
            assert_eq!(commit["blocks"].as_array().unwrap().len(), 1, "{field}: {reply}");
            assert!(!commit["modified"].as_array().unwrap().is_empty(), "{field}: {reply}");
            assert_eq!(commit["xrecords"].as_array().unwrap().len(), 1, "{field}: {reply}");
            changed_apply(&reply, &mut actual);
        }
        // The same number typed another way changes nothing: no commit, no block redefined.
        for (field, value) in [("StyleScale", "2.50"), ("StyleAngle", "45.0"), ("StylePattern", "ANSI32")] {
            let reply = control(field, value);
            assert_eq!(reply["status"], "waiting_input", "{field} {value}: {reply}");
            assert_eq!(reply["commit"], Value::Null, "{field} {value}: {reply}");
        }
        // The Styles group of the host, given the same look, leaves the same drawing.
        expected
            .structure_set_hatch(
                ecad::structural::style::HatchKind::ColumnContinuous,
                "ANSI32".to_owned(),
                Some(2.5),
                Some(45.0),
            )
            .unwrap();
        changed_assert_content(&actual, expected.document().unwrap());
        // The rows show the look of the Continuous state, and the other states keep theirs.
        let reply = control("State", "Continuous");
        let style = split_style(&reply["panel"]).1;
        assert_pattern_row(&style[2], "ANSI32");
        assert_eq!(style[3], style_row("StyleScale", "Hatch scale", "2.5"));
        assert_eq!(style[4], style_row("StyleAngle", "Hatch angle (\u{b0})", "45"));
        let reply = control("State", "Stopped");
        assert_eq!(reply["commit"], Value::Null, "{reply}");
        let style = split_style(&reply["panel"]).1;
        assert_pattern_row(&style[2], "ANSI37");
        assert_eq!(style[3], style_row("StyleScale", "Hatch scale", "1"));
        assert_eq!(style[4], style_row("StyleAngle", "Hatch angle (\u{b0})", "0"));
        // SOLID has no scale and no angle: the Planted state shows only its colours and pattern.
        let reply = control("State", "Planted");
        let style = split_style(&reply["panel"]).1;
        assert_eq!(style.len(), 3, "{style:?}");
        assert_pattern_row(&style[2], "SOLID");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn a_refused_style_row_says_why_and_leaves_the_drawing_and_the_tool_alone() {
        let _calls = calls();
        let folder = Folder::new("style-refused");
        let mut document = load(&style_frame(&folder));
        document.layers.get_mut("STR COL HATCH").unwrap().lock();
        let locked = save(&document, &folder, "locked.dxf");
        assert_eq!(begin(&locked, &folder, "COLUMN", &[])["status"], "waiting_input");
        for (field, value, error) in [
            ("StyleColour", "256", "not a layer colour"),
            ("StyleColour", "red", "not a layer colour"),
            ("StyleHatchColour", "1,2", "not a layer colour"),
            ("StylePattern", "NOPE", "NOPE"),
            ("StyleScale", "abc", "not a number"),
            ("StyleScale", "0", "greater than zero"),
            ("StyleScale", "-1.5", "greater than zero"),
            ("StyleColour", "0", "not a layer colour"),
            ("StyleColour", "-3", "not a layer colour"),
            ("StyleAngle", "inf", "not a number"),
            ("StyleAngle", "400", "not from 0 up to 360"),
            ("StyleAngle", "-45", "not from 0 up to 360"),
            ("StylePattern", "ANSI32", "locked"),
        ] {
            let reply = control(field, value);
            // A refusal is a line of the history: the tool is still waiting and nothing changed.
            assert_eq!(reply["status"], "waiting_input", "{field} {value}: {reply}");
            assert_eq!(reply["commit"], Value::Null, "{field} {value}: {reply}");
            assert_eq!(reply["command"]["name"], "COLUMN", "{field} {value}: {reply}");
            let line = reply["lines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|line| line["kind"] == "Error")
                .unwrap_or_else(|| panic!("{field} {value} has an Error line: {reply}"));
            assert!(
                line["text"].as_str().unwrap().contains(error),
                "{field} {value}: {line}"
            );
        }
        let ended = input(json!({"kind":"cancel"}));
        assert!(ended["command"].is_null(), "{ended}");
        take(crate::sb_acad_session_end());
    }

    /// The palette shows the reason of a refused edit (no ABI member is needed): a refused size of a tool is an
    /// Error line of the reply with no commit and the tool still waiting, and a choice the panel lacks is a
    /// failed reply that carries the reason in `error`.
    #[test]
    fn a_refused_size_or_choice_in_a_tool_gives_the_palette_its_reason() {
        let _calls = calls();
        let folder = Folder::new("size-refused");
        let path = empty(&folder, 6);
        assert_eq!(begin(&path, &folder, "COLUMN", &[])["status"], "waiting_input");
        for (field, value) in [("Width", "abc"), ("Depth", "xyz"), ("Angle", "north")] {
            let reply = control(field, value);
            assert_eq!(reply["status"], "waiting_input", "{field} {value}: {reply}");
            assert_eq!(reply["commit"], Value::Null, "{field} {value}: {reply}");
            assert_eq!(reply["command"]["name"], "COLUMN", "{field} {value}: {reply}");
            let line = reply["lines"]
                .as_array()
                .unwrap()
                .iter()
                .find(|line| line["kind"] == "Error")
                .unwrap_or_else(|| panic!("{field} {value} has an Error line: {reply}"));
            assert!(
                !line["text"].as_str().unwrap().trim().is_empty(),
                "{field} {value}: {line}"
            );
        }
        let reply = control("State", "Bogus");
        assert_eq!(reply["status"], "failed", "{reply}");
        assert_eq!(reply["error"], "Bogus is not a State choice");
        let ended = input(json!({"kind":"cancel"}));
        assert!(ended["command"].is_null(), "{ended}");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn session_errors_are_json_and_cancel_has_no_commit() {
        let _calls = calls();
        let folder = Folder::new("errors");
        let reply = input(json!({"kind":"enter"}));
        assert_eq!(reply["status"], "failed");
        assert_eq!(reply["error"], "no session");
        assert_eq!(
            take(crate::sb_acad_session_preview(5.0, 5.0, 0.0)),
            json!({"polylines":[]})
        );
        assert_eq!(
            begin(&folder.0.join("missing.dxf"), &folder, "COLUMN", &[])["status"],
            "failed"
        );
        let path = empty(&folder, 6);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        assert_eq!(input_text("{")["status"], "failed");
        assert_eq!(input(json!({"kind":"unknown"}))["status"], "failed");
        let reply = input(json!({"kind":"cancel"}));
        assert_ne!(reply["status"], "waiting_input");
        assert!(reply["commit"].is_null());
        assert_eq!(
            take(crate::sb_acad_session_preview(5.0, 5.0, 0.0)),
            json!({"polylines":[]})
        );
    }

    /// A drawing whose catalogue holds one column type and one beam type.
    fn catalogue_marks() -> ecad::structural::marks::Marks {
        use ecad::structural::marks::{MarkKey, Marks};
        let mut marks = Marks::default();
        for kind in [
            StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Continuous,
                rebar: None,
            },
            StructKind::Beam {
                width_cm: 25.0,
                depth_cm: 60.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            },
        ] {
            marks.mark_for(MarkKey::of(&kind).unwrap()).unwrap();
        }
        marks
    }

    /// A session over `document`'s catalogue-free state, for the commit of whatever
    /// `app` holds next.
    fn plain_session(folder: &Folder, app: &Headless) -> Session {
        Session {
            snapshot: Vec::new(),
            work_dir: folder.0.clone(),
            history: app.history_len(),
            serial: 1,
            commits: 0,
            commit_files: Vec::new(),
            command_waiting: false,
            converted: BTreeSet::new(),
            converted_blocks: BTreeSet::new(),
        }
    }

    #[test]
    fn a_catalogue_only_change_is_a_commit_with_xrecords_and_the_next_unchanged_commit_has_none() {
        let folder = Folder::new("marks-only");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let before = Image::capture(Some(&document));
        assert!(before.marks.is_none());
        let marks = catalogue_marks();
        ecad::structural::marks::write(&mut document, &marks).unwrap();
        let path = save(&document, &folder, "marks.dxf");
        let mut app = oracle(&path);
        let mut session = plain_session(&folder, &app);
        let state = protocol(&mut app, json!({"op":"state"}));
        let reply = session.reply(&mut app, state, before).unwrap();
        let commit = &reply["commit"];
        // No entity changed, so no drawing file: the record travels in the JSON.
        for key in ["added", "modified", "removed", "blocks"] {
            assert_eq!(commit[key], json!([]), "{key}");
        }
        assert_eq!(commit["dxf"], Value::Null);
        assert_eq!(commit["xrecords"], json!([marks.xrecord_json().unwrap()]));
        assert_eq!(commit["xrecords"][0]["name"], "TYREX_STRUCTURAL_MARKS");
        let entries = commit["xrecords"][0]["entries"].as_array().unwrap();
        assert_eq!(entries[0], json!({"code": 70, "i16": 1}));
        assert_eq!(entries[1], json!({"code": 71, "i16": 0}));
        assert_eq!(
            entries[2],
            json!({"code": 1, "s": r#"{"p":"C","a":300,"b":600,"u":0,"n":1}"#})
        );
        assert_eq!(
            entries[3],
            json!({"code": 1, "s": r#"{"p":"B","a":250,"b":600,"u":0,"n":1}"#})
        );
        assert_eq!(session.commits, 1);
        // The next step changes nothing: no commit, and so no xrecords either.
        let before = Image::capture(app.document());
        let state = protocol(&mut app, json!({"op":"state"}));
        let reply = session.reply(&mut app, state, before).unwrap();
        assert_eq!(reply["commit"], Value::Null);
    }

    #[test]
    fn a_step_that_leaves_the_catalogue_alone_carries_no_xrecords() {
        let _calls = calls();
        let folder = Folder::new("marks-kept");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        ecad::structural::marks::write(&mut document, &catalogue_marks()).unwrap();
        let path = save(&document, &folder, "kept.dxf");
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        assert_eq!(placed["commit"]["added"].as_array().unwrap().len(), 1);
        assert!(placed["commit"].get("xrecords").is_none(), "{placed}");
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn a_catalogue_change_beside_an_entity_change_carries_both() {
        let folder = Folder::new("marks-and-entity");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let line = document
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 0.0, 0.0),
            )))
            .unwrap();
        let before = Image::capture(Some(&document));
        let Some(EntityType::Line(entity)) = document.get_entity_mut(line) else {
            panic!("the line is there");
        };
        entity.end = Vector3::new(6.0, 0.0, 0.0);
        let marks = catalogue_marks();
        ecad::structural::marks::write(&mut document, &marks).unwrap();
        let path = save(&document, &folder, "both.dxf");
        let mut app = oracle(&path);
        let mut session = plain_session(&folder, &app);
        let state = protocol(&mut app, json!({"op":"state"}));
        let reply = session.reply(&mut app, state, before).unwrap();
        let commit = &reply["commit"];
        assert_eq!(commit["modified"], json!([format!("{:X}", line.value())]));
        assert!(commit["dxf"].is_string(), "{commit}");
        assert_eq!(commit["xrecords"], json!([marks.xrecord_json().unwrap()]));
    }

    #[test]
    fn strnumber_through_the_session_asks_its_questions_and_commits_the_catalogue_alone() {
        let _calls = calls();
        let folder = Folder::new("strnumber");
        let path = empty(&folder, 6);
        let mut app = oracle(&path);
        draw_column(&mut app, [5.0, 5.0, 0.0]);
        let mut document = app.document().unwrap().clone();
        for (index, (width, depth)) in [(25.0, 60.0), (20.0, 50.0)].into_iter().enumerate() {
            let y = 10.0 + 2.0 * index as f64;
            let line = document
                .add_entity(EntityType::Line(Line::from_points(
                    Vector3::new(0.0, y, 0.0),
                    Vector3::new(5.0, y, 0.0),
                )))
                .unwrap();
            StructRecord::Object(StructKind::Beam {
                width_cm: width,
                depth_cm: depth,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            })
            .write(&mut document, line)
            .unwrap();
        }
        let path = save(&document, &folder, "numbered.dxf");
        let reply = begin(&path, &folder, "STRNUMBER", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Renumber [Columns/Beams/Walls/All] <All>:"
        );
        let keywords: Vec<&str> = reply["command"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["keyword"].as_str().unwrap())
            .collect();
        assert_eq!(keywords, ["COLUMNS", "BEAMS", "WALLS", "ALL"]);
        assert_eq!(reply["commit"], Value::Null);
        let reply = input(json!({"kind":"token","text":"ALL"}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Order [Ascending/Descending] <Ascending>:"
        );
        assert_eq!(reply["commit"], Value::Null);
        let reply = input(json!({"kind":"enter"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        for key in ["added", "modified", "removed", "blocks"] {
            assert_eq!(commit[key], json!([]), "{key}: {reply}");
        }
        assert_eq!(commit["dxf"], Value::Null);
        // Exactly what the core computes for the saved drawing, written once.
        let expected = ecad::structural::marks::renumber(
            &load(&path),
            ecad::structural::marks::Scope::All,
            ecad::structural::marks::Order::Ascending,
        )
        .unwrap();
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        let entries = commit["xrecords"][0]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), 2 + 3, "{commit}");
        assert_eq!(
            entries[3],
            json!({"code": 1, "s": r#"{"p":"B","a":200,"b":500,"u":0,"n":1}"#})
        );
        assert_eq!(
            entries[4],
            json!({"code": 1, "s": r#"{"p":"B","a":250,"b":600,"u":0,"n":2}"#})
        );
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn strnumber_on_a_drawing_with_an_unreadable_catalogue_is_refused_and_commits_nothing() {
        let _calls = calls();
        let folder = Folder::new("strnumber-damaged");
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        ecad::structural::marks::write(&mut document, &catalogue_marks()).unwrap();
        let owner = document
            .objects
            .iter()
            .find_map(|(handle, object)| match object {
                codec::objects::ObjectType::Layout(layout)
                    if layout.name.eq_ignore_ascii_case("Model") =>
                {
                    Some(*handle)
                }
                _ => None,
            })
            .unwrap();
        document
            .xrecord_mut(owner, ecad::structural::marks::MARKS_RECORD)
            .unwrap()
            .entries = vec![codec::objects::XRecordEntry::int16(70, 9)];
        let path = save(&document, &folder, "damaged.dxf");
        assert_eq!(
            begin(&path, &folder, "STRNUMBER", &[])["status"],
            "waiting_input"
        );
        input(json!({"kind":"enter"}));
        let reply = input(json!({"kind":"enter"}));
        assert_eq!(reply["commit"], Value::Null, "{reply}");
        let text = reply["lines"].to_string();
        assert!(
            text.contains("The mark catalogue stored in this drawing cannot be read"),
            "{reply}"
        );
        take(crate::sb_acad_session_end());
    }

    // ----- AC3-C part 2: element labels through the session -----

    /// The 30x60 continuous column type, the section COLUMN draws by default.
    fn default_column_type() -> ecad::structural::marks::MarkKey {
        ecad::structural::marks::MarkKey::of(&StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
        .unwrap()
    }

    /// A metre drawing holding only the catalogue `marks`.
    fn drawing_with_catalogue(folder: &Folder, marks: &ecad::structural::marks::Marks) -> PathBuf {
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        ecad::structural::marks::write(&mut document, marks).unwrap();
        save(&document, folder, "catalogue.dxf")
    }

    /// The labels (Text pieces of a column, beam or wall) of `document`: handle, element, text.
    fn labels_in(document: &CadDocument) -> Vec<(Handle, Handle, codec::entities::Text)> {
        document
            .model_space_entities()
            .filter_map(|entity| {
                let EntityType::Text(text) = entity else {
                    return None;
                };
                match StructRecord::from_xdata(&entity.common().extended_data) {
                    Ok(Some(StructRecord::Piece {
                        part:
                            ecad::structural::PieceKind::ColumnMark
                            | ecad::structural::PieceKind::BeamMark
                            | ecad::structural::PieceKind::WallMark,
                        parent,
                    })) => Some((entity.common().handle, parent, text.clone())),
                    _ => None,
                }
            })
            .collect()
    }

    #[test]
    fn a_column_of_a_new_type_commits_its_number_and_no_label_while_the_switch_is_off() {
        let _calls = calls();
        let folder = Folder::new("label-switch-off");
        let path = empty(&folder, 6);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        let commit = &placed["commit"];
        assert_eq!(commit["added"].as_array().unwrap().len(), 1, "{placed}");
        let mut expected = ecad::structural::marks::Marks::default();
        expected.mark_for(default_column_type()).unwrap();
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        assert!(labels_in(&committed).is_empty());
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn a_column_drawn_with_the_beam_switch_on_commits_no_label() {
        let _calls = calls();
        let folder = Folder::new("label-switch-on");
        let mut marks = catalogue_marks();
        marks.set_labels_on(true);
        let path = drawing_with_catalogue(&folder, &marks);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        let commit = &placed["commit"];
        // The column alone: the switch is the beams' and a column is labelled by selecting it,
        // and the type already had its number, so the catalogue is not written again.
        assert_eq!(commit["added"].as_array().unwrap().len(), 1, "{placed}");
        assert!(commit.get("xrecords").is_none(), "{placed}");
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        assert!(labels_in(&committed).is_empty());
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn a_column_of_a_new_type_drawn_with_the_beam_switch_on_commits_its_number_and_no_label() {
        let _calls = calls();
        let folder = Folder::new("label-new-type");
        let mut marks = ecad::structural::marks::Marks::default();
        marks.set_labels_on(true);
        let path = drawing_with_catalogue(&folder, &marks);
        assert_eq!(
            begin(&path, &folder, "COLUMN", &[])["status"],
            "waiting_input"
        );
        let placed = input(json!({"kind":"point","point":[5,5,0]}));
        let commit = &placed["commit"];
        assert_eq!(commit["added"].as_array().unwrap().len(), 1, "{placed}");
        let mut expected = ecad::structural::marks::Marks::default();
        expected.mark_for(default_column_type()).unwrap();
        expected.set_labels_on(true);
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        assert!(labels_in(&committed).is_empty());
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn strlabels_on_through_the_session_with_nothing_selected_commits_the_switch_and_no_column_label() {
        let _calls = calls();
        let folder = Folder::new("strlabels-on");
        let mut app = oracle(&empty(&folder, 6));
        draw_column(&mut app, [5.0, 5.0, 0.0]);
        let path = save(app.document().unwrap(), &folder, "drawn.dxf");
        let reply = begin(&path, &folder, "STRLABELS", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Labels [On/Off/Units/Select] <Off>:"
        );
        assert_eq!(reply["commit"], Value::Null);
        let reply = input(json!({"kind":"token","text":"ON"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        // The switch is the beams': a drawing with a column and no beam gets no label.
        assert_eq!(commit["added"], json!([]), "{reply}");
        let mut expected = ecad::structural::marks::Marks::default();
        expected.mark_for(default_column_type()).unwrap();
        expected.set_labels_on(true);
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        // Only the catalogue changed: no entity is written, so the commit carries no drawing.
        assert_eq!(commit["modified"], json!([]), "{reply}");
        assert_eq!(commit["removed"], json!([]), "{reply}");
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn strlabels_on_over_a_selected_column_commits_its_label_and_not_the_switch() {
        let _calls = calls();
        let folder = Folder::new("strlabels-selected");
        let mut app = oracle(&empty(&folder, 6));
        let column = draw_column(&mut app, [5.0, 5.0, 0.0]);
        let other = draw_column(&mut app, [10.0, 5.0, 0.0]);
        let path = save(app.document().unwrap(), &folder, "drawn.dxf");
        let reply = begin(&path, &folder, "STRLABELS", &[format!("{column:X}")]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Labels of 1 selected object [On/Off/Units/Select] <On>:"
        );
        let reply = input(json!({"kind":"token","text":"ON"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        // The selected column's label alone: the other column has none, the beams' switch
        // stays off and the catalogue is as the drawing had it.
        assert_eq!(commit["added"].as_array().unwrap().len(), 1, "{reply}");
        assert!(commit.get("xrecords").is_none(), "{reply}");
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        let labels = labels_in(&committed);
        assert_eq!(labels.len(), 1);
        let (label, parent, text) = &labels[0];
        assert_eq!(parent.value(), column);
        assert_ne!(parent.value(), other);
        assert_eq!(text.value, "C1 (300X600)");
        assert_eq!(text.common.layer, "STR COL LABEL");
        // The label stands at the column's upper right corner plus 5 cm.
        assert!((text.insertion_point.x - 5.20).abs() < 1e-9, "{text:?}");
        assert!((text.insertion_point.y - 5.35).abs() < 1e-9, "{text:?}");
        assert_eq!(
            commit["links"][format!("{:X}", label.value())],
            json!([format!("{column:X}")])
        );
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn strlabels_off_through_the_session_over_the_selected_column_removes_its_label_alone() {
        let _calls = calls();
        let folder = Folder::new("strlabels-off");
        let (path, column, label) = labelled_frame(&folder);
        let reply = begin(
            &path,
            &folder,
            "STRLABELS",
            &[format!("{:X}", column.value())],
        );
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        // Every selected object is labelled, so Enter would take the labels off.
        assert_eq!(
            reply["command"]["prompt"],
            "Labels of 1 selected object [On/Off/Units/Select] <Off>:"
        );
        let reply = input(json!({"kind":"token","text":"OFF"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        assert_eq!(commit["added"], json!([]), "{reply}");
        assert_eq!(handles(commit, "removed").unwrap(), vec![label.value()]);
        // The numbers and the switch are as they were.
        assert!(commit.get("xrecords").is_none(), "{reply}");
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn strlabels_on_through_the_session_with_nothing_selected_leaves_a_columns_label_as_it_is() {
        let _calls = calls();
        let folder = Folder::new("strlabels-on-keeps");
        let (path, _, _) = labelled_frame(&folder);
        let reply = begin(&path, &folder, "STRLABELS", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Labels [On/Off/Units/Select] <Off>:"
        );
        let reply = input(json!({"kind":"token","text":"ON"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        // Only the switch is committed: the labelled column's label is current, so it is neither
        // rewritten nor erased, and the others get none.
        assert_eq!(commit["added"], json!([]), "{reply}");
        assert_eq!(commit["removed"], json!([]), "{reply}");
        assert_eq!(commit["modified"], json!([]), "{reply}");
        let mut expected = ecad::structural::marks::Marks::default();
        expected.mark_for(default_column_type()).unwrap();
        expected.set_labels_on(true);
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    #[test]
    fn strlabels_units_through_the_session_rewrites_the_labels_and_commits_code_72() {
        use ecad::structural::marks::{LabelUnit, MarkKey, Marks};
        let _calls = calls();
        let folder = Folder::new("strlabels-units");
        let mut marks = Marks::default();
        marks.set_labels_on(true);
        let mut app = oracle(&drawing_with_catalogue(&folder, &marks));
        let beam = changed_draw(&mut app, "BEAM", &[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]]);
        let path = save(app.document().unwrap(), &folder, "before.dxf");
        let made = labels_in(app.document().unwrap());
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].1, beam);
        assert_eq!(made[0].2.value, "B1 (300X700)");
        let label = made[0].0;
        let key = MarkKey::of(&StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .unwrap();

        let reply = begin(&path, &folder, "STRLABELS", &[]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(
            reply["command"]["prompt"],
            "Labels [On/Off/Units/Select] <On>:"
        );
        let keywords: Vec<&str> = reply["command"]["options"]
            .as_array()
            .unwrap()
            .iter()
            .map(|option| option["keyword"].as_str().unwrap())
            .collect();
        assert_eq!(keywords, ["ON", "OFF", "UNITS", "SELECT"]);
        let reply = input(json!({"kind":"token","text":"UNITS"}));
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        assert_eq!(reply["command"]["prompt"], "Label units [mm/cm/m] <mm>:");
        assert_eq!(reply["commit"], Value::Null);
        let reply = input(json!({"kind":"token","text":"CM"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        // Only the label's text changed: it is modified, nothing is added or removed.
        assert_eq!(commit["added"], json!([]), "{reply}");
        assert_eq!(commit["removed"], json!([]), "{reply}");
        assert_eq!(handles(commit, "modified").unwrap(), vec![label.value()]);
        let mut expected = Marks::default();
        expected.set_labels_on(true);
        expected.mark_for(key).unwrap();
        expected.set_label_unit(LabelUnit::Centimetres);
        assert_eq!(commit["xrecords"], json!([expected.xrecord_json().unwrap()]));
        assert_eq!(
            commit["xrecords"][0]["entries"][2],
            json!({"code": 72, "i16": 1})
        );
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        let labels = labels_in(&committed);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].2.value, "B1 (30X70)");
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    /// A drawing with one column that STRLABELS On over it labelled; the beam switch stays off.
    fn labelled_frame(folder: &Folder) -> (PathBuf, Handle, Handle) {
        let mut app = oracle(&empty(folder, 6));
        let column = changed_draw(&mut app, "COLUMN", &[[0.0, 0.0, 0.0]]);
        changed_edit(
            &mut app,
            column,
            "STRLABELS",
            &[json!({"kind":"token","text":"ON"})],
        );
        let path = save(app.document().unwrap(), folder, "before.dxf");
        let made = labels_in(app.document().unwrap());
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].1, column);
        (path, column, made[0].0)
    }

    #[test]
    fn changed_a_pasted_column_alone_gets_no_label_and_the_labelled_original_keeps_its_own() {
        let _calls = calls();
        let folder = Folder::new("changed-paste-label");
        let (path, column, label) = labelled_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "COPY",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                json!({"kind":"enter"}),
            ],
        );
        // What AutoCAD's paste adds: the column alone, with no label.
        let mut after = before.clone();
        let copy = after.allocate_handle();
        let mut entity = before.get_entity(column).unwrap().clone();
        entity.translate(Vector3::new(5.0, 3.0, 0.0));
        entity.common_mut().handle = copy;
        after.add_entity(entity).unwrap();
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[copy], &[], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        changed_apply(&reply, &mut after);
        // A label is the engineer's choice for each object: the copy has none, the original keeps its.
        let labels = labels_in(&after);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].0, label);
        assert_eq!(labels[0].1, column);
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_a_pasted_column_with_its_label_gets_a_label_of_its_own() {
        let _calls = calls();
        let folder = Folder::new("changed-paste-with-label");
        let (path, column, label) = labelled_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit_handles(
            &mut expected,
            &[column, label],
            "COPY",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,3,0],"space":"wcs"}),
                json!({"kind":"enter"}),
            ],
        );
        // What AutoCAD's paste adds when the label was picked with the column.
        let mut after = before.clone();
        let copy = after.allocate_handle();
        let label_copy = after.allocate_handle();
        let mut added = Vec::new();
        for (handle, new) in [(column, copy), (label, label_copy)] {
            let mut entity = before.get_entity(handle).unwrap().clone();
            entity.translate(Vector3::new(5.0, 3.0, 0.0));
            entity.common_mut().handle = new;
            if let Some(StructRecord::Piece { part, .. }) =
                StructRecord::from_xdata(&entity.common().extended_data).unwrap()
            {
                StructRecord::Piece { part, parent: copy }
                    .write_xdata(&mut entity.common_mut().extended_data)
                    .unwrap();
            }
            added.push(after.add_entity(entity).unwrap());
        }
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &added, &[], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        changed_apply(&reply, &mut after);
        let labels = labels_in(&after);
        assert_eq!(labels.len(), 2);
        let (_, _, text) = labels
            .iter()
            .find(|(_, parent, _)| *parent == copy)
            .expect("the pasted column has its label");
        assert_eq!(text.value, "C1 (300X600)");
        assert!((text.insertion_point.x - 5.20).abs() < 1e-9, "{text:?}");
        assert!((text.insertion_point.y - 3.35).abs() < 1e-9, "{text:?}");
        assert!(labels.iter().any(|(_, parent, _)| *parent == column));
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_moving_a_column_alone_moves_its_label_and_keeps_its_handle() {
        let _calls = calls();
        let folder = Folder::new("changed-move-label");
        let (path, column, label) = labelled_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            column,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,0,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(column)
            .unwrap()
            .translate(Vector3::new(5.0, 0.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[column], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(handles(&reply["commit"], "modified")
            .unwrap()
            .contains(&label.value()));
        changed_apply(&reply, &mut after);
        let labels = labels_in(&after);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].0, label);
        assert!((labels[0].2.insertion_point.x - 5.20).abs() < 1e-9);
        changed_assert_content(&after, expected.document().unwrap());
    }

    #[test]
    fn changed_erasing_a_column_removes_its_label() {
        let _calls = calls();
        let folder = Folder::new("changed-erase-label");
        let (path, column, label) = labelled_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(&mut expected, column, "ERASE", &[]);
        let mut after = before.clone();
        after.remove_entity(column).unwrap();
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[], &[column], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        assert_eq!(
            handles(&reply["commit"], "removed").unwrap(),
            vec![label.value()]
        );
        changed_apply(&reply, &mut after);
        assert!(labels_in(&after).is_empty());
        changed_assert_content(&after, expected.document().unwrap());
    }

    // ----- Walls: the mark and the thickness, on the right of the reading direction -----

    #[test]
    fn a_wall_drawn_with_the_beam_switch_on_commits_its_number_and_no_label() {
        use ecad::structural::marks::{MarkKey, Marks};
        let _calls = calls();
        let folder = Folder::new("label-wall");
        let mut marks = Marks::default();
        marks.set_labels_on(true);
        let path = drawing_with_catalogue(&folder, &marks);
        assert_eq!(
            begin(&path, &folder, "WALL", &[])["status"],
            "waiting_input"
        );
        for point in [[0, 0, 0], [6, 0, 0]] {
            let reply = input(json!({"kind":"point","point":point}));
            assert_ne!(reply["status"], "failed", "{reply}");
        }
        // The run ends on the first Enter, the tool on the second; the commit comes with one of them.
        let mut commit = Value::Null;
        for _ in 0..2 {
            let reply = input(json!({"kind":"enter"}));
            assert_ne!(reply["status"], "failed", "{reply}");
            if !reply["commit"].is_null() {
                commit = reply["commit"].clone();
            }
            if reply["command"].is_null() {
                break;
            }
        }
        assert!(!commit.is_null(), "the wall was committed");
        // The switch is the beams': the wall has no label until it is selected and labelled.
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        assert!(labels_in(&committed).is_empty(), "{commit}");
        let mut expected = Marks::default();
        expected.set_labels_on(true);
        expected
            .mark_for(
                MarkKey::of(&StructKind::Wall {
                    thickness_cm: 25.0,
                    state: ColumnState::Continuous,
                })
                .unwrap(),
            )
            .unwrap();
        assert_eq!(
            commit["xrecords"],
            json!([expected.xrecord_json().unwrap()])
        );
        take(crate::sb_acad_session_end());
    }

    #[test]
    fn strlabels_on_over_a_selected_wall_commits_its_label_on_its_right() {
        let _calls = calls();
        let folder = Folder::new("strlabels-wall");
        let mut app = oracle(&empty(&folder, 6));
        let wall = changed_draw(&mut app, "WALL", &[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]]);
        let path = save(app.document().unwrap(), &folder, "drawn.dxf");
        let reply = begin(&path, &folder, "STRLABELS", &[format!("{:X}", wall.value())]);
        assert_eq!(reply["status"], "waiting_input", "{reply}");
        let reply = input(json!({"kind":"token","text":"ON"}));
        assert_eq!(reply["status"], "completed", "{reply}");
        let commit = &reply["commit"];
        assert_eq!(commit["added"].as_array().unwrap().len(), 1, "{reply}");
        let committed = load_unconverted(Path::new(commit["dxf"].as_str().unwrap()));
        let labels = labels_in(&committed);
        assert_eq!(labels.len(), 1, "{commit}");
        let (label, parent, text) = &labels[0];
        assert_eq!(*parent, wall);
        assert_eq!(text.value, "W1 (250)");
        assert_eq!(text.common.layer, "STR WALL LABEL");
        assert_eq!(text.style, "Beam Mark Text EN");
        assert!((text.height - 0.25).abs() < 1e-9);
        // Below a wall read left to right: half its 25 cm and 25 cm of text height.
        let anchor = text
            .alignment_point
            .expect("a middle-aligned text has its point");
        assert!((anchor.x - 3.0).abs() < 1e-9, "{text:?}");
        assert!((anchor.y + 0.375).abs() < 1e-9, "{text:?}");
        // Its link to the wall travels with the commit.
        assert_eq!(
            commit["links"][format!("{:X}", label.value())],
            json!([format!("{:X}", wall.value())])
        );
        assert_eq!(take(crate::sb_acad_session_end())["status"], "ended");
    }

    /// A drawing with one wall that STRLABELS On over it labelled; the beam switch stays off.
    fn labelled_wall_frame(folder: &Folder) -> (PathBuf, Handle, Handle) {
        let mut app = oracle(&empty(folder, 6));
        let wall = changed_draw(&mut app, "WALL", &[[0.0, 0.0, 0.0], [6.0, 0.0, 0.0]]);
        changed_edit(
            &mut app,
            wall,
            "STRLABELS",
            &[json!({"kind":"token","text":"ON"})],
        );
        let path = save(app.document().unwrap(), folder, "before.dxf");
        let made = labels_in(app.document().unwrap());
        assert_eq!(made.len(), 1);
        assert_eq!(made[0].1, wall);
        (path, wall, made[0].0)
    }

    #[test]
    fn changed_moving_a_wall_alone_moves_its_label_and_keeps_its_handle() {
        let _calls = calls();
        let folder = Folder::new("changed-move-wall-label");
        let (path, wall, label) = labelled_wall_frame(&folder);
        let before = load(&path);
        let mut expected = oracle(&path);
        changed_edit(
            &mut expected,
            wall,
            "MOVE",
            &[
                json!({"kind":"point","point":[0,0,0],"space":"wcs"}),
                json!({"kind":"point","point":[5,0,0],"space":"wcs"}),
            ],
        );
        let mut after = before.clone();
        after
            .get_entity_mut(wall)
            .unwrap()
            .translate(Vector3::new(5.0, 0.0, 0.0));
        let after_path = save(&after, &folder, "after.dxf");
        let reply = changed_call(
            &after_path,
            changed_request(&folder, &[], &[wall], &[], &before),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        // The wall's pieces are drawn again; its label is the same entity, rewritten in place.
        assert!(handles(&reply["commit"], "modified")
            .unwrap()
            .contains(&label.value()));
        changed_apply(&reply, &mut after);
        let labels = labels_in(&after);
        assert_eq!(labels.len(), 1);
        assert_eq!(labels[0].0, label);
        assert_eq!(labels[0].1, wall);
        assert_eq!(labels[0].2.value, "W1 (250)");
        let anchor = labels[0].2.alignment_point.unwrap();
        assert!((anchor.x - 8.0).abs() < 1e-9, "{:?}", labels[0].2);
        assert!((anchor.y + 0.375).abs() < 1e-9, "{:?}", labels[0].2);
        changed_assert_content(&after, expected.document().unwrap());
    }

    // ---- STRCOLREBAR: the `rebar` form of the property request ----

    fn rebar_bars_json() -> Value {
        json!({"bar":16,"tie":8,"nb":3,"nh":5,"held_b":[0,2],"held_h":[0,4],"s":150.0,"se":100.0,"ze":600.0})
    }

    fn rebar_call(path: &Path, folder: &Folder, picked: &[Handle], sets: Value) -> Value {
        match_request(
            path,
            json!({"work_dir":folder.0,
                "handles":picked.iter().map(|handle| format!("{:X}", handle.value())).collect::<Vec<_>>(),
                "rebar":{"sets":sets}}),
        )
    }

    fn rebar_in(document: &CadDocument, handle: Handle) -> Option<ecad::structural::rebar::ColumnBars> {
        match StructRecord::read(document, handle).expect("readable").expect("a record") {
            StructRecord::Object(StructKind::Column { rebar, .. }) => rebar,
            other => panic!("a column, found {other:?}"),
        }
    }

    #[test]
    fn property_rebar_stores_the_bars_on_the_column_and_carries_the_marks() {
        let _calls = calls();
        let folder = Folder::new("property-rebar");
        let (path, column, beam) = changed_frame(&folder);
        let handle = format!("{:X}", column.value());
        let reply = rebar_call(&path, &folder, &[column], json!([{"handles":[handle],"bars":rebar_bars_json()}]));
        assert_eq!(reply["status"], "completed", "{reply}");
        assert!(!reply["commit"].is_null(), "{reply}");
        let mut actual = load(&path);
        assert_eq!(rebar_in(&actual, column), None, "the drawing had no bars");
        changed_apply(&reply, &mut actual);
        let bars = rebar_in(&actual, column).expect("the column now holds bars");
        assert_eq!(serde_json::to_value(bars).unwrap(), rebar_bars_json());
        // The mark catalogue travels with it, and it now names the reinforced type.
        let records = reply["commit"]["xrecords"].as_array().expect("the catalogue is written");
        let marks = records
            .iter()
            .find(|record| record["name"] == "TYREX_STRUCTURAL_MARKS")
            .unwrap_or_else(|| panic!("the catalogue is in the commit: {reply}"));
        assert!(
            marks["entries"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["s"].as_str().is_some_and(|text| text.contains(r#""r":{"bar":16"#))),
            "{marks}"
        );
        // A schedule with no complete row sends names alone: the type is named and nothing else.
        let (a_mm, b_mm) = match StructRecord::read(&actual, column).unwrap().unwrap() {
            StructRecord::Object(StructKind::Column { width_cm, depth_cm, .. }) => {
                (width_cm.min(depth_cm) * 10.0, width_cm.max(depth_cm) * 10.0)
            }
            other => panic!("a column, found {other:?}"),
        };
        // Another office's label of that type, written in cm with a separator in its mark.
        let label = actual
            .add_entity(EntityType::Text(codec::entities::Text::with_value(
                format!("C-1A ({}X{})", b_mm / 10.0, a_mm / 10.0),
                Vector3::new(2.0, 2.0, 0.0),
            )))
            .unwrap();
        let labelled = save(&actual, &folder, "labelled.dxf");
        let label_handle = format!("{:X}", label.value());
        let named = match_request(
            &labelled,
            json!({"work_dir":folder.0,"handles":[handle],
                "rebar":{"sets":[],"names":[{"handle":handle,"name":"C1A"}]}}),
        );
        assert_eq!(named["status"], "completed", "{named}");
        assert!(handles(&named["commit"], "removed").unwrap().is_empty(), "{named}");
        assert!(named["commit"]["xrecords"].to_string().contains(r#"\"m\":\"C1A\""#), "{named}");
        // The label the named type now carries is erased in the same commit as the name.
        let erased = match_request(
            &labelled,
            json!({"work_dir":folder.0,"handles":[handle, label_handle],
                "rebar":{"sets":[],"names":[{"handle":handle,"name":"C1A"}],"erase":[label_handle]}}),
        );
        assert_eq!(erased["status"], "completed", "{erased}");
        assert_eq!(handles(&erased["commit"], "removed").unwrap(), vec![label.value()], "{erased}");
        let mut applied = load(&labelled);
        changed_apply(&erased, &mut applied);
        assert!(applied.get_entity(label).is_none());
        // A named type's own prefix and number are shown nowhere: a label that writes those of
        // the type named C1A names no type, so it is refused and nothing is committed.
        let named_type = named["commit"]["xrecords"]
            .as_array()
            .expect("the catalogue is written")
            .iter()
            .flat_map(|record| record["entries"].as_array().cloned().unwrap_or_default())
            .filter_map(|entry| entry["s"].as_str().and_then(|text| serde_json::from_str::<Value>(text).ok()))
            .find(|entry| entry["m"] == "C1A")
            .unwrap_or_else(|| panic!("the type named C1A: {named}"));
        let hidden_mark = format!("{}{}", named_type["p"].as_str().unwrap(), named_type["n"]);
        let mut hidden_drawing = load(&labelled);
        let hidden = hidden_drawing
            .add_entity(EntityType::Text(codec::entities::Text::with_value(
                format!("{hidden_mark} ({}X{})", b_mm / 10.0, a_mm / 10.0),
                Vector3::new(4.0, 2.0, 0.0),
            )))
            .unwrap();
        let hidden_path = save(&hidden_drawing, &folder, "hidden.dxf");
        let hidden_handle = format!("{:X}", hidden.value());
        let kept = match_request(
            &hidden_path,
            json!({"work_dir":folder.0,"handles":[handle, hidden_handle],
                "rebar":{"sets":[],"names":[{"handle":handle,"name":"C1A"}],"erase":[hidden_handle]}}),
        );
        assert_eq!(kept["status"], "refused", "{kept}");
        assert_eq!(
            kept["error"],
            format!("{hidden_handle} is not a label of a column or beam type in this drawing: nothing was changed."),
            "{kept}"
        );
        assert!(kept["commit"].is_null(), "{kept}");
        // No set, no name and nothing to erase is the plugin's fault.
        let empty = match_request(
            &labelled,
            json!({"work_dir":folder.0,"handles":[handle],"rebar":{"sets":[],"names":[],"erase":[]}}),
        );
        assert_eq!(empty["status"], "failed", "{empty}");
        // A beam set: the beam's record holds the bars as they were sent.
        let beam_handle = format!("{:X}", beam.value());
        let beam_bars = json!({"bottom":[[3,16,1],[3,16,2]],"bottom_add":[],"top":[[4,16,1]],
            "support":[[[2,16,1]],[[2,16,1]]],"places":"left_right","holds":"total",
            "side":{"per_face":{"n":2,"dia":12}},
            "stirrups":{"dia":10,"legs":2,"end":{"mm":150.0},"mid":{"mm":200.0}}});
        let barred = rebar_call(&path, &folder, &[beam], json!([{"handles":[beam_handle],"beam":beam_bars}]));
        assert_eq!(barred["status"], "completed", "{barred}");
        assert!(!barred["commit"].is_null(), "{barred}");
        let mut with_beam_bars = load(&path);
        changed_apply(&barred, &mut with_beam_bars);
        match StructRecord::read(&with_beam_bars, beam).expect("readable").expect("a record") {
            StructRecord::Object(StructKind::Beam { rebar: Some(stored), .. }) => {
                assert_eq!(serde_json::to_value(stored).unwrap(), beam_bars);
            }
            other => panic!("a beam with bars, found {other:?}"),
        }
        // A set with column bars and beam bars both is the plugin's fault.
        let both = rebar_call(
            &path,
            &folder,
            &[beam],
            json!([{"handles":[beam_handle],"bars":null,"beam":beam_bars}]),
        );
        assert_eq!(both["status"], "failed", "{both}");
        // Beam bars that break a rule (three stirrup legs) are the engineer's refusal, and
        // nothing is committed.
        let mut odd = beam_bars.clone();
        odd["stirrups"]["legs"] = json!(3);
        let broken = rebar_call(&path, &folder, &[beam], json!([{"handles":[beam_handle],"beam":odd}]));
        assert_eq!(broken["status"], "refused", "{broken}");
        assert_eq!(
            broken["error"],
            "The stirrup legs (legs) must be an even number from 2 to 200, not 3.",
            "{broken}"
        );
        assert!(broken["commit"].is_null(), "{broken}");
        // Read Plan is intentionally excluded from XMindWorks Statical and is cleanly refused.
        let planned = save(&applied, &folder, "plan.dxf");
        let plan_refused = match_request(&planned, json!({"work_dir":folder.0,"handles":[],"plan":{"floor":"GF"}}));
        assert_eq!(plan_refused["status"], "refused", "{plan_refused}");
        assert!(plan_refused["commit"].is_null(), "{plan_refused}");
    }

    #[test]
    fn property_rebar_null_bars_take_them_off() {
        let _calls = calls();
        let folder = Folder::new("property-rebar-clear");
        let (path, column, _) = changed_frame(&folder);
        let handle = format!("{:X}", column.value());
        let reply = rebar_call(&path, &folder, &[column], json!([{"handles":[handle],"bars":rebar_bars_json()}]));
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        let with_bars = save(&actual, &folder, "with.dxf");
        let cleared = rebar_call(&with_bars, &folder, &[column], json!([{"handles":[handle],"bars":null}]));
        assert_eq!(cleared["status"], "completed", "{cleared}");
        changed_apply(&cleared, &mut actual);
        assert_eq!(rebar_in(&actual, column), None);
    }

    #[test]
    fn property_rebar_refuses_without_changing_anything() {
        let _calls = calls();
        let folder = Folder::new("property-rebar-refused");
        let (path, column, beam) = changed_frame(&folder);
        let (column_handle, beam_handle) = (format!("{:X}", column.value()), format!("{:X}", beam.value()));
        // A set with nothing but a beam in it: nothing takes the bars, so it is refused and nothing changes.
        let reply = rebar_call(&path, &folder, &[beam], json!([{"handles":[beam_handle],"bars":rebar_bars_json()}]));
        assert_eq!(reply["status"], "refused", "{reply}");
        assert!(reply["commit"].is_null(), "{reply}");
        // A beam among columns is left as it is (the plugin only sends columns): only the column takes the bars.
        let reply = rebar_call(
            &path,
            &folder,
            &[column, beam],
            json!([{"handles":[column_handle, beam_handle],"bars":rebar_bars_json()}]),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        assert!(rebar_in(&actual, column).is_some());
        // Bars that break a sanity rule (one bar on a face) are the engineer's refusal as well.
        let mut bad = rebar_bars_json();
        bad["nb"] = json!(1);
        let reply = rebar_call(&path, &folder, &[column], json!([{"handles":[column_handle],"bars":bad}]));
        assert_eq!(reply["status"], "refused", "{reply}");
        assert!(reply["commit"].is_null(), "{reply}");
        // A request that is not the form is the plugin's fault: failed, not refused.
        for sets in [json!([]), json!([{"handles":[],"bars":null}]), json!("no")] {
            let reply = rebar_call(&path, &folder, &[column], sets);
            assert_eq!(reply["status"], "failed", "{reply}");
        }
        let both = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":[column_handle],"field":"Width","value":"40",
                "rebar":{"sets":[{"handles":[column_handle],"bars":null}]}}),
        );
        assert_eq!(both["status"], "failed", "{both}");
    }
    #[test]
    fn property_rebar_stores_own_ties_and_names_the_type() {
        let _calls = calls();
        let folder = Folder::new("property-rebar-named");
        let (path, column, _) = changed_frame(&folder);
        let handle = format!("{:X}", column.value());
        // A diamond on the middle bars: held 0,1,2 on B and 0,2,4 on H, kept as own ties.
        let mut bars = rebar_bars_json();
        bars["held_b"] = json!([0, 1, 2]);
        bars["held_h"] = json!([0, 2, 4]);
        bars["ties"] = json!([[1, 4, 7, 10]]);
        let reply = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":[handle],
                "rebar":{"sets":[{"handles":[handle],"bars":bars}],"names":[{"handle":handle,"name":"c-a"}]}}),
        );
        assert_eq!(reply["status"], "completed", "{reply}");
        let mut actual = load(&path);
        changed_apply(&reply, &mut actual);
        let stored = rebar_in(&actual, column).expect("the column now holds bars");
        assert_eq!(serde_json::to_value(stored).unwrap(), bars);
        let records = reply["commit"]["xrecords"].as_array().expect("the catalogue is written");
        let marks = records
            .iter()
            .find(|record| record["name"] == "TYREX_STRUCTURAL_MARKS")
            .unwrap_or_else(|| panic!("the catalogue is in the commit: {reply}"));
        assert!(
            marks["entries"].as_array().unwrap().iter().any(|entry| entry["s"]
                .as_str()
                .is_some_and(|text| text.contains(r#""ties":[[1,4,7,10]]"#) && text.contains(r#""m":"C-A""#))),
            "{marks}"
        );
        // A name that is how beams are numbered is the engineer's refusal, and nothing changes.
        let refused = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":[handle],
                "rebar":{"sets":[{"handles":[handle],"bars":bars}],"names":[{"handle":handle,"name":"B3"}]}}),
        );
        assert_eq!(refused["status"], "refused", "{refused}");
        assert!(refused["commit"].is_null(), "{refused}");
        // A names list that is not the form is the plugin's fault.
        let failed = match_request(
            &path,
            json!({"work_dir":folder.0,"handles":[handle],
                "rebar":{"sets":[{"handles":[handle],"bars":bars}],"names":[{"handle":"zz","name":"CA"}]}}),
        );
        assert_eq!(failed["status"], "failed", "{failed}");
    }

    #[test]
    fn column_base_point_places_corner_at_picked_point_and_exposes_palette_choice() {
        let _calls = calls();
        let _restore_bp = Restore("COLUMN", "BasePoint", "Center");
        let _restore_angle = Restore("COLUMN", "Angle", "0");
        let folder = Folder::new("column-base-point");
        let path = empty(&folder, 4); // mm
        let start = begin(&path, &folder, "COLUMN", &[]);
        assert_eq!(start["status"], "waiting_input", "{start}");
        let controls = start["panel"]["controls"].as_array().unwrap();
        let bp = controls
            .iter()
            .find(|c| c["field"] == "BasePoint")
            .expect("BasePoint choice row present on COLUMN panel");
        assert_eq!(bp["value"], "Center");
        assert_eq!(bp["choices"].as_array().unwrap().len(), 9);

        // Set BasePoint = BL (BottomLeft) via palette control and place at (1000, 2000).
        let set_bp = input(json!({"kind":"control","field":"BasePoint","value":"BL"}));
        assert_eq!(set_bp["status"], "waiting_input", "{set_bp}");
        let placed = input(json!({"kind":"point","point":[1000.0, 2000.0, 0.0]}));
        let dxf_path = placed["commit"]["dxf"].as_str().expect("column committed");
        let doc = load(Path::new(dxf_path));
        let col = doc
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Insert(ins) => Some(ins),
                _ => None,
            })
            .expect("column INSERT");
        // Default 30x60 cm = 300x600 mm: BL at (1000, 2000) => centre at (1150, 2300).
        assert!((col.insert_point.x - 1150.0).abs() < 1e-6, "{:?}", col.insert_point);
        assert!((col.insert_point.y - 2300.0).abs() < 1e-6, "{:?}", col.insert_point);

        // Rotate 90 degrees with BL still active and place at (5000, 2000).
        let _ = input(json!({"kind":"control","field":"Angle","value":"90"}));
        let placed90 = input(json!({"kind":"point","point":[5000.0, 2000.0, 0.0]}));
        let doc90 = load(Path::new(placed90["commit"]["dxf"].as_str().unwrap()));
        let col90 = doc90
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Insert(ins) => Some(ins),
                _ => None,
            })
            .expect("rotated column INSERT");
        // Rotated 90 deg: along=(0,1), across=(-1,0); anchor offset = (-150)*along + (-300)*across = (+300, -150).
        // Centre = (5000, 2000) - (300, -150) = (4700, 2150).
        assert!((col90.insert_point.x - 4700.0).abs() < 1e-6, "{:?}", col90.insert_point);
        assert!((col90.insert_point.y - 2150.0).abs() < 1e-6, "{:?}", col90.insert_point);
    }

    #[test]
    fn wall_justification_offsets_face_to_exact_centreline_open_and_closed() {
        let _calls = calls();
        let _restore_t = Restore("WALL", "Thickness", "25");
        let _restore_j = Restore("WALL", "Justify", "Zero");
        let folder = Folder::new("wall-justify");
        let path = empty(&folder, 4); // mm
        let start = begin(&path, &folder, "WALL", &[]);
        assert_eq!(start["status"], "waiting_input", "{start}");
        let controls = start["panel"]["controls"].as_array().unwrap();
        let just = controls
            .iter()
            .find(|c| c["field"] == "Justify")
            .expect("Justify choice row present on WALL panel");
        assert_eq!(just["value"], "Zero");

        // Thickness = 20 cm (200 mm), Justify = Top (picked line is top/left face => centreline shifted -100 mm in Y).
        let _ = input(json!({"kind":"control","field":"Thickness","value":"20"}));
        let _ = input(json!({"kind":"control","field":"Justify","value":"Top"}));
        let _ = input(json!({"kind":"point","point":[0.0, 0.0, 0.0]}));
        let _ = input(json!({"kind":"point","point":[4000.0, 0.0, 0.0]}));
        let committed = input(json!({"kind":"enter"}));
        let doc = load(Path::new(committed["commit"]["dxf"].as_str().unwrap()));
        let wall = doc
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::LwPolyline(p) if p.common.layer == "STR WALL 20" => Some(p),
                _ => None,
            })
            .expect("wall centreline");
        assert_eq!(wall.vertices.len(), 2);
        assert!((wall.vertices[0].location.y - (-100.0)).abs() < 1e-6, "{:?}", wall.vertices);
        assert!((wall.vertices[1].location.y - (-100.0)).abs() < 1e-6, "{:?}", wall.vertices);

        // Closed core with Justify = Bottom tracing a CCW outer perimeter (0,5000)->(3000,5000)->(3000,7000)->(0,7000):
        // CCW has right-normal pointing OUTWARD, so Bottom shifts INWARD by 100 mm to exact inner centreline.
        let _ = input(json!({"kind":"control","field":"Justify","value":"Bottom"}));
        for pt in [[0.0, 5000.0], [3000.0, 5000.0], [3000.0, 7000.0], [0.0, 7000.0]] {
            let _ = input(json!({"kind":"point","point":[pt[0], pt[1], 0.0]}));
        }
        let closed_core = input(json!({"kind":"token","text":"C"}));
        let core_doc = load(Path::new(closed_core["commit"]["dxf"].as_str().unwrap()));
        let core = core_doc
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::LwPolyline(p) if p.common.layer == "STR WALL 20" && p.is_closed => Some(p),
                _ => None,
            })
            .expect("closed wall core centreline");
        assert_eq!(core.vertices.len(), 4);
        assert!((core.vertices[0].location.x - 100.0).abs() < 1e-6, "{:?}", core.vertices);
        assert!((core.vertices[0].location.y - 5100.0).abs() < 1e-6, "{:?}", core.vertices);
        assert!((core.vertices[2].location.x - 2900.0).abs() < 1e-6, "{:?}", core.vertices);
        assert!((core.vertices[2].location.y - 6900.0).abs() < 1e-6, "{:?}", core.vertices);
    }

    #[test]
    fn beam_convert_preserves_position_for_top_bottom_mline_and_parallel_face_pair() {
        let _calls = calls();
        let folder = Folder::new("beam-convert-zero-shift");
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4; // mm

        // 1) AutoCAD default MLine with Top justification along Y = +150, scale = 300 => faces at Y=+150 and Y=-150 (centre Y=0).
        let mut top_ml = codec::entities::MLine::new();
        top_ml.scale_factor = 300.0;
        top_ml.justification = codec::entities::MLineJustification::Top;
        top_ml.style_name = "STANDARD".to_owned();
        top_ml.style_element_count = 2;
        for (x, y) in [(0.0, 150.0), (5000.0, 150.0)] {
            let mut v = codec::entities::MLineVertex::new(codec::types::Vector3::new(x, y, 0.0));
            v.direction = codec::types::Vector3::new(1.0, 0.0, 0.0);
            v.miter = codec::types::Vector3::new(0.0, 1.0, 0.0);
            v.segments = vec![
                codec::entities::MLineSegment { parameters: vec![0.0, 0.0], area_fill_parameters: vec![] },
                codec::entities::MLineSegment { parameters: vec![-300.0, 0.0], area_fill_parameters: vec![] },
            ];
            top_ml.vertices.push(v);
        }
        let h_top = doc.add_entity(EntityType::MLine(top_ml)).unwrap();

        // 2) Parallel pair of LINEs 300 mm apart at Y = 2850 and Y = 3150 (centre Y = 3000).
        let h_l1 = doc
            .add_entity(EntityType::Line(codec::entities::Line::from_points(
                codec::types::Vector3::new(0.0, 2850.0, 0.0),
                codec::types::Vector3::new(5000.0, 2850.0, 0.0),
            )))
            .unwrap();
        let h_l2 = doc
            .add_entity(EntityType::Line(codec::entities::Line::from_points(
                codec::types::Vector3::new(0.0, 3150.0, 0.0),
                codec::types::Vector3::new(5000.0, 3150.0, 0.0),
            )))
            .unwrap();
        let path = save(&doc, &folder, "src.dxf");

        let _ = begin(&path, &folder, "BEAM", &[]);
        let _ = input(json!({"kind":"token","text":"30x70"}));
        let _ = input(json!({"kind":"token","text":"Convert"}));
        let handles: Vec<String> = [h_top, h_l1, h_l2]
            .into_iter()
            .map(|h| format!("{:X}", h.value()))
            .collect();
        let _ = input(json!({"kind":"selection","handles":handles}));
        let committed = input(json!({"kind":"enter"}));
        let commit = &committed["commit"];
        assert!(!commit.is_null(), "{committed}");
        let out_doc = load(Path::new(commit["dxf"].as_str().unwrap()));
        let beams: Vec<&codec::entities::MLine> = out_doc
            .model_space_entities()
            .filter_map(|e| match e {
                EntityType::MLine(m) if m.common.layer == "STR B 30x70" => Some(m),
                _ => None,
            })
            .collect();
        // Top MLine -> 1 beam at Y = 0; parallel LINE pair -> 1 merged beam at Y = 3000.
        assert_eq!(beams.len(), 2, "expected 2 beams (1 from Top MLine + 1 from parallel pair), got {}", beams.len());
        let mut ys: Vec<f64> = beams.iter().map(|b| b.vertices[0].position.y).collect();
        ys.sort_by(|a, b| a.total_cmp(b));
        assert!((ys[0] - 0.0).abs() < 1e-6, "Top MLine shifted! ys={ys:?}");
        assert!((ys[1] - 3000.0).abs() < 1e-6, "Parallel pair shifted! ys={ys:?}");
        // Both original lines of the pair were replaced/erased.
        let removed: Vec<&str> = commit["removed"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str())
            .collect();
        assert!(removed.contains(&format!("{:X}", h_l1.value()).as_str()), "{removed:?}");
        assert!(removed.contains(&format!("{:X}", h_l2.value()).as_str()), "{removed:?}");
    }

    #[test]
    fn etabs_export_connects_secondary_beam_node_and_eccentric_column_beam() {
        let _calls = calls();
        let folder = Folder::new("etabs-nodes-v120");
        let path = empty(&folder, 4); // mm
        let mut doc = load(&path);

        // Place two 30x60 cm (300x600 mm) columns at (0,0) and (6000,0) using COLUMN.
        let _ = begin(&path, &folder, "COLUMN", &[]);
        let r1 = input(json!({"kind":"point","point":[0.0, 0.0, 0.0]}));
        changed_apply(&r1, &mut doc);
        let r2 = input(json!({"kind":"point","point":[6000.0, 0.0, 0.0]}));
        changed_apply(&r2, &mut doc);
        let _ = take(crate::sb_acad_session_end());
        let with_cols = save(&doc, &folder, "cols.dxf");

        // Place:
        // 1) Eccentric/flush main beam B1 (20x70) at Y = -200 mm, stopping at column faces X=150..5850.
        // 2) Secondary beam B2 (20x60) along X = 3000 mm, stopping at B1's inner face Y = -100 mm up to Y = 4000 mm.
        let _ = begin(&with_cols, &folder, "BEAM", &[]);
        let _ = input(json!({"kind":"token","text":"20x70"}));
        let _ = input(json!({"kind":"point","point":[150.0, -200.0, 0.0]}));
        let _ = input(json!({"kind":"point","point":[5850.0, -200.0, 0.0]}));
        let rb1 = input(json!({"kind":"enter"}));
        changed_apply(&rb1, &mut doc);

        let _ = input(json!({"kind":"token","text":"20x60"}));
        let _ = input(json!({"kind":"point","point":[3000.0, -100.0, 0.0]}));
        let _ = input(json!({"kind":"point","point":[3000.0, 4000.0, 0.0]}));
        let rb2 = input(json!({"kind":"enter"}));
        changed_apply(&rb2, &mut doc);
        let _ = take(crate::sb_acad_session_end());

        let model_path = save(&doc, &folder, "frame.dxf");
        let loaded = load(&model_path);
        let model = ecad::structural::model::Model::read(&loaded).expect("model reads");
        let exported = ecad::structural::etabs::export(&model).expect("etabs exports");

        let lines: Vec<(String, [f64; 2], [f64; 2])> = exported
            .document
            .model_space_entities()
            .filter_map(|e| match e {
                EntityType::Line(l) => Some((
                    l.common.layer.clone(),
                    [l.start.x, l.start.y],
                    [l.end.x, l.end.y],
                )),
                _ => None,
            })
            .collect();
        let b1 = lines.iter().find(|(layer, _, _)| layer == "DXF B 20x70").expect("main beam");
        let b2 = lines.iter().find(|(layer, _, _)| layer == "DXF B 20x60").expect("secondary beam");
        // Main beam snapped cleanly to exact column centroids (0.0, 0.0) -> (6.0, 0.0).
        assert!((b1.1[0] - 0.0).abs() < 1e-9 && (b1.1[1] - 0.0).abs() < 1e-9, "B1 start: {b1:?}");
        assert!((b1.2[0] - 6.0).abs() < 1e-9 && (b1.2[1] - 0.0).abs() < 1e-9, "B1 end: {b1:?}");
        // Secondary beam snapped cleanly to exact Node (3.0, 0.0) on B1's axis (zero gap, zero overshoot!).
        assert!((b2.1[0] - 3.0).abs() < 1e-9 && (b2.1[1] - 0.0).abs() < 1e-9, "B2 start: {b2:?}");
        assert!((b2.2[0] - 3.0).abs() < 1e-9 && (b2.2[1] - 4.0).abs() < 1e-9, "B2 end: {b2:?}");
    }

    #[test]
    fn labels_on_and_units_switch_between_mm_cm_and_m() {
        let _calls = calls();
        let folder = Folder::new("labels-units-v120");
        let path = empty(&folder, 4); // mm
        let mut doc = load(&path);

        let _ = begin(&path, &folder, "BEAM", &[]);
        let _ = input(json!({"kind":"token","text":"30x70"}));
        let _ = input(json!({"kind":"point","point":[0.0, 0.0, 0.0]}));
        let _ = input(json!({"kind":"point","point":[5000.0, 0.0, 0.0]}));
        let rb = input(json!({"kind":"enter"}));
        changed_apply(&rb, &mut doc);
        let _ = take(crate::sb_acad_session_end());
        let with_beam = save(&doc, &folder, "beam.dxf");

        // Turn automatic beam labels On (default unit mm -> B1 (300X700)).
        let _ = begin(&with_beam, &folder, "STRLABELS", &[]);
        let on = input(json!({"kind":"token","text":"On"}));
        let on_doc = load(Path::new(on["commit"]["dxf"].as_str().expect("labels added")));
        let text_mm = on_doc
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Text(t) => Some(t.value.clone()),
                _ => None,
            })
            .expect("beam label text in mm");
        assert!(text_mm.contains("300X700"), "expected mm label, got {text_mm}");
        changed_apply(&on, &mut doc);
        if let Some(marks) = ecad::structural::marks::read(&on_doc).unwrap() {
            ecad::structural::marks::write(&mut doc, &marks).unwrap();
        }
        let _ = take(crate::sb_acad_session_end());
        let labelled_path = save(&doc, &folder, "labelled.dxf");

        // Switch units to metres -> B1 (0.30X0.70).
        let _ = begin(&labelled_path, &folder, "STRLABELS", &[]);
        let _ = input(json!({"kind":"token","text":"Units"}));
        let in_m = input(json!({"kind":"token","text":"m"}));
        let m_doc = load(Path::new(in_m["commit"]["dxf"].as_str().expect("labels rewritten in m")));
        let text_m = m_doc
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Text(t) => Some(t.value.clone()),
                _ => None,
            })
            .expect("beam label text in metres");
        assert!(text_m.contains("0.30X0.70"), "expected metre label, got {text_m}");
    }
}
