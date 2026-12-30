//! The LAYOUT command's requests, applied to the active drawing. Each request
//! checks its names first, so a refused request leaves the drawing unchanged,
//! and then reports the result the way AutoCAD words it.

use super::*;
use crate::command::CadCommand;
use crate::modules::layout::layout_command::{self, LayoutCommand, LayoutOp};
use codec::objects::ObjectType;
use std::path::Path;

impl OpenCADStudio {
    pub(in crate::app) fn handle_layout_op(&mut self, op: LayoutOp) -> Task<Message> {
        let i = self.active_tab;
        // The command ends here unless a step asks the next question again.
        self.tabs[i].active_cmd = None;
        match op {
            LayoutOp::New { name } => self.layout_new(i, &name),
            LayoutOp::Copy { source, name } => self.layout_copy(i, &source, &name),
            LayoutOp::Delete { name } => self.layout_delete(i, &name),
            LayoutOp::Rename { from, to } => self.layout_rename(i, &from, &to),
            LayoutOp::Set { name } => self.layout_set(i, &name),
            LayoutOp::SaveAs { name, file } => self.layout_save_as(i, &name, &file),
            LayoutOp::TemplateOpen { file } => self.layout_template_open(i, &file),
            LayoutOp::TemplateList { file } => self.layout_template_list(i, &file),
            LayoutOp::TemplateImport { file, name } => self.layout_template_import(i, &file, &name),
            LayoutOp::List => {
                self.layout_list(i);
                Task::none()
            }
        }
    }

    /// The spelling of the paper or Model layout `name` in this drawing, if it exists.
    fn layout_exact_name(&self, i: usize, name: &str) -> Option<String> {
        self.tabs[i]
            .scene
            .layout_names()
            .into_iter()
            .find(|candidate| candidate.eq_ignore_ascii_case(name))
    }

    /// Asks the LAYOUT question again, after an answer that did not end it.
    fn layout_ask_again(&mut self, i: usize, command: LayoutCommand) -> Task<Message> {
        self.command_line.push_info(&command.prompt());
        self.tabs[i].active_cmd = Some(Box::new(command));
        self.focus_cmd_input()
    }

    /// A layout changed in the drawing: the layout list and the geometry follow.
    fn layout_changed(&mut self, i: usize) {
        let scene = &mut self.tabs[i].scene;
        scene.bump_layout_epoch();
        scene.bump_geometry();
        self.tabs[i].dirty = true;
    }

    /// Moves the paper layout `name` before the layout `before`, or to the end of
    /// the tabs when `before` is `None` (Move or Copy). Returns `false` and changes
    /// nothing when the layout or the target does not exist, or the layout is
    /// already there. `record_undo` is `false` when the caller has taken the undo
    /// step already.
    pub(in crate::app) fn move_paper_layout_before(
        &mut self,
        i: usize,
        name: &str,
        before: Option<&str>,
        record_undo: bool,
    ) -> bool {
        let mut paper: Vec<String> = self.tabs[i]
            .scene
            .layout_names()
            .into_iter()
            .filter(|layout| layout != "Model")
            .collect();
        let Some(from) = paper.iter().position(|layout| layout == name) else {
            return false;
        };
        let moved = paper.remove(from);
        let insertion = match before {
            Some(target) => match paper.iter().position(|layout| layout == target) {
                Some(index) => index,
                None => return false,
            },
            None => paper.len(),
        };
        if insertion == from {
            return false;
        }
        paper.insert(insertion, moved);
        if record_undo {
            self.push_undo_snapshot(i, "LAYOUT MOVE");
        }
        self.tabs[i].scene.set_layout_tab_order(&paper);
        self.tabs[i].dirty = true;
        true
    }

    fn layout_new(&mut self, i: usize, name: &str) -> Task<Message> {
        // AutoCAD takes a name it cannot use and creates nothing, without a message.
        if name.eq_ignore_ascii_case("Model") || self.layout_exact_name(i, name).is_some() {
            return Task::none();
        }
        self.push_undo_snapshot(i, "LAYOUT NEW");
        let plot_style = self.active_plot_style_name();
        let with_viewport = self.layout_create_viewport;
        match self.tabs[i]
            .scene
            .create_layout(name, &plot_style, with_viewport)
        {
            Ok(_) => self.tabs[i].dirty = true,
            Err(e) => {
                self.cancel_pending_undo(i);
                self.command_line.push_error(&format!("LAYOUT: {e}"));
            }
        }
        Task::none()
    }

