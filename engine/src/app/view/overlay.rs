use super::super::Message;
use iced::advanced::layout;
use iced::advanced::mouse;
use iced::advanced::overlay;
use iced::advanced::renderer;
use iced::advanced::widget;
use iced::advanced::{Layout, Shell, Widget};
use iced::widget::{
    button, column, container, mouse_area, row, scrollable, stack, text, text_input, Space,
};
use iced::{Background, Border, Color, Element, Event, Fill, Length, Point, Rectangle, Size, Theme, Vector};
use super::super::mtext_editor::{caret_local, offset_at_local, MTextEditorState};
use crate::t;
use crate::ui::popup::context_menu::{ContextMenu, MenuIcon, MenuItem, MenuRow, MENU_PAD_TOP, MENU_ROW_H};

pub(super) fn position_canvas_overlay<'a>(
    anchor: iced::Point,
    panel: Element<'a, Message>,
) -> Element<'a, Message> {
    iced::widget::pin(iced::widget::opaque(panel))
        .position(iced::Point::new(anchor.x.max(0.0), anchor.y.max(0.0)))
        .into()
}

// ── In-place MText editor overlay ───────────────────────────────────────────

/// Widget id for the MText editor's text area (focused when Edit mode opens).
pub(in crate::app) const MTEXT_TEXT_ID: &str = "mtext_editor_text";

/// Widget id for the in-place TEXT editor's input (focused when it opens).
pub(in crate::app) const TEXT_INLINE_ID: &str = "text_inline_input";

/// In-place single-line TEXT editor: a plain text-entry box (no formatting
/// toolbar), anchored at the insertion-point click. Enter commits; Esc cancels.
pub(super) fn text_inline_overlay(
    ed: &super::super::text_inline::TextInlineState,
    canvas: (f32, f32),
) -> Element<'_, Message> {
    let field = text_input(t!("Text").as_ref(), &ed.value)
        .id(iced::widget::Id::new(TEXT_INLINE_ID))
        .on_input(Message::TextInlineInput)
        .on_submit(Message::TextInlineOk)
        .padding(6)
        .size(13)
        .width(Fill);

    let panel = container(crate::ui::text_util::CadInput::new(field).shortcut_chords(false))
        .style(move |theme: &Theme| {
            let palette = theme.palette();
            container::Style {
            background: Some(Background::Color(palette.background.weak.color)),
            border: Border {
                color: palette.background.neutral.color,
                width: 1.0,
                radius: 5.0.into(),
            },
            ..Default::default()
            }
        })
        .padding(4)
        .width(Fill);

    let anchor = iced::Point::new(
        ed.screen_anchor.x - 6.0,
        ed.screen_anchor.y - 18.0,
    );
    Element::new(ClampedPin {
        content: iced::widget::opaque(panel),
        anchor,
        bottom_inset: 0.0,
        gap: 0.0,
        offset: Vector::ZERO,
        inline_text: Some((&ed.value, canvas, matches!(ed.field, super::super::text_inline::TextEntityField::TableCell { .. }))),
    })
}

/// Ruler bar height above the MText frame (px).
const MTEXT_RULER_PX: f32 = 16.0;
/// Distance from the text box to the frame's border (px): the text starts inside the
/// frame, so the border never covers a glyph (the first glyph's stem sat on the edge).
pub(crate) const MTEXT_FRAME_MARGIN_PX: f32 = 3.0;

/// The frame as drawn: the text box grown by `margin` (local units) on every side.
pub(crate) fn drawn_frame(
    text_box: super::super::mtext_editor::EditFrame,
    margin: f64,
) -> super::super::mtext_editor::EditFrame {
    super::super::mtext_editor::EditFrame {
        left: text_box.left - margin,
        bottom: text_box.bottom - margin,
        right: text_box.right + margin,
        top: text_box.top + margin,
    }
}
/// Gap between the ruler bar and the frame's top edge (px).
const MTEXT_RULER_GAP_PX: f32 = 4.0;
/// Side of a width / height grip square (px).
const MTEXT_GRIP_PX: f32 = 9.0;
/// Extra pointer slop around a grip (px).
const MTEXT_GRIP_HIT_PX: f32 = 5.0;
/// Dark, translucent box drawn behind the text, the MTEXT's own width.
const MTEXT_FRAME_FILL: Color = Color { r: 0.30, g: 0.30, b: 0.31, a: 0.78 };
/// Ruler bar: a dark grey strip above the box.
const MTEXT_RULER_FILL: Color = Color { r: 0.16, g: 0.16, b: 0.17, a: 0.92 };
/// Frame edge, ruler ticks, indent markers and grip outline: greys, not the theme blue.
const MTEXT_LINE_GREY: Color = Color { r: 0.62, g: 0.62, b: 0.64, a: 1.0 };
/// Upper bound on ruler ticks drawn in one frame (a degenerate zoom must not stall the frame).
const MTEXT_MAX_TICKS: usize = 4000;

/// Which in-place gesture the pointer holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MTextGrab {
    /// Dragging the box's right edge (the width grip).
    Width,
    /// Dragging the box's bottom edge (the height grip).
    Height,
    /// Extending a text selection from the pressed glyph.
    Text,
}

#[derive(Default)]
struct MTextInPlaceState {
    grab: Option<MTextGrab>,
}

/// Maps entity-local text geometry to canvas pixels with the drawing's own
/// camera, so the editor's text, frame, caret and grips move with zoom and pan
/// exactly as the drawing does. Strokes and glyph cells are measured in f64
/// from the insertion point; only the final screen position is f32.
struct MTextProjection {
    camera: crate::scene::view::camera::Camera,
    view: glam::Mat4,
    eye: glam::DVec3,
    /// The model tile the drawing occupies, in canvas px.
    tile: Rectangle,
    /// The tile's size; the camera projects into a rectangle at the origin.
    size: Rectangle,
}

impl MTextProjection {
    fn new(camera: &crate::scene::view::camera::Camera, tile: Rectangle) -> Self {
        let size = Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile.width.max(1.0),
            height: tile.height.max(1.0),
        };
        Self {
            camera: camera.clone(),
            view: camera.view_proj_rte(size),
            eye: camera.eye(),
            tile,
            size,
        }
    }

    /// A world point to canvas px; `None` when it lies behind the eye.
    fn screen(&self, world: glam::DVec3) -> Option<Point> {
        let rel = (world - self.eye).as_vec3();
        let clip = self.view * rel.extend(1.0);
        if clip.w.abs() < 1e-9 {
            return None;
        }
        let ndc = clip.truncate() / clip.w;
        Some(Point::new(
            self.tile.x + (ndc.x * 0.5 + 0.5) * self.size.width,
            self.tile.y + (0.5 - ndc.y * 0.5) * self.size.height,
        ))
    }

    /// An entity-local point (pre-rotation, insertion-relative) to canvas px.
    fn local(&self, ed: &MTextEditorState, lx: f64, ly: f64) -> Option<Point> {
        let (x, y) = ed.local_to_world(lx, ly);
        self.screen(glam::DVec3::new(x, y, ed.pos.z))
    }

    /// A stroke point of the editor's preview (already rotated about the
    /// insertion point, which the preview is laid out at the origin for).
    fn stroke(&self, ed: &MTextEditorState, x: f32, y: f32) -> Option<Point> {
        self.screen(ed.pos + glam::DVec3::new(f64::from(x), f64::from(y), 0.0))
    }

    /// The canvas px point back to entity-local coordinates, on the editor's
    /// text plane.
    /// `None` when the text plane is seen edge-on: no point of it lies under the
    /// pointer, so the pointer does nothing there.
    fn local_at(&self, ed: &MTextEditorState, p: Point) -> Option<(f64, f64)> {
        let q = Point::new(p.x - self.tile.x, p.y - self.tile.y);
        let world = self.camera.unproject_on_plane(q, self.size, glam::Vec3::Z, ed.pos)?;
        Some(ed.world_to_local(world.x, world.y))
    }

    /// World units per canvas px along the text's baseline direction.
    fn units_per_px(&self, ed: &MTextEditorState) -> f64 {
        match (self.local(ed, 0.0, 0.0), self.local(ed, 1.0, 0.0)) {
            (Some(a), Some(b)) => {
                let px = f64::from(((b.x - a.x).powi(2) + (b.y - a.y).powi(2)).sqrt());
                if px > 1e-9 {
                    1.0 / px
                } else {
                    1.0
                }
            }
            _ => 1.0,
        }
    }
}

