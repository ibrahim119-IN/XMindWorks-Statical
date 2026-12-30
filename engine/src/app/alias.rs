//! Command aliases — short abbreviations typed at the command line that expand
//! to a full command (e.g. `L` → `LINE`). The alias table is the single source
//! of truth: it is loaded from a user-editable `aliases.pgp` file at startup and
//! consulted before every command dispatch (see `resolve_alias`), so users can
//! add, remap, or delete aliases without touching the app.
//!
//! File format mirrors the long-standing plain-text `.pgp` convention so it is
//! familiar and hand-editable, stored as `ocad.pgp`:
//!
//! ```text
//! ; lines beginning with a semicolon are comments
//! L,        *LINE
//! CC,       *COPYCLIP
//! ```
//!
//! An alias is the token left of the comma; the command is the token right of
//! it, with an optional leading `*`. Both are matched case-insensitively and
//! stored uppercased. Native builds use `ocad.pgp`; web builds store the same
//! PGP text in `localStorage`.

#[cfg(test)]
use crate::app::test_outcome::succeeds;
use super::OpenCADStudio;
use rustc_hash::FxHashMap;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

/// The shipped default alias file, embedded at compile time. Its aliases live in
/// `assets/ocad.pgp` — not in Rust — so the defaults are just data in the same
/// format the user edits. On first launch this text is written verbatim to the
/// user's config folder (comments and all) as the starting `ocad.pgp`; only that
/// user copy is read thereafter. This embedded copy is the first-run seed /
/// factory default.
const DEFAULT_ALIASES_PGP: &str = include_str!("../../assets/ocad.pgp");

/// Path to the user's alias file, `<config>/ocad.pgp`. `None` when the platform
/// config base can't be resolved (headless, no `HOME`).
#[cfg(not(target_arch = "wasm32"))]
fn alias_file_path() -> Option<PathBuf> {
    #[cfg(test)]
    {
        // Tests read the shipped defaults unless a test points the loader and the
        // saver at a scratch file of its own (see `TEST_ALIAS_FILE`).
        TEST_ALIAS_FILE.with(|file| file.borrow().clone())
    }
    #[cfg(not(test))]
    {
        Some(crate::config::config_dir()?.join("ocad.pgp"))
    }
}

// The alias file a test reads and writes in place of the user's `ocad.pgp`.
// Per thread, so parallel tests never share a file.
#[cfg(all(test, not(target_arch = "wasm32")))]
thread_local! {
    static TEST_ALIAS_FILE: std::cell::RefCell<Option<PathBuf>> =
        const { std::cell::RefCell::new(None) };
}

/// The marker recording which default-alias version an alias file was merged
/// to: `ocad.pgp.version` beside the file.
#[cfg(not(target_arch = "wasm32"))]
fn version_marker_for(path: &Path) -> PathBuf {
    let mut marker = path.as_os_str().to_os_string();
    marker.push(".version");
    PathBuf::from(marker)
}

/// The default-version a marker records. `None` when it is missing, unreadable or
/// not a number.
#[cfg(not(target_arch = "wasm32"))]
fn read_alias_version(marker: &Path) -> Option<u32> {
    std::fs::read_to_string(marker).ok()?.trim().parse::<u32>().ok()
}

/// Read the default-version a profile has seen from web `localStorage`. `None`
/// when the marker is missing or not a number.
#[cfg(target_arch = "wasm32")]
fn read_alias_version_web() -> Option<u32> {
    web_sys::window()
        .and_then(|window| window.local_storage().ok().flatten())
        .and_then(|storage| storage.get_item(WEB_ALIAS_VERSION_KEY).ok().flatten())
        .and_then(|s| s.parse::<u32>().ok())
}

#[cfg(target_arch = "wasm32")]
const WEB_ALIAS_KEY: &str = "opencadstudio.aliases";

/// Version of the shipped default alias table. Bump this whenever the embedded
/// defaults add aliases or change a default target, so existing profiles can be
/// migrated forward (see `introduced_at` / `migrate_aliases`). Version 1 shipped
/// the pre-REDRAW table; version 2 introduced the REDRAW-family aliases; version 3
/// introduced HB (HATCHTOBACK); version 4 introduced ER (EXTERNALREFERENCES);
/// version 5 introduced -ATT; version 6 introduced VW (VIEW); version 7 points
/// LA at LAYER (see `retargeted_at`); version 8 introduced DTEXT (TEXT); version
/// 9 points U at `UNDO 1`, so U undoes at once while typed UNDO asks for a count;
/// version 10 points LE at QLEADER, AutoCAD's default for LE, and introduced DOV
/// (DIMOVERRIDE); version 11 introduced XB (XBIND); version 12 introduced PA
/// (PASTESPEC); version 13 introduced 3F (3DFACE); version 14 introduced -CH
/// (CHANGE), AutoCAD's command-line alias for CHANGE (PA1-017).
const DEFAULT_ALIASES_VERSION: u32 = 14;

