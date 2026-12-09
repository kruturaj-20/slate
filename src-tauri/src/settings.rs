use std::sync::RwLock;

use serde::{Deserialize, Serialize};

use crate::hotkey::PRIMARY_LABEL;

pub const DEFAULT_GLASS_OPACITY: u8 = 84;
pub const MIN_GLASS_OPACITY: u8 = 60;
pub const MAX_GLASS_OPACITY: u8 = 96;

const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;

/// Edge of the primary display where Slate's curved smoked-black canopy docks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DockEdge {
    #[default]
    Top,
    Bottom,
}

impl DockEdge {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Top => "top",
            Self::Bottom => "bottom",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "bottom" => Self::Bottom,
            _ => Self::Top,
        }
    }
}

/// Auto-cleanup retention window for screenshots left in `Temp`.
/// Permanent custom folders (`expires_at_ms = NULL`) are never affected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TempExpiry {
    #[serde(rename = "24h")]
    Hours24,
    #[default]
    #[serde(rename = "7d")]
    Days7,
    #[serde(rename = "30d")]
    Days30,
    #[serde(rename = "never")]
    Never,
}

impl TempExpiry {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Hours24 => "24h",
            Self::Days7 => "7d",
            Self::Days30 => "30d",
            Self::Never => "never",
        }
    }

    pub fn from_db_str(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "24h" => Self::Hours24,
            "30d" => Self::Days30,
            "never" => Self::Never,
            _ => Self::Days7,
        }
    }

    /// Returns the retention duration in milliseconds, or `None` when auto-cleanup is disabled.
    pub fn ttl_ms(self) -> Option<u64> {
        match self {
            Self::Hours24 => Some(DAY_MS),
            Self::Days7 => Some(7 * DAY_MS),
            Self::Days30 => Some(30 * DAY_MS),
            Self::Never => None,
        }
    }
}

/// Minimal, strictly local preferences persisted in `library.db` (`settings` table).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppSettings {
    pub capture_hotkey: String,
    pub toggle_shelf_hotkey: Option<String>,
    pub dock_edge: DockEdge,
    pub temp_expiry: TempExpiry,
    pub start_at_login: bool,
    pub glass_opacity: u8,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            capture_hotkey: PRIMARY_LABEL.to_string(),
            toggle_shelf_hotkey: None,
            dock_edge: DockEdge::Top,
            temp_expiry: TempExpiry::Days7,
            start_at_login: false,
            glass_opacity: DEFAULT_GLASS_OPACITY,
        }
    }
}

impl AppSettings {
    /// Normalizes loaded or user-submitted values into safe bounds so invalid inputs
    /// can never produce an invisible glass shelf or malformed shortcut string.
    pub fn sanitized(mut self) -> Self {
        let cap = self.capture_hotkey.trim();
        self.capture_hotkey = if cap.is_empty() {
            PRIMARY_LABEL.to_string()
        } else {
            cap.to_string()
        };

        self.toggle_shelf_hotkey = self
            .toggle_shelf_hotkey
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        self.glass_opacity = self
            .glass_opacity
            .clamp(MIN_GLASS_OPACITY, MAX_GLASS_OPACITY);
        self
    }
}

/// Thread-safe managed state for live Settings reads across Tauri commands and window events.
/// Uses `RwLock` because settings are read frequently (docking, tray, hotkey checks) and written rarely.
pub struct SettingsState {
    inner: RwLock<AppSettings>,
}

impl SettingsState {
    pub fn new(initial: AppSettings) -> Self {
        Self {
            inner: RwLock::new(initial.sanitized()),
        }
    }

    pub fn snapshot(&self) -> AppSettings {
        self.inner
            .read()
            .map(|guard| guard.clone())
            .unwrap_or_default()
    }

    pub fn replace(&self, next: AppSettings) -> AppSettings {
        let clean = next.sanitized();
        if let Ok(mut guard) = self.inner.write() {
            *guard = clean.clone();
        }
        clean
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitizes_bounds_and_defaults_cleanly() {
        let raw = AppSettings {
            capture_hotkey: "   ".to_string(),
            toggle_shelf_hotkey: Some("  ".to_string()),
            dock_edge: DockEdge::Bottom,
            temp_expiry: TempExpiry::Never,
            start_at_login: true,
            glass_opacity: 10,
        };
        let clean = raw.sanitized();
        assert_eq!(clean.capture_hotkey, PRIMARY_LABEL);
        assert_eq!(clean.toggle_shelf_hotkey, None);
        assert_eq!(clean.glass_opacity, MIN_GLASS_OPACITY);

        let too_high = AppSettings {
            glass_opacity: 150,
            ..AppSettings::default()
        }
        .sanitized();
        assert_eq!(too_high.glass_opacity, MAX_GLASS_OPACITY);
    }

    #[test]
    fn maps_temp_expiry_to_exact_durations_or_none() {
        assert_eq!(TempExpiry::Hours24.ttl_ms(), Some(24 * 60 * 60 * 1000));
        assert_eq!(TempExpiry::Days7.ttl_ms(), Some(7 * 24 * 60 * 60 * 1000));
        assert_eq!(TempExpiry::Days30.ttl_ms(), Some(30 * 24 * 60 * 60 * 1000));
        assert_eq!(TempExpiry::Never.ttl_ms(), None);
        assert_eq!(TempExpiry::from_db_str("24h"), TempExpiry::Hours24);
        assert_eq!(TempExpiry::from_db_str("7d"), TempExpiry::Days7);
        assert_eq!(TempExpiry::from_db_str("30d"), TempExpiry::Days30);
        assert_eq!(TempExpiry::from_db_str("never"), TempExpiry::Never);
        assert_eq!(TempExpiry::from_db_str("invalid"), TempExpiry::Days7);
    }

    #[test]
    fn serializes_camel_case_and_enum_literals_for_frontend() {
        let settings = AppSettings {
            capture_hotkey: "Alt+Shift+S".to_string(),
            toggle_shelf_hotkey: Some("Ctrl+Shift+Space".to_string()),
            dock_edge: DockEdge::Bottom,
            temp_expiry: TempExpiry::Hours24,
            start_at_login: true,
            glass_opacity: 80,
        };
        let json = serde_json::to_string(&settings).expect("serialize settings");
        assert!(json.contains(r#""captureHotkey":"Alt+Shift+S""#));
        assert!(json.contains(r#""toggleShelfHotkey":"Ctrl+Shift+Space""#));
        assert!(json.contains(r#""dockEdge":"bottom""#));
        assert!(json.contains(r#""tempExpiry":"24h""#));
        assert!(json.contains(r#""startAtLogin":true"#));
        assert!(json.contains(r#""glassOpacity":80"#));

        let roundtrip: AppSettings = serde_json::from_str(&json).expect("deserialize settings");
        assert_eq!(roundtrip, settings);
    }
}
