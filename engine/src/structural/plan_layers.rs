//! The layer roles of a foreign plan: which layers of an engineer's drawing hold its columns,
//! beams, hidden beams, walls and grid axes, which hold the bubbles that name the axes, and which
//! hold the marks of each element: the columns' marks, the dropped beams' marks, the hidden beams'
//! marks and the walls' marks, each a role of its own, so a mark is never read as another
//! element's. The engineer names them once per drawing; every plan drawn in it is read by them.
//!
//! Drafting data, not design: no ACI 318-25 clause applies.
//!
//! The roles are stored in the drawing as the XRecord `TYREX_PLAN_LAYERS` in the Model layout's
//! extension dictionary, beside `TYREX_FLOORS` (a sibling record, because each writer keeps only
//! its own codes). The record holds
//!
//! - code 70, Int16: the format version, [`PLAN_LAYERS_VERSION`];
//! - code 1, String, one per layer of a role: JSON `{"role":"axes","layer":"A-Gridlines"}`; the
//!   roles in the order of [`Role::ALL`], the layers of a role in the order the engineer gave
//!   them. One short string per layer keeps every string far from a DXF string limit, whatever
//!   the names. A record written before the marks had a role per element names one `labels`
//!   role: its layers are read as the marks layers of every element, as they were then; it is
//!   never written again.
//!
//! Axes keep a layer of their own; Columns, Beams, Hidden beams and Walls may share layers; the
//! text roles may share a layer with any role. Every line of an axes layer is read as an axis, so
//! no other geometry may sit there; on a layer the other geometry roles share, an element is told
//! apart by its shape and its label, and a text from a line by what it is. A build that does not
//! know a code or a role refuses the record rather than guess.

use codec::objects::{XRecordEntry, XRecordValue};
use codec::CadDocument;
use serde::{Deserialize, Serialize};

use super::style::settings_owner;

/// The name of the plan layers XRecord.
pub const PLAN_LAYERS_RECORD: &str = "TYREX_PLAN_LAYERS";
/// The record format this build writes and reads.
pub const PLAN_LAYERS_VERSION: i16 = 1;
/// The longest layer name, in characters: AutoCAD's own limit on a layer name.
pub const MAX_LAYER_CHARS: usize = 255;

/// What the elements on a layer are.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Role {
    Columns,
    Beams,
    HiddenBeams,
    Walls,
    Axes,
    /// The bubbles that name the grid axes; the axes layers are searched for bubbles too.
    Bubbles,
    /// The texts that name and size the columns.
    ColumnMarks,
    /// The texts that name and size the dropped beams.
    BeamMarks,
    /// The texts that name and size the hidden beams.
    HiddenBeamMarks,
    /// The texts that name and size the walls.
    WallMarks,
    /// The reinforced footings of the foundations plan: closed outlines, read as the columns are.
    Footings,
    /// The plain concrete under the footings of the foundations plan: the outline around each footing.
    PlainFootings,
    /// The marks written on the foundations plan: the footings' marks, and the tie beams' marks with the
    /// beam-marks layers.
    FootingMarks,
    /// The slabs a plan draws: closed outlines (a closed outline inside a slab is an opening).
    Slabs,
    /// The texts inside a slab that name it and give its thickness.
    SlabMarks,
    /// The table of the walls' reinforcement (the vertical and horizontal bars of each wall mark): text and rulings, read by
    /// the wall schedule reader (`table_read::read_wall_schedule`), never as a wall, a mark or a footing.
    WallSchedule,
    /// The closed outlines of openings in a flat slab (a shaft, a stair): the slab's bars stop at their edges.
    SlabOpenings,
    /// The closed outlines of drop panels: each is a part of its slab with a mesh of its own.
    DropPanels,
    /// The texts of a drop panel: its name, its thickness and its mesh (`DP1 t=350 B T16@150`).
    DropPanelMarks,
    /// The additional bars of a flat slab, bottom in X: each a polyline in its true shape (a straight run, an L or a U).
    SlabRftBx,
    /// The additional bars of a flat slab, top in X.
    SlabRftTx,
    /// The additional bars of a flat slab, bottom in Y.
    SlabRftBy,
    /// The additional bars of a flat slab, top in Y.
    SlabRftTy,
    /// The distribution lines: a line across a group of bars, its length the span the bars are spread over.
    SlabRftDist,
    /// The texts of the flat slab bars (`8T16@150`, `T16@150 L=4500`) and the mesh texts of a slab (`B T12@150`, `6Ø16/m T`).
    SlabRftText,
}

