//! Cross-platform PDF underlay rasterisation.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::Pdf;
use hayro::vello_cpu::color::palette::css::{TRANSPARENT, WHITE};
use hayro::{RenderCache, RenderSettings};

/// One rasterised PDF page. `dpi` ties its pixel size to its physical size.
pub struct PdfPage {
    pub pixels: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    pub dpi: f32,
}

const RASTER_DPI: f32 = 150.0;

/// Ceiling on the print raster's pixel count (RGBA ⇒ ×4 bytes): an ANSI E
/// sheet at 300 DPI is ~135 M px and stays under it, while a crafted
/// MediaBox cannot ask hayro for a multi-gigabyte pixmap — its `u16`
/// dimensions saturate at 65 535, i.e. a 17 GB allocation (abort or a
/// multi-minute freeze).
const MAX_PRINT_RASTER_PIXELS: f64 = 268_435_456.0;

/// Source path, page, DPI bits and whether the page background is transparent.
type PageKey = (String, String, u32, bool);

/// Rasters kept in the page memo. A display raster is up to about 38 MB, so
/// only the newest few are held; an evicted one is rasterised again on demand.
const MAX_PAGE_RASTERS: usize = 8;

/// A memo that keeps the `cap` most recently used entries.
pub(crate) struct Memo<K, V> {
    tick: u64,
    cap: usize,
    entries: HashMap<K, (u64, V)>,
}

impl<K: std::hash::Hash + Eq + Clone, V: Clone> Memo<K, V> {
    pub(crate) fn new(cap: usize) -> Self {
        Self { tick: 0, cap, entries: HashMap::new() }
    }

    pub(crate) fn get(&mut self, key: &K) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        self.entries.get_mut(key).map(|(used, value)| {
            *used = tick;
            value.clone()
        })
    }

    pub(crate) fn insert(&mut self, key: K, value: V) {
        self.tick += 1;
        self.entries.insert(key, (self.tick, value));
        while self.entries.len() > self.cap {
            let oldest = self
                .entries
                .iter()
                .min_by_key(|(_, (used, _))| *used)
                .map(|(key, _)| key.clone());
            match oldest {
                Some(key) => {
                    self.entries.remove(&key);
                }
                None => break,
            }
        }
    }

    pub(crate) fn retain(&mut self, mut keep: impl FnMut(&K) -> bool) {
        self.entries.retain(|key, _| keep(key));
    }
}

type PageMemo = Mutex<Memo<PageKey, Option<Arc<PdfPage>>>>;

fn page_cache() -> &'static PageMemo {
    static CACHE: OnceLock<PageMemo> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Memo::new(MAX_PAGE_RASTERS)))
}

fn source_cache() -> &'static Mutex<HashMap<String, Arc<Vec<u8>>>> {
    static SOURCES: OnceLock<Mutex<HashMap<String, Arc<Vec<u8>>>>> = OnceLock::new();
    SOURCES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Keep bytes selected through a file dialog. Browsers expose no reusable path,
/// while native builds also benefit by avoiding a second disk read.
pub fn register_source(path: &str, bytes: Arc<Vec<u8>>) {
    source_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path.to_string(), bytes);
    page_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|(cached_path, _, _, _)| cached_path != path);
    adjusted_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|key| key.0 != path);
    super::pdf_vector::forget(path);
    super::pdf_layers::forget(path);
    page_size_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|key| key.0 != path);
    // Layer overrides made from the old bytes are stale too.
    let mut order = derived_order().lock().unwrap_or_else(|error| error.into_inner());
    let mut sources = source_cache().lock().unwrap_or_else(|error| error.into_inner());
    order.retain(|known| {
        let stale = derived_base(known) == path;
        if stale {
            sources.remove(known);
        }
        !stale
    });
}

/// Derived layer sources kept per file. Each one is a full copy of the file,
/// so only the newest few are kept; an older layer state is rebuilt when shown.
const MAX_DERIVED_PER_SOURCE: usize = 4;

/// The file a derived layer source (`<file>#layers-off=...`) was made from.
fn derived_base(key: &str) -> &str {
    key.rfind("#layers-off=").map_or(key, |at| &key[..at])
}

fn derived_order() -> &'static Mutex<Vec<String>> {
    static ORDER: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    ORDER.get_or_init(|| Mutex::new(Vec::new()))
}

