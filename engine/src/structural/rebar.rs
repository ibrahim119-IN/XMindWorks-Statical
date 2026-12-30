//! Column reinforcement (SD1 step 3): the reinforcement the engineer states for each column,
//! kept on the column, and the project's materials kept in the drawing.
//!
//! Manual drafting data, not design: no ACI 318-25 clause applies and nothing here checks a
//! bar count, a spacing or a diameter against a code limit. The only rules are sanity rules
//! (a number that is a whole millimetre, a count that fits the section's faces, a spacing
//! that is a spacing); a value the engineer has not stated stays missing and is reported
//! ([`super::connect`]), never guessed. Step 4 (the `.xbx` writer) reads it.
//!
//! A column type is its section and its reinforcement together ([`super::marks::MarkKey`]):
//! any difference in either is another type, so two 20x70 columns with different bars are
//! two types and two marks.
//!
//! # On each column
//!
//! [`ColumnBars`] is optional data of the column's own structural record
//! ([`super::record::StructKind::Column`], `rebar`), beside its width, depth and state. A
//! column with none is stored exactly as before (format 2); a column with bars is format
//! [`super::record::REBAR_FORMAT_VERSION`] (6). A build that does not know format 6 refuses
//! the record, as it does any newer format.
//!
//! The fields are in the column's own faces, which do not depend on how it was drawn: **B is
//! the smaller side and H the larger** (as the mark's `a` and `b`), so two columns turned 90
//! degrees with the same steel hold the same values and are one type. (A square column has
//! `a == b`; which side is B is then the `.xbx` writer's choice, the record only keeps the
//! numbers.) The corner bars are counted on both faces they belong to.
//!
//! - `bar`: the main bar diameter, mm (one diameter for now);
//! - `nb`: the bars on each B face; `nh`: the bars on each H face. The section holds
//!   `2 * (nb + nh) - 4` bars;
//! - `tie`: the tie diameter, mm;
//! - `held_b`: the positions, counted from 0 at the low end of a B face, of the bars the tie
//!   legs hold on that face; `held_h`: the same on an H face. Each list is strictly
//!   increasing, starts at 0 and ends at `n - 1` (the corners, which the perimeter tie
//!   holds), so its length, from 2 to `n`, is the number of legs across that face;
//! - `s`: the tie spacing in the middle zone, mm; `se`: the spacing in the end zones, mm;
//!   `ze`: the length of each end zone, mm. They are kept exactly as stated, never rounded to
//!   a per-metre rate (`5/m` is 200 mm). With no end zone (`ze` 0) `se` equals `s`.
//!
//! Stored in the record after the state: Int16 `bar`, `tie`, `nb`, `nh`; Int16 `held_b`
//! count then its positions; the same for `held_h`; then Real `s`, `se`, `ze`.
//!
//! # The legs and the ties
//!
//! The perimeter tie goes around the whole section. [`inner_ties`] derives the inner ties
//! from one held list: with `l` held bars, the closed inner ties pair `held[k]` with
//! `held[l - 1 - k]` for `k = 1 ..= (l - 2) / 2`, and when `l - 2` is odd one single-leg
//! cross tie stands at `held[(l - 1) / 2]` (a 135 degree hook at one end and 90 at the
//! other): two legs make one closed tie, an odd leg is a cross tie.
//!
//! **Names are crossed in the kit.** A leg across a B face runs parallel to the H side, so
//! `held_b.len()` is what the kit calls `LegsH` (`LegsParallelAxis3`), and `held_h.len()` is
//! its `LegsB` (`LegsParallelAxis2`), the count of bars held on the H face
//! (`KitColumnTies.cs` line 250/251: `LegsParallelAxis2` against `BarsPerHFace`;
//! `XdSchedules.cs` line 1802 `row.LegsB = hHeld.Count`, line 2073). The `.xbx` writer maps
//! `held_h` to `LegsB` and `held_b` to `LegsH`.
//!
//! # Own ties (the types window, SD1 step 3b)
//!
//! In place of the ties the legs make, the engineer may draw the inner ties himself on picked
//! bars, as SmartCol's manual builder does: `ties` ([`OwnTies`]). The bars are named by their
//! **ring number**: 0 at the corner where a B face meets an H face, then along the B face (the
//! bottom, `nb` bars, columns 0 to `nb - 1`), up the H face beside it (rows 0 to `nh - 1`),
//! back along the other B face and down the other H face, `2 * (nb + nh) - 4` numbers in all
//! ([`ColumnBars::ring_cell`]). A tie is its bars in ring order, which is the order round its
//! outline: 2 bars a cap (a single leg), 3 a triangle, 4 a rectangle or a diamond, 5 a
//! pentagon. The perimeter tie is always there and is never an own tie. With own ties the held
//! lists are the bars the ties hold on each face (so the legs still say what is held), and
//! own ties that are exactly the ties of the legs are stored as the legs (`ties` absent): one
//! layout, one type. A column with own ties is stored at format 7: after `ze`, Int16 the tie
//! count, then each tie as Int16 its bar count and its ring numbers.
//!
//! # Beam bars
//!
//! A beam type keeps the bars its schedule states ([`BeamBars`]): the bottom bars that run the
//! span and those added, the top bars, the bars over the two supports with where they are
//! written ([`Places`]) and whether they are the added bars or the total ([`SupportHolds`]),
//! the side bars, and the stirrups with their end and middle spacing, each spacing in mm or
//! a count a metre ([`Pitch`]). Zone lengths, laps and cut-offs are not kept: they come from
//! the code at detailing. Like a column, a beam type is its section, kind and bars together,
//! so two beams of one section with different bars are two types. A beam with bars is stored
//! in its record at format [`super::record::BEAM_BARS_FORMAT_VERSION`] (10), after its kind
//! (and after its upper height when inverted); a beam with none is stored exactly as before.
//! A beam whose stirrups have own stirrups is stored at format
//! [`super::record::BEAM_OWN_STIRRUPS_FORMAT_VERSION`] (11): the format 10 values, then the
//! own stirrups (see "Own stirrups").
//! [`BeamInput`] is the typed form the hand editor and the schedule reader send, and
//! [`beam_types`] lists the drawing's beam types with their bars.
//!
//! # Own stirrups (the Type Creator, beams)
//!
//! A beam's stirrups are its outer stirrup (its two legs on the two corner bars) plus inner
//! stirrups the engineer may draw on the section ([`OwnStirrups`]). Every leg is vertical, so an
//! inner stirrup is named by the **bottom layer-1 bars** its legs stand on, counted from 0 at the
//! left of the section: `S<k>` one leg at bar `k` (a cross tie hooked round bar `k` and the top),
//! `R<i>-<j>` a closed stirrup with a leg at bar `i` and a leg at bar `j`, `i < j`. The text is
//! the stirrups apart by a space (or `;`), rectangles first, each in increasing order: `R1-4 S2`.
//! With own stirrups `legs` is `2 + singles + 2 * rectangles`: the input may leave `legs` out and
//! the check fills it; a typed `legs` that differs is a problem. The stirrups carry them
//! ([`Stirrups::own`], absent for none), so they are stored, read back, and part of the type:
//! two beams with the same bars and different own stirrups are two types. A beam at format 11
//! stores, after the middle pitch, Int16 the stirrup count, then each stirrup as Int16 its kind
//! (1 single, 2 rectangle) and its bar numbers (one for a single, two for a rectangle).
//!
//! # The project's materials
//!
//! The clear cover, `fcu` and `fy` are one value each for the whole project, stored as the
//! XRecord `TYREX_COLUMN_REBAR` in the Model layout's extension dictionary, a sibling of
//! `TYREX_FLOORS` ([`super::floors`]):
//!
//! - code 70, Int16: the format version, [`REBAR_VERSION`];
//! - code 40, 41, 42, Double, each only when set: the cover in mm, `fcu` and `fy` in MPa.
//!
//! A build that does not know a code or a version refuses the record rather than guess, as
//! the floors table does. Everything is a pure function of the drawing or of a value.

use std::cmp::Ordering;
use std::hash::{Hash, Hasher};

use codec::objects::{XRecordEntry, XRecordValue};
use codec::{CadDocument, EntityType, Handle};
use serde::{Deserialize, Serialize};

use super::marks::{MarkKey, Marks};
use super::record::{size_text, StructKind, StructRecord};
use super::style::settings_owner;

/// The name of the project materials XRecord.
pub const REBAR_RECORD: &str = "TYREX_COLUMN_REBAR";
/// The materials record format this build writes and reads.
pub const REBAR_VERSION: i16 = 1;

/// The smallest and largest bar or tie diameter, in whole mm: a sanity range for a typed
/// value, not a code limit.
pub const DIAMETER_RANGE_MM: (u16, u16) = (6, 40);
/// The most bars one section may hold: a typing slip, not a design limit.
pub const MAX_BARS: u32 = 200;
/// The largest tie spacing, in mm: a typing slip, not a design limit.
pub const MAX_SPACING_MM: f64 = 1000.0;
/// The longest end zone, in mm: a typing slip, not a design limit.
pub const MAX_END_ZONE_MM: f64 = 5000.0;

/// The most own inner ties one section may hold: a typing slip, not a design limit.
pub const MAX_OWN_TIES: usize = 24;
/// The most bars one own tie holds (a pentagon).
pub const MAX_TIE_BARS: usize = 5;

/// The letter the diameters are written with in text (`Φ16`).
pub(crate) const PHI: char = '\u{03A6}';

/// A length in mm kept exactly as it was stated (finite; the sanity rules bound it). It is
/// `Eq`, `Ord` and `Hash` by its value so a column type can contain it.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Mm(pub f64);

impl Mm {
    /// The value in mm.
    pub fn get(self) -> f64 {
        self.0
    }

    /// The value without float noise: at most 3 decimals, none trailing (`5.6`, `166.667`).
    pub fn text(self) -> String {
        let text = format!("{:.3}", self.0);
        text.trim_end_matches('0').trim_end_matches('.').to_owned()
    }

    fn key(self) -> u64 {
        // -0 and 0 are one value.
        (if self.0 == 0.0 { 0.0 } else { self.0 }).to_bits()
    }
}

impl PartialEq for Mm {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Mm {}

impl PartialOrd for Mm {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Mm {
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.total_cmp(&other.0)
    }
}

impl Hash for Mm {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.key().hash(state);
    }
}

/// The positions on a face of the bars the tie legs hold, from 0 at the face's low end. A
/// set of positions below [`Held::LIMIT`], kept as a bit set so a column type stays `Copy`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Held(u128);

impl Held {
    /// The positions are below this (a face never holds more bars than [`MAX_BARS`] allows).
    pub const LIMIT: u16 = 128;

    /// The held positions, which must be strictly increasing and below [`Held::LIMIT`].
    pub fn from_positions(positions: &[u16]) -> Result<Self, String> {
        let mut bits = 0u128;
        let mut last: Option<u16> = None;
        for &position in positions {
            if position >= Self::LIMIT {
                return Err(format!(
                    "The held position {position} is too big: positions are below {}.",
                    Self::LIMIT
                ));
            }
            if last.is_some_and(|last| position <= last) {
                return Err(format!(
                    "The held positions must go up, each more than the one before ({})",
                    positions.iter().map(u16::to_string).collect::<Vec<_>>().join(",")
                ));
            }
            last = Some(position);
            bits |= 1u128 << position;
        }
        Ok(Self(bits))
    }

    /// The default for `legs` legs across a face of `n` bars: the positions
    /// `round(k * (n - 1) / (legs - 1))` for `k = 0 ..= legs - 1`, an even spread on the
    /// bars (geometry only), all of them when `legs == n`. `None` when `legs` is not from 2
    /// to `n`.
    pub fn even(n: u16, legs: u16) -> Option<Self> {
        if legs < 2 || legs > n || n > Self::LIMIT {
            return None;
        }
        let (span, gaps) = (u32::from(n) - 1, u32::from(legs) - 1);
        let positions: Vec<u16> = (0..=gaps)
            .map(|k| ((2 * k * span + gaps) / (2 * gaps)) as u16)
            .collect();
        Self::from_positions(&positions).ok()
    }

    /// The positions, ascending.
    pub fn positions(&self) -> Vec<u16> {
        (0..Self::LIMIT).filter(|bit| self.0 >> bit & 1 == 1).collect()
    }

    /// How many bars are held: the legs across the face.
    pub fn len(&self) -> u16 {
        self.0.count_ones() as u16
    }

    /// Whether no bar is held.
    pub fn is_empty(&self) -> bool {
        self.0 == 0
    }

    /// The positions as they are typed: `0,2,4`.
    pub fn text(&self) -> String {
        self.positions()
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(",")
    }

    /// Reads the engineer's text: numbers separated by commas or spaces.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut positions = Vec::new();
        for word in text.split(|ch: char| ch == ',' || ch.is_whitespace()).filter(|word| !word.is_empty()) {
            positions.push(word.parse::<u16>().map_err(|_| {
                format!("\"{word}\" is not a held position: write whole numbers like 0,2,4.")
            })?);
        }
        Self::from_positions(&positions)
    }
}

impl Serialize for Held {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.positions().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Held {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let positions = Vec::<u16>::deserialize(deserializer)?;
        Self::from_positions(&positions).map_err(serde::de::Error::custom)
    }
}

/// The inner ties one held list makes (the perimeter tie is not among them): closed ties as
/// pairs of held positions, and at most one single-leg cross tie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnerTies {
    /// Each closed tie as its two held positions, outer pair first.
    pub closed: Vec<(u16, u16)>,
    /// The position of the cross tie (a single leg: a 135 degree hook at one end, 90 at the
    /// other), when the legs left over after pairing are odd.
    pub cross: Option<u16>,
}

/// The inner ties of a held list `held` (ascending positions, `l` of them): the closed ties
/// pair `held[k]` with `held[l - 1 - k]` for `k = 1 ..= (l - 2) / 2`, and when `l - 2` is odd
/// a cross tie stands at `held[(l - 1) / 2]`. Two legs make one closed tie; an odd leg is a
/// cross tie. With `l < 3` there is none.
pub fn inner_ties(held: &[u16]) -> InnerTies {
    let l = held.len();
    if l < 3 {
        return InnerTies {
            closed: Vec::new(),
            cross: None,
        };
    }
    let closed = (1..=(l - 2) / 2).map(|k| (held[k], held[l - 1 - k])).collect();
    let cross = ((l - 2) % 2 == 1).then(|| held[(l - 1) / 2]);
    InnerTies { closed, cross }
}

/// One inner tie drawn on picked bars: its bars as ring numbers (see the module documentation),
/// increasing, 2 to [`MAX_TIE_BARS`] of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct OwnTie {
    bars: [u8; MAX_TIE_BARS],
    len: u8,
}

impl OwnTie {
    /// The tie on `bars` (any order); refused when it has fewer than 2 or more than
    /// [`MAX_TIE_BARS`] bars, names a bar twice or a ring number past 255.
    pub fn new(bars: &[u16]) -> Result<Self, String> {
        if !(2..=MAX_TIE_BARS).contains(&bars.len()) {
            return Err(format!(
                "a tie holds 2 to {MAX_TIE_BARS} bars, not {}",
                bars.len()
            ));
        }
        let mut sorted = bars.to_vec();
        sorted.sort_unstable();
        if sorted.windows(2).any(|pair| pair[0] == pair[1]) {
            return Err("a tie names one bar twice".to_owned());
        }
        let mut tie = Self::default();
        for (slot, &bar) in tie.bars.iter_mut().zip(&sorted) {
            *slot = u8::try_from(bar).map_err(|_| format!("bar {bar} is past the last bar"))?;
        }
        tie.len = sorted.len() as u8;
        Ok(tie)
    }

    /// The ring numbers of its bars, increasing.
    pub fn bars(&self) -> &[u8] {
        &self.bars[..usize::from(self.len)]
    }

    /// `0-4-9-13`.
    pub fn text(&self) -> String {
        self.bars()
            .iter()
            .map(u8::to_string)
            .collect::<Vec<_>>()
            .join("-")
    }
}

/// The own inner ties of a section, sorted, none twice, at most [`MAX_OWN_TIES`]. Stored and
/// carried as a list of ring-number lists, `[[0,4,9,13],[2,11]]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct OwnTies {
    len: u8,
    ties: [OwnTie; MAX_OWN_TIES],
}

impl OwnTies {
    /// The ties `ties` in their stored order; refused when one is there twice or there are
    /// more than [`MAX_OWN_TIES`].
    pub fn new(ties: &[OwnTie]) -> Result<Self, String> {
        if ties.len() > MAX_OWN_TIES {
            return Err(format!(
                "a section holds at most {MAX_OWN_TIES} own ties, not {}",
                ties.len()
            ));
        }
        let mut sorted = ties.to_vec();
        sorted.sort_unstable();
        if let Some(pair) = sorted.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("the tie {} is there twice", pair[0].text()));
        }
        let mut own = Self::default();
        own.ties[..sorted.len()].copy_from_slice(&sorted);
        own.len = sorted.len() as u8;
        Ok(own)
    }

    /// The ties, in their stored order.
    pub fn ties(&self) -> &[OwnTie] {
        &self.ties[..usize::from(self.len)]
    }

    /// The ties as typed: `0-4-9-13; 2-11`, empty with none.
    pub fn text(&self) -> String {
        self.ties()
            .iter()
            .map(OwnTie::text)
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// The ties typed as [`OwnTies::text`] writes them (a tie's bars apart by `-`, `,` or a
    /// space, the ties apart by `;`); empty text is no inner tie at all.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut ties = Vec::new();
        for part in text.split(';').map(str::trim).filter(|part| !part.is_empty()) {
            let bars = part
                .split(|ch: char| ch == '-' || ch == ',' || ch.is_whitespace())
                .filter(|word| !word.is_empty())
                .map(|word| {
                    word.parse::<u16>()
                        .map_err(|_| format!("\"{word}\" is not a bar number"))
                })
                .collect::<Result<Vec<u16>, String>>()?;
            ties.push(OwnTie::new(&bars).map_err(|reason| format!("{part}: {reason}"))?);
        }
        Self::new(&ties)
    }
}

impl Serialize for OwnTies {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let lists: Vec<Vec<u8>> = self.ties().iter().map(|tie| tie.bars().to_vec()).collect();
        lists.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for OwnTies {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let lists = Vec::<Vec<u16>>::deserialize(deserializer)?;
        let ties = lists
            .iter()
            .map(|bars| OwnTie::new(bars))
            .collect::<Result<Vec<_>, String>>()
            .map_err(serde::de::Error::custom)?;
        Self::new(&ties).map_err(serde::de::Error::custom)
    }
}

