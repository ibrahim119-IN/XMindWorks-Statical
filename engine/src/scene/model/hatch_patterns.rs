// OpenCADStudio hatch pattern catalog — built from `assets/patterns/OpenCADStudio.pat`,
// plus the custom `.pat` files on the hatch pattern search path.
//
// Each `PatternEntry` wraps a parsed PAT pattern with:
//   - `gpu`       — `HatchPattern::Pattern(families)` for the shader
//   - `pat_lines` — exact PAT line definitions used for DXF export

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
#[cfg(not(test))]
use std::sync::RwLock;

use crate::io::patterns::{self, PatFileError, PatLineDef, PatternDef};
use crate::scene::model::hatch_model::{HatchPattern, PatFamily};
use codec::entities::{HatchPattern as DxfPattern, HatchPatternLine};
use codec::types::Vector2;

// ── Public types ──────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct PatternEntry {
    pub name: String,
    pub description: String,
    /// GPU-ready pattern for the shader.
    pub gpu: HatchPattern,
    /// Exact PAT line families (used for DXF export).
    pub pat_lines: Vec<PatLineDef>,
}

/// The custom `.pat` patterns of the search path, and the files that failed.
pub struct CustomCatalog {
    pub entries: Vec<PatternEntry>,
    pub errors: Vec<PatFileError>,
}

// ── Built-in catalog ──────────────────────────────────────────────────────

static CATALOG: OnceLock<Vec<PatternEntry>> = OnceLock::new();

pub fn catalog() -> &'static [PatternEntry] {
    CATALOG.get_or_init(build_catalog)
}

/// A built-in pattern by name.
pub fn find(name: &str) -> Option<&'static PatternEntry> {
    catalog().iter().find(|e| e.name.eq_ignore_ascii_case(name))
}

/// The prefix AutoCAD puts on some built-in names: its ISO patterns are `ACAD_ISO02W100` …
/// `ACAD_ISO15W100` in its drawings and at its P prompt. The same definition answers to the
/// AutoCAD spelling.
const AUTOCAD_PREFIX: &str = "ACAD_";

/// A built-in pattern by name, the AutoCAD `ACAD_` spelling included.
pub fn find_builtin(name: &str) -> Option<&'static PatternEntry> {
    find(name).or_else(|| strip_autocad_prefix(name).and_then(find))
}

/// Whether `name` is a built-in pattern, in either spelling.
pub fn is_builtin(name: &str) -> bool {
    find_builtin(name).is_some()
}

/// A built-in pattern as an owned entry, named as the caller named it. A name in the AutoCAD
/// spelling keeps that spelling, so a drawing stores `ACAD_ISO03W100` as it came in.
pub fn resolve_builtin(name: &str) -> Option<PatternEntry> {
    let entry = find_builtin(name)?;
    let mut owned = entry.clone();
    if !entry.name.eq_ignore_ascii_case(name) {
        owned.name = name.to_string();
    }
    Some(owned)
}

/// Whether two pattern names are the same pattern: equal, or the AutoCAD and the TYREX spelling
/// of one built-in pattern.
pub fn is_same_pattern(a: &str, b: &str) -> bool {
    if a.eq_ignore_ascii_case(b) {
        return true;
    }
    match (find_builtin(a), find_builtin(b)) {
        (Some(x), Some(y)) => x.name.eq_ignore_ascii_case(&y.name),
        _ => false,
    }
}

/// The TYREX name of an AutoCAD `ACAD_ISO…` name. AutoCAD's full listing carries the prefix on its
/// ISO patterns and on no other, so only that family is mapped.
fn strip_autocad_prefix(name: &str) -> Option<&str> {
    let head = name.get(..AUTOCAD_PREFIX.len())?;
    let rest = head
        .eq_ignore_ascii_case(AUTOCAD_PREFIX)
        .then(|| &name[AUTOCAD_PREFIX.len()..])?;
    let family = rest.get(..3)?;
    family.eq_ignore_ascii_case("ISO").then_some(rest)
}

// ── Custom patterns ───────────────────────────────────────────────────────

/// The folders the custom `.pat` files are read from, in search order.
#[cfg(not(test))]
static SEARCH_PATH: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// The custom patterns of the search path, read once and kept until a reload.
#[cfg(not(test))]
static CUSTOM: RwLock<Option<Arc<CustomCatalog>>> = RwLock::new(None);

