//! The three TYREX Graphite themes, built from the UI2 token table.
//!
//! Graphite Amber and Graphite Blue are near-black chrome on a near-black
//! canvas. Graphite Light has light chrome but keeps a dark drawing area, as
//! AutoCAD's light theme does.
//!
//! Each palette is written out pair by pair from the table, not generated from
//! a seed, so every token lands exactly. These are `Theme::Custom` values, so
//! they are absent from `iced::Theme::ALL`; anything enumerating themes goes
//! through `crate::app::config::all_themes`. Grips, snap markers and canvas
//! selection colours stay AutoCAD-fixed in every theme.

use iced::theme::palette::{Background, Pair, Palette, Seed, Swatch};
use iced::{Color, Theme};

/// Display name of the default theme. Persisted verbatim as `theme.name`.
pub const GRAPHITE_AMBER: &str = "Graphite Amber";

/// Display name of the blue-accent dark theme.
pub const GRAPHITE_BLUE: &str = "Graphite Blue";

/// Display name of the light-chrome theme.
pub const GRAPHITE_LIGHT: &str = "Graphite Light";

/// The grid of a Graphite theme: the canvas it sits on, and the minor and
/// major line tokens as they look at the default grid opacity (18).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GridColors {
    pub canvas: [u8; 3],
    pub minor: [u8; 3],
    pub major: [u8; 3],
}

/// One accent or status tone: the base colour with its text, a weak tint
/// (its text is the theme text) and a strong shade.
struct Tone {
    base: u32,
    base_text: u32,
    weak: u32,
    strong: u32,
    strong_text: u32,
}

/// Every token of one Graphite theme, as 0xRRGGBB values.
struct Spec {
    name: &'static str,
    is_dark: bool,
    weakest: u32,
    weaker: u32,
    base: u32,
    weak: u32,
    neutral: u32,
    strong: u32,
    stronger: u32,
    strongest: u32,
    text: u32,
    canvas: u32,
    grid_minor: u32,
    grid_major: u32,
    primary: Tone,
    secondary: Tone,
    success: Tone,
    warning: Tone,
    danger: Tone,
}

const AMBER: Spec = Spec {
    name: GRAPHITE_AMBER,
    is_dark: true,
    weakest: 0x0F1114,
    weaker: 0x131619,
    base: 0x171A1E,
    weak: 0x1F2328,
    neutral: 0x2E343B,
    strong: 0x2E343B,
    stronger: 0x363C45,
    strongest: 0x3D454E,
    text: 0xE6E9ED,
    canvas: 0x0B0D10,
    grid_minor: 0x13161A,
    grid_major: 0x1C2127,
    primary: Tone {
        base: 0xFFB020,
        base_text: 0x1A1405,
        weak: 0x3A2C0F,
        strong: 0xFFBC66,
        strong_text: 0x1A1405,
    },
    secondary: Tone {
        base: 0x9AA3AD,
        base_text: 0x0F1114,
        weak: 0x5E656E,
        strong: 0xC0C5CA,
        strong_text: 0x0F1114,
    },
    success: Tone {
        base: 0x4CC38A,
        base_text: 0x0F1114,
        weak: 0x2B6A4D,
        strong: 0x77CB9E,
        strong_text: 0x0F1114,
    },
    warning: Tone {
        base: 0xFF8A3D,
        base_text: 0x0F1114,
        weak: 0x8B4B28,
        strong: 0xFF9E70,
        strong_text: 0x0F1114,
    },
    danger: Tone {
        base: 0xFF7B6B,
        base_text: 0x0F1114,
        weak: 0x8B443D,
        strong: 0xFF9489,
        strong_text: 0x0F1114,
    },
};

