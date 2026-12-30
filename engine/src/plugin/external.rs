//! Phase-2 external plugin discovery.
//!
//! Scans the per-user plugins directory for installed add-on packages and
//! reads their `plugin.toml` so the host can list them and gate them on the
//! API version — *before* any native code is loaded. Actually loading the
//! `cdylib` is a separate step; this module only inspects what is on disk.
//!
//! Layout (mirrors the spec in `docs/plugin-architecture.md`):
//! ```text
//! <config>/OpenCADStudio/plugins/
//!   <plugin-id>/
//!     plugin.toml
//!     <lib<name>.so | .dll | .dylib>
//! ```

#![cfg_attr(target_arch = "wasm32", allow(dead_code))]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// One entry in the curated plugin registry (`plugins/registry.json`).
#[derive(Debug, Clone)]
pub struct RegistryEntry {
    pub repo: String,
    pub name: String,
    pub description: String,
}

/// Installable release metadata shown by the marketplace before download.
#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag: String,
    pub api_version: u32,
    /// Full `opencadcodec` git source used by the release.
    pub acadrust_source: Option<String>,
    /// Whether `[opencad]` declares `acadrust_source`.
    pub acadrust_declared: bool,
    /// Whether the release matches this host.
    pub acadrust_compatible: bool,
    /// Full `rustc --version` output used by the release.
    pub rustc_version: Option<String>,
    /// Whether `[opencad]` declares `rustc_version`.
    pub rustc_declared: bool,
    /// Whether the release's rustc matches this host.
    pub rustc_compatible: bool,
}

/// An add-on package found on disk (not necessarily loaded or compatible).
#[derive(Debug, Clone)]
pub struct ExternalPlugin {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    /// GitHub source in `owner/repo` form. New marketplace installs persist
    /// this beside the manifest so their README remains discoverable even when
    /// an older `plugin.toml` does not declare `repository`.
    pub repository: Option<String>,
    pub api_version: u32,
    /// Full `opencadcodec` git source used by the plugin.
    pub acadrust_source: Option<String>,
    /// Whether `[opencad]` declares `acadrust_source`.
    pub acadrust_declared: bool,
    /// Full `rustc --version` output used by the plugin.
    pub rustc_version: Option<String>,
    /// Whether `[opencad]` declares `rustc_version`.
    pub rustc_declared: bool,
    pub ribbon_order: i32,
    pub command_prefixes: Vec<String>,
    /// The package directory under the plugins folder.
    pub dir: PathBuf,
    /// True when the package ships inside the application rather than the
    /// per-user plugin directory.
    pub bundled: bool,
    /// Whether a native library for this platform sits beside `plugin.toml`.
    pub lib_present: bool,
}

impl ExternalPlugin {
    /// True when the package's API version is supported by this host.
    pub fn api_compatible(&self) -> bool {
        ocs_plugin_api::manifest::host_accepts_plugin_version(self.api_version)
    }

    /// Returns whether the package's dependency fingerprint matches the host.
    pub fn acadrust_compatible(&self) -> bool {
        acadrust_source_compatible(
            self.api_version,
            self.acadrust_declared,
            self.acadrust_source.as_deref(),
        )
    }

    /// Returns whether the package's rustc matches the host.
    pub fn rustc_compatible(&self) -> bool {
        if !ocs_plugin_api::version_info::uses_acadrust_gate(self.api_version) {
            return true;
        }
        match self.rustc_version.as_deref() {
            None | Some("") => false,
            Some(version) => ocs_plugin_api::version_info::rustc_versions_compatible(
                version,
                ocs_plugin_api::version_info::host_rustc_version(),
            ),
        }
    }

    /// Returns whether the package can be loaded.
    #[allow(dead_code)] // plugin-host surface (issue #100); not yet wired
    pub fn loadable(&self) -> bool {
        self.api_compatible()
            && self.acadrust_compatible()
            && self.rustc_compatible()
            && self.lib_present
    }
}

pub(crate) fn acadrust_source_compatible(
    api_version: u32,
    declared: bool,
    source: Option<&str>,
) -> bool {
    !ocs_plugin_api::version_info::uses_acadrust_gate(api_version)
        || declared
            && source.is_some_and(|source| {
                !source.is_empty()
                    && ocs_plugin_api::version_info::acadrust_sources_compatible(
                        source,
                        ocs_plugin_api::version_info::host_acadrust_source(),
                    )
            })
}

