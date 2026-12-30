//! The docked Tool Palettes window (TOOLPALETTES): palettes as tabs, each a
//! grid of tools. A click runs a tool: a block is placed with its stored scale,
//! rotation and layer, a hatch starts HATCH with its pattern, and a command
//! runs its command string. Right-click a tab for the palette commands and a
//! tool for its properties. A block dragged from the Design Center onto the
//! grid becomes a block tool.

use crate::app::tool_palette_store::{Tool, ToolKind, ToolPalette};
use crate::app::Message;
use crate::ui::dock::PanelId;
use crate::ui::style::common::muted_style;
use crate::ui::style::form::{button_style, field_style};
use crate::ui::window::pdf_dialogs::{accent_text, card_style, well_style};
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, text, text_input, Space,
};
use iced::{Background, Element, Fill, Length, Theme};

/// Every message the Tool Palettes window emits. Wrapped in `Message::ToolPalette`.
#[derive(Debug, Clone)]
pub enum TpMsg {
    Select(usize),
    NewPalette,
    DeletePalette(usize),
    RenameStart(usize),
    RenameInput(String),
    RenameCommit,
    RenameCancel,
    /// Run the tool at this index of the active palette.
    Activate(usize),
    Properties(usize),
    Delete(usize),
    AddCommand,
    /// A tool from the one object selected in the drawing (a block or a hatch).
    AddSelected,
    /// A release on the grid: a Design Center block pressed there becomes a tool.
    DropRelease,
    /// The text of field `index` of the tool being edited.
    EditField(usize, String),
    EditApply,
    EditCancel,
    Close,
}

/// A tool being added or edited: its palette, its index (`None` when new), its
/// kind, and the text of each field (name, description, then the kind's fields).
#[derive(Debug, Clone)]
pub struct ToolDraft {
    pub palette: usize,
    pub index: Option<usize>,
    pub kind: ToolKind,
    pub values: Vec<String>,
}

/// The labels of a tool's fields, matching `ToolDraft::values`.
pub fn field_labels(kind: &ToolKind) -> Vec<&'static str> {
    let mut labels = vec!["Name", "Description"];
    match kind {
        ToolKind::Block { .. } => labels.extend([
            "Block",
            "Source drawing (blank: this drawing)",
            "Scale X",
            "Scale Y",
            "Scale Z",
            "Rotation (degrees)",
            "Layer (blank: current)",
        ]),
        ToolKind::Hatch { .. } => labels.extend([
            "Pattern",
            "Scale",
            "Angle (degrees)",
            "Layer (blank: current)",
        ]),
        ToolKind::Command { .. } => labels.push("Command"),
    }
    labels
}

/// The text of a tool's kind-specific fields, in `field_labels` order.
fn kind_values(kind: &ToolKind) -> Vec<String> {
    match kind {
        ToolKind::Block {
            block,
            source,
            scale,
            rotation,
            layer,
        } => vec![
            block.clone(),
            source.clone(),
            short(scale[0]),
            short(scale[1]),
            short(scale[2]),
            short(*rotation),
            layer.clone(),
        ],
        ToolKind::Hatch {
            pattern,
            scale,
            angle,
            layer,
        } => {
            vec![pattern.clone(), short(*scale), short(*angle), layer.clone()]
        }
        ToolKind::Command { command } => vec![command.clone()],
    }
}

impl ToolDraft {
    /// The draft of an existing tool, shown with its current values.
    pub fn of(palette: usize, index: usize, tool: &Tool) -> Self {
        let mut values = vec![tool.name.clone(), tool.description.clone()];
        values.extend(kind_values(&tool.kind));
        Self {
            palette,
            index: Some(index),
            kind: tool.kind.clone(),
            values,
        }
    }

    /// A new tool of `kind`, named `name`.
    pub fn new_tool(palette: usize, kind: ToolKind, name: &str) -> Self {
        let mut values = vec![name.to_string(), String::new()];
        values.extend(kind_values(&kind));
        Self {
            palette,
            index: None,
            kind,
            values,
        }
    }

    /// The tool the values describe. A number that does not parse, or a
    /// scale of zero, is refused by name.
    pub fn build(&self) -> Result<Tool, String> {
        let value = |i: usize| {
            self.values
                .get(i)
                .map(|s| s.trim().to_string())
                .unwrap_or_default()
        };
        let number = |i: usize, label: &str| -> Result<f64, String> {
            let text = value(i);
            text.parse::<f64>()
                .ok()
                .filter(|v| v.is_finite())
                .ok_or_else(|| crate::tf!("{} must be a number.", label).into_owned())
        };
        let name = value(0);
        if name.is_empty() {
            return Err(crate::t!("Name the tool.").into_owned());
        }
        let description = value(1);
        let kind = match &self.kind {
            ToolKind::Block { .. } => {
                let scale = [
                    number(4, "Scale X")?,
                    number(5, "Scale Y")?,
                    number(6, "Scale Z")?,
                ];
                if scale.iter().any(|s| *s == 0.0) {
                    return Err(crate::t!("A block scale cannot be zero.").into_owned());
                }
                ToolKind::Block {
                    block: value(2),
                    source: value(3),
                    scale,
                    rotation: number(7, "Rotation")?,
                    layer: value(8),
                }
            }
            ToolKind::Hatch { .. } => {
                let scale = number(3, "Scale")?;
                if scale == 0.0 {
                    return Err(crate::t!("A hatch scale cannot be zero.").into_owned());
                }
                ToolKind::Hatch {
                    pattern: value(2),
                    scale,
                    angle: number(4, "Angle")?,
                    layer: value(5),
                }
            }
            ToolKind::Command { .. } => ToolKind::Command { command: value(2) },
        };
        Ok(Tool {
            name,
            description,
            kind,
        })
    }
}