    fn layout_copy(&mut self, i: usize, source: &str, name: &str) -> Task<Message> {
        if source.eq_ignore_ascii_case("Model") {
            self.command_line
                .push_error(crate::t!("May not copy Model tab.").as_ref());
            return Task::none();
        }
        let Some(source) = self.layout_exact_name(i, source) else {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{source}\" does not exist.",
                source = source
            ));
            return Task::none();
        };
        if self.layout_exact_name(i, name).is_some() {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{name}\" already exists, not copied.",
                name = name
            ));
            return Task::none();
        }
        let snapshot = match layout_command::snapshot_layout(&self.tabs[i].scene.document, &source)
        {
            Ok(snapshot) => snapshot,
            Err(e) => {
                self.command_line.push_error(&format!("LAYOUT: {e}"));
                return Task::none();
            }
        };
        self.push_undo_snapshot(i, "LAYOUT COPY");
        match layout_command::place_layout(&mut self.tabs[i].scene.document, &snapshot, name) {
            Ok(_) => {
                self.layout_changed(i);
                self.command_line.push_output(&crate::tf!(
                    "Layout \"{source}\" copied to \"{name}\".",
                    source = source,
                    name = name
                ));
            }
            Err(e) => {
                self.cancel_pending_undo(i);
                self.command_line.push_error(&format!("LAYOUT: {e}"));
            }
        }
        Task::none()
    }

    fn layout_delete(&mut self, i: usize, name: &str) -> Task<Message> {
        if name.eq_ignore_ascii_case("Model") {
            self.command_line
                .push_error(crate::t!("May not delete Model tab.").as_ref());
            return Task::none();
        }
        let Some(name) = self.layout_exact_name(i, name) else {
            self.command_line.push_error(&crate::tf!(
                "Cannot find layout \"{name}\", nothing deleted.",
                name = name
            ));
            return Task::none();
        };
        let deleting_current = self.tabs[i].scene.current_layout == name;
        let cancel_task = if deleting_current {
            self.cancel_active_command_for_space_change()
        } else {
            Task::none()
        };
        self.push_undo_snapshot(i, "LAYOUT DELETE");
        let switch_task = if deleting_current {
            self.on_layout_switch("Model".to_string())
        } else {
            Task::none()
        };
        if self.tabs[i].scene.delete_layout(&name) {
            self.tabs[i].dirty = true;
            self.command_line
                .push_output(&crate::tf!("Layout \"{name}\" deleted.", name = name));
        } else {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{name}\" could not be deleted.",
                name = name
            ));
        }
        Task::batch([cancel_task, switch_task])
    }

    fn layout_rename(&mut self, i: usize, from: &str, to: &str) -> Task<Message> {
        if from.eq_ignore_ascii_case("Model") {
            self.command_line
                .push_error(crate::t!("May not rename Model Tab.").as_ref());
            return Task::none();
        }
        let Some(from) = self.layout_exact_name(i, from) else {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{from}\" does not exist.",
                from = from
            ));
            return Task::none();
        };
        // A case-only change of the layout's own name is a rename, not a clash.
        if !from.eq_ignore_ascii_case(to) && self.layout_exact_name(i, to).is_some() {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{to}\" already exists, not renamed.",
                to = to
            ));
            return Task::none();
        }
        self.push_undo_snapshot(i, "LAYOUT RENAME");
        self.tabs[i].scene.rename_layout(&from, to);
        if self.tabs[i].scene.current_layout == from {
            self.tabs[i].scene.set_current_layout(to.to_string());
        }
        self.layout_changed(i);
        self.command_line.push_output(&crate::tf!(
            "Layout \"{from}\" renamed to \"{to}\".",
            from = from,
            to = to
        ));
        Task::none()
    }

    fn layout_set(&mut self, i: usize, name: &str) -> Task<Message> {
        match self.layout_exact_name(i, name) {
            Some(name) => self.on_layout_switch(name),
            None => {
                self.command_line
                    .push_error(&crate::tf!("Cannot find layout \"{name}\".", name = name));
                Task::none()
            }
        }
    }

    fn layout_save_as(&mut self, i: usize, name: &str, file: &str) -> Task<Message> {
        let Some(name) = self.layout_exact_name(i, name) else {
            self.command_line.push_error(&crate::tf!(
                "Layout \"{name}\" does not exist.",
                name = name
            ));
            return Task::none();
        };
        if name == "Model" {
            self.command_line
                .push_error(crate::t!("May not save Model tab to a template.").as_ref());
            return Task::none();
        }
        let result = layout_command::snapshot_layout(&self.tabs[i].scene.document, &name).and_then(
            |snapshot| {
                let mut template = codec::CadDocument::new();
                layout_command::place_layout(&mut template, &snapshot, &name)?;
                write_layout_template(&template, file)
            },
        );
        match result {
            Ok(notices) => {
                for notice in &notices {
                    self.command_line.push_warning(notice);
                }
            }
            Err(e) => self.command_line.push_error(&format!("LAYOUT: {e}")),
        }
        Task::none()
    }

    fn layout_template_open(&mut self, i: usize, file: &str) -> Task<Message> {
        match crate::io::load_file(Path::new(file)) {
            Ok(_) => self.layout_ask_again(i, LayoutCommand::template_names(file)),
            Err(e) => {
                self.command_line
                    .push_error(&format!("LAYOUT: cannot open \"{file}\": {e}"));
                Task::none()
            }
        }
    }

    fn layout_template_list(&mut self, i: usize, file: &str) -> Task<Message> {
        match crate::io::load_file(Path::new(file)) {
            Ok(template) => {
                self.command_line
                    .push_output(crate::t!("Layout(s) in drawing:").as_ref());
                for name in paper_layout_names(&template) {
                    self.command_line.push_output(&name);
                }
                self.layout_ask_again(i, LayoutCommand::template_names(file))
            }
            Err(e) => {
                self.command_line
                    .push_error(&format!("LAYOUT: cannot open \"{file}\": {e}"));
                Task::none()
            }
        }
    }

    fn layout_template_import(&mut self, i: usize, file: &str, name: &str) -> Task<Message> {
        let template = match crate::io::load_file(Path::new(file)) {
            Ok(template) => template,
            Err(e) => {
                self.command_line
                    .push_error(&format!("LAYOUT: cannot open \"{file}\": {e}"));
                return Task::none();
            }
        };
        let Some(source) = paper_layout_names(&template)
            .into_iter()
            .find(|candidate| candidate.eq_ignore_ascii_case(name))
        else {
            self.command_line.push_error(&crate::tf!(
                "The specified layout(s) were not found in {file}.",
                file = file
            ));
            return self.layout_ask_again(i, LayoutCommand::template_names(file));
        };
        let existing = self.tabs[i].scene.layout_names();
        let target = LayoutCommand::import_name(&existing, &source);
        let snapshot = match layout_command::snapshot_layout(&template, &source) {
            Ok(snapshot) => snapshot,
            Err(e) => {
                self.command_line.push_error(&format!("LAYOUT: {e}"));
                return Task::none();
            }
        };
        self.push_undo_snapshot(i, "LAYOUT TEMPLATE");
        match layout_command::place_layout(&mut self.tabs[i].scene.document, &snapshot, &target) {
            Ok(_) => self.layout_changed(i),
            Err(e) => {
                self.cancel_pending_undo(i);
                self.command_line.push_error(&format!("LAYOUT: {e}"));
            }
        }
        Task::none()
    }

    /// `?`: the drawing's paper layouts in tab order, with their block records.
    fn layout_list(&mut self, i: usize) {
        self.command_line
            .push_output(crate::t!("Active Layouts:").as_ref());
        let names: Vec<String> = self.tabs[i]
            .scene
            .layout_names()
            .into_iter()
            .filter(|name| name != "Model")
            .collect();
        let document = &self.tabs[i].scene.document;
        for name in names {
            let block = document
                .objects
                .values()
                .find_map(|object| match object {
                    ObjectType::Layout(layout) if layout.name == name => Some(layout.block_record),
                    _ => None,
                })
                .and_then(|handle| {
                    document
                        .block_records
                        .iter()
                        .find(|record| record.handle == handle)
                        .map(|record| record.name.clone())
                })
                .unwrap_or_default();
            let pad = 14usize.saturating_sub(name.chars().count()).max(1);
            self.command_line.push_output(&format!(
                "Layout: {name}{}Block name: {block}.",
                " ".repeat(pad)
            ));
        }
    }
}

/// The paper layouts of a document, in tab order (Model is not one).
fn paper_layout_names(document: &codec::CadDocument) -> Vec<String> {
    let mut layouts: Vec<(i16, String)> = document
        .objects
        .values()
        .filter_map(|object| match object {
            ObjectType::Layout(layout) if layout.name != "Model" => {
                Some((layout.tab_order, layout.name.clone()))
            }
            _ => None,
        })
        .collect();
    layouts.sort();
    layouts.into_iter().map(|(_, name)| name).collect()
}

/// Writes a layout template. A `.dwt` target is written as DWG bytes under a
/// hidden scratch name and then renamed, as the drawing save does.
fn write_layout_template(template: &codec::CadDocument, file: &str) -> Result<Vec<String>, String> {
    let mut target = std::path::PathBuf::from(file);
    if target.extension().is_none() {
        target.set_extension("dwt");
    }
    if !target
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("dwt"))
    {
        return crate::io::save(template, &target);
    }
    let name = target
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let scratch = target.with_file_name(format!(".{name}.tmp.dwg"));
    let notices = crate::io::save(template, &scratch)?;
    std::fs::rename(&scratch, &target).map_err(|e| format!("rename to .dwt failed: {e}"))?;
    Ok(notices)
}