/// `<config>/OpenCADStudio/plugins`, matching the settings/recent-files store.
/// Overridable via `OCS_PLUGINS_DIR` for tests.
pub fn plugins_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OCS_PLUGINS_DIR") {
        return Some(PathBuf::from(p));
    }
    let base: PathBuf = if cfg!(target_os = "windows") {
        std::env::var_os("APPDATA").map(PathBuf::from)?
    } else if cfg!(target_os = "macos") {
        let home = std::env::var_os("HOME")?;
        let mut p = PathBuf::from(home);
        p.push("Library");
        p.push("Application Support");
        p
    } else if let Some(d) = std::env::var_os("XDG_CONFIG_HOME") {
        PathBuf::from(d)
    } else {
        let home = std::env::var_os("HOME")?;
        let mut p = PathBuf::from(home);
        p.push(".config");
        p
    };
    let mut p = base;
    p.push("OpenCADStudio");
    p.push("plugins");
    Some(p)
}

/// Read-only plugins shipped with the application. The environment override
/// makes development and packaging tests independent of a particular bundle
/// layout.
pub fn bundled_plugins_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("OCS_BUNDLED_PLUGINS_DIR") {
        return Some(PathBuf::from(p));
    }
    let exe = std::env::current_exe().ok()?;
    #[cfg(target_os = "macos")]
    {
        return Some(exe.parent()?.parent()?.join("Resources").join("plugins"));
    }
    #[cfg(not(target_os = "macos"))]
    {
        Some(exe.parent()?.join("plugins"))
    }
}

/// Delete an installed package's folder. It stays loaded for the current
/// session (the library is resident); the removal takes effect on next start.
#[cfg(not(target_arch = "wasm32"))]
pub fn uninstall(id: &str) -> Result<(), String> {
    let dir = plugins_dir()
        .ok_or("cannot locate the plugins folder")?
        .join(id);
    if dir.is_dir() {
        std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// Native dynamic-library extension for the current platform (no dot).
fn lib_extension() -> &'static str {
    if cfg!(target_os = "windows") {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    }
}

/// Discover bundled and per-user packages, sorted by `ribbon_order` then id.
/// A per-user package with the same id explicitly overrides the bundled copy.
/// Missing directories are ignored.
pub fn discover() -> Vec<ExternalPlugin> {
    discover_from_roots(bundled_plugins_dir().as_deref(), plugins_dir().as_deref())
}

fn discover_from_roots(
    bundled_root: Option<&Path>,
    user_root: Option<&Path>,
) -> Vec<ExternalPlugin> {
    let mut found = BTreeMap::new();
    if let Some(root) = bundled_root {
        discover_root(root, true, &mut found);
    }
    if let Some(root) = user_root {
        discover_root(root, false, &mut found);
    }
    let mut found: Vec<_> = found.into_values().collect();
    found.sort_by(|a, b| a.ribbon_order.cmp(&b.ribbon_order).then(a.id.cmp(&b.id)));
    found
}

fn discover_root(root: &Path, bundled: bool, found: &mut BTreeMap<String, ExternalPlugin>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let toml_path = dir.join("plugin.toml");
        let Ok(text) = std::fs::read_to_string(&toml_path) else {
            continue;
        };
        if let Some(mut p) = parse_plugin_toml(&text) {
            if p.repository.is_none() {
                p.repository = std::fs::read_to_string(dir.join(SOURCE_MARK))
                    .ok()
                    .and_then(|repo| normalize_repository(&repo));
            }
            p.lib_present = lib_present_in(&dir);
            p.dir = dir;
            p.bundled = bundled;
            found.insert(p.id.clone(), p);
        }
    }
}

/// True when a file with this platform's dynamic-library extension exists in
/// `dir` (any name — the package owns its lib naming).
fn lib_present_in(dir: &std::path::Path) -> bool {
    let ext = lib_extension();
    std::fs::read_dir(dir)
        .map(|rd| {
            rd.flatten()
                .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some(ext))
        })
        .unwrap_or(false)
}

/// File beside `plugin.toml` that a marketplace install writes: the installed
/// library's file name, its SHA-256 in hex, and the release tag, one per line.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const LIBRARY_RECORD: &str = ".library";

/// Written beside plugin.toml by every marketplace install (holding the source
/// repository). A package that has it came from the marketplace; one without
/// it was copied in by hand.
pub(crate) const SOURCE_MARK: &str = ".source_repo";

/// What a marketplace install recorded beside a package's library.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibraryRecord {
    pub name: String,
    pub sha256: String,
    pub tag: String,
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn write_library_record(dir: &Path, record: &LibraryRecord) -> Result<(), String> {
    let text = format!("{}\n{}\n{}\n", record.name, record.sha256, record.tag);
    std::fs::write(dir.join(LIBRARY_RECORD), text).map_err(|e| e.to_string())
}