/// A number as the fields show it: no trailing zeros.
pub fn short(v: f64) -> String {
    crate::ui::window::block_palette::short(v)
}

/// Panel state held on the app.
#[derive(Default)]
pub struct ToolPaletteUi {
    pub palettes: Vec<ToolPalette>,
    pub active: usize,
    /// The palette tab being renamed, with its text.
    pub renaming: Option<String>,
    pub draft: Option<ToolDraft>,
}

impl ToolPaletteUi {
    pub fn active_palette(&self) -> Option<&ToolPalette> {
        self.palettes.get(self.active)
    }
}

fn tm(msg: TpMsg) -> Message {
    Message::ToolPalette(msg)
}

fn kind_icon(kind: &ToolKind) -> &'static [u8] {
    match kind {
        ToolKind::Block { .. } => include_bytes!("../../../assets/icons/blocks/block.svg"),
        ToolKind::Hatch { .. } => include_bytes!("../../../assets/icons/hatch/hatch_lines.svg"),
        ToolKind::Command { .. } => include_bytes!("../../../assets/icons/line.svg"),
    }
}

/// A menu row of a context menu.
fn menu_row(label: String, msg: Option<TpMsg>) -> Element<'static, Message> {
    let b = button(text(label).size(12))
        .width(Fill)
        .padding([5, 12])
        .style(|theme: &Theme, status| {
            let mut s = button::text(theme, status);
            if matches!(status, button::Status::Hovered) {
                s.background = Some(Background::Color(theme.palette().primary.base.color));
                s.text_color = theme.palette().primary.base.text;
            }
            s
        });
    match msg {
        Some(msg) => b.on_press(tm(msg)).into(),
        None => b.into(),
    }
}

fn menu_panel(rows: Vec<Element<'static, Message>>) -> Element<'static, Message> {
    container(column(rows).spacing(1))
        .padding(4)
        .width(Length::Fixed(180.0))
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.weak.color)),
            border: iced::Border {
                color: theme.palette().background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        })
        .into()
}

fn tab_button<'a>(
    ui: &'a ToolPaletteUi,
    i: usize,
    palette: &'a ToolPalette,
) -> Element<'a, Message> {
    let tab = button(
        text(crate::ui::text_util::elide(&palette.name, 14))
            .size(10)
            .align_x(iced::Center),
    )
    .on_press(tm(TpMsg::Select(i)))
    .style(button_style(i == ui.active))
    .padding([4, 6]);
    iced_aw::ContextMenu::new(tab, move || {
        menu_panel(vec![
            menu_row(
                crate::t!("New Palette").into_owned(),
                Some(TpMsg::NewPalette),
            ),
            menu_row(
                crate::t!("Rename Palette").into_owned(),
                Some(TpMsg::RenameStart(i)),
            ),
            menu_row(
                crate::t!("Delete Palette").into_owned(),
                Some(TpMsg::DeletePalette(i)),
            ),
        ])
    })
    .into()
}

/// One tool as a card, with its context menu.
fn tool_card<'a>(index: usize, tool: &'a Tool) -> Element<'a, Message> {
    let body = column![
        crate::ui::icons::themed_secondary(kind_icon(&tool.kind), 22.0),
        text(crate::ui::text_util::elide(&tool.name, 14)).size(10),
    ]
    .spacing(3)
    .align_x(iced::Center)
    .width(Fill);
    let card = button(body)
        .on_press(tm(TpMsg::Activate(index)))
        .style(button_style(false))
        .padding(4)
        .width(Length::Fixed(74.0));
    iced_aw::ContextMenu::new(card, move || {
        menu_panel(vec![
            menu_row(
                crate::t!("Properties").into_owned(),
                Some(TpMsg::Properties(index)),
            ),
            menu_row(
                crate::t!("Delete Tool").into_owned(),
                Some(TpMsg::Delete(index)),
            ),
        ])
    })
    .into()
}

