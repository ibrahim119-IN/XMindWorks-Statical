//! Starts the structural drafting tools (S1-B: COLUMN and OPENING) and commits
//! their results: one object with its drawing-only pieces, each piece linked to
//! its object, in one undo step (`CmdResult::CommitStructural`).

use super::{Message, OpenCADStudio};
use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::modules::structure::beam;
use crate::modules::structure::column::ColumnCommand;
use crate::modules::structure::opening::OpeningCommand;
use crate::modules::structure::slab::SlabCommand;
use crate::structural::style::{Element, HatchKind, HatchStyle, StructStyle};
use crate::structural::{self, PieceKind, StructError, StructKind, StructRecord, StructuralCommit};
use codec::types::{Color, LineWeight};
use codec::{EntityType, Handle};
use iced::Task;

#[derive(Clone, Copy)]
enum StyleProperty {
    Color,
    Linetype,
    Lineweight,
    All,
}

struct StructuralUnitsPrompt {
    command: String,
    insunits: i16,
}

impl StructuralUnitsPrompt {
    fn answer(&self, code: i16) -> CmdResult {
        CmdResult::Dispatch(format!("STRUCTURE_UNITS {code} {}", self.command))
    }
}

impl CadCommand for StructuralUnitsPrompt {
    fn name(&self) -> &'static str {
        "UNITS"
    }

    fn prompt(&self) -> String {
        format!(
            "Drawing units are {}; structural sizes need metric units. Drawing units [Metres/Centimetres/Millimetres] <Metres>:",
            crate::modules::draw::units::label(self.insunits)
        )
    }

    fn options(&self) -> Vec<CmdOption> {
        vec![
            CmdOption::new("Metres", "M"),
            CmdOption::new("Centimetres", "CM"),
            CmdOption::new("Millimetres", "MM"),
        ]
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(match text.trim().to_ascii_uppercase().as_str() {
            "" | "M" | "METRES" => self.answer(6),
            "CM" | "CENTIMETRES" => self.answer(5),
            "MM" | "MILLIMETRES" => self.answer(4),
            _ => CmdResult::ReportError("Choose Metres, Centimetres or Millimetres.".to_owned()),
        })
    }

    fn on_point(&mut self, _point: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.answer(6)
    }
}

impl OpenCADStudio {
    pub(in crate::app) fn change_structural_drawing_units(
        &mut self,
        i: usize,
        code: i16,
    ) -> Result<(), String> {
        if self.tabs[i].scene.document.header.insertion_units == code {
            return Ok(());
        }
        let (has_objects, changes, definitions) =
            structural::units::plan_change(&self.tabs[i].scene, code)?;
        if has_objects {
            let started = if let Some((handle, kind, _)) = changes.first() {
                self.tabs[i]
                    .scene
                    .begin_structural_style_pass()
                    .map_err(|reason| structural::units::change_refusal(kind, *handle, reason))?
            } else {
                false
            };
            let pending = self.begin_undo(i, "UNITS", changes.len(), false);
            let active = self.tabs[i].scene.structural_follow_active;
            self.tabs[i].scene.structural_follow_active = true;
            self.tabs[i].scene.document.header.insertion_units = code;
            let result = (|| {
                if !definitions.is_empty() {
                    self.tabs[i].scene.update_entities_checked(
                        definitions.into_iter().map(|(_, entity)| entity).collect(),
                    )?;
                }
                for (handle, kind, change) in changes {
                    let report =
                        structural::apply_record_change(&mut self.tabs[i].scene, handle, change)
                            .map_err(|reason| {
                                structural::units::change_refusal(kind, handle, reason)
                            })?;
                    if let Some(reason) = self.tabs[i].scene.take_parametric_solve_refusal() {
                        return Err(structural::units::change_refusal(kind, handle, reason));
                    }
                    self.tabs[i]
                        .scene
                        .structural_follow_notices
                        .extend(report.notices);
                }
                Ok::<(), String>(())
            })();
            self.tabs[i].scene.structural_follow_active = active;
            self.tabs[i].scene.end_structural_style_pass(started);
            if let Err(message) = result {
                if let Some(pending) = pending {
                    // A refused units change leaves a running tool at its prompt.
                    let running = self.tabs[i].active_cmd.take();
                    self.rollback_undo_delta(i, pending);
                    self.tabs[i].active_cmd = running;
                }
                return Err(message);
            }
            self.tabs[i].dirty = true;
            if let Some(pending) = pending {
                self.commit_undo_delta(i, pending);
            }
            let tab = &mut self.tabs[i];
            if let Some(command) = tab.active_cmd.as_mut() {
                command.set_insunits(code);
                command.on_document_undone(&tab.scene.document);
            }
            self.refresh_active_cmd_preview(i);
            self.refresh_properties();
        } else {
            self.push_undo_snapshot(i, "UNITS");
            self.tabs[i].scene.document.header.insertion_units = code;
            self.tabs[i].dirty = true;
        }
        self.structure_ribbon_key = None;
        let label = crate::modules::draw::units::label(code);
        self.command_line.push_output(
            crate::tf!(
                "Drawing unit is now {label}. Geometry unchanged — use DWGUNITS to convert it.",
                label = label
            )
            .as_ref(),
        );
        if has_objects {
            self.command_line
                .push_output(&format!("Structural objects were rebuilt in {label}."));
        }
        Ok(())
    }

    pub(in crate::app) fn sync_structural_style_default(&mut self) {
        for tab in &mut self.tabs {
            if tab.scene.structural_style_default != self.structural_style_default {
                tab.scene.structural_style_default = self.structural_style_default.clone();
            }
        }
    }

    pub(crate) fn drawing_structural_style(&mut self) -> Result<StructStyle, String> {
        self.sync_structural_style_default();
        self.tabs[self.active_tab].scene.structural_style()
    }

    pub fn set_structural_color(&mut self, element: Element, color: Color) -> Result<(), String> {
        if let Some(index) = color.index() {
            if super::layerprops::layer_color_from_aci(index as i16).is_none() {
                return Err(super::layerprops::layer_color_refusal(index as i16));
            }
        }
        let mut style = self.drawing_structural_style()?;
        let mut look = style.layer(element).clone();
        look.color = color;
        style.elements.insert(element, look);
        self.apply_structural_style(style, &[element], &[], StyleProperty::Color)
    }

    pub fn set_structural_linetype(
        &mut self,
        element: Element,
        name: String,
    ) -> Result<(), String> {
        let name = name.trim().to_owned();
        let canonical = if name.eq_ignore_ascii_case("ByLayer") {
            "ByLayer"
        } else if name.eq_ignore_ascii_case("ByBlock") {
            "ByBlock"
        } else {
            &name
        };
        if name.is_empty() || !super::layerprops::is_layer_linetype(canonical) {
            return Err(format!("LAYER LTYPE: no linetype named \"{name}\"."));
        }
        let mut style = self.drawing_structural_style()?;
        let mut look = style.layer(element).clone();
        look.linetype = name;
        style.elements.insert(element, look);
        self.apply_structural_style(style, &[element], &[], StyleProperty::Linetype)
    }

    pub fn set_structural_lineweight(
        &mut self,
        element: Element,
        weight: LineWeight,
    ) -> Result<(), String> {
        if super::layerprops::parse_layer_lineweight(&weight.to_string()) != Some(weight) {
            return Err(format!(
                "LAYER LWEIGHT: \"{weight}\" is not a standard lineweight. Use Default or a value such as 0.25."
            ));
        }
        let mut style = self.drawing_structural_style()?;
        let mut look = style.layer(element).clone();
        look.lineweight = weight;
        style.elements.insert(element, look);
        self.apply_structural_style(style, &[element], &[], StyleProperty::Lineweight)
    }

    /// `angle` is the pattern angle in degrees; `None` leaves the one the drawing has (the
    /// host's Styles group has no angle row and passes `None`).
    pub fn set_structural_hatch(
        &mut self,
        kind: HatchKind,
        pattern: String,
        scale: Option<f64>,
        angle: Option<f64>,
    ) -> Result<(), String> {
        let mut style = self.drawing_structural_style()?;
        let scale = if pattern.eq_ignore_ascii_case("SOLID") {
            None
        } else {
            scale
        };
        let angle = match angle {
            Some(angle) if !angle.is_finite() => {
                return Err("Angle must be a finite number.".to_owned());
            }
            Some(angle) => Some(angle.rem_euclid(360.0)),
            None => style.hatch(kind).angle,
        };
        style.hatches.insert(kind, HatchStyle { pattern, scale, angle });
        self.apply_structural_style(style, &[], &[kind], StyleProperty::All)
    }

    pub fn save_structural_style_default(&mut self) -> Result<(), String> {
        let style = self.drawing_structural_style()?;
        for element in Element::ALL {
            let name = &style.layer(element).linetype;
            if !crate::io::linetypes::in_library(name) {
                return Err(format!("Linetype \"{name}\" is not in the linetype library."));
            }
        }
        if self.config_hold_saves {
            return Err(
                "Preference changes are not saved until the file is fixed or removed.".to_owned(),
            );
        }
        let mut config = self.current_config();
        config.structural_style = style.clone();
        config.save()?;
        self.structural_style_default = style;
        self.last_saved_config = Some(config);
        self.sync_structural_style_default();
        Ok(())
    }

    pub fn reset_structural_style(&mut self) -> Result<(), String> {
        self.sync_structural_style_default();
        self.apply_structural_style(
            self.structural_style_default.clone(),
            &Element::ALL,
            &HatchKind::ALL,
            StyleProperty::All,
        )
    }

