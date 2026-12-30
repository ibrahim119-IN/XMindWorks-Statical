use super::super::Message;
use super::controls::{flyout_popup, viewport_tooltip, MenuEntry};
use crate::app::ViewportMenu;
use crate::scene::{VIEWCUBE_PAD, VIEWCUBE_PX, VIEWCUBE_REGION_PX};
use iced::widget::{button, column, container, mouse_area, stack, Space};
use iced::{Background, Border, Element, Length, Theme};

// ── ViewCube navigation controls (home / roll / nudge / UCS) ───────────────

/// Place `el` at pixel offset (x, y) inside a fill layer (top-left origin).
fn vc_place<'a>(x: f32, y: f32, el: Element<'a, Message>) -> Element<'a, Message> {
    iced::widget::pin(el)
        .position(iced::Point::new(x.max(0.0), y.max(0.0)))
        .into()
}

/// Style of the borderless navigation buttons: a primary tint while hovered or pressed.
fn nav_button_style(theme: &Theme, status: button::Status) -> button::Style {
    button::Style {
        background: matches!(status, button::Status::Hovered | button::Status::Pressed)
            .then_some(Background::Color(theme.palette().primary.weak.color)),
        border: Border {
            radius: 3.0.into(),
            ..Default::default()
        },
        text_color: theme.palette().background.base.text,
        ..Default::default()
    }
}

/// Borderless square icon button used by the ViewCube nav controls.
fn vc_btn<'a>(content: Element<'a, Message>, size: f32, msg: Message) -> Element<'a, Message> {
    button(
        container(content)
            .width(iced::Length::Fixed(size))
            .height(iced::Length::Fixed(size))
            .center_x(iced::Length::Fixed(size))
            .center_y(iced::Length::Fixed(size)),
    )
    .padding(0)
    .on_press(msg)
    .style(nav_button_style)
    .into()
}

/// Overlay of home / roll / nudge controls sized to the whole nav region, so
/// the caller can position it exactly like the cube hit area.
pub(super) fn viewcube_nav_controls<'a>(
    viewport: Option<codec::Handle>,
) -> Element<'a, Message> {
    use crate::scene::NudgeDir;
    use crate::ui::icons;
    let r = VIEWCUBE_REGION_PX;
    let c = r * 0.5;
    let cube_half = VIEWCUBE_PX as f32 * 0.36; // VIEWCUBE_PX * VIEWCUBE_SCALE
    let nr = cube_half + 6.0; // nudge triangle distance from centre
    const BTN: f32 = 16.0;
    const TRI: f32 = 9.0;
    let ctr = |cx: f32, cy: f32, s: f32| (cx - s * 0.5, cy - s * 0.5);

    // Home top-left, roll arrows top-right.
    let (rax, ray) = (r - 2.0 * BTN - 4.0, 2.0);
    let (rbx, rby) = (r - BTN - 2.0, 2.0);
    // Nudge triangles pointing inward at the four cube faces.
    let (tux, tuy) = ctr(c, c - nr, TRI);
    let (tdx, tdy) = ctr(c, c + nr, TRI);
    let (tlx, tly) = ctr(c - nr, c, TRI);
    let (trx, try_) = ctr(c + nr, c, TRI);

    // Bottom layer: the cube/cardinal hit area covering the whole region. The
    // control buttons sit ABOVE it in the same stack, so a click on a button is
    // caught by the button while a click on the cube (or empty space) falls
    // through to this mouse_area → ViewportClick. Moves keep cursor_pos current.
    let cube_hit = mouse_area(
        Space::new()
            .width(iced::Length::Fixed(r))
            .height(iced::Length::Fixed(r)),
    )
    .on_move(move |point| Message::CursorMoved(point, viewport))
    .on_press(Message::ViewportClick(viewport));

    let controls = stack![
        cube_hit,
        vc_place(
            3.0,
            3.0,
            vc_btn(icons::themed_home(13.0), BTN, Message::ViewCubeHome)
        ),
        vc_place(
            rax,
            ray,
            vc_btn(icons::themed_undo(12.0, true), BTN, Message::ViewCubeRoll(false))
        ),
        vc_place(
            rbx,
            rby,
            vc_btn(icons::themed_redo(12.0, true), BTN, Message::ViewCubeRoll(true))
        ),
        vc_place(
            tux,
            tuy,
            vc_btn(
                icons::themed_arrow_down(8.0),
                TRI,
                Message::ViewCubeNudge(NudgeDir::Up)
            )
        ),
        vc_place(
            tdx,
            tdy,
            vc_btn(
                icons::themed_arrow_up(8.0),
                TRI,
                Message::ViewCubeNudge(NudgeDir::Down)
            )
        ),
        vc_place(
            tlx,
            tly,
            vc_btn(
                icons::themed_arrow_right(8.0),
                TRI,
                Message::ViewCubeNudge(NudgeDir::Left)
            )
        ),
        vc_place(
            trx,
            try_,
            vc_btn(
                icons::themed_arrow_left(8.0),
                TRI,
                Message::ViewCubeNudge(NudgeDir::Right)
            )
        ),
    ];

    container(controls)
        .width(iced::Length::Fixed(r))
        .height(iced::Length::Fixed(r))
        .into()
}

