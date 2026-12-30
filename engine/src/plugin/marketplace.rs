//! Phase-2 plugin marketplace (desktop): install external add-ons from a linked
//! GitHub repository's Releases.
//!
//! Flow: the user links an `owner/repo`; the host reads its releases, offers the
//! ones carrying a binary for this platform, and on install downloads that
//! binary plus `plugin.toml` into the plugins folder. The API-version gate runs
//! at install time (and again at load). Security (signatures, sandboxing) is
//! intentionally out of scope here — the user vouches for the repos they link.

#![cfg(not(target_arch = "wasm32"))]

use std::io::Read as _;
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};

use super::external;
use super::external::{RegistryEntry, ReleaseInfo};

/// The curated registry, read from the OpenCADStudio repo's `main` branch.
pub(crate) const REGISTRY_URL: &str =
    "https://raw.githubusercontent.com/HakanSeven12/OpenCADStudio/main/plugins/registry.json";

/// Fetch the curated plugin registry (`plugins/registry.json`).
pub fn fetch_registry() -> Result<Vec<RegistryEntry>, String> {
    let body = download_string(REGISTRY_URL)?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let arr = json.as_array().ok_or("registry is not a JSON array")?;
    Ok(arr
        .iter()
        .filter_map(|e| {
            let repo = e["repo"].as_str()?.to_string();
            Some(RegistryEntry {
                repo,
                name: e["name"].as_str().unwrap_or_default().to_string(),
                description: e["description"].as_str().unwrap_or_default().to_string(),
            })
        })
        .collect())
}

/// One release of a linked repo.
#[derive(Debug, Clone)]
pub struct Release {
    pub tag: String,
    pub assets: Vec<Asset>,
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub name: String,
    pub url: String,
}

/// What an install wrote: the plugin id and the library's SHA-256 (lowercase
/// hex), the same digest the install record holds beside the library.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallReceipt {
    pub id: String,
    pub sha256: String,
}

impl Release {
    /// The platform-matching native library asset, if the release has one.
    fn lib_asset(&self) -> Option<&Asset> {
        let ext = external_lib_ext();
        let suffix = format!("{}.{ext}", platform_suffix());
        self.assets
            .iter()
            .find(|a| a.name.ends_with(&suffix))
            .or_else(|| {
                self.assets
                    .iter()
                    .find(|a| a.name.ends_with(&format!(".{ext}")))
            })
    }

    fn toml_asset(&self) -> Option<&Asset> {
        self.assets.iter().find(|a| a.name == "plugin.toml")
    }

    /// True when this release ships an installable package for this platform.
    pub fn installable(&self) -> bool {
        self.lib_asset().is_some() && self.toml_asset().is_some()
    }
}

/// `os-arch` tag used in release asset names, e.g. `linux-x86_64`.
fn platform_suffix() -> String {
    let os = if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    format!("{os}-{arch}")
}

/// Native dynamic-library extension for this platform (no dot).
fn external_lib_ext() -> &'static str {
    if cfg!(target_os = "windows") {
        "dll"
    } else if cfg!(target_os = "macos") {
        "dylib"
    } else {
        "so"
    }
}

fn agent() -> ureq::Agent {
    crate::network::agent(std::time::Duration::from_secs(15))
}

const UA: &str = concat!("OpenCADStudio/", env!("OCS_APP_VERSION"));

/// Fetch releases without consuming GitHub API quota. The public Atom feed
/// supplies tags and the expanded-assets endpoint supplies download links.
/// Fall back to the API only if GitHub changes either public representation.
pub fn fetch_releases(repo: &str) -> Result<Vec<Release>, String> {
    match fetch_releases_public(repo) {
        Ok(releases) => Ok(releases),
        Err(public_error) => fetch_releases_api(repo).map_err(|api_error| {
            format!(
                "public release metadata failed: {public_error}; \
                 GitHub API fallback failed: {api_error}"
            )
        }),
    }
}

