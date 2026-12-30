// Community font repository — detect missing SHX fonts and fetch them from
// the project's `fonts/` folder on GitHub.
//
// DWG files reference SHX fonts by bare name (`vnarial.shx`, `romans.shx`, …).
// When the file doesn't resolve on disk the renderer substitutes an embedded
// LFF stroke font, which mangles drawings authored with fonts it cannot stand
// in for. This module detects those references and downloads the real files
// from the community folder, where anyone can contribute (see
// `fonts/README.md` in the repository root).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, RwLock};

use codec::CadDocument;

use super::shx_bundle;

/// Key prefix of a font embedded in the executable: `bundled:<canonical file
/// name>`. Every other font key is an on-disk path (see `scene::text::shx`).
pub const BUNDLED_FONT_PREFIX: &str = "bundled:";

/// The substitute AutoCAD uses for a missing SHX font (system variable FONTALT).
pub const DEFAULT_FONT_ALT: &str = "simplex.shx";

/// Folders from Options > Files > Support File Search Path, in order.
/// Process-wide like the hatch pattern search path, which the same settings
/// restore on startup.
static SUPPORT_PATH: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());

/// FONTALT, empty for the default.
static FONT_ALT: RwLock<String> = RwLock::new(String::new());

/// Replacement files picked in the Missing SHX Files dialog, by font key. Kept
/// for the session only, as AutoCAD does.
static REPLACEMENTS: RwLock<BTreeMap<String, PathBuf>> = RwLock::new(BTreeMap::new());

/// Bumped whenever a font search could answer differently: the support path,
/// the replacements, or the fonts folder. A memoized search from an older
/// generation is ignored.
static FONT_GENERATION: AtomicU64 = AtomicU64::new(0);

/// `find_shx_font` results by (font file, drawing folder), valid for one
/// [`FONT_GENERATION`]. A text style is resolved for every TEXT entity on each
/// regeneration, so a missing font would otherwise list the folders each time.
static SEARCH_MEMO: Mutex<BTreeMap<(String, Option<PathBuf>), (u64, Option<String>)>> =
    Mutex::new(BTreeMap::new());

fn bump_font_generation() {
    FONT_GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// The current font-folder generation. A result found by a search of an older
/// generation is stale.
pub(crate) fn font_generation() -> u64 {
    FONT_GENERATION.load(Ordering::Relaxed)
}

/// The community folder's GitHub contents API (lists name + download URL).
#[cfg(not(target_arch = "wasm32"))]
const REPO_API_URL: &str =
    "https://api.github.com/repos/HakanSeven12/OpenCADStudio/contents/fonts";
#[cfg(not(target_arch = "wasm32"))]
const MAX_FONT_BYTES: u64 = 16 * 1024 * 1024;

/// Local store for fonts downloaded from the community repository. Text
/// resolution searches here after the drawing folder.
#[cfg(not(target_arch = "wasm32"))]
pub fn fonts_dir() -> Option<PathBuf> {
    crate::config::config_dir().map(|dir| dir.join("fonts"))
}

/// Web builds have no filesystem to cache fonts into.
#[cfg(target_arch = "wasm32")]
pub fn fonts_dir() -> Option<PathBuf> {
    None
}

/// Where missing fonts are fetched from. The community repository is the
/// default; a custom source is any HTTP folder - a company file server, a
/// private GitHub repo's raw folder - where each font lives as
/// `{base}/{file_name}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FontSource {
    Community,
    Custom(String),
}

/// Stable key for comparing bare font names without path or case differences.
pub fn font_key(name: &str) -> String {
    name.rsplit(['/', '\\'])
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_lowercase()
}

impl FontSource {
    /// Empty / whitespace input selects the community repository.
    pub fn from_url(url: &str) -> Self {
        match url.trim() {
            "" => FontSource::Community,
            trimmed => FontSource::Custom(trimmed.trim_end_matches('/').to_string()),
        }
    }
}