/// Entity-local geometry of the editor's chrome for one frame: the frame, the
/// ruler bar above it (bottom and top in local units) and the grips.
struct MTextChrome {
    frame: super::super::mtext_editor::EditFrame,
    ruler_bottom: f64,
    ruler_top: f64,
}

impl MTextChrome {
    fn new(ed: &MTextEditorState, proj: &MTextProjection) -> Self {
        let frame = ed.frame();
        let per_px = proj.units_per_px(ed);
        // With the Ruler option off, the bar has no height: the box's top edge is
        // where the text pointer region ends.
        let (ruler_bottom, ruler_top) = if ed.ruler {
            let bottom = frame.top + f64::from(MTEXT_RULER_GAP_PX) * per_px;
            (bottom, bottom + f64::from(MTEXT_RULER_PX) * per_px)
        } else {
            (frame.top, frame.top)
        };
        Self {
            frame,
            ruler_bottom,
            ruler_top,
        }
    }

    /// The width grip sits at the right end of the ruler, or at the box's right edge
    /// half way up when the ruler is off.
    fn width_grip(&self, proj: &MTextProjection, ed: &MTextEditorState) -> Option<Point> {
        let y = if ed.ruler {
            (self.ruler_bottom + self.ruler_top) * 0.5
        } else {
            (self.frame.top + self.frame.bottom) * 0.5
        };
        proj.local(ed, self.frame.right, y)
    }

    fn height_grip(&self, proj: &MTextProjection, ed: &MTextEditorState) -> Option<Point> {
        proj.local(ed, self.frame.right, self.frame.bottom)
    }

    /// True inside the frame and its ruler bar (the text pointer region).
    fn holds_text(&self, lx: f64, ly: f64) -> bool {
        lx >= self.frame.left
            && lx <= self.frame.right
            && ly >= self.frame.bottom
            && ly <= self.ruler_top
    }
}

/// The viewport point where the in-place editor draws entity-local `(lx, ly)`
/// (test support: the editor's own projection, not a second copy of it).
#[cfg(test)]
pub(in crate::app) fn mtext_local_to_viewport(
    ed: &MTextEditorState,
    camera: &crate::scene::view::camera::Camera,
    tile: Rectangle,
    lx: f64,
    ly: f64,
) -> Option<Point> {
    MTextProjection::new(camera, tile).local(ed, lx, ly)
}

/// The text offset under the viewport point `p` when it lies inside the in-place
/// box (its frame and ruler), else `None`. Used where a press reaches the
/// editor without going through its canvas, so a press inside the box still
/// places the caret rather than committing.
pub(in crate::app) fn mtext_text_offset_at(
    ed: &MTextEditorState,
    camera: &crate::scene::view::camera::Camera,
    tile: Rectangle,
    p: Point,
) -> Option<usize> {
    let proj = MTextProjection::new(camera, tile);
    let chrome = MTextChrome::new(ed, &proj);
    let (lx, ly) = proj.local_at(ed, p)?;
    chrome
        .holds_text(lx, ly)
        .then(|| offset_at_local(&ed.glyph_boxes, lx as f32, ly as f32))
}

fn near(p: Point, grip: Option<Point>) -> bool {
    grip.is_some_and(|g| {
        let half = MTEXT_GRIP_PX * 0.5 + MTEXT_GRIP_HIT_PX;
        (p.x - g.x).abs() <= half && (p.y - g.y).abs() <= half
    })
}

/// The in-place MText editor: text drawn where the entity sits, at its real
/// size, with the frame, ruler, caret, selection and grips over the drawing.
struct MTextInPlace<'a> {
    ed: &'a MTextEditorState,
    proj: MTextProjection,
}

