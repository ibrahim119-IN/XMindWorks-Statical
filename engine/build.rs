// Build metadata and Windows executable resources.

// The display identity lives in src/brand.rs; the build script cannot use the
// crate, so the same file is compiled in here.
#[allow(dead_code)]
#[path = "src/brand.rs"]
mod brand;

#[cfg(windows)]
use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=src/brand.rs");
    bundle_shx_fonts();
    let version = std::env::var("CARGO_PKG_VERSION").expect("Cargo package version");
    let parts: Vec<&str> = version.split('.').collect();
    let app_version = if parts.len() == 3 && parts[0].len() == 4 && parts[0].starts_with("20") {
        let week = parts[1].parse::<u32>().expect("week number");
        if parts[2] == "0" {
            format!("{}.{week:02}", parts[0])
        } else {
            format!("{}.{week:02}.{}", parts[0], parts[2])
        }
    } else {
        version.clone()
    };
    println!("cargo:rustc-env=OCS_APP_VERSION={app_version}");
    // Rerun on commit and branch switch only. Watching `.git/index` as well
    // would keep the dirty flag fresh, but Cargo recompiles the crate every
    // time this script reruns, and `git status` rewrites the index.
    println!("cargo:rerun-if-changed=.git/HEAD");
    if let Ok(head) = std::fs::read_to_string(".git/HEAD") {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed=.git/{reference}");
        }
    }
    let revision = git_output(&["rev-parse", "--short=12", "HEAD"])
        .unwrap_or_else(|| "unknown".to_string());
    // diff-index exits 1 for differences and 128 when there is no repository,
    // so only a real difference marks the build dirty.
    let dirty = std::process::Command::new("git")
        .args(["diff-index", "--quiet", "HEAD", "--"])
        .status()
        .ok()
        .is_some_and(|status| status.code() == Some(1));
    let commit = revision.clone();
    let revision = if dirty {
        format!("{revision}-dirty")
    } else {
        revision
    };
    println!("cargo:rustc-env=OCS_GIT_REV={revision}");

    // Builds from the main branch report how far past the release tag they
    // are. Release tags are `v` + the display version (scripts/release.py),
    // so counting first-parent commits from that tag ties the distance to
    // the version the app already claims. Shallow clones and source
    // tarballs have no tag to count from and fall back to the hash alone.
    let tag_distance = git_output(&[
        "rev-list",
        "--count",
        "--first-parent",
        &format!("v{app_version}..HEAD"),
    ])
    .and_then(|value| value.parse::<u64>().ok());
    println!(
        "cargo:rustc-env=OCS_TAG_DISTANCE={}",
        tag_distance.map_or_else(|| "unknown".to_string(), |n| n.to_string())
    );
    let commit_date = git_output(&["log", "-1", "--format=%cs", "HEAD"])
        .unwrap_or_else(|| "unknown".to_string());
    println!("cargo:rustc-env=OCS_COMMIT_DATE={commit_date}");

    // Semver-style build metadata: empty for a clean build on the release
    // tag, `+N.g<hash>` for N first-parent commits past it, `+g<hash>` when
    // the distance is unknown, and `.dirty` appended for uncommitted changes.
    let short_hash = (commit != "unknown").then(|| commit[..commit.len().min(8)].to_string());
    let mut metadata_parts: Vec<String> = Vec::new();
    match (tag_distance, &short_hash) {
        (Some(0), _) => {}
        (Some(n), Some(hash)) => {
            metadata_parts.push(n.to_string());
            metadata_parts.push(format!("g{hash}"));
        }
        (Some(n), None) => metadata_parts.push(n.to_string()),
        (None, Some(hash)) => metadata_parts.push(format!("g{hash}")),
        (None, None) => {}
    }
    if dirty {
        metadata_parts.push("dirty".to_string());
    }
    let build_metadata = if metadata_parts.is_empty() {
        String::new()
    } else {
        format!("+{}", metadata_parts.join("."))
    };
    println!("cargo:rustc-env=OCS_BUILD_METADATA={build_metadata}");
    let full_version = format!("{app_version}{build_metadata}");
    println!("cargo:rustc-env=OCS_FULL_VERSION={full_version}");
    let profile = std::env::var("PROFILE").unwrap_or_else(|_| "unknown".to_string());
    println!("cargo:rustc-env=OCS_BUILD_PROFILE={profile}");
    if std::env::var("TARGET").ok().as_deref() == Some("x86_64-pc-windows-msvc")
        && profile == "debug"
    {
        println!("cargo:rustc-link-arg-bin=OpenCADStudio=/STACK:16777216");
    }
    let mut features: Vec<String> = std::env::vars()
        .filter_map(|(name, value)| {
            (value == "1")
                .then(|| name.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
                .flatten()
        })
        .collect();
    features.sort();
    println!(
        "cargo:rustc-env=OCS_BUILD_FEATURES={}",
        if features.is_empty() {
            "none".to_string()
        } else {
            features.join(",")
        }
    );

    // Release builds generate the icon before compiling.
    #[cfg(windows)]
    {
        println!("cargo:rerun-if-changed=packaging/windows/AppIcon.ico");
        if Path::new("packaging/windows/AppIcon.ico").exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("packaging/windows/AppIcon.ico");
            res.set("ProductName", &brand::product_label());
            res.set("FileDescription", &brand::product_label());
            res.set("CompanyName", brand::PRODUCT_NAME);
            res.set("ProductVersion", &full_version);
            res.set("FileVersion", &app_version);
            if let Err(e) = res.compile() {
                println!("cargo:warning=failed to embed Windows icon: {e}");
            }
        }
    }
}

