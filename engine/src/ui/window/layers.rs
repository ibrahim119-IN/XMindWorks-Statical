//! Layer Manager — floating window.

use crate::app::Message;
use crate::ui::properties::{lw_options, LinetypeItem, LwItem};
use crate::ui::style::common::muted_style;
use crate::ui::style::row_button::{cell_button_style, header_button_style};
use crate::ui::ROW_H;
use codec::tables::layer::Layer as DocLayer;
use codec::tables::Table;
use codec::types::aci_table::aci_to_rgb;
use codec::types::{Color as AcadColor, LineWeight};
use codec::Handle;
use iced::widget::{
    button, checkbox, column, combo_box, container, mouse_area, row, scrollable, text, text_input,
    tooltip,
};
use iced::Padding;
use iced::{Background, Border, Color, Element, Fill, Length, Theme};
use crate::t;
use std::borrow::Cow;

// ── Per-viewport column descriptor ───────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct VpCol {
    pub handle: Handle,
    pub label: String,
}

/// Sortable column in the Layer Manager table. Clicking a header sorts by
/// that column; clicking the active header again flips the direction (#133).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LayerSortCol {
    Name,
    On,
    Freeze,
    Lock,
    Plot,
    Color,
    Linetype,
    Lineweight,
    Transparency,
    PlotStyle,
}

// ── Row-height-derived constants ─────────────────────────────────────────
/// SVG icon size inside a layer-table cell.
const ICON_SZ: f32 = ROW_H * 0.62; // ≈16 px at ROW_H=26
/// Font size for cell text.
const FONT_SZ: f32 = ROW_H * 0.42; // ≈11 px at ROW_H=26
/// Vertical padding for combo_box / text_input so their total height = ROW_H.
const COMBO_PAD_V: f32 = (ROW_H - FONT_SZ * 1.3 - 2.0) / 2.0;
const LINETYPE_MENU_W: f32 = 220.0;
/// The filter tree's width, and the height it scrolls within.
const FILTER_TREE_W: f32 = 200.0;
const FILTER_TREE_H: f32 = 150.0;
/// Widget id for the layer-table scrollable, so a freshly created layer can be
/// scrolled into view after it is added (#271).
pub const LAYER_TABLE_SCROLL_ID: &str = "layer-manager-table-scroll";

fn table_input_style(
    theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    let palette = theme.palette();
    let border = match status {
        iced::widget::text_input::Status::Focused { .. } => palette.primary.base.color,
        _ => palette.background.neutral.color,
    };
    iced::widget::text_input::Style {
        background: Background::Color(palette.background.base.color),
        border: Border {
            color: border,
            width: 1.0,
            radius: 2.0.into(),
        },
        icon: palette.background.base.text,
        placeholder: palette.background.base.text.scale_alpha(0.48),
        value: palette.background.base.text,
        selection: palette.primary.base.color.scale_alpha(0.5),
    }
}

// ── Layer data ────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct Layer {
    pub name: String,
    pub visible: bool,
    pub frozen: bool,
    pub locked: bool,
    pub plottable: bool,
    pub color: AcadColor,
    pub color_name: Option<String>,
    pub book_name: Option<String>,
    pub linetype: String,
    pub lineweight: LineWeight,
    pub transparency: i32,
    /// The layer's own plot style name (the value a viewport override is compared with).
    pub plot_style: String,
    /// Freeze state per-viewport, indexed parallel to LayerPanel::vp_cols.
    pub vp_frozen: Vec<bool>,
    /// New VP Freeze: frozen in viewports created later.
    pub new_vp_frozen: bool,
    /// The active viewport's overrides of this layer; `None` when no viewport is active.
    pub vp_view: Option<crate::scene::vp_layer::VpLayerView>,
}

impl Layer {
    pub fn new(name: &str, color: AcadColor) -> Self {
        Self {
            name: name.to_string(),
            visible: true,
            frozen: false,
            locked: false,
            plottable: true,
            color,
            color_name: None,
            book_name: None,
            linetype: "Continuous".to_string(),
            lineweight: LineWeight::Default,
            transparency: 0,
            plot_style: "Normal".to_string(),
            vp_frozen: vec![],
            new_vp_frozen: false,
            vp_view: None,
        }
    }
}

// ── Panel state ───────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct LayerPanel {
    pub layers: Vec<Layer>,
    #[allow(dead_code)]
    pub visible: bool,
    /// Anchor row: the last row clicked. Drives the editable combos and the
    /// Shift-range origin. Its layer is always part of `selected_multi`.
    pub selected: Option<usize>,
    /// All selected rows (Ctrl/Shift extend it). Bulk property changes and
    /// deletion act on every row here. Empty ⇔ nothing selected.
    pub selected_multi: Vec<usize>,
    pub editing: Option<usize>,
    pub edit_buf: String,
    pub current_layer: String,
    pub linetype_items: Vec<LinetypeItem>,
    pub color_picker_row: Option<usize>,
    pub color_full_palette: bool,
    pub linetype_combo: combo_box::State<LinetypeItem>,
    pub lw_combo: combo_box::State<LwItem>,
    /// The VP Linetype and VP Lineweight pickers, shown on the anchor row like the global ones.
    pub vp_linetype_combo: combo_box::State<LinetypeItem>,
    pub vp_lw_combo: combo_box::State<LwItem>,
    /// The row whose VP Color swatch dropdown is open.
    pub vp_color_picker_row: Option<usize>,
    /// The drawing's plot style names, offered by the VP Plot Style picker.
    pub vp_plot_styles: Vec<String>,
    /// A named (STB) drawing: the Plot Style column is a picker. In a color-dependent
    /// drawing the column shows each layer's Color_N name, read-only.
    pub plot_style_named: bool,
    /// The names the Plot Style picker offers in a named drawing.
    pub layer_plot_styles: Vec<String>,
    /// Per-viewport columns (only populated when in a paper layout with viewports).
    pub vp_cols: Vec<VpCol>,
    /// Active sort column, or `None` for document order.
    pub sort_col: Option<LayerSortCol>,
    /// Sort direction; `true` = ascending.
    pub sort_asc: bool,
    /// Live name filter from the search box; empty shows every layer (#343).
    pub filter: String,
    /// Invert filter: shows the layers the name filter does not match.
    pub filter_invert: bool,
    /// The viewport whose overrides the VP columns show, when one is active or selected.
    pub vp_active: Option<Handle>,
    /// All Used Layers: the table shows only the layers the drawing's entities use.
    pub used_only: bool,
    /// The layers the drawing's entities use, filled while All Used Layers is on.
    pub used_layers: Vec<String>,
    /// The drawing's layer filters, as the filter tree shows them.
    pub filters: Vec<FilterView>,
    /// The filter the table shows, by name; `None` shows every layer.
    pub active_filter: Option<String>,
    /// The name box of the active filter; the rename happens on Enter.
    pub filter_name_edit: String,
    /// Filters whose nested filters the tree hides, by name. UI state only; the
    /// drawing does not store it. A filter not listed here is expanded.
    pub collapsed_filters: Vec<String>,
}

/// One layer filter as the Layer Manager shows it.
#[derive(Clone, Debug)]
pub struct FilterView {
    pub name: String,
    /// The filters the drawing stores as nested under this one, in stored order.
    pub nested: Vec<String>,
    pub kind: FilterViewKind,
}

