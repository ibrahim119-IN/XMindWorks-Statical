//! The Structural section of the Properties panel and its edits (S1).
//!
//! An entity that carries a `TYREX_STRUCT` record shows its sizes and choices
//! here. Each edit is checked, and the objects that take it are chosen, before
//! the model is touched. The change then goes through `apply_property_op`, so
//! undo restores the record and its layer together. An entity whose record
//! cannot be read says so instead of showing data.

use codec::types::Handle;
use codec::xdata::ExtendedData;

use crate::app::OpenCADStudio;
use crate::entities::common::ro_prop;
use crate::scene::model::object::{PropSection, PropValue, Property};
use crate::structural::{
    self, BeamKind, ColumnState, MarkSpot, RibSpec, SlabLevel, SlabType, StructKind, StructRecord,
    DEFAULT_RIB_WIDTH_CM,
};
use crate::ui::properties::FieldKey;

const TITLE: &str = "Structural";

/// The longest rib type name Properties takes, in characters: the label stays short
/// on the plan.
const MAX_RIB_NAME_CHARS: usize = 16;
/// The longest rib reinforcement text Properties takes, in UTF-8 bytes: an XDATA
/// string holds 255, and the record keeps the text whole or not at all.
const MAX_RIB_TEXT_BYTES: usize = 200;

/// The Structural section for an entity's extended data, or `None` when the
/// entity carries no structural record.
pub(crate) fn section(xdata: &ExtendedData, layer: &str) -> Option<PropSection> {
    let record = match StructRecord::from_xdata(xdata) {
        Ok(None) => return None,
        Ok(Some(record)) => record,
        Err(error) => {
            return Some(PropSection {
                title: TITLE.to_owned(),
                props: vec![ro_prop("Status", "struct_status", error.to_string())],
            });
        }
    };
    let mut props = Vec::new();
    match &record {
        StructRecord::Object(StructKind::ColumnGroup) => {
            return Some(PropSection {
                title: TITLE.to_owned(),
                props: vec![ro_prop("Type", "struct_type", "Column group")],
            });
        }
        StructRecord::Object(StructKind::Column {
            width_cm,
            depth_cm,
            state,
            ..
        }) => {
            props.push(ro_prop("Type", "struct_type", "Column"));
            props.push(size_row("Width (cm)", "struct_width", *width_cm));
            props.push(size_row("Depth (cm)", "struct_depth", *depth_cm));
            props.push(choice_row(
                "State",
                "struct_state",
                state.label(),
                ColumnState::ALL.iter().map(|s| s.label()).collect(),
            ));
        }
        StructRecord::Object(StructKind::Beam {
            width_cm,
            depth_cm,
            kind,
            upper_cm,
            ..
        }) => {
            props.push(ro_prop("Type", "struct_type", "Beam"));
            props.push(size_row("Width (cm)", "struct_width", *width_cm));
            props.push(beam_depth_row(*depth_cm));
            props.push(choice_row(
                "Kind",
                "struct_beam_kind",
                kind.label(),
                BeamKind::ALL.iter().map(|k| k.label()).collect(),
            ));
            // The part above the slab top belongs to an inverted beam alone.
            if *kind == BeamKind::Inverted {
                props.push(size_row("Upper height (cm)", "struct_upper", *upper_cm));
            }
        }
        StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            level,
        }) => {
            props.push(ro_prop("Type", "struct_type", "Slab"));
            props.push(choice_row(
                "Slab type",
                "struct_slab_type",
                slab_type.label(),
                SlabType::ALL.iter().map(|t| t.label()).collect(),
            ));
            props.push(size_row(
                "Thickness (cm)",
                "struct_thickness",
                *thickness_cm,
            ));
            // Only a hollow slab has a topping over its ribs; the rib depth is the
            // thickness less the topping and is not a row of its own.
            if slab_type.is_hollow() {
                props.push(size_row("Topping (cm)", "struct_topping", *topping_cm));
            }
            props.push(size_row("Band (cm)", "struct_band", *band_cm));
            // A slab with no rib type shows the three rows empty: naming it is how
            // the engineer gives the slab one.
            props.push(text_row(
                "Rib type",
                "struct_rib_name",
                rib.as_ref().map_or("", |rib| rib.name.as_str()),
            ));
            props.push(text_row(
                "Rib width (cm)",
                "struct_rib_width",
                &rib.as_ref()
                    .map_or_else(String::new, |rib| structural::size_text(rib.width_cm)),
            ));
            props.push(text_row(
                "Rib reinforcement",
                "struct_rib_reinforcement",
                rib.as_ref().map_or("", |rib| rib.reinforcement.as_str()),
            ));
            // The level against the floor in metres, signed; empty for a slab with none.
            props.push(text_row(
                "Level (m)",
                "struct_level",
                &level.map_or_else(String::new, |level| structural::level_text(level.cm)),
            ));
        }
        StructRecord::Object(StructKind::Wall {
            thickness_cm,
            state,
        }) => {
            props.push(ro_prop("Type", "struct_type", "Wall"));
            props.push(size_row(
                "Thickness (cm)",
                "struct_thickness",
                *thickness_cm,
            ));
            props.push(choice_row(
                "State",
                "struct_state",
                state.label(),
                ColumnState::ALL.iter().map(|s| s.label()).collect(),
            ));
        }
        StructRecord::Object(StructKind::Opening) => {
            props.push(ro_prop("Type", "struct_type", "Opening"));
        }
        StructRecord::Object(StructKind::Footing {
            width_cm,
            length_cm,
            depth_cm,
            pc_projection_cm,
            pc_thickness_cm,
            name,
            founding_m,
            bars,
            polygon,
        }) => {
            props.push(ro_prop("Type", "struct_type", "Footing"));
            props.push(text_row("Name", "struct_footing_name", name));
            if let Some(points) = polygon {
                // An outline that is not a rectangle: its box is B and L and follows the outline, so they are not typed.
                props.push(ro_prop("Outline", "struct_outline", &format!("{} corners", points.len())));
                props.push(ro_prop("B (cm), box of the outline", "struct_width_box", &structural::size_text(*width_cm)));
                props.push(ro_prop("L (cm), box of the outline", "struct_depth_box", &structural::size_text(*length_cm)));
            } else {
                props.push(size_row("B (cm)", "struct_width", *width_cm));
                props.push(size_row("L (cm)", "struct_depth", *length_cm));
            }
            props.push(size_row("Footing depth (cm)", "struct_thickness", *depth_cm));
            props.push(size_row(
                "PC projection (cm)",
                "struct_pc_projection",
                *pc_projection_cm,
            ));
            props.push(size_row(
                "PC thickness (cm)",
                "struct_pc_thickness",
                *pc_thickness_cm,
            ));
            // The top of the footing (T.O.F) in metres; empty is the project's founding level.
            props.push(text_row(
                "Founding level (m)",
                "struct_founding",
                &founding_m.map_or_else(String::new, |metres| metres.to_string()),
            ));
            // The reinforcement (SD1 step 5b): empty rows for a footing that has none.
            use structural::record::FootingBars;
            props.push(text_row(
                "Bottom mesh",
                "struct_footing_bottom",
                &bars.map_or_else(String::new, |bars| FootingBars::meshes_text(bars.bottom)),
            ));
            props.push(text_row(
                "Top mesh",
                "struct_footing_top",
                &bars
                    .and_then(|bars| bars.top)
                    .map_or_else(String::new, FootingBars::meshes_text),
            ));
            props.push(text_row(
                "Bottom cover (mm)",
                "struct_footing_cover",
                &bars.map_or_else(String::new, |bars| bars.cover_mm.to_string()),
            ));
            // The shape of the mesh bars: Auto leaves it to the footing detail's rule.
            props.push(text_row(
                "Bar shape (Auto, L, U)",
                "struct_footing_shape",
                &bars.map_or_else(String::new, |bars| bars.shape.label().to_owned()),
            ));
            // The perimeter tie's bar diameter; empty is no perimeter tie.
            props.push(text_row(
                "Perimeter tie (mm)",
                "struct_footing_tie",
                &bars.and_then(|bars| bars.tie_mm).map_or_else(String::new, |tie| tie.to_string()),
            ));
            // Whether that tie is cut in two bars when it is longer than a stock bar (means nothing without a tie).
            props.push(choice_row(
                "Perimeter tie in two bars",
                "struct_footing_tie_split",
                structural::record::FootingBars::tie_split_label(bars.is_some_and(|bars| bars.tie_split)),
                vec!["No", "Yes"],
            ));
        }
        StructRecord::Piece { part, parent } => {
            props.push(ro_prop(
                "Type",
                "struct_type",
                format!("Piece: {}", part.label()),
            ));
            props.push(ro_prop(
                "Object",
                "struct_parent",
                format!("{:X}", parent.value()),
            ));
        }
    }
    props.push(ro_prop("Layer", "struct_layer", layer));
    Some(PropSection {
        title: TITLE.to_owned(),
        props,
    })
}

fn size_row(label: &str, field: &'static str, value_cm: f64) -> Property {
    Property {
        label: label.to_owned(),
        field,
        value: PropValue::EditText(if field == "struct_band" {
            value_cm.to_string()
        } else {
            structural::size_text(value_cm)
        }),
    }
}

/// A beam's depth row: the depth, or `unknown` while the drawing does not give it (`structural::UNKNOWN_DEPTH_CM`); typing a
/// size completes it.
fn beam_depth_row(depth_cm: f64) -> Property {
    Property {
        label: "Depth (cm)".to_owned(),
        field: "struct_depth",
        value: PropValue::EditText(if structural::depth_known(depth_cm) {
            structural::size_text(depth_cm)
        } else {
            "unknown".to_owned()
        }),
    }
}

fn text_row(label: &str, field: &'static str, text: &str) -> Property {
    Property {
        label: label.to_owned(),
        field,
        value: PropValue::EditText(text.to_owned()),
    }
}

fn choice_row(label: &str, field: &'static str, selected: &str, options: Vec<&str>) -> Property {
    Property {
        label: label.to_owned(),
        field,
        value: PropValue::Choice {
            selected: selected.to_owned(),
            options: options.into_iter().map(str::to_owned).collect(),
        },
    }
}

