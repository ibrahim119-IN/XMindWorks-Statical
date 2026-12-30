use crate::app::{FindReplaceState, FindScope, Message};
use crate::t;
use crate::ui::style::form::{dialog_button, dialog_button_styled_opt};
use iced::widget::{button, checkbox, column, pick_list, row, text, text_input, Space};
use iced::{Element, Fill, Length, Shrink};
use std::fmt;

pub const FIND_INPUT_ID: &str = "find-replace-search";

/// One entry of the Search in pick list.
#[derive(Clone, Copy, PartialEq, Eq)]
struct ScopeChoice(FindScope);

impl ScopeChoice {
    const ALL: [ScopeChoice; 3] = [
        ScopeChoice(FindScope::EntireDrawing),
        ScopeChoice(FindScope::CurrentLayout),
        ScopeChoice(FindScope::Selection),
    ];
}

impl fmt::Display for ScopeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.0 {
            FindScope::EntireDrawing => t!("Entire drawing"),
            FindScope::CurrentLayout => t!("Current layout"),
            FindScope::Selection => t!("Selected objects"),
        };
        f.write_str(&label)
    }
}

pub(crate) fn view_window<'a>(
    state: &'a FindReplaceState,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let field_width = if matches!(sizing.width, Length::Fill) {
        Fill
    } else {
        Shrink
    };
    let find_input = text_input("", &state.search)
        .id(iced::widget::Id::new(FIND_INPUT_ID))
        .on_input(Message::FindReplaceSearchChanged)
        .on_submit(Message::FindReplaceNext)
        .padding([6, 8])
        .size(13);
    let replacement_input = text_input("", &state.replacement)
        .on_input(Message::FindReplaceReplacementChanged)
        .padding([6, 8])
        .size(13);
    let scope = pick_list(
        Some(ScopeChoice(state.scope)),
        ScopeChoice::ALL,
        |value: &ScopeChoice| value.to_string(),
    )
    .on_select(|choice: ScopeChoice| Message::FindReplaceScopeChanged(choice.0))
    .text_size(12)
    .width(field_width);
    let option = |label: &'static str, on: bool, change: fn(bool) -> Message| {
        row![
            checkbox(on).on_toggle(change).size(14),
            text(t!(label)).size(12),
        ]
        .spacing(4)
        .align_y(iced::Center)
    };

    let enabled = !state.search.trim().is_empty();

    column![
        row![
            text(t!("Find:")).size(12).width(90),
            find_input.width(field_width),
        ]
        .spacing(8)
        .align_y(iced::Center),
        row![
            text(t!("Replace with:")).size(12).width(90),
            replacement_input.width(field_width),
        ]
        .spacing(8)
        .align_y(iced::Center),
        row![text(t!("Search in:")).size(12).width(90), scope]
            .spacing(8)
            .align_y(iced::Center),
        row![
            option("Match case", state.match_case, Message::FindReplaceMatchCaseChanged),
            option(
                "Find whole words only",
                state.whole_word,
                Message::FindReplaceWholeWordChanged,
            ),
            option(
                "Use wildcards",
                state.wildcards,
                Message::FindReplaceWildcardsChanged,
            ),
        ]
        .spacing(16),
        text(t!(
            "Searches text, MText, dimension text, multileader text, table cells, attribute definitions and block attribute values."
        ))
        .size(11),
        text(state.status.as_str()).size(11),
        row![
            Space::new().width(field_width),
            dialog_button(t!("Close"), Message::CloseModal, false),
            dialog_button_styled_opt(
                t!("Replace"),
                enabled.then_some(Message::FindReplaceOne),
                button::secondary,
            ),
            dialog_button_styled_opt(
                t!("Replace All"),
                enabled.then_some(Message::FindReplaceAll),
                button::danger,
            ),
            dialog_button_styled_opt(
                t!("Find Next"),
                enabled.then_some(Message::FindReplaceNext),
                button::primary,
            ),
        ]
        .spacing(8)
        .align_y(iced::Center),
    ]
    .spacing(10)
    .padding(12)
    .width(sizing.width)
    .height(sizing.height)
    .into()
}
