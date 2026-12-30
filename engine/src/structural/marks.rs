//! The mark catalogue: the number each column, beam and wall type is known by (`C1`, `HB3`, `W2`).
//!
//! A drawing has one catalogue, stored as the XRecord `TYREX_STRUCTURAL_MARKS` in the
//! Model layout's extension dictionary, beside the settings record `TYREX_STRUCTURAL_STYLE`
//! (a sibling record, because the style writer keeps only its own codes). Element records
//! are not touched. The record holds
//!
//! - code 70, Int16: the format version, [`MARKS_VERSION`];
//! - code 71, Int16: the label switch, 0 or 1;
//! - code 72, Int16, only when it is not the default: the unit the labels write a section in
//!   ([`LabelUnit`]), 0 millimetres, 1 centimetres, 2 metres. A record without it reads as
//!   millimetres, so a catalogue in millimetres is stored exactly as it was before the unit
//!   existed, and a build that does not know the code refuses a record that has it rather
//!   than writing the labels in the wrong unit;
//! - code 1, String, one per type: JSON `{"p":"HB","a":600,"b":500,"u":0,"n":3}`, the
//!   prefix, the two section sides and the upper height in whole millimetres (see
//!   [`MarkKey`]) and the number. A wall's is `{"p":"W","a":250,"b":0,"u":0,"n":1}`: the
//!   thickness in `a`, and `b` and `u` always 0 (a reader refuses a `W` entry that has a
//!   second side, an upper height or no thickness). A wall is numbered by its thickness
//!   alone, whatever its state. The format version stays 1: a catalogue with no wall has no
//!   `W` entry and is stored byte for byte as it was, and a build that does not know the
//!   prefix refuses a catalogue that has one ("unknown prefix W") rather than guess.
//!   A column type with reinforcement adds the member `"r"` after `"n"`, the fields of
//!   [`ColumnBars`] by name: `{"p":"C","a":300,"b":600,"u":0,"n":2,"r":{"bar":16,"tie":8,
//!   "nb":3,"nh":5,"held_b":[0,1,2],"held_h":[0,4],"s":150.0,"se":100.0,"ze":600.0}}`
//!   (the faces are B the smaller side and H the larger, so a column turned 90 degrees with
//!   the same steel is the same type). A beam type with reinforcement adds `"r"` after `"n"`
//!   in the form of [`BeamBars`]: `{"p":"B","a":250,"b":600,"u":0,"n":3,"r":{"bottom":
//!   [[3,16,1],[3,16,2]],"bottom_add":[],"top":[[4,16,1]],"support":[[[2,16,1]],[[2,16,1]]],
//!   "places":"left_right","holds":"total","side":{"per_face":{"n":2,"dia":12}},"stirrups":
//!   {"dia":10,"legs":2,"end":{"mm":150.0},"mid":{"mm":200.0}}}}`, each bar set as
//!   `[n, dia, layer]` groups. A type with none has no `"r"`,
//!   so a catalogue without reinforcement is stored byte for byte as it was. An `"r"` that
//!   is not exactly the fields of its kind, that breaks a sanity rule of [`ColumnBars`] or
//!   [`BeamBars`], or that is on a prefix other than `C`, `PC`, `B`, `HB`, `RIP`, `IB` and
//!   `SB` makes the catalogue unreadable. A column
//!   type with own ties ([`super::rebar::OwnTies`]) has them as `"ties"` in its `"r"`.
//!   A type the engineer named himself (the types window, SD1 step 3b) adds `"m"`, the name
//!   it is drawn and scheduled by in place of its prefix and number ([`MarkName`]); the
//!   number stays, for the order and the next free number.
//!
//! A type keeps its number until the engineer renumbers ([`renumber`], the STRNUMBER
//! command); nothing here moves a mark by itself. Everything is a pure function of the
//! drawing or of a [`Marks`] value, so the app, the AutoCAD session and the schedule
//! share one set of rules.

use std::collections::{BTreeMap, BTreeSet};

use codec::objects::{XRecordEntry, XRecordValue};
use codec::{CadDocument, EntityType};
use serde::{Deserialize, Serialize};

use super::rebar::{BeamBars, ColumnBars, TypeBars};
use super::schedule::Schedule;
use super::style::settings_owner;
use super::{BeamKind, ColumnState, StructKind, StructRecord};

/// The name of the catalogue XRecord.
pub const MARKS_RECORD: &str = "TYREX_STRUCTURAL_MARKS";
/// The catalogue format this build writes and reads.
pub const MARKS_VERSION: i16 = 1;

/// The letters in front of a mark's number. Each prefix counts its own numbers, so
/// `C1` and `PC1` are different types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Prefix {
    /// `C`: a continuous, stopped or wrapped column.
    Column,
    /// `PC`: a planted column.
    PlantedColumn,
    /// `B`: a dropped beam.
    DroppedBeam,
    /// `HB`: a hidden beam.
    HiddenBeam,
    /// `RIP`: a rib under a wall.
    RibUnderWall,
    /// `IB`: an inverted beam.
    InvertedBeam,
    /// `W`: a wall, by thickness. After the beams, so every older prefix keeps its place in the order.
    Wall,
    /// `SB`: a strap beam of the foundation. Last, so every older prefix keeps its place.
    StrapBeam,
}

impl Prefix {
    /// Every prefix, columns first, in the order the catalogue lists them.
    pub const ALL: [Prefix; 8] = [
        Prefix::Column,
        Prefix::PlantedColumn,
        Prefix::DroppedBeam,
        Prefix::HiddenBeam,
        Prefix::RibUnderWall,
        Prefix::InvertedBeam,
        Prefix::Wall,
        Prefix::StrapBeam,
    ];

    /// The letters of the mark.
    pub fn text(self) -> &'static str {
        match self {
            Prefix::Column => "C",
            Prefix::PlantedColumn => "PC",
            Prefix::DroppedBeam => "B",
            Prefix::HiddenBeam => "HB",
            Prefix::RibUnderWall => "RIP",
            Prefix::InvertedBeam => "IB",
            Prefix::Wall => "W",
            Prefix::StrapBeam => "SB",
        }
    }

    /// The prefix whose letters are `text`, exactly (capitals): only our own letters, so a
    /// foreign prefix such as `ك` is never one of ours by this test.
    pub(crate) fn from_text(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|prefix| prefix.text() == text)
    }

    /// Whether the prefix numbers columns.
    pub fn is_column(self) -> bool {
        matches!(self, Prefix::Column | Prefix::PlantedColumn)
    }

    /// Whether the prefix numbers walls (the rest number beams).
    pub fn is_wall(self) -> bool {
        self == Prefix::Wall
    }

    /// What a type of the prefix is, beside a mark of the prefix `read_as`, as a proposed
    /// name's reason says it: `C3 is planted: PC3`, `B3 is a column: C3`.
    fn kind(self, read_as: Prefix) -> &'static str {
        match self {
            Prefix::Column if read_as.is_column() => "not planted",
            Prefix::PlantedColumn if read_as.is_column() => "planted",
            Prefix::Column => "a column",
            Prefix::PlantedColumn => "a planted column",
            Prefix::DroppedBeam => "a dropped beam",
            Prefix::HiddenBeam => "a hidden beam",
            Prefix::RibUnderWall => "a rib under a wall",
            Prefix::InvertedBeam => "an inverted beam",
            Prefix::Wall => "a wall",
            Prefix::StrapBeam => "a strap beam",
        }
    }

    /// The prefix a beam of `kind` takes.
    fn of_beam(kind: BeamKind) -> Self {
        match kind {
            BeamKind::Dropped => Prefix::DroppedBeam,
            BeamKind::Hidden => Prefix::HiddenBeam,
            BeamKind::RibUnderWall => Prefix::RibUnderWall,
            BeamKind::Inverted => Prefix::InvertedBeam,
            BeamKind::Strap => Prefix::StrapBeam,
        }
    }
}

/// A size in whole millimetres. Record sizes are snapped to 0.1 cm, so this is exact.
fn mm(cm: f64) -> u32 {
    (cm * 10.0).round() as u32
}

/// What one mark stands for: a prefix and a section, in whole millimetres. A column's
/// `a_mm` is its smaller side and `b_mm` its larger, so 30x60 and 60x30 are one type
/// and a continuous column shares its mark with a stopped one of the same size. A
/// beam's are its width and depth. A wall's is its thickness alone, in `a_mm`, whatever
/// its state, so Continuous, Stopped, Planted and Rotated walls of one thickness are one
/// type (the state is already on the plan as the hatch). `upper_mm` is the upper height
/// of an inverted beam and 0 for every other type. A column or beam type is also its
/// reinforcement: `rebar` is what the engineer stated for the column or the beam, and `None`
/// for one that has none (and for every wall), so two columns of one section, or two beams of
/// one section and kind, with different bars are two types, and so is a type with bars and
/// the same section without.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct MarkKey {
    /// The prefix of the type's mark.
    pub prefix: Prefix,
    /// The smaller side of a column, the width of a beam, or the thickness of a wall.
    pub a_mm: u32,
    /// The larger side of a column, or the depth of a beam; 0 for a wall.
    pub b_mm: u32,
    /// The upper height of an inverted beam; 0 for every other type.
    pub upper_mm: u32,
    /// The reinforcement of a column or beam type; `None` when not set, and for walls.
    pub rebar: Option<TypeBars>,
}

impl MarkKey {
    /// The type a column, beam or wall record falls under; `None` for every other object.
    pub fn of(kind: &StructKind) -> Option<Self> {
        match kind {
            StructKind::Column {
                width_cm,
                depth_cm,
                state,
                rebar,
            } => {
                let (width, depth) = (mm(*width_cm), mm(*depth_cm));
                Some(Self {
                    prefix: if *state == ColumnState::Planted {
                        Prefix::PlantedColumn
                    } else {
                        Prefix::Column
                    },
                    a_mm: width.min(depth),
                    b_mm: width.max(depth),
                    upper_mm: 0,
                    rebar: rebar.map(TypeBars::Column),
                })
            }
            StructKind::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                rebar,
            } => Some(Self {
                prefix: Prefix::of_beam(*kind),
                a_mm: mm(*width_cm),
                b_mm: mm(*depth_cm),
                upper_mm: if *kind == BeamKind::Inverted {
                    mm(*upper_cm)
                } else {
                    0
                },
                rebar: rebar.map(TypeBars::Beam),
            }),
            StructKind::Wall { thickness_cm, .. } => Some(Self {
                prefix: Prefix::Wall,
                a_mm: mm(*thickness_cm),
                b_mm: 0,
                upper_mm: 0,
                rebar: None,
            }),
            _ => None,
        }
    }

    /// The order STRNUMBER numbers a prefix's types in, smallest first: the section area,
    /// then the larger side, then the smaller side. The rest keeps the order total, so
    /// two types the first three do not tell apart (a 25x80 and an 80x25 beam, two
    /// inverted beams of one section) always number the same way. A wall has no section
    /// area, so it goes by thickness alone, thinnest first. Columns of one section go
    /// without reinforcement first, then by their reinforcement, and so do beams of one
    /// section and kind.
    fn size_order(&self) -> (u64, u32, u32, u32, u32, u32, Option<TypeBars>) {
        if self.prefix.is_wall() {
            return (0, self.a_mm, self.a_mm, self.a_mm, 0, 0, None);
        }
        let (larger, smaller) = (self.a_mm.max(self.b_mm), self.a_mm.min(self.b_mm));
        (
            u64::from(self.a_mm) * u64::from(self.b_mm),
            larger,
            smaller,
            self.a_mm,
            self.b_mm,
            self.upper_mm,
            self.rebar,
        )
    }
}

/// The unit a label writes a section in (code 72). The catalogue itself always keeps
/// millimetres; the unit only decides how a label shows them, drawing-wide.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum LabelUnit {
    /// `250X600`: whole millimetres. What a drawing without the code uses.
    #[default]
    Millimetres,
    /// `25X60`: centimetres, one decimal only when not whole (`22.5`).
    Centimetres,
    /// `0.25X0.60`: metres, two decimals, three when needed (`0.225`).
    Metres,
}

impl LabelUnit {
    /// Every unit, in the order the prompt lists them.
    pub const ALL: [LabelUnit; 3] = [
        LabelUnit::Millimetres,
        LabelUnit::Centimetres,
        LabelUnit::Metres,
    ];

    /// The unit's code in the record.
    fn code(self) -> i16 {
        match self {
            LabelUnit::Millimetres => 0,
            LabelUnit::Centimetres => 1,
            LabelUnit::Metres => 2,
        }
    }

    /// The unit a stored code names.
    fn from_code(code: i16) -> Option<Self> {
        Self::ALL.into_iter().find(|unit| unit.code() == code)
    }

    /// The unit's short name, as the command line writes it: `mm`, `cm`, `m`.
    pub fn word(self) -> &'static str {
        match self {
            LabelUnit::Millimetres => "mm",
            LabelUnit::Centimetres => "cm",
            LabelUnit::Metres => "m",
        }
    }

    /// How many millimetres one of this unit is: 1, 10 or 1000. The one factor every reader
    /// of a written length takes it by, so a unit is scaled the same way everywhere.
    pub fn millimetres(self) -> f64 {
        match self {
            LabelUnit::Millimetres => 1.0,
            LabelUnit::Centimetres => 10.0,
            LabelUnit::Metres => 1000.0,
        }
    }

    /// One length, given in whole millimetres, as a label writes it in this unit.
    pub fn length(self, mm: u32) -> String {
        match self {
            LabelUnit::Millimetres => mm.to_string(),
            LabelUnit::Centimetres => {
                if mm % 10 == 0 {
                    (mm / 10).to_string()
                } else {
                    format!("{}.{}", mm / 10, mm % 10)
                }
            }
            LabelUnit::Metres => {
                if mm % 10 == 0 {
                    format!("{}.{:02}", mm / 1000, mm % 1000 / 10)
                } else {
                    format!("{}.{:03}", mm / 1000, mm % 1000)
                }
            }
        }
    }

    /// The sides of a section, given in whole millimetres, as a label writes them in this
    /// unit, joined by a capital X: `250X600`. The one formatter every sized label goes
    /// through, so a column or a wall size takes the unit the same way a beam does.
    pub fn sizes(self, sides_mm: &[u32]) -> String {
        sides_mm
            .iter()
            .map(|side| self.length(*side))
            .collect::<Vec<_>>()
            .join("X")
    }
}

/// Whether `ch` is a letter of a mark: a Latin capital or an Arabic letter (U+0621 to
/// U+064A). The one test [`MarkName`] and the label reader ([`super::plan_text`]) share.
pub(crate) fn is_mark_letter(ch: char) -> bool {
    ch.is_ascii_uppercase() || ('\u{0621}'..='\u{064A}').contains(&ch)
}

/// The characters that may stand between a mark's letters and what follows them, one at
/// most: `C-7`, `C_7`, `C.7`, `C 7`, `C-A`. The one set [`MarkName::parse`],
/// [`MarkName::prefix_and_number`] and [`MarkName::key`] read, and the separator a label may
/// write after its mark ([`super::plan_text::parse_label`]).
pub(crate) const MARK_SEPARATORS: [char; 4] = ['-', '_', '.', ' '];

/// A name the engineer gives a type in place of its prefix and number, the rule of the
/// schedules the kit reads (`XdSchedules.ColumnMark`): 1 to 3 letters (Latin or Arabic), then
/// either nothing, 1 to 3 digits (one of [`MARK_SEPARATORS`] before them allowed) that one
/// letter may follow, or one letter set apart by one of those. Kept in capitals: `CA`, `C-A`,
/// `CX12`, `ع1`, `C1A`, `C-1A`. Letters, a separator and digits are that prefix's number
/// however the office spaces them: `C-7`, `C 7`, `C.7` and `C7` are one mark
/// ([`MarkName::prefix_and_number`]); a letter after the digits makes a name, never a number
/// (`C1A` is the type that took the name C1A, beside the type C1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct MarkName {
    bytes: [u8; 16],
    len: u8,
}

impl MarkName {
    /// The name `text` (spaces around it dropped, Latin letters made capitals), or why it is
    /// not a mark. The text is read in its normal form ([`super::plan_text::normalize`]), so
    /// `ك١` typed with Arabic-Indic digits is the name `ك1`, and a name read from a plan label
    /// and one typed in the types window compare equal. Plain ASCII text is left as it is, so
    /// every Latin name reads as it always did.
    pub fn parse(text: &str) -> Result<Self, String> {
        let name = super::plan_text::normalize(text).trim().to_uppercase();
        let letter = is_mark_letter;
        let separator = |ch: char| MARK_SEPARATORS.contains(&ch);
        let chars: Vec<char> = name.chars().collect();
        let lead = chars.iter().take_while(|ch| letter(**ch)).count();
        let rest = &chars[lead..];
        let suffix_good = match rest {
            [] => true,
            [sep, ch] if separator(*sep) && letter(*ch) => true,
            _ => {
                let digits = if rest.first().is_some_and(|ch| separator(*ch)) {
                    &rest[1..]
                } else {
                    rest
                };
                let digits = match digits.split_last() {
                    Some((last, before)) if letter(*last) => before,
                    _ => digits,
                };
                (1..=3).contains(&digits.len()) && digits.iter().all(char::is_ascii_digit)
            }
        };
        if !(1..=3).contains(&lead) || !suffix_good {
            return Err(format!(
                "\"{}\" is not a mark: write 1 to 3 letters, then 1 to 3 digits (one letter may follow them) or one letter set apart (C7, C7A, CA, C-A, CX12)",
                text.trim()
            ));
        }
        let mut stored = Self {
            bytes: [0; 16],
            len: name.len() as u8,
        };
        stored.bytes[..name.len()].copy_from_slice(name.as_bytes());
        Ok(stored)
    }

    /// The name as it is drawn.
    pub fn text(&self) -> &str {
        std::str::from_utf8(&self.bytes[..usize::from(self.len)]).unwrap_or_default()
    }

