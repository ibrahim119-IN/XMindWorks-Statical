//! Structural drafting objects (S1).
//!
//! An object's data lives in its drawing as the `TYREX_STRUCT` record (see
//! [`record`]), and the layer it draws on follows from that data. Drawing-only
//! pieces (hatches, solid bands, ribs, marks) sit on their own layers and are
//! not exported to ETABS.

pub mod axis_dim;
pub mod checks;
pub mod commit;
pub mod connect;
pub mod etabs;
pub mod floors;
pub mod follow;
pub mod footing_shape;
pub mod grid;
pub mod hatch;
pub mod marks;
pub mod model;
pub mod plan_layers;
pub mod plan_read;
pub mod plan_text;
pub mod rebar;
pub mod record;
pub mod rib_rule;
pub mod schedule;
pub mod style;
pub mod units;

use codec::entities::EntityCommon;
use codec::types::{Color, Handle, LineWeight, Transparency};
use codec::xdata::XDataValue;
use codec::{CadDocument, EntityType};
use rustc_hash::FxHashSet as HashSet;

use crate::scene::{ChangeKind, Scene};

pub use commit::StructuralCommit;
pub use record::{
    checked_level, checked_size, checked_topping, checked_wall_thickness, depth_known, depth_layer_text, depth_text,
    rib_depth_cm, size_text, UNKNOWN_DEPTH_CM,
    BeamKind, ColumnState, FrameEdge, MarkSpot, PieceKind, RibSpec, SlabLevel, SlabType,
    StructError, StructKind, StructRecord, APP_NAME, DEFAULT_INVERTED_UPPER_CM,
    DEFAULT_RIB_WIDTH_CM, DEFAULT_TOPPING_CM, FORMAT_VERSION, LEVEL_NEAR_CM, MAX_FORMAT_VERSION,
    MAX_LEVEL_CM, MIN_WALL_THICKNESS_CM,
};
pub(crate) use record::level_text;

/// Exact straight centreline pieces offered to the shared object snapper.
pub(crate) fn centreline_pieces(entity: &EntityType) -> Vec<[glam::DVec3; 2]> {
    let record = StructRecord::from_xdata(&entity.common().extended_data)
        .ok()
        .flatten();
    let runs = match (entity, record) {
        (EntityType::MLine(mline), Some(StructRecord::Object(StructKind::Beam { .. }))) => {
            vec![(
                mline
                    .vertices
                    .iter()
                    .map(|vertex| {
                        glam::DVec3::new(vertex.position.x, vertex.position.y, vertex.position.z)
                    })
                    .collect::<Vec<_>>(),
                false,
            )]
        }
        (EntityType::LwPolyline(polyline), Some(StructRecord::Object(StructKind::Wall { .. }))) => {
            crate::modules::structure::attach::wall_centrelines(polyline)
        }
        _ => return Vec::new(),
    };
    let mut pieces = Vec::new();
    for (points, closed) in runs {
        pieces.extend(points.windows(2).map(|pair| [pair[0], pair[1]]));
        if closed && points.len() >= 2 {
            pieces.push([points[points.len() - 1], points[0]]);
        }
    }
    pieces
}

/// The drawing and edit locks a structural planner reads. A scene includes
/// REFEDIT locks; document-only callers use the drawing's own locks.
pub trait RecordSource {
    fn structural_style(&self) -> Result<style::StructStyle, String> {
        style::StructStyle::read(self.structural_document(), style::StructStyle::builtin())
    }
    fn structural_document(&self) -> &CadDocument;
    fn structural_entity_locked(&self, handle: Handle) -> bool;
    fn structural_record_handles(&self) -> Option<&HashSet<Handle>>;
}

impl RecordSource for CadDocument {
    fn structural_document(&self) -> &CadDocument {
        self
    }

    fn structural_record_handles(&self) -> Option<&HashSet<Handle>> {
        None
    }

    fn structural_entity_locked(&self, handle: Handle) -> bool {
        self.get_entity(handle).is_some_and(|entity| {
            crate::scene::is_locked_point_cloud(entity)
                || self
                    .layers
                    .get(&entity.common().layer)
                    .is_some_and(|layer| layer.is_locked())
        })
    }
}

impl RecordSource for Scene {
    fn structural_style(&self) -> Result<style::StructStyle, String> {
        Scene::structural_style(self)
    }
    fn structural_document(&self) -> &CadDocument {
        &self.document
    }

    fn structural_record_handles(&self) -> Option<&HashSet<Handle>> {
        (self.structural_records_known && self.structural_records_block == self.block_edit_block)
            .then_some(&self.structural_record_handles)
    }

    fn structural_entity_locked(&self, handle: Handle) -> bool {
        self.is_layer_locked(handle)
    }
}

/// The layer an object of this kind draws on while it is drafted.
pub fn layer_for(kind: &StructKind) -> String {
    match kind {
        StructKind::Column { .. } | StructKind::ColumnGroup => "STR COL".to_owned(),
        StructKind::Wall { thickness_cm, .. } => format!("STR WALL {}", size_text(*thickness_cm)),
        StructKind::Slab {
            slab_type: SlabType::Solid | SlabType::Flat,
            thickness_cm,
            ..
        } => format!("STR SOLID {}", size_text(*thickness_cm)),
        StructKind::Opening => "STR OPENING".to_owned(),
        StructKind::Footing { .. } => FOOTING_LAYER.to_owned(),
        _ => format!("STR {}", etabs_name(kind)),
    }
}

/// The object's ETABS name, before the `DXF ` export prefix.
pub fn etabs_name(kind: &StructKind) -> String {
    match kind {
        StructKind::Column { .. } | StructKind::ColumnGroup => "Col".to_owned(),
        StructKind::Beam {
            width_cm,
            depth_cm,
            kind,
            ..
        } => {
            let prefix = match kind {
                BeamKind::Dropped => "B",
                BeamKind::Hidden => "HB",
                BeamKind::RibUnderWall => "RIP",
                BeamKind::Inverted => "IB",
                BeamKind::Strap => "SB",
            };
            format!("{prefix} {}x{}", size_text(*width_cm), depth_layer_text(*depth_cm))
        }
        StructKind::Slab {
            slab_type,
            thickness_cm,
            ..
        } => match slab_type {
            SlabType::HollowX => "X-DIR".to_owned(),
            SlabType::HollowY => "Y-DIR".to_owned(),
            SlabType::HollowXY => "XY-DIR".to_owned(),
            SlabType::Solid | SlabType::Flat => format!("Solid {}", size_text(*thickness_cm)),
        },
        StructKind::Wall { thickness_cm, .. } => format!("Wall {}", size_text(*thickness_cm)),
        StructKind::Opening => "Opening".to_owned(),
        // A footing is drafted here and is not exported to ETABS (no model of it is made).
        StructKind::Footing { .. } => "Footing".to_owned(),
    }
}

/// The drawing-only layer of a piece that belongs to an object. Not exported.
pub fn piece_layer(part: PieceKind) -> &'static str {
    match part {
        PieceKind::ColumnHatch => "STR COL HATCH",
        PieceKind::SolidBand => "STR SOLID BAND",
        PieceKind::Ribs => "STR RIBS",
        PieceKind::SlabMark => "STR SLAB-MARK",
        // The rib type's label and the Z line under it share the thickness mark's layer and look.
        PieceKind::RibMark => "STR SLAB-MARK",
        PieceKind::OpeningDiagonal => "STR OPENING",
        PieceKind::WallOutline => "STR WALL OUTLINE",
        // The element labels: the mark of a column, a beam or a wall written on the plan.
        PieceKind::ColumnMark => "STR COL LABEL",
        PieceKind::BeamMark => "STR BEAM LABEL",
        PieceKind::WallMark => "STR WALL LABEL",
        // The level mark of a slab (circle, cross, quadrants and text) and the hatch of a sunk slab.
        PieceKind::SlabLevelMark => "STR SLAB LEVEL",
        PieceKind::SlabSunk => "STR SLAB SUNK",
        PieceKind::SlabArea => SLAB_AREA_LAYER,
        PieceKind::FootingPc => FOOTING_PC_LAYER,
        PieceKind::FootingName | PieceKind::FootingDepth | PieceKind::FootingLevel => {
            FOOTING_MARK_LAYER
        }
        PieceKind::FootingArea => FOOTING_AREA_LAYER,
    }
}

/// The layer of an isolated footing's reinforced outline (SD1 step 5a).
pub const FOOTING_LAYER: &str = "STR FTG";
/// The layer of a footing's plain concrete base outline: dashed grey, so it can be switched off.
pub const FOOTING_PC_LAYER: &str = "STR FTG PC";
/// The layer of a footing's name, depth and bottom-of-footing level mark: red, as the reference
/// writes them (OUTPUT-REFERENCE.md "Footings (28-29)", page 28).
pub const FOOTING_MARK_LAYER: &str = "STR FTG MARK";
/// The layer of a footing's pick fill: no-plot, grey and nearly clear like the slab's and the
/// column's, so a click anywhere inside the footing picks the footing.
pub const FOOTING_AREA_LAYER: &str = "STR FTG AREA";

