// Copy tool — ribbon definition + interactive command.
//
// Command:  COPY (CO)
//   Requires at least one entity selected before starting.
//   Step 1: pick base point
//   Step 2+: each click makes another copy at (click - base); Enter to finish.

use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdResult, EntityTransform};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

// ── Ribbon definition ──────────────────────────────────────────────────────

pub fn tool() -> ToolDef {
    ToolDef {
        id: "COPY",
        label: "Copy",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/copy.svg")),
        event: ModuleEvent::Command("COPY".to_string()),
    }
}

// ── Command implementation ─────────────────────────────────────────────────

enum Step {
    Base,
    Placing(DVec3),
    /// Displacement option: the next point / typed coordinate is the vector.
    Displacement,
}

/// The offsets of the copies an array of `items` (the source included) places
/// from its base point. Copy k sits at k times the spacing, the second point's
/// offset from the base. With Fit the spacing is that offset divided by the
/// number of copies, so the last copy lands on the second point. The preview
/// and the commit both read this list.
fn array_offsets(delta: DVec3, items: usize, fit: bool) -> Vec<DVec3> {
    let copies = items.saturating_sub(1);
    if copies == 0 {
        return Vec::new();
    }
    let spacing = if fit { delta / copies as f64 } else { delta };
    (1..=copies).map(|k| spacing * k as f64).collect()
}

pub struct CopyCommand {
    handles: Vec<Handle>,
    wire_models: Vec<WireModel>,
    step: Step,
    count: usize,
    /// Number of items for an Array copy (None = place copies one at a time).
    array_count: Option<usize>,
    /// True while the next typed value is captured as the array item count.
    awaiting_count: bool,
    /// True while the mOde prompt (Single / Multiple) is up.
    awaiting_mode: bool,
    /// COPYMODE: Single ends the command after the first copy.
    single: bool,
    /// Array Fit: the next point is the last point of the array, not the
    /// spacing.
    array_fit: bool,
}

impl CopyCommand {
    pub fn new(handles: Vec<Handle>, wire_models: Vec<WireModel>) -> Self {
        Self {
            handles,
            wire_models,
            step: Step::Base,
            count: 0,
            array_count: None,
            awaiting_count: false,
            awaiting_mode: false,
            single: false,
            array_fit: false,
        }
    }
}

