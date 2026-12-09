# Security & Privacy Policy

Slate is engineered from the ground up as a **100% offline desktop screenshot studio**. Screenshots frequently contain passwords, API keys, financial data, internal dashboards, and personal messages — Slate is designed so **0 bytes are ever uploaded** anywhere.

---

## Supported Versions

| Version | Supported |
| ------- | --------- |
| `1.0.x` | Yes       |
| `< 1.0` | No        |

---

## The 0-Bytes-Uploaded Guarantee

Every layer of Slate enforces strict offline execution:

1. **Zero Network Client Crates in Rust:**
   [`src-tauri/Cargo.toml`](src-tauri/Cargo.toml) contains no HTTP or networking client crates (`reqwest`, `ureq`, `hyper::Client`, `surf`, telemetry SDKs, crash reporters, or background update checkers).
2. **Automated CI Offline Gate:**
   Every push and pull request runs a static verification step in [`.github/workflows/ci.yml`](.github/workflows/ci.yml) that fails the build if any outbound network or cloud-upload API (`reqwest`, `ureq`, `hyper::Client`, `surf::`, `prnt.sc`, `fetch(`, `axios`, `XMLHttpRequest`, `WebSocket`) appears under `src/` or `src-tauri/src/`.
3. **WebView Content Security Policy (CSP):**
   [`src-tauri/tauri.conf.json`](src-tauri/tauri.conf.json) enforces a production CSP with `connect-src 'self' ipc: http://ipc.localhost` and `default-src 'self'`, blocking outbound internet requests at the WebView engine layer (`WebView2`, `WKWebView`, `WebKitGTK`).
4. **No Accounts, No Cloud Links, No Reverse Image Search:**
   Slate never creates share links, never uploads to `prnt.sc` or third-party hosts, and never embeds social/search buttons inside the capture toolbar.

---

## Local Storage, Protocol & Capability Isolation

- **Private OS App-Data Directory (Zero Desktop Clutter):**
  Captures and metadata stay inside your OS user-private application data folder:
  - **Windows:** `%LOCALAPPDATA%\com.kruturaj.slate\`
  - **macOS:** `~/Library/Application Support/com.kruturaj.slate/`
  - **Linux:** `~/.local/share/com.kruturaj.slate/`
- **In-Process Custom URI Protocol (No Open Ports):**
  Thumbnails, images, and frozen capture bitmaps stream over Tauri's in-process `slate://` URI handler ([`src-tauri/src/protocol.rs`](src-tauri/src/protocol.rs)). Slate never binds a localhost TCP socket. All asset IDs pass strict ASCII validation (`is_safe_id` in [`src-tauri/src/storage.rs`](src-tauri/src/storage.rs)) to block path traversal (`../`, separators, or drive prefixes).
- **Minimal Tauri 2 Capability Surface:**
  [`src-tauri/capabilities/default.json`](src-tauri/capabilities/default.json) scopes frontend permissions strictly to `main`, `overlay-*`, and `pin-*` windows with only window visibility, focus, close, and drag permissions — no shell, arbitrary filesystem, or HTTP frontend plugins are enabled.
- **Local SQLite (`library.db`):**
  Metadata and FTS5 search indexes use bundled SQLite in WAL mode with parameterized queries throughout [`src-tauri/src/db.rs`](src-tauri/src/db.rs).

---

## Transparency on Local OS Integrations

- **Offline OCR (`src-tauri/src/ocr.rs`):**
  Runs strictly on-device via `Windows.Media.Ocr` (Windows 10/11), Apple Vision `VNRecognizeTextRequest` (macOS), or a local `tesseract` binary (Linux). No model files or image payloads are sent over the network.
- **1-Click Auto-Blur (`src-tauri/src/redact.rs`):**
  Runs local compiled regexes and Luhn validation against offline OCR word boxes across 12 secret/PII categories (emails, provider API keys, JWTs, `Bearer` tokens, URL credentials, key-value passwords/OTPs/CVVs, payment cards, phone numbers, SSNs, PAN, and Aadhaar).
  > **Note on Original Backups:** To support non-destructive **Reset** in the Note Card, Slate keeps an untouched copy in `captures/originals/` locally until the capture is deleted or expires from Temp. When you copy, drag, export, or share a blurred screenshot, only the **redacted** image is exported — never the backup.
- **Native OS Share Sheet (`src-tauri/src/share_sheet.rs`):**
  Only invoked when you explicitly choose **Windows Share…** / **AirDrop & Share…**, handing a local PNG file to the operating system's native share dialog.
- **Start at Login (`src-tauri/src/autostart.rs`):**
  Off by default. When toggled on in Settings, registers only a standard per-user entry (`HKCU\...\Run` on Windows, `~/Library/LaunchAgents/` on macOS, or `$XDG_CONFIG_HOME/autostart/` on Linux) and removes it cleanly when toggled off.

---

## Reporting a Vulnerability

If you discover a security or privacy issue (especially anything that could leak screenshot data, bypass path validation, or allow unintended network/IPC access):

1. **Please do not open a public GitHub issue.**
2. Report it privately using GitHub Security Advisories:
   `https://github.com/kruturaj-20/slate/security/advisories/new`
3. Include the Slate version, operating system, reproduction steps, and (if applicable) a minimal proof of concept.

You can expect an initial acknowledgment within **72 hours** and coordinated disclosure once a fix is verified.
