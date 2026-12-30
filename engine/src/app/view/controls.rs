use super::super::document::{DynComponent, DynFieldEntry};
use super::super::Message;
use super::*;
use crate::app::ViewportMenu;
use iced::widget::{button, column, container, mouse_area, row, text, tooltip};
use iced::{Background, Border, Element, Length, Theme};
use std::time::Duration;

/// The `[Top]` view menu: (row id, label, command). Every command is an option of the
/// existing `VIEW` command (`VIEW TOP` ... `VIEW NWISO`), so all ten standard views are
/// listed; none is missing.
pub(super) const VIEW_MENU_ITEMS: [(&str, &str, &str); 10] = [
    ("vp-view-top", "Top", "VIEW TOP"),
    ("vp-view-bottom", "Bottom", "VIEW BOTTOM"),
    ("vp-view-left", "Left", "VIEW LEFT"),
    ("vp-view-right", "Right", "VIEW RIGHT"),
    ("vp-view-front", "Front", "VIEW FRONT"),
    ("vp-view-back", "Back", "VIEW BACK"),
    ("vp-view-swiso", "SW Isometric", "VIEW SWISO"),
    ("vp-view-seiso", "SE Isometric", "VIEW SEISO"),
    ("vp-view-neiso", "NE Isometric", "VIEW NEISO"),
    ("vp-view-nwiso", "NW Isometric", "VIEW NWISO"),
];

/// Width of the `[-]` viewport menu and of the `[Top]` view menu.
const VIEWPORT_MENU_W: f32 = 170.0;
const VIEW_MENU_W: f32 = 150.0;

/// One row of a viewport flyout, or a rule between groups of rows. A row with `checked`
/// set is a toggle and shows its state as a tick. Every row sends its message wrapped in
/// `ViewportMenuRun`, which closes the flyout.
pub(super) enum MenuEntry {
    Row {
        id: &'static str,
        label: String,
        message: Message,
        checked: Option<bool>,
    },
    Rule,
}

impl MenuEntry {
    /// A row that sends `message`.
    pub(super) fn item(id: &'static str, label: String, message: Message) -> Self {
        Self::Row {
            id,
            label,
            message: Message::ViewportMenuRun(Box::new(message)),
            checked: None,
        }
    }

    /// A row that runs the existing command `command`.
    pub(super) fn command(id: &'static str, label: String, command: &str) -> Self {
        Self::item(id, label, Message::Command(command.to_string()))
    }

    /// A toggle row that runs `command`; `on` is its current state.
    pub(super) fn toggle(id: &'static str, label: String, command: &str, on: bool) -> Self {
        Self::Row {
            id,
            label,
            message: Message::ViewportMenuRun(Box::new(Message::Command(command.to_string()))),
            checked: Some(on),
        }
    }
}

/// What the label row of one viewport shows and which of its flyouts is open.
pub(super) struct ViewportLabel {
    pub render_mode: codec::entities::ViewportRenderMode,
    /// A model-space viewport (its tiles can be split and closed). A paper viewport can be
    /// maximised instead.
    pub model_space: bool,
    /// Model tiles in the viewport area. The tile move handle shows with more than one.
    pub tile_count: usize,
    /// Whether this paper viewport is the maximised one.
    pub maximized: bool,
    pub viewcube_on: bool,
    pub ucs_on: bool,
    /// The view name shown in `[Top]` (see `viewport_chrome::current_view_name`).
    pub view_name: &'static str,
    /// The viewport flyout open now, if it belongs to this label row.
    pub open_menu: Option<ViewportMenu>,
    pub render_mode_menu_open: bool,
    pub render_mode_preview: Option<codec::entities::ViewportRenderMode>,
}

/// Tooltip with a command hint: "title / Command: NAME".
pub(super) fn viewport_tooltip<'a>(
    control: impl Into<Element<'a, Message>>,
    title: String,
    command: &'static str,
) -> Element<'a, Message> {
    let text = format!("{title}\n{} {command}", crate::t!("Command:"));
    plain_tooltip(control, text)
}

