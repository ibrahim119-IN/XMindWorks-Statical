use super::document::DocumentTab;
use super::document::DynComponent;
use super::history::history_dropdown_labels;
use super::{ArrowKey, Message, OpenCADStudio};
use crate::scene::pick::grip::{grips_to_screen, grips_to_screen_paper, grips_to_screen_rte};
use crate::scene::view::viewport_pane::ViewportPane;
use crate::scene::{VIEWCUBE_PAD, VIEWCUBE_REGION_PX};
use crate::t;
use crate::ui::wrap_bar::DensitySwap;
use iced::widget::{
    button, canvas, column, container, mouse_area, pane_grid, responsive, row, scrollable, shader,
    stack, text, Row, Space,
};
use iced::window;
use iced::{keyboard, Background, Border, Color, Element, Fill, Length, Subscription, Task, Theme};
use iced_aw::ContextMenu;
use std::sync::Arc;

mod controls;
mod doc_tabs;
mod modal;
pub(in crate::app) mod overlay;
mod start_page;
mod viewcube;
mod viewport_chrome;

use controls::{dyn_component_value, viewport_controls};
use doc_tabs::doc_tab_bar;
use overlay::{
    mtext_inplace_overlay, position_canvas_overlay, position_canvas_overlay_near_cursor,
    qselect_overlay, text_inline_overlay, viewport_context_menu_overlay,
};
use start_page::start_page_view;
use viewcube::{viewcube_nav_controls, viewcube_ucs_picker, UCS_PICKER_W};
use viewport_chrome::{push_model_viewcube, push_paper_viewcube};

// Re-export the text-input element ids so sibling modules can address them at
// the `view::` path as before the split.
pub(in crate::app) use overlay::{MTEXT_TEXT_ID, TEXT_INLINE_ID};

pub(in crate::app) const VIEWPORT_CAPTURE_BOUNDS_ID: &str = "viewport-capture-bounds";

const VIEWCUBE_HIT_SIZE: f32 = VIEWCUBE_REGION_PX;

/// Background used by drafting overlays in model or paper space.
fn crosshair_background(tab: &DocumentTab, is_paper: bool) -> [f32; 4] {
    if !is_paper {
        return tab.scene.bg_color;
    }
    tab.scene.paper_bg_color
}

/// Which navigation tool the viewport cursor should advertise. The three flags
/// are mutually exclusive — every command entry point clears all of them before
/// arming one (`crate::app::commands`) — so the order here only settles a state
/// that cannot occur.
pub(in crate::app) fn nav_cursor(tab: &DocumentTab) -> crate::ui::overlay::NavCursor {
    use crate::ui::overlay::NavCursor;
    if tab.pan_mode {
        NavCursor::Pan
    } else if tab.orbit_mode {
        NavCursor::Orbit
    } else if tab.zoom_dynamic_mode {
        NavCursor::Zoom
    } else {
        NavCursor::None
    }
}

/// Clear gap (px) kept between the render-mode bar (top-left) and the ViewCube
/// (top-right) before the cube is judged to collide and hides.
const VIEWCUBE_GAP: f32 = 12.0;

/// True when a viewport `tile_w` px wide still has room for the ViewCube beside
/// a render-mode bar of measured width `bar_w`. When it doesn't, the cube hides
/// first (the bar keeps priority); the bar itself hides separately, only when it
/// no longer fits at all (its `DensitySwap`).
fn viewcube_has_room(bar_w: f32, tile_w: f32) -> bool {
    bar_w + VIEWCUBE_GAP + VIEWCUBE_REGION_PX + VIEWCUBE_PAD <= tile_w
}

/// The app's global event subscription: window, mouse and key events mapped to
/// messages. Named so tests can drive a real `iced::Event` through the same mapping.
fn main_event_message(
    ev: iced::Event,
    status: iced::event::Status,
    win_id: window::Id,
) -> Option<Message> {
    use iced::event::Status;
    match ev {
        iced::Event::Mouse(iced::mouse::Event::ButtonPressed(
            iced::mouse::Button::Left,
        )) => Some(Message::PropPointerPressed),
        iced::Event::Window(window::Event::CloseRequested) => {
            Some(Message::WindowCloseRequested(win_id))
        }
        iced::Event::Window(window::Event::Closed) => {
            Some(Message::OsWindowClosed(win_id))
        }
        iced::Event::Window(window::Event::Resized(sz)) => {
            Some(Message::WindowResized(sz.width as f32, sz.height as f32))
        }
        iced::Event::Window(window::Event::FileDropped(path)) => {
            Some(Message::FileDropped(path))
        }
        iced::Event::Keyboard(keyboard::Event::ModifiersChanged(m)) => {
            // `command()` is Cmd on macOS, Ctrl elsewhere — the
            // platform multi-select modifier for the layer list.
            Some(Message::SetModifiers {
                shift: m.shift(),
                ctrl: m.command() || m.control(),
            })
        }
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key,
            physical_key,
            modifiers,
            text,
            ..
        }) => {
            let key = crate::ui::text_util::chord_key(key, physical_key, modifiers);
            #[cfg(target_arch = "wasm32")]
            let accel = modifiers.command();
            // AltGr reaches Windows apps as Ctrl+Alt, and a macOS
            // layout types some characters with Option: when such a
            // chord produces a printable glyph (`@`, `<`, `{` on many
            // European layouts) it is typing, not a shortcut. (#1236)
            let types_glyph = text.as_deref().is_some_and(|value| {
                !value.is_empty()
                    && value
                        .chars()
                        .all(|ch| !ch.is_control() && !ch.is_whitespace())
            });
            let altgr = modifiers.control() && modifiers.alt();
            let mac_option = cfg!(target_os = "macos")
                && modifiers.alt()
                && !modifiers.control()
                && !modifiers.logo();
            let shortcut_modifier = (modifiers.control()
                || modifiers.alt()
                || modifiers.logo())
                && !(types_glyph && (altgr || mac_option));
            // Any key that produces a printable glyph types it,
            // even when its logical key resolves to navigation
            // (NumLock-on Numpad8 / Numpad2 arrive as
            // ArrowUp / ArrowDown but still carry text "8" /
            // "2"). Checked before the Arrow / history arms so
            // those numpad digits aren't swallowed as history
            // navigation. Whitespace / control text (Space,
            // Enter, Tab) falls through to the named handlers.
            // The numpad decimal key emits the OS-layout separator
            // (a comma on German/European layouts), which the
            // coordinate parser rejects. Force it to a decimal point
            // from the physical key, independent of layout.
            if !shortcut_modifier
                && status == Status::Ignored
                && matches!(
                    physical_key,
                    keyboard::key::Physical::Code(
                        keyboard::key::Code::NumpadDecimal
                            | keyboard::key::Code::NumpadComma
                    )
                )
            {
                return Some(Message::CommandAppendChar(".".to_string()));
            }
            if let Some(message) = unicode_space_message(&key, text.as_deref(), modifiers, status) {
                return Some(message);
            }
            if !shortcut_modifier && status == Status::Ignored {
                if let Some(t) = text.as_deref() {
                    if !t.is_empty()
                        && t.chars().all(|c| !c.is_control() && !c.is_whitespace())
                    {
                        return Some(Message::CommandAppendChar(t.to_string()));
                    }
                }
            }
            let has_printable_text = text.as_deref().is_some_and(|value| {
                !value.is_empty()
                    && value
                        .chars()
                        .all(|ch| !ch.is_control() && !ch.is_whitespace())
            });
            let arrow = match &key {
                keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
                    Some(ArrowKey::Up)
                }
                keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
                    Some(ArrowKey::Down)
                }
                keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => {
                    Some(ArrowKey::Left)
                }
                keyboard::Key::Named(keyboard::key::Named::ArrowRight) => {
                    Some(ArrowKey::Right)
                }
                _ => None,
            };
            if !has_printable_text && status == Status::Ignored {
                if let Some(direction) = arrow {
                    return Some(Message::ArrowKeyPressed {
                        direction,
                        shortcut: shortcut_key_name(&key, modifiers)?,
                        extend_selection: modifiers.shift(),
                    });
                }
            }
            if !has_printable_text
                && status == Status::Captured
                && matches!(arrow, Some(ArrowKey::Up | ArrowKey::Down))
            {
                return Some(Message::CommandLineArrowProbe {
                    direction: arrow?,
                    extend_selection: modifiers.shift(),
                });
            }
            // The focused command line captures Delete to edit its
            // text. An unmodified Delete it captured may still erase
            // the selection; the focus answer decides, as for arrows.
            if status == Status::Captured
                && matches!(key, keyboard::Key::Named(keyboard::key::Named::Delete))
                && !modifiers.shift()
                && !modifiers.control()
                && !modifiers.alt()
                && !modifiers.logo()
            {
                return Some(Message::CapturedDeleteProbe);
            }
            // A focused web text field needs the browser clipboard;
            // drawing shortcuts only run for ignored C/V events.
            #[cfg(target_arch = "wasm32")]
            if accel && status == Status::Captured {
                if let keyboard::Key::Character(value) = &key {
                    if value.eq_ignore_ascii_case("v") {
                        return Some(Message::WebFieldPaste);
                    }
                    if value.eq_ignore_ascii_case("c") {
                        return Some(Message::WebFieldCopy);
                    }
                }
            }
            let shortcut = shortcut_key_name(&key, modifiers)?;
            if status == Status::Captured && shortcut.rsplit('+').next() == Some("ESCAPE") {
                return Some(Message::CapturedEscape);
            }
            (status == Status::Ignored
                || crate::app::shortcuts::is_global_key(&shortcut))
            .then_some(Message::NativeShortcutPressed(shortcut))
        }
        _ => None,
    }
}

/// A space typed as text rather than as the Space key. winit reports a space
/// that SendInput delivers as a Unicode character (KEYEVENTF_UNICODE, as
/// on-screen keyboards and remote tools send it) with an unidentified key and
/// `text == " "`, while the physical Space key is `Key::Named(Space)`. Such a
/// space takes the Space route, so it types exactly as Space does. The physical
/// key keeps its own shortcut name. Only the unfocused case reaches here: a
/// focused text field types the space itself. Chords are not text.
fn unicode_space_message(
    key: &keyboard::Key,
    text: Option<&str>,
    modifiers: keyboard::Modifiers,
    status: iced::event::Status,
) -> Option<Message> {
    let typed_space = text == Some(" ") && !matches!(key, keyboard::Key::Named(_));
    let shortcut_modifier = modifiers.control() || modifiers.alt() || modifiers.logo();
    (typed_space && !shortcut_modifier && status == iced::event::Status::Ignored)
        .then(|| Message::NativeShortcutPressed("SPACE".to_string()))
}

fn hatch_pattern_key_event(
    event: iced::Event,
    status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    if !matches!(status, iced::event::Status::Captured) {
        return None;
    }
    let iced::Event::Keyboard(keyboard::Event::KeyPressed { key, .. }) = event else {
        return None;
    };
    match key {
        keyboard::Key::Named(keyboard::key::Named::ArrowLeft) => {
            Some(Message::PropHatchPatternNavigate(-1))
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowRight) => {
            Some(Message::PropHatchPatternNavigate(1))
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowUp) => {
            Some(Message::PropHatchPatternNavigate(-2))
        }
        keyboard::Key::Named(keyboard::key::Named::ArrowDown) => {
            Some(Message::PropHatchPatternNavigate(2))
        }
        _ => None,
    }
}

fn shortcut_capture_key_event(
    event: iced::Event,
    _status: iced::event::Status,
    _window: window::Id,
) -> Option<Message> {
    let iced::Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, .. }) = event else {
        return None;
    };
    // Ignore bare modifier presses so holding Ctrl+Shift before the final
    // key doesn't end the capture early.
    if let keyboard::Key::Named(named) = &key {
        if matches!(
            named,
            keyboard::key::Named::Control
                | keyboard::key::Named::Shift
                | keyboard::key::Named::Alt
                | keyboard::key::Named::Super
                | keyboard::key::Named::Meta
        ) {
            return None;
        }
    }
    // Esc backs out of capture (and abandons an unfinished draft row) —
    // binding the ESCAPE key itself is still possible via SHORTCUTS SET.
    if matches!(key, keyboard::Key::Named(keyboard::key::Named::Escape)) {
        return Some(Message::ShortcutCaptureCancel);
    }
    shortcut_key_name(&key, modifiers).map(Message::ShortcutCaptureKey)
}