#[cfg(target_arch = "wasm32")]
const WEB_ALIAS_VERSION_KEY: &str = "opencadstudio.aliases.version";

/// The aliases introduced by a given version of the default table (1-indexed).
/// A profile that last saw version `V` receives each alias in versions `V+1..`
/// that it does not already define. Aliases introduced before `V`, even if the
/// user later removed them, are left alone so deliberate deletions survive.
fn introduced_at(version: u32) -> &'static [(&'static str, &'static str)] {
    match version {
        2 => &[
            ("R", "REDRAW"),
            ("RA", "REDRAWALL"),
            ("RE", "REGEN"),
            ("REA", "REGENALL"),
        ],
        3 => &[("HB", "HATCHTOBACK")],
        4 => &[("ER", "EXTERNALREFERENCES")],
        5 => &[("-ATT", "-ATTDEF")],
        6 => &[("VW", "VIEW")],
        8 => &[("DTEXT", "TEXT")],
        10 => &[("DOV", "DIMOVERRIDE")],
        11 => &[("XB", "XBIND")],
        12 => &[("PA", "PASTESPEC")],
        13 => &[("3F", "3DFACE")],
        14 => &[("-CH", "CHANGE")],
        _ => &[],
    }
}

/// Shipped defaults whose target changed at a version: `(alias, old target,
/// new target)`. A profile moves an alias only while it still holds the old
/// shipped target, so a target the user chose is never overwritten.
fn retargeted_at(version: u32) -> &'static [(&'static str, &'static str, &'static str)] {
    match version {
        // LA is AutoCAD's alias for LAYER; it used to name LAYERS (the panel toggle).
        7 => &[("LA", "LAYERS", "LAYER")],
        // U undoes one operation at once, as AutoCAD's U does; typed UNDO asks.
        9 => &[("U", "UNDO", "UNDO 1")],
        // LE is AutoCAD's alias for QLEADER, the quick leader.
        10 => &[("LE", "LEADER", "QLEADER")],
        _ => &[],
    }
}

/// Fold the defaults introduced after `from_version` into `stored`, adding only
/// aliases the user does not already define (so overrides and custom targets
/// are preserved, and nothing already present is overwritten), and moving the
/// retargeted defaults that are still at their old shipped target. Returns
/// whether any alias changed.
fn migrate_aliases(stored: &mut FxHashMap<String, String>, from_version: u32) -> bool {
    if from_version >= DEFAULT_ALIASES_VERSION {
        return false;
    }
    let mut changed = false;
    for version in from_version + 1..=DEFAULT_ALIASES_VERSION {
        for (alias, cmd) in introduced_at(version) {
            let key = alias.to_uppercase();
            if stored.contains_key(&key) {
                continue;
            }
            stored.insert(key, cmd.to_uppercase());
            changed = true;
        }
        for (alias, old, new) in retargeted_at(version) {
            let key = alias.to_uppercase();
            if stored.get(&key).is_some_and(|cmd| cmd.eq_ignore_ascii_case(old)) {
                stored.insert(key, new.to_uppercase());
                changed = true;
            }
        }
    }
    changed
}

/// Parse `.pgp` text into an `alias → command` map, both uppercased. Skips blank
/// lines and `;` comments; tolerates a leading `*` on the command and arbitrary
/// whitespace padding.
fn parse_pgp(body: &str) -> FxHashMap<String, String> {
    let mut map = FxHashMap::default();
    for line in body.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') {
            continue;
        }
        let Some((alias, cmd)) = line.split_once(',') else {
            continue;
        };
        let alias = alias.trim().to_uppercase();
        let cmd = cmd.trim().trim_start_matches('*').trim().to_uppercase();
        if alias.is_empty() || cmd.is_empty() {
            continue;
        }
        map.insert(alias, cmd);
    }
    map
}

/// Append only these missing defaults, keeping the user's text and overrides.
fn append_inquiry_aliases(body: &str, map: &mut FxHashMap<String, String>) -> Option<String> {
    let defaults = default_map();
    let newline = if body.contains("\r\n") { "\r\n" } else { "\n" };
    let mut text = body.to_string();
    for alias in ["LS", "XC", "SP"] {
        if map.contains_key(alias) { continue; }
        if let Some(command) = defaults.get(alias) {
            if !text.is_empty() && !text.ends_with('\n') { text.push_str(newline); }
            text.push_str(&format!("{alias}, *{command}{newline}"));
            map.insert(alias.into(), command.clone());
        }
    }
    (text != body).then_some(text)
}