/// `Ok(None)` when the package has no record (installed before records existed,
/// or copied in by hand). A record that does not parse is an error.
#[cfg(not(target_arch = "wasm32"))]
fn read_library_record(dir: &Path) -> Result<Option<LibraryRecord>, String> {
    let text = match std::fs::read_to_string(dir.join(LIBRARY_RECORD)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read the library record: {e}")),
    };
    let mut lines = text.lines().map(str::trim);
    let name = lines.next().unwrap_or_default();
    let sha256 = lines.next().unwrap_or_default();
    let tag = lines.next().unwrap_or_default();
    let digest_ok = sha256.len() == 64 && sha256.bytes().all(|b| b.is_ascii_hexdigit());
    if safe_library_name(name).is_err() || !digest_ok {
        return Err(
            "the library record beside plugin.toml is damaged; reinstall the plugin".to_string(),
        );
    }
    Ok(Some(LibraryRecord {
        name: name.to_string(),
        sha256: sha256.to_ascii_lowercase(),
        tag: tag.to_string(),
    }))
}

/// The native library a package loads. A marketplace install names it in the
/// record, and the file must still match the digest recorded then. Without a
/// record the package's one library is used; several libraries with no record
/// name no library, so one is never picked by directory order. A package a
/// marketplace install marked with `SOURCE_MARK` but whose record is gone has
/// no digest to check, so it is refused.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn installed_library(dir: &Path) -> Result<PathBuf, String> {
    // Every refusal names the plugin, so the load error says which one to reinstall.
    let package = dir
        .file_name()
        .map_or_else(|| dir.display().to_string(), |name| name.to_string_lossy().into_owned());
    let Some(record) = read_library_record(dir).map_err(|e| format!("{package}: {e}"))? else {
        if dir.join(SOURCE_MARK).is_file() {
            return Err(format!(
                "{package}: installed from the marketplace, but its library record is missing, so the library cannot be verified; reinstall {package}"
            ));
        }
        return single_library(dir);
    };
    let path = dir.join(&record.name);
    let bytes = std::fs::read(&path).map_err(|_| {
        format!(
            "{package}: installed library {} is missing; reinstall {package}",
            record.name
        )
    })?;
    use sha2::Digest;
    let digest = sha2::Sha256::digest(&bytes);
    if format!("{digest:x}") != record.sha256 {
        return Err(format!(
            "{package}: library {} does not match the digest recorded at install; reinstall {package}",
            record.name
        ));
    }
    Ok(path)
}

#[cfg(not(target_arch = "wasm32"))]
fn single_library(dir: &Path) -> Result<PathBuf, String> {
    let ext = lib_extension();
    let mut libs: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some(ext))
        .collect();
    match libs.len() {
        0 => Err("no native library in package".to_string()),
        1 => Ok(libs.remove(0)),
        _ => Err(
            "several native libraries in package and no install record names the one to load"
                .to_string(),
        ),
    }
}

/// A package id names one folder under the plugins folder. It is 1 to 64 ASCII
/// letters, digits, `.`, `-` or `_`, with no leading or trailing dot, so it
/// cannot be a path, a drive prefix or a dot segment that leads out of the
/// folder. Anything else is refused before a marketplace install writes.
pub(crate) fn safe_package_id(id: &str) -> Result<(), String> {
    let plain = !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
        && !id.starts_with('.')
        && !id.ends_with('.');
    if plain {
        Ok(())
    } else {
        Err(format!(
            "plugin id {id:?} is not a safe folder name (1 to 64 letters, digits, '.', '-' or '_'; no leading or trailing dot)"
        ))
    }
}

/// A library file name is a bare file name in the package folder: no path
/// separators, no drive prefix, not `.` or `..`.
pub(crate) fn safe_library_name(name: &str) -> Result<(), String> {
    let mut parts = std::path::Path::new(name).components();
    let bare = matches!(parts.next(), Some(std::path::Component::Normal(_)))
        && parts.next().is_none()
        && !name.contains(['/', '\\']);
    if bare {
        Ok(())
    } else {
        Err(format!("library file name {name:?} is not a bare file name"))
    }
}

