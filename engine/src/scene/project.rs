// Auto-split from scene/mod.rs. Pure text-move; behaviour unchanged.
use super::outline_clip;
use super::*;
use crate::io::pdf_export::{
    PlotInstanceWire, PlotOwner, PlotViewportCopy, PlotWire, PlotWireDecor, PlotWireItem,
};
use crate::scene::model::instance_record::{LiveWire, WireRecords};
use crate::scene::pipeline::wire_gpu::{draw_depth_of, wire_draw_depth};
use std::sync::Arc;

/// The paper projection of one viewport's content (PF1-015 F1): the view, scale, clip and
/// hidden-line faces the viewport shows its model wires through. `project` maps one model wire
/// to the paper wire the viewport draws. The paper display and the plot both apply it to each
/// wire as they reach it, so a copy a record covers is projected from the record alone.
pub(crate) struct ViewportProjection {
    vp_handle: Handle,
    use_perspective: bool,
    /// The display centre (the camera target) in absolute WCS, f64.
    display_center: [f64; 3],
    view_right: [f64; 3],
    view_up: [f64; 3],
    view_fwd: [f64; 3],
    camera_dist: f64,
    view_height_eff: f64,
    scale: f32,
    scale_d: f64,
    pcz: f32,
    pcx_d: f64,
    pcy_d: f64,
    vp_x0: f32,
    vp_y0: f32,
    vp_x1: f32,
    vp_y1: f32,
    outline: Option<outline_clip::Outline>,
    outline_ring: Option<Arc<Vec<[f32; 2]>>>,
    /// Convex pieces that fill triangles are clipped against.
    clip_pieces: Vec<Vec<[f64; 2]>>,
    paper_bg_color: [f32; 4],
    paper_linetype_scaling: bool,
    /// The 3-D faces that hide edges of a Hidden plot; `None` when edges are not cut.
    hidden: Option<super::hidden_line::HiddenLines>,
}

impl std::fmt::Debug for ViewportProjection {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ViewportProjection")
            .field("vp_handle", &self.vp_handle)
            .finish_non_exhaustive()
    }
}

impl ViewportProjection {
    /// Projects one ABSOLUTE-WCS model point (f64) onto the paper sheet. Shared by the polyline
    /// points, snap points and key vertices, so the hit-test / snap geometry lands in the same
    /// paper frame the wire is drawn in.
    fn proj_abs(&self, ax: f64, ay: f64, az: f64) -> [f32; 3] {
        let mp_x = ax - self.display_center[0];
        let mp_y = ay - self.display_center[1];
        let mp_z = az - self.display_center[2];
        let [rx, ry, rz] = self.view_right;
        let [ux, uy, uz] = self.view_up;
        let u = mp_x * rx + mp_y * ry + mp_z * rz;
        let v = mp_x * ux + mp_y * uy + mp_z * uz;
        if self.use_perspective {
            let [fx, fy, fz] = self.view_fwd;
            let d_vd = mp_x * fx + mp_y * fy + mp_z * fz;
            let fwd = self.camera_dist - d_vd;
            if fwd <= 0.001 {
                return [f32::NAN; 3];
            }
            let factor = self.camera_dist / fwd;
            [
                (self.pcx_d + u * factor * self.scale_d) as f32,
                (self.pcy_d + v * factor * self.scale_d) as f32,
                self.pcz,
            ]
        } else {
            [
                (self.pcx_d + u * self.scale_d) as f32,
                (self.pcy_d + v * self.scale_d) as f32,
                self.pcz,
            ]
        }
    }

    /// A world point on the view plane (f64) and its depth toward the viewer. Orthographic only:
    /// a perspective view is not cut.
    fn view_point(&self, p: [f64; 3]) -> ([f64; 2], f64) {
        let mp = [
            p[0] - self.display_center[0],
            p[1] - self.display_center[1],
            p[2] - self.display_center[2],
        ];
        let [rx, ry, rz] = self.view_right;
        let [ux, uy, uz] = self.view_up;
        let [fx, fy, fz] = self.view_fwd;
        let u = mp[0] * rx + mp[1] * ry + mp[2] * rz;
        let v = mp[0] * ux + mp[1] * uy + mp[2] * uz;
        let depth = mp[0] * fx + mp[1] * fy + mp[2] * fz;
        ([self.pcx_d + u * self.scale_d, self.pcy_d + v * self.scale_d], depth)
    }

    fn in_vp(&self, x: f32, y: f32) -> bool {
        x >= self.vp_x0 && x <= self.vp_x1 && y >= self.vp_y0 && y <= self.vp_y1
    }

    fn in_clip(&self, x: f32, y: f32) -> bool {
        match &self.outline {
            Some(outline) => outline.contains([x as f64, y as f64]),
            None => self.in_vp(x, y),
        }
    }

    /// Gathers the 3-D faces that cut the edges of a Hidden plot from the wires of `set`, a copy
    /// at a time (PF1-015 F1). A perspective view has none.
    pub(crate) fn with_hidden_faces(mut self, set: &ResidentWires) -> Self {
        let hidden = (!self.use_perspective).then(|| {
            let tolerance = self.view_height_eff.abs().max(1.0) * 1e-9;
            let mut faces = super::hidden_line::HiddenLines::new(tolerance);
            set.for_each_wire(|wire| {
                if !wire.fill_is_3d {
                    return;
                }
                for (index, tri) in wire.fill_tris.chunks_exact(3).enumerate() {
                    let corners: [([f64; 2], f64); 3] = std::array::from_fn(|k| {
                        let i = index * 3 + k;
                        let low = wire.fill_tris_low.get(i).copied().unwrap_or([0.0; 3]);
                        let p = tri[k];
                        self.view_point([
                            p[0] as f64 + low[0] as f64,
                            p[1] as f64 + low[1] as f64,
                            p[2] as f64 + low[2] as f64,
                        ])
                    });
                    faces.push_face(corners);
                }
            });
            faces
        });
        self.hidden = hidden;
        self
    }

