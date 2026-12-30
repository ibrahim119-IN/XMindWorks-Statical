//! Consolidated user configuration. Native builds use one grouped JSON file
//! (`<config>/OpenCADStudio/settings.json`); web builds keep the same JSON in
//! `localStorage`. It holds every app preference except the command aliases,
//! which use native `ocad.pgp` or a separate web storage key. Serialized via
//! serde so the data is structured and grouped, replacing the former scattered
//! flat stores (`settings.txt` / `recent.txt` / `recent_limit.txt` /
//! `statusbar.txt` / `ribbon.txt` / `plot.txt`).

use serde::{Deserialize, Serialize};

use super::settings::UserSettings;
use crate::ui::ribbon::CollapseMode;
use crate::ui::statusbar::statusbar_config::StatusBarConfig;
use crate::ui::style::graphite_theme::{self, GridColors};
use crate::ui::window::plot::PlotDialogState;

/// The whole persisted config, grouped into top-level sections.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub structural_style: crate::structural::style::StructStyle,
    /// The layout `structural_style` was saved for. A file written before the
    /// field existed reads 0 ([`crate::structural::style::STYLE_VERSION`]).
    #[serde(default)]
    pub structural_style_version: u32,
    /// Input modes, backup, plugin lists, viewport background colours, …
    pub settings: UserSettings,
    /// Iced theme selection and the six base colours used by a custom theme.
    pub theme: UiThemeConfig,
    /// Recent-files list + retained count.
    pub recent: RecentConfig,
    /// Last selected section on the tabbed Start page.
    pub start: StartConfig,
    /// Which status-bar pills the user has hidden.
    pub statusbar: StatusBarConfig,
    /// General edge-stack dock layout (which panels are docked, side, order,
    /// width and auto-collapse) for the Properties panel and block palette.
    pub dock: crate::ui::dock::DockState,
    /// Add a newly selected annotation scale to existing annotative objects.
    pub annotation_auto_scale: i8,
    /// SELECTIONANNODISPLAY: show the other scale representations of a selected
    /// annotative object.
    pub selection_anno_display: bool,
    /// Ribbon collapse density.
    pub ribbon: RibbonConfig,
    /// Print dialog preferences (only the persisted fields; runtime state is
    /// skipped by `PlotDialogState`'s serde attributes).
    pub plot: PlotDialogState,
    /// Complete editable keyboard shortcut table.
    pub shortcuts: ShortcutConfig,
    /// Model space background, grid, and selection appearance.
    pub model_space: ModelSpaceThemeConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            structural_style: crate::structural::style::StructStyle::default(),
            structural_style_version: crate::structural::style::STYLE_VERSION,
            settings: UserSettings::default(),
            theme: UiThemeConfig::default(),
            recent: RecentConfig::default(),
            start: StartConfig::default(),
            statusbar: StatusBarConfig::default(),
            dock: crate::ui::dock::DockState::default(),
            annotation_auto_scale: -4,
            selection_anno_display: true,
            ribbon: RibbonConfig::default(),
            plot: PlotDialogState::default(),
            shortcuts: ShortcutConfig::default(),
            model_space: ModelSpaceThemeConfig::default(),
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShortcutConfig {
    pub bindings: std::collections::BTreeMap<String, String>,
    /// Chords of the shipped bindings added after the first saved tables
    /// existed, each decided once on load: merged in, or left alone because
    /// the user bound the chord. A chord listed here is never added again, so
    /// a default the user deleted stays deleted.
    #[serde(default)]
    pub merged_defaults: Vec<String>,
}

