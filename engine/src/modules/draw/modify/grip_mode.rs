// Grip command modes (AutoCAD): MOVE, ROTATE, SCALE and MIRROR run from a hot
// grip, which is their base point.
//
// The grip owner (`app::update::grip_mode`) starts, cycles and ends these
// modes. This command runs the existing MOVE, ROTATE, SCALE and MIRROR commands
// unchanged, so their constructions and previews are the ones the commands use.
// It adds only what a grip mode does on top of them: the grip prompts and
// options (Base point, Copy, Undo, Reference, eXit), multiple copies (one undo
// step each), and the MIRROR erase answer, which a grip mirror gives without
// asking: the originals flip in place, or stay with Copy.

use codec::Handle;
use glam::DVec3;

use super::mirror::MirrorCommand;
use super::rotate::RotateCommand;
use super::scale::ScaleCommand;
use super::translate::MoveCommand;
use crate::command::{CadCommand, CmdOption, CmdResult, DynField, DynSpec, WorkingPlane};
use crate::scene::model::wire_model::WireModel;
use crate::t;

/// A transform a hot grip runs as a command.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GripCommandMode {
    Move,
    Rotate,
    Scale,
    Mirror,
}

impl GripCommandMode {
    /// The mode's name, as its prompt header shows it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Move => "MOVE",
            Self::Rotate => "ROTATE",
            Self::Scale => "SCALE",
            Self::Mirror => "MIRROR",
        }
    }

    /// Rotate and Scale offer a Reference option.
    pub fn has_reference(self) -> bool {
        matches!(self, Self::Rotate | Self::Scale)
    }

    /// The mode a typed word selects: its first two letters or its whole name.
    pub fn from_keyword(word: &str) -> Option<Self> {
        [Self::Move, Self::Rotate, Self::Scale, Self::Mirror]
            .into_iter()
            .find(|mode| keyword_names(word, mode.name()))
    }

    /// The prompt of the mode's point step, after its header line.
    fn main_prompt(self) -> String {
        match self {
            Self::Move => t!("Specify move point or [Base point/Copy/Undo/eXit]:").into_owned(),
            Self::Rotate => {
                t!("Specify rotation angle or [Base point/Copy/Undo/Reference/eXit]:").into_owned()
            }
            Self::Scale => {
                t!("Specify scale factor or [Base point/Copy/Undo/Reference/eXit]:").into_owned()
            }
            Self::Mirror => t!("Specify second point or [Base point/Copy/Undo/eXit]:").into_owned(),
        }
    }
}

/// Whether a typed word names `name`: at least its first two letters, or the
/// whole name, in any case. `ST` names STRETCH, `MO` MOVE, `SC` SCALE.
pub fn keyword_names(word: &str, name: &str) -> bool {
    let word = word.trim().to_ascii_uppercase();
    word.len() >= 2 && name.starts_with(word.as_str())
}

/// The objects a grip mode works on, with their preview ghosts, in the form the
/// MOVE, ROTATE, SCALE and MIRROR commands take them.
#[derive(Clone)]
pub struct GripModeSource {
    pub handles: Vec<Handle>,
    pub wires: Vec<WireModel>,
    pub text_ghosts: Vec<(WireModel, DVec3)>,
    pub mirror_text: bool,
}

/// A MOVE, ROTATE, SCALE or MIRROR command run from a hot grip.
pub struct GripModeCommand {
    mode: GripCommandMode,
    source: GripModeSource,
    plane: WorkingPlane,
    /// The hot grip's world point, or the point the Base point option set.
    base: DVec3,
    /// Copy is on: each placement adds a copy and the mode carries on.
    copy: bool,
    /// Copies this run of the mode has placed, which Undo takes back.
    copies: usize,
    /// The Base point option is waiting for its point.
    awaiting_base: bool,
    /// The Reference option is running; the inner command prompts for it.
    reference: bool,
    /// The existing command the mode runs, past its base point.
    inner: Box<dyn CadCommand>,
}