// Under test the search path and the loaded custom patterns belong to the test thread that sets
// them (each test runs on its own thread). A HATCH on one test thread then never reads a folder
// another test is setting up or removing.
#[cfg(test)]
thread_local! {
    static SEARCH_PATH: std::cell::RefCell<Vec<PathBuf>> =
        const { std::cell::RefCell::new(Vec::new()) };
    static CUSTOM: std::cell::RefCell<Option<Arc<CustomCatalog>>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(not(test))]
fn store_search_path(folders: Vec<PathBuf>) {
    if let Ok(mut path) = SEARCH_PATH.write() {
        *path = folders;
    }
}

#[cfg(test)]
fn store_search_path(folders: Vec<PathBuf>) {
    SEARCH_PATH.with(|path| *path.borrow_mut() = folders);
}

#[cfg(not(test))]
fn read_search_path() -> Vec<PathBuf> {
    SEARCH_PATH.read().map(|path| path.clone()).unwrap_or_default()
}

#[cfg(test)]
fn read_search_path() -> Vec<PathBuf> {
    SEARCH_PATH.with(|path| path.borrow().clone())
}

#[cfg(not(test))]
fn store_custom(cache: Option<Arc<CustomCatalog>>) {
    if let Ok(mut slot) = CUSTOM.write() {
        *slot = cache;
    }
}

#[cfg(test)]
fn store_custom(cache: Option<Arc<CustomCatalog>>) {
    CUSTOM.with(|slot| *slot.borrow_mut() = cache);
}

#[cfg(not(test))]
fn read_custom() -> Option<Arc<CustomCatalog>> {
    CUSTOM.read().ok().and_then(|cache| cache.clone())
}

#[cfg(test)]
fn read_custom() -> Option<Arc<CustomCatalog>> {
    CUSTOM.with(|slot| slot.borrow().clone())
}

/// Sets the search path from the setting's text: folders separated by `;`. The custom
/// patterns are read again on their next use.
pub fn set_search_path(text: &str) {
    let folders: Vec<PathBuf> = text
        .split(';')
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .collect();
    store_search_path(folders);
    reload_custom();
}

/// The folders the custom patterns are read from.
pub fn search_path() -> Vec<PathBuf> {
    read_search_path()
}

/// Drops the loaded custom patterns, so the next use reads the folders again.
pub fn reload_custom() {
    store_custom(None);
}

/// The custom patterns on the search path, read once and kept until a reload.
pub fn custom_catalog() -> Arc<CustomCatalog> {
    if let Some(loaded) = read_custom() {
        return loaded;
    }
    let loaded = Arc::new(load_custom(&search_path()));
    store_custom(Some(Arc::clone(&loaded)));
    loaded
}

/// Every custom pattern in `folders`, in folder then file-name order. A name the
/// built-in catalog or an earlier file already holds is not repeated.
pub(crate) fn load_custom(folders: &[PathBuf]) -> CustomCatalog {
    let mut entries: Vec<PatternEntry> = Vec::new();
    let mut errors = Vec::new();
    for folder in folders {
        for file in patterns::pat_files_in(folder) {
            match patterns::load_pat_file(&file) {
                Ok(defs) => {
                    for def in &defs {
                        let taken = find(&def.name).is_some()
                            || entries
                                .iter()
                                .any(|entry| entry.name.eq_ignore_ascii_case(&def.name));
                        if !taken {
                            entries.push(build_entry(def));
                        }
                    }
                }
                Err(error) => errors.push(error),
            }
        }
    }
    CustomCatalog { entries, errors }
}

/// The custom pattern `name`, which the `<name>.pat` file in the first search folder that
/// holds it defines. `Ok(None)` when no such file exists or it does not define `name`. A
/// file that cannot be read or parsed is an error, named by file and line.
pub fn find_custom(name: &str) -> Result<Option<PatternEntry>, PatFileError> {
    find_custom_in(&search_path(), name)
}

/// [`find_custom`] over the given folders.
pub(crate) fn find_custom_in(
    folders: &[PathBuf],
    name: &str,
) -> Result<Option<PatternEntry>, PatFileError> {
    // A pattern name is a file name: a separator, a drive or a parent step would leave the folder.
    if name.is_empty() || name.contains(['/', '\\', ':']) || name.contains("..") {
        return Ok(None);
    }
    for folder in folders {
        let file: &Path = &folder.join(format!("{name}.pat"));
        if !file.is_file() {
            continue;
        }
        let defs = patterns::load_pat_file(file)?;
        if let Some(def) = defs.iter().find(|def| def.name.eq_ignore_ascii_case(name)) {
            return Ok(Some(build_entry(def)));
        }
    }
    Ok(None)
}