/// Minimal `plugin.toml` reader for the documented `[plugin]` / `[opencad]`
/// keys. Deliberately small (string / integer / string-array values) so the
/// host doesn't pull in a full TOML parser for a fixed, host-defined schema.
/// Returns `None` when the required `id` is missing. `dir` / `lib_present` are
/// filled in by the caller.
pub(crate) fn parse_plugin_toml(text: &str) -> Option<ExternalPlugin> {
    let mut id = None;
    let mut name = String::new();
    let mut version = String::new();
    let mut description = String::new();
    let mut repository = None;
    let mut api_version: u32 = 0;
    let mut acadrust_source: Option<String> = None;
    let mut acadrust_declared = false;
    let mut rustc_version: Option<String> = None;
    let mut rustc_declared = false;
    let mut ribbon_order: i32 = 0;
    let mut command_prefixes: Vec<String> = Vec::new();
    let mut section = None;

    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(header) = line.strip_prefix('[') {
            section = header
                .find(']')
                .map(|end| header[..end].trim());
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "id" => id = Some(unquote(value)),
            "name" => name = unquote(value),
            "version" => version = unquote(value),
            "description" => description = unquote(value),
            "repository" => repository = normalize_repository(&unquote(value)),
            "api_version" => api_version = value.parse().unwrap_or(0),
            "acadrust_source" if section == Some("opencad") => {
                acadrust_declared = true;
                let v = unquote(value);
                acadrust_source = if v.is_empty() { None } else { Some(v) };
            }
            "rustc_version" if section == Some("opencad") => {
                rustc_declared = true;
                let v = unquote(value);
                rustc_version = if v.is_empty() { None } else { Some(v) };
            }
            "ribbon_order" => ribbon_order = value.parse().unwrap_or(0),
            "command_prefixes" => command_prefixes = parse_string_array(value),
            _ => {}
        }
    }

    Some(ExternalPlugin {
        id: id?,
        name,
        version,
        description,
        repository,
        api_version,
        acadrust_source,
        acadrust_declared,
        rustc_version,
        rustc_declared,
        ribbon_order,
        command_prefixes,
        dir: PathBuf::new(),
        bundled: false,
        lib_present: false,
    })
}

/// Convert a plugin source URL or shorthand to the marketplace's canonical
/// `owner/repo` form.
pub(crate) fn normalize_repository(value: &str) -> Option<String> {
    let repo = value
        .trim()
        .trim_start_matches("https://github.com/")
        .trim_start_matches("http://github.com/")
        .trim_end_matches('/')
        .trim_end_matches(".git");
    let mut parts = repo.split('/');
    let (Some(owner), Some(name), None) = (parts.next(), parts.next(), parts.next()) else {
        return None;
    };
    if owner.is_empty() || name.is_empty() {
        None
    } else {
        Some(format!("{owner}/{name}"))
    }
}

/// Strip surrounding single or double quotes from a TOML scalar.
fn unquote(s: &str) -> String {
    let s = s.trim();
    let bytes = s.as_bytes();
    if bytes.len() >= 2
        && (bytes[0] == b'"' || bytes[0] == b'\'')
        && bytes[bytes.len() - 1] == bytes[0]
    {
        s[1..s.len() - 1].to_string()
    } else {
        s.to_string()
    }
}

/// Parse `["a", "b"]` into `["a", "b"]`. Tolerant of spacing and missing
/// brackets; ignores empty entries.
fn parse_string_array(s: &str) -> Vec<String> {
    s.trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .map(unquote)
        .filter(|e| !e.is_empty())
        .collect()
}

// ── Runtime loading (desktop only) ──────────────────────────────────────────

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use loader::{shutdown_plugins, with_manager};

#[cfg(all(not(target_arch = "wasm32"), not(test)))]
pub(crate) use loader::{load_at_startup, loaded_ids};

#[cfg(not(target_arch = "wasm32"))]
pub(crate) use loader::remove_plugin;

#[cfg(not(target_arch = "wasm32"))]
#[cfg_attr(test, allow(dead_code))]
mod loader {
    use crate::plugin::v4_support;
    use ocs_plugin_api::process::PluginManager;
    use std::cell::RefCell;

    // Process-wide plugin manager. Drop kills every runner process asynchronously
    // so host shutdown is never delayed by a plugin.
    thread_local! {
        static MANAGER: RefCell<Option<PluginManager>> = const { RefCell::new(None) };
    }