/// The look a footing layer is created with, as its colour (ACI) and linetype: the footing's own
/// layers have no entry in the style table (SD1 step 5a), so their look is fixed here and the
/// engineer changes it on the layer as any other.
fn footing_layer_look(name: &str) -> Option<(u8, &'static str)> {
    let is = |layer: &str| name.eq_ignore_ascii_case(layer);
    if is(FOOTING_LAYER) {
        Some((7, "Continuous"))
    } else if is(FOOTING_PC_LAYER) {
        Some((8, "DASHED2"))
    } else if is(FOOTING_MARK_LAYER) {
        Some((1, "Continuous"))
    } else {
        None
    }
}

/// The layer of a slab's pick area: no-plot, and its fill is nearly clear ([`SLAB_AREA_TRANSPARENCY`]).
pub const SLAB_AREA_LAYER: &str = "STR SLAB AREA";

/// How transparent the pick area's fill is: 90 per cent, so it is barely seen and still picked.
pub const SLAB_AREA_TRANSPARENCY: f64 = 0.9;

/// The colour the pick area's layer is created with: a mid grey (ACI 8) that tints any background.
const SLAB_AREA_COLOUR: u8 = 8;

/// The layer of a column's pick fill: a solid fill inside the column's own block, so a click anywhere
/// inside the column picks the column (the INSERT) and not the slab's pick area under it. It is a
/// no-plot layer like [`SLAB_AREA_LAYER`], grey and nearly clear, and the fill carries no record: it
/// is no piece of the object, so it changes no quantity, mark or schedule.
pub const COLUMN_AREA_LAYER: &str = "STR COL AREA";

/// How transparent the column's pick fill is: the same 90 per cent as the slab's pick area.
pub const COLUMN_AREA_TRANSPARENCY: f64 = SLAB_AREA_TRANSPARENCY;

/// Whether `name` is the layer of a pick fill (a slab's or a column's): no-plot, grey, nearly clear.
fn is_pick_area_layer(name: &str) -> bool {
    name.eq_ignore_ascii_case(SLAB_AREA_LAYER)
        || name.eq_ignore_ascii_case(COLUMN_AREA_LAYER)
        || name.eq_ignore_ascii_case(FOOTING_AREA_LAYER)
}

/// The ETABS-export layer for an ETABS object name.
pub fn etabs_layer(name: &str) -> String {
    format!("DXF {name}")
}

/// Gives a structural object or piece the look its layer defines: colour, linetype,
/// line weight and transparency ByLayer, with imperial linetype definitions in
/// the drawing's length units. Every structural entity is committed this way, drawn,
/// converted or copied, so the layer alone decides how it looks. The one exception
/// is the pick areas (a slab's and a column's), whose fill is 90 per cent transparent on the entity
/// itself, so it stays nearly clear whatever the drawing's own layer of that name says.
pub(crate) fn take_layer_look(common: &mut EntityCommon, metre_in_units: f64) {
    common.color = Color::ByLayer;
    common.color_name = None;
    common.linetype = String::new();
    common.linetype_handle = None;
    common.line_weight = LineWeight::ByLayer;
    common.transparency = if is_pick_area_layer(&common.layer) {
        Transparency::from_percent(SLAB_AREA_TRANSPARENCY)
    } else {
        Transparency::ByLayer
    };
    common.linetype_scale = hatch::drawing_scale(1.0, metre_in_units);
}

/// A change to an object's record, planned against the drawing before anything
/// is written: the record's values, the layer it names, the entities it regenerates
/// in place (the object's pieces), the pieces it adds, the pieces it erases, and the
/// hatch that names the outlines it fills. Planning reads the drawing and changes
/// nothing, so a change the drawing cannot take is refused with no part of it
/// written.
pub struct RecordChange {
    /// The record as it is stored, already encoded: applying it cannot fail on it.
    values: Vec<XDataValue>,
    layer: String,
    /// Whether the record is a slab's: the layer it names is created no-plot.
    slab_layer: bool,
    pub(crate) regenerated: Vec<(Handle, EntityType)>,
    pub(crate) added: Vec<EntityType>,
    removed: Vec<Handle>,
    hatch_rings: Option<HatchRings>,
    slab: Option<crate::modules::structure::slab::SlabRegeneration>,
    /// The mark numbers and labels of a column or beam, planned with it.
    labels: Option<crate::modules::structure::labels::LabelPlan>,
}

/// What applying a change did to the drawing: the pieces it added and erased, the
/// entities it regenerated in place, and the notices it leaves for the user.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct ChangeReport {
    pub added: Vec<Handle>,
    pub removed: Vec<Handle>,
    pub regenerated: Vec<Handle>,
    pub notices: Vec<String>,
}

impl ChangeReport {
    /// The entities whose display changed: the pieces added, the pieces erased and
    /// the entities regenerated in place.
    pub fn changes(&self) -> Vec<(Handle, ChangeKind)> {
        self.added
            .iter()
            .map(|handle| (*handle, ChangeKind::Added))
            .chain(
                self.removed
                    .iter()
                    .map(|handle| (*handle, ChangeKind::Removed)),
            )
            .chain(
                self.regenerated
                    .iter()
                    .map(|handle| (*handle, ChangeKind::Modified)),
            )
            .collect()
    }
}

/// The outlines a hatch fills, in path order. An outline is one the drawing has, or
/// the `n`th piece the change adds.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct HatchRings {
    /// The existing hatch piece, or null for the hatch the change adds.
    pub(crate) hatch: Handle,
    /// The outline of each path.
    pub(crate) rings: Vec<RingPiece>,
}

/// An outline a hatch path fills: a piece the drawing has, or the `n`th piece the
/// change adds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RingPiece {
    Existing(Handle),
    Added(usize),
}

impl HatchRings {
    /// The outline each path of the hatch fills, `added` being the handles of the
    /// pieces the change added. A path whose outline is not known (or would be the
    /// hatch itself) fills the object `object`, as a hatch drawn with its object
    /// does; a hatch is never bound to itself.
    fn outlines(&self, added: &[Handle], object: Handle) -> Vec<Handle> {
        self.rings
            .iter()
            .map(|ring| match ring {
                RingPiece::Existing(piece) => *piece,
                RingPiece::Added(index) => added.get(*index).copied().unwrap_or(object),
            })
            .map(|outline| {
                if outline == self.hatch {
                    object
                } else {
                    outline
                }
            })
            .collect()
    }
}