const BLUE: Spec = Spec {
    name: GRAPHITE_BLUE,
    is_dark: true,
    weakest: 0x0F1114,
    weaker: 0x131619,
    base: 0x171A1E,
    weak: 0x1F2328,
    neutral: 0x2E343B,
    strong: 0x2E343B,
    stronger: 0x363C45,
    strongest: 0x3D454E,
    text: 0xE6E9ED,
    canvas: 0x0B0D10,
    grid_minor: 0x13161A,
    grid_major: 0x1C2127,
    primary: Tone {
        base: 0x4C9EFF,
        base_text: 0x07121F,
        weak: 0x12304F,
        strong: 0x77AEFF,
        strong_text: 0x07121F,
    },
    secondary: Tone {
        base: 0x9AA3AD,
        base_text: 0x0F1114,
        weak: 0x5E656E,
        strong: 0xC0C5CA,
        strong_text: 0x0F1114,
    },
    success: Tone {
        base: 0x4CC38A,
        base_text: 0x0F1114,
        weak: 0x2B6A4D,
        strong: 0x77CB9E,
        strong_text: 0x0F1114,
    },
    warning: Tone {
        base: 0xFFB020,
        base_text: 0x0F1114,
        weak: 0x8B601F,
        strong: 0xFFBC66,
        strong_text: 0x0F1114,
    },
    danger: Tone {
        base: 0xFF7B6B,
        base_text: 0x0F1114,
        weak: 0x8B443D,
        strong: 0xFF9489,
        strong_text: 0x0F1114,
    },
};

const LIGHT: Spec = Spec {
    name: GRAPHITE_LIGHT,
    is_dark: false,
    weakest: 0xE4E7EB,
    weaker: 0xECEEF1,
    base: 0xF4F5F7,
    weak: 0xFFFFFF,
    neutral: 0xC5CBD2,
    strong: 0xC5CBD2,
    stronger: 0xB9C0C8,
    strongest: 0xADB5BE,
    text: 0x1B1F24,
    canvas: 0x1B1F24,
    grid_minor: 0x242930,
    grid_major: 0x2E343B,
    primary: Tone {
        base: 0x1F6FD1,
        base_text: 0xFFFFFF,
        weak: 0xD6E6FA,
        strong: 0x1D69C5,
        strong_text: 0xFFFFFF,
    },
    secondary: Tone {
        base: 0x59636E,
        base_text: 0xFFFFFF,
        weak: 0xC9CBCE,
        strong: 0x4B535D,
        strong_text: 0xFFFFFF,
    },
    success: Tone {
        base: 0x1E8E5A,
        base_text: 0xFFFFFF,
        weak: 0xD7E1DD,
        strong: 0x1C8655,
        strong_text: 0xFFFFFF,
    },
    warning: Tone {
        base: 0xA35F00,
        base_text: 0xFFFFFF,
        weak: 0xE3DCDA,
        strong: 0x9A5900,
        strong_text: 0xFFFFFF,
    },
    danger: Tone {
        base: 0xC93A2E,
        base_text: 0xFFFFFF,
        weak: 0xEAD9DA,
        strong: 0xBE362B,
        strong_text: 0xFFFFFF,
    },
};

fn rgb8(hex: u32) -> [u8; 3] {
    [
        ((hex >> 16) & 0xFF) as u8,
        ((hex >> 8) & 0xFF) as u8,
        (hex & 0xFF) as u8,
    ]
}

fn color(hex: u32) -> Color {
    let [r, g, b] = rgb8(hex);
    Color::from_rgb8(r, g, b)
}

/// A background pair. Built as a literal: `Pair::new` nudges the text colour
/// toward readability, which would move an exact token.
fn pair(hex: u32, text: u32) -> Pair {
    Pair {
        color: color(hex),
        text: color(text),
    }
}

fn tone(t: &Tone, text: u32) -> Swatch {
    Swatch {
        base: pair(t.base, t.base_text),
        weak: pair(t.weak, text),
        strong: pair(t.strong, t.strong_text),
    }
}

fn palette(s: &Spec) -> Palette {
    let text = s.text;
    Palette {
        background: Background {
            weakest: pair(s.weakest, text),
            weaker: pair(s.weaker, text),
            base: pair(s.base, text),
            weak: pair(s.weak, text),
            neutral: pair(s.neutral, text),
            strong: pair(s.strong, text),
            stronger: pair(s.stronger, text),
            strongest: pair(s.strongest, text),
        },
        primary: tone(&s.primary, text),
        secondary: tone(&s.secondary, text),
        success: tone(&s.success, text),
        warning: tone(&s.warning, text),
        danger: tone(&s.danger, text),
        is_dark: s.is_dark,
    }
}

fn theme(spec: &'static Spec) -> Theme {
    let seed = Seed {
        background: color(spec.base),
        text: color(spec.text),
        primary: color(spec.primary.base),
        success: color(spec.success.base),
        warning: color(spec.warning.base),
        danger: color(spec.danger.base),
    };
    Theme::custom_with_fn(spec.name, seed, move |_| palette(spec))
}

