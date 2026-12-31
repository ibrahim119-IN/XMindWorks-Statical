//! Statical Builder. Only drawing, selection properties, edit tracking, connections and ETABS DXF
//! cross this boundary. AutoCAD itself writes the full drawing DXF. The shared engine and the
//! AutoCAD command vocabulary are deliberately independent. No dependency on the other bundle.

use std::any::Any;
use std::ffi::{c_char, CStr, CString};
use std::path::Path;

use ecad::structural::etabs::{dxf_path, same_file};
use ecad::structural::{checks, etabs, model::Model};

mod before;
mod session;
mod snapshot;
mod style_rows;

#[no_mangle]
pub extern "C" fn sb_acad_abi_version() -> u32 {
    1
}

fn session_reply(
    action: impl FnOnce() -> serde_json::Value + std::panic::UnwindSafe,
) -> *mut c_char {
    let reply = match std::panic::catch_unwind(|| action().to_string()) {
        Ok(reply) => reply,
        Err(payload) => session::failed(format!(
            "internal error: {}",
            panic_message(payload.as_ref())
        ))
        .to_string(),
    };
    // serde_json escapes embedded NUL bytes.
    match CString::new(reply) {
        Ok(reply) => reply.into_raw(),
        Err(_) => unsafe {
            CString::from_vec_unchecked(br#"{"status":"failed","lines":[],"command":null,"panel":null,"commit":null,"error":"internal error: reply"}"#.to_vec()).into_raw()
        },
    }
}

unsafe fn session_text(pointer: *const c_char) -> Result<String, String> {
    if pointer.is_null() {
        return Err("invalid argument from the AutoCAD plugin".to_owned());
    }
    unsafe { CStr::from_ptr(pointer) }
        .to_str()
        .map(str::to_owned)
        .map_err(|error| error.to_string())
}

/// Begin a structural command on an AutoCAD DXF snapshot.
///
/// # Safety
/// Arguments must be valid UTF-8 NUL-terminated strings for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_session_begin(
    snapshot: *const c_char,
    request: *const c_char,
) -> *mut c_char {
    session_reply(|| {
        match (unsafe { session_text(snapshot) }, unsafe {
            session_text(request)
        }) {
            (Ok(snapshot), Ok(request)) => {
                session::dispatch(session::Request::Begin(snapshot, request))
            }
            (Err(error), _) | (_, Err(error)) => session::failed(error),
        }
    })
}

/// Run structural follow after an AutoCAD edit on a DXF snapshot.
///
/// # Safety
/// Arguments must be valid UTF-8 NUL-terminated strings for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_session_changed(
    path: *const c_char,
    request: *const c_char,
) -> *mut c_char {
    session_reply(|| {
        match (unsafe { session_text(path) }, unsafe {
            session_text(request)
        }) {
            (Ok(path), Ok(request)) => {
                session::dispatch(session::Request::Changed(path, request))
            }
            (Err(error), _) | (_, Err(error)) => session::failed(error),
        }
    })
}

/// ExtremeCAD's Structure tab Options panel for objects selected in AutoCAD: the
/// panel in the session reply's `panel` shape, whose `kind` may be `Mixed` and whose
/// null values are ones the objects do not share. See `session::struct_properties`.
///
/// # Safety
/// `request` must be a valid UTF-8 NUL-terminated JSON string for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_struct_properties(request: *const c_char) -> *mut c_char {
    session_reply(|| match unsafe { session_text(request) } {
        Ok(request) => session::struct_properties(&request),
        Err(error) => serde_json::json!({"status":"failed","panel":null,"error":error}),
    })
}
/// Reads what the selected elements of a DXF snapshot are connected to, without a drawing
/// session (`ecad::structural::connect`, SD1 step 2: drafting, no ACI 318-25 clause applies).
/// Request: `{"handles":["<hex handle>",..]}`, or `{"all":true}` for every column, beam and slab
/// (what the palette caches per drawing change). The reply is `{"status":"completed","error":null,
/// "floors_defined":bool,"founding":number|null,"floors":[{"name","level","height"}],
/// "notes":[..],"outside":[{"kind","handle"}],"reports":[<report>,..],"unknown":["<hex>",..]}`.
/// A `report` is `{"handle","kind":"column"|"beam"|"slab","title","floor":"<name>"|null,
/// "rows":[{"label","text","tone":"info"|"issue"|"note"}],"stack":[<step>,..],"floors_defined":bool,
/// "lines":[..],"issues":[..],"notes":[..]}`: `rows` and `stack` are for the palette, `lines` for
/// the command line. A `step` of a column's stack, lowest first, is `{"label","own","footing",
/// "handle":"<hex>"|null,"level":m|null,"bottom":m|null,"section":"30x60"|null,"width_cm","depth_cm"
/// (null for the footing),"bars":"12<PHI>16 <PHI>8@150"|null,"state":"Continuous"..|null,"section_changed",
/// "bars_changed" (differs from the step below),"slab_cm":number|null,"beams":[{"label","depth_cm",
/// "ends"}]}`; the footing step holds only the founding `level`. A handle that is not a column, beam or slab of the drawing is in `unknown`.
/// A drawing the model cannot be built on is `{"status":"refused","error":..}`.
///
/// # Safety
/// Arguments must be valid UTF-8 NUL-terminated strings for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_connections(
    snapshot_path: *const c_char,
    request: *const c_char,
) -> *mut c_char {
    session_reply(|| {
        let failed = |error: String| serde_json::json!({"status":"failed","error":error});
        let request = match unsafe { session_text(request) } {
            Ok(request) => request,
            Err(error) => return failed(error),
        };
        let request: serde_json::Value = match serde_json::from_str(&request) {
            Ok(request) => request,
            Err(error) => return failed(error.to_string()),
        };
        let path = match unsafe { session_text(snapshot_path) } {
            Ok(path) => path,
            Err(error) => return failed(error),
        };
        match std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || connections_reply(&path, &request))
        {
            Ok(thread) => match thread.join() {
                Ok(reply) => reply,
                Err(payload) => failed(panic_message(payload.as_ref())),
            },
            Err(error) => failed(error.to_string()),
        }
    })
}

