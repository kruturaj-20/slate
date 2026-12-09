import { useEffect, useId, useRef, useState } from "react";
import {
  quitApp,
  setHotkeyRecording,
  updateSettings,
  type AppSettings,
  type DockEdge,
  type RuntimeInfo,
  type SettingsUpdateResult,
  type TempExpiry,
} from "../lib/tauri";

type HotkeyTarget = "capture" | "toggleShelf";

interface SettingsCardProps {
  settings: AppSettings;
  runtime: RuntimeInfo | null;
  dockEdge: DockEdge;
  onUpdated: (result: SettingsUpdateResult, statusMsg?: string) => void;
  onPreviewOpacity: (opacity: number | null) => void;
  onStatus: (message: string) => void;
  onClose: () => void;
}

const EXPIRY_OPTIONS: Array<{ value: TempExpiry; label: string }> = [
  { value: "24h", label: "24h" },
  { value: "7d", label: "7d" },
  { value: "30d", label: "30d" },
  { value: "never", label: "Never" },
];

const MODIFIER_CODES = new Set([
  "ControlLeft",
  "ControlRight",
  "AltLeft",
  "AltRight",
  "ShiftLeft",
  "ShiftRight",
  "MetaLeft",
  "MetaRight",
  "OSLeft",
  "OSRight",
]);

function mapKeyboardEventToShortcut(e: KeyboardEvent): string | null {
  if (MODIFIER_CODES.has(e.code)) {
    return null;
  }

  let keyLabel: string | null = null;
  if (e.code === "PrintScreen" || e.key === "PrintScreen") {
    keyLabel = "PrtScn";
  } else if (/^F([1-9]|1[0-2])$/.test(e.code)) {
    keyLabel = e.code;
  } else if (/^Key([A-Z])$/.test(e.code)) {
    keyLabel = e.code.slice(3);
  } else if (/^Digit([0-9])$/.test(e.code)) {
    keyLabel = e.code.slice(5);
  } else {
    const specialMap: Record<string, string> = {
      Space: "Space",
      Insert: "Insert",
      Home: "Home",
      End: "End",
      PageUp: "PageUp",
      PageDown: "PageDown",
      ArrowUp: "Up",
      ArrowDown: "Down",
      ArrowLeft: "Left",
      ArrowRight: "Right",
      Minus: "-",
      Equal: "=",
      Backquote: "`",
      BracketLeft: "[",
      BracketRight: "]",
      Semicolon: ";",
      Quote: "'",
      Comma: ",",
      Period: ".",
      Slash: "/",
      Backslash: "\\",
    };
    keyLabel = specialMap[e.code] ?? null;
  }

  if (!keyLabel) {
    return null;
  }

  const parts: string[] = [];
  if (e.ctrlKey) parts.push("Ctrl");
  if (e.altKey) parts.push("Alt");
  if (e.shiftKey) parts.push("Shift");
  if (e.metaKey) parts.push("Super");
  parts.push(keyLabel);
  return parts.join("+");
}

