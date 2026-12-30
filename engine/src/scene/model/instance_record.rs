//! Shared INSERT prototypes and the per-INSERT records that point at them (PF1-015).
//!
//! A repeated, non-array INSERT keeps the cached expansion for its prototype key as one
//! shared `InstancePrototype`, plus an `InstanceRecord` holding its handle and its f64
//! offset from the prototype origin. A value read through a record uses the same
//! double-single arithmetic as the translated copy it replaces, so it is equal to that
//! copy to the bit. `EntityRun` is what the resident memo keeps for one entity.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use codec::Handle;
use rustc_hash::FxHashMap;

use super::wire_model::{map_text_verts, SnapHint, TangentGeom, WireModel};

static RECORDS_CREATED: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    /// Wires this thread materialised from records (PF1-015 counter). Per thread, so a test
    /// reading the delta around its own call is not disturbed by tests running alongside.
    static WIRES_MATERIALISED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Materialised plot wires held alive at once, and the most that were (PF1-015 E).
    static WIRES_LIVE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static WIRES_LIVE_PEAK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Record-covered wires read through their views rather than copies (PF1-015 F3a).
    static RECORD_VIEWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Holds one materialised wire as alive; the peak of these is the plot's working set.
pub struct LiveWire(());

impl LiveWire {
    /// Counts one more live wire on this thread, and the peak with it.
    pub fn hold() -> Self {
        WIRES_LIVE.with(|live| {
            let now = live.get() + 1;
            live.set(now);
            WIRES_LIVE_PEAK.with(|peak| peak.set(peak.get().max(now)));
        });
        Self(())
    }
}

impl Drop for LiveWire {
    fn drop(&mut self) {
        WIRES_LIVE.with(|live| live.set(live.get().saturating_sub(1)));
    }
}

/// The most materialised wires this thread held alive at once since the last reset.
pub fn wires_live_peak() -> usize {
    WIRES_LIVE_PEAK.with(std::cell::Cell::get)
}

/// Starts a new peak measurement from the wires alive now.
pub fn reset_wires_live_peak() {
    WIRES_LIVE_PEAK.with(|peak| peak.set(WIRES_LIVE.with(std::cell::Cell::get)));
}

/// Records created since process start (PF1-015 counter).
pub fn records_created() -> usize {
    RECORDS_CREATED.load(Ordering::Relaxed)
}

/// Wires this thread has materialised from records (PF1-015 counter).
pub fn wires_materialised() -> usize {
    WIRES_MATERIALISED.with(std::cell::Cell::get)
}

fn count_materialised(wires: usize) {
    WIRES_MATERIALISED.with(|count| count.set(count.get() + wires));
}

/// Record-covered wires this thread read through a view, not a copy (PF1-015 F3a counter).
pub fn record_views() -> usize {
    RECORD_VIEWS.with(std::cell::Cell::get)
}

/// Counts one record-covered wire read through its view.
pub(crate) fn count_record_view() {
    RECORD_VIEWS.with(|count| count.set(count.get() + 1));
}

/// The cached expansion for one prototype key, in the frame of `origin`.
#[derive(Debug)]
pub struct InstancePrototype {
    /// World translation the prototype's geometry was expanded at.
    pub origin: [f64; 3],
    pub wires: Arc<Vec<WireModel>>,
}

/// One INSERT of a shared prototype.
#[derive(Debug, Clone)]
pub struct InstanceRecord {
    pub handle: Handle,
    /// The name the copies of this record carry: the INSERT's handle, as `wire_copy` spells it.
    name: String,
    pub prototype: Arc<InstancePrototype>,
    /// Offset of this INSERT from `prototype.origin`, in f64.
    pub delta: [f64; 3],
    /// True for the INSERT that expanded the prototype: its wires are the prototype's own
    /// values, which are not shifted again.
    pub unshifted: bool,
    /// The INSERT's layer is not plottable: every wire this record draws is plot-hidden, as its
    /// copies are (PF1-015 d2).
    pub plot_hidden: bool,
}

