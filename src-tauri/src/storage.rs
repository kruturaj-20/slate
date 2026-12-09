use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use image::imageops::FilterType;
use image::RgbaImage;
use serde::Deserialize;

use crate::capture::CaptureMode;
use crate::db::{
    BulkMoveResult, CaptureItem, CaptureQuery, FolderSummary, LegacyTempCaptureItem, LibraryDb,
    TEMP_FOLDER_NAME,
};
use crate::settings::{AppSettings, TempExpiry};

/// Default Temp auto-cleanup retention window: 7 days (configurable via Settings).
#[allow(dead_code)]
pub const DEFAULT_TEMP_TTL_MS: u64 = 7 * 24 * 60 * 60 * 1000;

/// Grace floor (5 minutes) when shortening Temp auto-clean retention so an accidental click
/// never irreversibly deletes older Temp screenshots before the user can switch back.
const EXPIRY_CHANGE_GRACE_MS: u64 = 5 * 60 * 1000;

/// Maximum width in pixels for shelf thumbnails (keeps the shelf & Folders grid instant).
const THUMB_MAX_WIDTH: u32 = 280;

static CAPTURE_SEQ: AtomicU64 = AtomicU64::new(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssetKind {
    Thumb,
    Image,
    Original,
    PreBeautify,
}

#[derive(Debug, Default, Deserialize)]
struct LegacyTempIndexFile {
    items: Vec<LegacyTempCaptureItem>,
}

/// Manages Slate's private local PNG storage (`captures/{temp,originals,pre_beautify,thumbs}`)
/// paired with local SQLite (`library.db`) inside `app_local_data_dir`.
/// Never writes PNG files to the user's Desktop.
pub struct LibraryStore {
    root_dir: PathBuf,
    temp_dir: PathBuf,
    originals_dir: PathBuf,
    pre_beautify_dir: PathBuf,
    thumbs_dir: PathBuf,
    share_cache_dir: PathBuf,
    db: LibraryDb,
    temp_expiry: RwLock<TempExpiry>,
}

impl LibraryStore {
    pub fn init(root_dir: PathBuf) -> Result<Self, String> {
        let temp_dir = root_dir.join("captures").join("temp");
        let originals_dir = root_dir.join("captures").join("originals");
        let pre_beautify_dir = root_dir.join("captures").join("pre_beautify");
        let thumbs_dir = root_dir.join("captures").join("thumbs");
        let share_cache_dir = root_dir.join("cache").join("share");
        let db_path = root_dir.join("library.db");

        fs::create_dir_all(&temp_dir)
            .map_err(|e| format!("Failed to create Temp capture folder: {e}"))?;
        fs::create_dir_all(&originals_dir)
            .map_err(|e| format!("Failed to create originals folder: {e}"))?;
        fs::create_dir_all(&pre_beautify_dir)
            .map_err(|e| format!("Failed to create pre-beautify folder: {e}"))?;
        fs::create_dir_all(&thumbs_dir)
            .map_err(|e| format!("Failed to create thumbnail folder: {e}"))?;
        fs::create_dir_all(&share_cache_dir)
            .map_err(|e| format!("Failed to create share cache folder: {e}"))?;

        let db = LibraryDb::open(&db_path)?;

        // Idempotently migrate any existing Phase 1 `temp_index.json` records into SQLite.
        let legacy_index = root_dir.join("temp_index.json");
        if legacy_index.exists() {
            if let Ok(raw) = fs::read_to_string(&legacy_index) {
                if let Ok(doc) = serde_json::from_str::<LegacyTempIndexFile>(&raw) {
                    let valid_items: Vec<LegacyTempCaptureItem> = doc
                        .items
                        .into_iter()
                        .filter(|item| temp_dir.join(&item.file_name).exists())
                        .collect();
                    let _ = db.migrate_legacy_items(&valid_items);
                }
            }
            let migrated_marker = root_dir.join("temp_index.json.migrated");
            if migrated_marker.exists() {
                let _ = fs::remove_file(&migrated_marker);
            }
            let _ = fs::rename(&legacy_index, &migrated_marker);
        }

        let initial_expiry = db
            .load_settings()
            .map(|s| s.temp_expiry)
            .unwrap_or(TempExpiry::Days7);

        let store = Self {
            root_dir,
            temp_dir,
            originals_dir,
            pre_beautify_dir,
            thumbs_dir,
            share_cache_dir,
            db,
            temp_expiry: RwLock::new(initial_expiry),
        };

        // Clean up any expired Temp screenshots on startup (never touches permanent folders).
        let _ = store.purge_expired_at(now_epoch_ms());
        Ok(store)
    }

    pub fn load_settings(&self) -> Result<AppSettings, String> {
        self.db.load_settings()
    }

    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
        self.db.save_settings(settings)
    }

    /// Updates the live Temp retention policy (`24h` / `7d` / `30d` / `Never`) in memory
    /// and recalculates existing `Temp` row expiration timestamps in SQLite.
    pub fn set_temp_expiry(&self, expiry: TempExpiry) -> Result<usize, String> {
        if let Ok(mut guard) = self.temp_expiry.write() {
            *guard = expiry;
        }
        self.db.recalculate_temp_expiry(
            expiry.ttl_ms(),
            now_epoch_ms(),
            EXPIRY_CHANGE_GRACE_MS,
        )
    }

    pub fn current_temp_ttl_ms(&self) -> Option<u64> {
        self.temp_expiry
            .read()
            .map(|guard| guard.ttl_ms())
            .unwrap_or(Some(DEFAULT_TEMP_TTL_MS))
    }

    /// Saves a freshly captured screenshot into Temp space.
    /// - If `rendered_override` is `None`: saves untouched `original` directly to `captures/temp/{id}.png`.
    /// - If `rendered_override` is `Some`: preserves untouched `original` in `captures/originals/{id}.png`
    ///   and saves the annotated/blurred image to `captures/temp/{id}.png` so markup shows everywhere.
    pub fn save_capture(
        &self,
        original: &RgbaImage,
        rendered_override: Option<&RgbaImage>,
        has_blur: bool,
        annotations_json: Option<String>,
        mode: CaptureMode,
    ) -> Result<CaptureItem, String> {
        self.save_capture_at(
            original,
            rendered_override,
            has_blur,
            annotations_json,
            mode,
            now_epoch_ms(),
            self.current_temp_ttl_ms(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn save_capture_at(
        &self,
        original: &RgbaImage,
        rendered_override: Option<&RgbaImage>,
        has_blur: bool,
        annotations_json: Option<String>,
        mode: CaptureMode,
        created_at_ms: u64,
        ttl_ms: Option<u64>,
    ) -> Result<CaptureItem, String> {
        let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
        let id = format!("slate_{created_at_ms}_{seq}");
        let file_name = format!("{id}.png");

        let display_path = self.temp_dir.join(&file_name);
        let original_backup_path = self.originals_dir.join(&file_name);
        let thumb_file_path = self.thumbs_dir.join(&file_name);

        let (active_image, has_original) = match rendered_override {
            Some(rendered) => {
                original
                    .save_with_format(&original_backup_path, image::ImageFormat::Png)
                    .map_err(|e| format!("Failed saving untouched original PNG: {e}"))?;
                (rendered, true)
            }
            None => (original, false),
        };

        active_image
            .save_with_format(&display_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed saving PNG to local storage: {e}"))?;

        let thumb = build_thumbnail(active_image);
        thumb
            .save_with_format(&thumb_file_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed saving thumbnail PNG: {e}"))?;

        let item = CaptureItem {
            id: id.clone(),
            file_name,
            thumb_path: format!("thumb/{id}.png"),
            image_path: format!("image/{id}.png"),
            has_original,
            folder: TEMP_FOLDER_NAME.to_string(),
            note: String::new(),
            tag: String::new(),
            width: active_image.width(),
            height: active_image.height(),
            mode,
            has_blur,
            beautify_preset: String::new(),
            annotations_json,
            ocr_text: String::new(),
            created_at_ms,
            expires_at_ms: ttl_ms.map(|ttl| created_at_ms.saturating_add(ttl)),
            updated_at_ms: created_at_ms,
            pixel_revision: 0,
        };

        self.db.insert_capture(&item)?;
        Ok(item)
    }

    /// Applies a non-destructive rendered image update (e.g. Note Card manual Blur or Auto-Blur):
    /// backs up the untouched original PNG if not yet backed up, overwrites the active PNG +
    /// thumbnail, and bumps `updated_at_ms` in SQLite.
    pub fn apply_rendered_png(
        &self,
        id: &str,
        rendered: &RgbaImage,
        has_blur: bool,
        annotations_json: Option<String>,
    ) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let existing = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found".to_string())?;

        let display_path = self.temp_dir.join(&existing.file_name);
        let original_backup_path = self.originals_dir.join(&existing.file_name);
        let pre_beautify_path = self.pre_beautify_dir.join(&existing.file_name);
        let thumb_path = self.thumbs_dir.join(&existing.file_name);

        // Preserve untouched original on first visual edit.
        if !original_backup_path.exists() && display_path.exists() {
            fs::copy(&display_path, &original_backup_path)
                .map_err(|e| format!("Failed backing up untouched original PNG: {e}"))?;
        }

        // Maintain the strict invariant: `beautify_preset != ""` iff `pre_beautify/` exists.
        // Clearing stale `pre_beautify/` AND clearing `beautify_preset` prevents double-stacked
        // Beautify frames or a broken `Raw` toggle after applying Blur / Auto-Blur.
        if pre_beautify_path.exists() {
            let _ = fs::remove_file(&pre_beautify_path);
        }

        rendered
            .save_with_format(&display_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed writing blurred PNG: {e}"))?;

        let thumb = build_thumbnail(rendered);
        thumb
            .save_with_format(&thumb_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed updating thumbnail PNG: {e}"))?;

        self.db.update_capture_visual_state(
            id,
            original_backup_path.exists(),
            has_blur,
            "",
            rendered.width(),
            rendered.height(),
            annotations_json,
            now_epoch_ms(),
            true,
        )
    }

    /// Applies an optional non-destructive Beautify backdrop frame:
    /// - Backs up untouched raw screenshot in `originals/` on first visual edit.
    /// - Preserves the un-beautified (possibly blurred!) image in `pre_beautify/` so switching
    ///   Beautify presets NEVER stacks padding AND NEVER un-blurs redacted secrets.
    pub fn apply_beautify_png(
        &self,
        id: &str,
        rendered: &RgbaImage,
        preset: &str,
    ) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let existing = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found".to_string())?;

        let display_path = self.temp_dir.join(&existing.file_name);
        let original_backup_path = self.originals_dir.join(&existing.file_name);
        let pre_beautify_path = self.pre_beautify_dir.join(&existing.file_name);
        let thumb_path = self.thumbs_dir.join(&existing.file_name);

        if !original_backup_path.exists() && display_path.exists() {
            fs::copy(&display_path, &original_backup_path)
                .map_err(|e| format!("Failed backing up untouched original PNG: {e}"))?;
        }
        if !pre_beautify_path.exists() && display_path.exists() {
            fs::copy(&display_path, &pre_beautify_path)
                .map_err(|e| format!("Failed backing up pre-beautify PNG: {e}"))?;
        }

        rendered
            .save_with_format(&display_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed writing beautified PNG: {e}"))?;

        let thumb = build_thumbnail(rendered);
        thumb
            .save_with_format(&thumb_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed updating beautified thumbnail PNG: {e}"))?;

        self.db.update_capture_visual_state(
            id,
            original_backup_path.exists(),
            existing.has_blur,
            preset.trim(),
            rendered.width(),
            rendered.height(),
            existing.annotations_json,
            now_epoch_ms(),
            false,
        )
    }

    /// Removes the Beautify backdrop frame while preserving any manual/auto-blur redactions.
    pub fn remove_beautify(&self, id: &str) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let existing = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found".to_string())?;

        let display_path = self.temp_dir.join(&existing.file_name);
        let original_backup_path = self.originals_dir.join(&existing.file_name);
        let pre_beautify_path = self.pre_beautify_dir.join(&existing.file_name);
        let thumb_path = self.thumbs_dir.join(&existing.file_name);

        // If Beautify is already off and no pre-beautify backup exists, return untouched
        // so clicking "Raw" never overwrites annotated-but-unblurred captures with `originals/`.
        if existing.beautify_preset.trim().is_empty() && !pre_beautify_path.exists() {
            return Ok(existing);
        }

        if pre_beautify_path.exists() {
            fs::copy(&pre_beautify_path, &display_path)
                .map_err(|e| format!("Failed restoring pre-beautify PNG: {e}"))?;
            let _ = fs::remove_file(&pre_beautify_path);
        } else if !existing.has_blur && original_backup_path.exists() {
            fs::copy(&original_backup_path, &display_path)
                .map_err(|e| format!("Failed restoring original PNG: {e}"))?;
        } else {
            return Ok(existing);
        }

        let restored_img = image::open(&display_path)
            .map_err(|e| format!("Failed reading restored PNG: {e}"))?
            .to_rgba8();
        let thumb = build_thumbnail(&restored_img);
        thumb
            .save_with_format(&thumb_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed refreshing restored thumbnail: {e}"))?;

        self.db.update_capture_visual_state(
            id,
            original_backup_path.exists(),
            existing.has_blur,
            "",
            restored_img.width(),
            restored_img.height(),
            existing.annotations_json,
            now_epoch_ms(),
            false,
        )
    }

    /// Restores the untouched original PNG for a blurred/annotated/beautified capture.
    pub fn restore_original_image(&self, id: &str) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let existing = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found".to_string())?;

        let display_path = self.temp_dir.join(&existing.file_name);
        let original_backup_path = self.originals_dir.join(&existing.file_name);
        let pre_beautify_path = self.pre_beautify_dir.join(&existing.file_name);
        let thumb_path = self.thumbs_dir.join(&existing.file_name);

        if !original_backup_path.exists() {
            return Ok(existing);
        }

        fs::copy(&original_backup_path, &display_path)
            .map_err(|e| format!("Failed restoring original PNG: {e}"))?;
        let _ = fs::remove_file(&pre_beautify_path);

        let orig_img = image::open(&display_path)
            .map_err(|e| format!("Failed reading restored PNG: {e}"))?
            .to_rgba8();
        let thumb = build_thumbnail(&orig_img);
        thumb
            .save_with_format(&thumb_path, image::ImageFormat::Png)
            .map_err(|e| format!("Failed refreshing restored thumbnail: {e}"))?;

        self.db.update_capture_visual_state(
            id,
            true,
            false,
            "",
            orig_img.width(),
            orig_img.height(),
            None,
            now_epoch_ms(),
            true,
        )
    }

    /// Returns up to `limit` newest non-expired Temp captures after pruning expired ones.
    #[allow(dead_code)]
    pub fn list_temp_recent(&self, limit: usize) -> Result<Vec<CaptureItem>, String> {
        self.purge_expired_at(now_epoch_ms())?;
        self.db.list_temp_recent(limit)
    }

    /// Returns all non-expired Temp captures newest-first after pruning expired ones.
    pub fn list_temp_all(&self) -> Result<Vec<CaptureItem>, String> {
        self.purge_expired_at(now_epoch_ms())?;
        self.db.list_temp_all()
    }

    pub fn query_captures(&self, query: &CaptureQuery) -> Result<Vec<CaptureItem>, String> {
        self.purge_expired_at(now_epoch_ms())?;
        self.db.query_captures(query)
    }

    pub fn list_folders(&self) -> Result<Vec<FolderSummary>, String> {
        self.db.list_folders()
    }

    pub fn create_folder(&self, name: &str) -> Result<String, String> {
        self.db.create_folder(name, now_epoch_ms())
    }

    pub fn list_tags(&self) -> Result<Vec<String>, String> {
        self.db.list_distinct_tags()
    }

    pub fn update_capture_meta(
        &self,
        id: &str,
        note: &str,
        tag: &str,
        folder: &str,
    ) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }
        self.db.update_capture_meta(
            id,
            note,
            tag,
            folder,
            now_epoch_ms(),
            self.current_temp_ttl_ms(),
        )
    }

    /// Validates all IDs and atomically moves them into a permanent custom folder,
    /// clearing `expires_at_ms` so Temp auto-clean will never delete them.
    pub fn bulk_move_captures(
        &self,
        ids: &[String],
        folder: &str,
    ) -> Result<BulkMoveResult, String> {
        for id in ids {
            if !is_safe_id(id) {
                return Err("Invalid capture ID".to_string());
            }
        }
        self.db.bulk_move_captures(ids, folder, now_epoch_ms())
    }

    pub fn get_capture(&self, id: &str) -> Result<Option<CaptureItem>, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }
        self.db.get_capture(id)
    }

    pub fn list_captures_in_folder(&self, folder: &str) -> Result<Vec<CaptureItem>, String> {
        self.purge_expired_at(now_epoch_ms())?;
        self.db.list_captures_in_folder(folder)
    }

    #[allow(dead_code)]
    pub fn save_ocr_text(&self, id: &str, ocr_text: &str) -> Result<CaptureItem, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }
        self.db.update_capture_ocr_text(id, ocr_text)
    }

    pub fn save_ocr_text_if_version(
        &self,
        id: &str,
        ocr_text: &str,
        expected_pixel_revision: u64,
    ) -> Result<bool, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }
        self.db
            .update_capture_ocr_text_if_version(id, ocr_text, expected_pixel_revision)
    }

    /// Removes expired Temp items from SQLite and cleans up their PNG files on disk.
    pub fn purge_expired_at(&self, now_ms: u64) -> Result<usize, String> {
        let removed = self.db.delete_expired_temp(now_ms)?;
        for rec in &removed {
            let _ = fs::remove_file(self.temp_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.thumbs_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.originals_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.pre_beautify_dir.join(&rec.file_name));
        }
        Ok(removed.len())
    }

    /// Reads PNG bytes for Slate's custom `slate://` protocol with strict ID sanitization.
    pub fn read_asset_bytes(&self, kind: AssetKind, id: &str) -> Option<Vec<u8>> {
        if !is_safe_id(id) {
            return None;
        }

        let file_name = format!("{id}.png");
        match kind {
            AssetKind::Thumb => fs::read(self.thumbs_dir.join(&file_name)).ok(),
            AssetKind::Image => fs::read(self.temp_dir.join(&file_name)).ok(),
            AssetKind::Original => {
                let backup = self.originals_dir.join(&file_name);
                if backup.exists() {
                    fs::read(backup).ok()
                } else {
                    fs::read(self.temp_dir.join(&file_name)).ok()
                }
            }
            AssetKind::PreBeautify => {
                let pre = self.pre_beautify_dir.join(&file_name);
                if pre.exists() {
                    fs::read(pre).ok()
                } else {
                    fs::read(self.temp_dir.join(&file_name)).ok()
                }
            }
        }
    }

    /// Returns the validated local filesystem path to a capture's active PNG file.
    pub fn active_png_path(&self, id: &str) -> Result<PathBuf, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }
        let item = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found in local storage".to_string())?;
        let path = normalize_local_path(self.temp_dir.join(&item.file_name));
        if !path.exists() {
            return Err("Capture file missing on disk".to_string());
        }
        Ok(path)
    }

    /// Writes a temporary rendered PNG (e.g. combined Share Card) inside Slate's private
    /// `cache/share/` folder for native OS Share Sheet delivery (never touches Desktop).
    /// Keeps up to 5 recent files (< 5 minutes old) so an active OS Share handoff never loses
    /// its source file if the user triggers another share quickly.
    pub fn write_temp_share_png(&self, file_stem: &str, png_bytes: &[u8]) -> Result<PathBuf, String> {
        if let Ok(entries) = fs::read_dir(&self.share_cache_dir) {
            let now = SystemTime::now();
            let mut files: Vec<(SystemTime, PathBuf)> = entries
                .flatten()
                .filter_map(|e| {
                    let path = e.path();
                    if !path.is_file() {
                        return None;
                    }
                    let modified = e
                        .metadata()
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .unwrap_or(UNIX_EPOCH);
                    Some((modified, path))
                })
                .collect();
            files.sort_by(|a, b| b.0.cmp(&a.0));
            for (idx, (modified, path)) in files.into_iter().enumerate() {
                let expired = now
                    .duration_since(modified)
                    .map(|age| age.as_secs() > 300)
                    .unwrap_or(true);
                if idx >= 4 || expired {
                    let _ = fs::remove_file(path);
                }
            }
        }

        let seq = CAPTURE_SEQ.fetch_add(1, Ordering::Relaxed);
        let safe_stem = crate::export::sanitize_file_segment(file_stem, "Slate-Share", 36);
        let target = normalize_local_path(
            self.share_cache_dir
                .join(format!("{safe_stem}_{}_{seq}.png", now_epoch_ms())),
        );
        fs::write(&target, png_bytes)
            .map_err(|e| format!("Failed preparing temporary share image: {e}"))?;
        Ok(target)
    }

    /// Loads the active capture PNG into an `RgbaImage` (e.g. for clipboard copy).
    pub fn load_rgba_image(&self, id: &str) -> Result<(CaptureItem, RgbaImage), String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let item = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found in local storage".to_string())?;

        let path = self.temp_dir.join(&item.file_name);
        let dyn_img = image::open(&path)
            .map_err(|e| format!("Failed to read saved screenshot from disk: {e}"))?;

        Ok((item, dyn_img.to_rgba8()))
    }

    /// Loads the unframed (`pre_beautify/` if present, otherwise active `temp/`) PNG into an
    /// `RgbaImage` so offline OCR and Auto-Blur always inspect full-resolution unpadded pixels.
    pub fn load_unframed_rgba_image(&self, id: &str) -> Result<(CaptureItem, RgbaImage), String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let item = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found in local storage".to_string())?;

        let pre_path = self.pre_beautify_dir.join(&item.file_name);
        let path = if pre_path.exists() {
            pre_path
        } else {
            self.temp_dir.join(&item.file_name)
        };
        let dyn_img = image::open(&path)
            .map_err(|e| format!("Failed to read unframed screenshot from disk: {e}"))?;

        Ok((item, dyn_img.to_rgba8()))
    }

    /// Validates a capture ID and returns clean OS-native paths `(full_png_path, thumb_png_path)`
    /// suitable for Win32 OLE `DoDragDrop` / macOS `NSDraggingSession` / Linux GTK drag.
    pub fn resolve_drag_paths(&self, id: &str) -> Result<(PathBuf, PathBuf), String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let item = self
            .db
            .get_capture(id)?
            .ok_or_else(|| "Capture not found for drag".to_string())?;

        let png_path = normalize_local_path(self.temp_dir.join(&item.file_name));
        if !png_path.exists() {
            return Err("Capture file missing on disk".to_string());
        }

        let thumb_candidate = normalize_local_path(self.thumbs_dir.join(&item.file_name));
        let icon_path = if thumb_candidate.exists() {
            thumb_candidate
        } else {
            png_path.clone()
        };

        Ok((png_path, icon_path))
    }

    /// Deletes a single capture from SQLite and removes its PNG, original backup, and thumbnail.
    pub fn delete_capture(&self, id: &str) -> Result<bool, String> {
        if !is_safe_id(id) {
            return Err("Invalid capture ID".to_string());
        }

        let Some(removed) = self.db.delete_capture(id)? else {
            return Ok(false);
        };

        let _ = fs::remove_file(self.temp_dir.join(&removed.file_name));
        let _ = fs::remove_file(self.thumbs_dir.join(&removed.file_name));
        let _ = fs::remove_file(self.originals_dir.join(&removed.file_name));
        let _ = fs::remove_file(self.pre_beautify_dir.join(&removed.file_name));
        Ok(true)
    }

    /// Validates all IDs, atomically deletes matching rows in SQLite, removes all associated
    /// local PNG assets, and returns the deleted capture IDs so open Pin windows can close.
    pub fn bulk_delete_captures(&self, ids: &[String]) -> Result<Vec<String>, String> {
        for id in ids {
            if !is_safe_id(id) {
                return Err("Invalid capture ID".to_string());
            }
        }

        let removed = self.db.bulk_delete_captures(ids)?;
        let mut deleted_ids = Vec::with_capacity(removed.len());
        for (id, rec) in removed {
            let _ = fs::remove_file(self.temp_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.thumbs_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.originals_dir.join(&rec.file_name));
            let _ = fs::remove_file(self.pre_beautify_dir.join(&rec.file_name));
            deleted_ids.push(id);
        }
        Ok(deleted_ids)
    }

    pub fn root_dir(&self) -> &Path {
        &self.root_dir
    }
}

