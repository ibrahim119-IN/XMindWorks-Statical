// Mirror tool — ribbon definition + interactive command.
//
// Command:  MIRROR (MI)
//   Requires at least one entity selected.
//   Step 1: pick first mirror-line point
//   Step 2: pick second mirror-line point
//   Step 3: "Erase source objects? [Yes/No] <No>"
//           No  → keep the original, add a mirrored copy
//           Yes → flip the original in place (no copy kept)

use codec::Handle;
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, EntityTransform, WorkingPlane};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

pub fn tool() -> ToolDef {
    ToolDef {
        id: "MIRROR",
        label: "Mirror",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/mirror.svg")),
        event: ModuleEvent::Command("MIRROR".to_string()),
    }
}

enum Step {
    P1,
    P2(DVec3),
    /// Both mirror-line points fixed; waiting on the erase-source answer.
    AskErase { p1: DVec3, p2: DVec3 },
}

pub struct MirrorCommand {
    handles: Vec<Handle>,
    wire_models: Vec<WireModel>,
    /// Text ghosts paired with their bounding-box centre — mirrored per MIRRTEXT
    /// so the preview matches the commit (true glyph mirror on / symmetric
    /// right-reading off).
    text_ghosts: Vec<(WireModel, DVec3)>,
    mirror_text: bool,
    step: Step,
    plane: WorkingPlane,
}

