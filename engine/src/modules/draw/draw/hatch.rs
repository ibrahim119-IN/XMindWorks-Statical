// Hatch, gradient, and boundary commands.

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::entities::hatch::island_style_fills;
use crate::modules::IconKind;
use crate::scene::model::hatch_model::{GradientKind, HatchModel, HatchPattern, PatFamily};
use crate::scene::model::hatch_patterns::{self, PatternEntry};
use crate::scene::model::wire_model::WireModel;
use codec::Handle;
use kernel::geom2d::{contains, ring_nesting_depths, signed_area, Curve, Line, Tolerance};
use glam::DVec3;
use crate::t;

pub mod panel;

// ── Icons ──────────────────────────────────────────────────────────────────

const ICON_HATCH: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/hatch/hatch_lines_home.svg"
));
const ICON_GRADIENT: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/hatch/hatch_gradient_home.svg"
));
const ICON_BOUNDARY: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/hatch/hatch_boundary.svg"
));

// ── Dropdown metadata ──────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "HATCH";
pub const ICON: IconKind = ICON_HATCH;

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    ("HATCH", "Hatch", ICON_HATCH),
    ("GRADIENT", "Gradient", ICON_GRADIENT),
    ("BOUNDARY", "Boundary", ICON_BOUNDARY),
];

/// The closed outlines a pick or a selection is resolved against, indexed once
/// per command run. Each outline's box, area, nesting parent and depth come from
/// its polygon. Its exact loop, traced back to the source curves, is built the
/// first time a pick tests it, so containment is judged on the true boundary.
pub(crate) struct OutlineIndex {
    outlines: Vec<Vec<[f64; 2]>>,
    boxes: Vec<([f64; 2], [f64; 2])>,
    areas: Vec<f64>,
    children: Vec<Vec<usize>>,
    depths: Vec<usize>,
    loops: std::cell::RefCell<Vec<Option<Vec<Curve>>>>,
}

/// Slack for box tests, so a point on an outline's edge is still inside its box.
const BOX_SLACK: f64 = 1.0e-6;

impl OutlineIndex {
    pub(crate) fn new(outlines: Vec<Vec<[f64; 2]>>) -> Self {
        let boxes: Vec<_> = outlines.iter().map(|outline| outline_box(outline)).collect();
        let areas: Vec<f64> = outlines
            .iter()
            .map(|outline| signed_area(outline).abs())
            .collect();
        // The chord loops are judged by the kernel containment the picks use, so
        // nesting is one answer for the fill and for a pick (DU1-005).
        let loops: Vec<Vec<Curve>> = outlines.iter().map(|outline| chord_loop(outline)).collect();
        // The innermost outline around an outline's first vertex is its parent.
        let parents: Vec<Option<usize>> = (0..outlines.len())
            .map(|inner| {
                let seed = outlines[inner].first().copied()?;
                (0..outlines.len())
                    .filter(|&outer| {
                        areas[outer] > areas[inner]
                            && box_within(boxes[inner], boxes[outer])
                            && contains(&loops[outer], seed, Tolerance::new(1.0e-6))
                    })
                    .min_by(|&a, &b| areas[a].total_cmp(&areas[b]))
            })
            .collect();
        let mut children = vec![Vec::new(); outlines.len()];
        for (inner, parent) in parents.iter().enumerate() {
            if let Some(outer) = *parent {
                children[outer].push(inner);
            }
        }
        let depths = (0..outlines.len())
            .map(|index| {
                let mut depth = 0;
                let mut current = parents[index];
                while let Some(outer) = current {
                    depth += 1;
                    current = parents[outer];
                }
                depth
            })
            .collect();
        let loops = std::cell::RefCell::new(vec![None; outlines.len()]);
        Self {
            outlines,
            boxes,
            areas,
            children,
            depths,
            loops,
        }
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.outlines.is_empty()
    }

    /// The innermost outline that contains `point`. `None` when no outline does.
    fn innermost_at(
        &self,
        sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        point: [f64; 2],
    ) -> Option<usize> {
        let mut hit: Option<usize> = None;
        for index in 0..self.outlines.len() {
            if !point_in_box(point, self.boxes[index]) || !self.encloses(index, point, sources) {
                continue;
            }
            if hit.map_or(true, |best| self.areas[index] < self.areas[best]) {
                hit = Some(index);
            }
        }
        hit
    }

    /// The loops a pick at `point` makes: the innermost outline that contains it
    /// and every outline nested inside that, whatever the island style. The style
    /// decides which of them fill, so the hatch keeps all of them.
    pub(crate) fn picked_loops(
        &self,
        sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        point: [f64; 2],
    ) -> Option<Vec<Vec<[f64; 2]>>> {
        let outer = self.innermost_at(sources, point)?;
        let mut kept = vec![outer];
        kept.extend(self.descendants(outer));
        Some(
            kept.into_iter()
                .map(|index| self.outlines[index].clone())
                .collect(),
        )
    }

    /// The outline a pick at `point` makes when island detection is off: the
    /// innermost outline that contains the point, with no island in it.
    pub(crate) fn picked_outer(
        &self,
        sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        point: [f64; 2],
    ) -> Option<Vec<Vec<[f64; 2]>>> {
        let outer = self.innermost_at(sources, point)?;
        Some(vec![self.outlines[outer].clone()])
    }

    /// The regions of a selection when island detection is off: each outermost
    /// outline alone, so no loop nested in it is an island.
    pub(crate) fn outer_regions(&self) -> Vec<Vec<Vec<[f64; 2]>>> {
        (0..self.outlines.len())
            .filter(|&index| self.depths[index] == 0)
            .map(|index| vec![self.outlines[index].clone()])
            .collect()
    }

    /// The fill a pick at `point` makes under `style`: the innermost outline that
    /// contains the point, with the islands that island detection keeps inside
    /// it. Normal keeps every island at any depth, Outer only the islands directly
    /// inside the outermost outline, and Ignore none. `None` when no outline
    /// contains the point. BOUNDARY reads its regions this way.
    pub(crate) fn picked_rings(
        &self,
        sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        point: [f64; 2],
        style: codec::entities::HatchStyleType,
    ) -> Option<Vec<Vec<[f64; 2]>>> {
        let outer = self.innermost_at(sources, point)?;
        let mut kept = vec![outer];
        match style {
            codec::entities::HatchStyleType::Normal => kept.extend(self.descendants(outer)),
            codec::entities::HatchStyleType::Outer => {
                kept.extend(self.children[outer].iter().copied())
            }
            codec::entities::HatchStyleType::Ignore => {}
        }
        Some(
            kept.into_iter()
                .map(|index| self.outlines[index].clone())
                .collect(),
        )
    }

    /// The regions a selection makes under `style`, each one hatch when the
    /// selection is separated. Normal makes a region of every outline at an even
    /// depth with the islands directly inside it, so each island is its own
    /// region. Outer and Ignore make a region of each outermost outline with every
    /// loop nested in it: the style decides which of those loops fill.
    pub(crate) fn island_regions(
        &self,
        style: codec::entities::HatchStyleType,
    ) -> Vec<Vec<Vec<[f64; 2]>>> {
        (0..self.outlines.len())
            .filter(|&index| match style {
                codec::entities::HatchStyleType::Normal => self.depths[index] % 2 == 0,
                codec::entities::HatchStyleType::Outer
                | codec::entities::HatchStyleType::Ignore => self.depths[index] == 0,
            })
            .map(|index| {
                let islands = match style {
                    codec::entities::HatchStyleType::Normal => self.children[index].clone(),
                    codec::entities::HatchStyleType::Outer
                    | codec::entities::HatchStyleType::Ignore => self.descendants(index),
                };
                let mut region = vec![self.outlines[index].clone()];
                region.extend(islands.into_iter().map(|child| self.outlines[child].clone()));
                region
            })
            .collect()
    }

    /// Every outline nested inside `outer`, at any depth, in index order.
    fn descendants(&self, outer: usize) -> Vec<usize> {
        let mut found = Vec::new();
        let mut pending = self.children[outer].clone();
        while let Some(index) = pending.pop() {
            found.push(index);
            pending.extend(self.children[index].iter().copied());
        }
        found.sort_unstable();
        found
    }

    fn encloses(
        &self,
        index: usize,
        point: [f64; 2],
        sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
    ) -> bool {
        let mut loops = self.loops.borrow_mut();
        let slot = loops[index].get_or_insert_with(|| {
            exact_loop(&self.outlines[index], sources)
                .unwrap_or_else(|| chord_loop(&self.outlines[index]))
        });
        contains(slot, point, Tolerance::new(1.0e-6))
    }
}

/// The exact boundary of one outline, traced back to the source curves that drew
/// it. `None` when the outline cannot be traced to them.
fn exact_loop(
    outline: &Vec<[f64; 2]>,
    sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
) -> Option<Vec<Curve>> {
    // Only the traced edges are read here, so the outline's nesting is not needed.
    let paths = crate::scene::exact_hatch_paths(
        std::slice::from_ref(outline),
        &[usize::MAX],
        sources,
        1.0e-6,
    );
    let [path] = paths.as_slice() else {
        return None;
    };
    path.edges
        .iter()
        .map(crate::entities::hatch::edge_curve)
        .collect()
}

/// The straight-edged loop of an outline, for an outline that has no source.
fn chord_loop(outline: &[[f64; 2]]) -> Vec<Curve> {
    outline
        .iter()
        .copied()
        .zip(outline.iter().copied().cycle().skip(1))
        .take(outline.len())
        .map(|(start, end)| Curve::Line(Line { start, end }))
        .collect()
}

fn outline_box(outline: &[[f64; 2]]) -> ([f64; 2], [f64; 2]) {
    outline.iter().fold(
        ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]),
        |(low, high), point| {
            (
                [low[0].min(point[0]), low[1].min(point[1])],
                [high[0].max(point[0]), high[1].max(point[1])],
            )
        },
    )
}

fn point_in_box(point: [f64; 2], bounds: ([f64; 2], [f64; 2])) -> bool {
    (0..2).all(|axis| {
        point[axis] >= bounds.0[axis] - BOX_SLACK && point[axis] <= bounds.1[axis] + BOX_SLACK
    })
}

fn box_within(inner: ([f64; 2], [f64; 2]), outer: ([f64; 2], [f64; 2])) -> bool {
    (0..2).all(|axis| inner.0[axis] >= outer.0[axis] && inner.1[axis] <= outer.1[axis])
}

/// The exact per-ring data a hatch model carries, built once for one set of rings.
struct RingGeometry {
    rings: Vec<Vec<[f64; 2]>>,
    /// Each ring's nesting depth among the rings (0 for an outer loop).
    depths: Vec<usize>,
    sources: std::sync::Arc<Vec<Vec<Handle>>>,
    paths: std::sync::Arc<Vec<codec::entities::BoundaryPath>>,
}

/// The geometry of `rings`, from `cache` when it holds the same rings. Hover
/// previews and the commit both read it, so the preview is the committed hatch.
fn cached_ring_geometry(
    cache: &std::cell::RefCell<Option<std::sync::Arc<RingGeometry>>>,
    rings: &[Vec<[f64; 2]>],
    sources: &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
) -> std::sync::Arc<RingGeometry> {
    if let Some(found) = cache.borrow().as_ref() {
        if found.rings == rings {
            return std::sync::Arc::clone(found);
        }
    }
    let depths = ring_nesting_depths(rings);
    // One scan of the drawing serves every ring of this region change.
    let scan = crate::scene::SourceScan::new(sources);
    let ring_sources = rings
        .iter()
        .map(|ring| scan.ring_source_handles(ring))
        .collect();
    let paths = crate::scene::exact_hatch_paths_scanned(rings, &depths, &scan, 1.0e-6);
    let geometry = std::sync::Arc::new(RingGeometry {
        rings: rings.to_vec(),
        depths,
        sources: std::sync::Arc::new(ring_sources),
        paths: std::sync::Arc::new(paths),
    });
    *cache.borrow_mut() = Some(std::sync::Arc::clone(&geometry));
    geometry
}

/// The drawing variable that holds the island detection style HATCH remembers.
const HATCH_ISLAND_VARIABLE: &str = "HPISLANDSTYLE";

/// The island detection style the drawing remembers for HATCH. Normal when none
/// is stored.
pub(crate) fn remembered_island_style(
    document: &codec::CadDocument,
) -> codec::entities::HatchStyleType {
    match document.drawing_variable(HATCH_ISLAND_VARIABLE) {
        Some("Outer") => codec::entities::HatchStyleType::Outer,
        Some("Ignore") => codec::entities::HatchStyleType::Ignore,
        _ => codec::entities::HatchStyleType::Normal,
    }
}

/// Stores the island detection style the drawing remembers for HATCH.
pub(crate) fn set_remembered_island_style(
    document: &mut codec::CadDocument,
    style: codec::entities::HatchStyleType,
) {
    let name = match style {
        codec::entities::HatchStyleType::Normal => "Normal",
        codec::entities::HatchStyleType::Outer => "Outer",
        codec::entities::HatchStyleType::Ignore => "Ignore",
    };
    crate::io::set_drawing_variable(document, HATCH_ISLAND_VARIABLE, name);
}

/// Stores a family's pattern offset `total` (pattern units, from the boundary
/// anchor) as the smallest equivalent offset. Moving a family's base by one step
/// of the family (its perpendicular spacing, with the stagger along the line)
/// draws the same lines, and a dashed family repeats every dash period along its
/// line; a solid family does not depend on where it sits along its own lines.
/// Reducing keeps the f32 offset small when the pattern origin lies far from the
/// anchor, so the pattern stays exact at large coordinates.
fn reduce_family_offset(family: &mut PatFamily, total: [f64; 2]) {
    let angle = family.angle_deg.to_radians();
    let (sin, cos) = angle.sin_cos();
    let along = [cos, sin];
    let across = [-sin, cos];
    let (step_along, step_across) = (family.dx, family.dy);
    let mut w = total;
    if step_across.abs() > 1.0e-12 {
        let lines = ((w[0] * across[0] + w[1] * across[1]) / step_across).round();
        for axis in 0..2 {
            w[axis] -= lines * (step_along * along[axis] + step_across * across[axis]);
        }
    }
    let period: f64 = family.dashes.iter().map(|dash| dash.abs()).sum();
    let position = w[0] * along[0] + w[1] * along[1];
    let shift = if period > 1.0e-12 {
        (position / period).round() * period
    } else {
        position
    };
    for axis in 0..2 {
        w[axis] -= shift * along[axis];
    }
    family.x0 = w[0];
    family.y0 = w[1];
}

/// Pack one or more rings (outer boundary + optional holes) into the Hatch
/// model storage: the `boundary` f32 ring list (NaN-separated) plus the exact
/// `boundary_wcs` (NaN-separated) used for persistence. The first vertex of the
/// first ring anchors the shared origin.
fn pack_rings(rings: &[Vec<[f64; 2]>]) -> (Vec<[f32; 2]>, [f64; 2], Vec<[f64; 2]>) {
    let mut wcs: Vec<[f64; 2]> = Vec::new();
    let mut first = true;
    for ring in rings {
        if !first {
            wcs.push([f64::NAN, f64::NAN]);
        }
        first = false;
        wcs.extend(ring.iter().copied());
    }
    let (rel, origin) = rte_boundary(wcs.iter().map(|&[x, y]| (x, y)));
    (rel, origin, wcs)
}

/// Store boundary points as precise-origin-relative offsets.
fn rte_boundary(pts: impl Iterator<Item = (f64, f64)>) -> (Vec<[f32; 2]>, [f64; 2]) {
    let pts: Vec<(f64, f64)> = pts.collect();
    let Some(&(ox, oy)) = pts.first() else {
        return (vec![], [0.0; 2]);
    };
    let rel = pts
        .iter()
        .map(|&(x, y)| [(x - ox) as f32, (y - oy) as f32])
        .collect();
    (rel, [ox, oy])
}

// ── HATCH command ──────────────────────────────────────────────────────────

/// Where the command is: the top prompt (`Pick`), or the prompt of one of the
/// options AutoCAD's -HATCH opens from it. The one-line script forms (`P name`,
/// `Y style`, `G tolerance`) act from `Pick` and stay there.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Step {
    Pick,
    PatternName,
    PatternScale,
    PatternAngle,
    UserAngle,
    UserSpacing,
    UserDouble,
    Advanced,
    BoundarySet,
    Retain,
    IslandDetection,
    RayCasting,
    Style,
    Associativity,
    Gap,
    Separate,
    RetainPolyline,
    Origin,
    OriginPoint,
    OriginExtents,
    StoreOrigin,
    RemoveBoundaries,
    DrawOrder,
    Colour,
    ColourRgb,
    Background,
    BackgroundRgb,
    Layer,
    Transparency,
    Annotative,
    InheritOrigin,
    GradientName,
    GradientColour1,
    GradientColour2,
    GradientRgb1,
    GradientRgb2,
    GradientTint,
    GradientAngle,
    /// The second point of a two-point gradient angle, after the first point at the angle prompt.
    GradientAngleSecond,
    GradientCentre,
}

/// AutoCAD's HPDRAWORDER: where a HATCH sits in the draw order against its
/// boundary. The codes are AutoCAD's: 0 to 4, and 3 (behind the boundary) is the
/// default.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HatchDrawOrder {
    NotAssigned,
    SendToBack,
    BringToFront,
    BehindBoundary,
    InFrontOfBoundary,
}

impl HatchDrawOrder {
    /// The HPDRAWORDER code of this order.
    pub fn code(self) -> u8 {
        match self {
            Self::NotAssigned => 0,
            Self::SendToBack => 1,
            Self::BringToFront => 2,
            Self::BehindBoundary => 3,
            Self::InFrontOfBoundary => 4,
        }
    }

    /// The order a stored HPDRAWORDER code names; `None` for anything else.
    pub fn from_code(text: &str) -> Option<Self> {
        match text.trim() {
            "0" => Some(Self::NotAssigned),
            "1" => Some(Self::SendToBack),
            "2" => Some(Self::BringToFront),
            "3" => Some(Self::BehindBoundary),
            "4" => Some(Self::InFrontOfBoundary),
            _ => None,
        }
    }

    /// The name the prompt shows as the current value.
    pub(crate) fn label(self) -> String {
        match self {
            Self::NotAssigned => t!("Do not assign").into_owned(),
            Self::SendToBack => t!("Send to back").into_owned(),
            Self::BringToFront => t!("Bring to front").into_owned(),
            Self::BehindBoundary => t!("Send behind boundary").into_owned(),
            Self::InFrontOfBoundary => t!("Bring in front of boundary").into_owned(),
        }
    }
}

/// What HATCH's transparency option sets: ByLayer, ByBlock, or a percentage from 0 to
/// 90 (0 is opaque).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HatchTransparency {
    ByLayer,
    ByBlock,
    Percent(f64),
}

impl HatchTransparency {
    /// The transparency the hatch entity takes.
    fn transparency(self) -> codec::types::Transparency {
        match self {
            Self::ByLayer => codec::types::Transparency::ByLayer,
            Self::ByBlock => codec::types::Transparency::ByBlock,
            Self::Percent(percent) => codec::types::Transparency::from_percent(percent / 100.0),
        }
    }

    /// The word the prompt shows and the drawing variable stores.
    fn label(self) -> String {
        match self {
            Self::ByLayer => t!("ByLayer").into_owned(),
            Self::ByBlock => t!("ByBlock").into_owned(),
            Self::Percent(percent) => percent.to_string(),
        }
    }
}

/// The appearance a HATCH is created with: the layer, colour, transparency and
/// background its options give, and its draw order against its boundary.
#[derive(Clone, Debug, PartialEq)]
pub struct HatchStyle {
    pub layer: String,
    pub color: codec::types::Color,
    pub transparency: codec::types::Transparency,
    pub background: Option<codec::types::Color>,
    pub draw_order: HatchDrawOrder,
    pub annotative: bool,
}

/// The properties a HATCH inherits from an existing hatch: the one selected when HATCH
/// starts, or the one picked at the Inherit prompt. `layer` is `None` for the hatch
/// selected at the start, which gives only its colour and transparency.
#[derive(Clone)]
pub struct HatchInheritSource {
    pub model: HatchModel,
    pub color: codec::types::Color,
    pub transparency: codec::types::Transparency,
    pub layer: Option<String>,
    pub associative: bool,
    pub island_style: codec::entities::HatchStyleType,
    /// The pattern as the entity stores it: its name, scale and angle (radians), and
    /// whether it is a user-defined pattern and double. The scene model keeps a
    /// loaded pattern's lines already scaled, so these are what a new hatch takes.
    pub pattern_name: String,
    pub pattern_scale: f64,
    pub pattern_angle: f64,
    pub user_defined: bool,
    pub user_double: bool,
}

/// The properties a hatch gives to HATCH's Inherit: its model, colour, transparency,
/// layer, associativity and island style. `None` when the entity is not a hatch.
pub(crate) fn inherit_source_of(
    scene: &crate::scene::Scene,
    handle: Handle,
) -> Option<HatchInheritSource> {
    let model = scene.hatches.get(&handle)?.clone();
    let entity = scene.document.get_entity(handle)?;
    let codec::EntityType::Hatch(hatch) = entity else {
        return None;
    };
    let common = entity.common();
    Some(HatchInheritSource {
        island_style: model.style,
        model,
        color: common.color.clone(),
        transparency: common.transparency,
        layer: Some(common.layer.clone()),
        associative: hatch.is_associative,
        pattern_name: hatch.pattern.name.clone(),
        pattern_scale: hatch.pattern_scale,
        pattern_angle: hatch.pattern_angle,
        user_defined: hatch.pattern_type == codec::entities::HatchPatternType::UserDefined,
        user_double: hatch.is_double,
    })
}

