// TABLE command — create a styled empty table.
//
// Title/header rows come from the selected table style and are not counted as
// data rows. The command remembers its previous settings and supports either a
// fixed insertion point or a two-corner sizing window.

use codec::entities::table::{CellStyle, CellStylePropertyFlags};
use codec::entities::TableBuilder;
use codec::types::Vector3;
use codec::EntityType;
use glam::DVec3;
use std::sync::{Mutex, OnceLock};

use crate::command::{CadCommand, CmdResult, InputKind, WorkingPlane};
use crate::entities::table::MAX_TABLE_CELLS;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;
use crate::t;

pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../assets/icons/table_home.svg"));

pub fn tool() -> ToolDef {
    ToolDef {
        id: "TABLE",
        label: "Table",
        icon: ICON,
        event: ModuleEvent::Command("TABLE".to_string()),
    }
}

const DEFAULT_COLS: usize = 3;
const DEFAULT_DATA_ROWS: usize = 4;
const DEFAULT_COL_WIDTH: f64 = 2.0;
const DEFAULT_ROW_HEIGHT: f64 = 0.5;

#[derive(Clone, Copy)]
enum InsertionMode {
    Point,
    Window,
}

#[derive(Clone, Copy)]
struct TableDefaults {
    columns: usize,
    data_rows: usize,
    column_width: f64,
    row_height: f64,
    insertion_mode: InsertionMode,
}

impl Default for TableDefaults {
    fn default() -> Self {
        Self {
            columns: DEFAULT_COLS,
            data_rows: DEFAULT_DATA_ROWS,
            column_width: DEFAULT_COL_WIDTH,
            row_height: DEFAULT_ROW_HEIGHT,
            insertion_mode: InsertionMode::Point,
        }
    }
}

fn saved_defaults() -> &'static Mutex<TableDefaults> {
    static DEFAULTS: OnceLock<Mutex<TableDefaults>> = OnceLock::new();
    DEFAULTS.get_or_init(|| Mutex::new(TableDefaults::default()))
}

#[derive(Clone, Copy)]
enum Step {
    Columns,
    DataRows { columns: usize },
    ColumnWidth { columns: usize, data_rows: usize },
    RowHeight {
        columns: usize,
        data_rows: usize,
        column_width: f64,
    },
    InsertionMode {
        columns: usize,
        data_rows: usize,
        column_width: f64,
        row_height: f64,
    },
    Insertion {
        columns: usize,
        data_rows: usize,
        column_width: f64,
        row_height: f64,
    },
    WindowFirst { columns: usize, data_rows: usize },
    WindowSecond {
        columns: usize,
        data_rows: usize,
        first: DVec3,
    },
}

pub struct TableCommand {
    step: Step,
    style_handle: Option<codec::Handle>,
    suggested_column_width: f64,
    suggested_row_height: f64,
    preview_scale: f64,
    title_row: bool,
    header_row: bool,
    row_style_overrides: Option<[CellStyle; 3]>,
    preview_enabled: bool,
    plane: WorkingPlane,
}

fn cell_style_from_row(style: &codec::objects::RowCellStyle) -> CellStyle {
    let mut result = CellStyle::new();
    result.property_flags = CellStylePropertyFlags::DATA_TYPE
        | CellStylePropertyFlags::DATA_FORMAT
        | CellStylePropertyFlags::ALIGNMENT
        | CellStylePropertyFlags::CONTENT_COLOR
        | CellStylePropertyFlags::TEXT_STYLE
        | CellStylePropertyFlags::TEXT_HEIGHT
        | CellStylePropertyFlags::BACKGROUND_COLOR;
    result.content_color = style.text_color;
    result.text_style_handle = style.text_style_handle;
    result.text_style_name = style.text_style_name.clone();
    result.text_height = style.text_height;
    result.alignment = style.alignment as i32;
    result.background_color = style.fill_color;
    result.fill_enabled = style.fill_enabled;
    result.value_data_type = style.data_type;
    result.value_unit_type = style.unit_type;
    result.value_format = style.format_string.clone();
    result
}

fn selected_row_style(
    table_style: &codec::objects::TableStyle,
    name: &str,
) -> CellStyle {
    let style = if name.eq_ignore_ascii_case("Title") {
        &table_style.title_row_style
    } else if name.eq_ignore_ascii_case("Header") {
        &table_style.header_row_style
    } else {
        &table_style.data_row_style
    };
    cell_style_from_row(style)
}

