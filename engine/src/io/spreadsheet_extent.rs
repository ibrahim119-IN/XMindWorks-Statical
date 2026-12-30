//! Spreadsheet sheet extents, read before calamine opens a workbook (A1-017).
//!
//! calamine builds each XLS sheet's cell box from its DIMENSIONS record and each ODS
//! table's box from its last non-empty cell while the workbook opens, so a stray cell
//! far from the data costs the whole box. This module reads only the extents.

use std::fs::File;
use std::io::{self, BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::Path;

use quick_xml::events::{BytesStart, Event};
use quick_xml::name::QName;
use quick_xml::reader::Reader;

/// The used box of one worksheet, as calamine allocates it: from its first to its last
/// used row and column. Trailing empty rows and columns are not part of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SheetExtent {
    pub(crate) name: String,
    pub(crate) rows: u64,
    pub(crate) columns: u64,
}

/// What the pre-scan learned about a file.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum SheetScan {
    /// Every worksheet with its box. A workbook without worksheets gives an empty list.
    Sheets(Vec<SheetExtent>),
    /// A sheet whose records would make calamine slice past the end of the file or
    /// reserve a wrapped count. The file is refused rather than read.
    Damaged { sheet: String, reason: &'static str },
    /// Not a spreadsheet this scan reads, or one it cannot understand. calamine opens
    /// such a file as it always has.
    Unknown,
}

/// The extents of the spreadsheet at `path`. Only the directory, the sector chains and
/// the sheet records (XLS) or the table rows (ODS) are read, never the cell values.
pub(crate) fn scan_sheet_extents(path: &Path) -> SheetScan {
    let Ok(mut file) = File::open(path) else {
        return SheetScan::Unknown;
    };
    let mut signature = [0u8; 8];
    if file.read_exact(&mut signature).is_err() || file.seek(SeekFrom::Start(0)).is_err() {
        return SheetScan::Unknown;
    }
    if signature == CFB_SIGNATURE {
        read_xls(file).unwrap_or(SheetScan::Unknown)
    } else if signature[..4] == b"PK\x03\x04"[..] {
        match read_ods(file) {
            Ok(Some(sheets)) => SheetScan::Sheets(sheets),
            _ => SheetScan::Unknown,
        }
    } else {
        SheetScan::Unknown
    }
}

const CFB_SIGNATURE: [u8; 8] = [0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];
const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
/// Sector ids from here up are markers (DIFSECT, FATSECT, FREESECT), never sectors.
const SECTOR_LIMIT: u32 = 0xFFFF_FFFA;
const DIFSECT: u32 = 0xFFFF_FFFC;
/// Streams under this many bytes live in the mini stream, as calamine reads them.
const MINI_STREAM_CUTOFF: u64 = 4096;
const MINI_SECTOR: u64 = 64;
/// The largest BIFF8 record body. A longer record is not read.
const MAX_RECORD: usize = 8224;
/// The most worksheets a workbook may list. A longer list is not read.
const MAX_SHEETS: usize = 1024;
/// The bytes of content.xml the scan reads. A longer one is not scanned.
const MAX_CONTENT_BYTES: u64 = 1 << 30;
const ODS_MIMETYPE: &[u8] = b"application/vnd.oasis.opendocument.spreadsheet";

fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "not a readable spreadsheet")
}

fn le16(data: &[u8], at: usize) -> io::Result<u16> {
    let bytes = data.get(at..at + 2).ok_or_else(bad)?;
    Ok(u16::from_le_bytes([bytes[0], bytes[1]]))
}

