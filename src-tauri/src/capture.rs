use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use image::imageops::crop_imm;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use xcap::{Monitor, Window as XCapWindow};

static SESSION_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CaptureMode {
    Crop,
    Window,
    Full,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WindowHitRect {
    pub title: String,
    pub app_name: String,
    /// Coordinates in this monitor's local physical pixels.
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OverlayContext {
    pub session_id: String,
    pub monitor_index: usize,
    pub mode: CaptureMode,
    pub physical_width: u32,
    pub physical_height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    pub windows: Vec<WindowHitRect>,
}

pub struct CapturedMonitor {
    pub index: usize,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub scale_factor: f32,
    pub is_primary: bool,
    pub image: RgbaImage,
    pub bmp_bytes: Vec<u8>,
    pub windows: Vec<WindowHitRect>,
}

pub struct CaptureSession {
    pub session_id: String,
    pub mode: CaptureMode,
    pub monitors: Vec<CapturedMonitor>,
    pub focused_monitor_index: usize,
    pub was_collapsed: bool,
}

/// Thread-safe slot holding the active frozen-screen capture session while overlays are open.
/// Dropped immediately on commit or cancel so monitor bitmaps never linger in RAM.
#[derive(Default)]
pub struct CaptureState {
    pub session: Mutex<Option<CaptureSession>>,
}

/// Captures the active monitor under the mouse cursor (fallback: primary monitor).
pub fn capture_active_monitor_full() -> Result<RgbaImage, String> {
    if let Some((cx, cy)) = cursor_position() {
        if let Ok(monitor) = Monitor::from_point(cx, cy) {
            if let Ok(img) = monitor.capture_image() {
                return Ok(img);
            }
        }
    }

    let monitors = Monitor::all().map_err(|e| format!("Failed to enumerate monitors: {e}"))?;
    let target = monitors
        .iter()
        .find(|m| m.is_primary().unwrap_or(false))
        .or_else(|| monitors.first())
        .ok_or_else(|| "No connected displays detected".to_string())?;

    target
        .capture_image()
        .map_err(|e| format!("Failed to capture full monitor: {e}"))
}

/// Captures EVERY connected monitor at native physical pixel resolution for the
/// Lightshot-style frozen overlay (supports mixed DPI & multi-monitor layouts).
pub fn capture_all_monitors_session(
    mode: CaptureMode,
    was_collapsed: bool,
) -> Result<CaptureSession, String> {
    let raw_monitors = Monitor::all().map_err(|e| format!("Failed to enumerate monitors: {e}"))?;
    if raw_monitors.is_empty() {
        return Err("No connected displays detected".to_string());
    }

    // In Window mode, enumerate visible top-level windows in Z-order (topmost first).
    let raw_windows = if mode == CaptureMode::Window {
        collect_visible_windows()
    } else {
        Vec::new()
    };

    let cursor = cursor_position();
    let mut monitors = Vec::with_capacity(raw_monitors.len());
    let mut focused_monitor_index = 0usize;
    let mut found_cursor_monitor = false;

    for (idx, mon) in raw_monitors.into_iter().enumerate() {
        let mx = mon.x().unwrap_or(0);
        let my = mon.y().unwrap_or(0);
        let scale_factor = mon.scale_factor().unwrap_or(1.0);
        let is_primary = mon.is_primary().unwrap_or(idx == 0);

        let image = mon
            .capture_image()
            .map_err(|e| format!("Failed to capture monitor #{idx}: {e}"))?;

        let width = image.width();
        let height = image.height();
        let bmp_bytes = encode_rgba_to_bmp(&image);

        if let Some((cx, cy)) = cursor {
            if cx >= mx && cx < mx + width as i32 && cy >= my && cy < my + height as i32 {
                focused_monitor_index = idx;
                found_cursor_monitor = true;
            }
        }
        if !found_cursor_monitor && is_primary {
            focused_monitor_index = idx;
        }

        let windows = if mode == CaptureMode::Window {
            raw_windows
                .iter()
                .filter_map(|w| {
                    clip_window_to_monitor(
                        &w.title,
                        &w.app_name,
                        w.x,
                        w.y,
                        w.width,
                        w.height,
                        mx,
                        my,
                        width,
                        height,
                    )
                })
                .collect()
        } else {
            Vec::new()
        };

        monitors.push(CapturedMonitor {
            index: idx,
            x: mx,
            y: my,
            width,
            height,
            scale_factor,
            is_primary,
            image,
            bmp_bytes,
            windows,
        });
    }

    let seq = SESSION_SEQ.fetch_add(1, Ordering::Relaxed);
    let session_id = format!("s{seq}_{}", crate::storage::now_epoch_ms());

    Ok(CaptureSession {
        session_id,
        mode,
        monitors,
        focused_monitor_index,
        was_collapsed,
    })
}

/// Safely crops a physical-pixel region from a captured monitor image.
pub fn crop_monitor_image(
    source: &RgbaImage,
    x: u32,
    y: u32,
    width: u32,
    height: u32,
) -> Result<RgbaImage, String> {
    let (cx, cy, cw, ch) = clamp_crop_rect(x, y, width, height, source.width(), source.height())
        .ok_or_else(|| "Selection area is empty".to_string())?;

    Ok(crop_imm(source, cx, cy, cw, ch).to_image())
}

/// Clamps a requested crop rectangle inside `[0..bounds_w, 0..bounds_h]`.
/// Returns `None` if the resulting crop would have zero width or height.
pub fn clamp_crop_rect(
    x: u32,
    y: u32,
    width: u32,
    height: u32,
    bounds_w: u32,
    bounds_h: u32,
) -> Option<(u32, u32, u32, u32)> {
    if bounds_w == 0 || bounds_h == 0 || width == 0 || height == 0 {
        return None;
    }
    let clamped_x = x.min(bounds_w.saturating_sub(1));
    let clamped_y = y.min(bounds_h.saturating_sub(1));
    let max_w = bounds_w.saturating_sub(clamped_x);
    let max_h = bounds_h.saturating_sub(clamped_y);
    let clamped_w = width.min(max_w);
    let clamped_h = height.min(max_h);

    if clamped_w == 0 || clamped_h == 0 {
        return None;
    }

    Some((clamped_x, clamped_y, clamped_w, clamped_h))
}

struct GlobalWindowBounds {
    title: String,
    app_name: String,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

fn collect_visible_windows() -> Vec<GlobalWindowBounds> {
    let current_pid = std::process::id();
    let Ok(windows) = XCapWindow::all() else {
        return Vec::new();
    };

    windows
        .into_iter()
        .filter_map(|w| {
            if w.is_minimized().unwrap_or(true) {
                return None;
            }
            if w.pid().ok() == Some(current_pid) {
                return None;
            }

            let title = w.title().unwrap_or_default();
            let app_name = w.app_name().unwrap_or_default();
            if is_ignored_system_window(&title, &app_name) {
                return None;
            }

            let width = w.width().ok()?;
            let height = w.height().ok()?;
            if width < 48 || height < 48 {
                return None;
            }

            let x = w.x().ok()?;
            let y = w.y().ok()?;

            Some(GlobalWindowBounds {
                title,
                app_name,
                x,
                y,
                width,
                height,
            })
        })
        .collect()
}

fn is_ignored_system_window(title: &str, app_name: &str) -> bool {
    let t = title.trim();
    if t.is_empty() && app_name.trim().is_empty() {
        return true;
    }
    matches!(
        t,
        "Program Manager"
            | "Windows Input Experience"
            | "Default IME"
            | "MSCTFIME UI"
            | "DesktopWindowXamlSource"
    )
}

/// Clips a global desktop window rectangle into a specific monitor's local physical pixels.
/// Handles negative coordinates cleanly (e.g. secondary monitors left of/above primary).
#[allow(clippy::too_many_arguments)]
pub fn clip_window_to_monitor(
    title: &str,
    app_name: &str,
    win_x: i32,
    win_y: i32,
    win_w: u32,
    win_h: u32,
    mon_x: i32,
    mon_y: i32,
    mon_w: u32,
    mon_h: u32,
) -> Option<WindowHitRect> {
    let mon_right = mon_x as i64 + mon_w as i64;
    let mon_bottom = mon_y as i64 + mon_h as i64;
    let win_right = win_x as i64 + win_w as i64;
    let win_bottom = win_y as i64 + win_h as i64;

    let left = (win_x as i64).max(mon_x as i64);
    let top = (win_y as i64).max(mon_y as i64);
    let right = win_right.min(mon_right);
    let bottom = win_bottom.min(mon_bottom);

    let clipped_w = right - left;
    let clipped_h = bottom - top;
    if clipped_w < 32 || clipped_h < 32 {
        return None;
    }

    let display_title = if !title.trim().is_empty() {
        title.trim().to_string()
    } else {
        app_name.trim().to_string()
    };

    Some(WindowHitRect {
        title: display_title,
        app_name: app_name.trim().to_string(),
        x: (left - mon_x as i64) as u32,
        y: (top - mon_y as i64) as u32,
        width: clipped_w as u32,
        height: clipped_h as u32,
    })
}

/// Encodes an `RgbaImage` into an uncompressed top-down 32-bit BGRA BMP buffer.
/// Takes ~2ms on 1080p (vs. hundreds of ms for PNG compression in debug builds),
/// making the frozen capture overlay feel instantaneous with zero disk I/O.
pub fn encode_rgba_to_bmp(image: &RgbaImage) -> Vec<u8> {
    let width = image.width();
    let height = image.height();
    let pixel_bytes = (width as usize) * (height as usize) * 4;
    let file_size = 54 + pixel_bytes;

    let mut out = Vec::with_capacity(file_size);

    // 14-byte BITMAPFILEHEADER
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // reserved
    out.extend_from_slice(&54u32.to_le_bytes()); // pixel data offset

    // 40-byte BITMAPINFOHEADER (negative height = top-down scanlines)
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(width as i32).to_le_bytes());
    out.extend_from_slice(&(-(height as i32)).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // 32-bit BGRA
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB (uncompressed)
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes()); // 72 DPI X
    out.extend_from_slice(&2835i32.to_le_bytes()); // 72 DPI Y
    out.extend_from_slice(&0u32.to_le_bytes()); // colors used
    out.extend_from_slice(&0u32.to_le_bytes()); // important colors

    // Pixel data: RGBA -> BGRA
    for px in image.as_raw().chunks_exact(4) {
        out.push(px[2]); // B
        out.push(px[1]); // G
        out.push(px[0]); // R
        out.push(255); // Opaque alpha for desktop snapshot
    }

    out
}

#[cfg(target_os = "windows")]
pub fn cursor_position() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;

    let mut pt = POINT { x: 0, y: 0 };
    // SAFETY: `pt` is a valid stack-allocated Win32 `POINT` struct.
    let ok = unsafe { GetCursorPos(&mut pt) };
    if ok != 0 {
        Some((pt.x, pt.y))
    } else {
        None
    }
}

#[cfg(not(target_os = "windows"))]
pub fn cursor_position() -> Option<(i32, i32)> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[test]
    fn clamps_crop_rectangles_safely() {
        assert_eq!(
            clamp_crop_rect(10, 20, 100, 50, 1920, 1080),
            Some((10, 20, 100, 50))
        );
        // Overshooting bottom-right edge clamps cleanly without panicking.
        assert_eq!(
            clamp_crop_rect(1900, 1060, 200, 200, 1920, 1080),
            Some((1900, 1060, 20, 20))
        );
        // Zero-sized selections are rejected.
        assert_eq!(clamp_crop_rect(10, 10, 0, 50, 1920, 1080), None);
    }

    #[test]
    fn clips_windows_across_negative_multi_monitor_coords() {
        // Secondary monitor to the left of primary: x = -1920..0, y = 0..1080
        let clipped = clip_window_to_monitor(
            "Browser",
            "Chrome",
            -1940, // slightly off left edge
            100,
            600,
            400,
            -1920,
            0,
            1920,
            1080,
        )
        .expect("should intersect left monitor");

        assert_eq!(clipped.x, 0);
        assert_eq!(clipped.y, 100);
        assert_eq!(clipped.width, 580);
        assert_eq!(clipped.height, 400);
        assert_eq!(clipped.title, "Browser");
    }

    #[test]
    fn encodes_valid_top_down_bgra_bmp() {
        let mut img = RgbaImage::new(2, 1);
        img.put_pixel(0, 0, Rgba([10, 20, 30, 255]));
        img.put_pixel(1, 0, Rgba([200, 150, 100, 255]));

        let bmp = encode_rgba_to_bmp(&img);
        assert_eq!(&bmp[0..2], b"BM");
        assert_eq!(bmp.len(), 54 + 8);
        // Pixel 0: BGRA = [30, 20, 10, 255]
        assert_eq!(&bmp[54..58], &[30, 20, 10, 255]);
        // Pixel 1: BGRA = [100, 150, 200, 255]
        assert_eq!(&bmp[58..62], &[100, 150, 200, 255]);
    }
}
