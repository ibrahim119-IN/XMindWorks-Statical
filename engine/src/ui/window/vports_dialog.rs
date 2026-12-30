//! The Viewports dialog of a paper layout (VPORTS): the New Viewports tab with
//! AutoCAD's standard configurations, viewport spacing, setup, the view to show
//! and the visual style, and the Named Viewports tab. OK hands the choice to the
//! VPORTS command, which then asks for the window or Fit.

use crate::app::Message;
use crate::modules::layout::arrangement::{
    arrangement_windows, ArrangeMode, Arrangement, NamedConfig,
};
use crate::t;
use crate::ui::style::common::muted_style;
use crate::ui::style::form::hdivider;
use iced::widget::{
    button, column, container, pick_list, row, scrollable, text, text_input, Space, Stack,
};
use iced::{Background, Color, Element, Length, Theme};

/// AutoCAD's standard viewport list, in its order. The first entry is the model
/// space's own configuration.
pub const STANDARD_VIEWPORTS: [&str; 11] = [
    "*Active Model Configuration*",
    "Single",
    "Two: Vertical",
    "Two: Horizontal",
    "Three: Right",
    "Three: Left",
    "Three: Above",
    "Three: Below",
    "Three: Vertical",
    "Three: Horizontal",
    "Four: Equal",
];

/// The arrangement the standard entry at `index` names. `None` for the first
/// entry (the model space's own configuration, which the caller resolves) and for
/// an index past the list.
pub fn standard_arrangement(index: usize) -> Option<Arrangement> {
    let (count, mode) = match index {
        1 => return Some(Arrangement::SINGLE),
        2 => (2, ArrangeMode::Vertical),
        3 => (2, ArrangeMode::Horizontal),
        4 => (3, ArrangeMode::Right),
        5 => (3, ArrangeMode::Left),
        6 => (3, ArrangeMode::Above),
        7 => (3, ArrangeMode::Below),
        8 => (3, ArrangeMode::Vertical),
        9 => (3, ArrangeMode::Horizontal),
        10 => (4, ArrangeMode::Equal),
        _ => return None,
    };
    Some(Arrangement { count, mode })
}

/// The standard entry whose arrangement is `arrangement` (the first match).
pub fn standard_index_of(arrangement: Arrangement) -> Option<usize> {
    (1..STANDARD_VIEWPORTS.len()).find(|&index| standard_arrangement(index) == Some(arrangement))
}

/// The tabs of the dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VportsTab {
    New,
    Named,
}

/// What the dialog shows and the choices made in it.
#[derive(Clone, Debug, PartialEq)]
pub struct VportsDialog {
    pub tab: VportsTab,
    /// The highlighted entry of [`STANDARD_VIEWPORTS`].
    pub selected: usize,
    /// The highlighted named configuration, by name.
    pub named: Option<String>,
    /// The "Viewport Spacing" text, in paper units.
    pub spacing: String,
    /// Setup 3D: the current view's direction is kept for the new viewports.
    pub setup_3d: bool,
    /// "Change view to": `*Current*`, or the name of a named view.
    pub view: String,
    /// "Visual Style": the label of a [`crate::modules::view::visual_style`] entry.
    pub visual_style: String,
}

/// The "Change view to" entry that keeps the model's current view.
pub const CURRENT_VIEW: &str = "*Current*";

impl VportsDialog {
    /// The dialog as AutoCAD opens it: the model space's configuration, spacing
    /// 0, Setup 2D, the current view and the 2D wireframe style.
    pub fn new() -> Self {
        Self {
            tab: VportsTab::New,
            selected: 0,
            named: None,
            spacing: "0.00".to_string(),
            setup_3d: false,
            view: CURRENT_VIEW.to_string(),
            visual_style: "Wireframe 2D".to_string(),
        }
    }

    /// Whether the spacing applies: it separates the viewports of a standard
    /// arrangement with more than one viewport.
    pub fn spacing_enabled(&self) -> bool {
        self.tab == VportsTab::New
            && standard_arrangement(self.selected).is_some_and(|arrangement| arrangement.count > 1)
    }
}

/// What the dialog's controls send.
#[derive(Clone, Debug, PartialEq)]
pub enum VportsDialogMsg {
    Tab(VportsTab),
    Select(usize),
    SelectNamed(String),
    Spacing(String),
    Setup3d(bool),
    View(String),
    VisualStyle(String),
    Ok,
    Cancel,
}