fn shortcut_key_name(key: &keyboard::Key, modifiers: keyboard::Modifiers) -> Option<String> {
    let key = match key {
        keyboard::Key::Character(value) if !value.is_empty() => value.to_uppercase(),
        keyboard::Key::Named(named) => {
            let name = format!("{named:?}");
            match name.as_str() {
                "ArrowUp" => "UP".to_string(),
                "ArrowDown" => "DOWN".to_string(),
                "ArrowLeft" => "LEFT".to_string(),
                "ArrowRight" => "RIGHT".to_string(),
                "PageUp" => "PAGEUP".to_string(),
                "PageDown" => "PAGEDOWN".to_string(),
                "Enter" | "Space" | "Escape" | "Delete" | "Backspace" | "Tab" | "Home" | "End"
                | "Insert" => name.to_uppercase(),
                _ if name.starts_with('F') && name[1..].chars().all(|ch| ch.is_ascii_digit()) => {
                    name
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    let mut parts = Vec::with_capacity(5);
    if modifiers.control() {
        parts.push("CTRL".to_string());
    }
    if modifiers.logo() {
        parts.push("CMD".to_string());
    }
    if modifiers.alt() {
        parts.push("ALT".to_string());
    }
    if modifiers.shift() {
        parts.push("SHIFT".to_string());
    }
    parts.push(key);
    Some(parts.join("+"))
}

/// `ViewportRenderMode` enum carries the raw DXF integers, not a label,
/// so wrap it locally with a friendly name renderer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct RenderModeChoice(pub codec::entities::ViewportRenderMode);

impl std::fmt::Display for RenderModeChoice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::t!(crate::modules::view::visual_style::label_for(self.0)).as_ref())
    }
}

impl OpenCADStudio {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn view(&self, window_id: window::Id) -> Element<'_, Message> {
        // ── Floating panel windows ─────────────────────────────────────────
        // All dialogs are in-canvas modals now (Plan B); view_main stacks the
        // active one. `window_id` is unused — there is only the main window.
        let _ = window_id;
        // Pan latency on a large drawing is ~120 ms while `update`, `prepare`
        // and `encode` together account for ~1 ms of it, the GPU sits at 0-8%,
        // and encoding no scene at all changes nothing. Widget-tree
        // construction is the largest span between the input handler returning
        // and `prepare` running, and it was never measured.
        let started = crate::perf::enabled().then(iced::time::Instant::now);
        let element = crate::ui::titlebar::window_frame(self.view_main());
        if let Some(started) = started {
            let elapsed_ms = started.elapsed().as_secs_f64() * 1000.0;
            if elapsed_ms >= 1.0 {
                crate::perf_record!("[perf] view {:>7.1}ms", elapsed_ms);
            }
        }
        crate::perf::note_view_finish();
        element
    }

    /// The primary window: viewport, ribbon, tab bar, status bar. Split out of
    /// `view` so the single-window web build can render it directly, bypassing
    /// the multi-window id dispatch above (the web build has no extra windows).
    pub fn view_main(&self) -> Element<'_, Message> {
        // Section marks for `view-detail`. A closure over a RefCell rather
        // than one binding per section: two of these sections sit inside a
        // nested block and would otherwise be out of scope at the report.
        let view_t0 = crate::perf::enabled().then(iced::time::Instant::now);
        let view_marks: std::cell::RefCell<Vec<(&'static str, f64)>> =
            std::cell::RefCell::new(Vec::with_capacity(8));
        let mark = |name: &'static str| {
            if let Some(t0) = view_t0 {
                view_marks
                    .borrow_mut()
                    .push((name, t0.elapsed().as_secs_f64() * 1000.0));
            }
        };

        let i = self.active_tab;
        let tab = &self.tabs[i];
        // Dynamic input is built before the status bar and properties panel,
        // so seed its shared formatter here rather than relying on either of
        // those later views to have done it for this drawing/thread.
        crate::entities::common::set_unit_context(
            crate::entities::common::UnitContext::from_header(&tab.scene.document.header),
        );
        let thumbnail_capture_clean = self.thumbnail_capture_clean;
        let theme_text = self.active_theme.palette().background.base.text;
        let viewcube_text_color = [theme_text.r, theme_text.g, theme_text.b, theme_text.a];
        let is_paper = tab.scene.current_layout != "Model";
        let committed_render_mode = if is_paper {
            tab.scene
                .active_viewport_render_mode()
                .unwrap_or(tab.render_mode)
        } else {
            tab.render_mode
        };
        // Gallery hover is a non-destructive live preview: only the shader's
        // input changes. Dismissal restores the committed mode, while clicking
        // a row follows the normal SetRenderMode path and persists it.
        let viewport_render_mode = if self.render_mode_menu_open {
            self.render_mode_preview.unwrap_or(committed_render_mode)
        } else {
            committed_render_mode
        };
        // Adaptive corner widgets: the ViewCube shows only while the active
        // viewport is wide enough to hold it *beside* the render-mode bar, whose
        // real width is measured each frame by its `DensitySwap` and read back
        // here (from the previous frame). This drives the GPU cube (via the pane
        // flag), the ViewCube nav/UCS widgets, and the hover hit-test alike, so
        // they never overlap. The bar itself hides independently (its own
        // DensitySwap) only when it no longer fits at all.
        let render_bar_w =
            f32::from_bits(self.render_bar_w.load(std::sync::atomic::Ordering::Relaxed));
        let active_vp_w = if is_paper {
            tab.scene
                .active_viewport
                .and_then(|h| {
                    let (cw, ch) = tab.scene.selection.borrow().view.vp_size;
                    tab.scene.viewport_screen_rect(h, (cw, ch))
                })
                .map(|r| r.width)
                .unwrap_or(f32::INFINITY)
        } else {
            let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
            tab.scene.active_model_tile_bounds(vw, vh).width
        };
        let viewcube_visible = self.show_viewcube
            && !thumbnail_capture_clean
            && !tab.is_start
            && viewcube_has_room(render_bar_w, active_vp_w);
        // Start tab: render welcome page in place of the viewport.
        // Surrounding chrome (tab bar, status bar) stays; the welcome widget
        // returned here also flags the rest of `view` to skip drawing-only
        // overlays via `tab.is_start`.
        // Unified GPU widget for both layouts. A paper layout renders through
        // the same shader as model space: a full-canvas top-locked "sheet"
        // viewport draws the layout's own geometry (white sheet + entities +
        // borders) and the floating content viewports blit on top.
        mark("viewport_3d");
        let viewport_3d: Element<'_, Message> = if self.layout_settling && !tab.is_start {
            // Omit the shader and drafting overlays for the notice frame.
            let bg = crosshair_background(tab, is_paper);
            let lum = 0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2];
            let ink = if lum > 0.5 {
                Color::from_rgba(0.0, 0.0, 0.0, 0.55)
            } else {
                Color::from_rgba(1.0, 1.0, 1.0, 0.55)
            };
            container(
                text(crate::tr!("viewport", "preparing-layout"))
                    .size(15)
                    .color(ink),
            )
            .width(Fill)
            .height(Fill)
            .center_x(Fill)
            .center_y(Fill)
            .style(move |_| container::Style {
                background: Some(Color::from_rgba(bg[0], bg[1], bg[2], bg[3]).into()),
                ..container::Style::default()
            })
            .into()
        } else if tab.is_start {
            start_page_view(
                &self.videos,
                self.videos_loading,
                &self.video_thumbs,
                &self.discussions,
                self.discussions_loading,
                &self.recent_files,
                &self.recent_thumbs,
                self.recent_limit,
                &self.recent_limit_input,
                self.start_action_w.clone(),
                self.start_section,
            )
        } else if is_paper {
            shader(ViewportPane::model(
                &tab.scene,
                viewcube_visible,
                !thumbnail_capture_clean,
                viewport_render_mode,
                viewcube_text_color,
            ))
            .width(Fill)
            .height(Fill)
            .into()
        } else {
            // Model space: a pane_grid of per-pane shader widgets (rendering
            // only). The input mouse_areas live in a SECOND, identical pane_grid
            // layered ABOVE the crosshair overlay (`model_input_layer` below) —
            // they must sit above the selection overlay, whose `Hidden` cursor
            // interaction otherwise "levitates" the cursor and starves any layer
            // beneath it of mouse events. A separate eventless `responsive`
            // Space captures the area size to keep `vp_size` / tile rects
            // current (building the pane_grid inside `responsive` resets the
            // mouse_areas' hover state and drops their move events).
            let scene = &tab.scene;
            let show_viewcube = viewcube_visible;
            let show_interaction = !thumbnail_capture_clean;
            let render_mode = viewport_render_mode;
            let size_probe: Element<'_, Message> = responsive(move |size| {
                {
                    let mut sel = scene.selection.borrow_mut();
                    sel.view.vp_size = (size.width, size.height);
                }
                scene.sync_tiles_from_panes(size.width, size.height);
                Space::new().width(Fill).height(Fill)
            })
            .into();
            let shaders =
                pane_grid::PaneGrid::new(&scene.model_panes, move |_pane, &idx, _maximized| {
                    pane_grid::Content::new(
                        shader(ViewportPane::for_pane(
                            scene,
                            show_viewcube,
                            show_interaction,
                            render_mode,
                            idx,
                            viewcube_text_color,
                        ))
                        .width(Fill)
                        .height(Fill),
                    )
                })
                .width(Fill)
                .height(Fill)
                .min_size(scene.model_pane_min_px())
                .spacing(crate::scene::TILE_DIVIDER_PX);
            stack![size_probe, shaders].width(Fill).height(Fill).into()
        };

        // Per-pane input layer: a pane_grid of transparent mouse_areas matching
        // the shader pane_grid (same `model_panes` → identical layout). Layered
        // above the crosshair overlay so it actually receives mouse events, and
        // it owns the divider resize. Only built for the Model layout.
        mark("model_input");
        let model_input_layer: Option<Element<'_, Message>> =
            if is_paper || tab.is_start || self.layout_settling {
                None
            } else {
                let scene = &tab.scene;
                Some(
                    pane_grid::PaneGrid::new(&scene.model_panes, |_pane, &idx, _maximized| {
                        pane_grid::Content::new(pane_mouse_area(idx))
                    })
                    .width(Fill)
                    .height(Fill)
                    .min_size(scene.model_pane_min_px())
                    .spacing(crate::scene::TILE_DIVIDER_PX)
                    .on_resize(6.0, Message::PaneResized)
                    .into(),
                )
            };

        mark("grid");
        let grid_overlay = if self.layout_settling || tab.is_start {
            Space::new().into()
        } else {
            let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
            let model_basis = {
                let (o, ux, uy, uz) = tab.ucs_xform().axes();
                let (ux, uy, uz) = super::helpers::drafting_axes(
                    ux,
                    uy,
                    uz,
                    self.isometric_drafting,
                    self.iso_plane,
                    self.snap_angle_deg,
                );
                (o, (ux.as_vec3(), uy.as_vec3(), uz.as_vec3()))
            };
            // The first paper frame spends seconds in this block and `grid`
            // alone cannot say which part. Reported only when it costs
            // something, so ordinary frames stay quiet.
            let t_grid = crate::perf::enabled().then(iced::time::Instant::now);
            let views = tab.scene.grid_views(vw, vh);
            let views_ms = crate::perf::elapsed_ms(t_grid);
            let view_count = views.len();
            let t_params = crate::perf::enabled().then(iced::time::Instant::now);
            let grid: Vec<crate::ui::overlay::GridParams> = views
                .into_iter()
                .map(|(bounds, cam, handle)| {
                    let (origin, mut axes): (glam::DVec3, _) = if is_paper {
                        match tab.ucs_from_viewport(handle) {
                            Some(u) => {
                                let (o, ux, uy, uz) = super::helpers::UcsXform::from_ucs(&u).axes();
                                (o, (ux.as_vec3(), uy.as_vec3(), uz.as_vec3()))
                            }
                            None => (
                                glam::DVec3::ZERO,
                                (glam::Vec3::X, glam::Vec3::Y, glam::Vec3::Z),
                            ),
                        }
                    } else {
                        model_basis
                    };
                    if is_paper {
                        let (ux, uy, uz) = super::helpers::drafting_axes(
                            axes.0.as_dvec3(),
                            axes.1.as_dvec3(),
                            axes.2.as_dvec3(),
                            self.isometric_drafting,
                            self.iso_plane,
                            self.snap_angle_deg,
                        );
                        axes = (ux.as_vec3(), uy.as_vec3(), uz.as_vec3());
                    }
                    // BUG FIX: the display step used to ignore GRIDUNIT entirely
                    // (hardcoded 1.0 base). It now resizes from the DSettings
                    // grid spacing, and honors "Display grid beyond Limits".
                    let (step_x, step_y) = crate::ui::overlay::compute_grid_steps(
                        self.grid_spacing_x,
                        self.grid_spacing_y,
                        cam.distance,
                        cam.fov_y,
                        bounds,
                        self.grid_adaptive,
                    );
                    let limits = if self.grid_beyond_limits {
                        None
                    } else {
                        tab.scene.grid_limits_for_viewport(handle)
                    };
                    crate::ui::overlay::GridParams {
                        view_rot: cam.view_proj_rte(bounds),
                        eye: cam.eye(),
                        bounds,
                        step_x,
                        step_y,
                        major_every: self.grid_major_every,
                        origin,
                        axes,
                        limits,
                    }
                })
                .collect();
            let params_ms = crate::perf::elapsed_ms(t_params);
            let t_bg = crate::perf::enabled().then(iced::time::Instant::now);
            let bg = crosshair_background(tab, is_paper);
            let bg_ms = crate::perf::elapsed_ms(t_bg);
            if views_ms + params_ms + bg_ms >= 1.0 {
                crate::perf_record!(
                    "[perf] grid-detail views={views_ms:.1}ms params={params_ms:.1}ms \
bg={bg_ms:.1}ms n={view_count}"
                );
            }
            let bg_lum = 0.299 * bg[0] + 0.587 * bg[1] + 0.114 * bg[2];
            let grid_style = crate::ui::overlay::GridStyle {
                opacity: self.model_space.grid_opacity,
                bg_luminance: bg_lum,
                theme_lines: self.model_space.resolve_grid_colors(&self.active_theme, is_paper),
            };
            crate::ui::overlay::grid_overlay(grid, grid_style)
        };

        mark("selection_overlay");
        let selection_overlay = if self.layout_settling || tab.is_start {
            Space::new().into()
        } else {
            // Hold a single `Ref<'_, SelectionState>` for the whole overlay
            // block. The `vp_size` and `last_move_pos` reads below become
            // field accesses on `sel_ref` (no redundant `borrow()`s), and
            // the final widget call takes `Arc::clone(&selection)` — atomic
            // bump per frame instead of a deep `SelectionState` clone.
            // `sel_ref` is a borrowed view for field reads; the widget owns
            // the Arc clone. No `selection` mutation occurs inside this block.
            let sel_ref = tab.scene.selection.borrow();
            // Snap results are in the active tile's own pixels (the snap engine
            // runs with the tile at the origin), while the overlay draws in canvas
            // pixels: move them by the tile origin, as the grips and OTRACK do.
            let (snap_vw, snap_vh) = sel_ref.view.vp_size;
            let snap_tile = tab
                .scene
                .viewport_edit_frame((snap_vw, snap_vh))
                .map(|(_, full)| full)
                .unwrap_or_else(|| tab.scene.active_model_tile_bounds(snap_vw, snap_vh));
            let to_canvas = |p: iced::Point| iced::Point::new(p.x + snap_tile.x, p.y + snap_tile.y);
            let snap_info = tab.snap_result.map(|s| (to_canvas(s.screen), s.snap_type));
            let snap_ext_base = tab
                .snap_result
                .and_then(|s| s.extension_base)
                .map(to_canvas);
            let snap_ext_base2 = tab
                .snap_result
                .and_then(|s| s.extension_base2)
                .map(to_canvas);
            let snap_label = tab.snap_result.and_then(|s| match s.tooltip {
                Some(tooltip) => Some(tooltip.text()),
                None => crate::ui::overlay::snap_mode_name(s.snap_type).map(str::to_string),
            });
            let snap_cross =
                crate::ui::overlay::is_tracking_crossing(tab.snap_result.and_then(|s| s.tooltip));

            let show_grips = tab.active_cmd.is_none()
                || tab
                    .active_cmd
                    .as_ref()
                    .is_some_and(|cmd| cmd.name() == "STRETCH");

            let grips: Vec<crate::ui::overlay::GripMarker> = if show_grips
                && !tab.selected_grips.is_empty()
            {
                let (vw, vh) = sel_ref.view.vp_size;
                // Overlays project through the active tile's camera, so
                // they must use the active tile's screen rectangle (with
                // its canvas offset) — not the whole canvas — or they
                // land in the wrong place in a tiled layout.
                // Inside a floating viewport the pane is the viewport's own
                // rect + camera; otherwise the active model tile.
                let edit_frame = tab.scene.viewport_edit_frame((vw, vh));
                let bounds = match &edit_frame {
                    Some((_, full)) => *full,
                    None => tab.scene.active_model_tile_bounds(vw, vh),
                };
                let sel_h = tab.selected_handle;
                // Mark the Properties panel's current point grip hot.
                let current_vertex_grip: Option<usize> = tab
                    .properties
                    .prop_vertex_indicator_active
                    .then(|| sel_h)
                    .flatten()
                    .and_then(|h| {
                        let indexed = match tab.scene.document.get_entity(h) {
                            Some(codec::EntityType::LwPolyline(_))
                            | Some(codec::EntityType::Polyline2D(_))
                            | Some(codec::EntityType::Polyline3D(_))
                            | Some(codec::EntityType::Spline(_))
                            | Some(codec::EntityType::Face3D(_))
                            | Some(codec::EntityType::PolygonMesh(_)) => true,
                            _ => false,
                        };
                        indexed.then_some(tab.properties.prop_vertex)
                    });
                // In-viewport grips are model-space; project them with the
                // viewport camera so they sit on the wire the GPU draws.
                // Paper entities use the 2-D paper transform; the model tab
                // uses the model camera.
                let screen_grips = if let Some((cam, _)) = &edit_frame {
                    grips_to_screen_rte(
                        &tab.selected_grips,
                        cam.view_proj_rte(bounds),
                        cam.eye(),
                        bounds,
                    )
                } else if is_paper {
                    let cam = tab.scene.camera.borrow();
                    let aspect = if vh > 0.0 { vw / vh } else { 1.0 };
                    let half_h = cam.ortho_size();
                    let half_w = half_h * aspect;
                    let tx = cam.target.x as f32;
                    let ty = cam.target.y as f32;
                    drop(cam);
                    grips_to_screen_paper(&tab.selected_grips, tx, ty, half_w, half_h, bounds)
                } else {
                    let cam = tab.scene.camera.borrow();
                    grips_to_screen(&tab.selected_grips, &cam, bounds)
                };
                screen_grips
                    .into_iter()
                    .enumerate()
                    .filter(|(_, (_, screen, _, _, _))| {
                        screen.x.is_finite()
                            && screen.y.is_finite()
                            && screen.x >= -bounds.width
                            && screen.x <= bounds.width * 2.0
                            && screen.y >= -bounds.height
                            && screen.y <= bounds.height * 2.0
                    })
                    .map(|(index, (grip_id, screen, _is_midpoint, shape, dir))| {
                        let owner = tab.selected_grip_handles.get(index).copied();
                        let is_hot = owner.is_some_and(|handle| {
                            tab.hot_grips.contains(&(handle, grip_id))
                                || tab.active_grip.as_ref().is_some_and(|edit| {
                                    edit.targets.iter().any(|target| {
                                        target.handle == handle && target.grip_id == grip_id
                                    })
                                })
                                || (Some(handle) == sel_h && Some(grip_id) == current_vertex_grip)
                        });
                        let is_hovered = owner.is_some_and(|handle| {
                            self.grip_hover.as_ref().is_some_and(|hover| {
                                hover.handle == handle && hover.grip_id == grip_id
                            })
                        });
                        crate::ui::overlay::GripMarker {
                            pos: screen,
                            shape,
                            is_hot,
                            is_hovered,
                            dir,
                        }
                    })
                    .collect()
            } else {
                vec![]
            };
            let control_polygon = tab.selected_handle.and_then(|handle| {
                let spline = match tab.scene.document.get_entity(handle) {
                    Some(codec::EntityType::Spline(spline))
                        if crate::entities::spline::shows_control_vertices(spline) => spline,
                    _ => return None,
                };
                if tab
                    .selected_grip_handles
                    .iter()
                    .any(|owner| *owner != handle)
                {
                    return None;
                }
                let points: Vec<_> = grips
                    .iter()
                    .filter(|grip| grip.shape == crate::scene::model::object::GripShape::Circle)
                    .map(|grip| grip.pos)
                    .collect();
                (points.len() >= 2)
                    .then_some((points, spline.flags.closed || spline.flags.periodic))
            });
            let grip_clip = if grips.is_empty() {
                None
            } else {
                let (vw, vh) = sel_ref.view.vp_size;
                Some(
                    tab.scene
                        .viewport_edit_frame((vw, vh))
                        .map(|(_, bounds)| bounds)
                        .unwrap_or_else(|| tab.scene.active_model_tile_bounds(vw, vh)),
                )
            };

            let (vw, vh) = sel_ref.view.vp_size;
            // Active tile rectangle (canvas-offset included) so grid / UCS
            // icon / crosshair project through the active pane's camera at
            // the correct place and scale.
            let vp_bounds = tab.scene.active_model_tile_bounds(vw, vh);

            // The UCS icon shows the active pane's UCS tripod: the model view, or
            // (inside a floating viewport) projected through the viewport camera
            // at the viewport's rect so it tracks the in-viewport UCS.
            // Rotation-only projection (view_proj_rte): the icon shows axis
            // DIRECTIONS only, so the full view_proj's huge UTM translation would
            // cancel catastrophically in f32 and make the tripod jitter.
            let ucs_icons: Vec<crate::ui::overlay::UcsIconParams> = if !self.show_ucs_icon {
                vec![]
            } else if let Some((vp_cam, full)) = tab.scene.viewport_edit_frame((vw, vh)) {
                let (_, ux, uy, uz) = tab.ucs_xform().axes();
                let origin_screen = self
                    .ucs_icon_at_origin
                    .then(|| {
                        vp_cam
                            .project(tab.ucs_origin_world(), full)
                            .map(|p| iced::Point::new(full.x + p.x, full.y + p.y))
                    })
                    .flatten();
                vec![crate::ui::overlay::UcsIconParams {
                    view_proj: vp_cam.view_proj_rte(full),
                    bounds: full,
                    axes: (ux.as_vec3(), uy.as_vec3(), uz.as_vec3()),
                    origin_screen,
                    hover: self.ucs_icon_hover,
                    selected: self.ucs_icon_selected,
                }]
            } else if !is_paper {
                // One icon per Model pane — each at its own UCS origin, projected
                // through that pane's camera at its pane rect. Only the active
                // pane carries the interactive hover / selected grips.
                let (_, ux, uy, uz) = tab.ucs_xform().axes();
                let origin_w = tab.ucs_origin_world();
                let active = tab.scene.active_model_tile.get();
                let live = tab.scene.camera.borrow().clone();
                tab.scene
                    .model_tiles
                    .borrow()
                    .iter()
                    .enumerate()
                    .map(|(i, t)| {
                        let b = iced::Rectangle {
                            x: t.rect.x * vw,
                            y: t.rect.y * vh,
                            width: (t.rect.width * vw).max(1.0),
                            height: (t.rect.height * vh).max(1.0),
                        };
                        let cam = if i == active {
                            live.clone()
                        } else {
                            t.camera.clone()
                        };
                        let origin_screen = self
                            .ucs_icon_at_origin
                            .then(|| {
                                cam.project(origin_w, b)
                                    .map(|p| iced::Point::new(b.x + p.x, b.y + p.y))
                            })
                            .flatten();
                        crate::ui::overlay::UcsIconParams {
                            view_proj: cam.view_proj_rte(b),
                            bounds: b,
                            axes: (ux.as_vec3(), uy.as_vec3(), uz.as_vec3()),
                            origin_screen,
                            hover: i == active && self.ucs_icon_hover,
                            selected: i == active && self.ucs_icon_selected,
                        }
                    })
                    .collect()
            } else {
                vec![]
            };

            // OST tracking points → screen positions, projected relative-to-eye
            // so they stay precise at UTM-scale coordinates (the full
            // view-projection cancels catastrophically in f32). Must project
            // through the active pane's camera at its rect (canvas offset
            // included) — like the grips and UCS icon above — or the marker
            // lands in the wrong place (tiled layout) or off-screen (floating
            // viewport). Without the `ob.x/ob.y` offset it silently vanishes.
            // Shared OTRACK projection basis: the active pane's camera + rect
            // (canvas offset included), matching the grips / UCS icon above.
            let drafting_alignment_active = self.snapper.alignment_active()
                || (tab.active_grip.is_some() && (self.polar_mode || self.ortho_mode));

            let otrack_proj: Option<(glam::Mat4, glam::DVec3, iced::Rectangle)> =
                if drafting_alignment_active {
                    Some(
                        if let Some((vp_cam, full)) = tab.scene.viewport_edit_frame((vw, vh)) {
                            (vp_cam.view_proj_rte(full), vp_cam.eye(), full)
                        } else {
                            let cam = tab.scene.camera.borrow();
                            (cam.view_proj_rte(vp_bounds), cam.eye(), vp_bounds)
                        },
                    )
                } else {
                    None
                };
            let ost_project =
                |w: glam::DVec3, view_rot: glam::Mat4, eye: glam::DVec3, ob: iced::Rectangle| {
                    let ndc = view_rot.project_point3((w - eye).as_vec3());
                    iced::Point::new(
                        ob.x + (ndc.x + 1.0) * 0.5 * ob.width,
                        ob.y + (1.0 - ndc.y) * 0.5 * ob.height,
                    )
                };
            let ost_points: Vec<crate::ui::overlay::OstTrackPoint> =
                if let Some((view_rot, eye, ob)) = otrack_proj {
                    self.snapper
                        .tracking_points
                        .iter()
                        .filter_map(|&wp| {
                            let s = ost_project(wp, view_rot, eye, ob);
                            (s.x.is_finite() && s.y.is_finite())
                                .then_some(crate::ui::overlay::OstTrackPoint { screen: s })
                        })
                        .collect()
                } else {
                    vec![]
                };
            // The active alignment vector: a dashed guide from the acquired
            // tracking point through the locked cursor, so the user sees the
            // extension / tracking line they are snapped to (#219).
            // An intersection lock is the meeting of two tracking vectors, so
            // both are drawn — one guide alone hides what the point is (#1313).
            let otrack_lines: Vec<(iced::Point, iced::Point)> = match otrack_proj {
                Some((view_rot, eye, ob)) => {
                    let a = ost_project(tab.last_cursor_world, view_rot, eye, ob);
                    self.otrack_active
                        .into_iter()
                        .chain(self.otrack_cross)
                        .filter_map(|(base, _dir)| {
                            let b = ost_project(base, view_rot, eye, ob);
                            (b.x.is_finite()
                                && b.y.is_finite()
                                && a.x.is_finite()
                                && a.y.is_finite())
                                .then_some((b, a))
                        })
                        .collect()
                }
                None => vec![],
            };
            // The acquired Parallel-snap reference, marked on its line (#277).
            let parallel_ref_marker: Option<iced::Point> =
                match (otrack_proj, self.snapper.parallel_ref) {
                    (Some((view_rot, eye, ob)), Some((_, pt))) => {
                        let s = ost_project(pt, view_rot, eye, ob);
                        (s.x.is_finite() && s.y.is_finite()).then_some(s)
                    }
                    _ => None,
                };

            // Model-space pane dividers (none in paper / single-pane layouts).
            let dividers = if !is_paper {
                let (vw, vh) = sel_ref.view.vp_size;
                tab.scene.model_pane_dividers(vw, vh)
            } else {
                vec![]
            };

            // Pane move (drag-to-swap) visuals: source pane rect + the drop
            // target pane under the cursor.
            let (pane_move_rect, pane_drop_rect) = match self.pane_move_from {
                Some(from) if !is_paper => {
                    let (vw, vh) = sel_ref.view.vp_size;
                    let cursor = sel_ref.input.last_move_pos;
                    let tiles = tab.scene.model_tiles.borrow();
                    let px = |t: &crate::scene::ModelTile| iced::Rectangle {
                        x: t.rect.x * vw,
                        y: t.rect.y * vh,
                        width: t.rect.width * vw,
                        height: t.rect.height * vh,
                    };
                    let src = tiles.get(from).map(px);
                    let drop = cursor.and_then(|c| {
                        tiles.iter().enumerate().find(|(i, t)| {
                            *i != from
                                && c.x >= t.rect.x * vw
                                && c.x < (t.rect.x + t.rect.width) * vw
                                && c.y >= t.rect.y * vh
                                && c.y < (t.rect.y + t.rect.height) * vh
                        })
                    });
                    (src, drop.map(|(_, t)| px(t)))
                }
                _ => (None, None),
            };

            let hover_locked = tab
                .scene
                .hover_highlight
                .map(|h| tab.scene.is_layer_locked(h))
                .unwrap_or(false);
            let point_cursor = tab
                .active_cmd
                .as_ref()
                .is_some_and(|cmd| !cmd.needs_entity_pick() && !cmd.is_selection_gathering());
            let constraint_cursor_badge = if is_paper {
                None
            } else {
                tab.scene.hover_highlight.and_then(|handle| {
                    tab.scene
                        .parametric_constraint_set(tab.current_parametric_scope())
                        .and_then(|set| {
                            set.constraints_touching(handle)
                                .find(|constraint| {
                                    constraint.kind
                                        == crate::scene::parametric_constraints::ConstraintKind::Concentric
                                })
                                .or_else(|| set.constraints_touching(handle).next())
                        })
                        .map(|constraint| constraint.kind.glyph_symbol().to_string())
                })
            };
            let constraint_glyphs: std::sync::Arc<
                [crate::scene::parametric_constraints::GlyphEntry],
            > = if is_paper {
                std::sync::Arc::from([])
            } else {
                let scope = tab.current_parametric_scope();
                tab.scene.cached_glyph_placements(
                    scope,
                    sel_ref.view.vp_size,
                    self.show_constraint_values,
                    self.constraint_bar_display,
                    self.constraint_bar_mode,
                )
            };
            // Selection stays OUTSIDE the cache (applied post-hoc): a selection
            // change must not invalidate the placement memo.
            let constraint_glyph_selected: std::sync::Arc<[bool]> = constraint_glyphs
                .iter()
                .map(|entry| tab.scene.selected_constraint == Some(entry.id))
                .collect();
            crate::ui::overlay::selection_overlay(
                std::sync::Arc::clone(&tab.scene.selection),
                snap_info,
                snap_ext_base,
                snap_ext_base2,
                grips,
                control_polygon,
                grip_clip,
                ucs_icons,
                ost_points,
                otrack_lines,
                parallel_ref_marker,
                // ViewCube hover region matches the drawn cube — gone when hidden.
                !is_paper && viewcube_visible,
                dividers,
                pane_move_rect,
                pane_drop_rect,
                nav_cursor(tab),
                self.ribbon.open_dropdown.is_some(),
                hover_locked,
                crosshair_background(tab, is_paper),
                crate::ui::overlay::CrosshairOptions {
                    size_percent: self.cursor_size,
                    pick_box: self.pick_box,
                    cursor_type: self.cursor_type,
                    point_mode: point_cursor,
                    color: self.crosshair_color,
                    isometric: self.isometric_drafting,
                    iso_plane: self.iso_plane,
                    snap_angle_deg: self.snap_angle_deg,
                    pick_pending: self.pending_pick_label().is_some(),
                    // An infinite-line preview runs along the arms; drop them
                    // so the preview stays visible (#1437).
                    hide_arms: tab
                        .active_cmd
                        .as_ref()
                        .is_some_and(|c| matches!(c.name(), "XLINE" | "RAY")),
                    snap_color: self.snap_marker_color,
                    snap_marker_size: self.snap_marker_size,
                },
                crate::ui::overlay::SelectionVisualOptions {
                    area: self.model_space.selection_area,
                    opacity: self.model_space.selection_opacity,
                    window_color: self.model_space.selection_window_color,
                    crossing_color: self.model_space.selection_crossing_color,
                    highlight_color: self.model_space.selection_highlight_color,
                    grip_size: self.model_space.grip_size as f32,
                    grip_color: self.model_space.grip_color,
                    grip_hot: self.model_space.grip_hot,
                    grip_hover: self.model_space.grip_hover,
                },
                constraint_glyphs,
                constraint_glyph_selected,
                self.constraint_glyph_tooltip
                    .map(|kind| crate::t!(kind.label()).into_owned()),
                constraint_cursor_badge,
                snap_label,
                snap_cross,
            )
        };

        mark("viewport_mouse");
        let viewport_mouse = mouse_area(container(
            iced::widget::Space::new().width(Fill).height(Fill),
        ))
        .on_move(Message::ViewportMove)
        .on_press(Message::ViewportLeftPress)
        .on_release(Message::ViewportLeftRelease)
        .on_right_press(Message::ViewportRightPress)
        .on_right_release(Message::ViewportRightRelease)
        .on_middle_press(Message::ViewportMiddlePress)
        .on_middle_release(Message::ViewportMiddleRelease)
        .on_scroll(Message::ViewportScroll)
        .on_exit(Message::ViewportExit);

        let desk_bg = self.model_space.resolve_desk_bg();
        let desk_color = Color {
            r: desk_bg[0],
            g: desk_bg[1],
            b: desk_bg[2],
            a: desk_bg[3],
        };
        let bg_color = if is_paper {
            desk_color
        } else {
            let c = tab.scene.bg_color;
            Color {
                r: c[0],
                g: c[1],
                b: c[2],
                a: c[3],
            }
        };

        // Dynamic input overlay — editable boxes near the cursor, one per
        // quantity the active command is asking for (X/Y, or polar
        // distance+angle, or a single distance/angle). TAB moves focus
        // between boxes; typing locks a box to a fixed value while the
        // rest keep tracking the cursor. The field set is maintained in
        // `tab.dyn_fields` by `sync_dyn_fields`.
        // A pick step (object selection) has no input box, but still shows
        // its prompt ("Select first object …") near the cursor as a hint.
        let dyn_picks_object = tab
            .active_cmd
            .as_ref()
            .map(|c| c.needs_entity_pick() || c.needs_structure_point_pick())
            .unwrap_or(false);
        let dyn_input_overlay: Option<Element<'_, Message>> = if self.dyn_input
            && (tab.active_cmd.is_some() || tab.active_grip.is_some())
            && (!tab.dyn_fields.is_empty() || dyn_picks_object)
        {
            let w = tab.last_cursor_world;
            let base = tab.dyn_anchor.or(self.last_point);
            let label_screen = tab
                .active_cmd
                .as_ref()
                .and_then(|command| command.dyn_label_point(w))
                .and_then(|world| {
                    let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
                    let (camera, bounds) =
                        tab.scene.viewport_edit_frame((vw, vh)).unwrap_or_else(|| {
                            (
                                tab.scene.camera.borrow().clone(),
                                tab.scene.active_model_tile_bounds(vw, vh),
                            )
                        });
                    camera.project(world, bounds).and_then(|point| {
                        (point.x.is_finite() && point.y.is_finite())
                            .then(|| iced::Point::new(bounds.x + point.x, bounds.y + point.y))
                    })
                });
            // A command may drive a typed scalar by mouse (e.g. a
            // perpendicular distance to a picked object); show that live
            // value in the box until the user types over it.
            let live = tab
                .active_cmd
                .as_ref()
                .and_then(|c| c.dyn_live_value(w))
                .or_else(|| {
                    let grip = tab.active_grip.as_ref()?;
                    let action = match grip.mode {
                        crate::scene::pick::grip::GripEditMode::Lengthen => {
                            crate::scene::model::object::GripMenuAction::Lengthen
                        }
                        crate::scene::pick::grip::GripEditMode::Radius => {
                            crate::scene::model::object::GripMenuAction::Radius
                        }
                        crate::scene::pick::grip::GripEditMode::ArcLength => {
                            crate::scene::model::object::GripMenuAction::ArcLength
                        }
                        crate::scene::pick::grip::GripEditMode::RectangleWidth => {
                            crate::scene::model::object::GripMenuAction::RectangleWidth
                        }
                        crate::scene::pick::grip::GripEditMode::RectangleHeight => {
                            crate::scene::model::object::GripMenuAction::RectangleHeight
                        }
                        crate::scene::pick::grip::GripEditMode::MoveParallel => {
                            crate::scene::model::object::GripMenuAction::MoveParallel
                        }
                        _ => return None,
                    };
                    let original = self
                        .grip_originals
                        .iter()
                        .find(|(handle, _)| *handle == grip.handle)
                        .map(|(_, entity)| entity)?;
                    crate::scene::view::dispatch::grip_menu_point_value(
                        original,
                        grip.grip_id,
                        action,
                        w,
                    )
                });
            // The frame the Width/Height boxes measure in: a grip's own frame, or
            // a rectangle command's (its first corner and the far end of its
            // width axis), so a rotated rectangle reads its own W and H.
            let rect_frame = tab
                .active_grip
                .as_ref()
                .and_then(|grip| grip.rectangle_frame)
                .or_else(|| {
                    if tab.dyn_guide != crate::command::DynGuide::RectSides {
                        return None;
                    }
                    let plane = if tab.editing_model_space() {
                        tab.ucs_xform().working_plane()
                    } else {
                        crate::command::WorkingPlane::default()
                    };
                    reference_rectangle_frame(tab.dyn_anchor?, tab.dyn_ref?, plane.z)
                });
            let rectangle_values = rect_frame.map(|(opposite, width_axis, height_axis)| {
                let delta = w - opposite;
                (delta.dot(width_axis).abs(), delta.dot(height_axis).abs())
            });
            let rectangle_label_screens = rect_frame.and_then(|(opposite, width_axis, height_axis)| {
                let delta = w - opposite;
                let width = delta.dot(width_axis);
                let height = delta.dot(height_axis);
                let width_center = opposite + width_axis * (width * 0.5);
                let height_center =
                    opposite + width_axis * width + height_axis * (height * 0.5);
                let rectangle_center =
                    opposite + width_axis * (width * 0.5) + height_axis * (height * 0.5);
                let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
                let (camera, bounds) =
                    tab.scene.viewport_edit_frame((vw, vh)).unwrap_or_else(|| {
                        (
                            tab.scene.camera.borrow().clone(),
                            tab.scene.active_model_tile_bounds(vw, vh),
                        )
                    });
                let project = |point| {
                    camera.project(point, bounds).map(|screen| {
                        iced::Point::new(bounds.x + screen.x, bounds.y + screen.y)
                    })
                };
                let center = project(rectangle_center)?;
                let offset_from_center = |side: iced::Point, pixels: f32| {
                    let dx = side.x - center.x;
                    let dy = side.y - center.y;
                    let length = dx.hypot(dy);
                    if length > 1.0e-3 {
                        iced::Point::new(
                            side.x + dx / length * pixels,
                            side.y + dy / length * pixels,
                        )
                    } else {
                        side
                    }
                };
                Some((
                    offset_from_center(project(width_center)?, 14.0),
                    offset_from_center(project(height_center)?, 18.0),
                ))
            });
            // A typed polar angle swings the angle arc to that angle.
            let angle_cursor = base.and_then(|anchor| self.typed_angle_arc_point(tab, anchor, w));
            let boxes: Vec<crate::ui::overlay::DynBox> = tab
                .dyn_fields
                .iter()
                .enumerate()
                .map(|(idx, f)| {
                    let value = match (&f.buffer, live) {
                        (Some(b), _) => b.clone(),
                        (None, _) if rectangle_values.is_some() => {
                            let (width, height) = rectangle_values.unwrap();
                            match f.role {
                                crate::command::DynRole::Width => crate::entities::common::format_length(width),
                                crate::command::DynRole::Height => crate::entities::common::format_length(height),
                                _ => String::new(),
                            }
                        }
                        // An angle step with a command-supplied live value
                        // (ARC span / direction) shows it in degrees.
                        (None, Some(lv)) if f.component == DynComponent::Angle => {
                            crate::entities::common::format_angle(lv.to_radians())
                        }
                        (None, Some(lv))
                            if matches!(
                                f.component,
                                DynComponent::Scalar | DynComponent::Distance
                            ) =>
                        {
                            if f.component == DynComponent::Distance {
                                crate::entities::common::format_length(lv)
                            } else {
                                plain_value_text(
                                    lv,
                                    crate::entities::common::unit_context().luprec,
                                )
                            }
                        }
                        _ => dyn_component_value(
                            f,
                            w,
                            base,
                            &tab.ucs_xform(),
                            self.dyn_user_reshaped,
                            // A step whose boxes are absolute ordinates shows absolute
                            // values unless `@` made this point relative.
                            self.dyn_coord_absolute
                                || (self.dyn_absolute_step(self.active_tab)
                                    && !tab.dyn_coord_relative_explicit),
                            tab.dyn_fields.len() == 2
                                && tab.dyn_fields[0].component == DynComponent::Distance
                                && tab.dyn_fields[1].component == DynComponent::Angle,
                        ),
                    };
                    crate::ui::overlay::DynBox {
                        label: f.role.label().to_string(),
                        value,
                        active: idx == tab.dyn_active,
                        locked: f.locked(),
                        role: f.role,
                        center: rectangle_label_screens.and_then(|(width, height)| match f.role {
                            crate::command::DynRole::Width => Some(width),
                            crate::command::DynRole::Height => Some(height),
                            _ => None,
                        }),
                    }
                })
                .collect();
            let prompt = tab
                .active_cmd
                .as_ref()
                .map(|c| c.prompt())
                .unwrap_or_default();

            let tracking_hint = match self.otrack_kind {
                Some(crate::snap::TrackingKind::Perpendicular) => {
                    Some(crate::tr!("common", "perpendicular"))
                }
                Some(crate::snap::TrackingKind::Extension) => {
                    Some(crate::tr!("common", "extension"))
                }
                _ => None,
            };

            Some(crate::ui::overlay::dynamic_input_overlay(
                tab.last_cursor_screen,
                tab.last_point_screen,
                tab.dyn_ref_screen,
                label_screen,
                angle_cursor,
                tab.dyn_guide,
                boxes,
                prompt,
                tracking_hint,
            ))
        } else {
            None
        };

        mark("viewport_stack");
        let mut viewport_stack = if tab.is_start || self.layout_settling {
            // Start tab: only the welcome widget over a flat background.
            // Skip every drawing-only overlay (selection markers, snap info,
            // mouse-area capturing draw clicks, viewcube, nav toolbar, …).
            stack![container(viewport_3d)
                .style(move |_: &Theme| container::Style {
                    background: Some(Background::Color(bg_color)),
                    ..Default::default()
                })
                .width(Fill)
                .height(Fill)]
            .width(Fill)
            .height(Fill)
        } else if thumbnail_capture_clean {
            let capture_bg = if is_paper { desk_color } else { bg_color };
            stack![
                container(Space::new())
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(capture_bg)),
                        ..Default::default()
                    })
                    .width(Fill)
                    .height(Fill),
                viewport_3d,
            ]
            .width(Fill)
            .height(Fill)
        } else if is_paper {
            // Keep the grid above the opaque GPU sheet and below interaction UI.
            stack![
                container(Space::new())
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(desk_color)),
                        ..Default::default()
                    })
                    .width(Fill)
                    .height(Fill),
                viewport_3d,
                grid_overlay,
                selection_overlay,
                viewport_mouse,
            ]
            .width(Fill)
            .height(Fill)
        } else {
            stack![
                container(Space::new())
                    .style(move |_: &Theme| container::Style {
                        background: Some(Background::Color(bg_color)),
                        ..Default::default()
                    })
                    .width(Fill)
                    .height(Fill),
                viewport_3d,
                grid_overlay,
                selection_overlay,
            ]
            .width(Fill)
            .height(Fill)
        };

        if !thumbnail_capture_clean && !self.layout_settling {
            if let Some(pivot) = self.spacemouse_pivot_overlay() {
                viewport_stack = viewport_stack.push(pivot);
            }
            // Per-pane input pane_grid goes ABOVE the crosshair overlay so it
            // receives mouse events (the overlay's `Hidden` cursor would otherwise
            // starve any layer beneath it). The controls bar is pushed on top of it.
            if let Some(input) = model_input_layer {
                viewport_stack = viewport_stack.push(input);
            }

            // Model-space render-mode picker, top-left. Sits ABOVE the
            // viewport mouse_area so clicks inside its bounds reach it
            // instead of the shader behind it; `opaque` stops them bubbling
            // further. Outside the chip the Fill container is transparent so
            // viewport drawing / selection is unaffected. In a paper layout
            // the active viewport gets its own picker (below) instead.
            if !is_paper && !tab.is_start {
                viewport_stack = self.push_model_viewport_bar(viewport_stack, tab);
            }

            // Active paper-space viewport overlays: a render-mode picker in
            // its top-left corner and a ViewCube hit area in its top-right,
            // both layered ABOVE the viewport mouse_area so they receive
            // clicks (the shader viewport sits below it). Positioned with
            // leading Spaces sized to the viewport's screen rectangle.
            mark("active_vp_rect");
            let active_vp_rect: Option<(codec::Handle, iced::Rectangle)> =
                if is_paper && !tab.is_start {
                    tab.scene.active_viewport.and_then(|h| {
                        let (cw, ch) = tab.scene.selection.borrow().view.vp_size;
                        tab.scene
                            .viewport_screen_rect(h, (cw, ch))
                            .map(|rect| (h, rect))
                    })
                } else {
                    None
                };
            if let Some((active_vp, rect)) = active_vp_rect {
                // Clip the outline to the visible canvas. Clamping only the origin
                // (max(0.0)) while keeping the full width/height shifted the whole
                // outline inward when the viewport ran off the top/left edge, so
                // its drawn border no longer matched the real viewport — clicks
                // that looked outside landed in (and activated) another viewport.
                let (cw, ch) = tab.scene.selection.borrow().view.vp_size;
                let x = rect.x.max(0.0);
                let y = rect.y.max(0.0);
                let vw = ((rect.x + rect.width).min(cw) - x).max(1.0);
                let vh = ((rect.y + rect.height).min(ch) - y).max(1.0);
                // Highlight the active viewport with a 2-px border so its
                // boundary is always visible over the GPU shader. The colour comes
                // from the theme: primary, or danger when the viewport is maximised (VPMAX).
                let maximized = tab.scene.maximized_viewport == Some(active_vp);
                let border_frame = container(
                    Space::new()
                        .width(iced::Length::Fixed(vw))
                        .height(iced::Length::Fixed(vh)),
                )
                .style(move |theme: &Theme| container::Style {
                    border: iced::Border {
                        color: viewport_chrome::viewport_border_color(theme, maximized),
                        width: 2.0,
                        radius: 0.0.into(),
                    },
                    ..Default::default()
                });
                let border_layer = iced::widget::pin(border_frame).position(iced::Point::new(x, y));
                viewport_stack = viewport_stack.push(border_layer);

                viewport_stack = self.push_paper_viewport_bar(viewport_stack, tab, rect, x, y);

                // Hide the ViewCube first — before the render bar — when they collide.
                if viewcube_visible {
                    viewport_stack = push_paper_viewcube(viewport_stack, tab, rect, active_vp);
                }
            }

            if viewcube_visible && !is_paper {
                viewport_stack = push_model_viewcube(viewport_stack, tab, self.viewport_menu);
            }

            if let Some(dyn_ol) = dyn_input_overlay {
                if !tab.is_start {
                    viewport_stack = viewport_stack.push(dyn_ol);
                }
            }

            if let Some(popup) = self.grip_popup.as_ref() {
                if !tab.is_start {
                    let labels: Vec<String> = popup
                        .items
                        .iter()
                        .map(|item| {
                            let (mark, raw) = item
                                .label
                                .strip_prefix("✓ ")
                                .map_or(("", item.label), |raw| ("✓ ", raw));
                            format!("{mark}{}", crate::i18n::translate(raw))
                        })
                        .collect();
                    let max_len = labels
                        .iter()
                        .map(|label| label.chars().count())
                        .max()
                        .unwrap_or(8) as f32;
                    let row_w = max_len * 7.0 + 24.0;
                    let mut col = column![].spacing(0).width(iced::Length::Fixed(row_w));
                    for (idx, label) in labels.into_iter().enumerate() {
                        let is_sel = idx == popup.selected;
                        let btn = button(text(label).size(12))
                            .on_press(Message::GripMenuPick(idx))
                            .padding([3, 10])
                            .width(Fill)
                            .style(move |theme: &Theme, status| {
                                let palette = theme.palette();
                                let pair = match (is_sel, status) {
                                    (true, _) => Some(palette.primary.strong),
                                    (_, iced::widget::button::Status::Hovered) => {
                                        Some(palette.background.strong)
                                    }
                                    _ => None,
                                };
                                iced::widget::button::Style {
                                    background: pair.map(|p| Background::Color(p.color)),
                                    border: Border {
                                        color: Color::TRANSPARENT,
                                        width: 0.0,
                                        radius: 0.0.into(),
                                    },
                                    text_color: pair
                                        .map(|p| p.text)
                                        .unwrap_or(palette.background.base.text),
                                    ..Default::default()
                                }
                            });
                        col = col.push(btn);
                    }
                    let menu_panel = container(col).padding(2).style(|theme: &Theme| {
                        let palette = theme.palette();
                        container::Style {
                            background: Some(Background::Color(palette.background.weak.color)),
                            border: Border {
                                color: palette.background.neutral.color,
                                width: 1.0,
                                radius: 3.0.into(),
                            },
                            ..Default::default()
                        }
                    });
                    // Offset the menu by 12 px so the cursor doesn't land on
                    // the first item immediately, matching the right-click
                    // context menu's "panel below the click point" feel.
                    let anchor = iced::Point::new(popup.anchor.x + 12.0, popup.anchor.y + 12.0);
                    viewport_stack =
                        viewport_stack.push(position_canvas_overlay(anchor, menu_panel.into()));
                }
            }

            // Dynamic-block visibility-state dropdown.
            if let Some(popup) = self.visibility_popup.as_ref() {
                if !tab.is_start {
                    let max_len = popup
                        .items
                        .iter()
                        .map(|s| s.chars().count())
                        .max()
                        .unwrap_or(4) as f32;
                    // +2 chars for the leading "✓ " / "  " marker column.
                    let row_w = (max_len + 2.0) * 7.0 + 24.0;
                    let mut col = column![].spacing(0).width(iced::Length::Fixed(row_w));
                    for (idx, name) in popup.items.iter().enumerate() {
                        let is_cur = popup.current == Some(idx);
                        let mark: Element<'_, Message> = if is_cur {
                            crate::ui::icons::themed_check_cell(true)
                        } else {
                            Space::new().width(11).into()
                        };
                        let btn = button(
                            row![container(mark).width(16), text(name).size(12),]
                                .spacing(2)
                                .align_y(iced::Center),
                        )
                        .on_press(Message::VisibilityPick(idx))
                        .padding([3, 10])
                        .width(Fill)
                        .style(move |theme: &Theme, status| {
                            let palette = theme.palette();
                            iced::widget::button::Style {
                                background: matches!(status, iced::widget::button::Status::Hovered)
                                    .then_some(Background::Color(palette.primary.weak.color)),
                                border: Border {
                                    color: Color::TRANSPARENT,
                                    width: 0.0,
                                    radius: 0.0.into(),
                                },
                                text_color: palette.background.base.text,
                                ..Default::default()
                            }
                        });
                        col = col.push(btn);
                    }
                    let panel =
                        container(iced::widget::scrollable(col).height(iced::Length::Shrink))
                            .height(iced::Length::Fit.max(360.0))
                            .padding(2)
                            .style(|theme: &Theme| {
                                let palette = theme.palette();
                                container::Style {
                                    background: Some(Background::Color(
                                        palette.background.weak.color,
                                    )),
                                    border: Border {
                                        color: palette.background.neutral.color,
                                        width: 1.0,
                                        radius: 3.0.into(),
                                    },
                                    ..Default::default()
                                }
                            });
                    let anchor = iced::Point::new(popup.anchor.x + 12.0, popup.anchor.y + 12.0);
                    viewport_stack =
                        viewport_stack.push(position_canvas_overlay(anchor, panel.into()));
                }
            }

            viewport_stack = self.push_side_toolbars(viewport_stack, tab, is_paper);

            // In-place block edit (REFEDIT): right-edge toolbar with Save / Discard
            // so the edit can be finished by clicking. (#136)
            if tab.refedit_session.is_some() && !tab.is_start {
                if let Some(tb) = crate::ui::side_toolbar::view(
                    &crate::modules::draw::modify::refedit::refedit_tools(),
                ) {
                    viewport_stack = viewport_stack.push(tb);
                }
            }

            // BEDIT block editor: right-edge Save Block / Discard toolbar (#261).
            if tab.active_block_edit.is_some() && !tab.is_start {
                if let Some(tb) = crate::ui::side_toolbar::view(
                    &crate::modules::draw::modify::block_edit::block_edit_tools(),
                ) {
                    viewport_stack = viewport_stack.push(tb);
                }
            }

            // Count mode: a blue frame round the drawing and the count toolbar.
            if let (Some(mode), false) = (tab.count.as_ref(), tab.is_start) {
                viewport_stack = viewport_stack.push(crate::ui::window::count_palette::border());
                viewport_stack = viewport_stack
                    .push(crate::ui::window::count_palette::toolbar(mode, &tab.scene.document));
            }

            // Reserve the overlaid command line when placing cursor-anchored panels.
            mark("chrome");
            let command_line_inset = if !self.command_line.visible {
                0.0
            } else if self.command_line.history_open {
                self.command_line.history_height.clamp(
                    crate::ui::command_line::HISTORY_HEIGHT_MIN,
                    crate::ui::command_line::history_max_height(self.win_size.1),
                ) + 72.0
            } else {
                34.0 + self.command_line.overlay_lines_height()
            };
            // Quick Properties: stay near the selection cursor, flipping around
            // it as needed to remain inside the visible drawing area.
            if self.quick_properties && !tab.is_start {
                if let Some(panel) = tab.properties.quick_view() {
                    viewport_stack = viewport_stack.push(position_canvas_overlay_near_cursor(
                        self.quick_properties_anchor,
                        command_line_inset,
                        panel,
                    ));
                }
            }

            // Shared performance panel: terminal PERF lines plus the current
            // tessellation summary. Copy / Clear mirror the command-history panel.
            if self.perf_hud {
                let s = &tab.scene;
                let perf_w = if render_bar_w.is_finite() && render_bar_w > 1.0 {
                    render_bar_w
                } else {
                    320.0
                };
                let summary = format!(
                    "tess {:.1} ms · {} wires · epoch {}",
                    s.last_tess_ms.get(),
                    s.last_tess_wires.get(),
                    s.geometry_epoch,
                );
                let trace = crate::perf::snapshot_tail_text(80);
                let trace = if trace.is_empty() {
                    t!("No samples yet").into_owned()
                } else {
                    trace
                };
                let perf_button_style = |theme: &Theme, status: button::Status| {
                    let palette = theme.palette();
                    let pair = if matches!(status, button::Status::Hovered) {
                        palette.background.strong
                    } else {
                        palette.background.weak
                    };
                    button::Style {
                        background: Some(Background::Color(pair.color)),
                        text_color: pair.text,
                        border: Border {
                            color: palette.background.neutral.color,
                            width: 1.0,
                            radius: 3.0.into(),
                        },
                        ..Default::default()
                    }
                };
                let copy_btn = button(
                    row![
                        crate::ui::icons::themed_primary(crate::ui::icons::COPY, 11.0),
                        text(t!("Copy")).size(11),
                    ]
                    .spacing(4)
                    .align_y(iced::Center),
                )
                .on_press(Message::PerfCopy)
                .style(perf_button_style)
                .padding([2, 6]);
                let clear_btn = button(
                    row![
                        crate::ui::icons::themed_danger(crate::ui::icons::TRASH, 11.0),
                        text(t!("Clear")).size(11),
                    ]
                    .spacing(4)
                    .align_y(iced::Center),
                )
                .on_press(Message::PerfClear)
                .style(perf_button_style)
                .padding([2, 6]);
                let header = row![
                    text(t!("PERF"))
                        .size(12)
                        .style(|theme: &Theme| iced::widget::text::Style {
                            color: Some(theme.palette().success.base.color),
                        }),
                    Space::new().width(iced::Length::Fill),
                    copy_btn,
                    clear_btn,
                ]
                .spacing(6)
                .align_y(iced::Center);
                let log = scrollable(text(trace).size(11))
                    .height(iced::Length::Fixed(220.0))
                    .width(iced::Length::Fill);
                let panel = container(
                    column![
                        header,
                        text(summary)
                            .size(11)
                            .style(|theme: &Theme| iced::widget::text::Style {
                                color: Some(theme.palette().success.base.color),
                            }),
                        log,
                    ]
                    .spacing(5),
                )
                .width(iced::Length::Fixed(perf_w))
                .padding(6)
                .style(|_: &Theme| container::Style {
                    background: None,
                    border: Border::default(),
                    ..Default::default()
                });
                viewport_stack = viewport_stack.push(position_canvas_overlay(
                    iced::Point::new(12.0, 40.0),
                    panel.into(),
                ));
            }

            // Selection-cycling list box: pick among overlapping objects.
            if let Some((pt, cands)) = &self.cycle_candidates {
                if !tab.is_start {
                    let items: Vec<crate::ui::popup::cycle_popup::CycleCandidate> = cands
                        .iter()
                        .filter_map(|&h| {
                            tab.scene.document.get_entity(h).map(|e| {
                                let style = crate::scene::view::render::render_style_for_viewport(
                                    &tab.scene.document,
                                    e,
                                    None,
                                );
                                crate::ui::popup::cycle_popup::CycleCandidate {
                                    handle: h,
                                    type_name: crate::entities::traits::entity_type_name(e)
                                        .to_string(),
                                    layer: e.common().layer.clone(),
                                    color: style.0,
                                }
                            })
                        })
                        .collect();
                    if !items.is_empty() {
                        viewport_stack = viewport_stack.push(
                            crate::ui::popup::cycle_popup::cycle_popup_overlay(*pt, items),
                        );
                    }
                }
            }

            // Right-click context menu. Lives inside the viewport stack so
            // the cursor position (canvas-relative) anchors the menu under
            // the cursor instead of drifting into window-relative space.
            if !tab.is_start {
                let (ctx_pos, highlighted) = {
                    let sel = tab.scene.selection.borrow();
                    (sel.menu.open_at, sel.menu.ui.highlighted)
                };
                if let Some(p) = ctx_pos {
                    let menu = self.current_context_menu();
                    viewport_stack = viewport_stack.push(viewport_context_menu_overlay(
                        p,
                        command_line_inset,
                        &menu,
                        highlighted,
                    ));
                }
            }

            // In-place MText editor: the text is drawn where the entity sits, over the
            // drawing. Its controls are the Text Editor ribbon tab's.
            if !tab.is_start {
                let canvas = tab.scene.selection.borrow().view.vp_size;
                if let Some(ed) = &self.mtext_editor {
                    // The drawing's model tile, in viewport px: the in-place text
                    // is projected with the drawing's own camera over that tile.
                    let (vw, vh) = canvas;
                    let tile = tab.scene.active_model_tile_bounds(vw, vh);
                    let camera = tab.scene.camera.borrow();
                    viewport_stack =
                        viewport_stack.push(mtext_inplace_overlay(ed, &camera, tile));
                }
                if let Some(ed) = &self.text_inline {
                    viewport_stack = viewport_stack.push(text_inline_overlay(ed, canvas));
                }
            }
        }

        if self.show_node_graph && !tab.is_start {
            let sections = self.graph_all_sections(self.active_tab);
            viewport_stack = viewport_stack.push(tab.graph.view(sections));
        }

        // Docked side panels (Properties, block palette, future palettes) live
        // in an ordered vertical stack on the left/right edge of the drawing
        // view. Auto-collapsing (pinned) panels that aren't being hovered
        // reduce to a rail sharing 1/N of the edge column's height; the
        // hovered or unpinned panel expands to the full column height on top.
        let visible_panel = |id: crate::ui::dock::PanelId| -> bool {
            if tab.is_start || self.clean_screen {
                return false;
            }
            match id {
                crate::ui::dock::PanelId::Properties => self.show_properties,
                crate::ui::dock::PanelId::BlockPalette => self.show_block_palette,
                crate::ui::dock::PanelId::ExternalReferences => self.show_external_references,
                crate::ui::dock::PanelId::Browser => self.show_browser,
                crate::ui::dock::PanelId::NodeGraph => self.show_node_graph,
                crate::ui::dock::PanelId::PointCloudManager => self.pc_manager.show,
                crate::ui::dock::PanelId::Count => self.count_palette.show,
                crate::ui::dock::PanelId::SheetSetManager => self.sheet_set.show,
                crate::ui::dock::PanelId::DesignCenter => self.show_design_center,
                crate::ui::dock::PanelId::ToolPalettes => self.show_tool_palettes,
            }
        };
        let edge_stack = |side: crate::app::config::DockSide| -> Option<Element<'_, Message>> {
            let ids: Vec<crate::ui::dock::PanelId> = match side {
                crate::app::config::DockSide::Left => self.dock.left.clone(),
                crate::app::config::DockSide::Right => self.dock.right.clone(),
            }
            .into_iter()
            .filter(|id| visible_panel(*id))
            .collect();
            if ids.is_empty() {
                return None;
            }
            Some(self.build_edge_stack(side, &ids, tab))
        };
        let left_edge = edge_stack(crate::app::config::DockSide::Left);
        let right_edge = edge_stack(crate::app::config::DockSide::Right);

        // Command-line sits as a bottom-centre overlay on top of the
        // viewport stack rather than as a separate row in the main
        // column — frees up vertical space when no command is active
        // and keeps the input close to where the cursor is drawing.
        // Autocomplete shows only when no command or grip-menu action is
        // collecting its own input. A pending Lengthen / Radius / Arc Length
        // value is numeric input, not the prefix of a new command (for example,
        // `3` must not open the 3DALIGN / 3DARRAY suggestions).
        let allow_autocomplete = tab.active_cmd.is_none() && self.grip_pending.is_none();
        // Dynamic input captures keystrokes when its fields are showing,
        // so the command-line field must release focus / its on_input.
        // The MText preview also captures keystrokes (typing edits it), so the
        // command line must likewise release its on_input there.
        let interactive_value_grip = tab.active_grip.as_ref().is_some_and(|grip| {
            matches!(
                grip.mode,
                crate::scene::pick::grip::GripEditMode::Lengthen
                    | crate::scene::pick::grip::GripEditMode::Radius
                    | crate::scene::pick::grip::GripEditMode::ArcLength
                    | crate::scene::pick::grip::GripEditMode::RectangleWidth
                    | crate::scene::pick::grip::GripEditMode::RectangleHeight
                    | crate::scene::pick::grip::GripEditMode::MoveParallel
            )
        });
        let dyn_capturing = (self.dyn_input
            && (tab.active_cmd.is_some() || tab.active_grip.is_some())
            && !tab.dyn_fields.is_empty()
            && !interactive_value_grip)
            || self.mtext_editor.as_ref().is_some_and(|e| e.show_preview)
            || self.text_inline.is_some();
        // The workspace row is: left edge stack, viewport, right edge stack.
        let mut parts: Vec<Element<'_, Message>> = Vec::new();
        if let Some(e) = left_edge {
            parts.push(e);
        }
        parts.push(
            crate::ui::wrap_bar::PosReport::new(VIEWPORT_CAPTURE_BOUNDS_ID, viewport_stack).into(),
        );
        if let Some(e) = right_edge {
            parts.push(e);
        }
        let workspace: Element<'_, Message> = row(parts).width(Fill).height(Fill).into();

        let any_dragging = self.dock_dragging.is_some();
        let any_resizing =
            self.dock_resizing.is_some() || self.xref_col_drag.is_some() || self.xref_split_drag;
        let workspace = if any_dragging {
            let id = self.dock_dragging.expect("guarded by any_dragging");
            let side = self.dock_drag_target.map(|(s, _)| s).unwrap_or(
                self.dock
                    .location(id)
                    .map(|(s, _)| s)
                    .unwrap_or(crate::app::config::DockSide::Right),
            );
            // Dropping onto an edge joins that edge's stack, whose column is as
            // wide as its widest currently-shown panel (the dragged panel
            // included). Hidden (closed) panels don't render, so they can't
            // widen the column being previewed.
            let preview_width = {
                let mut widths: Vec<f32> = match side {
                    crate::app::config::DockSide::Left => &self.dock.left,
                    crate::app::config::DockSide::Right => &self.dock.right,
                }
                .iter()
                .copied()
                .filter(|&pid| self.dock_panel_visible(pid))
                .map(|pid| self.dock.width(pid, self.win_size.0))
                .collect();
                widths.push(self.dock.width(id, self.win_size.0));
                widths.into_iter().fold(0.0, f32::max)
            };
            // Faint tint over the whole edge column so the target edge reads
            // even before the panel-sized ghost snaps to a slot.
            let edge_tint = container(Space::new())
                .width(Length::Fixed(preview_width))
                .height(Fill)
                .style(|theme: &Theme| {
                    let palette = theme.palette();
                    container::Style {
                        background: Some(Background::Color(
                            palette.primary.weak.color.scale_alpha(0.35),
                        )),
                        ..Default::default()
                    }
                });
            // The ghost is the dragged panel at its real size: its own saved
            // width and its 1/N share of the edge (N = number of panels shown
            // on the edge after the drop), with a header naming which panel is
            // being moved. Only visibly-docked panels share the column height:
            // a hidden (closed) panel keeps its stack slot but no screen space,
            // so it must not split the preview.
            let was_here = self.dock.location(id).map(|(s, _)| s) == Some(side);
            let visible = self.dock_visible_len(side);
            let final_count = if was_here {
                std::cmp::max(visible, 1)
            } else {
                visible + 1
            };
            let edge_h = tab.scene.selection.borrow().view.vp_size.1;
            let slot_h = edge_h / final_count as f32;
            let index = self.dock_drag_target.map(|(_, i)| i).unwrap_or(0);
            let slot = index.min(final_count.saturating_sub(1));
            let ghost_top = slot as f32 * slot_h;
            let ghost_header = container(text(id.title()).size(12))
                .width(Fill)
                .padding(iced::Padding {
                    top: 5.0,
                    right: 8.0,
                    bottom: 5.0,
                    left: 8.0,
                })
                .style(|theme: &Theme| {
                    let palette = theme.palette();
                    container::Style {
                        background: Some(Background::Color(palette.primary.base.color)),
                        text_color: Some(palette.primary.base.text),
                        ..Default::default()
                    }
                });
            let ghost_panel = container(column![ghost_header, Space::new()])
                .width(Length::Fixed(self.dock.width(id, self.win_size.0)))
                .height(Length::Fixed(slot_h))
                .style(|theme: &Theme| {
                    let palette = theme.palette();
                    container::Style {
                        background: Some(Background::Color(palette.background.base.color)),
                        border: Border {
                            color: palette.primary.base.color,
                            width: 2.0,
                            radius: 0.0.into(),
                        },
                        ..Default::default()
                    }
                });
            // Position the ghost at its drop slot, flush against the edge.
            let ghost = container(ghost_panel)
                .width(Fill)
                .height(Fill)
                .align_x(match side {
                    crate::app::config::DockSide::Left => iced::alignment::Horizontal::Left,
                    crate::app::config::DockSide::Right => iced::alignment::Horizontal::Right,
                })
                .align_y(iced::alignment::Vertical::Top)
                .padding(iced::Padding {
                    top: ghost_top,
                    right: 0.0,
                    bottom: 0.0,
                    left: 0.0,
                });
            // Thin line across the column at the drop slot's top boundary.
            let drop_line = container(
                container(Space::new())
                    .width(Fill)
                    .height(Length::Fixed(3.0))
                    .style(|theme: &Theme| container::Style {
                        background: Some(Background::Color(theme.palette().primary.base.color)),
                        ..Default::default()
                    }),
            )
            .width(Fill)
            .height(Fill)
            .align_y(iced::alignment::Vertical::Top)
            .padding(iced::Padding {
                top: ghost_top,
                right: 0.0,
                bottom: 0.0,
                left: 0.0,
            });
            let preview = iced::widget::stack![edge_tint, ghost, drop_line]
                .width(Length::Fixed(preview_width))
                .height(Fill);
            let preview = container(preview)
                .width(Fill)
                .height(Fill)
                .align_x(match side {
                    crate::app::config::DockSide::Left => iced::alignment::Horizontal::Left,
                    crate::app::config::DockSide::Right => iced::alignment::Horizontal::Right,
                });
            stack![workspace, preview].width(Fill).height(Fill).into()
        } else {
            workspace
        };
        let workspace: Element<'_, Message> = if any_dragging || any_resizing {
            mouse_area(workspace)
                .on_move(move |p| Message::Dock(crate::ui::dock::DockMsg::DragMove(p)))
                .on_release(Message::Dock(crate::ui::dock::DockMsg::DragRelease))
                .interaction(if any_resizing {
                    iced::mouse::Interaction::ResizingHorizontally
                } else {
                    iced::mouse::Interaction::Grabbing
                })
                .into()
        } else {
            workspace
        };
        let command_line = self.command_line.view(
            allow_autocomplete,
            dyn_capturing,
            &self.history_content,
            self.win_size.1,
            self.control.enabled,
            self.control_busy(),
            self.pending_pick_label().is_some(),
            self.show_node_graph,
        );
        let center_stack: Element<'_, Message> = if thumbnail_capture_clean || !self.command_line.visible {
            workspace
        } else if tab.is_start {
            column![
                workspace,
                iced::widget::container(command_line)
                    .width(Fill)
                    .align_x(iced::alignment::Horizontal::Center)
                    .padding(iced::Padding {
                        top: 0.0,
                        right: 0.0,
                        bottom: 2.0,
                        left: 0.0,
                    }),
            ]
            .width(Fill)
            .height(Fill)
            .into()
        } else {
            let command_line_overlay = iced::widget::container(command_line)
                .width(Fill)
                .height(Fill)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Bottom)
                .padding(iced::Padding {
                    top: 0.0,
                    right: 0.0,
                    bottom: 2.0,
                    left: 0.0,
                });
            iced::widget::stack![workspace, command_line_overlay]
                .width(Fill)
                .height(Fill)
                .into()
        };

        let center_stack: Element<'_, Message> = if self.command_history_resizing {
            mouse_area(center_stack)
                .on_move(Message::CommandHistoryResizeMove)
                .on_release(Message::CommandHistoryResizeRelease)
                .interaction(iced::mouse::Interaction::ResizingVertically)
                .into()
        } else {
            center_stack
        };

        let main_ui = container({
            // Clean-screen mode drops the ribbon for a full-canvas view; the
            // status bar stays so the mode can be toggled back off.
            let mut col = column![];
            // The title row (application button, Quick Access Toolbar, title) stays
            // up in clean-screen mode too, as AutoCAD keeps its title row.
            let active = &self.tabs[self.active_tab];
            col = col.push(
                crate::ui::titlebar::TitleRow {
                    drawing: (!active.is_start).then(|| active.tab_display_name()),
                    undo_count: active.history.undo_stack.len(),
                    redo_count: active.history.redo_stack.len(),
                    open_dropdown: &self.ribbon.open_dropdown,
                    menu_open: self.app_menu_open,
                    recent: &self.recent_files,
                }
                .view(),
            );
            if !self.clean_screen {
                col = col.push(self.ribbon.view(
                    is_paper,
                    self.tabs[self.active_tab].is_start,
                    self.show_block_palette,
                ));
            }
            // Split the `chrome` bucket so live `view-detail` traces show
            // ribbon vs status-bar construction separately (both gated on
            // PERF; zero cost otherwise).
            mark("ribbon");
            if self.show_file_tabs {
                col = col.push(doc_tab_bar(
                    &self.tabs,
                    self.active_tab,
                    self.hovered_doc_tab,
                ));
            }
            col.push(center_stack)
                .push({
                    let is_model = tab.scene.current_layout == "Model";
                    let scale_pill_enabled = is_model
                        || tab.scene.active_viewport.is_some()
                        || tab.scene.has_selected_viewport();
                    // The cursor is tracked in local render space; re-add the
                    // model-space world offset so the readout shows true
                    // drawing coordinates (paper space carries no offset), then
                    // report it in the active UCS — the readout follows the
                    // user's coordinate system, not raw WCS (no-op without UCS).
                    let to_readout = |p: glam::DVec3| {
                        // The readout follows the active pane's UCS — model space
                        // or inside a floating viewport (no-op without a UCS).
                        if tab.editing_model_space() {
                            tab.ucs_xform().to_ucs(p)
                        } else {
                            p
                        }
                    };
                    let cursor_coord = to_readout(tab.last_cursor_world);
                    // The last picked point (same UCS as the cursor) drives the
                    // static ($COORDS 0) and polar ($COORDS 2) readouts.
                    let last_coord = self.last_point.map(to_readout);
                    let coords_mode = tab.scene.document.header.coords_mode;
                    let picking = tab.active_cmd.is_some();
                    // Cached Arcs are moved (refcount bump only), never deep-cloned:
                    // `StatusBar::view` / `StatusMenuData` take ownership of the
                    // `Arc`s and borrow them internally. `current_layout` is the
                    // one true borrow — it anchors to `tab`, which outlives the
                    // call — because a call-site slice over an `Arc` temporary
                    // cannot outlive this block (E0515).
                    let layout_names = tab.scene.cached_layout_names();
                    let scale_list = tab.scene.cached_scale_picker_list();
                    let selection_types = tab.scene.entity_type_names_in_layout();
                    let current_scale_name = tab.scene.displayed_annotation_scale_name();
                    let block_tabs: Vec<String> = tab
                        .block_edits
                        .iter()
                        .map(|session| session.block_name.clone())
                        .collect();
                    let active_block = tab
                        .active_block_edit_session()
                        .map(|session| session.block_name.clone());
                    // The coordinate readout formats through the same helper
                    // the properties panel uses, so it has to see the drawing's
                    // linear-unit settings. Properties happens to set this on
                    // every refresh; the status bar redraws on its own schedule
                    // and cannot rely on that having happened.
                    crate::entities::common::set_unit_context(
                        crate::entities::common::UnitContext::from_header(
                            &tab.scene.document.header,
                        ),
                    );
                    let status_menu_data = crate::ui::statusbar::StatusMenuData {
                        layout_names: Arc::clone(&layout_names),
                        polar_custom_input: &self.polar_custom_input,
                        scale_is_model: is_model,
                        current_scale_name,
                        scale_list,
                        has_selection: !tab.scene.selected.is_empty(),
                        selection_types,
                        selection_filter: &tab.scene.selection_filter,
                        tooltip_hidden: self.status_menu_tooltip_hidden,
                    };
                    self.status_bar.view(
                        &self.snapper,
                        self.ortho_mode,
                        self.polar_mode,
                        self.polar_increment_deg,
                        self.dyn_input,
                        self.snapper.otrack_enabled,
                        self.show_grid,
                        self.isometric_drafting,
                        self.iso_plane,
                        layout_names,
                        block_tabs,
                        &tab.scene.current_layout,
                        active_block,
                        tab.is_start,
                        self.layout_rename_state.as_ref(),
                        &tab.layout_selection,
                        tab.scene.first_viewport_scale(),
                        tab.scene.viewport_count(),
                        tab.scene.active_viewport.is_some(),
                        tab.scene.maximized_viewport.is_some(),
                        self.show_layout_tabs,
                        tab.scene.annotation_scale,
                        scale_pill_enabled,
                        tab.scene.annotation_all_visible(),
                        self.annotation_auto_scale > 0,
                        tab.scene.viewport_annotation_scale_synced(),
                        tab.scene.document.header.lineweight_display,
                        cursor_coord,
                        coords_mode,
                        last_coord,
                        picking,
                        self.clean_screen,
                        tab.scene.document.header.linear_unit_format,
                        tab.scene.is_isolation_active(),
                        tab.scene.transparency_display,
                        self.quick_properties,
                        tab.scene.selection_filter_active(),
                        self.selection_cycling,
                        &self.statusbar_config,
                        status_menu_data,
                        tab.scene
                            .parametric_constraint_set(tab.current_parametric_scope())
                            .and_then(|s| s.dof),
                        // Only true conflicts count here; a redundant constraint
                        // is shown on its glyph and does not disagree with the rest.
                        tab.scene
                            .parametric_constraint_set(tab.current_parametric_scope())
                            .map(|s| {
                                s.conflicts
                                    .iter()
                                    .filter(|(_, kind)| {
                                        *kind == kernel_constraints::diagnosis::RedundancyKind::Conflicting
                                    })
                                    .count()
                            })
                            .unwrap_or(0),
                        &self.gpu_status,
                        (self.spacemouse.visible()
                            || self.spacemouse_preferences.mode
                                != crate::input::spacemouse::NavigationMode::Auto)
                            .then(|| {
                                crate::ui::statusbar::spacemouse::view(
                                    self.spacemouse_preferences,
                                    self.spacemouse.status(),
                                    self.spacemouse_paused,
                                    self.spacemouse_label(),
                                    self.spacemouse_sheet(),
                                )
                            }),
                    )
                })
                .width(Fill)
                .height(Fill)
        })
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.base.color)),
            ..Default::default()
        })
        .width(Fill)
        .height(Fill);
        mark("statusbar");

        // History labels are built only when their dropdown is actually open;
        // otherwise an empty slice short-circuits the overlay gate
        // (`dropdown_overlay` returns `None` for empty labels anyway).
        let open_dropdown = self.ribbon.open_dropdown.as_deref();
        let undo_labels: Vec<String> =
            if open_dropdown == Some(crate::ui::ribbon::UNDO_HISTORY_ID) {
                history_dropdown_labels(&self.tabs[self.active_tab].history.undo_stack)
            } else {
                Vec::new()
            };
        let redo_labels: Vec<String> =
            if open_dropdown == Some(crate::ui::ribbon::REDO_HISTORY_ID) {
                history_dropdown_labels(&self.tabs[self.active_tab].history.redo_stack)
            } else {
                Vec::new()
            };
        let gallery_open = open_dropdown == Some(crate::modules::insert::insert_block::GALLERY_ID)
            && !self.tabs[self.active_tab].is_start;
        let dropdown_layer: Element<'_, Message> = if gallery_open {
            self.ribbon.place_dropdown(
                crate::modules::insert::insert_block::GALLERY_ID,
                crate::ui::window::block_palette::gallery(&self.block_palette),
                crate::ui::window::block_palette::GALLERY_W,
                self.win_size.0,
            )
        } else {
            self
            .ribbon
            .dropdown_overlay(
                &undo_labels,
                &redo_labels,
                self.win_size,
                self.tabs[self.active_tab].is_start,
                &self.recent_colors,
            )
            .unwrap_or_else(|| iced::widget::Space::new().width(0).height(0).into())
        };

        let snap_override_layer: Element<'_, Message> = if let Some(pos) = self.snap_override_popup
        {
            overlay::snap_override_overlay(pos)
        } else {
            iced::widget::Space::new().width(0).height(0).into()
        };

        let qselect_layer: Element<'_, Message> = if let Some(state) = &self.qselect {
            qselect_overlay(
                state,
                &state.available_types,
                &state.available_properties,
                state.candidate_count,
                self.modal_offset,
                self.modal_resize,
            )
        } else {
            iced::widget::Space::new().width(0).height(0).into()
        };

        let open_progress_layer: Element<'_, Message> = if let Some(p) = self
            .opening
            .as_ref()
            .filter(|progress| progress.recovery_error.is_none())
        {
            crate::ui::window::open_progress::view(p, iced::time::Instant::now())
        } else {
            iced::widget::Space::new().width(0).height(0).into()
        };

        let composed = stack![
            main_ui,
            dropdown_layer,
            qselect_layer,
            snap_override_layer,
            open_progress_layer,
        ];

        // If the Plot Style editor was launched from PLOT, keep the Plot dialog
        // rendered underneath as its blocked parent.
        let modal_underlay: Element<'_, Message> = if self.active_modal
            == Some(super::ModalKind::Plotstyle)
        {
            if let Some((plot_offset, plot_resize)) = self.plotstyle_parent_plot_geometry.as_ref() {
                let plot_content = self.plot_modal_content(*plot_resize);

                crate::ui::modal::modal(
                    composed,
                    crate::tr!("modal", "plot"),
                    plot_content,
                    Message::CloseModal,
                    *plot_offset,
                    crate::ui::modal::ModalOptions::STANDARD,
                )
            } else {
                composed.into()
            }
        } else {
            composed.into()
        };

        // ── In-canvas modal dialogs (Plan B) ───────────────────────────────
        // Former pop-up windows render as overlays here, so they work on both
        // the native (single main window) and web builds.
        let base: Element<'_, Message> = match self.modal_content() {
            Some(content) => {
                let modal_options = if cfg!(target_arch = "wasm32")
                    && matches!(self.active_modal, Some(super::ModalKind::PluginManager))
                {
                    crate::ui::modal::ModalOptions::NOTICE
                } else {
                    crate::ui::modal::ModalOptions::STANDARD
                };
                crate::ui::modal::modal(
                    modal_underlay,
                    self.modal_title(),
                    content,
                    Message::CloseModal,
                    self.modal_offset,
                    modal_options,
                )
            }
            None => modal_underlay,
        };
        // Shared CAD colour picker. Indexed ACI colours use OpenCADStudio's own
        // dialog; True Color keeps the existing iced_aw gradient picker.
        // Which part of the widget tree the frame went into. Reported as a
        // breakdown rather than one number, because a first switch to a paper
        // layout spends seconds here and `view` alone cannot say where.
        if let Some(t0) = view_t0 {
            mark("end");
            let total = t0.elapsed().as_secs_f64() * 1000.0;
            if total >= 1.0 {
                let marks = view_marks.borrow();
                // A mark opens a section; the following mark closes it, so a
                // section's cost is the gap to its successor. The first mark
                // is preceded by the preamble, reported as `head`.
                let mut detail = String::new();
                if let Some((_, first)) = marks.first() {
                    let _ =
                        std::fmt::Write::write_fmt(&mut detail, format_args!(" head={first:.1}"));
                }
                for pair in marks.windows(2) {
                    let _ = std::fmt::Write::write_fmt(
                        &mut detail,
                        format_args!(" {}={:.1}", pair[0].0, pair[1].1 - pair[0].1),
                    );
                }
                crate::perf_record!("[perf] view-detail total={total:.1}ms{detail}");
            }
        }

        if let Some((_, current)) = self.color_pick_target.as_ref() {
            match self.color_picker_tab {
                super::ColorPickerTab::Index => {
                    let content =
                        crate::ui::color_select::index_color_page(*current, &self.recent_colors);

                    crate::ui::modal::modal(
                        base,
                        t!("Select Color"),
                        content,
                        Message::CloseColorPicker,
                        self.modal_offset,
                        crate::ui::modal::ModalOptions::NOTICE,
                    )
                }

                super::ColorPickerTab::TrueColor => {
                    let initial = crate::ui::properties::acad_color_display(*current).0;
                    let modal_base = crate::ui::modal::backdrop(base, Message::CloseColorPicker);

                    iced_aw::ColorPicker::new(
                        true,
                        initial,
                        modal_base,
                        // Cancel inside True Color returns to the indexed page instead
                        // of closing the whole CAD colour picker.
                        Message::ColorPickerTabChanged(super::ColorPickerTab::Index),
                        |color| {
                            Message::ColorWindowPick(crate::ui::color_select::iced_to_acad_color(
                                color,
                            ))
                        },
                    )
                    .into()
                }
            }
        } else {
            base
        }
    }

    /// Measured outer pixel bounds for whichever shared modal is visible, used
    /// to keep its frame on-screen while dragging.
    pub(crate) fn modal_outer_size(&self) -> Option<(f32, f32)> {
        let size = self.modal_content_size?;
        // Frame padding is 10 px per side; title + body spacing is 30 px.
        Some((size.width + 20.0, size.height + 50.0))
    }
}

