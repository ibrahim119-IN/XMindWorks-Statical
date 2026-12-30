//! SHX font search through the TEXT owner: a style naming a font draws it
//! with its own glyphs wherever the search finds it (drawing folder, Support
//! File Search Path, bundled library), FONTALT draws a missing name, and an
//! AutoCAD font name keeps its LFF stand-in.

use codec::CadDocument;

use crate::entities::text::to_render_at_scale;
use crate::entities::text_support::resolve_text_style;
use crate::io::font_repo::{self, font_state_test_lock};
use crate::scene::convert::acad_to_render::RenderObject;
use crate::scene::text::font_face::{Face, CODE_PAGE_SEP};

/// The font a style resolved to, without the drawing's code page the SHX
/// faces carry after it (see `Face::with_code_page`).
fn plain_name(font_name: &str) -> &str {
    font_name.split(CODE_PAGE_SEP).next().unwrap_or_default()
}

/// A drawing whose style `name` names `font` (and `big` as its big font).
fn style_doc(name: &str, font: &str, big: &str) -> CadDocument {
    let mut doc = CadDocument::new();
    let mut style = codec::TextStyle::new(name);
    style.font_file = font.into();
    style.big_font_file = big.into();
    let _ = doc.text_styles.add(style);
    doc
}

/// The strokes a TEXT entity in `style` draws for `value`, through the entity's
/// own render path.
fn rendered(doc: &CadDocument, style: &str, value: &str) -> Vec<Vec<[f32; 2]>> {
    let mut text = codec::entities::Text::new();
    text.value = value.into();
    text.style = style.into();
    text.height = 10.0;
    match to_render_at_scale(&text, doc, 1.0).object {
        RenderObject::Text(runs) => runs.into_iter().flat_map(|run| run.strokes).collect(),
        _ => panic!("a TEXT entity renders as text runs"),
    }
}