/// Serialize an `alias → command` map to `.pgp` text with a header and aligned
/// columns, sorted by alias for a stable, diffable file.
pub(super) fn to_pgp(map: &FxHashMap<String, String>) -> String {
    let mut rows: Vec<(&String, &String)> = map.iter().collect();
    rows.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = String::from(
        "; OpenCADStudio command aliases.\n\
         ; Format:  ALIAS,*COMMAND   (lines starting with ';' are comments)\n\
         ; Edit here or via the ALIASEDIT command. One alias per line.\n\n",
    );
    for (alias, cmd) in rows {
        out.push_str(&format!("{:<10}*{}\n", format!("{alias},"), cmd));
    }
    out
}

/// The built-in defaults, parsed from the embedded `.pgp`. Used when no user
/// file exists yet (or can't be reached, e.g. wasm).
fn default_map() -> FxHashMap<String, String> {
    parse_pgp(DEFAULT_ALIASES_PGP)
}

/// Sorted factory-default rows for the ALIASEDIT reset action.
pub(super) fn default_alias_rows() -> Vec<(String, String)> {
    let mut rows: Vec<(String, String)> = default_map().into_iter().collect();
    rows.sort_by(|a, b| a.0.cmp(&b.0));
    rows
}

/// Load the alias table at boot. Native reads `ocad.pgp`; web reads the same
/// text from `localStorage`. Missing or unavailable storage falls back to the
/// embedded defaults. The second value is a warning for the command line when
/// the user's file exists but cannot be used; that file is left as it is.
pub(super) fn load_aliases() -> (FxHashMap<String, String>, Option<String>) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        match alias_file_path() {
            Some(path) => load_alias_file(&path),
            None => (default_map(), None),
        }
    }

    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        else {
            return (default_map(), None);
        };
        let stored = storage.get_item(WEB_ALIAS_KEY).ok().flatten();
        let map = match stored {
            Some(body) => {
                let mut map = parse_pgp(&body);
                match read_alias_version_web() {
                    Some(seen) => {
                        // Only advance the version marker once the migrated table is
                        // actually stored, so a failed set_item leaves the marker
                        // behind and the merge is retried next launch.
                        if migrate_aliases(&mut map, seen)
                            && storage.set_item(WEB_ALIAS_KEY, &to_pgp(&map)).is_ok()
                        {
                            let _ = storage.set_item(
                                WEB_ALIAS_VERSION_KEY,
                                &DEFAULT_ALIASES_VERSION.to_string(),
                            );
                        }
                    }
                    // A missing marker means the stored table is current: a deleted
                    // alias must not come back (CD1-023).
                    None => {
                        let _ = storage.set_item(
                            WEB_ALIAS_VERSION_KEY,
                            &DEFAULT_ALIASES_VERSION.to_string(),
                        );
                    }
                }
                let current = storage.get_item(WEB_ALIAS_KEY).ok().flatten().unwrap_or(body);
                if let Some(text) = append_inquiry_aliases(&current, &mut map) {
                    let _ = storage.set_item(WEB_ALIAS_KEY, &text);
                }
                map
            }
            None => {
                let _ = storage.set_item(
                    WEB_ALIAS_VERSION_KEY,
                    &DEFAULT_ALIASES_VERSION.to_string(),
                );
                default_map()
            }
        };
        (map, None)
    }
}

/// The native load of the user's alias file at `path`. A missing file is seeded
/// from the shipped defaults. A file that exists but cannot be read as UTF-8
/// text, or cannot be read at all, is never overwritten: the session runs on the
/// defaults in memory and is told why (CD1-008).
#[cfg(not(target_arch = "wasm32"))]
fn load_alias_file(path: &Path) -> (FxHashMap<String, String>, Option<String>) {
    let body = match std::fs::read(path) {
        Ok(bytes) => match String::from_utf8(bytes) {
            Ok(text) => text,
            Err(_) => {
                return (
                    default_map(),
                    Some(unreadable_alias_warning(path, "it is not UTF-8 text")),
                );
            }
        },
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            // No file yet: copy the shipped default file, best-effort, and mark it
            // as current so a later upgrade merges only new aliases.
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(path, DEFAULT_ALIASES_PGP);
            let _ = std::fs::write(
                version_marker_for(path),
                DEFAULT_ALIASES_VERSION.to_string(),
            );
            return (default_map(), None);
        }
        Err(err) => {
            return (
                default_map(),
                Some(unreadable_alias_warning(path, &err.to_string())),
            );
        }
    };
    let mut map = parse_pgp(&body);
    let marker = version_marker_for(path);
    match read_alias_version(&marker) {
        // Merge the defaults added since the marker's version. Persist the merged
        // table, and only if that succeeds advance the marker, so a later launch
        // retries the merge (otherwise the new aliases would be lost for good while
        // the marker claimed they were delivered).
        Some(seen) => {
            if migrate_aliases(&mut map, seen)
                && std::fs::write(path, to_pgp(&map)).is_ok()
            {
                let _ = std::fs::write(&marker, DEFAULT_ALIASES_VERSION.to_string());
            }
        }
        // A missing or unreadable marker means the old table is current:
        // deleted old aliases must not come back.
        None => {
            let _ = std::fs::write(&marker, DEFAULT_ALIASES_VERSION.to_string());
        }
    }
    let current = std::fs::read_to_string(path).unwrap_or(body);
    if let Some(text) = append_inquiry_aliases(&current, &mut map) {
        let _ = crate::io::write_file_atomically(path, |file|
            std::io::Write::write_all(file, text.as_bytes()));
    }
    (map, None)
}

