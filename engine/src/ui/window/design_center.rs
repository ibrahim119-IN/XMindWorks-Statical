//! The docked Design Center palette (ADCENTER): a folder tree (folders, the
//! drawings in them, and each drawing's content categories), the open
//! drawings, the recent-drawing history, one content list with a name filter,
//! and Find across a folder. Content is read from drawings without opening
//! them; a double-click or a drop into the drawing inserts it.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Arc;
use std::time::Instant;

use crate::app::Message;
use crate::scene::model::wire_model::WireModel;
use crate::ui::dock::PanelId;
use crate::ui::style::common::muted_style;
use crate::ui::style::form::{button_style, field_style};
use crate::ui::window::block_palette::preview_canvas;
use crate::ui::window::pdf_dialogs::{accent_text, well_style};
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, text, text_input, Space,
};
use iced::{Background, Element, Fill, Length, Theme};

/// Two presses on one item this close together are a double-click.
pub const DOUBLE_CLICK: std::time::Duration = std::time::Duration::from_millis(500);

/// The palette's tabs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum DcTab {
    #[default]
    Folders,
    Open,
    History,
}

impl DcTab {
    fn label(self) -> String {
        match self {
            DcTab::Folders => crate::t!("Folders"),
            DcTab::Open => crate::t!("Open Drawings"),
            DcTab::History => crate::t!("History"),
        }
        .into_owned()
    }
}

/// The content categories of a drawing, in the order the tree lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    Blocks,
    Dimstyles,
    Layers,
    Layouts,
    Linetypes,
    Multileaderstyles,
    Tablestyles,
    Textstyles,
    Xrefs,
}

impl Category {
    pub const ALL: [Category; 9] = [
        Category::Blocks,
        Category::Dimstyles,
        Category::Layers,
        Category::Layouts,
        Category::Linetypes,
        Category::Multileaderstyles,
        Category::Tablestyles,
        Category::Textstyles,
        Category::Xrefs,
    ];

    pub fn label(self) -> String {
        match self {
            Category::Blocks => crate::t!("Blocks"),
            Category::Dimstyles => crate::t!("Dimstyles"),
            Category::Layers => crate::t!("Layers"),
            Category::Layouts => crate::t!("Layouts"),
            Category::Linetypes => crate::t!("Linetypes"),
            Category::Multileaderstyles => crate::t!("Multileaderstyles"),
            Category::Tablestyles => crate::t!("Tablestyles"),
            Category::Textstyles => crate::t!("Textstyles"),
            Category::Xrefs => crate::t!("Xrefs"),
        }
        .into_owned()
    }
}

/// Where content comes from: a drawing file read from disk, or a drawing open
/// in this session (its live document, by tab id).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DcSource {
    File(PathBuf),
    Open(u64),
}

/// One named thing in a drawing: a block, a layer, a style, a layout, ...
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DcItem {
    pub source: DcSource,
    pub category: Category,
    pub name: String,
}

/// A node of the tree whose expansion is kept.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum NodeKey {
    Folder(PathBuf),
    Drawing(DcSource),
}

/// One entry of an expanded folder.
#[derive(Debug, Clone)]
pub struct FolderEntry {
    pub path: PathBuf,
    pub folder: bool,
}

/// An open drawing listed on the Open Drawings tab.
#[derive(Debug, Clone)]
pub struct OpenEntry {
    pub id: u64,
    pub title: String,
}

/// What Find found in a folder: the matching names, how many drawings were
/// read, the drawings that could not be read, and whether a cancel stopped the walk
/// before it covered the whole tree.
#[derive(Debug, Clone, Default)]
pub struct FindOutcome {
    pub items: Vec<DcItem>,
    pub drawings: usize,
    pub unreadable: Vec<PathBuf>,
    pub cancelled: bool,
}

/// One block of a drawing with its preview geometry.
#[derive(Debug, Clone)]
pub struct BlockPreview {
    pub name: String,
    pub wires: Vec<WireModel>,
}

/// The names of a drawing's content, per category.
#[derive(Debug, Clone, Default)]
pub struct DrawingSummary {
    pub blocks: Vec<BlockPreview>,
    pub layers: Vec<String>,
    pub linetypes: Vec<String>,
    pub text_styles: Vec<String>,
    pub dim_styles: Vec<String>,
    pub mleader_styles: Vec<String>,
    pub table_styles: Vec<String>,
    pub layouts: Vec<String>,
    pub xrefs: Vec<String>,
}

