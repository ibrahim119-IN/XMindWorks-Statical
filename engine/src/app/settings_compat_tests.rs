//! Settings files written by earlier builds must keep loading, and keep their
//! values through a save, after the UI rebrand. Each fixture is a literal
//! settings.json body. It goes through `AppConfig::load_from`, the startup
//! loader, and `AppConfig::save_to`, the writer used on a preference change; the
//! saved file is then loaded again.
//!
//! Sections a file leaves out take their defaults (`#[serde(default)]`), and so
//! does every `settings` key a fixture does not list.

use crate::app::config::{builtin_theme, AppConfig, ModelSpaceMode};
use crate::app::StartSection;
use crate::ui::dock::PanelId;
use crate::ui::ribbon::CollapseMode;
use crate::ui::statusbar::statusbar_config::StatusPill;

/// A settings.json as the current build writes it, after a user picked Fusion
/// Black, compacted the ribbon, hid three status pills, rearranged the dock,
/// opened the Start page on Videos and chose the classic dark model space.
const FUSION_BLACK_SETTINGS: &str = r#"{
  "settings": {
    "spacemouse": { "enabled": true, "mode": "auto", "pan_speed": 100, "pan_reversed": false },
    "dyn_input": true,
    "dyn_mode": 3,
    "polar": false,
    "polar_increment_deg": 45.0,
    "osmode": 575,
    "cursor_type": "Crosshair",
    "grid_spacing_x": 10.0,
    "grid_spacing_y": 10.0,
    "language": "system",
    "default_save_format": "DWG 2018"
  },
  "theme": {
    "name": "Fusion Black",
    "palette": {
      "background": [35, 35, 35],
      "text": [208, 208, 208],
      "primary": [0, 180, 255],
      "success": [0, 193, 90],
      "warning": [190, 149, 255],
      "danger": [246, 45, 15]
    }
  },
  "recent": { "files": ["L:/Drawings/site-plan.dwg"], "limit": 20 },
  "start": { "section": "Videos" },
  "statusbar": { "hidden": ["Coords", "Scale", "QuickProps"] },
  "dock": {
    "left": ["block_palette"],
    "right": ["properties"],
    "panels": {
      "properties": { "width": 320.0, "auto_collapse": true },
      "block_palette": { "width": 260.0, "auto_collapse": false }
    }
  },
  "annotation_auto_scale": -4,
  "selection_anno_display": true,
  "ribbon": { "collapse": "Compact" },
  "model_space": {
    "mode": "ClassicDark",
    "custom_bg": null,
    "custom_paper_bg": null,
    "custom_desk_bg": null,
    "grid_opacity": 18,
    "selection_area": true,
    "selection_opacity": 25,
    "selection_window_color": 0,
    "selection_crossing_color": 0,
    "selection_highlight_color": 0,
    "selection_effect": true,
    "selection_preview": 3,
    "grip_size": 5,
    "grip_color": 0,
    "grip_hot": 0,
    "grip_hover": 0
  }
}"#;

/// An older file that names the Oxocarbon theme and leaves most sections out.
const OXOCARBON_SETTINGS: &str = r#"{
  "settings": { "dyn_input": false },
  "theme": {
    "name": "Oxocarbon",
    "palette": {
      "background": [35, 35, 35],
      "text": [208, 208, 208],
      "primary": [0, 180, 255],
      "success": [0, 193, 90],
      "warning": [190, 149, 255],
      "danger": [246, 45, 15]
    }
  },
  "start": { "section": "Discussions" }
}"#;

/// A file from a build with a theme this build does not have, a Start section
/// that was removed (Supporters), and a ribbon key this build does not know.
const FUTURE_THEME_SETTINGS: &str = r#"{
  "theme": {
    "name": "Graphite Future 2031",
    "palette": {
      "background": [35, 35, 35],
      "text": [208, 208, 208],
      "primary": [0, 180, 255],
      "success": [0, 193, 90],
      "warning": [190, 149, 255],
      "danger": [246, 45, 15]
    }
  },
  "start": { "section": "Supporters" },
  "ribbon": { "collapse": "Collapsed", "density": "dense" }
}"#;

/// A scratch directory for one test, removed when the test ends.
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "tyrex-settings-compat-{tag}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create scratch directory");
        Self(dir)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Writes `body` as a settings file and loads it with the startup loader. The
/// load must be clean: no warning, and no copy set aside.
fn load_clean(scratch: &Scratch, body: &str) -> AppConfig {
    let path = scratch.0.join("settings.json");
    std::fs::write(&path, body).expect("write fixture");
    let loaded = AppConfig::load_from(&path);
    assert!(
        loaded.warning.is_none(),
        "fixture did not load cleanly: {:?}",
        loaded.warning
    );
    assert!(!loaded.hold_saves, "fixture held saves");
    loaded.config
}

/// Saves `config` with the app's writer, then loads the saved file again.
/// Returns the saved JSON and the reloaded config.
fn save_then_reload(scratch: &Scratch, config: &AppConfig) -> (serde_json::Value, AppConfig) {
    let path = scratch.0.join("saved-settings.json");
    config.save_to(&path).expect("save settings");
    let json: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&path).expect("read saved settings"))
            .expect("saved settings are JSON");
    let reloaded = AppConfig::load_from(&path);
    assert!(
        reloaded.warning.is_none(),
        "saved settings did not reload: {:?}",
        reloaded.warning
    );
    (json, reloaded.config)
}

