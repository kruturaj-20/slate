use std::sync::atomic::{AtomicBool, AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

use serde::Serialize;
use tauri::{
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, PhysicalSize, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder,
};

use crate::capture::{CaptureMode, CaptureSession};
use crate::db::CaptureItem;
use crate::settings::DockEdge;

/// Logical pixel dimensions for Slate's curved canopy + attached 3-button tab
/// (includes transparent shadow padding on left/right/bottom, flush at docked edge).
pub const SHELF_OPEN_WIDTH: f64 = 652.0;
pub const SHELF_OPEN_HEIGHT: f64 = 192.0;

/// Compact logical dimensions when collapsed down to just the 3-button capture tab.
pub const SHELF_COLLAPSED_WIDTH: f64 = 300.0;
pub const SHELF_COLLAPSED_HEIGHT: f64 = 52.0;

/// Safe min/max bounds for dynamic shelf layouts (Folders panel, Note Card, Settings open).
const SHELF_MIN_WIDTH: f64 = 300.0;
const SHELF_MAX_WIDTH: f64 = 680.0;
const SHELF_MIN_HEIGHT: f64 = 52.0;
const SHELF_MAX_HEIGHT: f64 = 760.0;

const DOCK_EDGE_TOP: u8 = 0;
const DOCK_EDGE_BOTTOM: u8 = 1;

const TOPMOST_NORMAL: u64 = 0;
const TOPMOST_YIELDED_PENDING_BLUR: u64 = 1;
const TOPMOST_YIELDED_BLURRED: u64 = 2;
const TOPMOST_PHASE_MASK: u64 = 0b11;
/// Brief grace window preventing a synchronous/queued `Focused(true)` from our own
/// `set_focus()` call right before `ShowShareUIForWindow` from prematurely restoring
/// `always_on_top(true)` before the Windows 11 Share flyout takes focus.
const TOPMOST_FOCUS_GRACE_MS: u64 = 350;

/// Exact physical-pixel placement computed for Slate's docked shelf window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShelfGeometry {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// Lock-free state machine tracking temporary `always_on_top(false)` yield while the
/// Windows 11 Native Share flyout is displayed above Slate's shelf.
///
/// Packs `(generation: 62 bits | phase: 2 bits)` into one `AtomicU64` so async WinRT
/// `ShareCompleted` / `ShareCanceled` callbacks, `WindowEvent::Focused`, and explicit
/// `show_shelf` calls coordinate with zero locks and zero TOCTOU races.
#[derive(Default)]
pub struct TopmostYieldState {
    packed: AtomicU64,
    yielded_at_ms: AtomicU64,
}

impl TopmostYieldState {
    #[inline]
    fn pack(generation: u64, phase: u64) -> u64 {
        (generation << 2) | (phase & TOPMOST_PHASE_MASK)
    }

    #[inline]
    fn unpack(raw: u64) -> (u64, u64) {
        (raw >> 2, raw & TOPMOST_PHASE_MASK)
    }

    /// Marks `main` as temporarily non-topmost for a new Share flyout session and returns
    /// its monotonically increasing generation token.
    pub fn mark_yielded(&self, now_ms: u64) -> u64 {
        self.yielded_at_ms.store(now_ms, Ordering::Relaxed);
        let mut cur = self.packed.load(Ordering::Acquire);
        loop {
            let (generation, _) = Self::unpack(cur);
            let next_gen = generation.wrapping_add(1) & (u64::MAX >> 2);
            let next = Self::pack(next_gen, TOPMOST_YIELDED_PENDING_BLUR);
            match self
                .packed
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return next_gen,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Processes `WindowEvent::Focused(focused)` for Slate's `main` shelf window.
    /// Returns `true` when `always_on_top(true)` should be restored immediately.
    pub fn on_focus_change(&self, focused: bool, now_ms: u64) -> bool {
        let mut cur = self.packed.load(Ordering::Acquire);
        loop {
            let (generation, phase) = Self::unpack(cur);
            if phase == TOPMOST_NORMAL {
                return false;
            }
            if !focused {
                if phase == TOPMOST_YIELDED_BLURRED {
                    return false;
                }
                let next = Self::pack(generation, TOPMOST_YIELDED_BLURRED);
                match self.packed.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return false,
                    Err(actual) => {
                        cur = actual;
                        continue;
                    }
                }
            }
            let elapsed = now_ms.saturating_sub(self.yielded_at_ms.load(Ordering::Relaxed));
            if phase == TOPMOST_YIELDED_BLURRED || elapsed >= TOPMOST_FOCUS_GRACE_MS {
                let next = Self::pack(generation, TOPMOST_NORMAL);
                match self.packed.compare_exchange_weak(
                    cur,
                    next,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                ) {
                    Ok(_) => return true,
                    Err(actual) => cur = actual,
                }
            } else {
                return false;
            }
        }
    }

    /// Restores topmost ONLY if `expected_gen` is still the active yielded Share session.
    pub fn take_restore_for_gen(&self, expected_gen: u64) -> bool {
        let mut cur = self.packed.load(Ordering::Acquire);
        loop {
            let (generation, phase) = Self::unpack(cur);
            if phase == TOPMOST_NORMAL || generation != expected_gen {
                return false;
            }
            let next = Self::pack(generation, TOPMOST_NORMAL);
            match self
                .packed
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }

    /// Forces restoration unconditionally (e.g. `show_shelf` or tray toggle).
    pub fn take_restore(&self) -> bool {
        let mut cur = self.packed.load(Ordering::Acquire);
        loop {
            let (generation, phase) = Self::unpack(cur);
            if phase == TOPMOST_NORMAL {
                return false;
            }
            let next = Self::pack(generation, TOPMOST_NORMAL);
            match self
                .packed
                .compare_exchange_weak(cur, next, Ordering::AcqRel, Ordering::Acquire)
            {
                Ok(_) => return true,
                Err(actual) => cur = actual,
            }
        }
    }
}

/// Tracks the shelf's collapsed state, active dock edge (Top / Bottom), last requested
/// logical layout dimensions, and Share topmost yield safely across threads.
pub struct ShelfUiState {
    pub collapsed: AtomicBool,
    pub dock_edge: AtomicU8,
    pub last_layout: Mutex<(f64, f64)>,
    pub share_topmost: TopmostYieldState,
}

impl Default for ShelfUiState {
    fn default() -> Self {
        Self {
            collapsed: AtomicBool::new(false),
            dock_edge: AtomicU8::new(DOCK_EDGE_TOP),
            last_layout: Mutex::new((SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT)),
            share_topmost: TopmostYieldState::default(),
        }
    }
}

impl ShelfUiState {
    pub fn get_dock_edge(&self) -> DockEdge {
        if self.dock_edge.load(Ordering::Relaxed) == DOCK_EDGE_BOTTOM {
            DockEdge::Bottom
        } else {
            DockEdge::Top
        }
    }

    pub fn set_dock_edge(&self, edge: DockEdge) {
        let raw = match edge {
            DockEdge::Top => DOCK_EDGE_TOP,
            DockEdge::Bottom => DOCK_EDGE_BOTTOM,
        };
        self.dock_edge.store(raw, Ordering::Relaxed);
    }

    pub fn record_layout(&self, width: f64, height: f64) {
        let clamped_w = width.clamp(SHELF_MIN_WIDTH, SHELF_MAX_WIDTH);
        let clamped_h = height.clamp(SHELF_MIN_HEIGHT, SHELF_MAX_HEIGHT);
        // Never overwrite the saved expanded silhouette with collapsed-tab dimensions.
        if clamped_h <= SHELF_COLLAPSED_HEIGHT + 1.0 {
            return;
        }
        if let Ok(mut guard) = self.last_layout.lock() {
            *guard = (clamped_w, clamped_h);
        }
    }

    /// Returns the last non-collapsed shelf dimensions (e.g. Temp, All Temp, Folders,
    /// Note Card, or Settings) so restoring after `PrtScn` -> `Esc` or tray show never
    /// clips taller cards back down to `652 x 192`.
    pub fn restored_open_layout(&self) -> (f64, f64) {
        self.last_layout
            .lock()
            .map(|guard| {
                (
                    guard.0.clamp(SHELF_MIN_WIDTH, SHELF_MAX_WIDTH),
                    guard.1.clamp(SHELF_OPEN_HEIGHT, SHELF_MAX_HEIGHT),
                )
            })
            .unwrap_or((SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT))
    }

    pub fn current_layout(&self) -> (f64, f64) {
        if self.collapsed.load(Ordering::Relaxed) {
            return (SHELF_COLLAPSED_WIDTH, SHELF_COLLAPSED_HEIGHT);
        }
        self.restored_open_layout()
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShelfStatePayload {
    pub collapsed: bool,
}

/// Pure, DPI-exact geometry calculation for Slate's Top Edge or Bottom Edge shelf docking.
/// Uses the monitor's usable `work_area` so Slate automatically clears:
/// - Windows 11 Taskbar (bottom, top, left, right, or auto-hidden)
/// - macOS Menu Bar (~25pt+ / notch) and macOS Dock
/// - Linux desktop panels
#[allow(clippy::too_many_arguments)]
pub fn compute_docked_shelf_geometry(
    work_x: i32,
    work_y: i32,
    work_w: u32,
    work_h: u32,
    mon_y: i32,
    scale_factor: f64,
    logical_w: f64,
    logical_h: f64,
    dock_edge: DockEdge,
    is_macos: bool,
) -> ShelfGeometry {
    let scale = scale_factor.max(0.5);

    // Reserve macOS Menu Bar (~25 logical px) if work_area did not already offset `y`.
    let effective_top = if is_macos && work_y <= mon_y {
        mon_y + (25.0 * scale).round() as i32
    } else {
        work_y
    };
    let work_bottom = work_y + work_h as i32;
    let effective_work_h = (work_bottom - effective_top).max(1) as u32;

    let work_logical_w = (work_w as f64 / scale).max(SHELF_MIN_WIDTH);
    let work_logical_h = (effective_work_h as f64 / scale).max(SHELF_MIN_HEIGHT);

    let max_w = SHELF_MAX_WIDTH.min(work_logical_w);
    let max_h = (work_logical_h - 12.0).clamp(SHELF_MIN_HEIGHT, SHELF_MAX_HEIGHT);

    let clamped_w = logical_w.clamp(SHELF_MIN_WIDTH.min(max_w), max_w);
    let clamped_h = logical_h.clamp(SHELF_MIN_HEIGHT, max_h);

    let phys_w = ((clamped_w * scale).round() as u32).clamp(1, work_w.max(1));
    let phys_h = ((clamped_h * scale).round() as u32).clamp(1, effective_work_h);

    let x = work_x + ((work_w as i32 - phys_w as i32) / 2);
    let y = match dock_edge {
        DockEdge::Top => effective_top,
        DockEdge::Bottom => (work_bottom - phys_h as i32).max(effective_top),
    };

    ShelfGeometry {
        x,
        y,
        width: phys_w,
        height: phys_h,
    }
}

/// Configures Slate's frameless transparent shelf window at startup using the persisted dock edge.
pub fn configure_shelf_window(window: &WebviewWindow, dock_edge: DockEdge) -> tauri::Result<()> {
    configure_transparent_surface(window);
    window
        .app_handle()
        .state::<ShelfUiState>()
        .set_dock_edge(dock_edge);
    apply_shelf_geometry(window, SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT, dock_edge)
}

/// Applies DPI-exact physical size and edge-flushed position to `main`.
/// When growing at Bottom Edge, moves upward BEFORE resizing so the shelf never overlaps the taskbar.
fn apply_shelf_geometry(
    window: &WebviewWindow,
    logical_w: f64,
    logical_h: f64,
    dock_edge: DockEdge,
) -> tauri::Result<()> {
    let Some(monitor) = window.primary_monitor()? else {
        window.set_size(LogicalSize::new(logical_w, logical_h))?;
        return Ok(());
    };

    let work = monitor.work_area();
    let geom = compute_docked_shelf_geometry(
        work.position.x,
        work.position.y,
        work.size.width,
        work.size.height,
        monitor.position().y,
        monitor.scale_factor(),
        logical_w,
        logical_h,
        dock_edge,
        cfg!(target_os = "macos"),
    );

    let prev_h = window.outer_size().ok().map(|s| s.height).unwrap_or(0);
    if dock_edge == DockEdge::Bottom && geom.height > prev_h {
        window.set_position(PhysicalPosition::new(geom.x, geom.y))?;
        window.set_size(PhysicalSize::new(geom.width, geom.height))?;
        window.set_position(PhysicalPosition::new(geom.x, geom.y))?;
    } else {
        window.set_size(PhysicalSize::new(geom.width, geom.height))?;
        window.set_position(PhysicalPosition::new(geom.x, geom.y))?;
    }

    Ok(())
}

/// Resizes and re-docks the shelf window smoothly for dynamic UI states:
/// - Collapsed tab (`300 × 52`)
/// - Temp shelf (`652 × 192`)
/// - Temp shelf + Settings (`652 × 490`) or Note Card (`652 × 564`)
/// - Folders / Search view (`652 × 362`, or taller with Note Card / Settings)
pub fn set_shelf_layout(app: &AppHandle, width: f64, height: f64) -> Result<(), String> {
    let ui_state = app.state::<ShelfUiState>();
    let clamped_w = width.clamp(SHELF_MIN_WIDTH, SHELF_MAX_WIDTH);
    let clamped_h = height.clamp(SHELF_MIN_HEIGHT, SHELF_MAX_HEIGHT);
    if !ui_state.collapsed.load(Ordering::Relaxed) {
        ui_state.record_layout(clamped_w, clamped_h);
    }

    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };

    let dock_edge = ui_state.get_dock_edge();
    apply_shelf_geometry(&window, clamped_w, clamped_h, dock_edge)
        .map_err(|e| format!("Failed to update shelf layout: {e}"))
}

/// Updates the active dock edge (`Top` or `Bottom`) and immediately re-docks the shelf window.
pub fn set_dock_edge(app: &AppHandle, edge: DockEdge) -> Result<(), String> {
    let ui_state = app.state::<ShelfUiState>();
    ui_state.set_dock_edge(edge);
    redock_shelf(app)
}

/// Re-computes and applies the exact docked geometry (e.g. after dock-edge flip or DPI change).
pub fn redock_shelf(app: &AppHandle) -> Result<(), String> {
    let ui_state = app.state::<ShelfUiState>();
    let (w, h) = ui_state.current_layout();
    let edge = ui_state.get_dock_edge();

    let Some(window) = app.get_webview_window("main") else {
        return Ok(());
    };

    apply_shelf_geometry(&window, w, h, edge)
        .map_err(|e| format!("Failed to re-dock shelf window: {e}"))
}

/// Switches the shelf between Open (restoring the last recorded expanded layout such as
/// Temp, All Temp, Folders, Note Card, or Settings) and Collapsed (the compact 3-button tab).
pub fn set_shelf_collapsed(app: &AppHandle, collapsed: bool) -> Result<(), String> {
    let ui_state = app.state::<ShelfUiState>();
    ui_state.collapsed.store(collapsed, Ordering::Relaxed);

    if let Some(window) = app.get_webview_window("main") {
        let (w, h) = if collapsed {
            (SHELF_COLLAPSED_WIDTH, SHELF_COLLAPSED_HEIGHT)
        } else {
            ui_state.restored_open_layout()
        };

        let edge = ui_state.get_dock_edge();
        apply_shelf_geometry(&window, w, h, edge)
            .map_err(|e| format!("Failed to resize shelf window: {e}"))?;
        let _ = window.show();
    }

    let _ = app.emit("shelf-state-changed", ShelfStatePayload { collapsed });
    Ok(())
}

pub fn is_shelf_collapsed(app: &AppHandle) -> bool {
    app.state::<ShelfUiState>()
        .collapsed
        .load(Ordering::Relaxed)
}

/// Temporarily clears `always_on_top` (`WS_EX_TOPMOST`) on Slate's `main` shelf window
/// right before invoking Windows 11's Native Share flyout so the flyout renders above Slate.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn yield_topmost_for_share(window: &WebviewWindow) -> Option<u64> {
    if window.label() != "main" {
        return None;
    }
    if window.set_always_on_top(false).is_ok() {
        let generation = window
            .app_handle()
            .state::<ShelfUiState>()
            .share_topmost
            .mark_yielded(crate::storage::now_epoch_ms());
        Some(generation)
    } else {
        None
    }
}

/// Restores `always_on_top(true)` on Slate's `main` shelf window ONLY if `expected_gen`
/// is still the active yielded Share session.
#[cfg_attr(not(target_os = "windows"), allow(dead_code))]
pub fn restore_topmost_for_share_gen(app: &AppHandle, expected_gen: u64) {
    let ui_state = app.state::<ShelfUiState>();
    if ui_state.share_topmost.take_restore_for_gen(expected_gen) {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_always_on_top(true);
        }
    }
}

/// Restores `always_on_top(true)` on Slate's `main` shelf window if it was yielded for Share.
pub fn restore_topmost_after_share(app: &AppHandle) {
    let ui_state = app.state::<ShelfUiState>();
    if ui_state.share_topmost.take_restore() {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_always_on_top(true);
        }
    }
}

/// Handles `WindowEvent::Focused` on `main`, restoring `always_on_top(true)` once Slate
/// regains focus after the Native Share flyout closes.
pub fn handle_main_window_focus_change(app: &AppHandle, focused: bool) {
    let ui_state = app.state::<ShelfUiState>();
    if ui_state
        .share_topmost
        .on_focus_change(focused, crate::storage::now_epoch_ms())
    {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.set_always_on_top(true);
        }
    }
}

