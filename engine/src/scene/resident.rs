//! The resident wire set a scene reads (PF1-015 F3b).
//!
//! A set is its ordinary wires, plus the INSERT runs of its layout. A run's first `members`
//! wires are the copies of its record's prototype wires, and the rest are its extras. A logical
//! index is the position a wire has in the set's order, copies included. A member that draws
//! through a render instance is read as a view over its record; every other wire is read as the
//! flat wire it stands on.
//!
//! A set may drop the members of some of its runs from storage (PF1-015 d1): those runs are its
//! holes. A logical index in a hole has no flat slot, and is read through its record alone. The
//! flat wires after a hole are stored at their logical index less the members of the holes before
//! them. A set with no hole stores every logical index at itself.

use std::sync::Arc;

use crate::scene::model::instance_record::{LiveWire, RecordRun, WireRecords};
use crate::scene::model::wire_model::WireModel;
use crate::scene::pick::interaction_index::{CandidateWire, WireIter, WireSource};

/// The wires of one resident set, the INSERT records bound to its runs, and its holes.
#[derive(Clone)]
pub struct ResidentWires {
    ordinary: Arc<Vec<WireModel>>,
    records: Option<Arc<WireRecords>>,
    /// The dropped members of the set's runs. `None` stores every logical index at its own slot.
    holes: Option<Arc<Holes>>,
}

/// The holes of a resident set (PF1-015 d1): one per run whose members have no flat slot.
///
/// A hole is `start..start + members` in logical order. Its wires are read through their record,
/// and the set's wires after it are stored `members` slots earlier for each hole before them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Holes {
    list: Vec<Hole>,
    logical_len: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hole {
    /// The logical index of the hole's first member.
    start: usize,
    /// The number of members the hole drops.
    members: usize,
    /// The members of this hole and of every hole before it.
    dropped_through: usize,
}

impl Holes {
    /// The holes over a set of `logical_len` wires. Each `(start, members)` names the first
    /// logical index and the count of a run's dropped members, in logical order; a run with no
    /// members is no hole. `None` when a hole runs past the set, or overlaps or precedes the hole
    /// before it.
    pub(crate) fn new(logical_len: usize, runs: &[(usize, usize)]) -> Option<Self> {
        let mut list = Vec::with_capacity(runs.len());
        let mut dropped = 0usize;
        let mut previous_end = 0usize;
        for &(start, members) in runs {
            if members == 0 {
                continue;
            }
            let end = start.checked_add(members)?;
            if start < previous_end || end > logical_len {
                return None;
            }
            dropped += members;
            list.push(Hole {
                start,
                members,
                dropped_through: dropped,
            });
            previous_end = end;
        }
        Some(Self { list, logical_len })
    }

    /// These holes over `logical_len` wires, after the wires `dropped` (in logical order, none of
    /// them a hole member) left the set. Each hole moves by the dropped wires before it. Infallible:
    /// a hole stays in range because every dropped wire lay outside the holes.
    pub(crate) fn moved(&self, dropped: &[usize], logical_len: usize) -> Self {
        let mut list = Vec::with_capacity(self.list.len());
        let mut dropped_so_far = 0usize;
        for hole in &self.list {
            let before = dropped.partition_point(|&at| at < hole.start);
            dropped_so_far += hole.members;
            list.push(Hole {
                start: hole.start - before,
                members: hole.members,
                dropped_through: dropped_so_far,
            });
        }
        Self { list, logical_len }
    }

    /// The logical length of the set these holes are over.
    pub(crate) fn logical_len(&self) -> usize {
        self.logical_len
    }

    /// The number of wires the set stores: its logical length less every dropped member.
    pub(crate) fn stored_len(&self) -> usize {
        self.logical_len - self.list.last().map_or(0, |hole| hole.dropped_through)
    }

    /// The flat slot logical index `index` is stored at. `None` for a dropped member, and for an
    /// index past the set.
    pub(crate) fn physical(&self, index: usize) -> Option<usize> {
        if index >= self.logical_len {
            return None;
        }
        let next = self.list.partition_point(|hole| hole.start <= index);
        let Some(hole) = next.checked_sub(1).and_then(|at| self.list.get(at)) else {
            return Some(index);
        };
        if index < hole.start + hole.members {
            return None;
        }
        index.checked_sub(hole.dropped_through)
    }

