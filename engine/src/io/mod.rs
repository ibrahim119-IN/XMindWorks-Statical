// I/O module — open, save, and export CAD documents.
//
// All file reading/writing goes through opencadcodec.
// Default save format: DWG (AC1032 / R2018+).

pub mod file_association;
pub mod font_repo;
pub mod shx_bundle;
#[cfg(not(target_arch = "wasm32"))]
pub mod edit_lock;
#[cfg(not(target_arch = "wasm32"))]
pub mod autosave;
pub mod obj;
pub mod ole_embed;
#[cfg(not(target_arch = "wasm32"))]
pub mod single_instance;
pub mod pdf_export;
pub mod plot_style;
pub mod print_to_printer;
pub mod recovery;
pub mod step;
pub mod stl;
pub mod xref;
pub mod xref_model;
pub mod linetypes;
pub mod line_read;
pub mod patterns;
pub mod update_check;
pub mod paper_catalog;
pub mod plot_device;
pub mod dsd;
pub mod windows_media;
pub mod thumbnail;
#[cfg(target_arch = "wasm32")]
mod web_worker;
#[cfg(target_arch = "wasm32")]
pub(crate) mod web_recent;
pub(crate) mod spreadsheet_extent;

use crate::scene::DerivedCaches;
use codec::entities::EntityType;
use codec::io::dwg::DwgReader;
use codec::{
    CadDocument, DwgReadOptions, DwgWriter, DxfReader, DxfReaderConfiguration, DxfWriter,
};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;

/// Thread-safe state shared by the native loader and the open overlay.
///
/// `basis_points` is monotonic in 0..=10000. `completed/total` describe the
/// current sub-stage and let diagnostics distinguish real progress from a
/// cosmetic timer.
#[derive(Debug)]
pub struct OpenProgressState {
    pub phase: AtomicU8,
    pub basis_points: AtomicU16,
    pub completed: AtomicU32,
    pub total: AtomicU32,
}

impl OpenProgressState {
    pub fn new(phase: u8) -> Self {
        Self {
            phase: AtomicU8::new(phase),
            basis_points: AtomicU16::new(0),
            completed: AtomicU32::new(0),
            total: AtomicU32::new(1),
        }
    }

    pub fn set(&self, phase: u8, basis_points: u16, completed: usize, total: usize) {
        self.completed
            .store(completed.min(u32::MAX as usize) as u32, Ordering::Relaxed);
        self.total.store(
            total.max(1).min(u32::MAX as usize) as u32,
            Ordering::Relaxed,
        );
        self.basis_points
            .fetch_max(basis_points.min(10000), Ordering::Relaxed);
        self.phase.store(phase, Ordering::Release);
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_fraction(&self, phase: u8, base: u16, span: u16, completed: usize, total: usize) {
        let denominator = total.max(1) as u64;
        let value = base as u64 + (completed.min(total.max(1)) as u64 * span as u64 / denominator);
        self.set(phase, value.min(10000) as u16, completed, total);
    }
}

pub fn open_phase_name(phase: u8) -> &'static str {
    match phase {
        crate::app::OPEN_PHASE_READING => "reading",
        crate::app::OPEN_PHASE_PARSING => "parsing",
        crate::app::OPEN_PHASE_XREF => "references",
        crate::app::OPEN_PHASE_CACHING => "derived-caches",
        crate::app::OPEN_PHASE_FINALIZING => "finalizing",
        _ => "unknown",
    }
}

fn recovery_fingerprint_needed(caches: &DerivedCaches) -> bool {
    let parser_issue = caches.read_stats.as_ref().is_some_and(|stats| {
        stats.recovered()
            || stats.skipped_source_records > 0
            || !stats.stream_completed
    });
    let reference_issue = caches.xrefs.iter().any(|item| {
        matches!(
            item.status,
            crate::io::xref::XrefStatus::Recovered | crate::io::xref::XrefStatus::Failed
        )
    });
    parser_issue || caches.corrupt_dropped > 0 || caches.xref_dropped > 0 || reference_issue
}

#[derive(Debug, Clone)]
pub struct OpenLoadError {
    pub message: String,
    pub source_sha256: Option<String>,
    pub read_stats: Option<codec::ReadStats>,
    pub recovery_available: bool,
}

