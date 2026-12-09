use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};

use crate::capture::CaptureMode;
use crate::settings::{AppSettings, DockEdge, TempExpiry};

pub const TEMP_FOLDER_NAME: &str = "Temp";

const CAPTURE_SELECT_COLS: &str = "id, file_name, image_path, original_path, thumb_path,
    folder, note, tag, width, height, mode,
    has_blur, beautify_preset, annotations_json, ocr_text,
    created_at_ms, expires_at_ms, updated_at_ms, pixel_revision";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CaptureItem {
    pub id: String,
    pub file_name: String,
    pub thumb_path: String,
    pub image_path: String,
    pub has_original: bool,
    pub folder: String,
    pub note: String,
    pub tag: String,
    pub width: u32,
    pub height: u32,
    pub mode: CaptureMode,
    pub has_blur: bool,
    pub beautify_preset: String,
    pub annotations_json: Option<String>,
    pub ocr_text: String,
    pub created_at_ms: u64,
    pub expires_at_ms: Option<u64>,
    pub updated_at_ms: u64,
    #[serde(default)]
    pub pixel_revision: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct FolderSummary {
    pub name: String,
    pub count: usize,
    pub cover_thumb_path: Option<String>,
    pub cover_updated_at_ms: Option<u64>,
    pub latest_created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct BulkMoveResult {
    pub folder: String,
    pub moved_count: usize,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptureQuery {
    pub search: Option<String>,
    pub folder: Option<String>,
    pub tag: Option<String>,
    pub since_ms: Option<u64>,
    pub limit: Option<usize>,
}

/// Legacy Phase 1 `temp_index.json` record shape for idempotent one-time migration.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyTempCaptureItem {
    pub id: String,
    pub file_name: String,
    pub thumb_path: String,
    pub image_path: String,
    pub width: u32,
    pub height: u32,
    pub mode: CaptureMode,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct ExpiredFileRecord {
    pub file_name: String,
}

/// Thread-safe wrapper around Slate's local SQLite database (`library.db`).
pub struct LibraryDb {
    conn: Mutex<Connection>,
}

impl LibraryDb {
    pub fn open(db_path: &Path) -> Result<Self, String> {
        let conn = Connection::open(db_path)
            .map_err(|e| format!("Failed to open SQLite library.db: {e}"))?;

        conn.pragma_update(None, "journal_mode", "WAL")
            .map_err(|e| format!("Failed to enable WAL mode: {e}"))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(|e| format!("Failed to enable SQLite foreign keys: {e}"))?;
        conn.pragma_update(None, "synchronous", "NORMAL")
            .map_err(|e| format!("Failed to tune SQLite synchronous mode: {e}"))?;

        conn.execute_batch(
            "
            CREATE TABLE IF NOT EXISTS folders (
                name TEXT PRIMARY KEY COLLATE NOCASE,
                created_at_ms INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS captures (
                id TEXT PRIMARY KEY,
                file_name TEXT NOT NULL,
                image_path TEXT NOT NULL,
                original_path TEXT,
                thumb_path TEXT NOT NULL,
                folder TEXT NOT NULL DEFAULT 'Temp',
                note TEXT NOT NULL DEFAULT '',
                tag TEXT NOT NULL DEFAULT '',
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                mode TEXT NOT NULL,
                has_blur INTEGER NOT NULL DEFAULT 0,
                beautify_preset TEXT NOT NULL DEFAULT '',
                annotations_json TEXT,
                created_at_ms INTEGER NOT NULL,
                expires_at_ms INTEGER,
                ocr_text TEXT NOT NULL DEFAULT '',
                updated_at_ms INTEGER NOT NULL DEFAULT 0,
                pixel_revision INTEGER NOT NULL DEFAULT 0
            );

            CREATE INDEX IF NOT EXISTS idx_captures_folder_created
                ON captures(folder, created_at_ms DESC);
            CREATE INDEX IF NOT EXISTS idx_captures_tag
                ON captures(tag COLLATE NOCASE);
            CREATE INDEX IF NOT EXISTS idx_captures_created
                ON captures(created_at_ms DESC);
            ",
        )
        .map_err(|e| format!("Failed to initialize SQLite schema: {e}"))?;

        // Additive idempotent schema upgrades for existing databases:
        // inspect PRAGMA table_info(captures) first so we never duplicate columns.
        if !column_exists(&conn, "captures", "beautify_preset")? {
            conn.execute(
                "ALTER TABLE captures ADD COLUMN beautify_preset TEXT NOT NULL DEFAULT ''",
                [],
            )
            .map_err(|e| format!("Failed adding beautify_preset column: {e}"))?;
        }
        if !column_exists(&conn, "captures", "pixel_revision")? {
            conn.execute(
                "ALTER TABLE captures ADD COLUMN pixel_revision INTEGER NOT NULL DEFAULT 0",
                [],
            )
            .map_err(|e| format!("Failed adding pixel_revision column: {e}"))?;
        }

        // Phase 3: Offline SQLite FTS5 full-text index across notes, tags, folders, and OCR text.
        // External-content FTS5 avoids storing duplicate text blobs while triggers keep it in sync.
        let fts_existed = table_exists(&conn, "captures_fts")?;
        conn.execute_batch(
            "
            CREATE VIRTUAL TABLE IF NOT EXISTS captures_fts USING fts5(
                note,
                tag,
                folder,
                ocr_text,
                content='captures',
                content_rowid='rowid',
                tokenize='unicode61 remove_diacritics 2'
            );

            CREATE TRIGGER IF NOT EXISTS captures_fts_ai AFTER INSERT ON captures BEGIN
                INSERT INTO captures_fts(rowid, note, tag, folder, ocr_text)
                VALUES (new.rowid, new.note, new.tag, new.folder, new.ocr_text);
            END;

            CREATE TRIGGER IF NOT EXISTS captures_fts_ad AFTER DELETE ON captures BEGIN
                INSERT INTO captures_fts(captures_fts, rowid, note, tag, folder, ocr_text)
                VALUES ('delete', old.rowid, old.note, old.tag, old.folder, old.ocr_text);
            END;

            CREATE TRIGGER IF NOT EXISTS captures_fts_au AFTER UPDATE OF note, tag, folder, ocr_text ON captures BEGIN
                INSERT INTO captures_fts(captures_fts, rowid, note, tag, folder, ocr_text)
                VALUES ('delete', old.rowid, old.note, old.tag, old.folder, old.ocr_text);
                INSERT INTO captures_fts(rowid, note, tag, folder, ocr_text)
                VALUES (new.rowid, new.note, new.tag, new.folder, new.ocr_text);
            END;
            ",
        )
        .map_err(|e| format!("Failed to initialize SQLite FTS5 index: {e}"))?;

        // One-time idempotent backfill if upgrading an existing library.db before FTS5 existed.
        if !fts_existed {
            let row_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM captures", [], |r| r.get(0))
                .unwrap_or(0);
            if row_count > 0 {
                conn.execute(
                    "INSERT INTO captures_fts(captures_fts) VALUES('rebuild')",
                    [],
                )
                .map_err(|e| format!("Failed rebuilding FTS5 index: {e}"))?;
            }
        }

        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    /// Idempotently imports Phase 1 `temp_index.json` captures into SQLite (`INSERT OR IGNORE`)
    /// so upgrading never duplicates rows or loses existing screenshots.
    pub fn migrate_legacy_items(&self, items: &[LegacyTempCaptureItem]) -> Result<usize, String> {
        if items.is_empty() {
            return Ok(0);
        }

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;
        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start migration transaction: {e}"))?;

        let mut inserted = 0usize;
        for item in items {
            let changed = tx
                .execute(
                    "INSERT OR IGNORE INTO captures (
                        id, file_name, image_path, original_path, thumb_path,
                        folder, note, tag, width, height, mode,
                        has_blur, annotations_json, created_at_ms, expires_at_ms,
                        ocr_text, updated_at_ms
                    ) VALUES (
                        ?1, ?2, ?3, NULL, ?4,
                        'Temp', '', '', ?5, ?6, ?7,
                        0, NULL, ?8, ?9,
                        '', ?8
                    )",
                    params![
                        item.id,
                        item.file_name,
                        item.image_path,
                        item.thumb_path,
                        item.width as i64,
                        item.height as i64,
                        mode_to_str(item.mode),
                        item.created_at_ms as i64,
                        item.expires_at_ms as i64,
                    ],
                )
                .map_err(|e| format!("Failed migrating legacy capture {}: {e}", item.id))?;
            inserted += changed;
        }

        tx.commit()
            .map_err(|e| format!("Failed committing migration transaction: {e}"))?;
        Ok(inserted)
    }

    pub fn insert_capture(&self, item: &CaptureItem) -> Result<(), String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let original_path = if item.has_original {
            Some(format!("original/{}.png", item.id))
        } else {
            None
        };

        conn.execute(
            "INSERT INTO captures (
                id, file_name, image_path, original_path, thumb_path,
                folder, note, tag, width, height, mode,
                has_blur, beautify_preset, annotations_json, created_at_ms, expires_at_ms,
                ocr_text, updated_at_ms, pixel_revision
            ) VALUES (
                ?1, ?2, ?3, ?4, ?5,
                ?6, ?7, ?8, ?9, ?10, ?11,
                ?12, ?13, ?14, ?15, ?16,
                ?17, ?18, ?19
            )",
            params![
                item.id,
                item.file_name,
                item.image_path,
                original_path,
                item.thumb_path,
                item.folder,
                item.note,
                item.tag,
                item.width as i64,
                item.height as i64,
                mode_to_str(item.mode),
                if item.has_blur { 1i64 } else { 0i64 },
                item.beautify_preset,
                item.annotations_json,
                item.created_at_ms as i64,
                item.expires_at_ms.map(|v| v as i64),
                item.ocr_text,
                item.updated_at_ms as i64,
                item.pixel_revision as i64,
            ],
        )
        .map_err(|e| format!("Failed to insert capture row: {e}"))?;

        Ok(())
    }

    pub fn get_capture(&self, id: &str) -> Result<Option<CaptureItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let sql = format!("SELECT {CAPTURE_SELECT_COLS} FROM captures WHERE id = ?1");
        conn.query_row(&sql, params![id], row_to_capture_item)
            .optional()
            .map_err(|e| format!("Failed to fetch capture {id}: {e}"))
    }

    #[allow(dead_code)]
    pub fn list_temp_recent(&self, limit: usize) -> Result<Vec<CaptureItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let sql = format!(
            "SELECT {CAPTURE_SELECT_COLS}
             FROM captures
             WHERE folder = ?1
             ORDER BY created_at_ms DESC
             LIMIT ?2"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare Temp list query: {e}"))?;

        let rows = stmt
            .query_map(params![TEMP_FOLDER_NAME, limit as i64], row_to_capture_item)
            .map_err(|e| format!("Failed to query Temp captures: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to map Temp capture rows: {e}"))
    }

    /// Lists every active Temp capture newest-first so the horizontal strip and expanded
    /// `All (N)` Temp grid never drop older screenshots behind a hard 6-item cap.
    pub fn list_temp_all(&self) -> Result<Vec<CaptureItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let sql = format!(
            "SELECT {CAPTURE_SELECT_COLS}
             FROM captures
             WHERE folder = ?1
             ORDER BY created_at_ms DESC"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare full Temp list query: {e}"))?;

        let rows = stmt
            .query_map(params![TEMP_FOLDER_NAME], row_to_capture_item)
            .map_err(|e| format!("Failed to query all Temp captures: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to map all Temp capture rows: {e}"))
    }

    /// Lists all captures in a given folder ordered chronologically (oldest first)
    /// for clean step-by-step QA Report PDFs and folder disk exports.
    pub fn list_captures_in_folder(&self, folder: &str) -> Result<Vec<CaptureItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let sql = format!(
            "SELECT {CAPTURE_SELECT_COLS}
             FROM captures
             WHERE folder = ?1 COLLATE NOCASE
             ORDER BY created_at_ms ASC"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare folder list query: {e}"))?;

        let rows = stmt
            .query_map(params![folder], row_to_capture_item)
            .map_err(|e| format!("Failed to list captures in folder {folder}: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode folder capture rows: {e}"))
    }

    /// Queries captures with optional offline FTS5 full-text search (across notes, tags,
    /// folders, and OCR screen text), folder filter, tag filter, and date cutoff.
    pub fn query_captures(&self, query: &CaptureQuery) -> Result<Vec<CaptureItem>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let mut sql = format!("SELECT {CAPTURE_SELECT_COLS} FROM captures WHERE 1 = 1");
        let mut values: Vec<Value> = Vec::new();

        if let Some(folder) = query
            .folder
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty() && !s.eq_ignore_ascii_case("all"))
        {
            sql.push_str(" AND folder = ? COLLATE NOCASE");
            values.push(Value::Text(folder.to_string()));
        }

        if let Some(tag) = query
            .tag
            .as_deref()
            .map(normalize_tag)
            .filter(|s| !s.is_empty())
        {
            sql.push_str(" AND tag = ? COLLATE NOCASE");
            values.push(Value::Text(tag));
        }

        if let Some(since_ms) = query.since_ms {
            sql.push_str(" AND created_at_ms >= ?");
            values.push(Value::Integer(since_ms as i64));
        }

        if let Some(raw_search) = query
            .search
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            let pattern = format!("%{}%", escape_like(raw_search));
            if let Some(fts_expr) = build_fts_match_query(raw_search) {
                sql.push_str(
                    " AND (
                        rowid IN (SELECT rowid FROM captures_fts WHERE captures_fts MATCH ?)
                        OR note LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR tag LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR folder LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR ocr_text LIKE ? ESCAPE '\\' COLLATE NOCASE
                    )",
                );
                values.push(Value::Text(fts_expr));
            } else {
                sql.push_str(
                    " AND (
                        note LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR tag LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR folder LIKE ? ESCAPE '\\' COLLATE NOCASE
                        OR ocr_text LIKE ? ESCAPE '\\' COLLATE NOCASE
                    )",
                );
            }
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern.clone()));
            values.push(Value::Text(pattern));
        }

        let limit = query.limit.unwrap_or(60).clamp(1, 250) as i64;
        sql.push_str(" ORDER BY created_at_ms DESC LIMIT ?");
        values.push(Value::Integer(limit));

        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("Failed to prepare library search query: {e}"))?;

        let rows = stmt
            .query_map(params_from_iter(values), row_to_capture_item)
            .map_err(|e| format!("Failed to run library search query: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode library search rows: {e}"))
    }

    pub fn create_folder(&self, raw_name: &str, now_ms: u64) -> Result<String, String> {
        let name = normalize_folder_name(raw_name)?;
        if name.eq_ignore_ascii_case(TEMP_FOLDER_NAME) {
            return Err("Temp is reserved for auto-expiring captures".to_string());
        }

        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        conn.execute(
            "INSERT OR IGNORE INTO folders (name, created_at_ms) VALUES (?1, ?2)",
            params![name, now_ms as i64],
        )
        .map_err(|e| format!("Failed to create folder: {e}"))?;

        // Return canonical stored casing if folder already existed case-insensitively.
        let stored: String = conn
            .query_row(
                "SELECT name FROM folders WHERE name = ?1 COLLATE NOCASE",
                params![name],
                |row| row.get(0),
            )
            .map_err(|e| format!("Failed to read created folder: {e}"))?;

        Ok(stored)
    }

    pub fn list_folders(&self) -> Result<Vec<FolderSummary>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let mut stmt = conn
            .prepare(
                "SELECT
                    f.name,
                    COUNT(c.id) AS item_count,
                    (
                        SELECT c2.thumb_path
                        FROM captures c2
                        WHERE c2.folder = f.name COLLATE NOCASE
                        ORDER BY c2.created_at_ms DESC
                        LIMIT 1
                    ) AS cover_thumb,
                    (
                        SELECT c3.updated_at_ms
                        FROM captures c3
                        WHERE c3.folder = f.name COLLATE NOCASE
                        ORDER BY c3.created_at_ms DESC
                        LIMIT 1
                    ) AS cover_updated,
                    COALESCE(MAX(c.created_at_ms), f.created_at_ms) AS latest_ms
                 FROM folders f
                 LEFT JOIN captures c ON c.folder = f.name COLLATE NOCASE
                 GROUP BY f.name
                 ORDER BY latest_ms DESC, f.name ASC",
            )
            .map_err(|e| format!("Failed to prepare folders query: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                let count_i64: i64 = row.get(1)?;
                let cover_updated: Option<i64> = row.get(3)?;
                let latest_ms: i64 = row.get(4)?;
                Ok(FolderSummary {
                    name: row.get(0)?,
                    count: count_i64.max(0) as usize,
                    cover_thumb_path: row.get(2)?,
                    cover_updated_at_ms: cover_updated.map(|v| v.max(0) as u64),
                    latest_created_at_ms: latest_ms.max(0) as u64,
                })
            })
            .map_err(|e| format!("Failed to query folders: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode folders: {e}"))
    }

    pub fn list_distinct_tags(&self) -> Result<Vec<String>, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let mut stmt = conn
            .prepare(
                "SELECT DISTINCT tag
                 FROM captures
                 WHERE TRIM(tag) != ''
                 ORDER BY tag COLLATE NOCASE ASC",
            )
            .map_err(|e| format!("Failed to prepare tags query: {e}"))?;

        let rows = stmt
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(|e| format!("Failed to query tags: {e}"))?;

        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("Failed to decode tags: {e}"))
    }

    /// Updates a capture's editable note, optional tag, and target folder atomically.
    /// Moving out of `Temp` clears `expires_at_ms` (making it permanent); moving back
    /// into `Temp` applies the configured Temp auto-clean window (`None` when set to Never).
    pub fn update_capture_meta(
        &self,
        id: &str,
        note: &str,
        raw_tag: &str,
        raw_folder: &str,
        now_ms: u64,
        temp_ttl_ms: Option<u64>,
    ) -> Result<CaptureItem, String> {
        let target_folder = normalize_folder_or_temp(raw_folder)?;
        let clean_tag = normalize_tag(raw_tag);
        let clean_note = note.trim_end().to_string();

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start metadata update transaction: {e}"))?;

        let canonical_folder = if target_folder.eq_ignore_ascii_case(TEMP_FOLDER_NAME) {
            TEMP_FOLDER_NAME.to_string()
        } else {
            tx.execute(
                "INSERT OR IGNORE INTO folders (name, created_at_ms) VALUES (?1, ?2)",
                params![target_folder, now_ms as i64],
            )
            .map_err(|e| format!("Failed ensuring target folder: {e}"))?;

            tx.query_row(
                "SELECT name FROM folders WHERE name = ?1 COLLATE NOCASE",
                params![target_folder],
                |row| row.get::<_, String>(0),
            )
            .map_err(|e| format!("Failed reading canonical folder name: {e}"))?
        };

        let expires_at_ms: Option<i64> = if canonical_folder == TEMP_FOLDER_NAME {
            temp_ttl_ms.map(|ttl| now_ms.saturating_add(ttl) as i64)
        } else {
            None
        };

        let updated = tx
            .execute(
                "UPDATE captures
                 SET note = ?1, tag = ?2, folder = ?3, expires_at_ms = ?4, updated_at_ms = ?5
                 WHERE id = ?6",
                params![
                    clean_note,
                    clean_tag,
                    canonical_folder,
                    expires_at_ms,
                    now_ms as i64,
                    id,
                ],
            )
            .map_err(|e| format!("Failed to update capture metadata: {e}"))?;

        if updated == 0 {
            return Err("Capture not found".to_string());
        }

        let reload_sql = format!("SELECT {CAPTURE_SELECT_COLS} FROM captures WHERE id = ?1");
        let item = tx
            .query_row(&reload_sql, params![id], row_to_capture_item)
            .map_err(|e| format!("Failed to reload updated capture: {e}"))?;

        tx.commit()
            .map_err(|e| format!("Failed to commit metadata update: {e}"))?;

        Ok(item)
    }

    /// Atomically moves multiple captures into a permanent custom folder inside one SQLite
    /// transaction, creating the folder if needed and clearing `expires_at_ms` so Temp
    /// auto-clean will never delete them. SQLite's `captures_fts_au` trigger syncs FTS5.
    pub fn bulk_move_captures(
        &self,
        ids: &[String],
        raw_folder: &str,
        now_ms: u64,
    ) -> Result<BulkMoveResult, String> {
        if ids.is_empty() {
            return Err("Select at least one screenshot".to_string());
        }

        let target_folder = normalize_folder_name(raw_folder)?;
        if target_folder.eq_ignore_ascii_case(TEMP_FOLDER_NAME) {
            return Err("Choose a permanent folder (not Temp)".to_string());
        }

        let mut seen = HashSet::with_capacity(ids.len());
        let unique_ids: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .filter(|id| seen.insert(*id))
            .collect();

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start bulk move transaction: {e}"))?;

        tx.execute(
            "INSERT OR IGNORE INTO folders (name, created_at_ms) VALUES (?1, ?2)",
            params![target_folder, now_ms as i64],
        )
        .map_err(|e| format!("Failed ensuring target folder: {e}"))?;

        let canonical_folder: String = tx
            .query_row(
                "SELECT name FROM folders WHERE name = ?1 COLLATE NOCASE",
                params![target_folder],
                |row| row.get(0),
            )
            .map_err(|e| format!("Failed reading canonical target folder: {e}"))?;

        let mut moved_count = 0usize;
        {
            let mut stmt = tx
                .prepare(
                    "UPDATE captures
                     SET folder = ?1, expires_at_ms = NULL, updated_at_ms = ?2
                     WHERE id = ?3",
                )
                .map_err(|e| format!("Failed preparing bulk move statement: {e}"))?;

            for id in unique_ids {
                let changed = stmt
                    .execute(params![canonical_folder, now_ms as i64, id])
                    .map_err(|e| format!("Failed moving capture {id}: {e}"))?;
                moved_count += changed;
            }
        }

        tx.commit()
            .map_err(|e| format!("Failed committing bulk move transaction: {e}"))?;

        Ok(BulkMoveResult {
            folder: canonical_folder,
            moved_count,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn update_capture_visual_state(
        &self,
        id: &str,
        has_original: bool,
        has_blur: bool,
        beautify_preset: &str,
        width: u32,
        height: u32,
        annotations_json: Option<String>,
        now_ms: u64,
        bump_pixel_revision: bool,
    ) -> Result<CaptureItem, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let original_path = if has_original {
            Some(format!("original/{id}.png"))
        } else {
            None
        };

        // Only edits that mutate underlying unframed pixels (Blur / Auto-Blur / Restore)
        // increment `pixel_revision` and immediately scrub stale `ocr_text` (and FTS5 via trigger).
        // Purely decorative Beautify frame apply/remove bumps `updated_at_ms` for image cache-busting
        // while keeping `pixel_revision` intact so in-flight OCR on the unframed pixels still lands.
        let sql = if bump_pixel_revision {
            "UPDATE captures
             SET original_path = ?1,
                 has_blur = ?2,
                 beautify_preset = ?3,
                 width = ?4,
                 height = ?5,
                 annotations_json = ?6,
                 updated_at_ms = ?7,
                 pixel_revision = pixel_revision + 1,
                 ocr_text = ''
             WHERE id = ?8"
        } else {
            "UPDATE captures
             SET original_path = ?1,
                 has_blur = ?2,
                 beautify_preset = ?3,
                 width = ?4,
                 height = ?5,
                 annotations_json = ?6,
                 updated_at_ms = ?7
             WHERE id = ?8"
        };

        let changed = conn
            .execute(
                sql,
                params![
                    original_path,
                    if has_blur { 1i64 } else { 0i64 },
                    beautify_preset,
                    width as i64,
                    height as i64,
                    annotations_json,
                    now_ms as i64,
                    id,
                ],
            )
            .map_err(|e| format!("Failed updating capture visual state: {e}"))?;

        if changed == 0 {
            return Err("Capture not found".to_string());
        }

        let reload_sql = format!("SELECT {CAPTURE_SELECT_COLS} FROM captures WHERE id = ?1");
        conn.query_row(&reload_sql, params![id], row_to_capture_item)
            .map_err(|e| format!("Failed reloading capture visual state: {e}"))
    }

    /// Saves offline OCR text into SQLite `captures.ocr_text` (automatically synchronized
    /// into `captures_fts` by SQLite trigger) without bumping image cache `updated_at_ms`.
    #[allow(dead_code)]
    pub fn update_capture_ocr_text(&self, id: &str, ocr_text: &str) -> Result<CaptureItem, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let changed = conn
            .execute(
                "UPDATE captures SET ocr_text = ?1 WHERE id = ?2",
                params![ocr_text.trim(), id],
            )
            .map_err(|e| format!("Failed updating capture OCR text: {e}"))?;

        if changed == 0 {
            return Err("Capture not found".to_string());
        }

        let reload_sql = format!("SELECT {CAPTURE_SELECT_COLS} FROM captures WHERE id = ?1");
        conn.query_row(&reload_sql, params![id], row_to_capture_item)
            .map_err(|e| format!("Failed reloading capture after OCR update: {e}"))
    }

    /// Optimistically updates `ocr_text` ONLY if `pixel_revision` still matches
    /// `expected_pixel_revision`. Prevents a slower background OCR thread from overwriting
    /// freshly redacted OCR text after Blur/Auto-Blur/Restore, while allowing OCR writes to
    /// succeed across metadata edits (`update_capture_meta`) and Beautify frame toggles.
    pub fn update_capture_ocr_text_if_version(
        &self,
        id: &str,
        ocr_text: &str,
        expected_pixel_revision: u64,
    ) -> Result<bool, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let changed = conn
            .execute(
                "UPDATE captures SET ocr_text = ?1 WHERE id = ?2 AND pixel_revision = ?3",
                params![ocr_text.trim(), id, expected_pixel_revision as i64],
            )
            .map_err(|e| format!("Failed versioned OCR update: {e}"))?;

        Ok(changed > 0)
    }

    /// Removes ONLY expired Temp captures (never touches permanent folders where `expires_at_ms IS NULL`).
    pub fn delete_expired_temp(&self, now_ms: u64) -> Result<Vec<ExpiredFileRecord>, String> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start expiry cleanup transaction: {e}"))?;

        let expired: Vec<ExpiredFileRecord> = {
            let mut stmt = tx
                .prepare(
                    "SELECT file_name
                     FROM captures
                     WHERE folder = ?1 AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?2",
                )
                .map_err(|e| format!("Failed to prepare expiry query: {e}"))?;

            let rows = stmt
                .query_map(params![TEMP_FOLDER_NAME, now_ms as i64], |row| {
                    Ok(ExpiredFileRecord {
                        file_name: row.get(0)?,
                    })
                })
                .map_err(|e| format!("Failed to select expired captures: {e}"))?;

            rows.collect::<Result<Vec<_>, _>>()
                .map_err(|e| format!("Failed reading expired capture rows: {e}"))?
        };

        if !expired.is_empty() {
            tx.execute(
                "DELETE FROM captures
                 WHERE folder = ?1 AND expires_at_ms IS NOT NULL AND expires_at_ms <= ?2",
                params![TEMP_FOLDER_NAME, now_ms as i64],
            )
            .map_err(|e| format!("Failed deleting expired captures: {e}"))?;
        }

        tx.commit()
            .map_err(|e| format!("Failed committing expiry cleanup: {e}"))?;

        Ok(expired)
    }

    pub fn delete_capture(&self, id: &str) -> Result<Option<ExpiredFileRecord>, String> {
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start delete transaction: {e}"))?;

        let file_name: Option<String> = tx
            .query_row(
                "SELECT file_name FROM captures WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()
            .map_err(|e| format!("Failed looking up capture to delete: {e}"))?;

        if let Some(ref fname) = file_name {
            tx.execute("DELETE FROM captures WHERE id = ?1", params![id])
                .map_err(|e| format!("Failed deleting capture {id}: {e}"))?;
            tx.commit()
                .map_err(|e| format!("Failed committing delete transaction: {e}"))?;
            Ok(Some(ExpiredFileRecord {
                file_name: fname.clone(),
            }))
        } else {
            Ok(None)
        }
    }

    /// Atomically deletes multiple captures in one SQLite transaction and returns
    /// `(id, ExpiredFileRecord)` for each row removed so disk PNGs and open Pin windows
    /// can be cleaned up without partial database commits.
    pub fn bulk_delete_captures(
        &self,
        ids: &[String],
    ) -> Result<Vec<(String, ExpiredFileRecord)>, String> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }

        let mut seen = HashSet::with_capacity(ids.len());
        let unique_ids: Vec<&str> = ids
            .iter()
            .map(String::as_str)
            .filter(|id| seen.insert(*id))
            .collect();

        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed to start bulk delete transaction: {e}"))?;

        let mut removed = Vec::with_capacity(unique_ids.len());
        {
            let mut select_stmt = tx
                .prepare("SELECT file_name FROM captures WHERE id = ?1")
                .map_err(|e| format!("Failed preparing bulk delete lookup: {e}"))?;
            let mut delete_stmt = tx
                .prepare("DELETE FROM captures WHERE id = ?1")
                .map_err(|e| format!("Failed preparing bulk delete statement: {e}"))?;

            for id in unique_ids {
                let file_name: Option<String> = select_stmt
                    .query_row(params![id], |row| row.get(0))
                    .optional()
                    .map_err(|e| format!("Failed looking up capture {id}: {e}"))?;
                if let Some(fname) = file_name {
                    delete_stmt
                        .execute(params![id])
                        .map_err(|e| format!("Failed deleting capture {id}: {e}"))?;
                    removed.push((id.to_string(), ExpiredFileRecord { file_name: fname }));
                }
            }
        }

        tx.commit()
            .map_err(|e| format!("Failed committing bulk delete transaction: {e}"))?;

        Ok(removed)
    }

    /// Loads persisted local preferences from the `settings` table, falling back cleanly
    /// to safe defaults for any missing or unrecognized key.
    pub fn load_settings(&self) -> Result<AppSettings, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let mut stmt = conn
            .prepare("SELECT key, value FROM settings")
            .map_err(|e| format!("Failed preparing settings read query: {e}"))?;

        let rows = stmt
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("Failed reading settings rows: {e}"))?;

        let mut settings = AppSettings::default();
        for entry in rows {
            let (key, value) = entry.map_err(|e| format!("Failed decoding setting row: {e}"))?;
            match key.as_str() {
                "capture_hotkey" => settings.capture_hotkey = value,
                "toggle_shelf_hotkey" => {
                    settings.toggle_shelf_hotkey =
                        (!value.trim().is_empty()).then_some(value);
                }
                "dock_edge" => settings.dock_edge = DockEdge::from_db_str(&value),
                "temp_expiry" => settings.temp_expiry = TempExpiry::from_db_str(&value),
                "start_at_login" => {
                    settings.start_at_login = matches!(value.trim(), "1" | "true" | "TRUE");
                }
                "glass_opacity" => {
                    if let Ok(parsed) = value.trim().parse::<u8>() {
                        settings.glass_opacity = parsed;
                    }
                }
                _ => {}
            }
        }

        Ok(settings.sanitized())
    }

    /// Persists all local preferences atomically into the `settings` table (`INSERT OR REPLACE`).
    pub fn save_settings(&self, settings: &AppSettings) -> Result<(), String> {
        let clean = settings.clone().sanitized();
        let mut conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let tx = conn
            .transaction()
            .map_err(|e| format!("Failed starting settings save transaction: {e}"))?;

        let pairs: [(&str, String); 6] = [
            ("capture_hotkey", clean.capture_hotkey),
            (
                "toggle_shelf_hotkey",
                clean.toggle_shelf_hotkey.unwrap_or_default(),
            ),
            ("dock_edge", clean.dock_edge.as_str().to_string()),
            ("temp_expiry", clean.temp_expiry.as_str().to_string()),
            (
                "start_at_login",
                if clean.start_at_login { "1" } else { "0" }.to_string(),
            ),
            ("glass_opacity", clean.glass_opacity.to_string()),
        ];

        for (key, value) in pairs {
            tx.execute(
                "INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)",
                params![key, value],
            )
            .map_err(|e| format!("Failed saving setting {key}: {e}"))?;
        }

        tx.commit()
            .map_err(|e| format!("Failed committing settings save: {e}"))?;
        Ok(())
    }

    /// Recomputes `expires_at_ms` for existing `Temp` captures when the user changes
    /// Temp auto-clean retention (`24h` / `7d` / `30d` / `Never`).
    /// Never modifies captures stored in permanent custom folders.
    /// Applies a `grace_ms` floor when shortening retention so an accidental click does not
    /// immediately delete older Temp shots before the user can switch back.
    pub fn recalculate_temp_expiry(
        &self,
        ttl_ms: Option<u64>,
        now_ms: u64,
        grace_ms: u64,
    ) -> Result<usize, String> {
        let conn = self
            .conn
            .lock()
            .map_err(|_| "LibraryDb lock poisoned".to_string())?;

        let changed = match ttl_ms {
            None => conn
                .execute(
                    "UPDATE captures SET expires_at_ms = NULL WHERE folder = ?1",
                    params![TEMP_FOLDER_NAME],
                )
                .map_err(|e| format!("Failed clearing Temp expiry timestamps: {e}"))?,
            Some(ttl) => {
                let min_expiry = now_ms.saturating_add(grace_ms) as i64;
                conn.execute(
                    "UPDATE captures
                     SET expires_at_ms = CASE
                         WHEN (created_at_ms + ?1) < ?2 THEN ?2
                         ELSE (created_at_ms + ?1)
                     END
                     WHERE folder = ?3",
                    params![ttl as i64, min_expiry, TEMP_FOLDER_NAME],
                )
                .map_err(|e| format!("Failed updating Temp expiry timestamps: {e}"))?
            }
        };

        Ok(changed)
    }
}

