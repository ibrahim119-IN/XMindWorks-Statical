//! The Paste Special dialog (PASTESPEC): the formats the clipboard can be pasted as.
//! The formats and their availability are in `modules::draw::clipboard::paste_special`;
//! what OK does is in `app::commands::paste_special`.

use crate::app::Message;
use crate::modules::draw::clipboard::paste_special::{PasteFormat, PasteSpecialState};
use crate::ui::style::form::{button_style, dialog_button};
use iced::widget::{button, column, row, text, tooltip, Space};
use iced::{Element, Fill};

/// A press in the Paste Special dialog.
#[derive(Debug, Clone)]
pub enum PasteSpecialMsg {
    /// A format row was picked.
    Select(PasteFormat),
    /// OK: paste the selected format.
    Ok,
    /// Cancel: close without pasting.
    Cancel,
}

fn msg(message: PasteSpecialMsg) -> Message {
    Message::PasteSpecial(message)
}

pub fn view<'a>(
    state: &PasteSpecialState,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let rows: Vec<Element<'a, Message>> = PasteFormat::ALL
        .into_iter()
        .map(|format| {
            let mut item = button(text(crate::t!(format.label()).into_owned()).size(13))
                .width(Fill)
                .padding([8, 12])
                .style(button_style(state.selected == Some(format)));
            if state.available(format) {
                item = item.on_press(msg(PasteSpecialMsg::Select(format)));
            }
            match state.unavailable_reason(format) {
                Some(reason) => tooltip(
                    item,
                    text(crate::t!(reason).into_owned()).size(11),
                    tooltip::Position::Bottom,
                )
                .gap(4)
                .into(),
                None => item.into(),
            }
        })
        .collect();
    column![
        text(crate::t!("Paste the clipboard as:").into_owned()).size(13),
        column(rows).spacing(6),
        Space::new().height(Fill),
        row![
            Space::new().width(Fill),
            dialog_button(crate::t!("Cancel"), msg(PasteSpecialMsg::Cancel), false),
            dialog_button(crate::t!("OK"), msg(PasteSpecialMsg::Ok), true),
        ]
        .spacing(8),
    ]
    .spacing(10)
    .padding([12, 14])
    .width(sizing.width)
    .into()
}