/// Heap bytes that one wire holds on its own: the arrays a per-INSERT copy duplicates.
pub fn wire_heap_bytes(wire: &WireModel) -> usize {
    use crate::scene::pipeline::text_gpu::TextVertex;
    let f32_3 = std::mem::size_of::<[f32; 3]>();
    let mut bytes = 0;
    bytes += wire.points.len() * 2 * f32_3;
    bytes += wire.fill_tris.len() * 2 * f32_3;
    bytes += wire.pick_tris.len() * 2 * f32_3;
    bytes +=
        wire.snap_pts.len() * std::mem::size_of::<(glam::DVec3, super::wire_model::SnapHint)>();
    bytes += wire.key_vertices.len() * std::mem::size_of::<[f64; 3]>();
    bytes += wire.tangent_geoms.len() * std::mem::size_of::<TangentGeom>();
    bytes += wire.text_verts.len() * std::mem::size_of::<TextVertex>();
    bytes
}

/// One double-single point moved by `delta`: `(high + low) + delta` in f64, split back
/// into an f32 high and low pair. This is the arithmetic of `translate_double_single`.
pub fn offset_pair(high: [f32; 3], low: [f32; 3], delta: [f64; 3]) -> ([f32; 3], [f32; 3]) {
    let mut out_high = [0.0_f32; 3];
    let mut out_low = [0.0_f32; 3];
    for axis in 0..3 {
        let value = high[axis] as f64 + low[axis] as f64 + delta[axis];
        let rounded = value as f32;
        out_high[axis] = rounded;
        out_low[axis] = (value - rounded as f64) as f32;
    }
    (out_high, out_low)
}

impl InstanceRecord {
    /// A record for `handle` over `prototype`, offset by `delta` (see the field docs).
    pub fn new(
        handle: Handle,
        prototype: Arc<InstancePrototype>,
        delta: [f64; 3],
        unshifted: bool,
    ) -> Self {
        RECORDS_CREATED.fetch_add(1, Ordering::Relaxed);
        Self {
            name: handle.value().to_string(),
            handle,
            prototype,
            delta,
            unshifted,
            plot_hidden: false,
        }
    }

    /// The name the copies of this record carry (see the field).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Number of wires this INSERT draws; the same as its prototype.
    pub fn wire_count(&self) -> usize {
        self.prototype.wires.len()
    }

    /// Whether a resident set stores this INSERT's members as flat wires (PF1-015 d1). A record
    /// whose prototype wires all draw through a render instance and carry no text is read in
    /// full through the record, so its members need no flat slot. Any other record keeps its
    /// copies: a standalone analytical curve, or text, is not moved by the record alone.
    pub fn stores_flat(&self) -> bool {
        !self
            .prototype
            .wires
            .iter()
            .all(|wire| wire.render_instance.is_some() && wire.text_verts.is_empty())
    }

    /// The wires this INSERT draws, as copies. These are the values the translated copy
    /// path produced, including the unshifted first INSERT.
    pub fn materialise(&self) -> Vec<WireModel> {
        count_materialised(self.wire_count());
        let mut copies: Vec<WireModel> = if self.unshifted {
            self.prototype.wires.as_ref().clone()
        } else {
            let name = self.handle.value().to_string();
            self.prototype
                .wires
                .iter()
                .map(|wire| translated_prototype_wire(wire, &name, self.delta))
                .collect()
        };
        if self.plot_hidden {
            for wire in &mut copies {
                wire.plot_visible = false;
            }
        }
        copies
    }

    /// Prototype wire `wire` as this INSERT's copy of it draws: the same value
    /// `materialise` gives at that index.
    pub fn wire_copy(&self, wire: usize) -> Option<WireModel> {
        let source = self.prototype.wires.get(wire)?;
        count_materialised(1);
        let mut copy = if self.unshifted {
            source.clone()
        } else {
            translated_prototype_wire(source, &self.handle.value().to_string(), self.delta)
        };
        if self.plot_hidden {
            copy.plot_visible = false;
        }
        Some(copy)
    }