/// Restores the shelf window (respecting whether it should expand or remain collapsed).
pub fn show_shelf(app: &AppHandle, expand: bool) {
    restore_topmost_after_share(app);
    let target_collapsed = if expand {
        false
    } else {
        is_shelf_collapsed(app)
    };
    let _ = set_shelf_collapsed(app, target_collapsed);
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.set_focus();
    }
}

/// Hides the shelf completely (used during screen capture and tray "Hide Completely").
pub fn hide_shelf_completely(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.hide();
    }
}

/// Left-click tray behavior:
/// - If completely hidden -> show expanded shelf.
/// - If visible -> toggle between Expanded and Collapsed 3-button tab.
pub fn toggle_shelf_from_tray(app: &AppHandle) {
    restore_topmost_after_share(app);
    let Some(window) = app.get_webview_window("main") else {
        return;
    };

    let visible = window.is_visible().unwrap_or(false);
    if !visible {
        show_shelf(app, true);
        return;
    }

    let currently_collapsed = is_shelf_collapsed(app);
    let _ = set_shelf_collapsed(app, !currently_collapsed);
    if currently_collapsed {
        let _ = window.set_focus();
    }
}

/// Spawns one frameless always-on-top overlay window per physical monitor so mixed-DPI
/// multi-monitor setups render pixel-perfect frozen screenshots without distortion.
/// Windows start hidden (`visible(false)`) and appear once their `<img onLoad>` signals ready.
pub fn open_capture_overlays(app: &AppHandle, session: &CaptureSession) -> Result<(), String> {
    close_all_overlays(app);

    let mode_str = match session.mode {
        CaptureMode::Crop => "crop",
        CaptureMode::Window => "window",
        CaptureMode::Full => "crop",
    };

    for mon in &session.monitors {
        let label = format!("overlay-{}", mon.index);
        let url_path = format!(
            "index.html?view=overlay&monitor={}&mode={}",
            mon.index, mode_str
        );

        let scale = mon.scale_factor.max(0.5) as f64;
        let logical_w = (mon.width as f64 / scale).max(100.0);
        let logical_h = (mon.height as f64 / scale).max(100.0);

        let overlay = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url_path.into()))
            .title("Slate Capture")
            .inner_size(logical_w, logical_h)
            .decorations(false)
            .transparent(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .shadow(false)
            .resizable(false)
            .visible(false)
            .build()
            .map_err(|e| format!("Failed to create overlay window {label}: {e}"))?;

        disable_dwm_rounding(&overlay);

        // Lock exact physical monitor rectangle (position first so Windows applies
        // the target monitor's DPI before sizing, then re-lock position).
        let _ = overlay.set_position(PhysicalPosition::new(mon.x, mon.y));
        let _ = overlay.set_size(PhysicalSize::new(mon.width, mon.height));
        let _ = overlay.set_position(PhysicalPosition::new(mon.x, mon.y));
    }

    Ok(())
}

