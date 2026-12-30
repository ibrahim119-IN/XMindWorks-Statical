//! T1-006: AutoCAD-saved samples of every listed version are read through the app's open path,
//! saved back at the same format and version, and reopened with the same model-space inventory
//! and handles.
//!
//! The samples are made by AutoCAD, so they are Autodesk-produced and live only in the git-ignored
//! `plan/autocad/samples` folder of the main checkout. The test finds that folder by walking up
//! from this crate, reads the files in place and never copies them. It is ignored by default and
//! runs with `cargo test --test integration autocad_samples -- --ignored --nocapture`. A missing
//! folder, manifest or listed file fails with a message that says so; the test never passes by
//! skipping.
//!
//! The manifest gives three expectations. The AC1032 inventory applies to every sample except
//! AC1009, whose R12 file has AutoCAD's own conversions and its own inventory line. AC1014 is
//! compared with the AC1032 inventory except its two 2D polyline records, which AutoCAD converts on
//! open; those two are compared as a total, and TYREX's split is reported. Both SAMPLEBLK inserts
//! must carry the TAG1 value the manifest gives for their insertion points.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use codec::{CadDocument, EntityType};
use OpenCADStudio::entities::names::dxf_name;
use OpenCADStudio::io;

const SAMPLE_FOLDER: &str = "plan/autocad/samples";
const MANIFEST_NAME: &str = "manifest.txt";
/// The AC1032 inventory line: the drawing as AutoCAD 2027 reports it, from sample-ac1032.dwg.
const INVENTORY_PREFIX: &str = "# inventory ";
/// The R12 (AC1009) inventory line: AutoCAD's own record counts for the file it wrote as R12.
const R12_INVENTORY_PREFIX: &str = "# inventory-ac1009 ";
const R12: &str = "AC1009";
/// The message a DXF save at R12 is refused with. The test compares the text exactly.
const R12_REFUSAL: &str = "DXF R12 is not supported; save as R2000 or later";
const R14: &str = "AC1014";
const SAMPLE_BLOCK: &str = "SAMPLEBLK";
const SAMPLE_TAG: &str = "TAG1";
/// The two SAMPLEBLK inserts: the insertion point of each, and the TAG1 value it carries.
const SAMPLE_INSERTS: [((f64, f64), &str); 2] = [((40.0, 60.0), "V2"), ((0.0, 0.0), "VAL1")];
/// The 2D polyline records. AutoCAD converts old 2D polylines when it opens an R14 drawing, so the
/// split between these two names is not compared; their total is.
const POLYLINE_SPLIT: [&str; 2] = ["LWPOLYLINE", "POLYLINE"];

/// One line of the manifest: a file AutoCAD saved, its format and the version it was saved as.
struct Sample {
    file: String,
    format: String,
    version: String,
}

struct Manifest {
    folder: PathBuf,
    samples: Vec<Sample>,
    /// AutoCAD's model-space count per DXF record name for the AC1032 drawing.
    autocad: BTreeMap<String, usize>,
    /// AutoCAD's record count per name for the R12 (AC1009) file.
    autocad_r12: BTreeMap<String, usize>,
}

/// The DXF record name AutoCAD reports for an entity. TYREX keeps its own names for the heavy and
/// 3D polylines and for tables, so those are mapped to the names AutoCAD uses.
fn autocad_name(entity: &EntityType) -> &'static str {
    match entity {
        EntityType::Polyline(_) | EntityType::Polyline2D(_) | EntityType::Polyline3D(_) => {
            "POLYLINE"
        }
        EntityType::Table(_) => "ACAD_TABLE",
        other => dxf_name(other),
    }
}

/// The sample folder: the first `plan/autocad/samples` that holds a manifest, starting at this
/// crate and walking up to the filesystem root (a worktree sits inside the main checkout).
fn find_folder() -> Result<PathBuf, String> {
    let start = Path::new(env!("CARGO_MANIFEST_DIR"));
    for dir in start.ancestors() {
        let folder = dir.join(SAMPLE_FOLDER);
        if folder.join(MANIFEST_NAME).is_file() {
            return Ok(folder);
        }
    }
    Err(format!(
        "T1-006: the AutoCAD sample set is missing: there is no {SAMPLE_FOLDER}/{MANIFEST_NAME} \
         in {} or any folder above it. The set is git-ignored and must be present on this machine.",
        start.display()
    ))
}