impl TableCommand {
    pub fn new() -> Self {
        Self {
            step: Step::Columns,
            style_handle: None,
            suggested_column_width: DEFAULT_COL_WIDTH,
            suggested_row_height: DEFAULT_ROW_HEIGHT,
            preview_scale: 1.0,
            title_row: true,
            header_row: true,
            row_style_overrides: None,
            preview_enabled: true,
            plane: WorkingPlane::default(),
        }
    }

    pub fn with_style(
        style_handle: codec::Handle,
        style: &codec::objects::TableStyle,
        annotation_multiplier: f64,
    ) -> Self {
        let text_height = style
            .data_row_style
            .text_height
            .max(style.header_row_style.text_height)
            .max(style.title_row_style.text_height)
            .max(1.0e-6);
        Self {
            step: Step::Columns,
            style_handle: Some(style_handle),
            suggested_column_width: text_height * 8.0 + style.horizontal_margin * 2.0,
            suggested_row_height: text_height * 1.5 + style.vertical_margin * 2.0,
            preview_scale: if style.annotative {
                annotation_multiplier
            } else {
                1.0
            },
            title_row: !style.title_suppressed,
            header_row: !style.header_suppressed,
            row_style_overrides: None,
            preview_enabled: true,
            plane: WorkingPlane::default(),
        }
    }

    /// Build the insertion command from the values accepted by the Insert
    /// Table dialog. The dialog owns validation, so the command starts at the
    /// point/window placement step instead of asking for the same values again.
    pub fn configured(
        style: Option<(codec::Handle, &codec::objects::TableStyle)>,
        annotation_multiplier: f64,
        columns: usize,
        data_rows: usize,
        column_width: f64,
        row_height: f64,
        use_window: bool,
        preview_enabled: bool,
        row_style_names: [&str; 3],
    ) -> Self {
        let mut command = style.map_or_else(Self::new, |(handle, style)| {
            Self::with_style(handle, style, annotation_multiplier)
        });
        let insertion_mode = if use_window {
            InsertionMode::Window
        } else {
            InsertionMode::Point
        };
        if let Ok(mut saved) = saved_defaults().lock() {
            *saved = TableDefaults {
                columns,
                data_rows,
                column_width,
                row_height,
                insertion_mode,
            };
        }
        command.step = if use_window {
            Step::WindowFirst { columns, data_rows }
        } else {
            Step::Insertion {
                columns,
                data_rows,
                column_width,
                row_height,
            }
        };
        command.preview_enabled = preview_enabled;
        command.row_style_overrides = style.map(|(_, table_style)| {
            row_style_names.map(|name| selected_row_style(table_style, name))
        });
        command
    }

    fn defaults(&self) -> TableDefaults {
        let mut defaults = saved_defaults().lock().map(|value| *value).unwrap_or_default();
        if (defaults.column_width - DEFAULT_COL_WIDTH).abs() < 1.0e-9 {
            defaults.column_width = self.suggested_column_width;
        }
        if (defaults.row_height - DEFAULT_ROW_HEIGHT).abs() < 1.0e-9 {
            defaults.row_height = self.suggested_row_height;
        }
        defaults
    }

    fn total_rows(&self, data_rows: usize) -> usize {
        data_rows + usize::from(self.title_row) + usize::from(self.header_row)
    }

    fn build_table(
        &self,
        point: DVec3,
        rows: usize,
        columns: usize,
        column_width: f64,
        row_height: f64,
    ) -> EntityType {
        let point = self.plane.to_local(point);
        let mut table = TableBuilder::new(rows, columns)
            .at(Vector3::new(point.x, point.y, point.z))
            .row_height(row_height)
            .column_width(column_width)
            .build();
        table.table_style_handle = self.style_handle;
        if let Some(styles) = &self.row_style_overrides {
            for (row_index, row) in table.rows.iter_mut().enumerate() {
                row.style = Some(styles[row_index.min(2)].clone());
            }
        }
        self.plane.place_entity(EntityType::Table(Box::new(table)))
    }