/// Reveals a prepared overlay once its frozen bitmap has finished painting (zero white flash).
pub fn reveal_overlay(app: &AppHandle, label: &str, should_focus: bool) {
    if let Some(overlay) = app.get_webview_window(label) {
        let _ = overlay.show();
        if should_focus {
            let _ = overlay.set_focus();
        }
    }
}

/// Destroys every active `overlay-*` capture window cleanly without triggering CloseRequested loops.
pub fn close_all_overlays(app: &AppHandle) {
    let overlay_labels: Vec<String> = app
        .webview_windows()
        .keys()
        .filter(|label| label.starts_with("overlay-"))
        .cloned()
        .collect();

    for label in overlay_labels {
        if let Some(win) = app.get_webview_window(&label) {
            let _ = win.destroy();
        }
    }
}

/// Opens (or focuses) a frameless always-on-top floating Pin window (`pin-<id>`) for a capture
/// so users can keep any reference screenshot pinned cleanly above code editors or browsers.
pub fn open_pin_window(app: &AppHandle, item: &CaptureItem) -> Result<String, String> {
    let label = format!("pin-{}", item.id);
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.show();
        let _ = existing.set_focus();
        return Ok(label);
    }

    let (init_w, init_h) = compute_initial_pin_size(item.width, item.height);
    let url_path = format!("index.html?view=pin&id={}", item.id);

    let pin_win = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url_path.into()))
        .title("Slate Pin")
        .inner_size(init_w, init_h)
        .decorations(false)
        .transparent(true)
        .always_on_top(true)
        .skip_taskbar(true)
        .shadow(false)
        .resizable(false)
        .visible(true)
        .build()
        .map_err(|e| format!("Failed creating pinned window {label}: {e}"))?;

    configure_transparent_surface(&pin_win);

    // Position clearly away from whichever edge Slate's shelf is docked to,
    // cascaded gently if multiple pins are open and clamped within the monitor work area.
    let existing_pins = app
        .webview_windows()
        .keys()
        .filter(|k| k.starts_with("pin-"))
        .count();
    let offset_step = ((existing_pins.saturating_sub(1)) % 6) as f64 * 26.0;
    let dock_edge = app.state::<ShelfUiState>().get_dock_edge();

    if let Ok(Some(monitor)) = pin_win.primary_monitor() {
        let scale = monitor.scale_factor().max(0.5);
        let work = monitor.work_area();
        let phys_w = (init_w * scale).round() as i32;
        let phys_h = (init_h * scale).round() as i32;

        let raw_x = work.position.x
            + ((work.size.width as i32 - phys_w) / 2)
            + (offset_step * scale).round() as i32;
        let top_margin_logical = match dock_edge {
            DockEdge::Top => 204.0 + offset_step,
            DockEdge::Bottom => 56.0 + offset_step,
        };
        let raw_y = work.position.y + (top_margin_logical * scale).round() as i32;

        let max_x = work.position.x + (work.size.width as i32 - phys_w).max(0);
        let max_y = work.position.y + (work.size.height as i32 - phys_h).max(0);
        let x = raw_x.clamp(work.position.x, max_x);
        let y = raw_y.clamp(work.position.y, max_y);
        let _ = pin_win.set_position(PhysicalPosition::new(x, y));
    }

    let _ = pin_win.set_focus();
    Ok(label)
}

