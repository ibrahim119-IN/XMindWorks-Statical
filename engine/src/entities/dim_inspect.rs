//! DIMINSPECT data (T5-C1): the inspection shape, label and rate that AutoCAD
//! keeps on a dimension in the `ACAD_DSTYLE_DIMINSPECT` XDATA record. The record
//! holds code/value pairs, each code a 16-bit integer:
//!
//! - 396: the rate, text (`100%` when the default is kept);
//! - 395: the label, text (absent when the label is None);
//! - 394: the shape, 49 round, 34 angular, 52 none;
//! - 393: a flag, 1.
//!
//! Codes and shapes were read from AutoCAD 2027 (DXF probes of DIMINSPECT with
//! Round, Angular and None shapes, labels and rates).

use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};

/// The XDATA application name AutoCAD uses for dimension inspection.
pub const APP_NAME: &str = "ACAD_DSTYLE_DIMINSPECT";

const CODE_RATE: i16 = 396;
const CODE_LABEL: i16 = 395;
const CODE_SHAPE: i16 = 394;
const CODE_FLAG: i16 = 393;
const SHAPE_ROUND: i16 = 49;
const SHAPE_ANGULAR: i16 = 34;
const SHAPE_NONE: i16 = 52;

/// The inspection frame shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InspectionShape {
    Round,
    Angular,
    None,
}

impl InspectionShape {
    fn code(self) -> i16 {
        match self {
            Self::Round => SHAPE_ROUND,
            Self::Angular => SHAPE_ANGULAR,
            Self::None => SHAPE_NONE,
        }
    }

    fn from_code(code: i16) -> Option<Self> {
        match code {
            SHAPE_ROUND => Some(Self::Round),
            SHAPE_ANGULAR => Some(Self::Angular),
            SHAPE_NONE => Some(Self::None),
            _ => None,
        }
    }

    /// The shape a typed option names: R, A or N, or the full word.
    pub fn from_option(text: &str) -> Option<Self> {
        match text.trim().to_uppercase().as_str() {
            "R" | "ROUND" => Some(Self::Round),
            "A" | "ANGULAR" => Some(Self::Angular),
            "N" | "NONE" => Some(Self::None),
            _ => None,
        }
    }
}

/// One dimension's inspection data.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DimensionInspection {
    pub shape: InspectionShape,
    /// The label text, or None for no label.
    pub label: Option<String>,
    /// The rate as typed, `100%` by default.
    pub rate: String,
}

impl Default for DimensionInspection {
    fn default() -> Self {
        Self {
            shape: InspectionShape::Round,
            label: None,
            rate: "100%".to_string(),
        }
    }
}

/// Store `inspection` on a dimension's XDATA, replacing any earlier inspection.
pub fn set_inspection(xdata: &mut ExtendedData, inspection: &DimensionInspection) {
    let mut record = ExtendedDataRecord::new(APP_NAME);
    record.add_value(XDataValue::Integer16(CODE_RATE));
    record.add_value(XDataValue::String(inspection.rate.clone()));
    if let Some(label) = &inspection.label {
        record.add_value(XDataValue::Integer16(CODE_LABEL));
        record.add_value(XDataValue::String(label.clone()));
    }
    record.add_value(XDataValue::Integer16(CODE_SHAPE));
    record.add_value(XDataValue::Integer16(inspection.shape.code()));
    record.add_value(XDataValue::Integer16(CODE_FLAG));
    record.add_value(XDataValue::Integer16(1));
    xdata.upsert_record(record);
}

/// The inspection stored on a dimension's XDATA, if it has one.
pub fn inspection(xdata: &ExtendedData) -> Option<DimensionInspection> {
    let record = xdata.get_record(APP_NAME)?;
    let mut rate = None;
    let mut label = None;
    let mut shape = None;
    for pair in record.values.chunks(2) {
        let [XDataValue::Integer16(code), value] = pair else {
            continue;
        };
        match (*code, value) {
            (CODE_RATE, XDataValue::String(text)) => rate = Some(text.clone()),
            (CODE_LABEL, XDataValue::String(text)) => label = Some(text.clone()),
            (CODE_SHAPE, XDataValue::Integer16(code)) => shape = InspectionShape::from_code(*code),
            _ => {}
        }
    }
    Some(DimensionInspection {
        shape: shape?,
        label,
        rate: rate.unwrap_or_else(|| DimensionInspection::default().rate),
    })
}