/// One preview cell: its left, top, width and height in preview pixels, with the
/// drawing's up direction turned to the screen's.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PreviewCell {
    pub left: f32,
    pub top: f32,
    pub width: f32,
    pub height: f32,
}

/// The preview cells of viewports given as normalized rectangles `(x0, y0, x1, y1)`
/// (0 to 1, y up) in a preview box of `width` by `height` pixels.
pub fn preview_cells(rects: &[(f64, f64, f64, f64)], width: f32, height: f32) -> Vec<PreviewCell> {
    rects
        .iter()
        .map(|&(x0, y0, x1, y1)| PreviewCell {
            left: x0 as f32 * width,
            top: (1.0 - y1) as f32 * height,
            width: (x1 - x0) as f32 * width,
            height: (y1 - y0) as f32 * height,
        })
        .collect()
}

/// The normalized rectangles a standard entry shows in the preview. Empty for
/// the model space's own configuration, which has no fixed shape of its own.
pub fn standard_preview(index: usize) -> Vec<(f64, f64, f64, f64)> {
    let Some(arrangement) = standard_arrangement(index) else {
        return Vec::new();
    };
    arrangement_windows(arrangement, glam::DVec2::ZERO, glam::DVec2::ONE)
        .into_iter()
        .map(|window| {
            (
                window.center.x - window.width / 2.0,
                window.center.y - window.height / 2.0,
                window.center.x + window.width / 2.0,
                window.center.y + window.height / 2.0,
            )
        })
        .collect()
}

/// The normalized rectangles a named configuration's tiles show in the preview.
pub fn named_preview(config: &NamedConfig) -> Vec<(f64, f64, f64, f64)> {
    config
        .tiles
        .iter()
        .map(|tile| {
            (
                tile.lower_left.x,
                tile.lower_left.y,
                tile.upper_right.x,
                tile.upper_right.y,
            )
        })
        .collect()
}

const PREVIEW_WIDTH: f32 = 200.0;
const PREVIEW_HEIGHT: f32 = 130.0;

fn tab_button(
    label: std::borrow::Cow<'static, str>,
    active: bool,
    tab: VportsTab,
) -> Element<'static, Message> {
    button(text(label).size(12))
        .on_press(Message::VportsDialog(VportsDialogMsg::Tab(tab)))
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

fn list_item(active: bool, label: String, message: Message) -> Element<'static, Message> {
    button(text(label).size(12))
        .on_press(message)
        .style(move |theme: &Theme, status| {
            if active {
                button::primary(theme, status)
            } else {
                button::subtle(theme, status)
            }
        })
        .padding([3, 8])
        .width(Length::Fill)
        .into()
}

/// The preview box: the configuration's viewports outlined in the accent colour.
fn preview_box(rects: &[(f64, f64, f64, f64)]) -> Element<'static, Message> {
    let mut layers = Stack::new();
    for cell in preview_cells(rects, PREVIEW_WIDTH, PREVIEW_HEIGHT) {
        let frame = container(
            Space::new()
                .width(Length::Fixed((cell.width - 4.0).max(1.0)))
                .height(Length::Fixed((cell.height - 4.0).max(1.0))),
        )
        .style(|theme: &Theme| container::Style {
            border: iced::Border {
                color: theme.palette().primary.base.color,
                width: 1.0,
                radius: 0.0.into(),
            },
            ..Default::default()
        });
        layers = layers.push(
            iced::widget::pin(frame).position(iced::Point::new(cell.left + 2.0, cell.top + 2.0)),
        );
    }
    container(
        container(layers)
            .width(Length::Fixed(PREVIEW_WIDTH))
            .height(Length::Fixed(PREVIEW_HEIGHT))
            .style(|theme: &Theme| container::Style {
                background: Some(Background::Color(theme.palette().background.weakest.color)),
                border: iced::Border {
                    color: Color::TRANSPARENT,
                    width: 0.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            }),
    )
    .style(container::bordered_box)
    .into()
}