impl CadCommand for CopyCommand {
    fn name(&self) -> &'static str {
        "COPY"
    }

    fn prompt(&self) -> String {
        if self.awaiting_count {
            return crate::tr!("command-copy", "array-count");
        }
        if self.awaiting_mode {
            return crate::tr!("command-copy", "mode");
        }
        match &self.step {
            Step::Base => crate::tr!(
                "command-copy", "base",
                count = (self.handles.len() as i64),
            ),
            Step::Placing(base) => {
                if let Some(n) = self.array_count {
                    if self.array_fit {
                        crate::tr!(
                            "command-copy", "array-fit-target",
                            x = format!("{:.3}", base.x),
                            y = format!("{:.3}", base.y),
                        )
                    } else {
                        crate::tr!(
                            "command-copy", "array-target",
                            count = (n as i64),
                            x = format!("{:.3}", base.x),
                            y = format!("{:.3}", base.y),
                        )
                    }
                } else {
                    crate::tr!(
                        "command-copy", "target",
                        count = (self.count as i64),
                        x = format!("{:.3}", base.x),
                        y = format!("{:.3}", base.y),
                    )
                }
            }
            Step::Displacement => crate::tr!("command-copy", "displacement"),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.awaiting_count {
            return Vec::new();
        }
        if self.awaiting_mode {
            return vec![
                CmdOption::new("Single", "S"),
                CmdOption::new("Multiple", "M"),
            ];
        }
        match self.step {
            Step::Base => vec![
                CmdOption::new("Displacement", "D"),
                CmdOption::new("mOde", "O"),
            ],
            Step::Placing(_) => {
                let mut opts = vec![CmdOption::new("Array", "A")];
                if self.count > 0 {
                    opts.push(CmdOption::new("Undo", "U"));
                }
                if self.array_count.is_some() {
                    opts.push(CmdOption::new("Fit", "F"));
                }
                opts.push(CmdOption::enter("Exit"));
                opts
            }
            Step::Displacement => Vec::new(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            // The base point only fixes the placement; COPY never touches the
            // Paste clipboard (COPYCLIP and Ctrl+C do that). (M3-005)
            Step::Base => {
                self.step = Step::Placing(pt);
                CmdResult::NeedPoint
            }
            Step::Placing(base) => {
                let delta = pt - *base;
                if let Some(n) = self.array_count {
                    // Array: the same offsets the preview draws. Ends here.
                    let transforms: Vec<EntityTransform> =
                        array_offsets(delta, n, self.array_fit)
                            .into_iter()
                            .map(EntityTransform::Translate)
                            .collect();
                    CmdResult::BatchCopy(self.handles.clone(), transforms)
                } else if self.single {
                    // Single mode: one copy, then done.
                    CmdResult::BatchCopy(
                        self.handles.clone(),
                        vec![EntityTransform::Translate(delta)],
                    )
                } else {
                    self.count += 1;
                    CmdResult::CopySelected(
                        self.handles.clone(),
                        EntityTransform::Translate(delta),
                    )
                }
            }
            // The point (typically typed as `dx,dy`) is the displacement itself.
            Step::Displacement => CmdResult::BatchCopy(
                self.handles.clone(),
                vec![EntityTransform::Translate(pt)],
            ),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        // Cancel an in-progress Array count / mode entry; otherwise finish.
        if self.awaiting_count {
            self.awaiting_count = false;
            return CmdResult::NeedPoint;
        }
        if self.awaiting_mode {
            self.awaiting_mode = false;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, Step::Placing(_) | Step::Base)
    }

    fn point_step_accepts_keywords(&self) -> bool {
        // Keywords ride along with the point picks, but a typed item count
        // or mode answer goes straight through on_text_input.
        matches!(self.step, Step::Placing(_) | Step::Base)
            && !self.awaiting_count
            && !self.awaiting_mode
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.awaiting_count {
            // A count is a whole number of 2 or more; anything else is refused
            // by name and the prompt stays up, never read as a default.
            let typed = text.trim();
            let all_digits = !typed.is_empty() && typed.bytes().all(|b| b.is_ascii_digit());
            return Some(match typed.parse::<u64>() {
                Ok(n) if n >= 2 && super::array::array_items_within_limit(&[n]) => {
                    self.array_count = Some(n as usize);
                    self.awaiting_count = false;
                    CmdResult::NeedPoint
                }
                Ok(n) if n >= 2 => super::array::array_limit_error(),
                Err(_) if all_digits => super::array::array_limit_error(),
                _ => CmdResult::ReportError(
                    crate::tf!(
                        "Array count must be a whole number of 2 or more; \"{typed}\" is not one.",
                        typed = typed
                    )
                    .into_owned(),
                ),
            });
        }
        let upper = text.trim().to_uppercase();
        if self.awaiting_mode {
            match upper.as_str() {
                "S" | "SINGLE" => self.single = true,
                "M" | "MULTIPLE" => self.single = false,
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("COPY: enter S (Single) or M (Multiple).").into_owned(),
                    ))
                }
            }
            self.awaiting_mode = false;
            return Some(CmdResult::NeedPoint);
        }
        match (&self.step, upper.as_str()) {
            (Step::Base, "D" | "DISPLACEMENT") => {
                self.step = Step::Displacement;
                Some(CmdResult::NeedPoint)
            }
            (Step::Base, "O" | "MODE") => {
                self.awaiting_mode = true;
                Some(CmdResult::NeedPoint)
            }
            (Step::Placing(_), "A" | "ARRAY") => {
                self.awaiting_count = true;
                self.array_fit = false;
                Some(CmdResult::NeedPoint)
            }
            (Step::Placing(_), "F" | "FIT") if self.array_count.is_some() => {
                self.array_fit = true;
                Some(CmdResult::NeedPoint)
            }
            // Undo: take back the last copy placed by this command.
            (Step::Placing(_), "U" | "UNDO") if self.count > 0 => {
                self.count -= 1;
                Some(CmdResult::UndoDocument)
            }
            _ => None,
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        if matches!(self.step, Step::Placing(_)) && self.count > 0 {
            self.on_text_input("U")
        } else {
            None
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        let Step::Placing(base) = &self.step else {
            return vec![];
        };
        let delta = pt - *base;
        // An array previews every copy the commit places, at the same offsets.
        let offsets = match self.array_count {
            Some(n) => array_offsets(delta, n, self.array_fit),
            None => vec![delta],
        };
        let mut out: Vec<WireModel> = offsets
            .iter()
            .flat_map(|offset| {
                self.wire_models
                    .iter()
                    .map(|w| w.translated(*offset))
            })
            .collect();
        out.push(WireModel::solid_f64(
            "rubber_band".into(),
            vec![base.to_array(), pt.to_array()],
            WireModel::PREVIEW,
            false,
        ));
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keywords(cmd: &CopyCommand) -> Vec<String> {
        cmd.options().into_iter().map(|o| o.keyword).collect()
    }

    #[test]
    fn array_count_above_the_item_limit_is_rejected() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.awaiting_count = true;
        assert!(matches!(
            cmd.on_text_input("18446744073709551615"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(cmd.awaiting_count, "the count prompt stays up");
        assert_eq!(cmd.array_count, None);
    }

    #[test]
    fn array_count_that_is_not_a_whole_number_of_two_or_more_is_refused_and_asked_again() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        for typed in ["3.5", "abc", "-2", "0", "1"] {
            cmd.awaiting_count = true;
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(typed) else {
                panic!("{typed:?} is refused with a message");
            };
            assert!(message.contains(typed), "the message names the value: {message}");
            assert!(cmd.awaiting_count, "the count prompt stays up after {typed:?}");
            assert_eq!(cmd.array_count, None);
        }
        assert!(matches!(cmd.on_text_input("4"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.array_count, Some(4));
        assert!(!cmd.awaiting_count);
    }

    #[test]
    fn array_count_too_large_to_parse_is_refused_by_the_limit() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.awaiting_count = true;
        assert!(matches!(
            cmd.on_text_input("99999999999999999999999"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(cmd.awaiting_count, "the count prompt stays up");
        assert_eq!(cmd.array_count, None);
    }

    #[test]
    fn mode_single_exits_after_one_copy() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        assert_eq!(keywords(&cmd), ["D", "O"]);
        assert!(matches!(cmd.on_text_input("O"), Some(CmdResult::NeedPoint)));
        assert_eq!(keywords(&cmd), ["S", "M"]);
        assert!(matches!(cmd.on_text_input("S"), Some(CmdResult::NeedPoint)));
        cmd.on_point(DVec3::ZERO);
        match cmd.on_point(DVec3::new(10.0, 0.0, 0.0)) {
            CmdResult::BatchCopy(_, transforms) => assert_eq!(transforms.len(), 1),
            _ => panic!("single mode should copy once and end"),
        }
    }

    #[test]
    fn multiple_mode_keeps_copying_and_undo_takes_one_back() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.on_point(DVec3::ZERO);
        assert_eq!(keywords(&cmd), ["A", ""], "no Undo before a copy is placed");
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 0.0, 0.0)),
            CmdResult::CopySelected(..)
        ));
        assert_eq!(keywords(&cmd), ["A", "U", ""]);
        assert!(matches!(cmd.on_text_input("U"), Some(CmdResult::UndoDocument)));
        assert_eq!(keywords(&cmd), ["A", ""]);
        assert!(cmd.on_text_input("U").is_none(), "nothing left to undo");
    }

    /// The array preview draws every copy the commit places, at the same
    /// positions, and offers Fit once the item count is known.
    #[test]
    fn array_preview_draws_every_copy_the_commit_places() {
        let source = WireModel::solid_f64(
            "source".into(),
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0]],
            WireModel::PREVIEW,
            false,
        );
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![source]);
        cmd.on_point(DVec3::ZERO);
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("4"), Some(CmdResult::NeedPoint)));
        assert_eq!(keywords(&cmd), ["A", "F", ""]);

        let previews = cmd.on_preview_wires(DVec3::new(10.0, 0.0, 0.0));
        let copy_starts: Vec<f32> = previews
            .iter()
            .filter(|wire| wire.name == "preview_source")
            .map(|wire| wire.points[0][0])
            .collect();
        assert_eq!(copy_starts, vec![10.0, 20.0, 30.0]);

        match cmd.on_point(DVec3::new(10.0, 0.0, 0.0)) {
            CmdResult::BatchCopy(_, transforms) => {
                let offsets: Vec<f64> = transforms
                    .iter()
                    .map(|t| match t {
                        EntityTransform::Translate(d) => d.x,
                        _ => f64::NAN,
                    })
                    .collect();
                assert_eq!(offsets, vec![10.0, 20.0, 30.0]);
            }
            _ => panic!("the array commit places its copies in one batch"),
        }
    }

    /// Fit spreads the n-1 copies between the base and the chosen last point,
    /// so the last copy lands exactly on that point.
    #[test]
    fn array_fit_spreads_the_copies_so_the_last_lands_on_the_point() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.on_point(DVec3::ZERO);
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("5"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("F"), Some(CmdResult::NeedPoint)));
        match cmd.on_point(DVec3::new(40.0, 0.0, 0.0)) {
            CmdResult::BatchCopy(_, transforms) => {
                let offsets: Vec<f64> = transforms
                    .iter()
                    .map(|t| match t {
                        EntityTransform::Translate(d) => d.x,
                        _ => f64::NAN,
                    })
                    .collect();
                assert_eq!(offsets, vec![10.0, 20.0, 30.0, 40.0]);
            }
            _ => panic!("Fit places its copies in one batch"),
        }
    }

    #[test]
    fn fit_is_only_offered_once_an_array_count_is_set() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.on_point(DVec3::ZERO);
        assert!(!keywords(&cmd).contains(&"F".to_string()));
        assert!(cmd.on_text_input("F").is_none(), "Fit needs an array first");
    }

    #[test]
    fn displacement_option_copies_by_vector() {
        let mut cmd = CopyCommand::new(vec![Handle::new(1)], vec![]);
        cmd.on_text_input("D");
        match cmd.on_point(DVec3::new(1.0, 2.0, 0.0)) {
            CmdResult::BatchCopy(_, transforms) => {
                assert!(matches!(transforms[0], EntityTransform::Translate(d) if d == DVec3::new(1.0, 2.0, 0.0)));
            }
            _ => panic!("expected one copy by the displacement"),
        }
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the array mode prompt only Single and Multiple are options; other
    /// text is refused with both named and the prompt stays up.
    #[test]
    fn unknown_mode_answer_names_the_options() {
        let mut cmd = CopyCommand::new(Vec::new(), Vec::new());
        cmd.awaiting_mode = true;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown mode answer is refused with a message");
        };
        assert!(message.contains("Single") && message.contains("Multiple"), "{message}");
        assert!(cmd.awaiting_mode);
    }
}

