// CPU-side hatch fill data. The kernel triangulates the boundary and the GPU
// evaluates the pattern inside that mesh.

use std::sync::Arc;

use kernel::geom2d::{
    Curve as KernelCurve, Line as KernelLine, Tolerance,
    Transform as KernelTransform, Vec2 as KernelVec2, XLine as KernelXLine,
};

pub const MAX_HATCH_BOUNDARY_VERTS: usize = 1024;

/// How near two crossings along a pattern line must be to count as one.
///
/// The boundary reaching here is already a chord approximation of the drawn
/// curves, so this only has to be finer than that sampling and coarser than
/// the rounding in it.
const CLIP_TOLERANCE_LINEAR: f64 = 1.0e-6;

/// One line family from a PAT-format hatch pattern.
///
/// Format mirrors the standard PAT line format:
///   `angle_deg, x0, y0, dx, dy [, dash1, dash2, ...]`
///
/// The perpendicular spacing between adjacent parallel lines is:
///   `| -dx * sin(angle) + dy * cos(angle) |`
#[derive(Clone, Debug)]
pub struct PatFamily {
    /// Line direction in degrees.
    pub angle_deg: f64,
    /// Origin of the first line in this family.
    pub x0: f64,
    pub y0: f64,
    /// Step vector to the next parallel line.
    pub dx: f64,
    pub dy: f64,
    /// Dash/gap sequence: positive = dash length, negative = gap length.
    /// Empty = solid (no dash pattern).
    pub dashes: Vec<f64>,
}

/// The standard gradient fill shapes. Spherical / Hemispherical run from the
/// boundary centre outward; the others run along `angle_deg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GradientKind {
    Linear,
    Cylinder,
    Spherical,
    Hemispherical,
    Curved,
}

impl GradientKind {
    /// User-facing gradient definitions in their standard persisted order.
    /// Inverted definitions are real named patterns rather than a separate
    /// property, so Properties and the draw command share this single list.
    pub const CHOICES: [(GradientKind, bool); 9] = [
        (GradientKind::Linear, false),
        (GradientKind::Cylinder, false),
        (GradientKind::Cylinder, true),
        (GradientKind::Spherical, false),
        (GradientKind::Hemispherical, false),
        (GradientKind::Curved, false),
        (GradientKind::Spherical, true),
        (GradientKind::Hemispherical, true),
        (GradientKind::Curved, true),
    ];

    /// Radial fills shade from the boundary centre outward.
    pub fn radial(self) -> bool {
        matches!(self, GradientKind::Spherical | GradientKind::Hemispherical)
    }

    pub fn choice_label(self, inverted: bool) -> &'static str {
        match (self, inverted) {
            (GradientKind::Linear, _) => "Linear",
            (GradientKind::Cylinder, false) => "Cylindrical",
            (GradientKind::Cylinder, true) => "Inverted cylindrical",
            (GradientKind::Spherical, false) => "Spherical",
            (GradientKind::Spherical, true) => "Inverted spherical",
            (GradientKind::Hemispherical, false) => "Hemispherical",
            (GradientKind::Hemispherical, true) => "Inverted hemispherical",
            (GradientKind::Curved, false) => "Curved",
            (GradientKind::Curved, true) => "Inverted curved",
        }
    }

    pub fn from_choice_label(label: &str) -> Option<(Self, bool)> {
        Self::CHOICES
            .iter()
            .copied()
            .find(|(kind, inverted)| kind.choice_label(*inverted).eq_ignore_ascii_case(label))
    }

    /// Parse the DXF gradient name (`LINEAR`, `INVCYLINDER`, …) into the kind
    /// plus its inverted flag. Unknown names read as Linear.
    pub fn from_name(name: &str) -> (Self, bool) {
        let n = name.trim().to_ascii_uppercase();
        let invert = n.starts_with("INV");
        let base = n.trim_start_matches("INV");
        let kind = if base.contains("CYL") {
            GradientKind::Cylinder
        } else if base.contains("HEMI") {
            GradientKind::Hemispherical
        } else if base.contains("SPHER") {
            GradientKind::Spherical
        } else if base.contains("CURV") {
            GradientKind::Curved
        } else {
            GradientKind::Linear
        };
        (kind, invert)
    }

    /// The DXF gradient name. Linear has no INV variant in the standard set —
    /// an inverted linear is persisted by swapping the colour stops instead.
    pub fn dxf_name(self, invert: bool) -> &'static str {
        match (self, invert) {
            (GradientKind::Linear, _) => "LINEAR",
            (GradientKind::Cylinder, false) => "CYLINDER",
            (GradientKind::Cylinder, true) => "INVCYLINDER",
            (GradientKind::Spherical, false) => "SPHERICAL",
            (GradientKind::Spherical, true) => "INVSPHERICAL",
            (GradientKind::Hemispherical, false) => "HEMISPHERICAL",
            (GradientKind::Hemispherical, true) => "INVHEMISPHERICAL",
            (GradientKind::Curved, false) => "CURVED",
            (GradientKind::Curved, true) => "INVCURVED",
        }
    }

    /// Shape selector for the GPU shader (`grad_kind` low bits).
    pub fn shader_kind(self) -> u32 {
        match self {
            GradientKind::Linear => 0,
            GradientKind::Cylinder => 1,
            GradientKind::Spherical => 2,
            GradientKind::Hemispherical => 3,
            GradientKind::Curved => 4,
        }
    }
}