#[test]
fn fusion_black_settings_load_with_every_value_and_save_them_back() {
    let scratch = Scratch::new("fusion");
    let cfg = load_clean(&scratch, FUSION_BLACK_SETTINGS);

    assert_eq!(cfg.theme.name, "Fusion Black");
    assert_eq!(cfg.theme.to_iced().to_string(), "Fusion Black");
    assert_eq!(cfg.ribbon.collapse, CollapseMode::Compact);
    assert!(!cfg.statusbar.is_visible(StatusPill::Coords));
    assert!(!cfg.statusbar.is_visible(StatusPill::Scale));
    assert!(!cfg.statusbar.is_visible(StatusPill::QuickProps));
    assert!(cfg.statusbar.is_visible(StatusPill::Dyn));
    assert!(cfg.statusbar.is_visible(StatusPill::Ortho));
    assert_eq!(cfg.dock.left, vec![PanelId::BlockPalette]);
    assert_eq!(cfg.dock.right, vec![PanelId::Properties]);
    let properties = cfg
        .dock
        .panels
        .get(&PanelId::Properties)
        .expect("properties panel settings");
    assert_eq!((properties.width, properties.auto_collapse), (320.0, true));
    assert_eq!(cfg.start.section, StartSection::Videos);
    assert_eq!(cfg.model_space.mode, ModelSpaceMode::ClassicDark);
    assert_eq!(
        cfg.recent.files,
        vec!["L:/Drawings/site-plan.dwg".to_string()]
    );
    assert_eq!(cfg.settings.dyn_mode, 3);

    let (json, reloaded) = save_then_reload(&scratch, &cfg);
    assert_eq!(json["theme"]["name"], "Fusion Black");
    assert_eq!(json["ribbon"]["collapse"], "Compact");
    assert_eq!(json["start"]["section"], "Videos");
    assert_eq!(json["model_space"]["mode"], "ClassicDark");
    assert_eq!(json["dock"]["left"], serde_json::json!(["block_palette"]));
    assert_eq!(json["dock"]["right"], serde_json::json!(["properties"]));
    let mut hidden: Vec<&str> = json["statusbar"]["hidden"]
        .as_array()
        .expect("hidden pills")
        .iter()
        .map(|pill| pill.as_str().expect("pill name"))
        .collect();
    hidden.sort_unstable();
    assert_eq!(hidden, ["Coords", "QuickProps", "Scale"]);
    assert!(reloaded == cfg, "saved and reloaded settings differ");
}

#[test]
fn oxocarbon_settings_keep_the_theme_and_default_the_sections_they_leave_out() {
    let scratch = Scratch::new("oxocarbon");
    let cfg = load_clean(&scratch, OXOCARBON_SETTINGS);

    assert_eq!(cfg.theme.name, "Oxocarbon");
    assert_eq!(cfg.theme.to_iced().to_string(), "Oxocarbon");
    assert_eq!(cfg.start.section, StartSection::Discussions);
    assert!(!cfg.settings.dyn_input);
    assert_eq!(cfg.ribbon.collapse, CollapseMode::Auto);
    assert_eq!(cfg.model_space.mode, ModelSpaceMode::MatchTheme);
    assert_eq!(cfg.dock.left, vec![PanelId::Properties]);
    assert_eq!(cfg.dock.right, vec![PanelId::BlockPalette]);
    assert!(!cfg.statusbar.is_visible(StatusPill::Coords));
    assert!(cfg.statusbar.is_visible(StatusPill::Ortho));

    let (json, reloaded) = save_then_reload(&scratch, &cfg);
    assert_eq!(json["theme"]["name"], "Oxocarbon");
    assert_eq!(json["start"]["section"], "Discussions");
    assert!(reloaded == cfg, "saved and reloaded settings differ");
}

#[test]
fn unknown_future_theme_falls_back_to_oxocarbon_without_panicking() {
    let scratch = Scratch::new("future");
    let cfg = load_clean(&scratch, FUTURE_THEME_SETTINGS);

    // The name survives the load. The theme in use falls back to Oxocarbon,
    // which is what the code does today.
    assert_eq!(cfg.theme.name, "Graphite Future 2031");
    assert!(builtin_theme(&cfg.theme.name).is_none());
    assert_eq!(cfg.theme.to_iced().to_string(), "Oxocarbon");
    // A Start section that no longer exists reads as Welcome.
    assert_eq!(cfg.start.section, StartSection::Welcome);
    // The known ribbon key next to the unknown one still loads.
    assert_eq!(cfg.ribbon.collapse, CollapseMode::Collapsed);

    let (json, reloaded) = save_then_reload(&scratch, &cfg);
    assert_eq!(json["theme"]["name"], "Graphite Future 2031");
    assert_eq!(json["start"]["section"], "Welcome");
    assert!(reloaded == cfg, "saved and reloaded settings differ");
}