/// A node of the Layer Manager's filter tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LayerTreeNode {
    /// The root: every layer.
    All,
    /// The layers the drawing's entities use.
    AllUsed,
    /// A layer filter, by name.
    Filter(String),
}

/// One row of the filter tree, top to bottom.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayerTreeRow {
    pub node: LayerTreeNode,
    /// 0 for All; All Used Layers and the top-level filters are 1.
    pub depth: usize,
    /// Whether the filter has nested filters to show or hide.
    pub expandable: bool,
    /// Whether its nested filters are shown.
    pub expanded: bool,
}

/// What a filter selects.
#[derive(Clone, Debug)]
pub enum FilterViewKind {
    /// Layers whose properties match the expression. `expr` is the parsed
    /// expression, or the reason it cannot be read; such a filter shows no layers.
    Property {
        expression: String,
        expr: Result<crate::modules::draw::layers::layer_filter::Expr, String>,
    },
    /// The layers named here.
    Group { members: Vec<String> },
}

impl Default for LayerPanel {
    fn default() -> Self {
        Self {
            visible: false,
            layers: vec![Layer::new("0", AcadColor::Index(7))],
            selected: None,
            selected_multi: Vec::new(),
            editing: None,
            edit_buf: String::new(),
            current_layer: "0".to_string(),
            linetype_items: vec![LinetypeItem {
                name: "Continuous".into(),
                art: String::new(),
            }],
            color_picker_row: None,
            color_full_palette: false,
            linetype_combo: combo_box::State::new(vec![LinetypeItem {
                name: "Continuous".into(),
                art: String::new(),
            }]),
            lw_combo: combo_box::State::new(lw_options()),
            vp_linetype_combo: combo_box::State::new(vec![LinetypeItem {
                name: "Continuous".into(),
                art: String::new(),
            }]),
            vp_lw_combo: combo_box::State::new(lw_options()),
            vp_color_picker_row: None,
            vp_plot_styles: vec![],
            plot_style_named: false,
            layer_plot_styles: vec![],
            vp_cols: vec![],
            // Default to alphabetical (Name) order in both the Layer Manager
            // table and the ribbon's quick layer dropdown (#270). A header
            // click still re-sorts by any other column.
            sort_col: Some(LayerSortCol::Name),
            sort_asc: true,
            filter: String::new(),
            filter_invert: false,
            vp_active: None,
            used_only: false,
            used_layers: Vec::new(),
            filters: Vec::new(),
            active_filter: None,
            filter_name_edit: String::new(),
            collapsed_filters: Vec::new(),
        }
    }
}

impl LayerPanel {
    /// Sync layers + update per-viewport freeze columns.
    /// `vp_info`: list of (vp_handle, vp_label, frozen_layer_handles) from scene.
    pub fn sync_with_viewports(
        &mut self,
        doc_layers: &Table<DocLayer>,
        vp_info: Vec<(Handle, String, Vec<Handle>)>,
    ) {
        // The rebuild below re-indexes rows, so capture the selection by name
        // first and re-resolve it after (indices alone would go stale).
        let anchor_name = self
            .selected
            .and_then(|i| self.layers.get(i))
            .map(|l| l.name.clone());
        let multi_names: Vec<String> = self
            .selected_multi
            .iter()
            .filter_map(|&i| self.layers.get(i).map(|l| l.name.clone()))
            .collect();

        self.vp_cols = vp_info
            .iter()
            .map(|(h, label, _)| VpCol {
                handle: *h,
                label: label.clone(),
            })
            .collect();

        self.layers = doc_layers
            .iter()
            // The reference's hidden system layers (`*ADSK_CONSTRAINTS`) stay out.
            .filter(|l| !l.name.starts_with('*'))
            .map(|l| {
                let layer_handle = l.handle;
                let vp_frozen = vp_info
                    .iter()
                    .map(|(_, _, frozen_handles)| frozen_handles.contains(&layer_handle))
                    .collect();
                Layer {
                    name: l.name.clone(),
                    visible: !l.flags.off,
                    frozen: l.flags.frozen,
                    locked: l.flags.locked,
                    plottable: l.is_plottable,
                    color: l.color,
                    color_name: l.color_name.clone(),
                    book_name: l.book_name.clone(),
                    linetype: if l.line_type.is_empty() {
                        "Continuous".to_string()
                    } else {
                        l.line_type.clone()
                    },
                    lineweight: l.line_weight,
                    transparency: (l.transparency.as_percent() * 100.0).round() as i32,
                    plot_style: if l.plot_style.is_empty() {
                        "Normal".to_string()
                    } else {
                        l.plot_style.clone()
                    },
                    vp_frozen,
                    new_vp_frozen: l.flags.frozen_in_new_viewport,
                    vp_view: None,
                }
            })
            .collect();

        // Re-resolve the selection against the rebuilt rows by name.
        self.selected = anchor_name
            .and_then(|n| self.layers.iter().position(|l| l.name == n));
        self.selected_multi = multi_names
            .iter()
            .filter_map(|n| self.layers.iter().position(|l| l.name == *n))
            .collect();

        self.apply_sort();
    }

    /// Set/flip the sort column from a header click, then re-sort.
    pub fn sort_by(&mut self, col: LayerSortCol) {
        if self.sort_col == Some(col) {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = Some(col);
            self.sort_asc = true;
        }
        self.apply_sort();
    }

    pub fn refresh_sort(&mut self) {
        self.apply_sort();
    }

    /// Reorder `self.layers` by the active sort column, preserving the current
    /// selection by name. No-op in document order (`sort_col == None`).
    fn apply_sort(&mut self) {
        let Some(col) = self.sort_col else {
            return;
        };
        let asc = self.sort_asc;
        let sel_name = self
            .selected
            .and_then(|i| self.layers.get(i))
            .map(|l| l.name.clone());
        // Sort reorders rows, so the multi-selection (stored as indices) must
        // be re-resolved by name afterward or it would point at the wrong rows.
        let multi_names: Vec<String> = self
            .selected_multi
            .iter()
            .filter_map(|&i| self.layers.get(i).map(|l| l.name.clone()))
            .collect();

        use std::cmp::Ordering;
        self.layers.sort_by(|a, b| {
            let ord = match col {
                LayerSortCol::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
                LayerSortCol::On => a.visible.cmp(&b.visible),
                LayerSortCol::Freeze => a.frozen.cmp(&b.frozen),
                LayerSortCol::Lock => a.locked.cmp(&b.locked),
                LayerSortCol::Plot => a.plottable.cmp(&b.plottable),
                LayerSortCol::Color => color_sort_key(a.color).cmp(&color_sort_key(b.color)),
                LayerSortCol::Linetype => {
                    a.linetype.to_lowercase().cmp(&b.linetype.to_lowercase())
                }
                LayerSortCol::Lineweight => a.lineweight.value().cmp(&b.lineweight.value()),
                LayerSortCol::Transparency => a.transparency.cmp(&b.transparency),
                LayerSortCol::PlotStyle => a
                    .plot_style
                    .to_lowercase()
                    .cmp(&b.plot_style.to_lowercase()),
            };
            // Stable tie-break by name so equal keys keep a predictable order.
            let ord = ord.then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
            if asc {
                ord
            } else {
                match ord {
                    Ordering::Less => Ordering::Greater,
                    Ordering::Greater => Ordering::Less,
                    Ordering::Equal => Ordering::Equal,
                }
            }
        });

        if let Some(n) = sel_name {
            self.selected = self.layers.iter().position(|l| l.name == n);
        }
        self.selected_multi = multi_names
            .iter()
            .filter_map(|n| self.layers.iter().position(|l| l.name == *n))
            .collect();
    }

