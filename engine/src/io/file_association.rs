//! Registration of this app as a handler for .dwg / .dxf, so it is offered in
//! the OS "Open with" lists. The FILEASSOC command and the Options
//! file-association control use it. Choosing the default handler is left to
//! the OS.
//!
//! Each OS keeps its own handler records, so the platform code lives in the
//! `linux_impl` and `windows_impl` modules below.

/// Reverse-DNS app id, shared by the Linux desktop-file name and the Wayland
/// window app_id. Matches the installed `*.desktop` basename.
#[cfg(target_os = "linux")]
pub(crate) const APP_ID: &str = "io.github.HakanSeven12.OpenCadStudio";

/// Silently register this app as *a* handler (not necessarily the default) for
/// .dwg / .dxf, so it appears in the OS "Open with" list. It changes no
/// defaults and shows no UI — it just makes the running binary discoverable as
/// a handler, which the installers already do for installed builds but the
/// portable .exe / AppImage otherwise lack.
///
/// Idempotent and best-effort; safe to call on every launch. Runs synchronously
/// (registry / small file writes), so callers should invoke it off the UI
/// thread.
pub fn register_as_handler() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::register_handler()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::register_handler()
    }
    #[cfg(target_os = "macos")]
    {
        // .app bundles are registered with LaunchServices automatically when
        // first launched or moved (it scans Info.plist's CFBundleDocumentTypes),
        // so there is nothing to do at runtime.
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(())
    }
}

/// Remove this app's file-handler registration (the inverse of
/// [`register_as_handler`]) so it no longer claims .dwg/.dxf/.bak. Best-effort.
pub fn unregister_handler() -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        windows_impl::unregister_handler()
    }
    #[cfg(target_os = "linux")]
    {
        linux_impl::unregister_handler()
    }
    #[cfg(target_os = "macos")]
    {
        Ok(())
    }
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    {
        Ok(())
    }
}

/// Register (or refresh) the OS file-manager integration for DWG/DXF, so files
/// show OCS thumbnails (embedded preview) or, when there is none, a distinct
/// OCS DWG/DXF icon. Idempotent, best-effort, silent. On Linux this writes a
/// freedesktop `.thumbnailer` (pointing at this binary's `--dwg-thumbnail` mode)
/// plus the mimetype icons under `$XDG_DATA_HOME`; on Windows it registers the
/// bundled thumbnail-provider DLL.
#[cfg_attr(target_arch = "wasm32", allow(dead_code))]
pub fn install_thumbnailer() {
    #[cfg(target_os = "linux")]
    {
        let _ = linux_impl::install_thumbnailer();
        let _ = linux_impl::install_mime_icons();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = windows_impl::install_thumbnailer();
    }
    // macOS: the QuickLook thumbnail extension is bundled inside the .app and
    // registered by LaunchServices automatically — nothing to do at runtime.
}

// ── Windows ────────────────────────────────────────────────────────────────

#[cfg(target_os = "windows")]
mod windows_impl {
    use std::os::windows::ffi::OsStrExt;

    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW, HKEY, HKEY_CURRENT_USER,
        KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    /// The `Applications\` handler name the installer gives the product's exe.
    pub(super) const INSTALLED_EXE_NAME: &str = "TYREXCAD.exe";
    /// The exe name builds before the TYREX rename used; its keys are still cleaned up.
    pub(super) const LEGACY_EXE_NAME: &str = "OpenCADStudio.exe";

    /// The handler name for a running program: its file name, so a build
    /// registers under the name it actually runs as.
    pub(super) fn handler_name(exe: &std::path::Path) -> Option<&str> {
        exe.file_name()?.to_str()
    }

    /// Every `Applications\` handler name unregister removes: the running
    /// program's, the installed name and the legacy name, each once.
    pub(super) fn handler_names_to_remove(running: &str) -> Vec<&str> {
        let mut names: Vec<&str> = Vec::new();
        for name in [running, INSTALLED_EXE_NAME, LEGACY_EXE_NAME] {
            if !names.iter().any(|known| known.eq_ignore_ascii_case(name)) {
                names.push(name);
            }
        }
        names
    }

