use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

use crate::settings::AppSettings;

pub const PRIMARY_LABEL: &str = "PrtScn";
pub const FALLBACK_LABEL: &str = "Alt+Shift+S";

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyRegistration {
    pub active_hotkey: String,
    pub used_fallback: bool,
    pub toggle_shelf_hotkey: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyEventPayload {
    pub shortcut: String,
    pub triggered_at_ms: u64,
}

#[derive(Debug, Default)]
struct ActiveHotkeys {
    capture: Option<(Shortcut, String)>,
    toggle_shelf: Option<(Shortcut, String)>,
    used_fallback: bool,
    paused: bool,
}

/// Thread-safe state tracking Slate's currently registered global shortcuts so they can be
/// rebound live from Settings with atomic rollback and paused (temporarily unregistered)
/// during key recording so pressing an existing hotkey like `PrtScn` reaches the UI cleanly.
#[derive(Default)]
pub struct HotkeyRuntimeState {
    inner: Mutex<ActiveHotkeys>,
    os_lock: Mutex<()>,
}

impl HotkeyRuntimeState {
    pub fn snapshot(&self) -> HotkeyRegistration {
        let guard = match self.inner.lock() {
            Ok(g) => g,
            Err(_) => {
                return HotkeyRegistration {
                    active_hotkey: "Unavailable".to_string(),
                    used_fallback: true,
                    toggle_shelf_hotkey: None,
                };
            }
        };

        HotkeyRegistration {
            active_hotkey: guard
                .capture
                .as_ref()
                .map(|(_, label)| label.clone())
                .unwrap_or_else(|| "Unavailable".to_string()),
            used_fallback: guard.used_fallback,
            toggle_shelf_hotkey: guard
                .toggle_shelf
                .as_ref()
                .map(|(_, label)| label.clone()),
        }
    }
}

/// Temporarily unregisters (on `paused = true`) or restores (on `paused = false`) Slate's
/// OS global shortcuts while the Settings hotkey recorder is armed.
/// Serialized with `os_lock` so recording cancellation and live rebinding never interleave.
pub fn set_recording_paused(app: &AppHandle, paused: bool) {
    let state = app.state::<HotkeyRuntimeState>();
    let Ok(_op_guard) = state.os_lock.lock() else {
        return;
    };

    let (should_act, cap, toggle) = {
        let Ok(mut guard) = state.inner.lock() else {
            return;
        };
        if guard.paused == paused {
            (false, None, None)
        } else {
            guard.paused = paused;
            (true, guard.capture.clone(), guard.toggle_shelf.clone())
        }
    };

    if !should_act {
        return;
    }

    let gs = app.global_shortcut();
    if paused {
        if let Some((sc, _)) = cap {
            let _ = gs.unregister(sc);
        }
        if let Some((sc, _)) = toggle {
            let _ = gs.unregister(sc);
        }
    } else {
        if let Some((sc, _)) = cap {
            let _ = gs.register(sc);
        }
        if let Some((sc, _)) = toggle {
            let _ = gs.register(sc);
        }
    }
}

pub fn primary_shortcut() -> Shortcut {
    Shortcut::new(None, Code::PrintScreen)
}

pub fn fallback_shortcut() -> Shortcut {
    Shortcut::new(Some(Modifiers::ALT | Modifiers::SHIFT), Code::KeyS)
}

/// Parses a human-readable shortcut string (e.g. `"PrtScn"`, `"Alt+Shift+S"`, `"Ctrl+Shift+4"`,
/// `"F9"`) into a Tauri `Shortcut` plus its canonical display label.
/// Rejects bare typing keys and Shift-only letters so users can never lock out normal typing.
pub fn parse_shortcut_label(raw: &str) -> Result<(Shortcut, String), String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Hotkey cannot be empty".to_string());
    }

    let mut mods = Modifiers::empty();
    let mut key: Option<(Code, String, bool)> = None; // (Code, canonical label, allowed_without_cmd_mod)

    for token in trimmed.split('+').map(str::trim).filter(|t| !t.is_empty()) {
        let lower = token.to_ascii_lowercase();
        match lower.as_str() {
            "ctrl" | "control" => mods |= Modifiers::CONTROL,
            "alt" | "option" | "opt" => mods |= Modifiers::ALT,
            "shift" => mods |= Modifiers::SHIFT,
            "super" | "meta" | "win" | "windows" | "cmd" | "command" => mods |= Modifiers::SUPER,
            "cmdorctrl" | "commandorcontrol" => {
                #[cfg(target_os = "macos")]
                {
                    mods |= Modifiers::SUPER;
                }
                #[cfg(not(target_os = "macos"))]
                {
                    mods |= Modifiers::CONTROL;
                }
            }
            _ => {
                if key.is_some() {
                    return Err(format!("Shortcut \"{trimmed}\" has more than one key"));
                }
                key = Some(parse_key_token(token)?);
            }
        }
    }

    let (code, key_label, safe_bare) =
        key.ok_or_else(|| format!("Shortcut \"{trimmed}\" needs a key (e.g. PrtScn or Alt+Shift+S)"))?;

    let has_non_shift_mod = mods.intersects(Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER);
    if !safe_bare && !has_non_shift_mod {
        return Err(
            "Add Ctrl or Alt for letter/number hotkeys (or use PrtScn / F1–F12)".to_string(),
        );
    }

    let shortcut = Shortcut::new((!mods.is_empty()).then_some(mods), code);
    let canonical = format_canonical_label(mods, &key_label);
    Ok((shortcut, canonical))
}