/// Tooltip with just a title, for a flyout head that is not a command.
pub(super) fn plain_tooltip<'a>(
    control: impl Into<Element<'a, Message>>,
    title: String,
) -> Element<'a, Message> {
    tooltip(
        control,
        crate::ui::ribbon::tooltip_content(title),
        tooltip::Position::Bottom,
    )
    .gap(6.0)
    .delay(Duration::from_millis(400))
    .style(crate::ui::ribbon::tooltip_style)
    .into()
}

/// Bracketed label text, as AutoCAD writes its viewport labels: `[Top]`.
fn bracketed<'a>(label: &str) -> Element<'a, Message> {
    text(format!("[{label}]"))
        .size(11)
        .wrapping(iced::advanced::text::Wrapping::None)
        .into()
}

/// A label-row head. It lights up while its flyout is open or the pointer is on it, and
/// sends `message` when pressed. `id` names the head.
fn label_head<'a>(
    content: Element<'a, Message>,
    open: bool,
    message: Message,
    id: &'static str,
) -> Element<'a, Message> {
    let head =
        button(content)
            .on_press(message)
            .padding([4, 6])
            .style(move |theme: &Theme, status| {
                let palette = theme.palette();
                let active =
                    open || matches!(status, button::Status::Hovered | button::Status::Pressed);
                button::Style {
                    background: active
                        .then_some(Background::Color(palette.background.strong.color)),
                    text_color: if active {
                        palette.background.strong.text
                    } else {
                        palette.background.base.text
                    },
                    border: Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            });
    container(head).id(iced::widget::Id::new(id)).into()
}

/// A head with its flyout beneath it. `Alignment::Start` opens the flyout to the left.
fn with_flyout<'a>(
    head: Element<'a, Message>,
    popup: Element<'a, Message>,
    open: bool,
    width: f32,
    alignment: iced_aw::drop_down::Alignment,
    dismiss: Message,
) -> Element<'a, Message> {
    iced_aw::DropDown::new(head, popup, open)
        .width(Length::Fixed(width))
        .alignment(alignment)
        .offset(3.0)
        .on_dismiss(dismiss)
        .into()
}

/// Row style of a flyout: the highlight shows while the pointer is on it.
fn menu_row_style(theme: &Theme, status: button::Status) -> button::Style {
    let palette = theme.palette();
    let hot = matches!(status, button::Status::Hovered | button::Status::Pressed);
    button::Style {
        background: hot.then_some(Background::Color(palette.background.strong.color)),
        text_color: if hot {
            palette.background.strong.text
        } else {
            palette.background.base.text
        },
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

/// A flyout surface holding `entries`, `width` px wide.
pub(super) fn flyout_popup<'a>(entries: Vec<MenuEntry>, width: f32) -> Element<'a, Message> {
    let mut list = column![].spacing(1).width(Length::Fill);
    for entry in entries {
        let item: Element<'a, Message> = match entry {
            MenuEntry::Rule => container(
                iced::widget::Space::new()
                    .width(Length::Fill)
                    .height(Length::Fixed(1.0)),
            )
            .padding([3, 4])
            .style(|theme: &Theme| container::Style {
                background: Some(Background::Color(theme.palette().background.neutral.color)),
                ..Default::default()
            })
            .into(),
            MenuEntry::Row {
                id,
                label,
                message,
                checked,
            } => {
                let content = row![
                    crate::ui::icons::themed_check_cell(checked.unwrap_or(false)),
                    text(label)
                        .size(11)
                        .wrapping(iced::advanced::text::Wrapping::None),
                ]
                .spacing(6)
                .align_y(iced::alignment::Vertical::Center);
                let row_button = button(content)
                    .on_press(message)
                    .width(Length::Fill)
                    .padding([5, 8])
                    .style(menu_row_style);
                container(row_button)
                    .id(iced::widget::Id::new(id))
                    .width(Length::Fill)
                    .into()
            }
        };
        list = list.push(item);
    }
    container(list)
        .padding(4)
        .width(Length::Fixed(width))
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                text_color: Some(palette.background.weak.text),
                ..Default::default()
            }
        })
        .into()
}