fn temp_folder(name: &str) -> crate::test_temp::TempPath {
    let dir = crate::test_temp::TempPath::new(&format!("ocs_text_shx_tests-{name}"));
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn a_style_naming_a_bundled_shx_font_draws_its_library_glyphs() {
    let _guard = font_state_test_lock();
    let doc = style_doc("T6FN_ARAB", "xarab.shx", "");
    let resolved = resolve_text_style("T6FN_ARAB", &doc);
    assert_eq!(plain_name(&resolved.font_name), "bundled:a-rb.shx");
    assert!(matches!(
        Face::resolve(&resolved.font_name),
        Face::Shx { .. }
    ));
    let drawn = rendered(&doc, "T6FN_ARAB", "ABC");
    assert!(!drawn.is_empty(), "the library glyphs have strokes");
    let lff = rendered(
        &style_doc("T6FN_ROMANS", "romans.shx", ""),
        "T6FN_ROMANS",
        "ABC",
    );
    assert_ne!(
        drawn, lff,
        "the bundled font draws its own shapes, not the LFF stand-in"
    );
}

#[test]
fn a_style_naming_a_support_path_font_draws_the_same_shapes_as_the_bundled_copy() {
    let _guard = font_state_test_lock();
    let folder = temp_folder("support-copy");
    let bytes = font_repo::bundled_font_bytes("a-rb.shx").expect("bundled bytes");
    std::fs::write(folder.join("t6fn-support-arab.shx"), bytes).unwrap();
    font_repo::set_support_path(&folder.to_string_lossy());
    let doc = style_doc("T6FN_SUPPORT", "t6fn-support-arab.shx", "");
    let resolved = resolve_text_style("T6FN_SUPPORT", &doc);
    let from_support = rendered(&doc, "T6FN_SUPPORT", "ABC");
    let bundled = rendered(
        &style_doc("T6FN_BUNDLED", "xarab.shx", ""),
        "T6FN_BUNDLED",
        "ABC",
    );
    font_repo::set_support_path("");
    assert!(
        plain_name(&resolved.font_name).ends_with("t6fn-support-arab.shx"),
        "resolved from the support folder: {}",
        resolved.font_name
    );
    assert!(matches!(
        Face::resolve(&resolved.font_name),
        Face::Shx { .. }
    ));
    assert_eq!(from_support, bundled, "the same file draws the same shapes");
}

#[test]
fn a_style_font_in_the_drawing_folder_beats_the_support_path() {
    let _guard = font_state_test_lock();
    let drawing_dir = temp_folder("drawing-first");
    let support = temp_folder("drawing-first-support");
    let bytes = font_repo::bundled_font_bytes("a-rb.shx").expect("bundled bytes");
    std::fs::write(drawing_dir.join("t6fn-beside.shx"), bytes).unwrap();
    std::fs::write(support.join("t6fn-beside.shx"), b"not a font").unwrap();
    font_repo::set_support_path(&support.to_string_lossy());
    let mut doc = style_doc("T6FN_BESIDE", "t6fn-beside.shx", "");
    doc.source_path = Some(
        drawing_dir
            .join("drawing.dwg")
            .to_string_lossy()
            .into_owned(),
    );
    let resolved = resolve_text_style("T6FN_BESIDE", &doc);
    font_repo::set_support_path("");
    assert_eq!(
        std::path::Path::new(plain_name(&resolved.font_name)),
        drawing_dir.join("t6fn-beside.shx").as_path()
    );
}

#[test]
fn a_missing_shx_font_is_drawn_with_fontalt_and_an_autodesk_name_keeps_its_stand_in() {
    let _guard = font_state_test_lock();
    let missing = style_doc("T6FN_MISSING", "t6fn-not-installed.shx", "");
    // AutoCAD's default FONTALT is simplex.shx: its LFF stand-in.
    assert_eq!(
        resolve_text_style("T6FN_MISSING", &missing).font_name,
        "simplex"
    );
    let autodesk = style_doc("T6FN_ROMANS", "romans.shx", "");
    assert_eq!(
        resolve_text_style("T6FN_ROMANS", &autodesk).font_name,
        "romans"
    );

    font_repo::set_font_alt("xarab.shx");
    let with_alt = resolve_text_style("T6FN_MISSING", &missing).font_name;
    let autodesk_with_alt = resolve_text_style("T6FN_ROMANS", &autodesk).font_name;
    font_repo::set_font_alt("");
    assert_eq!(
        plain_name(&with_alt),
        "bundled:a-rb.shx",
        "FONTALT names the substitute"
    );
    assert_eq!(
        autodesk_with_alt, "romans",
        "an Autodesk name keeps its stand-in"
    );
}

#[test]
fn a_style_big_font_pairs_its_bundled_big_font_with_the_primary_face() {
    let _guard = font_state_test_lock();
    let doc = style_doc("T6FN_BIG", "xarab.shx", "hassan.shx");
    let resolved = resolve_text_style("T6FN_BIG", &doc);
    assert!(
        matches!(Face::resolve(&resolved.font_name), Face::WithBig { .. }),
        "the big font pairs with the primary face: {:?}",
        resolved.font_name
    );
}

/// The leftmost point of the text box TEXT `value` in `style` gets, through the
/// box owner (`text_island_box`).
fn box_min_x(doc: &CadDocument, style: &str, value: &str) -> f64 {
    let mut text = codec::entities::Text::new();
    text.value = value.into();
    text.style = style.into();
    text.height = 10.0;
    let corners = crate::entities::text::text_island_box(&text, doc, 1.0).expect("a text box");
    corners.iter().map(|p| p[0]).fold(f64::INFINITY, f64::min)
}

#[test]
fn a_space_in_a_leftward_shx_font_advances_as_the_font_space_shape_does() {
    // AutoCAD 2027 textbox of ar.shx at height 10: "A B" lies 4.615384615 further
    // left than "AB" (the font runs leftward, and its space advances the same
    // way as its letters), and each further space adds the same again.
    let doc = style_doc("T6FN_LEFTWARD", "ar.shx", "");
    let one = box_min_x(&doc, "T6FN_LEFTWARD", "A B") - box_min_x(&doc, "T6FN_LEFTWARD", "AB");
    let two = box_min_x(&doc, "T6FN_LEFTWARD", "A  B") - box_min_x(&doc, "T6FN_LEFTWARD", "A B");
    let autocad = -4.615384615385;
    assert!(
        (one - autocad).abs() <= 1e-6 * autocad.abs(),
        "one space: {one} against AutoCAD {autocad}"
    );
    assert!(
        (two - autocad).abs() <= 1e-6 * autocad.abs(),
        "a second space: {two} against AutoCAD {autocad}"
    );
}

/// The filled triangle vertices TEXT `value` in `style` draws, through the
/// entity's own render path.
fn filled_vertices(doc: &CadDocument, style: &str, value: &str) -> usize {
    let mut text = codec::entities::Text::new();
    text.value = value.into();
    text.style = style.into();
    text.height = 10.0;
    match to_render_at_scale(&text, doc, 1.0).object {
        RenderObject::Text(runs) => runs.iter().map(|run| run.fill_tris.len()).sum(),
        _ => panic!("a TEXT entity renders as text runs"),
    }
}

#[test]
fn a_shx_run_mixing_letters_and_arabic_keeps_the_letters_as_strokes() {
    // A stroke font draws every character of its own run, so its letters stay
    // strokes beside a character no system font is asked for (A2-001).
    let _guard = font_state_test_lock();
    let doc = style_doc("T6FN_MIXED", "xarab.shx", "");
    let letters = rendered(&doc, "T6FN_MIXED", "AB");
    let mixed = rendered(&doc, "T6FN_MIXED", "AB\u{0627}");
    assert!(!letters.is_empty(), "the letters have strokes");
    assert!(
        letters.iter().all(|stroke| mixed.contains(stroke)),
        "every stroke of the letters is still drawn in the mixed run"
    );
    assert_eq!(
        filled_vertices(&doc, "T6FN_MIXED", "AB\u{0627}"),
        0,
        "the SHX run has no filled outline"
    );
}

/// The ink box TEXT `ch` gets in the SHX font `font` at `height` (text box of
/// the glyph, as the layout measures it).
fn ink_box(font: &str, ch: &str, height: f32) -> [f64; 4] {
    let b = crate::entities::text_support::text_local_bounds(font, ch, height, 1.0, 0.0)
        .expect("an ink box");
    [
        f64::from(b.ink_min[0]),
        f64::from(b.ink_min[1]),
        f64::from(b.ink_max[0]),
        f64::from(b.ink_max[1]),
    ]
}

/// Asserts the box of `ch` equals AutoCAD 2027's `textbox` to 1e-6 relative.
fn assert_textbox(font: &str, ch: &str, height: f32, autocad: [f64; 4]) {
    let got = ink_box(font, ch, height);
    for (g, e) in got.iter().zip(autocad.iter()) {
        assert!(
            (g - e).abs() <= 1e-6 * e.abs().max(1.0),
            "{ch} in {font} at height {height}: {got:?} against AutoCAD {autocad:?}"
        );
    }
}

/// AutoCAD 2027 measures the `[` ink bottom in a4 at height 10 as -3.4375. (The
/// `c` glyph's -3.75 above is a different glyph; the bottom of `[` is its
/// subshape circle.)
#[test]
fn a4_bracket_ink_bottom_matches_autocad_2027() {
    let ink = ink_box("bundled:a4.shx", "[", 10.0);
    assert!(
        (ink[1] + 3.4375).abs() < 1e-5,
        "[ in a4 at height 10 has its bottom at {} against AutoCAD -3.4375",
        ink[1]
    );
}

#[test]
fn a_rb_glyph_textboxes_match_autocad_2027() {
    // AutoCAD 2027 textbox at height 10, full precision.
    let font = "bundled:a-rb.shx";
    assert_textbox(
        font,
        "A",
        10.0,
        [
            -18.39606299212599,
            -7.132283464566926,
            0.481496062992125,
            12.6,
        ],
    );
    assert_textbox(
        font,
        "B",
        10.0,
        [
            -8.890551181102361,
            -0.543307086614174,
            1.808267716535437,
            13.1,
        ],
    );
    assert_textbox(
        font,
        "C",
        10.0,
        [
            -7.586614173228346,
            -5.681889763779528,
            0.709448818897635,
            9.987007874015747,
        ],
    );
    assert_textbox(
        font,
        "D",
        10.0,
        [
            -10.15433070866142,
            -5.650393700787398,
            0.729527559055118,
            5.129527559055119,
        ],
    );
    assert_textbox(
        font,
        "G",
        10.0,
        [
            -10.69606299212598,
            -6.644094488188981,
            0.541732283464564,
            13.1,
        ],
    );
    assert_textbox(
        font,
        "Q",
        10.0,
        [
            -18.99606299212598,
            -7.132283464566927,
            1.604724409448820,
            11.4,
        ],
    );
}

#[test]
fn a4_ar_and_arab_iso_glyph_textboxes_match_autocad_2027() {
    assert_textbox(
        "bundled:a4.shx",
        "A",
        10.0,
        [-10.0, -5.0, 0.258883476483183, 8.4375],
    );
    assert_textbox("bundled:a4.shx", "c", 10.0, [-5.0, -3.75, 0.0, 6.25]);
    assert_textbox(
        "bundled:ar.shx",
        "A",
        10.0,
        [-2.307692307692308, 0.0, 0.0, 8.076923076923076],
    );
    assert_textbox(
        "bundled:arab-iso.shx",
        "A",
        10.0,
        [
            -13.33333333333333,
            -3.333333333333334,
            0.0,
            10.27777777777778,
        ],
    );
}

/// A one-glyph shape font for `code`: `spec` is the glyph's bytecode.
/// Writes a font with `shapes` into its own temp folder. The folder is returned with the path and
/// is removed when it is dropped, so the caller keeps it for the length of the test.
fn synthetic_shx(name: &str, shapes: &[(u8, &[u8])]) -> (crate::test_temp::TempPath, String) {
    let mut body = Vec::new();
    let mut blobs = Vec::new();
    let mut all: Vec<(u16, Vec<u8>)> = vec![(0, vec![9, 0, 0, 0])];
    for (code, spec) in shapes {
        all.push((u16::from(*code), spec.to_vec()));
    }
    for (num, spec) in &all {
        let mut blob = vec![0u8];
        blob.extend_from_slice(spec);
        blobs.push((*num, blob));
    }
    let first = blobs.first().map_or(0, |(n, _)| *n);
    let last = blobs.last().map_or(0, |(n, _)| *n);
    body.extend_from_slice(&first.to_le_bytes());
    body.extend_from_slice(&last.to_le_bytes());
    body.extend_from_slice(&(blobs.len() as u16).to_le_bytes());
    for (num, blob) in &blobs {
        body.extend_from_slice(&num.to_le_bytes());
        body.extend_from_slice(&(blob.len() as u16).to_le_bytes());
    }
    for (_, blob) in &blobs {
        body.extend_from_slice(blob);
    }
    let mut bytes = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
    bytes.extend_from_slice(&body);
    let dir = temp_folder(&format!("synthetic-{name}"));
    let path = dir.join(name);
    std::fs::write(&path, bytes).unwrap();
    let text = path.to_string_lossy().into_owned();
    (dir, text)
}

#[test]
fn octant_arc_textboxes_follow_the_bulge_rule_and_the_full_circle_above_a_half_turn() {
    // Octant arcs of radius 10, read from AutoCAD 2027 at height 9 (font units).
    // Flags: bit 7 clockwise, bits 4-6 start octant, bits 0-2 octant count.
    let (_font_folder, path) = synthetic_shx(
        "t6fn2-octant.shx",
        &[
            (65, &[0x0A, 10, 0x01, 0x00]), // start 0, one octant ccw
            (66, &[0x0A, 10, 0x02, 0x00]), // two octants ccw
            (80, &[0x0A, 10, 0x81, 0x00]), // one octant cw
            (91, &[0x0A, 10, 0x72, 0x00]), // start 7, two octants ccw
            (68, &[0x0A, 10, 0x04, 0x00]), // four octants (a half turn)
            (69, &[0x0A, 10, 0x05, 0x00]), // five octants: the circle's box
        ],
    );
    assert_textbox(
        &path,
        "A",
        9.0,
        [
            -2.928932188134537,
            0.0,
            0.703261419180132,
            7.362368229583650,
        ],
    );
    assert_textbox(
        &path,
        "B",
        9.0,
        [-10.0, 0.0, 2.071067811865481, 12.07106781186549],
    );
    assert_textbox(
        &path,
        "P",
        9.0,
        [
            -2.928932188134439,
            -7.362368229583532,
            0.703261419180112,
            0.0,
        ],
    );
    assert_textbox(
        &path,
        "[",
        9.0,
        [0.0, 0.0, 2.928932188134548, 14.14213562373101],
    );
    assert_textbox(&path, "D", 9.0, [-20.0, 0.0, 0.0, 10.0]);
    assert_textbox(&path, "E", 9.0, [-20.0, -10.0, 0.0, 10.0]);
}

#[test]
fn bulge_arc_textboxes_follow_the_bulge_rule() {
    // Bulge segments read from AutoCAD 2027 at height 9: a semicircle along +X,
    // and a diagonal arc (chord 45 up, 7 across) with bulge 40/127.
    let (_font_folder, path) = synthetic_shx(
        "t6fn2-bulge.shx",
        &[
            (65, &[0x0C, 10, 0, 0x7F, 0x00]),
            (66, &[0x0C, 7, 45, 40, 0x00]),
            (67, &[0x0C, 10, 10, 64, 0x00]),
        ],
    );
    assert_textbox(&path, "A", 9.0, [0.0, -5.0, 10.0, 0.0]);
    assert_textbox(
        &path,
        "B",
        9.0,
        [-0.0, -1.102362204724415, 14.08661417322834, 45.0],
    );
    assert_textbox(
        &path,
        "C",
        9.0,
        [-0.0, -2.519685039370080, 12.51968503937008, 10.0],
    );
}

#[test]
fn a_character_the_shx_font_lacks_is_drawn_as_its_question_mark_placeholder() {
    // AutoCAD 2027 (height 10): in a4 a missing letter is the `?` shape (its box
    // and advance: "ABA" boxes like "A?A"); a-rb has no `?`, so a missing character
    // is no ink and no advance ("A!A" boxes like "AA").
    let missing = ink_box("bundled:a4.shx", "B", 10.0);
    assert_textbox(
        "bundled:a4.shx",
        "?",
        10.0,
        [-8.75, 0.0, 0.258883476483185, 10.0],
    );
    assert_eq!(missing, ink_box("bundled:a4.shx", "?", 10.0));
    let aba = ink_box("bundled:a4.shx", "ABA", 10.0);
    let a_q_a = ink_box("bundled:a4.shx", "A?A", 10.0);
    assert_eq!(aba, a_q_a, "the placeholder advances as `?` does");
    assert_textbox(
        "bundled:a4.shx",
        "A?A",
        10.0,
        [-33.75, -5.0, 0.258883476483183, 10.0],
    );
    let aa = ink_box("bundled:a-rb.shx", "AA", 10.0);
    assert_eq!(ink_box("bundled:a-rb.shx", "A!A", 10.0), aa);
    assert_textbox(
        "bundled:a-rb.shx",
        "AA",
        10.0,
        [
            -40.89606299212602,
            -7.132283464566926,
            0.481496062992125,
            12.6,
        ],
    );
    assert!(
        crate::entities::text_support::text_local_bounds("bundled:a-rb.shx", "!", 10.0, 1.0, 0.0)
            .is_none(),
        "a missing character with no `?` shape has no ink"
    );
}

#[test]
fn an_inline_shx_font_code_is_searched_in_the_drawing_folder_as_a_style_is() {
    // MTEXT `\f<name>.shx;` resolves like a style's font: the drawing's folder
    // first, then the bundled library; a name nothing answers to is FONTALT's glyph.
    use crate::entities::text_support::{adapt_mtext_paragraphs_in, MTextRunKind};
    let _guard = font_state_test_lock();
    let drawing_dir = temp_folder("inline-drawing");
    let bytes = font_repo::bundled_font_bytes("a4.shx").expect("bundled bytes");
    std::fs::write(drawing_dir.join("t6fn2-inline.shx"), bytes).unwrap();
    let first_font = |value: &str, dir: Option<&std::path::Path>| -> String {
        let lines = adapt_mtext_paragraphs_in(value, 10.0, true, dir);
        for line in &lines {
            for run in &line.runs {
                if let MTextRunKind::Glyphs(_) = &run.kind {
                    return run.state.font.clone().unwrap_or_default();
                }
            }
        }
        panic!("no glyph run in {value:?}");
    };
    let beside = drawing_dir.join("t6fn2-inline.shx");
    assert_eq!(
        first_font("\\ft6fn2-inline.shx;A", Some(&drawing_dir)),
        beside.to_string_lossy(),
        "the drawing's folder wins over the bundled library"
    );
    assert_eq!(
        first_font("\\fa4.shx;A", Some(&drawing_dir)),
        "bundled:a4.shx",
        "a bundled name resolves to the library font"
    );
    assert_eq!(
        first_font("\\ft6fn2-inline.shx;A", None),
        "simplex",
        "without a drawing folder the missing name takes FONTALT (simplex.shx)"
    );
}
