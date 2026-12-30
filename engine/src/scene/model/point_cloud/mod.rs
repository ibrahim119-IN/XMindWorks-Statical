// Point cloud scans drawn as points: the scan files a PointCloudEx entity
// names are decoded once per file version, and the points it shows (placed
// in the drawing, crops applied, coloured) are kept per placement so a
// re-tessellate or a new render set reuses them.

mod rcp;
pub(crate) mod rcs;

use codec::entities::{PointCloudExCrop, PointCloudExData};
use codec::objects::{ClassObjectData, ObjectType, PointCloudDefinition};
use codec::types::{Transform, Vector3};
use codec::CadDocument;
use rustc_hash::FxHashMap;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::SystemTime;

/// A scan file's points, in the file's own coordinates (the frame a
/// PointCloudEx places with its origin and axes).
///
/// [`load`] gives a cloud's summary: its counts, bounds, flags, scans and
/// preview, with no point decoded (`positions` and the other arrays are
/// empty). [`shown`] gives the points a display of a given stride shows, every
/// `stride`-th point of the whole cloud, decoded while reading (PT1-027).
pub struct CloudPoints {
    /// Unique per decoded file version: keys the placed point sets.
    id: u64,
    /// Every point of the cloud, shown or not.
    pub total_points: usize,
    /// The points decoded (a summary has none): for [`shown`], every
    /// `stride`-th point of the cloud in file order.
    pub positions: Vec<[f64; 3]>,
    pub colors: Vec<[u8; 3]>,
    pub intensity: Vec<u8>,
    /// Unit normals in the file's frame (empty without normals).
    pub normals: Vec<[f32; 3]>,
    pub has_rgb: bool,
    pub has_intensity: bool,
    pub has_normals: bool,
    /// Scans read (one for a scan file).
    pub scans: usize,
    /// Each scan's name (its file stem) and its points' index range.
    pub scan_ranges: Vec<ScanRange>,
    /// A project's preview picture (JPEG).
    pub preview: Option<Vec<u8>>,
    /// Bounds from the scans' headers, placed like their points: the
    /// extents a definition records.
    pub bounds: Option<[[f64; 3]; 2]>,
    /// The project's scans that are missing or unreadable, by name, and so not
    /// in the points (PT1-028).
    pub missing_scans: Vec<String>,
    /// Whether the scans carry segmentation (structured scans), which
    /// PCEXTRACT needs. The scan format decoded here has no segmentation
    /// records yet, so this is false for every scan and the extract commands
    /// refuse by name (PT1-031).
    pub segmented: bool,
}

/// A cloud's summary by file path and modification time: its scans, counts,
/// bounds and flags, with no point decoded (PT1-027). A file that fails to
/// read is remembered too, so it is not re-read on every tessellate.
pub fn load(path: &Path) -> Option<Arc<CloudPoints>> {
    type Cache = Mutex<FxHashMap<PathBuf, (SystemTime, Option<Arc<CloudPoints>>)>>;
    static CACHE: OnceLock<Cache> = OnceLock::new();
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    if let Some((stamp, cloud)) = CACHE.get_or_init(Default::default).lock().ok()?.get(path) {
        if *stamp == modified {
            return cloud.clone();
        }
    }
    let started = crate::perf::enabled().then(iced::time::Instant::now);
    let cloud = summarize(path).map(Arc::new);
    crate::perf::record(format_args!(
        "[perf] point-cloud-summary {:>7.1}ms points={} {}",
        crate::perf::elapsed_ms(started),
        cloud.as_ref().map_or(0, |cloud| cloud.total_points),
        path.display(),
    ));
    CACHE
        .get_or_init(Default::default)
        .lock()
        .ok()?
        .insert(path.to_path_buf(), (modified, cloud.clone()));
    cloud
}

/// The points a display of `stride` shows: every `stride`-th point of the
/// cloud, in file order, decoded while the scans are read so only those are
/// held (PT1-027). The decode for a stride is kept per file version; a new
/// stride (the display limit changed) decodes again.
pub fn shown(path: &Path, stride: usize) -> Option<Arc<CloudPoints>> {
    let stride = stride.max(1);
    if let Some(cloud) = cached_shown(path, stride) {
        return cloud;
    }
    // A decode a background task is running is not started again here: the
    // caller shows nothing until that task reports (PT1-027).
    if pending_decodes().lock().ok()?.contains(&(path.to_path_buf(), stride)) {
        return None;
    }
    decode_and_cache(path, stride)
}

/// The stride a cloud is shown at: every stride-th point of the cloud, so that at most
/// POINTCLOUDDENSITY per cent of POINTCLOUDPOINTMAX, in tenths by POINTCLOUDLOD, is held.
/// The same stride is used when a cloud is first decoded in the background (PT1-027).
pub(crate) fn display_stride(document: &CadDocument, path: &Path) -> Option<usize> {
    let summary = load(path)?;
    let setting_value_of = |name| setting(name).map_or(0, |s| setting_value(document, s));
    let limit = (setting_value_of("POINTCLOUDPOINTMAX")
        .saturating_mul(setting_value_of("POINTCLOUDDENSITY"))
        / 100
        * setting_value_of("POINTCLOUDLOD")
        / 10)
        .max(1) as usize;
    Some(summary.total_points.div_ceil(limit).max(1))
}

/// The shown points a cache entry holds for `stride` when the file has not changed
/// since it was decoded: `Some` with the decode (`None` when it failed), or `None`
/// when there is no current entry.
fn cached_shown(path: &Path, stride: usize) -> Option<Option<Arc<CloudPoints>>> {
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let cache = shown_cache().lock().ok()?;
    match cache.get(path) {
        Some((stamp, kept, cloud)) if *stamp == modified && *kept == stride => Some(cloud.clone()),
        _ => None,
    }
}

/// The shown-points cache: per file, the file's modification time, the stride and the
/// decode (`None` when it failed).
type ShownCache = Mutex<FxHashMap<PathBuf, (SystemTime, usize, Option<Arc<CloudPoints>>)>>;

fn shown_cache() -> &'static ShownCache {
    static CACHE: OnceLock<ShownCache> = OnceLock::new();
    CACHE.get_or_init(Default::default)
}