/// Graphite Amber: the default for fresh installs.
#[must_use]
pub fn graphite_amber() -> Theme {
    theme(&AMBER)
}

/// Graphite Blue: the same chrome with a blue accent.
#[must_use]
pub fn graphite_blue() -> Theme {
    theme(&BLUE)
}

/// Graphite Light: light chrome over a dark drawing area.
#[must_use]
pub fn graphite_light() -> Theme {
    theme(&LIGHT)
}

/// The three Graphite themes, in the order the theme picker shows them.
#[must_use]
pub fn graphite_themes() -> Vec<Theme> {
    vec![graphite_amber(), graphite_blue(), graphite_light()]
}

/// The token spec for a Graphite theme, keyed by display name.
fn spec_for(theme: &Theme) -> Option<&'static Spec> {
    match theme.to_string().as_str() {
        GRAPHITE_AMBER => Some(&AMBER),
        GRAPHITE_BLUE => Some(&BLUE),
        GRAPHITE_LIGHT => Some(&LIGHT),
        _ => None,
    }
}

/// The canvas colour a Graphite theme asks for, or `None` for any other theme.
#[must_use]
pub fn graphite_canvas(theme: &Theme) -> Option<[u8; 3]> {
    spec_for(theme).map(|s| rgb8(s.canvas))
}

