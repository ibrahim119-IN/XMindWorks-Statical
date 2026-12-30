//! The Start tab: the welcome page shown in place of the drawing viewport.
//! Left: the ways to begin a drawing and the app's own actions. Centre: recent
//! files. Right, only while the upstream online services are on: the tutorial
//! videos and discussions.

use super::super::StartSection;
use super::*;
use iced::widget::column;

/// Width of the actions column on the left of the Start page.
const ACTIONS_W: f32 = 260.0;
/// Width of the learning panels on the right, when they are shown.
const SIDE_PANEL_W: f32 = 280.0;
/// The narrowest the recent-files column may get before the page uses tabs.
const RECENT_MIN_W: f32 = 320.0;
/// Gap between the Start page's columns.
const COLUMN_GAP: f32 = 16.0;

/// Wraps `panel` in a column+row of `Space` widgets so it sits at
/// canvas-relative coordinates `(anchor.x, anchor.y)`. `panel` is wrapped
/// in `iced::widget::opaque` so mouse events on the panel itself do not
/// fall through to the viewport mouse area underneath; outside-click
/// dismissal is the caller's responsibility (handled via `ViewportLeftPress`
/// in `update.rs`, identical to how the multi-functional grip popup is
/// dismissed). Pushed into `viewport_stack` so the anchor is interpreted
/// in canvas-relative space, not window-relative.
// ── Start / Welcome page ──────────────────────────────────────────────────
//
// Renders in place of the model-space viewport when the active tab is the
// fixed Start tab (`DocumentTab::is_start`). English-only by design — this
// is the public welcome screen and stays consistent across locales.
//
fn start_muted_style(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(theme.palette().background.base.text.scale_alpha(0.68)),
    }
}

fn start_primary_style(theme: &Theme) -> iced::widget::text::Style {
    iced::widget::text::Style {
        color: Some(theme.palette().primary.base.color),
    }
}

/// The Start page's request for a panel's online content. Nothing is fetched
/// from the internet until the person asks here (or turns the setting on).
fn start_load_button<'a>() -> Element<'a, Message> {
    mouse_area(
        container(text(crate::tr!("start", "load-online")).size(12))
            .padding([6, 10])
            .width(Fill)
            .center_x(Fill)
            .style(|theme: &Theme| {
                let palette = theme.palette();
                container::Style {
                    background: Some(Background::Color(palette.background.base.color)),
                    border: Border {
                        color: palette.background.neutral.color,
                        width: 1.0,
                        radius: 6.0.into(),
                    },
                    ..Default::default()
                }
            }),
    )
    .interaction(iced::mouse::Interaction::Pointer)
    .on_press(Message::StartOnlineContentRequested)
    .into()
}

const START_ACTION_RADIUS: f32 = 6.0;

fn start_action_shape(mut style: button::Style) -> button::Style {
    style.border.radius = START_ACTION_RADIUS.into();
    style
}

/// A plain outlined action. Its border is the theme's neutral edge; a disabled
/// one keeps its colours but dims its text.
fn start_outline_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.palette();
    let pair = match status {
        button::Status::Hovered => palette.background.strong,
        _ => palette.background.weak,
    };
    let text_color = match status {
        button::Status::Disabled => pair.text.scale_alpha(0.45),
        _ => pair.text,
    };
    start_action_shape(button::Style {
        background: Some(Background::Color(pair.color)),
        text_color,
        border: Border {
            color: palette.background.neutral.color,
            width: 1.0,
            ..Default::default()
        },
        ..Default::default()
    })
}

/// A Start link. Its border is the active theme's accent, so it follows the
/// theme like every other primary colour on the page.
fn start_accent_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.palette();
    let pair = match status {
        button::Status::Hovered => palette.background.strong,
        _ => palette.background.weak,
    };
    start_action_shape(button::Style {
        background: Some(Background::Color(pair.color)),
        text_color: pair.text,
        border: Border {
            color: palette.primary.base.color,
            width: 1.0,
            ..Default::default()
        },
        ..Default::default()
    })
}

/// One half of the split New action: the outline style, with the outer
/// corners rounded.
fn start_split_style(theme: &Theme, status: button::Status, left_half: bool) -> button::Style {
    let mut style = start_outline_style(theme, status);
    let r = START_ACTION_RADIUS;
    style.border.radius = if left_half {
        iced::border::Radius {
            top_left: r,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: r,
        }
    } else {
        iced::border::Radius {
            top_left: 0.0,
            top_right: r,
            bottom_right: r,
            bottom_left: 0.0,
        }
    };
    style
}

/// A Start button for an action the page owns. `None` leaves it disabled.
fn start_action_button<'a>(
    label: impl Into<String>,
    id: &'static str,
    on_press: Option<Message>,
) -> Element<'a, Message> {
    let label: String = label.into();
    container(
        button(text(label).size(14))
            .on_press_maybe(on_press)
            .padding([10, 22])
            .width(iced::Length::Fill)
            .height(iced::Length::Fixed(40.0))
            .style(start_outline_style),
    )
    .id(iced::widget::Id::new(id))
    .width(iced::Length::Fill)
    .into()
}

/// A Start button that runs an existing command. The Start gate decides what
/// may run on this tab, so a command it refuses is shown disabled, as the
/// ribbon dims the tools it refuses.
fn start_command_button<'a>(
    label: impl Into<String>,
    id: &'static str,
    command: &'static str,
) -> Element<'a, Message> {
    let on_press = crate::app::commands::start_allowed(command).then(|| Message::RibbonToolClick {
        tool_id: command.to_string(),
        event: crate::modules::ModuleEvent::Command(command.to_string()),
    });
    start_action_button(label, id, on_press)
}