fn le32(data: &[u8], at: usize) -> io::Result<u32> {
    let bytes = data.get(at..at + 4).ok_or_else(bad)?;
    Ok(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
}

/// Reads as much of `buf` as the file has from `offset`, and returns the count read.
fn read_at(file: &mut File, offset: u64, buf: &mut [u8]) -> io::Result<usize> {
    file.seek(SeekFrom::Start(offset))?;
    let mut filled = 0;
    while filled < buf.len() {
        let read = file.read(&mut buf[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    Ok(filled)
}

/// The entries of a compound file's FAT, following each chain with a bound.
/// `needed` is the number of sectors a stream takes, or `None` to follow it to its end.
fn follow(fat: &[u32], start: u32, needed: Option<usize>) -> io::Result<Vec<u32>> {
    let mut ids = Vec::new();
    let mut next = start;
    loop {
        if needed.is_some_and(|count| ids.len() >= count) || next == ENDOFCHAIN {
            break;
        }
        if next >= SECTOR_LIMIT || next as usize >= fat.len() || ids.len() > fat.len() {
            return Err(bad());
        }
        ids.push(next);
        next = fat[next as usize];
    }
    if needed.is_some_and(|count| ids.len() < count) {
        return Err(bad());
    }
    Ok(ids)
}

/// Reads sector `id` of a file whose `limit` full sectors follow the header.
fn read_sector(file: &mut File, sector_size: u64, limit: u64, id: u32) -> io::Result<Vec<u8>> {
    if id >= SECTOR_LIMIT || u64::from(id) >= limit {
        return Err(bad());
    }
    let offset = u64::from(id)
        .checked_add(1)
        .and_then(|next| next.checked_mul(sector_size))
        .ok_or_else(bad)?;
    let mut sector = vec![0u8; sector_size as usize];
    if read_at(file, offset, &mut sector)? < sector.len() {
        return Err(bad());
    }
    Ok(sector)
}

/// A compound file's sector table, read far enough to follow any chain.
struct Compound {
    file: File,
    sector_size: u64,
    /// The next sector of each sector, indexed by sector id.
    fat: Vec<u32>,
    /// The sector ids the file holds in full.
    limit: u64,
}

/// One directory entry: a stream or storage with its first sector and size.
struct DirEntry {
    name: String,
    start: u32,
    size: u64,
}

impl Compound {
    fn open(mut file: File, len: u64, sector_size: u64, header: &[u8]) -> io::Result<Self> {
        let limit = len / sector_size;
        let mut difat = Vec::new();
        for at in (76..512).step_by(4) {
            difat.push(le32(header, at)?);
        }
        let mut next = le32(header, 68)?;
        let mut rounds = 0u64;
        while next < SECTOR_LIMIT {
            rounds += 1;
            if rounds > limit {
                return Err(bad());
            }
            let sector = read_sector(&mut file, sector_size, limit, next)?;
            let mut entries = Vec::with_capacity(sector.len() / 4);
            for at in (0..sector.len()).step_by(4) {
                entries.push(le32(&sector, at)?);
            }
            next = entries.pop().ok_or_else(bad)?;
            difat.extend(entries);
        }
        let fat_ids: Vec<u32> = difat.into_iter().filter(|&id| id < DIFSECT).collect();
        if fat_ids.len() as u64 > limit {
            return Err(bad());
        }
        let mut fat = Vec::new();
        for id in fat_ids {
            let sector = read_sector(&mut file, sector_size, limit, id)?;
            for at in (0..sector.len()).step_by(4) {
                fat.push(le32(&sector, at)?);
            }
        }
        Ok(Self {
            file,
            sector_size,
            fat,
            limit,
        })
    }

    fn sector(&mut self, id: u32) -> io::Result<Vec<u8>> {
        read_sector(&mut self.file, self.sector_size, self.limit, id)
    }

    fn directory(&mut self, start: u32) -> io::Result<Vec<DirEntry>> {
        let ids = follow(&self.fat, start, None)?;
        let mut entries = Vec::new();
        for id in ids {
            let sector = self.sector(id)?;
            for entry in sector.chunks_exact(128) {
                let units: Vec<u16> = entry[..64]
                    .chunks_exact(2)
                    .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                    .take_while(|&unit| unit != 0)
                    .collect();
                let size = if self.sector_size == 512 {
                    u64::from(le32(entry, 120)?)
                } else {
                    let bytes = entry.get(120..128).ok_or_else(bad)?;
                    u64::from_le_bytes(bytes.try_into().map_err(|_| bad())?)
                };
                entries.push(DirEntry {
                    name: String::from_utf16_lossy(&units),
                    start: le32(entry, 116)?,
                    size,
                });
            }
        }
        Ok(entries)
    }
}

/// A stream read in place. Its units (sectors, or mini sectors inside the mini stream
/// container) are read one at a time, so memory stays at one sector.
struct StreamReader {
    file: File,
    sector_size: u64,
    units: Vec<u32>,
    /// The mini stream's sector ids, when the stream is a mini stream.
    container: Option<Vec<u32>>,
    unit_size: u64,
    len: u64,
    pos: u64,
    cache: Vec<u8>,
    cached: Option<usize>,
}

impl StreamReader {
    fn unit_offset(&self, index: usize) -> io::Result<u64> {
        let id = *self.units.get(index).ok_or_else(bad)?;
        match &self.container {
            None => u64::from(id)
                .checked_add(1)
                .and_then(|next| next.checked_mul(self.sector_size))
                .ok_or_else(bad),
            Some(container) => {
                let at = u64::from(id).checked_mul(MINI_SECTOR).ok_or_else(bad)?;
                let index = usize::try_from(at / self.sector_size).map_err(|_| bad())?;
                let sector = *container.get(index).ok_or_else(bad)?;
                u64::from(sector)
                    .checked_add(1)
                    .and_then(|next| next.checked_mul(self.sector_size))
                    .and_then(|base| base.checked_add(at % self.sector_size))
                    .ok_or_else(bad)
            }
        }
    }

    fn skip(&mut self, count: usize) -> io::Result<()> {
        self.seek(SeekFrom::Current(i64::try_from(count).map_err(|_| bad())?))?;
        Ok(())
    }
}

impl Read for StreamReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || out.is_empty() {
            return Ok(0);
        }
        let index = usize::try_from(self.pos / self.unit_size).map_err(|_| bad())?;
        if self.cached != Some(index) {
            let offset = self.unit_offset(index)?;
            self.cache.clear();
            self.cache.resize(self.unit_size as usize, 0);
            let filled = read_at(&mut self.file, offset, &mut self.cache)?;
            self.cache.truncate(filled);
            self.cached = Some(index);
        }
        let within = (self.pos % self.unit_size) as usize;
        let available = self.cache.len().saturating_sub(within);
        let remaining = usize::try_from(self.len - self.pos).unwrap_or(usize::MAX);
        let count = available.min(out.len()).min(remaining);
        if count == 0 {
            return Err(bad());
        }
        out[..count].copy_from_slice(&self.cache[within..within + count]);
        self.pos = self.pos.checked_add(count as u64).ok_or_else(bad)?;
        Ok(count)
    }
}

impl Seek for StreamReader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let next = match to {
            SeekFrom::Start(offset) => Some(offset),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
        }
        .ok_or_else(bad)?;
        self.pos = next;
        Ok(next)
    }
}

/// The units a stream of `len` bytes takes, given the unit size.
fn units_for(len: u64, unit: u64) -> usize {
    usize::try_from(len.div_ceil(unit)).unwrap_or(usize::MAX)
}

