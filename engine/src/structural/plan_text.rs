//! The one reader of typed sizes and plan labels (plan step 4).
//!
//! An engineer's drawing writes one thing many ways: `B2 (200X700)` in a Latin font,
//! `ك١ (٦٠×٢٠)` in an Arabic one, `(٣٧×١٠٠) ك٦` with the mark after the section, `ك 2 (40*32)`
//! typed on a keyboard that has no `×`. Every reader of a size or a label goes through this
//! module, so a form read in one place is read in every place:
//!
//! - [`normalize`] turns the forms other keyboards and fonts write into the one form the
//!   readers know: the digits, the times and diameter signs, the Arabic letter forms and the
//!   invisible marks. It leaves plain ASCII text exactly as it is, so a reader that took
//!   ASCII text before takes it the same way now. The one number reader,
//!   [`super::units::parse_number`], reads every typed value in this form, so a single
//!   value (Width, Depth, a properties row) is read as a side of a typed size is.
//! - [`parse_size`] reads a typed `W x D`, the size the COLUMN and BEAM prompts take.
//! - [`parse_label`] reads a plan label: the mark with its prefix and number, the section's
//!   numbers in the order written, the upper height after `UP` and the unit written.
//! - [`decode_keyboard_font`] reads a text written in a keyboard-mapped Arabic SHX font, whose
//!   Latin keys draw Arabic letters, as the letters it shows. It runs before [`normalize`].
//! - [`parse_bars`] reads the bars, ties or stirrups a schedule cell writes: the count, the
//!   diameter sign, the diameter, the spacing and the per-metre mark.
//!
//! Pure text: no drawing and no prompt. There is no regex crate, so each grammar is a small
//! hand-written scanner. A reader reports what is written and never guesses: a foreign
//! prefix such as `ك` is kept as text (which of our kinds it stands for is decided where the
//! plan is read, with the engineer), the sides keep their written order (which one is the
//! width is decided against the measured element), and a label with no unit written has no
//! unit here (the unit of a plan read is decided for the whole read).

use super::marks::{is_mark_letter, LabelUnit, MarkKey, MarkName, Prefix, MARK_SEPARATORS};
use super::rebar::PHI;
use super::units::parse_number;

/// The multiplication sign `×` (U+00D7): what every times sign becomes, and between two
/// numbers the capital `X` the readers split a section at.
const TIMES: char = '\u{00D7}';

/// The word that brings an inverted beam's upper height: `IB1 (250X600 UP 500)`.
const UP: &str = "UP";

/// The Arabic thousands separator `٬` (U+066C): it parts the thousands of one number and is
/// never a decimal mark.
const THOUSANDS: char = '\u{066C}';

/// The digits a thousands separator stands before, exactly: `١٬٢٠٠` is 1200. A separator
/// with another count after it parts no thousands, so it is left in the text and the number
/// is not read, rather than guessed.
const THOUSANDS_GROUP: usize = 3;

/// The Arabic Presentation Forms-B letters (U+FE80 to U+FEF4), the shaped glyphs some fonts
/// store in place of the letters: each run of forms (isolated, final, initial, medial) and
/// the letter it is, in the block's own order from U+FE80.
const FORMS_B: [(u32, char); 36] = [
    (1, '\u{0621}'),
    (2, '\u{0622}'),
    (2, '\u{0623}'),
    (2, '\u{0624}'),
    (2, '\u{0625}'),
    (4, '\u{0626}'),
    (2, '\u{0627}'),
    (4, '\u{0628}'),
    (2, '\u{0629}'),
    (4, '\u{062A}'),
    (4, '\u{062B}'),
    (4, '\u{062C}'),
    (4, '\u{062D}'),
    (4, '\u{062E}'),
    (2, '\u{062F}'),
    (2, '\u{0630}'),
    (2, '\u{0631}'),
    (2, '\u{0632}'),
    (4, '\u{0633}'),
    (4, '\u{0634}'),
    (4, '\u{0635}'),
    (4, '\u{0636}'),
    (4, '\u{0637}'),
    (4, '\u{0638}'),
    (4, '\u{0639}'),
    (4, '\u{063A}'),
    (4, '\u{0641}'),
    (4, '\u{0642}'),
    (4, '\u{0643}'),
    (4, '\u{0644}'),
    (4, '\u{0645}'),
    (4, '\u{0646}'),
    (4, '\u{0647}'),
    (2, '\u{0648}'),
    (2, '\u{0649}'),
    (4, '\u{064A}'),
];

/// The second letter of the four lam-alef ligatures (U+FEF5 to U+FEFC, two forms each):
/// lam with alef madda, hamza above, hamza below, and plain alef.
const LAM_ALEF: [char; 4] = ['\u{0622}', '\u{0623}', '\u{0625}', '\u{0627}'];

/// The text in the one form the readers know. In order of the characters:
///
/// - Arabic-Indic (U+0660 to U+0669) and Eastern Arabic-Indic (U+06F0 to U+06F9) digits
///   become ASCII digits and the Arabic decimal separator `٫` a point. The Arabic thousands
///   separator `٬` is removed where it parts the thousands of a number (a digit before it
///   and [`THOUSANDS_GROUP`] digits after it: `١٬٢٠٠` is `1200`); anywhere else it stays, so
///   the number is not read. The Arabic comma `،` is a list separator, not a decimal mark,
///   and stays as it is.
/// - The times signs `×` `✕` `✖` `⨯` become `×`, and a `×` between two numbers (spaces
///   allowed) becomes the capital `X`: `٦٠×٢٠` is `60X20`. The asterisk forms `∗` `﹡` `＊`
///   become `*`. The ASCII `x` and `*` are left as they are: a typed value may be arithmetic
///   (`2*15x70` is 30 by 70), so which one is the size sign is the reader's decision.
/// - The diameter signs `∅` `Ø` `ø` `φ` `ϕ` `⌀` become our `Φ`.
/// - Arabic letter forms become the letter: the Persian kaf `ک` (and the swash kaf) is `ك`,
///   the Persian yeh `ی` and the alef maksura `ى` are `ي`, and the presentation forms (the
///   shaped glyphs of U+FE80 to U+FEFC, the keheh and Farsi yeh of U+FB8E to U+FBFF) are
///   their letters, a lam-alef ligature the two letters.
/// - The marks that are not letters are removed: the tatweel and the harakat, the bidi
///   controls (U+200E, U+200F, U+202A to U+202E, U+2066 to U+2069, U+061C), the zero-width
///   characters and the soft hyphen. Every other space character becomes a plain space.
///
/// Plain ASCII text comes out exactly as it went in.
pub fn normalize(text: &str) -> String {
    let mut chars: Vec<char> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\u{0660}'..='\u{0669}' => chars.push(ascii_digit(ch, 0x0660)),
            '\u{06F0}'..='\u{06F9}' => chars.push(ascii_digit(ch, 0x06F0)),
            '\u{066B}' => chars.push('.'),
            '\u{00D7}' | '\u{2715}' | '\u{2716}' | '\u{2A2F}' => chars.push(TIMES),
            '\u{2217}' | '\u{FE61}' | '\u{FF0A}' => chars.push('*'),
            '\u{2205}' | '\u{00D8}' | '\u{00F8}' | '\u{03C6}' | '\u{03D5}' | '\u{2300}' => {
                chars.push(PHI)
            }
            '\u{00A0}' | '\u{1680}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => {
                chars.push(' ')
            }
            ch if invisible(ch) => {}
            '\u{FEF5}'..='\u{FEFC}' => {
                chars.push('\u{0644}');
                chars.push(LAM_ALEF[(ch as usize - 0xFEF5) / 2]);
            }
            '\u{FE80}'..='\u{FEF4}' => chars.push(letter(presented(ch))),
            '\u{FB8E}'..='\u{FB91}' => chars.push('\u{0643}'),
            '\u{FBFC}'..='\u{FBFF}' => chars.push('\u{064A}'),
            ch => chars.push(letter(ch)),
        }
    }
    (0..chars.len())
        .filter_map(|index| match chars[index] {
            TIMES if between_numbers(&chars, index) => Some('X'),
            THOUSANDS if parts_thousands(&chars, index) => None,
            ch => Some(ch),
        })
        .collect()
}

/// Whether the thousands separator at `index` parts the thousands of one number: a digit
/// right before it and exactly [`THOUSANDS_GROUP`] digits right after it.
fn parts_thousands(chars: &[char], index: usize) -> bool {
    let digit = |at: usize| chars.get(at).is_some_and(char::is_ascii_digit);
    index > 0
        && digit(index - 1)
        && (1..=THOUSANDS_GROUP).all(|step| digit(index + step))
        && !digit(index + THOUSANDS_GROUP + 1)
}

/// The ASCII digit of an Arabic digit, `zero` being the code of the block's zero.
fn ascii_digit(ch: char, zero: u32) -> char {
    char::from(b'0' + (ch as u32 - zero) as u8)
}

/// The one letter an Arabic letter form is read as: the Persian kaf and the swash kaf are
/// the kaf, the Persian yeh and the alef maksura are the yeh. Every other character is
/// itself.
fn letter(ch: char) -> char {
    match ch {
        '\u{06A9}' | '\u{06AA}' => '\u{0643}',
        '\u{06CC}' | '\u{0649}' => '\u{064A}',
        ch => ch,
    }
}

/// The letter a presentation form of U+FE80 to U+FEF4 is (see [`FORMS_B`]).
fn presented(ch: char) -> char {
    let mut offset = ch as u32 - 0xFE80;
    for (count, base) in FORMS_B {
        if offset < count {
            return base;
        }
        offset -= count;
    }
    ch
}

/// Whether `ch` is a mark with no letter in it: a bidi control, a zero-width character,
/// the soft hyphen, the tatweel or an Arabic diacritic (harakat, Quranic marks, and their
/// presentation forms at U+FE70 to U+FE7F).
fn invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}'
            | '\u{061C}'
            | '\u{180E}'
            | '\u{200B}'..='\u{200F}'
            | '\u{202A}'..='\u{202E}'
            | '\u{2060}'..='\u{2064}'
            | '\u{2066}'..='\u{2069}'
            | '\u{FEFF}'
            | '\u{0640}'
            | '\u{0610}'..='\u{061A}'
            | '\u{064B}'..='\u{065F}'
            | '\u{0670}'
            | '\u{06D6}'..='\u{06DC}'
            | '\u{06DF}'..='\u{06E4}'
            | '\u{06E7}'..='\u{06E8}'
            | '\u{06EA}'..='\u{06ED}'
            | '\u{FE70}'..='\u{FE7F}'
    )
}

