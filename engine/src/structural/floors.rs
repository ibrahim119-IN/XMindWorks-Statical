//! The floors table (SD1 step 1): the floors of a building, drawn side by side in one
//! drawing, with the level each floor stands at and the part of the plan it covers.
//!
//! Drafting data, not design: no ACI 318-25 clause applies. A floor's numbers are what the
//! engineer states, and nothing here derives a level from them.
//!
//! The table is stored in the drawing as the XRecord `TYREX_FLOORS` in the Model layout's
//! extension dictionary, beside `TYREX_STRUCTURAL_STYLE` and `TYREX_STRUCTURAL_MARKS`
//! (a sibling record, because each writer keeps only its own codes). The record holds
//!
//! - code 70, Int16: the format version, [`FLOORS_VERSION`];
//! - code 40, Double, only when set: the project's founding level in metres (the top of the
//!   footings, T.O.F, where the lowest floor's columns start; one for the whole project);
//! - code 41, Double, only when set: the neck's top in metres, the level where the columns of a
//!   stack on a footing start above their necks (the engineer, 2026-11-19: the neck is the part
//!   of the lowest column below this level, its bars rise from the footing and end as dowels);
//!   a record without it reads as not set, and a neck then ends where the lowest floor starts
//!   (its level less its height);
//! - code 2, String, only when set: the foundations plan (the footings sheet), JSON
//!   `{"base":[x,y],"min":[x,y],"max":[x,y]}` ([`Sheet`]): where the footings and the tie beams of the
//!   project are drawn, apart from every floor's plan; its `base` is the same point of the axes as each
//!   floor's `base`; a record without it reads as not set;
//! - code 1, String, one per floor: JSON `{"name":"GF","level":0.0,"height":3.5,
//!   "base":[x,y],"min":[x,y],"max":[x,y]}` ([`Floor`]), and, only when the floor has an
//!   axes-and-columns sheet, a last member `"sheet":{"base":[x,y],"min":[x,y],"max":[x,y]}`
//!   ([`Sheet`]); a floor without one is stored exactly as before, so an older build refuses a
//!   record with a sheet (the unknown member) rather than guess.
//!
//! A floor's `level` is the level of the top of its slab in metres (signed), its `height`
//! the metres from the level of the floor below to its own (so the floor spans
//! `level - height` to `level`). `base` is the point of the plan every position on that
//! floor is measured from (columns stack by position relative to it), and `min`/`max` are
//! the two corners of the axis-aligned rectangle the plan lies in. The base point and the
//! boundary are in drawing units, as the engineer picks them; levels and heights are
//! metres. A floor's optional sheet is its axes-and-columns sheet: the same axes and columns
//! drawn apart, each column with its mark; its `base` is the same point of the axes as the plan's
//! `base`. Sheets of different floors may be one rectangle or overlap each other (one sheet often
//! serves several floors), but a sheet never overlaps the plan box of any floor. A build that does
//! not know a code refuses the record rather than guess.
//!
//! Everything is a pure function of the drawing or of a [`Floors`] value, so the AutoCAD
//! session and the connection model ([`super::connect`]) share one set of rules.

use codec::objects::{XRecordEntry, XRecordValue};
use codec::CadDocument;
use serde::{Deserialize, Serialize};

use super::plan_layers::stored_version;
use super::style::settings_owner;

/// The name of the floors XRecord.
pub const FLOORS_RECORD: &str = "TYREX_FLOORS";
/// The record format this build writes and reads.
pub const FLOORS_VERSION: i16 = 1;
/// The tallest floor, in metres: the bound the schedule's floor height has
/// ([`super::schedule::parse_floor_height`]).
pub const MAX_HEIGHT_M: f64 = 20.0;
/// The largest level either side of zero, in metres: a typing slip, not a building.
pub const MAX_LEVEL_M: f64 = 1000.0;
/// The longest floor name, in characters.
pub const MAX_NAME_CHARS: usize = 24;
/// Two boundaries overlap when their common part is wider than this in both directions
/// (drawing units); boundaries that only share an edge do not overlap.
const OVERLAP_EPSILON: f64 = 1.0e-6;

/// One floor of the table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Floor {
    /// The floor's name (`GF`, `1F`, `Roof`); unique in the table, not case sensitive.
    pub name: String,
    /// The level of the top of the floor's slab, metres, signed.
    pub level: f64,
    /// Metres from the level of the floor below to this level; more than 0.
    pub height: f64,
    /// The base point of the plan, drawing units.
    pub base: [f64; 2],
    /// The lower-left corner of the boundary rectangle, drawing units.
    pub min: [f64; 2],
    /// The upper-right corner of the boundary rectangle, drawing units.
    pub max: [f64; 2],
    /// The floor's axes-and-columns sheet: the same axes and columns drawn apart with each column's mark. Its base
    /// point is the same point of the axes as the plan's `base`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet: Option<Sheet>,
}

/// The axes-and-columns sheet of a floor: where it is drawn, as a base point and a rectangle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Sheet {
    /// The base point of the sheet, drawing units: the same point of the axes as the plan's `base`.
    pub base: [f64; 2],
    /// The lower-left corner of the sheet's rectangle, drawing units.
    pub min: [f64; 2],
    /// The upper-right corner of the sheet's rectangle, drawing units.
    pub max: [f64; 2],
}

fn order_corners(min: &mut [f64; 2], max: &mut [f64; 2]) {
    for axis in 0..2 {
        if min[axis] > max[axis] {
            std::mem::swap(&mut min[axis], &mut max[axis]);
        }
    }
}