pub(crate) fn plot_style_fill_pattern(style: u8) -> Option<HatchPattern> {
    let family = |angle_deg: f64, dx: f64, dy: f64, dashes: &[f64]| PatFamily {
        angle_deg,
        x0: 0.0,
        y0: 0.0,
        dx,
        dy,
        dashes: dashes.to_vec(),
    };
    let pattern = match style {
        64 => HatchPattern::Solid,
        65 => HatchPattern::Pattern(vec![
            family(0.0, 0.0, 2.0, &[2.0, -2.0]),
            family(90.0, 2.0, 0.0, &[2.0, -2.0]),
        ]),
        66 => HatchPattern::Pattern(vec![
            family(0.0, 0.0, 2.0, &[]),
            family(90.0, 2.0, 0.0, &[]),
        ]),
        67 => HatchPattern::Pattern(vec![
            family(45.0, 0.0, 2.0, &[]),
            family(135.0, 0.0, 2.0, &[]),
        ]),
        68 => HatchPattern::Pattern(vec![family(0.0, 0.0, 2.0, &[])]),
        69 => HatchPattern::Pattern(vec![family(135.0, 0.0, 2.0, &[])]),
        70 => HatchPattern::Pattern(vec![family(45.0, 0.0, 2.0, &[])]),
        71 => HatchPattern::Pattern(vec![family(0.0, 0.0, 2.0, &[0.0, -2.0])]),
        72 => HatchPattern::Pattern(vec![family(90.0, 2.0, 0.0, &[])]),
        _ => return None,
    };
    Some(pattern)
}

/// Hatch fill pattern.
#[derive(Clone, Debug)]
pub enum HatchPattern {
    /// Opaque solid fill.
    Solid,
    /// One or more line families (PAT format).
    Pattern(Vec<PatFamily>),
    /// Two-stop gradient from `color` to `color2`, shaped by `kind`; `invert`
    /// swaps the two stops.
    Gradient {
        angle_deg: f32,
        color2: [f32; 4],
        kind: GradientKind,
        invert: bool,
        /// 0 = centred, 1 = shifted towards the upper-left light source.
        shift: f32,
        /// A one-colour gradient's shade or tint (0 to 1) of colour 1; `color2` is that
        /// tint. `None` for a two-colour gradient.
        tint: Option<f32>,
    },
}

/// GPU-side separator between disconnected boundary sub-loops. A finite
/// magnitude sentinel instead of NaN: shaders detect it with a plain
/// `abs(x) < 1e29` compare, which every driver evaluates identically,
/// unlike NaN self-comparison (#386, #416). Boundary verts are local
/// (anchor-relative), so real coordinates never approach it.
pub const GPU_BOUNDARY_SEP: f32 = 1.0e30;

#[derive(Clone, Copy, Debug)]
pub struct FillPlane {
    pub origin: [f64; 3],
    pub x_axis: [f64; 3],
    pub y_axis: [f64; 3],
}

impl FillPlane {
    /// Whether the fill is evaluated on this plane rather than as the XY fill of
    /// its boundary (R1-001). A plane with normal Z at z = 0 keeps the XY fill, and
    /// so does one with degenerate axes.
    pub fn is_drawn_on_plane(&self) -> bool {
        let x = glam::DVec3::from_array(self.x_axis);
        let y = glam::DVec3::from_array(self.y_axis);
        let normal = x.cross(y);
        if !(normal.length() > 0.0) {
            return false;
        }
        let normal = normal.normalize();
        let plan = normal.x.hypot(normal.y) <= 1.0e-9;
        !(plan && self.origin[2] == 0.0)
    }

    /// A world XY delta as the plane-local delta that projects to it: the inverse of
    /// the XY projection the plane's boundary takes. An edge-on plane has no inverse,
    /// so the delta is returned as it is.
    pub fn plane_delta_from_xy(&self, delta: [f64; 2]) -> [f64; 2] {
        let (xx, xy) = (self.x_axis[0], self.x_axis[1]);
        let (yx, yy) = (self.y_axis[0], self.y_axis[1]);
        let determinant = xx * yy - yx * xy;
        if !(determinant.abs() > 1.0e-12) {
            return delta;
        }
        [
            (yy * delta[0] - yx * delta[1]) / determinant,
            (-xy * delta[0] + xx * delta[1]) / determinant,
        ]
    }
}