    /// The name with every separator left out: `C-1`, `C 1` and `C1` give `C1`, `C-1A` and
    /// `C1A` give `C1A`. Two names of one key read as one mark, so they never name two types
    /// ([`Marks::set_names`]) and a plan or schedule mark finds its type by it.
    pub fn key(&self) -> String {
        self.text()
            .chars()
            .filter(|ch| !MARK_SEPARATORS.contains(ch))
            // An alef written with a hamza or a madda is the same letter of a mark: a plan writes one form and
            // its schedule the other for one beam.
            .map(|ch| match ch {
                '\u{0623}' | '\u{0625}' | '\u{0622}' => '\u{0627}',
                other => other,
            })
            .collect()
    }

    /// The letters the mark starts with and the number after them, one separator allowed
    /// between: `C-7`, `C 7`, `C.7` and `C7` are all `C` and 7, `ك 2` is `ك` and 2, `C-A` and
    /// `CA` have no number. The one splitter of a mark: the types window decides with it
    /// whether a typed name is a prefix's number ([`Marks::set_name`]) and the plan reader
    /// reads a label's mark with it ([`super::plan_text::parse_label`]), so one text has one
    /// reading.
    pub(crate) fn prefix_and_number(&self) -> (String, Option<u32>) {
        let text = self.text();
        let prefix: String = text.chars().take_while(|ch| is_mark_letter(*ch)).collect();
        let rest = &text[prefix.len()..];
        let digits = rest.strip_prefix(MARK_SEPARATORS).unwrap_or(rest);
        let number = if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
            digits.parse().ok()
        } else {
            None
        };
        (prefix, number)
    }
}

/// One type with its number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Entry {
    /// The type.
    pub key: MarkKey,
    /// Its number, from 1, within the type's prefix.
    pub number: u32,
    /// The name the engineer gave it, drawn in place of the prefix and number.
    pub name: Option<MarkName>,
}

impl Entry {
    /// The mark as it is drawn and scheduled, `HB3`, or the type's own name.
    pub fn text(&self) -> String {
        match &self.name {
            Some(name) => name.text().to_owned(),
            None => format!("{}{}", self.key.prefix.text(), self.number),
        }
    }

    /// How the mark reads: its letters and its number, by the one splitter
    /// ([`MarkName::prefix_and_number`]). A type with no name reads as its prefix and number.
    fn reading(&self) -> (String, Option<u32>) {
        match &self.name {
            Some(name) => name.prefix_and_number(),
            None => (self.key.prefix.text().to_owned(), Some(self.number)),
        }
    }

    /// The mark the type shows now with its separators left out ([`MarkName::key`]): the key a
    /// plan or schedule label is compared by ([`super::plan_text::Label::key`]). A named type is
    /// known by its name only, never by the prefix and number it no longer shows.
    pub(crate) fn key_text(&self) -> String {
        match &self.name {
            Some(name) => name.key(),
            None => self.text(),
        }
    }

    /// The text the element label writes on the plan: the mark and the type's size in
    /// `unit`, so the plan tells the types apart without the schedule. A column's is its
    /// smaller side then its larger, `C1 (300X600)` in millimetres, `C1 (30X60)` in
    /// centimetres, `C1 (0.30X0.60)` in metres, whichever way it was drawn. A beam's is
    /// its width then depth, `B3 (300X600)`; an inverted beam adds its upper height,
    /// `IB1 (250X600 UP 500)`. A wall's is its thickness alone, `W1 (250)`, `W1 (25)`,
    /// `W1 (0.25)`. Every size goes through the one formatter, [`LabelUnit::sizes`]; see
    /// [`LabelUnit`] for the decimals. The catalogue itself keeps millimetres, and
    /// [`Entry::text`] stays the bare mark, as the schedule shows it.
    pub fn label_text(&self, unit: LabelUnit) -> String {
        let key = &self.key;
        let sides = if key.prefix.is_wall() {
            unit.sizes(&[key.a_mm])
        } else if key.b_mm == 0 {
            // A beam whose depth is unknown (`record::UNKNOWN_DEPTH_CM`, stored as 0): `B3 (300X?)`, never a depth of 0.
            format!("{}X?", unit.sizes(&[key.a_mm]))
        } else {
            unit.sizes(&[key.a_mm, key.b_mm])
        };
        if key.upper_mm > 0 {
            format!("{} ({sides} UP {})", self.text(), unit.length(key.upper_mm))
        } else {
            format!("{} ({sides})", self.text())
        }
    }
}

/// A drawing's catalogue: the label switch, the unit of the label sizes and the number
/// of each type. Entries are kept in prefix order, then number order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Marks {
    labels_on: bool,
    label_unit: LabelUnit,
    entries: Vec<Entry>,
}

/// The name proposed for a type read from a foreign plan or schedule ([`Marks::propose_names`]).
#[derive(Debug, Clone, PartialEq)]
pub struct Proposal {
    /// The type.
    pub key: MarkKey,
    /// The mark the foreign drawing gives it; for a type that gives its name up to another,
    /// the mark it had.
    pub wanted: MarkName,
    /// The name the type takes; `None` when it keeps its own number, or takes the next one.
    pub name: Option<MarkName>,
    /// Why `name` is not `wanted`, or what else the name changes, for the review.
    pub why: Option<String>,
}

/// The type among `entries`, other than `key`, that already reads as `name`: the same text, the
/// same letters and number (`ع 1` beside a type named `ع1`), the same text once the separators
/// are left out (`C-1A` beside `C1A`), or, for a name that is `key`'s own prefix and a number,
/// the type with that number. The one test of a name taken, for naming and for proposing.
fn holder<'a>(entries: impl IntoIterator<Item = &'a Entry>, key: &MarkKey, name: &MarkName) -> Option<&'a Entry> {
    let reading = name.prefix_and_number();
    let own_number = reading.1.filter(|_| reading.0 == key.prefix.text());
    let spelled = name.key();
    entries.into_iter().find(|entry| {
        entry.key != *key
            && (entry.text() == name.text()
                || (reading.1.is_some() && entry.reading() == reading)
                || entry.key_text() == spelled
                || own_number.is_some_and(|number| entry.key.prefix == key.prefix && entry.number == number))
    })
}

/// The first of `name` followed by A, B, ... (`C1A`, `C1B`) that is a mark and that no type of
/// `entries` other than `key` holds. Only a name that ends in a digit takes a letter: `CA`
/// never becomes `CAA`.
fn first_free(entries: &[Entry], key: &MarkKey, name: &MarkName) -> Option<MarkName> {
    if !name.text().ends_with(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
    ('A'..='Z')
        .filter_map(|letter| MarkName::parse(&format!("{}{letter}", name.text())).ok())
        .find(|candidate| holder(entries, key, candidate).is_none())
}

/// How the name typed for `key` is read: `None` takes the type's name off (no text, or
/// spaces only); else the name, with its number when it is the type's own prefix and a number
/// (`C7`, `C-7` or `C 7` for a `C` type), or why it cannot be the type's name: it is not a
/// mark, it is another prefix's numbered form (`B3` for a column), or its number is 0.
fn naming(key: &MarkKey, typed: Option<&str>) -> Result<Option<(MarkName, Option<u32>)>, String> {
    let Some(text) = typed.filter(|text| !text.trim().is_empty()) else {
        return Ok(None);
    };
    let name = MarkName::parse(text)?;
    let own_number = match name.prefix_and_number() {
        (letters, Some(number)) if letters == key.prefix.text() => Some(number),
        (letters, Some(_)) => {
            if let Some(prefix) = Prefix::from_text(&letters) {
                return Err(format!(
                    "{} is how {} types are numbered; give the type another name.",
                    name.text(),
                    prefix.text()
                ));
            }
            None
        }
        (_, None) => None,
    };
    if own_number == Some(0) {
        return Err(format!("{} has the number 0; numbers start at 1.", name.text()));
    }
    Ok(Some((name, own_number)))
}

/// The JSON of one code 1 entry, in the order the design writes it. `R` is the form of the
/// reinforcement: [`ColumnBars`] for a column type (and for a wall, which has none), and
/// [`BeamBars`] for a beam type, so each kind reads only its own form.
#[derive(Serialize, Deserialize)]
#[serde(bound(deserialize = "R: Deserialize<'de>"))]
struct Stored<R> {
    p: String,
    a: u32,
    b: u32,
    u: u32,
    n: u32,
    /// A column or beam type's reinforcement; left out when there is none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    r: Option<R>,
    /// The type's own name; left out when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    m: Option<String>,
}

impl<R> Stored<R> {
    /// The same entry with its reinforcement in another form; none when `form` gives none.
    fn with_r<T>(self, form: impl FnOnce(R) -> Option<T>) -> Stored<T> {
        Stored {
            p: self.p,
            a: self.a,
            b: self.b,
            u: self.u,
            n: self.n,
            r: self.r.and_then(form),
            m: self.m,
        }
    }
}

/// The prefix of a stored entry alone, read first to tell which form its `"r"` takes.
#[derive(Deserialize)]
struct Probe {
    p: String,
}

impl Marks {
    /// Whether element labels are switched on (code 71). Off in a new catalogue.
    pub fn labels_on(&self) -> bool {
        self.labels_on
    }

    /// Switches the labels on or off; the numbers are kept either way.
    pub fn set_labels_on(&mut self, on: bool) {
        self.labels_on = on;
    }

    /// The unit the labels write a section in (code 72). Millimetres in a new catalogue.
    pub fn label_unit(&self) -> LabelUnit {
        self.label_unit
    }

    /// Sets the unit the labels write a section in; the numbers are kept.
    pub fn set_label_unit(&mut self, unit: LabelUnit) {
        self.label_unit = unit;
    }

    /// The label text of a type in the catalogue's unit, if the type has a number.
    pub fn label_text(&self, key: &MarkKey) -> Option<String> {
        self.entry(key).map(|entry| entry.label_text(self.label_unit))
    }

    /// The types and their numbers, in prefix order, then number order.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// The number a type has, if it has one.
    pub fn number(&self, key: &MarkKey) -> Option<u32> {
        self.entries
            .iter()
            .find(|entry| entry.key == *key)
            .map(|entry| entry.number)
    }

    /// The mark of a type (`C1`), if it has one.
    pub fn mark(&self, key: &MarkKey) -> Option<String> {
        self.entries
            .iter()
            .find(|entry| entry.key == *key)
            .map(Entry::text)
    }

    /// The highest number a prefix has used, 0 when it has none.
    pub(crate) fn highest(&self, prefix: Prefix) -> u32 {
        self.entries
            .iter()
            .filter(|entry| entry.key.prefix == prefix)
            .map(|entry| entry.number)
            .max()
            .unwrap_or(0)
    }

    /// The number of `key`: the one it has, else the next free number of its prefix
    /// (one more than the highest in use), which is recorded. A type's number is never
    /// reused by another type, even when no element is left of it.
    pub fn mark_for(&mut self, key: MarkKey) -> Result<u32, String> {
        if let Some(number) = self.number(&key) {
            return Ok(number);
        }
        let number = self
            .highest(key.prefix)
            .checked_add(1)
            .ok_or_else(|| format!("No free {} mark number.", key.prefix.text()))?;
        self.entries.push(Entry {
            key,
            number,
            name: None,
        });
        self.entries
            .sort_by_key(|entry| (entry.key.prefix, entry.number));
        Ok(number)
    }

    /// Names the type `key` as the engineer typed it (the types window), or takes its name off
    /// (`None`). The name is read by the one splitter ([`MarkName::prefix_and_number`]): a name
    /// that is the type's own prefix and a number (`C7`, `C-7` or `C 7` for a `C` type) sets
    /// its number instead, when no other type has it. Refused when the type has no mark yet,
    /// when the name is not a mark ([`MarkName`]), is another prefix's numbered form (`B3` or
    /// `B-3` for a column), or reads as the mark of another type (the same text, the same
    /// letters and number, `ع 1` beside a type named `ع1`, or the same text once the separators
    /// are left out, `C-1A` beside `C1A`); the refusal names that type. One name of
    /// [`Marks::set_names`].
    pub fn set_name(&mut self, key: &MarkKey, name: Option<&str>) -> Result<(), String> {
        self.set_names(&[(*key, name.map(str::to_owned))])
    }

    /// Every name of `names` checked against the catalogue as it will be once all are set, so
    /// C1 and C2 may swap, then all set; the first refusal is returned and nothing changes.
    /// Each name is read as [`Marks::set_name`] reads one, and each key must have its mark
    /// already ([`Marks::mark_for`]). One key given two different names is refused: the marks
    /// that fold into one type name it once. A type that takes a name while another type of
    /// the mapping takes its number as its own moves to the next free number of its prefix,
    /// so numbers stay unique within a prefix.
    pub fn set_names(&mut self, names: &[(MarkKey, Option<String>)]) -> Result<(), String> {
        let spelled = |text: &Option<String>| {
            text.as_deref()
                .map(|text| super::plan_text::normalize(text).trim().to_uppercase())
                .unwrap_or_default()
        };
        let mut mapping: Vec<(MarkKey, Option<(MarkName, Option<u32>)>)> = Vec::new();
        for (index, (key, text)) in names.iter().enumerate() {
            if let Some((_, other)) = names[..index].iter().find(|(earlier, _)| earlier == key) {
                if spelled(other) != spelled(text) {
                    // What makes the members one type, in the words of their kind.
                    let same = if key.prefix.is_column() {
                        "its columns have the same section and bars"
                    } else if key.prefix.is_wall() {
                        "its walls have the same thickness"
                    } else {
                        "its beams have the same section, kind and bars"
                    };
                    return Err(format!(
                        "\"{}\" and \"{}\" name one type: {same}; give it one name.",
                        other.as_deref().unwrap_or_default().trim(),
                        text.as_deref().unwrap_or_default().trim()
                    ));
                }
            }
        }
        for (index, (key, text)) in names.iter().enumerate() {
            if names[..index].iter().any(|(earlier, _)| earlier == key) {
                continue;
            }
            if self.entry(key).is_none() {
                return Err("The type has no mark yet: number it first (STRNUMBER).".to_owned());
            }
            mapping.push((*key, naming(key, text.as_deref())?));
        }
        let mut after = self.entries.clone();
        for (key, named) in &mapping {
            let Some(entry) = after.iter_mut().find(|entry| entry.key == *key) else {
                continue;
            };
            match named {
                None => entry.name = None,
                Some((_, Some(number))) => {
                    entry.number = *number;
                    entry.name = None;
                }
                Some((name, None)) => entry.name = Some(*name),
            }
        }
        // A named type of the mapping whose number another type of the mapping takes as its
        // own gives that number up.
        for (key, named) in &mapping {
            if !matches!(named, Some((_, None))) {
                continue;
            }
            let Some(index) = after.iter().position(|entry| entry.key == *key) else {
                continue;
            };
            let (prefix, number) = (key.prefix, after[index].number);
            let taken = mapping.iter().any(|(other, named)| {
                other != key && other.prefix == prefix && matches!(named, Some((_, Some(own))) if *own == number)
            });
            if taken {
                let highest = after
                    .iter()
                    .filter(|entry| entry.key.prefix == prefix)
                    .map(|entry| entry.number)
                    .max()
                    .unwrap_or(0);
                after[index].number = highest
                    .checked_add(1)
                    .ok_or_else(|| format!("No free {} mark number.", prefix.text()))?;
            }
        }
        // Numbers are unique within a prefix whatever a type is named, and no two types may
        // read as one mark.
        for (key, named) in &mapping {
            let Some((name, _)) = named else {
                continue;
            };
            if let Some(other) = holder(&after, key, name) {
                let other = match other.name {
                    Some(_) => format!("{}, {}{}", other.text(), other.key.prefix.text(), other.number),
                    None => other.text(),
                };
                return Err(format!("{} is the mark of another type ({other}).", name.text()));
            }
        }
        after.sort_by_key(|entry| (entry.key.prefix, entry.number));
        self.entries = after;
        Ok(())
    }

    /// What each type of `wanted` should be named, in order, then the renames of the types that
    /// give their name up; the catalogue is only read. `yielding` holds the types outside
    /// `wanted` whose columns all stand on floors above the one being read; the caller finds
    /// them from the columns. The rules, in order:
    /// 1. A wanted mark that is another of our prefixes and a number takes the type's prefix
    ///    with that number: C3 on a planted type is PC3.
    /// 2. A name another type outside `wanted` already holds ([`holder`]) goes to the first
    ///    free of the name and A, B, ... (C1A), and the holder keeps it; but when the holder is
    ///    in `yielding`, this type takes the plain name and the holder the first free letter
    ///    form, returned as a proposal of its own after the wanted ones, so both go to
    ///    [`Marks::set_names`] as one mapping.
    /// 3. Two types of `wanted` asking one name: the first keeps it, the next take A, B, ...
    /// 4. Any other name is proposed as it is.
    ///
    /// A name with no free letter form, or one the types window would refuse, is not
    /// proposed: the type keeps or takes its own number, and `why` says so.
    pub fn propose_names(&self, wanted: &[(MarkKey, MarkName)], yielding: &BTreeSet<MarkKey>) -> Vec<Proposal> {
        let in_wanted = |key: &MarkKey| wanted.iter().any(|(other, _)| other == key);
        let mut state: Vec<Entry> = self
            .entries
            .iter()
            .filter(|entry| !in_wanted(&entry.key))
            .copied()
            .collect();
        let mut proposals = Vec::new();
        let mut renames = Vec::new();
        for (key, asked) in wanted {
            let mut why: Vec<String> = Vec::new();
            let mut name = *asked;
            let (letters, number) = asked.prefix_and_number();
            if let (Some(read_as), Some(number)) = (Prefix::from_text(&letters), number) {
                if read_as != key.prefix {
                    if let Ok(own) = MarkName::parse(&format!("{}{number}", key.prefix.text())) {
                        why.push(format!("{} is {}: {}", asked.text(), key.prefix.kind(read_as), own.text()));
                        name = own;
                    }
                }
            }
            let proposed = match naming(key, Some(name.text())) {
                Err(refusal) => {
                    why.push(refusal);
                    None
                }
                Ok(_) => match holder(&state, key, &name).copied() {
                    None => Some(name),
                    Some(other) => {
                        let free_of_other = holder(state.iter().filter(|entry| entry.key != other.key), key, &name).is_none();
                        let swap = (!in_wanted(&other.key) && yielding.contains(&other.key) && free_of_other)
                            .then(|| first_free(&state, &other.key, &name))
                            .flatten();
                        if let Some(moved) = swap {
                            why.push(format!(
                                "{} moves to this type, lower in the building; the type above becomes {}",
                                name.text(),
                                moved.text()
                            ));
                            state.retain(|entry| entry.key != other.key);
                            state.push(Entry {
                                key: other.key,
                                number: 0,
                                name: Some(moved),
                            });
                            renames.push(Proposal {
                                key: other.key,
                                wanted: MarkName::parse(&other.text()).unwrap_or(name),
                                name: Some(moved),
                                why: Some(format!(
                                    "{} moves to a type lower in the building; this type becomes {}",
                                    name.text(),
                                    moved.text()
                                )),
                            });
                            Some(name)
                        } else {
                            let reason = if in_wanted(&other.key) {
                                format!("{} is taken by another type read here", name.text())
                            } else {
                                let section = if other.key.prefix.is_wall() {
                                    self.label_unit.sizes(&[other.key.a_mm])
                                } else {
                                    self.label_unit.sizes(&[other.key.a_mm, other.key.b_mm])
                                };
                                let same = other.key.prefix == key.prefix
                                    && (other.key.a_mm, other.key.b_mm, other.key.upper_mm)
                                        == (key.a_mm, key.b_mm, key.upper_mm);
                                format!(
                                    "{} is {section}{}",
                                    name.text(),
                                    if same { " with other bars" } else { "" }
                                )
                            };
                            match first_free(&state, key, &name) {
                                Some(free) => {
                                    why.push(format!("{reason}; this type is {}", free.text()));
                                    Some(free)
                                }
                                None => {
                                    why.push(format!("{reason}; this type keeps its own number unless you type a name."));
                                    None
                                }
                            }
                        }
                    }
                },
            };
            match proposed {
                Some(name) => {
                    let own = match naming(key, Some(name.text())) {
                        Ok(Some((_, Some(number)))) => Some(number),
                        _ => None,
                    };
                    state.push(match own {
                        Some(number) => Entry { key: *key, number, name: None },
                        None => Entry { key: *key, number: 0, name: Some(name) },
                    });
                }
                None => state.extend(self.entry(key)),
            }
            proposals.push(Proposal {
                key: *key,
                wanted: *asked,
                name: proposed,
                why: (!why.is_empty()).then(|| why.join("; ")),
            });
        }
        proposals.extend(renames);
        proposals
    }

    /// The entry of `key`, if it has one.
    pub fn entry(&self, key: &MarkKey) -> Option<Entry> {
        self.entries.iter().find(|entry| entry.key == *key).copied()
    }

    /// Gives every type in `types` that has no number the next free number of its
    /// prefix, the smallest section first (the order STRNUMBER numbers in), continuing
    /// after the highest number the prefix has used, so a type that already has its
    /// mark never changes. Returns whether any type was numbered.
    pub fn assign_missing(&mut self, types: impl IntoIterator<Item = MarkKey>) -> Result<bool, String> {
        let mut missing: Vec<MarkKey> = types
            .into_iter()
            .filter(|key| self.number(key).is_none())
            .collect();
        missing.sort_by_key(|key| (key.prefix, key.size_order()));
        missing.dedup();
        let changed = !missing.is_empty();
        for key in missing {
            self.mark_for(key)?;
        }
        Ok(changed)
    }

    /// The freed-number rule, for an edit of the columns' or the beams' reinforcement. A
    /// column or beam type that the drawing held before the edit (`before`) and no member
    /// holds after it (`now`) gives its number to a type of the same prefix, section and upper
    /// height that the edit made and that has no number yet, whatever the reinforcement of
    /// either: setting or changing the bars on every member of a mark keeps the mark (the
    /// engineer edits the type). A type the edit did not empty (one with no member already
    /// before it) never moves, and with a member of the old type left nothing moves and the
    /// new type takes the next number as any new type does. When several new types wait, the
    /// smallest takes the number. A wall type never changes by bars, so walls are left as
    /// they are. Returns whether a number moved.
    pub fn carry_freed(&mut self, before: &BTreeSet<MarkKey>, now: &BTreeSet<MarkKey>) -> bool {
        let mut moved = false;
        for index in 0..self.entries.len() {
            let key = self.entries[index].key;
            if key.prefix.is_wall() || !before.contains(&key) || now.contains(&key) {
                continue;
            }
            let heir = now.iter().copied().find(|other| {
                other.prefix == key.prefix
                    && other.a_mm == key.a_mm
                    && other.b_mm == key.b_mm
                    && other.upper_mm == key.upper_mm
                    && !before.contains(other)
                    && self.number(other).is_none()
            });
            if let Some(heir) = heir {
                self.entries[index].key = heir;
                moved = true;
            }
        }
        moved
    }

    /// The record's entries as they are stored: the version, the switch, the label unit
    /// when it is not millimetres, then one JSON string per type.
    fn stored(&self) -> Result<Vec<XRecordEntry>, String> {
        let mut entries = vec![
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, i16::from(self.labels_on)),
        ];
        if self.label_unit != LabelUnit::default() {
            entries.push(XRecordEntry::int16(72, self.label_unit.code()));
        }
        for entry in &self.entries {
            let stored = Stored {
                p: entry.key.prefix.text().to_owned(),
                a: entry.key.a_mm,
                b: entry.key.b_mm,
                u: entry.key.upper_mm,
                n: entry.number,
                r: entry.key.rebar,
                m: entry.name.map(|name| name.text().to_owned()),
            };
            // Each kind writes its own form, so a catalogue with no beam bars is as before.
            let json = match entry.key.rebar {
                Some(TypeBars::Beam(_)) => serde_json::to_string(&stored.with_r(TypeBars::beam)),
                _ => serde_json::to_string(&stored.with_r(TypeBars::column)),
            }
            .map_err(|error| error.to_string())?;
            entries.push(XRecordEntry::string(1, json));
        }
        Ok(entries)
    }

    /// The record as the AutoCAD session's commit carries it, so the plugin can write it
    /// into the drawing: `{"name":..,"entries":[{"code":70,"i16":1},..,{"code":1,"s":".."}]}`.
    pub fn xrecord_json(&self) -> Result<serde_json::Value, String> {
        let entries = self
            .stored()?
            .into_iter()
            .map(|entry| match entry.value {
                XRecordValue::Int16(value) => {
                    Ok(serde_json::json!({"code":entry.code,"i16":value}))
                }
                XRecordValue::String(text) => Ok(serde_json::json!({"code":entry.code,"s":text})),
                _ => Err("The mark catalogue holds a value it cannot carry.".to_owned()),
            })
            .collect::<Result<Vec<_>, String>>()?;
        Ok(serde_json::json!({"name":MARKS_RECORD,"entries":entries}))
    }

    /// Reads the record's entries back, refusing what this build cannot take as it is.
    fn from_stored(entries: &[XRecordEntry]) -> Result<Self, String> {
        super::plan_layers::stored_version(entries, MARKS_VERSION)?;
        let mut marks = Self::default();
        for entry in entries {
            match (entry.code, &entry.value) {
                (70, XRecordValue::Int16(_)) => {}
                (71, XRecordValue::Int16(0)) => marks.labels_on = false,
                (71, XRecordValue::Int16(1)) => marks.labels_on = true,
                (71, other) => return Err(format!("the label switch is {other:?}, not 0 or 1")),
                (72, XRecordValue::Int16(code)) => {
                    marks.label_unit = LabelUnit::from_code(*code)
                        .ok_or_else(|| format!("the label unit is {code}, not 0, 1 or 2"))?
                }
                (72, other) => return Err(format!("the label unit is {other:?}, not 0, 1 or 2")),
                (1, XRecordValue::String(text)) => {
                    let unreadable =
                        |error: serde_json::Error| format!("an entry is unreadable ({error})");
                    // The prefix tells the form of the reinforcement: a beam type's is the
                    // beam form, and every other entry (a column, a wall, a prefix this build
                    // does not know, or one whose prefix cannot be read) is read in the column
                    // form, so their refusals stay as they always were.
                    let beam = serde_json::from_str::<Probe>(text)
                        .ok()
                        .and_then(|probe| Prefix::from_text(&probe.p))
                        .is_some_and(|prefix| !prefix.is_column() && !prefix.is_wall());
                    let stored: Stored<TypeBars> = if beam {
                        serde_json::from_str::<Stored<BeamBars>>(text)
                            .map_err(unreadable)?
                            .with_r(|bars| Some(TypeBars::Beam(bars)))
                    } else {
                        serde_json::from_str::<Stored<ColumnBars>>(text)
                            .map_err(unreadable)?
                            .with_r(|bars| Some(TypeBars::Column(bars)))
                    };
                    let prefix = Prefix::from_text(&stored.p)
                        .ok_or_else(|| format!("an entry has the unknown prefix {}", stored.p))?;
                    if stored.n == 0 {
                        return Err(format!("{} has the number 0; numbers start at 1", stored.p));
                    }
                    // A wall type is its thickness alone: a second side, an upper height or no
                    // thickness is not a type this build writes, so it is not guessed at.
                    if prefix.is_wall() && (stored.b != 0 || stored.u != 0 || stored.a == 0) {
                        return Err(format!(
                            "W{} is not a wall type: a wall has a thickness and no second side or upper height",
                            stored.n
                        ));
                    }
                    if let Some(bars) = &stored.r {
                        if prefix.is_wall() {
                            return Err(format!(
                                "{}{} has reinforcement, which only a column or beam type has",
                                stored.p, stored.n
                            ));
                        }
                        bars.validate().map_err(|reason| {
                            format!("{}{} has reinforcement that is not valid ({reason})", stored.p, stored.n)
                        })?;
                    }
                    let key = MarkKey {
                        prefix,
                        a_mm: stored.a,
                        b_mm: stored.b,
                        upper_mm: stored.u,
                        rebar: stored.r,
                    };
                    let mark = format!("{}{}", stored.p, stored.n);
                    if marks.number(&key).is_some() {
                        return Err(format!("{mark} lists a type that is already listed"));
                    }
                    if marks
                        .entries
                        .iter()
                        .any(|other| other.key.prefix == prefix && other.number == stored.n)
                    {
                        return Err(format!("{mark} is the mark of two types"));
                    }
                    let name = match &stored.m {
                        Some(text) => Some(MarkName::parse(text).map_err(|reason| {
                            format!("{mark} has a name that is not a mark ({reason})")
                        })?),
                        None => None,
                    };
                    if let Some(name) = name {
                        if marks.entries.iter().any(|other| other.text() == name.text()) {
                            return Err(format!("{} is the mark of two types", name.text()));
                        }
                    }
                    marks.entries.push(Entry {
                        key,
                        number: stored.n,
                        name,
                    });
                }
                (code, value) => {
                    return Err(format!(
                        "it holds an unexpected value (code {code}: {value:?})"
                    ))
                }
            }
        }
        marks
            .entries
            .sort_by_key(|entry| (entry.key.prefix, entry.number));
        Ok(marks)
    }
}