/// One value a Structural row can set. The text of a rib row is borrowed from what
/// was typed, so the edit stays `Copy`.
#[derive(Clone, Copy)]
enum StructEdit<'a> {
    Angle(f64),
    Width(f64),
    Depth(f64),
    /// The upper height of an inverted beam.
    Upper(f64),
    Thickness(f64),
    /// The topping of a hollow slab over its ribs, in cm.
    Topping(f64),
    Band(f64),
    State(ColumnState),
    Kind(BeamKind),
    Slab(SlabType),
    /// The rib type's name; an empty one takes the rib type off the slab.
    RibName(&'a str),
    RibWidth(f64),
    RibReinforcement(&'a str),
    /// The slab's level in cm (0 is none). The mark stays where it stands; a slab that had no
    /// level gets the default place.
    Level(f64),
    /// The slab's level in cm and the place of its mark (STRLEVEL).
    LevelAt(f64, MarkSpot),
    /// The reinforcement of a column (STRCOLREBAR); `None` takes it off.
    Rebar(Option<structural::rebar::ColumnBars>),
    /// The reinforcement of a beam type (Read Schedule, the beam types editor); `None` takes it off.
    BeamRebar(Option<structural::rebar::BeamBars>),
    /// The projection of a footing's PC base past the footing, in cm (0 is none).
    PcProjection(f64),
    /// The thickness of a footing's PC base, in cm (0 is none).
    PcThickness(f64),
    /// A footing's name (F1, F2, ...).
    FootingName(&'a str),
    /// A footing's founding level in metres; `None` is the project's.
    Founding(Option<f64>),
    /// A footing's bottom mesh along B and along L; `None` takes its reinforcement off.
    FootingBottom(Option<[structural::record::FootingMesh; 2]>),
    /// A footing's top mesh; `None` is none.
    FootingTop(Option<[structural::record::FootingMesh; 2]>),
    /// The cover under a footing's bottom mesh, mm.
    FootingCover(f64),
    /// The shape of a footing's mesh bars.
    FootingShape(structural::record::FootingBarShape),
    /// The bar diameter of a footing's perimeter tie, mm; `None` is no perimeter tie.
    FootingTie(Option<f64>),
    /// Whether a footing's perimeter tie is cut in two bars when it is longer than a stock bar.
    FootingTieSplit(bool),
    /// A footing's whole reinforcement at once (the footing types window); `None` takes it off.
    FootingBars(Option<structural::record::FootingBars>),
}

impl StructEdit<'_> {
    /// The row the value belongs to, for messages.
    fn row(self) -> &'static str {
        match self {
            Self::Angle(_) => "Angle",
            Self::Width(_) => "Width",
            Self::Depth(_) => "Depth",
            Self::Upper(_) => "Upper height",
            Self::Thickness(_) => "Thickness",
            Self::Topping(_) => "Topping",
            Self::Band(_) => "Band",
            Self::State(_) => "State",
            Self::Kind(_) => "Kind",
            Self::Slab(_) => "Slab type",
            Self::RibName(_) => "Rib type",
            Self::RibWidth(_) => "Rib width",
            Self::RibReinforcement(_) => "Rib reinforcement",
            Self::Level(_) | Self::LevelAt(..) => "Level",
            Self::Rebar(_) | Self::BeamRebar(_) => "Reinforcement",
            Self::PcProjection(_) => "PC projection",
            Self::PcThickness(_) => "PC thickness",
            Self::FootingName(_) => "Footing name",
            Self::Founding(_) => "Founding level",
            Self::FootingBottom(_) => "Bottom mesh",
            Self::FootingTop(_) => "Top mesh",
            Self::FootingCover(_) => "Bottom cover",
            Self::FootingShape(_) => "Bar shape",
            Self::FootingTie(_) => "Perimeter tie",
            Self::FootingTieSplit(_) => "Perimeter tie in two bars",
            Self::FootingBars(_) => "Footing reinforcement",
        }
    }

    fn refusal(self) -> String {
        format!("The {} setting does not apply to this object.", self.row())
    }

    /// What is said when no selected object takes the value. A rib's width and
    /// reinforcement belong to a rib type, which a slab has once it is named.
    fn nothing_takes(self) -> String {
        match self {
            Self::RibWidth(_) | Self::RibReinforcement(_) => format!(
                "None of the selected slabs has a rib type: name the rib type before its {}.",
                self.row().to_lowercase()
            ),
            Self::FootingTop(_) | Self::FootingCover(_) | Self::FootingShape(_) | Self::FootingTie(_) => format!(
                "None of the selected footings has a bottom mesh: give it before its {}.",
                self.row().to_lowercase()
            ),
            Self::FootingTieSplit(_) => {
                "None of the selected footings has a perimeter tie: give its diameter before its two bars option."
                    .to_owned()
            }
            _ => format!("None of the selected objects has a {} setting.", self.row()),
        }
    }

    /// Whether this value can be set on `record`.
    fn applies_to(self, record: &StructRecord) -> bool {
        self.apply(&mut record.clone()).is_ok()
    }

    /// Set the value on `record`. Pieces and objects of another kind refuse.
    fn apply(self, record: &mut StructRecord) -> Result<(), String> {
        let StructRecord::Object(kind) = record else {
            return Err(self.refusal());
        };
        let applied = match (self, kind) {
            (Self::Angle(_), StructKind::Column { .. }) => true,
            // A footing's B is its width, its L the other side, its depth the thickness.
            (Self::Width(value), StructKind::Footing { width_cm, .. }) => {
                *width_cm = value;
                true
            }
            (Self::Depth(value), StructKind::Footing { length_cm, .. }) => {
                *length_cm = value;
                true
            }
            (Self::Thickness(value), StructKind::Footing { depth_cm, .. }) => {
                *depth_cm = value;
                true
            }
            (
                Self::PcProjection(value),
                StructKind::Footing {
                    pc_projection_cm, ..
                },
            ) => {
                *pc_projection_cm = value;
                true
            }
            (
                Self::PcThickness(value),
                StructKind::Footing {
                    pc_thickness_cm, ..
                },
            ) => {
                *pc_thickness_cm = value;
                true
            }
            (Self::FootingName(typed), StructKind::Footing { name, .. }) => {
                *name = typed.trim().to_owned();
                true
            }
            (Self::Founding(metres), StructKind::Footing { founding_m, .. }) => {
                *founding_m = metres;
                true
            }
            // A bottom mesh gives the footing its reinforcement (the default cover, no top mesh);
            // an empty one takes it off. The top mesh and the cover belong to a reinforcement.
            (Self::FootingBottom(meshes), StructKind::Footing { bars, .. }) => {
                *bars = match (meshes, *bars) {
                    (None, _) => None,
                    (Some(bottom), Some(old)) => Some(structural::record::FootingBars { bottom, ..old }),
                    (Some(bottom), None) => Some(structural::record::FootingBars {
                        bottom,
                        top: None,
                        cover_mm: structural::record::DEFAULT_FOOTING_COVER_MM,
                        shape: structural::record::FootingBarShape::Auto,
                        tie_mm: None,
                        tie_split: false,
                    }),
                };
                true
            }
            (Self::FootingTop(meshes), StructKind::Footing { bars: Some(bars), .. }) => {
                bars.top = meshes;
                true
            }
            (Self::FootingCover(cover), StructKind::Footing { bars: Some(bars), .. }) => {
                bars.cover_mm = cover;
                true
            }
            (Self::FootingShape(shape), StructKind::Footing { bars: Some(bars), .. }) => {
                bars.shape = shape;
                true
            }
            (Self::FootingTie(tie), StructKind::Footing { bars: Some(bars), .. }) => {
                bars.tie_mm = tie;
                // The option to cut the tie in two bars means nothing without a tie.
                bars.tie_split &= tie.is_some();
                true
            }
            (Self::FootingTieSplit(split), StructKind::Footing { bars: Some(bars), .. }) if bars.tie_mm.is_some() => {
                bars.tie_split = split;
                true
            }
            (Self::FootingBars(new), StructKind::Footing { bars, .. }) => {
                *bars = new;
                true
            }
            (
                Self::Width(value),
                StructKind::Column { width_cm, .. } | StructKind::Beam { width_cm, .. },
            ) => {
                *width_cm = value;
                true
            }
            (
                Self::Depth(value),
                StructKind::Column { depth_cm, .. } | StructKind::Beam { depth_cm, .. },
            ) => {
                *depth_cm = value;
                true
            }
            (
                Self::Upper(value),
                StructKind::Beam {
                    kind: BeamKind::Inverted,
                    upper_cm,
                    ..
                },
            ) => {
                *upper_cm = value;
                true
            }
            (
                Self::Thickness(value),
                StructKind::Slab { thickness_cm, .. } | StructKind::Wall { thickness_cm, .. },
            ) => {
                *thickness_cm = value;
                true
            }
            (
                Self::State(state),
                StructKind::Column { state: current, .. } | StructKind::Wall { state: current, .. },
            ) => {
                *current = state;
                true
            }
            (Self::Band(value), StructKind::Slab { band_cm, .. }) => {
                *band_cm = value;
                true
            }
            // Only a hollow slab has a topping; a solid or flat slab takes no edit of it.
            (
                Self::Topping(value),
                StructKind::Slab {
                    slab_type,
                    topping_cm,
                    ..
                },
            ) if slab_type.is_hollow() => {
                *topping_cm = value;
                true
            }
            (
                Self::Kind(kind),
                StructKind::Beam {
                    kind: current,
                    depth_cm,
                    upper_cm,
                    ..
                },
            ) => {
                *current = kind;
                // An inverted beam with no upper height takes the default one (at most
                // its depth); any other kind has none.
                if kind != BeamKind::Inverted {
                    *upper_cm = 0.0;
                } else if *upper_cm == 0.0 {
                    *upper_cm = structural::DEFAULT_INVERTED_UPPER_CM.min(*depth_cm);
                }
                true
            }
            (
                Self::Slab(slab_type),
                StructKind::Slab {
                    slab_type: current, ..
                },
            ) => {
                *current = slab_type;
                true
            }
            (Self::RibName(typed), StructKind::Slab { rib, .. }) => {
                let name = typed.trim();
                if name.is_empty() {
                    // No name is no rib type: the slab is plain again.
                    *rib = None;
                } else if name.chars().any(char::is_control) {
                    return Err("The rib type must be printable text.".to_owned());
                } else if name.chars().count() > MAX_RIB_NAME_CHARS {
                    return Err(format!(
                        "The rib type is at most {MAX_RIB_NAME_CHARS} characters (got {}).",
                        name.chars().count()
                    ));
                } else {
                    // A slab that gets its first rib type takes the default width and
                    // no reinforcement, which the next two rows then set.
                    rib.get_or_insert_with(|| RibSpec {
                        name: String::new(),
                        width_cm: DEFAULT_RIB_WIDTH_CM,
                        reinforcement: String::new(),
                    })
                    .name = name.to_owned();
                }
                true
            }
            (Self::RibWidth(value), StructKind::Slab { rib: Some(rib), .. }) => {
                rib.width_cm = value;
                true
            }
            (Self::RibReinforcement(typed), StructKind::Slab { rib: Some(rib), .. }) => {
                let text = typed.trim();
                if text.chars().any(char::is_control) {
                    return Err("The rib reinforcement must be printable text.".to_owned());
                }
                if text.len() > MAX_RIB_TEXT_BYTES {
                    return Err(format!(
                        "The rib reinforcement is at most {MAX_RIB_TEXT_BYTES} bytes of text (got {}).",
                        text.len()
                    ));
                }
                rib.reinforcement = text.to_owned();
                true
            }
            (Self::Level(cm), StructKind::Slab { level, .. }) => {
                let spot = level.map_or(MarkSpot::Centre, |level| level.spot);
                *level = Some(SlabLevel { cm, spot });
                true
            }
            (Self::LevelAt(cm, spot), StructKind::Slab { level, .. }) => {
                *level = Some(SlabLevel { cm, spot });
                true
            }
            (Self::Rebar(bars), StructKind::Column { rebar, .. }) => {
                *rebar = bars;
                true
            }
            (Self::BeamRebar(bars), StructKind::Beam { rebar, .. }) => {
                *rebar = bars;
                true
            }
            _ => false,
        };
        if applied {
            Ok(())
        } else {
            Err(self.refusal())
        }
    }
}

/// A typed size in centimetres as a number, read by the one number reader of the
/// prompts ([`structural::units::parse_number`]): an expression is evaluated, a decimal
/// comma and Arabic-Indic digits are read, so a row takes what the COLUMN and BEAM
/// prompts take. Whether it is a valid size (1 to 1000 cm in whole 0.1 cm, a wall at
/// least 1 cm) depends on the object that takes it, so the record of each target judges
/// it ([`StructRecord::normalized`]) before anything is written: a wall thickness below
/// a centimetre gets the thin-wall message WALL gives, a slab thickness the 1 to 1000 cm
/// one.
fn parse_size(typed: &str) -> Result<f64, String> {
    structural::units::parse_number(typed)
        .ok_or_else(|| format!("\"{}\" is not a number.", typed.trim()))
}

/// A typed founding level in metres (a comma for the decimal point and a trailing `m` are
/// accepted): nothing typed is the project's founding level (`None`). Whether the number is a
/// valid level is judged by the record (`checked_founding`) before anything is written.
fn parse_founding(typed: &str) -> Result<Option<f64>, String> {
    let trimmed = typed.trim();
    let digits = trimmed.strip_suffix(['m', 'M']).unwrap_or(trimmed).trim();
    if digits.is_empty() {
        return Ok(None);
    }
    structural::units::parse_number(digits).map(Some).ok_or_else(|| {
        format!("The founding level must be a number of metres (got \"{trimmed}\").")
    })
}

/// A footing's cover typed in mm (`75`, `75mm`); checked with the reinforcement.
fn parse_cover(typed: &str) -> Result<f64, String> {
    structural::record::FootingBars::parse_cover(typed)
}

/// The rib type a slab record carries with a name: its thickness and rib type.
fn named_rib_of(record: &StructRecord) -> Option<(f64, RibSpec)> {
    match record {
        StructRecord::Object(StructKind::Slab {
            thickness_cm,
            rib: Some(rib),
            ..
        }) if !rib.name.trim().is_empty() => Some((*thickness_cm, rib.clone())),
        _ => None,
    }
}

/// Every hollow slab (X, Y or XY) of `edited` whose rib type is missing or has a blank
/// name is given the automatic one (`slab::automatic_rib`), so a hollow slab is never
/// left without a name: a solid or flat slab changed to a hollow type, a blank name
/// typed on a hollow slab, an old hollow slab with no rib type. `edited` holds each
/// target with the record the edit gave it, in target order. The rib types `existing`
/// are the named ones of the drawing's other slab records (never pieces, never a
/// target: a target's drawing record is the one the edit replaces), and of the other
/// targets' edited records, so the slabs of one edit are named from what they are
/// after it, not from what they were. A name given to a slab counts for the slabs
/// named after it. A solid or flat slab and a slab that has its name are left as they
/// are.
fn name_hollow_ribs(scene: &crate::scene::Scene, edited: &mut [(Handle, StructRecord)]) {
    let in_drawing: Vec<(f64, RibSpec)> =
        structural::record_entities_in(scene, scene.block_edit_block)
            .into_iter()
            .filter(|entity| {
                let handle = entity.common().handle;
                !edited.iter().any(|(target, _)| *target == handle)
            })
            .filter_map(|entity| {
                match StructRecord::from_xdata(&entity.common().extended_data) {
                    Ok(Some(record)) => named_rib_of(&record),
                    _ => None,
                }
            })
            .collect();
    for index in 0..edited.len() {
        let StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            rib,
            ..
        }) = &edited[index].1
        else {
            continue;
        };
        if !matches!(
            slab_type,
            SlabType::HollowX | SlabType::HollowY | SlabType::HollowXY
        ) || rib.as_ref().is_some_and(|rib| !rib.name.trim().is_empty())
        {
            continue;
        }
        let thickness_cm = *thickness_cm;
        let mut existing = in_drawing.clone();
        existing.extend(
            edited
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .filter_map(|(_, (_, record))| named_rib_of(record)),
        );
        let given = crate::modules::structure::slab::automatic_rib(
            thickness_cm,
            existing.iter().map(|(thickness_cm, rib)| (*thickness_cm, rib)),
        );
        if let StructRecord::Object(StructKind::Slab { rib, .. }) = &mut edited[index].1 {
            *rib = Some(given);
        }
    }
}

/// The record the edit gives every target on `handles`: each target's drawing record
/// with `edit` applied, then the hollow slabs left without a rib type name named
/// ([`name_hollow_ribs`]) from the whole set. Nothing is written.
fn edited_records(
    scene: &crate::scene::Scene,
    handles: &[Handle],
    edit: StructEdit<'_>,
) -> Result<Vec<(Handle, StructRecord)>, String> {
    let doc = &scene.document;
    let mut edited = Vec::with_capacity(handles.len());
    for &handle in handles {
        let mut record = StructRecord::read(doc, handle)
            .map_err(|error| error.to_string())?
            .ok_or_else(|| "The object has no structural record.".to_owned())?;
        edit.apply(&mut record)?;
        edited.push((handle, record));
    }
    name_hollow_ribs(scene, &mut edited);
    retype_footings(scene, &mut edited);
    Ok(edited)
}