#[cfg(not(target_arch = "wasm32"))]
fn unreadable_alias_warning(path: &Path, reason: &str) -> String {
    format!(
        "Alias file {} cannot be used ({reason}). The shipped aliases are in use this session and the file is left unchanged.",
        path.display()
    )
}

/// Refuses to replace an alias file this session could not read: its bytes are
/// the user's own, and the table in memory is not a copy of them.
#[cfg(not(target_arch = "wasm32"))]
fn refuse_to_replace_unreadable(path: &Path) -> std::io::Result<()> {
    match std::fs::read(path) {
        Ok(bytes) => std::str::from_utf8(&bytes).map(|_| ()).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{} is not UTF-8 text, so it was left unchanged", path.display()),
            )
        }),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(err),
    }
}

/// Persist the alias table to native `ocad.pgp` or web `localStorage`.
pub(super) fn save_map(map: &FxHashMap<String, String>) -> std::io::Result<()> {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(path) = alias_file_path() else {
            return Ok(());
        };
        refuse_to_replace_unreadable(&path)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        return std::fs::write(path, to_pgp(map));
    }

    #[cfg(target_arch = "wasm32")]
    {
        let Some(storage) =
            web_sys::window().and_then(|window| window.local_storage().ok().flatten())
        else {
            return Ok(());
        };
        storage
            .set_item(WEB_ALIAS_KEY, &to_pgp(map))
            .map_err(|_| std::io::Error::other("browser alias storage unavailable"))?;
        return Ok(());
    }
}

impl OpenCADStudio {
    /// Rewrite the leading command token through the alias table, leaving any
    /// arguments after the first whitespace untouched. Returns `None` when the
    /// verb is not an alias, so the caller passes the original string through
    /// unchanged. Keyed uppercase so lowercase aliases from scripts/plugins
    /// (which bypass the command line's verb-uppercasing) still resolve.
    pub(super) fn resolve_alias(&self, cmd: &str) -> Option<String> {
        if self.command_aliases.is_empty() {
            return None;
        }
        let (verb, rest) = match cmd.split_once(char::is_whitespace) {
            Some((v, r)) => (v, Some(r)),
            None => (cmd, None),
        };
        let canon = self.command_aliases.get(&verb.to_uppercase())?;
        Some(match rest {
            Some(r) => format!("{canon} {r}"),
            None => canon.clone(),
        })
    }

    /// Replace the alias table (from the editor), persist it, and mirror it into
    /// the command line so autocomplete reflects the edits immediately. The table
    /// is updated even when the save fails; the save's result is returned.
    pub(super) fn set_command_aliases(
        &mut self,
        map: FxHashMap<String, String>,
    ) -> std::io::Result<()> {
        let saved = save_map(&map);
        self.command_line.command_aliases = map.clone();
        self.command_aliases = map;
        saved
    }

    /// Commit the alias-editor working rows to the table (Apply button): build a
    /// map from the rows, dropping incomplete ones, and persist + sync. Of two rows
    /// for one alias the first is kept (CD1-021). Leaves the editor open so the
    /// user can keep editing.
    pub(super) fn apply_alias_editor_rows(&mut self) -> std::io::Result<()> {
        let mut map: FxHashMap<String, String> = FxHashMap::default();
        for (alias, command) in &self.alias_editor_rows {
            if alias.trim().is_empty() || command.trim().is_empty() {
                continue;
            }
            map.entry(alias.trim().to_uppercase())
                .or_insert_with(|| command.trim().to_uppercase());
        }
        self.set_command_aliases(map)
    }

