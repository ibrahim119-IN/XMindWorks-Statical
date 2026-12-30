//! The Hatch Creation tab's model: the values HATCH and GRADIENT show, and the
//! keystrokes each control of the tab sends. A control sends exactly what its
//! command-line option takes, one line at a time: a keyword, a one-line form, a
//! prompt's answer, or Enter (an empty line). A click and a typed option therefore
//! run the same steps and make the same hatch.

use codec::entities::HatchStyleType;
use codec::types::Color;

use super::{
    ExtentsCorner, HatchCommand, HatchDrawOrder, HatchMode, OriginChoice, Step, COLOUR_NAMES,
};
use crate::t;

/// The pattern type the Type control picks. Custom is a `.pat` pattern on the search path.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HatchType {
    Pattern,
    Solid,
    Gradient,
    UserDefined,
    Custom,
}

impl HatchType {
    pub const ALL: [HatchType; 5] = [
        HatchType::Pattern,
        HatchType::Solid,
        HatchType::Gradient,
        HatchType::UserDefined,
        HatchType::Custom,
    ];

    pub fn label(self) -> String {
        match self {
            Self::Pattern => t!("Pattern").into_owned(),
            Self::Solid => t!("Solid").into_owned(),
            Self::Gradient => t!("Gradient").into_owned(),
            Self::UserDefined => t!("User defined").into_owned(),
            Self::Custom => t!("Custom").into_owned(),
        }
    }
}

/// The numbers the tab's text fields take.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HatchField {
    Transparency,
    Angle,
    Scale,
    Spacing,
    Gap,
}

/// The word a colour prompt answers with for `colour`: ByLayer, ByBlock or an index. A truecolour
/// has no answer at these prompts, so none is given.
pub fn colour_answer(colour: &Color) -> Option<String> {
    match colour {
        Color::ByLayer => Some("BYLAYER".to_string()),
        Color::ByBlock => Some("BYBLOCK".to_string()),
        Color::Index(index) => Some(index.to_string()),
        _ => None,
    }
}

/// The standard colours the colour dropdowns offer, by the words the colour prompts read.
pub const PANEL_COLOURS: [&str; 7] = COLOUR_NAMES;

/// A control of the Hatch Creation tab.
#[derive(Clone, Debug, PartialEq)]
pub enum HatchControl {
    PickPoints,
    SelectObjects,
    RemoveBoundaries,
    /// Enter: commits the picked regions, as Enter at the top prompt does.
    Close,
    /// A catalog pattern by name; its scale and angle stay as they are.
    Pattern(String),
    /// A gradient by its GR_ name: a gallery swatch while the Type is Gradient.
    GradientName(String),
    /// A gradient colour's answer: colour 1, or colour 2 (`second`), at its prompt.
    GradientColour { second: bool, answer: String },
    Type(HatchType),
    /// The hatch colour's answer: "." for use current, or a colour word.
    Colour(String),
    /// The background colour's answer: "." for none, or a colour word.
    Background(String),
    /// The layer's answer: "." for use current, or a layer name.
    Layer(String),
    /// A numeric field, with the text typed into it.
    Field(HatchField, String),
    OriginSet,
    OriginCurrent,
    OriginCorner(ExtentsCorner),
    /// Store as default origin: Yes or No, at its prompt.
    StoreOrigin(bool),
    Associative(bool),
    Annotative(bool),
    Separate(bool),
    IslandDetection(bool),
    IslandStyle(HatchStyleType),
    DrawOrder(HatchDrawOrder),
    /// Match properties: starts the Inherit prompt.
    Match,
    /// Double, for a user-defined pattern.
    UserDouble(bool),
    /// Recreate boundary: HATCHEDIT's B option, which rebuilds the boundary as a region or polyline.
    Recreate,
}