/// The edited footings whose type changed take their new type's name ([`footing::retyped_name`]):
/// a footing's type is its sizes, PC base and reinforcement, as a column's is its section and bars.
fn retype_footings(scene: &crate::scene::Scene, edited: &mut [(Handle, StructRecord)]) {
    use crate::modules::structure::footing::{self, KnownFooting};
    let known_of = |record: &StructRecord| match record {
        StructRecord::Object(kind) => KnownFooting::of(kind),
        StructRecord::Piece { .. } => None,
    };
    if !edited.iter().any(|(_, record)| known_of(record).is_some()) {
        return;
    }
    let left: Vec<KnownFooting> = footing::footings(&scene.document)
        .iter()
        .filter(|(handle, _, _)| !edited.iter().any(|(target, _)| target == handle))
        .filter_map(|(_, kind, _)| KnownFooting::of(kind))
        .collect();
    for index in 0..edited.len() {
        let Some(me) = known_of(&edited[index].1) else {
            continue;
        };
        let mut known = left.clone();
        known.extend(
            edited
                .iter()
                .enumerate()
                .filter(|(other, _)| *other != index)
                .filter_map(|(_, (_, record))| known_of(record)),
        );
        if let Some(new_name) = footing::retyped_name(&me, &left, &known) {
            if let StructRecord::Object(StructKind::Footing { name, .. }) = &mut edited[index].1 {
                *name = new_name;
            }
        }
    }
}

/// The change `edit` gives the object on `handle`, whose edited and named `record`
/// ([`edited_records`]) is planned against the drawing: the record, its layer and the
/// geometry it regenerates. Nothing is written. The record is validated and its sizes
/// snapped to their tenths first, so the layer, the stored size and the regenerated
/// geometry all come from the same size.
fn plan_edit(
    scene: &crate::scene::Scene,
    handle: Handle,
    edit: StructEdit<'_>,
    record: StructRecord,
) -> Result<structural::RecordChange, String> {
    let record = record.normalized().map_err(|error| error.to_string())?;
    let mut change = structural::plan_record_change(scene, handle, &record)
        .map_err(|error| error.to_string())?;
    if let StructEdit::Angle(angle) = edit {
        if !angle.is_finite() {
            return Err(format!(
                "Angle must be a number of degrees (got \"{angle}\")."
            ));
        }
        for (target, entity) in &mut change.regenerated {
            if *target == handle {
                if let codec::EntityType::Insert(insert) = entity {
                    insert.rotation = angle.to_radians();
                }
            }
        }
    }
    Ok(change)
}

/// Whether the model-space text `handle` is a plan label of another office that a column or
/// beam type of `catalogue` now carries. Its mark is the mark the type shows (its name when it
/// has one, else its prefix and number): a named type's own prefix and number are shown
/// nowhere, so a label that writes them names no type. A column type's label is read by
/// [`structural::plan_text::Label::names_type`]. A beam type's
/// ([`structural::plan_text::Label::names_beam_type`]) also says nothing of another kind and
/// writes the section, when it writes one, as the type's width then depth in that order. A label
/// that says anything the type does not is kept.
fn labels_a_type(
    catalogue: &structural::marks::Marks,
    document: &codec::CadDocument,
    handle: Handle,
) -> bool {
    let Some(text) = structural::plan_read::found_text(document, handle) else {
        return false;
    };
    let Ok(label) = structural::plan_text::parse_label(text.reading()) else {
        return false;
    };
    catalogue.entries().iter().any(|entry| {
        let prefix = entry.key.prefix;
        if prefix.is_column() {
            label.names_type(&entry.key_text(), [entry.key.a_mm, entry.key.b_mm])
        } else {
            !prefix.is_wall() && label.names_beam_type(&entry.key_text(), &entry.key)
        }
    })
}

/// The Structure tab's Options panel for the selected objects, in selection order.
/// A piece stands for its parent, and an object is counted once. A column shows its
/// insert's angle. Values the objects do not share are `None`, and objects of more
/// than one kind give `Mixed`. `read` gives an object's record and, for a block
/// reference, its rotation in radians; an object it cannot give hides the panel, as
/// does a panel with no row to draw.
pub(crate) fn selection_panel(
    selected: impl IntoIterator<Item = Handle>,
    mut read: impl FnMut(Handle) -> Option<(StructRecord, Option<f64>)>,
) -> Option<crate::modules::structure::ribbon::StructurePanel> {
    use crate::modules::structure::ribbon::{StructureField, StructureKind, StructurePanel};
    let mut handles = Vec::new();
    let mut panels = Vec::new();
    for handle in selected {
        #[cfg(test)]
        crate::app::update::STRUCTURE_RIBBON_WORK.with(|count| count.set(count.get() + 1));
        let mut handle = handle;
        let (mut record, mut rotation) = read(handle)?;
        if let StructRecord::Piece { parent, .. } = record {
            handle = parent;
            (record, rotation) = read(handle)?;
        }
        let StructRecord::Object(kind) = record else {
            continue;
        };
        if handles.contains(&handle) {
            continue;
        }
        handles.push(handle);
        let mut panel = StructurePanel::of(&kind)?;
        if panel.kind == StructureKind::Column {
            if let Some(rotation) = rotation.filter(|rotation| rotation.is_finite()) {
                // The ribbon shows and compares angles at 1e-6 degrees.
                panel.angle = Some((rotation.to_degrees() * 1e6).round() / 1e6);
            }
        }
        panels.push(panel);
    }
    let mut panels = panels.into_iter();
    let mut common = panels.next()?;
    for panel in panels {
        if panel.kind != common.kind {
            common.kind = StructureKind::Mixed;
        }
        for kind in panel.kinds {
            if !common.kinds.contains(&kind) {
                common.kinds.push(kind);
            }
        }
        macro_rules! shared {
            ($($field:ident),+) => {$(
                if common.$field != panel.$field {
                    common.$field = None;
                }
            )+};
        }
        common.hollow &= panel.hollow;
        shared!(
            width,
            depth,
            angle,
            thickness,
            topping,
            band,
            upper,
            state,
            beam_kind,
            slab_type,
            rib_name,
            rib_width,
            rib_reinforcement,
            level,
            pc_projection,
            pc_thickness,
            name,
            founding,
            footing_bottom,
            footing_top,
            footing_cover,
            footing_shape,
            footing_tie,
            footing_tie_split
        );
    }
    if ![
        StructureField::Width,
        StructureField::Depth,
        StructureField::Angle,
        StructureField::Thickness,
        StructureField::Topping,
        StructureField::Band,
        StructureField::Upper,
        StructureField::RibName,
        StructureField::RibWidth,
        StructureField::RibReinforcement,
        StructureField::Level,
    ]
    .into_iter()
    .any(|field| common.has_field(field))
        && !common.has_state()
    {
        return None;
    }
    common.handles = handles;
    Some(common)
}

impl OpenCADStudio {
    pub(in crate::app) fn structural_ribbon_panel(
        &mut self,
    ) -> Option<crate::modules::structure::ribbon::StructurePanel> {
        let tab = self.tabs.get_mut(self.active_tab)?;
        if tab.is_start || tab.active_cmd.is_some() {
            return None;
        }
        tab.scene.refresh_structural_record_index(&[]);
        // A plain entity hides Options. Test the index before ordering or
        // decoding a potentially large non-structural selection.
        if tab
            .scene
            .selected
            .iter()
            .any(|handle| !tab.scene.structural_record_handles.contains(handle))
        {
            return None;
        }
        let doc = &tab.scene.document;
        selection_panel(tab.scene.selected_handles_in_order(), |handle| {
            let record = StructRecord::read(doc, handle).ok()??;
            let rotation = match doc.get_entity(handle) {
                Some(codec::EntityType::Insert(insert)) => Some(insert.rotation),
                _ => None,
            };
            Some((record, rotation))
        })
    }

    /// The selection's Options panel when it draws `control`'s row. Otherwise the
    /// message `apply_structural_edit_targets` gives for a row the selection lacks.
    /// The panel is the one the update after a selection change gives the ribbon,
    /// and the rows are the ones `options()` in `ui/ribbon/structure_tab.rs` draws.
    pub(in crate::app) fn structure_selection_panel_for(
        &mut self,
        control: &crate::modules::structure::ribbon::StructureControl,
    ) -> Result<crate::modules::structure::ribbon::StructurePanel, String> {
        use crate::modules::structure::ribbon::{StructureControl, StructureField, StructureKind};
        let row = match control {
            StructureControl::Field(field, _) => match field {
                StructureField::Width => StructEdit::Width(0.0),
                StructureField::Depth => StructEdit::Depth(0.0),
                StructureField::Angle => StructEdit::Angle(0.0),
                StructureField::Thickness => StructEdit::Thickness(0.0),
                StructureField::Topping => StructEdit::Topping(0.0),
                StructureField::Band => StructEdit::Band(0.0),
                StructureField::Upper => StructEdit::Upper(0.0),
                StructureField::RibName => StructEdit::RibName(""),
                StructureField::RibWidth => StructEdit::RibWidth(0.0),
                StructureField::RibReinforcement => StructEdit::RibReinforcement(""),
                StructureField::Level => StructEdit::Level(0.0),
                StructureField::PcProjection => StructEdit::PcProjection(0.0),
                StructureField::PcThickness => StructEdit::PcThickness(0.0),
                StructureField::FootingName => StructEdit::FootingName(""),
                StructureField::Founding => StructEdit::Founding(None),
                StructureField::FootingBottom => StructEdit::FootingBottom(None),
                StructureField::FootingTop => StructEdit::FootingTop(None),
                StructureField::FootingCover => StructEdit::FootingCover(0.0),
                StructureField::FootingShape => {
                    StructEdit::FootingShape(structural::record::FootingBarShape::Auto)
                }
                StructureField::FootingTie => StructEdit::FootingTie(None),
                StructureField::FootingTieSplit => StructEdit::FootingTieSplit(false),
            }
            .row(),
            StructureControl::State(state) => StructEdit::State(*state).row(),
            StructureControl::BasePoint(_) => "BasePoint",
            StructureControl::Kind(kind) => StructEdit::Kind(*kind).row(),
            StructureControl::Type(kind) => StructEdit::Slab(*kind).row(),
            StructureControl::Justify(_) => "Justify",
        };
        self.structural_ribbon_panel()
            .filter(|panel| match control {
                StructureControl::Field(field, _) => panel.has_field(*field),
                StructureControl::State(_) => panel.has_state(),
                StructureControl::BasePoint(_) => {
                    panel.creating && panel.kind == StructureKind::Column
                }
                StructureControl::Kind(_) => {
                    !panel.has_state() && panel.kind == StructureKind::Beam
                }
                StructureControl::Type(_) => {
                    !panel.has_state() && panel.kind == StructureKind::Slab
                }
                StructureControl::Justify(_) => {
                    panel.creating && matches!(panel.kind, StructureKind::Beam | StructureKind::Wall)
                }
            })
            .ok_or_else(|| format!("None of the selected objects has a {row} setting."))
    }