/// The dialog body. `views` are the drawing's named views, `named` its named model
/// configurations, `active` the arrangement the model space's tiles show (`None`
/// when they are not a standard one), and `styles` the visual style labels.
pub fn view_window<'a>(
    state: &'a VportsDialog,
    views: Vec<String>,
    named: Vec<NamedConfig>,
    active: Option<Arrangement>,
    styles: Vec<&'static str>,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let tabs = row![
        tab_button(
            t!("New Viewports"),
            state.tab == VportsTab::New,
            VportsTab::New
        ),
        tab_button(
            t!("Named Viewports"),
            state.tab == VportsTab::Named,
            VportsTab::Named
        ),
    ]
    .spacing(4);

    let body: Element<'a, Message> = match state.tab {
        VportsTab::New => new_tab(state, views, active, styles),
        VportsTab::Named => named_tab(state, &named),
    };

    let footer = row![
        Space::new().width(Length::Fill),
        button(text(t!("OK")).size(11))
            .on_press(Message::VportsDialog(VportsDialogMsg::Ok))
            .style(|theme: &Theme, status| button::primary(theme, status))
            .padding([4, 12]),
        button(text(t!("Cancel")).size(11))
            .on_press(Message::VportsDialog(VportsDialogMsg::Cancel))
            .style(|theme: &Theme, status| button::secondary(theme, status))
            .padding([4, 12]),
    ]
    .spacing(6);

    container(
        column![
            tabs,
            hdivider(Length::Fill),
            body,
            hdivider(Length::Fill),
            footer
        ]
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

/// The New Viewports tab: the standard list, its preview, spacing, setup, the
/// view to show and the visual style.
fn new_tab<'a>(
    state: &'a VportsDialog,
    views: Vec<String>,
    active: Option<Arrangement>,
    styles: Vec<&'static str>,
) -> Element<'a, Message> {
    let items: Vec<Element<'a, Message>> = STANDARD_VIEWPORTS
        .iter()
        .enumerate()
        .map(|(index, label)| {
            list_item(
                index == state.selected,
                label.to_string(),
                Message::VportsDialog(VportsDialogMsg::Select(index)),
            )
        })
        .collect();
    // The model space's own configuration shows the standard entry it matches.
    let preview_index = if state.selected == 0 {
        active.and_then(standard_index_of).unwrap_or(0)
    } else {
        state.selected
    };
    let rects = standard_preview(preview_index);
    let current_name = STANDARD_VIEWPORTS
        .get(state.selected)
        .copied()
        .unwrap_or("");

    let spacing_input = {
        let input = text_input("", &state.spacing)
            .size(12)
            .padding([3, 6])
            .width(Length::Fixed(90.0));
        if state.spacing_enabled() {
            input.on_input(|value| Message::VportsDialog(VportsDialogMsg::Spacing(value)))
        } else {
            input
        }
    };
    let setup = pick_list(
        Some(if state.setup_3d { "3D" } else { "2D" }.to_string()),
        vec!["2D".to_string(), "3D".to_string()],
        |value| value.clone(),
    )
    .on_select(|value| Message::VportsDialog(VportsDialogMsg::Setup3d(value == "3D")))
    .text_size(12)
    .padding([3, 6]);
    let view_choices: Vec<String> = std::iter::once(CURRENT_VIEW.to_string())
        .chain(views)
        .collect();
    let view_pick = pick_list(Some(state.view.clone()), view_choices, |value| {
        value.clone()
    })
    .on_select(|value| Message::VportsDialog(VportsDialogMsg::View(value)))
    .text_size(12)
    .padding([3, 6])
    .width(Length::Fixed(150.0));
    let style_pick = pick_list(
        Some(state.visual_style.clone()),
        styles
            .iter()
            .map(|style| style.to_string())
            .collect::<Vec<String>>(),
        |value| value.clone(),
    )
    .on_select(|value| Message::VportsDialog(VportsDialogMsg::VisualStyle(value)))
    .text_size(12)
    .padding([3, 6])
    .width(Length::Fixed(170.0));

    row![
        column![
            text(t!("Current name:")).size(11).style(muted_style),
            text(current_name.to_string()).size(12),
            text(t!("Standard viewports:")).size(11).style(muted_style),
            container(scrollable(column(items).spacing(2)).height(Length::Fixed(190.0)))
                .style(container::bordered_box)
                .width(Length::Fixed(190.0))
                .padding(2),
        ]
        .spacing(4)
        .width(Length::Fixed(200.0)),
        column![
            text(t!("Preview")).size(11).style(muted_style),
            preview_box(&rects),
            row![
                column![
                    text(t!("Viewport Spacing:")).size(11).style(muted_style),
                    spacing_input,
                ]
                .spacing(4),
                column![text(t!("Setup:")).size(11).style(muted_style), setup].spacing(4),
            ]
            .spacing(10),
            row![
                column![
                    text(t!("Change view to:")).size(11).style(muted_style),
                    view_pick,
                ]
                .spacing(4),
                column![
                    text(t!("Visual Style:")).size(11).style(muted_style),
                    style_pick,
                ]
                .spacing(4),
            ]
            .spacing(10),
        ]
        .spacing(8),
    ]
    .spacing(14)
    .into()
}

