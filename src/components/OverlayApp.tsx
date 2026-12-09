import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  applyAnnotationColor,
  applyPixelateBlurRect,
  bakeAnnotatedCropToPng,
  buildArrowHeadPoints,
  createAnnotationId,
  getAnnotationBounds,
  getAnnotationHandles,
  hitTestAnnotation,
  MARKUP_COLORS,
  nextStepNumber,
  normalizeBox,
  resizeAnnotationByHandle,
  translateAnnotation,
  type Annotation,
  type AnnotationHandleId,
  type CssRect,
  type MarkupTool,
} from "../lib/annotations";
import {
  cancelOverlay,
  commitOverlayCrop,
  commitOverlayCropAnnotated,
  detectOverlaySecrets,
  getOverlayContext,
  signalOverlayReady,
  slateAssetUrl,
  type OverlayContext,
  type WindowHitRect,
} from "../lib/tauri";

type ResizeHandle = "nw" | "n" | "ne" | "e" | "se" | "s" | "sw" | "w";

type DragGesture =
  | { kind: "draw-crop"; startX: number; startY: number }
  | { kind: "move-crop"; startX: number; startY: number; origin: CssRect }
  | {
      kind: "resize-crop";
      handle: ResizeHandle;
      startX: number;
      startY: number;
      origin: CssRect;
    }
  | { kind: "draw-ann"; tool: Exclude<MarkupTool, "select" | "text" | "step">; startX: number; startY: number }
  | {
      kind: "move-ann";
      annId: string;
      startX: number;
      startY: number;
      origin: Annotation;
    }
  | {
      kind: "resize-ann";
      annId: string;
      handle: AnnotationHandleId;
      origin: Annotation;
    };

interface TextEditorState {
  id: string | null; // null = new text, string = editing existing text annotation
  x: number;
  y: number;
  value: string;
  color: string;
}

const HANDLES: Array<{
  id: ResizeHandle;
  leftPct: number;
  topPct: number;
  cursor: string;
  label: string;
}> = [
  { id: "nw", leftPct: 0, topPct: 0, cursor: "nwse-resize", label: "Resize top-left corner" },
  { id: "n", leftPct: 50, topPct: 0, cursor: "ns-resize", label: "Resize top edge" },
  { id: "ne", leftPct: 100, topPct: 0, cursor: "nesw-resize", label: "Resize top-right corner" },
  { id: "e", leftPct: 100, topPct: 50, cursor: "ew-resize", label: "Resize right edge" },
  { id: "se", leftPct: 100, topPct: 100, cursor: "nwse-resize", label: "Resize bottom-right corner" },
  { id: "s", leftPct: 50, topPct: 100, cursor: "ns-resize", label: "Resize bottom edge" },
  { id: "sw", leftPct: 0, topPct: 100, cursor: "nesw-resize", label: "Resize bottom-left corner" },
  { id: "w", leftPct: 0, topPct: 50, cursor: "ew-resize", label: "Resize left edge" },
];

function clamp(val: number, min: number, max: number): number {
  return Math.max(min, Math.min(val, max));
}

function normalizeRect(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  maxW: number,
  maxH: number,
): CssRect {
  const left = clamp(Math.min(x1, x2), 0, maxW);
  const top = clamp(Math.min(y1, y2), 0, maxH);
  const right = clamp(Math.max(x1, x2), 0, maxW);
  const bottom = clamp(Math.max(y1, y2), 0, maxH);
  return { x: left, y: top, w: right - left, h: bottom - top };
}

function computeResizedRect(
  origin: CssRect,
  handle: ResizeHandle,
  dx: number,
  dy: number,
  maxW: number,
  maxH: number,
): CssRect {
  let left = origin.x;
  let right = origin.x + origin.w;
  let top = origin.y;
  let bottom = origin.y + origin.h;

  if (handle.includes("w")) left += dx;
  if (handle.includes("e")) right += dx;
  if (handle.includes("n")) top += dy;
  if (handle.includes("s")) bottom += dy;

  return normalizeRect(left, top, right, bottom, maxW, maxH);
}

// --- Crisp 13px Minimalist Icons ---
function SelectIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m4 4 7.07 17 2.51-7.39L21 11.07z" />
    </svg>
  );
}

function PenIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M17 3a2.85 2.83 0 1 1 4 4L7.5 20.5 2 22l1.5-5.5Z" />
    </svg>
  );
}

function LineIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" aria-hidden="true">
      <line x1="5" y1="19" x2="19" y2="5" />
    </svg>
  );
}

function ArrowIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <line x1="5" y1="19" x2="19" y2="5" />
      <polyline points="10 5 19 5 19 14" />
    </svg>
  );
}

function BoxIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="4" y="5" width="16" height="14" rx="1.5" />
    </svg>
  );
}

function HighlightIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="m9 11-6 6v3h9l3-3" />
      <path d="m22 12-4.6 4.6a2 2 0 0 1-2.8 0l-5.2-5.2a2 2 0 0 1 0-2.8L14 4" />
    </svg>
  );
}

function TextIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <polyline points="5 7 5 4 19 4 19 7" />
      <line x1="12" y1="4" x2="12" y2="20" />
      <line x1="9" y1="20" x2="15" y2="20" />
    </svg>
  );
}

function BlurIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="4" y="4" width="6" height="6" rx="1" />
      <rect x="14" y="4" width="6" height="6" rx="1" fill="currentColor" fillOpacity="0.35" />
      <rect x="4" y="14" width="6" height="6" rx="1" fill="currentColor" fillOpacity="0.35" />
      <rect x="14" y="14" width="6" height="6" rx="1" />
    </svg>
  );
}

function StepIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <circle cx="12" cy="12" r="9" />
      <path d="M10.5 9.5 12 8v8" />
    </svg>
  );
}

function AutoBlurIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.9" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M12 3l1.8 4.2L18 9l-4.2 1.8L12 15l-1.8-4.2L6 9l4.2-1.8z" />
      <path d="M19 15l.9 2.1L22 18l-2.1.9L19 21l-.9-2.1L16 18l2.1-.9z" />
    </svg>
  );
}

function PinIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M12 17v5" />
      <path d="M9 10.76a2 2 0 0 1-1.11 1.79l-1.78.9A2 2 0 0 0 5 15.24V16h14v-.76a2 2 0 0 0-1.11-1.79l-1.78-.9A2 2 0 0 1 15 10.76V7a1 1 0 0 1 1-1 2 2 0 0 0 0-4H8a2 2 0 0 0 0 4 1 1 0 0 1 1 1z" />
    </svg>
  );
}

function UndoIcon() {
  return (
    <svg width="13" height="13" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M9 14 4 9l5-5" />
      <path d="M4 9h10.5a5.5 5.5 0 0 1 5.5 5.5a5.5 5.5 0 0 1-5.5 5.5H11" />
    </svg>
  );
}

function CopyIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <rect x="9" y="9" width="13" height="13" rx="2" />
      <path d="M5 15H4a2 2 0 0 1-2-2V4a2 2 0 0 1 2-2h9a2 2 0 0 1 2 2v1" />
    </svg>
  );
}

function SaveIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M19 21H5a2 2 0 0 1-2-2V5a2 2 0 0 1 2-2h11l5 5v11a2 2 0 0 1-2 2z" />
      <polyline points="17 21 17 13 7 13 7 21" />
      <polyline points="7 3 7 8 15 8" />
    </svg>
  );
}

function NoteIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M14 2H6a2 2 0 0 0-2 2v16a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V8z" />
      <polyline points="14 2 14 8 20 8" />
      <line x1="8" y1="13" x2="16" y2="13" />
      <line x1="8" y1="17" x2="13" y2="17" />
    </svg>
  );
}

