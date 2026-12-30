// LAYOUT — the paper-layout command. It prompts step by step as AutoCAD does:
// Copy, Delete, New, Template, Rename, SAveas, Set and `?`. The command only
// gathers the answers into a `LayoutOp`; the app owner applies it to the
// drawing and reports the result (`CmdResult::LayoutOp`). The layout copy
// itself (plot settings, sheet, viewports and paper-space entities, with the
// layers, styles and blocks they use) is document work and lives here too, so
// Copy, Template import and SAveas share one path.

use codec::objects::{Layout, ObjectType};
use codec::{CadDocument, EntityType, Handle};

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};

/// A finished LAYOUT request, applied by the app owner.
#[derive(Clone, Debug, PartialEq)]
pub enum LayoutOp {
    /// `N`: a new paper layout called `name`.
    New { name: String },
    /// `C`: `source` copied to a new layout called `name`.
    Copy { source: String, name: String },
    /// `D`: the layout `name` is deleted.
    Delete { name: String },
    /// `R`: the layout `from` is renamed to `to`.
    Rename { from: String, to: String },
    /// `S`: the layout `name` becomes current.
    Set { name: String },
    /// `SA`: the layout `name` is written to the template file `file`.
    SaveAs { name: String, file: String },
    /// `T` with a file name: the template is opened, then its names are asked for.
    TemplateOpen { file: String },
    /// `T`, then `?`: the template's layouts are listed.
    TemplateList { file: String },
    /// `T`, then a name: the layout `name` of the template `file` is imported.
    TemplateImport { file: String, name: String },
    /// `?`: the drawing's paper layouts are listed.
    List,
}

#[derive(Clone)]
enum Step {
    Option,
    New { default: String },
    CopySource,
    CopyName { source: String, default: String },
    Delete,
    RenameFrom,
    RenameTo { from: String },
    Set,
    SaveAsName,
    SaveAsFile { name: String },
    TemplateFile,
    TemplateNames { file: String },
}

/// The LAYOUT prompts. `current` and `names` are the drawing's current layout
/// and its paper layouts in tab order, taken when the command starts; they give
/// the defaults AutoCAD shows in angle brackets.
pub struct LayoutCommand {
    step: Step,
    current: String,
    names: Vec<String>,
}

impl LayoutCommand {
    pub fn new(current: &str, paper_names: &[String]) -> Self {
        Self {
            step: Step::Option,
            current: current.to_string(),
            names: paper_names.to_vec(),
        }
    }

    /// The prompt that asks for a layout name of a template file.
    pub fn template_names(file: &str) -> Self {
        Self {
            step: Step::TemplateNames {
                file: file.to_string(),
            },
            current: String::new(),
            names: Vec::new(),
        }
    }