/// One inner stirrup of a beam, named by the bottom layer-1 bars its vertical legs stand on
/// (see the module documentation, "Own stirrups"). Rectangles sort before singles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OwnStirrup {
    /// A closed stirrup with a leg at bar `i` and a leg at bar `j`, `i < j`.
    Rectangle(u8, u8),
    /// One vertical leg at bar `k`: a cross tie hooked round bar `k` and the top.
    Single(u8),
}

impl Default for OwnStirrup {
    fn default() -> Self {
        OwnStirrup::Single(0)
    }
}

impl OwnStirrup {
    /// The legs it adds to the outer stirrup's two: 2 for a rectangle, 1 for a single.
    pub fn legs(self) -> u16 {
        match self {
            OwnStirrup::Rectangle(..) => 2,
            OwnStirrup::Single(_) => 1,
        }
    }

    /// The bars its legs stand on, increasing.
    pub fn bars(self) -> Vec<u8> {
        match self {
            OwnStirrup::Rectangle(i, j) => vec![i, j],
            OwnStirrup::Single(k) => vec![k],
        }
    }

    /// `rectangle` or `single`.
    pub fn word(self) -> &'static str {
        match self {
            OwnStirrup::Rectangle(..) => "rectangle",
            OwnStirrup::Single(_) => "single",
        }
    }

    /// `R1-4` or `S2`.
    pub fn text(self) -> String {
        match self {
            OwnStirrup::Rectangle(i, j) => format!("R{i}-{j}"),
            OwnStirrup::Single(k) => format!("S{k}"),
        }
    }

    /// One stirrup as typed: `S2`, or `R1-4` (the two bars in either order).
    fn parse(part: &str) -> Result<Self, String> {
        let refused = || {
            format!("\"{part}\" is not an inner stirrup: write R<i>-<j> for a rectangle on two bars or S<k> for a single leg, like R1-4 S2")
        };
        let number = |word: &str| word.trim().parse::<u8>().map_err(|_| refused());
        let mut chars = part.chars();
        let kind = chars.next().ok_or_else(refused)?.to_ascii_uppercase();
        let body = chars.as_str();
        match kind {
            'S' => Ok(OwnStirrup::Single(number(body)?)),
            'R' => {
                let (first, second) = body.split_once('-').ok_or_else(refused)?;
                let (i, j) = (number(first)?, number(second)?);
                if i == j {
                    return Err(format!("{part}: a rectangle stands on two different bars"));
                }
                Ok(OwnStirrup::Rectangle(i.min(j), i.max(j)))
            }
            _ => Err(refused()),
        }
    }
}

/// The own inner stirrups of a beam, sorted, none twice, at most [`MAX_OWN_TIES`]. Carried as a
/// list, `[{"rectangle":[1,4]},{"single":2}]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct OwnStirrups {
    len: u8,
    items: [OwnStirrup; MAX_OWN_TIES],
}

impl OwnStirrups {
    /// The stirrups `items`, sorted; refused when one is there twice, a rectangle does not
    /// stand on `i < j`, or there are more than [`MAX_OWN_TIES`].
    pub fn new(items: &[OwnStirrup]) -> Result<Self, String> {
        if items.len() > MAX_OWN_TIES {
            return Err(format!(
                "a beam holds at most {MAX_OWN_TIES} inner stirrups, not {}",
                items.len()
            ));
        }
        if let Some(OwnStirrup::Rectangle(i, j)) =
            items.iter().find(|item| matches!(item, OwnStirrup::Rectangle(i, j) if i >= j))
        {
            return Err(format!("the rectangle R{i}-{j} must stand on two bars, the first below the second"));
        }
        let mut sorted = items.to_vec();
        sorted.sort_unstable();
        if let Some(pair) = sorted.windows(2).find(|pair| pair[0] == pair[1]) {
            return Err(format!("the stirrup {} is there twice", pair[0].text()));
        }
        let mut own = Self::default();
        own.items[..sorted.len()].copy_from_slice(&sorted);
        own.len = sorted.len() as u8;
        Ok(own)
    }

    /// The stirrups, in their stored order.
    pub fn items(&self) -> &[OwnStirrup] {
        &self.items[..usize::from(self.len)]
    }

    /// Whether there is no inner stirrup.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The stirrup legs the beam has with these: 2 for the outer stirrup, then each stirrup's.
    pub fn legs(&self) -> u16 {
        2 + self.items().iter().map(|item| item.legs()).sum::<u16>()
    }

    /// The stirrups as typed: `R1-4 S2`, empty with none.
    pub fn text(&self) -> String {
        self.items()
            .iter()
            .map(|item| item.text())
            .collect::<Vec<_>>()
            .join(" ")
    }

    /// The stirrups typed as [`OwnStirrups::text`] writes them (apart by a space, `;` or `,`);
    /// empty text is no inner stirrup at all.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut items = Vec::new();
        for part in text
            .split(|ch: char| ch == ';' || ch == ',' || ch.is_whitespace())
            .filter(|part| !part.is_empty())
        {
            items.push(OwnStirrup::parse(part)?);
        }
        Self::new(&items)
    }

    /// Every rule the stirrups break on a beam whose bottom layer 1 holds `bottom` bars (bars
    /// 0 to `bottom - 1`): a bar that is not there, the rectangle that is the outer stirrup (its
    /// legs on the two corner bars), a bar holding two inner legs.
    pub fn problems(&self, bottom: u16) -> Vec<String> {
        let mut problems = Vec::new();
        for item in self.items() {
            if let Some(bar) = item.bars().into_iter().find(|&bar| u16::from(bar) >= bottom) {
                problems.push(if bottom == 0 {
                    format!(
                        "The inner stirrup {} names bar {bar}, but the beam has no bottom bar in layer 1.",
                        item.text()
                    )
                } else {
                    format!(
                        "The inner stirrup {} names bar {bar}; the bottom layer-1 bars are numbered 0 to {}.",
                        item.text(),
                        bottom - 1
                    )
                });
            } else if matches!(item, OwnStirrup::Rectangle(0, last) if u16::from(*last) + 1 == bottom) {
                problems.push(format!(
                    "The inner stirrup {} is the outer stirrup, which every beam has already (its legs stand on the two corner bars).",
                    item.text()
                ));
            }
        }
        let mut bars: Vec<(u8, OwnStirrup)> = self
            .items()
            .iter()
            .flat_map(|&item| item.bars().into_iter().map(move |bar| (bar, item)))
            .collect();
        bars.sort_unstable();
        for pair in bars.windows(2).filter(|pair| pair[0].0 == pair[1].0) {
            problems.push(format!(
                "Bar {} holds two stirrup legs (the inner stirrups {} and {}).",
                pair[0].0,
                pair[0].1.text(),
                pair[1].1.text()
            ));
        }
        problems
    }
}

impl Serialize for OwnStirrups {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.items().serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for OwnStirrups {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let items = Vec::<OwnStirrup>::deserialize(deserializer)?;
        Self::new(&items).map_err(serde::de::Error::custom)
    }
}

/// The reinforcement of one column, as the engineer states it: see the module documentation
/// for what each field means, the faces and how it is stored. Whole millimetres and counts,
/// and the three lengths exactly as stated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnBars {
    /// The main bar diameter, whole mm.
    pub bar: u16,
    /// The tie diameter, whole mm.
    pub tie: u16,
    /// The bars on each B face (the smaller side), corners included.
    pub nb: u16,
    /// The bars on each H face (the larger side), corners included.
    pub nh: u16,
    /// The held positions on a B face; its length is the legs across a B face.
    pub held_b: Held,
    /// The held positions on an H face; its length is the legs across an H face.
    pub held_h: Held,
    /// The tie spacing in the middle zone, mm.
    pub s: Mm,
    /// The tie spacing in the end zones, mm; equal to `s` when there is no end zone.
    pub se: Mm,
    /// The length of each end zone, mm; 0 for one zone along the whole column.
    pub ze: Mm,
    /// The inner ties the engineer drew on picked bars, in place of the ties the legs make;
    /// absent for the ties of the legs (see the module documentation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ties: Option<OwnTies>,
}

/// The most bar groups one bar set the engineer states holds: two layers of two diameters each.
pub const MAX_GROUPS: usize = 4;
/// The most groups a bar set can carry inside the bar engine, where the bars of a face are put in as many layers as the
/// spacing rule makes room for ([`BarSet::layered`]); a set the engineer states never holds more than [`MAX_GROUPS`].
pub const ENGINE_GROUPS: usize = 12;
/// The most stirrups or side bars a metre may be written with: a typing slip, not a design limit.
pub const MAX_PER_METRE: u16 = 20;

/// One group of bars: `n` bars of `dia` mm in layer 1 or 2 (layer 1 is the outer one).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BarGroup {
    pub n: u16,
    pub dia: u16,
    pub layer: u8,
}

/// Up to [`MAX_GROUPS`] groups (inside the bar engine up to [`ENGINE_GROUPS`]), kept as a fixed array so a type stays `Copy`. Stored as a JSON
/// array of `[n, dia, layer]` triples. The groups are kept in one canonical order (layer, then
/// the larger diameter first, then the larger count first) and two groups of one layer and one
/// diameter are one group, so the same steel is always the same key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct BarSet {
    len: u8,
    groups: [BarGroup; ENGINE_GROUPS],
}

impl BarSet {
    /// The set of `groups`, put in the canonical order, equal (layer, dia) groups summed.
    /// Refuses more than [`MAX_GROUPS`] groups after summing.
    pub fn new(groups: &[BarGroup]) -> Result<Self, String> {
        Self::build(groups, MAX_GROUPS)
    }

    /// The set of `groups` as the bar engine holds the bars of a face once they stand in the layers the spacing rule gives
    /// them (more groups than an engineer states in one set: up to [`ENGINE_GROUPS`]); never stored.
    pub fn layered(groups: &[BarGroup]) -> Result<Self, String> {
        Self::build(groups, ENGINE_GROUPS)
    }

    fn build(groups: &[BarGroup], most: usize) -> Result<Self, String> {
        let mut merged: Vec<BarGroup> = Vec::with_capacity(groups.len());
        for group in groups {
            match merged
                .iter_mut()
                .find(|kept| kept.layer == group.layer && kept.dia == group.dia)
            {
                Some(kept) => kept.n = kept.n.saturating_add(group.n),
                None => merged.push(*group),
            }
        }
        if merged.len() > most {
            return Err(format!(
                "A bar set holds at most {most} groups, not {}.",
                merged.len()
            ));
        }
        merged.sort_by(|a, b| {
            a.layer
                .cmp(&b.layer)
                .then(b.dia.cmp(&a.dia))
                .then(b.n.cmp(&a.n))
        });
        let mut set = Self::default();
        for (slot, group) in set.groups.iter_mut().zip(&merged) {
            *slot = *group;
        }
        set.len = merged.len() as u8;
        Ok(set)
    }

    /// The groups, in the canonical order.
    pub fn groups(&self) -> &[BarGroup] {
        &self.groups[..usize::from(self.len)]
    }

    /// Whether the set holds no bar group.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// The bars of the set, every layer.
    pub fn total(&self) -> u32 {
        self.groups().iter().map(|group| u32::from(group.n)).sum()
    }

    /// `3Φ16 + 2Φ12`, a layer-2 group followed by ` (layer 2)`; `-` when empty.
    pub fn text(&self) -> String {
        if self.is_empty() {
            return "-".to_owned();
        }
        self.groups()
            .iter()
            .map(|group| {
                let bars = format!("{}{PHI}{}", group.n, group.dia);
                if group.layer == 1 {
                    bars
                } else {
                    format!("{bars} (layer {})", group.layer)
                }
            })
            .collect::<Vec<_>>()
            .join(" + ")
    }
}

impl Serialize for BarSet {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let triples: Vec<[u16; 3]> = self.groups[..usize::from(self.len)]
            .iter()
            .map(|group| [group.n, group.dia, u16::from(group.layer)])
            .collect();
        triples.serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for BarSet {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let triples = Vec::<[u16; 3]>::deserialize(deserializer)?;
        let mut groups = Vec::with_capacity(triples.len());
        for [n, dia, layer] in triples {
            let layer = u8::try_from(layer)
                .map_err(|_| serde::de::Error::custom(format!("the layer {layer} is not 1 or 2")))?;
            groups.push(BarGroup { n, dia, layer });
        }
        Self::new(&groups).map_err(serde::de::Error::custom)
    }
}

/// Where the top bars over the supports are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Places {
    Both,
    LeftRight,
    EndInterior,
}

/// Whether the support bars are written as the bars added to the top bars or as the total.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportHolds {
    Added,
    Total,
}

/// A spacing as the schedule writes it: a length in mm, or a count a metre.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Pitch {
    Mm(Mm),
    PerMetre(u16),
}

/// The side bars of a beam.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    PerFace { n: u16, dia: u16 },
    Total { n: u16, dia: u16 },
    /// Side bars at a pitch: `n` is the count written before the diameter (`2Φ14 كل 30 سم`),
    /// 0 when none is written (`Φ12 كل 30 سم`); kept as written, never read as per face or in all.
    Pitch { n: u16, dia: u16, pitch: Pitch },
}

/// The stirrups of a beam type: the diameter, the legs, and the end and middle spacings, and
/// the inner stirrups the engineer drew on the section.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Stirrups {
    pub dia: u16,
    pub legs: u16,
    pub end: Pitch,
    pub mid: Pitch,
    /// The inner stirrups drawn on picked bars ([`OwnStirrups`]); absent for the stirrups the
    /// legs make, so a beam without them is stored and compared as before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own: Option<OwnStirrups>,
}

/// The bars of one beam type as its schedule states them. Zone lengths, laps and cut-offs are
/// not stored: they come from the code at detailing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeamBars {
    /// The bottom bars that run the span, by layer.
    pub bottom: BarSet,
    /// The bottom bars that do not run the span.
    pub bottom_add: BarSet,
    /// The top bars that run the span.
    pub top: BarSet,
    /// The top bars over the supports, read per `places`.
    pub support: [BarSet; 2],
    pub places: Places,
    pub holds: SupportHolds,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<Side>,
    pub stirrups: Stirrups,
}

/// The bars of a type: a column's or a beam's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum TypeBars {
    Column(ColumnBars),
    Beam(BeamBars),
}

impl Places {
    /// The code the structural record stores.
    pub(crate) fn code(self) -> i16 {
        match self {
            Places::Both => 0,
            Places::LeftRight => 1,
            Places::EndInterior => 2,
        }
    }

    /// The choice a stored code names, if it names one.
    pub(crate) fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(Places::Both),
            1 => Some(Places::LeftRight),
            2 => Some(Places::EndInterior),
            _ => None,
        }
    }
}

impl SupportHolds {
    /// The code the structural record stores.
    pub(crate) fn code(self) -> i16 {
        match self {
            SupportHolds::Added => 0,
            SupportHolds::Total => 1,
        }
    }

    /// The choice a stored code names, if it names one.
    pub(crate) fn from_code(code: i16) -> Option<Self> {
        match code {
            0 => Some(SupportHolds::Added),
            1 => Some(SupportHolds::Total),
            _ => None,
        }
    }
}

impl Pitch {
    /// `150` for mm, `7/m` for a count a metre.
    pub fn text(self) -> String {
        match self {
            Pitch::Mm(spacing) => spacing.text(),
            Pitch::PerMetre(count) => format!("{count}/m"),
        }
    }

    /// The spacing in mm it gives (1000 / n for a count a metre), for comparing two pitches.
    pub fn spacing_mm(self) -> f64 {
        match self {
            Pitch::Mm(spacing) => spacing.get(),
            Pitch::PerMetre(count) => 1000.0 / f64::from(count),
        }
    }

    /// The pitch as a cell writes it after a bar: `@150`, or `7/m` with no `@`.
    fn at(self) -> String {
        match self {
            Pitch::Mm(_) => format!("@{}", self.text()),
            Pitch::PerMetre(_) => self.text(),
        }
    }
}

/// The words of one bar set in the problems and the typed form: what its bars are called
/// and the field the editor shows it under.
const BEAM_SETS: [(&str, &str); 5] = [
    ("bottom bars", "bottom"),
    ("added bottom bars", "bottom_add"),
    ("top bars", "top"),
    ("bars over support A", "support_a"),
    ("bars over support B", "support_b"),
];

/// Every sanity rule a typed diameter breaks, naming its bars and field.
fn diameter_problem(dia: u16, bars: &str, field: &str, problems: &mut Vec<String>) {
    let (low, high) = DIAMETER_RANGE_MM;
    if !(low..=high).contains(&dia) {
        problems.push(format!(
            "The diameter of the {bars} ({field}) must be a whole number of mm from {low} to {high}, not {dia}."
        ));
    }
}

/// Every sanity rule a pitch breaks: a spacing more than 0 and at most [`MAX_SPACING_MM`], or
/// a count a metre from 1 to [`MAX_PER_METRE`].
fn pitch_problem(pitch: Pitch, spacing: &str, per_metre: &str, field: &str, problems: &mut Vec<String>) {
    match pitch {
        Pitch::Mm(value) => {
            let mm = value.get();
            if !(mm.is_finite() && mm > 0.0 && mm <= MAX_SPACING_MM) {
                problems.push(format!(
                    "The {spacing} ({field}) must be more than 0 and at most {} mm, not {}.",
                    Mm(MAX_SPACING_MM).text(),
                    value.text()
                ));
            }
        }
        Pitch::PerMetre(count) => {
            if !(1..=MAX_PER_METRE).contains(&count) {
                problems.push(format!(
                    "The {per_metre} ({field}) must be from 1 to {MAX_PER_METRE}, not {count}."
                ));
            }
        }
    }
}

impl BeamBars {
    /// The five bar sets in the order of [`BEAM_SETS`].
    fn sets(&self) -> [BarSet; 5] {
        [self.bottom, self.bottom_add, self.top, self.support[0], self.support[1]]
    }

