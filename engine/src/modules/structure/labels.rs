//! The mark catalogue's two commands and the element labels.
//!
//! STRNUMBER is the engineer's own renumbering of the catalogue (`crate::structural::marks`),
//! smallest section first: the command only asks what to number and in which direction, and the
//! app writes the catalogue (`STRNUMBER_APPLY`). STRLABELS turns the labels on or off and sets
//! the unit their sizes are written in (`STRLABELS_APPLY`), and this
//! module plans them: the mark and the size of each column, beam and wall (`C1 (300X600)`,
//! `B1 (250X600)`, `W1 (250)`) written on the plan as a Text piece of its element, so the follow
//! that regenerates an element's pieces carries its label with it.
//!
//! Whose label is written differs by kind. A beam's label follows the drawing's switch
//! (`STRLABELS On` or `Off` with nothing selected). A column's, a column group's and a wall's is
//! the engineer's own, object by object, and off by default: STRLABELS On or Off with some of
//! them selected (or after its `Select` keyword) writes or erases the labels of those objects
//! alone. The record has no field for it: an object is labelled exactly when it has a label
//! piece, so the follow (move, copy, mirror, undo), the unit rewrite and STRNUMBER refresh the
//! labels that exist and never add one. A label is always a model-space piece of the object
//! that owns it; a column group's are written outside its block, one per member column, at the
//! pose of that block reference, and nothing is ever written into a block definition.
//!
//! A column's label starts from its upper right corner. When a beam's or a wall's label or
//! outline, or an axis dimension of STRAXISDIM (its extension lines, dimension line and text),
//! is in the way it starts from the first of the lower right, the upper left and the lower left
//! corners that is clear, and from the upper right if none is: the choice is a function of the
//! drawing alone. A beam or a wall that comes to reach a column's label places that label again,
//! and so does STRAXISDIM for the columns it dimensions ([`column_label_moves`]).

use std::collections::{HashMap, HashSet};
use std::f64::consts::{FRAC_PI_2, PI};

use codec::entities::text::{TextHorizontalAlignment, TextVerticalAlignment};
use codec::entities::Text;
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};
use glam::{DVec2, DVec3};

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::modules::structure::{attach, column};
use crate::scene::Scene;
use crate::structural::marks::{self, Entry, LabelUnit, MarkKey, Marks, Order, Scope};
use crate::structural::axis_dim;
use crate::structural::units::cm_to_drawing;
use crate::structural::{
    self, record_entities_in, PieceKind, RecordSource, StructError, StructKind, StructRecord,
};

/// The step STRNUMBER is at.
enum Step {
    /// Which types to renumber.
    Scope,
    /// Which direction, for the chosen scope.
    Order(Scope),
}

/// STRNUMBER: `Renumber [Columns/Beams/Walls/All] <All>:`, then
/// `Order [Ascending/Descending] <Ascending>:`, then the numbering itself, as one step
/// the app can undo. Enter takes the default of each prompt, so it numbers all three kinds
/// (`Both`, the word from before walls had a mark, is still taken for All).
pub(crate) struct StrNumberCommand {
    step: Step,
}

impl Default for StrNumberCommand {
    fn default() -> Self {
        Self { step: Step::Scope }
    }
}

/// The choice `typed` names: a whole word or the start of one that no other choice
/// shares, in either case.
fn choose<T: Copy>(typed: &str, choices: &[(&str, T)]) -> Option<T> {
    let typed = typed.to_ascii_uppercase();
    if let Some((_, value)) = choices
        .iter()
        .find(|(word, _)| word.to_ascii_uppercase() == typed)
    {
        return Some(*value);
    }
    let mut starting = choices
        .iter()
        .filter(|(word, _)| word.to_ascii_uppercase().starts_with(&typed));
    match (starting.next(), starting.next()) {
        (Some((_, value)), None) => Some(*value),
        _ => None,
    }
}

const SCOPES: [(&str, Scope); 4] = [
    ("Columns", Scope::Columns),
    ("Beams", Scope::Beams),
    ("Walls", Scope::Walls),
    ("All", Scope::All),
];

const ORDERS: [(&str, Order); 2] = [
    ("Ascending", Order::Ascending),
    ("Descending", Order::Descending),
];

/// The scope a `STRNUMBER_APPLY` word names or a typed answer: a whole word or the start of one
/// that no other word shares. `Both`, the word from before walls had a mark, stays a word for
/// All, from two letters (a lone `b` is still Beams), so an old script and a typed `both` work.
pub(crate) fn scope_of(word: &str) -> Option<Scope> {
    let typed = word.trim().to_ascii_lowercase();
    if typed.len() >= 2 && "both".starts_with(&typed) {
        return Some(Scope::All);
    }
    choose(word, &SCOPES)
}

/// The order a `STRNUMBER_APPLY` word names.
pub(crate) fn order_of(word: &str) -> Option<Order> {
    choose(word, &ORDERS)
}

impl CadCommand for StrNumberCommand {
    fn name(&self) -> &'static str {
        "STRNUMBER"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Scope => "Renumber [Columns/Beams/Walls/All] <All>:".to_owned(),
            Step::Order(_) => "Order [Ascending/Descending] <Ascending>:".to_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Scope => SCOPES
                .iter()
                .map(|(word, _)| CmdOption::new(word, &word.to_ascii_uppercase()))
                .collect(),
            Step::Order(_) => ORDERS
                .iter()
                .map(|(word, _)| CmdOption::new(word, &word.to_ascii_uppercase()))
                .collect(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim();
        if typed.is_empty() {
            return Some(self.on_enter());
        }
        // A consumed input that still prompts answers `NeedPoint`, not `None`: the
        // driver would offer the same text to the command a second time.
        Some(match self.step {
            Step::Scope => match scope_of(typed) {
                Some(scope) => {
                    self.step = Step::Order(scope);
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError("Choose Columns, Beams, Walls or All.".to_owned()),
            },
            Step::Order(scope) => match choose(typed, &ORDERS) {
                Some(order) => apply(scope, order),
                None => CmdResult::ReportError("Choose Ascending or Descending.".to_owned()),
            },
        })
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Scope => {
                self.step = Step::Order(Scope::All);
                CmdResult::NeedPoint
            }
            Step::Order(scope) => apply(scope, Order::Ascending),
        }
    }
}

/// The word of `wanted` among `choices`, in lower case.
fn word_of<T: Copy + PartialEq>(choices: &[(&str, T)], wanted: T) -> String {
    choices
        .iter()
        .find(|(_, value)| *value == wanted)
        .map(|(word, _)| word.to_ascii_lowercase())
        .unwrap_or_default()
}

/// The numbering the answers ask for, as the app's `STRNUMBER_APPLY`.
fn apply(scope: Scope, order: Order) -> CmdResult {
    CmdResult::Dispatch(format!(
        "STRNUMBER_APPLY {} {}",
        word_of(&SCOPES, scope),
        word_of(&ORDERS, order)
    ))
}

/// The two states STRLABELS switches between.
const SWITCH: [(&str, bool); 2] = [("On", true), ("Off", false)];

/// What the first STRLABELS prompt is answered with: a state, the units prompt, or the
/// objects to label.
#[derive(Clone, Copy)]
enum Answer {
    Switch(bool),
    Units,
    Select,
}

/// The answers of the first STRLABELS prompt.
const ANSWERS: [(&str, Answer); 4] = [
    ("On", Answer::Switch(true)),
    ("Off", Answer::Switch(false)),
    ("Units", Answer::Units),
    ("Select", Answer::Select),
];

/// The units the labels' sizes are written in, as the command line names them.
const UNITS: [(&str, LabelUnit); 3] = [
    ("mm", LabelUnit::Millimetres),
    ("cm", LabelUnit::Centimetres),
    ("m", LabelUnit::Metres),
];

/// The state a `STRLABELS_APPLY` word names: `on` or `off`, or the start of either.
pub(crate) fn state_of(word: &str) -> Option<bool> {
    choose(word, &SWITCH)
}

/// Whether a `STRLABELS_APPLY` word is the units choice: `units`, or the start of it.
pub(crate) fn is_units(word: &str) -> bool {
    !word.is_empty() && choose(word, &[("Units", ())]).is_some()
}

/// Whether a `STRLABELS` word is the choice of the objects to label: `select`, or the start of it.
pub(crate) fn is_select(word: &str) -> bool {
    !word.is_empty() && choose(word, &[("Select", ())]).is_some()
}

/// The unit a `STRLABELS_APPLY units` word names: `mm`, `cm` or `m`.
pub(crate) fn unit_of(word: &str) -> Option<LabelUnit> {
    choose(word, &UNITS)
}

/// The one-line help STRLABELS prints before its prompt. The advice on keeping a moved label
/// is exact: a label on its own locked layer is still rewritten with its element; only one
/// moved to another layer that is locked is left alone.
pub(crate) const STRLABELS_HELP: &str = "STRLABELS: On or Off writes or erases the beams' marks on the plan. Select columns, walls or column groups first (or choose Select) to label only them. A label moved by hand returns to its place the next time its element changes; to keep one, move it to another layer and lock that layer.";

/// The step STRLABELS is at.
#[derive(Clone, Copy, PartialEq, Eq)]
enum LabelsStep {
    /// On, Off, the units or the objects.
    Switch,
    /// Which unit the sizes are written in.
    Units,
    /// The columns, walls and column groups to label.
    Objects,
}

/// The columns, walls and column groups an answer of On or Off applies to: how many are
/// selected, and the state Enter takes (On unless every one of them is labelled).
#[derive(Clone, Copy)]
struct Subjects {
    count: usize,
    default_on: bool,
}

/// STRLABELS: `Labels [On/Off/Units/Select] <Off>:`, with the drawing's current state of the
/// beam labels as the default. On or Off with nothing selected writes or erases the beams'
/// labels (and numbers any type without a mark); with columns, walls or column groups selected,
/// or chosen by Select, it labels or unlabels those objects alone (see the module note), and
/// the prompt says how many. Units asks `Label units [mm/cm/m] <mm>:` and sets the unit every
/// label writes its sizes in, rewriting the labels that exist. The app does the work as one
/// undo step (`STRLABELS_APPLY`).
pub(crate) struct StrLabelsCommand {
    /// Whether the drawing's beam labels are on now: what Enter keeps.
    current: bool,
    /// The unit the drawing's labels are written in now: what Enter keeps at the units prompt.
    unit: LabelUnit,
    step: LabelsStep,
    /// The selected objects the answer applies to, when some are selected.
    subjects: Option<Subjects>,
    /// What Select gathered.
    picked: Vec<Handle>,
}

impl StrLabelsCommand {
    /// The command for a drawing whose beam labels are `current`ly on or off, written in `unit`.
    pub(crate) fn new(current: bool, unit: LabelUnit) -> Self {
        Self {
            current,
            unit,
            step: LabelsStep::Switch,
            subjects: None,
            picked: Vec::new(),
        }
    }

    /// The same command, started at the units prompt (`STRLABELS units`).
    pub(crate) fn asking_units(mut self) -> Self {
        self.step = LabelsStep::Units;
        self
    }

    /// The same command, started by asking for the objects to label (`STRLABELS select`).
    pub(crate) fn selecting(mut self) -> Self {
        self.step = LabelsStep::Objects;
        self
    }

    /// The same command for `count` selected columns, walls and column groups, whose answer
    /// applies to them; Enter takes On unless `all_labelled`.
    pub(crate) fn for_objects(mut self, count: usize, all_labelled: bool) -> Self {
        self.subjects = Some(Subjects {
            count,
            default_on: !all_labelled,
        });
        self
    }
}

/// The switch the answers ask for, as the app's `STRLABELS_APPLY`.
fn apply_switch(on: bool) -> CmdResult {
    CmdResult::Dispatch(format!("STRLABELS_APPLY {}", word_of(&SWITCH, on)))
}

/// The unit the answers ask for, as the app's `STRLABELS_APPLY units`.
fn apply_unit(unit: LabelUnit) -> CmdResult {
    CmdResult::Dispatch(format!("STRLABELS_APPLY units {}", word_of(&UNITS, unit)))
}