#[cfg(test)]
mod typed_point_tests {
    use super::*;

    /// At the base point prompt a coordinate is left to the app's point resolver.
    #[test]
    fn a_coordinate_at_the_base_prompt_is_left_to_the_point_resolver() {
        let mut cmd = CopyCommand::new(Vec::new(), Vec::new());
        cmd.step = Step::Base;
        assert!(cmd.on_text_input("0,0").is_none());
    }
}

#[cfg(test)]
mod run_history_tests {
    use crate::app::test_outcome::reply_ok;
    use crate::app::OpenCADStudio;

    type Segment = ((f64, f64), (f64, f64));

    /// A fresh drawing with one LINE from `from` to `to`, selected, ready for a
    /// transform or COPY run typed through the real command line.
    fn app_with_line(from: &str, to: &str) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(&format!(r#"{{"op":"run","cmd":"LINE {from} {to} ESC"}}"#));
        app.automation_op(r#"{"op":"select","type":"Line"}"#);
        app
    }

    fn segments(app: &mut OpenCADStudio) -> Vec<Segment> {
        let result = app.automation_op(r#"{"op":"query","type":"Line"}"#);
        result["entities"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|entity| {
                let point = |key: &str| {
                    (
                        entity[key][0].as_f64().unwrap_or(f64::NAN),
                        entity[key][1].as_f64().unwrap_or(f64::NAN),
                    )
                };
                (point("start"), point("end"))
            })
            .collect()
    }

    fn total(app: &mut OpenCADStudio) -> u64 {
        app.automation_op(r#"{"op":"entities"}"#)["total"]
            .as_u64()
            .unwrap_or(0)
    }

    fn has_segment(found: &[Segment], expected: Segment) -> bool {
        const EPS: f64 = 1e-9;
        let near = |a: (f64, f64), b: (f64, f64)| {
            (a.0 - b.0).abs() < EPS && (a.1 - b.1).abs() < EPS
        };
        found
            .iter()
            .any(|&(start, end)| near(start, expected.0) && near(end, expected.1))
    }

    /// One COPY run that places several copies is one undo step: UNDO once
    /// removes every copy of the run, and REDO brings them all back.
    #[test]
    fn copy_multiple_run_is_one_undo_step() {
        let mut app = app_with_line("0,0", "10,0");
        let result = app.automation_op(r#"{"op":"run","cmd":"COPY 0,0 0,10 0,20 0,30 ESC"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(total(&mut app), 4, "the original and three copies");

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(total(&mut app), 1, "one undo removes every copy of the run");
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(total(&mut app), 4, "one redo brings the whole run back");
    }

    /// The Undo option inside the run still takes back only the last copy, and
    /// the run that remains is still one undo step.
    #[test]
    fn copy_run_local_undo_removes_only_the_last_copy() {
        let mut app = app_with_line("0,0", "10,0");
        let result =
            app.automation_op(r#"{"op":"run","cmd":"COPY 0,0 0,10 0,20 U 0,30 ESC"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        let found = segments(&mut app);
        assert_eq!(found.len(), 3, "the original and the copies at +10 and +30");
        assert!(has_segment(&found, ((0.0, 10.0), (10.0, 10.0))));
        assert!(has_segment(&found, ((0.0, 30.0), (10.0, 30.0))));
        assert!(!has_segment(&found, ((0.0, 20.0), (10.0, 20.0))));

        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(total(&mut app), 1, "one undo removes the rest of the run");
    }

    /// Fit places the last copy on the point typed after the F option.
    #[test]
    fn array_fit_through_the_app_ends_the_last_copy_on_the_point() {
        let mut app = app_with_line("0,0", "10,0");
        let result = app.automation_op(r#"{"op":"run","cmd":"COPY 0,0 A 5 F 40,0 ESC"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        let found = segments(&mut app);
        assert_eq!(found.len(), 5, "the original and four copies");
        assert!(has_segment(&found, ((10.0, 0.0), (20.0, 0.0))), "first copy at 10");
        assert!(has_segment(&found, ((40.0, 0.0), (50.0, 0.0))), "last copy at 40");
    }

    #[test]
    fn rotate_copy_keeps_the_original_and_adds_one_turned_copy() {
        let mut app = app_with_line("10,0", "20,0");
        let result = app.automation_op(r#"{"op":"run","cmd":"ROTATE 0,0 C 90"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        let found = segments(&mut app);
        assert_eq!(found.len(), 2, "the original stays and one copy is added");
        assert!(has_segment(&found, ((10.0, 0.0), (20.0, 0.0))), "original kept");
        assert!(has_segment(&found, ((0.0, 10.0), (0.0, 20.0))), "turned copy placed");
    }

    #[test]
    fn rotate_copy_is_one_undo_step() {
        let mut app = app_with_line("10,0", "20,0");
        let result = app.automation_op(r#"{"op":"run","cmd":"ROTATE 0,0 C 90"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        assert_eq!(total(&mut app), 2);
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(total(&mut app), 1, "one undo removes the turned copy");
        reply_ok(&app.automation_op(r#"{"op":"redo"}"#));
        assert_eq!(total(&mut app), 2);
    }

    #[test]
    fn scale_copy_keeps_the_original_and_adds_one_scaled_copy() {
        let mut app = app_with_line("10,0", "20,0");
        let result = app.automation_op(r#"{"op":"run","cmd":"SCALE 0,0 C 2"}"#);
        assert_eq!(result["status"], "completed", "{result}");
        let found = segments(&mut app);
        assert_eq!(found.len(), 2, "the original stays and one copy is added");
        assert!(has_segment(&found, ((10.0, 0.0), (20.0, 0.0))), "original kept");
        assert!(has_segment(&found, ((20.0, 0.0), (40.0, 0.0))), "scaled copy placed");
        reply_ok(&app.automation_op(r#"{"op":"undo"}"#));
        assert_eq!(total(&mut app), 1, "one undo removes the scaled copy");
    }
}