/// Decode a cloud's shown points for `stride` and cache them. The decode runs without
/// the cache lock, so other clouds are not held up.
fn decode_and_cache(path: &Path, stride: usize) -> Option<Arc<CloudPoints>> {
    #[cfg(test)]
    record_decode_thread(path);
    let modified = std::fs::metadata(path).and_then(|m| m.modified()).ok()?;
    let started = crate::perf::enabled().then(iced::time::Instant::now);
    let cloud = decode_shown(path, stride).map(Arc::new);
    crate::perf::record(format_args!(
        "[perf] point-cloud-decode {:>7.1}ms shown={} stride={} {}",
        crate::perf::elapsed_ms(started),
        cloud.as_ref().map_or(0, |cloud| cloud.positions.len()),
        stride,
        path.display(),
    ));
    shown_cache()
        .lock()
        .ok()?
        .insert(path.to_path_buf(), (modified, stride, cloud.clone()));
    cloud
}

/// The shown-points decodes a background task is running, by file and stride. While
/// one is pending `shown` answers `None` rather than decoding on the caller's thread.
fn pending_decodes() -> &'static Mutex<std::collections::HashSet<(PathBuf, usize)>> {
    static PENDING: OnceLock<Mutex<std::collections::HashSet<(PathBuf, usize)>>> = OnceLock::new();
    PENDING.get_or_init(Default::default)
}

/// Test hook (PT1-027): the decode threads recorded per file, in the order they ran.
#[cfg(test)]
type DecodeThreadLog = Mutex<Vec<(PathBuf, std::thread::ThreadId)>>;

#[cfg(test)]
static DECODE_THREADS: OnceLock<DecodeThreadLog> = OnceLock::new();

/// Test hook (PT1-027): record the thread that runs a shown-points decode of `path`.
/// Decodes run inside `decode_and_cache`, so a decode on the attaching thread is
/// recorded before the attach returns.
#[cfg(test)]
fn record_decode_thread(path: &Path) {
    if let Ok(mut log) = DECODE_THREADS.get_or_init(Default::default).lock() {
        log.push((path.to_path_buf(), std::thread::current().id()));
    }
}

/// Test hook (PT1-027): the threads that have run a shown-points decode of `path`.
#[cfg(test)]
pub(crate) fn decode_threads_of(path: &Path) -> Vec<std::thread::ThreadId> {
    DECODE_THREADS
        .get_or_init(Default::default)
        .lock()
        .map(|log| {
            log.iter()
                .filter(|(p, _)| p == path)
                .map(|(_, thread)| *thread)
                .collect()
        })
        .unwrap_or_default()
}

/// Test hook (PT1-027): whether a background decode of `path` at `stride` is registered
/// and not yet finished. A finished decode is cached before its registration is cleared.
#[cfg(test)]
pub(crate) fn decode_pending(path: &Path, stride: usize) -> bool {
    pending_decodes()
        .lock()
        .map(|pending| pending.contains(&(path.to_path_buf(), stride.max(1))))
        .unwrap_or(false)
}

/// Register a background decode of a cloud's shown points at `stride` (PT1-027).
/// Returns `true` when the caller must run `finish_shown_decode` on a background
/// task; `false` when the points are already decoded or already being decoded.
pub fn begin_shown_decode(path: &Path, stride: usize) -> bool {
    let stride = stride.max(1);
    if cached_shown(path, stride).is_some() {
        return false;
    }
    match pending_decodes().lock() {
        Ok(mut pending) => pending.insert((path.to_path_buf(), stride)),
        Err(_) => false,
    }
}

/// Decode and cache the shown points that `begin_shown_decode` registered, then clear
/// the registration. Returns whether the cloud decoded. Run it on a background task.
pub fn finish_shown_decode(path: &Path, stride: usize) -> bool {
    let stride = stride.max(1);
    let decoded = decode_and_cache(path, stride).is_some();
    if let Ok(mut pending) = pending_decodes().lock() {
        pending.remove(&(path.to_path_buf(), stride));
    }
    decoded
}

/// One scan a cloud is made of: its file, its name and identifier, its
/// transform (translation, rotation in degrees, scale) and its header.
struct ScanFile {
    path: PathBuf,
    name: String,
    id: String,
    transform: [[f64; 3]; 3],
    header: rcs::Header,
}

/// A cloud's scans, the names of the project's scans that could not be read,
/// and the project's preview picture.
struct Scans {
    files: Vec<ScanFile>,
    missing: Vec<String>,
    preview: Option<Vec<u8>>,
}

/// The scans of a project (.rcp) or of one scan file, read by their headers.
fn scan_files(path: &Path) -> Option<Scans> {
    let stem = |p: &Path| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let is_project = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rcp"));
    if is_project {
        // A project lists its scans with their own transforms; a scan file
        // carries the same transform in its header.
        let bytes = std::fs::read(path).ok()?;
        let read = |p: &Path| std::fs::File::open(p).ok().and_then(|mut file| rcs::read_header(&mut file));
        let (files, missing) = decode_project_scans(rcp::scans(&bytes, path)?, read);
        return Some(Scans { files, missing, preview: rcp::preview(&bytes) });
    }
    let mut file = std::fs::File::open(path).ok()?;
    let header = rcs::read_header(&mut file)?;
    let transform = [header.translation, header.rotation, header.scale];
    let id = header.id.clone();
    let files = vec![ScanFile { path: path.to_path_buf(), name: stem(path), id, transform, header }];
    Some(Scans { files, missing: Vec::new(), preview: None })
}

/// A cloud's summary: every point counted from the headers, none decoded.
fn summarize(path: &Path) -> Option<CloudPoints> {
    let scans = scan_files(path)?;
    let mut cloud = CloudPoints::of(&scans.files, scans.missing);
    cloud.preview = scans.preview;
    cloud.scan_ranges = scans
        .files
        .iter()
        .map(|scan| ScanRange { name: scan.name.clone(), id: scan_id(scan), range: 0..0 })
        .collect();
    Some(cloud)
}

/// A scan's identifier: its own, else its file's name.
fn scan_id(scan: &ScanFile) -> String {
    if scan.id.is_empty() { scan.name.clone() } else { scan.id.clone() }
}

