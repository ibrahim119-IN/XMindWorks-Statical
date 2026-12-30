// Scale tool — ribbon definition + interactive command.
//
// Command:  SCALE (SC)
//   Requires at least one entity selected.
//   Step 1: pick base (scale center)
//   Step 2: specify scale factor — drag for a live preview (factor = cursor
//           distance from base) or type a factor. A live ghost of the
//           selection tracks the cursor from the first move onward.
//
//   Reference scaling: type `R` at step 2 to define the factor as
//   new-length / reference-length. The reference length may be typed or
//   measured between two points; the new length may be typed or measured
//   from the scale base.

use codec::Handle;
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, DynField, EntityTransform};
use crate::modules::draw::defaults;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

#[allow(dead_code)]
pub fn tool() -> ToolDef {
    ToolDef {
        id: "SCALE",
        label: "Scale",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/scale.svg")),
        event: ModuleEvent::Command("SCALE".to_string()),
    }
}

enum Step {
    Base,
    /// Default flow: factor is the cursor distance from `base`.
    Factor { base: DVec3 },
    /// Reference flow: waiting for the first of two independent points, or a
    /// typed reference length.
    RefFirst { base: DVec3 },
    /// Reference flow: measuring the reference length from `first`.
    RefSecond { base: DVec3, first: DVec3 },
    /// Reference flow: factor is `cursor_dist / ref_dist` from `base`.
    RefNew { base: DVec3, ref_dist: f64 },
}

pub struct ScaleCommand {
    handles: Vec<Handle>,
    wire_models: Vec<WireModel>,
    step: Step,
    default_factor: f64,
    /// The Copy option: the originals stay and one scaled copy is added.
    copy: bool,
}

impl ScaleCommand {
    pub fn new(handles: Vec<Handle>, wire_models: Vec<WireModel>) -> Self {
        Self {
            handles,
            wire_models,
            step: Step::Base,
            default_factor: defaults::get_scale_factor(),
            copy: false,
        }
    }

    /// Commit a uniform scale about `base` and end the command. With Copy the
    /// originals stay and the scaled copy is added as one undo step.
    fn commit(&self, base: DVec3, factor: f64) -> CmdResult {
        defaults::set_scale_factor(factor);
        let transform = EntityTransform::Scale {
            center: base,
            factor,
        };
        if self.copy {
            CmdResult::BatchCopy(self.handles.clone(), vec![transform])
        } else {
            CmdResult::TransformSelected(self.handles.clone(), transform)
        }
    }
}

