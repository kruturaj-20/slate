use std::sync::Mutex;

use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Wry,
};

use crate::window;

const TRAY_ID: &str = "slate-tray";
const MENU_CAPTURE_CROP_ID: &str = "capture_crop";
const MENU_TOGGLE_SHELF_ID: &str = "toggle_shelf";
const MENU_SETTINGS_ID: &str = "open_settings";
const MENU_HIDE_COMPLETELY_ID: &str = "hide_completely";
const MENU_QUIT_ID: &str = "quit_app";

/// Holds a handle to the tray's Capture menu item so live hotkey changes in Settings
/// immediately refresh both the menu label and tray tooltip.
#[derive(Default)]
pub struct TrayState {
    crop_item: Mutex<Option<MenuItem<Wry>>>,
}

/// Builds Slate's native system tray icon:
/// - Left click toggles Open shelf <-> Collapsed 3-button tab (or restores if hidden).
/// - Right click opens a minimal Capture / Shelf / Settings / Hide / Quit menu.
pub fn setup_tray(app: &AppHandle, active_hotkey: &str) -> tauri::Result<()> {
    let crop_label = format!("Capture Crop ({active_hotkey})");
    let crop_item = MenuItem::with_id(app, MENU_CAPTURE_CROP_ID, crop_label, true, None::<&str>)?;
    let toggle_item = MenuItem::with_id(
        app,
        MENU_TOGGLE_SHELF_ID,
        "Expand / Collapse Shelf",
        true,
        None::<&str>,
    )?;
    let settings_item =
        MenuItem::with_id(app, MENU_SETTINGS_ID, "Settings", true, None::<&str>)?;
    let hide_item = MenuItem::with_id(
        app,
        MENU_HIDE_COMPLETELY_ID,
        "Hide Completely",
        true,
        None::<&str>,
    )?;
    let sep = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, MENU_QUIT_ID, "Quit Slate", true, None::<&str>)?;

    let menu = Menu::with_items(
        app,
        &[
            &crop_item,
            &toggle_item,
            &settings_item,
            &hide_item,
            &sep,
            &quit_item,
        ],
    )?;

    if let Ok(mut guard) = app.state::<TrayState>().crop_item.lock() {
        *guard = Some(crop_item);
    }

    let tooltip = format!("Slate ({active_hotkey})");

    let mut builder = TrayIconBuilder::with_id(TRAY_ID)
        .menu(&menu)
        .tooltip(&tooltip)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id.as_ref() {
            MENU_CAPTURE_CROP_ID => {
                let app_clone = app.clone();
                tauri::async_runtime::spawn(async move {
                    let _ = crate::trigger_crop_from_hotkey(app_clone).await;
                });
            }
            MENU_TOGGLE_SHELF_ID => window::toggle_shelf_from_tray(app),
            MENU_SETTINGS_ID => {
                window::show_shelf(app, true);
                let _ = app.emit("open-settings", ());
            }
            MENU_HIDE_COMPLETELY_ID => window::hide_shelf_completely(app),
            MENU_QUIT_ID => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                window::toggle_shelf_from_tray(tray.app_handle());
            }
        });

    if let Some(icon) = app.default_window_icon() {
        builder = builder.icon(icon.clone());
    }

    builder.build(app)?;
    Ok(())
}

/// Refreshes the system tray tooltip and Capture menu item label after a custom hotkey rebind.
pub fn update_tray_hotkey(app: &AppHandle, active_hotkey: &str) {
    if let Ok(guard) = app.state::<TrayState>().crop_item.lock() {
        if let Some(item) = guard.as_ref() {
            let _ = item.set_text(format!("Capture Crop ({active_hotkey})"));
        }
    }

    if let Some(tray) = app.tray_by_id(TRAY_ID) {
        let _ = tray.set_tooltip(Some(format!("Slate ({active_hotkey})")));
    }
}