/// Whether the character at `index` stands between two numbers: the nearest character
/// before it that is not a space is a digit, and the nearest after it is a digit or a
/// decimal point or comma before one (`,80` as a dimension writes 0.80).
fn between_numbers(chars: &[char], index: usize) -> bool {
    let before = chars[..index].iter().rev().find(|ch| !ch.is_whitespace());
    let mut after = chars[index + 1..].iter().copied().skip_while(|ch| ch.is_whitespace());
    let number_after = match after.next() {
        Some(ch) if ch.is_ascii_digit() => true,
        Some('.' | ',') => after.next().is_some_and(|ch| ch.is_ascii_digit()),
        _ => false,
    };
    before.is_some_and(char::is_ascii_digit) && number_after
}

/// The font files (their stems) that draw Arabic letters on the keys of a Latin keyboard: the
/// text stored is the keys typed, `U 1`, and the drawing shows the letters, `ع 1`. The four
/// files are one font under four names.
pub const KEYBOARD_FONTS: [&str; 4] = ["xarb", "xarb1", "sosa", "sosa-5"];

/// The glyphs of the xarb font that a text stores as a character outside the keys (code 0xA7 `§`,
/// and code 0xCA, which a text in the Arabic code page holds as `ت`) and what the font draws
/// for them: the forms of KAF; code 0x8C `Œ` is the initial HEH and code 0x8D `چ` the final heh
/// (teh marbuta). Checked against the font file's own glyphs (`XARB.SHX`), not guessed.
const XARB_GLYPHS: [(char, &str); 4] = [('\u{00A7}', "ك"), ('\u{062A}', "ك"), ('\u{0152}', "ه"), ('\u{0686}', "ة")];

/// The keys of a keyboard-mapped font and what they draw: the Arabic keyboard layout, with the
/// shifted keys these fonts give their own letters, and the codes above the keys at which the
/// font draws the diameter sign. Every key not listed is drawn as itself.
const KEYBOARD_MAP: [(char, &str); 66] = [
    // The diameter sign is drawn at code 232, which a text stores as `è` (and `%%232` writes),
    // and at code 237, which a drawing saved in the Arabic code page stores as `ي`. The letter
    // `ي` itself is typed on its key, `d`.
    ('\u{00E8}', "\u{03A6}"),
    ('\u{064A}', "\u{03A6}"),
    ('q', "ض"),
    ('w', "ص"),
    ('e', "ث"),
    ('r', "ق"),
    ('t', "ف"),
    ('y', "غ"),
    ('u', "ع"),
    ('i', "ه"),
    ('o', "خ"),
    ('p', "ح"),
    ('[', "ج"),
    (']', "د"),
    ('a', "ش"),
    ('s', "س"),
    ('d', "ي"),
    ('f', "ب"),
    ('g', "ل"),
    ('h', "ا"),
    ('j', "ت"),
    ('k', "ن"),
    ('l', "م"),
    (';', "ك"),
    ('\'', "ط"),
    ('z', "ئ"),
    ('x', "ء"),
    ('c', "ؤ"),
    ('v', "ر"),
    ('b', "لا"),
    ('n', "ى"),
    ('m', "ة"),
    (',', "و"),
    ('.', "ز"),
    ('/', "ظ"),
    ('`', "ذ"),
    ('H', "أ"),
    ('G', "ل"),
    ('P', "ح"),
    ('I', "ة"),
    ('{', "ج"),
    ('}', "د"),
    (':', "ك"),
    ('J', "ت"),
    ('D', "ى"),
    ('B', "لا"),
    ('>', "ز"),
    ('V', "ر"),
    ('U', "ع"),
    ('W', "ص"),
    ('T', "ف"),
    ('L', "م"),
    ('F', "ب"),
    ('K', "ن"),
    ('R', "ق"),
    ('M', "ة"),
    ('Q', "ض"),
    ('A', "ش"),
    ('S', "س"),
    ('E', "ث"),
    ('Y', "غ"),
    ('O', "خ"),
    ('N', "ى"),
    ('C', "ؤ"),
    ('X', "ء"),
    ('Z', "ئ"),
];

/// A text read through a keyboard-mapped font ([`decode_keyboard_font`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decoded {
    /// The letters the font draws, every character it does not map kept as written.
    pub text: String,
    /// The characters outside the ASCII keys that the map does not hold, each once, in the
    /// order met: the font draws them with glyphs of its own that are not known here, so they
    /// are shown raw and the review lists them, never guessed.
    pub unmapped: Vec<char>,
}

/// The text as a keyboard-mapped Arabic SHX font draws it; `None` when `font` (a font file
/// stem, any case) is not one of [`KEYBOARD_FONTS`]. The font is known by its file only, never
/// by a style name, which an office names as it likes. Digits are never mapped, and a `.` or
/// `,` with a digit on each side is a decimal mark and is kept (`0.80`); every other ASCII
/// character outside the map is kept as it is. A code the font draws as the diameter sign reads
/// as our `Φ`, so `4 è 14` in this font is `4 Φ 14`. The map is the keyboard layout these fonts
/// are typed on; it is not checked against the glyphs of the font file.
pub fn decode_keyboard_font(font: &str, text: &str) -> Option<Decoded> {
    let font = font.trim().to_lowercase();
    if !KEYBOARD_FONTS.contains(&font.as_str()) {
        return None;
    }
    let chars: Vec<char> = text.chars().collect();
    let digit = |at: Option<usize>| at.and_then(|at| chars.get(at)).is_some_and(char::is_ascii_digit);
    let mut decoded = Decoded {
        text: String::with_capacity(text.len() * 2),
        unmapped: Vec::new(),
    };
    for (index, &ch) in chars.iter().enumerate() {
        let decimal = matches!(ch, '.' | ',') && digit(index.checked_sub(1)) && digit(Some(index + 1));
        let glyph = XARB_GLYPHS.iter().find(|(glyph, _)| *glyph == ch);
        match KEYBOARD_MAP.iter().find(|(key, _)| *key == ch).or(glyph) {
            Some((_, letters)) if !decimal => decoded.text.push_str(letters),
            _ => {
                if !ch.is_ascii() && !decoded.unmapped.contains(&ch) {
                    decoded.unmapped.push(ch);
                }
                decoded.text.push(ch);
            }
        }
    }
    Some(decoded)
}

/// A typed size `W x D`: its two sides in the order typed, each the number it is (read as
/// every typed number is, by `units::parse_number`: an expression is evaluated and a decimal comma
/// read as a point) or, when it is not one, its text trimmed, for the refusal to name. The
/// text is read in its normal form ([`normalize`]): `٣٠×٦٠` is 30 by 60. The sign is the
/// first `x` or `X`, or else a single `*`: while the text has an `x`, a `*` is the product it
/// always was (`2*15x70` is 30 by 70), and `30*60*2` with no `x` says no one size. `None`
/// when the text has no sign. The range of a side is the caller's to check, in its unit.
pub fn parse_size(text: &str) -> Option<[Result<f64, String>; 2]> {
    let text = normalize(text);
    let (first, second) = match text.split_once(['x', 'X']) {
        Some(sides) => sides,
        None if text.matches('*').count() == 1 => text.split_once('*')?,
        None => return None,
    };
    let side = |typed: &str| parse_number(typed).ok_or_else(|| typed.trim().to_owned());
    Some([side(first), side(second)])
}

/// What a bars, ties or stirrups text says, as written: `12Φ16`, `6 Ø 14 mm`, `Φ10@150`,
/// `Ø10@20cm`, `Ø12/150`, `Φ10@150/200`, `2 X 10 Ø 10 mm /m`, `02-P14`, `T16@150`. Nothing is
/// checked against a code or a range: the reader of the cell does that, in its own terms.
#[derive(Debug, Clone, PartialEq)]
pub struct Bars {
    /// The `n` of a leading `n X`: closed ties, `n` of them around the bars.
    pub closed: Option<u32>,
    /// The number written before the diameter sign: the bars, or the ties per metre.
    pub count: Option<u32>,
    /// The count is written `n-` (`02-P14`, `2-P8@110`): legs or closed ties, which the text
    /// does not tell; the engineer is asked.
    pub dash: bool,
    /// The glyph read as the diameter sign, in its normal form (`Φ`, `P`, `T`, or a glyph of a
    /// font not known here, kept as it is); empty when the diameter is written with no sign
    /// (`16@150`).
    pub sign: String,
    /// The bar diameter, mm (an `mm` written after it is read with it).
    pub diameter: f64,
    /// The spacing after `@`, or after `/` right after a signed diameter (`Φ12/150`): mm when a
    /// unit is written with it (`@20cm` is 200), else the number as written.
    pub spacing: Option<f64>,
    /// The second spacing of a zone pair, `Φ10@150/200`, read as the first is: the two zones
    /// in the order written. Which zone is the ends' is the cell's reader's to decide.
    pub second_spacing: Option<f64>,
    /// The count is per metre: `/m`, `/ m`, `/m'`, `/م`, `\ م` or `\ L` written after the diameter.
    pub per_metre: bool,
    /// What else the text writes, word by word (`(STIRRUPS)@1ST&LAST`, `METER`), for the review:
    /// a text whose words are not empty says more than was read.
    pub words: Vec<String>,
    /// The face a slab bar or mesh text writes after its bars: `B` or `T`, as `T16@150-T`, `T16@150 B`, a per-metre
    /// `6Ø16/m B`; `None` when none is written.
    pub side: Option<char>,
    /// The length written as `L=4500` after the bars, mm: a number with a unit (`mm`, `cm`, `m`) is read in it, a bare
    /// number of 100 or more is millimetres; a bare number under 100 is not read (it stays in the words).
    pub length_mm: Option<f64>,
}