    /// Every sanity rule the bars break, each naming its set and its field; empty when they
    /// are good. Typing-slip bounds only, no design-code value.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        for (set, (bars, field)) in self.sets().iter().zip(BEAM_SETS) {
            for group in set.groups() {
                diameter_problem(group.dia, bars, field, &mut problems);
                if group.n == 0 {
                    problems.push(format!(
                        "A group of the {bars} ({field}) must hold at least 1 bar, not 0."
                    ));
                }
                if !(1..=2).contains(&group.layer) {
                    problems.push(format!(
                        "A group of the {bars} ({field}) must be in layer 1 or 2, not {}.",
                        group.layer
                    ));
                }
            }
            if set.total() > MAX_BARS {
                problems.push(format!(
                    "The {bars} ({field}) would be {} bars; at most {MAX_BARS}.",
                    set.total()
                ));
            }
        }
        if self.bottom.is_empty() {
            problems.push(
                "The bottom bars (bottom) are missing: a beam type has bottom bars.".to_owned(),
            );
        }
        if self.places == Places::Both && self.support[0] != self.support[1] {
            problems.push(format!(
                "Over both supports (places both) the two support sets must be one set: {} and {} differ.",
                self.support[0].text(),
                self.support[1].text()
            ));
        }
        if let Some(side) = self.side {
            let (n, dia, lowest) = match side {
                Side::PerFace { n, dia } | Side::Total { n, dia } => (n, dia, 1),
                Side::Pitch { n, dia, .. } => (n, dia, 0),
            };
            if !(lowest..=MAX_BARS).contains(&u32::from(n)) {
                problems.push(format!(
                    "The side bars (side) must be from {lowest} to {MAX_BARS}, not {n}."
                ));
            }
            diameter_problem(dia, "side bars", "side", &mut problems);
            if let Side::Pitch { pitch, .. } = side {
                pitch_problem(pitch, "side bar spacing", "side bars a metre", "side", &mut problems);
            }
        }
        let stirrups = self.stirrups;
        diameter_problem(stirrups.dia, "stirrups", "stirrups", &mut problems);
        // With own stirrups the legs are the legs they make (a single leg makes an odd count),
        // not an even number.
        match stirrups.own {
            Some(own) if own.is_empty() => problems.push(
                "The own stirrups (own) hold no stirrup: leave them out for none.".to_owned(),
            ),
            Some(own) if stirrups.legs != own.legs() => problems.push(format!(
                "The stirrup legs (legs) are {} but the own stirrups make {} (2 for the outer stirrup, 1 for each single, 2 for each rectangle).",
                stirrups.legs,
                own.legs()
            )),
            Some(own) => {
                let bottom: u32 = self
                    .bottom
                    .groups()
                    .iter()
                    .filter(|group| group.layer == 1)
                    .map(|group| u32::from(group.n))
                    .sum();
                problems.extend(own.problems(u16::try_from(bottom).unwrap_or(u16::MAX)));
            }
            None => {
                if stirrups.legs % 2 != 0 || !(2..=MAX_BARS).contains(&u32::from(stirrups.legs)) {
                    problems.push(format!(
                        "The stirrup legs (legs) must be an even number from 2 to {MAX_BARS}, not {}.",
                        stirrups.legs
                    ));
                }
            }
        }
        pitch_problem(
            stirrups.end,
            "stirrup end spacing",
            "stirrups a metre at the ends",
            "end",
            &mut problems,
        );
        pitch_problem(
            stirrups.mid,
            "stirrup middle spacing",
            "stirrups a metre in the middle",
            "mid",
            &mut problems,
        );
        problems
    }

    /// The first sanity rule the bars break, as an error.
    pub fn validate(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some(problem) => Err(problem),
            None => Ok(()),
        }
    }

    /// The bars as the schedule and the palette write them: Bottom, Top, Over supports, Side
    /// and Stirrups.
    pub fn cells(&self) -> [String; 5] {
        let bottom = if self.bottom_add.is_empty() {
            self.bottom.text()
        } else {
            format!("{}, add {}", self.bottom.text(), self.bottom_add.text())
        };
        let [first, second] = self.support;
        let supports = if first.is_empty() && second.is_empty() {
            "-".to_owned()
        } else {
            let sets = match self.places {
                Places::Both => first.text(),
                Places::LeftRight => format!("left {}, right {}", first.text(), second.text()),
                Places::EndInterior => format!("end {}, interior {}", first.text(), second.text()),
            };
            let holds = match self.holds {
                SupportHolds::Added => "added",
                SupportHolds::Total => "total",
            };
            format!("{sets} ({holds})")
        };
        let side = match self.side {
            None => "-".to_owned(),
            Some(Side::PerFace { n, dia }) => format!("{n}{PHI}{dia} each face"),
            Some(Side::Total { n, dia }) => format!("{n}{PHI}{dia} in all"),
            Some(Side::Pitch { n, dia, pitch }) => {
                let count = if n == 0 { String::new() } else { n.to_string() };
                format!("{count}{PHI}{dia} {}", pitch.at())
            }
        };
        let stirrups = self.stirrups;
        let mut words = if stirrups.end == stirrups.mid {
            format!("{PHI}{} {}, {} legs", stirrups.dia, stirrups.end.at(), stirrups.legs)
        } else {
            format!(
                "{PHI}{} {} at the ends, {} in the middle, {} legs",
                stirrups.dia,
                stirrups.end.at(),
                stirrups.mid.at(),
                stirrups.legs
            )
        };
        // The inner stirrups drawn on the section are part of what the type says.
        if let Some(own) = stirrups.own {
            words = format!("{words} ({})", own.text());
        }
        let stirrups = words;
        [bottom, self.top.text(), supports, side, stirrups]
    }
}

impl TypeBars {
    /// A column's bars; `None` for a beam's.
    pub fn column(self) -> Option<ColumnBars> {
        match self {
            TypeBars::Column(bars) => Some(bars),
            TypeBars::Beam(_) => None,
        }
    }

    /// A beam's bars; `None` for a column's.
    pub fn beam(self) -> Option<BeamBars> {
        match self {
            TypeBars::Beam(bars) => Some(bars),
            TypeBars::Column(_) => None,
        }
    }

    /// The first sanity rule the bars break, as an error.
    pub fn validate(&self) -> Result<(), String> {
        match self {
            TypeBars::Column(bars) => bars.validate(),
            TypeBars::Beam(bars) => bars.validate(),
        }
    }
}

impl ColumnBars {
    /// The number of main bars in the section: `2 * (nb + nh) - 4`.
    pub fn total_bars(&self) -> u32 {
        (2 * (u32::from(self.nb) + u32::from(self.nh))).saturating_sub(4)
    }

    /// The legs across a B face and across an H face: the lengths of the held lists. In the
    /// kit's crossed names these are `LegsH` and `LegsB`.
    pub fn legs(&self) -> (u16, u16) {
        (self.held_b.len(), self.held_h.len())
    }

    /// The bar of ring number `index` as its column (0 to `nb - 1`, along B) and row (0 to
    /// `nh - 1`, along H) on the bar grid; `None` past the last bar or with fewer than 2 bars a
    /// face.
    pub fn ring_cell(&self, index: u16) -> Option<(u16, u16)> {
        if self.nb < 2 || self.nh < 2 || u32::from(index) >= self.total_bars() {
            return None;
        }
        let (b, h, i) = (u32::from(self.nb - 1), u32::from(self.nh - 1), u32::from(index));
        let (column, row) = if i < b {
            (i, 0)
        } else if i < b + h {
            (b, i - b)
        } else if i < 2 * b + h {
            (b - (i - b - h), h)
        } else {
            (0, h - (i - 2 * b - h))
        };
        Some((column as u16, row as u16))
    }

    /// The ring number of the bar at `column` and `row`; `None` for a point of the grid inside
    /// the section or past it.
    pub fn ring_index(&self, column: u16, row: u16) -> Option<u16> {
        if self.nb < 2 || self.nh < 2 || column >= self.nb || row >= self.nh {
            return None;
        }
        let (b, h) = (u32::from(self.nb - 1), u32::from(self.nh - 1));
        let (c, r) = (u32::from(column), u32::from(row));
        let index = if r == 0 {
            c
        } else if c == b {
            b + r
        } else if r == h {
            b + h + (b - c)
        } else if c == 0 {
            2 * b + h + (h - r)
        } else {
            return None;
        };
        u16::try_from(index).ok()
    }

    /// The tie the cells `cells` (column, row) make, when every one is a bar of the ring.
    fn tie_of_cells(&self, cells: &[(u16, u16)]) -> Option<OwnTie> {
        let bars = cells
            .iter()
            .map(|&(column, row)| self.ring_index(column, row))
            .collect::<Option<Vec<u16>>>()?;
        OwnTie::new(&bars).ok()
    }

    /// The inner ties the legs make (`held_b` and `held_h`, [`inner_ties`]), as ring ties in
    /// their stored order: a closed tie across the B faces holds the same two positions on both
    /// B faces, a cross tie one position on each.
    pub fn legs_ties(&self) -> Vec<OwnTie> {
        if self.nb < 2 || self.nh < 2 {
            return Vec::new();
        }
        let (b, h) = (self.nb - 1, self.nh - 1);
        let mut ties = Vec::new();
        let across_b = self.ties_b();
        for (p, q) in across_b.closed {
            ties.extend(self.tie_of_cells(&[(p, 0), (q, 0), (p, h), (q, h)]));
        }
        if let Some(p) = across_b.cross {
            ties.extend(self.tie_of_cells(&[(p, 0), (p, h)]));
        }
        let across_h = self.ties_h();
        for (p, q) in across_h.closed {
            ties.extend(self.tie_of_cells(&[(0, p), (0, q), (b, p), (b, q)]));
        }
        if let Some(p) = across_h.cross {
            ties.extend(self.tie_of_cells(&[(0, p), (b, p)]));
        }
        ties.sort_unstable();
        ties.dedup();
        ties
    }

    /// The inner ties the section has: its own ties, else the ties of its legs.
    pub fn inner_tie_list(&self) -> Vec<OwnTie> {
        match &self.ties {
            Some(own) => own.ties().to_vec(),
            None => self.legs_ties(),
        }
    }

    /// The held lists own ties make: on each face the corners and every bar a tie holds.
    pub fn held_of(&self, own: &OwnTies) -> (Held, Held) {
        if self.nb < 2 || self.nh < 2 {
            return (Held::default(), Held::default());
        }
        let (b, h) = (self.nb - 1, self.nh - 1);
        let (mut columns, mut rows) = (vec![0, b], vec![0, h]);
        for tie in own.ties() {
            for &bar in tie.bars() {
                if let Some((column, row)) = self.ring_cell(u16::from(bar)) {
                    if row == 0 || row == h {
                        columns.push(column);
                    }
                    if column == 0 || column == b {
                        rows.push(row);
                    }
                }
            }
        }
        for list in [&mut columns, &mut rows] {
            list.sort_unstable();
            list.dedup();
        }
        (
            Held::from_positions(&columns).unwrap_or_default(),
            Held::from_positions(&rows).unwrap_or_default(),
        )
    }