impl OpenLoadError {
    fn new(message: impl Into<String>, source_sha256: Option<String>) -> Self {
        Self {
            message: message.into(),
            source_sha256,
            read_stats: None,
            recovery_available: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn recovery_prompt(
        message: impl Into<String>,
        read_stats: Option<codec::ReadStats>,
    ) -> Self {
        Self {
            message: message.into(),
            source_sha256: None,
            read_stats,
            recovery_available: true,
        }
    }
}

impl std::fmt::Display for OpenLoadError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl From<String> for OpenLoadError {
    fn from(message: String) -> Self {
        Self::new(message, None)
    }
}

impl From<&str> for OpenLoadError {
    fn from(message: &str) -> Self {
        Self::new(message, None)
    }
}

// ── Open ──────────────────────────────────────────────────────────────────

/// Show the file picker and return the chosen path plus its size in bytes.
/// Returning size up-front lets the loading overlay display "47.3 MB" before
/// the parser thread starts.
#[cfg(not(target_arch = "wasm32"))]
pub async fn pick_open_path() -> Option<(PathBuf, u64)> {
    let handle = crate::sys::file_dialog()
        .set_title(crate::t!("Open CAD file").as_ref())
        .add_filter(crate::t!("CAD Files").as_ref(), &["dwg", "dxf", "dwt", "bak", "sv$", "DWG", "DXF", "DWT", "BAK"])
        .add_filter(crate::t!("DWG Files").as_ref(), &["dwg", "DWG"])
        .add_filter(crate::t!("DXF Files").as_ref(), &["dxf", "DXF"])
        .add_filter(crate::t!("Drawing Template (*.dwt)").as_ref(), &["dwt", "DWT"])
        .add_filter(crate::t!("Backup / Autosave").as_ref(), &["bak", "sv$", "BAK"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"])
        .pick_file()
        .await?;
    let path = crate::sys::handle_path(&handle);
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    Some((path, size))
}

/// Pick the drawing whose layers become translation targets. A standards file
/// is a drawing too, so `.dws` and `.dwt` sit alongside the ordinary formats
/// rather than needing anything of their own. (#624)
pub async fn pick_layer_standard_path() -> Option<PathBuf> {
    let handle = crate::sys::file_dialog()
        .set_title(crate::t!("Load layer standard").as_ref())
        .add_filter(
            crate::t!("Drawings and standards").as_ref(),
            &["dwg", "dws", "dwt", "dxf", "DWG", "DWS", "DWT", "DXF"],
        )
        .add_filter(crate::t!("All Files").as_ref(), &["*"])
        .pick_file()
        .await?;
    Some(crate::sys::handle_path(&handle))
}

/// Pick where a set of layer mappings is written, or read back from.
pub async fn pick_layer_mapping_path(save: bool) -> Option<PathBuf> {
    let dialog = crate::sys::file_dialog()
        .set_title(crate::t!(if save {
            "Save layer mappings"
        } else {
            "Load layer mappings"
        }).as_ref())
        .add_filter(crate::t!("Layer mappings").as_ref(), &["ocslmap"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"]);
    let handle = if save {
        dialog.set_file_name("layers.ocslmap").save_file().await?
    } else {
        dialog.pick_file().await?
    };
    Some(crate::sys::handle_path(&handle))
}

/// Load a CAD file from a known path. Parsing and cache building run on a
/// dedicated OS thread so the async executor stays free for rendering during
/// the load. Writes phase markers into `phase` so the UI can show
/// "Parsing entities…" / "Building caches…" / "Finalizing…" while the loader
/// thread runs.
#[cfg(not(target_arch = "wasm32"))]
pub async fn open_path_with_phase(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
    model_bg: [f32; 4],
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    open_path_with_phase_attempt(path, progress, model_bg, OpenAttempt::Strict).await
}

#[cfg(target_arch = "wasm32")]
pub async fn open_path_with_phase(
    _path: PathBuf,
    _progress: Arc<OpenProgressState>,
    _model_bg: [f32; 4],
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    Err(OpenLoadError::from(
        "filesystem path opening is unavailable on this target",
    ))
}

#[cfg(not(target_arch = "wasm32"))]
pub async fn recover_path_with_phase(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
    model_bg: [f32; 4],
    initial_error: String,
    initial_stats: Option<codec::ReadStats>,
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    open_path_with_phase_attempt(
        path,
        progress,
        model_bg,
        OpenAttempt::Recovery(initial_error, initial_stats),
    )
    .await
}

/// Open a drawing for RECOVER: read tolerantly at once. A record that cannot be read is
/// dropped and counted in the document's read stats; the rest opens.
#[cfg(not(target_arch = "wasm32"))]
pub async fn recover_file_with_phase(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
    model_bg: [f32; 4],
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    open_path_with_phase_attempt(path, progress, model_bg, OpenAttempt::Recover).await
}

#[cfg(target_arch = "wasm32")]
pub async fn recover_file_with_phase(
    _path: PathBuf,
    _progress: Arc<OpenProgressState>,
    _model_bg: [f32; 4],
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    Err(OpenLoadError::from(
        "filesystem path opening is unavailable on this target",
    ))
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone)]
enum OpenAttempt {
    Strict,
    Recovery(String, Option<codec::ReadStats>),
    /// RECOVER: the tolerant read, with no strict attempt first.
    Recover,
}

#[cfg(not(target_arch = "wasm32"))]
struct OpenAttemptFailure {
    message: String,
    read_stats: Option<codec::ReadStats>,
    recoverable: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl From<String> for OpenAttemptFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            read_stats: None,
            recoverable: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
async fn open_path_with_phase_attempt(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
    model_bg: [f32; 4],
    attempt: OpenAttempt,
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "unknown".into());
    let path2 = path.clone();
    let progress2 = progress.clone();
    let recovery_available = matches!(attempt, OpenAttempt::Strict);
    let (sender, receiver) = iced::futures::channel::oneshot::channel();
    std::thread::Builder::new()
        .name("ocs-file-open".to_string())
        .spawn(move || {
            let initial_fingerprint = crate::io::edit_lock::FileFingerprint::capture(&path2).ok();
            let attempted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (|| -> Result<_, OpenAttemptFailure> {
        use iced::time::Instant;
                progress2.set(crate::app::OPEN_PHASE_PARSING, 200, 0, 1000);
        let t_parse = Instant::now();
        let parser_progress = {
                    let progress = Arc::clone(&progress2);
                    let callback: Arc<dyn Fn(u16) + Send + Sync> = Arc::new(move |value| {
                        progress.set_fraction(
                            crate::app::OPEN_PHASE_PARSING,
                            200,
                            5600,
                            value as usize,
                            1000,
                        );
                    });
                    callback
                };
                std::fs::File::open(&path2).map_err(|error| {
                    // 32 = ERROR_SHARING_VIOLATION, 33 = ERROR_LOCK_VIOLATION:
                    // another program holds the drawing without read sharing,
                    // so nothing on the machine can read the bytes until it
                    // closes the file — not even read-only.
                    let message = match error.raw_os_error() {
                        Some(32) | Some(33) => format!(
                            "\"{}\" is in use by another program. Close the file there and \
                             reopen it here, or open a copy of the file.",
                            path2.display()
                        ),
                        _ => format!("failed to open drawing: {error}"),
                    };
                    OpenAttemptFailure {
                        message,
                        read_stats: None,
                        recoverable: false,
                    }
                })?;
                let outcome = load_file_for_open(&path2, Some(parser_progress), &attempt)?;
                let read_stats = outcome.stats;
                let mut doc = outcome.document;
        let parse_ms = t_parse.elapsed().as_millis() as u32;
                progress2.set(crate::app::OPEN_PHASE_PARSING, 5800, 1000, 1000);
        let t_purge = Instant::now();
        let dropped = purge_corrupt_entities(&mut doc);
        let purge_ms = t_purge.elapsed().as_millis() as u32;
                if matches!(attempt, OpenAttempt::Strict) && dropped > 0 {
                    return Err(OpenAttemptFailure {
                        message: format!(
                            "normal read found {dropped} structurally invalid drawing records"
                        ),
                        read_stats: Some(read_stats),
                        recoverable: true,
                    });
                }
                // Before the geometry is prepared below: completing the
                // drawing's catalog linetypes (and repairing stripped ones)
                // after it would leave the first view drawn without them.
                crate::io::linetypes::populate_document(&mut doc);
                progress2.set(crate::app::OPEN_PHASE_XREF, 6000, 0, 1);
                let t_xref = Instant::now();
                let (xref_infos, xref_dropped, underlay_sources) = if let Some(base_dir) = path2.parent() {
                    let xref_progress = {
                        let progress = Arc::clone(&progress2);
                        let callback: Arc<dyn Fn(usize, usize) + Send + Sync> =
                            Arc::new(move |completed, total| {
                                progress.set_fraction(
                                    crate::app::OPEN_PHASE_XREF,
                                    6000,
                                    1400,
                                    completed,
                                    total,
                                );
                            });
                        callback
                    };
                    let underlay_sources =
                        crate::io::xref::resolve_underlay_sources(&mut doc, base_dir);
                    let (infos, dropped) = crate::io::xref::resolve_xrefs_with_progress(
                        &mut doc,
                        base_dir,
                        Some(xref_progress),
                    );
                    (infos, dropped, underlay_sources)
                } else {
                    (Vec::new(), 0, Default::default())
                };
                let xref_ms = t_xref.elapsed().as_millis() as u32;
                progress2.set(crate::app::OPEN_PHASE_CACHING, 7400, 0, 10000);
        let t_caches = Instant::now();
        let cache_progress = |value: u16| {
                    progress2.set_fraction(
                        crate::app::OPEN_PHASE_CACHING,
                        7400,
                        2200,
                        value as usize,
                        10000,
                    );
                };
                let mut caches = crate::scene::build_derived_caches_with_progress(
                    &doc,
                    &cache_progress,
                    path2.parent(),
                );
        caches.timings = crate::scene::OpenTimings {
            parse_ms,
            purge_ms,
            caches_ms: t_caches.elapsed().as_millis() as u32,
                    xref_ms,
                    // Filled in after `prepare_open_geometry` below.
                    finalize_ms: 0,
        };
        caches.corrupt_dropped = dropped;
                caches.read_stats = Some(read_stats);
                caches.xref_dropped = xref_dropped;
                caches.xrefs = xref_infos;
                caches.underlay_sources = underlay_sources;
                if recovery_fingerprint_needed(&caches) {
                    caches.source_sha256 = stable_sha256_file(
                        &path2,
                        initial_fingerprint.as_ref(),
                    );
                }
                progress2.set(crate::app::OPEN_PHASE_FINALIZING, 9600, 0, 1);
                let t_finalize = Instant::now();
                let (prepared_doc, prepared_geometry) =
                    crate::scene::prepare_open_geometry(doc, &caches, model_bg);
                caches.timings.finalize_ms = t_finalize.elapsed().as_millis() as u32;
                doc = prepared_doc;
                caches.prepared_geometry = Some(prepared_geometry);
                progress2.set(crate::app::OPEN_PHASE_FINALIZING, 9950, 1, 1);
                // The localized command-line summary predates `finalize_ms` and
                // is keyed on its format string, so the full breakdown goes out
                // here instead of changing that key across every locale.
                crate::perf_record!(
                    "[perf] open-phases parse={}ms purge={}ms xref={}ms caches={}ms finalize={}ms",
                    caches.timings.parse_ms,
                    caches.timings.purge_ms,
                    caches.timings.xref_ms,
                    caches.timings.caches_ms,
                    caches.timings.finalize_ms,
                );
                    Ok((doc, caches))
                })()
            }));
            let result = match attempted {
                Ok(Ok(value)) => Ok(value),
                Ok(Err(failure)) => Err(if recovery_available && failure.recoverable {
                    OpenLoadError::recovery_prompt(failure.message, failure.read_stats)
                } else {
                    OpenLoadError {
                        message: failure.message,
                        source_sha256: stable_sha256_file(
                            &path2,
                            initial_fingerprint.as_ref(),
                        ),
                        read_stats: failure.read_stats,
                        recovery_available: false,
                    }
                }),
                Err(payload) => {
                    let message = format!(
                        "file-open worker panicked: {}",
                        panic_message(payload.as_ref())
                    );
                    Err(OpenLoadError {
                        message,
                        source_sha256: stable_sha256_file(
                            &path2,
                            initial_fingerprint.as_ref(),
                        ),
                        read_stats: None,
                        recovery_available: false,
                    })
                }
            };
            let _ = sender.send(result);
    })
        .map_err(|error| OpenLoadError::from(format!("failed to start parser thread: {error}")))?;
    let (doc, caches) = receiver
        .await
        .map_err(|_| OpenLoadError::from("parser thread stopped without a result"))??;
    Ok((name, path, doc, caches))
}

#[cfg(not(target_arch = "wasm32"))]
fn stable_sha256_file(
    path: &Path,
    initial: Option<&crate::io::edit_lock::FileFingerprint>,
) -> Option<String> {
    let initial = initial?;
    let before = crate::io::edit_lock::FileFingerprint::capture(path).ok()?;
    if &before != initial {
        return None;
    }
    let digest = crate::io::recovery::sha256_file(path).ok()?;
    let after = crate::io::edit_lock::FileFingerprint::capture(path).ok()?;
    (after == before).then_some(digest)
}

#[cfg(not(target_arch = "wasm32"))]
fn panic_message(payload: &(dyn std::any::Any + Send)) -> String {
    let message = payload
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| payload.downcast_ref::<&str>().copied())
        .unwrap_or("unknown panic payload");
    message.chars().take(500).collect()
}

/// Web file open: show the browser picker, read the chosen file's bytes, parse
/// it, and build the derived caches — producing the same payload as the native
/// `open_path_with_phase` so it can feed the existing `Message::FileOpened`
/// handler. There is no filesystem path on the web, so a name-only `PathBuf`
/// stands in for the document path.
#[cfg(target_arch = "wasm32")]
#[derive(Debug, Clone)]
pub struct WebOpenOutcome {
    pub name: String,
    pub size_bytes: u64,
    pub result: Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError>,
    pub recovery_bytes: Option<Arc<[u8]>>,
    pub cache_bytes: Option<Arc<[u8]>>,
    pub record_recent: bool,
}

#[cfg(target_arch = "wasm32")]
pub async fn pick_and_load_web(
    progress: Arc<OpenProgressState>,
) -> WebOpenOutcome {
    let Some(handle) = crate::sys::file_dialog()
        .set_title(crate::t!("Open CAD file").as_ref())
        .add_filter(crate::t!("CAD Files").as_ref(), &["dwg", "dxf", "dwt", "DWG", "DXF", "DWT"])
        .add_filter(crate::t!("Drawing Template (*.dwt)").as_ref(), &["dwt", "DWT"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"])
        .pick_file()
        .await
    else {
        return WebOpenOutcome {
            name: "Opening…".to_string(),
            size_bytes: 0,
            result: Err(OpenLoadError::from("Cancelled")),
            recovery_bytes: None,
            cache_bytes: None,
            record_recent: false,
        };
    };
    let name = handle.file_name();
    progress.set(crate::app::OPEN_PHASE_READING, 500, 1, 2);
    let bytes: Arc<[u8]> = Arc::from(handle.read().await);
    open_bytes_web(name, bytes, progress).await
}

/// Web file open from bytes the caller already holds (the control channel's
/// `open` with `data_base64`). Same parse, caching and recovery handling as a
/// file chosen in the browser picker.
#[cfg(target_arch = "wasm32")]
pub async fn open_bytes_web(
    name: String,
    bytes: Arc<[u8]>,
    progress: Arc<OpenProgressState>,
) -> WebOpenOutcome {
    let size_bytes = bytes.len() as u64;
    let result = load_web_bytes(&name, &bytes, progress.clone(), false, "", None).await;
    let keep_for_recovery = result
        .as_ref()
        .err()
        .is_some_and(|error| error.recovery_available);
    let cache_bytes = result.is_ok().then(|| Arc::clone(&bytes));
    WebOpenOutcome {
        name,
        size_bytes,
        result,
        recovery_bytes: keep_for_recovery.then(|| Arc::clone(&bytes)),
        cache_bytes,
        record_recent: false,
    }
}

/// Reopen a browser-private recent copy without showing the file picker.
#[cfg(target_arch = "wasm32")]
pub async fn open_recent_web(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
) -> WebOpenOutcome {
    open_recent_web_attempt(path, progress, false, String::new()).await
}

#[cfg(target_arch = "wasm32")]
pub async fn recover_web_bytes(
    name: String,
    bytes: Arc<[u8]>,
    progress: Arc<OpenProgressState>,
    initial_error: String,
    initial_stats: Option<codec::ReadStats>,
) -> WebOpenOutcome {
    let size_bytes = bytes.len() as u64;
    let result = load_web_bytes(
        &name,
        &bytes,
        progress,
        true,
        &initial_error,
        initial_stats,
    )
    .await;
    WebOpenOutcome {
        name,
        size_bytes,
        result,
        recovery_bytes: None,
        cache_bytes: None,
        record_recent: false,
    }
}

#[cfg(target_arch = "wasm32")]
async fn open_recent_web_attempt(
    path: PathBuf,
    progress: Arc<OpenProgressState>,
    recovery_mode: bool,
    initial_error: String,
) -> WebOpenOutcome {
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let bytes = match web_recent::read(&name).await {
        Ok(bytes) => bytes,
        Err(error) => {
            return WebOpenOutcome {
                name: name.clone(),
                size_bytes: 0,
                result: Err(OpenLoadError::from(format!(
                    "Recent copy unavailable for \"{name}\": {error}"
                ))),
                recovery_bytes: None,
                cache_bytes: None,
                record_recent: false,
            };
        }
    };
    progress.set(
        crate::app::OPEN_PHASE_READING,
        1000,
        bytes.len(),
        bytes.len(),
    );
    let result = load_web_bytes(
        &name,
        &bytes,
        progress,
        recovery_mode,
        &initial_error,
        None,
    )
    .await;
    let keep_for_recovery = result
        .as_ref()
        .err()
        .is_some_and(|error| error.recovery_available);
    let record_recent = result.is_ok();
    WebOpenOutcome {
        name: name.clone(),
        size_bytes: bytes.len() as u64,
        result,
        recovery_bytes: keep_for_recovery.then(|| Arc::from(bytes)),
        cache_bytes: None,
        record_recent,
    }
}

#[cfg(target_arch = "wasm32")]
async fn load_web_bytes(
    name: &str,
    bytes: &[u8],
    progress: Arc<OpenProgressState>,
    recovery_mode: bool,
    initial_error: &str,
    mut initial_stats: Option<codec::ReadStats>,
) -> Result<(String, PathBuf, CadDocument, DerivedCaches), OpenLoadError> {
    progress.set(crate::app::OPEN_PHASE_PARSING, 1000, 0, 1);
    let (outcome, mut source_sha256) = match web_worker::parse_document(
        name,
        bytes,
        recovery_mode,
        initial_error,
    )
    .await
    {
        Ok(result) => result,
        Err(error) => {
            let recoverable_parse_error = error.recovery_available;
            let mut source_sha256 = error.source_sha256;
            if recovery_mode && source_sha256.is_none() {
                source_sha256 = web_worker::sha256_document(bytes).await.ok();
            }
            let read_stats = merge_read_stats(error.read_stats, initial_stats.take());
            let message = if recovery_mode && !error.message.contains("initial read failed:") {
                format!(
                    "initial read failed: {initial_error}; recovery read failed: {}",
                    error.message
                )
            } else {
                error.message
            };
            return Err(OpenLoadError {
                message: format!("Web parser worker: {message}"),
                recovery_available: !recovery_mode && recoverable_parse_error,
                source_sha256,
                read_stats,
            });
        }
    };
    let mut outcome = outcome;
    if let Some(initial_stats) = initial_stats.take() {
        merge_read_diagnostics(&mut outcome.stats, initial_stats);
    }
    let mut doc = outcome.document;
    crate::structural::record::convert_v1_mline_breaks(&mut doc).map_err(|error| OpenLoadError {
        message: error.to_string(),
        recovery_available: false,
        source_sha256: source_sha256.clone(),
        read_stats: None,
    })?;
    normalize_block_origins(&mut doc);
    if name.to_ascii_lowercase().ends_with(".dxf") {
        fix_dxf_dimension_rotations(&mut doc);
        fix_dxf_layout_plot_settings(&mut doc);
    }
    fix_viewport_status_flags(&mut doc);
    fix_current_style_names(&mut doc);
    crate::entities::field::local_header_dates(&mut doc);
    progress.set(crate::app::OPEN_PHASE_CACHING, 7000, 0, 1);
    let dropped = purge_corrupt_entities(&mut doc);
    if !recovery_mode && dropped > 0 {
        return Err(OpenLoadError {
            message: format!(
                "normal read found {dropped} structurally invalid drawing records"
            ),
            source_sha256: None,
            read_stats: Some(outcome.stats),
            recovery_available: true,
        });
    }
    let mut caches = crate::scene::build_derived_caches(&doc);
    caches.corrupt_dropped = dropped;
    caches.read_stats = Some(outcome.stats);
    if source_sha256.is_none() && recovery_fingerprint_needed(&caches) {
        source_sha256 = web_worker::sha256_document(bytes).await.ok();
    }
    caches.source_sha256 = source_sha256;
    progress.set(crate::app::OPEN_PHASE_FINALIZING, 9900, 1, 1);
    let path = PathBuf::from(name);
    Ok((name.to_string(), path, doc, caches))
}

/// Parse a drawing from bytes using its name or recovery-file signature.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_bytes(name: &str, bytes: Vec<u8>) -> Result<CadDocument, String> {
    load_bytes_with_mline_conversion(name, bytes, true)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_bytes_with_mline_conversion(
    name: &str,
    bytes: Vec<u8>,
    convert_mline_breaks: bool,
) -> Result<CadDocument, String> {
    use std::io::Cursor;
    let ext = name.rsplit('.').next().unwrap_or_default().to_lowercase();
    let format = if matches!(ext.as_str(), "bak" | "sv$") {
        sniff_dwg_or_dxf_bytes(&bytes)
    } else {
        ext.as_str()
    };
    match format {
        // Templates (.dwt) and standards (.dws) are drawings in the DWG format.
        "dwg" | "dwt" | "dws" => {
            let mut doc = DwgReader::from_stream(Cursor::new(bytes))
                .read()
                .map_err(|e| e.to_string())?;
            if convert_mline_breaks {
                crate::structural::record::convert_v1_mline_breaks(&mut doc)
                    .map_err(|error| error.to_string())?;
            }
            fix_viewport_status_flags(&mut doc);
            fix_current_style_names(&mut doc);
            crate::entities::field::local_header_dates(&mut doc);
            Ok(doc)
        }
        "dxf" => {
            let mut doc = DxfReader::from_reader(Cursor::new(bytes))
                .map_err(|e| e.to_string())?
                .read()
                .map_err(|e| e.to_string())?;
            if convert_mline_breaks {
                crate::structural::record::convert_v1_mline_breaks(&mut doc)
                    .map_err(|error| error.to_string())?;
            }
            fix_dxf_dimension_rotations(&mut doc);
            fix_dxf_layout_plot_settings(&mut doc);
            fix_viewport_status_flags(&mut doc);
            fix_current_style_names(&mut doc);
            crate::entities::field::local_header_dates(&mut doc);
            Ok(doc)
        }
        _ => Err(format!("Unsupported file format: .{ext}")),
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_bytes_finalized(path: &Path, bytes: Vec<u8>) -> Result<(CadDocument, usize), String> {
    load_bytes_finalized_with_mline_conversion(path, bytes, true)
}

/// The AutoCAD session defers conversion until it can include it in a commit.
#[cfg(not(target_arch = "wasm32"))]
pub fn load_bytes_finalized_with_mline_conversion(
    path: &Path,
    bytes: Vec<u8>,
    convert_mline_breaks: bool,
) -> Result<(CadDocument, usize), String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.to_string_lossy().into_owned());
    let mut doc = load_bytes_with_mline_conversion(&name, bytes, convert_mline_breaks)?;
    normalize_block_origins(&mut doc);
    resolve_raster_image_paths(&mut doc, path.parent());
    doc.source_path = Some(path.to_string_lossy().into_owned());
    // Formulas saved as text by an earlier build become cell formulas first.
    crate::entities::field::attach_all_table_formulas(&mut doc);
    // Opening is a field evaluation event (FIELDEVAL bit 1).
    crate::entities::field::update_fields(&mut doc, 1, None);
    let dropped = purge_corrupt_entities(&mut doc);
    Ok((doc, dropped))
}

/// Load a DWG or DXF file directly from a path (auto-detect by extension).
/// Peek at a file's leading bytes to tell a DWG (version tag "AC10xx") from a
/// DXF. Used for `.bak` copies, whose extension hides the real format.
fn sniff_dwg_or_dxf(path: &Path) -> String {
    use std::io::Read;
    let mut buf = [0u8; 6];
    if let Ok(mut f) = std::fs::File::open(path) {
        let _ = f.read(&mut buf);
    }
    sniff_dwg_or_dxf_bytes(&buf).to_string()
}

fn sniff_dwg_or_dxf_bytes(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"AC10") {
        "dwg"
    } else {
        "dxf"
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn load_file(path: &Path) -> Result<CadDocument, String> {
    load_file_with_progress(path, None).map(|outcome| outcome.document)
}

/// Opening a drawing by path is a desktop affair. In the browser a file
/// arrives through the page rather than from a filesystem the app can reach,
/// so there is nothing behind a path to open.
///
/// The function still exists there so the features that read a *second*
/// drawing — importing one as a block, taking layer standards from one — go on
/// compiling and say why they cannot run, instead of each having to know that
/// the web has no files.
#[cfg(target_arch = "wasm32")]
pub fn load_file(_path: &Path) -> Result<CadDocument, String> {
    Err(crate::t!("Opening a drawing by path is not available in the browser.").into_owned())
}

pub(crate) fn load_file_with_progress(
    path: &Path,
    _progress: Option<Arc<dyn Fn(u16) + Send + Sync>>,
) -> Result<codec::ReadOutcome, String> {
    let outcome = read_file_attempt(path, _progress, false).map_err(|failure| failure.message)?;
    if !outcome.stats.has_usable_drawing_data() {
        return Err("initial read returned no source drawing records".to_string());
    }
    finalize_loaded_outcome(path, outcome)
}

/// Read a reference the way the editor's Recovery open reads a damaged drawing:
/// records that cannot be read are skipped and counted in the stats, and the
/// drawing is kept while any usable data remains.
pub(crate) fn load_file_recovering(
    path: &Path,
    progress: Option<Arc<dyn Fn(u16) + Send + Sync>>,
) -> Result<codec::ReadOutcome, String> {
    let outcome = read_file_attempt(path, progress, true).map_err(|failure| failure.message)?;
    if !outcome.stats.has_usable_drawing_data() {
        return Err("recovery read found no usable drawing data".to_string());
    }
    finalize_loaded_outcome(path, outcome)
}

#[cfg(not(target_arch = "wasm32"))]
fn load_file_for_open(
    path: &Path,
    progress: Option<Arc<dyn Fn(u16) + Send + Sync>>,
    attempt: &OpenAttempt,
) -> Result<codec::ReadOutcome, OpenAttemptFailure> {
    let outcome = match attempt {
        OpenAttempt::Strict => {
            let outcome = read_file_attempt(path, progress, false).map_err(|failure| {
                OpenAttemptFailure {
                    message: failure.message,
                    read_stats: None,
                    recoverable: failure.recoverable,
                }
            })?;
            if !outcome.stats.has_usable_drawing_data() {
                return Err(OpenAttemptFailure {
                    message: "initial read returned no source drawing records".to_string(),
                    read_stats: Some(outcome.stats),
                    recoverable: true,
                });
            }
            if outcome.stats.recovered()
                || outcome.stats.skipped_source_records > 0
                || !outcome.stats.stream_completed
            {
                let message = outcome
                    .stats
                    .diagnostics
                    .first()
                    .map(|diagnostic| diagnostic.message.clone())
                    .unwrap_or_else(|| {
                        "normal read detected recoverable drawing errors".to_string()
                    });
                return Err(OpenAttemptFailure {
                    message,
                    read_stats: Some(outcome.stats),
                    recoverable: true,
                });
            }
            outcome
        }
        OpenAttempt::Recover => {
            let outcome =
                read_file_attempt(path, progress, true).map_err(|failure| OpenAttemptFailure {
                    message: failure.message,
                    read_stats: None,
                    recoverable: false,
                })?;
            if !outcome.stats.has_usable_drawing_data() {
                return Err(OpenAttemptFailure {
                    message: "RECOVER found no usable drawing data".to_string(),
                    read_stats: Some(outcome.stats),
                    recoverable: false,
                });
            }
            outcome
        }
        OpenAttempt::Recovery(initial_error, initial_stats) => {
            let mut outcome = read_file_attempt(path, progress, true).map_err(|failure| {
                OpenAttemptFailure {
                    message: format!(
                        "initial read failed: {initial_error}; recovery read failed: {}",
                        failure.message
                    ),
                    read_stats: initial_stats.clone(),
                    recoverable: false,
                }
            })?;
            if !outcome.stats.has_usable_drawing_data() {
                if let Some(initial_stats) = initial_stats.clone() {
                    merge_read_diagnostics(&mut outcome.stats, initial_stats);
                }
                return Err(OpenAttemptFailure {
                    message: format!(
                        "initial read failed: {initial_error}; recovery found no usable drawing data"
                    ),
                    read_stats: Some(outcome.stats),
                    recoverable: false,
                });
            }
            outcome.document.notifications.notify(
                codec::notification::NotificationType::Error,
                format!("Initial read failed; recovery mode continued: {initial_error}"),
            );
            codec::push_read_diagnostic(
                &mut outcome.stats.diagnostics,
                codec::ReadDiagnostic::new(
                    "strict-read-failed",
                    codec::ReadStage::RecordStream,
                    initial_error.clone(),
                ),
            );
            outcome.stats.recovered_errors = outcome.stats.recovered_errors.saturating_add(1);
            if let Some(initial_stats) = initial_stats.clone() {
                merge_read_diagnostics(&mut outcome.stats, initial_stats);
            }
            outcome
        }
    };
    finalize_loaded_outcome(path, outcome).map_err(OpenAttemptFailure::from)
}

struct ReaderFailure {
    message: String,
    #[cfg(not(target_arch = "wasm32"))]
    recoverable: bool,
}

impl ReaderFailure {
    fn from_reader(error: codec::DxfError) -> Self {
        Self {
            #[cfg(not(target_arch = "wasm32"))]
            recoverable: recoverable_reader_error(&error),
            message: error.to_string(),
        }
    }

    fn terminal(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            #[cfg(not(target_arch = "wasm32"))]
            recoverable: false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn recoverable_reader_error(error: &codec::DxfError) -> bool {
    matches!(
        error,
        codec::DxfError::Compression(_)
            | codec::DxfError::Parse(_)
            | codec::DxfError::InvalidDxfCode(_)
            | codec::DxfError::InvalidHandle(_)
            | codec::DxfError::ObjectNotFound(_)
            | codec::DxfError::InvalidEntityType(_)
            | codec::DxfError::ChecksumMismatch { .. }
            | codec::DxfError::InvalidHeader(_)
            | codec::DxfError::InvalidFormat(_)
            | codec::DxfError::InvalidSentinel(_)
            | codec::DxfError::Decompression(_)
            | codec::DxfError::Encoding(_)
    )
}

fn merge_read_diagnostics(
    target: &mut codec::ReadStats,
    source: codec::ReadStats,
) {
    for diagnostic in source.diagnostics {
        if !target.diagnostics.contains(&diagnostic) {
            codec::push_read_diagnostic(&mut target.diagnostics, diagnostic);
        }
    }
}

#[cfg(target_arch = "wasm32")]
fn merge_read_stats(
    primary: Option<codec::ReadStats>,
    fallback: Option<codec::ReadStats>,
) -> Option<codec::ReadStats> {
    match (primary, fallback) {
        (Some(mut primary), Some(fallback)) => {
            merge_read_diagnostics(&mut primary, fallback);
            Some(primary)
        }
        (Some(primary), None) => Some(primary),
        (None, fallback) => fallback,
    }
}

fn read_file_attempt(
    path: &Path,
    progress: Option<Arc<dyn Fn(u16) + Send + Sync>>,
    failsafe: bool,
) -> Result<codec::ReadOutcome, ReaderFailure> {
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default();

    // A `.bak` backup or `.sv$` autosave holds a verbatim DWG/DXF copy — detect
    // the real format from the file's leading bytes, not the extension.
    let effective = if ext == "bak" || ext == "sv$" {
        sniff_dwg_or_dxf(path)
    } else {
        ext.clone()
    };

    match effective.as_str() {
        "dwg" | "dwt" | "dws" => read_dwg_path(path, progress, failsafe),
        "dxf" => read_dxf_path(path, failsafe),
        _ => Err(ReaderFailure::terminal(format!(
            "Unsupported file format: .{ext}"
        ))),
    }
}

fn finalize_loaded_outcome(
    path: &Path,
    mut outcome: codec::ReadOutcome,
) -> Result<codec::ReadOutcome, String> {
    let doc = &mut outcome.document;
    crate::structural::record::convert_v1_mline_breaks(doc)
        .map_err(|error| error.to_string())?;
    normalize_block_origins(doc);
    materialize_missing_block_markers(doc);
    normalize_knotless_splines(doc);
    if outcome.stats.source_format == Some(codec::SourceFormat::Dxf) {
        fix_dxf_dimension_rotations(doc);
        fix_dxf_layout_plot_settings(doc);
    }
    fix_viewport_status_flags(doc);
    fix_current_style_names(doc);
    crate::entities::field::local_header_dates(doc);
    resolve_raster_image_paths(doc, path.parent());
    doc.source_path = Some(path.to_string_lossy().into_owned());
    // Formulas saved as text by an earlier build become cell formulas first.
    crate::entities::field::attach_all_table_formulas(doc);
    // Opening is a field evaluation event (FIELDEVAL bit 1).
    crate::entities::field::update_fields(doc, 1, None);
    Ok(outcome)
}

fn read_dwg_path(
    path: &Path,
    progress: Option<Arc<dyn Fn(u16) + Send + Sync>>,
    failsafe: bool,
) -> Result<codec::ReadOutcome, ReaderFailure> {
    let options = if failsafe {
        DwgReadOptions::failsafe()
    } else {
        DwgReadOptions::default()
    };
    #[cfg(not(target_arch = "wasm32"))]
    {
        // The memory-mapped read is the fast path, but a mapped file is read
        // through the page-fault handler: a file that shrinks while mapped
        // (a writer saving over it) or a cloud placeholder that cannot page
        // in raises an in-page exception the process cannot catch. Both are
        // ordinary I/O errors through plain reads, so anything that can
        // fault — or refuses to open under a third-party lock — falls back
        // to one in-memory snapshot read below.
        if !cloud_placeholder(path) {
            match DwgReader::from_mmap(path) {
                Ok(mut reader) => {
                    reader.options = options.clone();
                    if let Some(progress) = &progress {
                        reader.set_progress_callback(progress.clone());
                    }
                    match reader.read_with_stats() {
                        Ok(outcome) => return Ok(outcome),
                        // The file shrank or became unreadable mid-parse;
                        // retry from a snapshot instead of reporting a bare
                        // I/O error.
                        Err(codec::DxfError::Io(_)) => {}
                        Err(error) => return Err(ReaderFailure::from_reader(error)),
                    }
                }
                // Locked or unmappable: the snapshot read surfaces the real
                // error when the file genuinely cannot be read.
                Err(_) => {}
            }
        }
        let bytes = read_drawing_snapshot(path).map_err(|error| {
            ReaderFailure::terminal(format!(
                "failed to open drawing (is it in use by another program?): {error}"
            ))
        })?;
        let mut reader = DwgReader::from_stream_with_options(std::io::Cursor::new(bytes), options);
        if let Some(progress) = progress {
            reader.set_progress_callback(progress);
        }
        reader
            .read_with_stats()
            .map_err(ReaderFailure::from_reader)
    }
    #[cfg(target_arch = "wasm32")]
    {
        let mut reader = DwgReader::from_file_with_options(path, options)
            .map_err(ReaderFailure::from_reader)?;
        if let Some(progress) = progress {
            reader.set_progress_callback(progress);
        }
        reader
            .read_with_stats()
            .map_err(ReaderFailure::from_reader)
    }
}

/// Windows cloud-placeholder files (OneDrive "Files On Demand" and similar)
/// page their bytes in on demand; faulting a placeholder through a memory map
/// can raise an in-page exception that kills the process. Plain reads hydrate
/// the file instead. Checks `FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS`,
/// `FILE_ATTRIBUTE_RECALL_ON_OPEN` and `FILE_ATTRIBUTE_OFFLINE`.
#[cfg(all(not(target_arch = "wasm32"), target_os = "windows"))]
fn cloud_placeholder(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;

    const FILE_ATTRIBUTE_OFFLINE: u32 = 0x1000;
    const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
    const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
    std::fs::metadata(path)
        .map(|meta| {
            let attrs = meta.file_attributes();
            attrs
                & (FILE_ATTRIBUTE_OFFLINE
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS)
                != 0
        })
        .unwrap_or(false)
}

#[cfg(all(not(target_arch = "wasm32"), not(target_os = "windows")))]
fn cloud_placeholder(_path: &Path) -> bool {
    false
}

/// Read the whole drawing through the most permissive share mode the platform
/// offers. On Windows `std::fs::read` opens without `FILE_SHARE_DELETE`, so a
/// concurrent atomic-save replace makes the read fail even though every byte
/// was readable. A snapshot can never fault: a writer shrinking the file
/// mid-read just ends the read early.
#[cfg(not(target_arch = "wasm32"))]
fn read_drawing_snapshot(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(target_os = "windows")]
    {
        use std::io::Read;
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::{
            FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        };

        let mut file = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE)
            .open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(bytes)
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::fs::read(path)
    }
}

fn read_dxf_path(path: &Path, failsafe: bool) -> Result<codec::ReadOutcome, ReaderFailure> {
    DxfReader::from_file(path)
        .map_err(ReaderFailure::from_reader)?
        .with_configuration(DxfReaderConfiguration {
            failsafe,
            ..DxfReaderConfiguration::default()
        })
        .read_with_stats()
        .map_err(ReaderFailure::from_reader)
}

/// Canonicalise legacy block-table origins to the post-R10 representation:
/// block contents are local around zero and INSERT carries placement.
///
/// DWG exposes the legacy point on `BlockRecord::base_point`; DXF exposes it
/// on the structural BLOCK entity. Rendering, picking, exploding and nested
/// insertion can then share the ordinary zero-origin transform without each
/// path having to reinterpret this compatibility field.
fn normalize_block_origins(doc: &mut CadDocument) {
    use codec::types::Vector3;
    use codec::EntityType;

    let blocks: Vec<_> = doc
        .block_records
        .iter()
        .filter_map(|record| {
            let marker_point = match doc.get_entity(record.block_entity_handle) {
                Some(EntityType::Block(block)) => block.base_point,
                _ => Vector3::ZERO,
            };
            let base_point = if marker_point.length() > 1e-12 {
                marker_point
            } else {
                record.base_point
            };
            (base_point.length() > 1e-12).then(|| {
                (
                    record.name.clone(),
                    record.block_entity_handle,
                    record.entity_handles.clone(),
                    base_point,
                )
            })
        })
        .collect();

    for (name, marker_handle, handles, base_point) in blocks {
        let offset = base_point * -1.0;
        for handle in handles {
            let Some(entity) = doc.get_entity_mut(handle) else {
                continue;
            };
            match entity {
                EntityType::Block(block) => block.base_point = Vector3::ZERO,
                EntityType::BlockEnd(_) => {}
                _ => entity.translate(offset),
            }
        }
        if let Some(EntityType::Block(block)) = doc.get_entity_mut(marker_handle) {
            block.base_point = Vector3::ZERO;
        }
        if let Some(record) = doc.block_records.get_mut(&name) {
            record.base_point = Vector3::ZERO;
        }
    }
}

/// The DXF section reader keeps BLOCK/ENDBLK marker identities on the block
/// record but never materializes the sentinel entities, so
/// `block_entity_handle`/`block_end_handle` dangle after every DXF load
/// (reopened baked `*D` dimension blocks hit this every time). Re-create any
/// missing sentinel so each record points at a real Block/BlockEnd again.
/// Idempotent: records whose markers already resolve (DWG loads, live docs)
/// are untouched. File handles are reused when still free so a repair +
/// resave stays handle-stable; otherwise a fresh handle is minted and the
/// record is pointed at it.
fn materialize_missing_block_markers(doc: &mut CadDocument) {
    use codec::entities::{Block, BlockEnd};
    use codec::{EntityType, Handle};

    struct Work {
        name: String,
        record_handle: Handle,
        base_point: codec::types::Vector3,
        block_handle: Handle,
        end_handle: Handle,
        need_block: bool,
        need_end: bool,
    }
    let work: Vec<Work> = doc
        .block_records
        .iter()
        .map(|record| Work {
            name: record.name.clone(),
            record_handle: record.handle,
            base_point: record.base_point,
            block_handle: record.block_entity_handle,
            end_handle: record.block_end_handle,
            need_block: !matches!(
                doc.get_entity(record.block_entity_handle),
                Some(EntityType::Block(_))
            ),
            need_end: !matches!(
                doc.get_entity(record.block_end_handle),
                Some(EntityType::BlockEnd(_))
            ),
        })
        .filter(|w| w.need_block || w.need_end)
        .collect();

    for w in work {
        if w.need_block {
            let mut marker = Block::new(&w.name, w.base_point);
            // Reuse the file handle only if nothing else claims it; an
            // explicit handle is respected by add_entity (bumping the counter
            // past it), otherwise a NULL handle mints a fresh one below.
            if !w.block_handle.is_null() && doc.get_entity(w.block_handle).is_none() {
                marker.common.handle = w.block_handle;
            }
            marker.common.owner_handle = w.record_handle;
            if let Ok(handle) = doc.add_entity(EntityType::Block(marker)) {
                if handle != w.block_handle {
                    if let Some(record) = doc.block_records.get_mut(&w.name) {
                        record.block_entity_handle = handle;
                    }
                }
            }
        }
        if w.need_end {
            let mut marker = BlockEnd::new();
            if !w.end_handle.is_null() && doc.get_entity(w.end_handle).is_none() {
                marker.common.handle = w.end_handle;
            }
            marker.common.owner_handle = w.record_handle;
            if let Ok(handle) = doc.add_entity(EntityType::BlockEnd(marker)) {
                if handle != w.end_handle {
                    if let Some(record) = doc.block_records.get_mut(&w.name) {
                        record.block_end_handle = handle;
                    }
                }
            }
        }
    }
}

/// A RasterImage entity stores its file path on the linked ImageDefinition,
/// often as the original author's absolute path (e.g. a Windows / VMware share)
/// that doesn't exist on this machine. Resolve each image to a usable path:
/// the stored path if it exists, otherwise the same file name next to the
/// drawing — and write the result onto the entity so the renderer finds it.
fn resolve_raster_image_paths(doc: &mut CadDocument, base_dir: Option<&Path>) {
    use codec::objects::ObjectType;
    use codec::EntityType;
    use std::collections::HashMap;

    let defs: HashMap<codec::Handle, String> = doc
        .objects
        .iter()
        .filter_map(|(h, o)| match o {
            ObjectType::ImageDefinition(d) => Some((*h, d.file_name.clone())),
            _ => None,
        })
        .collect();

    // Only an image whose path changes is touched, so the rest keep their record.
    let changes: Vec<(codec::Handle, String)> = doc
        .entities()
        .filter_map(|e| {
            let EntityType::RasterImage(img) = e else {
                return None;
            };
            let raw = if !img.file_path.trim().is_empty() {
                img.file_path.clone()
            } else {
                img.definition_handle
                    .and_then(|h| defs.get(&h).cloned())
                    .unwrap_or_default()
            };
            if raw.trim().is_empty() {
                return None;
            }
            // Unresolved, the stored path is kept so the renderer can still try it.
            let path = resolve_image_file(&raw, base_dir).unwrap_or(raw);
            (path != img.file_path).then(|| (e.common().handle, path))
        })
        .collect();
    for (handle, path) in changes {
        if let Some(EntityType::RasterImage(img)) = doc.get_entity_mut(handle) {
            img.file_path = path;
        }
    }

    // Underlay definitions (PDF/DWF/DGN) store their file the same way raster
    // images do — resolve them with the same fallbacks so a drawing shipped
    // next to its PDF finds it even when the stored relative path is stale.
    for o in doc.objects.values_mut() {
        if let ObjectType::UnderlayDefinition(def) = o {
            if def.file_path.trim().is_empty() {
                continue;
            }
            if let Some(resolved) = resolve_image_file(&def.file_path, base_dir) {
                def.file_path = resolved;
            }
        }
    }
}

/// Resolve a (possibly foreign / absolute) image path to an existing file:
/// as stored, then relative to the drawing folder, then just the file name
/// next to the drawing.
pub(crate) fn resolve_image_file(raw: &str, base_dir: Option<&Path>) -> Option<String> {
    if Path::new(raw).is_file() {
        return Some(raw.to_string());
    }
    let base_dir = base_dir?;
    let joined = base_dir.join(raw);
    if joined.is_file() {
        return Some(joined.to_string_lossy().into_owned());
    }
    let name = raw.rsplit(|c| c == '/' || c == '\\').next().unwrap_or(raw);
    let cand = base_dir.join(name);
    if cand.is_file() {
        return Some(cand.to_string_lossy().into_owned());
    }
    None
}

// ── Save ──────────────────────────────────────────────────────────────────

pub const DEFAULT_SAVE_FORMAT: &str = "DWG 2018";

pub const SAVE_FORMAT_OPTIONS: &[&str] = &[
    "DWG 2018", "DWG 2013", "DWG 2010", "DWG 2007", "DWG 2004", "DWG 2000", "DWG R14", "DXF 2018",
    "DXF 2013", "DXF 2010", "DXF 2007", "DXF 2004", "DXF 2000", "DXF R14", "DWT 2018",
];

pub fn canonical_save_format(format: &str) -> &'static str {
    SAVE_FORMAT_OPTIONS
        .iter()
        .copied()
        .find(|candidate| candidate.eq_ignore_ascii_case(format))
        .unwrap_or(DEFAULT_SAVE_FORMAT)
}

pub fn source_is_dxf(path: Option<&Path>, document: &CadDocument) -> bool {
    match path
        .and_then(Path::extension)
        .and_then(|extension| extension.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("dxf") => true,
        Some("dwg") => false,
        _ => document.dwg_source_version.is_none(),
    }
}

/// Parse a format string like "DWG 2013" or "DXF 2007" into
/// `(extension, DxfVersion)`.  Falls back to ("dwg", AC1032) for unknown strings.
pub fn parse_save_format(format: &str) -> (&'static str, codec::DxfVersion) {
    use codec::DxfVersion;
    let f = format.to_ascii_uppercase();
    let is_dxf = f.starts_with("DXF");
    // A drawing template (.dwt) is a DWG under another extension (#1635).
    let ext = if is_dxf {
        "dxf"
    } else if f.starts_with("DWT") {
        "dwt"
    } else {
        "dwg"
    };
    let version = if f.contains("2013") {
        DxfVersion::AC1027
    } else if f.contains("2010") {
        DxfVersion::AC1024
    } else if f.contains("2007") {
        DxfVersion::AC1021
    } else if f.contains("2004") {
        DxfVersion::AC1018
    } else if f.contains("2000") {
        DxfVersion::AC1015
    } else if f.contains("R14") {
        DxfVersion::AC1014
    } else {
        DxfVersion::AC1032
    }; // 2018
    (ext, version)
}

/// Parse an explicit automation/CLI target version without silently falling
/// back to a newer format. Accepts either release names (`R14`, `2000`, …)
/// or their DXF codes (`AC1014`, `AC1015`, …).
pub fn parse_target_version(value: &str) -> Result<codec::DxfVersion, String> {
    use codec::DxfVersion;
    match value.trim().to_ascii_uppercase().as_str() {
        "R14" | "14" | "AC1014" => Ok(DxfVersion::AC1014),
        "2000" | "AC1015" => Ok(DxfVersion::AC1015),
        "2004" | "AC1018" => Ok(DxfVersion::AC1018),
        "2007" | "AC1021" => Ok(DxfVersion::AC1021),
        "2010" | "AC1024" => Ok(DxfVersion::AC1024),
        "2013" | "AC1027" => Ok(DxfVersion::AC1027),
        "2018" | "AC1032" => Ok(DxfVersion::AC1032),
        _ => Err(format!(
            "unsupported target version {value:?}; use R14, 2000, 2004, 2007, 2010, 2013 or 2018"
        )),
    }
}

/// Reverse of [`parse_save_format`]: the Save-dialog format string for a
/// version + DXF/DWG choice (e.g. `AC1018, is_dxf=false` -> `"DWG 2004"`).
/// Used to default the Save-As dropdown to the loaded file's version so a
/// round-trip preserves it instead of silently offering "DWG 2018".
pub fn format_for_version(version: codec::DxfVersion, is_dxf: bool) -> String {
    use codec::DxfVersion::*;
    let year = match version {
        AC1032 => "2018",
        AC1027 => "2013",
        AC1024 => "2010",
        AC1021 => "2007",
        AC1018 => "2004",
        AC1015 => "2000",
        AC1014 => "R14",
        _ => "2018",
    };
    format!("{} {}", if is_dxf { "DXF" } else { "DWG" }, year)
}

/// Count of unsupported "raw passthrough" objects/entities — AEC / application
/// objects with no native representation, kept only as verbatim source-version
/// bytes — that would be DROPPED when saving `doc` to `target_version` (or to
/// DXF). Returns 0 for a same-version DWG save, where they round-trip verbatim.
/// Used to warn the user before a lossy Save-As.
pub fn dropped_on_save_count(
    doc: &codec::CadDocument,
    target_version: codec::DxfVersion,
    is_dxf: bool,
) -> usize {
    // Native objects whose class the save cannot declare are left out of any
    // DWG save, same version included.
    let class_left_out = if is_dxf { 0 } else { codec::DwgWriter::class_objects_left_out(doc) };
    if !is_dxf && doc.dwg_source_version == Some(target_version) {
        return class_left_out;
    }

    let mut n = class_left_out + doc
        .objects
        .values()
        .filter(|object| match object {
            codec::objects::ObjectType::Unknown {
                handle,
                type_name,
                raw_dxf_codes,
                raw_dwg_data,
                raw_dwg_version,
                ..
            } => {
                if is_dxf {
                    raw_dxf_codes.is_none()
                } else {
                    // Kept as a class-typed record built from its parts (see the writer).
                    let kept_as_class_record = raw_dwg_data.as_ref().is_some_and(|raw| {
                        doc.unknown_object_parts_for(*handle, type_name, raw.len(), target_version)
                            .is_some()
                    });
                    !kept_as_class_record
                        && (raw_dwg_data.is_none()
                            || raw_dwg_version.is_some_and(|source| source != target_version))
                }
            }
            _ => false,
        })
        .count();
    for e in doc.entities() {
        let dropped = match e {
            codec::EntityType::Unknown(entity) => {
                if is_dxf {
                    entity.raw_dxf_codes.is_none()
                } else {
                    entity.raw_dwg_data.is_none()
                        || entity
                            .dwg_source_version
                            .is_some_and(|source| source != target_version)
                }
            }
            _ => false,
        };
        if dropped {
            n += 1;
        }
    }
    // Before R2013 an associative action's parameters need an array action body to
    // live in (see `DwgWriter::associative_parameters_left_out`).
    if !is_dxf && target_version < codec::DxfVersion::AC1027 {
        n += codec::DwgWriter::associative_parameters_left_out(doc);
    }
    // Table, multileader and visual style records the older format cannot hold.
    if !is_dxf && target_version < codec::DxfVersion::AC1018 {
        n += codec::DwgWriter::style_records_left_out(doc, target_version);
    }
    n
}

/// Before overwriting `path`, copy the existing file to a sibling `<name>.bak`
/// so a faulty or accidental save can be recovered (#205). Best-effort: a
/// failed backup never blocks the save itself, and a failed copy leaves the
/// previous `.bak` in place.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn write_backup(path: &std::path::Path) {
    if let Some(staged) = stage_backup(path) {
        commit_backup(staged, path);
    }
}

/// Copy the drawing at `path` beside it under a staging name and sync the copy.
/// The copy becomes the `.bak` only through [`commit_backup`], so a save that
/// fails keeps the previous backup. `None` when there is nothing to back up or
/// the copy failed.
fn stage_backup(path: &Path) -> Option<PathBuf> {
    if !path.exists() {
        return None;
    }
    let staged = unique_sibling(path, "ocs-bak");
    let copied = std::fs::copy(path, &staged).and_then(|_| {
        std::fs::OpenOptions::new()
            .write(true)
            .open(&staged)?
            .sync_all()
    });
    if copied.is_err() {
        let _ = std::fs::remove_file(&staged);
        return None;
    }
    Some(staged)
}

/// Make a staged copy the drawing's `.bak`, replacing the previous backup.
fn commit_backup(staged: PathBuf, path: &Path) {
    if std::fs::rename(&staged, path.with_extension("bak")).is_err() {
        let _ = std::fs::remove_file(&staged);
    }
}

/// A name beside `path` that no other save or backup uses: the same stem with
/// the extension replaced by `tag`, a process id and a serial. The name does
/// not start with a dot, so a Samba share does not mark the result hidden.
fn unique_sibling(path: &Path, tag: &str) -> PathBuf {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    path.with_extension(format!("{tag}-{}-{serial}", std::process::id()))
}

/// Structured native-save failure. The UI needs the OS error category after
/// the worker completes so file-sharing violations can offer recovery actions
/// instead of being flattened into an opaque command-line string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SaveFailure {
    pub message: String,
    pub file_in_use: bool,
    pub externally_modified: bool,
}

impl SaveFailure {
    pub fn other(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file_in_use: false,
            externally_modified: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn file_in_use(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            file_in_use: true,
            externally_modified: false,
        }
    }