/// Fixed width of the UCS picker, so it can be centred under the cube.
pub(super) const UCS_PICKER_W: f32 = 84.0;

/// The WCS / named-UCS selector shown under the cube. `names` is the
/// epoch-memoised `Scene::cached_ucs_names` Arc (#34) — a refcount bump per
/// frame instead of N String clones.
pub(super) fn viewcube_ucs_picker<'a>(
    current: String,
    names: std::sync::Arc<[String]>,
) -> Element<'a, Message> {
    let mut options = vec!["WCS".to_string()];
    options.extend(names.iter().cloned());
    let selected = if current.is_empty() {
        "WCS".to_string()
    } else {
        current
    };
    iced::widget::pick_list(Some(selected), options, |value| value.to_string())
        .on_select(Message::SetViewcubeUcs)
        .text_size(11)
        .padding([2, 6])
        // Fixed width so the caller can centre it under the cube centre with a
        // simple half-width offset (content-sized width would drift off-centre).
        .width(iced::Length::Fixed(UCS_PICKER_W))
        .style(move |theme: &Theme, _| {
            let palette = theme.palette();
            iced::widget::pick_list::Style {
            background: Background::Color(palette.background.weak.color),
            border: Border {
                radius: 3.0.into(),
                color: palette.background.neutral.color,
                width: 1.0,
                ..Default::default()
            },
            text_color: palette.background.base.text,
            placeholder_color: palette.background.base.text.scale_alpha(0.68),
            handle_color: palette.background.base.text,
            }
        })
        .into()
}

// ── Viewport navigation bar: Pan, Zoom Extents (zoom flyout), Orbit ───────────

static ZOOM_EXTENTS_ICON: &[u8] = include_bytes!("../../../assets/icons/zoom_ext.svg");
static ORBIT_ICON: &[u8] = include_bytes!("../../../assets/icons/orbit.svg");

/// Side of one navigation button, and the height of the zoom caret under Zoom Extents.
const NAV_CELL: f32 = 26.0;
const NAV_CARET_H: f32 = 10.0;
/// Padding inside the navigation bar's frame.
const NAV_PAD: f32 = 2.0;
/// Height of the WCS selector under the cube (text size 11 with its padding and border).
const UCS_PICKER_H: f32 = 22.0;
/// Width of the zoom flyout.
const ZOOM_MENU_W: f32 = 140.0;

/// Width and height of the navigation bar's frame.
pub(super) const NAV_BAR_W: f32 = NAV_CELL + 2.0 * NAV_PAD;
pub(super) const NAV_BAR_H: f32 = 3.0 * NAV_CELL + NAV_CARET_H + 2.0 * NAV_PAD;
/// Top of the navigation bar from the top of the cube hit area: the cube, a 10 px gap,
/// the WCS selector and a 6 px gap.
pub(super) const NAV_BAR_TOP: f32 = VIEWCUBE_REGION_PX + 10.0 + UCS_PICKER_H + 6.0;

/// Whether a model tile `tile_h` px tall holds the navigation bar below the cube, with the
/// cube's padding above and below it.
pub(super) fn nav_bar_fits(tile_h: f32) -> bool {
    VIEWCUBE_PAD + NAV_BAR_TOP + NAV_BAR_H + VIEWCUBE_PAD <= tile_h
}