    /// The holes as `(start, members)` pairs, in logical order.
    #[cfg(test)]
    pub(crate) fn runs(&self) -> Vec<(usize, usize)> {
        self.list
            .iter()
            .map(|hole| (hole.start, hole.members))
            .collect()
    }

    /// The number of flat wires stored before logical index `index`. A logical run `start..end`
    /// is stored at `stored_before(start)..stored_before(end)`. `None` past the set.
    pub(crate) fn stored_before(&self, index: usize) -> Option<usize> {
        if index > self.logical_len {
            return None;
        }
        let next = self.list.partition_point(|hole| hole.start < index);
        let dropped = match next.checked_sub(1).and_then(|at| self.list.get(at)) {
            None => 0,
            Some(hole) => {
                let before = hole.dropped_through - hole.members;
                before + index.min(hole.start + hole.members) - hole.start
            }
        };
        index.checked_sub(dropped)
    }

    /// These holes after the logical run `start..start + old_len` became `new_len` wires, the
    /// first `members` of them dropped members (PF1-015 d3). A hole before the run keeps its
    /// start, and a hole after it moves by the change in length. `None` when the result is not a
    /// valid set of holes.
    pub(crate) fn replaced(
        &self,
        start: usize,
        old_len: usize,
        new_len: usize,
        members: usize,
    ) -> Option<Self> {
        let end = start.checked_add(old_len)?;
        let logical_len = self
            .logical_len
            .checked_sub(old_len)?
            .checked_add(new_len)?;
        let mut runs = Vec::with_capacity(self.list.len() + 1);
        let mut placed = false;
        for hole in &self.list {
            if hole.start >= start && hole.start < end {
                continue;
            }
            if hole.start >= end && !placed {
                if members > 0 {
                    runs.push((start, members));
                }
                placed = true;
            }
            let at = if hole.start >= end {
                hole.start.checked_sub(old_len)?.checked_add(new_len)?
            } else {
                hole.start
            };
            runs.push((at, hole.members));
        }
        if !placed && members > 0 {
            runs.push((start, members));
        }
        Self::new(logical_len, &runs)
    }
}

/// The stored wires of a resident set under a patch, and the holes its dropped members leave
/// (PF1-015 d3). An edit replaces one logical run: its stored wires are spliced where the holes map
/// the run, so a dropped member takes no stored slot and no other run is copied.
pub(crate) struct WireEdit {
    stored: Vec<WireModel>,
    holes: Holes,
}

impl WireEdit {
    /// The edit of `stored` with `holes`. `None` when `stored` is not the stored wires of `holes`.
    pub(crate) fn new(stored: Vec<WireModel>, holes: Holes) -> Option<Self> {
        (stored.len() == holes.stored_len()).then_some(Self { stored, holes })
    }

    /// The logical length of the set being edited.
    pub(crate) fn logical_len(&self) -> usize {
        self.holes.logical_len()
    }

    /// The holes of the set being edited.
    pub(crate) fn holes(&self) -> &Holes {
        &self.holes
    }

    /// Replaces the logical run `start..start + old_len` by `new_len` logical wires, the first
    /// `members` of them dropped members, and whose other wires are `stored_run`, in order. `None`
    /// when the run does not fit the set or its stored wires do not match its shape.
    pub(crate) fn replace(
        &mut self,
        start: usize,
        old_len: usize,
        new_len: usize,
        members: usize,
        stored_run: Vec<WireModel>,
    ) -> Option<()> {
        if members > new_len || stored_run.len() != new_len - members {
            return None;
        }
        let end = start.checked_add(old_len)?;
        let holes = self.holes.replaced(start, old_len, new_len, members)?;
        let from = self.holes.stored_before(start)?;
        let to = self.holes.stored_before(end)?;
        self.stored.splice(from..to, stored_run);
        self.holes = holes;
        (self.stored.len() == self.holes.stored_len()).then_some(())
    }

    /// The stored wires, for the set that holds them.
    pub(crate) fn into_stored(self) -> Vec<WireModel> {
        self.stored
    }
}