impl Floor {
    /// The floor with its two boundary corners, and its sheet's, put in order (lower-left first): the
    /// engineer may pick them in any order.
    pub fn with_ordered_corners(mut self) -> Self {
        order_corners(&mut self.min, &mut self.max);
        if let Some(sheet) = &mut self.sheet {
            order_corners(&mut sheet.min, &mut sheet.max);
        }
        self
    }
}

/// The name the foundations plan goes by wherever plans are listed by name (the Floors window shows it so).
pub const FOUNDATIONS_NAME: &str = "Foundations";

/// The floors table of a drawing: the founding level and the floors, in the order they
/// were added.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Floors {
    /// The project's founding level in metres; `None` until the engineer states it.
    #[serde(default)]
    pub founding: Option<f64>,
    /// The neck's top in metres: the level where the columns of a stack on a footing start above their necks; `None`
    /// when not set, and then a neck ends where the lowest column's own floor starts, its level less its height
    /// ([`super::col_detail::neck_of`]).
    #[serde(default)]
    pub neck_top: Option<f64>,
    /// The foundations plan: the sheet the footings and their tie beams are drawn on, apart from every floor's
    /// plan (the engineer, 2026-11-20). Its `base` is the same point of the axes as each floor's `base`, so a
    /// footing drawn there carries the columns of the lowest floor that stand over it by position relative to
    /// the two base points. `None` when the drawing has none: footings then stand in the lowest floor's own plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub foundation: Option<Sheet>,
    #[serde(default)]
    pub floors: Vec<Floor>,
}

/// A validated table in the shape the record stores it: the XRecord's code 70 (`version`), code 40
/// (`founding`, when set), code 41 (`neck_top`, when set), code 2 (`foundation`, the foundations plan as its JSON
/// string, when set) and one code 1 JSON string per floor, in order.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredText {
    pub version: i16,
    pub founding: Option<f64>,
    pub neck_top: Option<f64>,
    pub foundation: Option<String>,
    pub floors: Vec<String>,
}

/// A floor in metres, as the connection model reads it: the drawing-unit numbers scaled by
/// the drawing's metres per unit.
#[derive(Debug, Clone, PartialEq)]
pub struct PlacedFloor {
    pub name: String,
    pub level: f64,
    pub height: f64,
    pub base: [f64; 2],
    pub min: [f64; 2],
    pub max: [f64; 2],
}

impl PlacedFloor {
    /// Whether `point` (metres) is inside the boundary rectangle or on its edge.
    pub fn contains(&self, point: [f64; 2]) -> bool {
        (0..2).all(|axis| point[axis] >= self.min[axis] && point[axis] <= self.max[axis])
    }

    /// The level of the underside of the floor, metres: `level - height`.
    pub fn bottom(&self) -> f64 {
        self.level - self.height
    }
}

fn finite_pair(value: [f64; 2]) -> bool {
    value.iter().all(|number| number.is_finite())
}

impl Floors {
    /// The index of the floor called `name` (not case sensitive).
    pub fn find(&self, name: &str) -> Option<usize> {
        self.floors
            .iter()
            .position(|floor| floor.name.trim().eq_ignore_ascii_case(name.trim()))
    }

    /// Adds the foundations plan to the floors as one more plan under every floor, named [`FOUNDATIONS_NAME`], for a
    /// reader that serves plans by name: a tie-beam schedule serves the foundations plan as a beam schedule serves
    /// its floors. Returns its index; nothing is added, and `None` is returned, when the drawing has no foundations
    /// plan or a floor already goes by that name. Never written back to the drawing.
    pub fn add_foundation_plan(&mut self) -> Option<usize> {
        let sheet = self.foundation.clone()?;
        if self.find(FOUNDATIONS_NAME).is_some() {
            return None;
        }
        let under = self.floors.iter().map(|floor| floor.level - floor.height).fold(f64::INFINITY, f64::min);
        let level = self.founding.map_or(under, |founding| founding.min(under));
        self.floors.push(Floor {
            name: FOUNDATIONS_NAME.to_owned(),
            level: if level.is_finite() { level } else { 0.0 },
            height: 1.0,
            base: sheet.base,
            min: sheet.min,
            max: sheet.max,
            sheet: None,
        });
        Some(self.floors.len() - 1)
    }

    /// The floors' indices from the lowest level up (equal levels keep table order).
    pub fn ordered(&self) -> Vec<usize> {
        let mut order: Vec<usize> = (0..self.floors.len()).collect();
        order.sort_by(|a, b| self.floors[*a].level.total_cmp(&self.floors[*b].level));
        order
    }

    /// The floors in metres, from the lowest level up, for a drawing that has
    /// `metres_per_unit` metres in one drawing unit.
    pub fn placed(&self, metres_per_unit: f64) -> Vec<PlacedFloor> {
        let scale = |point: [f64; 2]| [point[0] * metres_per_unit, point[1] * metres_per_unit];
        self.ordered()
            .into_iter()
            .map(|index| {
                let floor = &self.floors[index];
                PlacedFloor {
                    name: floor.name.trim().to_owned(),
                    level: floor.level,
                    height: floor.height,
                    base: scale(floor.base),
                    min: scale(floor.min),
                    max: scale(floor.max),
                }
            })
            .collect()
    }