impl DrawingSummary {
    /// The names a category lists, in drawing order.
    pub fn names(&self, category: Category) -> Vec<String> {
        match category {
            Category::Blocks => self.blocks.iter().map(|b| b.name.clone()).collect(),
            Category::Dimstyles => self.dim_styles.clone(),
            Category::Layers => self.layers.clone(),
            Category::Layouts => self.layouts.clone(),
            Category::Linetypes => self.linetypes.clone(),
            Category::Multileaderstyles => self.mleader_styles.clone(),
            Category::Tablestyles => self.table_styles.clone(),
            Category::Textstyles => self.text_styles.clone(),
            Category::Xrefs => self.xrefs.clone(),
        }
    }
}

/// Every message the Design Center emits. Wrapped in `Message::DesignCenter`.
#[derive(Debug, Clone)]
pub enum DcMsg {
    Tab(DcTab),
    /// Expand or collapse a folder or a drawing node.
    Toggle(NodeKey),
    /// Show one category of a drawing.
    Select(DcSource, Category),
    Filter(String),
    /// Search the folder `find_root` and its sub-folders by name.
    Find,
    /// Stop the Find that is searching. What it has found so far stays.
    CancelFind,
    FindFinished(Result<FindOutcome, String>),
    ClearFind,
    AddFolder,
    FolderPicked(Result<PathBuf, String>),
    RemoveFolder(PathBuf),
    /// Forget cached drawing contents and re-read them.
    Refresh,
    /// One block tool per block of a drawing, on a new tool palette.
    CreateToolPalette(DcSource),
    Press(DcItem),
    Release(DcItem),
    /// A double-click on an item: insert it.
    Insert(DcItem),
    Close,
}

/// Panel state held on the app.
#[derive(Default)]
pub struct DesignCenter {
    pub tab: DcTab,
    pub filter: String,
    /// Folders the user added to the Folders tab (persisted in the settings).
    pub roots: Vec<PathBuf>,
    /// The folder of the active drawing, the first root of the Folders tab.
    pub current_folder: Option<PathBuf>,
    /// The drawings open in this session.
    pub open: Vec<OpenEntry>,
    /// The active drawing's source.
    pub current: Option<DcSource>,
    /// The History tab: recently opened drawing files.
    pub recent: Vec<PathBuf>,
    pub expanded: BTreeSet<NodeKey>,
    /// The entries of each expanded folder.
    pub folder_entries: HashMap<PathBuf, Vec<FolderEntry>>,
    /// The folder Find searches (the last folder clicked).
    pub find_root: Option<PathBuf>,
    pub selection: Option<(DcSource, Category)>,
    /// Drawing contents read so far; a file's entry stays until Refresh.
    pub summaries: HashMap<DcSource, DrawingSummary>,
    /// The result of the last Find, shown instead of the selected category.
    pub found: Option<Vec<DcItem>>,
    pub searching: bool,
    /// The cancel flag of the Find that is searching; setting it stops the walk.
    pub search_cancel: Option<Arc<AtomicBool>>,
    /// The item a press started on (a drag until released).
    pub pressed: Option<DcItem>,
    /// The last click, for the double-click.
    pub last_click: Option<(DcItem, Instant)>,
    /// What the drawing lists were last read for: the active tab, the number
    /// of open tabs and of recent files, and the active drawing's path.
    pub synced: Option<(u64, usize, usize, Option<PathBuf>)>,
}

impl DesignCenter {
    /// Whether `item` is the one a press started on.
    pub fn is_pressed(&self, item: &DcItem) -> bool {
        self.pressed.as_ref() == Some(item)
    }

    /// The summary of `source`, when its contents have been read.
    pub fn summary(&self, source: &DcSource) -> Option<&DrawingSummary> {
        self.summaries.get(source)
    }

    /// Whether `pattern` (a name with `*`/`?` wildcards) passes the filter.
    fn passes(&self, name: &str) -> bool {
        let pattern = self.filter.trim();
        pattern.is_empty() || crate::io::xref_model::wildcard_match(name, pattern)
    }

    /// The names of the selected category that pass the filter.
    fn content_names(&self) -> Vec<DcItem> {
        let Some((source, category)) = self.selection.as_ref() else {
            return Vec::new();
        };
        let Some(summary) = self.summary(source) else {
            return Vec::new();
        };
        summary
            .names(*category)
            .into_iter()
            .filter(|name| self.passes(name))
            .map(|name| DcItem {
                source: source.clone(),
                category: *category,
                name,
            })
            .collect()
    }
}

