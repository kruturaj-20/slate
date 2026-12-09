mod autostart;
mod capture;
mod clipboard;
mod db;
mod drag_out;
mod export;
mod hotkey;
mod ocr;
mod pdf_export;
mod protocol;
mod redact;
mod settings;
mod share_sheet;
mod single_instance;
mod storage;
mod tray;
mod window;

use std::fs;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri::ipc::{InvokeBody, Request};
use tauri::{AppHandle, Emitter, Manager, State, WebviewWindow, WindowEvent};

use crate::capture::{CaptureMode, CaptureState, OverlayContext};
use crate::db::{BulkMoveResult, CaptureItem, CaptureQuery, FolderSummary};
use crate::export::{FolderExportResult, PdfExportResult};
use crate::hotkey::HotkeyRuntimeState;
use crate::pdf_export::PdfCaptureEntry;
use crate::redact::RedactionPlan;
use crate::settings::{AppSettings, DockEdge, SettingsState};
use crate::storage::LibraryStore;
use crate::tray::TrayState;
use crate::window::ShelfUiState;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeInfo {
    pub app_name: String,
    pub active_hotkey: String,
    pub used_fallback: bool,
    pub toggle_shelf_hotkey: Option<String>,
    pub dock_edge: DockEdge,
    pub platform: String,
    pub collapsed: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsUpdateResult {
    pub settings: AppSettings,
    pub runtime: RuntimeInfo,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureResult {
    pub item: CaptureItem,
    pub copied_to_clipboard: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeedbackPayload {
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenNoteCardPayload {
    pub item: CaptureItem,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OcrCopyResult {
    pub text: String,
    pub copied: bool,
    pub char_count: usize,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutoBlurResult {
    pub item: CaptureItem,
    pub redacted_count: usize,
    pub matched_kinds: Vec<String>,
    pub reapply_beautify_preset: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AnnotatedCommitMeta {
    monitor_index: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    copy_to_clipboard: bool,
    #[serde(default)]
    open_note: bool,
    #[serde(default)]
    pin_after_save: bool,
    #[serde(default)]
    has_blur: bool,
    annotations_json: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyBlurMeta {
    id: String,
    #[serde(default = "default_true")]
    has_blur: bool,
    annotations_json: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ApplyBeautifyMeta {
    id: String,
    preset: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeShareMeta {
    id: String,
    #[serde(default)]
    title: String,
    #[serde(default)]
    description: String,
}

fn default_true() -> bool {
    true
}

/// Parses Slate's compact binary IPC envelope:
/// `[4-byte big-endian JSON meta length][UTF-8 JSON meta][raw PNG bytes]`
/// Avoids HTTP header size/ASCII limits and eliminates slow JSON number-array encoding.
fn parse_binary_envelope<T: for<'de> Deserialize<'de>>(
    raw: &[u8],
) -> Result<(T, &[u8]), String> {
    if raw.len() < 4 {
        return Err("Binary payload truncated (missing header)".to_string());
    }
    let (len_bytes, rest) = raw.split_at(4);
    let meta_len = u32::from_be_bytes([len_bytes[0], len_bytes[1], len_bytes[2], len_bytes[3]])
        as usize;

    if rest.len() < meta_len {
        return Err("Binary payload truncated (meta shorter than declared)".to_string());
    }
    let (meta_bytes, payload_bytes) = rest.split_at(meta_len);
    let meta: T = serde_json::from_slice(meta_bytes)
        .map_err(|e| format!("Invalid binary payload metadata: {e}"))?;

    Ok((meta, payload_bytes))
}

fn extract_raw_body<'a>(request: &'a Request<'_>) -> Result<&'a [u8], String> {
    match request.body() {
        InvokeBody::Raw(bytes) => Ok(bytes.as_slice()),
        _ => Err("Expected raw binary request body".to_string()),
    }
}

fn build_runtime_info(app: &AppHandle) -> RuntimeInfo {
    let hotkeys = app.state::<HotkeyRuntimeState>().snapshot();
    let ui_state = app.state::<ShelfUiState>();
    RuntimeInfo {
        app_name: "Slate".to_string(),
        active_hotkey: hotkeys.active_hotkey,
        used_fallback: hotkeys.used_fallback,
        toggle_shelf_hotkey: hotkeys.toggle_shelf_hotkey,
        dock_edge: ui_state.get_dock_edge(),
        platform: std::env::consts::OS.to_string(),
        collapsed: ui_state
            .collapsed
            .load(std::sync::atomic::Ordering::Relaxed),
    }
}

#[tauri::command]
fn get_runtime_info(app: AppHandle) -> RuntimeInfo {
    build_runtime_info(&app)
}

#[tauri::command]
fn get_settings(settings_state: State<'_, SettingsState>) -> AppSettings {
    let mut current = settings_state.snapshot();
    // Reflect live OS autostart truth in case the user toggled Slate via Windows Startup Apps.
    current.start_at_login = autostart::is_autostart_enabled();
    current
}

#[tauri::command]
fn set_hotkey_recording(app: AppHandle, paused: bool) {
    hotkey::set_recording_paused(&app, paused);
}

#[tauri::command]
fn update_settings(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    settings_state: State<'_, SettingsState>,
    next: AppSettings,
) -> Result<SettingsUpdateResult, String> {
    let prev = settings_state.snapshot();
    let mut candidate = next.sanitized();

    // 1. Validate & rebind global hotkeys FIRST (atomic rollback on OS conflict).
    let (reg, canonical_capture, canonical_toggle) = hotkey::rebind_hotkeys(
        &app,
        &candidate.capture_hotkey,
        candidate.toggle_shelf_hotkey.as_deref(),
    )?;
    candidate.capture_hotkey = canonical_capture;
    candidate.toggle_shelf_hotkey = canonical_toggle;

    // 2. Apply OS-native Start at Login if toggled (rolling back hotkeys if OS write fails).
    let actual_autostart = autostart::is_autostart_enabled();
    if candidate.start_at_login != actual_autostart {
        if let Err(err) = autostart::set_autostart_enabled(candidate.start_at_login) {
            let _ = hotkey::rebind_hotkeys(
                &app,
                &prev.capture_hotkey,
                prev.toggle_shelf_hotkey.as_deref(),
            );
            return Err(err);
        }
    }

    // 3. Persist atomically into SQLite `settings` table.
    if let Err(err) = store.save_settings(&candidate) {
        let _ = hotkey::rebind_hotkeys(
            &app,
            &prev.capture_hotkey,
            prev.toggle_shelf_hotkey.as_deref(),
        );
        if candidate.start_at_login != actual_autostart {
            let _ = autostart::set_autostart_enabled(actual_autostart);
        }
        return Err(err);
    }

    let saved = settings_state.replace(candidate);

    // 4. Apply Temp auto-clean retention update (only touches `Temp` rows, never permanent folders).
    if saved.temp_expiry != prev.temp_expiry {
        let _ = store.set_temp_expiry(saved.temp_expiry);
        let _ = app.emit("captures-updated", ());
    }

    // 5. Apply Dock Edge (Top Edge <-> Bottom Edge) live.
    if saved.dock_edge != prev.dock_edge {
        let _ = window::set_dock_edge(&app, saved.dock_edge);
    }

    // 6. Keep tray tooltip & Capture menu label in sync with the active hotkey.
    tray::update_tray_hotkey(&app, &reg.active_hotkey);

    let runtime = build_runtime_info(&app);
    let result = SettingsUpdateResult {
        settings: saved,
        runtime,
    };
    let _ = app.emit("settings-updated", &result);
    Ok(result)
}

#[tauri::command]
fn list_temp_captures(store: State<'_, LibraryStore>) -> Result<Vec<CaptureItem>, String> {
    store.list_temp_all()
}

#[tauri::command]
fn bulk_move_captures(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    ids: Vec<String>,
    folder: String,
) -> Result<BulkMoveResult, String> {
    let result = store.bulk_move_captures(&ids, &folder)?;
    if result.moved_count > 0 {
        let _ = app.emit("captures-updated", ());
    }
    Ok(result)
}

#[tauri::command]
fn bulk_delete_captures(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    ids: Vec<String>,
) -> Result<usize, String> {
    let deleted_ids = store.bulk_delete_captures(&ids)?;
    if !deleted_ids.is_empty() {
        for id in &deleted_ids {
            window::close_pin_window(&app, id);
        }
        let _ = app.emit("captures-updated", ());
    }
    Ok(deleted_ids.len())
}

#[tauri::command]
fn quit_app(app: AppHandle) {
    app.exit(0);
}

#[tauri::command]
fn query_library_captures(
    store: State<'_, LibraryStore>,
    query: CaptureQuery,
) -> Result<Vec<CaptureItem>, String> {
    store.query_captures(&query)
}

#[tauri::command]
fn list_folders(store: State<'_, LibraryStore>) -> Result<Vec<FolderSummary>, String> {
    store.list_folders()
}

#[tauri::command]
fn create_folder(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    name: String,
) -> Result<String, String> {
    let created = store.create_folder(&name)?;
    let _ = app.emit("captures-updated", ());
    Ok(created)
}

#[tauri::command]
fn list_tags(store: State<'_, LibraryStore>) -> Result<Vec<String>, String> {
    store.list_tags()
}

#[tauri::command]
fn update_capture_meta(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    id: String,
    note: String,
    tag: String,
    folder: String,
) -> Result<CaptureItem, String> {
    let updated = store.update_capture_meta(&id, &note, &tag, &folder)?;
    let _ = app.emit("captures-updated", ());
    Ok(updated)
}

#[tauri::command]
fn set_shelf_collapsed(app: AppHandle, collapsed: bool) -> Result<(), String> {
    window::set_shelf_collapsed(&app, collapsed)
}

#[tauri::command]
fn set_shelf_layout(app: AppHandle, width: f64, height: f64) -> Result<(), String> {
    window::set_shelf_layout(&app, width, height)
}

#[tauri::command]
async fn start_capture(app: AppHandle, mode: CaptureMode) -> Result<Option<CaptureResult>, String> {
    start_capture_internal(app, mode).await
}

#[tauri::command]
fn get_overlay_context(
    state: State<'_, CaptureState>,
    monitor_index: usize,
) -> Result<OverlayContext, String> {
    let guard = state
        .session
        .lock()
        .map_err(|_| "Capture session lock poisoned".to_string())?;
    let session = guard
        .as_ref()
        .ok_or_else(|| "No active capture session".to_string())?;
    let mon = session
        .monitors
        .get(monitor_index)
        .ok_or_else(|| format!("Monitor #{monitor_index} missing from session"))?;

    Ok(OverlayContext {
        session_id: session.session_id.clone(),
        monitor_index: mon.index,
        mode: session.mode,
        physical_width: mon.width,
        physical_height: mon.height,
        scale_factor: mon.scale_factor,
        is_primary: mon.is_primary,
        windows: mon.windows.clone(),
    })
}

#[tauri::command]
fn overlay_ready(app: AppHandle, state: State<'_, CaptureState>, label: String) {
    let should_focus = state
        .session
        .lock()
        .ok()
        .and_then(|guard| {
            let session = guard.as_ref()?;
            let expected = format!("overlay-{}", session.focused_monitor_index);
            Some(expected == label)
        })
        .unwrap_or(false);

    window::reveal_overlay(&app, &label, should_focus);
}

#[tauri::command]
async fn commit_overlay_crop(
    app: AppHandle,
    monitor_index: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    copy_to_clipboard: bool,
    open_note: Option<bool>,
    pin_after_save: Option<bool>,
) -> Result<CaptureResult, String> {
    finish_overlay_commit(
        app,
        monitor_index,
        x,
        y,
        width,
        height,
        copy_to_clipboard,
        open_note.unwrap_or(false),
        pin_after_save.unwrap_or(false),
        None,
        false,
        None,
    )
    .await
}

/// Receives a raw binary envelope `[meta_len][JSON meta][annotated PNG bytes]` from the
/// overlay markup canvas so vector annotations + pixel-blurred regions are saved at full
/// physical resolution while keeping the untouched raw crop safe in `captures/originals/`.
#[tauri::command]
async fn commit_overlay_crop_annotated(
    app: AppHandle,
    request: Request<'_>,
) -> Result<CaptureResult, String> {
    let raw = extract_raw_body(&request)?;
    let (meta, png_slice) = parse_binary_envelope::<AnnotatedCommitMeta>(raw)?;
    let png_bytes = if png_slice.is_empty() {
        None
    } else {
        Some(png_slice.to_vec())
    };

    finish_overlay_commit(
        app,
        meta.monitor_index,
        meta.x,
        meta.y,
        meta.width,
        meta.height,
        meta.copy_to_clipboard,
        meta.open_note,
        meta.pin_after_save,
        png_bytes,
        meta.has_blur,
        meta.annotations_json,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finish_overlay_commit(
    app: AppHandle,
    monitor_index: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    copy_to_clipboard: bool,
    open_note: bool,
    pin_after_save: bool,
    rendered_png_bytes: Option<Vec<u8>>,
    has_blur: bool,
    annotations_json: Option<String>,
) -> Result<CaptureResult, String> {
    // 1. Take ownership of the active session immediately so overlays cannot double-commit
    //    and large monitor bitmaps are freed right after cropping.
    let session = {
        let state = app.state::<CaptureState>();
        let mut guard = state
            .session
            .lock()
            .map_err(|_| "Capture session lock poisoned".to_string())?;
        guard
            .take()
            .ok_or_else(|| "No active capture session".to_string())?
    };

    window::close_all_overlays(&app);

    let mode = session.mode;
    let mon = session
        .monitors
        .into_iter()
        .nth(monitor_index)
        .ok_or_else(|| format!("Monitor #{monitor_index} not found in capture session"))?;

    // 2. Crop untouched original, optionally decode annotated PNG, save to SQLite + disk,
    //    and copy active PNG to clipboard on a blocking worker thread.
    let app_for_save = app.clone();
    let (result, ocr_image) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(CaptureResult, image::RgbaImage), String> {
            let original_cropped = capture::crop_monitor_image(&mon.image, x, y, width, height)?;

            let rendered_img = match rendered_png_bytes {
                Some(bytes) => {
                    let decoded = image::load_from_memory(&bytes)
                        .map_err(|e| format!("Failed decoding annotated PNG bytes: {e}"))?
                        .to_rgba8();
                    Some(decoded)
                }
                None => None,
            };

            let store = app_for_save.state::<LibraryStore>();
            let item = store.save_capture(
                &original_cropped,
                rendered_img.as_ref(),
                has_blur,
                annotations_json,
                mode,
            )?;

            let active_for_clipboard = rendered_img.as_ref().unwrap_or(&original_cropped);
            let copied = if copy_to_clipboard {
                match clipboard::copy_rgba_image(active_for_clipboard) {
                    Ok(()) => true,
                    Err(err) => {
                        eprintln!("[slate] Clipboard copy warning: {err}");
                        false
                    }
                }
            } else {
                false
            };

            // Index OCR on the active image (so already-blurred secrets are never indexed in FTS5!)
            let image_for_ocr = rendered_img.unwrap_or(original_cropped);

            Ok((
                CaptureResult {
                    item,
                    copied_to_clipboard: copied,
                },
                image_for_ocr,
            ))
        },
    )
    .await
    .map_err(|e| format!("Capture save worker failed: {e}"))??;

    // Quietly run offline OS-native OCR in the background to populate SQLite FTS5.
    // Tagged with `pixel_revision` so a later Blur/Auto-Blur/Restore can never be overwritten
    // by stale OCR, while metadata saves and Beautify toggles never drop in-flight OCR.
    spawn_background_ocr_index(
        app.clone(),
        result.item.id.clone(),
        ocr_image,
        result.item.pixel_revision,
        false,
    );

    // 3. Expand the shelf so the newly saved capture immediately appears in slot #1.
    window::show_shelf(&app, true);
    let _ = app.emit("captures-updated", ());

    if pin_after_save {
        let _ = window::open_pin_window(&app, &result.item);
    } else if open_note {
        let _ = app.emit(
            "open-note-card",
            OpenNoteCardPayload {
                item: result.item.clone(),
            },
        );
    }

    let feedback = if pin_after_save {
        format!("Pinned · {} × {}", result.item.width, result.item.height)
    } else if open_note {
        format!("Add note · {} × {}", result.item.width, result.item.height)
    } else if result.copied_to_clipboard {
        format!("Copied · {} × {}", result.item.width, result.item.height)
    } else {
        format!(
            "Saved to Temp · {} × {}",
            result.item.width, result.item.height
        )
    };
    let _ = app.emit("capture-feedback", FeedbackPayload { message: feedback });

    Ok(result)
}

/// Applies non-destructive quick Blur from the Note Card preview (raw binary envelope).
#[tauri::command]
async fn apply_capture_blur(app: AppHandle, request: Request<'_>) -> Result<CaptureItem, String> {
    let raw = extract_raw_body(&request)?;
    let (meta, png_slice) = parse_binary_envelope::<ApplyBlurMeta>(raw)?;
    if png_slice.is_empty() {
        return Err("Missing blurred PNG bytes".to_string());
    }
    let png_bytes = png_slice.to_vec();

    let app_for_save = app.clone();
    let (updated, img_for_ocr) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(CaptureItem, image::RgbaImage), String> {
            let decoded = image::load_from_memory(&png_bytes)
                .map_err(|e| format!("Failed decoding blurred PNG: {e}"))?
                .to_rgba8();
            let store = app_for_save.state::<LibraryStore>();
            let item = store.apply_rendered_png(
                &meta.id,
                &decoded,
                meta.has_blur,
                meta.annotations_json,
            )?;
            Ok((item, decoded))
        },
    )
    .await
    .map_err(|e| format!("Blur worker failed: {e}"))??;

    // Re-index OCR on the blurred pixels so redacted secrets never remain searchable in FTS5.
    spawn_background_ocr_index(
        app.clone(),
        updated.id.clone(),
        img_for_ocr,
        updated.pixel_revision,
        true,
    );

    let _ = app.emit("captures-updated", ());
    Ok(updated)
}

#[tauri::command]
async fn restore_capture_original(app: AppHandle, id: String) -> Result<CaptureItem, String> {
    let app_clone = app.clone();
    let (restored, restored_img) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(CaptureItem, image::RgbaImage), String> {
            let store = app_clone.state::<LibraryStore>();
            let item = store.restore_original_image(&id)?;
            let (_, img) = store.load_unframed_rgba_image(&id)?;
            Ok((item, img))
        },
    )
    .await
    .map_err(|e| format!("Restore worker failed: {e}"))??;

    spawn_background_ocr_index(
        app.clone(),
        restored.id.clone(),
        restored_img,
        restored.pixel_revision,
        true,
    );

    let _ = app.emit("captures-updated", ());
    Ok(restored)
}

/// Decodes a dynamically composited PNG (1-click Share combined card) from raw binary IPC
/// and copies it straight to the OS clipboard via `arboard`.
#[tauri::command]
async fn copy_png_bytes_to_clipboard(request: Request<'_>) -> Result<(), String> {
    let png_bytes = extract_raw_body(&request)?.to_vec();
    if png_bytes.is_empty() {
        return Err("Cannot copy empty image".to_string());
    }

    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let decoded = image::load_from_memory(&png_bytes)
            .map_err(|e| format!("Failed decoding shared PNG: {e}"))?
            .to_rgba8();
        clipboard::copy_rgba_image(&decoded)
    })
    .await
    .map_err(|e| format!("Share clipboard worker failed: {e}"))?
}

/// Initiates native OS file drag-and-drop for a validated capture ID from Slate's shelf.
#[tauri::command]
fn start_capture_drag(
    window: WebviewWindow,
    store: State<'_, LibraryStore>,
    id: String,
) -> Result<(), String> {
    let (png_path, icon_path) = store.resolve_drag_paths(&id)?;
    drag_out::start_file_drag(window, png_path, icon_path)
}

#[tauri::command]
fn cancel_overlay(app: AppHandle) {
    let was_collapsed = {
        let state = app.state::<CaptureState>();
        let mut guard = match state.session.lock() {
            Ok(g) => g,
            Err(_) => return,
        };
        guard.take().map(|s| s.was_collapsed)
    };

    window::close_all_overlays(&app);

    if let Some(collapsed) = was_collapsed {
        window::show_shelf(&app, !collapsed);
    }
}

#[tauri::command]
async fn copy_capture_to_clipboard(app: AppHandle, id: String) -> Result<CaptureItem, String> {
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let store = app_clone.state::<LibraryStore>();
        let (item, image) = store.load_rgba_image(&id)?;
        clipboard::copy_rgba_image(&image)?;
        Ok(item)
    })
    .await
    .map_err(|e| format!("Clipboard worker failed: {e}"))?
}

#[tauri::command]
fn delete_temp_capture(
    app: AppHandle,
    store: State<'_, LibraryStore>,
    id: String,
) -> Result<bool, String> {
    let deleted = store.delete_capture(&id)?;
    if deleted {
        window::close_pin_window(&app, &id);
        let _ = app.emit("captures-updated", ());
    }
    Ok(deleted)
}

/// Quietly indexes offline OCR text into SQLite FTS5 on a background worker thread
/// so screen capture stays instantaneous while every screenshot becomes full-text searchable.
/// Uses `expected_pixel_revision` so stale unblurred OCR results can NEVER overwrite freshly
/// redacted OCR text if the user blurs or restores the screenshot while OCR is still in flight,
/// without dropping OCR when notes/tags/folders or Beautify frames change `updated_at_ms`.
fn spawn_background_ocr_index(
    app: AppHandle,
    capture_id: String,
    image: image::RgbaImage,
    expected_pixel_revision: u64,
    overwrite_if_empty: bool,
) {
    tauri::async_runtime::spawn_blocking(move || {
        match ocr::extract_text_from_rgba(&image) {
            Ok(extraction) => {
                let text = extraction.full_text.trim();
                if overwrite_if_empty || !text.is_empty() {
                    let store = app.state::<LibraryStore>();
                    match store.save_ocr_text_if_version(&capture_id, text, expected_pixel_revision)
                    {
                        Ok(true) if !text.is_empty() => {
                            let _ = app.emit("captures-updated", ());
                        }
                        Ok(_) => {}
                        Err(err) => {
                            eprintln!("[slate] Background OCR save warning: {err}");
                        }
                    }
                }
            }
            Err(err) => {
                eprintln!("[slate] Background OCR skipped: {err}");
            }
        }
    });
}

#[tauri::command]
fn get_capture_by_id(
    store: State<'_, LibraryStore>,
    id: String,
) -> Result<CaptureItem, String> {
    store
        .get_capture(&id)?
        .ok_or_else(|| "Capture not found".to_string())
}

/// Runs 100% offline OS-native OCR on a saved capture, caches the text into SQLite FTS5,
/// and optionally copies the extracted text directly to the OS clipboard.
#[tauri::command]
async fn extract_capture_ocr(
    app: AppHandle,
    id: String,
    copy_to_clipboard: bool,
) -> Result<OcrCopyResult, String> {
    let app_clone = app.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<OcrCopyResult, String> {
        let store = app_clone.state::<LibraryStore>();
        let (item, image) = store.load_unframed_rgba_image(&id)?;

        // Reuse cached OCR when unblurred and already populated; otherwise extract fresh
        // from unframed pixels and persist (clearing stale text if blurring removed all text).
        let text = if !item.ocr_text.trim().is_empty() && !item.has_blur {
            item.ocr_text.trim().to_string()
        } else {
            let extraction = ocr::extract_text_from_rgba(&image)?;
            let clean = extraction.full_text.trim().to_string();
            if item.has_blur || !clean.is_empty() {
                let _ = store.save_ocr_text_if_version(&id, &clean, item.pixel_revision);
            }
            clean
        };

        let copied = if copy_to_clipboard && !text.is_empty() {
            clipboard::copy_text(&text)?;
            true
        } else {
            false
        };

        let char_count = text.chars().count();
        Ok(OcrCopyResult {
            text,
            copied,
            char_count,
        })
    })
    .await
    .map_err(|e| format!("Offline OCR worker failed: {e}"))?
}

/// 1-click Offline Auto-Blur Secrets on a saved capture:
/// runs OS-native OCR on unframed pixels -> detects emails/API keys/JWTs/Bearer/URL passwords/
/// Luhn cards/phones/IDs -> pixelates matching boxes in Rust (preserving untouched original in
/// `originals/` for Reset, and signaling any active Beautify preset to re-wrap cleanly!).
#[tauri::command]
async fn auto_blur_capture(app: AppHandle, id: String) -> Result<AutoBlurResult, String> {
    let app_clone = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || -> Result<AutoBlurResult, String> {
        let store = app_clone.state::<LibraryStore>();
        let (item, mut image) = store.load_unframed_rgba_image(&id)?;
        let previous_beautify = (!item.beautify_preset.trim().is_empty())
            .then(|| item.beautify_preset.trim().to_string());

        let extraction = ocr::extract_text_from_rgba(&image)?;
        let plan = redact::detect_secret_rects(&extraction, image.width(), image.height());

        if plan.rects.is_empty() {
            if !extraction.full_text.trim().is_empty() && item.ocr_text.trim().is_empty() {
                let _ =
                    store.save_ocr_text_if_version(&id, &extraction.full_text, item.pixel_revision);
            }
            return Ok(AutoBlurResult {
                item,
                redacted_count: 0,
                matched_kinds: Vec::new(),
                reapply_beautify_preset: None,
            });
        }

        let block_size = (image.width().max(image.height()) / 90).clamp(10, 18);
        redact::apply_pixelate_rects(&mut image, &plan.rects, block_size);

        let mut updated = store.apply_rendered_png(&id, &image, true, item.annotations_json)?;

        // Re-index OCR on the REDACTED image so scrubbed secrets don't remain searchable in FTS5!
        if let Ok(post_ocr) = ocr::extract_text_from_rgba(&image) {
            let clean_post = post_ocr.full_text.trim().to_string();
            if store
                .save_ocr_text_if_version(&id, &clean_post, updated.pixel_revision)
                .unwrap_or(false)
            {
                updated.ocr_text = clean_post;
            }
        }

        Ok(AutoBlurResult {
            item: updated,
            redacted_count: plan.rects.len(),
            matched_kinds: plan.matched_kinds,
            reapply_beautify_preset: previous_beautify,
        })
    })
    .await
    .map_err(|e| format!("Auto-Blur worker failed: {e}"))??;

    if result.redacted_count > 0 {
        let _ = app.emit("captures-updated", ());
    }
    Ok(result)
}

/// Runs 100% offline secret/PII detection on the live frozen overlay crop region so the user
/// gets editable, movable, undoable Blur rectangles before even committing the screenshot.
#[tauri::command]
async fn detect_overlay_secrets(
    app: AppHandle,
    monitor_index: usize,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<RedactionPlan, String> {
    let cropped = {
        let state = app.state::<CaptureState>();
        let guard = state
            .session
            .lock()
            .map_err(|_| "Capture session lock poisoned".to_string())?;
        let session = guard
            .as_ref()
            .ok_or_else(|| "No active capture session".to_string())?;
        let mon = session
            .monitors
            .get(monitor_index)
            .ok_or_else(|| format!("Monitor #{monitor_index} missing from session"))?;
        capture::crop_monitor_image(&mon.image, x, y, width, height)?
    };

    tauri::async_runtime::spawn_blocking(move || -> Result<RedactionPlan, String> {
        let extraction = ocr::extract_text_from_rgba(&cropped)?;
        Ok(redact::detect_secret_rects(
            &extraction,
            cropped.width(),
            cropped.height(),
        ))
    })
    .await
    .map_err(|e| format!("Overlay Auto-Blur worker failed: {e}"))?
}

/// Applies optional non-destructive Beautify backdrop (raw binary envelope) without
/// losing the untouched original or any existing blur redactions.
#[tauri::command]
async fn apply_capture_beautify(
    app: AppHandle,
    request: Request<'_>,
) -> Result<CaptureItem, String> {
    let raw = extract_raw_body(&request)?;
    let (meta, png_slice) = parse_binary_envelope::<ApplyBeautifyMeta>(raw)?;
    if png_slice.is_empty() {
        return Err("Missing beautified PNG bytes".to_string());
    }
    let png_bytes = png_slice.to_vec();

    let app_clone = app.clone();
    let updated = tauri::async_runtime::spawn_blocking(move || -> Result<CaptureItem, String> {
        let decoded = image::load_from_memory(&png_bytes)
            .map_err(|e| format!("Failed decoding beautified PNG: {e}"))?
            .to_rgba8();
        let store = app_clone.state::<LibraryStore>();
        store.apply_beautify_png(&meta.id, &decoded, &meta.preset)
    })
    .await
    .map_err(|e| format!("Beautify worker failed: {e}"))??;

    let _ = app.emit("captures-updated", ());
    Ok(updated)
}

/// Removes the optional Beautify frame while keeping any redactions intact.
#[tauri::command]
async fn remove_capture_beautify(app: AppHandle, id: String) -> Result<CaptureItem, String> {
    let app_clone = app.clone();
    let restored = tauri::async_runtime::spawn_blocking(move || {
        let store = app_clone.state::<LibraryStore>();
        store.remove_beautify(&id)
    })
    .await
    .map_err(|e| format!("Remove Beautify worker failed: {e}"))??;

    let _ = app.emit("captures-updated", ());
    Ok(restored)
}

/// Opens (or focuses) a floating always-on-top Pin window for the given capture ID.
/// MUST be `async fn` so `WebviewWindowBuilder::build()` never deadlocks WebView2 on Windows!
#[tauri::command]
async fn open_pin_window(app: AppHandle, id: String) -> Result<String, String> {
    let app_clone = app.clone();
    let item = tauri::async_runtime::spawn_blocking(move || -> Result<CaptureItem, String> {
        let store = app_clone.state::<LibraryStore>();
        store
            .get_capture(&id)?
            .ok_or_else(|| "Capture not found for pinning".to_string())
    })
    .await
    .map_err(|e| format!("Pin lookup worker failed: {e}"))??;

    window::open_pin_window(&app, &item)
}

#[tauri::command]
fn resize_pin_window(window: WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    window::resize_pin_window(&window, width, height)
}

/// Exports a single capture card (screenshot + note + metadata) to a clean offline A4 QA Report PDF.
#[tauri::command]
async fn export_capture_pdf(
    window: WebviewWindow,
    app: AppHandle,
    id: String,
) -> Result<Option<PdfExportResult>, String> {
    let app_for_load = app.clone();
    let (item, image) = tauri::async_runtime::spawn_blocking(move || {
        let store = app_for_load.state::<LibraryStore>();
        store.load_rgba_image(&id)
    })
    .await
    .map_err(|e| format!("PDF image load worker failed: {e}"))??;

    let slug_src = if !item.note.trim().is_empty() {
        item.note.as_str()
    } else if item.folder != db::TEMP_FOLDER_NAME {
        item.folder.as_str()
    } else {
        item.id.as_str()
    };
    let default_name = format!(
        "{}.pdf",
        export::sanitize_file_segment(slug_src, "slate-report", 42)
    );

    let win_clone = window.clone();
    let chosen_path = tauri::async_runtime::spawn_blocking(move || {
        export::pick_save_pdf_path(&win_clone, &default_name)
    })
    .await
    .map_err(|e| format!("PDF dialog worker failed: {e}"))??;

    let Some(dest_path) = chosen_path else {
        return Ok(None);
    };

    let report_title = if item.folder != db::TEMP_FOLDER_NAME {
        format!("{} - Capture Report", item.folder)
    } else {
        "Slate Capture Report".to_string()
    };
    let generated = pdf_export::format_utc_timestamp(storage::now_epoch_ms());

    let dest_clone = dest_path.clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let pdf_bytes = pdf_export::build_qa_report_pdf(
            &report_title,
            &generated,
            &[PdfCaptureEntry { item, image }],
        )?;
        fs::write(&dest_clone, pdf_bytes)
            .map_err(|e| format!("Failed writing PDF report to disk: {e}"))?;
        Ok(())
    })
    .await
    .map_err(|e| format!("PDF render worker failed: {e}"))??;

    Ok(Some(PdfExportResult {
        file_path: dest_path.to_string_lossy().into_owned(),
        page_entries: 1,
    }))
}

/// Exports an entire Slate folder as a multi-page offline A4 QA Report PDF.
#[tauri::command]
async fn export_folder_pdf(
    window: WebviewWindow,
    app: AppHandle,
    folder: String,
) -> Result<Option<PdfExportResult>, String> {
    let folder_clean = folder.trim().to_string();
    if folder_clean.is_empty() {
        return Err("Select a folder to export".to_string());
    }

    let items = {
        let store = app.state::<LibraryStore>();
        store.list_captures_in_folder(&folder_clean)?
    };
    if items.is_empty() {
        return Err(format!("Folder \"{folder_clean}\" has no captures yet"));
    }

    let default_name = format!(
        "{}-qa-report.pdf",
        export::sanitize_file_segment(&folder_clean, "slate-folder", 40)
    );
    let win_clone = window.clone();
    let chosen_path = tauri::async_runtime::spawn_blocking(move || {
        export::pick_save_pdf_path(&win_clone, &default_name)
    })
    .await
    .map_err(|e| format!("PDF dialog worker failed: {e}"))??;

    let Some(dest_path) = chosen_path else {
        return Ok(None);
    };

    let app_clone = app.clone();
    let dest_clone = dest_path.clone();
    let title = format!("{folder_clean} - QA Report");
    let generated = pdf_export::format_utc_timestamp(storage::now_epoch_ms());

    let entry_count = tauri::async_runtime::spawn_blocking(move || -> Result<usize, String> {
        let store = app_clone.state::<LibraryStore>();
        let mut entries = Vec::with_capacity(items.len());
        for item in items {
            let (fresh_item, image) = store.load_rgba_image(&item.id)?;
            entries.push(PdfCaptureEntry {
                item: fresh_item,
                image,
            });
        }
        let count = entries.len();
        let pdf_bytes = pdf_export::build_qa_report_pdf(&title, &generated, &entries)?;
        fs::write(&dest_clone, pdf_bytes)
            .map_err(|e| format!("Failed writing folder PDF report: {e}"))?;
        Ok(count)
    })
    .await
    .map_err(|e| format!("Folder PDF worker failed: {e}"))??;

    Ok(Some(PdfExportResult {
        file_path: dest_path.to_string_lossy().into_owned(),
        page_entries: entry_count,
    }))
}

/// Exports every screenshot in a folder (numbered PNGs + `notes.md`) to a user-chosen OS directory.
#[tauri::command]
async fn export_folder_to_disk(
    window: WebviewWindow,
    app: AppHandle,
    folder: String,
) -> Result<Option<FolderExportResult>, String> {
    let folder_clean = folder.trim().to_string();
    if folder_clean.is_empty() {
        return Err("Select a folder to export".to_string());
    }

    // Verify the folder actually contains screenshots BEFORE opening the native OS folder picker.
    let existing_items = {
        let store = app.state::<LibraryStore>();
        store.list_captures_in_folder(&folder_clean)?
    };
    if existing_items.is_empty() {
        return Err(format!("Folder \"{folder_clean}\" has no screenshots to export"));
    }

    let win_clone = window.clone();
    let title = format!("Export \"{folder_clean}\" to Disk");
    let chosen_dir = tauri::async_runtime::spawn_blocking(move || {
        export::pick_export_directory(&win_clone, &title)
    })
    .await
    .map_err(|e| format!("Folder picker worker failed: {e}"))??;

    let Some(dest_parent) = chosen_dir else {
        return Ok(None);
    };

    let app_clone = app.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let store = app_clone.state::<LibraryStore>();
        export::export_folder_to_disk(&store, &folder_clean, &dest_parent)
    })
    .await
    .map_err(|e| format!("Disk export worker failed: {e}"))??;

    Ok(Some(result))
}