impl iced::widget::canvas::Program<Message> for MTextInPlace<'_> {
    type State = MTextInPlaceState;

    fn update(
        &self,
        state: &mut MTextInPlaceState,
        event: &iced::Event,
        bounds: Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> Option<iced::widget::canvas::Action<Message>> {
        use iced::mouse::{Button, Event as Me};
        use iced::widget::canvas::Action;
        use iced::Event;
        let chrome = MTextChrome::new(self.ed, &self.proj);
        match event {
            Event::Mouse(Me::ButtonPressed(Button::Left)) => {
                let p = cursor.position_in(bounds)?;
                if near(p, chrome.width_grip(&self.proj, self.ed)) {
                    state.grab = Some(MTextGrab::Width);
                    return Some(Action::capture());
                }
                if near(p, chrome.height_grip(&self.proj, self.ed)) {
                    state.grab = Some(MTextGrab::Height);
                    return Some(Action::capture());
                }
                let (lx, ly) = self.proj.local_at(self.ed, p)?;
                // A click on the ruler adds a tab stop there (the Ruler option on).
                if self.ed.ruler
                    && ly >= chrome.ruler_bottom
                    && ly <= chrome.ruler_top
                    && lx >= chrome.frame.left
                    && lx <= chrome.frame.right
                {
                    return Some(
                        Action::publish(Message::MTextAddTabStop(lx - chrome.frame.left))
                            .and_capture(),
                    );
                }
                if chrome.holds_text(lx, ly) {
                    state.grab = Some(MTextGrab::Text);
                    let off = offset_at_local(&self.ed.glyph_boxes, lx as f32, ly as f32);
                    return Some(Action::publish(Message::MTextSelStart(off)).and_capture());
                }
                // Outside the box: the drawing gets the press, which commits.
                None
            }
            Event::Mouse(Me::CursorMoved { .. }) => {
                let grab = state.grab?;
                let p = cursor.position()?;
                let p = Point::new(p.x - bounds.x, p.y - bounds.y);
                let (lx, ly) = self.proj.local_at(self.ed, p)?;
                match grab {
                    MTextGrab::Width => Some(Action::publish(Message::MTextRectWidth(
                        width_for_edge(self.ed, lx),
                    ))),
                    MTextGrab::Height => Some(Action::publish(Message::MTextRectHeight(
                        height_for_edge(self.ed, ly),
                    ))),
                    MTextGrab::Text => {
                        let off = offset_at_local(&self.ed.glyph_boxes, lx as f32, ly as f32);
                        Some(Action::publish(Message::MTextSelTo(off)))
                    }
                }
            }
            Event::Mouse(Me::ButtonReleased(Button::Left)) => {
                state.grab.take().map(|_| Action::capture())
            }
            _ => None,
        }
    }

    fn mouse_interaction(
        &self,
        state: &MTextInPlaceState,
        bounds: Rectangle,
        cursor: iced::mouse::Cursor,
    ) -> iced::mouse::Interaction {
        // Only the grips change the cursor. A non-default cursor hides the
        // pointer from the layers below, which would stop a pan that starts over
        // the text; the text itself keeps the drawing's cursor.
        use iced::mouse::Interaction;
        match state.grab {
            Some(MTextGrab::Width) => return Interaction::ResizingHorizontally,
            Some(MTextGrab::Height) => return Interaction::ResizingVertically,
            Some(MTextGrab::Text) => return Interaction::None,
            None => {}
        }
        let Some(p) = cursor.position_in(bounds) else {
            return Interaction::None;
        };
        let chrome = MTextChrome::new(self.ed, &self.proj);
        if near(p, chrome.width_grip(&self.proj, self.ed)) {
            return Interaction::ResizingHorizontally;
        }
        if near(p, chrome.height_grip(&self.proj, self.ed)) {
            return Interaction::ResizingVertically;
        }
        Interaction::None
    }

    fn draw(
        &self,
        _state: &MTextInPlaceState,
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: Rectangle,
        _cursor: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::widget::canvas::{Frame, Path, Stroke};
        let ed = self.ed;
        let proj = &self.proj;
        let mut frame = Frame::new(renderer, bounds.size());
        let chrome = MTextChrome::new(ed, proj);
        let fr = chrome.frame;
        let primary = theme.palette().primary.base.color;
        let warning = theme.palette().warning.base.color;

        // Polygon through projected local points; `None` when any corner is
        // behind the eye (nothing sensible to draw then).
        let polygon = |corners: &[(f64, f64)]| -> Option<Path> {
            let pts: Option<Vec<Point>> =
                corners.iter().map(|&(x, y)| proj.local(ed, x, y)).collect();
            let pts = pts?;
            Some(Path::new(|p| {
                p.move_to(pts[0]);
                for q in &pts[1..] {
                    p.line_to(*q);
                }
                p.close();
            }))
        };

        // The MTEXT box: dark, translucent, the entity's own width and height, drawn a
        // margin outside the text box (see `drawn_frame`).
        let border = drawn_frame(fr, f64::from(MTEXT_FRAME_MARGIN_PX) * proj.units_per_px(ed));
        if let Some(path) = polygon(&[
            (border.left, border.bottom),
            (border.right, border.bottom),
            (border.right, border.top),
            (border.left, border.top),
        ]) {
            frame.fill(&path, MTEXT_FRAME_FILL);
            frame.stroke(
                &path,
                Stroke::default()
                    .with_color(MTEXT_LINE_GREY.scale_alpha(0.6))
                    .with_width(1.0),
            );
        }

        let boxes = &ed.glyph_boxes;
        // Selection: a translucent band over each selected glyph cell.
        if let Some((a, b)) = ed.sel.filter(|&(a, b)| a < b) {
            for item in boxes.iter().filter(|item| item.vis >= a && item.vis < b) {
                let [l, bt, r, t] = item.local.map(f64::from);
                if let Some(path) = polygon(&[(l, bt), (r, bt), (r, t), (l, t)]) {
                    frame.fill(&path, primary.scale_alpha(0.40));
                }
            }
        }

        // FIELDDISPLAY: a field's value sits on the gray field background (not plotted).
        if crate::entities::field::display() {
            for [l, bt, r, t] in ed.field_frames() {
                let [l, bt, r, t] = [l, bt, r, t].map(f64::from);
                if let Some(path) = polygon(&[(l, bt), (r, bt), (r, t), (l, t)]) {
                    let [red, green, blue, alpha] = crate::entities::field::BACKGROUND;
                    frame.fill(&path, Color::from_rgba(red, green, blue, alpha));
                }
            }
        }

        // The text itself, from the same layout the caret and cells come from.
        for (seg, col, width) in mtext_preview_segments(ed) {
            if seg.len() < 2 {
                continue;
            }
            let pts: Option<Vec<Point>> =
                seg.iter().map(|&(x, y)| proj.stroke(ed, x, y)).collect();
            let Some(pts) = pts else { continue };
            let path = Path::new(|p| {
                p.move_to(pts[0]);
                for q in &pts[1..] {
                    p.line_to(*q);
                }
            });
            frame.stroke(&path, Stroke::default().with_color(col).with_width(width));
        }

        // Caret: a bar on the glyph boundary, as tall as the glyph line.
        let collapsed = ed.caret_blink_on && ed.sel.map_or(true, |(a, b)| a == b);
        if collapsed {
            let caret = caret_local(boxes, ed.caret).or_else(|| {
                // No cells yet (empty text): one line tall at the box's anchor.
                let h = ed.height_value() as f32;
                let x = fr.left as f32 + ((fr.right - fr.left) * ed.horizontal_anchor()) as f32;
                Some((x, fr.top as f32 - h, fr.top as f32))
            });
            if let Some((x, b, t)) = caret {
                let (x, b, t) = (f64::from(x), f64::from(b), f64::from(t));
                if let (Some(p0), Some(p1)) = (proj.local(ed, x, b), proj.local(ed, x, t)) {
                    let path = Path::new(|p| {
                        p.move_to(p0);
                        p.line_to(p1);
                    });
                    frame.stroke(&path, Stroke::default().with_color(warning).with_width(1.5));
                }
            }
        }

        if ed.ruler {
        // Ruler bar above the box, with a tick every text-height unit (a
        // longer tick every five) and the paragraph indent markers.
        let ruler_bottom = chrome.ruler_bottom;
        let ruler_top = chrome.ruler_top;
        let ruler_bg = MTEXT_RULER_FILL;
        if let Some(path) = polygon(&[
            (fr.left, ruler_bottom),
            (fr.right, ruler_bottom),
            (fr.right, ruler_top),
            (fr.left, ruler_top),
        ]) {
            frame.fill(&path, ruler_bg);
        }
        let per_px = proj.units_per_px(ed);
        let unit = ed.height_value().max(1e-9);
        let px_per_unit = 1.0 / per_px.max(1e-12);
        // Tick spacing in whole text heights, kept at least three px apart.
        let step = (unit * (3.0 / (unit * px_per_unit)).ceil().max(1.0)).max(unit);
        let mut x = fr.left;
        let mut index = 0usize;
        while x <= fr.right + 1e-9 && step > 0.0 && index < MTEXT_MAX_TICKS {
            let major = index % 5 == 0;
            let tick_bottom = if major {
                ruler_bottom
            } else {
                ruler_bottom + (ruler_top - ruler_bottom) * 0.5
            };
            if let (Some(p0), Some(p1)) = (proj.local(ed, x, tick_bottom), proj.local(ed, x, ruler_top)) {
                let path = Path::new(|p| {
                    p.move_to(p0);
                    p.line_to(p1);
                });
                frame.stroke(
                    &path,
                    Stroke::default()
                        .with_color(MTEXT_LINE_GREY)
                        .with_width(1.0),
                );
            }
            x += step;
            index += 1;
        }
        // Paragraph markers: first-line indent (down) and left indent (up).
        let (first, left) = ed.caret_indents();
        for (indent, pointing_down) in [(first, true), (left, false)] {
            let x = fr.left + indent;
            let (base, tip) = if pointing_down {
                (ruler_top, ruler_bottom + (ruler_top - ruler_bottom) * 0.35)
            } else {
                (ruler_bottom, ruler_bottom + (ruler_top - ruler_bottom) * 0.65)
            };
            let half = (ruler_top - ruler_bottom) * 0.3;
            if let Some(path) = polygon(&[(x - half, base), (x + half, base), (x, tip)]) {
                frame.fill(&path, MTEXT_LINE_GREY);
            }
        }
        // Tab stops of the caret's paragraph: a small up-pointing mark on the ruler.
        for stop in ed.caret_tab_stops() {
            let x = fr.left + stop;
            let w = (ruler_top - ruler_bottom) * 0.25;
            if let Some(path) = polygon(&[(x - w, ruler_bottom), (x + w, ruler_bottom), (x, ruler_bottom + (ruler_top - ruler_bottom) * 0.5)]) {
                frame.fill(&path, MTEXT_LINE_GREY);
            }
        }

        }
        // Grips: the width grip at the ruler's right end, the height grip at
        // the box's bottom right.
        let grip_path = |center: Option<Point>| -> Option<Path> {
            let c = center?;
            let h = MTEXT_GRIP_PX * 0.5;
            Some(Path::rectangle(
                Point::new(c.x - h, c.y - h),
                iced::Size::new(MTEXT_GRIP_PX, MTEXT_GRIP_PX),
            ))
        };
        for center in [chrome.width_grip(proj, ed), chrome.height_grip(proj, ed)] {
            if let Some(path) = grip_path(center) {
                frame.fill(&path, Color::WHITE);
                frame.stroke(&path, Stroke::default().with_color(MTEXT_LINE_GREY).with_width(1.0));
            }
        }

        vec![frame.into_geometry()]
    }
}