/// The values the Hatch Creation tab shows of the running HATCH or GRADIENT, each as
/// its prompt shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct HatchPanel {
    /// GRADIENT is running: the tab offers only its own options.
    pub gradient: bool,
    pub kind: HatchType,
    /// The catalog pattern a Pattern hatch uses (ANSI31 until one is chosen).
    pub pattern: String,
    /// The colour and background as the colour prompts answer: "." or a colour word.
    pub colour_word: String,
    pub background_word: String,
    pub colour: String,
    pub background: String,
    /// The gradient's colours while the Type is Gradient: colour 1, and colour 2 (`None` for a
    /// one-colour gradient). The colour and background rows show these instead of the hatch's.
    pub gradient_colours: Option<(Color, Option<Color>)>,
    pub transparency: String,
    /// The transparency "use current" takes, as the command holds it: ByLayer, ByBlock or a value.
    /// `None` when the command has its own value, which `transparency` then shows.
    pub transparency_default: Option<codec::types::Transparency>,
    /// The percentage "use current" shows: the value it takes, or the active layer's transparency
    /// for ByLayer. The app works it out, since it knows the layers; `None` when there is none.
    pub transparency_effective: Option<String>,
    pub angle: String,
    pub scale: String,
    pub spacing: String,
    pub double: bool,
    pub layer: String,
    /// The origin the next hatch takes, as its label.
    pub origin: String,
    /// Whether a point or corner waits for Store as default origin's answer.
    pub store_pending: bool,
    pub associative: bool,
    pub annotative: bool,
    pub gap: String,
    pub separate: bool,
    pub island_detection: bool,
    pub island_style: HatchStyleType,
    pub draw_order: HatchDrawOrder,
    /// The top prompt is waiting: the tab's controls act now.
    pub at_top: bool,
    /// The values are the Hatch Editor's, read from the selected hatches (not a running HATCH).
    pub editing: bool,
    /// The fields whose values differ across the selected hatches; they show as varying.
    pub varies: Vec<&'static str>,
}

/// The colour as the colour prompts answer it: "." for use current (or none), else
/// the standard colour's word.
fn colour_word(colour: &Option<Color>) -> String {
    match colour {
        None => ".".to_string(),
        Some(Color::Index(index)) => COLOUR_NAMES
            .get(usize::from(*index).wrapping_sub(1))
            .map(|name| name.to_string())
            .unwrap_or_else(|| index.to_string()),
        Some(other) => format!("{other:?}"),
    }
}

fn yes_no_word(on: bool) -> &'static str {
    if on {
        "Y"
    } else {
        "N"
    }
}

fn island_letter(style: HatchStyleType) -> &'static str {
    match style {
        HatchStyleType::Normal => "N",
        HatchStyleType::Outer => "O",
        HatchStyleType::Ignore => "I",
    }
}

fn draw_order_letter(order: HatchDrawOrder) -> &'static str {
    match order {
        HatchDrawOrder::NotAssigned => "N",
        HatchDrawOrder::SendToBack => "B",
        HatchDrawOrder::BringToFront => "F",
        HatchDrawOrder::BehindBoundary => "H",
        HatchDrawOrder::InFrontOfBoundary => "D",
    }
}

impl ExtentsCorner {
    /// The keyword letter the origin prompt takes for this corner.
    fn letter(self) -> &'static str {
        match self {
            Self::BottomLeft => "L",
            Self::BottomRight => "R",
            Self::TopRight => "I",
            Self::TopLeft => "E",
            Self::Center => "C",
        }
    }

    /// The corner's name in the Origin dropdown.
    pub(crate) fn label(self) -> String {
        match self {
            Self::BottomLeft => t!("Bottom left").into_owned(),
            Self::BottomRight => t!("Bottom right").into_owned(),
            Self::TopRight => t!("Top right").into_owned(),
            Self::TopLeft => t!("Top left").into_owned(),
            Self::Center => t!("Center").into_owned(),
        }
    }
}