/// The file name of `path` without its extension, for a tree label.
pub fn drawing_label(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn dm(msg: DcMsg) -> Message {
    Message::DesignCenter(msg)
}

fn icon_button<'a>(bytes: &'static [u8], tip: &str, msg: DcMsg) -> Element<'a, Message> {
    crate::ui::dock::tool_button(
        crate::ui::icons::themed_secondary(bytes, 14.0),
        crate::t!(tip).into_owned(),
        dm(msg),
    )
}

/// One row of the tree or of the content list: an indent, an optional
/// disclosure arrow, an icon and a label, pressed with `on_press`.
fn tree_row<'a>(
    depth: usize,
    arrow: Option<bool>,
    icon: &'static [u8],
    label: String,
    selected: bool,
    on_press: Message,
) -> Element<'a, Message> {
    let disclosure: Element<'a, Message> = match arrow {
        Some(true) => crate::ui::icons::themed_arrow_down(10.0),
        Some(false) => crate::ui::icons::themed_arrow_right(10.0),
        None => Space::new().width(Length::Fixed(10.0)).into(),
    };
    let body = row![
        Space::new().width(Length::Fixed(12.0 * depth as f32)),
        disclosure,
        crate::ui::icons::themed_secondary(icon, 13.0),
        text(crate::ui::text_util::elide(&label, 28))
            .size(11)
            .width(Fill),
    ]
    .spacing(4)
    .align_y(iced::Center);
    mouse_area(
        container(body)
            .padding([2, 4])
            .width(Fill)
            .style(move |theme: &Theme| container::Style {
                background: selected.then(|| Background::Color(theme.palette().primary.weak.color)),
                ..Default::default()
            }),
    )
    .on_press(on_press)
    .interaction(iced::mouse::Interaction::Pointer)
    .into()
}

const FOLDER_ICON: &[u8] = include_bytes!("../../../assets/icons/ui/folder.svg");
const DOC_ICON: &[u8] = include_bytes!("../../../assets/icons/ui/doc.svg");
const CATEGORY_ICON: &[u8] = include_bytes!("../../../assets/icons/blocks/block.svg");
const FIND_ICON: &[u8] = include_bytes!("../../../assets/icons/find.svg");
const PLUS_ICON: &[u8] = include_bytes!("../../../assets/icons/ui/plus.svg");
const REFRESH_ICON: &[u8] = include_bytes!("../../../assets/icons/ui/refresh.svg");
const CLOSE_ICON: &[u8] = include_bytes!("../../../assets/icons/ui/close.svg");

/// The category rows under an expanded drawing.
fn category_rows<'a>(
    dc: &'a DesignCenter,
    source: &DcSource,
    depth: usize,
    out: &mut Vec<Element<'a, Message>>,
) {
    for category in Category::ALL {
        let selected = dc.selection.as_ref() == Some(&(source.clone(), category));
        out.push(tree_row(
            depth,
            None,
            CATEGORY_ICON,
            category.label(),
            selected,
            dm(DcMsg::Select(source.clone(), category)),
        ));
    }
}

/// A drawing node: its row, and its categories when expanded.
fn drawing_node<'a>(
    dc: &'a DesignCenter,
    source: DcSource,
    label: String,
    depth: usize,
    out: &mut Vec<Element<'a, Message>>,
) {
    let key = NodeKey::Drawing(source.clone());
    let open = dc.expanded.contains(&key);
    out.push(tree_row(
        depth,
        Some(open),
        DOC_ICON,
        label,
        false,
        dm(DcMsg::Toggle(key)),
    ));
    if open {
        category_rows(dc, &source, depth + 1, out);
    }
}

/// A folder node: its row, then its drawings and sub-folders when expanded.
fn folder_node<'a>(
    dc: &'a DesignCenter,
    path: &Path,
    depth: usize,
    out: &mut Vec<Element<'a, Message>>,
) {
    let key = NodeKey::Folder(path.to_path_buf());
    let open = dc.expanded.contains(&key);
    let label = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string());
    out.push(tree_row(
        depth,
        Some(open),
        FOLDER_ICON,
        label,
        dc.find_root.as_deref() == Some(path),
        dm(DcMsg::Toggle(key)),
    ));
    if !open {
        return;
    }
    let Some(entries) = dc.folder_entries.get(path) else {
        return;
    };
    for entry in entries {
        if entry.folder {
            folder_node(dc, &entry.path, depth + 1, out);
        } else {
            drawing_node(
                dc,
                DcSource::File(entry.path.clone()),
                drawing_label(&entry.path),
                depth + 1,
                out,
            );
        }
    }
}