fn parse_key_token(token: &str) -> Result<(Code, String, bool), String> {
    let lower = token.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "prtscn" | "printscreen" | "print" | "prtscr" | "sysrq" => {
            (Code::PrintScreen, PRIMARY_LABEL.to_string(), true)
        }
        "f1" => (Code::F1, "F1".to_string(), true),
        "f2" => (Code::F2, "F2".to_string(), true),
        "f3" => (Code::F3, "F3".to_string(), true),
        "f4" => (Code::F4, "F4".to_string(), true),
        "f5" => (Code::F5, "F5".to_string(), true),
        "f6" => (Code::F6, "F6".to_string(), true),
        "f7" => (Code::F7, "F7".to_string(), true),
        "f8" => (Code::F8, "F8".to_string(), true),
        "f9" => (Code::F9, "F9".to_string(), true),
        "f10" => (Code::F10, "F10".to_string(), true),
        "f11" => (Code::F11, "F11".to_string(), true),
        "f12" => (Code::F12, "F12".to_string(), true),
        "space" | "spacebar" => (Code::Space, "Space".to_string(), false),
        "insert" | "ins" => (Code::Insert, "Insert".to_string(), false),
        "home" => (Code::Home, "Home".to_string(), false),
        "end" => (Code::End, "End".to_string(), false),
        "pageup" | "pgup" => (Code::PageUp, "PageUp".to_string(), false),
        "pagedown" | "pgdn" => (Code::PageDown, "PageDown".to_string(), false),
        "up" | "arrowup" => (Code::ArrowUp, "Up".to_string(), false),
        "down" | "arrowdown" => (Code::ArrowDown, "Down".to_string(), false),
        "left" | "arrowleft" => (Code::ArrowLeft, "Left".to_string(), false),
        "right" | "arrowright" => (Code::ArrowRight, "Right".to_string(), false),
        "minus" | "-" => (Code::Minus, "-".to_string(), false),
        "equal" | "=" => (Code::Equal, "=".to_string(), false),
        "backquote" | "`" => (Code::Backquote, "`".to_string(), false),
        "bracketleft" | "[" => (Code::BracketLeft, "[".to_string(), false),
        "bracketright" | "]" => (Code::BracketRight, "]".to_string(), false),
        "semicolon" | ";" => (Code::Semicolon, ";".to_string(), false),
        "quote" | "'" => (Code::Quote, "'".to_string(), false),
        "comma" | "," => (Code::Comma, ",".to_string(), false),
        "period" | "." => (Code::Period, ".".to_string(), false),
        "slash" | "/" => (Code::Slash, "/".to_string(), false),
        "backslash" | "\\" => (Code::Backslash, "\\".to_string(), false),
        _ => {
            let trimmed = lower
                .strip_prefix("key")
                .or_else(|| lower.strip_prefix("digit"))
                .unwrap_or(&lower);
            if trimmed.len() == 1 {
                let ch = trimmed.chars().next().unwrap();
                match ch {
                    'a' => (Code::KeyA, "A".to_string(), false),
                    'b' => (Code::KeyB, "B".to_string(), false),
                    'c' => (Code::KeyC, "C".to_string(), false),
                    'd' => (Code::KeyD, "D".to_string(), false),
                    'e' => (Code::KeyE, "E".to_string(), false),
                    'f' => (Code::KeyF, "F".to_string(), false),
                    'g' => (Code::KeyG, "G".to_string(), false),
                    'h' => (Code::KeyH, "H".to_string(), false),
                    'i' => (Code::KeyI, "I".to_string(), false),
                    'j' => (Code::KeyJ, "J".to_string(), false),
                    'k' => (Code::KeyK, "K".to_string(), false),
                    'l' => (Code::KeyL, "L".to_string(), false),
                    'm' => (Code::KeyM, "M".to_string(), false),
                    'n' => (Code::KeyN, "N".to_string(), false),
                    'o' => (Code::KeyO, "O".to_string(), false),
                    'p' => (Code::KeyP, "P".to_string(), false),
                    'q' => (Code::KeyQ, "Q".to_string(), false),
                    'r' => (Code::KeyR, "R".to_string(), false),
                    's' => (Code::KeyS, "S".to_string(), false),
                    't' => (Code::KeyT, "T".to_string(), false),
                    'u' => (Code::KeyU, "U".to_string(), false),
                    'v' => (Code::KeyV, "V".to_string(), false),
                    'w' => (Code::KeyW, "W".to_string(), false),
                    'x' => (Code::KeyX, "X".to_string(), false),
                    'y' => (Code::KeyY, "Y".to_string(), false),
                    'z' => (Code::KeyZ, "Z".to_string(), false),
                    '0' => (Code::Digit0, "0".to_string(), false),
                    '1' => (Code::Digit1, "1".to_string(), false),
                    '2' => (Code::Digit2, "2".to_string(), false),
                    '3' => (Code::Digit3, "3".to_string(), false),
                    '4' => (Code::Digit4, "4".to_string(), false),
                    '5' => (Code::Digit5, "5".to_string(), false),
                    '6' => (Code::Digit6, "6".to_string(), false),
                    '7' => (Code::Digit7, "7".to_string(), false),
                    '8' => (Code::Digit8, "8".to_string(), false),
                    '9' => (Code::Digit9, "9".to_string(), false),
                    _ => return Err(format!("Unsupported shortcut key \"{token}\"")),
                }
            } else {
                return Err(format!("Unsupported shortcut key \"{token}\""));
            }
        }
    };
    Ok(mapped)
}