    /// The paper wire that the model wire `wire` (or the copy of it a record builds) draws in
    /// this viewport, or `None` when nothing of it shows on the sheet.
    pub(crate) fn project(&self, wire: &WireModel) -> Option<WireModel> {
        let proj_abs = |ax: f64, ay: f64, az: f64| self.proj_abs(ax, ay, az);
        let in_vp = |x: f32, y: f32| self.in_vp(x, y);
        let in_clip = |x: f32, y: f32| self.in_clip(x, y);
        let view_point = |p: [f64; 3]| self.view_point(p);
        let outline = &self.outline;
        let (vp_x0, vp_y0, vp_x1, vp_y1) = (self.vp_x0, self.vp_y0, self.vp_x1, self.vp_y1);
        let (pcz, scale) = (self.pcz, self.scale);
        let view_height_eff = self.view_height_eff;
        let use_perspective = self.use_perspective;
        let camera_dist_d = self.camera_dist;
        let [dcx, dcy, dcz] = self.display_center;
        let [fwd_x, fwd_y, fwd_z] = self.view_fwd;

        let marker_view_height = wire.point_marker.map_or(view_height_eff, |marker| {
            if !use_perspective {
                return view_height_eff;
            }
            let relative = marker.origin - glam::DVec3::new(dcx, dcy, dcz);
            let depth = relative.x * fwd_x + relative.y * fwd_y + relative.z * fwd_z;
            view_height_eff * (camera_dist_d - depth).max(0.001) / camera_dist_d.max(0.001)
        });
        let projected_pts: Vec<[f32; 3]> = wire
            .points
            .iter()
            .enumerate()
            .map(|(pi, &[mx, my, mz])| {
                if mx.is_nan() || my.is_nan() || mz.is_nan() {
                    return [f32::NAN; 3];
                }
                let point = wire.point_world(pi, marker_view_height);
                proj_abs(point.x, point.y, point.z)
            })
            .collect();

        // SDF glyph quads ride `text_verts` in absolute WCS, so they need the same projection the
        // points get: a bare clone leaves the text at model (UTM) coordinates while its own
        // dimension lines move to the sheet (issue #385 for layout plots). Cull per glyph on the
        // quad's centroid: the text analogue of `clip_polyline_to_rect`, since a glyph can't be
        // split at the viewport border.
        let mut projected_text = if wire.text_verts.is_empty() {
            Vec::new()
        } else {
            model::wire_model::map_text_verts(&wire.text_verts, |x, y, z| {
                let p = proj_abs(x, y, z);
                (p[0] as f64, p[1] as f64, p[2] as f64)
            })
            .chunks_exact(6)
            .filter(|quad| {
                if let Some(outline) = outline {
                    // A glyph that touches the outline is kept whole and its ink is clipped by
                    // the outline's clip path.
                    let mut min = [f64::INFINITY; 2];
                    let mut max = [f64::NEG_INFINITY; 2];
                    for v in quad.iter() {
                        for axis in 0..2 {
                            let c = (v.pos[axis] + v.pos_low[axis]) as f64;
                            min[axis] = min[axis].min(c);
                            max[axis] = max[axis].max(c);
                        }
                    }
                    return min.iter().chain(max.iter()).all(|c| c.is_finite())
                        && outline.box_may_overlap(min, max);
                }
                let (sx, sy) = quad.iter().fold((0.0f32, 0.0f32), |(ax, ay), v| {
                    (ax + v.pos[0] + v.pos_low[0], ay + v.pos[1] + v.pos_low[1])
                });
                let (cx, cy) = (sx / 6.0, sy / 6.0);
                cx.is_finite() && cy.is_finite() && in_vp(cx, cy)
            })
            .flatten()
            .copied()
            .collect::<Vec<_>>()
        };

        // Fill triangles (2D solids, 3-D faces and meshes) project and clip like the edges. A 2D
        // solid has no edges, so without this it would be pre-rejected and never reach the sheet.
        // Each triangle is clipped to the viewport pieces, then fanned.
        let mut projected_fills: Vec<[f32; 3]> = Vec::new();
        for (index, tri) in wire.fill_tris.chunks_exact(3).enumerate() {
            let world: [[f64; 2]; 3] = std::array::from_fn(|k| {
                let i = index * 3 + k;
                let low = wire.fill_tris_low.get(i).copied().unwrap_or([0.0; 3]);
                let p = tri[k];
                let q = proj_abs(
                    p[0] as f64 + low[0] as f64,
                    p[1] as f64 + low[1] as f64,
                    p[2] as f64 + low[2] as f64,
                );
                [q[0] as f64, q[1] as f64]
            });
            if world.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
                continue;
            }
            for piece in &self.clip_pieces {
                let poly = outline_clip::clip_ring_to_convex(&world, piece);
                for k in 1..poly.len().saturating_sub(1) {
                    for v in [poly[0], poly[k], poly[k + 1]] {
                        projected_fills.push([v[0] as f32, v[1] as f32, pcz]);
                    }
                }
            }
        }

        // Fast AABB pre-reject.
        let any_near = projected_pts.iter().any(|&[x, y, _]| {
            x.is_finite()
                && y.is_finite()
                && x >= vp_x0 - 1.0
                && x <= vp_x1 + 1.0
                && y >= vp_y0 - 1.0
                && y <= vp_y1 + 1.0
        });
        let (min_x, max_x, min_y, max_y) =
            projected_pts.iter().filter(|p| p[0].is_finite()).fold(
                (
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                    f32::INFINITY,
                    f32::NEG_INFINITY,
                ),
                |(mnx, mxx, mny, mxy), &[x, y, _]| (mnx.min(x), mxx.max(x), mny.min(y), mxy.max(y)),
            );
        let aabb_hits = max_x >= vp_x0 && min_x <= vp_x1 && max_y >= vp_y0 && min_y <= vp_y1;
        // A text-only wire (TEXT / MTEXT carry no stroke `points` since text went SDF-only) has
        // nothing to pre-reject on, so gate both rejections on the glyphs too or it never reaches
        // the sheet.
        if !any_near && !aabb_hits && projected_text.is_empty() && projected_fills.is_empty() {
            return None;
        }

        let stationed = wire.pattern_stations.len() > wire.points.len();
        let source_length = stationed.then(|| wire.pattern_stations[wire.points.len()]);
        let station_src: Option<Vec<f32>> =
            stationed.then(|| wire.pattern_stations[..wire.points.len()].to_vec());
        // Hidden lines: an edge keeps only the stretches that no 3-D face covers, and its pattern
        // stations follow the cut.
        let (projected_pts, station_src) = match &self.hidden {
            Some(faces) => {
                let depths: Vec<f64> = wire
                    .points
                    .iter()
                    .enumerate()
                    .map(|(pi, &[mx, my, mz])| {
                        if mx.is_nan() || my.is_nan() || mz.is_nan() {
                            return f64::NAN;
                        }
                        let p = wire.point_world(pi, marker_view_height);
                        view_point([p.x, p.y, p.z]).1
                    })
                    .collect();
                let (pts, stations) = outline_clip::clip_polyline_by(
                    &projected_pts,
                    station_src.as_deref(),
                    pcz,
                    |j, a, b| faces.visible(a, depths[j], b, depths[j + 1]),
                );
                let stations = station_src.is_some().then_some(stations);
                (pts, stations)
            }
            None => (projected_pts, station_src),
        };
        let (rect_clipped, rect_stations) = clip_polyline_to_rect(
            &projected_pts,
            station_src.as_deref(),
            vp_x0,
            vp_y0,
            vp_x1,
            vp_y1,
            pcz,
        );
        let (clipped, mut clipped_stations) = match outline {
            Some(outline) => outline.clip_polyline(
                &rect_clipped,
                station_src.as_ref().map(|_| rect_stations.as_slice()),
                pcz,
            ),
            None => (rect_clipped, rect_stations),
        };
        if clipped.is_empty() && projected_text.is_empty() && projected_fills.is_empty() {
            return None;
        }

        // Paper-space AABB of the clipped polyline: the cloned model (UTM) AABB would make
        // click_hit's screen-projected pre-reject discard the wire (box selection has no
        // pre-reject, which is why it kept working while picking didn't).
        let mut pmnx = f32::INFINITY;
        let mut pmny = f32::INFINITY;
        let mut pmxx = f32::NEG_INFINITY;
        let mut pmxy = f32::NEG_INFINITY;
        for &[x, y, _] in clipped.iter().filter(|p| p[0].is_finite()) {
            pmnx = pmnx.min(x);
            pmny = pmny.min(y);
            pmxx = pmxx.max(x);
            pmxy = pmxy.max(y);
        }
        // Glyphs count towards the paper AABB as well: a text-only wire would otherwise stay
        // UNBOUNDED and never pick.
        for v in &projected_text {
            let (x, y) = (v.pos[0] + v.pos_low[0], v.pos[1] + v.pos_low[1]);
            if x.is_finite() && y.is_finite() {
                pmnx = pmnx.min(x);
                pmny = pmny.min(y);
                pmxx = pmxx.max(x);
                pmxy = pmxy.max(y);
            }
        }
        for &[x, y, _] in projected_fills.iter() {
            if x.is_finite() && y.is_finite() {
                pmnx = pmnx.min(x);
                pmny = pmny.min(y);
                pmxx = pmxx.max(x);
                pmxy = pmxy.max(y);
            }
        }

