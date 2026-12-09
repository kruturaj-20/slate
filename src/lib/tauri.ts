import { invoke, isTauri } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

export type CaptureMode = "crop" | "window" | "full";
export type DockEdge = "top" | "bottom";
export type TempExpiry = "24h" | "7d" | "30d" | "never";

export interface AppSettings {
  captureHotkey: string;
  toggleShelfHotkey: string | null;
  dockEdge: DockEdge;
  tempExpiry: TempExpiry;
  startAtLogin: boolean;
  glassOpacity: number;
}

export interface RuntimeInfo {
  appName: string;
  activeHotkey: string;
  usedFallback: boolean;
  toggleShelfHotkey: string | null;
  dockEdge: DockEdge;
  platform: string;
  collapsed: boolean;
}

export interface SettingsUpdateResult {
  settings: AppSettings;
  runtime: RuntimeInfo;
}

export interface CaptureItem {
  id: string;
  fileName: string;
  thumbPath: string;
  imagePath: string;
  hasOriginal: boolean;
  folder: string;
  note: string;
  tag: string;
  width: number;
  height: number;
  mode: CaptureMode;
  hasBlur: boolean;
  beautifyPreset: string;
  annotationsJson: string | null;
  ocrText: string;
  createdAtMs: number;
  expiresAtMs: number | null;
  updatedAtMs: number;
  pixelRevision?: number;
}

export interface OcrCopyResult {
  text: string;
  copied: boolean;
  charCount: number;
}

export interface RedactionRect {
  x: number;
  y: number;
  width: number;
  height: number;
  kind: string;
}

export interface RedactionPlan {
  rects: RedactionRect[];
  matchedKinds: string[];
}

export interface AutoBlurResult {
  item: CaptureItem;
  redactedCount: number;
  matchedKinds: string[];
  reapplyBeautifyPreset?: string | null;
}

export interface PdfExportResult {
  filePath: string;
  pageEntries: number;
}

export interface FolderExportResult {
  exportDir: string;
  fileCount: number;
  folderName: string;
}

export interface FolderSummary {
  name: string;
  count: number;
  coverThumbPath: string | null;
  coverUpdatedAtMs: number | null;
  latestCreatedAtMs: number;
}

export interface BulkMoveResult {
  folder: string;
  movedCount: number;
}

export interface CaptureQuery {
  search?: string;
  folder?: string;
  tag?: string;
  sinceMs?: number;
  limit?: number;
}

export interface CaptureResult {
  item: CaptureItem;
  copiedToClipboard: boolean;
}

export interface WindowHitRect {
  title: string;
  appName: string;
  x: number;
  y: number;
  width: number;
  height: number;
}

export interface OverlayContext {
  sessionId: string;
  monitorIndex: number;
  mode: CaptureMode;
  physicalWidth: number;
  physicalHeight: number;
  scaleFactor: number;
  isPrimary: boolean;
  windows: WindowHitRect[];
}

export interface HotkeyEventPayload {
  shortcut: string;
  triggeredAtMs: number;
}

export interface ShelfStatePayload {
  collapsed: boolean;
}

export interface FeedbackPayload {
  message: string;
}

export interface OpenNoteCardPayload {
  item: CaptureItem;
}

export const DEFAULT_APP_SETTINGS: AppSettings = {
  captureHotkey: "PrtScn",
  toggleShelfHotkey: null,
  dockEdge: "top",
  tempExpiry: "7d",
  startAtLogin: false,
  glassOpacity: 84,
};

export function formatTempFolderLabel(expiry: TempExpiry): string {
  switch (expiry) {
    case "24h":
      return "Temp (24h)";
    case "7d":
      return "Temp (7d)";
    case "30d":
      return "Temp (30d)";
    case "never":
      return "Temp";
  }
}

const FALLBACK_PREVIEW_INFO: RuntimeInfo = {
  appName: "Slate",
  activeHotkey: "Alt+Shift+S",
  usedFallback: false,
  toggleShelfHotkey: null,
  dockEdge: "top",
  platform: "browser-preview",
  collapsed: false,
};

/**
 * Resolves a Slate custom-protocol asset path (`capture/...`, `thumb/...`, `image/...`, `original/...`).
 * On Windows WebView2, Tauri serves custom schemes over `http://<scheme>.localhost/...`.
 */
export function slateAssetUrl(relativePath: string, cacheToken?: number): string {
  const clean = relativePath.replace(/^\/+/, "");
  const isWindows =
    typeof navigator !== "undefined" &&
    /Windows/i.test(navigator.userAgent);
  const base = isWindows
    ? `http://slate.localhost/${clean}`
    : `slate://localhost/${clean}`;
  return cacheToken !== undefined ? `${base}?v=${cacheToken}` : base;
}

