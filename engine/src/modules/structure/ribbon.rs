//! The `Structure` ribbon tab (S1-E2, `plan/phases/S1.md`): the structural
//! tools in the order an engineer uses them, then the check and the ETABS
//! export. Every button sends the command the command line already runs; the
//! tab holds no tool logic.

use crate::modules::structure::column::ColumnBasePoint;
use crate::modules::{CadModule, IconKind, ModuleEvent, RibbonGroup, RibbonItem, ToolDef};
use crate::structural::{BeamKind, ColumnState, SlabType, StructKind};

/// Fit a Structure icon into a transparent square and encode it as PNG.
pub fn icon_png(svg: &[u8], size: u32) -> Option<Vec<u8>> {
    let tree = resvg::usvg::Tree::from_data(svg, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let artwork = tree.size();
    let scale = (size as f32 / artwork.width()).min(size as f32 / artwork.height());
    if !scale.is_finite() {
        return None;
    }
    let transform = resvg::tiny_skia::Transform::from_translate(
        (size as f32 - artwork.width() * scale) / 2.0,
        (size as f32 - artwork.height() * scale) / 2.0,
    )
    .pre_scale(scale, scale);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    pixmap.encode_png().ok()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StructureKind {
    Column,
    Beam,
    Wall,
    Slab,
    /// An isolated footing (SD1 step 5a).
    Footing,
    Mixed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StructureField {
    Width,
    Depth,
    Angle,
    Thickness,
    /// The topping of a hollow slab over its ribs, in cm; it shows only when every
    /// selected object is a hollow slab (a solid or flat slab has none).
    Topping,
    Band,
    /// The part of an inverted beam above the slab top, in cm.
    Upper,
    /// The rib type's name on a slab: text, not a size.
    RibName,
    /// The rib type's width in cm; empty on a slab with no rib type.
    RibWidth,
    /// The rib type's reinforcement: free text, which may be empty.
    RibReinforcement,
    /// The slab's level against the floor, in metres with its sign; empty for a slab with no
    /// level. It shows for slabs that are selected, not while the slab tool runs.
    Level,
    /// How far the footing's PC base projects beyond it on each side, in cm.
    PcProjection,
    /// The footing's PC base thickness, in cm.
    PcThickness,
    /// The footing's name (F1, F2): text.
    FootingName,
    /// The footing's founding level in metres: text, empty for the project's.
    Founding,
    /// The footing's bottom mesh: `T16@150`, or along B then along L (`T16@150 / T14@200`);
    /// empty is no reinforcement.
    FootingBottom,
    /// The footing's top mesh, as the bottom one; empty is none.
    FootingTop,
    /// The cover under the footing's bottom mesh, mm.
    FootingCover,
    /// The shape of the footing's mesh bars: `Auto` (the footing detail's rule), `L` or `U`.
    FootingShape,
    /// The bar diameter of the footing's perimeter tie, mm (`12` or `T12`); empty is no perimeter tie.
    FootingTie,
    /// Whether the perimeter tie is cut in two bars when it is longer than a stock bar: `Yes` or `No`; empty without a tie.
    FootingTieSplit,
}

impl StructureField {
    pub fn property(self) -> Option<&'static str> {
        match self {
            Self::Width => Some("struct_width"),
            Self::Depth => Some("struct_depth"),
            Self::Thickness => Some("struct_thickness"),
            Self::Topping => Some("struct_topping"),
            Self::Band => Some("struct_band"),
            Self::Angle => Some("struct_angle"),
            Self::Upper => Some("struct_upper"),
            Self::RibName => Some("struct_rib_name"),
            Self::RibWidth => Some("struct_rib_width"),
            Self::RibReinforcement => Some("struct_rib_reinforcement"),
            Self::Level => Some("struct_level"),
            Self::PcProjection => Some("struct_pc_projection"),
            Self::PcThickness => Some("struct_pc_thickness"),
            Self::FootingName => Some("struct_footing_name"),
            Self::Founding => Some("struct_founding"),
            Self::FootingBottom => Some("struct_footing_bottom"),
            Self::FootingTop => Some("struct_footing_top"),
            Self::FootingCover => Some("struct_footing_cover"),
            Self::FootingShape => Some("struct_footing_shape"),
            Self::FootingTie => Some("struct_footing_tie"),
            Self::FootingTieSplit => Some("struct_footing_tie_split"),
        }
    }

    /// Whether the field belongs to a drawn footing's reinforcement (not a row of the tool).
    pub fn is_footing_bars(self) -> bool {
        matches!(
            self,
            Self::FootingBottom
                | Self::FootingTop
                | Self::FootingCover
                | Self::FootingShape
                | Self::FootingTie
                | Self::FootingTieSplit
        )
    }

    /// Whether the field takes the typed text as it is, not a size to evaluate.
    pub fn is_text(self) -> bool {
        matches!(
            self,
            Self::RibName
                | Self::RibReinforcement
                | Self::Level
                | Self::FootingName
                | Self::Founding
                | Self::FootingBottom
                | Self::FootingTop
                | Self::FootingCover
                | Self::FootingShape
                | Self::FootingTie
                | Self::FootingTieSplit
        )
    }

    /// Whether the field belongs to the slab's rib type.
    pub fn is_rib(self) -> bool {
        matches!(self, Self::RibName | Self::RibWidth | Self::RibReinforcement)
    }

    pub fn widget_id(self) -> iced::widget::Id {
        iced::widget::Id::from(format!("structure-{self:?}"))
    }
}

/// Values supplied by the command or the selected objects. `None` is a mixed value.
#[derive(Clone, Debug, PartialEq)]
pub struct StructurePanel {
    pub kind: StructureKind,
    /// Source kinds, retained when their shared values are blank.
    pub kinds: Vec<StructureKind>,
    pub creating: bool,
    pub handles: Vec<codec::Handle>,
    pub width: Option<f64>,
    pub depth: Option<f64>,
    pub angle: Option<f64>,
    pub thickness: Option<f64>,
    /// The topping of the hollow slabs, in cm; `None` when the slabs differ or are not
    /// hollow ([`Self::hollow`]).
    pub topping: Option<f64>,
    /// Whether every slab is a hollow one, the only kind that has a topping.
    pub hollow: bool,
    pub band: Option<f64>,
    /// The upper height of the inverted beams, in cm; `None` for any other kind of
    /// beam, or when the beams differ.
    pub upper: Option<f64>,
    pub state: Option<ColumnState>,
    pub column_base_point: Option<ColumnBasePoint>,
    pub beam_kind: Option<BeamKind>,
    pub beam_justification: Option<codec::entities::MLineJustification>,
    pub slab_type: Option<SlabType>,
    /// The slabs' rib type as the text each field shows. `Some("")` is a slab with no
    /// rib type; `None` is a selection whose slabs differ.
    pub rib_name: Option<String>,
    pub rib_width: Option<String>,
    pub rib_reinforcement: Option<String>,
    /// The slabs' level as the text its field shows (`-0.30`, metres). `Some("")` is a slab
    /// with no level; `None` is a selection whose slabs differ.
    pub level: Option<String>,
    /// A footing's PC projection and PC thickness in cm, its name and its founding level in
    /// metres as the text its field shows (empty for the project's level).
    pub pc_projection: Option<f64>,
    pub pc_thickness: Option<f64>,
    pub name: Option<String>,
    pub founding: Option<String>,
    /// A footing's reinforcement as its rows show it: the bottom and top meshes and the cover;
    /// all empty for a footing with none.
    pub footing_bottom: Option<String>,
    pub footing_top: Option<String>,
    pub footing_cover: Option<String>,
    /// The shape of the footing's mesh bars (`Auto`, `L`, `U`); empty for a footing with no reinforcement.
    pub footing_shape: Option<String>,
    /// The bar diameter of the footing's perimeter tie in mm; empty for a footing with none.
    pub footing_tie: Option<String>,
    /// `Yes` when the footing's perimeter tie is cut in two bars when it is longer than a stock bar, `No` when not; empty
    /// for a footing with no tie.
    pub footing_tie_split: Option<String>,
}

impl StructurePanel {
    pub fn of(kind: &StructKind) -> Option<Self> {
        let mut panel = Self {
            kind: StructureKind::Column,
            kinds: Vec::new(),
            creating: false,
            handles: Vec::new(),
            width: None,
            depth: None,
            angle: None,
            thickness: None,
            topping: None,
            hollow: false,
            band: None,
            upper: None,
            state: None,
            column_base_point: None,
            beam_kind: None,
            beam_justification: None,
            slab_type: None,
            rib_name: None,
            rib_width: None,
            rib_reinforcement: None,
            level: None,
            pc_projection: None,
            pc_thickness: None,
            name: None,
            founding: None,
            footing_bottom: None,
            footing_top: None,
            footing_cover: None,
            footing_shape: None,
            footing_tie: None,
            footing_tie_split: None,
        };
        match *kind {
            StructKind::Column {
                width_cm,
                depth_cm,
                state,
                ..
            } => {
                panel.width = Some(width_cm);
                panel.depth = Some(depth_cm);
                panel.state = Some(state);
            }
            StructKind::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                ..
            } => {
                panel.kind = StructureKind::Beam;
                panel.width = Some(width_cm);
                // A beam of unknown depth (`UNKNOWN_DEPTH_CM`, 0) shows the Depth field empty, never `0`.
                panel.depth = crate::structural::depth_known(depth_cm).then_some(depth_cm);
                panel.beam_kind = Some(kind);
                panel.upper = (kind == BeamKind::Inverted).then_some(upper_cm);
            }
            StructKind::Wall {
                thickness_cm,
                state,
            } => {
                panel.kind = StructureKind::Wall;
                panel.thickness = Some(thickness_cm);
                panel.state = Some(state);
            }
            StructKind::Slab {
                slab_type,
                thickness_cm,
                band_cm,
                topping_cm,
                ref rib,
                level,
            } => {
                panel.kind = StructureKind::Slab;
                panel.thickness = Some(thickness_cm);
                panel.hollow = slab_type.is_hollow();
                panel.topping = slab_type.is_hollow().then_some(topping_cm);
                panel.band = Some(band_cm);
                panel.slab_type = Some(slab_type);
                let (name, width, reinforcement) = match rib {
                    Some(rib) => (
                        rib.name.clone(),
                        crate::structural::size_text(rib.width_cm),
                        rib.reinforcement.clone(),
                    ),
                    None => (String::new(), String::new(), String::new()),
                };
                panel.rib_name = Some(name);
                panel.rib_width = Some(width);
                panel.rib_reinforcement = Some(reinforcement);
                panel.level = Some(
                    level.map_or_else(String::new, |level| crate::structural::level_text(level.cm)),
                );
            }
            StructKind::Footing {
                width_cm,
                length_cm,
                depth_cm,
                pc_projection_cm,
                pc_thickness_cm,
                ref name,
                founding_m,
                bars,
                ..
            } => {
                panel.kind = StructureKind::Footing;
                panel.width = Some(width_cm);
                panel.depth = Some(length_cm);
                panel.thickness = Some(depth_cm);
                panel.pc_projection = Some(pc_projection_cm);
                panel.pc_thickness = Some(pc_thickness_cm);
                panel.name = Some(name.clone());
                panel.founding = Some(founding_m.map_or_else(String::new, crate::structural::size_text));
                use crate::structural::record::FootingBars;
                panel.footing_bottom =
                    Some(bars.map_or_else(String::new, |bars| FootingBars::meshes_text(bars.bottom)));
                panel.footing_top = Some(
                    bars.and_then(|bars| bars.top)
                        .map_or_else(String::new, FootingBars::meshes_text),
                );
                panel.footing_cover =
                    Some(bars.map_or_else(String::new, |bars| bars.cover_mm.to_string()));
                panel.footing_shape =
                    Some(bars.map_or_else(String::new, |bars| bars.shape.label().to_owned()));
                panel.footing_tie = Some(
                    bars.and_then(|bars| bars.tie_mm).map_or_else(String::new, |tie| tie.to_string()),
                );
                panel.footing_tie_split = Some(
                    bars.filter(|bars| bars.tie_mm.is_some())
                        .map_or_else(String::new, |bars| FootingBars::tie_split_label(bars.tie_split).to_owned()),
                );
            }
            StructKind::Opening | StructKind::ColumnGroup => return None,
        }
        panel.kinds.push(panel.kind);
        Some(panel)
    }

    pub fn has_field(&self, field: StructureField) -> bool {
        // A footing's name and founding level are set while the tool runs and on a drawn footing.
        // The rib type is named on a slab that is drawn, not while the slab tool runs.
        // A new slab has no level: the field is for the slabs that are drawn.
        // A footing's reinforcement is given to a drawn footing, not while the tool runs.
        if (field.is_rib() || field == StructureField::Level || field.is_footing_bars())
            && self.creating
        {
            return false;
        }
        self.kinds.iter().all(|kind| match field {
            StructureField::Width | StructureField::Depth => {
                matches!(
                    kind,
                    StructureKind::Column | StructureKind::Beam | StructureKind::Footing
                )
            }
            StructureField::Angle => *kind == StructureKind::Column,
            StructureField::Thickness => {
                matches!(
                    kind,
                    StructureKind::Wall | StructureKind::Slab | StructureKind::Footing
                )
            }
            StructureField::PcProjection
            | StructureField::PcThickness
            | StructureField::FootingName
            | StructureField::Founding
            | StructureField::FootingBottom
            | StructureField::FootingTop
            | StructureField::FootingCover
            | StructureField::FootingShape
            | StructureField::FootingTie
            | StructureField::FootingTieSplit => *kind == StructureKind::Footing,
            StructureField::Band => *kind == StructureKind::Slab,
            // The topping shows only when every selected object is a hollow slab.
            StructureField::Topping => *kind == StructureKind::Slab && self.hollow,
            // The upper height shows only when every beam is inverted.
            StructureField::Upper => {
                *kind == StructureKind::Beam && self.beam_kind == Some(BeamKind::Inverted)
            }
            StructureField::RibName
            | StructureField::RibWidth
            | StructureField::RibReinforcement
            | StructureField::Level => *kind == StructureKind::Slab,
        })
    }

    pub fn has_state(&self) -> bool {
        self.kinds
            .iter()
            .all(|kind| matches!(kind, StructureKind::Column | StructureKind::Wall))
    }

    pub fn field_editable(&self, field: StructureField) -> bool {
        self.has_field(field)
    }

    pub fn field_tooltip(&self, _field: StructureField) -> Option<&'static str> {
        None
    }

    pub fn style_element(&self) -> Option<crate::structural::style::Element> {
        use crate::structural::style::Element;
        match self.kind {
            StructureKind::Column => Some(Element::Column),
            StructureKind::Beam => self.beam_kind.map(|kind| match kind {
                BeamKind::Dropped => Element::DroppedBeam,
                BeamKind::Hidden => Element::HiddenBeam,
                BeamKind::RibUnderWall => Element::RibUnderWall,
                BeamKind::Inverted => Element::InvertedBeam,
                // A strap beam is drawn as a dropped beam is: its faces in full lines.
                BeamKind::Strap => Element::DroppedBeam,
            }),
            StructureKind::Wall => Some(Element::Wall),
            StructureKind::Slab => Some(Element::SlabOutline),
            // A footing's layers have a fixed look: no style row.
            StructureKind::Footing | StructureKind::Mixed => None,
        }
    }

    pub fn value(&self, field: StructureField) -> Option<f64> {
        match field {
            StructureField::Width => self.width,
            StructureField::Depth => self.depth,
            StructureField::Angle => self.angle,
            StructureField::Thickness => self.thickness,
            StructureField::Topping => self.topping,
            StructureField::Band => self.band,
            StructureField::Upper => self.upper,
            StructureField::PcProjection => self.pc_projection,
            StructureField::PcThickness => self.pc_thickness,
            StructureField::RibWidth => self
                .rib_width
                .as_deref()
                .and_then(|text| text.trim().parse().ok()),
            StructureField::RibName
            | StructureField::RibReinforcement
            | StructureField::Level
            | StructureField::FootingName
            | StructureField::Founding
            | StructureField::FootingBottom
            | StructureField::FootingTop
            | StructureField::FootingCover
            | StructureField::FootingShape
            | StructureField::FootingTie
            | StructureField::FootingTieSplit => None,
        }
    }

    /// The text `field` shows: the typed text of a text field, the rib width as its
    /// size (empty for a slab with no rib type) and any other size as its number.
    /// `None` is a value the selected objects do not share.
    pub fn shown(&self, field: StructureField) -> Option<String> {
        match field {
            StructureField::RibName => self.rib_name.clone(),
            StructureField::RibWidth => self.rib_width.clone(),
            StructureField::RibReinforcement => self.rib_reinforcement.clone(),
            StructureField::Level => self.level.clone(),
            StructureField::FootingName => self.name.clone(),
            StructureField::Founding => self.founding.clone(),
            StructureField::FootingBottom => self.footing_bottom.clone(),
            StructureField::FootingTop => self.footing_top.clone(),
            StructureField::FootingCover => self.footing_cover.clone(),
            StructureField::FootingShape => self.footing_shape.clone(),
            StructureField::FootingTie => self.footing_tie.clone(),
            StructureField::FootingTieSplit => self.footing_tie_split.clone(),
            _ => self.value(field).map(|value| value.to_string()),
        }
    }
}