    /// The foundations plan in metres (its base point and its two corners), for a drawing that has
    /// `metres_per_unit` metres in one drawing unit; `None` when the table has none.
    pub fn placed_foundation(&self, metres_per_unit: f64) -> Option<Sheet> {
        let scale = |point: [f64; 2]| [point[0] * metres_per_unit, point[1] * metres_per_unit];
        self.foundation.as_ref().map(|sheet| Sheet {
            base: scale(sheet.base),
            min: scale(sheet.min),
            max: scale(sheet.max),
        })
    }

    /// Every reason the table cannot be kept as it is: empty or repeated names, a height
    /// that is not more than 0, a boundary with no area, boundaries that overlap, numbers
    /// that are not numbers. Empty when the table is good.
    pub fn validate(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        if let Some(founding) = self.founding {
            if !founding.is_finite() || founding.abs() > MAX_LEVEL_M {
                reasons.push(format!(
                    "The founding level must be a level within {MAX_LEVEL_M} m of zero."
                ));
            }
        }
        if let Some(neck_top) = self.neck_top {
            if !neck_top.is_finite() || neck_top.abs() > MAX_LEVEL_M {
                reasons.push(format!(
                    "The neck's top must be a level within {MAX_LEVEL_M} m of zero."
                ));
            } else if let Some(founding) = self.founding.filter(|founding| founding.is_finite()) {
                if neck_top < founding {
                    reasons.push(format!(
                        "The neck's top must not be below the founding level ({founding} m)."
                    ));
                }
            }
        }
        if let Some(sheet) = &self.foundation {
            if !(finite_pair(sheet.base) && finite_pair(sheet.min) && finite_pair(sheet.max)) {
                reasons.push("The foundations plan: a point is not a number.".to_owned());
            } else if !(sheet.max[0] - sheet.min[0] > OVERLAP_EPSILON
                && sheet.max[1] - sheet.min[1] > OVERLAP_EPSILON)
            {
                reasons.push("The foundations plan: the boundary has no area.".to_owned());
            } else {
                // The footings are drawn apart: their sheet never lies over the plan box of a floor.
                for floor in &self.floors {
                    if overlap((sheet.min, sheet.max), (floor.min, floor.max)) {
                        reasons.push(format!(
                            "The foundations plan overlaps the plan of {}.",
                            floor.name.trim()
                        ));
                    }
                }
            }
        }
        for (index, floor) in self.floors.iter().enumerate() {
            let name = floor.name.trim();
            let label = if name.is_empty() {
                format!("Floor {}", index + 1)
            } else {
                name.to_owned()
            };
            if name.is_empty() {
                reasons.push(format!("{label}: the name is empty."));
            } else if name.chars().count() > MAX_NAME_CHARS || name.chars().any(char::is_control) {
                reasons.push(format!(
                    "{label}: the name must be at most {MAX_NAME_CHARS} characters, with no control characters."
                ));
            }
            if self.floors[..index]
                .iter()
                .any(|other| !name.is_empty() && other.name.trim().eq_ignore_ascii_case(name))
            {
                reasons.push(format!(
                    "{label}: the name is used by another floor (names are not case sensitive)."
                ));
            }
            if !floor.level.is_finite() || floor.level.abs() > MAX_LEVEL_M {
                reasons.push(format!(
                    "{label}: the level must be a level within {MAX_LEVEL_M} m of zero."
                ));
            }
            if !(floor.height.is_finite() && floor.height > 0.0 && floor.height <= MAX_HEIGHT_M) {
                reasons.push(format!(
                    "{label}: the height must be more than 0 and at most {MAX_HEIGHT_M} m."
                ));
            }
            if !(finite_pair(floor.base) && finite_pair(floor.min) && finite_pair(floor.max)) {
                reasons.push(format!("{label}: a point is not a number."));
            } else if !(floor.max[0] - floor.min[0] > OVERLAP_EPSILON
                && floor.max[1] - floor.min[1] > OVERLAP_EPSILON)
            {
                reasons.push(format!("{label}: the boundary has no area."));
            }
            if let Some(sheet) = &floor.sheet {
                if !(finite_pair(sheet.base) && finite_pair(sheet.min) && finite_pair(sheet.max)) {
                    reasons.push(format!("{label}: a point of the columns sheet is not a number."));
                } else if !(sheet.max[0] - sheet.min[0] > OVERLAP_EPSILON
                    && sheet.max[1] - sheet.min[1] > OVERLAP_EPSILON)
                {
                    reasons.push(format!("{label}: the columns sheet has no area."));
                }
            }
        }
        for (index, first) in self.floors.iter().enumerate() {
            for second in &self.floors[index + 1..] {
                if overlap((first.min, first.max), (second.min, second.max)) {
                    reasons.push(format!(
                        "{} and {}: the boundaries overlap.",
                        first.name.trim(),
                        second.name.trim()
                    ));
                }
            }
        }
        // A sheet never lies over a plan box, its own floor's or another's; sheets may share ground.
        for (index, floor) in self.floors.iter().enumerate() {
            let Some(sheet) = &floor.sheet else {
                continue;
            };
            for (other_index, other) in self.floors.iter().enumerate() {
                if overlap((sheet.min, sheet.max), (other.min, other.max)) {
                    reasons.push(if other_index == index {
                        format!("{}: the columns sheet overlaps its own plan.", floor.name.trim())
                    } else {
                        format!(
                            "{}: the columns sheet overlaps the plan of {}.",
                            floor.name.trim(),
                            other.name.trim()
                        )
                    });
                }
            }
        }
        reasons
    }

