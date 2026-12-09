import { canvasToPngBytes, loadCrossOriginImage } from "./annotations";
import { slateAssetUrl, type CaptureItem } from "./tauri";

export type BeautifyPresetId = "obsidian" | "mist" | "ocean" | "ember" | "mint";

export interface BeautifyPreset {
  id: BeautifyPresetId;
  label: string;
  stops: [string, string, string];
  swatch: string;
}

export const BEAUTIFY_PRESETS: ReadonlyArray<BeautifyPreset> = [
  {
    id: "obsidian",
    label: "Obsidian",
    stops: ["#181a24", "#0e1018", "#07080c"],
    swatch: "linear-gradient(135deg, #272b3a, #0b0d14)",
  },
  {
    id: "mist",
    label: "Slate Mist",
    stops: ["#3b4b68", "#222b3c", "#151b26"],
    swatch: "linear-gradient(135deg, #4b5e82, #171e2b)",
  },
  {
    id: "ocean",
    label: "Ocean",
    stops: ["#0ea5e9", "#1d4ed8", "#1e1b4b"],
    swatch: "linear-gradient(135deg, #38bdf8, #1e1b4b)",
  },
  {
    id: "ember",
    label: "Ember",
    stops: ["#f97316", "#be185d", "#1f1224"],
    swatch: "linear-gradient(135deg, #fb923c, #be185d)",
  },
  {
    id: "mint",
    label: "Mint",
    stops: ["#10b981", "#0f766e", "#0b1f22"],
    swatch: "linear-gradient(135deg, #34d399, #0f766e)",
  },
];

function drawRoundedRect(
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

export interface BeautifyLayout {
  padX: number;
  padY: number;
  radius: number;
  canvasW: number;
  canvasH: number;
}

/**
 * Deterministic padding & corner geometry for a Beautify frame around an `imgW × imgH` source.
 * Shared with manual Blur coordinate mapping so blurring on top of a Beautify preview edits
 * `prebeautify/` cleanly without stacking frames.
 */
export function computeBeautifyLayout(imgW: number, imgH: number): BeautifyLayout {
  const safeW = Math.max(1, imgW);
  const safeH = Math.max(1, imgH);
  const baseEdge = Math.min(safeW, safeH);
  const padX = Math.round(Math.max(36, Math.min(110, baseEdge * 0.12)));
  const padY = Math.round(Math.max(36, Math.min(110, baseEdge * 0.12)));
  const radius = Math.round(Math.max(10, Math.min(22, baseEdge * 0.024)));
  return {
    padX,
    padY,
    radius,
    canvasW: safeW + padX * 2,
    canvasH: safeH + padY * 2,
  };
}

/**
 * Renders an optional tasteful Beautify backdrop (subtle gradient + generous padding +
 * rounded corners + soft elevation shadow) from the capture's `prebeautify` source so
 * switching presets NEVER stacks frames AND NEVER removes manual or auto-blur redactions.
 */
export async function buildBeautifiedPng(
  item: CaptureItem,
  presetId: BeautifyPresetId,
): Promise<Uint8Array> {
  const preset =
    BEAUTIFY_PRESETS.find((p) => p.id === presetId) ?? BEAUTIFY_PRESETS[0];

  const srcUrl = slateAssetUrl(`prebeautify/${item.id}.png`, item.updatedAtMs);
  const img = await loadCrossOriginImage(srcUrl);

  const imgW = Math.max(1, img.naturalWidth);
  const imgH = Math.max(1, img.naturalHeight);

  const { padX, padY, radius, canvasW, canvasH } = computeBeautifyLayout(imgW, imgH);
  const baseEdge = Math.min(imgW, imgH);

  const canvas = document.createElement("canvas");
  canvas.width = canvasW;
  canvas.height = canvasH;

  const ctx = canvas.getContext("2d");
  if (!ctx) throw new Error("2D canvas unavailable");

  // 1. Subtle diagonal gradient backdrop
  const grad = ctx.createLinearGradient(0, 0, canvas.width, canvas.height);
  grad.addColorStop(0, preset.stops[0]);
  grad.addColorStop(0.55, preset.stops[1]);
  grad.addColorStop(1, preset.stops[2]);
  ctx.fillStyle = grad;
  ctx.fillRect(0, 0, canvas.width, canvas.height);

  // Soft radial top highlight for natural glass depth
  const radial = ctx.createRadialGradient(
    canvas.width * 0.25,
    canvas.height * 0.12,
    0,
    canvas.width * 0.25,
    canvas.height * 0.12,
    canvas.width * 0.75,
  );
  radial.addColorStop(0, "rgba(255, 255, 255, 0.12)");
  radial.addColorStop(1, "rgba(255, 255, 255, 0)");
  ctx.fillStyle = radial;
  ctx.fillRect(0, 0, canvas.width, canvas.height);

  // 2. Soft drop shadow beneath the rounded screenshot frame
  ctx.save();
  ctx.shadowColor = "rgba(0, 0, 0, 0.48)";
  ctx.shadowBlur = Math.round(Math.max(24, padX * 0.65));
  ctx.shadowOffsetY = Math.round(Math.max(10, padY * 0.28));
  ctx.fillStyle = "#090a0d";
  drawRoundedRect(ctx, padX, padY, imgW, imgH, radius);
  ctx.fill();
  ctx.restore();

  // 3. Clipped crisp screenshot inside rounded corners
  ctx.save();
  drawRoundedRect(ctx, padX, padY, imgW, imgH, radius);
  ctx.clip();
  ctx.drawImage(img, padX, padY, imgW, imgH);
  ctx.restore();

  // 4. Subtle 1px inner light-catching hairline ring
  ctx.strokeStyle = "rgba(255, 255, 255, 0.18)";
  ctx.lineWidth = Math.max(1, Math.round(baseEdge / 600));
  drawRoundedRect(ctx, padX + 0.5, padY + 0.5, imgW - 1, imgH - 1, radius);
  ctx.stroke();

  return canvasToPngBytes(canvas);
}