/// Opens the Native OS Share Sheet (Windows 11 Share / macOS AirDrop) for a capture or
/// rendered Share Card PNG passed via raw binary envelope.
#[tauri::command]
async fn share_capture_native(
    window: WebviewWindow,
    app: AppHandle,
    request: Request<'_>,
) -> Result<(), String> {
    let raw = extract_raw_body(&request)?;
    let (meta, png_slice) = parse_binary_envelope::<NativeShareMeta>(raw)?;
    let png_override = if png_slice.is_empty() {
        None
    } else {
        Some(png_slice.to_vec())
    };

    let app_clone = app.clone();
    let id = meta.id;
    let title = meta.title;
    let desc = meta.description;

    let (share_path, resolved_title, resolved_desc) = tauri::async_runtime::spawn_blocking(
        move || -> Result<(std::path::PathBuf, String, String), String> {
            let store = app_clone.state::<LibraryStore>();
            let item = store
                .get_capture(&id)?
                .ok_or_else(|| "Capture not found for native Share".to_string())?;

            let share_title = if !title.trim().is_empty() {
                title
            } else if !item.note.trim().is_empty() {
                item.note.trim().chars().take(64).collect()
            } else {
                "Slate Screenshot".to_string()
            };
            let share_desc = if !desc.trim().is_empty() {
                desc
            } else {
                item.note.trim().to_string()
            };

            let file_path = match png_override {
                Some(bytes) => {
                    let stem = if !item.note.trim().is_empty() {
                        item.note.as_str()
                    } else {
                        item.id.as_str()
                    };
                    store.write_temp_share_png(stem, &bytes)?
                }
                None => store.active_png_path(&id)?,
            };

            Ok((file_path, share_title, share_desc))
        },
    )
    .await
    .map_err(|e| format!("Native Share prep worker failed: {e}"))??;

    tauri::async_runtime::spawn_blocking(move || {
        share_sheet::open_native_share_sheet(window, share_path, resolved_title, resolved_desc)
    })
    .await
    .map_err(|e| format!("Native Share worker failed: {e}"))?
}

