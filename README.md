<div align="center">

<img src="src-tauri/icons/128x128.png" alt="Slate" width="68" height="68" />

# Slate

**Minimalist, 100% offline desktop screenshot studio.**  
Lightshot speed. Zero cloud leaks. Zero Desktop clutter. ~6 MB native binary.

[![License: MIT](https://img.shields.io/badge/License-MIT-white.svg?style=flat-square&labelColor=111318)](LICENSE)
[![Built with Rust & Tauri 2](https://img.shields.io/badge/Rust_+_Tauri_2-~6_MB-white.svg?style=flat-square&labelColor=111318)](src-tauri/Cargo.toml)
[![Offline Guarantee](https://img.shields.io/badge/Network-0_Bytes_Uploaded-10b981.svg?style=flat-square&labelColor=111318)](SECURITY.md)

<br />

![Slate Demo — Smoked-black shelf, Lightshot-style crop & Auto-Blur, compact Note Card, 1-click Share, and SQLite OCR search](docs/demo.gif)

</div>

---

## Why Slate?

- **Fast like Lightshot, strictly local:** Freeze any monitor with `PrtScn`, resize your crop box *after* dragging, add movable vector markup or 1-click Auto-Blur, and copy — with **zero** `prnt.sc` uploads, zero accounts, and zero reverse-image-search buttons.
- **Zero Desktop PNG clutter:** Never dumps `Screenshot_2026-…png` onto your Desktop. Captures stay privately in local app data paired with SQLite (`library.db`) — **Temp** auto-cleans on your schedule (`24h` / `7d` / `30d` / `Never`), while permanent **Folders** never expire.
- **Native Rust footprint:** Built with Rust, Tauri 2, React, and local SQLite (~6 MB stripped Windows binary instead of a 150 MB Electron runtime).

---

## Features

- **Curved Translucent Smoked-Black Shelf:** Docked flush at **Top Edge** by default (switchable to **Bottom Edge** in Settings, clearing the Windows Taskbar, macOS Menu Bar, and Dock). Features a smoothly scrollable Temp strip (`Temp (N)` with wheel scroll and subtle `‹` / `›` arrows), an expandable `All (N)` 6-column Temp grid that keeps `[ Crop | Window | Full ]` seamlessly attached, inline bulk organize (`Move to folder?` + `Ctrl/Shift+Click` Multi-Select to move or delete in one atomic SQLite transaction), `Temp · Folders`, and `Settings · Hide`.
- **Adjustable Crop & Movable Inline Markup:** Multi-monitor HiDPI frozen capture (`xcap`), live `W × H px` readout, Window hover detection, and a whisper-thin inline toolbar (`Select`, `Pen`, `Line`, `Arrow`, `Box`, `Highlighter`, `Text`, `Step Badges 1,2,3`, `Blur`, `Auto-Blur`, `Color`, `Undo/Redo`). Unlike bitmap-only tools, every stroke stays movable and editable until you commit.
- **Offline OCR & 1-Click Auto-Blur:** On-device OS OCR (`Windows.Media.Ocr` on Windows 10/11, Apple Vision on macOS, local `tesseract` on Linux) powers **Copy Text**, FTS5 full-text search *inside* screenshots, and **1-click Auto-Blur** across 12 secret/PII categories (API keys, JWTs, `Bearer` tokens, emails, passwords/OTPs, Luhn-validated cards, phone numbers, SSN, PAN, Aadhaar).
- **Compact Vertical Note Card (`336px`, Zero Bloat):** Click any card to inspect the screenshot (hover-only `Auto`, `Blur`, `Reset`, `Text`, `Pin`, `Copy`, and non-destructive `Beautify`), jot a single note saved in SQLite alongside the image, pick a Folder or optional `+ Tag`, and share — no priority badges, separate Title fields, or form clutter.
- **Private Sharing & Exports:**
  - **1-Click Share:** Dynamically merges screenshot + saved note + timestamp into one clean smoked-black PNG on your clipboard (paste into WhatsApp, Slack, Teams, Jira, GitHub, email).
  - **Direct Drag-and-Drop:** Drag any thumbnail straight off the shelf into browsers, chats, or issue trackers.
  - **Native OS Share Sheet:** Windows 11 Share flyout and macOS AirDrop / Share picker.
  - **QA Reports & Disk Export:** Export a single card or an entire Folder to a pure-Rust **PDF Report** or an organized OS folder (`PNGs + notes.md`).
- **Pin-on-Top & Minimal Settings:** Float any screenshot above other windows with scroll-zoom (`45%–240%`) and opacity cycling (`100% / 78% / 48%`). Configure Capture & Shelf hotkeys, Top/Bottom Edge docking, Temp auto-clean, Glass opacity (`60%–96%`), native Start at Login, and a quiet `Quit Slate` action inside Settings (alongside the system tray menu).

---

## 100% Offline Privacy Guarantee

Slate uploads **0 bytes** — ever.

| Layer | Enforcement |
| ----- | ----------- |
| **Rust Core** | Zero HTTP/network client crates in [`src-tauri/Cargo.toml`](src-tauri/Cargo.toml); zero telemetry, crash reporters, or background update checks. |
| **CI Gate** | Every push/PR runs a static scan in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) that fails on any outbound network API (`reqwest`, `ureq`, `fetch(`, `axios`, `WebSocket`, `prnt.sc`, etc.). |
| **WebView CSP** | Production [`tauri.conf.json`](src-tauri/tauri.conf.json) restricts `connect-src` strictly to `'self' ipc: http://ipc.localhost`. |
| **Local Asset Protocol** | Serves thumbnails & bitmaps in-process via `slate://` (no open TCP port) with strict ASCII ID validation (`is_safe_id`). |

Read the full privacy and security architecture in [`SECURITY.md`](SECURITY.md).

---

## Download (`v1.0.0`)

Prebuilt installers are published on the [GitHub Releases](https://github.com/kruturaj-20/slate/releases/latest) page:

| Platform | Installer | Notes |
| -------- | --------- | ----- |
| **Windows 10/11 (x64)** | `.exe` (NSIS) · `.msi` · portable `.exe` | Requires WebView2 (pre-installed on Windows 11) |
| **macOS (Apple Silicon & Intel)** | `.dmg` (`aarch64` / `x64`) | Built-in Apple Vision offline OCR |
| **Linux (x64)** | `.AppImage` · `.deb` | Optional `tesseract-ocr` for offline OCR |

> **First-run note for unsigned open-source binaries:** Because `v1.0.0` community builds are not code-signed with paid certificates yet, Windows SmartScreen may show *"Windows protected your PC"* (**More info → Run anyway**) and macOS Gatekeeper may require `xattr -cr /Applications/Slate.app` once after dragging Slate to Applications. You can also inspect the source and build locally in ~2 minutes below.

---

## Keyboard Shortcuts

| Context | Shortcut | Action |
| ------- | -------- | ------ |
| **Global** | `PrtScn` *(fallback `Alt+Shift+S`)* | Freeze screens & start Crop capture *(customizable in Settings)* |
| **Global** | *(Optional in Settings)* | Toggle Slate shelf visibility |
| **Overlay** | `V` `P` `L` `A` `R` `H` `T` `S` `B` | Select · Pen · Line · Arrow · Box · Highlight · Text · Step (`1,2,3`) · Blur |
| **Overlay** | `X` | 1-click Auto-Blur secrets & PII offline |
| **Overlay** | `Ctrl+Z` / `Ctrl+Shift+Z` *(or `Ctrl+Y`)* | Undo / Redo markup |
| **Overlay** | `Arrow` / `Shift+Arrow` | Nudge crop selection or selected markup (`1px` / `10px`) |
| **Overlay** | `Delete` / `Backspace` | Delete selected markup object |
| **Overlay** | `Ctrl+C` or `Enter` | Copy to clipboard & save to Temp |
| **Overlay** | `Ctrl+S` | Save to Temp |
| **Overlay** | `N` | Save & open compact Note Card |
| **Overlay** | `I` | Save & Pin floating on top |
| **Note Card** | `Ctrl+Enter` *(or `Cmd+Enter`)* | Save note, folder & tag |
| **Pinned Window** | `Scroll` / `Esc` | Zoom (`45%–240%`) / Close pinned window |

---

## Local Data Locations

Slate stores `library.db` and private PNGs strictly inside your OS user-private app-data directory:

- **Windows:** `%LOCALAPPDATA%\com.kruturaj.slate\`
- **macOS:** `~/Library/Application Support/com.kruturaj.slate/`
- **Linux:** `~/.local/share/com.kruturaj.slate/`

---

## Build from Source

Requires **Rust stable**, **Node.js 22+**, **pnpm 10+**, and platform Tauri 2 prerequisites (see [`CONTRIBUTING.md`](CONTRIBUTING.md) for the exact Linux `apt` list).

```bash
git clone https://github.com/kruturaj-20/slate.git
cd slate
pnpm install

# Run in development mode
pnpm tauri dev

# Run tests & build standalone release binary
cargo test --manifest-path src-tauri/Cargo.toml --lib
pnpm tauri build --no-bundle
```

---

## Contributing & License

- Contributions that respect Slate's **0-bytes-uploaded** and **zero-bloat UI** principles are welcome — see [`CONTRIBUTING.md`](CONTRIBUTING.md).
- Release history lives in [`CHANGELOG.md`](CHANGELOG.md).
- Licensed under the [MIT License](LICENSE).