fn read_xls(mut file: File) -> io::Result<SheetScan> {
    let len = file.metadata()?.len();
    let mut header = [0u8; 512];
    if read_at(&mut file, 0, &mut header)? < header.len() {
        return Ok(SheetScan::Unknown);
    }
    let sector_size = match le16(&header, 30)? {
        9 => 512u64,
        12 => 4096u64,
        _ => return Ok(SheetScan::Unknown),
    };
    if le16(&header, 32)? != 6 {
        return Ok(SheetScan::Unknown);
    }
    let mut compound = Compound::open(file, len, sector_size, &header)?;
    let entries = compound.directory(le32(&header, 48)?)?;
    let Some(root) = entries.first() else {
        return Ok(SheetScan::Unknown);
    };
    let stream = ["Workbook", "Book", "WORKBOOK", "BOOK"]
        .iter()
        .find_map(|name| entries.iter().find(|entry| entry.name == *name));
    let Some(stream) = stream else {
        return Ok(SheetScan::Unknown);
    };
    let (units, container) = if stream.size < MINI_STREAM_CUTOFF {
        let containers = compound.fat.as_slice();
        let container_ids = follow(
            containers,
            root.start,
            Some(units_for(root.size, sector_size)),
        )?;
        let mini_fat_ids = follow(
            containers,
            le32(&header, 60)?,
            Some(usize::try_from(le32(&header, 64)?).map_err(|_| bad())?),
        )?;
        let mut mini_fat = Vec::new();
        for id in mini_fat_ids {
            let sector = compound.sector(id)?;
            for at in (0..sector.len()).step_by(4) {
                mini_fat.push(le32(&sector, at)?);
            }
        }
        let units = follow(
            &mini_fat,
            stream.start,
            Some(units_for(stream.size, MINI_SECTOR)),
        )?;
        (units, Some(container_ids))
    } else {
        let units = follow(
            &compound.fat,
            stream.start,
            Some(units_for(stream.size, sector_size)),
        )?;
        (units, None)
    };
    let unit_size = if container.is_some() {
        MINI_SECTOR
    } else {
        sector_size
    };
    let reader = StreamReader {
        file: compound.file,
        sector_size,
        units,
        container,
        unit_size,
        len: stream.size,
        pos: 0,
        cache: Vec::new(),
        cached: None,
    };
    biff_extents(reader)
}

/// The worksheets of a BIFF workbook stream and each one's DIMENSIONS box.
fn biff_extents(mut stream: StreamReader) -> io::Result<SheetScan> {
    let mut version = None;
    let mut sheets: Vec<(String, u64)> = Vec::new();
    let mut first = true;
    while let Some((kind, size)) = next_record(&mut stream)? {
        if first && kind != 0x0809 {
            return Ok(SheetScan::Unknown);
        }
        first = false;
        match kind {
            // BOF: the first one tells the BIFF version.
            0x0809 => {
                let data = record_body(&mut stream, size)?;
                version.get_or_insert(le16(&data, 0)?);
            }
            // FILEPASS: an encrypted workbook is calamine's to refuse.
            0x002F => return Ok(SheetScan::Unknown),
            // BOUNDSHEET8 (or BIFF5): one worksheet's name and stream offset.
            0x0085 => {
                let Some(version) = version else {
                    return Ok(SheetScan::Unknown);
                };
                if version != 0x0600 && version != 0x0500 {
                    return Ok(SheetScan::Unknown);
                }
                let data = record_body(&mut stream, size)?;
                if sheets.len() >= MAX_SHEETS {
                    return Ok(SheetScan::Unknown);
                }
                sheets.push(boundsheet(&data, version)?);
            }
            0x000A => break,
            _ => stream.skip(size)?,
        }
    }
    let mut extents = Vec::with_capacity(sheets.len());
    for (name, offset) in sheets {
        if offset > stream.len {
            return Ok(SheetScan::Damaged {
                sheet: name,
                reason: "starts past the end of the file",
            });
        }
        stream.seek(SeekFrom::Start(offset))?;
        match sheet_box(&mut stream)? {
            Ok((rows, columns)) => extents.push(SheetExtent {
                name,
                rows,
                columns,
            }),
            Err(reason) => {
                return Ok(SheetScan::Damaged {
                    sheet: name,
                    reason,
                })
            }
        }
    }
    Ok(SheetScan::Sheets(extents))
}

/// The next record's type and body size, or `None` at the end of the stream.
fn next_record(stream: &mut StreamReader) -> io::Result<Option<(u16, usize)>> {
    let mut header = [0u8; 4];
    let mut filled = 0;
    while filled < header.len() {
        let read = stream.read(&mut header[filled..])?;
        if read == 0 {
            break;
        }
        filled += read;
    }
    match filled {
        0 => Ok(None),
        4 => Ok(Some((
            u16::from_le_bytes([header[0], header[1]]),
            usize::from(u16::from_le_bytes([header[2], header[3]])),
        ))),
        _ => Err(bad()),
    }
}

fn record_body(stream: &mut StreamReader, size: usize) -> io::Result<Vec<u8>> {
    if size > MAX_RECORD {
        return Err(bad());
    }
    let mut data = vec![0u8; size];
    stream.read_exact(&mut data)?;
    Ok(data)
}

/// The name and stream offset of a BOUNDSHEET record.
fn boundsheet(data: &[u8], version: u16) -> io::Result<(String, u64)> {
    let offset = u64::from(le32(data, 0)?);
    let chars = usize::from(*data.get(6).ok_or_else(bad)?);
    if version == 0x0600 {
        let flags = *data.get(7).ok_or_else(bad)?;
        // Rich text and extended strings are not sheet names this scan reads.
        if flags & 0x0C != 0 {
            return Err(bad());
        }
        let wide = flags & 1 == 1;
        let bytes = if wide { chars * 2 } else { chars };
        let raw = data.get(8..8 + bytes).ok_or_else(bad)?;
        let name = if wide {
            let units: Vec<u16> = raw
                .chunks_exact(2)
                .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
                .collect();
            String::from_utf16_lossy(&units)
        } else {
            raw.iter().map(|&byte| char::from(byte)).collect()
        };
        Ok((name, offset))
    } else {
        let raw = data.get(7..7 + chars).ok_or_else(bad)?;
        Ok((raw.iter().map(|&byte| char::from(byte)).collect(), offset))
    }
}

