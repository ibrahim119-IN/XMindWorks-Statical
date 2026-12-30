use super::*;

impl Scene {
    fn model_limits(&self) -> Option<(glam::DVec2, glam::DVec2)> {
        let min = self.document.header.model_space_limits_min;
        let max = self.document.header.model_space_limits_max;
        Self::valid_limits(
            glam::DVec2::new(min.x, min.y),
            glam::DVec2::new(max.x, max.y),
        )
    }

    fn paper_layout_limits(&self) -> Option<(glam::DVec2, glam::DVec2)> {
        self.document.objects.values().find_map(|object| {
            let ObjectType::Layout(layout) = object else {
                return None;
            };
            (layout.name == self.current_layout).then(|| {
                Self::valid_limits(
                    glam::DVec2::new(layout.min_limits.0, layout.min_limits.1),
                    glam::DVec2::new(layout.max_limits.0, layout.max_limits.1),
                )
            })?
        })
    }

    fn valid_limits(min: glam::DVec2, max: glam::DVec2) -> Option<(glam::DVec2, glam::DVec2)> {
        const SANE_LIMIT: f64 = 1.0e16;
        (min.is_finite()
            && max.is_finite()
            && min.x < max.x
            && min.y < max.y
            && min.abs().max_element() < SANE_LIMIT
            && max.abs().max_element() < SANE_LIMIT)
            .then_some((min, max))
    }

    /// The active input space is model space on the Model tab and while editing
    /// through a floating paper-space viewport (MSPACE).
    pub fn input_uses_model_space(&self) -> bool {
        self.current_layout == "Model" || self.active_viewport.is_some()
    }

    /// LIMITS rectangle for the active point-input space.
    pub fn current_drawing_limits(&self) -> Option<(glam::DVec2, glam::DVec2)> {
        if self.input_uses_model_space() {
            self.model_limits()
        } else {
            self.paper_layout_limits().or_else(|| {
                let min = self.document.header.paper_space_limits_min;
                let max = self.document.header.paper_space_limits_max;
                Self::valid_limits(
                    glam::DVec2::new(min.x, min.y),
                    glam::DVec2::new(max.x, max.y),
                )
            })
        }
    }

    /// LIMITS rectangle belonging to a rendered grid viewport. Floating
    /// viewports display model space; the sheet viewport displays paper space.
    pub fn grid_limits_for_viewport(&self, viewport: Handle) -> Option<(glam::DVec2, glam::DVec2)> {
        if self.current_layout == "Model" {
            return self.model_limits();
        }
        let sheet = self.current_layout_sheet_viewport_handle();
        if viewport.is_valid() && viewport != sheet {
            self.model_limits()
        } else {
            self.paper_layout_limits()
        }
    }

    pub fn drawing_limit_check_enabled(&self) -> bool {
        if self.input_uses_model_space() {
            self.document.header.limit_check
        } else {
            self.document.header.paper_space_limit_check
        }
    }

    pub fn point_inside_drawing_limits(&self, point: glam::DVec3) -> bool {
        let Some((min, max)) = self.current_drawing_limits() else {
            return true;
        };
        point.x >= min.x && point.x <= max.x && point.y >= min.y && point.y <= max.y
    }

    pub fn set_drawing_limit_check(&mut self, enabled: bool) {
        if self.input_uses_model_space() {
            self.document.header.limit_check = enabled;
        } else {
            self.document.header.paper_space_limit_check = enabled;
            self.persist_current_layout_state();
        }
    }

    pub fn set_current_drawing_limits(&mut self, min: glam::DVec2, max: glam::DVec2) {
        if self.input_uses_model_space() {
            self.document.header.model_space_limits_min =
                codec::types::Vector2::new(min.x, min.y);
            self.document.header.model_space_limits_max =
                codec::types::Vector2::new(max.x, max.y);
        } else {
            self.document.header.paper_space_limits_min =
                codec::types::Vector2::new(min.x, min.y);
            self.document.header.paper_space_limits_max =
                codec::types::Vector2::new(max.x, max.y);
        }

        // Keep the current Layout object synchronized with the header values.
        // DWG stores per-layout limits here as well as the current-space header.
        for object in self.document.objects.values_mut() {
            if let ObjectType::Layout(layout) = object {
                if layout.name == self.current_layout {
                    layout.min_limits = (min.x, min.y);
                    layout.max_limits = (max.x, max.y);
                    break;
                }
            }
        }
        self.paper_viewport_cache
            .borrow_mut()
            .remove(&self.current_layout);
    }