/// Closes an open floating Pin window (`pin-<id>`) if present (e.g. when capture is deleted).
pub fn close_pin_window(app: &AppHandle, id: &str) {
    let label = format!("pin-{id}");
    if let Some(win) = app.get_webview_window(&label) {
        let _ = win.destroy();
    }
}

/// Resizes an active `pin-*` window smoothly around its current center (used for mouse-wheel zoom)
/// while preserving aspect ratio and clamping inside the current monitor's usable work area.
pub fn resize_pin_window(window: &WebviewWindow, width: f64, height: f64) -> Result<(), String> {
    if !window.label().starts_with("pin-") {
        return Err("Only pinned windows support pin resize".to_string());
    }

    let monitor_opt = window
        .current_monitor()
        .ok()
        .flatten()
        .or_else(|| window.primary_monitor().ok().flatten());

    let scale = monitor_opt
        .as_ref()
        .map(|m| m.scale_factor())
        .or_else(|| window.scale_factor().ok())
        .unwrap_or(1.0)
        .max(0.5);

    let (max_w, max_h) = monitor_opt
        .as_ref()
        .map(|m| {
            let work = m.work_area();
            let lw = (work.size.width as f64 / scale - 48.0).clamp(240.0, 1400.0);
            let lh = (work.size.height as f64 / scale - 48.0).clamp(180.0, 1000.0);
            (lw, lh)
        })
        .unwrap_or((1400.0, 1000.0));

    let (target_w, target_h) = compute_resized_pin_size(width, height, max_w, max_h);

    let old_pos = window.outer_position().ok();
    let old_size = window.outer_size().ok();

    window
        .set_size(LogicalSize::new(target_w, target_h))
        .map_err(|e| format!("Failed resizing pinned window: {e}"))?;

    if let (Some(pos), Some(size)) = (old_pos, old_size) {
        let new_phys_w = (target_w * scale).round() as i32;
        let new_phys_h = (target_h * scale).round() as i32;
        let dx = (size.width as i32 - new_phys_w) / 2;
        let dy = (size.height as i32 - new_phys_h) / 2;
        let mut nx = pos.x + dx;
        let mut ny = pos.y + dy;

        if let Some(m) = monitor_opt {
            let work = m.work_area();
            let min_x = work.position.x;
            let min_y = work.position.y;
            let max_x = work.position.x + (work.size.width as i32 - new_phys_w).max(0);
            let max_y = work.position.y + (work.size.height as i32 - new_phys_h).max(0);
            nx = nx.clamp(min_x, max_x);
            ny = ny.clamp(min_y, max_y);
        }

        let _ = window.set_position(PhysicalPosition::new(nx, ny));
    }

    Ok(())
}

