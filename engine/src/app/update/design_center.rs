//! The Design Center on the app side: the palette's messages, the reads of
//! other drawings (read-only, no tab opened), insertion of blocks into the
//! active drawing, copies of layers, linetypes, styles and layouts with the
//! records they need, Find across a folder, and the folder roots.
//!
//! Every insert or copy that changes the drawing is one undo step. A name the
//! drawing already has keeps the drawing's own definition and is reported.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use codec::objects::ObjectType;
use codec::CadDocument;
use iced::Task;

use crate::app::style_ops::StyleKind;
use crate::app::{ClipboardDeps, Message, OpenCADStudio};
use crate::scene::model::wire_model::WireModel;
use crate::scene::Scene;
use crate::ui::window::block_palette::Item;
use crate::ui::window::design_center::{
    BlockPreview, Category, DcItem, DcMsg, DcSource, DrawingSummary, FindOutcome, FolderEntry,
    NodeKey, OpenEntry, DOUBLE_CLICK,
};

/// The undo label of every Design Center insert and copy.
const UNDO_LABEL: &str = "ADCENTER";

#[cfg(test)]
#[path = "design_center_tests.rs"]
pub(crate) mod tests;

fn is_drawing_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("dwg") || e.eq_ignore_ascii_case("dxf"))
}

fn name_key(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

/// The drawing's names per category. `previews` gives a block's preview
/// geometry (none for a name-only read).
pub(crate) fn summarize(
    doc: &CadDocument,
    previews: impl Fn(&str) -> Vec<WireModel>,
) -> DrawingSummary {
    let mut summary = DrawingSummary::default();
    for record in doc.block_records.iter() {
        if record.name.eq_ignore_ascii_case("*Model_Space")
            || record.name.to_ascii_uppercase().starts_with("*PAPER_SPACE")
        {
            continue;
        }
        if record.flags.is_xref {
            summary.xrefs.push(record.name.clone());
        } else if !record.name.starts_with('*') {
            summary.blocks.push(BlockPreview {
                name: record.name.clone(),
                wires: previews(&record.name),
            });
        }
    }
    summary.blocks.sort_by_key(|b| b.name.to_ascii_lowercase());
    summary.xrefs.sort_by_key(|n| n.to_ascii_lowercase());
    summary.layers = sorted(doc.layers.names().map(str::to_string).collect());
    summary.linetypes = sorted(doc.line_types.names().map(str::to_string).collect());
    summary.text_styles = sorted(
        doc.text_styles
            .iter()
            .filter(|s| !s.is_shape_file)
            .map(|s| s.name.clone())
            .collect(),
    );
    summary.dim_styles = sorted(doc.dim_styles.iter().map(|s| s.name.clone()).collect());
    for object in doc.objects.values() {
        match object {
            ObjectType::MultiLeaderStyle(s) => summary.mleader_styles.push(s.name.clone()),
            ObjectType::TableStyle(s) => summary.table_styles.push(s.name.clone()),
            ObjectType::Layout(l) if !l.name.eq_ignore_ascii_case("Model") => {
                summary.layouts.push(l.name.clone())
            }
            _ => {}
        }
    }
    summary.mleader_styles = sorted(std::mem::take(&mut summary.mleader_styles));
    summary.table_styles = sorted(std::mem::take(&mut summary.table_styles));
    summary.layouts = sorted(std::mem::take(&mut summary.layouts));
    summary
}

fn sorted(mut names: Vec<String>) -> Vec<String> {
    names.sort_by_key(|n| n.to_ascii_lowercase());
    names.dedup();
    names
}

/// Find every drawing under `root` (its sub-folders too, hidden folders
/// skipped) whose content names match `pattern` (`*` and `?` wildcards), with no
/// cancel. The palette runs [`find_in_folder_until`] with its cancel flag.
#[cfg(test)]
pub(crate) fn find_in_folder(root: &Path, pattern: &str) -> Result<FindOutcome, String> {
    find_in_folder_until(root, pattern, &AtomicBool::new(false), || {})
}

/// The walk behind Find. It checks `cancel` before each folder and each drawing and
/// stops at the first check that is set: what it has found stays, nothing more is
/// added, and `cancelled` says the walk did not cover the tree. `after_folder` runs
/// once each folder has been searched.
pub(crate) fn find_in_folder_until(
    root: &Path,
    pattern: &str,
    cancel: &AtomicBool,
    mut after_folder: impl FnMut(),
) -> Result<FindOutcome, String> {
    if !root.is_dir() {
        return Err(crate::tf!("\"{}\" is not a folder.", root.display()).into_owned());
    }
    let mut outcome = FindOutcome::default();
    let mut folders = vec![root.to_path_buf()];
    // A folder reached twice (a symbolic link or junction back to an ancestor)
    // is searched once, so the walk always ends.
    let mut visited: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    'walk: while let Some(folder) = folders.pop() {
        if cancel.load(Ordering::Relaxed) {
            outcome.cancelled = true;
            break;
        }
        if let Ok(real) = folder.canonicalize() {
            if !visited.insert(real) {
                continue;
            }
        }
        let Ok(entries) = std::fs::read_dir(&folder) else {
            outcome.unreadable.push(folder);
            continue;
        };
        let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
        paths.sort();
        for path in paths {
            if cancel.load(Ordering::Relaxed) {
                outcome.cancelled = true;
                break 'walk;
            }
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                continue;
            }
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            if !is_drawing_file(&path) {
                continue;
            }
            outcome.drawings += 1;
            let Ok(doc) = crate::io::load_file(&path) else {
                outcome.unreadable.push(path);
                continue;
            };
            let names = summarize(&doc, |_| Vec::new());
            for category in Category::ALL {
                for name in names.names(category) {
                    if crate::io::xref_model::wildcard_match(&name, pattern) {
                        outcome.items.push(DcItem {
                            source: DcSource::File(path.clone()),
                            category,
                            name,
                        });
                    }
                }
            }
        }
        after_folder();
    }
    outcome.items.sort_by(|a, b| {
        (&a.source, a.category, a.name.to_ascii_lowercase()).cmp(&(
            &b.source,
            b.category,
            b.name.to_ascii_lowercase(),
        ))
    });
    Ok(outcome)
}