    /// The view height at magnification 1 for a plain-number ZOOM scale: the
    /// drawing limits fitted to the active window, the taller of the limits'
    /// height and their width over the window aspect. This is what AutoCAD's
    /// `ZOOM 1` shows. `None` when the drawing has no valid limits.
    pub fn limits_view_height(&self) -> Option<f64> {
        let (min, max) = self.current_drawing_limits()?;
        let width = max.x - min.x;
        let height = max.y - min.y;
        let aspect = f64::from(self.active_camera_aspect()).max(1.0e-9);
        Some(height.max(width / aspect))
    }

    /// ZOOM All frames the drawing limits, or the visible drawing where that is
    /// larger, so drawing outside the limits stays on screen (PK1-010). The fit is
    /// f64 all the way into the camera (PK1-009). Without limits it is ZOOM Extents.
    pub fn fit_all_with_limits(&mut self) {
        let Some((limit_min, limit_max)) = self.current_drawing_limits() else {
            self.fit_all();
            return;
        };

        let mut min = glam::DVec3::new(limit_min.x, limit_min.y, 0.0);
        let mut max = glam::DVec3::new(limit_max.x, limit_max.y, 0.0);
        if self.current_layout == "Model" {
            if let Some((extent_min, extent_max)) =
                self.visible_block_bounds(self.current_layout_block_handle())
            {
                min = min.min(extent_min);
                max = max.max(extent_max);
            }
        }

        // MSPACE owns a camera encoded on the active viewport entity.
        if self.active_viewport.is_some() {
            self.fit_active_viewport_to_bounds(min, max);
            return;
        }

        let aspect = self.active_camera_aspect();
        self.camera.borrow_mut().fit_to_bounds_f64(min, max, aspect);
        self.camera_generation += 1;
    }
}

#[cfg(test)]
mod zoom_all_tests {
    use super::*;

    /// PK1-010: ZOOM All frames the LIMITS and the drawing outside them, so a LINE
    /// drawn beyond a small LIMITS is on screen after ZOOM All.
    #[test]
    fn zoom_all_frames_the_drawing_outside_the_limits() {
        let mut scene = Scene::new();
        scene.document.header.model_space_limits_min = codec::types::Vector2::new(0.0, 0.0);
        scene.document.header.model_space_limits_max = codec::types::Vector2::new(10.0, 10.0);
        let mut line = codec::entities::Line::default();
        line.start = codec::types::Vector3::new(100.0, 100.0, 0.0);
        line.end = codec::types::Vector3::new(120.0, 120.0, 0.0);
        scene.add_entity(codec::EntityType::Line(line));
        scene.fit_all_with_limits();
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        let camera = scene.camera.borrow();
        for p in [glam::DVec3::new(100.0, 100.0, 0.0), glam::DVec3::new(120.0, 120.0, 0.0)] {
            let s = camera.project(p, bounds).expect("the line is in front of the eye");
            assert!(
                (0.0..=800.0).contains(&s.x) && (0.0..=600.0).contains(&s.y),
                "{p:?} projects to {s:?}, off the pane"
            );
        }
    }

    /// PK1-011: ZOOM Previous steps back through the earlier views. Each zoom
    /// remembers the view it leaves: after A, B and C, two ZOOM Previous calls
    /// give B and then A.
    #[test]
    fn zoom_previous_steps_back_through_earlier_views() {
        let mut scene = Scene::new();
        let views = [
            (glam::DVec3::new(0.0, 0.0, 0.0), 100.0_f32),
            (glam::DVec3::new(50.0, 0.0, 0.0), 40.0),
            (glam::DVec3::new(90.0, 20.0, 0.0), 10.0),
        ];
        let [a, b, c] = views;
        scene.set_view(Some(a.0), a.1);
        scene.remember_current_view();
        scene.set_view(Some(b.0), b.1);
        scene.remember_current_view();
        scene.set_view(Some(c.0), c.1);

        let shown = |scene: &Scene| {
            let camera = scene.camera.borrow();
            (camera.target, camera.distance)
        };
        assert!(scene.restore_previous_view());
        assert_eq!(shown(&scene), (b.0, b.1), "the first ZOOM Previous gives B");
        assert!(scene.restore_previous_view());
        assert_eq!(shown(&scene), (a.0, a.1), "the second ZOOM Previous gives A");
    }
}
