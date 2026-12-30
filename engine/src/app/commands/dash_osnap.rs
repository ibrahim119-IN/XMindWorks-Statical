//! `-OSNAP`: AutoCAD's list prompt for the running object snap modes. The typed
//! list becomes `SETVAR OSMODE`, the same variable the drafting settings keep.
//! See `dash_forms`.

use super::*;
use crate::command::{CadCommand, CmdResult, InputKind};
use crate::snap::SnapType;
use glam::DVec3;

/// Object-snap keywords the `-OSNAP` list accepts, as AutoCAD spells them.
const OSNAP_KEYWORDS: &[(&str, SnapType)] = &[
    ("END", SnapType::Endpoint),
    ("MID", SnapType::Midpoint),
    ("CEN", SnapType::Center),
    ("GCEN", SnapType::GeometricCenter),
    ("NOD", SnapType::Node),
    ("QUA", SnapType::Quadrant),
    ("INT", SnapType::Intersection),
    ("INS", SnapType::Insertion),
    ("PER", SnapType::Perpendicular),
    ("TAN", SnapType::Tangent),
    ("NEA", SnapType::Nearest),
    ("APP", SnapType::ApparentIntersection),
    ("APPINT", SnapType::ApparentIntersection),
    ("EXT", SnapType::Extension),
    ("PAR", SnapType::Parallel),
];

impl OpenCADStudio {
    /// `-OSNAP`: prints the running modes, then the list prompt.
    pub(super) fn start_osnap_form(&mut self, name: &str, args: &str) -> Task<Message> {
        let current: Vec<&str> = self.snapper.enabled.iter().filter_map(osnap_keyword).collect();
        let text = if current.is_empty() {
            "none".to_string()
        } else {
            current.join(",")
        };
        self.command_line
            .push_info(&format!("Current osnap modes: {text}"));
        self.begin_dash_flow(Box::new(OsnapFlow), name, args)
    }

    /// `SETVAR OSMODE` value for a typed `-OSNAP` list: the listed modes, with
    /// `NONE` and `OFF` both meaning no modes.
    pub(super) fn osnap_list_answer(text: &str) -> CmdResult {
        let list = text.trim();
        if list.is_empty() {
            return CmdResult::Cancel;
        }
        let mut modes: Vec<SnapType> = Vec::new();
        for word in list.split(',') {
            let word = word.trim().to_ascii_uppercase();
            match word.as_str() {
                "NONE" | "OFF" => modes.clear(),
                _ => match OSNAP_KEYWORDS.iter().find(|(keyword, _)| *keyword == word) {
                    Some((_, mode)) => {
                        if !modes.contains(mode) {
                            modes.push(*mode);
                        }
                    }
                    None => {
                        return CmdResult::ReportError(
                            crate::tf!(
                                "OSNAP: \"{word}\" is not an object snap mode.",
                                word = word
                            )
                            .into_owned(),
                        )
                    }
                },
            }
        }
        let bits = crate::app::settings::osmode_from_snaps(modes.iter(), true);
        CmdResult::Dispatch(format!("SETVAR OSMODE {bits}"))
    }
}

/// The `-OSNAP` keyword of a running mode, for the "current modes" line.
fn osnap_keyword(mode: &SnapType) -> Option<&'static str> {
    OSNAP_KEYWORDS
        .iter()
        .find(|(_, candidate)| candidate == mode)
        .map(|(keyword, _)| *keyword)
}

/// `-OSNAP`: AutoCAD's list prompt for the running object snap modes.
struct OsnapFlow;

impl CadCommand for OsnapFlow {
    fn name(&self) -> &'static str {
        "OSNAP"
    }

    fn prompt(&self) -> String {
        "OSNAP  Enter list of object snap modes:".to_string()
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(OpenCADStudio::osnap_list_answer(text))
    }
}
