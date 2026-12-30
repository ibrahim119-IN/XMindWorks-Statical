//! The plot preview window (AutoCAD's Preview): the sheet a plot would print,
//! rasterised from the plot's own PDF, with zoom (buttons, or the wheel about
//! the cursor), pan by dragging with the left or middle button, Plot and Close.
//! PREVIEW and the Plot dialog's Preview button open it.

use crate::app::Message;
use crate::t;
use crate::ui::style::common::muted_style as muted;
use iced::mouse;
use iced::widget::canvas::{self, Action, Geometry};
use iced::widget::{button, canvas as canvas_widget, column, container, row, text, Space};
use iced::{Background, Element, Length, Point, Rectangle, Size, Theme};

/// Width in pixels of the sheet at zoom 100 %: the fitted width in the window.
const FIT_WIDTH_PX: f32 = 760.0;

/// The rendered sheet and what the window needs to show and act on it.
#[derive(Clone, Debug)]
pub struct PlotPreview {
    /// The raster of the first page of the plot's PDF.
    pub image: iced::widget::image::Handle,
    /// Pixel size of the raster; its aspect is the sheet's.
    pub width_px: u32,
    pub height_px: u32,
    /// Size of the previewed sheet in millimetres.
    pub sheet_mm: (f64, f64),
    /// Zoom on the fitted sheet; 1.0 is fitted.
    pub zoom: f32,
    /// The sheet centre's offset from the centre of the window, in pixels at the
    /// current zoom; (0, 0) shows the sheet centred.
    pub pan: (f32, f32),
    /// Notices of the plot (a hatch pattern cut short, and the like).
    pub notices: Vec<String>,
    /// The plot's PDF bytes, for "Open in PDF viewer".
    pub pdf: std::sync::Arc<Vec<u8>>,
    /// The Plot dialog reopens when the preview closes (it was opened from it).
    pub return_to_dialog: bool,
}

fn button_style(primary: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |theme, status| {
        if primary {
            button::primary(theme, status)
        } else {
            button::secondary(theme, status)
        }
    }
}

pub fn view_window<'a>(
    preview: &'a PlotPreview,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    let zoom = preview.zoom.max(0.05);
    let (sheet_w, sheet_h) = preview.sheet_mm;

    let toolbar = row![
        button(text(t!("Zoom in")).size(11))
            .on_press(Message::PlotPreviewZoom(1.25))
            .style(button_style(false))
            .padding([4, 10]),
        button(text(t!("Zoom out")).size(11))
            .on_press(Message::PlotPreviewZoom(0.8))
            .style(button_style(false))
            .padding([4, 10]),
        button(text(t!("Fit")).size(11))
            .on_press(Message::PlotPreviewFit)
            .style(button_style(false))
            .padding([4, 10]),
        text(format!(
            "{:.0} × {:.0} mm · {:.0} %",
            sheet_w,
            sheet_h,
            zoom * 100.0
        ))
        .size(11)
        .style(muted),
        Space::new().width(Length::Fill),
        button(text(t!("Open in PDF viewer")).size(11))
            .on_press(Message::PlotPreviewViewer)
            .style(button_style(false))
            .padding([4, 10]),
        button(text(t!("Plot")).size(11))
            .on_press(Message::PlotPreviewPlot)
            .style(button_style(true))
            .padding([4, 16]),
        button(text(t!("Close")).size(11))
            .on_press(Message::PlotPreviewClose)
            .style(button_style(false))
            .padding([4, 12]),
    ]
    .spacing(6)
    .align_y(iced::Center);

    let mut notes = column![].spacing(2);
    for notice in &preview.notices {
        notes = notes.push(text(notice.clone()).size(11).style(muted));
    }

    // The sheet is drawn by a canvas that owns the wheel and drag gestures; the
    // container clips it to the window.
    let body = container(
        canvas_widget(SheetCanvas { preview })
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .clip(true)
    .style(|theme: &Theme| container::Style {
        background: Some(Background::Color(theme.palette().background.weak.color)),
        ..Default::default()
    })
    .padding(4)
    .width(sizing.width)
    .height(sizing.height);

    container(
        column![
            toolbar,
            notes,
            body,
        ]
        .spacing(8),
    )
    .padding(12)
    .width(sizing.width)
    .height(sizing.height)
    .into()
}

