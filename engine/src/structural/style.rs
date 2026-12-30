//! Drawing styles for structural objects and their drawing-only pieces.

use std::collections::BTreeMap;
use std::sync::OnceLock;

use codec::objects::{ObjectType, XRecordEntry, XRecordValue};
use codec::types::{Color, Handle, LineWeight};
use codec::{CadDocument, EntityType};
use serde::{Deserialize, Serialize};

use super::{BeamKind, ColumnState, PieceKind, SlabType, StructKind, StructRecord};
use crate::scene::Scene;

const SETTINGS_RECORD: &str = "TYREX_STRUCTURAL_STYLE";

/// The group code of the record's floor height, which no style write touches.
const FLOOR_HEIGHT_CODE: i32 = 40;

/// The last schedule floor height, in metres, kept beside the drawing's styles.
pub fn floor_height(doc: &CadDocument) -> Option<f64> {
    let record = doc.xrecord(settings_owner(doc)?, SETTINGS_RECORD)?;
    record
        .entries
        .iter()
        .find(|entry| entry.code == 40)?
        .value
        .as_double()
}

pub(crate) fn set_floor_height(scene: &mut Scene, height: f64) -> Result<(), String> {
    let owner =
        settings_owner(&scene.document).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    scene.document.ensure_xrecord(owner, SETTINGS_RECORD);
    let record = scene
        .document
        .xrecord_mut(owner, SETTINGS_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries.retain(|entry| entry.code != 40);
    record
        .entries
        .push(XRecordEntry::new(40, XRecordValue::Double(height)));
    Ok(())
}

/// The style entries of the drawing's record as stored, in order: the group code (1 a layer
/// look, 2 a hatch look) and its JSON text. The floor height (code 40) is not among them. This
/// is what an AutoCAD session compares before and after a step to know the styles changed.
pub fn stored_entries(doc: &CadDocument) -> Vec<(i16, String)> {
    settings_owner(doc)
        .and_then(|owner| doc.xrecord(owner, SETTINGS_RECORD))
        .into_iter()
        .flat_map(|record| &record.entries)
        .filter(|entry| matches!(entry.code, 1 | 2))
        .filter_map(|entry| Some((entry.code as i16, entry.value.as_string()?.to_owned())))
        .collect()
}

/// The style record as the AutoCAD session's commit carries it, so the plugin can write it into
/// the drawing: `{"name":..,"keep":[40],"entries":[{"code":1,"s":".."},..]}`. `keep` leaves the
/// floor height to the plugin, which writes it itself and holds the live value.
pub fn stored_entries_json(entries: &[(i16, String)]) -> serde_json::Value {
    let entries: Vec<_> = entries
        .iter()
        .map(|(code, text)| serde_json::json!({"code":code,"s":text}))
        .collect();
    serde_json::json!({"name":SETTINGS_RECORD,"keep":[FLOOR_HEIGHT_CODE],"entries":entries})
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Element {
    Column,
    ColumnHatch,
    DroppedBeam,
    HiddenBeam,
    /// A rib under a wall: layers `STR RIP ...`.
    RibUnderWall,
    /// An inverted beam: layers `STR IB ...`.
    InvertedBeam,
    Wall,
    WallOutline,
    SlabOutline,
    SolidBand,
    Ribs,
    SlabMark,
    /// The level mark of a slab: layer `STR SLAB LEVEL`.
    SlabLevel,
    /// The hatch of a sunk slab: layer `STR SLAB SUNK`.
    SlabSunk,
    Opening,
}

impl Element {
    pub const ALL: [Self; 15] = [
        Self::Column,
        Self::ColumnHatch,
        Self::DroppedBeam,
        Self::HiddenBeam,
        Self::RibUnderWall,
        Self::InvertedBeam,
        Self::Wall,
        Self::WallOutline,
        Self::SlabOutline,
        Self::SolidBand,
        Self::Ribs,
        Self::SlabMark,
        Self::SlabLevel,
        Self::SlabSunk,
        Self::Opening,
    ];

    /// The style element of an object; `None` for a footing, whose layers have a fixed look.
    pub fn of(kind: &StructKind) -> Option<Self> {
        Some(match kind {
            StructKind::Column { .. } | StructKind::ColumnGroup => Self::Column,
            // A strap beam of the foundation is drawn as a dropped beam is.
            StructKind::Beam {
                kind: BeamKind::Dropped | BeamKind::Strap,
                ..
            } => Self::DroppedBeam,
            StructKind::Beam {
                kind: BeamKind::Hidden,
                ..
            } => Self::HiddenBeam,
            StructKind::Beam {
                kind: BeamKind::RibUnderWall,
                ..
            } => Self::RibUnderWall,
            StructKind::Beam {
                kind: BeamKind::Inverted,
                ..
            } => Self::InvertedBeam,
            StructKind::Wall { .. } => Self::Wall,
            StructKind::Slab { .. } => Self::SlabOutline,
            StructKind::Opening => Self::Opening,
            StructKind::Footing { .. } => return None,
        })
    }

    fn fixed_layers(self) -> &'static [&'static str] {
        match self {
            Self::Column => &["STR COL"],
            Self::ColumnHatch => &["STR COL HATCH"],
            Self::WallOutline => &["STR WALL OUTLINE"],
            Self::SlabOutline => &["STR X-DIR", "STR Y-DIR", "STR XY-DIR"],
            Self::SolidBand => &["STR SOLID BAND"],
            Self::Ribs => &["STR RIBS"],
            Self::SlabMark => &["STR SLAB-MARK"],
            Self::SlabLevel => &["STR SLAB LEVEL"],
            Self::SlabSunk => &["STR SLAB SUNK"],
            Self::Opening => &["STR OPENING"],
            Self::DroppedBeam
            | Self::HiddenBeam
            | Self::RibUnderWall
            | Self::InvertedBeam
            | Self::Wall => &[],
        }
    }

    pub(crate) fn for_layer(name: &str, slab: bool) -> Option<Self> {
        if slab {
            return Some(Self::SlabOutline);
        }
        Self::ALL
            .into_iter()
            .find(|element| {
                element
                    .fixed_layers()
                    .iter()
                    .any(|fixed| fixed.eq_ignore_ascii_case(name))
            })
            .or_else(|| {
                // The longer prefixes first, so `STR RIP` and `STR IB` are never read as
                // `STR B`.
                if name.starts_with("STR RIP ") {
                    Some(Self::RibUnderWall)
                } else if name.starts_with("STR IB ") {
                    Some(Self::InvertedBeam)
                } else if name.starts_with("STR HB ") {
                    Some(Self::HiddenBeam)
                } else if name.starts_with("STR B ") {
                    Some(Self::DroppedBeam)
                } else if name.starts_with("STR WALL ")
                    && !name.eq_ignore_ascii_case(super::piece_layer(super::PieceKind::WallMark))
                {
                    // The wall's label layer starts like a wall layer but is not one: like the
                    // column and beam label layers it has no look of its own.
                    Some(Self::Wall)
                } else {
                    None
                }
            })
    }

    /// Variable layer names come only from actual object records, never a glob.
    pub fn governed_layers(self, doc: &CadDocument) -> Vec<String> {
        Self::governed_layer_map(doc).remove(&self).unwrap_or_default()
    }

    pub(crate) fn governed_layer_map(doc: &CadDocument) -> BTreeMap<Self, Vec<String>> {
        Self::governed_layer_map_in(doc, crate::structural::drawing_entities(doc))
    }

    fn governed_layer_map_in<'a>(
        doc: &CadDocument,
        entities: impl Iterator<Item = &'a EntityType>,
    ) -> BTreeMap<Self, Vec<String>> {
        let mut layers: BTreeMap<_, Vec<_>> = Self::ALL
            .into_iter()
            .map(|element| {
                (element, element.fixed_layers().iter().map(|name| (*name).to_owned()).collect())
            })
            .collect();
        for entity in entities {
            if let Ok(Some(StructRecord::Object(kind))) =
                StructRecord::from_xdata(&entity.common().extended_data)
            {
                let record = StructRecord::Object(kind);
                if let StructRecord::Object(kind) = &record {
                    if let Some(names) = Self::of(kind).and_then(|element| layers.get_mut(&element)) {
                        names.push(record.layer());
                    }
                }
            }
        }
        for names in layers.values_mut() {
            names.retain(|name| doc.layers.contains(name));
            names.sort_by_key(|name| codec::tables::normalize_name(name));
            names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
        }
        layers
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum HatchKind {
    ColumnContinuous,
    ColumnStopped,
    ColumnPlanted,
    /// Stored by its first name, so a style record written before the rename still reads.
    #[serde(rename = "ColumnWrapped")]
    ColumnRotated,
    RibsX,
    RibsY,
    RibsXY,
    /// The hatch of a sunk slab (a solid or flat slab with a level).
    SlabSunk,
}

impl HatchKind {
    pub const ALL: [Self; 8] = [
        Self::ColumnContinuous,
        Self::ColumnStopped,
        Self::ColumnPlanted,
        Self::ColumnRotated,
        Self::RibsX,
        Self::RibsY,
        Self::RibsXY,
        Self::SlabSunk,
    ];

    /// The hatch kinds of the column element, of the rib element and of the sunk slab.
    pub const COLUMN: [Self; 4] = [
        Self::ColumnContinuous,
        Self::ColumnStopped,
        Self::ColumnPlanted,
        Self::ColumnRotated,
    ];
    pub const RIBS: [Self; 3] = [Self::RibsX, Self::RibsY, Self::RibsXY];
    pub const SUNK: [Self; 1] = [Self::SlabSunk];

    pub fn state(state: ColumnState) -> Self {
        match state {
            ColumnState::Continuous => Self::ColumnContinuous,
            ColumnState::Stopped => Self::ColumnStopped,
            ColumnState::Planted => Self::ColumnPlanted,
            ColumnState::Rotated => Self::ColumnRotated,
        }
    }

    pub fn of(kind: &StructKind) -> Option<Self> {
        match kind {
            StructKind::Column { state, .. } | StructKind::Wall { state, .. } => {
                Some(Self::state(*state))
            }
            StructKind::Slab {
                slab_type: SlabType::HollowX,
                ..
            } => Some(Self::RibsX),
            StructKind::Slab {
                slab_type: SlabType::HollowY,
                ..
            } => Some(Self::RibsY),
            StructKind::Slab {
                slab_type: SlabType::HollowXY,
                ..
            } => Some(Self::RibsXY),
            // A solid or flat slab draws no hatch of its own, until it is given a level:
            // then it is hatched as a sunk slab. The level mark's quadrants are no hatch
            // of this kind (`StructStyle::apply_kinded`).
            StructKind::Slab {
                slab_type: SlabType::Solid | SlabType::Flat,
                level: Some(_),
                ..
            } => Some(Self::SlabSunk),
            _ => None,
        }
    }

    pub fn angle_deg(self) -> f64 {
        match self {
            Self::RibsX => 315.0,
            Self::RibsY => 45.0,
            _ => 0.0,
        }
    }
}

impl std::fmt::Display for Element {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Column => "Column",
            Self::ColumnHatch => "Column hatch",
            Self::DroppedBeam => "Beam",
            Self::HiddenBeam => "Hidden beam",
            Self::RibUnderWall => "Rib under wall",
            Self::InvertedBeam => "Inverted beam",
            Self::Wall => "Wall",
            Self::WallOutline => "Wall outline",
            Self::SlabOutline => "Slab outline",
            Self::SolidBand => "Solid band",
            Self::Ribs => "Ribs",
            Self::SlabMark => "Slab mark",
            Self::SlabLevel => "Slab level",
            Self::SlabSunk => "Sunk slab",
            Self::Opening => "Opening",
        })
    }
}