/// What a copy of one named definition brings into the active drawing.
enum CopyPlan {
    /// A layer, linetype, text style or dimension style: a table record and
    /// the records it needs.
    Record {
        label: &'static str,
        name: String,
        deps: ClipboardDeps,
    },
    /// A multileader or table style: an object and the text styles it needs.
    Style {
        kind: StyleKind,
        label: &'static str,
        name: String,
        object: ObjectType,
        deps: ClipboardDeps,
    },
    Layout {
        name: String,
        snapshot: crate::modules::layout::layout_command::LayoutSnapshot,
    },
    /// Xrefs are listed but not copied (they are attached, not copied).
    Xref { name: String },
}

/// Text-style names a row style refers to, by name.
fn table_style_text_names(style: &codec::objects::TableStyle) -> Vec<String> {
    [
        &style.data_row_style,
        &style.header_row_style,
        &style.title_row_style,
    ]
    .iter()
    .map(|row| row.text_style_name.clone())
    .collect()
}

/// The records a block definition needs, captured from `source`.
pub(crate) fn capture_block_definition(
    source: &CadDocument,
    name: &str,
) -> Result<ClipboardDeps, String> {
    if source.block_records.get(name).is_none() {
        return Err(crate::tf!("Block \"{}\" not found.", name).into_owned());
    }
    let probe = codec::EntityType::Insert(codec::entities::Insert::new(
        name.to_string(),
        codec::types::Vector3::ZERO,
    ));
    Ok(ClipboardDeps::capture(source, std::slice::from_ref(&probe)))
}