/// Builds a keystroke list from lines that are keywords, values or "" (Enter).
macro_rules! keys {
    ($($key:expr),* $(,)?) => {
        vec![$(($key).to_string()),*]
    };
}

impl HatchCommand {
    /// Whether the top prompt is waiting, so the tab's controls act now.
    fn at_top(&self) -> bool {
        self.step == Step::Pick
            && self.mode == HatchMode::PickInside
            && !self.awaiting_selection
            && !self.inherit_pending
    }

    /// The custom pattern a Custom type starts from: the custom pattern in use, else the first
    /// custom pattern on the search path. `None` when the search path holds none.
    fn custom_pattern_choice(&self) -> Option<String> {
        match &self.pattern_override {
            Some((name, _)) if self.custom_pattern => Some(name.clone()),
            _ => crate::scene::model::hatch_patterns::custom_catalog()
                .entries
                .first()
                .map(|entry| entry.name.clone()),
        }
    }

    /// The catalog pattern a Pattern type or a gallery change starts from: the
    /// catalog pattern the hatch uses, else ANSI31.
    fn catalog_pattern_name(&self) -> String {
        match &self.pattern_override {
            Some((name, _)) if !name.eq_ignore_ascii_case("SOLID") => name.clone(),
            _ => "ANSI31".to_string(),
        }
    }

    /// The values the tab shows now.
    pub(super) fn panel_values(&self) -> HatchPanel {
        let kind = if self.gradient_on {
            HatchType::Gradient
        } else if self.user_defined {
            HatchType::UserDefined
        } else if self
            .pattern_override
            .as_ref()
            .is_some_and(|(name, _)| name.eq_ignore_ascii_case("SOLID"))
        {
            HatchType::Solid
        } else if self.custom_pattern && self.pattern_override.is_some() {
            HatchType::Custom
        } else {
            HatchType::Pattern
        };
        let origin = match self.origin {
            OriginChoice::Current => t!("Use current origin").into_owned(),
            OriginChoice::Point(_) => t!("Set new origin").into_owned(),
            OriginChoice::Extents(corner) => corner.label(),
        };
        HatchPanel {
            gradient: self.gradient_command,
            kind,
            pattern: self.catalog_pattern_name(),
            colour_word: colour_word(&self.colour),
            background_word: colour_word(&self.background),
            colour: self.value_default(Step::Colour),
            background: self.value_default(Step::Background),
            gradient_colours: (kind == HatchType::Gradient)
                .then(|| (self.gradient.colour1.clone(), self.gradient.colour2.clone())),
            transparency: self.value_default(Step::Transparency),
            transparency_default: self
                .transparency
                .is_none()
                .then(|| self.current_transparency.clone()),
            transparency_effective: None,
            angle: self.value_default(Step::PatternAngle),
            scale: self.value_default(Step::PatternScale),
            spacing: self.value_default(Step::UserSpacing),
            double: self.user_double,
            layer: self.value_default(Step::Layer),
            origin,
            store_pending: self.step == Step::StoreOrigin && !self.awaiting_selection,
            associative: self.associative,
            annotative: self.annotative,
            gap: self.value_default(Step::Gap),
            separate: self.separate_hatches,
            island_detection: self.island_detection,
            island_style: self.island_style,
            draw_order: self.draw_order,
            at_top: self.at_top(),
            editing: false,
            varies: Vec::new(),
        }
    }