/// Plan the change of `record` on entity `handle`: validates the record and
/// regenerates the geometry it describes from the drawing as it is now.
pub fn plan_record_change(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<RecordChange, StructError> {
    plan_record_change_with_style(source, handle, record, None)
}

fn plan_record_change_with_style(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
    style: Option<&style::StructStyle>,
) -> Result<RecordChange, StructError> {
    let doc = source.structural_document();
    let values = record.encode()?;
    if doc.get_entity(handle).is_none() {
        return Err(StructError::NoEntity);
    }
    let mut regenerated =
        crate::modules::structure::column::plan_regenerate(source, handle, record)?;
    regenerated.extend(crate::modules::structure::beam::plan_regenerate(
        doc, handle, record,
    )?);
    let mut wall = crate::modules::structure::wall::plan_regenerate(source, handle, record)?;
    regenerated.extend(wall.replacements);
    let opening = crate::modules::structure::opening::plan_regenerate(source, handle, record)?;
    regenerated.extend(opening.0);
    wall.additions.extend(opening.1);
    wall.removals.extend(opening.2);
    let footing = crate::modules::structure::footing::plan_regenerate(source, handle, record)?;
    regenerated.extend(footing.replacements);
    wall.additions.extend(footing.additions);
    wall.removals.extend(footing.removals);
    let mut slab = crate::modules::structure::slab::plan_regenerate(source, handle, record)?;
    if let StructRecord::Object(kind) = record {
        if style::HatchKind::of(kind).is_some() {
            let look = match style {
                Some(style) => style.clone(),
                None => source
                    .structural_style()
                    .map_err(StructError::Style)?,
            };
            let has_hatch = regenerated.iter().map(|(_, piece)| piece)
                .chain(wall.additions.iter())
                .chain(slab.iter().flat_map(|slab| slab.add.iter().map(|(_, piece)| piece)))
                .any(|piece| matches!(piece, EntityType::Hatch(_)));
            // Only hatches take a drawing scale: a change without one needs no units.
            let metre = if has_hatch { units::metre_for(doc.header.insertion_units)? } else { 1.0 };
            look.apply_pieces(kind, regenerated.iter_mut().map(|(_, piece)| piece), metre)
                .map_err(StructError::Style)?;
            look.apply_pieces(kind, wall.additions.iter_mut(), metre)
                .map_err(StructError::Style)?;
            if let Some(slab) = &mut slab {
                look.apply_kinded(kind, slab.add.iter_mut().map(|(part, piece)| (*part, piece)), metre)
                    .map_err(StructError::Style)?;
            }
        }
    }
    let labels = crate::modules::structure::labels::plan(source, handle, record)?;
    Ok(RecordChange {
        values,
        layer: record.layer(),
        slab_layer: matches!(record, StructRecord::Object(StructKind::Slab { .. })),
        regenerated,
        added: wall.additions,
        removed: wall.removals,
        hatch_rings: wall.hatch_rings,
        slab,
        labels,
    })
}

/// A change that only writes the labels of the element `handle` (and the numbers its types
/// lack): its record and layer stay as they are and none of its pieces is regenerated. `None`
/// when the labels need nothing. Used where the element's own geometry is rebuilt by another
/// path, as a column group's is when the drawing units change.
pub(crate) fn plan_labels_only(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<RecordChange>, StructError> {
    let Some(labels) = crate::modules::structure::labels::plan(source, handle, record)? else {
        return Ok(None);
    };
    let layer = source
        .structural_document()
        .get_entity(handle)
        .ok_or(StructError::NoEntity)?
        .common()
        .layer
        .clone();
    Ok(Some(RecordChange {
        values: record.encode()?,
        layer,
        slab_layer: false,
        regenerated: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        hatch_rings: None,
        slab: None,
        labels: Some(labels),
    }))
}

/// A change that only rebuilds the level mark and the sunk hatch of the slab `handle`, whose
/// other pieces stay as they are: for a slab that came with its pieces (copy, paste). `None`
/// when the slab has none of the two and needs none.
pub(crate) fn plan_level_only(
    source: &impl RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<RecordChange>, StructError> {
    let doc = source.structural_document();
    let Some(mut slab) =
        crate::modules::structure::slab::plan_level_only(source, handle, record)?
    else {
        return Ok(None);
    };
    if let StructRecord::Object(kind) = record {
        // The sunk hatch takes the drawing's look for it; the mark's quadrants stay SOLID.
        if style::HatchKind::of(kind).is_some()
            && slab.add.iter().any(|(_, piece)| matches!(piece, EntityType::Hatch(_)))
        {
            let look = source.structural_style().map_err(StructError::Style)?;
            let metre = units::metre_for(doc.header.insertion_units)?;
            look.apply_kinded(kind, slab.add.iter_mut().map(|(part, piece)| (*part, piece)), metre)
                .map_err(StructError::Style)?;
        }
    }
    let layer = doc
        .get_entity(handle)
        .ok_or(StructError::NoEntity)?
        .common()
        .layer
        .clone();
    Ok(Some(RecordChange {
        values: record.encode()?,
        layer,
        slab_layer: false,
        regenerated: Vec::new(),
        added: Vec::new(),
        removed: Vec::new(),
        hatch_rings: None,
        slab: Some(slab),
        labels: None,
    }))
}

/// A change that only rewrites, adds and erases pieces of the object `handle`, leaving its record
/// and layer as they are: the merged PC outline of the footings, which belongs to the footing that
/// owns it (`modules::structure::footing_pc`). `regenerated` are the pieces rewritten in place
/// (their common data stays), `added` the new pieces (with their layer and `Piece` record) and
/// `removed` the pieces erased.
pub(crate) fn plan_pieces_only(
    source: &impl RecordSource,
    handle: Handle,
    regenerated: Vec<(Handle, EntityType)>,
    added: Vec<EntityType>,
    removed: Vec<Handle>,
) -> Result<RecordChange, StructError> {
    plan_pieces_with_hatch(source, handle, regenerated, added, removed, None)
}

pub(crate) fn plan_pieces_with_hatch(
    source: &impl RecordSource,
    handle: Handle,
    regenerated: Vec<(Handle, EntityType)>,
    added: Vec<EntityType>,
    removed: Vec<Handle>,
    hatch_rings: Option<HatchRings>,
) -> Result<RecordChange, StructError> {
    let doc = source.structural_document();
    let record = StructRecord::read(doc, handle)?.ok_or(StructError::NoRecord)?;
    let layer = doc
        .get_entity(handle)
        .ok_or(StructError::NoEntity)?
        .common()
        .layer
        .clone();
    Ok(RecordChange {
        values: record.encode()?,
        layer,
        slab_layer: false,
        regenerated,
        added,
        removed,
        hatch_rings,
        slab: None,
        labels: None,
    })
}

/// A hatch style regenerates pieces through the usual path, keeping the object's
/// source geometry and actual layer unchanged.
pub(crate) fn plan_hatch_style_change(
    scene: &Scene,
    handle: Handle,
    record: &StructRecord,
    style: &style::StructStyle,
) -> Result<RecordChange, StructError> {
    let mut change = plan_record_change_with_style(scene, handle, record, Some(style))?;
    change.regenerated.retain(|(piece, _)| *piece != handle);
    // A style change only restyles hatches: the marks and labels stay as they are.
    change.labels = None;
    change.layer = scene
        .document
        .get_entity(handle)
        .ok_or(StructError::NoEntity)?
        .common()
        .layer
        .clone();
    Ok(change)
}

/// A change whose new pieces are in the drawing and whose other writes are still
/// to come. Staging or the checked replacements may be refused.
/// [`StagedChange::roll_back`] takes the staged pieces out again, and the layers
/// staging created for them.
pub struct StagedChange {
    object: Handle,
    values: Vec<XDataValue>,
    layer: String,
    regenerated: Vec<(Handle, EntityType)>,
    erased: Vec<Handle>,
    hatch_rings: Option<HatchRings>,
    added: Vec<Handle>,
    /// The layers staging created for the added pieces.
    created_layers: Vec<String>,
    notices: Vec<String>,
    held_layers: Vec<String>,
    mark_before: Option<CadDocument>,
    mark_entities: Vec<Handle>,
}

impl StagedChange {
    /// Takes the staged pieces out of the drawing, ignoring layer locks as the
    /// adds did, and the layers created for them: the change is as if it had never
    /// been staged.
    pub fn roll_back(self, scene: &mut Scene) {
        scene.rollback_new_entities(&self.added);
        remove_layers(scene, &self.created_layers);
        scene.rollback_new_entities(&self.mark_entities);
        if let Some(before) = self.mark_before {
            let _ = scene.document.swap_structure(before);
            scene.bump_geometry();
        }
    }
}

/// Creates the layer `name` unless the drawing has it. Returns whether it was
/// created here.
fn create_layer(scene: &mut Scene, name: &str, slab: bool) -> Result<bool, String> {
    let created = !name.trim().is_empty() && !scene.document.layers.contains(name);
    if !created {
        return Ok(false);
    }
    let style = scene.structural_style()?;
    let look = style::Element::for_layer(name, slab).map(|element| style.layer(element));
    if let Some(look) = look {
        crate::io::linetypes::ensure_named(&mut scene.document, &look.linetype)?;
    }
    scene.ensure_layer(name);
    if let (Some(look), Some(layer)) = (look, scene.document.layers.get_mut(name)) {
        layer.color = look.color;
        layer.line_type = look.linetype.clone();
        layer.line_weight = look.lineweight;
        if slab {
            layer.is_plottable = false;
        }
    }
    // A footing's own layers have a fixed look (see `footing_layer_look`).
    if let Some((colour, linetype)) = footing_layer_look(name) {
        crate::io::linetypes::ensure_named(&mut scene.document, linetype)?;
        if let Some(layer) = scene.document.layers.get_mut(name) {
            layer.color = Color::Index(colour);
            layer.line_type = linetype.to_owned();
        }
    }
    // The pick areas' layers (a slab's and a column's) have no look in the style: they are created
    // no-plot, grey and nearly clear.
    if is_pick_area_layer(name) {
        if let Some(layer) = scene.document.layers.get_mut(name) {
            layer.is_plottable = false;
            layer.color = Color::Index(SLAB_AREA_COLOUR);
            layer.transparency = Transparency::from_percent(SLAB_AREA_TRANSPARENCY);
        }
    }
    Ok(created)
}

/// Creates the drawing-only layer of a piece unless the drawing has it. Returns
/// whether it was created here.
pub(crate) fn ensure_piece_layer(scene: &mut Scene, name: &str) -> Result<bool, String> {
    create_layer(scene, name, false)
}

/// Creates the layer an object draws on unless the drawing has it. A slab's
/// boundary layer (`STR X-DIR`, `STR SOLID 15`, ...) is created no-plot: visible, not
/// printed; the engineer can switch plotting on. A layer the drawing already has is
/// never changed. Returns whether it was created here.
pub(crate) fn ensure_object_layer(
    scene: &mut Scene,
    slab: bool,
    name: &str,
) -> Result<bool, String> {
    create_layer(scene, name, slab)
}

/// Takes layers a failed change created out of the drawing again.
pub(crate) fn remove_layers(scene: &mut Scene, names: &[String]) {
    if names.is_empty() {
        return;
    }
    for name in names.iter().rev() {
        scene.document.layers.remove(name);
    }
    scene.invalidate_layer_dependencies(names);
    scene.layer_table_dirty = true;
}

/// Stage a planned change on `object`: the pieces it adds go into the drawing,
/// through the scene's own add (the commit's path). A slab's ribs are bounded by
/// its band, which is added before them. A refused add removes the ones added
/// before it and the change is not staged; nothing else is written.
pub fn stage_record_change(
    scene: &mut Scene,
    object: Handle,
    change: RecordChange,
) -> Result<StagedChange, StructError> {
    let active = scene.structural_follow_active;
    scene.structural_follow_active = true;
    // A mark of a block the drawing does not have yet (the hollow mark's, say) writes it,
    // and only the structure image takes a block definition back.
    let needs_mark = change.slab.as_ref().is_some_and(|slab| {
        slab.add.iter().any(|(part, piece)| {
            *part == PieceKind::SlabMark
                && crate::modules::structure::slab::mark_style_is_missing(&scene.document, piece)
        })
    });
    let needs_column = change.regenerated.iter().any(|(_, entity)| {
        matches!(
            StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. })))
        ) && !crate::modules::structure::column::definition_is_ready(&scene.document, entity)
    });
    // A number written to the catalogue, the label style and a label layer are drawing data
    // that only the structure image takes back.
    let needs_labels = change
        .labels
        .as_ref()
        .is_some_and(|plan| plan.writes_beyond_entities(&scene.document));
    // The level text is written in the label style, which is created here when the drawing has
    // none: only the structure image takes a text style back.
    // A footing's added pieces write its name, depth and level in the same style.
    let needs_level_text = (change.slab.as_ref().is_some_and(|slab| {
        slab.add.iter().any(|(part, piece)| {
            *part == PieceKind::SlabLevelMark && matches!(piece, EntityType::Text(_))
        })
    }) || change.added.iter().any(is_label_text))
        && !crate::modules::structure::labels::label_style_is_ready(&scene.document);
    let before = (needs_column
        || needs_labels
        || needs_level_text
        || needs_mark)
    .then(|| scene.document.snapshot_structure());
    let mut result = stage_record_change_inner(scene, object, change);
    if let Some(before) = before {
        let definitions = scene
            .document
            .block_records
            .iter()
            .filter(|block| !before.block_records.contains(&block.name))
            .flat_map(|block| {
                // Its members and its BLOCK and ENDBLK markers.
                scene
                    .document
                    .entities_in_block(&block.name)
                    .map(|entity| entity.common().handle)
                    .chain([block.block_entity_handle, block.block_end_handle])
                    .filter(|handle| !handle.is_null())
                    .fold(Vec::new(), |mut handles, handle| {
                        if !handles.contains(&handle) {
                            handles.push(handle);
                        }
                        handles
                    })
            })
            .collect();
        match &mut result {
            Ok(staged) => {
                staged.mark_before = Some(before);
                staged.mark_entities = definitions;
            }
            Err(_) => {
                scene.rollback_new_entities(&definitions);
                let _ = scene.document.swap_structure(before);
                scene.bump_geometry();
            }
        }
    }
    scene.structural_follow_active = active;
    result
}

