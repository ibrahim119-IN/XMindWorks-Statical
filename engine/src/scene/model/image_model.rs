// ImageModel — CPU-side data for a raster image quad.
//
// Holds decoded RGBA pixel data and the world-space quad geometry derived
// from the RasterImage entity's insertion point, u/v vectors, and pixel size.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};

/// One textured triangle vertex of an image's visible region: an RTE-split
/// world position (`pos` high half / `pos_low` low half) plus its texture UV.
#[derive(Clone, Copy, Debug)]
pub struct ImageQuadVertex {
    pub pos: [f32; 3],
    pub uv: [f32; 2],
    pub pos_low: [f32; 3],
}

/// Build the two-triangle quad (6 verts) for an unclipped image from its
/// corners. Texel (0,0) maps to the top-left corner.
fn quad_verts(corners: &[[f32; 3]; 4], corners_low: &[[f32; 3]; 4]) -> Vec<ImageQuadVertex> {
    let [p0, p1, p2, p3] = *corners;
    let [l0, l1, l2, l3] = *corners_low;
    vec![
        ImageQuadVertex { pos: p0, uv: [0.0, 1.0], pos_low: l0 },
        ImageQuadVertex { pos: p1, uv: [1.0, 1.0], pos_low: l1 },
        ImageQuadVertex { pos: p2, uv: [1.0, 0.0], pos_low: l2 },
        ImageQuadVertex { pos: p0, uv: [0.0, 1.0], pos_low: l0 },
        ImageQuadVertex { pos: p2, uv: [1.0, 0.0], pos_low: l2 },
        ImageQuadVertex { pos: p3, uv: [0.0, 0.0], pos_low: l3 },
    ]
}

/// Splits a world point into its double-single pair: the f32 high part and the
/// f32 residual that brings it back to the f64 value.
fn split_point(point: [f64; 3]) -> ([f32; 3], [f32; 3]) {
    let high = point.map(|value| value as f32);
    let low = std::array::from_fn(|axis| (point[axis] - high[axis] as f64) as f32);
    (high, low)
}

/// Visible-region triangles in image PIXEL space (flat, groups of 3): the whole
/// image rectangle when unclipped, else the clip rectangle or the triangulated
/// clip polygon, or the image with the polygon cut out when the boundary
/// hides its inside.
fn clip_triangles_px(img: &codec::entities::RasterImage) -> Vec<[f64; 2]> {
    use codec::entities::ClipMode;
    let w = img.size.x;
    let h = img.size.y;
    let quad = || {
        vec![
            [0.0, 0.0], [w, 0.0], [w, h],
            [0.0, 0.0], [w, h], [0.0, h],
        ]
    };
    let Some(poly) = crate::entities::raster_image::image_clip_polygon(img) else {
        return quad();
    };
    // Inside mode shows the image with the boundary cut out.
    let (points, triangles) = if img.clip_boundary.clip_mode == ClipMode::Inside {
        kernel::geom2d::triangulate(&[[0.0, 0.0], [w, 0.0], [w, h], [0.0, h]], &[poly])
    } else {
        kernel::geom2d::triangulate(&poly, &[])
    };
    let tris: Vec<[f64; 2]> = triangles.into_iter().flat_map(|t| t.map(|i| points[i])).collect();
    if tris.is_empty() {
        quad()
    } else {
        tris
    }
}

#[derive(Clone, Debug)]
pub struct ImageModel {
    pub render_instance: Option<super::instance_model::RenderInstance>,
    /// Original file path (used for reload / display in properties).
    pub file_path: String,
    /// RGBA8 pixel data in row-major order. Arc-wrapped so cloning ImageModel
    /// is O(1) — the pixel bytes are shared, not copied.
    pub pixels: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
    /// Opacity: 1.0 = opaque, 0.0 = transparent.
    pub opacity: f32,
    /// World-space quad corners (CCW), same order as image_corners() helper:
    ///   [0] origin (bottom-left)
    ///   [1] origin + U*W (bottom-right)
    ///   [2] origin + U*W + V*H (top-right)
    ///   [3] origin + V*H (top-left)
    pub corners: [[f32; 3]; 4],
    /// Low residual paired with `corners` (double-single) so the GPU keeps
    /// sub-unit precision at UTM-scale insertion points.
    pub corners_low: [[f32; 3]; 4],
    /// Normalized draw-order depth in (0,1); higher draws on top. Fed to the
    /// image pipeline as a small clip-z bias so the raster orders correctly
    /// against other entity types.
    pub draw_depth: f32,
    /// Textured triangles of the image's VISIBLE region — the full quad, or
    /// (when the entity carries a clip boundary) the triangulated clip polygon
    /// — so the raster is drawn only inside its clip boundary.
    pub verts: Vec<ImageQuadVertex>,
    /// Magnified pixels stay square (raster images); otherwise they blend
    /// (PDF pages, OLE pictures).
    pub pixelated: bool,
    /// Pixel alpha applies. A raster image whose transparency is off draws
    /// every pixel opaque in its stored colour.
    pub use_alpha: bool,
}