/// A hatched region defined by a closed polygon boundary.
#[derive(Clone, Debug)]
pub struct HatchModel {
    /// Recorded hatch origin in its fill plane, independent of intrinsic PAT line bases.
    pub pattern_origin: Option<[f64; 2]>,
    /// The point the pattern lines' base points are stored at, when the hatch's
    /// pattern lines pass through its origin (AutoCAD stores the origin there).
    /// `None` keeps the base the families are offset from the boundary anchor.
    pub pattern_base: Option<[f64; 2]>,
    /// The pattern is a custom `.pat` pattern, which the DXF writes as pattern type 2
    /// (Custom). A built-in or user-defined pattern is not.
    pub custom_pattern: bool,
    pub render_instance: Option<super::instance_model::RenderInstance>,
    /// World XY anchor (in the same offset-relative coordinate space as
    /// the rest of the scene — `world_offset` already subtracted, but
    /// kept at f64 precision). Boundary vertices are stored as f32
    /// offsets from this anchor so that:
    ///   1) hit-test / paper_canvas can still read small-magnitude f32
    ///      coords without precision loss from the f64 → f32 cast that
    ///      would otherwise happen at large drawing extents (UTM, etc.).
    ///   2) the GPU pipeline can pre-shift the quad in hatch-local
    ///      space (so the fragment shader's `xz` varying stays small)
    ///      and add `world_origin` back inside the view_proj multiply.
    /// Reconstruct WCS-relative coords as `(world_origin.x + v.x as f64,
    /// world_origin.y + v.y as f64)`.
    pub world_origin: [f64; 2],
    /// World-XY coordinates of the boundary polygon vertices, stored as
    /// f32 offsets from `world_origin`. NaN-NaN sentinels separate
    /// disconnected paths and must be preserved un-shifted by consumers.
    /// GPU uploads rewrite them to [`GPU_BOUNDARY_SEP`] — some drivers
    /// (Intel Mesa) fold the shader-side `x == x` NaN test to `true`
    /// under fast math, which turned separators into real vertices and
    /// bled fills outside their boundary (#386, #416).
    pub boundary: Arc<Vec<[f32; 2]>>,
    /// Exact absolute-WCS boundary in f64, set only by the draw commands so a
    /// typed boundary vertex is persisted without the f32 quantization the
    /// render-side `boundary` would incur (issue #311). `None` for hatches
    /// rebuilt from a DXF entity — `add_hatch` then reconstructs the persisted
    /// vertices from `boundary` + `world_origin` instead.
    pub boundary_wcs: Option<Arc<Vec<[f64; 2]>>>,
    /// Optional 3-D placement for planar fills.
    pub fill_plane: Option<FillPlane>,
    /// The boundary in plane-local f64 coordinates (NaN-separated rings), kept
    /// at full precision so the plane anchor and export are exact at large
    /// coordinates. Render paths narrow it to f32 locally.
    pub fill_plane_boundary: Option<Arc<Vec<[f64; 2]>>>,
    /// Per-ring DXF role, aligned with the NaN-separated boundary paths.
    pub boundary_exterior: Option<Arc<Vec<bool>>>,
    /// Source entity handles for each boundary ring.
    pub boundary_sources: Option<Arc<Vec<Vec<codec::Handle>>>>,
    /// Exact boundary paths retained for persistence and editing.
    pub boundary_paths: Option<Arc<Vec<codec::entities::BoundaryPath>>>,
    /// Island handling used by the persisted hatch entity.
    pub style: codec::entities::HatchStyleType,
    /// Fill pattern.
    pub pattern: HatchPattern,
    /// Catalog name for this pattern (e.g. "ANSI31", "SOLID", "LINEAR").
    /// Stored so `add_hatch()` can write the correct name to the DXF entity.
    pub name: String,
    /// RGBA color in [0,1].
    pub color: [f32; 4],
    /// Effective indexed color used by plot style tables; 0 means RGB/default.
    pub aci: u8,
    /// Effective display lineweight used by pattern strokes. PDF export converts
    /// this back to a physical thickness unless a plot style overrides it.
    pub line_weight_px: f32,
    /// Pattern rotation offset in radians (from DXF `pattern_angle`).
    /// Applied on top of each family's base angle at render time.
    pub angle_offset: f32,
    /// Pattern scale multiplier (from DXF `pattern_scale`).
    pub scale: f32,
    /// Normalized draw-order depth in (0,1); higher draws on top. Fed to the
    /// hatch pipeline as a small clip-z bias so this fill orders correctly
    /// against other entity types. 0.0 for transient/preview hatches.
    pub draw_depth: f32,
    /// The paper viewport this projected fill was clipped through, so plot
    /// output can apply that viewport's plot style table. `None` on the sheet.
    pub plot_viewport: Option<codec::Handle>,
    /// The plot style name the owning hatch plots with in named plot style
    /// mode (its ACAD_PLOTSTYLENAME entry, or its layer's when ByLayer).
    /// `None` when no name resolves, and in colour-dependent drawings; a
    /// named table then gives such a hatch its Normal entry.
    pub plot_style_name: Option<String>,
    /// The object whose selection tints this fill on screen: the hatch itself,
    /// or the outermost INSERT that draws it. The renderer tints it in place
    /// (no rebuild of the hatch batches) when that object is selected.
    pub selection_root: Option<codec::Handle>,
}

