// Missing SHX Files task dialog — shown after a drawing opens with `.shx` fonts
// that neither the drawing's folder, the Support File Search Path nor the fonts
// bundled with the application provide. Like AutoCAD it offers two choices: a
// replacement font file for the session, or carrying on with the substitute
// named by FONTALT.

use crate::app::Message;
use crate::ui::style::form::dialog_button_styled_opt;
use iced::widget::{button, column, container, row, scrollable, text, Space};
use iced::{Element, Fill, Length, Shrink, Theme};

fn muted_style(theme: &Theme) -> text::Style {
    text::Style {
        color: Some(theme.palette().background.weak.text),
    }
}

/// Font size of a listed name, and the line box it takes.
const NAME_SIZE: f32 = 12.0;
const NAME_LINE: f32 = 16.0;
/// Space between two listed names.
const NAME_GAP: f32 = 2.0;
/// Padding above and below the list box.
const LIST_PAD: u16 = 10;
/// The most names listed before the list scrolls.
const MAX_LISTED_NAMES: usize = 8;

/// Height of the names list box for `names` missing fonts: one line for each
/// name, at least one, and at most `MAX_LISTED_NAMES` lines. A list that fits
/// has no scrollbar; a longer one scrolls.
pub fn list_height(names: usize) -> f32 {
    let lines = names.clamp(1, MAX_LISTED_NAMES) as f32;
    lines * NAME_LINE + (lines - 1.0) * NAME_GAP + 2.0 * f32::from(LIST_PAD)
}

/// The dialog: the missing SHX names, the two choices and what each does.
pub fn view_window<'a>(
    fonts: &'a [String],
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let content_width = if matches!(sizing.width, Length::Fill) {
        Fill
    } else {
        Shrink
    };
    let listed: Vec<Element<'a, Message>> = fonts
        .iter()
        .map(|name| text(format!("  {name}")).size(NAME_SIZE).into())
        .collect();
    let actions = row![
        Space::new().width(content_width),
        dialog_button_styled_opt(
            crate::t!("Ignore the missing SHX files and continue"),
            Some(Message::MissingFontsDismiss),
            button::secondary,
        ),
        dialog_button_styled_opt(
            crate::t!("Specify a replacement for the missing SHX files"),
            Some(Message::MissingFontsReplace),
            button::primary,
        ),
    ]
    .spacing(8);

    container(
        column![
            text(crate::t!("Missing SHX Files")).size(20),
            text(crate::t!(
                "This drawing uses SHX fonts that are not in the drawing's folder, the Support File Search Path or the fonts bundled with the application:"
            ))
            .size(11)
            .style(muted_style),
            container(scrollable(column(listed).spacing(NAME_GAP)).height(Fill))
                .padding([LIST_PAD, 12])
                .width(content_width)
                .height(Length::Fixed(list_height(fonts.len())))
                .style(container::bordered_box),
            text(crate::t!(
                "Text in a missing font is drawn with the substitute font FONTALT names (simplex.shx by default). A replacement font is used for the missing fonts for this session."
            ))
            .size(11)
            .style(muted_style),
            actions,
        ]
        .spacing(10)
        .width(sizing.width)
        .height(sizing.height),
    )
    .padding([12, 16])
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One name is one whole line inside the list box, so it is never clipped.
    #[test]
    fn a_single_name_gets_its_whole_line() {
        assert!(list_height(1) >= NAME_LINE + 2.0 * f32::from(LIST_PAD));
    }

    /// The list grows one line per name, and stops growing at the cap, where it
    /// scrolls instead.
    #[test]
    fn the_list_grows_one_line_per_name_until_the_cap() {
        assert_eq!(list_height(2) - list_height(1), NAME_LINE + NAME_GAP);
        assert!(list_height(MAX_LISTED_NAMES) > list_height(1));
        assert_eq!(list_height(MAX_LISTED_NAMES + 1), list_height(MAX_LISTED_NAMES));
    }
}