/// The entity-local width that puts the box's right edge under the cursor at
/// local `lx`, for the attachment's horizontal anchor (the box keeps its anchor).
fn width_for_edge(ed: &MTextEditorState, lx: f64) -> f64 {
    let a = ed.horizontal_anchor();
    let w = if 1.0 - a > 1e-3 { lx / (1.0 - a) } else { -lx };
    w.max(1e-6)
}

/// The entity-local defined height that puts the box's bottom edge under the
/// cursor at local `ly`, for the attachment's vertical anchor. Zero or less
/// means the height is automatic again.
fn height_for_edge(ed: &MTextEditorState, ly: f64) -> f64 {
    let v = ed.vertical_anchor();
    if v > 1e-3 {
        -ly / v
    } else {
        ly
    }
}

/// Split every preview WireModel into finite (x, y) polyline runs, each
/// carrying its wire's colour (so inline `\C` / the colour dropdown shows) and a
/// stroke width (bold runs carry a wider pen via `line_weight_px`).
fn mtext_preview_segments(
    ed: &super::super::mtext_editor::MTextEditorState,
) -> Vec<(Vec<(f32, f32)>, Color, f32)> {
    let mut out: Vec<(Vec<(f32, f32)>, Color, f32)> = Vec::new();
    for w in &ed.preview_wires {
        let col = Color {
            r: w.color[0],
            g: w.color[1],
            b: w.color[2],
            a: 1.0,
        };
        // Bold text wires bake a wider pen (line_weight_px ~2.4); draw them thick.
        let width = if w.line_weight_px > 1.5 { 2.6 } else { 1.4 };
        let mut run: Vec<(f32, f32)> = Vec::new();
        for p in &w.points {
            if p[0].is_finite() && p[1].is_finite() {
                run.push((p[0], p[1]));
            } else if !run.is_empty() {
                out.push((std::mem::take(&mut run), col, width));
            }
        }
        if !run.is_empty() {
            out.push((run, col, width));
        }
    }
    out
}

/// The in-place MText editor as drawn over the viewport: the text and its frame in
/// the drawing, on a canvas over the whole tile that is transparent wherever it does
/// not draw or grab. Its formatting controls are the Text Editor ribbon tab's.
pub(super) fn mtext_inplace_overlay<'a>(
    ed: &'a super::super::mtext_editor::MTextEditorState,
    camera: &crate::scene::view::camera::Camera,
    tile: Rectangle,
) -> Element<'a, Message> {
    iced::widget::canvas(MTextInPlace {
        ed,
        proj: MTextProjection::new(camera, tile),
    })
    .width(Fill)
    .height(Fill)
    .into()
}

/// Position a cursor-anchored panel inside the drawing's safe rectangle. The
/// panel is laid out first, so edge flipping uses its actual translated size
/// instead of estimates. `bottom_inset` reserves overlaid controls such as the
/// command line.
///
/// `offset` shifts the preferred placement from the anchor before the fit /
/// flip logic runs (e.g. to put a specific row of a menu under the pointer).
/// When the shifted panel does not fit it flips to the other side of the
/// *original* anchor, so the pointer never ends up over an unintended row.
fn position_canvas_overlay_clamped<'a>(
    anchor: iced::Point,
    bottom_inset: f32,
    offset: Vector,
    panel: Element<'a, Message>,
) -> Element<'a, Message> {
    Element::new(ClampedPin {
        content: iced::widget::opaque(panel),
        anchor,
        bottom_inset: bottom_inset.max(0.0),
        gap: 0.0,
        offset,
        inline_text: None,
    })
}

/// Keep a floating panel close to the cursor without letting it cover the
/// pointer or leave the drawing's safe rectangle.
pub(super) fn position_canvas_overlay_near_cursor<'a>(
    cursor: iced::Point,
    bottom_inset: f32,
    panel: Element<'a, Message>,
) -> Element<'a, Message> {
    Element::new(ClampedPin {
        content: iced::widget::opaque(panel),
        anchor: cursor,
        bottom_inset: bottom_inset.max(0.0),
        gap: 12.0,
        offset: Vector::ZERO,
        inline_text: None,
    })
}

struct ClampedPin<'a> {
    content: Element<'a, Message>,
    anchor: iced::Point,
    bottom_inset: f32,
    gap: f32,
    /// Preferred placement shift from the anchor (applied before fitting).
    offset: Vector,
    inline_text: Option<(&'a str, (f32, f32), bool)>,
}