    /// The text vertices of prototype wire `wire` as this INSERT's copy of it draws them: the
    /// values `wire_copy(wire)` holds, built without the rest of the wire (PF1-015 F3a).
    pub fn text_verts(
        &self,
        wire: usize,
    ) -> Option<Vec<crate::scene::pipeline::text_gpu::TextVertex>> {
        let source = self.prototype.wires.get(wire)?;
        if self.unshifted || source.text_verts.is_empty() {
            return Some(source.text_verts.clone());
        }
        // The same translation `translated_prototype_wire` gives the text layout.
        let delta = self.delta;
        Some(map_text_verts(&source.text_verts, |x, y, z| {
            (x + delta[0], y + delta[1], z + delta[2])
        }))
    }

    fn shift_pair(&self, high: [f32; 3], low: [f32; 3]) -> ([f32; 3], [f32; 3]) {
        if self.unshifted {
            (high, low)
        } else {
            offset_pair(high, low, self.delta)
        }
    }

    fn shift_f64(&self, point: [f64; 3]) -> [f64; 3] {
        if self.unshifted {
            point
        } else {
            [
                point[0] + self.delta[0],
                point[1] + self.delta[1],
                point[2] + self.delta[2],
            ]
        }
    }

    /// Render translation of prototype wire `wire`, offset by this INSERT.
    pub fn render_translation(&self, wire: usize) -> Option<[f64; 3]> {
        let source = self.prototype.wires.get(wire)?.render_instance?;
        Some(self.shift_f64(source.translation))
    }

    /// Point `point` of prototype wire `wire` as this INSERT draws it: an f32 pair.
    pub fn point_pair(&self, wire: usize, point: usize) -> Option<([f32; 3], [f32; 3])> {
        let source = self.prototype.wires.get(wire)?;
        let high = *source.points.get(point)?;
        let low = source.points_low.get(point).copied().unwrap_or([0.0; 3]);
        Some(self.shift_pair(high, low))
    }

    /// Snap candidate `index` of prototype wire `wire` with its hint, moved as this INSERT draws it.
    pub fn snap_candidate(&self, wire: usize, index: usize) -> Option<(glam::DVec3, SnapHint)> {
        let source = self.prototype.wires.get(wire)?;
        let (point, hint) = *source.snap_pts.get(index)?;
        let moved = self.shift_f64(point.to_array());
        Some((glam::DVec3::from_array(moved), hint))
    }

    /// Tangent geometry `index` of prototype wire `wire`, moved as this INSERT draws it.
    pub fn tangent_geom(&self, wire: usize, index: usize) -> Option<TangentGeom> {
        let source = self.prototype.wires.get(wire)?;
        let mut geom = source.tangent_geoms.get(index)?.clone();
        if !self.unshifted {
            translate_tangent_geom(&mut geom, self.delta);
        }
        Some(geom)
    }

    /// Fill triangle vertex `vertex` of prototype wire `wire` as an f32 pair.
    pub fn fill_pair(&self, wire: usize, vertex: usize) -> Option<([f32; 3], [f32; 3])> {
        let source = self.prototype.wires.get(wire)?;
        let high = *source.fill_tris.get(vertex)?;
        let low = source
            .fill_tris_low
            .get(vertex)
            .copied()
            .unwrap_or([0.0; 3]);
        Some(self.shift_pair(high, low))
    }

    /// Pick triangle vertex `vertex` of prototype wire `wire` as an f32 pair.
    pub fn pick_pair(&self, wire: usize, vertex: usize) -> Option<([f32; 3], [f32; 3])> {
        let source = self.prototype.wires.get(wire)?;
        let high = *source.pick_tris.get(vertex)?;
        let low = source
            .pick_tris_low
            .get(vertex)
            .copied()
            .unwrap_or([0.0; 3]);
        Some(self.shift_pair(high, low))
    }

    /// Snap point `index` of prototype wire `wire`, in f64.
    pub fn snap_point(&self, wire: usize, index: usize) -> Option<glam::DVec3> {
        let (point, _) = self.prototype.wires.get(wire)?.snap_pts.get(index)?;
        let shifted = self.shift_f64(point.to_array());
        Some(glam::DVec3::from_array(shifted))
    }

    /// Key vertex `index` of prototype wire `wire`, in f64.
    pub fn key_vertex(&self, wire: usize, index: usize) -> Option<[f64; 3]> {
        let point = self.prototype.wires.get(wire)?.key_vertices.get(index)?;
        Some(self.shift_f64(*point))
    }