impl MirrorCommand {
    pub fn new(
        handles: Vec<Handle>,
        wire_models: Vec<WireModel>,
        text_ghosts: Vec<(WireModel, DVec3)>,
        mirror_text: bool,
    ) -> Self {
        Self {
            handles,
            wire_models,
            text_ghosts,
            mirror_text,
            step: Step::P1,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for MirrorCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "MIRROR"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::P1 => t!(
                "MIRROR  Specify first mirror-line point  [%{count} objects]:",
                count = self.handles.len()
            )
            .into_owned(),
            Step::P2(p1) => {
                let px = format!("{:.2}", p1.x);
                let py = format!("{:.2}", p1.y);
                t!(
                    "MIRROR  Specify second point  [p1=%{px},%{py}]:",
                    px = px,
                    py = py
                )
                .into_owned()
            }
            Step::AskErase { .. } => {
                t!("MIRROR  Erase source objects? [Yes/No] <No>:").into_owned()
            }
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            Step::P1 => {
                self.step = Step::P2(pt);
                CmdResult::NeedPoint
            }
            Step::P2(p1) => {
                let p1 = *p1;
                // A mirror line with no length, or one running along the working
                // normal, has no mirror plane: the reflection would be the identity.
                // Refuse it and keep the second point. (M3-006)
                let plane_normal = (pt - p1)
                    .cross(self.plane.z.normalize_or(DVec3::Z))
                    .normalize_or(DVec3::ZERO);
                if plane_normal.length_squared() < 1e-12 {
                    return CmdResult::ReportError(
                        crate::t!("MIRROR: the second point must differ from the first.").into_owned(),
                    );
                }
                self.step = Step::AskErase { p1, p2: pt };
                CmdResult::NeedPoint
            }
            // Second point is fixed; further clicks ignored until the
            // erase-source question is answered via the command line.
            Step::AskErase { .. } => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        // Enter at the erase prompt accepts the default (No → keep source).
        match &self.step {
            Step::AskErase { p1, p2 } => self.finish(*p1, *p2, false),
            _ => CmdResult::Cancel,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, Step::AskErase { .. })
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if matches!(self.step, Step::AskErase { .. }) {
            vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")]
        } else {
            Vec::new()
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let Step::AskErase { p1, p2 } = &self.step else {
            return None;
        };
        let (p1, p2) = (*p1, *p2);
        let t = text.trim().to_ascii_lowercase();
        let erase = match t.as_str() {
            "y" | "yes" => true,
            // Empty input (bare Enter) or an explicit No keeps the source.
            "" | "n" | "no" => false,
            // Unrecognised input: refused by name, nothing is committed.
            _ => {
                return Some(CmdResult::ReportError(
                    crate::t!("MIRROR: enter Y (erase the source) or N (keep it).").into_owned(),
                ))
            }
        };
        Some(self.finish(p1, p2, erase))
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        // While picking the second point the ghost tracks the cursor; once it
        // is fixed (erase prompt) the ghost freezes at the chosen axis.
        let (p1, p2) = match &self.step {
            Step::P2(p1) => (*p1, pt),
            Step::AskErase { p1, p2 } => (*p1, *p2),
            _ => return vec![],
        };
        // Mirrored ghosts of all non-text objects (full geometric reflection).
        let mut out: Vec<WireModel> = self
            .wire_models
            .iter()
            .map(|w| w.mirrored_in_plane(p1, p2, self.plane.z))
            .collect();
        // Text ghosts honour MIRRTEXT: on → true glyph mirror (full reflection);
        // off → keep glyphs readable, relocate to the mirror-symmetric position
        // by reflecting the box centre and translating.
        for (w, center) in &self.text_ghosts {
            if self.mirror_text {
                out.push(w.mirrored_in_plane(p1, p2, self.plane.z));
            } else {
                let reflected = crate::scene::view::transform::reflected_point(
                    *center,
                    p1,
                    p2,
                    self.plane.z,
                );
                let delta = reflected - *center;
                out.push(w.translated(delta));
            }
        }
        // Mirror-axis line (rubber-band).
        out.push(WireModel::solid_f64(
            "rubber_band".into(),
            vec![p1.to_array(), p2.to_array()],
            WireModel::PREVIEW,
            false,
        ));
        out
    }
}

impl MirrorCommand {
    /// Commit the mirror. `erase` true flips the originals in place; false
    /// keeps them and adds a mirrored copy. Either way the command ends.
    fn finish(&self, p1: DVec3, p2: DVec3, erase: bool) -> CmdResult {
        let xform = EntityTransform::Mirror {
            p1,
            p2,
            working_normal: self.plane.z,
        };
        if erase {
            CmdResult::TransformSelected(self.handles.clone(), xform)
        } else {
            CmdResult::BatchCopy(self.handles.clone(), vec![xform])
        }
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the erase prompt an unknown answer is refused with Yes and No named,
    /// and the prompt stays up.
    #[test]
    fn unknown_answer_at_the_erase_prompt_names_the_options() {
        let mut cmd = MirrorCommand::new(Vec::new(), Vec::new(), Vec::new(), false);
        cmd.step = Step::AskErase { p1: glam::DVec3::ZERO, p2: glam::DVec3::X };
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown erase answer is refused with a message");
        };
        assert!(message.contains("erase") && message.contains("keep"), "{message}");
        assert!(matches!(cmd.step, Step::AskErase { .. }));
    }
}

#[cfg(test)]
mod second_point_tests {
    use super::*;

    /// A second mirror point equal to the first has no mirror plane. It is refused
    /// with a message and the prompt stays at the second point; a real line goes on
    /// to the erase question.
    #[test]
    fn a_second_point_equal_to_the_first_is_refused_and_the_prompt_stays() {
        let mut cmd = MirrorCommand::new(Vec::new(), Vec::new(), Vec::new(), false);
        assert!(matches!(cmd.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        let result = cmd.on_point(DVec3::ZERO);
        let CmdResult::ReportError(message) = result else {
            panic!("a zero-length mirror line is refused with a message");
        };
        assert!(message.contains("second point"), "{message}");
        assert!(matches!(cmd.step, Step::P2(_)), "the second point is still asked for");
        assert!(matches!(cmd.on_point(DVec3::new(0.0, 5.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(cmd.step, Step::AskErase { .. }));
    }
}

#[cfg(test)]
mod typed_point_tests {
    use super::*;

    /// At the first mirror point a coordinate is left to the app's point resolver.
    #[test]
    fn a_coordinate_at_the_first_mirror_point_is_left_to_the_point_resolver() {
        let mut cmd = MirrorCommand::new(Vec::new(), Vec::new(), Vec::new(), false);
        assert!(cmd.on_text_input("0,0").is_none());
    }
}