/// The colour adjustments an underlay's content is drawn with over
/// the background: contrast, monochrome, the background adjustment and (DGN)
/// the fade.
pub(crate) fn underlay_adjust(
    u: &codec::entities::Underlay,
    def: &codec::entities::UnderlayDefinition,
    background: [f32; 4],
) -> super::pdf_raster::PageAdjust {
    use codec::entities::{UnderlayDisplayFlags, UnderlayType};
    use super::pdf_raster::PageAdjust;
    let page = crate::entities::underlay::page_of(def);
    // Dark means an HSL lightness under one half: pure blue counts as
    // light, (0, 128, 0) as dark.
    let bg_max = background[0].max(background[1]).max(background[2]);
    let bg_min = background[0].min(background[1]).min(background[2]);
    let bg_lum = (bg_max + bg_min) / 2.0;
    let dgn = def.underlay_type == UnderlayType::Dgn;
    // A DGN model is faded into the background before its contrast is
    // applied (the reference's order), so it is drawn opaque.
    let bg_rgb = [0, 1, 2].map(|i| (background[i].clamp(0.0, 1.0) * 255.0).round() as u8);
    let fade_before_contrast = (dgn && u.fade > 0).then_some((bg_rgb, u.fade.min(100)));
    PageAdjust {
        contrast: u.contrast.min(100),
        // Measured: PDF 0.5; DWF 0.243, or 0.73 once its colours are
        // turned over for a dark background; a DGN model's from its
        // own colours, over any background.
        contrast_pivot: match def.underlay_type {
            UnderlayType::Pdf => 500,
            UnderlayType::Dwf
                if u.flags.contains(UnderlayDisplayFlags::ADJUST_FOR_BACKGROUND) && bg_lum < 0.5 =>
            {
                730
            }
            UnderlayType::Dwf => 243,
            UnderlayType::Dgn => super::underlay_vector::dgn_contrast_pivot(
                &def.file_path,
                page,
                &super::pdf_layers::hidden_layers(u),
                super::underlay_vector::Backdrop::of([background[0], background[1], background[2]]),
                fade_before_contrast,
            )
            .unwrap_or(404),
        },
        monochrome: u.flags.contains(UnderlayDisplayFlags::MONOCHROME),
        // A DGN model's colours follow the background through its
        // colour table, whatever this setting.
        adjust_for_background: u.flags.contains(UnderlayDisplayFlags::ADJUST_FOR_BACKGROUND)
            && !dgn,
        dark_background: bg_lum < 0.5,
        fade_before_contrast,
    }
}

