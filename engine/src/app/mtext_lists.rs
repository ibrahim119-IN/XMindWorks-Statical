//! Bullets and Numbering in the in-place MTEXT editor, written the way AutoCAD writes
//! them. An item starts with its marker (`1.`, `A.`, `a.`, or a bullet in the Symbol
//! font) and a tab, and its paragraph hangs the marker at -indent with the text at a
//! tab stop at indent (`\pxi-3,l3,t3;`). The markers are literal text, so the caret,
//! selection and delete act on them like any text; [`renumber`] keeps the numbers in
//! step.

use codec::entities::mtext_format::{MTextFont, ParagraphProperties, SpanProperties, TabStop};

use super::mtext_editor::Cell;

/// The bullet AutoCAD writes: a middle dot in the Symbol font.
pub(crate) const BULLET: char = '\u{00B7}';

/// A Bullets and Numbering menu choice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListChoice {
    /// Removes the marker, the tab and the indents of the selected paragraphs.
    Off,
    Numbered,
    UpperLetters,
    LowerLetters,
    Bulleted,
    /// Restarts the numbering at 1 (or A, a) at the selected paragraphs.
    Start,
    /// Continues the nearest earlier list of the same kind.
    Continue,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ListKind {
    Numbered,
    UpperLetters,
    LowerLetters,
    Bulleted,
}

impl ListKind {
    /// Index of the kind's own counter (bullets have none).
    fn counter(self) -> usize {
        match self {
            ListKind::Numbered => 0,
            ListKind::UpperLetters => 1,
            ListKind::LowerLetters | ListKind::Bulleted => 2,
        }
    }
}

/// A marker at the start of a paragraph: its kind, its value (1 for `1.`, `A.`, `a.`),
/// and its length in cells, the tab included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Marker {
    kind: ListKind,
    value: u32,
    len: usize,
}

/// The indent of list items at a text height: the marker hangs at -indent and the text
/// starts at the tab stop at indent. 0.6 of the height gives AutoCAD's 3 at height 5.
pub(crate) fn list_indent(height: f64) -> f64 {
    (height * 0.6 * 100.0).round() / 100.0
}

/// The Symbol-font span AutoCAD gives a bullet and its tab (`\fSymbol|b0|i0|c2|p18;`).
fn bullet_props() -> SpanProperties {
    let mut font = MTextFont::new("Symbol", "");
    font.bold_explicit = true;
    font.italic_explicit = true;
    font.charset = Some(2);
    font.pitch = Some(18);
    SpanProperties {
        font: Some(font),
        ..SpanProperties::default()
    }
}

/// The marker text for a kind and value: `7.`, `G.`, or `g.` (past 26 the letter
/// repeats, `AA.`), or the bullet.
fn marker_text(kind: ListKind, value: u32) -> String {
    let value = value.max(1);
    match kind {
        ListKind::Numbered => format!("{value}."),
        ListKind::UpperLetters | ListKind::LowerLetters => {
            let base = if kind == ListKind::UpperLetters { b'A' } else { b'a' };
            let letter = char::from(base + ((value - 1) % 26) as u8);
            let repeats = (value - 1) / 26 + 1;
            format!("{}.", letter.to_string().repeat(repeats as usize))
        }
        ListKind::Bulleted => BULLET.to_string(),
    }
}

/// The cells of a marker and the tab after it.
fn marker_cells(kind: ListKind, value: u32) -> Vec<Cell> {
    let props = if kind == ListKind::Bulleted {
        bullet_props()
    } else {
        SpanProperties::default()
    };
    marker_text(kind, value)
        .chars()
        .chain(std::iter::once('\t'))
        .map(|ch| Cell::Char(ch, props.clone()))
        .collect()
}

/// Parse a marker and its tab from the start of a paragraph's text: the kind, the
/// value, and the length of the marker with its tab.
fn parse_marker(chars: &[char]) -> Option<(ListKind, u32, usize)> {
    let tab = chars.iter().take(12).position(|&ch| ch == '\t')?;
    let mark = &chars[..tab];
    let (kind, value) = match mark {
        [ch] if *ch == BULLET => (ListKind::Bulleted, 0),
        [body @ .., '.'] => match body {
            [] => return None,
            [letter] if letter.is_ascii_uppercase() => (
                ListKind::UpperLetters,
                u32::from(*letter) - u32::from('A') + 1,
            ),
            [letter] if letter.is_ascii_lowercase() => (
                ListKind::LowerLetters,
                u32::from(*letter) - u32::from('a') + 1,
            ),
            digits if digits.iter().all(|ch| ch.is_ascii_digit()) => (
                ListKind::Numbered,
                digits.iter().collect::<String>().parse().ok()?,
            ),
            _ => return None,
        },
        _ => return None,
    };
    Some((kind, value, tab + 1))
}