/// Register bytes under a derived source name (a layer override of a
/// file), leaving the file's own caches alone. At most
/// `MAX_DERIVED_PER_SOURCE` derived sources per file are kept: the oldest
/// go first.
pub(crate) fn register_derived_source(key: &str, bytes: Arc<Vec<u8>>) {
    let base = derived_base(key).to_string();
    let mut order = derived_order().lock().unwrap_or_else(|error| error.into_inner());
    let mut sources = source_cache().lock().unwrap_or_else(|error| error.into_inner());
    order.retain(|known| known != key);
    order.push(key.to_string());
    sources.insert(key.to_string(), bytes);
    while order.iter().filter(|known| derived_base(known) == base).count() > MAX_DERIVED_PER_SOURCE {
        let Some(at) = order.iter().position(|known| derived_base(known) == base) else {
            break;
        };
        let old = order.remove(at);
        sources.remove(&old);
    }
}

/// Rasterise a 1-based PDF page, memoised by source path and page name.
pub fn rasterize_page(path: &str, page: &str) -> Option<Arc<PdfPage>> {
    rasterize_page_at_dpi(path, page, RASTER_DPI)
}

/// Rasterise a 1-based PDF page at a caller-chosen DPI, memoised per source
/// path, page and DPI (print quality differs from the on-screen 150 DPI).
pub fn rasterize_page_at_dpi(path: &str, page: &str, dpi: f32) -> Option<Arc<PdfPage>> {
    rasterize_cached(path, page, dpi, false)
}

/// Rasterise a page for display: no page background (transparent pixels
/// outside the drawn content) and straight, not premultiplied, alpha — the
/// page is drawn over the drawing background like its vector content.
pub fn rasterize_page_display(path: &str, page: &str) -> Option<Arc<PdfPage>> {
    rasterize_cached(path, page, RASTER_DPI, true)
}

/// The display DPI steps. A page shown at another size is rasterised at the
/// next step up (never blurrier than asked), so zooming selects one of a few
/// rasters rather than a new one for every zoom step.
const DISPLAY_DPI_STEPS: [f32; 12] = [8.0, 12.0, 16.0, 24.0, 32.0, 48.0, 64.0, 96.0, 128.0, 150.0, 300.0, 600.0];

/// The highest DPI a screen raster is asked for when the view is zoomed in (PT1-019).
pub const MAX_DISPLAY_DPI: f32 = 600.0;

/// The display raster at a lower DPI for a page shown small on screen
/// (never above the on-screen 150 DPI).
pub fn rasterize_page_display_at(path: &str, page: &str, dpi: f32) -> Option<Arc<PdfPage>> {
    let wanted = dpi.clamp(1.0, MAX_DISPLAY_DPI);
    let step = DISPLAY_DPI_STEPS
        .iter()
        .copied()
        .find(|step| *step >= wanted)
        .unwrap_or(MAX_DISPLAY_DPI);
    rasterize_cached(path, page, step, true)
}

/// The DPI of the full-size display raster.
pub const DISPLAY_DPI: f32 = RASTER_DPI;

/// The most pixels a screen raster of a PDF page holds: 16.7 million, 64 MB of RGBA
/// (PT1-019). A page larger than this at the wanted resolution is rasterised at the
/// resolution this bound allows, and `display_cap_note` says so.
pub const MAX_DISPLAY_RASTER_PIXELS: f64 = 16_777_216.0;

/// The longest side a screen raster of a PDF page may have (PT1-019), so a long, thin
/// sheet stays within the pixel formats the rasteriser can address.
pub const MAX_DISPLAY_SIDE: f64 = 8192.0;

fn rasterize_cached(path: &str, page: &str, dpi: f32, transparent: bool) -> Option<Arc<PdfPage>> {
    let key = (path.to_string(), page.to_string(), dpi.to_bits(), transparent);
    if let Some(hit) = page_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
    {
        return hit;
    }

    let built = rasterize_uncached(path, page, dpi, transparent);
    page_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, built.clone());
    built
}

