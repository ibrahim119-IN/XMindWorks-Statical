//! Spelling dialog (SPELL): the misspelled word, where it is, its suggestions
//! and the Ignore / Change / Add to Dictionary actions. Pure layout over a
//! snapshot the app builds; the actions are handled by `app::spell_check`.

use crate::app::{FindScope, Message};
use crate::t;
use crate::ui::style::common::muted_style;
use iced::widget::{
    button, column, container, pick_list, row, scrollable, text, text_input, Space,
};
use iced::{Element, Length};
use std::borrow::Cow;
use std::fmt;

/// What the dialog shows. Owned, so the view does not borrow the app.
#[derive(Clone)]
pub struct SpellView {
    pub scope: FindScope,
    /// The misspelled word on screen, if one is left.
    pub word: Option<String>,
    /// Where that word is (for example "Text on layer 0").
    pub location: String,
    pub suggestions: Vec<String>,
    pub replacement: String,
    pub dictionary: String,
    pub status: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct ScopeChoice(FindScope);

impl fmt::Display for ScopeChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let label = match self.0 {
            FindScope::EntireDrawing => t!("Entire drawing"),
            FindScope::CurrentLayout => t!("Current space/layout"),
            FindScope::Selection => t!("Selected objects"),
        };
        f.write_str(&label)
    }
}

const LABEL_W: f32 = 120.0;

fn label<'a>(text_label: Cow<'static, str>) -> Element<'a, Message> {
    container(text(text_label).size(12).style(muted_style))
        .width(LABEL_W)
        .into()
}

fn action<'a>(label: Cow<'static, str>, message: Message, enabled: bool) -> Element<'a, Message> {
    let button = button(text(label).size(12))
        .padding([4, 10])
        .style(button::secondary);
    if enabled {
        button.on_press(message).into()
    } else {
        button.into()
    }
}

/// Build the Spelling dialog for `view`, sized to `sizing`.
pub fn view_window(
    view: SpellView,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'static, Message> {
    let width = sizing.width;
    let has_word = view.word.is_some();

    let scopes = vec![
        ScopeChoice(FindScope::EntireDrawing),
        ScopeChoice(FindScope::CurrentLayout),
        ScopeChoice(FindScope::Selection),
    ];
    let scope_pick = pick_list(
        Some(ScopeChoice(view.scope)),
        scopes,
        |choice: &ScopeChoice| choice.to_string(),
    )
    .on_select(|choice: ScopeChoice| Message::SpellScopeChanged(choice.0))
    .text_size(13)
    .padding([3, 6])
    .width(Length::Fill);

    let word_line: Element<'static, Message> = match view.word {
        Some(word) => text(word).size(16).into(),
        None => text(t!("No misspelled words."))
            .size(13)
            .style(muted_style)
            .into(),
    };

    let suggestions: Element<'static, Message> = if view.suggestions.is_empty() {
        text(t!("No suggestions."))
            .size(12)
            .style(muted_style)
            .into()
    } else {
        let mut list = column![].spacing(2);
        for suggestion in view.suggestions {
            list = list.push(
                button(text(suggestion.clone()).size(12))
                    .width(Length::Fill)
                    .padding([3, 6])
                    .style(button::secondary)
                    .on_press(Message::SpellSuggestionPicked(suggestion)),
            );
        }
        scrollable(list).height(96).width(Length::Fill).into()
    };

    let change_box = text_input("", &view.replacement)
        .on_input(Message::SpellReplacementChanged)
        .on_submit(Message::SpellChange)
        .size(13)
        .padding([4, 6])
        .width(Length::Fill);

    let body = column![
        row![label(t!("Where to check:")), scope_pick]
            .spacing(8)
            .align_y(iced::Center),
        row![label(t!("Dictionary:")), text(view.dictionary).size(12)]
            .spacing(8)
            .align_y(iced::Center),
        Space::new().height(4),
        row![label(t!("Not in dictionary:")), word_line]
            .spacing(8)
            .align_y(iced::Center),
        row![label(t!("Found in:")), text(view.location).size(12)]
            .spacing(8)
            .align_y(iced::Center),
        row![label(t!("Change to:")), change_box]
            .spacing(8)
            .align_y(iced::Center),
        row![label(t!("Suggestions:")), suggestions].spacing(8),
        Space::new().height(6),
        row![
            action(t!("Ignore"), Message::SpellIgnore, has_word),
            action(t!("Ignore All"), Message::SpellIgnoreAll, has_word),
            action(
                t!("Add to Dictionary"),
                Message::SpellAddToDictionary,
                has_word
            ),
        ]
        .spacing(6),
        row![
            action(t!("Change"), Message::SpellChange, has_word),
            action(t!("Change All"), Message::SpellChangeAll, has_word),
            Space::new().width(Length::Fill),
            action(t!("Close"), Message::SpellClose, true),
        ]
        .spacing(6),
        text(view.status).size(12).style(muted_style),
    ]
    .spacing(8);

    container(body).width(width).padding(12).into()
}