impl OpenCADStudio {
    pub(super) fn on_design_center(&mut self, m: DcMsg) -> Task<Message> {
        self.refresh_design_center();
        match m {
            DcMsg::Tab(tab) => self.design_center.tab = tab,
            DcMsg::Toggle(key) => return self.dc_toggle(key),
            DcMsg::Select(source, category) => self.dc_select(source, category),
            DcMsg::Filter(text) => self.design_center.filter = text,
            DcMsg::Find => return self.dc_find(),
            DcMsg::CancelFind => self.dc_cancel_find(),
            DcMsg::FindFinished(result) => self.dc_find_finished(result),
            DcMsg::ClearFind => self.design_center.found = None,
            #[cfg(target_arch = "wasm32")]
            DcMsg::AddFolder => {}
            #[cfg(not(target_arch = "wasm32"))]
            DcMsg::AddFolder => {
                return Task::perform(
                    async {
                        match rfd::AsyncFileDialog::new()
                            .set_title(crate::t!("Select a Folder for the Design Center").as_ref())
                            .pick_folder()
                            .await
                        {
                            Some(h) => Ok(crate::sys::handle_path(&h)),
                            None => Err("Cancelled".to_string()),
                        }
                    },
                    |r| Message::DesignCenter(DcMsg::FolderPicked(r)),
                );
            }
            DcMsg::FolderPicked(Ok(path)) => self.dc_add_root(path),
            DcMsg::FolderPicked(Err(e)) => {
                if e != "Cancelled" {
                    self.command_line.push_error(&e);
                }
            }
            DcMsg::RemoveFolder(path) => {
                self.design_center.roots.retain(|r| r != &path);
                self.persist_settings_if_changed();
            }
            DcMsg::Refresh => {
                self.design_center.summaries.clear();
                let expanded: Vec<PathBuf> = self
                    .design_center
                    .expanded
                    .iter()
                    .filter_map(|k| match k {
                        NodeKey::Folder(p) => Some(p.clone()),
                        NodeKey::Drawing(_) => None,
                    })
                    .collect();
                for folder in expanded {
                    self.dc_load_folder(&folder);
                }
            }
            DcMsg::CreateToolPalette(source) => return self.create_tool_palette_from(source),
            DcMsg::Press(item) => self.design_center.pressed = Some(item),
            DcMsg::Release(item) => return self.dc_release(item),
            DcMsg::Insert(item) => return self.dc_insert(item),
            DcMsg::Close => self.set_design_center_palette(false),
        }
        Task::none()
    }

    /// Open or close the Design Center (docked on the right, expanded).
    pub(crate) fn set_design_center_palette(&mut self, open: bool) {
        let id = crate::ui::dock::PanelId::DesignCenter;
        self.show_design_center = open;
        self.ribbon.set_design_center(open);
        if open {
            if self.dock.location(id).is_none() {
                self.dock
                    .dock(id, crate::app::config::DockSide::Right, usize::MAX);
            }
            self.dock_expanded = Some(id);
            self.refresh_design_center();
        } else if self.dock_expanded == Some(id) {
            self.dock_expanded = None;
        }
    }

    /// Re-read what the palette shows of the open and active drawings, the
    /// History list and the active drawing's folder.
    pub(crate) fn refresh_design_center(&mut self) {
        let open: Vec<OpenEntry> = self
            .tabs
            .iter()
            .filter(|t| !t.is_start)
            .map(|t| OpenEntry {
                id: t.id,
                title: t.tab_title.clone(),
            })
            .collect();
        let active = &self.tabs[self.active_tab];
        let current = (!active.is_start).then_some(DcSource::Open(active.id));
        let current_folder = active
            .current_path
            .as_ref()
            .and_then(|p| p.parent())
            .map(Path::to_path_buf);
        let recent = self.recent_files.clone();
        self.design_center.synced = Some((
            active.id,
            self.tabs.len(),
            self.recent_files.len(),
            active.current_path.clone(),
        ));
        let dc = &mut self.design_center;
        // The contents of a drawing that is no longer open are not kept.
        let open_ids: Vec<u64> = open.iter().map(|o| o.id).collect();
        dc.summaries.retain(|source, _| match source {
            DcSource::Open(id) => open_ids.contains(id),
            DcSource::File(_) => true,
        });
        dc.open = open;
        dc.current = current;
        dc.current_folder = current_folder;
        dc.recent = recent;
    }