impl CloudPoints {
    /// The summary of a cloud of `scans`: counts, flags and bounds, no points.
    fn of(scans: &[ScanFile], missing_scans: Vec<String>) -> Self {
        static NEXT_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let mut bounds: Option<[[f64; 3]; 2]> = None;
        for scan in scans {
            let place = placer(scan.transform);
            let [lo, hi] = scan.header.bounds;
            for corner in 0..8 {
                let p = place(&[
                    if corner & 1 == 0 { lo[0] } else { hi[0] },
                    if corner & 2 == 0 { lo[1] } else { hi[1] },
                    if corner & 4 == 0 { lo[2] } else { hi[2] },
                ]);
                let [min, max] = bounds.get_or_insert([p, p]);
                for k in 0..3 {
                    min[k] = min[k].min(p[k]);
                    max[k] = max[k].max(p[k]);
                }
            }
        }
        Self {
            id: NEXT_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
            total_points: scans.iter().map(|scan| scan.header.points).sum(),
            positions: Vec::new(),
            colors: Vec::new(),
            intensity: Vec::new(),
            normals: Vec::new(),
            has_rgb: scans.iter().any(|scan| scan.header.has_rgb),
            has_intensity: scans.iter().any(|scan| scan.header.has_intensity),
            has_normals: scans.iter().any(|scan| scan.header.has_normals),
            scans: scans.len(),
            scan_ranges: Vec::new(),
            preview: None,
            bounds,
            missing_scans,
            segmented: false,
        }
    }
}

/// The scan's local points placed in the cloud's frame: its scale, then its
/// rotation (degrees), then its translation.
fn placer([translation, rotation, scale]: [[f64; 3]; 3]) -> impl Fn(&[f64; 3]) -> [f64; 3] {
    let rotate = euler(rotation.map(f64::to_radians));
    move |p| {
        let s = [p[0] * scale[0], p[1] * scale[1], p[2] * scale[2]];
        let r = rotate.map(|row| row[0] * s[0] + row[1] * s[1] + row[2] * s[2]);
        [r[0] + translation[0], r[1] + translation[1], r[2] + translation[2]]
    }
}

/// The points of a cloud at `stride`: every `stride`-th point of the whole
/// cloud, counted across its scans in order (PT1-027). The points read are
/// placed as their scans place them; a scan that cannot be read again is
/// skipped, as its header was when the summary was made.
fn decode_shown(path: &Path, stride: usize) -> Option<CloudPoints> {
    let scans = scan_files(path)?;
    let mut cloud = CloudPoints::of(&scans.files, scans.missing);
    let mut global = 0usize;
    for scan in &scans.files {
        let mut file = std::fs::File::open(&scan.path).ok()?;
        let place = placer(scan.transform);
        let rotate = euler(scan.transform[1].map(f64::to_radians));
        let first = cloud.positions.len();
        let (has_rgb, cloud_rgb) = (scan.header.has_rgb, cloud.has_rgb);
        let mut found = Vec::new();
        rcs::for_each_record(&mut file, &scan.header, |index, cube_min, record| {
            if (global + index) % stride == 0 {
                found.push(rcs::point(cube_min, record));
            }
        })?;
        global += scan.header.points;
        for point in found {
            cloud.positions.push(place(&point.local));
            // A scan without colours among coloured ones shows its intensity.
            if has_rgb || !cloud_rgb {
                cloud.colors.push(point.color);
            } else {
                cloud.colors.push([point.intensity; 3]);
            }
            cloud.intensity.push(point.intensity);
            let n = point.normal;
            let r = rotate.map(|row| row[0] * f64::from(n[0]) + row[1] * f64::from(n[1]) + row[2] * f64::from(n[2]));
            cloud.normals.push(r.map(|v| v as f32));
        }
        cloud.scan_ranges.push(ScanRange { name: scan.name.clone(), id: scan_id(scan), range: first..cloud.positions.len() });
    }
    Some(cloud)
}

/// The project's scans that read, each with its transform, name and identifier,
/// and the names of the scans that are missing or unreadable (PT1-028): those
/// are left out of the points and reported, not dropped silently.
fn decode_project_scans(
    entries: Vec<rcp::ScanEntry>,
    read: impl Fn(&Path) -> Option<rcs::Header>,
) -> (Vec<ScanFile>, Vec<String>) {
    let stem = |p: &Path| p.file_stem().map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let mut scans = Vec::new();
    let mut missing = Vec::new();
    for entry in entries {
        let Some(header) = read(entry.path.as_path()) else {
            missing.push(stem(entry.path.as_path()));
            continue;
        };
        // The project's identifier, else the scan file's own.
        let id = if entry.id.is_empty() { header.id.clone() } else { entry.id.clone() };
        let transform = [entry.translation, entry.rotation, entry.scale];
        scans.push(ScanFile { name: stem(entry.path.as_path()), id, transform, path: entry.path, header });
    }
    (scans, missing)
}

/// Rotation matrix of a scan's rotation angles (radians here; projects and
/// scan headers store degrees), applied about X, then Y, then Z — the
/// reference's extents of rotated scans match this order.
fn euler([x, y, z]: [f64; 3]) -> [[f64; 3]; 3] {
    let (sx, cx) = x.sin_cos();
    let (sy, cy) = y.sin_cos();
    let (sz, cz) = z.sin_cos();
    [
        [cy * cz, sx * sy * cz - cx * sz, cx * sy * cz + sx * sz],
        [cy * sz, sx * sy * sz + cx * cz, cx * sy * sz - sx * cz],
        [-sy, sx * cy, cx * cy],
    ]
}

/// The point cloud definition a PointCloudEx names.
pub(crate) fn definition<'a>(
    document: &'a CadDocument,
    data: &PointCloudExData,
) -> Option<&'a PointCloudDefinition> {
    match document.objects.get(&data.definition_handle)? {
        ObjectType::ClassObject(object) => match &object.data {
            ClassObjectData::PointCloudDefinitionEx(definition)
            | ClassObjectData::PointCloudDefinition(definition) => Some(definition),
            _ => None,
        },
        _ => None,
    }
}

/// The scan file a PointCloudEx shows, when it exists. A stored name that is
/// relative or was moved is resolved against its drawing's folder when the
/// drawing opens or is attached, so the definition names the file itself and
/// two drawings that store the same name each show their own scan (PT1-001).
pub(crate) fn resolve_source(document: &CadDocument, data: &PointCloudExData) -> Option<PathBuf> {
    // An unloaded cloud draws as a missing one: its box and saved path.
    if definition(document, data).is_some_and(|def| !def.is_loaded) {
        return None;
    }
    let stored = definition(document, data)?.source_filename.trim();
    let path = PathBuf::from(stored.replace('\\', "/"));
    (path.is_absolute() && path.is_file()).then_some(path)
}