fn connections_reply(path: &str, request: &serde_json::Value) -> serde_json::Value {
    use ecad::structural::connect;
    let failed = |error: String| serde_json::json!({"status":"failed","error":error});
    let all = request["all"].as_bool().unwrap_or(false);
    let handles: Option<Vec<(String, codec::Handle)>> = if all {
        Some(Vec::new())
    } else {
        request["handles"].as_array().and_then(|values| {
            values
                .iter()
                .map(|value| {
                    let text = value.as_str()?;
                    let handle = u64::from_str_radix(text, 16).ok().map(codec::Handle::new)?;
                    Some((text.to_owned(), handle))
                })
                .collect()
        })
    };
    let Some(mut handles) = handles else {
        return failed("Connections: invalid request from the AutoCAD plugin.".to_owned());
    };
    let document = match read_copy_structural(path, "Connections") {
        Ok(document) => document,
        Err(lines) => return failed(lines.join("\n")),
    };
    let connections = match connect::analyze(&document) {
        Ok(connections) => connections,
        Err(reasons) => return serde_json::json!({"status":"refused","error":reasons.join("\n")}),
    };
    if all {
        handles = connections
            .reportable()
            .into_iter()
            .map(|handle| (format!("{:X}", handle.value()), handle))
            .collect();
    }
    let mut reports = Vec::new();
    let mut unknown = Vec::new();
    for (text, handle) in handles {
        match connections.report(handle) {
            Some(report) => match serde_json::to_value(&report) {
                Ok(value) => reports.push(value),
                Err(error) => return failed(error.to_string()),
            },
            None => unknown.push(text),
        }
    }
    serde_json::json!({
        "status": "completed",
        "error": null,
        "floors_defined": connections.floors_defined(),
        "founding": connections.founding(),
        "neck_top": connections.neck_top(),
        "floors": connections.floor_rows().iter().map(|(name, level, height)| serde_json::json!({
            "name": name,
            "level": level,
            "height": height,
        })).collect::<Vec<_>>(),
        "notes": connections.notes,
        "outside": connections.outside().iter().map(|(kind, handle)| serde_json::json!({
            "kind": kind,
            "handle": handle,
        })).collect::<Vec<_>>(),
        "reports": reports,
        "unknown": unknown,
    })
}


/// Apply a property edit to entities in a drawing snapshot.
/// # Safety
/// Arguments must be valid UTF-8 NUL-terminated strings for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_session_property(
    snapshot: *const c_char,
    request: *const c_char,
) -> *mut c_char {
    session_reply(|| {
        match (unsafe { session_text(snapshot) }, unsafe {
            session_text(request)
        }) {
            (Ok(snapshot), Ok(request)) => {
                session::dispatch(session::Request::Property(snapshot, request))
            }
            (Err(error), _) | (_, Err(error)) => session::failed(error),
        }
    })
}

/// Feed a point, keyword, text, Enter, Esc or selection to the active command.
///
/// # Safety
/// `input` must be a valid UTF-8 NUL-terminated JSON string for the call's duration.
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_session_input(input: *const c_char) -> *mut c_char {
    session_reply(|| match unsafe { session_text(input) } {
        Ok(input) => session::dispatch(session::Request::Input(input)),
        Err(error) => session::failed(error),
    })
}

/// Read the active command's cursor wires in world coordinates.
///
/// # Safety
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub extern "C" fn sb_acad_session_preview(x: f64, y: f64, z: f64) -> *mut c_char {
    session_reply(|| session::dispatch(session::Request::Preview([x, y, z])))
}

/// Cancel the active command and release its drawing session.
///
/// # Safety
/// Free the returned JSON string with `sb_acad_free`.
#[no_mangle]
pub extern "C" fn sb_acad_session_end() -> *mut c_char {
    session_reply(|| session::dispatch(session::Request::End))
}

