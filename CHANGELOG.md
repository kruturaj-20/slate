# Changelog

All notable changes to **Slate** will be documented in this file.

## [1.0.0] - 2026-12-09

Initial open-source release of **Slate** — a minimalist, 100% offline desktop screenshot studio (~6 MB native Rust + Tauri 2 binary).

### Added
- **Curved Translucent Smoked-Black Shelf:** Docked flush at Top Edge by default (switchable to Bottom Edge in Settings via `Monitor::work_area()`), featuring a smoothly scrollable Temp strip (`Temp (N)` with wheel scroll and subtle `‹` / `›` arrows), an expandable `All (N)` 6-column Temp grid keeping `[ Crop | Window | Full ]` seamlessly attached, `Temp · Folders`, `Settings · Hide`, and collapse-to-tab mode.
- **Fast Lightshot-Style Capture & Movable Inline Markup:** Global hotkey (`PrtScn` with `Alt+Shift+S` fallback, customizable) freezes multi-monitor displays for adjustable crop selection with live `W × H px` readout, Window hover capture, Full-screen capture, and a whisper-thin inline toolbar (`Select`, `Pen`, `Line`, `Arrow`, `Box`, `Highlighter`, `Text`, `Step Badges 1,2,3`, `Blur`, `Auto-Blur`, `Color`, `Undo/Redo`, `Copy`, `Save`, `Note`, `Pin`, `Cancel`).
- **Two-Tier Local Space (Zero Desktop Clutter):** Stores PNGs privately inside OS `app_local_data_dir` paired with WAL-mode local SQLite (`library.db` + FTS5 full-text search). Temp auto-cleans on configurable retention (`24h` / `7d` / `30d` / `Never`), includes a quiet inline `Move to folder?` prompt and `Ctrl/Shift+Click` Multi-Select bar for atomic bulk Move (clearing expiry) or Delete, while permanent custom Folders never expire and support instant search + date/folder/tag filters.
- **Compact Vertical Note Card (`336px`) & Private Sharing:** Hover-only preview actions (`Auto`, `Blur`, `Reset`, `Text`, `Pin`, `Copy`, plus non-destructive `Beautify`), one clean note box, and a single bottom action row (`Folder · + Tag · Save · Share`). Share anywhere via 1-click Combined PNG on clipboard, native OS Drag-and-Drop directly from the shelf, or the Native OS Share Sheet (Windows 11 Share / macOS AirDrop).
- **Offline OCR, 1-Click Auto-Blur & Exports:** On-device OS OCR (`Windows.Media.Ocr`, Apple Vision, Linux `tesseract`) powers `Copy Text`, FTS5 search inside screenshots, and 1-click Auto-Blur across 12 secret/PII patterns. Export single cards or whole folders to pure-Rust QA Report PDFs or organized OS disk folders (`PNGs + notes.md`).
- **Pin-on-Top & Minimal Settings:** Float any capture above other windows with scroll-zoom and opacity cycling; configure Capture & Shelf hotkeys, Dock Edge, Temp auto-clean, Glass opacity (`60%–96%`), OS-native Start at Login, and exit cleanly via a quiet `Quit Slate` control inside Settings (or from the system tray).
- **Security & Packaging:** Strict 0-bytes-uploaded CI audit gate, WebView offline Content Security Policy (`csp`), Windows single-instance named-mutex guard, and automated GitHub Actions builds for Windows (`.exe`/`.msi`), macOS Apple Silicon & Intel (`.dmg`), and Linux (`.AppImage`/`.deb`).