/// The settings HATCH keeps in the drawing for the next HATCH, as AutoCAD's
/// HPDRAWORDER, HPCOLOR, HPBACKGROUNDCOLOR, HPLAYER and HPTRANSPARENCY do. `None`
/// means "use current" (or, for the background, no background).
#[derive(Clone, Debug, PartialEq)]
pub struct HatchRemembered {
    pub draw_order: HatchDrawOrder,
    pub color: Option<codec::types::Color>,
    pub background: Option<codec::types::Color>,
    pub layer: Option<String>,
    pub transparency: Option<HatchTransparency>,
    pub annotative: bool,
    /// The pattern settings (HPNAME, HPANG, HPSCALE, HPSPACE, HPDOUBLE). `None` when an
    /// inherited hatch gives the pattern and the command set none: the drawing keeps its own.
    pub pattern: Option<RememberedPattern>,
    /// The gradient settings (GFNAME, GFANG, GFCLR1, GFCLR2, GFCLRSTATE, GFSHIFT, GFCLRLUM)
    /// the next gradient starts from. `None` when a command made no gradient: the drawing
    /// keeps its own.
    pub gradient: Option<GradientChoice>,
}

/// The pattern HATCH remembers: its name ("_USER" for user-defined, "SOLID" for solid),
/// angle in radians, catalog scale, user-defined spacing and the double flag.
#[derive(Clone, Debug, PartialEq)]
pub struct RememberedPattern {
    pub name: String,
    pub angle: f64,
    pub scale: f64,
    pub spacing: f64,
    pub double: bool,
}

impl Default for RememberedPattern {
    fn default() -> Self {
        Self {
            name: "ANSI31".to_string(),
            angle: 0.0,
            scale: 1.0,
            spacing: 1.0,
            double: false,
        }
    }
}

impl Default for HatchRemembered {
    fn default() -> Self {
        Self {
            draw_order: HatchDrawOrder::BehindBoundary,
            color: None,
            background: None,
            layer: None,
            transparency: None,
            annotative: false,
            pattern: Some(RememberedPattern::default()),
            gradient: Some(GradientChoice::default()),
        }
    }
}

const HP_DRAW_ORDER: &str = "HPDRAWORDER";
const HP_COLOR: &str = "HPCOLOR";
const HP_BACKGROUND: &str = "HPBACKGROUNDCOLOR";
const HP_LAYER: &str = "HPLAYER";
const HP_TRANSPARENCY: &str = "HPTRANSPARENCY";
const HP_ANNOTATIVE: &str = "HPANNOTATIVE";
const HP_PATTERN: &str = "HPNAME";
const HP_ANGLE: &str = "HPANG";
const HP_SCALE: &str = "HPSCALE";
const HP_SPACE: &str = "HPSPACE";
const HP_DOUBLE: &str = "HPDOUBLE";
const GF_NAME: &str = "GFNAME";
const GF_ANGLE: &str = "GFANG";
const GF_COLOUR1: &str = "GFCLR1";
const GF_COLOUR2: &str = "GFCLR2";
const GF_STATE: &str = "GFCLRSTATE";
const GF_SHIFT: &str = "GFSHIFT";
const GF_TINT: &str = "GFCLRLUM";

/// The gradient colour a stored word names: an ACI index as AutoCAD writes GFCLR1 and
/// GFCLR2 ("5"), or a packed truecolour word. ByLayer and ByBlock name no gradient colour.
fn stored_gradient_colour(text: &str) -> Option<codec::types::Color> {
    let trimmed = text.trim();
    match trimmed.parse::<u32>() {
        Ok(index) if (1..=255).contains(&index) => Some(codec::types::Color::Index(index as u8)),
        _ => stored_colour(trimmed).filter(|colour| {
            !matches!(
                colour,
                codec::types::Color::ByLayer | codec::types::Color::ByBlock
            )
        }),
    }
}

/// The word a gradient colour stores as: its ACI index, or the packed truecolour word.
fn gradient_colour_word(colour: &codec::types::Color) -> String {
    match colour {
        codec::types::Color::Index(index) => index.to_string(),
        other => colour_word(other).to_string(),
    }
}

/// The colour a drawing variable holds as a packed colour word, or `None` for
/// "use current" and anything unreadable.
fn stored_colour(text: &str) -> Option<codec::types::Color> {
    text.trim()
        .parse::<i32>()
        .ok()
        .and_then(background_colour_from_word)
}

/// The HATCH settings the drawing remembers, as they were last set. A missing or
/// unreadable variable keeps AutoCAD's default.
pub(crate) fn remembered_appearance(document: &codec::CadDocument) -> HatchRemembered {
    let text = |name: &str| document.drawing_variable(name).map(str::trim).map(str::to_owned);
    let draw_order = text(HP_DRAW_ORDER)
        .and_then(|code| HatchDrawOrder::from_code(&code))
        .unwrap_or(HatchDrawOrder::BehindBoundary);
    let color = text(HP_COLOR).and_then(|value| stored_colour(&value));
    let background = text(HP_BACKGROUND).and_then(|value| stored_colour(&value));
    let layer = text(HP_LAYER).filter(|value| !value.is_empty() && value != USE_CURRENT);
    let transparency = text(HP_TRANSPARENCY).and_then(|value| match value.as_str() {
        "ByLayer" => Some(HatchTransparency::ByLayer),
        "ByBlock" => Some(HatchTransparency::ByBlock),
        _ => value
            .parse::<f64>()
            .ok()
            .filter(|percent| percent.is_finite() && (0.0..=90.0).contains(percent))
            .map(HatchTransparency::Percent),
    });
    let annotative = text(HP_ANNOTATIVE).is_some_and(|value| value == "1");
    let number = |name: &str, default: f64, valid: fn(f64) -> bool| {
        text(name)
            .and_then(|value| value.parse::<f64>().ok())
            .filter(|value| value.is_finite() && valid(*value))
            .unwrap_or(default)
    };
    let pattern = RememberedPattern {
        name: text(HP_PATTERN)
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "ANSI31".to_string()),
        angle: number(HP_ANGLE, 0.0, |_| true),
        scale: number(HP_SCALE, 1.0, |value| value > 0.0),
        spacing: number(HP_SPACE, 1.0, |value| value > 0.0),
        double: text(HP_DOUBLE).is_some_and(|value| value == "1"),
    };
    let second = text(GF_COLOUR2)
        .and_then(|value| stored_gradient_colour(&value))
        .unwrap_or(codec::types::Color::Index(2));
    // The gradient the drawing remembers, as AutoCAD's GF variables give it: the name is
    // GFNAME's 1 to 9 in the order of the gradient list, GFANG is in degrees, GFSHIFT 1 is
    // not centred, GFCLRSTATE 1 is one colour shaded or tinted by GFCLRLUM.
    let gradient_name = number(GF_NAME, 1.0, |value| (1.0..=9.0).contains(&value) && value.fract() == 0.0);
    let (kind, invert) = GradientKind::CHOICES
        .get((gradient_name as usize).saturating_sub(1))
        .copied()
        .unwrap_or(GradientKind::CHOICES[0]);
    let one_colour = text(GF_STATE).is_some_and(|value| value == "1");
    let gradient = GradientChoice {
        kind,
        invert,
        colour1: text(GF_COLOUR1)
            .and_then(|value| stored_gradient_colour(&value))
            .unwrap_or(codec::types::Color::Index(5)),
        colour2: (!one_colour).then(|| second.clone()),
        second,
        tint: number(GF_TINT, 1.0, |value| (0.0..=1.0).contains(&value)),
        angle: number(GF_ANGLE, 0.0, |_| true).to_radians(),
        centred: text(GF_SHIFT).is_none_or(|value| value != "1"),
    };
    HatchRemembered {
        draw_order,
        color,
        background,
        layer,
        transparency,
        annotative,
        pattern: Some(pattern),
        gradient: Some(gradient),
    }
}

/// The word a drawing variable stores for "use current".
const USE_CURRENT: &str = "use current";

/// Stores the HATCH settings the drawing remembers. Returns whether any stored value
/// changed.
pub(crate) fn store_remembered_appearance(
    document: &mut codec::CadDocument,
    value: &HatchRemembered,
) -> bool {
    // A setting the drawing already holds is not written again, so a HATCH that
    // changes nothing leaves the drawing's variables as they were.
    let held = remembered_appearance(document);
    let mut changed = false;
    if held.draw_order != value.draw_order {
        crate::io::set_drawing_variable(document, HP_DRAW_ORDER, &value.draw_order.code().to_string());
        changed = true;
    }
    if held.color != value.color {
        let text = value.color.as_ref().map_or_else(|| USE_CURRENT.to_string(), |c| colour_word(c).to_string());
        crate::io::set_drawing_variable(document, HP_COLOR, &text);
        changed = true;
    }
    if held.background != value.background {
        let text = value.background.as_ref().map_or_else(|| "none".to_string(), |c| colour_word(c).to_string());
        crate::io::set_drawing_variable(document, HP_BACKGROUND, &text);
        changed = true;
    }
    if held.layer != value.layer {
        let text = value.layer.clone().unwrap_or_else(|| USE_CURRENT.to_string());
        crate::io::set_drawing_variable(document, HP_LAYER, &text);
        changed = true;
    }
    if held.transparency != value.transparency {
        let text = value.transparency.map_or_else(|| USE_CURRENT.to_string(), HatchTransparency::label);
        crate::io::set_drawing_variable(document, HP_TRANSPARENCY, &text);
        changed = true;
    }
    if held.annotative != value.annotative {
        let text = if value.annotative { "1" } else { "0" };
        crate::io::set_drawing_variable(document, HP_ANNOTATIVE, text);
        changed = true;
    }
    if let Some(pattern) = &value.pattern {
        let held_pattern = held.pattern.clone().unwrap_or_default();
        if held_pattern.name != pattern.name {
            crate::io::set_drawing_variable(document, HP_PATTERN, &pattern.name);
            changed = true;
        }
        if held_pattern.angle != pattern.angle {
            crate::io::set_drawing_variable(document, HP_ANGLE, &pattern.angle.to_string());
            changed = true;
        }
        if held_pattern.scale != pattern.scale {
            crate::io::set_drawing_variable(document, HP_SCALE, &pattern.scale.to_string());
            changed = true;
        }
        if held_pattern.spacing != pattern.spacing {
            crate::io::set_drawing_variable(document, HP_SPACE, &pattern.spacing.to_string());
            changed = true;
        }
        if held_pattern.double != pattern.double {
            let text = if pattern.double { "1" } else { "0" };
            crate::io::set_drawing_variable(document, HP_DOUBLE, text);
            changed = true;
        }
    }
    if let Some(gradient) = &value.gradient {
        if held.gradient.as_ref() != Some(gradient) {
            let name = GradientKind::CHOICES
                .iter()
                .position(|choice| *choice == (gradient.kind, gradient.invert))
                .map_or(1, |position| position + 1);
            crate::io::set_drawing_variable(document, GF_NAME, &name.to_string());
            // Degrees, rounded past the noise of the radian conversion.
            let degrees = (gradient.angle.to_degrees() * 1.0e9).round() / 1.0e9;
            crate::io::set_drawing_variable(document, GF_ANGLE, &degrees.to_string());
            crate::io::set_drawing_variable(
                document,
                GF_COLOUR1,
                &gradient_colour_word(&gradient.colour1),
            );
            crate::io::set_drawing_variable(
                document,
                GF_COLOUR2,
                &gradient_colour_word(&gradient.second),
            );
            let one_colour = if gradient.colour2.is_none() { "1" } else { "0" };
            crate::io::set_drawing_variable(document, GF_STATE, one_colour);
            let shift = if gradient.centred { "0" } else { "1" };
            crate::io::set_drawing_variable(document, GF_SHIFT, shift);
            crate::io::set_drawing_variable(document, GF_TINT, &gradient.tint.to_string());
            changed = true;
        }
    }
    changed
}

/// The colour a packed colour word names: an ACI index or a true colour. ByLayer and
/// ByBlock words name no colour a background takes.
fn background_colour_from_word(raw: i32) -> Option<codec::types::Color> {
    let raw = raw as u32;
    match (raw >> 24) & 0xFF {
        0xC2 => Some(codec::types::Color::Rgb {
            r: ((raw >> 16) & 0xFF) as u8,
            g: ((raw >> 8) & 0xFF) as u8,
            b: (raw & 0xFF) as u8,
        }),
        0xC3 => Some(codec::types::Color::Index((raw & 0xFF) as u8)),
        0xC0 => Some(codec::types::Color::ByLayer),
        0xC1 => Some(codec::types::Color::ByBlock),
        _ => None,
    }
}

/// The colour word a colour value stores as, the same packing a HATCH background
/// uses.
fn colour_word(colour: &codec::types::Color) -> i32 {
    crate::entities::hatch::pack_background_color(colour)
}

/// The colour names the prompts and words accept, as the COLOR command does.
const COLOUR_NAMES: [&str; 7] = ["red", "yellow", "green", "cyan", "blue", "magenta", "white"];

/// The standard name of an index from 1 to 7, as the prompts show it.
fn standard_colour_name(index: u8) -> Option<std::borrow::Cow<'static, str>> {
    Some(match index {
        1 => t!("red"),
        2 => t!("yellow"),
        3 => t!("green"),
        4 => t!("cyan"),
        5 => t!("blue"),
        6 => t!("magenta"),
        7 => t!("white"),
        _ => return None,
    })
}

/// Reads a colour typed at the colour prompt: ByLayer, ByBlock, an index from 1 to
/// 255, or one of the seven standard names.
fn read_hatch_colour(text: &str) -> Result<codec::types::Color, String> {
    use codec::types::Color;
    let word = text.trim().to_ascii_uppercase();
    match word.as_str() {
        "BYLAYER" => return Ok(Color::ByLayer),
        "BYBLOCK" => return Ok(Color::ByBlock),
        _ => {}
    }
    if let Some(index) = COLOUR_NAMES
        .iter()
        .position(|name| name.eq_ignore_ascii_case(text.trim()))
    {
        return Ok(Color::Index(index as u8 + 1));
    }
    match text.trim().parse::<u16>() {
        Ok(index) if (1..=255).contains(&index) => Ok(Color::Index(index as u8)),
        _ => Err(crate::tf!(
            "\"{text}\" is not a colour: use a colour number, a name, ByLayer, ByBlock or Truecolor.", text = text
        )
        .into_owned()),
    }
}

/// Reads a background colour: an index from 1 to 255 or a standard name.
fn read_hatch_background(text: &str) -> Result<codec::types::Color, String> {
    use codec::types::Color;
    let trimmed = text.trim();
    if let Some(index) = COLOUR_NAMES
        .iter()
        .position(|name| name.eq_ignore_ascii_case(trimmed))
    {
        return Ok(Color::Index(index as u8 + 1));
    }
    match trimmed.parse::<u16>() {
        Ok(index) if (1..=255).contains(&index) => Ok(Color::Index(index as u8)),
        _ => Err(crate::tf!(
            "\"{text}\" is not a background colour: use a colour number, a name, Truecolor or . for none.", text = text
        )
        .into_owned()),
    }
}

/// Reads Truecolor's `red,green,blue`, each from 0 to 255.
fn read_hatch_rgb(text: &str) -> Result<codec::types::Color, String> {
    let parts: Vec<&str> = text.trim().split(',').map(str::trim).collect();
    let channel = |part: &str| part.parse::<u8>().ok();
    match parts.as_slice() {
        [r, g, b] => match (channel(r), channel(g), channel(b)) {
            (Some(r), Some(g), Some(b)) => Ok(codec::types::Color::Rgb { r, g, b }),
            _ => Err(
                crate::tf!("\"{text}\" is not red,green,blue (0-255).", text = text).into_owned(),
            ),
        },
        _ => Err(crate::tf!("\"{text}\" is not red,green,blue (0-255).", text = text).into_owned()),
    }
}

/// Reads a draw order keyword: its capital letter or its words, in any case.
fn read_hatch_draw_order(text: &str) -> Result<HatchDrawOrder, String> {
    match text.trim().to_ascii_uppercase().as_str() {
        "N" | "NOT" | "DO NOT ASSIGN" | "DO NOT" => Ok(HatchDrawOrder::NotAssigned),
        "B" | "BACK" | "SEND TO BACK" => Ok(HatchDrawOrder::SendToBack),
        "F" | "FRONT" | "BRING TO FRONT" => Ok(HatchDrawOrder::BringToFront),
        "H" | "BEHIND" | "SEND BEHIND BOUNDARY" => Ok(HatchDrawOrder::BehindBoundary),
        "D" | "IN FRONT" | "BRING IN FRONT OF BOUNDARY" => Ok(HatchDrawOrder::InFrontOfBoundary),
        _ => Err(crate::tf!("\"{text}\" is not a draw order.", text = text).into_owned()),
    }
}

/// Reads a transparency typed at its prompt: ByLayer, ByBlock, or a percentage from
/// 0 to 90.
fn read_hatch_transparency(text: &str) -> Result<HatchTransparency, String> {
    let trimmed = text.trim();
    match trimmed.to_ascii_uppercase().as_str() {
        "BYLAYER" => return Ok(HatchTransparency::ByLayer),
        "BYBLOCK" => return Ok(HatchTransparency::ByBlock),
        _ => {}
    }
    match trimmed.replace(',', ".").parse::<f64>() {
        Ok(percent) if percent.is_finite() && (0.0..=90.0).contains(&percent) => {
            Ok(HatchTransparency::Percent(percent))
        }
        _ => Err(crate::tf!(
            "\"{text}\" is not a transparency: use ByLayer, ByBlock, 0 to 90, or . for use current.", text = text
        )
        .into_owned()),
    }
}

/// COlorbook needs colour-book libraries TYREX does not load; the refusal names what
/// works instead.
fn colorbook_refusal() -> String {
    t!("COlorbook is not supported: use Truecolor or a colour number.").into_owned()
}

/// The colour a prompt or chip names as AutoCAD shows it.
fn colour_label(colour: &codec::types::Color) -> String {
    use codec::types::Color;
    match colour {
        Color::ByLayer => t!("ByLayer").into_owned(),
        Color::ByBlock => t!("ByBlock").into_owned(),
        Color::None => t!("None").into_owned(),
        Color::Index(index) => match standard_colour_name(*index) {
            Some(name) => crate::tf!("{index} ({name})", index = index, name = name).into_owned(),
            None => index.to_string(),
        },
        Color::Rgb { r, g, b } => format!("{r},{g},{b}"),
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HatchMode {
    /// Internal points pick regions; selected objects make object regions.
    PickInside,
    /// AutoCAD's draW boundary: the user picks the points of a polygon.
    Manual,
}

/// A corner, or the centre, of the boundary extents an origin is taken from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtentsCorner {
    BottomLeft,
    BottomRight,
    TopRight,
    TopLeft,
    Center,
}

impl ExtentsCorner {
    /// Reads a corner keyword: its capital letter or its words, in any case.
    fn from_text(text: &str) -> Option<Self> {
        match text.trim().to_ascii_uppercase().as_str() {
            "L" | "BOTTOM LEFT" => Some(Self::BottomLeft),
            "R" | "BOTTOM RIGHT" => Some(Self::BottomRight),
            "I" | "TOP RIGHT" => Some(Self::TopRight),
            "E" | "TOP LEFT" => Some(Self::TopLeft),
            "C" | "CENTER" | "CENTRE" => Some(Self::Center),
            _ => None,
        }
    }

    fn point(self, low: [f64; 2], high: [f64; 2]) -> [f64; 2] {
        let middle = [(low[0] + high[0]) * 0.5, (low[1] + high[1]) * 0.5];
        match self {
            Self::BottomLeft => low,
            Self::BottomRight => [high[0], low[1]],
            Self::TopRight => high,
            Self::TopLeft => [low[0], high[1]],
            Self::Center => middle,
        }
    }
}

/// The origin the hatch's pattern lines pass through.
#[derive(Clone, Copy, PartialEq)]
enum OriginChoice {
    /// The origin the drawing remembers (HPORIGIN): "Use current origin".
    Current,
    /// A point the user set, in the fill plane.
    Point([f64; 2]),
    /// A corner of the boundary's extents, found from the boundary being made.
    Extents(ExtentsCorner),
}

/// The bounds of every finite point of `rings`, `None` when there is none.
fn rings_bounds(rings: &[Vec<[f64; 2]>]) -> Option<([f64; 2], [f64; 2])> {
    let mut bounds: Option<([f64; 2], [f64; 2])> = None;
    for &point in rings.iter().flatten() {
        if !(point[0].is_finite() && point[1].is_finite()) {
            continue;
        }
        bounds = Some(match bounds {
            None => (point, point),
            Some((low, high)) => (
                [low[0].min(point[0]), low[1].min(point[1])],
                [high[0].max(point[0]), high[1].max(point[1])],
            ),
        });
    }
    bounds
}

/// The families of AutoCAD's user-defined pattern: lines at the angle the hatch
/// is given, spaced by the spacing it is given, with a second set at 90 degrees
/// when the hatch is double. Their unit spacing is scaled by the spacing.
fn user_defined_families(double: bool) -> Vec<PatFamily> {
    let family = |angle_deg: f64| PatFamily {
        angle_deg,
        x0: 0.0,
        y0: 0.0,
        dx: 0.0,
        dy: 1.0,
        dashes: vec![],
    };
    let mut families = vec![family(0.0)];
    if double {
        families.push(family(90.0));
    }
    families
}

/// Whether the catalog pattern `name` has every line base at the pattern origin,
/// so its lines pass through the hatch origin. A user-defined or unknown name
/// has none, and so does a solid.
fn catalog_bases_are_zero(name: &str) -> bool {
    match hatch_patterns::find_builtin(name).map(|entry| &entry.gpu) {
        Some(HatchPattern::Pattern(families)) => {
            families.iter().all(|family| family.x0 == 0.0 && family.y0 == 0.0)
        }
        _ => true,
    }
}

/// Reads a yes or no answer: `Y` or `YES`, `N` or `NO`, in any case.
pub(super) fn read_yes_no(text: &str) -> Result<bool, String> {
    match text.trim().to_ascii_uppercase().as_str() {
        "Y" | "YES" => Ok(true),
        "N" | "NO" => Ok(false),
        _ => Err(crate::tf!("\"{text}\" is not Yes or No.", text = text).into_owned()),
    }
}

/// The text after a one-line keyword such as `P ANSI31`: the letter, then a space.
fn one_line_argument<'a>(upper: &'a str, letter: char) -> Option<&'a str> {
    let rest = upper.strip_prefix(letter)?;
    rest.starts_with(char::is_whitespace).then(|| rest.trim())
}

