//! A DWG read raises a Warning only when something is wrong. Routine facts (the
//! file version, the header and section counts, the CRC dumps) are not notices.

use opencadcodec::{notification::NotificationType, CadDocument, DwgReader};
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufReader, Cursor};
use std::path::{Path, PathBuf};

fn read_document(path: &Path) -> CadDocument {
    let file = File::open(path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    DwgReader::from_stream(BufReader::new(file))
        .read()
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()))
}

fn warnings(path: &Path) -> Vec<String> {
    read_document(path)
        .notifications
        .iter()
        .filter(|notice| notice.notification_type == NotificationType::Warning)
        .map(|notice| notice.message.clone())
        .collect()
}

#[test]
fn repo_dwg_fixtures_read_with_no_warning() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests");
    let fixtures = [
        "anonymous-names.dwg",
        "mpolygon-fixture.dwg",
        "datatable/point_object_id.dwg",
        "fixtures/dynamic-blocks/point.dwg",
        "fixtures/dynamic-blocks/lookup.dwg",
    ];
    for name in fixtures {
        let notices = warnings(&root.join(name));
        assert!(
            notices.is_empty(),
            "{name} read with Warning notices: {notices:?}"
        );
    }
}

/// Every drawing of the AutoCAD pool: `TYREX_DWG_POOL` names the folder. The pool is
/// not in the repo, so this runs only when asked for.
#[test]
#[ignore = "reads the AutoCAD pool named by TYREX_DWG_POOL; run with --ignored"]
fn autocad_pool_drawings_read_with_no_warning() {
    let folder = std::env::var_os("TYREX_DWG_POOL")
        .map(PathBuf::from)
        .expect("set TYREX_DWG_POOL to the folder of AutoCAD drawings");
    let mut checked = 0usize;
    for entry in std::fs::read_dir(&folder).expect("read the pool folder") {
        let path = entry.expect("pool entry").path();
        if !path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dwg"))
        {
            continue;
        }
        let notices = warnings(&path);
        assert!(
            notices.is_empty(),
            "{} read with Warning notices: {notices:?}",
            path.display()
        );
        checked += 1;
    }
    assert!(checked > 0, "the pool folder holds no DWG files");
}

/// The AutoCAD samples in `plan/autocad/samples`: the folder of the first ancestor of this crate
/// that holds the manifest. A worktree sits inside the main checkout, so the walk finds it.
fn find_autocad_samples() -> Result<PathBuf, String> {
    let start = Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in start.ancestors() {
        let folder = dir.join("plan").join("autocad").join("samples");
        if folder.join("manifest.txt").is_file() {
            return Ok(folder);
        }
    }
    Err(format!(
        "the AutoCAD sample set is missing: there is no plan/autocad/samples/manifest.txt in {} \
         or any folder above it",
        start.display()
    ))
}

/// The DWG files the manifest lists, as (file name, version). A manifest line is `file format
/// version`; the format column picks the DWG samples.
fn autocad_dwg_samples(folder: &Path) -> Vec<(String, String)> {
    let manifest = folder.join("manifest.txt");
    let text = std::fs::read_to_string(&manifest)
        .unwrap_or_else(|error| panic!("cannot read {}: {error}", manifest.display()));
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts.as_slice() {
                [file, "dwg", version] => Some(((*file).to_string(), (*version).to_string())),
                [_, _, _] => None,
                _ => panic!("manifest line is not `file format version`: {line}"),
            }
        })
        .collect()
}

/// Every DWG sample AutoCAD 2027 saved (AC1014 to AC1032), read in place: no Warning notice.
/// The samples are Autodesk-produced and stay in the git-ignored `plan/autocad` folder; this
/// test never copies them. Run it with
/// `cargo test --test dwg_read_notices autocad_samples -- --ignored --nocapture`.
#[test]
#[ignore = "reads the AutoCAD samples in plan/autocad/samples in place; run with --ignored"]
fn autocad_samples_read_with_no_warning() {
    let folder = find_autocad_samples().unwrap_or_else(|message| panic!("{message}"));
    let samples = autocad_dwg_samples(&folder);
    assert!(!samples.is_empty(), "the manifest lists no DWG samples");
    let mut failures = Vec::new();
    for (file, version) in &samples {
        let path = folder.join(file);
        assert!(
            path.is_file(),
            "the manifest lists {file}, but {} is missing",
            path.display()
        );
        let document = read_document(&path);
        let mut counts: BTreeMap<String, usize> = BTreeMap::new();
        let mut notices = Vec::new();
        for notice in document.notifications.iter() {
            *counts
                .entry(format!("{:?}", notice.notification_type))
                .or_insert(0) += 1;
            if notice.notification_type == NotificationType::Warning {
                notices.push(notice.message.clone());
            }
        }
        println!(
            "{file} (manifest {version}, read as {:?}): {counts:?}",
            document.version
        );
        if !notices.is_empty() {
            failures.push(format!("{file} read with Warning notices: {notices:?}"));
        }
    }
    println!("{} AutoCAD DWG samples read in place", samples.len());
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The AC1014 header CRC sits after its five locator records, at 0x46, not at the AC1015 offset.
/// A changed byte inside the header must still raise the header CRC notice, so the check is shown
/// to run at the right place. The sample is read in place and nothing is written.
#[test]
#[ignore = "reads the AutoCAD sample sample-ac1014.dwg in plan/autocad/samples; run with --ignored"]
fn autocad_ac1014_header_crc_still_detects_a_changed_byte() {
    let folder = find_autocad_samples().unwrap_or_else(|message| panic!("{message}"));
    let path = folder.join("sample-ac1014.dwg");
    let mut bytes =
        std::fs::read(&path).unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    // Byte 0x08 is padding inside the CRC-covered header, after the version string.
    bytes[0x08] ^= 0xFF;
    let document = DwgReader::from_stream(Cursor::new(bytes))
        .read()
        .unwrap_or_else(|error| panic!("{}: {error}", path.display()));
    let notices: Vec<String> = document
        .notifications
        .iter()
        .filter(|notice| notice.notification_type == NotificationType::Warning)
        .map(|notice| notice.message.clone())
        .collect();
    assert!(
        notices
            .iter()
            .any(|message| message.starts_with("AC15 file header CRC-16 is ")),
        "a changed AC1014 header byte must raise the header CRC notice, got {notices:?}"
    );
}