impl HatchModel {
    pub(crate) fn gradient_frame(
        &self,
        angle_deg: f32,
        shift: f32,
    ) -> Option<kernel::geom2d::GradientFrame> {
        let boundary: Vec<[f64; 2]> = self
            .boundary
            .iter()
            .filter(|point| point[0].is_finite() && point[1].is_finite())
            .map(|point| [point[0] as f64, point[1] as f64])
            .collect();
        kernel::geom2d::gradient_frame(
            &boundary,
            (angle_deg as f64).to_radians(),
            shift as f64,
            Tolerance::default(),
        )
    }

    /// Indexed local-space fill mesh with even-odd loop containment.
    ///
    /// `Err(points)` when the triangulation has more points than 32-bit indices
    /// can name. That mesh cannot be drawn whole, so the caller reports the
    /// hatch rather than drawing nothing.
    pub(crate) fn fill_mesh(&self) -> Result<(Vec<[f32; 2]>, Vec<u32>), usize> {
        let mut rings = Vec::new();
        let mut ring = Vec::new();
        for &[x, y] in self.boundary.iter() {
            if x.is_finite() && y.is_finite() {
                ring.push([x as f64, y as f64]);
            } else if ring.len() >= 3 {
                rings.push(std::mem::take(&mut ring));
            } else {
                ring.clear();
            }
        }
        if ring.len() >= 3 {
            rings.push(ring);
        }

        let (points, triangles) = kernel::geom2d::triangulate_rings(&rings);
        let point_count = points.len();
        let vertices: Vec<[f32; 2]> = points
            .into_iter()
            .map(|[x, y]| [x as f32, y as f32])
            .collect();
        let mut indices = Vec::with_capacity(triangles.len() * 3);
        for triangle in triangles {
            for index in triangle {
                let Ok(index) = u32::try_from(index) else {
                    return Err(point_count);
                };
                indices.push(index);
            }
        }
        Ok((vertices, indices))
    }

    /// The exact boundary of this hatch's paths as kernel curves in the XY frame its
    /// pattern lines are drawn in, with the box of those curves. The chord ring is that
    /// frame's projection of the fill plane, and a point (u, v) of the plane lands at
    /// `origin + u x_axis + v y_axis` there: an affine map, so each exact edge maps exactly
    /// (a circle becomes an ellipse, a line a line). `None` when the hatch has no paths,
    /// when the plane is edge-on to XY (its projection has no area, so the chord ring
    /// stays the clip), or when an edge does not convert.
    fn exact_clip_boundary(&self) -> Option<(Vec<KernelCurve>, [f64; 2], [f64; 2])> {
        let paths = self.boundary_paths.as_ref()?;
        let plane = self.fill_plane.as_ref()?;
        let determinant = plane.x_axis[0] * plane.y_axis[1] - plane.x_axis[1] * plane.y_axis[0];
        if !(determinant.abs() > 1.0e-12) {
            return None;
        }

        // Path coordinates are local to the fill plane; its origin is the drawing's XY offset.
        let projection = KernelTransform {
            x_axis: KernelVec2::new(plane.x_axis[0], plane.x_axis[1]),
            y_axis: KernelVec2::new(plane.y_axis[0], plane.y_axis[1]),
            origin: KernelVec2::new(plane.origin[0], plane.origin[1]),
        };
        let mut curves = Vec::new();
        for path in paths.iter() {
            for edge in &path.edges {
                let curve = crate::entities::hatch::edge_curve(edge)?;
                curves.extend(curve.transformed_pieces(&projection)?);
            }
        }
        if curves.is_empty() {
            return None;
        }
        let mut low = [f64::INFINITY; 2];
        let mut high = [f64::NEG_INFINITY; 2];
        for curve in &curves {
            let (lo, hi) = kernel::geom2d::analytic_curve_bounds(std::slice::from_ref(curve))?;
            for axis in 0..2 {
                low[axis] = low[axis].min(lo[axis]);
                high[axis] = high[axis].max(hi[axis]);
            }
        }
        Some((curves, low, high))
    }