    /// The first `Layout<n>` (n from 1) that no paper layout is called — the
    /// default name `LAYOUT New` offers.
    pub fn default_new_name(names: &[String]) -> String {
        (1usize..)
            .map(|n| format!("Layout{n}"))
            .find(|candidate| {
                !names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(candidate))
            })
            .unwrap_or_else(|| "Layout1".to_string())
    }

    /// The default name a copy of `source` gets: `source (2)`, `source (3)`, …
    /// — the first suffix no layout uses.
    pub fn default_copy_name(names: &[String], source: &str) -> String {
        (2usize..)
            .map(|n| format!("{source} ({n})"))
            .find(|candidate| {
                !names
                    .iter()
                    .any(|name| name.eq_ignore_ascii_case(candidate))
            })
            .unwrap_or_else(|| format!("{source} (2)"))
    }

    /// The name an imported layout takes: its own name when free, otherwise
    /// `<default new name>-<name>` as AutoCAD writes it.
    pub fn import_name(names: &[String], name: &str) -> String {
        if names
            .iter()
            .any(|existing| existing.eq_ignore_ascii_case(name))
        {
            format!("{}-{name}", Self::default_new_name(names))
        } else {
            name.to_string()
        }
    }

    fn finish(op: LayoutOp) -> CmdResult {
        CmdResult::LayoutOp(op)
    }

    /// Takes the answer to the current prompt. `None` is Enter alone: the
    /// default answer. Each answer either asks the next question or ends.
    fn answer(&mut self, typed: Option<&str>) -> CmdResult {
        let typed = typed.map(str::trim).filter(|text| !text.is_empty());
        let current = self.current.clone();
        match self.step.clone() {
            Step::Option => match typed {
                None => {
                    self.step = Step::Set;
                    CmdResult::NeedPoint
                }
                Some(word) => match word.to_ascii_uppercase().as_str() {
                    "C" | "COPY" => {
                        self.step = Step::CopySource;
                        CmdResult::NeedPoint
                    }
                    "D" | "DELETE" => {
                        self.step = Step::Delete;
                        CmdResult::NeedPoint
                    }
                    "N" | "NEW" => {
                        self.step = Step::New {
                            default: Self::default_new_name(&self.names),
                        };
                        CmdResult::NeedPoint
                    }
                    "T" | "TEMPLATE" => {
                        self.step = Step::TemplateFile;
                        CmdResult::NeedPoint
                    }
                    "R" | "RENAME" => {
                        self.step = Step::RenameFrom;
                        CmdResult::NeedPoint
                    }
                    "SA" | "SAVEAS" => {
                        self.step = Step::SaveAsName;
                        CmdResult::NeedPoint
                    }
                    "S" | "SET" => {
                        self.step = Step::Set;
                        CmdResult::NeedPoint
                    }
                    "?" => Self::finish(LayoutOp::List),
                    _ => CmdResult::ReportError(crate::t!("Invalid option keyword.").into_owned()),
                },
            },
            Step::New { default } => Self::finish(LayoutOp::New {
                name: typed.map_or(default, str::to_string),
            }),
            Step::CopySource => {
                let source = typed.map_or(current, str::to_string);
                let default = Self::default_copy_name(&self.names, &source);
                self.step = Step::CopyName { source, default };
                CmdResult::NeedPoint
            }
            Step::CopyName { source, default } => Self::finish(LayoutOp::Copy {
                source,
                name: typed.map_or(default, str::to_string),
            }),
            Step::Delete => Self::finish(LayoutOp::Delete {
                name: typed.map_or(current, str::to_string),
            }),
            Step::RenameFrom => {
                let from = typed.map_or(current, str::to_string);
                self.step = Step::RenameTo { from };
                CmdResult::NeedPoint
            }
            Step::RenameTo { from } => match typed {
                Some(to) => Self::finish(LayoutOp::Rename {
                    from,
                    to: to.to_string(),
                }),
                None => CmdResult::Cancel,
            },
            Step::Set => Self::finish(LayoutOp::Set {
                name: typed.map_or(current, str::to_string),
            }),
            Step::SaveAsName => {
                let name = typed.map_or(current, str::to_string);
                self.step = Step::SaveAsFile { name };
                CmdResult::NeedPoint
            }
            Step::SaveAsFile { name } => match typed {
                Some(file) => Self::finish(LayoutOp::SaveAs {
                    name,
                    file: file.to_string(),
                }),
                None => CmdResult::Cancel,
            },
            Step::TemplateFile => match typed {
                Some(file) => Self::finish(LayoutOp::TemplateOpen {
                    file: file.to_string(),
                }),
                None => CmdResult::Cancel,
            },
            Step::TemplateNames { file } => match typed {
                Some("?") => Self::finish(LayoutOp::TemplateList { file }),
                Some(name) => Self::finish(LayoutOp::TemplateImport {
                    file,
                    name: name.to_string(),
                }),
                None => CmdResult::Cancel,
            },
        }
    }
}