impl CadCommand for StrLabelsCommand {
    fn name(&self) -> &'static str {
        "STRLABELS"
    }

    fn prompt(&self) -> String {
        match self.step {
            LabelsStep::Switch => match self.subjects {
                Some(subjects) => format!(
                    "Labels of {} selected {} [On/Off/Units/Select] <{}>:",
                    subjects.count,
                    if subjects.count == 1 { "object" } else { "objects" },
                    if subjects.default_on { "On" } else { "Off" }
                ),
                None => format!(
                    "Labels [On/Off/Units/Select] <{}>:",
                    if self.current { "On" } else { "Off" }
                ),
            },
            LabelsStep::Units => format!("Label units [mm/cm/m] <{}>:", self.unit.word()),
            LabelsStep::Objects => "Select columns, walls or column groups:".to_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            LabelsStep::Switch => ANSWERS
                .iter()
                .map(|(word, _)| CmdOption::new(word, &word.to_ascii_uppercase()))
                .collect(),
            LabelsStep::Units => UNITS
                .iter()
                .map(|(word, _)| CmdOption::new(word, &word.to_ascii_uppercase()))
                .collect(),
            LabelsStep::Objects => Vec::new(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == LabelsStep::Objects
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.picked = handles;
        CmdResult::NeedPoint
    }

    fn wants_text_input(&self) -> bool {
        self.step != LabelsStep::Objects
    }

    fn input_kind(&self) -> InputKind {
        if self.step == LabelsStep::Objects {
            InputKind::Point
        } else {
            InputKind::SingleToken
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.step == LabelsStep::Objects {
            return None;
        }
        let typed = text.trim();
        if typed.is_empty() {
            return Some(self.on_enter());
        }
        // A consumed input that still prompts answers `NeedPoint`, not `None`: the
        // driver would offer the same text to the command a second time.
        Some(match self.step {
            LabelsStep::Switch => match choose(typed, &ANSWERS) {
                Some(Answer::Switch(on)) => apply_switch(on),
                Some(Answer::Units) => {
                    self.step = LabelsStep::Units;
                    CmdResult::NeedPoint
                }
                Some(Answer::Select) => {
                    self.step = LabelsStep::Objects;
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError("Choose On, Off, Units or Select.".to_owned()),
            },
            LabelsStep::Units => match choose(typed, &UNITS) {
                Some(unit) => apply_unit(unit),
                None => CmdResult::ReportError("Choose mm, cm or m.".to_owned()),
            },
            LabelsStep::Objects => CmdResult::NeedPoint,
        })
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            LabelsStep::Switch => apply_switch(match self.subjects {
                Some(subjects) => subjects.default_on,
                None => self.current,
            }),
            LabelsStep::Units => apply_unit(self.unit),
            LabelsStep::Objects if self.picked.is_empty() => {
                CmdResult::CancelWithMessage("STRLABELS: no object selected.".to_owned())
            }
            LabelsStep::Objects => {
                CmdResult::Relaunch("STRLABELS_PICKED".to_owned(), self.picked.clone())
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Element labels: the mark and the size of each column, beam and wall written on the plan.
//
// A label is a Text piece of its element (`PieceKind::ColumnMark`, `PieceKind::BeamMark`,
// `PieceKind::WallMark`), planned with the element's record change, so the follow that
// regenerates an element's pieces after an add, a move, a paste, an erase or COLGROUP carries its
// label with it. What the text says (the type's mark and sizes) is settled when the change is
// staged, where the catalogue may still gain a number.
// ---------------------------------------------------------------------------------------------

/// The text style the labels are written in. The engineer's drawings call theirs the same, and a
/// drawing that already has the style keeps it as it is.
pub(crate) const LABEL_STYLE: &str = "Beam Mark Text EN";

/// The font file and the TrueType family of the style this build creates.
const LABEL_FONT_FILE: &str = "segoeui.ttf";
const LABEL_FONT_FAMILY: &str = "Segoe UI";

/// The text height of every label, in centimetres (0.25 m), whatever the type.
pub(crate) const LABEL_HEIGHT_CM: f64 = 25.0;

/// How far a column's label starts from the column's corner on each axis, in centimetres.
const COLUMN_OFFSET_CM: f64 = 5.0;

/// How far the ink of a label reaches below its baseline, in text heights: the descender of a
/// bracket in Segoe UI.
const LABEL_DESCENT_HEIGHTS: f64 = 0.227;

/// How far the ink of a label reaches above its baseline, in text heights: the top of a
/// bracket in Segoe UI. With [`LABEL_DESCENT_HEIGHTS`] it makes the ink 1.244 heights tall, and
/// the middle of a middle-aligned text 0.395 above its baseline.
const LABEL_ASCENT_HEIGHTS: f64 = 1.017;

/// The least gap kept between a column's outline and the ink of its label, in text heights. The
/// start offset leaves 0.17 of a text height (4.3 cm of 25), so the label stays where it starts
/// and only a smaller offset or a taller text would move it out.
const COLUMN_GAP_HEIGHTS: f64 = 0.1;

/// The gap between a beam's or a wall's edge and the middle of its label, in text heights. A
/// middle-aligned text is anchored at the middle of its ink, which for a label (digits and
/// brackets, in Segoe UI) runs from [`LABEL_DESCENT_HEIGHTS`] of the text height below the
/// baseline to 1.017 above it: 0.622 either side of the anchor. 1.0 leaves 0.378 of the text
/// height clear between the edge and the nearest ink, over the 0.3 the plan asks for.
const BEAM_GAP_HEIGHTS: f64 = 1.0;

/// What the engineer is told when a label on a locked layer was left showing a mark the
/// catalogue no longer gives its element. Said once, however many labels it concerns.
pub(crate) const HELD_LABEL_NOTICE: &str =
    "Labels on locked layers were left as they are; their marks may be out of date.";

/// How near two angles or coordinates must be to count as one, relative to their size.
const SAME: f64 = 1e-9;

/// One label as planned: where it goes and the type whose mark it writes. The text itself is
/// settled at staging, where the type's number is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelSpec {
    /// The part: a column's mark, a beam's or a wall's.
    pub(crate) part: PieceKind,
    /// The element the label belongs to: for a column group's member, the group.
    pub(crate) parent: Handle,
    /// The type the label names.
    pub(crate) key: MarkKey,
    /// The point the text is placed by: its middle for a beam or a wall (alignment Middle), its
    /// start for a column (Left, Baseline).
    pub(crate) anchor: DVec3,
    /// The text angle in radians, from the +X axis.
    pub(crate) rotation: f64,
    /// The text height in drawing units.
    pub(crate) height: f64,
    /// Whether the anchor is the middle of the text (a beam's or a wall's) and not its start.
    pub(crate) centred: bool,
}

/// What one element's change does to the catalogue and its labels, planned from the drawing as
/// it is, nothing written.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct LabelPlan {
    /// The types the element falls under that the catalogue has no number for yet; staging
    /// gives each the next number of its prefix, whether the labels are on or off.
    pub(crate) keys: Vec<MarkKey>,
    /// The labels it has that are rewritten where they are, by handle.
    pub(crate) replace: Vec<(Handle, LabelSpec)>,
    /// The labels it lacks.
    pub(crate) add: Vec<LabelSpec>,
    /// The labels it has that it no longer takes.
    pub(crate) remove: Vec<Handle>,
    /// What the engineer is told.
    pub(crate) notices: Vec<String>,
}

impl LabelPlan {
    /// Whether the plan changes nothing and says nothing.
    fn is_idle(&self) -> bool {
        self.keys.is_empty()
            && self.replace.is_empty()
            && self.add.is_empty()
            && self.remove.is_empty()
            && self.notices.is_empty()
    }

    /// Whether the plan writes, rewrites or erases a label.
    pub(crate) fn changes_labels(&self) -> bool {
        !(self.replace.is_empty() && self.add.is_empty() && self.remove.is_empty())
    }

    /// Whether staging the plan writes drawing data that an undo of entity images alone does
    /// not take back: a number in the catalogue, the label style or a label layer.
    pub(crate) fn writes_beyond_entities(&self, doc: &CadDocument) -> bool {
        !self.keys.is_empty()
            || ((!self.add.is_empty() || !self.replace.is_empty())
                && (!label_style_is_ready(doc)
                    || self
                        .add
                        .iter()
                        .any(|spec| !doc.layers.contains(structural::piece_layer(spec.part)))))
    }
}

/// Whether the labels of `kind` are the engineer's own, object by object (a column, a column
/// group, a wall), and not the drawing's switch (a beam).
fn per_object(kind: &StructKind) -> bool {
    matches!(
        kind,
        StructKind::Column { .. } | StructKind::ColumnGroup | StructKind::Wall { .. }
    )
}

/// Whether the entity `handle` is in model space, the only space a label is ever written in. An
/// element inside a block definition (a column group's member) is never labelled: the label
/// would be written into the definition and show in every insert of it.
fn in_model_space(doc: &CadDocument, handle: Handle) -> bool {
    let owner = doc
        .block_records
        .get("*Model_Space")
        .map(|record| record.handle);
    matches!(
        (doc.get_entity(handle), owner),
        (Some(entity), Some(owner)) if entity.common().owner_handle == owner
    )
}

/// Whether an element of `kind` that has the labels `existing` carries labels now: a beam by the
/// drawing's switch, any other by whether it has one.
fn wants_labels(kind: &StructKind, marks: &Marks, existing: &[(Handle, bool)]) -> bool {
    if per_object(kind) {
        !existing.is_empty()
    } else {
        marks.labels_on()
    }
}

/// The labels' part for an element of `kind`; `None` for an object that has no label.
fn part_of(kind: &StructKind) -> Option<PieceKind> {
    match kind {
        StructKind::Column { .. } | StructKind::ColumnGroup => Some(PieceKind::ColumnMark),
        StructKind::Beam { .. } => Some(PieceKind::BeamMark),
        StructKind::Wall { .. } => Some(PieceKind::WallMark),
        _ => None,
    }
}

/// A segment's direction turned to read left to right, as an angle in (-90, 90] degrees: the
/// angle of the text that lies along the segment and is never upside down. A vertical segment
/// reads upward whichever way it is drawn.
pub(crate) fn reading_angle(direction: DVec2) -> f64 {
    let mut angle = direction.y.atan2(direction.x);
    if angle > FRAC_PI_2 + SAME {
        angle -= PI;
    } else if angle <= -FRAC_PI_2 + SAME {
        angle += PI;
    }
    angle
}

/// Which side of its segment, seen along the reading direction, a label is pushed to.
#[derive(Clone, Copy)]
enum Side {
    Left,
    Right,
}

/// Where a beam's label goes: the middle of the longest segment of its centreline (the first of
/// two of one length; a closed centreline counts its closing segment), pushed to the left of the
/// reading direction by the half width and [`BEAM_GAP_HEIGHTS`] text heights. Returns the text's
/// middle and its angle, `None` for a centreline with no length.
pub(crate) fn beam_label_place(
    points: &[DVec2],
    closed: bool,
    half_width: f64,
    height: f64,
) -> Option<(DVec2, f64)> {
    label_place(points, closed, half_width, height, Side::Left)
}

/// Where a wall's label goes: as a beam's, but to the RIGHT of the reading direction (below a
/// wall read left to right), so a wall over a rib under it never stacks its label on the rib's.
pub(crate) fn wall_label_place(
    points: &[DVec2],
    closed: bool,
    half_width: f64,
    height: f64,
) -> Option<(DVec2, f64)> {
    label_place(points, closed, half_width, height, Side::Right)
}

/// The one rule of both: the middle of the longest segment, pushed to `side` of the reading
/// direction by `half_width` and [`BEAM_GAP_HEIGHTS`] text heights.
fn label_place(
    points: &[DVec2],
    closed: bool,
    half_width: f64,
    height: f64,
    side: Side,
) -> Option<(DVec2, f64)> {
    let mut longest: Option<(f64, DVec2, DVec2)> = None;
    let mut consider = |from: DVec2, to: DVec2| {
        let length = from.distance(to);
        if length.is_finite() && length > SAME && longest.is_none_or(|(best, _, _)| length > best) {
            longest = Some((length, from, to));
        }
    };
    for pair in points.windows(2) {
        consider(pair[0], pair[1]);
    }
    if closed && points.len() >= 3 {
        consider(points[points.len() - 1], points[0]);
    }
    let (_, from, to) = longest?;
    let angle = reading_angle(to - from);
    let left = DVec2::new(-angle.sin(), angle.cos());
    let toward = match side {
        Side::Left => left,
        Side::Right => -left,
    };
    let middle = (from + to) * 0.5 + toward * (half_width + BEAM_GAP_HEIGHTS * height);
    Some((middle, angle))
}

/// The diagonal directions a column's label may start from, in the order they are tried: the
/// upper right (the label's own place), the lower right, the upper left, the lower left.
const COLUMN_DIRECTIONS: [DVec2; 4] = [
    DVec2::new(1.0, 1.0),
    DVec2::new(1.0, -1.0),
    DVec2::new(-1.0, 1.0),
    DVec2::new(-1.0, -1.0),
];

/// The corner of a column's outline its label starts from: the upper right one, the corner with
/// the largest x + y (the upper of two that tie, as a column turned 45 degrees has).
#[cfg(test)]
pub(crate) fn column_label_corner(corners: &[DVec2; 4]) -> DVec2 {
    column_label_corner_toward(corners, COLUMN_DIRECTIONS[0])
}

/// The corner of the outline furthest in the diagonal direction `toward` (each component +1 or
/// -1): the one with the largest `toward . corner`. Of two that tie, as a column turned 45
/// degrees has, the one furthest in the y of the direction: the upper one for the two upper
/// corners and the lower one for the two lower.
fn column_label_corner_toward(corners: &[DVec2; 4], toward: DVec2) -> DVec2 {
    corners.iter().copied().fold(corners[0], |best, corner| {
        let reach = toward.dot(corner) - toward.dot(best);
        let slack = SAME * (1.0 + best.x.abs() + best.y.abs());
        if reach.abs() > slack {
            if reach > 0.0 {
                corner
            } else {
                best
            }
        } else if toward.y * corner.y > toward.y * best.y {
            corner
        } else {
            best
        }
    })
}

/// Where a column's label starts when it hangs off its upper right corner: `offset` out from
/// that corner on each axis, and further out along the diagonal if the ink would come nearer the
/// column than [`COLUMN_GAP_HEIGHTS`] text heights. See [`column_label_start_toward`].
pub(crate) fn column_label_start(corners: &[DVec2; 4], offset: f64, height: f64) -> DVec2 {
    column_label_start_toward(corners, COLUMN_DIRECTIONS[0], offset, height, 0.0)
}

/// Where a column's label starts when it hangs off the corner of the outline furthest `toward`
/// one of [`COLUMN_DIRECTIONS`], for a text `width` long.
///
/// The label is left aligned and unrotated, so its ink is the box from the start to `width` on
/// the right of it and from [`LABEL_DESCENT_HEIGHTS`] below the baseline to
/// [`LABEL_ASCENT_HEIGHTS`] above it. The box's point nearest the corner is `offset` out of it
/// on x and `offset` less the descent on y, mirrored for the other corners (the upper right
/// label is the one that starts `offset` out on each axis), and further out along the diagonal
/// if the two distances add up to less than [`COLUMN_GAP_HEIGHTS`] text heights. Every point of
/// the box is then at least that far from the corner along the direction, the outline is convex
/// and the corner is its furthest point that way, so the label is clear of the column however
/// long the text is.
fn column_label_start_toward(
    corners: &[DVec2; 4],
    toward: DVec2,
    offset: f64,
    height: f64,
    width: f64,
) -> DVec2 {
    let corner = column_label_corner_toward(corners, toward);
    let descent = LABEL_DESCENT_HEIGHTS * height;
    let ascent = LABEL_ASCENT_HEIGHTS * height;
    let mut out = DVec2::new(offset, offset - descent);
    let gap = out.x + out.y;
    let least = COLUMN_GAP_HEIGHTS * height;
    if gap < least {
        out += DVec2::splat((least - gap) / 2.0);
    }
    let near = corner + toward * out;
    DVec2::new(
        if toward.x > 0.0 { near.x } else { near.x - width },
        if toward.y > 0.0 {
            near.y + descent
        } else {
            near.y - ascent
        },
    )
}

/// Where a column's label starts: from the first of its four corners, upper right, lower right,
/// upper left, lower left, whose text box (with [`COLUMN_GAP_HEIGHTS`] of a text height around
/// it) is clear of every beam and wall label and every beam and wall outline in `keepouts`. With
/// none free, or nothing to keep clear of, the upper right, where a column's label has always
/// been. The choice depends on the drawing and nothing else: the same drawing gives the same
/// place.
fn column_label_place(
    corners: &[DVec2; 4],
    offset: f64,
    height: f64,
    width: f64,
    keepouts: &Keepouts,
) -> DVec2 {
    let gap = COLUMN_GAP_HEIGHTS * height;
    for toward in COLUMN_DIRECTIONS {
        let start = column_label_start_toward(corners, toward, offset, height, width);
        let ink = ink_box(start, 0.0, height, width, false).grown(gap);
        if keepouts.is_clear(&ink) {
            return start;
        }
    }
    column_label_start(corners, offset, height)
}

/// The label of the column whose outline is `corners`, at elevation `z`.
fn column_spec(
    doc: &CadDocument,
    parent: Handle,
    key: MarkKey,
    z: f64,
    corners: &[DVec2; 4],
    placing: &Placing,
) -> Result<LabelSpec, StructError> {
    let offset = cm_to_drawing(doc, COLUMN_OFFSET_CM)?;
    let height = cm_to_drawing(doc, LABEL_HEIGHT_CM)?;
    let width = text_width_heights(&label_text_in(placing.marks, &key)) * height;
    let start = column_label_place(corners, offset, height, width, placing.keepouts);
    Ok(LabelSpec {
        part: PieceKind::ColumnMark,
        parent,
        key,
        anchor: DVec3::new(start.x, start.y, z),
        rotation: 0.0,
        height,
        centred: false,
    })
}

// ---------------------------------------------------------------------------------------------
// The boxes labels and outlines take on the plan, so a column's label keeps clear of the beams'
// and the walls'.
// ---------------------------------------------------------------------------------------------

/// How wide a character of a label is in Segoe UI, in thousandths of an em: the digits, the
/// space, the brackets and point, and the capitals a mark is written with; any other character
/// counts as a wide capital, so a text is never measured short.
fn advance_of(character: char) -> f64 {
    match character {
        '0'..='9' => 556.0,
        ' ' => 274.0,
        '(' | ')' => 311.0,
        '.' => 268.0,
        'B' => 600.0,
        'C' => 630.0,
        'I' => 280.0,
        'P' => 580.0,
        'U' => 720.0,
        'W' => 930.0,
        'X' => 570.0,
        _ => 650.0,
    }
}

/// The height of a capital in Segoe UI, in ems. A text's height is its capitals' height, so an
/// em is 1 / 0.7 text heights.
const CAP_HEIGHT_EMS: f64 = 0.7;

/// How wide `text` is when written in Segoe UI, in text heights. A table of the label's own
/// characters and not the font on the machine, so the same drawing gives the same plan on every
/// machine; `C1 (300X600)` is 8.55 heights, over the 8.3 AutoCAD draws it by under 3 %.
fn text_width_heights(text: &str) -> f64 {
    text.chars().map(advance_of).sum::<f64>() / 1000.0 / CAP_HEIGHT_EMS
}

/// A rectangle turned by an angle: the ink of a label, or the outline of a stretch of a beam or
/// a wall.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Quad {
    centre: DVec2,
    /// The unit vector of its first axis.
    along: DVec2,
    /// Half its extent along `along` and across it.
    half: DVec2,
}

impl Quad {
    pub(crate) fn new(centre: DVec2, angle: f64, half_along: f64, half_across: f64) -> Self {
        Self {
            centre,
            along: DVec2::new(angle.cos(), angle.sin()),
            half: DVec2::new(half_along, half_across),
        }
    }

    /// The unit vector of its second axis.
    fn across(&self) -> DVec2 {
        self.along.perp()
    }

    /// The same box with `gap` added on every side.
    fn grown(mut self, gap: f64) -> Self {
        self.half += DVec2::splat(gap);
        self
    }

    /// Whether the two share an area: a separating axis between them, tried on both boxes' axes.
    /// Boxes that only touch do not overlap.
    fn overlaps(&self, other: &Quad) -> bool {
        let between = other.centre - self.centre;
        let reach = self.half.length() + other.half.length();
        if between.length_squared() >= reach * reach {
            return false;
        }
        [self.along, self.across(), other.along, other.across()]
            .iter()
            .all(|axis| {
                let radius = |quad: &Quad| {
                    quad.half.x * axis.dot(quad.along).abs()
                        + quad.half.y * axis.dot(quad.across()).abs()
                };
                between.dot(*axis).abs() < radius(self) + radius(other)
            })
    }
}

/// The ink box of a text `width` long and `height` high, turned by `angle`, placed by `anchor`:
/// the middle of its ink when `centred`, else the left end of its baseline. The ink runs from
/// [`LABEL_DESCENT_HEIGHTS`] below the baseline to [`LABEL_ASCENT_HEIGHTS`] above it.
fn ink_box(anchor: DVec2, angle: f64, height: f64, width: f64, centred: bool) -> Quad {
    let half_up = (LABEL_ASCENT_HEIGHTS + LABEL_DESCENT_HEIGHTS) / 2.0 * height;
    let mut quad = Quad::new(anchor, angle, width / 2.0, half_up);
    if !centred {
        quad.centre = anchor
            + quad.along * (width / 2.0)
            + quad.across() * ((LABEL_ASCENT_HEIGHTS - LABEL_DESCENT_HEIGHTS) / 2.0 * height);
    }
    quad
}

/// The ink box of the label `spec` plans, writing `text`.
fn spec_ink(spec: &LabelSpec, text: &str) -> Quad {
    ink_box(
        DVec2::new(spec.anchor.x, spec.anchor.y),
        spec.rotation,
        spec.height,
        text_width_heights(text) * spec.height,
        spec.centred,
    )
}

/// The ink box of a Text as it is in the drawing, from its own place, size and words.
fn text_ink(text: &Text) -> Quad {
    let width = text_width_heights(&text.value) * text.height * text.width_factor;
    let point = |point: codec::types::Vector3| DVec2::new(point.x, point.y);
    let anchor = point(text.alignment_point.unwrap_or(text.insertion_point));
    match text.horizontal_alignment {
        TextHorizontalAlignment::Middle => {
            ink_box(anchor, text.rotation, text.height, width, true)
        }
        TextHorizontalAlignment::Center | TextHorizontalAlignment::Right => {
            let back = if text.horizontal_alignment == TextHorizontalAlignment::Center {
                width / 2.0
            } else {
                width
            };
            let along = DVec2::new(text.rotation.cos(), text.rotation.sin());
            ink_box(anchor - along * back, text.rotation, text.height, width, false)
        }
        _ => ink_box(
            point(text.insertion_point),
            text.rotation,
            text.height,
            width,
            false,
        ),
    }
}

/// The text the label of a type writes: the catalogue's, or, for a type that has no number yet
/// (the staging gives it the next of its prefix), the text with that number, so the box is as
/// wide as the label will be.
fn label_text_in(marks: &Marks, key: &MarkKey) -> String {
    marks.label_text(key).unwrap_or_else(|| {
        let number = marks
            .entries()
            .iter()
            .filter(|entry| entry.key.prefix == key.prefix)
            .map(|entry| entry.number)
            .max()
            .unwrap_or(0)
            + 1;
        Entry {
            key: *key,
            number,
            name: None,
        }
        .label_text(marks.label_unit())
    })
}

/// The boxes of the stretches of a centreline, `half_width` either side of it, a closed one
/// with its closing stretch.
fn stretches(points: &[DVec2], closed: bool, half_width: f64) -> Vec<Quad> {
    let mut found = Vec::new();
    let mut add = |from: DVec2, to: DVec2| {
        let along = to - from;
        let length = along.length();
        if length.is_finite() && length > SAME {
            found.push(Quad::new(
                (from + to) * 0.5,
                along.y.atan2(along.x),
                length / 2.0,
                half_width,
            ));
        }
    };
    for pair in points.windows(2) {
        add(pair[0], pair[1]);
    }
    if closed && points.len() >= 3 {
        add(points[points.len() - 1], points[0]);
    }
    found
}

/// What a column's label keeps clear of: the labels and the outlines of the drawing's beams and
/// walls, and the boxes of the axis dimensions (kept in `outlines` too: their extension lines,
/// dimension line and text).
#[derive(Debug, Default)]
struct Keepouts {
    /// The ink of every beam's and wall's label.
    labels: Vec<Quad>,
    /// The beams' and walls' outlines, a box for each stretch of a centreline.
    outlines: Vec<Quad>,
}

impl Keepouts {
    /// Whether `ink` shares no area with any of the labels and outlines.
    fn is_clear(&self, ink: &Quad) -> bool {
        !self
            .labels
            .iter()
            .chain(&self.outlines)
            .any(|other| ink.overlaps(other))
    }

    /// Whether `ink` shares an area with any of them.
    fn is_hit_by(&self, ink: &Quad) -> bool {
        !self.is_clear(ink)
    }

    /// Adds what the element `planned` keeps occupied once its plan is written: its outline, and
    /// its labels where the plan puts them. A label a lock holds stays as it is, so its own
    /// ink counts, and so does one the plan has no place for.
    fn add_planned(
        &mut self,
        doc: &CadDocument,
        planned: &Element,
        existing: &[(Handle, bool)],
        marks: &Marks,
    ) {
        let held = |index: usize| match existing.get(index) {
            Some(&(label, true)) => match doc.get_entity(label) {
                Some(EntityType::Text(text)) => Some(text_ink(text)),
                _ => None,
            },
            _ => None,
        };
        for (index, spec) in planned.specs.iter().enumerate() {
            self.labels.push(
                held(index).unwrap_or_else(|| spec_ink(spec, &label_text_in(marks, &spec.key))),
            );
        }
        for index in planned.specs.len()..existing.len() {
            self.labels.extend(held(index));
        }
        self.outlines.extend(planned.outlines.iter().copied());
    }

    /// The labels and outlines of the beams and walls in the drawing space `owner`, as they are
    /// now, but for the element `except` (the one being planned): its labels and outline are the
    /// plan's to add. The axis dimensions of STRAXISDIM in the space count as outlines.
    fn read(source: &impl RecordSource, owner: Handle, except: Option<Handle>) -> Self {
        Self::read_without(source, owner, except, &HashSet::new())
    }

    /// [`Keepouts::read`] leaving out the axis dimensions in `erased`, which the command that
    /// is planning will erase.
    fn read_without(
        source: &impl RecordSource,
        owner: Handle,
        except: Option<Handle>,
        erased: &HashSet<Handle>,
    ) -> Self {
        let doc = source.structural_document();
        let mut found = Self::default();
        let Ok(centimetre) = cm_to_drawing(doc, 1.0) else {
            return found;
        };
        for entity in record_entities_in(source, None) {
            let common = entity.common();
            if common.owner_handle != owner {
                continue;
            }
            if !matches!(
                entity,
                EntityType::Text(_)
                    | EntityType::MLine(_)
                    | EntityType::LwPolyline(_)
                    | EntityType::Line(_)
                    | EntityType::Dimension(_)
            ) {
                continue;
            }
            if let EntityType::Dimension(dimension) = entity {
                if !erased.contains(&common.handle) {
                    found
                        .outlines
                        .extend(axis_dim::existing_footprint(doc, dimension));
                }
                continue;
            }
            match (entity, StructRecord::from_xdata(&common.extended_data)) {
                (
                    EntityType::Text(text),
                    Ok(Some(StructRecord::Piece {
                        part: PieceKind::BeamMark | PieceKind::WallMark,
                        parent,
                    })),
                ) if Some(parent) != except => found.labels.push(text_ink(text)),
                (
                    EntityType::MLine(mline),
                    Ok(Some(StructRecord::Object(StructKind::Beam { width_cm, .. }))),
                ) if Some(common.handle) != except && mline_is_flat(mline) => {
                    let points: Vec<DVec2> = mline
                        .vertices
                        .iter()
                        .map(|vertex| DVec2::new(vertex.position.x, vertex.position.y))
                        .collect();
                    found.outlines.extend(stretches(
                        &points,
                        mline.is_closed(),
                        width_cm * centimetre / 2.0,
                    ));
                }
                (
                    EntityType::LwPolyline(_) | EntityType::Line(_),
                    Ok(Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. }))),
                ) if Some(common.handle) != except => {
                    if let Some(centre) = wall_centre(Some(entity)) {
                        if let Ok((points, _)) = wall_flat(&centre) {
                            found.outlines.extend(stretches(
                                &points,
                                centre.closed,
                                thickness_cm * centimetre / 2.0,
                            ));
                        }
                    }
                }
                _ => {}
            }
        }
        found
    }
}