/// Rasterise without touching the memo: for one-off consumers such as a
/// print job, whose 300 DPI page would otherwise stay cached for the whole
/// session (tens of megabytes per sheet).
pub fn rasterize_page_at_dpi_uncached(path: &str, page: &str, dpi: f32) -> Option<Arc<PdfPage>> {
    rasterize_uncached(path, page, dpi, false)
}

fn rasterize_uncached(path: &str, page: &str, dpi: f32, transparent: bool) -> Option<Arc<PdfPage>> {
    let bytes = source_bytes(path)?;
    let pdf = Pdf::new(bytes).ok()?;
    // A page reference that is not a page number shows no raster (PT1-022).
    let page_no = page.trim().parse::<usize>().ok()?;
    let page = pdf.pages().get(page_no.checked_sub(1)?)?;
    let mut scale = dpi / 72.0;
    let mut effective_dpi = dpi;
    // Page size in points, straight from the file's MediaBox/CropBox.
    let (page_w, page_h) = page.render_dimensions();
    let longest = (page_w as f64).max(page_h as f64);
    if longest.is_finite() && longest > 0.0 {
        // A transparent raster is a screen raster; zoomed in, it may go past the
        // print DPI up to MAX_DISPLAY_DPI, still within the pixel bound below.
        if dpi <= DISPLAY_DPI || (transparent && dpi <= MAX_DISPLAY_DPI) {
            // A screen raster holds at most MAX_DISPLAY_RASTER_PIXELS, and no side
            // longer than MAX_DISPLAY_SIDE (PT1-019). The page maps onto the same
            // world rect whatever the pixel count, so the bound only lowers the
            // resolution; `display_cap_note` says when it does.
            let wanted_w = page_w as f64 * f64::from(dpi) / 72.0;
            let wanted_h = page_h as f64 * f64::from(dpi) / 72.0;
            let shrink = (MAX_DISPLAY_RASTER_PIXELS / (wanted_w * wanted_h))
                .sqrt()
                .min(MAX_DISPLAY_SIDE / wanted_w.max(wanted_h))
                .min(1.0);
            if shrink < 1.0 {
                scale = (f64::from(dpi) / 72.0 * shrink) as f32;
                effective_dpi = (f64::from(dpi) * shrink) as f32;
            }
        } else {
            // Print keeps the exact DPI — the sheet size in millimetres is
            // derived from it (`page.width / dpi`) — so an oversized page
            // is refused instead of rescaled (a rescale would print the
            // wrong physical size).
            let pw = page_w as f64 * f64::from(dpi) / 72.0;
            let ph = page_h as f64 * f64::from(dpi) / 72.0;
            if !(pw.is_finite() && ph.is_finite()) || pw * ph > MAX_PRINT_RASTER_PIXELS {
                return None;
            }
        }
    }
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: if transparent { TRANSPARENT } else { WHITE },
            ..Default::default()
        },
    );
    let width = u32::from(pixmap.width());
    let height = u32::from(pixmap.height());
    let mut pixels = pixmap.data_as_u8_slice().to_vec();
    if transparent {
        unpremultiply(&mut pixels);
    }
    Some(Arc::new(PdfPage {
        pixels: Arc::new(pixels),
        width,
        height,
        dpi: effective_dpi,
    }))
}

/// A page rasterised from in-memory PDF bytes: opaque RGBA pixels, rows
/// top-down, on a white sheet.
pub struct RasterPage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Rasterise the first page of in-memory PDF bytes at `dpi`. The plot preview
/// and PNG output use it on the plot's own PDF, so they show what the plot
/// writes; nothing is memoised, since each output is rendered once.
pub fn rasterize_pdf_first_page(bytes: Arc<Vec<u8>>, dpi: f32) -> Result<RasterPage, String> {
    let pdf = Pdf::new(bytes).map_err(|_| "the plot output is not a readable PDF".to_string())?;
    let page = pdf
        .pages()
        .get(0)
        .ok_or_else(|| "the plot output has no page".to_string())?;
    let scale = dpi / 72.0;
    let (page_w, page_h) = page.render_dimensions();
    let pixels_w = f64::from(page_w) * f64::from(scale);
    let pixels_h = f64::from(page_h) * f64::from(scale);
    if !(pixels_w.is_finite() && pixels_h.is_finite())
        || pixels_w <= 0.0
        || pixels_h <= 0.0
        || pixels_w * pixels_h > MAX_PRINT_RASTER_PIXELS
    {
        return Err("the sheet is too large to rasterise at this resolution".to_string());
    }
    let pixmap = hayro::render(
        page,
        &RenderCache::new(),
        &InterpreterSettings::default(),
        &RenderSettings {
            x_scale: scale,
            y_scale: scale,
            bg_color: WHITE,
            ..Default::default()
        },
    );
    Ok(RasterPage {
        width: u32::from(pixmap.width()),
        height: u32::from(pixmap.height()),
        rgba: pixmap.data_as_u8_slice().to_vec(),
    })
}

