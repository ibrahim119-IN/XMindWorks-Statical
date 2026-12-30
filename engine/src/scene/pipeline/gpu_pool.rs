//! Shared descriptor pages. A range stays allocated until its last draw drops it.

use iced::wgpu;
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub(super) struct TextureIdentity {
    pixels: Arc<Vec<u8>>,
    width: u32,
    height: u32,
    format: wgpu::TextureFormat,
}

impl TextureIdentity {
    pub fn new(pixels: &Arc<Vec<u8>>, width: u32, height: u32, format: wgpu::TextureFormat) -> Self {
        Self { pixels: Arc::clone(pixels), width, height, format }
    }
}

impl PartialEq for TextureIdentity {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.pixels, &other.pixels)
            && self.width == other.width
            && self.height == other.height
            && self.format == other.format
    }
}

impl Eq for TextureIdentity {}

impl std::hash::Hash for TextureIdentity {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        Arc::as_ptr(&self.pixels).hash(state);
        self.width.hash(state);
        self.height.hash(state);
        self.format.hash(state);
    }
}

struct UniformPage {
    buffers: Vec<wgpu::Buffer>,
    strides: Vec<u64>,
    free: Mutex<Vec<u32>>,
    pending: Mutex<Vec<PendingWrite>>,
}

/// A write held until the owner's upload ends. Each `write_buffer` stages its
/// own buffer, and thousands of small ones in one frame slow every later
/// allocation on DX12; `GpuPool::flush` sends one write per contiguous run.
struct PendingWrite {
    buffer: usize,
    offset: u64,
    bytes: Vec<u8>,
}

/// Coalesce `pending` per buffer in write order. A uniform write starts its
/// slot, so the gap up to the next slot is that slot's own padding and is
/// filled with zeros; storage runs join only when they touch.
fn flush_writes(
    queue: &wgpu::Queue,
    buffers: &[&wgpu::Buffer],
    strides: &[u64],
    pending: &Mutex<Vec<PendingWrite>>,
) {
    let writes = std::mem::take(&mut *pending.lock().unwrap_or_else(|e| e.into_inner()));
    for (index, offset, bytes) in coalesce(writes, strides) {
        queue.write_buffer(buffers[index], offset, &bytes);
    }
}

/// The runs `flush_writes` sends, in an order that keeps each buffer's writes
/// in the order they were made.
fn coalesce(mut writes: Vec<PendingWrite>, strides: &[u64]) -> Vec<(usize, u64, Vec<u8>)> {
    // Stable: each buffer's writes stay in the order they were made.
    writes.sort_by_key(|write| write.buffer);
    let mut runs = Vec::new();
    let mut run: Option<(usize, u64, Vec<u8>, u64)> = None;
    for write in writes {
        if let Some((index, start, bytes, last)) = run.as_mut() {
            let end = *start + bytes.len() as u64;
            let stride = strides.get(*index).copied();
            let joins = write.buffer == *index
                && (write.offset == end
                    || stride.is_some_and(|stride| write.offset > end && write.offset == *last + stride));
            if joins {
                bytes.resize((write.offset - *start) as usize, 0);
                bytes.extend_from_slice(&write.bytes);
                *last = write.offset;
                continue;
            }
        }
        if let Some((index, start, bytes, _)) = run.replace((write.buffer, write.offset, write.bytes, write.offset)) {
            runs.push((index, start, bytes));
        }
    }
    if let Some((index, start, bytes, _)) = run {
        runs.push((index, start, bytes));
    }
    runs
}

#[cfg(test)]
mod coalesce_tests {
    use super::{coalesce, PendingWrite};

    fn write(buffer: usize, offset: u64, bytes: &[u8]) -> PendingWrite {
        PendingWrite { buffer, offset, bytes: bytes.to_vec() }
    }

    #[test]
    fn uniform_slots_in_sequence_go_out_as_one_write_with_zeroed_padding() {
        let runs = coalesce(vec![write(0, 0, &[1; 8]), write(0, 256, &[2; 8]), write(0, 512, &[3; 8])], &[256]);
        assert_eq!(runs.len(), 1);
        let (_, offset, bytes) = &runs[0];
        assert_eq!(*offset, 0);
        assert_eq!(bytes.len(), 520);
        assert_eq!(&bytes[..8], &[1; 8]);
        assert!(bytes[8..256].iter().all(|byte| *byte == 0));
        assert_eq!(&bytes[256..264], &[2; 8]);
        assert_eq!(&bytes[512..], &[3; 8]);
    }