    #[cfg(test)]
    mod registration_name_tests {
        use super::{handler_name, handler_names_to_remove, INSTALLED_EXE_NAME, LEGACY_EXE_NAME};
        use std::path::Path;

        /// The name is the running program's file name, so the installed build
        /// registers as `TYREXCAD.exe` and a build under another name as itself.
        #[test]
        fn the_handler_name_is_the_running_programs_file_name() {
            assert_eq!(
                handler_name(Path::new(r"C:\Program Files\TYREX CAD\TYREXCAD.exe")),
                Some("TYREXCAD.exe")
            );
            assert_eq!(
                handler_name(Path::new(r"L:\build\release\OpenCADStudio.exe")),
                Some("OpenCADStudio.exe")
            );
            assert_eq!(handler_name(Path::new(r"C:\")), None);
        }

        /// Unregister removes the running name, the installed name and the
        /// legacy name, each once, whichever of them is running.
        #[test]
        fn unregister_removes_the_running_installed_and_legacy_names() {
            assert_eq!(
                handler_names_to_remove("TYREXCAD.exe"),
                ["TYREXCAD.exe", "OpenCADStudio.exe"]
            );
            assert_eq!(
                handler_names_to_remove("OpenCADStudio.exe"),
                ["OpenCADStudio.exe", "TYREXCAD.exe"]
            );
            assert_eq!(
                handler_names_to_remove("tyrexcad.exe"),
                ["tyrexcad.exe", "OpenCADStudio.exe"]
            );
            assert_eq!(
                handler_names_to_remove("Other.exe"),
                ["Other.exe", INSTALLED_EXE_NAME, LEGACY_EXE_NAME]
            );
        }
    }

    /// Remove the per-user keys this app created — undoes [`register_handler`].
    /// Best-effort: leaves the shared `.dwg/.dxf/.bak` OpenWithProgids values
    /// (they point at now-deleted ProgIDs, which Windows simply ignores).
    pub(super) fn unregister_handler() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let running = handler_name(&exe).ok_or("the running program has no file name")?;
        let mut keys: Vec<String> = handler_names_to_remove(running)
            .into_iter()
            .map(|name| format!(r"Software\Classes\Applications\{name}"))
            .collect();
        keys.extend(
            [
                r"Software\Classes\OpenCADStudio.DWG",
                r"Software\Classes\OpenCADStudio.DXF",
                r"Software\Classes\OpenCADStudio.BAK",
                r"Software\Open CAD Studio",
            ]
            .map(String::from),
        );
        for key in keys {
            let w = wide(&key);
            unsafe {
                RegDeleteTreeW(HKEY_CURRENT_USER, w.as_ptr());
            }
        }
        // Also drop the DWG thumbnail-provider registration.
        for key in [
            format!(r"Software\Classes\CLSID\{THUMB_CLSID}"),
            format!(r"Software\Classes\.dwg\ShellEx\{THUMB_IID}"),
        ] {
            let w = wide(&key);
            unsafe {
                RegDeleteTreeW(HKEY_CURRENT_USER, w.as_ptr());
            }
        }
        Ok(())
    }

    fn wide(s: &str) -> Vec<u16> {
        std::ffi::OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    // Create `subkey` under HKCU and write `data` into `value` (None = the key's
    // default value), as a REG_SZ string.
    fn set_string(subkey: &str, value: Option<&str>, data: &str) -> Result<(), String> {
        let subkey_w = wide(subkey);
        let mut hkey: HKEY = std::ptr::null_mut();
        let rc = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                subkey_w.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                std::ptr::null(),
                &mut hkey,
                std::ptr::null_mut(),
            )
        };
        if rc != 0 {
            return Err(format!("RegCreateKeyExW failed ({rc}) for {subkey}"));
        }
        let name_w = value.map(wide);
        let name_ptr = name_w.as_ref().map_or(std::ptr::null(), |v| v.as_ptr());
        let data_w = wide(data);
        // cbData counts bytes including the trailing NUL that `wide` appended.
        let cb = (data_w.len() * std::mem::size_of::<u16>()) as u32;
        let rc = unsafe {
            RegSetValueExW(hkey, name_ptr, 0, REG_SZ, data_w.as_ptr() as *const u8, cb)
        };
        unsafe { RegCloseKey(hkey) };
        if rc != 0 {
            return Err(format!("RegSetValueExW failed ({rc}) for {subkey}"));
        }
        Ok(())
    }

