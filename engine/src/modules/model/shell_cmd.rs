use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, ShellFaceAction};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShellStep {
    SolidEditOption,
    BodyOption,
    SelectSolid,
    RemoveFaces,
    AddFaces,
    Distance,
}

pub struct ShellCommand {
    entry_name: &'static str,
    step: ShellStep,
    target: Option<Handle>,
    actions: Vec<ShellFaceAction>,
    default_distance: f64,
}

impl ShellCommand {
    pub fn direct(target: Option<Handle>) -> Self {
        Self {
            entry_name: "SHELL",
            step: if target.is_some() {
                ShellStep::RemoveFaces
            } else {
                ShellStep::SelectSolid
            },
            target,
            actions: Vec::new(),
            default_distance: 1.0,
        }
    }

    pub fn solid_edit(target: Option<Handle>) -> Self {
        Self {
            entry_name: "SOLIDEDIT",
            step: ShellStep::SolidEditOption,
            target,
            actions: Vec::new(),
            default_distance: 1.0,
        }
    }

    fn finish(&mut self, distance: f64) -> CmdResult {
        let Some(handle) = self.target else {
            return CmdResult::Cancel;
        };
        CmdResult::SolidShell {
            handle,
            actions: std::mem::take(&mut self.actions),
            distance,
        }
    }

    fn undo_face_action(&mut self) -> CmdResult {
        self.actions.pop();
        CmdResult::NeedPoint
    }

    fn face_options(add: bool) -> Vec<CmdOption> {
        if add {
            vec![
                CmdOption::new("Undo", "UNDO"),
                CmdOption::new("Remove", "REMOVE"),
                CmdOption::new("ALL", "ALL"),
            ]
        } else {
            vec![
                CmdOption::new("Undo", "UNDO"),
                CmdOption::new("Add", "ADD"),
                CmdOption::new("ALL", "ALL"),
            ]
        }
    }
}