impl OpenCADStudio {
    pub fn subscription(&self) -> Subscription<Message> {
        use iced::event;
        // Only request per-frame ticks while something on screen is animating
        // (currently just the open-progress indicator). Without this gate the
        // app burned 2-3% CPU continuously redrawing an unchanged view.
        // See #18.
        let needs_frames = self
            .opening
            .as_ref()
            .is_some_and(|progress| progress.recovery_error.is_none());
        let frames = if needs_frames {
            window::frames().map(Message::Tick)
        } else {
            Subscription::none()
        };
        // While the command-line overlay is still displaying any
        // recently-pushed history entry that is expiring, re-render every frame so the
        // entry disappears at the moment its visible window expires.
        // The subscription auto-stops once no entry is expiring.
        let history_tick = if self.command_line.has_expiring_history() {
            window::frames().map(Message::Tick)
        } else {
            Subscription::none()
        };
        // While the cursor sits over a grip, request animation frames
        // so the multi-functional popup opens even when the user keeps
        // the mouse perfectly still — `ViewportMove` alone would never
        // fire again. Auto-stops once the hover clears or the popup is
        // already open.
        // Resume scene construction after the notice redraw.
        let layout_settle = if self.layout_settling {
            window::frames().map(|_| Message::LayoutSettled)
        } else {
            Subscription::none()
        };
        let grip_dwell = if self.grip_hover.is_some() && self.grip_popup.is_none() {
            window::frames().map(|_| Message::GripDwellTick)
        } else {
            Subscription::none()
        };
        // While a rollover pick is queued, drive ticks so it fires the
        // moment the cursor has been still for the dwell window — without
        // this `ViewportMove` alone never re-fires once the user stops.
        let hover_dwell = if self.hover_dwell.is_some() {
            window::frames().map(|_| Message::HoverDwellTick)
        } else {
            Subscription::none()
        };
        // Interaction LOD: while the view is (or just was) navigating, keep
        // requesting frames a little past the settle point. Panning itself is
        // driven by input events, but once the cursor stops no event would fire
        // the one full-quality frame that re-renders hatches — this tick does,
        // then the scene-render cache holds it and the subscription auto-stops.
        // Underlay rasters follow the zoom once it settles; tick until then.
        let nav_settle = if self.tabs[self.active_tab].scene.is_settling()
            || self.tabs[self.active_tab].scene.underlay_resolution_stale()
        {
            window::frames().map(Message::Tick)
        } else {
            Subscription::none()
        };
        // Graphics verdict: a device appears inside the first frame and a
        // dropped scene shows up as draws without one, but neither arrives
        // as a message. Tick until the verdict is in — one frame on a
        // working GPU, three on none — then stop. The Start page draws no
        // viewport, so there is nothing to learn there.
        let gpu_probe = if matches!(self.gpu_status, crate::scene::pipeline::GpuStatus::Unknown)
            && !self.tabs[self.active_tab].is_start
        {
            window::frames().map(Message::Tick)
        } else {
            Subscription::none()
        };
        let thumbnail_capture = if self.thumbnail_capture_clean {
            window::frames().map(|_| Message::ThumbnailCaptureFrame)
        } else {
            Subscription::none()
        };
        // Blink the MText preview caret while the editor is open.
        let caret_blink = if self.mtext_editor.is_some() {
            iced::time::every(std::time::Duration::from_millis(530))
                .map(|_| Message::MTextCaretBlink)
        } else {
            Subscription::none()
        };
        // Web: poll for per-script fonts that a drawing's text needs but hasn't
        // fetched yet. Cheap — `PollWebFonts` is a no-op when nothing is
        // pending. Native has system fonts, so no polling. (#141)
        #[cfg(target_arch = "wasm32")]
        let web_fonts =
            iced::time::every(std::time::Duration::from_millis(300)).map(|_| Message::PollWebFonts);
        #[cfg(not(target_arch = "wasm32"))]
        let web_fonts = Subscription::none();
        // Periodic autosave to a `.sv$` recovery file (native only). SAVETIME is
        // the interval in minutes; 0 disables it.
        #[cfg(not(target_arch = "wasm32"))]
        let autosave = if self.savetime_min > 0 {
            iced::time::every(std::time::Duration::from_secs(
                self.savetime_min as u64 * 60,
            ))
            .map(|_| Message::AutoSave)
        } else {
            Subscription::none()
        };
        #[cfg(target_arch = "wasm32")]
        let autosave = Subscription::none();
        // Drawings handed over by a second launch (single instance). Inert in a
        // process that lost the port election, so it costs nothing there.
        #[cfg(not(target_arch = "wasm32"))]
        let single_instance = crate::io::single_instance::subscribe().map(Message::OpenExternal);
        #[cfg(target_arch = "wasm32")]
        let single_instance = Subscription::none();
        // Drain plugin-to-host requests on a timer when any plugin is loaded.
        // This lets long-lived plugin sessions (e.g. the Python REPL) mutate the
        // host document without requiring a user-generated message.
        #[cfg(not(target_arch = "wasm32"))]
        let plugin_drain = if crate::plugin::external::with_manager(|mgr| !mgr.ids().is_empty()) {
            iced::time::every(std::time::Duration::from_millis(100))
                .map(|_| Message::DrainPluginRequests)
        } else {
            Subscription::none()
        };
        #[cfg(target_arch = "wasm32")]
        let plugin_drain = Subscription::none();
        // While a sheet set is open: it reloads when its .dst changes on disk,
        // and its sheets' .dwl lock files follow the open tabs.
        #[cfg(not(target_arch = "wasm32"))]
        let sheet_set_poll = if self.sheet_set.sets.is_empty() {
            Subscription::none()
        } else {
            iced::time::every(std::time::Duration::from_secs(1))
                .map(|_| Message::SheetSet(crate::ui::window::sheet_set::SheetSetMsg::Poll))
        };
        #[cfg(target_arch = "wasm32")]
        let sheet_set_poll = Subscription::none();
        let hatch_pattern_keys = if self.tabs[self.active_tab]
            .properties
            .hatch_pattern_picker_open
        {
            event::listen_with(hatch_pattern_key_event)
        } else {
            Subscription::none()
        };
        // While a shortcut-editor Key cell is armed for capture, a dedicated
        // listener records the pressed combination and swallows every other
        // key so captured shortcuts do not run in the drawing.
        let keyboard_events = if self.shortcut_capture_row.is_some() {
            event::listen_with(shortcut_capture_key_event)
        } else {
            event::listen_with(main_event_message)
        };
        #[cfg(not(target_arch = "wasm32"))]
        let control = iced::Subscription::batch([
            super::control::subscribe().map(Message::ControlRequest),
            // Loopback REST channel when launched with files + --http.
            super::control::http_bridge::subscribe().map(Message::ControlRequest),
        ]);
        #[cfg(target_arch = "wasm32")]
        let control = iced::time::every(std::time::Duration::from_millis(50))
            .map(|_| Message::PollWebControl);
        iced::Subscription::batch([
            if self.spacemouse.moving() && self.spacemouse_focused && !self.spacemouse_paused {
                window::frames().map(Message::SpaceMouseFrame)
            } else {
                Subscription::none()
            },
            self.spacemouse.subscription().map(|_| Message::SpaceMouseWake),
            crate::input::trackpad::subscription().map(Message::TrackpadPinch),
            event::listen_with(|event, _, id| match event {
                iced::Event::Window(window::Event::Focused) => {
                    Some(Message::SpaceMouseFocus(id, true))
                }
                iced::Event::Window(window::Event::Unfocused) => {
                    Some(Message::SpaceMouseFocus(id, false))
                }
                _ => None,
            }),
            control,
            frames,
            history_tick,
            layout_settle,
            grip_dwell,
            hover_dwell,
            nav_settle,
            gpu_probe,
            thumbnail_capture,
            caret_blink,
            web_fonts,
            autosave,
            plugin_drain,
            sheet_set_poll,
            single_instance,
            hatch_pattern_keys,
            keyboard_events,
        ])
    }