/// The role a record written before the marks had a role per element names its label layers by.
const LEGACY_LABELS: &str = "labels";

/// Which elements a text may name, by the marks roles of the layer it is written on; and which
/// marks may name a strip, by the roles of the layer it is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Names {
    pub columns: bool,
    pub beams: bool,
    pub hidden_beams: bool,
    pub walls: bool,
    /// A footing's mark (the foundations plan's marks layers).
    pub footings: bool,
}

impl Names {
    /// Whether the two share an element: a mark names a strip only then.
    pub fn meets(self, other: Names) -> bool {
        (self.columns && other.columns)
            || (self.beams && other.beams)
            || (self.hidden_beams && other.hidden_beams)
            || (self.walls && other.walls)
    }

    /// Whether a wall or a beam is among them.
    pub fn members(self) -> bool {
        self.beams || self.hidden_beams || self.walls
    }
}

impl Role {
    /// Every role, in the order the record stores them.
    pub const ALL: [Role; ROLE_COUNT] = [
        Role::Columns,
        Role::Beams,
        Role::HiddenBeams,
        Role::Walls,
        Role::Axes,
        Role::Bubbles,
        Role::ColumnMarks,
        Role::BeamMarks,
        Role::HiddenBeamMarks,
        Role::WallMarks,
        Role::Footings,
        Role::PlainFootings,
        Role::FootingMarks,
        Role::Slabs,
        Role::SlabMarks,
        Role::WallSchedule,
        Role::SlabOpenings,
        Role::DropPanels,
        Role::DropPanelMarks,
        Role::SlabRftBx,
        Role::SlabRftTx,
        Role::SlabRftBy,
        Role::SlabRftTy,
        Role::SlabRftDist,
        Role::SlabRftText,
    ];

    /// The marks roles: one per element, the footings' marks shared with the tie beams.
    pub const MARKS: [Role; 5] = [
        Role::ColumnMarks,
        Role::BeamMarks,
        Role::HiddenBeamMarks,
        Role::WallMarks,
        Role::FootingMarks,
    ];

