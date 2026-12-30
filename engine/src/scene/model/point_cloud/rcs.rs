// Indexed scan (.rcs, "ADOCT" version 3) point reader.
//
// Layout (little-endian):
//   0x10  3 × f64  scan translation T
//   0x28  3 × f64  scan rotation
//   0x40  3 × f64  scan scale
//   0xE0  3 × u8   has RGB, has normals, has intensity
//   0x129 u32      section count, then 24-byte entries at 0x12D:
//                  u64 type, u64 offset, u64 size
// Section 2 is the node directory: u64 node count, then 368-byte records
// (cube min at +0, levels +96, point count +100, block size +104, per-level
// cell counts +108 and point counts +236). Section 1 holds the node blocks
// back to back: the node's octree index (u32 entries), then 16-byte point
// records — a u64 with three 18-bit millimetre offsets from the node cube's
// min corner, the intensity byte, then blue, green, red.
// The octree index is only needed for spatial queries: every record carries
// its own position.
//
// The reader streams (PT1-027). `read_header` reads the header and the node
// directory only, so a scan's point count is known without a point being
// decoded. `for_each_record` then reads one node block at a time and hands
// each record to the caller, which keeps only the points it shows or needs.

use std::io::{Read, Seek, SeekFrom};

const NODE_RECORD: usize = 368;
/// Section entries read from the header (a scan file has two).
const MAX_SECTIONS: usize = 64;

/// One octree node: its cube's minimum corner, its point count and where its
/// block lies in the file.
#[derive(Clone, Copy, Debug)]
pub struct Node {
    pub cube_min: [f64; 3],
    pub points: usize,
    /// Index entries that come before the node's point records.
    entries: usize,
    /// Start of the node's block in the file.
    offset: u64,
}

/// A scan's header and node directory: everything but its points.
#[derive(Debug)]
pub struct Header {
    /// The scan's transform (translation, rotation in degrees, scale).
    pub translation: [f64; 3],
    pub rotation: [f64; 3],
    pub scale: [f64; 3],
    /// The scan's bounds as its header records them (local frame).
    pub bounds: [[f64; 3]; 2],
    pub has_rgb: bool,
    pub has_normals: bool,
    pub has_intensity: bool,
    /// The scan's identifier ("{…}"), as its project and a cloud's hidden
    /// scans name it.
    pub id: String,
    /// The scan's point count (the sum of its nodes').
    pub points: usize,
    pub nodes: Vec<Node>,
}

/// One point of a scan, in the scan's own (untransformed) frame.
pub struct Point {
    pub local: [f64; 3],
    pub color: [u8; 3],
    pub intensity: u8,
    /// Unit normal (scan frame).
    pub normal: [f32; 3],
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at.checked_add(4)?)?.try_into().ok()?))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(at..at.checked_add(8)?)?.try_into().ok()?))
}

fn f64_at(b: &[u8], at: usize) -> Option<f64> {
    u64_at(b, at).map(f64::from_bits).filter(|v| v.is_finite())
}

fn vec3_at(b: &[u8], at: usize) -> Option<[f64; 3]> {
    Some([f64_at(b, at)?, f64_at(b, at + 8)?, f64_at(b, at + 16)?])
}

/// A normal from its cube-map code: six faces of 52 × 52 equal-angle
/// cells. The face gives the main axis and its sign; the cell the other two
/// components, which flip with the face.
fn normal(code: u16) -> [f32; 3] {
    let code = usize::from(code);
    if code >= 6 * 52 * 52 {
        return [0.0, 0.0, 1.0];
    }
    let (face, cell) = (code / 2704, code % 2704);
    let tan = |i: usize| (((i as f64 + 0.5) / 26.0 - 1.0) * std::f64::consts::FRAC_PI_4).tan();
    let axis = face >> 1;
    let (b, c) = match axis {
        0 => (1, 2),
        1 => (0, 2),
        _ => (0, 1),
    };
    let sign = if face % 2 == 0 { 1.0 } else { -1.0 };
    let mut n = [0.0f64; 3];
    n[axis] = sign;
    n[b] = sign * tan(cell % 52);
    n[c] = sign * tan(cell / 52);
    let length = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
    n.map(|v| (v / length) as f32)
}

/// The identifier the header carries after its flags, NUL-terminated.
fn header_id(b: &[u8]) -> String {
    let tail = b.get(0xE3..b.len().min(0xE3 + 64)).unwrap_or_default();
    let text = &tail[..tail.iter().position(|c| *c == 0).unwrap_or(tail.len())];
    match std::str::from_utf8(text) {
        Ok(id) if id.starts_with('{') && id.ends_with('}') => id.to_string(),
        _ => String::new(),
    }
}