    pub fn sync_linetypes(&mut self, items: Vec<LinetypeItem>) {
        self.linetype_combo = combo_box::State::new(items.clone());
        self.vp_linetype_combo = combo_box::State::new(items.clone());
        self.linetype_items = items;
    }

    /// The drawing's plot style names, for the VP Plot Style picker.
    pub fn sync_plot_styles(&mut self, names: Vec<String>) {
        self.vp_plot_styles = names;
    }

    /// Whether the table shows the layer under All Used Layers: every layer when the
    /// view is off, otherwise only the layers the drawing's entities use.
    pub fn shows_used_layer(&self, name: &str) -> bool {
        !self.used_only || self.used_layers.iter().any(|used| used.eq_ignore_ascii_case(name))
    }

    /// The filter strip: the filter tree beside what the selected filter lets the
    /// engineer change (its name, expression or member layers) and the buttons that
    /// make a new filter.
    fn filter_strip(&self) -> Element<'_, Message> {
        let mut editor = column![row![
            toolbar_btn(
                crate::ui::icons::PLUS,
                t!("Property filter"),
                Message::LayerFilterNew { group: false },
            ),
            toolbar_btn(
                crate::ui::icons::PLUS,
                t!("Group filter"),
                Message::LayerFilterNew { group: true },
            ),
        ]
        .spacing(4)
        .align_y(iced::Center)]
        .spacing(4);
        if let Some(filter) = self.active_filter_view() {
            editor = editor.push(
                row![
                    text_input(t!("Filter name").as_ref(), &self.filter_name_edit)
                        .on_input(Message::LayerFilterNameEdited)
                        .on_submit(Message::LayerFilterRenameCommit)
                        .size(FONT_SZ)
                        .padding([3, 6])
                        .width(Length::Fixed(140.0))
                        .style(table_input_style),
                    toolbar_btn(
                        crate::ui::icons::TRASH,
                        t!("Delete filter"),
                        Message::LayerFilterDelete,
                    ),
                ]
                .spacing(4)
                .align_y(iced::Center),
            );
            match &filter.kind {
                FilterViewKind::Property { expression, expr } => {
                    editor = editor.push(
                        text_input(t!("Expression").as_ref(), expression)
                            .on_input(Message::LayerFilterExpressionEdited)
                            .size(FONT_SZ)
                            .padding([3, 6])
                            .width(Length::Fixed(260.0))
                            .style(table_input_style),
                    );
                    if let Err(reason) = expr {
                        editor = editor
                            .push(text(format!("{}: {reason}", t!("Not supported"))).size(11));
                    }
                }
                FilterViewKind::Group { .. } => {
                    editor = editor.push(
                        row![
                            toolbar_btn(
                                crate::ui::icons::PLUS,
                                t!("Add selected layers"),
                                Message::LayerFilterGroupAdd,
                            ),
                            toolbar_btn(
                                crate::ui::icons::TRASH,
                                t!("Remove selected layers"),
                                Message::LayerFilterGroupRemove,
                            ),
                        ]
                        .spacing(4),
                    );
                }
            }
        }
        container(
            row![self.filter_tree(), editor]
                .spacing(12)
                .align_y(iced::Top),
        )
        .padding([2, 8])
        .into()
    }

    /// The filter tree: All, All Used Layers, and the filters under their parents.
    /// It scrolls when the drawing has more filters than fit.
    fn filter_tree(&self) -> Element<'_, Message> {
        let mut rows = column![].spacing(2);
        for tree_row in self.tree_rows() {
            rows = rows.push(self.tree_row_view(&tree_row));
        }
        container(scrollable(rows).height(Length::Fixed(FILTER_TREE_H)))
            .width(Length::Fixed(FILTER_TREE_W))
            .into()
    }

    fn tree_row_view(&self, tree_row: &LayerTreeRow) -> Element<'_, Message> {
        let (label, active) = match &tree_row.node {
            LayerTreeNode::All => (
                t!("All").into_owned(),
                self.active_filter.is_none() && !self.used_only,
            ),
            LayerTreeNode::AllUsed => (t!("All Used Layers").into_owned(), self.used_only),
            LayerTreeNode::Filter(name) => (
                name.clone(),
                self.active_filter
                    .as_deref()
                    .is_some_and(|active| active.eq_ignore_ascii_case(name)),
            ),
        };
        let expander: Element<'_, Message> = match &tree_row.node {
            LayerTreeNode::Filter(name) if tree_row.expandable => chip(
                if tree_row.expanded { "-" } else { "+" }.to_string(),
                false,
                Message::LayerTreeNodeToggled(name.clone()),
            ),
            _ => iced::widget::Space::new()
                .width(Length::Fixed(FONT_SZ + 16.0))
                .into(),
        };
        row![
            iced::widget::Space::new().width(Length::Fixed(12.0 * tree_row.depth as f32)),
            expander,
            chip(
                label,
                active,
                Message::LayerTreeNodeSelected(tree_row.node.clone()),
            ),
        ]
        .spacing(2)
        .align_y(iced::Center)
        .into()
    }

    /// The filter the table shows, when one is active and still exists.
    pub fn active_filter_view(&self) -> Option<&FilterView> {
        let active = self.active_filter.as_deref()?;
        self.filters
            .iter()
            .find(|filter| filter.name.eq_ignore_ascii_case(active))
    }

    /// Replaces the filter list. An active filter that no longer exists is dropped,
    /// so the table goes back to showing every layer.
    pub fn set_filters(&mut self, filters: Vec<FilterView>) {
        self.filters = filters;
        if self.active_filter_view().is_none() {
            self.active_filter = None;
        }
    }

    /// Shows the node the tree picked. All and All Used Layers clear the filter;
    /// a filter clears All Used Layers, so the two never combine.
    pub fn select_tree_node(&mut self, node: LayerTreeNode) {
        match node {
            LayerTreeNode::All => {
                self.used_only = false;
                self.active_filter = None;
                self.filter_name_edit.clear();
            }
            LayerTreeNode::AllUsed => {
                self.used_only = true;
                self.active_filter = None;
                self.filter_name_edit.clear();
            }
            LayerTreeNode::Filter(name) => {
                self.used_only = false;
                self.filter_name_edit = name.clone();
                self.active_filter = Some(name);
            }
        }
    }

    /// Expands or collapses the nested filters of `name`.
    pub fn toggle_tree_node(&mut self, name: &str) {
        match self
            .collapsed_filters
            .iter()
            .position(|collapsed| collapsed.eq_ignore_ascii_case(name))
        {
            Some(index) => {
                self.collapsed_filters.remove(index);
            }
            None => self.collapsed_filters.push(name.to_string()),
        }
    }

    /// The filter tree, top to bottom: All, All Used Layers, then the filters. A
    /// filter stored as nested under another shows under it, in stored order; a
    /// filter that several filters nest shows under each of them. Collapsed filters
    /// hide their nested filters. The filters themselves are not changed.
    pub fn tree_rows(&self) -> Vec<LayerTreeRow> {
        let mut rows = vec![
            LayerTreeRow {
                node: LayerTreeNode::All,
                depth: 0,
                expandable: false,
                expanded: true,
            },
            LayerTreeRow {
                node: LayerTreeNode::AllUsed,
                depth: 1,
                expandable: false,
                expanded: false,
            },
        ];
        for root in self.tree_roots() {
            self.push_tree_rows(root, 1, &mut Vec::new(), &mut rows);
        }
        rows
    }

    /// The indices of the filters `index` nests, in stored order. A reference to a
    /// filter that no longer exists is skipped.
    fn nested_indices(&self, index: usize) -> Vec<usize> {
        self.filters[index]
            .nested
            .iter()
            .filter_map(|name| {
                self.filters
                    .iter()
                    .position(|filter| filter.name.eq_ignore_ascii_case(name))
            })
            .collect()
    }

    /// The filters the tree starts from: the filters no other filter nests, then
    /// any filter those cannot reach (a cycle of nesting has no top).
    fn tree_roots(&self) -> Vec<usize> {
        let count = self.filters.len();
        let mut nested = vec![false; count];
        for index in 0..count {
            for child in self.nested_indices(index) {
                nested[child] = true;
            }
        }
        let mut roots: Vec<usize> = (0..count).filter(|&index| !nested[index]).collect();
        let mut reached = vec![false; count];
        for &root in &roots {
            self.mark_reached(root, &mut reached);
        }
        for index in 0..count {
            if !reached[index] {
                roots.push(index);
                self.mark_reached(index, &mut reached);
            }
        }
        roots
    }

    fn mark_reached(&self, index: usize, reached: &mut [bool]) {
        if reached[index] {
            return;
        }
        reached[index] = true;
        for child in self.nested_indices(index) {
            self.mark_reached(child, reached);
        }
    }

    fn push_tree_rows(
        &self,
        index: usize,
        depth: usize,
        path: &mut Vec<usize>,
        rows: &mut Vec<LayerTreeRow>,
    ) {
        if path.contains(&index) {
            return;
        }
        let filter = &self.filters[index];
        let children: Vec<usize> = self
            .nested_indices(index)
            .into_iter()
            .filter(|child| !path.contains(child))
            .collect();
        let expanded = !self
            .collapsed_filters
            .iter()
            .any(|collapsed| collapsed.eq_ignore_ascii_case(&filter.name));
        rows.push(LayerTreeRow {
            node: LayerTreeNode::Filter(filter.name.clone()),
            depth,
            expandable: !children.is_empty(),
            expanded,
        });
        if !expanded {
            return;
        }
        path.push(index);
        for child in children {
            self.push_tree_rows(child, depth + 1, path, rows);
        }
        path.pop();
    }

    /// Whether the table shows `layer`: the tree's node first, then the name search
    /// and its Invert flag.
    pub fn shows_layer(&self, layer: &Layer) -> bool {
        if !self.shows_used_layer(&layer.name) || !self.shows_filtered_layer(layer) {
            return false;
        }
        self.filter.is_empty()
            || name_filter_matches(&self.filter, &layer.name) != self.filter_invert
    }

    /// Whether the active filter shows `layer`. Every layer passes when no filter
    /// is active; a filter whose expression cannot be read shows none.
    pub fn shows_filtered_layer(&self, layer: &Layer) -> bool {
        use crate::modules::draw::layers::layer_filter::{matches, LayerFacts};
        let Some(filter) = self.active_filter_view() else {
            return true;
        };
        match &filter.kind {
            FilterViewKind::Group { members } => members
                .iter()
                .any(|member| member.eq_ignore_ascii_case(&layer.name)),
            FilterViewKind::Property { expr: Ok(expr), .. } => {
                let facts = LayerFacts {
                    name: &layer.name,
                    color_index: match layer.color {
                        AcadColor::Index(index) => Some(index),
                        _ => None,
                    },
                    linetype: &layer.linetype,
                    lineweight_mm: layer.lineweight.millimeters(),
                    off: !layer.visible,
                    frozen: layer.frozen,
                    locked: layer.locked,
                    plot: layer.plottable,
                };
                matches(expr, &facts)
            }
            FilterViewKind::Property { expr: Err(_), .. } => false,
        }
    }

    /// Render the layer panel as the full content of its own OS window.
    pub fn view_window(
        &self,
        name_col_w: f32,
        sizing: crate::ui::modal::ModalSizing,
    ) -> Element<'_, Message> {
        self.view_content(name_col_w, sizing)
    }

    fn view_content(
        &self,
        name_col_w: f32,
        sizing: crate::ui::modal::ModalSizing,
    ) -> Element<'_, Message> {
        let has_sel = self.selected.is_some();
        let sel_is_zero = self
            .selected
            .map(|i| self.layers.get(i).map(|l| l.name == "0").unwrap_or(false))
            .unwrap_or(false);
        let can_set_current = self
            .selected
            .and_then(|i| self.layers.get(i))
            .is_some_and(|layer| layer.name != self.current_layer);

        // ── Toolbar ───────────────────────────────────────────────────────
        let toolbar = container(
            row![
                toolbar_btn(crate::ui::icons::PLUS, t!("New"), Message::LayerNew),
                toolbar_btn_cond(
                    crate::ui::icons::TRASH,
                    t!("Delete"),
                    Message::LayerDelete,
                    has_sel && !sel_is_zero,
                ),
                toolbar_btn_cond(
                    crate::ui::icons::CHECK,
                    t!("Set Current"),
                    Message::LayerSetCurrent,
                    can_set_current,
                ),
                iced::widget::Space::new().width(sizing.width),
                // Search box: filters rows by name as the user types (#343).
                text_input(t!("Search…").as_ref(), &self.filter)
                    .on_input(Message::LayerManagerFilterChanged)
                    .size(FONT_SZ)
                    .padding([3, 6])
                    .width(Length::Fixed(180.0))
                    .style(table_input_style),
                checkbox(self.filter_invert)
                    .on_toggle(Message::LayerManagerFilterInvertToggled)
                    .size(14),
                text(t!("Invert filter")).size(11),
            ]
            .spacing(2)
            .align_y(iced::Center),
        )
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(
                theme.palette().background.weak.color
            )),
            ..Default::default()
        })
        .width(sizing.width)
        .padding([4, 8]);

        let filter_strip = self.filter_strip();

        // ── Column header ─────────────────────────────────────────────────
        let sc = self.sort_col;
        let sa = self.sort_asc;
        let mut header_row = row![
            text(t!("Status")).size(10).style(muted_style).width(50),
            sortable_header(t!("Name"), LayerSortCol::Name, Length::Fixed(name_col_w), sc, sa),
            // Draggable divider: adjusts the Name column width (#359).
            iced::widget::mouse_area(
                container(iced::widget::Space::new().width(2).height(14)).style(
                    |theme: &Theme| container::Style {
                        background: Some(Background::Color(
                            theme.palette().background.neutral.color
                        )),
                        ..Default::default()
                    },
                ),
            )
            .on_press(Message::LayerNameColGrab)
            .interaction(iced::mouse::Interaction::ResizingHorizontally),
            sortable_header(t!("On"), LayerSortCol::On, Length::Fixed(COL_ICON), sc, sa),
            sortable_header(t!("Freeze"), LayerSortCol::Freeze, Length::Fixed(COL_ICON), sc, sa),
            sortable_header(t!("Lock"), LayerSortCol::Lock, Length::Fixed(COL_ICON), sc, sa),
            sortable_header(t!("Plot"), LayerSortCol::Plot, Length::Fixed(COL_ICON), sc, sa),
            sortable_header(t!("Color"), LayerSortCol::Color, Length::Fixed(COL_COLOR), sc, sa),
            sortable_header(t!("Linetype"), LayerSortCol::Linetype, Length::Fixed(COL_LT), sc, sa),
            sortable_header(t!("Lineweight"), LayerSortCol::Lineweight, Length::Fixed(COL_LW), sc, sa),
            sortable_header(
                t!("Transparency"),
                LayerSortCol::Transparency,
                Length::Fixed(COL_TRANS),
                sc,
                sa
            ),
            sortable_header(
                t!("Plot Style"),
                LayerSortCol::PlotStyle,
                Length::Fixed(COL_LT),
                sc,
                sa
            ),
        ]
        .spacing(4)
        .width(sizing.width)
        .align_y(iced::Center);

        for vp in &self.vp_cols {
            header_row = header_row.push(
                text(vp.label.as_str())
                    .size(10)
                    .style(muted_style)
                    .width(Length::Fixed(COL_ICON)),
            );
        }
        if !self.vp_cols.is_empty() {
            header_row = header_row.push(
                text(t!("New VP").into_owned())
                    .size(10)
                    .style(muted_style)
                    .width(Length::Fixed(COL_ICON)),
            );
        }
        if self.vp_active.is_some() {
            for (label, width) in [
                ("VP Color", COL_COLOR),
                ("VP Linetype", COL_LT),
                ("VP Lineweight", COL_LW),
                ("VP Transp.", COL_TRANS),
                ("VP Plot Style", COL_LT),
            ] {
                header_row = header_row.push(
                    text(t!(label).into_owned())
                        .size(10)
                        .style(muted_style)
                        .width(Length::Fixed(width)),
                );
            }
        }

        let col_header = container(header_row)
            .style(|theme: &Theme| {
                let palette = theme.palette();
                container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
                }
            })
            .padding([4, 8])
            .width(sizing.width);

        // ── Layer rows ────────────────────────────────────────────────────
        let mut rows_col = column![].spacing(0);
        let ps_editor = PlotStyleEditor {
            named: self.plot_style_named,
            styles: &self.layer_plot_styles,
        };
        for (i, layer) in self.layers.iter().enumerate() {
            if !self.shows_layer(layer) {
                continue;
            }
            // Highlight every selected row; show the editable combos only on the
            // anchor (a single shared combo state can't drive several rows).
            let is_anchor = self.selected == Some(i);
            let is_sel = is_anchor || self.selected_multi.contains(&i);
            let is_current = layer.name == self.current_layer;
            let is_editing = self.editing == Some(i);
            let color_open = self.color_picker_row == Some(i);

            let (ltc, lwc) = if is_anchor {
                (Some(&self.linetype_combo), Some(&self.lw_combo))
            } else {
                (None, None)
            };
            let vp_editors = VpCellEditors {
                color_open: self.vp_color_picker_row == Some(i),
                linetype_combo: is_anchor.then_some(&self.vp_linetype_combo),
                lineweight_combo: is_anchor.then_some(&self.vp_lw_combo),
                plot_styles: &self.vp_plot_styles,
            };

            rows_col = rows_col.push(layer_row(
                i,
                layer,
                is_sel,
                is_current,
                is_editing,
                &self.edit_buf,
                color_open,
                ltc,
                lwc,
                &self.vp_cols,
                vp_editors,
                ps_editor,
                name_col_w,
            ));

        }

        let table = scrollable(rows_col)
            .id(iced::advanced::widget::Id::new(LAYER_TABLE_SCROLL_ID))
            .height(sizing.height.min(240.0));

        // ── Full-window frame ─────────────────────────────────────────────
        let frame = if self.vp_active.is_some() {
            let vp_menu = row![
                text(t!("Viewport overrides").into_owned())
                    .size(11)
                    .style(muted_style),
                iced::widget::pick_list(
                    None::<VpOverrideRemoval>,
                    VpOverrideRemoval::ALL.to_vec(),
                    |scope: &VpOverrideRemoval| scope.to_string(),
                )
                .on_select(|scope| Message::LayerRemoveVpOverrides(scope))
                .placeholder(t!("Remove...").into_owned())
                .text_size(11),
            ]
            .spacing(8)
            .align_y(iced::Center);
            column![toolbar, filter_strip, vp_menu, col_header, table]
        } else {
            column![toolbar, filter_strip, col_header, table]
        };
        container(frame.spacing(0))
            .style(|theme: &Theme| container::Style {
                background: Some(Background::Color(
                    theme.palette().background.base.color
                )),
                ..Default::default()
            })
            .width(sizing.width)
            .height(sizing.height)
            .into()
    }
}

