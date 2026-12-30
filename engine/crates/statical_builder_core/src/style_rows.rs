//! The Style rows of a structural tool's palette: the layer colour, and for the tools that draw a
//! hatch its colour, pattern, scale and angle. The rows are data like the Options rows (the palette
//! draws whatever the core sends), and an edit goes to the same host code the Structure tab's
//! Styles group runs (`set_structural_color`, `set_structural_hatch`), so the drawing, the
//! layers and the undo step are exactly the host's. The core is the only judge of a value:
//! the palette sends the text and this module reads it.
//!
//! Colour is per layer (every column state shares `STR COL HATCH`); pattern, scale and angle are
//! per state, and the state row of the tool (State, Kind, Type) picks the state the rows show.

use codec::types::Color;
use ecad::app::Headless;
use ecad::modules::structure::ribbon::{StructureKind, StructurePanel};
use ecad::scene::model::hatch_patterns;
use ecad::structural::style::{Element, HatchKind, StructStyle};
use ecad::structural::{MarkSpot, SlabLevel, StructKind};
use serde_json::{json, Value};

/// The field ids of the rows, all starting with `Style` (the palette groups them by that).
const COLOUR: &str = "StyleColour";
const HATCH_COLOUR: &str = "StyleHatchColour";
const PATTERN: &str = "StylePattern";
const SCALE: &str = "StyleScale";
const ANGLE: &str = "StyleAngle";

/// Whether a palette field id is one of the Style rows.
pub(crate) fn is_style_field(field: &str) -> bool {
    field.starts_with("Style")
}

/// What a tool's hatch rows act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct HatchTarget {
    /// The element whose layer the hatch colour sets.
    pub(crate) element: Element,
    /// The state whose pattern, scale and angle the rows show and set.
    pub(crate) kind: HatchKind,
    /// The label of the colour row: the ribs of a slab are not called a hatch.
    pub(crate) colour_label: &'static str,
}

/// What the Style rows of one tool act on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Target {
    /// The element whose layers the layer colour sets.
    pub(crate) layer: Element,
    /// The hatch of the tool's state, for the tools that draw one.
    pub(crate) hatch: Option<HatchTarget>,
}

/// The target of what a tool draws, from the core's own rules (`Element::of`, `HatchKind::of`):
/// the layer colour is the element's, the hatch colour is `STR COL HATCH` for a column or wall
/// state and `STR RIBS` for a hollow slab's ribs.
pub(crate) fn target_of(kind: &StructKind) -> Option<Target> {
    let hatch = HatchKind::of(kind).map(|state| match state {
        HatchKind::RibsX | HatchKind::RibsY | HatchKind::RibsXY => HatchTarget {
            element: Element::Ribs,
            kind: state,
            colour_label: "Rib colour",
        },
        // The hatch of a sunk solid or flat slab has its own layer.
        HatchKind::SlabSunk => HatchTarget {
            element: Element::SlabSunk,
            kind: state,
            colour_label: "Sunk slab colour",
        },
        _ => HatchTarget {
            element: Element::ColumnHatch,
            kind: state,
            colour_label: "Hatch colour",
        },
    });
    // A footing has no style element: its layers have a fixed look, so it has no Style rows.
    Some(Target {
        layer: Element::of(kind)?,
        hatch,
    })
}

/// The target of a tool's panel: the object the tool would draw with the settings the panel
/// shows. `None` for a panel with no state to read (and for a mixed selection, which has no
/// Style rows).
pub(crate) fn target(panel: &StructurePanel) -> Option<Target> {
    let kind = match panel.kind {
        StructureKind::Column => StructKind::Column {
            width_cm: 30.0,
            depth_cm: 30.0,
            state: panel.state?,
            rebar: None,
        },
        StructureKind::Wall => StructKind::Wall {
            thickness_cm: 20.0,
            state: panel.state?,
        },
        StructureKind::Beam => StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 60.0,
            kind: panel.beam_kind?,
            upper_cm: 0.0,
            rebar: None,
        },
        StructureKind::Slab => StructKind::Slab {
            slab_type: panel.slab_type?,
            thickness_cm: 20.0,
            band_cm: 0.0,
            topping_cm: 7.0,
            rib: None,
            // A level the selection shares gives its slabs the sunk hatch's row; the tool
            // (no level) and slabs with none do not.
            level: panel
                .level
                .as_deref()
                .filter(|text| !text.is_empty())
                .map(|_| SlabLevel {
                    cm: -30.0,
                    spot: MarkSpot::Centre,
                }),
        },
        StructureKind::Footing | StructureKind::Mixed => return None,
    };
    target_of(&kind)
}

/// A number as the palette shows it: no trailing ".0".
fn number(value: f64) -> String {
    value.to_string()
}