    fn preview_grid(
        &self,
        point: DVec3,
        rows: usize,
        columns: usize,
        column_width: f64,
        row_height: f64,
        scale: f64,
    ) -> WireModel {
        let point = self.plane.to_local(point);
        let width = columns as f64 * column_width * scale;
        let height = rows as f64 * row_height * scale;
        let mut points = Vec::with_capacity((rows + columns + 2) * 2);
        for column in 0..=columns {
            let x = column as f64 * column_width * scale;
            points.push(self.plane.to_world(point + DVec3::X * x).to_array());
            points.push(
                self.plane
                    .to_world(point + DVec3::new(x, -height, 0.0))
                    .to_array(),
            );
        }
        for row in 0..=rows {
            let y = -(row as f64 * row_height * scale);
            points.push(self.plane.to_world(point + DVec3::Y * y).to_array());
            points.push(
                self.plane
                    .to_world(point + DVec3::new(width, y, 0.0))
                    .to_array(),
            );
        }
        WireModel::solid_f64("table_preview".into(), points, WireModel::PREVIEW, false)
    }
}

impl CadCommand for TableCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "TABLE"
    }

    fn prompt(&self) -> String {
        let defaults = self.defaults();
        match &self.step {
            Step::Columns => t!(
                "TABLE  Enter number of columns [%{cols}]:",
                cols = defaults.columns
            )
            .into_owned(),
            Step::DataRows { columns } => t!(
                "TABLE  Enter number of data rows [%{rows}]  (%{cols} cols):",
                rows = defaults.data_rows,
                cols = columns
            )
            .into_owned(),
            Step::ColumnWidth { .. } => t!(
                "TABLE  Enter column width [%{width}]:",
                width = format!("{:.4}", defaults.column_width)
            )
            .into_owned(),
            Step::RowHeight { .. } => t!(
                "TABLE  Enter row height [%{height}]:",
                height = format!("{:.4}", defaults.row_height)
            )
            .into_owned(),
            Step::InsertionMode { .. } => t!(
                "TABLE  Insertion behavior [Point/Window] <%{mode}>:",
                mode = match defaults.insertion_mode {
                    InsertionMode::Point => t!("Point"),
                    InsertionMode::Window => t!("Window"),
                }
            )
            .into_owned(),
            Step::Insertion { columns, data_rows, .. } => t!(
                "TABLE  Specify insertion point  [%{cols}×%{rows}]:",
                cols = columns,
                rows = self.total_rows(*data_rows)
            )
            .into_owned(),
            Step::WindowFirst { .. } => {
                t!("%{n}  Specify first corner:", n = "TABLE").into_owned()
            }
            Step::WindowSecond { .. } => {
                t!("%{n}  Specify opposite corner:", n = "TABLE").into_owned()
            }
        }
    }

    fn input_kind(&self) -> InputKind {
        if matches!(
            self.step,
            Step::Columns
                | Step::DataRows { .. }
                | Step::ColumnWidth { .. }
                | Step::RowHeight { .. }
                | Step::InsertionMode { .. }
        ) {
            InputKind::SingleToken
        } else {
            InputKind::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let input = text.trim();
        let defaults = self.defaults();
        match self.step {
            Step::Columns => {
                let columns = if input.is_empty() {
                    defaults.columns
                } else {
                    match input.parse::<usize>() {
                        Ok(value) if value > 0 => value,
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::tf!("TABLE: \"{input}\" is not a whole number of columns greater than zero.", input = input)
                                    .into_owned(),
                            ))
                        }
                    }
                };
                self.step = Step::DataRows { columns };
            }
            Step::DataRows { columns } => {
                let data_rows = if input.is_empty() {
                    defaults.data_rows
                } else {
                    match input.parse::<usize>() {
                        Ok(value) if value > 0 => value,
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::tf!("TABLE: \"{input}\" is not a whole number of data rows greater than zero.", input = input)
                                    .into_owned(),
                            ))
                        }
                    }
                };
                // The grid must fit the cell limit a table can be edited within. The
                // checked arithmetic refuses a count too large to add or multiply too.
                let title_and_header = usize::from(self.title_row) + usize::from(self.header_row);
                let fits = data_rows
                    .checked_add(title_and_header)
                    .and_then(|rows| rows.checked_mul(columns))
                    .is_some_and(|cells| cells <= MAX_TABLE_CELLS);
                if !fits {
                    return Some(CmdResult::ReportError(
                        crate::tf!(
                            "TABLE: {data_rows} data rows by {columns} columns is larger than the {limit}-cell limit.",
                            limit = MAX_TABLE_CELLS, data_rows = data_rows, columns = columns
                        )
                        .into_owned(),
                    ));
                }
                self.step = Step::ColumnWidth { columns, data_rows };
            }
            Step::ColumnWidth { columns, data_rows } => {
                let column_width = if input.is_empty() {
                    defaults.column_width
                } else {
                    match crate::entities::common::parse_typed_length(input) {
                        Some(value) if value > 0.0 => value,
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::tf!("TABLE: \"{input}\" is not a column width greater than zero.", input = input)
                                    .into_owned(),
                            ))
                        }
                    }
                };
                self.step = Step::RowHeight {
                    columns,
                    data_rows,
                    column_width,
                };
            }
            Step::RowHeight { columns, data_rows, column_width } => {
                let row_height = if input.is_empty() {
                    defaults.row_height
                } else {
                    match crate::entities::common::parse_typed_length(input) {
                        Some(value) if value > 0.0 => value,
                        _ => {
                            return Some(CmdResult::ReportError(
                                crate::tf!(
                                    "TABLE: \"{input}\" is not a row height greater than zero.",
                                    input = input
                                )
                                .into_owned(),
                            ))
                        }
                    }
                };
                self.step = Step::InsertionMode {
                    columns,
                    data_rows,
                    column_width,
                    row_height,
                };
            }
            Step::InsertionMode { columns, data_rows, column_width, row_height } => {
                let mode = if input.is_empty() {
                    defaults.insertion_mode
                } else if "POINT".starts_with(&input.to_ascii_uppercase()) {
                    InsertionMode::Point
                } else if "WINDOW".starts_with(&input.to_ascii_uppercase()) {
                    InsertionMode::Window
                } else {
                    return None;
                };
                if let Ok(mut saved) = saved_defaults().lock() {
                    *saved = TableDefaults {
                        columns,
                        data_rows,
                        column_width,
                        row_height,
                        insertion_mode: mode,
                    };
                }
                self.step = match mode {
                    InsertionMode::Point => Step::Insertion {
                        columns,
                        data_rows,
                        column_width,
                        row_height,
                    },
                    InsertionMode::Window => Step::WindowFirst { columns, data_rows },
                };
            }
            Step::Insertion { .. } | Step::WindowFirst { .. } | Step::WindowSecond { .. } => {
                return None;
            }
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_enter(&mut self) -> CmdResult {
        self.on_text_input("")
            .map_or(CmdResult::Cancel, |_| CmdResult::NeedPoint)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        match self.step {
            Step::Insertion {
                columns,
                data_rows,
                column_width,
                row_height,
            } => CmdResult::CommitAndExit(self.build_table(
                point,
                self.total_rows(data_rows),
                columns,
                column_width,
                row_height,
            )),
            Step::WindowFirst { columns, data_rows } => {
                self.step = Step::WindowSecond {
                    columns,
                    data_rows,
                    first: point,
                };
                CmdResult::NeedPoint
            }
            Step::WindowSecond { columns, data_rows, first } => {
                let first = self.plane.to_local(first);
                let second = self.plane.to_local(point);
                let rows = self.total_rows(data_rows);
                let width = (second.x - first.x).abs().max(1.0e-6);
                let height = (second.y - first.y).abs().max(1.0e-6);
                let top_left = DVec3::new(first.x.min(second.x), first.y.max(second.y), first.z);
                CmdResult::CommitAndExit(self.build_table(
                    self.plane.to_world(top_left),
                    rows,
                    columns,
                    width / columns as f64,
                    height / rows as f64,
                ))
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_mouse_move(&mut self, point: DVec3) -> Option<WireModel> {
        if !self.preview_enabled {
            return None;
        }
        match self.step {
            Step::Insertion {
                columns,
                data_rows,
                column_width,
                row_height,
            } => Some(self.preview_grid(
                point,
                self.total_rows(data_rows),
                columns,
                column_width,
                row_height,
                self.preview_scale,
            )),
            Step::WindowSecond { columns, data_rows, first } => {
                let first = self.plane.to_local(first);
                let second = self.plane.to_local(point);
                let rows = self.total_rows(data_rows);
                let width = (second.x - first.x).abs().max(1.0e-6);
                let height = (second.y - first.y).abs().max(1.0e-6);
                let top_left = DVec3::new(first.x.min(second.x), first.y.max(second.y), first.z);
                Some(self.preview_grid(
                    self.plane.to_world(top_left),
                    rows,
                    columns,
                    width / columns as f64,
                    height / rows as f64,
                    1.0,
                ))
            }
            _ => None,
        }
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["TABLE"] });

/// A table cell resolved from a pick: grid coordinates plus whether its
/// content is locked against editing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct TableCellHit {
    pub row: usize,
    pub column: usize,
    pub locked: bool,
}

/// Outcome of launching the table cell editor for a pick (double-click or
/// TABLEDIT). Distinguishes "cell found but locked" — the caller should
/// stop, the indicator is armed — from "nothing to edit" — the caller may
/// fall through to other handlers or re-prompt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TableCellEditStart {
    /// Cell editor launched.
    Started,
    /// Cell resolved but content-locked/read-only: indicator armed, no
    /// editor.
    LockedCell,
    /// Not a table, or the pick missed the grid.
    NoCell,
}