impl ImageModel {
    /// Build an ImageModel from a DXF RasterImage entity.
    /// Returns `None` if the image file cannot be opened or decoded.
    pub fn from_raster_image(
        img: &codec::entities::RasterImage,
    ) -> Option<Self> {
        let w = img.size.x;
        let h = img.size.y;
        // Model-space geometry is drawn in (WCS - world_offset) so large UTM-
        // scale coordinates stay within f32 precision; offset the image too.
        // Corners come from a large insertion point plus small u/v spans.
        // Split each into double-single (high, low) f32 so the GPU keeps
        // sub-unit precision at UTM scale and after a cross-drawing paste.
        // Each corner and each visible vertex is computed in f64 (insertion point
        // plus its u/v spans) and split on its own, so the f32 high part is rounded
        // at the point's own magnitude, not at the insertion point's (R1-007).
        let origin = [img.insertion_point.x, img.insertion_point.y, img.insertion_point.z];
        let u_span = [img.u_vector.x * w, img.u_vector.y * w, img.u_vector.z * w];
        let v_span = [img.v_vector.x * h, img.v_vector.y * h, img.v_vector.z * h];
        let at = |fu: f64, fv: f64| {
            split_point(std::array::from_fn(|axis| {
                origin[axis] + u_span[axis] * fu + v_span[axis] * fv
            }))
        };
        let (c0, l0) = at(0.0, 0.0);
        let (c1, l1) = at(1.0, 0.0);
        let (c2, l2) = at(1.0, 1.0);
        let (c3, l3) = at(0.0, 1.0);
        let corners = [c0, c1, c2, c3];
        let corners_low = [l0, l1, l2, l3];
        // The fade is blended into the pixels below, so the raster itself is opaque.
        let opacity = 1.0;

        // Visible region as textured triangles. When the entity carries a clip
        // boundary this is the triangulated clip polygon (each pixel-space
        // vertex mapped to world via u/v and to a texel UV), so the raster is
        // painted only inside its boundary; otherwise it's the full quad.
        let verts: Vec<ImageQuadVertex> = clip_triangles_px(img)
            .iter()
            .map(|&[px, py]| {
                let (fu, fv) = (px / w, py / h);
                let (pos, pos_low) = at(fu, fv);
                ImageQuadVertex {
                    pos,
                    uv: [fu as f32, (1.0 - fv) as f32],
                    pos_low,
                }
            })
            .collect();

        let decoded = resolve_image(&img.file_path)?;
        // Brightness, contrast and fade are applied to the pixels themselves, so the
        // display and the plot both draw the adjusted image.
        let pixels = super::image_adjust::adjusted_rgba(
            &decoded.pixels,
            img.brightness,
            img.contrast,
            img.fade,
        );
        Some(Self {
            render_instance: None,
            file_path: img.file_path.clone(),
            pixels,
            width: decoded.width,
            height: decoded.height,
            opacity,
            corners,
            corners_low,
            draw_depth: 0.0,
            verts,
            pixelated: true,
            use_alpha: img
                .flags
                .contains(codec::entities::ImageDisplayFlags::TRANSPARENCY_ON),
        })
    }
}