    pub(super) fn focus_cmd_input(&self) -> Task<Message> {
        if self.command_line.visible {
            iced::widget::operation::focus(iced::widget::Id::new(crate::ui::command_line::CMD_INPUT_ID))
        } else {
            Task::none()
        }
    }

    pub(super) fn unfocus_widgets(&self) -> Task<Message> {
        iced::advanced::widget::operate(iced::advanced::widget::operation::focusable::unfocus())
    }

    /// Build one edge: a narrow tab strip at the very edge plus the expanded
    /// panels sliding out beside it. Auto-collapsing (pinned) panels are always
    /// visible as equal-height 1/N tabs in the strip (via `Fill` distribution);
    /// hovering a tab raises its panel to full column height beside the strip,
    /// so switching between stacked panels is a direct tab-to-tab hover with no
    /// width-jumping collapse dance. Unpinned panels are always expanded. The
    /// whole edge is one hover region: leaving it collapses any auto-collapsing
    /// panel, but moving between the tabs and the expanded panel does not.
    fn build_edge_stack<'a>(
        &'a self,
        side: crate::app::config::DockSide,
        ids: &[crate::ui::dock::PanelId],
        tab: &'a DocumentTab,
    ) -> Element<'a, Message> {
        let pinned: Vec<crate::ui::dock::PanelId> = ids
            .iter()
            .copied()
            .filter(|id| self.dock.auto_collapse(*id))
            .collect();
        // Expanded = unpinned panels (always open) in stack order, then the
        // hovered auto-collapsing one last so it floats on top.
        let mut expanded: Vec<crate::ui::dock::PanelId> = ids
            .iter()
            .copied()
            .filter(|id| !self.dock.auto_collapse(*id))
            .collect();
        if let Some(id) = self.dock_expanded {
            if ids.contains(&id) && self.dock.auto_collapse(id) {
                expanded.push(id);
            }
        }
        // Each expanded panel renders at its own saved width; the column is as
        // wide as the widest one currently showing.
        let col_w = expanded
            .iter()
            .map(|id| self.dock.width(*id, self.win_size.0))
            .fold(0.0, f32::max);

        let tab_strip = (!pinned.is_empty()).then(|| {
            let tabs: Vec<Element<'_, Message>> = pinned
                .iter()
                .map(|id| {
                    self.rail_slice(
                        *id,
                        side,
                        self.dock_expanded == Some(*id),
                        self.dock_dragging == Some(*id),
                    )
                })
                .collect();
            column(tabs).width(DOCK_RAIL_W).height(Fill).into()
        });
        let expanded_stack = (!expanded.is_empty()).then(|| {
            // Multiple simultaneously-expanded panels (e.g. two unpinned panels
            // on the same edge) stack one below the other, each taking 1/N of
            // the column height via equal `Fill` shares — never overlapping.
            let layers: Vec<Element<'_, Message>> = expanded
                .iter()
                .map(|id| self.expanded_panel(*id, side, col_w, tab))
                .collect();
            column(layers).height(Fill).into()
        });

        let mut children: Vec<Element<'_, Message>> = Vec::new();
        match side {
            crate::app::config::DockSide::Left => {
                if let Some(t) = tab_strip {
                    children.push(t);
                }
                if let Some(e) = expanded_stack {
                    children.push(e);
                }
            }
            crate::app::config::DockSide::Right => {
                if let Some(e) = expanded_stack {
                    children.push(e);
                }
                if let Some(t) = tab_strip {
                    children.push(t);
                }
            }
        }
        mouse_area(row(children).height(Fill))
            .on_exit(Message::Dock(crate::ui::dock::DockMsg::HoverExit))
            .into()
    }

    /// One narrow tab in the edge strip. Equal `Fill` heights across the tabs
    /// give each 1/N of the strip; hovering or clicking it raises its panel.
    fn rail_slice(
        &self,
        id: crate::ui::dock::PanelId,
        side: crate::app::config::DockSide,
        is_active: bool,
        is_dragging: bool,
    ) -> Element<'_, Message> {
        let label = canvas(VBarLabel {
            text: id.title().to_string(),
            clockwise: side == crate::app::config::DockSide::Left,
        })
        .width(Fill)
        .height(Fill);
        let bg = move |theme: &Theme| {
            let palette = theme.palette();
            if is_active {
                palette.primary.weak.color
            } else if is_dragging {
                palette.primary.weak.color.scale_alpha(0.55)
            } else {
                palette.background.base.color
            }
        };
        let tab = container(label)
            .width(Length::Fixed(DOCK_RAIL_W))
            .height(Fill)
            .style(move |theme: &Theme| container::Style {
                background: Some(Background::Color(bg(theme))),
                border: Border {
                    color: if is_active {
                        theme.palette().primary.base.color
                    } else {
                        theme.palette().background.neutral.color
                    },
                    width: 1.0,
                    radius: 0.0.into(),
                },
                ..Default::default()
            });
        mouse_area(tab)
            .interaction(iced::mouse::Interaction::Pointer)
            .on_press(Message::Dock(crate::ui::dock::DockMsg::DockGrab(id)))
            .on_enter(Message::Dock(crate::ui::dock::DockMsg::Hover(id)))
            .into()
    }

    /// A panel expanded to the full edge column: the panel body plus a
    /// grabbable divider against the viewport. Hovering is handled by the
    /// enclosing edge region (see `build_edge_stack`), so the body stays fully
    /// interactive without fighting the region's hover tracking.
    fn expanded_panel<'a>(
        &'a self,
        id: crate::ui::dock::PanelId,
        side: crate::app::config::DockSide,
        width: f32,
        tab: &'a DocumentTab,
    ) -> Element<'a, Message> {
        let auto_collapse = self.dock.auto_collapse(id);
        let panel: Element<'_, Message> = match id {
            crate::ui::dock::PanelId::Properties => tab.properties.view(width, auto_collapse),
            crate::ui::dock::PanelId::BlockPalette => {
                crate::ui::window::block_palette::view(&self.block_palette, width, auto_collapse)
            }
            crate::ui::dock::PanelId::ExternalReferences => self.xref_manager.view(
                width,
                auto_collapse,
                tab.xref_missing,
                &tab.scene.document,
            ),
            crate::ui::dock::PanelId::Browser => crate::ui::window::browser::view(
                &tab.scene.document,
                tab.sketch_session.as_ref().map(|session| session.name.as_str()),
                width,
                auto_collapse,
            ),
            crate::ui::dock::PanelId::NodeGraph => tab.graph.panel(width, auto_collapse),
            crate::ui::dock::PanelId::Count => crate::ui::window::count_palette::view(
                &self.count_palette,
                tab.count.as_ref(),
                &tab.scene.document,
                tab.id,
                tab.scene.geometry_epoch,
                width,
                auto_collapse,
            ),
            crate::ui::dock::PanelId::PointCloudManager => crate::ui::window::pc_manager::view(
                &self.pc_manager,
                &tab.scene.document,
                &tab.scene.selected_handles_in_order(),
                width,
                auto_collapse,
            ),
            crate::ui::dock::PanelId::SheetSetManager => {
                crate::ui::window::sheet_set::view(&self.sheet_set, width, auto_collapse)
            }
            crate::ui::dock::PanelId::DesignCenter => {
                crate::ui::window::design_center::view(&self.design_center, width, auto_collapse)
            }
            crate::ui::dock::PanelId::ToolPalettes => {
                crate::ui::window::tool_palettes::view(&self.tool_palettes, width, auto_collapse)
            }
        };
        let divider = dock_divider(id);
        match side {
            crate::app::config::DockSide::Left => row![panel, divider].height(Fill).into(),
            crate::app::config::DockSide::Right => row![divider, panel].height(Fill).into(),
        }
    }
}