/// The removals the Layer Manager offers for viewport overrides.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VpOverrideRemoval {
    /// The selected layers, in the active viewport.
    SelectedThisViewport,
    /// The selected layers, in every paper viewport.
    SelectedAllViewports,
    /// Every layer, in the active viewport.
    AllThisViewport,
    /// Every layer, in every paper viewport.
    AllAllViewports,
}

impl VpOverrideRemoval {
    pub const ALL: [Self; 4] = [
        Self::SelectedThisViewport,
        Self::SelectedAllViewports,
        Self::AllThisViewport,
        Self::AllAllViewports,
    ];

    /// True when the removal covers every layer rather than the selected ones.
    pub fn every_layer(self) -> bool {
        matches!(self, Self::AllThisViewport | Self::AllAllViewports)
    }

    /// True when the removal covers every paper viewport rather than the active one.
    pub fn every_viewport(self) -> bool {
        matches!(self, Self::SelectedAllViewports | Self::AllAllViewports)
    }
}

impl std::fmt::Display for VpOverrideRemoval {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::SelectedThisViewport => t!("Remove overrides: selected layers, this viewport"),
            Self::SelectedAllViewports => t!("Remove overrides: selected layers, all viewports"),
            Self::AllThisViewport => t!("Remove overrides: all layers, this viewport"),
            Self::AllAllViewports => t!("Remove overrides: all layers, all viewports"),
        };
        f.write_str(text.as_ref())
    }
}

