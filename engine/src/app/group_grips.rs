//! GROUPDISPLAYMODE: what a selected group shows when no command is active.
//!
//! Mode 2 shows one centre grip per selected group, a thin box around the
//! group's extents, and hides the members' own grips. Mode 1 shows the centre
//! grip only. Mode 0 keeps every member's own grips. Ungrouped objects in the
//! selection keep their own grips in every mode. The centre grip moves every
//! member of its group.

use codec::Handle;
use glam::DVec3;
use rustc_hash::FxHashSet;

use crate::app::OpenCADStudio;

/// AutoCAD's default: one centre grip and a box (Options > Selection).
pub(crate) const DEFAULT_GROUP_DISPLAY_MODE: i32 = 2;

pub(crate) use crate::scene::{is_group_centre_grip, GROUP_CENTRE_GRIP_BASE};

/// The group display of one selection.
#[derive(Debug, Default)]
pub(crate) struct GroupDisplay {
    /// Entities whose own grips are not shown: the members of a shown group.
    pub hidden: FxHashSet<Handle>,
    /// Each shown group: where its centre grip sits, and its members.
    pub centres: Vec<(DVec3, Vec<Handle>)>,
    /// The padded box corners of each shown group (mode 2 only), in order around the box.
    pub boxes: Vec<[DVec3; 4]>,
}

impl OpenCADStudio {
    /// The group display of tab `i`'s selection. Empty unless group selection
    /// is on, GROUPDISPLAYMODE is not 0, and no command is active.
    pub(crate) fn group_display_for(&self, i: usize) -> GroupDisplay {
        let mut display = GroupDisplay::default();
        let mode = self.group_display_mode;
        let scene = &self.tabs[i].scene;
        if mode == 0 || !scene.group_selection_on() || self.tabs[i].active_cmd.is_some() {
            return display;
        }
        let selected: FxHashSet<Handle> = scene.selected.iter().copied().collect();
        let mut groups: Vec<&codec::objects::Group> =
            scene.groups().filter(|group| group.selectable).collect();
        groups.sort_by_key(|group| group.handle.value());
        for group in groups {
            let members: Vec<Handle> = group
                .entities
                .iter()
                .copied()
                .filter(|handle| scene.document.get_entity(*handle).is_some())
                .collect();
            if !members.iter().any(|handle| selected.contains(handle)) {
                continue;
            }
            let mut min = DVec3::splat(f64::INFINITY);
            let mut max = DVec3::splat(f64::NEG_INFINITY);
            for member in &members {
                if let Some(entity) = scene.document.get_entity(*member) {
                    let (lo, hi) =
                        crate::scene::convert::tess::entity_bounds_in(&scene.document, entity);
                    min = min.min(DVec3::from_array(lo));
                    max = max.max(DVec3::from_array(hi));
                }
            }
            if !min.is_finite() || !max.is_finite() {
                continue;
            }
            let centre = (min + max) * 0.5;
            display.hidden.extend(
                members
                    .iter()
                    .copied()
                    .filter(|handle| selected.contains(handle)),
            );
            if mode == 2 {
                let span = (max.x - min.x).max(max.y - min.y);
                let pad = (span * 0.02).max(1.0e-6);
                let z = centre.z;
                let (x0, y0) = (min.x - pad, min.y - pad);
                let (x1, y1) = (max.x + pad, max.y + pad);
                display.boxes.push([
                    DVec3::new(x0, y0, z),
                    DVec3::new(x1, y0, z),
                    DVec3::new(x1, y1, z),
                    DVec3::new(x0, y1, z),
                ]);
            }
            display.centres.push((centre, members));
        }
        display
    }
}

/// What the group display depends on. It is compared after every message: when
/// any of it changes, the selection's grips are rebuilt. A command that starts,
/// ends by any route (completion, Escape, an error), or a selection, mode or
/// PICKSTYLE change all show up here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct GroupGripKey {
    tab: u64,
    command_active: bool,
    mode: i32,
    pick_style: i16,
    selection: u64,
}

impl OpenCADStudio {
    /// Rebuilds the grips of the active tab's selection when the group display
    /// would show differently; otherwise leaves them alone.
    pub(crate) fn sync_group_grip_display(&mut self) {
        let mode = self.group_display_mode;
        let Some(tab) = self.tabs.get_mut(self.active_tab) else {
            return;
        };
        let key = GroupGripKey {
            tab: tab.id,
            command_active: tab.active_cmd.is_some(),
            mode,
            pick_style: tab.scene.document.header.pick_style,
            selection: tab.scene.selection_fingerprint(),
        };
        if self.group_grip_key == Some(key) {
            return;
        }
        self.group_grip_key = Some(key);
        self.refresh_selected_grips();
    }
}
