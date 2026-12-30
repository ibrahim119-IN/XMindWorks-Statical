//! The typed `TYREX_STRUCT` record: the structural data an object carries in
//! its drawing (or a drawing-only piece derived from one), as versioned XDATA.
//!
//! Records are written through `set_entity_xdata`, which registers the
//! application in the APPID table (the DWG writer skips a record whose
//! application is not there) and drops a stale verbatim DWG block for it.

use codec::types::Handle;
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::CadDocument;

use super::rebar::{BeamBars, ColumnBars, Stirrups};
use crate::scene::view::dispatch::set_entity_xdata;

/// Registered application name the record is stored under.
pub const APP_NAME: &str = "TYREX_STRUCT";
/// Format written by this build for every record that needs nothing newer. A
/// record of a format newer than [`MAX_FORMAT_VERSION`] is reported as such; it is
/// never read as if it were this format.
/// Version 2 identifies AutoCAD's absolute MLINE break distances.
pub const FORMAT_VERSION: i16 = 2;
/// The newest format this build reads. Version 3 is a slab that carries a rib type
/// ([`RibSpec`]). It is written only for such a slab: a column, a beam, a wall, an
/// opening, a piece and a slab without a rib type keep [`FORMAT_VERSION`], so an
/// older build still reads them unchanged. Version 4 is a beam of kind
/// [`BeamKind::RibUnderWall`] or [`BeamKind::Inverted`] (the latter also stores its
/// upper height), and later the label pieces; a dropped or hidden beam stays at
/// [`FORMAT_VERSION`]. Version 5 is a slab that carries a level ([`SlabLevel`]) or a
/// topping other than [`DEFAULT_TOPPING_CM`]: every slab of that format stores its rib
/// fields (empty and 0 for a slab with no rib type), then the level (0 for no level),
/// then the picked mark place when there is one, then the topping when it is not the
/// default. So a plain slab and a ribbed slab with neither a level nor another topping
/// stay as they were, byte for byte, and an older record reads with the default topping.
/// Format 5 had not shipped when the topping was added, so it is extended here. Version 6
/// is a column that carries reinforcement ([`ColumnBars`]): its bars, held positions and
/// spacings after its state (see `rebar`), so a column without reinforcement keeps
/// [`FORMAT_VERSION`] and an older build reads it unchanged, while an older build refuses a
/// column with bars as a newer format (a slab at format 5 is not affected). Version 7 is a
/// column whose reinforcement has own ties (the types window, SD1 step 3b): the format 6
/// values, then the ties (see `rebar`), so a column with the ties of its legs stays format 6. Version 8 is an isolated footing (tag 7,
/// SD1 step 5a), which an older build refuses as a newer format. Version 9 is a footing that carries
/// its reinforcement ([`FootingBars`], SD1 step 5b) after its founding level, and a strap beam
/// ([`BeamKind::Strap`]), which no older build knows: an older build refuses both as a newer format,
/// while a footing with no reinforcement stays format 8. Version 10 is a beam that carries its
/// bars ([`BeamBars`]) after its kind, and after its upper height when inverted, which no older
/// build knows: an older build refuses it as a newer format, while a beam with no bars is
/// written at 2, 4 or 9 as before. Version 11 is a beam whose stirrups carry own stirrups
/// ([`OwnStirrups`](crate::structural::rebar::OwnStirrups)): the format 10 values, then the own
/// stirrups after the middle pitch; an older build refuses it as a newer format, while a beam
/// without them is written at 10 as before. Version 12 is a footing whose mesh bars have a
/// chosen shape ([`FootingBarShape`]): the format 9 values, then the shape after the cover; an
/// older build refuses it as a newer format, while a footing left at `Auto` is written at 9 as
/// before. Version 13 is a footing with a perimeter tie ([`FootingBars::tie_mm`]): the values of
/// format 9 (or 12), then the tie's bar diameter in mm after the shape; an older build refuses it
/// as a newer format, while a footing without the tie is written at 9 or 12 as before. Version 14
/// is a footing whose perimeter tie is cut in two bars ([`FootingBars::tie_split`]): the values of
/// format 13, then the flag 1 (Integer16) after the diameter; an older build refuses it as a newer
/// format, while a footing whose tie is one bar is written at 13 as before.
pub const MAX_FORMAT_VERSION: i16 = 15;
/// The version a footing whose outline is a polygon (an L, a T, any rectilinear outline) is written at: the values of the
/// footing's own format, then after the founding level the number of corners (Integer16) and each corner's x and y (Real,
/// cm, from the lower-left corner of the outline's box, counter-clockwise), then the bars as before. A rectangular footing
/// is written as it always was; an older build refuses format 15 as a newer one.
/// The version a footing with reinforcement, and a strap beam, are written at.
pub const FOOTING_BARS_FORMAT_VERSION: i16 = 9;
/// The version a beam with bars is written at, whatever its kind.
pub const BEAM_BARS_FORMAT_VERSION: i16 = 10;
/// The version a beam whose stirrups carry own stirrups is written at.
pub const BEAM_OWN_STIRRUPS_FORMAT_VERSION: i16 = 11;
/// The version a footing whose mesh bars have a chosen shape is written at.
pub const FOOTING_SHAPE_FORMAT_VERSION: i16 = 12;
/// The version a footing with a perimeter tie is written at.
pub const FOOTING_TIE_FORMAT_VERSION: i16 = 13;
/// The version a footing whose perimeter tie is cut in two bars is written at.
pub const FOOTING_TIE_SPLIT_FORMAT_VERSION: i16 = 14;
/// The version a footing with an outline polygon is written at.
pub const FOOTING_POLYGON_FORMAT_VERSION: i16 = 15;
/// The version an isolated footing is written at (SD1 step 5a): a footing is a tag 7 record,
/// which no older build reads, so it is refused there as a newer format.
pub const FOOTING_FORMAT_VERSION: i16 = 8;
/// The version a column with reinforcement is written at.
pub const REBAR_FORMAT_VERSION: i16 = 6;
/// The version a column whose reinforcement has own ties is written at.
pub const OWN_TIES_FORMAT_VERSION: i16 = 7;
/// The version a slab with a rib type is written at.
const RIB_FORMAT_VERSION: i16 = 3;
/// The version a beam of kind rib under wall or inverted is written at.
const BEAM_KINDS_FORMAT_VERSION: i16 = 4;
/// The version a slab with a level, or with a topping other than the default, is
/// written at.
const SLAB_LEVEL_FORMAT_VERSION: i16 = 5;
const SIGNATURE: &str = "STRUCTURAL_RECORD";

const TAG_COLUMN: i16 = 0;
const TAG_BEAM: i16 = 1;
const TAG_SLAB: i16 = 2;
const TAG_OPENING: i16 = 3;
const TAG_PIECE: i16 = 4;
const TAG_WALL: i16 = 5;
// Existing tags occupy 0..=5; the next free tag is 5 + 1 = 6.
const TAG_COLUMN_GROUP: i16 = 6;
// An isolated footing (SD1 step 5a), written at format 8.
const TAG_FOOTING: i16 = 7;

/// A fieldless enum with a stable stored code and a Properties label.
macro_rules! coded_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $code:literal => $label:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum $name {
            $($variant),+
        }

        impl $name {
            /// Every choice, in the order the Properties panel lists them.
            pub const ALL: &'static [$name] = &[$($name::$variant),+];

            /// The name the Properties panel shows for this choice.
            pub fn label(self) -> &'static str {
                match self {
                    $($name::$variant => $label),+
                }
            }

            /// The choice a Properties label names, if it names one.
            pub fn from_label(text: &str) -> Option<Self> {
                Self::ALL.iter().copied().find(|choice| choice.label() == text)
            }

            fn code(self) -> i16 {
                match self {
                    $($name::$variant => $code),+
                }
            }

            fn from_code(code: i16) -> Option<Self> {
                match code {
                    $($code => Some($name::$variant),)+
                    _ => None,
                }
            }
        }
    };
}

coded_enum! {
    /// How a column is set, as the engineer chooses it; shown by its hatch.
    ColumnState {
        Continuous = 0 => "Continuous",
        Stopped = 1 => "Stopped",
        Planted = 2 => "Planted",
        Rotated = 3 => "Rotated",
    }
}

coded_enum! {
    /// How a beam is built: dropped below the slab, hidden in it, a rib under a wall,
    /// inverted (partly above the slab top, see [`StructKind::Beam`]), or a strap beam
    /// (ميدة ربط) of the foundation, which ties a neighbour footing to an inner one (the
    /// engineer 2026-11-17: the strap beam comes with the neighbour footing). The labels
    /// are single words because the Options panel sends a label to the Beam tool as
    /// the answer to its Kind option.
    BeamKind {
        Dropped = 0 => "Dropped",
        Hidden = 1 => "Hidden",
        RibUnderWall = 2 => "RibUnderWall",
        Inverted = 3 => "Inverted",
        Strap = 4 => "Strap",
    }
}

/// The upper height an inverted beam is given when the kind is chosen and the beam
/// has none (the tool's first value, or Properties changing the kind), in cm. It is
/// stored data the engineer then sets; a smaller depth caps it.
pub const DEFAULT_INVERTED_UPPER_CM: f64 = 50.0;

coded_enum! {
    /// The slab families the engineer draws.
    SlabType {
        HollowX = 0 => "Hollow X",
        HollowY = 1 => "Hollow Y",
        HollowXY = 2 => "Hollow XY",
        Solid = 3 => "Solid",
        Flat = 4 => "Flat",
    }
}

impl SlabType {
    /// Whether the slab is a hollow (ribbed) one, the only family that has a topping.
    pub fn is_hollow(self) -> bool {
        matches!(self, Self::HollowX | Self::HollowY | Self::HollowXY)
    }
}

/// The topping thickness a hollow slab is given when none was chosen, in cm; an older
/// record, which stored none, reads as this.
pub const DEFAULT_TOPPING_CM: f64 = 7.0;

coded_enum! {
    /// Drawing-only pieces derived from an object and regenerated with it.
    PieceKind {
        ColumnHatch = 0 => "Column hatch",
        SolidBand = 1 => "Solid band",
        Ribs = 2 => "Ribs",
        SlabMark = 3 => "Slab mark",
        OpeningDiagonal = 4 => "Opening diagonal",
        WallOutline = 5 => "Wall outline",
        RibMark = 6 => "Rib mark",
        ColumnMark = 7 => "Column mark",
        BeamMark = 8 => "Beam mark",
        // The wall's mark and thickness, "W1 (250)". 10 and 11 are the slab level's.
        WallMark = 9 => "Wall mark",
        SlabLevelMark = 10 => "Slab level mark",
        SlabSunk = 11 => "Slab sunk hatch",
        // The slab's pick area: a faint solid fill over the whole slab, so a click anywhere inside it
        // finds the slab (the way a Revit slab is picked by its face), not only its outline.
        SlabArea = 12 => "Slab pick area",
        // The parts of an isolated footing (SD1 step 5a). The plain-concrete base outline under the
        // reinforced footing, dashed; the footing's name; its depth (a circle and the number);
        // the level mark of its bottom of footing (B.O.F); and its pick area, a faint solid fill.
        FootingPc = 13 => "Footing PC base",
        FootingName = 14 => "Footing name",
        FootingDepth = 15 => "Footing depth",
        FootingLevel = 16 => "Footing level mark",
        FootingArea = 17 => "Footing pick area",
    }
}

/// The width a rib type is given when it is named on a slab that has none (the
/// automatic name of a new hollow slab, or Properties). It is stored data the engineer
/// then sets; nothing is drawn from it.
pub const DEFAULT_RIB_WIDTH_CM: f64 = 10.0;

/// The rib type of a slab (`R -1`, `R1`, or Arabic `ص1`): the rib model itself, with
/// its own width and reinforcement. It is not a direction: the hollow direction is the
/// slab's type. The name is free printable text and is not unique across the drawing;
/// the reinforcement is free text and may be empty. The width and the reinforcement are
/// stored data for Properties; the plan draws only the name, as a label centred above
/// the Z line (an open four-vertex polyline: a slanted tick, the shaft, a slanted tick)
/// that shows the direction of the slab's type, one per direction.
#[derive(Debug, Clone, PartialEq)]
pub struct RibSpec {
    pub name: String,
    pub width_cm: f64,
    pub reinforcement: String,
}

/// The most a slab's level may be above or below the floor, in cm (10 m).
pub const MAX_LEVEL_CM: f64 = 1000.0;
/// How far a picked level mark point may be from its slab, in cm (1 m): inside counts.
pub const LEVEL_NEAR_CM: f64 = 100.0;
/// The most a stored mark offset may be, as a fraction of the slab's longest edge. A mark
/// within [`LEVEL_NEAR_CM`] of the slab is nearer than this for any slab the tools draw;
/// the bound only refuses a damaged value.
const MAX_SPOT_FRACTION: f64 = 100.0;

/// Which corner-to-corner edge of a slab's outline a picked mark place is measured from, and which
/// way along it the place's `u` runs. It is found when the place is picked, and is kept so that the
/// frame is not found again from the shape: an outline with two equal longest edges (a rectangle)
/// has no shape rule that tells them apart after a rotation or a mirror, but the order of its
/// corners survives move, rotate, mirror and copy, so the edge's index does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameEdge {
    /// How many corners the outline had when the place was picked. The index only means the
    /// same edge while the outline has as many corners as this.
    pub corners: u16,
    /// The edge from corner `index` to the next one.
    pub index: u16,
    /// `u` runs from the edge's end back to its start (against the order of the corners).
    pub reversed: bool,
    /// The corners ran clockwise (a negative signed area) when the place was picked. A REVERSE
    /// and a MIRROR both turn it round; a stretch does not.
    pub clockwise: bool,
}

impl FrameEdge {
    /// The most corners an edge is stored for: the record writes the count as an Integer16.
    pub const MAX_CORNERS: usize = i16::MAX as usize;

    /// The edge in the outline of the same corners in the opposite order (REVERSE): the same
    /// segment, run the other way, in an outline that runs the other way round.
    pub fn flipped(self) -> Self {
        let corners = usize::from(self.corners);
        Self {
            corners: self.corners,
            index: ((corners + corners - 2 - usize::from(self.index)) % corners) as u16,
            reversed: !self.reversed,
            clockwise: !self.clockwise,
        }
    }

    /// Whether the edge can be one of an outline of `corners` corners.
    fn is_valid(self) -> bool {
        self.corners >= 3 && self.index < self.corners && usize::from(self.corners) <= Self::MAX_CORNERS
    }
}

/// Where the level mark of a slab stands on its plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MarkSpot {
    /// The default place: above the slab's thickness mark, found again on every
    /// regeneration, so it follows the slab through every edit.
    Centre,
    /// A place the engineer picked. It is stored against the slab, not in the drawing's
    /// coordinates, so a move, rotation, copy, mirror, reverse, scale or grip edit of the
    /// outline keeps it where the slab carries it: `u` along the slab's frame edge and
    /// `v` across it, into the slab, both from the slab's enclosed centroid and as
    /// fractions of that edge's length (see `modules::structure::level::LevelFrame`).
    At { u: f64, v: f64, edge: FrameEdge },
}

/// A slab's level relative to the floor: how far its top is above (+) or below (-) the
/// floor top, in cm, and where its mark stands. A slab below the floor is drawn as a sunk
/// slab (a hatch, when it is solid or flat) and its level is written on the plan.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlabLevel {
    pub cm: f64,
    pub spot: MarkSpot,
}

impl SlabLevel {
    /// The level in metres, the unit the engineer reads and types it in. Compare levels
    /// by this and not by the derived equality, which includes the mark's place.
    pub fn metres(&self) -> f64 {
        self.cm / 100.0
    }
}

/// A structural object and the data that defines it. Sizes are centimetres.
#[derive(Debug, Clone, PartialEq)]
pub enum StructKind {
    ColumnGroup,
    Column {
        width_cm: f64,
        depth_cm: f64,
        state: ColumnState,
        /// The reinforcement the engineer stated for this column, when they have
        /// ([`ColumnBars`]); `None` is not set, and is stored as a column always was.
        rebar: Option<ColumnBars>,
    },
    Beam {
        width_cm: f64,
        depth_cm: f64,
        kind: BeamKind,
        /// The part of an inverted beam above the slab top, in cm: more than 0 and
        /// at most the depth. It is 0 for every other kind.
        upper_cm: f64,
        /// The bars the engineer or the schedule stated for this beam type ([`BeamBars`]);
        /// `None` is not set, and is stored as a beam always was.
        rebar: Option<BeamBars>,
    },
    Slab {
        slab_type: SlabType,
        thickness_cm: f64,
        band_cm: f64,
        /// The thickness of the concrete topping over the ribs of a hollow slab, in cm:
        /// more than 0 and less than `thickness_cm`, so the rib depth under it is
        /// `thickness_cm - topping_cm` ([`rib_depth_cm`]) and is not stored. A solid or
        /// flat slab has no topping; it keeps the value as stored data, like the rib
        /// type, and only that it is a length ([`checked_topping`]).
        topping_cm: f64,
        /// The rib type, when the slab has one. A solid or flat slab keeps it as
        /// stored data but draws nothing for it.
        rib: Option<RibSpec>,
        /// The level of the slab relative to the floor, when it has one. A level of 0 is
        /// no level ([`StructKind::normalized`]).
        level: Option<SlabLevel>,
    },
    Wall {
        thickness_cm: f64,
        state: ColumnState,
    },
    Opening,
    /// An isolated rectangular footing (SD1 step 5a): the reinforced footing `width_cm` (B, along the
    /// first edge of its outline) by `length_cm` (L, across it) and `depth_cm` deep, on a plain
    /// concrete (PC) base that projects `pc_projection_cm` beyond the footing on each side and is
    /// `pc_thickness_cm` thick, at the level `founding_m` (the top of the reinforced footing, T.O.F, in metres;
    /// its underside is `founding_m` minus `depth_cm`, the PC's underside a PC thickness lower; the engineer,
    /// 2026-11-17), or at
    /// the project's founding level of the floors table when that is `None`. The name is the type
    /// the engineer calls it (F1, F2). The projection and the PC thickness may be 0 (no PC base).
    /// Which columns it carries is read from where they stand, not stored. Its reinforcement `bars`
    /// (SD1 step 5b) is `None` until the engineer gives it.
    Footing {
        width_cm: f64,
        length_cm: f64,
        depth_cm: f64,
        pc_projection_cm: f64,
        pc_thickness_cm: f64,
        name: String,
        founding_m: Option<f64>,
        bars: Option<FootingBars>,
        /// The outline of a footing that is not a rectangle: its corners in cm from the lower-left corner of the
        /// outline's box, counter-clockwise, x along B (the direction of the outline's first edge) and y across it
        /// ([`super::footing_shape`]). `None` is the rectangle `width_cm` x `length_cm`; with a polygon those two are the
        /// box's own size and follow the polygon ([`StructKind::normalized`]).
        polygon: Option<Vec<[f64; 2]>>,
    },
}

/// A footing's mesh in one direction (SD1 step 5b): the bar diameter and the spacing of its bars,
/// both in mm, written `T16@150`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootingMesh {
    pub diameter_mm: f64,
    pub spacing_mm: f64,
}

/// The shape of a footing's mesh bars as the engineer chooses it: `Auto` leaves it to the rule of
/// the footing detail (an L bar when the straight length from the column face develops the bar,
/// else a U; ECP 203-2025 4-2-5-1, ACI 318-25 25.4.2, [`super::foot_detail`]); `L` and `U` make
/// every mesh bar of the footing that shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FootingBarShape {
    #[default]
    Auto,
    L,
    U,
}

impl FootingBarShape {
    pub const ALL: [Self; 3] = [Self::Auto, Self::L, Self::U];

    /// `Auto`, `L` or `U`.
    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::L => "L",
            Self::U => "U",
        }
    }

    /// The shape typed as [`Self::label`] shows it, in any case; empty text is `Auto`.
    pub fn parse(text: &str) -> Result<Self, String> {
        let typed = text.trim();
        Self::ALL
            .into_iter()
            .find(|shape| shape.label().eq_ignore_ascii_case(typed))
            .or_else(|| typed.is_empty().then_some(Self::Auto))
            .ok_or_else(|| format!("\"{typed}\" is not a bar shape: type Auto, L or U."))
    }

    /// The stored code of a chosen shape; `Auto` is not stored.
    fn code(self) -> Option<i16> {
        match self {
            Self::Auto => None,
            Self::L => Some(1),
            Self::U => Some(2),
        }
    }

    fn from_code(code: i16) -> Option<Self> {
        match code {
            1 => Some(Self::L),
            2 => Some(Self::U),
            _ => None,
        }
    }
}

/// A footing's reinforcement (SD1 step 5b): the bottom mesh of the bars along B and of the bars
/// along L, the top mesh in the same order when the footing has one, the cover under the
/// bottom mesh in mm, the shape of the mesh bars the engineer chose ([`FootingBarShape`]) and the
/// diameter of the perimeter tie, when the footing has one: ONE closed tie lying flat at the top
/// of the footing's bars, around the whole footing (the engineer 2026-11-20; sized and cut in
/// [`super::foot_detail`]). `None` is no perimeter tie. `tie_split` is the engineer's option to cut
/// that tie in two bars when it is longer than a stock bar (2026-11-20); it means nothing without a
/// tie, so a footing with no tie diameter never keeps it ([`checked_footing_bars`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootingBars {
    pub bottom: [FootingMesh; 2],
    pub top: Option<[FootingMesh; 2]>,
    pub cover_mm: f64,
    pub shape: FootingBarShape,
    pub tie_mm: Option<f64>,
    pub tie_split: bool,
}

/// The cover under a footing's bottom mesh a new reinforcement takes, mm: 75 under ECP, his to
/// change (the engineer 2026-11-13, DECISIONS.md).
pub const DEFAULT_FOOTING_COVER_MM: f64 = 75.0;

