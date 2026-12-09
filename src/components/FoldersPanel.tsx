import { useCallback, useEffect, useId, useRef, useState } from "react";
import {
  createFolder,
  exportFolderPdf,
  exportFolderToDisk,
  queryLibraryCaptures,
  slateAssetUrl,
  type CaptureItem,
  type FolderSummary,
} from "../lib/tauri";

type DateRangeKey = "all" | "today" | "7d" | "30d";

interface FoldersPanelProps {
  folders: FolderSummary[];
  tags: string[];
  tempLabel?: string;
  refreshTick: number;
  selectedId: string | null;
  onSelectCapture: (item: CaptureItem) => void;
  onDoubleClickCapture: (item: CaptureItem) => void;
  onDragCapture: (item: CaptureItem) => void;
  onFolderCreated: (name: string) => void;
  onStatus: (message: string) => void;
}

function computeSinceMs(range: DateRangeKey): number | undefined {
  const now = Date.now();
  if (range === "today") {
    const start = new Date();
    start.setHours(0, 0, 0, 0);
    return start.getTime();
  }
  if (range === "7d") {
    return now - 7 * 24 * 60 * 60 * 1000;
  }
  if (range === "30d") {
    return now - 30 * 24 * 60 * 60 * 1000;
  }
  return undefined;
}

function FolderGlyph() {
  return (
    <svg
      width="16"
      height="16"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="1.7"
      strokeLinecap="round"
      strokeLinejoin="round"
      aria-hidden="true"
    >
      <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2z" />
    </svg>
  );
}

function PlusGlyph() {
  return (
    <svg
      width="15"
      height="15"
      viewBox="0 0 24 24"
      fill="none"
      stroke="currentColor"
      strokeWidth="2"
      strokeLinecap="round"
      aria-hidden="true"
    >
      <line x1="12" y1="5" x2="12" y2="19" />
      <line x1="5" y1="12" x2="19" y2="12" />
    </svg>
  );
}