/// The cell index at which each paragraph starts (the first is 0).
fn paragraph_starts(cells: &[Cell]) -> Vec<usize> {
    let mut starts = vec![0];
    starts.extend(
        cells
            .iter()
            .enumerate()
            .filter(|(_, cell)| matches!(cell, Cell::Break(..)))
            .map(|(index, _)| index + 1),
    );
    starts
}

/// The index of the paragraph that holds cell `index`.
pub(crate) fn paragraph_at(cells: &[Cell], index: usize) -> usize {
    cells
        .iter()
        .take(index.min(cells.len()))
        .filter(|cell| matches!(cell, Cell::Break(..)))
        .count()
}

/// The marker a paragraph starts with, read from the characters at its start.
fn marker_at(cells: &[Cell], start: usize) -> Option<Marker> {
    let chars: Vec<char> = cells
        .get(start..)
        .unwrap_or(&[])
        .iter()
        .take(13)
        .map_while(|cell| match cell {
            Cell::Char(ch, _) => Some(*ch),
            _ => None,
        })
        .collect();
    let (kind, value, len) = parse_marker(&chars)?;
    Some(Marker { kind, value, len })
}

/// Edit the paragraph properties of paragraph `index`. Paragraph 0 keeps its properties
/// outside the cells; each later paragraph keeps them on the break that opens it.
fn set_paragraph_props(
    para0: &mut ParagraphProperties,
    cells: &mut [Cell],
    index: usize,
    edit: impl FnOnce(&mut ParagraphProperties),
) {
    if index == 0 {
        edit(para0);
        return;
    }
    if let Some(Cell::Break(props, _)) = cells
        .iter_mut()
        .filter(|cell| matches!(cell, Cell::Break(..)))
        .nth(index - 1)
    {
        edit(props);
    }
}

/// Give paragraph `index` the list's hanging indent, or take it away (`None`).
fn set_list_indent(para0: &mut ParagraphProperties, cells: &mut [Cell], index: usize, indent: Option<f64>) {
    set_paragraph_props(para0, cells, index, |props| match indent {
        Some(indent) => {
            props.first_line_indent = Some(-indent);
            props.left_margin = Some(indent);
            props.tab_stops = vec![TabStop::Left(indent)];
        }
        None => {
            props.first_line_indent = None;
            props.left_margin = None;
            props.tab_stops.clear();
        }
    });
}

/// Replace `range` of the cells with `new`, moving the caret with them: a caret after
/// the range moves by the change in size, a caret inside it goes to the range's start.
fn replace_cells(cells: &mut Vec<Cell>, range: std::ops::Range<usize>, new: Vec<Cell>, caret: &mut usize) {
    let (start, end) = (range.start, range.end);
    let delta = new.len() as isize - (end - start) as isize;
    cells.splice(range, new);
    if *caret >= end {
        *caret = (*caret as isize + delta) as usize;
    } else if *caret > start {
        *caret = start;
    }
}

/// The value a plain numbered choice gives its first item: one more than the item just
/// before it when that is an item of the same kind, else 1.
fn adjacent_value(cells: &[Cell], starts: &[usize], first: usize, kind: ListKind) -> u32 {
    first
        .checked_sub(1)
        .and_then(|before| marker_at(cells, starts[before]))
        .filter(|marker| marker.kind == kind)
        .map_or(1, |marker| marker.value + 1)
}

/// The value of the nearest item of `kind` before paragraph `first`.
fn earlier_value(cells: &[Cell], starts: &[usize], first: usize, kind: ListKind) -> Option<u32> {
    (0..first).rev().find_map(|index| {
        marker_at(cells, starts[index])
            .filter(|marker| marker.kind == kind)
            .map(|marker| marker.value)
    })
}