impl FootingMesh {
    /// `T16@150` (the letter may be T, Y or left out; spaces are ignored): the diameter and the
    /// spacing in mm, checked by [`checked_footing_mesh`]. Read by the one bar reader
    /// ([`super::plan_text::parse_bars`]), taken only in two forms: `T16@150` (no count, no other
    /// diameter sign, one spacing with nothing after it, no unit word: a mesh is typed in mm, so its
    /// only letter is its sign), or the Egyptian per-metre form, a count of bars to the metre of
    /// width (`6T14/m`, `6∅14/M`, `6 Φ 14 / m`), whose spacing is 1000 / the count (the engineer
    /// 2026-11-22); a count of 6 gives 166.7 mm.
    pub fn parse(text: &str) -> Result<Self, String> {
        let compact: String = text.chars().filter(|c| !c.is_whitespace()).collect();
        let refused = || {
            format!(
                "\"{}\" is not a mesh: type the bar diameter and spacing in mm, as T16@150.",
                text.trim()
            )
        };
        let bars = super::plan_text::parse_bars(&compact).map_err(|_| refused())?;
        let letters = compact.chars().filter(|c| c.is_alphabetic()).count();
        if let Some(spacing) = Self::per_metre_spacing(&bars) {
            // The sign (no other word is left: the reader put every other word in `words`).
            if !matches!(bars.sign.as_str(), "T" | "Y" | "\u{03A6}") {
                return Err(refused());
            }
            return checked_footing_mesh(Self {
                diameter_mm: bars.diameter,
                spacing_mm: spacing,
            })
            .map_err(|error| error.to_string());
        }
        let spacing = match bars.spacing {
            Some(spacing)
                if bars.closed.is_none()
                    && bars.count.is_none()
                    && !bars.dash
                    && !bars.per_metre
                    && bars.second_spacing.is_none()
                    && bars.words.is_empty()
                    && letters == bars.sign.chars().count()
                    && matches!(bars.sign.as_str(), "" | "T" | "Y") =>
            {
                spacing
            }
            _ => return Err(refused()),
        };
        checked_footing_mesh(Self {
            diameter_mm: bars.diameter,
            spacing_mm: spacing,
        })
        .map_err(|error| error.to_string())
    }

    /// The spacing a per-metre text gives, mm: a count of bars to the metre and a diameter, with no
    /// spacing, no zone pair, no closed-tie count, no dash and no word besides the metre mark.
    pub fn per_metre_spacing(bars: &super::plan_text::Bars) -> Option<f64> {
        let count = bars.count.filter(|count| *count >= 1)?;
        (bars.per_metre
            && bars.spacing.is_none()
            && bars.second_spacing.is_none()
            && bars.closed.is_none()
            && !bars.dash
            && bars.words.is_empty())
        .then(|| 1000.0 / f64::from(count))
    }

    /// The count of bars to the metre a spacing is written as, when it is not a whole number of mm
    /// but exactly 1000 over a whole count (166.7 mm is 6 to the metre); `None` for every whole spacing.
    pub fn bars_per_metre(spacing_mm: f64) -> Option<u32> {
        if !spacing_mm.is_finite() || spacing_mm <= 0.0 || spacing_mm == spacing_mm.round() {
            return None;
        }
        let count = (1000.0 / spacing_mm).round();
        ((1000.0 / count - spacing_mm).abs() < 1e-9 && count >= 1.0).then_some(count as u32)
    }

    /// `T16@150`, or `6T14/m` when the spacing is a whole count of bars to the metre that is not a whole mm.
    pub fn text(self) -> String {
        match Self::bars_per_metre(self.spacing_mm) {
            Some(count) => format!("{count}T{}/m", self.diameter_mm),
            None => format!("T{}@{}", self.diameter_mm, self.spacing_mm),
        }
    }
}

impl FootingBars {
    /// The meshes of a text, cut at each `/` that separates them; the `/` of a per-metre mark
    /// (`6T14/m`: a `/` followed by `m`, `M`, `L` or `م` and then a space, a `/` or the end) is part of
    /// its mesh.
    fn split_meshes(text: &str) -> Vec<&str> {
        let chars: Vec<(usize, char)> = text.char_indices().collect();
        let mut parts = Vec::new();
        let mut from = 0;
        for (index, (at, ch)) in chars.iter().enumerate() {
            if *ch != '/' {
                continue;
            }
            let mut next = index + 1;
            while chars.get(next).is_some_and(|(_, c)| c.is_whitespace()) {
                next += 1;
            }
            let metre = matches!(chars.get(next), Some((_, 'm' | 'M' | 'L' | '\u{0645}')))
                && chars.get(next + 1).map_or(true, |(_, c)| c.is_whitespace() || *c == '/');
            if !metre {
                parts.push(&text[from..*at]);
                from = at + 1;
            }
        }
        parts.push(&text[from..]);
        parts
    }

    /// The text of a mesh's two directions: one mesh when both are the same (`T16@150`), else the
    /// mesh along B, then along L (`T16@150 / T14@200`).
    pub fn meshes_text(meshes: [FootingMesh; 2]) -> String {
        if meshes[0] == meshes[1] {
            meshes[0].text()
        } else {
            format!("{} / {}", meshes[0].text(), meshes[1].text())
        }
    }

    /// The meshes typed as [`Self::meshes_text`] shows them; empty text is none.
    pub fn parse_meshes(text: &str) -> Result<Option<[FootingMesh; 2]>, String> {
        if text.trim().is_empty() {
            return Ok(None);
        }
        let parts: Vec<&str> = Self::split_meshes(text);
        match parts[..] {
            [both] => {
                let mesh = FootingMesh::parse(both)?;
                Ok(Some([mesh, mesh]))
            }
            [along_b, along_l] => Ok(Some([FootingMesh::parse(along_b)?, FootingMesh::parse(along_l)?])),
            _ => Err(format!(
                "\"{}\" is not a mesh: type one mesh (T16@150) or the mesh along B, then along L (T16@150 / T14@200).",
                text.trim()
            )),
        }
    }

    /// A cover typed in mm (`75`, `75mm`); checked with the reinforcement ([`checked_footing_bars`]).
    pub fn parse_cover(typed: &str) -> Result<f64, String> {
        let trimmed = typed.trim();
        let digits = trimmed.strip_suffix("mm").unwrap_or(trimmed).trim();
        super::units::parse_number(digits)
            .ok_or_else(|| format!("The cover must be a number of mm (got \"{trimmed}\")."))
    }

    /// A perimeter tie's bar diameter typed in mm (`12`, `T12`, `12mm`); empty is no tie. Checked with
    /// the reinforcement ([`checked_footing_bars`]).
    pub fn parse_tie(typed: &str) -> Result<Option<f64>, String> {
        let trimmed = typed.trim();
        if trimmed.is_empty() {
            return Ok(None);
        }
        let digits = trimmed.strip_suffix("mm").unwrap_or(trimmed).trim();
        let digits = digits.strip_prefix(['T', 't', 'Y', 'y']).unwrap_or(digits).trim();
        super::units::parse_number(digits)
            .map(Some)
            .ok_or_else(|| format!("The perimeter tie must be a bar diameter in mm, as 12 or T12 (got \"{trimmed}\")."))
    }

    /// Whether the perimeter tie is cut in two bars, typed as `Yes` or `No` (also `Y`, `N`, `true`, `false`, `1`, `0`);
    /// empty is no. Without a tie diameter the value is dropped with the reinforcement ([`checked_footing_bars`]).
    pub fn parse_tie_split(typed: &str) -> Result<bool, String> {
        match typed.trim().to_lowercase().as_str() {
            "" | "no" | "n" | "false" | "0" => Ok(false),
            "yes" | "y" | "true" | "1" => Ok(true),
            other => Err(format!("The perimeter tie in two bars must be Yes or No (got \"{other}\").")),
        }
    }

    /// `Yes` or `No`: how a perimeter tie's option to be cut in two bars is shown ([`Self::parse_tie_split`] reads it back).
    pub fn tie_split_label(split: bool) -> &'static str {
        if split {
            "Yes"
        } else {
            "No"
        }
    }

    /// The reinforcement the footing types window and its preview give as text: the bottom and top
    /// meshes ([`Self::parse_meshes`]; an empty bottom mesh is no reinforcement, and then the other
    /// texts are ignored), the cover ([`Self::parse_cover`]; empty is [`DEFAULT_FOOTING_COVER_MM`]), the
    /// shape ([`FootingBarShape::parse`]), the perimeter tie's diameter ([`Self::parse_tie`]; empty is
    /// no tie) and whether that tie is cut in two bars (`tie_split`; dropped when there is no tie). The
    /// result is checked ([`checked_footing_bars`]).
    pub fn from_texts(
        bottom: &str,
        top: &str,
        cover: &str,
        shape: &str,
        tie: &str,
        tie_split: bool,
    ) -> Result<Option<Self>, String> {
        let Some(bottom) = Self::parse_meshes(bottom)? else {
            return Ok(None);
        };
        let bars = Self {
            bottom,
            top: Self::parse_meshes(top)?,
            cover_mm: if cover.trim().is_empty() { DEFAULT_FOOTING_COVER_MM } else { Self::parse_cover(cover)? },
            shape: FootingBarShape::parse(shape)?,
            tie_mm: Self::parse_tie(tie)?,
            tie_split,
        };
        checked_footing_bars(bars).map(Some).map_err(|error| error.to_string())
    }
}

/// A whole number of mm from `low` to `high`, or the error naming `what`. These are the bounds a
/// typed value is believed within, not a code's limits.
fn whole_mm(what: &'static str, value: f64, low: f64, high: f64) -> Result<f64, StructError> {
    if value.is_finite() && value == value.round() && (low..=high).contains(&value) {
        Ok(value)
    } else {
        Err(StructError::InvalidFootingBars { what, value })
    }
}

/// A footing mesh with a whole bar diameter of 6 to 50 mm and a spacing of 50 to 1000 mm that is whole or
/// is 1000 over a whole count of bars to the metre.
pub fn checked_footing_mesh(mesh: FootingMesh) -> Result<FootingMesh, StructError> {
    Ok(FootingMesh {
        diameter_mm: whole_mm("bar diameter (mm)", mesh.diameter_mm, 6.0, 50.0)?,
        spacing_mm: if FootingMesh::bars_per_metre(mesh.spacing_mm).is_some() && (50.0..=1000.0).contains(&mesh.spacing_mm) {
            mesh.spacing_mm
        } else {
            whole_mm("bar spacing (mm)", mesh.spacing_mm, 50.0, 1000.0)?
        },
    })
}

/// A footing's reinforcement whose meshes are checked ([`checked_footing_mesh`]), whose cover is
/// a whole 20 to 200 mm and whose perimeter tie, when it has one, is a whole 6 to 50 mm bar; the
/// option to cut the tie in two bars is kept only with a tie.
pub fn checked_footing_bars(bars: FootingBars) -> Result<FootingBars, StructError> {
    let both = |meshes: [FootingMesh; 2]| -> Result<[FootingMesh; 2], StructError> {
        Ok([checked_footing_mesh(meshes[0])?, checked_footing_mesh(meshes[1])?])
    };
    Ok(FootingBars {
        bottom: both(bars.bottom)?,
        top: match bars.top {
            Some(top) => Some(both(top)?),
            None => None,
        },
        cover_mm: whole_mm("cover (mm)", bars.cover_mm, 20.0, 200.0)?,
        shape: bars.shape,
        tie_mm: match bars.tie_mm {
            Some(tie) => Some(whole_mm("perimeter tie diameter (mm)", tie, 6.0, 50.0)?),
            None => None,
        },
        tie_split: bars.tie_split && bars.tie_mm.is_some(),
    })
}

/// What a `TYREX_STRUCT` record describes.
#[derive(Debug, Clone, PartialEq)]
pub enum StructRecord {
    /// A structural object the engineer drew.
    Object(StructKind),
    /// A drawing-only piece that belongs to the object `parent`.
    Piece { part: PieceKind, parent: Handle },
}

