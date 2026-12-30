//! Viewport chrome drawn over the drawing: the label row of each viewport (`[-]` viewport
//! menu, `[Top]` view menu, visual style), the ViewCube with its WCS selector and, under
//! them, the navigation bar (Pan, Zoom Extents, Orbit), and the right-edge tool strip. Each
//! function pushes its layers onto the viewport stack in the order `view_main` used to.

use super::controls::ViewportLabel;
use super::viewcube::{nav_bar_fits, viewcube_nav_bar, NAV_BAR_TOP, NAV_BAR_W};
use super::*;
use crate::app::ViewportMenu;

impl OpenCADStudio {
    /// Model-space label row pinned to the active model tile's top-left corner.
    pub(super) fn push_model_viewport_bar<'a>(
        &'a self,
        mut viewport_stack: iced::widget::Stack<'a, Message>,
        tab: &'a DocumentTab,
    ) -> iced::widget::Stack<'a, Message> {
        let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
        let rect = tab.scene.active_model_tile_bounds(vw, vh);
        let bar = viewport_controls(ViewportLabel {
            render_mode: tab.render_mode,
            model_space: true,
            tile_count: tab.scene.model_tiles.borrow().len(),
            maximized: false,
            viewcube_on: self.show_viewcube,
            ucs_on: self.show_ucs_icon,
            view_name: current_view_name(tab.scene.active_gaze_dir()),
            open_menu: self.viewport_menu,
            render_mode_menu_open: self.render_mode_menu_open,
            render_mode_preview: self.render_mode_preview,
        });
        // Adaptive: DensitySwap measures the bar's real width every frame
        // (reported into `render_bar_w`, which the ViewCube reads to decide
        // overlap) and swaps it for an empty spacer only when it no longer
        // fits the tile. The fixed-width container bounds that fit decision
        // to the tile, not the whole canvas.
        let adaptive: Element<'_, Message> = DensitySwap::new(vec![
            iced::widget::opaque(bar),
            Space::new()
                .width(iced::Length::Fixed(0.0))
                .height(iced::Length::Fixed(0.0))
                .into(),
        ])
        .report_width0(self.render_bar_w.clone())
        .report_width0(tab.scene.model_pane_min_reporter())
        .into();
        // Pin the bar to the active model tile's top-left corner so it
        // follows the active panel in a tiled layout.
        let bar_layer =
            iced::widget::pin(container(adaptive).width(iced::Length::Fixed(rect.width.max(1.0))))
                .position(iced::Point::new(rect.x.max(0.0), rect.y.max(0.0)));
        viewport_stack = viewport_stack.push(bar_layer);
        viewport_stack
    }

    /// Paper-space label row of the active viewport, pinned to its top-left corner.
    pub(super) fn push_paper_viewport_bar<'a>(
        &'a self,
        mut viewport_stack: iced::widget::Stack<'a, Message>,
        tab: &'a DocumentTab,
        rect: iced::Rectangle,
        x: f32,
        y: f32,
    ) -> iced::widget::Stack<'a, Message> {
        let vp_mode = tab
            .scene
            .active_viewport_render_mode()
            .unwrap_or(codec::entities::ViewportRenderMode::Wireframe2D);
        let bar = viewport_controls(ViewportLabel {
            render_mode: vp_mode,
            model_space: false,
            tile_count: 0,
            maximized: tab.scene.maximized_viewport.is_some()
                && tab.scene.maximized_viewport == tab.scene.active_viewport,
            viewcube_on: self.show_viewcube,
            ucs_on: self.show_ucs_icon,
            view_name: current_view_name(tab.scene.active_gaze_dir()),
            open_menu: self.viewport_menu,
            render_mode_menu_open: self.render_mode_menu_open,
            render_mode_preview: self.render_mode_preview,
        });
        // Adaptive (same as model): the label row measures its real width into
        // `render_bar_w` and swaps to an empty spacer only when the viewport
        // can't hold it; the ViewCube reads that width to decide overlap.
        let adaptive: Element<'_, Message> = DensitySwap::new(vec![
            iced::widget::opaque(bar),
            Space::new()
                .width(iced::Length::Fixed(0.0))
                .height(iced::Length::Fixed(0.0))
                .into(),
        ])
        .report_width0(self.render_bar_w.clone())
        .into();
        let picker_layer =
            iced::widget::pin(container(adaptive).width(iced::Length::Fixed(rect.width.max(1.0))))
                .position(iced::Point::new(x + 4.0, y + 4.0));
        viewport_stack = viewport_stack.push(picker_layer);
        viewport_stack
    }

    /// Right-edge tool strip: the selection's tools, or the paper-space tools in a paper layout.
    pub(super) fn push_side_toolbars<'a>(
        &'a self,
        mut viewport_stack: iced::widget::Stack<'a, Message>,
        tab: &'a DocumentTab,
        is_paper: bool,
    ) -> iced::widget::Stack<'a, Message> {
        // Selection actions: with only PDF underlays or only xrefs
        // selected, their tools take the right edge (over the paper-space
        // tools, which come back when the selection changes).
        // ponytail: one right-edge toolbar at a time; stack them if both
        // are ever needed together.
        let selection_tools = if tab.is_start {
            None
        } else if self.ribbon.xref_context() {
            crate::ui::side_toolbar::view(&crate::ui::ribbon::xref_tools())
        } else if let Some(shown) = self.ribbon.point_cloud_context() {
            crate::ui::side_toolbar::view_with_active(
                &crate::ui::ribbon::point_cloud_tools(),
                &move |id| id == "_PCCROPSHOW" && shown,
            )
        } else if let Some(ctx) = self.ribbon.underlay_context() {
            let ctx = ctx.clone();
            crate::ui::side_toolbar::view_with_active(
                &crate::ui::ribbon::pdf_underlay_tools(ctx.kind),
                &move |id| match id {
                    "_PDFULMONO" => ctx.monochrome,
                    "_PDFULSHOW" => ctx.shown,
                    "_PDFULSNAP" => ctx.snap,
                    _ => false,
                },
            )
        } else {
            None
        };
        if let Some(tb) = selection_tools {
            viewport_stack = viewport_stack.push(tb);
        } else if is_paper && !tab.is_start {
            if let Some(tb) =
                crate::ui::side_toolbar::view(&crate::modules::layout::paper_space_tools())
            {
                viewport_stack = viewport_stack.push(tb);
            }
        }
        viewport_stack
    }
}