/// A bars, ties or stirrups text read:
/// `[n X] [count[-]] sign diameter [mm] [@ spacing [unit] [/ spacing [unit]]]`, then the
/// per-metre mark and the words in any order. The text is read in its normal form
/// ([`normalize`]), Latin letters in capitals, so every diameter sign a font writes (`Ø`, `⌀`,
/// `φ`, and a keyboard font's own codes, [`decode_keyboard_font`]) is `Φ`; a letter an office
/// types as the sign (`P`, `T`, `Y`) is kept as the glyph it is. The sign is any one glyph
/// that is not a digit, a space, `@`, `-`, `.`, `,`, `/`, `\`, `X` or `×`, between the count
/// and the diameter, or before the diameter when there is no count; so a leading `n X` is
/// always closed ties, never a count and a sign. A diameter is written in millimetres, so
/// `mm` after it is read with it and any other unit is left in the words. A diameter with no
/// sign needs a spacing after `@` (`16@150`). The spacing is a number after `@`, or after `/`
/// right after a signed diameter (`Φ12/150`), spaces allowed around the sign, with its unit
/// word if one is written (`@20cm`, `@ 150 mm`); a second number after `/` is the other zone
/// (`@150/200`), and a unit written after the pair alone serves both. `@` followed by
/// anything else is kept in the words with what follows it. The per-metre mark is `/` or `\`
/// then the metre, a piece of its own ended by a space, `(` or the end of the text. A text
/// that writes a further bar group after `+` (`8Φ16+4Φ12`) is refused with its reason: a text
/// is read as one group, never as its first group alone. Only a cell under a bars, ties or stirrups header is read
/// this way, never a plan label.
pub fn parse_bars(text: &str) -> Result<Bars, String> {
    let refused = || {
        format!(
            "\"{}\" is not a bar text: write the count, the diameter sign and the diameter (12\u{03A6}16), with @ and the spacing for ties (\u{03A6}10@150)",
            text.trim()
        )
    };
    let chars: Vec<char> = normalize(text).to_ascii_uppercase().chars().collect();
    let mut at = 0;
    skip_spaces(&chars, &mut at);
    let mut closed = None;
    let start = at;
    if let Some(count) = bar_count(&chars, &mut at) {
        skip_spaces(&chars, &mut at);
        if matches!(chars.get(at), Some(&'X' | &TIMES)) {
            at += 1;
            closed = Some(count);
            skip_spaces(&chars, &mut at);
        } else {
            at = start;
        }
    }
    let mut count = None;
    let mut dash = false;
    let lead = at;
    let (sign, diameter) = match bar_number(&chars, &mut at) {
        Some(written) => {
            let lead_end = at;
            skip_spaces(&chars, &mut at);
            if chars.get(at) == Some(&'-') {
                dash = true;
                at += 1;
                skip_spaces(&chars, &mut at);
            }
            match chars.get(at).copied() {
                Some(glyph) if diameter_sign(glyph) => {
                    let mut end = lead;
                    count = Some(bar_count(&chars, &mut end).filter(|_| end == lead_end).ok_or_else(refused)?);
                    at += 1;
                    skip_spaces(&chars, &mut at);
                    (glyph.to_string(), bar_number(&chars, &mut at).ok_or_else(refused)?)
                }
                Some('@') if !dash && closed.is_none() => (String::new(), written),
                _ => return Err(refused()),
            }
        }
        None => match chars.get(at).copied() {
            Some(glyph) if diameter_sign(glyph) => {
                at += 1;
                skip_spaces(&chars, &mut at);
                (glyph.to_string(), bar_number(&chars, &mut at).ok_or_else(refused)?)
            }
            _ => return Err(refused()),
        },
    };
    if diameter <= 0.0 {
        return Err(refused());
    }
    if let Some((LabelUnit::Millimetres, end)) = written_unit(&chars, at) {
        at = end;
    }
    let signs: &[char] = if sign.is_empty() { &['@'] } else { &['@', '/'] };
    let (mut spacing, mut second_spacing) = (None, None);
    if let Some((first, first_unit, end)) = spacing_at(&chars, at, signs) {
        at = end;
        let second = spacing_at(&chars, at, &['/']);
        if let Some((_, _, end)) = second {
            at = end;
        }
        // A unit written after the pair alone serves both numbers: `@15/20 cm`.
        let second_unit = second.and_then(|(_, unit, _)| unit);
        let in_mm = |value: f64, unit: Option<LabelUnit>| unit.map_or(value, |unit| value * unit.millimetres());
        spacing = Some(in_mm(first, first_unit.or(second_unit)));
        second_spacing = second.map(|(value, unit, _)| in_mm(value, unit.or(first_unit)));
    }
    let mut per_metre = false;
    let mut side = None;
    let mut length_mm = None;
    let mut words = Vec::new();
    loop {
        skip_spaces(&chars, &mut at);
        if at >= chars.len() {
            break;
        }
        if let Some(end) = per_metre_end(&chars, at) {
            per_metre = true;
            at = end;
            continue;
        }
        if let Some((face, end)) = side_at(&chars, at) {
            side = Some(face);
            at = end;
            continue;
        }
        if let Some((value, end)) = length_at(&chars, at) {
            length_mm = Some(value);
            at = end;
            continue;
        }
        if chars[at] == '+' {
            // The group after the `+` is read up to the next `+`, so a third group is met too.
            let next: String = chars[at + 1..].iter().take_while(|ch| **ch != '+').collect();
            if parse_bars(&next).is_ok() {
                let rest: String = chars[at + 1..].iter().collect();
                let first: String = chars[..at].iter().collect();
                return Err(format!(
                    "\"{}\" writes more than one bar group, {} and then {}: a text is read as one group, never as its first alone",
                    text.trim(),
                    first.trim(),
                    rest.trim()
                ));
            }
        }
        let word = at;
        while chars.get(at).is_some_and(|ch| !ch.is_whitespace()) {
            at += 1;
        }
        words.push(chars[word..at].iter().collect());
    }
    if spacing.is_none() && sign.is_empty() {
        return Err(refused());
    }
    Ok(Bars {
        closed,
        count,
        dash,
        sign,
        diameter,
        spacing,
        second_spacing,
        per_metre,
        words,
        side,
        length_mm,
    })
}

/// The face a word names in a slab's bar or mesh text: `علوي` and `علوية` (top), `سفلي` and `سفلية` (bottom), `TOP` and
/// `BOTTOM`. Gives `T` or `B`, `None` for any other word. The word is read in its normal form ([`normalize`]), so the
/// alef maksura of `علوى` and the keyboard-mapped spelling of the xarb font are the same word.
pub fn face_word(word: &str) -> Option<char> {
    match normalize(word).trim().to_ascii_uppercase().as_str() {
        "علوي" | "علوية" | "TOP" => Some('T'),
        "سفلي" | "سفلية" | "BOTTOM" => Some('B'),
        _ => None,
    }
}

/// The face written at `at`: `B` or `T`, with a dash allowed before it (`-T`), and nothing but a space, `(`, `)`, a slash,
/// a backslash or a `+` after it. Gives the face and where it ends.
fn side_at(chars: &[char], at: usize) -> Option<(char, usize)> {
    let start = if chars.get(at) == Some(&'-') { at + 1 } else { at };
    let face = match chars.get(start) {
        Some(&'B') => 'B',
        Some(&'T') => 'T',
        _ => return None,
    };
    let end = start + 1;
    chars
        .get(end)
        .map_or(true, |ch| ch.is_whitespace() || matches!(ch, '(' | ')' | '/' | '\\' | '+'))
        .then_some((face, end))
}

/// The letter lam (`ل`) a keyboard-mapped Arabic font draws for the key `G`: the length word of a drawing typed as
/// `G = 3 L` in such a font reads as `ل=3م`, which is `L=3m`.
const LAM_LENGTH: char = '\u{0644}';

/// A length written `L=4500`, `ل=3م` or `L = 4.5 m` at `at`: the number, in mm. Gives the length and where it ends. A bare number
/// under 100 is not a length here.
fn length_at(chars: &[char], at: usize) -> Option<(f64, usize)> {
    if !matches!(chars.get(at), Some(&'L' | &LAM_LENGTH)) {
        return None;
    }
    let mut end = at + 1;
    skip_spaces(chars, &mut end);
    if chars.get(end) != Some(&'=') {
        return None;
    }
    end += 1;
    skip_spaces(chars, &mut end);
    let value = bar_number(chars, &mut end)?;
    let (mm, after) = match written_unit(chars, end) {
        Some((unit, after)) => (value * unit.millimetres(), after),
        None if value >= 100.0 => (value, end),
        None => return None,
    };
    chars
        .get(after)
        .map_or(true, |ch| ch.is_whitespace() || matches!(ch, '(' | ')'))
        .then_some((mm, after))
}

/// A spacing that starts at `at`, spaces before it allowed: one of `signs`, spaces allowed,
/// then a number above zero and its unit word if one is written, ended by a space, `(`, `/`,
/// `\`, the `+` of a second group or the end of the text (`@1ST` is no spacing; a word that
/// is no unit, `@150 TYP`, is left after it). Gives the number as written, its unit and where
/// the spacing ends.
fn spacing_at(chars: &[char], at: usize, signs: &[char]) -> Option<(f64, Option<LabelUnit>, usize)> {
    let mut end = at;
    skip_spaces(chars, &mut end);
    if !chars.get(end).is_some_and(|ch| signs.contains(ch)) {
        return None;
    }
    end += 1;
    skip_spaces(chars, &mut end);
    let value = bar_number(chars, &mut end).filter(|value| *value > 0.0)?;
    // A face written right after the spacing with a dash (`T16@150-T`) ends it too.
    let ended = |at: usize| {
        chars.get(at).map_or(true, |ch| ch.is_whitespace() || matches!(ch, '(' | '/' | '\\' | '+'))
            || side_at(chars, at).is_some_and(|(_, end)| chars.get(at) == Some(&'-') && end > at)
    };
    match written_unit(chars, end) {
        Some((unit, after)) if ended(after) => Some((value, Some(unit), after)),
        _ => ended(end).then_some((value, None, end)),
    }
}

/// A unit word that starts at `at`, spaces before it allowed: a whole run of letters that is a
/// unit ([`unit_word`]: `MM`, `CM`, `M`, `مم`, `سم`, `م`) with no digit glued after it (letters
/// glued to digits are a mark, never a unit), and the point of an abbreviation allowed after
/// it (`mm.`). Gives the unit and where it ends.
fn written_unit(chars: &[char], at: usize) -> Option<(LabelUnit, usize)> {
    let mut start = at;
    skip_spaces(chars, &mut start);
    let mut end = start;
    while chars.get(end).is_some_and(|ch| ch.is_alphabetic()) {
        end += 1;
    }
    let unit = unit_word(&chars[start..end].iter().collect::<String>())?;
    if chars.get(end).is_some_and(char::is_ascii_digit) {
        return None;
    }
    if chars.get(end) == Some(&'.') && !chars.get(end + 1).is_some_and(char::is_ascii_digit) {
        end += 1;
    }
    Some((unit, end))
}

/// Steps `at` past the spaces at it.
fn skip_spaces(chars: &[char], at: &mut usize) {
    while chars.get(*at).is_some_and(|ch| ch.is_whitespace()) {
        *at += 1;
    }
}

/// The number at `at`: digits, a decimal point and digits after them allowed; `at` steps past it.
fn bar_number(chars: &[char], at: &mut usize) -> Option<f64> {
    let digits = |from: usize| (from..).take_while(|index| chars.get(*index).is_some_and(char::is_ascii_digit)).count();
    let whole = digits(*at);
    if whole == 0 {
        return None;
    }
    let mut end = *at + whole;
    if chars.get(end) == Some(&'.') && digits(end + 1) > 0 {
        end += 1 + digits(end + 1);
    }
    let value = chars[*at..end].iter().collect::<String>().parse::<f64>().ok()?;
    *at = end;
    Some(value)
}