    /// The shape of a tie in words: a cap (2 bars), a triangle, a rectangle (4 bars on two
    /// columns and two rows of the grid), a diamond (4 other bars) or a pentagon.
    pub fn tie_word(&self, tie: &OwnTie) -> &'static str {
        match tie.bars().len() {
            2 => "cap",
            3 => "triangle",
            5 => "pentagon",
            _ => {
                let cells: Vec<(u16, u16)> = tie
                    .bars()
                    .iter()
                    .filter_map(|&bar| self.ring_cell(u16::from(bar)))
                    .collect();
                let mut columns: Vec<u16> = cells.iter().map(|cell| cell.0).collect();
                let mut rows: Vec<u16> = cells.iter().map(|cell| cell.1).collect();
                columns.sort_unstable();
                columns.dedup();
                rows.sort_unstable();
                rows.dedup();
                if columns.len() == 2 && rows.len() == 2 {
                    "rectangle"
                } else {
                    "diamond"
                }
            }
        }
    }

    /// The own ties counted by shape: `2 rectangles, 1 diamond`.
    fn own_words(&self, own: &OwnTies) -> String {
        let mut parts = Vec::new();
        for word in ["cap", "triangle", "rectangle", "diamond", "pentagon"] {
            let count = own
                .ties()
                .iter()
                .filter(|tie| self.tie_word(tie) == word)
                .count();
            if count > 0 {
                parts.push(format!("{count} {word}{}", if count == 1 { "" } else { "s" }));
            }
        }
        if parts.is_empty() {
            "none".to_owned()
        } else {
            parts.join(", ")
        }
    }

    /// The inner ties across the B faces (from `held_b`) and across the H faces.
    pub fn ties_b(&self) -> InnerTies {
        inner_ties(&self.held_b.positions())
    }

    /// The inner ties across the H faces (from `held_h`).
    pub fn ties_h(&self) -> InnerTies {
        inner_ties(&self.held_h.positions())
    }

    /// The reinforcement in one line, as the palette and the command line show it:
    /// `12 Φ16 (3 on B, 5 on H), ties Φ8 @150, @100 over 600 at the ends, legs 2 x 2`
    /// (mm; the end zone part only when there is an end zone; legs across a B face then an H
    /// face, with their held positions when they are not the even spread).
    pub fn describe(&self) -> String {
        let mut text = format!(
            "{} {PHI}{} ({} on B, {} on H), ties {PHI}{} @{}",
            self.total_bars(),
            self.bar,
            self.nb,
            self.nh,
            self.tie,
            self.s.text()
        );
        if self.ze.get() > 0.0 {
            text.push_str(&format!(", @{} over {} at the ends", self.se.text(), self.ze.text()));
        }
        let shown = |held: Held, n: u16| {
            if Held::even(n, held.len()) == Some(held) {
                held.len().to_string()
            } else {
                format!("{} [{}]", held.len(), held.text())
            }
        };
        match &self.ties {
            Some(own) => text.push_str(&format!(", own ties: {}", self.own_words(own))),
            None => text.push_str(&format!(
                ", legs {} x {}",
                shown(self.held_b, self.nb),
                shown(self.held_h, self.nh)
            )),
        }
        text
    }

    /// What the faces hold and the inner ties they make, in words for the command line; with
    /// own ties, each tie with its shape and bars.
    pub fn tie_lines(&self) -> Vec<String> {
        if let Some(own) = &self.ties {
            let mut lines = vec![format!(
                "Own ties, bars numbered 0 to {} round the section from a corner, along a B face first:",
                self.total_bars().saturating_sub(1)
            )];
            if own.ties().is_empty() {
                lines.push("no inner tie, the perimeter tie only.".to_owned());
            }
            for (number, tie) in own.ties().iter().enumerate() {
                lines.push(format!(
                    "tie {}: {} on bars {}.",
                    number + 1,
                    self.tie_word(tie),
                    tie.bars()
                        .iter()
                        .map(u8::to_string)
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            return lines;
        }
        let describe = |name: &str, n: u16, held: Held| {
            let ties = inner_ties(&held.positions());
            let mut parts: Vec<String> = ties
                .closed
                .iter()
                .map(|(low, high)| format!("closed tie on {low} and {high}"))
                .collect();
            if let Some(cross) = ties.cross {
                parts.push(format!("cross tie on {cross}"));
            }
            format!(
                "{name} face, {n} bars (0 to {}): {} legs held at {}{}.",
                n.saturating_sub(1),
                held.len(),
                held.text(),
                if parts.is_empty() {
                    String::new()
                } else {
                    format!("; {}", parts.join(", "))
                }
            )
        };
        vec![
            describe("B", self.nb, self.held_b),
            describe("H", self.nh, self.held_h),
        ]
    }

    /// Every sanity rule the bars break, each naming its field; empty when they are good.
    pub fn problems(&self) -> Vec<String> {
        let mut problems = Vec::new();
        let (low, high) = DIAMETER_RANGE_MM;
        for (field, what, value) in [
            ("bar", "main bar diameter", self.bar),
            ("tie", "tie diameter", self.tie),
        ] {
            if !(low..=high).contains(&value) {
                problems.push(format!(
                    "The {what} ({field}) must be a whole number of mm from {low} to {high}, not {value}."
                ));
            }
        }
        for (field, what, value) in [
            ("nb", "bars on each B face", self.nb),
            ("nh", "bars on each H face", self.nh),
        ] {
            if value < 2 {
                problems.push(format!("The {what} ({field}) must be at least 2, not {value}."));
            }
        }
        if self.nb >= 2 && self.nh >= 2 && self.total_bars() > MAX_BARS {
            problems.push(format!(
                "The section would hold {} bars (2 x (nb + nh) - 4); at most {MAX_BARS}.",
                self.total_bars()
            ));
        }
        for (field, what, held, n) in [
            ("held_b", "B", self.held_b, self.nb),
            ("held_h", "H", self.held_h, self.nh),
        ] {
            if n < 2 {
                continue;
            }
            let positions = held.positions();
            let legs = positions.len();
            if legs < 2 || legs > usize::from(n) {
                problems.push(format!(
                    "The legs across a {what} face ({field}) must be from 2 to {n} (the bars on the face), not {legs}."
                ));
            } else if positions.first() != Some(&0) || positions.last() != Some(&(n - 1)) {
                problems.push(format!(
                    "The held positions on a {what} face ({field}, {}) must start at 0 and end at {} (the corners, which the perimeter tie holds).",
                    held.text(),
                    n - 1
                ));
            }
        }
        if let (Some(own), true) = (
            &self.ties,
            self.nb >= 2 && self.nh >= 2 && self.total_bars() <= MAX_BARS,
        ) {
            let total = self.total_bars();
            let (b, h) = (self.nb - 1, self.nh - 1);
            let mut good = true;
            for (number, tie) in own.ties().iter().enumerate() {
                let name = format!("own tie {} ({})", number + 1, tie.text());
                if let Some(bar) = tie.bars().iter().find(|&&bar| u32::from(bar) >= total) {
                    problems.push(format!(
                        "The {name} names bar {bar}; the bars are numbered 0 to {}.",
                        total - 1
                    ));
                    good = false;
                    continue;
                }
                let cells: Vec<(u16, u16)> = tie
                    .bars()
                    .iter()
                    .filter_map(|&bar| self.ring_cell(u16::from(bar)))
                    .collect();
                let along = |test: &dyn Fn(&(u16, u16)) -> bool| cells.iter().all(test);
                if along(&|cell| cell.1 == 0)
                    || along(&|cell| cell.1 == h)
                    || along(&|cell| cell.0 == 0)
                    || along(&|cell| cell.0 == b)
                {
                    problems.push(format!(
                        "The {name} lies along one face: a tie crosses the section."
                    ));
                    good = false;
                } else if cells.len() == 4
                    && [(0, 0), (b, 0), (b, h), (0, h)]
                        .iter()
                        .all(|corner| cells.contains(corner))
                {
                    problems.push(format!(
                        "The {name} is the perimeter tie, which every column has already."
                    ));
                    good = false;
                }
            }
            if good {
                let (held_b, held_h) = self.held_of(own);
                if (held_b, held_h) != (self.held_b, self.held_h) {
                    problems.push(format!(
                        "The held positions ({} on B, {} on H) are not the bars the own ties hold ({} on B, {} on H).",
                        self.held_b.text(),
                        self.held_h.text(),
                        held_b.text(),
                        held_h.text()
                    ));
                } else if self.legs_ties() == own.ties() {
                    problems.push(
                        "The own ties are the ties the legs make: they are stored as the legs, with no own ties."
                            .to_owned(),
                    );
                }
            }
        }
        for (field, what, value, most) in [
            ("s", "tie spacing in the middle zone", self.s, MAX_SPACING_MM),
            ("se", "tie spacing in the end zones", self.se, MAX_SPACING_MM),
        ] {
            let value = value.get();
            if !(value.is_finite() && value > 0.0 && value <= most) {
                problems.push(format!(
                    "The {what} ({field}) must be more than 0 and at most {} mm, not {}.",
                    Mm(most).text(),
                    Mm(value).text()
                ));
            }
        }
        let (s, se, ze) = (self.s.get(), self.se.get(), self.ze.get());
        if !(ze.is_finite() && (0.0..=MAX_END_ZONE_MM).contains(&ze)) {
            problems.push(format!(
                "The end zone length (ze) must be from 0 to {} mm, not {}.",
                Mm(MAX_END_ZONE_MM).text(),
                Mm(ze).text()
            ));
        }
        if se.is_finite() && s.is_finite() && se > s {
            problems.push(format!(
                "The end-zone spacing (se, {} mm) must not be more than the middle spacing (s, {} mm).",
                self.se.text(),
                self.s.text()
            ));
        }
        if ze == 0.0 && se != s && se.is_finite() && s.is_finite() {
            problems.push(format!(
                "The end spacing ({} mm) differs from the middle spacing ({} mm) but there is no end length: give the end zone length (ze), or the same spacing for both.",
                self.se.text(),
                self.s.text()
            ));
        }
        problems
    }

    /// The first sanity rule the bars break, as an error.
    pub fn validate(&self) -> Result<(), String> {
        match self.problems().into_iter().next() {
            Some(problem) => Err(problem),
            None => Ok(()),
        }
    }
}

/// The bars as the plugin sends them: every number as the engineer typed it, any of them
/// possibly missing, so a missing or fractional value is refused naming the field and not
/// as a malformed request. [`BarsInput::of`] gives the typed form of stored bars, which the
/// command shows as the defaults of its prompts.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BarsInput {
    #[serde(default)]
    pub bar: Option<f64>,
    #[serde(default)]
    pub tie: Option<f64>,
    #[serde(default)]
    pub nb: Option<f64>,
    #[serde(default)]
    pub nh: Option<f64>,
    /// The legs across a B face; the held positions are then the even spread, unless
    /// `held_b` is given too.
    #[serde(default)]
    pub legs_b: Option<f64>,
    #[serde(default)]
    pub legs_h: Option<f64>,
    /// The held positions across a B face as typed (`0,2,4`); they set the legs.
    #[serde(default)]
    pub held_b: Option<String>,
    #[serde(default)]
    pub held_h: Option<String>,
    /// The spacing as typed: `5/m` (5 ties a metre: end and middle 1000/5 mm, no end zone),
    /// `end/mid/length` in mm, or one number in mm for end and middle with no end zone.
    #[serde(default)]
    pub spacing: Option<String>,
    /// The own ties as typed ([`OwnTies::text`], `0-4-9-13; 2-11`); absent for the ties of
    /// the legs. With them the legs and held positions are not read: the ties set them.
    #[serde(default)]
    pub ties: Option<String>,
}

/// A length typed back so that it reads as the same number: the short text when that is
/// exact, else every digit the number has.
fn exact_text(value: Mm) -> String {
    let short = value.text();
    if short.parse::<f64>().ok() == Some(value.get()) {
        short
    } else {
        format!("{}", value.get())
    }
}

/// A spacing as the rate it came from (`6/m` for 166.666... mm) when `1000 / n` is exactly the
/// spacing for a short `n`.
fn per_metre_text(spacing: Mm) -> Option<String> {
    let rate = Mm((1000.0 / spacing.get() * 1000.0).round() / 1000.0);
    (rate.get() > 0.0 && 1000.0 / rate.get() == spacing.get()).then(|| format!("{}/m", rate.text()))
}

/// A typed number made whole: missing, fractional or outside 0 to 32767 is a sentence naming
/// the field, pushed to `problems`, and 0 stands in for it.
fn whole(value: Option<f64>, field: &str, what: &str, problems: &mut Vec<String>) -> u16 {
    match value {
        None => {
            problems.push(format!("The {what} ({field}) is missing."));
            0
        }
        Some(number)
            if number.is_finite()
                && number.fract() == 0.0
                && (0.0..=f64::from(i16::MAX)).contains(&number) =>
        {
            number as u16
        }
        Some(number) => {
            problems.push(format!(
                "The {what} ({field}) must be a whole number from 0 to {}, not {number}.",
                i16::MAX
            ));
            0
        }
    }
}

/// The count of a count-a-metre text (`5` of `5/m`), when the text is one.
fn per_metre_count(text: &str) -> Option<&str> {
    text.strip_suffix("/m").or_else(|| text.strip_suffix("/M"))
}

/// A beam pitch as typed: one number in mm (`150`), or a whole count a metre (`7/m`).
fn parse_pitch(text: &str) -> Result<Pitch, String> {
    let trimmed = text.trim();
    let refused =
        || format!("\"{trimmed}\" is not a spacing: write one number in mm like 150, or a count a metre like 7/m.");
    let number = |word: &str| word.trim().parse::<f64>().ok().filter(|value| value.is_finite());
    match per_metre_count(trimmed) {
        Some(count) => match number(count) {
            Some(count) if count.fract() == 0.0 && (0.0..=f64::from(u16::MAX)).contains(&count) => {
                Ok(Pitch::PerMetre(count as u16))
            }
            _ => Err(refused()),
        },
        None => number(trimmed).map(|mm| Pitch::Mm(Mm(mm))).ok_or_else(refused),
    }
}

/// The spacing text read: the end spacing, the middle spacing and the end length, in mm.
fn parse_spacing(text: &str) -> Result<(f64, f64, f64), String> {
    let text = text.trim();
    let number = |word: &str| -> Result<f64, String> {
        word.trim()
            .parse::<f64>()
            .ok()
            .filter(|value| value.is_finite())
            .ok_or_else(|| {
                format!("\"{}\" is not a number: write the spacing like 5/m, 150 or 100/150/600.", word.trim())
            })
    };
    if let Some(per_metre) = per_metre_count(text) {
        let count = number(per_metre)?;
        if count <= 0.0 {
            return Err(format!("The ties per metre must be more than 0, not {count}."));
        }
        let spacing = 1000.0 / count;
        return Ok((spacing, spacing, 0.0));
    }
    let words: Vec<&str> = text.split('/').collect();
    match words.as_slice() {
        [one] => {
            let spacing = number(one)?;
            Ok((spacing, spacing, 0.0))
        }
        [end, mid, length] => Ok((number(end)?, number(mid)?, number(length)?)),
        _ => Err(format!(
            "\"{text}\" is not a spacing: write 5/m, one number in mm, or end/mid/length in mm like 100/150/600."
        )),
    }
}

impl BarsInput {
    /// The bars as the engineer types them: the counts and diameters, the legs, the held
    /// positions (`0,2,4`) and the spacing, `150` when there is no end zone, else
    /// `end/mid/length` in mm. [`BarsInput::check`] of it gives the same bars back.
    pub fn of(bars: &ColumnBars) -> Self {
        Self {
            bar: Some(f64::from(bars.bar)),
            tie: Some(f64::from(bars.tie)),
            nb: Some(f64::from(bars.nb)),
            nh: Some(f64::from(bars.nh)),
            legs_b: Some(f64::from(bars.held_b.len())),
            legs_h: Some(f64::from(bars.held_h.len())),
            held_b: Some(bars.held_b.text()),
            held_h: Some(bars.held_h.text()),
            spacing: Some(if bars.ze.get() > 0.0 {
                format!(
                    "{}/{}/{}",
                    exact_text(bars.se),
                    exact_text(bars.s),
                    exact_text(bars.ze)
                )
            } else if exact_text(bars.s) == bars.s.text() {
                bars.s.text()
            } else {
                per_metre_text(bars.s).unwrap_or_else(|| exact_text(bars.s))
            }),
            ties: bars.ties.map(|own| own.text()),
        }
    }

    /// The bars with their numbers made whole and every sanity rule applied, or every
    /// reason they are refused (a field that is missing or not whole, then each rule).
    pub fn check(&self) -> Result<ColumnBars, Vec<String>> {
        let mut problems = Vec::new();
        let bar = whole(self.bar, "bar", "main bar diameter", &mut problems);
        let tie = whole(self.tie, "tie", "tie diameter", &mut problems);
        let nb = whole(self.nb, "nb", "bars on each B face", &mut problems);
        let nh = whole(self.nh, "nh", "bars on each H face", &mut problems);
        let legs_b = self
            .legs_b
            .map(|value| whole(Some(value), "legs_b", "legs across a B face", &mut problems));
        let legs_h = self
            .legs_h
            .map(|value| whole(Some(value), "legs_h", "legs across an H face", &mut problems));
        let mut held = |text: &Option<String>, legs: Option<u16>, n: u16, field: &str, face: &str| -> Held {
            let from_text = match text {
                Some(text) => match Held::parse(text) {
                    Ok(held) => Some(held),
                    Err(reason) => {
                        problems.push(format!("The held positions on a {face} face ({field}): {reason}"));
                        return Held::default();
                    }
                },
                None => None,
            };
            match (from_text, legs) {
                (Some(held), Some(legs)) if held.len() != legs => {
                    problems.push(format!(
                        "The legs across a {face} face ({legs}) differ from the {} held positions ({}).",
                        held.len(),
                        held.text()
                    ));
                    held
                }
                (Some(held), _) => held,
                (None, Some(legs)) => Held::even(n, legs).unwrap_or_else(|| {
                    if n >= 2 {
                        problems.push(format!(
                            "The legs across a {face} face must be from 2 to {n} (the bars on the face), not {legs}."
                        ));
                    }
                    Held::default()
                }),
                (None, None) => {
                    problems.push(format!(
                        "The legs across a {face} face ({}) are missing.",
                        field.replace("held", "legs")
                    ));
                    Held::default()
                }
            }
        };
        let (held_b, held_h) = if self.ties.is_some() {
            (Held::default(), Held::default())
        } else {
            (
                held(&self.held_b, legs_b, nb, "held_b", "B"),
                held(&self.held_h, legs_h, nh, "held_h", "H"),
            )
        };
        let own = match &self.ties {
            Some(text) => match OwnTies::parse(text) {
                Ok(own) => Some(own),
                Err(reason) => {
                    problems.push(format!("The own ties (ties): {reason}."));
                    None
                }
            },
            None => None,
        };
        let (se, s, ze) = match &self.spacing {
            None => {
                problems.push("The tie spacing (spacing) is missing.".to_owned());
                (0.0, 0.0, 0.0)
            }
            Some(text) => parse_spacing(text).unwrap_or_else(|reason| {
                problems.push(reason);
                (0.0, 0.0, 0.0)
            }),
        };
        if !problems.is_empty() {
            return Err(problems);
        }
        let mut bars = ColumnBars {
            bar,
            tie,
            nb,
            nh,
            held_b,
            held_h,
            s: Mm(s),
            se: Mm(se),
            ze: Mm(ze),
            ties: None,
        };
        // Own ties set the held lists; ties that are the legs' own are stored as the legs.
        if let Some(own) = own {
            (bars.held_b, bars.held_h) = bars.held_of(&own);
            if bars.legs_ties() != own.ties() {
                bars.ties = Some(own);
            }
        }
        let problems = bars.problems();
        if problems.is_empty() {
            Ok(bars)
        } else {
            Err(problems)
        }
    }
}

/// The bars of a beam type as the hand editor and the schedule reader send them: every number
/// as typed, any of them possibly missing, so a missing or fractional value is refused naming
/// the field and not as a malformed request. A member not stated is absent from the JSON, never
/// null. [`BeamInput::of`] gives the typed form of stored bars.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BeamInput {
    /// The bottom bars that run the span, `[n, dia, layer]` per group.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom: Option<Vec<[f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bottom_add: Option<Vec<[f64; 3]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub top: Option<Vec<[f64; 3]>>,
    /// The bars over support A and over support B.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub support: Option<[Vec<[f64; 3]>; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub places: Option<Places>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub holds: Option<SupportHolds>,
    /// "none", "per_face", "total" or "pitch".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<String>,
    /// The side count: required for per_face and total; for pitch, the count written before
    /// the diameter, absent when none is written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_n: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_dia: Option<f64>,
    /// As a stirrup pitch: `300` (mm) or `4/m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side_pitch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stirrup_dia: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legs: Option<f64>,
    /// `150` (mm) or `7/m`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end: Option<String>,
    /// The middle spacing; absent is the end spacing (one zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mid: Option<String>,
    /// The beam's own inner stirrups as typed ([`OwnStirrups::text`]): `S<k>` one leg at bottom
    /// layer-1 bar `k`, `R<i>-<j>` a closed stirrup with legs at bars `i` and `j`, apart by a
    /// space, `;` or `,`, like `R1-4 S2`. With them `legs` may be left out: it is
    /// `2 + singles + 2 * rectangles`. Absent or blank is no inner stirrup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub own_stirrups: Option<String>,
}

/// A pitch typed back so that it reads as the same pitch.
fn pitch_input(pitch: Pitch) -> String {
    match pitch {
        Pitch::Mm(spacing) => exact_text(spacing),
        Pitch::PerMetre(_) => pitch.text(),
    }
}

impl BeamInput {
    /// The typed form of stored bars; [`BeamInput::check`] of it gives the same bars back.
    pub fn of(bars: &BeamBars) -> Self {
        let groups = |set: &BarSet| -> Vec<[f64; 3]> {
            set.groups()
                .iter()
                .map(|group| [f64::from(group.n), f64::from(group.dia), f64::from(group.layer)])
                .collect()
        };
        let (side, side_n, side_dia, side_pitch) = match bars.side {
            None => ("none", None, None, None),
            Some(Side::PerFace { n, dia }) => ("per_face", Some(n), Some(dia), None),
            Some(Side::Total { n, dia }) => ("total", Some(n), Some(dia), None),
            Some(Side::Pitch { n, dia, pitch }) => {
                ("pitch", (n > 0).then_some(n), Some(dia), Some(pitch_input(pitch)))
            }
        };
        Self {
            bottom: Some(groups(&bars.bottom)),
            bottom_add: Some(groups(&bars.bottom_add)),
            top: Some(groups(&bars.top)),
            support: Some([groups(&bars.support[0]), groups(&bars.support[1])]),
            places: Some(bars.places),
            holds: Some(bars.holds),
            side: Some(side.to_owned()),
            side_n: side_n.map(f64::from),
            side_dia: side_dia.map(f64::from),
            side_pitch,
            stirrup_dia: Some(f64::from(bars.stirrups.dia)),
            legs: Some(f64::from(bars.stirrups.legs)),
            end: Some(pitch_input(bars.stirrups.end)),
            mid: Some(pitch_input(bars.stirrups.mid)),
            own_stirrups: bars.stirrups.own.map(|own| own.text()),
        }
    }

    /// The bars with every number made whole and every rule of [`BeamBars::problems`]
    /// applied, or every reason they are refused (a field that is missing or not whole, a set
    /// of too many groups, then each rule). With own stirrups typed in `own_stirrups`, `legs`
    /// is filled from them if left out and must equal what they make if typed; the checked
    /// stirrups carry them ([`Stirrups::own`]).
    pub fn check(&self) -> Result<BeamBars, Vec<String>> {
        let mut problems = Vec::new();
        let set = |groups: Option<&Vec<[f64; 3]>>, (bars, field): (&str, &str), problems: &mut Vec<String>| {
            let mut read = Vec::new();
            for &[n, dia, layer] in groups.into_iter().flatten() {
                let n = whole(Some(n), field, &format!("count of a group of the {bars}"), problems);
                let dia = whole(Some(dia), field, &format!("diameter of a group of the {bars}"), problems);
                let layer = whole(Some(layer), field, &format!("layer of a group of the {bars}"), problems);
                match u8::try_from(layer) {
                    Ok(layer) => read.push(BarGroup { n, dia, layer }),
                    Err(_) => problems.push(format!(
                        "A group of the {bars} ({field}) must be in layer 1 or 2, not {layer}."
                    )),
                }
            }
            BarSet::new(&read).unwrap_or_else(|reason| {
                problems.push(reason);
                BarSet::default()
            })
        };
        if self.bottom.is_none() {
            problems.push("The bottom bars (bottom) are missing.".to_owned());
        }
        let bottom = set(self.bottom.as_ref(), BEAM_SETS[0], &mut problems);
        let bottom_add = set(self.bottom_add.as_ref(), BEAM_SETS[1], &mut problems);
        let top = set(self.top.as_ref(), BEAM_SETS[2], &mut problems);
        let [support_a, support_b] = self.support.as_ref().map_or([None, None], |[a, b]| [Some(a), Some(b)]);
        let support = [
            set(support_a, BEAM_SETS[3], &mut problems),
            set(support_b, BEAM_SETS[4], &mut problems),
        ];
        // The two support sets empty: no bar is stored under what they mean, so one meaning
        // is kept and the same steel stays the same type.
        let (places, holds) = if support.iter().all(BarSet::is_empty) {
            (Places::Both, SupportHolds::Added)
        } else {
            if self.places.is_none() {
                problems.push("What the two support sets mean (places) is not answered.".to_owned());
            }
            if self.holds.is_none() {
                problems.push(
                    "Whether the support bars are added or the total (holds) is not answered.".to_owned(),
                );
            }
            (
                self.places.unwrap_or(Places::Both),
                self.holds.unwrap_or(SupportHolds::Added),
            )
        };
        let parsed = |text: &str, problems: &mut Vec<String>| {
            parse_pitch(text).unwrap_or_else(|reason| {
                problems.push(reason);
                Pitch::Mm(Mm(0.0))
            })
        };
        let given = |text: Option<&String>, missing: &str, problems: &mut Vec<String>| match text {
            Some(text) => parsed(text, problems),
            None => {
                problems.push(missing.to_owned());
                Pitch::Mm(Mm(0.0))
            }
        };
        let side = match self.side.as_deref().map(str::trim) {
            None | Some("none") => None,
            Some(word @ ("per_face" | "total")) => {
                let n = whole(self.side_n, "side_n", "side bar count", &mut problems);
                let dia = whole(self.side_dia, "side_dia", "side bar diameter", &mut problems);
                Some(if word == "per_face" {
                    Side::PerFace { n, dia }
                } else {
                    Side::Total { n, dia }
                })
            }
            Some("pitch") => {
                let n = match self.side_n {
                    Some(n) => whole(Some(n), "side_n", "side bar count", &mut problems),
                    None => 0,
                };
                let dia = whole(self.side_dia, "side_dia", "side bar diameter", &mut problems);
                let pitch = given(
                    self.side_pitch.as_ref(),
                    "The side bar spacing (side_pitch) is missing.",
                    &mut problems,
                );
                Some(Side::Pitch { n, dia, pitch })
            }
            Some(word) => {
                problems.push(format!(
                    "The side bars (side) must be none, per_face, total or pitch, not \"{word}\"."
                ));
                None
            }
        };
        let dia = whole(self.stirrup_dia, "stirrup_dia", "stirrup diameter", &mut problems);
        let own = match self.own_stirrups.as_deref().map(str::trim).filter(|text| !text.is_empty()) {
            None => None,
            Some(text) => match OwnStirrups::parse(text) {
                Ok(own) => Some(own).filter(|own| !own.is_empty()),
                Err(reason) => {
                    problems.push(format!("The own stirrups (own_stirrups): {reason}."));
                    None
                }
            },
        };
        // With own stirrups a missing `legs` is what they make; a typed one is kept, so a wrong one is named.
        let legs = match (&own, self.legs) {
            (Some(own), None) => own.legs(),
            _ => whole(self.legs, "legs", "number of stirrup legs", &mut problems),
        };
        let end = given(self.end.as_ref(), "The stirrup end spacing (end) is missing.", &mut problems);
        // No middle spacing is one zone: the end spacing all along.
        let mid = match &self.mid {
            Some(text) => parsed(text, &mut problems),
            None => end,
        };
        if !problems.is_empty() {
            return Err(problems);
        }
        let bars = BeamBars {
            bottom,
            bottom_add,
            top,
            support,
            places,
            holds,
            side,
            stirrups: Stirrups { dia, legs, end, mid, own },
        };
        let problems = bars.problems();
        if problems.is_empty() {
            Ok(bars)
        } else {
            Err(problems)
        }
    }
}

