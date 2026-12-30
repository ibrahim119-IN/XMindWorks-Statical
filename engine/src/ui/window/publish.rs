//! The PUBLISH dialog (AutoCAD's Publish): the sheet list in publish order,
//! sheet list (`.dsd`) files, and the output settings. The update loop does
//! the work; this module holds the dialog's state and draws it.

use crate::app::Message;
use crate::t;
use crate::ui::style::common::muted_style as muted;
use iced::widget::{button, checkbox, column, container, row, scrollable, text, text_input, Space};
use iced::{Background, Border, Element, Length, Theme};
use std::path::PathBuf;

/// What a publish writes for each sheet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum PublishTarget {
    /// PDF file output (the DWG To PDF plotter).
    #[default]
    Pdf,
    /// PNG images at the PublishToWeb PNG resolution, one per sheet.
    Png,
    /// The plotter each sheet's page setup names.
    Plotter,
}

/// One sheet of the list as the dialog shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishSheetRow {
    /// The drawing's file, or `None` for the drawing that is open.
    pub path: Option<PathBuf>,
    /// The drawing's name as the list shows it.
    pub drawing: String,
    /// The layout (or `Model`) the sheet publishes.
    pub layout: String,
    /// The layout's plotter and sheet, from its page setup.
    pub page_setup: String,
    /// `Ready`, or why the sheet cannot be published.
    pub status: String,
}

/// The publish dialog's state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishState {
    pub sheets: Vec<PublishSheetRow>,
    pub selected: Option<usize>,
    pub target: PublishTarget,
    /// One multi-sheet file (`true`) or one file per sheet.
    pub multi_sheet: bool,
    pub folder: String,
    /// The multi-sheet file's name, without `.pdf`.
    pub file_name: String,
    pub copies: String,
    pub plot_stamp: bool,
    pub merge_lines: bool,
    pub background: bool,
    /// The sheet list file last loaded or saved.
    pub list_path: Option<PathBuf>,
    /// The Add Sheets picker while it is open: the open drawing's layouts and
    /// Model, each with whether it is checked to be added.
    pub add_sheets: Option<Vec<(PublishSheetRow, bool)>>,
}

impl Default for PublishState {
    fn default() -> Self {
        Self {
            sheets: Vec::new(),
            selected: None,
            target: PublishTarget::Pdf,
            multi_sheet: true,
            folder: String::new(),
            file_name: "Publish".into(),
            copies: "1".into(),
            plot_stamp: false,
            merge_lines: false,
            background: true,
            list_path: None,
            add_sheets: None,
        }
    }
}

/// Every edit the Publish dialog emits.
#[derive(Clone, Debug)]
pub enum PublishMsg {
    /// Open the Add Sheets picker over the open drawing's layouts and Model.
    OpenAddSheets,
    /// Check or uncheck one layout in the open picker (its index, the new state).
    AddSheetToggle(usize, bool),
    /// Add the checked layouts of the picker to the list, and close it.
    AddSheetsCommit,
    /// Close the picker without adding anything.
    AddSheetsCancel,
    AddModel,
    AddDrawings,
    Remove,
    MoveUp,
    MoveDown,
    Select(usize),
    LoadList,
    SaveList,
    Target(PublishTarget),
    MultiSheet(bool),
    Folder(String),
    BrowseFolder,
    FileName(String),
    Copies(String),
    PlotStamp(bool),
    MergeLines(bool),
    Background(bool),
    Publish,
    Close,
}

fn button_style(primary: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if primary {
            button::primary(theme, status)
        } else {
            button::secondary(theme, status)
        }
    }
}

fn small(label: String, msg: PublishMsg, primary: bool) -> button::Button<'static, Message> {
    button(text(label).size(11))
        .on_press(Message::PublishMsg(msg))
        .style(button_style(primary))
        .padding([4, 10])
}