    /// CPU-side rasteriser for `HatchPattern::Pattern` — produces the line
    /// segments inside the boundary so non-GPU consumers (PDF export,
    /// `paper_canvas`, print preview) can draw the actual pattern instead
    /// of just the outline.
    ///
    /// Coordinate frame: each emitted segment is absolute WCS in f64, i.e.
    /// `world_origin + boundary[i]` resolved. Solid / gradient hatches return an
    /// empty vec — callers fall back to their solid-fill path.
    ///
    /// The whole rasterisation is f64 because boundaries and family origins are
    /// resolved in absolute WCS. Narrowing them first at UTM magnitudes would
    /// quantise both the generated lines and the `edge − line` intersections.
    pub fn pattern_raster(&self) -> PatternRaster {
        self.pattern_raster_with_budget(None, PATTERN_BUDGET)
    }

    /// Plot variant of [`Self::pattern_raster`] that preserves PAT
    /// zero-length dash entries as coincident endpoints. The PDF exporter can
    /// then paint a round point; turning them into short segments here makes
    /// point-only patterns such as AR-CONC visibly look like tiny lines.
    pub(crate) fn pattern_raster_for_plot(&self) -> PatternRaster {
        self.pattern_raster_with_budget(Some(0.0), PATTERN_BUDGET)
    }

    /// The plot-report line for a pattern that a budget cut short. Callers that
    /// have a command-line channel show it; the rest log it through
    /// [`Self::report_truncated_pattern`].
    pub(crate) fn pattern_truncation_notice(&self, exported: usize) -> String {
        let name = self.name.as_str();
        let x = format!("{:.2}", self.world_origin[0]);
        let y = format!("{:.2}", self.world_origin[1]);
        crate::tf!(
            "Hatch \"{name}\" centred at ({x}, {y}): the pattern was cut short after {exported} line segments; the rest of its lines were not plotted.", name = name, x = x, y = y, exported = exported
        )
        .into_owned()
    }

    /// One log line for a hatch the GPU backends had to leave out, with the
    /// limit that stopped it. Nothing is drawn for it, so it must not vanish
    /// without this line.
    pub(crate) fn report_not_drawn(&self, reason: &str) {
        crate::scene::pipeline::report_gpu_line(&format!(
            "[hatch] fill \"{}\" centred at {:?} was not drawn: {reason}",
            self.name, self.world_origin
        ));
        crate::scene::pipeline::queue_refused_hatch_notice(
            crate::scene::pipeline::refused_hatch_notice(&self.name, self.world_origin, reason),
        );
    }

    /// One log line for a pattern cut short by its budget, for the paths that
    /// have no command-line channel (arrowheads, palette thumbnails).
    pub(crate) fn report_truncated_pattern(&self, exported: usize) {
        crate::scene::pipeline::report_gpu_line(&format!(
            "[hatch] pattern \"{}\" centred at {:?} was cut short after {exported} line segments; its remaining lines were not drawn",
            self.name, self.world_origin
        ));
    }

    /// The viewport's pattern raster under `budget`. A budget that cuts the walk
    /// short is logged and queued for the command line, the same notice the plot
    /// path shows, so a partly filled hatch is never trusted silently (PF1-014).
    pub(crate) fn pattern_raster_for_viewport(&self, budget: PatternBudget) -> PatternRaster {
        let raster = self.pattern_raster_with_budget(None, budget);
        if raster.truncated {
            self.report_truncated_pattern(raster.segments.len());
            crate::scene::pipeline::queue_draw_notice(
                self.pattern_truncation_notice(raster.segments.len()),
            );
        }
        raster
    }