/// Whether fonts may be downloaded from `source` in this build. The community
/// repository is upstream, so it is unavailable while upstream services are
/// hidden (brand.rs); a custom folder is the user's own and is always available.
pub fn source_available(source: &FontSource, upstream_visible: bool) -> bool {
    !matches!(source, FontSource::Community) || upstream_visible
}

/// One file listed in the community folder.
#[derive(Debug, Clone, PartialEq)]
pub struct RepoFont {
    pub name: String,
    pub download_url: String,
}

/// Referenced-but-unresolvable `.shx` font files across the document's text
/// styles. Names are deduplicated case-insensitively and reduced to the bare
/// file name (`C:\Fonts\VNArial.shx` → `VNArial.shx`).
pub fn missing_shx_fonts(doc: &CadDocument) -> Vec<String> {
    let mut missing: Vec<String> = Vec::new();
    let base = doc
        .source_path
        .as_deref()
        .map(Path::new)
        .and_then(|p| p.parent());
    for style in doc.text_styles.iter() {
        // The primary font and the big font (Asian double-byte glyphs) are
        // both plain .shx files the style depends on.
        for file in [style.font_file.trim(), style.big_font_file.trim()] {
            if file.is_empty()
                || !file.to_ascii_lowercase().ends_with(".shx")
                || crate::io::linetypes::is_bundled_shape_file(file)
            {
                continue;
            }
            if find_shx_font(file, base).is_some() {
                continue;
            }
            let name = file.rsplit(['/', '\\']).next().unwrap_or(file).to_string();
            // An AutoCAD font name (romans.shx, simplex.shx, txt.shx) that TYREX
            // draws with its built-in stand-in is not missing: AutoCAD ships it.
            if crate::scene::text::lff::is_builtin(&name) {
                continue;
            }
            if !missing.iter().any(|m| m.eq_ignore_ascii_case(&name)) {
                missing.push(name);
            }
        }
    }
    missing.sort_by_key(|name| name.to_ascii_lowercase());
    missing
}

// Test-only count of folder listings (`read_dir`) the font search made on this
// thread, so a test can show that a repeated lookup lists no folder again (V1-015).
#[cfg(test)]
thread_local! {
    static FOLDER_LISTINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn folder_listings() -> usize {
    FOLDER_LISTINGS.with(|count| count.get())
}

#[cfg(test)]
fn count_folder_listing() {
    FOLDER_LISTINGS.with(|count| count.set(count.get() + 1));
}

#[cfg(not(test))]
fn count_folder_listing() {}

/// The file named `file` in `dir`: the exact name first, then any
/// case-insensitive match (drawings are not consistent about case).
fn file_in_folder(dir: &Path, file: &str) -> Option<PathBuf> {
    let direct = dir.join(file);
    if direct.is_file() {
        return Some(direct);
    }
    let lower = file.to_ascii_lowercase();
    count_folder_listing();
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|entry| entry.ok())
        .find(|entry| entry.file_name().to_string_lossy().to_ascii_lowercase() == lower)
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
}

/// A font file previously downloaded into the local fonts directory, matched
/// case-insensitively by file name.
pub fn local_font_file(name: &str) -> Option<PathBuf> {
    let file = name.rsplit(['/', '\\']).next()?;
    file_in_folder(&fonts_dir()?, file)
}

/// Sets the Support File Search Path from its text: folders separated by `;`.
pub fn set_support_path(text: &str) {
    let folders: Vec<PathBuf> = text
        .split(';')
        .map(str::trim)
        .filter(|folder| !folder.is_empty())
        .map(PathBuf::from)
        .collect();
    if let Ok(mut path) = SUPPORT_PATH.write() {
        *path = folders;
    }
    bump_font_generation();
    load_font_map_from_support_path();
}