    /// The name the record and the plugin call the role by.
    pub fn id(self) -> &'static str {
        match self {
            Role::Columns => "columns",
            Role::Beams => "beams",
            Role::HiddenBeams => "hidden_beams",
            Role::Walls => "walls",
            Role::Axes => "axes",
            Role::Bubbles => "bubbles",
            Role::ColumnMarks => "column_marks",
            Role::BeamMarks => "beam_marks",
            Role::HiddenBeamMarks => "hidden_beam_marks",
            Role::WallMarks => "wall_marks",
            Role::Footings => "footings",
            Role::PlainFootings => "plain_footings",
            Role::FootingMarks => "footing_marks",
            Role::Slabs => "slabs",
            Role::SlabMarks => "slab_marks",
            Role::WallSchedule => "wall_schedule",
            Role::SlabOpenings => "slab_openings",
            Role::DropPanels => "drop_panels",
            Role::DropPanelMarks => "drop_panel_marks",
            Role::SlabRftBx => "slab_rft_bx",
            Role::SlabRftTx => "slab_rft_tx",
            Role::SlabRftBy => "slab_rft_by",
            Role::SlabRftTy => "slab_rft_ty",
            Role::SlabRftDist => "slab_rft_dist",
            Role::SlabRftText => "slab_rft_text",
        }
    }

    /// The role called `id`, `None` for a name this build does not know.
    pub fn parse(id: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|role| role.id() == id)
    }

    /// Whether the role is geometry rather than text (an axes layer holds no other geometry role).
    pub fn is_geometry(self) -> bool {
        !matches!(
            self,
            Role::Bubbles | Role::SlabMarks | Role::WallSchedule | Role::DropPanelMarks | Role::SlabRftText
        ) && !Role::MARKS.contains(&self)
    }

    /// The role as a reason names it.
    fn title(self) -> &'static str {
        match self {
            Role::Columns => "Columns",
            Role::Beams => "Beams",
            Role::HiddenBeams => "Hidden beams",
            Role::Walls => "Walls",
            Role::Axes => "Axes",
            Role::Bubbles => "Bubbles",
            Role::ColumnMarks => "Column marks",
            Role::BeamMarks => "Dropped-beam marks",
            Role::HiddenBeamMarks => "Hidden-beam marks",
            Role::WallMarks => "Wall marks",
            Role::Footings => "Footings",
            Role::PlainFootings => "Plain concrete under footings",
            Role::FootingMarks => "Footing marks",
            Role::Slabs => "Slabs",
            Role::SlabMarks => "Slab marks",
            Role::WallSchedule => "Wall reinforcement schedule",
            Role::SlabOpenings => "Slab openings",
            Role::DropPanels => "Drop panels",
            Role::DropPanelMarks => "Drop-panel marks",
            Role::SlabRftBx => "Slab bars, bottom X",
            Role::SlabRftTx => "Slab bars, top X",
            Role::SlabRftBy => "Slab bars, bottom Y",
            Role::SlabRftTy => "Slab bars, top Y",
            Role::SlabRftDist => "Slab bar distribution lines",
            Role::SlabRftText => "Slab bar and mesh texts",
        }
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// How many roles the record holds: the length of [`Role::ALL`].
pub const ROLE_COUNT: usize = 25;

/// The layers of each role in one drawing. The default names no layer for any role.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanLayers {
    /// The layers of each role, indexed as [`Role::ALL`], in the engineer's order.
    roles: [Vec<String>; ROLE_COUNT],
}

/// A validated table in the shape the record stores it: the XRecord's code 70 (`version`) and
/// one code 1 JSON string per layer of a role (`entries`), in order. The grid record
/// ([`super::grid`]) is handed to the plugin in the same shape.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StoredText {
    pub version: i16,
    pub entries: Vec<String>,
}

/// Checks the format version (code 70, Int16) of one of our records against `known`, the format
/// this build writes, before any entry is interpreted: a record written by a newer build is
/// refused as newer, not for a kind or a field this build does not know. Shared by the records
/// that keep their version in code 70 (plan layers, grid, floors), so they refuse in one wording.
pub(crate) fn stored_version(entries: &[XRecordEntry], known: i16) -> Result<(), String> {
    let version = entries.iter().find_map(|entry| match (entry.code, &entry.value) {
        (70, XRecordValue::Int16(value)) => Some(*value),
        _ => None,
    });
    match version {
        Some(version) if version == known => Ok(()),
        Some(newer) if newer > known => Err(format!(
            "it is format {newer}, written by a newer version of this program"
        )),
        Some(other) => Err(format!("it is format {other}, which is not known")),
        None => Err("it has no format version".to_owned()),
    }
}

/// One code 1 string of the record.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    role: String,
    layer: String,
}

/// Whether two layer names name one layer: AutoCAD does not tell layer names apart by case or
/// by spaces around them.
fn same_layer(first: &str, second: &str) -> bool {
    first.trim().eq_ignore_ascii_case(second.trim())
}

impl PlanLayers {
    /// The layers named for `role`, in the engineer's order.
    pub fn layers(&self, role: Role) -> &[String] {
        &self.roles[role.index()]
    }