fn parse_inventory(text: &str) -> Result<BTreeMap<String, usize>, String> {
    let mut counts = BTreeMap::new();
    for token in text.split_whitespace() {
        let (name, count) = token.split_once('=').ok_or_else(|| {
            format!("T1-006: manifest inventory token is not NAME=COUNT: {token}")
        })?;
        let count: usize = count
            .parse()
            .map_err(|_| format!("T1-006: manifest inventory count is not a number: {token}"))?;
        if counts.insert(name.to_string(), count).is_some() {
            return Err(format!("T1-006: manifest inventory lists {name} twice"));
        }
    }
    if counts.is_empty() {
        return Err("T1-006: a manifest inventory line lists no records".to_string());
    }
    Ok(counts)
}

fn read_manifest() -> Result<Manifest, String> {
    let folder = find_folder()?;
    let path = folder.join(MANIFEST_NAME);
    let text = std::fs::read_to_string(&path).map_err(|error| {
        format!(
            "T1-006: cannot read the manifest {}: {error}",
            path.display()
        )
    })?;
    let mut samples = Vec::new();
    let mut autocad = None;
    let mut autocad_r12 = None;
    for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
        if let Some(rest) = line.strip_prefix(R12_INVENTORY_PREFIX) {
            autocad_r12 = Some(parse_inventory(rest)?);
        } else if let Some(rest) = line.strip_prefix(INVENTORY_PREFIX) {
            autocad = Some(parse_inventory(rest)?);
        } else if line.starts_with('#') {
            continue;
        } else {
            let parts: Vec<&str> = line.split_whitespace().collect();
            match parts.as_slice() {
                [file, format, version] => samples.push(Sample {
                    file: (*file).to_string(),
                    format: (*format).to_string(),
                    version: (*version).to_string(),
                }),
                _ => {
                    return Err(format!(
                        "T1-006: manifest line is not `file format version`: {line}"
                    ));
                }
            }
        }
    }
    let autocad = autocad.ok_or_else(|| {
        format!(
            "T1-006: the manifest {} has no `{INVENTORY_PREFIX}` line with AutoCAD's inventory",
            path.display()
        )
    })?;
    let autocad_r12 = autocad_r12.ok_or_else(|| {
        format!(
            "T1-006: the manifest {} has no `{R12_INVENTORY_PREFIX}` line for the R12 file",
            path.display()
        )
    })?;
    if samples.is_empty() {
        return Err(format!(
            "T1-006: the manifest {} lists no samples",
            path.display()
        ));
    }
    Ok(Manifest {
        folder,
        samples,
        autocad,
        autocad_r12,
    })
}

/// Model-space count per AutoCAD record name.
fn counts(document: &CadDocument) -> BTreeMap<String, usize> {
    let mut counts = BTreeMap::new();
    for entity in document.model_space_entities() {
        *counts.entry(autocad_name(entity).to_string()).or_insert(0) += 1;
    }
    counts
}

/// The differences between two inventories, one line per record name that disagrees.
fn count_difference(
    expected: &BTreeMap<String, usize>,
    actual: &BTreeMap<String, usize>,
) -> Vec<String> {
    let names: BTreeSet<&String> = expected.keys().chain(actual.keys()).collect();
    names
        .into_iter()
        .filter_map(|name| {
            let want = expected.get(name).copied().unwrap_or(0);
            let got = actual.get(name).copied().unwrap_or(0);
            (want != got).then(|| format!("{name} expected {want}, got {got}"))
        })
        .collect()
}

/// The inventory a sample must open with. R12 has its own line. R14 is the AC1032 inventory
/// except the two 2D polyline records, which are compared as a total.
fn open_differences(
    manifest: &Manifest,
    version: &str,
    actual: &BTreeMap<String, usize>,
) -> Vec<String> {
    if version == R12 {
        return count_difference(&manifest.autocad_r12, actual);
    }
    if version != R14 {
        return count_difference(&manifest.autocad, actual);
    }
    let without_split = |counts: &BTreeMap<String, usize>| -> BTreeMap<String, usize> {
        counts
            .iter()
            .filter(|(name, _)| !POLYLINE_SPLIT.contains(&name.as_str()))
            .map(|(name, count)| (name.clone(), *count))
            .collect()
    };
    let split_total = |counts: &BTreeMap<String, usize>| -> usize {
        POLYLINE_SPLIT
            .iter()
            .map(|name| counts.get(*name).copied().unwrap_or(0))
            .sum()
    };
    let mut differences =
        count_difference(&without_split(&manifest.autocad), &without_split(actual));
    let (want, got) = (split_total(&manifest.autocad), split_total(actual));
    if want != got {
        differences.push(format!(
            "the 2D polyline total (LWPOLYLINE + POLYLINE) expected {want}, got {got}"
        ));
    }
    differences
}