/// The font map (`acad.fmp`): SHX font file name (bare, case-insensitive) → the
/// font that stands in for it. Read from `acad.fmp` in the Support File Search
/// Path folders, and replaced whenever that path is set.
static FONT_MAP: RwLock<BTreeMap<String, String>> = RwLock::new(BTreeMap::new());

/// Sets the font map from the text of an `acad.fmp` file: one `shx name = font`
/// per line (`=` or `,` separates them), `;` starts a comment.
pub fn set_font_map(text: &str) {
    let mut map = BTreeMap::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        let Some((shx, font)) = line.split_once(['=', ',']) else {
            continue;
        };
        let (shx, font) = (font_key(shx), font.trim().trim_matches('"').trim());
        if !shx.is_empty() && !font.is_empty() {
            map.insert(shx, font.to_string());
        }
    }
    if let Ok(mut current) = FONT_MAP.write() {
        *current = map;
    }
    bump_font_generation();
}

/// The font that replaces the SHX font `file` by the font map, if the map names one.
pub fn font_map_entry(file: &str) -> Option<String> {
    FONT_MAP.read().ok()?.get(&font_key(file)).cloned()
}

fn load_font_map_from_support_path() {
    let text = support_path()
        .iter()
        .find_map(|folder| file_in_folder(folder, "acad.fmp"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    set_font_map(&text);
}

/// The current Support File Search Path folders.
pub fn support_path() -> Vec<PathBuf> {
    SUPPORT_PATH.read().map(|path| path.clone()).unwrap_or_default()
}

/// Sets FONTALT: the font a missing SHX font is drawn with. Empty restores the
/// default.
pub fn set_font_alt(name: &str) {
    if let Ok(mut alt) = FONT_ALT.write() {
        *alt = name.trim().to_string();
    }
}

/// FONTALT's value, `simplex.shx` unless set.
pub fn font_alt() -> String {
    match FONT_ALT.read() {
        Ok(alt) if !alt.is_empty() => alt.clone(),
        _ => DEFAULT_FONT_ALT.to_string(),
    }
}

/// Uses `file` in place of every font in `names`, for this session.
pub fn set_replacement_font(names: &[String], file: &Path) {
    if let Ok(mut map) = REPLACEMENTS.write() {
        for name in names {
            map.insert(font_key(name), file.to_path_buf());
        }
    }
    bump_font_generation();
}

/// The bundled library font for a bare file name, aliases included, as its
/// font key (`bundled:<canonical name>`).
pub(crate) fn bundled_font_key(bare: &str) -> Option<String> {
    let key = font_key(bare);
    let (_, index) = shx_bundle::SHX_NAMES.iter().find(|(name, _)| *name == key)?;
    let (canonical, _) = shx_bundle::SHX_FONTS.get(*index)?;
    Some(format!("{BUNDLED_FONT_PREFIX}{canonical}"))
}

/// The bytes of a bundled font, by its canonical file name (the part of its
/// font key after `bundled:`).
pub fn bundled_font_bytes(canonical: &str) -> Option<&'static [u8]> {
    shx_bundle::SHX_FONTS
        .iter()
        .find(|(name, _)| *name == canonical)
        .map(|(_, bytes)| *bytes)
}

/// The font key of an `.shx` name a drawing references, searched the way
/// AutoCAD searches it: the drawing's folder, the Support File Search Path
/// folders, the bundled library, the downloaded fonts folder, and last the
/// replacement chosen for this session. `None` when none of them has it.
///
/// A name with a folder is looked up as stored first (when absolute), then
/// relative to the drawing, then by its file name in each place.
pub fn find_shx_font(file: &str, drawing_dir: Option<&Path>) -> Option<String> {
    let key = (file.trim().to_string(), drawing_dir.map(Path::to_path_buf));
    let generation = FONT_GENERATION.load(Ordering::Relaxed);
    if let Ok(memo) = SEARCH_MEMO.lock() {
        if let Some((seen, hit)) = memo.get(&key) {
            if *seen == generation {
                return hit.clone();
            }
        }
    }
    let found = search_shx_font(file, drawing_dir);
    if let Ok(mut memo) = SEARCH_MEMO.lock() {
        memo.insert(key, (generation, found.clone()));
    }
    found
}

fn search_shx_font(file: &str, drawing_dir: Option<&Path>) -> Option<String> {
    let file = file.trim();
    let bare = file.rsplit(['/', '\\']).next().unwrap_or(file);
    if bare.is_empty() {
        return None;
    }
    let stored = Path::new(file);
    if stored.is_absolute() && stored.is_file() {
        return Some(stored.to_string_lossy().into_owned());
    }
    if let Some(dir) = drawing_dir {
        let joined = dir.join(file);
        if joined.is_file() {
            return Some(joined.to_string_lossy().into_owned());
        }
        if let Some(path) = file_in_folder(dir, bare) {
            return Some(path.to_string_lossy().into_owned());
        }
    }
    for folder in support_path() {
        if let Some(path) = file_in_folder(&folder, bare) {
            return Some(path.to_string_lossy().into_owned());
        }
    }
    if let Some(key) = bundled_font_key(bare) {
        return Some(key);
    }
    if let Some(path) = local_font_file(bare) {
        return Some(path.to_string_lossy().into_owned());
    }
    REPLACEMENTS
        .read()
        .ok()?
        .get(&font_key(bare))
        .filter(|path| path.is_file())
        .map(|path| path.to_string_lossy().into_owned())
}

/// List the community folder through the GitHub contents API.
#[cfg(not(target_arch = "wasm32"))]
fn fetch_repo_fonts() -> Result<Vec<RepoFont>, String> {
    let agent = crate::network::agent(std::time::Duration::from_secs(15));
    let mut response = agent
        .get(REPO_API_URL)
        .header("User-Agent", concat!("OpenCADStudio/", env!("OCS_APP_VERSION")))
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| format!("Could not reach the font repository: {e}"))?;
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("Could not read the font repository listing: {e}"))?;
    parse_contents(&body)
}