/// The DIMENSIONS box of one worksheet, read the way calamine reads it. `Err` means
/// calamine would mishandle the sheet: the record reserves a wrapped count.
fn sheet_box(stream: &mut StreamReader) -> io::Result<Result<(u64, u64), &'static str>> {
    let mut best = (0u64, 0u64);
    while let Some((kind, size)) = next_record(stream)? {
        match kind {
            0x000A => break,
            0x0200 => {
                let data = record_body(stream, size)?;
                let (rows, columns) = match dimensions_box(&data)? {
                    Ok(extent) => extent,
                    Err(reason) => return Ok(Err(reason)),
                };
                if rows.saturating_mul(columns) > best.0.saturating_mul(best.1) {
                    best = (rows, columns);
                }
            }
            _ => stream.skip(size)?,
        }
    }
    Ok(Ok(best))
}

/// The box a DIMENSIONS record gives, as calamine reads BIFF5 (10 bytes) and BIFF8 (14).
fn dimensions_box(data: &[u8]) -> io::Result<Result<(u64, u64), &'static str>> {
    let (first_row_raw, last_row_raw, mut first_col, last_col_raw) = match data.len() {
        10 => (
            u32::from(le16(data, 0)?),
            u32::from(le16(data, 2)?),
            u32::from(le16(data, 4)?),
            u32::from(le16(data, 6)?),
        ),
        14 => (
            le32(data, 0)?,
            le32(data, 4)?,
            u32::from(le16(data, 8)?),
            u32::from(le16(data, 10)?),
        ),
        _ => return Err(bad()),
    };
    if 0xFF < first_col || last_col_raw < first_col {
        first_col = 0;
    }
    let (first_row, last_row, last_col) = if last_row_raw >= 1 && last_col_raw >= 1 {
        (first_row_raw, last_row_raw - 1, last_col_raw - 1)
    } else {
        (first_row_raw, first_row_raw, first_col)
    };
    if last_row < first_row || last_col < first_col {
        return Ok(Err("records a used range that ends before it starts"));
    }
    Ok(Ok((
        u64::from(last_row - first_row) + 1,
        u64::from(last_col - first_col) + 1,
    )))
}

/// The worksheet boxes of an ODS workbook, or `None` when the file is not one.
fn read_ods(file: File) -> io::Result<Option<Vec<SheetExtent>>> {
    let mut archive = zip::ZipArchive::new(file).map_err(|_| bad())?;
    {
        let mimetype = match archive.by_name("mimetype") {
            Ok(entry) => entry,
            Err(_) => return Ok(None),
        };
        let mut buf = Vec::new();
        mimetype.take(64).read_to_end(&mut buf)?;
        if buf != ODS_MIMETYPE {
            return Ok(None);
        }
    }
    let content = archive.by_name("content.xml").map_err(|_| bad())?;
    let capped = Capped {
        inner: content,
        read: 0,
        limit: MAX_CONTENT_BYTES,
    };
    let mut reader = Reader::from_reader(BufReader::new(capped));
    {
        let config = reader.config_mut();
        config.check_end_names = false;
        config.trim_text(false);
        config.expand_empty_elements = true;
    }
    let mut bufs = OdsBuffers::default();
    let mut outer = Vec::new();
    let mut sheets = Vec::new();
    loop {
        match reader.read_event_into(&mut outer).map_err(|_| bad())? {
            Event::Start(start) if start.name() == QName(b"table:table") => {
                if let Some(name) = sheet_name(&start)? {
                    let (rows, columns) = read_table(&mut reader, &mut bufs)?;
                    sheets.push(SheetExtent {
                        name,
                        rows,
                        columns,
                    });
                }
            }
            Event::Eof => break,
            _ => {}
        }
        outer.clear();
    }
    Ok(Some(sheets))
}

/// Stops a content.xml read past `limit` bytes with an error, so a huge one is not scanned.
struct Capped<R> {
    inner: R,
    read: u64,
    limit: u64,
}

impl<R: Read> Read for Capped<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.inner.read(buf)?;
        self.read = self.read.saturating_add(count as u64);
        if self.read > self.limit {
            return Err(io::Error::other(
                "content.xml is larger than the scan reads",
            ));
        }
        Ok(count)
    }
}

/// Each read loop has its own buffer: an event borrows its buffer until the arm ends.
#[derive(Default)]
struct OdsBuffers {
    row: Vec<u8>,
    cell: Vec<u8>,
    skip: Vec<u8>,
}

/// The non-empty cells of one table: the first and last rows and columns they use.
#[derive(Default)]
struct OdsBox {
    first_row: Option<u64>,
    last_row: u64,
    first_col: Option<u64>,
    last_col: u64,
}

impl OdsBox {
    fn note_row(&mut self, first: u64, last: u64) {
        self.first_row = Some(self.first_row.map_or(first, |known| known.min(first)));
        self.last_row = self.last_row.max(last);
    }

    fn note_columns(&mut self, first: u64, last: u64) {
        self.first_col = Some(self.first_col.map_or(first, |known| known.min(first)));
        self.last_col = self.last_col.max(last);
    }

    /// The box's rows and columns; a table without a non-empty cell has none.
    fn extent(&self) -> (u64, u64) {
        match (self.first_row, self.first_col) {
            (Some(first_row), Some(first_col)) => (
                (self.last_row - first_row).saturating_add(1),
                (self.last_col - first_col).saturating_add(1),
            ),
            _ => (0, 0),
        }
    }
}

/// The name of a table, when it has one.
fn sheet_name(start: &BytesStart<'_>) -> io::Result<Option<String>> {
    for attr in start.attributes() {
        let attr = attr.map_err(|_| bad())?;
        if attr.key == QName(b"table:name") {
            let raw = String::from_utf8_lossy(&attr.value).into_owned();
            let name = quick_xml::escape::unescape(&raw)
                .map_or_else(|_| raw.clone(), |text| text.into_owned());
            return Ok(Some(name));
        }
    }
    Ok(None)
}