    /// CLSID of the DWG thumbnail provider (must match `dwg-thumbnailer-win`).
    const THUMB_CLSID: &str = "{8F2A9C41-3B6E-4E2D-9C7A-1E0B5D6F42AA}";
    /// The shell interface id Explorer looks up under `.dwg\ShellEx`.
    const THUMB_IID: &str = "{e357fccd-a995-4576-b01f-234630154e96}";

    /// Register the bundled DWG thumbnail provider DLL under `HKCU` — the same
    /// keys `regsvr32` would write, but per-user (no admin) and driven by this
    /// app on startup. No-op if `dwg_thumbnailer_win.dll` isn't shipped next to
    /// the exe. Idempotent (the values are stable across launches).
    pub(super) fn install_thumbnailer() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let dll = exe
            .parent()
            .ok_or("no executable directory")?
            .join("dwg_thumbnailer_win.dll");
        if !dll.exists() {
            return Ok(()); // provider DLL not bundled — nothing to register
        }
        let dll = dll.to_string_lossy();
        let clsid_base = format!(r"Software\Classes\CLSID\{THUMB_CLSID}");
        set_string(
            &clsid_base,
            None,
            &format!("{} DWG Thumbnail Provider", crate::brand::PRODUCT_NAME),
        )?;
        set_string(&format!(r"{clsid_base}\InprocServer32"), None, &dll)?;
        set_string(
            &format!(r"{clsid_base}\InprocServer32"),
            Some("ThreadingModel"),
            "Apartment",
        )?;
        // Another program's .dwg thumbnail handler is left in place: this app
        // does not replace it silently on every launch.
        let owner = dwg_thumbnail_handler();
        if should_claim_dwg_thumbnails(owner.as_deref()) {
            set_string(
                &format!(r"Software\Classes\.dwg\ShellEx\{THUMB_IID}"),
                None,
                THUMB_CLSID,
            )?;
        } else {
            log::info!(
                "DWG thumbnails stay with the handler {}; not replaced",
                owner.unwrap_or_default()
            );
        }
        Ok(())
    }

    /// Whether this app's provider should take the `.dwg` thumbnail slot, given
    /// the handler CLSID that is registered there now (if any).
    fn should_claim_dwg_thumbnails(current: Option<&str>) -> bool {
        match current {
            None => true,
            Some(owner) => owner.eq_ignore_ascii_case(THUMB_CLSID),
        }
    }