/// Reads a point typed as `x,y` at the origin prompt.
fn read_origin_point(text: &str) -> Result<[f64; 2], String> {
    let parts: Vec<&str> = text.trim().split(',').collect();
    let coordinate = |part: &str| part.trim().replace(',', ".").parse::<f64>().ok();
    match parts.as_slice() {
        [x, y] => match (coordinate(x), coordinate(y)) {
            (Some(x), Some(y)) if x.is_finite() && y.is_finite() => Ok([x, y]),
            _ => Err(crate::tf!("\"{text}\" is not a point.", text = text).into_owned()),
        },
        _ => Err(crate::tf!("\"{text}\" is not a point.", text = text).into_owned()),
    }
}

/// Reads a pattern spacing typed at its prompt: a finite number above zero.
fn read_hatch_spacing(text: &str) -> Result<f32, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(t!("Enter a spacing above zero.").into_owned());
    }
    match text.replace(',', ".").parse::<f32>() {
        Ok(spacing) if !spacing.is_finite() => Err(t!("Spacing must be a finite number.").into_owned()),
        Ok(spacing) if spacing > 0.0 => Ok(spacing),
        Ok(_) => Err(t!("Spacing must be greater than zero.").into_owned()),
        Err(_) => Err(crate::tf!("\"{text}\" is not a spacing.", text = text).into_owned()),
    }
}

/// The yes or no word a prompt or chip shows for a setting.
fn yes_no_label(on: bool) -> String {
    if on {
        t!("Yes").into_owned()
    } else {
        t!("No").into_owned()
    }
}

/// What a gradient fill is made of: the choices AutoCAD's -HATCH makes after
/// Properties and Gradient, and the angle and centring its gradient prompts ask.
#[derive(Clone, Debug, PartialEq)]
pub struct GradientChoice {
    pub kind: GradientKind,
    pub invert: bool,
    pub colour1: codec::types::Color,
    /// `None` for a one-colour gradient, which shades or tints colour 1 by `tint`.
    pub colour2: Option<codec::types::Color>,
    /// The second colour the drawing remembers (GFCLR2). A one-colour gradient keeps it, so the
    /// next two-colour gradient starts from it, as AutoCAD does.
    pub second: codec::types::Color,
    /// Shade (below one half) or tint (above) of colour 1, from 0 to 1.
    pub tint: f64,
    /// The gradient angle in radians.
    pub angle: f64,
    /// Centred gradients start at the middle of the boundary.
    pub centred: bool,
}

impl Default for GradientChoice {
    fn default() -> Self {
        Self {
            kind: GradientKind::Linear,
            invert: false,
            colour1: codec::types::Color::Index(5),
            colour2: Some(codec::types::Color::Index(2)),
            second: codec::types::Color::Index(2),
            tint: 1.0,
            angle: 0.0,
            centred: true,
        }
    }
}

/// The name AutoCAD's gradient prompts show and accept for a gradient kind.
pub(crate) fn gradient_prompt_code(kind: GradientKind, invert: bool) -> &'static str {
    match (kind, invert) {
        (GradientKind::Linear, _) => "GR_LINEAR",
        (GradientKind::Cylinder, false) => "GR_CYLIN",
        (GradientKind::Cylinder, true) => "GR_INVCYL",
        (GradientKind::Spherical, false) => "GR_SPHER",
        (GradientKind::Spherical, true) => "GR_INVSPH",
        (GradientKind::Hemispherical, false) => "GR_HEMISP",
        (GradientKind::Hemispherical, true) => "GR_INVHEM",
        (GradientKind::Curved, false) => "GR_CURVED",
        (GradientKind::Curved, true) => "GR_INVCUR",
    }
}

/// The gradient a typed `GR_` name names; other words are not gradient names.
pub(super) fn read_gradient_code(upper: &str) -> Option<(GradientKind, bool)> {
    GradientKind::CHOICES
        .iter()
        .copied()
        .find(|(kind, invert)| gradient_prompt_code(*kind, *invert) == upper)
}

/// A gradient colour stop: a colour number or name, or a truecolor answer. ByLayer
/// and ByBlock are not colours a gradient can take.
fn read_gradient_colour(text: &str) -> Result<codec::types::Color, String> {
    use codec::types::Color;
    match read_hatch_colour(text)? {
        Color::ByLayer | Color::ByBlock => Err(crate::tf!(
            "\"{text}\" is not a colour: use a colour number, a name or Truecolor.",
            text = text
        )
        .into_owned()),
        colour => Ok(colour),
    }
}

/// A one-colour shade or tint value, from 0 to 1.
fn read_gradient_tint(text: &str) -> Result<f64, String> {
    match text.trim().parse::<f64>() {
        Ok(value) if value.is_finite() && (0.0..=1.0).contains(&value) => Ok(value),
        _ => Err(crate::tf!(
            "\"{text}\" is not a shade or tint value from 0 to 1.",
            text = text
        )
        .into_owned()),
    }
}

pub struct HatchCommand {
    index: OutlineIndex,
    boundary_sources: rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
    /// Open ends within this distance close as AutoCAD's gap tolerance closes
    /// them. Zero closes nothing.
    gap_tolerance: f64,
    /// The region under the cursor, which a click would add.
    hover: Option<Vec<Vec<[f64; 2]>>>,
    ring_cache: std::cell::RefCell<Option<std::sync::Arc<RingGeometry>>>,
    point_regions: Vec<Vec<Vec<[f64; 2]>>>,
    object_regions: Vec<Vec<Vec<[f64; 2]>>>,
    selected_objects: Vec<Handle>,
    /// Select objects is waiting for its selection.
    awaiting_selection: bool,
    mode: HatchMode,
    step: Step,
    /// Where a value answer returns: the top prompt, or Advanced.
    return_to: Step,
    /// Where a finished selection returns.
    selection_return: Step,
    manual_pts: Vec<DVec3>,
    manual_bulges: Vec<f64>,
    manual_arc_mode: bool,
    manual_arc_midpoint: Option<DVec3>,
    missed: bool,
    retain_boundaries: bool,
    retain_polyline: bool,
    island_detection: bool,
    separate_hatches: bool,
    associative: bool,
    pattern_override: Option<(String, HatchPattern)>,
    /// The pattern in `pattern_override` is a custom `.pat` pattern, not a built-in one.
    custom_pattern: bool,
    user_defined: bool,
    user_double: bool,
    angle_override: Option<f32>,
    /// The catalog pattern's scale (HPSCALE), and the user-defined spacing (HPSPACE).
    scale_override: Option<f32>,
    spacing_override: Option<f32>,
    /// The origin the drawing remembers (HPORIGIN).
    default_origin: [f64; 2],
    origin: OriginChoice,
    store_origin: bool,
    island_style: codec::entities::HatchStyleType,
    inherited: Option<HatchInheritSource>,
    /// Inherit is waiting for the hatch to inherit from.
    inherit_pending: bool,
    /// The origin the inherited pattern keeps: the source hatch's (true) or the current one.
    origin_from_source: bool,
    /// Whether the command answered the colour, layer or transparency itself, which
    /// an inherited value then gives way to.
    colour_answered: bool,
    layer_answered: bool,
    transparency_answered: bool,
    plane: WorkingPlane,
    /// HPDRAWORDER: the draw order the new hatch takes against its boundary.
    draw_order: HatchDrawOrder,
    /// HPCOLOR (`None` is use current) and HPBACKGROUNDCOLOR (`None` is none).
    colour: Option<codec::types::Color>,
    background: Option<codec::types::Color>,
    /// HPLAYER (`None` is use current) and HPTRANSPARENCY (`None` is use current).
    layer: Option<String>,
    transparency: Option<HatchTransparency>,
    /// HPANNOTATIVE: whether the new hatch is annotative.
    annotative: bool,
    /// The current colour, layer and transparency that "use current" takes.
    current_colour: codec::types::Color,
    current_layer: String,
    current_transparency: codec::types::Transparency,
    /// The layer names the layer prompt accepts.
    layer_names: Vec<String>,
    /// Properties → Gradient chose a gradient fill, which `gradient` describes.
    gradient_on: bool,
    gradient: GradientChoice,
    /// The first point of a two-point gradient angle, until its second point is picked.
    gradient_angle_first: Option<[f64; 2]>,
    /// GRADIENT started this command: a gradient fill with AutoCAD's GRADIENT prompt,
    /// which takes only Select objects and remove Boundaries at the pick.
    gradient_command: bool,
}

impl HatchCommand {
    pub fn new(
        outlines: Vec<Vec<[f64; 2]>>,
        boundary_sources: rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        selected_objects: Vec<Handle>,
        inherited: Option<HatchInheritSource>,
        plane: WorkingPlane,
    ) -> Self {
        let selected_objects: Vec<_> = selected_objects
            .into_iter()
            .filter(|handle| boundary_sources.contains_key(handle))
            .collect();
        let mut command = Self {
            index: OutlineIndex::new(outlines),
            boundary_sources,
            gap_tolerance: 0.0,
            hover: None,
            ring_cache: std::cell::RefCell::new(None),
            point_regions: Vec::new(),
            object_regions: Vec::new(),
            selected_objects: Vec::new(),
            awaiting_selection: false,
            mode: HatchMode::PickInside,
            gradient_on: false,
            gradient: GradientChoice::default(),
            gradient_angle_first: None,
            gradient_command: false,
            step: Step::Pick,
            return_to: Step::Pick,
            selection_return: Step::Pick,
            manual_pts: vec![],
            manual_bulges: vec![],
            manual_arc_mode: false,
            manual_arc_midpoint: None,
            missed: false,
            retain_boundaries: false,
            retain_polyline: false,
            island_detection: true,
            separate_hatches: false,
            associative: true,
            pattern_override: None,
            custom_pattern: false,
            user_defined: false,
            user_double: false,
            angle_override: None,
            scale_override: None,
            spacing_override: None,
            default_origin: [0.0, 0.0],
            origin: OriginChoice::Current,
            store_origin: false,
            island_style: inherited
                .as_ref()
                .map(|source| source.island_style)
                .unwrap_or(codec::entities::HatchStyleType::Normal),
            inherited,
            inherit_pending: false,
            origin_from_source: true,
            colour_answered: false,
            layer_answered: false,
            transparency_answered: false,
            plane,
            draw_order: HatchDrawOrder::BehindBoundary,
            colour: None,
            background: None,
            layer: None,
            transparency: None,
            current_colour: codec::types::Color::ByLayer,
            current_layer: "0".to_string(),
            current_transparency: codec::types::Transparency::ByLayer,
            layer_names: Vec::new(),
            annotative: false,
        };
        command.set_object_selection(selected_objects);
        command
    }

    /// The pattern this HATCH remembers for the next one. An inherited pattern the command
    /// did not set leaves the drawing's remembered pattern alone.
    fn pattern_remembered(&self) -> Option<RememberedPattern> {
        if self.inherited.is_some() && self.pattern_override.is_none() && !self.user_defined {
            return None;
        }
        let name = if self.user_defined {
            "_USER".to_string()
        } else {
            self.pattern_override
                .as_ref()
                .map(|(name, _)| name.clone())
                .unwrap_or_else(|| "ANSI31".to_string())
        };
        Some(RememberedPattern {
            name,
            angle: f64::from(self.angle_override.unwrap_or(0.0)),
            scale: f64::from(self.scale_override.unwrap_or(1.0)),
            spacing: f64::from(self.spacing_override.unwrap_or(1.0)),
            double: self.user_double,
        })
    }

    /// Whether the pattern this HATCH makes is a custom .pat pattern: the one it was given,
    /// else the one an inherited hatch carries.
    fn custom_pattern_of(&self, inherited: Option<&HatchModel>) -> bool {
        if self.user_defined {
            false
        } else if self.pattern_override.is_some() {
            self.custom_pattern
        } else {
            inherited.is_some_and(|model| model.custom_pattern)
        }
    }

    /// Inherit: the picked hatch gives the pattern, scale, angle, island style,
    /// associativity, colour, layer and transparency of this HATCH. The origin prompt
    /// that follows says whether the source hatch's origin is kept.
    pub fn inherit_from(&mut self, source: Option<HatchInheritSource>) -> CmdResult {
        let Some(source) = source else {
            return CmdResult::ReportError(
                t!("Select a hatch object to inherit properties from.").into_owned(),
            );
        };
        self.island_style = source.island_style;
        self.refresh_object_regions();
        self.associative = source.associative;
        // The pattern comes from the catalog by its name at the entity's scale and angle,
        // so the new hatch is made like any other; a name the catalog lacks keeps the
        // source's own lines (with the origin answer, as the source origin).
        self.user_defined = source.user_defined;
        self.user_double = source.user_defined && source.user_double;
        self.pattern_override = if source.user_defined {
            None
        } else {
            // The source's own name, in the spelling the drawing stores it.
            hatch_patterns::resolve_builtin(&source.pattern_name)
                .map(|entry| (entry.name, entry.gpu))
        };
        self.custom_pattern = false;
        let resolved = source.user_defined || self.pattern_override.is_some();
        self.scale_override =
            (resolved && !source.user_defined).then_some(source.pattern_scale as f32);
        self.spacing_override = source.user_defined.then_some(source.pattern_scale as f32);
        self.angle_override = resolved.then_some(source.pattern_angle as f32);
        self.colour_answered = false;
        self.layer_answered = false;
        self.transparency_answered = false;
        self.origin_from_source = false;
        self.inherited = Some(source);
        self.step = Step::InheritOrigin;
        CmdResult::NeedPoint
    }

    /// The settings the drawing remembers for HATCH: the draw order, colour,
    /// background, layer and transparency the next hatch starts from.
    pub fn with_remembered(mut self, remembered: HatchRemembered) -> Self {
        self.draw_order = remembered.draw_order;
        self.colour = remembered.color;
        self.background = remembered.background;
        self.layer = remembered.layer;
        self.transparency = remembered.transparency;
        self.annotative = remembered.annotative;
        // The gradient the drawing remembers is what Properties → Gradient and GRADIENT start from.
        if let Some(gradient) = &remembered.gradient {
            self.gradient = gradient.clone();
        }
        // The pattern AutoCAD remembers is where the next hatch starts from, unless the
        // hatch selected at the start gives the pattern.
        if self.inherited.is_none() {
            if let Some(pattern) = &remembered.pattern {
                self.user_double = pattern.double;
                if pattern.name == "_USER" {
                    self.user_defined = true;
                } else if pattern.name != "ANSI31" {
                    // The remembered pattern is a built-in one, or a custom .pat pattern if
                    // the search path still holds its file.
                    let entry = hatch_patterns::resolve(&pattern.name).ok().flatten();
                    self.custom_pattern = entry
                        .as_ref()
                        .is_some_and(|entry| !hatch_patterns::is_builtin(&entry.name));
                    self.pattern_override = entry.map(|entry| (entry.name, entry.gpu));
                }
                self.angle_override = (pattern.angle != 0.0).then_some(pattern.angle as f32);
                self.scale_override = (pattern.scale != 1.0).then_some(pattern.scale as f32);
                self.spacing_override =
                    (pattern.spacing != 1.0).then_some(pattern.spacing as f32);
            }
        }
        self
    }

    /// What "use current" takes: the current colour, layer and transparency, and the
    /// layer names the layer prompt accepts.
    pub fn with_current(
        mut self,
        colour: codec::types::Color,
        layer: String,
        transparency: codec::types::Transparency,
        layer_names: Vec<String>,
    ) -> Self {
        self.current_colour = colour;
        self.current_layer = layer;
        self.current_transparency = transparency;
        self.layer_names = layer_names;
        self
    }

    pub fn with_origin(mut self, origin: [f64; 2]) -> Self { self.default_origin = origin; self }

    /// GRADIENT: the same command as HATCH with the gradient fill, which the drawing's
    /// remembered gradient settings give, and AutoCAD's GRADIENT prompt.
    pub fn as_gradient(mut self) -> Self {
        self.gradient_command = true;
        self.gradient_on = true;
        self
    }

    /// The gap tolerance the outlines close with. The outlines are rebuilt from
    /// the sources when it changes, so the picks and the selection agree with it.
    pub fn with_gap_tolerance(mut self, gap: f64) -> Self {
        if gap != self.gap_tolerance {
            self.gap_tolerance = gap;
            self.rebuild_outlines();
        }
        self
    }

    /// The island detection style HATCH remembers. An inherited hatch keeps its own.
    pub fn with_island_style(mut self, style: codec::entities::HatchStyleType) -> Self {
        if self.inherited.is_none() && self.island_style != style {
            self.island_style = style;
            self.refresh_object_regions();
        }
        self
    }

    fn rebuild_outlines(&mut self) {
        let outlines = crate::scene::boundary_faces(&self.boundary_sources, self.gap_tolerance);
        self.index = OutlineIndex::new(outlines);
        self.refresh_object_regions();
    }

    fn set_object_selection(&mut self, handles: Vec<Handle>) {
        self.selected_objects = handles;
        self.refresh_object_regions();
    }

    /// The boundary sources of the selected objects, with their segments only,
    /// as the selection's regions are traced.
    fn object_sources(&self) -> rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource> {
        self.selected_objects
            .iter()
            .filter_map(|handle| {
                let source = self.boundary_sources.get(handle)?;
                let segments_only = crate::scene::BoundarySource {
                    segments: source.segments.clone(),
                    curves: Vec::new(),
                    text_boxes: Vec::new(),
                    attribute_boxes: Vec::new(),
                    polyline_loops: source.polyline_loops.clone(),
                };
                Some((*handle, segments_only))
            })
            .collect()
    }

    /// The regions of the selected objects under the current island style, gap
    /// and island detection.
    fn refresh_object_regions(&mut self) {
        let faces = crate::scene::boundary_faces(&self.object_sources(), self.gap_tolerance);
        let index = OutlineIndex::new(faces);
        self.object_regions = if self.island_detection {
            index.island_regions(self.island_style)
        } else {
            index.outer_regions()
        };
        self.missed = !self.selected_objects.is_empty() && self.object_regions.is_empty();
    }

    fn set_island_detection(&mut self, on: bool) {
        if self.island_detection != on {
            self.island_detection = on;
            self.refresh_object_regions();
        }
    }

    fn add_point_region(&mut self, rings: Vec<Vec<[f64; 2]>>) {
        let duplicate = rings.first().is_some_and(|outer| {
            self.point_regions
                .iter()
                .any(|region| region.first() == Some(outer))
        });
        if !duplicate {
            self.point_regions.push(rings);
        }
    }

    fn region_count(&self) -> usize {
        self.point_regions.len() + self.object_regions.len()
    }