        // Project snap points + key vertices into the same paper frame, keeping only those inside
        // the viewport rect, so endpoint / midpoint / centre snaps land on the visible sheet
        // geometry instead of the model's UTM coordinates.
        let snap_pts: Vec<(glam::DVec3, model::wire_model::SnapHint)> = wire
            .snap_pts
            .iter()
            .filter_map(|(w, h)| {
                let p = proj_abs(w.x, w.y, w.z);
                (p[0].is_finite() && in_clip(p[0], p[1]))
                    .then(|| (glam::DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64), *h))
            })
            .collect();
        let key_vertices: Vec<[f64; 3]> = wire
            .key_vertices
            .iter()
            .filter_map(|&[kx, ky, kz]| {
                let p = proj_abs(kx, ky, kz);
                (p[0].is_finite() && in_clip(p[0], p[1]))
                    .then(|| [p[0] as f64, p[1] as f64, p[2] as f64])
            })
            .collect();

        let adapted = view::render::adapt_to_bg(wire.color, self.paper_bg_color);
        let [r, g, b, a] = adapted;
        // Glyphs carry their own per-vertex colour, so dim them through the same adapt + 0.80/0.85
        // the wire colour below gets, or the text reads brighter than its own dimension lines.
        for v in &mut projected_text {
            let [tr, tg, tb, ta] = view::render::adapt_to_bg(v.color, self.paper_bg_color);
            v.color = [tr * 0.80, tg * 0.80, tb * 0.80, ta * 0.85];
        }
        let mut out = wire.clone();
        out.points = clipped;
        // A wide polyline's band width is a geometric width in model units; the points were just
        // projected into paper units, so the band (and any per-point taper) must follow the same
        // scale or the PDF / print exporter strokes a 15-unit bus bar as 15 mm of paper. Negative
        // values are fixed pixel widths and zero means "use the lineweight": both stay as they are.
        if out.world_width > 0.0 {
            out.world_width = wire.world_width * scale;
            if wire.taper_widths.len() == out.points.len() {
                out.taper_widths = wire.taper_widths.iter().map(|w| w * scale).collect();
            } else {
                // Clipping changed the vertex count, so the per-point widths no longer line up;
                // fall back to a constant band.
                out.taper_widths.clear();
            }
        }
        if let Some(source_length) = source_length {
            for station in &mut clipped_stations {
                *station *= scale;
            }
            clipped_stations.push(source_length * scale);
            out.pattern_stations = clipped_stations;
        } else {
            out.pattern_stations.clear();
        }
        // Fills are paper points now; the model-space residual is gone.
        out.fill_tris = projected_fills;
        out.fill_tris_low = Vec::new();
        out.plot_viewport = Some(self.vp_handle);
        out.plot_clip_outline = if projected_text.is_empty() {
            None
        } else {
            self.outline_ring.clone()
        };
        out.text_verts = projected_text;
        // Searchable runs ride the same projection through the shared helper (origin map +
        // height/advance scale), then cull by run-rect overlap: a run straddling the viewport edge
        // is kept, where origin-only culling would drop visible text.
        out.searchable_text = wire.searchable_text.clone();
        out.map_searchable_runs(
            &|p| {
                let q = proj_abs(p[0], p[1], p[2]);
                [q[0] as f64, q[1] as f64, q[2] as f64]
            },
            scale as f64,
            0.0,
        );
        out.searchable_text.retain(|run| {
            run.origin.iter().all(|v| v.is_finite())
                && crate::scene::model::wire_model::run_rect_overlap(
                    [run.origin[0], run.origin[1]],
                    run.rotation,
                    run.adv_width as f64,
                    run.height as f64,
                    [vp_x0 as f64, vp_y0 as f64, vp_x1 as f64, vp_y1 as f64],
                )
        });
        // Paper coordinates are small sheet units: no relative-to-eye residual is needed, and
        // keeping the model wire's points_low here would add a model-scale offset to the paper
        // points.
        out.points_low = Vec::new();
        out.point_marker = None;
        out.snap_pts = snap_pts;
        out.key_vertices = key_vertices;
        // Tangent geometry is in model space and can't be trivially re-expressed in paper coords:
        // drop it (no tangent snap on projected viewport content) rather than snap to UTM.
        out.tangent_geoms = Vec::new();
        // Same for thickness walls: `points` above were projected and clipped into paper coords,
        // and the clone's wall triangles are still model-space. Left in place they would hit-test
        // at a model-scale offset. Drop them: an extruded entity inside a floating viewport stays
        // selectable by its edges, which do get projected.
        out.pick_tris = Vec::new();
        out.pick_tris_low = Vec::new();
        out.aabb = if pmnx.is_finite() {
            [pmnx, pmny, pmxx, pmxy]
        } else {
            WireModel::UNBOUNDED_AABB
        };
        out.color = [r * 0.80, g * 0.80, b * 0.80, a * 0.85];
        out.line_weight_px = wire.line_weight_px;
        // Wire patterns stay in their base model units. Projection normally scales them with the
        // geometry; PSLTSCALE instead keeps dash sizes constant in paper units (the on-screen path
        // applies the same factor through its viewport uniform).
        let dash_scale = if self.paper_linetype_scaling { 1.0 } else { scale };
        out.pattern_length = wire.pattern_length * dash_scale;
        out.pattern = wire.pattern.map(|v| v * dash_scale);
        Some(out)
    }
}

impl Scene {
    /// Collect model-space wires projected into paper space for all (or one specific)
    /// user viewports.  `only_vp = Some(h)` restricts output to that viewport.
    pub(super) fn viewport_content_wires(
        &self,
        paper_block: Handle,
        only_vp: Option<Handle>,
        exclude_vp: Option<Handle>,
    ) -> Vec<WireModel> {
        self.viewport_content_wires_in(paper_block, only_vp, exclude_vp, false)
    }

    /// `viewport_content_wires`, with `hidden_lines` set for a plot of a Hidden
    /// viewport: each edge is cut where a 3-D face stands in front of it (see
    /// `hidden_line`). That projection is plot-only, so it bypasses the cache.
    pub(super) fn viewport_content_wires_in(
        &self,
        paper_block: Handle,
        only_vp: Option<Handle>,
        exclude_vp: Option<Handle>,
        hidden_lines: bool,
    ) -> Vec<WireModel> {
        use codec::entities::Viewport;

        let (_, _, viewport_handles) = self.paper_viewport_handles();
        let viewports: Vec<&Viewport> = viewport_handles
            .iter()
            .filter_map(|handle| match self.document.get_entity(*handle) {
                Some(EntityType::Viewport(vp)) => Some(vp),
                _ => None,
            })
            .filter(|vp| {
                vp.common.owner_handle == paper_block
                    && vp.status.is_on
                    && only_vp.map_or(true, |h| vp.common.handle == h)
                    && exclude_vp.map_or(true, |h| vp.common.handle != h)
            })
            .collect();

        if viewports.is_empty() {
            return vec![];
        }

        let mut result = Vec::new();

        for vp in viewports {
            let vp_handle = vp.common.handle;

            // ── Fast path: return cached projected wires ──────────────────
            {
                let cache = self.paper_projected_cache.borrow();
                if let Some((cached_epoch, ref wires)) =
                    cache.get(&vp_handle).filter(|_| !hidden_lines)
                {
                    if *cached_epoch == self.geometry_epoch {
                        result.extend_from_slice(wires);
                        continue;
                    }
                }
            }

            // ── Cache miss: project the resident wires of the viewport ────
            // Pass 0.0 for screen height: the CPU-projection / hit-test path wants the
            // full-fidelity (no-LOD-stub) wire list, regardless of paper zoom.
            let Some(projection) = self.viewport_projection(vp) else {
                continue;
            };
            let model_wires = self.model_wires_for_viewport_arc(vp_handle, 0.0);
            let projection = if hidden_lines {
                projection.with_hidden_faces(&model_wires)
            } else {
                projection
            };
            let mut projected: Vec<WireModel> = Vec::new();
            model_wires.for_each_wire(|wire| {
                if let Some(out) = projection.project(wire) {
                    projected.push(out);
                }
            });

            // Store in cache, then extend result.
            if !hidden_lines {
                self.paper_projected_cache
                    .borrow_mut()
                    .insert(vp_handle, (self.geometry_epoch, projected.clone()));
            }
            result.extend(projected);
        }

        result
    }