/// Whether `entity` is a text written in the label style (the level text of a slab, the name,
/// depth and level of a footing).
pub(crate) fn is_label_text(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::Text(text)
            if text.style.eq_ignore_ascii_case(crate::modules::structure::labels::LABEL_STYLE)
    )
}

fn stage_record_change_inner(
    scene: &mut Scene,
    object: Handle,
    change: RecordChange,
) -> Result<StagedChange, StructError> {
    // Linetype scale only: a drawing with no units (record sync in tests; the tools
    // refuse such drawings) keeps the library's own scale.
    let metre = units::metre_for(scene.document.header.insertion_units)
        .unwrap_or(hatch::METRIC_PER_IMPERIAL);
    let owner = scene
        .document
        .get_entity(object)
        .ok_or(StructError::NoEntity)?
        .common()
        .owner_handle;
    let held_layers = crate::modules::structure::column::held_pieces_of(scene, object)
        .into_iter()
        .map(|(_, layer)| layer)
        .collect();
    let RecordChange {
        values,
        layer,
        slab_layer,
        mut regenerated,
        mut added,
        removed,
        hatch_rings,
        slab,
        labels,
    } = change;
    if let StructRecord::Object(kind) = StructRecord::decode(&values)? {
        if style::HatchKind::of(&kind).is_some() {
            let style = scene.structural_style().map_err(StructError::Style)?;
            let metre = if added
                .iter()
                .any(|piece| matches!(piece, EntityType::Hatch(_)))
            {
                units::metre_for(scene.document.header.insertion_units)?
            } else {
                1.0
            };
            style
                .apply_pieces(&kind, added.iter_mut(), metre)
                .map_err(StructError::Style)?;
        }
    }
    let (slab_pieces, mut erased, mut notices) = match slab {
        Some(plan) => (plan.add, plan.remove, plan.notices),
        None => (Vec::new(), Vec::new(), Vec::new()),
    };
    let mut pieces: Vec<(Option<PieceKind>, EntityType)> =
        added.into_iter().map(|piece| (None, piece)).collect();
    pieces.extend(
        slab_pieces
            .into_iter()
            .map(|(part, piece)| (Some(part), piece)),
    );
    let mut added_handles: Vec<Handle> = Vec::with_capacity(pieces.len());
    let mut created_layers: Vec<String> = Vec::new();
    if ensure_object_layer(scene, slab_layer, &layer).map_err(StructError::Style)? {
        created_layers.push(layer.clone());
    }
    for (_, entity) in &regenerated {
        crate::modules::structure::column::bind_column(scene, entity)
            .map_err(StructError::Style)?;
    }
    // The marks the element's types are given and the labels that write them; the label
    // pieces join the element's own pieces below.
    if let Some(plan) = labels {
        let resolved = crate::modules::structure::labels::resolve(scene, plan)?;
        regenerated.extend(resolved.replace);
        pieces.extend(
            resolved
                .add
                .into_iter()
                .map(|(part, piece)| (Some(part), piece)),
        );
        erased.extend(resolved.remove);
        notices.extend(resolved.notices);
    }
    let mut band_handles = Vec::new();
    for (part, mut piece) in pieces {
        if part == Some(PieceKind::Ribs) {
            // A bay's band loops precede its hatch, in the same order as its paths.
            if let EntityType::Hatch(hatch) = &mut piece {
                for (path, band) in hatch.paths.iter_mut().zip(band_handles.drain(..)) {
                    path.boundary_handles = vec![band];
                }
            }
        }
        take_layer_look(piece.common_mut(), metre);
        let piece_layer_name = piece.common().layer.clone();
        match ensure_piece_layer(scene, &piece_layer_name) {
            Ok(true) => created_layers.push(piece_layer_name),
            Ok(false) => {}
            Err(message) => {
                scene.rollback_new_entities(&added_handles);
                remove_layers(scene, &created_layers);
                return Err(StructError::Style(message));
            }
        }
        if let Err(message) = crate::modules::structure::slab::bind_mark(scene, &mut piece) {
            scene.rollback_new_entities(&added_handles);
            remove_layers(scene, &created_layers);
            return Err(StructError::Style(message));
        }
        // The level text is set in the label style: bound here as the labels bind it.
        if (part == Some(PieceKind::SlabLevelMark) && matches!(piece, EntityType::Text(_)))
            || is_label_text(&piece)
        {
            if let Err(message) = crate::modules::structure::labels::bind_label_style(scene) {
                scene.rollback_new_entities(&added_handles);
                remove_layers(scene, &created_layers);
                return Err(StructError::Style(message));
            }
        }
        let piece_handle = scene.add_entity_for_owner(piece, owner);
        if piece_handle.is_null() {
            scene.rollback_new_entities(&added_handles);
            remove_layers(scene, &created_layers);
            return Err(StructError::PieceRefused);
        }
        if part == Some(PieceKind::SolidBand) {
            band_handles.push(piece_handle);
        }
        added_handles.push(piece_handle);
    }
    erased.extend(removed);
    Ok(StagedChange {
        object,
        values,
        layer,
        regenerated,
        erased,
        hatch_rings,
        added: added_handles,
        created_layers,
        notices,
        held_layers,
        mark_before: None,
        mark_entities: Vec::new(),
    })
}

/// An entity without its path's durable vertex IDs. A checked write gives a path
/// its IDs and history keeps them, advancing their allocation counter as it keeps
/// the handle seed, so a test snapshot compares paths without them.
#[cfg(test)]
pub(crate) fn without_path_ids(mut entity: EntityType) -> EntityType {
    match &mut entity {
        EntityType::LwPolyline(polyline) => {
            polyline.vertices.iter_mut().for_each(|vertex| vertex.vertex_id = 0)
        }
        EntityType::Polyline2D(polyline) => {
            polyline.vertices.iter_mut().for_each(|vertex| vertex.id = 0)
        }
        _ => return entity,
    }
    crate::scene::view::dispatch::set_xdata_of(
        &mut entity,
        codec::entities::PATH_ID_XDATA_APPLICATION,
        None,
        None,
    );
    entity
}

/// The entities drawn in the drawing's spaces (model space and every layout), where
/// structural objects live; block definition contents are not among them.
pub(crate) fn drawing_entities(doc: &CadDocument) -> impl Iterator<Item = &EntityType> + '_ {
    drawing_entities_in(doc, None)
}

pub(crate) fn drawing_entities_in(
    doc: &CadDocument,
    edited_block: Option<Handle>,
) -> impl Iterator<Item = &EntityType> + '_ {
    doc.block_records
        .iter()
        .filter(move |record| {
            record.is_model_space()
                || record.is_paper_space()
                || edited_block == Some(record.handle)
        })
        .flat_map(|record| record.entity_handles.iter())
        .filter_map(|handle| doc.get_entity(*handle))
}