/// A layer colour as text: the ACI number, or `r,g,b` for a true colour. `None` for a colour a
/// layer cannot have.
fn colour_text(color: Color) -> Option<String> {
    match color {
        Color::Index(index) => Some(index.to_string()),
        Color::Rgb { r, g, b } => Some(format!("{r},{g},{b}")),
        _ => None,
    }
}

/// A colour typed in the palette: an ACI number from 1 to 255, or `r,g,b` (three numbers from
/// 0 to 255, so a true colour).
fn parse_colour(text: &str) -> Result<Color, String> {
    let refusal = || {
        format!(
            "Colour: \"{}\" is not a layer colour. Use an ACI number from 1 to 255, or r,g,b with each from 0 to 255.",
            text.trim()
        )
    };
    let parts: Vec<_> = text.trim().split(',').map(str::trim).collect();
    let channel = |part: &str| part.parse::<u8>().map_err(|_| refusal());
    match parts.as_slice() {
        [aci] => match aci.parse::<u8>() {
            Ok(index) if index >= 1 => Ok(Color::Index(index)),
            _ => Err(refusal()),
        },
        [r, g, b] => Ok(Color::from_rgb(channel(r)?, channel(g)?, channel(b)?)),
        _ => Err(refusal()),
    }
}

/// A number typed in the palette, read by the one number reader of the structural inputs.
fn parse_number(label: &str, text: &str) -> Result<f64, String> {
    ecad::structural::units::parse_number(text)
        .ok_or_else(|| format!("{label}: \"{}\" is not a number.", text.trim()))
}

/// A hatch angle in degrees, from 0 up to (not including) 360. Anything else is refused, not
/// wrapped: 400 typed in the row would otherwise come back as 40 with nothing said.
fn parse_angle(text: &str) -> Result<f64, String> {
    let angle = parse_number("Angle", text)?;
    if (0.0..360.0).contains(&angle) {
        Ok(angle)
    } else {
        Err(format!(
            "Angle: \"{}\" is not from 0 up to 360 degrees.",
            text.trim()
        ))
    }
}

/// The pattern names the pattern row offers: SOLID, then the catalogue. A pattern the drawing
/// already uses that the catalogue lacks (a custom one) is kept in the list, so the row can
/// show it.
fn pattern_choices(current: &str) -> Vec<String> {
    let mut names = vec!["SOLID".to_owned()];
    names.extend(
        hatch_patterns::catalog()
            .iter()
            .filter(|entry| !entry.name.eq_ignore_ascii_case("SOLID"))
            .map(|entry| entry.name.clone()),
    );
    if !names.iter().any(|name| name.eq_ignore_ascii_case(current)) {
        names.insert(1, current.to_owned());
    }
    names
}

/// The Style rows of a tool's panel, in the order the palette shows them: layer colour, hatch
/// colour, pattern, scale, angle. Scale and angle are not shown for SOLID. A tool with no
/// state to read, or a drawing whose styles cannot be read, has none.
pub(crate) fn rows(app: &Headless, panel: &StructurePanel) -> Vec<Value> {
    let Some(target) = target(panel) else {
        return Vec::new();
    };
    let Ok(style) = app.structure_style() else {
        return Vec::new();
    };
    let row = |field: &str, label: &str, value: Option<String>, choices: Value| {
        json!({"field":field,"label":label,"value":value,"choices":choices})
    };
    let mut rows = vec![row(
        COLOUR,
        "Layer colour",
        colour_text(style.layer(target.layer).color),
        Value::Null,
    )];
    let Some(hatch) = target.hatch else {
        return rows;
    };
    rows.push(row(
        HATCH_COLOUR,
        hatch.colour_label,
        colour_text(style.layer(hatch.element).color),
        Value::Null,
    ));
    let look = style.hatch(hatch.kind);
    rows.push(row(
        PATTERN,
        "Hatch pattern",
        Some(look.pattern.clone()),
        json!(pattern_choices(&look.pattern)),
    ));
    if !look.pattern.eq_ignore_ascii_case("SOLID") {
        rows.push(row(
            SCALE,
            "Hatch scale",
            look.scale.map(number),
            Value::Null,
        ));
        rows.push(row(
            ANGLE,
            "Hatch angle (\u{b0})",
            Some(number(style.hatch_angle(hatch.kind))),
            Value::Null,
        ));
    }
    rows
}