/// Why a structural record cannot be written or read.
#[derive(Debug, Clone, PartialEq)]
pub enum StructError {
    /// A size that is not a finite length from [`MIN_SIZE_CM`] to [`MAX_SIZE_CM`],
    /// in centimetres.
    InvalidSize { name: &'static str, value: f64 },
    /// A slab level that is not a finite number of centimetres within [`MAX_LEVEL_CM`]
    /// of the floor.
    InvalidLevel { value: f64 },
    /// A topping that is not a finite thickness of more than 0 (at most
    /// [`MAX_SIZE_CM`]), in centimetres.
    InvalidTopping { value: f64 },
    /// A topping of a hollow slab that is not less than the slab thickness, both in cm:
    /// the ribs under it would have no depth.
    ToppingTooThick { topping: f64, thickness: f64 },
    /// A size finer than [`SIZE_STEP_CM`]: it would not equal the size its layer
    /// name shows.
    FineSize { name: &'static str, value: f64 },
    /// An inverted beam whose upper part is higher than the beam itself, both in cm.
    UpperTooHigh { upper: f64, depth: f64 },
    /// Column reinforcement that breaks a sanity rule ([`ColumnBars::problems`]); the text
    /// names the field.
    InvalidRebar(String),
    /// A record written by a newer format than this build reads.
    NewerVersion(i16),
    /// A payload that is not a complete record of a known kind.
    Malformed,
    /// The reason a style, linetype or pattern could not be applied.
    Style(String),
    /// A drawing piece that does not name the object it belongs to.
    NoParent,
    /// The handle names no entity in this drawing.
    NoEntity,
    /// The entity carries no structural record.
    NoRecord,
    /// The drawing has no length units, so a size in centimetres has no
    /// length in it.
    UnitlessDrawing,
    /// The outline of a structural object is not the closed rectangle its
    /// record describes.
    NotARectangle,
    /// A catalogue hatch pattern a structural state is drawn with is missing.
    MissingPattern(&'static str),
    /// A slab's solid band and ribs could not be drawn, so the slab is drawn
    /// without them. The reason is the inset's own.
    BandNotDrawn(String),
    /// A slab boundary that encloses no area, so its mark has no centre.
    NoArea,
    /// A straight polygon operation could not produce valid boundary rings.
    Polygon(String),
    /// A wall centreline that is not at least two distinct finite points (three
    /// to close), so it has no band to draw.
    BadCentreline,
    /// A wall corner the band cannot be mitred at: the centreline turns back on
    /// itself, or a segment is too short for the corners it carries.
    UnmitredCorner,
    /// A wall thinner than the least thickness a wall is drawn at.
    ThinWall,
    /// A footing name that is empty, longer than [`MAX_FOOTING_NAME_CHARS`] or not printable text.
    InvalidFootingName,
    /// A footing's bar diameter, bar spacing or cover outside what a footing is drawn with.
    InvalidFootingBars { what: &'static str, value: f64 },
    /// A footing's founding level that is not a finite number of metres within
    /// [`MAX_FOUNDING_M`] of zero.
    InvalidFounding { value: f64 },
    /// A wall whose centreline has no outline to draw at its thickness.
    NoOutline,
    /// A wall whose centreline has arcs. Its outline is drawn from straight
    /// segments only, so it is not straightened silently.
    CurvedCentreline,
    /// A slab whose boundary has arcs. Its band and ribs are drawn from straight
    /// edges only, so it is not straightened silently.
    CurvedBoundary,
    /// A closed core thicker than its clear inside: its inner outline would
    /// invert.
    InvertedCore,
    /// A drawing piece of a structural object that the drawing refused to add.
    PieceRefused,
    /// A wall whose parts come closer than its thickness: its band would overlap
    /// itself, which the kernel cannot outline.
    SelfOverlap,
}

impl std::fmt::Display for StructError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::InvalidSize { name: "Band", value } => write!(
                f,
                "Band must be a finite length in centimetres, more than 0 and at most 300 (got {}).",
                value_text(*value)
            ),
            Self::InvalidSize { name, value } => write!(
                f,
                "{name} must be a finite length in centimetres, from {} to {} (got {}).",
                size_text(MIN_SIZE_CM),
                size_text(max_size_cm(name)),
                value_text(*value)
            ),
            Self::InvalidLevel { value } => write!(
                f,
                "The slab level must be a number of metres from -{} to {} (got {}).",
                size_text(MAX_LEVEL_CM / 100.0),
                size_text(MAX_LEVEL_CM / 100.0),
                value_text(*value / 100.0)
            ),
            Self::InvalidTopping { value } => write!(
                f,
                "Topping must be a finite thickness in centimetres, more than 0 and at most {} (got {}).",
                size_text(MAX_SIZE_CM),
                value_text(*value)
            ),
            Self::ToppingTooThick { topping, thickness } => write!(
                f,
                "Topping {} cm must be less than the slab thickness {} cm: the rib depth is the thickness minus the topping.",
                value_text(*topping),
                value_text(*thickness)
            ),
            Self::FineSize { name, value } => write!(
                f,
                "{name} {} cm is not a whole multiple of {} cm: sizes are whole {} cm steps.",
                value_text(*value),
                size_text(SIZE_STEP_CM),
                size_text(SIZE_STEP_CM)
            ),
            Self::UpperTooHigh { upper, depth } => write!(
                f,
                "Upper height {} cm exceeds the depth {} cm.",
                value_text(*upper),
                value_text(*depth)
            ),
            Self::InvalidRebar(reason) => f.write_str(reason),
            Self::NewerVersion(version) => write!(
                f,
                "Structural record format {version} is newer than this version reads ({MAX_FORMAT_VERSION})."
            ),
            Self::Malformed => f.write_str("The structural record is damaged or incomplete."),
            Self::Style(message) => f.write_str(message),
            Self::NoParent => {
                f.write_str("A structural drawing piece must name the object it belongs to.")
            }
            Self::NoEntity => f.write_str("The entity is not in this drawing."),
            Self::NoRecord => f.write_str("The entity has no structural record."),
            Self::UnitlessDrawing => f.write_str(
                "The drawing has no length units; set UNITS to metres, centimetres or millimetres.",
            ),
            Self::NotARectangle => {
                f.write_str("The structural object's outline is not a closed rectangle.")
            }
            Self::MissingPattern(name) => {
                write!(f, "The hatch pattern {name} is not in the catalogue.")
            }
            Self::BandNotDrawn(reason) => write!(
                f,
                "The slab is drawn without its solid band and ribs: {reason}."
            ),
            Self::NoArea => f.write_str("The slab boundary encloses no area."),
            Self::Polygon(reason) => f.write_str(reason),
            Self::BadCentreline => f.write_str(
                "A wall needs a centreline of at least two distinct points, or three to close it.",
            ),
            Self::UnmitredCorner => f.write_str(
                "A wall corner is too sharp to mitre: the centreline turns back on itself, or a segment is too short for the corners it carries. Move that point.",
            ),
            Self::ThinWall => f.write_str("A wall must be at least 1 cm thick."),
            Self::InvalidFootingBars { what, value } => {
                write!(f, "Footing {what} {value} is out of range.")
            }
            Self::InvalidFootingName => write!(
                f,
                "A footing name must be 1 to {MAX_FOOTING_NAME_CHARS} printable characters."
            ),
            Self::InvalidFounding { value } => write!(
                f,
                "The founding level must be a number of metres from -{} to {} (got {}).",
                size_text(MAX_FOUNDING_M),
                size_text(MAX_FOUNDING_M),
                value_text(*value)
            ),
            Self::NoOutline => f.write_str(
                "The wall has no outline to draw at this thickness: its centreline is too thin or degenerate.",
            ),
            Self::CurvedCentreline => f.write_str(
                "A wall centreline with arcs cannot be regenerated yet: redraw it with straight segments.",
            ),
            Self::CurvedBoundary => f.write_str(
                "A slab boundary with arcs cannot be regenerated yet: redraw it with straight segments.",
            ),
            Self::InvertedCore => f.write_str(
                "The wall is thicker than the clear inside of the core, so its inner outline would invert. Make the wall thinner or the core larger.",
            ),
            Self::PieceRefused => f.write_str(
                "A drawing piece of the object could not be added to the drawing.",
            ),
            Self::SelfOverlap => f.write_str(
                "A wall whose parts come closer than its thickness would overlap itself, which cannot be outlined yet. Move the parts apart or make the wall thinner.",
            ),
        }
    }
}

impl std::error::Error for StructError {}

/// The least width, depth or thickness an object is drawn at, in cm.
pub const MIN_SIZE_CM: f64 = 1.0;
/// The greatest width, depth or thickness an object is drawn at, in cm.
pub const MAX_SIZE_CM: f64 = 1000.0;
/// The greatest length of a footing, in cm: a strip or combined footing runs along a row of columns, far past
/// [`MAX_SIZE_CM`] (its bars past a 12 m stock bar are lapped, `foot_detail::STOCK_MM`).
pub const MAX_FOOTING_LENGTH_CM: f64 = 10000.0;
/// Sizes are whole multiples of this, in cm, so the size a layer name shows
/// (`B 30.5x70`, `Solid 12.5`) is always the size the record stores.
pub const SIZE_STEP_CM: f64 = 0.1;
/// How far a typed or stored size may stand off a whole multiple of
/// [`SIZE_STEP_CM`] and still be that multiple. It covers the rounding of an
/// evaluated expression such as `30.1+0.2` (a few ulps, about 1e-14), with a
/// millionth of a centimetre to spare, and is far below half a step, so a size
/// that is genuinely off the step (29.97) is never taken for one. A size measured
/// from drawn geometry carries more noise than that and has its own tolerance,
/// [`MEASURED_NOISE_CM`].
const SIZE_NOISE_CM: f64 = 1.0e-6;

/// `value` snapped to the tenth it is within [`SIZE_NOISE_CM`] of, else `value`
/// as it is. Tenths over ten is the double nearest the decimal the engineer
/// typed, which tenths times 0.1 is not always.
fn snapped(value: f64) -> f64 {
    let exact = (value * 10.0).round() / 10.0;
    if (value - exact).abs() <= SIZE_NOISE_CM {
        exact
    } else {
        value
    }
}

/// The greatest size named `name`, in cm: [`MAX_FOOTING_LENGTH_CM`] for a footing's L, else [`MAX_SIZE_CM`].
fn max_size_cm(name: &str) -> f64 {
    if name == "Footing L" {
        MAX_FOOTING_LENGTH_CM
    } else {
        MAX_SIZE_CM
    }
}

/// `value` as a size in centimetres: finite, from [`MIN_SIZE_CM`] to
/// [`MAX_SIZE_CM`], and a multiple of [`SIZE_STEP_CM`]; else an error naming
/// `name`. A value within [`SIZE_NOISE_CM`] of a multiple is that multiple, which
/// is what is returned, so a typed `30.1` is stored as exactly 30.1 and a measured
/// 35.00000034 as 35. The value is snapped first and the snapped size is range
/// checked, so 0.9999999999999999 is 1 and 1000.0000000000002 is 1000.
pub fn checked_size(name: &'static str, value: f64) -> Result<f64, StructError> {
    let exact = snapped(value);
    if !(exact.is_finite() && (MIN_SIZE_CM..=max_size_cm(name)).contains(&exact)) {
        return Err(StructError::InvalidSize { name, value });
    }
    if exact != (exact * 10.0).round() / 10.0 {
        return Err(StructError::FineSize { name, value });
    }
    Ok(exact)
}

/// How far a size measured from drawn geometry (Convert) may stand off a tenth and
/// still be that tenth: 0.01 mm, the noise a drawing's coordinates carry. Ibrahim's
/// ETABS sample has columns up to 3e-5 cm off (84.99997085712323 for 85). Typed and
/// stored sizes keep the much tighter [`SIZE_NOISE_CM`].
pub const MEASURED_NOISE_CM: f64 = 1.0e-3;

/// A size measured from drawn geometry (Convert), as the nearest whole
/// [`SIZE_STEP_CM`] with half rounding up, and whether that moved it: `false` when
/// the measure is already a tenth within [`MEASURED_NOISE_CM`] (the tenth is the
/// size, and the geometry is kept as drawn), `true` when it was rounded (`29.97`
/// is `30.0`). The size is range checked like any size; an error names the
/// measured value.
pub fn rounded_size(name: &'static str, measured: f64) -> Result<(f64, bool), StructError> {
    let tenth = (measured * 10.0).round() / 10.0;
    let on_step = (measured - tenth).abs() <= MEASURED_NOISE_CM;
    let (size, moved) = if !measured.is_finite() {
        (measured, false)
    } else if on_step {
        (tenth, false)
    } else {
        // Half a step up. The allowance, in tenths, is the rounding of the
        // product, so a measured 29.95 that reads 29.949999999999996 goes up as
        // the decimal it means does.
        (
            (measured * 10.0 + 0.5 + SIZE_NOISE_CM * 10.0).floor() / 10.0,
            true,
        )
    };
    checked_size(name, size)
        .map(|size| (size, moved))
        .map_err(|error| match error {
            StructError::InvalidSize { name, .. } => StructError::InvalidSize {
                name,
                value: measured,
            },
            other => other,
        })
}

/// `value`, a slab level in centimetres, as the level that is stored: finite, within
/// [`MAX_LEVEL_CM`] of the floor and snapped to the nearest 0.1 cm (1 mm), which is the
/// step of every other length in the record. A level that snaps to 0 is 0.
pub fn checked_level(value: f64) -> Result<f64, StructError> {
    if !value.is_finite() {
        return Err(StructError::InvalidLevel { value });
    }
    let snapped = (value * 10.0).round() / 10.0;
    if snapped.abs() > MAX_LEVEL_CM {
        return Err(StructError::InvalidLevel { value });
    }
    // No negative zero: a level that rounds to nothing is exactly 0.
    Ok(if snapped == 0.0 { 0.0 } else { snapped })
}

/// `value`, the topping of a slab of `thickness_cm`, as the topping that is stored: a
/// finite thickness of more than 0 and at most [`MAX_SIZE_CM`], a whole multiple of
/// [`SIZE_STEP_CM`] (so the rib depth under it is one too), and for a `hollow` slab less
/// than the thickness. The range is the rule of the drawing tool, not a clause of ACI
/// 318-25 (no clause was verified for it): a minimum topping of joist construction, if the
/// code sets one, is a design check that is not made here. A value
/// within [`SIZE_NOISE_CM`] of a multiple is that multiple.
pub fn checked_topping(value: f64, thickness_cm: f64, hollow: bool) -> Result<f64, StructError> {
    let exact = snapped(value);
    if !(exact.is_finite() && exact > 0.0 && exact <= MAX_SIZE_CM) {
        return Err(StructError::InvalidTopping { value });
    }
    if exact != (exact * 10.0).round() / 10.0 {
        return Err(StructError::FineSize {
            name: "Topping",
            value,
        });
    }
    if hollow && exact >= thickness_cm {
        return Err(StructError::ToppingTooThick {
            topping: exact,
            thickness: thickness_cm,
        });
    }
    Ok(exact)
}

/// The rib depth under the topping of a hollow slab, in cm: the thickness minus the
/// topping, on the tenths both are (so `32 - 7` is exactly 25).
pub fn rib_depth_cm(thickness_cm: f64, topping_cm: f64) -> f64 {
    ((thickness_cm * 10.0).round() - (topping_cm * 10.0).round()) / 10.0
}

/// A stored mark offset: finite and within the bound (anything else is a damaged record);
/// kept to a millionth of the slab's longest edge, which is far finer than a drawing can
/// show.
fn checked_fraction(value: f64) -> Result<f64, StructError> {
    if !value.is_finite() || value.abs() > MAX_SPOT_FRACTION {
        return Err(StructError::Malformed);
    }
    let rounded = (value * 1.0e6).round() / 1.0e6;
    Ok(if rounded == 0.0 { 0.0 } else { rounded })
}

/// A stored frame edge: its index inside its corner count, and a count that fits the record.
fn checked_edge(edge: FrameEdge) -> Result<FrameEdge, StructError> {
    if edge.is_valid() {
        Ok(edge)
    } else {
        Err(StructError::Malformed)
    }
}

/// The text of a level on the plan: always in metres, whatever unit the other labels are
/// written in (a level is read against the floor in metres), with its sign, two decimals
/// and a third only when the level needs it (`-0.30`, `+0.15`, `-0.125`). Never called
/// for a level of 0, which is no level.
pub(crate) fn level_text(cm: f64) -> String {
    let millimetres = (cm * 10.0).round() as i64;
    let sign = if millimetres < 0 { '-' } else { '+' };
    let magnitude = millimetres.unsigned_abs();
    let (whole, part) = (magnitude / 1000, magnitude % 1000);
    if part % 10 == 0 {
        format!("{sign}{whole}.{:02}", part / 10)
    } else {
        format!("{sign}{whole}.{part:03}")
    }
}

/// Whether `layer` is the layer the piece `part` is drawn on. Layer names are
/// not case sensitive in a drawing (the layer table normalises them).
pub fn is_piece_layer(layer: &str, part: PieceKind) -> bool {
    codec::tables::normalize_name(layer)
        == codec::tables::normalize_name(crate::structural::piece_layer(part))
}

/// The longest footing name, in characters.
pub const MAX_FOOTING_NAME_CHARS: usize = 24;
/// The largest founding level either side of zero, in metres: a typing slip, not a building.
/// The same bound the floors table keeps for its levels (`floors::MAX_LEVEL_M`).
pub const MAX_FOUNDING_M: f64 = 1000.0;

/// A footing name: trimmed, 1 to [`MAX_FOOTING_NAME_CHARS`] characters, none of them a control
/// character.
pub fn checked_footing_name(name: &str) -> Result<String, StructError> {
    let name = name.trim();
    if name.is_empty()
        || name.chars().count() > MAX_FOOTING_NAME_CHARS
        || name.chars().any(char::is_control)
    {
        return Err(StructError::InvalidFootingName);
    }
    Ok(name.to_owned())
}

/// A founding level in metres: finite, within [`MAX_FOUNDING_M`] of zero, snapped to the nearest
/// millimetre (the step of every other length in the record). No negative zero.
pub fn checked_founding(value: f64) -> Result<f64, StructError> {
    if !value.is_finite() {
        return Err(StructError::InvalidFounding { value });
    }
    let snapped = (value * 1000.0).round() / 1000.0;
    if snapped.abs() > MAX_FOUNDING_M {
        return Err(StructError::InvalidFounding { value });
    }
    Ok(if snapped == 0.0 { 0.0 } else { snapped })
}

/// A length of a footing's plain concrete base in cm: 0 (none) or a size ([`checked_size`]).
pub fn checked_pc_length(name: &'static str, value: f64) -> Result<f64, StructError> {
    if value == 0.0 {
        return Ok(0.0);
    }
    checked_size(name, value)
}

/// The least thickness a wall is drawn at, in cm. Thinner walls have no band the
/// kernel can outline, so they are refused where they are typed or stored.
pub const MIN_WALL_THICKNESS_CM: f64 = MIN_SIZE_CM;

/// A wall thickness in centimetres: a size ([`checked_size`]) of at least
/// [`MIN_WALL_THICKNESS_CM`]; a positive thickness below it is a thin wall.
pub fn checked_wall_thickness(value: f64) -> Result<f64, StructError> {
    if value.is_finite() && value > 0.0 && snapped(value) < MIN_WALL_THICKNESS_CM {
        return Err(StructError::ThinWall);
    }
    checked_size("Thickness", value)
}

pub(crate) fn checked_band(value: f64) -> Result<f64, StructError> {
    if !value.is_finite() || value <= 0.0 || value > 300.0 {
        return Err(StructError::InvalidSize { name: "Band", value });
    }
    Ok(value)
}

/// A size for a message: plain digits in the range sizes live in, else in
/// scientific notation, so `1e308` is not 309 digits.
pub(crate) fn value_text(value: f64) -> String {
    if value.is_finite() && (1.0e-3..1.0e6).contains(&value.abs()) {
        size_text(value)
    } else if value == 0.0 {
        "0".to_owned()
    } else {
        format!("{value:e}")
    }
}

/// A size as layer names and the Properties panel show it: decimals only when
/// they are needed (`30`, `30.5`). A checked size ([`checked_size`]) is a multiple
/// of [`SIZE_STEP_CM`], so this text is exactly the size.
pub fn size_text(value: f64) -> String {
    let text = format!("{value:.6}");
    text.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// The depth of a beam the drawing does not give (the engineer, 2026-11-21: a beam whose depth no label, key or schedule gives is
/// converted with its depth unknown and completed later, never a blocking question): stored as 0, which no known depth can be
/// (the least is [`MIN_SIZE_CM`]). Only a beam may have it; a sheet, a quantity or an export that needs the depth leaves the beam
/// out and says so ([`depth_known`]).
pub const UNKNOWN_DEPTH_CM: f64 = 0.0;

/// Whether a beam's depth is known: it is not [`UNKNOWN_DEPTH_CM`]. A non-finite or negative depth is not known either (a record
/// with one is refused by [`StructKind::validate`]).
pub fn depth_known(depth_cm: f64) -> bool {
    depth_cm.is_finite() && depth_cm > 0.0
}

/// A beam's depth as a compact size shows it, `60` or `?` while it is unknown (`30x?`, the notation of the plan reading).
pub fn depth_text(depth_cm: f64) -> String {
    if depth_known(depth_cm) {
        size_text(depth_cm)
    } else {
        "?".to_owned()
    }
}

/// A beam's depth as a layer name carries it: the size, or `unknown` (a layer name may not hold a `?`).
pub fn depth_layer_text(depth_cm: f64) -> String {
    if depth_known(depth_cm) {
        size_text(depth_cm)
    } else {
        "unknown".to_owned()
    }
}

impl StructKind {
    /// Whether every size of this kind is a valid size: finite, from
    /// [`MIN_SIZE_CM`] to [`MAX_SIZE_CM`] and a whole multiple of
    /// [`SIZE_STEP_CM`] (a wall at least [`MIN_WALL_THICKNESS_CM`] thick).
    pub fn validate(&self) -> Result<(), StructError> {
        self.normalized().map(|_| ())
    }

    /// This kind with each size snapped to the tenth it stands within
    /// [`SIZE_NOISE_CM`] of ([`checked_size`]); the first invalid size is the error.
    pub fn normalized(&self) -> Result<Self, StructError> {
        Ok(match self {
            Self::Column {
                width_cm,
                depth_cm,
                state,
                rebar,
            } => Self::Column {
                width_cm: checked_size("Width", *width_cm)?,
                depth_cm: checked_size("Depth", *depth_cm)?,
                state: *state,
                rebar: match rebar {
                    Some(bars) => {
                        bars.validate().map_err(StructError::InvalidRebar)?;
                        Some(*bars)
                    }
                    None => None,
                },
            },
            Self::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                rebar,
            } => {
                let width_cm = checked_size("Width", *width_cm)?;
                // A beam's depth may be unknown ([`UNKNOWN_DEPTH_CM`]): exactly 0, never another size under the least.
                let depth_cm = if *depth_cm == UNKNOWN_DEPTH_CM {
                    UNKNOWN_DEPTH_CM
                } else {
                    checked_size("Depth", *depth_cm)?
                };
                Self::Beam {
                    width_cm,
                    depth_cm,
                    kind: *kind,
                    // Only an inverted beam has an upper part: 0 for every other kind,
                    // whatever was given.
                    upper_cm: if *kind == BeamKind::Inverted {
                        let upper = checked_size("Upper height", *upper_cm)?;
                        // The upper part is at most the depth: nothing to compare while the depth is unknown.
                        if depth_known(depth_cm) && upper > depth_cm {
                            return Err(StructError::UpperTooHigh {
                                upper,
                                depth: depth_cm,
                            });
                        }
                        upper
                    } else {
                        0.0
                    },
                    rebar: match rebar {
                        Some(bars) => {
                            bars.validate().map_err(StructError::InvalidRebar)?;
                            Some(*bars)
                        }
                        None => None,
                    },
                }
            }
            Self::Slab {
                slab_type,
                thickness_cm,
                band_cm,
                topping_cm,
                rib,
                level,
            } => {
                let thickness_cm = checked_size("Thickness", *thickness_cm)?;
                Self::Slab {
                slab_type: *slab_type,
                thickness_cm,
                band_cm: checked_band(*band_cm)?,
                topping_cm: checked_topping(*topping_cm, thickness_cm, slab_type.is_hollow())?,
                // A level of 0 is no level: it carries no mark and no sunk hatch. This is
                // the one place that is decided.
                level: match level {
                    Some(level) => {
                        let cm = checked_level(level.cm)?;
                        if cm == 0.0 {
                            None
                        } else {
                            Some(SlabLevel {
                                cm,
                                spot: match level.spot {
                                    MarkSpot::Centre => MarkSpot::Centre,
                                    MarkSpot::At { u, v, edge } => MarkSpot::At {
                                        u: checked_fraction(u)?,
                                        v: checked_fraction(v)?,
                                        edge: checked_edge(edge)?,
                                    },
                                },
                            })
                        }
                    }
                    None => None,
                },
                rib: match rib {
                    // A rib type with no name is no rib type: the slab is plain, so
                    // it is stored (and read back) as a plain slab.
                    Some(rib) if !rib.name.trim().is_empty() => Some(RibSpec {
                        name: rib.name.clone(),
                        width_cm: checked_size("Rib width", rib.width_cm)?,
                        reinforcement: rib.reinforcement.clone(),
                    }),
                    _ => None,
                },
                }
            }
            Self::Wall {
                thickness_cm,
                state,
            } => Self::Wall {
                thickness_cm: checked_wall_thickness(*thickness_cm)?,
                state: *state,
            },
            Self::Opening => Self::Opening,
            Self::ColumnGroup => Self::ColumnGroup,
            Self::Footing {
                width_cm,
                length_cm,
                depth_cm,
                pc_projection_cm,
                pc_thickness_cm,
                name,
                founding_m,
                bars,
                polygon,
            } => {
                // The outline's box is the footing's B and L: the polygon wins over the sizes given with it.
                let shape = match polygon {
                    Some(points) => Some(checked_footing_polygon(points)?),
                    None => None,
                };
                let (width_cm, length_cm) = match &shape {
                    Some((width, length, _)) => (*width, *length),
                    None => (*width_cm, *length_cm),
                };
                Self::Footing {
                width_cm: checked_size("Footing B", width_cm)?,
                length_cm: checked_size("Footing L", length_cm)?,
                polygon: shape.and_then(|(_, _, points)| points),
                depth_cm: checked_size("Footing depth", *depth_cm)?,
                pc_projection_cm: checked_pc_length("PC projection", *pc_projection_cm)?,
                pc_thickness_cm: checked_pc_length("PC thickness", *pc_thickness_cm)?,
                name: checked_footing_name(name)?,
                founding_m: match founding_m {
                    Some(level) => Some(checked_founding(*level)?),
                    None => None,
                },
                bars: match bars {
                    Some(bars) => Some(checked_footing_bars(*bars)?),
                    None => None,
                },
                }
            }
        })
    }
}

/// A footing's outline polygon checked: rectilinear and simple, its corners in tenths of a centimetre from the lower-left
/// corner of its box, at most [`MAX_POLYGON_CORNERS`] of them. Four corners are a rectangle: no polygon comes back with the
/// box's width and length, which come with the points.
fn checked_footing_polygon(points: &[[f64; 2]]) -> Result<(f64, f64, Option<Vec<[f64; 2]>>), StructError> {
    use super::footing_shape::{bounds, regularize, snapped, SNAP_CM};
    let given: Vec<glam::DVec2> = points.iter().map(|point| glam::DVec2::new(point[0], point[1])).collect();
    if given.iter().any(|point| !point.is_finite()) || given.len() > MAX_POLYGON_CORNERS {
        return Err(StructError::Polygon(format!(
            "A footing outline has at most {MAX_POLYGON_CORNERS} corners and every one is a number."
        )));
    }
    let exact = regularize(&given, 1.0e-4).map_err(|reason| StructError::Polygon(format!("Footing outline: {reason}.")))?;
    let (low, _) = bounds(&exact);
    let moved: Vec<glam::DVec2> = exact.iter().map(|point| *point - low).collect();
    let tenths = snapped(&moved, SNAP_CM);
    if moved.iter().zip(&tenths).any(|(a, b)| (*a - *b).length() > SIZE_NOISE_CM) {
        return Err(StructError::FineSize { name: "Footing outline", value: moved[0].x });
    }
    let (_, high) = bounds(&tenths);
    let (width, length) = (checked_size("Footing B", high.x)?, checked_size("Footing L", high.y)?);
    if tenths.len() == 4 {
        return Ok((width, length, None));
    }
    // The first corner stays the first of the outline: the polygon is counter-clockwise already.
    Ok((width, length, Some(tenths.iter().map(|point| [point.x, point.y]).collect())))
}

/// The most corners a footing outline holds.
pub const MAX_POLYGON_CORNERS: usize = 64;

/// The polygon a footing record of format 15 holds, and the values after it.
fn footing_polygon(
    version: i16,
    tail: &[XDataValue],
) -> Result<(Option<Vec<[f64; 2]>>, &[XDataValue]), StructError> {
    if version < FOOTING_POLYGON_FORMAT_VERSION {
        return Ok((None, tail));
    }
    let [XDataValue::Integer16(count), rest @ ..] = tail else {
        return Err(StructError::Malformed);
    };
    let count = usize::try_from(*count).map_err(|_| StructError::Malformed)?;
    if count == 0 {
        return Ok((None, rest));
    }
    if count > MAX_POLYGON_CORNERS || rest.len() < 2 * count {
        return Err(StructError::Malformed);
    }
    let (values, rest) = rest.split_at(2 * count);
    let mut points = Vec::with_capacity(count);
    for pair in values.chunks_exact(2) {
        match pair {
            [XDataValue::Real(x), XDataValue::Real(y)] => points.push([*x, *y]),
            _ => return Err(StructError::Malformed),
        }
    }
    Ok((Some(points), rest))
}

/// What a footing's bar values end with, from format 15 on: the chosen shape of the mesh bars (Integer16, only when
/// chosen), the perimeter tie's diameter (Real, only with a tie), then the flag 1 (Integer16) for a tie cut in two bars.
fn footing_ends(chosen: &[XDataValue]) -> Result<(FootingBarShape, Option<f64>, bool), StructError> {
    let mut rest = chosen;
    let mut shape = FootingBarShape::Auto;
    if let [XDataValue::Integer16(code), tail @ ..] = rest {
        shape = FootingBarShape::from_code(*code).ok_or(StructError::Malformed)?;
        rest = tail;
    }
    let mut tie = None;
    if let [XDataValue::Real(diameter), tail @ ..] = rest {
        tie = Some(*diameter);
        rest = tail;
    }
    let mut split = false;
    if let [XDataValue::Integer16(1), tail @ ..] = rest {
        if tie.is_none() {
            return Err(StructError::Malformed);
        }
        split = true;
        rest = tail;
    }
    if rest.is_empty() { Ok((shape, tie, split)) } else { Err(StructError::Malformed) }
}

/// The first value as a whole number that is not negative, and the values after it; anything
/// else is a damaged record.
fn int(values: &[XDataValue]) -> Result<(u16, &[XDataValue]), StructError> {
    match values.split_first() {
        Some((XDataValue::Integer16(value), rest)) => Ok((
            u16::try_from(*value).map_err(|_| StructError::Malformed)?,
            rest,
        )),
        _ => Err(StructError::Malformed),
    }
}

/// The bars of a format 10 beam, after its kind (and after its upper height when inverted):
/// Int16 places (0 both, 1 left and right, 2 end and interior) and holds (0 added, 1 total);
/// the five bar sets (bottom, added bottom, top, over support A, over support B), each as its
/// group count, then each group's n, dia and layer; the side bars as a mode (0 none, 1 per
/// face, 2 in all, 3 at a pitch) then, but for none, n and dia, and the pitch for mode 3; then
/// the stirrups' dia, legs, end pitch and middle pitch. A pitch is Int16 1 then Real mm, or
/// Int16 2 then Int16 the count a metre. A beam with own stirrups (format 11) has after that
/// Int16 their count, then each as Int16 its kind (1 single, 2 rectangle) and its bar numbers
/// (one, or two); a beam without them has nothing after the middle pitch, byte for byte as at
/// format 10. The bars are validated before, so every count fits an Int16; one that does not
/// is a damaged record, never a value cut short.
fn encode_beam_bars(bars: &BeamBars, values: &mut Vec<XDataValue>) -> Result<(), StructError> {
    use crate::structural::rebar::{OwnStirrup, Pitch, Side};
    // Shadows the module's reader: here a count is written, not read.
    fn int(value: u16) -> Result<XDataValue, StructError> {
        i16::try_from(value)
            .map(XDataValue::Integer16)
            .map_err(|_| StructError::Malformed)
    }
    fn pitch(pitch: Pitch, values: &mut Vec<XDataValue>) -> Result<(), StructError> {
        match pitch {
            Pitch::Mm(spacing) => {
                values.push(XDataValue::Integer16(1));
                values.push(XDataValue::Real(spacing.get()));
            }
            Pitch::PerMetre(count) => {
                values.push(XDataValue::Integer16(2));
                values.push(int(count)?);
            }
        }
        Ok(())
    }
    values.push(XDataValue::Integer16(bars.places.code()));
    values.push(XDataValue::Integer16(bars.holds.code()));
    for set in [bars.bottom, bars.bottom_add, bars.top, bars.support[0], bars.support[1]] {
        let groups = set.groups();
        values.push(int(u16::try_from(groups.len()).map_err(|_| StructError::Malformed)?)?);
        for group in groups {
            values.push(int(group.n)?);
            values.push(int(group.dia)?);
            values.push(int(u16::from(group.layer))?);
        }
    }
    match bars.side {
        None => values.push(XDataValue::Integer16(0)),
        Some(Side::PerFace { n, dia }) => {
            values.extend([XDataValue::Integer16(1), int(n)?, int(dia)?]);
        }
        Some(Side::Total { n, dia }) => {
            values.extend([XDataValue::Integer16(2), int(n)?, int(dia)?]);
        }
        Some(Side::Pitch { n, dia, pitch: at }) => {
            values.extend([XDataValue::Integer16(3), int(n)?, int(dia)?]);
            pitch(at, values)?;
        }
    }
    let stirrups = bars.stirrups;
    values.push(int(stirrups.dia)?);
    values.push(int(stirrups.legs)?);
    pitch(stirrups.end, values)?;
    pitch(stirrups.mid, values)?;
    // Own stirrups (format 11): the count, then each as its kind (1 single, 2 rectangle) and its bars.
    if let Some(own) = stirrups.own {
        values.push(int(u16::try_from(own.items().len()).map_err(|_| StructError::Malformed)?)?);
        for item in own.items() {
            values.push(int(match item {
                OwnStirrup::Single(_) => 1,
                OwnStirrup::Rectangle(..) => 2,
            })?);
            for bar in item.bars() {
                values.push(int(u16::from(bar))?);
            }
        }
    }
    Ok(())
}

/// The bars of a format 10 beam as [`encode_beam_bars`] writes them. Nothing may be left over
/// or missing: a short or long tail, a mode outside its table, a set of more than
/// [`MAX_GROUPS`](crate::structural::rebar::MAX_GROUPS) groups or a negative count is a
/// damaged record. The sanity rules are applied by `normalized`, as for a column.
fn decode_beam_bars(values: &[XDataValue], own_stirrups: bool) -> Result<BeamBars, StructError> {
    use crate::structural::rebar::{
        BarGroup, BarSet, Mm, OwnStirrup, OwnStirrups, Pitch, Places, Side, SupportHolds, MAX_GROUPS,
    };
    fn code(values: &[XDataValue]) -> Result<(i16, &[XDataValue]), StructError> {
        match values.split_first() {
            Some((XDataValue::Integer16(value), rest)) => Ok((*value, rest)),
            _ => Err(StructError::Malformed),
        }
    }
    fn pitch(values: &[XDataValue]) -> Result<(Pitch, &[XDataValue]), StructError> {
        match code(values)? {
            (1, [XDataValue::Real(spacing), rest @ ..]) => Ok((Pitch::Mm(Mm(*spacing)), rest)),
            (2, rest) => {
                let (count, rest) = int(rest)?;
                Ok((Pitch::PerMetre(count), rest))
            }
            _ => Err(StructError::Malformed),
        }
    }
    fn set(values: &[XDataValue]) -> Result<(BarSet, &[XDataValue]), StructError> {
        let (count, mut rest) = int(values)?;
        if usize::from(count) > MAX_GROUPS {
            return Err(StructError::Malformed);
        }
        let mut groups = Vec::with_capacity(usize::from(count));
        for _ in 0..count {
            let (n, tail) = int(rest)?;
            let (dia, tail) = int(tail)?;
            let (layer, tail) = int(tail)?;
            let layer = u8::try_from(layer).map_err(|_| StructError::Malformed)?;
            groups.push(BarGroup { n, dia, layer });
            rest = tail;
        }
        Ok((BarSet::new(&groups).map_err(StructError::InvalidRebar)?, rest))
    }
    let (places, rest) = code(values)?;
    let places = Places::from_code(places).ok_or(StructError::Malformed)?;
    let (holds, rest) = code(rest)?;
    let holds = SupportHolds::from_code(holds).ok_or(StructError::Malformed)?;
    let (bottom, rest) = set(rest)?;
    let (bottom_add, rest) = set(rest)?;
    let (top, rest) = set(rest)?;
    let (support_a, rest) = set(rest)?;
    let (support_b, rest) = set(rest)?;
    let (side, rest) = match code(rest)? {
        (0, rest) => (None, rest),
        (mode @ 1..=3, rest) => {
            let (n, rest) = int(rest)?;
            let (dia, rest) = int(rest)?;
            match mode {
                1 => (Some(Side::PerFace { n, dia }), rest),
                2 => (Some(Side::Total { n, dia }), rest),
                _ => {
                    let (at, rest) = pitch(rest)?;
                    (Some(Side::Pitch { n, dia, pitch: at }), rest)
                }
            }
        }
        _ => return Err(StructError::Malformed),
    };
    let (dia, rest) = int(rest)?;
    let (legs, rest) = int(rest)?;
    let (end, rest) = pitch(rest)?;
    let (mid, rest) = pitch(rest)?;
    let (own, rest) = if own_stirrups {
        let (count, mut rest) = int(rest)?;
        let mut items = Vec::new();
        for _ in 0..count {
            let (kind, tail) = int(rest)?;
            let (first, tail) = int(tail)?;
            let first = u8::try_from(first).map_err(|_| StructError::Malformed)?;
            match kind {
                1 => {
                    items.push(OwnStirrup::Single(first));
                    rest = tail;
                }
                2 => {
                    let (second, tail) = int(tail)?;
                    let second = u8::try_from(second).map_err(|_| StructError::Malformed)?;
                    items.push(OwnStirrup::Rectangle(first, second));
                    rest = tail;
                }
                _ => return Err(StructError::Malformed),
            }
        }
        (Some(OwnStirrups::new(&items).map_err(StructError::InvalidRebar)?), rest)
    } else {
        (None, rest)
    };
    if !rest.is_empty() {
        return Err(StructError::Malformed);
    }
    Ok(BeamBars {
        bottom,
        bottom_add,
        top,
        support: [support_a, support_b],
        places,
        holds,
        side,
        stirrups: Stirrups { dia, legs, end, mid, own },
    })
}

/// The reinforcement of a format 6 column: Int16 `bar`, `tie`, `nb`, `nh`; the held
/// positions of a B face then of an H face, each as its count and its positions; then Real
/// `s`, `se`, `ze`. Nothing may be left over.
fn decode_bars(values: &[XDataValue], own_ties: bool) -> Result<ColumnBars, StructError> {
    use crate::structural::rebar::{Held, Mm, OwnTie, OwnTies};
    fn held(values: &[XDataValue]) -> Result<(Held, &[XDataValue]), StructError> {
        let (count, mut rest) = int(values)?;
        let mut positions = Vec::new();
        for _ in 0..count {
            let (position, tail) = int(rest)?;
            positions.push(position);
            rest = tail;
        }
        let held = Held::from_positions(&positions).map_err(StructError::InvalidRebar)?;
        Ok((held, rest))
    }
    let (bar, rest) = int(values)?;
    let (tie, rest) = int(rest)?;
    let (nb, rest) = int(rest)?;
    let (nh, rest) = int(rest)?;
    let (held_b, rest) = held(rest)?;
    let (held_h, rest) = held(rest)?;
    let [XDataValue::Real(s), XDataValue::Real(se), XDataValue::Real(ze), rest @ ..] = rest else {
        return Err(StructError::Malformed);
    };
    let ties = if own_ties {
        let (count, mut rest) = int(rest)?;
        let mut ties = Vec::new();
        for _ in 0..count {
            let (len, tail) = int(rest)?;
            let mut bars = Vec::new();
            rest = tail;
            for _ in 0..len {
                let (bar, tail) = int(rest)?;
                bars.push(bar);
                rest = tail;
            }
            ties.push(OwnTie::new(&bars).map_err(StructError::InvalidRebar)?);
        }
        if !rest.is_empty() {
            return Err(StructError::Malformed);
        }
        Some(OwnTies::new(&ties).map_err(StructError::InvalidRebar)?)
    } else if rest.is_empty() {
        None
    } else {
        return Err(StructError::Malformed);
    };
    Ok(ColumnBars {
        bar,
        tie,
        nb,
        nh,
        held_b,
        held_h,
        s: Mm(*s),
        se: Mm(*se),
        ze: Mm(*ze),
        ties,
    })
}

impl StructRecord {
    pub(super) fn kind_label(xdata: &ExtendedData) -> &'static str {
        match xdata
            .get_record(APP_NAME)
            .and_then(|record| record.values.get(2))
        {
            Some(XDataValue::Integer16(TAG_COLUMN)) => "Column",
            Some(XDataValue::Integer16(TAG_COLUMN_GROUP)) => "Column group",
            Some(XDataValue::Integer16(TAG_BEAM)) => "Beam",
            Some(XDataValue::Integer16(TAG_SLAB)) => "Slab",
            Some(XDataValue::Integer16(TAG_WALL)) => "Wall",
            Some(XDataValue::Integer16(TAG_OPENING)) => "Opening",
            Some(XDataValue::Integer16(TAG_FOOTING)) => "Footing",
            _ => "Entity",
        }
    }