impl TableCellHit {
    /// Flat cell index, matching the Properties palette ordering.
    pub fn index(&self, table: &codec::entities::Table) -> usize {
        self.row * table.column_count() + self.column
    }
}

/// Resolve the table cell under `click_world`. Shared by the double-click
/// shortcut and the TABLEDIT command so both agree on grid coordinates,
/// flow direction and locked-cell detection. `table_style` is the style
/// object the table references, when the caller has the document at hand;
/// the table's embedded base style covers the common fallbacks.
pub(crate) fn table_cell_at(
    table: &codec::entities::Table,
    table_style: Option<&codec::objects::TableStyle>,
    click_world: DVec3,
) -> Option<TableCellHit> {
    let horizontal = glam::DVec3::new(
        table.horizontal_direction.x,
        table.horizontal_direction.y,
        table.horizontal_direction.z,
    )
    .normalize_or(glam::DVec3::X);
    let normal = glam::DVec3::new(table.normal.x, table.normal.y, table.normal.z)
        .normalize_or(glam::DVec3::Z);
    let mut down = horizontal.cross(normal).normalize_or(glam::DVec3::NEG_Y);
    if crate::entities::table::resolved_flow_up(table, table_style) {
        down = -down;
    }
    let origin = glam::DVec3::new(
        table.insertion_point.x,
        table.insertion_point.y,
        table.insertion_point.z,
    );
    let relative = click_world - origin;
    let x = relative.dot(horizontal);
    let y = relative.dot(down);
    if x < 0.0 || y < 0.0 {
        return None;
    }
    let column = table
        .columns
        .iter()
        .scan(0.0, |offset, column| {
            *offset += column.width;
            Some(*offset)
        })
        .position(|end| x <= end)?;
    let row = table
        .rows
        .iter()
        .scan(0.0, |offset, row| {
            *offset += row.height;
            Some(*offset)
        })
        .position(|end| y <= end)?;
    Some(TableCellHit {
        row,
        column,
        locked: cell_locked(table, row, column),
    })
}