/**
 * Packs `[4-byte big-endian JSON length][UTF-8 JSON meta][raw binary bytes]`
 * so Tauri 2 sends PNG buffers directly over raw IPC (`InvokeBody::Raw`) with
 * zero Base64 bloat and full UTF-8 metadata support.
 */
function buildBinaryEnvelope(meta: unknown, payload: Uint8Array): Uint8Array {
  const metaBytes = new TextEncoder().encode(JSON.stringify(meta));
  const out = new Uint8Array(4 + metaBytes.byteLength + payload.byteLength);
  const view = new DataView(out.buffer);
  view.setUint32(0, metaBytes.byteLength, false);
  out.set(metaBytes, 4);
  out.set(payload, 4 + metaBytes.byteLength);
  return out;
}

export async function getRuntimeInfo(): Promise<RuntimeInfo> {
  if (!isTauri()) {
    return FALLBACK_PREVIEW_INFO;
  }
  return invoke<RuntimeInfo>("get_runtime_info");
}

export async function getSettings(): Promise<AppSettings> {
  if (!isTauri()) {
    return DEFAULT_APP_SETTINGS;
  }
  return invoke<AppSettings>("get_settings");
}

export async function updateSettings(
  next: AppSettings,
): Promise<SettingsUpdateResult> {
  if (!isTauri()) {
    return {
      settings: next,
      runtime: {
        ...FALLBACK_PREVIEW_INFO,
        activeHotkey: next.captureHotkey,
        toggleShelfHotkey: next.toggleShelfHotkey,
        dockEdge: next.dockEdge,
      },
    };
  }
  return invoke<SettingsUpdateResult>("update_settings", { next });
}

export async function setHotkeyRecording(paused: boolean): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("set_hotkey_recording", { paused });
}

export async function listTempCaptures(): Promise<CaptureItem[]> {
  if (!isTauri()) {
    return [];
  }
  return invoke<CaptureItem[]>("list_temp_captures");
}

export async function bulkMoveCaptures(
  ids: string[],
  folder: string,
): Promise<BulkMoveResult> {
  if (!isTauri()) {
    return { folder, movedCount: 0 };
  }
  return invoke<BulkMoveResult>("bulk_move_captures", { ids, folder });
}

export async function bulkDeleteCaptures(ids: string[]): Promise<number> {
  if (!isTauri()) {
    return 0;
  }
  return invoke<number>("bulk_delete_captures", { ids });
}

export async function quitApp(): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("quit_app");
}

export async function queryLibraryCaptures(
  query: CaptureQuery,
): Promise<CaptureItem[]> {
  if (!isTauri()) {
    return [];
  }
  return invoke<CaptureItem[]>("query_library_captures", { query });
}

export async function listFolders(): Promise<FolderSummary[]> {
  if (!isTauri()) {
    return [];
  }
  return invoke<FolderSummary[]>("list_folders");
}

export async function createFolder(name: string): Promise<string> {
  return invoke<string>("create_folder", { name });
}

export async function listTags(): Promise<string[]> {
  if (!isTauri()) {
    return [];
  }
  return invoke<string[]>("list_tags");
}

export async function updateCaptureMeta(params: {
  id: string;
  note: string;
  tag: string;
  folder: string;
}): Promise<CaptureItem> {
  return invoke<CaptureItem>("update_capture_meta", params);
}

export async function setShelfCollapsed(collapsed: boolean): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("set_shelf_collapsed", { collapsed });
}

export async function setShelfLayout(
  width: number,
  height: number,
): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("set_shelf_layout", { width, height });
}

export async function startCapture(
  mode: CaptureMode,
): Promise<CaptureResult | null> {
  if (!isTauri()) {
    return null;
  }
  return invoke<CaptureResult | null>("start_capture", { mode });
}

export async function getOverlayContext(
  monitorIndex: number,
): Promise<OverlayContext> {
  return invoke<OverlayContext>("get_overlay_context", { monitorIndex });
}

export async function signalOverlayReady(label: string): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("overlay_ready", { label });
}

export async function commitOverlayCrop(params: {
  monitorIndex: number;
  x: number;
  y: number;
  width: number;
  height: number;
  copyToClipboard: boolean;
  openNote?: boolean;
  pinAfterSave?: boolean;
}): Promise<CaptureResult> {
  return invoke<CaptureResult>("commit_overlay_crop", params);
}

export async function commitOverlayCropAnnotated(
  meta: {
    monitorIndex: number;
    x: number;
    y: number;
    width: number;
    height: number;
    copyToClipboard: boolean;
    openNote: boolean;
    pinAfterSave?: boolean;
    hasBlur: boolean;
    annotationsJson?: string | null;
  },
  pngBytes: Uint8Array,
): Promise<CaptureResult> {
  const envelope = buildBinaryEnvelope(meta, pngBytes);
  return invoke<CaptureResult>("commit_overlay_crop_annotated", envelope);
}

