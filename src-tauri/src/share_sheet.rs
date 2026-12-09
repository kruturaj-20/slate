use std::path::PathBuf;

use tauri::WebviewWindow;

/// Opens the native OS Share Sheet for a local PNG screenshot file:
/// - **Windows 10/11**: WinRT `DataTransferManager` via `IDataTransferManagerInterop::ShowShareUIForWindow`
///   (shows native Windows 11 Share flyout: Nearby Share, WhatsApp, Mail, Teams, Phone Link, etc.)
/// - **macOS**: Native AppKit `NSSharingServicePicker` (AirDrop, Messages, Mail, Notes)
/// - **Linux**: Graceful fallback revealing the PNG in the native file manager
///
/// 100% local & offline: Slate never uploads bytes to any server.
pub fn open_native_share_sheet(
    window: WebviewWindow,
    file_path: PathBuf,
    title: String,
    description: String,
) -> Result<(), String> {
    if !file_path.exists() {
        return Err("Screenshot file missing on disk".to_string());
    }

    #[cfg(target_os = "windows")]
    {
        open_windows_share_sheet(window, file_path, title, description)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = (window, title, description);
        open_macos_share_sheet(file_path)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = (window, title, description);
        open_linux_fallback(file_path)
    }
}

#[cfg(target_os = "windows")]
struct PreparedWindowsShare {
    stream_ref: windows::core::AgileReference<windows::Storage::Streams::RandomAccessStreamReference>,
    storage_file: windows::core::AgileReference<windows::Storage::StorageFile>,
}

#[cfg(target_os = "windows")]
fn prepare_windows_share_payload(file_path: &std::path::Path) -> Result<PreparedWindowsShare, String> {
    use windows::core::{AgileReference, HSTRING};
    use windows::Storage::Streams::RandomAccessStreamReference;
    use windows::Storage::StorageFile;
    use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};

    struct MtaGuard(bool);
    impl Drop for MtaGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    let clean_path = crate::storage::normalize_local_path(file_path.to_path_buf());
    let path_str = clean_path.to_string_lossy().into_owned();

    // Resolve WinRT StorageFile + stream on an MTA worker thread and wrap in `AgileReference`
    // (WinRT's official cross-apartment `Send + Sync` marshaler) BEFORE invoking ShowShareUIForWindow.
    std::thread::spawn(move || -> Result<PreparedWindowsShare, String> {
        let _com_guard = MtaGuard(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED).is_ok() });
        let (agile_stream, agile_file) = {
            let op = StorageFile::GetFileFromPathAsync(&HSTRING::from(&path_str))
                .map_err(|e| format!("Windows Share could not open screenshot file: {e}"))?;
            let storage_file = op
                .join()
                .map_err(|e| format!("Windows Share file lookup failed: {e}"))?;
            let stream_ref = RandomAccessStreamReference::CreateFromFile(&storage_file)
                .map_err(|e| format!("Windows Share bitmap stream failed: {e}"))?;
            let agile_stream = AgileReference::new(&stream_ref)
                .map_err(|e| format!("Windows Share agile stream ref failed: {e}"))?;
            let agile_file = AgileReference::new(&storage_file)
                .map_err(|e| format!("Windows Share agile file ref failed: {e}"))?;
            (agile_stream, agile_file)
        };
        Ok(PreparedWindowsShare {
            stream_ref: agile_stream,
            storage_file: agile_file,
        })
    })
    .join()
    .map_err(|_| "Windows Share preparation thread panicked".to_string())?
}

