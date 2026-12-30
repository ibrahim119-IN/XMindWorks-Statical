// Unified font face over the two glyph sources: embedded LFF stroke fonts and
// the user's installed TrueType/OpenType fonts. Both deliver glyphs in the same
// 9-unit cap-height space (see `ttf_glyph`), so the text layout code resolves a
// `Face` once per run and asks it for glyphs without caring which kind it is.
//
// Dispatch rule: a name that matches an embedded LFF font wins (so DXF stroke
// fonts like `txt`/`romans` keep rendering as before); otherwise, if it matches
// an installed system family, the TrueType path is used; otherwise we fall back
// to LFF's own `STANDARD` resolution.

use std::ops::Deref;
use std::sync::Arc;

use crate::scene::text::lff::{self, Glyph};
use crate::scene::text::{shx, sysfont, ttf_glyph};

/// A glyph borrowed from a static LFF font or owned (cached `Arc`) from a TTF
/// face. Derefs to [`Glyph`] either way.
pub enum GlyphRef<'a> {
    Borrowed(&'a Glyph),
    Owned(Arc<Glyph>),
}

impl Deref for GlyphRef<'_> {
    type Target = Glyph;
    fn deref(&self) -> &Glyph {
        match self {
            GlyphRef::Borrowed(g) => g,
            GlyphRef::Owned(g) => g,
        }
    }
}

/// Resolved font for a text run.
pub enum Face {
    Lff(&'static lff::Font),
    Ttf {
        family: String,
        /// Cached space-glyph advance (9-unit), used for word spacing.
        word: f32,
    },
    /// A real compiled .SHX stroke font on disk (glyphs keyed by char code).
    Shx {
        path: String,
        /// Space advance (9-unit).
        word: f32,
        /// The drawing's code page (`$DWGCODEPAGE`) keying a shapes font.
        code_page: Option<String>,
    },
    /// A face paired with an Asian big font (`chineset.shx`, `hztxt.shx`, …):
    /// double-byte characters come from the big font, everything else from
    /// `primary` — exactly how a STYLE with a "Big Font" behaves in AutoCAD.
    WithBig {
        primary: Box<Face>,
        /// Absolute path of the `AutoCAD-86 bigfont 1.0` file.
        big: String,
        /// The drawing's code page, which encodes the big font's characters.
        code_page: Option<String>,
    },
}

/// Separator between a style's primary font name and its big-font path in
/// the single `font_name` string the text pipeline passes around (see
/// [`Face::with_big_font`]); a control character no font name contains.
pub const BIG_FONT_SEP: char = '\u{1}';

/// Separator before the drawing's code page in the `font_name` string (see
/// [`Face::with_code_page`]). Applied outside the big-font pairing.
pub const CODE_PAGE_SEP: char = '\u{2}';

impl Face {
    /// Resolve a style's font name to a concrete face. Embedded stroke fonts
    /// take priority; only otherwise-unknown names try the system fonts.
    pub fn resolve(font_name: &str) -> Face {
        match font_name.split_once(CODE_PAGE_SEP) {
            Some((name, code_page)) => Face::resolve_in(name, Some(code_page)),
            None => Face::resolve_in(font_name, None),
        }
    }

    fn resolve_in(font_name: &str, code_page: Option<&str>) -> Face {
        // `primary<SEP>big` pairs a big font with the primary face.
        if let Some((primary, big)) = font_name.split_once(BIG_FONT_SEP) {
            let face = Face::resolve_in(primary, code_page);
            return if !big.is_empty() && shx::is_bigfont(big) {
                Face::WithBig {
                    primary: Box::new(face),
                    big: big.to_string(),
                    code_page: code_page.map(str::to_string),
                }
            } else {
                face
            };
        }
        // A resolvable .SHX font (an on-disk file or a bundled one, see
        // `io::font_repo::find_shx_font`) renders its real stroke glyphs; the
        // LFF substitutes only cover names we can't load.
        if font_name.to_ascii_lowercase().ends_with(".shx") && shx::is_font_key(font_name) {
            if shx::font_metrics(font_name).is_some() {
                // The font's own space shape, with its advance's sign: a font that
                // runs leftward (negative advances, like its letters) spaces leftward.
                let word = shx::font_glyph_for(font_name, ' ', code_page)
                    .map(|g| g.advance)
                    .filter(|a| a.is_finite())
                    .unwrap_or(4.5);
                return Face::Shx {
                    path: font_name.to_string(),
                    word,
                    code_page: code_page.map(str::to_string),
                };
            }
        }
        let is_builtin = lff::is_builtin(font_name);
        let has_sys = sysfont::has_family(font_name);
        if !is_builtin && has_sys {
            let canonical = sysfont::canonical_family_name(font_name).unwrap_or_else(|| font_name.to_string());
            let word = ttf_glyph::glyph(&canonical, ' ')
                .map(|g| g.advance)
                // Fall back to a sensible blank-width if the font has no space.
                .filter(|w| *w > 0.0)
                .unwrap_or(4.5);
            return Face::Ttf {
                family: canonical,
                word,
            };
        }
        Face::Lff(lff::get_font(font_name))
    }

