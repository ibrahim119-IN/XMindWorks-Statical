//! Document tab strip: one tab per open drawing plus the fixed Start tab, the
//! right-click menu for a drawing tab, and the `+` new-tab button. Moved out of
//! `view/mod.rs` without changes beyond indentation.

use super::*;
use iced::widget::column;

// ── Document tab bar ───────────────────────────────────────────────────────

/// Right-click actions for a drawing tab. `ContextMenu` owns opening,
/// cursor-relative placement, boundary clamping, and dismissal.
fn doc_tab_context_menu(
    tab_idx: usize,
    has_current_path: bool,
    has_other_drawings: bool,
) -> Element<'static, Message> {
    const MENU_W: f32 = 210.0;

    let item = |label: &'static str, msg: Option<Message>| -> Element<'static, Message> {
        let enabled = msg.is_some();

        let content = container(text(t!(label)).size(12))
            .padding([4, 12])
            .width(Fill)
            .style(move |theme: &Theme| {
                let palette = theme.palette();

                container::Style {
                    text_color: Some(if enabled {
                        palette.background.base.text
                    } else {
                        palette.background.base.text.scale_alpha(0.42)
                    }),
                    ..Default::default()
                }
            });

        if let Some(msg) = msg {
            mouse_area(content)
                .on_press(msg)
                .interaction(iced::mouse::Interaction::Pointer)
                .into()
        } else {
            content.into()
        }
    };

    let mut menu = column![
        item("Save All", Some(Message::DocTabSaveAll)),
        item("Close All", Some(Message::DocTabCloseAll)),
        item(
            "Close All Other Drawings",
            has_other_drawings.then_some(Message::DocTabCloseOthers(tab_idx)),
        ),
    ];
    if cfg!(not(target_arch = "wasm32")) {
        menu = menu
            .push(item(
                "Copy Full File Path",
                has_current_path.then_some(Message::DocTabCopyFullPath(tab_idx)),
            ))
            .push(item(
                "Open File Location",
                has_current_path.then_some(Message::DocTabOpenFileLocation(tab_idx)),
            ));
    }

    container(menu.spacing(0).width(MENU_W))
        .style(container::bordered_box)
        .padding([4, 0])
        .width(iced::Length::Fixed(MENU_W))
        .into()
}