/// The project's materials: each only when the engineer has stated it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ColumnMaterials {
    /// The clear cover in mm, for the whole project.
    #[serde(default)]
    pub cover: Option<f64>,
    /// The concrete strength fcu in MPa, for the whole project.
    #[serde(default)]
    pub fcu: Option<f64>,
    /// The steel yield strength fy in MPa, for the whole project.
    #[serde(default)]
    pub fy: Option<f64>,
}

/// The clear cover in mm a detail takes when the project states none.
pub const DEFAULT_COVER_MM: f64 = 25.0;
/// The concrete strength fcu in MPa a detail takes when the project states none.
pub const DEFAULT_FCU_MPA: f64 = 25.0;
/// The steel yield strength fy in MPa a detail takes when the project states none.
pub const DEFAULT_FY_MPA: f64 = 500.0;

/// The materials a detail is worked out with ([`materials_used`]): the project's own values, each missing one replaced by
/// its default, and the note that names what was defaulted.
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialsUsed {
    /// The clear cover in mm.
    pub cover: f64,
    /// The concrete strength fcu in MPa.
    pub fcu: f64,
    /// The steel yield strength fy in MPa.
    pub fy: f64,
    /// Names the values that were defaulted and where to set the project's own; `None` when the project states all three.
    pub note: Option<String>,
}

/// The one function that gives the beam bar engine, the column sheet and the footing sheet the materials to use. The
/// tool never stops to make the engineer fill a form, so each value the project does not state takes a default (the
/// engineer's no-blocking rule, told to him 2026-11-20): clear cover 25 mm, fcu 25 MPa, fy 500 MPa. The values are
/// Claude's choice on the safe side for lengths, not a code value: a lower fcu and a higher fy give longer development and
/// lap lengths (ACI 318-25 25.4.2.4 and Table 25.5.2.1; ECP 203-2025 4-2-5-1-b, Eq. [4-66]); the code gives no default for
/// a missing project value. 25 mm is not the cover ACI 318-25 Table 20.5.1.3.1 gives a beam or column (40 mm): the
/// project's own cover should be set.
pub fn materials_used(stated: Option<&ColumnMaterials>) -> MaterialsUsed {
    let stated = stated.copied().unwrap_or_default();
    let mut defaulted = Vec::new();
    let mut take = |value: Option<f64>, default: f64, text: String| {
        value.unwrap_or_else(|| {
            defaulted.push(text);
            default
        })
    };
    let cover = take(stated.cover, DEFAULT_COVER_MM, format!("clear cover {DEFAULT_COVER_MM} mm"));
    let fcu = take(stated.fcu, DEFAULT_FCU_MPA, format!("concrete strength {DEFAULT_FCU_MPA} MPa (fcu under ECP 203-2025, f'c under ACI 318-25)"));
    let fy = take(stated.fy, DEFAULT_FY_MPA, format!("fy {DEFAULT_FY_MPA} MPa"));
    let note = (!defaulted.is_empty()).then(|| {
        format!(
            "Not stated by the project, so the defaults are used: {}. Set the project's own in Project settings (STRSETTINGS).",
            defaulted.join(", ")
        )
    });
    MaterialsUsed { cover, fcu, fy, note }
}

/// The materials in the shape the record stores them: the XRecord's code 70 (`version`) and
/// codes 40, 41 and 42 (`cover`, `fcu`, `fy`, when set).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct StoredMaterials {
    pub version: i16,
    pub cover: Option<f64>,
    pub fcu: Option<f64>,
    pub fy: Option<f64>,
}

impl ColumnMaterials {
    /// Whether any of the three values is not set.
    pub fn any_missing(&self) -> bool {
        self.cover.is_none() || self.fcu.is_none() || self.fy.is_none()
    }

    /// Every reason the values cannot be kept: each stated value is a finite number above 0.
    pub fn problems(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        for (field, what, unit, value) in [
            ("cover", "clear cover", "mm", self.cover),
            ("fcu", "concrete strength fcu", "MPa", self.fcu),
            ("fy", "steel yield strength fy", "MPa", self.fy),
        ] {
            if let Some(value) = value {
                if !(value.is_finite() && value > 0.0) {
                    reasons.push(format!("The {what} ({field}) must be more than 0 {unit}."));
                }
            }
        }
        reasons
    }

    /// The values as the record keeps them, for a writer that has no XRecord API of its own
    /// (the AutoCAD plugin); `Err` holds every reason they are refused.
    pub fn stored_text(&self) -> Result<StoredMaterials, Vec<String>> {
        let problems = self.problems();
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(StoredMaterials {
            version: REBAR_VERSION,
            cover: self.cover,
            fcu: self.fcu,
            fy: self.fy,
        })
    }

    /// The record's entries as they are stored. Refuses values that do not validate.
    fn stored(&self) -> Result<Vec<XRecordEntry>, String> {
        let stored = self.stored_text().map_err(|reasons| reasons.join(" "))?;
        let mut entries = vec![XRecordEntry::int16(70, stored.version)];
        for (code, value) in [(40, stored.cover), (41, stored.fcu), (42, stored.fy)] {
            if let Some(value) = value {
                entries.push(XRecordEntry::double(code, value));
            }
        }
        Ok(entries)
    }

    /// Reads the record's entries back, refusing what this build cannot take as it is.
    fn from_stored(entries: &[XRecordEntry]) -> Result<Self, String> {
        let mut materials = Self::default();
        let mut version = None;
        let set_once = |slot: &mut Option<f64>, code: i32, value: f64| {
            if slot.replace(value).is_some() {
                return Err(format!("it holds code {code} twice"));
            }
            Ok(())
        };
        for entry in entries {
            match (entry.code, &entry.value) {
                (70, XRecordValue::Int16(value)) => {
                    if version.replace(*value).is_some() {
                        return Err("it holds a format version twice".to_owned());
                    }
                }
                (40, XRecordValue::Double(value)) => set_once(&mut materials.cover, 40, *value)?,
                (41, XRecordValue::Double(value)) => set_once(&mut materials.fcu, 41, *value)?,
                (42, XRecordValue::Double(value)) => set_once(&mut materials.fy, 42, *value)?,
                (code, value) => {
                    return Err(format!(
                        "it holds an unexpected value (code {code}: {value:?})"
                    ))
                }
            }
        }
        match version {
            Some(REBAR_VERSION) => {}
            Some(newer) if newer > REBAR_VERSION => {
                return Err(format!(
                    "it is format {newer}, written by a newer version of this program"
                ))
            }
            Some(other) => return Err(format!("it is format {other}, which is not known")),
            None => return Err("it has no format version".to_owned()),
        }
        let problems = materials.problems();
        if !problems.is_empty() {
            return Err(problems.join(" "));
        }
        Ok(materials)
    }

    /// The materials in words for the command line.
    pub fn line(&self) -> String {
        let value = |text: &str, value: Option<f64>, unit: &str| match value {
            Some(value) => format!("{text} {value} {unit}"),
            None => format!("{text} not set"),
        };
        format!(
            "Materials: {}, {}, {}.",
            value("clear cover", self.cover, "mm"),
            value("concrete strength", self.fcu, "MPa"),
            value("fy", self.fy, "MPa")
        )
    }
}

/// Reads the drawing's column materials: `None` when it has none, an error naming what is
/// wrong when the record cannot be taken as it is.
pub fn read(doc: &CadDocument) -> Result<Option<ColumnMaterials>, String> {
    let Some(owner) = settings_owner(doc) else {
        return Ok(None);
    };
    let Some(record) = doc.xrecord(owner, REBAR_RECORD) else {
        return Ok(None);
    };
    ColumnMaterials::from_stored(&record.entries)
        .map(Some)
        .map_err(|reason| {
            format!("The column materials stored in this drawing cannot be read: {reason}.")
        })
}

/// Whether the drawing can hold the materials: it has the Model layout whose extension
/// dictionary stores the record.
pub fn can_store(doc: &CadDocument) -> bool {
    settings_owner(doc).is_some()
}

/// Writes `materials` as the drawing's, replacing the whole record (its name is ours alone).
/// The caller records the undo step around it.
pub fn write(doc: &mut CadDocument, materials: &ColumnMaterials) -> Result<(), String> {
    let owner = settings_owner(doc).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    let entries = materials.stored()?;
    doc.ensure_xrecord(owner, REBAR_RECORD);
    let record = doc
        .xrecord_mut(owner, REBAR_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries = entries;
    Ok(())
}

/// What the plugin sends to have values checked before they are stored: the materials,
/// and/or one column's bars, and/or one beam type's bars.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    #[serde(default)]
    pub materials: Option<ColumnMaterials>,
    #[serde(default)]
    pub bars: Option<BarsInput>,
    #[serde(default)]
    pub beam: Option<BeamInput>,
}

/// What a good check gives back: the materials as the record stores them and the complete
/// bars (the end spacing filled in when it was left out).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Checked {
    pub materials: Option<StoredMaterials>,
    pub bars: Option<ColumnBars>,
    pub beam: Option<BeamBars>,
}

impl CheckRequest {
    /// The checked values, or every reason they are refused.
    pub fn check(&self) -> Result<Checked, Vec<String>> {
        let mut problems = Vec::new();
        let materials = match &self.materials {
            Some(materials) => match materials.stored_text() {
                Ok(stored) => Some(stored),
                Err(more) => {
                    problems.extend(more);
                    None
                }
            },
            None => None,
        };
        let bars = match &self.bars {
            Some(bars) => match bars.check() {
                Ok(bars) => Some(bars),
                Err(more) => {
                    problems.extend(more);
                    None
                }
            },
            None => None,
        };
        let beam = match &self.beam {
            Some(beam) => match beam.check() {
                Ok(beam) => Some(beam),
                Err(more) => {
                    problems.extend(more);
                    None
                }
            },
            None => None,
        };
        if problems.is_empty() {
            Ok(Checked {
                materials,
                bars,
                beam,
            })
        } else {
            Err(problems)
        }
    }
}

/// `30x60` for a pair of sides in whole mm (cm, as the drawing writes the sizes).
pub fn sizes_text(a_mm: u32, b_mm: u32) -> String {
    format!(
        "{}x{}",
        size_text(f64::from(a_mm) / 10.0),
        size_text(f64::from(b_mm) / 10.0)
    )
}

/// A column type as the engineer reads it: the mark and the sizes (`C1 30x60`), or the prefix
/// and the sizes with a note (`C 30x60, no mark yet`) when the catalogue has no number for it.
pub fn type_name(key: &MarkKey, marks: Option<&Marks>) -> String {
    let sizes = sizes_text(key.a_mm, key.b_mm);
    match marks.and_then(|marks| marks.mark(key)) {
        Some(mark) => format!("{mark} {sizes}"),
        None => format!("{} {sizes}, no mark yet", key.prefix.text()),
    }
}

/// One rectangular column of the drawing, for the reports.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ColumnLine {
    pub handle: String,
    /// The type's mark (`C1`), when the catalogue has one.
    pub mark: Option<String>,
    /// The section as the drawing writes the sizes, `30x60` (cm).
    pub section: String,
    pub bars: Option<ColumnBars>,
    /// The bars as typed ([`BarsInput::of`]), for the prompts' defaults.
    pub input: Option<BarsInput>,
    /// The reinforcement in words, or that there is none.
    pub text: String,
    /// What each face holds and the inner ties it makes ([`ColumnBars::tie_lines`]); empty
    /// with no reinforcement.
    pub lines: Vec<String>,
}

/// One column type: its section and reinforcement, and how many columns have it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct TypeLine {
    /// The mark (`C1`, or the type's own name), or the prefix with no number yet (`C`).
    pub mark: String,
    /// Whether the catalogue has a mark for the type.
    pub numbered: bool,
    /// The type's own name, when the engineer gave it one.
    pub name: Option<String>,
    /// The prefix, `C` or `PC`.
    pub prefix: String,
    /// The smaller and the larger side, whole mm.
    pub a_mm: u32,
    pub b_mm: u32,
    pub section: String,
    pub bars: Option<ColumnBars>,
    /// The bars as typed ([`BarsInput::of`]), for the types window.
    pub input: Option<BarsInput>,
    pub text: String,
    pub count: usize,
    /// The plain columns of the type (a column group's members are edited in its block, so
    /// they are counted but not listed).
    pub handles: Vec<String>,
}

/// The column reinforcement report: the picked columns, the types and the materials.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub materials: ColumnMaterials,
    /// The picked columns, in the order asked.
    pub columns: Vec<ColumnLine>,
    /// Picked handles that are not a plain column of the drawing (a column group's member
    /// belongs to its block, so it is not edited here), each with the reason.
    pub skipped: Vec<(String, String)>,
    /// Every column type of the drawing, in mark order.
    pub types: Vec<TypeLine>,
}

/// The reinforcement as it reads in a list: the words, or that there is none.
fn bars_text(bars: Option<&ColumnBars>) -> String {
    bars.map_or_else(|| "no reinforcement".to_owned(), ColumnBars::describe)
}

/// The structural record of `entity`, or a refusal naming the entity, so a record that
/// cannot be read is never passed over unseen.
fn record_of(entity: &EntityType) -> Result<Option<StructRecord>, String> {
    StructRecord::from_xdata(&entity.common().extended_data).map_err(|error| {
        format!(
            "Entity {} has a structural record that cannot be used: {error}",
            super::model::tag(entity.common().handle)
        )
    })
}

/// The report of `doc` for the columns `handles` (the picked ones; empty for none): what
/// STRCOLREBAR shows, lists and defaults its prompts from. A record that cannot be read is
/// refused naming its entity, so no column is passed over unseen.
pub fn report(doc: &CadDocument, handles: &[Handle]) -> Result<Report, String> {
    let marks = super::marks::read(doc)?;
    let materials = read(doc)?.unwrap_or_default();
    let mut counts: std::collections::BTreeMap<MarkKey, (usize, Vec<String>)> =
        std::collections::BTreeMap::new();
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
                        if let Some(key) = MarkKey::of(&kind) {
                            counts.entry(key).or_default().0 += 1;
                        }
                    }
                }
            }
            Some(StructRecord::Object(kind @ StructKind::Column { .. })) => {
                if let Some(key) = MarkKey::of(&kind) {
                    let entry = counts.entry(key).or_default();
                    entry.0 += 1;
                    entry.1.push(super::model::tag(entity.common().handle));
                }
            }
            _ => {}
        }
    }
    let mut columns = Vec::new();
    let mut skipped = Vec::new();
    for &handle in handles {
        let tag = super::model::tag(handle);
        let in_model = doc
            .model_space_entities()
            .any(|entity| entity.common().handle == handle);
        match StructRecord::read(doc, handle) {
            Ok(Some(StructRecord::Object(kind @ StructKind::Column { .. }))) if in_model => {
                let Some(key) = MarkKey::of(&kind) else {
                    continue;
                };
                let StructKind::Column { rebar, .. } = &kind else {
                    continue;
                };
                columns.push(ColumnLine {
                    handle: tag,
                    mark: marks.as_ref().and_then(|marks| marks.mark(&key)),
                    section: sizes_text(key.a_mm, key.b_mm),
                    bars: *rebar,
                    input: rebar.as_ref().map(BarsInput::of),
                    text: bars_text(rebar.as_ref()),
                    lines: rebar.as_ref().map(ColumnBars::tie_lines).unwrap_or_default(),
                });
            }
            Ok(Some(StructRecord::Object(StructKind::Column { .. }))) => skipped.push((
                tag,
                "this column belongs to a column group: edit the group's block, not its member."
                    .to_owned(),
            )),
            Ok(_) => skipped.push((tag, "this is not a column.".to_owned())),
            Err(error) => skipped.push((tag, error.to_string())),
        }
    }
    let mut types: Vec<(MarkKey, (usize, Vec<String>))> = counts.into_iter().collect();
    types.sort_by_key(|(key, _)| {
        (
            key.prefix,
            marks
                .as_ref()
                .and_then(|marks| marks.number(key))
                .unwrap_or(u32::MAX),
            key.a_mm,
            key.b_mm,
            key.rebar,
        )
    });
    let types = types
        .into_iter()
        .map(|(key, (count, handles))| {
            let entry = marks.as_ref().and_then(|marks| marks.entry(&key));
            let bars = key.rebar.and_then(TypeBars::column);
            TypeLine {
                mark: entry
                    .map(|entry| entry.text())
                    .unwrap_or_else(|| key.prefix.text().to_owned()),
                numbered: entry.is_some(),
                name: entry.and_then(|entry| entry.name).map(|name| name.text().to_owned()),
                prefix: key.prefix.text().to_owned(),
                a_mm: key.a_mm,
                b_mm: key.b_mm,
                section: sizes_text(key.a_mm, key.b_mm),
                bars,
                input: bars.as_ref().map(BarsInput::of),
                text: bars_text(bars.as_ref()),
                count,
                handles,
            }
        })
        .collect();
    Ok(Report {
        materials,
        columns,
        skipped,
        types,
    })
}