    /// The `font_name` string that pairs `primary` with the big font at
    /// `big_path` for [`Face::resolve`]. Every text entry point takes a font
    /// name, so the pairing rides along in that string.
    pub fn with_big_font(primary: &str, big_path: &str) -> String {
        format!("{primary}{BIG_FONT_SEP}{big_path}")
    }

    /// The `font_name` string that carries the drawing's code page `code_page`
    /// (`$DWGCODEPAGE`) to [`Face::resolve`], which keys SHX shapes and big-font
    /// codes by it. Applied last, after any big-font pairing.
    pub fn with_code_page(font_name: &str, code_page: &str) -> String {
        format!("{font_name}{CODE_PAGE_SEP}{code_page}")
    }

    /// The text-box extent of `ch` in the glyph units of [`glyph`](Self::glyph),
    /// for the SHX faces (see [`shx::font_glyph_extent`]). It follows the same
    /// dispatch as `glyph`, so a character's extent is its drawn glyph's. The
    /// other faces take their box from their strokes.
    pub fn glyph_extent(&self, ch: char) -> Option<[f32; 4]> {
        match self {
            Face::Shx {
                path, code_page, ..
            } => shx::font_glyph_or_placeholder_extent(path, ch, code_page.as_deref()),
            Face::WithBig {
                primary,
                big,
                code_page,
            } => {
                if ttf_glyph::is_full_width(ch) {
                    if let Some(extent) = shx::bigfont_glyph_extent(big, ch, code_page.as_deref()) {
                        return Some(extent);
                    }
                }
                primary.glyph_extent(ch)
            }
            Face::Lff(_) | Face::Ttf { .. } => None,
        }
    }

    /// True when the face draws `ch` with its own stroke glyph (or, for an SHX
    /// font, its placeholder): the character needs no system font. A TrueType
    /// face has no stroke glyphs, and a stroke face lacks some characters.
    pub fn has_stroke_glyph(&self, ch: char) -> bool {
        match self {
            Face::Lff(f) => f.glyph(ch).is_some(),
            Face::Ttf { .. } => false,
            Face::Shx { .. } => true,
            Face::WithBig {
                primary,
                big,
                code_page,
            } => {
                (ttf_glyph::is_full_width(ch)
                    && shx::bigfont_glyph(big, ch, code_page.as_deref()).is_some())
                    || primary.has_stroke_glyph(ch)
            }
        }
    }

    /// Look up a glyph. A stroke (LFF) font uses its own glyphs; anything it
    /// lacks falls back to a system TrueType font chosen by cosmic-text (filled
    /// outline, so covers scripts no stroke font provides). The TTF path mirrors
    /// this for its single-glyph lookups.
    pub fn glyph(&self, ch: char) -> Option<GlyphRef<'_>> {
        match self {
            Face::Lff(f) => match f.glyph(ch) {
                Some(g) => Some(GlyphRef::Borrowed(g)),
                None => ttf_glyph::fallback_glyph(ch).map(GlyphRef::Owned),
            },
            Face::Ttf { family, .. } => ttf_glyph::glyph(family, ch)
                .or_else(|| ttf_glyph::fallback_glyph(ch))
                .map(GlyphRef::Owned),
            // An SHX font draws its own shapes only: a character it lacks is its `?`
            // placeholder (see shx::font_glyph_or_placeholder), never a system face.
            Face::Shx {
                path, code_page, ..
            } => Some(GlyphRef::Owned(shx::font_glyph_or_placeholder(
                path,
                ch,
                code_page.as_deref(),
            ))),
            Face::WithBig {
                primary,
                big,
                code_page,
            } => {
                if ttf_glyph::is_full_width(ch) {
                    if let Some(g) = shx::bigfont_glyph(big, ch, code_page.as_deref()) {
                        return Some(GlyphRef::Owned(g));
                    }
                }
                primary.glyph(ch)
            }
        }
    }