fn read_at<R: Read + Seek>(file: &mut R, at: u64, len: usize) -> Option<Vec<u8>> {
    file.seek(SeekFrom::Start(at)).ok()?;
    let mut bytes = vec![0; len];
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Reads a scan's header and node directory from `file`, not its points. A
/// file that is not a scan, or whose directory does not add up to its blocks,
/// reads as `None`.
pub fn read_header<R: Read + Seek>(file: &mut R) -> Option<Header> {
    let len = file.seek(SeekFrom::End(0)).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let prefix_len = len.min(0x12D + 24 * MAX_SECTIONS as u64);
    let b = read_at(file, 0, usize::try_from(prefix_len).ok()?)?;
    if b.get(0..5)? != b"ADOCT" {
        return None;
    }
    let translation = vec3_at(&b, 0x10)?;
    let rotation = vec3_at(&b, 0x28)?;
    let scale = vec3_at(&b, 0x40)?;
    let has_rgb = *b.get(0xE0)? != 0;
    let bounds = [vec3_at(&b, 0xA0)?, vec3_at(&b, 0xB8)?];
    let has_normals = *b.get(0xE1)? != 0;
    let has_intensity = *b.get(0xE2)? != 0;

    let sections = u32_at(&b, 0x129)? as usize;
    let (mut directory, mut data) = (None, None);
    for k in 0..sections.min(MAX_SECTIONS) {
        let at = 0x12D + k * 24;
        let offset = u64_at(&b, at + 8)?;
        match u64_at(&b, at)? {
            1 => data = Some(offset),
            2 => directory = Some(offset),
            _ => {}
        }
    }
    let (directory, mut block) = (directory?, data?);
    let count = u64_at(&read_at(file, directory, 8)?, 0)?;
    let nodes = usize::try_from(count).ok()?;
    // Every node needs its directory record; a count past the file is corrupt.
    let table_len = nodes.checked_mul(NODE_RECORD)?;
    if (table_len as u64).checked_add(directory + 8)? > len {
        return None;
    }
    let table = read_at(file, directory + 8, table_len)?;

    let mut out = Vec::with_capacity(nodes);
    let mut points_total = 0usize;
    for node in 0..nodes {
        let record = node * NODE_RECORD;
        let cube_min = vec3_at(&table, record)?;
        let points = u32_at(&table, record + 100)? as usize;
        let size = u32_at(&table, record + 104)? as usize;
        let mut entries = points;
        for level in 0..32 {
            entries = entries.checked_add(u32_at(&table, record + 108 + level * 4)? as usize)?;
        }
        if entries.checked_mul(4)?.checked_add(points.checked_mul(16)?)? != size {
            return None;
        }
        let end = block.checked_add(size as u64)?;
        if end > len {
            return None;
        }
        out.push(Node { cube_min, points, entries, offset: block });
        points_total = points_total.checked_add(points)?;
        block = end;
    }
    Some(Header {
        translation,
        rotation,
        scale,
        bounds,
        has_rgb,
        has_normals,
        has_intensity,
        id: header_id(&b),
        points: points_total,
        nodes: out,
    })
}

/// Calls `visit(index, cube_min, record)` for every point of the scan, in file
/// order: `index` counts from zero across the scan's nodes, and `record` is the
/// point's 16-byte record. One node's records are held at a time, so the scan
/// is never held whole.
pub fn for_each_record<R: Read + Seek>(
    file: &mut R,
    header: &Header,
    mut visit: impl FnMut(usize, [f64; 3], &[u8]),
) -> Option<()> {
    let mut index = 0usize;
    let mut records = Vec::new();
    for node in &header.nodes {
        let at = node.offset.checked_add((node.entries * 4) as u64)?;
        records.clear();
        records.resize(node.points.checked_mul(16)?, 0);
        file.seek(SeekFrom::Start(at)).ok()?;
        file.read_exact(&mut records).ok()?;
        for record in records.chunks_exact(16) {
            visit(index, node.cube_min, record);
            index += 1;
        }
    }
    Some(())
}

/// The point a 16-byte record holds, given its node's cube minimum. A short
/// record reads its missing bytes as zero; the reader only passes whole records.
pub fn point(cube_min: [f64; 3], record: &[u8]) -> Point {
    let byte = |i: usize| record.get(i).copied().unwrap_or(0);
    let mut bits = [0u8; 8];
    for (k, slot) in bits.iter_mut().enumerate() {
        *slot = byte(k);
    }
    let v = u64::from_le_bytes(bits);
    let q = |shift: u32| ((v >> shift) & 0x3FFFF) as f64 * 1e-3;
    Point {
        local: [cube_min[0] + q(0), cube_min[1] + q(18), cube_min[2] + q(36)],
        color: [byte(11), byte(10), byte(9)],
        intensity: byte(8),
        normal: normal(u16::from_le_bytes([byte(12), byte(13)])),
    }
}

/// A scan file of `nodes` octree nodes with the given point counts, for tests:
/// point `k` of a node sits `k` millimetres along x from the node's cube min,
/// and the nodes' cubes are 100 m apart along x.
#[cfg(test)]
pub(crate) fn synthetic_scan(nodes: &[usize]) -> Vec<u8> {
    fn put(b: &mut Vec<u8>, at: usize, bytes: &[u8]) {
        if b.len() < at + bytes.len() {
            b.resize(at + bytes.len(), 0);
        }
        b[at..at + bytes.len()].copy_from_slice(bytes);
    }
    let data_at = 0x160usize;
    let data_len: usize = nodes.iter().map(|p| p * 20).sum();
    let dir_at = data_at + data_len;
    let mut b = vec![0u8; dir_at];
    put(&mut b, 0, b"ADOCT");
    put(&mut b, 0x40, &[1f64, 1.0, 1.0].map(f64::to_le_bytes).concat());
    put(&mut b, 0xA0, &[0f64; 3].map(f64::to_le_bytes).concat());
    put(&mut b, 0xB8, &[1000f64; 3].map(f64::to_le_bytes).concat());
    b[0xE0] = 1;
    b[0xE2] = 1;
    put(&mut b, 0x129, &2u32.to_le_bytes());
    let dir_len = 8 + nodes.len() * NODE_RECORD;
    put(&mut b, 0x12D, &[1u64, data_at as u64, data_len as u64].map(u64::to_le_bytes).concat());
    put(&mut b, 0x12D + 24, &[2u64, dir_at as u64, dir_len as u64].map(u64::to_le_bytes).concat());
    let mut block = data_at;
    let mut directory = vec![0u8; dir_len];
    directory[0..8].copy_from_slice(&(nodes.len() as u64).to_le_bytes());
    for (n, &points) in nodes.iter().enumerate() {
        let cube = [n as f64 * 100.0, 0.0, 0.0];
        let rec = 8 + n * NODE_RECORD;
        directory[rec..rec + 24].copy_from_slice(&cube.map(f64::to_le_bytes).concat());
        directory[rec + 100..rec + 104].copy_from_slice(&(points as u32).to_le_bytes());
        let size = points * 20;
        directory[rec + 104..rec + 108].copy_from_slice(&(size as u32).to_le_bytes());
        // The node block: its index entries (zero here), then the records.
        let mut node_block = vec![0u8; points * 4];
        for k in 0..points {
            let v = (k as u64 & 0x3FFFF) | ((2 * k as u64 & 0x3FFFF) << 18) | ((3 * k as u64 & 0x3FFFF) << 36);
            let mut record = [0u8; 16];
            record[0..8].copy_from_slice(&v.to_le_bytes());
            record[8] = k as u8;
            record[9] = 30;
            record[10] = 20;
            record[11] = 10;
            node_block.extend_from_slice(&record);
        }
        b[block..block + size].copy_from_slice(&node_block);
        block += size;
    }
    b.extend_from_slice(&directory);
    b
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// PT1-027: the header and directory give a scan's point count with no
    /// point read, and its nodes' records come back in file order.
    #[test]
    fn a_header_gives_the_count_and_the_records_come_in_order() {
        let bytes = synthetic_scan(&[5, 7, 3]);
        let mut file = Cursor::new(bytes);
        let header = read_header(&mut file).expect("a synthetic scan reads");
        assert_eq!(header.points, 15, "the count comes from the directory");
        assert!(header.has_rgb && header.has_intensity && !header.has_normals);
        let mut seen = Vec::new();
        for_each_record(&mut file, &header, |index, cube_min, record| {
            let p = point(cube_min, record);
            seen.push((index, p.local[0]));
        })
        .expect("the records read");
        assert_eq!(seen.len(), 15);
        assert!(seen.iter().enumerate().all(|(k, (index, _))| k == *index));
        // Node 1's third point: its cube at 100 m plus 2 mm.
        assert!((seen[5 + 2].1 - 100.002).abs() < 1e-9, "{}", seen[7].1);
    }

    /// PT1-027: a file whose directory asks for more bytes than it has is not
    /// a scan.
    #[test]
    fn a_directory_past_the_file_is_refused() {
        let mut bytes = synthetic_scan(&[4]);
        bytes.truncate(bytes.len() - 100);
        assert!(read_header(&mut Cursor::new(bytes)).is_none());
    }
}