impl std::fmt::Display for HatchKind {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ColumnContinuous => "Continuous",
            Self::ColumnStopped => "Stopped",
            Self::ColumnPlanted => "Planted",
            Self::ColumnRotated => "Rotated",
            Self::RibsX => "X",
            Self::RibsY => "Y",
            Self::RibsXY => "XY",
            Self::SlabSunk => "Sunk slab",
        })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LayerStyle {
    pub color: Color,
    pub linetype: String,
    pub lineweight: LineWeight,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct HatchStyle {
    pub pattern: String,
    pub scale: Option<f64>,
    /// The pattern angle in degrees, when the drawing's own differs from the state's
    /// ([`HatchKind::angle_deg`]). Absent from the record when unset, so a drawing that
    /// never set one writes the records it always did and an older build reads the rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub angle: Option<f64>,
}

/// The layout of a saved user style. 1: the slab mark element governs
/// `STR SLAB-MARK` (the SLAB-MARK block marks, S1-I3) instead of `SLAB-MARK`.
pub const STYLE_VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StructStyle {
    pub elements: BTreeMap<Element, LayerStyle>,
    pub hatches: BTreeMap<HatchKind, HatchStyle>,
}

impl StructStyle {
    /// A user style saved for an older layout, brought to this one: before
    /// version 1 the slab mark look was the old text mark's (red on
    /// `SLAB-MARK`), so the new mark starts from the built-in look (green, as
    /// in Ibrahim's plans). Everything else is kept as the user saved it.
    pub fn upgraded(mut style: Self, version: u32) -> Self {
        if version < 1 {
            if let Some(look) = Self::default().elements.remove(&Element::SlabMark) {
                style.elements.insert(Element::SlabMark, look);
            }
        }
        style
    }
}

impl Default for StructStyle {
    fn default() -> Self {
        let elements = Element::ALL
            .into_iter()
            .map(|element| {
                let color = match element {
                    Element::Column => 30,
                    Element::ColumnHatch | Element::Ribs | Element::SlabSunk => 8,
                    Element::DroppedBeam => 3,
                    Element::HiddenBeam => 6,
                    // Azure: the blue (5) it had is almost invisible on AutoCAD's dark model
                    // background; 150 reads on that and on white, 3.8:1 on each.
                    Element::RibUnderWall => 150,
                    Element::InvertedBeam => 40,
                    Element::Wall => 25,
                    Element::WallOutline | Element::SolidBand => 4,
                    Element::SlabOutline => 253,
                    // The level mark looks like the thickness mark (Ibrahim's green).
                    Element::SlabMark | Element::SlabLevel => 3,
                    Element::Opening => 1,
                };
                (
                    element,
                    LayerStyle {
                        color: Color::Index(color),
                        linetype: if element == Element::SolidBand {
                            "DASHED2"
                        } else {
                            "Continuous"
                        }
                        .to_owned(),
                        lineweight: if element == Element::Ribs {
                            LineWeight::W0_13
                        } else {
                            LineWeight::Default
                        },
                    },
                )
            })
            .collect();
        let hatches = HatchKind::ALL
            .into_iter()
            .map(|kind| {
                let (pattern, scale) = match kind {
                    HatchKind::ColumnContinuous => ("ANSI31", Some(1.0)),
                    HatchKind::ColumnStopped => ("ANSI37", Some(1.0)),
                    HatchKind::ColumnPlanted => ("SOLID", None),
                    HatchKind::ColumnRotated | HatchKind::RibsXY => ("SQUARE", Some(1.5)),
                    HatchKind::RibsX | HatchKind::RibsY => ("ANSI32", Some(1.5)),
                    HatchKind::SlabSunk => ("ANSI37", Some(1.5)),
                };
                (
                    kind,
                    HatchStyle {
                        pattern: pattern.to_owned(),
                        scale,
                        angle: None,
                    },
                )
            })
            .collect();
        Self { elements, hatches }
    }
}

impl StructStyle {
    pub fn builtin() -> &'static Self {
        static STYLE: OnceLock<StructStyle> = OnceLock::new();
        STYLE.get_or_init(Self::default)
    }

    pub fn layer(&self, element: Element) -> &LayerStyle {
        self.elements
            .get(&element)
            .unwrap_or_else(|| &Self::builtin().elements[&element])
    }

    pub fn hatch(&self, kind: HatchKind) -> &HatchStyle {
        self.hatches
            .get(&kind)
            .unwrap_or_else(|| &Self::builtin().hatches[&kind])
    }

    /// The pattern angle of `kind` in degrees: the drawing's own when it set one, else the
    /// state's ([`HatchKind::angle_deg`]).
    pub fn hatch_angle(&self, kind: HatchKind) -> f64 {
        self.hatch(kind).angle.unwrap_or_else(|| kind.angle_deg())
    }

    pub fn read(doc: &CadDocument, defaults: &Self) -> Result<Self, String> {
        Ok(Self::read_entries(doc, defaults).0)
    }

    fn read_entries(doc: &CadDocument, defaults: &Self) -> (Self, Vec<String>) {
        let mut style = defaults.clone();
        let mut damaged = Vec::new();
        let Some(record) =
            settings_owner(doc).and_then(|owner| doc.xrecord(owner, SETTINGS_RECORD))
        else {
            return (style, damaged);
        };
        for entry in &record.entries {
            if !matches!(entry.code, 1 | 2) {
                continue;
            }
            let Some(value) = entry.value.as_string() else {
                damaged.push(format!("{:?}", entry.value));
                continue;
            };
            let readable = match entry.code {
                1 => serde_json::from_str::<(Element, LayerStyle)>(value).map(|(element, look)| {
                    style.elements.insert(element, look);
                }),
                _ => serde_json::from_str::<(HatchKind, HatchStyle)>(value).map(|(kind, look)| {
                    style.hatches.insert(kind, look);
                }),
            };
            if readable.is_err() {
                let name = serde_json::from_str::<serde_json::Value>(value)
                    .ok()
                    .and_then(|value| value.get(0)?.as_str().map(str::to_owned));
                if let Some(name) = &name {
                    let key = serde_json::Value::String(name.clone());
                    if entry.code == 1 {
                        if let Ok(element) = serde_json::from_value::<Element>(key) {
                            style.elements.insert(element, defaults.layer(element).clone());
                        }
                    } else if let Ok(kind) = serde_json::from_value::<HatchKind>(key) {
                        style.hatches.insert(kind, defaults.hatch(kind).clone());
                    }
                }
                damaged.push(name.unwrap_or_else(|| value.to_owned()));
            }
        }
        damaged.dedup();
        (style, damaged)
    }

    pub(crate) fn write(&self, scene: &mut Scene) -> Result<(), String> {
        let owner = settings_owner(&scene.document)
            .ok_or_else(|| "No drawing settings owner.".to_owned())?;
        let mut entries: Vec<_> = scene
            .document
            .xrecord(owner, SETTINGS_RECORD)
            .into_iter()
            .flat_map(|record| &record.entries)
            .filter(|entry| entry.code == 40)
            .cloned()
            .collect();
        for element in Element::ALL {
            if self.layer(element) == scene.structural_style_default.layer(element) {
                continue;
            }
            entries.push(XRecordEntry::new(
                1,
                XRecordValue::String(
                    serde_json::to_string(&(element, self.layer(element)))
                        .map_err(|error| error.to_string())?,
                ),
            ));
        }
        for kind in HatchKind::ALL {
            if self.hatch(kind) == scene.structural_style_default.hatch(kind) {
                continue;
            }
            entries.push(XRecordEntry::new(
                2,
                XRecordValue::String(
                    serde_json::to_string(&(kind, self.hatch(kind)))
                        .map_err(|error| error.to_string())?,
                ),
            ));
        }
        scene.document.ensure_xrecord(owner, SETTINGS_RECORD);
        let record = scene
            .document
            .xrecord_mut(owner, SETTINGS_RECORD)
            .ok_or_else(|| super::StructError::Malformed.to_string())?;
        record.entries = entries;
        if scene.structural_style_cache.is_some() {
            scene.structural_style_cache = Some(self.clone());
        }
        Ok(())
    }

    /// [`Self::apply_pieces`] for the pieces of a slab, which are known by kind: the level
    /// mark's two SOLID quadrants are a hatch too, and must stay solid, so only the hatches
    /// that take their pattern from a [`HatchKind`] (the ribs and the sunk slab) are styled. The
    /// pick area is a solid fill too, and stays one.
    pub(crate) fn apply_kinded<'a>(
        &self,
        kind: &StructKind,
        pieces: impl Iterator<Item = (PieceKind, &'a mut EntityType)>,
        metre: f64,
    ) -> Result<(), String> {
        self.apply_pieces(
            kind,
            pieces
                .filter(|(part, _)| !matches!(part, PieceKind::SlabLevelMark | PieceKind::SlabArea))
                .map(|(_, piece)| piece),
            metre,
        )
    }

    pub(crate) fn apply_pieces<'a>(
        &self,
        kind: &StructKind,
        pieces: impl Iterator<Item = &'a mut EntityType>,
        metre: f64,
    ) -> Result<(), String> {
        let Some(kind) = HatchKind::of(kind) else {
            return Ok(());
        };
        for piece in pieces {
            if let EntityType::Hatch(hatch) = piece {
                super::hatch::apply_style(hatch, self.hatch(kind), self.hatch_angle(kind), metre)?;
            }
        }
        Ok(())
    }

    pub(crate) fn apply_commit(
        &self,
        commit: &mut super::StructuralCommit,
        insunits: i16,
    ) -> Result<(), String> {
        let Some(StructRecord::Object(kind)) =
            StructRecord::from_xdata(&commit.object.common().extended_data)
                .map_err(|error| error.to_string())?
        else {
            return Ok(());
        };
        if HatchKind::of(&kind).is_some() {
            let metre = super::units::metre_for(insunits).map_err(|error| error.to_string())?;
            self.apply_kinded(
                &kind,
                commit.pieces.iter_mut().map(|(part, piece)| (*part, piece)),
                metre,
            )?;
        }
        Ok(())
    }
}