/// Remove the inspection from a dimension's XDATA. Returns whether it had one.
pub fn remove_inspection(xdata: &mut ExtendedData) -> bool {
    xdata.remove_record(APP_NAME).is_some()
}

/// The inspection frame in the measurement text's plane: `x` runs along the text, `y`
/// across it, and the origin is the measurement text's anchor (the frame's centre).
#[derive(Debug, Clone, PartialEq)]
pub struct FrameGeometry {
    /// Straight segments: the top and bottom edges, the two dividers, and for the
    /// angular shape the pointed ends.
    pub lines: Vec<((f64, f64), (f64, f64))>,
    /// Round ends: centre, radius, start and end angle in radians (counter-clockwise).
    pub arcs: Vec<((f64, f64), f64, f64, f64)>,
    /// The label (when there is one) and the rate, each with its centre.
    pub texts: Vec<(String, (f64, f64))>,
}

/// The width a single line of `text` takes at `height`, from the drawing's text
/// shaping (the same cells the text is drawn with).
pub fn text_width(text: &str, height: f64) -> f64 {
    if text.is_empty() || !(height.is_finite() && height > 0.0) {
        return 0.0;
    }
    let cells = crate::entities::text_support::text_char_cells("", text, height as f32, 1.0);
    match (cells.first(), cells.last()) {
        (Some(first), Some(last)) => f64::from(last.1 - first.0),
        _ => 0.0,
    }
}

/// The frame for `inspection` around a measurement text of `value_width` at
/// `text_height`. The frame is twice the text height tall: its half height is the text
/// height, the cells are the value's width (with half a text height each side), the
/// label's width (when the label is set) and the rate's width, with the value in the
/// middle, the label on the left and the rate on the right, separated by vertical
/// lines. Round ends are semicircles on the outer cell centres; angular ends are
/// points. No shape draws no frame.
pub fn frame_geometry(
    inspection: &DimensionInspection,
    value_width: f64,
    text_height: f64,
    label_width: f64,
    rate_width: f64,
) -> Option<FrameGeometry> {
    if inspection.shape == InspectionShape::None {
        return None;
    }
    let half = text_height;
    let pad = 0.5 * text_height;
    let value = value_width + 2.0 * pad;
    let label = inspection.label.as_ref().map(|_| label_width + 2.0 * pad);
    let rate = rate_width + 2.0 * pad;
    let value_left = -0.5 * value;
    let value_right = 0.5 * value;
    let left = value_left - label.unwrap_or(0.0);
    let right = value_right + rate;

    let mut geometry = FrameGeometry {
        lines: Vec::new(),
        arcs: Vec::new(),
        texts: Vec::new(),
    };
    match inspection.shape {
        InspectionShape::Round => {
            geometry.lines.push(((left, half), (right, half)));
            geometry.lines.push(((left, -half), (right, -half)));
            geometry.arcs.push((
                (right, 0.0),
                half,
                -std::f64::consts::FRAC_PI_2,
                std::f64::consts::FRAC_PI_2,
            ));
            geometry.arcs.push((
                (left, 0.0),
                half,
                std::f64::consts::FRAC_PI_2,
                3.0 * std::f64::consts::FRAC_PI_2,
            ));
        }
        InspectionShape::Angular => {
            geometry.lines.push(((left, half), (right, half)));
            geometry.lines.push(((left, -half), (right, -half)));
            geometry.lines.push(((left, half), (left - half, 0.0)));
            geometry.lines.push(((left - half, 0.0), (left, -half)));
            geometry.lines.push(((right, half), (right + half, 0.0)));
            geometry.lines.push(((right + half, 0.0), (right, -half)));
        }
        InspectionShape::None => return None,
    }
    if label.is_some() {
        geometry
            .lines
            .push(((value_left, -half), (value_left, half)));
    }
    geometry
        .lines
        .push(((value_right, -half), (value_right, half)));
    if let Some(label_text) = inspection.label.as_ref() {
        geometry
            .texts
            .push((label_text.clone(), (0.5 * (left + value_left), 0.0)));
    }
    geometry
        .texts
        .push((inspection.rate.clone(), (0.5 * (value_right + right), 0.0)));
    Some(geometry)
}