    /// The handler CLSID registered for `.dwg` thumbnails under HKCU, when one is set.
    fn dwg_thumbnail_handler() -> Option<String> {
        use windows_sys::Win32::System::Registry::{RegGetValueW, RRF_RT_REG_SZ};
        let subkey = wide(&format!(r"Software\Classes\.dwg\ShellEx\{THUMB_IID}"));
        let mut bytes: u32 = 0;
        // SAFETY: the subkey is NUL-terminated; a null data pointer asks for the size only.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut bytes,
            )
        };
        if rc != 0 || bytes < 2 {
            return None;
        }
        let mut buffer = vec![0u16; (bytes as usize).div_ceil(2)];
        // SAFETY: the buffer holds `bytes` bytes, as the size query reported.
        let rc = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                std::ptr::null(),
                RRF_RT_REG_SZ,
                std::ptr::null_mut(),
                buffer.as_mut_ptr().cast(),
                &mut bytes,
            )
        };
        if rc != 0 {
            return None;
        }
        let text = String::from_utf16_lossy(&buffer);
        Some(text.trim_end_matches('\0').to_string())
    }

    #[cfg(test)]
    mod thumbnail_owner_tests {
        use super::{should_claim_dwg_thumbnails, THUMB_CLSID};

        /// An empty slot, or one this app already owns, is ours to set.
        #[test]
        fn an_empty_or_our_own_thumbnail_slot_is_claimed() {
            assert!(should_claim_dwg_thumbnails(None));
            assert!(should_claim_dwg_thumbnails(Some(THUMB_CLSID)));
            assert!(should_claim_dwg_thumbnails(Some(THUMB_CLSID.to_lowercase().as_str())));
        }

        /// Another program's handler is not overwritten.
        #[test]
        fn another_programs_thumbnail_handler_is_not_replaced() {
            assert!(!should_claim_dwg_thumbnails(Some("{11111111-2222-3333-4444-555555555555}")));
        }
    }

    /// Create a per-user ProgID (`HKCU\Software\Classes\<progid>`) with an icon
    /// and an open command, mirroring one of the MSI's per-machine ProgIDs.
    fn register_progid(exe: &str, progid: &str, description: &str) -> Result<(), String> {
        let base = format!(r"Software\Classes\{progid}");
        set_string(&base, None, description)?;
        set_string(&format!(r"{base}\DefaultIcon"), None, &format!("\"{exe}\",0"))?;
        set_string(
            &format!(r"{base}\shell\open\command"),
            None,
            &format!("\"{exe}\" \"%1\""),
        )?;
        Ok(())
    }

    /// Register the running .exe (per-user, HKCU) so the portable build matches
    /// what the MSI provides machine-wide:
    ///   * an `Applications\<exe file name>` entry → listed under "Open with";
    ///   * ProgIDs + a Capabilities / RegisteredApplications block → the app is
    ///     a default-app candidate, so the in-app "set as default" prompt's OS
    ///     dialog (LaunchAdvancedAssociationUI "Open CAD Studio") finds it.
    pub(super) fn register_handler() -> Result<(), String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let name = handler_name(&exe).ok_or("the running program has no file name")?;
        let exe = exe.to_string_lossy().to_string();
        let product = crate::brand::product_label();

        // ── "Open with" exe listing ─────────────────────────────────────────
        let app_base = format!(r"Software\Classes\Applications\{name}");
        set_string(
            &format!(r"{app_base}\shell\open\command"),
            None,
            &format!("\"{exe}\" \"%1\""),
        )?;
        set_string(&app_base, Some("FriendlyAppName"), &product)?;
        // DefaultIcon is what Windows uses to show the app icon in the
        // "Open with" context-menu list and the "Choose another app" picker.
        set_string(
            &format!(r"{app_base}\DefaultIcon"),
            None,
            &format!("\"{exe}\",0"),
        )?;
        // Listing the extensions under SupportedTypes is what makes the app
        // appear in the "Open with → Choose another app" picker for them.
        set_string(&format!(r"{app_base}\SupportedTypes"), Some(".dwg"), "")?;
        set_string(&format!(r"{app_base}\SupportedTypes"), Some(".dxf"), "")?;
        // `.bak` copies hold verbatim DWG/DXF content and open the same way.
        set_string(&format!(r"{app_base}\SupportedTypes"), Some(".bak"), "")?;

        // ── ProgIDs (per-user mirror of the MSI's) ──────────────────────────
        // The Capabilities entries below point at these, and they must resolve
        // to a real open command for "set as default" to apply them.
        register_progid(&exe, "OpenCADStudio.DWG", "DWG Drawing")?;
        register_progid(&exe, "OpenCADStudio.DXF", "DXF Drawing")?;
        register_progid(&exe, "OpenCADStudio.BAK", "CAD Backup")?;
        // Also offer the ProgIDs in each extension's Open-with list.
        set_string(
            r"Software\Classes\.dwg\OpenWithProgids",
            Some("OpenCADStudio.DWG"),
            "",
        )?;
        set_string(
            r"Software\Classes\.dxf\OpenWithProgids",
            Some("OpenCADStudio.DXF"),
            "",
        )?;
        set_string(
            r"Software\Classes\.bak\OpenWithProgids",
            Some("OpenCADStudio.BAK"),
            "",
        )?;

        // ── Capabilities + RegisteredApplications ───────────────────────────
        // Mirrors the MSI's DefaultPrograms component, but per-user, so the
        // portable build is a Default-Apps candidate too. The value name in
        // RegisteredApplications must equal the name passed to
        // LaunchAdvancedAssociationUI ("Open CAD Studio").
        const CAP: &str = r"Software\Open CAD Studio\Capabilities";
        set_string(CAP, Some("ApplicationName"), &product)?;
        set_string(
            CAP,
            Some("ApplicationDescription"),
            "2D/3D CAD application for DWG and DXF drawings.",
        )?;
        set_string(&format!(r"{CAP}\FileAssociations"), Some(".dwg"), "OpenCADStudio.DWG")?;
        set_string(&format!(r"{CAP}\FileAssociations"), Some(".dxf"), "OpenCADStudio.DXF")?;
        set_string(&format!(r"{CAP}\FileAssociations"), Some(".bak"), "OpenCADStudio.BAK")?;
        set_string(
            r"Software\RegisteredApplications",
            Some("Open CAD Studio"),
            r"Software\Open CAD Studio\Capabilities",
        )?;
        Ok(())
    }
}