function CloseIcon() {
  return (
    <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.1" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
      <path d="M18 6 6 18M6 6l12 12" />
    </svg>
  );
}

interface OverlayAppProps {
  monitorIndex: number;
}

export function OverlayApp({ monitorIndex }: OverlayAppProps) {
  const [ctx, setCtx] = useState<OverlayContext | null>(null);
  const [selection, setSelection] = useState<CssRect | null>(null);
  const [hoveredWin, setHoveredWin] = useState<WindowHitRect | null>(null);
  const [isDragging, setIsDragging] = useState(false);
  const [committing, setCommitting] = useState(false);

  // Movable inline vector markup state
  const [activeTool, setActiveTool] = useState<MarkupTool | null>(null);
  const [color, setColor] = useState<string>(MARKUP_COLORS[0].hex);
  const [colorOpen, setColorOpen] = useState(false);
  const [annotations, setAnnotations] = useState<Annotation[]>([]);
  const [draftAnn, setDraftAnn] = useState<Annotation | null>(null);
  const [selectedAnnId, setSelectedAnnId] = useState<string | null>(null);
  const [undoStack, setUndoStack] = useState<Annotation[][]>([]);
  const [, setRedoStack] = useState<Annotation[][]>([]);
  const [textEditor, setTextEditor] = useState<TextEditorState | null>(null);
  const [autoBlurBusy, setAutoBlurBusy] = useState(false);
  const [overlayNotice, setOverlayNotice] = useState("");
  const [viewport, setViewport] = useState(() => ({
    vw: typeof window !== "undefined" ? window.innerWidth : 1920,
    vh: typeof window !== "undefined" ? window.innerHeight : 1080,
  }));
  const noticeTimerRef = useRef<number | undefined>(undefined);

  const surfaceRef = useRef<HTMLDivElement | null>(null);
  const imgRef = useRef<HTMLImageElement | null>(null);
  const blurCanvasRef = useRef<HTMLCanvasElement | null>(null);
  const textInputRef = useRef<HTMLInputElement | null>(null);
  const gestureRef = useRef<DragGesture | null>(null);
  const readySentRef = useRef(false);

  // Keep latest selection, draft & annotations accessible cleanly inside async & pointer-up handlers
  const selectionRef = useRef<CssRect | null>(selection);
  selectionRef.current = selection;
  const annotationsRef = useRef<Annotation[]>(annotations);
  annotationsRef.current = annotations;
  const draftAnnRef = useRef<Annotation | null>(draftAnn);
  draftAnnRef.current = draftAnn;

  useEffect(() => {
    let active = true;
    getOverlayContext(monitorIndex)
      .then((data) => {
        if (active) setCtx(data);
      })
      .catch(() => {
        void cancelOverlay();
      });

    return () => {
      active = false;
      window.clearTimeout(noticeTimerRef.current);
    };
  }, [monitorIndex]);

  // Keep SVG viewBox, physical-pixel scaling, and toolbar clamps synced if Windows fires WM_DPICHANGED
  useEffect(() => {
    const onResize = () => {
      setViewport({
        vw: Math.max(1, window.innerWidth),
        vh: Math.max(1, window.innerHeight),
      });
    };
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    if (textEditor) {
      requestAnimationFrame(() => textInputRef.current?.focus());
    }
  }, [textEditor]);

  const pushHistory = useCallback((snapshot: Annotation[]) => {
    setUndoStack((prev) => [...prev.slice(-39), snapshot]);
    setRedoStack([]);
  }, []);

  const handleUndo = useCallback(() => {
    setUndoStack((prev) => {
      if (prev.length === 0) return prev;
      const last = prev[prev.length - 1];
      setRedoStack((r) => [...r, annotationsRef.current]);
      setAnnotations(last);
      setSelectedAnnId(null);
      return prev.slice(0, -1);
    });
  }, []);

  const handleRedo = useCallback(() => {
    setRedoStack((prev) => {
      if (prev.length === 0) return prev;
      const next = prev[prev.length - 1];
      setUndoStack((u) => [...u, annotationsRef.current]);
      setAnnotations(next);
      setSelectedAnnId(null);
      return prev.slice(0, -1);
    });
  }, []);

  const commitTextEditor = useCallback((): Annotation[] => {
    if (!textEditor) return annotationsRef.current;
    const trimmed = textEditor.value.trim();
    const current = annotationsRef.current;

    if (!trimmed) {
      setTextEditor(null);
      if (textEditor.id) {
        pushHistory(current);
        const next = current.filter((a) => a.id !== textEditor.id);
        annotationsRef.current = next;
        setAnnotations(next);
        setSelectedAnnId(null);
        return next;
      }
      return current;
    }

    pushHistory(current);
    let next: Annotation[];
    if (textEditor.id) {
      next = current.map((a) =>
        a.id === textEditor.id && a.kind === "text"
          ? { ...a, text: trimmed, color: textEditor.color }
          : a,
      );
      setSelectedAnnId(textEditor.id);
    } else {
      const created: Annotation = {
        id: createAnnotationId(),
        kind: "text",
        color: textEditor.color,
        fontSize: 18,
        x: textEditor.x,
        y: textEditor.y,
        text: trimmed,
      };
      next = [...current, created];
      setSelectedAnnId(created.id);
    }

    annotationsRef.current = next;
    setAnnotations(next);
    setTextEditor(null);
    return next;
  }, [textEditor, pushHistory]);

  const toPhysicalRect = useCallback(
    (rect: CssRect) => {
      const vw = Math.max(1, window.innerWidth);
      const vh = Math.max(1, window.innerHeight);
      const physW = ctx?.physicalWidth ?? vw;
      const physH = ctx?.physicalHeight ?? vh;
      const sx = physW / vw;
      const sy = physH / vh;

      return {
        x: Math.round(rect.x * sx),
        y: Math.round(rect.y * sy),
        width: Math.max(1, Math.round(rect.w * sx)),
        height: Math.max(1, Math.round(rect.h * sy)),
      };
    },
    [ctx],
  );

  const toCssRect = useCallback(
    (win: WindowHitRect): CssRect => {
      const vw = Math.max(1, window.innerWidth);
      const vh = Math.max(1, window.innerHeight);
      const physW = Math.max(1, ctx?.physicalWidth ?? vw);
      const physH = Math.max(1, ctx?.physicalHeight ?? vh);
      const sx = vw / physW;
      const sy = vh / physH;
      return {
        x: win.x * sx,
        y: win.y * sy,
        w: win.width * sx,
        h: win.height * sy,
      };
    },
    [ctx],
  );

  const showOverlayNotice = useCallback((msg: string) => {
    setOverlayNotice(msg);
    window.clearTimeout(noticeTimerRef.current);
    noticeTimerRef.current = window.setTimeout(() => setOverlayNotice(""), 2200);
  }, []);

  const commitPhysical = useCallback(
    async (
      phys: { x: number; y: number; width: number; height: number },
      copyToClipboard: boolean,
      openNote = false,
      cropCssForBake?: CssRect,
      annotationsForBake?: Annotation[],
      pinAfterSave = false,
    ) => {
      if (!ctx || committing || phys.width < 2 || phys.height < 2) return;
      setCommitting(true);
      try {
        const list = annotationsForBake ?? [];
        if (list.length > 0 && cropCssForBake && imgRef.current) {
          const pngBytes = await bakeAnnotatedCropToPng(
            imgRef.current,
            cropCssForBake,
            phys,
            list,
          );
          const hasBlur = list.some((a) => a.kind === "blur");
          await commitOverlayCropAnnotated(
            {
              monitorIndex: ctx.monitorIndex,
              x: phys.x,
              y: phys.y,
              width: phys.width,
              height: phys.height,
              copyToClipboard,
              openNote,
              pinAfterSave,
              hasBlur,
              annotationsJson: JSON.stringify(list),
            },
            pngBytes,
          );
        } else {
          await commitOverlayCrop({
            monitorIndex: ctx.monitorIndex,
            x: phys.x,
            y: phys.y,
            width: phys.width,
            height: phys.height,
            copyToClipboard,
            openNote,
            pinAfterSave,
          });
        }
      } catch {
        setCommitting(false);
        await cancelOverlay();
      }
    },
    [ctx, committing],
  );

  const commitCurrentSelection = useCallback(
    async (copyToClipboard: boolean, openNote = false, pinAfterSave = false) => {
      if (!selection || selection.w < 3 || selection.h < 3) return;
      const finalAnnotations = textEditor
        ? commitTextEditor()
        : annotationsRef.current;
      await commitPhysical(
        toPhysicalRect(selection),
        copyToClipboard,
        openNote,
        selection,
        finalAnnotations,
        pinAfterSave,
      );
    },
    [selection, textEditor, commitTextEditor, toPhysicalRect, commitPhysical],
  );

  const handleOverlayAutoBlur = useCallback(async () => {
    if (!ctx || !selection || selection.w < 6 || selection.h < 6 || autoBlurBusy) {
      return;
    }
    const selSnapshot: CssRect = { ...selection };
    setAutoBlurBusy(true);
    try {
      const phys = toPhysicalRect(selSnapshot);
      const plan = await detectOverlaySecrets({
        monitorIndex: ctx.monitorIndex,
        x: phys.x,
        y: phys.y,
        width: phys.width,
        height: phys.height,
      });

      // Discard stale OCR result if user moved, resized, or cleared the crop while OCR was running
      const currentSel = selectionRef.current;
      if (
        !currentSel ||
        Math.abs(currentSel.x - selSnapshot.x) > 1 ||
        Math.abs(currentSel.y - selSnapshot.y) > 1 ||
        Math.abs(currentSel.w - selSnapshot.w) > 1 ||
        Math.abs(currentSel.h - selSnapshot.h) > 1
      ) {
        return;
      }

      if (plan.rects.length === 0) {
        showOverlayNotice("No secrets detected");
        return;
      }

      const cssPerPhysX = selSnapshot.w / Math.max(1, phys.width);
      const cssPerPhysY = selSnapshot.h / Math.max(1, phys.height);

      const existingBlurs = annotationsRef.current.filter(
        (a): a is Extract<Annotation, { kind: "blur" }> => a.kind === "blur",
      );

      const candidates: Annotation[] = plan.rects
        .map((r) => ({
          id: createAnnotationId(),
          kind: "blur" as const,
          x: selSnapshot.x + r.x * cssPerPhysX,
          y: selSnapshot.y + r.y * cssPerPhysY,
          w: Math.max(8, r.width * cssPerPhysX),
          h: Math.max(8, r.height * cssPerPhysY),
          blockSize: 11,
        }))
        .filter((cand) => {
          // Deduplicate against already-placed blur rects when user clicks Auto-Blur twice
          const candArea = cand.w * cand.h;
          return !existingBlurs.some((eb) => {
            const ix = Math.max(0, Math.min(eb.x + eb.w, cand.x + cand.w) - Math.max(eb.x, cand.x));
            const iy = Math.max(0, Math.min(eb.y + eb.h, cand.y + cand.h) - Math.max(eb.y, cand.y));
            return (ix * iy) / Math.max(1, candArea) >= 0.65;
          });
        });

      if (candidates.length === 0) {
        showOverlayNotice("Secrets already blurred");
        return;
      }

      pushHistory(annotationsRef.current);
      setAnnotations((prev) => [...prev, ...candidates]);
      showOverlayNotice(
        `Blurred ${candidates.length} ${candidates.length === 1 ? "secret" : "secrets"}`,
      );
    } catch {
      showOverlayNotice("Auto-Blur unavailable");
    } finally {
      setAutoBlurBusy(false);
    }
  }, [ctx, selection, autoBlurBusy, toPhysicalRect, pushHistory, showOverlayNotice]);

  // Live 60fps pixelation preview for Blur rectangles inside the active crop box
  const activeBlurs = useMemo(() => {
    const all = draftAnn?.kind === "blur" ? [...annotations, draftAnn] : annotations;
    return all.filter((a): a is Extract<Annotation, { kind: "blur" }> => a.kind === "blur");
  }, [annotations, draftAnn]);

  useEffect(() => {
    const canvas = blurCanvasRef.current;
    const img = imgRef.current;
    if (!canvas || !img || !selection || !ctx || selection.w < 2 || selection.h < 2) {
      return;
    }

    const dpr = Math.min(2, window.devicePixelRatio || 1);
    const cw = Math.max(1, Math.round(selection.w * dpr));
    const ch = Math.max(1, Math.round(selection.h * dpr));
    if (canvas.width !== cw || canvas.height !== ch) {
      canvas.width = cw;
      canvas.height = ch;
    }

    const c2d = canvas.getContext("2d", { willReadFrequently: true });
    if (!c2d) return;
    c2d.clearRect(0, 0, cw, ch);
    if (activeBlurs.length === 0 || !img.complete || img.naturalWidth === 0) {
      return;
    }

    const vw = Math.max(1, window.innerWidth);
    const vh = Math.max(1, window.innerHeight);
    const physPerCssX = ctx.physicalWidth / vw;
    const physPerCssY = ctx.physicalHeight / vh;

    for (const blur of activeBlurs) {
      const localX = blur.x - selection.x;
      const localY = blur.y - selection.y;
      const ix = clamp(localX, 0, selection.w);
      const iy = clamp(localY, 0, selection.h);
      const ir = clamp(localX + blur.w, 0, selection.w);
      const ib = clamp(localY + blur.h, 0, selection.h);
      const iw = ir - ix;
      const ih = ib - iy;
      if (iw < 2 || ih < 2) continue;

      const srcX = (selection.x + ix) * physPerCssX;
      const srcY = (selection.y + iy) * physPerCssY;
      const srcW = iw * physPerCssX;
      const srcH = ih * physPerCssY;

      const dstX = ix * dpr;
      const dstY = iy * dpr;
      const dstW = iw * dpr;
      const dstH = ih * dpr;

      c2d.drawImage(img, srcX, srcY, srcW, srcH, dstX, dstY, dstW, dstH);
      applyPixelateBlurRect(c2d, dstX, dstY, dstW, dstH, blur.blockSize * dpr);
    }
  }, [activeBlurs, selection, ctx]);

  // Global keyboard shortcuts inside the frozen overlay
  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      // While editing inline text, let the input handle typing & Esc/Enter cleanly
      if (textEditor) {
        return;
      }

      if (event.key === "Escape") {
        event.preventDefault();
        if (colorOpen) {
          setColorOpen(false);
          return;
        }
        if (selectedAnnId) {
          setSelectedAnnId(null);
          return;
        }
        void cancelOverlay();
        return;
      }

      if (ctx?.mode !== "crop" || !selection || selection.w < 3 || selection.h < 3) {
        return;
      }

      const mod = event.ctrlKey || event.metaKey;
      const lower = event.key.toLowerCase();

      if (mod && lower === "z") {
        event.preventDefault();
        if (event.shiftKey) handleRedo();
        else handleUndo();
        return;
      }
      if (mod && lower === "y") {
        event.preventDefault();
        handleRedo();
        return;
      }
      if (event.key === "Enter" || (mod && lower === "c")) {
        event.preventDefault();
        void commitCurrentSelection(true, false);
        return;
      }
      if (mod && lower === "s") {
        event.preventDefault();
        void commitCurrentSelection(false, false);
        return;
      }

      if ((event.key === "Delete" || event.key === "Backspace") && selectedAnnId) {
        event.preventDefault();
        pushHistory(annotationsRef.current);
        setAnnotations((prev) => prev.filter((a) => a.id !== selectedAnnId));
        setSelectedAnnId(null);
        return;
      }

      // Single-key tool shortcuts (when no modifier key is held)
      if (!mod && !event.altKey) {
        const toolMap: Record<string, MarkupTool> = {
          v: "select",
          p: "pen",
          l: "line",
          a: "arrow",
          r: "box",
          h: "highlight",
          t: "text",
          s: "step",
          b: "blur",
        };
        if (lower in toolMap) {
          event.preventDefault();
          const nextTool = toolMap[lower];
          setActiveTool((cur) => (cur === nextTool ? null : nextTool));
          setColorOpen(false);
          return;
        }
        if (lower === "x") {
          event.preventDefault();
          void handleOverlayAutoBlur();
          return;
        }
        if (lower === "n") {
          event.preventDefault();
          void commitCurrentSelection(false, true, false);
          return;
        }
        if (lower === "i") {
          event.preventDefault();
          void commitCurrentSelection(false, false, true);
          return;
        }
      }

      const step = event.shiftKey ? 10 : 1;
      if (
        event.key === "ArrowLeft" ||
        event.key === "ArrowRight" ||
        event.key === "ArrowUp" ||
        event.key === "ArrowDown"
      ) {
        event.preventDefault();
        const dx =
          event.key === "ArrowLeft" ? -step : event.key === "ArrowRight" ? step : 0;
        const dy =
          event.key === "ArrowUp" ? -step : event.key === "ArrowDown" ? step : 0;

        if (selectedAnnId) {
          setAnnotations((prev) =>
            prev.map((a) => (a.id === selectedAnnId ? translateAnnotation(a, dx, dy) : a)),
          );
          return;
        }

        const vw = window.innerWidth;
        const vh = window.innerHeight;
        setSelection((prev) => {
          if (!prev) return prev;
          return {
            ...prev,
            x: clamp(prev.x + dx, 0, Math.max(0, vw - prev.w)),
            y: clamp(prev.y + dy, 0, Math.max(0, vh - prev.h)),
          };
        });
      }
    };

    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [
    ctx,
    selection,
    textEditor,
    colorOpen,
    selectedAnnId,
    handleUndo,
    handleRedo,
    pushHistory,
    commitCurrentSelection,
    handleOverlayAutoBlur,
  ]);

  const handleImageLoad = () => {
    if (readySentRef.current || !ctx) return;
    readySentRef.current = true;
    void signalOverlayReady(`overlay-${ctx.monitorIndex}`);
  };

  useEffect(() => {
    if (!ctx) return;
    const fallbackTimer = window.setTimeout(() => {
      if (!readySentRef.current) {
        readySentRef.current = true;
        void signalOverlayReady(`overlay-${ctx.monitorIndex}`);
      }
    }, 1200);
    return () => window.clearTimeout(fallbackTimer);
  }, [ctx]);

  // --- Window Picker Mode helper ---
  const findWindowUnderPointer = (
    clientX: number,
    clientY: number,
  ): WindowHitRect | null => {
    if (!ctx || ctx.windows.length === 0) return null;
    const vw = Math.max(1, window.innerWidth);
    const vh = Math.max(1, window.innerHeight);
    const px = (clientX / vw) * ctx.physicalWidth;
    const py = (clientY / vh) * ctx.physicalHeight;

    for (const w of ctx.windows) {
      if (px >= w.x && px <= w.x + w.width && py >= w.y && py <= w.y + w.height) {
        return w;
      }
    }
    return null;
  };

  const handleSelectColor = (hex: string) => {
    setColor(hex);
    setColorOpen(false);
    if (selectedAnnId) {
      pushHistory(annotationsRef.current);
      setAnnotations((prev) =>
        prev.map((a) => (a.id === selectedAnnId ? applyAnnotationColor(a, hex) : a)),
      );
    }
  };

  // --- Pointer gestures (pointer capture per Modern Web Guidance) ---
  const onSurfacePointerDown = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!ctx || committing) return;
    if ((event.target as HTMLElement).closest("[data-overlay-control='true']")) {
      return;
    }

    if (colorOpen) setColorOpen(false);

    if (event.button === 2) {
      event.preventDefault();
      if (textEditor) {
        setTextEditor(null);
        return;
      }
      if (activeTool) {
        setActiveTool(null);
        setSelectedAnnId(null);
        return;
      }
      if (ctx.mode === "crop" && selection) {
        setSelection(null);
        setAnnotations([]);
        setUndoStack([]);
        setRedoStack([]);
        setSelectedAnnId(null);
      } else {
        void cancelOverlay();
      }
      return;
    }

    if (event.button !== 0) return;

    if (textEditor) {
      commitTextEditor();
      return;
    }

    if (ctx.mode === "window") {
      const target = findWindowUnderPointer(event.clientX, event.clientY);
      if (target) {
        void commitPhysical(
          { x: target.x, y: target.y, width: target.width, height: target.height },
          true,
        );
      } else {
        void commitPhysical(
          { x: 0, y: 0, width: ctx.physicalWidth, height: ctx.physicalHeight },
          true,
        );
      }
      return;
    }

    // 1. Check crop-box 8 resize handles first (always accessible even while annotating)
    const cropHandleEl = (event.target as HTMLElement).closest<HTMLElement>(
      "[data-resize-handle]",
    );
    const cropHandleId = cropHandleEl?.dataset.resizeHandle as ResizeHandle | undefined;
    if (cropHandleId && selection) {
      gestureRef.current = {
        kind: "resize-crop",
        handle: cropHandleId,
        startX: event.clientX,
        startY: event.clientY,
        origin: selection,
      };
      setIsDragging(true);
      surfaceRef.current?.setPointerCapture(event.pointerId);
      return;
    }

    // 2. Check selected vector annotation endpoint/corner handles
    const annHandleEl = (event.target as HTMLElement).closest<HTMLElement>(
      "[data-ann-handle]",
    );
    const annHandleId = annHandleEl?.dataset.annHandle as AnnotationHandleId | undefined;
    if (annHandleId && selectedAnnId) {
      const targetAnn = annotationsRef.current.find((a) => a.id === selectedAnnId);
      if (targetAnn) {
        pushHistory(annotationsRef.current);
        gestureRef.current = {
          kind: "resize-ann",
          annId: targetAnn.id,
          handle: annHandleId,
          origin: targetAnn,
        };
        setIsDragging(true);
        surfaceRef.current?.setPointerCapture(event.pointerId);
        return;
      }
    }

    const insideCrop =
      selection !== null &&
      event.clientX >= selection.x &&
      event.clientX <= selection.x + selection.w &&
      event.clientY >= selection.y &&
      event.clientY <= selection.y + selection.h;

    // 3. Markup tool actions inside the crop box
    if (insideCrop && selection && activeTool) {
      if (activeTool === "select") {
        const hit = hitTestAnnotation(
          annotationsRef.current,
          event.clientX,
          event.clientY,
        );
        if (hit) {
          setSelectedAnnId(hit.id);
          pushHistory(annotationsRef.current);
          gestureRef.current = {
            kind: "move-ann",
            annId: hit.id,
            startX: event.clientX,
            startY: event.clientY,
            origin: hit,
          };
          setIsDragging(true);
          surfaceRef.current?.setPointerCapture(event.pointerId);
          return;
        }
        setSelectedAnnId(null);
        // Dragging empty crop space in Select mode gently moves the crop box
        gestureRef.current = {
          kind: "move-crop",
          startX: event.clientX,
          startY: event.clientY,
          origin: selection,
        };
        setIsDragging(true);
        surfaceRef.current?.setPointerCapture(event.pointerId);
        return;
      }

      if (activeTool === "text") {
        const hit = hitTestAnnotation(
          annotationsRef.current,
          event.clientX,
          event.clientY,
        );
        if (hit && hit.kind === "text") {
          setTextEditor({
            id: hit.id,
            x: hit.x,
            y: hit.y,
            value: hit.text,
            color: hit.color,
          });
          setSelectedAnnId(hit.id);
          return;
        }
        setTextEditor({
          id: null,
          x: event.clientX,
          y: event.clientY + 6,
          value: "",
          color,
        });
        setSelectedAnnId(null);
        return;
      }

      if (activeTool === "step") {
        const hit = hitTestAnnotation(
          annotationsRef.current,
          event.clientX,
          event.clientY,
        );
        if (hit && hit.kind === "step") {
          setSelectedAnnId(hit.id);
          pushHistory(annotationsRef.current);
          gestureRef.current = {
            kind: "move-ann",
            annId: hit.id,
            startX: event.clientX,
            startY: event.clientY,
            origin: hit,
          };
          setIsDragging(true);
          surfaceRef.current?.setPointerCapture(event.pointerId);
          return;
        }

        const badge: Annotation = {
          id: createAnnotationId(),
          kind: "step",
          color,
          x: event.clientX,
          y: event.clientY,
          step: nextStepNumber(annotationsRef.current),
          radius: 13,
        };
        pushHistory(annotationsRef.current);
        setAnnotations((prev) => [...prev, badge]);
        setSelectedAnnId(badge.id);
        return;
      }

      // Drawing tools: Pen, Line, Arrow, Box, Highlight, Blur
      const id = createAnnotationId();
      const x = event.clientX;
      const y = event.clientY;
      let initialDraft: Annotation;

      if (activeTool === "pen") {
        initialDraft = {
          id,
          kind: "pen",
          color,
          strokeWidth: 3,
          points: [{ x, y }],
        };
      } else if (activeTool === "highlight") {
        initialDraft = {
          id,
          kind: "highlight",
          color: color === "#18181b" ? "#f59e0b" : color,
          strokeWidth: 16,
          points: [{ x, y }],
        };
      } else if (activeTool === "line") {
        initialDraft = {
          id,
          kind: "line",
          color,
          strokeWidth: 3,
          x1: x,
          y1: y,
          x2: x,
          y2: y,
        };
      } else if (activeTool === "arrow") {
        initialDraft = {
          id,
          kind: "arrow",
          color,
          strokeWidth: 3,
          x1: x,
          y1: y,
          x2: x,
          y2: y,
        };
      } else if (activeTool === "box") {
        initialDraft = {
          id,
          kind: "box",
          color,
          strokeWidth: 2.5,
          x,
          y,
          w: 0,
          h: 0,
        };
      } else {
        initialDraft = {
          id,
          kind: "blur",
          x,
          y,
          w: 0,
          h: 0,
          blockSize: 11,
        };
      }

      setSelectedAnnId(null);
      setDraftAnn(initialDraft);
      gestureRef.current = {
        kind: "draw-ann",
        tool: activeTool,
        startX: x,
        startY: y,
      };
      setIsDragging(true);
      surfaceRef.current?.setPointerCapture(event.pointerId);
      return;
    }

    // 4. Default Crop Mode (no markup tool active): move existing crop box or draw a new one
    if (insideCrop && selection) {
      const hit = hitTestAnnotation(
        annotationsRef.current,
        event.clientX,
        event.clientY,
      );
      if (hit) {
        // Clicking an existing vector object lets you move it immediately!
        setSelectedAnnId(hit.id);
        pushHistory(annotationsRef.current);
        gestureRef.current = {
          kind: "move-ann",
          annId: hit.id,
          startX: event.clientX,
          startY: event.clientY,
          origin: hit,
        };
      } else {
        setSelectedAnnId(null);
        gestureRef.current = {
          kind: "move-crop",
          startX: event.clientX,
          startY: event.clientY,
          origin: selection,
        };
      }
    } else {
      setActiveTool(null);
      setSelectedAnnId(null);
      setAnnotations([]);
      setUndoStack([]);
      setRedoStack([]);
      gestureRef.current = {
        kind: "draw-crop",
        startX: event.clientX,
        startY: event.clientY,
      };
      setSelection({ x: event.clientX, y: event.clientY, w: 0, h: 0 });
    }

    setIsDragging(true);
    surfaceRef.current?.setPointerCapture(event.pointerId);
  };

  const onSurfacePointerMove = (event: React.PointerEvent<HTMLDivElement>) => {
    if (!ctx || committing) return;

    if (ctx.mode === "window") {
      setHoveredWin(findWindowUnderPointer(event.clientX, event.clientY));
      return;
    }

    const gesture = gestureRef.current;
    if (!gesture) return;

    const vw = window.innerWidth;
    const vh = window.innerHeight;

    if (gesture.kind === "draw-crop") {
      setSelection(
        normalizeRect(gesture.startX, gesture.startY, event.clientX, event.clientY, vw, vh),
      );
    } else if (gesture.kind === "move-crop") {
      const dx = event.clientX - gesture.startX;
      const dy = event.clientY - gesture.startY;
      setSelection({
        ...gesture.origin,
        x: clamp(gesture.origin.x + dx, 0, Math.max(0, vw - gesture.origin.w)),
        y: clamp(gesture.origin.y + dy, 0, Math.max(0, vh - gesture.origin.h)),
      });
    } else if (gesture.kind === "resize-crop") {
      const dx = event.clientX - gesture.startX;
      const dy = event.clientY - gesture.startY;
      setSelection(computeResizedRect(gesture.origin, gesture.handle, dx, dy, vw, vh));
    } else if (gesture.kind === "move-ann") {
      const dx = event.clientX - gesture.startX;
      const dy = event.clientY - gesture.startY;
      const moved = translateAnnotation(gesture.origin, dx, dy);
      setAnnotations((prev) =>
        prev.map((a) => (a.id === gesture.annId ? moved : a)),
      );
    } else if (gesture.kind === "resize-ann") {
      const cx = selection
        ? clamp(event.clientX, selection.x, selection.x + selection.w)
        : event.clientX;
      const cy = selection
        ? clamp(event.clientY, selection.y, selection.y + selection.h)
        : event.clientY;
      setAnnotations((prev) =>
        prev.map((a) =>
          a.id === gesture.annId
            ? resizeAnnotationByHandle(a, gesture.handle, cx, cy)
            : a,
        ),
      );
    } else if (gesture.kind === "draw-ann") {
      const cx = selection
        ? clamp(event.clientX, selection.x, selection.x + selection.w)
        : event.clientX;
      const cy = selection
        ? clamp(event.clientY, selection.y, selection.y + selection.h)
        : event.clientY;

      setDraftAnn((prev) => {
        if (!prev) return prev;
        if (prev.kind === "pen" || prev.kind === "highlight") {
          const last = prev.points[prev.points.length - 1];
          if (last && Math.hypot(cx - last.x, cy - last.y) < 2) return prev;
          return { ...prev, points: [...prev.points, { x: cx, y: cy }] };
        }
        if (prev.kind === "line" || prev.kind === "arrow") {
          return { ...prev, x2: cx, y2: cy };
        }
        if (prev.kind === "box" || prev.kind === "blur") {
          const r = normalizeBox(gesture.startX, gesture.startY, cx, cy);
          return { ...prev, x: r.x, y: r.y, w: r.w, h: r.h };
        }
        return prev;
      });
    }
  };

  const finishGesture = () => {
    const gesture = gestureRef.current;
    if (!gesture) return;
    gestureRef.current = null;
    setIsDragging(false);

    if (gesture.kind === "draw-crop") {
      setSelection((prev) => (prev && (prev.w < 4 || prev.h < 4) ? null : prev));
      return;
    }

    if (gesture.kind === "draw-ann") {
      const finished = draftAnnRef.current;
      setDraftAnn(null);
      if (!finished) return;

      const isValid =
        finished.kind === "pen" || finished.kind === "highlight"
          ? finished.points.length >= 2
          : finished.kind === "line" || finished.kind === "arrow"
            ? Math.hypot(finished.x2 - finished.x1, finished.y2 - finished.y1) >= 4
            : finished.kind === "box" || finished.kind === "blur"
              ? finished.w >= 4 && finished.h >= 4
              : true;

      if (isValid) {
        pushHistory(annotationsRef.current);
        setAnnotations((prev) => [...prev, finished]);
        setSelectedAnnId(finished.id);
      }
    }
  };

  if (!ctx) {
    return <div className="w-screen h-screen bg-black" />;
  }

  const bmpUrl = slateAssetUrl(`capture/${ctx.sessionId}/${ctx.monitorIndex}.bmp`);
  const activeCutout: CssRect | null =
    ctx.mode === "window"
      ? hoveredWin
        ? toCssRect(hoveredWin)
        : null
      : selection && selection.w >= 2 && selection.h >= 2
        ? selection
        : null;

  const livePhys =
    ctx.mode === "window" && hoveredWin
      ? { width: hoveredWin.width, height: hoveredWin.height }
      : selection
        ? toPhysicalRect(selection)
        : null;

  const { vw, vh } = viewport;

  const badgeLeft = activeCutout ? clamp(activeCutout.x, 8, Math.max(8, vw - 170)) : 8;
  const badgeTop = activeCutout
    ? activeCutout.y >= 34
      ? activeCutout.y - 30
      : activeCutout.y + 8
    : 8;

  const toolbarWidthEst = Math.min(684, Math.max(240, vw - 16));
  const toolbarHeightEst = 36;
  const showCropToolbar =
    ctx.mode === "crop" &&
    !isDragging &&
    activeCutout !== null &&
    activeCutout.w >= 4 &&
    activeCutout.h >= 4;

  const toolbarLeft = activeCutout
    ? clamp(
        activeCutout.x + activeCutout.w - toolbarWidthEst,
        8,
        Math.max(8, vw - toolbarWidthEst - 8),
      )
    : 8;
  const toolbarBelowFits = activeCutout
    ? activeCutout.y + activeCutout.h + toolbarHeightEst + 12 <= vh
    : true;
  const toolbarTop = activeCutout
    ? toolbarBelowFits
      ? activeCutout.y + activeCutout.h + 8
      : activeCutout.y >= toolbarHeightEst + 12
        ? activeCutout.y - toolbarHeightEst - 8
        : clamp(
            activeCutout.y + activeCutout.h - toolbarHeightEst - 8,
            8,
            vh - toolbarHeightEst - 8,
          )
    : 8;

  const visibleVectorAnnotations = draftAnn
    ? [...annotations, draftAnn]
    : annotations;
  const selectedAnn = selectedAnnId
    ? annotations.find((a) => a.id === selectedAnnId) ?? null
    : null;
  const selectedHandles = selectedAnn ? getAnnotationHandles(selectedAnn) : [];
  const selectedBounds = selectedAnn ? getAnnotationBounds(selectedAnn) : null;

  const cropCursorClass =
    ctx.mode === "window"
      ? "cursor-pointer"
      : activeTool === "text"
        ? "cursor-text"
        : activeTool === "select"
          ? "cursor-default"
          : activeTool
            ? "cursor-crosshair"
            : "cursor-crosshair";

  const markupToolButtons: Array<{
    id: MarkupTool;
    title: string;
    icon: React.ReactNode;
  }> = [
    { id: "select", title: "Select & Move vector object (V)", icon: <SelectIcon /> },
    { id: "pen", title: "Pen (P)", icon: <PenIcon /> },
    { id: "line", title: "Line (L)", icon: <LineIcon /> },
    { id: "arrow", title: "Arrow (A)", icon: <ArrowIcon /> },
    { id: "box", title: "Box (R)", icon: <BoxIcon /> },
    { id: "highlight", title: "Highlighter (H)", icon: <HighlightIcon /> },
    { id: "text", title: "Text (T)", icon: <TextIcon /> },
    { id: "step", title: "Step Badge 1, 2, 3 (S)", icon: <StepIcon /> },
    { id: "blur", title: "Blur sensitive area (B)", icon: <BlurIcon /> },
  ];

  return (
    <div
      ref={surfaceRef}
      onPointerDown={onSurfacePointerDown}
      onPointerMove={onSurfacePointerMove}
      onPointerUp={finishGesture}
      onLostPointerCapture={finishGesture}
      onContextMenu={(e) => e.preventDefault()}
      className={`crop-surface fixed inset-0 w-screen h-screen overflow-hidden ${cropCursorClass}`}
    >
      {/* 1. Pixel-exact 1:1 frozen monitor image (CORS enabled for untainted canvas blur/baking) */}
      <img
        ref={imgRef}
        src={bmpUrl}
        crossOrigin="anonymous"
        alt=""
        onLoad={handleImageLoad}
        onError={() => void cancelOverlay()}
        draggable={false}
        className="fixed inset-0 w-screen h-screen block pointer-events-none select-none"
      />

      {/* 2. Live Pixelation Blur Layer clipped to the active crop box */}
      {ctx.mode === "crop" && activeCutout && (
        <canvas
          ref={blurCanvasRef}
          style={{
            left: `${activeCutout.x}px`,
            top: `${activeCutout.y}px`,
            width: `${activeCutout.w}px`,
            height: `${activeCutout.h}px`,
          }}
          className="fixed pointer-events-none"
        />
      )}

      {/* 3. Live Movable Vector Annotations SVG Layer (clipped to crop box) */}
      {ctx.mode === "crop" && activeCutout && (
        <svg
          width={vw}
          height={vh}
          viewBox={`0 0 ${vw} ${vh}`}
          className="fixed inset-0 w-screen h-screen pointer-events-none overflow-visible"
        >
          <defs>
            <clipPath id="slate-crop-clip">
              <rect
                x={activeCutout.x}
                y={activeCutout.y}
                width={activeCutout.w}
                height={activeCutout.h}
              />
            </clipPath>
          </defs>

          <g clipPath="url(#slate-crop-clip)">
            {visibleVectorAnnotations.map((ann) => {
              if (ann.kind === "blur") {
                return (
                  <rect
                    key={ann.id}
                    x={ann.x}
                    y={ann.y}
                    width={ann.w}
                    height={ann.h}
                    fill="none"
                    stroke={
                      ann.id === selectedAnnId
                        ? "rgba(255,255,255,0.85)"
                        : "rgba(255,255,255,0.28)"
                    }
                    strokeWidth={1}
                    strokeDasharray="4 3"
                  />
                );
              }
              if (ann.kind === "highlight" || ann.kind === "pen") {
                const pts = ann.points.map((p) => `${p.x},${p.y}`).join(" ");
                return (
                  <polyline
                    key={ann.id}
                    points={pts}
                    fill="none"
                    stroke={ann.color}
                    strokeWidth={ann.strokeWidth}
                    strokeOpacity={ann.kind === "highlight" ? 0.36 : 1}
                    strokeLinecap="round"
                    strokeLinejoin="round"
                  />
                );
              }
              if (ann.kind === "line") {
                return (
                  <line
                    key={ann.id}
                    x1={ann.x1}
                    y1={ann.y1}
                    x2={ann.x2}
                    y2={ann.y2}
                    stroke={ann.color}
                    strokeWidth={ann.strokeWidth}
                    strokeLinecap="round"
                  />
                );
              }
              if (ann.kind === "arrow") {
                const head = buildArrowHeadPoints(
                  ann.x1,
                  ann.y1,
                  ann.x2,
                  ann.y2,
                  Math.max(12, ann.strokeWidth * 4.5),
                );
                return (
                  <g
                    key={ann.id}
                    stroke={ann.color}
                    strokeWidth={ann.strokeWidth}
                    strokeLinecap="round"
                    strokeLinejoin="round"
                    fill="none"
                  >
                    <line x1={ann.x1} y1={ann.y1} x2={ann.x2} y2={ann.y2} />
                    <polyline
                      points={`${head.leftX},${head.leftY} ${ann.x2},${ann.y2} ${head.rightX},${head.rightY}`}
                    />
                  </g>
                );
              }
              if (ann.kind === "box") {
                return (
                  <rect
                    key={ann.id}
                    x={ann.x}
                    y={ann.y}
                    width={ann.w}
                    height={ann.h}
                    fill="none"
                    stroke={ann.color}
                    strokeWidth={ann.strokeWidth}
                    strokeLinejoin="round"
                  />
                );
              }
              if (ann.kind === "text") {
                if (textEditor?.id === ann.id) return null;
                return (
                  <text
                    key={ann.id}
                    x={ann.x}
                    y={ann.y}
                    fill={ann.color}
                    fontSize={ann.fontSize}
                    fontWeight={600}
                    style={{
                      filter: "drop-shadow(0 1px 3px rgba(0, 0, 0, 0.75))",
                    }}
                  >
                    {ann.text}
                  </text>
                );
              }
              if (ann.kind === "step") {
                const isLight = ann.color.toLowerCase() === "#ffffff";
                return (
                  <g
                    key={ann.id}
                    style={{
                      filter: "drop-shadow(0 2px 4px rgba(0, 0, 0, 0.52))",
                    }}
                  >
                    <circle
                      cx={ann.x}
                      cy={ann.y}
                      r={ann.radius}
                      fill={ann.color}
                      stroke={isLight ? "rgba(0,0,0,0.72)" : "rgba(255,255,255,0.92)"}
                      strokeWidth={1.8}
                    />
                    <text
                      x={ann.x}
                      y={ann.y}
                      textAnchor="middle"
                      dominantBaseline="central"
                      fill={isLight ? "#090a0d" : "#ffffff"}
                      fontSize={ann.step >= 10 ? 11 : 13}
                      fontWeight={700}
                    >
                      {ann.step}
                    </text>
                  </g>
                );
              }
              return null;
            })}

            {/* Subtle selection ring around currently selected vector object */}
            {selectedBounds && !isDragging && (
              <rect
                x={selectedBounds.x - 2}
                y={selectedBounds.y - 2}
                width={selectedBounds.w + 4}
                height={selectedBounds.h + 4}
                fill="none"
                stroke="rgba(255,255,255,0.72)"
                strokeWidth={1}
                strokeDasharray="3 3"
                rx={3}
              />
            )}
          </g>
        </svg>
      )}

      {/* 4. Dimmed scrim outside the active cutout (4 crisp GPU rects) */}
      {activeCutout ? (
        <>
          <div
            className="fixed left-0 top-0 right-0 bg-black/50 pointer-events-none"
            style={{ height: `${activeCutout.y}px` }}
          />
          <div
            className="fixed left-0 right-0 bottom-0 bg-black/50 pointer-events-none"
            style={{ top: `${activeCutout.y + activeCutout.h}px` }}
          />
          <div
            className="fixed left-0 bg-black/50 pointer-events-none"
            style={{
              top: `${activeCutout.y}px`,
              width: `${activeCutout.x}px`,
              height: `${activeCutout.h}px`,
            }}
          />
          <div
            className="fixed right-0 bg-black/50 pointer-events-none"
            style={{
              top: `${activeCutout.y}px`,
              left: `${activeCutout.x + activeCutout.w}px`,
              height: `${activeCutout.h}px`,
            }}
          />
        </>
      ) : (
        <div className="fixed inset-0 bg-black/48 pointer-events-none" />
      )}

      {/* 5. Subtle initial instruction pill (disappears once selecting) */}
      {!activeCutout && (
        <div className="slate-overlay-glass fixed top-5 left-1/2 -translate-x-1/2 px-3.5 py-1.5 rounded-full text-[11px] text-zinc-200 pointer-events-none flex items-center gap-2">
          <span>
            {ctx.mode === "window"
              ? "Click any window to capture"
              : "Drag to select region"}
          </span>
          <span className="text-zinc-500">·</span>
          <span className="text-zinc-400">Esc to cancel</span>
        </div>
      )}

      {/* 6. Crisp Selection / Window Highlight Frame + 8 Resizable Crop Handles */}
      {activeCutout && (
        <div
          onDoubleClick={(e) => {
            if (ctx.mode !== "crop") return;
            const hit = hitTestAnnotation(annotationsRef.current, e.clientX, e.clientY);
            if (hit && hit.kind === "text") {
              setTextEditor({
                id: hit.id,
                x: hit.x,
                y: hit.y,
                value: hit.text,
                color: hit.color,
              });
              setSelectedAnnId(hit.id);
              return;
            }
            if (!activeTool) {
              void commitCurrentSelection(true, false);
            }
          }}
          style={{
            left: `${activeCutout.x}px`,
            top: `${activeCutout.y}px`,
            width: `${activeCutout.w}px`,
            height: `${activeCutout.h}px`,
            boxShadow: "0 0 0 1px rgba(0, 0, 0, 0.55)",
          }}
          className={`fixed border border-white/95 ${
            ctx.mode === "crop"
              ? activeTool
                ? ""
                : "cursor-move"
              : "pointer-events-none"
          }`}
        >
          {ctx.mode === "crop" &&
            HANDLES.map((h) => (
              <div
                key={h.id}
                role="button"
                tabIndex={-1}
                aria-label={h.label}
                data-resize-handle={h.id}
                style={{
                  left: `${h.leftPct}%`,
                  top: `${h.topPct}%`,
                  cursor: h.cursor,
                }}
                className="crop-handle"
              />
            ))}
        </div>
      )}

      {/* 7. Draggable Endpoint/Corner Handles for Selected Vector Object */}
      {ctx.mode === "crop" &&
        !isDragging &&
        selectedHandles.map((h) => (
          <div
            key={h.id}
            role="button"
            tabIndex={-1}
            aria-label={`Adjust annotation ${h.id}`}
            data-ann-handle={h.id}
            style={{
              left: `${h.x}px`,
              top: `${h.y}px`,
              cursor: h.cursor,
            }}
            className="fixed w-2.5 h-2.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-sky-300 border border-black shadow"
          />
        ))}

      {/* 8. Live Inline Text Input (IME-safe Enter to commit, Esc to discard) */}
      {textEditor && (
        <input
          ref={textInputRef}
          type="text"
          data-overlay-control="true"
          value={textEditor.value}
          onChange={(e) =>
            setTextEditor((prev) =>
              prev ? { ...prev, value: e.target.value } : prev,
            )
          }
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              if (e.nativeEvent.isComposing || e.keyCode === 229) return;
              e.preventDefault();
              commitTextEditor();
            } else if (e.key === "Escape") {
              e.preventDefault();
              setTextEditor(null);
            }
          }}
          onBlur={() => commitTextEditor()}
          placeholder="Type label..."
          aria-label="Annotation text"
          style={{
            left: `${textEditor.x - 4}px`,
            top: `${textEditor.y - 20}px`,
            color: textEditor.color,
          }}
          className="slate-input fixed min-w-[130px] max-w-[340px] px-1.5 py-0.5 rounded bg-black/75 border border-white/35 text-[16px] font-semibold outline-none shadow-lg"
        />
      )}

      {/* 9. Live W × H px Readout Badge */}
      {activeCutout && livePhys && (
        <div
          style={{ left: `${badgeLeft}px`, top: `${badgeTop}px` }}
          className="slate-overlay-glass fixed px-2 py-0.5 rounded-md text-[11px] font-medium text-zinc-100 pointer-events-none flex items-center gap-1.5 max-w-[320px] tabular-nums"
        >
          {ctx.mode === "window" && hoveredWin?.title && (
            <>
              <span className="truncate max-w-[190px] text-zinc-200">
                {hoveredWin.title}
              </span>
              <span className="text-zinc-500">·</span>
            </>
          )}
          <span>
            {livePhys.width} × {livePhys.height} px
          </span>
          {annotations.length > 0 && (
            <>
              <span className="text-zinc-500">·</span>
              <span className="text-zinc-300">{annotations.length} markup</span>
            </>
          )}
          {overlayNotice && (
            <>
              <span className="text-zinc-500">·</span>
              <span className="text-white">{overlayNotice}</span>
            </>
          )}
        </div>
      )}

      {/* 10. Whisper-Thin Translucent Smoked-Black Inline Markup + Action Toolbar */}
      {showCropToolbar && (
        <div
          data-overlay-control="true"
          role="toolbar"
          aria-label="Markup and capture actions"
          style={{ left: `${toolbarLeft}px`, top: `${toolbarTop}px` }}
          className="slate-overlay-glass fixed rounded-xl inline-flex flex-wrap items-center max-w-[calc(100vw-16px)] p-0.5 gap-0.5"
        >
          {/* Vector Markup Tools */}
          {markupToolButtons.map((tool) => {
            const active = activeTool === tool.id;
            return (
              <button
                key={tool.id}
                type="button"
                data-overlay-control="true"
                aria-pressed={active}
                title={tool.title}
                onClick={() => {
                  setActiveTool((cur) => (cur === tool.id ? null : tool.id));
                  setColorOpen(false);
                }}
                className={`slate-btn w-[28px] h-[28px] rounded-lg inline-flex items-center justify-center border-0 cursor-pointer transition-colors ${
                  active
                    ? "bg-white text-black"
                    : "bg-transparent text-zinc-300 hover:bg-white/12 hover:text-white"
                }`}
              >
                {tool.icon}
              </button>
            );
          })}

          {/* 1-click Auto-Blur Secrets (Offline OCR) */}
          <button
            type="button"
            data-overlay-control="true"
            disabled={autoBlurBusy}
            title="Auto-Blur secrets & PII offline (X)"
            aria-label="Auto-Blur secrets"
            onClick={() => void handleOverlayAutoBlur()}
            className="slate-btn w-[28px] h-[28px] rounded-lg inline-flex items-center justify-center bg-transparent text-zinc-300 hover:bg-white/12 hover:text-white disabled:opacity-40 border-0 cursor-pointer transition-colors"
          >
            <AutoBlurIcon />
          </button>

          {/* Color Swatch Picker */}
          <div className="relative" data-overlay-control="true">
            <button
              type="button"
              data-overlay-control="true"
              aria-expanded={colorOpen}
              aria-label="Markup color"
              title="Color"
              onClick={() => setColorOpen((open) => !open)}
              className="slate-btn w-[28px] h-[28px] rounded-lg inline-flex items-center justify-center bg-transparent hover:bg-white/12 border-0 cursor-pointer"
            >
              <span
                className="w-3.5 h-3.5 rounded-full border border-white/55 block"
                style={{ backgroundColor: color }}
              />
            </button>

            {colorOpen && (
              <div
                data-overlay-control="true"
                className={`slate-overlay-glass absolute left-1/2 -translate-x-1/2 ${
                  toolbarBelowFits ? "bottom-full mb-2" : "top-full mt-2"
                } rounded-xl px-2 py-1.5 flex items-center gap-1.5 z-50`}
              >
                {MARKUP_COLORS.map((swatch) => (
                  <button
                    key={swatch.hex}
                    type="button"
                    data-overlay-control="true"
                    aria-label={swatch.name}
                    title={swatch.name}
                    onClick={() => handleSelectColor(swatch.hex)}
                    className={`w-4 h-4 rounded-full cursor-pointer transition-transform hover:scale-110 ${
                      color === swatch.hex
                        ? "ring-2 ring-white ring-offset-1 ring-offset-black"
                        : "border border-white/35"
                    }`}
                    style={{ backgroundColor: swatch.hex }}
                  />
                ))}
              </div>
            )}
          </div>

          {/* Undo */}
          <button
            type="button"
            data-overlay-control="true"
            disabled={undoStack.length === 0}
            title="Undo (Ctrl+Z)"
            aria-label="Undo"
            onClick={handleUndo}
            className="slate-btn w-[28px] h-[28px] rounded-lg inline-flex items-center justify-center bg-transparent text-zinc-300 hover:bg-white/12 hover:text-white disabled:opacity-30 disabled:cursor-default border-0 cursor-pointer transition-colors"
          >
            <UndoIcon />
          </button>

          <span className="w-px h-4 bg-white/14 mx-0.5" aria-hidden="true" />

          {/* Instant Output Actions: Copy | Save | Note | Cancel */}
          <button
            type="button"
            data-overlay-control="true"
            onClick={() => void commitCurrentSelection(true, false)}
            title="Copy to clipboard & save to Temp (Ctrl+C or Enter)"
            className="slate-btn h-[28px] px-2.5 rounded-lg inline-flex items-center gap-1.5 text-[11px] font-medium bg-white/[0.14] hover:bg-white/[0.22] text-white border-0 cursor-pointer transition-colors"
          >
            <CopyIcon />
            <span>Copy</span>
          </button>

          <button
            type="button"
            data-overlay-control="true"
            onClick={() => void commitCurrentSelection(false, false)}
            title="Save to Temp (Ctrl+S)"
            className="slate-btn h-[28px] px-2 rounded-lg inline-flex items-center gap-1 text-[11px] font-medium bg-transparent hover:bg-white/10 text-zinc-200 hover:text-white border-0 cursor-pointer transition-colors"
          >
            <SaveIcon />
            <span>Save</span>
          </button>

          <button
            type="button"
            data-overlay-control="true"
            onClick={() => void commitCurrentSelection(false, true, false)}
            title="Save & open Note Card (N)"
            className="slate-btn h-[28px] px-2 rounded-lg inline-flex items-center gap-1 text-[11px] font-medium bg-transparent hover:bg-white/10 text-zinc-200 hover:text-white border-0 cursor-pointer transition-colors"
          >
            <NoteIcon />
            <span>Note</span>
          </button>

          <button
            type="button"
            data-overlay-control="true"
            onClick={() => void commitCurrentSelection(false, false, true)}
            title="Save & Pin floating on top (I)"
            className="slate-btn h-[28px] px-2 rounded-lg inline-flex items-center gap-1 text-[11px] font-medium bg-transparent hover:bg-white/10 text-zinc-200 hover:text-white border-0 cursor-pointer transition-colors"
          >
            <PinIcon />
            <span>Pin</span>
          </button>

          <button
            type="button"
            data-overlay-control="true"
            onClick={() => void cancelOverlay()}
            aria-label="Cancel capture"
            title="Cancel (Esc)"
            className="slate-btn w-[28px] h-[28px] rounded-lg inline-flex items-center justify-center bg-transparent hover:bg-white/10 text-zinc-400 hover:text-white border-0 cursor-pointer transition-colors"
          >
            <CloseIcon />
          </button>
        </div>
      )}
    </div>
  );
}

export default OverlayApp;
