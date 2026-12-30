//! Lay a text run out as per-glyph quads over the SDF atlas, instead of
//! tessellating glyph outlines into wire strokes.
//!
//! Each visible glyph becomes one quad whose corners are the glyph's atlas
//! `plane` rectangle (ink bbox + SDF spread, in 9-unit glyph space) run through
//! the same run transform the stroke path uses ([`RunXform`]): scale =
//! height/9, width factor, oblique skew, rotation. Corners come out in
//! run-local 2-D (origin at `[0, 0]`) — the same space `TextStroke.strokes`
//! use — so the downstream path (annotation scale, f64 origin, double-single
//! split) handles them identically. The paired atlas UV rect lets the fragment
//! shader sample the glyph's SDF tile.
//!
//! The run is walked with the same layout steps as the stroke path
//! ([`plan_run`]). A character is drawn from the atlas, so a shaped segment is
//! laid out character by character here (no contextual shaping; the stroke path
//! shapes it). TTF shaping (kerning/ligatures) needs per-glyph offsets within a
//! shaped run, which this path does not yet apply.

use crate::scene::text::font_face::Face;
use crate::scene::text::lff::{plan_run, Decorations, Piece, RunXform, DECO_HALF_UNITS};
use crate::scene::text::sdf_atlas::{glyph_slot_in, lock_atlas, text_atlas, GlyphAtlas, GlyphSlot};
use std::sync::Mutex;

/// One glyph placed as a quad in run-local 2-D space (origin at `[0, 0]`).
#[derive(Clone, Copy, Debug)]
pub struct GlyphQuad {
    /// Corners, CCW: bottom-left, bottom-right, top-right, top-left.
    pub corners: [[f32; 2]; 4],
    /// Atlas UV of the tile (top-left / bottom-right).
    pub uv_min: [f32; 2],
    pub uv_max: [f32; 2],
}

/// Lay `text` out as per-glyph quads. Mirrors `tessellate_text_run`'s transform
/// and per-character advance so the quads land exactly where the strokes would.
/// Whitespace and glyphs with no ink advance the pen but emit no quad.
///
/// Returns the quads plus the final pen advance in run-local units
/// (`cursor × scale × |width_factor|`, always ≥ 0): the exact laid-out width
/// including spacing/tracking, so exporters can width-match (`Tz`) and cull
/// runs without re-deriving advances from a second layout pass. Mirrored
/// (negative width factor) runs collapse to a positive extent — the search
/// layer reads LTR while the outlines keep the true mirror.
#[allow(clippy::too_many_arguments)]
pub fn layout_glyph_quads(
    atlas: &mut GlyphAtlas,
    height: f32,
    rotation: f32,
    width_factor: f32,
    oblique_angle: f32,
    tracking: f32,
    font_name: &str,
    bold: bool,
    text: &str,
) -> (Vec<GlyphQuad>, f32) {
    let solid = atlas.solid_uv();
    let (quads, pen_advance, refused) = layout_with(
        solid,
        |family, ch, bold| atlas.glyph_slot(family, ch, bold),
        height,
        rotation,
        width_factor,
        oblique_angle,
        tracking,
        font_name,
        bold,
        text,
    );
    if refused > 0 && atlas.take_refusal_report() {
        report_refused(refused);
    }
    (quads, pen_advance)
}

/// Tells the command line that the full atlas left `refused` glyphs out of the text
/// (W20-V item 4). The report is queued once per full atlas: see
/// [`GlyphAtlas::take_refusal_report`].
fn report_refused(refused: usize) {
    crate::scene::pipeline::queue_draw_notice(format!(
        "Text left out: the glyph atlas is full, so {refused} glyph(s) are not drawn. \
         Use REGEN to draw them again."
    ));
}

/// Lay `text` out exactly as [`layout_glyph_quads`] does, but with the shared atlas: each
/// glyph is baked outside the atlas lock, and the lock is held only to check the cache
/// and to pack (A2-011). A caller therefore never holds the atlas lock across a layout.
#[allow(clippy::too_many_arguments)]
pub fn layout_glyph_quads_shared(
    height: f32,
    rotation: f32,
    width_factor: f32,
    oblique_angle: f32,
    tracking: f32,
    font_name: &str,
    bold: bool,
    text: &str,
) -> (Vec<GlyphQuad>, f32) {
    layout_glyph_quads_in(
        text_atlas(),
        height,
        rotation,
        width_factor,
        oblique_angle,
        tracking,
        font_name,
        bold,
        text,
    )
}