/// The grid of a Graphite theme, or `None` for any other theme.
#[must_use]
pub fn graphite_grid(theme: &Theme) -> Option<GridColors> {
    spec_for(theme).map(|s| GridColors {
        canvas: rgb8(s.canvas),
        minor: rgb8(s.grid_minor),
        major: rgb8(s.grid_major),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::config::{
        all_themes, builtin_theme, parse_theme_name, theme_canvas_background, AppConfig,
        UiThemeConfig,
    };
    use crate::ui::overlay::{
        theme_selection_colors, DEFAULT_CROSSING_COLOR, DEFAULT_WINDOW_COLOR,
    };
    use crate::ui::style::common::wcag_contrast;
    use crate::ui::style::fusion_theme::{
        fusion_black, fusion_white, FUSION_BLACK_CANVAS, FUSION_WHITE_CANVAS,
    };
    use iced::{Color, Theme};

    fn rgb(hex: u32) -> Color {
        Color::from_rgb8(
            ((hex >> 16) & 0xFF) as u8,
            ((hex >> 8) & 0xFF) as u8,
            (hex & 0xFF) as u8,
        )
    }

    fn bytes(hex: u32) -> [u8; 3] {
        [
            ((hex >> 16) & 0xFF) as u8,
            ((hex >> 8) & 0xFF) as u8,
            (hex & 0xFF) as u8,
        ]
    }

    /// One row of the UI2 token table (plan/phases/UI2.md), written out here
    /// independently of the implementation.
    struct Row {
        name: &'static str,
        theme: fn() -> Theme,
        is_dark: bool,
        frame: u32,
        panel: u32,
        raised: u32,
        border: u32,
        text: u32,
        text2: u32,
        accent: u32,
        on_accent: u32,
        success: u32,
        warning: u32,
        danger: u32,
        canvas: u32,
        grid_minor: u32,
        grid_major: u32,
        /// Not in the table: the active-button tint, chosen by the coordinator.
        primary_weak: u32,
    }

    fn rows() -> [Row; 3] {
        [
            Row {
                name: GRAPHITE_AMBER,
                theme: graphite_amber,
                is_dark: true,
                frame: 0x0F1114,
                panel: 0x171A1E,
                raised: 0x1F2328,
                border: 0x2E343B,
                text: 0xE6E9ED,
                text2: 0x9AA3AD,
                accent: 0xFFB020,
                on_accent: 0x1A1405,
                success: 0x4CC38A,
                warning: 0xFF8A3D,
                danger: 0xFF7B6B,
                canvas: 0x0B0D10,
                grid_minor: 0x13161A,
                grid_major: 0x1C2127,
                primary_weak: 0x3A2C0F,
            },
            Row {
                name: GRAPHITE_BLUE,
                theme: graphite_blue,
                is_dark: true,
                frame: 0x0F1114,
                panel: 0x171A1E,
                raised: 0x1F2328,
                border: 0x2E343B,
                text: 0xE6E9ED,
                text2: 0x9AA3AD,
                accent: 0x4C9EFF,
                on_accent: 0x07121F,
                success: 0x4CC38A,
                warning: 0xFFB020,
                danger: 0xFF7B6B,
                canvas: 0x0B0D10,
                grid_minor: 0x13161A,
                grid_major: 0x1C2127,
                primary_weak: 0x12304F,
            },
            Row {
                name: GRAPHITE_LIGHT,
                theme: graphite_light,
                is_dark: false,
                frame: 0xE4E7EB,
                panel: 0xF4F5F7,
                raised: 0xFFFFFF,
                border: 0xC5CBD2,
                text: 0x1B1F24,
                text2: 0x59636E,
                accent: 0x1F6FD1,
                on_accent: 0xFFFFFF,
                success: 0x1E8E5A,
                warning: 0xA35F00,
                danger: 0xC93A2E,
                canvas: 0x1B1F24,
                grid_minor: 0x242930,
                grid_major: 0x2E343B,
                primary_weak: 0xD6E6FA,
            },
        ]
    }

    #[test]
    fn there_are_exactly_three_graphite_themes_in_the_registry() {
        let graphite: Vec<String> = all_themes()
            .iter()
            .map(|t| t.to_string())
            .filter(|n| n.starts_with("Graphite"))
            .collect();
        assert_eq!(
            graphite,
            vec![GRAPHITE_AMBER, GRAPHITE_BLUE, GRAPHITE_LIGHT]
        );
        assert_eq!(graphite_themes().len(), 3);
    }

    /// Every Graphite theme is offered under the name it persists as, and that
    /// name resolves back to it, exactly as the Fusion pair does.
    #[test]
    fn graphite_names_persist_and_resolve_to_their_themes() {
        for row in rows() {
            let theme = (row.theme)();
            assert_eq!(theme.to_string(), row.name);
            assert_eq!(
                parse_theme_name(row.name),
                Some(theme.clone()),
                "{} must resolve",
                row.name
            );
            assert_eq!(builtin_theme(row.name), Some(theme.clone()));
        }
    }

    /// Every token of the UI2 table lands on the pair that carries it.
    #[test]
    fn palettes_carry_the_ui2_tokens_exactly() {
        for row in rows() {
            let theme = (row.theme)();
            let p = theme.palette();
            let n = row.name;
            assert_eq!(p.is_dark, row.is_dark, "{n} is_dark");

            // frame -> tab strip, title, status; panel -> ribbon, palettes;
            // raised -> inputs, cards.
            assert_eq!(p.background.weakest.color, rgb(row.frame), "{n} frame");
            assert_eq!(p.background.base.color, rgb(row.panel), "{n} panel");
            assert_eq!(p.background.weak.color, rgb(row.raised), "{n} raised");
            // border / hover: the border tone is the neutral (dividers, outlines)
            // and the hover tone is strong.
            assert_eq!(p.background.neutral.color, rgb(row.border), "{n} border");
            assert_eq!(p.background.strong.color, rgb(row.border), "{n} hover");

            for (label, pair) in [
                ("weakest", p.background.weakest),
                ("weaker", p.background.weaker),
                ("base", p.background.base),
                ("weak", p.background.weak),
                ("neutral", p.background.neutral),
                ("strong", p.background.strong),
                ("stronger", p.background.stronger),
                ("strongest", p.background.strongest),
            ] {
                assert_eq!(pair.text, rgb(row.text), "{n} {label} text");
            }

            assert_eq!(p.secondary.base.color, rgb(row.text2), "{n} text2");
            assert_eq!(p.primary.base.color, rgb(row.accent), "{n} accent");
            assert_eq!(p.primary.base.text, rgb(row.on_accent), "{n} on accent");
            assert_eq!(
                p.primary.weak.color,
                rgb(row.primary_weak),
                "{n} primary weak"
            );
            assert_eq!(p.success.base.color, rgb(row.success), "{n} success");
            assert_eq!(p.warning.base.color, rgb(row.warning), "{n} warning");
            assert_eq!(p.danger.base.color, rgb(row.danger), "{n} danger");

            assert_eq!(
                theme_canvas_background(&theme),
                bytes(row.canvas),
                "{n} canvas"
            );
            assert_eq!(
                graphite_grid(&theme),
                Some(GridColors {
                    canvas: bytes(row.canvas),
                    minor: bytes(row.grid_minor),
                    major: bytes(row.grid_major),
                }),
                "{n} grid"
            );
        }
    }

    /// The accent tint is the active-button and active-toggle background, so
    /// the accent icon and the text must both read on it. Graphite themes only.
    #[test]
    fn primary_weak_keeps_accent_and_text_readable() {
        for theme in graphite_themes() {
            let p = theme.palette();
            let accent = wcag_contrast(p.primary.base.color, p.primary.weak.color);
            assert!(
                accent >= 3.0,
                "{theme}: accent on primary.weak is {accent:.2}:1, below 3:1"
            );
            let text = wcag_contrast(p.primary.weak.text, p.primary.weak.color);
            assert!(
                text >= 4.5,
                "{theme}: text on primary.weak is {text:.2}:1, below 4.5:1"
            );
        }
    }

    /// Body text meets AA on every surface, and each swatch reads on its own
    /// base, weak and strong tones.
    #[test]
    fn graphite_text_meets_aa_on_every_surface() {
        for theme in graphite_themes() {
            let p = theme.palette();
            for (label, pair) in [
                ("weakest", p.background.weakest),
                ("weaker", p.background.weaker),
                ("base", p.background.base),
                ("weak", p.background.weak),
                ("neutral", p.background.neutral),
                ("strong", p.background.strong),
                ("stronger", p.background.stronger),
                ("strongest", p.background.strongest),
            ] {
                let c = wcag_contrast(pair.text, pair.color);
                assert!(c >= 4.5, "{theme} {label} text is {c:.2}:1, below AA");
            }
            for (label, swatch) in [
                ("primary", p.primary),
                ("secondary", p.secondary),
                ("success", p.success),
                ("warning", p.warning),
                ("danger", p.danger),
            ] {
                let base = wcag_contrast(swatch.base.text, swatch.base.color);
                assert!(
                    base >= 3.0,
                    "{theme} {label} base is {base:.2}:1, below 3:1"
                );
                let weak = wcag_contrast(swatch.weak.text, swatch.weak.color);
                assert!(weak >= 4.5, "{theme} {label} weak is {weak:.2}:1, below AA");
                let strong = wcag_contrast(swatch.strong.text, swatch.strong.color);
                assert!(
                    strong >= 4.5,
                    "{theme} {label} strong is {strong:.2}:1, below AA"
                );
            }
        }
    }

    /// The default for a fresh install is Graphite Amber, through the same
    /// config path a settings file takes.
    #[test]
    fn fresh_installs_open_in_graphite_amber() {
        let cfg = UiThemeConfig::default();
        assert_eq!(cfg.name, GRAPHITE_AMBER);
        assert_eq!(cfg.to_iced(), graphite_amber());
        assert_eq!(AppConfig::default().theme.to_iced(), graphite_amber());
    }

    /// Each Graphite theme draws its own canvas from its token; the existing
    /// canvases stay as they were.
    #[test]
    fn graphite_canvases_come_from_the_table_and_existing_canvases_are_unchanged() {
        assert_eq!(
            theme_canvas_background(&graphite_amber()),
            [0x0B, 0x0D, 0x10]
        );
        assert_eq!(
            theme_canvas_background(&graphite_blue()),
            [0x0B, 0x0D, 0x10]
        );
        assert_eq!(
            theme_canvas_background(&graphite_light()),
            [0x1B, 0x1F, 0x24]
        );
        assert_eq!(theme_canvas_background(&Theme::Dark), [32, 34, 37]);
        assert_eq!(theme_canvas_background(&Theme::Oxocarbon), [22, 22, 22]);
        assert_eq!(
            theme_canvas_background(&fusion_black()),
            FUSION_BLACK_CANVAS
        );
        assert_eq!(
            theme_canvas_background(&fusion_white()),
            FUSION_WHITE_CANVAS
        );
    }

    /// Selection-window colours are keyed by the iced variant. Graphite is a
    /// `Custom` theme, so it falls to the shared defaults, as intended.
    #[test]
    fn graphite_keeps_the_fixed_selection_colours() {
        for theme in graphite_themes() {
            assert_eq!(
                theme_selection_colors(&theme),
                (DEFAULT_CROSSING_COLOR, DEFAULT_WINDOW_COLOR),
                "{theme} selection colours must stay AutoCAD-fixed"
            );
        }
    }
}
