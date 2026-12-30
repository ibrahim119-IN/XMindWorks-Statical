//! The title row above the ribbon tabs, in the AutoCAD arrangement: the
//! application button with its menu, the Quick Access Toolbar (QAT), the centred
//! title, and, in custom title bar mode only, the window controls.
//!
//! Presentation over existing commands. The QAT and the menu send the commands
//! and messages they sent before this row existed, and Exit goes through
//! `WindowCloseRequested` and its unsaved-changes guard. The row stays visible
//! in clean-screen mode.

use std::path::PathBuf;

use iced::mouse::Interaction;
use iced::widget::{
    button, column, container, mouse_area, row, stack, svg, text, tooltip, Id, Row, Space,
};
use iced::{window, Background, Border, Element, Fill, Length, Theme};

use crate::app::Message;
use crate::brand;
use crate::ui::icons;
use crate::ui::ribbon::widgets::{quick_access_btn, render_history_control, TOP_HIST_GAP};
use crate::ui::ribbon::{REDO_HISTORY_ID, UNDO_HISTORY_ID};

/// Whether the window draws its own title bar: decorations off, the title row
/// as the drag area with window controls, and thin edge strips that resize the
/// window. Stays `false` until the custom title bar has been checked on Windows.
pub(crate) const CUSTOM_TITLE_BAR: bool = false;

/// Height of the title row, in px.
const ROW_H: f32 = 30.0;
/// Width of the edge strips that resize a custom-mode window, in px.
const EDGE_PX: f32 = 5.0;
/// Width of the application menu panel, and of its two columns, in px.
const MENU_W: f32 = 440.0;
const MENU_COMMANDS_W: f32 = 170.0;
const MENU_RECENT_W: f32 = 250.0;

/// The TYREX brand mark: an amber tile with a dark T, in literal colours. It is
/// a brand asset, not a themed tool icon, so it is drawn as it is in every theme.
static TYREX_MARK: &[u8] = include_bytes!("../../assets/brand/tyrex_mark.svg");

/// Whether the OS window keeps its decorations: yes, unless the custom title
/// bar is on.
pub(crate) fn decorations() -> bool {
    !CUSTOM_TITLE_BAR
}

/// The text in the centre of the title row. With the native title bar the OS
/// window already shows the title, so the row shows none. With the custom title
/// bar the row shows the window title, `brand::display_title`.
pub(crate) fn title_text(custom_title_bar: bool, drawing: Option<&str>) -> Option<String> {
    custom_title_bar.then(|| brand::display_title(drawing))
}

/// A window action the custom title bar sends. `update` maps each one to an iced
/// window task. `Close` routes through `WindowCloseRequested`, so the
/// unsaved-changes guard runs before anything closes.
#[derive(Debug, Clone, Copy)]
pub enum ChromeAction {
    /// Start moving the window (press on the title row).
    Drag,
    /// Maximise or restore (double-click on the title row, or the middle control).
    ToggleMaximize,
    Minimize,
    Close,
    /// Start resizing from an edge or corner.
    Resize(window::Direction),
}

/// One item of the Quick Access Toolbar, in order. A command item sends
/// `Message::Command`; undo and redo send `Message::Undo` and `Message::Redo`
/// and keep their step-count dropdowns.
#[derive(Debug, Clone, Copy)]
pub(crate) enum QatItem {
    Command {
        icon: &'static [u8],
        label: &'static str,
        command: &'static str,
    },
    Undo,
    Redo,
}

/// The Quick Access Toolbar. Every command is the one the toolbar has always
/// sent; Plot sends `PRINT` as before.
pub(crate) const QAT: &[QatItem] = &[
    QatItem::Command {
        icon: crate::ui::icons::DOC_NEW,
        label: "New",
        command: "QNEW",
    },
    QatItem::Command {
        icon: crate::ui::icons::FOLDER_OPEN,
        label: "Open",
        command: "OPEN",
    },
    QatItem::Command {
        icon: crate::ui::icons::SAVE,
        label: "Save",
        command: "SAVE",
    },
    QatItem::Command {
        icon: crate::ui::icons::FILE_EXPORT,
        label: "Save As",
        command: "SAVEAS",
    },
    QatItem::Command {
        icon: crate::ui::icons::PRINT,
        label: "Plot",
        command: "PRINT",
    },
    QatItem::Undo,
    QatItem::Redo,
];