/// One drawn point: position as two f32 (high + low, like every other
/// renderer vertex), its colour and its world normal (zero without normals;
/// lit only then).
#[repr(C)]
#[derive(Copy, Clone, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct PointInstance {
    pub pos: [f32; 3],
    pub pos_low: [f32; 3],
    pub color: [u8; 4],
    pub normal: [i8; 4],
}

/// The points one cloud shows, placed in the drawing.
#[derive(Debug)]
pub struct PlacedCloud {
    /// Identity of the source file version, placement and crops: equal keys
    /// hold equal points, so GPU buffers are reused by key.
    pub key: u64,
    pub instances: Vec<PointInstance>,
    /// The cloud's scans carry segmentation (see [`CloudPoints::segmented`]).
    pub segmented: bool,
}

/// Every cloud a view shows, with the POINTCLOUDPOINTSIZE they draw at.
#[derive(Debug, Default)]
pub struct PointCloudSet {
    pub point_size: f32,
    pub clouds: Vec<Arc<PlacedCloud>>,
}

/// POINTCLOUDPOINTSIZE in pixels (1–10, default 2).
pub(crate) fn point_size(document: &CadDocument) -> f32 {
    crate::io::drawing_variable(document, "POINTCLOUDPOINTSIZE")
        .and_then(|v| v.trim().parse::<i16>().ok())
        .unwrap_or(2)
        .clamp(1, 10) as f32
}

/// Whether the drawing defines any point cloud, so drawings without one
/// skip the render walk.
pub(crate) fn any_definition(document: &CadDocument) -> bool {
    document.objects.values().any(|object| {
        matches!(
            object,
            ObjectType::ClassObject(object)
                if matches!(object.data, ClassObjectData::PointCloudDefinitionEx(_)
                    | ClassObjectData::PointCloudDefinition(_))
        )
    })
}

/// One scan's points in a cloud: its name (the file's), its identifier and
/// its index range.
#[derive(Debug, Clone)]
pub struct ScanRange {
    pub name: String,
    pub id: String,
    pub range: std::ops::Range<usize>,
}

/// Stands in a hidden list for the cloud's unassigned points (region 0),
/// which are every point of a cloud without regions.
pub const UNASSIGNED_OFF: &str = "*UNASSIGNED";

/// What a cloud turns off: the identifiers of its hidden scans, and
/// [`UNASSIGNED_OFF`] when its unassigned points are hidden.
pub(crate) fn hidden(data: &PointCloudExData) -> Vec<String> {
    let mut hidden = data.hidden_scans.clone();
    if data.hidden_regions.contains(&0) {
        hidden.push(UNASSIGNED_OFF.to_string());
    }
    hidden
}

/// Whether a cloud draws none of its points: its file is not found, or its
/// unassigned points or every scan are turned off.
pub(crate) fn shows_no_points(document: &CadDocument, data: &PointCloudExData) -> bool {
    let Some(cloud) = resolve_source(document, data).and_then(|path| load(&path)) else {
        return true;
    };
    data.hidden_regions.contains(&0)
        || (!cloud.scan_ranges.is_empty() && cloud.scan_ranges.iter().all(|s| data.hidden_scans.contains(&s.id)))
}