/// One beam type: its section, kind and bars, and how many beams have it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct BeamTypeLine {
    /// The mark (`B3`, or the type's own name), or the prefix with no number yet (`B`).
    pub mark: String,
    /// Whether the catalogue has a mark for the type.
    pub numbered: bool,
    /// The type's own name, when the engineer gave it one.
    pub name: Option<String>,
    /// The prefix, which also tells the beam's kind (`B`, `HB`, `RIP`, `IB` or `SB`).
    pub prefix: String,
    /// The width, depth and upper height (0 unless inverted), whole mm.
    pub width_mm: u32,
    pub depth_mm: u32,
    pub upper_mm: u32,
    /// The section as the drawing writes the sizes, width first, `25x60` (cm).
    pub section: String,
    pub bars: Option<BeamBars>,
    /// The bars as typed ([`BeamInput::of`]), for the beam types editor.
    pub input: Option<BeamInput>,
    /// The bars as the five cells of a beam schedule row ([`BeamBars::cells`]).
    pub cells: Option<[String; 5]>,
    pub count: usize,
    /// The beams of the type.
    pub handles: Vec<String>,
}

/// Every beam type of the drawing, in mark order, with its bars: what the beam types
/// editor lists. A record that cannot be read is refused naming its entity.
pub fn beam_types(doc: &CadDocument) -> Result<Vec<BeamTypeLine>, String> {
    let marks = super::marks::read(doc)?;
    let mut counts: std::collections::BTreeMap<MarkKey, (usize, Vec<String>)> =
        std::collections::BTreeMap::new();
    for entity in doc.model_space_entities() {
        if let Some(StructRecord::Object(kind @ StructKind::Beam { .. })) = record_of(entity)? {
            if let Some(key) = MarkKey::of(&kind) {
                let entry = counts.entry(key).or_default();
                entry.0 += 1;
                entry.1.push(super::model::tag(entity.common().handle));
            }
        }
    }
    let mut types: Vec<(MarkKey, (usize, Vec<String>))> = counts.into_iter().collect();
    types.sort_by_key(|(key, _)| {
        (
            key.prefix,
            marks
                .as_ref()
                .and_then(|marks| marks.number(key))
                .unwrap_or(u32::MAX),
            key.a_mm,
            key.b_mm,
            key.upper_mm,
            key.rebar,
        )
    });
    Ok(types
        .into_iter()
        .map(|(key, (count, handles))| {
            let entry = marks.as_ref().and_then(|marks| marks.entry(&key));
            let bars = key.rebar.and_then(TypeBars::beam);
            BeamTypeLine {
                mark: entry
                    .map(|entry| entry.text())
                    .unwrap_or_else(|| key.prefix.text().to_owned()),
                numbered: entry.is_some(),
                name: entry.and_then(|entry| entry.name).map(|name| name.text().to_owned()),
                prefix: key.prefix.text().to_owned(),
                width_mm: key.a_mm,
                depth_mm: key.b_mm,
                upper_mm: key.upper_mm,
                section: sizes_text(key.a_mm, key.b_mm),
                bars,
                input: bars.as_ref().map(BeamInput::of),
                cells: bars.as_ref().map(BeamBars::cells),
                count,
                handles,
            }
        })
        .collect())
}

impl Report {
    /// The picked columns in words for the command line: one line each, with its mark.
    pub fn column_lines(&self) -> Vec<String> {
        self.columns
            .iter()
            .map(|column| {
                format!(
                    "{} {}, {}: {}",
                    column.mark.as_deref().unwrap_or("C"),
                    column.section,
                    column.handle,
                    column.text
                )
            })
            .collect()
    }