impl CadCommand for LayoutCommand {
    fn name(&self) -> &'static str {
        "LAYOUT"
    }

    fn prompt(&self) -> String {
        match &self.step {
            Step::Option => crate::t!(
                "LAYOUT Enter layout option [Copy/Delete/New/Template/Rename/SAveas/Set/?] <set>:"
            )
            .into_owned(),
            Step::New { default } => {
                crate::tf!("LAYOUT Enter new Layout name <{default}>:", default = default).into_owned()
            }
            Step::CopySource => {
                crate::tf!("LAYOUT Enter name of layout to copy <{}>:", self.current).into_owned()
            }
            Step::CopyName { default, .. } => {
                crate::tf!("LAYOUT Enter layout name for copy <{default}>:", default = default).into_owned()
            }
            Step::Delete => {
                crate::tf!("LAYOUT Enter name of layout to delete <{}>:", self.current).into_owned()
            }
            Step::RenameFrom => {
                crate::tf!("LAYOUT Enter layout to rename <{}>:", self.current).into_owned()
            }
            Step::RenameTo { .. } => crate::t!("LAYOUT Enter new layout name:").into_owned(),
            Step::Set => {
                crate::tf!("LAYOUT Enter layout to make current <{}>:", self.current).into_owned()
            }
            Step::SaveAsName => crate::tf!(
                "LAYOUT Enter layout to save to template <{}>:",
                self.current
            )
            .into_owned(),
            Step::SaveAsFile { .. } => crate::t!("LAYOUT Enter name of output file:").into_owned(),
            Step::TemplateFile => crate::t!("LAYOUT Enter file name:").into_owned(),
            Step::TemplateNames { .. } => {
                crate::t!("LAYOUT Enter layout name(s) or [?]:").into_owned()
            }
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Option => [
                ("Copy", "COPY"),
                ("Delete", "DELETE"),
                ("New", "NEW"),
                ("Template", "TEMPLATE"),
                ("Rename", "RENAME"),
                ("SAveas", "SAVEAS"),
                ("Set", "SET"),
                ("?", "?"),
            ]
            .iter()
            .map(|(label, keyword)| CmdOption::new(label, keyword))
            .collect(),
            _ => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Option => InputKind::SingleToken,
            // Layout names and file names may hold spaces.
            _ => InputKind::FreeText,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        // An empty answer is Enter: the driver calls `on_enter`.
        if text.trim().is_empty() {
            return None;
        }
        Some(self.answer(Some(text)))
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> CmdResult {
        // The prompts take text only; a point click asks the same question again.
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        self.answer(None)
    }
}

/// A layout as a drawing holds it, detached from that drawing so it can be
/// placed in the same drawing under another name or in another drawing.
pub struct LayoutSnapshot {
    layout: Layout,
    /// The layout's sheet viewport (id 1), whose view of the sheet is copied.
    sheet: Option<codec::entities::Viewport>,
    entities: Vec<EntityType>,
    deps: crate::app::ClipboardDeps,
}

/// Detach the paper layout `name` of `doc` (matched case-insensitively).
pub fn snapshot_layout(doc: &CadDocument, name: &str) -> Result<LayoutSnapshot, String> {
    let layout = doc
        .objects
        .values()
        .find_map(|object| match object {
            ObjectType::Layout(layout) if layout.name.eq_ignore_ascii_case(name) => {
                Some(layout.clone())
            }
            _ => None,
        })
        .ok_or_else(|| format!("layout \"{name}\" does not exist"))?;
    let block = layout.block_record;
    let mut sheet = None;
    let mut handles = Vec::new();
    for entity in doc.entities() {
        if entity.common().owner_handle != block {
            continue;
        }
        match entity {
            EntityType::Viewport(vp) if vp.id == 1 => sheet = Some(vp.clone()),
            EntityType::Block(_) | EntityType::BlockEnd(_) => {}
            _ => handles.push(entity.common().handle),
        }
    }
    let (entities, deps) = crate::app::copy_to_clipboard_kernel(doc, &handles);
    Ok(LayoutSnapshot {
        layout,
        sheet,
        entities,
        deps,
    })
}

/// Place `snapshot` in `doc` as the layout `name`: its page setup, limits and
/// sheet, its viewports and its paper-space entities. A viewport's clip
/// boundary follows its copy. Returns the new layout's handle and the handles
/// of the entities pasted into it.
pub fn place_layout(
    doc: &mut CadDocument,
    snapshot: &LayoutSnapshot,
    name: &str,
) -> Result<(Handle, Vec<Handle>), String> {
    let handle = doc.add_layout(name).map_err(|e| e.to_string())?;
    let (block, sheet, tab_order) = match doc.objects.get(&handle) {
        Some(ObjectType::Layout(layout)) => {
            (layout.block_record, layout.viewport, layout.tab_order)
        }
        _ => return Err(format!("layout \"{name}\" could not be created")),
    };
    // The page setup, limits and paper come from the source; the identity
    // (handle, owner, name, tab position, block, sheet) is the new layout's own.
    let mut layout = snapshot.layout.clone();
    layout.handle = handle;
    layout.owner = doc.header.acad_layout_dict_handle;
    layout.name = name.to_string();
    layout.tab_order = tab_order;
    layout.block_record = block;
    layout.viewport = sheet;
    layout.viewports = vec![sheet];
    layout.reactors.clear();
    layout.xdictionary_handle = None;
    layout.raw_plot_settings_codes = None;
    layout.base_ucs = Handle::NULL;
    layout.named_ucs = Handle::NULL;
    layout.plot_view_handle = Handle::NULL;
    layout.visual_style_handle = Handle::NULL;
    doc.objects.insert(handle, ObjectType::Layout(layout));

    // The sheet viewport keeps the new layout's identity and takes the source's view of the sheet.
    if let (Some(source_sheet), Some(EntityType::Viewport(target))) =
        (&snapshot.sheet, doc.get_entity_mut(sheet))
    {
        let mut copy = source_sheet.clone();
        copy.common = target.common.clone();
        *target = copy;
    }

    let (pasted, map) = crate::app::paste_entities_kernel(
        doc,
        &snapshot.entities,
        &snapshot.deps,
        None,
        crate::app::PasteSpace::Layout(name),
    );
    // A non-rectangular viewport's clip boundary is the copy of its source boundary.
    for &copied in pasted.iter().filter(|handle| !handle.is_null()) {
        if let Some(EntityType::Viewport(vp)) = doc.get_entity_mut(copied) {
            if !vp.clip_boundary_handle.is_null() {
                let mapped = map
                    .get(&vp.clip_boundary_handle)
                    .copied()
                    .unwrap_or(Handle::NULL);
                vp.clip_boundary_handle = mapped;
                vp.status.non_rectangular_clipping = !mapped.is_null();
            }
        }
    }
    Ok((handle, pasted))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn default_names_follow_autocad() {
        assert_eq!(
            LayoutCommand::default_new_name(&names(&["Model", "Layout1", "Layout2"])),
            "Layout3"
        );
        assert_eq!(
            LayoutCommand::default_new_name(&names(&["Layout2"])),
            "Layout1"
        );
        assert_eq!(
            LayoutCommand::default_copy_name(&names(&["T6L2A"]), "T6L2A"),
            "T6L2A (2)"
        );
        assert_eq!(
            LayoutCommand::default_copy_name(&names(&["T6L2A", "T6L2A (2)"]), "T6L2A"),
            "T6L2A (3)"
        );
    }

    #[test]
    fn an_imported_name_clash_takes_the_default_new_name_in_front() {
        assert_eq!(
            LayoutCommand::import_name(&names(&["Layout1", "Layout2", "T6L2TPL"]), "T6L2TPL"),
            "Layout3-T6L2TPL"
        );
        assert_eq!(
            LayoutCommand::import_name(&names(&["Layout1"]), "Plan"),
            "Plan"
        );
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["LAYOUT"] }); // LayoutCommand
