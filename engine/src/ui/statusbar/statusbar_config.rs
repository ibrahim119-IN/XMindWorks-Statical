//! Status-bar customization — which toggle pills are shown on the bar.
//!
//! The customization menu (opened from the bar's far-right handle) lists every
//! pill with a check mark next to the ones currently shown. Toggling a row
//! adds or removes that pill from the bar. The choice is persisted so it
//! survives across sessions.

use rustc_hash::FxHashSet as HashSet;
use serde::{Deserialize, Serialize};

/// Identifies a toggleable status-bar pill.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum StatusPill {
    SpaceMouse,
    Coords,
    Ortho,
    Lwt,
    Polar,
    Dyn,
    Otrack,
    Osnap,
    Space,
    Scale,
    AnnoVisibility,
    AnnoAutoAdd,
    VpScaleSync,
    Units,
    Transparency,
    Isolate,
    QuickProps,
    SelFilter,
    SelCycle,
    Vp,
    CleanScreen,
    MaxViewport,
    Grid,
    Snap,
    Isodraft,
}

impl StatusPill {
    /// Every pill, in status-bar display order. Drives both the bar layout
    /// (`sorted_by_bar` in the bar's module) and the customization menu, so the two always
    /// list the pills in the same order. The order follows AutoCAD's status bar;
    /// pills with no AutoCAD counterpart sit next to the pill they belong with.
    pub const ALL: &'static [StatusPill] = &[
        StatusPill::SpaceMouse,
        StatusPill::Coords,
        StatusPill::Space,
        StatusPill::MaxViewport,
        StatusPill::Grid,
        StatusPill::Snap,
        StatusPill::Ortho,
        StatusPill::Polar,
        StatusPill::Isodraft,
        StatusPill::Dyn,
        StatusPill::Otrack,
        StatusPill::Osnap,
        StatusPill::Lwt,
        StatusPill::Transparency,
        StatusPill::SelFilter,
        StatusPill::SelCycle,
        StatusPill::AnnoVisibility,
        StatusPill::AnnoAutoAdd,
        StatusPill::Scale,
        StatusPill::VpScaleSync,
        StatusPill::Units,
        StatusPill::QuickProps,
        StatusPill::Isolate,
        StatusPill::Vp,
        StatusPill::CleanScreen,
    ];

    /// Stable identifier used for persistence.
    pub fn id(self) -> &'static str {
        match self {
            StatusPill::SpaceMouse => "spacemouse",
            StatusPill::Coords => "coords",
            StatusPill::Ortho => "ortho",
            StatusPill::Lwt => "lwt",
            StatusPill::Polar => "polar",
            StatusPill::Dyn => "dyn",
            StatusPill::Otrack => "otrack",
            StatusPill::Osnap => "osnap",
            StatusPill::Space => "space",
            StatusPill::Scale => "scale",
            StatusPill::AnnoVisibility => "anno_visibility",
            StatusPill::AnnoAutoAdd => "anno_auto_add",
            StatusPill::VpScaleSync => "vp_scale_sync",
            StatusPill::Units => "units",
            StatusPill::Transparency => "transparency",
            StatusPill::Isolate => "isolate",
            StatusPill::QuickProps => "quickprops",
            StatusPill::SelFilter => "selfilter",
            StatusPill::SelCycle => "selcycle",
            StatusPill::Vp => "vp",
            StatusPill::CleanScreen => "cleanscreen",
            StatusPill::MaxViewport => "maxviewport",
            StatusPill::Grid => "grid",
            StatusPill::Snap => "snap",
            StatusPill::Isodraft => "isodraft",
        }
    }

    /// Label shown in the customization menu.
    pub fn label(self) -> &'static str {
        match self {
            StatusPill::SpaceMouse => "SpaceMouse",
            StatusPill::Coords => "Coordinates",
            StatusPill::Ortho => "Ortho Mode",
            StatusPill::Lwt => "Show Lineweight",
            StatusPill::Polar => "Polar Tracking",
            StatusPill::Dyn => "Dynamic Input",
            StatusPill::Otrack => "Object Snap Tracking",
            StatusPill::Osnap => "Object Snap",
            StatusPill::Space => "Model/Paper Space",
            StatusPill::Scale => "Annotation Scale",
            StatusPill::AnnoVisibility => "Show Annotation Objects",
            StatusPill::AnnoAutoAdd => "Automatically Add Scales",
            StatusPill::VpScaleSync => "Viewport / Annotation Scale Sync",
            StatusPill::Units => "Drawing Units",
            StatusPill::Transparency => "Show Transparency",
            StatusPill::Isolate => "Isolate Objects",
            StatusPill::QuickProps => "Quick Properties",
            StatusPill::SelFilter => "Selection Filtering",
            StatusPill::SelCycle => "Selection Cycling",
            StatusPill::Vp => "Viewport Count",
            StatusPill::CleanScreen => "Clean Screen",
            StatusPill::MaxViewport => "Maximize Viewport",
            StatusPill::Grid => "Grid Display",
            StatusPill::Snap => "Snap Mode",
            StatusPill::Isodraft => "Isometric Drafting",
        }
    }

}