    /// The keystrokes a control sends. Each line is a keyword, a value or "" (Enter),
    /// as the command-line option takes it. A control that does not apply now is refused
    /// with the reason the command line shows.
    pub(super) fn control_keys(&self, control: &HatchControl) -> Result<Vec<String>, String> {
        if self.gradient_command
            && !matches!(
                control,
                HatchControl::PickPoints
                    | HatchControl::SelectObjects
                    | HatchControl::RemoveBoundaries
                    | HatchControl::Close
            )
        {
            return Err(
                t!("GRADIENT takes only Select objects and remove Boundaries.").into_owned(),
            );
        }
        let busy = || {
            t!("The command is waiting for an answer: answer it on the command line first.")
                .into_owned()
        };
        let top = |keys: Vec<String>| if self.at_top() { Ok(keys) } else { Err(busy()) };
        let user = self.user_defined;
        match control {
            HatchControl::Close => Ok(keys![""]),
            HatchControl::PickPoints => {
                if self.mode == HatchMode::Manual {
                    Err(t!("Finish the boundary first: press Enter.").into_owned())
                } else if self.awaiting_selection {
                    Err(t!("Finish the selection first: press Enter.").into_owned())
                } else if self.step == Step::Pick {
                    Ok(Vec::new())
                } else {
                    Err(busy())
                }
            }
            HatchControl::SelectObjects => top(keys!["S"]),
            HatchControl::RemoveBoundaries => top(keys!["B"]),
            // Properties → the name, then Enter for the scale and the angle it keeps.
            HatchControl::Pattern(name) => top(keys!["P", name.as_str(), "", ""]),
            // At the gradient-name prompt the swatch answers it with the name; from the top prompt it
            // opens that prompt first, as the Type control does.
            HatchControl::GradientName(code) => {
                if self.step == Step::GradientName && !self.awaiting_selection {
                    Ok(keys![code.as_str()])
                } else {
                    top(keys!["P", "G", code.as_str()])
                }
            }
            // A gradient colour is answered at its own prompt only.
            HatchControl::GradientColour { second, answer } => {
                let prompt = if *second { Step::GradientColour2 } else { Step::GradientColour1 };
                if self.step == prompt && !self.awaiting_selection {
                    Ok(keys![answer.as_str()])
                } else {
                    Err(t!("Set the gradient colours at the gradient prompts.").into_owned())
                }
            }
            HatchControl::Type(kind) => match kind {
                // Properties → a catalog name, keeping its scale and angle.
                HatchType::Pattern => top(keys!["P", self.catalog_pattern_name(), "", ""]),
                HatchType::Solid => top(keys!["P", "S"]),
                HatchType::Gradient => top(keys!["P", "G"]),
                HatchType::UserDefined => top(keys!["P", "U"]),
                // The Custom type takes the custom pattern in use, else the first one found.
                HatchType::Custom => match self.custom_pattern_choice() {
                    Some(name) => top(keys!["P", name.as_str(), "", ""]),
                    None => Err(t!("No custom patterns are on the hatch pattern search path.").into_owned()),
                },
            },
            HatchControl::Colour(answer) => top(keys!["CO", answer.as_str(), ""]),
            HatchControl::Background(answer) => top(keys!["CO", "", answer.as_str()]),
            HatchControl::Layer(name) => top(keys!["LA", name.as_str()]),
            HatchControl::Field(field, text) => match field {
                HatchField::Transparency => top(keys!["T", text.as_str()]),
                HatchField::Gap => top(keys!["G", text.as_str()]),
                // Properties keeps the name and scale: Enter, Enter, then the angle.
                HatchField::Angle if user => top(keys!["P", "", text.as_str(), "", ""]),
                HatchField::Angle => top(keys!["P", "", "", text.as_str()]),
                HatchField::Scale if user => {
                    Err(t!("A user-defined pattern takes spacing, not scale.").into_owned())
                }
                HatchField::Scale => top(keys!["P", "", text.as_str(), ""]),
                HatchField::Spacing if !user => {
                    Err(t!("Spacing applies to a user-defined pattern.").into_owned())
                }
                HatchField::Spacing => top(keys!["P", "", "", text.as_str(), ""]),
            },
            HatchControl::OriginSet => top(keys!["O", "S"]),
            HatchControl::OriginCurrent => top(keys!["O", "U"]),
            HatchControl::OriginCorner(corner) => top(keys!["O", "D", corner.letter()]),
            HatchControl::StoreOrigin(on) => {
                if self.step == Step::StoreOrigin && !self.awaiting_selection {
                    Ok(keys![yes_no_word(*on)])
                } else {
                    Err(
                        t!("Set an origin first: Set origin or a corner, then Store as default.")
                            .into_owned(),
                    )
                }
            }
            HatchControl::Associative(on) => top(keys!["A", "A", yes_no_word(*on), ""]),
            HatchControl::Annotative(on) => top(keys!["AN", yes_no_word(*on)]),
            HatchControl::Separate(on) => top(keys!["A", "H", yes_no_word(*on), ""]),
            // Advanced → Island detection, then Enter back to the top prompt. Off also
            // answers the ray casting prompt (Nearest).
            HatchControl::IslandDetection(true) => top(keys!["A", "I", "Y", ""]),
            HatchControl::IslandDetection(false) => top(keys!["A", "I", "N", "N", ""]),
            HatchControl::IslandStyle(style) => {
                let mut keys: Vec<String> = if self.island_detection {
                    Vec::new()
                } else {
                    keys!["A", "I", "Y", ""]
                };
                keys.extend(keys!["Y", island_letter(*style)]);
                top(keys)
            }
            HatchControl::DrawOrder(order) => top(keys!["DR", draw_order_letter(*order)]),
            HatchControl::Match => top(keys!["I"]),
            HatchControl::Recreate => Err(t!("Recreate boundary is for a selected hatch: use the Hatch Editor.").into_owned()),
            HatchControl::UserDouble(on) => {
                if user {
                    top(keys!["P", "", "", "", yes_no_word(*on)])
                } else {
                    Err(t!("Double applies to a user-defined pattern.").into_owned())
                }
            }
        }
    }
}