// ── Linux ──────────────────────────────────────────────────────────────────

#[cfg(target_os = "linux")]
mod linux_impl {
    use super::APP_ID;
    use std::path::{Path, PathBuf};

    /// Write (idempotently) a `.thumbnailer` that points this binary's
    /// `--dwg-thumbnail` mode at DWG MIME types, so file managers render the
    /// embedded preview. `~/.local/bin` need not be on PATH — the entry uses the
    /// binary's absolute path (or `$APPIMAGE`).
    pub(super) fn install_thumbnailer() -> Result<(), String> {
        let exec = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .ok_or("could not determine the executable path")?;
        let exec = exec.to_string_lossy();
        let dir = data_home()?.join("thumbnailers");
        let path = dir.join(format!("{APP_ID}-dwg.thumbnailer"));
        let contents = format!(
            "[Thumbnailer Entry]\n\
             TryExec={exec}\n\
             Exec={exec} --dwg-thumbnail %i %o %s\n\
             MimeType=image/vnd.dwg;image/x-dwg;application/x-dwg;application/acad;application/x-autocad;\n"
        );
        // Unchanged since last launch → skip the write.
        if std::fs::read_to_string(&path).ok().as_deref() == Some(contents.as_str()) {
            return Ok(());
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        std::fs::write(&path, &contents).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Write a user-level .desktop file pointing at the running binary, then
    /// refresh the MIME cache so file managers list us under "Open with".
    /// Skipped when a system package already registered the app, so we don't
    /// shadow a distro-provided desktop entry.
    pub(super) fn register_handler() -> Result<(), String> {
        // High-priority CAD magic so DWG/DXF content (including `.bak` copies)
        // resolves to image/vnd.dwg / image/vnd.dxf even though the freedesktop
        // `*.bak` glob would otherwise tag it application/x-trash (#205).
        install_cad_mime();

        // A system install already lists us — leave it alone.
        let data_dirs = std::env::var("XDG_DATA_DIRS")
            .unwrap_or_else(|_| "/usr/local/share:/usr/share".to_string());
        let already_system = data_dirs.split(':').filter(|d| !d.is_empty()).any(|d| {
            Path::new(d)
                .join("applications")
                .join(format!("{APP_ID}.desktop"))
                .exists()
        });
        if already_system {
            return Ok(());
        }

        // Prefer the AppImage path ($APPIMAGE) — current_exe() points inside the
        // transient mount and isn't a stable command to launch later.
        let exec = std::env::var_os("APPIMAGE")
            .map(PathBuf::from)
            .or_else(|| std::env::current_exe().ok())
            .ok_or("could not determine the executable path")?;
        let exec = exec.to_string_lossy();

        let apps = data_home()?.join("applications");
        let desktop_path = apps.join(format!("{APP_ID}.desktop"));

        let product = crate::brand::product_label();
        let contents = format!(
            "[Desktop Entry]\n\
             Name={product}\n\
             Comment=A CAD application for 2D/3D drawing and design\n\
             Exec={exec} %F\n\
             Icon={APP_ID}\n\
             Terminal=false\n\
             Type=Application\n\
             Categories=Graphics;Engineering;\n\
             MimeType=image/vnd.dwg;image/vnd.dxf;\n\
             Keywords=CAD;DWG;DXF;drawing;design;\n\
             StartupWMClass=OpenCADStudio\n"
        );

        // The icon is checked first and on its own. It and the .desktop entry
        // change for different reasons — the entry only when this text does,
        // the icon whenever the logo is redrawn — so gating the icon on the
        // entry meant a new logo never reached the theme after the entry had
        // been written once. `install_icon` compares bytes itself, so this
        // costs a read when nothing has changed.
        install_icon()?;

        // Nothing changed since last launch → skip the write and the (slow)
        // desktop-database refresh.
        if std::fs::read_to_string(&desktop_path).ok().as_deref() == Some(contents.as_str()) {
            return Ok(());
        }

        std::fs::create_dir_all(&apps).map_err(|e| e.to_string())?;
        std::fs::write(&desktop_path, &contents).map_err(|e| e.to_string())?;

        // Best-effort: refresh the MIME→app cache. Absent on minimal systems.
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps)
            .status();
        Ok(())
    }

    /// Remove the .desktop entry and the CAD mime package, then refresh the
    /// caches — undoes [`register_handler`]. Best-effort; missing files are fine.
    pub(super) fn unregister_handler() -> Result<(), String> {
        let apps = data_home()?.join("applications");
        let _ = std::fs::remove_file(apps.join(format!("{APP_ID}.desktop")));
        let _ = std::process::Command::new("update-desktop-database")
            .arg(&apps)
            .status();

        let home = data_home()?;
        let _ = std::fs::remove_file(home.join("mime/packages").join(format!("{APP_ID}-cad.xml")));
        let _ = std::process::Command::new("update-mime-database")
            .arg(home.join("mime"))
            .status();
        Ok(())
    }

    /// Install a high-priority shared-mime-info magic rule so DWG/DXF *content*
    /// is recognised regardless of extension. Without it a `.bak` copy matches
    /// the freedesktop `*.bak` glob (application/x-trash) and never reaches us;
    /// the magic (priority 90) beats that glob so DWG/DXF backups open with the
    /// app. Best-effort + idempotent (skips the slow DB refresh when unchanged).
    fn install_cad_mime() {
        let Ok(home) = data_home() else { return };
        let pkgs = home.join("mime/packages");
        let xml_path = pkgs.join(format!("{APP_ID}-cad.xml"));
        // The `*.bak` glob is what makes file managers (GIO/Nautilus key off the
        // extension, not content) open DWG/DXF backups with us — but it would
        // mislabel every OTHER app's `.bak` files too. So only claim it once the
        // user has actually made us the default for DWG (i.e. granted the file
        // association). The content magic below is always safe.
        let bak_glob = if is_default_for_dwg() {
            "    <glob pattern=\"*.bak\" weight=\"60\"/>\n"
        } else {
            ""
        };
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<mime-info xmlns="http://www.freedesktop.org/standards/shared-mime-info">
  <mime-type type="image/vnd.dwg">
{bak_glob}    <magic priority="100"><match value="AC10" type="string" offset="0"/></magic>
  </mime-type>
  <mime-type type="image/vnd.dxf">
{bak_glob}    <magic priority="100"><match value="AutoCAD Binary DXF" type="string" offset="0"/></magic>
  </mime-type>
</mime-info>
"#
        );
        if std::fs::read_to_string(&xml_path).ok().as_deref() == Some(xml.as_str()) {
            return;
        }
        if std::fs::create_dir_all(&pkgs).is_ok() && std::fs::write(&xml_path, &xml).is_ok() {
            let _ = std::process::Command::new("update-mime-database")
                .arg(home.join("mime"))
                .status();
        }
    }