pub(super) fn doc_tab_bar<'a>(
    tabs: &'a [DocumentTab],
    active_tab: usize,
    hovered_tab: Option<usize>,
) -> Element<'a, Message> {
    // Document tabs live in a flex-wrap flow so they spill onto lower rows when
    // there are more tabs than the width can hold on one line.
    let mut items: Vec<Element<'_, Message>> = Vec::new();
    let drag_targets: std::sync::Arc<[usize]> = tabs
        .iter()
        .enumerate()
        .filter_map(|(idx, tab)| (!tab.is_start).then_some(idx))
        .collect::<Vec<_>>()
        .into();

    for (idx, tab) in tabs.iter().enumerate() {
        let is_active = idx == active_tab;
        let is_hovered = hovered_tab == Some(idx);
        let name = crate::ui::text_util::elide(&tab.tab_display_name(), 24);
        let title_inner: Element<'_, Message> = if tab.dirty {
            row![
                crate::ui::icons::themed_warning(crate::ui::icons::DIRTY_DOT, 14.0),
                text(name).size(12),
            ]
            .spacing(5)
            .align_y(iced::Center)
            .into()
        } else {
            text(name).size(12).into()
        };

        let title_btn = button(title_inner)
            .on_press(Message::TabSwitch(idx))
            .height(Fill)
            .padding([5, 14])
            .style(move |theme: &Theme, _status| {
                let palette = theme.palette();
                button::Style {
                    background: None,
                    text_color: if is_active {
                        palette.primary.weak.text
                    } else if is_hovered {
                        palette.background.weak.text
                    } else {
                        palette.background.base.text.scale_alpha(0.72)
                    },
                    border: Border::default(),
                    shadow: iced::Shadow::default(),
                    snap: false,
                }
            });
        let title_btn: Element<'_, Message> = if tab.is_start {
            title_btn.into()
        } else {
            crate::ui::wrap_bar::ReorderTab::document(idx, drag_targets.clone(), title_btn).into()
        };

        // Start tab is fixed — no close button. Every other tab gets a close.
        let row_inner: Row<'_, Message> = if tab.is_start {
            row![title_btn].spacing(0).align_y(iced::Center)
        } else {
            let close_btn = button(text("×").size(12))
                .on_press(Message::TabClose(tab.id))
                .height(Fill)
                .padding([5, 9])
                .style(move |theme: &Theme, status| {
                    let palette = theme.palette();
                    button::Style {
                        background: matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        )
                        .then_some(Background::Color(palette.warning.weak.color)),
                        text_color: if matches!(
                            status,
                            button::Status::Hovered | button::Status::Pressed
                        ) {
                            palette.warning.weak.text
                        } else if is_active {
                            palette.primary.weak.text
                        } else if is_hovered {
                            palette.background.weak.text
                        } else {
                            palette.background.base.text.scale_alpha(0.72)
                        },
                        border: Border::default(),
                        shadow: iced::Shadow::default(),
                        snap: false,
                    }
                });
            row![title_btn, close_btn]
                .spacing(0)
                .height(Fill)
                .align_y(iced::Center)
        };

        let tab_container = container(row_inner)
            .height(iced::Length::Fixed(28.0))
            .style(move |theme: &Theme| {
                let palette = theme.palette();
                let background = if is_active {
                    palette.primary.weak.color
                } else if is_hovered {
                    palette.background.weak.color
                } else {
                    palette.background.base.color
                };
                container::Style {
                    background: Some(Background::Color(background)),
                    border: Border {
                        color: if is_active {
                            palette.primary.base.color
                        } else {
                            palette.background.neutral.color
                        },
                        width: 1.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                }
            });

        let tab_element: Element<'_, Message> = if tab.is_start {
            tab_container.into()
        } else {
            let has_current_path = tab.current_path.is_some();
            let has_other_drawings = drag_targets.len() > 1;
            let tab_target: Element<'_, Message> = if let Some(path) = &tab.current_path {
                iced::widget::tooltip(
                    tab_container,
                    container(text(path.to_string_lossy().into_owned()).size(11))
                        .style(container::bordered_box)
                        .padding([4, 8]),
                    iced::widget::tooltip::Position::Bottom,
                )
                .gap(4)
                .into()
            } else {
                tab_container.into()
            };
            crate::ui::wrap_bar::PosReport::owned(
                format!("DOC_TAB:{idx}"),
                ContextMenu::new(tab_target, move || {
                    doc_tab_context_menu(idx, has_current_path, has_other_drawings)
                }),
            )
            .into()
        };
        items.push(
            mouse_area(tab_element)
                .on_enter(Message::DocTabHover(Some(idx)))
                .on_exit(Message::DocTabHover(None))
                .into(),
        );
    }

    let new_btn = button(text("+").size(14))
        .on_press(Message::TabNew)
        .height(iced::Length::Fixed(28.0))
        .padding([4, 8])
        .style(|theme: &Theme, status| {
            let palette = theme.palette();
            let hovered = matches!(status, button::Status::Hovered | button::Status::Pressed);
            button::Style {
                background: Some(Background::Color(if hovered {
                    palette.background.weak.color
                } else {
                    palette.background.base.color
                })),
                text_color: palette.background.base.text,
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 3.0.into(),
                },
                shadow: iced::Shadow::default(),
                snap: false,
            }
        });

    items.push(
        container(new_btn)
            .padding(iced::Padding {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 2.0,
            })
            .into(),
    );

    container(
        Row::with_children(items)
            .spacing(0.0)
            .align_y(iced::Center)
            .wrap()
            .vertical_spacing(2.0),
    )
    .style(|theme: &Theme| container::Style {
        background: Some(Background::Color(theme.palette().background.base.color)),
        border: Border {
            color: theme.palette().background.neutral.color,
            width: 1.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    })
    .width(Fill)
    .padding([2, 2])
    .into()
}