    /// The bounds of prototype wire `wire` as this INSERT draws it (PF1-015 A3): what the
    /// bounds of its copy are, read through the record. Each position takes the arithmetic
    /// the translated copy takes, so the result equals the copy's bounds to the bit. The
    /// f32 aabb is read only for a wire with no precise position, and then it moves by the
    /// step the copy's aabb takes.
    pub fn wire_bounds(&self, wire: usize, fallback_z: f64) -> Option<(glam::DVec3, glam::DVec3)> {
        let source = self.prototype.wires.get(wire)?;
        let hw = source.world_width as f64 * 0.5;
        let mut min = glam::DVec3::splat(f64::INFINITY);
        let mut max = glam::DVec3::splat(f64::NEG_INFINITY);
        let mut precise = false;
        for index in 0..source.points.len() {
            let (high, low) = self.point_pair(wire, index)?;
            fold_padded(&mut min, &mut max, pair_point(high, low), hw);
            precise = true;
        }
        for vertex in &source.text_verts {
            let base = pair_point(vertex.pos, vertex.pos_low);
            let moved = if self.unshifted {
                base
            } else {
                // The translated copy maps the text position in f64 and splits it back.
                let shifted = base + glam::DVec3::from_array(self.delta);
                let (high, low) = split_point(shifted);
                pair_point(high, low)
            };
            fold_point(&mut min, &mut max, moved);
            precise = true;
        }
        for index in 0..source.key_vertices.len() {
            let point = glam::DVec3::from_array(self.key_vertex(wire, index)?);
            fold_padded(&mut min, &mut max, point, hw);
            precise = true;
        }
        for index in 0..source.snap_pts.len() {
            fold_point(&mut min, &mut max, self.snap_point(wire, index)?);
            precise = true;
        }
        if !precise {
            let [x0, y0, x1, y1] = self.copy_aabb(source);
            if source.aabb != WireModel::UNBOUNDED_AABB
                && [x0, y0, x1, y1].iter().all(|value| value.is_finite())
                && x0 <= x1
                && y0 <= y1
            {
                fold_point(
                    &mut min,
                    &mut max,
                    glam::DVec3::new(x0 as f64 - hw, y0 as f64 - hw, fallback_z - hw),
                );
                fold_point(
                    &mut min,
                    &mut max,
                    glam::DVec3::new(x1 as f64 + hw, y1 as f64 + hw, fallback_z + hw),
                );
            }
        }
        if min.is_finite() && max.is_finite() {
            Some((min, max))
        } else {
            None
        }
    }

    /// The aabb the translated copy of `source` carries: moved by the same f32 step.
    pub fn copy_aabb(&self, source: &WireModel) -> [f32; 4] {
        let mut aabb = source.aabb;
        if !self.unshifted && aabb != WireModel::UNBOUNDED_AABB {
            let delta = [self.delta[0] as f32, self.delta[1] as f32];
            aabb[0] += delta[0];
            aabb[1] += delta[1];
            aabb[2] += delta[0];
            aabb[3] += delta[1];
        }
        aabb
    }
}

/// Folds `point` into the box `(min, max)` when it is finite.
fn fold_point(min: &mut glam::DVec3, max: &mut glam::DVec3, point: glam::DVec3) {
    if point.is_finite() {
        *min = min.min(point);
        *max = max.max(point);
    }
}

/// Folds `point`, padded by half a line width `hw` on each side when `hw` is positive.
fn fold_padded(min: &mut glam::DVec3, max: &mut glam::DVec3, point: glam::DVec3, hw: f64) {
    if hw > 0.0 {
        fold_point(min, max, point - glam::DVec3::splat(hw));
        fold_point(min, max, point + glam::DVec3::splat(hw));
    } else {
        fold_point(min, max, point);
    }
}

/// A double-single position as f64: the high part plus the low part.
fn pair_point(high: [f32; 3], low: [f32; 3]) -> glam::DVec3 {
    glam::DVec3::new(
        high[0] as f64 + low[0] as f64,
        high[1] as f64 + low[1] as f64,
        high[2] as f64 + low[2] as f64,
    )
}