export function FoldersPanel({
  folders,
  tags,
  tempLabel = "Temp (7d)",
  refreshTick,
  selectedId,
  onSelectCapture,
  onDoubleClickCapture,
  onDragCapture,
  onFolderCreated,
  onStatus,
}: FoldersPanelProps) {
  const searchId = useId();
  const folderFilterId = useId();
  const tagFilterId = useId();
  const dateFilterId = useId();

  const [search, setSearch] = useState("");
  const [folderFilter, setFolderFilter] = useState<string>("all");
  const [tagFilter, setTagFilter] = useState<string>("");
  const [dateFilter, setDateFilter] = useState<DateRangeKey>("all");
  const [results, setResults] = useState<CaptureItem[]>([]);
  const [loading, setLoading] = useState(false);

  const [creatingFolder, setCreatingFolder] = useState(false);
  const [newFolderName, setNewFolderName] = useState("");
  const [exportingFolder, setExportingFolder] = useState<"pdf" | "disk" | null>(null);
  const newFolderRef = useRef<HTMLInputElement | null>(null);

  const dragOriginRef = useRef<{
    item: CaptureItem;
    x: number;
    y: number;
    dragged: boolean;
  } | null>(null);

  const isFiltering =
    search.trim().length > 0 ||
    folderFilter !== "all" ||
    tagFilter !== "" ||
    dateFilter !== "all";

  useEffect(() => {
    if (creatingFolder) {
      requestAnimationFrame(() => newFolderRef.current?.focus());
    }
  }, [creatingFolder]);

  const runSearch = useCallback(async () => {
    if (!isFiltering) {
      setResults([]);
      return;
    }
    setLoading(true);
    try {
      const items = await queryLibraryCaptures({
        search: search.trim() || undefined,
        folder: folderFilter === "all" ? undefined : folderFilter,
        tag: tagFilter || undefined,
        sinceMs: computeSinceMs(dateFilter),
        limit: 48,
      });
      setResults(items);
    } catch {
      setResults([]);
    } finally {
      setLoading(false);
    }
  }, [isFiltering, search, folderFilter, tagFilter, dateFilter]);

  useEffect(() => {
    const timer = window.setTimeout(() => {
      void runSearch();
    }, 80);
    return () => window.clearTimeout(timer);
  }, [runSearch, refreshTick]);

  const handleCreateFolderSubmit = async () => {
    const trimmed = newFolderName.trim();
    if (!trimmed) {
      setCreatingFolder(false);
      return;
    }
    try {
      const created = await createFolder(trimmed);
      setNewFolderName("");
      setCreatingFolder(false);
      onFolderCreated(created);
      onStatus(`Created folder · ${created}`);
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Could not create folder");
    }
  };

  const handleClearFilters = () => {
    setSearch("");
    setFolderFilter("all");
    setTagFilter("");
    setDateFilter("all");
  };

  const handleExportFolderPdf = async () => {
    if (folderFilter === "all" || exportingFolder) return;
    setExportingFolder("pdf");
    try {
      const res = await exportFolderPdf(folderFilter);
      if (res) {
        onStatus(
          `Saved PDF (${res.pageEntries} ${res.pageEntries === 1 ? "shot" : "shots"})`,
        );
      }
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Folder PDF export failed");
    } finally {
      setExportingFolder(null);
    }
  };

  const handleExportFolderDisk = async () => {
    if (folderFilter === "all" || exportingFolder) return;
    setExportingFolder("disk");
    try {
      const res = await exportFolderToDisk(folderFilter);
      if (res) {
        onStatus(
          `Exported ${res.fileCount} ${res.fileCount === 1 ? "file" : "files"} + notes.md`,
        );
      }
    } catch (err) {
      onStatus(typeof err === "string" ? err : "Disk export failed");
    } finally {
      setExportingFolder(null);
    }
  };

  const handleThumbPointerDown = (
    e: React.PointerEvent<HTMLButtonElement>,
    item: CaptureItem,
  ) => {
    if (e.button !== 0) return;
    dragOriginRef.current = {
      item,
      x: e.clientX,
      y: e.clientY,
      dragged: false,
    };
  };

  const handleThumbPointerMove = (e: React.PointerEvent<HTMLButtonElement>) => {
    const origin = dragOriginRef.current;
    if (!origin || origin.dragged) return;
    if (Math.hypot(e.clientX - origin.x, e.clientY - origin.y) >= 6) {
      origin.dragged = true;
      onDragCapture(origin.item);
    }
  };

  const handleThumbPointerUp = () => {
    const origin = dragOriginRef.current;
    dragOriginRef.current = null;
    if (origin && !origin.dragged) {
      onSelectCapture(origin.item);
    }
  };

  return (
    <div className="space-y-2">
      {/* 1. Compact Single-Row Search & Filter Bar */}
      <search className="flex items-center gap-1.5">
        <label htmlFor={searchId} className="visually-hidden">
          Search screenshots
        </label>
        <input
          id={searchId}
          type="search"
          value={search}
          onChange={(e) => setSearch(e.target.value)}
          autoCorrect="off"
          autoCapitalize="none"
          spellCheck={false}
          placeholder="Search notes, text, tags…"
          className="slate-input flex-1 min-w-0 rounded-lg px-2.5 py-1 text-[11px] bg-white/[0.06] border border-white/10 text-zinc-100 placeholder-zinc-500 outline-none focus:border-white/25"
        />

        <label htmlFor={folderFilterId} className="visually-hidden">
          Filter by folder
        </label>
        <select
          id={folderFilterId}
          value={folderFilter}
          onChange={(e) => setFolderFilter(e.target.value)}
          className="slate-select px-2 py-1 text-[10px] max-w-[104px] truncate"
        >
          <option value="all">All folders</option>
          <option value="Temp">{tempLabel}</option>
          {folders.map((f) => (
            <option key={f.name} value={f.name}>
              {f.name}
            </option>
          ))}
        </select>

        <label htmlFor={tagFilterId} className="visually-hidden">
          Filter by tag
        </label>
        <select
          id={tagFilterId}
          value={tagFilter}
          onChange={(e) => setTagFilter(e.target.value)}
          className="slate-select px-2 py-1 text-[10px] max-w-[88px] truncate"
        >
          <option value="">All tags</option>
          {tags.map((t) => (
            <option key={t} value={t}>
              #{t}
            </option>
          ))}
        </select>

        <label htmlFor={dateFilterId} className="visually-hidden">
          Filter by date
        </label>
        <select
          id={dateFilterId}
          value={dateFilter}
          onChange={(e) => setDateFilter(e.target.value as DateRangeKey)}
          className="slate-select px-2 py-1 text-[10px]"
        >
          <option value="all">Any time</option>
          <option value="today">Today</option>
          <option value="7d">7 days</option>
          <option value="30d">30 days</option>
        </select>
      </search>

      {/* Inline New Folder Creator (only when clicking + New tile) */}
      {creatingFolder && (
        <div className="flex items-center gap-1.5">
          <input
            ref={newFolderRef}
            type="text"
            value={newFolderName}
            autoCorrect="off"
            spellCheck={false}
            aria-label="New folder name"
            onChange={(e) => setNewFolderName(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter") {
                if (e.nativeEvent.isComposing || e.keyCode === 229) return;
                e.preventDefault();
                void handleCreateFolderSubmit();
              } else if (e.key === "Escape") {
                e.preventDefault();
                setCreatingFolder(false);
              }
            }}
            placeholder="New folder name (e.g. QA Round 2)..."
            className="slate-input flex-1 rounded-lg px-2.5 py-1 text-[11px] bg-white/[0.06] border border-white/14 text-zinc-100 placeholder-zinc-500 outline-none focus:border-white/30"
          />
          <button
            type="button"
            onClick={() => void handleCreateFolderSubmit()}
            className="slate-btn px-2.5 py-1 rounded-lg text-[10px] font-medium bg-white text-black hover:bg-zinc-200 border-0 cursor-pointer"
          >
            Create
          </button>
          <button
            type="button"
            onClick={() => setCreatingFolder(false)}
            className="slate-btn px-2 py-1 rounded-lg text-[10px] text-zinc-400 hover:text-white bg-transparent border-0 cursor-pointer"
          >
            Cancel
          </button>
        </div>
      )}

      {/* 2. Either 4-Column Folder Grid OR Filtered Capture Results */}
      {!isFiltering ? (
        <div className="h-[196px] overflow-y-auto slate-scroll pr-0.5">
          <div className="grid grid-cols-4 gap-2.5 items-start">
            {folders.map((folder) => (
              <button
                key={folder.name}
                type="button"
                onClick={() => setFolderFilter(folder.name)}
                className="thumb-trigger group flex flex-col items-center gap-1 cursor-pointer bg-transparent border-0 p-0 text-left"
              >
                <div className="thumb-card w-full aspect-[4/3] rounded-lg overflow-hidden relative flex items-center justify-center text-zinc-500">
                  {folder.coverThumbPath ? (
                    <img
                      src={slateAssetUrl(
                        folder.coverThumbPath,
                        folder.coverUpdatedAtMs ?? undefined,
                      )}
                      alt=""
                      draggable={false}
                      className="w-full h-full object-cover block"
                    />
                  ) : (
                    <FolderGlyph />
                  )}
                  <span className="absolute bottom-1 right-1 px-1.5 py-0.5 rounded text-[9px] leading-none bg-black/82 text-zinc-200 tabular-nums">
                    {folder.count}
                  </span>
                </div>
                <span className="text-[10px] font-medium text-zinc-300 group-hover:text-white truncate max-w-full leading-tight">
                  {folder.name}
                </span>
              </button>
            ))}

            {/* Subtle "+ New" Folder Tile */}
            <button
              type="button"
              onClick={() => setCreatingFolder(true)}
              className="thumb-trigger group flex flex-col items-center gap-1 cursor-pointer bg-transparent border-0 p-0"
            >
              <div className="thumb-card-empty w-full aspect-[4/3] rounded-lg flex items-center justify-center text-zinc-500 group-hover:text-zinc-200 group-hover:border-white/25 transition-colors">
                <PlusGlyph />
              </div>
              <span className="text-[10px] text-zinc-500 group-hover:text-zinc-200 truncate max-w-full leading-tight">
                New folder
              </span>
            </button>
          </div>

          {folders.length === 0 && !creatingFolder && (
            <p className="mt-4 text-center text-[10px] text-zinc-500">
              No permanent folders yet — click any Temp card to file it, or create a folder above.
            </p>
          )}
        </div>
      ) : (
        <div className="space-y-1.5">
          <div className="flex items-center justify-between text-[10px] text-zinc-400">
            <div className="flex items-center gap-2 min-w-0">
              <button
                type="button"
                onClick={handleClearFilters}
                className="slate-btn bg-transparent border-0 p-0 text-zinc-300 hover:text-white cursor-pointer shrink-0"
              >
                ← Folders
              </button>
              <span className="opacity-30">·</span>
              <span className="truncate text-zinc-300">
                {folderFilter !== "all" ? folderFilter : "All captures"}
              </span>
            </div>
            <div className="flex items-center gap-2 shrink-0">
              {folderFilter !== "all" && results.length > 0 && (
                <>
                  <button
                    type="button"
                    disabled={exportingFolder !== null}
                    onClick={() => void handleExportFolderPdf()}
                    title={`Export ${folderFilter} as offline QA Report PDF`}
                    className="slate-btn px-1.5 py-0.5 rounded bg-white/[0.08] hover:bg-white/[0.16] text-zinc-200 hover:text-white disabled:opacity-45 border-0 cursor-pointer transition-colors"
                  >
                    {exportingFolder === "pdf" ? "PDF…" : "PDF"}
                  </button>
                  <button
                    type="button"
                    disabled={exportingFolder !== null}
                    onClick={() => void handleExportFolderDisk()}
                    title={`Export ${folderFilter} PNGs + notes.md to OS Disk`}
                    className="slate-btn px-1.5 py-0.5 rounded bg-white/[0.08] hover:bg-white/[0.16] text-zinc-200 hover:text-white disabled:opacity-45 border-0 cursor-pointer transition-colors"
                  >
                    {exportingFolder === "disk" ? "Disk…" : "Disk"}
                  </button>
                  <span className="opacity-30" aria-hidden="true">
                    ·
                  </span>
                </>
              )}
              <span className="tabular-nums text-zinc-500">
                {loading ? "Searching…" : `${results.length} found`}
              </span>
            </div>
          </div>

          <div className="h-[174px] overflow-y-auto slate-scroll pr-0.5">
            {results.length === 0 && !loading ? (
              <div className="h-full flex items-center justify-center text-[11px] text-zinc-500">
                No matching screenshots.
              </div>
            ) : (
              <div className="grid grid-cols-4 gap-2.5 items-start">
                {results.map((item) => {
                  const isSel = selectedId === item.id;
                  const caption =
                    item.note.trim() ||
                    (item.folder === "Temp" ? "Temp" : item.folder);
                  return (
                    <button
                      key={item.id}
                      type="button"
                      onPointerDown={(e) => handleThumbPointerDown(e, item)}
                      onPointerMove={handleThumbPointerMove}
                      onPointerUp={handleThumbPointerUp}
                      onPointerCancel={() => {
                        dragOriginRef.current = null;
                      }}
                      onClick={(e) => {
                        if (e.detail === 0) onSelectCapture(item);
                      }}
                      onDoubleClick={() => onDoubleClickCapture(item)}
                      title={`${item.width} × ${item.height} · Click for note · Drag out to share · Double-click to copy`}
                      className="thumb-trigger group flex flex-col items-center gap-1 cursor-pointer bg-transparent border-0 p-0 text-left"
                    >
                      <div
                        className={`thumb-card w-full aspect-[4/3] rounded-lg overflow-hidden relative ${
                          isSel ? "border-white/85" : ""
                        }`}
                      >
                        <img
                          src={slateAssetUrl(item.thumbPath, item.updatedAtMs)}
                          alt={caption}
                          draggable={false}
                          className="w-full h-full object-cover block"
                        />
                        {item.tag && (
                          <span className="absolute bottom-1 right-1 px-1 py-0.5 rounded text-[8px] leading-none bg-black/82 text-zinc-200 max-w-[85%] truncate">
                            #{item.tag}
                          </span>
                        )}
                      </div>
                      <span
                        className={`text-[10px] font-medium truncate max-w-full leading-tight ${
                          isSel
                            ? "text-white"
                            : "text-zinc-400 group-hover:text-white"
                        }`}
                      >
                        {caption}
                      </span>
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        </div>
      )}
    </div>
  );
}

export default FoldersPanel;