    fn replacing(path: &Path, error: std::io::Error) -> Self {
        Self {
            message: format!("replace {}: {error}", path.display()),
            file_in_use: replace_error_is_file_in_use(&error),
            externally_modified: false,
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn externally_modified(path: &Path) -> Self {
        Self {
            message: format!(
                "{} changed on disk after it was opened",
                path.display()
            ),
            file_in_use: false,
            externally_modified: true,
        }
    }
}

impl std::fmt::Display for SaveFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for SaveFailure {}

const SUPPORTED_SAVE_FORMATS: &str = ".dwg, .dxf, .dwt";

fn validate_save_extension(path: &Path) -> Result<(), SaveFailure> {
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    if matches!(extension.as_str(), "dwg" | "dxf" | "dwt" | "sv$") {
        return Ok(());
    }

    let requested = if extension.is_empty() {
        "<none>".to_string()
    } else {
        format!(".{extension}")
    };
    Err(SaveFailure::other(format!(
        "unsupported output format {requested}; supported formats: {SUPPORTED_SAVE_FORMATS}"
    )))
}

fn replace_error_is_file_in_use(error: &std::io::Error) -> bool {
    #[cfg(target_os = "windows")]
    {
        // ERROR_SHARING_VIOLATION / ERROR_LOCK_VIOLATION. ReplaceFileW returns
        // 32 for the common case where AutoCAD holds the DWG open (#498).
        windows_replace_error_is_file_in_use(error.raw_os_error())
    }
    #[cfg(not(target_os = "windows"))]
    {
        // Advisory locks normally do not block rename on Unix, but filesystems
        // may still report EBUSY or ETXTBSY for an active destination.
        matches!(error.raw_os_error(), Some(16 | 26))
    }
}

#[cfg(any(target_os = "windows", test))]
fn windows_replace_error_is_file_in_use(raw_os_error: Option<i32>) -> bool {
    matches!(raw_os_error, Some(32 | 33))
}

#[cfg(test)]
mod file_exchange_tests;

#[cfg(test)]
mod save_failure_tests {
    use super::{save_as_version, windows_replace_error_is_file_in_use};

    /// A native object whose class the save cannot declare is counted in the
    /// Save-As notice for every DWG target, the source version included.
    #[test]
    fn a_classless_object_is_counted_for_the_save_notice() {
        let mut doc = codec::CadDocument::new();
        doc.version = codec::DxfVersion::AC1027;
        doc.dwg_source_version = Some(codec::DxfVersion::AC1027);
        let mut field = codec::objects::Field::default();
        field.handle = doc.allocate_handle();
        doc.objects
            .insert(field.handle, codec::objects::ObjectType::Field(field));
        assert!(!doc.classes.contains("FIELD"));
        assert_eq!(super::dropped_on_save_count(&doc, codec::DxfVersion::AC1027, false), 1);
        assert_eq!(super::dropped_on_save_count(&doc, codec::DxfVersion::AC1032, false), 1);
    }

    #[test]
    fn issue_498_recognizes_windows_file_sharing_errors() {
        assert!(windows_replace_error_is_file_in_use(Some(32)));
        assert!(windows_replace_error_is_file_in_use(Some(33)));
        assert!(!windows_replace_error_is_file_in_use(Some(5)));
        assert!(!windows_replace_error_is_file_in_use(None));
    }

    #[test]
    fn unsupported_output_extension_is_rejected_before_write() {
        let path = std::env::temp_dir().join(format!(
            "ocs_unsupported_export_{}_{}.pdf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));

        let error = save_as_version(
            &codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
        )
        .unwrap_err();

        assert_eq!(
            error,
            "unsupported output format .pdf; supported formats: .dwg, .dxf, .dwt"
        );
        assert!(!path.exists(), "unsupported export created an output file");
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn external_change_prevents_atomic_replace() {
        let path = std::env::temp_dir().join(format!(
            "ocs_external_change_{}_{}.dwg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, b"old").unwrap();
        let expected = super::edit_lock::FileFingerprint::capture(&path).unwrap();
        std::fs::write(&path, b"new").unwrap();

        let error = super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            false,
            Some(expected),
            None,
        )
        .unwrap_err();

        assert!(error.externally_modified);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_file(path);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn external_path_replacement_prevents_atomic_replace() {
        let path = std::env::temp_dir().join(format!(
            "ocs_external_replace_{}_{}.dwg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let replacement = path.with_extension("replacement.dwg");
        std::fs::write(&path, b"old").unwrap();
        let expected = super::edit_lock::FileFingerprint::capture(&path).unwrap();
        let reader = std::fs::File::open(&path).unwrap();
        std::fs::write(&replacement, b"new").unwrap();
        std::fs::remove_file(&path).unwrap();
        std::fs::rename(&replacement, &path).unwrap();

        let error = super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            false,
            Some(expected),
            Some(reader),
        )
        .unwrap_err();

        assert!(error.externally_modified);
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let _ = std::fs::remove_file(path);
    }

    /// A `Write + Seek` sink that fails once `limit` bytes are written, or on
    /// flush: what a full disk does to the last buffered part of a drawing.
    struct FaultySink {
        bytes: std::io::Cursor<Vec<u8>>,
        limit: usize,
        fail_flush: bool,
    }

    impl FaultySink {
        fn new(limit: usize, fail_flush: bool) -> Self {
            Self {
                bytes: std::io::Cursor::new(Vec::new()),
                limit,
                fail_flush,
            }
        }
    }

    fn disk_full() -> std::io::Error {
        std::io::Error::new(std::io::ErrorKind::StorageFull, "No space left on device")
    }

    impl std::io::Write for FaultySink {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            if self.bytes.position() as usize + buf.len() > self.limit {
                return Err(disk_full());
            }
            self.bytes.write(buf)
        }

        fn flush(&mut self) -> std::io::Result<()> {
            if self.fail_flush {
                return Err(disk_full());
            }
            Ok(())
        }
    }

    impl std::io::Seek for FaultySink {
        fn seek(&mut self, pos: std::io::SeekFrom) -> std::io::Result<u64> {
            self.bytes.seek(pos)
        }
    }

    fn unique_drawing_path(stem: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ocs_{stem}_{}_{}.dwg",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// The DWG header is written last, after a seek back to the start, so the
    /// final bytes are the ones a buffered writer can lose. A failed flush must
    /// reach the caller; the same drawing into a healthy sink must succeed.
    #[test]
    fn dwg_writer_reports_a_failed_final_flush() {
        let mut doc = codec::CadDocument::new();
        doc.version = codec::DxfVersion::AC1032;
        let mut healthy = FaultySink::new(usize::MAX, false);
        codec::DwgWriter::write_to_writer(&mut healthy, &doc).expect("healthy sink");
        let total = healthy.bytes.get_ref().len();
        assert!(total > 0);

        let mut flush_fails = FaultySink::new(usize::MAX, true);
        assert!(codec::DwgWriter::write_to_writer(&mut flush_fails, &doc).is_err());
    }

    #[test]
    fn dwg_writer_reports_a_failed_last_write() {
        let mut doc = codec::CadDocument::new();
        doc.version = codec::DxfVersion::AC1032;
        let mut healthy = FaultySink::new(usize::MAX, false);
        codec::DwgWriter::write_to_writer(&mut healthy, &doc).expect("healthy sink");
        let total = healthy.bytes.get_ref().len();

        let mut short = FaultySink::new(total - 1, false);
        assert!(codec::DwgWriter::write_to_writer(&mut short, &doc).is_err());
    }

    /// A failed write leaves the drawing and its previous backup as they were,
    /// and no staged file behind.
    #[test]
    fn failed_staged_write_leaves_the_drawing_and_its_backup_untouched() {
        let path = unique_drawing_path("failed_write");
        let backup = path.with_extension("bak");
        std::fs::write(&path, b"old drawing").unwrap();
        std::fs::write(&backup, b"previous backup").unwrap();

        let mut staged_seen = None;
        let error = super::save_owned_as_version_inner(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            true,
            0.0,
            |_doc, staged| {
                // Part of the drawing reached the staged file before the disk filled.
                std::fs::write(staged, b"AC1032 partial").unwrap();
                staged_seen = Some(staged.to_path_buf());
                Err(super::SaveFailure::other("No space left on device"))
            },
            |_| Ok(()),
        )
        .unwrap_err();

        assert_eq!(error.message, "No space left on device");
        assert_eq!(std::fs::read(&path).unwrap(), b"old drawing");
        assert_eq!(std::fs::read(&backup).unwrap(), b"previous backup");
        assert!(!staged_seen.expect("writer ran").exists());
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(backup);
    }

    /// A staged copy that does not read back as a drawing fails the save before
    /// the replace: the staged file is removed, and the drawing and its backup
    /// stay as they were.
    #[test]
    fn a_staged_copy_that_does_not_read_back_keeps_the_drawing() {
        let path = unique_drawing_path("unreadable_stage");
        let backup = path.with_extension("bak");
        std::fs::write(&path, b"old drawing").unwrap();
        std::fs::write(&backup, b"previous backup").unwrap();

        let mut staged_seen = None;
        let error = super::save_owned_as_version_inner(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            true,
            0.0,
            |_doc, staged| {
                std::fs::write(staged, b"not a drawing at all").unwrap();
                staged_seen = Some(staged.to_path_buf());
                Ok(())
            },
            |_| Ok(()),
        )
        .unwrap_err();

        assert!(
            error.message.contains("does not read back as a drawing"),
            "{}",
            error.message
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"old drawing");
        assert_eq!(std::fs::read(&backup).unwrap(), b"previous backup");
        assert!(!staged_seen.expect("writer ran").exists());
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(backup);
    }

    /// A drawing saved through the atomic path reads back with the entities it
    /// was saved with: the read-back check passes and nothing is lost.
    #[test]
    fn a_saved_drawing_reads_back_with_its_entities() {
        let path = unique_drawing_path("readback_entities");
        let mut doc = codec::CadDocument::new();
        for x in 0..4 {
            doc.add_entity(codec::EntityType::Line(codec::entities::Line::from_points(
                codec::types::Vector3::new(f64::from(x), 0.0, 0.0),
                codec::types::Vector3::new(f64::from(x), 5.0, 0.0),
            )))
            .unwrap();
        }
        super::save_owned_as_version_atomic(
            doc,
            &path,
            codec::DxfVersion::AC1032,
            false,
            None,
            None,
        )
        .expect("save");

        let reopened = super::load_file(&path).expect("the saved drawing opens");
        assert_eq!(reopened.entities().count(), 4);
        let _ = std::fs::remove_file(path);
    }

    /// A successful save over an existing drawing keeps the drawing it replaced
    /// as the `.bak`, and the new file reads back as a drawing.
    #[test]
    fn successful_save_moves_the_replaced_drawing_to_the_backup() {
        let path = unique_drawing_path("save_backup");
        let backup = path.with_extension("bak");
        std::fs::write(&path, b"old drawing").unwrap();
        std::fs::write(&backup, b"previous backup").unwrap();

        super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            true,
            None,
            None,
        )
        .expect("save");

        assert_eq!(std::fs::read(&backup).unwrap(), b"old drawing");
        assert!(std::fs::read(&path).unwrap().starts_with(b"AC1032"));
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(backup);
    }

    /// A same-length edit in a region the sampled fingerprint skips, with the
    /// modification time restored, is still refused: the drawing is not replaced.
    #[test]
    fn save_refuses_a_same_length_external_edit_that_keeps_the_modification_time() {
        let path = unique_drawing_path("external_edit");
        let mut bytes = vec![0x41_u8; 300 * 1024];
        std::fs::write(&path, &bytes).unwrap();
        let modified = std::fs::metadata(&path).unwrap().modified().unwrap();
        let opened = crate::io::edit_lock::FileFingerprint::capture_whole(&path).unwrap();

        // Offset 100 KiB is outside the sampled windows of a 300 KiB file.
        bytes[100 * 1024] = 0x42;
        std::fs::write(&path, &bytes).unwrap();
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(modified)
            .unwrap();

        let result = super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            false,
            Some(opened),
            None,
        );

        assert!(result.is_err(), "the edit made outside the open is refused");
        assert_eq!(
            std::fs::read(&path).unwrap(),
            bytes,
            "the external edit is kept"
        );
        let _ = std::fs::remove_file(path);
    }

    /// The same save with the fingerprint taken at open goes through when the
    /// drawing has not changed.
    #[test]
    fn save_accepts_a_drawing_that_has_not_changed_since_it_was_opened() {
        let path = unique_drawing_path("unchanged_since_open");
        std::fs::write(&path, vec![0x41_u8; 300 * 1024]).unwrap();
        let opened = crate::io::edit_lock::FileFingerprint::capture_whole(&path).unwrap();

        super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            false,
            Some(opened),
            None,
        )
        .expect("an unchanged drawing saves");
        assert!(std::fs::read(&path).unwrap().starts_with(b"AC1032"));
        let _ = std::fs::remove_file(path);
    }

    /// A read-only drawing makes the replace fail. The save reports it, the
    /// drawing is unchanged, and the previous backup is kept.
    #[cfg(target_os = "windows")]
    #[test]
    fn failed_replace_keeps_the_previous_backup() {
        let path = unique_drawing_path("replace_fails");
        let backup = path.with_extension("bak");
        std::fs::write(&path, b"old drawing").unwrap();
        std::fs::write(&backup, b"previous backup").unwrap();
        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(true);
        std::fs::set_permissions(&path, permissions).unwrap();

        let result = super::save_owned_as_version_atomic(
            codec::CadDocument::new(),
            &path,
            codec::DxfVersion::AC1032,
            true,
            None,
            None,
        );

        let mut permissions = std::fs::metadata(&path).unwrap().permissions();
        permissions.set_readonly(false);
        std::fs::set_permissions(&path, permissions).unwrap();
        assert!(result.is_err(), "replacing a read-only drawing must fail");
        assert_eq!(std::fs::read(&path).unwrap(), b"old drawing");
        assert_eq!(std::fs::read(&backup).unwrap(), b"previous backup");
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(backup);
    }
}

// ── Plot Style Table ──────────────────────────────────────────────────────

/// Show a file-open dialog and load the selected CTB or STB file.
/// Pick a plot style table file and load it. `Ok(None)` when the picker was
/// cancelled; `Err` says why the chosen file could not be read. A table
/// picked from outside the plot styles folder is copied into it (unless a
/// file of that name is already there), so the dialog lists it from now on
/// and page setups naming it resolve after a restart.
/// Pick a `.lin` linetype definition file and return its text (#1588).
pub async fn pick_linetype_file() -> Option<String> {
    let handle = crate::sys::file_dialog()
        .set_title(crate::t!("Load Linetypes").as_ref())
        .add_filter(crate::t!("Linetype Files").as_ref(), &["lin", "LIN"])
        .pick_file()
        .await?;
    Some(String::from_utf8_lossy(&handle.read().await).into_owned())
}

pub async fn pick_plot_style() -> Result<Option<plot_style::PlotStyleTable>, String> {
    let dialog = crate::sys::file_dialog()
        .set_title(crate::t!("Load Plot Style Table").as_ref())
        .add_filter(crate::t!("Plot Style Tables").as_ref(), &["ctb", "CTB"])
        .add_filter(crate::t!("CTB Files").as_ref(), &["ctb", "CTB"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"]);
    #[cfg(not(target_arch = "wasm32"))]
    let dialog = match plot_style::ensure_plot_styles_dir() {
        Ok(dir) => dialog.set_directory(dir),
        Err(_) => dialog,
    };
    let Some(handle) = dialog.pick_file().await else {
        return Ok(None);
    };
    let path = crate::sys::handle_path(&handle);
    let table = plot_style::PlotStyleTable::load(&path)?;
    #[cfg(not(target_arch = "wasm32"))]
    if let (Ok(dir), Some(file_name)) = (plot_style::ensure_plot_styles_dir(), path.file_name()) {
        let destination = dir.join(file_name);
        let same_place = path.parent().is_some_and(|parent| {
            parent
                .canonicalize()
                .ok()
                .zip(dir.canonicalize().ok())
                .is_some_and(|(a, b)| a == b)
        });
        if !same_place && !destination.exists() {
            let _ = std::fs::copy(&path, &destination);
        }
    }
    Ok(Some(table))
}

// ── Image file picker ─────────────────────────────────────────────────────

/// Show a file-open dialog for raster images and decode the selected file.
/// Returns `(path, pixel_width, pixel_height)` or an error string.
pub async fn pick_image_file() -> Result<(PathBuf, u32, u32), String> {
    let handle = crate::sys::file_dialog()
        .set_title(crate::t!("Select Image File").as_ref())
        .add_filter(crate::t!("Images").as_ref(), &["png", "jpg", "jpeg", "bmp", "tiff", "tif"])
        .add_filter(crate::t!("PNG").as_ref(), &["png"])
        .add_filter(crate::t!("JPEG").as_ref(), &["jpg", "jpeg"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"])
        .pick_file()
        .await
        .ok_or_else(|| "Cancelled".to_string())?;
    let path = crate::sys::handle_path(&handle);
    let img = image::open(&path).map_err(|e| e.to_string())?;
    let (w, h) = image::GenericImageView::dimensions(&img);
    Ok((path, w, h))
}

/// Pick an image file and prepare it for embedding (IMAGEEMBED). The bytes
/// are read before returning so the OLE2FRAME payload is ready to place.
pub async fn pick_embedded_image_file() -> Result<ole_embed::EmbeddedImage, String> {
    let handle = crate::sys::file_dialog()
        .set_title(crate::t!("Select Image File").as_ref())
        .add_filter(crate::t!("Images").as_ref(), &["png", "jpg", "jpeg", "bmp", "tiff", "tif"])
        .add_filter(crate::t!("PNG").as_ref(), &["png"])
        .add_filter(crate::t!("JPEG").as_ref(), &["jpg", "jpeg"])
        .add_filter(crate::t!("All Files").as_ref(), &["*"])
        .pick_file()
        .await
        .ok_or_else(|| "Cancelled".to_string())?;
    let name = handle.file_name();
    let bytes = handle.read().await;
    ole_embed::EmbeddedImage::from_bytes(name, bytes)
}

/// The version a save writes. The DWG writer has no R12 (AC1009) layout, so an
/// R12 drawing saved as DWG takes the version a new drawing is created in
/// (AutoCAD 2018), as AutoCAD does with its R12-era drawings. DXF keeps the
/// requested version.
pub fn save_version(requested: codec::DxfVersion, dwg: bool) -> codec::DxfVersion {
    match requested {
        codec::DxfVersion::AC1009 if dwg => codec::DxfVersion::AC1032,
        other => other,
    }
}

/// The message a DXF save of an R12 (AC1009) drawing is refused with. TYREX writes
/// no R12 structure: under that label it would write R13 structure, so the save
/// is refused instead (the R12 writer is a separate follow-up).
pub const DXF_R12_SAVE_REFUSAL: &str = "DXF R12 is not supported; save as R2000 or later";

/// Refuses a DXF save at AC1009 before anything is written.
fn refuse_dxf_r12(version: codec::DxfVersion, dwg: bool) -> Result<(), String> {
    if !dwg && version == codec::DxfVersion::AC1009 {
        return Err(DXF_R12_SAVE_REFUSAL.to_string());
    }
    Ok(())
}

/// Whether `path` is written in the DWG format: a DWG, a DWG template, or a
/// `.sv$` recovery copy (AutoCAD writes that one as a DWG too).
pub fn is_dwg_path(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        ext.eq_ignore_ascii_case("dwg")
            || ext.eq_ignore_ascii_case("dwt")
            || ext.eq_ignore_ascii_case("sv$")
    })
}

/// Save `doc` to `path` with the given DXF version, overriding `doc.version`.
/// Format is auto-detected from the extension (dwg / dxf). Returns the notices
/// for anything the saved copy left out (see `CadDocument::prune_for_save`);
/// the open document is not changed.
pub fn save_as_version(
    doc: &CadDocument,
    path: &Path,
    version: codec::DxfVersion,
) -> Result<Vec<String>, String> {
    let clone_started = iced::time::Instant::now();
    let snapshot = doc.clone();
    let clone_ms = clone_started.elapsed().as_secs_f64() * 1000.0;
    save_owned_as_version_inner(
        snapshot,
        path,
        version,
        false,
        clone_ms,
        write_drawing_file,
        |_| Ok(()),
    )
    .map_err(|error| error.to_string())
}

/// Save an owned document snapshot. Preparation, serialization, compression and
/// disk I/O can therefore run on a worker without borrowing live editor state.
/// Output is written beside the destination and atomically renamed only after a
/// complete file exists, so a failed save cannot truncate the previous drawing.
#[cfg(not(target_arch = "wasm32"))]
pub fn save_owned_as_version_atomic(
    doc: CadDocument,
    path: &Path,
    version: codec::DxfVersion,
    backup: bool,
    expected_fingerprint: Option<edit_lock::FileFingerprint>,
    verify_reader: Option<std::fs::File>,
) -> Result<Vec<String>, SaveFailure> {
    save_owned_as_version_inner(
        doc,
        path,
        version,
        backup,
        0.0,
        write_drawing_file,
        move |path| {
            let Some(expected) = expected_fingerprint else {
                return Ok(());
            };
            // The save-time check hashes every byte: a same-length rewrite in a
            // region the sampled fingerprint does not cover is still refused.
            let current = match verify_reader {
                Some(mut file) => match edit_lock::path_matches_file(path, &file) {
                    Ok(true) => edit_lock::FileFingerprint::capture_whole_from(&mut file),
                    Ok(false) | Err(_) => return Err(SaveFailure::externally_modified(path)),
                },
                None => edit_lock::FileFingerprint::capture_whole(path),
            };
            match current {
                Ok(current) if current == expected => Ok(()),
                _ => Err(SaveFailure::externally_modified(path)),
            }
        },
    )
}

fn save_owned_as_version_inner<W, F>(
    mut doc: CadDocument,
    path: &Path,
    version: codec::DxfVersion,
    backup: bool,
    clone_ms: f64,
    write_staged: W,
    before_replace: F,
) -> Result<Vec<String>, SaveFailure>
where
    W: FnOnce(&CadDocument, &Path) -> Result<(), SaveFailure>,
    F: FnOnce(&Path) -> Result<(), SaveFailure>,
{
    validate_save_extension(path)?;
    refuse_dxf_r12(version, is_dwg_path(path)).map_err(SaveFailure::other)?;
    let perf = crate::perf::enabled();
    let total_started = iced::time::Instant::now();
    doc.version = save_version(version, is_dwg_path(path));
    let styles_started = iced::time::Instant::now();
    sync_current_styles_on_save(&mut doc);
    let styles_ms = styles_started.elapsed().as_secs_f64() * 1000.0;
    let dimensions_started = iced::time::Instant::now();
    crate::modules::draw::modify::explode::bake_dimension_blocks(&mut doc);
    // An anonymous dynamic copy that no reference uses is not saved.
    doc.prune_unused_dynamic_copies();
    crate::entities::dimension::store_measurements_for_save(&mut doc);
    crate::entities::text_start::store_text_starts_for_save(&mut doc)
        .map_err(SaveFailure::other)?;
    let mut notices: Vec<String> = Vec::new();
    if is_dwg_path(path) {
        // A layer the entities use but the table lacks is added to the DWG copy
        // (not moved to layer 0), and the save says so once.
        let added = codec::DwgWriter::entity_layers_added_on_save(&doc);
        if !added.is_empty() {
            let names = added
                .iter()
                .map(|name| format!("\"{name}\""))
                .collect::<Vec<_>>()
                .join(", ");
            notices.push(format!(
                "Layers used by objects but missing from the layer table were added to the saved DWG: {names}."
            ));
        }
    }
    // What this format cannot write faithfully is left out of the copy.
    notices.extend(doc.prune_for_save().notice().into_iter());
    // Every record the copy writes gets a real handle first: AutoCAD refuses a
    // record under handle 0, and a creation path may have added one without it.
    doc.assign_null_handles_for_save();
    let dimensions_ms = dimensions_started.elapsed().as_secs_f64() * 1000.0;
    let temp_path = save_temp_path(path);
    let write_started = iced::time::Instant::now();
    if let Err(error) = write_staged(&doc, &temp_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    if let Err(error) = before_replace(path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    // The staged file must read back as a drawing before it takes the place of
    // the one there: a copy that does not parse never replaces a good drawing.
    if let Err(error) = verify_staged_drawing(&temp_path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(error);
    }
    // The previous drawing is copied before the replace, but the copy only
    // becomes the `.bak` after the replace succeeds: a failed save keeps the
    // previous backup.
    let staged_backup = if backup { stage_backup(path) } else { None };
    if let Err(error) = replace_save_file(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        if let Some(staged) = staged_backup {
            let _ = std::fs::remove_file(staged);
        }
        return Err(SaveFailure::replacing(path, error));
    }
    if let Some(staged) = staged_backup {
        commit_backup(staged, path);
    }
    if perf {
        crate::perf_record!(
            "[perf] save total={:.1}ms clone={:.1} styles={:.1} dimensions={:.1} write={:.1} entities={} objects={} path={}",
            total_started.elapsed().as_secs_f64() * 1000.0,
            clone_ms,
            styles_ms,
            dimensions_ms,
            write_started.elapsed().as_secs_f64() * 1000.0,
            doc.entities().count(),
            doc.objects.len(),
            path.display(),
        );
    }
    Ok(notices)
}

/// Write `doc` to `staged` in the format its extension names: `.dxf` as DXF,
/// anything else as DWG. The writers flush and sync the file, so a failed
/// write is reported here before the previous drawing is replaced.
fn write_drawing_file(doc: &CadDocument, staged: &Path) -> Result<(), SaveFailure> {
    let is_dxf = staged
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("dxf"));
    let result = if is_dxf {
        DxfWriter::new(doc)
            .write_to_file(staged)
            .map_err(|e| e.to_string())
    } else {
        DwgWriter::write_to_file(staged, doc).map_err(|e| e.to_string())
    };
    result.map_err(SaveFailure::other)
}

/// Read a staged drawing back with the reader that opens drawings (`load_bytes`:
/// DWG and DXF alike). A copy that does not parse fails the save, so the
/// original is kept. The read costs about as much as the parse on open.
#[cfg(not(target_arch = "wasm32"))]
fn verify_staged_drawing(staged: &Path) -> Result<(), SaveFailure> {
    let name = staged
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let bytes = std::fs::read(staged).map_err(|error| {
        SaveFailure::other(format!(
            "the saved copy could not be read back ({error}); the drawing was not replaced"
        ))
    })?;
    load_bytes(&name, bytes).map(drop).map_err(|error| {
        SaveFailure::other(format!(
            "the saved copy does not read back as a drawing ({error}); the drawing was not replaced"
        ))
    })
}

/// Web saves write no staged file on disk, so there is nothing to read back.
#[cfg(target_arch = "wasm32")]
fn verify_staged_drawing(_staged: &Path) -> Result<(), SaveFailure> {
    Ok(())
}

/// The sibling name a save stages its file under before it replaces `path`.
pub(crate) fn save_temp_path(path: &Path) -> PathBuf {
    static SERIAL: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let serial = SERIAL.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let stem = path
        .file_stem()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "drawing".to_string());
    let extension = path
        .extension()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "dwg".to_string());
    let name = format!(
        ".{stem}.ocs-save-{}-{serial}.{extension}",
        std::process::id()
    );
    path.parent().unwrap_or_else(|| Path::new(".")).join(name)
}

/// Write a file that replaces `path` only once it is complete: `write` fills a
/// sibling temp file, which is synced and then renamed over `path`. A write that
/// fails leaves the earlier `path` as it was and removes the temp file.
#[cfg(not(target_arch = "wasm32"))]
pub fn write_file_atomically(
    path: &Path,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let temp_path = save_temp_path(path);
    let result = (|| {
        let mut file = std::fs::File::create(&temp_path)?;
        write(&mut file)?;
        file.sync_all()?;
        drop(file);
        replace_save_file(&temp_path, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&temp_path);
    }
    result
}

/// Move a finished `temp_path` over `path`, keeping the hidden attribute of the
/// drawing it replaces.
#[cfg(not(target_os = "windows"))]
pub(crate) fn replace_save_file(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    std::fs::rename(temp_path, path)?;
    // The rename is a change to the directory entry: without syncing the
    // directory a power loss can revert it, leaving the previous drawing in place.
    // Some file systems do not support a directory sync; the rename has already
    // happened, so that case is not reported as a failed save.
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        if let Ok(directory) = std::fs::File::open(parent) {
            let _ = directory.sync_all();
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
pub(crate) fn replace_save_file(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
    // The temp name starts with a dot, and a Samba share stores such files
    // as Hidden; that attribute rides the rename onto the drawing. Only a
    // drawing that was hidden before the save stays hidden. (#1414)
    let was_hidden = std::fs::metadata(path)
        .is_ok_and(|meta| meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0);
    replace_save_file_inner(temp_path, path)?;
    if !was_hidden {
        if let Ok(meta) = std::fs::metadata(path) {
            let attributes = meta.file_attributes();
            if attributes & FILE_ATTRIBUTE_HIDDEN != 0 {
                use std::os::windows::ffi::OsStrExt;
                let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
                unsafe {
                    windows_sys::Win32::Storage::FileSystem::SetFileAttributesW(
                        wide.as_ptr(),
                        attributes & !FILE_ATTRIBUTE_HIDDEN,
                    );
                }
            }
        }
    }
    Ok(())
}

#[cfg(target_os = "windows")]
fn replace_save_file_inner(temp_path: &Path, path: &Path) -> std::io::Result<()> {
    if !path.exists() {
        return std::fs::rename(temp_path, path);
    }
    use std::os::windows::ffi::OsStrExt;
    let replaced: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let replacement: Vec<u16> = temp_path
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect();
    let ok = unsafe {
        windows_sys::Win32::Storage::FileSystem::ReplaceFileW(
            replaced.as_ptr(),
            replacement.as_ptr(),
            std::ptr::null(),
            0,
            std::ptr::null(),
            std::ptr::null(),
        )
    };
    if ok == 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(())
    }
}

/// Save using the document's existing version.
pub fn save(doc: &CadDocument, path: &Path) -> Result<Vec<String>, String> {
    save_as_version(doc, path, doc.version)
}

/// Serialize a document to an in-memory byte buffer, format chosen by `ext`
/// (`dxf` → DXF, anything else → DWG) at the given DXF version (overriding
/// `doc.version`). Used by the web build, which hands the bytes to a browser
/// download instead of writing a path — the byte-buffer counterpart to
/// [`save_as_version`].
#[allow(dead_code)] // web/wasm build only; unused in the native target
pub fn save_to_bytes(
    doc: &CadDocument,
    ext: &str,
    version: codec::DxfVersion,
) -> Result<Vec<u8>, String> {
    refuse_dxf_r12(version, !ext.eq_ignore_ascii_case("dxf"))?;
    let perf = crate::perf::enabled();
    let total_started = iced::time::Instant::now();
    let clone_started = iced::time::Instant::now();
    let mut doc = doc.clone();
    let clone_ms = clone_started.elapsed().as_secs_f64() * 1000.0;
    doc.version = save_version(version, ext.eq_ignore_ascii_case("dwg"));
    let styles_started = iced::time::Instant::now();
    sync_current_styles_on_save(&mut doc);
    let styles_ms = styles_started.elapsed().as_secs_f64() * 1000.0;
    let dimensions_started = iced::time::Instant::now();
    crate::modules::draw::modify::explode::bake_dimension_blocks(&mut doc);
    // An anonymous dynamic copy that no reference uses is not saved.
    doc.prune_unused_dynamic_copies();
    crate::entities::dimension::store_measurements_for_save(&mut doc);
    crate::entities::text_start::store_text_starts_for_save(&mut doc)?;
    let dimensions_ms = dimensions_started.elapsed().as_secs_f64() * 1000.0;
    let write_started = iced::time::Instant::now();
    let result = match ext.to_lowercase().as_str() {
        "dxf" => DxfWriter::new(&doc).write_to_vec().map_err(|e| e.to_string()),
        _ => {
            let mut buf = std::io::Cursor::new(Vec::new());
            DwgWriter::write_to_writer(&mut buf, &doc).map_err(|e| e.to_string())?;
            Ok(buf.into_inner())
        }
    };
    if perf {
        let bytes = result.as_ref().map_or(0, Vec::len);
        crate::perf_record!(
            "[perf] save-bytes total={:.1}ms clone={:.1} styles={:.1} dimensions={:.1} write={:.1} bytes={} entities={} objects={}",
            total_started.elapsed().as_secs_f64() * 1000.0,
            clone_ms,
            styles_ms,
            dimensions_ms,
            write_started.elapsed().as_secs_f64() * 1000.0,
            bytes,
            doc.entities().count(),
            doc.objects.len(),
        );
    }
    result
}


// ── Post-load fixups ──────────────────────────────────────────────────────

// Resolve the current text / dimension / multiline style from the handle the
// DWG header stores into the *name* the app reads. DXF stores these as names
// directly ($TEXTSTYLE / $DIMSTYLE / $CMLSTYLE), but DWG only stores handles,
// so without this the current-style markers (and any code keyed on the name)
// fall back to "Standard". Only overrides when the handle resolves, leaving the
// DXF-provided names intact.
fn fix_current_style_names(doc: &mut CadDocument) {
    use codec::objects::ObjectType;

    let h = doc.header.current_text_style_handle;
    if h.is_valid() {
        if let Some(name) = doc.text_styles.iter().find(|s| s.handle == h).map(|s| s.name.clone()) {
            doc.header.current_text_style_name = name;
        }
    }
    let h = doc.header.current_dimstyle_handle;
    if h.is_valid() {
        if let Some(name) = doc.dim_styles.iter().find(|s| s.handle == h).map(|s| s.name.clone()) {
            doc.header.current_dimstyle_name = name;
        }
    }
    let h = doc.header.current_multiline_style_handle;
    if h.is_valid() {
        if let Some(name) = doc.objects.values().find_map(|o| match o {
            ObjectType::MLineStyle(s) if s.handle == h => Some(s.name.clone()),
            _ => None,
        }) {
            doc.header.multiline_style = name;
        }
    }

    // Current table / multileader style. DXF carries these as $CTABLESTYLE /
    // $CMLEADERSTYLE header vars (already read). DWG has no header field for
    // them — they live in the variable dictionary as DICTIONARYVAR entries
    // keyed "CTABLESTYLE" / "CMLEADERSTYLE". Resolve from there when present;
    // a missing entry simply leaves the existing value untouched.
    if let Some(v) = vardict_value(doc, "CTABLESTYLE") {
        if !v.is_empty() {
            doc.header.current_table_style_name = v;
        }
    }
    if let Some(v) = vardict_value(doc, "CMLEADERSTYLE") {
        if !v.is_empty() {
            doc.header.current_mleader_style_name = v;
        }
    }
    adopt_model_space_linetype_scaling(doc);
    reflect_sketch_settings(doc);
}

/// MSLTSCALE is kept in the variable dictionary: AutoCAD 2018+ writes it there
/// in DXF and DWG alike, with no header variable. Mirror it into the header on
/// load; a missing or non-numeric entry is AutoCAD's default, 1 (on).
pub(crate) fn adopt_model_space_linetype_scaling(doc: &mut CadDocument) {
    doc.header.model_space_linetype_scaling = vardict_value(doc, "MSLTSCALE")
        .and_then(|value| value.trim().parse::<i64>().ok())
        .map_or(true, |value| value != 0);
}

/// Find the handle of the `DictionaryVariable` registered under `name` in any
/// of the document's dictionaries (the variable dictionary).
fn vardict_handle(doc: &CadDocument, name: &str) -> Option<codec::Handle> {
    use codec::objects::ObjectType;
    doc.objects.values().find_map(|o| {
        let entries = match o {
            ObjectType::Dictionary(d) => &d.entries,
            ObjectType::DictionaryWithDefault(d) => &d.entries,
            _ => return None,
        };
        entries
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, h)| *h)
    })
}

/// Look up a system-variable value stored in the document's variable
/// dictionary.
fn vardict_value(doc: &CadDocument, name: &str) -> Option<String> {
    use codec::objects::ObjectType;
    let handle = vardict_handle(doc, name)?;
    match doc.objects.get(&handle) {
        Some(ObjectType::DictionaryVariable(v)) => Some(v.value.clone()),
        _ => None,
    }
}

pub(crate) fn drawing_variable(doc: &CadDocument, name: &str) -> Option<String> {
    vardict_value(doc, name)
}

fn reflect_sketch_settings(doc: &mut CadDocument) {
    let sketch_type = vardict_value(doc, "SKPOLY")
        .and_then(|value| value.parse::<i16>().ok())
        .unwrap_or(doc.header.sketch_type)
        .clamp(0, 2);
    let increment = vardict_value(doc, "SKETCHINC")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && *value > 0.0)
        .unwrap_or(doc.header.sketch_increment);
    let tolerance = vardict_value(doc, "SKTOLERANCE")
        .and_then(|value| value.parse::<f64>().ok())
        .filter(|value| value.is_finite() && (0.0..=1.0).contains(value))
        .unwrap_or(doc.header.sketch_tolerance);
    doc.header.sketch_type = sketch_type;
    doc.header.sketch_increment = if increment.is_finite() && increment > 0.0 {
        increment
    } else {
        0.1
    };
    doc.header.sketch_tolerance = if tolerance.is_finite() {
        tolerance.clamp(0.0, 1.0)
    } else {
        0.5
    };
}

/// Write a drawing variable, creating the variable dictionary and record when
/// needed so new drawings preserve the value too.
pub(crate) fn set_drawing_variable(doc: &mut CadDocument, name: &str, value: &str) {
    use codec::objects::{Dictionary, DictionaryVariable, ObjectType};
    if let Some(h) = vardict_handle(doc, name) {
        if let Some(ObjectType::DictionaryVariable(v)) = doc.objects.get_mut(&h) {
            v.value = value.to_string();
        }
        return;
    }

    let root = crate::scene::annotative::root_named_dict_handle(doc);
    let variable_dictionary = crate::scene::annotative::as_dict(doc, root)
        .and_then(|dictionary| dictionary.get("AcDbVariableDictionary"))
        .filter(|handle| {
            matches!(doc.objects.get(handle), Some(ObjectType::Dictionary(_)))
        })
        .unwrap_or_else(|| {
            let handle = doc.allocate_handle();
            let mut dictionary = Dictionary::new();
            dictionary.handle = handle;
            dictionary.owner = root;
            doc.objects
                .insert(handle, ObjectType::Dictionary(dictionary));
            if let Some(ObjectType::Dictionary(root_dictionary)) = doc.objects.get_mut(&root) {
                root_dictionary.add_entry("AcDbVariableDictionary", handle);
            }
            handle
        });

    let handle = doc.allocate_handle();
    let mut variable = DictionaryVariable::new(name, value);
    variable.handle = handle;
    variable.owner_handle = variable_dictionary;
    doc.objects
        .insert(handle, ObjectType::DictionaryVariable(variable));
    if let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get_mut(&variable_dictionary) {
        dictionary.add_entry(name, handle);
    }
}

pub(crate) fn set_sketch_settings(
    doc: &mut CadDocument,
    sketch_type: i16,
    increment: f64,
    tolerance: f64,
) {
    let sketch_type = sketch_type.clamp(0, 2);
    let increment = if increment.is_finite() && increment > 0.0 {
        increment
    } else {
        0.1
    };
    let tolerance = if tolerance.is_finite() {
        tolerance.clamp(0.0, 1.0)
    } else {
        0.5
    };
    doc.header.sketch_type = sketch_type;
    doc.header.sketch_increment = increment;
    doc.header.sketch_tolerance = tolerance;
    set_drawing_variable(doc, "SKPOLY", &sketch_type.to_string());
    set_drawing_variable(doc, "SKETCHINC", &increment.to_string());
    set_drawing_variable(doc, "SKTOLERANCE", &tolerance.to_string());
}

/// The layout tab that was active when the drawing was saved — the `CTAB`
/// system variable (stored in the variable dictionary as a `DICTIONARYVAR`).
/// `None` when the file recorded no current tab.
pub fn saved_active_layout(doc: &CadDocument) -> Option<String> {
    vardict_value(doc, "CTAB").filter(|s| !s.is_empty())
}

/// Record `name` as the active layout tab (`CTAB`) so the next save round-trips
/// which space was open. Updates the existing `CTAB` variable in place, or
/// creates one under the root named-object dictionary when the drawing never
/// carried it (e.g. a document authored here from scratch) — otherwise the exact
/// paper layout would be lost and reopening fell back to the first paper tab.
pub fn set_saved_active_layout(doc: &mut CadDocument, name: &str) {
    set_drawing_variable(doc, "CTAB", name);
}

/// Materialise the current-style choices into their format-specific storage
/// before saving, treating the current-style *names* as the single source of
/// truth:
///
/// * text / dim / multiline live in the DWG header as **handles** — the writer
///   keeps a stored handle if it's still valid and otherwise falls back to
///   "Standard", so a Set Current change (which only updates the name) would be
///   lost. Re-resolve the handle from the name here so the change persists.
/// * table / multileader live in the **variable dictionary** (DICTIONARYVAR).
///
/// DXF additionally writes its own header vars from the names, so this keeps
/// every representation consistent.
fn sync_current_styles_on_save(doc: &mut CadDocument) {
    use codec::objects::ObjectType;

    // The renderer uses a closed filled arrow when a referenced block is
    // missing. Persist that same default instead of a dangling hard pointer:
    // Rhino otherwise drops every dimension using the affected DIMSTYLE.
    let block_handles: rustc_hash::FxHashSet<_> =
        doc.block_records.iter().map(|record| record.handle).collect();
    for style in doc.dim_styles.iter_mut() {
        for handle in [
            &mut style.dimblk,
            &mut style.dimblk1,
            &mut style.dimblk2,
            &mut style.dimldrblk,
        ] {
            if !handle.is_null() && !block_handles.contains(handle) {
                *handle = codec::Handle::NULL;
            }
        }
    }

    let th = doc
        .text_styles
        .get(&doc.header.current_text_style_name)
        .map(|s| s.handle);
    if let Some(h) = th {
        doc.header.current_text_style_handle = h;
    }
    let dh = doc
        .dim_styles
        .get(&doc.header.current_dimstyle_name)
        .map(|s| s.handle);
    if let Some(h) = dh {
        doc.header.current_dimstyle_handle = h;
    }
    let mname = doc.header.multiline_style.clone();
    let mh = doc.objects.values().find_map(|o| match o {
        ObjectType::MLineStyle(s) if s.name.eq_ignore_ascii_case(&mname) => Some(s.handle),
        _ => None,
    });
    if let Some(h) = mh {
        doc.header.current_multiline_style_handle = h;
    }

    let table = doc.header.current_table_style_name.clone();
    let mleader = doc.header.current_mleader_style_name.clone();
    set_drawing_variable(doc, "CTABLESTYLE", &table);
    set_drawing_variable(doc, "CMLEADERSTYLE", &mleader);
    let annotation = doc.header.current_annotation_scale.clone();
    set_drawing_variable(doc, "CANNOSCALE", &annotation);
    let sketch_type = doc.header.sketch_type;
    let increment = doc.header.sketch_increment;
    let tolerance = doc.header.sketch_tolerance;
    set_sketch_settings(doc, sketch_type, increment, tolerance);
}

// ── Corrupt-entity guard ──────────────────────────────────────────────────
//
// opencadcodec's DWG parser occasionally desynchronises on certain files and
// produces entities with garbage fields: non-unit normals (components in
// 1e200+), nonsensical vertex counts (e.g. 100000), or infinite/NaN
// coordinates.  Tessellating such entities triggers huge allocations and
// numerical blow-ups in the wire pipeline.
//
// `purge_corrupt_entities` scans the document and removes any entity that
// fails a cheap sanity check, returning the number dropped so the caller can
// surface it to the UI / log.
//
// Keep valid degenerate geometry: dropping it would trigger strict-open recovery.

fn finite_unit_normal(n: &codec::types::Vector3) -> bool {
    let (x, y, z) = (n.x, n.y, n.z);
    if !x.is_finite() || !y.is_finite() || !z.is_finite() {
        return false;
    }
    let mag2 = x * x + y * y + z * z;
    // Accept anything within ~10% of unit length. Real files sometimes
    // store slightly denormalised normals from rounding.
    (mag2 - 1.0).abs() < 0.21
}

fn finite_coord(v: f64) -> bool {
    v.is_finite() && v.abs() < 1.0e12
}

fn finite_vec3(v: &codec::types::Vector3) -> bool {
    finite_coord(v.x) && finite_coord(v.y) && finite_coord(v.z)
}

/// Returns true if the entity looks like parser garbage and should be dropped.
///
/// Polylines are judged by their values, never by their vertex count: survey
/// and contour drawings carry polylines with 100,000 vertices and more.
pub(crate) fn is_entity_corrupt(e: &EntityType) -> bool {
    use codec::entities::EntityType as E;
    match e {
        E::LwPolyline(p) => {
            !finite_unit_normal(&p.normal)
                || !finite_coord(p.elevation)
                || p.elevation.abs() > 1.0e10
                || !finite_coord(p.thickness)
                || p.thickness.abs() > 1.0e10
                || p.vertices.iter().any(|v| {
                    !finite_coord(v.location.x)
                        || !finite_coord(v.location.y)
                        || !finite_coord(v.bulge)
                        || !finite_coord(v.start_width)
                        || !finite_coord(v.end_width)
                })
        }
        E::Polyline2D(p) => {
            !finite_unit_normal(&p.normal)
                || !finite_coord(p.elevation)
                || p.elevation.abs() > 1.0e10
                || !finite_coord(p.thickness)
                || p.thickness.abs() > 1.0e10
                || p.vertices.iter().any(|v| {
                    !finite_vec3(&v.location)
                        || !finite_coord(v.bulge)
                        || !finite_coord(v.start_width)
                        || !finite_coord(v.end_width)
                })
        }
        E::Polyline3D(p) => p.vertices.iter().any(|v| !finite_vec3(&v.position)),
        E::Polyline(p) => p.vertices.iter().any(|v| !finite_vec3(&v.location)),
        E::Line(l) => !finite_vec3(&l.start) || !finite_vec3(&l.end),
        // Zero-radius curves are valid and have bounded kernel tessellation.
        E::Circle(c) => {
            !finite_vec3(&c.center) || !finite_coord(c.radius) || c.radius.abs() > 1.0e10
        }
        E::Arc(a) => {
            !finite_vec3(&a.center)
                || !finite_coord(a.radius)
                || !a.start_angle.is_finite()
                || !a.end_angle.is_finite()
                || a.radius.abs() > 1.0e10
                || !finite_unit_normal(&a.normal)
        }
        E::Ellipse(e) => {
            !finite_vec3(&e.center)
                || !finite_vec3(&e.major_axis)
                || !e.start_parameter.is_finite()
                || !e.end_parameter.is_finite()
                || (e.end_parameter - e.start_parameter).abs() < 1.0e-9
                || {
                    let m2 = e.major_axis.x * e.major_axis.x
                        + e.major_axis.y * e.major_axis.y
                        + e.major_axis.z * e.major_axis.z;
                    !m2.is_finite() || m2 < 1.0e-20 || m2 > 1.0e20
                }
                || !e.minor_axis_ratio.is_finite()
                || e.minor_axis_ratio.abs() < 1.0e-10
        }
        E::Spline(s) => {
            // No fixed count cap: a spline with any number of control points is
            // kept. A count its record cannot hold is damage, and the DWG reader
            // reports it (see `read_count`). What is rejected here is what the
            // kernel cannot build: non-finite control points, or a knot vector
            // that is non-finite, non-monotonic, or the wrong length (the kernel
            // requires `knots.len() == ctrl.len() + degree + 1`).
            let n = s.control_points.len();
            let degree_bad = s.degree < 1;
            let deg = s.degree.max(0) as usize;
            let compact_periodic_knots = s.flags.periodic && s.knots.len() == n.saturating_add(1);
            let knots_bad = !s.knots.is_empty()
                && (s.knots.iter().any(|k| !k.is_finite())
                    || s.knots.windows(2).any(|w| w[1] < w[0])
                    || (!compact_periodic_knots && s.knots.len() != n + deg + 1));
            // A single control point with no knots and no fit points cannot
            // form a curve, and no knot vector exists for it.
            let lone_point = n == 1 && s.knots.is_empty() && s.fit_points.is_empty();
            degree_bad
                || lone_point
                || s.control_points.iter().any(|p| !finite_vec3(p))
                || knots_bad
        }
        _ => false,
    }
}

/// Give control-point splines stored without knots a degree their control
/// points can carry, and the matching clamped knot vector.
///
/// A degree-p curve needs at least p + 1 control points. Knot generation
/// (here, and in the DWG writer for knot-less splines) subtracts in `usize`
/// and underflows when there are fewer; in release builds the wrapped count
/// drives an unbounded allocation. Lowering the degree keeps the geometry the
/// points describe: two points are a straight segment at any degree.
fn normalize_knotless_splines(doc: &mut CadDocument) {
    fix_due_entities(
        doc,
        |entity| {
            matches!(
                entity,
                EntityType::Spline(s)
                    if s.knots.is_empty() && s.control_points.len() >= 2 && s.degree >= 1
            )
        },
        |entity| {
            let EntityType::Spline(spline) = entity else {
                return;
            };
            let n = spline.control_points.len();
            let degree = (spline.degree as usize).min(n - 1);
            spline.degree = degree as i32;
            spline.knots = codec::entities::Spline::generate_clamped_knots(degree, n);
        },
    );
}

/// Apply a load-time fixup to the entities it changes, and only to those.
///
/// A mutable pass over every entity clears each entity's verbatim DWG record
/// (`raw_record`), so the whole drawing would be re-encoded from the model on
/// save even when the fixup changed nothing. Here `fix` runs through
/// `get_entity_mut` on the entities `due` selects: those alone lose the record
/// they were read from, and every other entity keeps it.
fn fix_due_entities(
    doc: &mut CadDocument,
    due: impl Fn(&EntityType) -> bool,
    fix: impl Fn(&mut EntityType),
) {
    let handles: Vec<codec::Handle> = doc
        .entities()
        .filter(|entity| due(entity))
        .map(|entity| entity.common().handle)
        .collect();
    for handle in handles {
        if let Some(entity) = doc.get_entity_mut(handle) {
            fix(entity);
        }
    }
}

pub fn purge_corrupt_entities(doc: &mut CadDocument) -> usize {
    use crate::par::prelude::*;
    normalize_knotless_splines(doc);
    // Detection is pure and read-only; the per-vertex finite/extent checks on
    // large polylines dominate, so fan the scan out across cores. Gather
    // entity references in one pass, test in parallel, then remove serially
    // (`remove_entity` needs `&mut doc`).
    let entities: Vec<&EntityType> = doc.entities().collect();
    let bad: Vec<codec::Handle> = entities
        .par_iter()
        .filter(|e| is_entity_corrupt(e))
        .map(|e| e.common().handle)
        .collect();
    let n = bad.len();
    for h in bad {
        doc.remove_entity(h);
    }
    n
}

/// opencadcodec's ViewportStatusFlags::from_bits() maps bit 0 → is_on and bit 15 → locked,
/// but the real DXF/DWG spec uses bit 15 (0x8000) → viewport on and bit 14 (0x4000) → locked.
/// Files from AutoCAD and other tools always set bit 15 for active viewports, leaving bit 0
/// clear, so opencadcodec reads every such viewport as off.  Correct that here after loading.
fn fix_viewport_status_flags(doc: &mut CadDocument) {
    // If bit 0 is not set but bit 15 is, this is an external-format viewport:
    // treat bit 15 as "on" and bit 14 as "locked".
    fix_due_entities(
        doc,
        |entity| match entity {
            // Due only where the fix changes a value: an ordinary viewport
            // already has is_on and locked as these bits give them.
            EntityType::Viewport(vp) => {
                let bits = vp.status.to_bits();
                let external = (bits & 0x0001) == 0 && (bits & 0x8000) != 0;
                external && (!vp.status.is_on || vp.status.locked != ((bits & 0x4000) != 0))
            }
            _ => false,
        },
        |entity| {
            if let EntityType::Viewport(vp) = entity {
                let bits = vp.status.to_bits();
                vp.status.is_on = true;
                vp.status.locked = (bits & 0x4000) != 0;
            }
        },
    );
}

/// The opencadcodec DXF reader still stores Shape rotation directly from group
/// code 50 in degrees, while DWG and our own creation code store radians.
/// Dimension angles and ATTRIB/ATTDEF rotation are converted inside the
/// reader, so arms for them here would convert twice.
fn fix_dxf_dimension_rotations(doc: &mut CadDocument) {
    fix_due_entities(
        doc,
        |entity| matches!(entity, EntityType::Shape(s) if s.rotation != 0.0),
        |entity| {
            if let EntityType::Shape(s) = entity {
                s.rotation = s.rotation.to_radians();
            }
        },
    );
}

/// Recover integer-valued AcDbPlotSettings fields that opencadcodec can leave at
/// their defaults when a DXF writer right-aligns the value with leading spaces.
/// The raw pairs are preserved on Layout, so trim and parse those authoritative
/// values after loading. In particular, losing code 73 turns a 90°/270° sheet
/// back to 0° and makes a landscape layout render as portrait (#505).
fn fix_dxf_layout_plot_settings(doc: &mut CadDocument) {
    use codec::objects::{ObjectType, PlotFlags};

    for object in doc.objects.values_mut() {
        let ObjectType::Layout(layout) = object else {
            continue;
        };
        let Some(codes) = layout.raw_plot_settings_codes.as_ref() else {
            continue;
        };

        for (code, value) in codes {
            match *code {
                70 => {
                    if let Ok(value) = value.trim().parse::<i32>() {
                        layout.plot_flags = PlotFlags::from_bits(value);
                    }
                }
                72 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.plot_paper_units = value;
                    }
                }
                73 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.plot_rotation = value;
                    }
                }
                74 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.plot_type = value;
                    }
                }
                75 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.plot_scale_type = value;
                    }
                }
                76 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.shade_plot_mode = value;
                    }
                }
                77 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.shade_plot_resolution = value;
                    }
                }
                78 => {
                    if let Ok(value) = value.trim().parse::<i16>() {
                        layout.shade_plot_dpi = value;
                    }
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
/// A named DIMSTYLE arrow read from an R14 DXF resolves to its block record, and
/// the saved R2000+ file writes that handle (C2-004).
mod dimstyle_arrow_read_tests {
    use super::*;
    use codec::{types::Handle, DxfVersion};

    /// A hand-written R14-style drawing: DIMSTYLE Standard names the arrow block
    /// `_ARCHTICK` in group 5, and the BLOCK `_ARCHTICK` has its BLOCK_RECORD.
    fn r14_drawing_with_named_arrow() -> Vec<u8> {
        let pairs = [
            ("0", "SECTION"),
            ("2", "HEADER"),
            ("9", "$ACADVER"),
            ("1", "AC1014"),
            ("0", "ENDSEC"),
            ("0", "SECTION"),
            ("2", "TABLES"),
            ("0", "TABLE"),
            ("2", "BLOCK_RECORD"),
            ("70", "3"),
            ("0", "BLOCK_RECORD"),
            ("2", "*Model_Space"),
            ("5", "1F"),
            ("340", "0"),
            ("70", "0"),
            ("0", "BLOCK_RECORD"),
            ("2", "*Paper_Space"),
            ("5", "1E"),
            ("340", "0"),
            ("70", "0"),
            ("0", "BLOCK_RECORD"),
            ("2", "_ARCHTICK"),
            ("5", "20"),
            ("340", "0"),
            ("70", "0"),
            ("0", "ENDTAB"),
            ("0", "TABLE"),
            ("2", "DIMSTYLE"),
            ("70", "1"),
            ("0", "DIMSTYLE"),
            ("2", "Standard"),
            ("70", "0"),
            ("5", "_ARCHTICK"),
            ("105", "21"),
            ("0", "ENDTAB"),
            ("0", "ENDSEC"),
            ("0", "SECTION"),
            ("2", "BLOCKS"),
            ("0", "BLOCK"),
            ("5", "1E"),
            ("8", "0"),
            ("2", "*Paper_Space"),
            ("70", "0"),
            ("0", "ENDBLK"),
            ("5", "1D"),
            ("8", "0"),
            ("0", "BLOCK"),
            ("5", "20"),
            ("8", "0"),
            ("2", "_ARCHTICK"),
            ("70", "0"),
            ("0", "LINE"),
            ("5", "22"),
            ("8", "0"),
            ("10", "0.0"),
            ("20", "0.0"),
            ("30", "0.0"),
            ("11", "1.0"),
            ("21", "1.0"),
            ("31", "0.0"),
            ("0", "ENDBLK"),
            ("5", "23"),
            ("8", "0"),
            ("0", "ENDSEC"),
            ("0", "SECTION"),
            ("2", "ENTITIES"),
            ("0", "ENDSEC"),
            ("0", "EOF"),
        ];
        pairs
            .iter()
            .map(|(code, value)| format!("{code:>3}\n{value}\n"))
            .collect::<String>()
            .into_bytes()
    }

    fn block_handle(doc: &CadDocument) -> Handle {
        doc.block_records
            .get("_ARCHTICK")
            .expect("the drawing has the block record")
            .handle
    }

    #[test]
    fn named_arrow_resolves_to_block_record_at_read_and_is_saved_as_a_handle() {
        let doc = load_bytes("arrow.dxf", r14_drawing_with_named_arrow()).expect("open");
        let block = block_handle(&doc);
        assert!(!block.is_null());
        let style = doc
            .dim_styles
            .get("Standard")
            .expect("the DIMSTYLE is read");
        assert_eq!(style.dimblk, block, "in memory after the read");

        let saved = save_to_bytes(&doc, "dxf", DxfVersion::AC1032).expect("save as 2018");
        let text = String::from_utf8(saved.clone()).expect("DXF is text");
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        let hex = format!("{:X}", block.value());
        assert!(
            lines
                .windows(2)
                .any(|pair| pair[0] == "342" && pair[1] == hex),
            "the saved DIMSTYLE writes group 342 = {hex}"
        );

        let reopened = load_bytes("arrow.dxf", saved).expect("reopen the saved drawing");
        let style = reopened
            .dim_styles
            .get("Standard")
            .expect("the DIMSTYLE survives");
        assert_eq!(
            style.dimblk,
            block_handle(&reopened),
            "after the save and reopen"
        );
        assert_eq!(
            block_handle(&reopened),
            block,
            "the block record keeps its handle"
        );
    }
}

/// A heavy 2D polyline keeps the handles of its VERTEX records and SEQEND through a
/// DXF save and reopen (W21-X round 2).
#[cfg(test)]
mod polyline_child_handle_tests {
    use super::*;
    use codec::{
        entities::{EntityType, Polyline2D, Vertex2D},
        types::{Handle, Vector3},
        DxfVersion,
    };

    /// The (record name, handle) pairs of the ENTITIES section of DXF text, in order.
    fn entity_records(text: &str) -> Vec<(String, String)> {
        let lines: Vec<&str> = text.split("\r\n").collect();
        let start = lines
            .iter()
            .position(|line| *line == "ENTITIES")
            .expect("the DXF has an ENTITIES section");
        let end = start
            + lines[start..]
                .iter()
                .position(|line| *line == "ENDSEC")
                .expect("the ENTITIES section ends");
        let mut out: Vec<(String, String)> = Vec::new();
        for pair in lines[start + 1..end].chunks_exact(2) {
            let (code, value) = (pair[0].trim(), pair[1]);
            if code == "0" {
                out.push((value.to_string(), String::new()));
            } else if code == "5" {
                if let Some(last) = out.last_mut() {
                    if last.1.is_empty() {
                        last.1 = value.to_string();
                    }
                }
            }
        }
        out
    }

    #[test]
    fn a_new_heavy_polyline_gets_distinct_child_handles_that_survive_a_dxf_save() {
        let mut scene = crate::scene::Scene::new();
        let mut polyline = Polyline2D::new();
        for x in [0.0, 10.0, 20.0] {
            polyline.add_vertex(Vertex2D::new(Vector3::new(x, 0.0, 0.0)));
        }
        let owner = scene.add_entity(EntityType::Polyline2D(polyline));
        assert!(!owner.is_null(), "the drawing takes the polyline");

        let Some(EntityType::Polyline2D(stored)) = scene.document.get_entity(owner) else {
            panic!("the polyline is in the drawing");
        };
        let vertex_handles: Vec<Handle> = stored.vertices.iter().map(|v| v.handle).collect();
        let seqend = stored
            .seqend_handle
            .expect("the polyline has a SEQEND handle");
        let mut all = vertex_handles.clone();
        all.push(seqend);
        assert!(
            all.iter().all(|h| !h.is_null()),
            "every child has a handle: {all:?}"
        );
        let distinct: std::collections::HashSet<u64> = all
            .iter()
            .map(|h| h.value())
            .chain([owner.value()])
            .collect();
        assert_eq!(
            distinct.len(),
            5,
            "owner, VERTEX and SEQEND handles are distinct"
        );

        let saved = save_to_bytes(&scene.document, "dxf", DxfVersion::AC1032).expect("save");
        let written = entity_records(&String::from_utf8(saved.clone()).expect("DXF is text"));
        let at = written
            .iter()
            .position(|(name, handle)| {
                name == "POLYLINE" && *handle == format!("{:X}", owner.value())
            })
            .expect("the saved drawing has the POLYLINE under its handle");
        let saved_children: Vec<(String, String)> = written[at + 1..at + 5].to_vec();
        let expected_children: Vec<(String, String)> = all
            .iter()
            .enumerate()
            .map(|(i, h)| {
                let name = if i == 3 { "SEQEND" } else { "VERTEX" };
                (name.to_string(), format!("{:X}", h.value()))
            })
            .collect();
        assert_eq!(
            saved_children, expected_children,
            "the child handles are written as stored"
        );

        let reopened = load_bytes("polyline.dxf", saved).expect("reopen");
        let Some(EntityType::Polyline2D(back)) = reopened.get_entity(owner) else {
            panic!("the polyline keeps its handle");
        };
        let kept: Vec<Handle> = back.vertices.iter().map(|v| v.handle).collect();
        assert_eq!(kept, vertex_handles, "each VERTEX keeps its handle");
        assert_eq!(
            back.seqend_handle,
            Some(seqend),
            "the SEQEND keeps its handle"
        );
    }

    /// AutoCAD's own 2018 save: the heavy POLYLINE 25E keeps its VERTEX handles 260, 261,
    /// 262 and its SEQEND 25F through a TYREX save. Needs the sample set in plan/autocad.
    #[test]
    #[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
    fn autocad_2018_sample_keeps_the_heavy_polyline_vertex_and_seqend_handles() {
        let path = Path::new("L:/TYREX_CAD/TYREX-CAD/plan/autocad/samples/sample-ac1032.dxf");
        let bytes = std::fs::read(path).expect("the AutoCAD 2018 sample is present");
        let (doc, _) = load_bytes_finalized(path, bytes).expect("read the sample");
        let saved = save_to_bytes(&doc, "dxf", DxfVersion::AC1032).expect("save");
        let written = entity_records(&String::from_utf8(saved).expect("DXF is text"));
        let at = written
            .iter()
            .position(|(name, handle)| name == "POLYLINE" && handle == "25E")
            .expect("the heavy polyline 25E is saved");
        assert_eq!(
            written[at + 1..at + 5].to_vec(),
            [
                ("VERTEX".to_string(), "260".to_string()),
                ("VERTEX".to_string(), "261".to_string()),
                ("VERTEX".to_string(), "262".to_string()),
                ("SEQEND".to_string(), "25F".to_string()),
            ],
            "the VERTEX and SEQEND handles of the sample are kept"
        );
    }

    /// An R12 (AC1009) DXF save is refused with its message, and no file is written
    /// (TYREX writes no R12 structure; W21-X round 2).
    #[test]
    fn a_dxf_save_at_r12_is_refused_and_writes_no_file() {
        let doc = CadDocument::new();
        let path = std::env::temp_dir().join(format!("ocs_r12_refusal_{}.dxf", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let error = save_as_version(&doc, &path, DxfVersion::AC1009)
            .expect_err("a DXF R12 save is refused");
        assert_eq!(error, DXF_R12_SAVE_REFUSAL);
        assert!(!path.exists(), "no file is written for a refused save");

        let error = save_to_bytes(&doc, "dxf", DxfVersion::AC1009)
            .expect_err("the bytes of a DXF R12 save are refused too");
        assert_eq!(error, DXF_R12_SAVE_REFUSAL);
    }

    /// A line on a layer the table lacks is saved on that layer, and the save says
    /// so once (AutoCAD creates such a layer when it opens the drawing).
    #[test]
    fn a_dwg_save_adds_a_layer_its_objects_use_and_says_so_once() {
        let mut doc = CadDocument::new();
        let mut line = codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(10.0, 0.0, 0.0),
        );
        line.common.layer = "Missing".to_string();
        doc.add_entity(codec::EntityType::Line(line))
            .expect("the drawing takes the line");
        let path =
            std::env::temp_dir().join(format!("ocs_missing_layer_{}.dwg", std::process::id()));
        let _ = std::fs::remove_file(&path);

        let notices = save_as_version(&doc, &path, DxfVersion::AC1015).expect("the drawing saves");
        let _ = std::fs::remove_file(&path);
        let layer_notices: Vec<&String> = notices
            .iter()
            .filter(|notice| notice.contains("missing from the layer table"))
            .collect();
        assert_eq!(layer_notices.len(), 1, "{notices:?}");
        assert!(layer_notices[0].contains("\"Missing\""), "{notices:?}");
        assert!(
            !doc.layers.contains("Missing"),
            "the open drawing's layer table is not changed by a save"
        );
    }
}

#[cfg(test)]
mod dimension_arrow_save_tests {
    use super::*;
    use codec::{
        entities::{Dimension, DimensionLinear},
        tables::{BlockRecord, DimStyle},
        types::Vector3,
        Handle,
    };

    fn document_with_missing_arrows() -> CadDocument {
        let mut doc = CadDocument::new();
        let mut style = DimStyle::new("MissingArrows");
        style.handle = doc.allocate_handle();
        style.dimblk = Handle::new(0xDEAD);
        style.dimblk1 = Handle::new(0xDEAE);
        style.dimblk2 = Handle::new(0xDEAF);
        style.dimldrblk = Handle::new(0xDEB0);
        doc.dim_styles.add(style).unwrap();
        let mut dimension =
            DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(100.0, 0.0, 0.0));
        dimension.base.style_name = "MissingArrows".to_string();
        dimension.definition_point = Vector3::new(0.0, 20.0, 0.0);
        dimension.base.definition_point = dimension.definition_point;
        dimension.base.text_middle_point = Vector3::new(50.0, 20.0, 0.0);
        doc.add_entity(EntityType::Dimension(Dimension::Linear(dimension)))
            .unwrap();
        doc
    }

    #[test]
    fn missing_dimension_arrow_blocks_use_the_renderers_default_on_save() {
        let mut doc = document_with_missing_arrows();
        sync_current_styles_on_save(&mut doc);
        let style = doc.dim_styles.get("MissingArrows").unwrap();
        assert!(
            [style.dimblk, style.dimblk1, style.dimblk2, style.dimldrblk]
                .iter()
                .all(|handle| handle.is_null())
        );
    }

    #[test]
    fn valid_custom_dimension_arrow_blocks_and_metrics_are_preserved() {
        let mut doc = document_with_missing_arrows();
        let mut block = BlockRecord::new("CustomArrow");
        block.handle = doc.allocate_handle();
        let handle = block.handle;
        doc.block_records.add(block).unwrap();
        let style = doc.dim_styles.get_mut("MissingArrows").unwrap();
        style.dimblk = handle;
        style.dimblk1 = handle;
        style.dimblk2 = handle;
        style.dimldrblk = handle;
        style.dimsah = true;
        style.dimasz = 6.0;
        style.dimtxt = 3.0;
        style.dimscale = 15.0;

        sync_current_styles_on_save(&mut doc);
        let style = doc.dim_styles.get("MissingArrows").unwrap();
        assert_eq!(
            [style.dimblk, style.dimblk1, style.dimblk2, style.dimldrblk],
            [handle; 4]
        );
        assert!(style.dimsah);
        assert_eq!(
            (style.dimasz, style.dimtxt, style.dimscale),
            (6.0, 3.0, 15.0)
        );
    }

    #[test]
    fn dwg_and_dxf_saves_do_not_emit_missing_dimension_arrow_references() {
        let doc = document_with_missing_arrows();
        for ext in ["dwg", "dxf"] {
            let bytes = save_to_bytes(&doc, ext, codec::DxfVersion::AC1032).unwrap();
            let loaded = if ext == "dwg" {
                DwgReader::from_stream(std::io::Cursor::new(bytes))
                    .read()
                    .unwrap()
            } else {
                DxfReader::from_reader(std::io::Cursor::new(bytes))
                    .unwrap()
                    .read()
                    .unwrap()
            };
            assert_eq!(
                loaded
                    .entities()
                    .filter(|entity| matches!(entity, EntityType::Dimension(_)))
                    .count(),
                1
            );
            let style = loaded.dim_styles.get("MissingArrows").unwrap();
            assert!(
                [style.dimblk, style.dimblk1, style.dimblk2, style.dimldrblk]
                    .iter()
                    .all(|handle| handle.is_null()),
                "{ext}"
            );

            let path =
                std::env::temp_dir().join(format!("ocs_dim_arrows_{}.{ext}", std::process::id()));
            save_as_version(&doc, &path, codec::DxfVersion::AC1032).unwrap();
            let loaded = load_file(&path).unwrap();
            std::fs::remove_file(&path).unwrap();
            assert_eq!(
                loaded
                    .entities()
                    .filter(|entity| matches!(entity, EntityType::Dimension(_)))
                    .count(),
                1
            );
            let style = loaded.dim_styles.get("MissingArrows").unwrap();
            assert!(
                [style.dimblk, style.dimblk1, style.dimblk2, style.dimldrblk]
                    .iter()
                    .all(|handle| handle.is_null()),
                "disk {ext}"
            );
        }
        assert_eq!(
            doc.dim_styles.get("MissingArrows").unwrap().dimblk,
            Handle::new(0xDEAD)
        );
    }
}

#[cfg(test)]
mod layer_roundtrip_tests {
    use super::*;
    use codec::tables::layer::Layer as DocLayer;

    // Add `count` new layers the way the UI does (allocate_handle, then add),
    // round-trip through `ext`, and return whether every one survived.
    fn roundtrip_layers(ext: &str, count: usize) -> bool {
        let mut doc = CadDocument::new();
        crate::io::linetypes::populate_document(&mut doc);
        let names: Vec<String> = (0..count).map(|n| format!("Layer{}", n + 1)).collect();
        for name in &names {
            let mut dl = DocLayer::new(name);
            dl.handle = doc.allocate_handle();
            doc.layers.add(dl).unwrap();
        }
        let path = crate::test_temp::TempPath::new(&format!("ocs_layer_rt_{count}.{ext}"));
        save_as_version(&doc, &path, codec::DxfVersion::AC1032).expect("save");
        let loaded = load_file(&path).expect("load");
        names.iter().all(|n| loaded.layers.contains(n))
    }

    #[test]
    fn dwg_preserves_new_layer() {
        assert!(roundtrip_layers("dwg", 1), "DWG dropped the new layer (issue #67)");
    }

    #[test]
    fn dxf_preserves_new_layer() {
        assert!(roundtrip_layers("dxf", 1), "DXF dropped the new layer");
    }

    // Each new layer must get a distinct handle, or they collide and all but
    // the last are dropped on a handle-based DWG save (issue #67).
    #[test]
    fn dwg_preserves_multiple_new_layers() {
        assert!(roundtrip_layers("dwg", 3), "DWG dropped colliding new layers (issue #67)");
    }

    // #252: an entity added (as a plugin does) on a layer that no LAYER command
    // ever created must keep that layer across a DWG save — `Scene::add_entity`
    // auto-registers it so the writer resolves a real handle instead of NULL
    // (which reopens as layer "0").
    #[test]
    fn dwg_preserves_entity_layer_auto_registered_on_add() {
        use codec::entities::Point;
        use codec::EntityType;

        let mut scene = crate::scene::Scene::new();
        crate::io::linetypes::populate_document(&mut scene.document);

        let mut pt = Point::new();
        pt.common.layer = "PLUGIN-LAYER".to_string();
        let h = scene.add_entity(EntityType::Point(pt));
        assert!(!h.is_null(), "entity was not added");

        let path = crate::test_temp::TempPath::new("ocs_entity_layer_rt.dwg");
        save_as_version(&scene.document, &path, codec::DxfVersion::AC1032).expect("save");
        let loaded = load_file(&path).expect("load");
        let _ = std::fs::remove_file(&path);

        assert!(
            loaded.layers.contains("PLUGIN-LAYER"),
            "layer table dropped the auto-registered layer (#252)"
        );
        let ent = loaded
            .get_entity(h)
            .or_else(|| loaded.entities().find(|e| matches!(e, EntityType::Point(_))))
            .expect("point entity missing after round-trip");
        assert_eq!(
            ent.common().layer,
            "PLUGIN-LAYER",
            "entity collapsed to layer 0 on DWG save (#252)"
        );
    }
}

#[cfg(test)]
mod corrupt_guard_tests {
    use super::*;
    use codec::entities::{Arc, Circle, EntityType, Spline};
    use codec::types::Vector3;

    fn knotless_spline(degree: i32, points: usize) -> Spline {
        let mut spline = Spline::new();
        spline.degree = degree;
        spline.control_points = (0..points)
            .map(|index| Vector3::new(index as f64, index as f64, 0.0))
            .collect();
        spline
    }

    // Degree 3 over two control points with no knot vector: generating knots
    // for it underflows, and writing it to DWG used to panic (debug) or
    // allocate without bound (release).
    #[test]
    fn knotless_spline_with_too_few_points_is_lowered_and_saves_as_dwg() {
        let mut doc = CadDocument::new();
        doc.add_entity(EntityType::Spline(knotless_spline(3, 2))).unwrap();
        doc.add_entity(EntityType::Spline(knotless_spline(3, 1))).unwrap();
        assert_eq!(purge_corrupt_entities(&mut doc), 1, "the lone point is dropped");
        let spline = doc
            .entities()
            .find_map(|entity| match entity {
                EntityType::Spline(spline) => Some(spline.clone()),
                _ => None,
            })
            .expect("the two-point spline is kept");
        assert_eq!(spline.degree, 1);
        assert_eq!(spline.knots, vec![0.0, 0.0, 1.0, 1.0]);

        let path = std::env::temp_dir().join(format!(
            "ocs_knotless_spline_{}.dwg",
            std::process::id()
        ));
        save_as_version(&doc, &path, codec::DxfVersion::AC1032).expect("save");
        let _ = std::fs::remove_file(&path);
    }

    // `load_file` (headless export, xrefs, block import) does not purge, so
    // the spline repair has to happen when any load is finalized.
    #[test]
    fn knotless_spline_is_repaired_by_every_load_path() {
        const DXF: &str = "0\nSECTION\n2\nENTITIES\n0\nSPLINE\n8\n0\n70\n0\n71\n3\n72\n0\n73\n2\n74\n0\n\
10\n0\n20\n0\n30\n0\n10\n1\n20\n1\n30\n0\n0\nENDSEC\n0\nEOF\n";
        let dir = std::env::temp_dir();
        let source = dir.join(format!("ocs_knotless_load_{}.dxf", std::process::id()));
        let target = dir.join(format!("ocs_knotless_load_{}.dwg", std::process::id()));
        std::fs::write(&source, DXF).unwrap();
        let doc = load_file(&source).expect("load");
        let _ = std::fs::remove_file(&source);
        let spline = doc
            .entities()
            .find_map(|entity| match entity {
                EntityType::Spline(spline) => Some(spline),
                _ => None,
            })
            .expect("spline");
        assert_eq!(spline.degree, 1);
        assert_eq!(spline.knots.len(), 4);
        save_as_version(&doc, &target, codec::DxfVersion::AC1032).expect("save");
        let _ = std::fs::remove_file(&target);
    }

    // Small but finite arcs are valid records. Kernel tessellation is bounded,
    // so opening must retain them instead of treating their size as corruption.
    #[test]
    fn keeps_small_finite_arc() {
        let mut a = Arc::new();
        a.center = Vector3::new(2880.84, 891.83, 0.0);
        a.radius = 0.0038974142851181423;
        a.start_angle = 1.0401656235942365;
        a.end_angle = 1.0401671831670538;
        a.normal = Vector3::new(0.0, 0.0, 1.0);
        assert!(!is_entity_corrupt(&EntityType::Arc(a)));
    }

    // A nearly straight arc still carries valid source geometry.
    #[test]
    fn keeps_nearly_straight_arc() {
        let mut a = Arc::new();
        a.center = Vector3::new(551435.3071786845, 4051623.7156955916, 0.0);
        a.radius = 35.0;
        a.start_angle = 5.823361856481176;
        a.end_angle = 5.823362506017916;
        a.normal = Vector3::new(0.0, 0.0, 1.0);
        assert!(!is_entity_corrupt(&EntityType::Arc(a)));
    }

    // A large-radius small-sweep arc is still a visible curve and must survive:
    // radius 1e6 × sweep 1e-4 ≈ 100 units of arc.
    #[test]
    fn keeps_large_radius_small_sweep_arc() {
        let mut a = Arc::new();
        a.radius = 1.0e6;
        a.start_angle = 0.0;
        a.end_angle = 1.0e-4;
        a.normal = Vector3::new(0.0, 0.0, 1.0);
        assert!(!is_entity_corrupt(&EntityType::Arc(a)));
    }

    #[test]
    fn keeps_zero_radius_circle_and_arc() {
        let mut c = Circle::new();
        c.center = Vector3::new(206.2, 150.7, 0.0);
        c.radius = 0.0;
        assert!(!is_entity_corrupt(&EntityType::Circle(c)));

        let mut a = Arc::new();
        a.center = Vector3::new(223.5, 174.5, 0.0);
        a.radius = 0.0;
        a.start_angle = 0.0;
        a.end_angle = 0.0;
        a.normal = Vector3::new(0.0, 0.0, 1.0);
        assert!(!is_entity_corrupt(&EntityType::Arc(a)));
    }

    #[test]
    fn drops_absurd_radius_circle() {
        let mut c = Circle::new();
        c.radius = 1.0e11;
        assert!(is_entity_corrupt(&EntityType::Circle(c)));
        let mut c = Circle::new();
        c.radius = f64::NAN;
        assert!(is_entity_corrupt(&EntityType::Circle(c)));
    }

    // A parser desync can still leave 100_000 control points, but with a knot
    // vector of the wrong length for them. The knot check rejects it; the count
    // alone no longer does.
    #[test]
    fn rejects_desync_spline_by_its_knots() {
        let pts = vec![Vector3::new(0.0, 0.0, 0.0); 100_000];
        let mut s = Spline::from_control_points(3, pts);
        s.knots = vec![0.0; 7];
        assert!(is_entity_corrupt(&EntityType::Spline(s)));
    }

    // A spline with 100_000 control points and a valid knot vector is a real
    // spline. A count its record cannot hold is reported when the DWG is read.
    #[test]
    fn keeps_a_long_valid_spline() {
        let pts = vec![Vector3::new(0.0, 0.0, 0.0); 100_000];
        let s = Spline::from_control_points(3, pts);
        assert!(!is_entity_corrupt(&EntityType::Spline(s)));
    }

    // A collapsed spline is still a valid source record. Kernel subdivision
    // has a fixed depth bound and can process it safely.
    #[test]
    fn keeps_degenerate_point_spline() {
        let pts = vec![Vector3::new(1e-12, -1e-12, 0.0); 9];
        let s = Spline::from_control_points(3, pts);
        assert!(!is_entity_corrupt(&EntityType::Spline(s)));
    }

    #[test]
    fn keeps_compact_periodic_spline_knots() {
        let pts = (0..12)
            .map(|index| Vector3::new(index as f64, (index % 3) as f64, 0.0))
            .collect();
        let mut s = Spline::from_control_points(2, pts);
        s.flags.closed = true;
        s.flags.periodic = true;
        s.knots = (0..13).map(|value| value as f64).collect();
        assert!(!is_entity_corrupt(&EntityType::Spline(s)));
    }

    // A normal cubic spline (4 control points, valid clamped knots) survives.
    #[test]
    fn keeps_valid_spline() {
        let pts = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 1.0, 0.0),
            Vector3::new(2.0, -1.0, 0.0),
            Vector3::new(3.0, 0.0, 0.0),
        ];
        let s = Spline::from_control_points(3, pts);
        assert!(!is_entity_corrupt(&EntityType::Spline(s)));
    }

    // A corrupt or adversarial MINSERT row/column pair (u16, so its unchecked
    // product can reach into the billions) must be rejected before it can
    // drive the render graph's per-instance allocation and expansion.
    #[test]
    fn preserves_large_minsert_data_while_rendering_is_bounded() {
        let mut i = codec::entities::Insert::new("BLOCK", Vector3::ZERO);
        i.row_count = u16::MAX;
        i.column_count = u16::MAX;
        assert!(!is_entity_corrupt(&EntityType::Insert(i)));
    }

    // An ordinary array insert, well under the budget, is valid source data.
    #[test]
    fn keeps_a_reasonable_minsert() {
        let mut i = codec::entities::Insert::new("BLOCK", Vector3::ZERO);
        i.row_count = 10;
        i.column_count = 10;
        i.row_spacing = 5.0;
        i.column_spacing = 5.0;
        assert!(!is_entity_corrupt(&EntityType::Insert(i)));
    }

    // A plain (non-array) INSERT is never treated as a MINSERT-count problem.
    #[test]
    fn keeps_a_plain_insert() {
        let i = codec::entities::Insert::new("BLOCK", Vector3::ZERO);
        assert!(!is_entity_corrupt(&EntityType::Insert(i)));
    }
}

