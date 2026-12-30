//! Reference Manager help window: how the manager works on the web build
//! (read-only list, disabled mutations, no previews) and where to report
//! issues. Rendered as a modal like About/DSettings so the text gets a
//! proper window width — an anchored toolbar dropdown squeezed it into an
//! unreadable sliver.

use crate::app::Message;
use crate::ui::style::common::muted_style;
use crate::ui::style::form::dialog_button;
use iced::widget::{column, container, row, text, Space};
use iced::{Background, Element, Fill, Length, Theme};

/// GitHub issues page linked from the help window, so web users can report
/// missing or broken behavior where it will be seen.
pub const XREF_ISSUES_URL: &str = "https://github.com/HakanSeven12/OpenCADStudio/issues";

pub fn view_window(sizing: crate::ui::modal::ModalSizing) -> Element<'static, Message> {
    // Fixed window width: paragraphs wrap against this instead of the
    // toolbar, which is what made the dropdown unreadable.
    let body_w = Length::Fixed(460.0);
    let para = |label: String| -> Element<'static, Message> {
        text(label).size(12).width(Fill).into()
    };

    let intro = para(crate::t!("How the Reference Manager works on web").into_owned());
    let list = para(
        crate::t!(
            "This panel lists the drawing's references read-only: status, type, size, date and saved path, plus the Details pane. Select rows to inspect them; List and Tree switch the presentation."
        )
        .into_owned(),
    );
    let limits = para(
        crate::t!(
            "Attach, Refresh and Change Path stay disabled here: the web build has no filesystem access and no native file pickers, so references can be neither added, reloaded nor repathed — and previews stay unavailable. Nested references are read-only on every platform, and relative paths need the drawing saved first."
        )
        .into_owned(),
    );
    let report_hint = para(
        crate::t!(
            "Hit something broken or missing? Report it on the GitHub issues page so it can be fixed."
        )
        .into_owned(),
    );

    // The issues page is an upstream surface: its hint and button are left out
    // while those are hidden (brand.rs).
    let issues_visible = crate::brand::UPSTREAM_SERVICES_VISIBLE;
    let mut action_items = row![Space::new().width(Fill)]
        .spacing(8)
        .align_y(iced::Center);
    if issues_visible {
        action_items = action_items.push(dialog_button(
            crate::t!("Report an issue"),
            Message::OpenUrl(XREF_ISSUES_URL.to_string()),
            true,
        ));
    }
    action_items = action_items.push(dialog_button(
        crate::t!("Close"),
        Message::CloseModal,
        false,
    ));
    let action_row: Element<'static, Message> = action_items.into();

    let mut body: Vec<Element<'static, Message>> = vec![
        text(crate::t!("Reference Manager — Web").into_owned())
            .size(14)
            .into(),
        text(crate::t!("EXTERNALREFERENCES on the web build").into_owned())
            .size(11)
            .style(muted_style)
            .into(),
        intro,
        list,
        limits,
    ];
    if issues_visible {
        body.push(report_hint);
    }
    body.push(Space::new().height(4).into());
    body.push(action_row);
    let content = column(body).spacing(10).padding(16).width(body_w);

    container(content)
        .width(sizing.width)
        .height(sizing.height)
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(
                theme.palette().background.base.color,
            )),
            ..Default::default()
        })
        .into()
}

#[cfg(test)]
mod tests {
    #[test]
    fn issues_url_points_at_github_issues() {
        assert!(super::XREF_ISSUES_URL.starts_with("https://github.com/"));
        assert!(super::XREF_ISSUES_URL.contains("/issues"));
    }

    /// While the upstream surfaces are hidden, the window offers no issues
    /// page: neither the hint nor the report button is laid out, and Close
    /// stays.
    #[test]
    fn hidden_issues_page_is_not_offered() {
        let element = super::view_window(crate::ui::modal::ModalSizing::INTRINSIC);
        let mut ui = iced_test::simulator::Simulator::with_size(
            iced_test::core::Settings::default(),
            iced::Size::new(900.0, 700.0),
            element,
        );
        assert!(ui.find("Report an issue").is_err());
        assert!(ui
            .find("Hit something broken or missing? Report it on the GitHub issues page so it can be fixed.")
            .is_err());
        assert!(ui.find("Close").is_ok());
    }
}