    /// Discover packages and spawn every API-compatible one as a separate
    /// process. Call once at startup. Returns per-id results so the host can
    /// report load failures.
    pub(crate) fn load_at_startup(
        app: &mut crate::app::OpenCADStudio,
    ) -> Vec<(String, Result<(), String>)> {
        let discovered = super::discover();
        let mut manager = PluginManager::new();
        manager.set_notification_handler(v4_support::notification_handler());
        let mut out = Vec::new();
        for d in &discovered {
            if !d.api_compatible() {
                continue;
            }
            if !d.lib_present {
                continue;
            }
            if ocs_plugin_api::version_info::uses_acadrust_gate(d.api_version)
                && d.acadrust_declared
                && d.acadrust_source.is_none()
            {
                eprintln!(
                    "[plugin] {} declares opencadcodec metadata but has no fingerprint; cannot verify compatibility",
                    d.id
                );
            }
            if !d.acadrust_compatible() {
                let host_src = ocs_plugin_api::version_info::host_acadrust_source();
                let plugin_hash = d
                    .acadrust_source
                    .as_deref()
                    .and_then(ocs_plugin_api::version_info::acadrust_source_hash)
                    .unwrap_or("unknown");
                let host_hash = ocs_plugin_api::version_info::acadrust_source_hash(host_src)
                    .unwrap_or("unknown");
                out.push((
                    d.id.clone(),
                    Err(format!(
                        "Plugin built for opencadcodec @{plugin_hash}, but this host uses @{host_hash}"
                    )),
                ));
                continue;
            }
            if !d.rustc_compatible() {
                let host_rustc = ocs_plugin_api::version_info::host_rustc_version();
                let plugin_rustc = d.rustc_version.as_deref().unwrap_or("unknown");
                out.push((
                    d.id.clone(),
                    Err(format!(
                        "Plugin built with {plugin_rustc}, host requires {host_rustc} - rebuild required"
                    )),
                ));
                continue;
            }
            let path = match super::installed_library(&d.dir) {
                Ok(path) => path,
                Err(message) => {
                    out.push((d.id.clone(), Err(message)));
                    continue;
                }
            };
            let mut host = crate::app::plugin_host::HostSession::new(app, 0);
            match manager.load(&path, &mut host) {
                Ok(id) => out.push((id, Ok(()))),
                Err(e) => out.push((d.id.clone(), Err(e.to_string()))),
            }
        }
        MANAGER.with(|m| *m.borrow_mut() = Some(manager));
        out
    }

    /// Ids of the plugins currently loaded in the process store.
    pub fn loaded_ids() -> Vec<String> {
        MANAGER.with(|m| m.borrow().as_ref().map(|mgr| mgr.ids()).unwrap_or_default())
    }

    /// Run `f` with a reference to the loaded plugin manager.
    pub fn with_manager<R>(f: impl FnOnce(&PluginManager) -> R) -> R {
        MANAGER.with(|m| {
            let guard = m.borrow();
            if let Some(manager) = guard.as_ref() {
                return f(manager);
            }
            drop(guard);
            let empty = PluginManager::new();
            f(&empty)
        })
    }

    /// Eagerly shut down all plugin runner processes.
    pub fn shutdown_plugins() {
        MANAGER.with(|m| {
            if let Some(mut manager) = m.borrow_mut().take() {
                manager.shutdown_all();
            }
        });
    }

