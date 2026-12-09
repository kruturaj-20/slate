use std::path::{Path, PathBuf};

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const WINDOWS_RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
const WINDOWS_RUN_VALUE: &str = "Slate";
#[cfg_attr(target_os = "windows", allow(dead_code))]
const AUTOSTART_APP_ID: &str = "com.kruturaj.slate";

/// Returns whether Slate is currently registered to start automatically at OS login.
pub fn is_autostart_enabled() -> bool {
    #[cfg(target_os = "windows")]
    {
        is_windows_autostart_enabled_in_subkey(WINDOWS_RUN_SUBKEY, WINDOWS_RUN_VALUE)
    }

    #[cfg(target_os = "macos")]
    {
        macos_launch_agent_path().is_some_and(|p| p.exists())
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        linux_autostart_desktop_path().is_some_and(|p| p.exists())
    }
}

/// Enables or disables OS-native Start at Login cleanly with zero background daemons:
/// - **Windows**: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` (`Slate`)
/// - **macOS**: `~/Library/LaunchAgents/com.kruturaj.slate.plist`
/// - **Linux**: `$XDG_CONFIG_HOME/autostart/com.kruturaj.slate.desktop`
pub fn set_autostart_enabled(enabled: bool) -> Result<(), String> {
    let exe_path = resolve_autostart_executable()?;

    #[cfg(target_os = "windows")]
    {
        set_windows_autostart_in_subkey(WINDOWS_RUN_SUBKEY, WINDOWS_RUN_VALUE, &exe_path, enabled)
    }

    #[cfg(target_os = "macos")]
    {
        set_macos_autostart(&exe_path, enabled)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        set_linux_autostart(&exe_path, enabled)
    }
}

fn resolve_autostart_executable() -> Result<PathBuf, String> {
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    if let Some(appimage) = std::env::var_os("APPIMAGE") {
        let p = PathBuf::from(appimage);
        if p.exists() {
            return Ok(p);
        }
    }

    let raw = std::env::current_exe()
        .map_err(|e| format!("Failed resolving Slate executable path: {e}"))?;
    Ok(crate::storage::normalize_local_path(raw))
}

#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn format_windows_run_command(exe_path: &Path) -> String {
    let clean = crate::storage::normalize_local_path(exe_path.to_path_buf());
    format!("\"{}\"", clean.to_string_lossy())
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub fn build_macos_launch_agent_plist(exe_path: &Path) -> String {
    let escaped_path = escape_xml(&exe_path.to_string_lossy());
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
<plist version=\"1.0\">\n\
<dict>\n\
  <key>Label</key>\n\
  <string>{AUTOSTART_APP_ID}</string>\n\
  <key>ProgramArguments</key>\n\
  <array>\n\
    <string>{escaped_path}</string>\n\
  </array>\n\
  <key>RunAtLoad</key>\n\
  <true/>\n\
  <key>ProcessType</key>\n\
  <string>Interactive</string>\n\
</dict>\n\
</plist>\n"
    )
}

#[cfg_attr(any(target_os = "windows", target_os = "macos"), allow(dead_code))]
pub fn build_linux_desktop_entry(exe_path: &Path) -> String {
    let escaped = exe_path
        .to_string_lossy()
        .replace('\\', r"\\")
        .replace('"', r#"\""#);
    format!(
        "[Desktop Entry]\n\
Type=Application\n\
Version=1.0\n\
Name=Slate\n\
Comment=Minimalist offline screenshot studio\n\
Exec=\"{escaped}\"\n\
Terminal=false\n\
X-GNOME-Autostart-enabled=true\n"
    )
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn escape_xml(raw: &str) -> String {
    raw.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "windows")]
struct RegKeyGuard(windows::Win32::System::Registry::HKEY);

#[cfg(target_os = "windows")]
impl Drop for RegKeyGuard {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = windows::Win32::System::Registry::RegCloseKey(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
fn is_windows_autostart_enabled_in_subkey(subkey: &str, value_name: &str) -> bool {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::System::Registry::{
        RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER, KEY_READ, REG_VALUE_TYPE,
    };

    let subkey_w = HSTRING::from(subkey);
    let value_w = HSTRING::from(value_name);
    let mut hkey = HKEY::default();

    let open_res = unsafe {
        RegOpenKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            KEY_READ,
            &mut hkey,
        )
    };
    if open_res.is_err() {
        return false;
    }
    let _guard = RegKeyGuard(hkey);

    let mut reg_type = REG_VALUE_TYPE::default();
    let mut data_len = 0u32;
    let query_res = unsafe {
        RegQueryValueExW(
            hkey,
            PCWSTR(value_w.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut data_len),
        )
    };
    query_res.is_ok() && data_len > 2
}

#[cfg(target_os = "windows")]
fn set_windows_autostart_in_subkey(
    subkey: &str,
    value_name: &str,
    exe_path: &Path,
    enabled: bool,
) -> Result<(), String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows::Win32::System::Registry::{
        RegCreateKeyExW, RegDeleteValueW, RegSetValueExW, HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };

    let subkey_w = HSTRING::from(subkey);
    let value_w = HSTRING::from(value_name);
    let mut hkey = HKEY::default();

    let create_res = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            PCWSTR(subkey_w.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut hkey,
            None,
        )
    };
    if create_res.is_err() {
        return Err(format!(
            "Failed opening Windows Startup registry key: {:?}",
            create_res
        ));
    }
    let _guard = RegKeyGuard(hkey);

    if enabled {
        let cmd = format_windows_run_command(exe_path);
        let mut wide: Vec<u16> = cmd.encode_utf16().collect();
        wide.push(0); // NUL terminator required by REG_SZ
        let bytes = unsafe {
            std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * 2)
        };

        let set_res = unsafe {
            RegSetValueExW(
                hkey,
                PCWSTR(value_w.as_ptr()),
                Some(0),
                REG_SZ,
                Some(bytes),
            )
        };
        if set_res.is_err() {
            return Err(format!(
                "Failed writing Start at Login registry entry: {:?}",
                set_res
            ));
        }
    } else {
        let del_res = unsafe { RegDeleteValueW(hkey, PCWSTR(value_w.as_ptr())) };
        if del_res.is_err() && del_res != ERROR_FILE_NOT_FOUND {
            return Err(format!(
                "Failed removing Start at Login registry entry: {:?}",
                del_res
            ));
        }
    }

    Ok(())
}