    pub(crate) fn pattern_raster_with_budget(
        &self,
        plot_dot_length: Option<f64>,
        budget: PatternBudget,
    ) -> PatternRaster {
        let HatchPattern::Pattern(families) = &self.pattern else {
            return PatternRaster::complete(Vec::new());
        };
        if self.boundary.is_empty() || families.is_empty() {
            return PatternRaster::complete(Vec::new());
        }
        let ox = self.world_origin[0];
        let oy = self.world_origin[1];

        // ── Build edge list from boundary, splitting on NaN sentinels.
        //    Each sub-path is closed (last → first edge) so even-odd
        //    inside-tests work for islands / holes.
        let mut edges: Vec<([f64; 2], [f64; 2])> = Vec::new();
        let mut sub_start: Option<[f64; 2]> = None;
        let mut prev: Option<[f64; 2]> = None;
        for &[bx, by] in self.boundary.iter() {
            if bx.is_nan() || by.is_nan() {
                if let (Some(s), Some(p)) = (sub_start, prev) {
                    if (s[0] - p[0]).abs() > 1e-6 || (s[1] - p[1]).abs() > 1e-6 {
                        edges.push((p, s));
                    }
                }
                sub_start = None;
                prev = None;
                continue;
            }
            let pt = [bx as f64 + ox, by as f64 + oy];
            match (sub_start, prev) {
                (None, _) => {
                    sub_start = Some(pt);
                    prev = Some(pt);
                }
                (Some(_), Some(p)) => {
                    edges.push((p, pt));
                    prev = Some(pt);
                }
                _ => {}
            }
        }
        if let (Some(s), Some(p)) = (sub_start, prev) {
            if (s[0] - p[0]).abs() > 1e-6 || (s[1] - p[1]).abs() > 1e-6 {
                edges.push((p, s));
            }
        }
        if edges.is_empty() {
            return PatternRaster::complete(Vec::new());
        }
        // The clip boundary, built once for every pattern line to be clipped
        // against: the exact curves of the hatch's paths, so the lines stop on the drawn
        // curves. The chord ring only where no exact curve set exists.
        let clip_tolerance = Tolerance::new(CLIP_TOLERANCE_LINEAR);
        let (boundary, [min_x, min_y], [max_x, max_y]) = match self.exact_clip_boundary() {
            Some(exact) => exact,
            None => {
                // ── AABB of the chord ring in world coords.
                let mut low = [f64::INFINITY; 2];
                let mut high = [f64::NEG_INFINITY; 2];
                for &(a, b) in &edges {
                    for [x, y] in [a, b] {
                        low = [low[0].min(x), low[1].min(y)];
                        high = [high[0].max(x), high[1].max(y)];
                    }
                }
                let chords: Vec<KernelCurve> = edges
                    .iter()
                    .map(|(a, b)| KernelCurve::Line(KernelLine { start: *a, end: *b }))
                    .collect();
                (chords, low, high)
            }
        };
        // Binned once for every pattern line tested against the same loop
        // (PF1-013): a line visits only the boundary pieces it reaches.
        let clip_index = kernel::geom2d::containment::BoundaryIndex::new(&boundary, clip_tolerance);

        let scale = self.scale.max(1e-6) as f64;
        let angle_offset = self.angle_offset as f64;
        let mut segments: Vec<[[f64; 2]; 2]> = Vec::new();
        // Lines are indexed in i64 so a fine spacing far from the pattern origin
        // (UTM magnitudes) keeps every index exact; the work budget below is what
        // bounds the walk, never a clamp on the index range.
        let mut lines_visited = 0usize;
        let mut truncated = false;

        let cos_off = angle_offset.cos();
        let sin_off = angle_offset.sin();
        'families: for family in families {
            let angle = family.angle_deg.to_radians() + angle_offset;
            let cos_a = angle.cos();
            let sin_a = angle.sin();
            // PAT local frame: dx = along-line phase, dy = perpendicular
            // spacing. Lines step in world by k · (dx, dy)_local rotated
            // into the family's frame.
            let (fdx, fdy) = (family.dx, family.dy);
            let step_x = (fdx * cos_a - fdy * sin_a) * scale;
            let step_y = (fdx * sin_a + fdy * cos_a) * scale;
            let perp_x = -sin_a;
            let perp_y = cos_a;
            let step_perp = step_x * perp_x + step_y * perp_y;
            if step_perp.abs() < 1e-6 {
                continue; // degenerate spacing
            }

            // k range: project AABB corners onto perp direction relative
            // to the family's origin and divide by signed perp step. The
            // pattern origin is rotated by `angle_offset` and scaled —
            // same convention as the GPU shader, so PAT patterns whose
            // `x0/y0` are non-zero (e.g. brick offsets) line up with the
            // on-screen render.
            let (fx0, fy0) = (family.x0, family.y0);
            let origin = [
                ox + (fx0 * cos_off - fy0 * sin_off) * scale,
                oy + (fx0 * sin_off + fy0 * cos_off) * scale,
            ];
            let mut p_min = f64::INFINITY;
            let mut p_max = f64::NEG_INFINITY;
            for &[cx, cy] in &[
                [min_x, min_y],
                [max_x, min_y],
                [min_x, max_y],
                [max_x, max_y],
            ] {
                let p = (cx - origin[0]) * perp_x + (cy - origin[1]) * perp_y;
                p_min = p_min.min(p);
                p_max = p_max.max(p);
            }
            // Every line whose perpendicular offset falls inside the AABB, so the
            // family is clipped exactly. Saturating ops keep an extreme offset
            // (a boundary far beyond any real drawing) from overflowing; such a
            // range runs into the work budget and is reported.
            let mut k_lo = (p_min / step_perp).floor() as i64;
            let mut k_hi = (p_max / step_perp).ceil() as i64;
            if k_lo > k_hi {
                std::mem::swap(&mut k_lo, &mut k_hi);
            }
            k_lo = k_lo.saturating_sub(1);
            k_hi = k_hi.saturating_add(1);

            let period: f64 = family.dashes.iter().map(|d| d.abs()).sum::<f64>() * scale;
            let has_dashes = !family.dashes.is_empty() && period > 1e-6;

            for k in k_lo..=k_hi {
                if lines_visited >= budget.lines {
                    truncated = true;
                    break 'families;
                }
                lines_visited += 1;
                let kf = k as f64;
                let lx = origin[0] + kf * step_x;
                let ly = origin[1] + kf * step_y;

                // The stretches of this pattern line that fall inside the
                // boundary. The direction is a unit vector, so the kernel's
                // parameter is distance along the line — the same `t` the
                // dash walk below steps in.
                //
                // Each span is tested for containment rather than taken from
                // alternating crossings. A line that grazes a corner crosses
                // twice in one place, and an alternating walk inverts from
                // there on: the fill lands in the holes and the solid comes
                // out empty.
                let spans = clip_index.inside_spans(
                    &KernelCurve::XLine(KernelXLine {
                        base: [lx, ly],
                        direction: [cos_a, sin_a],
                    }),
                    clip_tolerance,
                );

                for span in spans {
                    let t0 = span[0];
                    let t1 = span[1];
                    if t1 - t0 < 1e-6 {
                        continue;
                    }
                    if !has_dashes {
                        let p0 = [lx + t0 * cos_a, ly + t0 * sin_a];
                        let p1 = [lx + t1 * cos_a, ly + t1 * sin_a];
                        if !push_within_budget(&mut segments, [p0, p1], budget.segments) {
                            truncated = true;
                            break 'families;
                        }
                    } else {
                        // Walk the dash sequence along this clipped span with
                        // absolute phase (so the pattern aligns across spans,
                        // matching the GPU shader). Positive entries are
                        // dashes, negative are gaps, and a zero-length entry is
                        // a round-capped point.
                        let n = family.dashes.len();
                        let dot_len = plot_dot_length
                            .unwrap_or_else(|| (period * 0.06).max(1e-3));
                        let phase = t0.rem_euclid(period);
                        // Start at the period boundary at or before t0; the
                        // span clip below drops anything before t0.
                        let mut seg_t = t0 - phase;
                        let mut idx = 0usize;
                        let max_iters = (((t1 - t0) / period).ceil() as usize + 2) * n + 8;
                        let mut iters = 0usize;
                        while seg_t < t1 && iters < max_iters {
                            let d = family.dashes[idx];
                            let dl = d.abs() * scale;
                            // The dash and dot emitters yield at most one
                            // segment each; a withheld one stops the walk.
                            let emitted: Option<[[f64; 2]; 2]> = if d > 0.0 {
                                let a = seg_t.max(t0);
                                let b = (seg_t + dl).min(t1);
                                (b > a).then(|| {
                                    [
                                        [lx + a * cos_a, ly + a * sin_a],
                                        [lx + b * cos_a, ly + b * sin_a],
                                    ]
                                })
                            } else if d == 0.0 && seg_t >= t0 - 1e-6 && seg_t <= t1 + 1e-6 {
                                if plot_dot_length == Some(0.0) {
                                    let point = [lx + seg_t * cos_a, ly + seg_t * sin_a];
                                    Some([point, point])
                                } else {
                                    let a = (seg_t - dot_len * 0.5).max(t0);
                                    let b = (seg_t + dot_len * 0.5).min(t1);
                                    (b > a).then(|| {
                                        [
                                            [lx + a * cos_a, ly + a * sin_a],
                                            [lx + b * cos_a, ly + b * sin_a],
                                        ]
                                    })
                                }
                            } else {
                                None
                            };
                            if let Some(segment) = emitted {
                                if !push_within_budget(&mut segments, segment, budget.segments) {
                                    truncated = true;
                                    break 'families;
                                }
                            }
                            seg_t += dl;
                            idx = (idx + 1) % n;
                            iters += 1;
                        }
                    }
                }
            }
        }
        PatternRaster { segments, truncated }
    }
}

