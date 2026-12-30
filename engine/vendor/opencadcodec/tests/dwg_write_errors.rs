//! DWG write error propagation through the public writer: a failed write, a
//! failed final flush, and a file that cannot be created must all be returned
//! to the caller, and a file written to disk must hold the same bytes as the
//! in-memory writer.

use std::io::{self, Cursor, Seek, SeekFrom, Write};
use std::path::Path;

use opencadcodec::{CadDocument, DwgWriter};

/// Refuses every write.
struct FailingWriter;

impl Write for FailingWriter {
    fn write(&mut self, _buf: &[u8]) -> io::Result<usize> {
        Err(io::Error::other("disk full"))
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Seek for FailingWriter {
    fn seek(&mut self, _pos: SeekFrom) -> io::Result<u64> {
        Ok(0)
    }
}

/// Accepts writes but refuses the final flush, as a full disk can.
struct FlushFailingWriter(Cursor<Vec<u8>>);

impl Write for FlushFailingWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Err(io::Error::other("flush failed"))
    }
}

impl Seek for FlushFailingWriter {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        self.0.seek(pos)
    }
}

#[test]
fn a_failed_write_is_returned_to_the_caller() {
    let result = DwgWriter::write_to_writer(FailingWriter, &CadDocument::new());
    assert!(result.is_err());
}

#[test]
fn a_failed_final_flush_is_returned_to_the_caller() {
    let output = FlushFailingWriter(Cursor::new(Vec::new()));
    let result = DwgWriter::write_to_writer(output, &CadDocument::new());
    assert!(result.is_err());
}

#[test]
fn a_file_that_cannot_be_created_is_reported() {
    let path = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("no-such-directory")
        .join("drawing.dwg");
    assert!(DwgWriter::write_to_file(&path, &CadDocument::new()).is_err());
}

#[test]
fn a_file_written_to_disk_holds_the_same_bytes_as_the_in_memory_writer() {
    let document = CadDocument::new();
    let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("finish_file_matches_vec.dwg");
    DwgWriter::write_to_file(&path, &document).expect("file write");
    let on_disk = std::fs::read(&path).expect("written file reads back");
    std::fs::remove_file(&path).expect("scratch file removed");
    assert_eq!(on_disk, DwgWriter::write_to_vec(&document).expect("vec write"));
}