fn format_canonical_label(mods: Modifiers, key_label: &str) -> String {
    let mut parts: Vec<&str> = Vec::with_capacity(5);
    if mods.contains(Modifiers::CONTROL) {
        parts.push("Ctrl");
    }
    if mods.contains(Modifiers::ALT) {
        parts.push("Alt");
    }
    if mods.contains(Modifiers::SHIFT) {
        parts.push("Shift");
    }
    if mods.contains(Modifiers::SUPER) {
        parts.push("Super");
    }
    parts.push(key_label);
    parts.join("+")
}

/// Pure helper mapping the two OS registration outcomes into our runtime struct.
/// Extracted as a standalone function so we can unit-test it without touching OS hooks.
#[cfg_attr(not(test), allow(dead_code))]
fn resolve_registration(primary_ok: bool, fallback_ok: bool) -> HotkeyRegistration {
    if primary_ok {
        HotkeyRegistration {
            active_hotkey: PRIMARY_LABEL.to_string(),
            used_fallback: false,
            toggle_shelf_hotkey: None,
        }
    } else if fallback_ok {
        HotkeyRegistration {
            active_hotkey: FALLBACK_LABEL.to_string(),
            used_fallback: true,
            toggle_shelf_hotkey: None,
        }
    } else {
        HotkeyRegistration {
            active_hotkey: "Unavailable".to_string(),
            used_fallback: true,
            toggle_shelf_hotkey: None,
        }
    }
}

/// Registers initial global hotkeys on startup using persisted `AppSettings`.
/// If the desired capture hotkey is occupied (e.g. Windows Snipping Tool owns `PrtScn`),
/// gracefully falls back to `Alt+Shift+S`.
pub fn register_initial_hotkeys(app: &AppHandle, settings: &AppSettings) -> HotkeyRegistration {
    let gs = app.global_shortcut();

    let (desired_cap, desired_label) = parse_shortcut_label(&settings.capture_hotkey)
        .unwrap_or_else(|_| (primary_shortcut(), PRIMARY_LABEL.to_string()));

    let (active_cap, used_fallback) = match gs.register(desired_cap) {
        Ok(()) => {
            println!("[slate] Registered global hotkey: {desired_label}");
            (Some((desired_cap, desired_label)), false)
        }
        Err(primary_err) => {
            eprintln!("[slate] {desired_label} busy ({primary_err}); trying {FALLBACK_LABEL}");
            let fb = fallback_shortcut();
            if desired_cap != fb && gs.register(fb).is_ok() {
                println!("[slate] Registered fallback global hotkey: {FALLBACK_LABEL}");
                (Some((fb, FALLBACK_LABEL.to_string())), true)
            } else {
                eprintln!("[slate] Fallback hotkey also unavailable");
                (None, true)
            }
        }
    };

    let active_toggle = settings
        .toggle_shelf_hotkey
        .as_deref()
        .and_then(|raw| parse_shortcut_label(raw).ok())
        .and_then(|(sc, label)| {
            if active_cap.as_ref().is_some_and(|(cap_sc, _)| *cap_sc == sc) {
                return None;
            }
            match gs.register(sc) {
                Ok(()) => {
                    println!("[slate] Registered toggle shelf hotkey: {label}");
                    Some((sc, label))
                }
                Err(err) => {
                    eprintln!("[slate] Toggle shelf hotkey {label} busy ({err})");
                    None
                }
            }
        });

    let state = app.state::<HotkeyRuntimeState>();
    if let Ok(mut guard) = state.inner.lock() {
        guard.capture = active_cap;
        guard.toggle_shelf = active_toggle;
        guard.used_fallback = used_fallback;
        guard.paused = false;
    }

    state.snapshot()
}