/// "New" as a split action: the main half starts a new drawing as before, the
/// arrow runs the NEW command, which asks for a template first.
fn start_new_split<'a>() -> Element<'a, Message> {
    let new_drawing = button(text(crate::tr!("start", "new-drawing")).size(14))
        .on_press(Message::TabNew)
        .padding([10, 22])
        .width(iced::Length::Fill)
        .height(iced::Length::Fixed(40.0))
        .style(|theme: &Theme, status| start_split_style(theme, status, true));
    let template = button(crate::ui::icons::themed_arrow_down::<Message>(10.0))
        .on_press(Message::RibbonToolClick {
            tool_id: "NEW".to_string(),
            event: crate::modules::ModuleEvent::Command("NEW".to_string()),
        })
        .padding([10, 12])
        .height(iced::Length::Fixed(40.0))
        .style(|theme: &Theme, status| start_split_style(theme, status, false));
    row![
        container(new_drawing)
            .id(iced::widget::Id::new("start-new-drawing"))
            .width(iced::Length::Fill),
        container(template).id(iced::widget::Id::new("start-new-template")),
    ]
    .width(iced::Length::Fill)
    .into()
}

/// The Start page's left column: the product name, the ways to begin a drawing
/// and the app's own actions. While the upstream services are on, their links
/// follow at its foot.
fn start_actions<'a>(upstream: bool) -> Element<'a, Message> {
    let mut actions = column![
        text(crate::brand::PRODUCT_NAME)
            .size(40)
            .style(start_primary_style),
        Space::new().height(iced::Length::Fixed(22.0)),
        start_new_split(),
        start_action_button(
            crate::tr!("start", "open-file"),
            "start-open-file",
            Some(Message::OpenFile),
        ),
        start_command_button(
            crate::t!("Open Sheet Set"),
            "start-open-sheet-set",
            "OPENSHEETSET",
        ),
        start_command_button(crate::t!("Recover"), "start-recover", "RECOVER"),
        Space::new().height(iced::Length::Fixed(14.0)),
        start_action_button(
            crate::tr!("action", "options"),
            "start-options",
            Some(Message::OptionsOpen),
        ),
        start_action_button(
            crate::tr!("action", "plugins"),
            "start-plugins",
            Some(Message::PluginManagerOpen),
        ),
    ]
    .spacing(10)
    .width(iced::Length::Fixed(ACTIONS_W));

    if upstream {
        // Send Feedback opens the upstream issues page, so it goes with the rest.
        actions = actions.push(start_action_button(
            crate::tr!("start", "send-feedback"),
            "start-send-feedback",
            Some(Message::RibbonToolClick {
                tool_id: "REPORT".to_string(),
                event: crate::modules::ModuleEvent::Command("REPORT".to_string()),
            }),
        ));
        // The web build is already in the browser, so only the desktop offers a
        // link to the web version. Filled with the active theme's primary colour.
        #[cfg(not(target_arch = "wasm32"))]
        {
            actions = actions.push(
                button(text(crate::t!("OCS Web")).size(14))
                    .on_press(Message::RibbonToolClick {
                        tool_id: "WEBVERSION".to_string(),
                        event: crate::modules::ModuleEvent::Command("WEBVERSION".to_string()),
                    })
                    .padding([10, 22])
                    .width(iced::Length::Fill)
                    .style(|theme: &Theme, status| {
                        start_action_shape(button::primary(theme, status))
                    }),
            );
        }
        #[cfg(target_arch = "wasm32")]
        {
            actions = actions.push(
                button(text(crate::t!("OCS Desktop")).size(14))
                    .on_press(Message::OpenUrl(
                        "https://github.com/HakanSeven12/OpenCADStudio/releases/latest".to_string(),
                    ))
                    .padding([10, 22])
                    .width(iced::Length::Fill)
                    .style(|theme: &Theme, status| {
                        start_action_shape(button::primary(theme, status))
                    }),
            );
        }

        let reddit_btn = button(
            row![
                iced::widget::svg(iced::widget::svg::Handle::from_memory(include_bytes!(
                    "../../../assets/icons/reddit.svg"
                )))
                .width(20)
                .height(20),
                text("r/OpenCADStudio").size(14),
            ]
            .spacing(7)
            .align_y(iced::Center),
        )
        .on_press(Message::OpenUrl(
            "https://www.reddit.com/r/OpenCADStudio/".to_string(),
        ))
        .padding([10, 22])
        .width(iced::Length::Fill)
        .style(start_accent_style);

        let sponsors = column![
            text(crate::tr!("start", "sponsors")).size(15),
            mouse_area(
                container(
                    iced::widget::svg(iced::widget::svg::Handle::from_memory(include_bytes!(
                        "../../../assets/sponsors/openaec-logo-dark-on-light.svg"
                    )))
                    .width(Fill)
                    .height(iced::Length::Fixed(120.0))
                    .content_fit(iced::ContentFit::Contain),
                )
                .width(Fill.max(300.0)),
            )
            .interaction(iced::mouse::Interaction::Pointer)
            .on_press(Message::OpenUrl("https://open-aec.com/".to_string())),
        ]
        .spacing(10)
        .align_x(iced::alignment::Horizontal::Center)
        .width(Fill);

        actions = actions
            .push(Space::new().height(iced::Length::Fixed(14.0)))
            .push(reddit_btn)
            .push(sponsors);
    }

    iced::widget::scrollable(actions)
        .width(iced::Length::Fixed(ACTIONS_W))
        .height(Fill)
        .into()
}