impl Widget<Message, Theme, iced::Renderer> for ClampedPin<'_> {
    fn tag(&self) -> widget::tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> widget::tree::State {
        self.content.as_widget().state()
    }

    fn diff(&mut self, tree: &mut widget::Tree) {
        self.content.as_widget_mut().diff(tree);
    }

    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn layout(
        &mut self,
        tree: &mut widget::Tree,
        renderer: &iced::Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        if let Some((value, (cw, ch), _)) = self.inline_text {
            use iced::advanced::text::{self as advanced_text, Paragraph as _, Renderer as _};
            let paragraph = <iced::Renderer as advanced_text::Renderer>::Paragraph::with_text(
                advanced_text::Text {
                    content: value,
                    bounds: Size::new(f32::INFINITY, f32::INFINITY),
                    size: iced::Pixels(13.0),
                    line_height: advanced_text::LineHeight::default(),
                    font: renderer.default_font(),
                    align_x: advanced_text::Alignment::Default,
                    align_y: iced::alignment::Vertical::Center,
                    shaping: advanced_text::Shaping::Advanced,
                    wrapping: advanced_text::Wrapping::None,
                    ellipsis: advanced_text::Ellipsis::None,
                    hint_factor: None,
                },
            );
            // Input padding 6 on each side, its native one-pixel caret, then
            // panel padding 4 on each side. At the cap the native input scrolls.
            let width = ((paragraph.min_bounds().width + 12.0 + 1.0).max(240.0) + 8.0)
                .min(cw.max(0.0));
            let mut node = self.content.as_widget_mut().layout(
                tree,
                renderer,
                &layout::Limits::new(Size::ZERO, Size::new(width, ch.max(0.0))),
            );
            let size = node.size();
            node = node.move_to(Point::new(
                self.anchor.x.clamp(0.0, (cw - size.width).max(0.0)),
                self.anchor.y.clamp(0.0, (ch - size.height).max(0.0)),
            ));
            return layout::Node::with_children(limits.max(), vec![node]);
        }
        const MARGIN: f32 = 4.0;

        let max = limits.max();
        let safe = Size::new(
            (max.width - MARGIN * 2.0).max(0.0),
            (max.height - self.bottom_inset - MARGIN * 2.0).max(0.0),
        );
        let mut node = self.content.as_widget_mut().layout(
            tree,
            renderer,
            &layout::Limits::new(Size::ZERO, safe),
        );
        let content = node.size();
        let bottom_inset = self.bottom_inset;

        let max_x = (max.width - MARGIN - content.width).max(MARGIN);
        let right = self.anchor.x + self.gap + self.offset.x;
        let left = self.anchor.x - self.gap - content.width;
        let x = if right <= max_x {
            right.max(MARGIN)
        } else if left >= MARGIN {
            left
        } else {
            max_x
        };

        let max_y = (max.height - bottom_inset - MARGIN - content.height).max(MARGIN);
        let below = self.anchor.y + self.gap + self.offset.y;
        let above = self.anchor.y - self.gap - content.height;
        let y = if below <= max_y {
            below.max(MARGIN)
        } else if above >= MARGIN {
            above
        } else {
            max_y
        };

        node = node.move_to(iced::Point::new(x, y));
        let size = limits.resolve(Length::Fill, Length::Fill, node.size());
        layout::Node::with_children(size, vec![node])
    }

    fn operate(
        &mut self,
        tree: &mut widget::Tree,
        layout: Layout<'_>,
        renderer: &iced::Renderer,
        operation: &mut dyn widget::Operation,
    ) {
        self.content.as_widget_mut().operate(
            tree,
            layout.children().next().unwrap(),
            renderer,
            operation,
        );
    }

    fn update(
        &mut self,
        tree: &mut widget::Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &iced::Renderer,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        if self.inline_text.is_some_and(|(_, _, table)| table) {
            if let Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Tab), modifiers, ..
            }) = event {
                shell.publish(Message::TextInlineTab(modifiers.shift()));
                shell.capture_event();
                return;
            }
            if matches!(event, Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left))) {
                if let Some(child) = layout.children().next() {
                    if !cursor.is_over(child.bounds()) {
                        shell.publish(Message::TextInlineOk);
                        shell.capture_event();
                        return;
                    }
                }
            }
        }
        self.content.as_widget_mut().update(
            tree,
            event,
            layout.children().next().unwrap(),
            cursor,
            renderer,
            shell,
            viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &widget::Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &iced::Renderer,
    ) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(
            tree,
            layout.children().next().unwrap(),
            cursor,
            viewport,
            renderer,
        )
    }

    fn draw(
        &self,
        tree: &widget::Tree,
        renderer: &mut iced::Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let bounds = layout.bounds();
        if let Some(clipped_viewport) = bounds.intersection(viewport) {
            self.content.as_widget().draw(
                tree,
                renderer,
                theme,
                style,
                layout.children().next().unwrap(),
                cursor,
                &clipped_viewport,
            );
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut widget::Tree,
        layout: Layout<'b>,
        renderer: &iced::Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, iced::Renderer>> {
        self.content.as_widget_mut().overlay(
            tree,
            layout.children().next().unwrap(),
            renderer,
            viewport,
            translation,
        )
    }
}

// ── Viewport right-click context menu ──────────────────────────────────────

/// Horizontal inset so the pointer rests inside the default row, not on the
/// panel's border, when the menu opens.
const MENU_CURSOR_INSET_X: f32 = 24.0;
/// Width of the icon gutter every row reserves so labels line up whether or
/// not the row carries a glyph (object snaps, command icons).
const MENU_GUTTER_W: f32 = 18.0;
const MENU_ICON_SIZE: f32 = 14.0;

/// The gutter cell: the row's glyph, faded with a disabled row, or empty
/// space of the same width.
fn context_menu_gutter(icon: Option<MenuIcon>, enabled: bool) -> Element<'static, Message> {
    use crate::ui::icons;
    let chrome = |bytes| {
        if enabled {
            icons::themed::<Message>(bytes, MENU_ICON_SIZE)
        } else {
            icons::themed_disabled::<Message>(bytes, MENU_ICON_SIZE)
        }
    };
    let cell: Element<'static, Message> = match icon {
        Some(MenuIcon::Snap(t)) => chrome(icons::osnap(t)),
        Some(MenuIcon::Mtp) => chrome(icons::mtp_icon()),
        Some(MenuIcon::Chrome(bytes)) => chrome(bytes),
        Some(MenuIcon::Tool(bytes)) if enabled => icons::semantic(bytes, MENU_ICON_SIZE),
        Some(MenuIcon::Tool(bytes)) => icons::semantic_disabled(bytes, MENU_ICON_SIZE),
        None => iced::widget::Space::new().width(MENU_ICON_SIZE).height(MENU_ICON_SIZE).into(),
    };
    container(cell)
        .width(Length::Fixed(MENU_GUTTER_W))
        .align_x(iced::Center)
        .align_y(iced::Center)
        .into()
}