impl ResidentWires {
    /// A set of ordinary wires, with no records.
    pub fn new(ordinary: Arc<Vec<WireModel>>) -> Self {
        Self {
            ordinary,
            records: None,
            holes: None,
        }
    }

    /// A set whose INSERT runs are bound to `records`, when it has any. A set whose records
    /// dropped their droppable members has the holes of those members (PF1-015 d2).
    pub(crate) fn with_records(
        ordinary: Arc<Vec<WireModel>>,
        records: Option<Arc<WireRecords>>,
    ) -> Self {
        let holes = records
            .as_deref()
            .filter(|records| records.members_dropped())
            .and_then(|records| dropped_holes(ordinary.len(), records));
        Self {
            ordinary,
            records,
            holes,
        }
    }

    /// A set over `ordinary`, which stores every logical index of `holes` but its dropped
    /// members, with the records bound to its runs (PF1-015 d1). `None` when `ordinary` does not
    /// hold exactly the wires `holes` stores.
    #[cfg(test)]
    pub(crate) fn with_holes(
        ordinary: Arc<Vec<WireModel>>,
        records: Option<Arc<WireRecords>>,
        holes: Holes,
    ) -> Option<Self> {
        (ordinary.len() == holes.stored_len()).then(|| Self {
            ordinary,
            records,
            holes: Some(Arc::new(holes)),
        })
    }

    /// The flat wires as stored. A record member's flat wire is its copy, until the
    /// records take over the members (PF1-015 F3b).
    pub fn ordinary(&self) -> &[WireModel] {
        self.ordinary.as_slice()
    }

    /// The shared storage of the flat wires. Its identity keys the set's record overlay.
    pub fn ordinary_arc(&self) -> &Arc<Vec<WireModel>> {
        &self.ordinary
    }

    /// The records that stand in for copies of this set, if any.
    pub fn records(&self) -> Option<&WireRecords> {
        self.records.as_deref()
    }

    /// The holes of this set: the dropped members of its droppable INSERT runs (PF1-015 d1).
    /// `None` when the set stores every logical index at its own slot.
    pub(crate) fn holes(&self) -> Option<&Holes> {
        self.holes.as_deref()
    }

    /// The records of the set, shared, when it has any.
    pub fn records_arc(&self) -> Option<&Arc<WireRecords>> {
        self.records.as_ref()
    }