#[cfg(target_os = "windows")]
fn open_windows_share_sheet(
    window: WebviewWindow,
    file_path: PathBuf,
    title: String,
    description: String,
) -> Result<(), String> {
    use std::collections::HashMap;
    use std::sync::Mutex;

    use tauri::Manager;
    use windows::core::{IInspectable, Interface, HSTRING};
    use windows::ApplicationModel::DataTransfer::{
        DataPackage, DataPackageOperation, DataRequestedEventArgs, DataTransferManager,
        ShareCompletedEventArgs,
    };
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::IStorageItem;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;
    use windows_collections::IIterable;

    struct TopmostRollback<'a> {
        app: &'a tauri::AppHandle,
        generation: Option<u64>,
    }

    impl Drop for TopmostRollback<'_> {
        fn drop(&mut self) {
            if let Some(generation) = self.generation.take() {
                crate::window::restore_topmost_for_share_gen(self.app, generation);
            }
        }
    }

    // Track registered DataRequested tokens per HWND so repeated native Shares cleanly detach
    // prior handlers without stacking duplicates or leaking tokens across windows.
    static LAST_TOKENS: Mutex<Option<HashMap<isize, i64>>> = Mutex::new(None);

    let prepared = prepare_windows_share_payload(&file_path)?;
    let win_for_ui = window.clone();

    let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();

    window
        .run_on_main_thread(move || {
            let outcome = (|| -> Result<(), String> {
                let _ = win_for_ui.show();
                let _ = win_for_ui.set_focus();

                let raw_hwnd = win_for_ui
                    .hwnd()
                    .map_err(|e| format!("Failed accessing window handle for Share: {e}"))?;
                let hwnd = HWND(raw_hwnd.0 as *mut core::ffi::c_void);
                let hwnd_key = raw_hwnd.0 as isize;

                // Ensure Win32 foreground activation so Windows 11 permits ShowShareUIForWindow.
                unsafe {
                    let _ = windows_sys::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                        raw_hwnd.0 as *mut core::ffi::c_void,
                    );
                }

                let interop: IDataTransferManagerInterop =
                    windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>()
                        .map_err(|e| format!("Windows Share interop unavailable: {e}"))?;

                let dtm: DataTransferManager = unsafe { interop.GetForWindow(hwnd) }
                    .map_err(|e| format!("Failed getting Windows Share manager: {e}"))?;

                if let Ok(mut guard) = LAST_TOKENS.lock() {
                    if let Some(prev_token) = guard.as_mut().and_then(|m| m.remove(&hwnd_key)) {
                        let _ = dtm.RemoveDataRequested(prev_token);
                    }
                }

                // Temporarily yield WS_EX_TOPMOST (`always_on_top`) on Slate's `main` shelf right
                // before registering & launching the Windows 11 Share flyout so the flyout paints
                // cleanly above Slate. Restored automatically via:
                // 1) `DataPackage::ShareCompleted` / `ShareCanceled` (covers sharing to external
                //    apps or clicking away onto another window without ever refocusing Slate),
                // 2) `WindowEvent::Focused(true)` on `main` (covers Esc / clicking back on Slate),
                // 3) `show_shelf` / `toggle_shelf_from_tray`, or
                // 4) RAII `TopmostRollback` if registration or `ShowShareUIForWindow` fails.
                let share_gen = crate::window::yield_topmost_for_share(&win_for_ui);
                let mut rollback = TopmostRollback {
                    app: win_for_ui.app_handle(),
                    generation: share_gen,
                };

                let app_for_share = win_for_ui.app_handle().clone();
                let share_title = if title.trim().is_empty() {
                    "Slate Screenshot".to_string()
                } else {
                    title
                };
                let share_desc = description;
                let agile_stream = prepared.stream_ref;
                let agile_file = prepared.storage_file;

                let handler = TypedEventHandler::<DataTransferManager, DataRequestedEventArgs>::new(
                    move |_sender, args| {
                        let Some(args) = args.as_ref() else {
                            return Ok(());
                        };
                        let request = args.Request()?;
                        let data = request.Data()?;
                        let props = data.Properties()?;
                        props.SetTitle(&HSTRING::from(&share_title))?;
                        let _ = props.SetApplicationName(&HSTRING::from("Slate"));
                        if !share_desc.trim().is_empty() {
                            let _ = props.SetDescription(&HSTRING::from(&share_desc));
                        }
                        let _ = data.SetRequestedOperation(DataPackageOperation::Copy);

                        if let Some(generation) = share_gen {
                            let app_for_complete = app_for_share.clone();
                            let on_completed =
                                TypedEventHandler::<DataPackage, ShareCompletedEventArgs>::new(
                                    move |_pkg, _args| {
                                        crate::window::restore_topmost_for_share_gen(
                                            &app_for_complete,
                                            generation,
                                        );
                                        Ok(())
                                    },
                                );
                            let _ = data.ShareCompleted(&on_completed);

                            let app_for_cancel = app_for_share.clone();
                            let on_canceled =
                                TypedEventHandler::<DataPackage, IInspectable>::new(
                                    move |_pkg, _args| {
                                        crate::window::restore_topmost_for_share_gen(
                                            &app_for_cancel,
                                            generation,
                                        );
                                        Ok(())
                                    },
                                );
                            let _ = data.ShareCanceled(&on_canceled);
                        }

                        if let Ok(stream_ref) = agile_stream.resolve() {
                            let _ = props.SetThumbnail(&stream_ref);
                            let _ = data.SetBitmap(&stream_ref);
                        }

                        if let Ok(storage_file) = agile_file.resolve() {
                            if let Ok(storage_item) = storage_file.cast::<IStorageItem>() {
                                let iterable: IIterable<IStorageItem> =
                                    vec![Some(storage_item)].into();
                                let _ = data.SetStorageItemsReadOnly(&iterable);
                            }
                        }
                        Ok(())
                    },
                );

                let token = dtm
                    .DataRequested(&handler)
                    .map_err(|e| format!("Failed registering Share payload: {e}"))?;

                if let Ok(mut guard) = LAST_TOKENS.lock() {
                    guard
                        .get_or_insert_with(HashMap::new)
                        .insert(hwnd_key, token);
                }

                unsafe { interop.ShowShareUIForWindow(hwnd) }
                    .map_err(|e| format!("Failed opening Windows Share sheet: {e}"))?;

                // Share flyout launched cleanly; disarm error rollback and let lifecycle / focus restore topmost.
                rollback.generation = None;

                Ok(())
            })();

            let _ = tx.send(outcome);
        })
        .map_err(|e| format!("Failed dispatching Windows Share onto UI thread: {e}"))?;

    rx.recv()
        .map_err(|_| "Windows Share channel closed unexpectedly".to_string())?
}