    /// The table as the record keeps it, for a writer that has no XRecord API of its own
    /// (the AutoCAD plugin): names trimmed, boundary corners put in order, then validated.
    /// `Err` holds every reason the table is refused.
    pub fn stored_text(&self) -> Result<StoredText, Vec<String>> {
        let table = Self {
            founding: self.founding,
            neck_top: self.neck_top,
            foundation: self.foundation.clone().map(|mut sheet| {
                order_corners(&mut sheet.min, &mut sheet.max);
                sheet
            }),
            floors: self
                .floors
                .iter()
                .cloned()
                .map(|mut floor| {
                    floor.name = floor.name.trim().to_owned();
                    floor.with_ordered_corners()
                })
                .collect(),
        };
        let reasons = table.validate();
        if !reasons.is_empty() {
            return Err(reasons);
        }
        let floors = table
            .floors
            .iter()
            .map(|floor| serde_json::to_string(floor).map_err(|error| vec![error.to_string()]))
            .collect::<Result<Vec<_>, _>>()?;
        let foundation = table
            .foundation
            .as_ref()
            .map(serde_json::to_string)
            .transpose()
            .map_err(|error| vec![error.to_string()])?;
        Ok(StoredText {
            version: FLOORS_VERSION,
            founding: table.founding,
            neck_top: table.neck_top,
            foundation,
            floors,
        })
    }

    /// The record's entries as they are stored: the version, the founding level and the neck's top when they are
    /// set, then one JSON string per floor. Refuses a table that does not validate.
    fn stored(&self) -> Result<Vec<XRecordEntry>, String> {
        let reasons = self.validate();
        if !reasons.is_empty() {
            return Err(reasons.join(" "));
        }
        let mut entries = vec![XRecordEntry::int16(70, FLOORS_VERSION)];
        if let Some(founding) = self.founding {
            entries.push(XRecordEntry::double(40, founding));
        }
        if let Some(neck_top) = self.neck_top {
            entries.push(XRecordEntry::double(41, neck_top));
        }
        if let Some(sheet) = &self.foundation {
            entries.push(XRecordEntry::string(
                2,
                serde_json::to_string(sheet).map_err(|error| error.to_string())?,
            ));
        }
        for floor in &self.floors {
            let mut floor = floor.clone();
            floor.name = floor.name.trim().to_owned();
            entries.push(XRecordEntry::string(
                1,
                serde_json::to_string(&floor).map_err(|error| error.to_string())?,
            ));
        }
        Ok(entries)
    }

    /// Reads the record's entries back, refusing what this build cannot take as it is.
    fn from_stored(entries: &[XRecordEntry]) -> Result<Self, String> {
        stored_version(entries, FLOORS_VERSION)?;
        let mut floors = Self::default();
        for entry in entries {
            match (entry.code, &entry.value) {
                (70, XRecordValue::Int16(_)) => {}
                (40, XRecordValue::Double(value)) => floors.founding = Some(*value),
                (41, XRecordValue::Double(value)) => floors.neck_top = Some(*value),
                (2, XRecordValue::String(text)) => {
                    let sheet: Sheet = serde_json::from_str(text)
                        .map_err(|error| format!("the foundations plan is unreadable ({error})"))?;
                    floors.foundation = Some(sheet);
                }
                (1, XRecordValue::String(text)) => {
                    let floor: Floor = serde_json::from_str(text)
                        .map_err(|error| format!("a floor is unreadable ({error})"))?;
                    floors.floors.push(floor);
                }
                (code, value) => {
                    return Err(format!(
                        "it holds an unexpected value (code {code}: {value:?})"
                    ))
                }
            }
        }
        let reasons = floors.validate();
        if !reasons.is_empty() {
            return Err(reasons.join(" "));
        }
        Ok(floors)
    }
}

/// Whether the two rectangles, each as its (lower-left, upper-right) corners, share more than an edge.
fn overlap(first: ([f64; 2], [f64; 2]), second: ([f64; 2], [f64; 2])) -> bool {
    (0..2).all(|axis| {
        first.1[axis].min(second.1[axis]) - first.0[axis].max(second.0[axis]) > OVERLAP_EPSILON
    })
}

/// Reads the drawing's floors table: `None` when it has none, an error naming what is
/// wrong when the record cannot be taken as it is.
pub fn read(doc: &CadDocument) -> Result<Option<Floors>, String> {
    let Some(owner) = settings_owner(doc) else {
        return Ok(None);
    };
    let Some(record) = doc.xrecord(owner, FLOORS_RECORD) else {
        return Ok(None);
    };
    Floors::from_stored(&record.entries)
        .map(Some)
        .map_err(|reason| {
            format!("The floors table stored in this drawing cannot be read: {reason}.")
        })
}

/// Whether the drawing can hold the table: it has the Model layout whose extension
/// dictionary stores the record.
pub fn can_store(doc: &CadDocument) -> bool {
    settings_owner(doc).is_some()
}