    /// Whether `a` and `b` hold the same wires.
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        Arc::ptr_eq(&a.ordinary, &b.ordinary)
    }

    /// The logical indices of a run's members.
    pub fn members_of(run: &RecordRun) -> std::ops::Range<usize> {
        run.members()
    }

    /// The logical indices of a run's extras.
    pub fn extras_of(run: &RecordRun) -> std::ops::Range<usize> {
        run.extras()
    }

    /// The flat slot logical index `index` is stored at, or `None` when it is not stored: a
    /// dropped member, or an index past the set.
    pub fn physical(&self, index: usize) -> Option<usize> {
        match &self.holes {
            Some(holes) => holes.physical(index),
            None => (index < self.ordinary.len()).then_some(index),
        }
    }

    /// How many wires the set reads, in logical order.
    pub fn len(&self) -> usize {
        self.holes
            .as_ref()
            .map_or(self.ordinary.len(), |holes| holes.logical_len())
    }

    /// Whether the set reads no wire.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The wire at logical index `index`, read as the set holds it: a render-instance member
    /// as a view over its record, any other wire as its flat wire. A dropped member has no flat
    /// wire, so it is read through its record alone.
    pub fn get(&self, index: usize) -> Option<CandidateWire<'_>> {
        if index >= self.len() {
            return None;
        }
        match self.physical(index) {
            Some(slot) => {
                let flat = self.ordinary.as_slice().get(slot)?;
                CandidateWire::logical(index, flat, self.records.as_deref())
            }
            None => CandidateWire::dropped_member(index, self.records.as_deref()?),
        }
    }

    /// The set without the wires `drop` selects, with `tail` appended after them, as a new set
    /// (PF1-015 b4.last). `drop` is asked only of wires no INSERT run covers: a run keeps its
    /// members and extras, and its runs move to their new logical starts.
    pub(crate) fn rebuilt(
        &self,
        drop: impl Fn(&CandidateWire<'_>) -> bool,
        tail: Vec<WireModel>,
    ) -> Self {
        let covered = |index: usize| {
            self.records
                .as_deref()
                .is_some_and(|records| records.run_at(index).is_some())
        };
        let mut ordinary = Vec::with_capacity(self.ordinary.len() + tail.len());
        let mut dropped = Vec::new();
        for index in 0..self.len() {
            let Some(view) = self.get(index) else {
                continue;
            };
            if !covered(index) && drop(&view) {
                dropped.push(index);
                continue;
            }
            // A wire the set stores is kept as the set reads it: an INSERT member as a copy of
            // its record, any other wire as its own flat wire. A dropped member has no slot.
            if self.physical(index).is_some() {
                ordinary.push(view.wire().into_owned());
            }
        }
        // The tail follows the kept wires in logical order, and is stored where it is read.
        let logical_len = self.len() - dropped.len() + tail.len();
        ordinary.extend(tail);
        let holes = self
            .holes
            .as_deref()
            .map(|holes| Arc::new(holes.moved(&dropped, logical_len)));
        let records = self.records.as_deref().map(|records| {
            let runs = records
                .runs()
                .iter()
                .map(|run| RecordRun {
                    start: run.start - dropped.partition_point(|&at| at < run.start),
                    ..*run
                })
                .collect();
            Arc::new(records.with_relocated_runs(runs))
        });
        Self {
            ordinary: Arc::new(ordinary),
            records,
            holes,
        }
    }

    /// The wires in logical order, as views.
    pub fn iter(&self) -> WireIter<'_> {
        WireIter::Set {
            set: self,
            next: 0..self.len(),
        }
    }

    /// Calls `visit` on each wire of the set in logical order, as a paper projection or a plot
    /// reads it. A copy a record covers is built from its record for that call alone, so one copy
    /// is alive at a time (PF1-015 F1). Any other wire is visited as it is.
    pub(crate) fn for_each_wire(&self, mut visit: impl FnMut(&WireModel)) {
        for wire in self.iter() {
            let _live = wire.record_member().map(|_| LiveWire::hold());
            let copy = wire.wire();
            visit(&copy);
        }
    }
}

/// The holes that the dropped droppable members of `records` leave in a set of `stored` flat
/// wires (PF1-015 d2). `None` when the runs do not fit the stored count, which only a broken
/// build could give.
pub(crate) fn dropped_holes(stored: usize, records: &WireRecords) -> Option<Arc<Holes>> {
    let runs: Vec<(usize, usize)> = records
        .runs()
        .iter()
        .filter(|run| {
            records
                .records
                .get(run.record)
                .is_some_and(|record| !record.stores_flat())
        })
        .map(|run| (run.start, run.members))
        .collect();
    let dropped: usize = runs.iter().map(|&(_, members)| members).sum();
    let holes = Holes::new(stored.checked_add(dropped)?, &runs)?;
    debug_assert_eq!(holes.stored_len(), stored, "the stored wires are the set's");
    (holes.stored_len() == stored).then(|| Arc::new(holes))
}

