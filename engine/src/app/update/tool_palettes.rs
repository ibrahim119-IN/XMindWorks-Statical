//! The Tool Palettes window on the app side: its messages, running a tool
//! (a block placed with its stored scale, rotation and layer; a hatch
//! started with its stored pattern; a command run as typed), the tools made
//! from the drawing's selection, a Design Center block dropped on a palette,
//! and the palettes file in the user profile.

use std::path::PathBuf;

use codec::EntityType;
use iced::Task;

use crate::app::settings::BlockInsertOptions;
use crate::app::tool_palette_store::{self as store, Tool, ToolKind, ToolPalette};
use crate::app::{Message, OpenCADStudio};
use crate::scene::model::hatch_patterns;
use crate::ui::window::design_center::{Category, DcItem, DcSource};
use crate::ui::window::tool_palettes::{ToolDraft, TpMsg};

/// The name a new palette gets: the first free `Palette N`.
fn new_palette_name(palettes: &[ToolPalette]) -> String {
    (1usize..)
        .map(|n| format!("Palette{n}"))
        .find(|c| !palettes.iter().any(|p| p.name.eq_ignore_ascii_case(c)))
        .unwrap_or_default()
}

/// `name`, or `name (2)`, `name (3)`, ... when a palette has it.
fn unique_palette_name(palettes: &[ToolPalette], name: &str) -> String {
    if !palettes.iter().any(|p| p.name.eq_ignore_ascii_case(name)) {
        return name.to_string();
    }
    (2usize..)
        .map(|n| format!("{name} ({n})"))
        .find(|c| !palettes.iter().any(|p| p.name.eq_ignore_ascii_case(c)))
        .unwrap_or_default()
}

#[cfg(test)]
#[path = "tool_palettes_tests.rs"]
mod tests;

impl OpenCADStudio {
    pub(super) fn on_tool_palette(&mut self, m: TpMsg) -> Task<Message> {
        match m {
            TpMsg::Select(i) => {
                if i < self.tool_palettes.palettes.len() {
                    self.tool_palettes.active = i;
                    self.tool_palettes.draft = None;
                }
            }
            TpMsg::NewPalette => {
                let name = new_palette_name(&self.tool_palettes.palettes);
                self.tool_palettes.palettes.push(ToolPalette {
                    name,
                    tools: Vec::new(),
                });
                self.tool_palettes.active = self.tool_palettes.palettes.len() - 1;
                self.tool_palettes.draft = None;
                self.save_tool_palettes();
            }
            TpMsg::DeletePalette(i) => {
                if i < self.tool_palettes.palettes.len() {
                    self.tool_palettes.palettes.remove(i);
                    self.tool_palettes.active = self
                        .tool_palettes
                        .active
                        .min(self.tool_palettes.palettes.len().saturating_sub(1));
                    self.tool_palettes.draft = None;
                    self.tool_palettes.renaming = None;
                    self.save_tool_palettes();
                }
            }
            TpMsg::RenameStart(i) => {
                if let Some(palette) = self.tool_palettes.palettes.get(i) {
                    self.tool_palettes.active = i;
                    self.tool_palettes.renaming = Some(palette.name.clone());
                }
            }
            TpMsg::RenameInput(text) => self.tool_palettes.renaming = Some(text),
            TpMsg::RenameCommit => {
                let Some(text) = self.tool_palettes.renaming.take() else {
                    return Task::none();
                };
                let name = text.trim().to_string();
                let active = self.tool_palettes.active;
                if name.is_empty() {
                    self.command_line
                        .push_error(crate::t!("A palette needs a name.").as_ref());
                    self.tool_palettes.renaming = Some(text);
                    return Task::none();
                }
                let taken = self
                    .tool_palettes
                    .palettes
                    .iter()
                    .enumerate()
                    .any(|(i, p)| i != active && p.name.eq_ignore_ascii_case(&name));
                if taken {
                    self.command_line
                        .push_error(&crate::tf!("A palette named \"{}\" already exists.", name));
                    self.tool_palettes.renaming = Some(text);
                    return Task::none();
                }
                if let Some(palette) = self.tool_palettes.palettes.get_mut(active) {
                    palette.name = name;
                }
                self.save_tool_palettes();
            }
            TpMsg::RenameCancel => self.tool_palettes.renaming = None,
            TpMsg::Activate(j) => return self.activate_tool(j),
            TpMsg::Properties(j) => {
                let active = self.tool_palettes.active;
                if let Some(tool) = self
                    .tool_palettes
                    .active_palette()
                    .and_then(|p| p.tools.get(j))
                {
                    self.tool_palettes.draft = Some(ToolDraft::of(active, j, tool));
                }
            }
            TpMsg::Delete(j) => {
                let active = self.tool_palettes.active;
                if let Some(palette) = self.tool_palettes.palettes.get_mut(active) {
                    if j < palette.tools.len() {
                        palette.tools.remove(j);
                        self.tool_palettes.draft = None;
                        self.save_tool_palettes();
                    }
                }
            }
            TpMsg::AddCommand => {
                if self.tool_palettes.palettes.is_empty() {
                    self.command_line
                        .push_error(crate::t!("Create a palette first (+).").as_ref());
                } else {
                    let kind = ToolKind::Command {
                        command: "LINE".to_string(),
                    };
                    let active = self.tool_palettes.active;
                    self.tool_palettes.draft = Some(ToolDraft::new_tool(active, kind, "Line"));
                }
            }
            TpMsg::AddSelected => self.add_selected_tool(),
            TpMsg::DropRelease => self.drop_design_center_on_palette(),
            TpMsg::EditField(k, text) => {
                if let Some(value) = self
                    .tool_palettes
                    .draft
                    .as_mut()
                    .and_then(|d| d.values.get_mut(k))
                {
                    *value = text;
                }
            }
            TpMsg::EditApply => self.apply_tool_draft(),
            TpMsg::EditCancel => self.tool_palettes.draft = None,
            TpMsg::Close => self.set_tool_palettes_palette(false),
        }
        Task::none()
    }