/// Writes `floors` as the drawing's table, replacing the whole record (its name is ours
/// alone). The caller records the undo step around it.
pub fn write(doc: &mut CadDocument, floors: &Floors) -> Result<(), String> {
    let owner = settings_owner(doc).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    let entries = floors.stored()?;
    doc.ensure_xrecord(owner, FLOORS_RECORD);
    let record = doc
        .xrecord_mut(owner, FLOORS_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries = entries;
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::structural::model::test_support::metre_doc;
    use codec::DxfVersion;

    /// A floor `name` whose boundary runs from `x0 - 1` to `x1` metres along the plan.
    pub(crate) fn floor(name: &str, level: f64, height: f64, x0: f64, x1: f64) -> Floor {
        Floor {
            name: name.to_owned(),
            level,
            height,
            base: [x0, 0.0],
            min: [x0 - 1.0, -1.0],
            max: [x1, 12.0],
            sheet: None,
        }
    }

    fn two_floors() -> Floors {
        Floors {
            founding: Some(-2.5),
            neck_top: None,
            foundation: None,
            floors: vec![
                floor("GF", 0.0, 3.5, 0.0, 20.0),
                floor("1F", 3.2, 3.2, 30.0, 50.0),
            ],
        }
    }

    fn drawing() -> CadDocument {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        assert!(can_store(&doc), "the test drawing has a Model layout");
        doc
    }

    #[test]
    fn a_drawing_with_no_table_reads_as_none() {
        assert_eq!(read(&drawing()), Ok(None));
        assert_eq!(read(&metre_doc()), Ok(None));
    }

    #[test]
    fn the_table_and_the_founding_level_read_back_as_written() {
        let mut doc = drawing();
        let floors = two_floors();
        write(&mut doc, &floors).expect("the table is stored");
        assert_eq!(read(&doc), Ok(Some(floors.clone())));
        // Rewriting replaces the whole record: no entry is left from the first write.
        let single = Floors {
            founding: None,
            neck_top: None,
            foundation: None,
            floors: vec![floor("Roof", 7.0, 3.0, 0.0, 10.0)],
        };
        write(&mut doc, &single).expect("the table is stored again");
        assert_eq!(read(&doc), Ok(Some(single)));
        let owner = settings_owner(&doc).unwrap();
        let record = doc.xrecord(owner, FLOORS_RECORD).unwrap();
        assert_eq!(record.entries.len(), 2, "version and one floor, no founding");
    }

    #[test]
    fn the_record_is_one_version_one_founding_and_a_json_string_per_floor() {
        let entries = two_floors().stored().expect("a good table is stored");
        assert_eq!(entries.len(), 4);
        assert_eq!((entries[0].code, &entries[0].value), (70, &XRecordValue::Int16(1)));
        assert_eq!((entries[1].code, &entries[1].value), (40, &XRecordValue::Double(-2.5)));
        let XRecordValue::String(json) = &entries[2].value else {
            panic!("a floor is a string");
        };
        assert_eq!(entries[2].code, 1);
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(json).unwrap(),
            serde_json::json!({"name":"GF","level":0.0,"height":3.5,
                "base":[0.0,0.0],"min":[-1.0,-1.0],"max":[20.0,12.0]})
        );
    }

    #[test]
    fn the_table_survives_a_dxf_and_a_dwg_save() {
        let floors = two_floors();
        for ext in ["dxf", "dwg"] {
            let mut doc = drawing();
            write(&mut doc, &floors).expect("the table is stored");
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032)
                .expect("the drawing saves");
            let reloaded = crate::io::load_bytes(&format!("floors.{ext}"), bytes)
                .expect("the drawing reloads");
            assert_eq!(read(&reloaded), Ok(Some(floors.clone())), "{ext}");
        }
    }

    #[test]
    fn a_good_table_has_no_reason_and_floors_that_share_an_edge_do_not_overlap() {
        assert!(two_floors().validate().is_empty());
        let mut floors = two_floors();
        floors.floors[0].max[0] = 29.0;
        floors.floors[1].min[0] = 29.0;
        assert!(floors.validate().is_empty(), "{:?}", floors.validate());
    }

    #[test]
    fn names_must_be_there_and_unique_whatever_the_case() {
        let mut floors = two_floors();
        floors.floors[1].name = " gf ".to_owned();
        let reasons = floors.validate();
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        assert!(reasons[0].contains("used by another floor"), "{reasons:?}");
        floors.floors[1].name = "  ".to_owned();
        assert!(floors.validate().iter().any(|reason| reason.contains("name is empty")));
        floors.floors[1].name = "x".repeat(MAX_NAME_CHARS + 1);
        assert!(floors.validate().iter().any(|reason| reason.contains("at most")));
    }

    #[test]
    fn a_height_must_be_more_than_zero_and_at_most_twenty_metres() {
        for height in [0.0, -3.0, f64::NAN, 20.5] {
            let mut floors = two_floors();
            floors.floors[0].height = height;
            let reasons = floors.validate();
            assert_eq!(reasons.len(), 1, "{height}: {reasons:?}");
            assert!(reasons[0].starts_with("GF: the height"), "{reasons:?}");
        }
        let mut floors = two_floors();
        floors.floors[0].height = 20.0;
        assert!(floors.validate().is_empty());
    }

    #[test]
    fn boundaries_must_have_area_and_must_not_overlap() {
        let mut floors = two_floors();
        floors.floors[1].min[0] = 19.0;
        let reasons = floors.validate();
        assert_eq!(reasons, vec!["GF and 1F: the boundaries overlap.".to_owned()]);
        let mut floors = two_floors();
        floors.floors[0].max[1] = floors.floors[0].min[1];
        assert!(floors
            .validate()
            .iter()
            .any(|reason| reason == "GF: the boundary has no area."));
        let mut floors = two_floors();
        floors.floors[0].base[0] = f64::INFINITY;
        assert!(floors
            .validate()
            .iter()
            .any(|reason| reason == "GF: a point is not a number."));
    }

    #[test]
    fn the_foundations_plan_is_stored_read_back_and_kept_off_the_floor_plans() {
        let mut doc = drawing();
        let mut floors = two_floors();
        // Picked upper corner first: stored_text puts the corners in order.
        let sheet = Sheet { base: [0.0, 40.0], min: [20.0, 52.0], max: [-1.0, 39.0] };
        floors.foundation = Some(sheet.clone());
        let text = floors.stored_text().expect("a good table");
        let ordered = Sheet { base: [0.0, 40.0], min: [-1.0, 39.0], max: [20.0, 52.0] };
        assert_eq!(text.foundation.as_deref(), Some(serde_json::to_string(&ordered).unwrap().as_str()));
        floors.foundation = Some(ordered.clone());
        write(&mut doc, &floors).expect("the table is stored");
        assert_eq!(read(&doc), Ok(Some(floors.clone())));
        let owner = settings_owner(&doc).unwrap();
        let record = doc.xrecord(owner, FLOORS_RECORD).unwrap();
        assert_eq!(record.entries[2].code, 2, "version, founding, the foundations plan, then the floors");
        assert_eq!(floors.placed_foundation(0.01).unwrap().max, [0.2, 0.52]);
        // A table without one stores no code 2 and its JSON has no such member.
        assert_eq!(two_floors().stored_text().unwrap().foundation, None);
        let json: serde_json::Value = serde_json::to_value(&two_floors()).unwrap();
        assert!(json.get("foundation").is_none(), "{json}");
        // The sheet never lies over a floor's plan box, and it has an area.
        floors.foundation = Some(Sheet { base: [0.0, 0.0], min: [5.0, 5.0], max: [8.0, 8.0] });
        assert!(floors
            .validate()
            .iter()
            .any(|reason| reason == "The foundations plan overlaps the plan of GF."));
        floors.foundation = Some(Sheet { base: [0.0, 40.0], min: [5.0, 40.0], max: [5.0, 45.0] });
        assert!(floors
            .validate()
            .iter()
            .any(|reason| reason == "The foundations plan: the boundary has no area."));
    }

    #[test]
    fn the_neck_top_is_stored_read_back_and_absent_when_not_set() {
        let mut doc = drawing();
        let mut floors = two_floors();
        floors.neck_top = Some(-1.0);
        write(&mut doc, &floors).expect("the table is stored");
        assert_eq!(read(&doc), Ok(Some(floors.clone())));
        let owner = settings_owner(&doc).unwrap();
        let record = doc.xrecord(owner, FLOORS_RECORD).unwrap();
        assert_eq!(record.entries.len(), 5, "version, founding, neck top and two floors");
        assert_eq!((record.entries[2].code, &record.entries[2].value), (41, &XRecordValue::Double(-1.0)));
        // A record written without the neck's top (an older drawing) reads as not set.
        floors.neck_top = None;
        write(&mut doc, &floors).expect("the table is stored without the neck's top");
        assert_eq!(read(&doc).unwrap().unwrap().neck_top, None);
        let json: serde_json::Value = serde_json::to_value(&two_floors()).unwrap();
        assert!(json.get("neck_top").is_some(), "the JSON key is neck_top: {json}");
        let text = Floors { neck_top: Some(-1.0), ..two_floors() }.stored_text().expect("a good table");
        assert_eq!(text.neck_top, Some(-1.0));
    }

    #[test]
    fn the_neck_top_must_be_a_level_and_not_below_the_founding_level() {
        let mut floors = two_floors();
        floors.neck_top = Some(-2.5);
        assert!(floors.validate().is_empty(), "the founding level itself is allowed");
        floors.neck_top = Some(-3.0);
        let reasons = floors.validate();
        assert_eq!(reasons.len(), 1, "{reasons:?}");
        assert!(reasons[0].contains("not be below the founding level"), "{reasons:?}");
        floors.neck_top = Some(f64::NAN);
        assert_eq!(floors.validate().len(), 1);
        floors.neck_top = Some(2000.0);
        assert_eq!(floors.validate().len(), 1);
        floors.founding = None;
        floors.neck_top = Some(-3.0);
        assert!(floors.validate().is_empty(), "with no founding level there is nothing to be below");
        assert!(floors.stored().is_ok());
    }

    #[test]
    fn the_founding_level_must_be_a_number_and_a_level() {
        let mut floors = two_floors();
        floors.founding = Some(f64::NAN);
        assert_eq!(floors.validate().len(), 1);
        floors.founding = Some(-2000.0);
        assert_eq!(floors.validate().len(), 1);
        floors.founding = None;
        assert!(floors.validate().is_empty(), "no founding level is a table too");
    }

    #[test]
    fn writing_a_table_that_does_not_validate_leaves_the_record_as_it_was() {
        let mut doc = drawing();
        let good = two_floors();
        write(&mut doc, &good).expect("the table is stored");
        let mut bad = two_floors();
        bad.floors[0].height = 0.0;
        let error = write(&mut doc, &bad).expect_err("a zero height is refused");
        assert!(error.contains("the height must be more than 0"), "{error}");
        assert_eq!(read(&doc), Ok(Some(good)));
        // A drawing with no Model layout has nowhere to keep the table.
        let mut bare = metre_doc();
        let layouts: Vec<_> = bare
            .objects
            .iter()
            .filter_map(|(handle, object)| {
                matches!(object, codec::objects::ObjectType::Layout(_)).then_some(*handle)
            })
            .collect();
        for handle in layouts {
            bare.objects.remove(&handle);
        }
        assert!(!can_store(&bare));
        assert_eq!(
            write(&mut bare, &two_floors()),
            Err("No drawing settings owner.".to_owned())
        );
    }

    #[test]
    fn the_stored_text_is_what_the_record_holds_with_corners_in_order() {
        let mut table = two_floors();
        table.floors[0].name = "  GF ".to_owned();
        table.floors[0].min = [20.0, 12.0];
        table.floors[0].max = [-1.0, -1.0];
        let text = table.stored_text().expect("a good table");
        assert_eq!(text.version, 1);
        assert_eq!(text.founding, Some(-2.5));
        assert_eq!(text.floors.len(), 2);
        // The same strings the record would hold: write it and read the record's entries.
        let mut doc = drawing();
        write(&mut doc, &two_floors()).expect("stored");
        let owner = settings_owner(&doc).unwrap();
        let record = doc.xrecord(owner, FLOORS_RECORD).unwrap();
        let held: Vec<&str> = record
            .entries
            .iter()
            .filter_map(|entry| match &entry.value {
                XRecordValue::String(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(held, text.floors.iter().map(String::as_str).collect::<Vec<_>>());
        table.floors[1].height = 0.0;
        let reasons = table.stored_text().expect_err("a zero height is refused");
        assert!(reasons.iter().any(|reason| reason.contains("the height must be more than 0")), "{reasons:?}");
    }

    #[test]
    fn a_record_this_build_cannot_take_is_refused_and_not_guessed_at() {
        let with_entries = |entries: Vec<XRecordEntry>| {
            let mut doc = drawing();
            let owner = settings_owner(&doc).unwrap();
            doc.ensure_xrecord(owner, FLOORS_RECORD);
            doc.xrecord_mut(owner, FLOORS_RECORD).unwrap().entries = entries;
            read(&doc)
        };
        let version = XRecordEntry::int16(70, FLOORS_VERSION);
        let floor_json = serde_json::to_string(&floor("GF", 0.0, 3.5, 0.0, 10.0)).unwrap();
        let with_colour = floor_json.replace("\"height\":3.5", "\"height\":3.5,\"colour\":1");
        for (entries, wanted) in [
            (vec![], "no format version"),
            (vec![XRecordEntry::int16(70, 2)], "newer version"),
            (vec![XRecordEntry::int16(70, 0)], "not known"),
            // The version is read before any entry: a newer record's new field says it is newer.
            (
                vec![XRecordEntry::int16(70, 2), XRecordEntry::string(1, with_colour.clone())],
                "newer version",
            ),
            (
                vec![version.clone(), XRecordEntry::int16(71, 1)],
                "unexpected value (code 71",
            ),
            (
                vec![version.clone(), XRecordEntry::string(1, "{not json")],
                "unreadable",
            ),
            (
                vec![version.clone(), XRecordEntry::string(1, with_colour)],
                "unreadable",
            ),
            (
                vec![
                    version.clone(),
                    XRecordEntry::string(1, floor_json.clone()),
                    XRecordEntry::string(1, floor_json.clone()),
                ],
                "used by another floor",
            ),
        ] {
            let error = with_entries(entries).expect_err(wanted);
            assert!(
                error.starts_with("The floors table stored in this drawing cannot be read"),
                "{error}"
            );
            assert!(error.contains(wanted), "{wanted}: {error}");
        }
    }

    #[test]
    fn floors_are_placed_in_metres_from_the_lowest_level_up() {
        let mut floors = two_floors();
        floors.floors.reverse();
        let placed = floors.placed(0.001);
        assert_eq!(
            placed.iter().map(|floor| floor.name.as_str()).collect::<Vec<_>>(),
            ["GF", "1F"]
        );
        assert!((placed[1].base[0] - 0.03).abs() < 1.0e-12, "{:?}", placed[1].base);
        assert!((placed[0].bottom() - -3.5).abs() < 1.0e-12);
        assert!(placed[0].contains([0.0, 0.0]));
        assert!(!placed[0].contains([0.0, -0.002]), "outside the boundary");
        assert!(placed[0].contains([placed[0].max[0], 0.0]), "the edge is inside");
        assert_eq!(floors.find("1f"), Some(0));
        assert_eq!(floors.find("Roof"), None);
    }

    #[test]
    fn the_corners_may_be_picked_in_any_order() {
        let picked = Floor {
            name: "GF".to_owned(),
            level: 0.0,
            height: 3.0,
            base: [0.0, 0.0],
            min: [10.0, 8.0],
            max: [-2.0, -1.0],
            sheet: Some(Sheet { base: [50.0, 0.0], min: [70.0, 9.0], max: [40.0, -3.0] }),
        }
        .with_ordered_corners();
        assert_eq!((picked.min, picked.max), ([-2.0, -1.0], [10.0, 8.0]));
        let sheet = picked.sheet.expect("the sheet stays");
        assert_eq!((sheet.min, sheet.max, sheet.base), ([40.0, -3.0], [70.0, 9.0], [50.0, 0.0]));
    }

    /// `two_floors` with a sheet on GF: x 59 to 80 (clear of both plans), its base at x 60.
    fn with_sheet() -> Floors {
        let mut floors = two_floors();
        floors.floors[0].sheet = Some(Sheet { base: [60.0, 0.0], min: [59.0, -1.0], max: [80.0, 12.0] });
        floors
    }

    fn held_strings(doc: &CadDocument) -> Vec<String> {
        let owner = settings_owner(doc).unwrap();
        doc.xrecord(owner, FLOORS_RECORD)
            .unwrap()
            .entries
            .iter()
            .filter_map(|entry| match &entry.value {
                XRecordValue::String(text) => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_floor_with_a_sheet_round_trips_and_one_without_is_stored_as_before() {
        let mut doc = drawing();
        let floors = with_sheet();
        write(&mut doc, &floors).expect("the table is stored");
        assert_eq!(read(&doc), Ok(Some(floors.clone())));
        assert_eq!(FLOORS_VERSION, 1, "the format version does not change");
        let held = held_strings(&doc);
        assert_eq!(
            held[0],
            r#"{"name":"GF","level":0.0,"height":3.5,"base":[0.0,0.0],"min":[-1.0,-1.0],"max":[20.0,12.0],"sheet":{"base":[60.0,0.0],"min":[59.0,-1.0],"max":[80.0,12.0]}}"#
        );
        // The floor without a sheet is the string a build without sheets stored.
        assert_eq!(
            held[1],
            r#"{"name":"1F","level":3.2,"height":3.2,"base":[30.0,0.0],"min":[29.0,-1.0],"max":[50.0,12.0]}"#
        );
        let text = floors.stored_text().expect("a good table");
        assert_eq!(text.floors, held);
        // A table with no sheet at all reads back with none.
        write(&mut doc, &two_floors()).expect("the table is stored again");
        assert!(read(&doc).unwrap().unwrap().floors.iter().all(|floor| floor.sheet.is_none()));
        for ext in ["dxf", "dwg"] {
            let mut doc = drawing();
            write(&mut doc, &floors).expect("the table is stored");
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032).expect("the drawing saves");
            let reloaded = crate::io::load_bytes(&format!("sheets.{ext}"), bytes).expect("the drawing reloads");
            assert_eq!(read(&reloaded), Ok(Some(floors.clone())), "{ext}");
        }
    }

    #[test]
    fn the_stored_text_orders_the_sheet_corners_too() {
        let mut floors = with_sheet();
        floors.floors[0].sheet = Some(Sheet { base: [60.0, 0.0], min: [80.0, 12.0], max: [59.0, -1.0] });
        let text = floors.stored_text().expect("a good table");
        let held: Floor = serde_json::from_str(&text.floors[0]).unwrap();
        assert_eq!(held.sheet, with_sheet().floors[0].sheet);
    }

    #[test]
    fn a_sheet_must_be_a_rectangle_with_area_and_numbers() {
        let mut floors = with_sheet();
        floors.floors[0].sheet.as_mut().unwrap().max[1] = -1.0;
        assert_eq!(floors.validate(), vec!["GF: the columns sheet has no area.".to_owned()]);
        let mut floors = with_sheet();
        floors.floors[0].sheet.as_mut().unwrap().base[0] = f64::INFINITY;
        assert_eq!(floors.validate(), vec!["GF: a point of the columns sheet is not a number.".to_owned()]);
        assert!(floors.stored().is_err());
    }

    #[test]
    fn a_sheet_may_not_lie_over_a_plan_box_but_sheets_may_share_ground() {
        // Over its own plan.
        let mut floors = with_sheet();
        floors.floors[0].sheet = Some(Sheet { base: [10.0, 0.0], min: [10.0, 0.0], max: [15.0, 5.0] });
        assert_eq!(floors.validate(), vec!["GF: the columns sheet overlaps its own plan.".to_owned()]);
        // Over another floor's plan.
        floors.floors[0].sheet = Some(Sheet { base: [35.0, 0.0], min: [35.0, 0.0], max: [45.0, 5.0] });
        assert_eq!(floors.validate(), vec!["GF: the columns sheet overlaps the plan of 1F.".to_owned()]);
        // Sharing an edge with both plans is not an overlap.
        floors.floors[0].sheet = Some(Sheet { base: [20.0, 0.0], min: [20.0, -1.0], max: [29.0, 12.0] });
        assert!(floors.validate().is_empty(), "{:?}", floors.validate());
        // Two floors may keep one sheet, and sheets may overlap each other.
        let mut floors = with_sheet();
        floors.floors[1].sheet = floors.floors[0].sheet.clone();
        assert!(floors.validate().is_empty(), "{:?}", floors.validate());
        floors.floors[1].sheet = Some(Sheet { base: [70.0, 0.0], min: [70.0, 0.0], max: [90.0, 5.0] });
        assert!(floors.validate().is_empty(), "{:?}", floors.validate());
        // The plan boxes are read as before: a sheet does not change what `placed` gives.
        assert_eq!(with_sheet().placed(1.0), two_floors().placed(1.0));
    }

    #[test]
    fn a_sheet_with_a_member_this_build_does_not_know_is_refused() {
        let floor_json = r#"{"name":"GF","level":0.0,"height":3.5,"base":[0.0,0.0],"min":[-1.0,-1.0],"max":[20.0,12.0],"sheet":{"base":[60.0,0.0],"min":[59.0,-1.0],"max":[80.0,12.0],"scale":2}}"#;
        let mut doc = drawing();
        let owner = settings_owner(&doc).unwrap();
        doc.ensure_xrecord(owner, FLOORS_RECORD);
        doc.xrecord_mut(owner, FLOORS_RECORD).unwrap().entries =
            vec![XRecordEntry::int16(70, FLOORS_VERSION), XRecordEntry::string(1, floor_json)];
        let error = read(&doc).expect_err("an unknown member of the sheet is refused");
        assert!(error.contains("unreadable"), "{error}");
    }
}
