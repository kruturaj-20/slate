use std::fmt::Write as FmtWrite;
use std::fs;
use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::WebviewWindow;

use crate::pdf_export::format_utc_timestamp;
use crate::storage::LibraryStore;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderExportResult {
    pub export_dir: String,
    pub file_count: usize,
    pub folder_name: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PdfExportResult {
    pub file_path: String,
    pub page_entries: usize,
}

/// Sanitizes an arbitrary folder or capture label into a clean cross-platform filename segment.
/// Guards against path separators, control chars, trailing dots, and Windows reserved device names.
pub fn sanitize_file_segment(raw: &str, fallback: &str, max_len: usize) -> String {
    let mut slug = String::new();
    let mut last_dash = false;

    for ch in raw.trim().chars() {
        if slug.len() >= max_len {
            break;
        }
        let allowed = ch.is_ascii_alphanumeric() || ch == '_' || ch == '-';
        if allowed {
            slug.push(ch);
            last_dash = false;
        } else if (ch.is_whitespace() || ch == '.' || ch == '/' || ch == '\\') && !last_dash && !slug.is_empty() {
            slug.push('-');
            last_dash = true;
        }
    }

    let cleaned = slug.trim_matches(|c| c == '-' || c == '.' || c == ' ');
    if cleaned.is_empty() || is_windows_reserved_name(cleaned) {
        fallback.to_string()
    } else {
        cleaned.to_string()
    }
}

fn is_windows_reserved_name(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// Allocates a unique subdirectory `<dest_parent>/<SafeName>` (or `<SafeName>-2`, etc.)
/// so exporting never overwrites an existing folder on disk.
fn resolve_unique_export_dir(dest_parent: &Path, folder_name: &str) -> PathBuf {
    let base_name = sanitize_file_segment(folder_name, "Slate-Export", 48);
    let candidate = dest_parent.join(&base_name);
    if !candidate.exists() {
        return candidate;
    }
    for n in 2..=999 {
        let next = dest_parent.join(format!("{base_name}-{n}"));
        if !next.exists() {
            return next;
        }
    }
    dest_parent.join(format!("{base_name}-{}", crate::storage::now_epoch_ms()))
}

/// Exports every capture in `folder_name` into a clean subfolder on disk:
/// - Numbered PNGs (`01_<note-slug>.png`, `02_...png`) in chronological order
/// - A clean `notes.md` summary documenting each screenshot's note, tag, timestamp, and OCR text
pub fn export_folder_to_disk(
    store: &LibraryStore,
    folder_name: &str,
    dest_parent: &Path,
) -> Result<FolderExportResult, String> {
    let items = store.list_captures_in_folder(folder_name)?;
    if items.is_empty() {
        return Err(format!("Folder \"{folder_name}\" has no screenshots to export"));
    }

    let export_dir = resolve_unique_export_dir(dest_parent, folder_name);
    fs::create_dir_all(&export_dir)
        .map_err(|e| format!("Failed creating export folder: {e}"))?;

    let mut manifest = String::new();
    let _ = writeln!(manifest, "# {folder_name}\n");
    let _ = writeln!(
        manifest,
        "Exported {} {} from Slate (100% offline).\n",
        items.len(),
        if items.len() == 1 {
            "screenshot"
        } else {
            "screenshots"
        }
    );

    let mut copied_count = 0usize;
    let pad_width = if items.len() >= 100 { 3 } else { 2 };
    for (idx, item) in items.iter().enumerate() {
        let num = idx + 1;
        let slug_source = if !item.note.trim().is_empty() {
            item.note.as_str()
        } else {
            item.id.as_str()
        };
        let slug = sanitize_file_segment(slug_source, &item.id, 36);
        let out_name = format!("{num:0pad_width$}_{slug}.png");
        let dest_png = export_dir.join(&out_name);

        let src_png = store.active_png_path(&item.id)?;
        fs::copy(&src_png, &dest_png)
            .map_err(|e| format!("Failed copying screenshot #{num} to disk: {e}"))?;
        copied_count += 1;

        let _ = writeln!(manifest, "## {num:0pad_width$}. `{out_name}`");
        if !item.tag.is_empty() {
            let _ = writeln!(manifest, "- **Tag**: `#{}`", item.tag);
        }
        let _ = writeln!(
            manifest,
            "- **Captured**: {} UTC ({} × {} px)",
            format_utc_timestamp(item.created_at_ms),
            item.width,
            item.height
        );
        if !item.note.trim().is_empty() {
            let formatted_note = item
                .note
                .trim()
                .replace("\r\n", "\n")
                .replace('\n', "\n  ");
            let _ = writeln!(manifest, "- **Note**: {formatted_note}");
        }
        if !item.ocr_text.trim().is_empty() {
            let compact_ocr = item
                .ocr_text
                .lines()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            let _ = writeln!(manifest, "- **Extracted Text**: {compact_ocr}");
        }
        let _ = writeln!(manifest);
    }

    fs::write(export_dir.join("notes.md"), manifest.as_bytes())
        .map_err(|e| format!("Failed writing notes.md manifest: {e}"))?;

    Ok(FolderExportResult {
        export_dir: export_dir.to_string_lossy().into_owned(),
        file_count: copied_count,
        folder_name: folder_name.to_string(),
    })
}

/// Opens a native OS Save File dialog filtered to `.pdf` files.
/// Returns `Ok(None)` cleanly if the user cancels the dialog.
pub fn pick_save_pdf_path(
    window: &WebviewWindow,
    default_file_name: &str,
) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "windows")]
    {
        pick_save_pdf_windows(window, default_file_name)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = window;
        pick_save_pdf_macos(default_file_name)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
        pick_save_pdf_linux(default_file_name)
    }
}

