//! Move or Copy dialog of a paper layout tab: AutoCAD's "Before layout" list
//! with "(move to end)" last, and the "Create a copy" checkbox.

use crate::app::Message;
use crate::t;
use crate::ui::style::common::muted_style;
use crate::ui::style::form::hdivider;
use iced::widget::{button, checkbox, column, container, row, scrollable, text, Space};
use iced::{Background, Element, Length, Theme};

/// The Move or Copy request being answered: the layout that moves (or is
/// copied), the layout it goes before (`None`: the end of the tabs), and
/// whether a copy is made instead of moving the layout.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LayoutMoveCopy {
    pub source: String,
    pub before: Option<String>,
    pub copy: bool,
}

impl LayoutMoveCopy {
    /// A request for `source`, moved to the end, with no copy.
    pub fn new(source: String) -> Self {
        Self {
            source,
            before: None,
            copy: false,
        }
    }
}

fn list_item(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme: &Theme, status| {
        if active {
            button::primary(theme, status)
        } else {
            button::subtle(theme, status)
        }
    }
}

/// The dialog body. `layouts` are the paper layouts in tab order.
pub fn view_window<'a>(
    state: &'a LayoutMoveCopy,
    layouts: Vec<String>,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let mut items: Vec<Element<'a, Message>> = layouts
        .into_iter()
        .map(|name| {
            let active = state.before.as_deref() == Some(name.as_str());
            button(text(name.clone()).size(12))
                .on_press(Message::LayoutMoveCopyBefore(Some(name)))
                .style(list_item(active))
                .padding([4, 10])
                .width(Length::Fill)
                .into()
        })
        .collect();
    items.push(
        button(text(t!("(move to end)")).size(12))
            .on_press(Message::LayoutMoveCopyBefore(None))
            .style(list_item(state.before.is_none()))
            .padding([4, 10])
            .width(Length::Fill)
            .into(),
    );

    let list = container(
        scrollable(column(items).spacing(2).width(Length::Fill)).height(Length::Fixed(200.0)),
    )
    .style(container::bordered_box)
    .width(Length::Fill)
    .padding(2);

    let body = column![
        text(t!("Before layout:")).size(10).style(muted_style),
        list,
        checkbox(state.copy)
            .label(t!("Create a copy"))
            .on_toggle(Message::LayoutMoveCopyCopy)
            .size(14),
    ]
    .spacing(8);

    let footer = row![
        Space::new().width(Length::Fill),
        button(text(t!("OK")).size(11))
            .on_press(Message::LayoutMoveCopyOk)
            .style(|theme: &Theme, status| button::primary(theme, status))
            .padding([4, 12]),
        button(text(t!("Cancel")).size(11))
            .on_press(Message::LayoutMoveCopyCancel)
            .style(|theme: &Theme, status| button::secondary(theme, status))
            .padding([4, 12]),
    ]
    .spacing(6);

    container(
        column![body, hdivider(Length::Fill), footer]
            .spacing(10)
            .padding(12),
    )
    .style(|theme: &Theme| container::Style {
        background: Some(Background::Color(theme.palette().background.base.color)),
        ..Default::default()
    })
    .width(sizing.width)
    .height(sizing.height)
    .into()
}