    /// Names `layers` for `role`, replacing what it had. Nothing is checked here: see
    /// [`Self::validate`].
    pub fn set(&mut self, role: Role, layers: Vec<String>) {
        self.roles[role.index()] = layers;
    }

    /// Names `layers` as the marks layers of every element: a drawing whose marks are all written
    /// on the same layers.
    pub fn set_marks(&mut self, layers: Vec<String>) {
        for role in Role::MARKS {
            self.set(role, layers.clone());
        }
    }

    /// Adds `layer` to the marks layers of every element that does not hold it yet: the meaning of
    /// a `labels` layer of a record written before the marks had a role per element.
    fn add_legacy_label(&mut self, layer: &str) {
        for role in Role::MARKS {
            if !self.has(role, layer) {
                self.roles[role.index()].push(layer.to_owned());
            }
        }
    }

    /// Whether `layer` is a layer of `role`.
    pub fn has(&self, role: Role, layer: &str) -> bool {
        self.layers(role).iter().any(|name| same_layer(name, layer))
    }

    /// The elements a text on `layer` may name: the marks roles the layer has.
    pub fn names(&self, layer: &str) -> Names {
        // A footing's mark names a tie beam too: the tie beams are the dropped beams of the foundations plan.
        Names {
            columns: self.has(Role::ColumnMarks, layer),
            beams: self.has(Role::BeamMarks, layer) || self.has(Role::FootingMarks, layer),
            hidden_beams: self.has(Role::HiddenBeamMarks, layer),
            walls: self.has(Role::WallMarks, layer),
            footings: self.has(Role::FootingMarks, layer),
        }
    }

    /// Every layer of the given roles, each once, in the order of the roles.
    pub fn layers_of(&self, roles: &[Role]) -> Vec<String> {
        let mut layers: Vec<String> = Vec::new();
        for role in roles {
            for layer in self.layers(*role) {
                if !layers.iter().any(|seen| same_layer(seen, layer)) {
                    layers.push(layer.clone());
                }
            }
        }
        layers
    }

    /// Every reason the table cannot be kept as it is: an empty or too long name, a layer named
    /// twice in one role, a layer in Axes and in another geometry role. Empty when the table is
    /// good.
    pub fn validate(&self) -> Vec<String> {
        let mut reasons = Vec::new();
        for role in Role::ALL {
            let layers = self.layers(role);
            for (index, layer) in layers.iter().enumerate() {
                let name = layer.trim();
                if name.is_empty() {
                    reasons.push(format!("{}: a layer name is empty.", role.title()));
                    continue;
                }
                if name.chars().count() > MAX_LAYER_CHARS {
                    reasons.push(format!(
                        "{}: the layer name \"{name}\" is longer than {MAX_LAYER_CHARS} characters.",
                        role.title()
                    ));
                }
                if layers[..index].iter().any(|other| same_layer(other, name)) {
                    reasons.push(format!(
                        "{}: the layer \"{name}\" is named twice (layer names are not case sensitive).",
                        role.title()
                    ));
                }
            }
        }
        // A layer in Axes and in another geometry role: every line of an axes layer is read as an
        // axis, so an outline there would become one. The other geometry roles may share layers.
        for other in Role::ALL.into_iter().filter(|role| role.is_geometry() && *role != Role::Axes) {
            for layer in self.layers(Role::Axes) {
                let name = layer.trim();
                if !name.is_empty() && self.layers(other).iter().any(|own| same_layer(own, name)) {
                    reasons.push(format!(
                        "The layer \"{name}\" is in Axes and in {}: axes are read from every line of their layers, so they need a layer of their own.",
                        other.title()
                    ));
                }
            }
        }
        reasons
    }