/// Use the scene's maintained record membership; document-only planners read
/// the drawing's spaces as before.
pub(crate) fn record_entities_in(
    source: &impl RecordSource,
    edited_block: Option<Handle>,
) -> Vec<&EntityType> {
    let doc = source.structural_document();
    match source.structural_record_handles() {
        Some(handles) => {
            // The index may hold the block being edited; only the scope asked for counts.
            let owners: HashSet<Handle> = doc
                .block_records
                .iter()
                .filter(|record| {
                    record.is_model_space()
                        || record.is_paper_space()
                        || edited_block == Some(record.handle)
                })
                .map(|record| record.handle)
                .collect();
            let mut handles = handles.iter().copied().collect::<Vec<_>>();
            handles.sort_unstable_by_key(|handle| handle.value());
            handles
                .into_iter()
                .filter_map(|handle| doc.get_entity(handle))
                .filter(|entity| owners.contains(&entity.common().owner_handle))
                .collect()
        }
        None => drawing_entities_in(doc, edited_block).collect(),
    }
}

impl Scene {
    pub(crate) fn structural_entities(&self) -> impl Iterator<Item = &EntityType> + '_ {
        drawing_entities_in(&self.document, self.block_edit_block)
    }
}

/// Finish a staged change. The record and its layer are written, the regenerated
/// entities are rewritten in place (keeping the common data the drawing gives
/// them), the outline each hatch path names is bound, and the pieces the object no
/// longer has are erased. Pieces on a locked layer are regenerated and erased all
/// the same: they belong to the object. The scene's derived caches follow every
/// entity written and the display is told what changed, so any caller leaves the
/// render and pick models right. Returns what changed.
pub fn finish_record_change(
    scene: &mut Scene,
    mut staged: StagedChange,
) -> Result<ChangeReport, StructError> {
    let active = scene.structural_follow_active;
    scene.structural_follow_active = true;
    let object = staged.object;
    // Binding a beam style or registering XDATA may change the tables too.
    let structure_before = scene.document.snapshot_structure();
    let result = (|| -> Result<ChangeReport, StructError> {
        let mut regenerated = std::mem::take(&mut staged.regenerated);
        if let Some(rings) = &staged.hatch_rings {
            let outlines = rings.outlines(&staged.added, object);
            if rings.hatch.is_null() {
                let hatch = staged.added.iter().find_map(|handle| {
                    match scene.document.get_entity(*handle) {
                        Some(EntityType::Hatch(hatch)) => Some((*handle, hatch.clone())),
                        _ => None,
                    }
                });
                if let Some((handle, mut hatch)) = hatch {
                    hatch.is_associative = true;
                    for (index, path) in hatch.paths.iter_mut().enumerate() {
                        path.boundary_handles = vec![outlines.get(index).copied().unwrap_or(object)];
                    }
                    hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
                    regenerated.push((handle, EntityType::Hatch(hatch)));
                }
            }
            if let Some((_, EntityType::Hatch(hatch))) = regenerated
                .iter_mut()
                .find(|(piece, _)| *piece == rings.hatch)
            {
                for (index, path) in hatch.paths.iter_mut().enumerate() {
                    path.boundary_handles = vec![outlines.get(index).copied().unwrap_or(object)];
                }
                hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
            }
        }
        scene.ensure_app_id(APP_NAME);
        let mut entity = scene
            .document
            .get_entity(object)
            .cloned()
            .ok_or(StructError::NoEntity)?;
        let app_handle = scene.document.app_ids.get(APP_NAME).map(|app| app.handle.value());
        crate::scene::view::dispatch::set_xdata_of(
            &mut entity,
            APP_NAME,
            app_handle,
            Some(std::mem::take(&mut staged.values)),
        );
        entity.common_mut().layer = staged.layer.clone();
        let path_app = scene
            .document
            .app_ids
            .get(codec::entities::PATH_ID_XDATA_APPLICATION)
            .map(|app| app.handle.value());
        let mut updates = vec![entity];
        let mut regenerated_handles: Vec<Handle> = Vec::with_capacity(regenerated.len());
        for (piece, mut planned) in regenerated {
            // A piece no longer in the drawing, or planned twice, is not written.
            if regenerated_handles.contains(&piece) {
                continue;
            }
            let common = if piece == object {
                updates[0].common().clone()
            } else {
                let Some(entity) = scene.document.get_entity(piece) else {
                    continue;
                };
                entity.common().clone()
            };
            crate::modules::structure::beam::bind_style(&mut scene.document, &mut planned);
            *planned.common_mut() = common;
            planned.common_mut().handle = piece;
            // The kept common data names the old path's durable IDs, which need not
            // fit the new geometry: the shared write maps them from the drawing.
            crate::scene::view::dispatch::set_xdata_of(
                &mut planned,
                codec::entities::PATH_ID_XDATA_APPLICATION,
                path_app,
                None,
            );
            if piece == object {
                updates[0] = planned;
            } else {
                updates.push(planned);
            }
            regenerated_handles.push(piece);
        }
        scene
            .update_entities_checked_with(updates, &[], true)
            .map_err(StructError::Style)?;
        let removed = scene.erase_regenerated_pieces(&staged.erased);
        let mut notices = std::mem::take(&mut staged.notices);
        notices.extend(held_piece_notices(std::mem::take(&mut staged.held_layers)));
        Ok(ChangeReport {
            added: std::mem::take(&mut staged.added),
            removed,
            regenerated: regenerated_handles,
            notices,
        })
    })();
    if result.is_err() {
        let _ = scene.document.swap_structure(structure_before);
        staged.roll_back(scene);
    }
    scene.structural_follow_active = active;
    let mut report = result?;
    if !active {
        append_follow_report(scene, &[(object, ChangeKind::Modified)], &mut report);
    }
    Ok(report)
}

pub(crate) fn held_piece_notices(layers: Vec<String>) -> Vec<String> {
    let mut held: Vec<(String, usize)> = Vec::new();
    for layer in layers {
        match held.iter_mut().find(|(name, _)| *name == layer) {
            Some((_, count)) => *count += 1,
            None => held.push((layer, 1)),
        }
    }
    held.into_iter()
        .map(|(layer, count)| match count {
            1 => format!("1 piece on locked layer {layer} was left as it is."),
            count => format!("{count} pieces on locked layer {layer} were left as they are."),
        })
        .collect()
}

fn append_follow_report(
    scene: &mut Scene,
    changes: &[(Handle, ChangeKind)],
    report: &mut ChangeReport,
) {
    for (handle, kind) in scene.refresh_structural_dependents_after_pieces(changes) {
        match kind {
            ChangeKind::Added => report.added.push(handle),
            ChangeKind::Removed => report.removed.push(handle),
            ChangeKind::Modified => report.regenerated.push(handle),
        }
    }
}

/// Write a planned change through the scene: [`stage_record_change`], then
/// [`finish_record_change`]. A refused change writes nothing.
pub fn apply_record_change(
    scene: &mut Scene,
    handle: Handle,
    change: RecordChange,
) -> Result<ChangeReport, StructError> {
    let staged = stage_record_change(scene, handle, change)?;
    finish_record_change(scene, staged)
}

/// Write the planned changes of several objects as one: every change is staged
/// before any is finished, and one refused while staging takes back the pieces the
/// earlier ones added, so the drawing holds all of the changes or none of them. One
/// refused while writing takes back the changes staged after it; those written
/// before it are undone by the caller's history recording. Returns what each did,
/// in order.
pub fn apply_record_changes(
    scene: &mut Scene,
    changes: Vec<(Handle, RecordChange)>,
) -> Result<Vec<(Handle, ChangeReport)>, StructError> {
    let active = scene.structural_follow_active;
    scene.structural_follow_active = true;
    let result = apply_record_changes_inner(scene, changes);
    scene.structural_follow_active = active;
    let mut reports = result?;
    if !active {
        let changed = reports
            .iter()
            .map(|(handle, _)| (*handle, ChangeKind::Modified))
            .collect::<Vec<_>>();
        if let Some((_, report)) = reports.first_mut() {
            append_follow_report(scene, &changed, report);
        }
    }
    Ok(reports)
}

fn apply_record_changes_inner(
    scene: &mut Scene,
    changes: Vec<(Handle, RecordChange)>,
) -> Result<Vec<(Handle, ChangeReport)>, StructError> {
    let mut staged: Vec<StagedChange> = Vec::with_capacity(changes.len());
    for (handle, change) in changes {
        match stage_record_change(scene, handle, change) {
            Ok(next) => staged.push(next),
            Err(error) => {
                for earlier in staged.into_iter().rev() {
                    earlier.roll_back(scene);
                }
                return Err(error);
            }
        }
    }
    let held_layers = staged.iter_mut()
        .flat_map(|change| std::mem::take(&mut change.held_layers))
        .collect();
    if let Some(last) = staged.last_mut() {
        last.held_layers = held_layers;
    }
    // A refused write rolls back the changes still staged after it; the changes
    // already finished are undone by the caller's history recording.
    let mut reports = Vec::with_capacity(staged.len());
    let mut pending = staged.into_iter();
    while let Some(change) = pending.next() {
        let object = change.object;
        match finish_record_change(scene, change) {
            Ok(report) => reports.push((object, report)),
            Err(error) => {
                for later in pending.rev() {
                    later.roll_back(scene);
                }
                return Err(error);
            }
        }
    }
    Ok(reports)
}