#[derive(Clone, Debug)]
pub enum StructureControl {
    Field(StructureField, String),
    State(ColumnState),
    BasePoint(ColumnBasePoint),
    Kind(BeamKind),
    Justify(codec::entities::MLineJustification),
    Type(SlabType),
}

impl StructureControl {
    /// The same keyword and answer the tool's option reads at the command line.
    pub fn keys(&self, kind: StructureKind) -> Option<Vec<String>> {
        let (keyword, answer) = match self {
            // The footing tool's own options (`FootingCommand`): its fields are sized B, L and
            // depth, then the PC base, the name and the founding level.
            Self::Field(field, value) if kind == StructureKind::Footing => (
                match field {
                    StructureField::Width => "B",
                    StructureField::Depth => "L",
                    StructureField::Thickness => "Depth",
                    StructureField::PcProjection => "Projection",
                    StructureField::PcThickness => "PCthickness",
                    StructureField::FootingName => "Name",
                    StructureField::Founding => "Founding",
                    _ => return None,
                },
                value.clone(),
            ),
            Self::Field(StructureField::Width, value)
                if matches!(kind, StructureKind::Column | StructureKind::Beam) =>
            {
                ("Width", value.clone())
            }
            Self::Field(StructureField::Depth, value)
                if matches!(kind, StructureKind::Column | StructureKind::Beam) =>
            {
                ("Depth", value.clone())
            }
            Self::Field(StructureField::Angle, value) if kind == StructureKind::Column => {
                ("Angle", value.clone())
            }
            Self::Field(StructureField::Upper, value) if kind == StructureKind::Beam => {
                ("Upper", value.clone())
            }
            Self::Field(StructureField::Thickness, value)
                if matches!(kind, StructureKind::Wall | StructureKind::Slab) =>
            {
                ("Thickness", value.clone())
            }
            Self::State(state) if matches!(kind, StructureKind::Column | StructureKind::Wall) => {
                ("State", state.label().to_owned())
            }
            Self::BasePoint(base_point) if kind == StructureKind::Column => {
                ("BasePoint", base_point.label().to_owned())
            }
            Self::Field(StructureField::Band, value) if kind == StructureKind::Slab => {
                ("Band", value.clone())
            }
            Self::Field(StructureField::Topping, value) if kind == StructureKind::Slab => {
                ("Topping", value.clone())
            }
            // The rib type has no option of the tools: it is set on a drawn slab.
            Self::Field(field, _) if field.is_rib() => return None,
            // Nor has the level an option of a tool: a new slab has none.
            Self::Field(StructureField::Level, _) => return None,
            Self::Kind(value) if kind == StructureKind::Beam => ("Kind", value.label().to_owned()),
            Self::Justify(value) if matches!(kind, StructureKind::Beam | StructureKind::Wall) => (
                "Justify",
                match value {
                    codec::entities::MLineJustification::Top => "Top",
                    codec::entities::MLineJustification::Zero => "Zero",
                    codec::entities::MLineJustification::Bottom => "Bottom",
                }
                .to_owned(),
            ),
            Self::Type(value) if kind == StructureKind::Slab => (
                "Type",
                match value {
                    SlabType::HollowX => "X",
                    SlabType::HollowY => "Y",
                    SlabType::HollowXY => "XY",
                    SlabType::Solid => "Solid",
                    SlabType::Flat => "Flat",
                }
                .to_owned(),
            ),
            _ => return None,
        };
        Some(vec![keyword.to_owned(), answer])
    }
}