    fn apply_structural_style(
        &mut self,
        style: StructStyle,
        elements: &[Element],
        hatches: &[HatchKind],
        property: StyleProperty,
    ) -> Result<(), String> {
        let i = self.active_tab;
        let mut checked = self.tabs[i].scene.document.snapshot_structure();
        let governed = self.tabs[i].scene.structural_governed_layers();
        let mut names = Vec::new();
        for &element in elements {
            if matches!(property, StyleProperty::Linetype | StyleProperty::All) {
                crate::io::linetypes::ensure_named(&mut checked, &style.layer(element).linetype)?;
            }
            names.extend(governed[&element].iter().cloned());
        }
        // Validate even when no object of the kind has been drawn yet.
        for &kind in hatches {
            let mut hatch = codec::entities::Hatch::new();
            structural::hatch::apply_style(&mut hatch, style.hatch(kind), style.hatch_angle(kind), 1.0)?;
        }
        let scene = &self.tabs[i].scene;
        let column_definitions = if hatches.iter().any(|kind| {
            structural::ColumnState::ALL
                .iter()
                .any(|state| HatchKind::state(*state) == *kind)
        }) {
            crate::modules::structure::column::plan_definitions(
                &scene.document,
                scene.document.header.insertion_units,
                &style,
            )
            .map_err(|error| error.to_string())?
        } else {
            Vec::new()
        };
        for (handle, entity) in &column_definitions {
            if scene.is_layer_locked(*handle) {
                return Err(format!("Layer \"{}\" is locked.", entity.common().layer));
            }
        }
        let mut changes = Vec::new();
        if !hatches.is_empty() {
            for entity in scene.document.entities() {
                let Ok(Some(StructRecord::Object(kind))) =
                    StructRecord::from_xdata(&entity.common().extended_data)
                else {
                    continue;
                };
                if !HatchKind::of(&kind).is_some_and(|kind| hatches.contains(&kind)) {
                    continue;
                }
                let metre = structural::units::metre_for(scene.document.header.insertion_units)
                    .map_err(|error| error.to_string())?;
                if let Some(kind) = HatchKind::of(&kind) {
                    structural::hatch::apply_style(
                        &mut codec::entities::Hatch::new(),
                        style.hatch(kind),
                        style.hatch_angle(kind),
                        metre,
                    )?;
                }
                let handle = entity.common().handle;
                if scene.is_layer_locked(handle) {
                    return Err(format!("Layer \"{}\" is locked.", entity.common().layer));
                }
                if matches!(kind, StructKind::Column { .. }) {
                    continue;
                }
                let pieces = crate::modules::structure::column::pieces_of(scene, handle);
                let held = crate::modules::structure::column::held_pieces_of(scene, handle);
                let locked_hatch = pieces
                    .into_iter()
                    .chain(held.into_iter().map(|(piece, _)| piece))
                    .find(|piece| {
                        matches!(
                            scene.document.get_entity(*piece),
                            Some(EntityType::Hatch(_))
                        ) && scene.is_layer_locked(*piece)
                    });
                if let Some(layer) = locked_hatch.and_then(|piece| scene.document.get_entity(piece))
                {
                    return Err(format!("Layer \"{}\" is locked.", layer.common().layer));
                }
                let slab = matches!(kind, StructKind::Slab { .. });
                let change = structural::plan_hatch_style_change(
                    scene,
                    handle,
                    &StructRecord::Object(kind),
                    &style,
                )
                .map_err(|error| {
                    if slab {
                        format!("Slab {handle}: {error}")
                    } else {
                        error.to_string()
                    }
                })?;
                changes.push((handle, change));
            }
        }
        let started = self.tabs[i].scene.begin_structural_style_pass()?;
        let pending = self.begin_undo(i, "Structural", changes.len(), false);
        let active = self.tabs[i].scene.structural_follow_active;
        self.tabs[i].scene.structural_follow_active = true;
        let result = (|| {
            style.write(&mut self.tabs[i].scene)?;
            if !column_definitions.is_empty() {
                self.tabs[i].scene.update_entities_checked(
                    column_definitions
                        .into_iter()
                        .map(|(_, entity)| entity)
                        .collect(),
                )?;
            }
            for &element in elements {
                let look = style.layer(element);
                let layers = &governed[&element];
                if !layers.is_empty()
                    && matches!(property, StyleProperty::Linetype | StyleProperty::All)
                {
                    crate::io::linetypes::ensure_named(
                        &mut self.tabs[i].scene.document,
                        &look.linetype,
                    )?;
                }
                for name in layers {
                    if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                        if matches!(property, StyleProperty::Color | StyleProperty::All) {
                            layer.color = look.color;
                            layer.color_name = None;
                            layer.book_name = None;
                        }
                        if matches!(property, StyleProperty::Linetype | StyleProperty::All) {
                            layer.line_type = look.linetype.clone();
                        }
                        if matches!(property, StyleProperty::Lineweight | StyleProperty::All) {
                            layer.line_weight = look.lineweight;
                        }
                    }
                }
            }
            let reports = structural::apply_record_changes(&mut self.tabs[i].scene, changes)
                .map_err(|error| error.to_string())?;
            for (_, report) in reports {
                self.tabs[i]
                    .scene
                    .structural_follow_notices
                    .extend(report.notices);
            }
            // Preserve Revit-style joined wall outlines and continuous hatches after hatch restyle.
            if hatches.iter().any(|kind| {
                structural::ColumnState::ALL
                    .iter()
                    .any(|state| HatchKind::state(*state) == *kind)
            }) {
                let wall_changes =
                    crate::modules::structure::wall_join::plan_with_style(&self.tabs[i].scene, Some(&style))
                        .map_err(|error| error.to_string())?;
                if !wall_changes.is_empty() {
                    for (_, report) in
                        structural::apply_record_changes(&mut self.tabs[i].scene, wall_changes)
                            .map_err(|error| error.to_string())?
                    {
                        self.tabs[i]
                            .scene
                            .structural_follow_notices
                            .extend(report.notices);
                    }
                }
            }
            Ok::<(), String>(())
        })();
        self.tabs[i].scene.structural_follow_active = active;
        self.tabs[i].scene.end_structural_style_pass(started);
        if let Err(message) = result {
            if let Some(pending) = pending {
                self.rollback_undo_delta(i, pending);
            }
            return Err(message);
        }
        self.tabs[i].scene.invalidate_layer_dependencies(&names);
        self.tabs[i].scene.layer_table_dirty = true;
        self.tabs[i].dirty = true;
        if let Some(pending) = pending {
            self.commit_undo_delta(i, pending);
        }
        self.structure_ribbon_key = None;
        if let Some(command) = self.tabs[i].active_cmd.as_mut() {
            command.set_structure_style(&style);
        }
        self.refresh_active_cmd_preview(i);
        Ok(())
    }

    pub fn show_structural_slab_outlines(&mut self, on: bool) -> usize {
        let i = self.active_tab;
        let layers = self.tabs[i].scene.structural_governed_layers()
            .remove(&Element::SlabOutline)
            .unwrap_or_default();
        if layers.is_empty() {
            return 0;
        }
        let names = layers
            .into_iter()
            .filter(|name| {
                self.tabs[i]
                    .scene
                    .document
                    .layers
                    .get(name)
                    .is_some_and(|layer| layer.is_off() == on)
            })
            .collect::<Vec<_>>();
        if !names.is_empty() {
            let pending = self.begin_layer_undo(i, "LAYER OFF/ON", &names);
            for name in &names {
                if let Some(layer) = self.tabs[i].scene.document.layers.get_mut(name) {
                    layer.flags.off = !on;
                }
            }
            self.tabs[i].scene.invalidate_layer_visibility(&names);
            self.tabs[i].scene.layer_table_dirty = true;
            self.tabs[i].dirty = true;
            self.commit_layer_undo(i, pending);
        }
        self.structure_ribbon_key = None;
        self.command_line.push_output(&format!(
            "{} layer(s) turned {}",
            names.len(),
            if on { "on" } else { "off" }
        ));
        names.len()
    }

    pub(super) fn dispatch_structure(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        if let Some(answer) = cmd.strip_prefix("STRUCTURE_UNITS ") {
            let (code, requested) = answer.split_once(' ')?;
            let code = code.parse::<i16>().ok()?;
            if let Err(message) = self.change_structural_drawing_units(i, code) {
                self.command_line.push_error(&message);
                return Some(Task::none());
            }
            self.ribbon.show_command(requested);
            return self.dispatch_structure(requested, i);
        }
        let verb = cmd.split_whitespace().next().unwrap_or_default();
        let insunits = self.tabs[i].scene.document.header.insertion_units;
        if matches!(verb, "COLUMN" | "BEAM" | "WALL" | "SLAB" | "OPENING" | "ETABSOUT" | "STRUCTCHECK")
            && !matches!(insunits, 4 | 5 | 6)
        {
            let command = StructuralUnitsPrompt { command: cmd.to_owned(), insunits };
            self.command_line.push_info(&command.prompt());
            self.tabs[i].active_cmd = Some(Box::new(command));
            return Some(Task::none());
        }
        self.sync_structural_style_default();
        let command: Box<dyn CadCommand> = match cmd {
            "COLUMN" => {
                let style = match self.tabs[i].scene.structural_style() {
                    Ok(style) => style,
                    Err(message) => {
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                };
                let settings = self.tabs[i].column_settings;
                let insunits = self.tabs[i].scene.document.header.insertion_units;
                let mut command = ColumnCommand::new(settings, insunits);
                command.style = style;
                Box::new(command)
            }
            "OPENING" => Box::new(OpeningCommand::new()),
            "BEAM" => {
                let settings = self.tabs[i].beam_settings;
                match crate::modules::structure::beam::BeamCommand::begin(
                    &self.tabs[i].scene.document,
                    settings,
                ) {
                    Ok(mut command) => {
                        let scene = &self.tabs[i].scene;
                        let owner =
                            if scene.block_edit_block.is_none() && scene.active_viewport.is_some() {
                                scene.document.block_records.get("*Model_Space")
                                    .map_or(Handle::NULL, |block| block.handle)
                            } else {
                                scene.current_layout_block_handle_pub()
                            };
                        command.set_owner(owner);
                        Box::new(command)
                    }
                    Err(error) => {
                        self.command_line.push_error(&error.to_string());
                        return Some(Task::none());
                    }
                }
            }
            "SLAB" => {
                let style = match self.tabs[i].scene.structural_style() {
                    Ok(style) => style,
                    Err(message) => {
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                };
                let settings = self.tabs[i].slab_settings;
                match SlabCommand::begin_in_scene(&self.tabs[i].scene, settings, style) {
                    Ok(mut command) => {
                        let scene = &self.tabs[i].scene;
                        let owner = if scene.block_edit_block.is_none() && scene.active_viewport.is_some() {
                            scene.document.block_records.get("*Model_Space").map_or(Handle::NULL, |block| block.handle)
                        } else {
                            scene.current_layout_block_handle_pub()
                        };
                        command.set_owner(owner);
                        Box::new(command)
                    }
                    Err(error) => {
                        self.command_line.push_error(&error.to_string());
                        return Some(Task::none());
                    }
                }
            }
            "WALL" => {
                let style = match self.tabs[i].scene.structural_style() {
                    Ok(style) => style,
                    Err(message) => {
                        self.command_line.push_error(&message);
                        return Some(Task::none());
                    }
                };
                let settings = self.tabs[i].wall_settings;
                match crate::modules::structure::wall::WallCommand::begin_with_style(
                    &self.tabs[i].scene.document,
                    settings,
                    style,
                ) {
                    Ok(command) => Box::new(command),
                    Err(error) => {
                        self.command_line.push_error(&error.to_string());
                        return Some(Task::none());
                    }
                }
            }
            _ => return self.dispatch_structure_export(cmd, i),
        };
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(command);
        Some(Task::none())
    }

    /// Commits structural `commits` as one undo step, leaving the command at its
    /// prompt, then erases `erase` (the entities the new objects take the place
    /// of without replacing them) in the same step. A commit that cannot be made
    /// changes nothing: the checks run before the first entity is added, and one
    /// that fails after that, or leaves an entity of `erase` in the drawing, takes
    /// back everything this step added, changed or erased, whole batch included,
    /// and leaves no undo step. The error is on the command line and is returned.
    pub(crate) fn commit_structural(
        &mut self,
        commits: Vec<StructuralCommit>,
        erase: &[Handle],
    ) -> Result<(), String> {
        self.sync_structural_style_default();
        let i = self.active_tab;
        let started = match self.tabs[i].scene.begin_structural_style_pass() {
            Ok(started) => started,
            Err(message) => {
                self.command_line.push_error(&message);
                self.resync_refused_structural(i);
                return Err(message);
            }
        };
        let committed = self.commit_structural_inner(commits, erase);
        self.tabs[i].scene.end_structural_style_pass(started);
        committed
    }

    fn commit_structural_inner(
        &mut self,
        mut commits: Vec<StructuralCommit>,
        erase: &[Handle],
    ) -> Result<(), String> {
        let i = self.active_tab;
        let styled = self.tabs[i].scene.structural_style().and_then(|style| {
            for commit in &mut commits {
                style.apply_commit(commit, self.tabs[i].scene.document.header.insertion_units)?;
            }
            Ok(())
        });
        if let Err(message) = styled {
            self.command_line.push_error(&message);
            self.resync_refused_structural(i);
            return Err(message);
        }
        let converts_column = |commit: &StructuralCommit| {
            commit.replaces.filter(|_| {
                matches!(
                    StructRecord::from_xdata(&commit.object.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                )
            })
        };
        let referenced = if commits.iter().any(|commit| converts_column(commit).is_some()) {
            crate::modules::structure::column::associated_handles_beside(
                &self.tabs[i].scene.document,
                &Default::default(),
            )
        } else {
            Default::default()
        };
        for commit in &commits {
            if let Some(source) = converts_column(commit) {
                if let Err(message) =
                    crate::modules::structure::column::check_convert_source(&referenced, source)
                {
                    self.command_line.push_error(&message);
                    self.resync_refused_structural(i);
                    return Err(message);
                }
            }
            let checked = match &commit.replaces {
                Some(handle) if self.tabs[i].scene.document.get_entity(*handle).is_none() => {
                    Err("The object to convert is no longer in the drawing.".to_owned())
                }
                // A column stands on one footing: a footing whose centre is inside another is refused.
                _ => crate::modules::structure::footing::check_free(&self.tabs[i].scene.document, commit)
                    .and_then(|()| {
                        self.preflight_entity_commits(std::slice::from_ref(&commit.object))
                    }),
            };
            if let Err(message) = checked {
                self.command_line.push_error(&message);
                self.resync_refused_structural(i);
                return Err(message);
            }
        }
        let label = self.history_label_from_active_cmd(i, "STRUCTURE");
        let touched = commits
            .iter()
            .map(|commit| 1 + commit.pieces.len())
            .sum::<usize>()
            + erase.len();
        // A beam commit needs the structure image only when it creates or rewrites
        // the drawing's beam style, which undo restores only from that image.
        let style_written = !beam::style_is_ready(&self.tabs[i].scene.document)
            && commits
                .iter()
                .any(|commit| beam::is_beam_entity(&commit.object));
        let mark_style_written = commits.iter().any(|commit| {
            commit.pieces.iter().any(|(part, piece)| {
                *part == PieceKind::SlabMark
                    && crate::modules::structure::slab::mark_style_is_missing(
                        &self.tabs[i].scene.document,
                        piece,
                    )
            })
        });
        // The label style a footing's texts are written in is drawing data that only the structure
        // image takes back, so a commit that has to make it is not an entity-only step.
        let label_style_written = !crate::modules::structure::labels::label_style_is_ready(
            &self.tabs[i].scene.document,
        ) && commits.iter().any(|commit| {
            commit
                .pieces
                .iter()
                .any(|(_, piece)| structural::is_label_text(piece))
        });
        let column_definition_written = commits.iter().any(|commit| {
            !crate::modules::structure::column::definition_is_ready(
                &self.tabs[i].scene.document,
                &commit.object,
            )
        });
        // A piece takes the layer of its part when it is added, not the one it is
        // built with, so that layer is the one that must exist for the step to be an
        // entity-only delta. One that does not exist is created inside this step, and
        // only the structure image takes it back on undo or on a failed commit. An
        // erase can rewrite the groups and associations that hold what it erases.
        let delta_safe = erase.is_empty() && commits.iter().all(|commit| {
            commit.replaces.is_none()
                && !style_written
                && !mark_style_written
                && !label_style_written
                && !column_definition_written
                && self.delta_add_safe(i, &commit.object)
                // A number given to the element's type, the label style and a label
                // layer are drawing data that only the structure image takes back.
                && !crate::modules::structure::labels::commit_writes_beyond_entities(
                    &self.tabs[i].scene.document,
                    &commit.object,
                )
                && commit.pieces.iter().all(|(part, piece)| {
                    self.delta_add_safe(i, piece)
                        && self.tabs[i]
                            .scene
                            .document
                            .layers
                            .contains(structural::piece_layer(*part))
                })
        });
        let pending = self.begin_undo(i, label, touched, delta_safe);
        let mut failure: Option<String> = None;
        let mut committed_notices = Vec::new();
        for commit in commits {
            match self.add_structural_commit(i, commit) {
                Ok(notices) => committed_notices.extend(notices),
                Err(message) => {
                    failure = Some(message);
                    break;
                }
            }
        }
        if failure.is_none() && !erase.is_empty() {
            // The erase skips an entity on a locked layer without a word. The caller
            // checks that none is, so one still here is a fault that undoes the step.
            self.tabs[i].scene.erase_entities(erase);
            let document = &self.tabs[i].scene.document;
            if let Some(kept) = erase.iter().find(|handle| document.get_entity(**handle).is_some()) {
                failure = Some(format!(
                    "{} could not be erased: nothing was changed.",
                    structural::model::tag(*kept)
                ));
            }
        }
        self.tabs[i].scene.clear_preview_wire();
        match failure {
            Some(message) => {
                // All or nothing: the objects and pieces already added or replaced
                // in this step, of this commit and of the ones before it, and what
                // was erased are taken back.
                if let Some(pending) = pending {
                    // The rollback ends the running command, as an undo does; the
                    // refused commit leaves it at its prompt.
                    let running = self.tabs[i].active_cmd.take();
                    self.rollback_undo_delta(i, pending);
                    self.tabs[i].active_cmd = running;
                }
                self.command_line.push_error(&message);
                self.resync_refused_structural(i);
                self.push_command_prompt(i);
                Err(message)
            }
            None => {
                let commit_note = self.tabs[i]
                    .active_cmd
                    .as_mut()
                    .and_then(|command| command.take_commit_note());
                if let Some(note) = commit_note {
                    self.command_line.push_output(&note);
                }
                // The command that stays active is told its commit is in the drawing, so
                // its next pick knows the new objects by their stored handles.
                let tab = &mut self.tabs[i];
                if let Some(command) = tab.active_cmd.as_mut() {
                    command.on_structural_committed(&tab.scene.document);
                }
                for notice in committed_notices {
                    if !self.tabs[i]
                        .scene
                        .structural_follow_notices
                        .contains(&notice)
                    {
                        self.tabs[i].scene.structural_follow_notices.push(notice);
                    }
                }
                self.tabs[i].dirty = true;
                self.push_command_prompt(i);
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                Ok(())
            }
        }
    }

    /// Repeats the running command's prompt on the command line.
    fn push_command_prompt(&mut self, i: usize) {
        let prompt = self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt());
        if let Some(prompt) = prompt {
            self.command_line.push_info(&prompt);
        }
    }

    /// After a structural commit is refused or fails, the running command takes its
    /// attach targets and Convert sources from the drawing as it now is.
    fn resync_refused_structural(&mut self, i: usize) {
        let tab = &mut self.tabs[i];
        if let Some(command) = tab.active_cmd.as_mut() {
            command.on_structural_refused(&tab.scene.document);
        }
    }

    /// Adds or replaces one object, then its pieces, each linked to the object.
    fn add_structural_commit(&mut self, i: usize, commit: StructuralCommit) -> Result<Vec<String>, String> {
        let replaces = commit.replaces;
        let active = self.tabs[i].scene.structural_follow_active;
        self.tabs[i].scene.structural_follow_active = true;
        let result = self.add_structural_commit_inner(i, commit);
        self.tabs[i].scene.structural_follow_active = active;
        let handle = result?;
        if !active {
            let mut changes = vec![(handle, if replaces == Some(handle) {
                crate::scene::ChangeKind::Modified
            } else {
                crate::scene::ChangeKind::Added
            })];
            if let Some(original) = replaces.filter(|original| *original != handle) {
                changes.push((original, crate::scene::ChangeKind::Removed));
            }
            self.tabs[i].scene.refresh_structural_dependents_after_pieces(&changes);
            if let Some(message) = self.tabs[i].scene.take_structural_follow_refusal() {
                return Err(message);
            }
        }
        let mut notices = crate::modules::structure::slab::committed_opening_notices(
            &self.tabs[i].scene.document,
            handle,
        ).map_err(|error| error.to_string())?;
        if !active {
            // The follow leaves the committed object's own pieces to the commit, so its
            // type's number and its label are planned and written here.
            let plans = crate::modules::structure::labels::plan_objects(
                &self.tabs[i].scene,
                &[handle],
            )
            .map_err(|error| error.to_string())?;
            let report = structural::apply_labels(&mut self.tabs[i].scene, plans)
                .map_err(|error| error.to_string())?;
            notices.extend(report.notices);
        }
        Ok(notices)
    }

    fn add_structural_commit_inner(
        &mut self,
        i: usize,
        commit: StructuralCommit,
    ) -> Result<Handle, String> {
        let StructuralCommit {
            mut object,
            replaces,
            pieces,
        } = commit;
        // Structural parts take the look of their layer, whatever the drawing's
        // current style, and a beam takes the drawing's beam style, created here on
        // first use inside this commit's undo step. Converted columns keep the
        // source's layer-independent look.
        let metre =
            structural::units::metre_for(self.tabs[i].scene.document.header.insertion_units)
                .map_err(|error| error.to_string())?;
        let converted_column = replaces.is_some()
            && matches!(
                StructRecord::from_xdata(&object.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Column { .. })))
            );
        if !converted_column {
            structural::take_layer_look(object.common_mut(), metre);
        }
        beam::bind_style(&mut self.tabs[i].scene.document, &mut object);
        let layer = object.common().layer.clone();
        // A slab's boundary layer is created no-plot, inside this commit's undo step;
        // a layer the drawing already has is left as it is.
        let slab = matches!(
            StructRecord::from_xdata(&object.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
        );
        structural::ensure_object_layer(&mut self.tabs[i].scene, slab, &layer)?;
        crate::modules::structure::column::bind_column(&mut self.tabs[i].scene, &object)?;
        let handle = match replaces {
            Some(original) => self.replace_structural_entity(i, original, object)?,
            None => self
                .commit_entity_handle_with_policies(object, false, true, true)
                .ok_or_else(|| "The object could not be added to the drawing.".to_owned())?,
        };
        // A slab's band loops precede its bay hatch in the same order as its paths.
        // The outline pieces a wall adds (one per boundary ring), in order:
        // a hatch path n is associative to the nth outline, else to the object itself.
        let mut bands = Vec::new();
        let mut outlines: Vec<Handle> = Vec::new();
        for (part, mut piece) in pieces {
            let layer = structural::piece_layer(part);
            structural::ensure_piece_layer(&mut self.tabs[i].scene, layer)?;
            piece.common_mut().layer = layer.to_owned();
            structural::take_layer_look(piece.common_mut(), metre);
            crate::modules::structure::slab::bind_mark(&mut self.tabs[i].scene, &mut piece)?;
            // A footing's name, depth and level are written in the label style, made here when the
            // drawing has none.
            if structural::is_label_text(&piece) {
                crate::modules::structure::labels::bind_label_style(&mut self.tabs[i].scene)?;
            }
            StructRecord::Piece {
                part,
                parent: handle,
            }
            .write_xdata(&mut piece.common_mut().extended_data)
            .map_err(|error| error.to_string())?;
            // The level mark's quadrants, the sunk hatch and the pick area are loose pieces, never bound to
            // an outline (a commit carries none today: the SLAB tool has no level).
            if let (EntityType::Hatch(hatch), false) = (
                &mut piece,
                matches!(
                    part,
                    PieceKind::SlabLevelMark
                        | PieceKind::SlabSunk
                        | PieceKind::SlabArea
                        | PieceKind::FootingLevel
                        | PieceKind::FootingArea
                ),
            ) {
                hatch.is_associative = true;
                let own_bands = if part == PieceKind::Ribs {
                    std::mem::take(&mut bands)
                } else {
                    Vec::new()
                };
                for (index, path) in hatch.paths.iter_mut().enumerate() {
                    let source = own_bands.get(index).copied().unwrap_or_else(|| {
                        outlines
                            .get(index)
                            .or_else(|| outlines.first())
                            .copied()
                            .unwrap_or(handle)
                    });
                    path.boundary_handles = vec![source];
                }
                hatch.seed_points = crate::scene::Scene::hatch_seed_points(&hatch.paths);
            }
            let owner = self.tabs[i]
                .scene
                .document
                .get_entity(handle)
                .ok_or_else(|| StructError::NoEntity.to_string())?
                .common()
                .owner_handle;
            let added = self.tabs[i].scene.add_entity_for_owner(piece, owner);
            if added.is_null() {
                return Err("A drawing piece of the object could not be added.".to_owned());
            }
            if part == PieceKind::SolidBand {
                bands.push(added);
            }
            if part == PieceKind::WallOutline {
                outlines.push(added);
            }
        }
        Ok(handle)
    }

    /// Puts `object` in place of the existing entity `original`. An object of the
    /// same kind keeps its handle. One of another kind is added under a new handle
    /// that takes the original's owner, and the original is erased, as TRIM
    /// replaces entities.
    fn replace_structural_entity(
        &mut self,
        i: usize,
        original: Handle,
        mut object: EntityType,
    ) -> Result<Handle, String> {
        let gone = || "The object to convert is no longer in the drawing.".to_owned();
        let (same_kind, owner) = {
            let existing = self.tabs[i]
                .scene
                .document
                .get_entity(original)
                .ok_or_else(gone)?;
            (
                std::mem::discriminant(existing) == std::mem::discriminant(&object),
                existing.common().owner_handle,
            )
        };
        if same_kind {
            object.common_mut().handle = original;
            return if self.tabs[i].scene.update_entity(object) {
                Ok(original)
            } else {
                Err(gone())
            };
        }
        object.common_mut().handle = Handle::NULL;
        object.common_mut().owner_handle = owner;
        let handle = self.tabs[i].scene.add_entity(object);
        if handle.is_null() {
            return Err("The object could not be added to the drawing.".to_owned());
        }
        self.tabs[i].scene.split_hatch_source(original, &[handle]);
        self.tabs[i].scene.erase_entities(&[original]);
        Ok(handle)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::test_outcome::refused;
    use crate::app::Message;
    use crate::command::StepInput;
    use crate::structural::{ColumnState, PieceKind, StructKind};
    use codec::entities::{Line, LwPolyline, LwVertex};
    use codec::types::{Handle, Vector2, Vector3};
    use glam::DVec3;

    fn fresh_app(insunits: i16) -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = insunits;
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app
    }

    #[test]
    fn column_pointer_move_changes_only_the_overlay_signature() {
        use crate::scene::view::render::preview_signatures_for_test;
        use iced::{Point, Rectangle, Size};

        let mut app = fresh_app(6);
        for text in ["UCSICON OFF", "COLUMN", "30x60"] {
            let _ = app.update(Message::CommandInput(text.to_owned()));
            let _ = app.update(Message::CommandSubmit);
        }
        let i = app.active_tab;
        let bounds = Rectangle::with_size(Size::new(800.0, 600.0));
        let mut signatures = Vec::new();
        for world in [DVec3::ZERO, DVec3::new(1.0, 1.0, 0.0)] {
            let pixel = app.tabs[i]
                .scene
                .camera
                .borrow()
                .project(world, bounds)
                .unwrap();
            let _ = app.update(Message::ViewportMove(Point::new(pixel.x, pixel.y)));
            assert!(!app.tabs[i].scene.preview_hatches.is_empty());
            signatures.push(preview_signatures_for_test(&app.tabs[i].scene));
        }
        assert_eq!(signatures[0].0, signatures[1].0);
        assert_ne!(signatures[0].1, signatures[1].1);
    }

    fn doc(app: &OpenCADStudio) -> &codec::CadDocument {
        &app.tabs[app.active_tab].scene.document
    }

    fn prompt_of(app: &OpenCADStudio) -> String {
        app.tabs[app.active_tab]
            .active_cmd
            .as_ref()
            .map(|command| command.prompt())
            .unwrap_or_default()
    }

    fn feed(app: &mut OpenCADStudio, input: StepInput) {
        let _ = app.feed_command(input);
    }

    fn type_text(app: &mut OpenCADStudio, text: &str) {
        feed(app, StepInput::Text(text.to_owned()));
    }

    fn point(app: &mut OpenCADStudio, x: f64, y: f64) {
        feed(app, StepInput::Point(DVec3::new(x, y, 0.0)));
    }

    fn enter(app: &mut OpenCADStudio) {
        feed(app, StepInput::Enter);
    }

    fn undo(app: &mut OpenCADStudio) {
        let _ = app.update(Message::Undo);
    }

    fn entity_count(app: &OpenCADStudio) -> usize {
        doc(app).model_space_entities().count()
    }

    fn last_error(app: &OpenCADStudio) -> String {
        app.command_line.last_error.clone().unwrap_or_default()
    }

    fn history_texts(app: &OpenCADStudio) -> Vec<String> {
        app.command_line
            .history
            .iter()
            .map(|entry| entry.text.clone())
            .collect()
    }

    /// The objects and pieces the drawing holds: each polyline or hatch with its
    /// structural record, as (handle, record).
    fn structural(app: &OpenCADStudio) -> Vec<(Handle, StructRecord)> {
        doc(app)
            .entities()
            .filter_map(|entity| {
                let common = entity.common();
                StructRecord::from_xdata(&common.extended_data)
                    .ok()
                    .flatten()
                    .map(|record| (common.handle, record))
            })
            .collect()
    }

    fn polyline_with_record(app: &OpenCADStudio) -> (Handle, LwPolyline) {
        doc(app)
            .entities()
            .find_map(|entity| {
                let record = StructRecord::from_xdata(&entity.common().extended_data)
                    .ok()
                    .flatten()?;
                if matches!(record, StructRecord::Object(StructKind::Column { .. })) {
                    let handle = entity.common().handle;
                    return Some((
                        handle,
                        crate::modules::structure::column::test_support::outline(doc(app), handle),
                    ));
                }
                match entity {
                    EntityType::LwPolyline(poly) => Some((poly.common.handle, poly.clone())),
                    _ => None,
                }
            })
            .expect("a structural outline is in the drawing")
    }

    fn hatch_piece(app: &OpenCADStudio) -> (Handle, codec::entities::Hatch) {
        let object = doc(app)
            .entities()
            .find_map(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                )
                .then_some(entity.common().handle)
            })
            .expect("a column exists");
        let (handle, mut hatch) =
            crate::modules::structure::column::test_support::hatch(doc(app), object);
        let Some(EntityType::Insert(insert)) = doc(app).get_entity(object) else {
            panic!("column INSERT")
        };
        codec::Entity::apply_transform(&mut hatch, &insert.get_transform());
        (handle, hatch)
    }

    fn corners(poly: &LwPolyline) -> Vec<(f64, f64)> {
        poly.vertices
            .iter()
            .map(|vertex| (vertex.location.x, vertex.location.y))
            .collect()
    }

    fn assert_points(actual: &[(f64, f64)], expected: &[(f64, f64)]) {
        assert_eq!(actual.len(), expected.len(), "{actual:?}");
        for (a, e) in actual.iter().zip(expected) {
            assert!(
                (a.0 - e.0).abs() < 1.0e-9 && (a.1 - e.1).abs() < 1.0e-9,
                "{actual:?} != {expected:?}"
            );
        }
    }

    fn add_polyline(app: &mut OpenCADStudio, corners: &[(f64, f64)], closed: bool) -> Handle {
        let mut poly = LwPolyline::new();
        poly.vertices = corners
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        poly.is_closed = closed;
        let i = app.active_tab;
        app.tabs[i].scene.add_entity(EntityType::LwPolyline(poly))
    }

    fn add_line(app: &mut OpenCADStudio, a: (f64, f64), b: (f64, f64)) -> Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::new(a.0, a.1, 0.0),
                Vector3::new(b.0, b.1, 0.0),
            )))
    }

    /// The Properties panel edits a value of the selected object.
    fn select(app: &mut OpenCADStudio, handle: Handle) {
        let i = app.active_tab;
        app.tabs[i].scene.selected.insert(handle);
        app.tabs[i].properties.source_handles = vec![handle];
    }

    fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
        let _ = app.update(Message::PropGeomInput {
            field,
            value: text.to_owned(),
        });
        let _ = app.update(Message::PropGeomCommit(field));
    }

    fn choose(app: &mut OpenCADStudio, field: &'static str, value: &str) {
        let _ = app.update(Message::PropGeomChoiceChanged {
            field,
            value: value.to_owned(),
        });
    }

    #[test]
    fn s1_k4_columns_share_nominal_definitions_and_keep_records_on_inserts() {
        use crate::modules::structure::column::test_support;
        let mut app = fresh_app(6);
        let first = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let second = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::ZERO,
            0.0,
        );
        let planted = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Planted,
            DVec3::new(10.0, 0.0, 0.0),
            0.0,
        );
        for object in [first, second, planted] {
            let Some(EntityType::Insert(insert)) = doc(&app).get_entity(object) else {
                panic!("column INSERT")
            };
            assert_eq!(insert.common.layer, "STR COL");
            assert_eq!(
                (insert.x_scale(), insert.y_scale(), insert.z_scale()),
                (1.0, 1.0, 1.0)
            );
            assert!(matches!(
                StructRecord::read(doc(&app), object),
                Ok(Some(StructRecord::Object(StructKind::Column { .. })))
            ));
            let block = doc(&app).block_records.get(&insert.block_name).unwrap();
            assert_eq!(block.base_point, Vector3::ZERO);
            let members = doc(&app)
                .entities_in_block(&insert.block_name)
                .filter(|e| !matches!(e, EntityType::Block(_) | EntityType::BlockEnd(_)))
                .collect::<Vec<_>>();
            // The outline, the state hatch and the pick fill.
            assert_eq!(members.len(), 3);
            for entity in members {
                assert_eq!(
                    StructRecord::from_xdata(&entity.common().extended_data).unwrap(),
                    None
                );
            }
            let outline = doc(&app)
                .get_entity(test_support::outline_handle(doc(&app), object))
                .unwrap();
            let EntityType::LwPolyline(poly) = outline else {
                panic!("definition outline")
            };
            // 30/100/2=.15 m; 60/100/2=.30 m about the definition's origin.
            assert_points(
                &corners(poly),
                &[(-0.15, -0.30), (0.15, -0.30), (0.15, 0.30), (-0.15, 0.30)],
            );
            assert!(poly.is_closed && is_bylayer(&poly.common));
            let (_, hatch) = test_support::hatch(doc(&app), object);
            assert_eq!(hatch.common.layer, "STR COL HATCH");
            assert!(hatch.is_associative);
            assert_eq!(hatch.paths[0].boundary_handles, vec![poly.common.handle]);
        }
        let name = |handle| match doc(&app).get_entity(handle).unwrap() {
            EntityType::Insert(insert) => insert.block_name.as_str(),
            _ => panic!("INSERT"),
        };
        assert_eq!(name(first), "STR COL 30x60 CONTINUOUS");
        assert_eq!(name(second), name(first));
        assert_eq!(
            test_support::outline_handle(doc(&app), first),
            test_support::outline_handle(doc(&app), second)
        );
        assert_eq!(name(planted), "STR COL 30x60 PLANTED");
        assert!(!structural(&app).iter().any(|(_, record)| matches!(
            record,
            StructRecord::Piece {
                part: PieceKind::ColumnHatch,
                ..
            }
        )));
        let model = structural::model::Model::read(doc(&app)).unwrap();
        assert_eq!(model.inserts, 0);
        assert_eq!(model.areas.len(), 3);
        let _ = app.dispatch_command("STRUCTCHECK");
        assert!(app
            .command_line
            .history
            .iter()
            .any(|line| line.text == "No structural warnings."));
        let _ = app.run_command_line("STRSELECT");
        assert_eq!(app.tabs[app.active_tab].scene.selected.len(), 3);
    }

    /// A click inside a column must pick the column, not the slab pick area under it: the column's block holds
    /// a solid, near-clear fill on its own no-plot layer, with no record, so it is no piece of the object.
    #[test]
    fn a_column_block_holds_a_near_clear_no_plot_pick_fill_over_its_outline() {
        use crate::modules::structure::column::test_support;
        let mut app = fresh_app(6);
        let object = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::ZERO,
            0.0,
        );
        let Some(EntityType::Insert(insert)) = doc(&app).get_entity(object) else {
            panic!("column INSERT")
        };
        let fills: Vec<_> = doc(&app)
            .entities_in_block(&insert.block_name)
            .filter_map(|entity| match entity {
                EntityType::Hatch(hatch) if hatch.common.layer == structural::COLUMN_AREA_LAYER => Some(hatch),
                _ => None,
            })
            .collect();
        assert_eq!(fills.len(), 1, "one pick fill in the definition");
        let fill = fills[0];
        assert_eq!(fill.common.layer, "STR COL AREA");
        assert!(fill.is_solid);
        assert!(!fill.is_associative, "it is bound to no outline");
        assert_eq!(
            fill.common.transparency,
            codec::types::Transparency::from_percent(structural::COLUMN_AREA_TRANSPARENCY)
        );
        assert_eq!(
            StructRecord::from_xdata(&fill.common.extended_data).unwrap(),
            None,
            "no record: not a piece, so no quantity, mark or schedule sees it"
        );
        let layer = doc(&app).layers.get("STR COL AREA").expect("the pick fill's layer");
        assert!(!layer.is_plottable, "the pick fill never plots");
        // The state hatch stays the first hatch, with the column's own pattern.
        let (_, state_hatch) = test_support::hatch(doc(&app), object);
        assert_eq!(state_hatch.common.layer, "STR COL HATCH");
        assert!(state_hatch.is_associative);
    }

    #[test]
    fn etabsout_with_filedia_0_asks_for_the_file_name() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "30x60");
        point(&mut app, 3.0, 3.0);
        enter(&mut app);
        let _ = app.run_command_line("SETVAR FILEDIA 0");
        let _ = app.run_command_line("ETABSOUT");
        assert!(prompt_of(&app).starts_with("Enter file name <"), "{}", prompt_of(&app));
        let path = std::env::temp_dir()
            .join(format!("s1-filedia-{}.dxf", std::process::id()));
        type_text(&mut app, &path.display().to_string());
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        let written = std::fs::read(&path).expect("ETABSOUT wrote the typed name");
        let _ = std::fs::remove_file(&path);
        let loaded = crate::io::load_bytes("s1-filedia.dxf", written).unwrap();
        assert!(loaded
            .model_space_entities()
            .any(|e| matches!(e, EntityType::LwPolyline(poly) if poly.common.layer == "DXF Col")));
    }

    fn s1_k4_export_corners(app: &mut OpenCADStudio, name: &str) -> Vec<Vec<(f64, f64)>> {
        let path = std::env::temp_dir()
            .join(format!("s1-k4-{}-{name}.dxf", std::process::id()));
        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        let bytes = std::fs::read(&path).expect("ETABSOUT wrote the drawing");
        let loaded = crate::io::load_bytes("s1-k4-export.dxf", bytes).unwrap();
        let _ = std::fs::remove_file(&path);
        let mut columns = loaded
            .model_space_entities()
            .filter_map(|e| match e {
                EntityType::LwPolyline(poly) if poly.common.layer == "DXF Col" => {
                    assert!(poly.is_closed);
                    Some(corners(poly))
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        columns.sort_by(|a, b| a[0].0.total_cmp(&b[0].0).then(a[0].1.total_cmp(&b[0].1)));
        columns
    }

    #[test]
    fn s1_k4_stretched_definition_is_named_by_check_and_not_exported() {
        use crate::modules::structure::column::test_support;
        let mut app = fresh_app(6);
        let column = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let outline = test_support::outline_handle(doc(&app), column);
        let i = app.active_tab;
        let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(outline)
        else {
            panic!("definition outline")
        };
        // 50x60 cm in metres has half-sizes .25,.30; the record stays 30x60.
        for vertex in &mut poly.vertices {
            vertex.location.x = vertex.location.x.signum() * 0.25;
        }
        let name = format!("Column {}", structural::model::tag(column));
        let block = "STR COL 30x60 CONTINUOUS";
        let start = app.command_line.history.len();
        let _ = app.dispatch_command("STRUCTCHECK");
        assert!(app.command_line.history[start..]
            .iter()
            .any(|line| line.text.contains("STRUCTCHECK")
                && line.text.contains(&name)
                && line.text.contains(block)));
        // ETABSOUT refuses the whole export, naming the column; no file is written.
        let start = app.command_line.history.len();
        let path = std::env::temp_dir().join(format!(
            "s1-k4-{}-stretched-definition.dxf",
            std::process::id()
        ));
        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        assert!(!path.exists());
        let said = app.command_line.history[start..]
            .iter()
            .map(|line| line.text.clone())
            .collect::<Vec<_>>();
        assert!(
            said.iter().any(|text| text.contains(&name)
                && text.contains(block)
                && text.contains("draws 50x60 cm, not its record's 30x60 cm")),
            "{said:?}"
        );
    }

    #[test]
    fn s1_k4_move_keeps_the_definition_chosen_from_the_record() {
        let mut app = fresh_app(6);
        let column = crate::modules::structure::column::test_support::draw(
            &mut app,
            40.0,
            40.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let i = app.active_tab;
        StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
        .write(&mut app.tabs[i].scene.document, column)
        .unwrap();
        let before = all_entities(&app);
        select(&mut app, column);
        let _ = app.run_command_line("MOVE");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 1.0, 0.0);
        assert!(
            matches!(doc(&app).get_entity(column), Some(EntityType::Insert(insert))
            if insert.block_name == "STR COL 30x60 CONTINUOUS")
        );
        // (2,3)+(1,0)=(3,3); nominal half-sizes are .15,.30 m.
        assert_points(
            &corners(&polyline_with_record(&app).1),
            &[(2.85, 2.70), (3.15, 2.70), (3.15, 3.30), (2.85, 3.30)],
        );
        undo(&mut app);
        assert_eq!(all_entities(&app), before);
    }

    #[test]
    fn s1_k4_insert_properties_scale_is_normalised_with_a_notice() {
        let mut app = fresh_app(6);
        let column = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let before = all_entities(&app);
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        select(&mut app, column);
        type_in(&mut app, "x_scale", "2");
        assert!(
            matches!(doc(&app).get_entity(column), Some(EntityType::Insert(insert))
            if (insert.x_scale(), insert.y_scale(), insert.z_scale()) == (1.0, 1.0, 1.0))
        );
        assert!(history_texts(&app)
            .iter()
            .any(|line| line.contains(&format!(
                "Column {}: its scale is kept at 1;",
                structural::model::tag(column)
            ))));
        // Scaling X by 2 is discarded: the .30x.60 m nominal definition stays put.
        assert_eq!(all_entities(&app), before);
        let after = app.tabs[i].history.undo_stack.len();
        assert!(after == steps || after == steps + 1);
        if after != steps {
            undo(&mut app);
            assert_eq!(all_entities(&app), before);
            assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
        }
    }

    #[test]
    fn s1_k4_convert_copies_only_the_source_look() {
        use codec::types::{Color, LineWeight, Transparency};
        use codec::xdata::{ExtendedDataRecord, XDataValue};
        let mut app = fresh_app(6);
        // .40 m * 100 = 40 cm on both sides.
        let source = add_polyline(
            &mut app,
            &[(0.0, 0.0), (0.4, 0.0), (0.4, 0.4), (0.0, 0.4)],
            true,
        );
        let i = app.active_tab;
        assert!(codec::entities::ensure_path_identity(
            app.tabs[i].scene.document.get_entity_mut(source).unwrap()
        )
        .is_some());
        let common = app.tabs[i]
            .scene
            .document
            .get_entity_mut(source)
            .unwrap()
            .common_mut();
        common.color = Color::ByBlock;
        common.linetype = "ByBlock".to_owned();
        common.linetype_scale = 2.0;
        common.line_weight = LineWeight::ByBlock;
        common.transparency = Transparency::BY_BLOCK;
        common.reactors = vec![source];
        common.xdictionary_handle = Some(source);
        let mut foreign = ExtendedDataRecord::new("FOREIGN");
        foreign.add_value(XDataValue::String("FOREIGN".to_owned()));
        common.extended_data.add_record(foreign);
        assert!(common
            .extended_data
            .get_record(codec::entities::PATH_ID_XDATA_APPLICATION)
            .is_some());
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![source]));
        enter(&mut app);
        let (column, _) = polyline_with_record(&app);
        let common = doc(&app).get_entity(column).unwrap().common();
        assert_eq!(common.color, Color::ByBlock);
        assert_eq!(common.linetype, "ByBlock");
        assert_eq!(common.linetype_scale, 2.0);
        assert_eq!(common.line_weight, LineWeight::ByBlock);
        assert_eq!(common.transparency, Transparency::BY_BLOCK);
        assert!(common.reactors.is_empty());
        assert_eq!(common.xdictionary_handle, None);
        assert!(common.extended_data.get_record("FOREIGN").is_none());
        assert!(common
            .extended_data
            .get_record(codec::entities::PATH_ID_XDATA_APPLICATION)
            .is_none());
        assert_eq!(
            StructRecord::read(doc(&app), column),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 40.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
    }

    #[test]
    fn s1_k4_convert_refuses_associative_hatch_and_dimension_sources() {
        use codec::entities::hatch::BoundaryPath;
        use codec::entities::{Dimension, DimensionLinear, Hatch};
        for dimension in [false, true] {
            let mut app = fresh_app(6);
            // .40 m * 100 = 40 cm; both associations reference this rectangle.
            let source = add_polyline(
                &mut app,
                &[(0.0, 0.0), (0.4, 0.0), (0.4, 0.4), (0.0, 0.4)],
                true,
            );
            let i = app.active_tab;
            if dimension {
                let handle = app.tabs[i]
                    .scene
                    .add_entity(EntityType::Dimension(Dimension::Linear(
                        DimensionLinear::new(Vector3::ZERO, Vector3::new(0.4, 0.0, 0.0)),
                    )));
                app.tabs[i]
                    .scene
                    .attach_dimension_association(handle, vec![Some(source), Some(source)]);
                assert!(app.tabs[i]
                    .scene
                    .dimension_association_sources(handle)
                    .contains(&source));
            } else {
                let mut hatch = Hatch::solid();
                hatch.is_associative = true;
                let mut path = BoundaryPath::external();
                path.boundary_handles = vec![source];
                hatch.add_path(path);
                app.tabs[i].scene.add_entity(EntityType::Hatch(hatch));
            }
            let _ = app.run_command_line("COLUMN");
            type_text(&mut app, "CONVERT");
            feed(&mut app, StepInput::SelectionComplete(vec![source]));
            let before = all_entities(&app);
            let objects = app.tabs[i].scene.document.objects.clone();
            let steps = app.tabs[i].history.undo_stack.len();
            let revision = app.tabs[i].scene.entity_revision;
            let selection = app.tabs[i].scene.selected.clone();
            enter(&mut app);
            assert!(last_error(&app).contains(&format!("Rectangle {}", structural::model::tag(source))));
            assert_eq!(all_entities(&app), before);
            assert_eq!(app.tabs[i].scene.document.objects, objects);
            assert_eq!(app.tabs[i].scene.selected, selection);
            assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
            assert_eq!(app.tabs[i].scene.entity_revision, revision);
        }
    }

    #[test]
    fn s1_k4_move_rotate_copy_export_world_corners_and_undo() {
        let mut app = fresh_app(6);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let before = all_entities(&app);
        select(&mut app, object);
        let _ = app.run_command_line("MOVE");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 1.0, 0.0);
        // Move (2,3)+(1,0)=(3,3), with half sizes .15,.30.
        assert_points(
            &corners(&polyline_with_record(&app).1),
            &[(2.85, 2.70), (3.15, 2.70), (3.15, 3.30), (2.85, 3.30)],
        );
        let moved = all_entities(&app);
        select(&mut app, object);
        let _ = app.run_command_line("ROTATE");
        point(&mut app, 3.0, 3.0);
        type_text(&mut app, "90");
        // A quarter-turn maps (x,y) offsets to (-y,x).
        let rotated = [(3.30, 2.85), (3.30, 3.15), (2.70, 3.15), (2.70, 2.85)];
        assert_points(&corners(&polyline_with_record(&app).1), &rotated);
        let turned = all_entities(&app);
        select(&mut app, object);
        let _ = app.run_command_line("COPY");
        point(&mut app, 3.0, 3.0);
        point(&mut app, 10.0, 0.0);
        enter(&mut app);
        // COPY displaces the centre (3,3) to (10,0): add (7,-3).
        let copied = [(10.30, -0.15), (10.30, 0.15), (9.70, 0.15), (9.70, -0.15)];
        let exported = s1_k4_export_corners(&mut app, "transforms");
        assert_eq!(exported.len(), 2);
        assert_points(&exported[0], &rotated);
        assert_points(&exported[1], &copied);
        undo(&mut app);
        assert_eq!(all_entities(&app), turned);
        undo(&mut app);
        assert_eq!(all_entities(&app), moved);
        undo(&mut app);
        assert_eq!(all_entities(&app), before);
    }

    #[test]
    fn s1_k4_units_rebuild_definitions_and_move_insert_without_changing_record() {
        let mut app = fresh_app(5);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(200.0, 300.0, 0.0),
            0.0,
        );
        let record = StructRecord::read(doc(&app), object);
        let before = all_entities(&app);
        let _ = app.update(Message::SetDrawingUnits(6));
        let Some(EntityType::Insert(insert)) = doc(&app).get_entity(object) else {
            panic!("same INSERT")
        };
        // The centre keeps its coordinate numbers, as beam vertices do; the
        // definition is rebuilt at 30x60 cm = 0.30x0.60 m about it.
        assert_eq!(insert.insert_point, Vector3::new(200.0, 300.0, 0.0));
        assert_eq!(StructRecord::read(doc(&app), object), record);
        assert_points(
            &corners(&polyline_with_record(&app).1),
            &[(199.85, 299.70), (200.15, 299.70), (200.15, 300.30), (199.85, 300.30)],
        );
        undo(&mut app);
        // The rebuilt definition outline keeps its path IDs and their allocation
        // floor across undo (history.rs); everything else is as before.
        let without_path_ids = |mut entities: Vec<EntityType>| {
            for entity in &mut entities {
                entity
                    .common_mut()
                    .extended_data
                    .remove_record(codec::entities::PATH_ID_XDATA_APPLICATION);
                if let EntityType::LwPolyline(poly) = entity {
                    poly.vertices.iter_mut().for_each(|vertex| vertex.vertex_id = 0);
                }
            }
            entities
        };
        assert_eq!(without_path_ids(all_entities(&app)), without_path_ids(before));
        assert_eq!(doc(&app).header.insertion_units, 5);
    }

    #[test]
    fn s1_k4_mirror_reflects_a_column_to_a_plain_insert() {
        let mut app = fresh_app(6);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let before = all_entities(&app);
        select(&mut app, object);
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        let _ = app.run_command_line("MIRROR");
        point(&mut app, 0.0, -1.0);
        point(&mut app, 0.0, 1.0);
        type_text(&mut app, "Y");
        // Reflection at x=0 moves the centre (2,3) to (-2,3); the symmetric
        // 30x60 cm outline spans x -2.15..-1.85, y 2.70..3.30.
        let columns: Vec<_> = doc(&app)
            .entities()
            .filter_map(|entity| {
                crate::modules::structure::column::column_outline(doc(&app), entity)
                    .expect("a readable column")
                    .map(|corners| (entity.clone(), corners))
            })
            .collect();
        assert_eq!(columns.len(), 1);
        let (EntityType::Insert(insert), corners) = &columns[0] else {
            panic!("a column INSERT")
        };
        assert_eq!(
            (insert.x_scale(), insert.y_scale(), insert.z_scale()),
            (1.0, 1.0, 1.0)
        );
        assert_eq!(insert.normal, Vector3::new(0.0, 0.0, 1.0));
        let bounds = crate::modules::structure::column::outline_bounds(corners);
        for (actual, expected) in bounds.iter().zip([-2.15, 2.70, -1.85, 3.30]) {
            assert!((actual - expected).abs() < 1e-9, "{bounds:?}");
        }
        // An exact reflection keeps the size: no scale notice.
        assert!(!history_texts(&app)
            .iter()
            .any(|text| text.contains("its scale is kept at 1")));
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 1);
        undo(&mut app);
        assert_eq!(all_entities(&app), before);
    }

    fn s1_k4_column_bounds(app: &OpenCADStudio, column: Handle) -> [f64; 4] {
        let entity = doc(app).get_entity(column).expect("the column");
        let corners = crate::modules::structure::column::column_outline(doc(app), entity)
            .expect("a readable column")
            .expect("a column INSERT");
        crate::modules::structure::column::outline_bounds(&corners)
    }

    #[test]
    fn s1_k4_a_flipped_normal_column_keeps_its_world_place_through_a_size_edit() {
        let mut app = fresh_app(6);
        let column = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let i = app.active_tab;
        // The same column stored with normal -Z: its OCS X axis is world -X, so
        // the world centre (2,3) is OCS (-2,3) and world angle 0 is OCS angle pi.
        let Some(EntityType::Insert(insert)) = app.tabs[i].scene.document.get_entity_mut(column)
        else {
            panic!("a column INSERT")
        };
        insert.normal = Vector3::new(0.0, 0.0, -1.0);
        insert.insert_point = Vector3::new(-2.0, 3.0, 0.0);
        insert.rotation = std::f64::consts::PI;
        for (actual, expected) in s1_k4_column_bounds(&app, column)
            .iter()
            .zip([1.85, 2.70, 2.15, 3.30])
        {
            assert!((actual - expected).abs() < 1e-9);
        }
        select(&mut app, column);
        type_in(&mut app, "struct_width", "40");
        // 40x60 cm about the same world centre: x 2 -/+ .20, y 3 -/+ .30.
        let Some(EntityType::Insert(insert)) = doc(&app).get_entity(column) else {
            panic!("the same INSERT")
        };
        assert_eq!(insert.normal, Vector3::new(0.0, 0.0, 1.0));
        for (actual, expected) in s1_k4_column_bounds(&app, column)
            .iter()
            .zip([1.80, 2.70, 2.20, 3.30])
        {
            assert!((actual - expected).abs() < 1e-9, "{actual} {expected}");
        }
    }

    #[test]
    fn s1_k4_a_column_with_a_damaged_definition_can_still_be_erased() {
        use crate::modules::structure::column::test_support;
        let mut app = fresh_app(6);
        let column = test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let outline = test_support::outline_handle(doc(&app), column);
        let i = app.active_tab;
        let Some(EntityType::LwPolyline(poly)) = app.tabs[i].scene.document.get_entity_mut(outline)
        else {
            panic!("definition outline")
        };
        for vertex in &mut poly.vertices {
            vertex.location.x = vertex.location.x.signum() * 0.25;
        }
        select(&mut app, column);
        let _ = app.run_command_line("ERASE");
        assert!(doc(&app).get_entity(column).is_none(), "{}", last_error(&app));
        undo(&mut app);
        assert!(doc(&app).get_entity(column).is_some());
    }

    #[test]
    fn s1_k4_properties_keep_handle_switch_definition_and_undo() {
        let mut app = fresh_app(6);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let before = all_entities(&app);
        select(&mut app, object);
        type_in(&mut app, "struct_width", "40");
        type_in(&mut app, "struct_depth", "80");
        assert!(
            matches!(doc(&app).get_entity(object), Some(EntityType::Insert(insert))
            if insert.block_name == "STR COL 40x80 CONTINUOUS" && insert.insert_point == Vector3::new(2.0, 3.0, 0.0))
        );
        choose(&mut app, "struct_state", "Stopped");
        assert!(
            matches!(doc(&app).get_entity(object), Some(EntityType::Insert(insert)) if insert.block_name == "STR COL 40x80 STOPPED")
        );
        undo(&mut app);
        assert!(
            matches!(doc(&app).get_entity(object), Some(EntityType::Insert(insert)) if insert.block_name == "STR COL 40x80 CONTINUOUS")
        );
        undo(&mut app);
        assert!(
            matches!(doc(&app).get_entity(object), Some(EntityType::Insert(insert)) if insert.block_name == "STR COL 40x60 CONTINUOUS")
        );
        undo(&mut app);
        assert_eq!(all_entities(&app), before);
    }

    #[test]
    fn s1_k4_clipboard_paste_keeps_an_independent_column_record_and_exports() {
        let mut app = fresh_app(6);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let record = StructRecord::read(doc(&app), object);
        select(&mut app, object);
        let _ = app.run_command_line("COPYCLIP");
        let _ = app.run_command_line("PASTECLIP");
        point(&mut app, 10.0, 0.0);
        let copies = doc(&app)
            .model_space_entities()
            .filter(|e| matches!(e, EntityType::Insert(_)))
            .map(|e| e.common().handle)
            .collect::<Vec<_>>();
        assert_eq!(copies.len(), 2);
        let pasted = *copies.iter().find(|&&h| h != object).unwrap();
        assert_eq!(StructRecord::read(doc(&app), pasted), record);
        let exported = s1_k4_export_corners(&mut app, "paste");
        assert_eq!(exported.len(), 2);
        select(&mut app, pasted);
        choose(&mut app, "struct_state", "Stopped");
        assert_eq!(StructRecord::read(doc(&app), object), record);
    }

    #[test]
    fn s1_k4_line_endpoint_snap_reaches_a_column_corner() {
        use iced::{Point, Rectangle, Size};
        let mut app = fresh_app(6);
        crate::modules::structure::column::test_support::draw(
            &mut app,
            30.0,
            60.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let i = app.active_tab;
        let _ = app.run_command_line("UCSICON OFF");
        let _ = app.run_command_line("ZOOM EXTENTS");
        app.snapper.snap_enabled = true;
        app.snapper.enabled.clear();
        app.snapper.enabled.insert(crate::snap::SnapType::Endpoint);
        let _ = app.run_command_line("LINE");
        point(&mut app, 0.0, 0.0);
        // Centre minus half sizes (.15,.30) is the lower-left corner (1.85,2.70).
        let corner = DVec3::new(1.85, 2.70, 0.0);
        let at = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(corner, Rectangle::with_size(Size::new(800.0, 600.0)))
            .unwrap();
        let _ = app.update(Message::ViewportMove(Point::new(at.x, at.y)));
        let snap = app.tabs[i]
            .snap_result
            .expect("endpoint snap inside the INSERT");
        assert_eq!(snap.snap_type, crate::snap::SnapType::Endpoint);
        assert!((snap.world - corner).length() < 1e-9);
        let _ = app.update(Message::ViewportLeftPress);
        let _ = app.update(Message::ViewportLeftRelease);
        let line = doc(&app)
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Line(line) => Some(line),
                _ => None,
            })
            .unwrap();
        assert!((DVec3::new(line.end.x, line.end.y, line.end.z) - corner).length() < 1e-9);
    }

    #[test]
    fn a_typed_size_and_centre_place_an_exact_column_in_a_metre_drawing() {
        let mut app = fresh_app(6);
        assert!(
            !doc(&app).layers.contains("STR COL"),
            "no STR COL layer yet"
        );
        let _ = app.run_command_line("COLUMN");
        assert!(prompt_of(&app).starts_with("Column 30x60 Continuous, angle 0."));
        type_text(&mut app, "40x80");
        point(&mut app, 10.0, 20.0);

        let (handle, poly) = polyline_with_record(&app);
        assert_points(
            &corners(&poly),
            &[(9.8, 19.6), (10.2, 19.6), (10.2, 20.4), (9.8, 20.4)],
        );
        assert!(poly.is_closed);
        assert_eq!(poly.common.layer, "STR COL");
        assert!(
            doc(&app).layers.contains("STR COL"),
            "STR COL created on first use"
        );
        assert_eq!(
            StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 80.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
        let (_, hatch) = hatch_piece(&app);
        assert_eq!(hatch.common.layer, "STR COL HATCH");
        assert_eq!(hatch.pattern.name, "ANSI31");
        assert_eq!(
            hatch.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(doc(&app), handle)
            ],
            "linked to the column"
        );
        assert!(
            prompt_of(&app).starts_with("Column 40x80 Continuous"),
            "the command repeats"
        );
    }

    #[test]
    fn dynamic_column_centres_are_absolute_and_keep_explicit_prefixes() {
        let mut app = fresh_app(6);
        app.dyn_input = true;
        app.sync_dyn_fields();
        let _ = app.run_command_line("COLUMN");
        let mut expected = Vec::new();
        for (text, centre) in [
            ("3,8", (3.0, 8.0)),
            ("5,8", (5.0, 8.0)),
            ("@2,0", (7.0, 8.0)),
            ("#9,8", (9.0, 8.0)),
            // A plain point after `@` and `#` is absolute again.
            ("11,8", (11.0, 8.0)),
        ] {
            for ch in text.chars() {
                let task = app.update(Message::CommandAppendChar(ch.to_string()));
                app.drive_headless_task(task).unwrap();
            }
            let task = app.update(Message::CommandSubmit);
            app.drive_headless_task(task).unwrap();
            expected.push(centre);

            let centres: Vec<_> = doc(&app)
                .entities()
                .filter_map(|entity| {
                    let EntityType::Insert(poly) = entity else {
                        return None;
                    };
                    if !matches!(
                        StructRecord::from_xdata(&poly.common.extended_data),
                        Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                    ) {
                        return None;
                    }
                    Some((poly.insert_point.x, poly.insert_point.y))
                })
                .collect();
            assert_points(&centres, &expected);
        }
    }

    #[test]
    fn the_same_size_in_a_millimetre_drawing_is_the_same_rectangle() {
        let mut app = fresh_app(4);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 10000.0, 20000.0);
        let (_, poly) = polyline_with_record(&app);
        assert_points(
            &corners(&poly),
            &[
                (9800.0, 19600.0),
                (10200.0, 19600.0),
                (10200.0, 20400.0),
                (9800.0, 20400.0),
            ],
        );
    }

    #[test]
    fn an_angle_turns_the_width_about_the_centre() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "ANGLE");
        type_text(&mut app, "30");
        assert!(prompt_of(&app).starts_with("Column 30x60 Continuous, angle 30."));
        point(&mut app, 0.0, 0.0);
        let (_, poly) = polyline_with_record(&app);
        let rotate = |x: f64, y: f64| {
            let (s, c) = 30f64.to_radians().sin_cos();
            (x * c - y * s, x * s + y * c)
        };
        assert_points(
            &corners(&poly),
            &[
                rotate(-0.15, -0.3),
                rotate(0.15, -0.3),
                rotate(0.15, 0.3),
                rotate(-0.15, 0.3),
            ],
        );
    }

    #[test]
    fn each_state_draws_its_pattern_at_the_drawing_spacing() {
        for (state, name) in [
            ("Continuous", "ANSI31"),
            ("Stopped", "ANSI37"),
            ("Planted", "SOLID"),
            ("Rotated", "SQUARE"),
        ] {
            let mut app = fresh_app(6);
            let _ = app.run_command_line("COLUMN");
            type_text(&mut app, "STATE");
            type_text(&mut app, state);
            point(&mut app, 0.0, 0.0);
            let (_, hatch) = hatch_piece(&app);
            assert_eq!(hatch.pattern.name, name, "{state}");
            assert_eq!(hatch.is_solid, state == "Planted", "{state}");
        }
    }

    #[test]
    fn one_undo_removes_the_column_and_its_hatch() {
        let mut app = fresh_app(6);
        let before = entity_count(&app);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        assert_eq!(entity_count(&app), before + 1, "one column INSERT");
        undo(&mut app);
        assert_eq!(entity_count(&app), before, "one undo removes the INSERT");
        assert!(!doc(&app).block_records.contains("STR COL 40x80 CONTINUOUS"));
    }

    #[test]
    fn an_invalid_size_is_refused_and_leaves_the_drawing_unchanged() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        let i = app.active_tab;
        let entities = entity_count(&app);
        let undo_depth = app.tabs[i].history.undo_stack.len();
        let revision = app.tabs[i].scene.entity_revision;
        for text in ["40x0", "-5x10", "abc", "40x", "40x80x3", "0x0"] {
            refused(&mut app, "centimetres", |a| {
                a.feed_command(StepInput::Text(text.to_owned()))
            });
        }
        assert_eq!(entity_count(&app), entities);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_depth);
        assert_eq!(app.tabs[i].scene.entity_revision, revision);
        assert!(
            prompt_of(&app).starts_with("Column 30x60"),
            "still at its prompt"
        );
    }

    #[test]
    fn an_unitless_drawing_draws_nothing_until_its_units_are_chosen() {
        let mut app = fresh_app(0);
        let entities = entity_count(&app);
        let _ = app.run_command_line("COLUMN");
        point(&mut app, 0.0, 0.0);
        assert_eq!(entity_count(&app), entities);
        assert!(prompt_of(&app).contains("Drawing units [Metres/Centimetres/Millimetres]"));
        feed(&mut app, StepInput::Escape);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        assert_eq!(doc(&app).header.insertion_units, 0);
    }

    #[test]
    fn enter_ends_the_column_command_and_escape_ends_it_too() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        enter(&mut app);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
        let _ = app.run_command_line("COLUMN");
        feed(&mut app, StepInput::Escape);
        assert!(app.tabs[app.active_tab].active_cmd.is_none());
    }

    #[test]
    fn convert_turns_a_closed_rectangle_into_a_column_in_one_step() {
        let mut app = fresh_app(6);
        let rect = add_polyline(
            &mut app,
            &[(0.0, 0.0), (0.4, 0.0), (0.4, 0.4), (0.0, 0.4)],
            true,
        );
        let before = entity_count(&app);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![rect]));
        enter(&mut app);

        let (handle, poly) = polyline_with_record(&app);
        assert_ne!(handle, rect, "Convert creates an INSERT");
        assert!(doc(&app).get_entity(rect).is_none());
        assert_eq!(poly.common.layer, "STR COL");
        assert!(
            matches!(doc(&app).get_entity(handle), Some(EntityType::Insert(insert)) if insert.block_name == "STR COL 40x40 CONTINUOUS")
        );
        assert_eq!(
            StructRecord::read(doc(&app), handle),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 40.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
        let (_, hatch) = hatch_piece(&app);
        assert_eq!(
            hatch.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(doc(&app), handle)
            ]
        );
        assert_eq!(entity_count(&app), before, "source replaced by one INSERT");
        undo(&mut app);
        assert_eq!(entity_count(&app), before);
        assert!(structural(&app).is_empty(), "one undo reverts the batch");
    }

    #[test]
    fn convert_skips_a_non_rectangle_and_says_how_many() {
        let mut app = fresh_app(6);
        let good = add_polyline(
            &mut app,
            &[(0.0, 0.0), (0.4, 0.0), (0.4, 0.8), (0.0, 0.8)],
            true,
        );
        let skewed = add_polyline(
            &mut app,
            &[(0.0, 0.0), (0.4, 0.0), (0.6, 0.8), (0.2, 0.8)],
            true,
        );
        let line = add_line(&mut app, (0.0, 0.0), (1.0, 1.0));
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "C");
        feed(
            &mut app,
            StepInput::SelectionComplete(vec![good, skewed, line]),
        );
        enter(&mut app);
        assert_eq!(structural(&app).len(), 1, "one column INSERT");
        assert!(
            history_texts(&app)
                .iter()
                .any(|text| text == "Skipped 2 of the selected objects: 1 not a rectangle, 1 not a closed polyline."),
            "{:?}",
            history_texts(&app)
        );
    }

    #[test]
    fn a_properties_size_edit_regenerates_the_rectangle_and_its_hatch() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, _) = polyline_with_record(&app);
        select(&mut app, object);
        type_in(&mut app, "struct_width", "50");
        let (_, poly) = polyline_with_record(&app);
        let points = corners(&poly);
        assert!(
            ((points[1].0 - points[0].0) - 0.5).abs() < 1.0e-9,
            "width 50 cm"
        );
        assert!(
            ((points[2].1 - points[1].1) - 0.8).abs() < 1.0e-9,
            "depth unchanged"
        );
        let (_, hatch) = hatch_piece(&app);
        assert_eq!(
            hatch.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(doc(&app), object)
            ]
        );
        let edge = match &hatch.paths[0].edges[0] {
            codec::entities::BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
            _ => panic!("the hatch boundary is a polyline"),
        };
        assert!(
            ((edge[1].x - edge[0].x) - 0.5).abs() < 1.0e-9,
            "the hatch follows"
        );
    }

    #[test]
    fn a_properties_state_edit_updates_the_hatch_pattern() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, _) = polyline_with_record(&app);
        select(&mut app, object);
        choose(&mut app, "struct_state", "Rotated");
        let (_, hatch) = hatch_piece(&app);
        assert_eq!(hatch.pattern.name, "SQUARE");
        assert!(
            matches!(doc(&app).get_entity(object), Some(EntityType::Insert(insert)) if insert.block_name == "STR COL 30x60 ROTATED")
        );
        assert_eq!(
            StructRecord::read(doc(&app), object),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Rotated,
                rebar: None,
            })))
        );
        assert_eq!(
            hatch.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(doc(&app), object)
            ]
        );
    }

    #[test]
    fn a_moved_column_takes_its_hatch_with_it() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, _) = polyline_with_record(&app);
        let (_, before) = hatch_piece(&app);
        let before_edge = match &before.paths[0].edges[0] {
            codec::entities::BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
            _ => panic!("a polyline boundary"),
        };

        select(&mut app, object);
        let _ = app.run_command_line("MOVE");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 5.0, 3.0);

        let (_, poly) = polyline_with_record(&app);
        assert!(
            (poly.vertices[0].location.x - 4.85).abs() < 1.0e-9,
            "column moved"
        );
        let (_, after) = hatch_piece(&app);
        let edge = match &after.paths[0].edges[0] {
            codec::entities::BoundaryEdge::Polyline(edge) => edge.vertices.clone(),
            _ => panic!("a polyline boundary"),
        };
        assert_eq!(edge.len(), before_edge.len());
        for (moved, original) in edge.iter().zip(&before_edge) {
            assert!(
                (moved.x - (original.x + 5.0)).abs() < 1.0e-9,
                "hatch moved in x"
            );
            assert!(
                (moved.y - (original.y + 3.0)).abs() < 1.0e-9,
                "hatch moved in y"
            );
        }
    }

    #[test]
    fn opening_places_a_rectangle_with_its_diagonals_on_its_layer_and_undoes_in_one_step() {
        let mut app = fresh_app(6);
        let before = entity_count(&app);
        let _ = app.run_command_line("OPENING");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 2.0, 1.0);
        assert_eq!(
            entity_count(&app),
            before + 3,
            "rectangle and two diagonals"
        );

        let records = structural(&app);
        assert_eq!(records.len(), 3);
        let (object, poly) = polyline_with_record(&app);
        assert_eq!(poly.common.layer, "STR OPENING");
        assert_eq!(
            StructRecord::read(doc(&app), object),
            Ok(Some(StructRecord::Object(StructKind::Opening)))
        );
        let pieces: Vec<_> = doc(&app)
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => {
                    match StructRecord::from_xdata(&line.common.extended_data)
                        .ok()
                        .flatten()
                    {
                        Some(StructRecord::Piece { part, parent }) => {
                            Some((line.common.layer.clone(), part, parent))
                        }
                        _ => None,
                    }
                }
                _ => None,
            })
            .collect();
        assert_eq!(pieces.len(), 2);
        for (layer, part, parent) in pieces {
            assert_eq!(layer, "STR OPENING");
            assert_eq!(part, PieceKind::OpeningDiagonal);
            assert_eq!(parent, object);
        }
        undo(&mut app);
        assert_eq!(entity_count(&app), before, "one undo removes the opening");
    }

    #[test]
    fn a_column_and_its_record_survive_a_dxf_save_and_load() {
        let mut app = fresh_app(6);
        let object = crate::modules::structure::column::test_support::draw(
            &mut app,
            40.0,
            80.0,
            ColumnState::Continuous,
            DVec3::new(2.0, 3.0, 0.0),
            0.0,
        );
        let before = structural(&app);
        let exported = s1_k4_export_corners(&mut app, "before-reload");
        let bytes = crate::io::save_to_bytes(doc(&app), "dxf", codec::DxfVersion::AC1032).unwrap();
        let loaded = crate::io::load_bytes("structural.dxf", bytes).unwrap();
        let restored = loaded
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Insert(insert) => Some(insert.clone()),
                _ => None,
            })
            .expect("reloaded column INSERT");
        assert_eq!(restored.block_name, "STR COL 40x80 CONTINUOUS");
        assert_eq!(
            StructRecord::read(&loaded, restored.common.handle),
            StructRecord::read(doc(&app), object)
        );
        assert!(loaded.block_records.contains(&restored.block_name));
        assert_eq!(
            loaded
                .entities()
                .filter(|e| StructRecord::from_xdata(&e.common().extended_data)
                    .unwrap()
                    .is_some())
                .count(),
            before.len()
        );
        let (_, hatch) =
            crate::modules::structure::column::test_support::hatch(&loaded, restored.common.handle);
        assert_eq!(
            hatch.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(
                    &loaded,
                    restored.common.handle
                )
            ]
        );
        app.tabs[app.active_tab].scene.document = loaded;
        assert_eq!(s1_k4_export_corners(&mut app, "after-reload"), exported);
    }

    #[test]
    fn a_column_edit_the_drawing_cannot_take_changes_nothing() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, poly) = polyline_with_record(&app);
        let (_, hatch) = hatch_piece(&app);
        let record_before = StructRecord::read(doc(&app), object);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].scene.entity_revision;
        let dirty_before = app.tabs[i].dirty;
        select(&mut app, object);

        // The drawing loses its units after the column was placed.
        app.tabs[i].scene.document.header.insertion_units = 0;
        let revision_before_width = app.command_line.error_revision;
        type_in(&mut app, "struct_width", "50");
        assert_ne!(
            app.command_line.error_revision, revision_before_width,
            "the width refusal is reported"
        );
        assert!(last_error(&app).contains("UNITS"), "{}", last_error(&app));
        let revision_before_state = app.command_line.error_revision;
        choose(&mut app, "struct_state", "Rotated");
        assert_ne!(
            app.command_line.error_revision, revision_before_state,
            "the state refusal is reported"
        );

        // Columns are read against the drawing's units: restore them to compare.
        app.tabs[i].scene.document.header.insertion_units = 6;
        assert_eq!(StructRecord::read(doc(&app), object), record_before);
        assert_eq!(
            doc(&app).get_entity(object).unwrap().common().layer,
            "STR COL",
            "the layer is unchanged"
        );
        assert_eq!(corners(&polyline_with_record(&app).1), corners(&poly));
        let (_, hatch_after) = hatch_piece(&app);
        assert_eq!(hatch_after.pattern.name, hatch.pattern.name);
        assert_eq!(hatch_after.is_solid, hatch.is_solid);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
        assert_eq!(app.tabs[i].dirty, dirty_before);
    }

    #[test]
    fn a_units_change_while_column_runs_is_used_by_the_next_placement() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        app.tabs[i].scene.document.header.insertion_units = 4;
        point(&mut app, 10000.0, 20000.0);
        let (_, poly) = polyline_with_record(&app);
        assert_points(
            &corners(&poly),
            &[
                (9800.0, 19600.0),
                (10200.0, 19600.0),
                (10200.0, 20400.0),
                (9800.0, 20400.0),
            ],
        );
    }

    #[test]
    fn each_tab_keeps_its_own_column_settings() {
        use crate::modules::structure::column::ColumnSettings;
        let mut app = fresh_app(6);
        let first = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        enter(&mut app);
        assert_eq!(app.tabs[first].column_settings.width_cm, 40.0);

        app.tabs
            .push(crate::app::document::DocumentTab::new_drawing(99));
        app.active_tab = app.tabs.len() - 1;
        let second = app.active_tab;
        assert_eq!(
            app.tabs[second].column_settings,
            ColumnSettings::default(),
            "a new tab starts from the defaults"
        );
        let _ = app.run_command_line("COLUMN");
        assert!(
            prompt_of(&app).starts_with("Column 30x60 Continuous"),
            "{}",
            prompt_of(&app)
        );
        type_text(&mut app, "20x50");
        enter(&mut app);
        assert_eq!(app.tabs[second].column_settings.width_cm, 20.0);

        app.active_tab = first;
        let _ = app.run_command_line("COLUMN");
        assert!(
            prompt_of(&app).starts_with("Column 40x80 Continuous"),
            "{}",
            prompt_of(&app)
        );
        assert_eq!(app.tabs[first].column_settings.depth_cm, 80.0);
    }

    #[test]
    fn column_sizes_use_the_shared_typed_number_reader() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        for (typed, expected) in [("25+5", 30.0), ("30,5", 30.5)] {
            let _ = app.update(Message::CommandInput("W".to_owned()));
            let _ = app.update(Message::CommandSubmit);
            let _ = app.update(Message::CommandInput(typed.to_owned()));
            let _ = app.update(Message::CommandSubmit);
            assert_eq!(app.tabs[i].column_settings.width_cm, expected);
        }
        let _ = app.update(Message::CommandInput("D".to_owned()));
        let _ = app.update(Message::CommandSubmit);
        let _ = app.update(Message::CommandInput("25+5".to_owned()));
        let _ = app.update(Message::CommandSubmit);
        assert_eq!(app.tabs[i].column_settings.depth_cm, 30.0);
        let _ = app.update(Message::CommandInput("W".to_owned()));
        let _ = app.update(Message::CommandSubmit);
        let _ = app.update(Message::CommandInput("9'".to_owned()));
        let _ = app.update(Message::CommandSubmit);
        assert_eq!(app.tabs[i].column_settings.width_cm, 30.5);
        assert!(last_error(&app).contains("Width must be a number in centimetres"));
    }

    /// Whether an entity takes its colour, linetype, line weight, transparency and
    /// linetype scale from its layer.
    fn is_bylayer(common: &codec::entities::EntityCommon) -> bool {
        common.color == codec::types::Color::ByLayer
            && common.linetype.is_empty()
            && common.line_weight == codec::types::LineWeight::ByLayer
            && common.transparency == codec::types::Transparency::ByLayer
            // His drawings' imperial linetypes in a metre drawing.
            && common.linetype_scale == 1.0 / 25.4
    }

    #[test]
    fn structural_objects_and_pieces_take_their_look_from_the_layer() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.current_entity_color = codec::types::Color::Index(1);

        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        let (_, drawn) = polyline_with_record(&app);
        assert!(is_bylayer(&drawn.common), "a drawn column is ByLayer");
        let (_, hatch) = hatch_piece(&app);
        assert!(is_bylayer(&hatch.common), "its state hatch is ByLayer");
        enter(&mut app);

        let rect = add_polyline(
            &mut app,
            &[(2.0, 0.0), (2.4, 0.0), (2.4, 0.8), (2.0, 0.8)],
            true,
        );
        if let Some(entity) = app.tabs[i].scene.document.get_entity_mut(rect) {
            entity.common_mut().color = codec::types::Color::Index(1);
        }
        assert_eq!(
            doc(&app).get_entity(rect).unwrap().common().color,
            codec::types::Color::Index(1),
            "the rectangle is red before Convert"
        );
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![rect]));
        enter(&mut app);
        assert!(
            doc(&app)
                .model_space_entities()
                .any(|e| matches!(e, EntityType::Insert(_)) && is_bylayer(e.common()))
                && doc(&app).get_entity(rect).is_none(),
            "a converted column is ByLayer"
        );

        let _ = app.run_command_line("OPENING");
        point(&mut app, 5.0, 5.0);
        point(&mut app, 6.0, 6.0);
        let mut parts = 0;
        for entity in doc(&app).entities() {
            let record = StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten();
            if matches!(
                record,
                Some(StructRecord::Object(StructKind::Opening))
                    | Some(StructRecord::Piece {
                        part: PieceKind::OpeningDiagonal,
                        ..
                    })
            ) {
                assert!(is_bylayer(entity.common()), "an opening part is ByLayer");
                parts += 1;
            }
        }
        assert_eq!(parts, 3, "the rectangle and its two diagonals");
    }

    #[test]
    fn a_size_the_drawing_cannot_hold_is_refused_and_changes_nothing() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, poly) = polyline_with_record(&app);
        let corners_before = corners(&poly);
        let record_before = StructRecord::read(doc(&app), object);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].scene.entity_revision;
        select(&mut app, object);

        let error_before = app.command_line.error_revision;
        type_in(&mut app, "struct_width", "1e308");
        assert_ne!(
            app.command_line.error_revision, error_before,
            "the refusal is reported"
        );
        assert!(last_error(&app).contains("finite"), "{}", last_error(&app));
        assert_eq!(StructRecord::read(doc(&app), object), record_before);
        assert_eq!(corners(&polyline_with_record(&app).1), corners_before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
    }

    #[test]
    fn a_typed_column_size_the_drawing_cannot_hold_is_refused_at_entry() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        let entities = entity_count(&app);
        let prompt = prompt_of(&app);
        let error_before = app.command_line.error_revision;

        type_text(&mut app, "1e308x30");
        assert_ne!(
            app.command_line.error_revision, error_before,
            "the refusal is reported"
        );
        assert!(last_error(&app).contains("finite"), "{}", last_error(&app));
        assert_eq!(prompt_of(&app), prompt, "the size is not taken");
        assert_eq!(entity_count(&app), entities);
    }

    #[test]
    fn a_column_size_edit_undoes_and_redoes_in_one_step_each() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, before) = polyline_with_record(&app);
        let corners_before = corners(&before);
        select(&mut app, object);
        let undo_before = app.tabs[i].history.undo_stack.len();

        type_in(&mut app, "struct_width", "50");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before + 1);
        let edited = corners(&polyline_with_record(&app).1);
        assert!(((edited[1].0 - edited[0].0) - 0.5).abs() < 1.0e-9);

        undo(&mut app);
        assert_eq!(corners(&polyline_with_record(&app).1), corners_before);
        assert_eq!(
            StructRecord::read(doc(&app), object),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 80.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );

        let _ = app.update(Message::Redo);
        assert_eq!(corners(&polyline_with_record(&app).1), edited);
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            undo_before + 1,
            "the redo is the same single step"
        );
    }

    #[test]
    fn a_multi_target_edit_with_one_target_that_cannot_plan_changes_nothing() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "40x80");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, poly) = polyline_with_record(&app);
        let corners_before = corners(&poly);
        // A column record on a plain line: its outline is not a rectangle, so its
        // change cannot be planned.
        let broken = add_line(&mut app, (5.0, 5.0), (6.0, 5.0));
        StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 70.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
        .write(&mut app.tabs[i].scene.document, broken)
        .expect("the record is stored");
        app.tabs[i].scene.selected.insert(object);
        app.tabs[i].scene.selected.insert(broken);
        app.tabs[i].properties.source_handles = vec![object, broken];

        let record_before = StructRecord::read(doc(&app), object);
        let broken_before = StructRecord::read(doc(&app), broken);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].scene.entity_revision;
        let dirty_before = app.tabs[i].dirty;

        type_in(&mut app, "struct_width", "50");
        assert!(
            last_error(&app).contains("rectangle"),
            "{}",
            last_error(&app)
        );
        assert_eq!(StructRecord::read(doc(&app), object), record_before);
        assert_eq!(corners(&polyline_with_record(&app).1), corners_before);
        assert_eq!(StructRecord::read(doc(&app), broken), broken_before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].scene.entity_revision, revision_before);
        assert_eq!(app.tabs[i].dirty, dirty_before);
    }

    /// Leaves the drawing room for `left` more handles: the next one after those is
    /// refused ("no free handle"), so the entity that needs it is not added.
    fn leave_handles(app: &mut OpenCADStudio, left: u64) {
        let document = &mut app.tabs[app.active_tab].scene.document;
        let next = u64::MAX - left;
        document.set_next_handle(next);
        document.header.handle_seed = next;
    }

    fn all_entities(app: &OpenCADStudio) -> Vec<EntityType> {
        let mut all: Vec<EntityType> = doc(app)
            .entities()
            .cloned()
            .map(crate::structural::without_path_ids)
            .collect();
        all.sort_by_key(|entity| entity.common().handle.value());
        all
    }

    /// A drawing whose layers `STR COL` and `STR COL HATCH` and whose application
    /// `TYREX_STRUCT` exist, as after any column was drawn, so that only handles can
    /// run out.
    fn app_with_column_layers() -> OpenCADStudio {
        let mut app = fresh_app(6);
        let scene = &mut app.tabs[app.active_tab].scene;
        scene.ensure_layer("STR COL");
        scene.ensure_layer("STR COL HATCH");
        scene.ensure_app_id(structural::APP_NAME);
        app
    }

    #[test]
    fn a_piece_the_drawing_refuses_takes_back_the_whole_column_commit() {
        let mut app = app_with_column_layers();
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        let before = all_entities(&app);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let dirty_before = app.tabs[i].dirty;

        // The column takes the last handle there is; its hatch is refused.
        leave_handles(&mut app, 1);
        point(&mut app, 5.0, 5.0);

        assert!(
            last_error(&app).contains("the entity was not added"),
            "{}",
            last_error(&app)
        );
        assert_eq!(all_entities(&app), before, "no half-made column is left");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].dirty, dirty_before);
        assert!(
            prompt_of(&app).starts_with("Column 30x60"),
            "the command is still at its prompt: {}",
            prompt_of(&app)
        );
    }

    /// A drawing whose layer `STR COL` and application `TYREX_STRUCT` exist but whose
    /// `STR COL HATCH` layer does not: the hatch's layer is created by the first
    /// column drawn.
    fn app_with_only_the_column_layer() -> OpenCADStudio {
        let mut app = fresh_app(6);
        let scene = &mut app.tabs[app.active_tab].scene;
        scene.ensure_layer("STR COL");
        scene.ensure_app_id(structural::APP_NAME);
        app
    }

    fn layer_names(app: &OpenCADStudio) -> Vec<String> {
        doc(app).layers.names().map(str::to_owned).collect()
    }

    #[test]
    fn a_piece_layer_created_by_a_commit_goes_with_its_undo_step() {
        let mut app = app_with_only_the_column_layer();
        let layers_before = layer_names(&app);
        let _ = app.run_command_line("COLUMN");
        point(&mut app, 0.0, 0.0);
        assert!(
            doc(&app).layers.contains("STR COL HATCH"),
            "created by the commit"
        );

        undo(&mut app);
        assert_eq!(
            layer_names(&app),
            layers_before,
            "undo leaves no empty hatch layer"
        );
        let _ = app.update(Message::Redo);
        assert!(
            doc(&app).layers.contains("STR COL HATCH"),
            "redo brings it back"
        );
    }

    #[test]
    fn the_piece_layers_of_a_wall_and_an_opening_go_with_their_undo_step() {
        let mut app = fresh_app(6);
        let scene = &mut app.tabs[app.active_tab].scene;
        scene.ensure_layer("STR WALL 25");
        scene.ensure_app_id(structural::APP_NAME);
        let layers_before = layer_names(&app);
        let _ = app.run_command_line("WALL");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 4.0, 0.0);
        enter(&mut app);
        let added: Vec<String> = layer_names(&app)
            .into_iter()
            .filter(|name| !layers_before.contains(name))
            .collect();
        assert!(!added.is_empty(), "the wall's piece layers are created");
        undo(&mut app);
        assert_eq!(layer_names(&app), layers_before, "undo leaves none of them");
        enter(&mut app);

        // The opening's diagonals share the object's layer, which exists here, so
        // there is nothing to leave behind either.
        let mut app = fresh_app(6);
        let scene = &mut app.tabs[app.active_tab].scene;
        scene.ensure_layer("STR OPENING");
        scene.ensure_app_id(structural::APP_NAME);
        let layers_before = layer_names(&app);
        let _ = app.run_command_line("OPENING");
        point(&mut app, 0.0, 0.0);
        point(&mut app, 2.0, 1.0);
        undo(&mut app);
        assert_eq!(layer_names(&app), layers_before);
    }

    #[test]
    fn a_failed_commit_leaves_no_layer_it_created_and_keeps_the_selection() {
        let mut app = app_with_only_the_column_layer();
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        let layers_before = layer_names(&app);
        let before = all_entities(&app);
        let selected_before = app.tabs[i].scene.selected.clone();
        let undo_before = app.tabs[i].history.undo_stack.len();

        // The column takes the last handle there is; its hatch is refused.
        leave_handles(&mut app, 1);
        point(&mut app, 5.0, 5.0);

        assert!(
            last_error(&app).contains("the entity was not added"),
            "{}",
            last_error(&app)
        );
        assert_eq!(all_entities(&app), before);
        assert_eq!(
            layer_names(&app),
            layers_before,
            "no empty hatch layer is left"
        );
        assert_eq!(app.tabs[i].scene.selected, selected_before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
    }

    #[test]
    fn a_piece_the_drawing_refuses_takes_back_every_object_of_a_convert_batch() {
        let mut app = app_with_column_layers();
        let i = app.active_tab;
        let first = add_polyline(
            &mut app,
            &[(0.0, 0.0), (0.4, 0.0), (0.4, 0.8), (0.0, 0.8)],
            true,
        );
        let second = add_polyline(
            &mut app,
            &[(2.0, 0.0), (2.4, 0.0), (2.4, 0.8), (2.0, 0.8)],
            true,
        );
        let _ = app.run_command_line("COLUMN");
        type_text(&mut app, "CONVERT");
        feed(&mut app, StepInput::SelectionComplete(vec![first, second]));
        let before = all_entities(&app);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let dirty_before = app.tabs[i].dirty;

        // The first rectangle's hatch fits, the second one's does not.
        leave_handles(&mut app, 1);
        enter(&mut app);

        assert!(
            last_error(&app).contains("the entity was not added"),
            "{}",
            last_error(&app)
        );
        assert_eq!(
            all_entities(&app),
            before,
            "neither rectangle is converted and no hatch is left over"
        );
        assert!(structural(&app).is_empty());
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before);
        assert_eq!(app.tabs[i].dirty, dirty_before);
    }

    #[test]
    fn a_column_state_edit_works_on_a_locked_hatch_layer() {
        let mut app = fresh_app(6);
        let _ = app.run_command_line("COLUMN");
        point(&mut app, 0.0, 0.0);
        enter(&mut app);
        let (object, _) = polyline_with_record(&app);
        let (hatch, _) = hatch_piece(&app);
        app.tabs[app.active_tab]
            .scene
            .document
            .layers
            .get_mut("STR COL HATCH")
            .expect("the hatch layer exists")
            .lock();

        select(&mut app, object);
        choose(&mut app, "struct_state", "Rotated");

        let (kept, rewritten) = hatch_piece(&app);
        assert_ne!(kept, hatch, "the INSERT switches to the Rotated definition");
        assert_eq!(rewritten.pattern.name, "SQUARE");
        assert_eq!(
            rewritten.paths[0].boundary_handles,
            vec![
                crate::modules::structure::column::test_support::outline_handle(doc(&app), object)
            ]
        );
        assert_eq!(
            doc(&app)
                .entities()
                .filter(|entity| matches!(entity, EntityType::Hatch(_)))
                .count(),
            4,
            "the two shared definitions each have their own state hatch and pick fill"
        );
    }

    #[test]
    fn a_typed_size_outside_the_range_or_finer_than_a_tenth_is_refused_by_every_tool() {
        let mut app = fresh_app(6);
        let i = app.active_tab;
        let _ = app.run_command_line("COLUMN");
        let prompt = prompt_of(&app);
        for (typed, reason) in [
            ("0.5x60", "from 1 to 1000"),
            ("1e-7x60", "from 1 to 1000"),
            ("30x1001", "from 1 to 1000"),
            ("30.04x60", "multiple of 0.1"),
            ("30x33.3333", "multiple of 0.1"),
        ] {
            refused(&mut app, reason, |a| {
                a.feed_command(StepInput::Text(typed.to_owned()))
            });
            assert_eq!(prompt_of(&app), prompt, "{typed} is not taken");
        }
        type_text(&mut app, "30.1x62.5");
        assert!(
            prompt_of(&app).starts_with("Column 30.1x62.5 Continuous"),
            "{}",
            prompt_of(&app)
        );
        enter(&mut app);

        let _ = app.run_command_line("BEAM");
        for (typed, reason) in [
            ("30x5000", "from 1 to 1000"),
            ("0.9x60", "from 1 to 1000"),
            ("30.04x60", "multiple of 0.1"),
        ] {
            type_text(&mut app, typed);
            assert!(
                prompt_of(&app).contains(reason),
                "{typed}: {}",
                prompt_of(&app)
            );
            assert_eq!(app.tabs[i].beam_settings.width_cm, 30.0, "{typed}");
        }
        type_text(&mut app, "30.5x62.5");
        assert!(
            prompt_of(&app).contains("Beam B 30.5x62.5"),
            "{}",
            prompt_of(&app)
        );
        enter(&mut app);

        let _ = app.run_command_line("WALL");
        for (typed, reason) in [
            ("0.4", "at least 1 cm"),
            ("5000", "from 1 to 1000"),
            ("25.55", "multiple of 0.1"),
        ] {
            type_text(&mut app, typed);
            assert!(
                prompt_of(&app).contains(reason),
                "{typed}: {}",
                prompt_of(&app)
            );
        }
        type_text(&mut app, "22.5");
        assert!(prompt_of(&app).contains("Wall 22.5"), "{}", prompt_of(&app));
    }
}

#[cfg(test)]
mod beam_tests;

#[cfg(test)]
mod output_tests;

#[cfg(test)]
mod slab_tests;

#[cfg(test)]
mod wall_tests;

#[cfg(test)]
mod follow_tests;

#[cfg(test)]
mod ribbon_tests;

#[cfg(test)]
mod options_tests;

#[cfg(test)]
mod style_tests;

#[cfg(test)]
mod units_tests;

#[cfg(test)]
mod colgroup_tests;

#[cfg(test)]
mod hatch_seed_tests;

#[cfg(test)]
mod labels_tests;

#[cfg(test)]
mod level_tests;