/// ETABSOUT's steps before the overwrite question, in ExtremeCAD's order
/// (`structure_export.rs` `etabs_export`): the `.dxf` name rule, the refusal
/// to write over an open drawing's file, then reading the model and the
/// export itself, without writing. `open_files` is a JSON array of the open
/// drawings' file names.
///
/// The reply is `{"lines":[...],"path":...,"exists":...}`: lines to print and
/// stop on, or no lines, the path to write and whether a file is there.
///
/// # Safety
/// Non-null arguments must point to valid NUL-terminated strings for the
/// duration of the call. The returned string must be freed by `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_etabs_plan(
    input: *const c_char,
    name: *const c_char,
    open_files: *const c_char,
) -> *mut c_char {
    let command = "ETABSOUT";
    let guarded = std::panic::catch_unwind(|| {
        let text = |pointer: *const c_char| {
            (!pointer.is_null())
                .then(|| unsafe { CStr::from_ptr(pointer) }.to_str().ok())
                .flatten()
                .map(str::to_owned)
        };
        let (Some(input), Some(name), Some(open_files)) =
            (text(input), text(name), text(open_files))
        else {
            return invalid_argument(command);
        };
        let Ok(open_files) = serde_json::from_str::<Vec<String>>(&open_files) else {
            return invalid_argument(command);
        };
        let plan = match std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || etabs_plan(&input, &name, &open_files))
        {
            Ok(thread) => match thread.join() {
                Ok(plan) => plan,
                Err(payload) => {
                    Plan::stop(internal_error(command, &panic_message(payload.as_ref())))
                }
            },
            Err(error) => Plan::stop(internal_error(command, &error.to_string())),
        };
        let json = serde_json::json!({
            "lines": plan.lines,
            "path": plan.path,
            "exists": plan.exists,
        });
        to_c(command, json.to_string())
    });
    match guarded {
        Ok(text) => text,
        Err(payload) => reply(
            command,
            internal_error(command, &panic_message(payload.as_ref())),
        ),
    }
}

/// The outcome of ETABSOUT's steps before the overwrite question.
struct Plan {
    lines: Vec<String>,
    path: Option<String>,
    exists: bool,
}

impl Plan {
    fn stop(lines: Vec<String>) -> Self {
        Self {
            lines,
            path: None,
            exists: false,
        }
    }
}

fn etabs_plan(input: &str, name: &str, open_files: &[String]) -> Plan {
    let path = match dxf_path(Path::new(name)) {
        Ok(path) => path,
        Err(error) => return Plan::stop(vec![format!("ETABSOUT: {error}")]),
    };
    if open_files
        .iter()
        .any(|file| !file.is_empty() && same_file(Path::new(file), &path))
    {
        return Plan::stop(vec![format!(
            "ETABSOUT: \"{}\" is the file of an open drawing; choose another name. Nothing was written.",
            path.display()
        )]);
    }
    let document = match read_copy(input, "ETABSOUT") {
        Ok(document) => document,
        Err(lines) => return Plan::stop(lines),
    };
    let model = match Model::read(&document) {
        Ok(model) => model,
        Err(error) => return Plan::stop(vec![format!("ETABSOUT: {error}")]),
    };
    if let Err(reasons) = etabs::export(&model) {
        let mut lines: Vec<_> = reasons
            .iter()
            .map(|reason| format!("ETABSOUT: {reason}"))
            .collect();
        lines.push("ETABSOUT: nothing was written.".to_owned());
        return Plan::stop(lines);
    }
    Plan {
        lines: Vec::new(),
        exists: path.exists(),
        path: Some(path.display().to_string()),
    }
}

fn invalid_argument(command: &str) -> *mut c_char {
    reply(
        command,
        vec![format!(
            "{command}: invalid argument from the AutoCAD plugin."
        )],
    )
}

/// Loads the drawing copy the plugin wrote, as ExtremeCAD loads a file.
fn read_copy(input: &str, command: &str) -> Result<codec::CadDocument, Vec<String>> {
    std::fs::read(input)
        .map_err(|error| error.to_string())
        .and_then(|bytes| ecad::io::load_bytes_finalized(Path::new(input), bytes))
        .map(|(document, _)| document)
        .map_err(|error| {
            vec![format!(
                "{command}: could not read the drawing copy: {error}"
            )]
        })
}

/// Fast structural-only loader for Connections and ETABS queries: strips non-structural
/// architectural background entities before parsing into `CadDocument`, falling back to full
/// parsing if the DXF is binary or malformed.
fn read_copy_structural(input: &str, command: &str) -> Result<codec::CadDocument, Vec<String>> {
    let bytes = std::fs::read(input)
        .map_err(|error| vec![format!("{command}: could not read the drawing copy: {error}")])?;
    let empty = std::collections::HashSet::new();
    let parsed_bytes = match snapshot::filter(&bytes, &empty) {
        Ok(filtered) => filtered,
        Err(_) => bytes,
    };
    ecad::io::load_bytes_finalized(Path::new(input), parsed_bytes)
        .map(|(document, _)| document)
        .map_err(|error| {
            vec![format!(
                "{command}: could not read the drawing copy: {error}"
            )]
        })
}