pub(super) fn start_page_view<'a>(
    videos: &'a [crate::videos::VideoEntry],
    videos_loading: bool,
    video_thumbs: &'a std::collections::HashMap<String, iced::widget::image::Handle>,
    discussions: &'a [crate::discussions::DiscussionEntry],
    discussions_loading: bool,
    recents: &'a [std::path::PathBuf],
    thumbs: &'a std::collections::HashMap<std::path::PathBuf, Option<iced::widget::image::Handle>>,
    recent_limit: usize,
    recent_limit_input: &'a str,
    // The old Start page measured its button rows into this. The actions column
    // now has a fixed width, so nothing reads it; the caller still passes it.
    _action_width_out: std::sync::Arc<std::sync::atomic::AtomicU32>,
    active: StartSection,
) -> Element<'a, Message> {
    responsive(move |size| {
        start_page_content(
            videos,
            videos_loading,
            video_thumbs,
            discussions,
            discussions_loading,
            recents,
            thumbs,
            recent_limit,
            recent_limit_input,
            size.width,
            crate::brand::UPSTREAM_SERVICES_VISIBLE,
            active,
        )
    })
    .into()
}

fn start_page_content<'a>(
    videos: &'a [crate::videos::VideoEntry],
    videos_loading: bool,
    video_thumbs: &'a std::collections::HashMap<String, iced::widget::image::Handle>,
    discussions: &'a [crate::discussions::DiscussionEntry],
    discussions_loading: bool,
    recents: &'a [std::path::PathBuf],
    thumbs: &'a std::collections::HashMap<std::path::PathBuf, Option<iced::widget::image::Handle>>,
    recent_limit: usize,
    recent_limit_input: &'a str,
    avail_w: f32,
    upstream: bool,
    active: StartSection,
) -> Element<'a, Message> {
    let panel_w = SIDE_PANEL_W;
    const VIDEO_PANEL_PADDING: f32 = 16.0;
    const VIDEO_SCROLL_GUTTER: f32 = 14.0;

    // Three columns (actions, recent files, learning panels) when the learning
    // panels are on and there is room; two (actions, recent files) otherwise;
    // narrower than that, one section at a time behind a tab bar.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum StartLayout {
        ThreeColumns,
        TwoColumns,
        Tabs,
    }
    let avail = (avail_w - 16.0).max(0.0); // minus the page's l/r padding
    let start_layout =
        if upstream && avail >= ACTIONS_W + RECENT_MIN_W + SIDE_PANEL_W + 2.0 * COLUMN_GAP {
            StartLayout::ThreeColumns
        } else if !upstream && avail >= ACTIONS_W + RECENT_MIN_W + COLUMN_GAP {
            StartLayout::TwoColumns
        } else {
            StartLayout::Tabs
        };

    let actions = start_actions(upstream);
    let recent = recent_files_panel(
        recents,
        thumbs,
        recent_limit,
        recent_limit_input,
        iced::Length::Fill,
    );

    // Tutorial-videos rail: the official playlist, fetched at boot (cached on
    // disk) — thumbnail card + title per video, click opens the browser.
    let videos_panel: Element<'a, Message> = {
        // Derive the 16:9 cover box from the actual shared list width so the
        // whole thumbnail remains visible when that width changes.
        let thumb_h = (panel_w - VIDEO_PANEL_PADDING * 2.0 - VIDEO_SCROLL_GUTTER) * 9.0 / 16.0;
        let mut list = column![text(crate::tr!("start", "tutorials")).size(15)]
            .spacing(10)
            .width(Fill)
            // Keep the scrollbar off the thumbnails.
            .padding(iced::Padding {
                right: VIDEO_SCROLL_GUTTER,
                ..iced::Padding::ZERO
            });
        for v in videos {
            let mut card = column![].spacing(6).width(Fill);
            if let Some(handle) = video_thumbs.get(&v.id) {
                card = card.push(
                    container(
                        iced::widget::image(handle.clone())
                            .width(Fill)
                            .height(iced::Length::Fixed(thumb_h))
                            .content_fit(iced::ContentFit::Contain),
                    )
                    .width(Fill)
                    .height(iced::Length::Fixed(thumb_h))
                    .style(|theme: &Theme| container::Style {
                        border: Border {
                            color: theme.palette().background.neutral.color,
                            width: 1.0,
                            radius: 6.0.into(),
                        },
                        ..Default::default()
                    })
                    .clip(true),
                );
            }
            card = card.push(text(v.title.clone()).size(12).style(start_muted_style));
            list = list.push(
                mouse_area(card)
                    .interaction(iced::mouse::Interaction::Pointer)
                    .on_press(Message::OpenUrl(crate::videos::watch_url(&v.id))),
            );
        }
        if videos.is_empty() {
            let note = if videos_loading {
                crate::tr!("start", "loading-videos")
            } else {
                crate::tr!("start", "videos-online")
            };
            list = list.push(text(note).size(12).style(start_muted_style));
        }
        let playlist_btn = mouse_area(
            container(text(crate::tr!("start", "open-playlist")).size(12))
                .padding([6, 10])
                .width(Fill)
                .center_x(Fill)
                .style(|theme: &Theme| {
                    let pair = theme.palette().danger.base;
                    container::Style {
                        background: Some(Background::Color(pair.color)),
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: 6.0.into(),
                        },
                        text_color: Some(pair.text),
                        ..Default::default()
                    }
                }),
        )
        .interaction(iced::mouse::Interaction::Pointer)
        .on_press(Message::OpenUrl(crate::videos::PLAYLIST_URL.to_string()));
        container(column![
            iced::widget::scrollable(list).height(Fill),
            Space::new().height(iced::Length::Fixed(12.0)),
            start_load_button(),
            Space::new().height(iced::Length::Fixed(8.0)),
            playlist_btn,
        ])
        .width(Fill)
        .height(Fill)
        .padding(VIDEO_PANEL_PADDING)
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
    };

    // GitHub Discussions rail. Native builds refresh from GitHub's public feed;
    // web builds read the CI-generated snapshot. Both sources mark pinned
    // discussions and sort them before the rest of the list.
    let discussions_panel: Element<'a, Message> = {
        let mut list = column![text(crate::tr!("start", "discussions")).size(15)]
            .spacing(8)
            .width(Fill);
        for discussion in discussions {
            let mut meta = iced::widget::row![text(format!("#{}", discussion.number))
                .size(10)
                .style(start_muted_style),]
            .spacing(6)
            .align_y(iced::Center);
            if discussion.pinned {
                meta = meta.push(
                    text(crate::tr!("start", "pinned"))
                        .size(10)
                        .style(start_primary_style),
                );
            }
            if !discussion.author.is_empty() {
                meta = meta.push(
                    text(format!("@{}", discussion.author))
                        .size(10)
                        .style(start_muted_style),
                );
            }
            let card =
                container(column![text(discussion.title.clone()).size(12), meta,].spacing(4))
                    .padding([8, 10])
                    .width(Fill)
                    .style(|theme: &Theme| {
                        let palette = theme.palette();
                        container::Style {
                            background: Some(Background::Color(
                                palette.background.base.color.scale_alpha(0.42),
                            )),
                            border: Border {
                                color: palette.background.neutral.color,
                                width: 1.0,
                                radius: 6.0.into(),
                            },
                            ..Default::default()
                        }
                    });
            list = list.push(
                mouse_area(card)
                    .interaction(iced::mouse::Interaction::Pointer)
                    .on_press(Message::OpenUrl(discussion.url.clone())),
            );
        }
        if discussions.is_empty() {
            let note = if discussions_loading {
                crate::tr!("start", "loading-discussions")
            } else {
                crate::tr!("start", "discussions-online")
            };
            list = list.push(text(note).size(12).style(start_muted_style));
        }
        let open_btn = mouse_area(
            container(text(crate::tr!("start", "open-discussions")).size(12))
                .padding([6, 10])
                .width(Fill)
                .center_x(Fill)
                .style(|theme: &Theme| {
                    let pair = theme.palette().primary.base;
                    container::Style {
                        background: Some(Background::Color(pair.color)),
                        border: Border {
                            color: Color::TRANSPARENT,
                            width: 0.0,
                            radius: 6.0.into(),
                        },
                        text_color: Some(pair.text),
                        ..Default::default()
                    }
                }),
        )
        .interaction(iced::mouse::Interaction::Pointer)
        .on_press(Message::OpenUrl(
            crate::discussions::DISCUSSIONS_URL.to_string(),
        ));
        container(column![
            iced::widget::scrollable(list).height(Fill),
            Space::new().height(iced::Length::Fixed(12.0)),
            start_load_button(),
            Space::new().height(iced::Length::Fixed(8.0)),
            open_btn,
        ])
        .width(Fill)
        .height(Fill)
        .padding(16)
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 8.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
    };

    let body: Element<'a, Message> = match start_layout {
        StartLayout::ThreeColumns => {
            let learning = column![videos_panel, discussions_panel]
                .spacing(COLUMN_GAP)
                .width(iced::Length::Fixed(SIDE_PANEL_W))
                .height(Fill);
            row![actions, recent, learning]
                .spacing(COLUMN_GAP)
                .height(Fill)
                .into()
        }
        StartLayout::TwoColumns => row![actions, recent]
            .spacing(COLUMN_GAP)
            .height(Fill)
            .into(),
        StartLayout::Tabs => {
            let tab_btn = |label: String, section: StartSection| {
                let is_active = active == section;
                button(text(label).size(14))
                    .on_press(Message::StartSectionSelect(section))
                    .padding([8, 18])
                    .style(move |theme: &Theme, status| {
                        let palette = theme.palette();
                        let pair = match (is_active, status) {
                            (true, _) => Some(palette.primary.weak),
                            (false, button::Status::Hovered) => Some(palette.background.strong),
                            _ => None,
                        };
                        button::Style {
                            background: pair.map(|p| Background::Color(p.color)),
                            text_color: pair
                                .map(|p| p.text)
                                .unwrap_or(palette.background.base.text.scale_alpha(0.68)),
                            border: Border {
                                color: if is_active {
                                    palette.primary.base.color
                                } else {
                                    Color::TRANSPARENT
                                },
                                width: if is_active { 1.0 } else { 0.0 },
                                radius: 6.0.into(),
                            },
                            ..Default::default()
                        }
                    })
            };
            // The learning panels appear as tabs only while they are on.
            let mut tabs: Vec<Element<'a, Message>> =
                vec![tab_btn(crate::tr!("start", "recent-files"), StartSection::Recent).into()];
            if upstream {
                tabs.push(tab_btn(crate::tr!("start", "videos"), StartSection::Videos).into());
            }
            tabs.push(tab_btn(crate::tr!("start", "welcome"), StartSection::Welcome).into());
            if upstream {
                tabs.push(
                    tab_btn(
                        crate::tr!("start", "discussions"),
                        StartSection::Discussions,
                    )
                    .into(),
                );
            }
            let tab_bar = Row::with_children(tabs)
                .spacing(6.0)
                .align_y(iced::Center)
                .wrap()
                .vertical_spacing(0.0);
            // A saved learning-panel tab with the panels off falls back to Welcome.
            let shown = match active {
                StartSection::Videos | StartSection::Discussions if !upstream => {
                    StartSection::Welcome
                }
                other => other,
            };
            let section_body: Element<'a, Message> = match shown {
                StartSection::Recent => container(recent)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .into(),
                StartSection::Videos => container(videos_panel)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .into(),
                StartSection::Welcome => container(actions)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .into(),
                StartSection::Discussions => container(discussions_panel)
                    .width(Fill)
                    .height(Fill)
                    .center_x(Fill)
                    .into(),
            };
            column![
                container(tab_bar).center_x(Fill),
                Space::new().height(iced::Length::Fixed(12.0)),
                section_body,
            ]
            .width(Fill)
            .height(Fill)
            .into()
        }
    };

    container(body)
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.base.color)),
            ..Default::default()
        })
        .padding(iced::Padding {
            top: 16.0,
            right: 8.0,
            bottom: 16.0,
            left: 8.0,
        })
        .width(Fill)
        .height(Fill)
        .into()
}

