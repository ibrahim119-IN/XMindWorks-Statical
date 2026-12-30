//! `-UNITS`: AutoCAD's prompts for the report format, its precision, the angle
//! format and precision, the direction of angle zero and the clockwise sense,
//! and the inline form they finish with (`UNITS SET`). See `dash_forms`.

use super::*;
use super::dash_forms::{number_text, yes_no_answer};
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use glam::DVec3;
use std::ops::RangeInclusive;

/// The values the drawing-units variables accept, shared by `UNITS SET` and
/// `SETVAR LUNITS / AUNITS / LUPREC / AUPREC`: the report formats 1 to 5, the
/// angle formats 0 to 4 (stored from zero) and the precisions 0 to 8.
pub(super) const LINEAR_FORMAT_RANGE: RangeInclusive<i16> = 1..=5;
pub(super) const ANGULAR_FORMAT_RANGE: RangeInclusive<i16> = 0..=4;
pub(super) const UNIT_PRECISION_RANGE: RangeInclusive<i16> = 0..=8;

impl OpenCADStudio {
    /// `-UNITS`: the report format prompt first.
    pub(super) fn start_units_form(&mut self, name: &str, args: &str) -> Task<Message> {
        let flow = UnitsFlow::new(&self.tabs[self.active_tab].scene.document.header);
        self.begin_dash_flow(Box::new(flow), name, args)
    }