/// [`layout_glyph_quads_shared`] for the atlas `atlas`, so a caller can lay text out on an
/// atlas of its own.
#[allow(clippy::too_many_arguments)]
pub(crate) fn layout_glyph_quads_in(
    atlas: &Mutex<GlyphAtlas>,
    height: f32,
    rotation: f32,
    width_factor: f32,
    oblique_angle: f32,
    tracking: f32,
    font_name: &str,
    bold: bool,
    text: &str,
) -> (Vec<GlyphQuad>, f32) {
    let solid = lock_atlas(atlas).solid_uv();
    let (quads, pen_advance, refused) = layout_with(
        solid,
        |family, ch, bold| glyph_slot_in(atlas, family, ch, bold),
        height,
        rotation,
        width_factor,
        oblique_angle,
        tracking,
        font_name,
        bold,
        text,
    );
    if refused > 0 && lock_atlas(atlas).take_refusal_report() {
        report_refused(refused);
    }
    (quads, pen_advance)
}

/// The layout both entry points share. `lookup` places one glyph of a family, and
/// `solid` is the atlas's solid texel that decoration lines sample. Returns the quads, the
/// pen advance and the number of glyphs the full atlas refused; the caller reports them.
#[allow(clippy::too_many_arguments)]
fn layout_with(
    solid: [f32; 2],
    mut lookup: impl FnMut(&str, char, bool) -> GlyphSlot,
    height: f32,
    rotation: f32,
    width_factor: f32,
    oblique_angle: f32,
    tracking: f32,
    font_name: &str,
    bold: bool,
    text: &str,
) -> (Vec<GlyphQuad>, f32, usize) {
    if text.is_empty() || height <= 0.0 {
        return (vec![], 0.0, 0);
    }

    let xf = RunXform::new([0.0, 0.0], height, rotation, width_factor, oblique_angle);
    // Glyph-space (gx, gy) at pen position cx -> run-local 2-D (origin [0, 0]).
    let xform = |gx: f32, gy: f32, cx: f32| xf.at(gx, gy, cx);

    let face = Face::resolve(font_name);
    let mut cursor_x = 0.0f32;
    let mut quads = Vec::new();
    let mut decorations = Decorations::default();
    let mut decos: Vec<(f32, f32, f32)> = Vec::new(); // (start_x, end_x, y)

    // Glyphs the full atlas refused. They are not drawn, so they are counted here and
    // reported on the command line by the caller (W20-V item 4).
    let mut refused = 0usize;
    // One character: its atlas quad, or advance only when it has no ink or was refused.
    let mut place = |ch: char, cursor_x: &mut f32, quads: &mut Vec<GlyphQuad>| {
        // A character no font draws shows the face's `?`, as the stroke path does.
        let mut slot = lookup(font_name, ch, bold);
        if !matches!(slot, GlyphSlot::Placed(_)) && face.glyph(ch).is_none() {
            slot = lookup(font_name, '?', bold);
        }
        match slot {
            GlyphSlot::Placed(e) => {
                let (lo, hi) = (e.plane_min, e.plane_max);
                quads.push(GlyphQuad {
                    corners: [
                        xform(lo[0], lo[1], *cursor_x),
                        xform(hi[0], lo[1], *cursor_x),
                        xform(hi[0], hi[1], *cursor_x),
                        xform(lo[0], hi[1], *cursor_x),
                    ],
                    uv_min: e.uv_min,
                    uv_max: e.uv_max,
                });
                *cursor_x += e.advance + face.spacing_after(ch) * tracking;
            }
            GlyphSlot::NoInk | GlyphSlot::Refused => {
                if matches!(slot, GlyphSlot::Refused) {
                    refused += 1;
                }
                // Advance only: the glyph draws nothing.
                *cursor_x += match face.glyph(ch).or_else(|| face.glyph('?')) {
                    Some(g) => g.advance + face.spacing_after(ch) * tracking,
                    None => 6.0 + face.letter_spacing() * tracking,
                };
            }
        }
    };

    for piece in plan_run(&face, text) {
        match piece {
            Piece::Char(ch) => place(ch, &mut cursor_x, &mut quads),
            Piece::Shaped(seg) => {
                for ch in seg.chars() {
                    if ch == ' ' {
                        cursor_x += face.word_spacing();
                    } else {
                        place(ch, &mut cursor_x, &mut quads);
                    }
                }
            }
            Piece::Space => cursor_x += face.word_spacing(),
            Piece::Missing => cursor_x += 6.0 + face.letter_spacing() * tracking,
            Piece::Deco(deco, op) => {
                if let Some(span) = decorations.toggle(deco, op, cursor_x) {
                    decos.push(span);
                }
            }
        }
    }

    let pen_advance = xf.pen_advance(cursor_x);
    // Any decoration still open at the end runs to the final pen position.
    decos.extend(decorations.finish(cursor_x));
    // Decoration lines: thin quads sampling the atlas's solid texel so the SDF
    // shader fills them solid in the run colour.
    for (s, e, y) in decos {
        quads.push(GlyphQuad {
            corners: [
                xform(s, y - DECO_HALF_UNITS, 0.0),
                xform(e, y - DECO_HALF_UNITS, 0.0),
                xform(e, y + DECO_HALF_UNITS, 0.0),
                xform(s, y + DECO_HALF_UNITS, 0.0),
            ],
            uv_min: solid,
            uv_max: solid,
        });
    }

    (quads, pen_advance, refused)
}