    /// The projection of paper viewport `vp` onto the sheet, or `None` when it shows nothing: it
    /// has no camera, or its clip outline does not build. A non-rectangular viewport clips to its
    /// true outline; its bounding box then stands in for the rectangle, which is harmless since
    /// the outline lies inside it. A degenerate outline shows nothing, as the screen does.
    fn viewport_projection(&self, vp: &codec::entities::Viewport) -> Option<ViewportProjection> {
        let vp_handle = vp.common.handle;
        // Use camera_for_viewport so the axes match the GPU renderer exactly.
        let cam_frame = self.camera_for_viewport(vp_handle)?;
        let view_right = cam_frame.rotation * glam::Vec3::X;
        let view_up = cam_frame.rotation * glam::Vec3::Y;
        let view_fwd = cam_frame.rotation * glam::Vec3::Z;

        // Scale (paper units per model unit) comes straight from the camera the GPU uses: the
        // model height shown is `2 * ortho_size`, mapped onto `vp.height` of paper. Deriving scale
        // from `camera_for_viewport` keeps the CPU projection (hit-test / snap / fit) locked to the
        // GPU render under a twist.
        let view_height_eff = (cam_frame.ortho_size() * 2.0) as f64;
        let scale = if view_height_eff > 1e-9 {
            (vp.height / view_height_eff) as f32
        } else {
            1.0
        };

        let pcx = vp.center.x as f32;
        let pcy = vp.center.y as f32;
        let pcz = vp.center.z as f32;
        let hw = (vp.width / 2.0) as f32;
        let hh = (vp.height / 2.0) as f32;

        let outline = if crate::entities::viewport::is_clipped(vp) {
            let ring = self.clip_boundary_polygon(vp.clip_boundary_handle, pcz);
            Some(outline_clip::Outline::new(&ring)?)
        } else {
            None
        };
        let (vp_x0, vp_y0, vp_x1, vp_y1) = match &outline {
            Some(outline) => {
                let b = outline.bbox();
                (b[0] as f32, b[1] as f32, b[2] as f32, b[3] as f32)
            }
            None => (pcx - hw, pcy - hh, pcx + hw, pcy + hh),
        };
        let outline_ring = outline
            .as_ref()
            .map(|outline| Arc::new(outline.ring_f32()));
        let clip_pieces: Vec<Vec<[f64; 2]>> = match &outline {
            Some(outline) => outline.pieces().to_vec(),
            None => outline_clip::rect_pieces(
                vp_x0 as f64,
                vp_y0 as f64,
                vp_x1 as f64,
                vp_y1 as f64,
            ),
        };

        // camera_dist: how far the camera is from the target plane.
        let use_perspective = vp.status.perspective && vp.lens_length > 1.0;
        let camera_dist = if use_perspective {
            (vp.view_height as f32 * vp.lens_length as f32 / 24.0).max(0.001)
        } else {
            0.0
        };

        // The display centre is the camera's target, in WCS. `camera_for_viewport` already folded
        // view_center through the (twisted) view basis and applied the empty-WCS auto-fit, so the
        // CPU projection is identical to the GPU renderer under any twist. The `+ 0.0` keeps the
        // value the projection has always used, sign of zero included.
        let display_center = [
            cam_frame.target.x as f64 + 0.0,
            cam_frame.target.y as f64 + 0.0,
            cam_frame.target.z as f64 + 0.0,
        ];
        Some(ViewportProjection {
            vp_handle,
            use_perspective,
            display_center,
            view_right: [view_right.x as f64, view_right.y as f64, view_right.z as f64],
            view_up: [view_up.x as f64, view_up.y as f64, view_up.z as f64],
            view_fwd: [view_fwd.x as f64, view_fwd.y as f64, view_fwd.z as f64],
            camera_dist: camera_dist as f64,
            view_height_eff,
            scale,
            scale_d: scale as f64,
            pcz,
            pcx_d: pcx as f64,
            pcy_d: pcy as f64,
            vp_x0,
            vp_y0,
            vp_x1,
            vp_y1,
            outline,
            outline_ring,
            clip_pieces,
            paper_bg_color: self.paper_bg_color,
            paper_linetype_scaling: self.document.header.paper_space_linetype_scaling,
            hidden: None,
        })
    }

    /// The plot wires of the plotted paper viewports (PF1-015 F1), in the order the paper display
    /// gives them and decorated for the plot (render mode, canvas, owner). A copy a record covers
    /// is an instance item: the writer projects it from its record when it reaches it. Any other
    /// wire is owned. `use_records` false makes every wire owned: the copy path.
    pub(crate) fn paper_viewport_plot_items(
        &self,
        render_mode_override: Option<codec::entities::ViewportRenderMode>,
        use_records: bool,
    ) -> Vec<PlotWireItem> {
        let paper_block = self.current_layout_block_handle();
        let (_, _, viewport_handles) = self.paper_viewport_handles();
        let depths = self.draw_depth_map();
        let mut owners = rustc_hash::FxHashMap::default();
        let mut items = Vec::new();
        for handle in viewport_handles.iter().copied() {
            let Some(EntityType::Viewport(viewport)) = self.document.get_entity(handle) else {
                continue;
            };
            if viewport.common.owner_handle != paper_block
                || !viewport.status.is_on
                || viewport.status.hide_plot
            {
                continue;
            }
            let mode = render_mode_override.unwrap_or_else(|| plot_render_mode_of(viewport));
            let hidden = matches!(mode, codec::entities::ViewportRenderMode::HiddenLine);
            let decor = plot_mode_decor(mode, Some(self.current_bg()));
            let Some(projection) = self.viewport_projection(viewport) else {
                continue;
            };
            let wires = self.model_wires_for_viewport_arc(handle, 0.0);
            let records = if use_records { wires.records_arc().cloned() } else { None };
            let projection = if hidden {
                // The faces come through the records when `use_records` holds, else from the
                // flat copies, as the copy path draws them.
                let faces = if use_records {
                    wires.clone()
                } else {
                    ResidentWires::new(Arc::clone(wires.ordinary_arc()))
                };
                projection.with_hidden_faces(&faces)
            } else {
                projection
            };
            let projection = Arc::new(projection);
            for wire in wires.iter() {
                let covered = records.as_ref().zip(wire.record_slot());
                match covered {
                    Some((records, slot)) => {
                        items.extend(self.plot_viewport_instance(
                            records,
                            slot,
                            wire.source_name(),
                            &projection,
                            decor,
                            &depths,
                            &mut owners,
                        ));
                    }
                    None => {
                        let copy = wire.wire();
                        let Some(mut out) = projection.project(&copy) else {
                            continue;
                        };
                        if !out.plot_visible {
                            continue;
                        }
                        self.decorate_plot_wire(&mut out, decor);
                        let draw_depth = wire_draw_depth(&out, &depths);
                        items.push(PlotWireItem::from(PlotWire {
                            wire: out,
                            draw_depth,
                        }));
                    }
                }
            }
        }
        items
    }

    /// The instance item for the copy of `wire` that record `(record, index)` covers, seen
    /// through `projection`. The copy is projected once here for the facts the writer sorts and
    /// selects by, and dropped; the writer projects it again when it reaches the item. `None`
    /// when the projection shows nothing of it, or the copy is not plotted.
    #[allow(clippy::too_many_arguments)]
    fn plot_viewport_instance(
        &self,
        records: &Arc<WireRecords>,
        (record_index, wire_index): (usize, usize),
        name: &str,
        projection: &Arc<ViewportProjection>,
        decor: PlotWireDecor,
        depths: &rustc_hash::FxHashMap<u64, [f32; 2]>,
        owners: &mut rustc_hash::FxHashMap<u64, Option<Arc<PlotOwner>>>,
    ) -> Option<PlotWireItem> {
        let record = records.records.get(record_index)?;
        let source = record.prototype.wires.get(wire_index)?;
        let handle = record.handle.value();
        let owner = owners
            .entry(handle)
            .or_insert_with(|| self.plot_owner_of(name).map(Arc::new))
            .clone();
        let mut out = {
            let _live = LiveWire::hold();
            let copy = record
                .wire_copy(wire_index)
                .expect("the prototype wire index is checked above");
            projection.project(&copy)?
        };
        if !out.plot_visible {
            return None;
        }
        decor.decorate(&mut out, owner.as_deref());
        let viewport = PlotViewportCopy {
            projection: Arc::clone(projection),
            aabb: out.aabb,
            has_fill: !out.fill_tris.is_empty(),
            has_text: !out.text_verts.is_empty() || !out.searchable_text.is_empty(),
            searchable_text: out.searchable_text.clone(),
            plot_viewport: out.plot_viewport,
        };
        let draw_depth = draw_depth_of(Some(handle), source, depths);
        PlotInstanceWire::for_viewport(
            Arc::clone(records),
            record_index,
            wire_index,
            draw_depth,
            owner,
            decor,
            viewport,
        )
        .map(PlotWireItem::Instance)
    }