/// True when the cell's content may not be edited (locked or read-only).
pub(crate) fn cell_locked(table: &codec::entities::Table, row: usize, column: usize) -> bool {
    use codec::entities::table::CellStateFlags;
    table.cell(row, column).is_some_and(|cell| {
        cell.state
            .intersects(CellStateFlags::CONTENT_LOCKED | CellStateFlags::CONTENT_READ_ONLY)
    })
}

pub(crate) fn table_cell_center(
    table: &codec::entities::Table,
    style: Option<&codec::objects::TableStyle>,
    row: usize,
    column: usize,
) -> Option<DVec3> {
    let x = table
        .columns
        .iter()
        .take(column)
        .map(|column| column.width)
        .sum::<f64>()
        + table.columns.get(column)?.width / 2.0;
    let y = table
        .rows
        .iter()
        .take(row)
        .map(|row| row.height)
        .sum::<f64>()
        + table.rows.get(row)?.height / 2.0;
    let horizontal = DVec3::new(
        table.horizontal_direction.x,
        table.horizontal_direction.y,
        table.horizontal_direction.z,
    )
    .normalize_or(DVec3::X);
    let normal = DVec3::new(table.normal.x, table.normal.y, table.normal.z).normalize_or(DVec3::Z);
    let mut down = horizontal.cross(normal).normalize_or(DVec3::NEG_Y);
    if crate::entities::table::resolved_flow_up(table, style) {
        down = -down;
    }
    let center = DVec3::new(
        table.insertion_point.x,
        table.insertion_point.y,
        table.insertion_point.z,
    ) + horizontal * x
        + down * y;
    center.is_finite().then_some(center)
}