impl ImageModel {
    /// Build an ImageModel from a PDF UNDERLAY + its definition object.
    ///
    /// The page rasterises through `pdf_raster` with no page background, so
    /// only the drawn content covers the drawing; contrast, monochrome and
    /// the background adjustment recolour that raster and fade lowers its
    /// opacity. The world quad is the page size in inches (1 drawing unit per
    /// page inch) times the entity scale, placed at the insertion with the
    /// entity rotation. A clip boundary (on, 2+ vertices, in underlay units)
    /// limits the drawn area to its inside, or to the page outside it when
    /// inverted. `None` when the underlay is off, non-PDF, or the page can't
    /// be rendered (caller keeps the outline placeholder).
    /// `world_per_pixel` is the view's scale: the page is rasterised near
    /// the size it shows on screen (full size when `None` or when larger),
    /// so thin lines stay one crisp pixel wide when zoomed out.
    pub fn from_underlay(
        u: &codec::entities::Underlay,
        def: &codec::entities::UnderlayDefinition,
        background: [f32; 4],
        world_per_pixel: Option<f64>,
    ) -> Option<Self> {
        use codec::entities::{UnderlayDisplayFlags, UnderlayType};
        use super::pdf_raster;
        if !u.flags.contains(UnderlayDisplayFlags::ON) {
            return None;
        }
        if def.unloaded {
            return None;
        }
        let page = crate::entities::underlay::page_of(def);
        let rect = crate::entities::underlay::definition_rect(def)?;
        // The page's longest side on screen, pixels (the view scale is taken
        // a step coarser, so the raster is never reduced on screen and its
        // one-pixel lines stay unbroken).
        let screen_side = world_per_pixel
            .filter(|wpp| *wpp > 0.0)
            .map(|wpp| {
                let w = (rect[2] - rect[0]) * u.x_scale.abs();
                let h = (rect[3] - rect[1]) * u.y_scale.abs();
                w.max(h) / wpp
            });
        let (source, raster) = match def.underlay_type {
            UnderlayType::Pdf => {
                // Hidden PDF layers come from the underlay's layer overrides.
                let source = super::pdf_layers::underlay_source(u, &def.file_path);
                let inches = (rect[2] - rect[0]).max(rect[3] - rect[1]);
                let raster = match screen_side {
                    Some(side) if inches > 0.0 && side / inches < pdf_raster::MAX_DISPLAY_DPI as f64 => {
                        pdf_raster::rasterize_page_display_at(&source, page, (side / inches).max(8.0) as f32)?
                    }
                    _ => pdf_raster::rasterize_page_display(&source, page)?,
                };
                (source, raster)
            }
            // DWF sheets and DGN models are drawn as vector wires
            // (`underlay_vector::display_wires`).
            _ => return None,
        };
        let pixels = pdf_raster::adjusted_pixels(&source, page, &raster, underlay_adjust(u, def, background));

        // The page rectangle in drawing units (1 unit per PDF inch, or per
        // DWF/DGN sheet unit), entity scale applied, from its lower-left
        // corner.
        let (page_w, page_h) = (rect[2] - rect[0], rect[3] - rect[1]);
        let w_du = page_w * u.x_scale;
        let h_du = page_h * u.y_scale;
        if w_du.abs() <= 0.0 || h_du.abs() <= 0.0 {
            return None;
        }
        let (c, s) = (u.rotation.cos(), u.rotation.sin());
        let (uxv, uyv) = (c * w_du, s * w_du);
        let (vxv, vyv) = (-s * h_du, c * h_du);

        // Corners and visible vertices are computed in f64 and split per point,
        // as in `from_raster_image` (R1-007).
        let origin = crate::entities::underlay::local_to_world(u, [rect[0], rect[1]]);
        let u_span = [uxv, uyv, 0.0];
        let v_span = [vxv, vyv, 0.0];
        let at = |fu: f64, fv: f64| {
            split_point(std::array::from_fn(|axis| {
                origin[axis] + u_span[axis] * fu + v_span[axis] * fv
            }))
        };
        let (c0, l0) = at(0.0, 0.0);
        let (c1, l1) = at(1.0, 0.0);
        let (c2, l2) = at(1.0, 1.0);
        let (c3, l3) = at(0.0, 1.0);
        let corners = [c0, c1, c2, c3];
        let corners_low = [l0, l1, l2, l3];

        let tris_uv = underlay_visible_uv(u, rect);
        let verts: Vec<ImageQuadVertex> = tris_uv
            .iter()
            .map(|&[fu, fv]| {
                let (pos, pos_low) = at(fu, fv);
                ImageQuadVertex {
                    pos,
                    uv: [fu as f32, (1.0 - fv) as f32],
                    pos_low,
                }
            })
            .collect();

        Some(Self {
            render_instance: None,
            file_path: def.file_path.clone(),
            pixels,
            width: raster.width,
            height: raster.height,
            opacity: 1.0 - u.fade.min(100) as f32 / 100.0,
            corners,
            corners_low,
            draw_depth: 0.0,
            verts,
            pixelated: false,
            use_alpha: true,
        })
    }
}

/// Visible region of an underlay page as triangles in page UV (0..1, y up):
/// the whole page, the clip polygon, or — for an inverted clip — the page
/// with the polygon cut out.
fn underlay_visible_uv(u: &codec::entities::Underlay, rect: [f64; 4]) -> Vec<[f64; 2]> {
    let (page_w, page_h) = (rect[2] - rect[0], rect[3] - rect[1]);
    use codec::entities::UnderlayDisplayFlags;
    let page = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let whole = || vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
    let clip = crate::entities::underlay::clip_polygon_local(u);
    if !u.flags.contains(UnderlayDisplayFlags::CLIPPING) || clip.len() < 3 {
        return whole();
    }
    let ring: Vec<[f64; 2]> = clip
        .iter()
        .map(|p| [(p[0] - rect[0]) / page_w, (p[1] - rect[1]) / page_h])
        .collect();
    let (points, triangles) = if u.clip_inverted {
        kernel::geom2d::triangulate(&page, &[ring])
    } else {
        kernel::geom2d::triangulate(&ring, &[])
    };
    triangles
        .into_iter()
        .flat_map(|t| t.map(|i| points[i]))
        .collect()
}