/// The application menu's command rows: (row id, label, command), in menu order.
/// Options and Exit follow them.
const APP_MENU_COMMANDS: &[(&str, &str, &str)] = &[
    ("tb-menu-new", "New", "QNEW"),
    ("tb-menu-open", "Open", "OPEN"),
    ("tb-menu-save", "Save", "SAVE"),
    ("tb-menu-saveas", "Save As", "SAVEAS"),
    ("tb-menu-export", "Export", "EXPORT"),
    ("tb-menu-plot", "Plot", "PLOT"),
    ("tb-menu-publish", "Publish", "PUBLISH"),
    ("tb-menu-close", "Close", "CLOSE"),
];

/// What the title row shows: the drawing name (`None` on the Start tab), the
/// undo and redo step counts with the open dropdown they share, the application
/// menu state, and the recent drawings listed in that menu.
pub(crate) struct TitleRow<'a> {
    pub drawing: Option<String>,
    pub undo_count: usize,
    pub redo_count: usize,
    pub open_dropdown: &'a Option<String>,
    pub menu_open: bool,
    pub recent: &'a [PathBuf],
}

impl<'a> TitleRow<'a> {
    pub(crate) fn view(self) -> Element<'a, Message> {
        let head: Element<'a, Message> = container(app_button(self.menu_open))
            .id(Id::new("tb-app-button"))
            .into();
        let menu: Element<'a, Message> = app_menu(self.recent);
        let app_menu_head: Element<'a, Message> =
            iced_aw::DropDown::new(head, menu, self.menu_open)
                .width(Length::Fixed(MENU_W))
                .alignment(iced_aw::drop_down::Alignment::Bottom)
                .offset(2.0)
                .on_dismiss(Message::AppMenuClose)
                .into();

        let quick_access = qat_row(self.undo_count, self.redo_count, self.open_dropdown);
        let left = row![app_menu_head, quick_access]
            .spacing(6)
            .align_y(iced::Center);
        let mut bar: Row<'a, Message> = row![left, Space::new().width(Fill)]
            .align_y(iced::Center)
            .height(Fill);
        if CUSTOM_TITLE_BAR {
            bar = bar.push(window_controls());
        }

        let title_layer: Element<'a, Message> =
            match title_text(CUSTOM_TITLE_BAR, self.drawing.as_deref()) {
                Some(label) => container(text(label).size(12)).center(Fill).into(),
                None => Space::new().width(Fill).height(Fill).into(),
            };

        let body: Element<'a, Message> = container(stack![title_layer, bar])
            .width(Fill)
            .height(Length::Fixed(ROW_H))
            .style(bar_style)
            .into();
        if CUSTOM_TITLE_BAR {
            mouse_area(body)
                .on_press(Message::TitleBarChrome(ChromeAction::Drag))
                .on_double_click(Message::TitleBarChrome(ChromeAction::ToggleMaximize))
                .into()
        } else {
            body
        }
    }
}