#[cfg(test)]
mod malformed_length_tests {
    use codec::io::dwg::dwg_stream_readers::bit_reader::DwgBitReader;
    use codec::io::dwg::DwgVersion;
    use codec::types::DxfVersion;

    /// A length the file supplies can be 2 GiB. The read must not size its
    /// buffer by it: it returns the bytes the record holds and reports the overrun.
    #[test]
    fn a_length_past_the_end_of_a_record_is_bounded_and_reported() {
        let mut reader = DwgBitReader::new(vec![7u8; 12], DwgVersion::AC18, DxfVersion::AC1032);
        let bytes = reader.read_bytes(i32::MAX as usize);
        assert_eq!(bytes.len(), 12, "only the bytes the record holds are read");
        assert!(reader.overran(), "the overrun is reported");
    }

    #[test]
    fn a_length_inside_the_record_is_read_exactly() {
        let mut reader = DwgBitReader::new(vec![7u8; 12], DwgVersion::AC18, DxfVersion::AC1032);
        assert_eq!(reader.read_bytes(5).len(), 5);
        assert!(!reader.overran());
    }
}

#[cfg(test)]
mod load_fixup_record_tests {
    use super::*;
    use codec::entities::{Line, RawRecord, Shape, Spline, Viewport};
    use codec::types::{DxfVersion, Vector3};
    use std::sync::Arc;