/// Reads the drawing's catalogue: `None` when it has none, an error naming what is wrong
/// when the record cannot be taken as it is.
pub fn read(doc: &CadDocument) -> Result<Option<Marks>, String> {
    let Some(owner) = settings_owner(doc) else {
        return Ok(None);
    };
    let Some(record) = doc.xrecord(owner, MARKS_RECORD) else {
        return Ok(None);
    };
    Marks::from_stored(&record.entries)
        .map(Some)
        .map_err(|reason| {
            format!("The mark catalogue stored in this drawing cannot be read: {reason}.")
        })
}

/// Whether the drawing can hold a catalogue: it has the Model layout whose extension
/// dictionary stores the record. A bare document built in memory has none; every
/// drawing opened from a file or created by the application does.
pub fn can_store(doc: &CadDocument) -> bool {
    settings_owner(doc).is_some()
}

/// Takes the catalogue out of the drawing, as it was before any commit numbered a type.
/// For test fixtures that stand for a drawing opened from a file with no catalogue.
#[cfg(test)]
pub(crate) fn forget(doc: &mut CadDocument) {
    let Some(owner) = settings_owner(doc) else {
        return;
    };
    let Some(dictionary) = doc.extension_dictionary_handle(owner) else {
        return;
    };
    if let Some(codec::objects::ObjectType::Dictionary(dictionary)) =
        doc.objects.get_mut(&dictionary)
    {
        dictionary.entries.retain(|(key, _)| key != MARKS_RECORD);
    }
}

/// Empties the stored catalogue record, so it has no format version and cannot be read.
/// For tests of what an element does when the catalogue is unreadable.
#[cfg(test)]
pub(crate) fn spoil(doc: &mut CadDocument) {
    let owner = settings_owner(doc).expect("the drawing has a Model layout");
    doc.xrecord_mut(owner, MARKS_RECORD)
        .expect("the drawing has a catalogue")
        .entries
        .clear();
}

/// Whether the drawing's labels are switched on: false with no catalogue, and for one
/// that cannot be read.
pub fn labels_on(doc: &CadDocument) -> bool {
    matches!(read(doc), Ok(Some(marks)) if marks.labels_on)
}

/// The unit the drawing's labels write a section in: millimetres with no catalogue, and for
/// one that cannot be read.
pub fn label_unit(doc: &CadDocument) -> LabelUnit {
    match read(doc) {
        Ok(Some(marks)) => marks.label_unit,
        _ => LabelUnit::default(),
    }
}

/// Writes `marks` as the drawing's catalogue, replacing the whole record (its name is
/// ours alone). The caller records the undo step around it.
pub fn write(doc: &mut CadDocument, marks: &Marks) -> Result<(), String> {
    let owner = settings_owner(doc).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    let entries = marks.stored()?;
    doc.ensure_xrecord(owner, MARKS_RECORD);
    let record = doc
        .xrecord_mut(owner, MARKS_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries = entries;
    Ok(())
}

/// The column, beam and wall types the drawing holds (the schedule's rows are the columns and
/// beams of them): the objects in model space, and the columns inside a column group. A record that cannot
/// be read is refused, naming its entity, so no type is passed over unseen.
pub fn types_in(doc: &CadDocument) -> Result<BTreeSet<MarkKey>, String> {
    types_in_with(doc, &BTreeMap::new())
}

/// [`types_in`] as the drawing will be once the columns in `replaced` (a model-space
/// column's handle and the type it is about to become) are written: the freed-number rule
/// ([`Marks::carry_freed`]) looks at the drawing after an edit before the edit is staged.
pub fn types_in_with(
    doc: &CadDocument,
    replaced: &BTreeMap<codec::Handle, MarkKey>,
) -> Result<BTreeSet<MarkKey>, String> {
    let record_of = |entity: &EntityType| {
        StructRecord::from_xdata(&entity.common().extended_data).map_err(|error| {
            format!(
                "Entity {} has a structural record that cannot be used: {error}",
                super::model::tag(entity.common().handle)
            )
        })
    };
    let mut types = BTreeSet::new();
    for entity in doc.model_space_entities() {
        match record_of(entity)? {
            Some(StructRecord::Object(StructKind::ColumnGroup)) => {
                let EntityType::Insert(insert) = entity else {
                    continue;
                };
                for member in doc.entities_in_block(&insert.block_name) {
                    if let Some(StructRecord::Object(kind @ StructKind::Column { .. })) =
                        record_of(member)?
                    {
                        types.extend(MarkKey::of(&kind));
                    }
                }
            }
            Some(StructRecord::Object(kind)) => match replaced.get(&entity.common().handle) {
                Some(key) => {
                    types.insert(*key);
                }
                None => types.extend(MarkKey::of(&kind)),
            },
            _ => {}
        }
    }
    Ok(types)
}

/// Which types STRNUMBER numbers again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// The column prefixes only.
    Columns,
    /// The beam prefixes only: never the walls.
    Beams,
    /// The wall prefix only.
    Walls,
    /// Columns, beams and walls.
    All,
}

impl Scope {
    /// Whether the scope numbers the types of `prefix`.
    pub fn takes(self, prefix: Prefix) -> bool {
        match self {
            Scope::Columns => prefix.is_column(),
            Scope::Beams => !prefix.is_column() && !prefix.is_wall(),
            Scope::Walls => prefix.is_wall(),
            Scope::All => true,
        }
    }
}

/// The direction STRNUMBER numbers in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Order {
    /// The smallest section gets 1, the largest the highest number.
    Ascending,
    /// The largest section gets 1.
    Descending,
}

/// The catalogue after STRNUMBER: the types of the scope's prefixes (columns, beams, walls)
/// that the drawing's elements still use, numbered 1, 2, 3 in size order (see
/// [`MarkKey::size_order`]), smallest first (the thinnest wall first), or largest first when
/// descending. A type no element uses any more drops out, which closes the gaps. The
/// prefixes outside the scope and the label switch stay as they are. The drawing is not
/// changed; the caller writes the result.
pub fn renumber(doc: &CadDocument, scope: Scope, order: Order) -> Result<Marks, String> {
    let mut marks = read(doc)?.unwrap_or_default();
    let types = types_in(doc)?;
    // A type the engineer named keeps its name; only the numbers are given again.
    let names: BTreeMap<MarkKey, MarkName> = marks
        .entries
        .iter()
        .filter_map(|entry| entry.name.map(|name| (entry.key, name)))
        .collect();
    marks.entries.retain(|entry| !scope.takes(entry.key.prefix));
    for prefix in Prefix::ALL
        .into_iter()
        .filter(|prefix| scope.takes(*prefix))
    {
        let mut keys: Vec<MarkKey> = types
            .iter()
            .filter(|key| key.prefix == prefix)
            .copied()
            .collect();
        keys.sort_by_key(MarkKey::size_order);
        if order == Order::Descending {
            keys.reverse();
        }
        for (index, key) in keys.into_iter().enumerate() {
            let number = u32::try_from(index + 1)
                .map_err(|_| format!("Too many {} types to number.", prefix.text()))?;
            marks.entries.push(Entry {
                key,
                number,
                name: names.get(&key).copied(),
            });
        }
    }
    marks
        .entries
        .sort_by_key(|entry| (entry.key.prefix, entry.number));
    Ok(marks)
}