/// The value of `table:number-rows-repeated` or `table:number-columns-repeated`, which
/// calamine reads as at least one.
fn repeat_count(start: &BytesStart<'_>, key: &[u8]) -> io::Result<u64> {
    for attr in start.attributes() {
        let attr = attr.map_err(|_| bad())?;
        if attr.key == QName(key) {
            return std::str::from_utf8(&attr.value)
                .ok()
                .and_then(|text| text.parse::<u64>().ok())
                .filter(|&count| count >= 1)
                .ok_or_else(bad);
        }
    }
    Ok(1)
}

/// A cell's repeat count and whether calamine reads it as non-empty: it has a value,
/// a string type, or a formula.
fn cell_attributes(start: &BytesStart<'_>) -> io::Result<(u64, bool)> {
    let mut repeats = 1u64;
    let mut nonempty = false;
    for attr in start.attributes() {
        let attr = attr.map_err(|_| bad())?;
        let key = attr.key;
        if key == QName(b"table:number-columns-repeated") {
            repeats = repeat_count(start, b"table:number-columns-repeated")?;
        } else if [
            &b"office:value"[..],
            &b"office:string-value"[..],
            &b"office:date-value"[..],
            &b"office:time-value"[..],
            &b"office:boolean-value"[..],
        ]
        .into_iter()
        .any(|name| key == QName(name))
        {
            nonempty = true;
        } else if key == QName(b"office:value-type") && attr.value.as_ref() == &b"string"[..] {
            nonempty = true;
        } else if key == QName(b"table:formula") && !attr.value.is_empty() {
            nonempty = true;
        }
    }
    Ok((repeats, nonempty))
}

/// Reads one table up to its end and returns its box.
fn read_table<R: BufRead>(reader: &mut Reader<R>, bufs: &mut OdsBuffers) -> io::Result<(u64, u64)> {
    let mut table = OdsBox::default();
    let mut next_row = 0u64;
    loop {
        match reader.read_event_into(&mut bufs.row).map_err(|_| bad())? {
            Event::Start(start) if start.name() == QName(b"table:table-row") => {
                let repeats = repeat_count(&start, b"table:number-rows-repeated")?;
                let first = next_row;
                let last = first.checked_add(repeats - 1).ok_or_else(bad)?;
                next_row = first.checked_add(repeats).ok_or_else(bad)?;
                if read_cells(reader, &mut bufs.cell, &mut bufs.skip, &mut table)? {
                    table.note_row(first, last);
                }
            }
            Event::End(end) if end.name() == QName(b"table:table") => break,
            Event::Eof => return Err(bad()),
            _ => {}
        }
        bufs.row.clear();
    }
    Ok(table.extent())
}

/// Reads one row's cells up to the row's end. Records each non-empty cell's columns in
/// `table` and returns whether any cell of the row is non-empty.
fn read_cells<R: BufRead>(
    reader: &mut Reader<R>,
    cell_buf: &mut Vec<u8>,
    skip_buf: &mut Vec<u8>,
    table: &mut OdsBox,
) -> io::Result<bool> {
    let mut column = 0u64;
    let mut row_has_value = false;
    loop {
        match reader.read_event_into(cell_buf).map_err(|_| bad())? {
            Event::Start(start)
                if start.name() == QName(b"table:table-cell")
                    || start.name() == QName(b"table:covered-table-cell") =>
            {
                let (repeats, nonempty) = cell_attributes(&start)?;
                if nonempty {
                    row_has_value = true;
                    let last = column.checked_add(repeats - 1).ok_or_else(bad)?;
                    table.note_columns(column, last);
                }
                column = column.checked_add(repeats).ok_or_else(bad)?;
                skip_element(reader, skip_buf)?;
            }
            Event::End(end) if end.name() == QName(b"table:table-row") => {
                return Ok(row_has_value);
            }
            Event::Eof => return Err(bad()),
            Event::Start(_) => return Err(bad()),
            _ => {}
        }
        cell_buf.clear();
    }
}