/// An f64 position split into its double-single pair.
fn split_point(point: glam::DVec3) -> ([f32; 3], [f32; 3]) {
    use crate::scene::pipeline::text_gpu::split_ds;
    let (xh, xl) = split_ds(point.x);
    let (yh, yl) = split_ds(point.y);
    let (zh, zl) = split_ds(point.z);
    ([xh, yh, zh], [xl, yl, zl])
}

/// The INSERT records that stand in for the block copies of one wire set (PF1-015 A2).
/// A copy `(handle, source_id)` is covered when `copies` names its record and the index
/// of its prototype wire. The copies stay in the set for the CPU consumers (text,
/// picking, snaps); the block upload reads placements and geometry through the records.
#[derive(Debug, Clone)]
pub struct WireRecords {
    pub records: Vec<InstanceRecord>,
    copies: FxHashMap<(u64, u64), (u32, u32)>,
    /// The record of each INSERT handle (the first one, when `shared_handle`).
    by_handle: FxHashMap<u64, usize>,
    /// Whether two records share an INSERT handle: such records bind no runs.
    shared_handle: bool,
    /// The INSERT runs of the set, in logical order, bound by `with_runs` (PF1-015 F3b).
    runs: Vec<RecordRun>,
    /// Whether the set stores no flat copy of the members of its droppable runs (PF1-015 d2).
    members_dropped: bool,
}

/// One INSERT run of a wire set: the `members` wires from logical index `start` are the
/// wires of `records[record]`, in prototype order, and the `count - members` wires after them
/// are the run's extras (PF1-015 F3b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecordRun {
    pub start: usize,
    pub count: usize,
    pub members: usize,
    pub record: usize,
}

impl RecordRun {
    /// The logical indices of the run's members.
    pub fn members(&self) -> std::ops::Range<usize> {
        self.start..self.start + self.members
    }

    /// The logical indices of the run's extras: the wires after its members.
    pub fn extras(&self) -> std::ops::Range<usize> {
        self.start + self.members..self.start + self.count
    }
}

impl WireRecords {
    /// The index over `records`, or `None` when two prototype wires of one INSERT share a
    /// source id. The caller then keeps the copy path for that wire set.
    pub fn build(records: Vec<InstanceRecord>) -> Option<Self> {
        let mut copies: FxHashMap<(u64, u64), (u32, u32)> = FxHashMap::default();
        let mut by_handle: FxHashMap<u64, usize> = FxHashMap::default();
        let mut shared_handle = false;
        for (index, record) in records.iter().enumerate() {
            let handle = record.handle.value();
            if by_handle.contains_key(&handle) {
                shared_handle = true;
            } else {
                by_handle.insert(handle, index);
            }
            for (wire_index, wire) in record.prototype.wires.iter().enumerate() {
                let Some(instance) = wire.render_instance else {
                    continue;
                };
                let previous = copies.insert(
                    (handle, instance.source_id),
                    (index as u32, wire_index as u32),
                );
                if previous.is_some() {
                    return None;
                }
            }
        }
        Some(Self {
            records,
            copies,
            by_handle,
            shared_handle,
            runs: Vec::new(),
            members_dropped: false,
        })
    }

    /// Replaces the records of the INSERTs in `changed` by `added` (their current records)
    /// and drops their runs, in time proportional to those records and the runs (S1-U5b).
    /// The records, copies and kept runs then equal `build` of the same records (in another
    /// record order) bound to the same runs. `false` when `build` or `with_runs` would refuse
    /// the result (two prototype wires of one INSERT share a source id, or two records share
    /// an INSERT): the records are then unusable and the set keeps the copy path.
    pub(crate) fn replace_records(
        &mut self,
        changed: &rustc_hash::FxHashSet<u64>,
        added: Vec<InstanceRecord>,
    ) -> bool {
        if self.shared_handle {
            return false;
        }
        // The kept runs, named by their INSERT while record indices move.
        let kept: Vec<(u64, RecordRun)> = self
            .runs
            .iter()
            .map(|run| (self.records[run.record].handle.value(), *run))
            .filter(|(handle, _)| !changed.contains(handle))
            .collect();
        for &handle in changed {
            let Some(index) = self.by_handle.remove(&handle) else {
                continue;
            };
            self.unindex_copies(index);
            let last = self.records.len() - 1;
            if index != last {
                self.unindex_copies(last);
            }
            self.records.swap_remove(index);
            if index != last {
                self.by_handle.insert(self.records[index].handle.value(), index);
                if !self.index_copies(index) {
                    return false;
                }
            }
        }
        for record in added {
            let handle = record.handle.value();
            if self.by_handle.contains_key(&handle) {
                return false;
            }
            let index = self.records.len();
            self.records.push(record);
            self.by_handle.insert(handle, index);
            if !self.index_copies(index) {
                return false;
            }
        }
        let mut runs = Vec::with_capacity(kept.len());
        for (handle, run) in kept {
            let Some(&record) = self.by_handle.get(&handle) else {
                return false;
            };
            runs.push(RecordRun { record, ..run });
        }
        self.runs = runs;
        true
    }