/// A pattern by name: the built-in catalog first, then the custom files. The entry is owned
/// so the caller can keep it.
pub fn resolve(name: &str) -> Result<Option<PatternEntry>, PatFileError> {
    match resolve_builtin(name) {
        Some(entry) => Ok(Some(entry)),
        None => find_custom(name),
    }
}

// ── DXF export ────────────────────────────────────────────────────────────

pub fn build_dxf_pattern(entry: &PatternEntry) -> DxfPattern {
    let mut pat = DxfPattern::new(&entry.name);
    pat.description = entry.description.clone();
    for ln in &entry.pat_lines {
        let angle_rad = ln.angle_deg.to_radians();
        // The catalog stores the step (dx = shift along the line, dy =
        // perpendicular spacing) in the pattern LINE-LOCAL frame. The DWG
        // `HatchPatternLine.offset` is a WORLD-space vector — that is how real
        // files store it and how `family_from_stored_line` reads it back (it
        // inverse-rotates by the line angle). Emitting the raw local step here
        // made the reader recover a rotated, too-dense spacing (e.g. ANSI31 at
        // 45° collapsed 3.175 → 2.245). Rotate local → world by the line angle
        // so the offset is format-correct and round-trips to the exact spacing.
        let (ca, sa) = (angle_rad.cos(), angle_rad.sin());
        let (ldx, ldy) = (ln.dx, ln.dy);
        pat.lines.push(HatchPatternLine {
            angle: angle_rad,
            base_point: Vector2::new(ln.x0, ln.y0),
            offset: Vector2::new(ldx * ca - ldy * sa, ldx * sa + ldy * ca),
            dash_lengths: ln.dashes.clone(),
        });
    }
    pat
}

// ── Builder ───────────────────────────────────────────────────────────────

fn build_catalog() -> Vec<PatternEntry> {
    let mut entries = vec![PatternEntry {
        name: "SOLID".into(),
        description: "Solid fill".into(),
        gpu: HatchPattern::Solid,
        pat_lines: vec![],
    }];

    for def in patterns::catalog() {
        entries.push(build_entry(def));
    }
    entries
}

fn build_entry(def: &PatternDef) -> PatternEntry {
    PatternEntry {
        name: def.name.clone(),
        description: def.description.clone(),
        gpu: HatchPattern::Pattern(def.lines.iter().map(pat_line_to_family).collect()),
        pat_lines: def.lines.clone(),
    }
}