/// ViewCube and WCS/UCS selector of the active paper viewport. The caller checks
/// `viewcube_visible`.
pub(super) fn push_paper_viewcube<'a>(
    mut viewport_stack: iced::widget::Stack<'a, Message>,
    tab: &'a DocumentTab,
    rect: iced::Rectangle,
    active_vp: codec::Handle,
) -> iced::widget::Stack<'a, Message> {
    let cube_x = (rect.x + rect.width - VIEWCUBE_HIT_SIZE - VIEWCUBE_PAD).max(0.0);
    let cube_y = (rect.y + VIEWCUBE_PAD).max(0.0);

    let controls = iced::widget::pin(viewcube_nav_controls(Some(active_vp)))
        .position(iced::Point::new(cube_x, cube_y));
    viewport_stack = viewport_stack.push(controls);

    let ucs_current = tab
        .active_ucs
        .as_ref()
        .map(|u| u.name.clone())
        .unwrap_or_default();
    // Epoch-memoised (#34): Arc clone per frame, rebuilt only
    // after a UCS-table bump.
    let ucs_names = tab.scene.cached_ucs_names();
    let picker = iced::widget::pin(iced::widget::opaque(viewcube_ucs_picker(
        ucs_current,
        ucs_names,
    )))
    .position(iced::Point::new(
        cube_x + VIEWCUBE_HIT_SIZE * 0.5 - UCS_PICKER_W * 0.5,
        cube_y + VIEWCUBE_HIT_SIZE + 10.0,
    ));
    viewport_stack = viewport_stack.push(picker);
    viewport_stack
}

/// ViewCube, WCS/UCS selector and navigation bar of the active model tile. The caller checks
/// `viewcube_visible` and that the layout is model space. The navigation bar is left out
/// when the tile is too short to hold it below the cube.
pub(super) fn push_model_viewcube<'a>(
    mut viewport_stack: iced::widget::Stack<'a, Message>,
    tab: &'a DocumentTab,
    viewport_menu: Option<ViewportMenu>,
) -> iced::widget::Stack<'a, Message> {
    // Place the ViewCube hit area in the active model tile's top-right
    // corner so it tracks the active panel in a tiled layout. The hit
    // test in update.rs already maps clicks through the active tile.
    let (vw, vh) = tab.scene.selection.borrow().view.vp_size;
    let rect = tab.scene.active_model_tile_bounds(vw, vh);
    let cube_x = (rect.x + rect.width - VIEWCUBE_HIT_SIZE - VIEWCUBE_PAD).max(0.0);
    let cube_y = (rect.y + VIEWCUBE_PAD).max(0.0);

    // Cube hit area + nav controls (home / roll / nudge) as one layer.
    let controls =
        iced::widget::pin(viewcube_nav_controls(None)).position(iced::Point::new(cube_x, cube_y));
    viewport_stack = viewport_stack.push(controls);

    // WCS / named-UCS selector under the cube.
    let ucs_current = tab
        .active_ucs
        .as_ref()
        .map(|u| u.name.clone())
        .unwrap_or_default();
    // Epoch-memoised (#34): Arc clone per frame, rebuilt only
    // after a UCS-table bump.
    let ucs_names = tab.scene.cached_ucs_names();
    let picker = iced::widget::pin(iced::widget::opaque(viewcube_ucs_picker(
        ucs_current,
        ucs_names,
    )))
    .position(iced::Point::new(
        cube_x + VIEWCUBE_HIT_SIZE * 0.5 - UCS_PICKER_W * 0.5,
        cube_y + VIEWCUBE_HIT_SIZE + 10.0,
    ));
    viewport_stack = viewport_stack.push(picker);

    // Navigation bar in the same column, under the WCS selector.
    if nav_bar_fits(rect.height) {
        let nav_x = cube_x + VIEWCUBE_HIT_SIZE * 0.5 - NAV_BAR_W * 0.5;
        let nav_y = cube_y + NAV_BAR_TOP;
        let nav = iced::widget::pin(viewcube_nav_bar(viewport_menu == Some(ViewportMenu::Zoom)))
            .position(iced::Point::new(nav_x.max(0.0), nav_y.max(0.0)));
        viewport_stack = viewport_stack.push(nav);
    }
    viewport_stack
}