/// The edit a Style row stands for, run on the drawing the tool is in. `Err` is the message of a
/// refusal (an unreadable value, a locked layer, a pattern the catalogue lacks); nothing has
/// changed then.
pub(crate) fn apply(app: &mut Headless, field: &str, value: &str) -> Result<(), String> {
    let panel = app
        .structure_panel()
        .filter(|panel| panel.kind != StructureKind::Mixed)
        .ok_or_else(|| "no structural tool is waiting for a size".to_owned())?;
    let target = target(&panel).ok_or_else(|| format!("this tool has no {field}"))?;
    let no_hatch = || format!("this tool has no {field}");
    match field {
        COLOUR => app.structure_set_color(target.layer, parse_colour(value)?),
        HATCH_COLOUR => {
            let hatch = target.hatch.ok_or_else(no_hatch)?;
            app.structure_set_color(hatch.element, parse_colour(value)?)
        }
        PATTERN | SCALE | ANGLE => {
            let hatch = target.hatch.ok_or_else(no_hatch)?;
            let style: StructStyle = app.structure_style()?;
            let look = style.hatch(hatch.kind);
            let mut pattern = look.pattern.clone();
            let mut scale = look.scale;
            // The stored angle, or none: a pattern or scale edit leaves an unset angle unset.
            let mut angle = look.angle;
            match field {
                PATTERN => {
                    pattern = if value.trim().eq_ignore_ascii_case("SOLID") {
                        "SOLID".to_owned()
                    } else {
                        value.trim().to_owned()
                    };
                    // A pattern with a scale takes the last one, or 1 after SOLID.
                    scale = scale.or(Some(1.0));
                }
                SCALE => scale = Some(parse_number("Scale", value)?),
                _ => angle = Some(parse_angle(value)?),
            }
            // The same look again, typed another way ("1.0" over "1"), changes nothing: the
            // commit gate would otherwise redefine every block and piece of the hatch.
            let new_scale = if pattern.eq_ignore_ascii_case("SOLID") {
                None
            } else {
                scale
            };
            let new_angle = angle.unwrap_or_else(|| style.hatch_angle(hatch.kind));
            if pattern == look.pattern
                && new_scale == look.scale
                && new_angle == style.hatch_angle(hatch.kind)
            {
                return Ok(());
            }
            app.structure_set_hatch(hatch.kind, pattern, scale, angle)
        }
        _ => Err(format!("this tool has no {field}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(kind: &StructKind) -> Target {
        target_of(kind).expect("the kind has a style element")
    }
    use ecad::structural::{BeamKind, ColumnState, SlabType};

    fn column(state: ColumnState) -> StructKind {
        StructKind::Column {
            width_cm: 30.0,
            depth_cm: 60.0,
            state,
            rebar: None,
        }
    }

    fn wall(state: ColumnState) -> StructKind {
        StructKind::Wall {
            thickness_cm: 20.0,
            state,
        }
    }

    fn beam(kind: BeamKind) -> StructKind {
        StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 60.0,
            kind,
            upper_cm: 0.0,
            rebar: None,
        }
    }

    fn slab(slab_type: SlabType) -> StructKind {
        StructKind::Slab {
            slab_type,
            thickness_cm: 20.0,
            band_cm: 0.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        }
    }

    fn hatch(element: Element, kind: HatchKind, label: &'static str) -> Option<HatchTarget> {
        Some(HatchTarget {
            element,
            kind,
            colour_label: label,
        })
    }

    #[test]
    fn every_tool_state_kind_and_type_has_its_layer_and_hatch_target() {
        for state in ColumnState::ALL.iter().copied() {
            let kind = HatchKind::state(state);
            let expected = hatch(Element::ColumnHatch, kind, "Hatch colour");
            assert_eq!(
                styled(&column(state)),
                Target { layer: Element::Column, hatch: expected },
                "column {state:?}"
            );
            assert_eq!(
                styled(&wall(state)),
                Target { layer: Element::Wall, hatch: expected },
                "wall {state:?}"
            );
        }
        for (kind, element) in [
            (BeamKind::Dropped, Element::DroppedBeam),
            (BeamKind::Hidden, Element::HiddenBeam),
            (BeamKind::Inverted, Element::InvertedBeam),
            (BeamKind::RibUnderWall, Element::RibUnderWall),
        ] {
            assert_eq!(
                styled(&beam(kind)),
                Target { layer: element, hatch: None },
                "beam {kind:?}"
            );
        }
        for (slab_type, ribs) in [
            (SlabType::Solid, None),
            (SlabType::Flat, None),
            (SlabType::HollowX, Some(HatchKind::RibsX)),
            (SlabType::HollowY, Some(HatchKind::RibsY)),
            (SlabType::HollowXY, Some(HatchKind::RibsXY)),
        ] {
            assert_eq!(
                styled(&slab(slab_type)),
                Target {
                    layer: Element::SlabOutline,
                    hatch: ribs.and_then(|kind| hatch(Element::Ribs, kind, "Rib colour")),
                },
                "slab {slab_type:?}"
            );
        }
        assert_eq!(
            styled(&StructKind::Opening),
            Target { layer: Element::Opening, hatch: None }
        );
    }

    #[test]
    fn a_solid_or_flat_slab_with_a_level_has_the_sunk_hatch_row_and_a_hollow_one_keeps_its_ribs() {
        let level = Some(SlabLevel {
            cm: -30.0,
            spot: MarkSpot::Centre,
        });
        let with_level = |slab_type| StructKind::Slab {
            slab_type,
            thickness_cm: 20.0,
            band_cm: 0.0,
            topping_cm: 7.0,
            rib: None,
            level,
        };
        for slab_type in [SlabType::Solid, SlabType::Flat] {
            assert_eq!(
                styled(&with_level(slab_type)),
                Target {
                    layer: Element::SlabOutline,
                    hatch: hatch(Element::SlabSunk, HatchKind::SlabSunk, "Sunk slab colour"),
                },
                "{slab_type:?}"
            );
            // Taken off, the slab has no hatch row again.
            assert_eq!(styled(&slab(slab_type)).hatch, None, "{slab_type:?}");
        }
        assert_eq!(
            styled(&with_level(SlabType::HollowX)).hatch,
            hatch(Element::Ribs, HatchKind::RibsX, "Rib colour"),
            "a hollow slab's hatch is its ribs, level or not"
        );
    }

    #[test]
    fn the_panel_of_a_slab_gets_the_sunk_row_only_when_it_shows_a_level() {
        let panel_of = |level| {
            let mut panel = StructurePanel::of(&slab(SlabType::Solid)).expect("a slab panel");
            panel.level = level;
            panel
        };
        // The tool (no level field), a slab with none and a mixed-level selection have no sunk row.
        for level in [None, Some(String::new())] {
            assert_eq!(target(&panel_of(level.clone())).expect("a target").hatch, None, "{level:?}");
        }
        assert_eq!(
            target(&panel_of(Some("-0.30".to_owned()))).expect("a target").hatch,
            hatch(Element::SlabSunk, HatchKind::SlabSunk, "Sunk slab colour")
        );
    }

    #[test]
    fn a_colour_is_an_aci_number_or_three_channels_and_nothing_else() {
        assert_eq!(parse_colour("3"), Ok(Color::Index(3)));
        assert_eq!(parse_colour(" 255 "), Ok(Color::Index(255)));
        assert_eq!(parse_colour("1"), Ok(Color::Index(1)));
        assert_eq!(parse_colour("10,20,30"), Ok(Color::Rgb { r: 10, g: 20, b: 30 }));
        assert_eq!(parse_colour(" 0, 128 ,255"), Ok(Color::Rgb { r: 0, g: 128, b: 255 }));
        // 0 is ByBlock, 256 ByLayer, a negative number turns the layer off: not layer colours.
        for text in ["0", "256", "-3", "", "red", "1,2", "1,2,3,4", "1,2,256", "1,,3", "1.5"] {
            let refusal = parse_colour(text).expect_err(text);
            assert!(refusal.starts_with("Colour: "), "{refusal}");
        }
        for color in [Color::Index(3), Color::Rgb { r: 1, g: 2, b: 3 }] {
            assert_eq!(parse_colour(&colour_text(color).unwrap()), Ok(color));
        }
        assert_eq!(colour_text(Color::ByLayer), None);
    }

    #[test]
    fn a_number_is_shown_without_a_trailing_zero_and_read_back() {
        assert_eq!(number(1.0), "1");
        assert_eq!(number(1.5), "1.5");
        assert_eq!(number(315.0), "315");
        assert_eq!(parse_number("Scale", " 1,5 "), Ok(1.5));
        assert!(parse_number("Scale", "abc").is_err());
        assert!(parse_number("Angle", "inf").is_err());
        assert!(parse_number("Angle", "NaN").is_err());
        assert_eq!(parse_angle("315.0"), Ok(315.0));
        assert_eq!(parse_angle("0"), Ok(0.0));
        for text in ["400", "360", "-45", "inf"] {
            assert!(parse_angle(text).is_err(), "{text}");
        }
    }

    #[test]
    fn the_pattern_row_offers_solid_and_the_catalogue_and_keeps_a_custom_pattern() {
        let names = pattern_choices("ANSI31");
        assert_eq!(names[0], "SOLID");
        for name in ["ANSI31", "AR-CONC", "SQUARE", "ANSI37", "ANSI32"] {
            assert!(names.iter().any(|known| known == name), "{name}");
        }
        assert_eq!(names.iter().filter(|name| *name == "ANSI31").count(), 1);
        // No name twice, SOLID included (the catalogue lists it too).
        let mut seen = std::collections::HashSet::new();
        for name in &names {
            assert!(seen.insert(name.to_ascii_uppercase()), "{name} is offered twice");
        }
        let custom = pattern_choices("MYPAT");
        assert_eq!(custom[..2], ["SOLID".to_owned(), "MYPAT".to_owned()]);
    }
}