    /// Shut down the loaded plugin with `id` and remove it from the manager so
    /// its files can be deleted on Windows. Returns true if the plugin was
    /// loaded and has been removed.
    pub fn remove_plugin(id: &str) -> bool {
        MANAGER.with(|m| {
            if let Some(manager) = m.borrow_mut().as_mut() {
                if manager.ids().iter().any(|loaded| loaded == id) {
                    manager.remove(id)
                } else {
                    true
                }
            } else {
                true
            }
        })
    }

}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::plugin::v4_support;

    /// Sets one environment variable for a test. The drop puts the previous
    /// value back (or removes the variable), also when an assertion fails.
    struct EnvVarGuard {
        name: &'static str,
        previous: Option<std::ffi::OsString>,
    }

    impl EnvVarGuard {
        fn set(name: &'static str, value: &std::ffi::OsStr) -> Self {
            let previous = std::env::var_os(name);
            std::env::set_var(name, value);
            Self { name, previous }
        }
    }

    impl Drop for EnvVarGuard {
        fn drop(&mut self) {
            match &self.previous {
                Some(value) => std::env::set_var(self.name, value),
                None => std::env::remove_var(self.name),
            }
        }
    }

    #[test]
    fn env_var_guard_restores_the_previous_value_after_a_failed_assertion() {
        const NAME: &str = "OCS_TEST_ENV_GUARD_PROBE";
        std::env::set_var(NAME, "before");
        let outcome = std::panic::catch_unwind(|| {
            let _guard = EnvVarGuard::set(NAME, std::ffi::OsStr::new("during"));
            assert_eq!(std::env::var(NAME).ok().as_deref(), Some("during"));
            panic!("an assertion failed inside the guarded scope");
        });
        assert!(outcome.is_err());
        assert_eq!(std::env::var(NAME).ok().as_deref(), Some("before"));
        std::env::remove_var(NAME);

        let outcome = std::panic::catch_unwind(|| {
            let _guard = EnvVarGuard::set(NAME, std::ffi::OsStr::new("during"));
            panic!("an unset variable is removed again");
        });
        assert!(outcome.is_err());
        assert!(std::env::var_os(NAME).is_none());
    }

    fn hex_digest(bytes: &[u8]) -> String {
        use sha2::Digest;
        format!("{:x}", sha2::Sha256::digest(bytes))
    }

    fn scratch_package(tag: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("ocs_ext_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The record names the library a package loads, even beside another one.
    /// With no record, one library is loaded and several are refused.
    #[test]
    fn the_recorded_library_is_loaded_and_unrecorded_choices_are_refused() {
        let dir = scratch_package("pick");
        std::fs::write(dir.join("a.dll"), b"A").unwrap();
        std::fs::write(dir.join("b.dll"), b"B").unwrap();
        let err = installed_library(&dir).unwrap_err();
        assert!(err.contains("several"), "{err}");

        let record = LibraryRecord {
            name: "b.dll".into(),
            sha256: hex_digest(b"B"),
            tag: "v1".into(),
        };
        write_library_record(&dir, &record).unwrap();
        assert_eq!(installed_library(&dir).unwrap(), dir.join("b.dll"));

        std::fs::remove_file(dir.join(LIBRARY_RECORD)).unwrap();
        std::fs::remove_file(dir.join("b.dll")).unwrap();
        assert_eq!(installed_library(&dir).unwrap(), dir.join("a.dll"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A recorded library whose bytes changed after install is refused, and a
    /// record that does not parse is refused too.
    #[test]
    fn a_library_that_no_longer_matches_its_digest_is_refused() {
        let dir = scratch_package("digest");
        std::fs::write(dir.join("p.dll"), b"BUILT").unwrap();
        let record = LibraryRecord {
            name: "p.dll".into(),
            sha256: hex_digest(b"BUILT"),
            tag: "v1".into(),
        };
        write_library_record(&dir, &record).unwrap();
        assert!(installed_library(&dir).is_ok());

        std::fs::write(dir.join("p.dll"), b"REPLACED").unwrap();
        let err = installed_library(&dir).unwrap_err();
        assert!(err.contains("digest"), "{err}");

        std::fs::write(dir.join(LIBRARY_RECORD), "p.dll\nnot-a-digest\n").unwrap();
        let err = installed_library(&dir).unwrap_err();
        assert!(err.contains("damaged"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A package a marketplace install marked (`SOURCE_MARK`) whose library
    /// record is gone has no digest to check, so it is refused. A package with
    /// no mark, copied in by hand, still loads its one library.
    #[test]
    fn a_marketplace_package_without_its_record_is_refused_and_a_hand_copy_loads() {
        let dir = scratch_package("unrecorded");
        std::fs::write(dir.join("u.dll"), b"U").unwrap();
        assert_eq!(installed_library(&dir).unwrap(), dir.join("u.dll"));

        std::fs::write(dir.join(SOURCE_MARK), "owner/repo\n").unwrap();
        let err = installed_library(&dir).unwrap_err();
        assert!(err.contains("unrecorded"), "the error names the plugin: {err}");
        assert!(err.contains("reinstall"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn api_v2_plugin_from_template_is_compatible() {
        let toml = r#"
[plugin]
id = "opencad.my_plugin"
name = "My Plugin"
version = "0.1.0"
description = "Template plugin"
repository = "https://github.com/example/opencad-my-plugin.git"

[opencad]
api_version = 3
ribbon_order = 60
command_prefixes = ["MP_"]
xdata_apps = ["MYPLUGIN_RECORD"]
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert_eq!(p.api_version, 3);
        assert_eq!(p.repository.as_deref(), Some("example/opencad-my-plugin"));
        assert!(p.command_prefixes.contains(&"MP_".to_string()));
        assert!(p.api_compatible(), "V3 plugins must be accepted by the current host");
        let v2 = parse_plugin_toml("id=\"old\"\napi_version = 2").expect("parsed");
        assert!(!v2.api_compatible(), "V2 plugins are no longer loaded");
    }

    #[test]
    fn missing_id_is_rejected() {
        assert!(parse_plugin_toml("name = \"x\"").is_none());
    }

    #[test]
    fn discovers_bundled_plugins_and_allows_a_user_override() {
        let base = std::env::temp_dir().join(format!(
            "ocs-bundled-plugin-discovery-{}",
            std::process::id()
        ));
        let bundled = base.join("bundled").join("opencad.python");
        let user = base.join("user").join("opencad.python");
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        let manifest = |version: &str| {
            format!(
                "[plugin]\nid=\"opencad.python\"\nversion=\"{version}\"\n[opencad]\napi_version=7\n"
            )
        };
        std::fs::write(bundled.join("plugin.toml"), manifest("bundled")).unwrap();
        std::fs::write(user.join("plugin.toml"), manifest("user")).unwrap();
        std::fs::write(
            bundled.join(format!("plugin.{}", lib_extension())),
            b"fixture",
        )
        .unwrap();
        std::fs::write(user.join(format!("plugin.{}", lib_extension())), b"fixture").unwrap();

        let bundled_only = discover_from_roots(Some(&base.join("bundled")), None);
        assert_eq!(bundled_only.len(), 1);
        assert!(bundled_only[0].bundled);
        assert_eq!(bundled_only[0].version, "bundled");

        let overridden = discover_from_roots(Some(&base.join("bundled")), Some(&base.join("user")));
        assert_eq!(overridden.len(), 1);
        assert!(!overridden[0].bundled);
        assert_eq!(overridden[0].version, "user");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn incompatible_api_flagged() {
        let p = parse_plugin_toml("id=\"a\"\napi_version = 9999").unwrap();
        assert!(!p.api_compatible());
        assert!(!p.loadable());
    }

    #[test]
    fn undeclared_rustc_is_incompatible() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(!p.rustc_declared);
        assert!(p.rustc_version.is_none());
        assert!(!p.rustc_compatible());
        assert!(!p.loadable());
    }

    #[test]
    fn declared_empty_rustc_version_is_incompatible() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
rustc_version = ""
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(p.rustc_declared);
        assert!(p.rustc_version.is_none());
        assert!(!p.rustc_compatible(), "declared but empty rustc is incompatible");
        assert!(!p.loadable());
    }

    #[test]
    fn rustc_version_outside_opencad_is_ignored() {
        let toml = r#"
[plugin]
id = "opencad.test"
api_version = 4
rustc_version = "rustc 1.98.0"
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(!p.rustc_declared);
        assert!(p.rustc_version.is_none());
    }

    #[test]
    fn rustc_mismatch_detected() {
        let _host = ocs_plugin_api::version_info::host_rustc_version();
        let other = "rustc 0.0.0-fake (not matching anything)";
        let toml = format!(
            r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
rustc_version = "{other}"
"#
        );
        let p = parse_plugin_toml(&toml).expect("parsed");
        assert!(p.rustc_declared);
        assert!(!p.rustc_compatible(), "mismatched rustc should be incompatible");
        assert!(!p.loadable());
    }

    #[test]
    fn rustc_match_detected() {
        let host = ocs_plugin_api::version_info::host_rustc_version();
        let toml = format!(
            r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
rustc_version = "{host}"
"#
        );
        let p = parse_plugin_toml(&toml).expect("parsed");
        assert!(p.rustc_declared);
        assert!(p.rustc_compatible(), "matching rustc should be compatible");
    }

    #[test]
    fn rustc_gate_only_applies_to_api_v4_and_newer() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 3

[opencad]
rustc_version = "rustc 0.0.0-fake"
"#;
        let mut p = parse_plugin_toml(toml).expect("parsed");
        p.lib_present = true;
        assert!(p.rustc_declared);
        assert!(
            p.rustc_compatible(),
            "API v3 plugin should bypass rustc gate"
        );
        assert!(p.loadable());
    }

    #[test]
    fn undeclared_acadrust_is_incompatible_for_gated_api() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(!p.acadrust_declared);
        assert!(p.acadrust_source.is_none());
        assert!(!p.acadrust_compatible());
        assert!(!p.loadable());
    }

    #[test]
    fn declared_empty_acadrust_source_is_incompatible() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
acadrust_source = ""
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(p.acadrust_declared);
        assert!(p.acadrust_source.is_none());
        assert!(!p.acadrust_compatible(), "declared but empty source is incompatible");
        assert!(!p.loadable());
    }

    #[test]
    fn acadrust_source_outside_opencad_is_ignored() {
        let toml = r#"
[plugin]
id = "opencad.test"
api_version = 4
acadrust_source = "0123456789012345678901234567890123456789"
"#;
        let p = parse_plugin_toml(toml).expect("parsed");
        assert!(!p.acadrust_declared);
        assert!(p.acadrust_source.is_none());
    }

    #[test]
    fn acadrust_mismatch_detected() {
        let host = ocs_plugin_api::version_info::host_acadrust_source();
        let other = if host.contains("94df2c3") {
            "git+https://github.com/HakanSeven12/opencadcodec.git?rev=0908da7#0908da7b6e4f702a6c78359a57f53e2b79cf39eb"
        } else {
            "git+https://github.com/HakanSeven12/opencadcodec.git?rev=94df2c3#94df2c3f87fa051b16ffc3923f80e9247c85c5fd"
        };
        let toml = format!(
            r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
acadrust_source = "{other}"
"#
        );
        let p = parse_plugin_toml(&toml).expect("parsed");
        assert!(p.acadrust_declared);
        assert!(!p.acadrust_compatible(), "mismatched opencadcodec fingerprint should be incompatible");
        assert!(!p.loadable());
    }

    #[test]
    fn acadrust_match_detected() {
        let host = ocs_plugin_api::version_info::host_acadrust_source();
        let toml = format!(
            r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 4

[opencad]
acadrust_source = "{host}"
"#
        );
        let p = parse_plugin_toml(&toml).expect("parsed");
        assert!(p.acadrust_declared);
        assert!(p.acadrust_compatible(), "matching opencadcodec fingerprint should be compatible");
    }

    #[test]
    fn frozen_git_plugin_descriptor_preserves_source_compiler_and_api_gates() {
        let snapshot: serde_json::Value =
            serde_json::from_str(include_str!("../../vendor/snapshot.json")).unwrap();
        let codec = &snapshot["opencadcodec"];
        let baseline_source = codec["source"].as_str().unwrap();
        let baseline_fingerprint = codec["baseline_source_sha256"].as_str().unwrap();
        let host = ocs_plugin_api::version_info::host_acadrust_source();
        let bytes_match_frozen = host.contains(&format!("sha256={baseline_fingerprint}#"));
        let compiler = ocs_plugin_api::version_info::host_rustc_version();
        for api in [4, 7] {
            let toml = format!(
                r#"
[plugin]
id = "opencad.baseline"
name = "Baseline"
version = "0.1.0"
api_version = {api}

[opencad]
acadrust_source = "{baseline_source}"
rustc_version = "{compiler}"
"#
            );
            let mut descriptor = parse_plugin_toml(&toml).unwrap();
            descriptor.lib_present = true;
            assert_eq!(descriptor.acadrust_compatible(), bytes_match_frozen);
            assert_eq!(descriptor.loadable(), bytes_match_frozen);
            descriptor.rustc_version = Some("rustc 0.0.0 (wrong compiler)".to_owned());
            assert!(!descriptor.loadable());
            descriptor.rustc_version = Some(compiler.to_owned());
            descriptor.api_version = u32::MAX;
            assert!(!descriptor.api_compatible());
            assert!(!descriptor.loadable());
        }
    }

    #[test]
    fn acadrust_gate_only_applies_to_api_v4_and_newer() {
        let toml = r#"
[plugin]
id = "opencad.test"
name = "Test"
version = "0.1.0"
api_version = 3

[opencad]
acadrust_source = "git+https://github.com/HakanSeven12/opencadcodec.git?rev=0908da7#0908da7b6e4f702a6c78359a57f53e2b79cf39eb"
"#;
        let mut p = parse_plugin_toml(toml).expect("parsed");
        p.lib_present = true;
        assert!(p.acadrust_declared);
        assert!(
            p.acadrust_compatible(),
            "API v3 plugin should bypass opencadcodec gate"
        );
        assert!(p.loadable());
    }

    /// Integration smoke test for the out-of-process plugin path.
    /// Set `OCS_TEST_PLUGIN` to the built cdylib path and make sure the
    /// `OpenCADStudio` binary is built; the test uses it as the runner host.
    #[ignore = "set OCS_TEST_PLUGIN and run with --ignored"]
    #[test]
    fn spawn_and_dispatch_test_plugin() {
        let path = match std::env::var_os("OCS_TEST_PLUGIN") {
            Some(p) => std::path::PathBuf::from(p),
            None => return,
        };
        if !path.exists() {
            eprintln!("OCS_TEST_PLUGIN does not exist: {}", path.display());
            return;
        }
        let host_exe = std::path::PathBuf::from(
            std::env::var_os("OCS_PLUGIN_RUNNER_EXE")
                .unwrap_or_else(|| std::env::current_exe().unwrap().into_os_string()),
        );
        assert!(
            host_exe.exists(),
            "host exe not found: {}",
            host_exe.display()
        );
        let _runner = EnvVarGuard::set("OCS_PLUGIN_RUNNER_EXE", host_exe.as_os_str());

        let mut app = crate::app::OpenCADStudio::new_for_test();
        let mut host = crate::app::plugin_host::HostSession::new(&mut app, 0);
        let process = ocs_plugin_api::process::PluginProcess::spawn(
                &path,
                &mut host,
                v4_support::notification_handler(),
            )
            .expect("spawn test plugin");
        assert_eq!(process.id(), "opencad.my_plugin");
        let mut started = false;
        let handled = process
            .dispatch(&mut host, "MP_HELLO", &mut |_id| {
                started = true;
            })
            .expect("dispatch MP_HELLO");
        assert!(handled, "plugin should handle MP_HELLO");
        assert!(!started, "MP_HELLO is not interactive");
    }
}