    #[test]
    fn a_skipped_slot_is_never_overwritten() {
        // Slot 1 belongs to a live allocation that was not rewritten.
        let runs = coalesce(vec![write(0, 0, &[1; 8]), write(0, 512, &[3; 8])], &[256]);
        assert_eq!(runs, vec![(0, 0, vec![1; 8]), (0, 512, vec![3; 8])]);
    }

    #[test]
    fn storage_joins_only_touching_ranges_and_keeps_rewrite_order() {
        let writes = vec![write(0, 0, &[1; 4]), write(0, 4, &[2; 4]), write(0, 16, &[3; 4]), write(0, 0, &[9; 4])];
        let runs = coalesce(writes, &[]);
        assert_eq!(runs, vec![(0, 0, vec![1, 1, 1, 1, 2, 2, 2, 2]), (0, 16, vec![3; 4]), (0, 0, vec![9; 4])]);
    }

    #[test]
    fn each_buffer_keeps_its_own_runs() {
        let writes = vec![write(0, 0, &[1; 4]), write(1, 0, &[2; 4]), write(0, 256, &[3; 4])];
        let runs = coalesce(writes, &[256, 256]);
        assert_eq!(runs.len(), 2);
        assert_eq!((runs[0].0, runs[0].1, runs[0].2.len()), (0, 0, 260));
        assert_eq!(runs[1], (1, 0, vec![2; 4]));
    }
}

struct UniformSlot {
    page: Arc<UniformPage>,
    slot: u32,
    offsets: Vec<u32>,
}

impl Drop for UniformSlot {
    fn drop(&mut self) {
        self.page
            .free
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(self.slot);
    }
}

struct Page {
    uniforms: Arc<UniformPage>,
    storage: Option<wgpu::Buffer>,
    bind_group: Arc<wgpu::BindGroup>,
    free: Mutex<Vec<std::ops::Range<u32>>>,
    pending: Mutex<Vec<PendingWrite>>,
    #[cfg(test)]
    view_slots: usize,
}

pub(super) struct GpuAllocation {
    page: Arc<Page>,
    uniform: Arc<UniformSlot>,
    range: std::ops::Range<u32>,
    pub offsets: Vec<u32>,
}

impl GpuAllocation {
    pub fn bind_group(&self) -> &Arc<wgpu::BindGroup> {
        &self.page.bind_group
    }

    pub fn base(&self) -> u32 {
        self.range.start
    }

    /// Held until the pool's `flush`, which the upload owner calls once.
    pub fn write_uniform(&self, index: usize, bytes: &[u8]) {
        self.uniform.page.pending.lock().unwrap_or_else(|e| e.into_inner()).push(PendingWrite {
            buffer: index,
            offset: self.offsets[index] as u64,
            bytes: bytes.to_vec(),
        });
    }

    pub fn write_storage(&self, stride: u64, bytes: &[u8]) {
        if self.page.storage.is_some() {
            self.page.pending.lock().unwrap_or_else(|e| e.into_inner()).push(PendingWrite {
                buffer: 0,
                offset: self.range.start as u64 * stride,
                bytes: bytes.to_vec(),
            });
        }
    }
}

impl Drop for GpuAllocation {
    fn drop(&mut self) {
        let mut free = self.page.free.lock().unwrap_or_else(|e| e.into_inner());
        if !self.range.is_empty() {
            free.push(self.range.clone());
            free.sort_unstable_by_key(|range| range.start);
            let mut merged: Vec<std::ops::Range<u32>> = Vec::new();
            for range in free.drain(..) {
                if let Some(last) = merged.last_mut() {
                    if last.end == range.start {
                        last.end = range.end;
                        continue;
                    }
                }
                merged.push(range);
            }
            *free = merged;
        }
    }
}