/// Writes the label plans of several elements as one change, outside any record change: the
/// types that lack a number are numbered, and every label is added, rewritten where it is or
/// erased as planned. A plan that cannot be written takes back what was written before it, the
/// catalogue and the style included. The caller records the undo step around it, with the
/// structure image (the catalogue is not an entity). Returns what changed, with the notices.
pub(crate) fn apply_labels(
    scene: &mut Scene,
    plans: Vec<(Handle, crate::modules::structure::labels::LabelPlan)>,
) -> Result<ChangeReport, StructError> {
    let mut report = ChangeReport::default();
    if plans.is_empty() {
        return Ok(report);
    }
    let active = scene.structural_follow_active;
    scene.structural_follow_active = true;
    let before = scene.document.snapshot_structure();
    let mut added: Vec<Handle> = Vec::new();
    let mut created_layers: Vec<String> = Vec::new();
    let result = apply_labels_inner(scene, plans, &mut report, &mut added, &mut created_layers);
    scene.structural_follow_active = active;
    if let Err(error) = result {
        scene.rollback_new_entities(&added);
        remove_layers(scene, &created_layers);
        let _ = scene.document.swap_structure(before);
        scene.bump_geometry();
        return Err(error);
    }
    Ok(report)
}

/// The writes of [`apply_labels`], with the handles and layers it must take back on a failure.
fn apply_labels_inner(
    scene: &mut Scene,
    plans: Vec<(Handle, crate::modules::structure::labels::LabelPlan)>,
    report: &mut ChangeReport,
    added: &mut Vec<Handle>,
    created_layers: &mut Vec<String>,
) -> Result<(), StructError> {
    let metre = units::metre_for(scene.document.header.insertion_units)
        .unwrap_or(hatch::METRIC_PER_IMPERIAL);
    let mut replaced: Vec<EntityType> = Vec::new();
    let mut erased: Vec<Handle> = Vec::new();
    for (object, plan) in plans {
        // A label whose element is gone can still be erased; only an added one needs the
        // element's owner.
        let owner = scene
            .document
            .get_entity(object)
            .map(|entity| entity.common().owner_handle);
        let resolved = crate::modules::structure::labels::resolve(scene, plan)?;
        for notice in resolved.notices {
            // A notice every element repeats (labels on a locked layer) is said once.
            if !report.notices.contains(&notice) {
                report.notices.push(notice);
            }
        }
        for (label, mut planned) in resolved.replace {
            let Some(existing) = scene.document.get_entity(label) else {
                continue;
            };
            // The label keeps the common data the drawing gave it: its place in the drawing
            // and its record.
            *planned.common_mut() = existing.common().clone();
            planned.common_mut().handle = label;
            replaced.push(planned);
            report.regenerated.push(label);
        }
        for (_, mut piece) in resolved.add {
            take_layer_look(piece.common_mut(), metre);
            let name = piece.common().layer.clone();
            if ensure_piece_layer(scene, &name).map_err(StructError::Style)? {
                created_layers.push(name);
            }
            let handle =
                scene.add_entity_for_owner(piece, owner.ok_or(StructError::NoEntity)?);
            if handle.is_null() {
                return Err(StructError::PieceRefused);
            }
            added.push(handle);
            report.added.push(handle);
        }
        erased.extend(resolved.remove);
    }
    if !replaced.is_empty() {
        scene
            .update_entities_checked_with(replaced, &[], true)
            .map_err(StructError::Style)?;
    }
    report.removed = scene.erase_regenerated_pieces(&erased);
    Ok(())
}

/// Bring an object's record and layer in line after its data changed. The record is
/// read from the drawing, planned and applied on one path, so the object and its
/// pieces are regenerated once.
pub fn on_record_changed(scene: &mut Scene, handle: Handle) -> Result<(), StructError> {
    on_record_changed_report(scene, handle).map(|_| ())
}

/// [`on_record_changed`], reporting what changed in the drawing.
pub fn on_record_changed_report(
    scene: &mut Scene,
    handle: Handle,
) -> Result<ChangeReport, StructError> {
    let record = StructRecord::read(&scene.document, handle)?.ok_or(StructError::NoRecord)?;
    let change = plan_record_change(scene, handle, &record)?;
    apply_record_change(scene, handle, change)
}

/// Creates the layer `name` in `doc` unless it exists.
pub(crate) fn ensure_layer(doc: &mut CadDocument, name: &str) {
    if doc.layers.contains(name) {
        return;
    }
    let mut layer = codec::tables::Layer::new(name);
    layer.handle = doc.allocate_handle();
    let _ = doc.layers.add(layer);
}

/// Whether an entity carries a `TYREX_STRUCT` record, as a structured record
/// or as a verbatim DWG block naming the application.
pub(crate) fn carries_record(common: &EntityCommon, doc: &CadDocument) -> bool {
    common.extended_data.get_record(APP_NAME).is_some()
        || doc.app_ids.get(APP_NAME).is_some_and(|app| {
            common
                .extended_data
                .raw_dwg_eed
                .iter()
                .any(|(handle, _)| *handle == app.handle.value())
        })
}

/// Remove the `TYREX_STRUCT` record, structured and verbatim, from `common`.
/// Other applications' XDATA stays as it is.
pub(crate) fn strip_record(common: &mut EntityCommon, doc: &CadDocument) {
    common.extended_data.remove_record(APP_NAME);
    if let Some(app) = doc.app_ids.get(APP_NAME) {
        let app_handle = app.handle.value();
        common
            .extended_data
            .raw_dwg_eed
            .retain(|(handle, _)| *handle != app_handle);
    }
}

