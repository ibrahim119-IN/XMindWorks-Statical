// DIMEDIT — edit dimension text, rotation, extension-line obliquing or home position.

use codec::Handle;
use glam::DVec3;

use crate::command::{
    CadCommand, CmdOption, CmdResult, DimensionEditOperation, InputKind,
};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::t;

pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/dim_edit.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "DIMEDIT",
        label: "Dim Edit",
        icon: ICON,
        event: ModuleEvent::Command("DIMEDIT".to_string()),
    }
}

enum Step {
    Choose,
    NewText,
    Rotate,
    Oblique,
    Select(DimensionEditOperation),
}

pub struct DimEditCommand {
    step: Step,
}

impl DimEditCommand {
    pub fn new() -> Self {
        Self { step: Step::Choose }
    }

    fn select(&mut self, operation: DimensionEditOperation) -> CmdResult {
        self.step = Step::Select(operation);
        CmdResult::NeedPoint
    }
}

impl CadCommand for DimEditCommand {
    fn name(&self) -> &'static str {
        "DIMEDIT"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Choose => {
                t!("DIMEDIT  Enter type of dimension editing [Home/New/Rotate/Oblique] <Home>:")
                    .into_owned()
            }
            Step::NewText => t!("DIMEDIT  Enter new dimension text <measured value>:").into_owned(),
            Step::Rotate => t!("DIMEDIT  Specify angle for dimension text:").into_owned(),
            Step::Oblique => {
                t!("DIMEDIT  Enter obliquing angle (press Enter for none):").into_owned()
            }
            Step::Select(_) => t!("DIMEDIT  Select objects:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        if !matches!(self.step, Step::Choose) {
            return Vec::new();
        }
        vec![
            CmdOption::new("Home", "HOME"),
            CmdOption::new("New", "NEW"),
            CmdOption::new("Rotate", "ROTATE"),
            CmdOption::new("Oblique", "OBLIQUE"),
        ]
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::NewText => InputKind::FreeText,
            Step::Select(_) => InputKind::Point,
            Step::Choose | Step::Rotate | Step::Oblique => InputKind::SingleToken,
        }
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.step, Step::Select(_))
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        let Step::Select(operation) = &self.step else {
            return CmdResult::Cancel;
        };
        if handles.is_empty() {
            CmdResult::Cancel
        } else {
            CmdResult::EditDimensions {
                handles,
                operation: operation.clone(),
            }
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let value = text.trim();
        let keyword = value.to_ascii_uppercase();
        match self.step {
            Step::Choose => match keyword.as_str() {
                "H" | "HOME" => Some(self.select(DimensionEditOperation::Home)),
                "N" | "NEW" => {
                    self.step = Step::NewText;
                    Some(CmdResult::NeedPoint)
                }
                "R" | "ROTATE" => {
                    self.step = Step::Rotate;
                    Some(CmdResult::NeedPoint)
                }
                "O" | "OBLIQUE" => {
                    self.step = Step::Oblique;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Step::NewText => Some(self.select(DimensionEditOperation::NewText(
                if value == "<>" { String::new() } else { text.to_string() },
            ))),
            // Angles are read in the drawing's AUNITS as directions (ANGBASE and
            // ANGDIR apply, as in AutoCAD); the operation carries world degrees.
            // A value that is not an angle is reported and the prompt asks again;
            // the obliquing angle is the extension lines' direction, checked
            // against each dimension's own line when it is applied.
            Step::Rotate => match crate::entities::common::parse_typed_direction(value) {
                Some(radians) => {
                    Some(self.select(DimensionEditOperation::Rotate(radians.to_degrees())))
                }
                None => Some(CmdResult::ReportError(
                    crate::tf!("\"{value}\" is not an angle.", value = value).into_owned(),
                )),
            },
            Step::Oblique => match crate::entities::common::parse_typed_direction(value)
                .map(f64::to_degrees)
                .filter(|degrees| degrees.is_finite())
            {
                Some(degrees) => Some(self.select(DimensionEditOperation::Oblique(Some(degrees)))),
                None => Some(CmdResult::ReportError(
                    crate::tf!("\"{value}\" is not an angle.", value = value).into_owned(),
                )),
            },
            Step::Select(_) => None,
        }
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Choose => self.select(DimensionEditOperation::Home),
            Step::NewText => self.select(DimensionEditOperation::NewText(String::new())),
            Step::Oblique => self.select(DimensionEditOperation::Oblique(None)),
            Step::Rotate | Step::Select(_) => CmdResult::Cancel,
        }
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["DIMEDIT"] });

#[cfg(test)]
mod angle_unit_tests {
    use super::*;

    fn grads() {
        let mut context = crate::entities::common::UnitContext::default();
        context.aunits = 2;
        crate::entities::common::set_unit_context(context);
    }

    // DIMEDIT ROTATE and OBLIQUE read their angle in the drawing's AUNITS:
    // 100 grads is a quarter turn and 50 grads is 45 degrees.
    #[test]
    fn typed_rotate_and_oblique_angles_follow_aunits() {
        grads();
        let mut rotate = DimEditCommand::new();
        let _ = rotate.on_text_input("R");
        let _ = rotate.on_text_input("100");
        let CmdResult::EditDimensions {
            operation: DimensionEditOperation::Rotate(degrees),
            ..
        } = rotate.on_selection_complete(vec![Handle::new(1)])
        else {
            panic!("ROTATE applies to the selection")
        };
        assert!((degrees - 90.0).abs() < 1e-9, "rotation {degrees} degrees");

        let mut oblique = DimEditCommand::new();
        let _ = oblique.on_text_input("O");
        let _ = oblique.on_text_input("50");
        let CmdResult::EditDimensions {
            operation: DimensionEditOperation::Oblique(Some(degrees)),
            ..
        } = oblique.on_selection_complete(vec![Handle::new(1)])
        else {
            panic!("OBLIQUE applies to the selection")
        };
        assert!((degrees - 45.0).abs() < 1e-9, "obliquing {degrees} degrees");
    }

    // Invalid rotation and parallel extension lines are reported and asked again.
    #[test]
    fn invalid_typed_angles_are_reported_and_asked_again() {
        grads();
        let mut rotate = DimEditCommand::new();
        let _ = rotate.on_text_input("R");
        match rotate.on_text_input("abc") {
            Some(CmdResult::ReportError(message)) => {
                assert!(message.contains("abc"), "{message}");
            }
            _ => panic!("a rotation that is not an angle is reported"),
        }
        assert!(matches!(
            rotate.on_text_input("100"),
            Some(CmdResult::NeedPoint)
        ));

        let mut oblique = DimEditCommand::new();
        let _ = oblique.on_text_input("O");
        assert!(matches!(
            oblique.on_text_input("xyz"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(
            oblique.on_text_input("30"),
            Some(CmdResult::NeedPoint)
        ));
    }
}