/// Skips the rest of the element whose start tag was just read, through its end tag.
fn skip_element<R: BufRead>(reader: &mut Reader<R>, buf: &mut Vec<u8>) -> io::Result<()> {
    let mut depth = 1usize;
    loop {
        match reader.read_event_into(buf).map_err(|_| bad())? {
            Event::Start(_) => depth = depth.checked_add(1).ok_or_else(bad)?,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return Ok(());
                }
            }
            Event::Eof => return Err(bad()),
            _ => {}
        }
        buf.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::test_fixtures::{
        biff8_workbook, cfb_file, ods_content, ods_file, SheetSpec, TALL_ODS_TABLE,
        TRAILING_EMPTY_ODS_TABLE,
    };
    use super::*;
    use crate::test_temp::TempPath;

    fn far_sheet(name: &str) -> SheetSpec<'_> {
        SheetSpec {
            name,
            dimensions: Some((0, 65536, 0, 256)),
            numbers: &[(0, 0, 1.0), (65535, 255, 2.0)],
        }
    }

    fn extent(name: &str, rows: u64, columns: u64) -> SheetExtent {
        SheetExtent {
            name: name.to_string(),
            rows,
            columns,
        }
    }

    fn scan(bytes: &[u8]) -> SheetScan {
        let path = TempPath::new("scan.bin");
        std::fs::write(path.path(), bytes).unwrap();
        scan_sheet_extents(path.path())
    }

    #[test]
    fn a_far_cell_xls_reports_its_dimensions_box_in_both_stream_layouts() {
        // pad 0 keeps the workbook in the mini stream; pad 5000 makes it a regular stream.
        for pad in [0, 5000] {
            let bytes = cfb_file("Workbook", &biff8_workbook(&[far_sheet("Sheet1")], pad));
            assert_eq!(
                scan(&bytes),
                SheetScan::Sheets(vec![extent("Sheet1", 65536, 256)]),
                "pad {pad}"
            );
        }
    }

    #[test]
    fn an_xls_reports_each_sheet_and_its_box() {
        let data = SheetSpec {
            name: "Data",
            dimensions: Some((0, 3, 0, 3)),
            numbers: &[(0, 0, 1.0), (2, 2, 3.0)],
        };
        let notes = SheetSpec {
            name: "Notes",
            dimensions: Some((0, 1, 0, 1)),
            numbers: &[(0, 0, 4.0)],
        };
        let bytes = cfb_file("Workbook", &biff8_workbook(&[data, notes], 0));
        assert_eq!(
            scan(&bytes),
            SheetScan::Sheets(vec![extent("Data", 3, 3), extent("Notes", 1, 1)])
        );
    }

    #[test]
    fn an_ods_reports_the_box_from_its_first_to_its_last_non_empty_cell() {
        let bytes = ods_file(&ods_content(TALL_ODS_TABLE));
        assert_eq!(
            scan(&bytes),
            SheetScan::Sheets(vec![extent("Sheet1", 1000, 10000)])
        );
    }

    #[test]
    fn trailing_repeated_empty_rows_and_columns_do_not_count() {
        let bytes = ods_file(&ods_content(TRAILING_EMPTY_ODS_TABLE));
        assert_eq!(
            scan(&bytes),
            SheetScan::Sheets(vec![extent("Sheet1", 2, 2)])
        );
    }

    #[test]
    fn a_repeated_row_counts_every_repeat_and_an_empty_string_counts_as_a_value() {
        let table = r#"<table:table table:name="Sheet1"><table:table-row table:number-rows-repeated="3"><table:table-cell office:value-type="float" office:value="1"/></table:table-row><table:table-row><table:table-cell table:number-columns-repeated="5"/><table:table-cell office:value-type="string"/></table:table-row></table:table>"#;
        assert_eq!(
            scan(&ods_file(&ods_content(table))),
            SheetScan::Sheets(vec![extent("Sheet1", 4, 6)])
        );
    }

    #[test]
    fn a_formula_only_cell_counts_as_a_non_empty_cell() {
        let table = r#"<table:table table:name="Sheet1"><table:table-row><table:table-cell table:formula="of:=1+1"/></table:table-row></table:table>"#;
        assert_eq!(
            scan(&ods_file(&ods_content(table))),
            SheetScan::Sheets(vec![extent("Sheet1", 1, 1)])
        );
    }

    #[test]
    fn inverted_dimensions_are_reported_as_damaged() {
        let sheet = SheetSpec {
            name: "Sheet1",
            dimensions: Some((10, 5, 0, 2)),
            numbers: &[],
        };
        let bytes = cfb_file("Workbook", &biff8_workbook(&[sheet], 0));
        assert_eq!(
            scan(&bytes),
            SheetScan::Damaged {
                sheet: "Sheet1".to_string(),
                reason: "records a used range that ends before it starts",
            }
        );
    }

    #[test]
    fn a_sheet_that_starts_past_the_end_of_the_file_is_reported_as_damaged() {
        let mut stream = biff8_workbook(&[far_sheet("Sheet1")], 0);
        // The first BOUNDSHEET's stream offset sits after the 20-byte BOF record and its own header.
        stream[24..28].copy_from_slice(&1_000_000u32.to_le_bytes());
        assert_eq!(
            scan(&cfb_file("Workbook", &stream)),
            SheetScan::Damaged {
                sheet: "Sheet1".to_string(),
                reason: "starts past the end of the file",
            }
        );
    }

    #[test]
    fn files_that_are_not_spreadsheets_are_unknown() {
        assert_eq!(scan(b""), SheetScan::Unknown);
        assert_eq!(scan(b"just some text"), SheetScan::Unknown);
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        zip.start_file("xl/workbook.xml", zip::write::SimpleFileOptions::default())
            .unwrap();
        std::io::Write::write_all(&mut zip, b"<workbook/>").unwrap();
        assert_eq!(
            scan(&zip.finish().unwrap().into_inner()),
            SheetScan::Unknown
        );
    }

    /// Every truncation and every single-byte damage of each fixture is scanned without a
    /// panic: the result is an extent list, a damaged sheet, or unknown.
    #[test]
    fn truncated_and_damaged_spreadsheets_are_scanned_without_panicking() {
        let fixtures = [
            cfb_file("Workbook", &biff8_workbook(&[far_sheet("Sheet1")], 5000)),
            cfb_file("Workbook", &biff8_workbook(&[far_sheet("Sheet1")], 0)),
            ods_file(&ods_content(TALL_ODS_TABLE)),
            ods_file(&ods_content(TRAILING_EMPTY_ODS_TABLE)),
        ];
        let path = TempPath::new("fuzz.bin");
        for bytes in &fixtures {
            // About a hundred cuts and a hundred damaged offsets per fixture keep the loop small.
            let step = bytes.len() / 100 + 1;
            for cut in (0..bytes.len()).step_by(step) {
                std::fs::write(path.path(), &bytes[..cut]).unwrap();
                let _ = scan_sheet_extents(path.path());
            }
            for at in (0..bytes.len()).step_by(step) {
                for value in [0x00u8, 0xFF] {
                    let mut damaged = bytes.clone();
                    damaged[at] = value;
                    std::fs::write(path.path(), &damaged).unwrap();
                    let _ = scan_sheet_extents(path.path());
                }
            }
        }
    }
}

/// Writers for the XLS and ODS fixtures the tests open, so each test builds its own file.
#[cfg(test)]
pub(crate) mod test_fixtures {
    use std::io::{Cursor, Write};

    /// The table of a tall ODS sheet: A1 and column J of row 1000, a 1000 by 10000 box.
    pub(crate) const TALL_ODS_TABLE: &str = r#"<table:table table:name="Sheet1"><table:table-row><table:table-cell office:value-type="float" office:value="1"/></table:table-row><table:table-row table:number-rows-repeated="998"><table:table-cell/></table:table-row><table:table-row><table:table-cell table:number-columns-repeated="9999"/><table:table-cell office:value-type="float" office:value="2"/></table:table-row></table:table>"#;