/// TABLEDIT — edit a table cell's text by picking it. The pick only
/// collects (table, point); the host resolves the cell and launches
/// `TableCellEditCommand`, so the command-first flow and the double-click
/// shortcut share one resolver and one editor setup.
pub struct TableditCommand;

impl TableditCommand {
    pub fn new() -> Self {
        Self
    }
}

impl Default for TableditCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl CadCommand for TableditCommand {
    fn name(&self) -> &'static str {
        "TABLEDIT"
    }

    fn prompt(&self) -> String {
        t!("TABLEDIT  Select a table cell:").into_owned()
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        CmdResult::EditTableCell {
            handle: codec::Handle::NULL,
            point,
        }
    }

    // A bare Enter at the pick prompt ends the command (AutoCAD leaves the
    // select-until-valid loop on Enter).
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["TABLEDIT"]
});

pub struct TableCellEditCommand {
    handle: codec::Handle,
    table: codec::entities::Table,
    row: usize,
    column: usize,
}

impl TableCellEditCommand {
    pub fn new(
        handle: codec::Handle,
        table: &codec::entities::Table,
        row: usize,
        column: usize,
    ) -> Self {
        Self {
            handle,
            table: table.clone(),
            row,
            column,
        }
    }
}

impl CadCommand for TableCellEditCommand {
    fn name(&self) -> &'static str {
        "TABLE CELL"
    }

    fn prompt(&self) -> String {
        let current = self
            .table
            .cell_text(self.row, self.column)
            .unwrap_or("")
            .replace("\\P", "/n");
        t!(
            "TABLE CELL  Enter text for [%{row},%{column}] <%{current}>:",
            row = self.row,
            column = self.column,
            current = current
        )
        .into_owned()
    }

    // Cell content is free-form prose ("Foo Bar"): Space must type a
    // literal space instead of submitting, Enter finishes, and
    // /n or \n inserts a line break.
    fn input_kind(&self) -> InputKind {
        InputKind::FreeText
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        use codec::entities::table::CellStateFlags;
        let cell = self.table.cell_mut(self.row, self.column)?;
        if cell
            .state
            .intersects(CellStateFlags::CONTENT_LOCKED | CellStateFlags::CONTENT_READ_ONLY)
        {
            return Some(CmdResult::Cancel);
        }
        // `/n` and `\n` typed in a cell are line breaks, as a line feed is; the rest of
        // the text is escaped, so a backslash or a brace shows as typed.
        let lines = text.replace("/n", "\n").replace("\\n", "\n");
        cell.set_text(&codec::entities::table::cell_mtext_from_plain(&lines));
        self.table.block_record_handle = None;
        Some(CmdResult::ReplaceMany(
            vec![(self.handle, vec![EntityType::Table(Box::new(self.table.clone()))])],
            Vec::new(),
        ))
    }

    // Bare Enter (empty buffer) ends the edit *without* writing — the
    // host routes an empty submit here instead of on_text_input(""), so
    // pressing Enter on an untouched cell keeps its current content.
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

#[cfg(test)]
mod cell_text_tests {
    use super::*;
    use codec::types::Vector3;

    // Text typed into a cell reads back as the characters typed: a backslash or a
    // brace is not read as an MText code (A1-018).
    #[test]
    fn typed_cell_text_reads_back_as_the_typed_characters() {
        let table = codec::entities::Table::new(Vector3::new(0.0, 0.0, 0.0), 1, 1);
        let mut cmd = TableCellEditCommand::new(codec::Handle::default(), &table, 0, 0);
        let _ = cmd.on_text_input(r"C:\dir {x}");
        let stored = cmd.table.cell_text(0, 0).expect("the cell has text").to_string();
        let plain = codec::entities::mtext_format::parse_mtext(&stored, true).to_plain_text();
        assert_eq!(plain, r"C:\dir {x}", "stored {stored:?}");
    }
}