/// Apply a Bullets and Numbering choice to paragraphs `first..=last`. Returns the caret
/// moved with the cells the choice changes.
pub(crate) fn apply(
    para0: &mut ParagraphProperties,
    cells: &mut Vec<Cell>,
    mut caret: usize,
    first: usize,
    last: usize,
    choice: ListChoice,
    indent: f64,
) -> usize {
    let starts = paragraph_starts(cells);
    let last = last.min(starts.len() - 1);
    let first = first.min(last);
    let kind = match choice {
        ListChoice::Off => None,
        ListChoice::Numbered => Some(ListKind::Numbered),
        ListChoice::UpperLetters => Some(ListKind::UpperLetters),
        ListChoice::LowerLetters => Some(ListKind::LowerLetters),
        ListChoice::Bulleted => Some(ListKind::Bulleted),
        ListChoice::Start | ListChoice::Continue => Some(
            marker_at(cells, starts[first]).map_or(ListKind::Numbered, |marker| marker.kind),
        ),
    };
    let first_value = match (choice, kind) {
        (_, None) | (_, Some(ListKind::Bulleted)) => 0,
        (ListChoice::Start, _) => 1,
        (ListChoice::Continue, Some(kind)) => {
            earlier_value(cells, &starts, first, kind).map_or(1, |value| value + 1)
        }
        (_, Some(kind)) => adjacent_value(cells, &starts, first, kind),
    };
    let mut previous_value = first_value;
    for index in first..=last {
        // Paragraph starts move as markers change length, so they are read afresh.
        let start = paragraph_starts(cells)[index];
        let existing = marker_at(cells, start).map_or(0, |marker| marker.len);
        let new_cells = match kind {
            None => Vec::new(),
            Some(kind) => {
                let value = if index == first {
                    first_value
                } else if kind == ListKind::Bulleted {
                    0
                } else {
                    previous_value + 1
                };
                previous_value = value;
                marker_cells(kind, value)
            }
        };
        replace_cells(cells, start..start + existing, new_cells, &mut caret);
        set_list_indent(para0, cells, index, kind.map(|_| indent));
    }
    renumber(cells, caret)
}

/// Renumber the lists. Consecutive items of one kind count on from the first: an item
/// after one of the same kind is one more than it. A 1 (A, a) starts a count again.
/// An item that starts a run keeps its own value only when an earlier list of its kind
/// exists (Continue), so a list that loses its first item starts again at 1. Markers
/// that change length move the caret with them. Returns the caret.
pub(crate) fn renumber(cells: &mut Vec<Cell>, mut caret: usize) -> usize {
    let starts = paragraph_starts(cells);
    let markers: Vec<Option<Marker>> = starts.iter().map(|&start| marker_at(cells, start)).collect();
    let mut values: Vec<Option<u32>> = vec![None; markers.len()];
    let mut earlier = [false; 3];
    let mut previous: Option<(ListKind, u32)> = None;
    for (index, marker) in markers.iter().enumerate() {
        let Some(marker) = marker else {
            previous = None;
            continue;
        };
        if marker.kind == ListKind::Bulleted {
            values[index] = Some(0);
            previous = Some((ListKind::Bulleted, 0));
            continue;
        }
        let adjacent = previous
            .filter(|(kind, _)| *kind == marker.kind)
            .map(|(_, value)| value);
        let value = match adjacent {
            Some(value) if marker.value != 1 => value + 1,
            _ if marker.value == 1 => 1,
            _ if earlier[marker.kind.counter()] => marker.value,
            _ => 1,
        };
        values[index] = Some(value);
        earlier[marker.kind.counter()] = true;
        previous = Some((marker.kind, value));
    }
    // Rewrite from the last paragraph back, so the earlier paragraph starts stay valid.
    for index in (0..markers.len()).rev() {
        let (Some(marker), Some(value)) = (markers[index], values[index]) else {
            continue;
        };
        if marker.kind == ListKind::Bulleted || value == marker.value {
            continue;
        }
        replace_cells(
            cells,
            starts[index]..starts[index] + marker.len,
            marker_cells(marker.kind, value),
            &mut caret,
        );
    }
    caret
}