/// The points `data` shows, placed through its origin and axes and then
/// `transform` (a block instance), with its crops applied and the `hidden`
/// scans left out. `None` when the scan file is missing or unreadable.
pub(crate) fn placed(
    document: &CadDocument,
    data: &PointCloudExData,
    object_color: [u8; 3],
    transform: Option<&Transform>,
    hidden: &[String],
) -> Option<Arc<PlacedCloud>> {
    let path = resolve_source(document, data)?;
    let stride = display_stride(document, &path)?;
    let cloud = shown(&path, stride)?;
    let skipped: Vec<std::ops::Range<usize>> =
        if hidden.iter().any(|h| h == UNASSIGNED_OFF) {
            vec![0..cloud.positions.len()]
        } else {
            cloud.scan_ranges.iter().filter(|s| hidden.contains(&s.id)).map(|s| s.range.clone()).collect()
        };
    let style = Stylization::of(document, data, object_color);
    let mut origin = data.ucs_origin;
    let mut axes = [data.ucs_x_direction, data.ucs_y_direction, data.ucs_z_direction];
    if let Some(transform) = transform {
        let placed = transform.apply(origin);
        axes = axes.map(|axis| transform.apply(origin + axis) - placed);
        origin = placed;
    }
    let crops: Vec<&PointCloudExCrop> = if data.show_cropping {
        data.croppings
            .iter()
            .filter(|crop| match crop.crop_type {
                1 | 2 => crop.points.len() >= 3,
                3 => crop.points.len() >= 2,
                _ => false,
            })
            .collect()
    } else {
        Vec::new()
    };

    let mut h = rustc_hash::FxHasher::default();
    cloud.id.hash(&mut h);
    let bits = |v: &Vector3| [v.x, v.y, v.z].map(f64::to_bits);
    bits(&origin).hash(&mut h);
    axes.iter().map(bits).for_each(|v| v.hash(&mut h));
    for crop in &crops {
        let frame = [crop.plane, crop.x_direction, crop.y_direction];
        frame.iter().chain(&crop.points).map(bits).for_each(|v| v.hash(&mut h));
        (crop.inside, crop.inverted).hash(&mut h);
    }
    style.hash(&mut h);
    skipped.hash(&mut h);
    let key = h.finish();

    type Placed = Mutex<FxHashMap<u64, Weak<PlacedCloud>>>;
    static PLACED: OnceLock<Placed> = OnceLock::new();
    let placed_cache = PLACED.get_or_init(Default::default);
    if let Some(hit) = placed_cache.lock().ok()?.get(&key).and_then(Weak::upgrade) {
        return Some(hit);
    }

    let started = crate::perf::enabled().then(iced::time::Instant::now);
    let world = |p: &[f64; 3]| origin + axes[0] * p[0] + axes[1] * p[1] + axes[2] * p[2];
    // Elevation runs over the cloud's own height unless a fixed range is set.
    let (low, high) = if data.elevation_apply_to_fixed_range {
        (data.elevation_min, data.elevation_max)
    } else {
        cloud.positions.iter().fold((f64::MAX, f64::MIN), |(lo, hi), p| {
            let z = world(p).z;
            (lo.min(z), hi.max(z))
        })
    };
    let scan_color = |i: usize| {
        if cloud.has_rgb {
            cloud.colors[i]
        } else if cloud.has_intensity {
            [cloud.intensity[i]; 3]
        } else {
            object_color
        }
    };
    // A value outside a scheme's range takes the end colour, the scan
    // colour, or is hidden (`None`), as the cloud's out-of-range choice says.
    let along = |colors: &[[u8; 3]], t: f64, gradient: bool, out_of_range: i16, fixed: bool, i: usize| {
        if fixed && !(0.0..=1.0).contains(&t) {
            return match out_of_range {
                0 => Some(ramp(colors, t, gradient)),
                2 => None,
                _ => Some(scan_color(i)),
            };
        }
        Some(ramp(colors, t, gradient))
    };
    let color = |i: usize, z: f64| -> Option<[u8; 4]> {
        let [r, g, b] = match &style {
            Stylization::Object(c) => *c,
            Stylization::Normal => match cloud.normals.get(i) {
                Some(n) => {
                    let w = axes[0] * f64::from(n[0]) + axes[1] * f64::from(n[1]) + axes[2] * f64::from(n[2]);
                    let w = w / w.length().max(1e-12);
                    [w.x, w.y, w.z].map(|v| ((v + 1.0) * 127.5).round().clamp(0.0, 255.0) as u8)
                }
                None => object_color,
            },
            Stylization::Ramp { colors, gradient, intensity: true, range, out_of_range } => {
                let percent = f64::from(cloud.intensity.get(i).copied().unwrap_or(0)) * 100.0 / 255.0;
                let (from, to) = (range.0 as f64, range.1 as f64);
                along(colors, (percent - from) / (to - from).max(1e-9), *gradient, *out_of_range, true, i)?
            }
            Stylization::Ramp { colors, gradient, out_of_range, .. } => along(
                colors,
                (z - low) / (high - low).max(1e-9),
                *gradient,
                *out_of_range,
                data.elevation_apply_to_fixed_range,
                i,
            )?,
            Stylization::Scan => scan_color(i),
        };
        Some([r, g, b, 255])
    };
    let mut instances = Vec::with_capacity(cloud.positions.len());
    for (i, p) in cloud.positions.iter().enumerate() {
        if skipped.iter().any(|r| r.contains(&i)) || !crops.iter().all(|crop| keeps(crop, p)) {
            continue;
        }
        let w = world(p);
        let Some(color) = color(i, w.z) else {
            continue;
        };
        let pos = [w.x as f32, w.y as f32, w.z as f32];
        let normal = cloud.normals.get(i).map_or([0; 4], |n| {
            let v = axes[0] * f64::from(n[0]) + axes[1] * f64::from(n[1]) + axes[2] * f64::from(n[2]);
            let v = v / v.length().max(1e-12);
            [v.x, v.y, v.z, 0.0].map(|c| (c * 127.0).round() as i8)
        });
        instances.push(PointInstance {
            pos,
            pos_low: [
                (w.x - pos[0] as f64) as f32,
                (w.y - pos[1] as f64) as f32,
                (w.z - pos[2] as f64) as f32,
            ],
            color,
            normal,
        });
    }
    // Spread the points so any leading part of the list is an even sample:
    // a real-time density draws only that part.
    let instances = spread(instances);
    crate::perf::record(format_args!(
        "[perf] point-cloud-place {:>7.1}ms shown={}",
        crate::perf::elapsed_ms(started),
        instances.len(),
    ));
    let placed = Arc::new(PlacedCloud { key, instances, segmented: cloud.segmented });
    let mut cache = placed_cache.lock().ok()?;
    cache.retain(|_, weak| weak.strong_count() > 0);
    cache.insert(key, Arc::downgrade(&placed));
    Some(placed)
}

/// Every point of a cloud in the drawing's frame, for PCEXTRACT (PT1-036).
///
/// Each scan is read in full, with no display stride and no cache, so the
/// display's decode and its cache are not touched. The cloud's crops (when
/// shown) and its `hidden` scans are applied, and `keep` decides which points
/// reach `visit`, so a caller holds only the points it needs. `None` when the
/// scan file is missing or unreadable.
pub(crate) fn for_each_extraction_point(
    path: &Path,
    data: &PointCloudExData,
    hidden: &[String],
    keep: &mut dyn FnMut([f64; 3]) -> bool,
    visit: &mut dyn FnMut([f64; 3]),
) -> Option<()> {
    let scans = scan_files(path)?;
    if hidden.iter().any(|h| h == UNASSIGNED_OFF) {
        return Some(());
    }
    let origin = data.ucs_origin;
    let axes = [
        data.ucs_x_direction,
        data.ucs_y_direction,
        data.ucs_z_direction,
    ];
    let world = |p: &[f64; 3]| origin + axes[0] * p[0] + axes[1] * p[1] + axes[2] * p[2];
    let crops = shown_crops(data);
    for scan in &scans.files {
        if hidden.contains(&scan_id(scan)) {
            continue;
        }
        let mut file = std::fs::File::open(&scan.path).ok()?;
        let place = placer(scan.transform);
        rcs::for_each_record(&mut file, &scan.header, |_, cube_min, record| {
            let local = place(&rcs::point(cube_min, record).local);
            if !crops.iter().all(|crop| keeps(crop, &local)) {
                return;
            }
            let w = world(&local);
            let point = [w.x, w.y, w.z];
            if keep(point) {
                visit(point);
            }
        })?;
    }
    Some(())
}

/// The crops `placed` applies: those shown, with an outline it can use.
fn shown_crops(data: &PointCloudExData) -> Vec<&PointCloudExCrop> {
    if !data.show_cropping {
        return Vec::new();
    }
    data.croppings
        .iter()
        .filter(|crop| match crop.crop_type {
            1 | 2 => crop.points.len() >= 3,
            3 => crop.points.len() >= 2,
            _ => false,
        })
        .collect()
}