/// One navigation button: its icon, a tooltip naming the command, and the command it runs.
fn nav_cell<'a>(
    bytes: &'static [u8],
    id: &'static str,
    title: String,
    command: &'static str,
) -> Element<'a, Message> {
    // The button closes any open flyout as it runs, including the zoom flyout it sits under.
    let button = vc_btn(
        crate::ui::icons::themed(bytes, 15.0),
        NAV_CELL,
        Message::ViewportMenuRun(Box::new(Message::Command(command.to_string()))),
    );
    container(viewport_tooltip(button, title, command))
        .id(iced::widget::Id::new(id))
        .into()
}

/// The caret under Zoom Extents: it opens the zoom flyout.
fn zoom_caret<'a>() -> Element<'a, Message> {
    let caret = button(
        container(crate::ui::icons::themed_arrow_down(7.0))
            .width(Length::Fixed(NAV_CELL))
            .height(Length::Fixed(NAV_CARET_H))
            .center_x(Length::Fixed(NAV_CELL))
            .center_y(Length::Fixed(NAV_CARET_H)),
    )
    .padding(0)
    .on_press(Message::ToggleViewportMenu(ViewportMenu::Zoom))
    .style(nav_button_style);
    container(caret)
        .id(iced::widget::Id::new("vp-nav-zoom-menu"))
        .into()
}

/// The navigation bar under the ViewCube and its WCS selector: Pan, Zoom Extents (its
/// flyout holds Zoom Extents, Zoom Window, Zoom In and Zoom Out) and Orbit. Each button
/// runs the existing command it names. `zoom_open` says whether the zoom flyout is open.
pub(super) fn viewcube_nav_bar<'a>(zoom_open: bool) -> Element<'a, Message> {
    let pan = nav_cell(
        crate::ui::icons::pan_icon(),
        "vp-nav-pan",
        crate::t!("Pan").into_owned(),
        "PAN",
    );
    let extents = nav_cell(
        ZOOM_EXTENTS_ICON,
        "vp-nav-zoom-extents",
        crate::t!("Zoom Extents").into_owned(),
        "ZOOM EXTENTS",
    );
    let orbit = nav_cell(
        ORBIT_ICON,
        "vp-nav-orbit",
        crate::t!("Orbit").into_owned(),
        "3DORBIT",
    );

    let zoom_cell = column![extents, zoom_caret()].width(Length::Fixed(NAV_CELL));
    let zoom_popup = flyout_popup(
        vec![
            MenuEntry::command(
                "vp-zoom-extents",
                crate::t!("Zoom Extents").into_owned(),
                "ZOOM EXTENTS",
            ),
            MenuEntry::command(
                "vp-zoom-window",
                crate::t!("Zoom Window").into_owned(),
                "ZOOM WINDOW",
            ),
            MenuEntry::command("vp-zoom-in", crate::t!("Zoom In").into_owned(), "ZOOM IN"),
            MenuEntry::command(
                "vp-zoom-out",
                crate::t!("Zoom Out").into_owned(),
                "ZOOM OUT",
            ),
        ],
        ZOOM_MENU_W,
    );
    // The flyout opens to the left of the bar, since the bar sits on the right edge.
    let zoom: Element<'a, Message> = iced_aw::DropDown::new(zoom_cell, zoom_popup, zoom_open)
        .width(Length::Fixed(ZOOM_MENU_W))
        .alignment(iced_aw::drop_down::Alignment::Start)
        .offset(4.0)
        .on_dismiss(Message::DismissViewportMenu)
        .into();

    let frame = container(column![pan, zoom, orbit].width(Length::Fixed(NAV_CELL)))
        .padding(NAV_PAD)
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(
                theme.palette().background.weak.color.scale_alpha(0.92),
            )),
            border: Border {
                color: theme.palette().background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
        });
    // Opaque, so a click on the bar's frame does not reach the drawing beneath it.
    iced::widget::opaque(frame)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_navigation_bar_needs_a_tile_tall_enough_for_it_below_the_cube() {
        let needed = VIEWCUBE_PAD + NAV_BAR_TOP + NAV_BAR_H + VIEWCUBE_PAD;
        assert!(nav_bar_fits(needed));
        assert!(!nav_bar_fits(needed - 1.0));
        assert!(
            NAV_BAR_TOP > VIEWCUBE_REGION_PX,
            "the bar should sit below the cube"
        );
    }
}