#[cfg(test)]
mod table_input_tests {
    use super::*;

    #[test]
    fn survey_point_and_window_grids_match_committed_corner() {
        // Two columns of width 1, two data rows plus title and header of
        // height 1: width 2, height 4. The offsets list every grid vertex.
        let offsets = [
            [0.0, 0.0, 0.0],
            [0.0, -4.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, -4.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, -4.0, 0.0],
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [0.0, -1.0, 0.0],
            [2.0, -1.0, 0.0],
            [0.0, -2.0, 0.0],
            [2.0, -2.0, 0.0],
            [0.0, -3.0, 0.0],
            [2.0, -3.0, 0.0],
            [0.0, -4.0, 0.0],
            [2.0, -4.0, 0.0],
        ];
        // .6875 = 11/16 and .125 = 1/8 are near the specified survey point.
        let corner = DVec3::new(512345.6875, 3456789.125, 0.0);
        for window in [false, true] {
            let mut command = TableCommand::new();
            for text in ["2", "2", "1", "1", if window { "Window" } else { "Point" }] {
                assert!(matches!(
                    command.on_text_input(text),
                    Some(CmdResult::NeedPoint)
                ));
            }
            let cursor = if window {
                assert!(matches!(command.on_point(corner), CmdResult::NeedPoint));
                corner + DVec3::new(2.0, -4.0, 0.0)
            } else {
                corner
            };
            let preview = command.on_mouse_move(cursor).expect("table placement grid");
            let CmdResult::CommitAndExit(EntityType::Table(table)) = command.on_point(cursor)
            else {
                panic!("table must commit");
            };
            assert_eq!(preview.points.len(), offsets.len());
            assert_eq!(preview.points_low.len(), offsets.len());
            let insertion = table.insertion_point;
            for ((high, low), offset) in preview.points.iter().zip(&preview.points_low).zip(offsets)
            {
                let shown =
                    DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from));
                assert!(shown.abs_diff_eq(corner + DVec3::from_array(offset), 1e-6));
                if offset == [0.0; 3] {
                    assert!(
                        shown.abs_diff_eq(DVec3::new(insertion.x, insertion.y, insertion.z), 1e-9)
                    );
                }
            }
        }
    }

    /// Counts are whole numbers above zero and sizes are lengths above zero.
    /// A refused value names itself and keeps the step it was typed at.
    /// A table larger than the cell limit is refused at the data-rows prompt, which
    /// keeps waiting. A count too large to add or multiply is refused the same way.
    #[test]
    fn a_table_past_the_cell_limit_is_refused_at_the_data_rows_prompt() {
        let mut cmd = TableCommand::new();
        assert!(matches!(cmd.on_text_input("100000"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("100000") else {
            panic!("100000 data rows by 100000 columns must be refused");
        };
        assert!(message.contains("100000"), "{message}");
        assert!(matches!(cmd.step, Step::DataRows { columns: 100000 }));

        let mut cmd = TableCommand::new();
        let huge = usize::MAX.to_string();
        assert!(matches!(cmd.on_text_input(&huge), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("2"), Some(CmdResult::ReportError(_))));
        assert!(matches!(cmd.step, Step::DataRows { .. }));
    }

    /// Counts are whole numbers above zero and sizes are lengths above zero.
    /// A refused value names itself and keeps the step it was typed at.
    #[test]
    fn typed_counts_and_sizes_are_refused_with_their_value_named() {
        let mut cmd = TableCommand::new();
        for text in ["0", "abc", "-2", "2.5"] {
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(text) else {
                panic!("{text} must be refused with a message");
            };
            assert!(message.contains(text), "{text}: {message}");
            assert!(matches!(cmd.step, Step::Columns));
        }
        assert!(matches!(cmd.on_text_input("3"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.step, Step::DataRows { columns: 3 }));
        assert!(matches!(cmd.on_text_input("2"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.step, Step::ColumnWidth { columns: 3, data_rows: 2 }));
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("0") else {
            panic!("a zero column width must be refused");
        };
        assert!(message.contains('0'), "{message}");
        assert!(matches!(cmd.on_text_input("1'-0\""), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            cmd.step,
            Step::RowHeight { columns: 3, data_rows: 2, column_width } if (column_width - 12.0).abs() < 1e-12
        ));
    }
}

#[cfg(test)]
mod tabledit_tests {
    //! `table_cell_at` is the one resolver shared by the double-click
    //! shortcut and the TABLEDIT pick, so its grid math is pinned here.
    //! `Table::new` seeds 2.5-unit columns and 0.25-unit rows with the
    //! default orientation (horizontal +X, flow down).
    use super::{table_cell_at, TableCellEditCommand, TableCellHit, TableditCommand};
    use crate::command::{CadCommand, CmdResult};
    use codec::entities::Table;
    use codec::entities::table::CellStateFlags;
    use codec::types::Vector3;
    use glam::DVec3;

    fn table_2x2() -> Table {
        Table::new(Vector3::new(0.0, 0.0, 0.0), 2, 2)
    }

    #[test]
    fn resolves_row_and_column_from_point() {
        let table = table_2x2();
        // Centers of the four cells.
        assert_eq!(
            table_cell_at(&table, None, DVec3::new(1.25, -0.125, 0.0)),
            Some(TableCellHit {
                row: 0,
                column: 0,
                locked: false
            })
        );
        assert_eq!(
            table_cell_at(&table, None, DVec3::new(3.75, -0.125, 0.0)),
            Some(TableCellHit {
                row: 0,
                column: 1,
                locked: false
            })
        );
        assert_eq!(
            table_cell_at(&table, None, DVec3::new(1.25, -0.375, 0.0)),
            Some(TableCellHit {
                row: 1,
                column: 0,
                locked: false
            })
        );
    }

    #[test]
    fn misses_outside_the_grid() {
        let table = table_2x2();
        // Before the insertion point, beyond the last column/row, and a
        // point in the plane's empty space all miss.
        assert_eq!(
            table_cell_at(&table, None, DVec3::new(-0.1, -0.1, 0.0)),
            None
        );
        assert_eq!(table_cell_at(&table, None, DVec3::new(6.0, -0.1, 0.0)), None);
        assert_eq!(table_cell_at(&table, None, DVec3::new(1.0, -9.0, 0.0)), None);
        assert_eq!(table_cell_at(&table, None, DVec3::new(1.0, 1.0, 0.0)), None);
    }

    #[test]
    fn reports_locked_cells() {
        let mut table = table_2x2();
        if let Some(cell) = table.cell_mut(0, 1) {
            cell.state |= CellStateFlags::CONTENT_LOCKED;
        }
        let hit = table_cell_at(&table, None, DVec3::new(3.75, -0.125, 0.0))
            .expect("locked cell still resolves");
        assert!(hit.locked);
        // Its neighbour stays editable through the same pick path.
        assert!(!table_cell_at(&table, None, DVec3::new(1.25, -0.125, 0.0))
            .expect("neighbour resolves")
            .locked);
    }

    #[test]
    fn tabledit_point_hands_point_to_host() {
        let mut cmd = TableditCommand::new();
        assert!(!cmd.needs_entity_pick());
        match cmd.on_point(DVec3::new(1.0, 2.0, 0.0)) {
            CmdResult::EditTableCell {
                handle,
                point,
            } => {
                assert_eq!(handle, codec::Handle::NULL);
                assert_eq!(point, DVec3::new(1.0, 2.0, 0.0));
            }
            _ => panic!("expected EditTableCell"),
        }
        // A bare Enter at the pick prompt ends the command.
        assert!(matches!(cmd.on_enter(), CmdResult::Cancel));
    }

    #[test]
    fn table_cell_edit_formats_newlines() {
        let table = table_2x2();
        let handle = codec::Handle::new(42);
        let mut edit_cmd = TableCellEditCommand::new(handle, &table, 0, 0);
        let result = edit_cmd
            .on_text_input("Line1/nLine2\\nLine3\nLine4")
            .expect("cell edit commits");
        match result {
            CmdResult::ReplaceMany(repl, _) => {
                assert_eq!(repl.len(), 1);
                if let codec::EntityType::Table(t) = &repl[0].1[0] {
                    assert_eq!(t.cell_text(0, 0).unwrap(), "Line1\\PLine2\\PLine3\\PLine4");
                } else {
                    panic!("expected Table entity");
                }
            }
            _ => panic!("expected ReplaceMany"),
        }
    }
}