// ── Sorting helpers ─────────────────────────────────────────────────────────

/// Packed RGB key for ordering colours deterministically by hue-ish bytes.
fn color_sort_key(c: AcadColor) -> u32 {
    let c = iced_color_from_acad(&c);
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    (q(c.r) << 16) | (q(c.g) << 8) | q(c.b)
}

/// A clickable column header that sorts the table by `col`. Shows an up/down
/// SVG arrow when it is the active sort column (#133).
fn sortable_header<'a>(
    label: Cow<'static, str>,
    col: LayerSortCol,
    width: Length,
    active: Option<LayerSortCol>,
    asc: bool,
) -> Element<'a, Message> {
    let mut content = row![text(label).size(10).style(muted_style)]
        .spacing(3)
        .align_y(iced::Center);
    if active == Some(col) {
        content = content.push(if asc {
            crate::ui::icons::themed_arrow_up(8.0)
        } else {
            crate::ui::icons::themed_arrow_down(8.0)
        });
    }
    button(content)
        .on_press(Message::LayerSort(col))
        .style(header_button_style)
        .padding(Padding {
            top: 0.0,
            bottom: 0.0,
            left: 2.0,
            right: 2.0,
        })
        .width(width)
        .into()
}

// ── Toolbar buttons ───────────────────────────────────────────────────────

/// A filter-strip button; the filter the table shows is drawn filled.
fn chip<'a>(label: String, active: bool, msg: Message) -> Element<'a, Message> {
    let style = if active {
        iced::widget::button::primary
    } else {
        iced::widget::button::secondary
    };
    iced::widget::button(text(label).size(11))
        .on_press(msg)
        .padding([2, 8])
        .style(style)
        .into()
}

