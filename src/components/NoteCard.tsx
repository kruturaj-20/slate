import { useEffect, useId, useRef, useState } from "react";
import {
  applyPixelateBlurRect,
  canvasToPngBytes,
  loadCrossOriginImage,
  normalizeBox,
  type CssRect,
} from "../lib/annotations";
import {
  BEAUTIFY_PRESETS,
  buildBeautifiedPng,
  computeBeautifyLayout,
  type BeautifyPresetId,
} from "../lib/beautify";
import { buildShareCardPng } from "../lib/shareCard";
import {
  applyCaptureBeautify,
  applyCaptureBlur,
  autoBlurCapture,
  copyCaptureToClipboard,
  copyPngBytesToClipboard,
  createFolder,
  exportCapturePdf,
  extractCaptureOcr,
  openPinWindow,
  removeCaptureBeautify,
  restoreCaptureOriginal,
  shareCaptureNative,
  slateAssetUrl,
  updateCaptureMeta,
  type CaptureItem,
  type DockEdge,
  type FolderSummary,
} from "../lib/tauri";

const NEW_FOLDER_SENTINEL = "__slate_new_folder__";

interface NoteCardProps {
  item: CaptureItem;
  folders: FolderSummary[];
  platform?: string;
  dockEdge?: DockEdge;
  tempLabel?: string;
  autoFocusNote?: boolean;
  onSaved: (updated: CaptureItem, statusMsg: string) => void;
  onStatus: (message: string) => void;
  onClose: () => void;
}

