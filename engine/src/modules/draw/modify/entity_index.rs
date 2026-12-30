//! Shared broad phase for interactive modify commands.
//!
//! The scene already narrows the cursor pick. Commands still need fast access
//! to the picked analytic entity and, for intersection-heavy operations such
//! as TRIM, to nearby boundary entities. Keeping this compact command-local
//! index avoids cloning/scanning the complete drawing on every mouse move.

use codec::{EntityType, Handle};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::scene::convert::tess::entity_world_aabb_f64;
use crate::scene::pick::quadtree::QuadTree;

/// Gives the first NULL-handle placeholders their host-created handles, in
/// order. A batch gesture appends every group's pieces before the host creates
/// any handle, then calls back once per group in the same order, so each group
/// must take the next placeholders rather than the last ones.
pub(super) fn fill_placeholder_handles(all: &mut [EntityType], new_handles: &[Handle]) {
    let mut handles = new_handles.iter().copied();
    for entity in all
        .iter_mut()
        .filter(|entity| entity.common().handle.is_null())
    {
        let Some(handle) = handles.next() else {
            break;
        };
        entity.as_entity_mut().set_handle(handle);
    }
}

pub(super) struct ModifyEntityIndex {
    by_handle: FxHashMap<Handle, usize>,
    tree: Option<QuadTree>,
    unbounded: Vec<Handle>,
}

#[cfg(test)]
thread_local! {
    /// How many full index builds this thread has made. The tests read it to
    /// prove an edit step adds to the index rather than rebuilding it.
    pub(super) static FULL_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl ModifyEntityIndex {
    /// Adds `entity` (stored at `position` in the command's entity list) to the
    /// index without rebuilding it.
    pub(super) fn insert(&mut self, entity: &EntityType, position: usize) {
        let handle = entity.common().handle;
        self.by_handle.insert(handle, position);
        // Rays and xlines are infinite, so they are checked on every query.
        let infinite = matches!(entity, EntityType::Ray(_) | EntityType::XLine(_));
        match (infinite, entity_world_aabb_f64(entity)) {
            (false, Some(aabb)) => {
                let pad = (aabb[2] - aabb[0]).max(aabb[3] - aabb[1]).max(1.0) * 1.0e-9 + 1.0e-6;
                let tree = self.tree.get_or_insert_with(|| {
                    QuadTree::new([aabb[0] - pad, aabb[1] - pad, aabb[2] + pad, aabb[3] + pad])
                });
                tree.insert(handle, aabb);
            }
            _ => self.unbounded.push(handle),
        }
    }

    /// Drops `handle` from the index. Its position is not reused.
    pub(super) fn remove(&mut self, handle: Handle) {
        self.by_handle.remove(&handle);
        if let Some(tree) = self.tree.as_mut() {
            tree.remove(handle);
        }
        self.unbounded.retain(|other| *other != handle);
    }

    /// Records that `handle` now sits at `position`, after entities moved.
    pub(super) fn relocate(&mut self, handle: Handle, position: usize) {
        if let Some(slot) = self.by_handle.get_mut(&handle) {
            *slot = position;
        }
    }

    pub(super) fn build(entities: &[EntityType]) -> Self {
        #[cfg(test)]
        FULL_BUILDS.with(|count| count.set(count.get() + 1));
        let mut by_handle = FxHashMap::default();
        let mut bounded = Vec::new();
        let mut unbounded = Vec::new();
        let mut world = [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ];

        for (index, entity) in entities.iter().enumerate() {
            let handle = entity.common().handle;
            by_handle.insert(handle, index);
            // Rays and xlines are infinite: a finite box would stretch the
            // quadtree over the whole model, so they are checked on every query.
            let infinite = matches!(entity, EntityType::Ray(_) | EntityType::XLine(_));
            let aabb = if infinite { None } else { entity_world_aabb_f64(entity) };
            if let Some(aabb) = aabb {
                world[0] = world[0].min(aabb[0]);
                world[1] = world[1].min(aabb[1]);
                world[2] = world[2].max(aabb[2]);
                world[3] = world[3].max(aabb[3]);
                bounded.push((handle, aabb));
            } else {
                unbounded.push(handle);
            }
        }

        let tree = if bounded.is_empty() {
            None
        } else {
            let span = (world[2] - world[0]).max(world[3] - world[1]).max(1.0);
            let pad = span * 1.0e-9 + 1.0e-6;
            let mut tree = QuadTree::new([
                world[0] - pad,
                world[1] - pad,
                world[2] + pad,
                world[3] + pad,
            ]);
            for (handle, aabb) in bounded {
                tree.insert(handle, aabb);
            }
            Some(tree)
        };

        Self {
            by_handle,
            tree,
            unbounded,
        }
    }

    /// The position of `handle` in the command's entity list, as the index has it.
    #[inline]
    pub(super) fn position_of(&self, handle: Handle) -> Option<usize> {
        self.by_handle.get(&handle).copied()
    }

    #[inline]
    pub(super) fn get<'a>(
        &self,
        entities: &'a [EntityType],
        handle: Handle,
    ) -> Option<&'a EntityType> {
        self.by_handle
            .get(&handle)
            .and_then(|index| entities.get(*index))
            .filter(|entity| entity.common().handle == handle)
    }

    pub(super) fn nearby_handles(
        &self,
        entities: &[EntityType],
        handle: Handle,
    ) -> Option<FxHashSet<Handle>> {
        let entity = self.get(entities, handle)?;
        let aabb = entity_world_aabb_f64(entity)?;
        let span = (aabb[2] - aabb[0]).max(aabb[3] - aabb[1]).max(1.0);
        let pad = span * 1.0e-10 + 1.0e-7;
        Some(self.handles_in([aabb[0] - pad, aabb[1] - pad, aabb[2] + pad, aabb[3] + pad]))
    }

    /// The handles whose box meets `query`, plus the unbounded ones, for a region
    /// that is not one entity's own box (a cut point, a segment's bounds).
    pub(super) fn handles_in(&self, query: [f64; 4]) -> FxHashSet<Handle> {
        let mut handles: FxHashSet<Handle> = self
            .tree
            .as_ref()
            .map(|tree| tree.query_rect(query).into_iter().collect())
            .unwrap_or_default();
        handles.extend(self.unbounded.iter().copied());
        handles
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Line as LineEnt, XLine as XLineEnt};
    use codec::types::Vector3;

    fn short_line(x: f64, y: f64, handle: u64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x, y, 0.0);
        l.end = Vector3::new(x + 1.0, y, 0.0);
        l.common.handle = Handle::new(handle);
        EntityType::Line(l)
    }

    /// One construction xline used to stretch the broad phase over about 1e10
    /// units, so a short line's query returned most of the drawing. The xline
    /// is always a candidate and the short lines stay local.
    #[test]
    fn one_xline_does_not_widen_the_broad_phase() {
        let mut entities: Vec<EntityType> = (0..10_000u64)
            .map(|i| short_line((i % 100) as f64 * 10.0, (i / 100) as f64 * 10.0, i + 1))
            .collect();
        let mut xline = XLineEnt::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        xline.common.handle = Handle::new(20_001);
        entities.push(EntityType::XLine(xline));

        let index = ModifyEntityIndex::build(&entities);
        let near = index
            .nearby_handles(&entities, Handle::new(1))
            .expect("a short line has a box");
        assert!(near.contains(&Handle::new(20_001)), "the xline is always a candidate");
        assert!(near.len() < 100, "a short line found {} candidates", near.len());
    }
}