/// The count at `at`: digits only, above zero (`02` is 2); `at` steps past it.
fn bar_count(chars: &[char], at: &mut usize) -> Option<u32> {
    let end = (*at..).take_while(|index| chars.get(*index).is_some_and(char::is_ascii_digit)).last()? + 1;
    let count = chars[*at..end].iter().collect::<String>().parse::<u32>().ok().filter(|count| *count > 0)?;
    *at = end;
    Some(count)
}

/// Whether `glyph` can be the diameter sign of a bar text: any one glyph that is not a digit, a
/// space, the spacing sign, a separator of numbers, a slash or the times sign of `n X`.
fn diameter_sign(glyph: char) -> bool {
    !glyph.is_ascii_digit()
        && !glyph.is_whitespace()
        && !matches!(glyph, '@' | '-' | '.' | ',' | '/' | '\\' | 'X' | TIMES)
}

/// Where a per-metre mark that starts at `at` ends: `/` or `\`, then the metre (`M`, `م`, or
/// `L`, the key a keyboard font draws `م` on), an apostrophe allowed after it, then a space, `(`
/// or the end of the text. `None` when no such mark starts there.
fn per_metre_end(chars: &[char], at: usize) -> Option<usize> {
    if !matches!(chars.get(at), Some(&'/' | &'\\')) {
        return None;
    }
    let mut end = at + 1;
    skip_spaces(chars, &mut end);
    if !matches!(chars.get(end), Some(&'M' | &'L' | &'\u{0645}')) {
        return None;
    }
    end += 1;
    if chars.get(end) == Some(&'\'') {
        end += 1;
    }
    chars
        .get(end)
        .map_or(true, |ch| ch.is_whitespace() || *ch == '(')
        .then_some(end)
}

/// What a plan label says, as written. Nothing is converted and nothing is guessed: the
/// numbers are in the unit the label is written in, whichever that is.
#[derive(Debug, Clone, PartialEq)]
pub struct Label {
    /// The mark in its normal form, Latin letters in capitals: `B2`, `ك6`, `ك 2`, `C-A`.
    /// `None` for a section written alone, `(٣٢×٨٠)`.
    pub mark: Option<MarkName>,
    /// The letters the mark starts with, as written: `B`, `HB`, `PC`, `ك`. Empty when there
    /// is no mark. Whether they are one of our prefixes is `Prefix::from_text`'s exact test.
    pub prefix: String,
    /// The number after the letters (and after a separator, `ك 2`, `C-2`), read by the one
    /// splitter ([`MarkName::prefix_and_number`]), so `C-7`, `C 7` and `C7` are one number of
    /// one prefix here as in the types window; `None` for a mark without digits (`CA`, `C-A`).
    pub number: Option<u32>,
    /// The section's numbers in the order written: two for a beam or a column (a beam's
    /// width is told from its depth against the measured element, a column's two sides are
    /// a pair in any order), one for a wall's thickness, none when the label has no section.
    pub sides: Vec<f64>,
    /// The number after `UP`, an inverted beam's upper height.
    pub upper: Option<f64>,
    /// The unit written in the label (`mm` or `مم`, `cm` or `سم`, `m` or `م`); `None` when
    /// none is written, as in every label we write ([`super::marks::Entry::label_text`]).
    pub unit: Option<LabelUnit>,
    /// The mark is followed by `*` (`C*`, `C1*`, `PC*`, `ع*`): an office's mark of its own for
    /// a family of columns, never one of our names. The mark is what stands before the `*`.
    pub wildcard: bool,
    /// The word or words written before the mark that are not part of it: `INVERTED` of
    /// `Inverted B-2(300x800)`. Shown to the engineer, never read as a kind.
    pub qualifier: Option<String>,
}

impl Label {
    /// The key the mark is compared by wherever it names a type: [`MarkName::key`], followed by
    /// `*` for a wildcard mark, so `C*` and `C` are two keys. `None` with no mark.
    pub fn key(&self) -> Option<String> {
        self.mark.map(|mark| {
            if self.wildcard {
                format!("{}*", mark.key())
            } else {
                mark.key()
            }
        })
    }

    /// Whether this label names the column type that shows the mark of key `shown`
    /// ([`super::marks::Entry::key_text`]) and measures `size_mm`, smaller side first: its mark
    /// is that key, and its section, when it writes one, is the type's within 1 mm in either
    /// order, read in the unit the label writes or, with none, in millimetres, centimetres or
    /// metres. A label that says anything the type does not (an upper height, one number alone)
    /// names none. The one rule of the plan labels a type's own mark replaces: the erase reads
    /// it, and so does the reply that offers them.
    pub fn names_type(&self, shown: &str, size_mm: [u32; 2]) -> bool {
        if self.key().as_deref() != Some(shown) || self.upper.is_some() {
            return false;
        }
        // Within 1 mm, with room for the noise of a decimal side scaled to millimetres.
        let close = |mm: f64, type_mm: u32| (mm - f64::from(type_mm)).abs() <= 1.0 + 1e-6;
        match self.sides.as_slice() {
            [] => true,
            &[a, b] => {
                let units = match self.unit {
                    Some(unit) => vec![unit],
                    None => LabelUnit::ALL.to_vec(),
                };
                units.into_iter().any(|unit| {
                    let (a, b) = (a * unit.millimetres(), b * unit.millimetres());
                    close(a.min(b), size_mm[0]) && close(a.max(b), size_mm[1])
                })
            }
            _ => false,
        }
    }

    /// Whether this label names the beam type `key` that shows the mark of key `shown`
    /// ([`super::marks::Entry::key_text`]): its mark is that key; its letters, when they are
    /// ours, are the type's own prefix (a hidden type is never named by `B5`); no word is written
    /// before the mark, since a kind is never read from a word; and its upper height and section,
    /// when written, are the type's within 1 mm, the section as width then depth in the order
    /// written. The numbers are read in the unit the label writes or, with none, in millimetres,
    /// centimetres or metres, the same unit for every number of the label. A label that says
    /// anything the type does not names none.
    pub fn names_beam_type(&self, shown: &str, key: &MarkKey) -> bool {
        if self.key().as_deref() != Some(shown)
            || Prefix::from_text(&self.prefix).is_some_and(|prefix| prefix != key.prefix)
            || self.qualifier.is_some()
        {
            return false;
        }
        // Within 1 mm, with room for the noise of a decimal number scaled to millimetres.
        let close = |mm: f64, type_mm: u32| (mm - f64::from(type_mm)).abs() <= 1.0 + 1e-6;
        let units = match self.unit {
            Some(unit) => vec![unit],
            None => LabelUnit::ALL.to_vec(),
        };
        units.into_iter().any(|unit| {
            let mm = unit.millimetres();
            let upper = self
                .upper
                .map_or(true, |upper| key.upper_mm > 0 && close(upper * mm, key.upper_mm));
            let section = match self.sides.as_slice() {
                [] => true,
                &[width, depth] => close(width * mm, key.a_mm) && close(depth * mm, key.b_mm),
                _ => false,
            };
            upper && section
        })
    }
}

/// A plan label read: `B2 (200X700)`, `HB3 (600X500)`, `ك١ (٦٠×٢٠)`, `(٣٧×١٠٠) ك٦`,
/// `ك 2 (40*32)`, `C1 30x60`, `W1 (250)`, `PC1`, `IB1 (250X600 UP 500)`, `B1 (25X60) cm`,
/// `B2 )200X700(`, `HB9-`, `C1* (150X700)`, `INVERTED B-2 (300X800)`.
///
/// The text is read in its normal form ([`normalize`]), Latin letters in capitals. The
/// section is the part in brackets, or with no brackets the first `a [unit] X b` (`X`, `x`,
/// `×` or `*` between them) and what follows it in the section's grammar:
/// `a [unit] [X b [unit]] [UP u [unit]]`. The size sign is its own piece wherever it stands,
/// with or without spaces and units around it (`0.25MX0.60M`, `٢٥سم×٦٠سم`, `25 * 60`). A
/// unit word is a unit only when no number is glued after it: letters glued to digits are a
/// mark, never a unit (`25X60 م1` is the mark `م1`). A unit word may also follow the
/// brackets. Two brackets that face away from each other, `) a X b (`, are one pair: a
/// right-to-left editor writes them that way round. The mark is the rest, before or after the
/// section but not both, and must be a mark ([`MarkName`]); one separator written after it is
/// dropped (`HB9-` is HB9). Its prefix and number are read by the one splitter
/// ([`MarkName::prefix_and_number`]). A `*` right after the mark (one space allowed) and not
/// between two numbers marks a wildcard ([`Label::wildcard`]). When the words before a section
/// are not a mark but their last word is (or their last two, a mark written `ع 1`), that is
/// the mark and the words before it are its qualifier. Every number is a length above zero.
/// Refused, with the reason: an empty text, words left on both sides of the section, brackets
/// that do not pair, a section that is not that grammar (a third side, `200X200X60`, is
/// refused with or without brackets), two different units, a `*` that follows no mark, and a
/// mark that is not a mark.
pub fn parse_label(text: &str) -> Result<Label, String> {
    let refuse = |why: String| format!("\"{}\" is not a label: {why}", text.trim());
    // Runs of spaces are one space: a drawing writes a mark as `ك  8` (two spaces) as often as `ك 8`.
    let mut written = normalize(text).split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_uppercase();
    // The wildcard `*` is taken out before the label is read, so the rest reads as any label;
    // the mark read must end where the `*` stood.
    let star = wildcard_star(&lex(&written), &written);
    if let Some((at, _)) = star {
        written.replace_range(at..at + 1, " ");
    }
    let tokens = lex(&written);
    let brackets = tokens.iter().filter(|token| matches!(token.piece, Piece::Open | Piece::Close)).count();
    let (mut section, before, after) = if brackets > 0 {
        let open = tokens.iter().position(|token| token.piece == Piece::Open);
        let close = tokens.iter().position(|token| token.piece == Piece::Close);
        let (Some(open), Some(close)) = (open, close) else {
            return Err(refuse("its brackets do not pair".to_owned()));
        };
        if brackets != 2 {
            return Err(refuse("its brackets do not pair".to_owned()));
        }
        let (first, last) = (open.min(close), open.max(close));
        let inside = &tokens[first + 1..last];
        if inside.is_empty() {
            return Err(refuse("its brackets hold nothing".to_owned()));
        }
        let (section, used) = read_section(inside).map_err(&refuse)?;
        if let Some(extra) = inside.get(used) {
            return Err(refuse(format!("\"{}\" does not belong in its section", extra.text)));
        }
        (Some(section), &written[..tokens[first].start], &written[tokens[last].end..])
    } else {
        let start = (0..tokens.len()).find(|&index| section_starts(&tokens, index));
        match start {
            Some(start) => {
                let (section, used) = read_section(&tokens[start..]).map_err(&refuse)?;
                let end = tokens[start + used - 1].end;
                (Some(section), &written[..tokens[start].start], &written[end..])
            }
            None => (None, written.as_str(), ""),
        }
    };
    let mut after = after.trim();
    if let (Some(section), Some(unit)) = (section.as_mut(), unit_word(after)) {
        section.take_unit(unit).map_err(&refuse)?;
        after = "";
    }
    let (mark_text, written_before) = match (before.trim(), after) {
        ("", "") => (None, false),
        (before, "") => (Some(before), true),
        ("", after) => (Some(after), false),
        _ => return Err(refuse("it has words on both sides of its section".to_owned())),
    };
    if let Some((_, mark_end)) = star {
        let ends_there = mark_text.is_some_and(|mark| offset(&written, mark) + mark.len() == mark_end);
        if !ends_there {
            return Err(refuse("its * follows no mark".to_owned()));
        }
    }
    let has_section = section.is_some();
    let section = match (section, mark_text) {
        (None, None) => return Err(refuse("it has no mark and no section".to_owned())),
        (section, _) => section.unwrap_or_default(),
    };
    let (mark, qualifier) = match mark_text {
        None => (None, None),
        Some(text) => match read_mark(text) {
            Ok(mark) => (Some(mark), None),
            Err(reason) => match qualified(text).filter(|_| has_section && written_before) {
                Some((qualifier, mark)) => (Some(mark), Some(qualifier)),
                None => return Err(reason),
            },
        },
    };
    let (prefix, number) = mark.as_ref().map(MarkName::prefix_and_number).unwrap_or_default();
    Ok(Label {
        mark,
        prefix,
        number,
        sides: section.sides,
        upper: section.upper,
        unit: section.unit,
        wildcard: star.is_some(),
        qualifier,
    })
}