/// Scales a requested Pin window size proportionally into `[min..max]` bounds without distorting
/// aspect ratio (only clamping extreme ultra-thin strips to a minimum draggable 48px thickness).
pub fn compute_resized_pin_size(req_w: f64, req_h: f64, max_w: f64, max_h: f64) -> (f64, f64) {
    let mut w = req_w.max(1.0);
    let mut h = req_h.max(1.0);

    let down = (max_w / w).min(max_h / h).min(1.0);
    w *= down;
    h *= down;

    let min_w = 120.0_f64.min(max_w);
    let min_h = 72.0_f64.min(max_h);
    if w < min_w && h < min_h {
        let up = (min_w / w).min(min_h / h).min(max_w / w).min(max_h / h);
        w *= up;
        h *= up;
    }

    (
        w.round().clamp(64.0, max_w),
        h.round().clamp(48.0, max_h),
    )
}

/// Computes an ergonomic initial logical size for a floating Pin window preserving aspect ratio.
pub fn compute_initial_pin_size(img_w: u32, img_h: u32) -> (f64, f64) {
    let w = img_w.max(1) as f64;
    let h = img_h.max(1) as f64;
    let max_w = 500.0;
    let max_h = 420.0;
    let min_w = 200.0;
    let min_h = 120.0;

    let downscale = (max_w / w).min(max_h / h).min(1.0);
    let mut tw = w * downscale;
    let mut th = h * downscale;

    if tw < min_w && th < min_h {
        let upscale = (min_w / tw).min(min_h / th).min(max_w / tw).min(max_h / th);
        tw *= upscale;
        th *= upscale;
    }

    (
        tw.round().clamp(96.0, max_w),
        th.round().clamp(48.0, max_h),
    )
}