pub(super) struct GpuPool {
    pages: Vec<Arc<Page>>,
    uniform_pages: Vec<Arc<UniformPage>>,
    uniforms: Vec<(u32, u64)>,
    strides: Vec<u64>,
    slots: u32,
    storage: Option<(u32, u64)>,
    records: u32,
    next_slots: u32,
    next_records: u32,
}

impl GpuPool {
    pub fn new(
        device: &wgpu::Device,
        uniforms: &[(u32, u64)],
        storage: Option<(u32, u64)>,
    ) -> Self {
        let alignment = u64::from(device.limits().min_uniform_buffer_offset_alignment).max(256);
        let strides: Vec<_> = uniforms
            .iter()
            .map(|(_, size)| size.div_ceil(alignment) * alignment)
            .collect();
        let budget = super::gpu_budget::buffer_budget(device) as u64;
        let largest = strides.iter().copied().max().unwrap_or(alignment);
        // Dynamic offsets are u32 even when the device can allocate larger buffers.
        let slots = (budget.min(u32::MAX as u64) / largest) as u32;
        let records = storage.map_or(0, |(_, stride)| {
            (budget.min(device.limits().max_storage_buffer_binding_size as u64) / stride) as u32
        });
        let next_records = storage.map_or(0, |(_, stride)| {
            ((64 * 1024u64).div_ceil(stride) as u32).min(records)
        });
        Self {
            pages: Vec::new(),
            uniform_pages: Vec::new(),
            uniforms: uniforms.to_vec(),
            strides,
            slots,
            storage,
            records,
            next_slots: 64.min(slots),
            next_records,
        }
    }

    pub fn max_records(&self) -> usize {
        self.records as usize
    }

    pub fn allocate(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        records: u32,
    ) -> Option<Arc<GpuAllocation>> {
        self.allocate_with_uniform(device, layout, records, None)
    }

    pub fn allocate_with_uniform(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        records: u32,
        previous: Option<&Arc<GpuAllocation>>,
    ) -> Option<Arc<GpuAllocation>> {
        self.allocate_with_entries(device, layout, records, previous, &[])
    }

