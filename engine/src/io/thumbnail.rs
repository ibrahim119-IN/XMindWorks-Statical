//! DWG preview thumbnails.
//!
//! - [`from_screenshot`] fits the visible drawing area of a save from the
//!   drawing window into a small [`codec::Preview`] embedded on save.
//! - [`from_raster`] fits a rendered model view (a save that renders the view
//!   without a window, C4-013) the same way.
//! - [`box_for`] is the box each DWG version's preview fills.
//! - [`read_handle`] / [`extract_to_png`] read a DWG's *embedded* preview back
//!   for the Start page and the OS file-manager thumbnailer. Extraction lives in
//!   the shared [`dwg_thumbnailer`] core crate (also used by the Windows/macOS
//!   thumbnail handlers).

use codec::{DxfVersion, Preview, PreviewFormat};
use iced::Rectangle;
use image::{ImageFormat, RgbImage, RgbaImage};
use std::collections::HashMap;
use std::io::Cursor;

/// The box a DWG version's preview fills, in pixels: the AutoCAD samples use
/// 184 x 102 up to AC1018 and 256 x 145 from AC1021 on.
pub fn box_for(version: DxfVersion) -> (u32, u32) {
    if version < DxfVersion::AC1021 {
        (184, 102)
    } else {
        (256, 145)
    }
}

/// Build a preview from the visible drawing area of an Iced window screenshot.
pub fn from_screenshot(
    screenshot: &iced::window::Screenshot,
    bounds: Rectangle,
    version: DxfVersion,
) -> Option<Preview> {
    let scale = screenshot.scale_factor;
    if !scale.is_finite() || scale <= 0.0 || bounds.width <= 0.0 || bounds.height <= 0.0 {
        return None;
    }

    let width = screenshot.size.width as f32;
    let height = screenshot.size.height as f32;
    let left = (bounds.x * scale).floor().clamp(0.0, width) as u32;
    let top = (bounds.y * scale).floor().clamp(0.0, height) as u32;
    let right = ((bounds.x + bounds.width) * scale).ceil().clamp(0.0, width) as u32;
    let bottom = ((bounds.y + bounds.height) * scale)
        .ceil()
        .clamp(0.0, height) as u32;
    if right <= left || bottom <= top {
        return None;
    }

    let cropped = screenshot
        .crop(Rectangle {
            x: left,
            y: top,
            width: right - left,
            height: bottom - top,
        })
        .ok()?;
    let rgba = RgbaImage::from_raw(
        cropped.size.width,
        cropped.size.height,
        cropped.rgba.to_vec(),
    )?;
    from_raster(&rgba, version)
}

/// Build a preview from a rendered view: it is fitted to the version's box and
/// encoded (PNG from AC1027, 8-bit DIB before).
pub fn from_raster(view: &RgbaImage, version: DxfVersion) -> Option<Preview> {
    let fitted = fit_to_box(view, box_for(version))?;
    encode(fitted, version >= DxfVersion::AC1027)
}

/// The view centred to the box's aspect and resized to the box exactly. A view
/// wider or taller than the box loses its outer parts; nothing is letterboxed.
fn fit_to_box(view: &RgbaImage, (bw, bh): (u32, u32)) -> Option<RgbImage> {
    let (w, h) = view.dimensions();
    if w == 0 || h == 0 || bw == 0 || bh == 0 {
        return None;
    }
    let (w64, h64, bw64, bh64) = (u64::from(w), u64::from(h), u64::from(bw), u64::from(bh));
    let (cw, ch) = if w64 * bh64 > h64 * bw64 {
        // Wider than the box: keep the centre columns.
        (((h64 * bw64) / bh64) as u32, h)
    } else {
        // Taller than the box: keep the centre rows.
        (w, ((w64 * bh64) / bw64) as u32)
    };
    let (cw, ch) = (cw.max(1), ch.max(1));
    let cropped = image::imageops::crop_imm(view, (w - cw) / 2, (h - ch) / 2, cw, ch).to_image();
    let resized = image::imageops::resize(&cropped, bw, bh, image::imageops::FilterType::Triangle);
    Some(image::DynamicImage::ImageRgba8(resized).into_rgb8())
}