/// Every model-space entity as (record name, handle), sorted.
fn handles(document: &CadDocument) -> Vec<(String, u64)> {
    let mut list: Vec<(String, u64)> = document
        .model_space_entities()
        .map(|entity| {
            (
                autocad_name(entity).to_string(),
                entity.common().handle.value(),
            )
        })
        .collect();
    list.sort();
    list
}

fn handle_difference(first: &[(String, u64)], second: &[(String, u64)]) -> String {
    let only_first: Vec<String> = first
        .iter()
        .filter(|item| !second.contains(item))
        .take(5)
        .map(|(name, handle)| format!("{name} {handle:X}"))
        .collect();
    let only_second: Vec<String> = second
        .iter()
        .filter(|item| !first.contains(item))
        .take(5)
        .map(|(name, handle)| format!("{name} {handle:X}"))
        .collect();
    format!(
        "handles changed across save and reopen: only in the AutoCAD read [{}]; only in the saved copy [{}]",
        only_first.join(", "),
        only_second.join(", ")
    )
}

/// One model-space SAMPLEBLK insert: its insertion point and its TAG1 value, if it has one.
fn sample_block_inserts(document: &CadDocument) -> Vec<((f64, f64), Option<String>)> {
    document
        .model_space_entities()
        .filter_map(|entity| match entity {
            EntityType::Insert(insert) if insert.block_name.eq_ignore_ascii_case(SAMPLE_BLOCK) => {
                let tag = insert
                    .attributes
                    .iter()
                    .find(|attribute| attribute.tag == SAMPLE_TAG)
                    .map(|attribute| attribute.value.clone());
                Some(((insert.insert_point.x, insert.insert_point.y), tag))
            }
            _ => None,
        })
        .collect()
}

/// Each SAMPLEBLK insert carries the TAG1 value the manifest gives for its insertion point.
fn check_tags(document: &CadDocument) -> Result<(), String> {
    let inserts = sample_block_inserts(document);
    let mut problems = Vec::new();
    for ((x, y), want) in SAMPLE_INSERTS {
        let found = inserts
            .iter()
            .find(|((ix, iy), _)| (ix - x).abs() < 1e-9 && (iy - y).abs() < 1e-9);
        match found {
            Some((_, Some(tag))) if tag == want => {}
            Some((_, tag)) => problems.push(format!(
                "the {SAMPLE_BLOCK} insert at ({x}, {y}) has {SAMPLE_TAG} {tag:?}, AutoCAD has {want:?}"
            )),
            None => problems.push(format!("no {SAMPLE_BLOCK} insert at ({x}, {y})")),
        }
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("; "))
    }
}

/// The 2D polyline records of an inventory as text, for the R14 report.
fn split_text(counts: &BTreeMap<String, usize>) -> String {
    POLYLINE_SPLIT
        .iter()
        .map(|name| format!("{name}={}", counts.get(*name).copied().unwrap_or(0)))
        .collect::<Vec<_>>()
        .join(" ")
}

/// AC1009 has no DXF writer, so a save at R12 is refused with the exact message and writes no
/// file. The drawing is then saved as AC1015 DXF, reopened, and checked against AutoCAD's R12
/// inventory.
fn check_r12_save(
    manifest: &Manifest,
    sample: &Sample,
    read: &CadDocument,
    scratch: &Path,
    stem: &str,
    problems: &mut Vec<String>,
) {
    let refused_path = scratch.join(format!("{stem}-refused.{}", sample.format));
    match io::save_as_version(read, &refused_path, codec::DxfVersion::AC1009) {
        Ok(_) => problems.push("a save at AC1009 was accepted, but it must be refused".to_string()),
        Err(error) if error == R12_REFUSAL => {}
        Err(error) => problems.push(format!(
            "a save at AC1009 failed with \"{error}\", not with \"{R12_REFUSAL}\""
        )),
    }
    if refused_path.exists() {
        problems.push(format!(
            "a refused save at AC1009 wrote {}",
            refused_path.display()
        ));
    }

    let saved_path = scratch.join(format!("{stem}-as-ac1015.{}", sample.format));
    match io::save_as_version(read, &saved_path, codec::DxfVersion::AC1015) {
        Ok(notices) if !notices.is_empty() => problems.push(format!(
            "save as AC1015 left out content: {}",
            notices.join("; ")
        )),
        Ok(_) => {}
        Err(error) => {
            problems.push(format!("save as AC1015 failed: {error}"));
            return;
        }
    }
    match io::load_file(&saved_path) {
        Ok(reopened) => {
            let differences = count_difference(&manifest.autocad_r12, &counts(&reopened));
            if !differences.is_empty() {
                problems.push(format!(
                    "the AC1015 copy's model-space inventory differs from AutoCAD's R12 inventory: {}",
                    differences.join("; ")
                ));
            }
            if let Err(error) = check_tags(&reopened) {
                problems.push(format!("after save as AC1015 and reopen: {error}"));
            }
        }
        Err(error) => problems.push(format!("reopen of the AC1015 copy failed: {error}")),
    }
}