    /// After each message: re-read the drawing lists when the palette shows and
    /// the active drawing, the open drawings or the history changed.
    pub(crate) fn refresh_design_center_if_stale(&mut self) {
        if !self.show_design_center {
            return;
        }
        let active = &self.tabs[self.active_tab];
        let key = (
            active.id,
            self.tabs.len(),
            self.recent_files.len(),
            active.current_path.clone(),
        );
        if self.design_center.synced.as_ref() != Some(&key) {
            self.refresh_design_center();
        }
    }

    /// Run `f` on the document of `source`: a drawing file is read for the call
    /// (its tab stays closed), an open drawing is used as it is.
    fn with_source_doc<R>(
        &self,
        source: &DcSource,
        f: impl FnOnce(&CadDocument) -> R,
    ) -> Result<R, String> {
        match source {
            DcSource::File(path) => {
                let doc = crate::io::load_file(path)?;
                Ok(f(&doc))
            }
            DcSource::Open(id) => {
                let j = self
                    .tabs
                    .iter()
                    .position(|t| t.id == *id)
                    .ok_or_else(|| crate::t!("That drawing is no longer open.").into_owned())?;
                Ok(f(&self.tabs[j].scene.document))
            }
        }
    }

    /// The contents of `source` as names (and block previews), read now.
    pub(super) fn dc_summary_of(&self, source: &DcSource) -> Result<DrawingSummary, String> {
        match source {
            DcSource::File(path) => {
                let doc = crate::io::load_file(path)?;
                let mut scene = Scene::new();
                scene.document = doc;
                Ok(summarize(&scene.document, |name| {
                    scene.block_preview_wires(name)
                }))
            }
            DcSource::Open(id) => {
                let j = self
                    .tabs
                    .iter()
                    .position(|t| t.id == *id)
                    .ok_or_else(|| crate::t!("That drawing is no longer open.").into_owned())?;
                let scene = &self.tabs[j].scene;
                Ok(summarize(&scene.document, |name| {
                    scene.block_preview_wires(name)
                }))
            }
        }
    }

    fn dc_toggle(&mut self, key: NodeKey) -> Task<Message> {
        if let NodeKey::Folder(path) = &key {
            self.design_center.find_root = Some(path.clone());
            if self.design_center.expanded.contains(&key) {
                self.design_center.expanded.remove(&key);
            } else {
                self.design_center.expanded.insert(key.clone());
                self.dc_load_folder(path);
            }
            return Task::none();
        }
        if !self.design_center.expanded.remove(&key) {
            self.design_center.expanded.insert(key);
        }
        Task::none()
    }