/// Runs the ExtremeCAD checks or ETABS export on a drawing copy.
///
/// # Safety
/// Non-null arguments must point to valid NUL-terminated strings for the
/// duration of the call. The returned string must be freed by `sb_acad_free`.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_structure_report(
    input: *const c_char,
    output: *const c_char,
) -> *mut c_char {
    let command = if output.is_null() {
        "STRUCTCHECK"
    } else {
        "ETABSOUT"
    };
    match std::panic::catch_unwind(|| {
        let invalid = || {
            vec![format!(
                "{command}: invalid argument from the AutoCAD plugin."
            )]
        };
        if input.is_null() {
            return reply(command, invalid());
        }
        let Ok(input) = (unsafe { CStr::from_ptr(input) }).to_str() else {
            return reply(command, invalid());
        };
        let output = if output.is_null() {
            None
        } else {
            let Ok(output) = (unsafe { CStr::from_ptr(output) }).to_str() else {
                return reply(command, invalid());
            };
            Some(output.to_owned())
        };
        let input = input.to_owned();
        let report = match std::thread::Builder::new()
            .stack_size(16 << 20)
            .spawn(move || structure_report(&input, output.as_deref(), command))
        {
            Ok(thread) => match thread.join() {
                Ok(report) => report,
                Err(payload) => internal_error(command, &panic_message(payload.as_ref())).into(),
            },
            Err(error) => internal_error(command, &error.to_string()).into(),
        };
        reply(command, report)
    }) {
        Ok(text) => text,
        Err(payload) => reply(
            command,
            internal_error(command, &panic_message(payload.as_ref())),
        ),
    }
}

/// Frees a reply returned by `sb_acad_ribbon`, `sb_acad_structure_report`,
/// `sb_acad_etabs_plan` or a session export.
///
/// # Safety
/// `text` must be null or an unfreed pointer returned by this library.
#[no_mangle]
pub unsafe extern "C" fn sb_acad_free(text: *mut c_char) {
    if !text.is_null() {
        drop(unsafe { CString::from_raw(text) });
    }
}

fn panic_message(payload: &(dyn Any + Send)) -> String {
    if let Some(message) = payload.downcast_ref::<&str>() {
        (*message).to_owned()
    } else if let Some(message) = payload.downcast_ref::<String>() {
        message.clone()
    } else {
        "unknown".to_owned()
    }
}

fn internal_error(command: &str, message: &str) -> Vec<String> {
    vec![format!("{command}: internal error: {message}")]
}

/// What a report hands the plugin: the lines to print and, for STRUCTCHECK, the warnings among them with the
/// objects they name and where they are (`findings`), so the plugin can take the engineer to them (STRZOOM).
struct Report {
    lines: Vec<String>,
    findings: Option<Vec<serde_json::Value>>,
}

impl From<Vec<String>> for Report {
    fn from(lines: Vec<String>) -> Self {
        Report {
            lines,
            findings: None,
        }
    }
}

fn reply(command: &str, report: impl Into<Report>) -> *mut c_char {
    let report = report.into();
    let mut json = serde_json::json!({ "lines": report.lines });
    if let Some(findings) = report.findings {
        json["findings"] = serde_json::Value::Array(findings);
    }
    to_c(command, json.to_string())
}

/// Hands a JSON reply to the plugin. serde_json escapes NUL, so the fixed
/// fallback is only a guard.
fn to_c(command: &str, json: String) -> *mut c_char {
    match CString::new(json) {
        Ok(text) => text.into_raw(),
        Err(_) => {
            let fixed = if command == "ETABSOUT" {
                br#"{"lines":["ETABSOUT: internal error: reply"]}"#.as_slice()
            } else {
                br#"{"lines":["STRUCTCHECK: internal error: reply"]}"#.as_slice()
            };
            // Both fixed JSON literals contain no NUL byte.
            unsafe { CString::from_vec_unchecked(fixed.to_vec()) }.into_raw()
        }
    }
}

fn structure_report(input: &str, output: Option<&str>, command: &str) -> Report {
    let document = match read_copy(input, command) {
        Ok(document) => document,
        Err(lines) => return lines.into(),
    };
    let model = match Model::read(&document) {
        Ok(model) => model,
        Err(error) => return vec![format!("{command}: {error}")].into(),
    };
    let mut lines = Vec::new();
    if let Some(output) = output {
        let export = match etabs::export(&model) {
            Ok(export) => export,
            Err(reasons) => {
                lines.extend(reasons.iter().map(|reason| format!("ETABSOUT: {reason}")));
                lines.push("ETABSOUT: nothing was written.".to_owned());
                return lines.into();
            }
        };
        let warnings = checks::run(&model);
        let path = Path::new(output);
        if let Err(error) =
            ecad::io::save_as_version(&export.document, path, codec::DxfVersion::AC1032)
        {
            return vec![format!("ETABSOUT: {error}")].into();
        }
        lines.push(format!("ETABSOUT: wrote \"{}\"", path.display()));
        for (layer, count) in &export.layers {
            lines.push(format!(
                "  {layer}: {} line(s), {} polyline(s)",
                count.lines, count.polylines
            ));
        }
        for note in &export.notes {
            lines.push(format!("ETABSOUT: note: {note}"));
        }
        for skipped in &export.skipped {
            lines.push(format!("ETABSOUT: not exported: {skipped}"));
        }
        report_warnings(&mut lines, &warnings);
        return lines.into();
    }
    for note in &model.unsupported {
        lines.push(format!("STRUCTCHECK: not checked: {note}"));
    }
    let found = checks::findings(&model);
    let texts: Vec<String> = found.iter().map(|finding| finding.text.clone()).collect();
    report_warnings(&mut lines, &texts);
    // Three metres in drawing units: the margin STRZOOM frames a warning with when it cannot measure the objects.
    let span = 3.0 / model.metres_per_unit;
    let findings = found
        .iter()
        .map(|finding| {
            let handles: Vec<String> = finding
                .handles
                .iter()
                .map(|handle| format!("{handle:X}"))
                .collect();
            serde_json::json!({"text":finding.text,"handles":handles,"at":finding.at,"span":span})
        })
        .collect();
    Report {
        lines,
        findings: Some(findings),
    }
}