/// Embeds the SHX font library in `assets/fonts/shx/` into the executable.
/// Each distinct file content is embedded once; a file name whose content
/// matches another library file maps to that content, so aliases cost no
/// extra bytes. Writes `shx_bundle.rs` into OUT_DIR, included by
/// `src/io/shx_bundle.rs`.
fn bundle_shx_fonts() {
    use std::collections::HashMap;
    use std::path::PathBuf;

    println!("cargo:rerun-if-changed=assets/fonts/shx");
    let manifest = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("manifest dir"));
    let dir = manifest.join("assets").join("fonts").join("shx");
    let entries = std::fs::read_dir(&dir)
        .unwrap_or_else(|e| panic!("cannot read the SHX font library {}: {e}", dir.display()));
    let mut files: Vec<(String, PathBuf)> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            let lower = file.to_ascii_lowercase();
            lower.ends_with(".shx").then(|| (lower, entry.path()))
        })
        .collect();
    files.sort();

    // `fonts` holds the first (lowest-named) file of each distinct content;
    // `aliases` maps every file name to its content's index.
    let mut by_content: HashMap<Vec<u8>, usize> = HashMap::new();
    let mut fonts: Vec<(String, PathBuf)> = Vec::new();
    let mut aliases: Vec<(String, usize)> = Vec::new();
    for (lower, path) in &files {
        let bytes = std::fs::read(path)
            .unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
        let index = *by_content.entry(bytes).or_insert_with(|| {
            fonts.push((lower.clone(), path.clone()));
            fonts.len() - 1
        });
        aliases.push((lower.clone(), index));
    }

    let mut out = String::from("// Generated by build.rs from assets/fonts/shx/. Do not edit.\n\n");
    out.push_str("/// Each distinct library font once: (canonical file name, bytes).\n");
    out.push_str("pub static SHX_FONTS: &[(&str, &[u8])] = &[\n");
    for (name, path) in &fonts {
        // `path` is absolute (under CARGO_MANIFEST_DIR), so the generated
        // include does not depend on where OUT_DIR sits.
        out.push_str(&format!(
            "    ({name:?}, include_bytes!({:?})),\n",
            path.display().to_string()
        ));
    }
    out.push_str("];\n\n");
    out.push_str("/// Every library file name (lower case) and its entry in `SHX_FONTS`.\n");
    out.push_str("pub static SHX_NAMES: &[(&str, usize)] = &[\n");
    for (name, index) in &aliases {
        out.push_str(&format!("    ({name:?}, {index}),\n"));
    }
    out.push_str("];\n");
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    std::fs::write(out_dir.join("shx_bundle.rs"), out).expect("write shx_bundle.rs");
}

/// Runs `git` with `args` and returns trimmed stdout, or `None` when git is
/// missing, fails (no repository, unknown tag), or prints nothing.
fn git_output(args: &[&str]) -> Option<String> {
    std::process::Command::new("git")
        .args(args)
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| String::from_utf8(output.stdout).ok())
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}
