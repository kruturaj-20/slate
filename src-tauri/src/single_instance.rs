/// Lightweight, zero-bloat single-instance guard preventing Windows WebView2's
/// `HRESULT(0x800700AA) "The requested resource is in use"` crash when Slate is launched
/// a second time (e.g. clicking the app icon while Slate is already running in the tray).
#[cfg(target_os = "windows")]
pub struct SingleInstanceGuard {
    handle: windows::Win32::Foundation::HANDLE,
}

#[cfg(not(target_os = "windows"))]
pub struct SingleInstanceGuard;

#[cfg(target_os = "windows")]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(target_os = "windows")]
const SLATE_INSTANCE_MUTEX: &str = r"Local\com.kruturaj.slate.single_instance";

impl SingleInstanceGuard {
    /// Attempts to claim Slate's single-instance lock.
    /// Returns `Some(guard)` if this is the primary instance, or `None` after focusing
    /// the already-running Slate window if another instance is active.
    pub fn acquire_or_focus_existing() -> Option<Self> {
        #[cfg(target_os = "windows")]
        {
            match Self::acquire_named(SLATE_INSTANCE_MUTEX) {
                Some(guard) => Some(guard),
                None => {
                    focus_existing_slate_window();
                    None
                }
            }
        }

        #[cfg(not(target_os = "windows"))]
        {
            Some(Self)
        }
    }

    #[cfg(target_os = "windows")]
    fn acquire_named(mutex_name: &str) -> Option<Self> {
        use windows::core::{HSTRING, PCWSTR};
        use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS};
        use windows::Win32::System::Threading::CreateMutexW;

        let name_w = HSTRING::from(mutex_name);
        let handle = unsafe { CreateMutexW(None, false, PCWSTR(name_w.as_ptr())) }.ok()?;
        let last_err = unsafe { GetLastError() };
        if last_err == ERROR_ALREADY_EXISTS {
            unsafe {
                let _ = CloseHandle(handle);
            }
            return None;
        }
        Some(Self { handle })
    }
}

#[cfg(target_os = "windows")]
fn focus_existing_slate_window() {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        FindWindowW, SetForegroundWindow, ShowWindow, SW_SHOW,
    };

    let title_w: Vec<u16> = "Slate\0".encode_utf16().collect();
    unsafe {
        let hwnd = FindWindowW(std::ptr::null(), title_w.as_ptr());
        if !hwnd.is_null() {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
        }
    }
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;

    #[test]
    fn windows_named_mutex_enforces_single_instance_and_releases_on_drop() {
        let name = format!(
            r"Local\slate_single_instance_test_{}_{}",
            std::process::id(),
            crate::storage::now_epoch_ms()
        );

        let first = SingleInstanceGuard::acquire_named(&name);
        assert!(first.is_some(), "first instance must acquire mutex");

        let second = SingleInstanceGuard::acquire_named(&name);
        assert!(second.is_none(), "second instance must detect existing mutex");

        drop(first);

        let third = SingleInstanceGuard::acquire_named(&name);
        assert!(
            third.is_some(),
            "mutex must release cleanly once RAII guard drops"
        );
    }
}