// ── Layout context-menu overlay ────────────────────────────────────────────

// ── Canvas-relative overlay positioning ────────────────────────────────────

/// Transparent input layer for one Model pane: a `mouse_area` filling the pane
/// that emits pane-tagged viewport events (`idx` = the pane's tile index). The
/// handlers offset the pane-local point to canvas coords and focus the pane.
fn pane_mouse_area<'a>(idx: usize) -> Element<'a, Message> {
    mouse_area(container(Space::new().width(Fill).height(Fill)))
        .on_move(move |p| Message::PaneMove(idx, p))
        .on_press(Message::PanePress(idx))
        .on_release(Message::PaneRelease(idx))
        .on_right_press(Message::PaneRightPress(idx))
        .on_right_release(Message::PaneRightRelease(idx))
        .on_middle_press(Message::PaneMiddlePress(idx))
        .on_middle_release(Message::PaneMiddleRelease(idx))
        .on_scroll(move |d| Message::PaneScroll(idx, d))
        .on_exit(Message::ViewportExit)
        .into()
}

/// Canvas that draws a label rotated 90° (for a collapsed panel's bar).
struct VBarLabel {
    text: String,
    clockwise: bool,
}

impl canvas::Program<Message> for VBarLabel {
    type State = ();

    fn draw(
        &self,
        _state: &(),
        renderer: &iced::Renderer,
        theme: &Theme,
        bounds: iced::Rectangle,
        _cursor: iced::advanced::mouse::Cursor,
    ) -> Vec<canvas::Geometry> {
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        frame.with_save(|frame| {
            frame.translate(iced::Vector::new(bounds.width / 2.0, bounds.height / 2.0));
            frame.rotate(iced::Radians(if self.clockwise {
                std::f32::consts::FRAC_PI_2
            } else {
                -std::f32::consts::FRAC_PI_2
            }));
            frame.fill_text(canvas::Text {
                content: self.text.clone(),
                position: iced::Point::ORIGIN,
                color: theme.palette().background.base.text.scale_alpha(0.72),
                size: iced::Pixels(13.0),
                align_x: iced::advanced::text::Alignment::Center,
                align_y: iced::alignment::Vertical::Center,
                shaping: iced::advanced::text::Shaping::Advanced,
                ..Default::default()
            });
        });
        vec![frame.into_geometry()]
    }
}

