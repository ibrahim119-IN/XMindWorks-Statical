//! DWGPROPS dialog: the drawing's summary properties (Summary tab), and its creation
//! and modification dates and total editing time (Statistics tab). OK writes the
//! Summary fields; the Statistics values are read only.

use std::borrow::Cow;

use codec::CadDocument;
use iced::widget::{button, column, row, text, Space};
use iced::{Element, Fill, Length, Theme};

use crate::app::Message;
use crate::t;
use crate::ui::modal::ModalSizing;
use crate::ui::style::form::{dialog_button, labeled_field};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DwgPropsTab {
    #[default]
    Summary,
    Statistics,
}

/// One editable Summary field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DwgPropsField {
    Title,
    Subject,
    Author,
    Keywords,
    Comments,
    HyperlinkBase,
}

/// The dialog's working copy: the Summary fields as they are being edited, and the
/// Statistics values as text.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DwgPropsState {
    pub tab: DwgPropsTab,
    pub title: String,
    pub subject: String,
    pub author: String,
    pub keywords: String,
    pub comments: String,
    pub hyperlink_base: String,
    pub created: String,
    pub modified: String,
    pub editing_time: String,
}

impl DwgPropsState {
    /// The dialog's values as the document holds them now.
    pub fn from_document(document: &CadDocument) -> Self {
        let summary = &document.summary_info;
        let header = &document.header;
        Self {
            tab: DwgPropsTab::Summary,
            title: summary.title.clone(),
            subject: summary.subject.clone(),
            author: summary.author.clone(),
            keywords: summary.keywords.clone(),
            comments: summary.comments.clone(),
            hyperlink_base: summary.hyperlink_base.clone(),
            created: header_date_text(header.create_date_julian),
            modified: header_date_text(header.update_date_julian),
            editing_time: editing_time_text(header.total_editing_time),
        }
    }

    pub fn set_field(&mut self, field: DwgPropsField, value: String) {
        match field {
            DwgPropsField::Title => self.title = value,
            DwgPropsField::Subject => self.subject = value,
            DwgPropsField::Author => self.author = value,
            DwgPropsField::Keywords => self.keywords = value,
            DwgPropsField::Comments => self.comments = value,
            DwgPropsField::HyperlinkBase => self.hyperlink_base = value,
        }
    }
}

/// A header date as `yyyy-MM-dd HH:mm:ss`. The header counts the day fraction from
/// midnight, so the calendar value is read at `julian - 0.5` (as the field module's
/// CreateDate fallback does). A date the header does not hold reads as (none).
pub fn header_date_text(julian: f64) -> String {
    if julian.is_finite() && julian > 0.0 {
        codec::fields::format_dt(
            codec::fields::julian_parts(julian - 0.5),
            "yyyy-MM-dd HH:mm:ss",
        )
    } else {
        t!("(none)").into_owned()
    }
}

/// The total editing time, which the header keeps in days, as days, hours, minutes
/// and seconds. A value that is not a positive number reads as zero.
pub fn editing_time_text(days: f64) -> String {
    let total = if days.is_finite() && days > 0.0 {
        (days * 86_400.0).round() as u64
    } else {
        0
    };
    crate::tf!(
        "{} d {} h {:02} min {:02} s",
        total / 86_400,
        (total % 86_400) / 3_600,
        (total % 3_600) / 60,
        total % 60
    )
    .into_owned()
}

pub fn view_window<'a>(state: &'a DwgPropsState, sizing: ModalSizing) -> Element<'a, Message> {
    let tabs = row![
        tab_button(
            t!("Summary"),
            state.tab == DwgPropsTab::Summary,
            DwgPropsTab::Summary
        ),
        tab_button(
            t!("Statistics"),
            state.tab == DwgPropsTab::Statistics,
            DwgPropsTab::Statistics
        ),
    ]
    .spacing(6);
    let body = match state.tab {
        DwgPropsTab::Summary => summary_body(state),
        DwgPropsTab::Statistics => statistics_body(state),
    };
    let actions = row![
        Space::new().width(Fill),
        dialog_button(t!("OK"), Message::DwgPropsApply, true),
        dialog_button(t!("Cancel"), Message::CloseModal, false),
    ]
    .spacing(8)
    .align_y(iced::Center);
    column![tabs, body, actions]
        .spacing(10)
        .padding([8, 10])
        .width(sizing.width)
        .into()
}

fn tab_button<'a>(
    label: Cow<'static, str>,
    active: bool,
    tab: DwgPropsTab,
) -> Element<'a, Message> {
    button(text(label).size(12))
        .on_press(Message::DwgPropsTab(tab))
        .style(move |theme: &Theme, status| {
            if active {
                button::primary(theme, status)
            } else {
                button::subtle(theme, status)
            }
        })
        .padding([4, 10])
        .into()
}

fn summary_body(state: &DwgPropsState) -> Element<'_, Message> {
    column![
        summary_field(t!("Title"), &state.title, DwgPropsField::Title),
        summary_field(t!("Subject"), &state.subject, DwgPropsField::Subject),
        summary_field(t!("Author"), &state.author, DwgPropsField::Author),
        summary_field(t!("Keywords"), &state.keywords, DwgPropsField::Keywords),
        summary_field(t!("Comments"), &state.comments, DwgPropsField::Comments),
        summary_field(
            t!("Hyperlink base"),
            &state.hyperlink_base,
            DwgPropsField::HyperlinkBase
        ),
    ]
    .spacing(6)
    .into()
}

fn summary_field<'a>(
    label: Cow<'static, str>,
    value: &'a str,
    which: DwgPropsField,
) -> Element<'a, Message> {
    labeled_field(
        label,
        value,
        move |edited: String| Message::DwgPropsEdit(which, edited),
        300.0,
    )
}

fn statistics_body(state: &DwgPropsState) -> Element<'_, Message> {
    column![
        read_row(t!("Created"), &state.created),
        read_row(t!("Modified"), &state.modified),
        read_row(t!("Total editing time"), &state.editing_time),
    ]
    .spacing(6)
    .into()
}

fn read_row<'a>(label: Cow<'static, str>, value: &'a str) -> Element<'a, Message> {
    row![
        text(label).size(12).width(Length::Fixed(140.0)),
        crate::ui::read_only::field(value, 12.0, Fill),
    ]
    .spacing(8)
    .align_y(iced::Center)
    .into()
}