#[cfg(target_os = "windows")]
fn configure_transparent_surface(window: &WebviewWindow) {
    // We intentionally avoid rectangular Win11 `apply_acrylic` on the compound curved canopy +
    // narrower 3-button tab HWND so zero blurry rectangular bleed appears around the 38px curves
    // or beside the compact tab. Instead, WebView2 composites crisp per-pixel smoked-black glass.
    disable_dwm_rounding(window);
}

#[cfg(not(target_os = "windows"))]
fn configure_transparent_surface(_window: &WebviewWindow) {}

#[cfg(target_os = "windows")]
fn disable_dwm_rounding(window: &WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{
        DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
    };

    if let Ok(hwnd_wrapper) = window.hwnd() {
        let hwnd = hwnd_wrapper.0 as *mut std::ffi::c_void;
        let preference: u32 = DWMWCP_DONOTROUND as u32;
        // SAFETY: `hwnd` is a live Win32 top-level window handle owned by Tauri,
        // and `preference` is a valid 4-byte `DWM_WINDOW_CORNER_PREFERENCE`.
        unsafe {
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&preference as *const u32).cast::<std::ffi::c_void>(),
                std::mem::size_of::<u32>() as u32,
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn disable_dwm_rounding(_window: &WebviewWindow) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn docks_top_and_bottom_flush_across_windows_dpi_and_taskbar_layouts() {
        // Windows 11 1920x1080 @ 100% DPI with 48px bottom taskbar -> work_area height = 1032
        let top = compute_docked_shelf_geometry(
            0,
            0,
            1920,
            1032,
            0,
            1.0,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Top,
            false,
        );
        assert_eq!(top.x, (1920 - 652) / 2);
        assert_eq!(top.y, 0);
        assert_eq!(top.width, 652);
        assert_eq!(top.height, 192);

        let bottom = compute_docked_shelf_geometry(
            0,
            0,
            1920,
            1032,
            0,
            1.0,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Bottom,
            false,
        );
        assert_eq!(bottom.x, (1920 - 652) / 2);
        assert_eq!(bottom.y + bottom.height as i32, 1032);

        // Windows 11 2560x1440 @ 125% DPI (scale = 1.25) with 60px physical bottom taskbar
        let qhd_125 = compute_docked_shelf_geometry(
            0,
            0,
            2560,
            1380,
            0,
            1.25,
            SHELF_OPEN_WIDTH,
            564.0,
            DockEdge::Bottom,
            false,
        );
        assert_eq!(qhd_125.width, 815);
        assert_eq!(qhd_125.height, 705);
        assert_eq!(qhd_125.y + qhd_125.height as i32, 1380);

        // 4K 3840x2160 @ 150% DPI with left-docked taskbar (work_x = 96, work_w = 3744)
        let uhd_left_tb = compute_docked_shelf_geometry(
            96,
            0,
            3744,
            2160,
            0,
            1.5,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Top,
            false,
        );
        assert_eq!(uhd_left_tb.width, 978);
        assert_eq!(uhd_left_tb.x, 96 + (3744 - 978) / 2);
        assert_eq!(uhd_left_tb.y, 0);

        // Compact 1366x768 laptop @ 125% DPI (work_h = 720 -> 576 logical px) opening tall Folders+Card (720)
        // Must clamp cleanly inside work area and stay flush at bottom without dipping under taskbar!
        let laptop = compute_docked_shelf_geometry(
            0,
            0,
            1366,
            720,
            0,
            1.25,
            SHELF_OPEN_WIDTH,
            720.0,
            DockEdge::Bottom,
            false,
        );
        assert!(laptop.y >= 0);
        assert_eq!(laptop.y + laptop.height as i32, 720);
    }

    #[test]
    fn docks_cleanly_clearing_macos_menubar_dock_and_negative_monitor_origins() {
        // macOS Retina 2880x1800 @ 2.0 scale: work_area clears 50px Menu Bar & 130px Dock
        let mac_top = compute_docked_shelf_geometry(
            0,
            50,
            2880,
            1620,
            0,
            2.0,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Top,
            true,
        );
        assert_eq!(mac_top.y, 50);

        let mac_bottom = compute_docked_shelf_geometry(
            0,
            50,
            2880,
            1620,
            0,
            2.0,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Bottom,
            true,
        );
        assert_eq!(mac_bottom.y + mac_bottom.height as i32, 1670);

        // macOS fallback when work_y == mon_y still reserves 25 logical px Menu Bar
        let mac_fallback = compute_docked_shelf_geometry(
            0,
            0,
            2880,
            1800,
            0,
            2.0,
            SHELF_OPEN_WIDTH,
            SHELF_OPEN_HEIGHT,
            DockEdge::Top,
            true,
        );
        assert_eq!(mac_fallback.y, 50);

        // Secondary monitor with negative x/y coordinates
        let neg_mon = compute_docked_shelf_geometry(
            -1920,
            -200,
            1920,
            1040,
            -200,
            1.0,
            SHELF_COLLAPSED_WIDTH,
            SHELF_COLLAPSED_HEIGHT,
            DockEdge::Bottom,
            false,
        );
        assert_eq!(neg_mon.x, -1920 + (1920 - 300) / 2);
        assert_eq!(neg_mon.y + neg_mon.height as i32, 840);
    }

    #[test]
    fn pin_sizing_preserves_aspect_ratio_and_respects_monitor_bounds() {
        let (w, h) = compute_initial_pin_size(1600, 800);
        assert_eq!((w, h), (500.0, 250.0));

        let (rw, rh) = compute_resized_pin_size(1200.0, 600.0, 900.0, 500.0);
        assert_eq!((rw, rh), (900.0, 450.0));

        let (bw, bh) = compute_resized_pin_size(250.0, 50.0, 1200.0, 800.0);
        assert_eq!((bw, bh), (250.0, 50.0));
    }

    #[test]
    fn share_topmost_yield_restores_on_refocus_or_explicit_show_without_premature_restore() {
        let state = TopmostYieldState::default();

        assert!(!state.on_focus_change(false, 1_000));
        assert!(!state.on_focus_change(true, 1_010));
        assert!(!state.take_restore_for_gen(0));
        assert!(!state.take_restore());

        let gen1 = state.mark_yielded(2_000);
        assert!(!state.on_focus_change(true, 2_015));

        assert!(!state.on_focus_change(false, 2_050));
        assert!(state.on_focus_change(true, 2_090));
        assert!(!state.on_focus_change(true, 2_500));
        assert!(!state.take_restore_for_gen(gen1));
        assert!(!state.take_restore());

        let gen2 = state.mark_yielded(3_000);
        assert!(gen2 > gen1);
        assert!(!state.on_focus_change(false, 3_030));
        assert!(state.take_restore_for_gen(gen2));
        assert!(!state.take_restore_for_gen(gen2));
        assert!(!state.on_focus_change(true, 3_500));

        let gen3 = state.mark_yielded(4_000);
        assert!(gen3 > gen2);
        assert!(!state.take_restore_for_gen(gen2));
        assert!(state.take_restore_for_gen(gen3));

        let _gen4 = state.mark_yielded(5_000);
        assert!(!state.on_focus_change(true, 5_200));
        assert!(state.on_focus_change(true, 5_400));

        let _gen5 = state.mark_yielded(8_000);
        assert!(state.take_restore());
        assert!(!state.take_restore());
    }

    #[test]
    fn shelf_ui_state_preserves_tall_layout_across_collapse_and_restore() {
        let ui = ShelfUiState::default();
        assert_eq!(ui.restored_open_layout(), (SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT));

        // Settings Card open on Temp shelf -> taller silhouette recorded
        ui.record_layout(SHELF_OPEN_WIDTH, 536.0);
        assert_eq!(ui.current_layout(), (SHELF_OPEN_WIDTH, 536.0));

        // Collapsed-sized writes must NEVER overwrite the saved open silhouette
        ui.record_layout(SHELF_COLLAPSED_WIDTH, SHELF_COLLAPSED_HEIGHT);
        assert_eq!(ui.restored_open_layout(), (SHELF_OPEN_WIDTH, 536.0));

        // While collapsed, current_layout reports collapsed tab; restoring brings back 536.0
        ui.collapsed.store(true, Ordering::Relaxed);
        assert_eq!(ui.current_layout(), (SHELF_COLLAPSED_WIDTH, SHELF_COLLAPSED_HEIGHT));
        ui.collapsed.store(false, Ordering::Relaxed);
        assert_eq!(ui.restored_open_layout(), (SHELF_OPEN_WIDTH, 536.0));
        assert_eq!(ui.current_layout(), (SHELF_OPEN_WIDTH, 536.0));

        // Closing Settings back to default Temp strip updates recorded height cleanly
        ui.record_layout(SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT);
        assert_eq!(ui.restored_open_layout(), (SHELF_OPEN_WIDTH, SHELF_OPEN_HEIGHT));
    }
}