/// The items in a stride order coprime to their count: every prefix samples
/// the whole list evenly.
fn spread<T: Copy>(items: Vec<T>) -> Vec<T> {
    let n = items.len();
    if n < 3 {
        return items;
    }
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    // Near the golden section, so consecutive picks land far apart.
    let mut stride = (n as f64 * 0.618_033_988_75) as usize | 1;
    while gcd(stride, n) != 1 {
        stride += 2;
    }
    (0..n).map(|k| items[k * stride % n]).collect()
}

/// Whether a crop keeps point `p` (file coordinates). The crop is a prism
/// through the plane at `plane` spanned by its two directions; its polygon
/// is in that plane's coordinates. `inside` keeps the prism's interior and
/// `inverted` flips it.
fn keeps(crop: &PointCloudExCrop, p: &[f64; 3]) -> bool {
    // Points and crop outline on the crop plane, along its normal.
    let on_plane = |v: Vector3| {
        let d = v - crop.plane;
        Vector3::new(d.dot(&crop.x_direction), d.dot(&crop.y_direction), 0.0)
    };
    let Vector3 { x, y, .. } = on_plane(Vector3::new(p[0], p[1], p[2]));
    let points: Vec<Vector3> = crop.points.iter().copied().map(on_plane).collect();
    // A circle: its centre and a point on it.
    if crop.crop_type == 3 {
        let (c, e) = (points[0], points[1]);
        let r2 = (e.x - c.x).powi(2) + (e.y - c.y).powi(2);
        let inside = (x - c.x).powi(2) + (y - c.y).powi(2) <= r2;
        return (inside == crop.inside) != crop.inverted;
    }
    let mut inside = false;
    let mut j = points.len() - 1;
    for i in 0..points.len() {
        let (a, b) = (points[i], points[j]);
        if (a.y > y) != (b.y > y) && x < (b.x - a.x) * (y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
        j = i;
    }
    (inside == crop.inside) != crop.inverted
}

/// How a cloud's points are coloured (its stylization).
#[derive(Hash)]
enum Stylization {
    /// The scan's own colours (intensity as grey when it has none).
    Scan,
    /// The cloud's object colour.
    Object([u8; 3]),
    /// Each point's world normal as a colour, (n + 1) / 2 per component.
    Normal,
    /// A colour scheme over intensity (per cent, in the range given) or
    /// elevation, blended or in bands; values out of range per
    /// `out_of_range` (0 end colours, 1 scan colours, 2 hidden).
    Ramp { colors: Vec<[u8; 3]>, gradient: bool, intensity: bool, range: (i64, i64), out_of_range: i16 },
}

impl Stylization {
    fn of(document: &CadDocument, data: &PointCloudExData, object_color: [u8; 3]) -> Self {
        let (scheme, intensity, gradient) = match data.stylization_type {
            2 => return Self::Object(object_color),
            3 => return Self::Normal,
            5 => (&data.intensity_color_scheme, true, data.intensity_as_gradient),
            4 => (&data.current_color_scheme, false, data.elevation_as_gradient),
            // Classification has no data here: scan colours.
            _ => return Self::Scan,
        };
        let colors = ramp_colors(document, scheme, if intensity { "Spectrum" } else { "Earth" });
        let range = if intensity && data.intensity_max > data.intensity_min {
            (i64::from(data.intensity_min), i64::from(data.intensity_max))
        } else {
            (0, 100)
        };
        let out_of_range =
            if intensity { data.intensity_out_of_range_behavior } else { data.elevation_out_of_range_behavior };
        Self::Ramp { colors, gradient, intensity, range: (range.0, range.1), out_of_range }
    }
}

/// The colour schemes a new drawing's colour map carries, high end first.
const BUILTIN_RAMPS: [(&str, &[u32]); 7] = [
    ("Hydro", &[0x00bfff, 0x007ca5, 0x005f7f, 0x00394c, 0x00264c, 0x00134c, 0x00004c, 0x000026]),
    ("Grayscale", &[0xffffff, 0xcccccc, 0x999999, 0x666666, 0x333333, 0x000000]),
    ("Earth", &[0xffffc8, 0xf0d796, 0xe1af64, 0xd28732, 0xc35f00]),
    ("Blues", &[0x0000ff, 0x0000a5, 0x00007f, 0x00004c, 0x000026]),
    ("Greens", &[0x00ff00, 0x00a500, 0x007f00, 0x004c00, 0x002600]),
    ("Spectrum", &[0xff00ff, 0x0000ff, 0x00ffff, 0x00ff00, 0xffff00, 0xff0000]),
    ("Reds", &[0xff0000, 0xa50000, 0x7f0000, 0x4c0000, 0x260000]),
];

fn rgb(color: u32) -> [u8; 3] {
    [(color >> 16) as u8, (color >> 8) as u8, color as u8]
}

/// The colour schemes the drawing offers (identifier, name, colours high end
/// first): its colour map's, or the built-in ones.
pub(crate) fn schemes(document: &CadDocument) -> Vec<(String, String, Vec<[u8; 3]>)> {
    for object in document.objects.values() {
        let ObjectType::ClassObject(object) = object else {
            continue;
        };
        let ClassObjectData::PointCloudColorMap(map) = &object.data else {
            continue;
        };
        if !map.color_ramps.is_empty() {
            return map
                .color_ramps
                .iter()
                .map(|r| {
                    let colors = r.colors.iter().filter(|c| c.visible).map(|c| rgb(c.color as u32)).collect();
                    (r.id.clone(), r.name.clone(), colors)
                })
                .collect();
        }
    }
    BUILTIN_RAMPS
        .iter()
        .map(|(name, colors)| {
            let id = crate::entities::extended::point_cloud_ramp_id(name).to_string();
            (id, name.to_string(), colors.iter().map(|c| rgb(*c)).collect())
        })
        .collect()
}

/// The schemes new intensity and elevation colouring starts from: the
/// colour map's defaults, else Spectrum and Earth.
pub(crate) fn default_schemes(document: &CadDocument) -> (String, String) {
    let map = document.objects.values().find_map(|object| match object {
        ObjectType::ClassObject(object) => match &object.data {
            ClassObjectData::PointCloudColorMap(map) => Some(map),
            _ => None,
        },
        _ => None,
    });
    let pick = |stored: Option<&String>, name: &str| {
        stored
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| crate::entities::extended::point_cloud_ramp_id(name).to_string())
    };
    (
        pick(map.map(|m| &m.default_intensity_scheme), "Spectrum"),
        pick(map.map(|m| &m.default_elevation_scheme), "Earth"),
    )
}