/// The transparency as the Hatch Editor shows it: ByLayer, ByBlock, or a percentage.
pub(crate) fn transparency_label(transparency: codec::types::Transparency) -> String {
    match transparency {
        codec::types::Transparency::ByLayer => t!("ByLayer").into_owned(),
        codec::types::Transparency::ByBlock => t!("ByBlock").into_owned(),
        value => format!("{:.0}", value.as_percent() * 100.0),
    }
}

/// The kind of pattern a hatch is, as the Pattern type dropdown names it.
fn hatch_kind(hatch: &codec::entities::Hatch) -> HatchType {
    if hatch.gradient_color.enabled {
        HatchType::Gradient
    } else if hatch.is_solid {
        HatchType::Solid
    } else if hatch.pattern_type == codec::entities::HatchPatternType::UserDefined {
        HatchType::UserDefined
    } else if hatch.pattern_type == codec::entities::HatchPatternType::Custom {
        HatchType::Custom
    } else {
        HatchType::Pattern
    }
}

/// The Hatch Editor's values for the selected hatches, each `(hatch, annotative)`. A field the
/// hatches share shows its one value; a field that differs is listed in `varies`. `None` for no
/// hatch.
pub(crate) fn editor_panel(targets: &[(&codec::entities::Hatch, bool)]) -> Option<HatchPanel> {
    let (first, first_annotative) = *targets.first()?;
    let mut varies: Vec<&'static str> = Vec::new();
    // Each field's value per hatch; the field varies when they are not all equal.
    fn field<T: PartialEq>(
        varies: &mut Vec<&'static str>,
        name: &'static str,
        values: impl Iterator<Item = T> + Clone,
    ) -> bool {
        let mut iter = values.clone();
        let first = iter.next();
        let same = iter.all(|value| Some(&value) == first.as_ref());
        if !same {
            varies.push(name);
        }
        same
    }
    field(&mut varies, "kind", targets.iter().map(|(h, _)| hatch_kind(h)));
    field(&mut varies, "pattern", targets.iter().map(|(h, _)| h.pattern.name.clone()));
    field(&mut varies, "colour", targets.iter().map(|(h, _)| h.common.color.clone()));
    field(
        &mut varies,
        "background",
        targets.iter().map(|(h, _)| crate::entities::hatch::background_color(h)),
    );
    field(&mut varies, "transparency", targets.iter().map(|(h, _)| h.common.transparency));
    field(&mut varies, "angle", targets.iter().map(|(h, _)| h.pattern_angle.to_bits()));
    field(&mut varies, "scale", targets.iter().map(|(h, _)| h.pattern_scale.to_bits()));
    field(&mut varies, "double", targets.iter().map(|(h, _)| h.is_double));
    field(&mut varies, "layer", targets.iter().map(|(h, _)| h.common.layer.clone()));
    field(
        &mut varies,
        "origin",
        targets.iter().map(|(h, _)| {
            let origin = h.pattern_origin();
            (origin.x.to_bits(), origin.y.to_bits())
        }),
    );
    field(&mut varies, "associative", targets.iter().map(|(h, _)| h.is_associative));
    field(&mut varies, "annotative", targets.iter().map(|(_, annotative)| *annotative));
    field(&mut varies, "island", targets.iter().map(|(h, _)| h.style));

    let kind = hatch_kind(first);
    let background = crate::entities::hatch::background_color(first);
    let origin = first.pattern_origin();
    let scale = format!("{}", first.pattern_scale as f32);
    Some(HatchPanel {
        gradient: false,
        kind,
        pattern: first.pattern.name.clone(),
        colour_word: colour_word(&Some(first.common.color.clone())),
        background_word: colour_word(&background),
        colour: super::colour_label(&first.common.color),
        background: match &background {
            Some(colour) => super::colour_label(colour),
            None => t!("None").into_owned(),
        },
        gradient_colours: first.gradient_color.enabled.then(|| {
            let colours = &first.gradient_color.colors;
            (
                colours.first().map_or(Color::Index(7), |entry| entry.color),
                colours.get(1).map(|entry| entry.color),
            )
        }),
        transparency: transparency_label(first.common.transparency),
        transparency_default: None,
        transparency_effective: None,
        angle: crate::entities::common::format_angle(first.pattern_angle),
        scale: scale.clone(),
        spacing: scale,
        double: first.is_double,
        layer: first.common.layer.clone(),
        origin: format!("{:.2}, {:.2}", origin.x, origin.y),
        store_pending: false,
        associative: first.is_associative,
        annotative: first_annotative,
        gap: String::new(),
        separate: false,
        island_detection: true,
        island_style: first.style,
        draw_order: HatchDrawOrder::BehindBoundary,
        at_top: true,
        editing: true,
        varies,
    })
}