/// The list a Tab or Space typed after `1.`, `a.`, `A.`, `-` or `*` at the start of a
/// paragraph makes of it (auto lists). Returns the kind, the value, and the length of the
/// typed text the marker replaces.
fn auto_list_prefix(cells: &[Cell], caret: usize) -> Option<(ListKind, u32, usize)> {
    let caret = caret.min(cells.len());
    let start = paragraph_starts(cells)
        .into_iter()
        .filter(|&start| start <= caret)
        .last()?;
    let mut text = Vec::new();
    for cell in &cells[start..caret] {
        match cell {
            Cell::Char(ch, _) => text.push(*ch),
            _ => return None,
        }
    }
    let (kind, value) = match text.as_slice() {
        ['-'] | ['*'] => (ListKind::Bulleted, 0),
        [digits @ .., '.'] if !digits.is_empty() && digits.iter().all(|ch| ch.is_ascii_digit()) => (
            ListKind::Numbered,
            digits.iter().collect::<String>().parse().ok()?,
        ),
        [letter, '.'] if letter.is_ascii_uppercase() => (
            ListKind::UpperLetters,
            u32::from(*letter) - u32::from('A') + 1,
        ),
        [letter, '.'] if letter.is_ascii_lowercase() => (
            ListKind::LowerLetters,
            u32::from(*letter) - u32::from('a') + 1,
        ),
        _ => return None,
    };
    Some((kind, value, text.len()))
}

/// Whether the item at `caret` has no text after its marker, so Enter ends its list.
fn item_is_empty(cells: &[Cell], caret: usize) -> bool {
    let starts = paragraph_starts(cells);
    let index = paragraph_at(cells, caret);
    let start = starts[index];
    let end = starts.get(index + 1).map_or(cells.len(), |next| next - 1);
    marker_at(cells, start).is_some_and(|marker| start + marker.len == end)
}

/// What typing `text` at `caret` does to lists: a Tab or Space after an auto marker
/// makes the paragraph an item, and Enter on an empty item ends its list. Returns the
/// new caret when the typing is handled here, `None` for the ordinary insert.
pub(crate) fn type_in_list(
    para0: &mut ParagraphProperties,
    cells: &mut Vec<Cell>,
    caret: usize,
    text: &str,
    indent: f64,
    auto: bool,
) -> Option<usize> {
    if auto && (text == "\t" || text == " ") {
        if let Some((kind, value, typed)) = auto_list_prefix(cells, caret) {
            let mut caret = caret;
            let start = caret - typed;
            replace_cells(cells, start..caret, marker_cells(kind, value), &mut caret);
            let index = paragraph_at(cells, start);
            set_list_indent(para0, cells, index, Some(indent));
            return Some(renumber(cells, caret));
        }
    }
    if text == "\\P" && item_is_empty(cells, caret) {
        let index = paragraph_at(cells, caret);
        return Some(apply(para0, cells, caret, index, index, ListChoice::Off, indent));
    }
    None
}

/// The properties text typed at `caret` takes when the caret sits just past a list
/// marker's tab. The marker's own cells keep the bullet's Symbol span, but typed text
/// must not inherit it, or the item's words would be set in Symbol. `None` anywhere else,
/// where the character before the caret decides.
pub(super) fn typed_props_after_marker(cells: &[Cell], caret: usize) -> Option<SpanProperties> {
    if caret == 0 || caret > cells.len() {
        return None;
    }
    let paragraph = paragraph_at(cells, caret - 1);
    let start = *paragraph_starts(cells).get(paragraph)?;
    let marker = marker_at(cells, start)?;
    (caret == start + marker.len).then(SpanProperties::default)
}

/// After Enter has started a new paragraph at `caret`, when the paragraph before it is an
/// item of a list the new paragraph starts its own item: the next number, or the same
/// bullet. Returns the caret, moved past the new marker.
pub(crate) fn continue_after_break(cells: &mut Vec<Cell>, caret: usize) -> usize {
    let index = paragraph_at(cells, caret);
    if index == 0 {
        return caret;
    }
    let starts = paragraph_starts(cells);
    let Some(before) = marker_at(cells, starts[index - 1]) else {
        return caret;
    };
    let value = if before.kind == ListKind::Bulleted {
        0
    } else {
        before.value + 1
    };
    let mut caret = caret;
    replace_cells(cells, caret..caret, marker_cells(before.kind, value), &mut caret);
    renumber(cells, caret)
}