/// Where `part`, a slice of `whole`, starts in it, in bytes.
fn offset(whole: &str, part: &str) -> usize {
    part.as_ptr() as usize - whole.as_ptr() as usize
}

/// A mark as a label writes it, read by [`MarkName::parse`]: one separator written after it
/// is dropped (`HB9-` is HB9), since some offices close every mark with a dash.
fn read_mark(text: &str) -> Result<MarkName, String> {
    MarkName::parse(text.strip_suffix(MARK_SEPARATORS).unwrap_or(text))
}

/// The words before a section that are not a mark, read as a qualifier and the mark after it:
/// the last word when it is a mark, else the last two (a mark may hold one space, `ع 1`). The
/// qualifier must hold a letter: a number before a mark is no word that qualifies it.
fn qualified(text: &str) -> Option<(String, MarkName)> {
    let starts: Vec<usize> = text
        .char_indices()
        .filter(|(at, ch)| !ch.is_whitespace() && text[..*at].chars().next_back().map_or(true, char::is_whitespace))
        .map(|(at, _)| at)
        .collect();
    (1..=2).filter(|words| starts.len() > *words).find_map(|words| {
        let at = starts[starts.len() - words];
        let qualifier = text[..at].trim();
        if !qualifier.chars().any(char::is_alphabetic) {
            return None;
        }
        read_mark(&text[at..]).ok().map(|mark| (qualifier.to_owned(), mark))
    })
}

/// The wildcard `*` of a label, if it has one: a `*` right after letters or digits (one space
/// between allowed) that is not a size sign between two numbers (`40*32`, `25CM*60CM`). Gives
/// where the `*` stands and where the piece before it ends, both in bytes.
fn wildcard_star(tokens: &[Token<'_>], text: &str) -> Option<(usize, usize)> {
    let number_ends = |at: usize| {
        let token = &tokens[at];
        token.piece == Piece::Number
            || (token.piece == Piece::Word
                && unit_word(token.text).is_some()
                && at > 0
                && tokens[at - 1].piece == Piece::Number
                && tokens[at - 1].end == token.start)
    };
    (1..tokens.len()).find_map(|at| {
        let (before, star) = (&tokens[at - 1], &tokens[at]);
        let after_mark = matches!(before.piece, Piece::Word | Piece::Number)
            && text[before.end..star.start].chars().count() <= 1;
        let size_sign = number_ends(at - 1) && tokens.get(at + 1).is_some_and(|next| next.piece == Piece::Number);
        (star.piece == Piece::Sign && star.text == "*" && after_mark && !size_sign).then_some((star.start, before.end))
    })
}

/// The unit a word of a label names: `MM` or `مم`, `CM` or `سم`, `M` or `م`.
fn unit_word(word: &str) -> Option<LabelUnit> {
    match word {
        "MM" | "\u{0645}\u{0645}" => Some(LabelUnit::Millimetres),
        "CM" | "\u{0633}\u{0645}" => Some(LabelUnit::Centimetres),
        "M" | "\u{0645}" => Some(LabelUnit::Metres),
        _ => None,
    }
}

/// What a piece of a label is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Piece {
    /// Digits, with a decimal point or comma between or before them: `250`, `0.25`, `,80`.
    Number,
    /// A run of mark letters ([`is_mark_letter`]): `HB`, `X`, `UP`, `CM`, `ك`.
    Word,
    /// `*` or `×` (one that [`normalize`] did not turn into `X`: a unit stands before it),
    /// a size sign in a label.
    Sign,
    /// `(`.
    Open,
    /// `)`.
    Close,
    /// Any other character, one at a time: a separator of a mark, or a character no
    /// section holds.
    Other,
}

/// One piece of a label and where it stands in the text, in bytes.
#[derive(Debug, Clone, Copy)]
struct Token<'a> {
    piece: Piece,
    text: &'a str,
    start: usize,
    end: usize,
}

/// The pieces of a label's normal, capitalised text; spaces only part them. The size sign
/// is its own piece wherever it stands: `*` and `×` always, and an `X` that ends a run of
/// letters is split off when the letters before it are a unit written against the number
/// before it and a number follows (`0.25MX0.60` is `0.25`, `M`, `X`, `0.60`). A run that is
/// not glued to a number before it is left whole, so a mark written after a size (`25X60
/// MX1`) keeps its letters.
fn lex(text: &str) -> Vec<Token<'_>> {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let digit_at = |index: usize| chars.get(index).is_some_and(|(_, ch)| ch.is_ascii_digit());
    let in_number = |index: usize| {
        chars[index].1.is_ascii_digit() || (matches!(chars[index].1, '.' | ',') && digit_at(index + 1))
    };
    let at = |index: usize| chars.get(index).map_or(text.len(), |(at, _)| *at);
    let mut tokens: Vec<Token<'_>> = Vec::new();
    let mut index = 0;
    while index < chars.len() {
        let (start, ch) = chars[index];
        let piece = if ch.is_whitespace() {
            index += 1;
            continue;
        } else if in_number(index) {
            while index < chars.len() && in_number(index) {
                index += 1;
            }
            Piece::Number
        } else if is_mark_letter(ch) {
            let first = index;
            while index < chars.len() && is_mark_letter(chars[index].1) {
                index += 1;
            }
            let sign = index - 1;
            let glued_after_number = tokens
                .last()
                .is_some_and(|last| last.piece == Piece::Number && last.end == start);
            let number_follows = (index..chars.len())
                .find(|next| !chars[*next].1.is_whitespace())
                .is_some_and(&in_number);
            if sign > first
                && chars[sign].1 == 'X'
                && glued_after_number
                && number_follows
                && unit_word(&text[start..at(sign)]).is_some()
            {
                for (from, to) in [(start, at(sign)), (at(sign), at(index))] {
                    tokens.push(Token {
                        piece: Piece::Word,
                        text: &text[from..to],
                        start: from,
                        end: to,
                    });
                }
                continue;
            }
            Piece::Word
        } else {
            index += 1;
            match ch {
                '*' | TIMES => Piece::Sign,
                '(' => Piece::Open,
                ')' => Piece::Close,
                _ => Piece::Other,
            }
        };
        let end = at(index);
        tokens.push(Token {
            piece,
            text: &text[start..end],
            start,
            end,
        });
    }
    tokens
}

/// Whether a piece is the sign between a section's two sides: `X` (a written `x`, `X`, or
/// `×` between numbers), or `*` or `×` as a piece of its own.
fn is_sign(token: &Token<'_>) -> bool {
    token.piece == Piece::Sign || (token.piece == Piece::Word && token.text == "X")
}