/// What a column's label is placed against: the catalogue, for the width of its text, and the
/// boxes to keep clear of.
struct Placing<'a> {
    marks: &'a Marks,
    keepouts: &'a Keepouts,
}

/// The mark key of a column member's record, if it is one.
fn key_of_member(member: &EntityType) -> Option<MarkKey> {
    match StructRecord::from_xdata(&member.common().extended_data) {
        Ok(Some(StructRecord::Object(kind @ StructKind::Column { .. }))) => MarkKey::of(&kind),
        _ => None,
    }
}

/// What a wall's label notice ends with when the wall is not drawn flat in the XY plane.
const WALL_OFF_PLAN_TAIL: &str = " is not drawn in the XY plane; it has no label.";

/// What a wall's label notice ends with when the wall has an arc segment.
const WALL_ARC_TAIL: &str = " has an arc segment; it has no label.";

/// Whether `notice` says a wall could not be labelled, off the XY plane or with an arc. The
/// follow says each such notice once, however many elements it regenerates.
pub(crate) fn is_wall_label_notice(notice: &str) -> bool {
    notice.starts_with("Wall ")
        && (notice.ends_with(WALL_OFF_PLAN_TAIL) || notice.ends_with(WALL_ARC_TAIL))
}

/// A wall's centreline as its label is placed from it.
struct WallCentre {
    /// The vertices in world coordinates.
    points: Vec<DVec3>,
    /// The normal of the plane the wall's outline is drawn in: its polyline's, or its line's own.
    normal: Vector3,
    closed: bool,
    /// Whether a segment is an arc (a non-zero bulge); a chord does not stand in for it.
    curved: bool,
}

/// The centreline of a wall entity: a polyline's vertices through its own frame and elevation, a
/// line's two ends (world coordinates already). `None` for any other entity.
fn wall_centre(entity: Option<&EntityType>) -> Option<WallCentre> {
    match entity? {
        EntityType::LwPolyline(polyline) => Some(WallCentre {
            points: attach::polyline_wcs(polyline),
            normal: polyline.normal,
            closed: polyline.is_closed,
            curved: polyline.vertices.iter().any(|vertex| vertex.bulge != 0.0),
        }),
        EntityType::Line(line) => Some(WallCentre {
            points: vec![
                DVec3::new(line.start.x, line.start.y, line.start.z),
                DVec3::new(line.end.x, line.end.y, line.end.z),
            ],
            normal: line.normal,
            closed: false,
            curved: false,
        }),
        _ => None,
    }
}

/// Whether a beam's multiline is drawn flat in the XY plane, as its label needs.
fn mline_is_flat(mline: &codec::entities::MLine) -> bool {
    !(mline.normal.x.abs() > SAME || mline.normal.y.abs() > SAME || mline.normal.z == 0.0)
}

/// A wall's centreline on the plan with the level it is at; or, when the wall has no label,
/// what its notice ends with: it has an arc segment, or it is not drawn flat in the XY plane.
fn wall_flat(centre: &WallCentre) -> Result<(Vec<DVec2>, f64), &'static str> {
    let first = centre.points.first().copied().unwrap_or(DVec3::ZERO);
    if centre.curved {
        Err(WALL_ARC_TAIL)
    } else if centre.normal.x.abs() > SAME
        || centre.normal.y.abs() > SAME
        || centre.normal.z == 0.0
        || !centre
            .points
            .iter()
            .all(|point| same_value(point.z, first.z))
    {
        Err(WALL_OFF_PLAN_TAIL)
    } else {
        Ok((
            centre.points.iter().map(|point| point.truncate()).collect(),
            first.z,
        ))
    }
}

/// Whether two values are one, relative to their size.
fn same_value(a: f64, b: f64) -> bool {
    (a - b).abs() <= SAME * (1.0 + a.abs().max(b.abs()))
}

/// What one element needs: the types it falls under and, when the labels are on, the labels it
/// should carry and what could not be labelled.
struct Element {
    keys: Vec<MarkKey>,
    specs: Vec<LabelSpec>,
    /// The boxes of a beam's or a wall's outline (a box a stretch of its centreline), read with
    /// its label: what a column's label keeps clear of.
    outlines: Vec<Quad>,
    notices: Vec<String>,
}

/// Reads the element `handle` of `kind` from the drawing. `place` is whether labels are wanted:
/// with it off only the types are read. A column's label is placed against `placing`.
fn element(
    doc: &CadDocument,
    handle: Handle,
    kind: &StructKind,
    place: bool,
    placing: &Placing,
) -> Result<Element, StructError> {
    let mut element = Element {
        keys: Vec::new(),
        specs: Vec::new(),
        outlines: Vec::new(),
        notices: Vec::new(),
    };
    match kind {
        StructKind::Column {
            width_cm, depth_cm, ..
        } => {
            let Some(key) = MarkKey::of(kind) else {
                return Ok(element);
            };
            element.keys.push(key);
            if let (true, Some(EntityType::Insert(insert))) = (place, doc.get_entity(handle)) {
                let corners = column::nominal_outline_for(doc, insert, *width_cm, *depth_cm)?;
                element.specs.push(column_spec(
                    doc,
                    handle,
                    key,
                    insert.insert_point.z,
                    &corners,
                    placing,
                )?);
            }
        }
        StructKind::ColumnGroup => {
            let Some(entity @ EntityType::Insert(insert)) = doc.get_entity(handle) else {
                return Ok(element);
            };
            element.keys.extend(
                doc.entities_in_block(&insert.block_name)
                    .filter_map(key_of_member),
            );
            if place {
                match column::instances_of(doc, entity, true) {
                    Ok(instances) => {
                        for instance in instances {
                            let key = instance
                                .nested
                                .and_then(|nested| doc.get_entity(nested))
                                .and_then(key_of_member);
                            if let Some(key) = key {
                                element.specs.push(column_spec(
                                    doc,
                                    handle,
                                    key,
                                    insert.insert_point.z,
                                    &instance.corners,
                                    placing,
                                )?);
                            }
                        }
                    }
                    Err(error) => element
                        .notices
                        .push(format!("No labels were drawn for this column group. {error}")),
                }
            }
        }
        StructKind::Beam { width_cm, .. } => {
            let Some(key) = MarkKey::of(kind) else {
                return Ok(element);
            };
            element.keys.push(key);
            if let (true, Some(EntityType::MLine(mline))) = (place, doc.get_entity(handle)) {
                if !mline_is_flat(mline) {
                    element.notices.push(format!(
                        "Beam {} is not drawn in the XY plane; it has no label.",
                        structural::model::tag(handle)
                    ));
                } else {
                    let points: Vec<DVec2> = mline
                        .vertices
                        .iter()
                        .map(|vertex| DVec2::new(vertex.position.x, vertex.position.y))
                        .collect();
                    let height = cm_to_drawing(doc, LABEL_HEIGHT_CM)?;
                    let half_width = cm_to_drawing(doc, *width_cm)? / 2.0;
                    element.outlines = stretches(&points, mline.is_closed(), half_width);
                    if let Some((middle, rotation)) =
                        beam_label_place(&points, mline.is_closed(), half_width, height)
                    {
                        let z = mline.vertices.first().map_or(0.0, |vertex| vertex.position.z);
                        element.specs.push(LabelSpec {
                            part: PieceKind::BeamMark,
                            parent: handle,
                            key,
                            anchor: DVec3::new(middle.x, middle.y, z),
                            rotation,
                            height,
                            centred: true,
                        });
                    }
                }
            }
        }
        StructKind::Wall { thickness_cm, .. } => {
            let Some(key) = MarkKey::of(kind) else {
                return Ok(element);
            };
            element.keys.push(key);
            if let (true, Some(centre)) = (place, wall_centre(doc.get_entity(handle))) {
                match wall_flat(&centre) {
                    Err(tail) => element
                        .notices
                        .push(format!("Wall {}{tail}", structural::model::tag(handle))),
                    Ok((points, z)) => {
                        let height = cm_to_drawing(doc, LABEL_HEIGHT_CM)?;
                        let half_width = cm_to_drawing(doc, *thickness_cm)? / 2.0;
                        element.outlines = stretches(&points, centre.closed, half_width);
                        if let Some((middle, rotation)) =
                            wall_label_place(&points, centre.closed, half_width, height)
                        {
                            element.specs.push(LabelSpec {
                                part: PieceKind::WallMark,
                                parent: handle,
                                key,
                                anchor: DVec3::new(middle.x, middle.y, z),
                                rotation,
                                height,
                                centred: true,
                            });
                        }
                    }
                }
            }
        }
        _ => {}
    }
    Ok(element)
}

/// Whether `entity` already is the label `spec` plans, writing `text`: nothing needs rewriting.
fn is_current(entity: &EntityType, spec: &LabelSpec, text: Option<&str>) -> bool {
    let (EntityType::Text(label), Some(text)) = (entity, text) else {
        return false;
    };
    let near = |a: f64, b: f64| (a - b).abs() <= SAME * (1.0 + a.abs().max(b.abs()));
    let placed = if spec.centred {
        label.alignment_point
    } else {
        Some(label.insertion_point)
    };
    label.value == text
        && label.style.eq_ignore_ascii_case(LABEL_STYLE)
        && near(label.height, spec.height)
        && near(label.rotation, spec.rotation)
        && label.horizontal_alignment
            == if spec.centred {
                TextHorizontalAlignment::Middle
            } else {
                TextHorizontalAlignment::Left
            }
        && placed.is_some_and(|point| {
            near(point.x, spec.anchor.x)
                && near(point.y, spec.anchor.y)
                && near(point.z, spec.anchor.z)
        })
}

/// The plan for one element against the catalogue `marks`, given the labels it has (with
/// whether each is held by a lock), in handle order, and the boxes a column's label keeps clear
/// of. `None` when it changes nothing.
fn plan_with(
    doc: &CadDocument,
    handle: Handle,
    record: &StructRecord,
    marks: &Marks,
    existing: &[(Handle, bool)],
    keepouts: &Keepouts,
) -> Result<Option<LabelPlan>, StructError> {
    let StructRecord::Object(kind) = record else {
        return Ok(None);
    };
    if part_of(kind).is_none() {
        return Ok(None);
    }
    let on = in_model_space(doc, handle) && wants_labels(kind, marks, existing);
    let planned = element(doc, handle, kind, on, &Placing { marks, keepouts })?;
    plan_element(doc, &planned, marks, existing, on)
}

/// The plan for one element read as `planned`, against the catalogue `marks`, given the labels
/// it has (with whether each is held by a lock), in handle order. `on` is whether it carries
/// labels (see [`wants_labels`]); without it the plan only names the types that need a number
/// and leaves the labels it has as they are. `None` when it changes nothing.
fn plan_element(
    doc: &CadDocument,
    planned: &Element,
    marks: &Marks,
    existing: &[(Handle, bool)],
    on: bool,
) -> Result<Option<LabelPlan>, StructError> {
    let specs = &planned.specs;
    let mut keys = planned.keys.clone();
    keys.retain(|key| marks.number(key).is_none());
    keys.sort();
    keys.dedup();
    let mut plan = LabelPlan {
        keys,
        notices: planned.notices.clone(),
        ..Default::default()
    };
    if on {
        for (index, spec) in specs.iter().enumerate() {
            let Some(&(old, held)) = existing.get(index) else {
                plan.add.push(spec.clone());
                continue;
            };
            let text = marks.label_text(&spec.key);
            // A label on a locked layer of the engineer's own is theirs: left as it is. When it
            // writes another mark than the catalogue's now, the engineer is told.
            if held {
                if let (Some(EntityType::Text(label)), Some(text)) = (doc.get_entity(old), &text) {
                    if label.value != *text
                        && !plan.notices.iter().any(|notice| notice == HELD_LABEL_NOTICE)
                    {
                        plan.notices.push(HELD_LABEL_NOTICE.to_owned());
                    }
                }
                continue;
            }
            match doc.get_entity(old) {
                Some(entity) if is_current(entity, spec, text.as_deref()) => {}
                Some(EntityType::Text(_)) => plan.replace.push((old, spec.clone())),
                Some(_) => {
                    plan.remove.push(old);
                    plan.add.push(spec.clone());
                }
                None => plan.add.push(spec.clone()),
            }
        }
        plan.remove.extend(
            existing
                .iter()
                .skip(specs.len())
                .filter(|(_, held)| !held)
                .map(|(label, _)| *label),
        );
    }
    Ok((!plan.is_idle()).then_some(plan))
}

/// The labels of columns that the beam or wall `handle`, read as `planned` with the labels it
/// `existing`ly has, now reaches: each column label whose box (with the gap a column label keeps)
/// shares an area with the element's new labels or outline is placed again against the drawing as
/// it will be, and is replaced when that puts it elsewhere. Only those labels: one that the
/// element does not reach, and one a lock holds, stay as they are.
fn column_replans(
    source: &impl RecordSource,
    handle: Handle,
    planned: &Element,
    existing: &[(Handle, bool)],
    marks: &Marks,
) -> Result<Vec<(Handle, LabelSpec)>, StructError> {
    let doc = source.structural_document();
    let Some(owner) = doc
        .get_entity(handle)
        .map(|entity| entity.common().owner_handle)
    else {
        return Ok(Vec::new());
    };
    let mut new = Keepouts::default();
    new.add_planned(doc, planned, existing, marks);
    if new.labels.is_empty() && new.outlines.is_empty() {
        return Ok(Vec::new());
    }
    let gap = COLUMN_GAP_HEIGHTS * cm_to_drawing(doc, LABEL_HEIGHT_CM)?;
    let mut reached: Vec<(Handle, Handle)> = Vec::new();
    for entity in record_entities_in(source, None) {
        let common = entity.common();
        let EntityType::Text(text) = entity else {
            continue;
        };
        if common.owner_handle != owner {
            continue;
        }
        let Ok(Some(StructRecord::Piece {
            part: PieceKind::ColumnMark,
            parent,
        })) = StructRecord::from_xdata(&common.extended_data)
        else {
            continue;
        };
        if new.is_hit_by(&text_ink(text).grown(gap)) {
            reached.push((common.handle, parent));
        }
    }
    if reached.is_empty() {
        return Ok(Vec::new());
    }
    reached.sort_by_key(|(label, _)| label.value());
    let mut world = Keepouts::read(source, owner, Some(handle));
    world.labels.extend(new.labels);
    world.outlines.extend(new.outlines);
    let mut columns: HashMap<Handle, Option<(Vec<LabelSpec>, Vec<(Handle, bool)>)>> =
        HashMap::new();
    let mut replans = Vec::new();
    for (label, column_handle) in reached {
        if column::piece_is_held(source, label) {
            continue;
        }
        if !columns.contains_key(&column_handle) {
            let read = match StructRecord::read(doc, column_handle) {
                Ok(Some(StructRecord::Object(kind)))
                    if part_of(&kind) == Some(PieceKind::ColumnMark) =>
                {
                    let specs = element(
                        doc,
                        column_handle,
                        &kind,
                        true,
                        &Placing {
                            marks,
                            keepouts: &world,
                        },
                    )?
                    .specs;
                    Some((
                        specs,
                        labels_of(source, column_handle, PieceKind::ColumnMark),
                    ))
                }
                _ => None,
            };
            columns.insert(column_handle, read);
        }
        let Some((specs, labels)) = &columns[&column_handle] else {
            continue;
        };
        let Some(spec) = labels
            .iter()
            .position(|(piece, _)| *piece == label)
            .and_then(|index| specs.get(index))
        else {
            continue;
        };
        let Some(text) = marks.label_text(&spec.key) else {
            continue;
        };
        if doc
            .get_entity(label)
            .is_some_and(|entity| is_current(entity, spec, Some(&text)))
        {
            continue;
        }
        replans.push((label, spec.clone()));
    }
    Ok(replans)
}