impl ImageModel {
    /// Build an ImageModel from an OLE2FRAME's embedded presentation.
    /// The blob's compound file is parsed for the native raster or the cached
    /// metafile picture (rasterized by the `gdi` player); returns `None` when
    /// the frame is degenerate or nothing in the blob decodes, so the caller
    /// falls back to the frame placeholder.
    pub fn from_ole2frame(ole: &codec::entities::Ole2Frame) -> Option<Self> {
        let payload = ole.encoded_payload();
        let (pixels, width, height) = super::ole_pres::decode(&payload)?;

        // Frame rectangle in WCS. `upper_left`/`lower_right` name the diagonal;
        // normalise to left/right/top/bottom so the bitmap sits upright.
        let left = ole.upper_left_corner.x.min(ole.lower_right_corner.x);
        let right = ole.upper_left_corner.x.max(ole.lower_right_corner.x);
        let bottom = ole.upper_left_corner.y.min(ole.lower_right_corner.y);
        let top = ole.upper_left_corner.y.max(ole.lower_right_corner.y);
        let z = ole.upper_left_corner.z;
        if (right - left).abs() < 1e-9 || (top - bottom).abs() < 1e-9 {
            return None;
        }

        // Double-single split per corner so the quad stays precise at UTM scale.
        let split = |x: f64, y: f64| -> ([f32; 3], [f32; 3]) {
            let (hx, hy, hz) = (x as f32, y as f32, z as f32);
            (
                [hx, hy, hz],
                [
                    (x - hx as f64) as f32,
                    (y - hy as f64) as f32,
                    (z - hz as f64) as f32,
                ],
            )
        };
        // corners: [BL, BR, TR, TL] — the image pipeline maps texel (0,0) to TL.
        let (c0, l0) = split(left, bottom);
        let (c1, l1) = split(right, bottom);
        let (c2, l2) = split(right, top);
        let (c3, l3) = split(left, top);

        let corners = [c0, c1, c2, c3];
        let corners_low = [l0, l1, l2, l3];
        let verts = quad_verts(&corners, &corners_low);
        Some(Self {
            render_instance: None,
            file_path: "OLE2FRAME".to_string(),
            pixels: Arc::new(pixels),
            width,
            height,
            opacity: 1.0,
            corners,
            corners_low,
            draw_depth: 0.0,
            verts,
            pixelated: false,
            use_alpha: true,
        })
    }
}

/// Decoded RGBA image shared between the raster pipeline and the
/// unresolved-reference probe. Cheap to clone — the pixels are `Arc`-shared.
#[derive(Clone, Debug)]
pub struct DecodedImage {
    pub pixels: Arc<Vec<u8>>,
    pub width: u32,
    pub height: u32,
}

type ImageCacheEntry = Arc<OnceLock<Option<DecodedImage>>>;

fn image_cache() -> &'static Mutex<HashMap<String, ImageCacheEntry>> {
    static CACHE: OnceLock<Mutex<HashMap<String, ImageCacheEntry>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Drop every memoised image so the next resolve re-reads / re-fetches. Called
/// when a new document is opened — a fresh drawing shouldn't inherit a prior
/// one's stale successes or offline failures.
pub fn clear_image_cache() {
    if let Ok(mut cache) = image_cache().lock() {
        cache.clear();
    }
}

/// Resolve an image reference to decoded pixels, memoised per path. Handles a
/// local file and — on native builds — an `http`/`https` URL. Returns `None`
/// for anything that can't be shown (missing file, offline, decode error, or a
/// URL on the web build). The result — including a `None` — is cached so the
/// raster loader and the unresolved-reference placeholder agree on one answer
/// without fetching twice.
pub fn resolve_image(path: &str) -> Option<DecodedImage> {
    let path = path.trim();
    if path.is_empty() {
        return None;
    }
    let entry = {
        let mut cache = image_cache()
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        Arc::clone(
            cache
                .entry(path.to_string())
                .or_insert_with(|| Arc::new(OnceLock::new())),
        )
    };
    let decoded = entry.get_or_init(|| decode_reference(path)).clone();
    if decoded.is_none() {
        // A reference that did not resolve is tried again the next time it is
        // asked for, so a file copied into place meanwhile shows (PT1-018).
        if let Ok(mut cache) = image_cache().lock() {
            if cache.get(path).is_some_and(|known| Arc::ptr_eq(known, &entry)) {
                cache.remove(path);
            }
        }
    }
    decoded
}