/// Work limits for one CPU pattern rasterisation. They bound time and memory
/// for a pathological fill (a very fine pattern over a very large boundary);
/// a drawing at normal scale never reaches them. A rasterisation that does
/// reach one says so through [`PatternRaster::truncated`] instead of quietly
/// returning part of the pattern.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PatternBudget {
    /// Most line segments a single hatch may produce.
    pub segments: usize,
    /// Most pattern lines a single hatch may visit (clipped or not).
    pub lines: usize,
}

pub(crate) const PATTERN_BUDGET: PatternBudget = PatternBudget {
    segments: 1_000_000,
    lines: 2_000_000,
};

/// Appends one segment unless the segment budget is already full. `false` means
/// the segment was withheld, which is the only way a budget loses output.
fn push_within_budget(
    segments: &mut Vec<[[f64; 2]; 2]>,
    segment: [[f64; 2]; 2],
    limit: usize,
) -> bool {
    if segments.len() >= limit {
        return false;
    }
    segments.push(segment);
    true
}

/// The clipped pattern lines of one hatch, in absolute WCS f64.
#[derive(Clone, Debug, PartialEq)]
pub struct PatternRaster {
    pub segments: Vec<[[f64; 2]; 2]>,
    /// Set only when a [`PatternBudget`] stopped the walk with output left
    /// behind: a segment was withheld, or the line budget ended the walk with
    /// pattern lines still unvisited. `segments` then holds exactly the lines
    /// produced before the stop.
    pub truncated: bool,
}