/// Rows of the `[-]` viewport menu. Split and close are the bar's own messages; the maximise
/// row runs `VPMAX` / `VPMIN` (paper space only, as the command requires). The ViewCube and
/// UCS icon rows are toggles that run `NAVVCUBE` and `UCSICON ON|OFF`.
fn viewport_entries(bar: &ViewportLabel) -> Vec<MenuEntry> {
    let mut entries = Vec::new();
    if bar.model_space {
        entries.push(MenuEntry::item(
            "vp-menu-split-v",
            crate::tr!("viewport", "split-vertical"),
            Message::SplitModelViewport(false),
        ));
        entries.push(MenuEntry::item(
            "vp-menu-split-h",
            crate::tr!("viewport", "split-horizontal"),
            Message::SplitModelViewport(true),
        ));
        if bar.tile_count > 1 {
            entries.push(MenuEntry::item(
                "vp-menu-close",
                crate::tr!("viewport", "close"),
                Message::CloseModelViewport,
            ));
        }
    } else if bar.maximized {
        entries.push(MenuEntry::command(
            "vp-menu-restore",
            crate::t!("Restore Viewport").into_owned(),
            "VPMIN",
        ));
    } else {
        entries.push(MenuEntry::command(
            "vp-menu-maximize",
            crate::t!("Maximize Viewport").into_owned(),
            "VPMAX",
        ));
    }
    if !entries.is_empty() {
        entries.push(MenuEntry::Rule);
    }
    entries.push(MenuEntry::toggle(
        "vp-menu-viewcube",
        crate::t!("ViewCube").into_owned(),
        "NAVVCUBE",
        bar.viewcube_on,
    ));
    let ucs_command = if bar.ucs_on {
        "UCSICON OFF"
    } else {
        "UCSICON ON"
    };
    entries.push(MenuEntry::toggle(
        "vp-menu-ucs",
        crate::t!("UCS Icon").into_owned(),
        ucs_command,
        bar.ucs_on,
    ));
    entries
}

