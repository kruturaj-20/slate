import { useCallback, useEffect, useRef, useState } from "react";
import {
  bulkDeleteCaptures,
  bulkMoveCaptures,
  copyCaptureToClipboard,
  DEFAULT_APP_SETTINGS,
  formatTempFolderLabel,
  getCaptureById,
  getRuntimeInfo,
  getSettings,
  listFolders,
  listTags,
  listTempCaptures,
  onCaptureFeedback,
  onCapturesUpdated,
  onOpenNoteCard,
  onOpenSettings,
  onSettingsUpdated,
  onShelfStateChanged,
  setShelfCollapsed,
  setShelfLayout,
  slateAssetUrl,
  startCapture,
  startCaptureDrag,
  type AppSettings,
  type CaptureItem,
  type CaptureMode,
  type FolderSummary,
  type RuntimeInfo,
} from "../lib/tauri";
import { FoldersPanel } from "./FoldersPanel";
import { NoteCard } from "./NoteCard";
import { SettingsCard } from "./SettingsCard";

type ShelfTab = "temp" | "folders";

const SHELF_SLOT_COUNT = 6;
const SHELF_W_OPEN = 652;
const SHELF_W_COLLAPSED = 300;
const SHELF_H_COLLAPSED = 52;
const SHELF_H_TEMP = 192;
const SHELF_H_TEMP_CARD = 564;
const SHELF_H_TEMP_SETTINGS = 536;
const SHELF_H_TEMP_ALL = 328;
const SHELF_H_TEMP_ALL_CARD = 668;
const SHELF_H_TEMP_ALL_SETTINGS = 640;
const SHELF_H_FOLDERS = 362;
const SHELF_H_FOLDERS_CARD = 720;
const SHELF_H_FOLDERS_SETTINGS = 704;

function CropIcon() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M6 2v14a2 2 0 0 0 2 2h14" />
      <path d="M18 22V8a2 2 0 0 0-2-2H2" />
    </svg>
  );
}

function WindowIcon() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <rect x="3" y="4" width="18" height="16" rx="2" />
      <path d="M3 9h18" />
    </svg>
  );
}

function FullIcon() {
  return (
    <svg
      width="12"
      height="12"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M4 9V5h4M20 9V5h-4M4 15v4h4M20 15v4h-4" />
    </svg>
  );
}

function ChevronDownIcon() {
  return (
    <svg
      width="11"
      height="11"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m6 9 6 6 6-6" />
    </svg>
  );
}

function ChevronUpIcon() {
  return (
    <svg
      width="11"
      height="11"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="m18 15-6-6-6 6" />
    </svg>
  );
}

function CheckGlyph() {
  return (
    <svg
      width="9"
      height="9"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="3.2"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <polyline points="20 6 9 17 4 12" />
    </svg>
  );
}

function ViewfinderGlyph() {
  return (
    <svg
      width="14"
      height="14"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.8"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M4 8V6a2 2 0 0 1 2-2h2" />
      <path d="M4 16v2a2 2 0 0 0 2 2h2" />
      <path d="M16 4h2a2 2 0 0 1 2 2v2" />
      <path d="M16 20h2a2 2 0 0 0 2-2v-2" />
      <circle cx="12" cy="12" r="2" fill="currentColor" stroke="none" />
    </svg>
  );
}

function formatCaptureTime(epochMs: number): string {
  const date = new Date(epochMs);
  return date.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
}