/// Whether a section with no brackets starts at `index`: a number, then the size sign, with
/// a unit written between them allowed (`25X60`, `25CM X 60CM`, `٢٥سم×٦٠سم`).
fn section_starts(tokens: &[Token<'_>], index: usize) -> bool {
    if tokens.get(index).map(|token| token.piece) != Some(Piece::Number) {
        return false;
    }
    let sign = if unit_at(tokens, index + 1).is_some() { index + 2 } else { index + 1 };
    tokens.get(sign).is_some_and(is_sign)
}

/// The section a label writes, as written.
#[derive(Debug, Default)]
struct Section {
    sides: Vec<f64>,
    upper: Option<f64>,
    unit: Option<LabelUnit>,
}

impl Section {
    /// Takes a unit written in the label; a second, different one is refused.
    fn take_unit(&mut self, unit: LabelUnit) -> Result<(), String> {
        match self.unit {
            Some(written) if written != unit => Err(format!(
                "it writes two units, {} and {}",
                written.word(),
                unit.word()
            )),
            _ => {
                self.unit = Some(unit);
                Ok(())
            }
        }
    }
}

/// Reads a section from the start of `tokens`, `a [unit] [X b [unit]] [UP u [unit]]`, and
/// says how many pieces it took. A sign or a number right after it would continue it, so a
/// section has no more than its grammar: `200X200X60` is refused here, whether the label
/// writes it in brackets or not, and never read as `200X200` and a mark `X60`.
fn read_section(tokens: &[Token<'_>]) -> Result<(Section, usize), String> {
    let mut section = Section::default();
    let mut at = 0;
    section.sides.push(length(tokens, &mut at)?);
    unit_after(tokens, &mut at, &mut section)?;
    if tokens.get(at).is_some_and(is_sign) {
        at += 1;
        section.sides.push(length(tokens, &mut at)?);
        unit_after(tokens, &mut at, &mut section)?;
    }
    if tokens
        .get(at)
        .is_some_and(|token| token.piece == Piece::Word && token.text == UP)
    {
        if section.sides.len() != 2 {
            return Err(format!("{UP} follows a width and a depth"));
        }
        at += 1;
        section.upper = Some(length(tokens, &mut at)?);
        unit_after(tokens, &mut at, &mut section)?;
    }
    if let Some(extra) = tokens
        .get(at)
        .filter(|token| is_sign(token) || token.piece == Piece::Number)
    {
        return Err(format!("\"{}\" does not belong in its section", extra.text));
    }
    Ok((section, at))
}

/// The length at `at`, a number above zero, and the step past it.
fn length(tokens: &[Token<'_>], at: &mut usize) -> Result<f64, String> {
    let token = match tokens.get(*at) {
        Some(token) if token.piece == Piece::Number => token,
        Some(token) => return Err(format!("a number is missing where \"{}\" is", token.text)),
        None => return Err("a number is missing at the end of its section".to_owned()),
    };
    let value = parse_number(token.text)
        .filter(|value| *value > 0.0)
        .ok_or_else(|| format!("\"{}\" is not a length", token.text))?;
    *at += 1;
    Ok(value)
}

/// Takes a unit word at `at`, if there is one ([`unit_at`]).
fn unit_after(tokens: &[Token<'_>], at: &mut usize, section: &mut Section) -> Result<(), String> {
    if let Some(unit) = unit_at(tokens, *at) {
        section.take_unit(unit)?;
        *at += 1;
    }
    Ok(())
}

/// The unit the piece at `at` writes: a unit word ([`unit_word`]) with no number glued after
/// it. Letters glued to digits are a mark, never a unit: in `25X60 م1` and `300X600 MM2` the
/// `م` and the `MM` are the mark's letters.
fn unit_at(tokens: &[Token<'_>], at: usize) -> Option<LabelUnit> {
    let token = tokens.get(at).filter(|token| token.piece == Piece::Word)?;
    let glued_number = tokens
        .get(at + 1)
        .is_some_and(|next| next.piece == Piece::Number && next.start == token.end);
    if glued_number {
        None
    } else {
        unit_word(token.text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::marks::{Entry, MarkKey, Marks, Prefix};

    /// What a label read must say: the mark, prefix, number, sides, upper and unit.
    type Said<'a> = (Option<&'a str>, &'a str, Option<u32>, &'a [f64], Option<f64>, Option<LabelUnit>);

    fn said(label: &Label) -> (Option<String>, String, Option<u32>, Vec<f64>, Option<f64>, Option<LabelUnit>) {
        (
            label.mark.map(|mark| mark.text().to_owned()),
            label.prefix.clone(),
            label.number,
            label.sides.clone(),
            label.upper,
            label.unit,
        )
    }

    #[test]
    fn plan_text_reads_every_label_and_round_trips_ours() {
        use crate::structural::marks::LabelUnit::{Centimetres as Cm, Metres as M, Millimetres as Mm};

        // ---- normalize: every form becomes the one the readers know; ASCII is untouched ----
        for (raw, normal) in [
            ("\u{0663}\u{0660}\u{00D7}\u{0666}\u{0660}", "30X60"),
            ("\u{06F3}\u{06F0} \u{2715} \u{06F6}\u{06F0}", "30 X 60"),
            ("\u{0661}\u{066B}\u{0662}\u{0665}", "1.25"),
            // The thousands separator parts thousands and is never a decimal mark; with
            // another count of digits after it it parts nothing, so it stays and nothing is
            // guessed. The Arabic comma is a list separator and stays.
            ("\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}", "1200"),
            ("\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}\u{066C}\u{0660}\u{0660}\u{0660}\u{066B}\u{0665}", "1200000.5"),
            ("\u{0662}\u{066C}\u{0665}\u{0660}", "2\u{066C}50"),
            ("\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}\u{0660}", "1\u{066C}2000"),
            ("\u{066C}\u{0662}\u{0660}\u{0660}", "\u{066C}200"),
            ("\u{0660}\u{060C}\u{0662}\u{0665}", "0\u{060C}25"),
            ("1\u{00D7},80", "1X,80"),
            ("\u{00D7}60", "\u{00D7}60"),
            ("C\u{00D7}1", "C\u{00D7}1"),
            ("40\u{2217}32", "40*32"),
            ("12%%C16", "12%%C16"),
            ("12\u{2205}16 \u{00D8}10 \u{00F8}8 \u{03C6}12 \u{03D5}14 \u{2300}20", "12Φ16 Φ10 Φ8 Φ12 Φ14 Φ20"),
            ("\u{06A9}1 \u{06AA}2 \u{06CC} \u{0649}", "\u{0643}1 \u{0643}2 \u{064A} \u{064A}"),
            ("\u{200F}\u{0643}\u{0640}\u{064F}1\u{200E}\u{202B}\u{2067}\u{200B}\u{FEFF}", "\u{0643}1"),
            ("\u{FED9}\u{FEDC}\u{FEF1}\u{FEF0}\u{FE80}\u{FEFB}\u{FB8F}\u{FBFD}", "\u{0643}\u{0643}\u{064A}\u{064A}\u{0621}\u{0644}\u{0627}\u{0643}\u{064A}"),
            ("B1\u{00A0}(250X600)", "B1 (250X600)"),
        ] {
            assert_eq!(normalize(raw), normal, "{raw:?}");
        }
        let ascii: String = (0u8..128).map(char::from).collect();
        assert_eq!(normalize(&ascii), ascii, "plain ASCII text is left as it is");
        for raw in ["\u{0663}\u{0660}\u{00D7}\u{0666}\u{0660}", "\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}", "\u{0662}\u{066C}\u{0665}\u{0660}"] {
            assert_eq!(normalize(&normalize(raw)), normalize(raw), "{raw:?}: a second pass changes nothing");
        }

        // ---- parse_number: the one number reader of every prompt, row and label ----
        // A single value reads as a side of a typed size does: Width `٣٠` beside Centre
        // `٣٠×٦٠`, a decimal comma, the Arabic decimal point. Every value a prompt took
        // before reads the same.
        for (typed, value) in [
            ("30", 30.0),
            (" 30,5 ", 30.5),
            ("62.5", 62.5),
            ("35*2", 70.0),
            ("-4", -4.0),
            ("\u{0663}\u{0660}", 30.0),
            ("\u{06F6}\u{06F0}", 60.0),
            ("\u{0663}\u{0660}\u{066B}\u{0665}", 30.5),
            ("\u{0663}\u{0660},\u{0665}", 30.5),
            ("\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}", 1200.0),
        ] {
            assert_eq!(parse_number(typed), Some(value), "{typed:?}");
        }
        for typed in ["", "abc", "inf", "NaN", "\u{0662}\u{066C}\u{0665}\u{0660}", "\u{0660}\u{060C}\u{0662}\u{0665}"] {
            assert_eq!(parse_number(typed), None, "{typed:?} is not a number");
        }
        assert_eq!(crate::structural::units::parse_cm("Width", "\u{0663}\u{0660}"), Ok(30.0));

        // ---- parse_size: the one size reader of the COLUMN and BEAM prompts ----
        for (typed, sides) in [
            ("30x60", (30.0, 60.0)),
            ("30X60", (30.0, 60.0)),
            ("30,5x70", (30.5, 70.0)),
            ("\u{0663}\u{0660}\u{00D7}\u{0666}\u{0660}", (30.0, 60.0)),
            ("30*60", (30.0, 60.0)),
            (" 30 * 60 ", (30.0, 60.0)),
            ("\u{0662}\u{0665}\u{2217}\u{0666}\u{0660}", (25.0, 60.0)),
            ("2*15x70", (30.0, 70.0)),
            ("25+5x60", (30.0, 60.0)),
        ] {
            assert_eq!(parse_size(typed), Some([Ok(sides.0), Ok(sides.1)]), "{typed}");
        }
        for typed in ["abc", "30", "30*60*2", "\u{00D7}60", ""] {
            assert!(parse_size(typed).is_none(), "{typed} has no one sign");
        }
        assert_eq!(parse_size("40x80x3"), Some([Ok(40.0), Err("80x3".to_owned())]));
        assert_eq!(parse_size("40x"), Some([Ok(40.0), Err(String::new())]));
        assert_eq!(parse_size("Next"), Some([Err("Ne".to_owned()), Err("t".to_owned())]));

        // ---- MarkName reads the normal form; a Latin name reads as it always did ----
        for (typed, kept) in [
            ("\u{0643}\u{0661}", "\u{0643}1"),
            ("\u{06A9}\u{06F1}", "\u{0643}1"),
            ("\u{0643}\u{0640}12", "\u{0643}12"),
            ("\u{200F}C-A\u{200F}", "C-A"),
            ("c7", "C7"),
        ] {
            assert_eq!(MarkName::parse(typed).map(|name| name.text().to_owned()), Ok(kept.to_owned()), "{typed:?}");
        }
        for typed in ["C*", "C\u{00D7}1", "C  1", "\u{0643}\u{0661}\u{0662}\u{0663}\u{0664}"] {
            assert!(MarkName::parse(typed).is_err(), "{typed:?} is not a mark");
        }

        // ---- parse_label: every form the samples and the step name, as written ----
        let cases: &[(&str, Said)] = &[
            ("B2 (200X700)", (Some("B2"), "B", Some(2), &[200.0, 700.0], None, None)),
            ("HB3 (600X500)", (Some("HB3"), "HB", Some(3), &[600.0, 500.0], None, None)),
            (
                "\u{0643}\u{0661} (\u{0666}\u{0660}\u{00D7}\u{0662}\u{0660})",
                (Some("\u{0643}1"), "\u{0643}", Some(1), &[60.0, 20.0], None, None),
            ),
            (
                "(\u{0663}\u{0667}\u{00D7}\u{0661}\u{0660}\u{0660}) \u{0643}\u{0666}",
                (Some("\u{0643}6"), "\u{0643}", Some(6), &[37.0, 100.0], None, None),
            ),
            ("\u{0643} 2 (40*32)", (Some("\u{0643} 2"), "\u{0643}", Some(2), &[40.0, 32.0], None, None)),
            ("C1 30x60", (Some("C1"), "C", Some(1), &[30.0, 60.0], None, None)),
            ("IB1 (250X600 UP 500)", (Some("IB1"), "IB", Some(1), &[250.0, 600.0], Some(500.0), None)),
            ("W1 (250)", (Some("W1"), "W", Some(1), &[250.0], None, None)),
            ("PC1", (Some("PC1"), "PC", Some(1), &[], None, None)),
            (
                "(\u{0663}\u{0662}\u{00D7}\u{0668}\u{0660})",
                (None, "", None, &[32.0, 80.0], None, None),
            ),
            ("b1 (25x60) cm", (Some("B1"), "B", Some(1), &[25.0, 60.0], None, Some(Cm))),
            (
                "\u{0643}\u{0661} (\u{0666}\u{0660}\u{00D7}\u{0662}\u{0660}) \u{0633}\u{0645}",
                (Some("\u{0643}1"), "\u{0643}", Some(1), &[60.0, 20.0], None, Some(Cm)),
            ),
            ("C1 300X600MM", (Some("C1"), "C", Some(1), &[300.0, 600.0], None, Some(Mm))),
            ("B5 (0,25m X 0,60m)", (Some("B5"), "B", Some(5), &[0.25, 0.6], None, Some(M))),
            (
                "\u{200F}\u{06A9}\u{0640}\u{06F3} ( \u{06F6}\u{06F0} x \u{06F2}\u{06F0} )\u{200F}",
                (Some("\u{0643}3"), "\u{0643}", Some(3), &[60.0, 20.0], None, None),
            ),
            ("\u{FEDB}\u{0662}(60X20)", (Some("\u{0643}2"), "\u{0643}", Some(2), &[60.0, 20.0], None, None)),
            ("37X100 \u{0643}6", (Some("\u{0643}6"), "\u{0643}", Some(6), &[37.0, 100.0], None, None)),
            ("C-A (300X600)", (Some("C-A"), "C", None, &[300.0, 600.0], None, None)),
            ("RIP2 (350X400)", (Some("RIP2"), "RIP", Some(2), &[350.0, 400.0], None, None)),
            // Two brackets facing away are one pair; one separator after the mark is dropped.
            ("B2 )200X700(", (Some("B2"), "B", Some(2), &[200.0, 700.0], None, None)),
            ("HB9-", (Some("HB9"), "HB", Some(9), &[], None, None)),
            // A mark after a bare size keeps its letters, whatever they spell: letters glued to
            // digits are a mark, never a unit, so the word order does not change the reading.
            ("25X60 \u{0645}1", (Some("\u{0645}1"), "\u{0645}", Some(1), &[25.0, 60.0], None, None)),
            ("\u{0645}1 25X60", (Some("\u{0645}1"), "\u{0645}", Some(1), &[25.0, 60.0], None, None)),
            ("(25X60) \u{0645}1", (Some("\u{0645}1"), "\u{0645}", Some(1), &[25.0, 60.0], None, None)),
            ("25X60 M1", (Some("M1"), "M", Some(1), &[25.0, 60.0], None, None)),
            ("300X600 MM2", (Some("MM2"), "MM", Some(2), &[300.0, 600.0], None, None)),
            ("25X60 MX1", (Some("MX1"), "MX", Some(1), &[25.0, 60.0], None, None)),
            // The size sign is its own piece, with or without units and spaces around it.
            ("B5 (0.25MX0.60M)", (Some("B5"), "B", Some(5), &[0.25, 0.6], None, Some(M))),
            ("B5 (0.25MX 0.60M)", (Some("B5"), "B", Some(5), &[0.25, 0.6], None, Some(M))),
            ("B1 (25CMX60CM)", (Some("B1"), "B", Some(1), &[25.0, 60.0], None, Some(Cm))),
            ("B1 25CM X 60CM", (Some("B1"), "B", Some(1), &[25.0, 60.0], None, Some(Cm))),
            ("B1 (25CM\u{00D7}60CM)", (Some("B1"), "B", Some(1), &[25.0, 60.0], None, Some(Cm))),
            (
                "\u{0643}\u{0661} (\u{0662}\u{0665}\u{0633}\u{0645}\u{00D7}\u{0666}\u{0660}\u{0633}\u{0645})",
                (Some("\u{0643}1"), "\u{0643}", Some(1), &[25.0, 60.0], None, Some(Cm)),
            ),
            (
                "\u{0662}\u{0665}\u{0633}\u{0645}\u{00D7}\u{0666}\u{0660}\u{0633}\u{0645} \u{0643}1",
                (Some("\u{0643}1"), "\u{0643}", Some(1), &[25.0, 60.0], None, Some(Cm)),
            ),
            // One splitter: letters, one separator, digits are that prefix's number.
            ("C 7 (400X700)", (Some("C 7"), "C", Some(7), &[400.0, 700.0], None, None)),
            ("C.7 (400X700)", (Some("C.7"), "C", Some(7), &[400.0, 700.0], None, None)),
            ("C_7 (400X700)", (Some("C_7"), "C", Some(7), &[400.0, 700.0], None, None)),
            // The Arabic thousands separator parts thousands: 1200 mm, not 1.2.
            (
                "HB1 (\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}\u{00D7}\u{0662}\u{0665}\u{0660})",
                (Some("HB1"), "HB", Some(1), &[1200.0, 250.0], None, None),
            ),
        ];
        for (text, (mark, prefix, number, sides, upper, unit)) in cases {
            let label = parse_label(text).unwrap_or_else(|error| panic!("{text:?}: {error}"));
            assert_eq!(
                said(&label),
                (mark.map(str::to_owned), (*prefix).to_owned(), *number, sides.to_vec(), *upper, *unit),
                "{text:?}"
            );
        }
        for text in [
            "",
            "   ",
            "B2 (200X)",
            "B2 (200X700",
            "B2 200X700)",
            "B2 ((200X700))",
            "B2 ()",
            "B2 (X700)",
            "B2 (200X700X300)",
            "B1 (20X60X)",
            "B2 (200X700) TYP",
            "B2 (0X700)",
            "B2 (200X700 UP)",
            "W1 (250 UP 500)",
            "B2 (200 CM X 700 MM)",
            "B2 (200X700) MM CM",
            "B2 (200/700)",
            "SEE DETAIL",
            "W1 250",
            "C1 30X60 \u{0645}\u{0632}\u{0631}\u{0648}\u{0639}",
            // A third number is no mark: one rule, with or without brackets.
            "200X200X60",
            "(200X200X60)",
            "30*60X2",
            "F1 200X200X60",
            "B2 200X700 300",
            // A mark inside the brackets is an extra piece of the section.
            "(25X60 \u{0645}1)",
            "C\u{00D7}1",
            // The Arabic comma is no decimal mark, and a thousands separator that parts no
            // thousands is not guessed at.
            "B5 (\u{0660}\u{060C}\u{0662}\u{0665}\u{00D7}\u{0660}\u{060C}\u{0666}\u{0660})",
            "HB1 (\u{0662}\u{066C}\u{0665}\u{0660}X250)",
        ] {
            assert!(parse_label(text).is_err(), "{text:?} is not a label");
        }
        assert!(parse_label("B2 (200X700) TYP").unwrap_err().contains("both sides"));
        assert!(parse_label("B2 (200 CM X 700 MM)").unwrap_err().contains("two units"));
        for text in ["200X200X60", "(200X200X60)", "B2 (200X700X300)"] {
            assert!(parse_label(text).unwrap_err().contains("\"X\" does not belong in its section"), "{text}");
        }

        // ---- a `*` after the mark stands for every mark it starts; its key keeps the `*` ----
        let any = parse_label("C*").unwrap();
        assert_eq!((said(&any).0.as_deref(), any.wildcard, any.key().as_deref()), (Some("C"), true, Some("C*")));
        let any = parse_label("C1* (150X700)").unwrap();
        assert_eq!(
            (said(&any).0.as_deref(), any.sides.clone(), any.key().as_deref()),
            (Some("C1"), vec![150.0, 700.0], Some("C1*"))
        );
        assert_eq!(parse_label("C1 (150X700)").unwrap().key().as_deref(), Some("C1"));
        assert!(parse_label("(150X700 *)").unwrap_err().contains("follows no mark"));
        // Words before a mark are its qualifier.
        let qualified = parse_label("Inverted B-2(300x800)").unwrap();
        assert_eq!(
            (qualified.qualifier.as_deref(), said(&qualified).0.as_deref(), qualified.sides.clone()),
            (Some("INVERTED"), Some("B-2"), vec![300.0, 800.0])
        );

        // ---- a keyboard-mapped Arabic font: the text read as its glyphs draw it ----
        let decoded = |text: &str| decode_keyboard_font("XARB", text).expect("a keyboard font");
        assert_eq!(decoded("U 1"), Decoded { text: "\u{0639} 1".to_owned(), unmapped: vec![] });
        let label = parse_label(&decoded("U 1").text).unwrap();
        assert_eq!((said(&label).0.as_deref(), label.prefix.as_str(), label.number), (Some("\u{0639} 1"), "\u{0639}", Some(1)));
        assert_eq!(decode_keyboard_font("txt", "U 1"), None);
        assert_eq!(decoded("; 1 ) 20 * 60 (").text, "\u{0643} 1 ) 20 * 60 (");
        let label = parse_label(&decoded("; 1 ) 20 * 60 (").text).unwrap();
        assert_eq!((said(&label).0.as_deref(), label.sides.clone()), (Some("\u{0643} 1"), vec![20.0, 60.0]));
        assert_eq!(decoded("l>V,U").text, "\u{0645}\u{0632}\u{0631}\u{0648}\u{0639}");
        assert_eq!(decoded("6 d 10 \\ l").text, "6 \u{064A} 10 \\ \u{0645}");
        assert_eq!(decoded("0.80").text, "0.80");
        // The codes the font draws as the diameter sign read as the sign, by the font's map: `è`
        // and the `ي` the Arabic code page stores, while the letter typed on its key stays a letter.
        assert_eq!(decoded("4 \u{00E8} 14"), Decoded { text: "4 \u{03A6} 14".to_owned(), unmapped: vec![] });
        assert_eq!(decoded("6 \u{064A} 10 \\ l").text, "6 \u{03A6} 10 \\ \u{0645}");
        assert_eq!(decode_keyboard_font("txt", "4 \u{00E8} 14"), None);
        assert_eq!(decoded("l\u{0153}"), Decoded { text: "\u{0645}\u{0153}".to_owned(), unmapped: vec!['\u{0153}'] });
        let tie = parse_bars(&decoded("6 \u{064A} 10 \\ l").text).unwrap();
        assert_eq!((tie.count, tie.sign.as_str(), tie.diameter, tie.per_metre), (Some(6), "\u{03A6}", 10.0, true));

        // ---- parse_bars: every bar, tie and stirrup form of the schedules ----
        let bars = |closed: Option<u32>,
                    count: Option<u32>,
                    dash: bool,
                    sign: &str,
                    diameter: f64,
                    spacing: Option<f64>,
                    per_metre: bool,
                    words: &[&str]| Bars {
            closed,
            count,
            dash,
            sign: sign.to_owned(),
            diameter,
            spacing,
            second_spacing: None,
            per_metre,
            words: words.iter().map(|word| (*word).to_owned()).collect(),
            side: None,
            length_mm: None,
        };
        let zones = |first: f64, second: f64| Bars {
            second_spacing: Some(second),
            ..bars(None, None, false, "\u{03A6}", 10.0, Some(first), false, &[])
        };
        for (text, read) in [
            // A glyph of a font not known here is kept as the sign it stands as.
            ("4 \u{00E8} 14", bars(None, Some(4), false, "\u{00E8}", 14.0, None, false, &[])),
            ("6 \u{064A} 10 \\ \u{0645}", bars(None, Some(6), false, "\u{064A}", 10.0, None, true, &[])),
            // The mm of a diameter and the unit of a spacing are read, not left over.
            ("6 \u{00D8} 14 MM", bars(None, Some(6), false, "\u{03A6}", 14.0, None, false, &[])),
            ("4 \u{00D8} 14 mm.", bars(None, Some(4), false, "\u{03A6}", 14.0, None, false, &[])),
            ("2 X 10 \u{00D8} 10 MM /M", bars(Some(2), Some(10), false, "\u{03A6}", 10.0, None, true, &[])),
            (
                "2 X 10 \u{00D8} 10 MM /M(STIRRUPS)@1ST&Last Meter",
                bars(Some(2), Some(10), false, "\u{03A6}", 10.0, None, true, &["(STIRRUPS)@1ST&LAST", "METER"]),
            ),
            ("\u{00D8}10@150", bars(None, None, false, "\u{03A6}", 10.0, Some(150.0), false, &[])),
            ("\u{00D8}10@20cm", bars(None, None, false, "\u{03A6}", 10.0, Some(200.0), false, &[])),
            ("\u{00D8}10 mm @ 150", bars(None, None, false, "\u{03A6}", 10.0, Some(150.0), false, &[])),
            ("\u{00D8}12/150", bars(None, None, false, "\u{03A6}", 12.0, Some(150.0), false, &[])),
            ("6 \u{00D8}10 / m", bars(None, Some(6), false, "\u{03A6}", 10.0, None, true, &[])),
            ("\u{03A6}10@150/200", zones(150.0, 200.0)),
            ("\u{03A6}10@15/20 cm", zones(150.0, 200.0)),
            ("\u{03A6}10@150 TYP", bars(None, None, false, "\u{03A6}", 10.0, Some(150.0), false, &["TYP"])),
            // A diameter is written in mm: another unit after it is not read.
            ("\u{03A6}10 M", bars(None, None, false, "\u{03A6}", 10.0, None, false, &["M"])),
            ("02-P14", bars(None, Some(2), true, "P", 14.0, None, false, &[])),
            ("2-P8@110", bars(None, Some(2), true, "P", 8.0, Some(110.0), false, &[])),
            ("8 \u{2300} 16", bars(None, Some(8), false, "\u{03A6}", 16.0, None, false, &[])),
            ("16@150", bars(None, None, false, "", 16.0, Some(150.0), false, &[])),
        ] {
            assert_eq!(parse_bars(text), Ok(read), "{text:?}");
        }
        for text in ["", "16", "12 16", "X 16", "2 X 16@150", "0\u{03A6}16", "\u{03A6}", "TT16@150", "16/150"] {
            assert!(parse_bars(text).unwrap_err().contains("is not a bar text"), "{text:?} is not a bar text");
        }
        // A second group is never dropped: the text is refused with both groups named.
        for text in ["8\u{03A6}16+4\u{03A6}12", "8\u{03A6}16 + 4\u{03A6}12"] {
            assert!(parse_bars(text).unwrap_err().contains("more than one bar group, 8\u{03A6}16 and then 4\u{03A6}12"), "{text:?}");
        }
        for text in ["\u{03A6}10@150+\u{03A6}8@200", "4\u{03A6}16+4\u{03A6}14+4\u{03A6}12"] {
            assert!(parse_bars(text).unwrap_err().contains("more than one bar group"), "{text:?}");
        }

        // ---- every label we write reads back to its type, in every unit ----
        let key = |prefix, a_mm, b_mm, upper_mm| MarkKey {
            prefix,
            a_mm,
            b_mm,
            upper_mm,
            rebar: None,
        };
        let numbered = |key, number| Entry {
            key,
            number,
            name: None,
        };
        let named = |key, number, name: &str| Entry {
            key,
            number,
            name: Some(MarkName::parse(name).unwrap()),
        };
        let ours = [
            numbered(key(Prefix::Column, 300, 600, 0), 1),
            numbered(key(Prefix::Column, 225, 455, 0), 12),
            numbered(key(Prefix::Column, 10, 10, 0), 2),
            numbered(key(Prefix::Column, 10000, 10000, 0), 999),
            numbered(key(Prefix::PlantedColumn, 250, 250, 0), 3),
            numbered(key(Prefix::DroppedBeam, 250, 600, 0), 7),
            numbered(key(Prefix::HiddenBeam, 1200, 250, 0), 2),
            numbered(key(Prefix::RibUnderWall, 350, 400, 0), 1),
            numbered(key(Prefix::InvertedBeam, 250, 600, 500), 1),
            numbered(key(Prefix::InvertedBeam, 205, 755, 1005), 4),
            numbered(key(Prefix::Wall, 225, 0, 0), 4),
            numbered(key(Prefix::Wall, 250, 0, 0), 1),
            numbered(key(Prefix::StrapBeam, 400, 800, 0), 5),
            named(key(Prefix::Column, 400, 400, 0), 8, "CA"),
            named(key(Prefix::Column, 400, 500, 0), 9, "c-a"),
            named(key(Prefix::Column, 400, 600, 0), 10, "CX12"),
            named(key(Prefix::Column, 400, 700, 0), 11, "\u{0639} 2"),
            named(key(Prefix::DroppedBeam, 300, 700, 0), 6, "\u{0639}1"),
            named(key(Prefix::DroppedBeam, 300, 800, 0), 9, "\u{0643}\u{0661}\u{0662}"),
        ];
        for unit in LabelUnit::ALL {
            let mm_per = unit.millimetres();
            for entry in &ours {
                let text = entry.label_text(unit);
                let label = parse_label(&text).unwrap_or_else(|error| panic!("{text}: {error}"));
                let in_mm: Vec<f64> = label.sides.iter().map(|side| side * mm_per).collect();
                let want: Vec<u32> = if entry.key.prefix.is_wall() {
                    vec![entry.key.a_mm]
                } else {
                    vec![entry.key.a_mm, entry.key.b_mm]
                };
                assert_eq!(in_mm.len(), want.len(), "{text}");
                for (read, want) in in_mm.iter().zip(&want) {
                    assert!((read - f64::from(*want)).abs() < 1e-6, "{text}: {read} for {want}");
                }
                let upper = label.upper.map(|upper| upper * mm_per);
                match entry.key.upper_mm {
                    0 => assert_eq!(upper, None, "{text}"),
                    want => assert!((upper.unwrap() - f64::from(want)).abs() < 1e-6, "{text}"),
                }
                assert_eq!(label.mark.map(|mark| mark.text().to_owned()), Some(entry.text()), "{text}");
                assert_eq!(label.unit, None, "{text}: we write no unit");
                match entry.name {
                    None => assert_eq!(
                        (label.prefix.as_str(), label.number),
                        (entry.key.prefix.text(), Some(entry.number)),
                        "{text}"
                    ),
                    Some(name) => {
                        assert_eq!(label.mark, Some(name), "{text}");
                        let parts = match name.text() {
                            "CA" => ("CA", None),
                            "C-A" => ("C", None),
                            "CX12" => ("CX", Some(12)),
                            "\u{0639} 2" => ("\u{0639}", Some(2)),
                            "\u{0639}1" => ("\u{0639}", Some(1)),
                            "\u{0643}12" => ("\u{0643}", Some(12)),
                            other => panic!("{other} is not a name of the list"),
                        };
                        assert_eq!((label.prefix.as_str(), label.number), parts, "{text}");
                    }
                }
                assert_eq!(Prefix::from_text(&label.prefix).is_some(), entry.name.is_none() || label.prefix == "C", "{text}");
            }
        }

        // A separated name of our own prefix is that prefix's number, in the types window as
        // in a label: `C 7` is never given to a type beside the type numbered C7, so the
        // label `C 7 (400X700)` cannot read as the number of two types.
        let mut catalogue = Marks::default();
        let (c7, c11) = (key(Prefix::Column, 300, 600, 0), key(Prefix::Column, 400, 700, 0));
        catalogue.assign_missing([c7, c11]).unwrap();
        catalogue.set_name(&c7, Some("C7")).unwrap();
        assert!(catalogue.set_name(&c11, Some("c 7")).unwrap_err().contains("another type (C7)"));
        catalogue.set_name(&c11, Some("C-11")).unwrap();
        assert_eq!((catalogue.mark(&c11).as_deref(), catalogue.number(&c11)), (Some("C11"), Some(11)));
        let label = parse_label(&catalogue.entry(&c11).unwrap().label_text(LabelUnit::Millimetres)).unwrap();
        assert_eq!((label.prefix.as_str(), label.number), ("C", Some(11)));
    }

    #[test]
    fn slab_texts_read_arabic_digits_decimal_commas_and_thousands() {
        // Arabic-Indic digits, the decimal comma of a length and the thousands separator of a number.
        assert_eq!(normalize("\u{0663},\u{0660}\u{0660}"), "3,00");
        assert_eq!(normalize("\u{0661}\u{066C}\u{0662}\u{0660}\u{0660}"), "1200");
        assert_eq!(crate::structural::units::parse_number("\u{0663},\u{0660}\u{0660}"), Some(3.0));
        assert_eq!(crate::structural::units::parse_number("3,00"), Some(3.0));
    }

    #[test]
    fn slab_bar_texts_read_the_metre_word_and_the_length_word_in_both_alphabets() {
        // `ل=3م` (the keyboard's `G = 3 L` in the xarb font) is a length of 3 m, as `L=3m` is.
        let arabic = parse_bars("5\u{03A6}16\\ \u{0645} \u{0644} = 3 \u{0645}").expect("a bar text");
        assert!(arabic.per_metre);
        assert_eq!((arabic.count, arabic.diameter, arabic.length_mm), (Some(5), 16.0, Some(3000.0)));
        assert_eq!(parse_bars("5\u{03A6}16/m L=3m").unwrap().length_mm, Some(3000.0));
        assert_eq!(parse_bars("8\u{03A6}16/m L=3000").unwrap().length_mm, Some(3000.0));
        assert_eq!(parse_bars("12\u{03A6}16/\u{0645} \u{0633}\u{0645}").map(|b| b.per_metre), Ok(true));
    }

    #[test]
    fn slab_face_words_read_top_and_bottom_in_both_spellings() {
        assert_eq!(face_word("\u{0639}\u{0644}\u{0648}\u{064A}\u{0629}"), Some('T'));
        assert_eq!(face_word("\u{0639}\u{0644}\u{0648}\u{0649}"), Some('T'), "the alef maksura is the yeh");
        assert_eq!(face_word("\u{0633}\u{0641}\u{0644}\u{064A}"), Some('B'));
        assert_eq!(face_word("\u{0627}\u{0636}\u{0627}\u{0641}\u{064A}"), None, "an additional label is no face");
        // The xarb keyboard spelling: `ug,dm` is the top word, `stgdm` the bottom one, `ug,D` the top with the alef maksura.
        assert_eq!(face_word(&decode_keyboard_font("xarb", "ug,dm").unwrap().text), Some('T'));
        assert_eq!(face_word(&decode_keyboard_font("xarb", "stgdm").unwrap().text), Some('B'));
        assert_eq!(face_word(&decode_keyboard_font("xarb", "ug,D").unwrap().text), Some('T'));
        assert_eq!(face_word("top"), Some('T'));
    }
}