/// One page of a PDF as the dialogs list it: its size in inches (MediaBox or
/// CropBox at 72 points per inch) and a thumbnail `side_px` pixels on its
/// longest side. A page that cannot be rendered has no thumbnail.
pub struct PageSheet {
    pub size_inches: (f64, f64),
    pub thumb: Option<RasterPage>,
}

/// Reads and parses a PDF once, then hands each page to `each` in page order
/// as it is rendered (PT1-026), so a dialog can show pages while the rest are
/// still being drawn. `each` returns false to stop (the dialog has closed).
/// A file that cannot be read or parsed hands over no pages.
pub fn each_page_sheet(path: &str, side_px: f64, mut each: impl FnMut(usize, PageSheet) -> bool) {
    let Some(bytes) = source_bytes(path) else {
        return;
    };
    let Ok(pdf) = Pdf::new(bytes) else {
        return;
    };
    let pages = pdf.pages();
    for index in 0..pages.len() {
        let Some(page) = pages.get(index) else {
            break;
        };
        let (w, h) = page.render_dimensions();
        let (width, height) = (f64::from(w), f64::from(h));
        let longest = width.max(height);
        let thumb = (longest.is_finite() && longest > 0.0).then(|| {
            let scale = (side_px / longest) as f32;
            let pixmap = hayro::render(
                page,
                &RenderCache::new(),
                &InterpreterSettings::default(),
                &RenderSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                    ..Default::default()
                },
            );
            RasterPage {
                width: u32::from(pixmap.width()),
                height: u32::from(pixmap.height()),
                rgba: pixmap.data_as_u8_slice().to_vec(),
            }
        });
        let sheet = PageSheet { size_inches: (width / 72.0, height / 72.0), thumb };
        if !each(index, sheet) {
            break;
        }
    }
}

fn unpremultiply(pixels: &mut [u8]) {
    for px in pixels.chunks_exact_mut(4) {
        let a = px[3] as u32;
        if a != 0 && a != 255 {
            for c in &mut px[..3] {
                *c = ((*c as u32 * 255 + a / 2) / a).min(255) as u8;
            }
        }
    }
}

fn rgb_to_hsl([r, g, b]: [f32; 3]) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let l = (max + min) / 2.0;
    let d = max - min;
    if d <= f32::EPSILON {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    } / 6.0;
    (h, s, l)
}

fn hsl_to_rgb(h: f32, s: f32, l: f32) -> [f32; 3] {
    if s <= f32::EPSILON {
        return [l; 3];
    }
    let q = if l < 0.5 { l * (1.0 + s) } else { l + s - l * s };
    let p = 2.0 * l - q;
    let channel = |t: f32| {
        let t = t.rem_euclid(1.0);
        if t < 1.0 / 6.0 {
            p + (q - p) * 6.0 * t
        } else if t < 0.5 {
            q
        } else if t < 2.0 / 3.0 {
            p + (q - p) * (2.0 / 3.0 - t) * 6.0
        } else {
            p
        }
    };
    [channel(h + 1.0 / 3.0), channel(h), channel(h - 1.0 / 3.0)]
}

/// Page counts and page sizes that were read, per source: the dialogs and the
/// underlay build ask for them on every keystroke or rebuild. Only successful
/// reads are kept, so a file that appears later is read then.
type SizeMemo = Mutex<Memo<(String, String), (f64, f64)>>;

fn page_size_cache() -> &'static SizeMemo {
    static CACHE: OnceLock<SizeMemo> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Memo::new(64)))
}