fn check_sample(manifest: &Manifest, sample: &Sample, scratch: &Path) -> Result<(), String> {
    let source = manifest.folder.join(&sample.file);
    if !source.is_file() {
        return Err(format!("the listed file is missing: {}", source.display()));
    }
    if !Path::new(&sample.file)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(&sample.format))
    {
        return Err(format!(
            "the manifest says format {} but the file name is {}",
            sample.format, sample.file
        ));
    }
    // The codec's own version names, so R12 (AC1009) is saved too: the save path writes it, while
    // the Save-As version list (io::parse_target_version) does not offer it.
    let version = codec::DxfVersion::parse(&sample.version)
        .ok_or_else(|| format!("the manifest names an unknown version {}", sample.version))?;

    // Every difference of the entry is collected, so one report names all of them.
    let mut problems = Vec::new();
    let read = io::load_file(&source).map_err(|error| format!("open failed: {error}"))?;
    let read_counts = counts(&read);
    if sample.version == R14 {
        eprintln!(
            "T1-006 NOTE {}: TYREX reads {} (AutoCAD after open: LWPOLYLINE=2 POLYLINE=1; the stored split is not measured)",
            sample.file,
            split_text(&read_counts)
        );
    }
    let differences = open_differences(manifest, &sample.version, &read_counts);
    if !differences.is_empty() {
        problems.push(format!(
            "model-space inventory differs from AutoCAD on open: {}",
            differences.join("; ")
        ));
    }
    if let Err(error) = check_tags(&read) {
        problems.push(format!("on open: {error}"));
    }

    let stem = Path::new(&sample.file)
        .file_stem()
        .map(|stem| stem.to_string_lossy().into_owned())
        .unwrap_or_else(|| sample.file.clone());
    if sample.version == R12 {
        check_r12_save(manifest, sample, &read, scratch, &stem, &mut problems);
        return if problems.is_empty() {
            Ok(())
        } else {
            Err(problems.join("\n    "))
        };
    }

    let saved_path = scratch.join(format!("{stem}-roundtrip.{}", sample.format));
    let notices = io::save_as_version(&read, &saved_path, version)
        .map_err(|error| format!("save as {} failed: {error}", sample.version))?;
    if !notices.is_empty() {
        problems.push(format!("save left out content: {}", notices.join("; ")));
    }

    let reopened = io::load_file(&saved_path)
        .map_err(|error| format!("reopen of the saved copy failed: {error}"))?;
    let differences = count_difference(&read_counts, &counts(&reopened));
    if !differences.is_empty() {
        problems.push(format!(
            "model-space inventory changed across save and reopen: {}",
            differences.join("; ")
        ));
    }
    let first_handles = handles(&read);
    let saved_handles = handles(&reopened);
    if first_handles != saved_handles {
        problems.push(handle_difference(&first_handles, &saved_handles));
    }
    if let Err(error) = check_tags(&reopened) {
        problems.push(format!("after save and reopen: {error}"));
    }
    if problems.is_empty() {
        Ok(())
    } else {
        Err(problems.join("\n    "))
    }
}

/// A scratch folder for the saved copies, removed when the test ends.
struct Scratch(PathBuf);

impl Scratch {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!("tyrex-t1-006-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("T1-006: a scratch folder for the saved copies");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
#[ignore = "needs the AutoCAD sample set in plan/autocad/samples"]
fn autocad_samples_read_save_and_reopen_without_loss() {
    let manifest = read_manifest().unwrap_or_else(|message| panic!("{message}"));
    let scratch = Scratch::new();
    let mut failures = Vec::new();
    for sample in &manifest.samples {
        match check_sample(&manifest, sample, &scratch.0) {
            Ok(()) => eprintln!("T1-006 PASS {} ({})", sample.file, sample.version),
            Err(reason) => {
                eprintln!("T1-006 FAIL {} ({}): {reason}", sample.file, sample.version);
                failures.push(format!("{} ({}): {reason}", sample.file, sample.version));
            }
        }
    }
    assert!(
        failures.is_empty(),
        "AutoCAD sample round trip failed for {} of {} entries:\n{}",
        failures.len(),
        manifest.samples.len(),
        failures.join("\n")
    );
}
