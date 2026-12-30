//! Test-only temporary paths. A test that writes a file or folder in the temp directory takes its
//! path here: the name carries the process id, a time stamp and a counter, so two runs of the same
//! test never share it, and the file or folder is removed when the owner is dropped, after a failed
//! assertion too.

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static NEXT: AtomicU64 = AtomicU64::new(0);

/// A path under the temp directory that no other run or call uses. It is removed when dropped.
pub(crate) struct TempPath(PathBuf);

impl TempPath {
    /// `name` is the readable part, such as `ocs_already_open.dwg`. The path is
    /// `<temp>/<pid>-<stamp>-<n>-<name>`, so the extension is kept.
    pub(crate) fn new(name: &str) -> Self {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_nanos())
            .unwrap_or(0);
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Self(std::env::temp_dir().join(format!("{}-{stamp}-{n}-{name}", std::process::id())))
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Deref for TempPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempPath {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempPath {
    fn drop(&mut self) {
        if self.0.is_dir() {
            let _ = std::fs::remove_dir_all(&self.0);
        } else {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::TempPath;

    #[test]
    fn two_paths_with_the_same_name_differ_and_are_removed_on_drop() {
        let first = TempPath::new("temp-path-probe.txt");
        let second = TempPath::new("temp-path-probe.txt");
        assert_ne!(first.path(), second.path(), "each call gets its own name");
        std::fs::write(&first, b"probe").unwrap();
        let kept = first.path().to_path_buf();
        assert!(kept.exists());
        drop(first);
        assert!(
            !kept.exists(),
            "the file is removed when its owner is dropped"
        );
    }
}