pub struct StructureModule;

/// One button: the command id is also the button id, so a typed command lights
/// its button (`ui::ribbon::locate`).
fn tool(command: &'static str, label: &'static str, icon: &'static [u8]) -> ToolDef {
    ToolDef {
        id: command,
        label,
        icon: IconKind::Svg(icon),
        event: ModuleEvent::Command(command.to_string()),
    }
}

impl CadModule for StructureModule {
    fn id(&self) -> &'static str {
        "structure"
    }
    fn title(&self) -> &'static str {
        "Structure"
    }

    fn ribbon_groups(&self) -> &[RibbonGroup] {
        static GROUPS: std::sync::OnceLock<Vec<RibbonGroup>> = std::sync::OnceLock::new();
        GROUPS.get_or_init(|| {
            vec![
                RibbonGroup {
                    title: "Vertical",
                    tools: vec![
                        RibbonItem::LargeTool(tool(
                            "COLUMN",
                            "Column",
                            include_bytes!("../../../assets/icons/structure/column.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "COLGROUP",
                            "Group Columns",
                            include_bytes!("../../../assets/icons/structure/column_group.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "WALL",
                            "Wall",
                            include_bytes!("../../../assets/icons/structure/wall.svg"),
                        )),
                    ],
                },
                RibbonGroup {
                    title: "Horizontal",
                    tools: vec![
                        RibbonItem::LargeTool(tool(
                            "BEAM",
                            "Beam",
                            include_bytes!("../../../assets/icons/structure/beam.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "SLAB",
                            "Slab",
                            include_bytes!("../../../assets/icons/structure/slab.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "OPENING",
                            "Opening",
                            include_bytes!("../../../assets/icons/structure/opening.svg"),
                        )),
                    ],
                },
                RibbonGroup {
                    title: "Check & Export",
                    tools: vec![
                        RibbonItem::LargeTool(tool(
                            "STRUCTCHECK",
                            "Check",
                            include_bytes!("../../../assets/icons/structure/check.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "ETABSOUT",
                            "ETABS DXF",
                            include_bytes!("../../../assets/icons/structure/etabs_dxf.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "STRSCHEDULE",
                            "Schedule",
                            include_bytes!("../../../assets/icons/structure/schedule.svg"),
                        )),
                    ],
                },
                RibbonGroup {
                    title: "Select",
                    tools: vec![
                        RibbonItem::LargeTool(tool(
                            "STRSELECT",
                            "Select All",
                            include_bytes!("../../../assets/icons/structure/select_all.svg"),
                        )),
                        // The properties window of the AutoCAD plugin; ExtremeCAD's own Properties panel here.
                        RibbonItem::LargeTool(tool(
                            "STRPALETTE",
                            "Properties",
                            include_bytes!("../../../assets/icons/structure/properties.svg"),
                        )),
                    ],
                },
                RibbonGroup {
                    title: "Labels",
                    tools: vec![
                        RibbonItem::LargeTool(tool(
                            "STRLABELS",
                            "Mark Labels",
                            include_bytes!("../../../assets/icons/structure/labels.svg"),
                        )),
                        RibbonItem::LargeTool(tool(
                            "STRNUMBER",
                            "Renumber",
                            include_bytes!("../../../assets/icons/structure/renumber.svg"),
                        )),
                        // The level of the selected slabs: the mark on the plan and, for a
                        // sunk solid or flat slab, its hatch.
                        RibbonItem::LargeTool(tool(
                            "STRLEVEL",
                            "Slab Level",
                            include_bytes!("../../../assets/icons/structure/slab_level.svg"),
                        )),
                    ],
                },
                RibbonGroup {
                    title: "Styles",
                    tools: Vec::new(),
                },
            ]
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn structure_icons_render_as_visible_pngs_at_both_sizes() {
        for group in StructureModule.ribbon_groups() {
            for item in &group.tools {
                let tool = match item {
                    RibbonItem::LargeTool(tool) | RibbonItem::LabeledTool(tool) => tool,
                    _ => panic!("Structure buttons have large or labeled icons"),
                };
                let IconKind::Svg(svg) = tool.icon else {
                    panic!("Structure icons are SVGs");
                };
                for size in [16, 32] {
                    let png = icon_png(svg, size).expect("the Structure icon renders");
                    let decoded = resvg::tiny_skia::Pixmap::decode_png(&png)
                        .expect("the Structure icon is PNG");
                    assert_eq!(
                        (decoded.width(), decoded.height()),
                        (size, size),
                        "{}",
                        tool.id
                    );
                    assert!(
                        decoded.pixels().iter().any(|pixel| pixel.alpha() != 0),
                        "{} at {size} px is visible",
                        tool.id
                    );
                }
            }
        }
    }
}