/// Encode PNG for AC1027+; older DWG versions receive an 8-bit DIB.
fn encode(img: RgbImage, png: bool) -> Option<Preview> {
    if png {
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).ok()?;
        let data = buf.into_inner();
        return (!data.is_empty()).then_some(Preview {
            format: PreviewFormat::Png,
            data,
        });
    }
    let data = rle8_dib(&reduce_palette(img))?;
    Some(Preview {
        format: PreviewFormat::Bmp,
        data,
    })
}

/// Reduce an image to at most 256 colours for an 8-bit DIB. The 256 colours it
/// uses most keep their exact values, so the canvas stays exact, and every
/// other colour takes the nearest of them. An image already within 256 colours
/// is returned unchanged.
fn reduce_palette(img: RgbImage) -> RgbImage {
    let mut counts: HashMap<[u8; 3], u32> = HashMap::new();
    for px in img.pixels() {
        *counts.entry(px.0).or_insert(0) += 1;
    }
    if counts.len() <= 256 {
        return img;
    }
    let mut ranked: Vec<([u8; 3], u32)> = counts.into_iter().collect();
    ranked.sort_unstable_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let palette: Vec<[u8; 3]> = ranked.iter().take(256).map(|&(colour, _)| colour).collect();
    let mut nearest: HashMap<[u8; 3], [u8; 3]> = HashMap::new();
    let mut reduced = img;
    for px in reduced.pixels_mut() {
        let colour = px.0;
        let mapped = *nearest
            .entry(colour)
            .or_insert_with(|| nearest_colour(&palette, colour));
        px.0 = mapped;
    }
    reduced
}

/// The palette entry closest to `colour` by squared RGB distance.
fn nearest_colour(palette: &[[u8; 3]], colour: [u8; 3]) -> [u8; 3] {
    palette
        .iter()
        .copied()
        .min_by_key(|candidate| {
            candidate
                .iter()
                .zip(colour.iter())
                .map(|(&a, &b)| {
                    let d = i32::from(a) - i32::from(b);
                    d * d
                })
                .sum::<i32>()
        })
        .unwrap_or(colour)
}

/// Longest edge of the thumbnails the Start page and file manager read back.
const MAX_DIM: u32 = 256;

/// Build an 8-bit palettised, `BI_RLE8`-compressed DIB. `None` when the image
/// holds more than 256 distinct colours (callers reduce it first).
fn rle8_dib(img: &RgbImage) -> Option<Vec<u8>> {
    let (w, h) = (img.width(), img.height());
    // Exact palette + per-pixel index (top-to-bottom, left-to-right).
    let mut palette: Vec<[u8; 3]> = Vec::new();
    let mut lut: std::collections::HashMap<[u8; 3], u8> = std::collections::HashMap::new();
    let mut idx = Vec::with_capacity((w * h) as usize);
    for px in img.pixels() {
        let c = [px.0[0], px.0[1], px.0[2]];
        let i = if let Some(&i) = lut.get(&c) {
            i
        } else {
            if palette.len() >= 256 {
                return None;
            }
            let i = palette.len() as u8;
            palette.push(c);
            lut.insert(c, i);
            i
        };
        idx.push(i);
    }

    // RLE8 body, rows bottom-up (BMP stores the last image row first). Encoded
    // runs only: 2 bytes per single-colour run — ideal for flat-fill previews.
    let mut rle = Vec::new();
    for (n, row) in (0..h).rev().enumerate() {
        let line = &idx[(row * w) as usize..(row * w + w) as usize];
        let mut x = 0usize;
        while x < line.len() {
            let v = line[x];
            let mut run = 1usize;
            while x + run < line.len() && line[x + run] == v && run < 255 {
                run += 1;
            }
            rle.push(run as u8);
            rle.push(v);
            x += run;
        }
        if n + 1 < h as usize {
            rle.extend_from_slice(&[0, 0]); // end of line
        }
    }
    rle.extend_from_slice(&[0, 1]); // end of bitmap

    // BITMAPINFOHEADER (40) + full 256-entry palette (BGRA) + RLE body. The
    // 256-entry palette is required: the reader derives the pixel-data offset as
    // `(1 << bitCount) * 4`, so a short palette would misplace it.
    let mut dib = Vec::with_capacity(40 + 1024 + rle.len());
    dib.extend_from_slice(&40u32.to_le_bytes()); // biSize
    dib.extend_from_slice(&(w as i32).to_le_bytes());
    dib.extend_from_slice(&(h as i32).to_le_bytes()); // + = bottom-up
    dib.extend_from_slice(&1u16.to_le_bytes()); // biPlanes
    dib.extend_from_slice(&8u16.to_le_bytes()); // biBitCount
    dib.extend_from_slice(&1u32.to_le_bytes()); // biCompression = BI_RLE8
    dib.extend_from_slice(&(rle.len() as u32).to_le_bytes()); // biSizeImage
    dib.extend_from_slice(&0i32.to_le_bytes()); // biXPelsPerMeter
    dib.extend_from_slice(&0i32.to_le_bytes()); // biYPelsPerMeter
    dib.extend_from_slice(&256u32.to_le_bytes()); // biClrUsed
    dib.extend_from_slice(&0u32.to_le_bytes()); // biClrImportant
    for i in 0..256 {
        let c = palette.get(i).copied().unwrap_or([0, 0, 0]);
        dib.extend_from_slice(&[c[2], c[1], c[0], 0]); // BGRA
    }
    dib.extend_from_slice(&rle);
    Some(dib)
}