    /// Binds `runs` (as `with_runs` takes them) besides the runs already bound, with the
    /// checks of `with_runs`. `false` when one does not bind.
    pub(crate) fn bind_more_runs(&mut self, runs: &[(u64, usize, usize, usize)]) -> bool {
        if self.shared_handle {
            return false;
        }
        let mut added = Vec::with_capacity(runs.len());
        for &(handle, start, count, members) in runs {
            let Some(&record) = self.by_handle.get(&handle) else {
                return false;
            };
            if self.records[record].wire_count() != members || members > count {
                return false;
            }
            added.push(RecordRun {
                start,
                count,
                members,
                record,
            });
        }
        if added.is_empty() {
            return true;
        }
        added.sort_by_key(|run| run.start);
        let mut merged = Vec::with_capacity(self.runs.len() + added.len());
        let mut added = added.into_iter().peekable();
        for run in self.runs.drain(..) {
            while let Some(next) = added.next_if(|next| next.start < run.start) {
                merged.push(next);
            }
            merged.push(run);
        }
        merged.extend(added);
        if merged
            .windows(2)
            .any(|pair| pair[0].start + pair[0].count > pair[1].start)
        {
            return false;
        }
        self.runs = merged;
        true
    }

    /// Removes the copies of record `index` from `copies`.
    fn unindex_copies(&mut self, index: usize) {
        let handle = self.records[index].handle.value();
        for wire in self.records[index].prototype.wires.iter() {
            if let Some(instance) = wire.render_instance {
                self.copies.remove(&(handle, instance.source_id));
            }
        }
    }

    /// Adds the copies of record `index` to `copies`; `false` when one is already covered.
    fn index_copies(&mut self, index: usize) -> bool {
        let handle = self.records[index].handle.value();
        for (wire_index, wire) in self.records[index].prototype.wires.iter().enumerate() {
            let Some(instance) = wire.render_instance else {
                continue;
            };
            if self
                .copies
                .insert((handle, instance.source_id), (index as u32, wire_index as u32))
                .is_some()
            {
                return false;
            }
        }
        true
    }

    /// These records for a set that stores no flat copy of the members of its droppable runs
    /// (PF1-015 d2). Only the resident build that drops those members says so.
    pub(crate) fn dropping_members(mut self) -> Self {
        self.members_dropped = true;
        self
    }

    /// Whether the set stores no flat copy of the members of its droppable runs (PF1-015 d2).
    pub fn members_dropped(&self) -> bool {
        self.members_dropped
    }

    /// Binds the INSERT runs of the set: each `(handle, start, count, members)` names the
    /// record of `handle`, the logical index its run starts at, and its wire count. `None`
    /// when a handle has no single record, or a record does not draw `members` wires, or a
    /// run is not a span of the set, so the set keeps the copy path.
    pub fn with_runs(mut self, runs: &[(u64, usize, usize, usize)]) -> Option<Self> {
        if self.shared_handle {
            return None;
        }
        let mut bound = Vec::with_capacity(runs.len());
        for &(handle, start, count, members) in runs {
            let &record = self.by_handle.get(&handle)?;
            if self.records[record].wire_count() != members || members > count {
                return None;
            }
            bound.push(RecordRun {
                start,
                count,
                members,
                record,
            });
        }
        bound.sort_by_key(|run| run.start);
        if bound
            .windows(2)
            .any(|pair| pair[0].start + pair[0].count > pair[1].start)
        {
            return None;
        }
        self.runs = bound;
        Some(self)
    }