/// Border of the active paper viewport, from the theme: the primary colour, or the danger
/// colour when the viewport is the maximised one.
pub(super) fn viewport_border_color(theme: &Theme, maximized: bool) -> Color {
    let palette = theme.palette();
    if maximized {
        palette.danger.base.color
    } else {
        palette.primary.base.color
    }
}

/// The view name the `[Top]` label shows for the eye direction `gaze` (from the target
/// towards the eye): a standard face, a top isometric corner, or "Custom View".
pub(super) fn current_view_name(gaze: glam::Vec3) -> &'static str {
    use crate::scene::pipeline::viewcube::{
        FACE_BACK, FACE_BOTTOM, FACE_FRONT, FACE_LEFT, FACE_RIGHT, FACE_TOP,
    };
    use crate::scene::CubeRegion;

    // Cosine of the angle within which the camera counts as being on the view (about 0.8 degrees).
    const SAME_VIEW: f32 = 0.9999;
    let gaze = gaze.normalize_or_zero();
    let faces = [
        (FACE_TOP, "Top"),
        (FACE_BOTTOM, "Bottom"),
        (FACE_FRONT, "Front"),
        (FACE_BACK, "Back"),
        (FACE_LEFT, "Left"),
        (FACE_RIGHT, "Right"),
    ];
    for (face, name) in faces {
        if gaze.dot(CubeRegion::Face(face).snap_direction()) > SAME_VIEW {
            return name;
        }
    }
    // The isometric views look down at the top corners: VIEW SWISO and the others.
    let corners = [
        ((-1.0, -1.0), "SW Isometric"),
        ((1.0, -1.0), "SE Isometric"),
        ((1.0, 1.0), "NE Isometric"),
        ((-1.0, 1.0), "NW Isometric"),
    ];
    for ((x, y), name) in corners {
        if gaze.dot(glam::Vec3::new(x, y, 1.0).normalize()) > SAME_VIEW {
            return name;
        }
    }
    "Custom View"
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::pipeline::viewcube::{
        FACE_BACK, FACE_BOTTOM, FACE_FRONT, FACE_LEFT, FACE_RIGHT, FACE_TOP,
    };
    use crate::scene::CubeRegion;

    #[test]
    fn the_viewport_border_colours_come_from_the_theme() {
        let themes = crate::app::config::all_themes();
        let first = &themes[0];
        let last = &themes[themes.len() - 1];
        for theme in [first, last] {
            let palette = theme.palette();
            assert_eq!(
                viewport_border_color(theme, false),
                palette.primary.base.color,
                "the active viewport border should be the theme's primary colour"
            );
            assert_eq!(
                viewport_border_color(theme, true),
                palette.danger.base.color,
                "the maximised viewport border should be the theme's danger colour"
            );
        }
        assert_ne!(
            viewport_border_color(first, false),
            viewport_border_color(last, false),
            "two themes should not share one fixed border colour"
        );
    }

    #[test]
    fn the_view_name_follows_the_camera_direction() {
        let faces = [
            (FACE_TOP, "Top"),
            (FACE_BOTTOM, "Bottom"),
            (FACE_FRONT, "Front"),
            (FACE_BACK, "Back"),
            (FACE_LEFT, "Left"),
            (FACE_RIGHT, "Right"),
        ];
        for (face, name) in faces {
            assert_eq!(
                current_view_name(CubeRegion::Face(face).snap_direction()),
                name
            );
        }
        for (x, y, name) in [
            (-1.0, -1.0, "SW Isometric"),
            (1.0, -1.0, "SE Isometric"),
            (1.0, 1.0, "NE Isometric"),
            (-1.0, 1.0, "NW Isometric"),
        ] {
            assert_eq!(
                current_view_name(glam::Vec3::new(x, y, 1.0).normalize()),
                name
            );
        }
        assert_eq!(
            current_view_name(glam::Vec3::new(0.3, 0.2, 0.9).normalize()),
            "Custom View"
        );
        assert_eq!(current_view_name(glam::Vec3::ZERO), "Custom View");
    }
}