/// Read a DWG's embedded preview and write it as a PNG at `output`, scaled so
/// its longest edge is at most `size`. Returns `false` on any failure (no
/// preview, undecodable, write error) so the OS thumbnailer falls back to a
/// generic icon. Backs the hidden `--dwg-thumbnail` mode the installed
/// freedesktop `.thumbnailer` invokes. Extraction lives in the shared
/// [`dwg_thumbnailer`] core (also used by the Windows/macOS handlers).
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn extract_to_png(input: &std::path::Path, output: &std::path::Path, size: u32) -> bool {
    match dwg_thumbnailer::extract(input, size) {
        Some(mut img) => {
            // Bottom-left "DWG" ribbon so the format reads at a glance in the
            // file manager (the Start-page `read_handle` stays unbadged).
            dwg_thumbnailer::badge_dwg(&mut img);
            img.save_with_format(output, ImageFormat::Png).is_ok()
        }
        None => false,
    }
}

/// Read a DWG's embedded preview and decode it to an iced image handle for the
/// Start page's recent-file thumbnails. `None` for DXF/other files, a missing
/// preview, or an undecodable format (WMF).
pub fn read_handle(path: &std::path::Path) -> Option<iced::widget::image::Handle> {
    let img = dwg_thumbnailer::extract(path, MAX_DIM)?;
    let (w, h) = (img.width(), img.height());
    Some(iced::widget::image::Handle::from_rgba(w, h, img.into_raw()))
}