/// A column label STRAXISDIM moves: the label, where it goes and the text it writes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct LabelMove {
    pub(crate) label: Handle,
    pub(crate) column: Handle,
    pub(crate) anchor: DVec3,
    pub(crate) text: String,
}

/// The labels of the `columns` that have one, placed again by the free-corner rule against the
/// drawing as it will be once the axis dimensions are redrawn: the dimensions in `erased` are
/// gone and the boxes `dimensions` (the new dimensions' extension lines, dimension lines and
/// texts) are there. Only a label that the rule puts elsewhere (or whose text is out of date) is
/// returned; a column without a label stays without one, and a label a lock holds stays as it
/// is. It is the rewrite of [`column_replans`] and [`plan_objects_on`] (the same `element` and
/// `is_current`), for a plugin that moves the Text itself.
pub(crate) fn column_label_moves(
    source: &impl RecordSource,
    columns: &[Handle],
    erased: &HashSet<Handle>,
    dimensions: &[Quad],
) -> Result<Vec<LabelMove>, StructError> {
    let doc = source.structural_document();
    if !marks::can_store(doc) {
        return Ok(Vec::new());
    }
    let marks = marks::read(doc)
        .map_err(StructError::Style)?
        .unwrap_or_default();
    let mut keepouts: HashMap<Handle, Keepouts> = HashMap::new();
    let mut moves = Vec::new();
    for &handle in columns {
        let Some(entity) = doc.get_entity(handle) else {
            continue;
        };
        let Ok(Some(StructRecord::Object(kind @ StructKind::Column { .. }))) =
            StructRecord::from_xdata(&entity.common().extended_data)
        else {
            continue;
        };
        if !in_model_space(doc, handle) {
            continue;
        }
        let labels = labels_of(source, handle, PieceKind::ColumnMark);
        if labels.is_empty() {
            continue;
        }
        let owner = entity.common().owner_handle;
        let keep = keepouts.entry(owner).or_insert_with(|| {
            let mut read = Keepouts::read_without(source, owner, None, erased);
            read.outlines.extend_from_slice(dimensions);
            read
        });
        let planned = element(
            doc,
            handle,
            &kind,
            true,
            &Placing {
                marks: &marks,
                keepouts: keep,
            },
        )?;
        for (&(label, held), spec) in labels.iter().zip(&planned.specs) {
            if held || !matches!(doc.get_entity(label), Some(EntityType::Text(_))) {
                continue;
            }
            let Some(text) = marks.label_text(&spec.key) else {
                continue;
            };
            if doc
                .get_entity(label)
                .is_some_and(|entity| is_current(entity, spec, Some(&text)))
            {
                continue;
            }
            moves.push(LabelMove {
                label,
                column: handle,
                anchor: spec.anchor,
                text,
            });
        }
    }
    Ok(moves)
}