#[cfg(target_os = "macos")]
fn macos_launch_agent_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(
        PathBuf::from(home)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{AUTOSTART_APP_ID}.plist")),
    )
}

#[cfg(target_os = "macos")]
fn set_macos_autostart(exe_path: &Path, enabled: bool) -> Result<(), String> {
    let plist_path = macos_launch_agent_path()
        .ok_or_else(|| "Unable to locate ~/Library/LaunchAgents".to_string())?;

    if enabled {
        if let Some(parent) = plist_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating LaunchAgents folder: {e}"))?;
        }
        let plist = build_macos_launch_agent_plist(exe_path);
        std::fs::write(&plist_path, plist.as_bytes())
            .map_err(|e| format!("Failed writing LaunchAgent plist: {e}"))?;
    } else if plist_path.exists() {
        std::fs::remove_file(&plist_path)
            .map_err(|e| format!("Failed removing LaunchAgent plist: {e}"))?;
    }

    Ok(())
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn linux_autostart_desktop_path() -> Option<PathBuf> {
    let config_dir = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(
        config_dir
            .join("autostart")
            .join(format!("{AUTOSTART_APP_ID}.desktop")),
    )
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn set_linux_autostart(exe_path: &Path, enabled: bool) -> Result<(), String> {
    let desktop_path = linux_autostart_desktop_path()
        .ok_or_else(|| "Unable to locate XDG autostart directory".to_string())?;

    if enabled {
        if let Some(parent) = desktop_path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("Failed creating XDG autostart folder: {e}"))?;
        }
        let content = build_linux_desktop_entry(exe_path);
        std::fs::write(&desktop_path, content.as_bytes())
            .map_err(|e| format!("Failed writing autostart desktop file: {e}"))?;
    } else if desktop_path.exists() {
        std::fs::remove_file(&desktop_path)
            .map_err(|e| format!("Failed removing autostart desktop file: {e}"))?;
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_autostart_descriptors_for_all_platforms() {
        let win_cmd = format_windows_run_command(Path::new(r"\\?\C:\Program Files\Slate\Slate.exe"));
        #[cfg(target_os = "windows")]
        assert_eq!(win_cmd, r#""C:\Program Files\Slate\Slate.exe""#);
        #[cfg(not(target_os = "windows"))]
        assert!(win_cmd.contains("Slate.exe"));

        let plist = build_macos_launch_agent_plist(Path::new("/Applications/Slate & Co.app/Contents/MacOS/Slate"));
        assert!(plist.contains("<string>com.kruturaj.slate</string>"));
        assert!(plist.contains("Slate &amp; Co.app"));
        assert!(plist.contains("<key>RunAtLoad</key>"));

        let desktop = build_linux_desktop_entry(Path::new("/home/user/Applications/Slate.AppImage"));
        assert!(desktop.contains("Name=Slate"));
        assert!(desktop.contains(r#"Exec="/home/user/Applications/Slate.AppImage""#));
        assert!(desktop.contains("X-GNOME-Autostart-enabled=true"));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_registry_roundtrip_writes_reads_and_cleans_up_isolated_subkey() {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::System::Registry::{RegDeleteKeyW, HKEY_CURRENT_USER};

        let subkey = format!(r"Software\SlateAutostartUnitTest_{}", std::process::id());
        let val = "SlateTest";
        let exe = Path::new(r"C:\Program Files\Slate\Slate.exe");

        assert!(!is_windows_autostart_enabled_in_subkey(&subkey, val));

        set_windows_autostart_in_subkey(&subkey, val, exe, true).expect("enable test autostart");
        assert!(is_windows_autostart_enabled_in_subkey(&subkey, val));

        set_windows_autostart_in_subkey(&subkey, val, exe, false).expect("disable test autostart");
        assert!(!is_windows_autostart_enabled_in_subkey(&subkey, val));

        // Disabling again when already absent must stay idempotent
        set_windows_autostart_in_subkey(&subkey, val, exe, false).expect("idempotent disable");

        // Clean up temporary test subkey completely
        let subkey_w = HSTRING::from(&subkey);
        unsafe {
            let _ = RegDeleteKeyW(HKEY_CURRENT_USER, PCWSTR(subkey_w.as_ptr()));
        }
    }
}