/// Opens a native OS folder picker dialog for exporting a Slate folder to disk.
/// Returns `Ok(None)` cleanly if the user cancels the dialog.
pub fn pick_export_directory(
    window: &WebviewWindow,
    title: &str,
) -> Result<Option<PathBuf>, String> {
    #[cfg(target_os = "windows")]
    {
        pick_folder_windows(window, title)
    }

    #[cfg(target_os = "macos")]
    {
        let _ = window;
        pick_folder_macos(title)
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = window;
        pick_folder_linux(title)
    }
}

/// Ensures a user-chosen PDF path ends with `.pdf` (case-insensitive) without clobbering
/// filenames containing dots like `QA.Round.2` -> `QA.Round.2.pdf` or doubling trailing dots
/// like `QA.Round.2.` -> `QA.Round.2.pdf`.
pub fn ensure_pdf_extension(path: PathBuf) -> PathBuf {
    let has_pdf_ext = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"));
    if has_pdf_ext {
        path
    } else {
        let ends_with_dot = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.ends_with('.'));
        let mut os = path.into_os_string();
        if ends_with_dot {
            os.push("pdf");
        } else {
            os.push(".pdf");
        }
        PathBuf::from(os)
    }
}

/// Normalizes raw Save Dialog output identically across Windows, macOS, and Linux,
/// ensuring dotted stems like `QA.Round.2` always receive `.pdf`.
fn parse_dialog_pdf_path(raw: &str) -> Option<PathBuf> {
    let stripped = raw.trim_matches(&['\r', '\n'][..]);
    if stripped.trim().is_empty() {
        None
    } else {
        Some(ensure_pdf_extension(PathBuf::from(stripped.trim_end())))
    }
}

/// Escapes arbitrary strings safely for AppleScript double-quoted string literals (`\` and `"`).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn escape_applescript_string(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\\' => out.push_str(r"\\"),
            '"' => out.push_str(r#"\""#),
            '\r' | '\n' => out.push(' '),
            other => out.push(other),
        }
    }
    out
}

#[cfg(target_os = "windows")]
fn pick_save_pdf_windows(
    window: &WebviewWindow,
    default_file_name: &str,
) -> Result<Option<PathBuf>, String> {
    use windows::core::{HSTRING, PCWSTR};
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FileSaveDialog, IFileSaveDialog, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT,
        FOS_PATHMUSTEXIST, SIGDN_FILESYSPATH,
    };

    struct StaComGuard(bool);
    impl Drop for StaComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    let owner_hwnd_raw: Option<isize> = window.hwnd().ok().map(|h| h.0 as isize);
    let default_name_owned = default_file_name.to_string();

    // Run COM File Save Dialog on a dedicated STA thread (Tokio's blocking pool may be MTA from OCR)
    // while parenting cleanly to Slate's HWND so the dialog opens above Slate's always-on-top shelf.
    std::thread::spawn(move || -> Result<Option<PathBuf>, String> {
        let owner_hwnd = owner_hwnd_raw.map(|raw| HWND(raw as *mut core::ffi::c_void));
        let _com_guard = StaComGuard(unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
        });

        // Inner scope ensures all COM interfaces drop BEFORE CoUninitialize runs.
        unsafe {
            let dialog: IFileSaveDialog =
                CoCreateInstance(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("Failed creating Save PDF dialog: {e}"))?;

            let filter_name = HSTRING::from("PDF Report (*.pdf)");
            let filter_spec = HSTRING::from("*.pdf");
            let filters = [COMDLG_FILTERSPEC {
                pszName: PCWSTR(filter_name.as_ptr()),
                pszSpec: PCWSTR(filter_spec.as_ptr()),
            }];
            let _ = dialog.SetFileTypes(&filters);
            let _ = dialog.SetDefaultExtension(&HSTRING::from("pdf"));
            let _ = dialog.SetFileName(&HSTRING::from(default_name_owned));
            let _ = dialog.SetTitle(&HSTRING::from("Export Slate QA Report PDF"));

            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog.SetOptions(
                    opts | FOS_FORCEFILESYSTEM | FOS_OVERWRITEPROMPT | FOS_PATHMUSTEXIST,
                );
            }

            if let Err(err) = dialog.Show(owner_hwnd) {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(format!("Save PDF dialog error: {err}"));
            }

            let item = dialog
                .GetResult()
                .map_err(|e| format!("Failed reading chosen PDF path: {e}"))?;
            let raw_pwstr = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| format!("Failed extracting chosen PDF filename: {e}"))?;
            let path_res = raw_pwstr.to_string();
            CoTaskMemFree(Some(raw_pwstr.0 as *const core::ffi::c_void));
            let path_str = path_res.map_err(|e| format!("Invalid UTF-16 PDF path: {e}"))?;

            Ok(parse_dialog_pdf_path(&path_str))
        }
    })
    .join()
    .map_err(|_| "Save PDF dialog thread panicked".to_string())?
}