fn toolbar_btn<'a>(icon: &'static [u8], label: Cow<'static, str>, msg: Message) -> Element<'a, Message> {
    button(
        row![
            crate::ui::icons::themed(icon, 12.0),
            text(label).size(11),
        ]
        .spacing(5)
        .align_y(iced::Center),
    )
    .on_press(msg)
        .style(|theme: &Theme, status| {
            let palette = theme.palette();
            let pair = match status {
                button::Status::Hovered | button::Status::Pressed => {
                    palette.background.strong
                }
                _ => palette.background.weak,
            };
            button::Style {
            background: Some(Background::Color(pair.color)),
            border: Border {
                radius: 3.0.into(),
                color: palette.background.neutral.color,
                width: 1.0,
            },
            text_color: pair.text,
            ..Default::default()
            }
        })
        .padding([4, 10])
        .into()
}

fn toolbar_btn_cond<'a>(
    icon: &'static [u8],
    label: Cow<'static, str>,
    msg: Message,
    enabled: bool,
) -> Element<'a, Message> {
    let mut b = button(
        row![
            if enabled {
                crate::ui::icons::themed(icon, 12.0)
            } else {
                crate::ui::icons::themed_disabled(icon, 12.0)
            },
            if enabled {
                text(label).size(11)
            } else {
                text(label).size(11).style(|theme: &Theme| iced::widget::text::Style {
                    color: Some(
                        theme.palette().background.base.text.scale_alpha(0.42)
                    ),
                })
            },
        ]
        .spacing(5)
        .align_y(iced::Center),
    )
    .style(move |theme: &Theme, status| {
        let palette = theme.palette();
        let pair = match status {
            button::Status::Hovered if enabled => palette.background.strong,
            _ => palette.background.weak,
        };
        button::Style {
        background: Some(Background::Color(pair.color)),
        border: Border {
            radius: 3.0.into(),
            color: palette.background.neutral.color,
            width: 1.0,
        },
        text_color: if enabled {
            pair.text
        } else {
            pair.text.scale_alpha(0.42)
        },
        ..Default::default()
        }
    })
    .padding([4, 10]);
    if enabled {
        b = b.on_press(msg);
    }
    b.into()
}

// ── Layer row ─────────────────────────────────────────────────────────────

/// What the VP cells of one Layer Manager row are edited with.
pub struct VpCellEditors<'a> {
    /// This row's VP Color swatch dropdown is open.
    pub color_open: bool,
    /// The VP Linetype picker, on the anchor row only, as the global one is.
    pub linetype_combo: Option<&'a combo_box::State<LinetypeItem>>,
    /// The VP Lineweight picker, on the anchor row only.
    pub lineweight_combo: Option<&'a combo_box::State<LwItem>>,
    /// The drawing's plot style names offered by the VP Plot Style picker.
    pub plot_styles: &'a [String],
}

/// What the Plot Style cell of a Layer Manager row is edited with.
#[derive(Clone, Copy)]
pub struct PlotStyleEditor<'a> {
    /// A named (STB) drawing: the cell is a picker. Otherwise it is read-only text.
    pub named: bool,
    /// The names the picker offers.
    pub styles: &'a [String],
}

#[allow(clippy::too_many_arguments)]
/// Hover popup showing a layer's full name when the cell truncates it.
fn name_tip<'a>(name: &'a str) -> Element<'a, Message> {
    container(text(name).size(FONT_SZ))
        .padding(Padding {
            top: 3.0,
            bottom: 3.0,
            left: 7.0,
            right: 7.0,
        })
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
            background: Some(Background::Color(palette.background.strong.color)),
            border: Border {
                color: palette.background.neutral.color,
                width: 1.0,
                radius: 3.0.into(),
            },
            text_color: Some(palette.background.strong.text),
            ..Default::default()
            }
        })
        .into()
}