/// Validates and atomically rebinds global hotkeys live from Settings.
/// If the OS rejects either new shortcut (e.g. already claimed by another app),
/// cleanly rolls back to the previously active working shortcuts and returns an error.
pub fn rebind_hotkeys(
    app: &AppHandle,
    capture_raw: &str,
    toggle_shelf_raw: Option<&str>,
) -> Result<(HotkeyRegistration, String, Option<String>), String> {
    let (new_cap_sc, new_cap_label) = parse_shortcut_label(capture_raw)?;
    let new_toggle = match toggle_shelf_raw.map(str::trim).filter(|s| !s.is_empty()) {
        Some(raw) => Some(parse_shortcut_label(raw)?),
        None => None,
    };

    if let Some((toggle_sc, _)) = &new_toggle {
        if *toggle_sc == new_cap_sc {
            return Err("Capture and Toggle Shelf hotkeys cannot be the same".to_string());
        }
    }

    let state = app.state::<HotkeyRuntimeState>();
    let _op_guard = state
        .os_lock
        .lock()
        .map_err(|_| "Hotkey OS lock poisoned".to_string())?;

    let (prev_cap, prev_toggle, was_paused) = {
        let guard = state
            .inner
            .lock()
            .map_err(|_| "Hotkey state lock poisoned".to_string())?;
        (guard.capture.clone(), guard.toggle_shelf.clone(), guard.paused)
    };

    let same_cap = prev_cap.as_ref().is_some_and(|(sc, _)| *sc == new_cap_sc);
    let same_toggle = match (&prev_toggle, &new_toggle) {
        (None, None) => true,
        (Some((a, _)), Some((b, _))) => a == b,
        _ => false,
    };

    let gs = app.global_shortcut();

    if same_cap && same_toggle {
        // If hooks were paused for recording, restore OS registrations before returning.
        if was_paused {
            let _ = gs.register(new_cap_sc);
            if let Some((toggle_sc, _)) = &new_toggle {
                let _ = gs.register(*toggle_sc);
            }
        }
        if let Ok(mut guard) = state.inner.lock() {
            guard.capture = Some((new_cap_sc, new_cap_label.clone()));
            guard.toggle_shelf = new_toggle.clone();
            guard.used_fallback = false;
            guard.paused = false;
        }
        let snap = state.snapshot();
        return Ok((snap, new_cap_label, new_toggle.map(|(_, l)| l)));
    }

    // Unregister previous bindings before registering the new set.
    if !was_paused {
        if let Some((sc, _)) = prev_cap {
            let _ = gs.unregister(sc);
        }
        if let Some((sc, _)) = prev_toggle {
            let _ = gs.unregister(sc);
        }
    }

    if let Err(err) = gs.register(new_cap_sc) {
        // Atomic rollback to prior bindings
        if let Some((sc, _)) = prev_cap {
            let _ = gs.register(sc);
        }
        if let Some((sc, _)) = prev_toggle {
            let _ = gs.register(sc);
        }
        if let Ok(mut guard) = state.inner.lock() {
            guard.paused = false;
        }
        return Err(format!(
            "{new_cap_label} is already in use by the OS or another app ({err})"
        ));
    }

    if let Some((toggle_sc, ref toggle_label)) = new_toggle {
        if let Err(err) = gs.register(toggle_sc) {
            // Atomic rollback
            let _ = gs.unregister(new_cap_sc);
            if let Some((sc, _)) = prev_cap {
                let _ = gs.register(sc);
            }
            if let Some((sc, _)) = prev_toggle {
                let _ = gs.register(sc);
            }
            if let Ok(mut guard) = state.inner.lock() {
                guard.paused = false;
            }
            return Err(format!(
                "{toggle_label} is already in use by the OS or another app ({err})"
            ));
        }
    }

    if let Ok(mut guard) = state.inner.lock() {
        guard.capture = Some((new_cap_sc, new_cap_label.clone()));
        guard.toggle_shelf = new_toggle.clone();
        guard.used_fallback = false;
        guard.paused = false;
    }

    println!(
        "[slate] Rebound hotkeys: capture={new_cap_label}, toggle={}",
        new_toggle
            .as_ref()
            .map(|(_, l)| l.as_str())
            .unwrap_or("None")
    );

    let snap = state.snapshot();
    Ok((snap, new_cap_label, new_toggle.map(|(_, l)| l)))
}

