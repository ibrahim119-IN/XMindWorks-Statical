//! The structural commands: `ETABSOUT` (the ETABS DXF export) and
//! `STRUCTCHECK` (the warnings the export also prints), and `STRSELECT`.
//!
//! The export answers for the drawing it was started on, by tab identity, so a
//! dialog that returns after the user changed tabs still writes the right one.
//! It never writes over the file of an open drawing, and a typed name of an
//! existing file is confirmed at the command line first.

use super::{Message, OpenCADStudio};
use crate::command::{CadCommand, CmdResult, InputKind};
use crate::structural::etabs::{dxf_path, same_file};
use crate::structural::{self, checks, etabs, model::Model, ChangeReport, RecordSource};
use glam::DVec3;
use iced::Task;
use std::path::{Path, PathBuf};

inventory::submit!(crate::command::CommandRegistration {
    names: &[
        "ETABSOUT",
        "STRUCTCHECK",
        "STRSCHEDULE",
        "STRSELECT",
        "COLGROUP",
        "STRNUMBER",
        "STRLABELS",
        "STRLEVEL",
        "STRPALETTE"
    ],
});

struct ScheduleHeight {
    default: Option<f64>,
}

impl CadCommand for ScheduleHeight {
    fn name(&self) -> &'static str {
        "STRSCHEDULE"
    }

    fn prompt(&self) -> String {
        match self.default {
            Some(height) => format!("Floor height in metres <{height:.2}>:"),
            None => "Floor height in metres:".to_owned(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::FreeText
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if text.trim().is_empty() {
            return Some(self.on_enter());
        }
        Some(match structural::schedule::parse_floor_height(text) {
            Ok(height) => CmdResult::Dispatch(format!("STRSCHEDULE_HEIGHT {height}")),
            Err(message) => CmdResult::RefuseEntry(message),
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.default {
            Some(height) => self
                .on_text_input(&height.to_string())
                .unwrap_or(CmdResult::ShowPrompt),
            None => CmdResult::ShowPrompt,
        }
    }
}

struct SchedulePoint {
    schedule: structural::schedule::Schedule,
}

impl CadCommand for SchedulePoint {
    fn name(&self) -> &'static str {
        "STRSCHEDULE"
    }

    fn prompt(&self) -> String {
        "Insertion point:".to_owned()
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::ShowPrompt
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        match serde_json::to_string(&(&self.schedule, point.to_array())) {
            Ok(value) => CmdResult::Dispatch(format!("STRSCHEDULE_INSERT {value}")),
            Err(error) => CmdResult::CancelWithMessage(error.to_string()),
        }
    }
}

/// The ETABSOUT file name prompt when FILEDIA is 0, as EXPORT asks: a blank
/// answer takes the default.
struct EtabsNamePrompt {
    default: String,
}

impl CadCommand for EtabsNamePrompt {
    fn name(&self) -> &'static str {
        "ETABSOUT"
    }

    fn prompt(&self) -> String {
        format!("Enter file name <{}>:", self.default)
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::FreeText
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let typed = text.trim();
        let name = if typed.is_empty() { self.default.as_str() } else { typed };
        Some(CmdResult::Dispatch(format!("ETABSOUT {name}")))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch(format!("ETABSOUT {}", self.default))
    }
}

/// The ETABSOUT overwrite question for a typed name of an existing file. Yes
/// writes the file; No, Enter and Escape leave it as it is.
struct EtabsOverwrite {
    tab: u64,
    path: PathBuf,
}

impl CadCommand for EtabsOverwrite {
    fn name(&self) -> &'static str {
        "ETABSOUT"
    }

    fn prompt(&self) -> String {
        format!(
            "ETABSOUT  \"{}\" exists. Overwrite? [Yes/No] <No>:",
            self.path.display()
        )
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        InputKind::SingleToken
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_ascii_uppercase();
        let dispatch = match word.as_str() {
            "" | "N" | "NO" => "ETABSOUT_NO".to_owned(),
            "Y" | "YES" => format!("ETABSOUT_WRITE {} {}", self.tab, self.path.display()),
            _ => return Some(CmdResult::ReportError("Yes or No, please.".to_string())),
        };
        Some(CmdResult::Dispatch(dispatch))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    /// Enter takes the default: leave the file as it is.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("ETABSOUT_NO".to_owned())
    }
}

impl OpenCADStudio {
    pub(super) fn dispatch_structure_export(&mut self, cmd: &str, i: usize) -> Option<Task<Message>> {
        let cmd = cmd.trim();
        let (verb, rest) = cmd.split_once(char::is_whitespace).unwrap_or((cmd, ""));
        let rest = rest.trim();
        match verb.to_ascii_uppercase().as_str() {
            "STRSCHEDULE" => {
                let command = ScheduleHeight {
                    default: structural::style::floor_height(&self.tabs[i].scene.document),
                };
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
                Some(Task::none())
            }
            "STRSCHEDULE_HEIGHT" => {
                match structural::schedule::parse_floor_height(rest) {
                    Ok(height) => {
                        match structural::schedule::build(&self.tabs[i].scene.document, height) {
                            Ok(schedule) => {
                                let command = SchedulePoint { schedule };
                                self.command_line.push_info(&command.prompt());
                                self.tabs[i].active_cmd = Some(Box::new(command));
                            }
                            Err(reasons) => {
                                for reason in reasons {
                                    self.command_line.push_error(&reason);
                                }
                            }
                        }
                    }
                    Err(message) => self.command_line.push_error(&message),
                }
                Some(Task::none())
            }
            "STRSCHEDULE_INSERT" => {
                match serde_json::from_str::<(structural::schedule::Schedule, [f64; 3])>(rest) {
                    Ok((schedule, point)) => self.insert_schedule(i, schedule, point),
                    Err(error) => self.command_line.push_error(&error.to_string()),
                }
                Some(Task::none())
            }
            "COLGROUP" if self.tabs[i].scene.selected.is_empty() => {
                let command = crate::modules::structure::colgroup::ColgroupCommand::default();
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
                Some(Task::none())
            }
            "COLGROUP" | "COLGROUP_APPLY" => {
                self.group_columns(i);
                Some(Task::none())
            }
            "STRNUMBER" => {
                let command = crate::modules::structure::labels::StrNumberCommand::default();
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
                Some(Task::none())
            }
            "STRNUMBER_APPLY" => {
                self.renumber_marks(i, rest);
                Some(Task::none())
            }
            // `STRLABELS on`, `STRLABELS off` and `STRLABELS units cm` answer at once; alone it
            // asks, `STRLABELS units` asks for the unit and `STRLABELS select` for the columns,
            // walls or column groups to label (STRLABELS_PICKED is its answer).
            "STRLABELS" | "STRLABELS_PICKED"
                if rest.is_empty()
                    || crate::modules::structure::labels::is_units(rest)
                    || crate::modules::structure::labels::is_select(rest) =>
            {
                self.start_strlabels(i, verb.eq_ignore_ascii_case("STRLABELS_PICKED"), rest);
                Some(Task::none())
            }
            "STRLABELS" | "STRLABELS_APPLY" => {
                self.set_labels(i, rest);
                Some(Task::none())
            }
            // The level of the selected slabs; with none selected it asks for them first.
            "STRLEVEL" | "STRLEVEL_PICKED" => {
                self.start_strlevel(i, verb.eq_ignore_ascii_case("STRLEVEL_PICKED"));
                Some(Task::none())
            }
            "STRLEVEL_APPLY" => {
                self.apply_strlevel(i, rest);
                Some(Task::none())
            }
            // An isolated footing under each picked column, with the sizes of the palette. Columns already
            // selected are founded at Enter.
            "STRFOOTING" | "STRFOOTING_PICKED" => {
                self.start_strfooting(i);
                Some(Task::none())
            }
            // Combine the selected footings whose reinforced outlines overlap into one combined footing
            // (one undo step); with fewer than two footings selected it asks for them first.
            "STRFOOTCOMBINE" | "STRFOOTCOMBINE_PICKED" => {
                self.start_strfootcombine(i, verb.eq_ignore_ascii_case("STRFOOTCOMBINE_PICKED"));
                Some(Task::none())
            }
            // One strip footing under the selected row of columns (one undo step); with fewer than two
            // columns selected it asks for them first.
            "STRFOOTSTRIP" | "STRFOOTSTRIP_PICKED" => {
                self.start_strfootstrip(i, verb.eq_ignore_ascii_case("STRFOOTSTRIP_PICKED"));
                Some(Task::none())
            }
            // The Properties button of the Structure tab. In the AutoCAD plugin STRPALETTE opens the properties
            // window; here that window is the Properties panel, which this shows and never hides (PROPERTIES toggles).
            "STRPALETTE" => {
                self.command_line
                    .push_output("STRPALETTE: the Properties panel is shown.");
                self.show_properties = true;
                self.ribbon.set_properties(true);
                Some(Task::none())
            }
            "STRSELECT" => {
                self.structural_select(i);
                Some(Task::none())
            }
            "STRUCTCHECK" => {
                self.structural_check(i);
                Some(Task::none())
            }
            "ETABSOUT" if rest.is_empty() && self.profile_variables.filedia => {
                Some(self.etabs_out_dialog(i))
            }
            // FILEDIA 0: the name at the command line, beside a saved drawing.
            "ETABSOUT" if rest.is_empty() => {
                let default = self.tabs[i]
                    .current_path
                    .as_deref()
                    .and_then(Path::parent)
                    .map_or_else(|| PathBuf::from("etabs.dxf"), |dir| dir.join("etabs.dxf"));
                let command = EtabsNamePrompt {
                    default: default.display().to_string(),
                };
                self.command_line.push_info(&command.prompt());
                self.tabs[i].active_cmd = Some(Box::new(command));
                Some(Task::none())
            }
            "ETABSOUT" => {
                let tab = self.tabs.get(i).map(|tab| tab.id).unwrap_or_default();
                Some(self.etabs_export(tab, Path::new(rest.trim_matches('"')), false))
            }
            // The inline forms the overwrite question dispatches to.
            "ETABSOUT_WRITE" => {
                let (id, path) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
                let Ok(tab) = id.parse::<u64>() else {
                    self.command_line
                        .push_error("ETABSOUT: the answer names no drawing; nothing was written.");
                    return Some(Task::none());
                };
                Some(self.etabs_export(tab, Path::new(path.trim().trim_matches('"')), true))
            }
            "ETABSOUT_NO" => {
                self.command_line.push_output("ETABSOUT: not written.");
                Some(Task::none())
            }
            _ => None,
        }
    }