    /// Read a folder's sub-folders and drawings, folders first.
    fn dc_load_folder(&mut self, path: &Path) {
        let mut entries: Vec<FolderEntry> = std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if e.file_name().to_string_lossy().starts_with('.') {
                    return None;
                }
                if p.is_dir() {
                    Some(FolderEntry {
                        path: p,
                        folder: true,
                    })
                } else if is_drawing_file(&p) {
                    Some(FolderEntry {
                        path: p,
                        folder: false,
                    })
                } else {
                    None
                }
            })
            .collect();
        entries.sort_by_key(|e| (!e.folder, name_key(&e.path)));
        self.design_center
            .folder_entries
            .insert(path.to_path_buf(), entries);
    }

    pub(super) fn dc_add_root(&mut self, path: PathBuf) {
        if !self.design_center.roots.contains(&path) {
            self.design_center.roots.push(path.clone());
        }
        self.design_center.tab = crate::ui::window::design_center::DcTab::Folders;
        self.design_center
            .expanded
            .insert(NodeKey::Folder(path.clone()));
        self.dc_load_folder(&path);
        self.design_center.find_root = Some(path);
        self.persist_settings_if_changed();
    }

    fn dc_select(&mut self, source: DcSource, category: Category) {
        // An open drawing is read again each time, so its contents follow
        // edits; a drawing file is read once until Refresh.
        let cached = matches!(source, DcSource::File(_))
            && self.design_center.summaries.contains_key(&source);
        if !cached {
            match self.dc_summary_of(&source) {
                Ok(summary) => {
                    self.design_center.summaries.insert(source.clone(), summary);
                }
                Err(e) => {
                    self.command_line.push_error(&e);
                    return;
                }
            }
        }
        self.design_center.selection = Some((source, category));
        self.design_center.found = None;
    }

    fn dc_find(&mut self) -> Task<Message> {
        // One Find at a time: the cancel flag below belongs to the walk that is running.
        if self.design_center.searching {
            return Task::none();
        }
        let Some(root) = self
            .design_center
            .find_root
            .clone()
            .or_else(|| self.design_center.current_folder.clone())
        else {
            self.command_line
                .push_error(crate::t!("Choose a folder in the tree to search.").as_ref());
            return Task::none();
        };
        let filter = self.design_center.filter.trim();
        let pattern = if filter.is_empty() {
            "*".to_string()
        } else {
            filter.to_string()
        };
        let cancel = Arc::new(AtomicBool::new(false));
        self.design_center.searching = true;
        self.design_center.search_cancel = Some(Arc::clone(&cancel));
        Task::perform(
            async move { find_in_folder_until(&root, &pattern, &cancel, || {}) },
            |r| Message::DesignCenter(DcMsg::FindFinished(r)),
        )
    }

    /// Ask the running Find to stop at its next check. The walk's result arrives as
    /// `FindFinished`, which clears the searching state and keeps what was found.
    fn dc_cancel_find(&mut self) {
        if let Some(cancel) = self.design_center.search_cancel.as_ref() {
            cancel.store(true, Ordering::Relaxed);
        }
    }

    fn dc_find_finished(&mut self, result: Result<FindOutcome, String>) {
        self.design_center.searching = false;
        self.design_center.search_cancel = None;
        match result {
            Ok(outcome) => {
                if outcome.cancelled {
                    self.command_line.push_output(&crate::tf!(
                        "Find cancelled: {} match(es) in {} drawing(s) so far.",
                        outcome.items.len(),
                        outcome.drawings
                    ));
                } else {
                    self.command_line.push_output(&crate::tf!(
                        "Find: {} match(es) in {} drawing(s).",
                        outcome.items.len(),
                        outcome.drawings
                    ));
                }
                if !outcome.unreadable.is_empty() {
                    self.command_line.push_error(&crate::tf!(
                        "{} drawing(s) could not be read.",
                        outcome.unreadable.len()
                    ));
                }
                self.design_center.found = Some(outcome.items);
            }
            Err(e) => self.command_line.push_error(&e),
        }
    }

    /// A press and a release on the same item is a click; two clicks on it
    /// within the double-click time insert it. A release elsewhere ends the press.
    fn dc_release(&mut self, item: DcItem) -> Task<Message> {
        if self.design_center.pressed.take().as_ref() != Some(&item) {
            return Task::none();
        }
        let now = Instant::now();
        let previous = self.design_center.last_click.take();
        if let Some((prev, at)) = previous {
            if prev == item && now.duration_since(at) <= DOUBLE_CLICK {
                return self.dc_insert(item);
            }
        }
        self.design_center.last_click = Some((item, now));
        Task::none()
    }

    /// The item the palette press started on, taken by a release in the drawing.
    pub(super) fn take_design_center_drop(&mut self) -> Option<DcItem> {
        self.design_center.pressed.take()
    }

    /// A Design Center item dropped in the drawing: a block goes in where it
    /// lands; a definition is copied in.
    pub(super) fn drop_design_center_item(&mut self, item: DcItem) -> Task<Message> {
        if item.category != Category::Blocks {
            return self.dc_insert(item);
        }
        let at = self.tabs[self.active_tab].last_cursor_world;
        match self.dc_block_for_insert(&item) {
            Ok(name) => self.palette_insert(Item::Current(name), Some(at)),
            Err(e) => {
                self.command_line.push_error(&e);
                Task::none()
            }
        }
    }

    /// Double-click: a block starts placing; a definition is copied.
    fn dc_insert(&mut self, item: DcItem) -> Task<Message> {
        if item.category == Category::Blocks {
            return match self.dc_block_for_insert(&item) {
                Ok(name) => self.palette_insert(Item::Current(name), None),
                Err(e) => {
                    self.command_line.push_error(&e);
                    Task::none()
                }
            };
        }
        self.dc_copy(&item);
        Task::none()
    }

    /// Whether `source` is the active drawing.
    pub(super) fn dc_is_active(&self, source: &DcSource) -> bool {
        let active = &self.tabs[self.active_tab];
        match source {
            DcSource::Open(id) => *id == active.id,
            DcSource::File(path) => active.current_path.as_deref() == Some(path.as_path()),
        }
    }

    /// The block to insert for `item`. A block the drawing already has keeps
    /// its definition; otherwise the definition is brought in first (not as an
    /// undo step of its own, as a block definition stays in the drawing).
    pub(super) fn dc_block_for_insert(&mut self, item: &DcItem) -> Result<String, String> {
        let name = item.name.clone();
        if self.dc_is_active(&item.source) {
            return if self.block_exists(&name) {
                Ok(name)
            } else {
                Err(crate::tf!("Block \"{}\" not found.", name).into_owned())
            };
        }
        if self.block_exists(&name) && self.block_redefine_mode != 2 {
            return Ok(name);
        }
        let deps =
            self.with_source_doc(&item.source, |doc| capture_block_definition(doc, &name))??;
        self.apply_block_definition(deps, &name, false);
        Ok(name)
    }

    /// Plan a copy of a named definition from its source.
    fn dc_plan(&self, item: &DcItem) -> Result<CopyPlan, String> {
        let name = item.name.clone();
        let missing =
            |what: &str| crate::tf!("{} \"{}\" not found in the drawing.", what, name).into_owned();
        match item.category {
            Category::Layers => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let layer = doc
                        .layers
                        .get(&name)
                        .cloned()
                        .ok_or_else(|| missing("Layer"))?;
                    let mut deps = ClipboardDeps::default();
                    if let Some(lt) = doc.line_types.get(&layer.line_type).cloned() {
                        deps.linetypes.push(lt);
                    }
                    deps.layers.push(layer);
                    Ok(CopyPlan::Record {
                        label: "Layer",
                        name: name.clone(),
                        deps,
                    })
                })?
            }
            Category::Linetypes => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let lt = doc
                        .line_types
                        .get(&name)
                        .cloned()
                        .ok_or_else(|| missing("Linetype"))?;
                    let deps = ClipboardDeps {
                        linetypes: vec![lt],
                        ..Default::default()
                    };
                    Ok(CopyPlan::Record {
                        label: "Linetype",
                        name: name.clone(),
                        deps,
                    })
                })?
            }
            Category::Textstyles => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let style = doc
                        .text_styles
                        .get(&name)
                        .cloned()
                        .ok_or_else(|| missing("Text style"))?;
                    let deps = ClipboardDeps {
                        text_styles: vec![style],
                        ..Default::default()
                    };
                    Ok(CopyPlan::Record {
                        label: "Text style",
                        name: name.clone(),
                        deps,
                    })
                })?
            }
            Category::Dimstyles => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let style = doc
                        .dim_styles
                        .get(&name)
                        .cloned()
                        .ok_or_else(|| missing("Dimension style"))?;
                    let mut deps = ClipboardDeps::default();
                    // The text style is named by its name, or only by its handle
                    // when the file names it that way.
                    let text = doc.text_styles.get(&style.dimtxsty).cloned().or_else(|| {
                        (!style.dimtxsty_handle.is_null())
                            .then(|| {
                                doc.text_styles
                                    .iter()
                                    .find(|t| t.handle == style.dimtxsty_handle)
                                    .cloned()
                            })
                            .flatten()
                    });
                    if let Some(text) = text {
                        deps.text_styles.push(text);
                    }
                    let arrows: Vec<codec::EntityType> =
                        [&style.dimblk_name, &style.dimblk1_name, &style.dimblk2_name]
                            .into_iter()
                            .filter(|n| {
                                !n.trim().is_empty() && doc.block_records.get(n.as_str()).is_some()
                            })
                            .map(|n| {
                                codec::EntityType::Insert(codec::entities::Insert::new(
                                    n.clone(),
                                    codec::types::Vector3::ZERO,
                                ))
                            })
                            .collect();
                    if !arrows.is_empty() {
                        let captured = ClipboardDeps::capture(doc, &arrows);
                        deps.blocks = captured.blocks;
                        deps.layers = captured.layers;
                        deps.linetypes.extend(captured.linetypes);
                        deps.text_styles.extend(captured.text_styles);
                    }
                    deps.dim_styles.push(style);
                    Ok(CopyPlan::Record {
                        label: "Dimension style",
                        name: name.clone(),
                        deps,
                    })
                })?
            }
            Category::Multileaderstyles => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let object = doc
                        .objects
                        .values()
                        .find_map(|o| match o {
                            ObjectType::MultiLeaderStyle(s)
                                if s.name.eq_ignore_ascii_case(&name) =>
                            {
                                Some(ObjectType::MultiLeaderStyle(s.clone()))
                            }
                            _ => None,
                        })
                        .ok_or_else(|| missing("Multileader style"))?;
                    let mut deps = ClipboardDeps::default();
                    if let ObjectType::MultiLeaderStyle(style) = &object {
                        if let Some(handle) = style.text_style_handle {
                            if let Some(text) =
                                doc.text_styles.iter().find(|t| t.handle == handle).cloned()
                            {
                                deps.text_styles.push(text);
                            }
                        }
                    }
                    Ok(CopyPlan::Style {
                        kind: StyleKind::MLeader,
                        label: "Multileader style",
                        name: name.clone(),
                        object,
                        deps,
                    })
                })?
            }
            Category::Tablestyles => {
                self.with_source_doc(&item.source, |doc| -> Result<CopyPlan, String> {
                    let style = doc
                        .objects
                        .values()
                        .find_map(|o| match o {
                            ObjectType::TableStyle(s) if s.name.eq_ignore_ascii_case(&name) => {
                                Some(s.clone())
                            }
                            _ => None,
                        })
                        .ok_or_else(|| missing("Table style"))?;
                    let mut deps = ClipboardDeps::default();
                    for text_name in table_style_text_names(&style) {
                        if let Some(text) = doc.text_styles.get(&text_name).cloned() {
                            if !deps
                                .text_styles
                                .iter()
                                .any(|t| t.name.eq_ignore_ascii_case(&text_name))
                            {
                                deps.text_styles.push(text);
                            }
                        }
                    }
                    Ok(CopyPlan::Style {
                        kind: StyleKind::Table,
                        label: "Table style",
                        name: name.clone(),
                        object: ObjectType::TableStyle(style),
                        deps,
                    })
                })?
            }
            Category::Layouts => {
                let snapshot = self.with_source_doc(&item.source, |doc| {
                    crate::modules::layout::layout_command::snapshot_layout(doc, &name)
                })??;
                Ok(CopyPlan::Layout {
                    name: name.clone(),
                    snapshot,
                })
            }
            Category::Xrefs => Ok(CopyPlan::Xref { name: name.clone() }),
            Category::Blocks => Err(crate::t!("Blocks are inserted, not copied.").into_owned()),
        }
    }

    /// Copy the definition `item` into the active drawing, or report why not.
    fn dc_copy(&mut self, item: &DcItem) {
        let plan = match self.dc_plan(item) {
            Ok(plan) => plan,
            Err(e) => {
                self.command_line.push_error(&e);
                return;
            }
        };
        let i = self.active_tab;
        match plan {
            CopyPlan::Record { label, name, deps } => {
                let exists = {
                    let doc = &self.tabs[i].scene.document;
                    match label {
                        "Layer" => doc.layers.contains(&name),
                        "Linetype" => doc.line_types.contains(&name),
                        "Text style" => doc.text_styles.contains(&name),
                        _ => doc.dim_styles.contains(&name),
                    }
                };
                if exists {
                    self.report_duplicate(label, &name);
                    return;
                }
                self.push_undo_snapshot(i, UNDO_LABEL);
                self.merge_dependencies(i, &deps);
                self.tabs[i].dirty = true;
                self.command_line.push_output(&crate::tf!(
                    "{} \"{}\" copied to this drawing.",
                    label,
                    name
                ));
            }
            CopyPlan::Style {
                kind,
                label,
                name,
                object,
                deps,
            } => {
                if self.style_exists(kind, &name) {
                    self.report_duplicate(label, &name);
                    return;
                }
                self.push_undo_snapshot(i, UNDO_LABEL);
                self.merge_dependencies(i, &deps);
                let doc = &mut self.tabs[i].scene.document;
                let handle = doc.allocate_handle();
                let object = match object {
                    ObjectType::MultiLeaderStyle(mut s) => {
                        s.handle = handle;
                        ObjectType::MultiLeaderStyle(s)
                    }
                    ObjectType::TableStyle(mut s) => {
                        s.handle = handle;
                        ObjectType::TableStyle(s)
                    }
                    other => other,
                };
                doc.objects.insert(handle, object);
                if kind == StyleKind::MLeader {
                    crate::app::style_ops::sync_mleaderstyle_dictionary(doc);
                }
                self.tabs[i].dirty = true;
                self.after_style_change(kind);
                self.command_line.push_output(&crate::tf!(
                    "{} \"{}\" copied to this drawing.",
                    label,
                    name
                ));
            }
            CopyPlan::Layout { name, snapshot } => {
                let exists = self.tabs[i]
                    .scene
                    .layout_names()
                    .iter()
                    .any(|n| n.eq_ignore_ascii_case(&name));
                if exists {
                    self.report_duplicate("Layout", &name);
                    return;
                }
                self.push_undo_snapshot(i, UNDO_LABEL);
                match crate::modules::layout::layout_command::place_layout(
                    &mut self.tabs[i].scene.document,
                    &snapshot,
                    &name,
                ) {
                    Ok(_) => {
                        let scene = &mut self.tabs[i].scene;
                        scene.bump_layout_epoch();
                        scene.bump_geometry();
                        self.tabs[i].dirty = true;
                        self.command_line.push_output(&crate::tf!(
                            "Layout \"{}\" copied to this drawing.",
                            name
                        ));
                    }
                    Err(e) => {
                        self.cancel_pending_undo(i);
                        self.command_line.push_error(&format!("ADCENTER: {e}"));
                    }
                }
            }
            CopyPlan::Xref { name } => {
                self.command_line.push_info(&crate::tf!(
                    "Xref \"{}\" is listed only: attach it with XATTACH.",
                    name
                ));
            }
        }
    }

    fn report_duplicate(&mut self, label: &str, name: &str) {
        self.command_line.push_info(&crate::tf!(
            "{} \"{}\" already exists in this drawing; duplicate definitions will be ignored.",
            label,
            name
        ));
    }
}