/// Width of a collapsed (auto-collapsing) panel's tab in the edge strip.
const DOCK_RAIL_W: f32 = 28.0;

/// Grabbable separator for a docked panel managed by the general dock. Same
/// visual as the previous per-panel divider but emits generic dock messages.
fn dock_divider(id: crate::ui::dock::PanelId) -> Element<'static, Message> {
    let line = container(Space::new())
        .width(Length::Fixed(5.0))
        .height(Fill)
        .style(|theme: &Theme| container::Style {
            background: Some(Background::Color(theme.palette().background.neutral.color)),
            ..Default::default()
        });
    let grab = Message::Dock(crate::ui::dock::DockMsg::ResizeGrab(id));
    let reset = Message::Dock(crate::ui::dock::DockMsg::WidthReset(id));
    mouse_area(line)
        .on_press(grab)
        .on_double_click(reset)
        .interaction(iced::mouse::Interaction::ResizingHorizontally)
        .into()
}

/// Unit direction `angle` radians from `reference`, turned about `normal`: where
/// a typed polar angle points in the drawing plane.
fn typed_angle_direction(
    reference: glam::DVec3,
    normal: glam::DVec3,
    angle: f64,
) -> glam::DVec3 {
    reference * angle.cos() + normal.cross(reference) * angle.sin()
}