/// Puts the catalogue's marks on a schedule's rows. A row's mark is its type's mark; two
/// rows of one type (a continuous and a stopped column of one size) show the same mark.
/// A type with no entry gets a provisional number, one more than the highest of its
/// prefix, in the rows' own order, and one notice says how many there are. `beams` is
/// each beam row's kind and upper height, in step with `schedule.beams`. A row whose
/// type cannot be told keeps the mark it has.
pub(super) fn apply_to_schedule(marks: &Marks, schedule: &mut Schedule, beams: &[(BeamKind, f64)]) {
    let mut provisional: BTreeMap<MarkKey, String> = BTreeMap::new();
    let mut next: BTreeMap<Prefix, u32> = BTreeMap::new();
    let mut mark_of = |key: MarkKey| -> Option<String> {
        if let Some(mark) = marks.mark(&key) {
            return Some(mark);
        }
        if let Some(mark) = provisional.get(&key) {
            return Some(mark.clone());
        }
        let number = next
            .get(&key.prefix)
            .copied()
            .unwrap_or_else(|| marks.highest(key.prefix))
            .checked_add(1)?;
        next.insert(key.prefix, number);
        let mark = format!("{}{number}", key.prefix.text());
        provisional.insert(key, mark.clone());
        Some(mark)
    };
    for row in &mut schedule.columns {
        let Some(state) = ColumnState::from_label(&row.state) else {
            continue;
        };
        let kind = StructKind::Column {
            width_cm: row.width_cm,
            depth_cm: row.depth_cm,
            state,
            rebar: row.rebar,
        };
        if let Some(mark) = MarkKey::of(&kind).and_then(&mut mark_of) {
            row.mark = mark;
        }
    }
    for (row, (kind, upper_cm)) in schedule.beams.iter_mut().zip(beams) {
        let kind = StructKind::Beam {
            width_cm: row.width_cm,
            depth_cm: row.depth_cm,
            kind: *kind,
            rebar: row.rebar,
            upper_cm: *upper_cm,
        };
        if let Some(mark) = MarkKey::of(&kind).and_then(&mut mark_of) {
            row.mark = mark;
        }
    }
    match provisional.len() {
        0 => {}
        1 => schedule
            .notices
            .push("1 type has no stored mark; run STRNUMBER.".to_owned()),
        count => schedule
            .notices
            .push(format!("{count} types have no stored mark; run STRNUMBER.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support::{line, metre_doc};
    use crate::structural::schedule::{
        self,
        test_support::{beam, column, inverted_beam, wall},
    };
    use crate::structural::style::{Element, StructStyle};
    use codec::types::Color;
    use codec::xdata::XDataValue;
    use codec::DxfVersion;

    fn column_key(width_cm: f64, depth_cm: f64, state: ColumnState) -> MarkKey {
        MarkKey::of(&StructKind::Column {
            width_cm,
            depth_cm,
            state,
            rebar: None,
        })
        .unwrap()
    }

    fn beam_key(width_cm: f64, depth_cm: f64, kind: BeamKind, upper_cm: f64) -> MarkKey {
        MarkKey::of(&StructKind::Beam {
            width_cm,
            depth_cm,
            kind,
            rebar: None,
            upper_cm,
        })
        .unwrap()
    }

    /// The catalogue as `mark section` text, in stored order: `C1 250x250`, and the upper
    /// height of an inverted beam: `IB1 250x800 up 400` (sizes in millimetres).
    fn listing(marks: &Marks) -> Vec<String> {
        marks
            .entries()
            .iter()
            .map(|entry| {
                let upper = if entry.key.upper_mm == 0 {
                    String::new()
                } else {
                    format!(" up {}", entry.key.upper_mm)
                };
                format!(
                    "{} {}x{}{upper}",
                    entry.text(),
                    entry.key.a_mm,
                    entry.key.b_mm
                )
            })
            .collect()
    }

    /// A drawing with two column sizes (30x60 drawn first, then 25x25) and two beam
    /// kinds (dropped 25x60 and 20x50, then hidden 30x70), none of it overlapping.
    fn sample_drawing() -> CadDocument {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [3.0, 0.0], 25.0, 25.0, ColumnState::Continuous);
        beam(
            &mut doc,
            &[[0.0, 5.0], [5.0, 5.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 7.0], [5.0, 7.0]],
            20.0,
            50.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 9.0], [5.0, 9.0]],
            30.0,
            70.0,
            BeamKind::Hidden,
        );
        doc
    }

    /// The catalogue as `sample_drawing` would have it with its types numbered in the
    /// order they were drawn, as a drawing commit would give them.
    fn drawn_order_marks() -> Marks {
        let mut marks = Marks::default();
        for key in [
            column_key(30.0, 60.0, ColumnState::Continuous),
            column_key(25.0, 25.0, ColumnState::Continuous),
            beam_key(25.0, 60.0, BeamKind::Dropped, 0.0),
            beam_key(20.0, 50.0, BeamKind::Dropped, 0.0),
            beam_key(30.0, 70.0, BeamKind::Hidden, 0.0),
        ] {
            marks.mark_for(key).unwrap();
        }
        marks
    }

    fn with_catalogue(mut doc: CadDocument, marks: &Marks) -> CadDocument {
        write(&mut doc, marks).expect("the drawing has a Model layout");
        doc
    }

    #[test]
    fn every_column_state_and_beam_kind_has_its_prefix_and_one_type_per_section() {
        let thirty_sixty = column_key(30.0, 60.0, ColumnState::Continuous);
        assert_eq!(
            (
                thirty_sixty.prefix,
                thirty_sixty.a_mm,
                thirty_sixty.b_mm,
                thirty_sixty.upper_mm
            ),
            (Prefix::Column, 300, 600, 0)
        );
        // 30x60 and 60x30 are one type; a continuous, stopped and wrapped column of one
        // size share it; only a planted column has its own prefix.
        for state in [
            ColumnState::Continuous,
            ColumnState::Stopped,
            ColumnState::Rotated,
        ] {
            assert_eq!(column_key(60.0, 30.0, state), thirty_sixty, "{state:?}");
        }
        let planted = column_key(60.0, 30.0, ColumnState::Planted);
        assert_eq!(planted.prefix, Prefix::PlantedColumn);
        assert_ne!(planted, thirty_sixty);
        // Sizes of half a centimetre are exact in millimetres.
        assert_eq!(column_key(22.5, 22.5, ColumnState::Continuous).a_mm, 225);
        let prefixes: Vec<_> = [
            BeamKind::Dropped,
            BeamKind::Hidden,
            BeamKind::RibUnderWall,
            BeamKind::Inverted,
        ]
        .into_iter()
        .map(|kind| beam_key(25.0, 60.0, kind, 40.0).prefix.text())
        .collect();
        assert_eq!(prefixes, ["B", "HB", "RIP", "IB"]);
        // Only an inverted beam carries its upper height in its key.
        assert_eq!(beam_key(25.0, 60.0, BeamKind::Dropped, 40.0).upper_mm, 0);
        assert_eq!(beam_key(25.0, 60.0, BeamKind::Inverted, 40.0).upper_mm, 400);
        assert_ne!(
            beam_key(25.0, 60.0, BeamKind::Inverted, 40.0),
            beam_key(25.0, 60.0, BeamKind::Inverted, 50.0)
        );
        // A beam section is width x depth, not an unordered pair.
        assert_ne!(
            beam_key(25.0, 80.0, BeamKind::Dropped, 0.0),
            beam_key(80.0, 25.0, BeamKind::Dropped, 0.0)
        );
        assert_eq!(MarkKey::of(&StructKind::Opening), None);
        assert_eq!(MarkKey::of(&StructKind::ColumnGroup), None);
    }

    fn wall_key(thickness_cm: f64, state: ColumnState) -> MarkKey {
        MarkKey::of(&StructKind::Wall {
            thickness_cm,
            state,
        })
        .unwrap()
    }

    #[test]
    fn a_wall_type_is_its_thickness_in_millimetres_and_nothing_else() {
        let key = wall_key(25.0, ColumnState::Continuous);
        assert_eq!(
            (key.prefix, key.a_mm, key.b_mm, key.upper_mm),
            (Prefix::Wall, 250, 0, 0)
        );
        assert_eq!(key.prefix.text(), "W");
        assert!(key.prefix.is_wall() && !key.prefix.is_column());
        // The state is the hatch, not part of the type: one thickness is one type.
        for state in ColumnState::ALL {
            assert_eq!(wall_key(25.0, *state), key, "{state:?}");
        }
        assert_ne!(wall_key(20.0, ColumnState::Continuous), key);
        // Half a centimetre is exact in millimetres.
        assert_eq!(wall_key(22.5, ColumnState::Continuous).a_mm, 225);
        // A wall never shares a type with a column or a beam of the same number.
        assert_ne!(
            key,
            column_key(25.0, 25.0, ColumnState::Continuous),
            "a wall is not a column"
        );
        // Every prefix is listed once, each new one last, so the older ones keep their order.
        assert_eq!(Prefix::ALL.last(), Some(&Prefix::StrapBeam));
        assert_eq!(Prefix::ALL.len(), 8);
        assert!(Prefix::Wall > Prefix::InvertedBeam);
        assert!(Prefix::StrapBeam > Prefix::Wall);
        assert_eq!(Prefix::of_beam(BeamKind::Strap).text(), "SB");
    }

    #[test]
    fn mark_for_gives_the_next_number_of_each_prefix_and_the_same_one_to_a_known_type() {
        let mut marks = Marks::default();
        let first = column_key(30.0, 60.0, ColumnState::Continuous);
        let second = column_key(25.0, 25.0, ColumnState::Stopped);
        assert_eq!(marks.mark_for(first), Ok(1));
        assert_eq!(marks.mark_for(second), Ok(2));
        assert_eq!(marks.mark_for(first), Ok(1));
        // A rotated section and another state of a known one are the known type.
        assert_eq!(
            marks.mark_for(column_key(60.0, 30.0, ColumnState::Rotated)),
            Ok(1)
        );
        // Each prefix counts its own numbers.
        assert_eq!(
            marks.mark_for(column_key(30.0, 60.0, ColumnState::Planted)),
            Ok(1)
        );
        assert_eq!(
            marks.mark_for(beam_key(25.0, 60.0, BeamKind::Dropped, 0.0)),
            Ok(1)
        );
        assert_eq!(
            marks.mark_for(beam_key(25.0, 60.0, BeamKind::Hidden, 0.0)),
            Ok(1)
        );
        assert_eq!(
            marks.mark_for(beam_key(30.0, 60.0, BeamKind::Dropped, 0.0)),
            Ok(2)
        );
        assert_eq!(
            listing(&marks),
            [
                "C1 300x600",
                "C2 250x250",
                "PC1 300x600",
                "B1 250x600",
                "B2 300x600",
                "HB1 250x600"
            ]
        );
        assert_eq!(marks.mark(&second).as_deref(), Some("C2"));
        assert_eq!(
            marks.mark(&column_key(40.0, 40.0, ColumnState::Continuous)),
            None
        );
        // A number is the highest in use plus one: a gap is never filled.
        marks.entries.retain(|entry| entry.text() != "C1");
        assert_eq!(
            marks.mark_for(column_key(40.0, 40.0, ColumnState::Continuous)),
            Ok(3)
        );
        // A number that cannot go higher is refused, not wrapped.
        let mut full = Marks::default();
        full.entries.push(Entry {
            key: first,
            number: u32::MAX,
            name: None,
        });
        assert!(full.mark_for(second).is_err());
    }

    #[test]
    fn no_catalogue_reads_as_none_and_switched_off() {
        let doc = metre_doc();
        assert_eq!(read(&doc), Ok(None));
        assert!(!labels_on(&doc));
    }

    #[test]
    fn the_catalogue_round_trips_through_dxf_and_dwg_beside_the_style() {
        let mut marks = drawn_order_marks();
        marks.set_labels_on(true);
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        let mut style = StructStyle::default();
        style.elements.get_mut(&Element::Column).unwrap().color = Color::Index(3);
        style.write(scene).unwrap();
        crate::structural::style::set_floor_height(scene, 3.2).unwrap();
        let owner = settings_owner(&scene.document).expect("the drawing has a Model layout");
        let style_entries = scene
            .document
            .xrecord(owner, "TYREX_STRUCTURAL_STYLE")
            .unwrap()
            .entries
            .clone();
        write(&mut scene.document, &marks).unwrap();
        // The catalogue is its own record: the style record is as it was.
        assert_eq!(
            scene
                .document
                .xrecord(owner, "TYREX_STRUCTURAL_STYLE")
                .unwrap()
                .entries,
            style_entries
        );
        assert_eq!(read(&scene.document), Ok(Some(marks.clone())));
        assert!(labels_on(&scene.document));
        // Writing the style and the floor height again leaves the catalogue as it was.
        let stored = scene
            .document
            .xrecord(owner, MARKS_RECORD)
            .unwrap()
            .entries
            .clone();
        style.elements.get_mut(&Element::Column).unwrap().color = Color::Index(5);
        style.write(scene).unwrap();
        crate::structural::style::set_floor_height(scene, 4.0).unwrap();
        assert_eq!(
            scene.document.xrecord(owner, MARKS_RECORD).unwrap().entries,
            stored
        );
        assert_eq!(read(&scene.document), Ok(Some(marks.clone())));
        for extension in ["dxf", "dwg"] {
            let bytes = crate::io::save_to_bytes(&scene.document, extension, DxfVersion::AC1032)
                .unwrap_or_else(|error| panic!("save {extension}: {error}"));
            let loaded = crate::io::load_bytes(&format!("marks.{extension}"), bytes)
                .unwrap_or_else(|error| panic!("reload {extension}: {error}"));
            assert_eq!(read(&loaded), Ok(Some(marks.clone())), "{extension}");
            assert!(labels_on(&loaded), "{extension}");
            assert_eq!(
                crate::structural::style::floor_height(&loaded),
                Some(4.0),
                "{extension}"
            );
            assert_eq!(
                StructStyle::read(&loaded, StructStyle::builtin()).unwrap(),
                style,
                "{extension}"
            );
        }
    }

    #[test]
    fn writing_replaces_the_whole_record_and_a_record_this_build_cannot_take_is_named() {
        let marks = drawn_order_marks();
        let mut doc = with_catalogue(metre_doc(), &marks);
        let owner = settings_owner(&doc).unwrap();
        // The whole list is replaced, not appended to.
        write(&mut doc, &marks).unwrap();
        assert_eq!(
            doc.xrecord(owner, MARKS_RECORD).unwrap().entries.len(),
            2 + marks.entries().len()
        );
        let damaged = |doc: &mut CadDocument, entries: Vec<XRecordEntry>| {
            doc.xrecord_mut(owner, MARKS_RECORD).unwrap().entries = entries;
            read(doc).expect_err("the catalogue is refused")
        };
        let entry = |p: &str, n: u32| {
            XRecordEntry::string(1, format!(r#"{{"p":"{p}","a":300,"b":600,"u":0,"n":{n}}}"#))
        };
        let version = XRecordEntry::int16(70, MARKS_VERSION);
        let reason = damaged(&mut doc, vec![entry("C", 1)]);
        assert!(reason.contains("no format version"), "{reason}");
        let reason = damaged(&mut doc, vec![XRecordEntry::int16(70, 2), entry("C", 1)]);
        assert!(reason.contains("newer version"), "{reason}");
        let reason = damaged(&mut doc, vec![version.clone(), entry("XX", 1)]);
        assert!(reason.contains("unknown prefix XX"), "{reason}");
        let reason = damaged(&mut doc, vec![version.clone(), entry("C", 0)]);
        assert!(reason.contains("number 0"), "{reason}");
        let reason = damaged(
            &mut doc,
            vec![version.clone(), entry("C", 1), entry("C", 2)],
        );
        assert!(reason.contains("already listed"), "{reason}");
        let other_size = XRecordEntry::string(1, r#"{"p":"C","a":250,"b":250,"u":0,"n":1}"#);
        let reason = damaged(&mut doc, vec![version.clone(), entry("C", 1), other_size]);
        assert!(reason.contains("mark of two types"), "{reason}");
        let reason = damaged(
            &mut doc,
            vec![version.clone(), XRecordEntry::string(1, "{")],
        );
        assert!(reason.contains("unreadable"), "{reason}");
        let reason = damaged(&mut doc, vec![version.clone(), XRecordEntry::int16(71, 2)]);
        assert!(reason.contains("not 0 or 1"), "{reason}");
        let reason = damaged(&mut doc, vec![version, XRecordEntry::double(40, 1.0)]);
        assert!(reason.contains("unexpected value"), "{reason}");
        assert!(reason.starts_with("The mark catalogue stored in this drawing cannot be read"));
        // A damaged catalogue switches no labels on.
        assert!(!labels_on(&doc));
    }

    #[test]
    fn the_catalogue_is_the_json_the_design_names_and_the_session_carries() {
        let mut marks = Marks::default();
        marks
            .mark_for(beam_key(60.0, 50.0, BeamKind::Hidden, 0.0))
            .unwrap();
        marks
            .mark_for(beam_key(25.0, 80.0, BeamKind::Inverted, 50.0))
            .unwrap();
        marks.set_labels_on(true);
        assert_eq!(
            marks.xrecord_json().unwrap(),
            serde_json::json!({
                "name": "TYREX_STRUCTURAL_MARKS",
                "entries": [
                    {"code": 70, "i16": 1},
                    {"code": 71, "i16": 1},
                    {"code": 1, "s": r#"{"p":"HB","a":600,"b":500,"u":0,"n":1}"#},
                    {"code": 1, "s": r#"{"p":"IB","a":250,"b":800,"u":500,"n":1}"#},
                ]
            })
        );
    }

    #[test]
    fn strnumber_numbers_the_types_by_area_then_larger_side_then_smaller_side() {
        let mut doc = metre_doc();
        // Columns: 30x60 twice (and rotated: one type), 25x25 stopped (the same prefix),
        // 30x30 wrapped, 22.5x22.5 (half centimetres), and two planted sizes.
        for (centre, width, depth, state) in [
            ([0.0, 0.0], 30.0, 60.0, ColumnState::Continuous),
            ([2.0, 0.0], 60.0, 30.0, ColumnState::Continuous),
            ([4.0, 0.0], 25.0, 25.0, ColumnState::Stopped),
            ([6.0, 0.0], 30.0, 30.0, ColumnState::Rotated),
            ([8.0, 0.0], 22.5, 22.5, ColumnState::Continuous),
            ([10.0, 0.0], 40.0, 40.0, ColumnState::Planted),
            ([12.0, 0.0], 30.0, 30.0, ColumnState::Planted),
        ] {
            column(&mut doc, centre, width, depth, state);
        }
        // Beams: three dropped, one hidden, and two inverted of one section.
        beam(
            &mut doc,
            &[[0.0, 5.0], [5.0, 5.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 7.0], [5.0, 7.0]],
            25.0,
            80.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 9.0], [5.0, 9.0]],
            20.0,
            50.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 11.0], [5.0, 11.0]],
            30.0,
            70.0,
            BeamKind::Hidden,
        );
        inverted_beam(&mut doc, &[[0.0, 13.0], [5.0, 13.0]], 25.0, 80.0, 50.0);
        inverted_beam(&mut doc, &[[0.0, 15.0], [5.0, 15.0]], 25.0, 80.0, 40.0);
        let ascending = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        assert_eq!(
            listing(&ascending),
            [
                "C1 225x225",
                "C2 250x250",
                "C3 300x300",
                "C4 300x600",
                "PC1 300x300",
                "PC2 400x400",
                "B1 200x500",
                "B2 250x600",
                "B3 250x800",
                "HB1 300x700",
                "IB1 250x800 up 400",
                "IB2 250x800 up 500",
            ]
        );
        assert!(!ascending.labels_on());
        // Descending gives the largest section the number 1.
        let descending = renumber(&doc, Scope::All, Order::Descending).unwrap();
        assert_eq!(
            listing(&descending),
            [
                "C1 300x600",
                "C2 300x300",
                "C3 250x250",
                "C4 225x225",
                "PC1 400x400",
                "PC2 300x300",
                "B1 250x800",
                "B2 250x600",
                "B3 200x500",
                "HB1 300x700",
                "IB1 250x800 up 500",
                "IB2 250x800 up 400",
            ]
        );
    }

    #[test]
    fn equal_areas_go_by_the_larger_side_then_the_smaller_then_the_width() {
        let mut doc = metre_doc();
        // 20x90 and 30x60 are both 1800 cm2: the smaller larger side (the squarer 30x60)
        // comes first. 25x80 is 2000 cm2, after both.
        beam(
            &mut doc,
            &[[0.0, 5.0], [5.0, 5.0]],
            20.0,
            90.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 7.0], [5.0, 7.0]],
            30.0,
            60.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, 9.0], [5.0, 9.0]],
            25.0,
            80.0,
            BeamKind::Dropped,
        );
        // An 80x25 beam has the same area, larger side and smaller side as 25x80; the
        // width breaks the tie, so the answer never depends on the drawing order.
        beam(
            &mut doc,
            &[[0.0, 11.0], [5.0, 11.0]],
            80.0,
            25.0,
            BeamKind::Dropped,
        );
        assert_eq!(
            listing(&renumber(&doc, Scope::Beams, Order::Ascending).unwrap()),
            ["B1 300x600", "B2 200x900", "B3 250x800", "B4 800x250"]
        );
        assert_eq!(
            listing(&renumber(&doc, Scope::Beams, Order::Descending).unwrap()),
            ["B1 800x250", "B2 250x800", "B3 200x900", "B4 300x600"]
        );
    }

    #[test]
    fn strnumber_scope_keeps_the_other_prefixes_the_switch_and_closes_gaps() {
        let mut stored = drawn_order_marks();
        stored.set_labels_on(true);
        // A type no element uses any more, with a gap before it.
        stored.entries.push(Entry {
            key: column_key(40.0, 40.0, ColumnState::Continuous),
            number: 7,
            name: None,
        });
        let doc = with_catalogue(sample_drawing(), &stored);
        assert_eq!(
            listing(&read(&doc).unwrap().unwrap()),
            [
                "C1 300x600",
                "C2 250x250",
                "C7 400x400",
                "B1 250x600",
                "B2 200x500",
                "HB1 300x700"
            ]
        );
        // Columns only: the beams stay as they were drawn; the unused type goes.
        let columns = renumber(&doc, Scope::Columns, Order::Ascending).unwrap();
        assert_eq!(
            listing(&columns),
            [
                "C1 250x250",
                "C2 300x600",
                "B1 250x600",
                "B2 200x500",
                "HB1 300x700"
            ]
        );
        assert!(columns.labels_on(), "the label switch is kept");
        // Beams only: the columns stay, the unused type with them (it is out of scope).
        let beams = renumber(&doc, Scope::Beams, Order::Ascending).unwrap();
        assert_eq!(
            listing(&beams),
            [
                "C1 300x600",
                "C2 250x250",
                "C7 400x400",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700"
            ]
        );
        // All ascending, then once more: a stable result.
        let both = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        assert_eq!(
            listing(&both),
            [
                "C1 250x250",
                "C2 300x600",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700"
            ]
        );
        let again = renumber(
            &with_catalogue(doc.clone(), &both),
            Scope::All,
            Order::Ascending,
        )
        .unwrap();
        assert_eq!(again, both);
    }

    #[test]
    fn strnumber_on_an_empty_drawing_is_empty_and_an_unusable_record_is_refused_by_name() {
        // A drawing with no column or beam has no types.
        assert_eq!(types_in(&metre_doc()), Ok(BTreeSet::new()));
        assert_eq!(
            listing(&renumber(&metre_doc(), Scope::All, Order::Ascending).unwrap()),
            Vec::<String>::new()
        );
        // A record of a newer format is named, and nothing is numbered around it.
        let mut doc = sample_drawing();
        let handle = line(&mut doc, [0.0, 20.0], [5.0, 20.0]);
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 60.0,
            kind: BeamKind::Dropped,
            rebar: None,
            upper_cm: 0.0,
        })
        .encode()
        .unwrap();
        values[1] = XDataValue::Integer16(crate::structural::MAX_FORMAT_VERSION + 1);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut doc,
            handle,
            crate::structural::APP_NAME,
            Some(values),
        );
        let reason = renumber(&doc, Scope::All, Order::Ascending).expect_err("refused");
        assert!(
            reason.contains(&crate::structural::model::tag(handle))
                && reason.contains("cannot be used"),
            "{reason}"
        );
        assert!(types_in(&doc).is_err());
    }

    #[test]
    fn the_schedule_takes_its_marks_from_the_catalogue() {
        let doc = sample_drawing();
        // With no catalogue the marks are positional: C1 for the smaller column.
        let positional = schedule::build(&doc, 3.2).unwrap();
        assert_eq!(
            positional
                .columns
                .iter()
                .map(|row| (row.mark.as_str(), row.width_cm, row.depth_cm))
                .collect::<Vec<_>>(),
            [("C1", 25.0, 25.0), ("C2", 30.0, 60.0)]
        );
        assert_eq!(
            positional
                .beams
                .iter()
                .map(|row| row.mark.as_str())
                .collect::<Vec<_>>(),
            ["B1", "B2", "B3"]
        );
        assert!(positional.notices.is_empty());
        // The drawn-order catalogue numbers the 30x60 column first: the rows stay in
        // size order, the marks follow the catalogue, and a hidden beam has its own prefix.
        let drawn = with_catalogue(doc.clone(), &drawn_order_marks());
        let numbered = schedule::build(&drawn, 3.2).unwrap();
        assert_eq!(
            numbered
                .columns
                .iter()
                .map(|row| (row.mark.as_str(), row.width_cm, row.depth_cm))
                .collect::<Vec<_>>(),
            [("C2", 25.0, 25.0), ("C1", 30.0, 60.0)]
        );
        assert_eq!(
            numbered
                .beams
                .iter()
                .map(|row| (
                    row.mark.as_str(),
                    row.width_cm,
                    row.depth_cm,
                    row.kind.as_str()
                ))
                .collect::<Vec<_>>(),
            [
                ("B2", 20.0, 50.0, "Dropped"),
                ("B1", 25.0, 60.0, "Dropped"),
                ("HB1", 30.0, 70.0, "Hidden"),
            ]
        );
        assert!(numbered.notices.is_empty());
        // After STRNUMBER the marks are in size order again.
        let sorted = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        let renumbered = schedule::build(&with_catalogue(doc, &sorted), 3.2).unwrap();
        assert_eq!(
            renumbered
                .columns
                .iter()
                .map(|row| row.mark.as_str())
                .collect::<Vec<_>>(),
            ["C1", "C2"]
        );
        assert_eq!(
            renumbered
                .beams
                .iter()
                .map(|row| row.mark.as_str())
                .collect::<Vec<_>>(),
            ["B1", "B2", "HB1"]
        );
    }

    #[test]
    fn states_of_one_column_size_share_a_mark_and_inverted_beams_split_by_upper_height() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [2.0, 0.0], 60.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [4.0, 0.0], 30.0, 60.0, ColumnState::Planted);
        inverted_beam(&mut doc, &[[0.0, 5.0], [5.0, 5.0]], 25.0, 80.0, 50.0);
        inverted_beam(&mut doc, &[[0.0, 7.0], [5.0, 7.0]], 25.0, 80.0, 40.0);
        beam(
            &mut doc,
            &[[0.0, 9.0], [5.0, 9.0]],
            35.0,
            40.0,
            BeamKind::RibUnderWall,
        );
        let marks = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        let schedule = schedule::build(&with_catalogue(doc, &marks), 3.2).unwrap();
        assert_eq!(
            schedule
                .columns
                .iter()
                .map(|row| (row.mark.as_str(), row.state.as_str()))
                .collect::<Vec<_>>(),
            [("C1", "Continuous"), ("C1", "Stopped"), ("PC1", "Planted")]
        );
        assert_eq!(
            schedule
                .beams
                .iter()
                .map(|row| (row.mark.as_str(), row.kind.as_str()))
                .collect::<Vec<_>>(),
            [
                ("IB1", "Inverted (upper 40)"),
                ("IB2", "Inverted (upper 50)"),
                ("RIP1", "RibUnderWall"),
            ]
        );
        assert!(schedule.notices.is_empty(), "{:?}", schedule.notices);
    }

    #[test]
    fn a_type_with_no_entry_gets_a_provisional_number_and_one_notice() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [2.0, 0.0], 25.0, 25.0, ColumnState::Continuous);
        column(&mut doc, [4.0, 0.0], 25.0, 25.0, ColumnState::Stopped);
        column(&mut doc, [6.0, 0.0], 40.0, 40.0, ColumnState::Planted);
        beam(
            &mut doc,
            &[[0.0, 5.0], [5.0, 5.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let mut marks = Marks::default();
        marks
            .mark_for(column_key(30.0, 60.0, ColumnState::Continuous))
            .unwrap();
        marks
            .mark_for(beam_key(25.0, 60.0, BeamKind::Dropped, 0.0))
            .unwrap();
        let schedule = schedule::build(&with_catalogue(doc, &marks), 3.2).unwrap();
        // 25x25 is one type for its two states: one provisional number, after the highest
        // stored C; the planted column starts the PC count.
        assert_eq!(
            schedule
                .columns
                .iter()
                .map(|row| (row.mark.as_str(), row.width_cm, row.state.as_str()))
                .collect::<Vec<_>>(),
            [
                ("C2", 25.0, "Continuous"),
                ("C2", 25.0, "Stopped"),
                ("C1", 30.0, "Continuous"),
                ("PC1", 40.0, "Planted"),
            ]
        );
        assert_eq!(schedule.beams[0].mark, "B1");
        assert_eq!(
            schedule.notices,
            ["2 types have no stored mark; run STRNUMBER."]
        );
    }

    #[test]
    fn an_unreadable_catalogue_leaves_the_schedule_positional_and_says_so() {
        let mut doc = with_catalogue(sample_drawing(), &drawn_order_marks());
        let owner = settings_owner(&doc).unwrap();
        doc.xrecord_mut(owner, MARKS_RECORD).unwrap().entries = vec![XRecordEntry::int16(70, 9)];
        let schedule = schedule::build(&doc, 3.2).unwrap();
        assert_eq!(
            schedule
                .columns
                .iter()
                .map(|row| row.mark.as_str())
                .collect::<Vec<_>>(),
            ["C1", "C2"]
        );
        assert_eq!(schedule.notices.len(), 1);
        assert!(
            schedule.notices[0].contains("cannot be read")
                && schedule.notices[0].contains("numbered by position"),
            "{:?}",
            schedule.notices
        );
    }

    #[test]
    fn the_sample_drawing_catalogue_before_and_after_strnumber() {
        let doc = sample_drawing();
        let before = drawn_order_marks();
        let record = |entries: serde_json::Value| serde_json::json!({"name": "TYREX_STRUCTURAL_MARKS", "entries": entries});
        let text = |p: &str, a: u32, b: u32, n: u32| serde_json::json!({"code": 1, "s": format!(r#"{{"p":"{p}","a":{a},"b":{b},"u":0,"n":{n}}}"#)});
        assert_eq!(
            before.xrecord_json().unwrap(),
            record(serde_json::json!([
                {"code": 70, "i16": 1},
                {"code": 71, "i16": 0},
                text("C", 300, 600, 1),
                text("C", 250, 250, 2),
                text("B", 250, 600, 1),
                text("B", 200, 500, 2),
                text("HB", 300, 700, 1),
            ]))
        );
        let after = renumber(&with_catalogue(doc, &before), Scope::All, Order::Ascending).unwrap();
        assert_eq!(
            after.xrecord_json().unwrap(),
            record(serde_json::json!([
                {"code": 70, "i16": 1},
                {"code": 71, "i16": 0},
                text("C", 250, 250, 1),
                text("C", 300, 600, 2),
                text("B", 200, 500, 1),
                text("B", 250, 600, 2),
                text("HB", 300, 700, 1),
            ]))
        );
        eprintln!(
            "catalogue before STRNUMBER: {}",
            before.xrecord_json().unwrap()
        );
        eprintln!(
            "catalogue after STRNUMBER:  {}",
            after.xrecord_json().unwrap()
        );
    }

    /// The ETABS export and the ETABS names of a drawing with a catalogue, of either
    /// numbering, equal those of the same drawing with none: marks are for the schedule
    /// and the labels only, never for ETABS.
    #[test]
    fn a_catalogue_leaves_the_etabs_names_and_the_export_as_they_were() {
        use crate::structural::{etabs, model::Model};
        let plain = sample_drawing();
        let drawn = with_catalogue(plain.clone(), &drawn_order_marks());
        let reversed = with_catalogue(
            plain.clone(),
            &renumber(&plain, Scope::All, Order::Descending).unwrap(),
        );
        let export_of = |doc: &CadDocument| {
            etabs::export(&Model::read(doc).expect("the drawing has units"))
                .expect("the drawing exports")
        };
        let expected = export_of(&plain);
        let names: Vec<&str> = expected.layers.keys().map(String::as_str).collect();
        assert!(names.contains(&"DXF B 25x60"), "{names:?}");
        assert!(names.contains(&"DXF HB 30x70"), "{names:?}");
        assert!(names.contains(&"DXF Col"), "{names:?}");
        for (label, doc) in [("drawn order", &drawn), ("descending", &reversed)] {
            let export = export_of(doc);
            assert_eq!(export.layers, expected.layers, "{label}");
            assert_eq!(export.skipped, expected.skipped, "{label}");
            assert_eq!(export.notes, expected.notes, "{label}");
            assert_eq!(
                export.document.entities().count(),
                expected.document.entities().count(),
                "{label}"
            );
        }
        // The name follows the section and the kind, whatever mark the type holds.
        let dropped = StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 60.0,
            kind: BeamKind::Dropped,
            rebar: None,
            upper_cm: 0.0,
        };
        assert_eq!(super::super::etabs_name(&dropped), "B 25x60");
    }

    /// 1,000 columns (ten column groups of a hundred) and 1,000 beams: `types_in`
    /// reads every record and scans every group's block, and a full STRNUMBER writes
    /// and reads the catalogue back. The budget is loose: it catches a scan that has
    /// become quadratic, not a slow machine.
    #[test]
    fn a_full_strnumber_over_two_thousand_elements_stays_inside_its_budget() {
        let mut doc = metre_doc();
        let column_sizes: Vec<(f64, f64)> = [25.0, 30.0, 35.0, 40.0]
            .into_iter()
            .flat_map(|width| [25.0, 40.0, 60.0, 80.0, 100.0].map(|depth| (width, depth)))
            .collect();
        let beam_sizes: Vec<(f64, f64, BeamKind)> = [BeamKind::Dropped, BeamKind::Hidden]
            .into_iter()
            .flat_map(|kind| {
                [20.0, 25.0, 30.0].into_iter().flat_map(move |width| {
                    [40.0, 50.0, 60.0, 70.0].map(|depth| (width, depth, kind))
                })
            })
            .collect();
        for group in 0..10 {
            let name = format!("PERF_GROUP_{group}");
            let mut block = codec::tables::BlockRecord::new(&name);
            block.handle = doc.allocate_handle();
            let owner = block.handle;
            doc.block_records.add(block).unwrap();
            for index in 0..100 {
                let (width_cm, depth_cm) = column_sizes[(group * 100 + index) % column_sizes.len()];
                let mut member = codec::entities::Line::new();
                member.common.owner_handle = owner;
                let handle = doc.add_entity(EntityType::Line(member)).unwrap();
                StructRecord::Object(StructKind::Column {
                    width_cm,
                    depth_cm,
                    state: ColumnState::Continuous,
                    rebar: None,
                })
                .write(&mut doc, handle)
                .unwrap();
            }
            let handle = doc
                .add_entity(EntityType::Insert(codec::entities::Insert::new(
                    &name,
                    codec::types::Vector3::new(f64::from(group as u32) * 10.0, 0.0, 0.0),
                )))
                .unwrap();
            StructRecord::Object(StructKind::ColumnGroup)
                .write(&mut doc, handle)
                .unwrap();
        }
        for index in 0..1000 {
            let (width_cm, depth_cm, kind) = beam_sizes[index % beam_sizes.len()];
            let handle = line(&mut doc, [0.0, index as f64], [5.0, index as f64]);
            StructRecord::Object(StructKind::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm: 0.0,
                rebar: None,
            })
            .write(&mut doc, handle)
            .unwrap();
        }
        // Measured at about 2 ms (debug build); a second is a quadratic scan, not a slow machine.
        const BUDGET_SECS: u64 = 1;
        let started = std::time::Instant::now();
        let marks = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        let mut written = doc.clone();
        write(&mut written, &marks).unwrap();
        let read_back = read(&written).unwrap().unwrap();
        let elapsed = started.elapsed();
        eprintln!("STRNUMBER over 2,000 elements: {elapsed:?}");
        // 30x60 and 60x30 are one type, so the sizes drawn are counted as keys.
        let drawn: BTreeSet<MarkKey> = column_sizes
            .iter()
            .map(|(width, depth)| column_key(*width, *depth, ColumnState::Continuous))
            .chain(
                beam_sizes
                    .iter()
                    .map(|(width, depth, kind)| beam_key(*width, *depth, *kind, 0.0)),
            )
            .collect();
        assert_eq!(
            marks
                .entries()
                .iter()
                .map(|entry| entry.key)
                .collect::<BTreeSet<_>>(),
            drawn
        );
        assert_eq!(read_back.entries(), marks.entries());
        assert!(
            elapsed < std::time::Duration::from_secs(BUDGET_SECS),
            "STRNUMBER took {elapsed:?}"
        );
    }

    /// A beam type whose depth is unknown (stored as 0) is labelled `B1 (250X?)` in every unit, never with a depth of 0.
    #[test]
    fn the_label_of_a_beam_type_of_unknown_depth_shows_a_question_mark() {
        let mut marks = Marks::default();
        let key = beam_key(25.0, crate::structural::UNKNOWN_DEPTH_CM, BeamKind::Dropped, 0.0);
        marks.mark_for(key).unwrap();
        assert_eq!(marks.label_text(&key).unwrap(), "B1 (250X?)");
        let entry = marks.entry(&key).unwrap();
        assert_eq!(entry.label_text(LabelUnit::Centimetres), "B1 (25X?)");
        assert_eq!(entry.label_text(LabelUnit::Metres), "B1 (0.25X?)");
    }

    #[test]
    fn the_label_text_is_the_mark_and_the_section_in_millimetres_with_a_capital_x() {
        let mut marks = Marks::default();
        assert_eq!(marks.label_unit(), LabelUnit::Millimetres);
        let cases = [
            (
                column_key(30.0, 60.0, ColumnState::Continuous),
                "C1 (300X600)",
            ),
            (
                column_key(25.0, 25.0, ColumnState::Planted),
                "PC1 (250X250)",
            ),
            (wall_key(25.0, ColumnState::Continuous), "W1 (250)"),
            (beam_key(30.0, 60.0, BeamKind::Dropped, 0.0), "B1 (300X600)"),
            (beam_key(60.0, 50.0, BeamKind::Hidden, 0.0), "HB1 (600X500)"),
            (beam_key(35.0, 40.0, BeamKind::RibUnderWall, 0.0), "RIP1 (350X400)"),
            (
                beam_key(25.0, 80.0, BeamKind::Inverted, 50.0),
                "IB1 (250X800 UP 500)",
            ),
        ];
        for (key, text) in cases {
            marks.mark_for(key).unwrap();
            assert_eq!(marks.label_text(&key).unwrap(), text);
            assert_eq!(
                marks.entry(&key).unwrap().label_text(LabelUnit::Millimetres),
                text
            );
        }
        // The number is the type's own: a second beam type of the prefix is B2.
        let second = beam_key(30.0, 70.0, BeamKind::Dropped, 0.0);
        marks.mark_for(second).unwrap();
        assert_eq!(marks.label_text(&second).unwrap(), "B2 (300X700)");
        // The engineer's reference plan writes "B1 (200X700)" and "HB3 (600X500)".
        let reference = beam_key(20.0, 70.0, BeamKind::Dropped, 0.0);
        marks.mark_for(reference).unwrap();
        assert_eq!(marks.label_text(&reference).unwrap(), "B3 (200X700)");
        // A type with no number has no entry and no text.
        let unnumbered = column_key(40.0, 40.0, ColumnState::Continuous);
        assert!(marks.entry(&unnumbered).is_none());
        assert_eq!(marks.label_text(&unnumbered), None);
        // The bare mark, as the schedule and the notices say it, stays the mark alone.
        let texts: Vec<String> = marks.entries().iter().map(Entry::text).collect();
        assert_eq!(
            texts,
            ["C1", "PC1", "B1", "B2", "B3", "HB1", "RIP1", "IB1", "W1"]
        );
    }

    /// The text of every label of `cases` in `unit`, on a catalogue numbered in order.
    fn labels_in(unit: LabelUnit, keys: &[MarkKey]) -> Vec<String> {
        let mut marks = Marks::default();
        marks.set_label_unit(unit);
        for key in keys {
            marks.mark_for(*key).unwrap();
        }
        keys.iter()
            .map(|key| marks.label_text(key).unwrap())
            .collect()
    }

    #[test]
    fn the_three_units_write_the_same_sections_whole_or_with_the_decimals_they_need() {
        let keys = [
            column_key(30.0, 60.0, ColumnState::Continuous),
            beam_key(25.0, 60.0, BeamKind::Dropped, 0.0),
            beam_key(22.5, 60.0, BeamKind::Hidden, 0.0),
            beam_key(25.0, 62.5, BeamKind::RibUnderWall, 0.0),
            beam_key(20.0, 70.0, BeamKind::Inverted, 47.5),
            beam_key(25.0, 60.0, BeamKind::Inverted, 50.0),
            beam_key(120.0, 150.0, BeamKind::Dropped, 0.0),
            column_key(60.0, 30.0, ColumnState::Stopped),
            column_key(22.5, 40.0, ColumnState::Continuous),
            column_key(25.0, 25.0, ColumnState::Planted),
            wall_key(25.0, ColumnState::Continuous),
            wall_key(22.5, ColumnState::Continuous),
            wall_key(200.0, ColumnState::Planted),
        ];
        // A column writes its smaller side then its larger, as its type stores them, so a
        // 60x30 column drawn the other way round reads "300X600" like the 30x60 one: the
        // same type, the same mark, the same label.
        assert_eq!(
            labels_in(LabelUnit::Millimetres, &keys),
            [
                "C1 (300X600)",
                "B1 (250X600)",
                "HB1 (225X600)",
                "RIP1 (250X625)",
                "IB1 (200X700 UP 475)",
                "IB2 (250X600 UP 500)",
                "B2 (1200X1500)",
                "C1 (300X600)",
                "C2 (225X400)",
                "PC1 (250X250)",
                "W1 (250)",
                "W2 (225)",
                "W3 (2000)",
            ]
        );
        // Centimetres: no decimals when whole, one when not (22.5).
        assert_eq!(
            labels_in(LabelUnit::Centimetres, &keys),
            [
                "C1 (30X60)",
                "B1 (25X60)",
                "HB1 (22.5X60)",
                "RIP1 (25X62.5)",
                "IB1 (20X70 UP 47.5)",
                "IB2 (25X60 UP 50)",
                "B2 (120X150)",
                "C1 (30X60)",
                "C2 (22.5X40)",
                "PC1 (25X25)",
                "W1 (25)",
                "W2 (22.5)",
                "W3 (200)",
            ]
        );
        // Metres: two decimals, three when the section needs them (0.225).
        assert_eq!(
            labels_in(LabelUnit::Metres, &keys),
            [
                "C1 (0.30X0.60)",
                "B1 (0.25X0.60)",
                "HB1 (0.225X0.60)",
                "RIP1 (0.25X0.625)",
                "IB1 (0.20X0.70 UP 0.475)",
                "IB2 (0.25X0.60 UP 0.50)",
                "B2 (1.20X1.50)",
                "C1 (0.30X0.60)",
                "C2 (0.225X0.40)",
                "PC1 (0.25X0.25)",
                "W1 (0.25)",
                "W2 (0.225)",
                "W3 (2.00)",
            ]
        );
    }

    #[test]
    fn one_formatter_takes_any_sides_so_a_column_or_wall_size_can_use_the_unit_later() {
        assert_eq!(LabelUnit::Millimetres.sizes(&[300, 600]), "300X600");
        assert_eq!(LabelUnit::Centimetres.sizes(&[300, 600]), "30X60");
        assert_eq!(LabelUnit::Metres.sizes(&[300, 600]), "0.30X0.60");
        assert_eq!(LabelUnit::Metres.sizes(&[200]), "0.20");
        assert_eq!(LabelUnit::Centimetres.sizes(&[]), "");
        for (unit, word) in [
            (LabelUnit::Millimetres, "mm"),
            (LabelUnit::Centimetres, "cm"),
            (LabelUnit::Metres, "m"),
        ] {
            assert_eq!(unit.word(), word);
        }
    }

    /// The record of `marks` with its code 72 entry, if it has one.
    fn unit_entry(marks: &Marks) -> Option<XRecordEntry> {
        marks
            .stored()
            .unwrap()
            .into_iter()
            .find(|entry| entry.code == 72)
    }

    #[test]
    fn the_unit_is_code_72_and_a_catalogue_in_millimetres_is_stored_as_it_always_was() {
        let mut marks = drawn_order_marks();
        let plain = marks.stored().unwrap();
        // Millimetres, the default, adds no entry: the record is the one older builds wrote.
        assert!(unit_entry(&marks).is_none());
        assert_eq!(plain[0].code, 70);
        assert_eq!(plain[1].code, 71);
        assert_eq!(plain[2].code, 1);
        marks.set_label_unit(LabelUnit::Centimetres);
        let stored = marks.stored().unwrap();
        assert_eq!(stored.len(), plain.len() + 1);
        // The unit sits beside the version and the switch, ahead of the types.
        assert_eq!(stored[2].code, 72);
        assert_eq!(stored[2].value, XRecordValue::Int16(1));
        assert_eq!(stored[3].code, 1);
        marks.set_label_unit(LabelUnit::Metres);
        assert_eq!(unit_entry(&marks).unwrap().value, XRecordValue::Int16(2));
        // The session's commit carries it as the record's JSON.
        let json = marks.xrecord_json().unwrap();
        assert_eq!(json["entries"][2], serde_json::json!({"code": 72, "i16": 2}));
    }

    #[test]
    fn the_unit_reads_back_and_a_record_without_the_code_reads_as_millimetres() {
        for unit in LabelUnit::ALL {
            let mut marks = drawn_order_marks();
            marks.set_labels_on(true);
            marks.set_label_unit(unit);
            let back = Marks::from_stored(&marks.stored().unwrap()).unwrap();
            assert_eq!(back, marks, "{unit:?}");
            assert_eq!(back.label_unit(), unit);
        }
        // An old record: version, switch and types, with no code 72.
        let old = vec![
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 1),
            XRecordEntry::string(1, r#"{"p":"B","a":250,"b":600,"u":0,"n":1}"#.to_owned()),
        ];
        let marks = Marks::from_stored(&old).unwrap();
        assert_eq!(marks.label_unit(), LabelUnit::Millimetres);
        assert!(marks.labels_on());
        assert_eq!(listing(&marks), ["B1 250x600"]);
        let key = beam_key(25.0, 60.0, BeamKind::Dropped, 0.0);
        assert_eq!(marks.label_text(&key).unwrap(), "B1 (250X600)");
        // Writing it back changes nothing in it: still no code 72.
        assert_eq!(marks.stored().unwrap(), old);
    }

    #[test]
    fn a_unit_code_this_build_does_not_know_is_refused_by_name() {
        let record = |unit: XRecordEntry| {
            vec![
                XRecordEntry::int16(70, MARKS_VERSION),
                XRecordEntry::int16(71, 0),
                unit,
            ]
        };
        for bad in [3, -1, 99] {
            let error = Marks::from_stored(&record(XRecordEntry::int16(72, bad))).unwrap_err();
            assert!(error.contains("the label unit is"), "{error}");
            assert!(error.contains("not 0, 1 or 2"), "{error}");
        }
        let error =
            Marks::from_stored(&record(XRecordEntry::string(72, "cm".to_owned()))).unwrap_err();
        assert!(error.contains("the label unit is"), "{error}");
        // A label switch outside 0 and 1 is refused as before.
        let error = Marks::from_stored(&[
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 2),
        ])
        .unwrap_err();
        assert!(error.contains("the label switch"), "{error}");
    }

    #[test]
    fn the_unit_survives_dxf_and_dwg_and_the_drawing_reports_it() {
        let mut marks = drawn_order_marks();
        marks.set_labels_on(true);
        marks.set_label_unit(LabelUnit::Centimetres);
        let doc = with_catalogue(metre_doc(), &marks);
        assert_eq!(label_unit(&doc), LabelUnit::Centimetres);
        for extension in ["dxf", "dwg"] {
            let bytes = crate::io::save_to_bytes(&doc, extension, DxfVersion::AC1032)
                .unwrap_or_else(|error| panic!("save {extension}: {error}"));
            let loaded = crate::io::load_bytes(&format!("marks.{extension}"), bytes)
                .unwrap_or_else(|error| panic!("reload {extension}: {error}"));
            assert_eq!(read(&loaded), Ok(Some(marks.clone())), "{extension}");
            assert_eq!(label_unit(&loaded), LabelUnit::Centimetres, "{extension}");
            assert!(labels_on(&loaded), "{extension}");
        }
        // No catalogue, and a catalogue that cannot be read, are millimetres.
        let mut bare = metre_doc();
        assert_eq!(label_unit(&bare), LabelUnit::Millimetres);
        write(&mut bare, &marks).unwrap();
        spoil(&mut bare);
        assert_eq!(label_unit(&bare), LabelUnit::Millimetres);
    }

    #[test]
    fn strnumber_keeps_the_unit_and_the_switch() {
        let mut marks = drawn_order_marks();
        marks.set_label_unit(LabelUnit::Metres);
        marks.set_labels_on(true);
        let doc = with_catalogue(sample_drawing(), &marks);
        let renumbered = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        assert_eq!(renumbered.label_unit(), LabelUnit::Metres);
        assert!(renumbered.labels_on());
        let key = beam_key(20.0, 50.0, BeamKind::Dropped, 0.0);
        assert_eq!(renumbered.label_text(&key).unwrap(), "B1 (0.20X0.50)");
    }

    #[test]
    fn assign_missing_numbers_the_smallest_section_first_and_each_prefix_on_its_own() {
        let mut marks = Marks::default();
        let big = column_key(30.0, 60.0, ColumnState::Continuous);
        let small = column_key(25.0, 25.0, ColumnState::Continuous);
        let planted = column_key(40.0, 40.0, ColumnState::Planted);
        let dropped = beam_key(30.0, 60.0, BeamKind::Dropped, 0.0);
        let slim = beam_key(20.0, 50.0, BeamKind::Dropped, 0.0);
        let changed = marks
            .assign_missing([big, dropped, planted, small, slim, big])
            .unwrap();
        assert!(changed);
        assert_eq!(
            listing(&marks),
            [
                "C1 250x250",
                "C2 300x600",
                "PC1 400x400",
                "B1 200x500",
                "B2 300x600"
            ]
        );
    }

    #[test]
    fn assign_missing_never_moves_a_number_a_type_already_has() {
        let mut marks = Marks::default();
        let first = column_key(40.0, 40.0, ColumnState::Continuous);
        marks.mark_for(first).unwrap();
        let smaller = column_key(25.0, 25.0, ColumnState::Continuous);
        assert!(marks.assign_missing([smaller, first]).unwrap());
        // The type drawn first keeps C1; the smaller one that came later is C2.
        assert_eq!(listing(&marks), ["C1 400x400", "C2 250x250"]);
        // With nothing missing it changes nothing and says so.
        let before = marks.clone();
        assert!(!marks.assign_missing([smaller, first]).unwrap());
        assert!(!marks.assign_missing([]).unwrap());
        assert_eq!(marks, before);
    }

    #[test]
    fn wall_marks_are_numbered_thinnest_first_on_their_own_prefix() {
        let mut marks = Marks::default();
        marks
            .mark_for(column_key(30.0, 60.0, ColumnState::Continuous))
            .unwrap();
        marks
            .mark_for(beam_key(25.0, 60.0, BeamKind::Dropped, 0.0))
            .unwrap();
        let thick = wall_key(30.0, ColumnState::Continuous);
        let thin = wall_key(20.0, ColumnState::Stopped);
        let middle = wall_key(25.0, ColumnState::Planted);
        assert!(marks.assign_missing([thick, thin, middle, thick]).unwrap());
        // The column and the beam keep their numbers; the walls take W1 to W3, thinnest first.
        assert_eq!(
            listing(&marks),
            [
                "C1 300x600",
                "B1 250x600",
                "W1 200x0",
                "W2 250x0",
                "W3 300x0"
            ]
        );
        assert_eq!(marks.mark(&middle).as_deref(), Some("W2"));
        // A wall of another thickness drawn later takes the next number, never a gap.
        assert_eq!(
            marks.mark_for(wall_key(15.0, ColumnState::Continuous)),
            Ok(4)
        );
        // The same thickness in another state is the same type.
        assert_eq!(marks.mark_for(wall_key(20.0, ColumnState::Rotated)), Ok(1));
        assert!(!marks.assign_missing([thick, thin]).unwrap());
    }

    /// The sample drawing with two walls (30 cm continuous, 20 cm planted) and a catalogue
    /// that numbers them in the order drawn, plus a 15 cm wall no element uses any more.
    fn walled_drawing() -> CadDocument {
        let mut doc = sample_drawing();
        wall(
            &mut doc,
            &[[0.0, 11.0], [5.0, 11.0]],
            30.0,
            ColumnState::Continuous,
        );
        wall(
            &mut doc,
            &[[0.0, 13.0], [5.0, 13.0]],
            20.0,
            ColumnState::Planted,
        );
        let mut stored = drawn_order_marks();
        stored.set_labels_on(true);
        for thickness in [30.0, 20.0, 15.0] {
            stored
                .mark_for(wall_key(thickness, ColumnState::Continuous))
                .unwrap();
        }
        with_catalogue(doc, &stored)
    }

    #[test]
    fn renumber_scopes_take_walls_columns_and_beams_apart() {
        let doc = walled_drawing();
        assert_eq!(
            listing(&read(&doc).unwrap().unwrap()),
            [
                "C1 300x600",
                "C2 250x250",
                "B1 250x600",
                "B2 200x500",
                "HB1 300x700",
                "W1 300x0",
                "W2 200x0",
                "W3 150x0",
            ]
        );
        // Walls only: thinnest first, the unused 15 cm type goes, columns and beams stay.
        let walls = renumber(&doc, Scope::Walls, Order::Ascending).unwrap();
        assert_eq!(
            listing(&walls),
            [
                "C1 300x600",
                "C2 250x250",
                "B1 250x600",
                "B2 200x500",
                "HB1 300x700",
                "W1 200x0",
                "W2 300x0",
            ]
        );
        assert!(walls.labels_on(), "the label switch is kept");
        // Thickest first when descending.
        let descending = renumber(&doc, Scope::Walls, Order::Descending).unwrap();
        assert_eq!(
            listing(&descending)[5..],
            ["W1 300x0".to_owned(), "W2 200x0".to_owned()]
        );
        // Columns and Beams leave every W entry as it was, the unused one with them.
        let wall_rows = ["W1 300x0", "W2 200x0", "W3 150x0"];
        let columns = renumber(&doc, Scope::Columns, Order::Ascending).unwrap();
        assert_eq!(
            listing(&columns),
            [
                "C1 250x250",
                "C2 300x600",
                "B1 250x600",
                "B2 200x500",
                "HB1 300x700"
            ]
            .into_iter()
            .chain(wall_rows)
            .map(str::to_owned)
            .collect::<Vec<_>>()
        );
        let beams = renumber(&doc, Scope::Beams, Order::Ascending).unwrap();
        assert_eq!(
            listing(&beams),
            [
                "C1 300x600",
                "C2 250x250",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700"
            ]
            .into_iter()
            .chain(wall_rows)
            .map(str::to_owned)
            .collect::<Vec<_>>()
        );
        // All takes the three.
        let all = renumber(&doc, Scope::All, Order::Ascending).unwrap();
        assert_eq!(
            listing(&all),
            [
                "C1 250x250",
                "C2 300x600",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700",
                "W1 200x0",
                "W2 300x0",
            ]
        );
        // Which prefixes each scope takes.
        for (scope, takes) in [
            (
                Scope::Columns,
                [true, true, false, false, false, false, false, false],
            ),
            // A strap beam is numbered with the beams.
            (Scope::Beams, [false, false, true, true, true, true, false, true]),
            (
                Scope::Walls,
                [false, false, false, false, false, false, true, false],
            ),
            (Scope::All, [true; 8]),
        ] {
            let taken: Vec<bool> = Prefix::ALL
                .iter()
                .map(|prefix| scope.takes(*prefix))
                .collect();
            assert_eq!(taken, takes, "{scope:?}");
        }
    }

    #[test]
    fn an_old_catalogue_reads_and_rewrites_unchanged_and_a_wall_entry_appends_last() {
        // A catalogue written before walls had marks: columns and beams only.
        let old = vec![
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 1),
            XRecordEntry::string(1, r#"{"p":"C","a":300,"b":600,"u":0,"n":1}"#.to_owned()),
            XRecordEntry::string(1, r#"{"p":"B","a":250,"b":600,"u":0,"n":1}"#.to_owned()),
            XRecordEntry::string(1, r#"{"p":"IB","a":250,"b":800,"u":500,"n":2}"#.to_owned()),
        ];
        let marks = Marks::from_stored(&old).unwrap();
        // It has no wall type and writes back byte for byte: nothing changes for an old drawing.
        assert!(marks
            .entries()
            .iter()
            .all(|entry| !entry.key.prefix.is_wall()));
        assert_eq!(marks.stored().unwrap(), old);
        // A wall numbered later is one more entry after the last of the others, in the one
        // JSON shape every entry has, and the old entries keep their bytes.
        let mut walled = marks.clone();
        assert_eq!(
            walled.mark_for(wall_key(25.0, ColumnState::Continuous)),
            Ok(1)
        );
        let stored = walled.stored().unwrap();
        assert_eq!(stored[..old.len()], old[..]);
        assert_eq!(
            stored[old.len()..],
            [XRecordEntry::string(
                1,
                r#"{"p":"W","a":250,"b":0,"u":0,"n":1}"#.to_owned()
            )]
        );
        // Read, write, read: the same catalogue, in memory and through the drawing, and the
        // session's JSON carries the same entry.
        assert_eq!(Marks::from_stored(&stored).unwrap(), walled);
        let doc = with_catalogue(metre_doc(), &walled);
        assert_eq!(read(&doc), Ok(Some(walled.clone())));
        assert_eq!(
            walled.xrecord_json().unwrap()["entries"][old.len()],
            serde_json::json!({"code": 1, "s": r#"{"p":"W","a":250,"b":0,"u":0,"n":1}"#})
        );
        // No format bump: the wall entry is read by the same version.
        assert_eq!(stored[0], XRecordEntry::int16(70, MARKS_VERSION));
    }

    #[test]
    fn from_stored_refuses_a_wall_with_a_second_side_an_upper_height_or_no_thickness() {
        let record = |json: &str| {
            vec![
                XRecordEntry::int16(70, MARKS_VERSION),
                XRecordEntry::int16(71, 0),
                XRecordEntry::string(1, json.to_owned()),
            ]
        };
        // A wall as the build writes it reads.
        let good = Marks::from_stored(&record(r#"{"p":"W","a":250,"b":0,"u":0,"n":1}"#)).unwrap();
        assert_eq!(listing(&good), ["W1 250x0"]);
        for json in [
            r#"{"p":"W","a":250,"b":600,"u":0,"n":1}"#,
            r#"{"p":"W","a":250,"b":0,"u":300,"n":1}"#,
            r#"{"p":"W","a":0,"b":0,"u":0,"n":1}"#,
        ] {
            let error = Marks::from_stored(&record(json)).unwrap_err();
            assert!(error.contains("W1 is not a wall type"), "{json}: {error}");
            assert!(error.contains("thickness"), "{error}");
        }
        // The refusals every entry has still fire for a wall.
        let error =
            Marks::from_stored(&record(r#"{"p":"X","a":250,"b":0,"u":0,"n":1}"#)).unwrap_err();
        assert!(error.contains("unknown prefix X"), "{error}");
        let error =
            Marks::from_stored(&record(r#"{"p":"W","a":250,"b":0,"u":0,"n":0}"#)).unwrap_err();
        assert!(error.contains("W has the number 0"), "{error}");
        let twice = |second: &str| {
            vec![
                XRecordEntry::int16(70, MARKS_VERSION),
                XRecordEntry::int16(71, 0),
                XRecordEntry::string(1, r#"{"p":"W","a":250,"b":0,"u":0,"n":1}"#.to_owned()),
                XRecordEntry::string(1, second.to_owned()),
            ]
        };
        let error =
            Marks::from_stored(&twice(r#"{"p":"W","a":300,"b":0,"u":0,"n":1}"#)).unwrap_err();
        assert!(error.contains("W1 is the mark of two types"), "{error}");
        let error =
            Marks::from_stored(&twice(r#"{"p":"W","a":250,"b":0,"u":0,"n":2}"#)).unwrap_err();
        assert!(
            error.contains("lists a type that is already listed"),
            "{error}"
        );
    }

    // ---- Column reinforcement in the key (SD1 step 3) ----

    fn bars_key(width_cm: f64, depth_cm: f64, rebar: Option<ColumnBars>) -> MarkKey {
        MarkKey::of(&StructKind::Column {
            width_cm,
            depth_cm,
            state: ColumnState::Continuous,
            rebar,
        })
        .unwrap()
    }

    fn heavier() -> ColumnBars {
        ColumnBars {
            bar: 20,
            ..crate::structural::rebar::tests::sample()
        }
    }

    fn sample_bars() -> ColumnBars {
        crate::structural::rebar::tests::sample()
    }

    /// A drawing with one 30x60 column per entry of `bars`, each with those bars.
    fn drawing_of_columns(bars: &[Option<ColumnBars>]) -> CadDocument {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        for (index, _) in bars.iter().enumerate() {
            column(&mut doc, [3.0 * index as f64, 0.0], 30.0, 60.0, ColumnState::Continuous);
        }
        let handles: Vec<codec::Handle> = doc
            .model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                )
            })
            .map(|entity| entity.common().handle)
            .collect();
        assert_eq!(handles.len(), bars.len());
        for (handle, rebar) in handles.into_iter().zip(bars) {
            StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Continuous,
                rebar: *rebar,
            })
            .write(&mut doc, handle)
            .expect("stored");
        }
        doc
    }

    #[test]
    fn one_section_with_different_bars_is_two_types_and_two_marks() {
        let doc = drawing_of_columns(&[Some(sample_bars()), Some(heavier()), Some(sample_bars())]);
        let types = types_in(&doc).expect("types");
        assert_eq!(types.len(), 2, "two columns share their bars, one has others: {types:?}");
        let mut marks = Marks::default();
        marks.assign_missing(types).expect("numbered");
        assert_eq!(marks.entries().len(), 2);
        let first = marks.mark(&bars_key(30.0, 60.0, Some(sample_bars()))).expect("a mark");
        let second = marks.mark(&bars_key(30.0, 60.0, Some(heavier()))).expect("a mark");
        assert_ne!(first, second);
        assert_eq!((first.as_str(), second.as_str()), ("C1", "C2"), "numbered in key order, the smaller bars first");
    }

    #[test]
    fn one_section_with_the_same_bars_on_every_column_is_one_type_and_one_mark() {
        let doc = drawing_of_columns(&[Some(sample_bars()), Some(sample_bars()), Some(sample_bars())]);
        let types = types_in(&doc).expect("types");
        assert_eq!(types.len(), 1, "{types:?}");
        let mut marks = Marks::default();
        marks.assign_missing(types).expect("numbered");
        assert_eq!(listing(&marks), ["C1 300x600"]);
        // And the same section with no bars at all is its own type beside them.
        let mixed = drawing_of_columns(&[Some(sample_bars()), None]);
        assert_eq!(types_in(&mixed).expect("types").len(), 2);
    }

    #[test]
    fn a_column_without_bars_keeps_the_key_it_always_had() {
        let plain = bars_key(30.0, 60.0, None);
        assert_eq!(plain, column_key(30.0, 60.0, ColumnState::Continuous));
        assert_eq!(plain.rebar, None);
        assert_eq!(beam_key(25.0, 60.0, BeamKind::Dropped, 0.0).rebar, None);
        assert_eq!(wall_key(25.0, ColumnState::Continuous).rebar, None);
        // A turned column with the same steel is the same type (B is the smaller side).
        let turned = MarkKey::of(&StructKind::Column {
            width_cm: 60.0,
            depth_cm: 30.0,
            state: ColumnState::Continuous,
            rebar: Some(sample_bars()),
        });
        assert_eq!(turned, Some(bars_key(30.0, 60.0, Some(sample_bars()))));
        // The prefix still follows the state, as before.
        assert_eq!(
            bars_key(30.0, 60.0, None),
            column_key(30.0, 60.0, ColumnState::Continuous)
        );
    }

    #[test]
    fn setting_bars_on_every_column_of_a_section_keeps_its_number() {
        let plain = bars_key(30.0, 60.0, None);
        let reinforced = bars_key(30.0, 60.0, Some(sample_bars()));
        let mut marks = Marks::default();
        marks.mark_for(plain).unwrap();
        marks.mark_for(bars_key(25.0, 25.0, None)).unwrap();
        // Every 30x60 column got the bars: no plain 30x60 key is left, the reinforced one is
        // new and takes the freed number; the other section does not move.
        let before: BTreeSet<MarkKey> = [plain, bars_key(25.0, 25.0, None)].into_iter().collect();
        let now: BTreeSet<MarkKey> = [reinforced, bars_key(25.0, 25.0, None)].into_iter().collect();
        assert!(marks.carry_freed(&before, &now));
        assert_eq!(marks.assign_missing(now), Ok(false), "nothing is left without a number");
        assert_eq!(listing(&marks), ["C1 300x600", "C2 250x250"]);
        assert_eq!(marks.number(&reinforced), Some(1));
        assert_eq!(marks.number(&plain), None, "the plain key no longer has the number");
    }

    #[test]
    fn setting_bars_on_some_columns_leaves_the_number_and_gives_the_new_type_the_next() {
        let plain = bars_key(30.0, 60.0, None);
        let reinforced = bars_key(30.0, 60.0, Some(sample_bars()));
        let mut marks = Marks::default();
        marks.mark_for(plain).unwrap();
        marks.mark_for(bars_key(25.0, 25.0, None)).unwrap();
        let before: BTreeSet<MarkKey> = [plain, bars_key(25.0, 25.0, None)].into_iter().collect();
        let now: BTreeSet<MarkKey> = [plain, reinforced, bars_key(25.0, 25.0, None)].into_iter().collect();
        assert!(!marks.carry_freed(&before, &now), "a plain 30x60 column is left: nothing moves");
        assert_eq!(marks.assign_missing(now), Ok(true));
        assert_eq!(marks.number(&plain), Some(1));
        assert_eq!(marks.number(&reinforced), Some(3), "the next free number, after C2");
    }

    #[test]
    fn the_freed_number_goes_to_one_type_only_and_never_to_one_that_has_a_number() {
        let plain = bars_key(30.0, 60.0, None);
        let first = bars_key(30.0, 60.0, Some(sample_bars()));
        let second = bars_key(30.0, 60.0, Some(heavier()));
        // Two reinforced types wait: the smaller one takes the number, the other the next.
        let mut marks = Marks::default();
        marks.mark_for(plain).unwrap();
        let now: BTreeSet<MarkKey> = [first, second].into_iter().collect();
        assert!(marks.carry_freed(&[plain].into_iter().collect(), &now));
        marks.assign_missing(now.clone()).unwrap();
        assert_eq!(marks.number(&first), Some(1));
        assert_eq!(marks.number(&second), Some(2));
        // A reinforced type that already has its number is not displaced.
        let mut held = Marks::default();
        held.mark_for(first).unwrap();
        held.mark_for(plain).unwrap();
        assert!(!held.carry_freed(&[first, plain].into_iter().collect(), &[first].into_iter().collect()), "the heir has a number");
        assert_eq!(held.number(&plain), Some(2), "the plain key keeps its unused number");
        // A beam, a wall or another section is never touched.
        let mut other = Marks::default();
        other.mark_for(beam_key(25.0, 60.0, BeamKind::Dropped, 0.0)).unwrap();
        other.mark_for(wall_key(25.0, ColumnState::Continuous)).unwrap();
        other.mark_for(bars_key(25.0, 25.0, None)).unwrap();
        assert!(!other.carry_freed(
            &[beam_key(25.0, 60.0, BeamKind::Dropped, 0.0), wall_key(25.0, ColumnState::Continuous), bars_key(25.0, 25.0, None)]
                .into_iter()
                .collect(),
            &[first].into_iter().collect(),
        ));
    }

    #[test]
    fn changing_the_bars_on_every_column_of_a_mark_keeps_the_mark_and_an_unused_type_never_moves() {
        let plain = bars_key(30.0, 60.0, None);
        let first = bars_key(30.0, 60.0, Some(sample_bars()));
        let second = bars_key(30.0, 60.0, Some(heavier()));
        // Every column of C1 (first) is changed to the heavier bars: C1 follows them.
        let mut marks = Marks::default();
        marks.mark_for(first).unwrap();
        marks.mark_for(bars_key(25.0, 25.0, None)).unwrap();
        let before: BTreeSet<MarkKey> = [first, bars_key(25.0, 25.0, None)].into_iter().collect();
        let now: BTreeSet<MarkKey> = [second, bars_key(25.0, 25.0, None)].into_iter().collect();
        assert!(marks.carry_freed(&before, &now));
        assert_eq!(marks.number(&second), Some(1));
        assert_eq!(marks.number(&first), None);
        // Clearing the bars of every column of a mark keeps it on the plain type too.
        let mut cleared = Marks::default();
        cleared.mark_for(first).unwrap();
        assert!(cleared.carry_freed(&[first].into_iter().collect(), &[plain].into_iter().collect()));
        assert_eq!(cleared.number(&plain), Some(1));
        // A type no column held before the edit (its columns erased earlier, its number
        // kept until STRNUMBER) is not the edit's: it keeps its number, and the new type
        // takes the next one.
        let mut stale = Marks::default();
        stale.mark_for(first).unwrap();
        stale.mark_for(plain).unwrap();
        let before: BTreeSet<MarkKey> = [plain].into_iter().collect();
        let now: BTreeSet<MarkKey> = [plain, second].into_iter().collect();
        assert!(!stale.carry_freed(&before, &now));
        assert_eq!(stale.number(&first), Some(1), "the unused type keeps its number");
        stale.assign_missing(now).unwrap();
        assert_eq!(stale.number(&second), Some(3));
    }

    #[test]
    fn a_catalogue_with_no_bars_is_stored_byte_for_byte_as_it_was() {
        let old = vec![
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 1),
            XRecordEntry::string(1, r#"{"p":"C","a":300,"b":600,"u":0,"n":1}"#.to_owned()),
            XRecordEntry::string(1, r#"{"p":"C","a":250,"b":250,"u":0,"n":2}"#.to_owned()),
            XRecordEntry::string(1, r#"{"p":"B","a":250,"b":600,"u":0,"n":1}"#.to_owned()),
        ];
        let marks = Marks::from_stored(&old).unwrap();
        assert!(marks.entries().iter().all(|entry| entry.key.rebar.is_none()));
        assert_eq!(marks.stored().unwrap(), old);
        let json = marks.xrecord_json().unwrap();
        assert!(!json.to_string().contains("\\\"r\\\""), "{json}");
    }

    #[test]
    fn a_type_with_bars_stores_them_as_r_after_n_and_reads_them_back() {
        let reinforced = bars_key(30.0, 60.0, Some(sample_bars()));
        let mut marks = Marks::default();
        marks.mark_for(bars_key(25.0, 25.0, None)).unwrap();
        marks.mark_for(reinforced).unwrap();
        let stored = marks.stored().unwrap();
        assert_eq!(
            stored[2],
            XRecordEntry::string(1, r#"{"p":"C","a":250,"b":250,"u":0,"n":1}"#.to_owned()),
            "the type with no bars has no r"
        );
        assert_eq!(
            stored[3],
            XRecordEntry::string(
                1,
                r#"{"p":"C","a":300,"b":600,"u":0,"n":2,"r":{"bar":16,"tie":8,"nb":3,"nh":5,"held_b":[0,2],"held_h":[0,4],"s":150.0,"se":100.0,"ze":600.0}}"#
                    .to_owned()
            )
        );
        assert_eq!(Marks::from_stored(&stored).unwrap(), marks);
        let doc = with_catalogue(metre_doc(), &marks);
        assert_eq!(read(&doc), Ok(Some(marks.clone())));
        for ext in ["dxf", "dwg"] {
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032).expect("saves");
            let reloaded = crate::io::load_bytes(&format!("marks.{ext}"), bytes).expect("reloads");
            assert_eq!(read(&reloaded), Ok(Some(marks.clone())), "{ext}");
        }
        assert_eq!(
            marks.xrecord_json().unwrap()["entries"][3]["s"],
            serde_json::json!(
                r#"{"p":"C","a":300,"b":600,"u":0,"n":2,"r":{"bar":16,"tie":8,"nb":3,"nh":5,"held_b":[0,2],"held_h":[0,4],"s":150.0,"se":100.0,"ze":600.0}}"#
            )
        );

        // A beam type with bars and a name: its bars in the beam form after "n", before "m";
        // the column types beside it are written byte for byte as before.
        let beam = MarkKey::of(&StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 60.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: Some(crate::structural::rebar::tests::beam_sample()),
        })
        .unwrap();
        let mut with_beam = marks.clone();
        with_beam.entries.push(Entry {
            key: beam,
            number: 3,
            name: Some(MarkName::parse("B3").unwrap()),
        });
        let stored = with_beam.stored().unwrap();
        assert_eq!(stored[..4], marks.stored().unwrap()[..], "the column types are as before");
        assert_eq!(
            stored[4],
            XRecordEntry::string(
                1,
                r#"{"p":"B","a":250,"b":600,"u":0,"n":3,"r":{"bottom":[[3,16,1],[3,16,2]],"bottom_add":[],"top":[[4,16,1]],"support":[[[2,16,1]],[[2,16,1]]],"places":"left_right","holds":"total","side":{"per_face":{"n":2,"dia":12}},"stirrups":{"dia":10,"legs":2,"end":{"mm":150.0},"mid":{"mm":200.0}}},"m":"B3"}"#
                    .to_owned()
            )
        );
        assert_eq!(Marks::from_stored(&stored).unwrap(), with_beam);
    }

    #[test]
    fn an_r_this_build_cannot_take_as_it_is_makes_the_catalogue_unreadable() {
        let good = r#"{"bar":16,"tie":8,"nb":3,"nh":5,"held_b":[0,2],"held_h":[0,4],"s":150.0,"se":100.0,"ze":600.0}"#;
        let refused = |entry: String| {
            Marks::from_stored(&[
                XRecordEntry::int16(70, MARKS_VERSION),
                XRecordEntry::int16(71, 1),
                XRecordEntry::string(1, entry),
            ])
            .expect_err("refused")
        };
        let with = |prefix: &str, r: &str| format!(r#"{{"p":"{prefix}","a":300,"b":600,"u":0,"n":1,"r":{r}}}"#);
        assert!(Marks::from_stored(&[
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 1),
            XRecordEntry::string(1, with("C", good)),
        ])
        .is_ok());
        assert!(refused(with("C", &good.replace("\"ze\":600.0", "\"ze\":600.0,\"x\":1"))).contains("unreadable"), "an unknown member");
        assert!(refused(with("C", &good.replace("\"bar\":16,", ""))).contains("unreadable"), "a missing member");
        assert!(refused(with("C", &good.replace("16", "16.5"))).contains("unreadable"), "a fractional diameter");
        assert!(refused(with("C", "\"x\"")).contains("unreadable"), "not an object");
        assert!(refused(with("C", &good.replace("\"bar\":16", "\"bar\":5"))).contains("not valid"), "a sanity rule");
        assert!(refused(with("C", &good.replace("[0,2]", "[1,2]"))).contains("not valid"), "held positions off the corners");
        assert!(refused(with("C", &good.replace("[0,2]", "[2,0]"))).contains("unreadable"), "held positions that go down");
        // A beam prefix reads only the beam form, a column prefix only the column form, and a
        // wall has no reinforcement in either.
        let beam = r#"{"bottom":[[3,16,1]],"bottom_add":[],"top":[],"support":[[],[]],"places":"both","holds":"added","stirrups":{"dia":8,"legs":2,"end":{"per_metre":7},"mid":{"per_metre":7}}}"#;
        for prefix in ["B", "IB"] {
            let read = Marks::from_stored(&[
                XRecordEntry::int16(70, MARKS_VERSION),
                XRecordEntry::int16(71, 1),
                XRecordEntry::string(1, with(prefix, beam)),
            ])
            .expect("a beam form on a beam prefix reads");
            assert!(
                matches!(read.entries()[0].key.rebar, Some(TypeBars::Beam(_))),
                "{prefix}"
            );
            assert!(refused(with(prefix, good)).contains("unreadable"), "a column form on {prefix}");
            assert!(
                refused(with(prefix, &beam.replace("\"legs\":2", "\"legs\":3"))).contains("not valid"),
                "a sanity rule on {prefix}"
            );
        }
        assert!(refused(with("C", beam)).contains("unreadable"), "a beam form on C");
        for r in [good, beam] {
            let text = format!(r#"{{"p":"W","a":250,"b":0,"u":0,"n":1,"r":{r}}}"#);
            let reason = refused(text);
            assert!(
                reason.contains("unreadable") || reason.contains("only a column or beam type has"),
                "{reason}"
            );
        }
        let mut two = vec![
            XRecordEntry::int16(70, MARKS_VERSION),
            XRecordEntry::int16(71, 1),
            XRecordEntry::string(1, with("C", good)),
        ];
        two.push(XRecordEntry::string(
            1,
            format!(r#"{{"p":"C","a":300,"b":600,"u":0,"n":2,"r":{good}}}"#),
        ));
        assert!(Marks::from_stored(&two).expect_err("the same type twice").contains("already listed"));
    }

    #[test]
    fn the_schedule_and_the_labels_take_a_reinforced_type_by_its_mark() {
        let doc = drawing_of_columns(&[Some(sample_bars()), Some(heavier()), None]);
        let mut marks = Marks::default();
        marks.assign_missing(types_in(&doc).unwrap()).unwrap();
        let doc = with_catalogue(doc, &marks);
        let found = read(&doc).unwrap().unwrap();
        assert_eq!(found.entries().len(), 3, "three types of one section");
        let schedule = schedule::build(&doc, 3.2).expect("a schedule");
        let mut rows: Vec<(String, usize)> = schedule
            .columns
            .iter()
            .map(|row| (row.mark.clone(), row.count))
            .collect();
        rows.sort();
        assert_eq!(rows, [("C1".to_owned(), 1), ("C2".to_owned(), 1), ("C3".to_owned(), 1)]);
        let plain = found.label_text(&bars_key(30.0, 60.0, None)).expect("a label");
        let with_bars = found.label_text(&bars_key(30.0, 60.0, Some(sample_bars()))).expect("a label");
        assert!(plain.ends_with("(300X600)") && with_bars.ends_with("(300X600)"), "{plain} {with_bars}");
        assert_ne!(plain, with_bars, "the marks differ");
    }
    // ---- names the engineer types (the types window, SD1 step 3b) ----

    #[test]
    fn a_mark_name_is_letters_then_digits_or_one_letter() {
        for (typed, kept) in [
            ("ca", "CA"),
            (" C-A ", "C-A"),
            ("CX12", "CX12"),
            ("c 7", "C 7"),
            ("\u{0639}1", "\u{0639}1"),
            ("ABC", "ABC"),
            ("c1a", "C1A"),
            ("C-1A", "C-1A"),
            ("CA1B", "CA1B"),
        ] {
            assert_eq!(MarkName::parse(typed).map(|name| name.text().to_owned()), Ok(kept.to_owned()), "{typed}");
        }
        // A letter after the digits makes a name, never a number; separators leave the key.
        assert_eq!(MarkName::parse("C1A").unwrap().prefix_and_number(), ("C".to_owned(), None));
        assert_eq!(MarkName::parse("C-1A").unwrap().key(), "C1A");
        for typed in ["", "1C", "ABCD", "C1234", "C--1", "C1AB", "C-AB", "C*"] {
            assert!(MarkName::parse(typed).is_err(), "{typed} is not a mark");
        }
    }

    #[test]
    fn a_type_takes_the_name_the_engineer_types_and_keeps_it_through_renumbering() {
        let mut marks = Marks::default();
        let big = column_key(30.0, 60.0, ColumnState::Continuous);
        let small = column_key(25.0, 25.0, ColumnState::Continuous);
        let beam = beam_key(30.0, 60.0, BeamKind::Dropped, 0.0);
        marks.assign_missing([big, small, beam]).unwrap();
        assert_eq!(marks.mark(&big).as_deref(), Some("C2"));
        // Its own prefix and a number set the number.
        marks.set_name(&big, Some("c7")).unwrap();
        assert_eq!((marks.mark(&big).as_deref(), marks.number(&big)), (Some("C7"), Some(7)));
        assert!(marks.set_name(&small, Some("C7")).unwrap_err().contains("another type"));
        // Another prefix's numbered form is refused; a name is kept as typed.
        assert!(marks.set_name(&big, Some("B3")).unwrap_err().contains("how B types are numbered"));
        marks.set_name(&big, Some("C-A")).unwrap();
        assert_eq!(marks.mark(&big).as_deref(), Some("C-A"));
        assert_eq!(marks.number(&big), Some(7), "the number stays for the order");
        assert!(marks.set_name(&small, Some("c-a")).unwrap_err().contains("another type"));
        assert!(marks.set_name(&small, Some("C1234")).is_err());
        // Letters, one separator and digits are the prefix's number however they are spaced
        // (the one splitter, `MarkName::prefix_and_number`): `C 7` beside the type numbered 7
        // is refused, naming it; `C-9` and `C.1` set the number; `B-3` is a B number.
        assert!(marks.set_name(&small, Some("C 7")).unwrap_err().contains("another type (C-A, C7)"));
        marks.set_name(&small, Some("c-9")).unwrap();
        assert_eq!((marks.mark(&small).as_deref(), marks.number(&small)), (Some("C9"), Some(9)));
        marks.set_name(&small, Some("C.1")).unwrap();
        assert_eq!((marks.mark(&small).as_deref(), marks.number(&small)), (Some("C1"), Some(1)));
        assert!(marks.set_name(&small, Some("C 0")).unwrap_err().contains("number 0"));
        assert!(marks.set_name(&big, Some("B-3")).unwrap_err().contains("how B types are numbered"));
        // Two names that read as one mark are refused: `ع 1` beside a type named `ع1`.
        marks.set_name(&beam, Some("\u{0639}1")).unwrap();
        assert!(marks.set_name(&small, Some("\u{0639} 1")).unwrap_err().contains("another type (\u{0639}1, B1)"));
        marks.set_name(&beam, None).unwrap();
        // Stored and read back with "m"; an empty name takes it off.
        let entries = marks.stored().unwrap();
        assert!(entries.iter().any(|entry| matches!(&entry.value, XRecordValue::String(text) if text.ends_with(r#""n":7,"m":"C-A"}"#))));
        let back = Marks::from_stored(&entries).unwrap();
        assert_eq!(back, marks);
        let mut cleared = back.clone();
        cleared.set_name(&big, Some("")).unwrap();
        assert_eq!(cleared.mark(&big).as_deref(), Some("C7"));
        // A type with no mark yet cannot be named.
        let other = column_key(40.0, 40.0, ColumnState::Continuous);
        assert!(marks.set_name(&other, Some("CB")).unwrap_err().contains("no mark yet"));
        // Two types of one name do not read.
        let mut twice = entries.clone();
        twice.push(XRecordEntry::string(1, r#"{"p":"C","a":400,"b":400,"u":0,"n":9,"m":"C-A"}"#));
        assert!(Marks::from_stored(&twice).unwrap_err().contains("two types"));

        // A mapping is checked as the catalogue will be once it is set, so C1 and C2 swap; one
        // type given two names is refused and nothing changes; `C-1A` is taken while `C1A` is.
        let mut fresh = Marks::default();
        let one = column_key(25.0, 25.0, ColumnState::Continuous);
        let two = column_key(30.0, 60.0, ColumnState::Continuous);
        fresh.mark_for(one).unwrap();
        fresh.mark_for(two).unwrap();
        fresh.set_names(&[(one, Some("C2".to_owned())), (two, Some("c1".to_owned()))]).unwrap();
        assert_eq!((fresh.mark(&one).as_deref(), fresh.mark(&two).as_deref()), (Some("C2"), Some("C1")));
        let refused = fresh.set_names(&[(one, Some("C5".to_owned())), (one, Some("C6".to_owned()))]);
        assert!(refused.unwrap_err().contains("\"C5\" and \"C6\" name one type: its columns have the same section and bars"));
        assert_eq!(fresh.mark(&one).as_deref(), Some("C2"), "nothing changes");
        let girder = beam_key(30.0, 60.0, BeamKind::Dropped, 0.0);
        fresh.mark_for(girder).unwrap();
        let refused = fresh.set_names(&[(girder, Some("B5".to_owned())), (girder, Some("B6".to_owned()))]);
        assert!(refused
            .unwrap_err()
            .contains("\"B5\" and \"B6\" name one type: its beams have the same section, kind and bars"));
        fresh.set_name(&one, Some("C1A")).unwrap();
        assert!(fresh.set_name(&two, Some("C-1A")).unwrap_err().contains("another type (C1A, C2)"));

        // Proposing names for types read from a foreign drawing.
        let mut catalogue = Marks::default();
        let held = column_key(30.0, 80.0, ColumnState::Continuous);
        let upper = column_key(40.0, 40.0, ColumnState::Continuous);
        catalogue.mark_for(held).unwrap();
        catalogue.mark_for(upper).unwrap();
        let planted = column_key(25.0, 25.0, ColumnState::Planted);
        let new = column_key(30.0, 60.0, ColumnState::Continuous);
        let first = column_key(35.0, 35.0, ColumnState::Continuous);
        let second = column_key(45.0, 45.0, ColumnState::Continuous);
        let mark = |text: &str| MarkName::parse(text).unwrap();
        let shown = |proposals: &[Proposal]| -> Vec<(Option<String>, Option<String>)> {
            proposals
                .iter()
                .map(|proposal| (proposal.name.map(|name| name.text().to_owned()), proposal.why.clone()))
                .collect()
        };
        let proposals = catalogue.propose_names(
            &[(planted, mark("C3")), (new, mark("C1")), (first, mark("C5")), (second, mark("C5"))],
            &BTreeSet::new(),
        );
        assert_eq!(
            shown(&proposals),
            vec![
                (Some("PC3".to_owned()), Some("C3 is planted: PC3".to_owned())),
                (Some("C1A".to_owned()), Some("C1 is 300X800; this type is C1A".to_owned())),
                (Some("C5".to_owned()), None),
                (Some("C5A".to_owned()), Some("C5 is taken by another type read here; this type is C5A".to_owned())),
            ]
        );
        // The holder of the name stands only on floors above: it gives the name up and takes
        // the letter form, in one mapping with this type.
        let swapped = catalogue.propose_names(&[(new, mark("C2"))], &BTreeSet::from([upper]));
        assert_eq!(
            shown(&swapped),
            vec![
                (
                    Some("C2".to_owned()),
                    Some("C2 moves to this type, lower in the building; the type above becomes C2A".to_owned())
                ),
                (
                    Some("C2A".to_owned()),
                    Some("C2 moves to a type lower in the building; this type becomes C2A".to_owned())
                ),
            ]
        );
        assert_eq!((swapped[1].key, swapped[1].wanted), (upper, mark("C2")));
        let mapping: Vec<(MarkKey, Option<String>)> = swapped
            .iter()
            .map(|proposal| (proposal.key, proposal.name.map(|name| name.text().to_owned())))
            .collect();
        catalogue.mark_for(new).unwrap();
        catalogue.set_names(&mapping).unwrap();
        assert_eq!((catalogue.mark(&new).as_deref(), catalogue.mark(&upper).as_deref()), (Some("C2"), Some("C2A")));
        assert_eq!(catalogue.mark(&held).as_deref(), Some("C1"));
    }
}