impl CadCommand for ShellCommand {
    fn name(&self) -> &'static str {
        self.entry_name
    }

    fn prompt(&self) -> String {
        match self.step {
            ShellStep::SolidEditOption => {
                crate::t!("Enter a solid editing option [Body/eXit]:").into_owned()
            }
            ShellStep::BodyOption => {
                crate::t!("Enter a body editing option [Shell/eXit]:").into_owned()
            }
            ShellStep::SelectSolid => crate::t!("Select a 3D solid:").into_owned(),
            ShellStep::RemoveFaces => {
                crate::t!("Select faces to remove [Undo/Add/ALL] <done>:").into_owned()
            }
            ShellStep::AddFaces => {
                crate::t!("Select faces to add [Undo/Remove/ALL] <done>:").into_owned()
            }
            ShellStep::Distance => crate::tf!(
                "Specify the shell offset distance <{:.3}>:",
                self.default_distance
            )
            .into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            ShellStep::SolidEditOption => vec![
                CmdOption::new("Body", "BODY"),
                CmdOption::new("eXit", "EXIT"),
            ],
            ShellStep::BodyOption => vec![
                CmdOption::new("Shell", "SHELL"),
                CmdOption::new("eXit", "EXIT"),
            ],
            ShellStep::RemoveFaces => Self::face_options(false),
            ShellStep::AddFaces => Self::face_options(true),
            _ => Vec::new(),
        }
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(
            self.step,
            ShellStep::SelectSolid | ShellStep::RemoveFaces | ShellStep::AddFaces
        )
    }

    /// A typed point at an object step reaches `on_point`, which refuses it with
    /// a message, rather than being dropped.
    fn takes_typed_points(&self) -> bool {
        matches!(
            self.step,
            ShellStep::SelectSolid | ShellStep::RemoveFaces | ShellStep::AddFaces
        )
    }

    fn entity_pick_includes_fills(&self) -> bool {
        true
    }

    fn entity_pick_uses_surface_point(&self) -> bool {
        true
    }

    fn entity_pick_highlights_hover(&self) -> bool {
        true
    }

    fn on_entity_pick(&mut self, handle: Handle, point: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match self.step {
            ShellStep::SelectSolid => {
                self.target = Some(handle);
                self.step = ShellStep::RemoveFaces;
            }
            ShellStep::RemoveFaces if self.target == Some(handle) => {
                self.actions.push(ShellFaceAction::Remove(point));
            }
            ShellStep::AddFaces if self.target == Some(handle) => {
                self.actions.push(ShellFaceAction::Add(point));
            }
            ShellStep::RemoveFaces | ShellStep::AddFaces => {
                return CmdResult::ReportError(
                    crate::t!("SHELL: pick a face of the solid being shelled.").into_owned(),
                );
            }
            ShellStep::SolidEditOption | ShellStep::BodyOption | ShellStep::Distance => {}
        }
        CmdResult::NeedPoint
    }

    /// A point that is not on an object at a step that needs an object is said
    /// to be refused, so the engineer knows it was not used.
    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        match self.step {
            ShellStep::SelectSolid => CmdResult::ReportError(
                crate::t!("SHELL: pick a solid with the pointer.").into_owned(),
            ),
            ShellStep::RemoveFaces => CmdResult::ReportError(
                crate::t!("SHELL: pick a face with the pointer, or U (Undo), A (Add) or ALL.")
                    .into_owned(),
            ),
            ShellStep::AddFaces => CmdResult::ReportError(
                crate::t!("SHELL: pick a face with the pointer, or U (Undo), R (Remove) or ALL.")
                    .into_owned(),
            ),
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let value = text.trim();
        let keyword = value.to_ascii_uppercase();
        let result = match self.step {
            ShellStep::SolidEditOption => match keyword.as_str() {
                "B" | "BODY" => {
                    self.step = ShellStep::BodyOption;
                    CmdResult::NeedPoint
                }
                "X" | "EXIT" => CmdResult::Cancel,
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("Enter B (Body) or X (eXit).").into_owned(),
                    ))
                }
            },
            ShellStep::BodyOption => match keyword.as_str() {
                "S" | "SHELL" => {
                    self.step = if self.target.is_some() {
                        ShellStep::RemoveFaces
                    } else {
                        ShellStep::SelectSolid
                    };
                    CmdResult::NeedPoint
                }
                "X" | "EXIT" => CmdResult::Cancel,
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("Enter S (Shell) or X (eXit).").into_owned(),
                    ))
                }
            },
            ShellStep::RemoveFaces => match keyword.as_str() {
                "U" | "UNDO" => return Some(self.undo_face_action()),
                "A" | "ADD" => {
                    self.step = ShellStep::AddFaces;
                    CmdResult::NeedPoint
                }
                "ALL" => {
                    self.actions.push(ShellFaceAction::RemoveAll);
                    CmdResult::NeedPoint
                }
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("Pick a face with the pointer, or U (Undo), A (Add) or ALL.")
                            .into_owned(),
                    ))
                }
            },
            ShellStep::AddFaces => match keyword.as_str() {
                "U" | "UNDO" => return Some(self.undo_face_action()),
                "R" | "REMOVE" => {
                    self.step = ShellStep::RemoveFaces;
                    CmdResult::NeedPoint
                }
                "ALL" => {
                    self.actions.push(ShellFaceAction::AddAll);
                    CmdResult::NeedPoint
                }
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("Pick a face with the pointer, or U (Undo), R (Remove) or ALL.")
                            .into_owned(),
                    ))
                }
            },
            ShellStep::Distance => {
                let Some(distance) = crate::entities::common::parse_typed_length(value) else {
                    return Some(CmdResult::ReportError(
                        crate::t!("A numeric shell offset distance is required.").into_owned(),
                    ));
                };
                if !distance.is_finite() || distance.abs() <= f64::EPSILON {
                    return Some(CmdResult::ReportError(
                        crate::t!("Value must be nonzero.").into_owned(),
                    ));
                }
                self.default_distance = distance;
                self.finish(distance)
            }
            // A typed point cannot name the solid under it, so it is refused, not dropped.
            ShellStep::SelectSolid => match keyword.as_str() {
                "X" | "EXIT" => CmdResult::Cancel,
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("SHELL: pick a solid with the pointer; a typed point does not select it.")
                            .into_owned(),
                    ))
                }
            },
        };
        Some(result)
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            ShellStep::RemoveFaces | ShellStep::AddFaces => {
                self.step = ShellStep::Distance;
                CmdResult::NeedPoint
            }
            ShellStep::Distance => self.finish(self.default_distance),
            _ => CmdResult::Cancel,
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        matches!(self.step, ShellStep::RemoveFaces | ShellStep::AddFaces)
            .then(|| self.undo_face_action())
    }

    fn input_kind(&self) -> InputKind {
        if matches!(self.step, ShellStep::SelectSolid) {
            InputKind::Point
        } else {
            InputKind::SingleToken
        }
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["SHELL", "SOLIDEDIT"]
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_shell_collects_face_edits_and_signed_distance() {
        let handle = Handle::new(42);
        let first = DVec3::new(1.0, 2.0, 3.0);
        let second = DVec3::new(4.0, 5.0, 6.0);
        let mut command = ShellCommand::direct(Some(handle));

        command.on_entity_pick(handle, first);
        command.on_text_input("ADD");
        command.on_entity_pick(handle, second);
        command.on_text_input("UNDO");
        command.on_text_input("ALL");
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));

        assert!(matches!(
            command.on_text_input("-0.5"),
            Some(CmdResult::SolidShell {
                handle: result_handle,
                actions,
                distance: -0.5,
            }) if result_handle == handle
                && actions == vec![ShellFaceAction::Remove(first), ShellFaceAction::AddAll]
        ));
    }

    /// A typed point at the solid step is refused with a message, never dropped.
    #[test]
    fn a_typed_point_at_the_solid_step_is_refused_with_a_message() {
        let mut command = ShellCommand::direct(None);
        assert!(command.takes_typed_points());
        assert!(matches!(
            command.on_text_input("1,2"),
            Some(CmdResult::ReportError(message)) if message.contains("pick a solid with the pointer")
        ));
        assert!(matches!(
            command.on_point(DVec3::new(1.0, 2.0, 0.0)),
            CmdResult::ReportError(_)
        ));
        assert!(matches!(command.step, ShellStep::SelectSolid));
    }

    /// At the face steps a pick of another object, or a typed point, is refused
    /// with a message that names what to pick.
    #[test]
    fn a_face_pick_of_another_object_is_refused_with_a_message() {
        let mut command = ShellCommand::direct(Some(Handle::new(42)));
        assert!(matches!(
            command.on_entity_pick(Handle::new(43), DVec3::ZERO),
            CmdResult::ReportError(message) if message.contains("pick a face of the solid being shelled")
        ));
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::ReportError(_)));
        assert!(matches!(command.step, ShellStep::RemoveFaces));
    }

    #[test]
    fn invalid_distance_keeps_the_distance_step_active() {
        let mut command = ShellCommand::direct(Some(Handle::new(7)));
        command.on_enter();

        assert!(matches!(
            command.on_text_input("zero"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(
            command.on_text_input("0.25"),
            Some(CmdResult::SolidShell { distance: 0.25, .. })
        ));
    }
}

#[cfg(test)]
mod distance_input_tests {
    use super::*;

    /// The offset reads a mixed number as the length prompts do.
    #[test]
    fn shell_offset_reads_a_mixed_number() {
        let mut command = ShellCommand::direct(Some(Handle::new(42)));
        command.step = ShellStep::Distance;
        assert!(
            matches!(
                command.on_text_input("1-1/2"),
                Some(CmdResult::SolidShell { distance, .. }) if distance == 1.5
            ),
            "1-1/2 is an offset of 1.5"
        );
    }
}