#[cfg(target_os = "macos")]
fn open_macos_share_sheet(file_path: PathBuf) -> Result<(), String> {
    use std::process::Command;

    // Launches Apple's native NSSharingServicePicker (AirDrop, Messages, Mail, Notes) offline.
    let swift_helper = r#"
import Cocoa

let args = CommandLine.arguments
guard args.count > 1 else { exit(1) }
let url = URL(fileURLWithPath: args[1])

let app = NSApplication.shared
app.setActivationPolicy(.accessory)

let win = NSWindow(
    contentRect: NSRect(x: 0, y: 0, width: 20, height: 20),
    styleMask: [.borderless],
    backing: .buffered,
    defer: false
)
win.isOpaque = false
win.backgroundColor = .clear
let mouse = NSEvent.mouseLocation
win.setFrameOrigin(NSPoint(x: mouse.x - 10, y: mouse.y - 10))
win.makeKeyAndOrderFront(nil)
app.activate(ignoringOtherApps: true)

class PickerDelegate: NSObject, NSSharingServicePickerDelegate {
    func sharingServicePicker(_ sharingServicePicker: NSSharingServicePicker, didChoose service: NSSharingService?) {
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.4) {
            NSApp.terminate(nil)
        }
    }
}

let delegate = PickerDelegate()
let picker = NSSharingServicePicker(items: [url])
picker.delegate = delegate
if let view = win.contentView {
    picker.show(relativeTo: view.bounds, of: view, preferredEdge: .minY)
}
app.run()
"#;

    let spawn_res = Command::new("swift")
        .arg("-e")
        .arg(swift_helper)
        .arg(&file_path)
        .spawn();

    match spawn_res {
        Ok(_) => Ok(()),
        Err(_) => {
            // Clean fallback: reveal file in Finder if Swift runtime isn't present
            Command::new("open")
                .arg("-R")
                .arg(&file_path)
                .spawn()
                .map_err(|e| format!("macOS Share unavailable: {e}"))?;
            Ok(())
        }
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn open_linux_fallback(file_path: PathBuf) -> Result<(), String> {
    use std::process::Command;
    let target = file_path.parent().unwrap_or(&file_path);
    Command::new("xdg-open")
        .arg(target)
        .spawn()
        .map_err(|e| format!("Failed opening file manager for Share: {e}"))?;
    Ok(())
}

#[cfg(all(test, target_os = "windows"))]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::fs;
    use windows::ApplicationModel::DataTransfer::DataTransferManager;
    use windows::Win32::UI::Shell::IDataTransferManagerInterop;

    #[test]
    fn windows_share_prepares_storage_file_stream_and_activates_interop() {
        let tmp_png = std::env::temp_dir().join(format!(
            "slate_share_test_{}_{}.png",
            std::process::id(),
            crate::storage::now_epoch_ms()
        ));
        let img = RgbaImage::from_pixel(64, 48, Rgba([18, 22, 30, 255]));
        img.save_with_format(&tmp_png, image::ImageFormat::Png)
            .expect("write temp share png");

        let prepared =
            prepare_windows_share_payload(&tmp_png).expect("WinRT StorageFile + stream prep");
        drop(prepared);
        let _ = fs::remove_file(&tmp_png);

        let interop: Result<IDataTransferManagerInterop, _> =
            windows::core::factory::<DataTransferManager, IDataTransferManagerInterop>();
        assert!(
            interop.is_ok(),
            "Windows IDataTransferManagerInterop factory should activate cleanly: {:?}",
            interop.err()
        );
    }
}