    /// Attach the bytes an entity was read from, as the DWG reader does.
    fn with_verbatim_record(doc: &mut CadDocument, handle: codec::Handle) {
        let entity = doc.get_entity_mut(handle).expect("entity");
        entity.common_mut().raw_record = Some(Arc::new(RawRecord {
            data: vec![0xAB; 16],
            handle_bits: 8,
            version: DxfVersion::AC1032,
        }));
    }

    fn keeps_record(doc: &CadDocument, handle: codec::Handle) -> bool {
        doc.get_entity(handle)
            .is_some_and(|entity| entity.common().raw_record.is_some())
    }

    /// A load-time fix changes what it must change and nothing else: an entity
    /// it does not touch keeps the record it was read from, so an unchanged
    /// drawing saves the bytes it came from.
    #[test]
    fn a_load_fix_drops_the_record_only_of_the_entity_it_changes() {
        let mut doc = CadDocument::new();
        let line = doc
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(10.0, 0.0, 0.0),
            )))
            .expect("line");
        // Four control points with no knot vector: the knot repair changes it.
        let mut spline = Spline::new();
        spline.degree = 3;
        spline.control_points = (0..4)
            .map(|i| Vector3::new(i as f64, (i * i) as f64, 0.0))
            .collect();
        let spline = doc.add_entity(EntityType::Spline(spline)).expect("spline");
        let viewport = doc
            .add_entity(EntityType::Viewport(Viewport::new()))
            .expect("viewport");
        let shape = doc.add_entity(EntityType::Shape(Shape::new())).expect("shape");
        for handle in [line, spline, viewport, shape] {
            with_verbatim_record(&mut doc, handle);
        }

        normalize_knotless_splines(&mut doc);
        fix_viewport_status_flags(&mut doc);
        fix_dxf_dimension_rotations(&mut doc);

        assert!(keeps_record(&doc, line), "a line no fix touches lost its record");
        assert!(
            keeps_record(&doc, viewport),
            "an ordinary viewport lost its record"
        );
        assert!(
            keeps_record(&doc, shape),
            "an unrotated shape lost its record"
        );
        assert!(
            !keeps_record(&doc, spline),
            "the spline the knot repair changed kept the record it was read from"
        );
        let Some(EntityType::Spline(repaired)) = doc.get_entity(spline) else {
            panic!("spline is missing");
        };
        assert!(!repaired.knots.is_empty(), "the knot repair did not run");
    }
}