fn report_warnings(lines: &mut Vec<String>, warnings: &[String]) {
    if warnings.is_empty() {
        lines.push("No structural warnings.".to_owned());
    } else {
        lines.extend_from_slice(warnings);
        lines.push(format!("{} structural warning(s).", warnings.len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use std::path::PathBuf;
    use std::ptr;
    use std::time::{SystemTime, UNIX_EPOCH};

    use codec::entities::{LwPolyline, LwVertex};
    use codec::{CadDocument, EntityType};
    use ecad::structural::{SlabType, StructKind, StructRecord};

    struct TestFolder(PathBuf);

    impl TestFolder {
        fn new(name: &str) -> Self {
            let stamp = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir().join(format!(
                "extremecad_acad_{}_{name}_{stamp}",
                std::process::id()
            ));
            std::fs::create_dir(&path).expect("the test folder is created");
            Self(path)
        }
    }

    impl Drop for TestFolder {
        fn drop(&mut self) {
            // No panic here: a failed test is already unwinding through this drop.
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn drawing(folder: &TestFolder) -> PathBuf {
        let mut document = CadDocument::new();
        document.header.insertion_units = 6;
        let slab = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::Solid,
            thickness_cm: 15.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        });
        let opening = StructRecord::Object(StructKind::Opening);
        // Rectangle extents: 0+5=5, 5+5=10, 0+4=4; the opening ends at
        // 1+1=2 on both axes.
        for (record, points) in [
            (&slab, [[0.0, 0.0], [5.0, 0.0], [5.0, 4.0], [0.0, 4.0]]),
            (&slab, [[5.0, 0.0], [10.0, 0.0], [10.0, 4.0], [5.0, 4.0]]),
            (&opening, [[1.0, 1.0], [2.0, 1.0], [2.0, 2.0], [1.0, 2.0]]),
        ] {
            let layer_name = record.layer();
            if !document.layers.contains(&layer_name) {
                let mut layer = codec::tables::Layer::new(&layer_name);
                layer.handle = document.allocate_handle();
                document.layers.add(layer).expect("the layer is added");
            }
            let mut polyline = LwPolyline::new();
            polyline.vertices = points
                .iter()
                .map(|p| LwVertex::from_coords(p[0], p[1]))
                .collect();
            polyline.is_closed = true;
            polyline.common.layer = layer_name;
            let handle = document
                .add_entity(EntityType::LwPolyline(polyline))
                .expect("the rectangle is added");
            record
                .write(&mut document, handle)
                .expect("the record is written");
        }
        let path = folder.0.join("drawing.dxf");
        ecad::io::save_as_version(&document, &path, codec::DxfVersion::AC1032)
            .expect("the drawing is saved");
        path
    }

    fn load(path: &Path) -> CadDocument {
        ecad::io::load_bytes_finalized(path, std::fs::read(path).expect("the drawing is readable"))
            .expect("the drawing loads")
            .0
    }

    fn path_string(path: &Path) -> CString {
        CString::new(path.to_str().expect("the test path is UTF-8")).unwrap()
    }
    unsafe fn call(input: *const c_char, output: *const c_char) -> Vec<String> {
        let text = unsafe { sb_acad_structure_report(input, output) };
        assert!(!text.is_null());
        let json = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        unsafe { sb_acad_free(text) };
        let reply: serde_json::Value = serde_json::from_str(&json).expect("the reply is JSON");
        reply["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect()
    }

    /// The whole JSON reply of a report call (the lines and, for STRUCTCHECK, the findings).
    unsafe fn report_json(input: *const c_char, output: *const c_char) -> serde_json::Value {
        let text = unsafe { sb_acad_structure_report(input, output) };
        assert!(!text.is_null());
        let json = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        unsafe { sb_acad_free(text) };
        serde_json::from_str(&json).expect("the reply is JSON")
    }

    fn expected_warnings(warnings: &[String]) -> Vec<String> {
        if warnings.is_empty() {
            vec!["No structural warnings.".to_owned()]
        } else {
            let mut lines = warnings.to_vec();
            lines.push(format!("{} structural warning(s).", warnings.len()));
            lines
        }
    }

    #[test]
    fn structcheck_prints_what_extremecad_prints() {
        let folder = TestFolder::new("structcheck");
        let input = drawing(&folder);
        let model = Model::read(&load(&input)).expect("the model is read");
        assert!(model.unsupported.is_empty());
        let mut expected: Vec<_> = model
            .unsupported
            .iter()
            .map(|note| format!("STRUCTCHECK: not checked: {note}"))
            .collect();
        expected.extend(expected_warnings(&checks::run(&model)));
        let input = path_string(&input);
        assert_eq!(unsafe { call(input.as_ptr(), ptr::null()) }, expected);
    }

    /// The STRUCTCHECK reply carries each warning as a finding, in the order of its lines, with the handles it names
    /// (hex, as the drawing shows them), its place in drawing units and the 3 m margin in drawing units; the ETABSOUT
    /// reply has no `findings` member.
    #[test]
    fn structcheck_reply_has_its_findings_in_the_order_of_its_lines_and_etabsout_has_none() {
        let folder = TestFolder::new("structcheck-findings");
        let input = drawing(&folder);
        let model = Model::read(&load(&input)).expect("the model is read");
        assert!(model.unsupported.is_empty());
        let expected = checks::findings(&model);
        assert!(!expected.is_empty(), "the drawing has warnings");
        let input_c = path_string(&input);
        let reply = unsafe { report_json(input_c.as_ptr(), ptr::null()) };
        let findings = reply["findings"]
            .as_array()
            .expect("the STRUCTCHECK reply has findings");
        let lines: Vec<&str> = reply["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap())
            .collect();
        assert_eq!(findings.len(), expected.len());
        // No "not checked" note here, so the lines are the warnings, then the count.
        assert_eq!(lines.len(), expected.len() + 1);
        for (index, (found, finding)) in findings.iter().zip(&expected).enumerate() {
            assert_eq!(found["text"], lines[index]);
            assert_eq!(found["text"], finding.text.as_str());
            let handles: Vec<String> = finding
                .handles
                .iter()
                .map(|handle| format!("{handle:X}"))
                .collect();
            assert_eq!(found["handles"], serde_json::json!(handles));
            assert!(!handles.is_empty());
            assert_eq!(found["at"], serde_json::json!(finding.at));
            // A metre drawing: three metres are 3 drawing units.
            assert_eq!(found["span"].as_f64(), Some(3.0));
        }
        // The two slabs have no beam or wall in the drawing: the first warning is the first slab's first corner (0, 0).
        assert!(findings[0]["text"].as_str().unwrap().starts_with("Slab "));
        assert_eq!(findings[0]["at"], serde_json::json!([0.0, 0.0]));

        let output = folder.0.join("etabs.dxf");
        let output_c = path_string(&output);
        let etabs = unsafe { report_json(input_c.as_ptr(), output_c.as_ptr()) };
        assert!(etabs.get("findings").is_none(), "{etabs}");
    }

    #[test]
    fn etabsout_writes_the_file_extremecad_writes() {
        let folder = TestFolder::new("etabsout");
        let input = drawing(&folder);
        let output = folder.0.join("etabs.dxf");
        let model = Model::read(&load(&input)).expect("the model is read");
        assert!(model.unsupported.is_empty());
        let export = etabs::export(&model).unwrap_or_else(|reasons| panic!("{reasons:?}"));
        let mut expected = vec![format!("ETABSOUT: wrote \"{}\"", output.display())];
        for (layer, count) in &export.layers {
            expected.push(format!(
                "  {layer}: {} line(s), {} polyline(s)",
                count.lines, count.polylines
            ));
        }
        expected.extend(
            export
                .notes
                .iter()
                .map(|note| format!("ETABSOUT: note: {note}")),
        );
        expected.extend(
            export
                .skipped
                .iter()
                .map(|note| format!("ETABSOUT: not exported: {note}")),
        );
        expected.extend(expected_warnings(&checks::run(&model)));
        let input_c = path_string(&input);
        let output_c = path_string(&output);
        assert_eq!(
            unsafe { call(input_c.as_ptr(), output_c.as_ptr()) },
            expected
        );
        let actual_layers: BTreeSet<_> = load(&output)
            .entities()
            .map(|entity| entity.common().layer.clone())
            .collect();
        let expected_layers: BTreeSet<_> = export.layers.keys().cloned().collect();
        assert_eq!(actual_layers, expected_layers);
    }

    #[test]
    fn bad_input_is_reported_not_panicked() {
        let folder = TestFolder::new("bad_input");
        let missing = path_string(&folder.0.join("missing.dxf"));
        let lines = unsafe { call(missing.as_ptr(), ptr::null()) };
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("STRUCTCHECK: could not read the drawing copy: "));
        assert_eq!(
            unsafe { call(ptr::null(), ptr::null()) },
            ["STRUCTCHECK: invalid argument from the AutoCAD plugin."]
        );
        let output = folder.0.join("etabs.dxf");
        let output_c = path_string(&output);
        assert_eq!(
            unsafe { call(ptr::null(), output_c.as_ptr()) },
            ["ETABSOUT: invalid argument from the AutoCAD plugin."]
        );
        let invalid = folder.0.join("x.dxf");
        std::fs::write(&invalid, "not a drawing").expect("the invalid drawing is written");
        let invalid = path_string(&invalid);
        let lines = unsafe { call(invalid.as_ptr(), output_c.as_ptr()) };
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("ETABSOUT: could not read the drawing copy: "));
        assert!(!output.exists());
    }

    fn plan(input: &Path, name: &Path, open_files: &[&Path]) -> serde_json::Value {
        let open: Vec<_> = open_files
            .iter()
            .map(|file| file.to_str().expect("the test path is UTF-8"))
            .collect();
        let open = CString::new(serde_json::to_string(&open).unwrap()).unwrap();
        let (input, name) = (path_string(input), path_string(name));
        unsafe { plan_raw(input.as_ptr(), name.as_ptr(), open.as_ptr()) }
    }

    unsafe fn plan_raw(
        input: *const c_char,
        name: *const c_char,
        open_files: *const c_char,
    ) -> serde_json::Value {
        let text = unsafe { sb_acad_etabs_plan(input, name, open_files) };
        assert!(!text.is_null());
        let json = unsafe { CStr::from_ptr(text) }.to_str().unwrap().to_owned();
        unsafe { sb_acad_free(text) };
        serde_json::from_str(&json).expect("the reply is JSON")
    }

    fn lines(reply: &serde_json::Value) -> Vec<String> {
        reply["lines"]
            .as_array()
            .unwrap()
            .iter()
            .map(|line| line.as_str().unwrap().to_owned())
            .collect()
    }

    #[test]
    fn the_plan_follows_extremecads_name_rule() {
        let folder = TestFolder::new("plan_name");
        let input = drawing(&folder);
        let refused =
            ["ETABSOUT: the ETABS export writes DXF; name the file with a .dxf extension."];
        for name in ["etabs.dwg", "etabs."] {
            let reply = plan(&input, &folder.0.join(name), &[]);
            assert_eq!(lines(&reply), refused, "{name}");
            assert!(reply["path"].is_null(), "{name}");
        }
        for (name, written) in [
            ("etabs", "etabs.dxf"),
            ("etabs.DXF", "etabs.DXF"),
            (".dxf", ".dxf.dxf"),
        ] {
            let reply = plan(&input, &folder.0.join(name), &[]);
            assert!(lines(&reply).is_empty(), "{name}: {reply}");
            assert_eq!(
                reply["path"].as_str(),
                Some(folder.0.join(written).display().to_string().as_str()),
                "{name}"
            );
            assert_eq!(reply["exists"], false, "{name}");
        }
    }

    #[test]
    fn the_plan_refuses_an_open_drawings_file_before_reading_the_model() {
        let folder = TestFolder::new("plan_open");
        let open = folder.0.join("open.dxf");
        std::fs::write(&open, "open drawing").expect("the open file is written");
        // The input is no drawing at all: the refusal comes first.
        let reply = plan(&open, &folder.0.join("open"), &[&open]);
        assert_eq!(
            lines(&reply),
            [format!(
                "ETABSOUT: \"{}\" is the file of an open drawing; choose another name. Nothing was written.",
                open.display()
            )]
        );
        assert!(reply["path"].is_null());
        assert_eq!(std::fs::read(&open).unwrap(), b"open drawing");
    }

    #[test]
    fn the_plan_refuses_an_empty_export_before_any_question() {
        let folder = TestFolder::new("plan_empty");
        let input = folder.0.join("empty.dxf");
        let mut empty = CadDocument::new();
        // Metres, so the model reads and the export itself refuses.
        empty.header.insertion_units = 6;
        ecad::io::save_as_version(&empty, &input, codec::DxfVersion::AC1032)
            .expect("the empty drawing is saved");
        let output = folder.0.join("etabs.dxf");
        std::fs::write(&output, "kept").expect("the existing file is written");
        let model = Model::read(&load(&input)).expect("the model is read");
        let mut expected: Vec<_> = etabs::export(&model)
            .err()
            .expect("an empty drawing exports nothing")
            .iter()
            .map(|reason| format!("ETABSOUT: {reason}"))
            .collect();
        expected.push("ETABSOUT: nothing was written.".to_owned());
        let reply = plan(&input, &output, &[]);
        assert_eq!(lines(&reply), expected);
        assert!(reply["path"].is_null());
        assert_eq!(std::fs::read(&output).unwrap(), b"kept");
    }

    #[test]
    fn the_plan_reports_an_existing_file_for_the_question() {
        let folder = TestFolder::new("plan_exists");
        let input = drawing(&folder);
        let output = folder.0.join("etabs.dxf");
        std::fs::write(&output, "kept").expect("the existing file is written");
        let other = folder.0.join("other.dwg");
        let reply = plan(&input, &output, &[&other]);
        assert!(lines(&reply).is_empty(), "{reply}");
        assert_eq!(
            reply["path"].as_str(),
            Some(output.display().to_string().as_str())
        );
        assert_eq!(reply["exists"], true);
        assert_eq!(
            std::fs::read(&output).unwrap(),
            b"kept",
            "the plan writes nothing"
        );
    }

    #[test]
    fn the_plan_reports_bad_arguments() {
        let folder = TestFolder::new("plan_args");
        let input = path_string(&drawing(&folder));
        let name = path_string(&folder.0.join("etabs.dxf"));
        let invalid = ["ETABSOUT: invalid argument from the AutoCAD plugin."];
        for open in [c"[", c"{}", c"[1]"] {
            let reply = unsafe { plan_raw(input.as_ptr(), name.as_ptr(), open.as_ptr()) };
            assert_eq!(lines(&reply), invalid);
        }
        let open = c"[]";
        for (input, name, open) in [
            (ptr::null(), name.as_ptr(), open.as_ptr()),
            (input.as_ptr(), ptr::null(), open.as_ptr()),
            (input.as_ptr(), name.as_ptr(), ptr::null()),
        ] {
            assert_eq!(lines(&unsafe { plan_raw(input, name, open) }), invalid);
        }
    }

    #[test]
    fn the_plan_refuses_an_unreadable_model_before_any_question() {
        let folder = TestFolder::new("plan_unitless");
        let input = folder.0.join("unitless.dxf");
        // No length units: ExtremeCAD's model refuses it.
        ecad::io::save_as_version(&CadDocument::new(), &input, codec::DxfVersion::AC1032)
            .expect("the drawing is saved");
        let output = folder.0.join("etabs.dxf");
        std::fs::write(&output, "kept").expect("the existing file is written");
        let error = Model::read(&load(&input))
            .err()
            .expect("a drawing without units is refused");
        let reply = plan(&input, &output, &[]);
        assert_eq!(lines(&reply), [format!("ETABSOUT: {error}")]);
        assert!(reply["path"].is_null());
        assert_eq!(std::fs::read(&output).unwrap(), b"kept");
    }

    #[test]
    fn the_plan_reports_an_unreadable_copy_and_checks_the_name_first() {
        let folder = TestFolder::new("plan_copy");
        let input = folder.0.join("broken.dxf");
        std::fs::write(&input, "not a drawing").expect("the broken copy is written");
        let reply = plan(&input, &folder.0.join("etabs.dxf"), &[]);
        let got = lines(&reply);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(
            got[0].starts_with("ETABSOUT: could not read the drawing copy: "),
            "{got:?}"
        );
        assert!(reply["path"].is_null());
        // A bad name is refused before the copy is read.
        let reply = plan(&input, &folder.0.join("etabs.txt"), &[]);
        assert_eq!(
            lines(&reply),
            ["ETABSOUT: the ETABS export writes DXF; name the file with a .dxf extension."]
        );
    }

    #[test]
    fn the_open_drawing_check_matches_other_spellings() {
        let folder = TestFolder::new("plan_spelling");
        let input = drawing(&folder);
        let open = folder.0.join("open.dxf");
        std::fs::write(&open, "open drawing").expect("the open file is written");
        std::fs::create_dir(folder.0.join("sub")).expect("the sub folder is made");
        let mut names = vec![
            folder.0.join("sub").join("..").join("open.dxf"),
            PathBuf::from(format!("{}/open.dxf", folder.0.display())),
        ];
        if cfg!(windows) {
            names.push(folder.0.join("OPEN.DXF"));
        }
        for name in &names {
            let reply = plan(&input, name, &[&open]);
            let got = lines(&reply);
            assert!(
                got.len() == 1 && got[0].contains("is the file of an open drawing"),
                "{}: {got:?}",
                name.display()
            );
        }
        // A file that is not there yet compares by its text, ignoring case.
        let gone = folder.0.join("gone.dxf");
        let got = lines(&plan(&input, &folder.0.join("GONE.dxf"), &[&gone]));
        assert!(
            got.len() == 1 && got[0].contains("is the file of an open drawing"),
            "{got:?}"
        );
        assert_eq!(std::fs::read(&open).unwrap(), b"open drawing");
    }

    #[test]
    fn non_ascii_paths_cross_the_boundary() {
        let folder = TestFolder::new("\u{645}\u{628}\u{646}\u{649}");
        let input = drawing(&folder);
        let output = folder.0.join("\u{62a}\u{635}\u{62f}\u{64a}\u{631}.dxf");
        let reply = plan(&input, &output, &[]);
        assert!(lines(&reply).is_empty(), "{reply}");
        assert_eq!(
            reply["path"].as_str(),
            Some(output.display().to_string().as_str())
        );
        assert_eq!(reply["exists"], false);
        // The same name inside the open-drawing list (a JSON array) is refused.
        let got = lines(&plan(&input, &output, &[&output]));
        assert!(
            got.len() == 1 && got[0].contains("is the file of an open drawing"),
            "{got:?}"
        );
        let (input_c, output_c) = (path_string(&input), path_string(&output));
        let written = unsafe { call(input_c.as_ptr(), output_c.as_ptr()) };
        assert_eq!(
            written[0],
            format!("ETABSOUT: wrote \"{}\"", output.display())
        );
        assert!(output.exists());
    }

    #[test]
    fn abi_and_free() {
        assert_eq!(sb_acad_abi_version(), 1);
        unsafe { sb_acad_free(ptr::null_mut()) };
    }
}