// ── Recent Documents panel (Start tab left rail) ──────────────────────────
//
// Slots into the same `row![properties_el, viewport_stack]` position the
// Properties panel normally occupies, but only when the active tab is the
// Start tab. The list is restored from disk at boot and re-saved on every
// open — entries persist across sessions.
pub(super) fn recent_files_panel<'a>(
    recents: &'a [std::path::PathBuf],
    thumbs: &'a std::collections::HashMap<std::path::PathBuf, Option<iced::widget::image::Handle>>,
    limit: usize,
    limit_input: &'a str,
    width: iced::Length,
) -> Element<'a, Message> {
    // Title is size 15 in the bright text colour, followed by a 12px gap
    // before the content.
    let title = text(crate::tr!("start", "recent-documents")).size(15);

    let body: Element<'a, Message> = if recents.is_empty() {
        container(
            text(crate::tr!("start", "no-recent-files"))
                .size(12)
                .style(start_muted_style),
        )
        .height(Fill)
        .into()
    } else {
        // Right padding reserves a gutter for the scrollbar so it doesn't sit on
        // top of the row's ✕ remove button.
        let mut col = column![].spacing(0).padding(iced::Padding {
            right: 12.0,
            ..iced::Padding::ZERO
        });
        for path in recents {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            let dir = path
                .parent()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            // Browsers intentionally do not reveal the source folder selected
            // by the user. The reusable copy lives in origin-private browser
            // storage, which is the truthful web equivalent of native's parent
            // directory line.
            #[cfg(target_arch = "wasm32")]
            let dir = if dir.is_empty() {
                crate::tr!("start", "browser-storage")
            } else {
                dir
            };

            // Leading DWG preview thumbnail (fixed box keeps rows aligned even
            // when a file has no readable preview).
            let thumb: Element<'a, Message> = match thumbs.get(path).and_then(|o| o.as_ref()) {
                Some(h) => container(
                    iced::widget::image(h.clone())
                        .content_fit(iced::ContentFit::Contain)
                        .width(Fill)
                        .height(Fill),
                )
                .width(46)
                .height(34)
                .into(),
                None => iced::widget::Space::new().width(46).height(34).into(),
            };

            let path_for_open = path.clone();
            let open_btn = button(
                row![
                    thumb,
                    column![
                        text(crate::ui::text_util::elide(&name, 28)).size(12),
                        text(crate::ui::text_util::elide(&dir, 38))
                            .size(10)
                            .style(start_muted_style),
                    ]
                    .spacing(2),
                ]
                .spacing(8)
                .align_y(iced::Center),
            )
            .on_press(Message::OpenRecent(path_for_open))
            .padding([6, 12])
            .width(Fill)
            .style(move |theme: &Theme, status| {
                let palette = theme.palette();
                button::Style {
                    background: matches!(status, button::Status::Hovered)
                        .then_some(Background::Color(palette.background.strong.color)),
                    text_color: palette.background.base.text,
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                }
            });

            let path_for_remove = path.clone();
            let remove_btn = button(crate::ui::icons::themed_secondary(
                crate::ui::icons::CLOSE,
                11.0,
            ))
            .on_press(Message::RecentRemove(path_for_remove))
            .padding([4, 8])
            .style(|theme: &Theme, status| {
                let palette = theme.palette();
                button::Style {
                    background: matches!(status, button::Status::Hovered)
                        .then_some(Background::Color(palette.danger.weak.color)),
                    text_color: palette.background.base.text.scale_alpha(0.68),
                    border: Border {
                        color: Color::TRANSPARENT,
                        width: 0.0,
                        radius: 3.0.into(),
                    },
                    ..Default::default()
                }
            });

            col = col.push(row![open_btn, remove_btn].spacing(0).align_y(iced::Center));
        }
        iced::widget::scrollable(col).height(Fill).into()
    };

    // Footer: how many recent files to keep — [-] [editable count] [+] with the
    // max shown. The count box takes keyboard input (applied on Enter); the
    // update handler clamps to [MIN, MAX] and persists (see `set_recent_limit`),
    // so an over-max entry snaps to the max.
    const STEP: usize = 5;
    let step_style = |theme: &Theme, status: button::Status| {
        let palette = theme.palette();
        button::Style {
            background: matches!(status, button::Status::Hovered)
                .then_some(Background::Color(palette.background.strong.color)),
            text_color: palette.background.base.text,
            border: Border {
                color: palette.background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        }
    };
    // +/- step from whatever is currently shown in the box (mid-edit included).
    let shown = limit_input.parse::<usize>().unwrap_or(limit);
    let count_box = iced::widget::text_input("", limit_input)
        .on_input(Message::RecentLimitInput)
        .on_submit(Message::SetRecentLimit(shown))
        .size(13)
        .padding([2, 6])
        .width(iced::Length::Fixed(46.0));
    let limit_row = row![
        text(crate::tr!("start", "keep-recent-files"))
            .size(11)
            .style(start_muted_style)
            .width(Fill),
        button(crate::ui::icons::themed(crate::ui::icons::MINUS, 11.0))
            .on_press(Message::SetRecentLimit(shown.saturating_sub(STEP)))
            .padding([3, 6])
            .style(step_style),
        count_box,
        button(crate::ui::icons::themed(crate::ui::icons::PLUS, 11.0))
            .on_press(Message::SetRecentLimit(shown.saturating_add(STEP)))
            .padding([3, 6])
            .style(step_style),
        text(format!("/ {}", super::super::recent::RECENT_MAX))
            .size(11)
            .style(start_muted_style),
    ]
    .spacing(6)
    .align_y(iced::Center);

    container(
        column![
            title,
            Space::new().height(iced::Length::Fixed(12.0)),
            body,
            Space::new().height(iced::Length::Fixed(12.0)),
            limit_row,
        ]
        .width(Fill),
    )
    .width(width)
    .height(Fill)
    .padding(20)
    .style(|theme: &Theme| {
        let palette = theme.palette();
        container::Style {
            background: Some(Background::Color(palette.background.weak.color)),
            border: Border {
                color: palette.background.neutral.color,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    })
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use crate::ui::window::sheet_set::SheetSetMsg;
    use iced::widget::Id;
    use iced::Size;
    use iced_test::core::Settings;
    use iced_test::simulator::Simulator;
    use std::path::PathBuf;

    /// A fresh app boots with only the Start tab, so its view is the Start page.
    fn start_app() -> OpenCADStudio {
        OpenCADStudio::new_for_test()
    }

    fn start_ui(app: &OpenCADStudio, width: f32) -> Simulator<'_, Message> {
        Simulator::with_size(
            Settings::default(),
            Size::new(width, 900.0),
            app.view_main(),
        )
    }

    /// Clicks the Start button with widget id `id` in the real app view and
    /// returns the messages the click sent.
    fn click_start(app: &OpenCADStudio, id: &'static str) -> Vec<Message> {
        let mut ui = start_ui(app, 1800.0);
        ui.click(Id::new(id))
            .unwrap_or_else(|error| panic!("{id} is not on the Start page: {error:?}"));
        ui.into_messages().collect()
    }

    fn runs_command(message: &Message, command: &str) -> bool {
        matches!(
            message,
            Message::RibbonToolClick { event: crate::modules::ModuleEvent::Command(cmd), .. } if cmd == command
        )
    }

    /// Every enabled Start button sends the message its existing command or
    /// action owns. Open Sheet Set and Recover are enabled on the Start tab.
    #[test]
    fn start_buttons_send_the_existing_command_messages() {
        let app = start_app();
        assert!(matches!(
            click_start(&app, "start-new-drawing").as_slice(),
            [Message::TabNew]
        ));
        let template = click_start(&app, "start-new-template");
        assert!(matches!(template.as_slice(), [m] if runs_command(m, "NEW")));
        assert!(matches!(
            click_start(&app, "start-open-file").as_slice(),
            [Message::OpenFile]
        ));
        for (id, command) in [
            ("start-open-sheet-set", "OPENSHEETSET"),
            ("start-recover", "RECOVER"),
        ] {
            let sent = click_start(&app, id);
            assert!(
                matches!(sent.as_slice(), [m] if runs_command(m, command)),
                "{id} must run {command}"
            );
        }
        assert!(matches!(
            click_start(&app, "start-options").as_slice(),
            [Message::OptionsOpen]
        ));
        assert!(matches!(
            click_start(&app, "start-plugins").as_slice(),
            [Message::PluginManagerOpen]
        ));
    }

    /// Send Feedback opens the upstream issues page, so it is absent while the
    /// upstream services are hidden.
    #[test]
    fn send_feedback_is_absent_while_upstream_services_are_hidden() {
        let app = start_app();
        let mut ui = start_ui(&app, 1800.0);
        assert!(ui.find(Id::new("start-send-feedback")).is_err());
    }

    /// One LINE, in the DXF shape the recovery reader takes.
    const ONE_LINE_DXF: &str = "  0\nSECTION\n  2\nENTITIES\n  0\nLINE\n  8\n0\n  10\n0.0\n  20\n0.0\n  11\n10.0\n  21\n0.0\n  0\nENDSEC\n  0\nEOF\n";

    /// A folder for one test's files. The test removes it.
    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocs_start_{name}_{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a scratch folder");
        dir
    }

    fn refused_on_start(app: &OpenCADStudio) -> bool {
        app.command_line_for_test()
            .history
            .iter()
            .any(|entry| entry.text.contains("No drawing open"))
    }

    /// RECOVER <file> from the Start tab reads the drawing into a new tab, and the
    /// Start tab stays first and untouched.
    #[test]
    fn recover_from_the_start_tab_opens_a_new_tab_and_keeps_start() {
        let dir = scratch_dir("recover");
        let path = dir.join("damaged.dxf");
        std::fs::write(&path, ONE_LINE_DXF).expect("the drawing is written");
        let size = std::fs::metadata(&path).expect("the file exists").len();

        let mut app = start_app();
        let _ = app.update(Message::RecoverPathPicked(Some((path.clone(), size))));
        let (open_id, progress) = {
            let opening = app.opening.as_ref().expect("RECOVER starts an open");
            (opening.id, opening.state.clone())
        };
        let opened = iced::futures::executor::block_on(crate::io::recover_file_with_phase(
            path.clone(),
            progress,
            [1.0, 1.0, 1.0, 1.0],
        ));
        let _ = app.update(Message::FileOpened(open_id, opened));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(app.tabs.len(), 2);
        assert!(app.tabs[0].is_start, "the Start tab must stay first");
        assert!(app.tabs[0].current_path.is_none());
        assert!(!app.tabs[app.active_tab].is_start);
        assert_eq!(
            app.tabs[app.active_tab].scene.document.entities().count(),
            1
        );
    }

    /// OPENSHEETSET <file> from the Start tab reads the set and shows its manager,
    /// and the Start page stays.
    #[test]
    fn open_sheet_set_from_the_start_tab_loads_the_set_and_keeps_start() {
        let dir = scratch_dir("sheet_set");
        let path = dir.join("Plans.dst");
        let mut db = codec::sheet_set::SheetSetDatabase::new("Plans", "");
        db.write(&path.to_string_lossy())
            .expect("the sheet set is written");

        let mut app = start_app();
        let _ = app.update(Message::SheetSet(SheetSetMsg::OpenPicked(Some(path))));
        let _ = std::fs::remove_dir_all(&dir);

        assert_eq!(app.sheet_set.sets.len(), 1);
        assert!(app.sheet_set.show);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].is_start);
        let mut ui = start_ui(&app, 1300.0);
        assert!(ui.find("TYREX CAD").is_ok());
    }

    /// Open Sheet Set and Recover, pressed on a fresh Start tab, run through
    /// `update`: each shows its normal prompt or dialog, nothing is refused, and
    /// the Start tab stays intact.
    #[test]
    fn open_sheet_set_and_recover_buttons_run_from_the_start_tab() {
        let mut app = start_app();
        let sheet_set = click_start(&app, "start-open-sheet-set");
        assert!(matches!(sheet_set.as_slice(), [m] if runs_command(m, "OPENSHEETSET")));
        for message in sheet_set {
            let _ = app.update(message);
        }
        assert!(!refused_on_start(&app), "OPENSHEETSET was refused on Start");
        assert!(app.tabs[0].is_start);

        let recover = click_start(&app, "start-recover");
        assert!(matches!(recover.as_slice(), [m] if runs_command(m, "RECOVER")));
        for message in recover {
            let _ = app.update(message);
        }
        assert!(!refused_on_start(&app), "RECOVER was refused on Start");
        assert!(app.command_line_for_test().history.iter().any(|entry| entry
            .text
            .contains("Enter the name of the drawing to recover")));
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].is_start);

        // The answer to the prompt: a missing file is refused by name and nothing opens.
        let _ = app.feed_command(StepInput::Text("Z:\\no-such-drawing-w4q.dwg".to_string()));
        assert!(app
            .command_line_for_test()
            .history
            .iter()
            .any(|entry| entry.text.contains("RECOVER: cannot open")));
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].is_start);

        // The typed form with a file name reaches the sheet-set reader from Start.
        let _ = app.run_command_line("OPENSHEETSET Z:\\no-such-sheet-set-w4q.dst");
        assert!(
            !refused_on_start(&app),
            "typed OPENSHEETSET was refused on Start"
        );
        assert!(app
            .command_line_for_test()
            .history
            .iter()
            .any(|entry| entry.text.contains("no-such-sheet-set-w4q.dst")));
        assert!(app.tabs[0].is_start);
    }

    /// Through `update`: New Drawing opens a drawing tab, and the template
    /// arrow reaches the NEW command instead of the Start gate's refusal.
    #[test]
    fn start_new_buttons_act_through_the_app_update() {
        let mut app = start_app();
        for message in click_start(&app, "start-new-template") {
            let _ = app.update(message);
        }
        assert_eq!(
            app.tabs.len(),
            1,
            "the template arrow must not open a blank drawing"
        );
        assert!(!app
            .command_line_for_test()
            .history
            .iter()
            .any(|entry| entry.text.contains("No drawing open")));

        for message in click_start(&app, "start-new-drawing") {
            let _ = app.update(message);
        }
        assert_eq!(app.tabs.len(), 2);
        assert!(!app.tabs[app.active_tab].is_start);
    }

    /// The headline names the product at every width the Start page lays out.
    #[test]
    fn start_page_headline_is_tyrex_cad_at_every_width() {
        let app = start_app();
        for width in [320.0, 700.0, 1300.0, 1800.0] {
            let mut ui = start_ui(&app, width);
            assert!(
                ui.find("TYREX CAD").is_ok(),
                "no TYREX CAD headline at {width}"
            );
            assert!(
                ui.find("Open CAD Studio").is_err(),
                "old headline at {width}"
            );
        }
    }

    /// Upstream online services are hidden in this release: even at the widest
    /// width, where their panels used to show, none of their text is laid out.
    #[test]
    fn upstream_online_services_are_hidden_on_the_start_page() {
        let app = start_app();
        let mut ui = start_ui(&app, 1800.0);
        for label in [
            "Tutorials",
            "Open playlist on YouTube",
            "Discussions",
            "Open Discussions on GitHub",
            "Sponsors",
            "r/OpenCADStudio",
            "TYREX CAD Web",
        ] {
            assert!(
                ui.find(label).is_err(),
                "{label} is still on the Start page"
            );
        }
    }

    /// The recent-files panel lists each file by its name.
    #[test]
    fn start_page_lists_recent_files_by_name() {
        let mut app = start_app();
        app.recent_files = vec![
            PathBuf::from("L:/Drawings/Plan-A.dwg"),
            PathBuf::from("L:/Drawings/Section-B.dxf"),
        ];
        let mut ui = start_ui(&app, 1300.0);
        assert!(ui.find("Plan-A.dwg").is_ok());
        assert!(ui.find("Section-B.dxf").is_ok());
    }

    /// The [+] step on the keep-recent-files box is built eagerly from an
    /// uncapped user string (`RecentLimitInput` keeps every ASCII digit):
    /// `18446744073709551615` parses to `usize::MAX`, and the plain
    /// `shown + STEP` overflowed while the *widget was constructed* —
    /// i.e. during `view()`, before any click. The [−] button next to it
    /// already used `saturating_sub`.
    #[test]
    fn recent_limit_plus_step_survives_an_overflowing_input() {
        let _ = start_page_content(
            &[],
            false,
            &std::collections::HashMap::new(),
            &[],
            false,
            &[],
            &std::collections::HashMap::new(),
            50,
            "18446744073709551615",
            800.0,
            false,
            StartSection::default(),
        );
    }

    /// The Start page has no Supporters panel or tab. It builds at every width where
    /// the side panels collapse, on every tab, and a settings file that saved the
    /// removed tab opens on Welcome instead of losing the whole config.
    #[test]
    fn start_page_builds_at_every_width_without_supporters() {
        for width in [320.0, 700.0, 1000.0, 1300.0, 1800.0] {
            for active in [
                StartSection::Recent,
                StartSection::Videos,
                StartSection::Welcome,
                StartSection::Discussions,
            ] {
                let _ = start_page_content(
                    &[],
                    false,
                    &std::collections::HashMap::new(),
                    &[],
                    false,
                    &[],
                    &std::collections::HashMap::new(),
                    50,
                    "50",
                    width,
                    false,
                    active,
                );
            }
        }
        let legacy: StartSection = serde_json::from_str("\"Supporters\"").unwrap();
        assert_eq!(legacy, StartSection::Welcome);
    }

    /// With the upstream services switched on, their panels come back at a wide
    /// width. The switch is the page's own input, so this checks the hidden code
    /// is still wired when the constant is flipped.
    #[test]
    fn start_page_with_upstream_services_shows_their_panels() {
        let video_thumbs = std::collections::HashMap::new();
        let thumbs = std::collections::HashMap::new();
        let page = start_page_content(
            &[],
            false,
            &video_thumbs,
            &[],
            false,
            &[],
            &thumbs,
            50,
            "50",
            1800.0,
            true,
            StartSection::Recent,
        );
        let mut ui = Simulator::with_size(Settings::default(), Size::new(1800.0, 900.0), page);
        for label in [
            "Tutorials",
            "Discussions",
            "Sponsors",
            "r/OpenCADStudio",
            "TYREX CAD Web",
        ] {
            assert!(
                ui.find(label).is_ok(),
                "{label} is missing with the upstream services on"
            );
        }
        ui.click(Id::new("start-send-feedback"))
            .expect("Send Feedback is on the page with the upstream services on");
        let sent: Vec<Message> = ui.into_messages().collect();
        assert!(matches!(sent.as_slice(), [m] if runs_command(m, "REPORT")));
    }

    /// Narrow pages put the learning panels behind tabs, and a saved learning tab
    /// with the panels off opens on Welcome.
    #[test]
    fn learning_panels_are_tabs_when_narrow_and_fall_back_when_off() {
        let video_thumbs = std::collections::HashMap::new();
        let thumbs = std::collections::HashMap::new();
        let on = start_page_content(
            &[],
            false,
            &video_thumbs,
            &[],
            false,
            &[],
            &thumbs,
            50,
            "50",
            700.0,
            true,
            StartSection::Videos,
        );
        let mut ui = Simulator::with_size(Settings::default(), Size::new(700.0, 900.0), on);
        assert!(ui.find("Tutorials").is_ok());
        assert!(ui.find("Discussions").is_ok());

        let off = start_page_content(
            &[],
            false,
            &video_thumbs,
            &[],
            false,
            &[],
            &thumbs,
            50,
            "50",
            320.0,
            false,
            StartSection::Videos,
        );
        let mut ui = Simulator::with_size(Settings::default(), Size::new(320.0, 900.0), off);
        assert!(ui.find("TYREX CAD").is_ok());
        assert!(ui.find("Tutorials").is_err());
    }

    /// The Start link border is the theme's accent for each theme, not a fixed
    /// colour.
    #[test]
    fn start_link_border_is_the_theme_accent() {
        for theme in [iced::Theme::Dark, iced::Theme::Light] {
            let style = start_accent_style(&theme, button::Status::Active);
            assert_eq!(style.border.color, theme.palette().primary.base.color);
        }
    }

    /// The split New action's halves round only their outer corners.
    #[test]
    fn split_new_halves_round_their_outer_corners_only() {
        let theme = iced::Theme::Dark;
        let left = start_split_style(&theme, button::Status::Active, true)
            .border
            .radius;
        let right = start_split_style(&theme, button::Status::Active, false)
            .border
            .radius;
        assert_eq!(left.top_right, 0.0);
        assert_eq!(left.bottom_right, 0.0);
        assert_eq!(right.top_left, 0.0);
        assert_eq!(right.bottom_left, 0.0);
    }
}