    /// Commit the working rows, discarding an unfinished draft and reporting
    /// duplicates. Shared by Apply and Apply-and-Exit. Mirrors
    /// `finish_shortcut_editor`. A save that fails is reported, and the applied
    /// line is not printed (CD1-009).
    pub(super) fn finish_alias_editor(&mut self) {
        if self.alias_pending_add && !self.alias_editor_rows.is_empty() {
            self.alias_editor_rows.remove(0);
            self.alias_pending_add = false;
            self.command_line
                .push_error(crate::tf!("Incomplete alias row discarded.").as_ref());
        }
        // The first row for an alias is the one kept; a later one is ignored, and
        // the message names both (CD1-021).
        let mut kept: FxHashMap<String, String> = FxHashMap::default();
        let mut ignored = Vec::new();
        for (alias, command) in &self.alias_editor_rows {
            let alias = alias.trim().to_uppercase();
            let command = command.trim().to_uppercase();
            if alias.is_empty() || command.is_empty() {
                continue;
            }
            match kept.get(&alias) {
                Some(first) => ignored.push(format!(
                    "{alias} (kept {alias} = {first}, ignored {alias} = {command})"
                )),
                None => {
                    kept.insert(alias, command);
                }
            }
        }
        if !ignored.is_empty() {
            self.command_line.push_error(
                crate::tf!("Duplicate alias(es) ignored on Apply: {}", ignored.join("; "))
                    .as_ref(),
            );
        }
        match self.apply_alias_editor_rows() {
            Ok(()) => self.command_line.push_info(
                crate::tf!("{} alias(es) applied.", self.command_aliases.len()).as_ref(),
            ),
            Err(err) => self.command_line.push_error(
                crate::tf!("ALIASEDIT: cannot save the alias file: {err}", err = err).as_ref(),
            ),
        }
    }

    /// Reset the working rows and live table to the shipped defaults.
    pub(super) fn reset_aliases_to_defaults(&mut self) {
        self.alias_editor_rows = default_alias_rows();
        self.alias_pending_add = false;
        self.alias_reset_confirm = false;
        if let Err(err) = self.apply_alias_editor_rows() {
            self.command_line.push_error(
                crate::tf!("ALIASEDIT: cannot save the alias file: {err}", err = err).as_ref(),
            );
        }
    }

    /// True when the working rows differ from the live table — the editor
    /// has un-applied changes a close would discard.
    pub(super) fn alias_editor_dirty(&self) -> bool {
        let rows: FxHashMap<String, String> = self
            .alias_editor_rows
            .iter()
            .filter_map(|(alias, command)| {
                let alias = alias.trim().to_uppercase();
                let command = command.trim().to_uppercase();
                (!alias.is_empty() && !command.is_empty()).then_some((alias, command))
            })
            .collect();
        rows != self.command_aliases
    }