    fn insert_schedule(
        &mut self,
        i: usize,
        schedule: structural::schedule::Schedule,
        point: [f64; 3],
    ) {
        use codec::entities::table::{CellRange, CellStylePropertyFlags};
        use codec::entities::{CellStyle, TableBuilder};
        let metre = match structural::units::metre_for(
            self.tabs[i].scene.document.header.insertion_units,
        ) {
            Ok(metre) => metre,
            Err(error) => {
                self.command_line.push_error(&error.to_string());
                return;
            }
        };
        let margins = structural::schedule::table_margins(&self.tabs[i].scene.document);
        let mut entities = Vec::new();
        for layout in schedule.tables(metre, margins) {
            let position = [
                point[0] + layout.offset[0],
                point[1] + layout.offset[1],
                point[2],
            ];
            if !position.iter().all(|value| value.is_finite()) {
                self.command_line
                    .push_error(&structural::StructError::NoOutline.to_string());
                return;
            }
            let mut table = TableBuilder::new(2 + layout.rows.len() + 1, layout.header.len())
                .at(codec::types::Vector3::new(
                    position[0],
                    position[1],
                    position[2],
                ))
                .row_height(layout.row_height)
                .build();
            for (column, width) in layout.column_widths.iter().enumerate() {
                table.set_column_width(column, *width);
            }
            table.set_cell_text(0, 0, &layout.title);
            table.merge_cells(CellRange::new(0, 0, 0, layout.header.len() - 1));
            for (row, cells) in std::iter::once(&layout.header)
                .chain(layout.rows.iter())
                .chain(std::iter::once(&layout.total))
                .enumerate()
            {
                for (column, text) in cells.iter().enumerate() {
                    table.set_cell_text(row + 1, column, text);
                }
            }
            for row in &mut table.rows {
                for cell in &mut row.cells {
                    let mut style = CellStyle::new();
                    style.property_flags = CellStylePropertyFlags::TEXT_HEIGHT;
                    style.text_height = layout.text_height;
                    cell.style = Some(style);
                    // The binary format, and AutoCAD with it, reads a cell's
                    // own text height from its content's format overrides.
                    for content in &mut cell.contents {
                        content.text_height = layout.text_height;
                        content.format_override_flags |=
                            CellStylePropertyFlags::TEXT_HEIGHT.bits() as i32;
                    }
                }
            }
            entities.push(codec::EntityType::Table(Box::new(table)));
        }
        let pending = self.begin_undo(i, "STRSCHEDULE", entities.len(), false);
        let result = (|| {
            for entity in entities {
                self.commit_entity_handle(entity)
                    .ok_or_else(|| structural::StructError::PieceRefused.to_string())?;
            }
            structural::style::set_floor_height(&mut self.tabs[i].scene, schedule.floor_height_m)
        })();
        match result {
            Ok(()) => {
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                for line in schedule.lines() {
                    self.command_line.push_output(&line);
                }
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    fn group_columns(&mut self, i: usize) {
        use crate::modules::structure::colgroup;
        let selected = self.tabs[i].scene.selected_handles_in_order();
        let plan = match colgroup::plan(&self.tabs[i].scene, &selected) {
            Ok(plan) => plan,
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        if plan.other != 0 {
            self.command_line.push_output(&format!(
                "{} selected objects are not columns; they are not grouped.",
                plan.other
            ));
        }
        if plan.already != 0 {
            self.command_line.push_output(&format!(
                "{} selected objects are already column groups.", plan.already
            ));
        }
        if plan.groups.is_empty() {
            self.command_line.push_output("COLGROUP: no columns selected.");
            return;
        }
        let pending = self.begin_undo(i, "COLGROUP", selected.len(), false);
        match colgroup::apply(&mut self.tabs[i].scene, plan) {
            Ok(groups) => {
                self.tabs[i].scene.replace_selection(groups.into_iter().collect());
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                self.refresh_properties();
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    /// STRLABELS: asks what to do with the labels. With columns, walls or column groups selected
    /// the answer applies to them alone and the prompt says how many; with none selected it
    /// applies to the beams' labels. `word` is `units` or `select` when typed; `picked` is the
    /// answer of Select: no such object again ends the command.
    fn start_strlabels(&mut self, i: usize, picked: bool, word: &str) {
        use crate::modules::structure::labels;
        let scene = &self.tabs[i].scene;
        let mut command = labels::StrLabelsCommand::new(
            structural::marks::labels_on(&scene.document),
            structural::marks::label_unit(&scene.document),
        );
        if labels::is_units(word) {
            command = command.asking_units();
        } else if labels::is_select(word) {
            command = command.selecting();
        } else {
            let (subjects, _) = labels::label_subjects(scene, &scene.selected_handles_in_order());
            if !subjects.is_empty() {
                let labelled = labels::labelled_among(scene, &subjects);
                command = command.for_objects(subjects.len(), labelled == subjects.len());
            } else if picked {
                self.command_line
                    .push_output("STRLABELS: no column, wall or column group selected.");
                return;
            }
            if word.is_empty() && !picked {
                self.command_line.push_info(labels::STRLABELS_HELP);
            }
        }
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
    }

    /// STRLEVEL: asks for the level of the selected slabs, or for the slabs when none is
    /// selected. `picked` is the answer of that question: no slab again ends the command.
    fn start_strlevel(&mut self, i: usize, picked: bool) {
        use crate::modules::structure::level::{slab_of, slabs_of, SlabPick, StrLevelCommand};
        let scene = &self.tabs[i].scene;
        let selected = scene.selected_handles_in_order();
        let slabs = slabs_of(scene, &selected);
        // A slab and its pick area selected together are one slab, not an object left out.
        let others = selected
            .iter()
            .filter(|handle| slab_of(scene, **handle).is_none())
            .count();
        let pick = match slabs.as_slice() {
            [(handle, _)] => SlabPick::of(scene, *handle).ok(),
            _ => None,
        };
        if others == 1 {
            self.command_line
                .push_output("1 selected object is not a slab; it is left out.");
        } else if others != 0 {
            self.command_line.push_output(&format!(
                "{others} selected objects are not slabs; they are left out."
            ));
        }
        let command = if slabs.is_empty() {
            if picked {
                self.command_line.push_output("STRLEVEL: no slab selected.");
                return;
            }
            StrLevelCommand::selecting()
        } else {
            StrLevelCommand::asking(
                slabs.iter().map(|(handle, _)| *handle).collect(),
                StrLevelCommand::default_level_cm(&slabs),
                pick,
            )
        };
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
    }

    /// STRFOOTING: the footing tool, with the selected columns when there are some, else asking for them.
    fn start_strfooting(&mut self, i: usize) {
        use crate::command::SelectionEntity;
        use crate::modules::structure::footing::{
            self, FootingCommand, KnownFooting,
        };
        let insunits = self.tabs[i].scene.document.header.insertion_units;
        if !matches!(insunits, 4 | 5 | 6) {
            self.command_line.push_error(
                "STRFOOTING: set the drawing units to millimetres, centimetres or metres first (UNITS).",
            );
            return;
        }
        let settings = self.tabs[i].footing_settings.clone();
        let doc = &self.tabs[i].scene.document;
        let project_founding = footing::project_founding(doc);
        let known: Vec<KnownFooting> = footing::footings(doc)
            .iter()
            .filter_map(|(_, kind, _)| KnownFooting::of(kind))
            .collect();
        let columns: Vec<SelectionEntity> = self.tabs[i]
            .scene
            .selected_handles_in_order()
            .into_iter()
            .filter_map(|handle| {
                let entity = doc.get_entity(handle)?.clone();
                footing::column_frame(&entity)?;
                Some(SelectionEntity { handle, entity, surface_area: None })
            })
            .collect();
        let command = if columns.is_empty() {
            FootingCommand::selecting(settings, insunits, project_founding, known)
        } else {
            FootingCommand::confirming(settings, insunits, project_founding, known, columns)
        };
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
    }

    /// STRFOOTCOMBINE: combines the selected footings when two or more are selected, else asks for
    /// them. `picked` is the answer of that question: fewer than two again ends the command.
    fn start_strfootcombine(&mut self, i: usize, picked: bool) {
        use crate::modules::structure::footing_combine::{footings_of, FootCombineCommand};
        let scene = &self.tabs[i].scene;
        let selected = scene.selected_handles_in_order();
        if footings_of(scene, &selected).len() >= 2 {
            match self.apply_footing_combine(i, selected) {
                Ok((name, count)) => self.command_line.push_output(&format!(
                    "STRFOOTCOMBINE: {count} footings combined into {name}."
                )),
                Err(message) => self.command_line.push_error(&if message.starts_with("STRFOOTCOMBINE") {
                    message
                } else {
                    format!("STRFOOTCOMBINE: {message}")
                }),
            }
            self.refresh_properties();
            return;
        }
        if picked {
            self.command_line
                .push_error("STRFOOTCOMBINE: select two or more footings.");
            return;
        }
        let command = FootCombineCommand::combine();
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
    }

    /// STRFOOTSTRIP: one strip footing under the selected columns when two or more are selected,
    /// else asks for them. `picked` is the answer of that question: fewer than two again ends it.
    fn start_strfootstrip(&mut self, i: usize, picked: bool) {
        use crate::modules::structure::footing_combine::FootCombineCommand;
        let scene = &self.tabs[i].scene;
        let selected = scene.selected_handles_in_order();
        let doc = &scene.document;
        let columns = selected
            .iter()
            .filter(|handle| {
                doc.get_entity(**handle)
                    .is_some_and(|entity| crate::modules::structure::footing::column_frame(entity).is_some())
            })
            .count();
        if columns >= 2 || picked {
            match self.apply_footing_strip(i, selected) {
                Ok((name, count)) => self.command_line.push_output(&format!(
                    "STRFOOTSTRIP: strip footing {name} under {count} columns."
                )),
                Err(message) => self.command_line.push_error(&if message.starts_with("STRFOOTSTRIP") {
                    message
                } else {
                    format!("STRFOOTSTRIP: {message}")
                }),
            }
            self.refresh_properties();
            return;
        }
        let command = FootCombineCommand::strip();
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
    }

    /// STRLEVEL_APPLY `<level cm> [<u> <v> <corners> <index> <way> <side>]`: the selected slabs get the level (0 takes it off),
    /// and the place of the mark when one is given (else the default place), as one undo step.
    fn apply_strlevel(&mut self, i: usize, words: &str) {
        use crate::modules::structure::level::slabs_of;
        use crate::structural::MarkSpot;
        let mut words = words
            .split_whitespace()
            .map(|word| word.parse::<f64>().ok());
        let Some(Some(cm)) = words.next() else {
            self.command_line.push_error("STRLEVEL: the level is missing.");
            return;
        };
        let place: Vec<Option<f64>> = words.by_ref().take(6).collect();
        let spot = match place.as_slice() {
            [Some(u), Some(v), Some(corners), Some(index), Some(way), Some(side)] => MarkSpot::At {
                u: *u,
                v: *v,
                edge: structural::FrameEdge {
                    corners: *corners as u16,
                    index: *index as u16,
                    reversed: *way < 0.0,
                    clockwise: *side < 0.0,
                },
            },
            _ => MarkSpot::Centre,
        };
        let scene = &self.tabs[i].scene;
        let slabs: Vec<_> = slabs_of(scene, &scene.selected_handles_in_order())
            .into_iter()
            .map(|(handle, _)| handle)
            .collect();
        let count = slabs.len();
        match self.apply_slab_level(i, slabs, cm, spot) {
            Ok(()) => {
                let slab = if count == 1 { "slab" } else { "slabs" };
                self.command_line.push_output(&if cm == 0.0 {
                    format!("STRLEVEL: the level is taken off {count} {slab}.")
                } else {
                    format!(
                        "STRLEVEL: level {} m set on {count} {slab}.",
                        structural::level_text(cm)
                    )
                });
            }
            Err(message) => self.command_line.push_error(&message),
        }
        self.refresh_properties();
    }

    /// STRNUMBER_APPLY `<scope> <order>`: renumbers the drawing's mark catalogue (see
    /// [`structural::marks::renumber`]) and stores it, as one undo step. No element is
    /// touched; the schedule shows the new marks the next time it is built.
    fn renumber_marks(&mut self, i: usize, words: &str) {
        use crate::modules::structure::labels;
        use crate::structural::marks;
        let mut words = words.split_whitespace();
        let (Some(scope), Some(order)) = (
            words.next().and_then(labels::scope_of),
            words.next().and_then(labels::order_of),
        ) else {
            self.command_line.push_error(
                "STRNUMBER: choose Columns, Beams, Walls or All, then Ascending or Descending.",
            );
            return;
        };
        let renumbered = match marks::renumber(&self.tabs[i].scene.document, scope, order) {
            Ok(renumbered) => renumbered,
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        let pending = self.begin_undo(i, "STRNUMBER", 0, false);
        // The new numbers are written on the plan in the same step: on the beams' labels when
        // they are on, and on the column, wall and column-group labels that exist (none is added).
        let beams_on = renumbered.labels_on();
        let written = marks::write(&mut self.tabs[i].scene.document, &renumbered).and_then(|()| {
            let scene = &mut self.tabs[i].scene;
            labels::plan_refresh(scene, beams_on)
                .and_then(|plans| structural::apply_labels(scene, plans))
                .map_err(|error| error.to_string())
        });
        match written {
            Ok(report) => {
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                let numbered = renumbered
                    .entries()
                    .iter()
                    .filter(|entry| scope.takes(entry.key.prefix))
                    .count();
                let plural = if numbered == 1 { "" } else { "s" };
                self.command_line
                    .push_output(&format!("STRNUMBER: {numbered} type{plural} numbered."));
                self.report_label_changes("STRNUMBER", &report);
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    /// STRLABELS_APPLY `<on|off>`: switches the labels, as one undo step. With columns, walls or
    /// column groups selected it switches theirs alone ([`Self::set_object_labels`]); with none
    /// it switches the beams' labels. On numbers every type that has no mark (smallest section
    /// first) and writes the label of every beam (a label already there is rewritten when it
    /// differs, so a drawing labelled by an older build is brought up to date) and rewrites the
    /// column, wall and column-group labels that exist, adding none; off erases the beams'
    /// labels and keeps the numbers, and leaves the others as they are. A label that a lock
    /// holds (see [`labels::STRLABELS_HELP`]) is left as it is either way.
    /// `units <mm|cm|m>` sets the label unit instead ([`Self::set_label_units`]).
    fn set_labels(&mut self, i: usize, words: &str) {
        use crate::modules::structure::labels;
        use crate::structural::marks;
        let mut words = words.split_whitespace();
        let first = words.next();
        if first.is_some_and(labels::is_units) {
            self.set_label_units(i, words.next());
            return;
        }
        let Some(on) = first.and_then(labels::state_of) else {
            self.command_line
                .push_error("STRLABELS: choose On, Off or Units.");
            return;
        };
        let scene = &self.tabs[i].scene;
        if !marks::can_store(&scene.document) {
            self.command_line
                .push_error("STRLABELS: this drawing cannot hold the mark catalogue.");
            return;
        }
        let (subjects, left_out) =
            labels::label_subjects(scene, &scene.selected_handles_in_order());
        if !subjects.is_empty() {
            self.set_object_labels(i, on, subjects, left_out);
            return;
        }
        let was_on = match marks::read(&scene.document) {
            Ok(catalogue) => catalogue.is_some_and(|catalogue| catalogue.labels_on()),
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        // Planned from the drawing as it is, before anything is written.
        let types = if on {
            match marks::types_in(&scene.document) {
                Ok(types) => types,
                Err(message) => {
                    self.command_line.push_error(&message);
                    return;
                }
            }
        } else {
            Default::default()
        };
        let erase = if on { Vec::new() } else { labels::plan_erase(scene) };
        if !on && !was_on && erase.is_empty() {
            self.command_line
                .push_output("STRLABELS: the beam labels are already off.");
            return;
        }
        let pending = self.begin_undo(i, "STRLABELS", 0, false);
        let scene = &mut self.tabs[i].scene;
        let written = (|| -> Result<ChangeReport, String> {
            let mut catalogue = marks::read(&scene.document)?.unwrap_or_default();
            catalogue.assign_missing(types)?;
            catalogue.set_labels_on(on);
            marks::write(&mut scene.document, &catalogue)?;
            let plans = if on {
                labels::plan_all(scene).map_err(|error| error.to_string())?
            } else {
                erase
            };
            structural::apply_labels(scene, plans).map_err(|error| error.to_string())
        })();
        match written {
            Ok(report) => {
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                self.command_line.push_output(&format!(
                    "STRLABELS: beam labels {}.",
                    if on { "on" } else { "off" }
                ));
                self.report_label_changes("STRLABELS", &report);
                self.refresh_properties();
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    /// STRLABELS_APPLY `<on|off>` over the selected columns, walls and column groups
    /// (`subjects`; `left_out` other structural objects were selected), as one undo step. On
    /// writes the label of each (one already there is rewritten when it differs) and gives a
    /// type that has no mark its number; off erases theirs alone. The beams' labels and the
    /// drawing's switch are not touched, and a label that a lock holds is left as it is. A
    /// column group's labels (one per member column) are written in model space, outside the
    /// block and owned by the group's insert, never in the block definition.
    fn set_object_labels(
        &mut self,
        i: usize,
        on: bool,
        subjects: Vec<codec::Handle>,
        left_out: usize,
    ) {
        use crate::modules::structure::labels;
        use crate::structural::marks;
        if left_out != 0 {
            let plural = if left_out == 1 { "" } else { "s" };
            self.command_line.push_output(&format!(
                "STRLABELS: {left_out} other selected object{plural} (beams, slabs, openings) left out."
            ));
        }
        let scene = &self.tabs[i].scene;
        let count = subjects.len();
        let noun = if count == 1 { "object" } else { "objects" };
        let erase = if on {
            Vec::new()
        } else {
            labels::plan_erase_of(scene, &subjects)
        };
        if !on && erase.is_empty() {
            self.command_line
                .push_output(&format!("STRLABELS: the selected {noun} have no labels."));
            return;
        }
        // Planned from the drawing as it is, before anything is written.
        let types = if on {
            match marks::types_in(&scene.document) {
                Ok(types) => types,
                Err(message) => {
                    self.command_line.push_error(&message);
                    return;
                }
            }
        } else {
            Default::default()
        };
        let pending = self.begin_undo(i, "STRLABELS", 0, false);
        let scene = &mut self.tabs[i].scene;
        let written = (|| -> Result<ChangeReport, String> {
            let plans = if on {
                let mut catalogue = marks::read(&scene.document)?.unwrap_or_default();
                catalogue.assign_missing(types)?;
                marks::write(&mut scene.document, &catalogue)?;
                labels::plan_objects_on(scene, &subjects).map_err(|error| error.to_string())?
            } else {
                erase
            };
            structural::apply_labels(scene, plans).map_err(|error| error.to_string())
        })();
        match written {
            Ok(report) => {
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                self.command_line.push_output(&format!(
                    "STRLABELS: labels {} for {count} selected {noun}.",
                    if on { "on" } else { "off" }
                ));
                self.report_label_changes("STRLABELS", &report);
                self.refresh_properties();
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    /// STRLABELS_APPLY `units <mm|cm|m>`: sets the unit the labels write their sizes in, for the
    /// whole drawing (every plan of it shares the catalogue), as one undo step. Every label that
    /// exists is rewritten in the new unit: the beams' when their labels are on, and any column,
    /// wall or column group's that was labelled; with no label to rewrite the choice is only
    /// stored, and labels written later take it. The unit may be changed at any time, after the
    /// elements are drawn. Choosing the unit the labels already have rewrites every label that
    /// differs from what its type now says and draws a missing beam label, as the switch does;
    /// with nothing to rewrite it changes nothing. A label that a lock holds is left as it is.
    fn set_label_units(&mut self, i: usize, word: Option<&str>) {
        use crate::modules::structure::labels;
        use crate::structural::marks;
        let Some(unit) = word.and_then(labels::unit_of) else {
            self.command_line
                .push_error("STRLABELS: choose mm, cm or m for the label units.");
            return;
        };
        let scene = &self.tabs[i].scene;
        if !marks::can_store(&scene.document) {
            self.command_line
                .push_error("STRLABELS: this drawing cannot hold the mark catalogue.");
            return;
        }
        let mut catalogue = match marks::read(&scene.document) {
            Ok(catalogue) => catalogue.unwrap_or_default(),
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        let same = catalogue.label_unit() == unit;
        if same && !catalogue.labels_on() {
            match labels::plan_refresh(scene, false) {
                Ok(plans) if plans.is_empty() => {
                    self.command_line.push_output(&format!(
                        "STRLABELS: the label units are already {}.",
                        unit.word()
                    ));
                    return;
                }
                Ok(_) => {}
                Err(error) => {
                    self.command_line.push_error(&error.to_string());
                    return;
                }
            }
        }
        let pending = self.begin_undo(i, "STRLABELS", 0, false);
        let scene = &mut self.tabs[i].scene;
        let written = (|| -> Result<ChangeReport, String> {
            if !same {
                catalogue.set_label_unit(unit);
                marks::write(&mut scene.document, &catalogue)?;
            }
            let plans = labels::plan_refresh(scene, catalogue.labels_on())
                .map_err(|error| error.to_string())?;
            structural::apply_labels(scene, plans).map_err(|error| error.to_string())
        })();
        match written {
            Ok(report) => {
                self.tabs[i].dirty = true;
                if let Some(pending) = pending {
                    self.commit_undo_delta(i, pending);
                }
                self.command_line
                    .push_output(&format!("STRLABELS: label units {}.", unit.word()));
                self.report_label_changes("STRLABELS", &report);
                self.refresh_properties();
            }
            Err(message) => {
                if let Some(pending) = pending {
                    self.rollback_undo_delta(i, pending);
                }
                self.command_line.push_error(&message);
            }
        }
    }

    /// Says what a label change did, in one line, then its notices.
    fn report_label_changes(&mut self, command: &str, report: &ChangeReport) {
        let written = report.added.len() + report.regenerated.len();
        if written != 0 {
            let plural = if written == 1 { "" } else { "s" };
            self.command_line
                .push_output(&format!("{command}: {written} label{plural} written."));
        }
        if !report.removed.is_empty() {
            let plural = if report.removed.len() == 1 { "" } else { "s" };
            self.command_line.push_output(&format!(
                "{command}: {} label{plural} erased.",
                report.removed.len()
            ));
        }
        for notice in &report.notices {
            self.command_line.push_output(notice);
        }
    }

    fn structural_select(&mut self, i: usize) {
        let scene = &mut self.tabs[i].scene;
        let handles: Vec<_> = match scene.structural_record_handles() {
            Some(handles) => handles.iter().copied().collect(),
            None => scene
                .document
                .entities()
                .filter(|entity| structural::carries_record(entity.common(), &scene.document))
                .map(|entity| entity.common().handle)
                .collect(),
        };
        let selected = scene.selectable_now(&handles);
        if selected.is_empty() {
            self.command_line
                .push_output("STRSELECT: no selectable structural objects in this space.");
            return;
        }
        let count = selected.len();
        scene.replace_selection(selected.into_iter().collect());
        self.command_line
            .push_output(&format!("STRSELECT: {count} structural objects selected."));
        self.refresh_properties();
    }

    /// The save dialog for ETABSOUT. The result carries the tab it was started on.
    fn etabs_out_dialog(&self, i: usize) -> Task<Message> {
        let tab = self.tabs[i].id;
        Task::perform(
            async {
                crate::sys::file_dialog()
                    .set_title("Export ETABS DXF")
                    .set_file_name("etabs.dxf")
                    .add_filter("DXF Files", &["dxf"])
                    .save_file()
                    .await
                    .map(|handle| crate::sys::handle_path(&handle))
            },
            move |path| Message::EtabsOutPath(tab, path),
        )
    }

    /// The dialog returned `path` for the drawing `tab`. The dialog has already
    /// confirmed any overwrite.
    pub(in crate::app) fn etabs_out_picked(&mut self, tab: u64, path: PathBuf) -> Task<Message> {
        self.etabs_export(tab, &path, true)
    }

    /// Prints the checks of tab `i`'s drawing: each warning, then the count.
    fn structural_check(&mut self, i: usize) {
        let model = match Model::read(&self.tabs[i].scene.document) {
            Ok(model) => model,
            Err(error) => {
                self.command_line
                    .push_error(&format!("STRUCTCHECK: {error}"));
                return;
            }
        };
        for note in &model.unsupported {
            self.command_line
                .push_error(&format!("STRUCTCHECK: not checked: {note}"));
        }
        let warnings = checks::run(&model);
        report_warnings(&mut self.command_line, &warnings);
    }

    /// Exports the drawing of tab `tab` to `path` as ETABS DXF. Warnings print
    /// but never stop the export. An object the export cannot take, or an open
    /// boundary, is named and left out. `confirmed` says the user already agreed
    /// to replace an existing file.
    fn etabs_export(&mut self, tab: u64, path: &Path, confirmed: bool) -> Task<Message> {
        let Some(i) = self.tabs.iter().position(|open| open.id == tab) else {
            self.command_line
                .push_error("ETABSOUT: the drawing is no longer open; nothing was written.");
            return Task::none();
        };
        let path = match dxf_path(path) {
            Ok(path) => path,
            Err(error) => {
                self.command_line.push_error(&format!("ETABSOUT: {error}"));
                return Task::none();
            }
        };
        let open_as_file = self.tabs.iter().any(|open| {
            open.current_path
                .as_deref()
                .is_some_and(|file| same_file(file, &path))
        });
        if open_as_file {
            self.command_line.push_error(&format!(
                "ETABSOUT: \"{}\" is the file of an open drawing; choose another name. Nothing was written.",
                path.display()
            ));
            return Task::none();
        }
        let model = match Model::read(&self.tabs[i].scene.document) {
            Ok(model) => model,
            Err(error) => {
                self.command_line.push_error(&format!("ETABSOUT: {error}"));
                return Task::none();
            }
        };
        let export = match etabs::export(&model) {
            Ok(export) => export,
            Err(reasons) => {
                for reason in &reasons {
                    self.command_line.push_error(&format!("ETABSOUT: {reason}"));
                }
                self.command_line
                    .push_error("ETABSOUT: nothing was written.");
                return Task::none();
            }
        };
        if !confirmed && path.exists() {
            let question = EtabsOverwrite { tab, path };
            self.command_line.push_info(&question.prompt());
            self.tabs[i].active_cmd = Some(Box::new(question));
            return Task::none();
        }
        let warnings = checks::run(&model);
        if let Err(error) =
            crate::io::save_as_version(&export.document, &path, codec::DxfVersion::AC1032)
        {
            self.command_line.push_error(&format!("ETABSOUT: {error}"));
            return Task::none();
        }
        self.command_line
            .push_output(&format!("ETABSOUT: wrote \"{}\"", path.display()));
        for (layer, count) in &export.layers {
            self.command_line.push_output(&format!(
                "  {layer}: {} line(s), {} polyline(s)",
                count.lines, count.polylines
            ));
        }
        for note in &export.notes {
            self.command_line
                .push_output(&format!("ETABSOUT: note: {note}"));
        }
        for skipped in &export.skipped {
            self.command_line
                .push_error(&format!("ETABSOUT: not exported: {skipped}"));
        }
        report_warnings(&mut self.command_line, &warnings);
        Task::none()
    }
}

/// Prints the warnings one per line, then their count, or that there are none.
fn report_warnings(command_line: &mut crate::ui::CommandLine, warnings: &[String]) {
    if warnings.is_empty() {
        command_line.push_output("No structural warnings.");
        return;
    }
    for warning in warnings {
        command_line.push_output(warning);
    }
    command_line.push_output(&format!("{} structural warning(s).", warnings.len()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::document::DocumentTab;
    use crate::app::test_outcome::refused;
    use crate::command::StepInput;
    use crate::structural::model::test_support::{column_record, place, polyline};

    /// A new drawing in metres, the unit the ETABS export and its checks need.
    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = 6;
        app
    }

    fn schedule_app() -> OpenCADStudio {
        let mut app = fresh_app();
        let i = app.active_tab;
        app.tabs[i].scene.document = structural::schedule::test_support::span_drawing(-1.0);
        app
    }

    #[test]
    fn strschedules_prompts_tables_saved_default_and_one_undo() {
        use codec::entities::table::{CellRange, CellStylePropertyFlags};
        let mut app = schedule_app();
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        submit(&mut app, "STRSCHEDULE");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Floor height in metres:"
        );
        submit(&mut app, "");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Floor height in metres:"
        );
        for invalid in ["0", "320", "-1", "nan"] {
            let _ = app.update(Message::CommandInput(invalid.to_owned()));
            refused(&mut app, structural::schedule::HEIGHT_MESSAGE, |app| {
                app.update(Message::CommandSubmit)
            });
            assert_eq!(
                app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
                "Floor height in metres:"
            );
        }
        submit(&mut app, "3,2");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Insertion point:"
        );
        assert_eq!(
            structural::style::floor_height(&app.tabs[i].scene.document),
            None
        );
        submit(&mut app, "10,20");
        let tables: Vec<_> = app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Table(table) => Some(table),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2);
        assert_eq!(
            tables[0].cell_text(0, 0),
            Some("COLUMN SCHEDULE (floor height 3.20 m)")
        );
        assert_eq!(tables[0].cell_text(2, 0), Some("C1"));
        assert_eq!(tables[0].cell_text(2, 1), Some("30x30"));
        assert_eq!(tables[0].cell_text(2, 2), Some("Continuous"));
        assert_eq!(tables[0].cell_text(2, 3), Some("2"));
        // Two .09 m2 columns count .09*(3.20-.12)*2=.5544 -> .55 m3.
        assert_eq!(tables[0].cell_text(2, 4), Some("0.55"));
        assert_eq!(tables[1].cell_text(0, 0), Some("BEAM SCHEDULE"));
        assert_eq!(tables[1].cell_text(2, 1), Some("25x60"));
        assert_eq!(tables[1].cell_text(2, 4), Some("5.00"));
        assert_eq!(tables[1].cell_text(2, 5), Some("0.60"));
        for table in &tables {
            assert_eq!(table.common.layer, app.tabs[i].active_layer);
            assert_eq!(
                table.merged_ranges,
                vec![CellRange::new(0, 0, 0, table.column_count() - 1)]
            );
            assert!(table.rows.iter().all(|row| row.height == 0.40));
            assert!(table.rows.iter().flat_map(|row| &row.cells).all(|cell| cell
                .style
                .as_ref()
                .unwrap()
                .text_height
                == 0.15));
            // A saved DWG, and AutoCAD with it, take the height from each
            // content's own format.
            let contents: Vec<_> = table
                .rows
                .iter()
                .flat_map(|row| &row.cells)
                .flat_map(|cell| &cell.contents)
                .collect();
            assert!(contents.len() > table.column_count());
            let flag = CellStylePropertyFlags::TEXT_HEIGHT.bits() as i32;
            assert!(contents.iter().all(|content| content.text_height == 0.15
                && content.format_override_flags & flag == flag));
        }
        assert_eq!(
            structural::style::floor_height(&app.tabs[i].scene.document),
            Some(3.20)
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 1);
        assert!(app
            .command_line
            .history_plain_text()
            .contains("Schedule: 2 columns in 1 types (0.55 m3), 1 beams in 1 types (0.60 m3)."));
        submit(&mut app, "STRSCHEDULE");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Floor height in metres <3.20>:"
        );
        submit(&mut app, "");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Insertion point:"
        );
        let _ = app.update(Message::CommandEscape);
        submit(&mut app, "U");
        assert_eq!(
            structural::style::floor_height(&app.tabs[i].scene.document),
            None
        );
        assert_eq!(
            app.tabs[i]
                .scene
                .document
                .model_space_entities()
                .filter(|entity| matches!(entity, codec::EntityType::Table(_)))
                .count(),
            0
        );
    }

    #[test]
    fn strschedules_tables_follow_the_table_styles_margins() {
        // A metre drawing whose table style keeps AutoCAD's millimetre
        // margins (1.5 units): the widths and rows of
        // schedule::tests::wide_margins_widen_the_columns_and_raise_the_rows.
        let mut app = schedule_app();
        let i = app.active_tab;
        for object in app.tabs[i].scene.document.objects.values_mut() {
            if let codec::objects::ObjectType::TableStyle(style) = object {
                style.set_margins(1.5);
            }
        }
        for text in ["STRSCHEDULE", "3.2", "10,20"] {
            submit(&mut app, text);
        }
        let tables: Vec<_> = app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Table(table) => Some(table),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2);
        let widths: Vec<_> = tables[0]
            .columns
            .iter()
            .map(|column| column.width)
            .collect();
        assert_eq!(widths, [3.9, 4.9, 4.6, 3.9, 5.1]);
        for table in &tables {
            assert!(table.rows.iter().all(|row| row.height == 3.3));
        }
    }

    #[test]
    fn strschedules_undo_restores_a_previous_floor_height() {
        let mut app = schedule_app();
        let i = app.active_tab;
        structural::style::set_floor_height(&mut app.tabs[i].scene, 3.20).unwrap();
        for text in ["STRSCHEDULE", "4", "10,20", "U"] {
            submit(&mut app, text);
        }
        assert_eq!(
            structural::style::floor_height(&app.tabs[i].scene.document),
            Some(3.20)
        );
        assert!(!app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .any(|entity| matches!(entity, codec::EntityType::Table(_))));
    }

    #[test]
    fn strschedules_escape_at_either_prompt_changes_nothing() {
        for point_prompt in [false, true] {
            let mut app = schedule_app();
            let i = app.active_tab;
            let entities: Vec<_> = app.tabs[i].scene.document.entities().cloned().collect();
            let objects = app.tabs[i].scene.document.objects.clone();
            let selection = app.tabs[i].scene.selected.clone();
            let revision = app.tabs[i].scene.entity_revision;
            let steps = app.tabs[i].history.undo_stack.len();
            submit(&mut app, "STRSCHEDULE");
            if point_prompt {
                submit(&mut app, "3.20");
            }
            let _ = app.update(Message::CommandEscape);
            assert!(app.tabs[i].active_cmd.is_none());
            assert_eq!(
                app.tabs[i]
                    .scene
                    .document
                    .entities()
                    .cloned()
                    .collect::<Vec<_>>(),
                entities
            );
            assert_eq!(app.tabs[i].scene.document.objects, objects);
            assert_eq!(app.tabs[i].scene.selected, selection);
            assert_eq!(app.tabs[i].scene.entity_revision, revision);
            assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
        }
    }

    #[test]
    fn strschedules_a_refusal_prints_and_changes_nothing() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let objects = app.tabs[i].scene.document.objects.clone();
        let steps = app.tabs[i].history.undo_stack.len();
        let revision = app.tabs[i].scene.entity_revision;
        let selection = app.tabs[i].scene.selected.clone();
        submit(&mut app, "STRSCHEDULE");
        let _ = app.update(Message::CommandInput("3.20".to_owned()));
        refused(&mut app, "No columns or beams to schedule.", |app| {
            app.update(Message::CommandSubmit)
        });
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(app.tabs[i].scene.document.model_space_entities().count(), 0);
        assert_eq!(app.tabs[i].scene.document.objects, objects);
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
        assert_eq!(app.tabs[i].scene.entity_revision, revision);
        assert_eq!(app.tabs[i].scene.selected, selection);
        assert_eq!(
            structural::style::floor_height(&app.tabs[i].scene.document),
            None
        );
    }

    /// A metres drawing with one slab that has an open boundary (a warning).
    fn drawing_with_one_warning(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let column = polyline(
            &mut app.tabs[i].scene.document,
            &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7]],
            false,
        );
        place(
            &mut app.tabs[i].scene.document,
            column,
            &crate::structural::model::test_support::slab_record(20.0),
        );
    }

    /// A metres drawing with one closed column, which the export writes.
    fn drawing_with_closed_column(app: &mut OpenCADStudio) {
        let i = app.active_tab;
        let column = polyline(
            &mut app.tabs[i].scene.document,
            &[[10.0, 0.0], [10.3, 0.0], [10.3, 0.7], [10.0, 0.7]],
            true,
        );
        place(
            &mut app.tabs[i].scene.document,
            column,
            &column_record(30.0, 70.0),
        );
    }

    /// A temporary file name unique to this test process and `name`.
    fn temp_file(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("tyrex_etabs_{}_{name}", std::process::id()))
    }

    fn submit(app: &mut OpenCADStudio, text: &str) {
        use crate::app::test_outcome::succeeds;
        succeeds(app, |app| {
            app.update(Message::CommandInput(text.to_owned()))
        });
        succeeds(app, |app| app.update(Message::CommandSubmit));
    }

    fn beam(app: &mut OpenCADStudio, section: &str, a: &str, b: &str) {
        for text in ["BEAM", section, a, b, "", ""] {
            submit(app, text);
        }
    }

    fn export_path(name: &str) -> PathBuf {
        PathBuf::from(r"L:\TYREX_CAD\TYREX-CAD-build\logs")
            .join(format!("s1-u3b-{}-{name}.dxf", std::process::id()))
    }

    #[test]
    fn etabsout_refuses_coincident_and_overlapping_beams_of_different_sections() {
        // Both spans 0..3 share 0..3; spans 0..3 and 1..3 share 1..3,
        // so their shared locations start at (0,0) and (1,0) metres.
        for (name, a, b, location) in [
            ("coincident", "0,0", "3,0", "(0.00, 0.00)"),
            ("overlap", "1,0", "3,0", "(1.00, 0.00)"),
        ] {
            let mut app = fresh_app();
            beam(&mut app, "30x70", "0,0", "3,0");
            beam(&mut app, "35x70", a, b);
            let path = export_path(name);
            let _ = std::fs::remove_file(&path);
            let _ = app.update(Message::CommandInput(format!(
                "ETABSOUT {}",
                path.display()
            )));
            refused(&mut app, "nothing was written", |app| {
                app.update(Message::CommandSubmit)
            });
            let history = app.command_line.history_plain_text();
            assert!(!path.exists(), "{history}");
            let refusal = history.lines().find(|line| {
                line.contains(location) && line.contains("B 30x70") && line.contains("B 35x70")
            });
            assert!(refusal.is_some_and(|line| line.contains(" m")), "{history}");
            assert!(history.contains("nothing was written"), "{history}");
        }
    }

    #[test]
    fn etabsout_writes_coincident_beams_of_the_same_section_once() {
        let mut app = fresh_app();
        beam(&mut app, "30x70", "0,0", "3,0");
        beam(&mut app, "30x70", "3,0", "0,0");
        let path = export_path("same-section");
        let _ = std::fs::remove_file(&path);
        submit(&mut app, &format!("ETABSOUT {}", path.display()));
        let bytes = std::fs::read(&path).expect("the export is written");
        let _ = std::fs::remove_file(&path);
        let loaded = crate::io::load_bytes("etabs.dxf", bytes).expect("the export reloads");
        let frames: Vec<_> = loaded
            .model_space_entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Line(line) => Some((
                    line.common.layer.as_str(),
                    [line.start.x, line.start.y],
                    [line.end.x, line.end.y],
                )),
                _ => None,
            })
            .collect();
        assert_eq!(frames, vec![("DXF B 30x70", [0.0, 0.0], [3.0, 0.0])]);
    }

    #[test]
    fn etabsout_crossing_grid_has_the_expected_nodes_and_frames() {
        let mut app = fresh_app();
        // Two horizontal spans y=1,2 and two vertical spans x=1,2, all from
        // 0 to 3: four interior crossings split each span into three frames.
        // Their eight outside ends plus four crossings give twelve nodes.
        for (a, b) in [
            ("0,1", "3,1"),
            ("0,2", "3,2"),
            ("1,0", "1,3"),
            ("2,0", "2,3"),
        ] {
            beam(&mut app, "30x70", a, b);
        }
        let path = export_path("grid");
        let _ = std::fs::remove_file(&path);
        submit(&mut app, &format!("ETABSOUT {}", path.display()));
        let bytes = std::fs::read(&path).expect("the export is written");
        let _ = std::fs::remove_file(&path);
        let loaded = crate::io::load_bytes("etabs.dxf", bytes).expect("the export reloads");
        let frames: Vec<_> = loaded
            .model_space_entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Line(line) => {
                    Some(([line.start.x, line.start.y], [line.end.x, line.end.y]))
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            frames,
            vec![
                ([0.0, 1.0], [1.0, 1.0]),
                ([1.0, 1.0], [2.0, 1.0]),
                ([2.0, 1.0], [3.0, 1.0]),
                ([0.0, 2.0], [1.0, 2.0]),
                ([1.0, 2.0], [2.0, 2.0]),
                ([2.0, 2.0], [3.0, 2.0]),
                ([1.0, 0.0], [1.0, 1.0]),
                ([1.0, 1.0], [1.0, 2.0]),
                ([1.0, 2.0], [1.0, 3.0]),
                ([2.0, 0.0], [2.0, 1.0]),
                ([2.0, 1.0], [2.0, 2.0]),
                ([2.0, 2.0], [2.0, 3.0]),
            ]
        );
        let mut nodes: Vec<_> = frames.iter().flat_map(|(a, b)| [*a, *b]).collect();
        nodes.sort_by(|a, b| a[0].total_cmp(&b[0]).then(a[1].total_cmp(&b[1])));
        nodes.dedup();
        assert_eq!(
            nodes,
            vec![
                [0.0, 1.0],
                [0.0, 2.0],
                [1.0, 0.0],
                [1.0, 1.0],
                [1.0, 2.0],
                [1.0, 3.0],
                [2.0, 0.0],
                [2.0, 1.0],
                [2.0, 2.0],
                [2.0, 3.0],
                [3.0, 1.0],
                [3.0, 2.0],
            ]
        );
    }

    #[test]
    fn structcheck_prints_each_warning_and_its_count() {
        let mut app = fresh_app();
        drawing_with_one_warning(&mut app);
        let _ = app.dispatch_command("STRUCTCHECK");
        let history = app.command_line.history_plain_text();
        assert!(history.contains("boundary is open"), "{history}");
        // Each of its three vertices also stands on no support: 3 + 1 warnings.
        assert!(history.contains("4 structural warning(s)."), "{history}");
    }

    #[test]
    fn structcheck_says_so_when_there_is_nothing_to_warn_about() {
        let mut app = fresh_app();
        let _ = app.dispatch_command("STRUCTCHECK");
        let history = app.command_line.history_plain_text();
        assert!(history.contains("No structural warnings."), "{history}");
    }

    #[test]
    fn etabsout_writes_the_dxf_and_reports_layers_and_warnings() {
        let mut app = fresh_app();
        drawing_with_closed_column(&mut app);
        drawing_with_one_warning(&mut app);
        let path = temp_file("typed.dxf");
        let _ = std::fs::remove_file(&path);

        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        let history = app.command_line.history_plain_text();
        assert!(path.exists(), "{history}");
        assert!(history.contains("ETABSOUT: wrote"), "{history}");
        assert!(
            history.contains("DXF Col: 0 line(s), 1 polyline(s)"),
            "{history}"
        );
        assert!(
            history.contains("not exported: Slab"),
            "the open slab is named: {history}"
        );
        assert!(history.contains("boundary is open"), "{history}");
        let text = std::fs::read(&path).expect("the export is readable");
        let loaded = crate::io::load_bytes("etabs.dxf", text).expect("it reloads");
        assert_eq!(loaded.header.insertion_units, 6, "the export is in metres");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn etabsout_refuses_a_non_dxf_name_and_writes_nothing() {
        let mut app = fresh_app();
        drawing_with_one_warning(&mut app);
        let path = temp_file("typed.dwg");
        let _ = std::fs::remove_file(&path);
        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        assert!(!path.exists());
        let history = app.command_line.history_plain_text();
        assert!(history.contains(".dxf extension"), "{history}");
    }

    #[test]
    fn etabsout_refuses_an_empty_drawing_and_writes_nothing() {
        let mut app = fresh_app();
        let path = temp_file("empty.dxf");
        let _ = std::fs::remove_file(&path);
        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        assert!(!path.exists());
        let history = app.command_line.history_plain_text();
        assert!(
            history.contains("No structural objects to export."),
            "{history}"
        );
    }

    #[test]
    fn dxf_paths_gain_the_extension_when_they_have_none() {
        assert_eq!(
            dxf_path(Path::new("out/etabs")).unwrap(),
            PathBuf::from("out/etabs.dxf")
        );
        assert_eq!(
            dxf_path(Path::new("out/etabs.DXF")).unwrap(),
            PathBuf::from("out/etabs.DXF")
        );
        assert!(dxf_path(Path::new("out/etabs.dwg")).is_err());
    }

    #[test]
    fn a_dialog_result_exports_the_drawing_it_was_started_on_not_the_active_tab() {
        let mut app = fresh_app();
        drawing_with_closed_column(&mut app);
        let started_on = app.tabs[app.active_tab].id;
        app.tabs.push(DocumentTab::new_drawing(2));
        app.active_tab = app.tabs.len() - 1;
        let path = temp_file("dialog.dxf");
        let _ = std::fs::remove_file(&path);

        let _ = app.update(Message::EtabsOutPath(started_on, Some(path.clone())));
        let written = std::fs::read(&path).expect("the export is written");
        assert!(
            String::from_utf8_lossy(&written).contains("DXF Col"),
            "the drawing it was started on is the one written"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_dialog_result_for_a_drawing_no_longer_open_reports_and_writes_nothing() {
        let mut app = fresh_app();
        drawing_with_one_warning(&mut app);
        let path = temp_file("gone.dxf");
        let _ = std::fs::remove_file(&path);

        let _ = app.update(Message::EtabsOutPath(u64::MAX, Some(path.clone())));
        assert!(!path.exists());
        let history = app.command_line.history_plain_text();
        assert!(history.contains("no longer open"), "{history}");
    }

    #[test]
    fn a_typed_name_of_an_existing_file_asks_and_writes_only_on_yes() {
        let mut app = fresh_app();
        drawing_with_closed_column(&mut app);
        let path = temp_file("exists.dxf");
        std::fs::write(&path, b"previous drawing").expect("the old file is written");

        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"previous drawing",
            "nothing is written yet"
        );
        assert!(
            app.command_line
                .history_plain_text()
                .contains("Overwrite? [Yes/No]"),
            "the question is asked"
        );
        let _ = app.feed_command(StepInput::Text("N".to_string()));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"previous drawing",
            "No keeps the file"
        );
        assert!(app
            .command_line
            .history_plain_text()
            .contains("not written"));

        let _ = app.dispatch_command(&format!("ETABSOUT {}", path.display()));
        let _ = app.feed_command(StepInput::Text("YES".to_string()));
        let written = std::fs::read(&path).unwrap();
        assert!(
            String::from_utf8_lossy(&written).contains("DXF Col"),
            "Yes writes the export"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn the_file_of_an_open_drawing_is_never_written_over() {
        let mut app = fresh_app();
        drawing_with_closed_column(&mut app);
        let path = temp_file("open.dxf");
        std::fs::write(&path, b"open drawing").expect("the open file is written");
        let i = app.active_tab;
        app.tabs[i].current_path = Some(path.clone());

        refused(&mut app, "open drawing", |a| {
            a.dispatch_command(&format!("ETABSOUT {}", path.display()))
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"open drawing");
        let _ = app.update(Message::EtabsOutPath(app.tabs[i].id, Some(path.clone())));
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"open drawing",
            "the dialog path is refused too"
        );
        let _ = std::fs::remove_file(&path);
    }

    /// A metres drawing with two column types (30x60 drawn first, then 25x25) and three beam
    /// types (dropped 25x60 and 20x50, hidden 30x70).
    fn marks_app() -> OpenCADStudio {
        use structural::schedule::test_support::{beam, column};
        let mut app = fresh_app();
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        column(
            doc,
            [0.0, 0.0],
            30.0,
            60.0,
            structural::ColumnState::Continuous,
        );
        column(
            doc,
            [3.0, 0.0],
            25.0,
            25.0,
            structural::ColumnState::Continuous,
        );
        beam(
            doc,
            &[[0.0, 5.0], [5.0, 5.0]],
            25.0,
            60.0,
            structural::BeamKind::Dropped,
        );
        beam(
            doc,
            &[[0.0, 7.0], [5.0, 7.0]],
            20.0,
            50.0,
            structural::BeamKind::Dropped,
        );
        beam(
            doc,
            &[[0.0, 9.0], [5.0, 9.0]],
            30.0,
            70.0,
            structural::BeamKind::Hidden,
        );
        app
    }

    /// The active drawing's mark catalogue; it must have one that reads.
    fn catalogue(app: &OpenCADStudio) -> structural::marks::Marks {
        structural::marks::read(&app.tabs[app.active_tab].scene.document)
            .expect("the catalogue reads")
            .expect("the drawing has a catalogue")
    }

    /// `mark section` of each entry, in stored order, the section in millimetres.
    fn listing(marks: &structural::marks::Marks) -> Vec<String> {
        marks
            .entries()
            .iter()
            .map(|entry| format!("{} {}x{}", entry.text(), entry.key.a_mm, entry.key.b_mm))
            .collect()
    }

    #[test]
    fn strnumber_asks_two_questions_and_numbers_the_types_in_one_undo_step() {
        let mut app = marks_app();
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        assert_eq!(
            structural::marks::read(&app.tabs[i].scene.document),
            Ok(None)
        );
        submit(&mut app, "STRNUMBER");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Renumber [Columns/Beams/Walls/All] <All>:"
        );
        submit(&mut app, "");
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Order [Ascending/Descending] <Ascending>:"
        );
        // Nothing is written until both questions are answered.
        assert_eq!(
            structural::marks::read(&app.tabs[i].scene.document),
            Ok(None)
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
        submit(&mut app, "");
        assert!(app.tabs[i].active_cmd.is_none());
        let marks = catalogue(&app);
        assert_eq!(
            listing(&marks),
            [
                "C1 250x250",
                "C2 300x600",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700"
            ]
        );
        assert!(!marks.labels_on());
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 1);
        assert!(app.tabs[i].dirty);
        assert!(app
            .command_line
            .history_plain_text()
            .contains("STRNUMBER: 5 types numbered."));
        // One undo step takes the whole catalogue back.
        submit(&mut app, "U");
        assert_eq!(
            structural::marks::read(&app.tabs[i].scene.document),
            Ok(None)
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    }

    #[test]
    fn strnumber_scope_and_order_choose_what_is_numbered_and_each_run_is_one_step() {
        let mut app = marks_app();
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        for text in ["STRNUMBER", "c", "d"] {
            submit(&mut app, text);
        }
        assert_eq!(listing(&catalogue(&app)), ["C1 300x600", "C2 250x250"]);
        for text in ["STRNUMBER", "Beams", "Ascending"] {
            submit(&mut app, text);
        }
        assert_eq!(
            listing(&catalogue(&app)),
            [
                "C1 300x600",
                "C2 250x250",
                "B1 200x500",
                "B2 250x600",
                "HB1 300x700"
            ]
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps + 2);
        submit(&mut app, "U");
        assert_eq!(listing(&catalogue(&app)), ["C1 300x600", "C2 250x250"]);
        submit(&mut app, "U");
        assert_eq!(
            structural::marks::read(&app.tabs[i].scene.document),
            Ok(None)
        );
    }

    #[test]
    fn strnumber_refuses_a_wrong_answer_and_escape_changes_nothing() {
        let mut app = marks_app();
        let i = app.active_tab;
        let objects = app.tabs[i].scene.document.objects.clone();
        let steps = app.tabs[i].history.undo_stack.len();
        let revision = app.tabs[i].scene.entity_revision;
        submit(&mut app, "STRNUMBER");
        let _ = app.update(Message::CommandInput("sideways".to_owned()));
        refused(&mut app, "Choose Columns, Beams, Walls or All.", |app| {
            app.update(Message::CommandSubmit)
        });
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().unwrap().prompt(),
            "Renumber [Columns/Beams/Walls/All] <All>:"
        );
        submit(&mut app, "beams");
        let _ = app.update(Message::CommandInput("up".to_owned()));
        refused(&mut app, "Choose Ascending or Descending.", |app| {
            app.update(Message::CommandSubmit)
        });
        let _ = app.update(Message::CommandEscape);
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(app.tabs[i].scene.document.objects, objects);
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
        assert_eq!(app.tabs[i].scene.entity_revision, revision);
    }

    #[test]
    fn strnumber_apply_needs_both_words() {
        let mut app = marks_app();
        let i = app.active_tab;
        let steps = app.tabs[i].history.undo_stack.len();
        for words in ["", "columns", "columns sideways", "sideways ascending"] {
            refused(
                &mut app,
                "STRNUMBER: choose Columns, Beams, Walls or All, then Ascending or Descending.",
                |app| {
                    app.renumber_marks(i, words);
                    Task::none()
                },
            );
        }
        assert_eq!(
            structural::marks::read(&app.tabs[i].scene.document),
            Ok(None)
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    }

    #[test]
    fn strnumber_names_a_catalogue_it_cannot_read_and_leaves_it_alone() {
        let mut app = marks_app();
        let i = app.active_tab;
        for text in ["STRNUMBER", "", ""] {
            submit(&mut app, text);
        }
        let doc = &mut app.tabs[i].scene.document;
        let owner = doc
            .objects
            .iter()
            .find_map(|(handle, object)| match object {
                codec::objects::ObjectType::Layout(layout)
                    if layout.name.eq_ignore_ascii_case("Model") =>
                {
                    Some(*handle)
                }
                _ => None,
            })
            .unwrap();
        doc.xrecord_mut(owner, structural::marks::MARKS_RECORD)
            .unwrap()
            .entries = vec![codec::objects::XRecordEntry::int16(70, 9)];
        let stored = doc
            .xrecord(owner, structural::marks::MARKS_RECORD)
            .unwrap()
            .entries
            .clone();
        let steps = app.tabs[i].history.undo_stack.len();
        for text in ["STRNUMBER", ""] {
            submit(&mut app, text);
        }
        let _ = app.update(Message::CommandInput(String::new()));
        refused(
            &mut app,
            "The mark catalogue stored in this drawing cannot be read",
            |app| app.update(Message::CommandSubmit),
        );
        assert!(app.tabs[i].active_cmd.is_none());
        assert_eq!(
            app.tabs[i]
                .scene
                .document
                .xrecord(owner, structural::marks::MARKS_RECORD)
                .unwrap()
                .entries,
            stored
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), steps);
    }

    #[test]
    fn strnumber_counts_the_columns_inside_a_column_group() {
        use crate::modules::structure::colgroup;
        use structural::schedule::test_support::column;
        let mut app = fresh_app();
        let i = app.active_tab;
        column(
            &mut app.tabs[i].scene.document,
            [0.0, 0.0],
            30.0,
            60.0,
            structural::ColumnState::Continuous,
        );
        column(
            &mut app.tabs[i].scene.document,
            [3.0, 0.0],
            25.0,
            25.0,
            structural::ColumnState::Continuous,
        );
        let columns: Vec<_> = app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .map(|entity| entity.common().handle)
            .collect();
        let scene = &mut app.tabs[i].scene;
        let plan = colgroup::plan(scene, &columns).unwrap();
        colgroup::apply(scene, plan).unwrap();
        // The columns now sit in the group's block; model space holds the group INSERT.
        assert!(scene.document.model_space_entities().all(|entity| matches!(
            structural::StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(structural::StructRecord::Object(
                structural::StructKind::ColumnGroup
            )))
        )));
        for text in ["STRNUMBER", "", ""] {
            submit(&mut app, text);
        }
        assert_eq!(listing(&catalogue(&app)), ["C1 250x250", "C2 300x600"]);
    }

    #[test]
    fn the_schedule_table_shows_the_catalogue_marks_and_says_which_types_have_none() {
        let mut app = marks_app();
        let i = app.active_tab;
        let mut marks = structural::marks::Marks::default();
        for (width, depth) in [(40.0, 40.0), (25.0, 25.0), (30.0, 60.0)] {
            marks
                .mark_for(
                    structural::marks::MarkKey::of(&structural::StructKind::Column {
                        width_cm: width,
                        depth_cm: depth,
                        state: structural::ColumnState::Continuous,
                        rebar: None,
                    })
                    .unwrap(),
                )
                .unwrap();
        }
        structural::marks::write(&mut app.tabs[i].scene.document, &marks).unwrap();
        for text in ["STRSCHEDULE", "3.2", "10,20"] {
            submit(&mut app, text);
        }
        let tables: Vec<_> = app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .filter_map(|entity| match entity {
                codec::EntityType::Table(table) => Some(table),
                _ => None,
            })
            .collect();
        assert_eq!(tables.len(), 2);
        // Rows stay in size order; the marks are the stored ones.
        assert_eq!(tables[0].cell_text(2, 1), Some("25x25"));
        assert_eq!(tables[0].cell_text(2, 0), Some("C2"));
        assert_eq!(tables[0].cell_text(3, 1), Some("30x60"));
        assert_eq!(tables[0].cell_text(3, 0), Some("C3"));
        // No beam has an entry: provisional numbers by prefix.
        assert_eq!(tables[1].cell_text(2, 0), Some("B1"));
        assert_eq!(tables[1].cell_text(3, 0), Some("B2"));
        assert_eq!(tables[1].cell_text(4, 0), Some("HB1"));
        assert!(app
            .command_line
            .history_plain_text()
            .contains("3 types have no stored mark; run STRNUMBER."));
    }
}