/// Plans the catalogue numbers and the labels of the column, column group, beam or wall `handle`
/// whose record is `record`, as the record change that regenerates its pieces. `None` for any
/// other object, for a drawing that cannot hold a catalogue, and when nothing changes. With the
/// labels off the plan only names the types that still need a number; the labels are not
/// looked at. An unreadable catalogue is reported, not guessed at.
pub(crate) fn plan(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<LabelPlan>, StructError> {
    plan_labels(source, handle, record, false)
}

/// [`plan`] for an element that came into the drawing with its label pieces already (pasted
/// from another drawing): the label it came with is made the target drawing's. With the labels
/// on it is rewritten against this drawing's catalogue, which also gives the type its number
/// here; with them off it is erased, as the switch leaves no label on the plan. A label a lock
/// holds is left as it is.
pub(crate) fn plan_copied(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<LabelPlan>, StructError> {
    plan_labels(source, handle, record, true)
}

/// The labels `handle` has now: its pieces of `part`, in handle order, with whether a lock holds
/// each.
fn labels_of(source: &impl RecordSource, handle: Handle, part: PieceKind) -> Vec<(Handle, bool)> {
    let mut labels: Vec<(Handle, bool)> = column::piece_records(source, handle)
        .into_iter()
        .filter(|(_, piece, _)| *piece == part)
        .map(|(label, _, _)| (label, column::piece_is_held(source, label)))
        .collect();
    labels.sort_by_key(|(label, _)| label.value());
    labels
}

/// [`plan`], and with `copied` the labels left over with the switch off are erased too.
fn plan_labels(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
    copied: bool,
) -> Result<Option<LabelPlan>, StructError> {
    let StructRecord::Object(kind) = record else {
        return Ok(None);
    };
    let Some(part) = part_of(kind) else {
        return Ok(None);
    };
    let doc = source.structural_document();
    // A drawing that cannot hold a catalogue has no labels on; a copied label is still erased.
    let stored = marks::can_store(doc);
    if !stored && !copied {
        return Ok(None);
    }
    let marks = match stored.then(|| marks::read(doc)) {
        Some(Ok(marks)) => marks.unwrap_or_default(),
        Some(Err(message)) => {
            return Ok(Some(LabelPlan {
                notices: vec![message],
                ..Default::default()
            }))
        }
        None => Marks::default(),
    };
    let model = in_model_space(doc, handle);
    let existing = if model && (per_object(kind) || marks.labels_on() || copied) {
        labels_of(source, handle, part)
    } else {
        Vec::new()
    };
    let on = model && wants_labels(kind, &marks, &existing);
    let mut plan = if !stored {
        None
    } else if matches!(kind, StructKind::Beam { .. } | StructKind::Wall { .. }) {
        // A beam or a wall may now reach a column's label: those labels are placed again with it.
        // Its outline is what a column's label keeps clear of, labelled or not.
        let mut planned = element(
            doc,
            handle,
            kind,
            model,
            &Placing {
                marks: &marks,
                keepouts: &Keepouts::default(),
            },
        )?;
        if !on {
            planned.specs.clear();
            planned.notices.clear();
        }
        let mut plan = plan_element(doc, &planned, &marks, &existing, on)?;
        let replans = column_replans(source, handle, &planned, &existing, &marks)?;
        if !replans.is_empty() {
            plan.get_or_insert_with(Default::default)
                .replace
                .extend(replans);
        }
        plan
    } else {
        // A column's label keeps clear of the labels and outlines the drawing's beams and walls
        // have now.
        let keepouts = doc.get_entity(handle).map_or_else(Keepouts::default, |entity| {
            Keepouts::read(source, entity.common().owner_handle, None)
        });
        plan_with(doc, handle, record, &marks, &existing, &keepouts)?
    };
    // A beam that came with its label into a drawing whose beam labels are off loses it, and so
    // does any label that cannot be written here; a column's or a wall's, being the engineer's
    // own, otherwise keeps it.
    if copied && !marks.labels_on() && (!per_object(kind) || !stored) {
        let stray: Vec<Handle> = existing
            .iter()
            .filter(|(_, held)| !held)
            .map(|(label, _)| *label)
            .collect();
        if !stray.is_empty() {
            plan.get_or_insert_with(Default::default).remove.extend(stray);
        }
    }
    Ok(plan)
}

/// The three label parts.
const LABEL_PARTS: [PieceKind; 3] = [
    PieceKind::ColumnMark,
    PieceKind::BeamMark,
    PieceKind::WallMark,
];

/// Every label piece of `parts` in the drawing's model space by its element, in handle order,
/// with whether each is held by a lock.
fn label_index(
    source: &impl RecordSource,
    parts: &[PieceKind],
) -> HashMap<Handle, Vec<(Handle, bool)>> {
    let doc = source.structural_document();
    let mut index: HashMap<Handle, Vec<(Handle, bool)>> = HashMap::new();
    for entity in doc.model_space_entities() {
        let common = entity.common();
        if let Ok(Some(StructRecord::Piece { part, parent })) =
            StructRecord::from_xdata(&common.extended_data)
        {
            if parts.contains(&part) {
                index
                    .entry(parent)
                    .or_default()
                    .push((common.handle, column::piece_is_held(source, common.handle)));
            }
        }
    }
    for labels in index.values_mut() {
        labels.sort_by_key(|(label, _)| label.value());
    }
    index
}

/// The columns, walls and column groups among `selected` that STRLABELS On and Off applies to
/// (the objects of model space whose labels are their own), and how many other structural
/// objects (beams, slabs, openings) are left out. A piece or a plain entity is neither.
pub(crate) fn label_subjects(
    source: &impl RecordSource,
    selected: &[Handle],
) -> (Vec<Handle>, usize) {
    let doc = source.structural_document();
    let mut subjects = Vec::new();
    let mut left_out = 0;
    for &handle in selected {
        let Some(entity) = doc.get_entity(handle) else {
            continue;
        };
        match StructRecord::from_xdata(&entity.common().extended_data) {
            Ok(Some(StructRecord::Object(kind))) if per_object(&kind) => {
                if in_model_space(doc, handle) {
                    subjects.push(handle);
                } else {
                    left_out += 1;
                }
            }
            Ok(Some(StructRecord::Object(_))) => left_out += 1,
            _ => {}
        }
    }
    (subjects, left_out)
}

/// How many of the elements `objects` have a label now.
pub(crate) fn labelled_among(source: &impl RecordSource, objects: &[Handle]) -> usize {
    let index = label_index(source, &LABEL_PARTS);
    objects
        .iter()
        .filter(|object| index.contains_key(object))
        .count()
}

/// The plans that erase the labels of the elements `objects`, one per element that has any, in
/// element order. A label a lock holds is left as it is. This is STRLABELS Off over a selection.
pub(crate) fn plan_erase_of(
    source: &impl RecordSource,
    objects: &[Handle],
) -> Vec<(Handle, LabelPlan)> {
    let mut index = label_index(source, &LABEL_PARTS);
    let mut plans: Vec<(Handle, LabelPlan)> = objects
        .iter()
        .filter_map(|&object| {
            let remove: Vec<Handle> = index
                .remove(&object)?
                .into_iter()
                .filter(|(_, held)| !held)
                .map(|(label, _)| label)
                .collect();
            (!remove.is_empty()).then(|| {
                (
                    object,
                    LabelPlan {
                        remove,
                        ..Default::default()
                    },
                )
            })
        })
        .collect();
    plans.sort_by_key(|(object, _)| object.value());
    plans
}

/// The plans that write the labels of the columns, column groups and walls `objects` (given a
/// number for any type that has none), the labels they have rewritten where they are. This is
/// STRLABELS On over a selection, and a new column group whose columns were labelled. An element
/// whose label cannot be drawn says why in its notices. Only elements of model space are
/// labelled; a beam, or an unreadable catalogue, is an error or left out as everywhere else.
pub(crate) fn plan_objects_on(
    source: &impl RecordSource,
    objects: &[Handle],
) -> Result<Vec<(Handle, LabelPlan)>, StructError> {
    let doc = source.structural_document();
    if !marks::can_store(doc) {
        return Ok(Vec::new());
    }
    let marks = marks::read(doc)
        .map_err(StructError::Style)?
        .unwrap_or_default();
    let index = label_index(source, &LABEL_PARTS);
    // A column's label keeps clear of the beams and walls of its own space, and of the labels
    // the selected walls get in this very step: the walls are planned first.
    let mut keepouts: HashMap<Handle, Keepouts> = HashMap::new();
    let mut plans = Vec::new();
    for walls in [true, false] {
        for &handle in objects {
            let Some(entity) = doc.get_entity(handle) else {
                continue;
            };
            let Ok(Some(StructRecord::Object(kind))) =
                StructRecord::from_xdata(&entity.common().extended_data)
            else {
                continue;
            };
            if !per_object(&kind)
                || !in_model_space(doc, handle)
                || matches!(kind, StructKind::Wall { .. }) != walls
            {
                continue;
            }
            let owner = entity.common().owner_handle;
            let keepouts = keepouts
                .entry(owner)
                .or_insert_with(|| Keepouts::read(source, owner, None));
            let existing = index.get(&handle).map_or(&[][..], Vec::as_slice);
            let planned = element(
                doc,
                handle,
                &kind,
                true,
                &Placing {
                    marks: &marks,
                    keepouts,
                },
            )?;
            if walls {
                keepouts.add_planned(doc, &planned, existing, &marks);
            }
            if let Some(plan) = plan_element(doc, &planned, &marks, existing, true)? {
                plans.push((handle, plan));
            }
        }
    }
    plans.sort_by_key(|(handle, _)| handle.value());
    plans.dedup_by_key(|(handle, _)| *handle);
    Ok(plans)
}

/// The plans that erase every beam label of the drawing's model space, one per beam (a label
/// whose beam is gone included), in element order. A label a lock holds is left as it is. Used
/// when the labels are switched off: a column's, a column group's or a wall's label is the
/// engineer's own and stays.
pub(crate) fn plan_erase(source: &impl RecordSource) -> Vec<(Handle, LabelPlan)> {
    let mut plans: Vec<(Handle, LabelPlan)> = label_index(source, &[PieceKind::BeamMark])
        .into_iter()
        .filter_map(|(parent, labels)| {
            let remove: Vec<Handle> = labels
                .into_iter()
                .filter(|(_, held)| !held)
                .map(|(label, _)| label)
                .collect();
            (!remove.is_empty()).then(|| {
                (
                    parent,
                    LabelPlan {
                        remove,
                        ..Default::default()
                    },
                )
            })
        })
        .collect();
    plans.sort_by_key(|(parent, _)| parent.value());
    plans
}

/// Plans every column, column group, beam and wall of the drawing's model space against the
/// catalogue as it is stored, the drawing read once: the beams by the drawing's switch, every
/// other element only if it has a label (which is rewritten where it is; none is added). An
/// unreadable catalogue is an error. The beams and walls are planned before the columns, so a
/// column's label keeps clear of the labels and outlines the beams and walls will have once the
/// plans are written; the plans come back in the drawing's order.
pub(crate) fn plan_all(
    source: &impl RecordSource,
) -> Result<Vec<(Handle, LabelPlan)>, StructError> {
    let doc = source.structural_document();
    if !marks::can_store(doc) {
        return Ok(Vec::new());
    }
    let marks = marks::read(doc)
        .map_err(StructError::Style)?
        .unwrap_or_default();
    let index = label_index(source, &LABEL_PARTS);
    let mut objects = Vec::new();
    for entity in doc.model_space_entities() {
        let Ok(Some(record @ StructRecord::Object(_))) =
            StructRecord::from_xdata(&entity.common().extended_data)
        else {
            continue;
        };
        objects.push((entity.common().handle, record));
    }
    let mut plans: Vec<Option<LabelPlan>> = vec![None; objects.len()];
    let mut keepouts = Keepouts::default();
    for beams_and_walls in [true, false] {
        for (position, (handle, record)) in objects.iter().enumerate() {
            let StructRecord::Object(kind) = record else {
                continue;
            };
            if part_of(kind).is_none()
                || matches!(kind, StructKind::Beam { .. } | StructKind::Wall { .. })
                    != beams_and_walls
            {
                continue;
            }
            let existing = index.get(handle).map_or(&[][..], Vec::as_slice);
            let on = wants_labels(kind, &marks, existing);
            // A beam or a wall is read whole, labelled or not: its outline is what a column's
            // label keeps clear of.
            let mut planned = element(
                doc,
                *handle,
                kind,
                on || beams_and_walls,
                &Placing {
                    marks: &marks,
                    keepouts: &keepouts,
                },
            )?;
            if !on {
                planned.specs.clear();
                planned.notices.clear();
            }
            if beams_and_walls {
                keepouts.add_planned(doc, &planned, existing, &marks);
            }
            plans[position] = plan_element(doc, &planned, &marks, existing, on)?;
        }
    }
    Ok(objects
        .into_iter()
        .zip(plans)
        .filter_map(|((handle, _), plan)| plan.map(|plan| (handle, plan)))
        .collect())
}

/// [`plan_all`] for a rewrite of the labels that exist (a new unit, new numbers): with the beams'
/// labels `beams_on` it is the whole of [`plan_all`]; with them off only the plans that change a
/// label (or tells that a held one still shows the old mark) are kept, so a type without a
/// number is not numbered by a drawing with nothing to rewrite.
pub(crate) fn plan_refresh(
    source: &impl RecordSource,
    beams_on: bool,
) -> Result<Vec<(Handle, LabelPlan)>, StructError> {
    let mut plans = plan_all(source)?;
    if !beams_on {
        plans.retain(|(_, plan)| {
            plan.changes_labels() || plan.notices.iter().any(|notice| notice == HELD_LABEL_NOTICE)
        });
    }
    Ok(plans)
}

/// Plans the elements named by `objects`, as [`plan_all`] does the whole drawing.
pub(crate) fn plan_objects(
    source: &impl RecordSource,
    objects: &[Handle],
) -> Result<Vec<(Handle, LabelPlan)>, StructError> {
    let doc = source.structural_document();
    let mut plans = Vec::new();
    for &handle in objects {
        let Some(entity) = doc.get_entity(handle) else {
            continue;
        };
        let Ok(Some(record @ StructRecord::Object(_))) =
            StructRecord::from_xdata(&entity.common().extended_data)
        else {
            continue;
        };
        if let Some(plan) = plan(source, handle, &record)? {
            plans.push((handle, plan));
        }
    }
    Ok(plans)
}

/// Whether committing `object` (not in the drawing yet) writes drawing data that an undo of
/// entity images alone does not take back: a number for its type, the label style or a label
/// layer. Such a commit is recorded with the structure image.
pub(crate) fn commit_writes_beyond_entities(doc: &CadDocument, object: &EntityType) -> bool {
    let Ok(Some(StructRecord::Object(kind))) =
        StructRecord::from_xdata(&object.common().extended_data)
    else {
        return false;
    };
    let (Some(key), Some(part)) = (MarkKey::of(&kind), part_of(&kind)) else {
        return false;
    };
    if !marks::can_store(doc) {
        return false;
    }
    let Ok(read) = marks::read(doc) else {
        return false;
    };
    let marks = read.unwrap_or_default();
    marks.number(&key).is_none()
        || (!per_object(&kind)
            && marks.labels_on()
            && (!label_style_is_ready(doc) || !doc.layers.contains(structural::piece_layer(part))))
}

/// Whether the drawing has the label text style.
pub(crate) fn label_style_is_ready(doc: &CadDocument) -> bool {
    doc.text_styles.contains(LABEL_STYLE)
}

/// Creates the label text style (Segoe UI, height 0: every label carries its own) unless the
/// drawing has one of that name, which is kept as it is. A style created while an undo
/// recording is open poisons it, as the slab mark's style does: only the structure image takes
/// the style back.
pub(crate) fn bind_label_style(scene: &mut Scene) -> Result<(), String> {
    if label_style_is_ready(&scene.document) {
        return Ok(());
    }
    if scene.is_recording_undo() {
        scene.poison_undo_recording();
    }
    let mut style = codec::tables::TextStyle::new(LABEL_STYLE);
    style.handle = scene.document.allocate_handle();
    style.font_file = LABEL_FONT_FILE.to_owned();
    style.true_type_font = LABEL_FONT_FAMILY.to_owned();
    scene
        .document
        .text_styles
        .add(style)
        .map_err(|error| error.to_string())
}

/// A plan with its text settled: the pieces to write and erase.
pub(crate) struct Resolved {
    /// The labels rewritten where they are.
    pub(crate) replace: Vec<(Handle, EntityType)>,
    /// The labels added, with their part.
    pub(crate) add: Vec<(PieceKind, EntityType)>,
    /// The labels erased.
    pub(crate) remove: Vec<Handle>,
    /// What the engineer is told.
    pub(crate) notices: Vec<String>,
}

/// One label as a Text piece, written as `text`, with its record and its layer.
fn label_piece(
    doc: &CadDocument,
    spec: &LabelSpec,
    text: String,
) -> Result<EntityType, StructError> {
    let anchor = Vector3::new(spec.anchor.x, spec.anchor.y, spec.anchor.z);
    let mut label = Text::with_value(text, anchor).with_height(spec.height);
    label.style = LABEL_STYLE.to_owned();
    label.rotation = spec.rotation;
    if spec.centred {
        label.horizontal_alignment = TextHorizontalAlignment::Middle;
        label.vertical_alignment = TextVerticalAlignment::Baseline;
        label.alignment_point = Some(anchor);
        // The stored start of a middle-aligned text is AutoCAD's, as the rib label keeps it; a
        // face that is only drawn with a stand-in keeps the anchor.
        let font = crate::entities::text_support::resolve_text_style(LABEL_STYLE, doc).font_name;
        if let Some(start) = crate::entities::text_start::text_start(
            &font,
            &label.value,
            label.height,
            label.width_factor,
            label.oblique_angle,
            label.rotation,
            4,
            0,
            anchor,
        )
        .map_err(|message| StructError::Style(message.to_owned()))?
        {
            label.insertion_point = start;
        }
    }
    label.common.layer = structural::piece_layer(spec.part).to_owned();
    StructRecord::Piece {
        part: spec.part,
        parent: spec.parent,
    }
    .write_xdata(&mut label.common.extended_data)?;
    Ok(EntityType::Text(label))
}

/// Settles a plan against the drawing: gives the types that lack one their next number and
/// writes the catalogue, binds the label style, and builds the Text pieces with their marks.
/// A catalogue that cannot be read or written leaves the element without labels and says so;
/// the element itself is never refused for it.
pub(crate) fn resolve(scene: &mut Scene, plan: LabelPlan) -> Result<Resolved, StructError> {
    let LabelPlan {
        keys,
        replace,
        add,
        remove,
        mut notices,
    } = plan;
    let mut resolved = Resolved {
        replace: Vec::new(),
        add: Vec::new(),
        remove,
        notices: Vec::new(),
    };
    let mut marks = match marks::read(&scene.document) {
        Ok(marks) => marks.unwrap_or_default(),
        Err(message) => {
            notices.push(message);
            resolved.notices = notices;
            resolved.remove.clear();
            return Ok(resolved);
        }
    };
    if !keys.is_empty() {
        let numbered = marks
            .assign_missing(keys)
            .and_then(|changed| match changed {
                true => marks::write(&mut scene.document, &marks).map(|()| true),
                false => Ok(false),
            });
        match numbered {
            Ok(true) => {
                if scene.is_recording_undo() {
                    scene.poison_undo_recording();
                }
            }
            Ok(false) => {}
            Err(message) => {
                notices.push(message);
                resolved.notices = notices;
                resolved.remove.clear();
                return Ok(resolved);
            }
        }
    }
    resolved.notices = notices;
    if replace.is_empty() && add.is_empty() {
        return Ok(resolved);
    }
    bind_label_style(scene).map_err(StructError::Style)?;
    let text_of = |spec: &LabelSpec| {
        marks
            .label_text(&spec.key)
            .ok_or_else(|| StructError::Style("A label's type has no mark.".to_owned()))
    };
    for (old, spec) in &replace {
        resolved
            .replace
            .push((*old, label_piece(&scene.document, spec, text_of(spec)?)?));
    }
    for spec in &add {
        resolved
            .add
            .push((spec.part, label_piece(&scene.document, spec, text_of(spec)?)?));
    }
    Ok(resolved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support::metre_doc;
    use crate::structural::schedule::test_support::{beam, column, wall};
    use crate::structural::{BeamKind, ColumnState};

    /// The command line the result dispatches, or a failure naming what came instead.
    fn dispatched(result: Option<CmdResult>) -> String {
        match result {
            Some(CmdResult::Dispatch(text)) => text,
            Some(CmdResult::NeedPoint) => panic!("the command asked another question"),
            Some(CmdResult::ReportError(message)) => panic!("the command refused: {message}"),
            Some(_) => panic!("the command answered with something else"),
            None => panic!("the command left the text unread"),
        }
    }

    fn keywords(command: &StrNumberCommand) -> Vec<String> {
        command
            .options()
            .into_iter()
            .map(|option| option.keyword)
            .collect()
    }

    fn type_text(command: &mut StrNumberCommand, text: &str) -> Option<CmdResult> {
        command.on_text_input(text)
    }

    #[test]
    fn it_asks_what_to_renumber_then_in_which_order() {
        let mut command = StrNumberCommand::default();
        assert_eq!(command.name(), "STRNUMBER");
        assert_eq!(
            command.prompt(),
            "Renumber [Columns/Beams/Walls/All] <All>:"
        );
        assert_eq!(keywords(&command), ["COLUMNS", "BEAMS", "WALLS", "ALL"]);
        assert!(command.input_kind().wants_text());
        assert_eq!(command.input_kind(), InputKind::SingleToken);
        assert!(matches!(
            type_text(&mut command, "Columns"),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(
            command.prompt(),
            "Order [Ascending/Descending] <Ascending>:"
        );
        assert_eq!(keywords(&command), ["ASCENDING", "DESCENDING"]);
        assert_eq!(
            dispatched(type_text(&mut command, "Descending")),
            "STRNUMBER_APPLY columns descending"
        );
    }

    #[test]
    fn enter_takes_all_and_ascending() {
        let mut command = StrNumberCommand::default();
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert_eq!(
            command.prompt(),
            "Order [Ascending/Descending] <Ascending>:"
        );
        assert_eq!(
            dispatched(Some(command.on_enter())),
            "STRNUMBER_APPLY all ascending"
        );
        // An empty typed answer is Enter.
        let mut command = StrNumberCommand::default();
        assert!(matches!(
            type_text(&mut command, "  "),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(
            dispatched(type_text(&mut command, "")),
            "STRNUMBER_APPLY all ascending"
        );
        // Only the first answer defaulted: the scope typed stays.
        let mut command = StrNumberCommand::default();
        type_text(&mut command, "beams");
        assert_eq!(
            dispatched(Some(command.on_enter())),
            "STRNUMBER_APPLY beams ascending"
        );
    }

    #[test]
    fn a_whole_word_or_the_start_no_other_word_shares_is_taken_in_either_case() {
        for (typed, scope) in [
            ("columns", Scope::Columns),
            ("COLUMNS", Scope::Columns),
            ("c", Scope::Columns),
            ("Be", Scope::Beams),
            ("beams", Scope::Beams),
            ("bo", Scope::All),
            ("BOTH", Scope::All),
            ("b", Scope::Beams),
            ("w", Scope::Walls),
            ("Walls", Scope::Walls),
            ("a", Scope::All),
            ("ALL", Scope::All),
        ] {
            assert_eq!(scope_of(typed), Some(scope), "{typed}");
        }
        for (typed, order) in [
            ("a", Order::Ascending),
            ("ASC", Order::Ascending),
            ("d", Order::Descending),
            ("Descending", Order::Descending),
        ] {
            assert_eq!(order_of(typed), Some(order), "{typed}");
        }
        // Nothing else is a word: "Both" is a word of two letters or more, for All.
        for typed in ["x", "bx", "bothh", "columnss", "wallss", "alll", ""] {
            assert_eq!(scope_of(typed), None, "{typed:?}");
        }
        for typed in ["", "x", "up", "descendingg"] {
            assert_eq!(order_of(typed), None, "{typed:?}");
        }
    }

    #[test]
    fn a_wrong_answer_names_the_choices_and_stays_at_its_prompt() {
        let mut command = StrNumberCommand::default();
        for typed in ["x", "bx"] {
            match type_text(&mut command, typed) {
                Some(CmdResult::ReportError(message)) => {
                    assert_eq!(message, "Choose Columns, Beams, Walls or All.", "{typed}")
                }
                _ => panic!("{typed} was not refused"),
            }
            assert_eq!(
                command.prompt(),
                "Renumber [Columns/Beams/Walls/All] <All>:"
            );
        }
        type_text(&mut command, "all");
        match type_text(&mut command, "sideways") {
            Some(CmdResult::ReportError(message)) => {
                assert_eq!(message, "Choose Ascending or Descending.")
            }
            _ => panic!("sideways was not refused"),
        }
        assert_eq!(
            command.prompt(),
            "Order [Ascending/Descending] <Ascending>:"
        );
        assert_eq!(
            dispatched(type_text(&mut command, "d")),
            "STRNUMBER_APPLY all descending"
        );
    }

    #[test]
    fn strnumber_words_name_walls_and_all() {
        // Typed words go through the same choice as the dispatched ones: walls and all can be
        // typed, "both" still means all, and a lone "b" is beams.
        for (typed, dispatch) in [
            ("w", "STRNUMBER_APPLY walls ascending"),
            ("Walls", "STRNUMBER_APPLY walls ascending"),
            ("a", "STRNUMBER_APPLY all ascending"),
            ("all", "STRNUMBER_APPLY all ascending"),
            ("both", "STRNUMBER_APPLY all ascending"),
            ("bo", "STRNUMBER_APPLY all ascending"),
            ("b", "STRNUMBER_APPLY beams ascending"),
            ("c", "STRNUMBER_APPLY columns ascending"),
        ] {
            let mut command = StrNumberCommand::default();
            assert!(
                matches!(type_text(&mut command, typed), Some(CmdResult::NeedPoint)),
                "{typed}"
            );
            assert_eq!(dispatched(Some(command.on_enter())), dispatch, "{typed}");
        }
        // The dispatched words are read back to the scope they were made from.
        for scope in [Scope::Columns, Scope::Beams, Scope::Walls, Scope::All] {
            assert_eq!(scope_of(&word_of(&SCOPES, scope)), Some(scope));
        }
    }

    #[test]
    fn a_point_changes_nothing() {
        let mut command = StrNumberCommand::default();
        assert!(matches!(
            command.on_point(DVec3::new(1.0, 2.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(
            command.prompt(),
            "Renumber [Columns/Beams/Walls/All] <All>:"
        );
    }

    // ----- STRLABELS -----

    fn switch_keywords(command: &StrLabelsCommand) -> Vec<String> {
        command
            .options()
            .into_iter()
            .map(|option| option.keyword)
            .collect()
    }

    #[test]
    fn strlabels_asks_on_off_or_units_with_the_current_state_as_the_default() {
        let off = StrLabelsCommand::new(false, LabelUnit::default());
        assert_eq!(off.name(), "STRLABELS");
        assert_eq!(off.prompt(), "Labels [On/Off/Units/Select] <Off>:");
        assert_eq!(switch_keywords(&off), ["ON", "OFF", "UNITS", "SELECT"]);
        assert!(off.input_kind().wants_text());
        assert_eq!(off.input_kind(), InputKind::SingleToken);
        let on = StrLabelsCommand::new(true, LabelUnit::default());
        assert_eq!(on.prompt(), "Labels [On/Off/Units/Select] <On>:");
        assert_eq!(switch_keywords(&on), ["ON", "OFF", "UNITS", "SELECT"]);
    }

    #[test]
    fn strlabels_over_a_selection_says_how_many_and_defaults_to_the_state_that_changes_them() {
        // Some labelled, some not: Enter labels them all.
        let mut some = StrLabelsCommand::new(false, LabelUnit::default()).for_objects(3, false);
        assert_eq!(
            some.prompt(),
            "Labels of 3 selected objects [On/Off/Units/Select] <On>:"
        );
        assert_eq!(dispatched(Some(some.on_enter())), "STRLABELS_APPLY on");
        // All labelled: Enter takes the labels off them, whatever the beams are at.
        let mut all = StrLabelsCommand::new(true, LabelUnit::default()).for_objects(1, true);
        assert_eq!(
            all.prompt(),
            "Labels of 1 selected object [On/Off/Units/Select] <Off>:"
        );
        assert_eq!(dispatched(Some(all.on_enter())), "STRLABELS_APPLY off");
        // A typed answer is the same word as anywhere.
        assert_eq!(dispatched(all.on_text_input("on")), "STRLABELS_APPLY on");
    }

    #[test]
    fn select_asks_for_the_objects_and_relaunches_with_them() {
        for typed in ["select", "SELECT", " Select ", "s", "sel"] {
            let mut command = StrLabelsCommand::new(false, LabelUnit::default());
            assert!(
                matches!(command.on_text_input(typed), Some(CmdResult::NeedPoint)),
                "{typed:?}"
            );
            assert_eq!(command.prompt(), "Select columns, walls or column groups:");
            assert!(command.is_selection_gathering());
            assert!(!command.input_kind().wants_text());
            // Nothing picked: the command says so and stops.
            assert!(matches!(
                command.on_enter(),
                CmdResult::CancelWithMessage(message) if message == "STRLABELS: no object selected."
            ));
            let handle = Handle::new(0x2A);
            assert!(matches!(
                command.on_selection_complete(vec![handle]),
                CmdResult::NeedPoint
            ));
            match command.on_enter() {
                CmdResult::Relaunch(name, picked) => {
                    assert_eq!(name, "STRLABELS_PICKED");
                    assert_eq!(picked, [handle]);
                }
                _ => panic!("{typed:?} did not relaunch with the picked objects"),
            }
        }
        // The word the command is started with has the same effect.
        assert!(is_select("select") && is_select("S") && is_select("sel"));
        assert!(!is_select("") && !is_select("on") && !is_select("selects"));
        let command = StrLabelsCommand::new(true, LabelUnit::default()).selecting();
        assert_eq!(command.prompt(), "Select columns, walls or column groups:");
    }

    #[test]
    fn units_asks_for_mm_cm_or_m_with_the_drawings_unit_as_the_default() {
        for (unit, prompt, line) in [
            (
                LabelUnit::Millimetres,
                "Label units [mm/cm/m] <mm>:",
                "STRLABELS_APPLY units mm",
            ),
            (
                LabelUnit::Centimetres,
                "Label units [mm/cm/m] <cm>:",
                "STRLABELS_APPLY units cm",
            ),
            (
                LabelUnit::Metres,
                "Label units [mm/cm/m] <m>:",
                "STRLABELS_APPLY units m",
            ),
        ] {
            let mut command = StrLabelsCommand::new(true, unit);
            // The word asks the next question and dispatches nothing.
            for typed in ["units", "UNITS", " Units ", "u", "un"] {
                let mut command = StrLabelsCommand::new(false, unit);
                assert!(
                    matches!(command.on_text_input(typed), Some(CmdResult::NeedPoint)),
                    "{typed:?}"
                );
                assert_eq!(command.prompt(), prompt, "{typed:?}");
            }
            assert!(matches!(
                command.on_text_input("Units"),
                Some(CmdResult::NeedPoint)
            ));
            assert_eq!(command.prompt(), prompt);
            assert_eq!(switch_keywords(&command), ["MM", "CM", "M"]);
            // Enter keeps the drawing's unit.
            assert_eq!(dispatched(Some(command.on_enter())), line);
        }
    }

    #[test]
    fn the_units_prompt_takes_each_unit_whole_and_refuses_what_is_not_one() {
        for (typed, line) in [
            ("mm", "STRLABELS_APPLY units mm"),
            ("MM", "STRLABELS_APPLY units mm"),
            ("cm", "STRLABELS_APPLY units cm"),
            ("Cm", "STRLABELS_APPLY units cm"),
            ("c", "STRLABELS_APPLY units cm"),
            ("m", "STRLABELS_APPLY units m"),
            ("M", "STRLABELS_APPLY units m"),
            (" cm ", "STRLABELS_APPLY units cm"),
            ("", "STRLABELS_APPLY units m"),
        ] {
            let mut command = StrLabelsCommand::new(true, LabelUnit::Metres).asking_units();
            assert_eq!(command.prompt(), "Label units [mm/cm/m] <m>:");
            assert_eq!(dispatched(command.on_text_input(typed)), line, "{typed:?}");
        }
        for typed in ["x", "mmm", "meters", "on", "5"] {
            let mut command = StrLabelsCommand::new(true, LabelUnit::Metres).asking_units();
            match command.on_text_input(typed) {
                Some(CmdResult::ReportError(message)) => {
                    assert_eq!(message, "Choose mm, cm or m.", "{typed:?}")
                }
                _ => panic!("{typed:?} was not refused"),
            }
            assert_eq!(command.prompt(), "Label units [mm/cm/m] <m>:");
        }
        // A point changes nothing at either prompt.
        let mut command = StrLabelsCommand::new(false, LabelUnit::Centimetres).asking_units();
        assert!(matches!(
            command.on_point(DVec3::new(1.0, 2.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(command.prompt(), "Label units [mm/cm/m] <cm>:");
    }

    #[test]
    fn strlabels_takes_on_and_off_whole_or_by_the_start_no_other_word_shares() {
        for (typed, line) in [
            ("on", "STRLABELS_APPLY on"),
            ("ON", "STRLABELS_APPLY on"),
            (" On ", "STRLABELS_APPLY on"),
            ("off", "STRLABELS_APPLY off"),
            ("OFF", "STRLABELS_APPLY off"),
            ("of", "STRLABELS_APPLY off"),
            ("Of", "STRLABELS_APPLY off"),
        ] {
            let mut command = StrLabelsCommand::new(false, LabelUnit::default());
            assert_eq!(dispatched(command.on_text_input(typed)), line, "{typed:?}");
        }
        // "o" starts both words; nothing else is one.
        for typed in ["o", "x", "onn", "offf", "yes"] {
            let mut command = StrLabelsCommand::new(true, LabelUnit::default());
            match command.on_text_input(typed) {
                Some(CmdResult::ReportError(message)) => {
                    assert_eq!(message, "Choose On, Off, Units or Select.", "{typed:?}")
                }
                _ => panic!("{typed:?} was not refused"),
            }
            assert_eq!(command.prompt(), "Labels [On/Off/Units/Select] <On>:");
        }
    }

    #[test]
    fn enter_keeps_the_state_the_drawing_is_in() {
        assert_eq!(
            dispatched(Some(StrLabelsCommand::new(false, LabelUnit::default()).on_enter())),
            "STRLABELS_APPLY off"
        );
        assert_eq!(
            dispatched(Some(StrLabelsCommand::new(true, LabelUnit::default()).on_enter())),
            "STRLABELS_APPLY on"
        );
        // An empty typed answer is Enter.
        assert_eq!(
            dispatched(StrLabelsCommand::new(true, LabelUnit::default()).on_text_input("  ")),
            "STRLABELS_APPLY on"
        );
    }

    #[test]
    fn a_point_changes_nothing_in_strlabels() {
        let mut command = StrLabelsCommand::new(false, LabelUnit::default());
        assert!(matches!(
            command.on_point(DVec3::new(1.0, 2.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(command.prompt(), "Labels [On/Off/Units/Select] <Off>:");
    }

    #[test]
    fn the_inline_words_are_the_same_choices() {
        assert_eq!(state_of("on"), Some(true));
        assert_eq!(state_of("OFF"), Some(false));
        assert_eq!(state_of("of"), Some(false));
        assert_eq!(state_of("o"), None);
        assert_eq!(state_of(""), None);
        assert_eq!(state_of("maybe"), None);
        // The units choice is its own word, and `m` is the metre, not the start of `mm`.
        assert_eq!(state_of("units"), None);
        assert!(is_units("units") && is_units("U") && is_units("un"));
        assert!(!is_units("on") && !is_units("") && !is_units("unitss") && !is_units("units cm"));
        assert_eq!(unit_of("mm"), Some(LabelUnit::Millimetres));
        assert_eq!(unit_of("CM"), Some(LabelUnit::Centimetres));
        assert_eq!(unit_of("m"), Some(LabelUnit::Metres));
        assert_eq!(unit_of("c"), Some(LabelUnit::Centimetres));
        assert_eq!(unit_of(""), None);
        assert_eq!(unit_of("km"), None);
        assert_eq!(unit_of("mmm"), None);
    }

    #[test]
    fn the_help_line_gives_the_correct_advice_for_keeping_a_moved_label() {
        assert!(STRLABELS_HELP.contains("returns to its place the next time its element changes"));
        assert!(STRLABELS_HELP.contains("move it to another layer and lock that layer"));
    }

    #[test]
    fn the_strlabels_help_names_walls() {
        assert!(STRLABELS_HELP.contains("Select columns, walls or column groups first"));
        assert!(STRLABELS_HELP.contains("beams' marks"));
    }

    // ----- Where a label goes -----

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn near_point(actual: DVec2, expected: (f64, f64)) {
        near(actual.x, expected.0);
        near(actual.y, expected.1);
    }

    #[test]
    fn a_label_reads_left_to_right_and_never_upside_down() {
        for (direction, degrees) in [
            ((1.0, 0.0), 0.0),
            ((-1.0, 0.0), 0.0),
            ((1.0, 1.0), 45.0),
            ((-1.0, -1.0), 45.0),
            ((-1.0, 1.0), -45.0),
            ((1.0, -1.0), -45.0),
            ((-3.0, 0.2), -(0.2f64 / 3.0).atan().to_degrees()),
        ] {
            near(
                reading_angle(DVec2::new(direction.0, direction.1)).to_degrees(),
                degrees,
            );
        }
    }

    #[test]
    fn a_vertical_segment_reads_upward_whichever_way_it_is_drawn() {
        near(reading_angle(DVec2::new(0.0, 1.0)), FRAC_PI_2);
        near(reading_angle(DVec2::new(0.0, -1.0)), FRAC_PI_2);
        // Just short of vertical, either side, keeps its own side.
        assert!(reading_angle(DVec2::new(-1e-3, 1.0)) < 0.0);
        assert!(reading_angle(DVec2::new(1e-3, 1.0)) > 0.0);
        assert!(reading_angle(DVec2::new(-1e-3, -1.0)) > 0.0);
        assert!(reading_angle(DVec2::new(1e-3, -1.0)) < 0.0);
    }

    #[test]
    fn a_beams_label_is_in_the_middle_of_the_beam_on_the_left_of_its_reading_direction() {
        // 30 cm wide, 25 cm text: 0.15 + 1.0 * 0.25 above the centreline.
        let (middle, angle) =
            beam_label_place(&[DVec2::new(0.0, 0.0), DVec2::new(6.0, 0.0)], false, 0.15, 0.25)
                .unwrap();
        near_point(middle, (3.0, 0.4));
        near(angle, 0.0);
        // Drawn the other way, the text still reads left to right, on the same side.
        let (middle, angle) =
            beam_label_place(&[DVec2::new(6.0, 0.0), DVec2::new(0.0, 0.0)], false, 0.15, 0.25)
                .unwrap();
        near_point(middle, (3.0, 0.4));
        near(angle, 0.0);
    }

    #[test]
    fn a_vertical_beams_label_reads_upward_on_its_left_either_way_it_is_drawn() {
        for points in [
            [DVec2::new(0.0, 0.0), DVec2::new(0.0, 6.0)],
            [DVec2::new(0.0, 6.0), DVec2::new(0.0, 0.0)],
        ] {
            let (middle, angle) = beam_label_place(&points, false, 0.15, 0.25).unwrap();
            near_point(middle, (-0.4, 3.0));
            near(angle, FRAC_PI_2);
        }
    }

    #[test]
    fn a_diagonal_beams_label_is_turned_with_it() {
        let (middle, angle) =
            beam_label_place(&[DVec2::new(0.0, 0.0), DVec2::new(3.0, 3.0)], false, 0.15, 0.25)
                .unwrap();
        near(angle, std::f64::consts::FRAC_PI_4);
        let shift = 0.4 * std::f64::consts::FRAC_1_SQRT_2;
        near_point(middle, (1.5 - shift, 1.5 + shift));
    }

    #[test]
    fn the_ink_of_a_beams_label_clears_the_beam_by_a_third_of_the_text_height_in_every_direction() {
        // Segoe UI, from the font: the ink of "B1 (250X600)" runs from the descender of a bracket,
        // 0.227 of the text height below the baseline, to the top of a digit, 1.017 above it,
        // and a middle-aligned text is anchored at the middle of that ink: 0.622 either side.
        let ink_half = 0.622;
        let (half_width, height) = (0.15, 0.25);
        for degrees in [0.0f64, 45.0, 90.0, 180.0, 270.0] {
            let along = DVec2::new(degrees.to_radians().cos(), degrees.to_radians().sin());
            let from = DVec2::new(1.0, 2.0);
            let (middle, angle) =
                beam_label_place(&[from, from + along * 6.0], false, half_width, height).unwrap();
            // Never upside down.
            assert!(angle > -FRAC_PI_2 && angle <= FRAC_PI_2 + SAME, "{degrees}: {angle}");
            // The text's own up is the left of its reading direction; its nearest ink to the
            // beam is the bottom of the ink box, below the anchor.
            let up = DVec2::new(-angle.sin(), angle.cos());
            let ink_bottom = middle - up * (ink_half * height);
            let centre = (from + along * 3.0) - ink_bottom;
            // The distance of that ink from the beam's centreline, across the beam.
            let across = centre.dot(up).abs();
            let clear = across - half_width;
            assert!(
                clear >= 0.3 * height - 1e-9,
                "{degrees} degrees: {clear} clear of the beam, under 0.3 of {height}"
            );
            // The ink is on the same side of the beam as the label, not across it.
            assert!((middle - (from + along * 3.0)).dot(up) > 0.0, "{degrees}");
        }
    }

    #[test]
    fn the_longest_segment_of_a_bent_beam_carries_the_label() {
        let points = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 5.0),
            DVec2::new(3.0, 5.0),
        ];
        let (middle, angle) = beam_label_place(&points, false, 0.15, 0.25).unwrap();
        near_point(middle, (2.0 - 0.4, 2.5));
        near(angle, FRAC_PI_2);
    }

    #[test]
    fn of_two_segments_of_one_length_the_first_carries_the_label() {
        let points = [DVec2::new(0.0, 0.0), DVec2::new(4.0, 0.0), DVec2::new(4.0, 4.0)];
        let (middle, angle) = beam_label_place(&points, false, 0.15, 0.25).unwrap();
        near_point(middle, (2.0, 0.4));
        near(angle, 0.0);
    }

    #[test]
    fn a_closed_centreline_counts_its_closing_segment() {
        let points = [DVec2::new(0.0, 0.0), DVec2::new(2.0, 0.0), DVec2::new(2.0, 1.0)];
        // Open, the first segment (2 m) is the longest.
        let (middle, angle) = beam_label_place(&points, false, 0.15, 0.25).unwrap();
        near_point(middle, (1.0, 0.4));
        near(angle, 0.0);
        // Closed, the closing segment (the hypotenuse) is.
        let (middle, angle) = beam_label_place(&points, true, 0.15, 0.25).unwrap();
        let along = (1.0f64).atan2(2.0);
        near(angle, along);
        near_point(
            middle,
            (1.0 - 0.4 * along.sin(), 0.5 + 0.4 * along.cos()),
        );
    }

    #[test]
    fn a_centreline_with_no_length_has_no_label() {
        assert!(beam_label_place(&[], false, 0.15, 0.25).is_none());
        assert!(beam_label_place(&[DVec2::new(1.0, 1.0)], false, 0.15, 0.25).is_none());
        assert!(
            beam_label_place(&[DVec2::new(1.0, 1.0), DVec2::new(1.0, 1.0)], false, 0.15, 0.25)
                .is_none()
        );
    }

    fn rectangle(half_x: f64, half_y: f64) -> [DVec2; 4] {
        [
            DVec2::new(-half_x, -half_y),
            DVec2::new(half_x, -half_y),
            DVec2::new(half_x, half_y),
            DVec2::new(-half_x, half_y),
        ]
    }

    #[test]
    fn a_columns_label_starts_from_its_upper_right_corner() {
        near_point(column_label_corner(&rectangle(0.15, 0.30)), (0.15, 0.30));
        // Turned a quarter turn, the section is 60 by 30 on the plan.
        near_point(column_label_corner(&rectangle(0.30, 0.15)), (0.30, 0.15));
    }

    #[test]
    fn the_corner_does_not_depend_on_where_the_outline_starts_or_which_way_it_runs() {
        let corners = rectangle(0.15, 0.30);
        for shift in 0..4 {
            let mut turned = corners;
            turned.rotate_left(shift);
            near_point(column_label_corner(&turned), (0.15, 0.30));
            turned.reverse();
            near_point(column_label_corner(&turned), (0.15, 0.30));
        }
    }

    #[test]
    fn of_two_corners_that_tie_the_upper_one_is_taken() {
        // A column turned 45 degrees: its right and top corners have the same x + y.
        let diamond = [
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, 1.0),
            DVec2::new(-1.0, 0.0),
            DVec2::new(0.0, -1.0),
        ];
        for shift in 0..4 {
            let mut turned = diamond;
            turned.rotate_left(shift);
            near_point(column_label_corner(&turned), (0.0, 1.0));
            turned.reverse();
            near_point(column_label_corner(&turned), (0.0, 1.0));
        }
    }

    #[test]
    fn a_columns_label_stays_at_the_offset_at_every_section_and_turn() {
        // 25 cm text, 5 cm out on each axis: the ink's lowest-left point is 4.3 cm beyond the
        // corner along the diagonal, so the guard never moves it.
        let (offset, height) = (0.05, 0.25);
        for (half_x, half_y) in [
            (0.10, 0.10),
            (0.15, 0.30),
            (0.30, 0.15),
            (0.50, 0.125),
            (1.0, 0.2),
        ] {
            for degrees in 0..360 {
                let turn = (degrees as f64).to_radians();
                let (sin, cos) = turn.sin_cos();
                let mut corners = rectangle(half_x, half_y);
                for corner in &mut corners {
                    *corner = DVec2::new(
                        corner.x * cos - corner.y * sin + 3.0,
                        corner.x * sin + corner.y * cos - 2.0,
                    );
                }
                let corner = column_label_corner(&corners);
                let start = column_label_start(&corners, offset, height);
                near_point(start, (corner.x + offset, corner.y + offset));
                assert!(
                    ink_is_clear_of(&corners, start, height),
                    "{half_x}x{half_y} at {degrees}"
                );
            }
        }
    }

    /// Whether the ink of a label starting at `start` (a 15-height long text box, from the
    /// bracket's descender up) shares no point with the convex outline `corners`: a separating
    /// axis between the two, tried on the box's axes and on the outline's edge normals.
    fn ink_is_clear_of(corners: &[DVec2; 4], start: DVec2, height: f64) -> bool {
        let low = start - DVec2::new(0.0, LABEL_DESCENT_HEIGHTS * height);
        let ink = [
            low,
            low + DVec2::new(15.0 * height, 0.0),
            low + DVec2::new(15.0 * height, 1.244 * height),
            low + DVec2::new(0.0, 1.244 * height),
        ];
        let mut axes = vec![DVec2::X, DVec2::Y];
        for index in 0..4 {
            let edge = corners[(index + 1) % 4] - corners[index];
            axes.push(DVec2::new(-edge.y, edge.x).normalize());
        }
        axes.iter().any(|axis| {
            let (column_low, column_high) = corners
                .iter()
                .map(|corner| corner.dot(*axis))
                .fold((f64::MAX, f64::MIN), |(low, high), value| {
                    (low.min(value), high.max(value))
                });
            let (ink_low, ink_high) = ink
                .iter()
                .map(|point| point.dot(*axis))
                .fold((f64::MAX, f64::MIN), |(low, high), value| {
                    (low.min(value), high.max(value))
                });
            ink_low > column_high || ink_high < column_low
        })
    }

    #[test]
    fn a_label_that_would_touch_its_column_is_moved_out_along_the_diagonal() {
        let (height, corners) = (0.25, rectangle(0.15, 0.30));
        // With no offset the descender would reach into the column: the start moves out until a
        // tenth of the text height is clear, equally on both axes.
        let start = column_label_start(&corners, 0.0, height);
        assert!(start.x > 0.15 && start.y > 0.30);
        near(start.x - 0.15, start.y - 0.30);
        let gap = (start.x + start.y - LABEL_DESCENT_HEIGHTS * height) - (0.15 + 0.30);
        near(gap, COLUMN_GAP_HEIGHTS * height);
        assert!(ink_is_clear_of(&corners, start, height));
        // An offset that already leaves the gap is kept as it is.
        near_point(column_label_start(&corners, 0.05, height), (0.20, 0.35));
        // A taller text needs the move at the same offset.
        let taller = column_label_start(&corners, 0.05, 1.0);
        assert!(taller.x > 0.20 && taller.y > 0.35);
        assert!(ink_is_clear_of(&corners, taller, 1.0));
    }

    // ----- A wall's label -----

    #[test]
    fn a_walls_label_is_in_the_middle_of_its_longest_segment_on_the_right_of_its_reading_direction()
    {
        // 25 cm thick, 25 cm text: 0.125 + 1.0 * 0.25 to the right of the reading direction.
        let (middle, angle) = wall_label_place(
            &[DVec2::new(0.0, 0.0), DVec2::new(6.0, 0.0)],
            false,
            0.125,
            0.25,
        )
        .unwrap();
        near_point(middle, (3.0, -0.375));
        near(angle, 0.0);
        // A vertical wall reads upward, and its right is the +X side.
        let points = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 6.0),
        ];
        let (middle, angle) = wall_label_place(&points, false, 0.125, 0.25).unwrap();
        near_point(middle, (2.375, 3.0));
        near(angle, FRAC_PI_2);
        // The beam's rule on the same line is the other side of it.
        let (beams, _) = beam_label_place(&points, false, 0.125, 0.25).unwrap();
        near_point(beams, (1.625, 3.0));
    }

    #[test]
    fn a_walls_label_is_never_upside_down_whichever_way_it_was_drawn() {
        let forward = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 6.0),
        ];
        let mut reversed = forward;
        reversed.reverse();
        let (a, angle_a) = wall_label_place(&forward, false, 0.125, 0.25).unwrap();
        let (b, angle_b) = wall_label_place(&reversed, false, 0.125, 0.25).unwrap();
        near_point(b, (a.x, a.y));
        near(angle_a, angle_b);
        for degrees in [0.0f64, 30.0, 90.0, 135.0, 180.0, 225.0, 270.0, 315.0] {
            let along = DVec2::new(degrees.to_radians().cos(), degrees.to_radians().sin());
            let (_, angle) =
                wall_label_place(&[DVec2::ZERO, along * 4.0], false, 0.125, 0.25).unwrap();
            assert!(
                angle > -FRAC_PI_2 && angle <= FRAC_PI_2 + SAME,
                "{degrees}: {angle}"
            );
        }
    }

    #[test]
    fn the_ink_of_a_walls_label_clears_the_wall_by_a_third_of_the_text_height_in_every_direction() {
        let ink_half = 0.622;
        let (half_width, height) = (0.125, 0.25);
        for degrees in [0.0f64, 45.0, 90.0, 180.0, 270.0] {
            let along = DVec2::new(degrees.to_radians().cos(), degrees.to_radians().sin());
            let from = DVec2::new(1.0, 2.0);
            let (middle, angle) =
                wall_label_place(&[from, from + along * 6.0], false, half_width, height).unwrap();
            // The text's own up is the left of its reading direction; the wall is below the
            // label, so the nearest ink is the bottom of the ink box.
            let up = DVec2::new(-angle.sin(), angle.cos());
            let centre = from + along * 3.0;
            assert!(
                (middle - centre).dot(up) < 0.0,
                "{degrees}: the label is on the right"
            );
            let ink_top = middle + up * (ink_half * height);
            let clear = (centre - ink_top).dot(up).abs() - half_width;
            assert!(
                clear >= 0.3 * height - 1e-9,
                "{degrees} degrees: {clear} clear of the wall, under 0.3 of {height}"
            );
        }
    }

    #[test]
    fn a_closed_walls_closing_segment_counts_for_its_label() {
        let points = [
            DVec2::new(0.0, 0.0),
            DVec2::new(2.0, 0.0),
            DVec2::new(2.0, 1.0),
        ];
        let (middle, angle) = wall_label_place(&points, false, 0.125, 0.25).unwrap();
        near_point(middle, (1.0, -0.375));
        near(angle, 0.0);
        let (middle, angle) = wall_label_place(&points, true, 0.125, 0.25).unwrap();
        let along = (1.0f64).atan2(2.0);
        near(angle, along);
        // The right of the hypotenuse's reading direction, below it.
        near_point(
            middle,
            (1.0 + 0.375 * along.sin(), 0.5 - 0.375 * along.cos()),
        );
    }

    // ----- Planning a column's or a beam's labels against a drawing -----

    fn is_column(kind: &StructKind) -> bool {
        matches!(kind, StructKind::Column { .. })
    }

    fn is_beam(kind: &StructKind) -> bool {
        matches!(kind, StructKind::Beam { .. })
    }

    fn is_wall(kind: &StructKind) -> bool {
        matches!(kind, StructKind::Wall { .. })
    }

    /// The handle, record and type of the first object of the drawing that `wanted` takes.
    fn first_object(
        doc: &CadDocument,
        wanted: fn(&StructKind) -> bool,
    ) -> (Handle, StructRecord, MarkKey) {
        doc.model_space_entities()
            .find_map(|entity| {
                let record = StructRecord::from_xdata(&entity.common().extended_data)
                    .ok()
                    .flatten()?;
                let StructRecord::Object(kind) = &record else {
                    return None;
                };
                wanted(kind).then(|| {
                    let key = MarkKey::of(kind).expect("a column, beam or wall has a type");
                    (entity.common().handle, record.clone(), key)
                })
            })
            .expect("the drawing has the object")
    }

    /// Writes a catalogue with the switch `on` and the types `keys` numbered in that order.
    fn with_catalogue(doc: &mut CadDocument, on: bool, keys: &[MarkKey]) {
        let mut catalogue = Marks::default();
        for key in keys {
            catalogue.mark_for(*key).unwrap();
        }
        catalogue.set_labels_on(on);
        marks::write(doc, &catalogue).expect("the drawing has a Model layout");
    }

    fn column_drawing() -> (CadDocument, Handle, StructRecord, MarkKey) {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        let (handle, record, key) = first_object(&doc, is_column);
        (doc, handle, record, key)
    }

    /// [`plan`] for a column, column group or wall whose label is asked for: STRLABELS On over a
    /// selection that holds it. A column and a wall are labelled only so; the drawing's switch is
    /// the beams'.
    fn plan_on(
        doc: &CadDocument,
        handle: Handle,
        _record: &StructRecord,
    ) -> Result<Option<LabelPlan>, StructError> {
        Ok(plan_objects_on(doc, &[handle])?
            .into_iter()
            .next()
            .map(|(_, planned)| planned))
    }

    /// Writes `object`'s label as the staging would: a Text of the type's text at `spec`, with
    /// the piece record of `part`.
    fn write_label(
        doc: &mut CadDocument,
        object: Handle,
        part: PieceKind,
        spec: &LabelSpec,
    ) -> Handle {
        let catalogue = marks::read(doc).unwrap().unwrap_or_default();
        let text = catalogue.label_text(&spec.key).unwrap_or_default();
        assert_eq!((spec.part, spec.parent), (part, object));
        // Built as a drawn label is, so a centred one is stored the way the plan reads it.
        let written = label_piece(doc, spec, text).expect("the label is built");
        doc.add_entity(written).expect("the label is added")
    }

    #[test]
    fn a_column_with_the_labels_off_only_needs_its_type_numbered() {
        let (mut doc, handle, record, key) = column_drawing();
        let planned = plan(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys, [key]);
        assert!(planned.add.is_empty() && planned.replace.is_empty() && planned.remove.is_empty());
        assert!(planned.notices.is_empty());
        // A number in the catalogue is a plan that changes nothing.
        with_catalogue(&mut doc, false, &[key]);
        assert!(plan(&doc, handle, &record).unwrap().is_none());
    }

    #[test]
    fn a_column_with_the_labels_on_is_planned_at_its_upper_right_corner() {
        let (mut doc, handle, record, key) = column_drawing();
        with_catalogue(&mut doc, true, &[]);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys, [key]);
        assert_eq!(planned.add.len(), 1);
        let spec = &planned.add[0];
        assert_eq!(
            (spec.part, spec.parent, spec.key, spec.centred),
            (PieceKind::ColumnMark, handle, key, false)
        );
        // A 30x60 column centred at the origin: its corner (0.15, 0.30) and 5 cm.
        near(spec.anchor.x, 0.20);
        near(spec.anchor.y, 0.35);
        near(spec.anchor.z, 0.0);
        near(spec.rotation, 0.0);
        near(spec.height, 0.25);
        assert!(planned.writes_beyond_entities(&doc));
        // With its number already in the catalogue only the label is planned, and a bare
        // drawing still has no label style or layer for it.
        with_catalogue(&mut doc, true, &[key]);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.keys.is_empty());
        assert_eq!(planned.add.len(), 1);
        assert!(planned.writes_beyond_entities(&doc));
    }

    #[test]
    fn a_beam_is_planned_in_the_middle_of_its_length_on_the_left() {
        let mut doc = metre_doc();
        let handle = beam(
            &mut doc,
            &[[0.0, 0.0], [6.0, 0.0]],
            30.0,
            70.0,
            BeamKind::Dropped,
        );
        let (_, record, key) = first_object(&doc, is_beam);
        with_catalogue(&mut doc, true, &[key]);
        let planned = plan(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.keys.is_empty());
        assert_eq!(planned.add.len(), 1);
        let spec = &planned.add[0];
        assert_eq!(
            (spec.part, spec.parent, spec.key, spec.centred),
            (PieceKind::BeamMark, handle, key, true)
        );
        near(spec.anchor.x, 3.0);
        near(spec.anchor.y, 0.4);
        near(spec.rotation, 0.0);
        near(spec.height, 0.25);
    }

    #[test]
    fn a_beam_that_is_not_in_the_xy_plane_is_told_so_and_has_no_label() {
        let mut doc = metre_doc();
        let handle = beam(
            &mut doc,
            &[[0.0, 0.0], [6.0, 0.0]],
            30.0,
            70.0,
            BeamKind::Dropped,
        );
        let (_, record, key) = first_object(&doc, is_beam);
        with_catalogue(&mut doc, true, &[key]);
        let Some(EntityType::MLine(mline)) = doc.get_entity_mut(handle) else {
            panic!("the beam is a multiline");
        };
        mline.normal = Vector3::new(1.0, 0.0, 0.0);
        let planned = plan(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.add.is_empty() && planned.replace.is_empty());
        assert_eq!(
            planned.notices,
            [format!(
                "Beam {} is not drawn in the XY plane; it has no label.",
                structural::model::tag(handle)
            )]
        );
    }

    #[test]
    fn an_unreadable_catalogue_is_told_and_leaves_the_element_without_a_plan_to_write() {
        let (mut doc, handle, record, key) = column_drawing();
        with_catalogue(&mut doc, true, &[key]);
        marks::spoil(&mut doc);
        let planned = plan(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.keys.is_empty() && planned.add.is_empty() && planned.replace.is_empty());
        assert_eq!(planned.notices.len(), 1);
        assert!(
            planned.notices[0].starts_with("The mark catalogue"),
            "{}",
            planned.notices[0]
        );
    }

    /// A wall drawn along `path` with its type numbered and the labels on.
    fn walled(path: &[[f64; 2]], thickness: f64) -> (CadDocument, Handle, StructRecord, MarkKey) {
        let mut doc = metre_doc();
        wall(&mut doc, path, thickness, ColumnState::Continuous);
        let (handle, record, key) = first_object(&doc, is_wall);
        with_catalogue(&mut doc, true, &[key]);
        (doc, handle, record, key)
    }

    #[test]
    fn a_wall_with_the_labels_off_only_needs_its_type_numbered() {
        let mut doc = metre_doc();
        wall(
            &mut doc,
            &[[0.0, 0.0], [6.0, 0.0]],
            25.0,
            ColumnState::Continuous,
        );
        let (handle, record, key) = first_object(&doc, is_wall);
        let planned = plan(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys, [key]);
        assert!(planned.add.is_empty() && planned.replace.is_empty() && planned.remove.is_empty());
        assert!(planned.notices.is_empty());
        assert_eq!(key.prefix, marks::Prefix::Wall);
        with_catalogue(&mut doc, false, &[key]);
        assert!(plan(&doc, handle, &record).unwrap().is_none());
    }

    #[test]
    fn a_wall_label_is_planned_at_the_middle_of_its_longest_segment_on_the_right() {
        let (doc, handle, record, key) = walled(&[[0.0, 0.0], [2.0, 0.0], [2.0, 6.0]], 25.0);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.keys.is_empty());
        assert_eq!(planned.add.len(), 1);
        let spec = &planned.add[0];
        assert_eq!(
            (spec.part, spec.parent, spec.key, spec.centred),
            (PieceKind::WallMark, handle, key, true)
        );
        // 25 cm thick, 25 cm text: the longest segment (2,0)-(2,6) reads upward, and its right
        // is +X: 2.0 + 0.125 + 0.25.
        near(spec.anchor.x, 2.375);
        near(spec.anchor.y, 3.0);
        near(spec.anchor.z, 0.0);
        near(spec.rotation, FRAC_PI_2);
        near(spec.height, 0.25);
        assert!(planned.writes_beyond_entities(&doc));
    }

    #[test]
    fn a_wall_drawn_the_other_way_is_labelled_in_the_same_place_and_upright() {
        let (doc, handle, record, _) = walled(&[[2.0, 6.0], [2.0, 0.0], [0.0, 0.0]], 25.0);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = &planned.add[0];
        near(spec.anchor.x, 2.375);
        near(spec.anchor.y, 3.0);
        near(spec.rotation, FRAC_PI_2);
    }

    #[test]
    fn a_closed_wall_is_labelled_on_its_closing_segment_when_that_is_the_longest() {
        let mut doc = metre_doc();
        let path = [[0.0, 0.0], [2.0, 0.0], [2.0, 1.0]];
        let handle = crate::structural::model::test_support::polyline(&mut doc, &path, true);
        let record = StructRecord::Object(StructKind::Wall {
            thickness_cm: 20.0,
            state: ColumnState::Continuous,
        });
        crate::structural::model::test_support::place(&mut doc, handle, &record);
        let key = MarkKey::of(match &record {
            StructRecord::Object(kind) => kind,
            _ => unreachable!(),
        })
        .unwrap();
        with_catalogue(&mut doc, true, &[key]);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = &planned.add[0];
        let along = (1.0f64).atan2(2.0);
        near(spec.rotation, along);
        near(spec.anchor.x, 1.0 + (0.10 + 0.25) * along.sin());
        near(spec.anchor.y, 0.5 - (0.10 + 0.25) * along.cos());
    }

    #[test]
    fn a_wall_drawn_as_a_line_is_labelled_like_a_polyline() {
        let mut doc = metre_doc();
        let handle = crate::structural::model::test_support::line(&mut doc, [0.0, 0.0], [6.0, 0.0]);
        let record = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Stopped,
        });
        crate::structural::model::test_support::place(&mut doc, handle, &record);
        let key = MarkKey::of(match &record {
            StructRecord::Object(kind) => kind,
            _ => unreachable!(),
        })
        .unwrap();
        with_catalogue(&mut doc, true, &[key]);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert!(planned.notices.is_empty());
        let spec = &planned.add[0];
        assert_eq!((spec.part, spec.centred), (PieceKind::WallMark, true));
        near(spec.anchor.x, 3.0);
        near(spec.anchor.y, -0.375);
        near(spec.rotation, 0.0);
        // A line that runs the other way is read left to right all the same.
        let Some(EntityType::Line(line)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a line");
        };
        std::mem::swap(&mut line.start, &mut line.end);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = &planned.add[0];
        near(spec.anchor.x, 3.0);
        near(spec.anchor.y, -0.375);
        near(spec.rotation, 0.0);
    }

    #[test]
    fn a_wall_at_a_level_carries_its_label_at_that_level() {
        let (mut doc, handle, record, _) = walled(&[[0.0, 0.0], [6.0, 0.0]], 25.0);
        let Some(EntityType::LwPolyline(polyline)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a polyline");
        };
        polyline.elevation = 3.2;
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        near(planned.add[0].anchor.z, 3.2);
        // A polyline whose normal is turned over is read through its own frame: the world
        // points are mirrored across the Y axis and at the negated elevation.
        let Some(EntityType::LwPolyline(polyline)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a polyline");
        };
        polyline.normal = Vector3::new(0.0, 0.0, -1.0);
        polyline.elevation = 2.0;
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = &planned.add[0];
        near(spec.anchor.x, -3.0);
        near(spec.anchor.y, -0.375);
        near(spec.anchor.z, -2.0);
        near(spec.rotation, 0.0);
    }

    #[test]
    fn a_wall_off_the_xy_plane_is_told_so_has_no_label_and_still_numbers_its_type() {
        let (mut doc, handle, record, key) = walled(&[[0.0, 0.0], [2.0, 0.0], [2.0, 6.0]], 25.0);
        // No number for its type yet: the plan still names it.
        with_catalogue(&mut doc, true, &[]);
        let tag = structural::model::tag(handle);
        let expected = [format!(
            "Wall {tag} is not drawn in the XY plane; it has no label."
        )];
        // A working plane facing +X: its points are at different heights.
        let Some(EntityType::LwPolyline(polyline)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a polyline");
        };
        polyline.normal = Vector3::new(1.0, 0.0, 0.0);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys, [key]);
        assert!(planned.add.is_empty() && planned.replace.is_empty());
        assert_eq!(planned.notices, expected);
        assert!(is_wall_label_notice(&planned.notices[0]));
        // Along its own x axis the points share a height, but the wall is still drawn upright:
        // the normal says so.
        let Some(EntityType::LwPolyline(polyline)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a polyline");
        };
        polyline.vertices.truncate(2);
        polyline.vertices[1].location.y = 0.0;
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.notices, expected);
        assert!(planned.add.is_empty());
    }

    #[test]
    fn a_sloping_line_wall_is_told_so_and_has_no_label() {
        let mut doc = metre_doc();
        let handle = crate::structural::model::test_support::line(&mut doc, [0.0, 0.0], [6.0, 0.0]);
        let record = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        });
        crate::structural::model::test_support::place(&mut doc, handle, &record);
        with_catalogue(&mut doc, true, &[]);
        let Some(EntityType::Line(line)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a line");
        };
        line.end.z = 1.0;
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys.len(), 1);
        assert!(planned.add.is_empty());
        assert_eq!(
            planned.notices,
            [format!(
                "Wall {} is not drawn in the XY plane; it has no label.",
                structural::model::tag(handle)
            )]
        );
    }

    #[test]
    fn a_wall_with_an_arc_is_told_so_has_no_label_and_still_numbers_its_type() {
        let (mut doc, handle, record, key) = walled(&[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]], 25.0);
        with_catalogue(&mut doc, true, &[]);
        let Some(EntityType::LwPolyline(polyline)) = doc.get_entity_mut(handle) else {
            panic!("the wall is a polyline");
        };
        polyline.vertices[0].bulge = 0.5;
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        assert_eq!(planned.keys, [key]);
        assert!(planned.add.is_empty() && planned.replace.is_empty());
        let expected = format!(
            "Wall {} has an arc segment; it has no label.",
            structural::model::tag(handle)
        );
        assert_eq!(planned.notices, [expected.clone()]);
        assert!(is_wall_label_notice(&expected));
        // Nothing else is taken for a wall notice.
        assert!(!is_wall_label_notice(HELD_LABEL_NOTICE));
        assert!(!is_wall_label_notice(
            "Beam 2A is not drawn in the XY plane; it has no label."
        ));
        assert!(!is_wall_label_notice("Wall 2A is too thin."));
    }

    #[test]
    fn a_moved_wall_replaces_its_label_and_an_unmoved_one_is_left_alone() {
        let (mut doc, handle, record, key) = walled(&[[0.0, 0.0], [6.0, 0.0]], 25.0);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = planned.add[0].clone();
        // Write the label as the staging does, with the type's text.
        let text = Marks::default().label_text(&key);
        assert!(
            text.is_none(),
            "an empty catalogue has no text for the type"
        );
        let mut catalogue = marks::read(&doc).unwrap().unwrap();
        let text = catalogue.label_text(&key).expect("the type is numbered");
        assert_eq!(text, "W1 (250)");
        let anchor = Vector3::new(spec.anchor.x, spec.anchor.y, spec.anchor.z);
        let mut written = Text::with_value(text.clone(), anchor).with_height(spec.height);
        written.style = LABEL_STYLE.to_owned();
        written.rotation = spec.rotation;
        written.horizontal_alignment = TextHorizontalAlignment::Middle;
        written.alignment_point = Some(anchor);
        let label = doc
            .add_entity(EntityType::Text(written))
            .expect("the label is added");
        assert!(is_current(
            doc.get_entity(label).unwrap(),
            &spec,
            Some(text.as_str())
        ));
        // A thicker wall moves the text away from the centreline and changes the text.
        let thicker = StructRecord::Object(StructKind::Wall {
            thickness_cm: 30.0,
            state: ColumnState::Continuous,
        });
        let thicker_key = MarkKey::of(match &thicker {
            StructRecord::Object(kind) => kind,
            _ => unreachable!(),
        })
        .unwrap();
        catalogue.mark_for(thicker_key).unwrap();
        marks::write(&mut doc, &catalogue).unwrap();
        let after = plan_with(&doc, handle, &thicker, &catalogue, &[(label, false)], &Keepouts::default())
            .unwrap()
            .expect("a plan");
        assert_eq!(after.replace.len(), 1);
        assert_eq!(after.replace[0].0, label);
        near(after.replace[0].1.anchor.y, -(0.15 + 0.25));
        // Nothing changed: nothing to plan.
        assert!(
            plan_with(&doc, handle, &record, &catalogue, &[(label, false)], &Keepouts::default())
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn only_a_column_a_column_group_a_beam_or_a_wall_has_a_plan() {
        let mut doc = metre_doc();
        let handle = crate::structural::model::test_support::line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
        let wall = StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        });
        let planned = plan(&doc, handle, &wall)
            .unwrap()
            .expect("a wall has a plan");
        assert_eq!(planned.keys.len(), 1);
        for record in [
            StructRecord::Object(StructKind::Opening),
            StructRecord::Object(StructKind::Slab {
                slab_type: crate::structural::SlabType::HollowX,
                thickness_cm: 20.0,
                band_cm: 0.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            }),
        ] {
            assert!(plan(&doc, handle, &record).unwrap().is_none());
        }
        // A piece is never an element.
        let piece = StructRecord::Piece {
            part: PieceKind::WallMark,
            parent: handle,
        };
        assert!(plan(&doc, handle, &piece).unwrap().is_none());
    }

    // ----- Keeping a column's label clear of the beams' and the walls' -----

    #[test]
    fn a_labels_width_is_a_table_a_little_over_what_autocad_draws() {
        // AutoCAD draws "C1 (300X600)" 8.33 text heights wide in Segoe UI.
        let width = text_width_heights("C1 (300X600)");
        assert!(width > 8.33 && width < 8.33 * 1.05, "{width}");
        // Every character counts, a wide one more.
        assert!(text_width_heights("W1 (250)") > text_width_heights("B1 (250)"));
        assert!(text_width_heights("B1 (250X600)") > text_width_heights("B1 (250)"));
        near(text_width_heights(""), 0.0);
    }

    #[test]
    fn two_boxes_overlap_when_they_share_an_area_and_not_when_they_only_touch() {
        let a = Quad::new(DVec2::ZERO, 0.0, 1.0, 0.5);
        assert!(a.overlaps(&Quad::new(DVec2::new(1.5, 0.0), 0.0, 1.0, 0.5)));
        assert!(!a.overlaps(&Quad::new(DVec2::new(2.0, 0.0), 0.0, 1.0, 0.5)));
        assert!(!a.overlaps(&Quad::new(DVec2::new(2.5, 0.0), 0.0, 1.0, 0.5)));
        // A box turned a quarter turn reaches 1 either way along y.
        assert!(a.overlaps(&Quad::new(DVec2::new(0.0, 1.4), FRAC_PI_2, 1.0, 0.5)));
        assert!(!a.overlaps(&Quad::new(DVec2::new(0.0, 1.6), FRAC_PI_2, 1.0, 0.5)));
        // A square turned 45 degrees whose circle reaches the box's but which does not touch it:
        // only its own axis tells.
        let diamond = Quad::new(DVec2::new(1.5, 0.8), PI / 4.0, 0.5, 0.5);
        assert!(!a.overlaps(&diamond));
        assert!(!diamond.overlaps(&a));
        assert!(a.overlaps(&Quad::new(DVec2::new(1.4, 0.7), PI / 4.0, 0.5, 0.5)));
        // A gap added to a box makes the boxes that stand that near overlap.
        assert!(a.grown(0.1).overlaps(&Quad::new(DVec2::new(2.05, 0.0), 0.0, 1.0, 0.5)));
    }

    #[test]
    fn a_columns_label_hangs_off_each_of_its_corners_at_the_offset() {
        let (offset, height, width) = (0.05, 0.25, 2.0);
        let corners = rectangle(0.15, 0.30);
        let start = |toward: DVec2| column_label_start_toward(&corners, toward, offset, height, width);
        // The upper right is the label's own place, and the width does not move it.
        near_point(start(COLUMN_DIRECTIONS[0]), (0.20, 0.35));
        near_point(column_label_start(&corners, offset, height), (0.20, 0.35));
        // Below the corner the text hangs by its ascender, to the left it ends at the offset.
        near_point(start(COLUMN_DIRECTIONS[1]), (0.20, -0.5475));
        near_point(start(COLUMN_DIRECTIONS[2]), (-0.20 - width, 0.35));
        near_point(start(COLUMN_DIRECTIONS[3]), (-0.20 - width, -0.5475));
    }

    /// Whether the ink of a label `width` long starting at `start` shares no point with the
    /// convex outline `corners`.
    fn ink_is_clear_with(corners: &[DVec2; 4], start: DVec2, height: f64, width: f64) -> bool {
        let low = start - DVec2::new(0.0, LABEL_DESCENT_HEIGHTS * height);
        let ink = [
            low,
            low + DVec2::new(width, 0.0),
            low + DVec2::new(width, 1.244 * height),
            low + DVec2::new(0.0, 1.244 * height),
        ];
        let mut axes = vec![DVec2::X, DVec2::Y];
        for index in 0..4 {
            let edge = corners[(index + 1) % 4] - corners[index];
            axes.push(DVec2::new(-edge.y, edge.x).normalize());
        }
        axes.iter().any(|axis| {
            let span = |points: &[DVec2]| {
                points
                    .iter()
                    .map(|point| point.dot(*axis))
                    .fold((f64::MAX, f64::MIN), |(low, high), value| {
                        (low.min(value), high.max(value))
                    })
            };
            let (column_low, column_high) = span(corners);
            let (ink_low, ink_high) = span(&ink);
            ink_low > column_high || ink_high < column_low
        })
    }

    #[test]
    fn a_label_at_any_corner_is_clear_of_its_column_at_every_section_and_turn() {
        let (offset, height) = (0.05, 0.25);
        let width = text_width_heights("C1 (300X600)") * height;
        for (half_x, half_y) in [(0.10, 0.10), (0.15, 0.30), (0.30, 0.15), (0.50, 0.125)] {
            for degrees in (0..360).step_by(5) {
                let turn = (degrees as f64).to_radians();
                let (sin, cos) = turn.sin_cos();
                let mut corners = rectangle(half_x, half_y);
                for corner in &mut corners {
                    *corner = DVec2::new(
                        corner.x * cos - corner.y * sin + 3.0,
                        corner.x * sin + corner.y * cos - 2.0,
                    );
                }
                for toward in COLUMN_DIRECTIONS {
                    let start = column_label_start_toward(&corners, toward, offset, height, width);
                    assert!(
                        ink_is_clear_with(&corners, start, height, width),
                        "{half_x}x{half_y} at {degrees}, toward {toward}"
                    );
                }
            }
        }
    }

    #[test]
    fn of_two_corners_that_tie_the_one_toward_the_directions_y_is_taken() {
        let diamond = [
            DVec2::new(1.0, 0.0),
            DVec2::new(0.0, 1.0),
            DVec2::new(-1.0, 0.0),
            DVec2::new(0.0, -1.0),
        ];
        for shift in 0..4 {
            let mut turned = diamond;
            turned.rotate_left(shift);
            near_point(column_label_corner_toward(&turned, COLUMN_DIRECTIONS[0]), (0.0, 1.0));
            near_point(column_label_corner_toward(&turned, COLUMN_DIRECTIONS[1]), (0.0, -1.0));
            near_point(column_label_corner_toward(&turned, COLUMN_DIRECTIONS[2]), (0.0, 1.0));
            near_point(column_label_corner_toward(&turned, COLUMN_DIRECTIONS[3]), (0.0, -1.0));
        }
    }

    #[test]
    fn a_column_label_takes_the_first_of_its_corners_that_is_clear_and_the_upper_right_if_none_is() {
        let (offset, height, width) = (0.05, 0.25, 2.14);
        let corners = rectangle(0.15, 0.30);
        let start = |toward: DVec2| column_label_start_toward(&corners, toward, offset, height, width);
        let ink = |toward: DVec2| ink_box(start(toward), 0.0, height, width, false);
        let place = |keepouts: &Keepouts| column_label_place(&corners, offset, height, width, keepouts);
        let blocking = |corners: &[usize]| Keepouts {
            labels: corners.iter().map(|corner| ink(COLUMN_DIRECTIONS[*corner])).collect(),
            outlines: Vec::new(),
        };
        // Nothing in the way: the upper right.
        near_point(place(&Keepouts::default()), (0.20, 0.35));
        // Each corner that is taken passes the label to the next: lower right, upper left, lower
        // left.
        near_point(place(&blocking(&[0])), (0.20, -0.5475));
        near_point(place(&blocking(&[0, 1])), (-0.20 - width, 0.35));
        near_point(place(&blocking(&[0, 1, 2])), (-0.20 - width, -0.5475));
        // A corner further on that is the only one taken changes nothing.
        near_point(place(&blocking(&[1, 2, 3])), (0.20, 0.35));
        // None free: the upper right.
        near_point(place(&blocking(&[0, 1, 2, 3])), (0.20, 0.35));
    }

    #[test]
    fn a_beams_outline_pushes_a_column_label_only_when_it_comes_within_the_gap_of_it() {
        let (offset, height, width) = (0.05, 0.25, 2.14);
        let corners = rectangle(0.15, 0.30);
        let place = |half_width: f64| {
            let keepouts = Keepouts {
                labels: Vec::new(),
                outlines: stretches(&[DVec2::new(0.0, 0.0), DVec2::new(8.0, 0.0)], false, half_width),
            };
            column_label_place(&corners, offset, height, width, &keepouts)
        };
        // The label's ink starts 0.293 above the beam's centreline and a tenth of the text height
        // (0.025) is kept: a beam up to 0.268 either side of it leaves the label where it is.
        near_point(place(0.125), (0.20, 0.35));
        near_point(place(0.268), (0.20, 0.35));
        // Wider, it is under the label, and the beam ends at the column: the lower right is
        // under the beam too, so the label goes to the upper left.
        near_point(place(0.30), (-0.20 - width, 0.35));
    }

    #[test]
    fn a_column_is_planned_at_its_lower_right_when_a_beam_runs_over_its_upper_right_label() {
        let (mut doc, handle, record, key) = column_drawing();
        // A 25 cm beam along y = 0.45: its edge is 0.325 up, clear of the column's top at 0.30
        // and under the label's ink (0.293 up).
        beam(
            &mut doc,
            &[[0.0, 0.45], [8.0, 0.45]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let (_, _, beam_key) = first_object(&doc, is_beam);
        with_catalogue(&mut doc, true, &[key, beam_key]);
        let planned = plan_on(&doc, handle, &record).unwrap().expect("a plan");
        let spec = &planned.add[0];
        near(spec.anchor.x, 0.20);
        near(spec.anchor.y, -0.5475);
        // A beam that is clear leaves it at the upper right.
        let (mut clear, handle, record, key) = column_drawing();
        beam(
            &mut clear,
            &[[0.0, 5.0], [8.0, 5.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let (_, _, beam_key) = first_object(&clear, is_beam);
        with_catalogue(&mut clear, true, &[key, beam_key]);
        let planned = plan_on(&clear, handle, &record).unwrap().expect("a plan");
        near(planned.add[0].anchor.x, 0.20);
        near(planned.add[0].anchor.y, 0.35);
    }

    /// A rotated dimension of `layer` along y = 0.45 over the x range 0.3 to 1.3 (extension lines
    /// from y = 0, text in the middle), tagged with `owner` under STRAXISDIM's application when
    /// `tagged`.
    fn add_dimension(doc: &mut CadDocument, layer: &str, tagged: bool, owner: Handle) {
        use codec::entities::{Dimension, DimensionLinear};
        use codec::xdata::{ExtendedDataRecord, XDataValue};
        let mut dimension = DimensionLinear::new(Vector3::new(0.3, 0.0, 0.0), Vector3::new(1.3, 0.0, 0.0));
        dimension.definition_point = Vector3::new(0.3, 0.45, 0.0);
        dimension.base.text_middle_point = Vector3::new(0.8, 0.45, 0.0);
        dimension.base.text = "1000".to_owned();
        dimension.base.common.layer = layer.to_owned();
        if tagged {
            let mut record = ExtendedDataRecord::new(axis_dim::APP);
            record.add_value(XDataValue::String(format!("{:X}", owner.value())));
            dimension.base.common.extended_data.add_record(record);
        }
        doc.add_entity(EntityType::Dimension(Dimension::Linear(dimension)))
            .expect("the dimension is added");
    }

    #[test]
    fn an_axis_dimension_in_the_drawing_is_occupied_for_a_column_label_and_another_is_not() {
        // The dimension's extension lines (x = 0.3 and 1.3) and text (0.8, 0.45) cross the upper
        // right label box (x 0.2 to 2.34, y 0.29 to 0.60) of the column at the origin: the label
        // goes to the lower right. One of another layer, or one of no column, is not in the way.
        let plan_of = |layer: &str, tagged: bool| {
            let (mut doc, handle, record, key) = column_drawing();
            add_dimension(&mut doc, layer, tagged, handle);
            with_catalogue(&mut doc, true, &[key]);
            plan_on(&doc, handle, &record).unwrap().expect("a plan").add[0].anchor
        };
        let blocked = plan_of(axis_dim::LAYER, true);
        near(blocked.x, 0.20);
        near(blocked.y, -0.5475);
        let elsewhere = plan_of("0", true);
        near(elsewhere.y, 0.35);
        let untagged = plan_of(axis_dim::LAYER, false);
        near(untagged.y, 0.35);
    }

    #[test]
    fn plan_all_labels_the_beams_by_the_switch_and_only_the_columns_and_walls_that_have_one() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        wall(
            &mut doc,
            &[[0.0, 8.0], [6.0, 8.0]],
            25.0,
            ColumnState::Continuous,
        );
        beam(
            &mut doc,
            &[[0.0, 4.0], [3.0, 4.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let (column_handle, column_record, column_key) = first_object(&doc, is_column);
        let (wall_handle, wall_record, wall_key) = first_object(&doc, is_wall);
        let (beam_handle, _, beam_key) = first_object(&doc, is_beam);
        with_catalogue(&mut doc, true, &[column_key, wall_key, beam_key]);
        // The labels on draw the beam's and nothing of the column's or the wall's.
        let plans = plan_all(&doc).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].0, beam_handle);
        assert_eq!(plans[0].1.add.len(), 1);
        // A column and a wall that have a label keep it.
        let spec = plan_on(&doc, column_handle, &column_record)
            .unwrap()
            .expect("a plan")
            .add[0]
            .clone();
        write_label(&mut doc, column_handle, PieceKind::ColumnMark, &spec);
        let spec = plan_on(&doc, wall_handle, &wall_record)
            .unwrap()
            .expect("a plan")
            .add[0]
            .clone();
        write_label(&mut doc, wall_handle, PieceKind::WallMark, &spec);
        // Nothing moved: the labelled column and wall are current, only the beam is planned.
        let plans = plan_all(&doc).unwrap();
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].0, beam_handle);
        // With the beams' labels off nothing is planned either, and no label is erased.
        with_catalogue(&mut doc, false, &[column_key, wall_key, beam_key]);
        assert!(plan_all(&doc).unwrap().is_empty());
        assert!(plan_erase(&doc).is_empty());
    }

    #[test]
    fn plan_all_plans_the_beams_and_walls_first_so_a_column_sees_their_labels() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        // A short beam: its label, in the middle of it above it, is planned over where the
        // column's would be, and is not in the drawing yet.
        beam(
            &mut doc,
            &[[0.0, 0.0], [3.0, 0.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let (column_handle, column_record, column_key) = first_object(&doc, is_column);
        let (beam_handle, _, beam_key) = first_object(&doc, is_beam);
        with_catalogue(&mut doc, true, &[column_key, beam_key]);
        // The column is labelled already, at its upper right.
        let spec = plan_on(&doc, column_handle, &column_record)
            .unwrap()
            .expect("a plan")
            .add[0]
            .clone();
        let column_label = write_label(&mut doc, column_handle, PieceKind::ColumnMark, &spec);
        let plans = plan_all(&doc).unwrap();
        let of = |handle: Handle| {
            plans
                .iter()
                .find(|(planned, _)| *planned == handle)
                .map(|(_, plan)| plan)
                .expect("a plan")
        };
        let beams = &of(beam_handle).add[0];
        near(beams.anchor.x, 1.5);
        near(beams.anchor.y, 0.375);
        // The upper right is under that label: the lower right.
        let (replaced, columns) = &of(column_handle).replace[0];
        assert_eq!(*replaced, column_label);
        near(columns.anchor.x, 0.20);
        near(columns.anchor.y, -0.5475);
        // Planned in the drawing's order, the column first.
        let order: Vec<Handle> = plans.iter().map(|(handle, _)| *handle).collect();
        assert_eq!(order, [column_handle, beam_handle]);
        // With the labels off nothing is placed.
        with_catalogue(&mut doc, false, &[column_key, beam_key]);
        assert!(plan_all(&doc).unwrap().is_empty());
    }
}