#[cfg(target_os = "windows")]
fn pick_folder_windows(window: &WebviewWindow, title: &str) -> Result<Option<PathBuf>, String> {
    use windows::core::HSTRING;
    use windows::Win32::Foundation::{ERROR_CANCELLED, HWND};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        FileOpenDialog, IFileOpenDialog, FOS_FORCEFILESYSTEM, FOS_PATHMUSTEXIST, FOS_PICKFOLDERS,
        SIGDN_FILESYSPATH,
    };

    struct StaComGuard(bool);
    impl Drop for StaComGuard {
        fn drop(&mut self) {
            if self.0 {
                unsafe {
                    CoUninitialize();
                }
            }
        }
    }

    let owner_hwnd_raw: Option<isize> = window.hwnd().ok().map(|h| h.0 as isize);
    let title_owned = title.to_string();

    std::thread::spawn(move || -> Result<Option<PathBuf>, String> {
        let owner_hwnd = owner_hwnd_raw.map(|raw| HWND(raw as *mut core::ffi::c_void));
        let _com_guard = StaComGuard(unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE).is_ok()
        });

        unsafe {
            let dialog: IFileOpenDialog =
                CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("Failed creating Folder Picker dialog: {e}"))?;

            let _ = dialog.SetTitle(&HSTRING::from(title_owned));
            if let Ok(opts) = dialog.GetOptions() {
                let _ = dialog
                    .SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST);
            }

            if let Err(err) = dialog.Show(owner_hwnd) {
                if err.code() == ERROR_CANCELLED.to_hresult() {
                    return Ok(None);
                }
                return Err(format!("Folder picker error: {err}"));
            }

            let item = dialog
                .GetResult()
                .map_err(|e| format!("Failed reading chosen folder: {e}"))?;
            let raw_pwstr = item
                .GetDisplayName(SIGDN_FILESYSPATH)
                .map_err(|e| format!("Failed extracting chosen folder path: {e}"))?;
            let path_res = raw_pwstr.to_string();
            CoTaskMemFree(Some(raw_pwstr.0 as *const core::ffi::c_void));
            let path_str = path_res.map_err(|e| format!("Invalid UTF-16 folder path: {e}"))?;

            Ok(Some(PathBuf::from(path_str)))
        }
    })
    .join()
    .map_err(|_| "Folder picker thread panicked".to_string())?
}

#[cfg(target_os = "macos")]
fn pick_save_pdf_macos(default_file_name: &str) -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let escaped = escape_applescript_string(default_file_name);
    let script = format!(
        "POSIX path of (choose file name with prompt \"Export Slate QA Report PDF\" default name \"{escaped}\")"
    );
    let output = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(|e| format!("Failed launching macOS save dialog: {e}"))?;
    if !output.status.success() {
        return Ok(None);
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    Ok(parse_dialog_pdf_path(&raw))
}