    /// Whether the user has already made us the default app for DWG drawings
    /// (i.e. granted the file association). Used to decide whether to claim the
    /// generic `*.bak` extension for DWG/DXF backups (#205).
    fn is_default_for_dwg() -> bool {
        let cfg = std::env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")));
        let Some(cfg) = cfg else { return false };
        let Ok(body) = std::fs::read_to_string(cfg.join("mimeapps.list")) else {
            return false;
        };
        let target = format!("{APP_ID}.desktop");
        body.lines().any(|l| {
            let l = l.trim();
            l.starts_with("image/vnd.dwg=") && l.contains(&target)
        })
    }

    /// Write the app SVG icon into the user's hicolor icon theme so that the
    /// named `Icon={APP_ID}` entry in the .desktop file resolves correctly in
    /// file managers and the "Open with" picker. Skipped when the icon is
    /// already up-to-date; best-effort icon-cache refresh afterwards.
    fn install_icon() -> Result<(), String> {
        static LOGO_SVG: &[u8] = include_bytes!("../../assets/brand/tyrex_mark.svg");

        let icon_dir = data_home()?.join("icons/hicolor/scalable/apps");
        let icon_path = icon_dir.join(format!("{APP_ID}.svg"));

        // Skip write when the on-disk file is already identical.
        if std::fs::read(&icon_path).ok().as_deref() == Some(LOGO_SVG) {
            return Ok(());
        }

        std::fs::create_dir_all(&icon_dir).map_err(|e| e.to_string())?;
        std::fs::write(&icon_path, LOGO_SVG).map_err(|e| e.to_string())?;

        // Refresh the icon cache so desktop environments pick up the new file.
        let hicolor = data_home()
            .map(|d| d.join("icons/hicolor"))
            .unwrap_or_default();
        let _ = std::process::Command::new("gtk-update-icon-cache")
            .args(["--force", "--quiet", &hicolor.to_string_lossy()])
            .status();
        Ok(())
    }