/// The Named Viewports tab: the drawing's named model configurations and the
/// preview of the highlighted one.
fn named_tab<'a>(state: &'a VportsDialog, named: &[NamedConfig]) -> Element<'a, Message> {
    let rects = state
        .named
        .as_ref()
        .and_then(|name| named.iter().find(|config| &config.name == name))
        .map(named_preview)
        .unwrap_or_default();
    let items: Vec<Element<'a, Message>> = named
        .iter()
        .map(|config| {
            list_item(
                state.named.as_deref() == Some(config.name.as_str()),
                config.name.clone(),
                Message::VportsDialog(VportsDialogMsg::SelectNamed(config.name.clone())),
            )
        })
        .collect();
    let list: Element<'a, Message> = if items.is_empty() {
        text(t!("No named model viewport configurations."))
            .size(12)
            .style(muted_style)
            .into()
    } else {
        container(scrollable(column(items).spacing(2)).height(Length::Fixed(190.0)))
            .style(container::bordered_box)
            .width(Length::Fixed(190.0))
            .padding(2)
            .into()
    };
    row![
        column![
            text(t!("Named viewport configurations:"))
                .size(11)
                .style(muted_style),
            list,
        ]
        .spacing(4)
        .width(Length::Fixed(200.0)),
        column![
            text(t!("Preview")).size(11).style(muted_style),
            preview_box(&rects)
        ]
        .spacing(4),
    ]
    .spacing(14)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_list_is_autocads_and_maps_to_its_arrangements() {
        assert_eq!(STANDARD_VIEWPORTS.len(), 11);
        assert_eq!(STANDARD_VIEWPORTS[0], "*Active Model Configuration*");
        assert_eq!(STANDARD_VIEWPORTS[10], "Four: Equal");
        assert_eq!(standard_arrangement(0), None);
        assert_eq!(standard_arrangement(1), Some(Arrangement::SINGLE));
        assert_eq!(
            standard_arrangement(2),
            Some(Arrangement {
                count: 2,
                mode: ArrangeMode::Vertical
            })
        );
        assert_eq!(
            standard_arrangement(4),
            Some(Arrangement {
                count: 3,
                mode: ArrangeMode::Right
            })
        );
        assert_eq!(
            standard_arrangement(10),
            Some(Arrangement {
                count: 4,
                mode: ArrangeMode::Equal
            })
        );
        assert_eq!(standard_arrangement(11), None);
    }

    #[test]
    fn the_model_configuration_previews_the_standard_entry_it_matches() {
        assert_eq!(
            standard_index_of(Arrangement {
                count: 2,
                mode: ArrangeMode::Horizontal
            }),
            Some(3)
        );
        assert_eq!(
            standard_index_of(Arrangement {
                count: 5,
                mode: ArrangeMode::Equal
            }),
            None
        );
    }

    #[test]
    fn the_preview_cells_turn_the_drawing_up_into_the_screen_down() {
        // Two stacked windows: the upper one is the first cell in the top half.
        let cells = preview_cells(&[(0.0, 0.5, 1.0, 1.0), (0.0, 0.0, 1.0, 0.5)], 200.0, 100.0);
        assert_eq!(
            cells[0],
            PreviewCell {
                left: 0.0,
                top: 0.0,
                width: 200.0,
                height: 50.0
            }
        );
        assert_eq!(
            cells[1],
            PreviewCell {
                left: 0.0,
                top: 50.0,
                width: 200.0,
                height: 50.0
            }
        );
    }

    #[test]
    fn the_preview_of_a_standard_entry_covers_the_whole_window() {
        let rects = standard_preview(2);
        assert_eq!(rects.len(), 2);
        let area: f64 = rects
            .iter()
            .map(|(x0, y0, x1, y1)| (x1 - x0) * (y1 - y0))
            .sum();
        assert!((area - 1.0).abs() < 1e-9, "{area}");
        assert!(standard_preview(0).is_empty());
    }

    #[test]
    fn spacing_is_offered_only_for_a_standard_multi_viewport_entry() {
        let mut state = VportsDialog::new();
        assert!(
            !state.spacing_enabled(),
            "*Active Model Configuration* takes no spacing"
        );
        state.selected = 1;
        assert!(
            !state.spacing_enabled(),
            "a single viewport takes no spacing"
        );
        state.selected = 2;
        assert!(state.spacing_enabled());
        state.tab = VportsTab::Named;
        assert!(
            !state.spacing_enabled(),
            "named configurations take no spacing"
        );
    }
}