    /// The table as the record keeps it, for a writer that has no XRecord API of its own (the
    /// AutoCAD plugin): names trimmed, then validated. `Err` holds every reason it is refused.
    pub fn stored(&self) -> Result<StoredText, String> {
        let reasons = self.validate();
        if !reasons.is_empty() {
            return Err(reasons.join(" "));
        }
        let mut entries = Vec::new();
        for role in Role::ALL {
            for layer in self.layers(role) {
                let entry = Entry {
                    role: role.id().to_owned(),
                    layer: layer.trim().to_owned(),
                };
                entries.push(serde_json::to_string(&entry).map_err(|error| error.to_string())?);
            }
        }
        Ok(StoredText {
            version: PLAN_LAYERS_VERSION,
            entries,
        })
    }

    /// Reads the record's entries back, refusing what this build cannot take as it is: a missing
    /// or unknown version, an unexpected code, an unknown role, a table that does not validate.
    pub fn from_stored(entries: &[XRecordEntry]) -> Result<Self, String> {
        stored_version(entries, PLAN_LAYERS_VERSION)?;
        let mut table = Self::default();
        for entry in entries {
            match (entry.code, &entry.value) {
                (70, XRecordValue::Int16(_)) => {}
                (1, XRecordValue::String(text)) => {
                    let stored: Entry = serde_json::from_str(text)
                        .map_err(|error| format!("a layer is unreadable ({error})"))?;
                    if stored.role == LEGACY_LABELS {
                        table.add_legacy_label(&stored.layer);
                        continue;
                    }
                    let role = Role::parse(&stored.role).ok_or_else(|| {
                        format!("it names the role \"{}\", which is not known", stored.role)
                    })?;
                    table.roles[role.index()].push(stored.layer);
                }
                (code, value) => {
                    return Err(format!(
                        "it holds an unexpected value (code {code}: {value:?})"
                    ))
                }
            }
        }
        let reasons = table.validate();
        if !reasons.is_empty() {
            return Err(reasons.join(" "));
        }
        Ok(table)
    }