/// After a paste or a WBLOCK, point each copied drawing piece at the copy of
/// its object. A piece whose object was not copied stops claiming to belong
/// to one: its record is removed, so it cannot attach to an unrelated handle.
pub(crate) fn remap_copied_pieces(
    doc: &mut CadDocument,
    handle_map: &rustc_hash::FxHashMap<Handle, Handle>,
) {
    let copies: Vec<Handle> = handle_map.values().copied().collect();
    for copy in copies {
        let Some(entity) = doc.get_entity_mut(copy) else {
            continue;
        };
        let xdata = &mut entity.common_mut().extended_data;
        let Ok(Some(StructRecord::Piece { part, parent })) = StructRecord::from_xdata(xdata) else {
            continue;
        };
        let relinked = handle_map
            .get(&parent)
            .map(|new_parent| StructRecord::Piece {
                part,
                parent: *new_parent,
            });
        let kept = relinked.is_some_and(|record| record.write_xdata(xdata).is_ok());
        if !kept {
            xdata.remove_record(APP_NAME);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Line, LwPolyline, LwVertex};
    use codec::types::Vector2;
    use codec::xdata::XDataValue;
    use codec::{DxfVersion, EntityType};

    fn column_record() -> StructRecord {
        StructRecord::Object(StructKind::Column {
            width_cm: 30.0,
            depth_cm: 70.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
    }

    fn beam_record(width_cm: f64, kind: BeamKind) -> StructRecord {
        StructRecord::Object(StructKind::Beam {
            width_cm,
            depth_cm: 70.0,
            kind,
            upper_cm: if kind == BeamKind::Inverted { 40.0 } else { 0.0 },
            rebar: None,
        })
    }

    fn line(doc: &mut CadDocument) -> Handle {
        doc.add_entity(EntityType::Line(Line::new()))
            .expect("a line is added")
    }

    fn first_record(doc: &CadDocument) -> Option<StructRecord> {
        doc.entities().find_map(|entity| {
            StructRecord::from_xdata(&entity.common().extended_data)
                .ok()
                .flatten()
        })
    }

    fn dwg_roundtrip(doc: &CadDocument) -> CadDocument {
        let bytes = crate::io::save_to_bytes(doc, "dwg", DxfVersion::AC1032)
            .expect("the drawing saves as DWG");
        crate::io::load_bytes("structural.dwg", bytes).expect("the DWG reloads")
    }

    #[test]
    fn layer_names_follow_the_contract() {
        let column = StructKind::Column {
            width_cm: 30.0,
            depth_cm: 70.0,
            state: ColumnState::Stopped,
            rebar: None,
        };
        assert_eq!(layer_for(&column), "STR COL");
        assert_eq!(
            layer_for(&StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            }),
            "STR B 30x70"
        );
        assert_eq!(
            layer_for(&StructKind::Beam {
                width_cm: 80.0,
                depth_cm: 50.0,
                kind: BeamKind::Hidden,
                upper_cm: 0.0,
                rebar: None,
            }),
            "STR HB 80x50"
        );
        assert_eq!(
            layer_for(&StructKind::Beam {
                width_cm: 30.5,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            }),
            "STR B 30.5x70"
        );
        assert_eq!(
            layer_for(&StructKind::Beam {
                width_cm: 25.2,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            }),
            "STR B 25.2x70"
        );
        let slab = |slab_type, thickness_cm| StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        };
        assert_eq!(layer_for(&slab(SlabType::HollowX, 20.0)), "STR X-DIR");
        assert_eq!(layer_for(&slab(SlabType::HollowY, 20.0)), "STR Y-DIR");
        assert_eq!(layer_for(&slab(SlabType::HollowXY, 20.0)), "STR XY-DIR");
        assert_eq!(layer_for(&slab(SlabType::Solid, 15.0)), "STR SOLID 15");
        assert_eq!(layer_for(&slab(SlabType::Flat, 20.0)), "STR SOLID 20");
        assert_eq!(layer_for(&slab(SlabType::Solid, 12.5)), "STR SOLID 12.5");
        let wall = |thickness_cm| StructKind::Wall {
            thickness_cm,
            state: ColumnState::Planted,
        };
        assert_eq!(layer_for(&wall(25.0)), "STR WALL 25");
        assert_eq!(layer_for(&wall(12.5)), "STR WALL 12.5");
        assert_eq!(layer_for(&StructKind::Opening), "STR OPENING");
        assert_eq!(piece_layer(PieceKind::ColumnHatch), "STR COL HATCH");
        assert_eq!(piece_layer(PieceKind::Ribs), "STR RIBS");
        assert_eq!(piece_layer(PieceKind::RibMark), "STR SLAB-MARK");
        assert_eq!(etabs_layer("B 30x70"), "DXF B 30x70");
        assert_eq!(etabs_layer("Col"), "DXF Col");
    }

    #[test]
    fn rib_under_wall_and_inverted_beams_have_their_own_layer_and_etabs_names() {
        let rib = StructKind::Beam {
            width_cm: 35.0,
            depth_cm: 40.0,
            kind: BeamKind::RibUnderWall,
            upper_cm: 0.0,
            rebar: None,
        };
        assert_eq!(layer_for(&rib), "STR RIP 35x40");
        assert_eq!(etabs_name(&rib), "RIP 35x40");
        assert_eq!(etabs_layer(&etabs_name(&rib)), "DXF RIP 35x40");
        // The upper height is stored data: it is not part of the layer name.
        let inverted = |upper_cm| StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 80.0,
            kind: BeamKind::Inverted,
            upper_cm,
            rebar: None,
        };
        assert_eq!(layer_for(&inverted(50.0)), "STR IB 25x80");
        assert_eq!(layer_for(&inverted(40.0)), "STR IB 25x80");
        assert_eq!(etabs_layer(&etabs_name(&inverted(50.0))), "DXF IB 25x80");
        assert_eq!(
            StructRecord::Object(inverted(50.0)).layer(),
            "STR IB 25x80"
        );
    }

    #[test]
    fn writing_registers_the_application_and_reads_back() {
        let mut doc = CadDocument::new();
        let handle = line(&mut doc);
        let record = column_record();

        record
            .write(&mut doc, handle)
            .expect("the record is stored");
        assert!(doc.app_ids.contains(APP_NAME), "the APPID is registered");
        assert_eq!(StructRecord::read(&doc, handle), Ok(Some(record)));

        StructRecord::remove(&mut doc, handle).expect("the record is removed");
        assert_eq!(StructRecord::read(&doc, handle), Ok(None));
    }

    #[test]
    fn an_invalid_record_leaves_the_entity_untouched() {
        let mut doc = CadDocument::new();
        let handle = line(&mut doc);
        let invalid = StructRecord::Object(StructKind::Column {
            width_cm: 0.0,
            depth_cm: 70.0,
            state: ColumnState::Continuous,
            rebar: None,
        });

        assert!(invalid.write(&mut doc, handle).is_err());
        assert_eq!(StructRecord::read(&doc, handle), Ok(None));
        assert!(!doc.app_ids.contains(APP_NAME));
        assert_eq!(
            column_record().write(&mut doc, Handle::new(0xFFFF_FFFF)),
            Err(StructError::NoEntity)
        );
    }

    #[test]
    fn dxf_and_dwg_saves_keep_the_record() {
        let record = StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowY,
            thickness_cm: 25.5,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        });
        for ext in ["dxf", "dwg"] {
            let mut doc = CadDocument::new();
            let handle = line(&mut doc);
            record
                .write(&mut doc, handle)
                .expect("the record is stored");

            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032)
                .unwrap_or_else(|e| panic!("save {ext}: {e}"));
            let loaded = crate::io::load_bytes(&format!("structural.{ext}"), bytes)
                .unwrap_or_else(|e| panic!("reload {ext}: {e}"));
            assert_eq!(
                first_record(&loaded),
                Some(record.clone()),
                "{ext} keeps the record"
            );
        }
    }

    #[test]
    fn a_record_change_moves_the_entity_to_its_layer() {
        let mut scene = Scene::new();
        let handle = line(&mut scene.document);
        assert_eq!(
            on_record_changed(&mut scene, handle),
            Err(StructError::NoRecord),
            "an entity without a record has nothing to sync"
        );

        beam_record(30.0, BeamKind::Dropped)
            .write(&mut scene.document, handle)
            .unwrap();
        on_record_changed(&mut scene, handle).expect("the record syncs");
        assert_eq!(
            scene.document.get_entity(handle).unwrap().common().layer,
            "STR B 30x70"
        );
        assert!(scene.document.layers.contains("STR B 30x70"));

        beam_record(40.0, BeamKind::Dropped)
            .write(&mut scene.document, handle)
            .unwrap();
        on_record_changed(&mut scene, handle).unwrap();
        assert_eq!(
            scene.document.get_entity(handle).unwrap().common().layer,
            "STR B 40x70"
        );

        beam_record(40.0, BeamKind::Hidden)
            .write(&mut scene.document, handle)
            .unwrap();
        on_record_changed(&mut scene, handle).unwrap();
        assert_eq!(
            scene.document.get_entity(handle).unwrap().common().layer,
            "STR HB 40x70"
        );
    }

    #[test]
    fn exploding_a_structural_object_strips_only_its_record() {
        let mut doc = CadDocument::new();
        let mut polyline = LwPolyline::new();
        for (x, y) in [(0.0, 0.0), (30.0, 0.0), (30.0, 70.0), (0.0, 70.0)] {
            polyline.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        polyline.is_closed = true;
        let handle = doc
            .add_entity(EntityType::LwPolyline(polyline))
            .expect("the polyline is added");
        column_record().write(&mut doc, handle).unwrap();
        crate::scene::view::dispatch::set_entity_xdata(
            &mut doc,
            handle,
            "OTHER_APP",
            Some(vec![XDataValue::String("kept".to_owned())]),
        );

        let object = doc.get_entity(handle).unwrap().clone();
        let pieces = crate::modules::draw::modify::explode::explode_entity(&object, &doc);
        assert_eq!(pieces.len(), 4, "the closed rectangle has four sides");
        for piece in &pieces {
            let xdata = &piece.common().extended_data;
            assert!(
                xdata.get_record(APP_NAME).is_none(),
                "a piece must not claim to be the object"
            );
            assert!(
                matches!(
                    xdata.get_record("OTHER_APP").map(|r| r.values.as_slice()),
                    Some([XDataValue::String(text)]) if text == "kept"
                ),
                "other applications keep their XDATA"
            );
        }
    }

    fn triangle(at: f64) -> EntityType {
        let mut poly = LwPolyline::new();
        for (x, y) in [(at, 0.0), (at + 1.0, 0.0), (at + 1.0, 1.0)] {
            poly.vertices.push(LwVertex::new(Vector2::new(x, y)));
        }
        poly.is_closed = true;
        EntityType::LwPolyline(poly)
    }

    /// A planned change that writes `record` and adds `pieces`.
    fn change_adding(record: &StructRecord, pieces: Vec<EntityType>) -> RecordChange {
        RecordChange {
            values: record.encode().expect("the record encodes"),
            layer: record.layer(),
            slab_layer: matches!(record, StructRecord::Object(StructKind::Slab { .. })),
            regenerated: Vec::new(),
            added: pieces,
            removed: Vec::new(),
            hatch_rings: None,
            slab: None,
            labels: None,
        }
    }

    #[test]
    fn a_hatch_path_is_never_bound_to_its_own_hatch() {
        let hatch = Handle::new(0x50);
        let object = Handle::new(0x40);
        let outline = Handle::new(0x41);
        let added_outline = Handle::new(0x60);
        let rings = HatchRings {
            hatch,
            rings: vec![
                RingPiece::Existing(outline),
                RingPiece::Added(0),
                // An outline the change did not add, and one that would be the hatch.
                RingPiece::Added(7),
                RingPiece::Existing(hatch),
            ],
        };
        assert_eq!(
            rings.outlines(&[added_outline], object),
            vec![outline, added_outline, object, object],
            "a path with no known outline fills the object, never the hatch"
        );
    }

    fn triangle_on(layer: &str, at: f64) -> EntityType {
        let mut piece = triangle(at);
        piece.common_mut().layer = layer.to_owned();
        piece
    }

    fn layer_names(scene: &Scene) -> Vec<String> {
        scene.document.layers.names().map(str::to_owned).collect()
    }

    #[test]
    fn a_refused_batch_takes_back_the_layers_its_pieces_created_and_keeps_the_selection() {
        let mut scene = Scene::new();
        let first = line(&mut scene.document);
        let second = line(&mut scene.document);
        scene.selected.insert(second);
        let record = beam_record(30.0, BeamKind::Dropped);
        let layers_before = layer_names(&scene);
        let selected_before = scene.selected.clone();
        let entities = scene.document.entities().count();

        // The first change creates one new layer, the second another and then
        // has a piece refused (it takes a handle already in use).
        let mut refused = triangle_on("NEW-RIBS", 5.0);
        refused.common_mut().handle = first;
        let changes = vec![
            (
                first,
                change_adding(&record, vec![triangle_on("NEW-BAND", 0.0)]),
            ),
            (
                second,
                change_adding(&record, vec![triangle_on("NEW-OTHER", 2.0), refused]),
            ),
        ];
        assert_eq!(
            apply_record_changes(&mut scene, changes).map(|_| ()),
            Err(StructError::PieceRefused)
        );
        assert_eq!(
            layer_names(&scene),
            layers_before,
            "no layer the batch created is left behind"
        );
        assert_eq!(scene.document.entities().count(), entities);
        assert_eq!(
            scene.selected, selected_before,
            "the selection is unchanged"
        );

        // A good batch creates its layers, and a layer the drawing had stays.
        scene.ensure_layer("NEW-BAND");
        let layers_before = layer_names(&scene);
        let changes = vec![(
            first,
            change_adding(
                &record,
                vec![triangle_on("NEW-BAND", 0.0), triangle_on("NEW-OTHER", 2.0)],
            ),
        )];
        apply_record_changes(&mut scene, changes).expect("the batch is written");
        let mut expected = layers_before;
        expected.push("NEW-OTHER".to_owned());
        expected.push("STR B 30x70".to_owned());
        let mut actual = layer_names(&scene);
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);
    }

    #[test]
    fn a_slab_change_creates_its_boundary_layer_no_plot_and_leaves_an_existing_one() {
        let slab = |slab_type, thickness_cm| {
            StructRecord::Object(StructKind::Slab {
                slab_type,
                thickness_cm,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            })
        };
        let mut scene = Scene::new();
        let handle = line(&mut scene.document);
        let other = line(&mut scene.document);
        // The drawing already has a plottable `STR SOLID 20`, as a user may have made it.
        scene.ensure_layer("STR SOLID 20");

        for (record, expected_plot) in [
            (slab(SlabType::HollowX, 25.0), false),
            (slab(SlabType::Solid, 20.0), true),
        ] {
            let target = if expected_plot { other } else { handle };
            record.write(&mut scene.document, target).unwrap();
            on_record_changed(&mut scene, target).expect("the record syncs");
            let layer = record.layer();
            assert_eq!(
                scene.document.layers.get(&layer).unwrap().is_plottable,
                expected_plot,
                "{layer}"
            );
        }
        // Another structural layer is plottable as it always was.
        beam_record(30.0, BeamKind::Dropped)
            .write(&mut scene.document, other)
            .unwrap();
        on_record_changed(&mut scene, other).unwrap();
        assert!(scene.document.layers.get("STR B 30x70").unwrap().is_plottable);
    }

    #[test]
    fn a_batch_with_a_refused_piece_changes_nothing_and_a_good_one_writes_all() {
        let mut scene = Scene::new();
        let first = line(&mut scene.document);
        let second = line(&mut scene.document);
        let record = beam_record(30.0, BeamKind::Dropped);
        let entities = scene.document.entities().count();

        // The second change's second piece takes a handle that is already in use,
        // which the drawing refuses after the first change's piece and the second
        // change's first piece went in.
        let mut refused = triangle(5.0);
        refused.common_mut().handle = first;
        let changes = vec![
            (first, change_adding(&record, vec![triangle(0.0)])),
            (second, change_adding(&record, vec![triangle(2.0), refused])),
        ];
        assert_eq!(
            apply_record_changes(&mut scene, changes).map(|_| ()),
            Err(StructError::PieceRefused)
        );
        assert_eq!(
            scene.document.entities().count(),
            entities,
            "every piece the batch had added is taken back"
        );
        for object in [first, second] {
            assert_eq!(StructRecord::read(&scene.document, object), Ok(None));
            assert_eq!(
                scene.document.get_entity(object).unwrap().common().layer,
                "0"
            );
        }

        let changes = vec![
            (first, change_adding(&record, vec![triangle(0.0)])),
            (
                second,
                change_adding(&record, vec![triangle(2.0), triangle(4.0)]),
            ),
        ];
        let reports = apply_record_changes(&mut scene, changes).expect("the batch is written");
        assert_eq!(reports.len(), 2);
        assert_eq!(reports[0].1.added.len(), 1);
        assert_eq!(reports[1].1.added.len(), 2);
        assert_eq!(scene.document.entities().count(), entities + 3);
        for object in [first, second] {
            assert_eq!(
                StructRecord::read(&scene.document, object),
                Ok(Some(record.clone()))
            );
            assert_eq!(
                scene.document.get_entity(object).unwrap().common().layer,
                "STR B 30x70"
            );
        }
    }

    /// Paste and WBLOCK run the same document kernel, so these tests drive
    /// the kernels the commands call.
    mod transfer {
        use super::*;
        use crate::app::{copy_to_clipboard_kernel, paste_entities_kernel, PasteSpace};

        fn paste(
            source: &CadDocument,
            handles: &[Handle],
            target: &mut CadDocument,
        ) -> Vec<Handle> {
            let (entities, deps) = copy_to_clipboard_kernel(source, handles);
            let (pasted, _) =
                paste_entities_kernel(target, &entities, &deps, None, PasteSpace::Model);
            pasted
        }

        #[test]
        fn paste_into_another_drawing_keeps_the_application_and_record() {
            let mut source = CadDocument::new();
            let handle = line(&mut source);
            let record = column_record();
            record.write(&mut source, handle).unwrap();

            let mut target = CadDocument::new();
            let pasted = paste(&source, &[handle], &mut target);
            assert!(target.app_ids.contains(APP_NAME));
            assert_eq!(
                StructRecord::read(&target, pasted[0]),
                Ok(Some(record.clone()))
            );

            let reloaded = dwg_roundtrip(&target);
            assert_eq!(first_record(&reloaded), Some(record));
        }

        #[test]
        fn wblock_keeps_the_application_and_record_through_dwg() {
            let mut source = CadDocument::new();
            let handle = line(&mut source);
            let record = beam_record(30.0, BeamKind::Dropped);
            record.write(&mut source, handle).unwrap();

            let exported =
                crate::modules::insert::wblock::extract_entities_to_doc(&source, &[handle])
                    .expect("the entity exports");
            assert!(exported.app_ids.contains(APP_NAME));
            let reloaded = dwg_roundtrip(&exported);
            assert_eq!(first_record(&reloaded), Some(record));
        }

        #[test]
        fn a_record_read_from_dwg_does_not_name_the_source_application_in_the_target() {
            // The source record comes back from DWG as a verbatim block naming
            // the source's TYREX_STRUCT handle. The target's application with
            // that handle is an unrelated one, which the block must not reach.
            let mut first = CadDocument::new();
            let handle = line(&mut first);
            let record = column_record();
            record.write(&mut first, handle).unwrap();
            let source = dwg_roundtrip(&first);
            let source_app = source.app_ids.get(APP_NAME).unwrap().handle;
            let source_line = source.entities().next().unwrap().common().handle;

            let mut target = CadDocument::new();
            let mut unrelated = codec::tables::AppId::new("OTHER_APP");
            unrelated.handle = source_app;
            target
                .app_ids
                .add(unrelated)
                .expect("the application is added");
            // Handles the target allocates from now on must not reuse the
            // unrelated application's value, or the DWG save sees two owners.
            while target.allocate_handle().value() <= source_app.value() {}

            let pasted = paste(&source, &[source_line], &mut target);
            let reloaded = dwg_roundtrip(&target);
            assert_eq!(first_record(&reloaded), Some(record));
            assert!(
                reloaded.entities().all(|e| e
                    .common()
                    .extended_data
                    .get_record("OTHER_APP")
                    .is_none()),
                "no entity gains a record of an application it never had"
            );
            assert!(reloaded.get_entity(pasted[0]).is_some());
        }

        #[test]
        fn a_piece_keeps_its_object_only_when_the_object_is_copied() {
            let mut source = CadDocument::new();
            let object = line(&mut source);
            let piece = line(&mut source);
            column_record().write(&mut source, object).unwrap();
            let piece_record = StructRecord::Piece {
                part: PieceKind::ColumnHatch,
                parent: object,
            };
            piece_record.write(&mut source, piece).unwrap();

            let mut target = CadDocument::new();
            let both = paste(&source, &[object, piece], &mut target);
            assert_eq!(
                StructRecord::read(&target, both[1]),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::ColumnHatch,
                    parent: both[0],
                })),
                "the piece follows its copied object"
            );

            let mut alone = CadDocument::new();
            let only_piece = paste(&source, &[piece], &mut alone);
            assert_eq!(
                StructRecord::read(&alone, only_piece[0]),
                Ok(None),
                "a piece whose object was not copied claims nothing"
            );
        }
    }
}