/// Validates that an asset/capture ID contains only safe ASCII identifier characters
/// (strictly prevents path traversal like `../` or drive-letter injection).
pub fn is_safe_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Strips Windows `\\?\` extended-length verbatim path prefixes if present so Win32 Shell
/// drag-and-drop targets (Explorer, Slack, WhatsApp, browsers) accept the file path cleanly.
pub fn normalize_local_path(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let raw = path.to_string_lossy();
        if let Some(stripped) = raw.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

fn build_thumbnail(image: &RgbaImage) -> RgbaImage {
    let (w, h) = image.dimensions();
    if w <= THUMB_MAX_WIDTH {
        return image.clone();
    }
    let scale = THUMB_MAX_WIDTH as f32 / w as f32;
    let target_h = ((h as f32 * scale).round() as u32).max(1);
    image::imageops::resize(image, THUMB_MAX_WIDTH, target_h, FilterType::Triangle)
}

pub fn now_epoch_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "slate_store_test_{tag}_{}_{}",
            std::process::id(),
            now_epoch_ms()
        ));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn solid_image(width: u32, height: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba(color))
    }

    #[test]
    fn safe_id_blocks_path_traversal() {
        assert!(is_safe_id("slate_1730000000_1"));
        assert!(is_safe_id("abc-123_XYZ"));
        assert!(!is_safe_id(""));
        assert!(!is_safe_id("../secret"));
        assert!(!is_safe_id("dir/file"));
        assert!(!is_safe_id(r"dir\file"));
        assert!(!is_safe_id("slate.png"));
    }

    #[test]
    fn saves_persists_and_reloads_via_sqlite() {
        let dir = unique_test_dir("persist");
        let store = LibraryStore::init(dir.clone()).expect("init store");

        let img = solid_image(640, 360, [24, 28, 36, 255]);
        let saved = store
            .save_capture(&img, None, false, None, CaptureMode::Crop)
            .expect("save temp capture");

        assert_eq!(saved.width, 640);
        assert_eq!(saved.height, 360);
        assert_eq!(saved.folder, TEMP_FOLDER_NAME);
        assert!(store.read_asset_bytes(AssetKind::Image, &saved.id).is_some());
        assert!(store.read_asset_bytes(AssetKind::Thumb, &saved.id).is_some());

        let reloaded = LibraryStore::init(dir.clone()).expect("reload store");
        let list = reloaded.list_temp_recent(6).expect("list");
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, saved.id);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn blur_preserves_untouched_original_and_unblur_restores_it() {
        let dir = unique_test_dir("blur_restore");
        let store = LibraryStore::init(dir.clone()).expect("init store");

        let original = solid_image(200, 120, [10, 20, 30, 255]);
        let blurred = solid_image(200, 120, [99, 99, 99, 255]);

        let saved = store
            .save_capture(&original, None, false, None, CaptureMode::Crop)
            .expect("save raw");

        let after_blur = store
            .apply_rendered_png(&saved.id, &blurred, true, Some("[]".to_string()))
            .expect("apply blur");
        assert!(after_blur.has_blur);
        assert!(after_blur.has_original);

        let (_, loaded_blur) = store.load_rgba_image(&saved.id).expect("load blurred");
        assert_eq!(loaded_blur.get_pixel(0, 0).0, [99, 99, 99, 255]);

        let after_unblur = store.restore_original_image(&saved.id).expect("unblur");
        assert!(!after_unblur.has_blur);

        let (_, loaded_orig) = store.load_rgba_image(&saved.id).expect("load restored");
        assert_eq!(loaded_orig.get_pixel(0, 0).0, [10, 20, 30, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn purges_expired_temp_and_keeps_permanent_folders() {
        let dir = unique_test_dir("expiry");
        let store = LibraryStore::init(dir.clone()).expect("init store");
        let img = solid_image(320, 200, [40, 40, 40, 255]);

        let old_item = store
            .save_capture_at(&img, None, false, None, CaptureMode::Full, 1_000, Some(5_000))
            .expect("save old");
        let perm_item = store
            .save_capture_at(&img, None, false, None, CaptureMode::Window, 1_000, Some(5_000))
            .expect("save perm");

        store
            .update_capture_meta(&perm_item.id, "Keep me", "ui", "UI Refs")
            .expect("move to folder");

        let removed = store.purge_expired_at(12_000).expect("purge");
        assert_eq!(removed, 1);
        assert!(store
            .read_asset_bytes(AssetKind::Image, &old_item.id)
            .is_none());
        assert!(store
            .read_asset_bytes(AssetKind::Image, &perm_item.id)
            .is_some());

        let (png_path, thumb_path) = store
            .resolve_drag_paths(&perm_item.id)
            .expect("drag paths");
        assert!(png_path.exists());
        assert!(thumb_path.exists());
        assert!(!png_path.to_string_lossy().starts_with(r"\\?\"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn beautify_preserves_blur_and_restores_cleanly() {
        let dir = unique_test_dir("beautify_blur");
        let store = LibraryStore::init(dir.clone()).expect("init store");

        let raw = solid_image(200, 120, [15, 25, 35, 255]);
        let blurred = solid_image(200, 120, [80, 80, 80, 255]);
        let beautified = solid_image(280, 200, [10, 10, 40, 255]);

        let saved = store
            .save_capture(&raw, None, false, None, CaptureMode::Crop)
            .expect("save raw");
        let after_blur = store
            .apply_rendered_png(&saved.id, &blurred, true, None)
            .expect("blur");
        assert!(after_blur.has_blur);

        let after_beautify = store
            .apply_beautify_png(&saved.id, &beautified, "ocean")
            .expect("beautify");
        assert_eq!(after_beautify.beautify_preset, "ocean");
        assert_eq!(after_beautify.width, 280);
        assert_eq!(after_beautify.height, 200);
        assert!(after_beautify.has_blur);

        // Removing beautify must bring back the blurred 200x120 image (never leaking unblurred raw!)
        let after_unbeautify = store.remove_beautify(&saved.id).expect("remove beautify");
        assert_eq!(after_unbeautify.beautify_preset, "");
        assert_eq!(after_unbeautify.width, 200);
        assert!(after_unbeautify.has_blur);
        let (_, loaded_blur) = store.load_rgba_image(&saved.id).expect("load blurred");
        assert_eq!(loaded_blur.get_pixel(0, 0).0, [80, 80, 80, 255]);

        // Restore original must bring back the untouched 200x120 raw image
        let restored = store.restore_original_image(&saved.id).expect("restore");
        assert!(!restored.has_blur);
        let (_, loaded_raw) = store.load_rgba_image(&saved.id).expect("load raw");
        assert_eq!(loaded_raw.get_pixel(0, 0).0, [15, 25, 35, 255]);

        // Beautify FIRST -> then Blur -> must maintain strict pre_beautify invariant (zero double-stacking)
        let framed = store
            .apply_beautify_png(&saved.id, &beautified, "ocean")
            .expect("beautify first");
        assert_eq!(framed.beautify_preset, "ocean");
        let (_, unframed) = store
            .load_unframed_rgba_image(&saved.id)
            .expect("load unframed");
        assert_eq!(unframed.dimensions(), (200, 120));

        let blurred_after_beautify = store
            .apply_rendered_png(&saved.id, &blurred, true, None)
            .expect("blur after beautify");
        assert_eq!(blurred_after_beautify.beautify_preset, "");
        assert!(blurred_after_beautify.has_blur);
        assert_eq!(blurred_after_beautify.width, 200);

        // Re-applying beautify now wraps the blurred 200x120 cleanly and Raw returns blurred 200x120
        let reframed = store
            .apply_beautify_png(&saved.id, &beautified, "ember")
            .expect("re-beautify");
        assert_eq!(reframed.beautify_preset, "ember");
        let unframed_after_raw = store.remove_beautify(&saved.id).expect("remove ember");
        assert_eq!(unframed_after_raw.beautify_preset, "");
        assert_eq!(unframed_after_raw.width, 200);
        let (_, loaded_still_blurred) = store.load_rgba_image(&saved.id).expect("still blurred");
        assert_eq!(loaded_still_blurred.get_pixel(0, 0).0, [80, 80, 80, 255]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn store_pixel_revision_preserves_ocr_across_meta_and_beautify_but_blocks_stale_pre_blur() {
        let dir = unique_test_dir("ocr_store_rev");
        let store = LibraryStore::init(dir.clone()).expect("init store");

        let raw = solid_image(200, 120, [15, 25, 35, 255]);
        let blurred = solid_image(200, 120, [80, 80, 80, 255]);
        let beautified = solid_image(280, 200, [10, 10, 40, 255]);

        // 1. Capture saved at pixel_revision = 0; user immediately saves Note/Folder before OCR finishes
        let saved = store
            .save_capture_at(
                &raw,
                None,
                false,
                None,
                CaptureMode::Crop,
                10_000,
                Some(DEFAULT_TEMP_TTL_MS),
            )
            .expect("save raw");
        assert_eq!(saved.pixel_revision, 0);

        let after_meta = store
            .update_capture_meta(&saved.id, "Checkout bug", "qa", "QA Round 2")
            .expect("meta save");
        assert_eq!(after_meta.pixel_revision, 0);

        assert!(store
            .save_ocr_text_if_version(&saved.id, "SECRET_KEY=sk_live_42 Total Rs.4720", saved.pixel_revision)
            .expect("initial ocr after meta save"));

        // 2. User applies Beautify (pixel_revision stays 0)
        let framed = store
            .apply_beautify_png(&saved.id, &beautified, "ocean")
            .expect("apply beautify");
        assert_eq!(framed.pixel_revision, 0);

        // 3. User manually blurs Beautified capture:
        //    apply_rendered_png bumps pixel_revision (0 -> 1) and immediately scrubs ocr_text,
        //    then NoteCard immediately re-applies Beautify (bumps updated_at_ms, keeps pixel_revision = 1).
        let after_blur = store
            .apply_rendered_png(&saved.id, &blurred, true, None)
            .expect("apply manual blur");
        assert_eq!(after_blur.pixel_revision, 1);
        assert_eq!(after_blur.ocr_text, "");

        let reframed = store
            .apply_beautify_png(&saved.id, &beautified, "ocean")
            .expect("re-apply beautify");
        assert_eq!(reframed.pixel_revision, 1);

        // Stale rev-0 OCR cannot overwrite; scrubbed rev-1 OCR lands cleanly even after Beautify!
        assert!(!store
            .save_ocr_text_if_version(&saved.id, "SECRET_KEY=sk_live_42", 0)
            .expect("stale rev 0 rejected"));
        assert!(store
            .save_ocr_text_if_version(&saved.id, "Total Rs.4720", after_blur.pixel_revision)
            .expect("scrubbed rev 1 accepted"));

        // Removing Beautify keeps pixel_revision = 1 and ocr_text intact
        let unbeautified = store.remove_beautify(&saved.id).expect("remove beautify");
        assert_eq!(unbeautified.pixel_revision, 1);
        assert_eq!(unbeautified.ocr_text, "Total Rs.4720");

        // FTS5 finds non-redacted text and does NOT find redacted secret
        let secret_hits = store
            .query_captures(&CaptureQuery {
                search: Some("sk_live_42".to_string()),
                ..Default::default()
            })
            .expect("search secret");
        assert!(secret_hits.is_empty());

        let safe_hits = store
            .query_captures(&CaptureQuery {
                search: Some("4720".to_string()),
                ..Default::default()
            })
            .expect("search safe");
        assert_eq!(safe_hits.len(), 1);

        // 4. Restore original bumps pixel_revision (1 -> 2)
        let restored = store.restore_original_image(&saved.id).expect("restore");
        assert_eq!(restored.pixel_revision, 2);
        assert!(!store
            .save_ocr_text_if_version(&saved.id, "stale blurred text", 1)
            .expect("rev 1 rejected after restore"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_beautify_is_noop_for_annotated_unbeautified_capture() {
        let dir = unique_test_dir("raw_annotated_noop");
        let store = LibraryStore::init(dir.clone()).expect("init store");

        let raw = solid_image(200, 120, [15, 25, 35, 255]);
        let annotated = solid_image(200, 120, [220, 40, 40, 255]);

        // Overlay saved an annotated screenshot (has_original = true, has_blur = false, beautify_preset = "")
        let saved = store
            .save_capture(
                &raw,
                Some(&annotated),
                false,
                Some(r#"[{"kind":"step","n":1}]"#.to_string()),
                CaptureMode::Crop,
            )
            .expect("save annotated");
        assert!(saved.has_original);
        assert!(!saved.has_blur);
        assert_eq!(saved.beautify_preset, "");

        // Clicking "Raw" when Beautify is already off MUST preserve the annotated pixels intact
        let after_raw = store.remove_beautify(&saved.id).expect("remove beautify noop");
        assert_eq!(after_raw.updated_at_ms, saved.updated_at_ms);
        assert_eq!(after_raw.pixel_revision, saved.pixel_revision);
        let (_, loaded) = store.load_rgba_image(&saved.id).expect("load still annotated");
        assert_eq!(
            loaded.get_pixel(0, 0).0,
            [220, 40, 40, 255],
            "clicking Raw on an already-unbeautified annotated capture must not wipe annotations"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn windows_real_ocr_blur_beautify_and_meta_save_end_to_end() {
        use std::process::Command;

        let dir = unique_test_dir("real_ocr_e2e");
        let store = LibraryStore::init(dir.clone()).expect("init store");
        let png_path = dir.join("rendered_secret.png");
        let path_escaped = png_path.to_string_lossy().replace('\'', "''");
        let ps = format!(
            "Add-Type -AssemblyName System.Drawing; \
             $bmp = New-Object System.Drawing.Bitmap(900, 240); \
             $g = [System.Drawing.Graphics]::FromImage($bmp); \
             $g.Clear([System.Drawing.Color]::White); \
             $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit; \
             $font = New-Object System.Drawing.Font('Segoe UI', 24, [System.Drawing.FontStyle]::Regular); \
             $g.DrawString('Secret Token sk_live_98xK41mZ99', $font, [System.Drawing.Brushes]::Black, 30, 36); \
             $g.DrawString('Invoice Reference INV4720 Ready', $font, [System.Drawing.Brushes]::Black, 30, 140); \
             $bmp.Save('{path_escaped}', [System.Drawing.Imaging.ImageFormat]::Png); \
             $g.Dispose(); $bmp.Dispose();"
        );
        let status = Command::new("powershell")
            .args(["-NoProfile", "-Command", &ps])
            .status()
            .expect("spawn powershell System.Drawing");
        assert!(status.success(), "failed rendering real OCR test image");

        let raw_img = image::open(&png_path)
            .expect("open rendered image")
            .to_rgba8();
        let _ = fs::remove_file(&png_path);

        // 1. Save capture, immediately save Note/Folder (simulating Note(N) within 100ms),
        //    then let real initial OCR write using pixel_revision = 0.
        let saved = store
            .save_capture(&raw_img, None, false, None, CaptureMode::Crop)
            .expect("save raw");
        let after_meta = store
            .update_capture_meta(&saved.id, "Checkout token audit", "sec", "QA Round 2")
            .expect("quick meta save");
        assert_eq!(after_meta.pixel_revision, saved.pixel_revision);

        let initial_ocr =
            crate::ocr::extract_text_from_rgba(&raw_img).expect("initial real Windows OCR");
        assert!(
            initial_ocr.full_text.contains("INV4720"),
            "initial OCR must read safe text, got: {:?}",
            initial_ocr.full_text
        );
        assert!(store
            .save_ocr_text_if_version(&saved.id, &initial_ocr.full_text, saved.pixel_revision)
            .expect("initial OCR must persist after metadata update"));

        // 2. Apply Beautify, then redact detected secrets and immediately re-apply Beautify
        //    (matching NoteCard's manual-blur-on-Beautified flow), then write post-blur OCR!
        let framed_stub = solid_image(980, 320, [14, 22, 42, 255]);
        store
            .apply_beautify_png(&saved.id, &framed_stub, "ocean")
            .expect("initial beautify");

        let plan =
            crate::redact::detect_secret_rects(&initial_ocr, raw_img.width(), raw_img.height());
        assert!(
            !plan.rects.is_empty(),
            "expected secret detector to find sk_live token in {:?}",
            initial_ocr.full_text
        );
        let mut blurred = raw_img.clone();
        crate::redact::apply_pixelate_rects(&mut blurred, &plan.rects, 16);

        let after_blur = store
            .apply_rendered_png(&saved.id, &blurred, true, None)
            .expect("apply blur");
        assert_eq!(after_blur.pixel_revision, 1);

        let reframed = store
            .apply_beautify_png(&saved.id, &framed_stub, "ocean")
            .expect("immediate re-beautify");
        assert_eq!(reframed.pixel_revision, 1);

        let post_ocr =
            crate::ocr::extract_text_from_rgba(&blurred).expect("post-blur real Windows OCR");
        assert!(
            store
                .save_ocr_text_if_version(
                    &saved.id,
                    &post_ocr.full_text,
                    after_blur.pixel_revision
                )
                .expect("post-blur OCR must succeed even after immediate re-beautify"),
            "post-blur OCR write must land cleanly after re-beautify"
        );

        let secret_hits = store
            .query_captures(&CaptureQuery {
                search: Some("sk_live_98xK41mZ99".to_string()),
                ..Default::default()
            })
            .expect("search secret after redaction");
        assert!(
            secret_hits.is_empty(),
            "redacted secret must NEVER remain searchable in FTS5 (post_ocr={:?})",
            post_ocr.full_text
        );

        let safe_hits = store
            .query_captures(&CaptureQuery {
                search: Some("INV4720".to_string()),
                ..Default::default()
            })
            .expect("search safe text after redaction");
        assert_eq!(
            safe_hits.len(),
            1,
            "non-redacted text must remain searchable in FTS5 after Blur + Beautify"
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn respects_live_temp_expiry_setting_including_never_and_24h() {
        let dir = unique_test_dir("live_temp_expiry");
        let store = LibraryStore::init(dir.clone()).expect("init store");
        let img = solid_image(120, 80, [30, 35, 45, 255]);

        // Default is 7d -> newly saved Temp capture receives an expiration timestamp
        let default_item = store
            .save_capture(&img, None, false, None, CaptureMode::Crop)
            .expect("save under 7d");
        assert!(default_item.expires_at_ms.is_some());

        // Switching to Never clears existing Temp expiry and makes future Temp shots non-expiring
        store.set_temp_expiry(TempExpiry::Never).expect("set never");
        let reloaded_default = store
            .get_capture(&default_item.id)
            .expect("get default")
            .unwrap();
        assert_eq!(reloaded_default.expires_at_ms, None);

        let never_item = store
            .save_capture(&img, None, false, None, CaptureMode::Full)
            .expect("save under never");
        assert_eq!(never_item.expires_at_ms, None);

        // Purging far in the future must keep both Temp items when set to Never
        let removed = store
            .purge_expired_at(now_epoch_ms().saturating_add(999_999_999_999))
            .expect("purge under never");
        assert_eq!(removed, 0);

        // Switching to 24h updates existing Temp items and future shots use 24h TTL
        store
            .set_temp_expiry(TempExpiry::Hours24)
            .expect("set 24h");
        assert_eq!(store.current_temp_ttl_ms(), Some(24 * 60 * 60 * 1000));
        let updated_never = store
            .get_capture(&never_item.id)
            .expect("get updated")
            .unwrap();
        assert!(updated_never.expires_at_ms.is_some());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn bulk_move_and_delete_preserve_permanent_and_clean_disk_files() {
        let dir = unique_test_dir("bulk_store_ops");
        let store = LibraryStore::init(dir.clone()).expect("init store");
        let img = solid_image(160, 120, [20, 24, 30, 255]);

        let mut ids = Vec::new();
        for _ in 0..8 {
            let saved = store
                .save_capture(&img, None, false, None, CaptureMode::Crop)
                .expect("save temp");
            ids.push(saved.id);
        }

        assert_eq!(store.list_temp_all().expect("list all").len(), 8);

        // Reject unsafe traversal ID before mutating SQLite
        assert!(store
            .bulk_move_captures(&["../escape".to_string()], "QA")
            .is_err());

        // Move first 3 captures to a permanent folder
        let moved = store
            .bulk_move_captures(&ids[0..3], "Release QA")
            .expect("bulk move");
        assert_eq!(moved.folder, "Release QA");
        assert_eq!(moved.moved_count, 3);
        assert_eq!(store.list_temp_all().expect("remaining temp").len(), 5);

        // Bulk delete 2 remaining Temp captures and verify PNGs + thumbnails removed from disk
        let deleted = store
            .bulk_delete_captures(&ids[3..5])
            .expect("bulk delete");
        assert_eq!(deleted.len(), 2);
        for del_id in &deleted {
            assert!(store.read_asset_bytes(AssetKind::Image, del_id).is_none());
            assert!(store.read_asset_bytes(AssetKind::Thumb, del_id).is_none());
        }
        assert_eq!(store.list_temp_all().expect("after delete").len(), 3);

        // Moved captures still exist on disk and are non-expiring
        for kept_id in &ids[0..3] {
            let item = store.get_capture(kept_id).expect("get").unwrap();
            assert_eq!(item.folder, "Release QA");
            assert_eq!(item.expires_at_ms, None);
            assert!(store.read_asset_bytes(AssetKind::Image, kept_id).is_some());
        }

        let _ = fs::remove_dir_all(&dir);
    }
}