/// A scheme's colours: from the drawing's colour map when it has the scheme,
/// else the built-in one of that name (or `fallback` for an unset scheme).
fn ramp_colors(document: &CadDocument, id: &str, fallback: &str) -> Vec<[u8; 3]> {
    for object in document.objects.values() {
        let ObjectType::ClassObject(object) = object else {
            continue;
        };
        let ClassObjectData::PointCloudColorMap(map) = &object.data else {
            continue;
        };
        if let Some(found) = map.color_ramps.iter().find(|r| !id.is_empty() && r.id.eq_ignore_ascii_case(id)) {
            let colors: Vec<[u8; 3]> =
                found.colors.iter().filter(|c| c.visible).map(|c| rgb(c.color as u32)).collect();
            if !colors.is_empty() {
                return colors;
            }
        }
    }
    let name = crate::entities::extended::POINT_CLOUD_RAMPS
        .iter()
        .find(|(_, guid)| guid.eq_ignore_ascii_case(id))
        .map_or(fallback, |(name, _)| name);
    BUILTIN_RAMPS
        .iter()
        .find(|(ramp, _)| *ramp == name)
        .map_or_else(|| vec![[255; 3]], |(_, colors)| colors.iter().map(|c| rgb(*c)).collect())
}

/// The colour at `t` (0–1, clamped) along a scheme: blended between its
/// colours, or the band `t` falls in. A scheme lists its high end first
/// (Spectrum: magenta at the highest value, red at the lowest).
fn ramp(colors: &[[u8; 3]], t: f64, gradient: bool) -> [u8; 3] {
    let t = 1.0 - if t.is_finite() { t.clamp(0.0, 1.0) } else { 0.0 };
    if colors.len() < 2 {
        return colors.first().copied().unwrap_or([255; 3]);
    }
    if !gradient {
        return colors[((t * colors.len() as f64) as usize).min(colors.len() - 1)];
    }
    let x = t * (colors.len() - 1) as f64;
    let k = (x as usize).min(colors.len() - 2);
    let f = x - k as f64;
    let (a, b) = (colors[k], colors[k + 1]);
    [0, 1, 2].map(|c| (f64::from(a[c]) + (f64::from(b[c]) - f64::from(a[c])) * f).round() as u8)
}

/// A point cloud system variable: its default and the integers it takes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Setting {
    pub name: &'static str,
    pub default: i64,
    min: i64,
    max: i64,
}

/// The reference's defaults and ranges.
const SETTINGS: [Setting; 15] = [
    Setting { name: "POINTCLOUDDENSITY", default: 15, min: 1, max: 100 },
    Setting { name: "POINTCLOUDRTDENSITY", default: 5, min: 1, max: 100 },
    Setting { name: "POINTCLOUDPOINTSIZE", default: 2, min: 1, max: 10 },
    Setting { name: "POINTCLOUDLOD", default: 10, min: 1, max: 10 },
    Setting { name: "POINTCLOUDLOCK", default: 0, min: 0, max: 1 },
    Setting { name: "POINTCLOUDAUTOUPDATE", default: 0, min: 0, max: 1 },
    Setting { name: "POINTCLOUDVISRETAIN", default: 1, min: 0, max: 1 },
    Setting { name: "POINTCLOUDSHADING", default: 0, min: 0, max: 1 },
    Setting { name: "POINTCLOUD2DVSDISPLAY", default: 0, min: 0, max: 1 },
    Setting { name: "POINTCLOUDLIGHTSOURCE", default: 0, min: 0, max: 1 },
    Setting { name: "POINTCLOUDLIGHTING", default: 0, min: 0, max: 2 },
    Setting { name: "POINTCLOUDBOUNDARY", default: 1, min: 0, max: 2 },
    Setting { name: "POINTCLOUDCACHESIZE", default: 512, min: 0, max: 32000 },
    Setting { name: "POINTCLOUDPOINTMAX", default: 10_000_000, min: 1_000_000, max: 25_000_000 },
    Setting { name: "POINTCLOUDPOINTMAXLEGACY", default: 1_500_000, min: 1_500_000, max: 10_000_000 },
];

/// How a value was refused: the lines to show, and whether the prompt asks
/// again (a small range) or the command ends (the point and cache limits).
pub(crate) struct Refusal {
    pub lines: Vec<String>,
    pub ask_again: bool,
}

impl Setting {
    pub(crate) fn check(&self, text: &str) -> Result<i64, Refusal> {
        let Ok(value) = text.trim().parse::<i64>() else {
            return Err(Refusal { lines: vec!["Requires an integer value.".to_string()], ask_again: true });
        };
        if (self.min..=self.max).contains(&value) {
            return Ok(value);
        }
        Err(if self.max > 100 {
            Refusal {
                lines: vec![format!("Cannot set {} to that value.", self.name), "*Invalid*".to_string()],
                ask_again: false,
            }
        } else if self.min == 0 && self.max == 1 {
            Refusal { lines: vec!["Requires 0 or 1 only.".to_string()], ask_again: true }
        } else {
            Refusal {
                lines: vec![format!("Requires an integer between {} and {}.", self.min, self.max)],
                ask_again: true,
            }
        })
    }
}

pub(crate) fn setting(name: &str) -> Option<Setting> {
    SETTINGS.iter().copied().find(|setting| setting.name.eq_ignore_ascii_case(name))
}

/// A setting's value in the drawing, or its default.
pub(crate) fn setting_value(document: &CadDocument, setting: Setting) -> i64 {
    crate::io::drawing_variable(document, setting.name)
        .and_then(|value| value.trim().parse::<i64>().ok())
        // A drawing value outside the setting's range is not used (PT1-029).
        .filter(|value| (setting.min..=setting.max).contains(value))
        .unwrap_or(setting.default)
}