/// Whether a reference names a web address (`http` or `https`).
pub fn is_web_reference(path: &str) -> bool {
    let lower = path.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

/// Decode a local reference to RGBA pixels. A web reference is not fetched
/// here: the scene never makes a request on its own (PT1-017), so it shows its
/// placeholder until an explicit reload fetches it.
fn decode_reference(path: &str) -> Option<DecodedImage> {
    if is_web_reference(path) {
        return None;
    }
    to_decoded(image::open(Path::new(path)).ok()?)
}

fn to_decoded(img: image::DynamicImage) -> Option<DecodedImage> {
    let rgba = img.into_rgba8();
    let (width, height) = rgba.dimensions();
    Some(DecodedImage {
        pixels: Arc::new(rgba.into_raw()),
        width,
        height,
    })
}

/// Fetch a web reference now and keep it for the scene to show (PT1-017). Only
/// an explicit user action calls this; `resolve_image` never fetches. A local
/// reference resolves as it does on the scene path.
pub fn fetch_web_image(path: &str) -> Option<DecodedImage> {
    let path = path.trim();
    if !is_web_reference(path) {
        return resolve_image(path);
    }
    let bytes = fetch_remote(path)?;
    let decoded = to_decoded(image::load_from_memory(&bytes).ok()?)?;
    let entry: ImageCacheEntry = Arc::new(OnceLock::new());
    let _ = entry.set(Some(decoded.clone()));
    if let Ok(mut cache) = image_cache().lock() {
        cache.insert(path.to_string(), entry);
    }
    Some(decoded)
}

/// The notice a drawing gives when it opens with a web image reference that it did not
/// fetch (PT1-017): the image's name, its address, and how to fetch it.
pub fn web_reference_notice(path: &str) -> String {
    let path = path.trim();
    let name = path
        .rsplit(['/', '\\'])
        .find(|part| !part.is_empty())
        .unwrap_or(path);
    format!("IMAGE \"{name}\" links to {path}, which was not fetched. XRELOAD fetches it.")
}

/// Fetch a remote image reference. `http`/`https` only (the caller checks the
/// scheme, so `file://` and other schemes are never followed); bounded by a
/// request timeout and a response-size cap so a slow or hostile URL can't hang
/// the load or exhaust memory. Never runs on the web build — a browser has no
/// synchronous fetch and would hit CORS on a cross-origin image anyway.
#[cfg(not(target_arch = "wasm32"))]
fn fetch_remote(url: &str) -> Option<Vec<u8>> {
    let agent = crate::network::agent(std::time::Duration::from_secs(8));
    let mut resp = agent
        .get(url)
        .header(
            "User-Agent",
            concat!("OpenCADStudio/", env!("OCS_APP_VERSION")),
        )
        .call()
        .ok()?;
    const MAX_BYTES: u64 = 32 * 1024 * 1024;
    resp.body_mut()
        .with_config()
        .limit(MAX_BYTES)
        .read_to_vec()
        .ok()
}

#[cfg(target_arch = "wasm32")]
fn fetch_remote(_url: &str) -> Option<Vec<u8>> {
    None
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;

    /// PT1-018: a reference that does not resolve is asked again, so a file
    /// placed at that path afterwards shows without reopening the drawing.
    #[test]
    fn a_missing_image_reference_resolves_once_the_file_appears() {
        let dir = std::env::temp_dir().join(format!("tyrex-image-retry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("retry.png");
        let _ = std::fs::remove_file(&file);
        let path = file.to_string_lossy().into_owned();
        assert!(resolve_image(&path).is_none());
        image::RgbaImage::from_pixel(2, 2, image::Rgba([255, 0, 0, 255]))
            .save(&file)
            .unwrap();
        assert!(resolve_image(&path).is_some(), "the file that appeared is decoded");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-017: the notice names the image and its address, and says how to fetch it.
    #[test]
    fn the_web_reference_notice_names_the_image() {
        let notice = web_reference_notice("https://example.org/plans/site-plan.png");
        assert!(notice.contains("\"site-plan.png\""), "the image name: {notice}");
        assert!(notice.contains("https://example.org/plans/site-plan.png"), "the address: {notice}");
        assert!(notice.contains("XRELOAD"), "the way to fetch it: {notice}");
    }

    /// PT1-017: the scene path never fetches a web reference, so it shows the
    /// placeholder and makes no request; only an explicit fetch gets the picture.
    #[test]
    fn a_web_reference_is_fetched_only_on_an_explicit_request() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/web-pixel.png", listener.local_addr().unwrap());
        let mut png = Vec::new();
        image::RgbaImage::from_pixel(2, 2, image::Rgba([0, 0, 255, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();

        listener.set_nonblocking(true).unwrap();
        assert!(resolve_image(&url).is_none(), "the placeholder is shown");
        assert!(listener.accept().is_err(), "the scene path made no request");

        let body = png;
        let server = std::thread::spawn(move || {
            listener.set_nonblocking(false).unwrap();
            let (mut conn, _) = listener.accept().unwrap();
            let mut request = [0u8; 4096];
            let _ = conn.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            conn.write_all(head.as_bytes()).unwrap();
            conn.write_all(&body).unwrap();
        });
        let fetched = fetch_web_image(&url).expect("the explicit fetch gets the picture");
        server.join().unwrap();
        assert_eq!((fetched.width, fetched.height), (2, 2));
        assert!(resolve_image(&url).is_some(), "the fetched picture is shown from then on");
    }

    /// R1-007: at UTM magnitude (f32 spacing 0.25 here) the corners and the
    /// visible vertices of a raster keep the f64 position to far better than
    /// the spacing. Before the fix the corners were summed in f32 and were off
    /// by up to 0.125.
    #[test]
    fn raster_corners_keep_their_precision_at_utm_magnitude() {
        let dir = std::env::temp_dir().join(format!("tyrex-image-utm-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("utm.png");
        image::RgbaImage::from_pixel(4, 4, image::Rgba([10, 20, 30, 255]))
            .save(&file)
            .unwrap();
        let path = file.to_string_lossy().into_owned();
        let mut raster = codec::entities::RasterImageBuilder::new(&path, 4.0, 4.0)
            .at(codec::types::Vector3::new(3_500_000.1, 1_200_000.3, 0.0))
            .build();
        raster.u_vector = codec::types::Vector3::new(1.0, 0.0, 0.0);
        raster.v_vector = codec::types::Vector3::new(0.0, 1.0, 0.0);
        raster.size = codec::types::Vector2::new(300.0, 200.0);
        let model = ImageModel::from_raster_image(&raster).expect("the test image decodes");
        let (ox, oy) = (3_500_000.1_f64, 1_200_000.3_f64);
        let expected_corners = [
            [ox, oy],
            [ox + 300.0, oy],
            [ox + 300.0, oy + 200.0],
            [ox, oy + 200.0],
        ];
        for (index, expected) in expected_corners.iter().enumerate() {
            let x = model.corners[index][0] as f64 + model.corners_low[index][0] as f64;
            let y = model.corners[index][1] as f64 + model.corners_low[index][1] as f64;
            assert!(
                (x - expected[0]).abs() < 1e-6 && (y - expected[1]).abs() < 1e-6,
                "corner {index} reads back as ({x}, {y}), expected {expected:?}"
            );
        }
        assert!(!model.verts.is_empty());
        for vertex in &model.verts {
            let fu = vertex.uv[0] as f64;
            let fv = 1.0 - vertex.uv[1] as f64;
            let x = vertex.pos[0] as f64 + vertex.pos_low[0] as f64;
            let y = vertex.pos[1] as f64 + vertex.pos_low[1] as f64;
            assert!(
                (x - (ox + 300.0 * fu)).abs() < 1e-4 && (y - (oy + 200.0 * fv)).abs() < 1e-4,
                "vertex reads back as ({x}, {y}) for uv {:?}",
                vertex.uv
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