fn fetch_releases_public(repo: &str) -> Result<Vec<Release>, String> {
    let atom_url = format!("https://github.com/{repo}/releases.atom");
    let atom = download_string(&atom_url)?;
    let tag_marker = format!("https://github.com/{repo}/releases/tag/");
    let mut tags = atom
        .lines()
        .filter_map(|line| {
            let start = line.find(&tag_marker)? + tag_marker.len();
            let rest = &line[start..];
            let end = rest.find('"')?;
            let tag = &rest[..end];
            (!tag.is_empty()).then(|| tag.to_string())
        })
        .collect::<Vec<_>>();
    tags.dedup();
    if tags.is_empty() {
        return Err("release feed contains no tags".to_string());
    }

    let mut releases = Vec::new();
    for tag in tags {
        let assets_url = format!("https://github.com/{repo}/releases/expanded_assets/{tag}");
        let html = download_string(&assets_url)?;
        let asset_prefix = format!("/{repo}/releases/download/{tag}/");
        let mut assets = html
            .split("href=\"")
            .skip(1)
            .filter_map(|tail| {
                let end = tail.find('"')?;
                let href = &tail[..end];
                if !href.starts_with(&asset_prefix) {
                    return None;
                }
                let name = href.rsplit('/').next()?.to_string();
                Some(Asset {
                    name,
                    url: format!("https://github.com{href}"),
                })
            })
            .collect::<Vec<_>>();
        assets.dedup_by(|left, right| left.url == right.url);
        releases.push(Release { tag, assets });
    }
    Ok(releases)
}

fn fetch_releases_api(repo: &str) -> Result<Vec<Release>, String> {
    let url = format!("https://api.github.com/repos/{repo}/releases");
    let body = agent()
        .get(&url)
        .header("User-Agent", UA)
        .header("Accept", "application/vnd.github+json")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let json: serde_json::Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let arr = json.as_array().ok_or("unexpected releases response")?;
    let mut out = Vec::new();
    for r in arr {
        let tag = r["tag_name"].as_str().unwrap_or_default().to_string();
        let assets = r["assets"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|asset| {
                        let name = asset["name"].as_str()?.to_string();
                        let url = asset["browser_download_url"].as_str()?.to_string();
                        Some(Asset { name, url })
                    })
                    .collect()
            })
            .unwrap_or_default();
        if !tag.is_empty() {
            out.push(Release { tag, assets });
        }
    }
    Ok(out)
}

/// Fetch installable releases and read each bundled manifest so compatibility
/// is known before the Plugin Manager offers an Install action.
pub fn fetch_release_info(repo: &str) -> Result<Vec<ReleaseInfo>, String> {
    let releases = fetch_releases(repo)?;
    let mut info = Vec::new();
    let mut last_error = None;
    for release in releases.into_iter().filter(Release::installable) {
        let result = (|| {
            let manifest_asset = release
                .toml_asset()
                .ok_or_else(|| format!("release {} has no plugin.toml", release.tag))?;
            let manifest_text = download_string(&manifest_asset.url)?;
            let manifest = external::parse_plugin_toml(&manifest_text)
                .ok_or_else(|| format!("release {} plugin.toml is missing an id", release.tag))?;
            let acadrust_source = manifest.acadrust_source.clone();
            let acadrust_declared = manifest.acadrust_declared;
            let acadrust_compatible = external::acadrust_source_compatible(
                manifest.api_version,
                acadrust_declared,
                acadrust_source.as_deref(),
            );
            let rustc_version = manifest.rustc_version.clone();
            let rustc_declared = manifest.rustc_declared;
            let rustc_compatible = if !ocs_plugin_api::version_info::uses_acadrust_gate(
                manifest.api_version,
            ) {
                true
            } else {
                match rustc_version.as_deref() {
                    None | Some("") => false,
                    Some(version) => ocs_plugin_api::version_info::rustc_versions_compatible(
                        version,
                        ocs_plugin_api::version_info::host_rustc_version(),
                    ),
                }
            };
            Ok::<_, String>(ReleaseInfo {
                tag: release.tag,
                api_version: manifest.api_version,
                acadrust_source,
                acadrust_declared,
                acadrust_compatible,
                rustc_version,
                rustc_declared,
                rustc_compatible,
            })
        })();
        match result {
            Ok(release) => info.push(release),
            Err(error) => last_error = Some(error),
        }
    }

    if info.is_empty() {
        Err(last_error.unwrap_or_else(|| "no installable releases found".to_string()))
    } else {
        Ok(info)
    }
}