impl WireSource for ResidentWires {
    fn iter(&self) -> WireIter<'_> {
        ResidentWires::iter(self)
    }

    fn len(&self) -> usize {
        ResidentWires::len(self)
    }

    fn get(&self, index: usize) -> Option<CandidateWire<'_>> {
        ResidentWires::get(self, index)
    }

    fn source_wire(&self, index: u32) -> Option<CandidateWire<'_>> {
        ResidentWires::get(self, index as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::Holes;

    /// The physical slot of every logical index of `holes`, in order.
    fn slots(holes: &Holes) -> Vec<Option<usize>> {
        (0..holes.logical_len())
            .map(|index| holes.physical(index))
            .collect()
    }

    #[test]
    fn a_set_without_holes_stores_each_index_at_itself() {
        let holes = Holes::new(5, &[]).expect("no holes is valid");
        assert_eq!(holes.stored_len(), 5);
        assert_eq!(slots(&holes), (0..5).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn a_hole_drops_its_members_and_shifts_the_wires_after_it() {
        // Members 2, 3, 4 are dropped: 0 and 1 keep their slots, 5..10 move down by three.
        let holes = Holes::new(10, &[(2, 3)]).expect("one hole");
        assert_eq!(holes.stored_len(), 7);
        assert_eq!(
            slots(&holes),
            [
                Some(0),
                Some(1),
                None,
                None,
                None,
                Some(2),
                Some(3),
                Some(4),
                Some(5),
                Some(6)
            ]
        );
    }

    #[test]
    fn a_hole_at_index_zero_drops_from_the_first_wire() {
        let holes = Holes::new(6, &[(0, 3)]).expect("a hole at the start");
        assert_eq!(holes.stored_len(), 3);
        assert_eq!(slots(&holes), [None, None, None, Some(0), Some(1), Some(2)]);
    }

    #[test]
    fn adjacent_holes_both_shift_the_wires_after_them() {
        // Members 0..2 and 2..5 are both dropped; wires 5..8 are stored at 0..3.
        let holes = Holes::new(8, &[(0, 2), (2, 3)]).expect("adjacent holes");
        assert_eq!(holes.stored_len(), 3);
        assert_eq!(
            slots(&holes),
            [None, None, None, None, None, Some(0), Some(1), Some(2)]
        );
    }

    #[test]
    fn a_hole_before_the_markers_shifts_the_marker_tail() {
        // Wires 6..9 are a hole's members; the markers are 9..12, stored at 6..9.
        let holes = Holes::new(12, &[(6, 3)]).expect("a hole before the markers");
        assert_eq!(holes.stored_len(), 9);
        assert_eq!(holes.physical(5), Some(5));
        assert_eq!(holes.physical(8), None);
        assert_eq!(holes.physical(9), Some(6));
        assert_eq!(holes.physical(11), Some(8));
        assert_eq!(holes.physical(12), None, "no index past the set");
    }

    #[test]
    fn the_search_finds_each_edge_of_each_hole() {
        // Holes 3..5 and 8..10 in a set of 12.
        let holes = Holes::new(12, &[(3, 2), (8, 2)]).expect("two holes");
        // The first member, the last member and the wire after each hole.
        assert_eq!(holes.physical(2), Some(2));
        assert_eq!(holes.physical(3), None);
        assert_eq!(holes.physical(4), None);
        assert_eq!(holes.physical(5), Some(3));
        assert_eq!(holes.physical(7), Some(5));
        assert_eq!(holes.physical(8), None);
        assert_eq!(holes.physical(9), None);
        assert_eq!(holes.physical(10), Some(6));
        assert_eq!(holes.physical(11), Some(7));
        assert_eq!(holes.stored_len(), 8);
    }

    #[test]
    fn a_run_with_no_members_is_no_hole() {
        let holes = Holes::new(4, &[(1, 0)]).expect("an empty run is skipped");
        assert_eq!(holes.stored_len(), 4);
        assert_eq!(slots(&holes), (0..4).map(Some).collect::<Vec<_>>());
    }

    #[test]
    fn a_hole_past_the_set_or_out_of_order_is_refused() {
        assert!(
            Holes::new(4, &[(2, 3)]).is_none(),
            "a hole runs past the set"
        );
        assert!(
            Holes::new(10, &[(2, 3), (4, 1)]).is_none(),
            "overlapping holes"
        );
        assert!(
            Holes::new(10, &[(6, 1), (2, 1)]).is_none(),
            "holes out of order"
        );
        assert!(
            Holes::new(usize::MAX, &[(usize::MAX, 2)]).is_none(),
            "an overflowing hole"
        );
    }

    #[test]
    fn moving_holes_for_dropped_wires_keeps_them_over_the_same_members() {
        // Holes 4..6 in 10 wires; drop wires 1 and 2 (before the hole) and 8 (after it).
        let holes = Holes::new(10, &[(4, 2)]).expect("one hole");
        let moved = holes.moved(&[1, 2, 8], 7);
        assert_eq!(moved.logical_len(), 7);
        assert_eq!(moved.stored_len(), 5);
        assert_eq!(
            moved.physical(2),
            None,
            "the hole starts at 2 once 1 and 2 fall away"
        );
        assert_eq!(moved.physical(3), None);
        assert_eq!(moved.physical(4), Some(2));
    }
}