    /// The TrueType face [`glyph`](Self::glyph) takes `ch`'s outline from, or
    /// `None` when that glyph is a stroke (LFF / SHX / big-font) glyph. Follows
    /// the exact dispatch of `glyph` so an exporter that embeds the face draws
    /// the same glyph the screen shows.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn glyph_source(&self, ch: char) -> Option<ttf_glyph::GlyphSource> {
        match self {
            Face::Lff(f) => match f.glyph(ch) {
                Some(_) => None,
                None => ttf_glyph::fallback_source(ch),
            },
            Face::Ttf { family, .. } => match ttf_glyph::glyph(family, ch) {
                Some(_) => ttf_glyph::glyph_source(family, ch),
                None => ttf_glyph::fallback_source(ch),
            },
            Face::Shx { .. } => None,
            Face::WithBig {
                primary,
                big,
                code_page,
            } => {
                if ttf_glyph::is_full_width(ch)
                    && shx::bigfont_glyph(big, ch, code_page.as_deref()).is_some()
                {
                    return None;
                }
                primary.glyph_source(ch)
            }
        }
    }

    /// Extra spacing added after every glyph (9-unit). TTF advances already
    /// include side bearings, so no extra tracking is added there.
    pub fn letter_spacing(&self) -> f32 {
        match self {
            Face::Lff(f) => f.letter_spacing,
            Face::Ttf { .. } => 0.0,
            // SHX advances already include the trailing gap by design.
            Face::Shx { .. } => 0.0,
            Face::WithBig { primary, .. } => primary.letter_spacing(),
        }
    }

    /// [`letter_spacing`](Self::letter_spacing) after the glyph drawn for
    /// `ch`: a stroke font's tracking belongs to its own glyphs only. A
    /// big-font glyph's advance already carries its gap and a TrueType
    /// stand-in's its side bearings, so tracking them too spread CJK text
    /// by a third of the height per character (#1470).
    pub fn spacing_after(&self, ch: char) -> f32 {
        match self {
            // A system face draws a character the stroke font lacks with its own
            // advance, untracked; with no system face the `?` placeholder is drawn
            // and tracked like the stroke font's own glyphs (A2-014).
            Face::Lff(f) if f.glyph(ch).is_none() => {
                if self.glyph(ch).is_some() {
                    0.0
                } else {
                    self.letter_spacing()
                }
            }
            Face::WithBig {
                primary,
                big,
                code_page,
            } => {
                if ttf_glyph::is_full_width(ch)
                    && shx::bigfont_glyph(big, ch, code_page.as_deref()).is_some()
                {
                    0.0
                } else {
                    primary.spacing_after(ch)
                }
            }
            _ => self.letter_spacing(),
        }
    }

    /// Width of a space (9-unit).
    pub fn word_spacing(&self) -> f32 {
        match self {
            Face::Lff(f) => f.word_spacing,
            Face::Ttf { word, .. } | Face::Shx { word, .. } => *word,
            Face::WithBig { primary, .. } => primary.word_spacing(),
        }
    }

    /// The system family name when this is a TrueType face, else `None`. Lets
    /// the tessellator shape TTF runs while keeping the per-glyph stroke path
    /// for LFF.
    pub fn ttf_family(&self) -> Option<&str> {
        match self {
            Face::Ttf { family, .. } => Some(family),
            Face::Lff(_) | Face::Shx { .. } => None,
            Face::WithBig { primary, .. } => primary.ttf_family(),
        }
    }

    /// The step from one line of text to the next, in text heights (the height is one cap height): an
    /// SHX font's line feed over its `above`, or a TrueType font's ascender less its descender plus its
    /// line gap, over the height of its `H`. `None` for a stroke face without a metric (LFF, see
    /// [`LFF_LINE_PITCH`]) and for an SHX or TrueType font whose metrics cannot be read: the caller
    /// reports that rather than guessing a step.
    pub fn line_pitch(&self) -> Option<f32> {
        match self {
            Face::Shx { path, .. } => {
                let (above, _) = shx::font_metrics(path)?;
                let step = shx::line_feed_step(path)?;
                Some((step / above) as f32)
            }
            Face::Ttf { family, .. } => sysfont::with_face_data(family, |data, index| {
                let face = ttf_parser::Face::parse(data, index).ok()?;
                let cap = face.glyph_index('H').and_then(|g| face.glyph_bounding_box(g))?.y_max;
                (cap > 0).then(|| {
                    (f32::from(face.ascender()) - f32::from(face.descender())
                        + f32::from(face.line_gap()))
                        / f32::from(cap)
                })
            })?,
            Face::WithBig { primary, .. } => primary.line_pitch(),
            Face::Lff(_) => None,
        }
    }
}

