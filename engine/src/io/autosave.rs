//! Autosave recovery: where the recovery copies of open drawings live, and
//! which of them to offer back.
//!
//! A drawing that is saved has its recovery copy beside it, named
//! `<name>.ocs-autosave.sv$`. An untitled drawing's copy lives in the temp
//! directory under a name that carries the owning session, so two sessions
//! never write to each other's copy. A copy is offered when it is newer than
//! its drawing and no live session still has that drawing open.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::SystemTime;

/// File-name prefix of an untitled drawing's recovery copy.
pub const UNTITLED_PREFIX: &str = "OpenCADStudio_";
/// Extension of every recovery copy.
pub const COPY_EXTENSION: &str = "sv$";

/// Identifies this session in untitled recovery names: the process id and the
/// time it started, so names from two sessions cannot collide.
pub fn session_tag() -> &'static str {
    static TAG: OnceLock<String> = OnceLock::new();
    TAG.get_or_init(|| {
        let started = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|elapsed| elapsed.as_nanos())
            .unwrap_or(0);
        format!("{}-{started}", std::process::id())
    })
}

/// The recovery copy of an untitled drawing: `safe_title` is the tab's name
/// made of safe characters, `tab_id` the tab within this session.
pub fn untitled_copy_name(safe_title: &str, session: &str, tab_id: u64) -> String {
    format!("{UNTITLED_PREFIX}{safe_title}_{session}_{tab_id}.{COPY_EXTENSION}")
}

/// The recovery copy beside a saved drawing.
pub fn drawing_copy_path(drawing: &Path) -> PathBuf {
    let name = drawing
        .file_name()
        .map(|value| value.to_string_lossy().into_owned())
        .unwrap_or_else(|| "drawing".to_string());
    drawing.with_file_name(format!("{name}.ocs-autosave.{COPY_EXTENSION}"))
}

/// Whether `path` names a recovery copy (`.sv$`) or a `.bak` backup: a copy of
/// a drawing, never the drawing a save should write into.
pub fn is_copy_or_backup(path: &Path) -> bool {
    path.extension().is_some_and(|ext| {
        let ext = ext.to_string_lossy().to_ascii_lowercase();
        ext == COPY_EXTENSION || ext == "bak"
    })
}

/// A recovery copy the user can be offered back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AutosaveOffer {
    /// The recovery copy on disk.
    pub autosave: PathBuf,
    /// The saved drawing the copy belongs to; `None` for an untitled drawing.
    pub drawing: Option<PathBuf>,
}

fn modified(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

/// The offer for `drawing`, when its recovery copy is newer than the drawing.
pub fn offer_for_drawing(drawing: &Path) -> Option<AutosaveOffer> {
    let autosave = drawing_copy_path(drawing);
    let copy_time = modified(&autosave)?;
    let drawing_time = modified(drawing)?;
    (copy_time > drawing_time).then(|| AutosaveOffer {
        autosave,
        drawing: Some(drawing.to_path_buf()),
    })
}

/// The process id that owns an untitled recovery copy, read from its name.
pub fn untitled_copy_owner(file_name: &str) -> Option<u32> {
    let stem = file_name
        .strip_prefix(UNTITLED_PREFIX)?
        .strip_suffix(&format!(".{COPY_EXTENSION}"))?;
    // The name ends `_<session>_<tab id>`; the session is `<pid>-<nanos>`.
    let mut parts = stem.rsplitn(3, '_');
    let _tab_id = parts.next()?;
    let session = parts.next()?;
    session.split('-').next()?.parse().ok()
}

/// Offers to make when the app starts: recovery copies of `recent` drawings
/// that are newer than their drawing and not held by a live session, and
/// untitled recovery copies left by sessions that have ended.
pub fn launch_offers(recent: &[PathBuf]) -> Vec<AutosaveOffer> {
    let mut offers: Vec<AutosaveOffer> = recent
        .iter()
        .filter(|drawing| !held_by_live_session(drawing))
        .filter_map(|drawing| offer_for_drawing(drawing))
        .collect();
    let own_pid = std::process::id();
    if let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) {
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
                continue;
            };
            let Some(owner) = untitled_copy_owner(&name) else {
                continue;
            };
            if owner != own_pid && !process_is_alive(owner) {
                offers.push(AutosaveOffer {
                    autosave: path,
                    drawing: None,
                });
            }
        }
    }
    offers.sort_by(|a, b| a.autosave.cmp(&b.autosave));
    offers
}

/// Whether a live session has `drawing` open, read from its edit-lock sidecar.
pub fn held_by_live_session(drawing: &Path) -> bool {
    let Ok(text) = std::fs::read_to_string(crate::io::edit_lock::sidecar_path(drawing)) else {
        return false;
    };
    let pid = text
        .split_whitespace()
        .find_map(|word| word.strip_prefix("pid="))
        .and_then(|value| value.parse::<u32>().ok());
    match pid {
        Some(pid) => pid == std::process::id() || process_is_alive(pid),
        None => false,
    }
}