/// The custom-mode window frame: thin strips along the edges and corners that
/// resize the window. Returns `content` untouched while the custom title bar is
/// off.
pub(crate) fn window_frame<'a>(content: Element<'a, Message>) -> Element<'a, Message> {
    if !CUSTOM_TITLE_BAR {
        return content;
    }
    let edge = |direction: window::Direction,
                interaction: Interaction,
                width: Length,
                height: Length|
     -> Element<'a, Message> {
        mouse_area(Space::new().width(width).height(height))
            .on_press(Message::TitleBarChrome(ChromeAction::Resize(direction)))
            .interaction(interaction)
            .into()
    };
    let px = Length::Fixed(EDGE_PX);
    let frame = column![
        row![
            edge(
                window::Direction::NorthWest,
                Interaction::ResizingDiagonallyDown,
                px,
                px
            ),
            edge(
                window::Direction::North,
                Interaction::ResizingVertically,
                Fill,
                px
            ),
            edge(
                window::Direction::NorthEast,
                Interaction::ResizingDiagonallyUp,
                px,
                px
            ),
        ]
        .height(px),
        row![
            edge(
                window::Direction::West,
                Interaction::ResizingHorizontally,
                px,
                Fill
            ),
            Space::new().width(Fill).height(Fill),
            edge(
                window::Direction::East,
                Interaction::ResizingHorizontally,
                px,
                Fill
            ),
        ]
        .height(Fill),
        row![
            edge(
                window::Direction::SouthWest,
                Interaction::ResizingDiagonallyUp,
                px,
                px
            ),
            edge(
                window::Direction::South,
                Interaction::ResizingVertically,
                Fill,
                px
            ),
            edge(
                window::Direction::SouthEast,
                Interaction::ResizingDiagonallyDown,
                px,
                px
            ),
        ]
        .height(px),
    ]
    .width(Fill)
    .height(Fill);
    stack![content, frame].into()
}

/// The application button: the TYREX mark and a ▾. Its menu opens below it.
fn app_button<'a>(open: bool) -> Element<'a, Message> {
    let mark = svg(svg::Handle::from_memory(TYREX_MARK))
        .width(Length::Fixed(18.0))
        .height(Length::Fixed(18.0));
    let content = row![mark, icons::themed_arrow_down(8.0)]
        .spacing(3)
        .align_y(iced::Center);
    button(content)
        .on_press(Message::AppMenuToggle)
        .padding([2, 6])
        .height(Length::Fixed(24.0))
        .style(move |theme: &Theme, status| chrome_button_style(theme, open, status))
        .into()
}

/// The application menu: the commands on the left, the recent drawings on the
/// right. A row closes the menu and then sends its message.
fn app_menu<'a>(recent: &'a [PathBuf]) -> Element<'a, Message> {
    let mut commands = column![].spacing(1).width(Fill);
    for &(id, label, command) in APP_MENU_COMMANDS {
        commands = commands.push(menu_row(id, label, Message::Command(command.to_string())));
    }
    commands = commands
        .push(menu_rule())
        .push(menu_row("tb-menu-options", "Options", Message::OptionsOpen))
        .push(menu_row(
            "tb-menu-exit",
            "Exit",
            Message::Command("EXIT".to_string()),
        ));

    let mut recents = column![text("Recent Documents").size(11)]
        .spacing(2)
        .width(Fill);
    if recent.is_empty() {
        recents = recents.push(text("No recent documents").size(11));
    }
    for (index, path) in recent.iter().enumerate() {
        let name = path.file_name().map_or_else(
            || path.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        );
        let item = button(text(name).size(12))
            .on_press(Message::AppMenuRun(Box::new(Message::OpenRecent(
                path.clone(),
            ))))
            .width(Fill)
            .padding([5, 8])
            .style(|theme: &Theme, status| chrome_button_style(theme, false, status));
        let item = tooltip(
            item,
            crate::ui::ribbon::tooltip_content(path.display().to_string()),
            tooltip::Position::Right,
        )
        .gap(6.0)
        .style(crate::ui::ribbon::tooltip_style);
        recents = recents.push(
            container(item)
                .id(Id::from(format!("tb-menu-recent-{index}")))
                .width(Fill),
        );
    }

    let body = row![
        container(commands).width(Length::Fixed(MENU_COMMANDS_W)),
        container(Space::new().width(1).height(Fill)).style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.neutral.color)),
            ..Default::default()
        }),
        container(recents).width(Length::Fixed(MENU_RECENT_W)),
    ]
    .spacing(6);
    container(body)
        .padding(6)
        .width(Length::Fixed(MENU_W))
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.base.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}