/// Parse the GitHub contents-API response:
/// `[{"name":"romans.shx","download_url":"https://…"}, …]`.
#[cfg(not(target_arch = "wasm32"))]
fn parse_contents(body: &str) -> Result<Vec<RepoFont>, String> {
    let value: serde_json::Value =
        serde_json::from_str(body).map_err(|e| format!("Unexpected font listing: {e}"))?;
    let items = value
        .as_array()
        .ok_or_else(|| "Unexpected font-repository response.".to_string())?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let name = item.get("name")?.as_str()?.to_string();
            let url = item.get("download_url")?.as_str()?.to_string();
            (!name.is_empty() && !url.is_empty()).then_some(RepoFont {
                name,
                download_url: url,
            })
        })
        .collect())
}

/// Download every `missing` font that exists in the community folder into the
/// local fonts directory. Returns the (requested, saved-path) pairs that were
/// actually fetched; names absent from the repository are skipped.
#[cfg(not(target_arch = "wasm32"))]
pub fn download_fonts(
    missing: &[String],
    source: &FontSource,
) -> Result<Vec<(String, PathBuf)>, String> {
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    if !source_available(source, crate::brand::UPSTREAM_SERVICES_VISIBLE) {
        return Err(
            "Fonts are not downloaded from the community repository in this release.".to_string(),
        );
    }
    let repo = match source {
        FontSource::Community => Some(fetch_repo_fonts()?),
        FontSource::Custom(_) => None,
    };
    let dir = fonts_dir().ok_or_else(|| "Could not resolve the fonts folder.".to_string())?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not create {}: {e}", dir.display()))?;
    let saved = save_fonts(
        missing,
        &dir,
        |file| match (source, repo.as_ref()) {
            // Community: download URLs come from the listing, matched by name.
            (FontSource::Community, Some(repo)) => {
                let lower = file.to_ascii_lowercase();
                repo.iter()
                    .find(|f| f.name.to_ascii_lowercase() == lower)
                    .map(|f| f.download_url.clone())
            }
            // Custom folder: the font is simply `{base}/{file_name}`.
            (FontSource::Custom(base), _) => Some(format!("{base}/{}", percent_encode_path(file))),
            (FontSource::Community, None) => None,
        },
        fetch_font_bytes,
    );
    // The fonts folder changed: a search that missed may now hit.
    bump_font_generation();
    saved
}