    /// Model-space fills projected into every active paper viewport for vector
    /// plotting. The screen renderer projects these on the GPU; PDF generation
    /// needs the equivalent paper-space geometry explicitly.
    pub fn viewport_plot_fills(
        &self,
    ) -> (
        Vec<(WireModel, f32)>,
        Vec<HatchModel>,
        Vec<HatchModel>,
        Vec<crate::io::pdf_export::PlotImage>,
        Vec<String>,
    ) {
        use codec::entities::Viewport;
        use model::hatch_model::HatchPattern;

        if self.current_layout == "Model" {
            return (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
        }
        let paper_block = self.current_layout_block_handle();
        let model_block = self.model_space_block_handle();
        let (_, _, viewport_handles) = self.paper_viewport_handles();
        let viewports: Vec<&Viewport> = viewport_handles
            .iter()
            .filter_map(|handle| match self.document.get_entity(*handle) {
                Some(EntityType::Viewport(viewport))
                    if viewport.common.owner_handle == paper_block && viewport.status.is_on && !viewport.status.hide_plot =>
                {
                    Some(viewport)
                }
                _ => None,
            })
            .collect();

        let mut pattern_wires = Vec::new();
        let mut projected_hatches = Vec::new();
        let mut projected_wipeouts = Vec::new();
        let mut projected_images = Vec::new();
        let mut notices = Vec::new();

        for viewport in viewports {
            let Some(camera) = self.camera_for_viewport(viewport.common.handle) else {
                continue;
            };
            let view_right = camera.rotation * glam::Vec3::X;
            let view_up = camera.rotation * glam::Vec3::Y;
            let view_forward = camera.rotation * glam::Vec3::Z;
            let view_height = (camera.ortho_size() * 2.0) as f64;
            let viewport_scale = if view_height > 1e-9 {
                viewport.height / view_height
            } else {
                1.0
            };
            let center_x = viewport.center.x;
            let center_y = viewport.center.y;
            let half_w = viewport.width * 0.5;
            let half_h = viewport.height * 0.5;
            let outline = if crate::entities::viewport::is_clipped(viewport) {
                let ring = self
                    .clip_boundary_polygon(viewport.clip_boundary_handle, viewport.center.z as f32);
                match outline_clip::Outline::new(&ring) {
                    Some(outline) => Some(outline),
                    None => continue,
                }
            } else {
                None
            };
            // Convex pieces the fills are clipped against: the viewport
            // rectangle, or the triangles of a non-rectangular outline.
            let pieces = match &outline {
                Some(outline) => outline.pieces().to_vec(),
                None => outline_clip::rect_pieces(
                    center_x - half_w,
                    center_y - half_h,
                    center_x + half_w,
                    center_y + half_h,
                ),
            };
            let (xmin, ymin, xmax, ymax) = (
                (center_x - half_w) as f32,
                (center_y - half_h) as f32,
                (center_x + half_w) as f32,
                (center_y + half_h) as f32,
            );
            let perspective = viewport.status.perspective && viewport.lens_length > 1.0;
            let camera_distance = if perspective {
                (viewport.view_height * viewport.lens_length / 24.0).max(0.001)
            } else {
                0.0
            };
            let project_3d = |point: [f64; 3]| -> Option<[f32; 2]> {
                let delta = glam::DVec3::from(point) - camera.target;
                let u = delta.dot(view_right.as_dvec3());
                let v = delta.dot(view_up.as_dvec3());
                let factor = if perspective {
                    let depth = camera_distance - delta.dot(view_forward.as_dvec3());
                    if depth <= 0.001 {
                        return None;
                    }
                    camera_distance / depth
                } else {
                    1.0
                };
                Some([
                    (center_x + u * factor * viewport_scale) as f32,
                    (center_y + v * factor * viewport_scale) as f32,
                ])
            };
            let project = |x: f64, y: f64| project_3d([x, y, 0.0]);

            let frozen: rustc_hash::FxHashSet<Handle> =
                viewport.frozen_layers.iter().copied().collect();
            let mut viewport_clips = vec![vec![
                [xmin as f64, ymin as f64], [xmax as f64, ymin as f64],
                [xmax as f64, ymax as f64], [xmin as f64, ymax as f64],
            ]];
            if !self.images.is_empty() && crate::entities::viewport::is_clipped(viewport) {
                let boundary = self.clip_boundary_polygon(
                    viewport.clip_boundary_handle, viewport.center.z as f32);
                if boundary.len() >= 3 {
                    viewport_clips.push(boundary.iter().map(|p| [p[0] as f64, p[1] as f64]).collect());
                }
            }
            for mut plot in self.placed_images(model_block, Some(&frozen),
                self.viewport_scale_handle(viewport.common.handle),
                self.annotation_all_visible(), Some(viewport.common.handle), true)
            {
                let mut valid = true;
                let mut project_point = |high: &mut [f32; 3], low: &mut [f32; 3]| {
                    let point = std::array::from_fn(|i| high[i] as f64 + low[i] as f64);
                    if let Some([x, y]) = project_3d(point) {
                        *high = [x, y, 0.0];
                        *low = [0.0; 3];
                    } else {
                        valid = false;
                    }
                };
                for (high, low) in plot.image.corners.iter_mut().zip(&mut plot.image.corners_low) {
                    project_point(high, low);
                }
                for vertex in &mut plot.image.verts {
                    project_point(&mut vertex.pos, &mut vertex.pos_low);
                }
                for clip in &mut plot.clips {
                    for point in clip {
                        if let Some([x, y]) = project(point[0], point[1]) {
                            *point = [x as f64, y as f64];
                        } else {
                            valid = false;
                        }
                    }
                }
                if !valid {
                    continue;
                }
                if [(0, xmin, xmax), (1, ymin, ymax)].iter().any(|&(axis, min, max)| {
                    plot.image.verts.iter().all(|v| v.pos[axis] < min)
                        || plot.image.verts.iter().all(|v| v.pos[axis] > max)
                }) {
                    continue;
                }
                plot.clips.extend(viewport_clips.iter().cloned());
                projected_images.push(plot);
            }
            let hatches = self.plot_hatches_for_block(
                model_block,
                Some(&frozen),
                self.viewport_scale_handle(viewport.common.handle),
                self.annotation_all_visible(),
                true,
            );
            for mut hatch in hatches {
                hatch.plot_viewport = Some(viewport.common.handle);
                if matches!(&hatch.pattern, HatchPattern::Pattern(_)) {
                    let mut points = Vec::new();
                    let mut aabb = [
                        f32::INFINITY,
                        f32::INFINITY,
                        f32::NEG_INFINITY,
                        f32::NEG_INFINITY,
                    ];
                    let raster = hatch.pattern_raster_for_plot();
                    if raster.truncated {
                        notices.push(hatch.pattern_truncation_notice(raster.segments.len()));
                    }
                    for [a, b] in raster.segments {
                        let (Some(a), Some(b)) =
                            (project(a[0], a[1]), project(b[0], b[1]))
                        else {
                            continue;
                        };
                        let inside: Vec<([f32; 2], [f32; 2])> = match &outline {
                            Some(outline) => outline.clip_segment_f32(a, b),
                            None => cs_clip(a[0], a[1], b[0], b[1], xmin, ymin, xmax, ymax)
                                .map(|(ax, ay, bx, by)| vec![([ax, ay], [bx, by])])
                                .unwrap_or_default(),
                        };
                        for ([ax, ay], [bx, by]) in inside {
                            if !points.is_empty() {
                                points.push([f32::NAN, f32::NAN, f32::NAN]);
                            }
                            points.push([ax, ay, viewport.center.z as f32]);
                            points.push([bx, by, viewport.center.z as f32]);
                            aabb[0] = aabb[0].min(ax).min(bx);
                            aabb[1] = aabb[1].min(ay).min(by);
                            aabb[2] = aabb[2].max(ax).max(bx);
                            aabb[3] = aabb[3].max(ay).max(by);
                        }
                    }
                    if !points.is_empty() {
                        let mut wire = WireModel::solid(
                            "viewport_hatch_pattern".into(),
                            points,
                            hatch.color,
                            false,
                        );
                        wire.aci = hatch.aci;
                        wire.plot_style_name = hatch.plot_style_name.clone();
                        wire.plot_viewport = Some(viewport.common.handle);
                        wire.line_weight_px = hatch.line_weight_px;
                        wire.aabb = aabb;
                        pattern_wires.push((wire, hatch.draw_depth));
                    }
                    continue;
                }
                if let Some(hatch) = project_plot_fill(hatch, &project_3d, &pieces) {
                    projected_hatches.push(hatch);
                }
            }

            for mut wipeout in self.plot_wipeouts_for_block(
                model_block,
                Some(&frozen),
                self.viewport_scale_handle(viewport.common.handle),
                self.annotation_all_visible(),
                false,
            ) {
                wipeout.plot_viewport = Some(viewport.common.handle);
                if let Some(wipeout) = project_plot_fill(wipeout, &project_3d, &pieces) {
                    projected_wipeouts.push(wipeout);
                }
            }
        }

        (
            pattern_wires,
            projected_hatches,
            projected_wipeouts,
            projected_images,
            notices,
        )
    }

    /// A content viewport's clip boundary, projected into that viewport's
    /// render-target normalized device coords. Every content viewport goes
    /// through the same stencil path: a rectangular viewport contributes its
    /// own four corners (a full-target mask, since the render rectangle already
    /// clips the edges), a viewport with a `clip_boundary_handle` contributes
    /// that entity's tessellated outline. Returns empty only when the viewport
    /// is degenerate.
    ///
    /// `uo/vo/us/vs` are the visible-sub-rect crop the content camera applies
    /// (see `crop_view_proj`); the same crop is applied here so the boundary
    /// lines up with the content even when the viewport hangs off-canvas.
    pub(super) fn viewport_clip_boundary_ndc(
        &self,
        vp_handle: Handle,
        uo: f32,
        vo: f32,
        us: f32,
        vs: f32,
    ) -> Vec<[f32; 2]> {
        use codec::entities::Viewport;
        let Some(EntityType::Viewport(vp)) = self.document.get_entity(vp_handle) else {
            return vec![];
        };
        let vp: &Viewport = vp;
        let pcx = vp.center.x as f32;
        let pcy = vp.center.y as f32;
        let z = vp.center.z as f32;
        let hw = (vp.width / 2.0) as f32;
        let hh = (vp.height / 2.0) as f32;
        if hw.abs() < 1e-6 || hh.abs() < 1e-6 {
            return vec![];
        }
        let poly = if !crate::entities::viewport::is_clipped(vp) {
            // Rectangular viewport → its own four corners (paper coords). These
            // map to full-rect NDC [-1, 1], a no-op mask over a render target
            // that already clips to the rectangle, but it keeps rect and
            // non-rect viewports on one uniform stencil path.
            vec![
                [pcx - hw, pcy - hh, z],
                [pcx + hw, pcy - hh, z],
                [pcx + hw, pcy + hh, z],
                [pcx - hw, pcy + hh, z],
            ]
        } else {
            self.clip_boundary_polygon(vp.clip_boundary_handle, z)
        };
        if poly.len() < 3 {
            return vec![];
        }
        // Paper point → full-rectangle NDC ([-1, 1] across the viewport rect,
        // Y up, matching the content camera + `viewport_screen_rect`), then the
        // same crop the content camera uses to map its visible sub-rect back to
        // NDC [-1, 1].
        let us = us.max(1e-6);
        let vs = vs.max(1e-6);
        let sx = 1.0 / us;
        let sy = 1.0 / vs;
        let tx = (1.0 - 2.0 * uo - us) / us;
        let ty = -(1.0 - 2.0 * vo - vs) / vs;
        poly.iter()
            .map(|p| {
                let nx = (p[0] - pcx) / hw;
                let ny = (p[1] - pcy) / hh;
                [sx * nx + tx, sy * ny + ty]
            })
            .collect()
    }

    /// Tessellated outline of a non-rectangular viewport / XCLIP clip-boundary
    /// entity, in paper coordinates. Closed polylines are sampled directly
    /// because their normal tessellation is a `Contour`, not `Lines`.
    pub(crate) fn clip_boundary_polygon(&self, handle: Handle, z: f32) -> Vec<[f32; 3]> {
        clip_boundary_polygon_for_document(&self.document, handle, z)
    }
}

/// Chord error allowed in a clip boundary or AREA preview ring, as a fraction of
/// the curve's smaller radius (SC1-006). A 200-unit circle is held to 0.002 units,
/// and a 1000 x 10 ellipse to 0.0001 units at its ends.
const CLIP_CHORD_RATIO: f64 = 1e-5;

/// The most samples one turn of a clip curve may take. Only a radius far below a
/// display pixel reaches it.
const CLIP_MAX_SAMPLES_PER_TURN: f64 = 65_536.0;

/// The ring of the ellipse `center + cos t · major + sin t · minor` over one turn,
/// sampled so that no chord lies further than `CLIP_CHORD_RATIO` times the
/// ellipse's smaller radius from its arc. The step follows the curvature: long
/// where the curve is nearly straight, short at the ends of the major axis. A
/// circle is the ellipse with equal axes.
fn ellipse_clip_ring(center: [f64; 2], major: [f64; 2], minor: [f64; 2], z: f32) -> Vec<[f32; 3]> {
    use std::f64::consts::TAU;
    let a = major[0].hypot(major[1]);
    let b = minor[0].hypot(minor[1]);
    let point = |t: f64| {
        [
            (center[0] + t.cos() * major[0] + t.sin() * minor[0]) as f32,
            (center[1] + t.cos() * major[1] + t.sin() * minor[1]) as f32,
            z,
        ]
    };
    if !(a > 0.0 && b > 0.0 && a.is_finite() && b.is_finite()) {
        // No area: the ring is the degenerate curve, sampled as it always was.
        return (0..64).map(|i| point(i as f64 * TAU / 64.0)).collect();
    }
    let tol = CLIP_CHORD_RATIO * a.min(b);
    let speed = |t: f64| (a * a * t.sin().powi(2) + b * b * t.cos().powi(2)).sqrt();
    let radius = |t: f64| (a * a * t.sin().powi(2) + b * b * t.cos().powi(2)).powf(1.5) / (a * b);
    // Radians to the next sample: the chord over that step has sagitta `tol`.
    let step = |t: f64| (8.0 * radius(t) * tol).sqrt() / speed(t);
    let min_step = TAU / CLIP_MAX_SAMPLES_PER_TURN;
    let mut ring = Vec::new();
    let mut t = 0.0;
    while t < TAU {
        ring.push(point(t));
        // The curvature can drop inside a step, so the far end's step also limits it.
        let s = step(t).min(step(t + step(t)));
        t += s.max(min_step);
    }
    ring
}

/// The sample count of a clip arc of `sweep` radians: each chord's sagitta is at
/// most `CLIP_CHORD_RATIO` of the arc's own radius, whatever that radius is.
fn arc_clip_steps(sweep: f64) -> usize {
    let step = (8.0 * CLIP_CHORD_RATIO).sqrt();
    (sweep.abs() / step)
        .ceil()
        .clamp(1.0, CLIP_MAX_SAMPLES_PER_TURN) as usize
}

pub(crate) fn clip_boundary_polygon_for_document(
    document: &CadDocument,
    handle: Handle,
    z: f32,
) -> Vec<[f32; 3]> {
    let Some(entity) = document.get_entity(handle) else {
        return vec![];
    };
    // Circles and ellipses tessellate directly — their `to_render` returns a
    // parametric RenderObject (not `Lines`), so extracting a polygon there
    // would come back empty. Everything else (splines, polylines, …) reuses
    // the entity's own `Lines` tessellation.
    match entity {
        EntityType::Circle(c) => ellipse_clip_ring(
            [c.center.x, c.center.y],
            [c.radius, 0.0],
            [0.0, c.radius],
            z,
        ),
        EntityType::Ellipse(el) => {
            // major_axis = center → major endpoint; minor = perp(major) × ratio.
            let (mx, my) = (el.major_axis.x, el.major_axis.y);
            let r = el.minor_axis_ratio;
            ellipse_clip_ring([el.center.x, el.center.y], [mx, my], [-my * r, mx * r], z)
        }
        EntityType::LwPolyline(polyline) if polyline.is_closed => {
            let vertices: Vec<([f64; 2], f64)> = polyline
                .vertices
                .iter()
                .map(|vertex| {
                    (
                        [vertex.location.x, vertex.location.y],
                        vertex.bulge,
                    )
                })
                .collect();
            sample_polyline_clip_boundary(
                &vertices,
                polyline.elevation,
                (
                    polyline.normal.x,
                    polyline.normal.y,
                    polyline.normal.z,
                ),
                z,
            )
        }
        EntityType::Polyline2D(polyline) if polyline.is_closed() => {
            let vertices: Vec<([f64; 2], f64)> = polyline
                .vertices
                .iter()
                .map(|vertex| {
                    (
                        [vertex.location.x, vertex.location.y],
                        vertex.bulge,
                    )
                })
                .collect();
            sample_polyline_clip_boundary(
                &vertices,
                polyline.elevation,
                (
                    polyline.normal.x,
                    polyline.normal.y,
                    polyline.normal.z,
                ),
                z,
            )
        }
        EntityType::Polyline(polyline) if polyline.is_closed() => polyline
            .vertices
            .iter()
            .map(|vertex| {
                [
                    vertex.location.x as f32,
                    vertex.location.y as f32,
                    z,
                ]
            })
            .collect(),
        EntityType::Polyline3D(polyline) if polyline.flags.closed => polyline
            .vertices
            .iter()
            .map(|vertex| {
                [
                    vertex.position.x as f32,
                    vertex.position.y as f32,
                    z,
                ]
            })
            .collect(),
        // Anything else that draws as a plane curve — a circle, an ellipse, a
        // bulged polyline, a spline — is sampled through its own geometry,
        // which is where every entity's curve is defined once.
        _ => crate::entities::curve::entity_curve(entity)
            .map(|planar| crate::entities::curve::curve_points(&planar))
            .unwrap_or_default()
            .into_iter()
            .filter(|point| point[0].is_finite() && point[1].is_finite())
            .map(|point| [point[0] as f32, point[1] as f32, z])
            .collect(),
    }
}

fn sample_polyline_clip_boundary(
    vertices: &[([f64; 2], f64)],
    elevation: f64,
    normal: (f64, f64, f64),
    z: f32,
) -> Vec<[f32; 3]> {
    // Two vertices are a closed lens when either side bulges; the closing chord is
    // implicit, so the ring needs no third vertex.
    if vertices.len() < 2 {
        return Vec::new();
    }
    let to_wcs = |point: [f64; 2]| {
        crate::scene::view::transform::ocs_point_to_wcs(
            (point[0], point[1], elevation),
            normal,
        )
    };
    let mut output = Vec::new();
    let first = to_wcs(vertices[0].0);
    output.push([first.0 as f32, first.1 as f32, z]);
    for index in 0..vertices.len() {
        let (start, bulge) = vertices[index];
        let end_index = (index + 1) % vertices.len();
        let end = vertices[end_index].0;
        if let Some(arc) = crate::entities::common::BulgeArc::from_bulge(start, end, bulge) {
            let steps = arc_clip_steps(arc.sweep);
            for step in 1..=steps {
                if end_index == 0 && step == steps {
                    break;
                }
                let point = to_wcs(arc.sample(step as f64 / steps as f64));
                output.push([point.0 as f32, point.1 as f32, z]);
            }
        } else if end_index != 0 {
            let point = to_wcs(end);
            output.push([point.0 as f32, point.1 as f32, z]);
        }
    }
    output
}

/// Project one hatch or wipeout fill and clip it against the viewport clip
/// pieces (the rectangle, or the triangles of a non-rectangular outline). The
/// pieces are disjoint, so the clipped rings of all pieces are emitted as
/// sub-paths of one fill and paint without seams.
fn project_plot_fill<F>(
    mut fill: HatchModel,
    project: &F,
    pieces: &[Vec<[f64; 2]>],
) -> Option<HatchModel>
where
    F: Fn([f64; 3]) -> Option<[f32; 2]>,
{
    let mut output: Vec<[f32; 2]> = Vec::new();
    let mut ring: Vec<[f32; 2]> = Vec::new();
    let flush_ring = |ring: &mut Vec<[f32; 2]>, output: &mut Vec<[f32; 2]>| {
        if ring.len() < 3 {
            ring.clear();
            return;
        }
        if ring.first() == ring.last() {
            ring.pop();
        }
        let source: Vec<[f64; 2]> = ring
            .iter()
            .map(|p| [p[0] as f64, p[1] as f64])
            .collect();
        ring.clear();
        for piece in pieces {
            let clipped = outline_clip::clip_ring_to_convex(&source, piece);
            if clipped.len() < 3 {
                continue;
            }
            let mut piece_out: Vec<[f32; 2]> = clipped
                .iter()
                .map(|p| [p[0] as f32, p[1] as f32])
                .collect();
            if piece_out.first() != piece_out.last() {
                piece_out.push(piece_out[0]);
            }
            if !output.is_empty() {
                output.push([f32::NAN, f32::NAN]);
            }
            output.extend(piece_out);
        }
    };
    if let (Some(plane), Some(boundary)) = (fill.fill_plane, fill.fill_plane_boundary.as_deref()) {
        let plane = kernel::space::Plane::from_axes(
            plane.origin,
            plane.x_axis,
            plane.y_axis,
        );
        for &[x, y] in boundary {
            if x.is_nan() || y.is_nan() {
                flush_ring(&mut ring, &mut output);
                continue;
            }
            let point = plane.point_at([x, y]);
            if let Some(point) = project(point) {
                ring.push(point);
            }
        }
    } else {
        for &[x, y] in fill.boundary.iter() {
            if x.is_nan() || y.is_nan() {
                flush_ring(&mut ring, &mut output);
                continue;
            }
            if let Some(point) = project([
                fill.world_origin[0] + x as f64,
                fill.world_origin[1] + y as f64,
                0.0,
            ]) {
                ring.push(point);
            }
        }
    }
    flush_ring(&mut ring, &mut output);
    if output.is_empty() {
        return None;
    }
    fill.world_origin = [0.0, 0.0];
    fill.boundary = std::sync::Arc::new(output);
    fill.boundary_wcs = None;
    fill.fill_plane = None;
    fill.fill_plane_boundary = None;
    Some(fill)
}

// ── Paper boundary wire ────────────────────────────────────────────────────

// ── Cohen-Sutherland line clipping ───────────────────────────────────────

/// Clip a single segment (x0,y0)→(x1,y1) against the axis-aligned rectangle
/// [xmin,xmax]×[ymin,ymax].  Returns the clipped endpoints or `None` if the
/// segment is entirely outside.

fn cs_clip(
    mut x0: f32,
    mut y0: f32,
    mut x1: f32,
    mut y1: f32,
    xmin: f32,
    ymin: f32,
    xmax: f32,
    ymax: f32,
) -> Option<(f32, f32, f32, f32)> {
    const LEFT: u8 = 1;
    const RIGHT: u8 = 2;
    const BOTTOM: u8 = 4;
    const TOP: u8 = 8;

    let code = |x: f32, y: f32| -> u8 {
        let mut c = 0u8;
        if x < xmin {
            c |= LEFT;
        } else if x > xmax {
            c |= RIGHT;
        }
        if y < ymin {
            c |= BOTTOM;
        } else if y > ymax {
            c |= TOP;
        }
        c
    };

    let mut c0 = code(x0, y0);
    let mut c1 = code(x1, y1);

    loop {
        if c0 | c1 == 0 {
            return Some((x0, y0, x1, y1));
        }
        if c0 & c1 != 0 {
            return None;
        }
        let cout = if c0 != 0 { c0 } else { c1 };
        let (x, y);
        if cout & TOP != 0 {
            x = x0 + (x1 - x0) * (ymax - y0) / (y1 - y0);
            y = ymax;
        } else if cout & BOTTOM != 0 {
            x = x0 + (x1 - x0) * (ymin - y0) / (y1 - y0);
            y = ymin;
        } else if cout & RIGHT != 0 {
            y = y0 + (y1 - y0) * (xmax - x0) / (x1 - x0);
            x = xmax;
        } else {
            y = y0 + (y1 - y0) * (xmin - x0) / (x1 - x0);
            x = xmin;
        }
        if cout == c0 {
            x0 = x;
            y0 = y;
            c0 = code(x0, y0);
        } else {
            x1 = x;
            y1 = y;
            c1 = code(x1, y1);
        }
    }
}

/// Clip a projected polyline (NaN-separated segments) to the viewport rectangle.
/// Returns a new points vec with proper NaN separators at clip boundaries.
fn clip_polyline_to_rect(
    pts: &[[f32; 3]],
    stations: Option<&[f32]>,
    xmin: f32,
    ymin: f32,
    xmax: f32,
    ymax: f32,
    z: f32,
) -> (Vec<[f32; 3]>, Vec<f32>) {
    const NAN3: [f32; 3] = [f32::NAN, f32::NAN, f32::NAN];
    let mut result: Vec<[f32; 3]> = Vec::new();
    let mut result_stations = Vec::new();
    let mut i = 0;

    while i < pts.len() {
        // Skip NaN separators.
        if pts[i][0].is_nan() || pts[i][1].is_nan() {
            i += 1;
            continue;
        }
        // Gather contiguous run of finite points.
        let start = i;
        while i < pts.len() && pts[i][0].is_finite() && pts[i][1].is_finite() {
            i += 1;
        }
        let seg = &pts[start..i];
        if seg.len() < 2 {
            continue;
        }

        // Clip each edge and track pen state to insert NaN on lift.
        let mut pen_down = false;
        for j in 0..seg.len() - 1 {
            let [x0, y0, _] = seg[j];
            let [x1, y1, _] = seg[j + 1];
            match cs_clip(x0, y0, x1, y1, xmin, ymin, xmax, ymax) {
                None => {
                    pen_down = false;
                }
                Some((cx0, cy0, cx1, cy1)) => {
                    let parameter = |x: f32, y: f32| {
                        let dx = x1 - x0;
                        let dy = y1 - y0;
                        if dx.abs() >= dy.abs() && dx.abs() > 1e-12 {
                            (x - x0) / dx
                        } else if dy.abs() > 1e-12 {
                            (y - y0) / dy
                        } else {
                            0.0
                        }
                    };
                    let station = |t: f32| {
                        stations.map_or(0.0, |values| {
                            let start_station = values[start + j];
                            start_station
                                + (values[start + j + 1] - start_station) * t
                        })
                    };
                    if !pen_down {
                        if !result.is_empty() {
                            result.push(NAN3);
                            if stations.is_some() {
                                result_stations.push(0.0);
                            }
                        }
                        result.push([cx0, cy0, z]);
                        if stations.is_some() {
                            result_stations.push(station(parameter(cx0, cy0)));
                        }
                        pen_down = true;
                    } else if let Some(&[lx, ly, _]) = result.last() {
                        if (lx - cx0).abs() > 1e-4 || (ly - cy0).abs() > 1e-4 {
                            result.push(NAN3);
                            result.push([cx0, cy0, z]);
                            if stations.is_some() {
                                result_stations.push(0.0);
                                result_stations.push(station(parameter(cx0, cy0)));
                            }
                        }
                    }
                    result.push([cx1, cy1, z]);
                    if stations.is_some() {
                        result_stations.push(station(parameter(cx1, cy1)));
                    }
                    // If the exit point was clipped, lift pen.
                    if (cx1 - x1).abs() > 1e-4 || (cy1 - y1).abs() > 1e-4 {
                        pen_down = false;
                    }
                }
            }
        }
    }
    // Remove trailing NaN.
    while result
        .last()
        .map(|p: &[f32; 3]| p[0].is_nan())
        .unwrap_or(false)
    {
        result.pop();
        if stations.is_some() {
            result_stations.pop();
        }
    }
    (result, result_stations)
}

#[cfg(test)]
mod clip_ring_tests {
    use super::clip_boundary_polygon_for_document;
    use codec::entities::{Circle, Ellipse};
    use codec::types::Vector3;
    use codec::{CadDocument, EntityType};