#[cfg(test)]
mod long_polyline_tests {
    use super::*;
    use codec::entities::{LwPolyline, LwVertex};
    use codec::types::{DxfVersion, Vector2};

    /// Survey and contour drawings carry polylines this long.
    const SURVEY_VERTICES: usize = 150_000;

    fn long_polyline(vertices: usize) -> LwPolyline {
        let mut line = LwPolyline::new();
        line.vertices = (0..vertices)
            .map(|i| {
                let t = i as f64;
                LwVertex::new(Vector2::new(t * 0.5, (t * 0.01).sin() * 100.0))
            })
            .collect();
        line
    }

    fn drawing_with(line: LwPolyline) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.version = DxfVersion::AC1032;
        doc.add_entity(EntityType::LwPolyline(line))
            .expect("add polyline");
        doc
    }

    fn opened_vertex_count(doc: &CadDocument) -> Option<usize> {
        doc.entities().find_map(|entity| match entity {
            EntityType::LwPolyline(p) => Some(p.vertices.len()),
            _ => None,
        })
    }

    #[test]
    fn a_long_polyline_is_not_corrupt() {
        let line = EntityType::LwPolyline(long_polyline(SURVEY_VERTICES));
        assert!(!is_entity_corrupt(&line));
    }

    #[test]
    fn a_polyline_with_a_non_finite_vertex_is_still_corrupt() {
        let mut line = long_polyline(SURVEY_VERTICES);
        line.vertices[SURVEY_VERTICES / 2].location.y = f64::NAN;
        assert!(is_entity_corrupt(&EntityType::LwPolyline(line)));
    }

    /// A 150,000-vertex polyline written to DXF or DWG and opened through the
    /// open owner comes back whole, with nothing purged.
    #[test]
    fn a_long_polyline_round_trips_dxf_and_dwg_and_survives_open() {
        for ext in ["dxf", "dwg"] {
            let path = std::env::temp_dir().join(format!(
                "ocs_long_polyline_{}_{}.{ext}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
            let doc = drawing_with(long_polyline(SURVEY_VERTICES));
            save_as_version(&doc, &path, DxfVersion::AC1032).expect("save");
            let bytes = std::fs::read(&path).expect("read saved drawing");
            let _ = std::fs::remove_file(&path);

            let (opened, dropped) = load_bytes_finalized(&path, bytes).expect("open");
            assert_eq!(dropped, 0, "{ext}: a valid long polyline was purged");
            assert_eq!(
                opened_vertex_count(&opened),
                Some(SURVEY_VERTICES),
                "{ext}: the polyline lost vertices on the way out and back"
            );
        }
    }
}

#[cfg(test)]
pub(crate) mod pre_r2000_layer_plot_tests {
    use super::*;
    use codec::tables::layer::Layer as DocLayer;
    use codec::types::DxfVersion;

    fn drawing_with_layers() -> CadDocument {
        let mut doc = CadDocument::new();
        crate::io::linetypes::populate_document(&mut doc);
        for name in ["COARSE", "FINE"] {
            let mut layer = DocLayer::new(name);
            layer.handle = doc.allocate_handle();
            doc.layers.add(layer).unwrap();
        }
        doc
    }

    /// Tests run in parallel, so each gets its own file.
    fn saved_path(test: &str, version: DxfVersion) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ocs_plotflag_{test}_{}_{}.dwg",
            version.as_str(),
            std::process::id()
        ))
    }

    /// The LAYER record only grew a plot flag in R2000. Reading an R14 drawing
    /// must therefore leave every layer plottable — reading the missing bit as
    /// "don't plot" blanked the whole sheet in PLOT, the preview and QUICKPRINT
    /// while the drawing still looked right on screen (display and plot
    /// visibility are separate flags).
    #[test]
    fn an_r14_drawing_reads_back_with_every_layer_plottable() {
        let doc = drawing_with_layers();
        let path = saved_path("r14_bytes", DxfVersion::AC1014);
        save_as_version(&doc, &path, DxfVersion::AC1014).expect("save R14 DWG");
        let bytes = std::fs::read(&path).expect("read R14 DWG");
        let _ = std::fs::remove_file(&path);
        assert_eq!(&bytes[..6], b"AC1014", "writer did not emit an R14 header");

        let loaded = load_bytes("r14.dwg", bytes).expect("load R14 DWG");
        assert_eq!(loaded.version, DxfVersion::AC1014);
        assert!(
            loaded.layers.iter().all(|layer| layer.is_plottable),
            "an R14 layer came back unplottable: {:?}",
            loaded
                .layers
                .iter()
                .filter(|layer| !layer.is_plottable)
                .map(|layer| layer.name.clone())
                .collect::<Vec<_>>()
        );
    }

    /// R13 carries the same four-bit LAYER record as R14, and a path-based open
    /// runs its fixes through `finalize_loaded_outcome` rather than
    /// `load_bytes`, so this covers that second entry point too.
    #[test]
    fn an_r13_drawing_reads_back_with_every_layer_plottable() {
        let doc = drawing_with_layers();
        let path = saved_path("r13_path", DxfVersion::AC1012);
        save_as_version(&doc, &path, DxfVersion::AC1012).expect("save R13 DWG");
        let loaded = load_file(&path).expect("load R13 DWG");
        let _ = std::fs::remove_file(&path);
        assert!(
            loaded.layers.iter().all(|layer| layer.is_plottable),
            "an R13 layer came back unplottable"
        );
    }

    /// From R2000 on the flag is in the file, so what the file says wins — a
    /// layer stored unplottable (DEFPOINTS, say) must stay unplottable.
    #[test]
    fn a_modern_drawing_keeps_the_plot_flag_it_stored() {
        let mut doc = drawing_with_layers();
        doc.layers.get_mut("FINE").unwrap().is_plottable = false;
        let path = saved_path("modern", DxfVersion::AC1032);
        save_as_version(&doc, &path, DxfVersion::AC1032).expect("save R2018 DWG");
        let loaded = load_file(&path).expect("load R2018 DWG");
        let _ = std::fs::remove_file(&path);
        assert!(!loaded.layers.get("FINE").unwrap().is_plottable);
        assert!(loaded.layers.get("COARSE").unwrap().is_plottable);
    }

    /// The DWG bytes of an R14 drawing with one line on each of the COARSE and FINE layers.
    /// The plot checks in `app::update::plot_record_tests` load them.
    pub(crate) fn r14_bytes_with_layer_lines() -> Vec<u8> {
        use codec::entities::Line;
        use codec::types::Vector3;
        use codec::EntityType;

        let mut doc = drawing_with_layers();
        for (index, layer) in ["COARSE", "FINE"].into_iter().enumerate() {
            let x = index as f64 * 10.0;
            let mut line =
                Line::from_points(Vector3::new(x, 0.0, 0.0), Vector3::new(x + 5.0, 5.0, 0.0));
            line.common.layer = layer.to_string();
            doc.add_entity(EntityType::Line(line)).expect("add line");
        }
        let path = saved_path("r14_wires", DxfVersion::AC1014);
        save_as_version(&doc, &path, DxfVersion::AC1014).expect("save R14 DWG");
        let bytes = std::fs::read(&path).expect("read R14 DWG");
        let _ = std::fs::remove_file(&path);
        bytes
    }
}