impl PatternRaster {
    fn complete(segments: Vec<[[f64; 2]; 2]>) -> Self {
        Self {
            segments,
            truncated: false,
        }
    }
}

#[cfg(test)]
mod pattern_clip_tests {
    use super::*;
    use codec::entities::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, CircularArcEdge, Hatch};
    use codec::types::{Vector2, Vector3};
    use std::f64::consts::FRAC_PI_2;

    /// A patterned (ANSI31) hatch whose one loop is a circle of `radius` about its plane's origin,
    /// written as four quarter arcs as a drawing's HATCH stores it.
    fn circle_hatch(normal: Vector3, radius: f64) -> Hatch {
        let mut hatch = Hatch::new();
        hatch.normal = normal;
        hatch.is_solid = false;
        hatch.pattern.name = "ANSI31".to_string();
        let mut path = BoundaryPath::with_flags(BoundaryPathFlags::DEFAULT);
        for quarter in 0..4 {
            let start = quarter as f64 * FRAC_PI_2;
            path.edges.push(BoundaryEdge::CircularArc(CircularArcEdge {
                center: Vector2::new(0.0, 0.0),
                radius,
                start_angle: start,
                end_angle: start + FRAC_PI_2,
                counter_clockwise: true,
            }));
        }
        hatch.paths.push(path);
        hatch
    }

    /// Every pattern line end is on the exact circle, measured in the plane's own frame: the
    /// raster is in XY, where a plane point `(u, v)` lies at `origin + u x_axis + v y_axis`, so each
    /// end is mapped back and its distance from the plane origin must be `radius` to `1e-9 * radius`.
    fn assert_ends_on_circle(raster: &PatternRaster, normal: Vector3, radius: f64) {
        assert!(!raster.segments.is_empty(), "the pattern draws lines");
        let plane = crate::entities::curve::ocs_plane(normal, 0.0);
        let (a, b) = ([plane.x_axis[0], plane.x_axis[1]], [plane.y_axis[0], plane.y_axis[1]]);
        let det = a[0] * b[1] - b[0] * a[1];
        for [start, end] in &raster.segments {
            for point in [start, end] {
                let dx = point[0] - plane.origin[0];
                let dy = point[1] - plane.origin[1];
                let u = (dx * b[1] - b[0] * dy) / det;
                let v = (a[0] * dy - dx * a[1]) / det;
                let distance = u.hypot(v);
                assert!(
                    (distance - radius).abs() <= 1.0e-9 * radius,
                    "pattern end {point:?} is {distance} from the plane origin, not {radius}"
                );
            }
        }
    }

    // D2-013: on a tilted plane the pattern lines stop on the exact circle, not on its chord ring
    // (which sags up to 1e-5 of the extent, about 0.02 units for this circle).
    #[test]
    fn pattern_ends_lie_on_the_exact_circle_on_a_tilted_plane() {
        const RADIUS: f64 = 1000.0;
        let normal = Vector3::new(0.0, 0.6, 0.8);
        let hatch = circle_hatch(normal, RADIUS);
        let model = crate::scene::Scene::hatch_model_from_dxf(&hatch, [1.0; 4])
            .expect("a hatch model");
        assert_ends_on_circle(&model.pattern_raster(), normal, RADIUS);
    }

    // The plotted pattern of a 1000-unit circle loop stops on the exact circle too.
    #[test]
    fn plotted_pattern_ends_lie_on_the_exact_circle() {
        const RADIUS: f64 = 1000.0;
        let normal = Vector3::new(0.0, 0.0, 1.0);
        let hatch = circle_hatch(normal, RADIUS);
        let model = crate::scene::Scene::hatch_model_from_dxf(&hatch, [1.0; 4])
            .expect("a hatch model");
        assert_ends_on_circle(&model.pattern_raster_for_plot(), normal, RADIUS);
    }
}