/// Label row of a viewport, in AutoCAD's order: `[-]` (viewport menu), `[Top]` (view menu)
/// and the visual-style picker. Each head opens its flyout; every flyout row runs an existing
/// command or message. The tile move handle stays on the bar, since dragging is not a command.
pub(super) fn viewport_controls<'a>(bar: ViewportLabel) -> Element<'a, Message> {
    let render_modes: Vec<RenderModeChoice> = crate::modules::view::visual_style::VISUAL_STYLES
        .iter()
        .map(|style| RenderModeChoice(style.mode))
        .collect();

    // [-] viewport menu.
    let viewport_head = plain_tooltip(
        label_head(
            bracketed("-"),
            bar.open_menu == Some(ViewportMenu::Viewport),
            Message::ToggleViewportMenu(ViewportMenu::Viewport),
            "vp-viewport-menu",
        ),
        crate::t!("Viewport Menu").into_owned(),
    );
    let viewport_menu = with_flyout(
        viewport_head,
        flyout_popup(viewport_entries(&bar), VIEWPORT_MENU_W),
        bar.open_menu == Some(ViewportMenu::Viewport),
        VIEWPORT_MENU_W,
        iced_aw::drop_down::Alignment::Bottom,
        Message::DismissViewportMenu,
    );

    // [Top] view menu: the name of the current view, then the ten standard views.
    let view_head = plain_tooltip(
        label_head(
            bracketed(&crate::t!(bar.view_name)),
            bar.open_menu == Some(ViewportMenu::View),
            Message::ToggleViewportMenu(ViewportMenu::View),
            "vp-view-menu",
        ),
        crate::t!("View").into_owned(),
    );
    let view_entries: Vec<MenuEntry> = VIEW_MENU_ITEMS
        .iter()
        .map(|&(id, label, command)| MenuEntry::command(id, crate::t!(label).into_owned(), command))
        .collect();
    let view_menu = with_flyout(
        view_head,
        flyout_popup(view_entries, VIEW_MENU_W),
        bar.open_menu == Some(ViewportMenu::View),
        VIEW_MENU_W,
        iced_aw::drop_down::Alignment::Bottom,
        Message::DismissViewportMenu,
    );

    // Visual style: the existing picker, with a live sample while the pointer moves over it.
    let picker_head = viewport_tooltip(
        label_head(
            row![
                text(format!("[{}]", RenderModeChoice(bar.render_mode)))
                    .size(11)
                    .wrapping(iced::advanced::text::Wrapping::None),
                crate::ui::icons::themed_arrow_toggle(bar.render_mode_menu_open, 9.0),
            ]
            .spacing(6)
            .align_y(iced::Center)
            .into(),
            bar.render_mode_menu_open,
            Message::ToggleRenderModeMenu(bar.render_mode),
            "vp-visual-style",
        ),
        crate::t!("Visual Style").into_owned(),
        "VISUALSTYLES",
    );

    let preview_mode = bar.render_mode_preview.unwrap_or(bar.render_mode);
    let mode_names: Vec<String> = render_modes.iter().map(|c| c.to_string()).collect();
    let dropdown_w = crate::ui::style::common::dropdown_popup_width(
        mode_names.iter().map(|s| s.as_str()),
        11.0,
        46.0,
        180.0,
    );

    let mut choices = column![].spacing(2).width(Length::Fill);
    for choice in render_modes {
        let highlighted = choice.0 == preview_mode;
        let selected = choice.0 == bar.render_mode;
        let checkmark = crate::ui::icons::themed_check_cell(selected);
        let label = text(choice.to_string())
            .size(11)
            .wrapping(iced::advanced::text::Wrapping::None);
        let row_content = row![checkmark, label]
            .spacing(6)
            .align_y(iced::alignment::Vertical::Center);
        let option = container(row_content)
            .padding([5, 8])
            .width(Length::Fill)
            .style(move |theme: &Theme| {
                let palette = theme.palette();
                let bg = if highlighted {
                    Some(Background::Color(palette.background.strong.color))
                } else {
                    None
                };
                let text_color = if highlighted || selected {
                    palette.background.strong.text
                } else {
                    palette.background.base.text
                };
                container::Style {
                    background: bg,
                    text_color: Some(text_color),
                    border: Border {
                        radius: 3.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }
            });
        choices = choices.push(
            mouse_area(option)
                .interaction(iced::mouse::Interaction::Pointer)
                .on_enter(Message::PreviewRenderMode(choice.0))
                .on_press(Message::SetRenderMode(choice.0)),
        );
    }
    let popup = container(choices)
        .padding(4)
        .width(Length::Fixed(dropdown_w))
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                text_color: Some(palette.background.weak.text),
                ..Default::default()
            }
        });
    let picker: Element<'a, Message> =
        iced_aw::DropDown::new(picker_head, popup, bar.render_mode_menu_open)
            .width(Length::Fixed(dropdown_w))
            .alignment(iced_aw::drop_down::Alignment::Bottom)
            .offset(3.0)
            .on_dismiss(Message::DismissRenderModeMenu)
            .into();

    // Thin vertical divider between control groups.
    let sep = || {
        container(iced::widget::Space::new().width(1.0).height(16.0)).style(|theme: &Theme| {
            iced::widget::container::Style {
                background: Some(Background::Color(
                    theme.palette().background.neutral.color.scale_alpha(0.7),
                )),
                ..Default::default()
            }
        })
    };

    let mut bar_row = row![viewport_menu, view_menu, picker]
        .spacing(3)
        .align_y(iced::alignment::Vertical::Center);
    // Drag handle: only meaningful with more than one model tile. It is a `mouse_area`
    // (not a button) so it fires on press-DOWN, letting the drag continue onto the target
    // pane to swap them.
    if bar.model_space && bar.tile_count > 1 {
        let drag = mouse_area(
            container(crate::ui::icons::themed_success(
                crate::ui::icons::MOVE,
                15.0,
            ))
            .padding([4, 6])
            .style(|_: &Theme| iced::widget::container::Style {
                border: Border {
                    radius: 3.0.into(),
                    ..Default::default()
                },
                ..Default::default()
            }),
        )
        .interaction(iced::mouse::Interaction::Grab)
        .on_press(Message::PaneMoveStart);
        let drag = viewport_tooltip(drag, crate::tr!("viewport", "move"), "VPORTS");
        bar_row = bar_row.push(sep()).push(drag);
    }

    container(bar_row)
        .padding(2)
        .style(|theme: &Theme| {
            let palette = theme.palette();
            iced::widget::container::Style {
                background: Some(Background::Color(
                    palette.background.weak.color.scale_alpha(0.92),
                )),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}

// ── Dynamic-input field formatting ─────────────────────────────────────────

/// Short prefix shown before a dynamic-input box's value.
/// The string shown inside a dynamic-input box: the typed buffer when the
/// field is locked, otherwise the live value derived from the cursor
/// world position (and the base point for polar quantities).
pub(super) fn dyn_component_value(
    f: &DynFieldEntry,
    w: glam::DVec3,
    base: Option<glam::DVec3>,
    xf: &super::super::helpers::UcsXform,
    comma_cartesian: bool,
    absolute: bool,
    point_direction: bool,
) -> String {
    if let Some(b) = &f.buffer {
        return b.clone();
    }
    let b = base.unwrap_or(glam::DVec3::ZERO);
    let p = xf.to_ucs(w);
    // Relative deltas and the polar angle read in the active UCS plane. The
    // delta is offset-invariant, so only the axis rotation matters (identity
    // xf reproduces the world-frame deltas).
    let d = xf.vec_to_ucs(w - b);
    let dx = d.x as f64;
    let dy = d.y as f64;
    // When a base point exists (DYN-on after the first pick) the cartesian
    // fields show relative deltas — matching the typed-value convention
    // in `dyn_resolve_point` so the live preview and the committed
    // coordinate use the same frame. See #35.
    let relative = base.is_some() && !absolute;
    // Width / Height read as unsigned magnitudes (the sign is taken from the
    // cursor side on commit), matching the rectangle's two-edge entry. But once
    // the user separates the values with `,` the entry is a cartesian
    // coordinate pair, so the fields read as signed X/Y deltas to match the
    // committed point (#269).
    let wh = matches!(
        f.role,
        crate::command::DynRole::Width | crate::command::DynRole::Height
    ) && relative
        && !comma_cartesian;
    match f.component {
        DynComponent::X if relative => crate::entities::common::format_length(if wh { dx.abs() } else { dx }),
        DynComponent::Y if relative => crate::entities::common::format_length(if wh { dy.abs() } else { dy }),
        DynComponent::Z if relative => crate::entities::common::format_length(d.z),
        DynComponent::X => crate::entities::common::format_length(p.x),
        DynComponent::Y => crate::entities::common::format_length(p.y),
        DynComponent::Z => crate::entities::common::format_length(p.z),
        // Scaled by the role so a diameter box reads twice the radius.
        DynComponent::Distance => {
            crate::entities::common::format_length(
                (dx * dx + dy * dy).sqrt() * f.role.value_scale() as f64,
            )
        }
        // Shared rule: unsigned magnitude of the short angle, so CW (below the
        // reference axis) reads positive (e.g. 30°, not -30°/330°). The
        // committed value stays signed (see dyn_resolve_point).
        DynComponent::Angle => {
            let units = crate::entities::common::unit_context();
            if point_direction && (units.angbase.abs() > 1e-12 || units.angdir_cw) {
                return crate::entities::common::format_direction(dy.atan2(dx));
            }
            crate::entities::common::format_angle(
                (crate::command::dyn_display_angle_deg(dy.atan2(dx) as f32) as f64).to_radians(),
            )
        }
        // Typed-only scalar — no geometric value to track when empty.
        DynComponent::Scalar => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::view::viewport_chrome::current_view_name;
    use crate::app::{Message, OpenCADStudio};
    use crate::scene::pipeline::viewcube::FACE_TOP;
    use crate::scene::CubeRegion;
    use crate::ui::statusbar::statusbar_config::StatusPill;
    use codec::entities::ViewportRenderMode as M;
    use iced::widget::Id;
    use iced_test::core::Settings;
    use iced_test::simulator::Simulator;
    use std::sync::atomic::Ordering;

    /// Label row of a viewport with the default state: the top view, ViewCube and UCS icon on.
    fn label(render_mode: M, model_space: bool, tile_count: usize) -> ViewportLabel {
        ViewportLabel {
            render_mode,
            model_space,
            tile_count,
            maximized: false,
            viewcube_on: true,
            ucs_on: true,
            view_name: "Top",
            open_menu: None,
            render_mode_menu_open: false,
            render_mode_preview: None,
        }
    }

    #[test]
    fn test_viewport_controls_construction() {
        for style in crate::modules::view::visual_style::VISUAL_STYLES {
            let _el = viewport_controls(label(style.mode, true, 1));
            let mut open = label(style.mode, false, 2);
            open.open_menu = Some(ViewportMenu::Viewport);
            open.render_mode_menu_open = true;
            open.render_mode_preview = Some(M::Wireframe3D);
            let _el_open = viewport_controls(open);
        }
    }

    // ── The label row, its flyouts and the navigation bar, through the app view ──

    fn window() -> iced::Size {
        iced::Size::new(1600.0, 900.0)
    }

    /// A new drawing whose model viewport has a known size, so the ViewCube and the
    /// navigation bar are placed as they are in a window.
    fn drawing() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (1200.0, 800.0);
        app
    }

    /// Whether the app view shows the element `id`.
    fn shows(app: &OpenCADStudio, id: &'static str) -> bool {
        let mut ui = Simulator::with_size(Settings::default(), window(), app.view_main());
        ui.find(Id::new(id)).is_ok()
    }

    /// Clicks the element `id` in the app view and returns the one message it sends.
    fn click(app: &OpenCADStudio, id: &'static str) -> Message {
        let mut ui = Simulator::with_size(Settings::default(), window(), app.view_main());
        ui.click(Id::new(id))
            .unwrap_or_else(|error| panic!("{id} is not on the view: {error:?}"));
        let mut messages: Vec<Message> = ui.into_messages().collect();
        assert_eq!(messages.len(), 1, "{id} should send exactly one message");
        messages.remove(0)
    }

    /// Runs a command the way the command line does and finishes its tasks.
    fn run(app: &mut OpenCADStudio, command: &str) {
        let task = app.dispatch_command(command);
        app.drive_headless_task(task).unwrap();
    }

    /// The view name the `[Top]` label would show for the active viewport now.
    fn view_name(app: &OpenCADStudio) -> &'static str {
        current_view_name(app.tabs[app.active_tab].scene.active_gaze_dir())
    }

    /// The message a flyout row wraps, if the message is a flyout row.
    fn row_message(message: &Message) -> Option<&Message> {
        match message {
            Message::ViewportMenuRun(inner) => Some(inner.as_ref()),
            _ => None,
        }
    }

    /// The command a flyout row runs, if it runs a command.
    fn row_command(message: &Message) -> Option<&str> {
        match row_message(message)? {
            Message::Command(command) => Some(command.as_str()),
            _ => None,
        }
    }

    #[test]
    fn each_view_menu_item_runs_its_view_command_and_lands_on_that_view() {
        for (id, label, command) in VIEW_MENU_ITEMS {
            let mut app = drawing();
            assert_eq!(
                view_name(&app),
                "Top",
                "a new drawing starts on the top view"
            );
            // Top is checked while already at Top too: a view menu item lands on its view.
            let _ = app.update(Message::ToggleViewportMenu(ViewportMenu::View));
            let message = click(&app, id);
            assert_eq!(
                row_command(&message),
                Some(command),
                "{id} sent {message:?}"
            );
            let task = app.update(message);
            app.drive_headless_task(task).unwrap();
            assert_eq!(
                app.viewport_menu, None,
                "{label} should close the view menu"
            );
            assert_eq!(view_name(&app), label, "{label} did not land on its view");
        }
    }

    #[test]
    fn view_presets_land_on_their_view_even_when_already_there() {
        let mut app = drawing();
        // VIEW is not a ViewCube click: asking for the view the camera is already in keeps it.
        for (command, name) in [
            ("VIEW TOP", "Top"),
            ("VIEW TOP", "Top"),
            ("VIEW SWISO", "SW Isometric"),
            ("VIEW SWISO", "SW Isometric"),
            ("VIEW BOTTOM", "Bottom"),
            ("VIEW BOTTOM", "Bottom"),
        ] {
            run(&mut app, command);
            assert_eq!(view_name(&app), name, "{command} did not land on {name}");
        }
    }

    #[test]
    fn viewcube_clicks_still_flip_when_the_camera_is_already_there() {
        let mut app = drawing();
        // Clicking the face the camera already looks at flips to the opposite face.
        let _ = app.update(Message::ViewCubeSnap(CubeRegion::Face(FACE_TOP)));
        assert_eq!(
            view_name(&app),
            "Bottom",
            "the top face did not flip from Top"
        );
        // The same face is no longer the current view, so it snaps to Top.
        let _ = app.update(Message::ViewCubeSnap(CubeRegion::Face(FACE_TOP)));
        assert_eq!(view_name(&app), "Top");
        // The compass (world-frame) cardinal flips the same way.
        let _ = app.update(Message::ViewCubeSnapWorld(CubeRegion::Face(FACE_TOP)));
        assert_eq!(
            view_name(&app),
            "Bottom",
            "the compass click did not flip from Top"
        );
    }

    #[test]
    fn the_label_heads_open_their_flyouts() {
        let app = drawing();
        assert!(matches!(
            click(&app, "vp-viewport-menu"),
            Message::ToggleViewportMenu(ViewportMenu::Viewport)
        ));
        assert!(matches!(
            click(&app, "vp-view-menu"),
            Message::ToggleViewportMenu(ViewportMenu::View)
        ));
        assert!(matches!(
            click(&app, "vp-visual-style"),
            Message::ToggleRenderModeMenu(_)
        ));
    }

    #[test]
    fn the_viewport_menu_keeps_split_close_and_the_viewcube_and_ucs_toggles() {
        let mut app = drawing();
        let _ = app.update(Message::ToggleViewportMenu(ViewportMenu::Viewport));

        let split = click(&app, "vp-menu-split-v");
        assert!(
            matches!(
                row_message(&split),
                Some(Message::SplitModelViewport(false))
            ),
            "{split:?}"
        );
        let split = click(&app, "vp-menu-split-h");
        assert!(
            matches!(row_message(&split), Some(Message::SplitModelViewport(true))),
            "{split:?}"
        );
        assert_eq!(
            row_command(&click(&app, "vp-menu-viewcube")),
            Some("NAVVCUBE")
        );
        // The UCS icon is on, so its row turns it off.
        assert_eq!(
            row_command(&click(&app, "vp-menu-ucs")),
            Some("UCSICON OFF")
        );
        assert!(!shows(&app, "vp-menu-close"), "Close needs a second tile");

        let _ = app.update(Message::SplitModelViewport(false));
        let close = click(&app, "vp-menu-close");
        assert!(
            matches!(row_message(&close), Some(Message::CloseModelViewport)),
            "{close:?}"
        );
    }

    #[test]
    fn the_navigation_bar_buttons_run_pan_zoom_extents_and_orbit() {
        let mut app = drawing();
        let i = app.active_tab;

        // Each button runs its command through the flyout row path (which also closes any
        // open flyout) and the command's own handler does the work.
        let pan = click(&app, "vp-nav-pan");
        assert_eq!(row_command(&pan), Some("PAN"), "{pan:?}");
        let task = app.update(pan);
        app.drive_headless_task(task).unwrap();
        assert!(app.tabs[i].pan_mode, "Pan did not arm pan mode");

        for (id, command) in [
            ("vp-nav-zoom-extents", "ZOOM EXTENTS"),
            ("vp-nav-orbit", "3DORBIT"),
        ] {
            let message = click(&app, id);
            assert_eq!(
                row_command(&message),
                Some(command),
                "{id} sent {message:?}"
            );
            let task = app.update(message);
            app.drive_headless_task(task).unwrap();
        }
        assert!(app.tabs[i].orbit_mode, "Orbit did not arm orbit mode");
    }

    #[test]
    fn the_zoom_flyout_offers_zoom_extents_window_in_and_out() {
        let mut app = drawing();
        let caret = click(&app, "vp-nav-zoom-menu");
        assert!(
            matches!(caret, Message::ToggleViewportMenu(ViewportMenu::Zoom)),
            "{caret:?}"
        );
        for (id, command) in [
            ("vp-zoom-extents", "ZOOM EXTENTS"),
            ("vp-zoom-window", "ZOOM WINDOW"),
            ("vp-zoom-in", "ZOOM IN"),
            ("vp-zoom-out", "ZOOM OUT"),
        ] {
            let _ = app.update(Message::ToggleViewportMenu(ViewportMenu::Zoom));
            let message = click(&app, id);
            assert_eq!(
                row_command(&message),
                Some(command),
                "{id} sent {message:?}"
            );
            let task = app.update(message);
            app.drive_headless_task(task).unwrap();
            assert_eq!(app.viewport_menu, None, "{id} should close the zoom flyout");
        }
    }

    #[test]
    fn the_navigation_bar_is_absent_when_the_viewcube_has_no_room() {
        let app = drawing();
        assert!(
            shows(&app, "vp-nav-pan"),
            "the navigation bar shows with the ViewCube"
        );

        // A bar this wide leaves the ViewCube no room, so the navigation bar goes with it.
        // Each view build re-measures the bar, so the width is set before every check.
        for id in ["vp-nav-pan", "vp-nav-orbit"] {
            app.render_bar_w
                .store(10_000f32.to_bits(), Ordering::Relaxed);
            assert!(!shows(&app, id), "{id} shows with no room for the ViewCube");
        }
    }

    #[test]
    fn the_grid_and_snap_toggles_stay_on_the_status_bar() {
        let app = drawing();
        assert!(
            shows(&app, StatusPill::Grid.id()),
            "Grid left the status bar"
        );
        assert!(
            shows(&app, StatusPill::Snap.id()),
            "Snap left the status bar"
        );
    }

    use crate::ui::style::common::wcag_contrast;

    #[test]
    fn test_visual_style_dropdown_contrast_across_all_themes() {
        for theme in &crate::app::config::all_themes() {
            let p = theme.palette();
            let bg = p.background.weak.color;

            // 1. Text contrast (WCAG standard AA for normal text is >= 4.5:1, large/ui >= 3:1):
            let strong_text = p.background.strong.text;
            let text_contrast = wcag_contrast(strong_text, bg);
            assert!(
                text_contrast >= 4.5,
                "Theme {:?} selected text contrast {:.2} on background is too low",
                theme,
                text_contrast
            );

            let base_text = p.background.base.text;
            let base_contrast = wcag_contrast(base_text, bg);
            assert!(
                base_contrast >= 4.5,
                "Theme {:?} unselected text contrast {:.2} on background is too low",
                theme,
                base_contrast
            );

            // 2. Checkmark contrast:
            let pri = p.primary.base.color;
            let pri_contrast = wcag_contrast(pri, bg);
            let tick_color = if pri_contrast >= 2.0 {
                pri
            } else {
                p.background.base.text
            };
            let final_tick_contrast = wcag_contrast(tick_color, bg);
            assert!(
                final_tick_contrast >= 2.0,
                "Theme {:?} tick contrast {:.2} on background is too low",
                theme,
                final_tick_contrast
            );
        }
    }

    #[test]
    fn test_visual_style_dropdown_width_accommodates_all_items() {
        let max_label_len = crate::modules::view::visual_style::VISUAL_STYLES
            .iter()
            .map(|c| c.label.chars().count())
            .max()
            .unwrap_or(0);
        let dropdown_w = crate::ui::style::common::dropdown_popup_width(
            crate::modules::view::visual_style::VISUAL_STYLES
                .iter()
                .map(|c| c.label),
            11.0,
            46.0,
            180.0,
        );

        // Longest default label is "Gouraud Shaded + Edges" (22 chars)
        assert_eq!(max_label_len, 22);
        // Computed width should easily fit the 22-char label + checkmark + padding
        assert!(dropdown_w >= 210.0);

        // CJK labels count wide characters double
        let cjk_labels = ["二维线框", "着色+边"];
        let cjk_w = crate::ui::style::common::dropdown_popup_width(
            cjk_labels.iter().copied(),
            11.0,
            46.0,
            180.0,
        );
        assert_eq!(cjk_w, 180.0);

        for style in crate::modules::view::visual_style::VISUAL_STYLES {
            assert!(!style.label.contains('\n'), "Label should be a single line");
        }
    }
}