#[cfg(test)]
mod code_page_text_tests {
    use super::*;
    use codec::entities::{EntityType, Text};
    use codec::types::{DxfVersion, Vector3};
    use codec::CadDocument;

    /// "مرحبا" as Windows-1256 (ANSI_1256) spells it.
    const ARABIC: &str = "مرحبا";
    const ARABIC_1256: &[u8] = &[0xE3, 0xD1, 0xCD, 0xC8, 0xC7];
    /// "Çafé ░" as DOS 437 spells it.
    const DOS_TEXT: &str = "Çafé ░";
    const DOS_437: &[u8] = &[0x80, b'a', b'f', 0x82, b' ', 0xB0];

    /// A DXF file whose one TEXT entity holds `text_bytes`, with the header's
    /// `$DWGCODEPAGE` set to `code_page`, as another program would write it.
    fn dxf_file(code_page: &str, version: &str, text_bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for line in [
            "0", "SECTION", "2", "HEADER", "9", "$ACADVER", "1", version, "9", "$DWGCODEPAGE",
            "3", code_page, "0", "ENDSEC", "0", "SECTION", "2", "ENTITIES", "0", "TEXT", "8",
            "0", "10", "0.0", "20", "0.0", "40", "2.5", "1",
        ] {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        out.extend_from_slice(text_bytes);
        out.extend_from_slice(b"\r\n");
        for line in ["0", "ENDSEC", "0", "EOF"] {
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(b"\r\n");
        }
        out
    }

    fn drawing_with_text(code_page: &str, version: DxfVersion, text: &str) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.version = version;
        doc.header.code_page = code_page.to_string();
        let mut label = Text::new();
        label.value = text.to_string();
        label.insertion_point = Vector3::ZERO;
        label.height = 2.5;
        doc.add_entity(EntityType::Text(label)).expect("text");
        doc
    }