/// A cloud's placement with no offset and no crops, for tests: its points stay
/// where the scan file holds them.
#[cfg(test)]
pub(crate) fn test_data() -> PointCloudExData {
    use codec::types::Vector3;
    PointCloudExData {
        class_version: 1,
        extents_min: Vector3::new(0.0, 0.0, 0.0),
        extents_max: Vector3::new(0.0, 0.0, 0.0),
        ucs_origin: Vector3::new(0.0, 0.0, 0.0),
        ucs_x_direction: Vector3::new(1.0, 0.0, 0.0),
        ucs_y_direction: Vector3::new(0.0, 1.0, 0.0),
        ucs_z_direction: Vector3::new(0.0, 0.0, 1.0),
        locked: false,
        definition_handle: codec::Handle::NULL,
        reactor_handle: codec::Handle::NULL,
        name: String::new(),
        show_intensity: false,
        show_cropping: true,
        hidden_scans: Vec::new(),
        hidden_regions: Vec::new(),
        stylization_type: 1,
        intensity_color_scheme: String::new(),
        current_color_scheme: String::new(),
        classification_color_scheme: String::new(),
        elevation_min: 0.0,
        elevation_max: 0.0,
        intensity_min: 0,
        intensity_max: 100,
        intensity_out_of_range_behavior: 1,
        elevation_out_of_range_behavior: 1,
        elevation_apply_to_fixed_range: false,
        intensity_as_gradient: true,
        elevation_as_gradient: false,
        croppings: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// PT1-036: the points PCEXTRACT reads are the scan's own points at full
    /// stride, in the drawing's frame. With the identity placement they are
    /// the points `shown` decodes at stride 1, in the same order, and a hidden
    /// scan leaves them out.
    #[test]
    fn the_extraction_points_are_the_scan_points_at_full_stride() {
        let dir =
            std::env::temp_dir().join(format!("tyrex-extraction-points-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("extraction-scan.rcs");
        std::fs::write(&file, rcs::synthetic_scan(&[5, 7])).unwrap();
        let data = test_data();

        let mut read = Vec::new();
        for_each_extraction_point(&file, &data, &[], &mut |_| true, &mut |p| read.push(p))
            .expect("the scan reads");
        let every = shown(&file, 1).expect("every point decodes");
        assert_eq!(read.len(), 12, "every point is read");
        assert_eq!(read, every.positions, "the same points, in the same order");

        let mut kept = 0usize;
        for_each_extraction_point(&file, &data, &[], &mut |p| p[0] > 0.0015, &mut |_| {
            kept += 1
        })
        .expect("the scan reads");
        let beyond = every.positions.iter().filter(|p| p[0] > 0.0015).count();
        assert_eq!(kept, beyond, "keep decides which points are visited");

        let mut hidden_points = 0usize;
        let hide = vec!["extraction-scan".to_string()];
        for_each_extraction_point(&file, &data, &hide, &mut |_| true, &mut |_| {
            hidden_points += 1
        })
        .expect("the scan reads");
        assert_eq!(hidden_points, 0, "a hidden scan is left out");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-027: a cloud's summary counts every point from the headers and decodes
    /// none; the shown points at a stride are every stride-th point of the whole
    /// cloud, in file order.
    #[test]
    fn a_summary_counts_every_point_and_a_shown_decode_keeps_every_nth() {
        let dir = std::env::temp_dir().join(format!("tyrex-cloud-summary-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("synthetic-scan.rcs");
        std::fs::write(&file, rcs::synthetic_scan(&[5, 7, 3])).unwrap();

        let summary = load(&file).expect("a synthetic scan has a summary");
        assert_eq!(summary.total_points, 15, "counted from the directory");
        assert!(summary.positions.is_empty(), "a summary decodes no points");
        assert_eq!(summary.scans, 1);
        assert!(summary.has_rgb && summary.has_intensity && !summary.has_normals);

        let full = shown(&file, 1).expect("every point decodes");
        assert_eq!(full.positions.len(), 15);
        let sampled = shown(&file, 4).expect("every fourth point decodes");
        let expected: Vec<[f64; 3]> = full.positions.iter().copied().step_by(4).collect();
        assert_eq!(sampled.positions, expected, "every fourth point of the whole cloud");
        assert!(sampled.positions.len() <= 15usize.div_ceil(4), "no more than the stride allows");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-028: a project scan that cannot be read is left out and named, not
    /// dropped silently; with no scan readable, none is found.
    #[test]
    fn a_project_scan_that_cannot_be_read_is_named() {
        let entry = |path: &str| rcp::ScanEntry {
            path: PathBuf::from(path),
            id: String::new(),
            translation: [0.0; 3],
            rotation: [0.0; 3],
            scale: [1.0; 3],
        };
        let (found, missing) = decode_project_scans(
            vec![entry("scans/Lobby.rcs"), entry("scans/Roof.rcs")],
            |_| None,
        );
        assert!(found.is_empty(), "no scan reads, so none is found");
        assert_eq!(missing, vec!["Lobby".to_string(), "Roof".to_string()]);
    }

    /// PT1-028: a project whose second scan is gone loads the first scan's
    /// points and names the missing one, through `load` on the project file.
    #[test]
    fn a_project_with_a_missing_scan_loads_the_rest_and_names_it() {
        use std::io::Write;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!("ocs_pc_missing_scan_{}_{nanos}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        let scans = root.join("scans");
        std::fs::create_dir_all(&scans).unwrap();
        std::fs::write(scans.join("Lobby.rcs"), rcs::synthetic_scan(&[3, 2])).unwrap();
        let xml = concat!(
            "<?xml version=\"1.0\"?><Project>",
            "<VoxelTreeRunTime Id=\"lobby\"><RelativePath Value=\"scans\\Lobby.rcs\"/></VoxelTreeRunTime>",
            "<VoxelTreeRunTime Id=\"roof\"><RelativePath Value=\"scans\\Roof.rcs\"/></VoxelTreeRunTime>",
            "</Project>"
        );
        let project = root.join("site.rcp");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&project).unwrap());
        zip.start_file("project.xml", zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(xml.as_bytes()).unwrap();
        zip.finish().unwrap();

        let loaded = load(&project).expect("the project loads with the scan that is there");
        assert_eq!(loaded.missing_scans, vec!["Roof".to_string()], "the missing scan is named");
        assert_eq!(loaded.total_points, 5, "the readable scan's points are counted");
        assert_eq!(loaded.scans, 1, "the readable scan is kept");
        let _ = std::fs::remove_dir_all(&root);
    }
}