    /// Open or close the Tool Palettes window (docked on the right, expanded).
    pub(crate) fn set_tool_palettes_palette(&mut self, open: bool) {
        let id = crate::ui::dock::PanelId::ToolPalettes;
        self.show_tool_palettes = open;
        self.ribbon.set_tool_palettes(open);
        if open {
            if self.dock.location(id).is_none() {
                self.dock
                    .dock(id, crate::app::config::DockSide::Right, usize::MAX);
            }
            self.dock_expanded = Some(id);
            if let Some(error) = self.tool_palette_load_error.take() {
                self.command_line.push_error(&error);
            }
        } else if self.dock_expanded == Some(id) {
            self.dock_expanded = None;
        }
    }

    /// Write the palettes to the profile file. With no file (a profile that
    /// could not be read) nothing is written, so a broken file is not replaced;
    /// the change is reported as not kept.
    pub(crate) fn save_tool_palettes(&mut self) {
        let Some(path) = self.tool_palette_file.clone() else {
            self.command_line.push_error(
                crate::t!("Tool palettes are not saved: the palettes file could not be read (see TOOLPALETTES).")
                    .as_ref(),
            );
            return;
        };
        if let Err(e) = store::save(&path, &self.tool_palettes.palettes) {
            self.command_line
                .push_error(&crate::tf!("Tool palettes not saved: {}", e));
        }
    }

    /// Run the tool `j` of the active palette.
    fn activate_tool(&mut self, j: usize) -> Task<Message> {
        let Some(tool) = self
            .tool_palettes
            .active_palette()
            .and_then(|p| p.tools.get(j))
            .cloned()
        else {
            return Task::none();
        };
        match tool.kind {
            ToolKind::Command { command } => self.run_command_line(command.trim()),
            ToolKind::Hatch {
                pattern,
                scale,
                angle,
                layer,
            } => {
                self.start_hatch_tool(&pattern, scale, angle, &layer);
                Task::none()
            }
            ToolKind::Block {
                block,
                source,
                scale,
                rotation,
                layer,
            } => self.start_block_tool(&block, &source, scale, rotation, &layer),
        }
    }

    /// HATCH with the tool's pattern, scale, angle and layer.
    fn start_hatch_tool(&mut self, pattern: &str, scale: f64, angle: f64, layer: &str) {
        let name = pattern.trim();
        match hatch_patterns::resolve(name) {
            Ok(Some(_)) => {}
            Ok(None) => {
                self.command_line
                    .push_error(&crate::tf!("Unknown hatch pattern \"{}\".", name));
                return;
            }
            Err(error) => {
                self.command_line.push_error(&error.describe());
                return;
            }
        }
        let i = self.active_tab;
        let layer = layer.trim();
        if !layer.is_empty() && self.tabs[i].scene.document.layers.get(layer).is_none() {
            self.command_line
                .push_error(&crate::tf!("Layer \"{}\" is not in this drawing.", layer));
            return;
        }
        let mut settings =
            crate::modules::draw::draw::hatch::remembered_appearance(&self.tabs[i].scene.document);
        settings.pattern = Some(crate::modules::draw::draw::hatch::RememberedPattern {
            name: name.to_string(),
            angle: angle.to_radians(),
            scale,
            spacing: 1.0,
            double: false,
        });
        settings.layer = (!layer.is_empty()).then(|| layer.to_string());
        self.start_hatch_command_with(i, false, Some(settings));
    }