pub fn normalize_tag(raw: &str) -> String {
    let trimmed = raw.trim().trim_start_matches('#').trim();
    trimmed.chars().take(32).collect()
}

pub fn normalize_folder_name(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }
    let clean: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(48)
        .collect();
    if clean.trim().is_empty() {
        return Err("Folder name cannot be empty".to_string());
    }
    Ok(clean.trim().to_string())
}

fn normalize_folder_or_temp(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case(TEMP_FOLDER_NAME)
        || trimmed.eq_ignore_ascii_case("Temp (24h)")
        || trimmed.eq_ignore_ascii_case("Temp (7d)")
        || trimmed.eq_ignore_ascii_case("Temp (30d)")
        || trimmed.eq_ignore_ascii_case("Temp (Never)")
    {
        return Ok(TEMP_FOLDER_NAME.to_string());
    }
    normalize_folder_name(trimmed)
}

fn escape_like(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' | '%' | '_' => {
                out.push('\\');
                out.push(ch);
            }
            other => out.push(other),
        }
    }
    out
}

fn mode_to_str(mode: CaptureMode) -> &'static str {
    match mode {
        CaptureMode::Crop => "crop",
        CaptureMode::Window => "window",
        CaptureMode::Full => "full",
    }
}

fn str_to_mode(raw: &str) -> CaptureMode {
    match raw {
        "window" => CaptureMode::Window,
        "full" => CaptureMode::Full,
        _ => CaptureMode::Crop,
    }
}