/// Render the right-click context menu (rows from
/// `ui::popup::context_menu::build_context_menu`). The panel is placed so the
/// default row sits under the pointer: right-click then left-click in place
/// completes the step without moving the mouse (commercial solutions anchor their shortcut
/// menu the same way). `highlighted` is the keyboard highlight, if any.
pub(super) fn viewport_context_menu_overlay(
    pos: iced::Point,
    bottom_inset: f32,
    menu: &ContextMenu,
    highlighted: Option<usize>,
) -> Element<'static, Message> {
    let sep = || -> Element<'static, Message> {
        container(iced::widget::Space::new().width(Fill).height(1))
            .style(|theme: &Theme| container::Style {
                background: Some(Background::Color(
                    theme.palette().background.weak.color,
                )),
                ..Default::default()
            })
            .width(Fill)
            .height(1)
            .padding([0, 6])
            .into()
    };

    // Index into `menu.selectable()` of the row being rendered, so the
    // keyboard highlight lands on the same row the model counts.
    let mut sel_idx = 0usize;
    let mut items: Vec<Element<'static, Message>> = Vec::new();

    for row in &menu.rows {
        match row {
            MenuRow::Item(item) => {
                let is_hl = highlighted == Some(sel_idx);
                items.push(context_menu_row(item, 0.0, is_hl));
                sel_idx += 1;
            }
            MenuRow::Separator => items.push(sep()),
            MenuRow::Submenu {
                id,
                label,
                icon,
                items: children,
                open,
            } => {
                let is_hl = highlighted == Some(sel_idx);
                let enabled = !children.is_empty();
                let caret = if !enabled {
                    crate::ui::icons::themed_disabled_arrow_right(9.0)
                } else if *open {
                    crate::ui::icons::themed_arrow_down(9.0)
                } else {
                    crate::ui::icons::themed_arrow_right(9.0)
                };
                let content = row![
                    context_menu_gutter(*icon, enabled),
                    text(label.clone()).size(12),
                    iced::widget::Space::new().width(Fill),
                    caret,
                ]
                .spacing(4)
                .align_y(iced::Center);
                let mut btn = button(content)
                    .padding(iced::Padding {
                        top: 3.0,
                        right: 12.0,
                        bottom: 3.0,
                        left: 6.0,
                    })
                    .width(Fill)
                    .height(Length::Fixed(MENU_ROW_H))
                    .style(move |theme: &Theme, status| context_menu_row_style(theme, status, is_hl));
                if enabled {
                    btn = btn.on_press(Message::ContextMenuSubmenuToggle(*id));
                }
                items.push(btn.into());
                sel_idx += 1;
                if *open {
                    for child in children {
                        let is_hl = highlighted == Some(sel_idx);
                        items.push(context_menu_row(child, 14.0, is_hl));
                        sel_idx += 1;
                    }
                }
            }
        }
    }

    let menu_col = column(items).spacing(0).width(Length::Fixed(menu.width));
    let menu_col = scrollable(menu_col)
        .height(Length::Shrink)
        .direction(scrollable::Direction::Vertical(
            scrollable::Scrollbar::new()
                .width(8)
                .scroller_width(6),
        ));

    let panel = container(menu_col)
        .style(container::bordered_box)
        .padding([MENU_PAD_TOP as u16, 0])
        .width(Length::Fixed(menu.width));

    // Shift the panel so the default row's centre line is under the pointer.
    let offset = Vector::new(
        -MENU_CURSOR_INSET_X,
        -(menu.default_row_y() + MENU_ROW_H * 0.5),
    );
    position_canvas_overlay_clamped(pos, bottom_inset, offset, panel.into())
}

/// One menu row: label (bold for the default row, "✓ "-prefixed when
/// checked), and the keyword hint right-aligned and dimmed. Disabled rows
/// render without a press handler and with faded text.
fn context_menu_row(item: &MenuItem, indent: f32, highlighted: bool) -> Element<'static, Message> {
    let label = if item.checked {
        format!("✓ {}", item.label)
    } else {
        item.label.clone()
    };
    let mut label_text = text(label).size(12);
    if item.default {
        label_text = label_text.font(iced::Font {
            weight: iced::font::Weight::Bold,
            ..iced::Font::DEFAULT
        });
    }
    let enabled = item.enabled;
    let mut content = row![context_menu_gutter(item.icon, enabled), label_text]
        .spacing(4)
        .align_y(iced::Center);
    if let Some(hint) = item.hint.as_ref() {
        content = content
            .push(iced::widget::Space::new().width(Fill))
            .push(
                text(hint.clone())
                    .size(11)
                    .style(move |theme: &Theme| {
                        let palette = theme.palette();
                        let base = if highlighted {
                            palette.primary.strong.text
                        } else {
                            palette.background.base.text
                        };
                        iced::widget::text::Style {
                            color: Some(base.scale_alpha(if enabled { 0.6 } else { 0.35 })),
                        }
                    }),
            );
    }
    let mut btn = button(content)
        .padding(iced::Padding {
            top: 3.0,
            right: 12.0,
            bottom: 3.0,
            left: 6.0 + indent,
        })
        .width(Fill)
        .height(Length::Fixed(MENU_ROW_H))
        .style(move |theme: &Theme, status| context_menu_row_style(theme, status, highlighted));
    if enabled {
        btn = btn.on_press(Message::ContextMenuPick(item.action.clone()));
    }
    btn.into()
}

/// Row colours: keyboard highlight uses the accent (as the grip popup does),
/// hover the subtle background tint, disabled rows faded text.
fn context_menu_row_style(theme: &Theme, status: button::Status, highlighted: bool) -> button::Style {
    let palette = theme.palette();
    let (background, text_color) = if highlighted {
        (
            Some(Background::Color(palette.primary.strong.color)),
            palette.primary.strong.text,
        )
    } else {
        match status {
            button::Status::Hovered | button::Status::Pressed => (
                Some(Background::Color(palette.background.weak.color)),
                palette.background.weak.text,
            ),
            button::Status::Disabled => (None, palette.background.base.text.scale_alpha(0.42)),
            button::Status::Active => (None, palette.background.base.text),
        }
    };
    button::Style {
        background,
        text_color,
        border: Border {
            color: Color::TRANSPARENT,
            width: 0.0,
            radius: 0.0.into(),
        },
        ..Default::default()
    }
}