/// Whether a process with this id is running. When that cannot be told, the
/// process is treated as running, so its recovery copy is never offered away.
#[cfg(target_os = "windows")]
pub fn process_is_alive(pid: u32) -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, GetLastError};
    use windows_sys::Win32::System::Threading::{
        GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    const STILL_ACTIVE: u32 = 259;
    const ERROR_ACCESS_DENIED: u32 = 5;
    // SAFETY: the handle is checked before use and closed on every path.
    unsafe {
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if handle.is_null() {
            // No such process, or one we may not look at (then it is running).
            return GetLastError() == ERROR_ACCESS_DENIED;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(handle, &mut code);
        CloseHandle(handle);
        ok == 0 || code == STILL_ACTIVE
    }
}

/// Whether a process with this id is running (Linux: the proc entry exists).
#[cfg(target_os = "linux")]
pub fn process_is_alive(pid: u32) -> bool {
    Path::new(&format!("/proc/{pid}")).exists()
}

/// Elsewhere the check is not made, so a recovery copy is never offered away.
#[cfg(not(any(target_os = "windows", target_os = "linux")))]
pub fn process_is_alive(_pid: u32) -> bool {
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untitled_names_from_two_sessions_differ() {
        let first = untitled_copy_name("Drawing1", "100-1", 1);
        let second = untitled_copy_name("Drawing1", "200-2", 1);
        assert_ne!(first, second);
        assert_eq!(untitled_copy_owner(&first), Some(100));
        assert_eq!(untitled_copy_owner(&second), Some(200));
    }

    #[test]
    fn an_untitled_name_with_underscores_still_names_its_owner() {
        let name = untitled_copy_name("my_plan_v2", "4242-99", 7);
        assert_eq!(untitled_copy_owner(&name), Some(4242));
        assert_eq!(untitled_copy_owner("unrelated.sv$"), None);
    }

    #[test]
    fn the_drawing_copy_sits_beside_the_drawing() {
        let copy = drawing_copy_path(Path::new("L:/jobs/plan.dwg"));
        assert_eq!(copy, Path::new("L:/jobs/plan.dwg.ocs-autosave.sv$"));
    }

    #[test]
    fn this_process_is_alive() {
        assert!(process_is_alive(std::process::id()));
    }

    fn scratch_dir(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "ocs_autosave_{test}_{}_{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(SystemTime::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An untitled copy whose session has ended (no process has that id) is offered.
    #[test]
    fn an_untitled_copy_of_a_session_that_ended_is_offered_at_launch() {
        let path = std::env::temp_dir().join(untitled_copy_name("Drawing1", "4294967295-1", 1));
        std::fs::write(&path, b"x").unwrap();
        let offers = launch_offers(&[]);
        let _ = std::fs::remove_file(&path);
        assert!(
            offers
                .iter()
                .any(|offer| offer.autosave == path && offer.drawing.is_none()),
            "the copy of an ended session is not offered"
        );
    }

    /// A drawing whose edit lock names a live session is not offered at launch,
    /// even when its copy is newer.
    #[test]
    fn a_drawing_held_by_a_live_session_is_not_offered_at_launch() {
        let dir = scratch_dir("held");
        let drawing = dir.join("held.dwg");
        std::fs::write(&drawing, b"drawing").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        std::fs::write(drawing_copy_path(&drawing), b"copy").unwrap();
        std::fs::write(
            crate::io::edit_lock::sidecar_path(&drawing),
            format!(
                "TYREX CAD pid={} path={}",
                std::process::id(),
                drawing.display()
            ),
        )
        .unwrap();

        let offers = launch_offers(std::slice::from_ref(&drawing));

        assert!(
            offers.iter().all(|offer| offer.drawing.as_deref() != Some(drawing.as_path())),
            "a drawing another live session holds was offered"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// A drawing with a newer copy and no live session is offered at launch.
    #[test]
    fn a_drawing_with_a_newer_copy_and_no_session_is_offered_at_launch() {
        let dir = scratch_dir("launch");
        let drawing = dir.join("plan.dwg");
        std::fs::write(&drawing, b"drawing").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let copy = drawing_copy_path(&drawing);
        std::fs::write(&copy, b"copy").unwrap();

        let offers = launch_offers(std::slice::from_ref(&drawing));

        assert!(offers.contains(&AutosaveOffer {
            autosave: copy,
            drawing: Some(drawing.clone()),
        }));
        let _ = std::fs::remove_dir_all(dir);
    }
}
