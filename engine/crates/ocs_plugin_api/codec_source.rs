//! Build-only identity for the owned codec input. Shared with its focused test.
use sha2::{Digest, Sha256};
use std::fs;
use std::path::Path;

/// `baseline_fingerprint` is immutable archive provenance, never a hash derived
/// from the mutable current source to decide whether it is still the baseline.
pub fn local_codec_source(
    root: &Path,
    base: &str,
    baseline_fingerprint: &str,
) -> std::io::Result<String> {
    if base.len() != 40
        || !base.bytes().all(|b| b.is_ascii_hexdigit())
        || baseline_fingerprint.len() != 64
        || !baseline_fingerprint.bytes().all(|b| b.is_ascii_hexdigit())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "invalid frozen codec provenance",
        ));
    }
    fn collect(root: &Path, dir: &Path, files: &mut Vec<String>) -> std::io::Result<()> {
        for entry in fs::read_dir(dir)? {
            let entry = entry?;
            let kind = entry.file_type()?;
            let name = entry.file_name();
            if dir == root && (name == ".git" || name == "target" || name == "Cargo.lock") {
                continue;
            }
            if kind.is_symlink() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "codec source symlink",
                ));
            }
            if kind.is_dir() {
                collect(root, &entry.path(), files)?;
            } else if kind.is_file() {
                files.push(
                    entry
                        .path()
                        .strip_prefix(root)
                        .expect("codec-relative file")
                        .to_string_lossy()
                        .replace('\\', "/"),
                );
            }
        }
        Ok(())
    }
    let mut files = Vec::new();
    collect(root, root, &mut files)?;
    files.sort();
    let mut hash = Sha256::new();
    for file in files {
        let bytes = fs::read(root.join(&file))?;
        hash.update((file.len() as u64).to_le_bytes());
        hash.update(file.as_bytes());
        hash.update((bytes.len() as u64).to_le_bytes());
        hash.update(bytes);
    }
    let fingerprint = format!("{:x}", hash.finalize());
    let token = if fingerprint.eq_ignore_ascii_case(baseline_fingerprint) {
        base
    } else {
        &fingerprint[..40]
    };
    Ok(format!(
        "path+opencadcodec?base={base}&sha256={fingerprint}#{token}"
    ))
}