fn pat_line_to_family(ln: &PatLineDef) -> PatFamily {
    PatFamily {
        angle_deg: ln.angle_deg,
        x0: ln.x0,
        y0: ln.y0,
        dx: ln.dx,
        dy: ln.dy,
        dashes: ln.dashes.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("h5-hp-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("scratch folder");
        folder
    }

    #[test]
    fn a_named_file_defines_the_pattern_with_its_decimals() {
        let folder = scratch("named");
        std::fs::write(
            folder.join("MYGRID.pat"),
            "*MYGRID,H5 grid\n0, 0.25,0.5, 0,7.125\n90, 0,0, 0,7.125, 2.5,-1.25\n",
        )
        .expect("write");
        let entry = find_custom_in(std::slice::from_ref(&folder), "mygrid")
            .expect("the file reads")
            .expect("the pattern is found");
        assert_eq!(entry.name, "MYGRID");
        assert_eq!(entry.pat_lines.len(), 2);
        assert_eq!(entry.pat_lines[1].dashes, vec![2.5, -1.25]);
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_missing_pattern_is_not_found_and_a_path_is_never_read() {
        let folder = scratch("missing");
        assert!(find_custom_in(std::slice::from_ref(&folder), "NOPE").unwrap().is_none());
        assert!(find_custom_in(std::slice::from_ref(&folder), "..\\MYGRID").unwrap().is_none());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_broken_file_is_an_error_naming_its_line() {
        let folder = scratch("broken");
        std::fs::write(folder.join("BROKEN.pat"), "*BROKEN\n0,0,0,1,1\n45,0,0,oops,1\n")
            .expect("write");
        let error = find_custom_in(std::slice::from_ref(&folder), "BROKEN").unwrap_err();
        assert_eq!(error.file, "BROKEN.pat");
        assert_eq!(error.line, Some(3));
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn the_catalog_lists_custom_patterns_and_keeps_built_in_names_and_reports_errors() {
        let folder = scratch("catalog");
        std::fs::write(folder.join("A.pat"), "*ANSI31,mine\n0,0,0,0,1\n*ZZ,zig\n0,0,0,0,2\n")
            .expect("write");
        std::fs::write(folder.join("B.pat"), "*BAD\n0,x,0,0,1\n").expect("write");
        let loaded = load_custom(std::slice::from_ref(&folder));
        let names: Vec<&str> = loaded.entries.iter().map(|entry| entry.name.as_str()).collect();
        assert_eq!(names, vec!["ZZ"], "ANSI31 is the built-in pattern, so it is not repeated");
        assert_eq!(loaded.errors.len(), 1);
        assert_eq!(loaded.errors[0].file, "B.pat");
        assert_eq!(loaded.errors[0].line, Some(2));
        let _ = std::fs::remove_dir_all(&folder);
    }
}

/// Test support for the search path. The path and the loaded custom catalogue belong to the test
/// thread, so the guard only restores the empty path when its test ends, including when an
/// assertion fails.
#[cfg(test)]
pub(crate) mod test_guard {
    pub(crate) struct SearchPathGuard;

    impl SearchPathGuard {
        pub(crate) fn acquire() -> Self {
            Self
        }
    }

    impl Drop for SearchPathGuard {
        fn drop(&mut self) {
            super::set_search_path("");
        }
    }

    #[test]
    fn a_failed_scope_restores_the_empty_search_path() {
        let outcome = std::panic::catch_unwind(|| {
            let _guard = SearchPathGuard::acquire();
            super::set_search_path("a-folder-that-is-not-searched");
            panic!("an assertion failed inside the guarded scope");
        });
        assert!(outcome.is_err());
        let _guard = SearchPathGuard::acquire();
        assert!(super::search_path().is_empty(), "the path is restored after the failure");
    }

    /// A test's folder and its loaded patterns are seen only by the test thread that set them:
    /// a HATCH on another test thread never reads a folder another test is about to delete.
    #[test]
    fn a_custom_catalog_loaded_on_one_thread_is_not_seen_by_another() {
        let _guard = SearchPathGuard::acquire();
        let folder = std::env::temp_dir().join(format!("hatch-isolation-{}", std::process::id()));
        std::fs::create_dir_all(&folder).expect("scratch folder");
        std::fs::write(
            folder.join("ISOTHREAD.pat"),
            "*ISOTHREAD,one line\n0, 0,0, 0,5, 0\n",
        )
        .expect("write");
        super::set_search_path(&folder.display().to_string());
        let mine = super::custom_catalog();
        assert!(
            mine.entries.iter().any(|entry| entry.name == "ISOTHREAD"),
            "this thread reads its own folder"
        );
        let elsewhere = std::thread::spawn(|| super::custom_catalog().entries.len())
            .join()
            .expect("the other thread finishes");
        assert_eq!(elsewhere, 0, "another test thread sees no custom patterns");
        let _ = std::fs::remove_dir_all(&folder);
    }
}

#[cfg(test)]
mod alias_tests {
    use super::*;

    #[test]
    fn the_acad_iso_spelling_finds_the_same_built_in_pattern() {
        assert!(find_builtin("ACAD_ISO02W100").is_some());
        assert!(find_builtin("acad_iso15w100").is_some(), "case does not matter");
        assert!(find_builtin("ACAD_ISO16W100").is_none(), "no such ISO pattern");
        assert!(is_same_pattern("ACAD_ISO02W100", "ISO02W100"));
        assert!(!is_same_pattern("ACAD_ISO02W100", "ISO03W100"));
    }

    #[test]
    fn only_the_iso_family_takes_the_acad_prefix() {
        assert!(find_builtin("ACAD_ANSI31").is_none(), "AutoCAD has no ACAD_ANSI31");
        assert!(find_builtin("ANSI31").is_some());
    }

    #[test]
    fn a_resolved_alias_keeps_the_name_it_was_given() {
        let owned = resolve_builtin("ACAD_ISO03W100").expect("found");
        assert_eq!(owned.name, "ACAD_ISO03W100");
        let plain = resolve_builtin("iso03w100").expect("found");
        assert_eq!(plain.name, "ISO03W100", "a plain name keeps the catalog spelling");
        assert!(matches!(owned.gpu, HatchPattern::Pattern(_)));
    }
}