export function ShelfApp() {
  const [info, setInfo] = useState<RuntimeInfo | null>(null);
  const [settings, setSettings] = useState<AppSettings>(DEFAULT_APP_SETTINGS);
  const [previewOpacity, setPreviewOpacity] = useState<number | null>(null);
  const [captures, setCaptures] = useState<CaptureItem[]>([]);
  const [folders, setFolders] = useState<FolderSummary[]>([]);
  const [tags, setTags] = useState<string[]>([]);
  const [refreshTick, setRefreshTick] = useState(0);

  const [shelfTab, setShelfTab] = useState<ShelfTab>("temp");
  const [tempExpanded, setTempExpanded] = useState(false);
  const [collapsed, setCollapsed] = useState(false);
  const [activeMode, setActiveMode] = useState<CaptureMode>("crop");
  const [busyMode, setBusyMode] = useState<CaptureMode | null>(null);
  const [activeNoteItem, setActiveNoteItem] = useState<CaptureItem | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [autoFocusNote, setAutoFocusNote] = useState(false);
  const [statusMessage, setStatusMessage] = useState<string>("");
  const [layoutSyncTick, setLayoutSyncTick] = useState(0);

  // Horizontal Temp strip scroll arrow state (Option A)
  const [canScrollLeft, setCanScrollLeft] = useState(false);
  const [canScrollRight, setCanScrollRight] = useState(false);

  // Bulk-organize Multi-Select state (Temp -> permanent Folder or Delete)
  const [multiSelectMode, setMultiSelectMode] = useState(false);
  const [selectedIds, setSelectedIds] = useState<Set<string>>(() => new Set());
  const [bulkFolder, setBulkFolder] = useState<string>("");
  const [creatingBulkFolder, setCreatingBulkFolder] = useState(false);
  const [newBulkFolderName, setNewBulkFolderName] = useState("");
  const [bulkBusy, setBulkBusy] = useState(false);
  const [confirmBulkDelete, setConfirmBulkDelete] = useState(false);

  const statusTimerRef = useRef<number | undefined>(undefined);
  const confirmDeleteTimerRef = useRef<number | undefined>(undefined);
  const toolbarRef = useRef<HTMLDivElement | null>(null);
  const tempStripRef = useRef<HTMLDivElement | null>(null);
  const bulkFolderInputRef = useRef<HTMLInputElement | null>(null);
  const lastSelectedIdRef = useRef<string | null>(null);
  const thumbDragRef = useRef<{
    item: CaptureItem;
    x: number;
    y: number;
    dragged: boolean;
    modifier: boolean;
    shiftKey: boolean;
  } | null>(null);

  const showStatus = useCallback((message: string) => {
    if (!message) return;
    setStatusMessage(message);
    window.clearTimeout(statusTimerRef.current);
    statusTimerRef.current = window.setTimeout(() => {
      setStatusMessage("");
    }, 2400);
  }, []);

  const exitMultiSelect = useCallback(() => {
    window.clearTimeout(confirmDeleteTimerRef.current);
    setMultiSelectMode(false);
    setSelectedIds(new Set());
    setCreatingBulkFolder(false);
    setNewBulkFolderName("");
    setConfirmBulkDelete(false);
    lastSelectedIdRef.current = null;
  }, []);

  const activeNoteIdRef = useRef<string | null>(null);
  activeNoteIdRef.current = activeNoteItem?.id ?? null;

  const refreshLibrary = useCallback(async () => {
    try {
      const [tempItems, folderList, tagList] = await Promise.all([
        listTempCaptures(),
        listFolders(),
        listTags(),
      ]);
      setCaptures(tempItems);
      setFolders(folderList);
      setTags(tagList);
      setRefreshTick((t) => t + 1);

      // Prune stale multi-select IDs if captures moved/expired/deleted
      setSelectedIds((prev) => {
        if (prev.size === 0) return prev;
        const validIds = new Set(tempItems.map((i) => i.id));
        const next = new Set<string>();
        for (const id of prev) {
          if (validIds.has(id)) next.add(id);
        }
        return next.size === prev.size ? prev : next;
      });

      if (tempItems.length === 0) {
        setTempExpanded(false);
        setMultiSelectMode(false);
      }

      const openId = activeNoteIdRef.current;
      if (openId) {
        const freshTemp = tempItems.find((i) => i.id === openId);
        if (freshTemp) {
          setActiveNoteItem(freshTemp);
        } else {
          try {
            const freshPerm = await getCaptureById(openId);
            if (activeNoteIdRef.current === openId) {
              setActiveNoteItem(freshPerm);
            }
          } catch {
            if (activeNoteIdRef.current === openId) {
              setActiveNoteItem(null);
            }
          }
        }
      }
    } catch {
      // Keep previous state on transient read hiccup
    }
  }, []);

  // Keep bulk target folder synced when entering Multi-Select or when folder list changes
  useEffect(() => {
    if (!multiSelectMode) return;
    if (folders.length === 0) {
      setCreatingBulkFolder(true);
    } else if (!creatingBulkFolder) {
      const exists = folders.some((f) => f.name === bulkFolder);
      if (!exists) {
        setBulkFolder(folders[0].name);
      }
    }
  }, [multiSelectMode, folders, bulkFolder, creatingBulkFolder]);

  // Focus inline new folder input whenever activated in Multi-Select
  useEffect(() => {
    if (multiSelectMode && creatingBulkFolder) {
      requestAnimationFrame(() => bulkFolderInputRef.current?.focus());
    }
  }, [multiSelectMode, creatingBulkFolder]);

  // Esc exits Multi-Select cleanly when active
  useEffect(() => {
    if (!multiSelectMode) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.defaultPrevented) return;
      if (e.key === "Escape") {
        e.preventDefault();
        exitMultiSelect();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [multiSelectMode, exitMultiSelect]);

  // Live smoked-black glass opacity custom properties (stays genuinely black, never muddy gray)
  useEffect(() => {
    const effective = previewOpacity ?? settings.glassOpacity;
    const alpha = Math.max(0.6, Math.min(0.96, effective / 100));
    const elevated = Math.min(0.96, alpha + 0.04);
    const root = document.documentElement.style;
    root.setProperty("--slate-glass-bg", `rgba(7, 8, 10, ${alpha.toFixed(2)})`);
    root.setProperty("--slate-tab-bg", `rgba(7, 8, 10, ${elevated.toFixed(2)})`);
    root.setProperty("--slate-card-bg", `rgba(7, 8, 10, ${elevated.toFixed(2)})`);
  }, [settings.glassOpacity, previewOpacity]);

  useEffect(() => {
    let active = true;
    const unlisteners: Array<() => void> = [];

    Promise.all([getRuntimeInfo(), getSettings()])
      .then(([runtime, loadedSettings]) => {
        if (!active) return;
        setInfo(runtime);
        setCollapsed(runtime.collapsed);
        setSettings(loadedSettings);
      })
      .catch(() => {});

    void refreshLibrary();

    onCapturesUpdated(() => {
      if (active) void refreshLibrary();
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    onShelfStateChanged((payload) => {
      if (!active) return;
      setCollapsed(payload.collapsed);
      if (payload.collapsed) {
        setActiveNoteItem(null);
        setSettingsOpen(false);
        exitMultiSelect();
      }
      // Re-verify native window height even when `collapsed` stays `false` (e.g. PrtScn -> Esc).
      setLayoutSyncTick((t) => t + 1);
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    onCaptureFeedback((payload) => {
      if (active) showStatus(payload.message);
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    onOpenNoteCard((payload) => {
      if (!active) return;
      setCollapsed(false);
      setShelfTab("temp");
      setSettingsOpen(false);
      exitMultiSelect();
      setActiveNoteItem(payload.item);
      setAutoFocusNote(true);
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    onSettingsUpdated((payload) => {
      if (!active) return;
      setSettings(payload.settings);
      setInfo(payload.runtime);
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    onOpenSettings(() => {
      if (!active) return;
      setCollapsed(false);
      setActiveNoteItem(null);
      exitMultiSelect();
      setSettingsOpen(true);
      void getSettings()
        .then((fresh) => {
          if (active) setSettings(fresh);
        })
        .catch(() => {});
    })
      .then((fn) => unlisteners.push(fn))
      .catch(() => {});

    return () => {
      active = false;
      window.clearTimeout(statusTimerRef.current);
      window.clearTimeout(confirmDeleteTimerRef.current);
      for (const unlisten of unlisteners) unlisten();
    };
  }, [refreshLibrary, showStatus, exitMultiSelect]);

  // Synchronize native transparent window size smoothly to the exact active UI silhouette.
  const hasOpenNote = activeNoteItem !== null;
  useEffect(() => {
    if (collapsed) {
      void setShelfLayout(SHELF_W_COLLAPSED, SHELF_H_COLLAPSED);
      return;
    }

    if (shelfTab === "folders") {
      const h = hasOpenNote
        ? SHELF_H_FOLDERS_CARD
        : settingsOpen
          ? SHELF_H_FOLDERS_SETTINGS
          : SHELF_H_FOLDERS;
      void setShelfLayout(SHELF_W_OPEN, h);
    } else if (tempExpanded) {
      const h = hasOpenNote
        ? SHELF_H_TEMP_ALL_CARD
        : settingsOpen
          ? SHELF_H_TEMP_ALL_SETTINGS
          : SHELF_H_TEMP_ALL;
      void setShelfLayout(SHELF_W_OPEN, h);
    } else {
      const h = hasOpenNote
        ? SHELF_H_TEMP_CARD
        : settingsOpen
          ? SHELF_H_TEMP_SETTINGS
          : SHELF_H_TEMP;
      void setShelfLayout(SHELF_W_OPEN, h);
    }
  }, [
    collapsed,
    shelfTab,
    tempExpanded,
    hasOpenNote,
    settingsOpen,
    settings.dockEdge,
    layoutSyncTick,
  ]);

  // Track horizontal Temp strip scroll edges and convert vertical mouse wheel to smooth horizontal scroll.
  const updateStripScrollEdges = useCallback(() => {
    const el = tempStripRef.current;
    if (!el) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    const maxScroll = el.scrollWidth - el.clientWidth;
    setCanScrollLeft(el.scrollLeft > 2);
    setCanScrollRight(maxScroll - el.scrollLeft > 2);
  }, []);

  useEffect(() => {
    if (collapsed || shelfTab !== "temp" || tempExpanded) {
      setCanScrollLeft(false);
      setCanScrollRight(false);
      return;
    }
    const el = tempStripRef.current;
    if (!el) return;

    const raf = requestAnimationFrame(updateStripScrollEdges);
    const onScroll = () => updateStripScrollEdges();
    const onWheel = (e: WheelEvent) => {
      if (el.scrollWidth <= el.clientWidth + 1) return;
      if (Math.abs(e.deltaY) > Math.abs(e.deltaX)) {
        e.preventDefault();
        el.scrollLeft += e.deltaY;
        updateStripScrollEdges();
      }
    };

    el.addEventListener("scroll", onScroll, { passive: true });
    el.addEventListener("wheel", onWheel, { passive: false });
    return () => {
      cancelAnimationFrame(raf);
      el.removeEventListener("scroll", onScroll);
      el.removeEventListener("wheel", onWheel);
    };
  }, [collapsed, shelfTab, tempExpanded, captures.length, updateStripScrollEdges]);

  const scrollStripBy = (direction: -1 | 1) => {
    const el = tempStripRef.current;
    if (!el) return;
    const step = Math.round(el.clientWidth * 0.55);
    el.scrollBy({ left: direction * step, behavior: "smooth" });
  };

  // Roving tabindex fallback for the capture toolbar when native `focusgroup` is unavailable.
  useEffect(() => {
    const bar = toolbarRef.current;
    if (!bar || "focusGroup" in HTMLElement.prototype) {
      return;
    }

    const getButtons = () =>
      Array.from(bar.querySelectorAll<HTMLButtonElement>("button"));

    const syncTabStops = (activeBtn?: HTMLButtonElement) => {
      const buttons = getButtons();
      buttons.forEach((btn, idx) => {
        btn.tabIndex = activeBtn
          ? btn === activeBtn
            ? 0
            : -1
          : idx === 0
            ? 0
            : -1;
      });
    };

    syncTabStops();

    const onFocusIn = (event: FocusEvent) => {
      const target = event.target;
      if (target instanceof HTMLButtonElement && getButtons().includes(target)) {
        syncTabStops(target);
      }
    };

    const onKeyDown = (event: KeyboardEvent) => {
      const buttons = getButtons();
      const idx = buttons.indexOf(document.activeElement as HTMLButtonElement);
      if (idx === -1 || buttons.length === 0) return;

      let nextIdx: number | null = null;
      if (event.key === "ArrowRight") nextIdx = (idx + 1) % buttons.length;
      else if (event.key === "ArrowLeft")
        nextIdx = (idx - 1 + buttons.length) % buttons.length;
      else if (event.key === "Home") nextIdx = 0;
      else if (event.key === "End") nextIdx = buttons.length - 1;

      if (nextIdx !== null) {
        event.preventDefault();
        syncTabStops(buttons[nextIdx]);
        buttons[nextIdx].focus();
      }
    };

    bar.addEventListener("focusin", onFocusIn);
    bar.addEventListener("keydown", onKeyDown);
    return () => {
      bar.removeEventListener("focusin", onFocusIn);
      bar.removeEventListener("keydown", onKeyDown);
    };
  }, [collapsed, settings.dockEdge]);

  const enterMultiSelect = (opts?: { expandAll?: boolean; initialIds?: string[]; anchorId?: string }) => {
    setActiveNoteItem(null);
    setSettingsOpen(false);
    setConfirmBulkDelete(false);
    setMultiSelectMode(true);
    if (opts?.expandAll && captures.length > SHELF_SLOT_COUNT) {
      setTempExpanded(true);
    }
    if (opts?.initialIds) {
      setSelectedIds(new Set(opts.initialIds));
      lastSelectedIdRef.current =
        opts.anchorId ?? opts.initialIds[opts.initialIds.length - 1] ?? null;
    } else {
      setSelectedIds(new Set());
      lastSelectedIdRef.current = null;
    }
    if (folders.length === 0) {
      setCreatingBulkFolder(true);
      setNewBulkFolderName("");
    } else {
      setCreatingBulkFolder(false);
      if (!folders.some((f) => f.name === bulkFolder)) {
        setBulkFolder(folders[0].name);
      }
    }
  };

  const toggleItemSelection = (item: CaptureItem, shiftKey: boolean) => {
    window.clearTimeout(confirmDeleteTimerRef.current);
    setConfirmBulkDelete(false);

    if (shiftKey && captures.length > 0) {
      const targetIdx = captures.findIndex((c) => c.id === item.id);
      const anchorIdx = lastSelectedIdRef.current
        ? captures.findIndex((c) => c.id === lastSelectedIdRef.current)
        : 0;
      if (targetIdx !== -1) {
        const start = Math.min(anchorIdx === -1 ? 0 : anchorIdx, targetIdx);
        const end = Math.max(anchorIdx === -1 ? 0 : anchorIdx, targetIdx);
        setSelectedIds((prev) => {
          const next = new Set(prev);
          for (let i = start; i <= end; i += 1) {
            next.add(captures[i].id);
          }
          return next;
        });
        lastSelectedIdRef.current = item.id;
        return;
      }
    }

    setSelectedIds((prev) => {
      const next = new Set(prev);
      if (next.has(item.id)) {
        next.delete(item.id);
      } else {
        next.add(item.id);
      }
      return next;
    });
    lastSelectedIdRef.current = item.id;
  };

  const handleToggleSelectAll = () => {
    window.clearTimeout(confirmDeleteTimerRef.current);
    setConfirmBulkDelete(false);
    if (selectedIds.size === captures.length && captures.length > 0) {
      setSelectedIds(new Set());
      lastSelectedIdRef.current = null;
    } else {
      setSelectedIds(new Set(captures.map((c) => c.id)));
      lastSelectedIdRef.current = captures[captures.length - 1]?.id ?? null;
    }
  };

  const handleBulkMove = async () => {
    if (bulkBusy || selectedIds.size === 0) return;
    const targetFolder = (
      creatingBulkFolder || folders.length === 0
        ? newBulkFolderName
        : bulkFolder
    ).trim();
    if (!targetFolder) {
      bulkFolderInputRef.current?.focus();
      showStatus("Enter a folder name");
      return;
    }

    setBulkBusy(true);
    try {
      const res = await bulkMoveCaptures(Array.from(selectedIds), targetFolder);
      const remaining = Math.max(0, captures.length - res.movedCount);
      setBulkFolder(res.folder);
      exitMultiSelect();
      if (remaining === 0) {
        setTempExpanded(false);
      }
      showStatus(`Moved ${res.movedCount} to ${res.folder}`);
      await refreshLibrary();
    } catch (err) {
      showStatus(typeof err === "string" ? err : "Could not move captures");
    } finally {
      setBulkBusy(false);
    }
  };

  const handleBulkDelete = async () => {
    if (bulkBusy || selectedIds.size === 0) return;
    if (!confirmBulkDelete) {
      setConfirmBulkDelete(true);
      window.clearTimeout(confirmDeleteTimerRef.current);
      confirmDeleteTimerRef.current = window.setTimeout(() => {
        setConfirmBulkDelete(false);
      }, 3000);
      return;
    }

    window.clearTimeout(confirmDeleteTimerRef.current);
    setBulkBusy(true);
    try {
      const deletedCount = await bulkDeleteCaptures(Array.from(selectedIds));
      const remaining = Math.max(0, captures.length - deletedCount);
      exitMultiSelect();
      if (remaining === 0) {
        setTempExpanded(false);
      }
      showStatus(
        `Deleted ${deletedCount} ${deletedCount === 1 ? "capture" : "captures"}`,
      );
      await refreshLibrary();
    } catch (err) {
      showStatus(typeof err === "string" ? err : "Could not delete captures");
    } finally {
      setBulkBusy(false);
    }
  };

  const handleCapture = async (mode: CaptureMode) => {
    if (busyMode) return;
    setActiveMode(mode);
    setBusyMode(mode);
    setActiveNoteItem(null);
    setSettingsOpen(false);
    exitMultiSelect();
    try {
      await startCapture(mode);
    } catch (err) {
      const msg = typeof err === "string" ? err : "Capture failed";
      showStatus(msg);
    } finally {
      setBusyMode(null);
    }
  };

  const handleSelectCapture = (item: CaptureItem) => {
    setAutoFocusNote(false);
    setSettingsOpen(false);
    setActiveNoteItem((cur) => (cur?.id === item.id ? null : item));
  };

  const handleToggleSettings = () => {
    setSettingsOpen((open) => {
      const next = !open;
      if (next) {
        setActiveNoteItem(null);
        exitMultiSelect();
        void getSettings()
          .then((fresh) => setSettings(fresh))
          .catch(() => {});
      }
      return next;
    });
  };

  const handleQuickCopy = async (item: CaptureItem) => {
    if (multiSelectMode) return;
    try {
      await copyCaptureToClipboard(item.id);
      showStatus(`Copied · ${item.width} × ${item.height}`);
    } catch {
      showStatus("Copy failed");
    }
  };

  const handleDragOut = (item: CaptureItem) => {
    showStatus("Dragging PNG…");
    void startCaptureDrag(item.id).catch(() => {
      showStatus("Drag unavailable");
    });
  };

  const handleTempPointerDown = (
    e: React.PointerEvent<HTMLButtonElement>,
    item: CaptureItem,
  ) => {
    if (e.button !== 0) return;
    thumbDragRef.current = {
      item,
      x: e.clientX,
      y: e.clientY,
      dragged: false,
      modifier: e.ctrlKey || e.metaKey || e.shiftKey,
      shiftKey: e.shiftKey,
    };
  };

  const handleTempPointerMove = (e: React.PointerEvent<HTMLButtonElement>) => {
    const origin = thumbDragRef.current;
    if (!origin || origin.dragged || multiSelectMode || origin.modifier) return;
    if (Math.hypot(e.clientX - origin.x, e.clientY - origin.y) >= 6) {
      origin.dragged = true;
      handleDragOut(origin.item);
    }
  };

  const handleTempPointerUp = (e: React.PointerEvent<HTMLButtonElement>) => {
    const origin = thumbDragRef.current;
    thumbDragRef.current = null;
    if (!origin || origin.dragged) return;

    const isShift = e.shiftKey || origin.shiftKey;
    const isMod = e.ctrlKey || e.metaKey || origin.modifier;

    if (multiSelectMode) {
      toggleItemSelection(origin.item, isShift);
    } else if (isShift) {
      const targetIdx = captures.findIndex((c) => c.id === origin.item.id);
      const rangeIds =
        targetIdx >= 0
          ? captures.slice(0, targetIdx + 1).map((c) => c.id)
          : [origin.item.id];
      enterMultiSelect({ initialIds: rangeIds, anchorId: origin.item.id });
    } else if (isMod) {
      enterMultiSelect({
        initialIds: [origin.item.id],
        anchorId: origin.item.id,
      });
    } else {
      handleSelectCapture(origin.item);
    }
  };

  const handleToggleCollapse = async (nextCollapsed: boolean) => {
    if (nextCollapsed) {
      setActiveNoteItem(null);
      setSettingsOpen(false);
      exitMultiSelect();
    }
    setCollapsed(nextCollapsed);
    await setShelfCollapsed(nextCollapsed);
  };

  const dockEdge = settings.dockEdge;
  const isBottom = dockEdge === "bottom";
  const tempLabel = formatTempFolderLabel(settings.tempExpiry);
  const hotkeyLabel = info?.activeHotkey ?? settings.captureHotkey;
  const showAllToggle = captures.length > SHELF_SLOT_COUNT || tempExpanded;
  const allSelected = captures.length > 0 && selectedIds.size === captures.length;
  const effectiveBulkTarget = (
    creatingBulkFolder || folders.length === 0 ? newBulkFolderName : bulkFolder
  ).trim();
  const compactItems: Array<CaptureItem | null> =
    captures.length > SHELF_SLOT_COUNT
      ? captures
      : Array.from({ length: SHELF_SLOT_COUNT }, (_, idx) => captures[idx] ?? null);

  const renderTempThumb = (item: CaptureItem, inStrip: boolean) => {
    const isChecked = multiSelectMode && selectedIds.has(item.id);
    const isNoteOpen = !multiSelectMode && activeNoteItem?.id === item.id;
    return (
      <button
        key={item.id}
        type="button"
        aria-pressed={multiSelectMode ? isChecked : undefined}
        onPointerDown={(e) => handleTempPointerDown(e, item)}
        onPointerMove={handleTempPointerMove}
        onPointerUp={handleTempPointerUp}
        onPointerCancel={() => {
          thumbDragRef.current = null;
        }}
        onClick={(e) => {
          if (e.detail !== 0) return;
          if (multiSelectMode) {
            toggleItemSelection(item, e.shiftKey);
          } else {
            handleSelectCapture(item);
          }
        }}
        onDoubleClick={() => void handleQuickCopy(item)}
        title={
          multiSelectMode
            ? `Click to ${isChecked ? "deselect" : "select"} · Shift+Click for range`
            : `${item.width} × ${item.height} · ${formatCaptureTime(item.createdAtMs)} · Click for note · Drag out to share · Ctrl+Click to multi-select`
        }
        className={`thumb-trigger group flex flex-col items-center gap-1 cursor-pointer bg-transparent border-0 p-0 text-left ${
          inStrip ? "shrink-0 w-[calc((100%-50px)/6)]" : "w-full min-w-0"
        }`}
      >
        <div
          className={`thumb-card w-full aspect-[4/3] rounded-lg overflow-hidden relative ${
            isChecked
              ? "border-white/90 ring-1 ring-white/35"
              : isNoteOpen
                ? "border-white/85"
                : ""
          }`}
        >
          <img
            src={slateAssetUrl(item.thumbPath, item.updatedAtMs)}
            alt={`Screenshot ${item.width} by ${item.height}`}
            className="w-full h-full object-cover block"
            draggable={false}
          />
          {multiSelectMode && (
            <span
              aria-hidden="true"
              className={`absolute top-1 right-1 w-4 h-4 rounded-full flex items-center justify-center transition-colors ${
                isChecked
                  ? "bg-white text-black shadow-sm"
                  : "bg-black/65 border border-white/40 text-transparent"
              }`}
            >
              <CheckGlyph />
            </span>
          )}
        </div>
        <span
          className={`text-[10px] font-medium truncate max-w-full leading-tight ${
            isChecked || isNoteOpen
              ? "text-white"
              : "text-zinc-400 group-hover:text-white"
          }`}
        >
          {item.note.trim() ? item.note.trim() : "Temp"}
        </span>
      </button>
    );
  };

  // 1. Curved Smoked-Black Canopy (flips cleanly between Top Edge and Bottom Edge)
  const canopyNode = !collapsed ? (
    <section
      aria-label="Slate recent captures shelf"
      className={`slate-canopy shrink-0 ${
        isBottom ? "slate-canopy-bottom pt-2 pb-3" : "slate-canopy-top pt-3 pb-2"
      } w-[620px] px-7`}
    >
      {shelfTab === "temp" ? (
        tempExpanded ? (
          <div
            className={`${
              hasOpenNote || settingsOpen ? "h-[178px]" : "h-[216px]"
            } overflow-y-auto slate-scroll pr-1 pt-0.5`}
          >
            <div className="grid grid-cols-6 gap-2.5 items-start">
              {captures.map((item) => renderTempThumb(item, false))}
            </div>
          </div>
        ) : (
          <div className="relative group/strip">
            <div
              ref={tempStripRef}
              className={`slate-strip-scroll flex items-start gap-2.5 pt-0.5 -mt-0.5 ${
                canScrollLeft ? "more-start" : ""
              } ${canScrollRight ? "more-end" : ""}`}
            >
              {compactItems.map((item, idx) =>
                item ? (
                  renderTempThumb(item, true)
                ) : (
                  <button
                    key={`empty-${idx}`}
                    type="button"
                    onClick={() => void handleCapture("crop")}
                    title={`Capture screenshot (${hotkeyLabel})`}
                    aria-label={
                      idx === 0 && captures.length === 0
                        ? `Capture first screenshot with ${hotkeyLabel}`
                        : "Empty Temp slot — click to capture"
                    }
                    className="thumb-trigger shrink-0 w-[calc((100%-50px)/6)] group flex flex-col items-center gap-1 cursor-pointer bg-transparent border-0 p-0"
                  >
                    <div className="thumb-card-empty w-full aspect-[4/3] rounded-lg flex items-center justify-center text-zinc-600 group-hover:text-zinc-400 group-hover:border-white/20 transition-colors">
                      {idx === 0 && captures.length === 0 ? (
                        <ViewfinderGlyph />
                      ) : null}
                    </div>
                    <span className="text-[10px] text-zinc-600 group-hover:text-zinc-400 truncate max-w-full leading-tight">
                      {idx === 0 && captures.length === 0 ? hotkeyLabel : "·"}
                    </span>
                  </button>
                ),
              )}
            </div>

            {canScrollLeft && (
              <button
                type="button"
                aria-label="Scroll Temp screenshots left"
                title="Scroll left"
                onClick={() => scrollStripBy(-1)}
                className="slate-btn absolute left-0 top-[32px] -translate-y-1/2 -translate-x-2.5 z-10 w-6 h-6 rounded-full inline-flex items-center justify-center bg-black/85 border border-white/25 text-zinc-100 hover:bg-black hover:border-white/50 text-[13px] leading-none shadow-lg cursor-pointer opacity-60 group-hover/strip:opacity-100 focus-visible:opacity-100 transition-opacity"
              >
                ‹
              </button>
            )}
            {canScrollRight && (
              <button
                type="button"
                aria-label="Scroll Temp screenshots right"
                title="Scroll right"
                onClick={() => scrollStripBy(1)}
                className="slate-btn absolute right-0 top-[32px] -translate-y-1/2 translate-x-2.5 z-10 w-6 h-6 rounded-full inline-flex items-center justify-center bg-black/85 border border-white/25 text-zinc-100 hover:bg-black hover:border-white/50 text-[13px] leading-none shadow-lg cursor-pointer opacity-60 group-hover/strip:opacity-100 focus-visible:opacity-100 transition-opacity"
              >
                ›
              </button>
            )}
          </div>
        )
      ) : (
        <FoldersPanel
          folders={folders}
          tags={tags}
          tempLabel={tempLabel}
          refreshTick={refreshTick}
          selectedId={activeNoteItem?.id ?? null}
          onSelectCapture={handleSelectCapture}
          onDoubleClickCapture={(item) => void handleQuickCopy(item)}
          onDragCapture={handleDragOut}
          onFolderCreated={() => void refreshLibrary()}
          onStatus={showStatus}
        />
      )}

      {/* Subtle Shelf Footer: Normal mode OR Single-Row Inline Multi-Select Bar */}
      {shelfTab === "temp" && multiSelectMode ? (
        <div
          role="region"
          aria-label="Bulk organize Temp captures"
          className="mt-2 pt-1.5 border-t border-white/[0.08] flex items-center justify-between gap-2 text-[10px] text-zinc-400"
        >
          <div className="flex items-center gap-1.5 shrink-0">
            <button
              type="button"
              disabled={bulkBusy || captures.length === 0}
              onClick={handleToggleSelectAll}
              className="slate-btn bg-transparent border-0 p-0 text-zinc-200 hover:text-white disabled:opacity-40 cursor-pointer transition-colors"
            >
              {allSelected ? "Clear" : "Select all"}
            </button>
            <span className="opacity-30" aria-hidden="true">
              ·
            </span>
            <span className="tabular-nums text-zinc-300">
              {selectedIds.size} selected
            </span>
          </div>

          <div className="flex items-center gap-1.5 min-w-0">
            {!creatingBulkFolder && folders.length > 0 ? (
              <select
                aria-label="Destination folder"
                value={bulkFolder}
                disabled={bulkBusy}
                onChange={(e) => {
                  const val = e.target.value;
                  if (val === "__new__") {
                    setCreatingBulkFolder(true);
                    setNewBulkFolderName("");
                  } else {
                    setBulkFolder(val);
                  }
                }}
                className="slate-select px-1.5 py-0.5 text-[10px] max-w-[132px] truncate"
              >
                {folders.map((f) => (
                  <option key={f.name} value={f.name}>
                    {f.name}
                  </option>
                ))}
                <option value="__new__">+ New folder…</option>
              </select>
            ) : (
              <div className="inline-flex items-center gap-1">
                <input
                  ref={bulkFolderInputRef}
                  type="text"
                  value={newBulkFolderName}
                  disabled={bulkBusy}
                  autoCorrect="off"
                  spellCheck={false}
                  aria-label="New folder name"
                  placeholder="New folder…"
                  onChange={(e) => setNewBulkFolderName(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === "Enter") {
                      if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                      e.preventDefault();
                      void handleBulkMove();
                    } else if (e.key === "Escape") {
                      e.preventDefault();
                      e.stopPropagation();
                      if (folders.length > 0) {
                        setCreatingBulkFolder(false);
                        setNewBulkFolderName("");
                      } else {
                        exitMultiSelect();
                      }
                    }
                  }}
                  className="slate-input w-[112px] rounded-md px-2 py-0.5 text-[10px] bg-white/[0.08] border border-white/18 text-zinc-100 placeholder-zinc-500 outline-none focus:border-white/35"
                />
                {folders.length > 0 && (
                  <button
                    type="button"
                    disabled={bulkBusy}
                    aria-label="Choose existing folder"
                    title="Choose existing folder"
                    onClick={() => {
                      setCreatingBulkFolder(false);
                      setNewBulkFolderName("");
                    }}
                    className="slate-btn bg-transparent border-0 p-0 text-[10px] text-zinc-400 hover:text-white cursor-pointer"
                  >
                    ✕
                  </button>
                )}
              </div>
            )}

            <button
              type="button"
              disabled={bulkBusy || selectedIds.size === 0 || !effectiveBulkTarget}
              onClick={() => void handleBulkMove()}
              className="slate-btn px-2 py-0.5 rounded-md text-[10px] font-medium bg-white text-black hover:bg-zinc-200 disabled:opacity-35 border-0 cursor-pointer transition-colors"
            >
              {bulkBusy ? "Moving…" : "Move"}
            </button>

            <span className="opacity-30" aria-hidden="true">
              ·
            </span>

            <button
              type="button"
              disabled={bulkBusy || selectedIds.size === 0}
              onClick={() => void handleBulkDelete()}
              title={
                confirmBulkDelete
                  ? "Click again to permanently delete selected screenshots"
                  : "Delete selected screenshots from Temp"
              }
              className={`slate-btn bg-transparent border-0 p-0 cursor-pointer disabled:opacity-35 transition-colors ${
                confirmBulkDelete
                  ? "text-rose-300 font-medium"
                  : "text-zinc-400 hover:text-rose-300"
              }`}
            >
              {confirmBulkDelete ? `Delete ${selectedIds.size}?` : "Delete"}
            </button>

            <span className="opacity-30" aria-hidden="true">
              ·
            </span>

            <button
              type="button"
              disabled={bulkBusy}
              onClick={exitMultiSelect}
              className="slate-btn bg-transparent border-0 p-0 text-zinc-400 hover:text-white cursor-pointer transition-colors"
            >
              Cancel
            </button>
          </div>
        </div>
      ) : (
        <div className="mt-2 pt-1.5 border-t border-white/[0.08] flex items-center justify-between gap-3 text-[10px] text-zinc-400">
          <div
            role="tablist"
            aria-label="Shelf space"
            className="flex items-center gap-2 shrink-0"
          >
            <button
              type="button"
              role="tab"
              aria-selected={shelfTab === "temp" && !tempExpanded}
              onClick={() => {
                setShelfTab("temp");
                setTempExpanded(false);
                setActiveNoteItem(null);
              }}
              className={`slate-btn bg-transparent border-0 p-0 cursor-pointer transition-colors tabular-nums ${
                shelfTab === "temp" && !tempExpanded
                  ? "text-white font-medium"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              {!showAllToggle && captures.length > 0
                ? `Temp (${captures.length})`
                : "Temp"}
            </button>

            {showAllToggle && (
              <>
                <span className="opacity-30" aria-hidden="true">
                  ·
                </span>
                <button
                  type="button"
                  role="tab"
                  aria-selected={shelfTab === "temp" && tempExpanded}
                  title={
                    tempExpanded
                      ? "Switch back to compact horizontal Temp strip"
                      : `Expand all ${captures.length} Temp screenshots`
                  }
                  onClick={() => {
                    if (shelfTab === "temp" && tempExpanded) {
                      setTempExpanded(false);
                    } else {
                      setShelfTab("temp");
                      setTempExpanded(true);
                    }
                    setActiveNoteItem(null);
                  }}
                  className={`slate-btn bg-transparent border-0 p-0 cursor-pointer transition-colors tabular-nums ${
                    shelfTab === "temp" && tempExpanded
                      ? "text-white font-medium"
                      : "text-zinc-400 hover:text-zinc-200"
                  }`}
                >
                  All ({captures.length})
                </button>
              </>
            )}

            <span className="opacity-30" aria-hidden="true">
              ·
            </span>
            <button
              type="button"
              role="tab"
              aria-selected={shelfTab === "folders"}
              onClick={() => {
                setShelfTab("folders");
                setActiveNoteItem(null);
                exitMultiSelect();
              }}
              className={`slate-btn bg-transparent border-0 p-0 cursor-pointer transition-colors ${
                shelfTab === "folders"
                  ? "text-white font-medium"
                  : "text-zinc-400 hover:text-zinc-200"
              }`}
            >
              Folders
            </button>
          </div>

          <div className="flex-1 min-w-0 text-center truncate">
            {statusMessage ? (
              <p
                role="status"
                aria-live="polite"
                className="m-0 text-[10px] text-zinc-200 truncate tabular-nums"
              >
                {statusMessage}
              </p>
            ) : shelfTab === "temp" && captures.length > SHELF_SLOT_COUNT ? (
              <button
                type="button"
                onClick={() => enterMultiSelect({ expandAll: true })}
                title="Select Temp screenshots to move into a permanent folder"
                className="slate-btn bg-transparent border-0 p-0 text-[10px] text-zinc-400 hover:text-white cursor-pointer truncate max-w-full tabular-nums transition-colors"
              >
                <span>{captures.length} in Temp</span>
                <span className="mx-1 opacity-40" aria-hidden="true">
                  ·
                </span>
                <span className="text-zinc-200 underline decoration-white/25 underline-offset-2">
                  Move to folder?
                </span>
              </button>
            ) : (
              <p role="status" aria-live="polite" className="m-0 text-[10px]" />
            )}
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              aria-expanded={settingsOpen}
              onClick={handleToggleSettings}
              className={`slate-btn bg-transparent border-0 p-0 cursor-pointer transition-colors ${
                settingsOpen
                  ? "text-white font-medium"
                  : "text-zinc-400 hover:text-white"
              }`}
            >
              Settings
            </button>
            <span className="opacity-30" aria-hidden="true">
              ·
            </span>
            <button
              type="button"
              onClick={() => void handleToggleCollapse(true)}
              className="slate-btn bg-transparent border-0 p-0 text-zinc-400 hover:text-white cursor-pointer transition-colors"
            >
              Hide
            </button>
          </div>
        </div>
      )}
    </section>
  ) : null;

  // 2. Seamlessly Attached 3-Button Capture Tab [ Crop | Window | Full ]
  const tabNode = (
    <div
      ref={toolbarRef}
      role="toolbar"
      aria-label="Capture tools"
      {...({ focusgroup: "toolbar wrap" } as Record<string, string>)}
      className={`slate-tab shrink-0 ${
        isBottom ? "slate-tab-bottom" : "slate-tab-top"
      } inline-flex items-stretch overflow-hidden divide-x divide-white/12 ${
        collapsed ? "my-0" : isBottom ? "-mb-px" : "-mt-px"
      }`}
    >
      <button
        type="button"
        onClick={() => void handleCapture("crop")}
        aria-disabled={busyMode !== null ? "true" : undefined}
        title={`Crop selection (${hotkeyLabel})`}
        className={`slate-btn min-h-[28px] flex items-center justify-center gap-1.5 px-3.5 py-1.5 text-[11px] font-medium border-0 cursor-pointer transition-colors ${
          activeMode === "crop"
            ? "bg-white/[0.14] text-white"
            : "bg-transparent text-zinc-300 hover:bg-white/10 hover:text-white"
        }`}
      >
        <CropIcon />
        <span>Crop</span>
      </button>

      <button
        type="button"
        onClick={() => void handleCapture("window")}
        aria-disabled={busyMode !== null ? "true" : undefined}
        title="Click any window to capture"
        className={`slate-btn min-h-[28px] flex items-center justify-center gap-1.5 px-3.5 py-1.5 text-[11px] font-medium border-0 cursor-pointer transition-colors ${
          activeMode === "window"
            ? "bg-white/[0.14] text-white"
            : "bg-transparent text-zinc-300 hover:bg-white/10 hover:text-white"
        }`}
      >
        <WindowIcon />
        <span>Window</span>
      </button>

      <button
        type="button"
        onClick={() => void handleCapture("full")}
        aria-disabled={busyMode !== null ? "true" : undefined}
        title="Capture full monitor"
        className={`slate-btn min-h-[28px] flex items-center justify-center gap-1.5 px-3.5 py-1.5 text-[11px] font-medium border-0 cursor-pointer transition-colors ${
          activeMode === "full"
            ? "bg-white/[0.14] text-white"
            : "bg-transparent text-zinc-300 hover:bg-white/10 hover:text-white"
        }`}
      >
        <FullIcon />
        <span>Full</span>
      </button>

      {collapsed && (
        <button
          type="button"
          onClick={() => void handleToggleCollapse(false)}
          aria-label="Expand Slate shelf"
          title="Expand shelf"
          className="slate-btn min-w-[26px] min-h-[28px] flex items-center justify-center px-2 py-1.5 bg-transparent text-zinc-400 hover:bg-white/10 hover:text-white border-0 cursor-pointer transition-colors"
        >
          {isBottom ? <ChevronUpIcon /> : <ChevronDownIcon />}
        </button>
      )}
    </div>
  );

  // 3. Compact Vertical Card (~336px): mutually exclusive Note Card OR Settings Card
  const cardNode =
    !collapsed && activeNoteItem ? (
      <NoteCard
        item={activeNoteItem}
        folders={folders}
        platform={info?.platform ?? "windows"}
        dockEdge={dockEdge}
        tempLabel={tempLabel}
        autoFocusNote={autoFocusNote}
        onSaved={(updated, msg) => {
          setActiveNoteItem(updated);
          if (msg) showStatus(msg);
          void refreshLibrary();
        }}
        onStatus={showStatus}
        onClose={() => setActiveNoteItem(null)}
      />
    ) : !collapsed && settingsOpen ? (
      <SettingsCard
        settings={settings}
        runtime={info}
        dockEdge={dockEdge}
        onUpdated={(res, msg) => {
          setSettings(res.settings);
          setInfo(res.runtime);
          if (msg) showStatus(msg);
        }}
        onPreviewOpacity={setPreviewOpacity}
        onStatus={showStatus}
        onClose={() => setSettingsOpen(false)}
      />
    ) : null;

  return (
    <div
      onClick={(e) => {
        if (e.target === e.currentTarget) {
          if (activeNoteItem) setActiveNoteItem(null);
          if (settingsOpen) setSettingsOpen(false);
        }
      }}
      className={`w-screen h-screen flex flex-col items-center ${
        isBottom ? "justify-end" : "justify-start"
      } bg-transparent`}
    >
      {isBottom ? (
        <>
          {cardNode}
          {tabNode}
          {canopyNode}
        </>
      ) : (
        <>
          {canopyNode}
          {tabNode}
          {cardNode}
        </>
      )}
    </div>
  );
}

export default ShelfApp;