/// Tracks which pills the user has hidden. Serialized as the "statusbar" section
/// of the app config ([`crate::app::config`]).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct StatusBarConfig {
    hidden: HashSet<StatusPill>,
}

impl Default for StatusBarConfig {
    /// The out-of-the-box bar: a few informational / niche pills are hidden by
    /// default to keep it uncluttered, and the user turns them on from the
    /// customization (⚙) menu if wanted. The mode toggles that matter most
    /// (Ortho, Polar, Otrack, Osnap, …) stay visible.
    fn default() -> Self {
        let hidden = [
            StatusPill::Coords,
            StatusPill::Lwt,
            StatusPill::Dyn,
            StatusPill::Space,
            StatusPill::Units,
            StatusPill::Transparency,
            StatusPill::SelCycle,
            StatusPill::Vp,
        ]
        .into_iter()
        .collect();
        Self { hidden }
    }
}

impl StatusBarConfig {
    pub fn is_visible(&self, pill: StatusPill) -> bool {
        !self.hidden.contains(&pill)
    }

    /// Flip a pill's visibility. Persistence is handled by the caller via the
    /// consolidated app config (`save_config`).
    pub fn toggle(&mut self, pill: StatusPill) {
        if !self.hidden.remove(&pill) {
            self.hidden.insert(pill);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    /// The `statusbar` section as saved before the Grid, Snap and Isodraft pills existed.
    const SAVED_BEFORE_NEW_PILLS: &str =
        r#"{"hidden":["Coords","Lwt","Dyn","Space","Units","Transparency","SelCycle","Vp"]}"#;

    fn config(json: &str) -> StatusBarConfig {
        serde_json::from_str(json).expect("status bar settings")
    }

    #[test]
    fn existing_pills_keep_their_persisted_names() {
        let names = [
            (StatusPill::SpaceMouse, "SpaceMouse"),
            (StatusPill::Coords, "Coords"),
            (StatusPill::Ortho, "Ortho"),
            (StatusPill::Lwt, "Lwt"),
            (StatusPill::Polar, "Polar"),
            (StatusPill::Dyn, "Dyn"),
            (StatusPill::Otrack, "Otrack"),
            (StatusPill::Osnap, "Osnap"),
            (StatusPill::Space, "Space"),
            (StatusPill::Scale, "Scale"),
            (StatusPill::AnnoVisibility, "AnnoVisibility"),
            (StatusPill::AnnoAutoAdd, "AnnoAutoAdd"),
            (StatusPill::VpScaleSync, "VpScaleSync"),
            (StatusPill::Units, "Units"),
            (StatusPill::Transparency, "Transparency"),
            (StatusPill::Isolate, "Isolate"),
            (StatusPill::QuickProps, "QuickProps"),
            (StatusPill::SelFilter, "SelFilter"),
            (StatusPill::SelCycle, "SelCycle"),
            (StatusPill::Vp, "Vp"),
            (StatusPill::CleanScreen, "CleanScreen"),
            (StatusPill::MaxViewport, "MaxViewport"),
        ];
        for (pill, name) in names {
            assert_eq!(serde_json::to_string(&pill).unwrap(), format!("\"{name}\""));
        }
    }

    #[test]
    fn a_hidden_list_saved_before_the_new_pills_hides_the_same_pills() {
        let cfg = config(SAVED_BEFORE_NEW_PILLS);
        let hidden = [
            StatusPill::Coords,
            StatusPill::Lwt,
            StatusPill::Dyn,
            StatusPill::Space,
            StatusPill::Units,
            StatusPill::Transparency,
            StatusPill::SelCycle,
            StatusPill::Vp,
        ];
        for pill in StatusPill::ALL {
            assert_eq!(cfg.is_visible(*pill), !hidden.contains(pill), "{pill:?}");
        }
    }

    #[test]
    fn the_new_pills_show_for_an_old_config_and_for_a_missing_section() {
        let old = config(SAVED_BEFORE_NEW_PILLS);
        let missing = config("{}");
        for pill in [StatusPill::Grid, StatusPill::Snap, StatusPill::Isodraft] {
            assert!(old.is_visible(pill), "{pill:?} hidden in an old config");
            assert!(
                missing.is_visible(pill),
                "{pill:?} hidden without a section"
            );
        }
        assert!(missing == StatusBarConfig::default());
    }

    #[test]
    fn the_default_hidden_set_is_unchanged_by_the_new_pills() {
        let defaults = StatusBarConfig::default();
        let hidden: Vec<StatusPill> = StatusPill::ALL
            .iter()
            .copied()
            .filter(|pill| !defaults.is_visible(*pill))
            .collect();
        assert_eq!(
            hidden,
            vec![
                StatusPill::Coords,
                StatusPill::Space,
                StatusPill::Dyn,
                StatusPill::Lwt,
                StatusPill::Transparency,
                StatusPill::SelCycle,
                StatusPill::Units,
                StatusPill::Vp,
            ]
        );
    }

    #[test]
    fn the_bar_lists_the_pills_in_autocad_order() {
        assert_eq!(
            StatusPill::ALL.to_vec(),
            vec![
                StatusPill::SpaceMouse,
                StatusPill::Coords,
                StatusPill::Space,
                StatusPill::MaxViewport,
                StatusPill::Grid,
                StatusPill::Snap,
                StatusPill::Ortho,
                StatusPill::Polar,
                StatusPill::Isodraft,
                StatusPill::Dyn,
                StatusPill::Otrack,
                StatusPill::Osnap,
                StatusPill::Lwt,
                StatusPill::Transparency,
                StatusPill::SelFilter,
                StatusPill::SelCycle,
                StatusPill::AnnoVisibility,
                StatusPill::AnnoAutoAdd,
                StatusPill::Scale,
                StatusPill::VpScaleSync,
                StatusPill::Units,
                StatusPill::QuickProps,
                StatusPill::Isolate,
                StatusPill::Vp,
                StatusPill::CleanScreen,
            ]
        );
    }

    #[test]
    fn all_lists_every_pill_once_with_its_own_id_and_label() {
        let every = [
            StatusPill::SpaceMouse,
            StatusPill::Coords,
            StatusPill::Ortho,
            StatusPill::Lwt,
            StatusPill::Polar,
            StatusPill::Dyn,
            StatusPill::Otrack,
            StatusPill::Osnap,
            StatusPill::Space,
            StatusPill::Scale,
            StatusPill::AnnoVisibility,
            StatusPill::AnnoAutoAdd,
            StatusPill::VpScaleSync,
            StatusPill::Units,
            StatusPill::Transparency,
            StatusPill::Isolate,
            StatusPill::QuickProps,
            StatusPill::SelFilter,
            StatusPill::SelCycle,
            StatusPill::Vp,
            StatusPill::CleanScreen,
            StatusPill::MaxViewport,
            StatusPill::Grid,
            StatusPill::Snap,
            StatusPill::Isodraft,
        ];
        assert_eq!(StatusPill::ALL.len(), every.len());
        for pill in every {
            assert!(StatusPill::ALL.contains(&pill), "{pill:?} missing from ALL");
        }
        let ids: BTreeSet<&str> = every.iter().map(|pill| pill.id()).collect();
        let labels: BTreeSet<&str> = every.iter().map(|pill| pill.label()).collect();
        assert_eq!(ids.len(), every.len());
        assert_eq!(labels.len(), every.len());
    }

    #[test]
    fn the_customization_menu_lists_every_pill() {
        let entries = crate::ui::statusbar::statusbar_menu::customization_entries(
            &StatusBarConfig::default(),
        );
        assert_eq!(entries.len(), StatusPill::ALL.len());
    }

    #[test]
    fn the_new_pills_are_visible_and_can_be_hidden_like_the_others() {
        let mut cfg = StatusBarConfig::default();
        for pill in [StatusPill::Grid, StatusPill::Snap, StatusPill::Isodraft] {
            assert!(cfg.is_visible(pill));
            cfg.toggle(pill);
            assert!(!cfg.is_visible(pill));
            cfg.toggle(pill);
            assert!(cfg.is_visible(pill));
        }
    }
}