/// The pointer state of the sheet canvas: its last absolute position while a
/// drag button is held.
#[derive(Default)]
pub struct SheetDrag {
    last: Option<Point>,
}

/// Draws the sheet at the preview's zoom and pan, and turns the wheel and the
/// drag into preview messages. The update owner holds zoom and pan.
struct SheetCanvas<'a> {
    preview: &'a PlotPreview,
}

impl SheetCanvas<'_> {
    /// The sheet's rectangle in the canvas: the fitted width at the zoom, centred
    /// in the canvas and moved by the pan.
    fn sheet_rect(&self, bounds: Rectangle) -> Rectangle {
        let zoom = self.preview.zoom.max(0.05);
        let width = FIT_WIDTH_PX * zoom;
        let height = width * self.preview.height_px as f32 / self.preview.width_px.max(1) as f32;
        let (pan_x, pan_y) = self.preview.pan;
        Rectangle::new(
            Point::new(
                bounds.width / 2.0 + pan_x - width / 2.0,
                bounds.height / 2.0 + pan_y - height / 2.0,
            ),
            Size::new(width, height),
        )
    }
}

impl canvas::Program<Message> for SheetCanvas<'_> {
    type State = SheetDrag;

    fn update(
        &self,
        state: &mut SheetDrag,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> Option<Action<Message>> {
        use iced::mouse::{Button, Event as Mouse, ScrollDelta};
        use iced::Event;
        match event {
            Event::Mouse(Mouse::WheelScrolled { delta }) => {
                let at = cursor.position_in(bounds)?;
                let lines = match delta {
                    ScrollDelta::Lines { y, .. } => *y,
                    ScrollDelta::Pixels { y, .. } => *y / 40.0,
                };
                let offset = (at.x - bounds.width / 2.0, at.y - bounds.height / 2.0);
                Some(
                    Action::publish(Message::PlotPreviewWheel {
                        lines,
                        cursor: offset,
                    })
                    .and_capture(),
                )
            }
            Event::Mouse(Mouse::ButtonPressed(Button::Left | Button::Middle)) => {
                cursor.position_in(bounds)?;
                state.last = cursor.position();
                state.last.map(|_| Action::capture())
            }
            Event::Mouse(Mouse::CursorMoved { .. }) => {
                let last = state.last?;
                let now = cursor.position()?;
                state.last = Some(now);
                Some(
                    Action::publish(Message::PlotPreviewPan(now.x - last.x, now.y - last.y))
                        .and_capture(),
                )
            }
            Event::Mouse(Mouse::ButtonReleased(Button::Left | Button::Middle)) => {
                state.last.take()?;
                Some(Action::capture())
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &SheetDrag,
        bounds: Rectangle,
        cursor: mouse::Cursor,
    ) -> mouse::Interaction {
        if state.last.is_some() {
            mouse::Interaction::Grabbing
        } else if cursor.is_over(bounds) {
            mouse::Interaction::Grab
        } else {
            mouse::Interaction::default()
        }
    }

    fn draw(
        &self,
        _state: &SheetDrag,
        renderer: &iced::Renderer,
        _theme: &Theme,
        bounds: Rectangle,
        _cursor: mouse::Cursor,
    ) -> Vec<Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let sheet = self.sheet_rect(bounds);
        frame.draw_image(sheet, &self.preview.image);
        frame.stroke_rectangle(
            sheet.position(),
            sheet.size(),
            canvas::Stroke::default()
                .with_color(iced::Color::from_rgb(0.55, 0.55, 0.55))
                .with_width(1.0),
        );
        vec![frame.into_geometry()]
    }
}