    /// These records with their INSERT runs replaced by `runs`, and the same records and copies
    /// (PF1-015 b4.last). A set that moves its runs keeps the records it reads them through.
    pub fn with_relocated_runs(&self, runs: Vec<RecordRun>) -> Self {
        Self {
            records: self.records.clone(),
            copies: self.copies.clone(),
            by_handle: self.by_handle.clone(),
            shared_handle: self.shared_handle,
            runs,
            members_dropped: self.members_dropped,
        }
    }

    /// The INSERT runs of the set, in logical order.
    pub fn runs(&self) -> &[RecordRun] {
        &self.runs
    }

    /// The INSERT run that covers logical index `index`, if one does.
    pub fn run_at(&self, index: usize) -> Option<&RecordRun> {
        let next = self.runs.partition_point(|run| run.start <= index);
        let run = self.runs.get(next.checked_sub(1)?)?;
        (index < run.start + run.count).then_some(run)
    }

    /// The record and prototype wire index that cover the copy `(handle, source_id)`.
    pub fn lookup(&self, handle: u64, source_id: u64) -> Option<(&InstanceRecord, usize)> {
        let &(record, wire) = self.copies.get(&(handle, source_id))?;
        Some((&self.records[record as usize], wire as usize))
    }

    /// The record and prototype wire index that cover `wire`, a copy in the set (PF1-015 A3).
    pub fn record_of(&self, wire: &WireModel) -> Option<(&InstanceRecord, usize)> {
        let (record, index) = self.record_index_of(wire)?;
        Some((&self.records[record], index))
    }

    /// As `record_of`, with the record's index in `records` (PF1-015 E).
    pub fn record_index_of(&self, wire: &WireModel) -> Option<(usize, usize)> {
        let instance = wire.render_instance?;
        let handle = crate::scene::pipeline::wire_gpu::fast_parse_u64(&wire.name)?;
        let &(record, index) = self.copies.get(&(handle, instance.source_id))?;
        Some((record as usize, index as usize))
    }

    /// The same placements over the prototypes `style` returns. Records that share a
    /// prototype should share its styled prototype, so `style` is called once per record.
    pub fn restyled(
        &self,
        mut style: impl FnMut(&Arc<InstancePrototype>) -> Arc<InstancePrototype>,
    ) -> Self {
        let records = self
            .records
            .iter()
            .map(|record| InstanceRecord {
                handle: record.handle,
                name: record.name.clone(),
                prototype: style(&record.prototype),
                delta: record.delta,
                unshifted: record.unshifted,
                plot_hidden: record.plot_hidden,
            })
            .collect();
        Self {
            records,
            copies: self.copies.clone(),
            by_handle: self.by_handle.clone(),
            shared_handle: self.shared_handle,
            runs: self.runs.clone(),
            members_dropped: self.members_dropped,
        }
    }
}

/// What the resident memo keeps for one entity (PF1-015 A1.2): either its wires, or one
/// shared INSERT record with the wires that belong to that INSERT alone.
#[derive(Debug, Clone)]
pub enum EntityRun {
    Wires(Arc<Vec<WireModel>>),
    Shared(Arc<SharedRun>),
}

/// An unclipped INSERT that draws a shared prototype. Its wires are the record's wires
/// followed by `extras` (attribute text and the marker), which belong to this INSERT.
#[derive(Debug)]
pub struct SharedRun {
    pub record: InstanceRecord,
    pub extras: Vec<WireModel>,
    /// The INSERT's layer is not plottable: every wire of the run is plot-hidden.
    pub plot_hidden: bool,
}

impl EntityRun {
    /// How many wires `materialise` gives, without building them.
    pub fn wire_count(&self) -> usize {
        match self {
            EntityRun::Wires(wires) => wires.len(),
            EntityRun::Shared(shared) => shared.record.wire_count() + shared.extras.len(),
        }
    }