/// Save each `missing` font that `url_of` locates and `fetch` returns, into
/// `dir`. Each font is attempted on its own: a font that fails does not stop the
/// others, and the saved ones are returned. A font the source does not have
/// (`fetch` gives `None`) is skipped. Only when nothing was saved and a font
/// failed is that failure returned.
#[cfg(not(target_arch = "wasm32"))]
fn save_fonts(
    missing: &[String],
    dir: &Path,
    url_of: impl Fn(&str) -> Option<String>,
    fetch: impl Fn(&str) -> Result<Option<Vec<u8>>, String>,
) -> Result<Vec<(String, PathBuf)>, String> {
    let mut saved = Vec::new();
    let mut first_error: Option<String> = None;
    for want in missing {
        let file = want.rsplit(['/', '\\']).next().unwrap_or(want);
        let Some(url) = url_of(file) else { continue };
        let result = fetch(&url).and_then(|bytes| {
            let Some(bytes) = bytes else { return Ok(None) };
            let dest = dir.join(file);
            std::fs::write(&dest, &bytes)
                .map_err(|e| format!("Could not save {}: {e}", dest.display()))?;
            Ok(Some(dest))
        });
        match result {
            Ok(Some(dest)) => saved.push((file.to_string(), dest)),
            Ok(None) => {}
            Err(error) => {
                first_error.get_or_insert(format!("Could not download {file}: {error}"));
            }
        }
    }
    match first_error {
        Some(error) if saved.is_empty() => Err(error),
        _ => Ok(saved),
    }
}

/// The bytes at `url`: `None` when the source does not have the font (a status
/// other than 200, or an empty file), `Err` on a transport failure.
#[cfg(not(target_arch = "wasm32"))]
fn fetch_font_bytes(url: &str) -> Result<Option<Vec<u8>>, String> {
    let agent = crate::network::agent(std::time::Duration::from_secs(30));
    let mut response = agent
        .get(url)
        .header("User-Agent", concat!("OpenCADStudio/", env!("OCS_APP_VERSION")))
        .call()
        .map_err(|e| e.to_string())?;
    if response.status() != 200 {
        return Ok(None);
    }
    let bytes = response
        .body_mut()
        .with_config()
        .limit(MAX_FONT_BYTES)
        .read_to_vec()
        .map_err(|e| e.to_string())?;
    Ok((!bytes.is_empty()).then_some(bytes))
}

/// The web build has no network client, and no fonts folder to save into.
#[cfg(target_arch = "wasm32")]
pub fn download_fonts(
    missing: &[String],
    _source: &FontSource,
) -> Result<Vec<(String, PathBuf)>, String> {
    if missing.is_empty() {
        return Ok(Vec::new());
    }
    Err("Downloading fonts is not available in the web app.".to_string())
}