impl Default for ShortcutConfig {
    fn default() -> Self {
        Self {
            bindings: super::shortcuts::default_bindings(),
            merged_defaults: Vec::new(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum DockSide {
    Left,
    Right,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiThemeConfig {
    pub name: String,
    pub palette: UiThemePalette,
}

impl Default for UiThemeConfig {
    /// Fresh installs open in Graphite Amber, with the six colours that Options
    /// writes when Graphite Amber is chosen (its seed), so the hex values shown
    /// match the active theme.
    fn default() -> Self {
        let theme = graphite_theme::graphite_amber();
        Self {
            name: theme.to_string(),
            palette: UiThemePalette::from_iced(theme.seed()),
        }
    }
}

impl UiThemeConfig {
    pub fn to_iced(&self) -> iced::Theme {
        if self.name == "Custom" {
            iced::Theme::custom("Custom", self.palette.to_iced())
        } else {
            builtin_theme(&self.name).unwrap_or(iced::Theme::Oxocarbon)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiThemePalette {
    pub background: [u8; 3],
    pub text: [u8; 3],
    pub primary: [u8; 3],
    pub success: [u8; 3],
    pub warning: [u8; 3],
    pub danger: [u8; 3],
}

impl Default for UiThemePalette {
    fn default() -> Self {
        Self::from_iced(iced::Theme::Oxocarbon.seed())
    }
}

impl UiThemePalette {
    pub fn from_iced(palette: iced::theme::palette::Seed) -> Self {
        Self {
            background: color_to_rgb(palette.background),
            text: color_to_rgb(palette.text),
            primary: color_to_rgb(palette.primary),
            success: color_to_rgb(palette.success),
            warning: color_to_rgb(palette.warning),
            danger: color_to_rgb(palette.danger),
        }
    }

    pub fn to_iced(self) -> iced::theme::palette::Seed {
        iced::theme::palette::Seed {
            background: rgb_to_color(self.background),
            text: rgb_to_color(self.text),
            primary: rgb_to_color(self.primary),
            success: rgb_to_color(self.success),
            warning: rgb_to_color(self.warning),
            danger: rgb_to_color(self.danger),
        }
    }

    pub fn hex_values(self) -> [String; 6] {
        [
            rgb_to_hex(self.background),
            rgb_to_hex(self.text),
            rgb_to_hex(self.primary),
            rgb_to_hex(self.success),
            rgb_to_hex(self.warning),
            rgb_to_hex(self.danger),
        ]
    }

    pub fn set_hex(&mut self, index: usize, value: &str) -> bool {
        let Some(rgb) = parse_hex(value) else {
            return false;
        };
        match index {
            0 => self.background = rgb,
            1 => self.text = rgb,
            2 => self.primary = rgb,
            3 => self.success = rgb,
            4 => self.warning = rgb,
            5 => self.danger = rgb,
            _ => return false,
        }
        true
    }
}

/// Every theme the user may pick: iced's built-ins, then the Fusion pair and
/// the Graphite trio. The custom themes are `Theme::Custom`, so they are not
/// in `iced::Theme::ALL`; anything enumerating themes for display or for test
/// coverage must use this instead, or they silently vanish from the list.
pub fn all_themes() -> Vec<iced::Theme> {
    iced::Theme::ALL
        .iter()
        .cloned()
        .chain(crate::ui::style::fusion_theme::fusion_themes())
        .chain(graphite_theme::graphite_themes())
        .collect()
}

pub fn builtin_theme(name: &str) -> Option<iced::Theme> {
    all_themes().into_iter().find(|theme| theme.to_string() == name)
}

fn color_to_rgb(color: iced::Color) -> [u8; 3] {
    [
        (color.r * 255.0).round() as u8,
        (color.g * 255.0).round() as u8,
        (color.b * 255.0).round() as u8,
    ]
}

fn rgb_to_color(rgb: [u8; 3]) -> iced::Color {
    iced::Color::from_rgb8(rgb[0], rgb[1], rgb[2])
}

pub(crate) fn rgb_to_hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

pub(crate) fn parse_hex(value: &str) -> Option<[u8; 3]> {
    let value = value.trim().strip_prefix('#').unwrap_or(value.trim());
    // Walk pairs of hex digits as chars: the old byte-length guard let a
    // 6-byte multibyte string (`aébé`) through to fixed-offset slices that
    // split a character. Exactly two digits per channel, or it is not a colour.
    let mut bytes = [0u8; 3];
    let mut chars = value.chars();
    for slot in &mut bytes {
        let high = chars.next()?.to_digit(16)?;
        let low = chars.next()?.to_digit(16)?;
        *slot = ((high << 4) | low) as u8;
    }
    if chars.next().is_some() {
        return None;
    }
    Some(bytes)
}

/// Canvas mode for Model space.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ModelSpaceMode {
    /// Canvas background dynamically follows the active UI theme.
    #[default]
    MatchTheme,
    /// Classic CAD dark charcoal canvas (#212830) regardless of UI theme.
    ClassicDark,
    /// Custom background colors specified by the user.
    Custom,
}

impl ModelSpaceMode {
    pub const ALL: [Self; 3] = [Self::MatchTheme, Self::ClassicDark, Self::Custom];

    pub fn label(self) -> &'static str {
        match self {
            Self::MatchTheme => "Match Theme",
            Self::ClassicDark => "Classic CAD Dark",
            Self::Custom => "Custom",
        }
    }
}

/// Standard classic CAD dark charcoal background [33, 40, 48].
pub const CLASSIC_CAD_DARK_BG: [u8; 3] = [33, 40, 48];

/// Standard paper space sheet background [255, 255, 255].
pub const DEFAULT_PAPER_BG: [u8; 3] = [255, 255, 255];

/// Standard paper space desk surround [138, 138, 138].
pub const DEFAULT_DESK_BG: [u8; 3] = [138, 138, 138];

/// Persistent configuration for Model Space appearance and selection visual effects.
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelSpaceThemeConfig {
    /// How the canvas background is determined.
    pub mode: ModelSpaceMode,
    /// Custom model space canvas background [R, G, B] (0–255).
    pub custom_bg: Option<[u8; 3]>,
    /// Custom paper space sheet background [R, G, B] (0–255).
    pub custom_paper_bg: Option<[u8; 3]>,
    /// Custom paper space desk/surround background [R, G, B] (0–255).
    pub custom_desk_bg: Option<[u8; 3]>,
    /// Grid opacity percentage (5–100, default 18%).
    pub grid_opacity: u8,
    /// SELECTIONAREA: whether selection marquees have a translucent shaded fill.
    pub selection_area: bool,
    /// SELECTIONAREAOPACITY: transparency percentage of selection areas (0–100, AutoCAD default 25%).
    pub selection_opacity: u8,
    /// WINDOWSAREACOLOR: ACI index (0 = Theme Primary, 1..=255 = ACI).
    pub selection_window_color: u8,
    /// CROSSINGAREACOLOR: ACI index (0 = Theme Success, 1..=255 = ACI).
    pub selection_crossing_color: u8,
    /// SELECTIONEFFECTCOLOR: ACI index for selected entities highlight (0 = Theme Primary, 1..=255 = ACI).
    pub selection_highlight_color: u8,
    /// SELECTIONEFFECT: whether selected objects glow with solid highlight (true) or dash (false).
    pub selection_effect: bool,
    /// SELECTIONPREVIEW bitmask: 1 = idle, 2 = during a command, 3 = both.
    pub selection_preview: u8,
    /// GRIPSIZE: grip marker half-size in pixels (1–25, default 5).
    pub grip_size: u8,
    /// GRIPCOLOR: unselected grip ACI color (0 = AutoCAD blue, 1..=255 = ACI).
    pub grip_color: u8,
    /// GRIPHOT: selected/hot grip ACI color (0 = AutoCAD red, 1..=255 = ACI).
    pub grip_hot: u8,
    /// GRIPHOVER: hovered/warm grip ACI color (0 = AutoCAD pink-red, 1..=255 = ACI).
    pub grip_hover: u8,
}

impl Default for ModelSpaceThemeConfig {
    fn default() -> Self {
        Self {
            mode: ModelSpaceMode::MatchTheme,
            custom_bg: None,
            custom_paper_bg: None,
            custom_desk_bg: None,
            grid_opacity: 18,
            selection_area: true,
            selection_opacity: 25,
            selection_window_color: 0,
            selection_crossing_color: 0,
            selection_highlight_color: 0,
            selection_effect: true,
            selection_preview: 3,
            grip_size: 5,
            grip_color: 0,
            grip_hot: 0,
            grip_hover: 0,
        }
    }
}

impl ModelSpaceThemeConfig {
    /// Resolve active model space canvas background as [f32; 4] based on current theme.
    pub fn resolve_model_bg(&self, theme: &iced::Theme) -> [f32; 4] {
        let rgb = match self.mode {
            ModelSpaceMode::MatchTheme => theme_canvas_background(theme),
            ModelSpaceMode::ClassicDark => CLASSIC_CAD_DARK_BG,
            ModelSpaceMode::Custom => self.custom_bg.unwrap_or(CLASSIC_CAD_DARK_BG),
        };
        [
            rgb[0] as f32 / 255.0,
            rgb[1] as f32 / 255.0,
            rgb[2] as f32 / 255.0,
            1.0,
        ]
    }

    /// Grid line colours the theme owns for the canvas being drawn. Only a
    /// Graphite theme on its own canvas (model space, MatchTheme) has them;
    /// paper space, a custom canvas and every other theme keep the grid
    /// computed from the canvas luminance.
    pub fn resolve_grid_colors(&self, theme: &iced::Theme, paper: bool) -> Option<GridColors> {
        if paper || self.mode != ModelSpaceMode::MatchTheme {
            return None;
        }
        graphite_theme::graphite_grid(theme)
    }

    /// Resolve active paper space sheet background as [f32; 4].
    pub fn resolve_paper_bg(&self) -> [f32; 4] {
        let rgb = self.custom_paper_bg.unwrap_or(DEFAULT_PAPER_BG);
        [
            rgb[0] as f32 / 255.0,
            rgb[1] as f32 / 255.0,
            rgb[2] as f32 / 255.0,
            1.0,
        ]
    }

    /// Resolve active paper space desk surround background as [f32; 4].
    pub fn resolve_desk_bg(&self) -> [f32; 4] {
        let rgb = self.custom_desk_bg.unwrap_or(DEFAULT_DESK_BG);
        [
            rgb[0] as f32 / 255.0,
            rgb[1] as f32 / 255.0,
            rgb[2] as f32 / 255.0,
            1.0,
        ]
    }

    /// Resolve active selection highlight overlay color as [f32; 4].
    pub fn resolve_selection_color(&self) -> [f32; 4] {
        if self.selection_highlight_color == 0 {
            crate::scene::model::wire_model::WireModel::SELECTED
        } else if let Some((r, g, b)) = codec::types::aci_table::aci_to_rgb(self.selection_highlight_color) {
            [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0]
        } else {
            crate::scene::model::wire_model::WireModel::SELECTED
        }
    }
}

/// Default canvas background for a given theme variant.
pub fn theme_canvas_background(theme: &iced::Theme) -> [u8; 3] {
    match theme {
        iced::Theme::Light => [255, 255, 255],
        iced::Theme::SolarizedLight => [253, 246, 227],
        iced::Theme::GruvboxLight => [251, 241, 199],
        iced::Theme::TokyoNightLight => [225, 226, 231],
        iced::Theme::KanagawaLotus => [242, 236, 222],
        iced::Theme::Dark => [32, 34, 37],
        iced::Theme::Dracula => [40, 42, 54],
        iced::Theme::Nord => [46, 52, 64],
        iced::Theme::SolarizedDark => [0, 43, 54],
        iced::Theme::GruvboxDark => [40, 40, 40],
        iced::Theme::TokyoNight => [26, 27, 38],
        iced::Theme::TokyoNightStorm => [36, 40, 59],
        iced::Theme::KanagawaWave => [31, 31, 40],
        iced::Theme::KanagawaDragon => [24, 26, 28],
        iced::Theme::Moonfly => [8, 18, 24],
        iced::Theme::Nightfly => [1, 22, 39],
        iced::Theme::Oxocarbon => [22, 22, 22],
        iced::Theme::Ferra => [43, 41, 46],
        // The Fusion pair deliberately breaks the "canvas follows chrome"
        // rule: black chrome is paired with a white canvas, so falling
        // through to the palette below would paint model space black and
        // undo the whole point of the theme. The Graphite themes carry their
        // own canvas tokens for the same reason.
        other => match crate::ui::style::fusion_theme::fusion_canvas(other)
            .or_else(|| graphite_theme::graphite_canvas(other))
        {
            Some(rgb) => rgb,
            None => color_to_rgb(other.palette().background.base.color),
        },
    }
}

/// Parse a flexible theme name string into a theme in [`all_themes`].
/// Matches by display name, ignoring case, whitespace, underscores and dashes,
/// so `Tokyo Night Storm`, `tokyo-night-storm` and `TOKYONIGHTSTORM` all resolve.
pub fn parse_theme_name(s: &str) -> Option<iced::Theme> {
    let wanted = normalize_theme_name(s);
    all_themes()
        .into_iter()
        .find(|theme| normalize_theme_name(&theme.to_string()) == wanted)
}

fn normalize_theme_name(s: &str) -> String {
    s.chars()
        .filter(|c| !c.is_whitespace() && *c != '_' && *c != '-')
        .flat_map(|c| c.to_uppercase())
        .collect()
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecentConfig {
    /// Recently opened file paths, newest first.
    pub files: Vec<String>,
    /// How many recent files to keep.
    pub limit: usize,
}

impl Default for RecentConfig {
    fn default() -> Self {
        Self {
            files: Vec::new(),
            limit: super::recent::RECENT_DEFAULT,
        }
    }
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct StartConfig {
    pub section: super::StartSection,
}

#[derive(Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct RibbonConfig {
    pub collapse: CollapseMode,
}

/// What the startup read of the saved settings found.
pub struct ConfigLoad {
    /// The saved settings, or all-defaults when nothing usable was saved.
    pub config: AppConfig,
    /// A command-line message when a saved file existed but could not be read
    /// or parsed. The original bytes were copied aside first (see `load_from`).
    pub warning: Option<String>,
    /// True when such a file could not be copied aside. Saving is then held
    /// back, so the first preference change cannot replace the only copy.
    pub hold_saves: bool,
}

impl AppConfig {
    /// Read the saved config. A missing file gives the defaults silently. A file
    /// that exists but cannot be read or parsed is kept (see `load_from`).
    /// Unknown or missing fields fall back to their section defaults via
    /// `#[serde(default)]`.
    pub fn load() -> ConfigLoad {
        #[cfg(not(target_arch = "wasm32"))]
        {
            match config_path() {
                Some(path) => Self::load_from(&path),
                None => ConfigLoad {
                    config: Self::default(),
                    warning: None,
                    hold_saves: false,
                },
            }
        }

        #[cfg(target_arch = "wasm32")]
        {
            let storage = web_sys::window()
                .and_then(|window| window.local_storage().ok().flatten());
            let body = storage
                .as_ref()
                .and_then(|storage| storage.get_item(WEB_CONFIG_KEY).ok().flatten());
            match body {
                None => ConfigLoad {
                    config: Self::default(),
                    warning: None,
                    hold_saves: false,
                },
                Some(body) => match serde_json::from_str(&body) {
                    Ok(config) => ConfigLoad {
                        config,
                        warning: None,
                        hold_saves: false,
                    },
                    Err(error) => {
                        // Keep the stored text under a second key before the
                        // first preference save replaces it.
                        let backup = format!("{WEB_CONFIG_KEY}.corrupt-{}", unix_millis());
                        let kept = storage
                            .as_ref()
                            .map(|storage| storage.set_item(&backup, &body).is_ok())
                            .unwrap_or(false);
                        damaged_load(&format!("saved settings: {error}"), kept.then_some(backup))
                    }
                },
            }
        }
    }

    /// Read the config at `path`. A missing file gives the defaults silently.
    /// A file that cannot be read or parsed is copied aside to
    /// `settings.json.corrupt-<millis>` before the defaults are used, so the
    /// first save cannot destroy it; the returned warning names that copy. If
    /// the copy fails, `hold_saves` is set instead.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn load_from(path: &std::path::Path) -> ConfigLoad {
        let body = match std::fs::read_to_string(path) {
            Ok(body) => body,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return ConfigLoad {
                    config: Self::default(),
                    warning: None,
                    hold_saves: false,
                };
            }
            Err(error) => {
                return damaged_load(
                    &format!("{}: {error}", path.display()),
                    copy_damaged_aside(path),
                );
            }
        };
        match serde_json::from_str(&body) {
            Ok(config) => ConfigLoad {
                config,
                warning: None,
                hold_saves: false,
            },
            Err(error) => damaged_load(
                &format!("{}: {error}", path.display()),
                copy_damaged_aside(path),
            ),
        }
    }

    /// Persist the config as JSON. Does nothing under `cfg(test)`: the path is
    /// the developer's own settings file, and the suite builds whole
    /// applications and changes preferences on them.
    pub fn save(&self) -> Result<(), String> {
        if cfg!(test) {
            return Ok(());
        }

        #[cfg(not(target_arch = "wasm32"))]
        {
            let path = config_path().ok_or_else(|| {
                "the settings folder is not available, so preferences are not saved".to_string()
            })?;
            self.save_to(&path)
        }

        #[cfg(target_arch = "wasm32")]
        {
            let json = serde_json::to_string(self).map_err(|e| e.to_string())?;
            let storage = web_sys::window()
                .and_then(|window| window.local_storage().ok().flatten())
                .ok_or_else(|| "browser storage is not available".to_string())?;
            storage
                .set_item(WEB_CONFIG_KEY, &json)
                .map_err(|_| "browser storage refused the settings".to_string())
        }
    }

    /// Write the config to `path` through a temporary file that is then renamed
    /// over it, so an interrupted or failed write leaves the previous file
    /// intact. A failure is returned, never dropped.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn save_to(&self, path: &std::path::Path) -> Result<(), String> {
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        let temp = path.with_extension("json.tmp");
        std::fs::write(&temp, json).map_err(|e| format!("{}: {e}", temp.display()))?;
        std::fs::rename(&temp, path).map_err(|e| format!("{}: {e}", path.display()))
    }
}

/// A load result for a saved file that exists but cannot be used. `backup` is
/// the copy that holds the original bytes, or `None` when the copy failed.
fn damaged_load(reason: &str, backup: Option<String>) -> ConfigLoad {
    match backup {
        Some(backup) => ConfigLoad {
            config: AppConfig::default(),
            warning: Some(format!(
                "Saved settings could not be read ({reason}). The original is kept as {backup}; default settings are in use."
            )),
            hold_saves: false,
        },
        None => ConfigLoad {
            config: AppConfig::default(),
            warning: Some(format!(
                "Saved settings could not be read ({reason}) and could not be copied aside. Preference changes are not saved until the file is fixed or removed."
            )),
            hold_saves: true,
        },
    }
}

/// Copy a damaged settings file next to itself and return the copy's name.
#[cfg(not(target_arch = "wasm32"))]
fn copy_damaged_aside(path: &std::path::Path) -> Option<String> {
    let backup = path.with_file_name(format!(
        "{}.corrupt-{}",
        path.file_name()?.to_string_lossy(),
        unix_millis()
    ));
    std::fs::copy(path, &backup).ok()?;
    Some(backup.display().to_string())
}

fn unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

#[cfg(target_arch = "wasm32")]
const WEB_CONFIG_KEY: &str = "opencadstudio.settings";

#[cfg(not(target_arch = "wasm32"))]
fn config_path() -> Option<std::path::PathBuf> {
    Some(crate::config::config_dir()?.join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_model_space_defaults() {
        let cfg = ModelSpaceThemeConfig::default();
        assert_eq!(cfg.mode, ModelSpaceMode::MatchTheme);
        assert_eq!(cfg.custom_bg, None);
        assert_eq!(cfg.custom_paper_bg, None);
        assert_eq!(cfg.grid_opacity, 18);
        assert!(cfg.selection_area);
        assert_eq!(cfg.selection_opacity, 25);
        assert_eq!(cfg.selection_window_color, 0);
        assert_eq!(cfg.selection_crossing_color, 0);
        assert_eq!(cfg.selection_highlight_color, 0);
        assert!(cfg.selection_effect);
        assert_eq!(cfg.selection_preview, 3);
    }

    #[test]
    fn test_resolve_model_bg_match_theme() {
        let cfg = ModelSpaceThemeConfig {
            mode: ModelSpaceMode::MatchTheme,
            ..Default::default()
        };
        // Light theme should produce pure white background [1.0, 1.0, 1.0, 1.0]
        let light_bg = cfg.resolve_model_bg(&iced::Theme::Light);
        assert_eq!(light_bg, [1.0, 1.0, 1.0, 1.0]);

        // Oxocarbon theme should produce dark background
        let oxo_bg = cfg.resolve_model_bg(&iced::Theme::Oxocarbon);
        assert!((oxo_bg[0] - 22.0 / 255.0).abs() < 1e-4);
        assert!((oxo_bg[1] - 22.0 / 255.0).abs() < 1e-4);
        assert!((oxo_bg[2] - 22.0 / 255.0).abs() < 1e-4);
        assert_eq!(oxo_bg[3], 1.0);
    }

    #[test]
    fn test_resolve_model_bg_classic_dark() {
        let cfg = ModelSpaceThemeConfig {
            mode: ModelSpaceMode::ClassicDark,
            ..Default::default()
        };
        // Even with Light theme active, ClassicDark must stay locked to [33, 40, 48]
        let bg = cfg.resolve_model_bg(&iced::Theme::Light);
        assert!((bg[0] - 33.0 / 255.0).abs() < 1e-4);
        assert!((bg[1] - 40.0 / 255.0).abs() < 1e-4);
        assert!((bg[2] - 48.0 / 255.0).abs() < 1e-4);
        assert_eq!(bg[3], 1.0);
    }

    #[test]
    fn test_resolve_model_bg_custom() {
        let cfg = ModelSpaceThemeConfig {
            mode: ModelSpaceMode::Custom,
            custom_bg: Some([10, 20, 30]),
            ..Default::default()
        };
        let bg = cfg.resolve_model_bg(&iced::Theme::Light);
        assert!((bg[0] - 10.0 / 255.0).abs() < 1e-4);
        assert!((bg[1] - 20.0 / 255.0).abs() < 1e-4);
        assert!((bg[2] - 30.0 / 255.0).abs() < 1e-4);
    }

    #[test]
    fn test_model_space_config_serde_roundtrip() {
        let mut original = AppConfig::default();
        original.model_space.mode = ModelSpaceMode::Custom;
        original.model_space.custom_bg = Some([12, 34, 56]);
        original.model_space.grid_opacity = 45;
        original.model_space.selection_opacity = 35;
        original.model_space.selection_window_color = 5;

        let serialized = serde_json::to_string(&original).expect("serialize config");
        let deserialized: AppConfig = serde_json::from_str(&serialized).expect("deserialize config");

        assert_eq!(deserialized.model_space.mode, ModelSpaceMode::Custom);
        assert_eq!(deserialized.model_space.custom_bg, Some([12, 34, 56]));
        assert_eq!(deserialized.model_space.grid_opacity, 45);
        assert_eq!(deserialized.model_space.selection_opacity, 35);
        assert_eq!(deserialized.model_space.selection_window_color, 5);
    }

    #[test]
    fn test_parse_theme_name() {
        assert_eq!(parse_theme_name("light"), Some(iced::Theme::Light));
        assert_eq!(parse_theme_name("DARK"), Some(iced::Theme::Dark));
        assert_eq!(parse_theme_name("solarized light"), Some(iced::Theme::SolarizedLight));
        assert_eq!(parse_theme_name("tokyo-night-storm"), Some(iced::Theme::TokyoNightStorm));
        assert_eq!(parse_theme_name("Kanagawa_Lotus"), Some(iced::Theme::KanagawaLotus));
        assert_eq!(parse_theme_name("1"), None);
        assert_eq!(parse_theme_name("0"), None);
        assert_eq!(parse_theme_name("nonexistent_theme"), None);
    }

    /// Every theme the picker offers resolves from its own display name, which
    /// is what `theme.name` persists and what COLORSCHEME prints. Display names
    /// must also be distinct, or the persisted name would pick the wrong theme.
    #[test]
    fn every_theme_round_trips_through_parse_theme_name() {
        let mut seen = std::collections::BTreeSet::new();
        for theme in all_themes() {
            let name = theme.to_string();
            assert!(seen.insert(name.clone()), "{name} is offered twice");
            assert_eq!(
                parse_theme_name(&name),
                Some(theme.clone()),
                "{name} does not resolve from its display name"
            );
        }
        // Spacing, case and separators are still ignored, as before.
        assert_eq!(
            parse_theme_name("fusion_black"),
            Some(crate::ui::style::fusion_theme::fusion_black())
        );
        assert_eq!(
            parse_theme_name("catppuccin-mocha"),
            Some(iced::Theme::CatppuccinMocha)
        );
    }

    /// A fresh install shows the six colours that Options writes when Graphite
    /// Amber is chosen, so the hex values match the active theme and a first
    /// hex edit starts from Graphite Amber rather than Oxocarbon.
    #[test]
    fn fresh_install_palette_is_the_one_options_writes_for_graphite_amber() {
        use crate::ui::style::graphite_theme::GRAPHITE_AMBER;
        let fresh = crate::app::OpenCADStudio::new_for_test();

        // Choose another theme, then Graphite Amber, as the Options picker does.
        let mut picked = crate::app::OpenCADStudio::new_for_test();
        let _ = picked.update(crate::app::Message::OptionsThemeChanged("Dark".to_string()));
        let _ = picked.update(crate::app::Message::OptionsThemeChanged(
            GRAPHITE_AMBER.to_string(),
        ));

        assert!(
            fresh.ui_theme.palette == picked.ui_theme.palette,
            "a fresh install must hold the palette Options writes for Graphite Amber"
        );
        assert_eq!(fresh.theme_color_inputs, picked.theme_color_inputs);
        assert_eq!(
            fresh.theme_color_inputs,
            UiThemePalette::from_iced(fresh.active_theme.seed()).hex_values(),
            "the six hex values shown must be the active theme's own colours"
        );
    }

    /// Graphite grid lines belong to a Graphite theme on its own canvas: model
    /// space in MatchTheme. Paper space, a custom canvas and every other theme
    /// keep the grid computed from the canvas luminance, as before.
    #[test]
    fn graphite_grid_lines_follow_their_own_canvas_only() {
        use crate::ui::style::fusion_theme::{fusion_black, fusion_white};
        use crate::ui::style::graphite_theme::{graphite_amber, graphite_light, GridColors};
        let cfg = ModelSpaceThemeConfig::default();
        assert_eq!(
            cfg.resolve_grid_colors(&graphite_amber(), false),
            Some(GridColors {
                canvas: [0x0B, 0x0D, 0x10],
                minor: [0x13, 0x16, 0x1A],
                major: [0x1C, 0x21, 0x27],
            })
        );
        assert_eq!(
            cfg.resolve_grid_colors(&graphite_light(), false),
            Some(GridColors {
                canvas: [0x1B, 0x1F, 0x24],
                minor: [0x24, 0x29, 0x30],
                major: [0x2E, 0x34, 0x3B],
            })
        );
        assert_eq!(cfg.resolve_grid_colors(&graphite_amber(), true), None);

        let classic = ModelSpaceThemeConfig {
            mode: ModelSpaceMode::ClassicDark,
            ..Default::default()
        };
        assert_eq!(classic.resolve_grid_colors(&graphite_amber(), false), None);
        let custom = ModelSpaceThemeConfig {
            mode: ModelSpaceMode::Custom,
            custom_bg: Some([10, 20, 30]),
            ..Default::default()
        };
        assert_eq!(custom.resolve_grid_colors(&graphite_amber(), false), None);

        for theme in [
            iced::Theme::Dark,
            iced::Theme::Light,
            iced::Theme::Oxocarbon,
            fusion_black(),
            fusion_white(),
        ] {
            assert_eq!(
                cfg.resolve_grid_colors(&theme, false),
                None,
                "{theme} keeps its computed grid"
            );
        }
    }

    /// The old guard checked the BYTE length (`value.len() != 6`) but sliced
    /// at fixed byte offsets — a 6-byte multibyte string like `aébé` passed
    /// the guard and then split a character:
    /// `byte index 2 is not a char boundary; it is inside 'é'`. Pasting it
    /// into any Options colour field killed the process on the keystroke.
    #[test]
    fn test_parse_hex_rejects_multibyte_input_without_panicking() {
        for value in ["aébé", "#aébé", "éééééé", "#ébé#"] {
            assert_eq!(parse_hex(value), None, "{value} should not parse");
        }
        // Non-hex garbage and wrong lengths stay None.
        for value in ["gggggg", "a1b2c", "a1b2c34", "#GGHHII"] {
            assert_eq!(parse_hex(value), None, "{value} should not parse");
        }
        // Valid input keeps working, with and without '#', with whitespace.
        assert_eq!(parse_hex("a1b2c3"), Some([0xa1, 0xb2, 0xc3]));
        assert_eq!(parse_hex("#A1B2C3"), Some([0xa1, 0xb2, 0xc3]));
        assert_eq!(parse_hex("  000000  "), Some([0, 0, 0]));
    }

    /// A fresh scratch folder for one test's settings file.
    #[cfg(not(target_arch = "wasm32"))]
    fn scratch_dir(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ocs-config-test-{}-{tag}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn missing_settings_file_gives_defaults_without_warning() {
        let dir = scratch_dir("missing");
        let loaded = AppConfig::load_from(&dir.join("settings.json"));
        assert!(loaded.config == AppConfig::default());
        assert!(loaded.warning.is_none());
        assert!(!loaded.hold_saves);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn damaged_settings_file_is_copied_aside_and_reported() {
        let dir = scratch_dir("damaged");
        let path = dir.join("settings.json");
        let original = "{ \"settings\": ";
        std::fs::write(&path, original).unwrap();

        let loaded = AppConfig::load_from(&path);
        assert!(loaded.config == AppConfig::default());
        assert!(!loaded.hold_saves);
        let warning = loaded.warning.expect("a damaged file must be reported");
        assert!(warning.contains("settings.json"), "{warning}");

        let backups: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.file_name().unwrap().to_string_lossy().contains(".corrupt-"))
            .collect();
        assert_eq!(backups.len(), 1, "exactly one backup copy");
        assert_eq!(std::fs::read_to_string(&backups[0]).unwrap(), original);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn settings_that_cannot_be_copied_aside_hold_saves() {
        // A folder where the file should be: it cannot be read as a file and
        // cannot be copied, so nothing may be written over it.
        let dir = scratch_dir("unreadable");
        let path = dir.join("settings.json");
        std::fs::create_dir_all(&path).unwrap();

        let loaded = AppConfig::load_from(&path);
        assert!(loaded.config == AppConfig::default());
        assert!(loaded.warning.is_some());
        assert!(loaded.hold_saves);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn saved_settings_round_trip_through_a_file_without_temp_leftovers() {
        let dir = scratch_dir("roundtrip");
        let path = dir.join("settings.json");
        std::fs::write(&path, "previous contents").unwrap();

        let mut cfg = AppConfig::default();
        cfg.recent.files = vec!["C:/drawings/a.dwg".to_string()];
        cfg.save_to(&path).expect("save over an existing file");

        let loaded = AppConfig::load_from(&path);
        assert!(loaded.warning.is_none());
        assert!(loaded.config == cfg);
        assert!(!dir.join("settings.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn held_saves_leave_the_pending_change_unwritten() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        let before = app.last_saved_config.clone();
        app.config_hold_saves = true;
        app.recent_files.push(std::path::PathBuf::from("C:/drawings/held.dwg"));
        app.save_config();
        // Nothing was written, so the saved copy is still the one from before.
        assert!(app.last_saved_config == before);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn failed_settings_save_is_reported_not_dropped() {
        let dir = scratch_dir("save-error");
        let blocker = dir.join("not-a-folder");
        std::fs::write(&blocker, "x").unwrap();
        // The parent is a regular file, so the folder cannot be created.
        let result = AppConfig::default().save_to(&blocker.join("settings.json"));
        assert!(result.is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