    fn text_of(doc: &CadDocument) -> String {
        doc.entities()
            .find_map(|entity| match entity {
                EntityType::Text(text) => Some(text.value.clone()),
                _ => None,
            })
            .expect("the drawing has its text")
    }

    fn scratch_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "ocs_code_page_{}_{}_{name}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ))
    }

    /// Text another program wrote in DOS 437 is read as DOS 437, in R12 and R2000.
    #[test]
    fn a_dos_437_dxf_reads_its_text_as_dos_437() {
        for version in ["AC1009", "AC1015"] {
            let bytes = dxf_file("DOS437", version, DOS_437);
            let (doc, _) = load_bytes_finalized(Path::new("dos437.dxf"), bytes).expect("open");
            assert_eq!(text_of(&doc), DOS_TEXT, "{version}");
        }
    }

    /// Text another program wrote in Windows-1256 is read as Arabic, in R12 and R2000.
    #[test]
    fn an_ansi_1256_dxf_reads_its_text_as_arabic() {
        for version in ["AC1009", "AC1015"] {
            let bytes = dxf_file("ANSI_1256", version, ARABIC_1256);
            let (doc, _) = load_bytes_finalized(Path::new("arabic.dxf"), bytes).expect("open");
            assert_eq!(text_of(&doc), ARABIC, "{version}");
        }
    }

    /// The DOS and Macintosh pages that encoding_rs lacks read as their own
    /// characters, not as Windows-1252: 0x80 is a Cyrillic letter in DOS 855, a
    /// degree sign in DOS 864 and an A-umlaut in Mac Roman, and 0x8E is an
    /// e-acute in Mac Roman.
    #[test]
    fn dos_855_dos_864_and_mac_roman_read_their_own_characters() {
        let cases = [
            ("DOS855", &[0x80u8][..], "\u{0452}"),
            ("DOS864", &[0x80u8][..], "\u{00B0}"),
            ("MACINTOSH", &[0x80u8, b'b', 0x8E][..], "\u{00C4}b\u{00E9}"),
        ];
        for (code_page, bytes, expected) in cases {
            let file = dxf_file(code_page, "AC1009", bytes);
            let (doc, _) = load_bytes_finalized(Path::new("pages.dxf"), file).expect("open");
            assert_eq!(text_of(&doc), expected, "{code_page}");
        }
    }

    /// Text survives a save and an open in R2000 DXF, for both pages. (A DXF save at
    /// R12 is refused since W21-X round 2: the R12 read tests above keep the R12 text.)
    #[test]
    fn dos_437_and_arabic_text_round_trip_through_dxf() {
        for (code_page, text) in [("DOS437", DOS_TEXT), ("ANSI_1256", ARABIC)] {
            for version in [DxfVersion::AC1015] {
                let doc = drawing_with_text(code_page, version, text);
                let path = scratch_path("round_trip.dxf");
                save_as_version(&doc, &path, version).expect("save");
                let bytes = std::fs::read(&path).expect("read");
                let _ = std::fs::remove_file(&path);
                let (opened, _) =
                    load_bytes_finalized(Path::new("round_trip.dxf"), bytes).expect("open");
                assert_eq!(text_of(&opened), text, "{code_page} {version:?}");
            }
        }
    }

    /// Text survives a save and an open in R2000 DWG, which writes it in the code page.
    #[test]
    fn dos_437_and_arabic_text_round_trip_through_dwg() {
        for (code_page, text) in [("DOS437", DOS_TEXT), ("ANSI_1256", ARABIC)] {
            let doc = drawing_with_text(code_page, DxfVersion::AC1015, text);
            let path = scratch_path("round_trip.dwg");
            save_as_version(&doc, &path, DxfVersion::AC1015).expect("save");
            let bytes = std::fs::read(&path).expect("read");
            let _ = std::fs::remove_file(&path);
            let (opened, _) =
                load_bytes_finalized(Path::new("round_trip.dwg"), bytes).expect("open");
            assert_eq!(text_of(&opened), text, "{code_page}");
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod atomic_write_tests {
    use super::write_file_atomically;
    use std::io::Write;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ocs_atomic_write_{tag}_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An export that fails midway must not truncate the file it replaces, and
    /// must leave no partial file behind.
    #[test]
    fn a_failed_write_keeps_the_earlier_file() {
        let dir = scratch("failed");
        let path = dir.join("model.stl");
        std::fs::write(&path, b"earlier export").unwrap();

        let result = write_file_atomically(&path, |file| {
            file.write_all(b"partial")?;
            Err(std::io::Error::other("disk full"))
        });

        assert!(result.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"earlier export");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            1,
            "the failed temp file is removed"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_complete_write_replaces_the_earlier_file() {
        let dir = scratch("complete");
        let path = dir.join("model.stl");
        std::fs::write(&path, b"earlier export").unwrap();

        write_file_atomically(&path, |file| file.write_all(b"new export")).unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new export");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }
}