/// The Publish button; without a ready sheet there is nothing to publish, so it is disabled.
fn publish_button(enabled: bool) -> button::Button<'static, Message> {
    let mut publish = button(text(t!("Publish").into_owned()).size(11))
        .style(button_style(true))
        .padding([4, 16]);
    if enabled {
        publish = publish.on_press(Message::PublishMsg(PublishMsg::Publish));
    }
    publish
}

fn target_button(
    label: &str,
    target: PublishTarget,
    current: PublishTarget,
) -> button::Button<'static, Message> {
    small(
        label.to_string(),
        PublishMsg::Target(target),
        target == current,
    )
}

pub fn view_window<'a>(
    state: &'a PublishState,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {

    let list_tools = if state.add_sheets.is_some() {
        row![
            text(t!("Choose the sheets to add").into_owned()).size(12),
            Space::new().width(Length::Fill),
            small(t!("Add selected").into_owned(), PublishMsg::AddSheetsCommit, true),
            small(t!("Cancel").into_owned(), PublishMsg::AddSheetsCancel, false),
        ]
        .spacing(6)
        .align_y(iced::Center)
    } else {
        row![
            small(t!("Add sheets…").into_owned(), PublishMsg::OpenAddSheets, false),
            small(t!("Add model").into_owned(), PublishMsg::AddModel, false),
            small(t!("Add drawings…").into_owned(), PublishMsg::AddDrawings, false),
            small(t!("Remove").into_owned(), PublishMsg::Remove, false),
            small(t!("Up").into_owned(), PublishMsg::MoveUp, false),
            small(t!("Down").into_owned(), PublishMsg::MoveDown, false),
            Space::new().width(Length::Fill),
            small(t!("Load list…").into_owned(), PublishMsg::LoadList, false),
            small(t!("Save list…").into_owned(), PublishMsg::SaveList, false),
        ]
        .spacing(6)
        .align_y(iced::Center)
    };

    // While the Add Sheets picker is open, the list shows its checkboxes instead of the sheets.
    let shown: &[PublishSheetRow] = if state.add_sheets.is_some() {
        &[]
    } else {
        &state.sheets
    };
    let mut rows = column![].spacing(2);
    if let Some(items) = &state.add_sheets {
        for (index, (sheet, checked)) in items.iter().enumerate() {
            rows = rows.push(
                row![
                    checkbox(*checked)
                        .label(format!("{} · {}", sheet.drawing, sheet.layout))
                        .on_toggle(move |on| Message::PublishMsg(PublishMsg::AddSheetToggle(index, on)))
                        .size(14)
                        .text_size(12)
                        .width(Length::FillPortion(5)),
                    text(sheet.page_setup.clone())
                        .size(11)
                        .style(muted)
                        .width(Length::FillPortion(4)),
                ]
                .spacing(8)
                .align_y(iced::Center),
            );
        }
    } else if shown.is_empty() {
        rows = rows.push(
            container(text(t!("No sheets. Add sheets or drawings to publish.")).size(12).style(muted))
                .padding(10),
        );
    }
    for (index, sheet) in shown.iter().enumerate() {
        let selected = state.selected == Some(index);
        let label = format!(
            "{:>2}  {} · {}",
            index + 1,
            sheet.drawing,
            sheet.layout
        );
        let line = row![
            text(label).size(12).width(Length::FillPortion(5)),
            text(sheet.page_setup.clone())
                .size(11)
                .style(muted)
                .width(Length::FillPortion(4)),
            text(sheet.status.clone())
                .size(11)
                .style(muted)
                .width(Length::FillPortion(3)),
        ]
        .spacing(8)
        .align_y(iced::Center);
        rows = rows.push(
            button(line)
                .on_press(Message::PublishMsg(PublishMsg::Select(index)))
                .width(Length::Fill)
                .style(move |theme: &Theme, status| {
                    let mut style = if selected {
                        button::primary(theme, status)
                    } else {
                        button::text(theme, status)
                    };
                    style.border = Border {
                        radius: 3.0.into(),
                        ..style.border
                    };
                    style
                })
                .padding([4, 8]),
        );
    }
    let list = container(scrollable(rows).height(Length::Fixed(190.0)))
        .width(Length::Fill)
        .padding(4)
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.weak.color)),
            border: Border {
                color: theme.palette().background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        });

    let target_row = row![
        text(t!("Publish to").into_owned()).size(12).width(Length::Fixed(110.0)),
        target_button(&t!("PDF").into_owned(), PublishTarget::Pdf, state.target),
        target_button(&t!("PNG images").into_owned(), PublishTarget::Png, state.target),
        target_button(
            &t!("Plotter in page setup").into_owned(),
            PublishTarget::Plotter,
            state.target
        ),
    ]
    .spacing(6)
    .align_y(iced::Center);

    let layout_row = row![
        text(t!("Sheets in").into_owned()).size(12).width(Length::Fixed(110.0)),
        small(
            t!("One multi-sheet file").into_owned(),
            PublishMsg::MultiSheet(true),
            state.multi_sheet,
        ),
        small(
            t!("One file per sheet").into_owned(),
            PublishMsg::MultiSheet(false),
            !state.multi_sheet,
        ),
    ]
    .spacing(6)
    .align_y(iced::Center);

    let folder_row = row![
        text(t!("Output folder").into_owned()).size(12).width(Length::Fixed(110.0)),
        text_input("", &state.folder)
            .on_input(|value| Message::PublishMsg(PublishMsg::Folder(value)))
            .size(12)
            .width(Length::Fill),
        small(t!("Browse…").into_owned(), PublishMsg::BrowseFolder, false),
    ]
    .spacing(6)
    .align_y(iced::Center);

    let name_row = row![
        text(t!("File name").into_owned()).size(12).width(Length::Fixed(110.0)),
        text_input("", &state.file_name)
            .on_input(|value| Message::PublishMsg(PublishMsg::FileName(value)))
            .size(12)
            .width(Length::Fill),
        text(t!("Copies").into_owned()).size(12),
        text_input("", &state.copies)
            .on_input(|value| Message::PublishMsg(PublishMsg::Copies(value)))
            .size(12)
            .width(Length::Fixed(60.0)),
    ]
    .spacing(6)
    .align_y(iced::Center);

    let options_row = row![
        checkbox(state.plot_stamp)
            .label(t!("Include plot stamp").into_owned())
            .on_toggle(|on| Message::PublishMsg(PublishMsg::PlotStamp(on)))
            .size(14)
            .text_size(12),
        checkbox(state.merge_lines)
            .label(t!("Merge control: merge coincident lines").into_owned())
            .on_toggle(|on| Message::PublishMsg(PublishMsg::MergeLines(on)))
            .size(14)
            .text_size(12),
        checkbox(state.background)
            .label(t!("Publish in background").into_owned())
            .on_toggle(|on| Message::PublishMsg(PublishMsg::Background(on)))
            .size(14)
            .text_size(12),
    ]
    .spacing(18)
    .align_y(iced::Center);

    let ready = state.sheets.iter().filter(|sheet| sheet.status == "Ready").count();
    let summary = if state.sheets.is_empty() {
        t!("No sheets").into_owned()
    } else {
        format!("{ready} {} / {} {}", t!("of"), state.sheets.len(), t!("sheets ready"))
    };
    let footer = row![
        text(summary).size(11).style(muted),
        Space::new().width(Length::Fill),
        small(t!("Close").into_owned(), PublishMsg::Close, false),
        publish_button(ready > 0),
    ]
    .spacing(8)
    .align_y(iced::Center);

    container(
        column![
            text(t!("Sheets are published in list order. Each sheet is plotted with its layout's page setup.").into_owned())
                .size(12)
                .style(muted),
            list_tools,
            list,
            target_row,
            layout_row,
            folder_row,
            name_row,
            options_row,
            footer,
        ]
        .spacing(9),
    )
    .padding(14)
    .width(sizing.width)
    .height(sizing.height)
    .into()
}