export async function applyCaptureBlur(
  meta: {
    id: string;
    hasBlur: boolean;
    annotationsJson?: string | null;
  },
  pngBytes: Uint8Array,
): Promise<CaptureItem> {
  const envelope = buildBinaryEnvelope(meta, pngBytes);
  return invoke<CaptureItem>("apply_capture_blur", envelope);
}

export async function restoreCaptureOriginal(id: string): Promise<CaptureItem> {
  return invoke<CaptureItem>("restore_capture_original", { id });
}

export async function copyPngBytesToClipboard(
  pngBytes: Uint8Array,
): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("copy_png_bytes_to_clipboard", pngBytes);
}

export async function startCaptureDrag(id: string): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("start_capture_drag", { id });
}

export async function cancelOverlay(): Promise<void> {
  if (!isTauri()) {
    return;
  }
  await invoke("cancel_overlay");
}

export async function copyCaptureToClipboard(
  id: string,
): Promise<CaptureItem> {
  return invoke<CaptureItem>("copy_capture_to_clipboard", { id });
}

export async function deleteTempCapture(id: string): Promise<boolean> {
  if (!isTauri()) {
    return false;
  }
  return invoke<boolean>("delete_temp_capture", { id });
}

export async function getCaptureById(id: string): Promise<CaptureItem> {
  return invoke<CaptureItem>("get_capture_by_id", { id });
}

export async function extractCaptureOcr(
  id: string,
  copyToClipboard = true,
): Promise<OcrCopyResult> {
  return invoke<OcrCopyResult>("extract_capture_ocr", { id, copyToClipboard });
}

export async function autoBlurCapture(id: string): Promise<AutoBlurResult> {
  return invoke<AutoBlurResult>("auto_blur_capture", { id });
}

export async function detectOverlaySecrets(params: {
  monitorIndex: number;
  x: number;
  y: number;
  width: number;
  height: number;
}): Promise<RedactionPlan> {
  return invoke<RedactionPlan>("detect_overlay_secrets", params);
}

export async function applyCaptureBeautify(
  meta: { id: string; preset: string },
  pngBytes: Uint8Array,
): Promise<CaptureItem> {
  const envelope = buildBinaryEnvelope(meta, pngBytes);
  return invoke<CaptureItem>("apply_capture_beautify", envelope);
}

export async function removeCaptureBeautify(id: string): Promise<CaptureItem> {
  return invoke<CaptureItem>("remove_capture_beautify", { id });
}

export async function openPinWindow(id: string): Promise<string> {
  return invoke<string>("open_pin_window", { id });
}

export async function resizePinWindow(
  width: number,
  height: number,
): Promise<void> {
  if (!isTauri()) return;
  await invoke("resize_pin_window", { width, height });
}

export async function exportCapturePdf(
  id: string,
): Promise<PdfExportResult | null> {
  if (!isTauri()) return null;
  return invoke<PdfExportResult | null>("export_capture_pdf", { id });
}

export async function exportFolderPdf(
  folder: string,
): Promise<PdfExportResult | null> {
  if (!isTauri()) return null;
  return invoke<PdfExportResult | null>("export_folder_pdf", { folder });
}

export async function exportFolderToDisk(
  folder: string,
): Promise<FolderExportResult | null> {
  if (!isTauri()) return null;
  return invoke<FolderExportResult | null>("export_folder_to_disk", { folder });
}

export async function shareCaptureNative(
  meta: { id: string; title?: string; description?: string },
  pngBytes?: Uint8Array,
): Promise<void> {
  if (!isTauri()) return;
  const envelope = buildBinaryEnvelope(meta, pngBytes ?? new Uint8Array(0));
  await invoke("share_capture_native", envelope);
}

export async function onCapturesUpdated(
  handler: () => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen("captures-updated", () => handler());
}

export async function onShelfStateChanged(
  handler: (payload: ShelfStatePayload) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<ShelfStatePayload>("shelf-state-changed", (event) => {
    handler(event.payload);
  });
}

export async function onCaptureFeedback(
  handler: (payload: FeedbackPayload) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<FeedbackPayload>("capture-feedback", (event) => {
    handler(event.payload);
  });
}

export async function onOpenNoteCard(
  handler: (payload: OpenNoteCardPayload) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<OpenNoteCardPayload>("open-note-card", (event) => {
    handler(event.payload);
  });
}

export async function onHotkeyTriggered(
  handler: (payload: HotkeyEventPayload) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<HotkeyEventPayload>("hotkey-triggered", (event) => {
    handler(event.payload);
  });
}

export async function onSettingsUpdated(
  handler: (payload: SettingsUpdateResult) => void,
): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen<SettingsUpdateResult>("settings-updated", (event) => {
    handler(event.payload);
  });
}

export async function onOpenSettings(handler: () => void): Promise<UnlistenFn> {
  if (!isTauri()) {
    return () => {};
  }
  return listen("open-settings", () => handler());
}