impl GripModeCommand {
    /// Starts the mode from `base`, the hot grip, so the command waits at its
    /// second point.
    pub fn new(
        mode: GripCommandMode,
        source: GripModeSource,
        base: DVec3,
        copy: bool,
        plane: WorkingPlane,
    ) -> Self {
        let inner = Self::build_inner(mode, &source, plane, base);
        Self {
            mode,
            source,
            plane,
            base,
            copy,
            copies: 0,
            awaiting_base: false,
            reference: false,
            inner,
        }
    }

    fn build_inner(
        mode: GripCommandMode,
        source: &GripModeSource,
        plane: WorkingPlane,
        base: DVec3,
    ) -> Box<dyn CadCommand> {
        let mut inner: Box<dyn CadCommand> = match mode {
            GripCommandMode::Move => Box::new(MoveCommand::new(
                source.handles.clone(),
                source.wires.clone(),
            )),
            GripCommandMode::Rotate => Box::new(RotateCommand::new(
                source.handles.clone(),
                source.wires.clone(),
            )),
            GripCommandMode::Scale => Box::new(ScaleCommand::new(
                source.handles.clone(),
                source.wires.clone(),
            )),
            GripCommandMode::Mirror => Box::new(MirrorCommand::new(
                source.handles.clone(),
                source.wires.clone(),
                source.text_ghosts.clone(),
                source.mirror_text,
            )),
        };
        inner.set_working_plane(plane);
        let opened = inner.on_point(base);
        debug_assert!(matches!(opened, CmdResult::NeedPoint));
        inner
    }

    /// Starts the inner command again at the current base point, after a copy
    /// or a new base point.
    fn rebuild(&mut self) {
        self.inner = Self::build_inner(self.mode, &self.source, self.plane, self.base);
        self.reference = false;
    }

    pub fn mode(&self) -> GripCommandMode {
        self.mode
    }

    pub fn source(&self) -> &GripModeSource {
        &self.source
    }

    pub fn base(&self) -> DVec3 {
        self.base
    }

    pub fn plane(&self) -> WorkingPlane {
        self.plane
    }

    pub fn copy(&self) -> bool {
        self.copy
    }

    pub fn enable_copy(&mut self) {
        self.copy = true;
    }

    pub fn copies(&self) -> usize {
        self.copies
    }

    /// Passes a placement on. With Copy on the originals stay: the placement
    /// becomes one copy in the grip session and the mode waits again from the same
    /// base point.
    fn finish(&mut self, result: CmdResult) -> CmdResult {
        match result {
            CmdResult::TransformSelected(handles, transform) if self.copy => {
                self.copies += 1;
                self.rebuild();
                CmdResult::CopySelected(handles, transform)
            }
            CmdResult::BatchCopy(handles, mut transforms) if self.copy && transforms.len() == 1 => {
                self.copies += 1;
                self.rebuild();
                CmdResult::CopySelected(handles, transforms.remove(0))
            }
            other => other,
        }
    }

    /// A grip mirror does not ask the erase question: with Copy the originals
    /// stay, otherwise they are flipped in place.
    fn answer_mirror_erase(&mut self) -> CmdResult {
        let answer = if self.copy { "N" } else { "Y" };
        self.inner.on_text_input(answer).unwrap_or_else(|| {
            CmdResult::ReportError(t!("MIRROR: the mirror line was not accepted.").into_owned())
        })
    }

    /// Undo takes back the last copy this run placed. Before a copy there is
    /// nothing of this mode to take back.
    fn undo_copy(&mut self) -> CmdResult {
        if self.copies == 0 {
            return CmdResult::NeedPoint;
        }
        self.copies -= 1;
        CmdResult::UndoDocument
    }
}