    /// The worst distance from an edge midpoint of `ring` to the curve, given the
    /// distance from a point to the curve.
    fn worst_midpoint_error(ring: &[[f32; 3]], distance: impl Fn([f64; 2]) -> f64) -> f64 {
        let n = ring.len();
        (0..n)
            .map(|i| {
                let (p, q) = (ring[i], ring[(i + 1) % n]);
                let m = [
                    (p[0] as f64 + q[0] as f64) / 2.0,
                    (p[1] as f64 + q[1] as f64) / 2.0,
                ];
                distance(m)
            })
            .fold(0.0, f64::max)
    }

    /// SC1-006: a radius-200 circle clip has every edge midpoint within 0.01 of the
    /// circle, and the ring is sampled finer than the old 64 steps.
    #[test]
    fn a_circle_clip_of_radius_200_is_within_a_hundredth_of_its_curve() {
        let mut doc = CadDocument::new();
        let mut circle = Circle::new();
        circle.center = Vector3::new(0.0, 0.0, 0.0);
        circle.radius = 200.0;
        let handle = doc.add_entity(EntityType::Circle(circle)).unwrap();
        let ring = clip_boundary_polygon_for_document(&doc, handle, 0.0);
        assert!(
            ring.len() > 64,
            "the ring follows the tolerance: {}",
            ring.len()
        );
        let worst = worst_midpoint_error(&ring, |m| (m[0].hypot(m[1]) - 200.0).abs());
        assert!(worst < 0.01, "worst midpoint error {worst}");
    }