    /// Place block `block` with the tool's scale and rotation, on its layer.
    /// A block from another drawing is brought in first, as the Design Center
    /// does; a block this drawing already has keeps its definition.
    fn start_block_tool(
        &mut self,
        block: &str,
        source: &str,
        scale: [f64; 3],
        rotation: f64,
        layer: &str,
    ) -> Task<Message> {
        let i = self.active_tab;
        let layer = layer.trim();
        if !layer.is_empty() && self.tabs[i].scene.document.layers.get(layer).is_none() {
            self.command_line
                .push_error(&crate::tf!("Layer \"{}\" is not in this drawing.", layer));
            return Task::none();
        }
        let name = if source.trim().is_empty() {
            if !self.block_exists(block) {
                self.command_line
                    .push_error(&crate::tf!("Block \"{}\" is not in this drawing.", block));
                return Task::none();
            }
            block.to_string()
        } else {
            let item = DcItem {
                source: DcSource::File(PathBuf::from(source.trim())),
                category: Category::Blocks,
                name: block.to_string(),
            };
            match self.dc_block_for_insert(&item) {
                Ok(name) => name,
                Err(e) => {
                    self.command_line.push_error(&e);
                    return Task::none();
                }
            }
        };
        let options = BlockInsertOptions {
            insertion_point: true,
            scale: false,
            uniform: false,
            x: scale[0],
            y: scale[1],
            z: scale[2],
            rotation: false,
            angle: rotation,
            auto_placement: true,
            repeat: false,
            explode: false,
        };
        let layer = (!layer.is_empty()).then(|| layer.to_string());
        self.start_insert_with(&name, None, options, layer)
    }

    /// Check a tool before it is stored: a name, a usable pattern, a command.
    fn check_tool(tool: &Tool) -> Result<(), String> {
        match &tool.kind {
            ToolKind::Hatch { pattern, .. } => match hatch_patterns::resolve(pattern.trim()) {
                Ok(Some(_)) => Ok(()),
                Ok(None) => {
                    Err(crate::tf!("Unknown hatch pattern \"{}\".", pattern.trim()).into_owned())
                }
                Err(error) => Err(error.describe()),
            },
            ToolKind::Block { block, .. } if block.trim().is_empty() => {
                Err(crate::t!("Name the block of the tool.").into_owned())
            }
            ToolKind::Command { command } if command.trim().is_empty() => {
                Err(crate::t!("Give the command of the tool.").into_owned())
            }
            _ => Ok(()),
        }
    }

    /// Store the tool being edited (a new one is appended to its palette).
    fn apply_tool_draft(&mut self) {
        let Some(draft) = self.tool_palettes.draft.clone() else {
            return;
        };
        let tool = match draft.build() {
            Ok(tool) => tool,
            Err(e) => {
                self.command_line.push_error(&e);
                return;
            }
        };
        if let Err(e) = Self::check_tool(&tool) {
            self.command_line.push_error(&e);
            return;
        }
        let Some(palette) = self.tool_palettes.palettes.get_mut(draft.palette) else {
            self.tool_palettes.draft = None;
            return;
        };
        match draft.index {
            Some(j) if j < palette.tools.len() => palette.tools[j] = tool,
            _ => palette.tools.push(tool),
        }
        self.tool_palettes.draft = None;
        self.save_tool_palettes();
    }

    /// The tool made from the one object selected in the drawing: a block
    /// reference (its block, scale, rotation and layer) or a hatch (its pattern,
    /// scale, angle and layer). It opens in the editor to be named.
    fn add_selected_tool(&mut self) {
        if self.tool_palettes.palettes.is_empty() {
            self.command_line
                .push_error(crate::t!("Create a palette first (+).").as_ref());
            return;
        }
        let i = self.active_tab;
        let selected: Vec<codec::types::Handle> = self.tabs[i]
            .scene
            .selected_entities()
            .into_iter()
            .map(|(handle, _)| handle)
            .collect();
        let entity = match selected.as_slice() {
            [handle] => self.tabs[i].scene.document.get_entity(*handle).cloned(),
            _ => None,
        };
        let (name, kind) = match entity {
            Some(EntityType::Insert(insert)) => (
                insert.block_name.clone(),
                ToolKind::Block {
                    block: insert.block_name.clone(),
                    source: String::new(),
                    scale: [insert.x_scale(), insert.y_scale(), insert.z_scale()],
                    rotation: insert.rotation.to_degrees(),
                    layer: insert.common.layer.clone(),
                },
            ),
            Some(EntityType::Hatch(hatch)) => (
                hatch.pattern.name.clone(),
                ToolKind::Hatch {
                    pattern: hatch.pattern.name.clone(),
                    scale: hatch.pattern_scale,
                    angle: hatch.pattern_angle.to_degrees(),
                    layer: hatch.common.layer.clone(),
                },
            ),
            _ => {
                self.command_line.push_error(
                    crate::t!("Select one block reference or one hatch to make a tool.").as_ref(),
                );
                return;
            }
        };
        let active = self.tool_palettes.active;
        self.tool_palettes.draft = Some(ToolDraft::new_tool(active, kind, &name));
    }

