//! Persistent GPU slots for block (INSERT) instances.
//!
//! A full block upload records, for every instance, the slot it occupies in its
//! definition group's instance buffer and the entity that owns it. An edit then
//! rewrites only that entity's slots, in place, through `queue.write_buffer`.
//! An erased instance keeps its slot and is hidden by a flag
//! (`BlockWireInstance::depth[1]`), so draw order never moves. A patch that
//! needs a new definition group or a different instance count is refused, and
//! the caller does the full upload instead.

use super::wire_gpu::{block_instance, BlockWireInstance};
use crate::scene::model::wire_model::WireModel;
use codec::Handle;
use iced::wgpu;
use rustc_hash::FxHashMap;

/// Where one instance lives: its definition group and its index in that group.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct SlabSlot {
    group: u32,
    slot: u32,
}

/// One definition group's instance buffers, in the order the full upload drew them.
pub(crate) struct SlabGroup {
    base: [f64; 3],
    /// `(shared instance buffer, byte offset)` of each piece of `cap` slots.
    /// Empty when the definition has no geometry on the GPU, so the group
    /// draws nothing and has nothing to patch.
    chunks: Vec<(wgpu::Buffer, u64)>,
    cap: usize,
}

#[derive(Default)]
pub(crate) struct BlockSlabs {
    groups: Vec<SlabGroup>,
    index: FxHashMap<(u64, bool), u32>,
    /// Entity handle -> its slots, erased ones included, so an undo reuses them.
    owners: FxHashMap<u64, Vec<SlabSlot>>,
    /// False when an instance has no entity handle. Such a store cannot be patched.
    addressable: bool,
}

impl BlockSlabs {
    pub(crate) fn new() -> Self {
        Self {
            addressable: true,
            ..Self::default()
        }
    }

    /// Records one definition group the full upload has just drawn (or skipped).
    /// `handles` gives the owning entity of each instance, in slot order.
    pub(crate) fn record_group(
        &mut self,
        source_id: u64,
        mesh_edge: bool,
        base: [f64; 3],
        chunks: Vec<(wgpu::Buffer, u64)>,
        cap: usize,
        handles: &[Option<u64>],
    ) {
        let group = self.groups.len() as u32;
        self.index.insert((source_id, mesh_edge), group);
        self.groups.push(SlabGroup { base, chunks, cap });
        for (slot, handle) in handles.iter().enumerate() {
            match handle {
                Some(handle) => self.owners.entry(*handle).or_default().push(SlabSlot {
                    group,
                    slot: slot as u32,
                }),
                None => self.addressable = false,
            }
        }
    }

    /// Rewrites the slots of each changed entity in place. `run_of` gives an
    /// entity's new wires (empty when it was erased). Returns `false` and writes
    /// nothing when a change needs a new group or a different instance count;
    /// the caller then does the full upload.
    pub(crate) fn apply_patch<'r>(
        &mut self,
        queue: &wgpu::Queue,
        handles: &[Handle],
        run_of: impl Fn(Handle) -> &'r [WireModel],
        depth_map: &FxHashMap<u64, [f32; 2]>,
    ) -> bool {
        if !self.addressable {
            return false;
        }
        let mut seen: rustc_hash::FxHashSet<u64> = rustc_hash::FxHashSet::default();
        let mut writes: Vec<(SlabSlot, BlockWireInstance)> = Vec::new();
        for &handle in handles {
            if !seen.insert(handle.value()) {
                continue;
            }
            // The entity's visible instances per group, in flat order.
            let mut fresh: Vec<(u32, Vec<BlockWireInstance>)> = Vec::new();
            for wire in run_of(handle) {
                if !wire.display_visible || wire.points.len() < 2 {
                    continue;
                }
                let Some(instance) = wire.render_instance else {
                    continue;
                };
                let mesh_edge = wire.fill_is_3d;
                let Some(&group) = self.index.get(&(instance.source_id, mesh_edge)) else {
                    return false;
                };
                let base = self.groups[group as usize].base;
                let value = block_instance(instance.translation, base, wire, mesh_edge, depth_map);
                match fresh.iter_mut().find(|(g, _)| *g == group) {
                    Some((_, values)) => values.push(value),
                    None => fresh.push((group, vec![value])),
                }
            }
            // The entity's slots per group, in slot order.
            let mut held: Vec<(u32, Vec<u32>)> = Vec::new();
            for slot in self
                .owners
                .get(&handle.value())
                .map_or(&[][..], Vec::as_slice)
            {
                match held.iter_mut().find(|(g, _)| *g == slot.group) {
                    Some((_, slots)) => slots.push(slot.slot),
                    None => held.push((slot.group, vec![slot.slot])),
                }
            }
            for (group, _) in &fresh {
                if !held.iter().any(|(g, _)| g == group) {
                    return false;
                }
            }
            for (group, slots) in &held {
                let values = fresh
                    .iter()
                    .find(|(g, _)| g == group)
                    .map_or(&[][..], |(_, values)| values.as_slice());
                if values.is_empty() {
                    for &slot in slots {
                        writes.push((
                            SlabSlot {
                                group: *group,
                                slot,
                            },
                            erased_instance(),
                        ));
                    }
                } else if values.len() == slots.len() {
                    for (&slot, value) in slots.iter().zip(values) {
                        writes.push((
                            SlabSlot {
                                group: *group,
                                slot,
                            },
                            *value,
                        ));
                    }
                } else {
                    return false;
                }
            }
        }
        for (slot, value) in &writes {
            let group = &self.groups[slot.group as usize];
            if group.chunks.is_empty() {
                continue;
            }
            let index = slot.slot as usize;
            let (buffer, start) = &group.chunks[index / group.cap];
            let offset = (index % group.cap) * std::mem::size_of::<BlockWireInstance>();
            queue.write_buffer(buffer, start + offset as u64, bytemuck::bytes_of(value));
            note(SlabEvent::RecordWrite);
        }
        true
    }
}

/// A hidden slot. Its translation is never read, because the shader clips it.
fn erased_instance() -> BlockWireInstance {
    BlockWireInstance {
        translation: [0.0; 3],
        translation_low: [0.0; 3],
        depth: [0.0, 1.0],
    }
}

/// Counts what the store did, for tests that must prove an edit touched one record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SlabEvent {
    FullUpload,
    RecordWrite,
}

#[cfg(test)]
thread_local! {
    static EVENTS: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0; 2]) };
}

#[cfg(test)]
pub(crate) fn note(event: SlabEvent) {
    EVENTS.with(|counts| {
        let mut values = counts.get();
        values[event as usize] += 1;
        counts.set(values);
    });
}

#[cfg(not(test))]
pub(crate) fn note(_event: SlabEvent) {}

/// `(full uploads, record writes)` counted on this thread since the last reset.
#[cfg(test)]
pub(crate) fn event_counts() -> (usize, usize) {
    EVENTS.with(|counts| {
        let values = counts.get();
        (values[0], values[1])
    })
}

#[cfg(test)]
pub(crate) fn reset_event_counts() {
    EVENTS.with(|counts| counts.set([0; 2]));
}