/// `v` flattened into the plane with unit `normal`, as a unit vector. `None`
/// when `v` lies along the normal.
fn in_plane_unit(v: glam::DVec3, normal: glam::DVec3) -> Option<glam::DVec3> {
    (v - normal * v.dot(normal)).try_normalize()
}

/// The frame a rectangle's Width and Height boxes measure in: its first corner,
/// the unit width axis towards `reference`, and the height axis a quarter turn
/// from it about `normal`.
fn reference_rectangle_frame(
    anchor: glam::DVec3,
    reference: glam::DVec3,
    normal: glam::DVec3,
) -> Option<(glam::DVec3, glam::DVec3, glam::DVec3)> {
    let width_axis = in_plane_unit(reference - anchor, normal)?;
    Some((anchor, width_axis, normal.cross(width_axis)))
}

/// A unitless live value (a count, factor or scale) shown to the drawing's
/// linear precision (LUPREC), not a fixed number of places.
fn plain_value_text(value: f64, luprec: i16) -> String {
    let places = luprec.clamp(0, 15) as usize;
    format!("{value:.places$}")
}

impl OpenCADStudio {
    /// Screen point the polar angle arc runs to while the angle box holds a
    /// typed angle: that angle turned from the guide's reference direction, at
    /// the live cursor's distance from the anchor. `None` when the guide is not
    /// polar, no angle is typed, or the typed value cannot be used.
    fn typed_angle_arc_point(
        &self,
        tab: &DocumentTab,
        anchor: glam::DVec3,
        cursor: glam::DVec3,
    ) -> Option<iced::Point> {
        if tab.dyn_guide != crate::command::DynGuide::Polar {
            return None;
        }
        let index = tab
            .dyn_fields
            .iter()
            .position(|field| field.component == DynComponent::Angle && field.locked())?;
        let angle = match tab.active_cmd.as_ref() {
            // A typed-text step (ARC's angle) reads the typed string exactly
            // as the command will: a typed angle is explicit, never signed
            // from the cursor side.
            Some(command) if command.dyn_commit_as_text() => {
                let raw = tab.dyn_fields[index].buffer.as_deref()?;
                crate::app::expr_eval::typed_angle_value(raw)?
            }
            _ => self.validated_dyn_values().ok()?.get(index).copied().flatten()?,
        };
        let plane = if tab.editing_model_space() {
            tab.ucs_xform().working_plane()
        } else {
            crate::command::WorkingPlane::default()
        };
        let normal = plane.z;
        let reference = match tab.dyn_ref {
            Some(reference) => in_plane_unit(reference - anchor, normal)?,
            None => plane.x,
        };
        let offset = cursor - anchor;
        let reach = (offset - normal * offset.dot(normal)).length();
        if reach <= 1.0e-9 {
            return None;
        }
        let world = anchor + typed_angle_direction(reference, normal, angle) * reach;
        let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
        let (camera, bounds) = tab.scene.viewport_edit_frame((vw, vh)).unwrap_or_else(|| {
            (
                tab.scene.camera.borrow().clone(),
                tab.scene.active_model_tile_bounds(vw, vh),
            )
        });
        camera.project(world, bounds).and_then(|point| {
            (point.x.is_finite() && point.y.is_finite())
                .then(|| iced::Point::new(bounds.x + point.x, bounds.y + point.y))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typed_polar_angle_turns_from_the_reference_about_the_normal() {
        let z = glam::DVec3::Z;
        let half_pi = std::f64::consts::FRAC_PI_2;
        let up = typed_angle_direction(glam::DVec3::X, z, half_pi);
        assert!((up - glam::DVec3::Y).length() < 1e-12, "{up:?}");
        let down = typed_angle_direction(glam::DVec3::X, z, -half_pi);
        assert!((down + glam::DVec3::Y).length() < 1e-12, "{down:?}");
        // Counter-clockwise from +Y is -X.
        let left = typed_angle_direction(glam::DVec3::Y, z, half_pi);
        assert!((left + glam::DVec3::X).length() < 1e-12, "{left:?}");
    }

    #[test]
    fn rotated_rectangle_boxes_read_width_and_height_in_its_own_frame() {
        // A rectangle turned 30°: its 8×4 corner measured in its frame gives 8 and 4,
        // not the world X/Y offsets the unrotated boxes would show.
        let (s, c) = 30f64.to_radians().sin_cos();
        let anchor = glam::DVec3::new(2.0, 1.0, 0.0);
        let reference = anchor + glam::DVec3::new(c, s, 0.0);
        let (origin, width_axis, height_axis) =
            reference_rectangle_frame(anchor, reference, glam::DVec3::Z).expect("frame");
        let corner = anchor + glam::DVec3::new(c, s, 0.0) * 8.0 + glam::DVec3::new(-s, c, 0.0) * 4.0;
        let delta = corner - origin;
        assert!((delta.dot(width_axis) - 8.0).abs() < 1e-9);
        assert!((delta.dot(height_axis) - 4.0).abs() < 1e-9);
    }

    #[test]
    fn scalar_values_follow_the_drawing_precision() {
        assert_eq!(plain_value_text(1.25, 2), "1.25");
        assert_eq!(plain_value_text(2.0, 0), "2");
        assert_eq!(plain_value_text(0.5, 4), "0.5000");
    }

    #[test]
    fn test_crosshair_background_paper_space() {
        let tab = crate::app::document::DocumentTab::new_drawing(1);
        let bg = crosshair_background(&tab, true);
        assert_eq!(bg, tab.scene.paper_bg_color);
        assert!(crate::ui::style::common::canvas_is_light(bg));
    }
}

#[cfg(test)]
mod keyboard_tests {
    use super::*;
    use iced::event::Status;
    use iced::keyboard::key::{NativeCode, Named, Physical};
    use iced::keyboard::{Key, Location, Modifiers};

    /// A key press as the platform layer delivers it to iced.
    fn press(key: Key, physical: Physical, text: Option<&str>, modifiers: Modifiers) -> iced::Event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: key.clone(),
            modified_key: key,
            physical_key: physical,
            location: Location::Standard,
            modifiers,
            text: text.map(Into::into),
            repeat: false,
        })
    }