/// The keystrokes a Hatch Editor control sends to HATCHEDIT, which edits one hatch: the menu's
/// own option, as typed. `None` for a control the Properties palette edits instead.
pub(crate) fn hatchedit_keys(control: &HatchControl) -> Option<Vec<String>> {
    Some(match control {
        HatchControl::PickPoints => keys!["PT"],
        HatchControl::SelectObjects => keys!["+"],
        HatchControl::RemoveBoundaries => keys!["RL"],
        HatchControl::Recreate => keys!["B", "P", "N"],
        HatchControl::Field(HatchField::Transparency, text) => keys!["T", text.as_str()],
        HatchControl::OriginSet => keys!["O", "S"],
        HatchControl::OriginCurrent => keys!["O", "U"],
        HatchControl::OriginCorner(corner) => keys!["O", "D", corner.letter()],
        HatchControl::StoreOrigin(on) => keys![yes_no_word(*on)],
        // DI disassociates the hatch; AS associates it with picked boundaries.
        HatchControl::Associative(on) => keys![if *on { "AS" } else { "DI" }],
        HatchControl::Annotative(on) => keys!["AN", yes_no_word(*on)],
        HatchControl::Separate(_) => keys!["H"],
        HatchControl::DrawOrder(order) => keys!["DR", draw_order_letter(*order)],
        _ => return None,
    })
}