/// Fetch the repository README from its default branch as raw Markdown.
pub fn fetch_readme(repo: &str) -> Result<String, String> {
    // GitHub's raw host is not subject to the unauthenticated REST API's
    // 60-request/hour limit. `HEAD` resolves the repository's default branch.
    let raw_url = format!("https://raw.githubusercontent.com/{repo}/HEAD/README.md");
    if let Ok(readme) = download_string(&raw_url) {
        return Ok(readme);
    }

    let url = format!("https://api.github.com/repos/{repo}/readme");
    agent()
        .get(&url)
        .header("User-Agent", UA)
        .header("Accept", "application/vnd.github.raw+json")
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

fn download_string(url: &str) -> Result<String, String> {
    agent()
        .get(url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())
}

fn download_bytes(url: &str) -> Result<Vec<u8>, String> {
    let mut buf = Vec::new();
    agent()
        .get(url)
        .header("User-Agent", UA)
        .call()
        .map_err(|e| e.to_string())?
        .body_mut()
        .as_reader()
        .read_to_end(&mut buf)
        .map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Download and install a release's package into the plugins folder. Returns the
/// plugin id and the library's SHA-256 as recorded on disk.
pub fn install(release: &Release, repository: &str) -> Result<InstallReceipt, String> {
    let lib = release.lib_asset().ok_or("no library for this platform")?;
    let toml = release.toml_asset().ok_or("release has no plugin.toml")?;
    let toml_text = download_string(&toml.url)?;
    install_from(
        release,
        repository,
        &toml_text,
        external::plugins_dir().as_deref(),
        || download_bytes(&lib.url),
    )
}

/// The install with its downloads passed in: `toml_text` is the package's
/// `plugin.toml` and `download_library` fetches the library bytes. The API and
/// `opencadcodec` gates run on the manifest before the library is fetched.
fn install_from(
    release: &Release,
    repository: &str,
    toml_text: &str,
    plugins_root: Option<&Path>,
    download_library: impl FnOnce() -> Result<Vec<u8>, String>,
) -> Result<InstallReceipt, String> {
    let lib = release.lib_asset().ok_or("no library for this platform")?;
    let manifest = external::parse_plugin_toml(toml_text).ok_or("plugin.toml is missing an id")?;
    // The id names the install folder and the library name joins it, so both
    // are checked before anything is downloaded or written.
    external::safe_package_id(&manifest.id)?;
    external::safe_library_name(&lib.name)?;
    if !ocs_plugin_api::manifest::host_accepts_plugin_version(manifest.api_version) {
        return Err(format!(
            "API version {} is incompatible (host supports {}-{})",
            manifest.api_version,
            ocs_plugin_api::manifest::API_VERSION_MIN_SUPPORTED,
            ocs_plugin_api::manifest::effective_max_api_version()
        ));
    }

    if ocs_plugin_api::version_info::uses_acadrust_gate(manifest.api_version) {
        let Some(source) = manifest.acadrust_source.as_deref() else {
            return Err("Release has no opencadcodec source; cannot verify ABI compatibility".to_string());
        };
        if source.is_empty() {
            return Err("Release has no opencadcodec source; cannot verify ABI compatibility".to_string());
        }
        if !ocs_plugin_api::version_info::acadrust_sources_compatible(
            source,
            ocs_plugin_api::version_info::host_acadrust_source(),
        ) {
            let host_src = ocs_plugin_api::version_info::host_acadrust_source();
            let plugin_hash = ocs_plugin_api::version_info::acadrust_source_hash(source)
                .unwrap_or("unknown");
            let host_hash = ocs_plugin_api::version_info::acadrust_source_hash(host_src)
                .unwrap_or("unknown");
            return Err(format!(
                "Plugin built for opencadcodec @{plugin_hash}, but this host uses @{host_hash}"
            ));
        }
    }

    if ocs_plugin_api::version_info::uses_acadrust_gate(manifest.api_version) {
        let Some(version) = manifest.rustc_version.as_deref() else {
            return Err("Release has no rustc version; cannot verify ABI compatibility".to_string());
        };
        if version.is_empty() {
            return Err("Release has no rustc version; cannot verify ABI compatibility".to_string());
        }
        if !ocs_plugin_api::version_info::rustc_versions_compatible(
            version,
            ocs_plugin_api::version_info::host_rustc_version(),
        ) {
            let host_rustc = ocs_plugin_api::version_info::host_rustc_version();
            return Err(format!(
                "Plugin built with {version}, host requires {host_rustc} - rebuild required"
            ));
        }
    }

    let root = plugins_root.ok_or("cannot locate the plugins folder")?;
    let dir = root.join(&manifest.id);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;

    let bytes = download_library()?;
    let sha256 = install_library(&dir, &lib.name, &release.tag, &bytes)?;
    std::fs::write(dir.join("plugin.toml"), toml_text).map_err(|e| e.to_string())?;
    std::fs::write(dir.join(external::SOURCE_MARK), format!("{repository}\n"))
        .map_err(|e| e.to_string())?;
    Ok(InstallReceipt {
        id: manifest.id,
        sha256,
    })
}

/// Install `bytes` as the package's library and record its name, SHA-256 and
/// release tag beside it, so the loader can name the library and refuse one
/// that changes after install. Returns the recorded SHA-256.
fn install_library(dir: &Path, lib_name: &str, tag: &str, bytes: &[u8]) -> Result<String, String> {
    replace_library(dir, lib_name, external_lib_ext(), bytes)?;
    let record = external::LibraryRecord {
        name: lib_name.to_string(),
        sha256: format!("{:x}", Sha256::digest(bytes)),
        tag: tag.to_string(),
    };
    external::write_library_record(dir, &record)?;
    Ok(record.sha256)
}

/// Install `bytes` as the package's native library at `dir/lib_name`, upgrading
/// in place even when the previous version is currently loaded.
///
/// A loaded `cdylib` is memory-mapped by its runner process, so on Windows its
/// file cannot be truncated or removed — a plain overwrite fails with "being
/// used by another process". It *can*, however, be renamed (the loader opens it
/// with `FILE_SHARE_DELETE`). So we move every existing library in the package
/// aside to a `.old` stash and then rename the staged copy into place; if that
/// fails, the old libraries are put back. The
/// stash keeps serving the running session; the loader picks up the freshly
/// written library on the next start. Stale stashes are swept here on the next
/// upgrade, once the process holding them has exited and released the lock.
///
/// This also subsumes the old "drop differently-named libraries" cleanup:
/// stashing every resident `.<ext>` file means neither a same-named nor a
/// legacy-named binary is left behind for the loader to pick up.
fn replace_library(dir: &Path, lib_name: &str, ext: &str, bytes: &[u8]) -> Result<(), String> {
    // Sweep stashes and staged copies left by previous upgrades. A still-locked
    // one (its session is somehow still alive) just fails to remove and is
    // retried next time.
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if matches!(p.extension().and_then(|s| s.to_str()), Some("old" | STAGED_EXT)) {
                let _ = std::fs::remove_file(&p);
            }
        }
    }
    // The new library is written under a staging name first, so a failed write
    // leaves the installed library exactly where it was.
    let staged = dir.join(format!("{lib_name}.{STAGED_EXT}"));
    if let Err(error) = std::fs::write(&staged, bytes) {
        let _ = std::fs::remove_file(&staged);
        return Err(error.to_string());
    }
    // Move every resident library out of the way so a loaded (locked) binary
    // doesn't block the final rename, whatever its filename.
    let mut stashed = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().and_then(|s| s.to_str()) == Some(ext) {
                match stash_aside(&p) {
                    Ok(stash) => stashed.push((p, stash)),
                    Err(error) => {
                        restore_libraries(&stashed, &staged);
                        return Err(error);
                    }
                }
            }
        }
    }
    if let Err(error) = place_staged(&staged, &dir.join(lib_name)) {
        restore_libraries(&stashed, &staged);
        return Err(error.to_string());
    }
    Ok(())
}