    /// The table the plugin's check request holds:
    /// `{"roles":[{"role":"axes","layers":["A","B"]},..]}`; a role left out has no layers. Only
    /// the shape is checked here (a known role, named once, with a list of names); the rules are
    /// [`Self::validate`]'s.
    pub fn from_request(request: &serde_json::Value) -> Result<Self, String> {
        let roles = request["roles"]
            .as_array()
            .ok_or_else(|| "The request has no list of roles.".to_owned())?;
        let mut table = Self::default();
        let mut given = Vec::new();
        for item in roles {
            let id = item["role"]
                .as_str()
                .ok_or_else(|| "A role of the request has no name.".to_owned())?;
            let role = Role::parse(id)
                .ok_or_else(|| format!("The request names the role \"{id}\", which is not known."))?;
            if given.contains(&role) {
                return Err(format!("The request gives the role \"{id}\" twice."));
            }
            given.push(role);
            let layers = item["layers"]
                .as_array()
                .ok_or_else(|| format!("The role \"{id}\" of the request has no list of layers."))?
                .iter()
                .map(|layer| {
                    layer.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("A layer of the role \"{id}\" in the request is not a name.")
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
            table.set(role, layers);
        }
        Ok(table)
    }
}

/// Reads the drawing's plan layers: `None` when it has none, an error naming what is wrong when
/// the record cannot be taken as it is.
pub fn read(doc: &CadDocument) -> Result<Option<PlanLayers>, String> {
    let Some(owner) = settings_owner(doc) else {
        return Ok(None);
    };
    let Some(record) = doc.xrecord(owner, PLAN_LAYERS_RECORD) else {
        return Ok(None);
    };
    PlanLayers::from_stored(&record.entries)
        .map(Some)
        .map_err(|reason| {
            format!("The plan layers stored in this drawing cannot be read: {reason}.")
        })
}

/// Writes `layers` as the drawing's plan layers, replacing the whole record (its name is ours
/// alone). The caller records the undo step around it.
pub fn write(doc: &mut CadDocument, layers: &PlanLayers) -> Result<(), String> {
    let owner = settings_owner(doc).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    let stored = layers.stored()?;
    let mut entries = vec![XRecordEntry::int16(70, stored.version)];
    entries.extend(stored.entries.into_iter().map(|text| XRecordEntry::string(1, text)));
    doc.ensure_xrecord(owner, PLAN_LAYERS_RECORD);
    let record = doc
        .xrecord_mut(owner, PLAN_LAYERS_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries = entries;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::axis_dim::{self, Direction};
    use crate::structural::{ColumnState, StructKind, StructRecord};
    use codec::entities::{Insert, Line};
    use codec::types::Vector3;
    use codec::{DxfVersion, EntityType};

    const ARABIC: &str = "محاور إنشائية";

    fn names(layers: &[&str]) -> Vec<String> {
        layers.iter().map(|layer| (*layer).to_owned()).collect()
    }

    #[test]
    fn plan_layers_round_trip_and_axes_on_several_layers() {
        // The engineer's table: three axes layers, one of them Arabic; a bubbles layer shared
        // with the axes (a text role may share), labels shared with the columns.
        let mut table = PlanLayers::default();
        table.set(Role::Columns, names(&["STR Column", "S-COLUMN"]));
        table.set(Role::Beams, names(&["DXF BEAMS"]));
        table.set(Role::HiddenBeams, names(&["DXF HB"]));
        table.set(Role::Axes, names(&["A-Gridlines", ARABIC, "S-Grid$0$S-GRID"]));
        table.set(Role::Bubbles, names(&["A-Gridlines", "0"]));
        table.set(Role::ColumnMarks, names(&["Beam Label", "STR Column"]));
        assert!(table.validate().is_empty(), "{:?}", table.validate());

        // The record: the version, then one short string per layer, roles in their fixed order.
        let stored = table.stored().expect("a good table is stored");
        assert_eq!(stored.version, PLAN_LAYERS_VERSION);
        assert_eq!(stored.entries.len(), 11);
        assert_eq!(stored.entries[0], r#"{"role":"columns","layer":"STR Column"}"#);
        assert_eq!(stored.entries[5], format!(r#"{{"role":"axes","layer":"{ARABIC}"}}"#));
        assert_eq!(stored.entries[10], r#"{"role":"column_marks","layer":"STR Column"}"#);

        // The plugin's check request reads into the same table.
        let request = serde_json::json!({"roles":[
            {"role":"columns","layers":["STR Column","S-COLUMN"]},
            {"role":"beams","layers":["DXF BEAMS"]},
            {"role":"hidden_beams","layers":["DXF HB"]},
            {"role":"axes","layers":["A-Gridlines", ARABIC, "S-Grid$0$S-GRID"]},
            {"role":"bubbles","layers":["A-Gridlines","0"]},
            {"role":"column_marks","layers":["Beam Label","STR Column"]}]});
        assert_eq!(PlanLayers::from_request(&request), Ok(table.clone()));

        // A record written before the marks had a role per element: its one `labels` role is the
        // marks of every element, and a text on a marks layer names only the elements of its roles.
        let legacy = PlanLayers::from_stored(&[
            XRecordEntry::int16(70, PLAN_LAYERS_VERSION),
            XRecordEntry::string(1, r#"{"role":"columns","layer":"COL"}"#.to_owned()),
            XRecordEntry::string(1, r#"{"role":"labels","layer":"TXT"}"#.to_owned()),
        ])
        .expect("a record with the old labels role is read");
        for role in Role::MARKS {
            assert_eq!(legacy.layers(role), names(&["TXT"]), "{role:?}");
        }
        assert!(legacy.stored().unwrap().entries.iter().all(|entry| !entry.contains("\"labels\"")));
        let mut apart = PlanLayers::default();
        apart.set(Role::ColumnMarks, names(&["C-MARK"]));
        apart.set(Role::BeamMarks, names(&["B-MARK"]));
        apart.set(Role::HiddenBeamMarks, names(&["B-MARK", "HB-MARK"]));
        assert_eq!(apart.names("c-mark"), Names { columns: true, ..Names::default() });
        assert_eq!(apart.names("B-MARK"), Names { beams: true, hidden_beams: true, ..Names::default() });
        assert!(!apart.names("C-MARK").meets(apart.names("HB-MARK")));
        assert!(!apart.names("C-MARK").members() && apart.names("HB-MARK").members());
        assert_eq!(apart.layers_of(&[Role::BeamMarks, Role::HiddenBeamMarks]), names(&["B-MARK", "HB-MARK"]));
        for (bad, wanted) in [
            (serde_json::json!({}), "no list of roles"),
            (serde_json::json!({"roles":[{"role":"stairs","layers":[]}]}), "not known"),
            (
                serde_json::json!({"roles":[{"role":"axes","layers":[]},{"role":"axes","layers":[]}]}),
                "twice",
            ),
            (serde_json::json!({"roles":[{"role":"axes","layers":[3]}]}), "not a name"),
        ] {
            let error = PlanLayers::from_request(&bad).expect_err(wanted);
            assert!(error.contains(wanted), "{wanted}: {error}");
        }

        // Kept in the drawing, through a DXF and a DWG save, the Arabic name as written.
        for ext in ["dxf", "dwg"] {
            let mut doc = CadDocument::new();
            doc.header.insertion_units = 6;
            assert_eq!(read(&doc), Ok(None));
            write(&mut doc, &table).expect("the table is stored");
            let bytes = crate::io::save_to_bytes(&doc, ext, DxfVersion::AC1032)
                .expect("the drawing saves");
            let reloaded = crate::io::load_bytes(&format!("layers.{ext}"), bytes)
                .expect("the drawing reloads");
            assert_eq!(read(&reloaded), Ok(Some(table.clone())), "{ext}");
        }

        // The rules: beams and walls may share a layer (whatever its case); a layer in Axes and in
        // another geometry role, a name twice in one role, an empty name and a name longer than
        // AutoCAD allows are refused, and a refused table is not written over the good one.
        let mut shared = table.clone();
        shared.set(Role::Walls, names(&["dxf beams"]));
        assert!(shared.validate().is_empty(), "{:?}", shared.validate());
        let mut doc = CadDocument::new();
        write(&mut doc, &shared).expect("a layer of beams and walls is stored");
        assert_eq!(read(&doc), Ok(Some(shared.clone())));
        let mut on_axes = shared.clone();
        on_axes.set(Role::Axes, names(&["s-column"]));
        assert_eq!(
            on_axes.validate(),
            vec!["The layer \"s-column\" is in Axes and in Columns: axes are read from every line of their layers, so they need a layer of their own."
                .to_owned()]
        );
        let error = write(&mut doc, &on_axes).expect_err("an axes layer shared with columns is refused");
        assert!(error.contains("need a layer of their own"), "{error}");
        assert_eq!(read(&doc), Ok(Some(shared.clone())));
        write(&mut doc, &table).expect("stored");
        let mut bad = PlanLayers::default();
        bad.set(Role::Axes, vec!["GRID".to_owned(), " grid ".to_owned(), "  ".to_owned(), "x".repeat(256)]);
        let reasons = bad.validate();
        assert_eq!(reasons.len(), 3, "{reasons:?}");
        assert!(reasons[0].contains("named twice"), "{reasons:?}");
        assert!(reasons[1].contains("empty"), "{reasons:?}");
        assert!(reasons[2].contains("longer than 255"), "{reasons:?}");

        // A record this build cannot take is refused, not guessed at.
        let owner = settings_owner(&doc).unwrap();
        let version = XRecordEntry::int16(70, PLAN_LAYERS_VERSION);
        for (entries, wanted) in [
            (vec![], "no format version"),
            (vec![XRecordEntry::int16(70, 2)], "newer version"),
            // The version is read before any entry: a newer record's new role says it is newer.
            (
                vec![XRecordEntry::string(1, r#"{"role":"stairs","layer":"S"}"#), XRecordEntry::int16(70, 2)],
                "newer version",
            ),
            (vec![version.clone(), XRecordEntry::int16(71, 1)], "unexpected value (code 71"),
            (
                vec![version.clone(), XRecordEntry::string(1, r#"{"role":"stairs","layer":"S"}"#)],
                "the role \"stairs\", which is not known",
            ),
            (
                vec![version.clone(), XRecordEntry::string(1, r#"{"role":"axes","layer":"S","colour":1}"#)],
                "unreadable",
            ),
            (
                vec![
                    version.clone(),
                    XRecordEntry::string(1, r#"{"role":"beams","layer":"S"}"#),
                    XRecordEntry::string(1, r#"{"role":"axes","layer":"S"}"#),
                ],
                "need a layer of their own",
            ),
        ] {
            doc.xrecord_mut(owner, PLAN_LAYERS_RECORD).unwrap().entries = entries;
            let error = read(&doc).expect_err(wanted);
            assert!(
                error.starts_with("The plan layers stored in this drawing cannot be read"),
                "{error}"
            );
            assert!(error.contains(wanted), "{wanted}: {error}");
        }

        // STRAXISDIM takes an axis from any of the three axes layers, through the grid reader: the
        // vertical axis on the first, the horizontal one on the Arabic layer; the nearer line on a
        // layer that is not an axes layer is not an axis.
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        write(&mut doc, &table).expect("the table is stored");
        let mut insert = Insert::new("COL", Vector3::new(10.0, 10.0, 0.0));
        StructRecord::Object(StructKind::Column {
            width_cm: 40.0,
            depth_cm: 60.0,
            state: ColumnState::Continuous,
            rebar: None,
        })
        .write_xdata(&mut insert.common.extended_data)
        .unwrap();
        let column = doc.add_entity(EntityType::Insert(insert)).unwrap();
        let mut line = |layer: &str, from: (f64, f64), to: (f64, f64)| {
            let mut line = Line::from_coords(from.0, from.1, 0.0, to.0, to.1, 0.0);
            line.common.layer = layer.to_owned();
            doc.add_entity(EntityType::Line(line)).unwrap();
        };
        line("A-Gridlines", (11.0, 0.0), (11.0, 20.0));
        line(ARABIC, (0.0, 9.0), (20.0, 9.0));
        line("DXF BEAMS", (10.05, 0.0), (10.05, 20.0));
        let plan = axis_dim::plan(
            &doc,
            &axis_dim::Request {
                columns: &[column],
                text_height: 0.1,
            },
        )
        .expect("the column is dimensioned");
        assert_eq!((plan.dimensioned, plan.without_x, plan.without_y), (1, 0, 0));
        let lengths = |direction: Direction| -> Vec<f64> {
            plan.dims
                .iter()
                .filter(|dim| dim.direction == direction)
                .map(|dim| {
                    let along = glam::DVec2::new(dim.angle.cos(), dim.angle.sin());
                    ((dim.to - dim.from).dot(along).abs() * 100.0).round() / 100.0
                })
                .collect()
        };
        assert_eq!(lengths(Direction::X), [0.8, 0.4]);
        assert_eq!(lengths(Direction::Y), [0.7, 0.6]);
        let mut nope = PlanLayers::default();
        nope.set(Role::Axes, names(&["NOPE", "NONE"]));
        write(&mut doc, &nope).expect("the table is stored");
        let refused = axis_dim::plan(
            &doc,
            &axis_dim::Request {
                columns: &[column],
                text_height: 0.1,
            },
        )
        .expect_err("no axis on these layers");
        assert!(
            refused.contains("STRAXISDIM: No line, polyline or xline is on the axes layers (\"NOPE\", \"NONE\")"),
            "{refused}"
        );
    }
}