export function SettingsCard({
  settings,
  runtime,
  dockEdge,
  onUpdated,
  onPreviewOpacity,
  onStatus,
  onClose,
}: SettingsCardProps) {
  const headingId = useId();
  const opacityId = useId();
  const autostartId = useId();

  const [recording, setRecording] = useState<HotkeyTarget | null>(null);
  const [busy, setBusy] = useState(false);
  const [opacityDraft, setOpacityDraft] = useState<number>(settings.glassOpacity);
  const [errorMsg, setErrorMsg] = useState<string>("");

  const sliderRef = useRef<HTMLInputElement | null>(null);
  const opacityDraftRef = useRef<number>(settings.glassOpacity);
  opacityDraftRef.current = opacityDraft;

  useEffect(() => {
    setOpacityDraft(settings.glassOpacity);
  }, [settings.glassOpacity]);

  // Sync CSS custom properties on the range slider per Modern Web Guidance
  useEffect(() => {
    const el = sliderRef.current;
    if (!el) return;
    el.style.setProperty("--attr-min", "60");
    el.style.setProperty("--attr-max", "96");
    el.style.setProperty("--control-value", String(opacityDraft));
  }, [opacityDraft]);

  // Pause OS global shortcut dispatch while recording a new hotkey, and always resume on exit
  useEffect(() => {
    void setHotkeyRecording(recording !== null);
    return () => {
      void setHotkeyRecording(false);
    };
  }, [recording]);

  // Clear live opacity preview on unmount
  useEffect(() => {
    return () => {
      onPreviewOpacity(null);
    };
  }, [onPreviewOpacity]);

  const commitPatch = async (
    patch: Partial<AppSettings>,
    successMsg?: string,
  ): Promise<boolean> => {
    if (busy) return false;
    setBusy(true);
    setErrorMsg("");
    try {
      const next: AppSettings = { ...settings, ...patch };
      const res = await updateSettings(next);
      onUpdated(res, successMsg);
      return true;
    } catch (err) {
      const msg = typeof err === "string" ? err : "Could not save setting";
      setErrorMsg(msg);
      onStatus(msg);
      return false;
    } finally {
      setBusy(false);
    }
  };

  // Capture key combinations cleanly while a hotkey recorder pill is armed.
  // Also listens on `keyup` specifically for `PrintScreen` because Windows delivers
  // `VK_SNAPSHOT` as `WM_KEYUP` only (no `WM_KEYDOWN`) to WebView2!
  useEffect(() => {
    if (!recording) return;
    let handled = false;

    const applyRecordedShortcut = (shortcut: string) => {
      if (handled) return;
      handled = true;
      const target = recording;
      setRecording(null);
      if (target === "capture") {
        void commitPatch({ captureHotkey: shortcut }, `Capture hotkey · ${shortcut}`);
      } else {
        void commitPatch(
          { toggleShelfHotkey: shortcut },
          `Shelf hotkey · ${shortcut}`,
        );
      }
    };

    const onKeyDown = (e: KeyboardEvent) => {
      e.preventDefault();
      e.stopPropagation();

      if (e.key === "Escape") {
        handled = true;
        setRecording(null);
        setErrorMsg("");
        return;
      }

      if (
        recording === "toggleShelf" &&
        (e.key === "Backspace" || e.key === "Delete") &&
        !e.ctrlKey &&
        !e.altKey &&
        !e.shiftKey &&
        !e.metaKey
      ) {
        handled = true;
        setRecording(null);
        void commitPatch({ toggleShelfHotkey: null }, "Shelf hotkey cleared");
        return;
      }

      const shortcut = mapKeyboardEventToShortcut(e);
      if (!shortcut) {
        return;
      }
      applyRecordedShortcut(shortcut);
    };

    const onKeyUp = (e: KeyboardEvent) => {
      if (handled) return;
      if (e.code === "PrintScreen" || e.key === "PrintScreen") {
        e.preventDefault();
        e.stopPropagation();
        const shortcut = mapKeyboardEventToShortcut(e);
        if (shortcut) {
          applyRecordedShortcut(shortcut);
        }
      }
    };

    window.addEventListener("keydown", onKeyDown, true);
    window.addEventListener("keyup", onKeyUp, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
      window.removeEventListener("keyup", onKeyUp, true);
    };
  });

  const handleCommitOpacity = async (value: number) => {
    if (value === settings.glassOpacity) {
      onPreviewOpacity(null);
      return;
    }
    await commitPatch({ glassOpacity: value }, `Glass opacity · ${value}%`);
    onPreviewOpacity(null);
  };

  const activeCaptureDisplay =
    runtime?.activeHotkey && runtime.activeHotkey !== "Unavailable"
      ? runtime.activeHotkey
      : settings.captureHotkey;

  return (
    <section
      aria-labelledby={headingId}
      onKeyDown={(e) => {
        if (e.key === "Escape" && !recording) {
          e.stopPropagation();
          onClose();
        }
      }}
      className={`slate-card w-[336px] ${
        dockEdge === "bottom" ? "mb-2.5" : "mt-2.5"
      } p-3 space-y-2.5 text-left`}
    >
      {/* Header */}
      <div className="flex items-center justify-between pb-1.5 border-b border-white/[0.08]">
        <h2
          id={headingId}
          className="m-0 text-[11px] font-medium tracking-tight text-zinc-100"
        >
          Settings
        </h2>
        <button
          type="button"
          onClick={onClose}
          aria-label="Close settings"
          title="Close (Esc)"
          className="slate-btn w-6 h-6 -mr-1 rounded-md inline-flex items-center justify-center bg-transparent text-zinc-400 hover:text-white hover:bg-white/10 border-0 cursor-pointer text-[11px] transition-colors"
        >
          ✕
        </button>
      </div>

      {/* 1. Capture Hotkey */}
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="text-zinc-300">Capture hotkey</span>
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={busy}
            aria-pressed={recording === "capture"}
            onClick={() => {
              setErrorMsg("");
              setRecording((cur) => (cur === "capture" ? null : "capture"));
            }}
            title="Click then press a key combo (e.g. PrtScn, Alt+Shift+S, Ctrl+Shift+4)"
            className={`slate-btn min-h-[24px] px-2.5 py-0.5 rounded-lg text-[10px] font-medium border cursor-pointer transition-colors tabular-nums ${
              recording === "capture"
                ? "bg-white text-black border-white"
                : "bg-white/[0.07] text-zinc-100 border-white/12 hover:bg-white/[0.13]"
            }`}
          >
            {recording === "capture" ? "Press keys…" : activeCaptureDisplay}
          </button>
          {settings.captureHotkey !== "PrtScn" && recording !== "capture" && (
            <button
              type="button"
              disabled={busy}
              onClick={() =>
                void commitPatch({ captureHotkey: "PrtScn" }, "Hotkey reset · PrtScn")
              }
              title="Reset to PrtScn"
              className="slate-btn min-h-[24px] px-1.5 py-0.5 rounded-lg text-[10px] text-zinc-400 hover:text-white bg-transparent border-0 cursor-pointer"
            >
              Reset
            </button>
          )}
        </div>
      </div>

      {/* 2. Optional Toggle Shelf Hotkey */}
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="text-zinc-300">Shelf hotkey</span>
        <div className="flex items-center gap-1">
          <button
            type="button"
            disabled={busy}
            aria-pressed={recording === "toggleShelf"}
            onClick={() => {
              setErrorMsg("");
              setRecording((cur) => (cur === "toggleShelf" ? null : "toggleShelf"));
            }}
            title="Optional shortcut to expand or collapse Slate's shelf"
            className={`slate-btn min-h-[24px] px-2.5 py-0.5 rounded-lg text-[10px] font-medium border cursor-pointer transition-colors tabular-nums ${
              recording === "toggleShelf"
                ? "bg-white text-black border-white"
                : "bg-white/[0.07] text-zinc-200 border-white/12 hover:bg-white/[0.13]"
            }`}
          >
            {recording === "toggleShelf"
              ? "Press keys…"
              : settings.toggleShelfHotkey ?? "Off"}
          </button>
          {settings.toggleShelfHotkey && recording !== "toggleShelf" && (
            <button
              type="button"
              disabled={busy}
              aria-label="Clear shelf hotkey"
              title="Clear shelf hotkey"
              onClick={() =>
                void commitPatch({ toggleShelfHotkey: null }, "Shelf hotkey cleared")
              }
              className="slate-btn w-6 h-6 rounded-lg inline-flex items-center justify-center text-[10px] text-zinc-400 hover:text-white bg-transparent border-0 cursor-pointer"
            >
              ✕
            </button>
          )}
        </div>
      </div>

      {/* 3. Dock Edge (Top Edge | Bottom Edge) */}
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="text-zinc-300">Dock edge</span>
        <div
          role="group"
          aria-label="Dock edge position"
          className="inline-flex rounded-lg p-0.5 bg-white/[0.05] border border-white/10"
        >
          {(["top", "bottom"] as DockEdge[]).map((edge) => {
            const active = settings.dockEdge === edge;
            return (
              <button
                key={edge}
                type="button"
                disabled={busy}
                aria-pressed={active}
                onClick={() => {
                  if (active) return;
                  void commitPatch(
                    { dockEdge: edge },
                    edge === "top" ? "Docked to Top Edge" : "Docked to Bottom Edge",
                  );
                }}
                className={`slate-btn min-h-[22px] px-2.5 py-0.5 rounded-md text-[10px] font-medium border-0 cursor-pointer transition-colors ${
                  active
                    ? "bg-white text-black"
                    : "bg-transparent text-zinc-300 hover:text-white"
                }`}
              >
                {edge === "top" ? "Top" : "Bottom"}
              </button>
            );
          })}
        </div>
      </div>

      {/* 4. Temp Auto-Clean (24h | 7d | 30d | Never) */}
      <div className="flex items-center justify-between gap-2 text-[11px]">
        <span className="text-zinc-300">Temp auto-clean</span>
        <div
          role="group"
          aria-label="Temp screenshot auto-clean duration"
          className="inline-flex rounded-lg p-0.5 bg-white/[0.05] border border-white/10"
        >
          {EXPIRY_OPTIONS.map((opt) => {
            const active = settings.tempExpiry === opt.value;
            return (
              <button
                key={opt.value}
                type="button"
                disabled={busy}
                aria-pressed={active}
                onClick={() => {
                  if (active) return;
                  void commitPatch(
                    { tempExpiry: opt.value },
                    opt.value === "never"
                      ? "Temp auto-clean · Never"
                      : `Temp auto-clean · ${opt.label}`,
                  );
                }}
                className={`slate-btn min-h-[22px] px-2 py-0.5 rounded-md text-[10px] font-medium border-0 cursor-pointer transition-colors ${
                  active
                    ? "bg-white text-black"
                    : "bg-transparent text-zinc-300 hover:text-white"
                }`}
              >
                {opt.label}
              </button>
            );
          })}
        </div>
      </div>

      {/* 5. Glass Opacity Slider (live smoked-black translucency preview) */}
      <div className="space-y-0.5 text-[11px]">
        <div className="flex items-center justify-between">
          <label htmlFor={opacityId} className="text-zinc-300">
            Glass opacity
          </label>
          <span className="text-[10px] text-zinc-400 tabular-nums">
            {opacityDraft}%
          </span>
        </div>
        <input
          ref={sliderRef}
          id={opacityId}
          type="range"
          min={60}
          max={96}
          step={2}
          value={opacityDraft}
          aria-valuetext={`${opacityDraft}%`}
          onChange={(e) => {
            const val = Number(e.target.value);
            setOpacityDraft(val);
            onPreviewOpacity(val);
          }}
          onPointerUp={() => void handleCommitOpacity(opacityDraftRef.current)}
          onKeyUp={() => void handleCommitOpacity(opacityDraftRef.current)}
          onBlur={() => void handleCommitOpacity(opacityDraftRef.current)}
          className="slate-slider"
        />
      </div>

      {/* 6. Start at Login (OS-native switch) */}
      <div className="flex items-center justify-between gap-2 pt-0.5 text-[11px]">
        <label htmlFor={autostartId} className="text-zinc-300 cursor-pointer">
          Start at login
        </label>
        <input
          id={autostartId}
          type="checkbox"
          role="switch"
          checked={settings.startAtLogin}
          disabled={busy}
          {...({ switch: "" } as Record<string, string>)}
          onChange={(e) => {
            const enabled = e.target.checked;
            void commitPatch(
              { startAtLogin: enabled },
              enabled ? "Start at login · On" : "Start at login · Off",
            );
          }}
          className="slate-switch"
        />
      </div>

      {/* Inline validation/conflict feedback (only rendered when needed) */}
      {errorMsg && (
        <p
          role="alert"
          className="m-0 pt-1 text-[10px] text-amber-300 leading-snug"
        >
          {errorMsg}
        </p>
      )}

      {/* Quiet Quit Slate action (distinct from top-right ✕ which only closes Settings) */}
      <div className="pt-2 border-t border-white/[0.08] flex items-center justify-between gap-2">
        <span className="text-[10px] text-zinc-500">Slate · 100% offline</span>
        <button
          type="button"
          disabled={busy}
          onClick={() => void quitApp()}
          title="Quit Slate completely (exits background tray)"
          className="slate-btn min-h-[24px] px-2.5 py-0.5 rounded-lg text-[10px] font-medium text-zinc-400 hover:text-rose-200 hover:bg-rose-500/15 border border-white/[0.08] hover:border-rose-400/25 bg-transparent cursor-pointer transition-colors"
        >
          Quit Slate
        </button>
      </div>
    </section>
  );
}

export default SettingsCard;