    /// Whether the record's data is valid for writing.
    pub fn validate(&self) -> Result<(), StructError> {
        self.normalized().map(|_| ())
    }

    /// The record with its sizes snapped to the tenths they stand within
    /// [`SIZE_NOISE_CM`] of, which is the record that is stored; the first
    /// invalid size, or a piece with no parent, is the error.
    pub fn normalized(&self) -> Result<Self, StructError> {
        match self {
            Self::Object(kind) => kind.normalized().map(Self::Object),
            Self::Piece { parent, .. } if parent.is_null() => Err(StructError::NoParent),
            Self::Piece { .. } => Ok(self.clone()),
        }
    }

    /// The layer this record draws on: the object's layer, or the piece's
    /// drawing-only layer.
    pub fn layer(&self) -> String {
        match self {
            Self::Object(kind) => crate::structural::layer_for(kind),
            Self::Piece { part, .. } => crate::structural::piece_layer(*part).to_owned(),
        }
    }

    /// The XDATA values for this record, after validation. Sizes are written
    /// snapped to their tenths ([`Self::normalized`]), so the stored size is the
    /// size the layer name shows.
    pub fn encode(&self) -> Result<Vec<XDataValue>, StructError> {
        let record = self.normalized()?;
        // The version is the record's own: only a slab with a rib type and a beam of
        // kind rib under wall or inverted need a newer format; every other record is
        // written as before.
        let version = match &record {
            // A beam whose stirrups carry own stirrups needs the format after the bars'.
            Self::Object(StructKind::Beam {
                rebar:
                    Some(BeamBars {
                        stirrups: Stirrups { own: Some(_), .. },
                        ..
                    }),
                ..
            }) => BEAM_OWN_STIRRUPS_FORMAT_VERSION,
            // A beam with bars, of any kind (a strap beam too), needs the bars' format.
            Self::Object(StructKind::Beam { rebar: Some(_), .. }) => BEAM_BARS_FORMAT_VERSION,
            // A footing with an outline polygon needs the format that holds it.
            Self::Object(StructKind::Footing { polygon: Some(_), .. }) => FOOTING_POLYGON_FORMAT_VERSION,
            // A footing whose perimeter tie is cut in two bars needs the format that knows the option.
            Self::Object(StructKind::Footing {
                bars:
                    Some(FootingBars {
                        tie_mm: Some(_),
                        tie_split: true,
                        ..
                    }),
                ..
            }) => FOOTING_TIE_SPLIT_FORMAT_VERSION,
            // A footing with a perimeter tie needs the format that knows the tie.
            Self::Object(StructKind::Footing {
                bars: Some(FootingBars { tie_mm: Some(_), .. }),
                ..
            }) => FOOTING_TIE_FORMAT_VERSION,
            // A footing whose mesh bars have a chosen shape needs the format that knows the shape.
            Self::Object(StructKind::Footing {
                bars:
                    Some(FootingBars {
                        shape: FootingBarShape::L | FootingBarShape::U,
                        ..
                    }),
                ..
            }) => FOOTING_SHAPE_FORMAT_VERSION,
            Self::Object(StructKind::Footing { bars: Some(_), .. })
            | Self::Object(StructKind::Beam {
                kind: BeamKind::Strap,
                ..
            }) => FOOTING_BARS_FORMAT_VERSION,
            Self::Object(StructKind::Footing { .. }) => FOOTING_FORMAT_VERSION,
            Self::Object(StructKind::Column {
                rebar: Some(ColumnBars { ties: Some(_), .. }),
                ..
            }) => OWN_TIES_FORMAT_VERSION,
            Self::Object(StructKind::Column { rebar: Some(_), .. }) => REBAR_FORMAT_VERSION,
            Self::Object(StructKind::Slab { level: Some(_), .. }) => SLAB_LEVEL_FORMAT_VERSION,
            Self::Object(StructKind::Slab { topping_cm, .. }) if *topping_cm != DEFAULT_TOPPING_CM => {
                SLAB_LEVEL_FORMAT_VERSION
            }
            Self::Object(StructKind::Slab { rib: Some(_), .. }) => RIB_FORMAT_VERSION,
            Self::Object(StructKind::Beam {
                kind: BeamKind::RibUnderWall | BeamKind::Inverted,
                ..
            }) => BEAM_KINDS_FORMAT_VERSION,
            _ => FORMAT_VERSION,
        };
        let mut values = vec![
            XDataValue::String(SIGNATURE.to_owned()),
            XDataValue::Integer16(version),
        ];
        match &record {
            Self::Object(StructKind::ColumnGroup) => {
                values.push(XDataValue::Integer16(TAG_COLUMN_GROUP));
            }
            Self::Object(StructKind::Column {
                width_cm,
                depth_cm,
                state,
                rebar,
            }) => {
                values.push(XDataValue::Integer16(TAG_COLUMN));
                values.push(XDataValue::Real(*width_cm));
                values.push(XDataValue::Real(*depth_cm));
                values.push(XDataValue::Integer16(state.code()));
                // A column without reinforcement ends here, byte for byte as it always has.
                // The reinforcement follows: bar, tie, nb, nh as Int16; the held positions of
                // a B face and of an H face, each as its count then its positions; then the
                // spacings and the end length as Real (see `rebar`).
                if let Some(bars) = rebar {
                    for value in [bars.bar, bars.tie, bars.nb, bars.nh] {
                        values.push(XDataValue::Integer16(value as i16));
                    }
                    for held in [bars.held_b, bars.held_h] {
                        let positions = held.positions();
                        values.push(XDataValue::Integer16(positions.len() as i16));
                        values.extend(
                            positions
                                .into_iter()
                                .map(|position| XDataValue::Integer16(position as i16)),
                        );
                    }
                    for value in [bars.s, bars.se, bars.ze] {
                        values.push(XDataValue::Real(value.get()));
                    }
                    // Own ties (format 7): the count, then each tie's bar count and ring numbers.
                    if let Some(own) = &bars.ties {
                        values.push(XDataValue::Integer16(own.ties().len() as i16));
                        for tie in own.ties() {
                            values.push(XDataValue::Integer16(tie.bars().len() as i16));
                            values.extend(
                                tie.bars()
                                    .iter()
                                    .map(|&bar| XDataValue::Integer16(i16::from(bar))),
                            );
                        }
                    }
                }
            }
            Self::Object(StructKind::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                rebar,
            }) => {
                values.push(XDataValue::Integer16(TAG_BEAM));
                values.push(XDataValue::Real(*width_cm));
                values.push(XDataValue::Real(*depth_cm));
                values.push(XDataValue::Integer16(kind.code()));
                // Only an inverted beam stores its upper height, after the kind.
                if *kind == BeamKind::Inverted {
                    values.push(XDataValue::Real(*upper_cm));
                }
                // A beam without bars ends here, byte for byte as it always has.
                if let Some(bars) = rebar {
                    encode_beam_bars(bars, &mut values)?;
                }
            }
            Self::Object(StructKind::Slab {
                slab_type,
                thickness_cm,
                band_cm,
                topping_cm,
                rib,
                level,
            }) => {
                values.push(XDataValue::Integer16(TAG_SLAB));
                values.push(XDataValue::Integer16(slab_type.code()));
                values.push(XDataValue::Real(*thickness_cm));
                values.push(XDataValue::Real(*band_cm));
                // A plain slab ends here, byte for byte as it always has.
                if let Some(rib) = rib {
                    values.push(XDataValue::String(rib.name.clone()));
                    values.push(XDataValue::Real(rib.width_cm));
                    values.push(XDataValue::String(rib.reinforcement.clone()));
                } else if level.is_some() || *topping_cm != DEFAULT_TOPPING_CM {
                    // A slab with a level or a topping always writes its rib fields, so
                    // the level has the same place whatever the rib type: no name, no
                    // width, no text.
                    values.push(XDataValue::String(String::new()));
                    values.push(XDataValue::Real(0.0));
                    values.push(XDataValue::String(String::new()));
                }
                if level.is_none() && *topping_cm != DEFAULT_TOPPING_CM {
                    // A format 5 slab of a topping and no level: a level of 0 is no level.
                    values.push(XDataValue::Real(0.0));
                }
                if let Some(level) = level {
                    values.push(XDataValue::Real(level.cm));
                    // The body length tells the mark's place: 7 values for the default
                    // place, 13 for a picked one: u, v, then the frame edge (corner count,
                    // index, +1 or -1 for the way u runs, +1 or -1 for the way the corners run).
                    if let MarkSpot::At { u, v, edge } = level.spot {
                        values.push(XDataValue::Real(u));
                        values.push(XDataValue::Real(v));
                        values.push(XDataValue::Integer16(edge.corners as i16));
                        values.push(XDataValue::Integer16(edge.index as i16));
                        values.push(XDataValue::Integer16(if edge.reversed { -1 } else { 1 }));
                        values.push(XDataValue::Integer16(if edge.clockwise { -1 } else { 1 }));
                    }
                }
                // The topping is the last value, and only when it is not the default:
                // after the level (7 values) or after the picked place (13 values).
                if *topping_cm != DEFAULT_TOPPING_CM {
                    values.push(XDataValue::Real(*topping_cm));
                }
            }
            Self::Object(StructKind::Wall {
                thickness_cm,
                state,
            }) => {
                values.push(XDataValue::Integer16(TAG_WALL));
                values.push(XDataValue::Real(*thickness_cm));
                values.push(XDataValue::Integer16(state.code()));
            }
            Self::Object(StructKind::Opening) => {
                values.push(XDataValue::Integer16(TAG_OPENING));
            }
            // B, L, depth, PC projection, PC thickness (Real, cm), the name, a 0/1 flag for a
            // founding level of its own and that level (Real, metres; 0 when the flag is 0). A
            // footing with reinforcement (format 9) goes on with the bottom mesh along B and along
            // L (diameter, spacing; Real, mm), a 0/1 flag for a top mesh and its two meshes (0 when
            // the flag is 0), and the cover (Real, mm), then, only for a chosen shape of the mesh bars
            // (format 12), 1 (L) or 2 (U) (Integer16), then, only for a perimeter tie (format 13), its bar
            // diameter (Real, mm), then, only for a tie cut in two bars (format 14), the flag 1 (Integer16).
            Self::Object(StructKind::Footing {
                width_cm,
                length_cm,
                depth_cm,
                pc_projection_cm,
                pc_thickness_cm,
                name,
                founding_m,
                bars,
                polygon,
            }) => {
                values.push(XDataValue::Integer16(TAG_FOOTING));
                for value in [width_cm, length_cm, depth_cm, pc_projection_cm, pc_thickness_cm] {
                    values.push(XDataValue::Real(*value));
                }
                values.push(XDataValue::String(name.clone()));
                values.push(XDataValue::Integer16(i16::from(founding_m.is_some())));
                values.push(XDataValue::Real(founding_m.unwrap_or(0.0)));
                // Format 15: the outline polygon, its corner count then each corner.
                if let Some(points) = polygon {
                    values.push(XDataValue::Integer16(i16::try_from(points.len()).map_err(|_| StructError::Malformed)?));
                    for point in points {
                        values.push(XDataValue::Real(point[0]));
                        values.push(XDataValue::Real(point[1]));
                    }
                }
                if let Some(bars) = bars {
                    for mesh in bars.bottom {
                        values.push(XDataValue::Real(mesh.diameter_mm));
                        values.push(XDataValue::Real(mesh.spacing_mm));
                    }
                    values.push(XDataValue::Integer16(i16::from(bars.top.is_some())));
                    let none = FootingMesh {
                        diameter_mm: 0.0,
                        spacing_mm: 0.0,
                    };
                    for mesh in bars.top.unwrap_or([none, none]) {
                        values.push(XDataValue::Real(mesh.diameter_mm));
                        values.push(XDataValue::Real(mesh.spacing_mm));
                    }
                    values.push(XDataValue::Real(bars.cover_mm));
                    // The chosen shape of the mesh bars is the last value, and only when chosen (Auto is
                    // stored as it always was): 1 for L, 2 for U.
                    if let Some(code) = bars.shape.code() {
                        values.push(XDataValue::Integer16(code));
                    }
                    if let Some(tie) = bars.tie_mm {
                        values.push(XDataValue::Real(tie));
                        if bars.tie_split {
                            values.push(XDataValue::Integer16(1));
                        }
                    }
                }
            }
            Self::Piece { part, parent } => {
                values.push(XDataValue::Integer16(TAG_PIECE));
                values.push(XDataValue::Integer16(part.code()));
                values.push(XDataValue::Handle(*parent));
            }
        }
        Ok(values)
    }

    /// Read a record from its XDATA values. A newer format, a damaged payload
    /// and an invalid size (reported as the size error, naming the field) are
    /// errors; none of them yields an object.
    pub fn decode(values: &[XDataValue]) -> Result<Self, StructError> {
        let [XDataValue::String(signature), XDataValue::Integer16(version), XDataValue::Integer16(tag), body @ ..] =
            values
        else {
            return Err(StructError::Malformed);
        };
        if signature != SIGNATURE {
            return Err(StructError::Malformed);
        }
        if *version > MAX_FORMAT_VERSION {
            return Err(StructError::NewerVersion(*version));
        }
        if !matches!(*version, 1..=MAX_FORMAT_VERSION) {
            return Err(StructError::Malformed);
        }
        let record = match (*tag, body) {
            (TAG_COLUMN_GROUP, []) => Self::Object(StructKind::ColumnGroup),
            (
                TAG_COLUMN,
                [XDataValue::Real(width), XDataValue::Real(depth), XDataValue::Integer16(state)],
            ) if *version < REBAR_FORMAT_VERSION => Self::Object(StructKind::Column {
                width_cm: *width,
                depth_cm: *depth,
                state: ColumnState::from_code(*state).ok_or(StructError::Malformed)?,
                rebar: None,
            }),
            (
                TAG_COLUMN,
                [XDataValue::Real(width), XDataValue::Real(depth), XDataValue::Integer16(state), bars @ ..],
            ) if *version >= REBAR_FORMAT_VERSION => Self::Object(StructKind::Column {
                width_cm: *width,
                depth_cm: *depth,
                state: ColumnState::from_code(*state).ok_or(StructError::Malformed)?,
                rebar: Some(decode_bars(bars, *version >= OWN_TIES_FORMAT_VERSION)?),
            }),
            // A format 10 beam always has its bars after its kind, or after its upper height
            // when inverted. Their first value is an Int16 and an upper height a Real, so the
            // two cannot be confused; a format 10 beam with nothing after it is damaged.
            (
                TAG_BEAM,
                [XDataValue::Real(width), XDataValue::Real(depth), XDataValue::Integer16(kind), rest @ ..],
            ) if *version >= BEAM_BARS_FORMAT_VERSION => {
                let kind = BeamKind::from_code(*kind).ok_or(StructError::Malformed)?;
                let (upper_cm, tail) = match (kind, rest) {
                    (BeamKind::Inverted, [XDataValue::Real(upper), tail @ ..]) => (*upper, tail),
                    (BeamKind::Inverted, _) => return Err(StructError::Malformed),
                    (_, tail) => (0.0, tail),
                };
                Self::Object(StructKind::Beam {
                    width_cm: *width,
                    depth_cm: *depth,
                    kind,
                    upper_cm,
                    rebar: Some(decode_beam_bars(tail, *version >= BEAM_OWN_STIRRUPS_FORMAT_VERSION)?),
                })
            }
            (
                TAG_BEAM,
                [XDataValue::Real(width), XDataValue::Real(depth), XDataValue::Integer16(kind)],
            ) if *version < BEAM_BARS_FORMAT_VERSION => match BeamKind::from_code(*kind).ok_or(StructError::Malformed)? {
                // An inverted beam always carries its upper height.
                BeamKind::Inverted => return Err(StructError::Malformed),
                kind => Self::Object(StructKind::Beam {
                    width_cm: *width,
                    depth_cm: *depth,
                    kind,
                    upper_cm: 0.0,
                    rebar: None,
                }),
            },
            (
                TAG_BEAM,
                [XDataValue::Real(width), XDataValue::Real(depth), XDataValue::Integer16(kind), XDataValue::Real(upper)],
            ) if *version < BEAM_BARS_FORMAT_VERSION => match BeamKind::from_code(*kind).ok_or(StructError::Malformed)? {
                // Only an inverted beam of format 4 has the fourth value.
                BeamKind::Inverted if *version >= BEAM_KINDS_FORMAT_VERSION => {
                    Self::Object(StructKind::Beam {
                        width_cm: *width,
                        depth_cm: *depth,
                        kind: BeamKind::Inverted,
                        upper_cm: *upper,
                        rebar: None,
                    })
                }
                _ => return Err(StructError::Malformed),
            },
            (TAG_SLAB, [XDataValue::Integer16(slab_type), XDataValue::Real(thickness)])
                if *version < SLAB_LEVEL_FORMAT_VERSION =>
            {
                Self::Object(StructKind::Slab {
                    slab_type: SlabType::from_code(*slab_type).ok_or(StructError::Malformed)?,
                    thickness_cm: *thickness,
                    band_cm: crate::modules::structure::slab::SOLID_BAND_CM,
                    topping_cm: DEFAULT_TOPPING_CM,
                    rib: None,
                    level: None,
                })
            }
            (
                TAG_SLAB,
                [XDataValue::Integer16(slab_type), XDataValue::Real(thickness), XDataValue::Real(band)],
            ) if *version < SLAB_LEVEL_FORMAT_VERSION => {
                Self::Object(StructKind::Slab {
                    slab_type: SlabType::from_code(*slab_type).ok_or(StructError::Malformed)?,
                    thickness_cm: *thickness,
                    band_cm: *band,
                    topping_cm: DEFAULT_TOPPING_CM,
                    rib: None,
                    level: None,
                })
            }
            (
                TAG_SLAB,
                [XDataValue::Integer16(slab_type), XDataValue::Real(thickness), XDataValue::Real(band), XDataValue::String(name), XDataValue::Real(width), XDataValue::String(reinforcement)],
            ) if *version < SLAB_LEVEL_FORMAT_VERSION => Self::Object(StructKind::Slab {
                slab_type: SlabType::from_code(*slab_type).ok_or(StructError::Malformed)?,
                thickness_cm: *thickness,
                band_cm: *band,
                topping_cm: DEFAULT_TOPPING_CM,
                rib: Some(RibSpec {
                    name: name.clone(),
                    width_cm: *width,
                    reinforcement: reinforcement.clone(),
                }),
                level: None,
            }),
            // Format 5: the rib fields, the level (0 for none), the picked place when
            // there is one, and the topping when it is not the default.
            (
                TAG_SLAB,
                [XDataValue::Integer16(slab_type), XDataValue::Real(thickness), XDataValue::Real(band), XDataValue::String(name), XDataValue::Real(width), XDataValue::String(reinforcement), XDataValue::Real(level), spot @ ..],
            ) if *version == SLAB_LEVEL_FORMAT_VERSION => {
                // A trailing real after the level (nothing else) or after the six values
                // of a picked place is the topping; a picked place ends in an integer.
                let (spot, topping) = match spot.split_last() {
                    Some((XDataValue::Real(topping), head)) if head.is_empty() || head.len() == 6 => {
                        (head, *topping)
                    }
                    _ => (spot, DEFAULT_TOPPING_CM),
                };
                let spot = match spot {
                    [] => MarkSpot::Centre,
                    [XDataValue::Real(u), XDataValue::Real(v), XDataValue::Integer16(corners), XDataValue::Integer16(index), XDataValue::Integer16(way), XDataValue::Integer16(side)] =>
                    {
                        let edge = FrameEdge {
                            corners: u16::try_from(*corners).map_err(|_| StructError::Malformed)?,
                            index: u16::try_from(*index).map_err(|_| StructError::Malformed)?,
                            reversed: match *way {
                                1 => false,
                                -1 => true,
                                _ => return Err(StructError::Malformed),
                            },
                            clockwise: match *side {
                                1 => false,
                                -1 => true,
                                _ => return Err(StructError::Malformed),
                            },
                        };
                        MarkSpot::At {
                            u: *u,
                            v: *v,
                            edge: checked_edge(edge)?,
                        }
                    }
                    _ => return Err(StructError::Malformed),
                };
                Self::Object(StructKind::Slab {
                    slab_type: SlabType::from_code(*slab_type).ok_or(StructError::Malformed)?,
                    thickness_cm: *thickness,
                    band_cm: *band,
                    topping_cm: topping,
                    rib: (!name.trim().is_empty()).then(|| RibSpec {
                        name: name.clone(),
                        width_cm: *width,
                        reinforcement: reinforcement.clone(),
                    }),
                    level: Some(SlabLevel {
                        cm: *level,
                        spot,
                    }),
                })
            }
            (TAG_WALL, [XDataValue::Real(thickness), XDataValue::Integer16(state)]) => {
                Self::Object(StructKind::Wall {
                    thickness_cm: *thickness,
                    state: ColumnState::from_code(*state).ok_or(StructError::Malformed)?,
                })
            }
            (TAG_OPENING, []) => Self::Object(StructKind::Opening),
            (
                TAG_FOOTING,
                [XDataValue::Real(width), XDataValue::Real(length), XDataValue::Real(depth), XDataValue::Real(projection), XDataValue::Real(thickness), XDataValue::String(name), XDataValue::Integer16(has_founding), XDataValue::Real(founding), tail @ ..],
            ) if *version >= FOOTING_FORMAT_VERSION => {
                let (polygon, tail) = footing_polygon(*version, tail)?;
                Self::Object(StructKind::Footing {
                polygon,
                width_cm: *width,
                length_cm: *length,
                depth_cm: *depth,
                pc_projection_cm: *projection,
                pc_thickness_cm: *thickness,
                name: name.clone(),
                founding_m: match *has_founding {
                    0 => None,
                    1 => Some(*founding),
                    _ => return Err(StructError::Malformed),
                },
                bars: match tail {
                    [] => None,
                    [XDataValue::Real(b_d), XDataValue::Real(b_s), XDataValue::Real(l_d), XDataValue::Real(l_s), XDataValue::Integer16(has_top), XDataValue::Real(tb_d), XDataValue::Real(tb_s), XDataValue::Real(tl_d), XDataValue::Real(tl_s), XDataValue::Real(cover), chosen @ ..]
                        if *version >= FOOTING_BARS_FORMAT_VERSION =>
                    {
                        // Format 12 holds the shape alone; format 13 holds the tie's diameter, after the shape
                        // when the shape is chosen (Auto is not stored), so a format 13 footing always ends
                        // with the Real diameter; format 14 ends with the diameter and the flag 1 (a tie cut in
                        // two bars), and a format 14 footing has no other end.
                        let (shape, tie_mm, tie_split) = match chosen {
                            _ if *version >= FOOTING_POLYGON_FORMAT_VERSION => footing_ends(chosen)?,
                            [] if *version < FOOTING_SHAPE_FORMAT_VERSION => (FootingBarShape::Auto, None, false),
                            [XDataValue::Integer16(code)] if matches!(*version, FOOTING_SHAPE_FORMAT_VERSION) => {
                                (FootingBarShape::from_code(*code).ok_or(StructError::Malformed)?, None, false)
                            }
                            [XDataValue::Real(tie)] if matches!(*version, FOOTING_TIE_FORMAT_VERSION) => {
                                (FootingBarShape::Auto, Some(*tie), false)
                            }
                            [XDataValue::Integer16(code), XDataValue::Real(tie)]
                                if matches!(*version, FOOTING_TIE_FORMAT_VERSION) =>
                            {
                                (FootingBarShape::from_code(*code).ok_or(StructError::Malformed)?, Some(*tie), false)
                            }
                            [XDataValue::Real(tie), XDataValue::Integer16(1)]
                                if *version >= FOOTING_TIE_SPLIT_FORMAT_VERSION =>
                            {
                                (FootingBarShape::Auto, Some(*tie), true)
                            }
                            [XDataValue::Integer16(code), XDataValue::Real(tie), XDataValue::Integer16(1)]
                                if *version >= FOOTING_TIE_SPLIT_FORMAT_VERSION =>
                            {
                                (FootingBarShape::from_code(*code).ok_or(StructError::Malformed)?, Some(*tie), true)
                            }
                            _ => return Err(StructError::Malformed),
                        };
                        let mesh = |diameter: &f64, spacing: &f64| FootingMesh {
                            diameter_mm: *diameter,
                            spacing_mm: *spacing,
                        };
                        Some(FootingBars {
                            bottom: [mesh(b_d, b_s), mesh(l_d, l_s)],
                            top: match *has_top {
                                0 => None,
                                1 => Some([mesh(tb_d, tb_s), mesh(tl_d, tl_s)]),
                                _ => return Err(StructError::Malformed),
                            },
                            cover_mm: *cover,
                            shape,
                            tie_mm,
                            tie_split,
                        })
                    }
                    _ => return Err(StructError::Malformed),
                },
            })},
            (TAG_PIECE, [XDataValue::Integer16(part), XDataValue::Handle(parent)]) => Self::Piece {
                part: PieceKind::from_code(*part).ok_or(StructError::Malformed)?,
                parent: *parent,
            },
            _ => return Err(StructError::Malformed),
        };
        // A stored size outside what this build writes (zero, absurd, finer than a
        // layer name shows) is not an object to draw. The error names the size
        // (`Width 25.25 cm is not a whole multiple of 0.1 cm`) so Properties, the
        // checks and the export can say what to fix; only a payload that is not a
        // record at all is `Malformed`. Sizes within the noise of a tenth read as it.
        record.normalized()
    }

    /// The record stored in `xdata`, `Ok(None)` when there is none.
    pub fn from_xdata(xdata: &ExtendedData) -> Result<Option<Self>, StructError> {
        let Some(record) = xdata.get_record(APP_NAME) else {
            return Ok(None);
        };
        Self::decode(&record.values).map(Some)
    }

    /// Replace the record in `xdata`, leaving other applications' records
    /// alone. Callers that hold a document use [`Self::write`] instead, which
    /// also registers the application.
    pub fn write_xdata(&self, xdata: &mut ExtendedData) -> Result<(), StructError> {
        let mut record = ExtendedDataRecord::new(APP_NAME);
        record.values = self.encode()?;
        xdata.upsert_record(record);
        Ok(())
    }

    /// The record on entity `handle`, `Ok(None)` when it has none.
    pub fn read(doc: &CadDocument, handle: Handle) -> Result<Option<Self>, StructError> {
        let entity = doc.get_entity(handle).ok_or(StructError::NoEntity)?;
        Self::from_xdata(&entity.common().extended_data)
    }

    /// Store this record on entity `handle`. Invalid data leaves the entity
    /// unchanged.
    pub fn write(&self, doc: &mut CadDocument, handle: Handle) -> Result<(), StructError> {
        let values = self.encode()?;
        if doc.get_entity(handle).is_none() {
            return Err(StructError::NoEntity);
        }
        set_entity_xdata(doc, handle, APP_NAME, Some(values));
        Ok(())
    }

    /// Remove the record from entity `handle`, leaving other applications'
    /// XDATA as it is.
    pub fn remove(doc: &mut CadDocument, handle: Handle) -> Result<(), StructError> {
        if doc.get_entity(handle).is_none() {
            return Err(StructError::NoEntity);
        }
        set_entity_xdata(doc, handle, APP_NAME, None);
        Ok(())
    }
}