    /// A two by two sheet followed by a million repeated empty rows and empty columns, as
    /// LibreOffice writes them.
    pub(crate) const TRAILING_EMPTY_ODS_TABLE: &str = r#"<table:table table:name="Sheet1"><table:table-row><table:table-cell office:value-type="string"><text:p>Name</text:p></table:table-cell><table:table-cell office:value-type="float" office:value="3.5"/><table:table-cell table:number-columns-repeated="16000"/></table:table-row><table:table-row><table:table-cell office:value-type="float" office:value="2"/></table:table-row><table:table-row table:number-rows-repeated="1048000"><table:table-cell table:number-columns-repeated="16384"/></table:table-row></table:table>"#;

    const ENDOFCHAIN: u32 = 0xFFFF_FFFE;
    const FATSECT: u32 = 0xFFFF_FFFD;
    const FREESECT: u32 = 0xFFFF_FFFF;

    /// One worksheet of a BIFF8 fixture: its DIMENSIONS record `(rwMic, rwMac, colMic,
    /// colMac)` (rwMac and colMac exclusive, as Excel writes them) and its NUMBER cells.
    pub(crate) struct SheetSpec<'a> {
        pub name: &'a str,
        pub dimensions: Option<(u32, u32, u16, u16)>,
        pub numbers: &'a [(u16, u16, f64)],
    }

    fn biff_record(out: &mut Vec<u8>, kind: u16, data: &[u8]) {
        out.extend_from_slice(&kind.to_le_bytes());
        out.extend_from_slice(&(data.len() as u16).to_le_bytes());
        out.extend_from_slice(data);
    }

    fn bof(kind: u16) -> [u8; 16] {
        let mut data = [0u8; 16];
        data[0..2].copy_from_slice(&0x0600u16.to_le_bytes());
        data[2..4].copy_from_slice(&kind.to_le_bytes());
        data
    }

    fn sheet_stream(sheet: &SheetSpec<'_>, pad: usize) -> Vec<u8> {
        let mut out = Vec::new();
        biff_record(&mut out, 0x0809, &bof(0x0010));
        let mut left = pad;
        while left > 0 {
            let chunk = left.min(8000);
            biff_record(&mut out, 0x0FFF, &vec![0u8; chunk]);
            left -= chunk;
        }
        if let Some((rw_mic, rw_mac, col_mic, col_mac)) = sheet.dimensions {
            let mut data = Vec::new();
            data.extend_from_slice(&rw_mic.to_le_bytes());
            data.extend_from_slice(&rw_mac.to_le_bytes());
            data.extend_from_slice(&col_mic.to_le_bytes());
            data.extend_from_slice(&col_mac.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            biff_record(&mut out, 0x0200, &data);
        }
        for &(row, col, value) in sheet.numbers {
            let mut data = Vec::new();
            data.extend_from_slice(&row.to_le_bytes());
            data.extend_from_slice(&col.to_le_bytes());
            data.extend_from_slice(&0u16.to_le_bytes());
            data.extend_from_slice(&value.to_le_bytes());
            biff_record(&mut out, 0x0203, &data);
        }
        biff_record(&mut out, 0x000A, &[]);
        out
    }

    fn globals(sheets: &[SheetSpec<'_>], positions: &[u32]) -> Vec<u8> {
        let mut out = Vec::new();
        biff_record(&mut out, 0x0809, &bof(0x0005));
        for (sheet, position) in sheets.iter().zip(positions) {
            let mut data = Vec::new();
            data.extend_from_slice(&position.to_le_bytes());
            data.push(0); // hsState: visible
            data.push(0); // dt: worksheet
            data.push(sheet.name.len() as u8);
            data.push(0); // flags: compressed 8-bit characters
            data.extend_from_slice(sheet.name.as_bytes());
            biff_record(&mut out, 0x0085, &data);
        }
        biff_record(&mut out, 0x000A, &[]);
        out
    }

    /// A BIFF8 workbook stream. `pad` bytes of unknown records go before the first sheet's
    /// DIMENSIONS, so a file can be made large enough for a regular (not mini) stream.
    pub(crate) fn biff8_workbook(sheets: &[SheetSpec<'_>], pad: usize) -> Vec<u8> {
        let streams: Vec<Vec<u8>> = sheets
            .iter()
            .enumerate()
            .map(|(i, sheet)| sheet_stream(sheet, if i == 0 { pad } else { 0 }))
            .collect();
        let start = globals(sheets, &vec![0; sheets.len()]).len() as u32;
        let mut positions = Vec::new();
        let mut at = start;
        for stream in &streams {
            positions.push(at);
            at += stream.len() as u32;
        }
        let mut out = globals(sheets, &positions);
        for stream in streams {
            out.extend_from_slice(&stream);
        }
        out
    }

    fn write_entry(entry: &mut [u8], name: &str, kind: u8, start: u32, size: u32) {
        let units: Vec<u16> = name.encode_utf16().take(31).collect();
        for (i, unit) in units.iter().enumerate() {
            entry[2 * i..2 * i + 2].copy_from_slice(&unit.to_le_bytes());
        }
        let name_bytes = (units.len() + 1) * 2;
        entry[64..66].copy_from_slice(&(name_bytes as u16).to_le_bytes());
        entry[66] = kind;
        entry[67] = 1;
        for offset in [68, 72, 76] {
            entry[offset..offset + 4].copy_from_slice(&FREESECT.to_le_bytes());
        }
        entry[116..120].copy_from_slice(&start.to_le_bytes());
        entry[120..124].copy_from_slice(&size.to_le_bytes());
    }

    fn words(values: &[u32]) -> Vec<u8> {
        values
            .iter()
            .flat_map(|value| value.to_le_bytes())
            .collect()
    }

    /// A version 3 compound file with one stream called `name`. A stream under 4096
    /// bytes goes in the mini stream, as Excel and calamine expect.
    pub(crate) fn cfb_file(name: &str, stream: &[u8]) -> Vec<u8> {
        let mini = stream.len() < 4096;
        let mut sectors: Vec<Vec<u8>> = Vec::new();
        let mut fat: Vec<u32> = Vec::new();
        let mut root_start = ENDOFCHAIN;
        let mut root_size = 0u32;
        let mut mini_fat_start = ENDOFCHAIN;
        let mut mini_fat_len = 0u32;
        if mini {
            let minis = stream.len().div_ceil(64).max(1);
            let container_sectors = (minis * 64).div_ceil(512);
            let mut container = stream.to_vec();
            container.resize(container_sectors * 512, 0);
            for i in 0..container_sectors {
                sectors.push(container[i * 512..(i + 1) * 512].to_vec());
                fat.push(if i + 1 < container_sectors {
                    (i + 1) as u32
                } else {
                    ENDOFCHAIN
                });
            }
            let mini_fat_sectors = (minis * 4).div_ceil(512).max(1);
            let mut mini_fat = vec![FREESECT; mini_fat_sectors * 128];
            for k in 0..minis {
                mini_fat[k] = if k + 1 < minis {
                    (k + 1) as u32
                } else {
                    ENDOFCHAIN
                };
            }
            for j in 0..mini_fat_sectors {
                sectors.push(words(&mini_fat[j * 128..(j + 1) * 128]));
                let next = container_sectors + j + 1;
                fat.push(if j + 1 < mini_fat_sectors {
                    next as u32
                } else {
                    ENDOFCHAIN
                });
            }
            root_start = 0;
            root_size = (minis * 64) as u32;
            mini_fat_start = container_sectors as u32;
            mini_fat_len = mini_fat_sectors as u32;
        } else {
            let count = stream.len().div_ceil(512);
            let mut padded = stream.to_vec();
            padded.resize(count * 512, 0);
            for i in 0..count {
                sectors.push(padded[i * 512..(i + 1) * 512].to_vec());
                fat.push(if i + 1 < count {
                    (i + 1) as u32
                } else {
                    ENDOFCHAIN
                });
            }
        }
        let dir_index = sectors.len();
        let mut dir = vec![0u8; 512];
        write_entry(&mut dir[0..128], "Root Entry", 5, root_start, root_size);
        write_entry(&mut dir[128..256], name, 2, 0, stream.len() as u32);
        sectors.push(dir);
        fat.push(ENDOFCHAIN);
        let base = sectors.len();
        let mut fat_count = 1usize;
        loop {
            let needed = (base + fat_count).div_ceil(128);
            if needed == fat_count {
                break;
            }
            fat_count = needed;
        }
        for _ in 0..fat_count {
            fat.push(FATSECT);
        }
        fat.resize(fat_count * 128, FREESECT);
        for j in 0..fat_count {
            sectors.push(words(&fat[j * 128..(j + 1) * 128]));
        }
        let mut header = vec![0u8; 512];
        header[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        header[24..26].copy_from_slice(&0x003Eu16.to_le_bytes());
        header[26..28].copy_from_slice(&3u16.to_le_bytes());
        header[28..30].copy_from_slice(&0xFFFEu16.to_le_bytes());
        header[30..32].copy_from_slice(&9u16.to_le_bytes());
        header[32..34].copy_from_slice(&6u16.to_le_bytes());
        header[44..48].copy_from_slice(&(fat_count as u32).to_le_bytes());
        header[48..52].copy_from_slice(&(dir_index as u32).to_le_bytes());
        header[56..60].copy_from_slice(&4096u32.to_le_bytes());
        header[60..64].copy_from_slice(&mini_fat_start.to_le_bytes());
        header[64..68].copy_from_slice(&mini_fat_len.to_le_bytes());
        header[68..72].copy_from_slice(&ENDOFCHAIN.to_le_bytes());
        for k in 0..109 {
            let id = if k < fat_count {
                (base + k) as u32
            } else {
                FREESECT
            };
            header[76 + 4 * k..80 + 4 * k].copy_from_slice(&id.to_le_bytes());
        }
        let mut out = header;
        for sector in sectors {
            out.extend_from_slice(&sector);
        }
        out
    }

    /// An ODS file with `content` as its content.xml, the mimetype stored first.
    pub(crate) fn ods_file(content: &str) -> Vec<u8> {
        let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let stored = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", stored).unwrap();
        zip.write_all(b"application/vnd.oasis.opendocument.spreadsheet")
            .unwrap();
        let deflated = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file("content.xml", deflated).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
        zip.start_file("META-INF/manifest.xml", deflated).unwrap();
        zip.write_all(
            br#"<?xml version="1.0" encoding="UTF-8"?><manifest:manifest xmlns:manifest="urn:oasis:names:tc:opendocument:xmlns:manifest:1.0" manifest:version="1.2"><manifest:file-entry manifest:full-path="/" manifest:media-type="application/vnd.oasis.opendocument.spreadsheet"/><manifest:file-entry manifest:full-path="content.xml" manifest:media-type="text/xml"/></manifest:manifest>"#,
        )
        .unwrap();
        zip.finish().unwrap().into_inner()
    }

    /// The content.xml of an ODS workbook whose tables are `tables`.
    pub(crate) fn ods_content(tables: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><office:document-content xmlns:office="urn:oasis:names:tc:opendocument:xmlns:office:1.0" xmlns:table="urn:oasis:names:tc:opendocument:xmlns:table:1.0" xmlns:text="urn:oasis:names:tc:opendocument:xmlns:text:1.0" office:version="1.2"><office:body><office:spreadsheet>{tables}</office:spreadsheet></office:body></office:document-content>"#
        )
    }
}