/// One application menu row: it closes the menu and sends `message`.
fn menu_row<'a>(id: &'static str, label: &'static str, message: Message) -> Element<'a, Message> {
    let item = button(text(label).size(12))
        .on_press(Message::AppMenuRun(Box::new(message)))
        .width(Fill)
        .padding([5, 8])
        .style(|theme: &Theme, status| chrome_button_style(theme, false, status));
    container(item).id(Id::new(id)).width(Fill).into()
}

/// A thin rule between groups of menu rows.
fn menu_rule<'a>() -> Element<'a, Message> {
    container(Space::new().width(Fill).height(1))
        .padding([3, 4])
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.neutral.color)),
            ..Default::default()
        })
        .into()
}

/// The Quick Access Toolbar: the commands, then undo and redo. Each item is
/// wrapped in a container with a stable id (`tb-qat-<command>`, `tb-qat-undo`,
/// `tb-qat-redo`).
fn qat_row<'a>(
    undo_count: usize,
    redo_count: usize,
    open_dropdown: &Option<String>,
) -> Element<'a, Message> {
    let items: Vec<Element<'a, Message>> = QAT
        .iter()
        .map(|item| {
            let control: Element<'a, Message> = match *item {
                QatItem::Command {
                    icon,
                    label,
                    command,
                } => quick_access_btn(icon, label, command),
                QatItem::Undo => {
                    render_history_control("Undo", UNDO_HISTORY_ID, undo_count, open_dropdown)
                }
                QatItem::Redo => {
                    render_history_control("Redo", REDO_HISTORY_ID, redo_count, open_dropdown)
                }
            };
            container(control).id(Id::from(qat_id(item))).into()
        })
        .collect();
    Row::with_children(items)
        .spacing(TOP_HIST_GAP)
        .align_y(iced::Center)
        .into()
}

fn qat_id(item: &QatItem) -> String {
    match item {
        QatItem::Command { command, .. } => format!("tb-qat-{}", command.to_ascii_lowercase()),
        QatItem::Undo => "tb-qat-undo".to_string(),
        QatItem::Redo => "tb-qat-redo".to_string(),
    }
}

/// The window controls of the custom title bar: minimise, maximise or restore,
/// and close. Close goes through the unsaved-changes guard in `update`.
fn window_controls<'a>() -> Element<'a, Message> {
    let control =
        |glyph: &'static str, action: ChromeAction, id: &'static str| -> Element<'a, Message> {
            let glyph = container(text(glyph).size(12)).center(Fill);
            container(
                button(glyph)
                    .on_press(Message::TitleBarChrome(action))
                    .width(Length::Fixed(44.0))
                    .height(Fill)
                    .padding(0)
                    .style(|theme: &Theme, status| chrome_button_style(theme, false, status)),
            )
            .id(Id::new(id))
            .height(Fill)
            .into()
        };
    row![
        control("\u{2013}", ChromeAction::Minimize, "tb-win-min"),
        control("\u{25A1}", ChromeAction::ToggleMaximize, "tb-win-max"),
        control("\u{00D7}", ChromeAction::Close, "tb-win-close"),
    ]
    .height(Fill)
    .into()
}

fn bar_style(theme: &Theme) -> container::Style {
    container::Style {
        background: Some(Background::Color(theme.palette().background.base.color)),
        ..Default::default()
    }
}

/// Button style of the title row and its menu: lit while `active` or hovered
/// or pressed.
fn chrome_button_style(theme: &Theme, active: bool, status: button::Status) -> button::Style {
    let palette = theme.palette();
    let hot = active || matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hot.then_some(Background::Color(palette.background.strong.color)),
        text_color: if hot {
            palette.background.strong.text
        } else {
            palette.background.base.text
        },
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}