fn folders_tree<'a>(dc: &'a DesignCenter) -> Vec<Element<'a, Message>> {
    let mut rows = Vec::new();
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(folder) = dc.current_folder.as_ref() {
        roots.push(folder.clone());
    }
    for root in &dc.roots {
        if !roots.contains(root) {
            roots.push(root.clone());
        }
    }
    if roots.is_empty() {
        rows.push(
            container(
                text(crate::t!("Add a folder with + to browse drawings."))
                    .size(11)
                    .style(muted_style),
            )
            .padding(4)
            .into(),
        );
    }
    for root in &roots {
        folder_node(dc, root, 0, &mut rows);
        if dc.roots.contains(root) {
            rows.push(
                row![
                    Space::new().width(Fill),
                    crate::ui::dock::tool_button(
                        crate::ui::icons::themed_secondary(CLOSE_ICON, 10.0),
                        crate::t!("Remove folder").into_owned(),
                        dm(DcMsg::RemoveFolder(root.clone())),
                    ),
                ]
                .into(),
            );
        }
    }
    rows
}

fn open_tree<'a>(dc: &'a DesignCenter) -> Vec<Element<'a, Message>> {
    let mut rows = Vec::new();
    if dc.open.is_empty() {
        rows.push(
            container(
                text(crate::t!("No drawings are open."))
                    .size(11)
                    .style(muted_style),
            )
            .padding(4)
            .into(),
        );
    }
    for entry in &dc.open {
        drawing_node(
            dc,
            DcSource::Open(entry.id),
            entry.title.clone(),
            0,
            &mut rows,
        );
    }
    rows
}

fn history_tree<'a>(dc: &'a DesignCenter) -> Vec<Element<'a, Message>> {
    let mut rows = Vec::new();
    if dc.recent.is_empty() {
        rows.push(
            container(
                text(crate::t!("No recent drawings."))
                    .size(11)
                    .style(muted_style),
            )
            .padding(4)
            .into(),
        );
    }
    for path in &dc.recent {
        drawing_node(
            dc,
            DcSource::File(path.clone()),
            drawing_label(path),
            0,
            &mut rows,
        );
    }
    rows
}

/// One content item: a block with its preview, or a name.
fn item_row<'a>(dc: &'a DesignCenter, item: DcItem) -> Element<'a, Message> {
    let preview: Option<&'a [WireModel]> = match (&item.source, item.category) {
        (source, Category::Blocks) => dc
            .summary(source)
            .and_then(|s| s.blocks.iter().find(|b| b.name == item.name))
            .map(|b| &b.wires[..]),
        _ => None,
    };
    let body: Element<'a, Message> = match preview {
        Some(wires) => column![
            preview_canvas(wires, 36.0),
            text(crate::ui::text_util::elide(&item.name, 30)).size(10),
        ]
        .spacing(2)
        .into(),
        None => text(crate::ui::text_util::elide(&item.name, 34))
            .size(11)
            .into(),
    };
    let pressed = dc.is_pressed(&item);
    let card = container(body)
        .padding(4)
        .width(Fill)
        .style(move |theme: &Theme| container::Style {
            background: Some(Background::Color(if pressed {
                theme.palette().background.strong.color
            } else {
                theme.palette().background.weak.color
            })),
            border: iced::Border {
                color: theme.palette().background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        });
    mouse_area(card)
        .on_press(dm(DcMsg::Press(item.clone())))
        .on_release(dm(DcMsg::Release(item)))
        .interaction(iced::mouse::Interaction::Pointer)
        .into()
}