fn layer_row<'a>(
    index: usize,
    layer: &'a Layer,
    is_selected: bool,
    is_current: bool,
    is_editing: bool,
    edit_buf: &'a str,
    color_picker_open: bool,
    lt_combo: Option<&'a combo_box::State<LinetypeItem>>,
    lw_combo_state: Option<&'a combo_box::State<LwItem>>,
    vp_cols: &'a [VpCol],
    vp_editors: VpCellEditors<'a>,
    ps_editor: PlotStyleEditor<'a>,
    name_col_w: f32,
) -> Element<'a, Message> {
    // #22: messages carry the layer name (resolved at dispatch time) so a
    // resort between view() and the handler cannot mistarget the row.
    let lname = layer.name.clone();
    let svg_btn = |bytes: &'static [u8], on_press: Message| -> Element<'a, Message> {
        button(crate::ui::icons::semantic(bytes, ICON_SZ))
        .on_press(on_press)
        .style(cell_button_style(is_selected, index))
        .padding(Padding {
            top: COMBO_PAD_V,
            bottom: COMBO_PAD_V,
            left: 4.0,
            right: 4.0,
        })
        .height(Length::Fixed(ROW_H))
        .into()
    };

    let vis_svg = crate::ui::icons::layer_visible(layer.visible);
    let frz_svg = crate::ui::icons::layer_freeze(layer.frozen);
    let lck_svg = crate::ui::icons::layer_lock(layer.locked);
    let plot_icon: Element<'_, Message> = if layer.plottable {
        crate::ui::icons::themed(crate::ui::icons::PRINT, ICON_SZ)
    } else {
        row![
            crate::ui::icons::themed(crate::ui::icons::PRINT, ICON_SZ),
            crate::ui::icons::themed_danger(crate::ui::icons::CLOSE, ICON_SZ * 0.65),
        ]
        .spacing(0)
        .align_y(iced::Center)
        .into()
    };

    let plot_btn: Element<'_, Message> = button(plot_icon)
        .on_press(Message::LayerTogglePlot(lname.clone()))
        .style(cell_button_style(is_selected, index))
        .padding(Padding {
            top: COMBO_PAD_V,
            bottom: COMBO_PAD_V,
            left: 4.0,
            right: 4.0,
        })
        .height(Length::Fixed(ROW_H))
        .into();

    let status_dot: Element<'_, Message> = if is_current {
        crate::ui::icons::themed_success(crate::ui::icons::CHECK, 13.0)
    } else {
        crate::ui::icons::themed_secondary(crate::ui::icons::DOT, 9.0)
    };

    // Name cell
    let name_cell: Element<'_, Message> = if is_editing {
        text_input("", edit_buf)
            .on_input(Message::LayerRenameEdit)
            .on_submit(Message::LayerRenameCommit)
            .size(FONT_SZ)
            .padding(Padding {
                top: COMBO_PAD_V,
                bottom: COMBO_PAD_V,
                left: 4.0,
                right: 4.0,
            })
            .style(table_input_style)
            .width(Length::Fixed(name_col_w))
            .into()
    } else {
        // ~6 px per glyph at the 10 px row font — track the column width.
        let name_budget = ((name_col_w / 6.0) as usize).max(8);
        let name_btn = button(
            text(crate::ui::text_util::elide(&layer.name, name_budget))
                .size(FONT_SZ),
        )
        .on_press(Message::LayerRenameStart(lname.clone()))
        .style(cell_button_style(is_selected, index))
        .padding(Padding {
            top: COMBO_PAD_V,
            bottom: COMBO_PAD_V,
            left: 4.0,
            right: 4.0,
        })
        .height(Length::Fixed(ROW_H))
        .width(Length::Fixed(name_col_w));
        // When the name is truncated, reveal the full text on hover so the
        // user can still read it without widening the column.
        if layer.name.chars().count() > name_budget {
            tooltip(name_btn, name_tip(&layer.name), tooltip::Position::FollowCursor).into()
        } else {
            name_btn.into()
        }
    };

    // Color cell — looks like a combo_box input; click opens swatch dropdown below row.
    // Shared colour selector. Layers carry a concrete colour (no ByLayer /
    // ByBlock); true colours stay RGB instead of being collapsed to ACI 7.
    let color_cell: Element<'_, Message> = container(crate::ui::color_select::color_selector_with_name(
        layer.color,
        layer.color_name.as_deref(),
        color_picker_open,
        crate::ui::color_select::ColorExtras {
            by_layer: false,
            by_block: false,
            ..Default::default()
        },
        Message::LayerColorSet,
        Message::LayerColorPickerToggle(lname.clone()),
        Message::OpenColorWindow(
            crate::app::ColorPickTarget::Layer(lname.clone()),
            layer.color,
        ),
    ))
    .width(Length::Fixed(COL_COLOR))
    .into();

    // Linetype cell — uses LinetypeItem (with ASCII art) same as Properties panel
    let cur_lt_item = LinetypeItem {
        name: layer.linetype.clone(),
        art: String::new(), // art comes from combo state items; just match by name
    };
    let lt_cell: Element<'_, Message> = if let Some(state) = lt_combo {
        crate::ui::wide_menu::wide_menu(
            combo_box(
                state,
                t!("linetype").as_ref(),
                Some(&cur_lt_item),
                |item: LinetypeItem| Message::LayerLinetypeSet(item.name),
            )
            .size(FONT_SZ)
            .padding(Padding {
                top: COMBO_PAD_V,
                bottom: COMBO_PAD_V,
                left: 4.0,
                right: 4.0,
            })
            .width(Length::Fixed(COL_LT))
            .input_style(combo_input_style),
            LINETYPE_MENU_W,
        )
    } else {
        text(layer.linetype.as_str())
            .size(FONT_SZ)
            .style(muted_style)
            .width(Length::Fixed(COL_LT))
            .into()
    };

    // Lineweight cell
    let cur_lw_item = LwItem(layer.lineweight);
    let lw_cell: Element<'_, Message> = if let Some(state) = lw_combo_state {
        combo_box(state, t!("lineweight").as_ref(), Some(&cur_lw_item), |item: LwItem| {
            Message::LayerLineweightSet(item.0)
        })
        .size(FONT_SZ)
        .padding(Padding {
            top: COMBO_PAD_V,
            bottom: COMBO_PAD_V,
            left: 4.0,
            right: 4.0,
        })
        .width(Length::Fixed(COL_LW))
        .input_style(combo_input_style)
        .into()
    } else {
        text(cur_lw_item.to_string())
            .size(FONT_SZ)
            .style(muted_style)
            .width(Length::Fixed(COL_LW))
            .into()
    };

    // Transparency cell
    let trans_str = layer.transparency.to_string();
    let lname_trans = lname.clone();
    let trans_cell = text_input("0", &trans_str)
        .on_input(move |s| Message::LayerTransparencyEdit(lname_trans.clone(), s))
        .size(FONT_SZ)
        .padding(Padding {
            top: COMBO_PAD_V,
            bottom: COMBO_PAD_V,
            left: 4.0,
            right: 4.0,
        })
        .style(|theme: &Theme, status| {
            let mut style = table_input_style(theme, status);
            style.background = iced::Background::Color(Color::TRANSPARENT);
            style
        })
        .width(Length::Fixed(COL_TRANS));

    // The layer's plot style: a picker in a named drawing, greyed text in a
    // color-dependent one, where AutoCAD shows the layer's Color_N name read-only.
    let ps_cell: Element<'_, Message> = if ps_editor.named {
        let lname_ps = lname.clone();
        iced::widget::pick_list(
            Some(layer.plot_style.clone()),
            ps_editor.styles.to_vec(),
            |name: &String| name.clone(),
        )
        .on_select(move |name: String| Message::LayerPlotStyleSet(lname_ps.clone(), name))
        .text_size(FONT_SZ)
        .width(Length::Fixed(COL_LT))
        .into()
    } else {
        text(layer.plot_style.clone())
            .size(FONT_SZ)
            .style(muted_style)
            .width(Length::Fixed(COL_LT))
            .into()
    };

    let mut row_content = row![
        container(status_dot)
            .width(50)
            .align_x(iced::Center)
            .align_y(iced::Center),
        name_cell,
        iced::widget::Space::new().width(2),
        container(svg_btn(vis_svg, Message::LayerToggleVisible(lname.clone())))
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        container(svg_btn(frz_svg, Message::LayerToggleFreeze(lname.clone())))
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        container(svg_btn(lck_svg, Message::LayerToggleLock(lname.clone())))
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        container(plot_btn)
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        color_cell,
        lt_cell,
        lw_cell,
        trans_cell,
        ps_cell,
    ]
    .spacing(4)
    .width(Fill)
    .align_y(iced::Center);

    // Per-viewport freeze columns
    for (vp_idx, _vp_col) in vp_cols.iter().enumerate() {
        let is_vp_frozen = layer.vp_frozen.get(vp_idx).copied().unwrap_or(false);
        let vp_frz_svg = crate::ui::icons::layer_freeze(is_vp_frozen);
        row_content = row_content.push(
            container(svg_btn(
                vp_frz_svg,
                Message::LayerToggleVpFreeze(lname.clone(), vp_idx),
            ))
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        );
    }
    if !vp_cols.is_empty() {
        let new_frz_svg = crate::ui::icons::layer_vp_freeze(layer.new_vp_frozen);
        row_content = row_content.push(
            container(svg_btn(
                new_frz_svg,
                Message::LayerToggleNewVpFreeze(lname.clone()),
            ))
            .width(Length::Fixed(COL_ICON))
            .align_x(iced::Center),
        );
    }
    // The active viewport's overrides, edited with the global columns' pickers.
    // A cell shows the value the viewport uses: its override, or the layer's own
    // value where it has none. Choosing the layer's own value removes the override.
    if let Some(view) = &layer.vp_view {
        let color = view.color.unwrap_or(layer.color);
        let color_name = if view.color.is_some() {
            None
        } else {
            layer.color_name.as_deref()
        };
        let color_cell: Element<'_, Message> = container(crate::ui::color_select::color_selector_with_name(
            color,
            color_name,
            vp_editors.color_open,
            crate::ui::color_select::ColorExtras {
                by_layer: false,
                by_block: false,
                ..Default::default()
            },
            Message::LayerVpColorSet,
            Message::LayerVpColorPickerToggle(lname.clone()),
            Message::OpenColorWindow(
                crate::app::ColorPickTarget::LayerViewport(lname.clone()),
                color,
            ),
        ))
        .width(Length::Fixed(COL_COLOR))
        .into();

        let linetype = view.linetype.clone().unwrap_or_else(|| layer.linetype.clone());
        let vp_lt_cell: Element<'_, Message> = if let Some(state) = vp_editors.linetype_combo {
            let item = LinetypeItem {
                name: linetype,
                art: String::new(),
            };
            crate::ui::wide_menu::wide_menu(
                combo_box(
                    state,
                    t!("linetype").as_ref(),
                    Some(&item),
                    |item: LinetypeItem| Message::LayerVpLinetypeSet(item.name),
                )
                .size(FONT_SZ)
                .padding(Padding {
                    top: COMBO_PAD_V,
                    bottom: COMBO_PAD_V,
                    left: 4.0,
                    right: 4.0,
                })
                .width(Length::Fixed(COL_LT))
                .input_style(combo_input_style),
                LINETYPE_MENU_W,
            )
        } else {
            text(linetype)
                .size(FONT_SZ)
                .style(muted_style)
                .width(Length::Fixed(COL_LT))
                .into()
        };

        let lineweight = view.lineweight.unwrap_or(layer.lineweight);
        let vp_lw_cell: Element<'_, Message> = if let Some(state) = vp_editors.lineweight_combo {
            let item = LwItem(lineweight);
            combo_box(
                state,
                t!("lineweight").as_ref(),
                Some(&item),
                |item: LwItem| Message::LayerVpLineweightSet(item.0),
            )
            .size(FONT_SZ)
            .padding(Padding {
                top: COMBO_PAD_V,
                bottom: COMBO_PAD_V,
                left: 4.0,
                right: 4.0,
            })
            .width(Length::Fixed(COL_LW))
            .input_style(combo_input_style)
            .into()
        } else {
            text(LwItem(lineweight).to_string())
                .size(FONT_SZ)
                .style(muted_style)
                .width(Length::Fixed(COL_LW))
                .into()
        };

        let transparency = view.transparency.unwrap_or(layer.transparency);
        let vp_trans_str = transparency.to_string();
        let lname_vp_trans = lname.clone();
        let vp_trans_cell: Element<'_, Message> = text_input("0", &vp_trans_str)
            .on_input(move |s| Message::LayerVpTransparencyEdit(lname_vp_trans.clone(), s))
            .size(FONT_SZ)
            .padding(Padding {
                top: COMBO_PAD_V,
                bottom: COMBO_PAD_V,
                left: 4.0,
                right: 4.0,
            })
            .style(|theme: &Theme, status| {
                let mut style = table_input_style(theme, status);
                style.background = iced::Background::Color(Color::TRANSPARENT);
                style
            })
            .width(Length::Fixed(COL_TRANS))
            .into();

        let plot_style = view
            .plot_style
            .clone()
            .unwrap_or_else(|| layer.plot_style.clone());
        let lname_vp_ps = lname.clone();
        let vp_ps_cell: Element<'_, Message> = iced::widget::pick_list(
            Some(plot_style),
            vp_editors.plot_styles.to_vec(),
            |name: &String| name.clone(),
        )
        .on_select(move |name: String| Message::LayerVpPlotStyleSet(lname_vp_ps.clone(), name))
        .text_size(FONT_SZ)
        .width(Length::Fixed(COL_LT))
        .into();

        row_content = row_content
            .push(color_cell)
            .push(vp_lt_cell)
            .push(vp_lw_cell)
            .push(vp_trans_cell)
            .push(vp_ps_cell);
    }
    // A layer the viewport overrides is tinted, so the overrides show at a glance.
    let overridden = layer.vp_view.as_ref().is_some_and(|view| view.any());

    mouse_area(
        container(row_content)
            .style(move |theme: &Theme| {
                let palette = theme.palette();
                let pair = if is_selected {
                    palette.primary.weak
                } else if index % 2 == 0 {
                    palette.background.base
                } else {
                    palette.background.weak
                };
                container::Style {
                // Subtle accent tint (the theme's primary at 16 %) on an overridden row.
                background: Some(Background::Color(if overridden && !is_selected {
                    palette.primary.base.color.scale_alpha(0.16)
                } else {
                    pair.color
                })),
                text_color: Some(pair.text),
                ..Default::default()
                }
            })
            .padding(Padding {
                top: 0.0,
                bottom: 0.0,
                left: 8.0,
                right: 8.0,
            })
            .height(Length::Fixed(ROW_H))
            .width(Fill),
    )
    .on_press(Message::LayerSelect(lname))
    .into()
}