    /// The wires this run stores in a resident set (PF1-015 d2). With `drop`, a droppable INSERT
    /// run stores only its extras: its members are read through the record. Any other run stores
    /// what `materialise` gives.
    pub fn stored_wires(&self, drop: bool) -> Vec<WireModel> {
        match self {
            EntityRun::Shared(shared) if drop && !shared.record.stores_flat() => {
                let mut out = shared.extras.clone();
                if shared.plot_hidden {
                    for wire in &mut out {
                        wire.plot_visible = false;
                    }
                }
                out
            }
            _ => self.materialise(),
        }
    }

    /// The entity's wires as copies, in draw order.
    pub fn materialise(&self) -> Vec<WireModel> {
        match self {
            EntityRun::Wires(wires) => wires.as_ref().clone(),
            EntityRun::Shared(shared) => {
                let mut out = shared.record.materialise();
                out.extend(shared.extras.iter().cloned());
                if shared.plot_hidden {
                    for wire in &mut out {
                        wire.plot_visible = false;
                    }
                }
                out
            }
        }
    }
}

/// Copy of `source` moved by `delta`: the arithmetic of the translated copy path.
/// Moves one tangent geometry by `delta`, as a translated copy moves its tangents.
fn translate_tangent_geom(tangent: &mut TangentGeom, delta: [f64; 3]) {
    match tangent {
        TangentGeom::Line { p1, p2 } => {
            for axis in 0..3 {
                p1[axis] += delta[axis];
                p2[axis] += delta[axis];
            }
        }
        TangentGeom::Circle { center, .. } => {
            for axis in 0..3 {
                center[axis] += delta[axis];
            }
        }
        TangentGeom::PlanarCircle { center, .. }
        | TangentGeom::Arc { center, .. }
        | TangentGeom::PlanarEllipse { center, .. } => {
            for axis in 0..3 {
                center[axis] += delta[axis];
            }
        }
        TangentGeom::PlanarCurve { origin, .. } => {
            for axis in 0..3 {
                origin[axis] += delta[axis];
            }
        }
    }
}

pub fn translated_prototype_wire(source: &WireModel, name: &str, delta: [f64; 3]) -> WireModel {
    let mut wire = source.clone();
    wire.name = name.to_string();
    if let Some(instance) = wire.render_instance.as_mut() {
        for axis in 0..3 {
            instance.translation[axis] += delta[axis];
        }
    }
    translate_double_single(&mut wire.points, &mut wire.points_low, delta);
    translate_double_single(&mut wire.fill_tris, &mut wire.fill_tris_low, delta);
    translate_double_single(&mut wire.pick_tris, &mut wire.pick_tris_low, delta);
    if let Some(marker) = &mut wire.point_marker {
        marker.origin += glam::DVec3::from_array(delta);
    }
    for (point, _) in &mut wire.snap_pts {
        point.x += delta[0];
        point.y += delta[1];
        point.z += delta[2];
    }
    for point in &mut wire.key_vertices {
        point[0] += delta[0];
        point[1] += delta[1];
        point[2] += delta[2];
    }
    for tangent in &mut wire.tangent_geoms {
        translate_tangent_geom(tangent, delta);
    }
    wire.map_text_layout(
        &|p| [p[0] + delta[0], p[1] + delta[1], p[2] + delta[2]],
        1.0,
        0.0,
    );
    if wire.aabb != WireModel::UNBOUNDED_AABB {
        let delta_f32 = [delta[0] as f32, delta[1] as f32, delta[2] as f32];
        wire.aabb[0] += delta_f32[0];
        wire.aabb[1] += delta_f32[1];
        wire.aabb[2] += delta_f32[0];
        wire.aabb[3] += delta_f32[1];
    }
    wire
}

fn translate_double_single(points: &mut [[f32; 3]], lows: &mut Vec<[f32; 3]>, delta: [f64; 3]) {
    if points.is_empty() {
        return;
    }
    if lows.len() != points.len() {
        lows.resize(points.len(), [0.0; 3]);
    }
    for (point, low) in points.iter_mut().zip(lows.iter_mut()) {
        for axis in 0..3 {
            let value = point[axis] as f64 + low[axis] as f64 + delta[axis];
            let high = value as f32;
            point[axis] = high;
            low[axis] = (value - high as f64) as f32;
        }
    }
}