/// Where a page's display raster is capped (PT1-019): its longest side is held
/// to `RASTER_SIDE` pixels, so a page larger than that at the highest display
/// DPI is shown softer when zoomed in. A note for such a page, None otherwise.
pub fn display_cap_note(path: &str, page: &str) -> Option<String> {
    let (width, height) = page_size_inches(path, page)?;
    let wanted_pixels = (width * f64::from(RASTER_DPI)) * (height * f64::from(RASTER_DPI));
    (wanted_pixels > MAX_DISPLAY_RASTER_PIXELS || width.max(height) * f64::from(RASTER_DPI) > MAX_DISPLAY_SIDE)
        .then(|| {
            format!(
                "Page {page} is shown at up to {} pixels; zoomed-in views are scaled from that.",
                MAX_DISPLAY_RASTER_PIXELS as i64
            )
        })
}

/// Number of pages in a PDF source.
pub fn page_count(path: &str) -> Option<usize> {
    let bytes = source_bytes(path)?;
    let pdf = Pdf::new(bytes).ok()?;
    Some(pdf.pages().len())
}

/// Size of a 1-based page in inches (its rendered width and height at 72
/// points per inch). An underlay is one drawing unit per page inch.
pub fn page_size_inches(path: &str, page: &str) -> Option<(f64, f64)> {
    let key = (path.to_string(), page.to_string());
    if let Some(hit) = page_size_cache().lock().unwrap_or_else(|e| e.into_inner()).get(&key) {
        return Some(hit);
    }
    let bytes = source_bytes(path)?;
    let pdf = Pdf::new(bytes).ok()?;
    let page_no = page.trim().parse::<usize>().ok()?;
    let page = pdf.pages().get(page_no.checked_sub(1)?)?;
    let (w, h) = page.render_dimensions();
    let size = (w as f64 / 72.0, h as f64 / 72.0);
    page_size_cache().lock().unwrap_or_else(|e| e.into_inner()).insert(key, size);
    Some(size)
}

/// Display adjustments of an underlay page, applied to its display raster.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PageAdjust {
    /// 0..=100; 100 keeps the colours, lower values pull their lightness
    /// towards `contrast_pivot` (hue and saturation kept).
    pub contrast: u8,
    /// The lightness contrast 0 leaves every colour at, in thousandths:
    /// measured 500 for PDF and 243 for DWF; a DGN model's follows its
    /// colours.
    pub contrast_pivot: u16,
    pub monochrome: bool,
    /// Lighten dark, unsaturated content on a dark background (black lines
    /// and text become white), keeping coloured content.
    pub adjust_for_background: bool,
    pub dark_background: bool,
    /// A fade blended into the colours before the contrast (a DGN
    /// model's): the background and the share, 0..=100, of the way each
    /// colour is taken to it.
    pub fade_before_contrast: Option<([u8; 3], u8)>,
}

type AdjustKey = (String, String, PageAdjust);

fn adjusted_cache() -> &'static Mutex<Memo<AdjustKey, Arc<Vec<u8>>>> {
    static CACHE: OnceLock<Mutex<Memo<AdjustKey, Arc<Vec<u8>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(Memo::new(MAX_PAGE_RASTERS)))
}

/// One colour (0..=1 channels) with the underlay's contrast / monochrome /
/// background adjustments applied.
pub fn adjust_rgb(rgb: [f32; 3], adjust: &PageAdjust) -> [f32; 3] {
    let mut rgb = rgb;
    if adjust.monochrome {
        let l = 0.299 * rgb[0] + 0.587 * rgb[1] + 0.114 * rgb[2];
        rgb = [l; 3];
    }
    if adjust.adjust_for_background && adjust.dark_background {
        // On a dark background every colour's lightness is turned over
        // (plus 20/255, capped at full), hue and saturation kept: black
        // becomes white, dark red light pink. On a light background the
        // colours stay as drawn.
        let (h, s, l) = rgb_to_hsl(rgb);
        rgb = hsl_to_rgb(h, s, (1.0 - l + 20.0 / 255.0).min(1.0));
    }
    if let Some((bg, fade)) = adjust.fade_before_contrast {
        let f = fade.min(100) as f32 / 100.0;
        for (c, b) in rgb.iter_mut().zip(bg) {
            *c += (b as f32 / 255.0 - *c) * f;
        }
    }
    if adjust.contrast < 100 {
        // Lightness is pulled towards the pivot, hue and saturation kept:
        // contrast 0 leaves every colour at the pivot's lightness.
        let (h, s, l) = rgb_to_hsl(rgb);
        let k = adjust.contrast as f32 / 100.0;
        let pivot = adjust.contrast_pivot as f32 / 1000.0;
        rgb = hsl_to_rgb(h, s, pivot + (l - pivot) * k);
    }
    rgb
}