    /// SC1-006: a 1000 x 10 ellipse clip, whose ends are tightly curved, has every
    /// edge midpoint within 0.01 of the ellipse. The distance is the implicit form's
    /// first-order estimate, exact to well within the tolerance at these sizes.
    #[test]
    fn a_1000_by_10_ellipse_clip_is_within_a_hundredth_of_its_curve() {
        let mut doc = CadDocument::new();
        let mut ellipse = Ellipse::new();
        ellipse.center = Vector3::new(0.0, 0.0, 0.0);
        ellipse.major_axis = Vector3::new(1000.0, 0.0, 0.0);
        ellipse.minor_axis_ratio = 0.01;
        let handle = doc.add_entity(EntityType::Ellipse(ellipse)).unwrap();
        let ring = clip_boundary_polygon_for_document(&doc, handle, 0.0);
        let (a, b) = (1000.0_f64, 10.0_f64);
        let worst = worst_midpoint_error(&ring, |m| {
            let f = (m[0] / a).powi(2) + (m[1] / b).powi(2) - 1.0;
            f.abs() / (2.0 * m[0] / (a * a)).hypot(2.0 * m[1] / (b * b))
        });
        assert!(worst < 0.01, "worst midpoint error {worst}");
    }

    /// SC1-006: a closed polyline whose first edge is a bulged arc of radius 500 over
    /// a chord of 400 has every midpoint of its arc edges within 0.01 of that arc.
    /// The centre comes from the bulge alone: the sweep is 2·asin(0.4), and a
    /// positive bulge puts the centre on the left of the chord.
    #[test]
    fn a_bulged_arc_clip_of_radius_500_is_within_a_hundredth_of_its_arc() {
        use codec::entities::{LwPolyline, LwVertex};
        use codec::types::Vector2;
        let radius = 500.0_f64;
        let half_sweep = (200.0_f64 / radius).asin();
        let bulge = (half_sweep / 2.0).tan();
        let centre = [200.0_f64, radius * half_sweep.cos()];
        let mut doc = CadDocument::new();
        let mut polyline = LwPolyline::new();
        let mut first = LwVertex::new(Vector2::new(0.0, 0.0));
        first.bulge = bulge;
        polyline.vertices = vec![first, LwVertex::new(Vector2::new(400.0, 0.0))];
        polyline.is_closed = true;
        let handle = doc.add_entity(EntityType::LwPolyline(polyline)).unwrap();
        let ring = clip_boundary_polygon_for_document(&doc, handle, 0.0);
        let n = ring.len();
        let mut arc_edges = 0;
        let mut worst = 0.0_f64;
        for i in 0..n {
            let (p, q) = (ring[i], ring[(i + 1) % n]);
            let m = [
                (p[0] as f64 + q[0] as f64) / 2.0,
                (p[1] as f64 + q[1] as f64) / 2.0,
            ];
            // The closing chord's midpoint is 42 units inside the circle; the arc's
            // midpoints are within the sagitta of it.
            let off = (m[0] - centre[0]).hypot(m[1] - centre[1]) - radius;
            if off.abs() < 1.0 {
                arc_edges += 1;
                worst = worst.max(off.abs());
            }
        }
        assert!(
            arc_edges > 10,
            "the arc is sampled: {arc_edges} edges, {n} points"
        );
        assert!(worst < 0.01, "worst midpoint error {worst}");
    }
}
