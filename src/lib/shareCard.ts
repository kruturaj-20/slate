import { canvasToPngBytes, loadCrossOriginImage } from "./annotations";
import { slateAssetUrl, type CaptureItem } from "./tauri";

const FONT_STACK =
  '"Segoe UI Variable", "SF Pro Text", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif';

function roundRectPath(
  ctx: CanvasRenderingContext2D,
  x: number,
  y: number,
  w: number,
  h: number,
  r: number,
): void {
  const radius = Math.min(r, w / 2, h / 2);
  ctx.beginPath();
  ctx.moveTo(x + radius, y);
  ctx.lineTo(x + w - radius, y);
  ctx.quadraticCurveTo(x + w, y, x + w, y + radius);
  ctx.lineTo(x + w, y + h - radius);
  ctx.quadraticCurveTo(x + w, y + h, x + w - radius, y + h);
  ctx.lineTo(x + radius, y + h);
  ctx.quadraticCurveTo(x, y + h, x, y + h - radius);
  ctx.lineTo(x, y + radius);
  ctx.quadraticCurveTo(x, y, x + radius, y);
  ctx.closePath();
}

function wrapText(
  ctx: CanvasRenderingContext2D,
  text: string,
  maxWidth: number,
): string[] {
  const lines: string[] = [];
  const paragraphs = text.replace(/\r\n/g, "\n").split("\n");

  for (const para of paragraphs) {
    const trimmed = para.trim();
    if (!trimmed) {
      lines.push("");
      continue;
    }

    const words = trimmed.split(/\s+/);
    let current = "";

    for (const word of words) {
      const candidate = current ? `${current} ${word}` : word;
      if (ctx.measureText(candidate).width <= maxWidth) {
        current = candidate;
      } else {
        if (current) lines.push(current);
        // Handle single very long word (e.g. URL or stack trace token) cleanly
        if (ctx.measureText(word).width > maxWidth) {
          let chunk = "";
          for (const ch of word) {
            if (ctx.measureText(chunk + ch).width > maxWidth && chunk) {
              lines.push(chunk);
              chunk = ch;
            } else {
              chunk += ch;
            }
          }
          current = chunk;
        } else {
          current = word;
        }
      }
    }

    if (current) lines.push(current);
  }

  return lines;
}

function formatShareTimestamp(epochMs: number): string {
  const d = new Date(epochMs);
  const time = d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  const day = d.toLocaleDateString([], { day: "2-digit", month: "short" });
  return `${time} · ${day}`;
}

/**
 * Dynamically merges a Slate screenshot + its saved note + tag/folder + timestamp
 * into ONE clean smoked-black PNG card ready to paste into WhatsApp, Slack, Teams,
 * Jira, GitHub, or email (100% offline, zero cloud upload).
 */