    /// Install the OCS DWG/DXF file-type icons into the user's hicolor theme
    /// (`mimetypes/image-vnd.dwg.svg`, `...dxf.svg`), so file managers show a
    /// distinct icon for DWG/DXF files that have no thumbnail. Idempotent.
    pub(super) fn install_mime_icons() -> Result<(), String> {
        static DWG_ICON: &[u8] = include_bytes!("../../assets/mimetypes/image-vnd.dwg.svg");
        static DXF_ICON: &[u8] = include_bytes!("../../assets/mimetypes/image-vnd.dxf.svg");

        let dir = data_home()?.join("icons/hicolor/scalable/mimetypes");
        let mut changed = false;
        for (name, bytes) in [
            ("image-vnd.dwg.svg", DWG_ICON),
            ("image-vnd.dxf.svg", DXF_ICON),
        ] {
            let path = dir.join(name);
            if std::fs::read(&path).ok().as_deref() == Some(bytes) {
                continue;
            }
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            std::fs::write(&path, bytes).map_err(|e| e.to_string())?;
            changed = true;
        }
        if changed {
            let hicolor = data_home()
                .map(|d| d.join("icons/hicolor"))
                .unwrap_or_default();
            let _ = std::process::Command::new("gtk-update-icon-cache")
                .args(["--force", "--quiet", &hicolor.to_string_lossy()])
                .status();
        }
        Ok(())
    }

    fn data_home() -> Result<PathBuf, String> {
        std::env::var_os("XDG_DATA_HOME")
            .map(PathBuf::from)
            .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
            .ok_or_else(|| "neither XDG_DATA_HOME nor HOME is set".to_string())
    }
}