    /// `UNITS SET <linear format> <linear precision> <angular format> <angular
    /// precision> <base angle, radians> <clockwise 0|1>`: the `-UNITS` flow's
    /// last step. Sets the six unit variables the drawing-units dialog sets.
    pub(super) fn set_units_line(&mut self, i: usize, args: &str) {
        let words: Vec<&str> = args.split_whitespace().collect();
        let [linear, linear_precision, angular, angular_precision, base, clockwise] = words.as_slice() else {
            self.command_line.push_error(
                crate::t!("Usage: UNITS SET <linear> <precision> <angular> <precision> <base radians> <clockwise 0|1>")
                    .as_ref(),
            );
            return;
        };
        let parsed = (
            linear.parse::<i16>().ok().filter(|v| LINEAR_FORMAT_RANGE.contains(v)),
            linear_precision.parse::<i16>().ok().filter(|v| UNIT_PRECISION_RANGE.contains(v)),
            angular.parse::<i16>().ok().filter(|v| ANGULAR_FORMAT_RANGE.contains(v)),
            angular_precision.parse::<i16>().ok().filter(|v| UNIT_PRECISION_RANGE.contains(v)),
            base.parse::<f64>().ok().filter(|v| v.is_finite()),
            match *clockwise {
                "0" => Some(0i16),
                "1" => Some(1i16),
                _ => None,
            },
        );
        let (Some(lf), Some(lp), Some(af), Some(ap), Some(base), Some(cw)) = parsed else {
            self.command_line
                .push_error(crate::t!("UNITS: a value is out of range.").as_ref());
            return;
        };
        self.push_undo_snapshot(i, "UNITS");
        let header = &mut self.tabs[i].scene.document.header;
        header.linear_unit_format = lf;
        header.linear_unit_precision = lp;
        header.angular_unit_format = af;
        header.angular_unit_precision = ap;
        header.angle_base = base;
        header.angle_direction = cw;
        self.tabs[i].dirty = true;
        self.tabs[i].scene.bump_geometry();
        self.refresh_properties();
        crate::entities::common::set_unit_context(crate::entities::common::UnitContext::from_header(
            &self.tabs[i].scene.document.header,
        ));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitsStep {
    Report,
    Digits,
    Angle,
    AnglePrecision,
    Direction,
    Clockwise,
}

/// `-UNITS`: AutoCAD's prompts for the report format, its precision, the angle
/// format and precision, the direction of angle zero and the clockwise sense.
struct UnitsFlow {
    step: UnitsStep,
    linear_format: i16,
    linear_precision: i16,
    angular_format: i16,
    angular_precision: i16,
    base_deg: f64,
    clockwise: bool,
}

impl UnitsFlow {
    fn new(header: &codec::document::HeaderVariables) -> Self {
        Self {
            step: UnitsStep::Report,
            linear_format: header.linear_unit_format,
            linear_precision: header.linear_unit_precision,
            angular_format: header.angular_unit_format,
            angular_precision: header.angular_unit_precision,
            base_deg: header.angle_base.to_degrees(),
            clockwise: header.angle_direction != 0,
        }
    }

    /// The whole-number answer in `lo..=hi`, or `default` for an empty one.
    fn whole(answer: &str, default: i16, lo: i16, hi: i16) -> Option<i16> {
        if answer.is_empty() {
            return Some(default);
        }
        answer.parse::<i16>().ok().filter(|v| (lo..=hi).contains(v))
    }

    fn answer(&mut self, text: &str) -> CmdResult {
        let answer = text.trim();
        let refused = |what: &str| {
            CmdResult::ReportError(crate::tf!("UNITS: {what}", what = what).into_owned())
        };
        match self.step {
            UnitsStep::Report => match Self::whole(answer, self.linear_format, 1, 5) {
                Some(value) => self.linear_format = value,
                None => return refused("report format is a choice from 1 to 5."),
            },
            UnitsStep::Digits => match Self::whole(answer, self.linear_precision, 0, 8) {
                Some(value) => self.linear_precision = value,
                None => return refused("digits to the right of the decimal point are 0 to 8."),
            },
            UnitsStep::Angle => match Self::whole(answer, self.angular_format + 1, 1, 5) {
                Some(value) => self.angular_format = value - 1,
                None => return refused("angle format is a choice from 1 to 5."),
            },
            UnitsStep::AnglePrecision => {
                match Self::whole(answer, self.angular_precision, 0, 8) {
                    Some(value) => self.angular_precision = value,
                    None => return refused("angle decimal places are 0 to 8."),
                }
            }
            UnitsStep::Direction => {
                if !answer.is_empty() {
                    match answer.parse::<f64>() {
                        Ok(value) if value.is_finite() => self.base_deg = value,
                        _ => return refused("the direction of angle zero is a number of degrees."),
                    }
                }
            }
            UnitsStep::Clockwise => match yes_no_answer(answer, self.clockwise) {
                Some(value) => self.clockwise = value,
                None => return refused("answer Yes or No."),
            },
        }
        self.step = match self.step {
            UnitsStep::Report => UnitsStep::Digits,
            UnitsStep::Digits => UnitsStep::Angle,
            UnitsStep::Angle => UnitsStep::AnglePrecision,
            UnitsStep::AnglePrecision => UnitsStep::Direction,
            UnitsStep::Direction => UnitsStep::Clockwise,
            UnitsStep::Clockwise => {
                return CmdResult::Dispatch(format!(
                    "UNITS SET {} {} {} {} {} {}",
                    self.linear_format,
                    self.linear_precision,
                    self.angular_format,
                    self.angular_precision,
                    self.base_deg.to_radians(),
                    u8::from(self.clockwise),
                ));
            }
        };
        CmdResult::NeedPoint
    }
}

impl CadCommand for UnitsFlow {
    fn name(&self) -> &'static str {
        "UNITS"
    }

    fn prompt(&self) -> String {
        match self.step {
            UnitsStep::Report => format!(
                "UNITS  Report format, choice 1 to 5 <{}>:",
                self.linear_format
            ),
            UnitsStep::Digits => format!(
                "UNITS  Digits to the right of the decimal point, 0 to 8 <{}>:",
                self.linear_precision
            ),
            UnitsStep::Angle => format!(
                "UNITS  Angle format, choice 1 to 5 <{}>:",
                self.angular_format + 1
            ),
            UnitsStep::AnglePrecision => format!(
                "UNITS  Angle decimal places, 0 to 8 <{}>:",
                self.angular_precision
            ),
            UnitsStep::Direction => format!(
                "UNITS  Direction of angle zero, degrees <{}>:",
                number_text(self.base_deg)
            ),
            UnitsStep::Clockwise => format!(
                "UNITS  Measure angles clockwise? [Yes/No] <{}>:",
                if self.clockwise { "Yes" } else { "No" }
            ),
        }
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn options(&self) -> Vec<CmdOption> {
        let chips: &[(&str, &str)] = match self.step {
            UnitsStep::Report => &[
                ("Scientific", "1"),
                ("Decimal", "2"),
                ("Engineering", "3"),
                ("Architectural", "4"),
                ("Fractional", "5"),
            ],
            UnitsStep::Angle => &[
                ("Decimal degrees", "1"),
                ("Degrees/minutes/seconds", "2"),
                ("Grads", "3"),
                ("Radians", "4"),
                ("Surveyor's units", "5"),
            ],
            UnitsStep::Direction => &[
                ("East", "0"),
                ("North", "90"),
                ("West", "180"),
                ("South", "270"),
            ],
            UnitsStep::Clockwise => &[("Yes", "YES"), ("No", "NO")],
            UnitsStep::Digits | UnitsStep::AnglePrecision => &[],
        };
        chips
            .iter()
            .map(|(label, keyword)| CmdOption::new(label, keyword))
            .collect()
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.answer("")
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(self.answer(text))
    }
}