    /// The message the global subscription maps a press to, for an unfocused
    /// window (the editor and the drawing have focus, no text field does).
    fn message_for(event: iced::Event) -> Option<Message> {
        main_event_message(event, Status::Ignored, window::Id::unique())
    }

    // winit delivers a space that SendInput sends as a Unicode character with an
    // unidentified key and the text " ". It must reach the editors as the Space
    // key does; the physical Space key takes the same route as before.
    #[test]
    fn unicode_space_event_maps_to_the_space_route() {
        let unicode = press(
            Key::Unidentified,
            Physical::Unidentified(NativeCode::Unidentified),
            Some(" "),
            Modifiers::default(),
        );
        let physical = press(
            Key::Named(Named::Space),
            Physical::Code(iced::keyboard::key::Code::Space),
            Some(" "),
            Modifiers::default(),
        );
        let unicode_msg = message_for(unicode);
        let physical_msg = message_for(physical);
        assert!(
            matches!(&unicode_msg, Some(Message::NativeShortcutPressed(k)) if k == "SPACE"),
            "a Unicode space takes the Space route"
        );
        assert!(
            matches!(&physical_msg, Some(Message::NativeShortcutPressed(k)) if k == "SPACE"),
            "the physical Space key keeps its route"
        );
    }

    // The same route, end to end through update: the probe answer arrives as
    // the runtime delivers it, and the MText editor takes the space.
    #[test]
    fn unicode_space_types_a_space_in_the_mtext_editor() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(glam::DVec3::ZERO, None, "", 2.5, None);
        for ch in ["T", "Y", "R", "E", "X"] {
            let event = press(Key::Unidentified, Physical::Unidentified(NativeCode::Unidentified), Some(ch), Modifiers::default());
            let msg = message_for(event).expect("letters are typed");
            let _ = app.update(msg);
        }
        let space = press(
            Key::Unidentified,
            Physical::Unidentified(NativeCode::Unidentified),
            Some(" "),
            Modifiers::default(),
        );
        let msg = message_for(space).expect("the Unicode space is mapped");
        let _ = app.update(msg.clone());
        if let Message::NativeShortcutPressed(key) = msg {
            // The runtime answers the focus probe, then runs the shortcut.
            let _ = app.update(Message::ShortcutFocusResolved {
                key,
                focus: crate::app::PasteFocus::None,
            });
        }
        for ch in ["C", "A", "D"] {
            let event = press(Key::Unidentified, Physical::Unidentified(NativeCode::Unidentified), Some(ch), Modifiers::default());
            let _ = app.update(message_for(event).expect("letters are typed"));
        }
        let value = app.mtext_editor.as_ref().expect("editor open").build_mtext().value;
        assert_eq!(codec::entities::mtext_format::parse_mtext(&value, true).to_plain_text(), "TYREX CAD");
    }

    // A chord is not typed text, and a focused text field types the space itself.
    #[test]
    fn chords_and_focused_fields_do_not_take_the_space_route() {
        let chord = press(
            Key::Unidentified,
            Physical::Unidentified(NativeCode::Unidentified),
            Some(" "),
            Modifiers::CTRL,
        );
        assert!(
            !matches!(
                main_event_message(chord, Status::Ignored, window::Id::unique()),
                Some(Message::NativeShortcutPressed(ref k)) if k == "SPACE"
            ),
            "Ctrl+Space is a shortcut, not a typed space"
        );
        let focused = press(
            Key::Unidentified,
            Physical::Unidentified(NativeCode::Unidentified),
            Some(" "),
            Modifiers::default(),
        );
        assert!(
            main_event_message(focused, Status::Captured, window::Id::unique()).is_none(),
            "a focused field types the space itself"
        );
    }

    fn entity_total(app: &mut crate::app::OpenCADStudio) -> u64 {
        app.automation_op(r#"{"op":"entities"}"#)["total"].as_u64().unwrap()
    }

    /// The key the running app's subscription sends for a Ctrl chord with the command
    /// line focused and empty: the chord is not captured, so it arrives as Ignored.
    fn ctrl_chord_key(app_letter: &str) -> String {
        let event = press(
            Key::Character(app_letter.into()),
            Physical::Unidentified(NativeCode::Unidentified),
            Some(app_letter),
            Modifiers::CTRL,
        );
        match main_event_message(event, Status::Ignored, window::Id::unique()) {
            Some(Message::NativeShortcutPressed(key)) => key,
            other => panic!("a Ctrl chord must reach the shortcut route, got {:?}", other.is_some()),
        }
    }

    // Ctrl+Z after a LINE, with the command line focused and empty, undoes the line.
    #[test]
    fn ctrl_z_undoes_the_line_with_the_command_line_focused() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
        assert_eq!(entity_total(&mut app), 1);
        let key = ctrl_chord_key("z");
        assert_eq!(key, "CTRL+Z");
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(entity_total(&mut app), 0, "Ctrl+Z undid the line");
    }

    // Ctrl+Z after an MTEXT commit undoes the whole text, the same way.
    #[test]
    fn ctrl_z_undoes_a_committed_mtext() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.open_mtext_editor(glam::DVec3::ZERO, None, "", 2.5, None);
        for ch in "Note".chars() {
            let _ = app.update(Message::CommandAppendChar(ch.to_string()));
        }
        let _ = app.update(Message::MTextOk);
        assert_eq!(entity_total(&mut app), 1);
        let _ = app.update(Message::ShortcutFocusResolved {
            key: ctrl_chord_key("z"),
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(entity_total(&mut app), 0, "Ctrl+Z undid the committed text");
    }

    // Ctrl+A with the command line focused and empty selects the drawing.
    #[test]
    fn ctrl_a_selects_the_drawing_with_the_command_line_focused() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,0 10,0"}"#);
        assert!(app.tabs[0].scene.selected.is_empty());
        let key = ctrl_chord_key("a");
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(app.tabs[0].scene.selected.len(), 1, "Ctrl+A selects the line");
    }
}

#[cfg(test)]
mod live_chord_tests {
    use super::*;
    use iced::event::Status;
    use iced::keyboard::key::{Code, Physical};
    use iced::keyboard::{Key, Location, Modifiers};

    /// The press the live app delivers for Ctrl+<letter> (the harness trace): the
    /// logical key is unidentified, the text is absent, the physical key is the letter.
    fn live_ctrl_press(code: Code) -> iced::Event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Unidentified,
            modified_key: Key::Unidentified,
            physical_key: Physical::Code(code),
            location: Location::Standard,
            modifiers: Modifiers::CTRL,
            text: None,
            repeat: false,
        })
    }

    /// The press the live app delivers for Ctrl+<letter> on the Arabic layout this
    /// machine uses (the harness trace): the logical key is the layout's letter, the
    /// text is the control character, and the physical key is still the Latin key.
    fn arabic_ctrl_press(code: Code) -> iced::Event {
        iced::Event::Keyboard(keyboard::Event::KeyPressed {
            key: Key::Character("ئ".into()),
            modified_key: Key::Character("ئ".into()),
            physical_key: Physical::Code(code),
            location: Location::Standard,
            modifiers: Modifiers::CTRL,
            text: Some("\u{1a}".into()),
            repeat: false,
        })
    }

    /// The shortcut name the live mapping reports for a press.
    fn shortcut_of(press: iced::Event) -> String {
        match main_event_message(press, Status::Ignored, window::Id::unique()) {
            Some(Message::NativeShortcutPressed(key)) => key,
            _ => panic!("the press reaches the shortcut route"),
        }
    }

    fn entities(app: &mut crate::app::OpenCADStudio) -> u64 {
        app.automation_op(r#"{"op":"entities"}"#)["total"].as_u64().unwrap()
    }

    // Ctrl+Z on the live path undoes the line that was drawn, with the command line
    // focused and empty (the coordinator's GUI case: the line stayed before the fix).
    #[test]
    fn live_ctrl_z_undoes_the_line() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,-30 50,-30"}"#);
        assert_eq!(entities(&mut app), 1);
        let msg = main_event_message(live_ctrl_press(Code::KeyZ), Status::Ignored, window::Id::unique());
        let key = match msg {
            Some(Message::NativeShortcutPressed(key)) => key,
            _ => panic!("Ctrl+Z on the live path reaches the shortcut route"),
        };
        assert_eq!(key, "CTRL+Z");
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(entities(&mut app), 0, "Ctrl+Z undid the line");
    }

    // Ctrl+A on the live path selects the drawing with the command line focused.
    #[test]
    fn live_ctrl_a_selects_the_drawing() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,-30 50,-30"}"#);
        let msg = main_event_message(live_ctrl_press(Code::KeyA), Status::Ignored, window::Id::unique());
        let key = match msg {
            Some(Message::NativeShortcutPressed(key)) => key,
            _ => panic!("Ctrl+A on the live path reaches the shortcut route"),
        };
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(app.tabs[0].scene.selected.len(), 1, "Ctrl+A selected the line");
    }

    // Ctrl+Z on the Arabic layout (the GUI case before the fix): the logical key is
    // the layout's letter, so the shortcut was named CTRL+ئ and nothing ran. The
    // physical key names the chord, so the line is undone.
    #[test]
    fn live_ctrl_z_on_an_arabic_layout_undoes_the_line() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,-30 50,-30"}"#);
        assert_eq!(entities(&mut app), 1);
        let key = shortcut_of(arabic_ctrl_press(Code::KeyZ));
        assert_eq!(key, "CTRL+Z");
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(entities(&mut app), 0, "Ctrl+Z undid the line on the Arabic layout");
    }

    // Ctrl+A on the Arabic layout selects the drawing with the command line focused.
    #[test]
    fn live_ctrl_a_on_an_arabic_layout_selects_the_drawing() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"LINE 0,-30 50,-30"}"#);
        let key = shortcut_of(arabic_ctrl_press(Code::KeyA));
        assert_eq!(key, "CTRL+A");
        let _ = app.update(Message::ShortcutFocusResolved {
            key,
            focus: crate::app::PasteFocus::CommandLine,
        });
        assert_eq!(app.tabs[0].scene.selected.len(), 1, "Ctrl+A selected the line on the Arabic layout");
    }
}