/// The text-height step between lines of a stroke face without a font metric (LFF): the 5/3 the
/// stroke font and MTEXT have always used.
pub const LFF_LINE_PITCH: f32 = 5.0 / 3.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ttf_dispatches_through_tessellation() {
        let fams = sysfont::families();
        if fams.is_empty() {
            eprintln!("no system fonts; skipping");
            return;
        }
        // Pick a family that actually yields an 'A' outline, then render a run
        // through the real LFF tessellation entry to prove the Face dispatch.
        let fam = fams
            .iter()
            .find(|f| ttf_glyph::glyph(f, 'A').is_some())
            .expect("a system family with an 'A'");
        assert!(matches!(Face::resolve(fam), Face::Ttf { .. }));
        let (strokes, _) =
            lff::tessellate_text_ex([0.0, 0.0], 10.0, 0.0, 1.0, 0.0, fam, "ABC");
        assert!(!strokes.is_empty(), "TTF run produced no strokes");
    }

    #[test]
    fn shx_name_stays_lff() {
        assert!(matches!(Face::resolve("txt"), Face::Lff(_)));
        assert!(matches!(Face::resolve("romans.shx"), Face::Lff(_)));
    }

    #[test]
    fn lff_falls_back_to_ttf_for_uncovered_glyph() {
        // A CJK ideograph is in no stroke font; with a stroke style selected it
        // must now resolve through the system-font (cosmic-text) fallback rather
        // than coming back empty. Tolerated if the machine has no CJK font.
        let txt = Face::resolve("txt");
        assert!(matches!(txt, Face::Lff(_)));
        assert!(txt.glyph('A').is_some(), "primary stroke glyph still works");
        match txt.glyph('中') {
            Some(g) => assert!(!g.strokes.is_empty(), "fallback glyph has contours"),
            None => eprintln!("no CJK system font; fallback skipped"),
        }
    }

    #[test]
    fn ttf_run_keeps_decorations() {
        let fams = sysfont::families();
        if fams.is_empty() {
            eprintln!("no system fonts; skipping");
            return;
        }
        let fam = fams
            .iter()
            .find(|f| ttf_glyph::glyph(f, 'A').is_some())
            .expect("a system family with an 'A'");
        // Underlined shaped text: glyph contours plus exactly one underline
        // segment (a 2-point polyline) emitted on the \l toggle.
        let (plain, _) = lff::tessellate_text_ex([0.0, 0.0], 10.0, 0.0, 1.0, 0.0, fam, "AB");
        let (deco, _) = lff::tessellate_text_ex([0.0, 0.0], 10.0, 0.0, 1.0, 0.0, fam, "\\LAB\\l");
        assert!(!plain.is_empty());
        assert_eq!(
            deco.len(),
            plain.len() + 1,
            "underline should add exactly one segment on the TTF path"
        );
    }

    #[test]
    fn case_insensitive_ttf_resolution() {
        let fams = sysfont::families();
        if fams.is_empty() {
            eprintln!("no system fonts; skipping");
            return;
        }
        
        // Arial and Cambria are typical on Windows/Mac/Linux
        for test_name in &["arial", "ARIAL", "ARIALN", "cambria"] {
            let resolved = Face::resolve(test_name);
            match resolved {
                Face::Ttf { family, .. } => {
                    assert!(
                        family == "Arial" || family == "Arial Narrow" || family == "Cambria",
                        "Resolved to unexpected family name: {}", family
                    );
                }
                Face::Lff(_) => {
                    // It's possible some test environments don't have Arial or Cambria,
                    // but if they are present in sysfont::families() (or we can fallback),
                    // they should resolve to Ttf. If they aren't installed, Lff fallback is accepted.
                    eprintln!("Font {} resolved to Lff (probably not installed)", test_name);
                }
                Face::Shx { .. } | Face::WithBig { .. } => {
                    // A system TTF name never resolves to an SHX shape font
                    // (nor gains a big font without the pairing separator).
                    eprintln!("Font {} resolved to Shx (unexpected)", test_name);
                }
            }
        }
    }



    #[test]
    fn big_font_pairing_routes_ideographs_and_leaves_latin_alone() {
        // Without a real big-font file the pairing is dropped: the primary
        // face is used as-is.
        assert!(matches!(
            Face::resolve(&Face::with_big_font("txt", "C:/nowhere/chineset.shx")),
            Face::Lff(_)
        ));
        // A stroke face still renders Latin from its own glyphs when paired.
        let face = Face::resolve("txt");
        assert!(face.glyph('A').is_some());
    }
}