/// The content pane: the Find results, or the selected category's names.
fn content<'a>(dc: &'a DesignCenter) -> Element<'a, Message> {
    let (heading, items, empty): (String, Vec<DcItem>, String) = match &dc.found {
        Some(found) => (
            crate::tf!("Find results ({})", found.len()).into_owned(),
            found
                .iter()
                .filter(|i| dc.passes(&i.name))
                .cloned()
                .collect(),
            crate::t!("No matches").into_owned(),
        ),
        None => match &dc.selection {
            Some((_, category)) => (
                category.label().to_uppercase(),
                dc.content_names(),
                crate::t!("Nothing in this category.").into_owned(),
            ),
            None => (
                crate::t!("CONTENT").into_owned(),
                Vec::new(),
                crate::t!("Choose a drawing's category in the tree.").into_owned(),
            ),
        },
    };
    let mut list = column![].spacing(4);
    if items.is_empty() {
        list = list.push(container(text(empty).size(11).style(muted_style)).padding(6));
    }
    for item in items {
        list = list.push(item_row(dc, item));
    }
    let mut footer = row![].spacing(4).align_y(iced::Center);
    if dc.found.is_some() {
        footer = footer.push(
            button(text(crate::t!("Clear Find results").into_owned()).size(10))
                .on_press(dm(DcMsg::ClearFind))
                .style(button_style(false))
                .padding([3, 6]),
        );
    }
    let block_source = match dc.selection.as_ref() {
        Some((source, Category::Blocks)) if dc.found.is_none() => Some(source.clone()),
        _ => None,
    };
    if let Some(source) = block_source {
        footer = footer.push(
            button(text(crate::t!("Create Tool Palette").into_owned()).size(10))
                .on_press(dm(DcMsg::CreateToolPalette(source)))
                .style(button_style(false))
                .padding([3, 6]),
        );
    }
    column![
        text(heading).size(10).style(accent_text),
        scrollable(container(list).padding(iced::Padding {
            top: 0.0,
            right: 8.0,
            bottom: 0.0,
            left: 0.0
        }))
        .width(Fill)
        .height(Fill),
        footer,
    ]
    .spacing(4)
    .height(Fill)
    .into()
}

/// Build the docked panel element from the palette state.
pub fn view(dc: &DesignCenter, width: f32, auto_collapse: bool) -> Element<'_, Message> {
    let title_bar = crate::ui::dock::title_bar(
        PanelId::DesignCenter,
        crate::t!("Design Center").into_owned(),
        auto_collapse,
    );

    let tabs = {
        let buttons = [DcTab::Folders, DcTab::Open, DcTab::History].map(|t| {
            button(text(t.label()).size(10).width(Fill).align_x(iced::Center))
                .on_press(dm(DcMsg::Tab(t)))
                .style(button_style(t == dc.tab))
                .padding([5, 1])
                .width(Fill)
                .into()
        });
        container(iced::widget::Row::with_children(buttons).spacing(2))
            .padding(2)
            .width(Fill)
            .style(well_style)
    };

    let find_row = row![
        text_input(&crate::t!("Filter... (* ? wildcards)"), &dc.filter)
            .on_input(|v| dm(DcMsg::Filter(v)))
            .padding([4, 8])
            .size(12)
            .style(field_style)
            .width(Fill),
        crate::ui::dock::tool_button(
            crate::ui::icons::themed_secondary(FIND_ICON, 14.0),
            crate::t!("Find by name in the selected folder").into_owned(),
            dm(DcMsg::Find),
        ),
    ]
    .spacing(4)
    .align_y(iced::Center);

    let tree_head = row![
        text(dc.tab.label().to_uppercase())
            .size(10)
            .style(accent_text),
        Space::new().width(Fill),
        if dc.tab == DcTab::Folders {
            icon_button(PLUS_ICON, "Add a folder", DcMsg::AddFolder)
        } else {
            Space::new().into()
        },
        icon_button(REFRESH_ICON, "Refresh", DcMsg::Refresh),
    ]
    .spacing(4)
    .align_y(iced::Center);

    let tree_rows = match dc.tab {
        DcTab::Folders => folders_tree(dc),
        DcTab::Open => open_tree(dc),
        DcTab::History => history_tree(dc),
    };
    let tree = scrollable(column(tree_rows).spacing(1).width(Fill))
        .width(Fill)
        .height(Length::FillPortion(1));

    let mut body = column![tabs, find_row, tree_head, tree]
        .spacing(6)
        .height(Fill);
    if dc.searching {
        body = body.push(
            row![
                text(crate::t!("Searching the folder..."))
                    .size(10)
                    .style(muted_style),
                Space::new().width(Fill),
                button(text(crate::t!("Cancel").into_owned()).size(10))
                    .on_press(dm(DcMsg::CancelFind))
                    .style(button_style(false))
                    .padding([2, 8]),
            ]
            .spacing(4)
            .align_y(iced::Center),
        );
    }
    body = body.push(
        container(content(dc))
            .height(Length::FillPortion(1))
            .width(Fill),
    );

    crate::ui::dock::frame(column![title_bar, body].spacing(6), width)
}