pub(super) fn settings_owner(doc: &CadDocument) -> Option<Handle> {
    doc.objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::Layout(layout) if layout.name.eq_ignore_ascii_case("Model") => {
                Some(*handle)
            }
            _ => None,
        })
}

impl Scene {
    pub(crate) fn structural_governed_layers(&self) -> BTreeMap<Element, Vec<String>> {
        Element::governed_layer_map_in(&self.document, self.structural_entities())
    }

    pub fn structural_style(&self) -> Result<StructStyle, String> {
        if let Some(style) = &self.structural_style_cache {
            return Ok(style.clone());
        }
        let (style, damaged) = StructStyle::read_entries(&self.document, &self.structural_style_default);
        if !damaged.is_empty() && !self.structural_style_damage_reported.replace(true) {
            *self.structural_style_notice.borrow_mut() = Some(format!(
                "The structural styles stored in this drawing are partly damaged; the default is used for: {}.",
                damaged.join(", ")
            ));
        }
        Ok(style)
    }

    pub(crate) fn begin_structural_style_pass(&mut self) -> Result<bool, String> {
        if self.structural_style_cache.is_some() {
            return Ok(false);
        }
        self.structural_style_cache = Some(self.structural_style()?);
        Ok(true)
    }

    pub(crate) fn end_structural_style_pass(&mut self, started: bool) {
        if started {
            self.structural_style_cache = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_wall_label_layer_has_no_wall_look() {
        // "STR WALL LABEL" starts like a wall layer ("STR WALL 25") but, like the column and
        // beam label layers, it is none of the elements: it takes no wall colour or linetype.
        for name in ["STR WALL LABEL", "str wall label", "Str Wall Label"] {
            assert_eq!(Element::for_layer(name, false), None, "{name}");
        }
        assert_eq!(Element::for_layer("STR COL LABEL", false), None);
        assert_eq!(Element::for_layer("STR BEAM LABEL", false), None);
        // The wall layers themselves are as before.
        assert_eq!(
            Element::for_layer("STR WALL 25", false),
            Some(Element::Wall)
        );
        assert_eq!(
            Element::for_layer("STR WALL 22.5", false),
            Some(Element::Wall)
        );
        assert_eq!(
            Element::for_layer("STR WALL OUTLINE", false),
            Some(Element::WallOutline)
        );
        assert_eq!(
            Element::for_layer("str wall outline", false),
            Some(Element::WallOutline)
        );
    }

    #[test]
    fn the_two_new_beam_layers_resolve_to_their_own_elements() {
        assert_eq!(
            Element::for_layer("STR RIP 35x40", false),
            Some(Element::RibUnderWall)
        );
        assert_eq!(
            Element::for_layer("STR IB 25x80", false),
            Some(Element::InvertedBeam)
        );
        assert_eq!(
            Element::for_layer("STR B 30x70", false),
            Some(Element::DroppedBeam)
        );
        assert_eq!(
            Element::for_layer("STR HB 80x50", false),
            Some(Element::HiddenBeam)
        );
        let beam = |kind| StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind,
            upper_cm: if kind == BeamKind::Inverted { 40.0 } else { 0.0 },
            rebar: None,
        };
        assert_eq!(Element::of(&beam(BeamKind::RibUnderWall)), Some(Element::RibUnderWall));
        assert_eq!(Element::of(&beam(BeamKind::Inverted)), Some(Element::InvertedBeam));
        assert_eq!(Element::RibUnderWall.to_string(), "Rib under wall");
        assert_eq!(Element::InvertedBeam.to_string(), "Inverted beam");
    }

    #[test]
    fn every_element_has_its_own_default_colour_and_a_continuous_beam_linetype() {
        let style = StructStyle::default();
        for element in [Element::RibUnderWall, Element::InvertedBeam] {
            assert_eq!(style.layer(element).linetype, "Continuous", "{element}");
        }
        // Each beam element is told apart by its colour.
        let beams = [
            Element::DroppedBeam,
            Element::HiddenBeam,
            Element::RibUnderWall,
            Element::InvertedBeam,
        ];
        for (index, first) in beams.iter().enumerate() {
            for second in &beams[index + 1..] {
                assert_ne!(style.layer(*first).color, style.layer(*second).color);
            }
        }
    }

    /// WCAG relative luminance of an sRGB colour.
    fn luminance((r, g, b): (u8, u8, u8)) -> f64 {
        let linear = |value: u8| {
            let value = f64::from(value) / 255.0;
            if value <= 0.03928 {
                value / 12.92
            } else {
                ((value + 0.055) / 1.055).powf(2.4)
            }
        };
        0.2126 * linear(r) + 0.7152 * linear(g) + 0.0722 * linear(b)
    }

    fn contrast(first: (u8, u8, u8), second: (u8, u8, u8)) -> f64 {
        let (a, b) = (luminance(first), luminance(second));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    #[test]
    fn the_rib_under_wall_colour_is_its_own_and_reads_on_the_dark_model_background_and_on_white() {
        let style = StructStyle::default();
        let rib = style.layer(Element::RibUnderWall).color;
        assert_eq!(rib, Color::Index(150));
        // No other structural layer has it.
        for element in Element::ALL {
            if element != Element::RibUnderWall {
                assert_ne!(style.layer(element).color, rib, "{element}");
            }
        }
        // AutoCAD's dark model background, RGB 33, 40, 48, and white.
        let rgb = rib.rgb().expect("an index colour has an RGB");
        assert!(contrast(rgb, (33, 40, 48)) >= 3.0, "{rgb:?} on the dark background");
        assert!(contrast(rgb, (255, 255, 255)) >= 3.0, "{rgb:?} on white");
    }

    #[test]
    fn the_style_writer_keeps_the_schedule_height_and_it_round_trips() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        let mut style = StructStyle::default();
        style.elements.get_mut(&Element::Column).unwrap().color = Color::Index(3);
        style.write(scene).unwrap();
        let owner = settings_owner(&scene.document).unwrap();
        let before = scene
            .document
            .xrecord(owner, SETTINGS_RECORD)
            .unwrap()
            .entries
            .clone();
        set_floor_height(scene, 3.20).unwrap();
        set_floor_height(scene, 4.0).unwrap();
        let record = scene.document.xrecord(owner, SETTINGS_RECORD).unwrap();
        assert_eq!(
            record
                .entries
                .iter()
                .filter(|entry| entry.code == 40)
                .count(),
            1
        );
        assert_eq!(
            record
                .entries
                .iter()
                .filter(|entry| entry.code != 40)
                .cloned()
                .collect::<Vec<_>>(),
            before
        );
        assert_eq!(floor_height(&scene.document), Some(4.0));
        style.write(scene).unwrap();
        assert_eq!(floor_height(&scene.document), Some(4.0));
        let bytes = codec::DxfWriter::new(&scene.document)
            .write_to_vec()
            .unwrap();
        let loaded = crate::io::load_bytes("schedule.dxf", bytes).unwrap();
        assert_eq!(floor_height(&loaded), Some(4.0));
        assert_eq!(
            StructStyle::read(&loaded, StructStyle::builtin()).unwrap(),
            style
        );
    }

    fn stored_text(scene: &Scene, code: i32, name: &str) -> String {
        let owner = settings_owner(&scene.document).unwrap();
        scene
            .document
            .xrecord(owner, SETTINGS_RECORD)
            .unwrap()
            .entries
            .iter()
            .filter(|entry| entry.code == code)
            .filter_map(|entry| entry.value.as_string())
            .find(|text| text.contains(name))
            .unwrap()
            .to_owned()
    }

    #[test]
    fn the_hatch_angle_falls_back_to_the_states_own_and_a_set_one_wins() {
        let mut style = StructStyle::default();
        for (kind, angle) in [
            (HatchKind::ColumnContinuous, 0.0),
            (HatchKind::ColumnStopped, 0.0),
            (HatchKind::ColumnPlanted, 0.0),
            (HatchKind::ColumnRotated, 0.0),
            (HatchKind::RibsX, 315.0),
            (HatchKind::RibsY, 45.0),
            (HatchKind::RibsXY, 0.0),
        ] {
            assert_eq!(style.hatch(kind).angle, None, "{kind}");
            assert_eq!(style.hatch_angle(kind), angle, "{kind}");
        }
        style.hatches.get_mut(&HatchKind::RibsX).unwrap().angle = Some(30.0);
        assert_eq!(style.hatch_angle(HatchKind::RibsX), 30.0);
        assert_eq!(style.hatch_angle(HatchKind::RibsY), 45.0);
    }

    #[test]
    fn an_angle_round_trips_through_the_record_and_turns_the_hatch() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        let mut style = StructStyle::default();
        style.hatches.get_mut(&HatchKind::ColumnStopped).unwrap().angle = Some(45.0);
        style.write(scene).unwrap();
        assert!(stored_text(scene, 2, "ColumnStopped").contains(r#""angle":45.0"#));
        let bytes = codec::DxfWriter::new(&scene.document)
            .write_to_vec()
            .unwrap();
        let loaded = crate::io::load_bytes("angle.dxf", bytes).unwrap();
        let read = StructStyle::read(&loaded, StructStyle::builtin()).unwrap();
        assert_eq!(read, style);
        assert_eq!(read.hatch_angle(HatchKind::ColumnStopped), 45.0);
        assert_eq!(read.hatch_angle(HatchKind::ColumnContinuous), 0.0);
        // The angle reaches the hatch the style makes.
        let mut hatch = codec::entities::Hatch::new();
        super::super::hatch::apply_style(
            &mut hatch,
            read.hatch(HatchKind::ColumnStopped),
            read.hatch_angle(HatchKind::ColumnStopped),
            1.0,
        )
        .unwrap();
        assert!((hatch.pattern_angle - 45.0_f64.to_radians()).abs() < 1e-12);
    }

    #[test]
    fn a_record_written_before_the_angle_existed_still_loads_with_no_angle() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        let owner = settings_owner(&scene.document).unwrap();
        scene.document.ensure_xrecord(owner, SETTINGS_RECORD);
        scene
            .document
            .xrecord_mut(owner, SETTINGS_RECORD)
            .unwrap()
            .entries
            .push(XRecordEntry::new(
                2,
                XRecordValue::String(
                    r#"["RibsX",{"pattern":"ANSI33","scale":2.0}]"#.to_owned(),
                ),
            ));
        let read = StructStyle::read(&scene.document, StructStyle::builtin()).unwrap();
        assert_eq!(read.hatch(HatchKind::RibsX).pattern, "ANSI33");
        assert_eq!(read.hatch(HatchKind::RibsX).scale, Some(2.0));
        assert_eq!(read.hatch(HatchKind::RibsX).angle, None);
        assert_eq!(read.hatch_angle(HatchKind::RibsX), 315.0);
    }

    #[test]
    fn a_record_with_an_angle_loads_into_the_shape_older_builds_read() {
        // What an older build reads the new record into: it has no angle and no
        // `deny_unknown_fields`, so the new key is ignored and the rest is read.
        #[derive(Deserialize)]
        struct OlderHatchStyle {
            pattern: String,
            scale: Option<f64>,
        }
        let mut style = StructStyle::default();
        let look = style.hatches.get_mut(&HatchKind::RibsY).unwrap();
        look.angle = Some(60.0);
        let text = serde_json::to_string(&(HatchKind::RibsY, style.hatch(HatchKind::RibsY))).unwrap();
        assert!(text.contains(r#""angle":60.0"#), "{text}");
        let (kind, older): (HatchKind, OlderHatchStyle) = serde_json::from_str(&text).unwrap();
        assert_eq!(kind, HatchKind::RibsY);
        assert_eq!(older.pattern, "ANSI32");
        assert_eq!(older.scale, Some(1.5));
    }

    #[test]
    fn a_style_with_no_angle_writes_the_bytes_it_always_did() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        let mut style = StructStyle::default();
        let look = style.hatches.get_mut(&HatchKind::ColumnContinuous).unwrap();
        look.pattern = "ANSI33".to_owned();
        style.write(scene).unwrap();
        // The record of a build with no angle: pattern and scale, nothing else.
        assert_eq!(
            stored_text(scene, 2, "ColumnContinuous"),
            r#"["ColumnContinuous",{"pattern":"ANSI33","scale":1.0}]"#
        );
    }

    #[test]
    fn the_stored_entries_are_the_style_strings_without_the_floor_height() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        let scene = app.active_scene_for_test();
        assert!(stored_entries(&scene.document).is_empty());
        let mut style = StructStyle::default();
        style.elements.get_mut(&Element::Column).unwrap().color = Color::Index(3);
        style.hatches.get_mut(&HatchKind::ColumnStopped).unwrap().angle = Some(45.0);
        style.write(scene).unwrap();
        set_floor_height(scene, 3.2).unwrap();
        let entries = stored_entries(&scene.document);
        assert_eq!(entries.len(), 2, "{entries:?}");
        assert_eq!(entries[0].0, 1);
        assert!(entries[0].1.contains("Column"), "{entries:?}");
        assert_eq!(entries[1].0, 2);
        assert!(entries[1].1.contains("ColumnStopped"), "{entries:?}");
        let json = stored_entries_json(&entries);
        assert_eq!(json["name"], "TYREX_STRUCTURAL_STYLE");
        assert_eq!(json["keep"], serde_json::json!([40]));
        assert_eq!(
            json["entries"],
            serde_json::json!([
                {"code":1,"s":entries[0].1},
                {"code":2,"s":entries[1].1},
            ])
        );
    }
}