fn row_to_capture_item(row: &Row<'_>) -> rusqlite::Result<CaptureItem> {
    let original_path: Option<String> = row.get(3)?;
    let width_i64: i64 = row.get(8)?;
    let height_i64: i64 = row.get(9)?;
    let mode_str: String = row.get(10)?;
    let has_blur_i64: i64 = row.get(11)?;
    let created_i64: i64 = row.get(15)?;
    let expires_opt: Option<i64> = row.get(16)?;
    let updated_i64: i64 = row.get(17)?;
    let pixel_rev_i64: i64 = row.get(18)?;

    Ok(CaptureItem {
        id: row.get(0)?,
        file_name: row.get(1)?,
        image_path: row.get(2)?,
        has_original: original_path.is_some(),
        thumb_path: row.get(4)?,
        folder: row.get(5)?,
        note: row.get(6)?,
        tag: row.get(7)?,
        width: width_i64.max(0) as u32,
        height: height_i64.max(0) as u32,
        mode: str_to_mode(&mode_str),
        has_blur: has_blur_i64 != 0,
        beautify_preset: row.get(12)?,
        annotations_json: row.get(13)?,
        ocr_text: row.get(14)?,
        created_at_ms: created_i64.max(0) as u64,
        expires_at_ms: expires_opt.map(|v| v.max(0) as u64),
        updated_at_ms: updated_i64.max(0) as u64,
        pixel_revision: pixel_rev_i64.max(0) as u64,
    })
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, String> {
    let pragma_sql = format!("PRAGMA table_info({table})");
    let mut stmt = conn
        .prepare(&pragma_sql)
        .map_err(|e| format!("Failed inspecting schema for {table}: {e}"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))
        .map_err(|e| format!("Failed reading schema columns for {table}: {e}"))?;
    for name in cols {
        if name
            .map_err(|e| format!("Failed decoding column name: {e}"))?
            .eq_ignore_ascii_case(column)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn table_exists(conn: &Connection, name: &str) -> Result<bool, String> {
    let found: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?1",
            params![name],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("Failed checking table existence for {name}: {e}"))?;
    Ok(found.is_some())
}

/// Converts arbitrary user search text into a safe SQLite FTS5 prefix-match expression
/// (e.g. `"checkout gst"` -> `"checkout"* "gst"*`) so punctuation never causes FTS5 syntax errors.
/// Returns `None` if the input contains zero alphanumeric tokens (letting the `LIKE` clause handle it).
fn build_fts_match_query(raw: &str) -> Option<String> {
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_alphanumeric())
        .filter(|tok| !tok.is_empty())
        .take(8)
        .map(|tok| format!("\"{}\"*", tok.replace('"', "")))
        .collect();

    if tokens.is_empty() {
        None
    } else {
        Some(tokens.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    fn temp_db_path(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "slate_db_test_{tag}_{}_{}",
            std::process::id(),
            crate::storage::now_epoch_ms()
        ));
        let _ = fs::create_dir_all(&dir);
        dir.join("library.db")
    }

    fn sample_item(id: &str, created_at_ms: u64, expires_at_ms: Option<u64>) -> CaptureItem {
        CaptureItem {
            id: id.to_string(),
            file_name: format!("{id}.png"),
            thumb_path: format!("thumb/{id}.png"),
            image_path: format!("image/{id}.png"),
            has_original: false,
            folder: TEMP_FOLDER_NAME.to_string(),
            note: String::new(),
            tag: String::new(),
            width: 800,
            height: 600,
            mode: CaptureMode::Crop,
            has_blur: false,
            beautify_preset: String::new(),
            annotations_json: None,
            ocr_text: String::new(),
            created_at_ms,
            expires_at_ms,
            updated_at_ms: created_at_ms,
            pixel_revision: 0,
        }
    }

    #[test]
    fn migration_is_idempotent_with_zero_duplicates() {
        let path = temp_db_path("migrate");
        let db = LibraryDb::open(&path).expect("open db");

        let legacy = vec![LegacyTempCaptureItem {
            id: "slate_100_1".to_string(),
            file_name: "slate_100_1.png".to_string(),
            thumb_path: "thumb/slate_100_1.png".to_string(),
            image_path: "image/slate_100_1.png".to_string(),
            width: 640,
            height: 480,
            mode: CaptureMode::Crop,
            created_at_ms: 100,
            expires_at_ms: 999_999,
        }];

        assert_eq!(db.migrate_legacy_items(&legacy).expect("first migrate"), 1);
        assert_eq!(db.migrate_legacy_items(&legacy).expect("second migrate"), 0);
        assert_eq!(db.list_temp_recent(10).expect("list").len(), 1);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn permanent_folders_survive_temp_expiry_and_support_combined_filters() {
        let path = temp_db_path("filters");
        let db = LibraryDb::open(&path).expect("open db");

        db.insert_capture(&sample_item("shot_old_temp", 1_000, Some(2_000)))
            .expect("insert old temp");
        db.insert_capture(&sample_item("shot_perm", 1_500, Some(2_000)))
            .expect("insert perm candidate");
        db.insert_capture(&sample_item("shot_recent", 50_000, Some(90_000)))
            .expect("insert recent");

        // Move shot_perm into a permanent folder with note + tag
        let updated = db
            .update_capture_meta(
                "shot_perm",
                "Checkout screen — Pay Now button overlaps 18% GST total",
                "#bug",
                "QA Round 2",
                50_000,
                Some(604_800_000),
            )
            .expect("update meta");
        assert_eq!(updated.folder, "QA Round 2");
        assert_eq!(updated.tag, "bug");
        assert_eq!(updated.expires_at_ms, None);

        // Run expiry purge at timestamp 10_000: only shot_old_temp expires; shot_perm stays safe!
        let purged = db.delete_expired_temp(10_000).expect("purge");
        assert_eq!(purged.len(), 1);
        assert_eq!(purged[0].file_name, "shot_old_temp.png");

        // Folder summary reflects QA Round 2 with 1 item
        let folders = db.list_folders().expect("list folders");
        assert_eq!(folders.len(), 1);
        assert_eq!(folders[0].name, "QA Round 2");
        assert_eq!(folders[0].count, 1);

        // Search with literal '%' + tag + folder filter
        let found = db
            .query_captures(&CaptureQuery {
                search: Some("18% GST".to_string()),
                folder: Some("qa round 2".to_string()),
                tag: Some("#BUG".to_string()),
                since_ms: Some(1_000),
                limit: Some(20),
            })
            .expect("query");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "shot_perm");

        // Date cutoff excludes shot_perm (created 1_500) and keeps shot_recent (created 50_000)
        let recent_only = db
            .query_captures(&CaptureQuery {
                since_ms: Some(10_000),
                ..Default::default()
            })
            .expect("recent query");
        assert_eq!(recent_only.len(), 1);
        assert_eq!(recent_only[0].id, "shot_recent");

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn fts5_indexes_ocr_text_and_syncs_on_update_and_delete() {
        let path = temp_db_path("fts5_ocr");
        let db = LibraryDb::open(&path).expect("open db");

        db.insert_capture(&sample_item("shot_ocr", 5_000, None))
            .expect("insert");
        db.update_capture_meta(
            "shot_ocr",
            "Checkout screen bug",
            "qa",
            "QA Round 2",
            6_000,
            Some(604_800_000),
        )
        .expect("update meta");
        let with_ocr = db
            .update_capture_ocr_text("shot_ocr", "Invoice INV-9942 Total Rs.4720 Pay Now")
            .expect("update ocr");
        assert!(with_ocr.ocr_text.contains("INV-9942"));

        // Multi-column FTS5 match combining note word ("checkout") + OCR token ("inv")
        let cross_col = db
            .query_captures(&CaptureQuery {
                search: Some("checkout inv".to_string()),
                ..Default::default()
            })
            .expect("fts5 cross-column search");
        assert_eq!(cross_col.len(), 1);
        assert_eq!(cross_col[0].id, "shot_ocr");

        // Punctuation-heavy query must never trigger an FTS5 syntax error
        let punct = db
            .query_captures(&CaptureQuery {
                search: Some("INV-9942 (Total)".to_string()),
                ..Default::default()
            })
            .expect("fts5 punctuation-safe search");
        assert_eq!(punct.len(), 1);

        // FTS5 boolean keywords and symbol-only searches must never error
        for tricky in ["OR", "AND", "NOT", "NEAR", "***", "\"\"\"", "foo:bar -baz"] {
            let _ = db
                .query_captures(&CaptureQuery {
                    search: Some(tricky.to_string()),
                    ..Default::default()
                })
                .unwrap_or_else(|e| panic!("FTS5 query failed on {tricky:?}: {e}"));
        }

        // Optimistic pixel_revision guard must reject mismatched versions and accept matching ones
        let current_rev = with_ocr.pixel_revision;
        assert!(!db
            .update_capture_ocr_text_if_version("shot_ocr", "STALE SECRET", current_rev + 1)
            .expect("mismatched revision check"));
        let still_fresh = db.get_capture("shot_ocr").expect("reload").unwrap();
        assert!(still_fresh.ocr_text.contains("INV-9942"));
        assert!(db
            .update_capture_ocr_text_if_version("shot_ocr", "Café Receipt 4720", current_rev)
            .expect("matching revision check"));
        // Diacritic-insensitive FTS5 search ("cafe" matches "Café")
        let diacritic = db
            .query_captures(&CaptureQuery {
                search: Some("cafe".to_string()),
                ..Default::default()
            })
            .expect("diacritic search");
        assert_eq!(diacritic.len(), 1);

        // Deleting capture removes it cleanly from FTS5 index via trigger
        assert!(db.delete_capture("shot_ocr").expect("delete").is_some());
        let after_del = db
            .query_captures(&CaptureQuery {
                search: Some("Receipt".to_string()),
                ..Default::default()
            })
            .expect("search after delete");
        assert!(after_del.is_empty());

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn upgrades_phase2_schema_idempotently_and_backfills_fts5() {
        let path = temp_db_path("phase2_upgrade");

        // Simulate an existing Phase 2 database without `beautify_preset` or `captures_fts`
        {
            let conn = Connection::open(&path).expect("raw sqlite open");
            conn.execute_batch(
                "
                CREATE TABLE folders (
                    name TEXT PRIMARY KEY COLLATE NOCASE,
                    created_at_ms INTEGER NOT NULL
                );
                CREATE TABLE captures (
                    id TEXT PRIMARY KEY,
                    file_name TEXT NOT NULL,
                    image_path TEXT NOT NULL,
                    original_path TEXT,
                    thumb_path TEXT NOT NULL,
                    folder TEXT NOT NULL DEFAULT 'Temp',
                    note TEXT NOT NULL DEFAULT '',
                    tag TEXT NOT NULL DEFAULT '',
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL,
                    mode TEXT NOT NULL,
                    has_blur INTEGER NOT NULL DEFAULT 0,
                    annotations_json TEXT,
                    created_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER,
                    ocr_text TEXT NOT NULL DEFAULT '',
                    updated_at_ms INTEGER NOT NULL DEFAULT 0
                );
                INSERT INTO captures (
                    id, file_name, image_path, thumb_path, folder, note, tag,
                    width, height, mode, created_at_ms, ocr_text, updated_at_ms
                ) VALUES (
                    'legacy_p2', 'legacy_p2.png', 'image/legacy_p2.png', 'thumb/legacy_p2.png',
                    'QA Round 2', 'Legacy Phase 2 note', 'bug',
                    800, 600, 'crop', 5000, 'Error 502 Bad Gateway', 5000
                );
                ",
            )
            .expect("seed phase 2 schema");
        }

        // First open upgrades schema & rebuilds FTS5 index from existing rows
        let db1 = LibraryDb::open(&path).expect("upgrade open 1");
        let found = db1
            .query_captures(&CaptureQuery {
                search: Some("Gateway".to_string()),
                ..Default::default()
            })
            .expect("fts5 search upgraded row");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].id, "legacy_p2");
        assert_eq!(found[0].beautify_preset, "");
        assert_eq!(found[0].pixel_revision, 0);
        drop(db1);

        // Second open must be 100% idempotent with zero duplicate columns or rows
        let db2 = LibraryDb::open(&path).expect("upgrade open 2");
        let again = db2
            .query_captures(&CaptureQuery {
                search: Some("Legacy Gateway".to_string()),
                ..Default::default()
            })
            .expect("second open search");
        assert_eq!(again.len(), 1);
        assert_eq!(again[0].id, "legacy_p2");
        assert_eq!(again[0].pixel_revision, 0);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn upgrades_phase3_round1_schema_adding_pixel_revision_idempotently() {
        let path = temp_db_path("phase3_r1_upgrade");

        // Simulate a Phase 3 Round 1 DB (has beautify_preset + captures_fts, missing pixel_revision)
        {
            let conn = Connection::open(&path).expect("raw sqlite open");
            conn.execute_batch(
                "
                CREATE TABLE folders (
                    name TEXT PRIMARY KEY COLLATE NOCASE,
                    created_at_ms INTEGER NOT NULL
                );
                CREATE TABLE captures (
                    id TEXT PRIMARY KEY,
                    file_name TEXT NOT NULL,
                    image_path TEXT NOT NULL,
                    original_path TEXT,
                    thumb_path TEXT NOT NULL,
                    folder TEXT NOT NULL DEFAULT 'Temp',
                    note TEXT NOT NULL DEFAULT '',
                    tag TEXT NOT NULL DEFAULT '',
                    width INTEGER NOT NULL,
                    height INTEGER NOT NULL,
                    mode TEXT NOT NULL,
                    has_blur INTEGER NOT NULL DEFAULT 0,
                    beautify_preset TEXT NOT NULL DEFAULT '',
                    annotations_json TEXT,
                    created_at_ms INTEGER NOT NULL,
                    expires_at_ms INTEGER,
                    ocr_text TEXT NOT NULL DEFAULT '',
                    updated_at_ms INTEGER NOT NULL DEFAULT 0
                );
                CREATE VIRTUAL TABLE captures_fts USING fts5(
                    note, tag, folder, ocr_text,
                    content='captures', content_rowid='rowid',
                    tokenize='unicode61 remove_diacritics 2'
                );
                INSERT INTO captures (
                    id, file_name, image_path, thumb_path, folder, note, tag,
                    width, height, mode, beautify_preset, created_at_ms, ocr_text, updated_at_ms
                ) VALUES (
                    'legacy_p3r1', 'legacy_p3r1.png', 'image/legacy_p3r1.png', 'thumb/legacy_p3r1.png',
                    'QA Round 2', 'Beautified card', 'ui',
                    900, 600, 'crop', 'ocean', 8000, 'Receipt R-101', 8000
                );
                INSERT INTO captures_fts(captures_fts) VALUES('rebuild');
                ",
            )
            .expect("seed phase 3 round 1 schema");
        }

        let db1 = LibraryDb::open(&path).expect("upgrade p3r1 open 1");
        let loaded = db1.get_capture("legacy_p3r1").expect("get").unwrap();
        assert_eq!(loaded.beautify_preset, "ocean");
        assert_eq!(loaded.pixel_revision, 0);
        drop(db1);

        let db2 = LibraryDb::open(&path).expect("upgrade p3r1 open 2");
        let loaded2 = db2.get_capture("legacy_p3r1").expect("get 2").unwrap();
        assert_eq!(loaded2.pixel_revision, 0);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn ocr_revision_decoupled_from_metadata_and_beautify_but_guards_redactions() {
        let path = temp_db_path("ocr_pixel_rev");
        let db = LibraryDb::open(&path).expect("open db");

        // Case 1 (Note-card quick metadata save): capture created at pixel_revision = 0,
        // user immediately saves note/tag/folder (bumping updated_at_ms), then initial background OCR lands.
        let initial = sample_item("shot_meta_race", 10_000, Some(500_000));
        db.insert_capture(&initial).expect("insert meta race");
        let after_meta = db
            .update_capture_meta(
                "shot_meta_race",
                "Checkout GST overlap",
                "bug",
                "QA Round 2",
                10_080,
                Some(604_800_000),
            )
            .expect("save metadata");
        assert!(after_meta.updated_at_ms > initial.updated_at_ms);
        assert_eq!(after_meta.pixel_revision, initial.pixel_revision);

        assert!(
            db.update_capture_ocr_text_if_version(
                "shot_meta_race",
                "Invoice INV-8821 Payable Now",
                initial.pixel_revision
            )
            .expect("background OCR after meta save"),
            "metadata save must NOT cause initial background OCR write to be dropped"
        );
        let found_fts = db
            .query_captures(&CaptureQuery {
                search: Some("INV-8821".to_string()),
                ..Default::default()
            })
            .expect("fts5 search after meta race");
        assert_eq!(found_fts.len(), 1);
        assert_eq!(found_fts[0].id, "shot_meta_race");

        // Case 2 (Manual blur on a Beautified capture):
        // Initial unblurred capture has secret in OCR -> user blurs (bumps pixel_revision 0 -> 1)
        // -> frontend immediately re-applies Beautify (bumps updated_at_ms, keeps pixel_revision = 1)
        // -> stale pre-blur OCR (rev 0) MUST be rejected, while scrubbed post-blur OCR (rev 1) MUST succeed!
        let secret_item = sample_item("shot_blur_beautify", 20_000, None);
        db.insert_capture(&secret_item).expect("insert secret item");
        db.update_capture_ocr_text("shot_blur_beautify", "SECRET_TOKEN_999 Public Header")
            .expect("seed initial ocr");

        let after_blur = db
            .update_capture_visual_state(
                "shot_blur_beautify",
                true,
                true,
                "",
                800,
                600,
                None,
                20_100,
                true,
            )
            .expect("apply blur");
        assert_eq!(after_blur.pixel_revision, 1);
        assert_eq!(after_blur.ocr_text, "");

        // Beautify apply & remove bump updated_at_ms for cache busting, NOT pixel_revision
        let after_beautify = db
            .update_capture_visual_state(
                "shot_blur_beautify",
                true,
                true,
                "ocean",
                920,
                720,
                None,
                20_150,
                false,
            )
            .expect("re-apply beautify");
        assert!(after_beautify.updated_at_ms > after_blur.updated_at_ms);
        assert_eq!(after_beautify.pixel_revision, 1);

        // Stale pre-blur OCR (rev 0) must NEVER resurrect the secret
        assert!(
            !db.update_capture_ocr_text_if_version(
                "shot_blur_beautify",
                "SECRET_TOKEN_999 Public Header",
                0
            )
            .expect("stale pre-blur write"),
            "stale pre-blur OCR write must be rejected"
        );

        // Scrubbed post-blur OCR (rev 1) MUST land even though Beautify bumped updated_at_ms
        assert!(
            db.update_capture_ocr_text_if_version(
                "shot_blur_beautify",
                "Public Header",
                after_blur.pixel_revision
            )
            .expect("post-blur write after beautify"),
            "post-blur OCR write must succeed after Beautify bumped updated_at_ms"
        );

        let secret_hits = db
            .query_captures(&CaptureQuery {
                search: Some("SECRET_TOKEN_999".to_string()),
                ..Default::default()
            })
            .expect("search scrubbed secret");
        assert!(secret_hits.is_empty(), "scrubbed secret must never remain in FTS5");

        let safe_hits = db
            .query_captures(&CaptureQuery {
                search: Some("Public Header".to_string()),
                ..Default::default()
            })
            .expect("search safe text");
        assert_eq!(safe_hits.len(), 1);
        assert_eq!(safe_hits[0].id, "shot_blur_beautify");

        // Removing Beautify must also preserve pixel_revision and scrubbed ocr_text
        let after_unbeautify = db
            .update_capture_visual_state(
                "shot_blur_beautify",
                true,
                true,
                "",
                800,
                600,
                None,
                20_200,
                false,
            )
            .expect("remove beautify");
        assert_eq!(after_unbeautify.pixel_revision, 1);
        assert_eq!(after_unbeautify.ocr_text, "Public Header");

        // Restoring original unblurred pixels bumps pixel_revision (1 -> 2) so old blurred OCR (rev 1) cannot overwrite
        let after_restore = db
            .update_capture_visual_state(
                "shot_blur_beautify",
                true,
                false,
                "",
                800,
                600,
                None,
                20_300,
                true,
            )
            .expect("restore original");
        assert_eq!(after_restore.pixel_revision, 2);
        assert!(
            !db.update_capture_ocr_text_if_version("shot_blur_beautify", "Public Header", 1)
                .expect("stale blurred ocr after restore")
        );
        assert!(
            db.update_capture_ocr_text_if_version(
                "shot_blur_beautify",
                "Restored Original Text",
                after_restore.pixel_revision
            )
            .expect("fresh restored ocr")
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn persists_settings_and_recalculates_temp_expiry_without_touching_permanent_folders() {
        let path = temp_db_path("settings_roundtrip");
        let db = LibraryDb::open(&path).expect("open db");

        // Fresh DB returns safe defaults
        let defaults = db.load_settings().expect("load defaults");
        assert_eq!(defaults, AppSettings::default());

        let custom = AppSettings {
            capture_hotkey: "Alt+Shift+S".to_string(),
            toggle_shelf_hotkey: Some("Ctrl+Shift+Space".to_string()),
            dock_edge: DockEdge::Bottom,
            temp_expiry: TempExpiry::Hours24,
            start_at_login: true,
            glass_opacity: 76,
        };
        db.save_settings(&custom).expect("save custom settings");
        let reloaded = db.load_settings().expect("reload settings");
        assert_eq!(reloaded, custom);

        // Seed 1 Temp shot (created 10_000) and 1 Permanent folder shot (expires_at_ms = None)
        db.insert_capture(&sample_item("temp_shot", 10_000, Some(10_000 + 604_800_000)))
            .expect("insert temp");
        db.insert_capture(&sample_item("perm_shot", 10_000, Some(10_000 + 604_800_000)))
            .expect("insert perm");
        db.update_capture_meta("perm_shot", "Keep", "ui", "UI Refs", 12_000, Some(604_800_000))
            .expect("move perm");

        // Switch Temp expiry to Never -> clears Temp expiry, leaves permanent folder untouched
        db.recalculate_temp_expiry(None, 20_000, 300_000)
            .expect("set never");
        assert_eq!(
            db.get_capture("temp_shot").unwrap().unwrap().expires_at_ms,
            None
        );
        assert_eq!(
            db.get_capture("perm_shot").unwrap().unwrap().expires_at_ms,
            None
        );

        // Switch Temp expiry to 24h on an already-old Temp shot -> respects grace floor
        db.recalculate_temp_expiry(Some(86_400_000), 200_000_000, 300_000)
            .expect("set 24h");
        assert_eq!(
            db.get_capture("temp_shot").unwrap().unwrap().expires_at_ms,
            Some(200_300_000)
        );
        assert_eq!(
            db.get_capture("perm_shot").unwrap().unwrap().expires_at_ms,
            None
        );

        // Moving back to Temp under Never keeps expires_at_ms = None
        let back_to_temp = db
            .update_capture_meta("perm_shot", "Keep", "ui", "Temp", 250_000, None)
            .expect("move back to temp under never");
        assert_eq!(back_to_temp.folder, TEMP_FOLDER_NAME);
        assert_eq!(back_to_temp.expires_at_ms, None);

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn list_temp_all_and_bulk_move_delete_are_atomic_and_clear_expiry() {
        let path = temp_db_path("bulk_ops");
        let db = LibraryDb::open(&path).expect("open db");

        // Insert 9 Temp captures (exceeding the legacy 6-card cap)
        for i in 1..=9u64 {
            db.insert_capture(&sample_item(
                &format!("shot_{i}"),
                i * 1_000,
                Some(i * 1_000 + 5_000),
            ))
            .expect("insert temp shot");
        }

        let all_temp = db.list_temp_all().expect("list all temp");
        assert_eq!(all_temp.len(), 9);
        assert_eq!(all_temp[0].id, "shot_9");
        assert_eq!(all_temp[8].id, "shot_1");

        // Reject moving to reserved "Temp" folder without mutating rows
        assert!(db
            .bulk_move_captures(&["shot_1".to_string()], "Temp", 20_000)
            .is_err());

        // Atomically move 4 shots (with duplicate ID deduplicated) into a new permanent folder
        let move_res = db
            .bulk_move_captures(
                &[
                    "shot_1".to_string(),
                    "shot_2".to_string(),
                    "shot_2".to_string(),
                    "shot_3".to_string(),
                    "shot_4".to_string(),
                ],
                "QA Round 3",
                25_000,
            )
            .expect("bulk move");
        assert_eq!(move_res.folder, "QA Round 3");
        assert_eq!(move_res.moved_count, 4);

        // Moved rows have expires_at_ms cleared and survive expiry purge; remaining 5 stay in Temp
        let remaining_temp = db.list_temp_all().expect("remaining temp");
        assert_eq!(remaining_temp.len(), 5);

        for id in ["shot_1", "shot_2", "shot_3", "shot_4"] {
            let row = db.get_capture(id).expect("get moved").unwrap();
            assert_eq!(row.folder, "QA Round 3");
            assert_eq!(row.expires_at_ms, None);
        }

        // FTS5 trigger updated folder column so searching "Round 3" matches all 4 moved items
        let fts_hits = db
            .query_captures(&CaptureQuery {
                search: Some("Round 3".to_string()),
                ..Default::default()
            })
            .expect("fts5 folder search");
        assert_eq!(fts_hits.len(), 4);

        // Bulk delete 2 remaining Temp items atomically
        let deleted = db
            .bulk_delete_captures(&[
                "shot_5".to_string(),
                "shot_6".to_string(),
                "missing_id".to_string(),
            ])
            .expect("bulk delete");
        assert_eq!(deleted.len(), 2);
        assert_eq!(db.list_temp_all().expect("after bulk delete").len(), 3);

        // Expiry far in the future clears only the 3 remaining Temp rows; permanent QA Round 3 survives
        let purged = db.delete_expired_temp(999_999).expect("purge expired");
        assert_eq!(purged.len(), 3);
        assert_eq!(
            db.list_captures_in_folder("QA Round 3")
                .expect("permanent survives")
                .len(),
            4
        );

        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