    fn island_style_label(&self) -> &'static str {
        match self.island_style {
            codec::entities::HatchStyleType::Normal => "Normal",
            codec::entities::HatchStyleType::Outer => "Outer",
            codec::entities::HatchStyleType::Ignore => "Ignore",
        }
    }

    fn combined_rings(&self) -> Vec<Vec<[f64; 2]>> {
        let mut rings = Vec::new();
        for ring in self
            .point_regions
            .iter()
            .chain(self.object_regions.iter())
            .flat_map(|region| region.iter())
        {
            if !rings.iter().any(|existing| existing == ring) {
                rings.push(ring.clone());
            }
        }
        rings
    }

    /// The origin the hatch uses for these rings, in the fill plane.
    fn resolved_origin(&self, rings: &[Vec<[f64; 2]>]) -> [f64; 2] {
        match self.origin {
            OriginChoice::Current => self.default_origin,
            OriginChoice::Point(point) => point,
            OriginChoice::Extents(corner) => match rings_bounds(rings) {
                Some((low, high)) => corner.point(low, high),
                None => self.default_origin,
            },
        }
    }

    /// The origin this HATCH leaves for the next HATCH in the drawing session, in world
    /// coordinates: the point it set, or the corner or centre of its boundary's extents.
    /// `None` while it sets none, or when the extents have no boundary yet.
    fn session_origin(&self) -> Option<[f64; 2]> {
        let local = match self.origin {
            OriginChoice::Current => return None,
            OriginChoice::Point(point) => point,
            OriginChoice::Extents(_) => {
                let rings = self.combined_rings();
                if rings.is_empty() {
                    return None;
                }
                self.resolved_origin(&rings)
            }
        };
        let world = self.plane.to_world(DVec3::new(local[0], local[1], 0.0));
        Some([world.x, world.y])
    }

    /// The origin that Store as default origin keeps once this HATCH is made, in
    /// world coordinates. `None` unless the answer was Yes.
    fn stored_origin(&self) -> Option<[f64; 2]> {
        if !self.store_origin {
            return None;
        }
        let local = self.resolved_origin(&self.combined_rings());
        let world = self.plane.to_world(DVec3::new(local[0], local[1], 0.0));
        Some([world.x, world.y])
    }

    /// The fill a pick commits and the preview shows: the pattern, or the gradient
    /// when Properties chose one.
    fn make_hatch(&self, rings: Vec<Vec<[f64; 2]>>) -> HatchModel {
        let mut model = self.make_pattern_hatch(rings);
        if self.gradient_on {
            self.apply_gradient(&mut model);
        }
        model
    }

    fn make_pattern_hatch(&self, rings: Vec<Vec<[f64; 2]>>) -> HatchModel {
        // Every loop is stored, whatever the style: AutoCAD keeps the island loops
        // in the hatch and the style decides which of them fill. The render
        // boundary, its sources and its exterior flags carry the filled loops
        // only, as a loaded hatch's do (`hatch_model_from_dxf`); the stored paths
        // keep every loop.
        let geometry = cached_ring_geometry(&self.ring_cache, &rings, &self.boundary_sources);
        let filled: Vec<usize> = (0..rings.len())
            .filter(|&index| island_style_fills(self.island_style, geometry.depths[index]))
            .collect();
        let fill_rings: Vec<Vec<[f64; 2]>> =
            filled.iter().map(|&index| rings[index].clone()).collect();
        let world_rings: Vec<Vec<[f64; 2]>> = fill_rings
            .iter()
            .map(|ring| {
                ring.iter()
                    .map(|&[x, y]| {
                        let point = self.plane.to_world(DVec3::new(x, y, 0.0));
                        [point.x, point.y]
                    })
                    .collect()
            })
            .collect();
        let (rel, origin, wcs) = pack_rings(&world_rings);
        let mut local_boundary = Vec::new();
        for (index, ring) in fill_rings.iter().enumerate() {
            if index != 0 {
                local_boundary.push([f64::NAN, f64::NAN]);
            }
            local_boundary.extend(ring.iter().copied());
        }
        let fill_plane = crate::scene::model::hatch_model::FillPlane {
            origin: self.plane.origin.to_array(),
            x_axis: self.plane.x.to_array(),
            y_axis: self.plane.y.to_array(),
        };
        let exterior: Vec<bool> = filled
            .iter()
            .map(|&index| geometry.depths[index] == 0)
            .collect();
        let (boundary_sources, boundary_paths) = if self.associative {
            // Every loop filling shares the cached sources, as a pick before did.
            let sources = if filled.len() == rings.len() {
                std::sync::Arc::clone(&geometry.sources)
            } else {
                std::sync::Arc::new(
                    filled
                        .iter()
                        .map(|&index| geometry.sources[index].clone())
                        .collect(),
                )
            };
            (sources, std::sync::Arc::clone(&geometry.paths))
        } else {
            let handles = vec![Vec::new(); filled.len()];
            let mut paths = (*geometry.paths).clone();
            for path in &mut paths {
                path.boundary_handles.clear();
            }
            (std::sync::Arc::new(handles), std::sync::Arc::new(paths))
        };
        if let Some(source) = self
            .inherited
            .as_ref()
            .filter(|_| self.origin_from_source)
            .map(|inherit| &inherit.model)
        {
            let (name, mut pattern) = self
                .pattern_override
                .clone()
                .unwrap_or_else(|| (source.name.clone(), source.pattern.clone()));
            let angle = self.angle_override.unwrap_or(source.angle_offset);
            let scale = self.scale_override.unwrap_or(source.scale).max(1.0e-6);
            if let HatchPattern::Pattern(families) = &mut pattern {
                let (sin, cos) = angle.sin_cos();
                for family in families {
                    let base_x = source.world_origin[0]
                        + (family.x0 * cos as f64 - family.y0 * sin as f64) * scale as f64;
                    let base_y = source.world_origin[1]
                        + (family.x0 * sin as f64 + family.y0 * cos as f64) * scale as f64;
                    // A fill drawn on its own plane offsets its families in plane
                    // coordinates, so the XY delta maps back through that plane (R1-001).
                    let delta = [base_x - origin[0], base_y - origin[1]];
                    let [dx, dy] = if fill_plane.is_drawn_on_plane() {
                        fill_plane.plane_delta_from_xy(delta)
                    } else {
                        delta
                    };
                    let offset = [
                        (dx * cos as f64 + dy * sin as f64) / scale as f64,
                        (-dx * sin as f64 + dy * cos as f64) / scale as f64,
                    ];
                    reduce_family_offset(family, offset);
                }
            }
            let custom = self.custom_pattern_of(Some(source));
            return HatchModel { selection_root: None,
                plot_viewport: None,
                    plot_style_name: None,
                pattern_origin: source.pattern_origin,
                pattern_base: None,
                custom_pattern: custom,
                render_instance: None,
                boundary: std::sync::Arc::new(rel),
                pattern,
                name,
                color: source.color,
                aci: source.aci,
                line_weight_px: source.line_weight_px,
                angle_offset: angle,
                scale,
                world_origin: origin,
                boundary_wcs: Some(std::sync::Arc::new(wcs)),
                fill_plane: Some(fill_plane),
                fill_plane_boundary: Some(std::sync::Arc::new(local_boundary)),
                boundary_exterior: Some(std::sync::Arc::new(exterior)),
                boundary_sources: Some(boundary_sources),
                boundary_paths: Some(boundary_paths),
                style: self.island_style,
                draw_depth: source.draw_depth,
            };
        }
        // Default: ANSI31 from catalog; fallback to a single 45° family.
        let pat_name = "ANSI31";
        let default_pattern = crate::scene::model::hatch_patterns::find(pat_name)
            .and_then(|e| {
                if let HatchPattern::Pattern(f) = &e.gpu {
                    Some(HatchPattern::Pattern(f.clone()))
                } else {
                    None
                }
            })
            .unwrap_or_else(|| {
                // 45° lines, perpendicular spacing ≈ 5 world units.
                let dy = 5.0_f64 / (45.0_f64.to_radians().cos());
                HatchPattern::Pattern(vec![PatFamily {
                    angle_deg: 45.0,
                    x0: 0.0,
                    y0: 0.0,
                    dx: 0.0,
                    dy,
                    dashes: vec![],
                }])
            });
        // An inherited pattern (at the current origin) fills in what the command did not set.
        let inherited_model = self.inherited.as_ref().map(|inherit| &inherit.model);
        let (name, mut pattern) = if self.user_defined {
            (
                "_USER".to_string(),
                HatchPattern::Pattern(user_defined_families(self.user_double)),
            )
        } else {
            self.pattern_override
                .clone()
                .or_else(|| {
                    inherited_model.map(|model| (model.name.clone(), model.pattern.clone()))
                })
                .unwrap_or_else(|| (pat_name.to_string(), default_pattern))
        };
        let angle = self
            .angle_override
            .or_else(|| inherited_model.map(|model| model.angle_offset))
            .unwrap_or(0.0);
        let scale = if self.user_defined {
            self.spacing_override.unwrap_or(1.0)
        } else {
            self.scale_override
                .or_else(|| inherited_model.map(|model| model.scale))
                .unwrap_or(1.0)
        }
        .max(1.0e-6);
        let origin_local = self.resolved_origin(&rings);
        // The families are offset from the boundary anchor, taken in f64 from the
        // plane-local ring rather than from the f32 copy stored for rendering.
        if let (HatchPattern::Pattern(families), Some(anchor)) =
            (&mut pattern, rings.first().and_then(|ring| ring.first()).copied())
        {
            let (sin, cos) = (angle as f64).sin_cos();
            let dx = origin_local[0] - anchor[0];
            let dy = origin_local[1] - anchor[1];
            let offset = [
                (dx * cos + dy * sin) / scale as f64,
                (-dx * sin + dy * cos) / scale as f64,
            ];
            for family in families {
                let total = [family.x0 + offset[0], family.y0 + offset[1]];
                reduce_family_offset(family, total);
            }
        }
        // AutoCAD stores the pattern origin as each line's base point. Where the
        // pattern's own bases are at its origin, the base is the origin itself.
        let pattern_base = catalog_bases_are_zero(&name).then_some(origin_local);
        let custom = self.custom_pattern_of(inherited_model);
        HatchModel { selection_root: None,
            plot_viewport: None,
                    plot_style_name: None,
            pattern_origin: Some(origin_local),
            pattern_base,
            custom_pattern: custom,
            render_instance: None,
            boundary: std::sync::Arc::new(rel),
            pattern,
            name,
            color: [0.75, 0.75, 0.75, 0.85],
            aci: 0,
            line_weight_px: 1.0,
            angle_offset: angle,
            scale,
            world_origin: origin,
            boundary_wcs: Some(std::sync::Arc::new(wcs)),
            fill_plane: Some(fill_plane),
            fill_plane_boundary: Some(std::sync::Arc::new(local_boundary)),
            boundary_exterior: Some(std::sync::Arc::new(exterior)),
            boundary_sources: Some(boundary_sources),
            boundary_paths: Some(boundary_paths),
            style: self.island_style,
            draw_depth: 0.0,
        }
    }

    fn manual_boundary_path(&self) -> Option<codec::entities::BoundaryPath> {
        use codec::entities::{BoundaryEdge, BoundaryPath, PolylineEdge};
        use codec::types::Vector3;
        if self.manual_pts.len() < 3 {
            return None;
        }
        let vertices = self
            .manual_pts
            .iter()
            .enumerate()
            .map(|(index, point)| {
                Vector3::new(
                    point.x,
                    point.y,
                    self.manual_bulges.get(index).copied().unwrap_or(0.0),
                )
            })
            .collect();
        let mut path = BoundaryPath::new();
        path.add_edge(BoundaryEdge::Polyline(PolylineEdge {
            vertices,
            is_closed: true,
        }));
        Some(path)
    }

    /// The closed polyline a draw boundary keeps when Retain polyline boundary is
    /// Yes: its points in world coordinates, with their bulges.
    fn manual_boundary_polyline(&self) -> Option<codec::entities::LwPolyline> {
        if self.manual_pts.len() < 3 {
            return None;
        }
        let mut polyline = codec::entities::LwPolyline::new();
        polyline.vertices = self
            .manual_pts
            .iter()
            .enumerate()
            .map(|(index, point)| {
                let world = self.plane.to_world(*point);
                let mut vertex = codec::entities::LwVertex::new(codec::types::Vector2::new(
                    world.x, world.y,
                ));
                vertex.bulge = self.manual_bulges.get(index).copied().unwrap_or(0.0);
                vertex
            })
            .collect();
        polyline.is_closed = true;
        Some(polyline)
    }
}


/// The bulge of the arc through three manual points: the kernel's one answer
/// for "which bulge do these three points give" (DU1-007).
fn arc_bulge(start: DVec3, middle: DVec3, end: DVec3) -> Option<f64> {
    kernel::geom2d::polyline_edit::bulge_through_point(
        [start.x, start.y],
        [middle.x, middle.y],
        [end.x, end.y],
    )
}

/// Read a pattern name typed at a prompt: a built-in pattern, else the custom `<name>.pat`
/// on the search path. Names the one it does not have; a broken custom file is named by
/// its file and line.
pub(super) fn read_hatch_pattern(text: &str) -> Result<PatternEntry, String> {
    let name = text.trim();
    if name.is_empty() {
        return Err(t!("Enter a hatch pattern name.").into_owned());
    }
    match hatch_patterns::resolve(name) {
        Ok(Some(entry)) => Ok(entry),
        Ok(None) => Err(crate::tf!("Unknown hatch pattern \"{name}\".", name = name).into_owned()),
        Err(error) => Err(error.describe()),
    }
}

/// Read a pattern angle typed at a prompt, in radians: an angle in the drawing's
/// AUNITS, as `parse_typed_angle` reads it.
pub(super) fn read_hatch_angle(text: &str) -> Result<f64, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(t!("Enter an angle for the hatch pattern.").into_owned());
    }
    crate::entities::common::parse_typed_angle(text)
        .ok_or_else(|| crate::tf!("\"{text}\" is not an angle.", text = text).into_owned())
}

/// Read a pattern scale typed at a prompt: a finite number above zero.
pub(super) fn read_hatch_scale(text: &str) -> Result<f32, String> {
    let text = text.trim();
    if text.is_empty() {
        return Err(t!("Enter a scale factor above zero.").into_owned());
    }
    match text.replace(',', ".").parse::<f32>() {
        Ok(scale) if !scale.is_finite() => Err(t!("Scale must be a finite number.").into_owned()),
        Ok(scale) if scale > 0.0 => Ok(scale),
        Ok(_) => Err(t!("Scale must be greater than zero.").into_owned()),
        Err(_) => Err(crate::tf!("\"{text}\" is not a scale factor.", text = text).into_owned()),
    }
}

/// How far from a boundary object a remove pick may fall, as a fraction of the
/// object's box diagonal.
const REMOVE_APERTURE: f64 = 0.05;

impl HatchCommand {
    /// The value a prompt offers as its default: what the hatch uses now.
    fn value_default(&self, step: Step) -> String {
        let inherited = self.inherited.as_ref().map(|inherit| &inherit.model);
        match step {
            Step::PatternName => {
                if self.user_defined {
                    "_USER".to_string()
                } else {
                    self.pattern_override
                        .as_ref()
                        .map(|(name, _)| name.clone())
                        .or_else(|| inherited.map(|source| source.name.clone()))
                        .unwrap_or_else(|| "ANSI31".to_string())
                }
            }
            Step::PatternScale => self
                .scale_override
                .or_else(|| inherited.map(|source| source.scale))
                .unwrap_or(1.0)
                .to_string(),
            Step::UserSpacing => self.spacing_override.unwrap_or(1.0).to_string(),
            Step::PatternAngle | Step::UserAngle => {
                let radians = self
                    .angle_override
                    .or_else(|| inherited.map(|source| source.angle_offset))
                    .unwrap_or(0.0);
                crate::entities::common::format_angle(f64::from(radians))
            }
            Step::UserDouble => yes_no_label(self.user_double),
            Step::Retain => yes_no_label(self.retain_boundaries),
            Step::IslandDetection => yes_no_label(self.island_detection),
            Step::Associativity => yes_no_label(self.associative),
            Step::Separate => yes_no_label(self.separate_hatches),
            Step::RetainPolyline => yes_no_label(self.retain_polyline),
            Step::StoreOrigin => yes_no_label(self.store_origin),
            Step::Style => self.island_style_label().to_string(),
            Step::Gap => self.gap_tolerance.to_string(),
            Step::BoundarySet => {
                if self.selected_objects.is_empty() {
                    t!("Everything").into_owned()
                } else {
                    t!("New").into_owned()
                }
            }
            Step::Origin => t!("Use current origin").into_owned(),
            Step::OriginExtents => t!("bottom Left").into_owned(),
            Step::DrawOrder => self.draw_order.label(),
            Step::GradientName => gradient_prompt_code(self.gradient.kind, self.gradient.invert).to_string(),
            Step::GradientColour1 => colour_label(&self.gradient.colour1),
            Step::GradientColour2 => self
                .gradient
                .colour2
                .as_ref()
                .map(colour_label)
                .unwrap_or_default(),
            Step::GradientTint => format!("{:.4}", self.gradient.tint),
            Step::GradientAngle => crate::entities::common::format_angle(self.gradient.angle),
            Step::GradientCentre => yes_no_label(self.gradient.centred),
            Step::Colour | Step::ColourRgb => match &self.colour {
                Some(colour) => colour_label(colour),
                None => t!("use current").into_owned(),
            },
            Step::Background | Step::BackgroundRgb => match &self.background {
                Some(colour) => colour_label(colour),
                None => t!("None").into_owned(),
            },
            Step::Layer => self
                .layer
                .clone()
                .unwrap_or_else(|| t!("use current").into_owned()),
            Step::Transparency => match self.transparency {
                Some(transparency) => transparency.label(),
                None => t!("use current").into_owned(),
            },
            Step::Annotative => yes_no_label(self.annotative),
            Step::InheritOrigin => {
                if self.origin_from_source {
                    t!("Use source hatch origin").into_owned()
                } else {
                    t!("Use current origin").into_owned()
                }
            }
            _ => String::new(),
        }
    }

    /// Where the gradient colour prompts go after colour 1 (`second` is false) or colour
    /// 2: colour 2 of a two-colour gradient, else the shade or tint of a one-colour one.
    fn after_gradient_colour(&self, second: bool) -> Step {
        match (second, self.gradient.colour2.is_some()) {
            (false, true) => Step::GradientColour2,
            (false, false) => Step::GradientTint,
            (true, _) => Step::Pick,
        }
    }