    /// A block dragged from the Design Center onto a palette becomes a block
    /// tool on the active palette.
    fn drop_design_center_on_palette(&mut self) {
        let Some(item) = self.take_design_center_drop() else {
            return;
        };
        if item.category != Category::Blocks {
            self.command_line.push_info(
                crate::t!("Only blocks can be dropped on a tool palette. Use Create Tool Palette for a drawing.").as_ref(),
            );
            return;
        }
        if self.tool_palettes.palettes.is_empty() {
            self.command_line
                .push_error(crate::t!("Create a palette first (+).").as_ref());
            return;
        }
        let Some(source) = self.design_center_block_source(&item.source) else {
            return;
        };
        let tool = Tool {
            name: item.name.clone(),
            description: String::new(),
            kind: ToolKind::Block {
                block: item.name.clone(),
                source,
                scale: [1.0; 3],
                rotation: 0.0,
                layer: String::new(),
            },
        };
        let active = self.tool_palettes.active;
        if let Some(palette) = self.tool_palettes.palettes.get_mut(active) {
            palette.tools.push(tool);
        }
        self.save_tool_palettes();
    }

    /// The `source` a block tool stores for a Design Center source: `""` for
    /// the active drawing, else the drawing's file. An unsaved drawing that is
    /// not active has no file to refer to, and is reported.
    fn design_center_block_source(&mut self, source: &DcSource) -> Option<String> {
        if self.dc_is_active(source) {
            return Some(String::new());
        }
        match source {
            DcSource::File(path) => Some(path.display().to_string()),
            DcSource::Open(id) => match self
                .tabs
                .iter()
                .find(|t| t.id == *id)
                .and_then(|t| t.current_path.clone())
            {
                Some(path) => Some(path.display().to_string()),
                None => {
                    self.command_line.push_error(
                        crate::t!("Save that drawing first: a tool refers to a drawing file.")
                            .as_ref(),
                    );
                    None
                }
            },
        }
    }

    /// A new palette of the blocks of a Design Center drawing: one block tool
    /// per block, named for the drawing.
    pub(super) fn create_tool_palette_from(&mut self, source: DcSource) -> Task<Message> {
        let summary = match self.dc_summary_of(&source) {
            Ok(summary) => summary,
            Err(e) => {
                self.command_line.push_error(&e);
                return Task::none();
            }
        };
        if summary.blocks.is_empty() {
            self.command_line
                .push_error(crate::t!("This drawing has no blocks.").as_ref());
            return Task::none();
        }
        let Some(file_source) = self.design_center_block_source(&source) else {
            return Task::none();
        };
        let label = self.design_center_label(&source);
        let tools: Vec<Tool> = summary
            .blocks
            .iter()
            .map(|block| Tool {
                name: block.name.clone(),
                description: format!("Block from {label}"),
                kind: ToolKind::Block {
                    block: block.name.clone(),
                    source: file_source.clone(),
                    scale: [1.0; 3],
                    rotation: 0.0,
                    layer: String::new(),
                },
            })
            .collect();
        let count = tools.len();
        let name = unique_palette_name(&self.tool_palettes.palettes, &label);
        self.tool_palettes
            .palettes
            .push(ToolPalette { name, tools });
        self.tool_palettes.active = self.tool_palettes.palettes.len() - 1;
        self.tool_palettes.draft = None;
        self.save_tool_palettes();
        self.command_line.push_output(&crate::tf!(
            "Tool palette created with {} block tool(s).",
            count
        ));
        Task::none()
    }

    /// The name a Design Center source shows: the file's name, or the open tab's title.
    fn design_center_label(&self, source: &DcSource) -> String {
        match source {
            DcSource::File(path) => crate::ui::window::design_center::drawing_label(path),
            DcSource::Open(id) => self
                .tabs
                .iter()
                .find(|t| t.id == *id)
                .map(|t| t.tab_title.clone())
                .unwrap_or_default(),
        }
    }
}
