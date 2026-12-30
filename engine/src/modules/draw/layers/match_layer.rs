// Match Layer tool — ribbon definition + CadCommand implementation.

use crate::modules::{IconKind, ModuleEvent, ToolDef};

pub fn tool() -> ToolDef {
    ToolDef {
        id: "LAYMATCH",
        label: "Match Layer",
        icon: IconKind::Svg(include_bytes!(
            "../../../../assets/icons/layers/laymatch.svg"
        )),
        event: ModuleEvent::Command("LAYMATCH".to_string()),
    }
}

// ── CadCommand implementation ─────────────────────────────────────────────

use codec::Handle;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::scene::model::wire_model::WireModel;

pub struct LayMatchCommand {
    dest_handles: Vec<Handle>,
    selecting: bool,
    by_name: bool,
    layers: Vec<String>,
    picked_layer: Option<String>,
}

impl LayMatchCommand {
    pub fn new(dest: Vec<Handle>, layers: Vec<String>) -> Self {
        Self {
            selecting: dest.is_empty(),
            dest_handles: dest,
            by_name: false,
            layers,
            picked_layer: None,
        }
    }

    fn apply(&mut self, layer: String) -> CmdResult {
        CmdResult::MatchLayerName {
            layer,
            handles: std::mem::take(&mut self.dest_handles),
        }
    }
}

impl CadCommand for LayMatchCommand {
    fn name(&self) -> &'static str {
        "LAYMATCH"
    }

    fn prompt(&self) -> String {
        if self.selecting {
            crate::t!("LAYMATCH  Select objects to be changed:").into_owned()
        } else if self.by_name {
            crate::t!("LAYMATCH  Enter layer name:").into_owned()
        } else {
            crate::t!("LAYMATCH  Select object on destination layer or [Name]:").into_owned()
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.selecting
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if self.selecting {
            self.dest_handles = handles;
        }
        CmdResult::NeedPoint
    }

    fn selection_gather_set(&self) -> Option<Vec<Handle>> {
        self.selecting.then(|| self.dest_handles.clone())
    }

    fn needs_entity_pick(&self) -> bool {
        !self.selecting && !self.by_name
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: codec::EntityType) {
        self.picked_layer = Some(entity.common().layer.clone());
    }

    fn on_entity_pick(&mut self, _handle: Handle, _pt: DVec3) -> CmdResult {
        match self.picked_layer.take() {
            Some(layer) => self.apply(layer),
            None => CmdResult::NeedPoint,
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.needs_entity_pick() {
            vec![CmdOption::new("Name", "N")]
        } else {
            Vec::new()
        }
    }

    fn input_kind(&self) -> InputKind {
        if self.by_name {
            InputKind::FreeText
        } else {
            InputKind::Point
        }
    }

    fn wants_text_input(&self) -> bool {
        !self.selecting
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.needs_entity_pick()
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.by_name {
            return Some(
                match self
                    .layers
                    .iter()
                    .find(|layer| layer.eq_ignore_ascii_case(text.trim()))
                    .cloned()
                {
                    Some(layer) => self.apply(layer),
                    None => {
                        CmdResult::ReportError(format!("Layer \"{}\" does not exist.", text.trim()))
                    }
                },
            );
        }
        if self.needs_entity_pick()
            && matches!(text.trim().to_ascii_uppercase().as_str(), "N" | "NAME")
        {
            self.by_name = true;
            return Some(CmdResult::NeedPoint);
        }
        None
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> CmdResult {
        if self.selecting && !self.dest_handles.is_empty() {
            self.selecting = false;
            CmdResult::NeedPoint
        } else {
            CmdResult::Cancel
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_hover_entity(&mut self, _handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        vec![]
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["LAYMATCH", "LAYMCH"] });  // LayMatchCommand