    /// The gradient name prompt's answer: `?` lists the names, S and T pick one or two
    /// colours, and a GR_ name picks the gradient kind. Then the colour or angle prompts.
    fn read_gradient_name(&mut self, upper: &str) -> CmdResult {
        match upper {
            "?" => self.gradient_name_list(),
            "S" | "SINGLE COLOR" | "SINGLE" => {
                self.gradient.colour2 = None;
                self.step = Step::GradientColour1;
                CmdResult::NeedPoint
            }
            "T" | "TWO COLOR" | "TWO" => {
                if self.gradient.colour2.is_none() {
                    self.gradient.colour2 = Some(self.gradient.second.clone());
                }
                self.step = Step::GradientColour1;
                CmdResult::NeedPoint
            }
            _ => match read_gradient_code(upper) {
                Some((kind, invert)) => {
                    self.gradient.kind = kind;
                    self.gradient.invert = invert;
                    self.step = Step::GradientAngle;
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError(t!("Unknown gradient name.").into_owned()),
            },
        }
    }

    /// The gradient names the prompt accepts, listed on the command line for `?`.
    fn gradient_name_list(&self) -> CmdResult {
        let names: Vec<String> = GradientKind::CHOICES
            .iter()
            .map(|(kind, invert)| {
                format!(
                    "{} ({})",
                    kind.choice_label(*invert),
                    gradient_prompt_code(*kind, *invert)
                )
            })
            .collect();
        CmdResult::Noted {
            result: Box::new(CmdResult::NeedPoint),
            note: crate::tf!("Gradient names: {}", names.join(", ")).into_owned(),
        }
    }

    /// Answers a gradient colour prompt: a colour, or Truecolor, which asks for red,
    /// green and blue.
    fn read_gradient_colour_answer(&mut self, upper: &str, input: &str, second: bool) -> CmdResult {
        match upper {
            "T" | "TRUECOLOR" => {
                self.step = if second { Step::GradientRgb2 } else { Step::GradientRgb1 };
                CmdResult::NeedPoint
            }
            "CO" | "COLORBOOK" | "COLOURBOOK" => CmdResult::ReportError(colorbook_refusal()),
            _ => match read_gradient_colour(input) {
                Ok(colour) => {
                    if second {
                        self.gradient.second = colour.clone();
                        self.gradient.colour2 = Some(colour);
                        self.step = Step::Pick;
                    } else {
                        self.gradient.colour1 = colour;
                        self.step = self.after_gradient_colour(false);
                    }
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            },
        }
    }

    /// The gradient fill the command's gradient settings describe, over the pattern
    /// model the boundary gives. The colours, shade or tint, kind, angle and centring
    /// are the same values the DXF gradient block stores.
    fn apply_gradient(&self, model: &mut HatchModel) {
        use crate::scene::convert::tess_util::aci_to_rgba;
        let gradient = &self.gradient;
        let colour1 = aci_to_rgba(&gradient.colour1);
        let (color2, tint) = match &gradient.colour2 {
            Some(colour2) => (aci_to_rgba(colour2), None),
            None => (
                crate::scene::gradient_tint_color(colour1, gradient.tint as f32),
                Some(gradient.tint as f32),
            ),
        };
        let kind = gradient.kind;
        let invert = gradient.invert;
        model.pattern = HatchPattern::Gradient {
            angle_deg: gradient.angle.to_degrees() as f32,
            color2,
            kind,
            invert,
            shift: if gradient.centred { 0.0 } else { 1.0 },
            tint,
        };
        model.name = kind.dxf_name(invert).to_string();
        model.color = colour1;
        model.angle_offset = gradient.angle as f32;
    }

    /// The loops a pick at `point` makes now. The island style decides which of
    /// them fill; island detection decides whether islands are found at all.
    fn picked_rings_at(&self, point: [f64; 2]) -> Option<Vec<Vec<[f64; 2]>>> {
        if self.island_detection {
            self.index.picked_loops(&self.boundary_sources, point)
        } else {
            self.index.picked_outer(&self.boundary_sources, point)
        }
    }

    /// Why no closed boundary was found, when a larger gap would have closed one
    /// around `point`. `None` when the point is not enclosed even with every open
    /// end closed.
    fn gap_refusal(&self, point: [f64; 2]) -> Option<String> {
        if !(self.gap_tolerance > 0.0) {
            return None;
        }
        let closed = crate::scene::boundary_faces(&self.boundary_sources, f64::INFINITY);
        let enclosed = OutlineIndex::new(closed)
            .picked_loops(&self.boundary_sources, point)
            .is_some();
        enclosed.then(|| {
            crate::tf!(
                "HATCH: no closed boundary (gap larger than tolerance {}).",
                self.gap_tolerance
            )
            .into_owned()
        })
    }

    fn set_gap_tolerance(&mut self, gap: f64) {
        self.missed = false;
        if gap != self.gap_tolerance {
            self.gap_tolerance = gap;
            self.rebuild_outlines();
        }
    }

    /// Enters draw boundary: the points picked from now make a polygon.
    fn start_manual(&mut self) {
        self.mode = HatchMode::Manual;
        self.manual_pts.clear();
        self.manual_bulges.clear();
        self.manual_arc_mode = false;
        self.manual_arc_midpoint = None;
        self.missed = false;
        self.step = Step::Pick;
    }

    /// Reads a pattern name at the Properties prompt and returns the prompt that
    /// follows. Solid and User defined take their own answers; a catalog name
    /// takes a scale and an angle. The one-line `P` form ignores the step.
    fn read_pattern_name(&mut self, upper: &str) -> Result<Step, String> {
        match upper {
            "U" | "USER" | "USER DEFINED" | "USERDEFINED" => {
                self.gradient_on = false;
                self.user_defined = true;
                self.pattern_override = None;
                self.custom_pattern = false;
                Ok(Step::UserAngle)
            }
            "G" | "GRADIENT" => {
                self.gradient_on = true;
                self.user_defined = false;
                self.pattern_override = None;
                self.custom_pattern = false;
                Ok(Step::GradientName)
            }
            _ => {
                let name = if upper == "S" { "SOLID" } else { upper };
                let entry = read_hatch_pattern(name)?;
                self.gradient_on = false;
                self.user_defined = false;
                // A name the built-in catalog lacks came from a custom .pat file.
                self.custom_pattern = !hatch_patterns::is_builtin(&entry.name);
                self.pattern_override = Some((entry.name.clone(), entry.gpu.clone()));
                Ok(if entry.name.eq_ignore_ascii_case("SOLID") {
                    Step::Pick
                } else {
                    Step::PatternScale
                })
            }
        }
    }

    /// The pattern names the catalog holds, listed on the command line for `?`.
    fn pattern_list(&self) -> CmdResult {
        let names: Vec<&str> = hatch_patterns::catalog()
            .iter()
            .map(|entry| entry.name.as_str())
            .collect();
        CmdResult::Noted {
            result: Box::new(CmdResult::NeedPoint),
            note: crate::tf!("Hatch patterns: {}", names.join(", ")).into_owned(),
        }
    }

    /// Undoes the last picked region, as AutoCAD's Undo at the pick prompt does.
    fn undo_region(&mut self) -> CmdResult {
        if self.point_regions.pop().is_some() {
            CmdResult::NeedPoint
        } else {
            CmdResult::ReportError(t!("Nothing to undo.").into_owned())
        }
    }

    /// Removes the selected object nearest to `point` from the selection that
    /// makes the object regions; the other objects of its loop stay selected and
    /// the regions are traced again from what remains. Only objects are removed:
    /// AutoCAD does not remove the loops that internal points find. A point off
    /// every object is refused.
    fn remove_boundary_at(&mut self, point: [f64; 2]) -> CmdResult {
        let mut best: Option<(f64, Handle)> = None;
        for handle in &self.selected_objects {
            let Some(source) = self.boundary_sources.get(handle) else {
                continue;
            };
            let ends: Vec<[f64; 2]> = source
                .segments
                .iter()
                .flat_map(|segment| [segment.start, segment.end])
                .collect();
            if ends.is_empty() {
                continue;
            }
            let (low, high) = outline_box(&ends);
            let diagonal = ((high[0] - low[0]).powi(2) + (high[1] - low[1]).powi(2)).sqrt();
            let distance = if source.curves.is_empty() {
                source
                    .segments
                    .iter()
                    .map(|segment| kernel::geom2d::distance_to(&Curve::Line(*segment), point))
                    .fold(f64::INFINITY, f64::min)
            } else {
                source
                    .curves
                    .iter()
                    .map(|curve| kernel::geom2d::distance_to(curve, point))
                    .fold(f64::INFINITY, f64::min)
            };
            if distance.is_finite()
                && distance <= REMOVE_APERTURE * diagonal
                && best.map_or(true, |(nearest, _)| distance < nearest)
            {
                best = Some((distance, *handle));
            }
        }
        let Some((_, picked)) = best else {
            return CmdResult::ReportError(t!("Nothing to remove at that point.").into_owned());
        };
        let remaining: Vec<Handle> = self
            .selected_objects
            .iter()
            .copied()
            .filter(|handle| *handle != picked)
            .collect();
        self.set_object_selection(remaining);
        CmdResult::NeedPoint
    }

    /// Keywords the top prompt takes, the one-line script forms included.
    fn top_keyword(&mut self, upper: &str) -> Option<CmdResult> {
        // GRADIENT's prompt takes only Select objects and remove Boundaries; anything else
        // is left to the point reader, which refuses it.
        if self.gradient_command
            && !matches!(
                upper,
                "S" | "SELECT" | "SELECT OBJECTS" | "OBJECTS" | "B" | "R" | "REMOVE" | "REMOVE BOUNDARIES"
            )
        {
            return None;
        }
        match upper {
            "P" | "PROPERTIES" => {
                self.return_to = Step::Pick;
                self.step = Step::PatternName;
                return Some(CmdResult::NeedPoint);
            }
            "S" | "SELECT" | "SELECT OBJECTS" | "OBJECTS" => {
                self.selection_return = Step::Pick;
                self.awaiting_selection = true;
                return Some(CmdResult::NeedPoint);
            }
            "W" | "BOUNDARY" | "DRAW BOUNDARY" => {
                self.step = Step::RetainPolyline;
                return Some(CmdResult::NeedPoint);
            }
            "B" | "R" | "REMOVE" | "REMOVE BOUNDARIES" => {
                if self.object_regions.is_empty() {
                    return Some(CmdResult::ReportError(
                        t!("No boundaries have been created to remove.").into_owned(),
                    ));
                }
                self.step = Step::RemoveBoundaries;
                return Some(CmdResult::NeedPoint);
            }
            "A" | "ADVANCED" => {
                self.return_to = Step::Pick;
                self.step = Step::Advanced;
                return Some(CmdResult::NeedPoint);
            }
            "O" | "ORIGIN" => {
                self.step = Step::Origin;
                return Some(CmdResult::NeedPoint);
            }
            "U" | "UNDO" => return Some(self.undo_region()),
            // The legacy keywords for island style and gap tolerance, which AutoCAD
            // keeps under Advanced.
            "Y" | "ISLAND" => {
                self.return_to = Step::Pick;
                self.step = Step::Style;
                return Some(CmdResult::NeedPoint);
            }
            "G" | "GAP" | "TOLERANCE" => {
                self.return_to = Step::Pick;
                self.step = Step::Gap;
                return Some(CmdResult::NeedPoint);
            }
            "DR" | "D" | "DRAW ORDER" | "DRAWORDER" => {
                self.step = Step::DrawOrder;
                return Some(CmdResult::NeedPoint);
            }
            "CO" | "C" | "COLOR" | "COLOUR" | "HATCH COLOR" | "HATCH COLOUR" => {
                self.step = Step::Colour;
                return Some(CmdResult::NeedPoint);
            }
            "LA" | "LAYER" => {
                self.step = Step::Layer;
                return Some(CmdResult::NeedPoint);
            }
            "T" | "TRANSPARENCY" => {
                self.step = Step::Transparency;
                return Some(CmdResult::NeedPoint);
            }
            "AN" | "ANNOTATIVE" => {
                self.step = Step::Annotative;
                return Some(CmdResult::NeedPoint);
            }
            "I" | "INHERIT" => {
                self.inherit_pending = true;
                self.awaiting_selection = true;
                self.selection_return = Step::Pick;
                return Some(CmdResult::NeedPoint);
            }
            _ => {}
        }
        if let Some(rest) = one_line_argument(upper, 'P') {
            if rest == "?" {
                return Some(self.pattern_list());
            }
            return Some(match self.read_pattern_name(rest) {
                Ok(step) => {
                    if step == Step::GradientName {
                        self.step = step;
                    }
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            });
        }
        if let Some(rest) = one_line_argument(upper, 'Y') {
            return Some(match read_island_style(rest) {
                Ok(style) => {
                    self.island_style = style;
                    self.refresh_object_regions();
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            });
        }
        if let Some(rest) = one_line_argument(upper, 'G') {
            return Some(match read_hatch_gap(rest) {
                Ok(gap) => {
                    self.set_gap_tolerance(gap);
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            });
        }
        None
    }

    /// Answers the Advanced menu's keywords, which open the option's prompt.
    fn advanced_keyword(&mut self, upper: &str) -> Option<CmdResult> {
        self.step = match upper {
            "B" | "BOUNDARY SET" | "BOUNDARY" => Step::BoundarySet,
            "R" | "RETAIN" | "RETAIN BOUNDARY" => Step::Retain,
            "I" | "ISLAND" | "ISLAND DETECTION" => Step::IslandDetection,
            "S" | "STYLE" => {
                self.return_to = Step::Advanced;
                Step::Style
            }
            "A" | "ASSOCIATIVITY" => Step::Associativity,
            "G" | "GAP" | "GAP TOLERANCE" => {
                self.return_to = Step::Advanced;
                Step::Gap
            }
            "H" | "SEPARATE" | "SEPARATE HATCHES" => Step::Separate,
            _ => return None,
        };
        Some(CmdResult::NeedPoint)
    }

    /// Sets the separate hatches answer. Retained boundaries and separate hatches
    /// exclude each other, as before.
    fn set_separate(&mut self, on: bool) {
        self.separate_hatches = on;
        if on {
            self.retain_boundaries = false;
        }
    }

    fn set_retain(&mut self, on: bool) {
        self.retain_boundaries = on;
        if on {
            self.separate_hatches = false;
        }
    }
}


/// Reads an island detection style typed at its prompt: the chip letter or the
/// full word, in any case.
pub(super) fn read_island_style(text: &str) -> Result<codec::entities::HatchStyleType, String> {
    match text.trim().to_ascii_uppercase().as_str() {
        "N" | "NORMAL" => Ok(codec::entities::HatchStyleType::Normal),
        "O" | "OUTER" => Ok(codec::entities::HatchStyleType::Outer),
        "I" | "IGNORE" => Ok(codec::entities::HatchStyleType::Ignore),
        _ => Err(
            crate::tf!("\"{text}\" is not an island detection style.", text = text).into_owned(),
        ),
    }
}

/// Reads a gap tolerance typed at its prompt: a finite distance of zero or more.
pub(super) fn read_hatch_gap(text: &str) -> Result<f64, String> {
    let text = text.trim();
    match text.replace(',', ".").parse::<f64>() {
        Ok(gap) if gap.is_finite() && gap >= 0.0 => Ok(gap),
        _ => Err(crate::tf!(
            "\"{text}\" is not a gap tolerance of zero or more.",
            text = text
        )
        .into_owned()),
    }
}

impl CadCommand for HatchCommand {
    fn name(&self) -> &'static str {
        "HATCH"
    }

    fn hatch_settings(&self) -> Option<(f64, codec::entities::HatchStyleType)> {
        Some((self.gap_tolerance, self.island_style))
    }

    fn inherit_hatch(&mut self, source: Option<HatchInheritSource>) -> CmdResult {
        self.inherit_from(source)
    }

    fn hatch_session_origin(&self) -> Option<[f64; 2]> {
        self.session_origin()
    }

    fn hatch_remembered(&self) -> Option<HatchRemembered> {
        Some(HatchRemembered {
            draw_order: self.draw_order,
            color: self.colour.clone(),
            background: self.background.clone(),
            layer: self.layer.clone(),
            transparency: self.transparency,
            annotative: self.annotative,
            // GRADIENT makes no pattern, so the drawing keeps the HATCH pattern it remembers.
            pattern: if self.gradient_command {
                None
            } else {
                self.pattern_remembered()
            },
            gradient: self.gradient_on.then(|| self.gradient.clone()),
        })
    }

    fn hatch_origin_to_store(&self) -> Option<[f64; 2]> {
        self.stored_origin()
    }

    fn hatch_panel(&self) -> Option<panel::HatchPanel> {
        Some(self.panel_values())
    }

    fn hatch_control_keys(&self, control: &panel::HatchControl) -> Option<Result<Vec<String>, String>> {
        Some(self.control_keys(control))
    }

    fn prompt(&self) -> String {
        if self.awaiting_selection {
            if self.inherit_pending {
                return t!("HATCH  Select a hatch to inherit properties from:").into_owned();
            }
            if self.gradient_command {
                return t!("GRADIENT  Select objects:").into_owned();
            }
            return t!("HATCH  Select objects:").into_owned();
        }
        match self.step {
            Step::Pick => self.pick_prompt(),
            Step::PatternName => t!(
                "HATCH  Enter a pattern name or [?/Solid/User defined/Gradient] <%{current}>:",
                current = self.value_default(Step::PatternName)
            )
            .into_owned(),
            Step::PatternScale => t!(
                "HATCH  Specify a scale for the pattern <%{current}>:",
                current = self.value_default(Step::PatternScale)
            )
            .into_owned(),
            Step::PatternAngle => t!(
                "HATCH  Specify an angle for the pattern <%{current}>:",
                current = self.value_default(Step::PatternAngle)
            )
            .into_owned(),
            Step::UserAngle => t!(
                "HATCH  Specify angle for crosshatch lines <%{current}>:",
                current = self.value_default(Step::UserAngle)
            )
            .into_owned(),
            Step::UserSpacing => t!(
                "HATCH  Specify spacing between the lines <%{current}>:",
                current = self.value_default(Step::UserSpacing)
            )
            .into_owned(),
            Step::UserDouble => t!(
                "HATCH  Double hatch area? [Yes/No] <%{current}>:",
                current = self.value_default(Step::UserDouble)
            )
            .into_owned(),
            Step::Advanced => t!(
                "HATCH  Enter an option [Boundary set/Retain boundary/Island detection/Style/Associativity/Gap tolerance/separate Hatches]:"
            )
            .into_owned(),
            Step::BoundarySet => t!(
                "HATCH  Specify candidate set for boundary [New/Everything] <%{current}>:",
                current = self.value_default(Step::BoundarySet)
            )
            .into_owned(),
            Step::Retain => t!(
                "HATCH  Retain derived boundaries? [Yes/No] <%{current}>:",
                current = self.value_default(Step::Retain)
            )
            .into_owned(),
            Step::IslandDetection => t!(
                "HATCH  Do you want island detection? [Yes/No] <%{current}>:",
                current = self.value_default(Step::IslandDetection)
            )
            .into_owned(),
            Step::RayCasting => t!("HATCH  Enter type of ray casting [Nearest] <Nearest>:").into_owned(),
            Step::Style => t!(
                "HATCH  Enter hatching style [Ignore/Outer/Normal] <%{current}>:",
                current = self.value_default(Step::Style)
            )
            .into_owned(),
            Step::Associativity => t!(
                "HATCH  Do you want associativity? [Yes/No] <%{current}>:",
                current = self.value_default(Step::Associativity)
            )
            .into_owned(),
            Step::Gap => t!(
                "HATCH  Specify a boundary gap tolerance value <%{current}>:",
                current = self.value_default(Step::Gap)
            )
            .into_owned(),
            Step::Separate => t!(
                "HATCH  Create separate hatches? [Yes/No] <%{current}>:",
                current = self.value_default(Step::Separate)
            )
            .into_owned(),
            Step::RetainPolyline => t!(
                "HATCH  Retain polyline boundary? [Yes/No] <%{current}>:",
                current = self.value_default(Step::RetainPolyline)
            )
            .into_owned(),
            Step::Origin => t!(
                "HATCH  [Use current origin/Set new origin/Default to boundary extents] <Use current origin>:"
            )
            .into_owned(),
            Step::OriginPoint => t!("HATCH  Select point:").into_owned(),
            Step::OriginExtents => t!(
                "HATCH  [bottom Left/bottom Right/top rIght/top lEft/Center] <%{current}>:",
                current = self.value_default(Step::OriginExtents)
            )
            .into_owned(),
            Step::StoreOrigin => t!(
                "HATCH  Store as default origin? [Yes/No] <%{current}>:",
                current = self.value_default(Step::StoreOrigin)
            )
            .into_owned(),
            Step::RemoveBoundaries if self.gradient_command => {
                t!("GRADIENT  Select objects to remove (Enter to finish):").into_owned()
            }
            Step::RemoveBoundaries => t!("HATCH  Select objects to remove (Enter to finish):").into_owned(),
            Step::DrawOrder => t!(
                "HATCH  Enter draw order [do Not assign/send to Back/bring to Front/send beHind boundary/bring in front of bounDary] <%{current}>:",
                current = self.value_default(Step::DrawOrder)
            )
            .into_owned(),
            Step::GradientName => t!(
                "HATCH  Enter a gradient name or [?/Single color/Two color] <%{current}>:",
                current = self.value_default(Step::GradientName)
            )
            .into_owned(),
            Step::GradientColour1 => t!(
                "HATCH  New gradient color [Truecolor/COlorbook] <%{current}>:",
                current = self.value_default(Step::GradientColour1)
            )
            .into_owned(),
            Step::GradientColour2 => t!(
                "HATCH  New gradient second color:[Truecolor/COlorbook] <%{current}>:",
                current = self.value_default(Step::GradientColour2)
            )
            .into_owned(),
            Step::GradientRgb1 | Step::GradientRgb2 => t!("HATCH  Red,Green,Blue:").into_owned(),
            Step::GradientTint => t!(
                "HATCH  Specify a shade or tint value (0-1) <%{current}>:",
                current = self.value_default(Step::GradientTint)
            )
            .into_owned(),
            Step::GradientAngle => t!(
                "HATCH  Specify an angle for the gradient <%{current}>:",
                current = self.value_default(Step::GradientAngle)
            )
            .into_owned(),
            Step::GradientAngleSecond => t!("HATCH  Specify second point:").into_owned(),
            Step::GradientCentre => t!(
                "HATCH  Center the gradient [Yes/No] <%{current}>:",
                current = self.value_default(Step::GradientCentre)
            )
            .into_owned(),
            Step::Colour => t!(
                "HATCH  New color [Truecolor/COlorbook/. (for use current)] <%{current}>:",
                current = self.value_default(Step::Colour)
            )
            .into_owned(),
            Step::ColourRgb | Step::BackgroundRgb => t!("HATCH  Red,Green,Blue (0-255):").into_owned(),
            Step::Background => t!(
                "HATCH  New background color [Truecolor/COlorbook/. (for none)] <%{current}>:",
                current = self.value_default(Step::Background)
            )
            .into_owned(),
            Step::Layer => t!(
                "HATCH  Specify layer [. (for use current)] <%{current}>:",
                current = self.value_default(Step::Layer)
            )
            .into_owned(),
            Step::Transparency => t!(
                "HATCH  Specify transparency value (0-90) or [. (for use current)] <%{current}>:",
                current = self.value_default(Step::Transparency)
            )
            .into_owned(),
            Step::Annotative => t!(
                "HATCH  Create annotative hatch [Yes/No] <%{current}>:",
                current = self.value_default(Step::Annotative)
            )
            .into_owned(),
            Step::InheritOrigin => t!(
                "HATCH  [Use current origin/Use source hatch origin] <%{current}>:",
                current = self.value_default(Step::InheritOrigin)
            )
            .into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.awaiting_selection {
            return Vec::new();
        }
        match self.step {
            Step::Pick => match self.mode {
                HatchMode::PickInside => self.pick_options(),
                HatchMode::Manual => self.manual_options(),
            },
            Step::PatternName => vec![
                CmdOption::new("?", "?"),
                CmdOption::new("Solid", "S"),
                CmdOption::new("User defined", "U"),
                CmdOption::new("Gradient", "G"),
            ],
            Step::Advanced => self.advanced_options(),
            Step::BoundarySet => vec![CmdOption::new("New", "N"), CmdOption::new("Everything", "E")],
            Step::RayCasting => vec![CmdOption::new("Nearest", "N")],
            Step::Style => vec![
                CmdOption::new("Ignore", "I"),
                CmdOption::new("Outer", "O"),
                CmdOption::new("Normal", "N"),
            ],
            Step::Retain
            | Step::IslandDetection
            | Step::Associativity
            | Step::Separate
            | Step::UserDouble
            | Step::RetainPolyline
            | Step::StoreOrigin
            | Step::Annotative
            | Step::GradientCentre => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
            Step::Origin => vec![
                CmdOption::new("Use current origin", "U"),
                CmdOption::new("Set new origin", "S"),
                CmdOption::new("Default to boundary extents", "D"),
            ],
            Step::OriginExtents => vec![
                CmdOption::new("bottom Left", "L"),
                CmdOption::new("bottom Right", "R"),
                CmdOption::new("top rIght", "I"),
                CmdOption::new("top lEft", "E"),
                CmdOption::new("Center", "C"),
            ],
            Step::RemoveBoundaries => vec![CmdOption::enter("Finish")],
            Step::DrawOrder => vec![
                CmdOption::new("Do not assign", "N"),
                CmdOption::new("Send to back", "B"),
                CmdOption::new("Bring to front", "F"),
                CmdOption::new("Send behind boundary", "H"),
                CmdOption::new("Bring in front of boundary", "D"),
            ],
            Step::GradientName => vec![
                CmdOption::new("?", "?"),
                CmdOption::new("Single color", "S"),
                CmdOption::new("Two color", "T"),
            ],
            Step::GradientColour1 | Step::GradientColour2 => vec![
                CmdOption::new("Truecolor", "T"),
                CmdOption::new("COlorbook", "CO"),
            ],
            Step::Colour => vec![
                CmdOption::new("Truecolor", "T"),
                CmdOption::new("COlorbook", "CO"),
                CmdOption::new("Use current", "."),
            ],
            Step::Background => vec![
                CmdOption::new("Truecolor", "T"),
                CmdOption::new("COlorbook", "CO"),
                CmdOption::new("None", "."),
            ],
            Step::Layer | Step::Transparency => vec![CmdOption::new("Use current", ".")],
            Step::InheritOrigin => vec![
                CmdOption::new("Use current origin", "U"),
                CmdOption::new("Use source hatch origin", "S"),
            ],
            Step::ColourRgb
            | Step::BackgroundRgb
            | Step::GradientRgb1
            | Step::GradientRgb2
            | Step::GradientTint
            | Step::GradientAngle
            | Step::GradientAngleSecond => Vec::new(),
            Step::PatternScale
            | Step::PatternAngle
            | Step::UserAngle
            | Step::UserSpacing
            | Step::Gap
            | Step::OriginPoint => Vec::new(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let pt = self.plane.to_local(pt);
        if self.awaiting_selection {
            return CmdResult::NeedPoint;
        }
        match self.step {
            Step::Pick => match self.mode {
                HatchMode::PickInside => {
                    let xy = [pt.x, pt.y];
                    match self.picked_rings_at(xy) {
                        Some(rings) => {
                            self.missed = false;
                            self.add_point_region(rings);
                            CmdResult::NeedPoint
                        }
                        None => {
                            self.missed = true;
                            match self.gap_refusal(xy) {
                                Some(message) => CmdResult::ReportError(message),
                                None => CmdResult::NeedPoint,
                            }
                        }
                    }
                }
                HatchMode::Manual => {
                    if self.manual_pts.is_empty() || !self.manual_arc_mode {
                        if !self.manual_pts.is_empty() {
                            self.manual_bulges.push(0.0);
                        }
                        self.manual_pts.push(pt);
                    } else if let Some(middle) = self.manual_arc_midpoint.take() {
                        let start = *self.manual_pts.last().unwrap();
                        self.manual_bulges
                            .push(arc_bulge(start, middle, pt).unwrap_or(0.0));
                        self.manual_pts.push(pt);
                    } else {
                        self.manual_arc_midpoint = Some(pt);
                    }
                    CmdResult::NeedPoint
                }
            },
            Step::OriginPoint => {
                self.origin = OriginChoice::Point([pt.x, pt.y]);
                self.step = Step::StoreOrigin;
                CmdResult::NeedPoint
            }
            Step::RemoveBoundaries => self.remove_boundary_at([pt.x, pt.y]),
            // The gradient angle takes two points, as AutoCAD's -HATCH does: the angle of
            // the line from the first to the second point, in the hatch's plane.
            Step::GradientAngle => {
                self.gradient_angle_first = Some([pt.x, pt.y]);
                self.step = Step::GradientAngleSecond;
                CmdResult::NeedPoint
            }
            Step::GradientAngleSecond => match self.gradient_angle_first.take() {
                Some(first) => {
                    let (dx, dy) = (pt.x - first[0], pt.y - first[1]);
                    if dx == 0.0 && dy == 0.0 {
                        self.gradient_angle_first = Some(first);
                        return CmdResult::ReportError(
                            t!("The second point must differ from the first point.").into_owned(),
                        );
                    }
                    self.gradient.angle = dy.atan2(dx);
                    self.step = Step::GradientCentre;
                    CmdResult::NeedPoint
                }
                None => {
                    self.step = Step::GradientAngle;
                    CmdResult::NeedPoint
                }
            },
            _ => CmdResult::ReportError(
                t!("Enter a value, or press Enter to keep the current one.").into_owned(),
            ),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.awaiting_selection {
            // Enter ends the selection with the objects it has, as AutoCAD's does.
            self.awaiting_selection = false;
            self.step = self.selection_return;
            return CmdResult::NeedPoint;
        }
        match self.step {
            Step::Pick => self.finish(),
            // Enter keeps the gradient's name, colours, tint, angle or centring and asks
            // the next gradient prompt.
            Step::GradientName => {
                self.step = Step::GradientAngle;
                CmdResult::NeedPoint
            }
            Step::GradientColour1 => {
                self.step = self.after_gradient_colour(false);
                CmdResult::NeedPoint
            }
            Step::GradientRgb1 => {
                self.step = self.after_gradient_colour(false);
                CmdResult::NeedPoint
            }
            Step::GradientColour2 | Step::GradientRgb2 | Step::GradientTint | Step::GradientCentre => {
                self.step = Step::Pick;
                CmdResult::NeedPoint
            }
            Step::GradientAngle => {
                self.step = Step::GradientCentre;
                CmdResult::NeedPoint
            }
            Step::GradientAngleSecond => CmdResult::ReportError(
                t!("Specify second point: pick a point or type its coordinates.").into_owned(),
            ),
            Step::PatternName => {
                self.step = if self.user_defined {
                    Step::UserAngle
                } else {
                    Step::PatternScale
                };
                CmdResult::NeedPoint
            }
            Step::PatternScale => {
                self.step = Step::PatternAngle;
                CmdResult::NeedPoint
            }
            Step::PatternAngle | Step::UserDouble | Step::Advanced | Step::RemoveBoundaries => {
                self.step = Step::Pick;
                CmdResult::NeedPoint
            }
            Step::UserAngle => {
                self.step = Step::UserSpacing;
                CmdResult::NeedPoint
            }
            Step::UserSpacing => {
                self.step = Step::UserDouble;
                CmdResult::NeedPoint
            }
            Step::BoundarySet
            | Step::Retain
            | Step::IslandDetection
            | Step::RayCasting
            | Step::Associativity
            | Step::Separate => {
                self.step = Step::Advanced;
                CmdResult::NeedPoint
            }
            Step::Style | Step::Gap => {
                self.step = self.return_to;
                CmdResult::NeedPoint
            }
            Step::RetainPolyline => {
                self.start_manual();
                CmdResult::NeedPoint
            }
            Step::Origin => {
                self.origin = OriginChoice::Current;
                self.store_origin = false;
                self.step = Step::Pick;
                CmdResult::NeedPoint
            }
            Step::OriginPoint => CmdResult::ReportError(
                t!("Select point: pick a point or type its coordinates.").into_owned(),
            ),
            Step::OriginExtents => {
                self.origin = OriginChoice::Extents(ExtentsCorner::BottomLeft);
                self.step = Step::StoreOrigin;
                CmdResult::NeedPoint
            }
            Step::StoreOrigin => {
                self.step = Step::Pick;
                CmdResult::NeedPoint
            }
            // Enter keeps the value the prompt shows.
            Step::DrawOrder
            | Step::Layer
            | Step::Transparency
            | Step::Background
            | Step::Annotative
            | Step::InheritOrigin => {
                self.step = Step::Pick;
                CmdResult::NeedPoint
            }
            Step::Colour => {
                self.step = Step::Background;
                CmdResult::NeedPoint
            }
            Step::ColourRgb | Step::BackgroundRgb => CmdResult::ReportError(
                t!("Enter red,green,blue (0-255).").into_owned(),
            ),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.awaiting_selection
    }

    fn selection_forces_add(&self) -> bool {
        self.awaiting_selection
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if !self.awaiting_selection {
            return CmdResult::Cancel;
        }
        if self.inherit_pending {
            self.inherit_pending = false;
            self.awaiting_selection = false;
            return match handles.first() {
                Some(handle) => CmdResult::HatchInherit(*handle),
                None => CmdResult::ReportError(
                    t!("Select a hatch object to inherit properties from.").into_owned(),
                ),
            };
        }
        self.awaiting_selection = false;
        self.set_object_selection(handles);
        self.step = self.selection_return;
        CmdResult::NeedPoint
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        if matches!(self.mode, HatchMode::Manual) {
            if self.manual_arc_midpoint.take().is_some() {
                return Some(CmdResult::NeedPoint);
            }
            if self.manual_pts.pop().is_some() {
                self.manual_bulges.pop();
                return Some(CmdResult::NeedPoint);
            }
        }
        if matches!(self.mode, HatchMode::PickInside) && self.point_regions.pop().is_some() {
            Some(CmdResult::NeedPoint)
        } else {
            None
        }
    }

    fn hatch_preview_models(&self) -> Option<Vec<HatchModel>> {
        let mut rings = self.combined_rings();
        if matches!(self.mode, HatchMode::Manual) && self.manual_pts.len() >= 3 {
            rings.push(self.manual_pts.iter().map(|point| [point.x, point.y]).collect());
        }
        // The region under the cursor is what a click would add, in the same order.
        for ring in self.hover.iter().flatten() {
            if !rings.contains(ring) {
                rings.push(ring.clone());
            }
        }
        Some(if rings.is_empty() {
            Vec::new()
        } else {
            let mut preview = self.make_hatch(rings);
            preview.color = [0.15, 0.55, 1.0, 0.75];
            vec![preview]
        })
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    /// The gradient angle takes a typed point as AutoCAD's -HATCH does (`0,0` is a point,
    /// not a decimal 0.0), and so does its second point.
    fn takes_typed_points(&self) -> bool {
        matches!(self.step, Step::GradientAngle | Step::GradientAngleSecond)
    }

    /// The layer prompt takes a layer name, which may hold spaces (as CLAYER does):
    /// Space is then a character of the name, and Enter ends it.
    fn input_kind(&self) -> crate::command::InputKind {
        if !self.awaiting_selection && self.step == Step::Layer {
            crate::command::InputKind::FreeText
        } else {
            crate::command::InputKind::SingleToken
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let input = text.trim();
        let upper = input.to_ascii_uppercase();
        if self.awaiting_selection {
            return None;
        }
        if matches!(self.mode, HatchMode::Manual) && self.step == Step::Pick {
            return match upper.as_str() {
                "A" | "ARC" => {
                    self.manual_arc_mode = true;
                    self.manual_arc_midpoint = None;
                    Some(CmdResult::NeedPoint)
                }
                "L" | "LINE" => {
                    self.manual_arc_mode = false;
                    self.manual_arc_midpoint = None;
                    Some(CmdResult::NeedPoint)
                }
                "C" | "CLOSE" if self.manual_pts.len() >= 3 => Some(self.on_enter()),
                _ => None,
            };
        }
        match self.step {
            Step::Pick => self.top_keyword(&upper),
            Step::PatternName => {
                if upper == "?" {
                    return Some(self.pattern_list());
                }
                Some(match self.read_pattern_name(&upper) {
                    Ok(step) => {
                        self.step = step;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                })
            }
            Step::PatternScale => Some(match read_hatch_scale(&upper) {
                Ok(scale) => {
                    self.scale_override = Some(scale);
                    self.step = Step::PatternAngle;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::PatternAngle => Some(match read_hatch_angle(&upper) {
                Ok(radians) => {
                    self.angle_override = Some(radians as f32);
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::UserAngle => Some(match read_hatch_angle(&upper) {
                Ok(radians) => {
                    self.angle_override = Some(radians as f32);
                    self.step = Step::UserSpacing;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::UserSpacing => Some(match read_hatch_spacing(&upper) {
                Ok(spacing) => {
                    self.spacing_override = Some(spacing);
                    self.step = Step::UserDouble;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::UserDouble => Some(match read_yes_no(&upper) {
                Ok(double) => {
                    self.user_double = double;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Advanced => self.advanced_keyword(&upper),
            Step::BoundarySet => match upper.as_str() {
                "N" | "NEW" => {
                    self.selection_return = Step::Advanced;
                    self.awaiting_selection = true;
                    Some(CmdResult::NeedPoint)
                }
                "E" | "EVERYTHING" => {
                    self.set_object_selection(Vec::new());
                    self.step = Step::Advanced;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Step::Retain => Some(match read_yes_no(&upper) {
                Ok(on) => {
                    self.set_retain(on);
                    self.step = Step::Advanced;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Associativity => Some(match read_yes_no(&upper) {
                Ok(on) => {
                    self.associative = on;
                    self.step = Step::Advanced;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Separate => Some(match read_yes_no(&upper) {
                Ok(on) => {
                    self.set_separate(on);
                    self.step = Step::Advanced;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::IslandDetection => Some(match read_yes_no(&upper) {
                Ok(on) => {
                    self.set_island_detection(on);
                    self.step = if on { Step::Advanced } else { Step::RayCasting };
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::RayCasting => match upper.as_str() {
                "N" | "NEAREST" => {
                    self.step = Step::Advanced;
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError(
                    t!("Only the Nearest ray casting type is supported.").into_owned(),
                )),
            },
            Step::Style => Some(match read_island_style(&upper) {
                Ok(style) => {
                    self.island_style = style;
                    self.refresh_object_regions();
                    self.step = self.return_to;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Gap => Some(match read_hatch_gap(&upper) {
                Ok(gap) => {
                    self.set_gap_tolerance(gap);
                    self.step = self.return_to;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::RetainPolyline => Some(match read_yes_no(&upper) {
                Ok(on) => {
                    self.retain_polyline = on;
                    self.start_manual();
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Origin => match upper.as_str() {
                "U" | "USE CURRENT ORIGIN" | "CURRENT" => {
                    self.origin = OriginChoice::Current;
                    self.store_origin = false;
                    self.step = Step::Pick;
                    Some(CmdResult::NeedPoint)
                }
                "S" | "SET NEW ORIGIN" | "SET" => {
                    self.step = Step::OriginPoint;
                    Some(CmdResult::NeedPoint)
                }
                "D" | "DEFAULT TO BOUNDARY EXTENTS" | "DEFAULT" | "EXTENTS" => {
                    self.step = Step::OriginExtents;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Step::OriginPoint => Some(match read_origin_point(&upper) {
                Ok(point) => {
                    self.origin = OriginChoice::Point(point);
                    self.step = Step::StoreOrigin;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::OriginExtents => match ExtentsCorner::from_text(&upper) {
                Some(corner) => {
                    self.origin = OriginChoice::Extents(corner);
                    self.step = Step::StoreOrigin;
                    Some(CmdResult::NeedPoint)
                }
                None => None,
            },
            Step::StoreOrigin => Some(match read_yes_no(&upper) {
                Ok(store) => {
                    self.store_origin = store;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::DrawOrder => Some(match read_hatch_draw_order(input) {
                Ok(order) => {
                    self.draw_order = order;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::GradientName => Some(self.read_gradient_name(&upper)),
            Step::GradientColour1 | Step::GradientColour2 => Some(
                self.read_gradient_colour_answer(&upper, input, self.step == Step::GradientColour2),
            ),
            Step::GradientRgb1 => Some(match read_hatch_rgb(input) {
                Ok(colour) => {
                    self.gradient.colour1 = colour;
                    self.step = self.after_gradient_colour(false);
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::GradientRgb2 => Some(match read_hatch_rgb(input) {
                Ok(colour) => {
                    self.gradient.second = colour.clone();
                    self.gradient.colour2 = Some(colour);
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::GradientTint => Some(match read_gradient_tint(input) {
                Ok(tint) => {
                    self.gradient.tint = tint;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::GradientAngle => Some(match read_hatch_angle(&upper) {
                Ok(radians) => {
                    self.gradient.angle = radians;
                    self.step = Step::GradientCentre;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            // Only a point answers the second point; a typed value is left to the point
            // reader, which refuses it.
            Step::GradientAngleSecond => None,
            Step::GradientCentre => Some(match read_yes_no(&upper) {
                Ok(centred) => {
                    self.gradient.centred = centred;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Colour => Some(match upper.as_str() {
                "T" | "TRUECOLOR" => {
                    self.step = Step::ColourRgb;
                    CmdResult::NeedPoint
                }
                "CO" | "COLORBOOK" | "COLOURBOOK" => {
                    CmdResult::ReportError(colorbook_refusal())
                }
                "." => {
                    self.colour = None;
                    self.colour_answered = true;
                    self.step = Step::Background;
                    CmdResult::NeedPoint
                }
                _ => match read_hatch_colour(input) {
                    Ok(colour) => {
                        self.colour = Some(colour);
                        self.colour_answered = true;
                        self.step = Step::Background;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                },
            }),
            Step::ColourRgb => Some(match read_hatch_rgb(input) {
                Ok(colour) => {
                    self.colour = Some(colour);
                    self.colour_answered = true;
                    self.step = Step::Background;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Background => Some(match upper.as_str() {
                "T" | "TRUECOLOR" => {
                    self.step = Step::BackgroundRgb;
                    CmdResult::NeedPoint
                }
                "CO" | "COLORBOOK" | "COLOURBOOK" => {
                    CmdResult::ReportError(colorbook_refusal())
                }
                "." | "NONE" => {
                    self.background = None;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                _ => match read_hatch_background(input) {
                    Ok(colour) => {
                        self.background = Some(colour);
                        self.step = Step::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                },
            }),
            Step::BackgroundRgb => Some(match read_hatch_rgb(input) {
                Ok(colour) => {
                    self.background = Some(colour);
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Layer => Some(if upper == "." {
                self.layer = None;
                self.layer_answered = true;
                self.step = Step::Pick;
                CmdResult::NeedPoint
            } else {
                match self
                    .layer_names
                    .iter()
                    .find(|layer| layer.eq_ignore_ascii_case(input))
                    .cloned()
                {
                    Some(layer) => {
                        self.layer = Some(layer);
                        self.layer_answered = true;
                        self.step = Step::Pick;
                        CmdResult::NeedPoint
                    }
                    None => {
                        let name = input;
                        CmdResult::ReportError(
                            crate::tf!("HATCH: layer \"{name}\" does not exist.", name = name)
                                .into_owned(),
                        )
                    }
                }
            }),
            Step::InheritOrigin => match upper.as_str() {
                "U" | "USE CURRENT ORIGIN" | "CURRENT" => {
                    self.origin_from_source = false;
                    self.step = Step::Pick;
                    Some(CmdResult::NeedPoint)
                }
                "S" | "USE SOURCE HATCH ORIGIN" | "SOURCE" => {
                    self.origin_from_source = true;
                    self.step = Step::Pick;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Step::Annotative => Some(match read_yes_no(input) {
                Ok(on) => {
                    self.annotative = on;
                    self.step = Step::Pick;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            Step::Transparency => Some(if upper == "." {
                self.transparency = None;
                self.transparency_answered = true;
                self.step = Step::Pick;
                CmdResult::NeedPoint
            } else {
                match read_hatch_transparency(input) {
                    Ok(transparency) => {
                        self.transparency = Some(transparency);
                        self.transparency_answered = true;
                        self.step = Step::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                }
            }),
            Step::RemoveBoundaries => None,
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.hover = match self.mode {
            HatchMode::PickInside if self.step == Step::Pick && !self.awaiting_selection => {
                let local = self.plane.to_local(pt);
                self.picked_rings_at([local.x, local.y])
            }
            _ => None,
        };
        if let HatchMode::Manual = &self.mode {
            if self.manual_pts.is_empty() {
                return None;
            }
            let mut pts: Vec<[f64; 3]> = self
                .manual_pts
                .iter()
                .map(|&p| self.plane.to_world(p).to_array())
                .collect();
            pts.push(pt.to_array());
            pts.push(self.plane.to_world(self.manual_pts[0]).to_array());
            return Some(WireModel::solid_f64(
                "rubber_band".into(),
                pts,
                WireModel::PREVIEW,
                false,
            ));
        }
        None
    }
}

impl HatchCommand {
    /// The top prompt's text, in the mode the command is in.
    fn pick_prompt(&self) -> String {
        match self.mode {
            HatchMode::PickInside => {
                let miss = if !self.missed {
                    std::borrow::Cow::Borrowed("")
                } else if self.selected_objects.is_empty() {
                    t!("  ⚠ No closed boundary found.")
                } else {
                    t!("  ⚠ Selection has no closed boundary.")
                };
                if self.gradient_command {
                    return t!(
                        "GRADIENT  Pick internal point or [Select objects/remove Boundaries]:%{miss}",
                        miss = miss
                    )
                    .into_owned();
                }
                t!(
                    "HATCH  Specify internal point or [Properties/Select objects/draW boundary/remove Boundaries/Advanced/DRaw order/Origin/ANnotative/hatch COlor/LAyer/Transparency]:%{miss}",
                    miss = miss
                )
                .into_owned()
            }
            HatchMode::Manual => {
                if self.manual_pts.is_empty() {
                    t!("HATCH  Boundary point 1:").into_owned()
                } else {
                    let n = self.manual_pts.len() + 1;
                    t!("HATCH  Point %{n}:", n = n).into_owned()
                }
            }
        }
    }

    /// The chips of the top prompt: the options AutoCAD's -HATCH offers there, and
    /// Undo and Accept once a region is picked.
    fn pick_options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.gradient_command {
            return vec![
                CmdOption::new("Select objects", "S"),
                CmdOption::new("Remove boundaries", "B"),
            ];
        }
        let mut options = vec![
            CmdOption::new("Properties", "P"),
            CmdOption::new("Select objects", "S"),
            CmdOption::new("Draw boundary", "W"),
            CmdOption::new("Remove boundaries", "B"),
            CmdOption::new("Advanced", "A"),
            CmdOption::new("Draw order", "DR"),
            CmdOption::new("Origin", "O"),
            CmdOption::new("ANnotative", "AN"),
            CmdOption::new("Hatch color", "CO"),
            CmdOption::new("Layer", "LA"),
            CmdOption::new("Transparency", "T"),
            CmdOption::new("Inherit", "I"),
        ];
        if self.region_count() > 0 {
            options.push(CmdOption::new("Undo", "U"));
            options.push(CmdOption::enter("Accept"));
        }
        options
    }

    /// The chips of draw boundary: the arc and line modes, and Close and Accept
    /// once three points are picked.
    fn manual_options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        let mut options = vec![CmdOption::new(
            if self.manual_arc_mode { "Line" } else { "Arc" },
            if self.manual_arc_mode { "L" } else { "A" },
        )];
        if self.manual_pts.len() >= 3 {
            options.push(CmdOption::new("Close", "C"));
            options.push(CmdOption::enter("Accept"));
        }
        options
    }

    /// The chips of the Advanced menu, each with its current value.
    fn advanced_options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        vec![
            CmdOption::new(
                &crate::tf!("Boundary set: {}", self.value_default(Step::BoundarySet)),
                "B",
            ),
            CmdOption::new(
                &crate::tf!("Retain boundary: {}", self.value_default(Step::Retain)),
                "R",
            ),
            CmdOption::new(
                &crate::tf!("Island detection: {}", self.value_default(Step::IslandDetection)),
                "I",
            ),
            CmdOption::new(&crate::tf!("Style: {}", self.island_style_label()), "S"),
            CmdOption::new(
                &crate::tf!("Associativity: {}", self.value_default(Step::Associativity)),
                "A",
            ),
            CmdOption::new(&crate::tf!("Gap tolerance: {}", self.gap_tolerance), "G"),
            CmdOption::new(
                &crate::tf!("Separate hatches: {}", self.value_default(Step::Separate)),
                "H",
            ),
            CmdOption::enter("Back"),
        ]
    }

    /// Enter at the top prompt: the picked regions and the selected objects make
    /// the hatch, or nothing is made when there is none.
    fn finish(&mut self) -> CmdResult {
        if matches!(self.mode, HatchMode::Manual) && self.manual_pts.len() >= 3 {
            let ring = self.manual_pts.iter().map(|p| [p.x, p.y]).collect();
            self.add_point_region(vec![ring]);
        }
        let rings = self.combined_rings();
        if rings.is_empty() {
            return CmdResult::Cancel;
        }
        let style = self.style();
        if matches!(self.mode, HatchMode::Manual) {
            let mut hatch = self.make_hatch(rings);
            if let Some(path) = self.manual_boundary_path() {
                hatch.boundary_paths = Some(std::sync::Arc::new(vec![path]));
            }
            if self.retain_polyline {
                if let Some(polyline) = self.manual_boundary_polyline() {
                    return CmdResult::CommitHatchWithBoundaries {
                        hatch,
                        boundaries: vec![codec::EntityType::LwPolyline(polyline)],
                        style,
                    };
                }
            }
            return CmdResult::CommitStyledHatch { hatch, style };
        }
        if self.separate_hatches && !self.retain_boundaries {
            let hatches = self
                .point_regions
                .iter()
                .chain(self.object_regions.iter())
                .cloned()
                .map(|region| self.make_hatch(region))
                .collect();
            CmdResult::CommitHatches { hatches, style }
        } else if self.retain_boundaries {
            CmdResult::CommitHatchWithBoundaries {
                hatch: self.make_hatch(rings.clone()),
                boundaries: crate::scene::boundary_entities_from_sources(
                    &rings,
                    self.plane,
                    &self.boundary_sources,
                    1.0e-6,
                ),
                style,
            }
        } else {
            CmdResult::CommitStyledHatch {
                hatch: self.make_hatch(rings),
                style,
            }
        }
    }

    /// The appearance this HATCH is made with: the layer, colour, transparency and
    /// background its options set, "use current" for the rest. An inherited hatch's
    /// colour and transparency stand in for "use current".
    fn style(&self) -> HatchStyle {
        let inherit = self.inherited.as_ref();
        let color = match (inherit, self.colour_answered, &self.colour) {
            (Some(source), false, _) => source.color.clone(),
            (_, _, Some(colour)) => colour.clone(),
            _ => self.current_colour.clone(),
        };
        let transparency = match (inherit, self.transparency_answered, self.transparency) {
            (Some(source), false, _) => source.transparency,
            (_, _, Some(choice)) => choice.transparency(),
            _ => self.current_transparency,
        };
        let layer = match (inherit.and_then(|source| source.layer.clone()), self.layer_answered) {
            (Some(layer), false) => layer,
            _ => self
                .layer
                .clone()
                .unwrap_or_else(|| self.current_layer.clone()),
        };
        HatchStyle {
            layer,
            color,
            transparency,
            background: self.background.clone(),
            draw_order: self.draw_order,
            annotative: self.annotative,
        }
    }
}


// ── BOUNDARY command ───────────────────────────────────────────────────────

pub struct BoundaryCommand {
    sources: rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
    active_sources: rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
    restrict_sources: bool,
    index: OutlineIndex,
    point_regions: Vec<Vec<Vec<[f64; 2]>>>,
    selected_objects: Vec<Handle>,
    mode: BoundaryMode,
    island_style: BoundaryIslandStyle,
    gap_tolerance: f64,
    plane: WorkingPlane,
    missed: bool,
    output_region: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundaryMode {
    PickInside,
    Advanced,
    ObjectType,
    SelectObjects,
    GapTolerance { return_to_selection: bool },
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BoundaryIslandStyle {
    Normal,
    Outer,
    Ignore,
}

impl BoundaryCommand {
    pub fn new(
        sources: rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>,
        selected_objects: Vec<Handle>,
        plane: WorkingPlane,
    ) -> Self {
        let outlines = crate::scene::boundary_faces(&sources, 1.0e-6);
        let mut command = Self {
            sources,
            active_sources: rustc_hash::FxHashMap::default(),
            restrict_sources: false,
            index: OutlineIndex::new(outlines),
            point_regions: Vec::new(),
            selected_objects: Vec::new(),
            mode: BoundaryMode::PickInside,
            island_style: BoundaryIslandStyle::Normal,
            gap_tolerance: 1.0e-6,
            plane,
            missed: false,
            output_region: false,
        };
        if !selected_objects.is_empty() {
            command.set_boundary_set(selected_objects);
        }
        command
    }

    fn set_boundary_set(&mut self, handles: Vec<Handle>) {
        let restrict_sources = !handles.is_empty();
        let selected_sources: rustc_hash::FxHashMap<_, _> = handles
            .iter()
            .filter_map(|handle| self.sources.get(handle).cloned().map(|source| (*handle, source)))
            .collect();
        self.active_sources = selected_sources;
        self.restrict_sources = restrict_sources;
        let sources = if self.restrict_sources {
            &self.active_sources
        } else {
            &self.sources
        };
        self.index = OutlineIndex::new(crate::scene::boundary_faces(sources, self.gap_tolerance));
        self.missed = !handles.is_empty() && self.index.is_empty();
        self.selected_objects = handles;
        self.point_regions.clear();
    }

    fn rebuild_faces(&mut self) {
        self.set_boundary_set(self.selected_objects.clone());
    }

    fn region_count(&self) -> usize {
        self.point_regions.len()
    }

    fn island_label(&self) -> &'static str {
        match self.island_style {
            BoundaryIslandStyle::Normal => "Normal",
            BoundaryIslandStyle::Outer => "Outer",
            BoundaryIslandStyle::Ignore => "Ignore",
        }
    }

    /// The region a pick at `point` makes under the boundary island style: the
    /// same island rule HATCH picks by, on the outlines this command indexed.
    fn picked_region(&self, point: [f64; 2]) -> Option<Vec<Vec<[f64; 2]>>> {
        let style = match self.island_style {
            BoundaryIslandStyle::Normal => codec::entities::HatchStyleType::Normal,
            BoundaryIslandStyle::Outer => codec::entities::HatchStyleType::Outer,
            BoundaryIslandStyle::Ignore => codec::entities::HatchStyleType::Ignore,
        };
        self.index.picked_rings(self.output_sources(), point, style)
    }

    fn add_point_region(&mut self, region: Vec<Vec<[f64; 2]>>) {
        if !self.point_regions.iter().any(|existing| existing == &region) {
            self.point_regions.push(region);
        }
    }

    fn output_sources(&self) -> &rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource> {
        if self.restrict_sources {
            &self.active_sources
        } else {
            &self.sources
        }
    }

    /// Why the picked `rings` cannot become a boundary entity, or `None` when
    /// they can. Checked when the point is picked, so every region kept for
    /// the commit is one that the commit builds.
    fn region_failure(&self, rings: &[Vec<[f64; 2]>]) -> Option<String> {
        let sources = self.output_sources();
        if self.output_region {
            return crate::scene::model::presspull_model::boundary_region(
                sources, rings, self.plane,
            )
            .is_none()
            .then(|| crate::t!("the boundary does not form a valid region").into_owned());
        }
        crate::scene::boundary_polyline_entities(
            std::slice::from_ref(&rings.to_vec()),
            self.plane,
            sources,
            self.gap_tolerance,
        )
        .is_empty()
        .then(|| crate::t!("the boundary has fewer than three distinct points").into_owned())
    }

    fn make_entities(&self) -> Vec<codec::EntityType> {
        let sources = self.output_sources();
        if self.output_region {
            return self.point_regions.iter().filter_map(|rings| {
                crate::scene::model::presspull_model::boundary_region(
                    sources,
                    rings,
                    self.plane,
                )
            }).collect();
        }
        crate::scene::boundary_polyline_entities(
            &self.point_regions,
            self.plane,
            sources,
            self.gap_tolerance,
        )
    }
}

impl CadCommand for BoundaryCommand {
    fn name(&self) -> &'static str {
        "BOUNDARY"
    }

    fn prompt(&self) -> String {
        let miss = if self.missed {
            t!("  ⚠ No closed boundary found.").into_owned()
        } else {
            String::new()
        };
        match self.mode {
            BoundaryMode::PickInside => {
                format!("BOUNDARY  Specify internal point or [Advanced options]:{miss}")
            }
            BoundaryMode::Advanced=>"BOUNDARY  Enter an option [Object type]:".into(),
            BoundaryMode::ObjectType=>format!("BOUNDARY  Enter type of boundary object [Region/Polyline] <{}>:",if self.output_region{"Region"}else{"Polyline"}),
            BoundaryMode::SelectObjects => {
                t!("%{cmd}  Select objects:", cmd = self.name()).into_owned()
            }
            BoundaryMode::GapTolerance { .. } => format!(
                "BOUNDARY  {} <{}>:",
                t!("Tolerance"),
                self.gap_tolerance
            ),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.mode==BoundaryMode::Advanced {return vec![CmdOption::new("Object type","O")];}
        if self.mode==BoundaryMode::ObjectType {return vec![CmdOption::new("Region","R"),CmdOption::new("Polyline","P")];}
        if matches!(self.mode, BoundaryMode::GapTolerance { .. }) {
            return Vec::new();
        }
        if matches!(self.mode, BoundaryMode::SelectObjects) {
            return vec![CmdOption::enter(t!("Accept").as_ref())];
        }
        let island = format!(
            "{}: {}",
            t!("Island detection style"),
            t!(self.island_label())
        );
        let mut options = vec![
            CmdOption::new("Advanced options", "A"),
            CmdOption::new(t!("Boundary").as_ref(), "O"),
            CmdOption::new(&island, "S"),
            CmdOption::new(t!("Tolerance").as_ref(), "G"),
        ];
        if self.region_count() > 0 {
            options.push(CmdOption::enter("Accept"));
        }
        options
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if matches!(self.mode, BoundaryMode::PickInside) {
            let local = self.plane.to_local(pt);
            match self.picked_region([local.x, local.y]) {
                Some(region) => {
                    if let Some(reason) = self.region_failure(&region) {
                        return CmdResult::ReportError(
                            crate::tf!(
                                "BOUNDARY: {reason}. This point was not used.",
                                reason = reason
                            )
                            .into_owned(),
                        );
                    }
                    self.missed = false;
                    self.add_point_region(region);
                }
                None => {
                    self.missed = true;
                    return CmdResult::ReportError(
                        crate::t!("BOUNDARY: no closed boundary found at this point.").into_owned(),
                    );
                }
            }
        }
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.mode==BoundaryMode::ObjectType {self.mode=BoundaryMode::Advanced;return CmdResult::NeedPoint;}
        if self.mode==BoundaryMode::Advanced {self.mode=BoundaryMode::PickInside;return CmdResult::NeedPoint;}
        if let BoundaryMode::GapTolerance { return_to_selection } = self.mode {
            self.mode = if return_to_selection {
                BoundaryMode::SelectObjects
            } else {
                BoundaryMode::PickInside
            };
            return CmdResult::NeedPoint;
        }
        if matches!(self.mode, BoundaryMode::SelectObjects) {
            self.mode = BoundaryMode::PickInside;
            return CmdResult::NeedPoint;
        }
        let entities = self.make_entities();
        if entities.is_empty() {
            CmdResult::CancelWithMessage(
                crate::t!("BOUNDARY: no boundary was created. Pick a point inside a closed boundary first.")
                    .into_owned(),
            )
        } else {
            CmdResult::CommitEntitiesAndExit(entities)
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if matches!(self.mode, BoundaryMode::GapTolerance { .. }) {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn dyn_commit_as_text(&self) -> bool {
        matches!(self.mode, BoundaryMode::GapTolerance { .. })
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.mode==BoundaryMode::Advanced {
            if matches!(text.trim().to_ascii_uppercase().as_str(),"O"|"OBJECT"|"OBJECT TYPE") {self.mode=BoundaryMode::ObjectType;}
            return Some(CmdResult::NeedPoint);
        }
        if self.mode==BoundaryMode::ObjectType {
            match text.trim().to_ascii_uppercase().as_str(){
                "R"|"REGION"=>self.output_region=true,
                "P"|"POLYLINE"=>self.output_region=false,
                _=>return Some(CmdResult::NeedPoint),
            }
            self.mode=BoundaryMode::Advanced;return Some(CmdResult::NeedPoint);
        }
        if let BoundaryMode::GapTolerance { return_to_selection } = self.mode {
            // A value that is not a gap of zero or more is named and the prompt stays.
            let gap = match read_hatch_gap(text) {
                Ok(gap) => gap,
                Err(message) => return Some(CmdResult::ReportError(message)),
            };
            self.gap_tolerance = gap;
            self.rebuild_faces();
            self.mode = if return_to_selection {
                BoundaryMode::SelectObjects
            } else {
                BoundaryMode::PickInside
            };
            return Some(CmdResult::NeedPoint);
        }
        match text.trim().to_ascii_uppercase().as_str() {
            "A"|"ADVANCED"=>self.mode=BoundaryMode::Advanced,
            "O" | "OBJECT" | "OBJECTS" => {
                self.mode = BoundaryMode::SelectObjects;
                self.missed = false;
            }
            "I" | "INTERNAL" | "POINTS" => {
                self.mode = BoundaryMode::PickInside;
                self.missed = false;
            }
            "S" | "ISLAND" | "ISLANDS" => {
                let style = match self.island_style {
                    BoundaryIslandStyle::Normal => BoundaryIslandStyle::Outer,
                    BoundaryIslandStyle::Outer => BoundaryIslandStyle::Ignore,
                    BoundaryIslandStyle::Ignore => BoundaryIslandStyle::Normal,
                };
                self.island_style = style;
                self.point_regions.clear();
            }
            "NORMAL" => {
                self.island_style = BoundaryIslandStyle::Normal;
                self.point_regions.clear();
            }
            "OUTER" => {
                self.island_style = BoundaryIslandStyle::Outer;
                self.point_regions.clear();
            }
            "IGNORE" => {
                self.island_style = BoundaryIslandStyle::Ignore;
                self.point_regions.clear();
            }
            "G" | "GAP" | "TOLERANCE" => {
                self.mode = BoundaryMode::GapTolerance {
                    return_to_selection: matches!(self.mode, BoundaryMode::SelectObjects),
                };
            }
            _ => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.mode, BoundaryMode::SelectObjects)
    }

    fn selection_forces_add(&self) -> bool {
        matches!(self.mode, BoundaryMode::SelectObjects)
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if matches!(self.mode, BoundaryMode::SelectObjects) {
            self.set_boundary_set(handles);
            CmdResult::NeedPoint
        } else {
            CmdResult::Cancel
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        if matches!(self.mode, BoundaryMode::PickInside) {
            self.point_regions.pop().map(|_| CmdResult::NeedPoint)
        } else {
            None
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        if !matches!(self.mode, BoundaryMode::PickInside) {
            return None;
        }
        let local = self.plane.to_local(pt);
        let hovered = self.picked_region([local.x, local.y]);
        let mut rings: Vec<&Vec<[f64; 2]>> = Vec::new();
        for ring in self.point_regions.iter().flat_map(|region| region.iter()) {
            if !rings.iter().any(|existing| *existing == ring) {
                rings.push(ring);
            }
        }
        if let Some(region) = &hovered {
            for ring in region {
                if !rings.iter().any(|existing| *existing == ring) {
                    rings.push(ring);
                }
            }
        }
        if rings.is_empty() {
            return None;
        }
        let mut points = Vec::new();
        for ring in rings {
            if !points.is_empty() {
                points.push([f64::NAN; 3]);
            }
            for [x, y] in ring {
                points.push(self.plane.to_world(DVec3::new(*x, *y, 0.0)).to_array());
            }
            if let Some([x, y]) = ring.first() {
                points.push(self.plane.to_world(DVec3::new(*x, *y, 0.0)).to_array());
            }
        }
        Some(WireModel::solid_f64(
            "boundary_preview".into(),
            points,
            WireModel::PREVIEW,
            false,
        ))
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["BOUNDARY"] });  // BoundaryCommand
inventory::submit!(crate::command::CommandRegistration { names: &["GRADIENT"] });  // HatchCommand in gradient mode
inventory::submit!(crate::command::CommandRegistration { names: &["HATCH"] });  // HatchCommand

#[cfg(test)]
mod tests {
    use super::*;
    use codec::EntityType;

    #[test]
    fn survey_manual_preview_matches_committed_boundary() {
        // A 3 by 4 rectangle near the survey point; .6875 = 11/16 and
        // .125 = 1/8 keep its vertices exact in double-single storage.
        let base = DVec3::new(512345.6875, 3456789.125, 0.0);
        let corners = [
            base,
            base + DVec3::X * 3.0,
            base + DVec3::new(3.0, 4.0, 0.0),
            base + DVec3::Y * 4.0,
        ];
        let mut command = HatchCommand::new(
            Vec::new(),
            Default::default(),
            Vec::new(),
            None,
            WorkingPlane::default(),
        );
        assert!(matches!(
            command.on_text_input("W"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_text_input("N"),
            Some(CmdResult::NeedPoint)
        ));
        for point in &corners[..3] {
            assert!(matches!(command.on_point(*point), CmdResult::NeedPoint));
        }
        let preview = command
            .on_mouse_move(corners[3])
            .expect("manual boundary preview");
        assert!(matches!(command.on_point(corners[3]), CmdResult::NeedPoint));
        let CmdResult::CommitStyledHatch { hatch, .. } = command.on_enter() else {
            panic!("manual hatch must commit");
        };
        let paths = hatch.boundary_paths.as_ref().expect("exact hatch boundary");
        let codec::entities::BoundaryEdge::Polyline(boundary) = &paths[0].edges[0] else {
            panic!("manual boundary must be a polyline");
        };
        assert_eq!(boundary.vertices.len(), corners.len());
        let source = [corners[0], corners[1], corners[2], corners[3], corners[0]];
        assert_eq!(preview.points.len(), source.len());
        assert_eq!(preview.points_low.len(), source.len());
        for (index, ((high, low), expected)) in preview
            .points
            .iter()
            .zip(&preview.points_low)
            .zip(source)
            .enumerate()
        {
            let shown =
                DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from));
            assert!(shown.abs_diff_eq(expected, 1e-6));
            let vertex = boundary.vertices[index % corners.len()];
            assert!(shown.abs_diff_eq(DVec3::new(vertex.x, vertex.y, base.z), 1e-9));
        }
    }

    /// Resolve against polygon outlines taken as their own loops, under `style`.
    fn resolve_polygons_as(
        outlines: &[Vec<[f64; 2]>],
        p: [f64; 2],
        style: codec::entities::HatchStyleType,
    ) -> Option<Vec<Vec<[f64; 2]>>> {
        OutlineIndex::new(outlines.to_vec()).picked_rings(&Default::default(), p, style)
    }

    /// Resolve against polygon outlines under Normal island detection.
    fn resolve_polygons(outlines: &[Vec<[f64; 2]>], p: [f64; 2]) -> Option<Vec<Vec<[f64; 2]>>> {
        resolve_polygons_as(outlines, p, codec::entities::HatchStyleType::Normal)
    }

    fn rect(x0: f64, y0: f64, x1: f64, y1: f64) -> Vec<[f64; 2]> {
        vec![[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    // Two nested rectangles, regardless of draw order, the resolution must be
    // deterministic and independent of which was drawn first.
    fn nested(draw_order: bool) -> Vec<Vec<[f64; 2]>> {
        let big = rect(-10.0, -10.0, 10.0, 10.0);
        let small = rect(-5.0, -5.0, 5.0, 5.0);
        if draw_order {
            vec![big, small]
        } else {
            vec![small, big]
        }
    }

    #[test]
    fn click_inside_small_hatches_only_small() {
        for order in [true, false] {
            let rings = resolve_polygons(&nested(order), [0.0, 0.0]).unwrap();
            // Exactly one ring (no hole) and it is the small rectangle.
            assert_eq!(rings.len(), 1, "order {order}");
            assert_eq!(rings[0].len(), 4);
            assert!((rings[0][0][0] - (-5.0)).abs() < 1e-9, "order {order}");
        }
    }

    #[test]
    fn click_between_hatches_ring_with_hole() {
        for order in [true, false] {
            let rings = resolve_polygons(&nested(order), [8.0, 0.0]).unwrap();
            // Outer ring + the small rectangle as a hole.
            assert_eq!(rings.len(), 2, "order {order}");
            // Outer is the big rectangle.
            assert!((rings[0][0][0] - (-10.0)).abs() < 1e-9, "order {order}");
            // Hole is the small rectangle.
            assert!((rings[1][0][0] - (-5.0)).abs() < 1e-9, "order {order}");
        }
    }

    #[test]
    fn click_outside_returns_none() {
        assert!(resolve_polygons(&nested(true), [50.0, 50.0]).is_none());
    }

    #[test]
    fn three_nested_levels() {
        let a = rect(-30.0, -30.0, 30.0, 30.0);
        let b = rect(-15.0, -15.0, 15.0, 15.0);
        let c = rect(-5.0, -5.0, 5.0, 5.0);
        // Click in the middle ring (between b and c).
        let rings = resolve_polygons(&[a.clone(), b.clone(), c.clone()], [10.0, 0.0]).unwrap();
        assert_eq!(rings.len(), 2, "middle ring fill with inner hole");
        // Click inside the innermost.
        let rings = resolve_polygons(&[a, b, c], [0.0, 0.0]).unwrap();
        assert_eq!(rings.len(), 1, "innermost fill has no hole");
    }

    #[test]
    fn click_outer_band_outer_style_keeps_only_the_direct_child_as_hole() {
        let a = rect(-30.0, -30.0, 30.0, 30.0);
        let b = rect(-15.0, -15.0, 15.0, 15.0);
        let c = rect(-5.0, -5.0, 5.0, 5.0);
        // Click in the outermost band (between a and b) under Outer: fill = a with
        // only its direct child b as a hole. The grandchild c is not hatched.
        let rings = resolve_polygons_as(
            &[a, b, c],
            [20.0, 0.0],
            codec::entities::HatchStyleType::Outer,
        )
        .unwrap();
        assert_eq!(rings.len(), 2, "outer band = a with b as its only hole");
        assert!((rings[0][0][0] - (-30.0)).abs() < 1e-9, "outer ring is a");
        assert!((rings[1][0][0] - (-15.0)).abs() < 1e-9, "hole is direct child b");
    }

    // Normal alternates at every depth, as AutoCAD's Normal does: the square c
    // inside the hole b is filled again, so the band keeps a, b and c.
    #[test]
    fn click_outer_band_normal_style_fills_the_grandchild_island_again() {
        let a = rect(-30.0, -30.0, 30.0, 30.0);
        let b = rect(-15.0, -15.0, 15.0, 15.0);
        let c = rect(-5.0, -5.0, 5.0, 5.0);
        let rings = resolve_polygons(&[a, b, c], [20.0, 0.0]).unwrap();
        assert_eq!(rings.len(), 3, "a with hole b, and c filled inside it");
        assert!((rings[0][0][0] - (-30.0)).abs() < 1e-9, "outer ring is a");
        assert!((rings[1][0][0] - (-15.0)).abs() < 1e-9, "hole is b");
        assert!((rings[2][0][0] - (-5.0)).abs() < 1e-9, "island is c");
    }

    #[test]
    fn boundary_region_keeps_a_selected_hole_in_one_entity() {
        let rings = vec![rect(-10.0, -10.0, 10.0, 10.0), rect(-2.0, -2.0, 2.0, 2.0)];
        let segments: Vec<Line> = rings.iter().flat_map(|ring| {
            ring.iter().copied().zip(ring.iter().copied().cycle().skip(1))
                .take(ring.len()).map(|(start, end)| Line { start, end })
        }).collect();
        let mut sources = rustc_hash::FxHashMap::default();
        sources.insert(Handle::new(1), crate::scene::BoundarySource {
            curves: segments.iter().cloned().map(Curve::Line).collect(),
            segments,
            text_boxes: Vec::new(),
            attribute_boxes: Vec::new(),
            polyline_loops: Vec::new(),
        });
        let mut command = BoundaryCommand::new(sources, Vec::new(), WorkingPlane::default());
        command.point_regions = vec![rings];
        command.output_region = true;

        let entities = command.make_entities();
        let [EntityType::Region(region)] = entities.as_slice() else {
            panic!("expected one region");
        };
        assert_eq!(region.wires.len(), 2);
    }
}

#[cfg(test)]
mod du_duplicate_geometry_tests {
    use super::*;

    /// DU1-005: an island whose first vertex lies on the outer edge is nested in
    /// it, and the index agrees with the kernel's ring nesting used for the fill.
    #[test]
    fn du1_005_an_island_touching_the_outer_edge_nests_in_it() {
        let outer = vec![[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let island = vec![[0.0, 5.0], [5.0, 3.0], [5.0, 7.0]];
        let rings = vec![outer, island];
        let index = OutlineIndex::new(rings.clone());
        assert_eq!(index.depths, ring_nesting_depths(&rings));
        assert_eq!(index.depths[1], 1, "the island is inside the outer ring");
        assert_eq!(index.children[0], vec![1]);
    }

    /// DU1-007: the manual hatch arc bulge is the kernel's bulge through the same
    /// three points. A half turn from (0,0) through (1,-1) to (2,0) is tan(pi/4).
    #[test]
    fn du1_007_manual_hatch_arc_bulge_is_the_kernel_bulge() {
        let bulge = arc_bulge(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(1.0, -1.0, 0.0),
            DVec3::new(2.0, 0.0, 0.0),
        )
        .expect("three points give an arc");
        let kernel_bulge = kernel::geom2d::polyline_edit::bulge_through_point(
            [0.0, 0.0],
            [1.0, -1.0],
            [2.0, 0.0],
        )
        .expect("the kernel gives the bulge");
        assert!((bulge - kernel_bulge).abs() < 1e-12);
        assert!((bulge - 1.0).abs() < 1e-12, "bulge {bulge}");
    }
}

#[cfg(test)]
mod angle_unit_tests {
    use super::*;

    // HATCH ANGLE reads the typed angle in the drawing's AUNITS: 100 grads is a
    // quarter turn.
    #[test]
    fn typed_pattern_angle_follows_aunits() {
        let mut context = crate::entities::common::unit_context();
        context.aunits = 2;
        crate::entities::common::set_unit_context(context);
        let mut command = HatchCommand::new(
            Vec::new(),
            Default::default(),
            Vec::new(),
            None,
            WorkingPlane::default(),
        );
        // The angle is the Properties prompt's answer, after the pattern and scale.
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("ANSI31"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("1"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("100"), Some(CmdResult::NeedPoint)));
        let angle = command.angle_override.expect("the angle is accepted");
        assert!(
            (angle - std::f32::consts::FRAC_PI_2).abs() < 1e-6,
            "angle {angle} rad"
        );
    }
}

#[cfg(test)]
mod typed_option_tests {
    use super::*;

    fn command() -> HatchCommand {
        HatchCommand::new(
            Vec::new(),
            Default::default(),
            Vec::new(),
            None,
            WorkingPlane::default(),
        )
    }

    fn reported(result: Option<CmdResult>) -> String {
        match result {
            Some(CmdResult::ReportError(message)) => message,
            _ => panic!("expected the input to be reported as an error"),
        }
    }

    // A pattern name the catalogue does not have is named back, and the hatch
    // keeps the pattern it had. The Properties prompt takes the name; the one-line
    // form `P <name>` takes it too.
    #[test]
    fn unknown_pattern_name_is_reported_and_not_kept() {
        let mut command = command();
        let message = reported(command.on_text_input("P NOSUCHPATTERN"));
        assert!(message.contains("NOSUCHPATTERN"), "{message}");
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        let message = reported(command.on_text_input("NOSUCHPATTERN"));
        assert!(message.contains("NOSUCHPATTERN"), "{message}");
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(command.pattern_override.is_none(), "Enter keeps the pattern");
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(matches!(
            command.on_text_input("P ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(command.pattern_override.is_some());
    }

    // A scale that is not a number, is not above zero or is not finite is
    // reported, and the scale the hatch had stays.
    #[test]
    fn invalid_scale_is_reported_and_keeps_the_old_scale() {
        let mut command = command();
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        for text in ["ABC", "0", "-3", "INF", "NAN"] {
            reported(command.on_text_input(text));
        }
        assert_eq!(command.scale_override, None, "no refused scale is kept");
        assert!(command.prompt().contains("<1>"), "still asking: {}", command.prompt());
        assert!(matches!(command.on_text_input("2"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.scale_override, Some(2.0));
    }

    // An angle that is not one is reported, and the angle the hatch had stays.
    #[test]
    fn invalid_angle_is_reported_and_keeps_the_old_angle() {
        let mut command = command();
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(command.on_text_input("1"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_text_input("30"), Some(CmdResult::NeedPoint)));
        let angle = command.angle_override;
        assert!(angle.is_some());
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(command.on_text_input("1"), Some(CmdResult::NeedPoint)));
        let message = reported(command.on_text_input("XYZ"));
        assert!(message.contains("XYZ"), "{message}");
        reported(command.on_text_input("INF"));
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert_eq!(command.angle_override, angle);
    }

    // The keyword alone opens its own value prompt that shows the value the
    // hatch uses now. Enter keeps each value in turn; a value typed there is read
    // by the same reader the one-line form uses.
    #[test]
    fn keyword_alone_opens_a_value_prompt_that_keeps_or_sets_the_value() {
        let mut command = command();
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(command.prompt().contains("<ANSI31>"), "{}", command.prompt());
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(command.prompt().contains("<1>"), "{}", command.prompt());
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(command.prompt().contains("<0"), "{}", command.prompt());
        assert!(matches!(command.on_enter(), CmdResult::NeedPoint));
        assert!(command.pattern_override.is_none(), "Enter keeps the pattern");

        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(command.pattern_override.is_some(), "the typed pattern is read");
        assert!(command.prompt().contains("<1>"), "{}", command.prompt());
        assert!(matches!(command.on_text_input("2"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.scale_override, Some(2.0));
        assert!(command.prompt().contains("<0"), "{}", command.prompt());
        assert!(matches!(command.on_text_input("30"), Some(CmdResult::NeedPoint)));
        assert!(command.angle_override.is_some(), "the typed angle is read");
    }

    // A bad value typed at the scale prompt is refused with its reason, and the
    // prompt stays up for another try.
    #[test]
    fn a_bad_value_at_the_value_prompt_is_refused_and_asked_again() {
        let mut command = command();
        assert!(matches!(command.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            command.on_text_input("ANSI31"),
            Some(CmdResult::NeedPoint)
        ));
        let message = reported(command.on_text_input("0"));
        assert!(message.contains("greater than zero"), "{message}");
        assert!(command.prompt().contains("<1>"), "still asking: {}", command.prompt());
        assert!(matches!(command.on_text_input("2"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.scale_override, Some(2.0));
    }

    // A coordinate at the internal-point prompt is left to the app's point
    // resolver rather than swallowed.
    #[test]
    fn a_coordinate_at_the_internal_point_prompt_is_left_to_the_point_resolver() {
        let mut command = command();
        assert!(command.on_text_input("0,0").is_none());
    }
}

#[cfg(test)]
mod boundary_precision_tests {
    use super::*;
    use codec::entities::Circle;
    use codec::types::Vector3;
    use codec::EntityType;

    fn circle_scene(centre: [f64; 2], radius: f64) -> crate::scene::Scene {
        let mut scene = crate::scene::Scene::new();
        let mut circle = Circle::new();
        circle.center = Vector3::new(centre[0], centre[1], 0.0);
        circle.radius = radius;
        scene.add_entity(EntityType::Circle(circle));
        scene
    }

    fn rectangle_scene(origin: [f64; 2], side: f64) -> crate::scene::Scene {
        let mut scene = crate::scene::Scene::new();
        let corners = [
            origin,
            [origin[0] + side, origin[1]],
            [origin[0] + side, origin[1] + side],
            [origin[0], origin[1] + side],
        ];
        for index in 0..4 {
            let start = corners[index];
            let end = corners[(index + 1) % 4];
            scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
                Vector3::new(start[0], start[1], 0.0),
                Vector3::new(end[0], end[1], 0.0),
            )));
        }
        scene
    }

    // A pick 0.1 inside the arc, halfway between two vertices of the former
    // 7.5 degree tessellation, is inside the circle and finds its boundary.
    #[test]
    fn pick_between_former_chord_vertices_finds_the_large_circle() {
        let scene = circle_scene([0.0, 0.0], 100.0);
        let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let outlines = crate::scene::boundary_faces(&sources, 1.0e-6);
        let mut command =
            HatchCommand::new(outlines, sources, Vec::new(), None, WorkingPlane::default());
        let angle = (3.75_f64).to_radians();
        let point = DVec3::new(99.9 * angle.cos(), 99.9 * angle.sin(), 0.0);
        let _ = command.on_point(point);
        assert!(!command.missed, "the pick inside the circle must find it");
        assert_eq!(command.point_regions.len(), 1);
    }

    // Pattern families are placed from the f64 anchor: a hatch whose origin
    // sits at 5e6 + 0.3 must export its pattern origin exactly, not rounded
    // through f32 absolute coordinates.
    #[test]
    fn pattern_origin_stays_exact_at_large_offsets() {
        let origin = [5.0e6 + 0.3, 5.0e6 + 0.7];
        let scene = rectangle_scene(origin, 100.0);
        let sources = scene.boundary_sources_on_plane(WorkingPlane::default(), 1.0e-6).expect("no chord limit");
        let outlines = crate::scene::boundary_faces(&sources, 1.0e-6);
        let mut command =
            HatchCommand::new(outlines, sources, Vec::new(), None, WorkingPlane::default())
                .with_origin(origin);
        let _ = command.on_point(DVec3::new(origin[0] + 50.0, origin[1] + 50.0, 0.0));
        let CmdResult::CommitStyledHatch { hatch: model, .. } = command.on_enter() else {
            panic!("the hatch commits")
        };
        assert_eq!(model.pattern_origin, Some(origin));
        let mut scene = scene;
        let handle = scene.add_hatch(model, None, None, None);
        let Some(EntityType::Hatch(hatch)) = scene.document.get_entity(handle) else {
            panic!("the hatch is stored")
        };
        // Every exported line of the pattern must pass through the origin's own
        // lines: the offset from the origin to a line's base, taken across the
        // line, is a whole number of the line spacing. (The base is any point of
        // the pattern, so it need not be the origin itself.)
        assert!(!hatch.pattern.lines.is_empty());
        for line in &hatch.pattern.lines {
            let (sin, cos) = line.angle.sin_cos();
            let across = [-sin, cos];
            let spacing = line.offset.x * across[0] + line.offset.y * across[1];
            assert!(spacing.abs() > 1.0e-9, "a pattern line needs a spacing");
            let offset = [line.base_point.x - origin[0], line.base_point.y - origin[1]];
            let lines = (offset[0] * across[0] + offset[1] * across[1]) / spacing;
            assert!(
                (lines - lines.round()).abs() < 1.0e-6,
                "line base {:?} is {lines} spacings from the origin's line",
                line.base_point
            );
        }
    }
}

#[cfg(test)]
mod dxf_outline_precision_tests {
    use crate::scene::Scene;
    use codec::entities::hatch::{BoundaryEdge, BoundaryPath, LineEdge};
    use codec::entities::Hatch;
    use codec::types::Vector2;

    // A file hatch at 5e6 + 0.3 keeps its outline in f64: the plane-local copy
    // the render and export read must not round to f32 at that magnitude.
    #[test]
    fn file_hatch_outline_keeps_full_precision_at_large_offsets() {
        let (x, y) = (5.0e6 + 0.3, 5.0e6 + 0.7);
        let corners = [[x, y], [x + 100.0, y], [x + 100.0, y + 100.0], [x, y + 100.0]];
        let mut hatch = Hatch::new();
        let mut path = BoundaryPath::new();
        for index in 0..4 {
            let start = corners[index];
            let end = corners[(index + 1) % 4];
            path.edges.push(BoundaryEdge::Line(LineEdge {
                start: Vector2::new(start[0], start[1]),
                end: Vector2::new(end[0], end[1]),
            }));
        }
        hatch.paths.push(path);
        let model = Scene::hatch_model_from_dxf(&hatch, [0.75, 0.75, 0.75, 0.85])
            .expect("the file hatch builds");
        let outline = model.fill_plane_boundary.as_deref().expect("a plane outline");
        // Every corner appears in the outline at full precision (the ring may start
        // at any corner).
        for corner in corners {
            assert!(
                outline.iter().any(|point| (point[0] - corner[0]).abs() < 1.0e-9
                    && (point[1] - corner[1]).abs() < 1.0e-9),
                "corner {corner:?} missing from {outline:?}"
            );
        }
    }
}

#[cfg(test)]
mod remove_boundary_tests {
    use super::*;

    /// The four lines of a 10 x 10 square, each a selected boundary object.
    fn square_of_objects() -> (rustc_hash::FxHashMap<Handle, crate::scene::BoundarySource>, Vec<Handle>) {
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        let mut sources = rustc_hash::FxHashMap::default();
        let mut handles = Vec::new();
        for index in 0..4 {
            let line = Line {
                start: corners[index],
                end: corners[(index + 1) % 4],
            };
            let handle = Handle::new(index as u64 + 1);
            sources.insert(
                handle,
                crate::scene::BoundarySource {
                    segments: vec![line],
                    curves: vec![Curve::Line(line)],
                    text_boxes: Vec::new(),
                    attribute_boxes: Vec::new(),
                    polyline_loops: Vec::new(),
                },
            );
            handles.push(handle);
        }
        (sources, handles)
    }

    // D2-005: Remove boundaries takes out the object picked, not every object of
    // its loop. A pick on the bottom edge drops that line; the other three stay.
    #[test]
    fn remove_boundaries_drops_only_the_object_picked() {
        let (sources, handles) = square_of_objects();
        let mut command = HatchCommand::new(
            Vec::new(),
            sources,
            handles.clone(),
            None,
            WorkingPlane::default(),
        );
        assert!(matches!(
            command.on_text_input("B"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.on_point(DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(command.selected_objects, handles[1..].to_vec());
    }
}

#[cfg(test)]
mod boundary_gap_text_tests {
    use super::*;

    // D2-007: the BOUNDARY gap prompt refuses a value that is not a gap of zero or
    // more, names it, and keeps the prompt; zero is a valid gap (no closing).
    #[test]
    fn gap_prompt_refuses_bad_values_and_accepts_zero() {
        let mut command = BoundaryCommand::new(
            Default::default(),
            Vec::new(),
            WorkingPlane::default(),
        );
        assert!(matches!(
            command.on_text_input("G"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            command.mode,
            BoundaryMode::GapTolerance { .. }
        ));
        let before = command.gap_tolerance;
        match command.on_text_input("abc") {
            Some(CmdResult::ReportError(message)) => {
                assert!(message.contains("abc"), "{message}")
            }
            _ => panic!("a word is refused with its text named"),
        }
        assert!(matches!(
            command.mode,
            BoundaryMode::GapTolerance { .. }
        ));
        assert_eq!(command.gap_tolerance, before);
        assert!(matches!(
            command.on_text_input("-1"),
            Some(CmdResult::ReportError(_))
        ));
        assert_eq!(command.gap_tolerance, before);
        assert!(matches!(
            command.on_text_input("0"),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(command.gap_tolerance, 0.0);
        assert!(matches!(command.mode, BoundaryMode::PickInside));
    }
}

#[cfg(test)]
mod plane_fill_tests {
    use super::*;

    // R1-001: a fill on a vertical working plane keeps its plane. The plane-local
    // boundary is stored as drawn (its second coordinate is not dropped), and each
    // of its points maps to a world point on that plane.
    #[test]
    fn vertical_plane_fill_keeps_its_plane_and_plane_boundary() {
        // Plane x = X, y = Z through (10, 0, 5): the plane y = 0.
        let plane = WorkingPlane::new(DVec3::new(10.0, 0.0, 5.0), DVec3::X, DVec3::Z);
        let command = HatchCommand::new(Vec::new(), Default::default(), Vec::new(), None, plane);
        let ring = vec![[0.0, 0.0], [40.0, 0.0], [40.0, 20.0], [0.0, 20.0]];
        let model = command.make_pattern_hatch(vec![ring.clone()]);
        let fill = model.fill_plane.expect("the fill keeps its plane");
        assert_eq!(fill.origin, plane.origin.to_array());
        assert!(fill.is_drawn_on_plane());
        let stored = model
            .fill_plane_boundary
            .as_deref()
            .expect("the plane-local boundary is kept");
        assert_eq!(stored.as_slice(), ring.as_slice());
        for &[u, v] in stored.iter() {
            let world = plane.to_world(DVec3::new(u, v, 0.0));
            assert!(world.y.abs() < 1.0e-9, "{world:?} is off the plane y = 0");
        }
    }

    // The inherited pattern origin is found in plane coordinates on a tilted plane:
    // an XY delta maps back through the plane's XY projection, and the ground plane
    // keeps the XY delta as it is.
    #[test]
    fn xy_delta_maps_back_through_a_tilted_plane() {
        let (s, c) = (30f64.to_radians().sin(), 30f64.to_radians().cos());
        let tilted = crate::scene::model::hatch_model::FillPlane {
            origin: [0.0, 0.0, 50.0],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, c, s],
        };
        let [u, v] = tilted.plane_delta_from_xy([3.0, 6.0 * c]);
        assert!(
            (u - 3.0).abs() < 1.0e-12 && (v - 6.0).abs() < 1.0e-12,
            "({u}, {v})"
        );
        let ground = crate::scene::model::hatch_model::FillPlane {
            origin: [0.0; 3],
            x_axis: [1.0, 0.0, 0.0],
            y_axis: [0.0, 1.0, 0.0],
        };
        assert!(!ground.is_drawn_on_plane());
        assert_eq!(ground.plane_delta_from_xy([3.0, 6.0]), [3.0, 6.0]);
    }
}