// ── Combo style ────────────────────────────────────────────────────────────

fn combo_input_style(
    theme: &Theme,
    status: iced::widget::text_input::Status,
) -> iced::widget::text_input::Style {
    table_input_style(theme, status)
}

// ── Display helpers ───────────────────────────────────────────────────────

pub fn iced_color_from_acad(c: &AcadColor) -> Color {
    match c {
        AcadColor::Index(i) => {
            let (r, g, b) = aci_to_rgb(*i).unwrap_or((200, 200, 200));
            Color::from_rgb(r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0)
        }
        AcadColor::Rgb { r, g, b } => {
            Color::from_rgb(*r as f32 / 255.0, *g as f32 / 255.0, *b as f32 / 255.0)
        }
        _ => Color::WHITE,
    }
}

// ── Column widths ─────────────────────────────────────────────────────────

// Name column width is user-adjustable via the header divider drag (#359);
// the app passes the current width into `view_window`.
const COL_ICON: f32 = 44.0;
const COL_COLOR: f32 = 90.0;
const COL_LT: f32 = 110.0;
const COL_LW: f32 = 90.0;
const COL_TRANS: f32 = 80.0;

/// Whether a layer name passes the search filter, before Invert. A filter with
/// `*` or `?` matches the whole name as a wildcard pattern, the way AutoCAD's
/// layer name filter does; any other filter is a case-insensitive substring,
/// the search box's behaviour since #343. An empty filter matches every name.
pub fn name_filter_matches(filter: &str, name: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let filter = filter.to_lowercase();
    let name = name.to_lowercase();
    if filter.contains('*') || filter.contains('?') {
        let pattern: Vec<char> = filter.chars().collect();
        let text: Vec<char> = name.chars().collect();
        return wildcard_matches(&pattern, &text);
    }
    name.contains(&filter)
}

/// `*` matches any run of characters (including none), `?` exactly one.
fn wildcard_matches(pattern: &[char], text: &[char]) -> bool {
    match pattern.first() {
        None => text.is_empty(),
        Some('*') => {
            (0..=text.len()).any(|skip| wildcard_matches(&pattern[1..], &text[skip..]))
        }
        Some('?') => !text.is_empty() && wildcard_matches(&pattern[1..], &text[1..]),
        Some(&c) => text.first() == Some(&c) && wildcard_matches(&pattern[1..], &text[1..]),
    }
}

#[cfg(test)]
mod name_filter_tests {
    use super::name_filter_matches;

    #[test]
    fn an_empty_filter_matches_every_layer() {
        assert!(name_filter_matches("", "WALL-1"));
    }

    #[test]
    fn plain_text_is_a_case_insensitive_substring_as_the_search_box_always_was() {
        assert!(name_filter_matches("wall", "EXT-WALL"));
        assert!(!name_filter_matches("wall", "DOOR"));
    }

    #[test]
    fn star_and_question_mark_match_the_whole_name_as_a_pattern() {
        assert!(name_filter_matches("WALL*", "wall-ext"));
        assert!(!name_filter_matches("WALL*", "EXT-WALL"));
        assert!(name_filter_matches("*WALL*", "EXT-WALL"));
        assert!(name_filter_matches("A?C", "ABC"));
        assert!(!name_filter_matches("A?C", "AC"));
        assert!(name_filter_matches("*", ""));
    }
}