/// Decode a preview the way its readers do: a DIB gets its file header back,
/// with the palette-aware pixel offset `dwg_thumbnailer::dib_to_bmp` computes.
#[cfg(test)]
pub(crate) fn decode_preview(preview: &Preview) -> Option<RgbImage> {
    let image = match preview.format {
        PreviewFormat::Png => {
            image::load_from_memory_with_format(&preview.data, ImageFormat::Png).ok()?
        }
        PreviewFormat::Bmp => {
            let dib = &preview.data;
            let bi_size = u32::from_le_bytes(dib.get(0..4)?.try_into().ok()?) as usize;
            let bpp = u16::from_le_bytes(dib.get(14..16)?.try_into().ok()?) as usize;
            let palette = if (1..=8).contains(&bpp) {
                (1usize << bpp) * 4
            } else {
                0
            };
            let mut bmp = Vec::with_capacity(14 + dib.len());
            bmp.extend_from_slice(b"BM");
            bmp.extend_from_slice(&((14 + dib.len()) as u32).to_le_bytes());
            bmp.extend_from_slice(&0u32.to_le_bytes());
            bmp.extend_from_slice(&((14 + bi_size + palette) as u32).to_le_bytes());
            bmp.extend_from_slice(dib);
            image::load_from_memory(&bmp).ok()?
        }
        _ => return None,
    };
    Some(image.to_rgb8())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_follows_the_sample_sizes() {
        assert_eq!(box_for(DxfVersion::AC1014), (184, 102));
        assert_eq!(box_for(DxfVersion::AC1018), (184, 102));
        assert_eq!(box_for(DxfVersion::AC1021), (256, 145));
        assert_eq!(box_for(DxfVersion::AC1032), (256, 145));
    }

    #[test]
    fn a_wide_view_fills_its_box_with_no_letterbox() {
        // Red left half, blue right half: a centre crop keeps both colours at
        // the edges, and no black bar appears above or beside them.
        let mut view = RgbaImage::new(400, 100);
        for (x, _, px) in view.enumerate_pixels_mut() {
            *px = if x < 200 {
                image::Rgba([255, 0, 0, 255])
            } else {
                image::Rgba([0, 0, 255, 255])
            };
        }
        let fitted = fit_to_box(&view, (184, 102)).expect("fits");
        assert_eq!(fitted.dimensions(), (184, 102));
        assert_eq!(fitted.get_pixel(0, 51).0, [255, 0, 0], "left edge");
        assert_eq!(fitted.get_pixel(183, 51).0, [0, 0, 255], "right edge");
        assert_eq!(fitted.get_pixel(40, 0).0, [255, 0, 0], "top edge is filled");
    }

    #[test]
    fn a_palette_beyond_256_keeps_the_canvas_colour_exact() {
        let canvas = [33u8, 40, 48];
        let mut image = RgbImage::from_pixel(32, 32, image::Rgb(canvas));
        // 324 pixels, each a different colour: more than 256 in all.
        for k in 0..324u32 {
            let (x, y) = (k % 32, k / 32);
            image.put_pixel(x, y, image::Rgb([k as u8, (k / 256) as u8, 7]));
        }
        let reduced = reduce_palette(image);
        let colours: std::collections::HashSet<[u8; 3]> = reduced.pixels().map(|px| px.0).collect();
        assert!(colours.len() <= 256, "reduced to {} colours", colours.len());
        assert_eq!(
            reduced.get_pixel(31, 31).0,
            canvas,
            "the canvas stays exact"
        );
    }

    #[test]
    fn rle8_bmp_is_8bit_compressed_and_round_trips() {
        let mut image = RgbImage::from_pixel(MAX_DIM, MAX_DIM, image::Rgb([255, 255, 255]));
        for i in 10..90 {
            image.put_pixel(i, i, image::Rgb([0, 0, 0]));
        }
        let bmp = encode(image, false).unwrap();
        assert_eq!(bmp.format, PreviewFormat::Bmp);
        // 8-bit, BI_RLE8.
        assert_eq!(
            u16::from_le_bytes([bmp.data[14], bmp.data[15]]),
            8,
            "bitcount"
        );
        assert_eq!(
            u32::from_le_bytes([bmp.data[16], bmp.data[17], bmp.data[18], bmp.data[19]]),
            1,
            "compression = BI_RLE8"
        );
        // Far under a 24-bit DIB of the same canvas (256·256·3 = 196 608).
        assert!(
            bmp.data.len() < 196_608 / 10,
            "rle8 {} not << 24-bit",
            bmp.data.len()
        );
        let img = decode_preview(&bmp).expect("rle8 decodes");
        assert_eq!((img.width(), img.height()), (MAX_DIM, MAX_DIM));
        assert!(
            img.pixels().any(|px| px.0 == [0, 0, 0]),
            "black line missing"
        );
    }

    #[test]
    fn a_rendered_view_gives_the_version_box_in_its_format() {
        let mut view = RgbaImage::new(512, 290);
        for (x, y, px) in view.enumerate_pixels_mut() {
            *px = image::Rgba([(x % 256) as u8, (y % 256) as u8, 90, 255]);
        }
        let bmp = from_raster(&view, DxfVersion::AC1018).expect("AC1018 preview");
        assert_eq!(bmp.format, PreviewFormat::Bmp);
        let img = decode_preview(&bmp).expect("AC1018 BMP decodes");
        assert_eq!((img.width(), img.height()), (184, 102));
        assert!(
            img.pixels()
                .map(|px| px.0)
                .collect::<std::collections::HashSet<_>>()
                .len()
                > 1
        );

        let png = from_raster(&view, DxfVersion::AC1032).expect("AC1032 preview");
        assert_eq!(png.format, PreviewFormat::Png);
        let img = decode_preview(&png).expect("AC1032 PNG decodes");
        assert_eq!((img.width(), img.height()), (256, 145));
    }
}