/// The display raster with the underlay's contrast / monochrome / background
/// adjustments applied, memoised per source, page and adjustment.
pub fn adjusted_pixels(path: &str, page: &str, raster: &PdfPage, adjust: PageAdjust) -> Arc<Vec<u8>> {
    let identity = adjust.contrast >= 100 && !adjust.monochrome && !adjust.adjust_for_background && adjust.fade_before_contrast.is_none();
    if identity {
        return raster.pixels.clone();
    }
    // One entry per raster size: a page is rasterised again for the zoom.
    let key = (path.to_string(), format!("{page}@{}x{}", raster.width, raster.height), adjust);
    if let Some(hit) = adjusted_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
    {
        return hit;
    }
    let mut pixels = raster.pixels.as_ref().clone();
    for px in pixels.chunks_exact_mut(4) {
        if px[3] == 0 {
            continue;
        }
        let rgb = adjust_rgb([px[0] as f32 / 255.0, px[1] as f32 / 255.0, px[2] as f32 / 255.0], &adjust);
        for (dst, c) in px[..3].iter_mut().zip(rgb) {
            *dst = (c.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    let pixels = Arc::new(pixels);
    adjusted_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, pixels.clone());
    pixels
}

/// Paths read from disk, in test builds only: the tests check whether a file
/// was read, not only what it reads as (PT1-005, PT1-007, PT1-039).
#[cfg(test)]
fn read_log() -> &'static Mutex<Vec<String>> {
    static LOG: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    LOG.get_or_init(|| Mutex::new(Vec::new()))
}

/// How many times `path` was read from disk, in test builds.
#[cfg(test)]
pub(crate) fn file_reads(path: &str) -> usize {
    read_log()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .iter()
        .filter(|read| read.as_str() == path)
        .count()
}

pub(crate) fn source_bytes(path: &str) -> Option<Arc<Vec<u8>>> {
    if let Some(bytes) = source_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(path)
        .cloned()
    {
        return Some(bytes);
    }

    #[cfg(not(target_arch = "wasm32"))]
    {
        // Only a resolved absolute path names one file. A relative name would
        // be read from the process folder, which belongs to no drawing.
        let file = std::path::Path::new(path);
        if !file.is_absolute() {
            return None;
        }
        #[cfg(test)]
        read_log().lock().unwrap_or_else(|error| error.into_inner()).push(path.to_string());
        std::fs::read(file).ok().map(Arc::new)
    }
    #[cfg(target_arch = "wasm32")]
    {
        None
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use printpdf::{Mm, PdfDocument, PdfPage as OutputPage, PdfSaveOptions};

    use super::*;

    #[test]
    fn registered_pdf_bytes_render_without_a_filesystem_path() {
        let mut document = PdfDocument::new("PDF underlay test");
        document
            .pages
            .push(OutputPage::new(Mm(25.4), Mm(25.4), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-test.pdf";

        register_source(path, Arc::new(bytes));
        let page = rasterize_page(path, "1").expect("registered PDF should render");

        assert_eq!((page.width, page.height), (150, 150));
        assert_eq!(page.pixels.len(), 150 * 150 * 4);
    }

    /// PT1-019: a page larger than the display cap says so; a page under it
    /// has no note.
    #[test]
    fn a_page_over_the_display_cap_says_so() {
        let mut document = PdfDocument::new("PDF underlay cap note test");
        document.pages.push(OutputPage::new(Mm(1_000.0), Mm(1_000.0), Vec::new()));
        document.pages.push(OutputPage::new(Mm(25.4), Mm(25.4), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-cap-note.pdf";
        register_source(path, Arc::new(bytes));
        let note = display_cap_note(path, "1").expect("a 39-inch page passes the cap at 150 dpi");
        assert!(note.contains("16777216 pixels"), "{note}");
        assert_eq!(display_cap_note(path, "2"), None, "a one-inch page is under the cap");
    }

    /// PT1-007: a page's size is read from disk once; later asks are answered
    /// from the memo.
    #[test]
    fn a_page_size_is_read_from_disk_once() {
        let dir = std::env::temp_dir().join(format!("tyrex-page-size-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("size.pdf");
        let mut document = PdfDocument::new("PDF underlay page size test");
        document.pages.push(OutputPage::new(Mm(25.4), Mm(50.8), Vec::new()));
        std::fs::write(&file, document.save(&PdfSaveOptions::default(), &mut Vec::new())).unwrap();
        let path = file.to_string_lossy().into_owned();

        assert_eq!(page_size_inches(&path, "1"), Some((1.0, 2.0)));
        let reads = file_reads(&path);
        for _ in 0..5 {
            assert_eq!(page_size_inches(&path, "1"), Some((1.0, 2.0)));
        }
        assert_eq!(file_reads(&path), reads, "later asks are answered from the memo");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-026: a PDF's page sheets come from one read and one parse, in page
    /// order, and a consumer that stops early stops the rendering.
    #[test]
    fn page_sheets_read_the_file_once_and_stop_when_asked() {
        let dir = std::env::temp_dir().join(format!("tyrex-page-sheets-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("sheets.pdf");
        let mut document = PdfDocument::new("PDF underlay page sheets test");
        for n in 1..=20 {
            document.pages.push(OutputPage::new(Mm(25.4 * n as f32), Mm(25.4), Vec::new()));
        }
        std::fs::write(&file, document.save(&PdfSaveOptions::default(), &mut Vec::new())).unwrap();
        let path = file.to_string_lossy().into_owned();

        let reads = file_reads(&path);
        let mut sheets = Vec::new();
        each_page_sheet(&path, 220.0, |index, sheet| {
            let thumb = sheet.thumb.as_ref().expect("every page renders");
            assert!(thumb.width.max(thumb.height) <= 221, "thumbnail side is about 220 px");
            sheets.push((index, sheet.size_inches));
            true
        });
        assert_eq!(sheets.len(), 20);
        assert!(sheets.iter().enumerate().all(|(k, (index, _))| k == *index), "pages come in order");
        let (w, h) = sheets[1].1;
        assert!((w - 2.0).abs() < 1e-3 && (h - 1.0).abs() < 1e-3, "page 2 is 2 by 1 inches: {w} {h}");
        assert_eq!(file_reads(&path) - reads, 1, "the file is read once for every page");

        let mut shown = 0;
        each_page_sheet(&path, 220.0, |_, _| {
            shown += 1;
            shown < 3
        });
        assert_eq!(shown, 3, "rendering stops when the consumer has gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-035: a memo never holds more than its cap, and keeps the most
    /// recently used entries. The DWF and DGN caches are memos of this kind.
    #[test]
    fn a_memo_keeps_only_its_most_recent_entries() {
        let mut memo: Memo<u32, u32> = Memo::new(3);
        for n in 0..10 {
            memo.insert(n, n * 10);
        }
        assert_eq!(memo.entries.len(), 3, "bounded by its cap");
        assert_eq!(memo.get(&9), Some(90), "the newest is kept");
        assert_eq!(memo.get(&0), None, "the oldest was dropped");
    }

    /// PT1-019: a screen raster within the pixel bound is made at the DPI asked for,
    /// and a zoomed-in request the bound cannot hold is lowered (the note names it).
    #[test]
    fn a_zoomed_in_screen_raster_is_sharper_until_the_pixel_bound() {
        let mut document = PdfDocument::new("PDF underlay zoom test");
        document.pages.push(OutputPage::new(Mm(1_000.0), Mm(1_000.0), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-bound-zoom.pdf";
        register_source(path, Arc::new(bytes));
        // A 1 m square at 96 DPI is 3 780 px a side, inside the bound.
        let within = rasterize_page_display_at(path, "1", 96.0).expect("renders");
        assert_eq!(within.dpi, 96.0, "the requested DPI is held");
        assert!((within.width as i64 - 3780).abs() <= 2, "{}", within.width);
        // At 600 DPI the same page is 23 622 px a side: the bound lowers it.
        let bounded = rasterize_page_display_at(path, "1", 600.0).expect("renders");
        assert!(bounded.dpi < 600.0, "the bound lowers the DPI: {}", bounded.dpi);
        assert!(
            f64::from(bounded.width) * f64::from(bounded.height) <= MAX_DISPLAY_RASTER_PIXELS * 1.001
        );
        assert!(display_cap_note(path, "1").is_some(), "the bound limits this page");
    }

    /// A 15 m square MediaBox at 150 DPI would be 88 583 px a side: hayro
    /// saturates its `u16` dimensions to 65 535 and `Pixmap::new` asks for
    /// 65 535² × 4 = **17 GB** — the report's allocation-failure abort.
    /// The display raster must clamp to the pixel bound instead, and the
    /// print raster (exact DPI, physical size derived from it) must be
    /// refused rather than rescaled.
    #[test]
    fn an_enormous_page_is_clamped_or_refused_never_a_17gb_pixmap() {
        let mut document = PdfDocument::new("PDF underlay huge-page test");
        document
            .pages
            .push(OutputPage::new(Mm(15_000.0), Mm(15_000.0), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-huge-page.pdf";

        register_source(path, Arc::new(bytes));
        let page = rasterize_page_display(path, "1").expect("display raster is clamped");
        // PT1-019: the raster holds at most the pixel bound, and its side at most MAX_DISPLAY_SIDE.
        let pixels = f64::from(page.width) * f64::from(page.height);
        assert!(pixels <= MAX_DISPLAY_RASTER_PIXELS * 1.001, "{pixels} pixels");
        assert!(f64::from(page.width.max(page.height)) <= MAX_DISPLAY_SIDE * 1.001);
        assert!(page.dpi < DISPLAY_DPI, "clamped raster reports its effective DPI");

        assert!(
            rasterize_page_at_dpi(path, "1", 300.0).is_none(),
            "a print raster over the pixel budget is refused, not rescaled"
        );
    }

    /// PT1-004: zooming one page through many sizes keeps a bounded set of
    /// rasters, and the display DPI is one of the ladder steps.
    #[test]
    fn zooming_keeps_a_bounded_number_of_display_rasters() {
        let mut document = PdfDocument::new("PDF underlay zoom test");
        document
            .pages
            .push(OutputPage::new(Mm(25.4), Mm(25.4), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-zoom.pdf";
        register_source(path, Arc::new(bytes));

        for step in 0..40 {
            let dpi = 8.0 + step as f32 * 3.5;
            let page = rasterize_page_display_at(path, "1", dpi).expect("renders");
            assert!(DISPLAY_DPI_STEPS.contains(&page.dpi), "dpi {} is a ladder step", page.dpi);
        }
        let kept = page_cache().lock().unwrap_or_else(|e| e.into_inner()).entries.len();
        assert!(kept <= MAX_PAGE_RASTERS, "{kept} rasters held, cap {MAX_PAGE_RASTERS}");
    }

    /// PT1-003: layer overrides of one file keep only the newest few copies.
    #[test]
    fn derived_layer_sources_of_one_file_are_bounded() {
        let base = "memory://pdf-derived-bound.pdf";
        let key = |n: usize| format!("{base}#layers-off=L{n}");
        for n in 0..10 {
            register_derived_source(&key(n), Arc::new(vec![0u8; 1024]));
        }
        let kept = (0..10).filter(|n| source_bytes(&key(*n)).is_some()).count();
        assert_eq!(kept, MAX_DERIVED_PER_SOURCE);
        assert!(source_bytes(&key(9)).is_some(), "the newest derived source is kept");
    }

    /// PT1-022: a page reference that is not a page number shows no raster,
    /// rather than the first page.
    #[test]
    fn a_page_reference_that_is_not_a_number_shows_no_raster() {
        let mut document = PdfDocument::new("PDF underlay page-reference test");
        document
            .pages
            .push(OutputPage::new(Mm(25.4), Mm(25.4), Vec::new()));
        let bytes = document.save(&PdfSaveOptions::default(), &mut Vec::new());
        let path = "memory://pdf-underlay-page-reference.pdf";
        register_source(path, Arc::new(bytes));
        assert!(rasterize_page_display(path, "x").is_none());
        assert!(rasterize_page_display(path, "0").is_none());
        assert!(rasterize_page_display(path, "1").is_some());
    }
}