export function NoteCard({
  item,
  folders,
  platform = "windows",
  dockEdge = "top",
  tempLabel = "Temp (7d)",
  autoFocusNote = false,
  onSaved,
  onStatus,
  onClose,
}: NoteCardProps) {
  const noteFieldId = useId();
  const folderFieldId = useId();
  const tagFieldId = useId();
  const newFolderFieldId = useId();
  const sharePopoverId = useId();

  const [note, setNote] = useState(item.note);
  const [tag, setTag] = useState(item.tag);
  const [folder, setFolder] = useState(item.folder);
  const [tagInputOpen, setTagInputOpen] = useState(false);
  const [newFolderOpen, setNewFolderOpen] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [saving, setSaving] = useState(false);
  const [sharing, setSharing] = useState(false);
  const [ocrBusy, setOcrBusy] = useState(false);
  const [autoBlurBusy, setAutoBlurBusy] = useState(false);
  const [beautifyOpen, setBeautifyOpen] = useState(false);
  const [beautifyBusy, setBeautifyBusy] = useState(false);
  const [exportingPdf, setExportingPdf] = useState(false);

  // Hover-triggered quick interactive region blur right on the preview image
  const [blurMode, setBlurMode] = useState(false);
  const [blurDraft, setBlurDraft] = useState<CssRect | null>(null);
  const blurDragStartRef = useRef<{ x: number; y: number } | null>(null);
  const blurBusyRef = useRef(false);
  const previewImgRef = useRef<HTMLImageElement | null>(null);
  const previewBoxRef = useRef<HTMLDivElement | null>(null);
  const sharePopoverRef = useRef<HTMLDivElement | null>(null);
  const textareaRef = useRef<HTMLTextAreaElement | null>(null);
  const tagInputRef = useRef<HTMLInputElement | null>(null);
  const newFolderInputRef = useRef<HTMLInputElement | null>(null);

  // Sync local form state when selecting a different screenshot
  useEffect(() => {
    setNote(item.note);
    setTag(item.tag);
    setFolder(item.folder);
    setTagInputOpen(false);
    setNewFolderOpen(false);
    setNewFolderName("");
    setBlurMode(false);
    setBlurDraft(null);
    setBeautifyOpen(false);
  }, [item.id, item.note, item.tag, item.folder]);

  useEffect(() => {
    if (autoFocusNote) {
      requestAnimationFrame(() => textareaRef.current?.focus());
    }
  }, [autoFocusNote, item.id]);

  useEffect(() => {
    if (tagInputOpen) {
      requestAnimationFrame(() => tagInputRef.current?.focus());
    }
  }, [tagInputOpen]);

  useEffect(() => {
    if (newFolderOpen) {
      requestAnimationFrame(() => newFolderInputRef.current?.focus());
    }
  }, [newFolderOpen]);

  const folderNames = Array.from(
    new Set(
      [
        ...folders.map((f) => f.name),
        ...(folder !== "Temp" ? [folder] : []),
      ].filter((name) => name && name !== "Temp"),
    ),
  );

  const persistMetadata = async (
    targetFolderOverride?: string,
    silent = false,
  ): Promise<CaptureItem | null> => {
    setSaving(true);
    try {
      const targetFolder = targetFolderOverride ?? folder;
      const updated = await updateCaptureMeta({
        id: item.id,
        note,
        tag,
        folder: targetFolder,
      });
      if (!silent) {
        const dest = updated.folder === "Temp" ? tempLabel : updated.folder;
        onSaved(updated, `Saved to ${dest}`);
      } else {
        onSaved(updated, "");
      }
      return updated;
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Save failed");
      return null;
    } finally {
      setSaving(false);
    }
  };

  const handleCreateNewFolder = async () => {
    const trimmed = newFolderName.trim();
    if (!trimmed) {
      setNewFolderOpen(false);
      return;
    }
    try {
      const created = await createFolder(trimmed);
      setFolder(created);
      setNewFolderName("");
      setNewFolderOpen(false);
      await persistMetadata(created, false);
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Could not create folder");
    }
  };

  const handleCopyRaw = async () => {
    try {
      await copyCaptureToClipboard(item.id);
      onStatus(`Copied · ${item.width} × ${item.height}`);
    } catch {
      onStatus("Copy failed");
    }
  };

  const closeSharePopover = () => {
    const el = sharePopoverRef.current as
      | (HTMLDivElement & { hidePopover?: () => void })
      | null;
    try {
      el?.hidePopover?.();
    } catch {
      // Ignore if already closed
    }
  };

  const ensureLatestSaved = async (): Promise<CaptureItem> => {
    if (note !== item.note || tag !== item.tag || folder !== item.folder) {
      const latest = await persistMetadata(undefined, true);
      if (latest) return latest;
    }
    return item;
  };

  // 1-click Share: auto-saves note edits, merges screenshot + note into 1 crisp PNG on clipboard
  const handleShareCombined = async () => {
    if (sharing) return;
    closeSharePopover();
    setSharing(true);
    try {
      const target = await ensureLatestSaved();
      const pngBytes = await buildShareCardPng(target);
      await copyPngBytesToClipboard(pngBytes);
      onStatus("Shared PNG copied · paste anywhere");
    } catch {
      onStatus("Share failed");
    } finally {
      setSharing(false);
    }
  };

  // Native OS Share Sheet (Windows 11 Share / macOS AirDrop)
  const handleNativeOsShare = async () => {
    if (sharing) return;
    closeSharePopover();
    setSharing(true);
    try {
      const target = await ensureLatestSaved();
      const pngBytes = target.note.trim()
        ? await buildShareCardPng(target)
        : undefined;
      await shareCaptureNative(
        {
          id: target.id,
          title: target.note.trim() || "Slate Screenshot",
          description: target.note.trim(),
        },
        pngBytes,
      );
      onStatus(platform === "macos" ? "Opened AirDrop & Share" : "Opened Windows Share");
    } catch (err) {
      onStatus(typeof err === "string" ? err : "OS Share unavailable");
    } finally {
      setSharing(false);
    }
  };

  // Single-Card Offline QA Report PDF Export
  const handleExportPdf = async () => {
    if (exportingPdf) return;
    closeSharePopover();
    setExportingPdf(true);
    try {
      const target = await ensureLatestSaved();
      const res = await exportCapturePdf(target.id);
      if (res) {
        onStatus("Saved QA Report PDF");
      }
    } catch (err) {
      onStatus(typeof err === "string" ? err : "PDF export failed");
    } finally {
      setExportingPdf(false);
    }
  };

  // 1-click Offline OCR Copy Text
  const handleCopyOcrText = async () => {
    if (ocrBusy) return;
    setOcrBusy(true);
    try {
      const res = await extractCaptureOcr(item.id, true);
      if (res.copied) {
        onStatus(`Copied ${res.charCount} chars (OCR)`);
      } else {
        onStatus("No text detected in screenshot");
      }
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Offline OCR unavailable");
    } finally {
      setOcrBusy(false);
    }
  };

  // 1-click Offline Auto-Blur Secrets
  const handleAutoBlur = async () => {
    if (autoBlurBusy) return;
    setAutoBlurBusy(true);
    setBlurMode(false);
    try {
      const res = await autoBlurCapture(item.id);
      if (res.redactedCount > 0) {
        let finalItem = res.item;
        const presetToRestore = res.reapplyBeautifyPreset as
          | BeautifyPresetId
          | null
          | undefined;
        if (
          presetToRestore &&
          BEAUTIFY_PRESETS.some((p) => p.id === presetToRestore)
        ) {
          try {
            const framedBytes = await buildBeautifiedPng(res.item, presetToRestore);
            finalItem = await applyCaptureBeautify(
              { id: res.item.id, preset: presetToRestore },
              framedBytes,
            );
          } catch {
            // Keep cleanly redacted unframed item if re-framing fails
          }
        }
        const kinds = res.matchedKinds.join(", ");
        onSaved(
          finalItem,
          `Auto-blurred ${res.redactedCount} ${res.redactedCount === 1 ? "secret" : "secrets"}${kinds ? ` (${kinds})` : ""}`,
        );
      } else {
        onStatus("No secrets detected");
      }
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Auto-Blur failed");
    } finally {
      setAutoBlurBusy(false);
    }
  };

  // Pin-on-Top floating reference window
  const handlePinOnTop = async () => {
    try {
      await openPinWindow(item.id);
      onStatus("Pinned on top");
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Pin failed");
    }
  };

  // Optional non-destructive Beautify preset switcher
  const handleApplyBeautify = async (presetId: BeautifyPresetId | "raw") => {
    if (beautifyBusy) return;
    setBeautifyBusy(true);
    try {
      if (presetId === "raw") {
        const restored = await removeCaptureBeautify(item.id);
        setBeautifyOpen(false);
        onSaved(restored, "Beautify off");
      } else {
        const pngBytes = await buildBeautifiedPng(item, presetId);
        const updated = await applyCaptureBeautify(
          { id: item.id, preset: presetId },
          pngBytes,
        );
        const label =
          BEAUTIFY_PRESETS.find((p) => p.id === presetId)?.label ?? presetId;
        onSaved(updated, `Beautify · ${label}`);
      }
    } catch {
      onStatus("Beautify failed");
    } finally {
      setBeautifyBusy(false);
    }
  };

  // --- Quick Inline Preview Blur (non-destructive; keeps untouched original on disk!) ---
  const handlePreviewPointerDown = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!blurMode || blurBusyRef.current || e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    const box = previewBoxRef.current;
    if (!box) return;
    const rect = box.getBoundingClientRect();
    const x = e.clientX - rect.left;
    const y = e.clientY - rect.top;
    blurDragStartRef.current = { x, y };
    setBlurDraft({ x, y, w: 0, h: 0 });
    box.setPointerCapture(e.pointerId);
  };

  const handlePreviewPointerMove = (e: React.PointerEvent<HTMLDivElement>) => {
    if (!blurMode || !blurDragStartRef.current || !previewBoxRef.current) return;
    const rect = previewBoxRef.current.getBoundingClientRect();
    const cx = Math.max(0, Math.min(rect.width, e.clientX - rect.left));
    const cy = Math.max(0, Math.min(rect.height, e.clientY - rect.top));
    setBlurDraft(
      normalizeBox(
        blurDragStartRef.current.x,
        blurDragStartRef.current.y,
        cx,
        cy,
      ),
    );
  };

  const handlePreviewPointerUp = async () => {
    if (!blurMode || !blurDragStartRef.current) return;
    blurDragStartRef.current = null;
    const draft = blurDraft;
    setBlurDraft(null);
    if (!draft || draft.w < 6 || draft.h < 6) return;

    const imgEl = previewImgRef.current;
    const boxEl = previewBoxRef.current;
    if (!imgEl || !boxEl) return;

    // Map preview box CSS rect -> actual displayed `<img>` coordinates -> physical PNG pixels
    const boxRect = boxEl.getBoundingClientRect();
    const imgRect = imgEl.getBoundingClientRect();
    const imgOffsetX = imgRect.left - boxRect.left;
    const imgOffsetY = imgRect.top - boxRect.top;

    const relX = draft.x - imgOffsetX;
    const relY = draft.y - imgOffsetY;
    const clampedLeft = Math.max(0, Math.min(imgRect.width, relX));
    const clampedTop = Math.max(0, Math.min(imgRect.height, relY));
    const clampedRight = Math.max(0, Math.min(imgRect.width, relX + draft.w));
    const clampedBottom = Math.max(0, Math.min(imgRect.height, relY + draft.h));
    const clampedW = clampedRight - clampedLeft;
    const clampedH = clampedBottom - clampedTop;
    if (clampedW < 4 || clampedH < 4) return;

    if (blurBusyRef.current) return;
    blurBusyRef.current = true;
    try {
      const activePreset = BEAUTIFY_PRESETS.find(
        (p) => p.id === item.beautifyPreset,
      )?.id;

      if (activePreset) {
        // Edit `prebeautify/` in exact unframed coordinates and re-wrap the Beautify preset so
        // switching presets or toggling Raw NEVER stacks frames and NEVER un-blurs secrets!
        const preImg = await loadCrossOriginImage(
          slateAssetUrl(`prebeautify/${item.id}.png`, item.updatedAtMs),
        );
        const layout = computeBeautifyLayout(
          preImg.naturalWidth,
          preImg.naturalHeight,
        );
        const scaleX = layout.canvasW / Math.max(1, imgRect.width);
        const scaleY = layout.canvasH / Math.max(1, imgRect.height);

        const rawLeft = clampedLeft * scaleX - layout.padX;
        const rawTop = clampedTop * scaleY - layout.padY;
        const rawRight = (clampedLeft + clampedW) * scaleX - layout.padX;
        const rawBottom = (clampedTop + clampedH) * scaleY - layout.padY;

        const targetLeft = Math.max(0, Math.min(preImg.naturalWidth, rawLeft));
        const targetTop = Math.max(0, Math.min(preImg.naturalHeight, rawTop));
        const targetW =
          Math.max(0, Math.min(preImg.naturalWidth, rawRight)) - targetLeft;
        const targetH =
          Math.max(0, Math.min(preImg.naturalHeight, rawBottom)) - targetTop;
        if (targetW < 2 || targetH < 2) return;

        const canvas = document.createElement("canvas");
        canvas.width = preImg.naturalWidth;
        canvas.height = preImg.naturalHeight;
        const c2d = canvas.getContext("2d", { willReadFrequently: true });
        if (!c2d) return;

        c2d.drawImage(preImg, 0, 0);
        applyPixelateBlurRect(
          c2d,
          targetLeft,
          targetTop,
          targetW,
          targetH,
          Math.max(10, Math.round(12 * ((scaleX + scaleY) * 0.5))),
        );

        const pngBytes = await canvasToPngBytes(canvas);
        const blurredUnframed = await applyCaptureBlur(
          { id: item.id, hasBlur: true, annotationsJson: item.annotationsJson },
          pngBytes,
        );
        const framedBytes = await buildBeautifiedPng(
          blurredUnframed,
          activePreset,
        );
        const updated = await applyCaptureBeautify(
          { id: item.id, preset: activePreset },
          framedBytes,
        );
        onSaved(updated, "Blurred region saved");
      } else {
        const fullImg = await loadCrossOriginImage(
          slateAssetUrl(item.imagePath, item.updatedAtMs),
        );
        const scaleX = fullImg.naturalWidth / Math.max(1, imgRect.width);
        const scaleY = fullImg.naturalHeight / Math.max(1, imgRect.height);

        const canvas = document.createElement("canvas");
        canvas.width = fullImg.naturalWidth;
        canvas.height = fullImg.naturalHeight;
        const c2d = canvas.getContext("2d", { willReadFrequently: true });
        if (!c2d) return;

        c2d.drawImage(fullImg, 0, 0);
        applyPixelateBlurRect(
          c2d,
          clampedLeft * scaleX,
          clampedTop * scaleY,
          clampedW * scaleX,
          clampedH * scaleY,
          Math.max(10, Math.round(12 * ((scaleX + scaleY) * 0.5))),
        );

        const pngBytes = await canvasToPngBytes(canvas);
        const updated = await applyCaptureBlur(
          { id: item.id, hasBlur: true, annotationsJson: item.annotationsJson },
          pngBytes,
        );
        onSaved(updated, "Blurred region saved");
      }
    } catch {
      onStatus("Blur failed");
    } finally {
      blurBusyRef.current = false;
    }
  };

  const handleUnblur = async () => {
    try {
      const restored = await restoreCaptureOriginal(item.id);
      setBlurMode(false);
      onSaved(restored, "Restored original");
    } catch {
      onStatus("Restore failed");
    }
  };

  const cleanTagDisplay = tag.trim().replace(/^#+/, "");

  return (
    <form
      aria-label="Screenshot note card"
      onSubmit={(e) => {
        e.preventDefault();
        void persistMetadata();
      }}
      onKeyDown={(e) => {
        if (e.key === "Escape") {
          const pop = sharePopoverRef.current;
          if (pop && pop.matches(":popover-open")) {
            e.stopPropagation();
            closeSharePopover();
            return;
          }
          if (newFolderOpen) {
            e.stopPropagation();
            setNewFolderOpen(false);
            return;
          }
          if (tagInputOpen) {
            e.stopPropagation();
            setTagInputOpen(false);
            return;
          }
          if (blurMode) {
            e.stopPropagation();
            setBlurMode(false);
            return;
          }
          if (beautifyOpen) {
            e.stopPropagation();
            setBeautifyOpen(false);
            return;
          }
          onClose();
        }
      }}
      className={`slate-card w-[336px] ${
        dockEdge === "bottom" ? "mb-2.5" : "mt-2.5"
      } p-2.5 space-y-2 text-left`}
    >
      {/* 1. Top: Screenshot Preview (hover-only subtle tools — zero permanent toolbar clutter) */}
      <div
        ref={previewBoxRef}
        onPointerDown={handlePreviewPointerDown}
        onPointerMove={handlePreviewPointerMove}
        onPointerUp={() => void handlePreviewPointerUp()}
        className={`group relative rounded-xl overflow-hidden border border-white/10 bg-zinc-950 flex items-center justify-center min-h-[112px] max-h-[184px] ${
          blurMode ? "cursor-crosshair" : ""
        }`}
      >
        <img
          ref={previewImgRef}
          src={slateAssetUrl(item.imagePath, item.updatedAtMs)}
          crossOrigin="anonymous"
          alt={`Captured screenshot ${item.width} by ${item.height}`}
          draggable={false}
          className="max-w-full max-h-[184px] object-contain block select-none pointer-events-none"
        />

        {blurDraft && blurDraft.w >= 2 && blurDraft.h >= 2 && (
          <div
            style={{
              left: `${blurDraft.x}px`,
              top: `${blurDraft.y}px`,
              width: `${blurDraft.w}px`,
              height: `${blurDraft.h}px`,
            }}
            className="absolute border border-dashed border-white/85 bg-black/45 pointer-events-none"
          />
        )}

        {blurMode && (
          <div className="absolute bottom-2 left-2 px-2 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 pointer-events-none">
            Drag over sensitive area to blur
          </div>
        )}

        {/* Hover-only top-right action strip (zero permanent space eaten) */}
        <div
          className={`absolute top-2 right-2 transition-opacity flex items-center gap-1 ${
            blurMode || autoBlurBusy || ocrBusy
              ? "opacity-100"
              : "opacity-0 group-hover:opacity-100 focus-within:opacity-100"
          }`}
        >
          {!blurMode && (
            <button
              type="button"
              disabled={autoBlurBusy}
              onClick={() => void handleAutoBlur()}
              title="1-click Auto-Blur emails, API keys, tokens, cards & phones (100% offline)"
              className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white disabled:opacity-50 cursor-pointer"
            >
              {autoBlurBusy ? "…" : "Auto"}
            </button>
          )}

          <button
            type="button"
            onClick={() => {
              setBlurMode((v) => !v);
              setBeautifyOpen(false);
            }}
            title="Drag over any area to pixel-blur"
            className={`slate-btn px-1.5 py-0.5 rounded-md text-[10px] border cursor-pointer transition-colors ${
              blurMode
                ? "bg-white text-black border-white font-medium"
                : "bg-black/82 border-white/15 text-zinc-200 hover:text-white"
            }`}
          >
            {blurMode ? "Done" : "Blur"}
          </button>

          {item.hasOriginal && (item.hasBlur || item.beautifyPreset) && !blurMode && (
            <button
              type="button"
              onClick={() => void handleUnblur()}
              title="Restore untouched original screenshot"
              className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white cursor-pointer"
            >
              Reset
            </button>
          )}

          {!blurMode && (
            <>
              <button
                type="button"
                disabled={ocrBusy}
                onClick={() => void handleCopyOcrText()}
                title="Copy text inside screenshot (Offline OCR)"
                className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white disabled:opacity-50 cursor-pointer"
              >
                {ocrBusy ? "…" : "Text"}
              </button>

              <button
                type="button"
                onClick={() => void handlePinOnTop()}
                title="Pin screenshot floating on top of other windows"
                className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white cursor-pointer"
              >
                Pin
              </button>

              <button
                type="button"
                onClick={() => void handleCopyRaw()}
                title="Copy screenshot image to clipboard"
                className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white cursor-pointer"
              >
                Copy
              </button>
            </>
          )}
        </div>

        {/* Optional hover-only Beautify pill (bottom-right, expands swatches ONLY when clicked) */}
        {!blurMode && (
          <div
            className={`absolute bottom-2 right-2 transition-opacity flex items-center gap-1 ${
              beautifyOpen
                ? "opacity-100"
                : "opacity-0 group-hover:opacity-100 focus-within:opacity-100"
            }`}
          >
            {beautifyOpen ? (
              <div className="flex items-center gap-1 px-1.5 py-1 rounded-lg bg-black/88 border border-white/18">
                <button
                  type="button"
                  disabled={beautifyBusy}
                  onClick={() => void handleApplyBeautify("raw")}
                  title="Original unframed screenshot"
                  className={`slate-btn px-1.5 py-0.5 rounded text-[9px] border-0 cursor-pointer ${
                    !item.beautifyPreset
                      ? "bg-white text-black font-medium"
                      : "bg-transparent text-zinc-300 hover:text-white"
                  }`}
                >
                  Raw
                </button>
                {BEAUTIFY_PRESETS.map((preset) => (
                  <button
                    key={preset.id}
                    type="button"
                    disabled={beautifyBusy}
                    aria-label={`Beautify with ${preset.label}`}
                    title={preset.label}
                    onClick={() => void handleApplyBeautify(preset.id)}
                    style={{ background: preset.swatch }}
                    className={`w-3.5 h-3.5 rounded-full cursor-pointer transition-transform hover:scale-110 ${
                      item.beautifyPreset === preset.id
                        ? "ring-2 ring-white ring-offset-1 ring-offset-black"
                        : "border border-white/35"
                    }`}
                  />
                ))}
                <button
                  type="button"
                  onClick={() => setBeautifyOpen(false)}
                  aria-label="Close Beautify presets"
                  className="slate-btn px-1 text-[9px] text-zinc-400 hover:text-white bg-transparent border-0 cursor-pointer"
                >
                  ✕
                </button>
              </div>
            ) : (
              <button
                type="button"
                onClick={() => setBeautifyOpen(true)}
                title="Optional gradient frame, padding & shadow (non-destructive)"
                className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-300 hover:text-white cursor-pointer"
              >
                {item.beautifyPreset ? "Beautify ✓" : "Beautify"}
              </button>
            )}
          </div>
        )}
      </div>

      {/* 2. Directly Below: ONE Clean Description Box */}
      <div>
        <label htmlFor={noteFieldId} className="visually-hidden">
          Screenshot note
        </label>
        <textarea
          ref={textareaRef}
          id={noteFieldId}
          name="note"
          rows={2}
          value={note}
          onChange={(e) => setNote(e.target.value)}
          onKeyDown={(e) => {
            if ((e.ctrlKey || e.metaKey) && e.key === "Enter") {
              e.preventDefault();
              void persistMetadata();
            }
          }}
          placeholder="Add screen name or description..."
          className="slate-input w-full rounded-xl px-2.5 py-2 text-[11px] leading-relaxed bg-white/[0.05] border border-white/10 text-zinc-100 placeholder-zinc-500 outline-none resize-none focus:border-white/25"
        />
      </div>

      {/* Optional + Tag inline input (expands ONLY on click) */}
      {tagInputOpen && (
        <div>
          <label htmlFor={tagFieldId} className="visually-hidden">
            Optional tag
          </label>
          <input
            ref={tagInputRef}
            id={tagFieldId}
            name="tag"
            type="text"
            value={tag}
            autoCorrect="off"
            autoCapitalize="none"
            spellCheck={false}
            onChange={(e) => setTag(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                e.preventDefault();
                setTagInputOpen(false);
              }
            }}
            placeholder="Optional tag (e.g. bug, ui)..."
            className="slate-input w-full rounded-lg px-2.5 py-1 text-[11px] bg-white/[0.05] border border-white/10 text-zinc-200 placeholder-zinc-500 outline-none focus:border-white/25"
          />
        </div>
      )}

      {/* Optional + New Folder inline input (expands ONLY when picking '+ New folder...') */}
      {newFolderOpen && (
        <div className="flex items-center gap-1.5">
          <label htmlFor={newFolderFieldId} className="visually-hidden">
            New folder name
          </label>
          <input
            ref={newFolderInputRef}
            id={newFolderFieldId}
            name="newFolder"
            type="text"
            value={newFolderName}
            autoCorrect="off"
            spellCheck={false}
            onChange={(e) => setNewFolderName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                e.preventDefault();
                void handleCreateNewFolder();
              }
            }}
            placeholder="New folder name (e.g. QA Round 2)..."
            className="slate-input flex-1 rounded-lg px-2.5 py-1 text-[11px] bg-white/[0.05] border border-white/10 text-zinc-200 placeholder-zinc-500 outline-none focus:border-white/25"
          />
          <button
            type="button"
            onClick={() => void handleCreateNewFolder()}
            className="slate-btn px-2 py-1 rounded-lg text-[10px] font-medium bg-white/14 hover:bg-white/22 text-white border-0 cursor-pointer"
          >
            Add
          </button>
        </div>
      )}

      {/* 3. Single Clean Footer Line: Folder · + Tag | Save · Share */}
      <div className="flex items-center justify-between gap-2 pt-0.5 text-[11px]">
        <div className="flex items-center gap-1.5 min-w-0">
          <label htmlFor={folderFieldId} className="visually-hidden">
            Folder
          </label>
          <select
            id={folderFieldId}
            name="folder"
            value={folder}
            onChange={(e) => {
              if (e.target.value === NEW_FOLDER_SENTINEL) {
                setNewFolderOpen(true);
                setTagInputOpen(false);
                return;
              }
              setFolder(e.target.value);
              setNewFolderOpen(false);
            }}
            className="slate-select px-2 py-1 text-[10px] max-w-[118px] truncate"
          >
            <option value="Temp">{tempLabel}</option>
            {folderNames.map((name) => (
              <option key={name} value={name}>
                {name}
              </option>
            ))}
            <option value={NEW_FOLDER_SENTINEL}>+ New folder…</option>
          </select>

          <button
            type="button"
            aria-expanded={tagInputOpen}
            onClick={() => {
              setTagInputOpen((open) => !open);
              setNewFolderOpen(false);
            }}
            className="slate-btn px-2 py-1 rounded-lg text-[10px] text-zinc-400 hover:text-white hover:bg-white/[0.08] bg-transparent border-0 cursor-pointer transition-colors truncate max-w-[78px]"
          >
            {cleanTagDisplay ? `#${cleanTagDisplay}` : "+ Tag"}
          </button>
        </div>

        <div className="flex items-center gap-1.5 shrink-0">
          <button
            type="submit"
            disabled={saving}
            className="slate-btn px-2.5 py-1 rounded-lg text-[11px] text-zinc-200 bg-white/10 hover:bg-white/[0.16] disabled:opacity-50 border-0 cursor-pointer transition-colors"
          >
            Save
          </button>

          {/* 1-click Share + whisper-thin attached overflow popover (PDF Report & Native OS Share) */}
          <div className="slate-share-anchor inline-flex items-stretch rounded-lg overflow-hidden bg-white text-black">
            <button
              type="button"
              disabled={sharing}
              onClick={() => void handleShareCombined()}
              title="Merge screenshot + note into 1 PNG on clipboard"
              className="slate-btn px-2.5 py-1 text-[11px] font-medium bg-transparent text-black hover:bg-zinc-200 disabled:opacity-60 border-0 cursor-pointer transition-colors"
            >
              Share
            </button>
            <button
              type="button"
              popoverTarget={sharePopoverId}
              aria-label="More share and export options"
              title="Export PDF or Native OS Share"
              className="slate-btn px-1.5 py-1 text-[10px] bg-transparent text-black/75 hover:bg-zinc-200 hover:text-black border-0 border-l border-black/15 cursor-pointer transition-colors"
            >
              ▾
            </button>
            <div
              ref={sharePopoverRef}
              id={sharePopoverId}
              popover="auto"
              className="slate-popover"
            >
              <div className="flex flex-col gap-0.5 text-[11px]">
                <button
                  type="button"
                  disabled={sharing}
                  onClick={() => void handleShareCombined()}
                  className="slate-btn w-full text-left px-2.5 py-1.5 rounded-lg bg-transparent text-zinc-100 hover:bg-white/10 border-0 cursor-pointer"
                >
                  Copy Combined PNG
                </button>
                <button
                  type="button"
                  disabled={exportingPdf}
                  onClick={() => void handleExportPdf()}
                  className="slate-btn w-full text-left px-2.5 py-1.5 rounded-lg bg-transparent text-zinc-100 hover:bg-white/10 border-0 cursor-pointer"
                >
                  {exportingPdf ? "Exporting PDF…" : "Export PDF Report"}
                </button>
                <button
                  type="button"
                  disabled={sharing}
                  onClick={() => void handleNativeOsShare()}
                  className="slate-btn w-full text-left px-2.5 py-1.5 rounded-lg bg-transparent text-zinc-100 hover:bg-white/10 border-0 cursor-pointer"
                >
                  {platform === "macos"
                    ? "AirDrop & Share…"
                    : platform === "windows"
                      ? "Windows Share…"
                      : "OS Share…"}
                </button>
              </div>
            </div>
          </div>
        </div>
      </div>
    </form>
  );
}

export default NoteCard;