/// One-shot snap override menu (Shift+RMB, #337): a cursor-anchored grid of
/// snap ICONS only — the names show as hover tooltips. Picking one applies
/// that snap to just the next point pick; the trailing MTP cell instead
/// suspends the prompt for two picks and returns their midpoint.
pub(super) fn snap_override_overlay(pos: iced::Point) -> Element<'static, Message> {
    const COLS: usize = 4;

    let cell_icon = |icon: &'static [u8], label: String, msg: Message| -> Element<'static, Message> {
        let icon = container(crate::ui::icons::themed::<Message>(icon, 16.0))
        .width(26)
        .height(26)
        .align_x(iced::Center)
        .align_y(iced::Center);
        let btn = button(icon)
            .on_press(msg)
            .style(|theme: &Theme, status| button::Style {
                background: matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                )
                .then_some(Background::Color(
                    theme.palette().primary.weak.color
                )),
                border: Border::default(),
                text_color: theme.palette().background.base.text,
                ..Default::default()
            })
            .padding(2);
        iced::widget::tooltip(
            btn,
            container(text(label).size(11))
                .style(|theme: &Theme| {
                    let palette = theme.palette();
                    container::Style {
                    background: Some(Background::Color(palette.background.strong.color)),
                    border: Border {
                        color: palette.background.neutral.color,
                        width: 1.0,
                        radius: 2.0.into(),
                    },
                    text_color: Some(palette.background.strong.text),
                    ..Default::default()
                    }
                })
                .padding([2, 6]),
            iced::widget::tooltip::Position::Bottom,
        )
        .into()
    };

    // MTP (`_M2P`) goes last, after Parallel: two picks, so not a
    // `SnapType`, but same icon-only cell with hover tooltip.
    let mut cells: Vec<Element<'static, Message>> = Vec::with_capacity(
        crate::snap::ALL_SNAP_MODES.len() + 1,
    );
    for &(snap_type, _glyph, label) in crate::snap::ALL_SNAP_MODES {
        cells.push(cell_icon(
            crate::ui::icons::osnap(snap_type),
            label.to_string(),
            Message::SnapOverridePick(snap_type),
        ));
    }
    cells.push(cell_icon(
        crate::ui::icons::mtp_icon(),
        t!("Mid Between 2 Points (M2P)").into_owned(),
        Message::SnapOverrideMtp,
    ));
    let mut grid = column![].spacing(2);
    while !cells.is_empty() {
        let n = cells.len().min(COLS);
        let mut r = row![].spacing(2);
        for c in cells.drain(..n) {
            r = r.push(c);
        }
        grid = grid.push(r);
    }

    let panel = container(grid)
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
            background: Some(Background::Color(palette.background.weak.color)),
            border: Border {
                color: palette.background.neutral.color,
                width: 1.0,
                radius: 4.0.into(),
            },
            ..Default::default()
            }
        })
        .padding(4);

    // Full-screen click-catcher closes on an outside click.
    let catcher = mouse_area(
        container(iced::widget::Space::new().width(Fill).height(Fill))
            .width(Fill)
            .height(Fill),
    )
    .on_press(Message::SnapOverrideClose)
    .on_right_press(Message::SnapOverrideClose);

    stack![catcher, position_canvas_overlay(pos, panel.into())].into()
}

// ── Quick Select panel ─────────────────────────────────────────────────────

const QSELECT_ANY_TYPE: &str = "(Any type)";
const QSELECT_ANY_PROP: &str = "(Any property)";

/// Quick Select uses the application's shared movable modal frame. Its form
/// groups scope, filter, and result behavior while reusing the same compact
/// field and button styles as the other workspace dialogs.
pub(super) fn qselect_overlay<'a>(
    state: &'a crate::app::QSelectState,
    types: &[String],
    properties: &[crate::app::QSelectPropertyChoice],
    candidate_count: usize,
    modal_offset: iced::Vector,
    modal_resize: iced::Vector,
) -> Element<'a, Message> {
    let measurement = qselect_content(
        state,
        types,
        properties,
        candidate_count,
        crate::ui::modal::ModalSizing::INTRINSIC,
    );
    let content = qselect_content(
        state,
        types,
        properties,
        candidate_count,
        crate::ui::modal::ModalSizing::FILL,
    );
    let content = crate::ui::modal::intrinsic(
        measurement,
        content,
        iced::Size::INFINITE,
        modal_resize,
    );

    crate::ui::modal::modal(
        Space::new().width(Fill).height(Fill),
        t!("Quick Select"),
        content,
        Message::QSelectClose,
        modal_offset,
        crate::ui::modal::ModalOptions::STANDARD,
    )
}