    /// A pending add finishes once its draft row (row 0) has both an alias
    /// and a command; it then becomes a regular row. Called by the draft
    /// row's check button — typing alone never finishes it.
    pub(super) fn finish_pending_alias_add(&mut self) {
        if !self.alias_pending_add {
            return;
        }
        if let Some((alias, command)) = self.alias_editor_rows.first() {
            if !alias.trim().is_empty() && !command.trim().is_empty() {
                self.alias_pending_add = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn map(pairs: &[(&str, &str)]) -> FxHashMap<String, String> {
        pairs
            .iter()
            .map(|(a, c)| (a.to_string(), c.to_string()))
            .collect()
    }

    #[test]
    fn autocad_aliases_resolve_without_changing_existing_aliases() {
        let app = OpenCADStudio::new_for_test();
        for (alias, command) in [
            ("LS", "LIST"), ("XC", "XCLIP"), ("SP", "SPELL"),
        ] {
            assert_eq!(app.resolve_alias(alias).as_deref(), Some(command));
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn new_autocad_aliases_append_without_losing_comments_custom_aliases_or_order() {
        let original = "; keep this comment\r\nZZ, *LINE\r\n";
        let path = scratch_alias_file("autocad-append", original.as_bytes());
        std::fs::write(version_marker_for(&path), "14").unwrap();
        let (loaded, warning) = load_aliases();
        assert!(warning.is_none());
        assert_eq!(std::fs::read_to_string(&path).unwrap(),
            format!("{original}LS, *LIST\r\nXC, *XCLIP\r\nSP, *SPELL\r\n"));
        assert_eq!(loaded.get("ZZ").map(String::as_str), Some("LINE"));
        assert_eq!(loaded.get("LS").map(String::as_str), Some("LIST"));
        assert_eq!(loaded.get("XC").map(String::as_str), Some("XCLIP"));
        assert_eq!(loaded.get("SP").map(String::as_str), Some("SPELL"));
        let before = std::fs::read(&path).unwrap();
        let _ = load_aliases();
        assert_eq!(std::fs::read(&path).unwrap(), before);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        TEST_ALIAS_FILE.with(|file| *file.borrow_mut() = None);
    }

    /// An existing profile that predates the REDRAW and HB aliases gains exactly the
    /// new defaults, with every pre-existing mapping kept.
    #[test]
    fn migration_adds_new_defaults_preserving_existing() {
        let mut stored = map(&[("L", "LINE"), ("Z", "ZOOM"), ("HI", "HIDE")]);
        let changed = migrate_aliases(&mut stored, 0);
        assert!(changed, "migrating from v0 to v3 must add defaults");
        assert_eq!(stored.get("R").map(String::as_str), Some("REDRAW"));
        assert_eq!(stored.get("RA").map(String::as_str), Some("REDRAWALL"));
        assert_eq!(stored.get("RE").map(String::as_str), Some("REGEN"));
        assert_eq!(stored.get("REA").map(String::as_str), Some("REGENALL"));
        assert_eq!(stored.get("HB").map(String::as_str), Some("HATCHTOBACK"));
        // Existing entries must survive untouched.
        assert_eq!(stored.get("L").map(String::as_str), Some("LINE"));
        assert_eq!(stored.get("Z").map(String::as_str), Some("ZOOM"));
        assert_eq!(stored.get("HI").map(String::as_str), Some("HIDE"));
    }

    /// A user-defined mapping for an alias that collides with a new default is
    /// never overwritten by the migration.
    #[test]
    fn migration_preserves_user_override_of_new_alias() {
        let mut stored = map(&[("R", "REGEN")]);
        let changed = migrate_aliases(&mut stored, 0);
        assert!(changed);
        assert_eq!(
            stored.get("R").map(String::as_str),
            Some("REGEN"),
            "user's R=REGEN override must win over default R=REDRAW"
        );
    }

    /// A profile already at the current version is left untouched — deliberate
    /// removals are not resurrected on later launches.
    #[test]
    fn migration_is_noop_at_current_version() {
        let mut stored = map(&[("L", "LINE")]);
        let changed = migrate_aliases(&mut stored, DEFAULT_ALIASES_VERSION);
        assert!(
            !changed,
            "a current profile must not be re-migrated (preserves deletions)"
        );
        assert_eq!(stored.len(), 1);
        assert_eq!(stored.get("L").map(String::as_str), Some("LINE"));
    }

    /// Migrating a mid-range profile (one that saw v1) pulls in v2's and v3's
    /// additions, not hypothetical earlier ones.
    #[test]
    fn migration_from_version_one_adds_v2_and_v3_aliases() {
        let mut stored = map(&[("L", "LINE")]);
        let changed = migrate_aliases(&mut stored, 1);
        assert!(changed);
        assert_eq!(stored.get("R").map(String::as_str), Some("REDRAW"));
        assert_eq!(stored.get("RA").map(String::as_str), Some("REDRAWALL"));
        assert_eq!(stored.get("RE").map(String::as_str), Some("REGEN"));
        assert_eq!(stored.get("REA").map(String::as_str), Some("REGENALL"));
        assert_eq!(stored.get("HB").map(String::as_str), Some("HATCHTOBACK"));
    }

    /// Migrating a profile that saw v2 pulls in v3's HB addition only.
    #[test]
    fn migration_from_version_two_adds_v3_aliases() {
        let mut stored = map(&[("L", "LINE")]);
        let changed = migrate_aliases(&mut stored, 2);
        assert!(changed);
        assert_eq!(stored.get("R"), None);
        assert_eq!(stored.get("HB").map(String::as_str), Some("HATCHTOBACK"));
    }

    /// DTEXT is AutoCAD's name for TEXT; a profile that saw version 7 gains it.
    #[test]
    fn migration_from_version_seven_adds_dtext() {
        let mut stored = map(&[("L", "LINE")]);
        let changed = migrate_aliases(&mut stored, 7);
        assert!(changed);
        assert_eq!(stored.get("DTEXT").map(String::as_str), Some("TEXT"));
    }

    /// DOV is AutoCAD's alias for DIMOVERRIDE, shipped from version 10 on.
    #[test]
    fn shipped_default_maps_dov_to_dimoverride() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("DOV").map(String::as_str),
            Some("DIMOVERRIDE")
        );
    }

    /// A profile that saw version 9 gains DOV, and keeps its own DOV if it has one.
    #[test]
    fn migration_from_version_nine_adds_dov() {
        let mut stored = map(&[("L", "LINE")]);
        assert!(migrate_aliases(&mut stored, 9));
        assert_eq!(stored.get("DOV").map(String::as_str), Some("DIMOVERRIDE"));
        let mut own = map(&[("DOV", "DOVETAIL")]);
        migrate_aliases(&mut own, 9);
        assert_eq!(own.get("DOV").map(String::as_str), Some("DOVETAIL"));
    }

    /// 3F is AutoCAD's alias for 3DFACE, shipped from version 13 on.
    #[test]
    fn shipped_default_maps_3f_to_3dface() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("3F").map(String::as_str),
            Some("3DFACE")
        );
    }

    /// A profile that saw version 12 gains 3F, and keeps its own 3F if it has one.
    #[test]
    fn migration_from_version_twelve_adds_3f_and_keeps_a_user_3f() {
        let mut stored = map(&[("L", "LINE")]);
        assert!(migrate_aliases(&mut stored, 12));
        assert_eq!(stored.get("3F").map(String::as_str), Some("3DFACE"));
        assert_eq!(stored.get("CS"), None, "no CS alias is shipped");
        let mut own = map(&[("3F", "3FOO")]);
        migrate_aliases(&mut own, 12);
        assert_eq!(own.get("3F").map(String::as_str), Some("3FOO"));
    }

    /// -CH is AutoCAD's alias for CHANGE, shipped from version 14 on (PA1-017).
    #[test]
    fn shipped_default_maps_dash_ch_to_change() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("-CH").map(String::as_str),
            Some("CHANGE")
        );
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("CH").map(String::as_str),
            Some("PROPERTIES"),
            "CH stays PROPERTIES"
        );
    }

    /// Typed -CH starts CHANGE through the alias table (PA1-017).
    #[test]
    fn typed_dash_ch_starts_change() {
        let mut app = crate::app::OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        succeeds(&mut app, |a| a.dispatch_command("-CH"));
        let i = app.active_tab;
        assert_eq!(
            app.tabs[i].active_cmd.as_ref().map(|command| command.name()),
            Some("CHANGE")
        );
    }

    /// A profile that saw version 13 gains -CH, and keeps its own -CH if it has one.
    #[test]
    fn migration_from_version_thirteen_adds_dash_ch_and_keeps_a_user_one() {
        let mut stored = map(&[("L", "LINE")]);
        assert!(migrate_aliases(&mut stored, 13));
        assert_eq!(stored.get("-CH").map(String::as_str), Some("CHANGE"));
        let mut own = map(&[("-CH", "-CHPROP")]);
        migrate_aliases(&mut own, 13);
        assert_eq!(own.get("-CH").map(String::as_str), Some("-CHPROP"));
    }

    /// XB is AutoCAD's alias for XBIND; a profile that saw version 10 gains it.
    #[test]
    fn shipped_default_maps_xb_and_migration_adds_it() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("XB").map(String::as_str),
            Some("XBIND")
        );
        let mut stored = map(&[("L", "LINE")]);
        assert!(migrate_aliases(&mut stored, 10));
        assert_eq!(stored.get("XB").map(String::as_str), Some("XBIND"));
    }

    #[test]
    fn shipped_default_maps_dtext_to_text() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("DTEXT").map(String::as_str),
            Some("TEXT")
        );
    }

    /// U moves from UNDO to UNDO 1 for a profile that still holds the old default,
    /// and a U the user chose is kept.
    #[test]
    fn migration_points_an_old_default_u_at_undo_one() {
        let mut stored = map(&[("U", "UNDO")]);
        assert!(migrate_aliases(&mut stored, 8));
        assert_eq!(stored.get("U").map(String::as_str), Some("UNDO 1"));
        let mut chosen = map(&[("U", "UNDERLAY")]);
        migrate_aliases(&mut chosen, 8);
        assert_eq!(chosen.get("U").map(String::as_str), Some("UNDERLAY"));
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("U").map(String::as_str),
            Some("UNDO 1")
        );
    }

    /// The shipped table maps LA to LAYER, AutoCAD's alias for the layer command.
    #[test]
    fn shipped_default_maps_la_to_layer() {
        assert_eq!(parse_pgp(DEFAULT_ALIASES_PGP).get("LA").map(String::as_str), Some("LAYER"));
    }

    /// A profile that still holds the old shipped LA (LAYERS) moves to LAYER.
    #[test]
    fn migration_points_an_old_default_la_at_layer() {
        let mut stored = map(&[("LA", "LAYERS"), ("L", "LINE")]);
        let changed = migrate_aliases(&mut stored, 6);
        assert!(changed);
        assert_eq!(stored.get("LA").map(String::as_str), Some("LAYER"));
        assert_eq!(stored.get("L").map(String::as_str), Some("LINE"));
    }

    /// A user's own LA target is kept, and a profile that deleted LA is not
    /// given it back.
    #[test]
    fn migration_keeps_a_user_chosen_la_and_a_deleted_la() {
        let mut own = map(&[("LA", "LAYOUT")]);
        migrate_aliases(&mut own, 6);
        assert_eq!(own.get("LA").map(String::as_str), Some("LAYOUT"));
        let mut deleted = map(&[("L", "LINE")]);
        migrate_aliases(&mut deleted, 6);
        assert_eq!(deleted.get("LA"), None);
    }

    /// The shipped table maps LE to QLEADER, AutoCAD's quick leader.
    #[test]
    fn shipped_default_maps_le_to_qleader() {
        assert_eq!(
            parse_pgp(DEFAULT_ALIASES_PGP).get("LE").map(String::as_str),
            Some("QLEADER")
        );
    }

    /// A profile that still holds the old shipped LE (LEADER) moves to QLEADER.
    #[test]
    fn migration_points_an_old_default_le_at_qleader() {
        let mut stored = map(&[("LE", "LEADER"), ("L", "LINE")]);
        assert!(migrate_aliases(&mut stored, 9));
        assert_eq!(stored.get("LE").map(String::as_str), Some("QLEADER"));
        assert_eq!(stored.get("L").map(String::as_str), Some("LINE"));
    }

    /// A user's own LE target is kept.
    #[test]
    fn migration_keeps_a_user_chosen_le() {
        let mut own = map(&[("LE", "LINE")]);
        migrate_aliases(&mut own, 9);
        assert_eq!(own.get("LE").map(String::as_str), Some("LINE"));
    }

    /// A scratch alias file for one test, in its own directory.
    #[cfg(not(target_arch = "wasm32"))]
    fn scratch_alias_file(name: &str, body: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("ocs-alias-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let path = dir.join("ocad.pgp");
        std::fs::write(&path, body).expect("scratch alias file");
        TEST_ALIAS_FILE.with(|file| *file.borrow_mut() = Some(path.clone()));
        path
    }

    /// A user file that is not UTF-8 text (Windows-1256 comments, say) is never
    /// replaced by the shipped defaults: its bytes are left as they are, the
    /// session runs on the defaults, and the user is told why (CD1-008).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn an_alias_file_that_is_not_utf8_is_left_byte_for_byte() {
        let bytes = [0xFF, 0xFE, b'L', b',', b'*', b'L', b'I', b'N', b'E'];
        let path = scratch_alias_file("not-utf8", &bytes);

        let (loaded, warning) = load_aliases();
        assert_eq!(std::fs::read(&path).expect("file kept"), bytes);
        assert_eq!(loaded, default_map());
        assert!(warning.is_some_and(|w| w.contains("not UTF-8")));

        // Saving the table in memory must not replace the user's bytes either.
        assert!(save_map(&loaded).is_err());
        assert_eq!(std::fs::read(&path).expect("file kept"), bytes);
        let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
    }

    /// A file with no version marker is the current table: a deleted alias does
    /// not come back on load; only the new inquiry defaults are appended (CD1-023).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_missing_version_marker_does_not_bring_back_a_deleted_alias() {
        let path = scratch_alias_file("no-marker", b"L,*LINE\n");

        let (loaded, warning) = load_aliases();
        assert!(warning.is_none());
        assert_eq!(loaded.get("L").map(String::as_str), Some("LINE"));
        assert!(!loaded.contains_key("HB"), "HB was deleted and is not added back");
        assert_eq!(
            read_alias_version(&version_marker_for(&path)),
            Some(DEFAULT_ALIASES_VERSION)
        );
        assert_eq!(std::fs::read_to_string(&path).expect("file"),
            "L,*LINE\nLS, *LIST\nXC, *XCLIP\nSP, *SPELL\n");
        let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
    }

    /// A marker that names an older version still merges the defaults added since.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_version_marker_still_merges_the_defaults_added_since() {
        let path = scratch_alias_file("old-marker", b"L,*LINE\n");
        std::fs::write(version_marker_for(&path), "11").expect("marker");

        let (loaded, _) = load_aliases();
        assert_eq!(loaded.get("PA").map(String::as_str), Some("PASTESPEC"));
        assert_eq!(
            read_alias_version(&version_marker_for(&path)),
            Some(DEFAULT_ALIASES_VERSION)
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("scratch directory"));
    }

    /// Apply reports a save that fails and prints no applied line; the table in
    /// memory is still updated (CD1-009).
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn a_failed_alias_save_is_reported_not_called_applied() {
        let mut app = OpenCADStudio::new_for_test();
        // A directory cannot be written as the alias file.
        let dir = std::env::temp_dir().join(format!("ocs-alias-dir-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        TEST_ALIAS_FILE.with(|file| *file.borrow_mut() = Some(dir.clone()));
        app.alias_editor_rows = vec![("L".into(), "LINE".into())];

        app.finish_alias_editor();

        let history = app.command_line.history_plain_text();
        assert!(history.contains("ALIASEDIT: cannot save the alias file"), "{history}");
        assert!(!history.contains("alias(es) applied"), "{history}");
        assert_eq!(app.command_aliases.get("L").map(String::as_str), Some("LINE"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Two rows for one alias: the first is kept and the message names the alias
    /// and the command kept (CD1-021).
    #[test]
    fn a_duplicate_alias_row_keeps_the_first_and_names_it() {
        let mut app = OpenCADStudio::new_for_test();
        app.alias_editor_rows = vec![("L".into(), "LINE".into()), ("l".into(), "CIRCLE".into())];

        app.finish_alias_editor();

        assert_eq!(app.command_aliases.get("L").map(String::as_str), Some("LINE"));
        let history = app.command_line.history_plain_text();
        assert!(history.contains("kept L = LINE"), "{history}");
    }
}