export async function buildShareCardPng(item: CaptureItem): Promise<Uint8Array> {
  const srcUrl = slateAssetUrl(item.imagePath, item.updatedAtMs);
  const img = await loadCrossOriginImage(srcUrl);

  const natW = Math.max(1, img.naturalWidth);
  const natH = Math.max(1, img.naturalHeight);

  // Cap ultra-wide 4K captures at 1400px for crisp fast sharing; never upscale tiny shots
  const maxImgW = 1400;
  const imgScale = natW > maxImgW ? maxImgW / natW : 1;
  const drawImgW = Math.round(natW * imgScale);
  const drawImgH = Math.round(natH * imgScale);

  const minInnerW = 420;
  const innerW = Math.max(minInnerW, drawImgW);
  const uiScale = Math.max(1, Math.min(1.65, innerW / 540));

  const outerPad = Math.round(16 * uiScale);
  const cardW = innerW + outerPad * 2;
  const noteText = item.note.trim();

  const noteFontPx = Math.round(15 * uiScale);
  const noteLineH = Math.round(noteFontPx * 1.52);
  const metaFontPx = Math.round(12 * uiScale);
  const footerPadX = Math.round(20 * uiScale);
  const footerPadY = Math.round(16 * uiScale);

  // Measure wrapped note text before locking final canvas height
  const measureCanvas = document.createElement("canvas");
  const mCtx = measureCanvas.getContext("2d");
  if (!mCtx) throw new Error("Canvas context unavailable");
  mCtx.font = `400 ${noteFontPx}px ${FONT_STACK}`;

  const textMaxW = cardW - footerPadX * 2;
  const noteLines = noteText ? wrapText(mCtx, noteText, textMaxW) : [];

  const noteBlockH =
    noteLines.length > 0 ? noteLines.length * noteLineH + Math.round(10 * uiScale) : 0;
  const metaRowH = Math.round(metaFontPx * 1.4);
  const footerH = footerPadY * 2 + noteBlockH + metaRowH;

  const imgStageH = drawImgH + outerPad * 2;
  const totalH = imgStageH + footerH;

  const canvas = document.createElement("canvas");
  canvas.width = cardW;
  canvas.height = totalH;
  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("Canvas context unavailable");

  const radius = Math.round(16 * uiScale);

  // 1. Dark smoked card container (solid base so opaque PNG looks crisp on both light & dark apps)
  ctx.fillStyle = "#090a0d";
  ctx.fillRect(0, 0, cardW, totalH);

  ctx.save();
  roundRectPath(ctx, 0.5, 0.5, cardW - 1, totalH - 1, radius);
  ctx.clip();

  // Top image stage
  ctx.fillStyle = "#0a0b0f";
  ctx.fillRect(0, 0, cardW, imgStageH);

  // Draw crisp screenshot centered horizontally inside the image stage
  const imgX = Math.round((cardW - drawImgW) / 2);
  const imgY = outerPad;
  const imgRadius = Math.round(10 * uiScale);

  ctx.save();
  roundRectPath(ctx, imgX, imgY, drawImgW, drawImgH, imgRadius);
  ctx.clip();
  ctx.drawImage(img, imgX, imgY, drawImgW, drawImgH);
  ctx.restore();

  // Subtle hairline ring around screenshot
  ctx.strokeStyle = "rgba(255, 255, 255, 0.10)";
  ctx.lineWidth = Math.max(1, Math.round(uiScale));
  roundRectPath(ctx, imgX + 0.5, imgY + 0.5, drawImgW - 1, drawImgH - 1, imgRadius);
  ctx.stroke();

  // 2. Bottom Note + Metadata Footer (matches mockup shared card)
  ctx.fillStyle = "#111217";
  ctx.fillRect(0, imgStageH, cardW, footerH);

  ctx.fillStyle = "rgba(255, 255, 255, 0.10)";
  ctx.fillRect(0, imgStageH, cardW, Math.max(1, Math.round(uiScale)));

  let cursorY = imgStageH + footerPadY;

  if (noteLines.length > 0) {
    ctx.font = `400 ${noteFontPx}px ${FONT_STACK}`;
    ctx.fillStyle = "#f4f4f5";
    ctx.textBaseline = "top";
    for (const line of noteLines) {
      if (line) {
        ctx.fillText(line, footerPadX, cursorY);
      }
      cursorY += noteLineH;
    }
    cursorY += Math.round(10 * uiScale);
  }

  // Metadata line: left = #tag or folder, right = local capture timestamp
  const leftLabel = item.tag
    ? `#${item.tag}`
    : item.folder === "Temp"
      ? "Temp"
      : item.folder;
  const rightLabel = formatShareTimestamp(item.createdAtMs);

  ctx.font = `500 ${metaFontPx}px ${FONT_STACK}`;
  ctx.fillStyle = "#8a8a96";
  ctx.textBaseline = "top";
  ctx.textAlign = "left";
  ctx.fillText(leftLabel, footerPadX, cursorY);

  ctx.textAlign = "right";
  ctx.fillText(rightLabel, cardW - footerPadX, cursorY);

  ctx.restore();

  // Crisp outer card border
  ctx.strokeStyle = "rgba(255, 255, 255, 0.14)";
  ctx.lineWidth = Math.max(1, Math.round(uiScale));
  roundRectPath(ctx, 0.5, 0.5, cardW - 1, totalH - 1, radius);
  ctx.stroke();

  return canvasToPngBytes(canvas);
}