enum HotkeyAction {
    CaptureCrop(String),
    ToggleShelf,
}

/// Shared handler passed to `tauri_plugin_global_shortcut::Builder::with_handler`.
/// Launches Lightshot-style Crop capture or toggles the shelf without blocking the OS keyboard hook.
pub fn handle_shortcut_event(app: &AppHandle, shortcut: &Shortcut, state: ShortcutState) {
    if state != ShortcutState::Pressed {
        return;
    }

    let action = {
        let rt = app.state::<HotkeyRuntimeState>();
        let Ok(guard) = rt.inner.lock() else {
            return;
        };
        if guard.paused {
            return;
        }
        if let Some((cap_sc, cap_label)) = &guard.capture {
            if cap_sc == shortcut {
                Some(HotkeyAction::CaptureCrop(cap_label.clone()))
            } else if let Some((toggle_sc, _)) = &guard.toggle_shelf {
                if toggle_sc == shortcut {
                    Some(HotkeyAction::ToggleShelf)
                } else {
                    None
                }
            } else {
                None
            }
        } else if let Some((toggle_sc, _)) = &guard.toggle_shelf {
            if toggle_sc == shortcut {
                Some(HotkeyAction::ToggleShelf)
            } else {
                None
            }
        } else {
            None
        }
    };

    let Some(action) = action else {
        return;
    };

    match action {
        HotkeyAction::CaptureCrop(label) => {
            let triggered_at_ms = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0);

            let _ = app.emit(
                "hotkey-triggered",
                HotkeyEventPayload {
                    shortcut: label,
                    triggered_at_ms,
                },
            );

            let app_clone = app.clone();
            tauri::async_runtime::spawn(async move {
                if let Err(err) = crate::trigger_crop_from_hotkey(app_clone).await {
                    eprintln!("[slate] Hotkey crop capture skipped/failed: {err}");
                }
            });
        }
        HotkeyAction::ToggleShelf => {
            crate::window::toggle_shelf_from_tray(app);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_primary_shortcut_when_available() {
        let reg = resolve_registration(true, true);
        assert_eq!(reg.active_hotkey, PRIMARY_LABEL);
        assert!(!reg.used_fallback);
    }

    #[test]
    fn falls_back_when_print_screen_is_occupied() {
        let reg = resolve_registration(false, true);
        assert_eq!(reg.active_hotkey, FALLBACK_LABEL);
        assert!(reg.used_fallback);
    }

    #[test]
    fn reports_unavailable_if_both_fail() {
        let reg = resolve_registration(false, false);
        assert_eq!(reg.active_hotkey, "Unavailable");
        assert!(reg.used_fallback);
    }

    #[test]
    fn parses_canonicalizes_and_guards_unsafe_hotkeys() {
        let (sc_prt, lbl_prt) = parse_shortcut_label("printscreen").expect("prtscn");
        assert_eq!(sc_prt, primary_shortcut());
        assert_eq!(lbl_prt, "PrtScn");

        let (sc_fb, lbl_fb) = parse_shortcut_label("shift + alt + KeyS").expect("alt+shift+s");
        assert_eq!(sc_fb, fallback_shortcut());
        assert_eq!(lbl_fb, "Alt+Shift+S");

        let (_, lbl_num) = parse_shortcut_label("ctrl+shift+Digit4").expect("ctrl+shift+4");
        assert_eq!(lbl_num, "Ctrl+Shift+4");

        let (_, lbl_fn) = parse_shortcut_label("f9").expect("bare f9");
        assert_eq!(lbl_fn, "F9");

        // Bare typing keys and Shift-only letters must be rejected so users never break typing
        assert!(parse_shortcut_label("S").is_err());
        assert!(parse_shortcut_label("Shift+S").is_err());
        assert!(parse_shortcut_label("Space").is_err());
        assert!(parse_shortcut_label("Ctrl+Shift").is_err());
        assert!(parse_shortcut_label("").is_err());
    }
}