/// Put stashed libraries back under their names and drop the staged copy, after
/// an upgrade failed part way.
fn restore_libraries(stashed: &[(PathBuf, PathBuf)], staged: &Path) {
    for (original, stash) in stashed.iter().rev() {
        let _ = std::fs::rename(stash, original);
    }
    let _ = std::fs::remove_file(staged);
}

/// Rename the staged library to its final name.
fn place_staged(staged: &Path, target: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    {
        if FAIL_PLACE.with(|fail| fail.replace(false)) {
            return Err(std::io::Error::other("injected failure"));
        }
    }
    std::fs::rename(staged, target)
}

/// Extension of a library staged for an upgrade, before it takes its final name.
const STAGED_EXT: &str = "incoming";

#[cfg(test)]
thread_local! {
    /// Test seam: the next `place_staged` fails, after the old library is stashed.
    static FAIL_PLACE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Rename a resident (possibly loaded, hence locked) library out of the way so
/// a new one can take its place, and return where it went. Stashes are named
/// `<lib>.<n>.old` — the `.old` extension keeps them clear of the loader's
/// `.<ext>` scan, and the numeric slot lets several in-session upgrades coexist
/// without colliding. A library that cannot be renamed is an error and is not
/// removed, so the caller can put the others back.
fn stash_aside(path: &Path) -> Result<PathBuf, String> {
    let mut last_error = String::from("no free stash slot");
    for n in 0..64 {
        let mut name = path.as_os_str().to_owned();
        name.push(format!(".{n}.old"));
        let stash = PathBuf::from(name);
        // Reuse a slot only if we can clear whatever occupies it.
        if stash.exists() && std::fs::remove_file(&stash).is_err() {
            continue;
        }
        match std::fs::rename(path, &stash) {
            Ok(()) => return Ok(stash),
            Err(error) => last_error = error.to_string(),
        }
    }
    Err(format!("cannot move {} aside: {last_error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocs_mkt_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Happy path: the new library lands under its name, the old one is stashed,
    /// and a second upgrade sweeps the (now-unlocked) stash instead of piling up.
    #[test]
    fn replace_library_swaps_and_sweeps() {
        let dir = scratch("swap");
        let lib = "opencad.demo-x86_64.dll";
        std::fs::write(dir.join(lib), b"V1").unwrap();

        replace_library(&dir, lib, "dll", b"V2").unwrap();
        assert_eq!(std::fs::read(dir.join(lib)).unwrap(), b"V2");
        let stashes = |d: &Path| {
            std::fs::read_dir(d)
                .unwrap()
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("old"))
                .collect::<Vec<_>>()
        };
        let s = stashes(&dir);
        assert_eq!(s.len(), 1, "exactly one stash after first upgrade");
        assert_eq!(
            std::fs::read(&s[0]).unwrap(),
            b"V1",
            "stash holds the old lib"
        );

        replace_library(&dir, lib, "dll", b"V3").unwrap();
        assert_eq!(std::fs::read(dir.join(lib)).unwrap(), b"V3");
        assert_eq!(
            stashes(&dir).len(),
            1,
            "second upgrade sweeps the old stash, doesn't accumulate",
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The package id names the install folder and the library name joins it,
    /// so a release that names a path leading out of the plugins folder is
    /// refused before install writes. Install itself needs the network, so the
    /// validators it calls are tested directly.
    #[test]
    fn install_refuses_ids_and_library_names_that_leave_the_folder() {
        let long = "x".repeat(65);
        for id in [
            "../x", "a/b", "a\\b", "C:x", "..", ".", "", ".hidden", "trailing.", long.as_str(),
        ] {
            assert!(external::safe_package_id(id).is_err(), "id {id:?} must be refused");
        }
        assert!(external::safe_package_id("opencad.demo").is_ok());
        for name in ["../x.dll", "a/b.dll", "..\\x.dll", "", ".", ".."] {
            assert!(
                external::safe_library_name(name).is_err(),
                "library name {name:?} must be refused"
            );
        }
        assert!(external::safe_library_name("opencad.demo-windows-x86_64.dll").is_ok());
    }

    /// A failed staging write leaves the installed library where it was: nothing
    /// has been moved aside yet when the write fails.
    #[test]
    fn a_failed_staged_write_leaves_the_installed_library() {
        let dir = scratch("stage_fail");
        let lib = "opencad.demo-x86_64.dll";
        std::fs::write(dir.join(lib), b"V1").unwrap();
        // A directory where the staged copy goes makes the write fail first.
        std::fs::create_dir(dir.join(format!("{lib}.{STAGED_EXT}"))).unwrap();

        assert!(replace_library(&dir, lib, "dll", b"V2").is_err());
        assert_eq!(std::fs::read(dir.join(lib)).unwrap(), b"V1");
        let moved_aside = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .any(|e| e.path().extension().and_then(|s| s.to_str()) == Some("old"));
        assert!(!moved_aside, "nothing was moved aside");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A failure after the old library was moved aside puts it back under its
    /// name, and no stash or staged copy is left behind.
    #[test]
    fn a_failed_final_rename_puts_the_old_library_back() {
        let dir = scratch("place_fail");
        let lib = "opencad.demo-x86_64.dll";
        std::fs::write(dir.join(lib), b"V1").unwrap();
        FAIL_PLACE.with(|fail| fail.set(true));

        assert!(replace_library(&dir, lib, "dll", b"V2").is_err());
        assert_eq!(std::fs::read(dir.join(lib)).unwrap(), b"V1");
        let mut names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        assert_eq!(names, vec![lib.to_string()]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An install records the library's name, digest and tag beside it. The
    /// loader accepts the library while it matches and refuses it once it changes.
    #[test]
    fn install_records_a_digest_that_the_loader_checks() {
        let dir = scratch("record");
        let lib = "opencad.demo-x86_64.dll";
        install_library(&dir, lib, "v1.2.0", b"BUILD-1").unwrap();
        assert_eq!(external::installed_library(&dir).unwrap(), dir.join(lib));

        let record = std::fs::read_to_string(dir.join(external::LIBRARY_RECORD)).unwrap();
        assert!(record.starts_with(&format!("{lib}\n")), "record names the library");
        assert!(record.contains(&format!("{:x}", Sha256::digest(b"BUILD-1"))));
        assert!(record.contains("v1.2.0"), "record holds the release tag");

        std::fs::write(dir.join(lib), b"BUILD-2").unwrap();
        let err = external::installed_library(&dir).unwrap_err();
        assert!(err.contains("digest"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// An install of a local fake release, with no network: the receipt names the
    /// plugin and carries the digest recorded beside the library, the digest of
    /// the bytes written, and the loader accepts that library.
    #[test]
    fn install_reports_the_digest_recorded_on_disk() {
        let root = scratch("receipt");
        let lib_name = format!("opencad.demo{}.{}", platform_suffix(), external_lib_ext());
        let release = Release {
            tag: "v1.0.0".to_string(),
            assets: vec![
                Asset {
                    name: lib_name.clone(),
                    url: "local://library".to_string(),
                },
                Asset {
                    name: "plugin.toml".to_string(),
                    url: "local://plugin.toml".to_string(),
                },
            ],
        };
        let toml = format!(
            "id = \"demo-plugin\"\nname = \"Demo\"\nversion = \"1.0.0\"\napi_version = {}\n\n[opencad]\nacadrust_source = \"{}\"\nrustc_version = \"{}\"\n",
            ocs_plugin_api::manifest::effective_max_api_version(),
            ocs_plugin_api::version_info::host_acadrust_source(),
            ocs_plugin_api::version_info::host_rustc_version(),
        );
        let bytes = b"FAKE-BUILD".to_vec();
        let receipt = install_from(&release, "owner/demo", &toml, Some(&root), || {
            Ok(bytes.clone())
        })
        .expect("the fake release installs");

        let digest = format!("{:x}", Sha256::digest(&bytes));
        assert_eq!(
            receipt,
            InstallReceipt {
                id: "demo-plugin".to_string(),
                sha256: digest.clone(),
            }
        );
        let plugin_dir = root.join("demo-plugin");
        assert_eq!(std::fs::read(plugin_dir.join(&lib_name)).unwrap(), bytes);
        let record = std::fs::read_to_string(plugin_dir.join(external::LIBRARY_RECORD)).unwrap();
        assert!(
            record.contains(&digest),
            "the record holds the receipt's digest"
        );
        assert_eq!(
            external::installed_library(&plugin_dir).unwrap(),
            plugin_dir.join(&lib_name)
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A differently-named legacy library is stashed aside too, so the loader
    /// won't find a stale `.<ext>` beside the new one.
    #[test]
    fn replace_library_clears_legacy_named_lib() {
        let dir = scratch("legacy");
        std::fs::write(dir.join("old_name_plugin.dll"), b"LEGACY").unwrap();
        replace_library(&dir, "new.name-x86_64.dll", "dll", b"NEW").unwrap();

        let live_libs: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("dll"))
            .collect();
        assert_eq!(live_libs.len(), 1, "only the new lib carries the .dll ext");
        assert!(live_libs[0].ends_with("new.name-x86_64.dll"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The reported bug, reproduced faithfully: a currently-loaded DLL is held
    /// open the way the Windows loader holds it (`FILE_SHARE_READ | DELETE`, no
    /// write share). A plain overwrite fails — that's the lock the user hit —
    /// yet `replace_library` upgrades in place anyway.
    #[cfg(windows)]
    #[test]
    fn replace_library_upgrades_a_locked_binary() {
        use std::os::windows::fs::OpenOptionsExt;
        const FILE_SHARE_READ: u32 = 0x1;
        const FILE_SHARE_DELETE: u32 = 0x4;

        let dir = scratch("locked");
        let lib = "opencad.landsurvey-windows-x86_64.dll";
        let path = dir.join(lib);
        std::fs::write(&path, b"RESIDENT").unwrap();

        // Simulate the loaded DLL: the loader's handle shares read+delete but
        // not write, exactly like a memory-mapped image section.
        let held = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ | FILE_SHARE_DELETE)
            .open(&path)
            .unwrap();

        assert!(
            std::fs::write(&path, b"UPGRADE").is_err(),
            "precondition: a locked binary can't be overwritten in place",
        );

        replace_library(&dir, lib, "dll", b"UPGRADE").expect("upgrade under lock");
        assert_eq!(std::fs::read(&path).unwrap(), b"UPGRADE");

        drop(held);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
