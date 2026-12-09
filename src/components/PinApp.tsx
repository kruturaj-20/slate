import { useEffect, useRef, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  copyCaptureToClipboard,
  extractCaptureOcr,
  getCaptureById,
  onCapturesUpdated,
  resizePinWindow,
  slateAssetUrl,
  type CaptureItem,
} from "../lib/tauri";

interface PinAppProps {
  captureId: string;
}

const OPACITY_LEVELS = [1, 0.78, 0.48] as const;

function computeBasePinSize(imgW: number, imgH: number): { w: number; h: number } {
  const w = Math.max(1, imgW);
  const h = Math.max(1, imgH);
  const maxW = 500;
  const maxH = 420;
  const minW = 200;
  const minH = 120;

  const downscale = Math.min(maxW / w, maxH / h, 1);
  let tw = w * downscale;
  let th = h * downscale;
  if (tw < minW && th < minH) {
    const upscale = Math.min(minW / tw, minH / th, maxW / tw, maxH / th);
    tw *= upscale;
    th *= upscale;
  }
  return {
    w: Math.max(96, Math.min(maxW, Math.round(tw))),
    h: Math.max(48, Math.min(maxH, Math.round(th))),
  };
}

export function PinApp({ captureId }: PinAppProps) {
  const [item, setItem] = useState<CaptureItem | null>(null);
  const [zoom, setZoom] = useState(1);
  const [opacityIdx, setOpacityIdx] = useState(0);
  const [toast, setToast] = useState("");
  const [ocrBusy, setOcrBusy] = useState(false);

  const rootRef = useRef<HTMLDivElement | null>(null);
  const baseSizeRef = useRef<{ w: number; h: number }>({ w: 360, h: 240 });
  const lastDimsRef = useRef<{ w: number; h: number } | null>(null);
  const zoomRef = useRef(1);
  const resizePendingRef = useRef<{ w: number; h: number } | null>(null);
  const resizeInFlightRef = useRef(false);
  const toastTimerRef = useRef<number | undefined>(undefined);

  const flushResize = () => {
    if (resizeInFlightRef.current || !resizePendingRef.current) return;
    const target = resizePendingRef.current;
    resizePendingRef.current = null;
    resizeInFlightRef.current = true;
    void resizePinWindow(target.w, target.h).finally(() => {
      resizeInFlightRef.current = false;
      if (resizePendingRef.current) {
        flushResize();
      }
    });
  };

  const scheduleResize = (w: number, h: number) => {
    resizePendingRef.current = { w: Math.round(w), h: Math.round(h) };
    flushResize();
  };

  const flashToast = (msg: string) => {
    setToast(msg);
    window.clearTimeout(toastTimerRef.current);
    toastTimerRef.current = window.setTimeout(() => setToast(""), 1800);
  };

  useEffect(() => {
    let active = true;
    let unlisten: (() => void) | null = null;

    const loadCapture = (closeOnMissing: boolean) => {
      getCaptureById(captureId)
        .then((found) => {
          if (!active) return;
          setItem(found);
          const nextBase = computeBasePinSize(found.width, found.height);
          baseSizeRef.current = nextBase;
          const prevDims = lastDimsRef.current;
          lastDimsRef.current = { w: found.width, h: found.height };
          // If capture dimensions changed (e.g. Beautify toggled while pinned), keep aspect ratio exact.
          if (prevDims && (prevDims.w !== found.width || prevDims.h !== found.height)) {
            scheduleResize(nextBase.w * zoomRef.current, nextBase.h * zoomRef.current);
          }
        })
        .catch(() => {
          if (active && closeOnMissing) {
            void getCurrentWindow().close();
          }
        });
    };

    loadCapture(true);

    onCapturesUpdated(() => {
      if (active) loadCapture(true);
    })
      .then((fn) => {
        unlisten = fn;
      })
      .catch(() => {});

    return () => {
      active = false;
      unlisten?.();
      window.clearTimeout(toastTimerRef.current);
    };
  }, [captureId]);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        void getCurrentWindow().close();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  // Attach native non-passive wheel listener so preventDefault never warns and rapid ticks never drop zoom state.
  useEffect(() => {
    const el = rootRef.current;
    if (!el) return;

    const onWheel = (e: WheelEvent) => {
      e.preventDefault();
      const delta = e.deltaY < 0 ? 0.12 : -0.12;
      const nextZoom = Math.max(
        0.45,
        Math.min(2.4, Number((zoomRef.current + delta).toFixed(2))),
      );
      if (nextZoom === zoomRef.current) return;
      zoomRef.current = nextZoom;
      setZoom(nextZoom);
      const { w, h } = baseSizeRef.current;
      scheduleResize(w * nextZoom, h * nextZoom);
    };

    el.addEventListener("wheel", onWheel, { passive: false });
    return () => el.removeEventListener("wheel", onWheel);
  }, [item !== null]);

  const handleStartDrag = (e: React.MouseEvent<HTMLDivElement>) => {
    if (e.button !== 0) return;
    if ((e.target as HTMLElement).closest("button")) return;
    void getCurrentWindow().startDragging();
  };

  const handleCopyImage = async () => {
    if (!item) return;
    try {
      await copyCaptureToClipboard(item.id);
      flashToast("Copied image");
    } catch {
      flashToast("Copy failed");
    }
  };

  const handleCopyText = async () => {
    if (!item || ocrBusy) return;
    setOcrBusy(true);
    try {
      const res = await extractCaptureOcr(item.id, true);
      if (res.copied) {
        flashToast(`Copied ${res.charCount} chars`);
      } else {
        flashToast("No text detected");
      }
    } catch {
      flashToast("OCR unavailable");
    } finally {
      setOcrBusy(false);
    }
  };

  const opacity = OPACITY_LEVELS[opacityIdx];

  if (!item) {
    return <div className="w-screen h-screen bg-transparent" />;
  }

  return (
    <div
      ref={rootRef}
      onMouseDown={handleStartDrag}
      style={{
        backgroundColor: `rgba(9, 10, 13, ${opacity})`,
        borderColor: `rgba(255, 255, 255, ${0.24 * opacity + 0.06})`,
      }}
      className="group relative w-screen h-screen rounded-xl overflow-hidden border shadow-2xl cursor-grab active:cursor-grabbing select-none transition-colors duration-150"
    >
      <img
        src={slateAssetUrl(item.imagePath, item.updatedAtMs)}
        alt={item.note.trim() || `Pinned screenshot ${item.width} by ${item.height}`}
        draggable={false}
        style={{ opacity }}
        className="w-full h-full object-contain block pointer-events-none select-none transition-opacity duration-150"
      />

      {/* Hover-only ultra-minimal floating controls (invisible when idle) */}
      <div className="absolute top-2 right-2 opacity-0 group-hover:opacity-100 focus-within:opacity-100 transition-opacity flex items-center gap-1">
        <button
          type="button"
          onClick={() => setOpacityIdx((i) => (i + 1) % OPACITY_LEVELS.length)}
          title="Cycle opacity (100% / 78% / 48%)"
          className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white cursor-pointer tabular-nums"
        >
          {Math.round(opacity * 100)}%
        </button>

        <button
          type="button"
          onClick={() => void handleCopyText()}
          disabled={ocrBusy}
          title="Copy text inside screenshot (Offline OCR)"
          className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white disabled:opacity-50 cursor-pointer"
        >
          {ocrBusy ? "…" : "Text"}
        </button>

        <button
          type="button"
          onClick={() => void handleCopyImage()}
          title="Copy screenshot to clipboard"
          className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-200 hover:text-white cursor-pointer"
        >
          Copy
        </button>

        <button
          type="button"
          onClick={() => void getCurrentWindow().close()}
          aria-label="Close pinned screenshot"
          title="Close (Esc)"
          className="slate-btn px-1.5 py-0.5 rounded-md text-[10px] bg-black/82 border border-white/15 text-zinc-300 hover:text-white hover:bg-white/15 cursor-pointer"
        >
          ✕
        </button>
      </div>

      {/* Subtle scroll-zoom readout on hover */}
      <div className="absolute bottom-2 left-2 opacity-0 group-hover:opacity-100 transition-opacity px-1.5 py-0.5 rounded-md text-[9px] bg-black/78 border border-white/12 text-zinc-300 pointer-events-none tabular-nums">
        {Math.round(zoom * 100)}% · Scroll to zoom
      </div>

      {toast && (
        <div
          role="status"
          aria-live="polite"
          className="absolute bottom-2 right-2 px-2 py-0.5 rounded-md text-[10px] bg-black/88 border border-white/18 text-white pointer-events-none"
        >
          {toast}
        </div>
      )}
    </div>
  );
}

export default PinApp;