/// Entry point shared by the global hotkey (`PrtScn` / `Alt+Shift+S`) and tray menu.
pub async fn trigger_crop_from_hotkey(app: AppHandle) -> Result<(), String> {
    let _ = start_capture_internal(app, CaptureMode::Crop).await?;
    Ok(())
}

async fn start_capture_internal(
    app: AppHandle,
    mode: CaptureMode,
) -> Result<Option<CaptureResult>, String> {
    // Prevent re-entrant launches while an overlay session is already active.
    {
        let state = app.state::<CaptureState>();
        let guard = state
            .session
            .lock()
            .map_err(|_| "Capture session lock poisoned".to_string())?;
        if guard.is_some() {
            return Ok(None);
        }
    }

    let was_collapsed = window::is_shelf_collapsed(&app);

    // Hide Slate's shelf and wait briefly for the OS compositor to repaint cleanly
    // so Slate never appears in its own screenshot.
    window::hide_shelf_completely(&app);
    let _ = tauri::async_runtime::spawn_blocking(|| {
        std::thread::sleep(Duration::from_millis(120));
    })
    .await;

    if mode == CaptureMode::Full {
        let app_clone = app.clone();
        let outcome = tauri::async_runtime::spawn_blocking(
            move || -> Result<(CaptureResult, image::RgbaImage), String> {
                let image = capture::capture_active_monitor_full()?;
                let store = app_clone.state::<LibraryStore>();
                let item = store.save_capture(&image, None, false, None, CaptureMode::Full)?;
                let copied = clipboard::copy_rgba_image(&image).is_ok();
                Ok((
                    CaptureResult {
                        item,
                        copied_to_clipboard: copied,
                    },
                    image,
                ))
            },
        )
        .await
        .map_err(|e| format!("Full-screen capture task failed: {e}"))?;

        match outcome {
            Ok((result, full_img)) => {
                spawn_background_ocr_index(
                    app.clone(),
                    result.item.id.clone(),
                    full_img,
                    result.item.pixel_revision,
                    false,
                );
                window::show_shelf(&app, true);
                let _ = app.emit("captures-updated", ());
                let msg = if result.copied_to_clipboard {
                    format!("Copied · {} × {}", result.item.width, result.item.height)
                } else {
                    format!(
                        "Saved to Temp · {} × {}",
                        result.item.width, result.item.height
                    )
                };
                let _ = app.emit("capture-feedback", FeedbackPayload { message: msg });
                return Ok(Some(result));
            }
            Err(err) => {
                window::show_shelf(&app, !was_collapsed);
                return Err(err);
            }
        }
    }

    // Crop or Window mode: snapshot all monitors into memory on a blocking worker thread.
    let session_res = tauri::async_runtime::spawn_blocking(move || {
        capture::capture_all_monitors_session(mode, was_collapsed)
    })
    .await
    .map_err(|e| format!("Screen capture worker failed: {e}"))?;

    let session = match session_res {
        Ok(s) => s,
        Err(err) => {
            window::show_shelf(&app, !was_collapsed);
            return Err(err);
        }
    };

    // Store session first so the `slate://` protocol can immediately serve the frozen BMPs.
    {
        let state = app.state::<CaptureState>();
        let mut guard = state
            .session
            .lock()
            .map_err(|_| "Capture session lock poisoned".to_string())?;
        *guard = Some(session);
    }

    let open_res = {
        let state = app.state::<CaptureState>();
        let guard = state
            .session
            .lock()
            .map_err(|_| "Capture session lock poisoned".to_string())?;
        if let Some(active) = guard.as_ref() {
            window::open_capture_overlays(&app, active)
        } else {
            Ok(())
        }
    };

    if let Err(err) = open_res {
        cancel_overlay(app);
        return Err(err);
    }

    Ok(None)
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let Some(_instance_guard) = single_instance::SingleInstanceGuard::acquire_or_focus_existing()
    else {
        println!("[slate] Already running; focused existing Slate shelf.");
        return;
    };

    tauri::Builder::default()
        .register_uri_scheme_protocol("slate", protocol::handle_slate_protocol)
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, shortcut, event| {
                    hotkey::handle_shortcut_event(app, shortcut, event.state());
                })
                .build(),
        )
        .setup(|app| {
            let handle = app.handle();

            // 1. Initialize private local SQLite library & PNG storage inside OS app_local_data.
            let data_dir = app.path().app_local_data_dir()?;
            let library_store = LibraryStore::init(data_dir).map_err(std::io::Error::other)?;
            println!(
                "[slate] Local SQLite library ready at {}",
                library_store.root_dir().display()
            );

            // 2. Load persisted local settings & synchronize Start at Login with real OS state.
            let mut initial_settings = library_store.load_settings().unwrap_or_default();
            initial_settings.start_at_login = autostart::is_autostart_enabled();

            app.manage(library_store);
            app.manage(SettingsState::new(initial_settings.clone()));
            app.manage(CaptureState::default());
            app.manage(ShelfUiState::default());
            app.manage(HotkeyRuntimeState::default());
            app.manage(TrayState::default());

            // 3. Register global hotkeys from saved settings (default PrtScn -> fallback Alt+Shift+S).
            let hotkey_reg = hotkey::register_initial_hotkeys(handle, &initial_settings);

            // 4. Configure the frameless translucent smoked-black shelf at the saved dock edge.
            if let Some(main_window) = app.get_webview_window("main") {
                window::configure_shelf_window(&main_window, initial_settings.dock_edge)?;
            }

            // 5. Mount the native system tray icon.
            tray::setup_tray(handle, &hotkey_reg.active_hotkey)?;

            Ok(())
        })
        .on_window_event(|win, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                if win.label() == "main" {
                    // Closing the shelf hides it cleanly to the system tray instead of exiting.
                    api.prevent_close();
                    let _ = win.hide();
                } else if win.label().starts_with("overlay-") {
                    // If the user closes an overlay via OS shortcuts (Alt+F4), cancel cleanly.
                    api.prevent_close();
                    cancel_overlay(win.app_handle().clone());
                }
            }
            WindowEvent::Focused(focused) => {
                if win.label() == "main" {
                    window::handle_main_window_focus_change(win.app_handle(), *focused);
                }
            }
            WindowEvent::ScaleFactorChanged { .. } => {
                if win.label() == "main" {
                    let _ = window::redock_shelf(win.app_handle());
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_runtime_info,
            get_settings,
            update_settings,
            set_hotkey_recording,
            list_temp_captures,
            bulk_move_captures,
            bulk_delete_captures,
            quit_app,
            query_library_captures,
            list_folders,
            create_folder,
            list_tags,
            update_capture_meta,
            set_shelf_collapsed,
            set_shelf_layout,
            start_capture,
            get_overlay_context,
            overlay_ready,
            commit_overlay_crop,
            commit_overlay_crop_annotated,
            apply_capture_blur,
            restore_capture_original,
            copy_png_bytes_to_clipboard,
            start_capture_drag,
            cancel_overlay,
            copy_capture_to_clipboard,
            delete_temp_capture,
            get_capture_by_id,
            extract_capture_ocr,
            auto_blur_capture,
            detect_overlay_secrets,
            apply_capture_beautify,
            remove_capture_beautify,
            open_pin_window,
            resize_pin_window,
            export_capture_pdf,
            export_folder_pdf,
            export_folder_to_disk,
            share_capture_native
        ])
        .run(tauri::generate_context!())
        .expect("error while running Slate");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_binary_envelope_with_utf8_meta_and_raw_bytes() {
        let meta_json = r#"{"id":"slate_1","hasBlur":true,"annotationsJson":"₹4,720"}"#.as_bytes();
        let png_stub = b"\x89PNG\r\n\x1a\nfake";

        let mut buf = Vec::new();
        buf.extend_from_slice(&(meta_json.len() as u32).to_be_bytes());
        buf.extend_from_slice(meta_json);
        buf.extend_from_slice(png_stub);

        let (meta, payload) = parse_binary_envelope::<ApplyBlurMeta>(&buf).expect("parse envelope");
        assert_eq!(meta.id, "slate_1");
        assert!(meta.has_blur);
        assert_eq!(meta.annotations_json.as_deref(), Some("₹4,720"));
        assert_eq!(payload, png_stub);
    }
}