fn qselect_content<'a>(
    state: &'a crate::app::QSelectState,
    types: &[String],
    properties: &[crate::app::QSelectPropertyChoice],
    candidate_count: usize,
    sizing: crate::ui::modal::ModalSizing,
) -> Element<'a, Message> {
    use iced::widget::{checkbox, rule};
    use crate::ui::style::form::{dialog_button, dialog_button_styled_opt, form_radio};
    let mut type_options: Vec<String> = vec![QSELECT_ANY_TYPE.to_string()];
    type_options.extend(types.iter().cloned());

    let mut prop_options: Vec<crate::app::QSelectPropertyChoice> =
        vec![crate::app::QSelectPropertyChoice {
            field: String::new(),
            label: t!(QSELECT_ANY_PROP).into_owned(),
            editor: crate::app::QSelectValueEditor::Text,
        }];
    prop_options.extend(properties.iter().cloned());

    let number_property = state.property.as_ref().is_some_and(|property| {
        matches!(property.editor, crate::app::QSelectValueEditor::Number)
    });
    let mut op_options: Vec<crate::app::QSelectOp> = vec![
        crate::app::QSelectOp::Eq,
        crate::app::QSelectOp::Neq,
    ];
    if number_property {
        op_options.push(crate::app::QSelectOp::Gt);
        op_options.push(crate::app::QSelectOp::Lt);
    }
    op_options.push(crate::app::QSelectOp::Any);

    let type_sel = state
        .type_filter
        .clone()
        .unwrap_or_else(|| QSELECT_ANY_TYPE.to_string());
    let prop_sel = state
        .property
        .clone()
        .unwrap_or(crate::app::QSelectPropertyChoice {
            field: String::new(),
            label: t!(QSELECT_ANY_PROP).into_owned(),
            editor: crate::app::QSelectValueEditor::Text,
        });

    let value_enabled =
        state.property.is_some() && !matches!(state.operator, crate::app::QSelectOp::Any);
    let field_width = if matches!(sizing.width, iced::Length::Fill) {
        Fill
    } else {
        iced::Length::Shrink
    };
    let flex_width = if matches!(sizing.width, iced::Length::Fill) {
        Fill
    } else {
        iced::Length::Shrink
    };

    let label = |s: std::borrow::Cow<'static, str>| {
        text(s)
            .size(12)
            .width(iced::Length::Fixed(112.0))
    };
    let section_label = |s: std::borrow::Cow<'static, str>| {
        text(s).size(11).style(|theme: &Theme| iced::widget::text::Style {
            color: Some(theme.palette().background.base.text.scale_alpha(0.65)),
        })
    };

    let value_editor: Element<'a, Message> = match state.property.as_ref() {
        Some(property) => match &property.editor {
            crate::app::QSelectValueEditor::Choice(options) => {
                let selected = (!state.value.is_empty()).then(|| state.value.clone());
                let picker = iced::widget::pick_list(
                    selected,
                    options.clone(),
                    |value| value.to_string(),
                )
                .width(field_width);
                if value_enabled {
                    picker.on_select(Message::QSelectSetValue).into()
                } else {
                    picker.into()
                }
            }
            crate::app::QSelectValueEditor::Text
            | crate::app::QSelectValueEditor::Number => {
                let mut input = text_input("", &state.value).size(12).width(field_width);
                if value_enabled {
                    input = input.on_input(Message::QSelectSetValue);
                }
                input.into()
            }
        },
        None => text_input("", "").size(12).width(field_width).into(),
    };

    let derived_error = if candidate_count == 0 {
        Some(crate::t!("No objects are available in this scope.").into_owned())
    } else if value_enabled && number_property
        && state.property.as_ref().is_some_and(|property| {
            crate::entities::common::parse_row_number(&property.field, &state.value).is_none()
        })
    {
        Some(crate::t!("Enter a valid number.").into_owned())
    } else if value_enabled
        && state.property.as_ref().is_some_and(|property| {
            matches!(property.editor, crate::app::QSelectValueEditor::Choice(_))
        })
        && state.value.is_empty()
    {
        Some(crate::t!("Choose a value.").into_owned())
    } else if matches!(state.operator, crate::app::QSelectOp::Gt | crate::app::QSelectOp::Lt)
        && !number_property
    {
        Some(crate::t!("This operator requires a numeric property.").into_owned())
    } else {
        None
    };
    let error = state.error.clone().or(derived_error);

    let scope_options = vec![
        crate::app::QSelectScope::CurrentSpace,
        crate::app::QSelectScope::CurrentSelection,
    ];
    let scope_picker = iced::widget::pick_list(
        Some(state.scope),
        scope_options,
        |value| value.to_string(),
    )
    .on_select(Message::QSelectSetScope)
    .width(field_width);

    let mut append = checkbox(state.append).size(14);
    if matches!(state.scope, crate::app::QSelectScope::CurrentSpace) {
        append = append.on_toggle(Message::QSelectSetAppend);
    }

    let cancel = dialog_button(t!("Cancel"), Message::QSelectClose, false);
    let apply = dialog_button_styled_opt(
        t!("Apply"),
        error.is_none().then_some(Message::QSelectApply),
        button::primary,
    );

    let panel_body = column![
        section_label(t!("Scope")),
        Space::new().height(5),
        row![label(t!("Apply to:")), scope_picker]
            .align_y(iced::Alignment::Center)
            .spacing(8)
            .width(sizing.width),
        Space::new().height(4),
        text(crate::tf!("{} candidate object(s)", candidate_count))
            .size(11)
            .style(|theme: &Theme| iced::widget::text::Style {
                color: Some(theme.palette().background.base.text.scale_alpha(0.65)),
            }),
        Space::new().height(10),
        container(rule::horizontal(1)).width(flex_width),
        Space::new().height(10),
        section_label(t!("Filter")),
        Space::new().height(5),
        row![
            label(t!("Object type:")),
            iced::widget::pick_list(
                Some(type_sel),
                type_options,
                |value| t!(value).into_owned(),
            )
            .on_select(|s: String| {
                if s == QSELECT_ANY_TYPE {
                    Message::QSelectSetType(None)
                } else {
                    Message::QSelectSetType(Some(s))
                }
            })
            .width(field_width),
        ]
        .align_y(iced::Alignment::Center)
        .spacing(8)
        .width(sizing.width),
        Space::new().height(6),
        row![
            label(t!("Property:")),
            iced::widget::pick_list(
                Some(prop_sel),
                prop_options,
                |value| value.to_string(),
            )
            .on_select(|p: crate::app::QSelectPropertyChoice| {
                if p.field.is_empty() {
                    Message::QSelectSetProperty(None)
                } else {
                    Message::QSelectSetProperty(Some(p))
                }
            })
            .width(field_width),
        ]
        .align_y(iced::Alignment::Center)
        .spacing(8)
        .width(sizing.width),
        Space::new().height(6),
        row![
            label(t!("Operator:")),
            iced::widget::pick_list(
                Some(state.operator),
                op_options,
                |value| value.to_string(),
            )
            .on_select(Message::QSelectSetOperator)
            .width(field_width),
        ]
        .align_y(iced::Alignment::Center)
        .spacing(8)
        .width(sizing.width),
        Space::new().height(6),
        row![label(t!("Value:")), value_editor]
            .align_y(iced::Alignment::Center)
            .spacing(8)
            .width(sizing.width),
        Space::new().height(10),
        container(rule::horizontal(1)).width(flex_width),
        Space::new().height(10),
        section_label(t!("Result")),
        Space::new().height(5),
        column![
            form_radio(
                t!("Include matching objects"),
                crate::app::QSelectMode::Include,
                Some(state.mode),
                Message::QSelectSetMode,
            ),
            form_radio(
                t!("Exclude matching objects"),
                crate::app::QSelectMode::Exclude,
                Some(state.mode),
                Message::QSelectSetMode,
            ),
        ]
        .spacing(5),
        Space::new().height(8),
        row![
            append,
            Space::new().width(6),
            text(t!("Append result to current selection")).size(12),
        ]
        .align_y(iced::Alignment::Center),
        Space::new().height(10),
        if let Some(message) = error {
            text(message)
                .size(11)
                .style(|theme: &Theme| iced::widget::text::Style {
                    color: Some(theme.palette().danger.base.color),
                })
        } else {
            text("").size(11)
        },
        Space::new().height(8),
        row![
            Space::new().width(flex_width),
            cancel,
            Space::new().width(8),
            apply,
        ]
        .align_y(iced::Alignment::Center),
    ]
    .spacing(0)
    .width(sizing.width)
    .height(sizing.height);

    let panel = container(panel_body)
        .padding(16)
        .width(sizing.width)
        .height(sizing.height)
        .style(|theme: &Theme| {
            let palette = theme.palette();
            container::Style {
                background: Some(Background::Color(palette.background.weak.color)),
                border: Border {
                    color: palette.background.neutral.color,
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            }
        });

    panel.into()
}

#[cfg(test)]
mod mtext_inplace_tests {
    use super::*;
    use crate::scene::view::camera::Camera;

    fn editor() -> MTextEditorState {
        MTextEditorState::new(glam::DVec3::new(10.0, 20.0, 0.0), "Hello", 2.5, None)
    }

    fn tile() -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        }
    }

    // The in-place text is projected by the drawing's own camera, so panning
    // moves it with the drawing and zooming scales it with the drawing.
    #[test]
    fn in_place_text_follows_pan_and_zoom() {
        let ed = editor();
        let mut camera = Camera::default();
        let origin = |c: &Camera| MTextProjection::new(c, tile()).local(&ed, 0.0, 0.0).unwrap();
        let before = origin(&camera);
        camera.target.x += 1.0;
        let panned = origin(&camera);
        assert!(panned.x < before.x, "panning right moves the text left on screen");

        let span = |c: &Camera| {
            let p = MTextProjection::new(c, tile());
            let a = p.local(&ed, 0.0, 0.0).unwrap();
            let b = p.local(&ed, 1.0, 0.0).unwrap();
            (b.x - a.x).abs()
        };
        let mut camera = Camera::default();
        let s0 = span(&camera);
        camera.distance *= 0.5;
        let s1 = span(&camera);
        assert!(s1 > s0 * 1.5, "zooming in makes the text bigger: {s0} -> {s1}");
    }

    // The width grip sets the box so its right edge follows the cursor for the
    // attachment's anchor: left-attached boxes grow from the insertion point,
    // centred boxes grow both ways.
    #[test]
    fn width_grip_follows_the_cursor_for_each_anchor() {
        let mut ed = editor();
        ed.attachment = codec::entities::mtext::AttachmentPoint::TopLeft;
        assert!((width_for_edge(&ed, 7.0) - 7.0).abs() < 1e-12);
        ed.attachment = codec::entities::mtext::AttachmentPoint::MiddleCenter;
        assert!((width_for_edge(&ed, 3.0) - 6.0).abs() < 1e-12);
    }

    // The height grip sets the bottom edge under the cursor: a top-attached box
    // hangs below the insertion point, so a cursor 4 units down makes it 4 tall.
    #[test]
    fn height_grip_follows_the_cursor_for_each_anchor() {
        let mut ed = editor();
        ed.attachment = codec::entities::mtext::AttachmentPoint::TopLeft;
        assert!((height_for_edge(&ed, -4.0) - 4.0).abs() < 1e-12);
    }
}