/// Version 1 stored MLINE breaks as cumulative lengths; version 2 stores the
/// absolute distances AutoCAD reads. Unrecorded MLINEs cannot be identified.
pub(crate) fn convert_v1_mline_breaks(doc: &mut CadDocument) -> Result<(), StructError> {
    convert_v1_mline_breaks_where(doc, |_| true)
}

pub(crate) fn convert_v1_mline_breaks_where(
    doc: &mut CadDocument,
    include: impl Fn(Handle) -> bool,
) -> Result<(), StructError> {
    let handles: Vec<_> = doc
        .entities()
        .filter_map(|entity| {
            let codec::EntityType::MLine(_) = entity else {
                return None;
            };
            if !include(entity.common().handle) {
                return None;
            }
            let record = entity.common().extended_data.get_record(APP_NAME)?;
            (matches!(record.values.get(1), Some(XDataValue::Integer16(1)))
                && matches!(
                    StructRecord::decode(&record.values),
                    Ok(StructRecord::Object(StructKind::Beam { .. }))
                ))
                .then_some(entity.common().handle)
        })
        .collect();
    for handle in handles {
        let Some(codec::EntityType::MLine(mline)) = doc.get_entity(handle) else {
            continue;
        };
        // Convert a copy first: a beam with a value that is not a number stays as
        // it was (still version 1) instead of failing the whole drawing.
        let mut vertices = mline.vertices.clone();
        let converted = vertices.iter_mut().all(|vertex| {
            vertex.segments.iter_mut().all(|segment| {
                let mut distance = 0.0;
                segment
                    .parameters
                    .iter_mut()
                    .enumerate()
                    .all(|(index, value)| {
                        if index > 0 {
                            distance += *value;
                            *value = distance;
                        }
                        value.is_finite()
                    })
            })
        });
        if !converted {
            continue;
        }
        let Some(codec::EntityType::MLine(mline)) = doc.get_entity_mut(handle) else {
            continue;
        };
        mline.vertices = vertices;
        let values = mline.common.extended_data.get_record(APP_NAME).map(|record| {
            let mut values = record.values.clone();
            values[1] = XDataValue::Integer16(FORMAT_VERSION);
            values
        });
        if let Some(values) = values {
            set_entity_xdata(doc, handle, APP_NAME, Some(values));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn column() -> StructRecord {
        StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 70.0,
            state: ColumnState::Planted,
            rebar: None,
        })
    }

    #[test]
    fn every_record_kind_round_trips_through_xdata_values() {
        let records = [
            column(),
            StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Hidden,
                upper_cm: 0.0,
                rebar: None,
            }),
            StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowXY,
                thickness_cm: 25.5,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            }),
            ribbed(),
            StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Rotated,
            }),
            StructRecord::Object(StructKind::Opening),
            StructRecord::Piece {
                part: PieceKind::Ribs,
                parent: Handle::new(0x2A),
            },
        ];
        for record in records {
            let values = record.encode().expect("a valid record encodes");
            assert_eq!(StructRecord::decode(&values), Ok(record.clone()));

            let mut xdata = ExtendedData::new();
            record
                .write_xdata(&mut xdata)
                .expect("a valid record is stored");
            assert_eq!(StructRecord::from_xdata(&xdata), Ok(Some(record)));
        }
    }

    /// The AutoCAD plugin reads a record's kind from this tag and a piece's part and
    /// parent from the values after it (`StructuralKind.cs`, `StructuralKind.Read`).
    /// The tags and the piece layout are pinned here so that file cannot drift.
    /// A footing whose outline is an L (the engineer 2026-11-22): the record holds the polygon at format 15, its box is
    /// its B and L, a rectangle is written as it always was, and every bar form of format 9 to 14 reads back beside it.
    #[test]
    fn a_footing_outline_polygon_is_stored_at_format_fifteen_and_a_rectangle_as_before() {
        let l_points: Vec<[f64; 2]> =
            vec![[0.0, 0.0], [300.0, 0.0], [300.0, 100.0], [150.0, 100.0], [150.0, 200.0], [0.0, 200.0]];
        let mesh = |diameter_mm, spacing_mm| FootingMesh { diameter_mm, spacing_mm };
        let footing = |polygon: Option<Vec<[f64; 2]>>, bars: Option<FootingBars>| {
            StructRecord::Object(StructKind::Footing {
                width_cm: 999.0,
                length_cm: 999.0,
                depth_cm: 50.0,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: "F1".to_owned(),
                founding_m: Some(-1.5),
                bars,
                polygon,
            })
        };
        let l = footing(Some(l_points.clone()), None);
        let values = l.encode().expect("an L encodes");
        assert_eq!(values[1], XDataValue::Integer16(FOOTING_POLYGON_FORMAT_VERSION));
        let back = StructRecord::decode(&values).expect("an L reads back");
        let StructRecord::Object(StructKind::Footing { width_cm, length_cm, polygon, .. }) = &back else { panic!("a footing") };
        assert_eq!((*width_cm, *length_cm), (300.0, 200.0), "the polygon's box wins over the sizes given with it");
        assert_eq!(polygon.as_ref(), Some(&l_points));
        assert_eq!(back, l.normalized().unwrap());
        // The same record with the polygon corners written from another place is moved to its box's corner.
        let moved: Vec<[f64; 2]> = l_points.iter().map(|[x, y]| [x + 40.0, y - 5.0]).collect();
        assert_eq!(footing(Some(moved), None).normalized().unwrap(), l.normalized().unwrap());
        // Every bar form beside a polygon: bars, a chosen shape, a tie, a tie in two bars.
        let bars = |shape, tie_mm, tie_split| FootingBars {
            bottom: [mesh(14.0, 150.0), mesh(16.0, 1000.0 / 6.0)],
            top: Some([mesh(12.0, 200.0), mesh(12.0, 200.0)]),
            cover_mm: 75.0,
            shape,
            tie_mm,
            tie_split,
        };
        for (shape, tie, split) in [
            (FootingBarShape::Auto, None, false),
            (FootingBarShape::L, None, false),
            (FootingBarShape::Auto, Some(10.0), false),
            (FootingBarShape::U, Some(10.0), false),
            (FootingBarShape::Auto, Some(10.0), true),
            (FootingBarShape::L, Some(10.0), true),
        ] {
            let record = footing(Some(l_points.clone()), Some(bars(shape, tie, split)));
            let values = record.encode().expect("encodes");
            assert_eq!(StructRecord::decode(&values).expect("reads"), record.normalized().unwrap(), "{shape:?} {tie:?} {split}");
        }
        // A rectangle is written as it always was: format 8 and no polygon, and an older record reads with none.
        let rectangle = footing(None, None);
        let values = rectangle.encode().expect("encodes");
        assert_eq!(values[1], XDataValue::Integer16(FOOTING_FORMAT_VERSION));
        let StructRecord::Object(StructKind::Footing { polygon, .. }) = StructRecord::decode(&values).unwrap() else { panic!() };
        assert_eq!(polygon, None);
        // Four corners are a rectangle, not a polygon.
        let square = footing(Some(vec![[0.0, 0.0], [120.0, 0.0], [120.0, 80.0], [0.0, 80.0]]), None).normalized().unwrap();
        let StructRecord::Object(StructKind::Footing { width_cm, length_cm, polygon, .. }) = square else { panic!() };
        assert_eq!((width_cm, length_cm, polygon), (120.0, 80.0, None));
        // An outline that is not rectilinear, or touches itself, or has a finer coordinate than a tenth, is refused.
        for bad in [
            vec![[0.0, 0.0], [300.0, 0.0], [300.0, 100.0], [160.0, 110.0], [150.0, 200.0], [0.0, 200.0]],
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 50.0], [50.0, 50.0], [50.0, -50.0], [0.0, -50.0]],
            vec![[0.0, 0.0], [300.05, 0.0], [300.05, 100.0], [150.0, 100.0], [150.0, 200.0], [0.0, 200.0]],
        ] {
            assert!(footing(Some(bad.clone()), None).encode().is_err(), "{bad:?}");
        }
        // A build that reads up to format 14 refuses 15 as newer (the version stays what is written).
        assert!(MAX_FORMAT_VERSION >= FOOTING_POLYGON_FORMAT_VERSION);
    }

    #[test]
    fn a_footing_mesh_is_typed_as_its_diameter_and_spacing_and_checked() {
        let mesh = |diameter_mm, spacing_mm| FootingMesh { diameter_mm, spacing_mm };
        assert_eq!(FootingMesh::parse("T16@150"), Ok(mesh(16.0, 150.0)));
        assert_eq!(FootingMesh::parse(" y 12 @ 200 "), Ok(mesh(12.0, 200.0)));
        assert_eq!(FootingMesh::parse("16@150"), Ok(mesh(16.0, 150.0)));
        assert!(FootingMesh::parse("T16").is_err());
        assert!(FootingMesh::parse("T16.5@150").is_err());
        assert!(FootingMesh::parse("T16@20").is_err());
        assert!(FootingMesh::parse("T60@150").is_err());
        // The bar reader takes units and zone pairs; a mesh is typed in mm with one spacing.
        for typed in ["T16@15cm", "T16mm@150", "T16@150/200"] {
            assert!(FootingMesh::parse(typed).is_err(), "{typed}");
        }
        assert_eq!(mesh(16.0, 150.0).text(), "T16@150");
        // The Egyptian per-metre notation: the count of bars to the metre of width, whatever the sign is written
        // as, is a spacing of 1000 / the count, and is shown back as a count (the engineer 2026-11-22).
        let sixth = mesh(14.0, 1000.0 / 6.0);
        for typed in ["6T14/m", "6\u{2205}14/M", "6 \u{03A6} 14 / m", "6 T 14/m"] {
            assert_eq!(FootingMesh::parse(typed), Ok(sixth), "{typed}");
        }
        assert_eq!(sixth.text(), "6T14/m");
        assert_eq!(mesh(14.0, 200.0).text(), "T14@200", "a whole spacing keeps its own form");
        assert_eq!(FootingMesh::parse("5T12/m"), Ok(mesh(12.0, 200.0)));
        assert!(FootingMesh::parse("6T14@150/m").is_err());
        assert!(FootingMesh::parse("T14/m").is_err());
        assert!(FootingMesh::parse("0T14/m").is_err());
        assert!(FootingMesh::parse("30T14/m").is_err(), "a spacing under 50 mm is refused");
        assert_eq!(FootingBars::parse_meshes("6T14/m"), Ok(Some([sixth; 2])));
        assert_eq!(FootingBars::parse_meshes("6T14/m / 7T12/m"), Ok(Some([sixth, mesh(12.0, 1000.0 / 7.0)])));
        assert_eq!(FootingBars::parse_meshes("6T14/m / T14@200"), Ok(Some([sixth, mesh(14.0, 200.0)])));
        assert_eq!(FootingBars::meshes_text([sixth, mesh(12.0, 1000.0 / 7.0)]), "6T14/m / 7T12/m");
        assert_eq!(FootingBars::parse_meshes("  "), Ok(None));
        assert_eq!(FootingBars::parse_meshes("T16@150"), Ok(Some([mesh(16.0, 150.0); 2])));
        let two = [mesh(16.0, 150.0), mesh(14.0, 200.0)];
        assert_eq!(FootingBars::parse_meshes("T16@150 / T14@200"), Ok(Some(two)));
        assert!(FootingBars::parse_meshes("T16@150/T14@200/T12@100").is_err());
        assert_eq!(FootingBars::meshes_text(two), "T16@150 / T14@200");
        assert_eq!(FootingBars::meshes_text([mesh(16.0, 150.0); 2]), "T16@150");
        let bars = FootingBars { bottom: two, top: None, cover_mm: 10.0, shape: FootingBarShape::Auto, tie_mm: None, tie_split: false };
        assert!(matches!(
            checked_footing_bars(bars),
            Err(StructError::InvalidFootingBars { what: "cover (mm)", .. })
        ));
    }

    #[test]
    fn a_footings_bar_shape_is_typed_checked_and_read_with_its_reinforcement() {
        assert_eq!(FootingBarShape::parse(""), Ok(FootingBarShape::Auto));
        assert_eq!(FootingBarShape::parse(" auto "), Ok(FootingBarShape::Auto));
        assert_eq!(FootingBarShape::parse("l"), Ok(FootingBarShape::L));
        assert_eq!(FootingBarShape::parse("U"), Ok(FootingBarShape::U));
        assert!(FootingBarShape::parse("Z").is_err());
        let mesh = |diameter_mm, spacing_mm| FootingMesh { diameter_mm, spacing_mm };
        let bars = FootingBars::from_texts("T16@150 / T14@200", "", "75mm", "U", "", false).expect("typed bars").expect("bars");
        assert_eq!(
            bars,
            FootingBars {
                bottom: [mesh(16.0, 150.0), mesh(14.0, 200.0)],
                top: None,
                cover_mm: 75.0,
                shape: FootingBarShape::U,
                tie_mm: None,
                tie_split: false,
            }
        );
        let plain = FootingBars::from_texts("T16@150", "T12@200", "", "", "", false).expect("typed bars").expect("bars");
        assert_eq!((plain.cover_mm, plain.shape, plain.top.is_some()), (DEFAULT_FOOTING_COVER_MM, FootingBarShape::Auto, true));
        // No bottom mesh is no reinforcement; a cover under 20 mm is refused.
        assert_eq!(FootingBars::from_texts(" ", "T12@200", "75", "L", "T12", true), Ok(None));
        assert!(FootingBars::from_texts("T16@150", "", "10", "", "", false).is_err());
        assert!(FootingBars::from_texts("T16@150", "", "75", "Z", "", false).is_err());
    }

    /// A footing's perimeter tie is format 13: the values of format 9 (or 12), then the diameter; cut in two bars it is format 14,
    /// with the flag 1 after the diameter. A footing without the tie is written as it always was, and an older format reads as
    /// "no tie".
    #[test]
    fn a_footings_perimeter_tie_is_format_thirteen_and_reads_back() {
        assert_eq!(FootingBars::parse_tie(""), Ok(None));
        assert_eq!(FootingBars::parse_tie(" T12 "), Ok(Some(12.0)));
        assert_eq!(FootingBars::parse_tie("12mm"), Ok(Some(12.0)));
        assert!(FootingBars::parse_tie("T1x").is_err());
        let mesh = |diameter_mm, spacing_mm| FootingMesh { diameter_mm, spacing_mm };
        let bars = |shape, tie_mm| FootingBars {
            bottom: [mesh(16.0, 150.0), mesh(14.0, 200.0)],
            top: None,
            cover_mm: DEFAULT_FOOTING_COVER_MM,
            shape,
            tie_mm,
            tie_split: false,
        };
        let record = |bars| {
            StructRecord::Object(StructKind::Footing {
                width_cm: 200.0,
                length_cm: 220.0,
                depth_cm: 50.0,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: "F1".to_owned(),
                founding_m: None,
                bars: Some(bars),
                polygon: None,
            })
        };
        // Without the tie: the bytes of format 9 and of format 12, as before.
        let plain = record(bars(FootingBarShape::Auto, None)).encode().expect("encodes");
        assert_eq!((plain[1].clone(), plain.len()), (XDataValue::Integer16(FOOTING_BARS_FORMAT_VERSION), 21));
        let shaped = record(bars(FootingBarShape::U, None)).encode().expect("encodes");
        assert_eq!((shaped[1].clone(), shaped.len()), (XDataValue::Integer16(FOOTING_SHAPE_FORMAT_VERSION), 22));
        // With it: format 13, one more value, after the shape when the shape is chosen.
        for (shape, extra) in [(FootingBarShape::Auto, 0), (FootingBarShape::U, 1)] {
            let tied = record(bars(shape, Some(12.0)));
            let stored = tied.encode().expect("a footing with a perimeter tie encodes");
            assert_eq!(stored[1], XDataValue::Integer16(FOOTING_TIE_FORMAT_VERSION));
            assert_eq!(stored.len(), 22 + extra);
            assert_eq!(stored[2..21], plain[2..]);
            assert_eq!(stored.last(), Some(&XDataValue::Real(12.0)));
            assert_eq!(StructRecord::decode(&stored), Ok(tied));
            // Format 13 without the diameter, and the diameter in format 12, are not records this build wrote.
            let mut without = stored.clone();
            without.pop();
            assert_eq!(StructRecord::decode(&without), Err(StructError::Malformed));
            let mut older = stored.clone();
            older[1] = XDataValue::Integer16(FOOTING_SHAPE_FORMAT_VERSION);
            assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
        }
        // The records of format 9 and 12 read as no tie.
        for stored in [plain, shaped] {
            let StructRecord::Object(StructKind::Footing { bars: Some(read), .. }) =
                StructRecord::decode(&stored).expect("an older footing reads")
            else {
                panic!("a footing");
            };
            assert_eq!(read.tie_mm, None);
        }
        // A tie cut in two bars is format 14: the format 13 values, then the flag 1; a tie left as one bar stays at 13.
        for (shape, extra) in [(FootingBarShape::Auto, 0), (FootingBarShape::U, 1)] {
            let split = record(FootingBars { tie_split: true, ..bars(shape, Some(12.0)) });
            let stored = split.encode().expect("a footing with a split perimeter tie encodes");
            assert_eq!(stored[1], XDataValue::Integer16(FOOTING_TIE_SPLIT_FORMAT_VERSION));
            assert_eq!(stored.len(), 23 + extra);
            assert_eq!(&stored[stored.len() - 2..], [XDataValue::Real(12.0), XDataValue::Integer16(1)]);
            assert_eq!(StructRecord::decode(&stored), Ok(split));
            // Format 14 without the flag, with the flag in format 13, or with a flag other than 1 are not records this build wrote.
            let mut without = stored.clone();
            without.pop();
            assert_eq!(StructRecord::decode(&without), Err(StructError::Malformed));
            let mut older = stored.clone();
            older[1] = XDataValue::Integer16(FOOTING_TIE_FORMAT_VERSION);
            assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
            let mut zero = stored.clone();
            *zero.last_mut().expect("a value") = XDataValue::Integer16(0);
            assert_eq!(StructRecord::decode(&zero), Err(StructError::Malformed));
        }
        // The option means nothing without a tie diameter: it is not stored and not kept.
        let lone = FootingBars { tie_split: true, ..bars(FootingBarShape::Auto, None) };
        assert_eq!(record(lone).encode().expect("encodes")[1], XDataValue::Integer16(FOOTING_BARS_FORMAT_VERSION));
        assert!(!checked_footing_bars(lone).expect("checked").tie_split);
        assert!(checked_footing_bars(FootingBars { tie_split: true, ..bars(FootingBarShape::Auto, Some(12.0)) })
            .expect("checked")
            .tie_split);
        // A tie is a whole 6 to 50 mm bar.
        assert!(checked_footing_bars(bars(FootingBarShape::Auto, Some(12.0))).is_ok());
        assert!(checked_footing_bars(bars(FootingBarShape::Auto, Some(5.0))).is_err());
        assert!(checked_footing_bars(bars(FootingBarShape::Auto, Some(12.5))).is_err());
    }

    #[test]
    fn the_tags_and_the_piece_layout_are_the_ones_the_plugin_reads() {
        let tag_of = |record: StructRecord| {
            let values = record.encode().expect("a valid record encodes");
            match values[2] {
                XDataValue::Integer16(tag) => tag,
                ref other => panic!("the tag is an Integer16, not {other:?}"),
            }
        };
        let column = StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 70.0,
            state: ColumnState::Continuous,
            rebar: None,
        });
        let beam = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        });
        let slab = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        });
        let wall = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        });
        let piece = StructRecord::Piece {
            part: PieceKind::Ribs,
            parent: Handle::new(0x2A),
        };
        assert_eq!(tag_of(column), 0);
        assert_eq!(tag_of(beam), 1);
        assert_eq!(tag_of(slab), 2);
        assert_eq!(tag_of(StructRecord::Object(StructKind::Opening)), 3);
        assert_eq!(tag_of(piece.clone()), 4);
        assert_eq!(tag_of(wall), 5);
        assert_eq!(tag_of(StructRecord::Object(StructKind::ColumnGroup)), 6);
        // A footing is tag 7, written at format version 8: [signature, version, 7, B, L, depth, PC
        // projection, PC thickness, name, has-founding flag, founding in metres].
        let footing = StructRecord::Object(StructKind::Footing {
            width_cm: 200.0,
            length_cm: 220.0,
            depth_cm: 50.0,
            pc_projection_cm: 10.0,
            pc_thickness_cm: 10.0,
            name: "F1".to_owned(),
            founding_m: Some(6.15),
            bars: None,
            polygon: None,
        });
        assert_eq!(tag_of(footing.clone()), 7);
        let values = footing.encode().expect("a footing encodes");
        assert_eq!(values[1], XDataValue::Integer16(FOOTING_FORMAT_VERSION));
        assert_eq!(values.len(), 11);
        assert_eq!(StructRecord::decode(&values), Ok(footing.clone()));
        // With its reinforcement (SD1 step 5b) it is format 9: the 8 values, then the bottom mesh
        // along B and along L, the top flag and its two meshes, and the cover.
        let mesh = |diameter_mm, spacing_mm| FootingMesh { diameter_mm, spacing_mm };
        for top in [None, Some([mesh(12.0, 200.0), mesh(12.0, 250.0)])] {
            let mut reinforced = footing.clone();
            if let StructRecord::Object(StructKind::Footing { bars, .. }) = &mut reinforced {
                *bars = Some(FootingBars {
                    bottom: [mesh(16.0, 150.0), mesh(14.0, 200.0)],
                    top,
                    cover_mm: DEFAULT_FOOTING_COVER_MM,
                    shape: FootingBarShape::Auto,
                    tie_mm: None,
                    tie_split: false,
                });
            }
            let values = reinforced.encode().expect("a reinforced footing encodes");
            assert_eq!(values[1], XDataValue::Integer16(FOOTING_BARS_FORMAT_VERSION));
            assert_eq!(values.len(), 21);
            assert_eq!(StructRecord::decode(&values), Ok(reinforced.clone()));
            // An older format with the tail is not a record this build wrote.
            let mut older = values.clone();
            older[1] = XDataValue::Integer16(FOOTING_FORMAT_VERSION);
            assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
            // A chosen shape is format 12: the same values, then one more after the cover (1 for L, 2 for U). Auto
            // is stored as above, so a footing stored before the choice existed reads as Auto and is written
            // again byte for byte.
            for (shape, code) in [(FootingBarShape::L, 1), (FootingBarShape::U, 2)] {
                let mut chosen = reinforced.clone();
                if let StructRecord::Object(StructKind::Footing { bars: Some(bars), .. }) = &mut chosen {
                    bars.shape = shape;
                }
                let stored = chosen.encode().expect("a footing with a chosen shape encodes");
                assert_eq!(stored.len(), 22);
                assert_eq!(stored[1], XDataValue::Integer16(FOOTING_SHAPE_FORMAT_VERSION));
                assert_eq!(stored[2..21], values[2..]);
                assert_eq!(stored[21], XDataValue::Integer16(code));
                assert_eq!(StructRecord::decode(&stored), Ok(chosen));
                // A code that is no shape, a second value, the shape at the format before it, and format 12
                // with no shape are not records this build wrote.
                for bad in [vec![XDataValue::Integer16(0)], vec![XDataValue::Integer16(3)], vec![
                    XDataValue::Integer16(code),
                    XDataValue::Integer16(code),
                ]] {
                    let mut damaged = stored[..21].to_vec();
                    damaged.extend(bad);
                    assert_eq!(StructRecord::decode(&damaged), Err(StructError::Malformed));
                }
                let mut older = stored.clone();
                older[1] = XDataValue::Integer16(FOOTING_BARS_FORMAT_VERSION);
                assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
                assert_eq!(StructRecord::decode(&stored[..21]), Err(StructError::Malformed));
            }
        }
        // A strap beam is format 9 too: no older build knows its kind.
        let strap = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 80.0,
            kind: BeamKind::Strap,
            upper_cm: 0.0,
            rebar: None,
        });
        let values = strap.encode().expect("a strap beam encodes");
        assert_eq!(values[1], XDataValue::Integer16(FOOTING_BARS_FORMAT_VERSION));
        assert_eq!(StructRecord::decode(&values), Ok(strap));

        // A piece is [signature, version, tag 4, part, parent handle].
        let values = piece.encode().expect("a piece with a parent encodes");
        assert_eq!(values.len(), 5);
        assert_eq!(
            values[3..],
            [
                XDataValue::Integer16(PieceKind::Ribs.code()),
                XDataValue::Handle(Handle::new(0x2A)),
            ]
        );

        // The labels of a column, a beam and a wall are pieces like any other: the part code,
        // then the parent's handle. The wall mark is part 9 (10 and 11 are reserved for the
        // slab level); the plugin reads every piece by its tag and parent alone.
        for (part, code) in [
            (PieceKind::ColumnMark, 7),
            (PieceKind::BeamMark, 8),
            (PieceKind::WallMark, 9),
        ] {
            let label = StructRecord::Piece {
                part,
                parent: Handle::new(0x2A),
            };
            assert_eq!(part.code(), code, "{part:?}");
            assert_eq!(tag_of(label.clone()), 4, "{part:?}");
            let values = label.encode().expect("a label piece encodes");
            assert_eq!(
                values[3..],
                [
                    XDataValue::Integer16(code),
                    XDataValue::Handle(Handle::new(0x2A)),
                ],
                "{part:?}"
            );
            assert_eq!(StructRecord::decode(&values), Ok(label), "{part:?}");
        }
        assert_eq!(PieceKind::from_code(9), Some(PieceKind::WallMark));
        assert_eq!(PieceKind::WallMark.label(), "Wall mark");
    }

    #[test]
    fn an_old_slab_record_without_band_reads_with_thirty_centimetres() {
        let record = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        });
        let mut values = record.encode().unwrap();
        values.pop();
        assert_eq!(StructRecord::decode(&values), Ok(record));
    }

    /// A hollow X slab with the rib type `ص1` (written as an escape here): 12 cm wide,
    /// with its reinforcement as text.
    fn ribbed() -> StructRecord {
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: Some(RibSpec {
                name: "\u{635}1".to_owned(),
                width_cm: 12.0,
                reinforcement: "2T12 + 1T10".to_owned(),
            }),
            level: None,
        })
    }

    #[test]
    fn a_slab_with_a_rib_type_is_written_at_version_three_and_reads_back_equal() {
        let record = ribbed();
        let values = record.encode().expect("a ribbed slab encodes");
        assert_eq!(
            values,
            vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(3),
                XDataValue::Integer16(2),
                XDataValue::Integer16(0),
                XDataValue::Real(25.0),
                XDataValue::Real(30.0),
                XDataValue::String("\u{635}1".to_owned()),
                XDataValue::Real(12.0),
                XDataValue::String("2T12 + 1T10".to_owned()),
            ]
        );
        assert_eq!(StructRecord::decode(&values), Ok(record.clone()));

        // The reinforcement is free text and may be empty; the name is kept as typed.
        let bare = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::Solid,
            thickness_cm: 20.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: Some(RibSpec {
                name: "R1".to_owned(),
                width_cm: 10.0,
                reinforcement: String::new(),
            }),
            level: None,
        });
        let values = bare.encode().unwrap();
        assert_eq!(values[1], XDataValue::Integer16(3));
        assert_eq!(StructRecord::decode(&values), Ok(bare));
    }

    #[test]
    fn a_slab_without_a_rib_type_is_still_written_at_version_two_with_the_same_bytes() {
        let plain = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.5,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        });
        // The values of a slab as every earlier build wrote them: the signature,
        // version 2, the slab tag, the type code, the thickness and the band.
        assert_eq!(
            plain.encode().unwrap(),
            vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(2),
                XDataValue::Integer16(2),
                XDataValue::Integer16(0),
                XDataValue::Real(25.5),
                XDataValue::Real(30.0),
            ]
        );
        assert_eq!(FORMAT_VERSION, 2);
        assert_eq!(MAX_FORMAT_VERSION, 15);
    }

    #[test]
    fn a_beam_with_own_stirrups_is_format_eleven_and_reads_back() {
        use crate::structural::rebar::{tests::beam_sample, BarGroup, BarSet, OwnStirrup, OwnStirrups};
        let six = BarSet::new(&[BarGroup { n: 6, dia: 16, layer: 1 }]).expect("six bottom bars");
        let plain = BeamBars { bottom: six, ..beam_sample() };
        let own = OwnStirrups::new(&[OwnStirrup::Single(2), OwnStirrup::Rectangle(1, 4)]).expect("R1-4 S2");
        let with = BeamBars { stirrups: Stirrups { legs: 5, own: Some(own), ..plain.stirrups }, ..plain };
        assert_eq!(with.validate(), Ok(()));
        let record = |bars: BeamBars| {
            StructRecord::Object(StructKind::Beam {
                width_cm: 25.0,
                depth_cm: 80.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: Some(bars),
            })
        };
        // Without own stirrups: format 10, nothing after the middle pitch (the stored values as before).
        let before = record(plain).encode().expect("encodes");
        assert_eq!(before[1], XDataValue::Integer16(BEAM_BARS_FORMAT_VERSION));
        assert_eq!(StructRecord::decode(&before), Ok(record(plain)), "an old record reads as no own stirrups");
        // With them: format 11, the same values, then the count and each stirrup's kind and bars.
        let after = record(with).encode().expect("encodes");
        assert_eq!(after[1], XDataValue::Integer16(BEAM_OWN_STIRRUPS_FORMAT_VERSION));
        assert_eq!(after.len(), before.len() + 6, "the count and two stirrups' values");
        assert_eq!(
            after[2..after.len() - 6].iter().zip(&before[2..]).filter(|(a, b)| a != b).count(),
            1,
            "before the tail only the legs differ"
        );
        assert_eq!(
            after[after.len() - 6..],
            [2, 2, 1, 4, 1, 2].map(XDataValue::Integer16),
            "two stirrups: kind 2 (rectangle) on bars 1 and 4, kind 1 (single) on bar 2"
        );
        assert_eq!(StructRecord::decode(&after), Ok(record(with)));
        // A short tail, a long tail and an unknown kind are damage; a format 10 record with the tail is too.
        assert_eq!(StructRecord::decode(&after[..after.len() - 1]), Err(StructError::Malformed));
        let mut long = after.clone();
        long.push(XDataValue::Integer16(0));
        assert_eq!(StructRecord::decode(&long), Err(StructError::Malformed));
        let mut unknown = after.clone();
        let kind = unknown.len() - 5;
        unknown[kind] = XDataValue::Integer16(3);
        assert_eq!(StructRecord::decode(&unknown), Err(StructError::Malformed));
        let mut old = after.clone();
        old[1] = XDataValue::Integer16(BEAM_BARS_FORMAT_VERSION);
        assert_eq!(StructRecord::decode(&old), Err(StructError::Malformed));
        // Own stirrups on a bar the beam does not have are refused before writing.
        let bad = OwnStirrups::new(&[OwnStirrup::Single(9)]).expect("S9");
        let missing = BeamBars { stirrups: Stirrups { legs: 3, own: Some(bad), ..plain.stirrups }, ..plain };
        assert!(record(missing).encode().is_err());
    }

    #[test]
    fn only_a_slab_with_a_rib_type_leaves_version_two() {
        let others = [
            column(),
            StructRecord::Object(StructKind::ColumnGroup),
            StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            }),
            StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Continuous,
            }),
            StructRecord::Object(StructKind::Opening),
            StructRecord::Piece {
                part: PieceKind::RibMark,
                parent: Handle::new(0x2A),
            },
            StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowXY,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            }),
        ];
        for record in others {
            let values = record.encode().unwrap();
            assert_eq!(values[1], XDataValue::Integer16(FORMAT_VERSION), "{record:?}");
        }
        assert_eq!(ribbed().encode().unwrap()[1], XDataValue::Integer16(3));
    }

    #[test]
    fn a_rib_type_with_a_blank_name_is_no_rib_type() {
        // Even with a width that would be refused: there is no rib to check.
        for name in ["", "   ", "\t"] {
            let blank = StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowY,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: Some(RibSpec {
                    name: name.to_owned(),
                    width_cm: 0.0,
                    reinforcement: "2T12".to_owned(),
                }),
                level: None,
            });
            let plain = StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowY,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            });
            assert_eq!(blank.normalized(), Ok(plain.clone()));
            let values = blank.encode().unwrap();
            assert_eq!(values[1], XDataValue::Integer16(2));
            assert_eq!(values.len(), 6);
            assert_eq!(StructRecord::decode(&values), Ok(plain));
        }
    }

    #[test]
    fn a_rib_width_is_a_checked_size_on_write_and_on_read() {
        let with_width = |width_cm| {
            StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: Some(RibSpec {
                    name: "R1".to_owned(),
                    width_cm,
                    reinforcement: String::new(),
                }),
                level: None,
            })
        };
        for bad in [0.0, -1.0, 0.5, 1000.1, f64::NAN, f64::INFINITY] {
            assert!(
                matches!(
                    with_width(bad).encode(),
                    Err(StructError::InvalidSize { name: "Rib width", .. })
                ),
                "rib width {bad} must be refused"
            );
        }
        assert!(matches!(
            with_width(12.34).encode(),
            Err(StructError::FineSize { name: "Rib width", .. })
        ));
        assert_eq!(
            with_width(12.0 + 1.0e-9).encode().unwrap()[7],
            XDataValue::Real(12.0)
        );
        let mut values = ribbed().encode().unwrap();
        values[7] = XDataValue::Real(5000.0);
        let error = StructRecord::decode(&values).unwrap_err();
        assert!(matches!(error, StructError::InvalidSize { name: "Rib width", .. }));
        assert!(error.to_string().contains("Rib width"), "{error}");
    }

    #[test]
    fn a_damaged_ribbed_slab_is_malformed() {
        let mut short = ribbed().encode().unwrap();
        short.pop();
        assert_eq!(StructRecord::decode(&short), Err(StructError::Malformed));

        let mut wrong_kind = ribbed().encode().unwrap();
        wrong_kind[8] = XDataValue::Real(1.0);
        assert_eq!(StructRecord::decode(&wrong_kind), Err(StructError::Malformed));

        let mut unknown_type = ribbed().encode().unwrap();
        unknown_type[3] = XDataValue::Integer16(9);
        assert_eq!(StructRecord::decode(&unknown_type), Err(StructError::Malformed));
    }

    #[test]
    fn sizes_must_be_finite_and_greater_than_zero() {
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let width = StructRecord::Object(StructKind::Column {
                width_cm: bad,
                depth_cm: 70.0,
                state: ColumnState::Continuous,
                rebar: None,
            });
            assert!(
                matches!(
                    width.encode(),
                    Err(StructError::InvalidSize { name: "Width", .. })
                ),
                "width {bad} must be refused"
            );
            // A beam depth of 0 is the unknown depth, a valid record (the test below); every other bad depth is refused.
            if bad != 0.0 {
                let depth = StructRecord::Object(StructKind::Beam {
                    width_cm: 30.0,
                    depth_cm: bad,
                    kind: BeamKind::Dropped,
                    upper_cm: 0.0,
                    rebar: None,
                });
                assert!(
                    matches!(
                        depth.encode(),
                        Err(StructError::InvalidSize { name: "Depth", .. })
                    ),
                    "depth {bad} must be refused"
                );
            }
            let slab = StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::Flat,
                thickness_cm: bad,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            });
            assert!(
                matches!(
                    slab.encode(),
                    Err(StructError::InvalidSize {
                        name: "Thickness",
                        ..
                    })
                ),
                "thickness {bad} must be refused"
            );
            let wall = StructRecord::Object(StructKind::Wall {
                thickness_cm: bad,
                state: ColumnState::Continuous,
            });
            assert!(
                matches!(
                    wall.encode(),
                    Err(StructError::InvalidSize {
                        name: "Thickness",
                        ..
                    })
                ),
                "wall thickness {bad} must be refused"
            );
        }
    }

    #[test]
    fn a_stored_size_that_is_not_valid_is_refused_on_read_and_the_error_names_the_size() {
        // Zero, below a centimetre, above ten metres and non-finite: none is a size
        // this build writes, so none is used, and the error names the field.
        for bad in [0.0, 0.5, 1000.1, 1.0e300, f64::NAN, f64::INFINITY] {
            let mut values = column().encode().unwrap();
            values[3] = XDataValue::Real(bad);
            let error = StructRecord::decode(&values).unwrap_err();
            assert!(
                matches!(error, StructError::InvalidSize { name: "Width", .. }),
                "a stored width of {bad}: {error:?}"
            );
            assert!(error.to_string().contains("Width"), "{error}");
        }
        // A size finer than a layer name shows is named with its value.
        for (stored, shown) in [(30.04, "30.04"), (25.25, "25.25")] {
            let mut values = column().encode().unwrap();
            values[3] = XDataValue::Real(stored);
            let error = StructRecord::decode(&values).unwrap_err();
            assert_eq!(
                error,
                StructError::FineSize {
                    name: "Width",
                    value: stored
                }
            );
            assert_eq!(
                error.to_string(),
                format!(
                    "Width {shown} cm is not a whole multiple of 0.1 cm: sizes are whole 0.1 cm steps."
                )
            );
        }
        // The depth and the other kinds name their own fields.
        let mut depth = column().encode().unwrap();
        depth[4] = XDataValue::Real(2000.0);
        assert!(matches!(
            StructRecord::decode(&depth),
            Err(StructError::InvalidSize { name: "Depth", .. })
        ));
        let mut slab = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::Flat,
            thickness_cm: 20.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
        .encode()
        .unwrap();
        slab[4] = XDataValue::Real(15.55);
        assert!(matches!(
            StructRecord::decode(&slab),
            Err(StructError::FineSize {
                name: "Thickness",
                ..
            })
        ));
    }

    #[test]
    fn a_stored_size_within_coordinate_noise_of_a_tenth_reads_as_that_tenth() {
        let mut values = column().encode().unwrap();
        values[3] = XDataValue::Real(35.000_000_341_915_44);
        assert_eq!(
            StructRecord::decode(&values),
            Ok(StructRecord::Object(StructKind::Column {
                width_cm: 35.0,
                depth_cm: 70.0,
                state: ColumnState::Planted,
                rebar: None,
            }))
        );
    }

    #[test]
    fn a_noisy_measured_size_is_stored_as_its_tenth() {
        let noisy = StructRecord::Object(StructKind::Column {
            width_cm: 35.000_000_341_915_44,
            depth_cm: 69.999_999_6,
            state: ColumnState::Continuous,
            rebar: None,
        });
        let values = noisy.encode().expect("a measured size is within the noise");
        assert_eq!(values[3], XDataValue::Real(35.0));
        assert_eq!(values[4], XDataValue::Real(70.0));
    }

    #[test]
    fn sizes_are_bounded_from_one_centimetre_to_ten_metres() {
        assert_eq!(checked_size("Width", MIN_SIZE_CM), Ok(1.0));
        assert_eq!(checked_size("Width", MAX_SIZE_CM), Ok(1000.0));
        for bad in [0.99, 0.0, -30.0, 1000.1, 1.0e-7, 1.0e300, f64::MAX] {
            assert!(
                matches!(
                    checked_size("Width", bad),
                    Err(StructError::InvalidSize { name: "Width", .. })
                ),
                "{bad} must be out of range"
            );
        }
        // A size the drawing could not name a layer after is refused in words, not
        // spelled out in 300 digits.
        let message = checked_size("Thickness", 1.0e300).unwrap_err().to_string();
        assert!(message.contains("finite"), "{message}");
        assert!(message.contains("centimetres, from 1 to 1000"), "{message}");
        assert!(message.len() < 100, "{message}");
    }

    #[test]
    fn a_size_finer_than_a_tenth_is_refused_and_a_tenth_is_stored_as_typed() {
        for fine in [30.04, 33.3333, 12.25, 1.01] {
            let error = checked_size("Depth", fine).unwrap_err();
            assert!(
                matches!(error, StructError::FineSize { name: "Depth", .. }),
                "{fine}: {error:?}"
            );
            assert!(error.to_string().contains("multiple of 0.1 cm"), "{error}");
        }
        assert_eq!(
            checked_size("Width", 25.25).unwrap_err().to_string(),
            "Width 25.25 cm is not a whole multiple of 0.1 cm: sizes are whole 0.1 cm steps."
        );
        // A size measured from drawn geometry carries coordinate noise: the sample's
        // 35 cm column is 35.00000034191544 cm across.
        assert_eq!(checked_size("Width", 35.000_000_341_915_44), Ok(35.0));
        assert_eq!(checked_size("Width", 34.999_999_7), Ok(35.0));
        // A rectangle genuinely off the step stays refused, with its measure named.
        assert_eq!(
            checked_size("Width", 29.97),
            Err(StructError::FineSize {
                name: "Width",
                value: 29.97
            })
        );
        // The snapped size is the one range checked.
        assert_eq!(checked_size("Width", 0.999_999_999_999_999_9), Ok(1.0));
        assert_eq!(checked_size("Width", 1000.000_000_000_000_2), Ok(1000.0));
        assert!(matches!(
            checked_size("Width", 1000.01),
            Err(StructError::InvalidSize { .. })
        ));
        assert_eq!(checked_size("Depth", 30.1), Ok(30.1));
        assert_eq!(checked_size("Depth", 62.5), Ok(62.5));
        // An evaluated expression carries rounding noise; it is the tenth it means.
        assert_eq!(checked_size("Depth", 30.1 + 0.2), Ok(30.3));
    }

    #[test]
    fn a_measured_size_rounds_half_up_to_the_nearest_tenth_and_says_if_it_moved() {
        // On the step within the noise: kept, not moved.
        assert_eq!(rounded_size("Width", 35.0), Ok((35.0, false)));
        assert_eq!(
            rounded_size("Width", 35.000_000_341_915_44),
            Ok((35.0, false))
        );
        assert_eq!(
            rounded_size("Width", 0.999_999_999_999_999_9),
            Ok((1.0, false))
        );
        // Drawing noise up to 0.01 mm is on the step: the sample's 84.99997 columns.
        assert_eq!(
            rounded_size("Width", 84.999_970_857_123_23),
            Ok((85.0, false))
        );
        assert_eq!(rounded_size("Width", 29.9995), Ok((30.0, false)));
        assert_eq!(rounded_size("Width", 30.0005), Ok((30.0, false)));
        // Beyond it, rounded and reported.
        assert_eq!(rounded_size("Width", 29.998), Ok((30.0, true)));
        assert_eq!(rounded_size("Width", 30.002), Ok((30.0, true)));
        // Off the step: rounded to the nearest tenth, half up.
        assert_eq!(rounded_size("Width", 29.97), Ok((30.0, true)));
        // Either side of a half step, by less than the arithmetic allowance.
        assert_eq!(rounded_size("Depth", 29.949_999_66), Ok((30.0, true)));
        assert_eq!(rounded_size("Depth", 29.950_000_34), Ok((30.0, true)));
        assert_eq!(rounded_size("Depth", 60.04), Ok((60.0, true)));
        assert_eq!(rounded_size("Depth", 60.06), Ok((60.1, true)));
        assert_eq!(rounded_size("Depth", 29.95), Ok((30.0, true)));
        assert_eq!(
            rounded_size("Depth", 29.949_999_999_999_996),
            Ok((30.0, true))
        );
        assert_eq!(rounded_size("Depth", 29.94), Ok((29.9, true)));
        // The rounded size is the one range checked; the error names the measure.
        assert_eq!(rounded_size("Width", 0.96), Ok((1.0, true)));
        assert_eq!(rounded_size("Width", 1000.04), Ok((1000.0, true)));
        assert!(matches!(
            rounded_size("Width", 0.94),
            Err(StructError::InvalidSize { name: "Width", value }) if value == 0.94
        ));
        for bad in [1000.2, 1500.0, f64::NAN, f64::INFINITY, 1.0e300, -5.0] {
            assert!(
                matches!(
                    rounded_size("Width", bad),
                    Err(StructError::InvalidSize { name: "Width", .. })
                ),
                "{bad}"
            );
        }
    }

    #[test]
    fn every_valid_size_reads_back_from_its_layer_text() {
        // The layer name of an object shows `size_text` of its size; for every size
        // the validation lets through, that text is exactly the stored size.
        for tenths in 10..=10_000_u32 {
            let size = f64::from(tenths) / 10.0;
            assert_eq!(checked_size("Width", size), Ok(size), "{size}");
            let text = size_text(size);
            assert_eq!(text.parse::<f64>(), Ok(size), "{size} shown as {text}");
            assert!(text.len() <= 6, "{text}");
        }
    }

    #[test]
    fn a_newer_format_is_reported_not_read() {
        let mut values = column().encode().unwrap();
        values[1] = XDataValue::Integer16(MAX_FORMAT_VERSION + 1);
        let error = StructRecord::decode(&values).unwrap_err();
        assert_eq!(error, StructError::NewerVersion(MAX_FORMAT_VERSION + 1));
        // The message names the newest format this build reads, not the one it writes.
        assert_eq!(
            error.to_string(),
            "Structural record format 16 is newer than this version reads (15)."
        );
    }

    fn beam(kind: BeamKind, upper_cm: f64) -> StructRecord {
        StructRecord::Object(StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 80.0,
            kind,
            upper_cm,
            rebar: None,
        })
    }

    /// A beam whose depth the drawing does not give is stored with depth 0 ([`UNKNOWN_DEPTH_CM`]) and reads back as it was; it
    /// shows as `?` in a compact size and as `unknown` in a layer name. Only a beam may have it: a column's depth of 0 is refused.
    #[test]
    fn a_beam_of_unknown_depth_is_stored_and_read_back_and_shown_as_unknown() {
        for kind in [BeamKind::Dropped, BeamKind::Inverted, BeamKind::Strap] {
            let record = StructRecord::Object(StructKind::Beam {
                width_cm: 25.0,
                depth_cm: UNKNOWN_DEPTH_CM,
                kind,
                upper_cm: if kind == BeamKind::Inverted { 40.0 } else { 0.0 },
                rebar: None,
            });
            let values = record.encode().expect("a beam of unknown depth encodes");
            assert_eq!(StructRecord::decode(&values), Ok(record.clone()), "{kind:?}");
            let mut xdata = ExtendedData::new();
            record.write_xdata(&mut xdata).expect("the record is written");
            assert_eq!(StructRecord::from_xdata(&xdata), Ok(Some(record)));
        }
        assert!(!depth_known(UNKNOWN_DEPTH_CM) && depth_known(60.0) && !depth_known(f64::NAN) && !depth_known(-3.0));
        assert_eq!((depth_text(UNKNOWN_DEPTH_CM), depth_text(60.0)), ("?".to_owned(), "60".to_owned()));
        assert_eq!((depth_layer_text(UNKNOWN_DEPTH_CM), depth_layer_text(62.5)), ("unknown".to_owned(), "62.5".to_owned()));
        // A negative or non-finite beam depth is still refused, and a column's depth of 0 too.
        for bad in [-1.0, f64::NAN] {
            let beam = StructRecord::Object(StructKind::Beam { width_cm: 25.0, depth_cm: bad, kind: BeamKind::Dropped, upper_cm: 0.0, rebar: None });
            assert!(matches!(beam.encode(), Err(StructError::InvalidSize { name: "Depth", .. })));
        }
        let column = StructRecord::Object(StructKind::Column { width_cm: 30.0, depth_cm: 0.0, state: ColumnState::Continuous, rebar: None });
        assert!(matches!(column.encode(), Err(StructError::InvalidSize { name: "Depth", .. })));
    }

    #[test]
    fn rib_under_wall_and_inverted_beams_round_trip_at_version_four() {
        for record in [beam(BeamKind::RibUnderWall, 0.0), beam(BeamKind::Inverted, 40.0)] {
            let values = record.encode().expect("a valid beam encodes");
            assert_eq!(values[1], XDataValue::Integer16(4), "{record:?}");
            assert_eq!(StructRecord::decode(&values), Ok(record.clone()));
            let mut xdata = ExtendedData::new();
            record.write_xdata(&mut xdata).expect("the record is written");
            assert_eq!(StructRecord::from_xdata(&xdata), Ok(Some(record)));
        }
        // An inverted beam stores its upper height after the kind; a rib under wall has
        // no such value, and any other kind keeps no upper height whatever it was given.
        let inverted = beam(BeamKind::Inverted, 40.0).encode().unwrap();
        assert_eq!(inverted.len(), 7);
        assert_eq!(inverted[6], XDataValue::Real(40.0));
        assert_eq!(beam(BeamKind::RibUnderWall, 0.0).encode().unwrap().len(), 6);
        assert_eq!(
            StructRecord::decode(&beam(BeamKind::RibUnderWall, 33.0).encode().unwrap()),
            Ok(beam(BeamKind::RibUnderWall, 0.0))
        );

        // A beam with bars, of every kind (an inverted one after its upper height, a strap
        // beam too), is format 10 and reads back as it was.
        use crate::structural::rebar::{Mm, Pitch, Side};
        let bars = crate::structural::rebar::tests::beam_sample();
        let barred = |kind: BeamKind, upper_cm: f64, bars: BeamBars| {
            StructRecord::Object(StructKind::Beam {
                width_cm: 25.0,
                depth_cm: 80.0,
                kind,
                upper_cm,
                rebar: Some(bars),
            })
        };
        for (kind, upper_cm) in [
            (BeamKind::Dropped, 0.0),
            (BeamKind::Hidden, 0.0),
            (BeamKind::RibUnderWall, 0.0),
            (BeamKind::Inverted, 40.0),
            (BeamKind::Strap, 0.0),
        ] {
            let record = barred(kind, upper_cm, bars);
            let values = record.encode().expect("a beam with bars encodes");
            assert_eq!(values[1], XDataValue::Integer16(BEAM_BARS_FORMAT_VERSION), "{kind:?}");
            assert_eq!(StructRecord::decode(&values), Ok(record.clone()), "{kind:?}");
            let head = if kind == BeamKind::Inverted { 7 } else { 6 };
            assert_eq!(values.len(), head + 31, "{kind:?}");
            assert_eq!(values[head], XDataValue::Integer16(1), "places come first: left and right");
            // A tail one value short or one value long, and no tail at all, are damage.
            assert_eq!(StructRecord::decode(&values[..values.len() - 1]), Err(StructError::Malformed));
            let mut long = values.clone();
            long.push(XDataValue::Integer16(0));
            assert_eq!(StructRecord::decode(&long), Err(StructError::Malformed));
            assert_eq!(StructRecord::decode(&values[..head]), Err(StructError::Malformed), "{kind:?}");
        }
        // A set of five groups is damage: a set holds four at most.
        let mut five = barred(BeamKind::Dropped, 0.0, bars).encode().unwrap();
        assert_eq!(five[8], XDataValue::Integer16(2), "the bottom bars' group count");
        five[8] = XDataValue::Integer16(5);
        assert_eq!(StructRecord::decode(&five), Err(StructError::Malformed));
        // Side bars at a pitch are mode 3: the count first (0 when none is written), the
        // diameter, then the pitch.
        for (n, dia) in [(2, 14), (0, 12)] {
            let side = Side::Pitch { n, dia, pitch: Pitch::Mm(Mm(300.0)) };
            let record = barred(BeamKind::Dropped, 0.0, BeamBars { side: Some(side), ..bars });
            let values = record.encode().expect("a side at a pitch encodes");
            assert_eq!(
                values[28..33],
                [
                    XDataValue::Integer16(3),
                    XDataValue::Integer16(n as i16),
                    XDataValue::Integer16(dia as i16),
                    XDataValue::Integer16(1),
                    XDataValue::Real(300.0),
                ]
            );
            assert_eq!(StructRecord::decode(&values), Ok(record));
        }
    }

    #[test]
    fn dropped_and_hidden_beams_are_still_written_at_version_two() {
        for kind in [BeamKind::Dropped, BeamKind::Hidden] {
            let values = beam(kind, 0.0).encode().unwrap();
            assert_eq!(values[1], XDataValue::Integer16(FORMAT_VERSION), "{kind:?}");
            assert_eq!(values.len(), 6, "{kind:?}");
            assert_eq!(
                values,
                [
                    XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                    XDataValue::Integer16(2),
                    XDataValue::Integer16(TAG_BEAM),
                    XDataValue::Real(25.0),
                    XDataValue::Real(80.0),
                    XDataValue::Integer16(kind.code()),
                ],
                "a beam with no bars is written byte for byte as before"
            );
        }
    }

    #[test]
    fn an_inverted_record_of_an_older_version_or_without_its_upper_height_is_malformed() {
        let mut older = beam(BeamKind::Inverted, 40.0).encode().unwrap();
        older[1] = XDataValue::Integer16(3);
        assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
        let mut missing = beam(BeamKind::Inverted, 40.0).encode().unwrap();
        missing.pop();
        assert_eq!(StructRecord::decode(&missing), Err(StructError::Malformed));
        // A fourth value on a kind that has none is damage too.
        let mut extra = beam(BeamKind::Dropped, 0.0).encode().unwrap();
        extra.push(XDataValue::Real(40.0));
        assert_eq!(StructRecord::decode(&extra), Err(StructError::Malformed));
    }

    #[test]
    fn version_eleven_is_newer_not_malformed() {
        let mut values = beam(BeamKind::Inverted, 40.0).encode().unwrap();
        values[1] = XDataValue::Integer16(MAX_FORMAT_VERSION + 1);
        assert_eq!(
            StructRecord::decode(&values),
            Err(StructError::NewerVersion(MAX_FORMAT_VERSION + 1))
        );
    }

    #[test]
    fn an_upper_height_above_the_depth_is_refused_at_encode() {
        let error = beam(BeamKind::Inverted, 90.0).encode().unwrap_err();
        assert_eq!(
            error,
            StructError::UpperTooHigh {
                upper: 90.0,
                depth: 80.0
            }
        );
        assert_eq!(error.to_string(), "Upper height 90 cm exceeds the depth 80 cm.");
        // The depth itself is the most it can be; none or a fine one is no upper height.
        assert!(beam(BeamKind::Inverted, 80.0).encode().is_ok());
        assert!(matches!(
            beam(BeamKind::Inverted, 0.0).encode(),
            Err(StructError::InvalidSize { name: "Upper height", .. })
        ));
        assert!(matches!(
            beam(BeamKind::Inverted, 40.05).encode(),
            Err(StructError::FineSize { name: "Upper height", .. })
        ));
    }

    #[test]
    fn damaged_payloads_are_malformed() {
        let mut missing_state = column().encode().unwrap();
        missing_state.pop();
        assert_eq!(
            StructRecord::decode(&missing_state),
            Err(StructError::Malformed)
        );

        let mut unknown_state = column().encode().unwrap();
        unknown_state[5] = XDataValue::Integer16(9);
        assert_eq!(
            StructRecord::decode(&unknown_state),
            Err(StructError::Malformed)
        );

        let mut unknown_wall_state = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        })
        .encode()
        .unwrap();
        unknown_wall_state[4] = XDataValue::Integer16(9);
        assert_eq!(
            StructRecord::decode(&unknown_wall_state),
            Err(StructError::Malformed)
        );

        let other_app = [
            XDataValue::String("OTHER".to_owned()),
            XDataValue::Integer16(FORMAT_VERSION),
        ];
        assert_eq!(
            StructRecord::decode(&other_app),
            Err(StructError::Malformed)
        );
    }

    #[test]
    fn a_piece_must_name_its_parent() {
        let piece = StructRecord::Piece {
            part: PieceKind::ColumnHatch,
            parent: Handle::NULL,
        };
        assert_eq!(piece.encode(), Err(StructError::NoParent));
    }

    #[test]
    fn a_wall_thinner_than_a_centimetre_is_refused_on_write_and_on_read() {
        let thin = StructRecord::Object(StructKind::Wall {
            thickness_cm: 0.5,
            state: ColumnState::Continuous,
        });
        assert_eq!(thin.encode(), Err(StructError::ThinWall));
        assert_eq!(checked_wall_thickness(1.0), Ok(1.0));

        let mut values = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        })
        .encode()
        .unwrap();
        values[3] = XDataValue::Real(0.5);
        assert_eq!(StructRecord::decode(&values), Err(StructError::ThinWall));
        // A thickness a hair under a centimetre is the centimetre it measures.
        assert_eq!(checked_wall_thickness(0.999_999_999_999_999_9), Ok(1.0));
        assert_eq!(checked_wall_thickness(0.99), Err(StructError::ThinWall));
    }

    #[test]
    fn choice_labels_round_trip() {
        for state in ColumnState::ALL {
            assert_eq!(ColumnState::from_label(state.label()), Some(*state));
        }
        assert_eq!(SlabType::from_label("Hollow XY"), Some(SlabType::HollowXY));
        assert_eq!(ColumnState::from_label("Bogus"), None);
    }

    #[test]
    fn size_text_drops_zeros_and_keeps_needed_decimals() {
        assert_eq!(size_text(30.0), "30");
        assert_eq!(size_text(30.5), "30.5");
        assert_eq!(size_text(25.25), "25.25");
        assert_eq!(size_text(0.5), "0.5");
        assert_eq!(size_text(100.0), "100");
    }

    /// The frame edge the tests store: the third edge of a four-cornered outline, run backwards.
    const EDGE: FrameEdge = FrameEdge {
        corners: 4,
        index: 2,
        reversed: true,
        clockwise: true,
    };

    /// A hollow X slab of 25 cm with a level of `cm` at `spot` and no rib type.
    fn leveled(cm: f64, spot: MarkSpot) -> StructRecord {
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: Some(SlabLevel { cm, spot }),
        })
    }

    #[test]
    fn a_slab_with_a_level_is_written_at_version_five_and_reads_back_equal() {
        // The default place: the rib fields empty and 0, then the level, nothing more.
        let centre = leveled(-30.0, MarkSpot::Centre);
        let values = centre.encode().expect("a slab with a level encodes");
        assert_eq!(
            values,
            vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(5),
                XDataValue::Integer16(2),
                XDataValue::Integer16(0),
                XDataValue::Real(25.0),
                XDataValue::Real(30.0),
                XDataValue::String(String::new()),
                XDataValue::Real(0.0),
                XDataValue::String(String::new()),
                XDataValue::Real(-30.0),
            ]
        );
        assert_eq!(StructRecord::decode(&values), Ok(centre));

        // A picked place adds the two offsets and the frame edge (corner count, index and way):
        // two Reals and four Integer16, so 16 values in all.
        let picked = leveled(
            15.0,
            MarkSpot::At {
                u: 0.25,
                v: -0.125,
                edge: EDGE,
            },
        );
        let values = picked.encode().unwrap();
        assert_eq!(values.len(), 16);
        assert_eq!(values[1], XDataValue::Integer16(5));
        assert_eq!(values[9], XDataValue::Real(15.0));
        assert_eq!(values[10], XDataValue::Real(0.25));
        assert_eq!(values[11], XDataValue::Real(-0.125));
        assert_eq!(values[12], XDataValue::Integer16(4));
        assert_eq!(values[13], XDataValue::Integer16(2));
        assert_eq!(values[14], XDataValue::Integer16(-1));
        assert_eq!(values[15], XDataValue::Integer16(-1));
        assert_eq!(StructRecord::decode(&values), Ok(picked));
    }

    #[test]
    fn a_slab_with_a_rib_type_and_a_level_keeps_both() {
        let StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            ..
        }) = ribbed()
        else {
            unreachable!("ribbed() is a slab");
        };
        let both = StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            level: Some(SlabLevel {
                cm: -12.5,
                spot: MarkSpot::Centre,
            }),
        });
        let values = both.encode().unwrap();
        assert_eq!(values[1], XDataValue::Integer16(5));
        assert_eq!(values[6], XDataValue::String("\u{635}1".to_owned()));
        assert_eq!(values[7], XDataValue::Real(12.0));
        assert_eq!(values[8], XDataValue::String("2T12 + 1T10".to_owned()));
        assert_eq!(values[9], XDataValue::Real(-12.5));
        assert_eq!(StructRecord::decode(&values), Ok(both));
    }

    #[test]
    fn a_level_of_nothing_is_no_level_and_the_slab_stays_at_version_two() {
        for cm in [0.0, -0.0, 0.04, -0.04] {
            let flat = leveled(
                cm,
                MarkSpot::At {
                    u: 0.5,
                    v: 0.5,
                    edge: EDGE,
                },
            );
            let plain = StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            });
            assert_eq!(flat.normalized(), Ok(plain.clone()), "{cm}");
            let values = flat.encode().unwrap();
            assert_eq!(values, plain.encode().unwrap(), "{cm}");
            assert_eq!(values[1], XDataValue::Integer16(FORMAT_VERSION));
            assert_eq!(values.len(), 6);
        }
    }

    #[test]
    fn a_level_is_checked_and_snapped_to_a_millimetre() {
        assert_eq!(checked_level(-30.0), Ok(-30.0));
        assert_eq!(checked_level(-30.04), Ok(-30.0));
        assert_eq!(checked_level(12.46), Ok(12.5));
        assert_eq!(checked_level(0.04), Ok(0.0));
        assert!(checked_level(-0.04).unwrap().is_sign_positive());
        assert_eq!(checked_level(MAX_LEVEL_CM), Ok(MAX_LEVEL_CM));
        assert_eq!(checked_level(-MAX_LEVEL_CM), Ok(-MAX_LEVEL_CM));
        for bad in [MAX_LEVEL_CM + 1.0, -MAX_LEVEL_CM - 1.0, f64::NAN, f64::INFINITY] {
            assert!(
                matches!(checked_level(bad), Err(StructError::InvalidLevel { .. })),
                "{bad}"
            );
            assert!(
                matches!(
                    leveled(bad, MarkSpot::Centre).encode(),
                    Err(StructError::InvalidLevel { .. })
                ),
                "{bad}"
            );
        }
        assert_eq!(
            StructError::InvalidLevel { value: 2000.0 }.to_string(),
            "The slab level must be a number of metres from -10 to 10 (got 20)."
        );
        // The picked place is held to a like rule, a number and not far away; a value
        // outside it is a damaged record, not something the engineer typed.
        for bad in [f64::NAN, f64::INFINITY, 101.0, -101.0] {
            for spot in [
                MarkSpot::At {
                    u: bad,
                    v: 0.0,
                    edge: EDGE,
                },
                MarkSpot::At {
                    u: 0.0,
                    v: bad,
                    edge: EDGE,
                },
            ] {
                assert_eq!(
                    leveled(-30.0, spot).encode(),
                    Err(StructError::Malformed),
                    "{spot:?}"
                );
            }
        }
    }

    #[test]
    fn a_damaged_level_record_is_refused_on_read() {
        let good = leveled(
            -30.0,
            MarkSpot::At {
                u: 0.1,
                v: 0.2,
                edge: EDGE,
            },
        )
        .encode()
        .unwrap();
        // A place with part of its frame edge missing, or a stray value after it, is damage.
        for kept in [7, 8, 9, 12, 13, 14, 15] {
            assert_eq!(
                StructRecord::decode(&good[..kept]),
                Err(StructError::Malformed),
                "{kept} values"
            );
        }
        // A cut right after the first offset is the one that cannot be told: a real after
        // the level of the default place is the slab's topping (here 0.1 cm), so it reads as
        // that, a valid record, never as a place with its edge missing.
        assert_eq!(
            StructRecord::decode(&good[..11]),
            Ok(StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::HollowX,
                thickness_cm: 25.0,
                band_cm: 30.0,
                topping_cm: 0.1,
                rib: None,
                level: Some(SlabLevel {
                    cm: -30.0,
                    spot: MarkSpot::Centre,
                }),
            }))
        );
        // An edge that cannot be one of the outline's: too few corners, an index past them, a
        // way that is neither +1 nor -1, a negative count or index.
        for (position, bad) in [
            (12, 2),
            (12, -4),
            (13, 4),
            (13, -1),
            (14, 0),
            (14, 2),
            (15, 0),
            (15, 2),
        ] {
            let mut damaged = good.clone();
            damaged[position] = XDataValue::Integer16(bad);
            assert_eq!(
                StructRecord::decode(&damaged),
                Err(StructError::Malformed),
                "value {position} = {bad}"
            );
        }
        // A stray value that is not a real after the place, or two reals, is damage; one real
        // is the topping.
        let mut extra = good.clone();
        extra.push(XDataValue::Integer16(1));
        assert_eq!(StructRecord::decode(&extra), Err(StructError::Malformed));
        let mut extra = good.clone();
        extra.push(XDataValue::Real(1.0));
        extra.push(XDataValue::Real(2.0));
        assert_eq!(StructRecord::decode(&extra), Err(StructError::Malformed));
        let mut topped = good.clone();
        topped.push(XDataValue::Real(1.0));
        assert!(matches!(
            StructRecord::decode(&topped),
            Ok(StructRecord::Object(StructKind::Slab { topping_cm, .. })) if topping_cm == 1.0
        ));
        // The level body under an older version is not a slab any build wrote.
        let mut older = good.clone();
        older[1] = XDataValue::Integer16(4);
        assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
        // A level that is not a number is damage, not a level.
        let mut text = good.clone();
        text[9] = XDataValue::Real(f64::NAN);
        assert!(matches!(
            StructRecord::decode(&text).and_then(|record| record.normalized()),
            Err(StructError::InvalidLevel { .. })
        ));
        // A version 5 slab without a level is not a record this build writes.
        let mut bare = leveled(-30.0, MarkSpot::Centre).encode().unwrap();
        bare.pop();
        assert_eq!(StructRecord::decode(&bare), Err(StructError::Malformed));
    }

    /// A hollow slab of `slab_type` with no rib type and no level.
    fn with_topping(slab_type: SlabType, thickness_cm: f64, topping_cm: f64) -> StructRecord {
        StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm: 30.0,
            topping_cm,
            rib: None,
            level: None,
        })
    }

    #[test]
    fn the_default_topping_is_not_written_and_every_older_record_reads_with_it() {
        assert_eq!(DEFAULT_TOPPING_CM, 7.0);
        // Plain slab: the six values it always was, at format 2.
        let plain = with_topping(SlabType::HollowXY, 32.0, 7.0);
        let values = plain.encode().unwrap();
        assert_eq!(
            values,
            vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(FORMAT_VERSION),
                XDataValue::Integer16(2),
                XDataValue::Integer16(2),
                XDataValue::Real(32.0),
                XDataValue::Real(30.0),
            ]
        );
        assert_eq!(StructRecord::decode(&values), Ok(plain));
        // The rib type and the level, each as it was written before the topping.
        assert_eq!(ribbed().encode().unwrap().len(), 9);
        assert_eq!(ribbed().encode().unwrap()[1], XDataValue::Integer16(3));
        assert_eq!(leveled(-30.0, MarkSpot::Centre).encode().unwrap().len(), 10);
        assert_eq!(
            leveled(-30.0, MarkSpot::At { u: 0.25, v: -0.125, edge: EDGE }).encode().unwrap().len(),
            16
        );
        // Records of format 1 to 3 (no level, no topping) read with the default one.
        for (version, body) in [
            (1, vec![XDataValue::Integer16(0), XDataValue::Real(25.0)]),
            (
                2,
                vec![XDataValue::Integer16(1), XDataValue::Real(25.0), XDataValue::Real(30.0)],
            ),
            (
                3,
                vec![
                    XDataValue::Integer16(0),
                    XDataValue::Real(25.0),
                    XDataValue::Real(30.0),
                    XDataValue::String("\u{635}1".to_owned()),
                    XDataValue::Real(12.0),
                    XDataValue::String("2T12".to_owned()),
                ],
            ),
        ] {
            let mut values = vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(version),
                XDataValue::Integer16(2),
            ];
            values.extend(body);
            assert!(
                matches!(
                    StructRecord::decode(&values),
                    Ok(StructRecord::Object(StructKind::Slab { topping_cm, .. })) if topping_cm == 7.0
                ),
                "format {version}: {values:?}"
            );
        }
    }

    #[test]
    fn a_topping_other_than_the_default_is_the_last_value_of_a_version_five_slab() {
        // No rib type and no level: empty rib fields and a level of 0 first, so the body is 8 values.
        let plain = with_topping(SlabType::HollowY, 32.0, 9.0);
        let values = plain.encode().unwrap();
        assert_eq!(
            values,
            vec![
                XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                XDataValue::Integer16(5),
                XDataValue::Integer16(2),
                XDataValue::Integer16(1),
                XDataValue::Real(32.0),
                XDataValue::Real(30.0),
                XDataValue::String(String::new()),
                XDataValue::Real(0.0),
                XDataValue::String(String::new()),
                XDataValue::Real(0.0),
                XDataValue::Real(9.0),
            ]
        );
        assert_eq!(StructRecord::decode(&values), Ok(plain));
        // After the level at its default place.
        let centred = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 32.0,
            band_cm: 30.0,
            topping_cm: 9.5,
            rib: None,
            level: Some(SlabLevel { cm: -30.0, spot: MarkSpot::Centre }),
        });
        let values = centred.encode().unwrap();
        assert_eq!((values.len(), values[9].clone(), values[10].clone()), (11, XDataValue::Real(-30.0), XDataValue::Real(9.5)));
        assert_eq!(StructRecord::decode(&values), Ok(centred));
        // After a picked place, with a rib type: all of it comes back.
        let everything = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowXY,
            thickness_cm: 32.0,
            band_cm: 40.0,
            topping_cm: 12.0,
            rib: Some(RibSpec {
                name: "\u{635}1".to_owned(),
                width_cm: 12.0,
                reinforcement: "2T12 + 1T10".to_owned(),
            }),
            level: Some(SlabLevel {
                cm: 15.0,
                spot: MarkSpot::At { u: 0.25, v: -0.125, edge: EDGE },
            }),
        });
        let values = everything.encode().unwrap();
        assert_eq!(values.len(), 17);
        assert_eq!(values[1], XDataValue::Integer16(5));
        assert_eq!(values[16], XDataValue::Real(12.0));
        assert_eq!(StructRecord::decode(&values), Ok(everything));
        // A level of 0 (no level) before a topping is no level.
        let mut zero = with_topping(SlabType::HollowX, 32.0, 9.0).encode().unwrap();
        zero[9] = XDataValue::Real(0.0);
        assert_eq!(
            StructRecord::decode(&zero),
            Ok(with_topping(SlabType::HollowX, 32.0, 9.0))
        );
        // A solid slab keeps a topping it was given as stored data: only a length is asked of it.
        let solid = with_topping(SlabType::Solid, 10.0, 12.0);
        assert_eq!(StructRecord::decode(&solid.encode().unwrap()), Ok(solid));
    }

    #[test]
    fn a_hollow_topping_must_be_a_length_under_the_thickness_and_a_damaged_one_is_refused() {
        // The rule of the tool: more than 0 and less than the thickness, in tenths of a cm.
        assert_eq!(checked_topping(7.0, 25.0, true), Ok(7.0));
        assert_eq!(checked_topping(0.1, 25.0, true), Ok(0.1));
        assert_eq!(checked_topping(24.9, 25.0, true), Ok(24.9));
        assert_eq!(checked_topping(7.0000004, 25.0, true), Ok(7.0), "within the noise of a tenth");
        assert!(matches!(checked_topping(7.04, 25.0, true), Err(StructError::FineSize { .. })));
        for bad in [0.0, -1.0, f64::NAN, f64::INFINITY, 1.0e9] {
            assert!(
                matches!(checked_topping(bad, 25.0, true), Err(StructError::InvalidTopping { .. })),
                "{bad}"
            );
        }
        assert_eq!(
            checked_topping(25.0, 25.0, true),
            Err(StructError::ToppingTooThick { topping: 25.0, thickness: 25.0 })
        );
        assert!(matches!(checked_topping(30.0, 25.0, true), Err(StructError::ToppingTooThick { .. })));
        assert!(matches!(checked_topping(7.25, 25.0, true), Err(StructError::FineSize { .. })));
        // Not hollow: no ceiling from the thickness.
        assert_eq!(checked_topping(30.0, 25.0, false), Ok(30.0));
        assert_eq!(
            StructError::ToppingTooThick { topping: 25.0, thickness: 25.0 }.to_string(),
            "Topping 25 cm must be less than the slab thickness 25 cm: the rib depth is the thickness minus the topping."
        );
        // A hollow record written before the topping, of a thickness the default topping is not under,
        // is a record this build refuses with the reason: the topping is not a reading of the old file.
        let thin = vec![
            XDataValue::String("STRUCTURAL_RECORD".to_owned()),
            XDataValue::Integer16(FORMAT_VERSION),
            XDataValue::Integer16(2),
            XDataValue::Integer16(0),
            XDataValue::Real(6.0),
            XDataValue::Real(30.0),
        ];
        assert_eq!(
            StructRecord::decode(&thin),
            Err(StructError::ToppingTooThick { topping: 7.0, thickness: 6.0 })
        );
        // On write, a hollow slab whose topping is not under its thickness is refused.
        assert_eq!(
            with_topping(SlabType::HollowX, 7.0, 7.0).encode(),
            Err(StructError::ToppingTooThick { topping: 7.0, thickness: 7.0 })
        );
        assert!(matches!(
            with_topping(SlabType::HollowX, 25.0, 0.0).encode(),
            Err(StructError::InvalidTopping { .. })
        ));
        // On read: the same, and a value that is not a real, or more values than a record has.
        let good = with_topping(SlabType::HollowX, 25.0, 9.0).encode().unwrap();
        for (bad, error) in [
            (25.0, "ToppingTooThick"),
            (40.0, "ToppingTooThick"),
            (0.0, "InvalidTopping"),
            (-2.0, "InvalidTopping"),
            (f64::NAN, "InvalidTopping"),
        ] {
            let mut damaged = good.clone();
            damaged[10] = XDataValue::Real(bad);
            let found = format!("{:?}", StructRecord::decode(&damaged));
            assert!(found.contains(error), "{bad}: {found}");
        }
        let mut not_real = good.clone();
        not_real[10] = XDataValue::Integer16(9);
        assert_eq!(StructRecord::decode(&not_real), Err(StructError::Malformed));
        let mut two = good.clone();
        two.push(XDataValue::Real(1.0));
        assert_eq!(StructRecord::decode(&two), Err(StructError::Malformed));
        let mut older = good.clone();
        older[1] = XDataValue::Integer16(3);
        assert_eq!(StructRecord::decode(&older), Err(StructError::Malformed));
        // The rib depth is the thickness minus the topping, on tenths, and is not stored.
        assert_eq!(rib_depth_cm(32.0, 7.0), 25.0);
        assert_eq!(rib_depth_cm(25.0, 7.0), 18.0);
        assert_eq!(rib_depth_cm(28.3, 7.1), 21.2);
    }

    #[test]
    fn a_frame_edge_that_is_no_edge_of_its_outline_is_refused_on_write() {
        for edge in [
            FrameEdge { corners: 2, index: 0, reversed: false, clockwise: false },
            FrameEdge { corners: 4, index: 4, reversed: false, clockwise: false },
            FrameEdge { corners: 40000, index: 0, reversed: false, clockwise: false },
        ] {
            assert_eq!(
                leveled(-30.0, MarkSpot::At { u: 0.1, v: 0.1, edge }).encode(),
                Err(StructError::Malformed),
                "{edge:?}"
            );
        }
    }

    #[test]
    fn the_same_edge_run_the_other_way_is_the_mirror_of_its_index() {
        // Four corners: edge 0 (corner 0 to 1) is, in the reversed outline, the edge from
        // corner 2 to 3 run backwards; two reversals are the edge again.
        let edge = FrameEdge { corners: 4, index: 0, reversed: false, clockwise: false };
        assert_eq!(edge.flipped(), FrameEdge { corners: 4, index: 2, reversed: true, clockwise: true });
        assert_eq!(edge.flipped().flipped(), edge);
        let last = FrameEdge { corners: 5, index: 4, reversed: false, clockwise: false };
        assert_eq!(last.flipped(), FrameEdge { corners: 5, index: 4, reversed: true, clockwise: true });
        let second = FrameEdge { corners: 5, index: 1, reversed: false, clockwise: false };
        assert_eq!(second.flipped(), FrameEdge { corners: 5, index: 2, reversed: true, clockwise: true });
        assert_eq!(second.flipped().flipped(), second);
    }

    #[test]
    fn a_level_reads_in_metres_with_its_sign() {
        assert_eq!(level_text(-30.0), "-0.30");
        assert_eq!(level_text(15.0), "+0.15");
        assert_eq!(level_text(-12.5), "-0.125");
        assert_eq!(level_text(0.1), "+0.001");
        assert_eq!(level_text(100.0), "+1.00");
        assert_eq!(level_text(-999.9), "-9.999");
        assert_eq!(level_text(1000.0), "+10.00");
        let level = SlabLevel {
            cm: -30.0,
            spot: MarkSpot::Centre,
        };
        assert_eq!(level.metres(), -0.3);
    }

    #[test]
    fn the_level_pieces_have_their_own_codes_after_the_wall_mark() {
        for (part, code) in [(PieceKind::SlabLevelMark, 10), (PieceKind::SlabSunk, 11), (PieceKind::SlabArea, 12)] {
            assert_eq!(part.code(), code);
            let piece = StructRecord::Piece {
                part,
                parent: Handle::new(0x2A),
            };
            let values = piece.encode().unwrap();
            assert_eq!(values[1], XDataValue::Integer16(FORMAT_VERSION));
            assert_eq!(StructRecord::decode(&values), Ok(piece));
        }
        // 9 is the wall label; 10 to 12 are the slab's level mark, sunk hatch and pick area; 13 to 17 are the
        // footing's PC base, name, depth, level mark and pick area; 18 is not used yet.
        assert_eq!(PieceKind::from_code(9), Some(PieceKind::WallMark));
        assert_eq!(PieceKind::from_code(12), Some(PieceKind::SlabArea));
        assert_eq!(PieceKind::from_code(13), Some(PieceKind::FootingPc));
        assert_eq!(PieceKind::from_code(17), Some(PieceKind::FootingArea));
        assert_eq!(PieceKind::from_code(18), None);
    }
}