    /// The column types in words for the command line: the mark, section, reinforcement and
    /// count of each, then the materials.
    pub fn type_lines(&self) -> Vec<String> {
        let mut lines = Vec::new();
        if self.types.is_empty() {
            lines.push("No column in this drawing.".to_owned());
        } else {
            lines.push(format!("Column types: {}.", self.types.len()));
        }
        for item in &self.types {
            let mark = if item.numbered {
                item.mark.clone()
            } else {
                format!("{} (no mark yet)", item.mark)
            };
            lines.push(format!(
                "  {mark} {}: {}, {} column{}",
                item.section,
                item.text,
                item.count,
                if item.count == 1 { "" } else { "s" }
            ));
        }
        lines.push(self.materials.line());
        lines
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::structural::model::test_support::metre_doc;
    use crate::structural::record::{StructKind, StructRecord, FORMAT_VERSION, REBAR_FORMAT_VERSION};
    use crate::structural::schedule::test_support::column;
    use crate::structural::ColumnState;
    use codec::xdata::{ExtendedData, XDataValue};
    use codec::DxfVersion;

    fn held(positions: &[u16]) -> Held {
        Held::from_positions(positions).expect("good positions")
    }

    /// 12 bars (3 on B, 5 on H), ties 8 at 150, 100 over 600 at the ends, 2 x 2 legs.
    pub(crate) fn sample() -> ColumnBars {
        ColumnBars {
            bar: 16,
            tie: 8,
            nb: 3,
            nh: 5,
            held_b: held(&[0, 2]),
            held_h: held(&[0, 4]),
            s: Mm(150.0),
            se: Mm(100.0),
            ze: Mm(600.0),
            ties: None,
        }
    }

    /// A bar set of `(n, dia, layer)` groups.
    pub(crate) fn bar_set(groups: &[(u16, u16, u8)]) -> BarSet {
        let groups: Vec<BarGroup> =
            groups.iter().map(|&(n, dia, layer)| BarGroup { n, dia, layer }).collect();
        BarSet::new(&groups).expect("a good bar set")
    }

    /// 3Φ16 + 3Φ16 (layer 2) bottom, 4Φ16 top, 2Φ16 over each support written left and right
    /// as totals, 2Φ12 each face, stirrups Φ10 2 legs @150 at the ends and @200 in the middle.
    pub(crate) fn beam_sample() -> BeamBars {
        BeamBars {
            bottom: bar_set(&[(3, 16, 1), (3, 16, 2)]),
            bottom_add: BarSet::default(),
            top: bar_set(&[(4, 16, 1)]),
            support: [bar_set(&[(2, 16, 1)]), bar_set(&[(2, 16, 1)])],
            places: Places::LeftRight,
            holds: SupportHolds::Total,
            side: Some(Side::PerFace { n: 2, dia: 12 }),
            stirrups: Stirrups {
                dia: 10,
                legs: 2,
                end: Pitch::Mm(Mm(150.0)),
                mid: Pitch::Mm(Mm(200.0)),
                own: None,
            },
        }
    }

    fn input() -> BarsInput {
        BarsInput {
            bar: Some(16.0),
            tie: Some(8.0),
            nb: Some(3.0),
            nh: Some(5.0),
            legs_b: Some(2.0),
            legs_h: Some(2.0),
            held_b: None,
            held_h: None,
            spacing: Some("100/150/600".to_owned()),
            ties: None,
        }
    }

    fn refused(input: &BarsInput) -> Vec<String> {
        input.check().expect_err("the bars are refused")
    }

    fn with_materials() -> CadDocument {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        assert!(can_store(&doc));
        doc
    }

    #[test]
    fn the_default_legs_are_an_even_spread_on_the_bars() {
        assert_eq!(Held::even(5, 2), Some(held(&[0, 4])));
        assert_eq!(Held::even(5, 3), Some(held(&[0, 2, 4])));
        assert_eq!(Held::even(5, 5), Some(held(&[0, 1, 2, 3, 4])), "legs equal to the bars hold all");
        assert_eq!(Held::even(4, 3), Some(held(&[0, 2, 3])), "round(k * 3 / 2)");
        assert_eq!(Held::even(3, 2), Some(held(&[0, 2])));
        assert_eq!(Held::even(2, 2), Some(held(&[0, 1])));
        assert_eq!(Held::even(5, 1), None, "one leg is not a tie");
        assert_eq!(Held::even(5, 6), None, "more legs than bars");
        assert_eq!(Held::even(1, 2), None);
    }

    #[test]
    fn held_positions_are_typed_as_numbers_that_go_up() {
        assert_eq!(Held::parse("0,2,4"), Ok(held(&[0, 2, 4])));
        assert_eq!(Held::parse(" 0 2  4 "), Ok(held(&[0, 2, 4])));
        assert_eq!(held(&[0, 2, 4]).text(), "0,2,4");
        assert_eq!(held(&[0, 2, 4]).len(), 3);
        for bad in ["0,2,2", "4,2,0", "0,x", "0,-1", "0,2.5", "0,128"] {
            assert!(Held::parse(bad).is_err(), "{bad} is refused");
        }
        assert_eq!(held(&[0, 127]).positions(), [0, 127]);
    }

    #[test]
    fn two_legs_make_a_closed_tie_and_an_odd_leg_is_a_cross_tie() {
        let ties = |held: &[u16]| inner_ties(held);
        assert_eq!(ties(&[0, 4]), InnerTies { closed: vec![], cross: None }, "2 legs: only the perimeter tie");
        assert_eq!(ties(&[0, 2, 4]), InnerTies { closed: vec![], cross: Some(2) }, "3 legs: one cross tie");
        assert_eq!(ties(&[0, 1, 3, 4]), InnerTies { closed: vec![(1, 3)], cross: None }, "4 legs: one closed tie");
        assert_eq!(
            ties(&[0, 1, 2, 3, 4]),
            InnerTies { closed: vec![(1, 3)], cross: Some(2) },
            "5 legs: one closed tie and a cross tie"
        );
        assert_eq!(
            ties(&[0, 1, 2, 3, 4, 5]),
            InnerTies { closed: vec![(1, 4), (2, 3)], cross: None },
            "6 legs: two closed ties"
        );
        assert_eq!(
            ties(&[0, 2, 3, 5, 6, 9, 10]),
            InnerTies { closed: vec![(2, 9), (3, 6)], cross: Some(5) },
            "7 legs on uneven positions: the pairs are by place in the list"
        );
        assert_eq!(ties(&[]), InnerTies { closed: vec![], cross: None });
    }

    #[test]
    fn good_bars_are_made_whole_with_the_legs_spread_and_the_spacing_read() {
        let bars = input().check().expect("good bars");
        assert_eq!(bars, sample());
        assert_eq!(bars.total_bars(), 12);
        assert_eq!(bars.legs(), (2, 2));
        let typed = BarsInput {
            held_b: Some("0,2".to_owned()),
            held_h: Some("0,1,3,4".to_owned()),
            legs_b: None,
            legs_h: Some(4.0),
            ..input()
        };
        let bars = typed.check().expect("the held positions are given");
        assert_eq!(bars.held_h, held(&[0, 1, 3, 4]));
        assert_eq!(bars.ties_h(), InnerTies { closed: vec![(1, 3)], cross: None });
        assert_eq!(bars.ties_b(), InnerTies { closed: vec![], cross: None });
    }

    #[test]
    fn the_spacing_is_kept_exactly_and_never_rounded_to_a_rate() {
        let spaced = |text: &str| {
            BarsInput { spacing: Some(text.to_owned()), ..input() }.check()
        };
        let five = spaced("5/m").expect("5 ties a metre");
        assert_eq!((five.s.get(), five.se.get(), five.ze.get()), (200.0, 200.0, 0.0));
        let six = spaced("6/m").expect("6 ties a metre");
        assert_eq!(six.s.get(), 1000.0 / 6.0, "the exact quotient is stored");
        assert_eq!(six.s, six.se);
        assert_eq!(six.s.text(), "166.667", "printed without float noise");
        let one = spaced("150").expect("one number");
        assert_eq!((one.s.get(), one.se.get(), one.ze.get()), (150.0, 150.0, 0.0));
        let three = spaced("100/150/600").expect("end, middle, length");
        assert_eq!((three.se.get(), three.s.get(), three.ze.get()), (100.0, 150.0, 600.0));
        let ragged = spaced("97.5/150/625.25").expect("a fraction of a mm is kept");
        assert_eq!((ragged.se.get(), ragged.ze.get()), (97.5, 625.25));
        assert_eq!(Mm(5.6000000000000005).text(), "5.6");
        assert_eq!(Mm(150.0).text(), "150");
    }

    #[test]
    fn every_sanity_rule_refuses_with_its_field_named() {
        let cases: Vec<(BarsInput, &str)> = vec![
            (BarsInput { bar: None, ..input() }, "(bar) is missing"),
            (BarsInput { tie: None, ..input() }, "(tie) is missing"),
            (BarsInput { nb: None, ..input() }, "(nb) is missing"),
            (BarsInput { nh: None, ..input() }, "(nh) is missing"),
            (BarsInput { legs_b: None, ..input() }, "legs across a B face (legs_b) are missing"),
            (BarsInput { legs_h: None, ..input() }, "legs across a H face (legs_h) are missing"),
            (BarsInput { spacing: None, ..input() }, "(spacing) is missing"),
            (BarsInput { bar: Some(16.5), ..input() }, "(bar) must be a whole number"),
            (BarsInput { nb: Some(-3.0), ..input() }, "(nb) must be a whole number"),
            (BarsInput { tie: Some(f64::NAN), ..input() }, "(tie) must be a whole number"),
            (BarsInput { bar: Some(5.0), ..input() }, "(bar) must be a whole number of mm from 6 to 40"),
            (BarsInput { bar: Some(41.0), ..input() }, "(bar) must be a whole number of mm from 6 to 40"),
            (BarsInput { tie: Some(4.0), ..input() }, "(tie) must be a whole number of mm from 6 to 40"),
            (BarsInput { nb: Some(1.0), legs_b: Some(1.0), ..input() }, "(nb) must be at least 2"),
            (BarsInput { nh: Some(0.0), ..input() }, "(nh) must be at least 2"),
            (BarsInput { nb: Some(60.0), nh: Some(60.0), ..input() }, "at most 200"),
            (BarsInput { legs_b: Some(1.0), ..input() }, "legs across a B face must be from 2 to 3"),
            (BarsInput { legs_h: Some(6.0), ..input() }, "legs across a H face must be from 2 to 5"),
            (BarsInput { held_b: Some("1,2".to_owned()), legs_b: None, ..input() }, "must start at 0 and end at 2"),
            (BarsInput { held_h: Some("0,1,2".to_owned()), legs_h: None, ..input() }, "must start at 0 and end at 4"),
            (BarsInput { held_h: Some("0,1,4".to_owned()), ..input() }, "differ from the 3 held positions"),
            (BarsInput { held_h: Some("0,3,2".to_owned()), legs_h: None, ..input() }, "must go up"),
            (BarsInput { held_b: Some("a,b".to_owned()), ..input() }, "is not a held position"),
            (BarsInput { spacing: Some("abc".to_owned()), ..input() }, "is not a number"),
            (BarsInput { spacing: Some("1/2/3/4".to_owned()), ..input() }, "is not a spacing"),
            (BarsInput { spacing: Some("0/m".to_owned()), ..input() }, "ties per metre must be more than 0"),
            (BarsInput { spacing: Some("0".to_owned()), ..input() }, "must be more than 0 and at most 1000"),
            (BarsInput { spacing: Some("2000".to_owned()), ..input() }, "must be more than 0 and at most 1000"),
            (BarsInput { spacing: Some("200/150/600".to_owned()), ..input() }, "must not be more than the middle spacing"),
            (BarsInput { spacing: Some("100/150/0".to_owned()), ..input() }, "no end length"),
            (BarsInput { spacing: Some("100/150/6000".to_owned()), ..input() }, "end zone length (ze) must be from 0 to 5000"),
            (BarsInput { spacing: Some("100/150/-1".to_owned()), ..input() }, "end zone length (ze) must be from 0 to 5000"),
        ];
        for (request, expected) in cases {
            let reasons = refused(&request);
            assert!(
                reasons.iter().any(|reason| reason.contains(expected)),
                "{expected:?} is not among {reasons:?}"
            );
        }
        let two = refused(&BarsInput { bar: Some(5.0), tie: Some(4.0), ..input() });
        assert_eq!(two.len(), 2, "every reason is given at once: {two:?}");

        // A beam's bars: equal groups of one layer are one group, and a set holds four at most.
        let group = |n, dia, layer| BarGroup { n, dia, layer };
        let summed = BarSet::new(&[group(2, 16, 1), group(1, 16, 1)]).expect("one group");
        assert_eq!(summed, bar_set(&[(3, 16, 1)]));
        assert_eq!(summed.text(), "3\u{3a6}16");
        let five = [group(1, 16, 1), group(1, 14, 1), group(1, 12, 1), group(1, 16, 2), group(1, 14, 2)];
        assert_eq!(BarSet::new(&five), Err("A bar set holds at most 4 groups, not 5.".to_owned()));

        // Every rule of a beam's bars, each once, by its exact text.
        assert_eq!(beam_sample().problems(), Vec::<String>::new());
        let raw = |groups: &[BarGroup]| {
            let mut set = BarSet::default();
            set.groups[..groups.len()].copy_from_slice(groups);
            set.len = groups.len() as u8;
            set
        };
        let stirrups = beam_sample().stirrups;
        let beam_cases: Vec<(BeamBars, &str)> = vec![
            (
                BeamBars { top: raw(&[group(4, 50, 1)]), ..beam_sample() },
                "The diameter of the top bars (top) must be a whole number of mm from 6 to 40, not 50.",
            ),
            (
                BeamBars { support: [bar_set(&[(2, 16, 1)]), raw(&[group(0, 16, 1)])], ..beam_sample() },
                "A group of the bars over support B (support_b) must hold at least 1 bar, not 0.",
            ),
            (
                BeamBars { bottom_add: raw(&[group(2, 14, 3)]), ..beam_sample() },
                "A group of the added bottom bars (bottom_add) must be in layer 1 or 2, not 3.",
            ),
            (
                BeamBars { bottom: raw(&[group(150, 16, 1), group(60, 16, 2)]), ..beam_sample() },
                "The bottom bars (bottom) would be 210 bars; at most 200.",
            ),
            (
                BeamBars { bottom: BarSet::default(), ..beam_sample() },
                "The bottom bars (bottom) are missing: a beam type has bottom bars.",
            ),
            (
                BeamBars {
                    places: Places::Both,
                    support: [bar_set(&[(2, 16, 1)]), bar_set(&[(3, 16, 1)])],
                    ..beam_sample()
                },
                "Over both supports (places both) the two support sets must be one set: 2\u{3a6}16 and 3\u{3a6}16 differ.",
            ),
            (
                BeamBars { side: Some(Side::PerFace { n: 300, dia: 12 }), ..beam_sample() },
                "The side bars (side) must be from 1 to 200, not 300.",
            ),
            (
                BeamBars { side: Some(Side::Total { n: 0, dia: 12 }), ..beam_sample() },
                "The side bars (side) must be from 1 to 200, not 0.",
            ),
            (
                BeamBars {
                    side: Some(Side::Pitch { n: 201, dia: 12, pitch: Pitch::Mm(Mm(300.0)) }),
                    ..beam_sample()
                },
                "The side bars (side) must be from 0 to 200, not 201.",
            ),
            (
                BeamBars { side: Some(Side::PerFace { n: 2, dia: 5 }), ..beam_sample() },
                "The diameter of the side bars (side) must be a whole number of mm from 6 to 40, not 5.",
            ),
            (
                BeamBars {
                    side: Some(Side::Pitch { n: 0, dia: 12, pitch: Pitch::PerMetre(0) }),
                    ..beam_sample()
                },
                "The side bars a metre (side) must be from 1 to 20, not 0.",
            ),
            (
                BeamBars { stirrups: Stirrups { dia: 4, ..stirrups }, ..beam_sample() },
                "The diameter of the stirrups (stirrups) must be a whole number of mm from 6 to 40, not 4.",
            ),
            (
                BeamBars { stirrups: Stirrups { legs: 40000, ..stirrups }, ..beam_sample() },
                "The stirrup legs (legs) must be an even number from 2 to 200, not 40000.",
            ),
            (
                BeamBars { stirrups: Stirrups { legs: 3, ..stirrups }, ..beam_sample() },
                "The stirrup legs (legs) must be an even number from 2 to 200, not 3.",
            ),
            (
                BeamBars { stirrups: Stirrups { end: Pitch::PerMetre(25), ..stirrups }, ..beam_sample() },
                "The stirrups a metre at the ends (end) must be from 1 to 20, not 25.",
            ),
            (
                BeamBars { stirrups: Stirrups { mid: Pitch::Mm(Mm(1500.0)), ..stirrups }, ..beam_sample() },
                "The stirrup middle spacing (mid) must be more than 0 and at most 1000 mm, not 1500.",
            ),
        ];
        for (bars, expected) in beam_cases {
            assert_eq!(bars.problems(), vec![expected.to_owned()], "{bars:?}");
            assert_eq!(bars.validate(), Err(expected.to_owned()));
            assert_eq!(TypeBars::Beam(bars).validate(), Err(expected.to_owned()));
        }
    }

    #[test]
    fn typed_back_the_bars_are_the_same_bars() {
        for bars in [
            sample(),
            ColumnBars { se: Mm(150.0), ze: Mm(0.0), ..sample() },
            ColumnBars { s: Mm(1000.0 / 6.0), se: Mm(1000.0 / 6.0), ze: Mm(0.0), ..sample() },
            ColumnBars { nh: 6, held_h: held(&[0, 1, 4, 5]), ..sample() },
        ] {
            let typed = BarsInput::of(&bars);
            assert_eq!(typed.check(), Ok(bars), "{typed:?}");
        }
        assert_eq!(BarsInput::of(&sample()).spacing.as_deref(), Some("100/150/600"));
        let rate = ColumnBars { s: Mm(1000.0 / 6.0), se: Mm(1000.0 / 6.0), ze: Mm(0.0), ..sample() };
        assert_eq!(BarsInput::of(&rate).spacing.as_deref(), Some("6/m"), "an exact rate is typed as a rate");
        let odd = ColumnBars { s: Mm(97.3), se: Mm(97.3), ze: Mm(0.0), ..sample() };
        assert_eq!(BarsInput::of(&odd).spacing.as_deref(), Some("97.3"));
        assert_eq!(BarsInput::of(&sample()).held_h.as_deref(), Some("0,4"));

        // A beam's bars typed back are the same bars.
        let stirrups = beam_sample().stirrups;
        for bars in [
            beam_sample(),
            BeamBars {
                bottom_add: bar_set(&[(2, 14, 1)]),
                support: [BarSet::default(), BarSet::default()],
                places: Places::Both,
                holds: SupportHolds::Added,
                side: None,
                ..beam_sample()
            },
            BeamBars {
                places: Places::EndInterior,
                support: [bar_set(&[(2, 16, 1)]), bar_set(&[(3, 16, 1)])],
                side: Some(Side::Pitch { n: 2, dia: 14, pitch: Pitch::Mm(Mm(300.0)) }),
                stirrups: Stirrups { end: Pitch::PerMetre(7), mid: Pitch::PerMetre(7), ..stirrups },
                ..beam_sample()
            },
            BeamBars {
                side: Some(Side::Pitch { n: 0, dia: 12, pitch: Pitch::PerMetre(4) }),
                stirrups: Stirrups { end: Pitch::Mm(Mm(97.3)), mid: Pitch::Mm(Mm(1000.0 / 6.0)), ..stirrups },
                ..beam_sample()
            },
        ] {
            let typed = BeamInput::of(&bars);
            assert_eq!(typed.check(), Ok(bars), "{typed:?}");
        }
        // A side at a pitch with no count written: the count is 0 and is left out when typed back.
        let unwritten = BeamInput {
            side: Some("pitch".to_owned()),
            side_n: None,
            side_dia: Some(12.0),
            side_pitch: Some("300".to_owned()),
            ..BeamInput::of(&beam_sample())
        };
        let checked = unwritten.check().expect("a side at a pitch with no count");
        assert_eq!(checked.side, Some(Side::Pitch { n: 0, dia: 12, pitch: Pitch::Mm(Mm(300.0)) }));
        let back = BeamInput::of(&checked);
        assert_eq!(back.side_n, None);
        let json = serde_json::to_string(&back).expect("serializes");
        assert!(!json.contains("side_n") && !json.contains("null"), "{json}");
        // No legs: that one reason, nothing else.
        assert_eq!(
            BeamInput { legs: None, ..BeamInput::of(&beam_sample()) }.check(),
            Err(vec!["The number of stirrup legs (legs) is missing.".to_owned()])
        );
    }

    #[test]
    fn the_reinforcement_reads_as_the_engineer_writes_it() {
        assert_eq!(
            sample().describe(),
            "12 \u{3a6}16 (3 on B, 5 on H), ties \u{3a6}8 @150, @100 over 600 at the ends, legs 2 x 2"
        );
        let plain = ColumnBars { se: Mm(150.0), ze: Mm(0.0), ..sample() };
        assert_eq!(plain.describe(), "12 \u{3a6}16 (3 on B, 5 on H), ties \u{3a6}8 @150, legs 2 x 2");
        let held_h = ColumnBars { nh: 6, held_h: held(&[0, 1, 4, 5]), ..sample() };
        assert!(held_h.describe().ends_with("legs 2 x 4 [0,1,4,5]"), "{}", held_h.describe());
        let lines = ColumnBars { nh: 5, held_h: held(&[0, 1, 2, 3, 4]), ..sample() }.tie_lines();
        assert_eq!(lines[0], "B face, 3 bars (0 to 2): 2 legs held at 0,2.");
        assert_eq!(
            lines[1],
            "H face, 5 bars (0 to 4): 5 legs held at 0,1,2,3,4; closed tie on 1 and 3, cross tie on 2."
        );
    }

    #[test]
    fn the_materials_are_each_stored_only_when_set() {
        let all = ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) };
        let entries = all.stored().expect("good materials");
        let shown: Vec<(i32, &XRecordValue)> = entries.iter().map(|entry| (entry.code, &entry.value)).collect();
        assert_eq!(
            shown,
            [
                (70, &XRecordValue::Int16(1)),
                (40, &XRecordValue::Double(25.0)),
                (41, &XRecordValue::Double(30.0)),
                (42, &XRecordValue::Double(420.0)),
            ]
        );
        let only_fy = ColumnMaterials { fy: Some(420.0), ..Default::default() };
        assert_eq!(only_fy.stored().expect("fy alone").len(), 2, "the version and fy");
        assert_eq!(ColumnMaterials::default().stored().expect("nothing set").len(), 1);
        assert_eq!(
            only_fy.stored_text(),
            Ok(StoredMaterials { version: 1, cover: None, fcu: None, fy: Some(420.0) })
        );
        assert!(all.line().contains("clear cover 25 mm") && all.line().contains("fy 420 MPa"));
        assert!(only_fy.line().contains("clear cover not set"));
        assert!(only_fy.any_missing() && !all.any_missing());
    }

    #[test]
    fn materials_that_are_not_a_positive_number_are_refused() {
        for (materials, field) in [
            (ColumnMaterials { cover: Some(0.0), ..Default::default() }, "(cover)"),
            (ColumnMaterials { fcu: Some(-30.0), ..Default::default() }, "(fcu)"),
            (ColumnMaterials { fy: Some(f64::NAN), ..Default::default() }, "(fy)"),
            (ColumnMaterials { cover: Some(f64::INFINITY), ..Default::default() }, "(cover)"),
        ] {
            let reasons = materials.stored_text().expect_err("refused");
            assert!(reasons.iter().any(|reason| reason.contains(field)), "{reasons:?}");
            assert!(materials.stored().is_err());
        }
        let mut doc = with_materials();
        assert!(write(&mut doc, &ColumnMaterials { fy: Some(0.0), ..Default::default() }).is_err());
        assert_eq!(read(&doc), Ok(None), "a refused write stores nothing");
    }

    #[test]
    fn the_materials_read_back_as_written_and_survive_a_dxf_and_a_dwg_save() {
        assert_eq!(read(&metre_doc()), Ok(None), "no Model layout, none stored");
        assert_eq!(read(&with_materials()), Ok(None));
        let all = ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) };
        for ext in ["dxf", "dwg"] {
            let mut doc = with_materials();
            write(&mut doc, &all).expect("stored");
            // A second write replaces the whole record, leaving nothing of the first.
            write(&mut doc, &ColumnMaterials { fy: Some(500.0), ..Default::default() }).expect("replaced");
            assert_eq!(read(&doc), Ok(Some(ColumnMaterials { fy: Some(500.0), ..Default::default() })));
            write(&mut doc, &all).expect("stored again");
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032).expect("saves");
            let reloaded = crate::io::load_bytes(&format!("rebar.{ext}"), bytes).expect("reloads");
            assert_eq!(read(&reloaded), Ok(Some(all)), "{ext}");
        }
    }

    #[test]
    fn a_materials_record_this_build_cannot_take_as_it_is_is_refused() {
        let entry = |code: i32, value: XRecordValue| XRecordEntry { code, value };
        let version = || entry(70, XRecordValue::Int16(REBAR_VERSION));
        let cases: Vec<(Vec<XRecordEntry>, &str)> = vec![
            (vec![version(), entry(43, XRecordValue::Double(1.0))], "unexpected value (code 43"),
            (vec![version(), entry(40, XRecordValue::Int16(25))], "unexpected value (code 40"),
            (vec![version(), entry(40, XRecordValue::Double(25.0)), entry(40, XRecordValue::Double(26.0))], "code 40 twice"),
            (vec![version(), version()], "format version twice"),
            (vec![entry(70, XRecordValue::Int16(2))], "newer version"),
            (vec![entry(70, XRecordValue::Int16(0))], "not known"),
            (vec![entry(40, XRecordValue::Double(25.0))], "no format version"),
            (vec![version(), entry(41, XRecordValue::Double(-1.0))], "(fcu)"),
        ];
        for (entries, expected) in cases {
            let reason = ColumnMaterials::from_stored(&entries).expect_err("refused");
            assert!(reason.contains(expected), "{expected:?} is not in {reason:?}");
        }
        // And through the drawing: the reason names what the engineer has, not a panic.
        let mut doc = with_materials();
        let owner = settings_owner(&doc).expect("an owner");
        doc.ensure_xrecord(owner, REBAR_RECORD);
        doc.xrecord_mut(owner, REBAR_RECORD).expect("the record").entries =
            vec![version(), entry(43, XRecordValue::Double(1.0))];
        let reason = read(&doc).expect_err("the record is refused");
        assert!(reason.starts_with("The column materials stored in this drawing cannot be read:"), "{reason}");
    }

    #[test]
    fn the_check_request_gives_the_stored_form_or_every_reason() {
        let good = CheckRequest {
            materials: Some(ColumnMaterials { cover: Some(25.0), ..Default::default() }),
            bars: Some(input()),
            beam: None,
        }
        .check()
        .expect("both are good");
        assert_eq!(good.bars, Some(sample()));
        assert_eq!(good.beam, None, "no beam asked, none given");
        assert_eq!(good.materials.map(|stored| stored.cover), Some(Some(25.0)));
        let bad = CheckRequest {
            materials: Some(ColumnMaterials { fy: Some(0.0), ..Default::default() }),
            bars: Some(BarsInput { bar: None, ..input() }),
            beam: None,
        }
        .check()
        .expect_err("both are refused");
        assert_eq!(bad.len(), 2, "{bad:?}");
        assert_eq!(CheckRequest::default().check().map(|checked| checked.bars), Ok(None));
        // A beam's bars are checked after the column's, their reasons appended.
        let beam = CheckRequest { beam: Some(BeamInput::of(&beam_sample())), ..Default::default() }
            .check()
            .expect("good beam bars");
        assert_eq!(beam.beam, Some(beam_sample()));
        let both = CheckRequest {
            bars: Some(BarsInput { bar: None, ..input() }),
            beam: Some(BeamInput { legs: None, ..BeamInput::of(&beam_sample()) }),
            ..Default::default()
        }
        .check()
        .expect_err("both are refused");
        assert_eq!(both.len(), 2, "{both:?}");
        assert_eq!(both[1], "The number of stirrup legs (legs) is missing.");
        let request: CheckRequest =
            serde_json::from_str(r#"{"beam":{"bottom":[[3,16,1]],"stirrup_dia":8,"legs":2,"end":"7/m"}}"#)
                .expect("a beam request");
        let checked = request.check().expect("good beam bars");
        let beam = checked.beam.expect("the beam");
        assert_eq!(beam.stirrups.mid, Pitch::PerMetre(7), "no middle spacing is the end spacing");
        assert_eq!(beam.cells()[4], "\u{3a6}8 7/m, 2 legs");
    }

    /// A beam of six bottom layer-1 bars (numbered 0 to 5) with the own stirrups `own` typed.
    fn beam_with_own(own: &str, legs: Option<f64>) -> BeamInput {
        BeamInput {
            bottom: Some(vec![[6.0, 16.0, 1.0]]),
            legs,
            own_stirrups: Some(own.to_owned()),
            ..BeamInput::of(&beam_sample())
        }
    }

    #[test]
    fn own_stirrups_round_trip_in_text_and_json() {
        // The text is canonical: rectangles first, each in increasing order, whatever order and separator was typed.
        let own = OwnStirrups::parse("s2, R4-1;R0-3").expect("good stirrups");
        assert_eq!(own.text(), "R0-3 R1-4 S2");
        assert_eq!(own.legs(), 2 + 2 + 2 + 1, "the outer stirrup's two legs, two rectangles, one single");
        assert_eq!(OwnStirrups::parse(&own.text()), Ok(own));
        let json = serde_json::to_string(&own).expect("serializes");
        assert_eq!(json, r#"[{"rectangle":[0,3]},{"rectangle":[1,4]},{"single":2}]"#);
        assert_eq!(serde_json::from_str::<OwnStirrups>(&json).expect("reads back"), own);
        assert!(serde_json::from_str::<OwnStirrups>(r#"[{"rectangle":[4,1]}]"#).is_err(), "legs out of order");
        assert!(OwnStirrups::parse("  ").expect("blank").is_empty(), "blank text is no inner stirrup");
        let many = (0..=MAX_OWN_TIES).map(|k| format!("S{k}")).collect::<Vec<_>>().join(" ");
        assert!(OwnStirrups::parse(&many).expect_err("too many").contains("at most"));
    }

    #[test]
    fn a_beam_without_own_stirrups_is_checked_and_stored_as_before() {
        let plain = BeamInput::of(&beam_sample());
        assert_eq!(plain.check(), Ok(beam_sample()));
        let blank = BeamInput { own_stirrups: Some("  ".to_owned()), ..plain.clone() };
        assert_eq!(blank.check(), Ok(beam_sample()), "blank is no inner stirrup");
        assert!(!serde_json::to_string(&plain).expect("serializes").contains("own_stirrups"));
        // The stored JSON and the schedule words of a beam without own stirrups are what they were.
        assert!(!serde_json::to_string(&beam_sample()).expect("serializes").contains("own"));
        assert_eq!(beam_sample().cells()[4], "\u{3a6}10 @150 at the ends, @200 in the middle, 2 legs");
        let old = r#"{"dia":10,"legs":2,"end":{"mm":150.0},"mid":{"mm":200.0}}"#;
        assert_eq!(serde_json::from_str::<Stirrups>(old).expect("an old stirrups value").own, None);
        // Odd legs stay refused when there is no single leg to make them odd.
        let odd = BeamInput { legs: Some(3.0), ..plain }.check().expect_err("odd legs");
        assert!(odd[0].contains("must be an even number"), "{odd:?}");
    }

    #[test]
    fn own_stirrups_fill_the_legs_and_travel_with_the_check() {
        let bars = beam_with_own("R1-4 S2", None).check().expect("good own stirrups");
        assert_eq!(bars.stirrups.legs, 5, "2 + 1 single + 2 for the rectangle");
        assert_eq!(bars.stirrups.own.map(|own| own.text()), Some("R1-4 S2".to_owned()));
        assert_eq!(
            beam_with_own("R1-4 S2", Some(5.0)).check(),
            Ok(bars),
            "legs typed as they are made"
        );
        let request = CheckRequest { beam: Some(beam_with_own("R1-4 S2", None)), ..Default::default() };
        let checked = request.check().expect("good beam");
        assert_eq!(checked.beam, Some(bars));
        let none = CheckRequest { beam: Some(BeamInput::of(&beam_sample())), ..Default::default() };
        assert_eq!(none.check().expect("good beam").beam.expect("beam").stirrups.own, None);
        // The typed form of the stored bars gives the own stirrups back, and the words say them.
        assert_eq!(BeamInput::of(&bars).own_stirrups.as_deref(), Some("R1-4 S2"));
        assert_eq!(BeamInput::of(&bars).check(), Ok(bars));
        assert_eq!(bars.cells()[4], "\u{3a6}10 @150 at the ends, @200 in the middle, 5 legs (R1-4 S2)");
    }

    #[test]
    fn own_stirrups_are_part_of_the_type() {
        let with = beam_with_own("R1-4 S2", None).check().expect("good");
        let other = beam_with_own("R0-3 S2", None).check().expect("good");
        assert_ne!(with, other, "different own stirrups are different bars");
        assert_ne!(with, BeamInput::of(&beam_sample()).check().expect("good"));
        let json = serde_json::to_string(&with.stirrups).expect("serializes");
        assert!(json.contains(r#""own":[{"rectangle":[1,4]},{"single":2}]"#), "{json}");
        assert_eq!(serde_json::from_str::<Stirrups>(&json).expect("reads back"), with.stirrups);
        assert!(
            serde_json::from_str::<Stirrups>(r#"{"dia":10,"legs":2,"end":{"mm":150.0},"mid":{"mm":150.0},"own":[]}"#)
                .expect("reads")
                .own
                .is_some_and(|own| own.is_empty()),
            "an empty list reads as an empty set, which the sanity rules refuse"
        );
    }

    #[test]
    fn own_stirrups_are_refused_with_the_reason() {
        for (own, legs, expected) in [
            ("R1-6", None, "names bar 6; the bottom layer-1 bars are numbered 0 to 5"),
            ("S9", None, "The inner stirrup S9 names bar 9"),
            ("R0-5", None, "is the outer stirrup"),
            ("R1-4 R1-4", None, "the stirrup R1-4 is there twice"),
            ("R1-4 S4", None, "Bar 4 holds two stirrup legs (the inner stirrups R1-4 and S4)"),
            ("R1-4 S2", Some(4.0), "are 4 but the own stirrups make 5"),
            ("R2-2", None, "a rectangle stands on two different bars"),
            ("X3", None, "is not an inner stirrup"),
        ] {
            let reason = beam_with_own(own, legs).check().expect_err("refused").join(" ");
            assert!(reason.contains(expected), "{own}: {expected:?} is not in {reason:?}");
        }
        let none = BeamInput { bottom: Some(Vec::new()), ..beam_with_own("S0", None) };
        let reason = none.check().expect_err("no bottom bars").join(" ");
        assert!(reason.contains("the beam has no bottom bar in layer 1"), "{reason}");
    }

    fn model_columns(doc: &CadDocument) -> Vec<Handle> {
        doc.model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                )
            })
            .map(|entity| entity.common().handle)
            .collect()
    }

    fn stored_column(doc: &mut CadDocument, handle: Handle, bars: Option<ColumnBars>) {
        let StructRecord::Object(StructKind::Column { width_cm, depth_cm, state, .. }) =
            StructRecord::read(doc, handle).expect("readable").expect("a record")
        else {
            panic!("a column");
        };
        StructRecord::Object(StructKind::Column { width_cm, depth_cm, state, rebar: bars })
            .write(doc, handle)
            .expect("stored");
    }

    #[test]
    fn a_column_with_bars_is_format_six_and_one_without_is_stored_as_it_always_was() {
        let plain = StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: None,
        });
        let values = plain.encode().expect("encodes");
        assert_eq!(values.len(), 6, "signature, version, tag, width, depth, state: nothing more");
        assert_eq!(values[1], XDataValue::Integer16(FORMAT_VERSION));
        assert_eq!(StructRecord::decode(&values), Ok(plain));

        let with = StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: Some(sample()),
        });
        let values = with.encode().expect("encodes");
        assert_eq!(values[1], XDataValue::Integer16(REBAR_FORMAT_VERSION));
        assert_eq!(
            values[6..],
            [
                XDataValue::Integer16(16),
                XDataValue::Integer16(8),
                XDataValue::Integer16(3),
                XDataValue::Integer16(5),
                XDataValue::Integer16(2),
                XDataValue::Integer16(0),
                XDataValue::Integer16(2),
                XDataValue::Integer16(2),
                XDataValue::Integer16(0),
                XDataValue::Integer16(4),
                XDataValue::Real(150.0),
                XDataValue::Real(100.0),
                XDataValue::Real(600.0),
            ]
        );
        assert_eq!(StructRecord::decode(&values), Ok(with.clone()));
        let mut xdata = ExtendedData::new();
        with.write_xdata(&mut xdata).expect("stored");
        assert_eq!(StructRecord::from_xdata(&xdata), Ok(Some(with)));
    }

    #[test]
    fn a_damaged_or_foreign_rebar_record_is_refused_not_guessed() {
        let encoded = |bars: ColumnBars| {
            StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Continuous,
                rebar: Some(bars),
            })
            .encode()
        };
        // The writer refuses what the sanity rules refuse.
        assert!(matches!(encoded(ColumnBars { bar: 5, ..sample() }), Err(crate::structural::StructError::InvalidRebar(_))));
        assert!(encoded(ColumnBars { held_b: held(&[1, 2]), ..sample() }).is_err());
        assert!(encoded(ColumnBars { se: Mm(100.0), ze: Mm(0.0), ..sample() }).is_err());
        // The reader refuses a record that is cut short, has a surplus, or is another format.
        let good = encoded(sample()).expect("good");
        let mut short = good.clone();
        short.pop();
        assert!(StructRecord::decode(&short).is_err(), "a missing end length");
        let mut long = good.clone();
        long.push(XDataValue::Real(1.0));
        assert!(StructRecord::decode(&long).is_err(), "a surplus value");
        let mut old = good.clone();
        old[1] = XDataValue::Integer16(FORMAT_VERSION);
        assert!(StructRecord::decode(&old).is_err(), "bars in a format that has none");
        let mut newer = good.clone();
        newer[1] = XDataValue::Integer16(crate::structural::record::MAX_FORMAT_VERSION + 1);
        assert_eq!(
            StructRecord::decode(&newer),
            Err(crate::structural::StructError::NewerVersion(crate::structural::record::MAX_FORMAT_VERSION + 1))
        );
        let mut bare = good;
        bare.truncate(6);
        assert!(StructRecord::decode(&bare).is_err(), "format 6 with no bars");
        let mut bad_bar = encoded(sample()).expect("good");
        bad_bar[6] = XDataValue::Integer16(5);
        assert!(StructRecord::decode(&bad_bar).is_err(), "the reader applies the sanity rules too");
    }

    #[test]
    fn a_column_keeps_its_bars_through_a_dxf_and_a_dwg_save() {
        for ext in ["dxf", "dwg"] {
            let mut doc = with_materials();
            column(&mut doc, [1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
            let handle = model_columns(&doc)[0];
            stored_column(&mut doc, handle, Some(sample()));
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032).expect("saves");
            let reloaded = crate::io::load_bytes(&format!("column.{ext}"), bytes).expect("reloads");
            let handles = model_columns(&reloaded);
            assert_eq!(handles.len(), 1, "{ext}");
            match StructRecord::read(&reloaded, handles[0]) {
                Ok(Some(StructRecord::Object(StructKind::Column { rebar, .. }))) => {
                    assert_eq!(rebar, Some(sample()), "{ext}")
                }
                other => panic!("{ext}: {other:?}"),
            }
        }
    }

    #[test]
    fn the_report_counts_the_types_and_names_the_columns_asked_for() {
        let mut doc = with_materials();
        column(&mut doc, [1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [4.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [7.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        let handles = model_columns(&doc);
        assert_eq!(handles.len(), 3);
        stored_column(&mut doc, handles[0], Some(sample()));
        stored_column(&mut doc, handles[1], Some(sample()));
        write(&mut doc, &ColumnMaterials { cover: Some(25.0), ..Default::default() }).expect("stored");

        let report = report(&doc, &[handles[0], handles[2]]).expect("a report");
        assert_eq!(report.materials.cover, Some(25.0));
        assert_eq!(report.columns.len(), 2);
        assert_eq!(report.columns[0].bars, Some(sample()));
        assert_eq!(report.columns[0].section, "30x60");
        assert_eq!(report.columns[1].bars, None);
        assert_eq!(report.columns[1].text, "no reinforcement");
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        assert_eq!(report.types.len(), 2, "the same section with and without bars: two types");
        let counts: Vec<(Option<ColumnBars>, usize)> =
            report.types.iter().map(|item| (item.bars, item.count)).collect();
        assert!(counts.contains(&(Some(sample()), 2)) && counts.contains(&(None, 1)), "{counts:?}");
        let lines = report.type_lines();
        assert_eq!(lines[0], "Column types: 2.");
        assert!(lines.iter().any(|line| line.contains("2 columns") && line.contains("12 \u{3a6}16")), "{lines:?}");
        assert!(lines.last().expect("the materials").contains("clear cover 25 mm"), "{lines:?}");
        assert_eq!(report.column_lines().len(), 2);
    }

    #[test]
    fn a_picked_handle_that_is_not_a_plain_column_is_skipped_with_a_reason() {
        let mut doc = with_materials();
        column(&mut doc, [1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        let absent = Handle::new(0xFFFF);
        let report = report(&doc, &[absent]).expect("a report");
        assert!(report.columns.is_empty());
        assert_eq!(report.skipped.len(), 1, "{:?}", report.skipped);
    }
    // ---- own ties (the types window, SD1 step 3b) ----

    fn typed_ties(nb: f64, nh: f64, ties: &str) -> Result<ColumnBars, Vec<String>> {
        BarsInput {
            nb: Some(nb),
            nh: Some(nh),
            legs_b: None,
            legs_h: None,
            held_b: None,
            held_h: None,
            ties: Some(ties.to_owned()),
            ..input()
        }
        .check()
    }

    #[test]
    fn the_ring_numbers_go_round_the_section_from_a_corner_along_a_b_face_first() {
        let bars = ColumnBars { nb: 3, nh: 5, ..sample() };
        assert_eq!(bars.total_bars(), 12);
        let cells: Vec<(u16, u16)> = (0..12).map(|index| bars.ring_cell(index).unwrap()).collect();
        assert_eq!(
            cells,
            [(0, 0), (1, 0), (2, 0), (2, 1), (2, 2), (2, 3), (2, 4), (1, 4), (0, 4), (0, 3), (0, 2), (0, 1)]
        );
        for index in 0..12 {
            let (column, row) = bars.ring_cell(index).unwrap();
            assert_eq!(bars.ring_index(column, row), Some(index), "ring {index}");
        }
        assert_eq!(bars.ring_cell(12), None, "past the last bar");
        assert_eq!(bars.ring_index(1, 2), None, "inside the section");
        assert_eq!(bars.ring_index(3, 0), None, "past the face");
    }

    #[test]
    fn the_legs_make_the_same_ring_ties_their_held_lists_make() {
        // 3 bars on B held at 0, 1, 2: one cross tie on the middle bar of the two B faces.
        let one = ColumnBars { held_b: held(&[0, 1, 2]), ..sample() };
        let ties: Vec<String> = one.legs_ties().iter().map(OwnTie::text).collect();
        assert_eq!(ties, ["1-7"]);
        assert_eq!(one.tie_word(&one.legs_ties()[0]), "cap");
        // 5 bars on H all held: two cross ties? no: a closed tie on 1 and 3, a cross tie on 2.
        let two = ColumnBars { held_h: held(&[0, 1, 2, 3, 4]), ..sample() };
        let ties: Vec<String> = two.legs_ties().iter().map(OwnTie::text).collect();
        assert_eq!(ties, ["3-5-9-11", "4-10"]);
        assert_eq!(two.tie_word(&two.legs_ties()[0]), "rectangle");
        assert!(sample().legs_ties().is_empty(), "2 x 2 legs: the perimeter tie only");
    }

    #[test]
    fn own_ties_are_drawn_on_picked_bars_and_set_what_each_face_holds() {
        // A diamond on the middle bar of every face, and a cap across the H faces.
        let bars = typed_ties(3.0, 5.0, "10-7-4-1; 3, 11").expect("good ties");
        let own = bars.ties.expect("own ties are kept");
        let texts: Vec<String> = own.ties().iter().map(OwnTie::text).collect();
        assert_eq!(texts, ["1-4-7-10", "3-11"], "each tie in ring order, the ties sorted");
        assert_eq!(bars.tie_word(&own.ties()[0]), "diamond");
        assert_eq!(bars.held_b.positions(), [0, 1, 2]);
        assert_eq!(bars.held_h.positions(), [0, 1, 2, 4]);
        assert_eq!(
            bars.describe(),
            "12 \u{03A6}16 (3 on B, 5 on H), ties \u{03A6}8 @150, @100 over 600 at the ends, own ties: 1 cap, 1 diamond"
        );
        assert_eq!(bars.tie_lines()[1], "tie 1: diamond on bars 1, 4, 7, 10.");
        assert_eq!(bars.validate(), Ok(()));
        // Typed back, the form gives the same bars.
        assert_eq!(BarsInput::of(&bars).check(), Ok(bars));
        assert_eq!(BarsInput::of(&bars).ties.as_deref(), Some("1-4-7-10; 3-11"));
        // Triangle and pentagon words.
        let shapes = typed_ties(4.0, 4.0, "1-2-8; 1-4-5-7-11").expect("good ties");
        let words: Vec<&str> =
            shapes.ties.unwrap().ties().iter().map(|tie| shapes.tie_word(tie)).collect();
        assert_eq!(words, ["triangle", "pentagon"], "1-2-8 sorts before 1-4-5-7-11");
        // 1-2-7-8 on 4 x 4 is the closed tie the legs make on the middle bars of the B faces: a
        // rectangle, stored as the legs.
        let rectangle = typed_ties(4.0, 4.0, "1-2-7-8").expect("good tie");
        assert_eq!(rectangle.ties, None);
        assert_eq!(rectangle.held_b.positions(), [0, 1, 2, 3]);
        assert_eq!(rectangle.tie_word(&rectangle.legs_ties()[0]), "rectangle");
        let own = typed_ties(4.0, 4.0, "1-2-7-8; 1-10").expect("good ties");
        assert_eq!(own.tie_word(&own.ties.unwrap().ties()[0]), "rectangle");
    }

    #[test]
    fn own_ties_that_are_the_ties_of_the_legs_are_stored_as_the_legs() {
        let bars = typed_ties(3.0, 5.0, "7-1").expect("good tie");
        assert_eq!(bars.ties, None, "one layout, one type");
        assert_eq!(bars.held_b.positions(), [0, 1, 2]);
        assert_eq!(bars.held_h.positions(), [0, 4]);
        // No tie at all is the perimeter tie only: the 2 x 2 legs.
        let bare = typed_ties(3.0, 5.0, "").expect("no inner tie");
        assert_eq!((bare.ties, bare.legs()), (None, (2, 2)));
        // Stored own ties that are the legs' are refused, as are held lists they do not set.
        let legs = OwnTies::new(&[OwnTie::new(&[1, 7]).unwrap()]).unwrap();
        let stored = ColumnBars { held_b: held(&[0, 1, 2]), ties: Some(legs), ..sample() };
        assert!(stored.validate().unwrap_err().contains("ties the legs make"));
        let diamond = OwnTies::new(&[OwnTie::new(&[1, 4, 7, 10]).unwrap()]).unwrap();
        let wrong = ColumnBars { ties: Some(diamond), ..sample() };
        assert!(wrong.validate().unwrap_err().contains("not the bars the own ties hold"));
    }

    #[test]
    fn a_tie_must_cross_the_section_on_bars_it_has() {
        let refused = |ties: &str| typed_ties(3.0, 5.0, ties).unwrap_err().join(" ");
        assert!(refused("0-1-2").contains("lies along one face"), "{}", refused("0-1-2"));
        assert!(refused("3-4").contains("lies along one face"));
        assert!(refused("0-2-6-8").contains("perimeter tie"));
        assert!(refused("1-40").contains("names bar 40"));
        assert!(refused("1-7; 7-1").contains("there twice"));
        assert!(refused("1-2-3-4-5-6").contains("2 to 5 bars"));
        assert!(refused("1-1").contains("one bar twice"));
        assert!(refused("1-x").contains("\"x\" is not a bar number"));
        assert!(OwnTies::parse(&vec!["1-7"; 25].join(";")).is_err(), "too many ties");
    }

    #[test]
    fn a_column_with_own_ties_is_format_seven_and_reads_back_the_same() {
        let bars = typed_ties(3.0, 5.0, "1-4-7-10").expect("good tie");
        let record = StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: Some(bars),
        });
        let values = record.encode().expect("encodes");
        assert_eq!(
            values[1],
            XDataValue::Integer16(crate::structural::record::OWN_TIES_FORMAT_VERSION)
        );
        let tail: Vec<i16> = values[values.len() - 6..]
            .iter()
            .map(|value| match value {
                XDataValue::Integer16(number) => *number,
                other => panic!("an Int16, found {other:?}"),
            })
            .collect();
        assert_eq!(tail, [1, 4, 1, 4, 7, 10], "the count, then the tie's bar count and bars");
        assert_eq!(StructRecord::decode(&values), Ok(record));
        let mut cut = values.clone();
        cut.pop();
        assert!(StructRecord::decode(&cut).is_err(), "a tie cut short");
        let mut six = values;
        six[1] = XDataValue::Integer16(REBAR_FORMAT_VERSION);
        assert!(StructRecord::decode(&six).is_err(), "ties in a format that has none");
        // The legs' own ties stay format 6.
        let legs = StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: Some(sample()),
        });
        assert_eq!(legs.encode().unwrap()[1], XDataValue::Integer16(REBAR_FORMAT_VERSION));
        // The JSON form carries the ties as ring lists.
        let json = serde_json::to_value(bars).unwrap();
        assert_eq!(json["ties"], serde_json::json!([[1, 4, 7, 10]]));
        assert_eq!(serde_json::from_value::<ColumnBars>(json).unwrap(), bars);
        assert!(serde_json::to_value(sample()).unwrap().get("ties").is_none());
    }
}
