// Match Properties tool — ribbon definition + CadCommand implementation.

use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "MATCHPROP",
        label: "Match",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/match_prop.svg")),
        event: ModuleEvent::Command("MATCHPROP".to_string()),
    }
}

// ── CadCommand implementation ─────────────────────────────────────────────

use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult};
use crate::entities::match_props::{MatchOpts, MatchProperty};
use crate::scene::model::wire_model::WireModel;
use crate::scene::Scene;

pub struct MatchPropCommand {
    /// Source handle; NULL until phase 1 is complete.
    src: Handle,
    /// What this run copies. Starts from the session choice and changes
    /// through the Settings step.
    opts: MatchOpts,
    /// Whether the Settings step is open. Picks wait until it is left.
    settings: bool,
}

impl MatchPropCommand {
    pub fn new(opts: MatchOpts) -> Self {
        Self {
            src: Handle::NULL,
            opts,
            settings: false,
        }
    }

    fn phase1_done(&self) -> bool {
        !self.src.is_null()
    }
}

impl CadCommand for MatchPropCommand {
    fn name(&self) -> &'static str {
        "MATCHPROP"
    }

    fn prompt(&self) -> String {
        if !self.phase1_done() {
            crate::t!("MATCHPROP  Select source object:").into_owned()
        } else if self.settings {
            let copied = keyword_list(MatchProperty::ALL.into_iter().filter(|p| self.opts.is_on(*p)));
            let skipped = keyword_list(MatchProperty::ALL.into_iter().filter(|p| !self.opts.is_on(*p)));
            format!(
                "{}\n{}",
                crate::t!("MATCHPROP  Settings: type a property to toggle, Enter to finish.")
                    .into_owned(),
                crate::tf!(
                    "Copied: {copied}. Not copied: {skipped}.",
                    copied = copied,
                    skipped = skipped
                )
                .into_owned()
            )
        } else {
            crate::t!("MATCHPROP  Select destination object(s) or [Settings]:").into_owned()
        }
    }

    // ── Phase 1: single entity pick ───────────────────────────────────────

    fn needs_entity_pick(&self) -> bool {
        !self.phase1_done()
    }

    fn entity_pick_includes_fills(&self) -> bool {
        !self.phase1_done()
    }

    fn entity_pick_highlights_hover(&self) -> bool {
        !self.phase1_done()
    }

    fn entity_pick_acquire_previews(&self, scene: &Scene, handle: Handle) -> Vec<WireModel> {
        if self.phase1_done() || handle.is_null() {
            return vec![];
        }
        scene.fill_hover_preview_wires(handle)
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint; // nothing hit, keep waiting
        }
        self.src = handle;
        CmdResult::NeedPoint // move to phase 2 (selection gathering)
    }

    // ── Phase 2: destination selection gathering ──────────────────────────

    fn is_selection_gathering(&self) -> bool {
        self.phase1_done() && !self.settings
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if handles.is_empty() || self.settings {
            return CmdResult::NeedPoint;
        }
        CmdResult::MatchProperties {
            dest: handles,
            src: self.src,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.settings {
            self.settings = false;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        self.phase1_done()
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if !self.phase1_done() {
            return None;
        }
        let word = text.trim().to_ascii_uppercase();
        if self.settings {
            return Some(match MatchProperty::from_keyword(&word) {
                Some(property) => {
                    self.opts.toggle(property);
                    CmdResult::SetMatchPropertySettings(self.opts)
                }
                None => {
                    let names = keyword_list(MatchProperty::ALL.into_iter());
                    CmdResult::ReportError(
                        crate::tf!(
                            "MATCHPROP: \"{word}\" is not a property. Use one of: {names}.",
                            word = word,
                            names = names
                        )
                        .into_owned(),
                    )
                }
            });
        }
        if matches!(word.as_str(), "S" | "SETTINGS") {
            self.settings = true;
            return Some(CmdResult::NeedPoint);
        }
        None
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.phase1_done() && !self.settings {
            vec![CmdOption::new("Settings", "S")]
        } else {
            Vec::new()
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_hover_entity(&mut self, _handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}


/// The settings words of `properties`, comma-separated; "-" when there are none.
fn keyword_list(properties: impl Iterator<Item = MatchProperty>) -> String {
    let words: Vec<&str> = properties.map(MatchProperty::keyword).collect();
    if words.is_empty() {
        "-".to_string()
    } else {
        words.join(", ")
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["MATCHPROP"] });  // MatchPropCommand
