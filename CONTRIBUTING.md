# Contributing to Slate

Thank you for your interest in contributing to **Slate**. Slate is intentionally tiny, fast, and calm — please read these core principles before opening a pull request.

---

## Non-Negotiable Principles

1. **100% Offline (0 Bytes Uploaded):**
   Never introduce HTTP clients, analytics, telemetry, update pings, cloud uploads, or remote web fonts/assets. CI enforces this automatically on every PR.
2. **Zero-Bloat Minimalist UI:**
   Keep the shelf, inline markup toolbar, Note Card (`336px`), and Settings Card (`336px`) razor-clean. Do **not** add priority badges, separate Title inputs, Bug Format switches, permanent preview toolbars, or unnecessary modal wizards.
3. **Native Footprint Discipline:**
   Prefer lightweight Rust/OS-native implementations over heavy dependencies so the release binary stays compact (~6 MB stripped on Windows).
4. **Zero Desktop Clutter:**
   All internal captures and SQLite data stay inside OS `app_local_data_dir`. Only write outside app data when the user explicitly exports (PDF or Folder to Disk).

---

## Prerequisites

- **Rust stable** (`rustup` — edition `2021`)
- **Node.js 22+** and **pnpm 10+**

### Platform Native Toolchains

- **Windows 10/11:** Visual Studio Build Tools (`Desktop development with C++`) and Microsoft Edge WebView2 Runtime (pre-installed on Windows 11).
- **macOS:** Xcode Command Line Tools (`xcode-select --install`).
- **Linux (Ubuntu 24.04+ / Debian with PipeWire ≥ 0.3.65):**
  ```bash
  sudo apt-get update
  sudo apt-get install -y \
    libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev patchelf \
    libxdo-dev libssl-dev xdg-utils pkg-config libclang-dev \
    libxcb1-dev libxcb-randr0-dev libxrandr-dev libdbus-1-dev \
    libpipewire-0.3-dev libwayland-dev libegl-dev libgbm-dev libdrm-dev
  ```
  *(Optional for offline Linux OCR: `sudo apt-get install -y tesseract-ocr`.)*

---

## Local Development

```bash
# Install frontend dependencies
pnpm install

# Launch Slate in development mode (Vite HMR + Rust Tauri runtime)
pnpm tauri dev
```

### Verification Commands (Run Before Opening a PR)

```bash
# 1. TypeScript check & production frontend bundle
pnpm build

# 2. Rust unit tests
cargo test --manifest-path src-tauri/Cargo.toml --lib

# 3. Check all Rust targets (zero warnings)
cargo check --manifest-path src-tauri/Cargo.toml --all-targets

# 4. Verify 100% offline guarantee (must output zero matches)
grep -rnE '(\breqwest\b|\bureq\b|hyper::Client|surf::|prnt\.sc|\bfetch\(|\baxios\b|XMLHttpRequest|WebSocket)' src/ src-tauri/src/
```

To build a standalone native release binary without installers:

```bash
pnpm tauri build --no-bundle
```

---

## Codebase Map

| Path | Responsibility |
| ---- | -------------- |
| `src/components/ShelfApp.tsx` | Curved smoked-black shelf (Top/Bottom Edge), scrollable / `All (N)` Temp thumbnails, bulk organize, `[ Crop \| Window \| Full ]` tab |
| `src/components/OverlayApp.tsx` | Frozen multi-monitor capture overlay, adjustable crop box, movable inline markup toolbar |
| `src/components/NoteCard.tsx` | Compact `336px` vertical Note Card (hover preview actions, single note box, Folder/Tag/Share) |
| `src/components/FoldersPanel.tsx` | Local SQLite folder browser with FTS5 search + date/folder/tag filters + PDF/Disk export |
| `src/components/PinApp.tsx` | Floating always-on-top pinned reference screenshot window (scroll zoom + opacity cycling) |
| `src/components/SettingsCard.tsx` | Compact `336px` Settings card (hotkeys, dock edge, Temp expiry, glass opacity, Start at Login) |
| `src/lib/` | Tauri IPC client (`tauri.ts`), vector markup renderer (`annotations.ts`), combined Share PNG (`shareCard.ts`), Beautify (`beautify.ts`) |
| `src-tauri/src/` | Native Rust core: `capture.rs`, `window.rs`, `hotkey.rs`, `storage.rs`, `db.rs`, `protocol.rs`, `clipboard.rs`, `drag_out.rs`, `ocr.rs`, `redact.rs`, `pdf_export.rs`, `export.rs`, `share_sheet.rs`, `settings.rs`, `autostart.rs`, `single_instance.rs`, `tray.rs` |
| `src-tauri/capabilities/` | Scoped Tauri 2 window permission ACLs |

---

## Pull Request Checklist

- [ ] Matches Slate's 100% offline and zero-bloat UI principles.
- [ ] `pnpm build`, `cargo test --lib`, and `cargo check --all-targets` pass with zero warnings.
- [ ] New Rust logic includes focused unit tests (isolated via temporary directories / test keys — never mutating user data).
- [ ] Offline static audit reports zero matches.
- [ ] `Cargo.lock` and `pnpm-lock.yaml` stay clean and minimal (no unneeded dependencies).