// ── Tests ─────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
    use super::*;

    fn center(q: &GlyphQuad) -> [f32; 2] {
        let mut c = [0.0f32; 2];
        for p in &q.corners {
            c[0] += p[0] * 0.25;
            c[1] += p[1] * 0.25;
        }
        c
    }

    // Uses the embedded "txt" stroke font (no system fonts needed).
    #[test]
    fn glyphs_advance_rightward() {
        let mut atlas = GlyphAtlas::new(512, 512);
        let (quads, _) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AA");
        assert_eq!(quads.len(), 2, "two inked glyphs -> two quads");
        assert!(
            center(&quads[1])[0] > center(&quads[0])[0],
            "second glyph is to the right of the first"
        );
        for q in &quads {
            for p in &q.corners {
                assert!(p[0].is_finite() && p[1].is_finite());
            }
            assert!(q.uv_min[0] >= 0.0 && q.uv_max[0] <= 1.0);
            assert!(q.uv_min[1] >= 0.0 && q.uv_max[1] <= 1.0);
        }
    }

    #[test]
    fn space_emits_no_quad_but_advances() {
        let mut atlas = GlyphAtlas::new(512, 512);
        let (ab, _) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AA");
        let (a_sp_a, _) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "A A");
        assert_eq!(a_sp_a.len(), 2, "space produces no quad");
        assert!(
            center(&a_sp_a[1])[0] > center(&ab[1])[0],
            "the space widens the gap to the second glyph"
        );
    }

    #[test]
    fn rotation_maps_x_advance_to_y() {
        let mut atlas = GlyphAtlas::new(512, 512);
        // Use the baseline advance direction (glyph0 -> glyph1), which is +x when
        // flat and swings to +y after a 90° turn — independent of where a single
        // glyph's box centre sits within the cap height.
        let (flat, _) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AA");
        let (turned, _) = layout_glyph_quads(
            &mut atlas,
            10.0,
            std::f32::consts::FRAC_PI_2,
            1.0,
            0.0,
            1.0,
            "txt",
            false,
            "AA",
        );
        let adv = |qs: &[GlyphQuad]| {
            let (a, b) = (center(&qs[0]), center(&qs[1]));
            [b[0] - a[0], b[1] - a[1]]
        };
        let df = adv(&flat);
        let dt = adv(&turned);
        assert!(df[0] > df[1].abs(), "unrotated advance is along +x");
        assert!(dt[1] > dt[0].abs(), "90° advance swings to +y");
    }

    #[test]
    fn taller_text_makes_bigger_quads() {
        let mut atlas = GlyphAtlas::new(512, 512);
        let (small, _) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "A");
        let (big, _) =
            layout_glyph_quads(&mut atlas, 20.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "A");
        let extent = |q: &GlyphQuad| {
            let (mut lo, mut hi) = ([f32::MAX; 2], [f32::MIN; 2]);
            for p in &q.corners {
                lo[0] = lo[0].min(p[0]);
                lo[1] = lo[1].min(p[1]);
                hi[0] = hi[0].max(p[0]);
                hi[1] = hi[1].max(p[1]);
            }
            (hi[1] - lo[1]).max(hi[0] - lo[0])
        };
        let r = extent(&big[0]) / extent(&small[0]);
        assert!(
            (r - 2.0).abs() < 0.15,
            "double height ~ double quad extent, got {r}"
        );
    }

    #[test]
    fn underline_emits_an_extra_solid_quad() {
        let mut atlas = GlyphAtlas::new(512, 512);
        let (plain, plain_adv) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AB");
        // `\L…\l` underlines the run — same glyph quads plus one decoration quad.
        let (under, under_adv) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "\\LAB\\l");
        assert_eq!(under.len(), plain.len() + 1, "underline adds one quad");
        // The decoration quad samples the atlas's solid texel (degenerate UV).
        let deco = under.last().unwrap();
        assert_eq!(deco.uv_min, deco.uv_max, "decoration quad uses the solid UV");
        assert_eq!(deco.uv_min, atlas.solid_uv());
        // Decorations don't move the pen: same advance either way, and the
        // advance covers both glyphs (positive, wider than one glyph).
        assert!(
            (under_adv - plain_adv).abs() < 1e-6,
            "decoration must not move the pen: {under_adv} vs {plain_adv}"
        );
        assert!(plain_adv > 0.0, "two glyphs advance the pen");
    }

    #[test]
    fn pen_advance_scales_with_height_and_width_factor() {
        let mut atlas = GlyphAtlas::new(512, 512);
        let (_, base) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AB");
        let (_, tall) =
            layout_glyph_quads(&mut atlas, 20.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AB");
        assert!(
            (tall / base - 2.0).abs() < 0.05,
            "double height ~ double advance: {tall} vs {base}"
        );
        let (_, wide) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 2.0, 0.0, 1.0, "txt", false, "AB");
        assert!(
            (wide / base - 2.0).abs() < 0.05,
            "double width factor ~ double advance: {wide} vs {base}"
        );
        let (_, empty) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "");
        assert_eq!(empty, 0.0, "empty text advances nothing");
    }

    /// The SDF quads and the bounds of a run lay out the same pen advance: both
    /// walk the run through the same plan (A2-018).
    #[test]
    fn quads_and_bounds_advance_the_same_pen_width() {
        let text = "A\\LBC\\lD";
        let mut atlas = GlyphAtlas::new(512, 512);
        let (quads, adv) =
            layout_glyph_quads(&mut atlas, 10.0, 0.0, 1.2, 0.0, 1.0, "txt", false, text);
        let bounds = crate::entities::text_support::text_local_bounds("txt", text, 10.0, 1.2, 0.0)
            .expect("bounds");
        assert!(
            (adv - bounds.advance).abs() < 1e-4,
            "quads {adv} vs bounds {}",
            bounds.advance
        );
        assert_eq!(quads.len(), 4 + 1, "four glyphs and one underline quad");
    }

    /// A2-011: threads that lay out the same new glyph at once through the shared layout
    /// all get one atlas tile. The atlas is this test's own: the shared atlas is reset and
    /// grown by other tests, which would change UVs mid-race. Each thread bakes with the
    /// lock released, so a second pack of the glyph would hand the threads different tiles.
    #[test]
    fn threads_laying_out_the_same_new_glyph_share_one_atlas_tile() {
        use std::sync::{Arc, Barrier};
        const THREADS: usize = 4;
        let atlas = Arc::new(Mutex::new(GlyphAtlas::new(2048, 2048)));
        let barrier = Arc::new(Barrier::new(THREADS));
        let tiles: Vec<[f32; 2]> = std::thread::scope(|s| {
            let workers: Vec<_> = (0..THREADS)
                .map(|_| {
                    let (atlas, barrier) = (Arc::clone(&atlas), Arc::clone(&barrier));
                    s.spawn(move || {
                        barrier.wait();
                        layout_glyph_quads_in(&atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "M")
                    })
                })
                .collect();
            workers
                .into_iter()
                .map(|worker| {
                    let (quads, _) = worker.join().expect("layout thread");
                    assert_eq!(quads.len(), 1, "one quad for the M");
                    quads[0].uv_min
                })
                .collect()
        });
        assert!(
            tiles.windows(2).all(|pair| pair[0] == pair[1]),
            "every thread gets the same tile: {tiles:?}"
        );
    }

    /// The atlas is a cache, so a panic while another holder has its lock must not stop
    /// SDF text: the lock is taken back and the text lays out from the same atlas.
    #[test]
    fn a_poisoned_atlas_lock_still_lays_out_text() {
        let atlas = Mutex::new(GlyphAtlas::new(512, 512));
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _held = atlas.lock().expect("the lock is free");
            panic!("a panic while the atlas is locked");
        }));
        assert!(panicked.is_err(), "the closure panicked under the lock");
        assert!(atlas.is_poisoned(), "the panic poisoned the lock");
        let (quads, _) = layout_glyph_quads_in(&atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, "AB");
        assert_eq!(quads.len(), 2, "both glyphs still lay out from the poisoned atlas");
    }

    /// W20-V item 4: an atlas filled to its limit refuses glyphs. The text lays out
    /// without them, and the command line reports how many were not drawn. Nothing is
    /// dropped silently.
    #[test]
    fn glyphs_a_full_atlas_refuses_are_reported_not_dropped() {
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let atlas = Mutex::new(GlyphAtlas::with_max_height(256, 256, 256));
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let (quads, _) =
            layout_glyph_quads_in(&atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, text);
        let placed = quads.len();
        let refused = text.len() - placed;
        assert!(
            placed > 0 && refused > 0,
            "a 256-texel atlas holds some of the 26 glyphs, not all: {placed} placed"
        );
        assert_eq!(
            crate::scene::pipeline::take_refused_hatch_notices(),
            vec![format!(
                "Text left out: the glyph atlas is full, so {refused} glyph(s) are not drawn. \
                 Use REGEN to draw them again."
            )],
            "the refused glyphs are reported once for this text"
        );
    }

    /// A full atlas refuses the same glyphs on every layout, so the command line hears of
    /// it once. Emptying the atlas re-arms the report.
    #[test]
    fn a_full_atlas_is_reported_once_until_it_is_emptied() {
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let atlas = Mutex::new(GlyphAtlas::with_max_height(256, 256, 256));
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let layout = || layout_glyph_quads_in(&atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, text);
        assert!(
            layout().0.len() < text.len(),
            "the atlas refuses some glyphs"
        );
        assert_eq!(
            crate::scene::pipeline::take_refused_hatch_notices().len(),
            1,
            "the first refused layout is reported"
        );
        assert!(
            layout().0.len() < text.len(),
            "the same glyphs are still refused"
        );
        assert!(
            crate::scene::pipeline::take_refused_hatch_notices().is_empty(),
            "a later refused layout of the same full atlas is not reported again"
        );
        lock_atlas(&atlas).reset();
        assert!(
            layout().0.len() < text.len(),
            "the emptied atlas refuses again"
        );
        assert_eq!(
            crate::scene::pipeline::take_refused_hatch_notices().len(),
            1,
            "emptying the atlas re-arms the report"
        );
    }

    /// The same text on an atlas that can grow places every glyph and reports nothing.
    #[test]
    fn glyphs_a_growing_atlas_places_every_glyph_and_reports_nothing() {
        let text = "ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        let atlas = Mutex::new(GlyphAtlas::new(256, 256));
        let _ = crate::scene::pipeline::take_refused_hatch_notices();
        let (quads, _) =
            layout_glyph_quads_in(&atlas, 10.0, 0.0, 1.0, 0.0, 1.0, "txt", false, text);
        assert_eq!(quads.len(), text.len(), "every glyph is placed");
        assert!(
            crate::scene::pipeline::take_refused_hatch_notices().is_empty(),
            "nothing is reported when no glyph is refused"
        );
    }
}