impl CadCommand for ScaleCommand {
    fn name(&self) -> &'static str {
        "SCALE"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Base => t!(
                "SCALE  Specify base point  [%{count} objects]:",
                count = self.handles.len()
            )
            .into_owned(),
            Step::Factor { .. } => {
                let f = format!("{:.4}", self.default_factor);
                t!(
                    "SCALE  Specify scale factor  [Copy/Reference]  <%{f}>:",
                    f = f
                )
                .into_owned()
            }
            Step::RefFirst { .. } => {
                t!("SCALE  Specify first reference point or type reference length:").into_owned()
            }
            Step::RefSecond { .. } => {
                t!("SCALE  Specify second reference point:").into_owned()
            }
            Step::RefNew { ref_dist, .. } => {
                let d = format!("{:.3}", ref_dist);
                t!(
                    "SCALE  Specify new length from base or type a length  [ref=%{d}]:",
                    d = d
                )
                .into_owned()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match &self.step {
            // Copy and reference scaling are only offered at the factor step.
            Step::Factor { .. } => vec![
                CmdOption::new(t!("Copy").as_ref(), "C"),
                CmdOption::new(t!("Reference").as_ref(), "R"),
            ],
            _ => vec![],
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            Step::Base => {
                self.step = Step::Factor { base: pt };
                CmdResult::NeedPoint
            }
            Step::Factor { base } => {
                let base = *base;
                let factor = base.distance(pt);
                if factor <= f64::EPSILON {
                    return CmdResult::NeedPoint;
                }
                self.commit(base, factor)
            }
            Step::RefFirst { base } => {
                let base = *base;
                self.step = Step::RefSecond { base, first: pt };
                CmdResult::NeedPoint
            }
            Step::RefSecond { base, first } => {
                let base = *base;
                let ref_dist = first.distance(pt);
                if ref_dist <= f64::EPSILON {
                    return CmdResult::NeedPoint;
                }
                self.step = Step::RefNew { base, ref_dist };
                CmdResult::NeedPoint
            }
            Step::RefNew { base, ref_dist } => {
                let base = *base;
                let new_dist = base.distance(pt);
                if new_dist <= f64::EPSILON {
                    return CmdResult::NeedPoint;
                }
                self.commit(base, new_dist / *ref_dist)
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        // Enter at the factor step accepts the stored default factor.
        if let Step::Factor { base } = &self.step {
            let base = *base;
            return self.commit(base, self.default_factor);
        }
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let t = text.trim();
        match &self.step {
            Step::Factor { base } => {
                let base = *base;
                // `R` / `Reference` switches to reference scaling.
                let low = t.to_ascii_lowercase();
                if low == "r" || low == "reference" {
                    self.step = Step::RefFirst { base };
                    return Some(CmdResult::NeedPoint);
                }
                if low == "c" || low == "copy" {
                    self.copy = true;
                    return Some(CmdResult::NeedPoint);
                }
                let factor = crate::entities::common::parse_typed_length(t)?;
                (factor.is_finite() && factor > 0.0).then(|| self.commit(base, factor))
            }
            Step::RefFirst { base } => {
                let base = *base;
                let ref_dist = crate::entities::common::parse_typed_length(t)?;
                if ref_dist.is_finite() && ref_dist > 0.0 {
                    self.step = Step::RefNew { base, ref_dist };
                    return Some(CmdResult::NeedPoint);
                }
                None
            }
            Step::RefSecond { .. } => None,
            Step::RefNew { base, ref_dist } => {
                let (base, ref_dist) = (*base, *ref_dist);
                let new_len = crate::entities::common::parse_typed_length(t)?;
                let factor = new_len / ref_dist;
                (factor.is_finite() && factor > 0.0).then(|| self.commit(base, factor))
            }
            Step::Base => None,
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        let (base, factor): (DVec3, f64) = match &self.step {
            // Default flow: scale live by cursor distance from the base.
            Step::Factor { base } => (*base, base.distance(pt).max(1e-6)),
            // Reference flow, new-length step: factor = cursor_dist / ref_dist.
            Step::RefNew { base, ref_dist } => (*base, base.distance(pt) / ref_dist),
            // The reference length is measured between two points independent
            // of the scale base.
            Step::RefSecond { first, .. } => {
                return vec![WireModel::solid_f64(
                    "rubber_band".into(),
                    vec![first.to_array(), pt.to_array()],
                    WireModel::PREVIEW,
                    false,
                )];
            }
            Step::Base | Step::RefFirst { .. } => return vec![],
        };
        let mut out: Vec<WireModel> = self
            .wire_models
            .iter()
            .map(|w| w.scaled(base, factor))
            .collect();
        out.push(WireModel::solid_f64(
            "rubber_band".into(),
            vec![base.to_array(), pt.to_array()],
            WireModel::PREVIEW,
            false,
        ));
        out
    }

    fn dyn_field(&self) -> DynField {
        match self.step {
            Step::Factor { .. } => DynField::Scalar,
            Step::RefFirst { .. } | Step::RefNew { .. } => DynField::Distance,
            _ => DynField::Point,
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        match self.step {
            Step::Factor { base } => Some(DynSpec {
                anchor: DynAnchor::Point(base),
                fields: vec![DynFieldSpec::new(DynRole::Factor)],
                guide: DynGuide::Radius,
                ref_point: None,
            }),
            Step::RefFirst { base } => Some(DynSpec {
                anchor: DynAnchor::Point(base),
                fields: vec![DynFieldSpec::new(DynRole::Distance)],
                guide: DynGuide::None,
                ref_point: None,
            }),
            Step::RefNew { base, .. } => Some(DynSpec {
                anchor: DynAnchor::Point(base),
                fields: vec![DynFieldSpec::new(DynRole::Distance)],
                guide: DynGuide::Radius,
                ref_point: None,
            }),
            _ => None,
        }
    }

    fn dyn_commit_as_text(&self) -> bool {
        matches!(
            self.step,
            Step::Factor { .. } | Step::RefFirst { .. } | Step::RefNew { .. }
        )
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        match self.step {
            Step::Factor { base } | Step::RefNew { base, .. } => Some(base.distance(cursor)),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_option_commits_one_scaled_copy_and_keeps_the_originals() {
        let mut command = ScaleCommand::new(vec![Handle::new(1)], vec![]);
        command.on_point(DVec3::ZERO);
        assert!(matches!(command.on_text_input("C"), Some(CmdResult::NeedPoint)));
        match command.on_text_input("2") {
            Some(CmdResult::BatchCopy(handles, transforms)) => {
                assert_eq!(handles, vec![Handle::new(1)]);
                assert_eq!(transforms.len(), 1);
                assert!(matches!(
                    transforms[0],
                    EntityTransform::Scale { factor, .. } if (factor - 2.0).abs() < 1e-12
                ));
            }
            _ => panic!("SCALE Copy should add one scaled copy and keep the originals"),
        }
    }

    #[test]
    fn copy_option_carries_through_reference_scaling() {
        let mut command = ScaleCommand::new(vec![Handle::new(1)], vec![]);
        command.on_point(DVec3::ZERO);
        assert!(matches!(command.on_text_input("C"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("R"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("4"), Some(CmdResult::NeedPoint)));
        match command.on_text_input("2") {
            Some(CmdResult::BatchCopy(_, transforms)) => {
                assert!(matches!(
                    transforms[0],
                    EntityTransform::Scale { factor, .. } if (factor - 0.5).abs() < 1e-12
                ));
            }
            _ => panic!("Reference scaling with Copy should add one copy"),
        }
    }

    #[test]
    fn copy_option_is_offered_with_reference_at_the_factor_step() {
        let mut command = ScaleCommand::new(vec![Handle::new(1)], vec![]);
        command.on_point(DVec3::ZERO);
        let keywords: Vec<String> = command.options().into_iter().map(|o| o.keyword).collect();
        assert_eq!(keywords, ["C", "R"]);
    }
}