    pub fn allocate_with_entries(
        &mut self,
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        records: u32,
        previous: Option<&Arc<GpuAllocation>>,
        extra: &[wgpu::BindGroupEntry<'_>],
    ) -> Option<Arc<GpuAllocation>> {
        if self.slots == 0 || records > self.records {
            return None;
        }
        self.collect_empty_pages();
        let uniform = previous
            .map(|allocation| Arc::clone(&allocation.uniform))
            .or_else(|| self.uniform_pages.iter().find_map(|page| self.take_uniform(page)))
            .unwrap_or_else(|| {
                let slots = self.next_slots;
                self.next_slots = slots.saturating_mul(2).min(self.slots);
                let buffers = self
                    .strides
                    .iter()
                    .map(|stride| {
                        device.create_buffer(&wgpu::BufferDescriptor {
                            label: Some("gpu_pool.uniforms"),
                            size: slots as u64 * stride,
                            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                            mapped_at_creation: false,
                        })
                    })
                    .collect();
                let page = Arc::new(UniformPage {
                    buffers,
                    strides: self.strides.clone(),
                    free: Mutex::new((1..slots).rev().collect()),
                    pending: Mutex::new(Vec::new()),
                });
                let uniform = Arc::new(UniformSlot {
                    page: Arc::clone(&page),
                    slot: 0,
                    offsets: vec![0; self.strides.len()],
                });
                self.uniform_pages.push(page);
                uniform
            });
        for page in &self.pages {
            if Arc::ptr_eq(&page.uniforms, &uniform.page) {
                if let Some(allocation) = self.take_range(page, records, &uniform) {
                    return Some(allocation);
                }
            }
        }
        let page_records = self.next_records.max(records);
        self.next_records = page_records.saturating_mul(2).min(self.records);
        let storage = self.storage.map(|(_, stride)| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("gpu_pool.storage"),
                size: page_records as u64 * stride,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            })
        });
        let mut entries: Vec<_> = self
            .uniforms
            .iter()
            .zip(&uniform.page.buffers)
            .map(|(&(binding, size), buffer)| wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                    buffer,
                    offset: 0,
                    size: wgpu::BufferSize::new(size),
                }),
            })
            .collect();
        if let (Some((binding, _)), Some(buffer)) = (self.storage, &storage) {
            entries.push(wgpu::BindGroupEntry {
                binding,
                resource: buffer.as_entire_binding(),
            });
        }
        entries.extend_from_slice(extra);
        let bind_group = Arc::new(device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("gpu_pool.bind_group"),
            layout,
            entries: &entries,
        }));
        let page = Arc::new(Page {
            uniforms: Arc::clone(&uniform.page),
            storage,
            bind_group,
            free: Mutex::new(vec![0..page_records]),
            pending: Mutex::new(Vec::new()),
            #[cfg(test)]
            view_slots: usize::from(self.storage.is_some())
                + extra.iter().filter(|entry| !matches!(&entry.resource, wgpu::BindingResource::Sampler(_) | wgpu::BindingResource::SamplerArray(_))).count()
                + usize::from(extra.iter().any(|entry| matches!(&entry.resource, wgpu::BindingResource::Sampler(_) | wgpu::BindingResource::SamplerArray(_)))),
        });
        let allocation = self.take_range(&page, records, &uniform);
        self.pages.push(page);
        allocation
    }

    fn take_uniform(&self, page: &Arc<UniformPage>) -> Option<Arc<UniformSlot>> {
        let slot = page.free.lock().unwrap_or_else(|e| e.into_inner()).pop()?;
        Some(Arc::new(UniformSlot {
            page: Arc::clone(page),
            slot,
            offsets: self
                .strides
                .iter()
                .map(|stride| (slot as u64 * stride) as u32)
                .collect(),
        }))
    }

    pub fn collect_empty_pages(&mut self) {
        // Retain one empty page for reuse, and all pages still held by draws.
        let mut empty = false;
        self.pages.retain(|page| {
            if Arc::strong_count(page) > 1 {
                true
            } else if !empty {
                empty = true;
                true
            } else {
                false
            }
        });
        self.uniform_pages.retain(|page| Arc::strong_count(page) > 1);
    }

    /// Send every held write to the device; call once at the end of an upload.
    pub fn flush(&self, queue: &wgpu::Queue) {
        for page in &self.uniform_pages {
            let buffers: Vec<&wgpu::Buffer> = page.buffers.iter().collect();
            flush_writes(queue, &buffers, &page.strides, &page.pending);
        }
        for page in &self.pages {
            if let Some(storage) = &page.storage {
                flush_writes(queue, &[storage], &[], &page.pending);
            }
        }
    }

    pub fn gpu_bytes(&self) -> u64 {
        self.uniform_pages.iter()
            .flat_map(|page| &page.buffers)
            .map(wgpu::Buffer::size)
            .sum::<u64>()
            + self.pages.iter()
                .filter_map(|page| page.storage.as_ref())
                .map(wgpu::Buffer::size)
                .sum::<u64>()
    }

    fn take_range(
        &self,
        page: &Arc<Page>,
        records: u32,
        uniform: &Arc<UniformSlot>,
    ) -> Option<Arc<GpuAllocation>> {
        let mut free = page.free.lock().unwrap_or_else(|e| e.into_inner());
        let range = if records == 0 {
            0..0
        } else {
            let index = free
                .iter()
                .position(|range| range.end - range.start >= records)?;
            let start = free[index].start;
            free[index].start += records;
            if free[index].is_empty() {
                free.remove(index);
            }
            start..start + records
        };
        Some(Arc::new(GpuAllocation {
            page: Arc::clone(page),
            uniform: Arc::clone(uniform),
            range,
            offsets: uniform.offsets.clone(),
        }))
    }

    #[cfg(test)]
    pub fn groups(&self) -> impl Iterator<Item = &wgpu::BindGroup> {
        self.pages
            .iter()
            .filter(|page| page.view_slots > 0)
            .map(|page| page.bind_group.as_ref())
    }

    #[cfg(test)]
    pub fn view_slots(&self) -> impl Iterator<Item = (&wgpu::BindGroup, usize)> {
        self.pages.iter()
            .filter(|page| page.view_slots > 0)
            .map(|page| (page.bind_group.as_ref(), page.view_slots))
    }
}
