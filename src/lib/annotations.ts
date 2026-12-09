export interface Point {
  x: number;
  y: number;
}

export interface CssRect {
  x: number;
  y: number;
  w: number;
  h: number;
}

export type MarkupTool =
  | "select"
  | "pen"
  | "line"
  | "arrow"
  | "box"
  | "highlight"
  | "text"
  | "step"
  | "blur";

export type AnnotationHandleId = "start" | "end" | "nw" | "ne" | "se" | "sw";

export interface PenAnnotation {
  id: string;
  kind: "pen";
  color: string;
  strokeWidth: number;
  points: Point[];
}

export interface HighlightAnnotation {
  id: string;
  kind: "highlight";
  color: string;
  strokeWidth: number;
  points: Point[];
}

export interface LineAnnotation {
  id: string;
  kind: "line";
  color: string;
  strokeWidth: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export interface ArrowAnnotation {
  id: string;
  kind: "arrow";
  color: string;
  strokeWidth: number;
  x1: number;
  y1: number;
  x2: number;
  y2: number;
}

export interface BoxAnnotation {
  id: string;
  kind: "box";
  color: string;
  strokeWidth: number;
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface TextAnnotation {
  id: string;
  kind: "text";
  color: string;
  fontSize: number;
  x: number;
  y: number;
  text: string;
}

export interface StepBadgeAnnotation {
  id: string;
  kind: "step";
  color: string;
  x: number;
  y: number;
  step: number;
  radius: number;
}

export interface BlurAnnotation {
  id: string;
  kind: "blur";
  x: number;
  y: number;
  w: number;
  h: number;
  blockSize: number;
}

export type Annotation =
  | PenAnnotation
  | HighlightAnnotation
  | LineAnnotation
  | ArrowAnnotation
  | BoxAnnotation
  | TextAnnotation
  | StepBadgeAnnotation
  | BlurAnnotation;

export function nextStepNumber(annotations: Annotation[]): number {
  let highest = 0;
  for (const ann of annotations) {
    if (ann.kind === "step" && ann.step > highest) {
      highest = ann.step;
    }
  }
  return highest + 1;
}

export const MARKUP_COLORS: ReadonlyArray<{ hex: string; name: string }> = [
  { hex: "#ef4444", name: "Red" },
  { hex: "#f59e0b", name: "Amber" },
  { hex: "#10b981", name: "Emerald" },
  { hex: "#38bdf8", name: "Sky" },
  { hex: "#ffffff", name: "White" },
  { hex: "#18181b", name: "Ink" },
];

let nextAnnSeq = 1;
export function createAnnotationId(): string {
  nextAnnSeq += 1;
  return `ann_${Date.now()}_${nextAnnSeq}`;
}

export function normalizeBox(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
): CssRect {
  const x = Math.min(x1, x2);
  const y = Math.min(y1, y2);
  return { x, y, w: Math.abs(x2 - x1), h: Math.abs(y2 - y1) };
}

function pointToSegmentDist(
  px: number,
  py: number,
  x1: number,
  y1: number,
  x2: number,
  y2: number,
): number {
  const dx = x2 - x1;
  const dy = y2 - y1;
  const lenSq = dx * dx + dy * dy;
  if (lenSq < 0.0001) return Math.hypot(px - x1, py - y1);
  const t = Math.max(0, Math.min(1, ((px - x1) * dx + (py - y1) * dy) / lenSq));
  return Math.hypot(px - (x1 + t * dx), py - (y1 + t * dy));
}

export function getAnnotationBounds(ann: Annotation): CssRect {
  switch (ann.kind) {
    case "pen":
    case "highlight": {
      let minX = Infinity;
      let minY = Infinity;
      let maxX = -Infinity;
      let maxY = -Infinity;
      for (const p of ann.points) {
        if (p.x < minX) minX = p.x;
        if (p.y < minY) minY = p.y;
        if (p.x > maxX) maxX = p.x;
        if (p.y > maxY) maxY = p.y;
      }
      if (!Number.isFinite(minX)) return { x: 0, y: 0, w: 0, h: 0 };
      const pad = ann.strokeWidth * 0.5;
      return {
        x: minX - pad,
        y: minY - pad,
        w: Math.max(8, maxX - minX + pad * 2),
        h: Math.max(8, maxY - minY + pad * 2),
      };
    }
    case "line":
    case "arrow": {
      const r = normalizeBox(ann.x1, ann.y1, ann.x2, ann.y2);
      return {
        x: r.x - 4,
        y: r.y - 4,
        w: Math.max(12, r.w + 8),
        h: Math.max(12, r.h + 8),
      };
    }
    case "box":
    case "blur":
      return { x: ann.x, y: ann.y, w: ann.w, h: ann.h };
    case "text": {
      const estW = Math.max(28, ann.text.length * ann.fontSize * 0.62);
      const estH = ann.fontSize * 1.25;
      return {
        x: ann.x - 4,
        y: ann.y - ann.fontSize,
        w: estW + 8,
        h: estH + 4,
      };
    }
    case "step":
      return {
        x: ann.x - ann.radius,
        y: ann.y - ann.radius,
        w: ann.radius * 2,
        h: ann.radius * 2,
      };
  }
}

export function hitTestAnnotation(
  annotations: Annotation[],
  px: number,
  py: number,
): Annotation | null {
  for (let i = annotations.length - 1; i >= 0; i -= 1) {
    const ann = annotations[i];
    switch (ann.kind) {
      case "pen":
      case "highlight": {
        const tol = Math.max(8, ann.strokeWidth * 0.65);
        for (let j = 1; j < ann.points.length; j += 1) {
          const a = ann.points[j - 1];
          const b = ann.points[j];
          if (pointToSegmentDist(px, py, a.x, a.y, b.x, b.y) <= tol) {
            return ann;
          }
        }
        if (ann.points.length === 1) {
          const p = ann.points[0];
          if (Math.hypot(px - p.x, py - p.y) <= tol) return ann;
        }
        break;
      }
      case "line":
      case "arrow": {
        if (pointToSegmentDist(px, py, ann.x1, ann.y1, ann.x2, ann.y2) <= 9) {
          return ann;
        }
        break;
      }
      case "box": {
        const tol = 8;
        const nearHoriz =
          px >= ann.x - tol &&
          px <= ann.x + ann.w + tol &&
          (Math.abs(py - ann.y) <= tol || Math.abs(py - (ann.y + ann.h)) <= tol);
        const nearVert =
          py >= ann.y - tol &&
          py <= ann.y + ann.h + tol &&
          (Math.abs(px - ann.x) <= tol || Math.abs(px - (ann.x + ann.w)) <= tol);
        const smallInside =
          ann.w < 24 &&
          ann.h < 24 &&
          px >= ann.x &&
          px <= ann.x + ann.w &&
          py >= ann.y &&
          py <= ann.y + ann.h;
        if (nearHoriz || nearVert || smallInside) {
          return ann;
        }
        break;
      }
      case "blur": {
        if (
          px >= ann.x &&
          px <= ann.x + ann.w &&
          py >= ann.y &&
          py <= ann.y + ann.h
        ) {
          return ann;
        }
        break;
      }
      case "text": {
        const b = getAnnotationBounds(ann);
        if (px >= b.x && px <= b.x + b.w && py >= b.y && py <= b.y + b.h) {
          return ann;
        }
        break;
      }
      case "step": {
        if (Math.hypot(px - ann.x, py - ann.y) <= ann.radius + 5) {
          return ann;
        }
        break;
      }
    }
  }
  return null;
}

export function translateAnnotation(
  ann: Annotation,
  dx: number,
  dy: number,
): Annotation {
  switch (ann.kind) {
    case "pen":
    case "highlight":
      return {
        ...ann,
        points: ann.points.map((p) => ({ x: p.x + dx, y: p.y + dy })),
      };
    case "line":
    case "arrow":
      return {
        ...ann,
        x1: ann.x1 + dx,
        y1: ann.y1 + dy,
        x2: ann.x2 + dx,
        y2: ann.y2 + dy,
      };
    case "box":
    case "blur":
      return { ...ann, x: ann.x + dx, y: ann.y + dy };
    case "text":
    case "step":
      return { ...ann, x: ann.x + dx, y: ann.y + dy };
  }
}

export function getAnnotationHandles(
  ann: Annotation,
): Array<{ id: AnnotationHandleId; x: number; y: number; cursor: string }> {
  switch (ann.kind) {
    case "line":
    case "arrow":
      return [
        { id: "start", x: ann.x1, y: ann.y1, cursor: "grab" },
        { id: "end", x: ann.x2, y: ann.y2, cursor: "grab" },
      ];
    case "box":
    case "blur":
      return [
        { id: "nw", x: ann.x, y: ann.y, cursor: "nwse-resize" },
        { id: "ne", x: ann.x + ann.w, y: ann.y, cursor: "nesw-resize" },
        { id: "se", x: ann.x + ann.w, y: ann.y + ann.h, cursor: "nwse-resize" },
        { id: "sw", x: ann.x, y: ann.y + ann.h, cursor: "nesw-resize" },
      ];
    default:
      return [];
  }
}

export function resizeAnnotationByHandle(
  ann: Annotation,
  handle: AnnotationHandleId,
  newX: number,
  newY: number,
): Annotation {
  if (ann.kind === "line" || ann.kind === "arrow") {
    return handle === "start"
      ? { ...ann, x1: newX, y1: newY }
      : { ...ann, x2: newX, y2: newY };
  }
  if (ann.kind === "box" || ann.kind === "blur") {
    let left = ann.x;
    let right = ann.x + ann.w;
    let top = ann.y;
    let bottom = ann.y + ann.h;
    if (handle === "nw" || handle === "sw") left = newX;
    if (handle === "ne" || handle === "se") right = newX;
    if (handle === "nw" || handle === "ne") top = newY;
    if (handle === "sw" || handle === "se") bottom = newY;
    const rect = normalizeBox(left, top, right, bottom);
    return {
      ...ann,
      x: rect.x,
      y: rect.y,
      w: Math.max(8, rect.w),
      h: Math.max(8, rect.h),
    };
  }
  return ann;
}

export function applyAnnotationColor(
  ann: Annotation,
  color: string,
): Annotation {
  if (ann.kind === "blur") return ann;
  return { ...ann, color };
}

export function buildArrowHeadPoints(
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  headLen: number,
): { leftX: number; leftY: number; rightX: number; rightY: number } {
  const angle = Math.atan2(y2 - y1, x2 - x1);
  const spread = Math.PI / 6.5;
  return {
    leftX: x2 - headLen * Math.cos(angle - spread),
    leftY: y2 - headLen * Math.sin(angle - spread),
    rightX: x2 - headLen * Math.cos(angle + spread),
    rightY: y2 - headLen * Math.sin(angle + spread),
  };
}

/**
 * Applies real pixel-block mosaic redaction directly to a rectangular region on a 2D canvas.
 * Irreversibly scrubs pixels inside `(x, y, w, h)` while keeping untouched original files safe on disk.
 */
export function applyPixelateBlurRect(
  ctx: CanvasRenderingContext2D,
  rawX: number,
  rawY: number,
  rawW: number,
  rawH: number,
  blockSize: number,
): void {
  const canvasW = ctx.canvas.width;
  const canvasH = ctx.canvas.height;
  const x = Math.max(0, Math.floor(rawX));
  const y = Math.max(0, Math.floor(rawY));
  const right = Math.min(canvasW, Math.ceil(rawX + rawW));
  const bottom = Math.min(canvasH, Math.ceil(rawY + rawH));
  const w = right - x;
  const h = bottom - y;
  if (w < 2 || h < 2) return;

  const step = Math.max(6, Math.round(blockSize));
  const imgData = ctx.getImageData(x, y, w, h);
  const data = imgData.data;

  for (let by = 0; by < h; by += step) {
    const bh = Math.min(step, h - by);
    for (let bx = 0; bx < w; bx += step) {
      const bw = Math.min(step, w - bx);
      let r = 0;
      let g = 0;
      let b = 0;
      let count = 0;

      for (let py = by; py < by + bh; py += 1) {
        for (let px = bx; px < bx + bw; px += 1) {
          const idx = (py * w + px) * 4;
          r += data[idx];
          g += data[idx + 1];
          b += data[idx + 2];
          count += 1;
        }
      }

      const avgR = Math.round(r / count);
      const avgG = Math.round(g / count);
      const avgB = Math.round(b / count);

      for (let py = by; py < by + bh; py += 1) {
        for (let px = bx; px < bx + bw; px += 1) {
          const idx = (py * w + px) * 4;
          data[idx] = avgR;
          data[idx + 1] = avgG;
          data[idx + 2] = avgB;
          data[idx + 3] = 255;
        }
      }
    }
  }

  ctx.putImageData(imgData, x, y);
}

export async function canvasToPngBytes(
  canvas: HTMLCanvasElement,
): Promise<Uint8Array> {
  const blob = await new Promise<Blob>((resolve, reject) => {
    canvas.toBlob((result) => {
      if (result) resolve(result);
      else reject(new Error("Canvas failed to encode PNG"));
    }, "image/png");
  });
  const buf = await blob.arrayBuffer();
  return new Uint8Array(buf);
}

/**
 * Bakes the cropped physical monitor region + all vector annotations & pixel-blurred regions
 * into a crisp physical-resolution PNG `Uint8Array`.
 */
export async function bakeAnnotatedCropToPng(
  sourceImg: HTMLImageElement,
  cropCss: CssRect,
  physRect: { x: number; y: number; width: number; height: number },
  annotations: Annotation[],
): Promise<Uint8Array> {
  const canvas = document.createElement("canvas");
  canvas.width = Math.max(1, physRect.width);
  canvas.height = Math.max(1, physRect.height);

  const ctx = canvas.getContext("2d", { willReadFrequently: true });
  if (!ctx) throw new Error("2D canvas unavailable");

  // 1. Copy exact physical monitor pixels into the crop canvas.
  ctx.drawImage(
    sourceImg,
    physRect.x,
    physRect.y,
    physRect.width,
    physRect.height,
    0,
    0,
    physRect.width,
    physRect.height,
  );

  const sx = physRect.width / Math.max(1, cropCss.w);
  const sy = physRect.height / Math.max(1, cropCss.h);
  const scale = (sx + sy) * 0.5;

  // 2. First apply all Blur mosaic rectangles directly to the physical image pixels.
  for (const ann of annotations) {
    if (ann.kind !== "blur") continue;
    applyPixelateBlurRect(
      ctx,
      (ann.x - cropCss.x) * sx,
      (ann.y - cropCss.y) * sy,
      ann.w * sx,
      ann.h * sy,
      ann.blockSize * scale,
    );
  }

  // 3. Draw vector annotations in crisp high-DPI coordinates.
  for (const ann of annotations) {
    if (ann.kind === "blur") continue;
    ctx.save();
    ctx.lineCap = "round";
    ctx.lineJoin = "round";

    if (ann.kind === "highlight") {
      ctx.globalAlpha = 0.36;
      ctx.strokeStyle = ann.color;
      ctx.lineWidth = ann.strokeWidth * scale;
      if (ann.points.length >= 2) {
        ctx.beginPath();
        ctx.moveTo(
          (ann.points[0].x - cropCss.x) * sx,
          (ann.points[0].y - cropCss.y) * sy,
        );
        for (let i = 1; i < ann.points.length; i += 1) {
          ctx.lineTo(
            (ann.points[i].x - cropCss.x) * sx,
            (ann.points[i].y - cropCss.y) * sy,
          );
        }
        ctx.stroke();
      }
    } else if (ann.kind === "pen") {
      ctx.strokeStyle = ann.color;
      ctx.lineWidth = ann.strokeWidth * scale;
      if (ann.points.length >= 2) {
        ctx.beginPath();
        ctx.moveTo(
          (ann.points[0].x - cropCss.x) * sx,
          (ann.points[0].y - cropCss.y) * sy,
        );
        for (let i = 1; i < ann.points.length; i += 1) {
          ctx.lineTo(
            (ann.points[i].x - cropCss.x) * sx,
            (ann.points[i].y - cropCss.y) * sy,
          );
        }
        ctx.stroke();
      }
    } else if (ann.kind === "line") {
      ctx.strokeStyle = ann.color;
      ctx.lineWidth = ann.strokeWidth * scale;
      ctx.beginPath();
      ctx.moveTo((ann.x1 - cropCss.x) * sx, (ann.y1 - cropCss.y) * sy);
      ctx.lineTo((ann.x2 - cropCss.x) * sx, (ann.y2 - cropCss.y) * sy);
      ctx.stroke();
    } else if (ann.kind === "arrow") {
      const x1 = (ann.x1 - cropCss.x) * sx;
      const y1 = (ann.y1 - cropCss.y) * sy;
      const x2 = (ann.x2 - cropCss.x) * sx;
      const y2 = (ann.y2 - cropCss.y) * sy;
      const headLen = Math.max(12, ann.strokeWidth * 4.5) * scale;
      const { leftX, leftY, rightX, rightY } = buildArrowHeadPoints(
        x1,
        y1,
        x2,
        y2,
        headLen,
      );

      ctx.strokeStyle = ann.color;
      ctx.lineWidth = ann.strokeWidth * scale;
      ctx.beginPath();
      ctx.moveTo(x1, y1);
      ctx.lineTo(x2, y2);
      ctx.moveTo(leftX, leftY);
      ctx.lineTo(x2, y2);
      ctx.lineTo(rightX, rightY);
      ctx.stroke();
    } else if (ann.kind === "box") {
      ctx.strokeStyle = ann.color;
      ctx.lineWidth = ann.strokeWidth * scale;
      ctx.strokeRect(
        (ann.x - cropCss.x) * sx,
        (ann.y - cropCss.y) * sy,
        ann.w * sx,
        ann.h * sy,
      );
    } else if (ann.kind === "text") {
      const fontPx = Math.round(ann.fontSize * scale);
      ctx.font = `600 ${fontPx}px "Segoe UI Variable", "SF Pro Text", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`;
      ctx.fillStyle = ann.color;
      ctx.shadowColor = "rgba(0, 0, 0, 0.72)";
      ctx.shadowBlur = Math.max(3, 4 * scale);
      ctx.shadowOffsetY = Math.max(1, scale);
      ctx.fillText(
        ann.text,
        (ann.x - cropCss.x) * sx,
        (ann.y - cropCss.y) * sy,
      );
    } else if (ann.kind === "step") {
      const cx = (ann.x - cropCss.x) * sx;
      const cy = (ann.y - cropCss.y) * sy;
      const r = ann.radius * scale;
      const label = String(ann.step);
      const isLightFill = ann.color.toLowerCase() === "#ffffff";

      ctx.shadowColor = "rgba(0, 0, 0, 0.48)";
      ctx.shadowBlur = Math.max(4, 6 * scale);
      ctx.shadowOffsetY = Math.max(1, 2 * scale);

      ctx.beginPath();
      ctx.arc(cx, cy, r, 0, Math.PI * 2);
      ctx.fillStyle = ann.color;
      ctx.fill();

      ctx.shadowColor = "transparent";
      ctx.lineWidth = Math.max(1.5, 2 * scale);
      ctx.strokeStyle = isLightFill ? "rgba(0, 0, 0, 0.72)" : "rgba(255, 255, 255, 0.9)";
      ctx.stroke();

      const fontPx = Math.round((label.length >= 2 ? 12 : 14) * scale);
      ctx.font = `700 ${fontPx}px "Segoe UI Variable", "SF Pro Text", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif`;
      ctx.fillStyle = isLightFill ? "#090a0d" : "#ffffff";
      ctx.textAlign = "center";
      ctx.textBaseline = "middle";
      ctx.fillText(label, cx, cy + 0.5 * scale);
    }

    ctx.restore();
  }

  return canvasToPngBytes(canvas);
}

/**
 * Loads an image from a Slate custom-protocol URL with CORS enabled so Canvas 2D reads cleanly.
 */
export function loadCrossOriginImage(src: string): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    const img = new Image();
    img.crossOrigin = "anonymous";
    img.onload = () => resolve(img);
    img.onerror = () => reject(new Error(`Failed to load image: ${src}`));
    img.src = src;
  });
}