/// Escape path characters that would break a URL (spaces and non-ASCII file
/// names are common in font sets).
#[cfg(not(target_arch = "wasm32"))]
fn percent_encode_path(file: &str) -> String {
    let mut out = String::with_capacity(file.len());
    for byte in file.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

/// The support path, FONTALT and session replacements are process-wide; a test
/// that sets them holds this lock and restores the defaults before it returns.
#[cfg(test)]
pub(crate) fn font_state_test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::text::shx;

    /// The community repository is upstream: it is unavailable while upstream
    /// services are hidden. A custom folder is the user's own and stays available.
    #[test]
    fn the_community_repository_is_unavailable_while_upstream_services_are_hidden() {
        let custom = FontSource::Custom("https://intra.example/fonts".to_string());
        assert!(!source_available(&FontSource::Community, false));
        assert!(source_available(&FontSource::Community, true));
        assert!(source_available(&custom, false));
    }

    #[test]
    fn parses_the_github_contents_listing() {
        let body = r#"[
            {"name":"romans.shx","path":"fonts/romans.shx",
             "download_url":"https://raw.githubusercontent.com/x/y/main/fonts/romans.shx","type":"file"},
            {"name":"subset","path":"fonts/subset","type":"dir"},
            {"name":"no-url.shx","path":"fonts/no-url.shx","type":"file"}
        ]"#;
        let fonts = parse_contents(body).unwrap();
        assert_eq!(fonts.len(), 1);
        assert_eq!(fonts[0].name, "romans.shx");
        assert!(fonts[0].download_url.ends_with("/fonts/romans.shx"));
    }

    #[test]
    fn custom_source_urls_are_trimmed_and_encoded() {
        assert_eq!(FontSource::from_url(""), FontSource::Community);
        assert_eq!(
            FontSource::from_url("  https://intra/fonts/  "),
            FontSource::Custom("https://intra/fonts".into())
        );
        assert_eq!(percent_encode_path("vn 30f.shx"), "vn%2030f.shx");
    }

    #[test]
    fn font_keys_are_bare_trimmed_and_case_insensitive() {
        assert_eq!(font_key(r#" C:\Fonts\ROMANS.SHX "#), "romans.shx");
        assert_eq!(font_key("folder/simplex.shx"), "simplex.shx");
    }

    #[test]
    fn rejects_a_non_listing_response() {
        assert!(parse_contents("{\"message\":\"Not Found\"}").is_err());
    }

    #[test]
    fn missing_fonts_deduplicate_by_name_case_insensitively() {
        // Two styles referencing the same missing font with different casing
        // and one whose file resolves next to the drawing must yield one hit.
        let dir = crate::test_temp::TempPath::new("ocs_font_repo_tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("exists.shx"), b"stub").unwrap();
        let mut doc = CadDocument::new();
        let mk = |name: &str, file: &str| {
            let mut style = codec::TextStyle::new(name);
            style.font_file = file.into();
            style
        };
        let _ = doc.text_styles.add(mk("A", "MISSING1.shx"));
        let _ = doc.text_styles.add(mk("B", "missing1.SHX"));
        let _ = doc.text_styles.add(mk("C", "exists.shx"));
        doc.source_path = Some(dir.join("drawing.dwg").to_string_lossy().into_owned());
        let missing = missing_shx_fonts(&doc);
        assert_eq!(missing, vec!["MISSING1.shx".to_string()]);
        let _ = std::fs::remove_file(dir.join("exists.shx"));
    }

    fn temp_folder(name: &str) -> crate::test_temp::TempPath {
        let dir = crate::test_temp::TempPath::new(&format!("ocs_font_search_tests-{name}"));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn bundled_library_resolves_each_name_to_its_one_embedded_font() {
        // xarab.shx and a-rb.shx are the same font; both resolve to the single
        // embedded copy, whatever the case of the name or the folder it has.
        assert_eq!(
            find_shx_font("xarab.shx", None).as_deref(),
            Some("bundled:a-rb.shx")
        );
        assert_eq!(
            find_shx_font(r"C:\Fonts\XARAB.SHX", None).as_deref(),
            Some("bundled:a-rb.shx")
        );
        let bytes = bundled_font_bytes("a-rb.shx").expect("embedded font bytes");
        assert!(bytes.starts_with(b"AutoCAD-86 shapes 1.0"));
        assert!(shx::is_font_key("bundled:a-rb.shx"));
        assert_eq!(find_shx_font("t6fn-no-such-font.shx", None), None);
    }

    #[test]
    fn search_order_is_drawing_folder_then_support_path_then_bundle() {
        let _guard = font_state_test_lock();
        let drawing = temp_folder("order-drawing");
        let support = temp_folder("order-support");
        std::fs::write(support.join("t6fn-order.shx"), b"support").unwrap();
        std::fs::write(drawing.join("t6fn-order.shx"), b"drawing").unwrap();
        std::fs::write(support.join("t6fn-support-only.shx"), b"support").unwrap();
        set_support_path(&support.to_string_lossy());
        let drawing_hit = find_shx_font("t6fn-order.shx", Some(&drawing));
        let support_hit = find_shx_font("t6fn-support-only.shx", Some(&drawing));
        set_support_path("");
        assert_eq!(
            drawing_hit.as_deref().map(Path::new),
            Some(drawing.join("t6fn-order.shx").as_path()),
            "the drawing's folder comes before the support path"
        );
        assert_eq!(
            support_hit.as_deref().map(Path::new),
            Some(support.join("t6fn-support-only.shx").as_path()),
            "a support-path font resolves from its folder"
        );
    }

    #[test]
    fn support_path_comes_before_the_bundle() {
        let _guard = font_state_test_lock();
        let support = temp_folder("support-before-bundle");
        std::fs::write(support.join("xarab.shx"), b"support").unwrap();
        set_support_path(&support.to_string_lossy());
        let hit = find_shx_font("xarab.shx", None);
        set_support_path("");
        assert_eq!(
            hit.as_deref().map(Path::new),
            Some(support.join("xarab.shx").as_path())
        );
        assert_eq!(
            find_shx_font("xarab.shx", None).as_deref(),
            Some("bundled:a-rb.shx"),
            "without the support folder the bundled font answers again"
        );
    }

    #[test]
    fn replacement_font_is_used_for_the_session_and_clears_the_missing_name() {
        let _guard = font_state_test_lock();
        let folder = temp_folder("replacement");
        let picked = folder.join("picked.shx");
        std::fs::write(&picked, b"picked").unwrap();
        let mut doc = CadDocument::new();
        let mut style = codec::TextStyle::new("T6FN");
        style.font_file = "t6fn-replaced.shx".into();
        let _ = doc.text_styles.add(style);
        assert_eq!(missing_shx_fonts(&doc), vec!["t6fn-replaced.shx".to_string()]);
        set_replacement_font(&["t6fn-replaced.shx".to_string()], &picked);
        let hit = find_shx_font("T6FN-REPLACED.SHX", None);
        let missing = missing_shx_fonts(&doc);
        if let Ok(mut map) = REPLACEMENTS.write() {
            map.remove("t6fn-replaced.shx");
        }
        assert_eq!(hit.as_deref().map(Path::new), Some(picked.as_path()));
        assert!(missing.is_empty(), "a replaced font is no longer missing");
    }

    #[test]
    fn bundled_and_support_fonts_are_not_reported_missing() {
        let _guard = font_state_test_lock();
        let support = temp_folder("not-missing");
        std::fs::write(support.join("t6fn-in-support.shx"), b"support").unwrap();
        set_support_path(&support.to_string_lossy());
        let mut doc = CadDocument::new();
        let mk = |name: &str, file: &str| {
            let mut style = codec::TextStyle::new(name);
            style.font_file = file.into();
            style
        };
        let _ = doc.text_styles.add(mk("A", "xarab.shx"));
        let _ = doc.text_styles.add(mk("B", "t6fn-in-support.shx"));
        let _ = doc.text_styles.add(mk("C", "t6fn-not-anywhere.shx"));
        let missing = missing_shx_fonts(&doc);
        set_support_path("");
        assert_eq!(missing, vec!["t6fn-not-anywhere.shx".to_string()]);
    }

    #[test]
    fn autodesk_fonts_with_a_built_in_stand_in_are_not_reported_missing() {
        // romans.shx, simplex.shx and txt.shx are AutoCAD's own fonts; TYREX draws
        // each with its stand-in, so none is missing. A name nothing answers to is.
        let _guard = font_state_test_lock();
        let mut doc = CadDocument::new();
        let mk = |name: &str, file: &str| {
            let mut style = codec::TextStyle::new(name);
            style.font_file = file.into();
            style
        };
        let _ = doc.text_styles.add(mk("A", "romans.shx"));
        let _ = doc.text_styles.add(mk("B", "SIMPLEX.SHX"));
        let _ = doc.text_styles.add(mk("C", "txt.shx"));
        let _ = doc.text_styles.add(mk("D", "t6fn-truly-missing.shx"));
        assert_eq!(
            missing_shx_fonts(&doc),
            vec!["t6fn-truly-missing.shx".to_string()]
        );
    }

    #[test]
    fn a_missing_font_found_after_the_support_path_gains_it() {
        // The miss is memoized, so the search must be invalidated when the
        // support path changes, or the file added to it would stay missing.
        let _guard = font_state_test_lock();
        let drawing = temp_folder("memo-drawing");
        let support = temp_folder("memo-support");
        assert_eq!(find_shx_font("t6fn-memo.shx", Some(&drawing)), None);
        assert_eq!(find_shx_font("t6fn-memo.shx", Some(&drawing)), None, "a repeat miss");
        std::fs::write(support.join("t6fn-memo.shx"), b"support").unwrap();
        set_support_path(&support.to_string_lossy());
        let hit = find_shx_font("t6fn-memo.shx", Some(&drawing));
        set_support_path("");
        assert_eq!(
            hit.as_deref().map(Path::new),
            Some(support.join("t6fn-memo.shx").as_path())
        );
    }

    #[test]
    fn font_map_names_a_stand_in_for_an_shx_font() {
        let _guard = font_state_test_lock();
        set_font_map("; company map\nvnarial.shx = Arial\nromant.shx, Times New Roman ; note\nbroken line\n");
        assert_eq!(font_map_entry("VNARIAL.SHX").as_deref(), Some("Arial"));
        assert_eq!(font_map_entry(r"C:\fonts\romant.shx").as_deref(), Some("Times New Roman"));
        assert_eq!(font_map_entry("simplex.shx"), None);
        set_font_map("");
        assert_eq!(font_map_entry("vnarial.shx"), None);
    }

    #[test]
    fn a_failing_font_does_not_stop_the_others() {
        let dir = temp_folder("save-fonts");
        let missing = vec!["bad.shx".to_string(), "good.shx".to_string()];
        let url = |file: &str| Some(format!("https://fonts.example/{file}"));
        let fetch = |u: &str| {
            if u.ends_with("bad.shx") {
                Err("timeout".to_string())
            } else {
                Ok(Some(b"font".to_vec()))
            }
        };
        let saved = save_fonts(&missing, &dir, url, fetch).expect("the good font saved");
        assert_eq!(saved.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["good.shx"]);
        assert!(dir.join("good.shx").is_file());
        // Nothing saved, and a font failed: the failure is the result.
        let err = save_fonts(&missing[..1], &dir, url, fetch).unwrap_err();
        assert!(err.contains("bad.shx") && err.contains("timeout"), "{err}");
    }

    #[test]
    fn font_alt_defaults_to_simplex_and_is_set_by_name() {
        let _guard = font_state_test_lock();
        assert_eq!(font_alt(), "simplex.shx");
        set_font_alt("  xarab.shx ");
        assert_eq!(font_alt(), "xarab.shx");
        set_font_alt("");
        assert_eq!(font_alt(), DEFAULT_FONT_ALT);
    }
}