/// The draft editor: one labelled field per value, Apply and Cancel.
fn draft_editor(draft: &ToolDraft) -> Element<'_, Message> {
    let labels = field_labels(&draft.kind);
    let mut fields = column![].spacing(4);
    for (i, label) in labels.into_iter().enumerate() {
        let value = draft.values.get(i).map(String::as_str).unwrap_or("");
        fields = fields.push(
            text(crate::t!(label).into_owned())
                .size(10)
                .style(muted_style),
        );
        fields = fields.push(
            text_input("", value)
                .on_input(move |v| tm(TpMsg::EditField(i, v)))
                .size(11)
                .padding([3, 6])
                .style(field_style),
        );
    }
    container(
        column![
            text(crate::t!("TOOL PROPERTIES").to_string())
                .size(10)
                .style(accent_text),
            fields,
            row![
                button(text(crate::t!("Apply").into_owned()).size(11))
                    .on_press(tm(TpMsg::EditApply))
                    .style(button_style(true))
                    .padding([4, 10]),
                button(text(crate::t!("Cancel").into_owned()).size(11))
                    .on_press(tm(TpMsg::EditCancel))
                    .style(button_style(false))
                    .padding([4, 10]),
            ]
            .spacing(6),
        ]
        .spacing(6),
    )
    .padding([8, 10])
    .width(Fill)
    .style(card_style)
    .into()
}

/// Build the docked panel element from the window state.
pub fn view(ui: &ToolPaletteUi, width: f32, auto_collapse: bool) -> Element<'_, Message> {
    let title_bar = crate::ui::dock::title_bar(
        PanelId::ToolPalettes,
        crate::t!("Tool Palettes").into_owned(),
        auto_collapse,
    );

    let mut tabs = row![].spacing(2).align_y(iced::Center);
    for (i, palette) in ui.palettes.iter().enumerate() {
        tabs = tabs.push(tab_button(ui, i, palette));
    }
    let tabs = container(
        row![
            scrollable(tabs)
                .direction(scrollable::Direction::Horizontal(
                    scrollable::Scrollbar::hidden()
                ))
                .width(Fill),
            crate::ui::dock::tool_button(
                crate::ui::icons::themed_secondary(crate::ui::icons::PLUS, 12.0),
                crate::t!("New Palette").into_owned(),
                tm(TpMsg::NewPalette),
            ),
        ]
        .spacing(4)
        .align_y(iced::Center),
    )
    .padding(2)
    .width(Fill)
    .style(well_style);

    let mut top = column![tabs].spacing(6);
    if let Some(name) = ui.renaming.as_ref() {
        top = top.push(
            row![
                text_input(&crate::t!("Palette name"), name)
                    .on_input(|v| tm(TpMsg::RenameInput(v)))
                    .on_submit(tm(TpMsg::RenameCommit))
                    .size(11)
                    .padding([3, 6])
                    .style(field_style)
                    .width(Fill),
                button(text(crate::t!("OK").into_owned()).size(11))
                    .on_press(tm(TpMsg::RenameCommit))
                    .style(button_style(true))
                    .padding([3, 8]),
                button(text(crate::t!("Cancel").into_owned()).size(11))
                    .on_press(tm(TpMsg::RenameCancel))
                    .style(button_style(false))
                    .padding([3, 8]),
            ]
            .spacing(4)
            .align_y(iced::Center),
        );
    }

    let body: Element<'_, Message> = match ui.active_palette() {
        None => container(
            text(crate::t!("No palette. Use + to create one.").into_owned()).size(12).style(muted_style),
        )
        .padding(10)
        .center_x(Fill)
        .into(),
        Some(palette) if palette.tools.is_empty() => container(
            text(crate::t!("This palette has no tools. Add a command tool, or drop a block from the Design Center here.").into_owned())
                .size(11)
                .style(muted_style),
        )
        .padding(10)
        .into(),
        Some(palette) => {
            let mut grid = row![].spacing(4);
            let mut lines = column![].spacing(4);
            for (j, tool) in palette.tools.iter().enumerate() {
                grid = grid.push(tool_card(j, tool));
                if (j + 1) % 3 == 0 {
                    lines = lines.push(std::mem::replace(&mut grid, row![].spacing(4)));
                }
            }
            if palette.tools.len() % 3 != 0 {
                for _ in palette.tools.len() % 3..3 {
                    grid = grid.push(Space::new().width(Length::Fixed(74.0)));
                }
                lines = lines.push(grid);
            }
            scrollable(container(lines).padding(iced::Padding { top: 0.0, right: 8.0, bottom: 0.0, left: 0.0 }))
                .width(Fill)
                .height(Fill)
                .into()
        }
    };
    // The grid takes a release: a block dragged from the Design Center lands here.
    let body = mouse_area(container(body).width(Fill).height(Fill))
        .on_release(tm(TpMsg::DropRelease))
        .interaction(iced::mouse::Interaction::Pointer);

    let footer = row![
        button(text(crate::t!("Add Command Tool").into_owned()).size(10))
            .on_press(tm(TpMsg::AddCommand))
            .style(button_style(false))
            .padding([3, 6]),
        button(text(crate::t!("Add Selected Object").into_owned()).size(10))
            .on_press(tm(TpMsg::AddSelected))
            .style(button_style(false))
            .padding([3, 6]),
    ]
    .spacing(4);

    let mut content = column![top, body, footer].spacing(6).height(Fill);
    if let Some(draft) = ui.draft.as_ref() {
        content = content.push(draft_editor(draft));
    }
    crate::ui::dock::frame(column![title_bar, content].spacing(6), width)
}