#[cfg(target_os = "macos")]
fn pick_folder_macos(title: &str) -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let escaped = escape_applescript_string(title);
    let script = format!("POSIX path of (choose folder with prompt \"{escaped}\")");
    let output = Command::new("osascript")
        .arg("-e")
        .arg(script)
        .output()
        .map_err(|e| format!("Failed launching macOS folder dialog: {e}"))?;
    if !output.status.success() {
        return Ok(None);
    }
    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if chosen.is_empty() {
        Ok(None)
    } else {
        Ok(Some(PathBuf::from(chosen)))
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn pick_save_pdf_linux(default_file_name: &str) -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let output = Command::new("zenity")
        .args([
            "--file-selection",
            "--save",
            "--confirm-overwrite",
            "--file-filter=PDF Report (*.pdf) | *.pdf",
            "--filename",
            default_file_name,
        ])
        .output()
        .map_err(|_| "Install zenity to pick a save path on Linux".to_string())?;
    if !output.status.success() {
        return Ok(None);
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    Ok(parse_dialog_pdf_path(&raw))
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn pick_folder_linux(title: &str) -> Result<Option<PathBuf>, String> {
    use std::process::Command;
    let output = Command::new("zenity")
        .args(["--file-selection", "--directory", "--title", title])
        .output()
        .map_err(|_| "Install zenity to pick a folder on Linux".to_string())?;
    if !output.status.success() {
        return Ok(None);
    }
    let chosen = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok((!chosen.is_empty()).then(|| PathBuf::from(chosen)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::capture::CaptureMode;
    use image::{Rgba, RgbaImage};

    #[test]
    fn sanitizes_filenames_and_blocks_reserved_names() {
        assert_eq!(sanitize_file_segment("QA Round 2 / Checkout", "fb", 40), "QA-Round-2-Checkout");
        assert_eq!(sanitize_file_segment("CON", "fallback", 40), "fallback");
        assert_eq!(sanitize_file_segment("   ...///   ", "fallback", 40), "fallback");
        assert_eq!(
            ensure_pdf_extension(PathBuf::from("QA.Round.2")),
            PathBuf::from("QA.Round.2.pdf")
        );
        assert_eq!(
            ensure_pdf_extension(PathBuf::from("QA.Round.2.")),
            PathBuf::from("QA.Round.2.pdf")
        );
        assert_eq!(
            ensure_pdf_extension(PathBuf::from("report.PDF")),
            PathBuf::from("report.PDF")
        );
        assert_eq!(parse_dialog_pdf_path("   \n"), None);
        assert_eq!(
            parse_dialog_pdf_path("/Users/demo/Desktop/QA.Round.2\n"),
            Some(PathBuf::from("/Users/demo/Desktop/QA.Round.2.pdf"))
        );
        assert_eq!(
            parse_dialog_pdf_path("/tmp/release.v2/Sprint.1.2\r\n"),
            Some(PathBuf::from("/tmp/release.v2/Sprint.1.2.pdf"))
        );
        assert_eq!(
            parse_dialog_pdf_path("/tmp/QA.Round.2.\n"),
            Some(PathBuf::from("/tmp/QA.Round.2.pdf"))
        );
        assert_eq!(
            parse_dialog_pdf_path("/tmp/already.pdf\n"),
            Some(PathBuf::from("/tmp/already.pdf"))
        );
        assert_eq!(
            escape_applescript_string("Export \"QA \\ Round 2\"\nNow"),
            r#"Export \"QA \\ Round 2\" Now"#
        );
    }

    #[test]
    fn exports_folder_pngs_and_notes_markdown_without_overwriting() {
        let base = std::env::temp_dir().join(format!(
            "slate_export_test_{}_{}",
            std::process::id(),
            crate::storage::now_epoch_ms()
        ));
        let store_dir = base.join("store");
        let out_dir = base.join("disk_out");
        fs::create_dir_all(&out_dir).unwrap();

        let store = LibraryStore::init(store_dir).expect("init store");
        let img = RgbaImage::from_pixel(120, 80, Rgba([20, 40, 80, 255]));
        let c1 = store
            .save_capture_at(&img, None, false, None, CaptureMode::Crop, 1_000, Some(999_999))
            .expect("save c1");
        let c2 = store
            .save_capture_at(&img, None, false, None, CaptureMode::Window, 2_000, Some(999_999))
            .expect("save c2");

        store
            .update_capture_meta(&c1.id, "Checkout button overlaps GST", "bug", "QA Round 2")
            .expect("meta c1");
        store
            .update_capture_meta(&c2.id, "OTP resend timer", "ui", "QA Round 2")
            .expect("meta c2");
        store
            .save_ocr_text(&c1.id, "Total Rs.4720 Pay Now")
            .expect("ocr c1");

        let first = export_folder_to_disk(&store, "QA Round 2", &out_dir).expect("first export");
        assert_eq!(first.file_count, 2);
        let first_path = PathBuf::from(&first.export_dir);
        assert!(first_path.join("01_Checkout-button-overlaps-GST.png").exists());
        assert!(first_path.join("02_OTP-resend-timer.png").exists());
        let md = fs::read_to_string(first_path.join("notes.md")).expect("read notes.md");
        assert!(md.contains("Checkout button overlaps GST"));
        assert!(md.contains("Total Rs.4720 Pay Now"));

        // Second export to the same parent must create a unique "-2" directory instead of overwriting
        let second = export_folder_to_disk(&store, "QA Round 2", &out_dir).expect("second export");
        assert_ne!(first.export_dir, second.export_dir);
        assert!(second.export_dir.ends_with("QA-Round-2-2"));

        let _ = fs::remove_dir_all(&base);
    }
}