impl CadCommand for GripModeCommand {
    fn name(&self) -> &'static str {
        self.mode.name()
    }

    fn prompt(&self) -> String {
        let header = if self.copy {
            format!("** {} (multiple) **", self.mode.name())
        } else {
            format!("** {} **", self.mode.name())
        };
        let body = if self.awaiting_base {
            t!("Specify base point:").into_owned()
        } else if self.reference {
            self.inner.prompt()
        } else {
            self.mode.main_prompt()
        };
        format!("{header}\n{body}")
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.awaiting_base || self.reference {
            return Vec::new();
        }
        let mut options = vec![
            CmdOption::new("Base point", "B"),
            CmdOption::new("Copy", "C"),
            CmdOption::new("Undo", "U"),
        ];
        if self.mode.has_reference() {
            options.push(CmdOption::new("Reference", "R"));
        }
        options.push(CmdOption::new("eXit", "X"));
        options
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
        self.inner.set_working_plane(plane);
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.awaiting_base {
            self.awaiting_base = false;
            self.base = pt;
            self.rebuild();
            return CmdResult::NeedPoint;
        }
        let result = self.inner.on_point(pt);
        let result =
            if self.mode == GripCommandMode::Mirror && matches!(result, CmdResult::NeedPoint) {
                self.answer_mirror_erase()
            } else {
                result
            };
        self.finish(result)
    }

    /// Enter ends multiple-copy placement; otherwise the grip owner cycles modes.
    fn on_enter(&mut self) -> CmdResult {
        if self.copy { CmdResult::Cancel } else { CmdResult::NeedPoint }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn point_step_accepts_keywords(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "B" | "BASE" => {
                self.awaiting_base = true;
                Some(CmdResult::NeedPoint)
            }
            "C" | "COPY" => {
                self.copy = !self.copy;
                Some(CmdResult::NeedPoint)
            }
            "U" | "UNDO" => Some(self.undo_copy()),
            "X" | "EXIT" => Some(CmdResult::Cancel),
            "R" | "REFERENCE" if self.mode.has_reference() && !self.awaiting_base => {
                let result = self.inner.on_text_input("R");
                self.reference = true;
                result.map(|result| self.finish(result))
            }
            _ if self.awaiting_base => None,
            _ => {
                let result = self.inner.on_text_input(text)?;
                Some(self.finish(result))
            }
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        (self.copies > 0).then(|| self.undo_copy())
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        if self.awaiting_base {
            return Vec::new();
        }
        self.inner.on_preview_wires(pt)
    }

    fn dyn_field(&self) -> DynField {
        if self.awaiting_base {
            DynField::Point
        } else {
            self.inner.dyn_field()
        }
    }

    fn dyn_spec(&self) -> Option<DynSpec> {
        if self.awaiting_base {
            None
        } else {
            self.inner.dyn_spec()
        }
    }

    fn dyn_commit_as_text(&self) -> bool {
        !self.awaiting_base && self.inner.dyn_commit_as_text()
    }

    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        if self.awaiting_base {
            None
        } else {
            self.inner.on_text_preview(text)
        }
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        if self.awaiting_base {
            None
        } else {
            self.inner.dyn_live_value(cursor)
        }
    }

    fn dyn_label_point(&self, cursor: DVec3) -> Option<DVec3> {
        if self.awaiting_base {
            None
        } else {
            self.inner.dyn_label_point(cursor)
        }
    }

    fn grip_mode_command(&self) -> Option<&GripModeCommand> {
        Some(self)
    }

    fn grip_mode_command_mut(&mut self) -> Option<&mut GripModeCommand> {
        Some(self)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::EntityTransform;

    fn source(handles: Vec<Handle>) -> GripModeSource {
        GripModeSource {
            handles,
            wires: Vec::new(),
            text_ghosts: Vec::new(),
            mirror_text: false,
        }
    }

    fn command(mode: GripCommandMode, base: DVec3, copy: bool) -> GripModeCommand {
        GripModeCommand::new(
            mode,
            source(vec![Handle::new(1)]),
            base,
            copy,
            WorkingPlane::default(),
        )
    }

    #[test]
    fn keywords_take_two_letters_or_the_whole_name() {
        assert_eq!(
            GripCommandMode::from_keyword("mo"),
            Some(GripCommandMode::Move)
        );
        assert_eq!(
            GripCommandMode::from_keyword("MOVE"),
            Some(GripCommandMode::Move)
        );
        assert_eq!(
            GripCommandMode::from_keyword("ro"),
            Some(GripCommandMode::Rotate)
        );
        assert_eq!(
            GripCommandMode::from_keyword("SC"),
            Some(GripCommandMode::Scale)
        );
        assert_eq!(
            GripCommandMode::from_keyword("mi"),
            Some(GripCommandMode::Mirror)
        );
        assert_eq!(GripCommandMode::from_keyword("m"), None);
        assert_eq!(GripCommandMode::from_keyword("mx"), None);
        assert_eq!(GripCommandMode::from_keyword("st"), None);
        assert!(keyword_names("st", "STRETCH"));
        assert!(!keyword_names("s", "STRETCH"));
    }

    #[test]
    fn move_starts_at_its_second_point_from_the_grip() {
        let mut cmd = command(GripCommandMode::Move, DVec3::new(1.0, 2.0, 0.0), false);
        assert_eq!(
            cmd.prompt(),
            "** MOVE **\nSpecify move point or [Base point/Copy/Undo/eXit]:"
        );
        match cmd.on_point(DVec3::new(4.0, 6.0, 0.0)) {
            CmdResult::TransformSelected(handles, EntityTransform::Translate(delta)) => {
                assert_eq!(handles, vec![Handle::new(1)]);
                assert_eq!(delta, DVec3::new(3.0, 4.0, 0.0));
            }
            _ => panic!("expected a move from the grip"),
        }
    }

    #[test]
    fn copy_stays_in_the_mode_and_undo_takes_back_the_last_copy() {
        let mut cmd = command(GripCommandMode::Move, DVec3::ZERO, false);
        assert!(matches!(cmd.on_text_input("c"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().starts_with("** MOVE (multiple) **"));
        assert!(matches!(
            cmd.on_point(DVec3::X),
            CmdResult::CopySelected(_, EntityTransform::Translate(_))
        ));
        assert_eq!(cmd.copies(), 1);
        assert!(matches!(
            cmd.on_text_input("U"),
            Some(CmdResult::UndoDocument)
        ));
        assert_eq!(cmd.copies(), 0);
        assert!(matches!(cmd.on_text_input("U"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("X"), Some(CmdResult::Cancel)));
    }

    #[test]
    fn base_point_option_takes_the_next_point_as_the_base() {
        let mut cmd = command(GripCommandMode::Move, DVec3::ZERO, false);
        assert!(matches!(cmd.on_text_input("B"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.prompt(), "** MOVE **\nSpecify base point:");
        assert!(cmd.options().is_empty());
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 10.0, 0.0)),
            CmdResult::NeedPoint
        ));
        match cmd.on_point(DVec3::new(12.0, 10.0, 0.0)) {
            CmdResult::TransformSelected(_, EntityTransform::Translate(delta)) => {
                assert_eq!(delta, DVec3::new(2.0, 0.0, 0.0));
            }
            _ => panic!("expected a move from the new base"),
        }
    }

    #[test]
    fn mirror_flips_the_originals_at_the_second_point_and_copies_with_copy() {
        let mut cmd = command(GripCommandMode::Mirror, DVec3::ZERO, false);
        match cmd.on_point(DVec3::new(0.0, 5.0, 0.0)) {
            CmdResult::TransformSelected(_, EntityTransform::Mirror { p1, p2, .. }) => {
                assert_eq!(p1, DVec3::ZERO);
                assert_eq!(p2, DVec3::new(0.0, 5.0, 0.0));
            }
            _ => panic!("expected the originals flipped in place"),
        }
        let mut copy = command(GripCommandMode::Mirror, DVec3::ZERO, true);
        assert!(matches!(
            copy.on_point(DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::CopySelected(_, EntityTransform::Mirror { .. })
        ));
        assert_eq!(copy.copies(), 1);
    }

    #[test]
    fn rotate_and_scale_offer_reference_and_move_do_not() {
        let keywords = |cmd: &GripModeCommand| -> Vec<String> {
            cmd.options().into_iter().map(|o| o.keyword).collect()
        };
        assert_eq!(
            keywords(&command(GripCommandMode::Move, DVec3::ZERO, false)),
            ["B", "C", "U", "X"]
        );
        assert_eq!(
            keywords(&command(GripCommandMode::Rotate, DVec3::ZERO, false)),
            ["B", "C", "U", "R", "X"]
        );
        assert_eq!(
            keywords(&command(GripCommandMode::Scale, DVec3::ZERO, false)),
            ["B", "C", "U", "R", "X"]
        );
    }
}