    pub(in crate::app) fn on_structure_selection_control(
        &mut self,
        control: crate::modules::structure::ribbon::StructureControl,
    ) {
        use crate::modules::structure::ribbon::StructureControl;
        let Some(panel) = self.ribbon.structure_panel().cloned() else {
            return;
        };
        if panel.creating || self.tabs[self.active_tab].active_cmd.is_some() {
            return;
        }
        // The typed text of a rib row is kept here while the edit borrows it.
        let typed_text: String;
        let edit = match control {
            StructureControl::Field(field, typed) => match field.property() {
                Some("struct_rib_name") => {
                    typed_text = typed;
                    Ok(StructEdit::RibName(&typed_text))
                }
                Some("struct_rib_reinforcement") => {
                    typed_text = typed;
                    Ok(StructEdit::RibReinforcement(&typed_text))
                }
                Some("struct_level") => crate::modules::structure::level::parse_level(&typed)
                    .map(StructEdit::Level),
                Some("struct_footing_name") => {
                    typed_text = typed;
                    Ok(StructEdit::FootingName(&typed_text))
                }
                Some("struct_founding") => parse_founding(&typed).map(StructEdit::Founding),
                Some("struct_footing_bottom") => {
                    structural::record::FootingBars::parse_meshes(&typed).map(StructEdit::FootingBottom)
                }
                Some("struct_footing_top") => {
                    structural::record::FootingBars::parse_meshes(&typed).map(StructEdit::FootingTop)
                }
                Some("struct_footing_cover") => parse_cover(&typed).map(StructEdit::FootingCover),
                Some("struct_footing_shape") => {
                    structural::record::FootingBarShape::parse(&typed).map(StructEdit::FootingShape)
                }
                Some("struct_footing_tie") => {
                    structural::record::FootingBars::parse_tie(&typed).map(StructEdit::FootingTie)
                }
                Some("struct_footing_tie_split") => {
                    structural::record::FootingBars::parse_tie_split(&typed).map(StructEdit::FootingTieSplit)
                }
                property => {
                    let make: fn(f64) -> StructEdit<'static> = match property {
                        Some("struct_width") => StructEdit::Width,
                        Some("struct_depth") => StructEdit::Depth,
                        Some("struct_thickness") => StructEdit::Thickness,
                        Some("struct_topping") => StructEdit::Topping,
                        Some("struct_band") => StructEdit::Band,
                        Some("struct_upper") => StructEdit::Upper,
                        Some("struct_angle") => StructEdit::Angle,
                        Some("struct_rib_width") => StructEdit::RibWidth,
                        Some("struct_pc_projection") => StructEdit::PcProjection,
                        Some("struct_pc_thickness") => StructEdit::PcThickness,
                        _ => return,
                    };
                    parse_size(&typed).map(make)
                }
            },
            StructureControl::State(state) => Ok(StructEdit::State(state)),
            StructureControl::BasePoint(_) => return,
            StructureControl::Kind(kind) => Ok(StructEdit::Kind(kind)),
            StructureControl::Justify(_) => return,
            StructureControl::Type(kind) => Ok(StructEdit::Slab(kind)),
        };
        let i = self.active_tab;
        if let Err(message) =
            edit.and_then(|edit| self.apply_structural_edit_targets(i, edit, panel.handles))
        {
            self.command_line.push_error(&message);
        }
        self.refresh_properties();
    }

    /// Commit a typed row (Width, Depth, Thickness, Band, Angle, and the rib type's
    /// name, width and reinforcement). Returns false, doing nothing, when `field`
    /// is not one of those rows.
    pub(crate) fn on_structural_text_commit(&mut self, field: &'static str) -> bool {
        // A size row takes a number; the rib type's name and reinforcement take the
        // text as typed.
        let size: Option<fn(f64) -> StructEdit<'static>> = match field {
            "struct_width" => Some(StructEdit::Width),
            "struct_depth" => Some(StructEdit::Depth),
            "struct_thickness" => Some(StructEdit::Thickness),
            "struct_topping" => Some(StructEdit::Topping),
            "struct_band" => Some(StructEdit::Band),
            "struct_upper" => Some(StructEdit::Upper),
            "struct_angle" => Some(StructEdit::Angle),
            "struct_rib_width" => Some(StructEdit::RibWidth),
            "struct_level" => Some(StructEdit::Level),
            "struct_pc_projection" => Some(StructEdit::PcProjection),
            "struct_pc_thickness" => Some(StructEdit::PcThickness),
            "struct_rib_name" | "struct_rib_reinforcement" | "struct_footing_name"
            | "struct_founding" | "struct_footing_bottom" | "struct_footing_top"
            | "struct_footing_cover" | "struct_footing_shape" | "struct_footing_tie"
            | "struct_footing_tie_split" => None,
            _ => return false,
        };
        // A level is a signed number of metres; every other size row is a size in cm.
        let parse: fn(&str) -> Result<f64, String> = if field == "struct_level" {
            crate::modules::structure::level::parse_level
        } else {
            parse_size
        };
        let i = self.active_tab;
        self.tabs[i].properties.active_field = None;
        if let Some(typed) = self.tabs[i]
            .properties
            .edit_buf
            .remove(&FieldKey::Geom(field))
        {
            let result = match size {
                Some(make) => {
                    parse(&typed).and_then(|value| self.apply_structural_edit(i, make(value)))
                }
                None if field == "struct_founding" => parse_founding(&typed)
                    .and_then(|metres| self.apply_structural_edit(i, StructEdit::Founding(metres))),
                None if field == "struct_footing_bottom" => {
                    structural::record::FootingBars::parse_meshes(&typed)
                        .and_then(|meshes| self.apply_structural_edit(i, StructEdit::FootingBottom(meshes)))
                }
                None if field == "struct_footing_top" => {
                    structural::record::FootingBars::parse_meshes(&typed)
                        .and_then(|meshes| self.apply_structural_edit(i, StructEdit::FootingTop(meshes)))
                }
                None if field == "struct_footing_cover" => parse_cover(&typed)
                    .and_then(|cover| self.apply_structural_edit(i, StructEdit::FootingCover(cover))),
                None if field == "struct_footing_shape" => {
                    structural::record::FootingBarShape::parse(&typed)
                        .and_then(|shape| self.apply_structural_edit(i, StructEdit::FootingShape(shape)))
                }
                None if field == "struct_footing_tie" => {
                    structural::record::FootingBars::parse_tie(&typed)
                        .and_then(|tie| self.apply_structural_edit(i, StructEdit::FootingTie(tie)))
                }
                None if field == "struct_footing_tie_split" => {
                    structural::record::FootingBars::parse_tie_split(&typed)
                        .and_then(|split| self.apply_structural_edit(i, StructEdit::FootingTieSplit(split)))
                }
                None => {
                    let edit = match field {
                        "struct_rib_name" => StructEdit::RibName(&typed),
                        "struct_footing_name" => StructEdit::FootingName(&typed),
                        _ => StructEdit::RibReinforcement(&typed),
                    };
                    self.apply_structural_edit(i, edit)
                }
            };
            if let Err(message) = result {
                self.command_line.push_error(&message);
            }
        }
        self.refresh_properties();
        true
    }

    /// Choose a structural row's value (State, Kind, Slab type). Returns false,
    /// doing nothing, when `field` is not one of those rows.
    pub(crate) fn on_structural_choice(&mut self, field: &'static str, value: &str) -> bool {
        let edit = match field {
            "struct_state" => ColumnState::from_label(value).map(StructEdit::State),
            "struct_beam_kind" => BeamKind::from_label(value).map(StructEdit::Kind),
            "struct_slab_type" => SlabType::from_label(value).map(StructEdit::Slab),
            "struct_footing_tie_split" => {
                structural::record::FootingBars::parse_tie_split(value).ok().map(StructEdit::FootingTieSplit)
            }
            _ => return false,
        };
        let i = self.active_tab;
        self.tabs[i].properties.edit_choice_open = false;
        let result = match edit {
            Some(edit) => self.apply_structural_edit(i, edit),
            None => Err(format!("\"{value}\" is not an option for this row.")),
        };
        if let Err(message) = result {
            self.command_line.push_error(&message);
        }
        self.refresh_properties();
        true
    }

    /// STRLEVEL: sets the level of `slabs` to `cm` (0 takes it off) with its mark at `spot`, as
    /// one undo step, by the same path as the Level row.
    pub(in crate::app) fn apply_slab_level(
        &mut self,
        i: usize,
        slabs: Vec<Handle>,
        cm: f64,
        spot: MarkSpot,
    ) -> Result<(), String> {
        self.apply_structural_edit_targets(i, StructEdit::LevelAt(cm, spot), slabs)
    }

    /// STRFOOTCOMBINE: combines the footings among `selected` into one (see
    /// [`crate::modules::structure::footing_combine`]) as ONE undo step: the surviving footing
    /// is moved, resized and renamed and its pieces regenerated about its new outline, the others
    /// are erased, and the follow pass (inside the same step) takes the orphaned pieces away and
    /// redraws the merged PC outline. Nothing is changed, and no undo step recorded, when the
    /// footings cannot be combined or the drawing refuses a write. Returns the new name and how
    /// many footings were combined.
    pub(in crate::app) fn apply_footing_combine(
        &mut self,
        i: usize,
        selected: Vec<Handle>,
    ) -> Result<(String, usize), String> {
        use crate::modules::structure::footing_combine;
        // Document-level edits can add pieces without a scene bump.
        self.tabs[i].scene.structural_records_known = false;
        self.tabs[i].scene.refresh_structural_record_index(&[]);
        let combined = footing_combine::plan(&self.tabs[i].scene, &selected)?;
        self.apply_combined_footing(i, combined, "STRFOOTCOMBINE", "Combine Footings")
    }

    /// STRFOOTSTRIP: one strip footing under the columns among `selected` (see
    /// [`crate::modules::structure::footing_combine::strip_plan`]), as ONE undo step. The footings
    /// under those columns become the strip (the lowest handle is resized, the others erased, as
    /// COMBINE does); with none under them the strip is a new footing. Returns its name and how many
    /// columns it carries.
    pub(in crate::app) fn apply_footing_strip(
        &mut self,
        i: usize,
        selected: Vec<Handle>,
    ) -> Result<(String, usize), String> {
        use crate::modules::structure::{footing, footing_combine, slab::Units};
        self.tabs[i].scene.structural_records_known = false;
        self.tabs[i].scene.refresh_structural_record_index(&[]);
        let settings = self.tabs[i].footing_settings.clone();
        let strip = footing_combine::strip_plan(&self.tabs[i].scene, &selected, &settings)?;
        let columns = strip.columns;
        if let Some((&survivor, erased)) = strip.replaced.split_first() {
            let combined = footing_combine::Combined {
                survivor,
                erased: erased.to_vec(),
                kind: strip.kind,
                frame: strip.frame,
                notices: strip.notices,
            };
            return self
                .apply_combined_footing(i, combined, "STRFOOTSTRIP", "Strip Footing")
                .map(|(name, _)| (name, columns));
        }
        let name = match &strip.kind {
            StructKind::Footing { name, .. } => name.clone(),
            _ => String::new(),
        };
        let doc = &self.tabs[i].scene.document;
        let units = Units::of(doc).map_err(|error| error.to_string())?;
        let commit = footing::footing_commit(units, strip.frame, strip.kind, footing::project_founding(doc))
            .map_err(|error| error.to_string())?;
        self.commit_structural(vec![commit], &[])?;
        self.tabs[i].scene.structural_follow_notices.extend(strip.notices);
        Ok((name, columns))
    }

    /// Makes `combined` so as ONE undo step: its survivor moved, resized and renamed with its
    /// pieces regenerated, the others erased, the follow pass inside the same step. `verb` names the
    /// command in the refusals, `label` the undo step.
    fn apply_combined_footing(
        &mut self,
        i: usize,
        combined: crate::modules::structure::footing_combine::Combined,
        verb: &str,
        label: &str,
    ) -> Result<(String, usize), String> {
        use crate::modules::structure::{column, footing, slab::Units};
        let scene = &self.tabs[i].scene;
        for handle in std::iter::once(combined.survivor).chain(combined.erased.iter().copied()) {
            if scene.is_layer_locked(handle) {
                return Err(format!(
                    "{verb}: footing {} is on a locked layer; nothing was changed.",
                    structural::model::tag(handle)
                ));
            }
        }
        let doc = &scene.document;
        let units = Units::of(doc).map_err(|error| error.to_string())?;
        let built = footing::build(
            units,
            combined.frame,
            &combined.kind,
            footing::project_founding(doc),
        )
        .map_err(|error| error.to_string())?;
        let Some(codec::EntityType::LwPolyline(poly)) = doc.get_entity(combined.survivor) else {
            return Err(format!("{verb}: the footing is no longer in the drawing."));
        };
        let mut moved = poly.clone();
        moved.vertices = built.outline.vertices;
        moved.is_closed = true;
        let record = StructRecord::Object(combined.kind.clone());
        let name = match &combined.kind {
            StructKind::Footing { name, .. } => name.clone(),
            _ => String::new(),
        };
        let count = 1 + combined.erased.len();
        let (survivor, erased) = (combined.survivor, combined.erased.clone());
        let mut touched = vec![survivor];
        touched.extend(erased.iter().copied());
        for handle in touched.clone() {
            touched.extend(column::pieces_of(scene, handle));
        }
        let mut notices = combined.notices;
        let active = self.tabs[i].scene.structural_follow_active;
        self.tabs[i].scene.structural_follow_active = true;
        let applied = self.try_apply_property_op(i, label, &touched, |app| {
            let scene = &mut app.tabs[i].scene;
            scene.update_entities_checked(vec![codec::EntityType::LwPolyline(moved)])?;
            let change = structural::plan_record_change(&*scene, survivor, &record)
                .map_err(|error| error.to_string())?;
            let reports = structural::apply_record_changes(scene, vec![(survivor, change)])
                .map_err(|error| error.to_string())?;
            for (_, report) in reports {
                notices.extend(report.notices);
            }
            scene.erase_entities(&erased);
            scene.structural_follow_active = active;
            if !active {
                let mut changed = vec![(survivor, crate::scene::ChangeKind::Modified)];
                changed.extend(
                    erased
                        .iter()
                        .map(|handle| (*handle, crate::scene::ChangeKind::Removed)),
                );
                scene.refresh_structural_dependents_after_pieces(&changed);
                if let Some(message) = scene.take_structural_follow_refusal() {
                    let _ = scene.take_structural_follow_notices();
                    let _ = scene.take_parametric_solve_notice();
                    return Err(message);
                }
            }
            scene.structural_follow_active = true;
            Ok::<(), String>(())
        });
        self.tabs[i].scene.structural_follow_active = active;
        applied?;
        // Notices wait for history to accept the edit.
        self.tabs[i].scene.structural_follow_notices.extend(notices);
        Ok((name, count))
    }

    /// The footing picture of the palette: sets the projection `side` (left, right, bottom, top in
    /// the footing's axes, [`crate::modules::structure::footing::PROJECTION_SIDES`]) of the one
    /// footing among `selected` to `cm`, from the faces of the columns it carries to its edge, as
    /// one undo step. Only that edge moves (B or L grows or shrinks by the difference, in tenths of
    /// a cm) and the footing's pieces are regenerated about the new outline; 0 is flush with the
    /// column face, a neighbour footing on that side. Drafting: no ACI 318-25 or ECP 203-2025
    /// clause applies.
    pub(in crate::app) fn apply_footing_projection(
        &mut self,
        i: usize,
        selected: Vec<Handle>,
        side: usize,
        cm: f64,
    ) -> Result<(), String> {
        use crate::modules::structure::{column, footing, footing_combine, slab::Units};
        use crate::structural::record::checked_size;
        use crate::structural::StructError;
        let text = |error: StructError| error.to_string();
        self.tabs[i].scene.structural_records_known = false;
        self.tabs[i].scene.refresh_structural_record_index(&[]);
        let scene = &self.tabs[i].scene;
        let handle = match footing_combine::footings_of(scene, &selected)[..] {
            [handle] => handle,
            [] => return Err("Projection: select a footing.".to_owned()),
            _ => return Err("Projection: select one footing.".to_owned()),
        };
        if side >= footing::PROJECTION_SIDES.len() || !cm.is_finite() || cm < 0.0 {
            return Err("Projection: a projection is 0 cm (flush with the column face, a neighbour footing) or more.".to_owned());
        }
        let tag = structural::model::tag(handle);
        if scene.is_layer_locked(handle) {
            return Err(format!("Projection: footing {tag} is on a locked layer; nothing was changed."));
        }
        let doc = &scene.document;
        let units = Units::of(doc).map_err(text)?;
        let (Some(codec::EntityType::LwPolyline(poly)), Ok(Some(StructRecord::Object(kind)))) =
            (doc.get_entity(handle), StructRecord::read(doc, handle))
        else {
            return Err(format!("Projection: footing {tag} is not in the drawing."));
        };
        let StructKind::Footing { width_cm, length_cm, ref polygon, .. } = kind else {
            return Err(format!("Projection: {tag} is not a footing."));
        };
        if polygon.is_some() {
            return Err(format!(
                "Projection: footing {tag} has an outline that is not a rectangle (an L or another shape): its outline is its shape, a projection is set on a rectangular footing."
            ));
        }
        let frame = footing::frame_of(poly)
            .ok_or_else(|| format!("Projection: footing {tag} is not a closed rectangle."))?;
        // `side` is the side of the palette's picture, which stands as the footing does in the
        // drawing: the footing's own side under it.
        let side = footing::VIEW_TO_FOOTING[footing::view_quarter(frame.along)][side];
        let (b, l) = (units.cm(width_cm).map_err(text)?, units.cm(length_cm).map_err(text)?);
        let corners = column::outline_about(frame.centre, frame.along, b, l);
        let columns: Vec<Vec<glam::DVec2>> = column::column_instances(doc)
            .map_err(text)?
            .into_iter()
            .filter(|instance| {
                let centre = instance.corners.iter().copied().sum::<glam::DVec2>() / 4.0;
                footing::rectangle_contains(&corners, centre, 0.0)
            })
            .map(|instance| instance.corners.to_vec())
            .collect();
        let now = footing::projections(frame.centre, frame.along, b, l, &columns).ok_or_else(|| {
            format!("Projection: footing {tag} carries no column (no column centre is inside it); set its B and L instead.")
        })?;
        // The edge moves out (or in) by the difference, in tenths of a cm, so B and L stay sizes.
        let grow_cm = ((cm - units.to_cm(now[side]).map_err(text)?) * 10.0).round() / 10.0;
        let (new_b, new_l) = if side < 2 { (width_cm + grow_cm, length_cm) } else { (width_cm, length_cm + grow_cm) };
        let new_b = checked_size("Footing B", new_b).map_err(text)?;
        let new_l = checked_size("Footing L", new_l).map_err(text)?;
        let value = now[side] + units.cm(grow_cm).map_err(text)?;
        let (centre, _, _) = footing::with_projection(frame.centre, frame.along, b, l, now, side, value);
        let mut kind = kind;
        if let StructKind::Footing { width_cm, length_cm, .. } = &mut kind {
            (*width_cm, *length_cm) = (new_b, new_l);
        }
        let moved_frame = footing::Frame { centre, ..frame };
        let built = footing::build(units, moved_frame, &kind, footing::project_founding(doc)).map_err(text)?;
        let mut moved = poly.clone();
        moved.vertices = built.outline.vertices;
        moved.is_closed = true;
        let record = StructRecord::Object(kind);
        let mut touched = vec![handle];
        touched.extend(column::pieces_of(scene, handle));
        let mut notices: Vec<String> = Vec::new();
        let active = self.tabs[i].scene.structural_follow_active;
        self.tabs[i].scene.structural_follow_active = true;
        let applied = self.try_apply_property_op(i, "Footing Projection", &touched, |app| {
            let scene = &mut app.tabs[i].scene;
            scene.update_entities_checked(vec![codec::EntityType::LwPolyline(moved)])?;
            let change = structural::plan_record_change(&*scene, handle, &record)
                .map_err(|error| error.to_string())?;
            let reports = structural::apply_record_changes(scene, vec![(handle, change)])
                .map_err(|error| error.to_string())?;
            for (_, report) in reports {
                notices.extend(report.notices);
            }
            scene.structural_follow_active = active;
            if !active {
                scene.refresh_structural_dependents_after_pieces(&[(handle, crate::scene::ChangeKind::Modified)]);
                if let Some(message) = scene.take_structural_follow_refusal() {
                    let _ = scene.take_structural_follow_notices();
                    let _ = scene.take_parametric_solve_notice();
                    return Err(message);
                }
            }
            scene.structural_follow_active = true;
            Ok::<(), String>(())
        });
        self.tabs[i].scene.structural_follow_active = active;
        applied?;
        self.tabs[i].scene.structural_follow_notices.extend(notices);
        Ok(())
    }

    /// STRCOLREBAR: sets the reinforcement of `columns` to `bars` (`None` takes it off), as one
    /// undo step, by the same path as the sizes. A column type is its section and its
    /// reinforcement, so before the columns are written the freed-number rule runs: a type of
    /// one section that no column has any more passes its mark to the new type of that
    /// section that replaces it ([`structural::marks::Marks::carry_freed`]), so setting or changing the bars on every
    /// column of a mark keeps the mark.
    pub(in crate::app) fn apply_column_rebar(
        &mut self,
        i: usize,
        columns: Vec<Handle>,
        bars: Option<structural::rebar::ColumnBars>,
    ) -> Result<(), String> {
        self.apply_structural_edit_targets(i, StructEdit::Rebar(bars), columns)
    }

    /// Sets the reinforcement of `beams` to `bars` (`None` takes it off), as one undo step, by
    /// the same path as the column bars (Read Schedule, the beam types editor). A beam type is
    /// its section, kind and reinforcement, so the freed-number rule runs as for columns: bars
    /// set on every beam of a mark keep the mark.
    pub(in crate::app) fn apply_beam_rebar(
        &mut self,
        i: usize,
        beams: Vec<Handle>,
        bars: Option<structural::rebar::BeamBars>,
    ) -> Result<(), String> {
        self.apply_structural_edit_targets(i, StructEdit::BeamRebar(bars), beams)
    }

    /// Sets the whole reinforcement of `footings` (bottom and top mesh, cover, bar shape) to
    /// `bars` (`None` takes it off), as one undo step, by the same path as the Properties
    /// fields (the footing types window). A footing type is one name, so every footing of the
    /// type is written with the same value.
    pub(in crate::app) fn apply_footing_bars(
        &mut self,
        i: usize,
        footings: Vec<Handle>,
        bars: Option<structural::record::FootingBars>,
    ) -> Result<(), String> {
        self.apply_structural_edit_targets(i, StructEdit::FootingBars(bars), footings)
    }

    /// Names the column and beam types of `names` (the types windows, Read Schedule): the type
    /// each column or beam has takes the name (numbered first when it has none yet); an empty
    /// name takes it off. The names are one mapping ([`Self::name_types`]), so two types may swap
    /// names, and one refused name changes nothing.
    pub(in crate::app) fn name_column_types(
        &mut self,
        i: usize,
        names: &[(Handle, String)],
    ) -> Result<(), String> {
        let document = &self.tabs[i].scene.document;
        let mut keyed = Vec::with_capacity(names.len());
        for (handle, name) in names {
            let key = match StructRecord::read(document, *handle) {
                Ok(Some(StructRecord::Object(
                    kind @ (StructKind::Column { .. } | StructKind::Beam { .. }),
                ))) => structural::marks::MarkKey::of(&kind),
                _ => None,
            }
            .ok_or_else(|| {
                format!("{} is not a column or a beam.", structural::model::tag(*handle))
            })?;
            keyed.push((key, (!name.trim().is_empty()).then(|| name.clone())));
        }
        self.name_types(i, &keyed)
    }

    /// Names the types of `names` as one mapping: each type takes its mark first (numbered
    /// when it has none yet), then every name is set at once ([`structural::marks::Marks::set_names`]),
    /// so C1 and C2 may swap; `None` takes a type's name off. The catalogue is written once,
    /// after every name is taken, and the labels on the plan are rewritten with it as STRNUMBER
    /// does; one refused name changes nothing.
    pub(in crate::app) fn name_types(
        &mut self,
        i: usize,
        names: &[(structural::marks::MarkKey, Option<String>)],
    ) -> Result<(), String> {
        if names.is_empty() {
            return Ok(());
        }
        let catalogue = self.named_catalogue(i, names)?;
        let beams_on = catalogue.labels_on();
        structural::marks::write(&mut self.tabs[i].scene.document, &catalogue)?;
        let scene = &mut self.tabs[i].scene;
        crate::modules::structure::labels::plan_refresh(scene, beams_on)
            .and_then(|plans| structural::apply_labels(scene, plans))
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// Whether [`Self::name_types`] would take every name of `names`, with nothing changed.
    pub(in crate::app) fn check_type_names(
        &self,
        i: usize,
        names: &[(structural::marks::MarkKey, Option<String>)],
    ) -> Result<(), String> {
        self.named_catalogue(i, names).map(|_| ())
    }

    /// The drawing's catalogue as it is once the types of `names` are named: each takes its
    /// mark, then all the names are set as one mapping. Only the drawing's copy is read.
    fn named_catalogue(
        &self,
        i: usize,
        names: &[(structural::marks::MarkKey, Option<String>)],
    ) -> Result<structural::marks::Marks, String> {
        let mut catalogue =
            structural::marks::read(&self.tabs[i].scene.document)?.unwrap_or_default();
        for (key, _) in names {
            catalogue.mark_for(*key)?;
        }
        catalogue.set_names(names)?;
        Ok(catalogue)
    }

    /// Erases the plan labels of `handles` that the column and beam types now carry (Read
    /// Schedule), as one undo step. Each must be a label of another office that names a column
    /// or beam type of the catalogue ([`labels_a_type`]) on a layer that is not locked; one that
    /// is not refuses them all before anything is erased.
    pub(in crate::app) fn erase_type_labels(
        &mut self,
        i: usize,
        handles: &[Handle],
    ) -> Result<(), String> {
        let scene = &self.tabs[i].scene;
        let catalogue = structural::marks::read(&scene.document)?.unwrap_or_default();
        for &handle in handles {
            let tag = structural::model::tag(handle);
            if !labels_a_type(&catalogue, &scene.document, handle) {
                return Err(format!(
                    "{tag} is not a label of a column or beam type in this drawing: nothing was changed."
                ));
            }
            if scene.is_layer_locked(handle) {
                return Err(format!("{tag} is on a locked layer: nothing was changed."));
            }
        }
        self.try_apply_property_op(i, "Erase Labels", handles, |app| {
            let scene = &mut app.tabs[i].scene;
            scene.erase_entities(handles);
            // The erase skips an entity it cannot take without a word; one still here undoes
            // the step.
            match handles
                .iter()
                .find(|handle| scene.document.get_entity(**handle).is_some())
            {
                Some(kept) => Err(format!(
                    "{} could not be erased: nothing was changed.",
                    structural::model::tag(*kept)
                )),
                None => Ok(()),
            }
        })
    }

    /// Apply `edit` to the selected objects whose record takes it. Nothing is
    /// changed, and no undo step is recorded, when no selected object takes it.
    fn apply_structural_edit(&mut self, i: usize, edit: StructEdit<'_>) -> Result<(), String> {
        let handles = self.property_edit_targets(i);
        self.apply_structural_edit_targets(i, edit, handles)
    }

    /// The objects of `handles` that take `edit`, or the reason none does (a locked layer, a
    /// record that cannot be read, or nothing the edit applies to).
    fn structural_edit_targets(
        &self,
        i: usize,
        edit: StructEdit<'_>,
        handles: Vec<Handle>,
    ) -> Result<Vec<Handle>, String> {
        // A piece selected on its own (a slab's pick area, a rib hatch, a label) stands for the
        // object it belongs to: the panel shows the object's rows, so the edit goes to the object.
        let handles = {
            let doc = &self.tabs[i].scene.document;
            let mut resolved: Vec<Handle> = Vec::with_capacity(handles.len());
            for handle in handles {
                let target = match StructRecord::read(doc, handle) {
                    Ok(Some(StructRecord::Piece { parent, .. }))
                        if matches!(
                            StructRecord::read(doc, parent),
                            Ok(Some(StructRecord::Object(_)))
                        ) =>
                    {
                        parent
                    }
                    _ => handle,
                };
                if !resolved.contains(&target) {
                    resolved.push(target);
                }
            }
            resolved
        };
        for &handle in &handles {
            let scene = &self.tabs[i].scene;
            if scene.is_layer_locked(handle) {
                if let Some(entity) = scene.document.get_entity(handle) {
                    return Err(format!("Layer \"{}\" is locked.", entity.common().layer));
                }
            }
        }
        let mut unreadable: Option<String> = None;
        let targets: Vec<Handle> = {
            let doc = &self.tabs[i].scene.document;
            handles
                .into_iter()
                .filter(|&handle| match StructRecord::read(doc, handle) {
                    Ok(Some(record)) => edit.applies_to(&record),
                    // A record that cannot be read takes no edit; its reason is what
                    // the engineer needs when no other object takes it either.
                    Err(error) => {
                        unreadable.get_or_insert_with(|| error.to_string());
                        false
                    }
                    Ok(None) => false,
                })
                .collect()
        };
        if targets.is_empty() {
            return Err(unreadable.unwrap_or_else(|| edit.nothing_takes()));
        }
        Ok(targets)
    }

    /// Whether every set of columns could take its bars, with nothing changed: STRCOLREBAR
    /// checks all its sets before writing the first, so a refusal leaves the drawing as it was.
    pub(in crate::app) fn check_column_rebar(
        &self,
        i: usize,
        sets: &[(Vec<Handle>, Option<structural::rebar::ColumnBars>)],
    ) -> Result<(), String> {
        for (columns, bars) in sets {
            self.structural_edit_targets(i, StructEdit::Rebar(*bars), columns.clone())?;
        }
        Ok(())
    }

    /// Whether every set of beams could take its bars, with nothing changed: all the sets are
    /// checked before the first is written, so a refusal leaves the drawing as it was.
    pub(in crate::app) fn check_beam_rebar(
        &self,
        i: usize,
        sets: &[(Vec<Handle>, Option<structural::rebar::BeamBars>)],
    ) -> Result<(), String> {
        for (beams, bars) in sets {
            self.structural_edit_targets(i, StructEdit::BeamRebar(*bars), beams.clone())?;
        }
        Ok(())
    }

    fn apply_structural_edit_targets(
        &mut self,
        i: usize,
        edit: StructEdit<'_>,
        handles: Vec<Handle>,
    ) -> Result<(), String> {
        let targets = self.structural_edit_targets(i, edit, handles)?;
        // Document-level edits can add pieces without a scene bump.
        self.tabs[i].scene.structural_records_known = false;
        self.tabs[i].scene.refresh_structural_record_index(&[]);
        // Every target is planned before anything is written: a change the drawing
        // cannot take (no units, a column that is no longer a rectangle) refuses the
        // whole edit, with no change to the drawing and no undo step.
        let mut changes: Vec<(Handle, structural::RecordChange)> = Vec::new();
        // Every target takes the edit first, and the hollow slabs left without a rib
        // type name are named from the targets as they are after it.
        let edited = edited_records(&self.tabs[i].scene, &targets, edit)?;
        // The types the edited columns or beams become, for the freed-number rule.
        let replaced: std::collections::BTreeMap<Handle, structural::marks::MarkKey> =
            if matches!(edit, StructEdit::Rebar(_) | StructEdit::BeamRebar(_)) {
                edited
                    .iter()
                    .filter_map(|(handle, record)| match record {
                        StructRecord::Object(kind) => {
                            structural::marks::MarkKey::of(kind).map(|key| (*handle, key))
                        }
                        StructRecord::Piece { .. } => None,
                    })
                    .collect()
            } else {
                Default::default()
            };
        for (target, record) in edited {
            let change = plan_edit(&self.tabs[i].scene, target, edit, record)?;
            changes.push((target, change));
        }
        // A column's state hatch is redrawn with it, so its pieces are refreshed too.
        let mut refreshed = targets.clone();
        // A piece the engineer moved to another layer and locked there is theirs: the
        // edit leaves it where it is (neither erased nor rewritten) and says so.
        {
            let scene = &self.tabs[i].scene;
            for &target in &targets {
                refreshed.extend(crate::modules::structure::column::pieces_of(scene, target));
            }
        }
        // All targets are written, or none: a piece the drawing refuses takes back
        // what the earlier targets added, and the step is rolled back with no undo
        // step. The scene keeps its own caches and display right as it writes.
        let mut notices: Vec<String> = Vec::new();
        let active = self.tabs[i].scene.structural_follow_active;
        self.tabs[i].scene.structural_follow_active = true;
        let applied = self.try_apply_property_op(i, "Structural", &refreshed, |app| {
            if !replaced.is_empty() {
                // The catalogue is written first, so the staged records find the numbers.
                let document = &mut app.tabs[i].scene.document;
                if let Some(mut catalogue) = structural::marks::read(document)? {
                    let before = structural::marks::types_in(document)?;
                    let now = structural::marks::types_in_with(document, &replaced)?;
                    if catalogue.carry_freed(&before, &now) {
                        structural::marks::write(document, &catalogue)?;
                    }
                }
            }
            let reports = structural::apply_record_changes(&mut app.tabs[i].scene, changes)
                .map_err(|error| error.to_string())?;
            for (_, report) in reports {
                notices.extend(report.notices);
            }
            let scene = &mut app.tabs[i].scene;
            scene.structural_follow_active = active;
            if !active {
                let changed = targets
                    .iter()
                    .map(|handle| (*handle, crate::scene::ChangeKind::Modified))
                    .collect::<Vec<_>>();
                scene.refresh_structural_dependents_after_pieces(&changed);
                if let Some(message) = scene.take_structural_follow_refusal() {
                    let _ = scene.take_structural_follow_notices();
                    let _ = scene.take_parametric_solve_notice();
                    return Err(message);
                }
            }
            scene.structural_follow_active = true;
            Ok::<(), String>(())
        });
        self.tabs[i].scene.structural_follow_active = active;
        applied?;
        // Notices wait for history to accept the edit.
        self.tabs[i].scene.structural_follow_notices.extend(notices);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Message;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::EntityType;

    fn line_in(app: &mut OpenCADStudio) -> Handle {
        let mut line = Line::new();
        line.start = Vector3::ZERO;
        line.end = Vector3::new(1.0, 0.0, 0.0);
        app.commit_entity_handle(EntityType::Line(line))
            .expect("the line commits")
    }

    /// A 30 x 70 dropped beam on a line, its layer synced, selected in the
    /// Properties panel.
    fn beam_in(app: &mut OpenCADStudio) -> Handle {
        let handle = line_in(app);
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .write(&mut scene.document, handle)
        .expect("the beam is stored");
        structural::on_record_changed(scene, handle).expect("the beam syncs");
        app.tabs[i].scene.selected.insert(handle);
        app.tabs[i].properties.source_handles = vec![handle];
        handle
    }

    /// A 25 cm wall on a line, its layer synced, selected in the Properties panel.
    fn wall_in(app: &mut OpenCADStudio) -> Handle {
        let handle = line_in(app);
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Continuous,
        })
        .write(&mut scene.document, handle)
        .expect("the wall is stored");
        structural::on_record_changed(scene, handle).expect("the wall syncs");
        app.tabs[i].scene.selected.insert(handle);
        app.tabs[i].properties.source_handles = vec![handle];
        handle
    }

    /// A 30 x 70 column: a closed rectangle with its record, on its layer `STR COL`.
    fn column_in(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        if app.tabs[i].scene.document.header.insertion_units == 0 {
            app.tabs[i].scene.document.header.insertion_units = 6;
        }
        let handle = crate::modules::structure::column::test_support::draw(
            app,
            30.0,
            70.0,
            ColumnState::Continuous,
            glam::DVec3::new(0.15, 0.35, 0.0),
            0.0,
        );
        app.tabs[i].scene.selected.insert(handle);
        app.tabs[i].properties.source_handles = vec![handle];
        handle
    }

    fn record(app: &OpenCADStudio, handle: Handle) -> Option<StructRecord> {
        StructRecord::read(&app.tabs[app.active_tab].scene.document, handle)
            .ok()
            .flatten()
    }

    fn layer(app: &OpenCADStudio, handle: Handle) -> String {
        app.tabs[app.active_tab]
            .scene
            .document
            .get_entity(handle)
            .expect("the entity exists")
            .common()
            .layer
            .clone()
    }

    fn type_in(app: &mut OpenCADStudio, field: &'static str, text: &str) {
        let _ = app.update(Message::PropGeomInput {
            field,
            value: text.to_owned(),
        });
        let _ = app.update(Message::PropGeomCommit(field));
    }

    fn choose(app: &mut OpenCADStudio, field: &'static str, value: &str) {
        let _ = app.update(Message::PropGeomChoiceChanged {
            field,
            value: value.to_owned(),
        });
    }

    fn beam(width_cm: f64, depth_cm: f64, kind: BeamKind) -> Option<StructRecord> {
        Some(StructRecord::Object(StructKind::Beam {
            width_cm,
            depth_cm,
            kind,
            upper_cm: if kind == BeamKind::Inverted {
                structural::DEFAULT_INVERTED_UPPER_CM.min(depth_cm)
            } else {
                0.0
            },
            rebar: None,
        }))
    }

    #[test]
    fn a_structural_section_shows_the_record_rows() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        beam_in(&mut app);
        app.refresh_properties();
        let sections = &app.tabs[app.active_tab].properties.sections;
        let section = sections
            .iter()
            .find(|section| section.title == TITLE)
            .expect("a beam shows its Structural section");
        let row = |field: &str| {
            section
                .props
                .iter()
                .find(|property| property.field == field)
                .map(|property| property.value.clone())
        };
        assert_eq!(
            row("struct_width"),
            Some(PropValue::EditText("30".to_owned()))
        );
        assert_eq!(
            row("struct_depth"),
            Some(PropValue::EditText("70".to_owned()))
        );
        assert!(matches!(
            row("struct_beam_kind"),
            Some(PropValue::Choice { selected, .. }) if selected == "Dropped"
        ));
        assert_eq!(
            row("struct_layer"),
            Some(PropValue::ReadOnly("STR B 30x70".to_owned()))
        );
    }

    /// The Structural row `field` of the selected object, as the panel shows it.
    fn shown_row(app: &mut OpenCADStudio, field: &str) -> Option<PropValue> {
        app.refresh_properties();
        app.tabs[app.active_tab]
            .properties
            .sections
            .iter()
            .find(|section| section.title == TITLE)
            .and_then(|section| section.props.iter().find(|property| property.field == field))
            .map(|property| property.value.clone())
    }

    fn inverted(depth_cm: f64, upper_cm: f64) -> Option<StructRecord> {
        Some(StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm,
            kind: BeamKind::Inverted,
            upper_cm,
            rebar: None,
        }))
    }

    #[test]
    fn the_upper_height_row_is_shown_for_an_inverted_beam_only() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        beam_in(&mut app);
        assert_eq!(shown_row(&mut app, "struct_upper"), None);
        choose(&mut app, "struct_beam_kind", "Inverted");
        assert_eq!(
            shown_row(&mut app, "struct_upper"),
            Some(PropValue::EditText("50".to_owned()))
        );
        // All four kinds are choices.
        assert!(matches!(
            shown_row(&mut app, "struct_beam_kind"),
            Some(PropValue::Choice { selected, options })
                if selected == "Inverted"
                    && options == ["Dropped", "Hidden", "RibUnderWall", "Inverted", "Strap"]
        ));
        choose(&mut app, "struct_beam_kind", "RibUnderWall");
        assert_eq!(shown_row(&mut app, "struct_upper"), None);
    }

    #[test]
    fn changing_the_kind_to_inverted_sets_the_upper_height_and_away_clears_it() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        choose(&mut app, "struct_beam_kind", "Inverted");
        assert_eq!(record(&app, handle), inverted(70.0, 50.0));
        assert_eq!(layer(&app, handle), "STR IB 30x70");
        // The upper height the engineer typed is kept while the kind stays inverted.
        type_in(&mut app, "struct_upper", "40");
        assert_eq!(record(&app, handle), inverted(70.0, 40.0));
        choose(&mut app, "struct_beam_kind", "Hidden");
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::Hidden));
        choose(&mut app, "struct_beam_kind", "RibUnderWall");
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::RibUnderWall));
        assert_eq!(layer(&app, handle), "STR RIP 30x70");
        // A shallow beam takes at most its depth.
        type_in(&mut app, "struct_depth", "30");
        choose(&mut app, "struct_beam_kind", "Inverted");
        assert_eq!(record(&app, handle), inverted(30.0, 30.0));
    }

    #[test]
    fn an_upper_or_depth_edit_that_breaks_the_upper_height_is_refused() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        choose(&mut app, "struct_beam_kind", "Inverted");
        let before = record(&app, handle);

        type_in(&mut app, "struct_upper", "90");
        assert_eq!(record(&app, handle), before);
        assert!(app
            .command_line
            .history
            .iter()
            .any(|entry| entry.text.contains("Upper height 90 cm exceeds the depth 70 cm")));

        type_in(&mut app, "struct_depth", "40");
        assert_eq!(record(&app, handle), before);
        assert!(app
            .command_line
            .history
            .iter()
            .any(|entry| entry.text.contains("Upper height 50 cm exceeds the depth 40 cm")));

        type_in(&mut app, "struct_upper", "0");
        assert_eq!(record(&app, handle), before);

        type_in(&mut app, "struct_upper", "70");
        assert_eq!(record(&app, handle), inverted(70.0, 70.0));
    }

    #[test]
    fn an_upper_height_does_not_apply_to_another_kind_of_beam() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        let before = record(&app, handle);
        type_in(&mut app, "struct_upper", "40");
        assert_eq!(record(&app, handle), before);
    }

    #[test]
    fn an_unreadable_record_says_so_instead_of_showing_data() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = line_in(&mut app);
        let i = app.active_tab;
        crate::scene::view::dispatch::set_entity_xdata(
            &mut app.tabs[i].scene.document,
            handle,
            structural::APP_NAME,
            Some(vec![
                codec::xdata::XDataValue::String("STRUCTURAL_RECORD".to_owned()),
                codec::xdata::XDataValue::Integer16(structural::MAX_FORMAT_VERSION + 1),
            ]),
        );
        let section = section(
            &app.tabs[i]
                .scene
                .document
                .get_entity(handle)
                .unwrap()
                .common()
                .extended_data,
            "0",
        )
        .expect("the section is shown");
        assert_eq!(section.props.len(), 1);
        assert_eq!(section.props[0].field, "struct_status");
    }

    #[test]
    fn a_width_edit_updates_the_record_and_moves_the_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        type_in(&mut app, "struct_width", "40");
        assert_eq!(record(&app, handle), beam(40.0, 70.0, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 40x70");
    }

    #[test]
    fn an_expression_is_evaluated_in_a_size_edit() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        type_in(&mut app, "struct_depth", "35*2");
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30x70");
        type_in(&mut app, "struct_depth", "62.5");
        assert_eq!(record(&app, handle), beam(30.0, 62.5, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30x62.5");
        // A row reads a number as the prompts do: a decimal comma, Arabic-Indic digits and
        // the Arabic decimal point.
        type_in(&mut app, "struct_depth", "60,5");
        assert_eq!(record(&app, handle), beam(30.0, 60.5, BeamKind::Dropped));
        type_in(&mut app, "struct_width", "\u{0664}\u{0660}");
        type_in(&mut app, "struct_depth", "\u{0667}\u{0662}\u{066B}\u{0665}");
        assert_eq!(record(&app, handle), beam(40.0, 72.5, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 40x72.5");
    }

    #[test]
    fn an_invalid_edit_changes_nothing() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        let i = app.active_tab;
        let before_record = record(&app, handle);
        let before_layer = layer(&app, handle);
        let before_dirty = app.tabs[i].dirty;
        let before_undo = app.tabs[i].history.undo_stack.len();
        let before_revision = app.tabs[i].scene.entity_revision;
        let before_selection = app.tabs[i].properties.source_handles.clone();

        type_in(&mut app, "struct_width", "0");
        type_in(&mut app, "struct_width", "-4");
        type_in(&mut app, "struct_depth", "not a size");
        choose(&mut app, "struct_beam_kind", "Bogus");
        choose(&mut app, "struct_state", "Planted");

        assert_eq!(record(&app, handle), before_record);
        assert_eq!(layer(&app, handle), before_layer);
        assert_eq!(app.tabs[i].dirty, before_dirty, "dirty is unchanged");
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            before_undo,
            "no undo step is recorded"
        );
        assert_eq!(
            app.tabs[i].scene.entity_revision, before_revision,
            "the revision is unchanged"
        );
        assert_eq!(app.tabs[i].properties.source_handles, before_selection);
    }

    #[test]
    fn a_size_out_of_range_or_finer_than_a_tenth_is_refused_and_a_tenth_is_stored_as_typed() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        let i = app.active_tab;
        let before_record = record(&app, handle);
        let before_layer = layer(&app, handle);
        let before_undo = app.tabs[i].history.undo_stack.len();
        let before_revision = app.tabs[i].scene.entity_revision;

        for (typed, reason) in [
            ("0.9", "from 1 to 1000"),
            ("1e-7", "from 1 to 1000"),
            ("1001", "from 1 to 1000"),
            ("1e300", "from 1 to 1000"),
            ("30.04", "multiple of 0.1"),
            ("100/3", "multiple of 0.1"),
        ] {
            let errors = app.command_line.error_revision;
            type_in(&mut app, "struct_width", typed);
            assert_ne!(app.command_line.error_revision, errors, "{typed}: reported");
            let message = app.command_line.last_error.clone().unwrap_or_default();
            assert!(message.contains(reason), "{typed}: {message}");
            assert!(message.len() < 120, "a short message, not digits: {message}");
        }
        assert_eq!(record(&app, handle), before_record);
        assert_eq!(layer(&app, handle), before_layer);
        assert_eq!(app.tabs[i].history.undo_stack.len(), before_undo);
        assert_eq!(app.tabs[i].scene.entity_revision, before_revision);

        // A tenth is stored exactly as typed, and the layer name shows that size.
        type_in(&mut app, "struct_width", "30.1");
        assert_eq!(record(&app, handle), beam(30.1, 70.0, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30.1x70");
        // An expression that carries rounding noise is the tenth it means.
        type_in(&mut app, "struct_depth", "30.1+0.2");
        assert_eq!(record(&app, handle), beam(30.1, 30.3, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30.1x30.3");
    }

    #[test]
    fn a_stored_size_out_of_range_is_shown_with_its_field_and_is_not_used() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        let i = app.active_tab;
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .encode()
        .expect("the record encodes");
        values[3] = codec::xdata::XDataValue::Real(1.0e-7);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut app.tabs[i].scene.document,
            handle,
            structural::APP_NAME,
            Some(values),
        );
        let xdata = app.tabs[i]
            .scene
            .document
            .get_entity(handle)
            .unwrap()
            .common()
            .extended_data
            .clone();
        let shown = section(&xdata, "STR B 30x70").expect("the section is shown");
        assert_eq!(shown.props.len(), 1, "a status row and no edit rows");
        assert_eq!(shown.props[0].field, "struct_status");
        // The row names the field and the value, not "damaged or incomplete".
        assert!(
            matches!(
                &shown.props[0].value,
                PropValue::ReadOnly(text)
                    if text.contains("Width") && text.contains("1e-7") && !text.contains("damaged")
            ),
            "{:?}",
            shown.props[0].value
        );

        let layer_before = layer(&app, handle);
        type_in(&mut app, "struct_depth", "40");
        let message = app.command_line.last_error.clone().unwrap_or_default();
        assert!(
            message.contains("Width") && message.contains("1e-7"),
            "the edit says why the record is not used: {message}"
        );
        assert!(!message.contains("None of the selected"), "{message}");
        assert_eq!(layer(&app, handle), layer_before);
        assert_eq!(
            record(&app, handle),
            None,
            "nothing is read from the record"
        );
    }

    #[test]
    fn a_stored_size_off_the_tenth_step_is_shown_with_its_value() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        let i = app.active_tab;
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .encode()
        .expect("the record encodes");
        values[3] = codec::xdata::XDataValue::Real(25.25);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut app.tabs[i].scene.document,
            handle,
            structural::APP_NAME,
            Some(values),
        );
        app.refresh_properties();
        let section = app.tabs[i]
            .properties
            .sections
            .iter()
            .find(|section| section.title == TITLE)
            .expect("the Structural section is shown");
        assert!(
            section.props.iter().any(|property| matches!(
                &property.value,
                PropValue::ReadOnly(text) if text.starts_with("Width 25.25 cm is not a whole")
            )),
            "{:?}",
            section.props
        );
        type_in(&mut app, "struct_width", "30");
        let message = app.command_line.last_error.clone().unwrap_or_default();
        assert!(
            message.starts_with("Width 25.25 cm is not a whole"),
            "{message}"
        );
    }

    /// A closed rectangle that carries a slab record, with no pieces and no sync.
    fn slab_in(app: &mut OpenCADStudio) -> Handle {
        let mut poly = codec::entities::LwPolyline::new();
        for (x, y) in [(0.0, 0.0), (4.0, 0.0), (4.0, 4.0), (0.0, 4.0)] {
            poly.vertices
                .push(codec::entities::LwVertex::new(codec::types::Vector2::new(
                    x, y,
                )));
        }
        poly.is_closed = true;
        let handle = app
            .commit_entity_handle(EntityType::LwPolyline(poly))
            .expect("the slab commits");
        let i = app.active_tab;
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::Solid,
            thickness_cm: 15.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
        .write(&mut app.tabs[i].scene.document, handle)
        .expect("the slab is stored");
        app.tabs[i].scene.selected.insert(handle);
        app.tabs[i].properties.source_handles = vec![handle];
        handle
    }

    #[test]
    fn a_wall_thinner_than_a_centimetre_gets_the_thin_wall_message_a_slab_the_range_one() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let wall = wall_in(&mut app);
        let before = record(&app, wall);
        type_in(&mut app, "struct_thickness", "0.4");
        let message = app.command_line.last_error.clone().unwrap_or_default();
        assert_eq!(
            message,
            structural::StructError::ThinWall.to_string(),
            "the message WALL gives"
        );
        assert_eq!(record(&app, wall), before);
        assert_eq!(layer(&app, wall), "STR WALL 25");

        let mut app = OpenCADStudio::new_drawing_for_test();
        let slab = slab_in(&mut app);
        let before = record(&app, slab);
        type_in(&mut app, "struct_thickness", "0.4");
        let message = app.command_line.last_error.clone().unwrap_or_default();
        assert!(message.contains("from 1 to 1000"), "{message}");
        assert_eq!(record(&app, slab), before);
    }

    /// A 30 x 70 continuous column with its state hatch on `STR COL HATCH`, the way
    /// the COLUMN tool draws one. Returns the column and its hatch.
    fn column_with_hatch(app: &mut OpenCADStudio) -> (Handle, Handle) {
        let object = column_in(app);
        let hatch = crate::modules::structure::column::test_support::hatch(
            &app.tabs[app.active_tab].scene.document,
            object,
        )
        .0;
        (object, hatch)
    }

    /// Whether the hatch `handle` is a solid fill.
    fn is_solid(app: &OpenCADStudio, handle: Handle) -> bool {
        match app.tabs[app.active_tab].scene.document.get_entity(handle) {
            Some(EntityType::Hatch(hatch)) => hatch.is_solid,
            _ => panic!("{handle:?} is not a hatch in the drawing"),
        }
    }

    /// A copy of the piece `hatch` on `layer`, owned by `owner` when given.
    fn copy_piece(
        app: &mut OpenCADStudio,
        hatch: Handle,
        layer: &str,
        owner: Option<Handle>,
    ) -> Handle {
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let Some(EntityType::Hatch(source)) = scene.document.get_entity(hatch) else {
            panic!("the piece is a hatch");
        };
        let mut copy = source.clone();
        copy.common.handle = Handle::NULL;
        copy.common.layer = layer.to_owned();
        if let Some(owner) = owner {
            copy.common.owner_handle = owner;
        } else {
            copy.common.owner_handle = Handle::NULL;
        }
        scene.ensure_layer(layer);
        scene
            .document
            .add_entity(EntityType::Hatch(copy))
            .expect("the copy is added")
    }

    #[test]
    fn a_recordless_hatch_copy_on_a_locked_layer_survives_a_column_edit() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let (object, hatch) = column_with_hatch(&mut app);
        let copy = copy_piece(&mut app, hatch, "Engineer notes", None);
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("Engineer notes")
            .unwrap()
            .lock();
        let before = app.tabs[i].scene.document.get_entity(copy).unwrap().clone();
        choose(&mut app, "struct_state", "Planted");
        let (_, current) = crate::modules::structure::column::test_support::hatch(
            &app.tabs[i].scene.document,
            object,
        );
        assert!(current.is_solid);
        assert_eq!(app.tabs[i].scene.document.get_entity(copy), Some(&before));
        assert_eq!(record(&app, copy), None);
        assert_eq!(layer(&app, copy), "Engineer notes");
    }

    #[test]
    fn a_column_state_switch_uses_the_matching_definition_and_keeps_the_previous_definition() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let (object, hatch) = column_with_hatch(&mut app);
        let i = app.active_tab;
        app.tabs[i].scene.ensure_layer("Office hatch");
        app.tabs[i]
            .scene
            .document
            .get_entity_mut(hatch)
            .unwrap()
            .common_mut()
            .layer = "Office hatch".to_owned();
        let before = app.tabs[i]
            .scene
            .document
            .get_entity(hatch)
            .unwrap()
            .clone();
        choose(&mut app, "struct_state", "Planted");
        let (current, fill) = crate::modules::structure::column::test_support::hatch(
            &app.tabs[i].scene.document,
            object,
        );
        assert_ne!(current, hatch);
        assert!(fill.is_solid);
        assert_eq!(fill.common.layer, "STR COL HATCH");
        assert_eq!(app.tabs[i].scene.document.get_entity(hatch), Some(&before));
        assert!(
            crate::modules::structure::column::pieces_of(&app.tabs[i].scene, object).is_empty()
        );
    }

    #[test]
    fn another_blocks_recordless_hatch_is_untouched_by_a_column_edit() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let (object, hatch) = column_with_hatch(&mut app);
        let i = app.active_tab;
        let mut definition = codec::tables::BlockRecord::new("STALE");
        definition.handle = app.tabs[i].scene.document.allocate_handle();
        let owner = definition.handle;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(definition)
            .unwrap();
        let stale = copy_piece(&mut app, hatch, "STR COL HATCH", Some(owner));
        let before = app.tabs[i]
            .scene
            .document
            .get_entity(stale)
            .unwrap()
            .clone();
        choose(&mut app, "struct_state", "Planted");
        type_in(&mut app, "struct_width", "40");
        assert_eq!(
            record(&app, object),
            Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 70.0,
                state: ColumnState::Planted,
                rebar: None,
            }))
        );
        assert_eq!(app.tabs[i].scene.document.get_entity(stale), Some(&before));
        assert_eq!(record(&app, stale), None);
    }

    #[test]
    fn column_state_switches_definition_on_a_locked_hatch_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let (object, hatch) = column_with_hatch(&mut app);
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .get_mut("STR COL HATCH")
            .unwrap()
            .lock();
        choose(&mut app, "struct_state", "Planted");
        let (current, fill) = crate::modules::structure::column::test_support::hatch(
            &app.tabs[i].scene.document,
            object,
        );
        assert_ne!(current, hatch);
        assert!(fill.is_solid);
        assert_eq!(fill.common.layer, "STR COL HATCH");
        assert!(
            !is_solid(&app, hatch),
            "the old shared definition is retained"
        );
    }

    #[test]
    fn a_convert_that_rounded_a_rectangle_reports_it_and_undo_restores_the_original() {
        use crate::command::StepInput;
        let mut app = OpenCADStudio::new_drawing_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = 6;
        let corners = [
            glam::DVec2::new(0.0, 0.0),
            glam::DVec2::new(0.2997, 0.0),
            glam::DVec2::new(0.2997, 0.6004),
            glam::DVec2::new(0.0, 0.6004),
        ];
        let rectangle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(
            crate::modules::structure::column::closed_polyline(&corners, 0.0),
        ));
        let before = app.tabs[i]
            .scene
            .document
            .get_entity(rectangle)
            .unwrap()
            .clone();
        let _ = app.run_command_line("COLUMN");
        let _ = app.feed_command(StepInput::Text("CONVERT".to_owned()));
        let _ = app.feed_command(StepInput::SelectionComplete(vec![rectangle]));
        let _ = app.feed_command(StepInput::Enter);
        assert!(app.tabs[i].scene.document.get_entity(rectangle).is_none());
        let insert = app.tabs[i]
            .scene
            .document
            .model_space_entities()
            .find_map(|e| match e {
                EntityType::Insert(insert) => Some(insert.clone()),
                _ => None,
            })
            .unwrap();
        assert_eq!(insert.block_name, "STR COL 30x60 CONTINUOUS");
        assert_eq!(
            record(&app, insert.common.handle),
            Some(StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Continuous,
                rebar: None,
            }))
        );
        assert!(app
            .command_line
            .history
            .iter()
            .any(|entry| entry.text.contains("29.97x60.04 -> 30x60 cm")));
        let _ = app.update(Message::Undo);
        assert_eq!(
            app.tabs[i].scene.document.get_entity(rectangle),
            Some(&before)
        );
        assert!(app.tabs[i]
            .scene
            .document
            .get_entity(insert.common.handle)
            .is_none());
        assert_eq!(record(&app, rectangle), None);
    }

    #[test]
    fn a_wall_thickness_a_hair_under_a_centimetre_is_the_centimetre() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let wall = wall_in(&mut app);
        type_in(&mut app, "struct_thickness", "0.9999999999999999");
        assert_eq!(
            record(&app, wall),
            Some(StructRecord::Object(StructKind::Wall {
                thickness_cm: 1.0,
                state: ColumnState::Continuous,
            }))
        );
        assert_eq!(layer(&app, wall), "STR WALL 1");
    }

    #[test]
    fn undo_restores_the_record_and_its_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        choose(&mut app, "struct_beam_kind", "Hidden");
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::Hidden));
        assert_eq!(layer(&app, handle), "STR HB 30x70");

        let _ = app.update(Message::Undo);
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30x70");
    }

    #[test]
    fn a_column_state_edit_keeps_the_column_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = column_in(&mut app);
        choose(&mut app, "struct_state", "Planted");
        assert_eq!(
            record(&app, handle),
            Some(StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 70.0,
                state: ColumnState::Planted,
                rebar: None,
            }))
        );
        assert_eq!(layer(&app, handle), "STR COL");
    }

    #[test]
    fn a_wall_shows_its_thickness_and_its_thickness_edit_moves_the_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = wall_in(&mut app);
        app.refresh_properties();
        let sections = &app.tabs[app.active_tab].properties.sections;
        let section = sections
            .iter()
            .find(|section| section.title == TITLE)
            .expect("a wall shows its Structural section");
        assert!(section.props.iter().any(|property| {
            property.field == "struct_thickness"
                && property.value == PropValue::EditText("25".to_owned())
        }));
        assert_eq!(layer(&app, handle), "STR WALL 25");

        type_in(&mut app, "struct_thickness", "30");
        assert_eq!(
            record(&app, handle),
            Some(StructRecord::Object(StructKind::Wall {
                thickness_cm: 30.0,
                state: ColumnState::Continuous,
            }))
        );
        assert_eq!(layer(&app, handle), "STR WALL 30");

        type_in(&mut app, "struct_thickness", "0");
        assert_eq!(
            layer(&app, handle),
            "STR WALL 30",
            "an invalid thickness changes nothing"
        );
    }

    #[test]
    fn a_wall_state_is_chosen_in_properties_and_keeps_its_layer() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = wall_in(&mut app);
        app.refresh_properties();
        let section = app.tabs[app.active_tab]
            .properties
            .sections
            .iter()
            .find(|section| section.title == TITLE)
            .expect("a wall shows its Structural section");
        assert!(section.props.iter().any(|property| {
            property.field == "struct_state"
                && matches!(
                    &property.value,
                    PropValue::Choice { selected, .. } if selected == "Continuous"
                )
        }));

        choose(&mut app, "struct_state", "Rotated");
        assert_eq!(
            record(&app, handle),
            Some(StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Rotated,
            }))
        );
        assert_eq!(layer(&app, handle), "STR WALL 25");
    }

    #[test]
    fn a_wall_refuses_a_width_edit() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = wall_in(&mut app);
        type_in(&mut app, "struct_width", "40");
        assert_eq!(
            record(&app, handle),
            Some(StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Continuous,
            }))
        );
        assert_eq!(layer(&app, handle), "STR WALL 25");
    }

    #[test]
    fn a_row_that_does_not_apply_to_the_object_is_refused() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let handle = beam_in(&mut app);
        type_in(&mut app, "struct_thickness", "20");
        assert_eq!(record(&app, handle), beam(30.0, 70.0, BeamKind::Dropped));
        assert_eq!(layer(&app, handle), "STR B 30x70");
    }

    fn slab_kind(rib: Option<RibSpec>) -> StructKind {
        StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 25.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib,
            level: None,
        }
    }

    fn slab_with(rib: Option<RibSpec>) -> StructRecord {
        StructRecord::Object(slab_kind(rib))
    }

    fn rib(name: &str, width_cm: f64, reinforcement: &str) -> RibSpec {
        RibSpec {
            name: name.to_owned(),
            width_cm,
            reinforcement: reinforcement.to_owned(),
        }
    }

    /// The Structural rows a slab record shows: each row's field and value.
    fn slab_rows(rib: Option<RibSpec>) -> Vec<(&'static str, PropValue)> {
        let mut xdata = ExtendedData::new();
        slab_with(rib)
            .write_xdata(&mut xdata)
            .expect("the record is written");
        section(&xdata, "STR X-DIR")
            .expect("a slab shows its Structural section")
            .props
            .into_iter()
            .map(|property| (property.field, property.value))
            .collect()
    }

    #[test]
    fn a_slab_without_a_rib_type_shows_its_three_rib_rows_empty() {
        let rows = slab_rows(None);
        for field in [
            "struct_rib_name",
            "struct_rib_width",
            "struct_rib_reinforcement",
        ] {
            assert!(
                rows.contains(&(field, PropValue::EditText(String::new()))),
                "{field}: {rows:?}"
            );
        }
    }

    #[test]
    fn a_ribbed_slab_shows_its_rib_name_width_and_reinforcement_as_text_rows() {
        let rows = slab_rows(Some(rib("\u{639}1", 12.5, "2T12 + 1T10")));
        for (field, text) in [
            ("struct_rib_name", "\u{639}1"),
            ("struct_rib_width", "12.5"),
            ("struct_rib_reinforcement", "2T12 + 1T10"),
        ] {
            assert!(
                rows.contains(&(field, PropValue::EditText(text.to_owned()))),
                "{field}: {rows:?}"
            );
        }
    }

    #[test]
    fn naming_a_rib_type_gives_a_plain_slab_the_default_width_and_no_reinforcement() {
        let mut record = slab_with(None);
        StructEdit::RibName("  R1 ")
            .apply(&mut record)
            .expect("the name applies");
        assert_eq!(
            record,
            slab_with(Some(rib("R1", DEFAULT_RIB_WIDTH_CM, "")))
        );
        // Renaming keeps the width and the reinforcement.
        let mut record = slab_with(Some(rib("R1", 15.0, "2T12")));
        StructEdit::RibName("R2")
            .apply(&mut record)
            .expect("the name applies");
        assert_eq!(record, slab_with(Some(rib("R2", 15.0, "2T12"))));
    }

    #[test]
    fn an_empty_rib_name_takes_the_rib_type_off() {
        for empty in ["", "   "] {
            let mut record = slab_with(Some(rib("R1", 15.0, "2T12")));
            StructEdit::RibName(empty)
                .apply(&mut record)
                .expect("an empty name applies");
            assert_eq!(record, slab_with(None), "{empty:?}");
        }
    }

    #[test]
    fn the_rib_width_and_reinforcement_need_a_named_rib_type() {
        let mut plain = slab_with(None);
        assert!(StructEdit::RibWidth(12.0).apply(&mut plain).is_err());
        assert!(StructEdit::RibReinforcement("2T12")
            .apply(&mut plain)
            .is_err());
        assert_eq!(plain, slab_with(None));

        let mut ribbed = slab_with(Some(rib("R1", DEFAULT_RIB_WIDTH_CM, "")));
        StructEdit::RibWidth(15.0)
            .apply(&mut ribbed)
            .expect("the width applies");
        StructEdit::RibReinforcement(" 2T12 + 1T10 ")
            .apply(&mut ribbed)
            .expect("the reinforcement applies");
        assert_eq!(ribbed, slab_with(Some(rib("R1", 15.0, "2T12 + 1T10"))));
        // The reinforcement may be empty again.
        StructEdit::RibReinforcement("")
            .apply(&mut ribbed)
            .expect("an empty reinforcement applies");
        assert_eq!(ribbed, slab_with(Some(rib("R1", 15.0, ""))));
    }

    #[test]
    fn a_rib_name_too_long_or_not_printable_is_refused_and_changes_nothing() {
        let mut record = slab_with(None);
        let before = record.clone();
        let message = StructEdit::RibName("12345678901234567")
            .apply(&mut record)
            .expect_err("17 characters are too many");
        assert!(message.contains("at most 16"), "{message}");
        assert!(StructEdit::RibName("a\nb").apply(&mut record).is_err());
        assert_eq!(record, before);
        // The limit counts characters, not bytes: 16 Arabic letters are accepted.
        let sixteen = "\u{639}".repeat(16);
        StructEdit::RibName(&sixteen)
            .apply(&mut record)
            .expect("16 characters apply");

        let mut ribbed = slab_with(Some(rib("R1", 12.0, "")));
        let before = ribbed.clone();
        assert!(StructEdit::RibReinforcement("2T12\t+ 1T10")
            .apply(&mut ribbed)
            .is_err());
        let long = "T".repeat(MAX_RIB_TEXT_BYTES + 1);
        assert!(StructEdit::RibReinforcement(&long)
            .apply(&mut ribbed)
            .is_err());
        assert_eq!(ribbed, before);
    }

    #[test]
    fn a_rib_row_does_not_apply_to_a_beam() {
        let mut record = beam(30.0, 70.0, BeamKind::Dropped).expect("a beam record");
        assert!(StructEdit::RibName("R1").apply(&mut record).is_err());
        assert!(StructEdit::RibWidth(12.0).apply(&mut record).is_err());
        assert_eq!(record, beam(30.0, 70.0, BeamKind::Dropped).unwrap());
    }

    // ---- STRCOLREBAR: bars on picked columns, one undo step, the freed-number rule ----

    fn second_column_in(app: &mut OpenCADStudio) -> Handle {
        crate::modules::structure::column::test_support::draw(
            app,
            30.0,
            70.0,
            ColumnState::Continuous,
            glam::DVec3::new(3.15, 0.35, 0.0),
            0.0,
        )
    }

    fn bars() -> crate::structural::rebar::ColumnBars {
        crate::structural::rebar::tests::sample()
    }

    fn rebar_of(app: &OpenCADStudio, handle: Handle) -> Option<crate::structural::rebar::ColumnBars> {
        match record(app, handle) {
            Some(StructRecord::Object(StructKind::Column { rebar, .. })) => rebar,
            other => panic!("a column, found {other:?}"),
        }
    }

    fn beam_bars() -> crate::structural::rebar::BeamBars {
        crate::structural::rebar::tests::beam_sample()
    }

    fn beam_rebar_of(app: &OpenCADStudio, handle: Handle) -> Option<crate::structural::rebar::BeamBars> {
        match record(app, handle) {
            Some(StructRecord::Object(StructKind::Beam { rebar, .. })) => rebar,
            other => panic!("a beam, found {other:?}"),
        }
    }

    /// A 30 x 70 dropped beam drawn with BEAM from `from` to `to`, as typed, so it takes its
    /// mark as every drawn beam does.
    fn drawn_beam(app: &mut OpenCADStudio, from: &str, to: &str) -> Handle {
        let beams = |app: &OpenCADStudio| -> Vec<Handle> {
            app.tabs[app.active_tab]
                .scene
                .document
                .model_space_entities()
                .filter(|entity| {
                    matches!(
                        StructRecord::from_xdata(&entity.common().extended_data),
                        Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
                    )
                })
                .map(|entity| entity.common().handle)
                .collect()
        };
        let before = beams(app);
        for text in ["BEAM", "30x70", from, to, "", ""] {
            let _ = app.update(Message::CommandInput(text.to_owned()));
            let _ = app.update(Message::CommandSubmit);
        }
        beams(app)
            .into_iter()
            .find(|handle| !before.contains(handle))
            .expect("a new beam")
    }

    fn catalogue(app: &OpenCADStudio) -> Vec<(String, bool)> {
        crate::structural::marks::read(&app.tabs[app.active_tab].scene.document)
            .expect("readable")
            .map(|marks| {
                marks
                    .entries()
                    .iter()
                    .map(|entry| (entry.text(), entry.key.rebar.is_some()))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn bars_on_every_column_of_a_mark_keep_the_mark_and_undo_gives_everything_back() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let first = column_in(&mut app);
        let second = second_column_in(&mut app);
        assert_eq!(catalogue(&app), [("C1".to_owned(), false)]);

        let i = app.active_tab;
        app.apply_column_rebar(i, vec![first, second], Some(bars())).expect("both take the bars");
        assert_eq!(rebar_of(&app, first), Some(bars()));
        assert_eq!(rebar_of(&app, second), Some(bars()));
        assert_eq!(
            catalogue(&app),
            [("C1".to_owned(), true)],
            "the one type still has C1, and now it is the reinforced type"
        );

        let _ = app.update(Message::Undo);
        assert_eq!(rebar_of(&app, first), None);
        assert_eq!(rebar_of(&app, second), None);
        assert_eq!(catalogue(&app), [("C1".to_owned(), false)], "the catalogue went back with the records");

        // The same on the two beams of one mark.
        let first = drawn_beam(&mut app, "0,5", "6,5");
        let second = drawn_beam(&mut app, "0,8", "6,8");
        assert_eq!(catalogue(&app), [("C1".to_owned(), false), ("B1".to_owned(), false)]);
        app.apply_beam_rebar(i, vec![first, second], Some(beam_bars())).expect("both take the bars");
        assert_eq!(beam_rebar_of(&app, first), Some(beam_bars()));
        assert_eq!(beam_rebar_of(&app, second), Some(beam_bars()));
        assert_eq!(
            catalogue(&app),
            [("C1".to_owned(), false), ("B1".to_owned(), true)],
            "the one beam type still has B1, and now it is the reinforced type"
        );
        let _ = app.update(Message::Undo);
        assert_eq!(beam_rebar_of(&app, first), None);
        assert_eq!(beam_rebar_of(&app, second), None);
        assert_eq!(catalogue(&app), [("C1".to_owned(), false), ("B1".to_owned(), false)]);
    }

    #[test]
    fn bars_on_some_columns_leave_the_old_mark_and_give_the_new_type_the_next() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let first = column_in(&mut app);
        let second = second_column_in(&mut app);
        let i = app.active_tab;
        app.apply_column_rebar(i, vec![second], Some(bars())).expect("one takes the bars");
        assert_eq!(rebar_of(&app, first), None);
        assert_eq!(rebar_of(&app, second), Some(bars()));
        assert_eq!(catalogue(&app), [("C1".to_owned(), false), ("C2".to_owned(), true)]);
    }

    #[test]
    fn clearing_the_bars_of_every_column_of_a_mark_keeps_the_mark_on_the_plain_type() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let first = column_in(&mut app);
        let i = app.active_tab;
        app.apply_column_rebar(i, vec![first], Some(bars())).expect("bars");
        assert_eq!(catalogue(&app), [("C1".to_owned(), true)]);
        app.apply_column_rebar(i, vec![first], None).expect("cleared");
        assert_eq!(rebar_of(&app, first), None);
        // The edit emptied C1 (its one column is plain now): the plain type takes C1.
        assert_eq!(catalogue(&app), [("C1".to_owned(), false)]);
    }

    #[test]
    fn bars_are_refused_on_something_that_is_not_a_column_and_change_nothing() {
        let mut app = OpenCADStudio::new_drawing_for_test();
        let beam = beam_in(&mut app);
        let (before_record, before_catalogue) = (record(&app, beam), catalogue(&app));
        let i = app.active_tab;
        assert!(app.apply_column_rebar(i, vec![beam], Some(bars())).is_err());
        // Taking column bars off does not reach a beam's either.
        assert!(app.apply_column_rebar(i, vec![beam], None).is_err());
        assert_eq!(record(&app, beam), before_record);
        assert_eq!(catalogue(&app), before_catalogue);
        // Beam bars are refused on a column.
        let column = column_in(&mut app);
        let (before_record, before_catalogue) = (record(&app, column), catalogue(&app));
        assert!(app.apply_beam_rebar(i, vec![column], Some(beam_bars())).is_err());
        assert_eq!(record(&app, column), before_record);
        assert_eq!(catalogue(&app), before_catalogue);
    }
}
