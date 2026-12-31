import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  EMPTY_DUPLICATE_GROUPS,
  formatAppError,
  formatBytes,
  listDuplicateGroups,
  moveDuplicateToRecycleBin,
  revealInExplorer,
  saveExportFile,
  toggleFavorite,
} from "../api/tauri";
import { buildDuplicatesPdfBytes } from "../utils/pdfReport";
import {
  buildDuplicatesHtmlBytes,
  buildDuplicatesTxtBytes,
  buildDuplicatesXlsxBytes,
} from "../utils/duplicateExports";
import type {
  DuplicateGroup,
  DuplicateGroupItem,
  DuplicateGroupsResponse,
  NavSection,
} from "../types";
import {
  CheckCircleIcon,
  ChevronDownIcon,
  CopyIcon,
  CopyLayersIcon,
  DownloadIcon,
  FoldersIcon,
  HardDriveIcon,
  PhotoLibraryIcon,
  RefreshIcon,
  ScanCenterIcon,
  ShieldCheckIcon,
  StarIcon,
  TrashIcon,
} from "../components/Icons";
import {
  Button,
  Dialog,
  EmptyState,
  NoticeBanner,
  PhotoThumb,
  StatusBadge,
  Surface,
} from "../components/ui";
import "./duplicates.css";

export interface DuplicatesPageProps {
  isScanning?: boolean;
  refreshKey?: number;
  onOpenPhoto: (photoId: number) => void;
  onOpenScanPopup: () => void;
  onLibraryChanged?: () => void;
  onFavoriteChanged?: (label: string, favorited: boolean) => void;
  onNavigate: (section: NavSection) => void;
}

type DuplicateSort = "reclaimable-desc" | "copies-desc" | "size-desc";
type ReviewFilter = "all" | "unreviewed" | "reviewed";

const PAGE_SIZE = 25;

function formatDate(ts: number | null): string {
  if (!ts) return "Unknown date";
  return new Date(ts * 1000).toLocaleString([], {
    month: "short",
    day: "numeric",
    year: "numeric",
    hour: "numeric",
    minute: "2-digit",
  });
}

function DuplicatesPageInner({
  isScanning = false,
  refreshKey = 0,
  onOpenPhoto,
  onOpenScanPopup,
  onLibraryChanged,
  onFavoriteChanged,
  onNavigate,
}: DuplicatesPageProps) {
  const [data, setData] = useState<DuplicateGroupsResponse>(
    EMPTY_DUPLICATE_GROUPS,
  );
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [sort, setSort] = useState<DuplicateSort>("reclaimable-desc");
  const [reviewFilter, setReviewFilter] = useState<ReviewFilter>("all");
  const [selectedRootId, setSelectedRootId] = useState<number | null>(null);
  const [selectedHash, setSelectedHash] = useState<string | null>(null);
  const [togglingId, setTogglingId] = useState<number | null>(null);
  const [pendingRecycleItem, setPendingRecycleItem] =
    useState<DuplicateGroupItem | null>(null);
  const [deleteMode, setDeleteMode] = useState<"app" | "disk">("disk");
  const [isRecycling, setIsRecycling] = useState(false);
  const [exportMenuOpen, setExportMenuOpen] = useState(false);
  const exportMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!exportMenuOpen) return;
    const onPointerDown = (event: MouseEvent) => {
      if (
        exportMenuRef.current &&
        !exportMenuRef.current.contains(event.target as Node)
      ) {
        setExportMenuOpen(false);
      }
    };
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        setExportMenuOpen(false);
      }
    };
    window.addEventListener("mousedown", onPointerDown);
    window.addEventListener("keydown", onKeyDown);
    return () => {
      window.removeEventListener("mousedown", onPointerDown);
      window.removeEventListener("keydown", onKeyDown);
    };
  }, [exportMenuOpen]);

  const fetchGroups = useCallback(
    async (offset: number, append: boolean) => {
      if (append) {
        setLoadingMore(true);
      } else {
        setLoading(true);
      }
      setError(null);
      try {
        const res = await listDuplicateGroups({
          offset,
          limit: PAGE_SIZE,
          rootId: selectedRootId,
          sort,
        });
        setData((prev) => {
          if (!append) return res;
          const seen = new Set(prev.groups.map((g) => g.contentHash));
          const fresh = res.groups.filter((g) => !seen.has(g.contentHash));
          return {
            ...prev,
            groups: [...prev.groups, ...fresh],
            hasMore: res.hasMore,
            rootBreakdown:
              res.rootBreakdown.length > 0 ? res.rootBreakdown : prev.rootBreakdown,
            totalGroups: res.totalGroups > 0 ? res.totalGroups : prev.totalGroups,
            totalFiles: res.totalFiles > 0 ? res.totalFiles : prev.totalFiles,
            totalBytes: res.totalBytes > 0 ? res.totalBytes : prev.totalBytes,
            reclaimableBytes:
              res.reclaimableBytes > 0 ? res.reclaimableBytes : prev.reclaimableBytes,
          };
        });
        if (!append) {
          setSelectedHash((cur) => {
            if (cur && res.groups.some((g) => g.contentHash === cur)) {
              return cur;
            }
            return res.groups[0]?.contentHash ?? null;
          });
        }
      } catch (err) {
        setError(formatAppError(err));
      } finally {
        setLoading(false);
        setLoadingMore(false);
      }
    },
    [selectedRootId, sort],
  );

  useEffect(() => {
    void fetchGroups(0, false);
  }, [fetchGroups, refreshKey]);

  const reviewedCount = useMemo(
    () =>
      data.groups.filter((g) => g.items.some((item) => item.favorite)).length,
    [data.groups],
  );

  const visibleGroups = useMemo(() => {
    if (reviewFilter === "reviewed") {
      return data.groups.filter((g) => g.items.some((i) => i.favorite));
    }
    if (reviewFilter === "unreviewed") {
      return data.groups.filter((g) => !g.items.some((i) => i.favorite));
    }
    return data.groups;
  }, [data.groups, reviewFilter]);

  const activeIndex = useMemo(() => {
    if (visibleGroups.length === 0) return -1;
    if (!selectedHash) return 0;
    const idx = visibleGroups.findIndex((g) => g.contentHash === selectedHash);
    return idx >= 0 ? idx : 0;
  }, [visibleGroups, selectedHash]);

  const activeGroup: DuplicateGroup | null =
    activeIndex >= 0 ? visibleGroups[activeIndex] : null;

  const leadItem = activeGroup?.items[0] ?? null;

  const handleSelectRelative = useCallback(
    (delta: number) => {
      if (visibleGroups.length === 0) return;
      const nextIdx = Math.max(
        0,
        Math.min(visibleGroups.length - 1, activeIndex + delta),
      );
      setSelectedHash(visibleGroups[nextIdx].contentHash);
    },
    [activeIndex, visibleGroups],
  );

  const handleToggleFavorite = async (photoId: number) => {
    const targetItem = data.groups
      .flatMap((g) => g.items)
      .find((item) => item.id === photoId);
    setTogglingId(photoId);
    setError(null);
    try {
      const nextFav = await toggleFavorite(photoId);
      setData((prev) => ({
        ...prev,
        groups: prev.groups.map((group) => ({
          ...group,
          items: group.items.map((item) =>
            item.id === photoId ? { ...item, favorite: nextFav } : item,
          ),
        })),
      }));
      onFavoriteChanged?.(targetItem?.fileName ?? "Photo", nextFav);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setTogglingId(null);
    }
  };

  const handleReveal = async (path: string) => {
    setError(null);
    try {
      await revealInExplorer(path);
    } catch (err) {
      setError(formatAppError(err));
    }
  };

  const handleConfirmRecycle = async () => {
    if (!pendingRecycleItem) return;
    setIsRecycling(true);
    setError(null);
    const deleteFromDisk = deleteMode === "disk";
    try {
      const target = pendingRecycleItem;
      const res = await moveDuplicateToRecycleBin(target.id, deleteFromDisk);
      setPendingRecycleItem(null);
      setNotice(
        deleteFromDisk
          ? `Moved "${target.fileName}" (${formatBytes(res.freedBytes)}) to the Windows Recycle Bin. ${res.remainingInGroup} ${res.remainingInGroup === 1 ? "copy remains" : "copies remain"} safe.`
          : `Removed "${target.fileName}" from the app catalog (file kept on disk).`,
      );
      await fetchGroups(0, false);
      onLibraryChanged?.();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setIsRecycling(false);
    }
  };

  const handleCopyGroupPaths = async (group: DuplicateGroup) => {
    const text = group.items.map((item) => item.path).join("\n");
    try {
      await navigator.clipboard.writeText(text);
      setNotice(
        `Copied ${group.items.length} file paths to the clipboard.`,
      );
    } catch {
      setError("Could not access the system clipboard.");
    }
  };

  const handleExportReport = async (format: "pdf" | "xlsx" | "html" | "txt") => {
    const targetGroups = data.groups;
    if (targetGroups.length === 0) return;
    setExportMenuOpen(false);

    const stamp = new Date().toISOString().slice(0, 10);
    setError(null);

    try {
      const config =
        format === "pdf"
          ? {
              defaultName: `photo-discovery-duplicates-${stamp}.pdf`,
              filterName: "PDF Document",
              extension: "pdf",
              bytes: buildDuplicatesPdfBytes(data),
              mimeType: "application/pdf",
              label: "PDF",
            }
          : format === "xlsx"
            ? {
                defaultName: `photo-discovery-duplicates-${stamp}.xlsx`,
                filterName: "Excel Workbook",
                extension: "xlsx",
                bytes: buildDuplicatesXlsxBytes(data),
                mimeType:
                  "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                label: "Excel (.xlsx)",
              }
            : format === "html"
              ? {
                  defaultName: `photo-discovery-duplicates-${stamp}.html`,
                  filterName: "HTML Report",
                  extension: "html",
                  bytes: buildDuplicatesHtmlBytes(data),
                  mimeType: "text/html;charset=utf-8",
                  label: "HTML",
                }
              : {
                  defaultName: `photo-discovery-duplicates-${stamp}.txt`,
                  filterName: "Plain Text File",
                  extension: "txt",
                  bytes: buildDuplicatesTxtBytes(data),
                  mimeType: "text/plain;charset=utf-8",
                  label: "Plain Text (.txt)",
                };

      const saved = await saveExportFile({
        defaultName: config.defaultName,
        filterName: config.filterName,
        extension: config.extension,
        bytes: config.bytes,
        mimeType: config.mimeType,
      });
      if (saved) {
        setNotice(
          `Exported ${targetGroups.length} duplicate groups to ${config.label} (${saved}).`,
        );
      }
    } catch (err) {
      setError(formatAppError(err));
    }
  };

  return (
    <div className="dup-page">
      {/* Compact Header + Inline Actions */}
      <header className="dup-header">
        <div className="dup-header-copy">
          <div className="dup-title-row">
            <h1>Duplicates Review</h1>
            <StatusBadge tone="accent">
              <ShieldCheckIcon size={12} /> Recycle Bin Safe
            </StatusBadge>
          </div>
          <p>
            Star the copy you want to keep, reveal files in Explorer, or move
            extra copies to the Windows Recycle Bin (always recoverable; last
            copy is protected).
          </p>
        </div>

        <div className="dup-header-actions">
          <Button
            variant="secondary"
            size="sm"
            leadingIcon={<RefreshIcon size={14} />}
            onClick={() => void fetchGroups(0, false)}
            disabled={loading}
          >
            Refresh
          </Button>
          <div className="dup-export-wrap" ref={exportMenuRef}>
            <Button
              variant="secondary"
              size="sm"
              leadingIcon={<DownloadIcon size={14} />}
              trailingIcon={<ChevronDownIcon size={13} />}
              aria-haspopup="menu"
              aria-expanded={exportMenuOpen}
              onClick={() => setExportMenuOpen((open) => !open)}
              disabled={data.groups.length === 0}
            >
              Export
            </Button>

            {exportMenuOpen && (
              <div
                className="dup-export-menu"
                role="menu"
                aria-label="Export duplicate report"
              >
                <button
                  type="button"
                  role="menuitem"
                  className="dup-export-option"
                  onClick={() => void handleExportReport("pdf")}
                >
                  <strong>PDF Report (.pdf)</strong>
                  <span>Multi-page printable document</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="dup-export-option"
                  onClick={() => void handleExportReport("xlsx")}
                >
                  <strong>Excel Workbook (.xlsx)</strong>
                  <span>Spreadsheet with columns &amp; sizes</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="dup-export-option"
                  onClick={() => void handleExportReport("html")}
                >
                  <strong>HTML Report (.html)</strong>
                  <span>Styled webpage for browser viewing</span>
                </button>
                <button
                  type="button"
                  role="menuitem"
                  className="dup-export-option"
                  onClick={() => void handleExportReport("txt")}
                >
                  <strong>Plain Text (.txt)</strong>
                  <span>Simple list of clusters &amp; paths</span>
                </button>
              </div>
            )}
          </div>
        </div>
      </header>

      {error && (
        <NoticeBanner
          tone="danger"
          title="Could not load duplicates"
          message={error}
          onDismiss={() => setError(null)}
        />
      )}

      {notice && (
        <NoticeBanner
          tone="info"
          title="Done"
          message={notice}
          onDismiss={() => setNotice(null)}
        />
      )}

      {/* Compact Single-Strip Summary + Location Filter Bar */}
      <Surface padding="sm" className="dup-summary-strip" aria-label="Duplicate summary">
        <div className="dup-summary-metrics">
          <div className="dup-metric">
            <span className="dup-metric-label">Clusters</span>
            <strong className="dup-metric-value">
              {data.totalGroups.toLocaleString()}
            </strong>
          </div>
          <span className="dup-metric-sep" aria-hidden="true" />
          <div className="dup-metric">
            <span className="dup-metric-label">Duplicate Files</span>
            <strong className="dup-metric-value">
              {data.totalFiles.toLocaleString()}
            </strong>
          </div>
          <span className="dup-metric-sep" aria-hidden="true" />
          <div className="dup-metric dup-metric--warn">
            <span className="dup-metric-label">Reclaimable</span>
            <strong className="dup-metric-value">
              {formatBytes(data.reclaimableBytes)}
            </strong>
          </div>
          <span className="dup-metric-sep" aria-hidden="true" />
          <div className="dup-metric">
            <span className="dup-metric-label">Reviewed</span>
            <strong className="dup-metric-value">
              {reviewedCount} / {data.groups.length}
            </strong>
          </div>
        </div>

        {data.rootBreakdown.length > 0 && (
          <div className="dup-location-pills" role="group" aria-label="Filter by location">
            <button
              type="button"
              className={`dup-loc-pill${selectedRootId === null ? " is-active" : ""}`}
              onClick={() => setSelectedRootId(null)}
            >
              All Locations
            </button>
            {data.rootBreakdown.map((root) => {
              const isActive = selectedRootId === root.rootId;
              return (
                <button
                  key={root.rootId}
                  type="button"
                  className={`dup-loc-pill${isActive ? " is-active" : ""}`}
                  title={`${root.rootPath} · ${root.copyCount} copies · ${formatBytes(root.totalBytes)}`}
                  onClick={() =>
                    setSelectedRootId((cur) =>
                      cur === root.rootId ? null : root.rootId,
                    )
                  }
                >
                  <HardDriveIcon size={13} />
                  <span>{root.rootLabel}</span>
                  <span className="dup-loc-pill-meta">
                    {root.groupCount} · {formatBytes(root.totalBytes)}
                  </span>
                </button>
              );
            })}
          </div>
        )}
      </Surface>

      {/* Main Split Workspace */}
      {loading && data.groups.length === 0 ? (
        <Surface padding="lg" className="dup-loading">
          <CopyLayersIcon size={24} />
          <p>Analyzing duplicate clusters...</p>
        </Surface>
      ) : data.groups.length === 0 ? (
        <Surface padding="xl">
          <EmptyState
            icon={<CheckCircleIcon size={28} />}
            title="No exact duplicates found"
            description={
              selectedRootId !== null
                ? "No duplicate clusters were found in this location. Switch to All Locations to check your entire catalog."
                : "Your indexed photo library currently has no identical content-hash duplicates. Run a Deep Scan if you want to verify hashes across all folders."
            }
            actions={
              <>
                {selectedRootId !== null ? (
                  <Button
                    variant="primary"
                    onClick={() => setSelectedRootId(null)}
                  >
                    Show All Locations
                  </Button>
                ) : (
                  <Button
                    variant="primary"
                    leadingIcon={<ScanCenterIcon size={15} />}
                    onClick={onOpenScanPopup}
                    disabled={isScanning}
                  >
                    {isScanning ? "Scan Running..." : "Run Deep Scan"}
                  </Button>
                )}
                <Button
                  variant="secondary"
                  leadingIcon={<PhotoLibraryIcon size={15} />}
                  onClick={() => onNavigate("library")}
                >
                  Open Photo Library
                </Button>
              </>
            }
          />
        </Surface>
      ) : (
        <div className="dup-workspace">
          {/* Left Column: Compact Cluster Queue */}
          <Surface padding="none" className="dup-list-panel" aria-label="Duplicate clusters">
            <div className="dup-list-toolbar">
              <div className="dup-filter-pills" role="tablist" aria-label="Review status filter">
                {(
                  [
                    { id: "all", label: `All (${data.groups.length})` },
                    {
                      id: "unreviewed",
                      label: `To Review (${data.groups.length - reviewedCount})`,
                    },
                    { id: "reviewed", label: `Kept (${reviewedCount})` },
                  ] as const
                ).map((tab) => (
                  <button
                    key={tab.id}
                    type="button"
                    role="tab"
                    aria-selected={reviewFilter === tab.id}
                    className={`dup-mini-tab${reviewFilter === tab.id ? " is-active" : ""}`}
                    onClick={() => setReviewFilter(tab.id)}
                  >
                    {tab.label}
                  </button>
                ))}
              </div>

              <select
                className="dup-sort-select"
                value={sort}
                onChange={(e) => setSort(e.target.value as DuplicateSort)}
                aria-label="Sort duplicate clusters"
              >
                <option value="reclaimable-desc">Most space</option>
                <option value="copies-desc">Most copies</option>
                <option value="size-desc">Largest file</option>
              </select>
            </div>

            {visibleGroups.length === 0 ? (
              <div className="dup-list-empty">
                <p>No clusters match this filter.</p>
                <Button
                  size="sm"
                  variant="subtle"
                  onClick={() => setReviewFilter("all")}
                >
                  Show All
                </Button>
              </div>
            ) : (
              <div className="dup-group-list" role="listbox" aria-label="Duplicate groups">
                {visibleGroups.map((group, idx) => {
                  const lead = group.items[0];
                  const isSelected =
                    activeGroup?.contentHash === group.contentHash;
                  const starredCount = group.items.filter(
                    (i) => i.favorite,
                  ).length;
                  return (
                    <button
                      key={group.contentHash}
                      type="button"
                      role="option"
                      aria-selected={isSelected}
                      className={`dup-group-item${isSelected ? " is-selected" : ""}`}
                      onClick={() => setSelectedHash(group.contentHash)}
                    >
                      <div className="dup-group-thumb">
                        {lead ? (
                          <PhotoThumb
                            photoId={lead.id}
                            fileName={lead.fileName}
                            extension={lead.extension}
                            className="dup-group-thumb-img"
                          />
                        ) : (
                          <PhotoLibraryIcon size={18} />
                        )}
                      </div>
                      <div className="dup-group-copy">
                        <div className="dup-group-title">
                          <strong title={lead?.fileName}>
                            {lead?.fileName ?? `Cluster #${idx + 1}`}
                          </strong>
                          <span className="dup-count-pill">
                            {group.copyCount}×
                          </span>
                        </div>
                        <div className="dup-group-meta">
                          <span className="dup-reclaim-text">
                            Save {formatBytes(group.reclaimableBytes)}
                          </span>
                          <span>·</span>
                          <span>
                            {starredCount > 0 ? (
                              <span className="dup-starred-tag">
                                ★ {starredCount} kept
                              </span>
                            ) : (
                              "Unreviewed"
                            )}
                          </span>
                        </div>
                      </div>
                    </button>
                  );
                })}
              </div>
            )}

            {data.hasMore && (
              <div className="dup-list-footer">
                <Button
                  variant="secondary"
                  size="sm"
                  disabled={loadingMore}
                  onClick={() => void fetchGroups(data.groups.length, true)}
                >
                  {loadingMore ? "Loading..." : "Load More Clusters"}
                </Button>
              </div>
            )}
          </Surface>

          {/* Right Column: Shared Preview Hero + Clean Copy Rows */}
          <Surface padding="md" className="dup-compare-panel" aria-label="Duplicate cluster review">
            {activeGroup && leadItem ? (
              <>
                {/* Shared Photo Hero — shown once instead of repeated per copy */}
                <div className="dup-hero">
                  <button
                    type="button"
                    className="dup-hero-thumb"
                    onClick={() => onOpenPhoto(leadItem.id)}
                    title="Open in Photo Library"
                  >
                    <PhotoThumb
                      photoId={leadItem.id}
                      fileName={leadItem.fileName}
                      extension={leadItem.extension}
                      className="dup-hero-img"
                    />
                  </button>

                  <div className="dup-hero-info">
                    <div className="dup-hero-top">
                      <div>
                        <div className="dup-compare-title-row">
                          <h2>
                            {activeGroup.copyCount} Identical Copies
                          </h2>
                          <StatusBadge tone="warning">
                            Save {formatBytes(activeGroup.reclaimableBytes)}
                          </StatusBadge>
                        </div>
                        <div className="dup-shared-specs">
                          <span>{formatBytes(activeGroup.fileSizeBytes)} each</span>
                          {leadItem.width && leadItem.height && (
                            <>
                              <span>·</span>
                              <span>
                                {leadItem.width.toLocaleString()} ×{" "}
                                {leadItem.height.toLocaleString()}
                              </span>
                            </>
                          )}
                          <span>·</span>
                          <span>{leadItem.extension}</span>
                          {leadItem.camera && (
                            <>
                              <span>·</span>
                              <span>{leadItem.camera}</span>
                            </>
                          )}
                          {leadItem.editingSoftware && (
                            <>
                              <span>·</span>
                              <span>{leadItem.editingSoftware}</span>
                            </>
                          )}
                        </div>
                      </div>

                      <div className="dup-nav-controls">
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={activeIndex <= 0}
                          onClick={() => handleSelectRelative(-1)}
                        >
                          ← Prev
                        </Button>
                        <span className="dup-nav-pos">
                          {activeIndex + 1} / {visibleGroups.length}
                        </span>
                        <Button
                          size="sm"
                          variant="secondary"
                          disabled={activeIndex >= visibleGroups.length - 1}
                          onClick={() => handleSelectRelative(1)}
                        >
                          Next →
                        </Button>
                      </div>
                    </div>

                    <div className="dup-hero-actions">
                      <Button
                        size="sm"
                        variant="secondary"
                        leadingIcon={<CopyIcon size={13} />}
                        onClick={() => void handleCopyGroupPaths(activeGroup)}
                      >
                        Copy All Paths
                      </Button>
                      <Button
                        size="sm"
                        variant="subtle"
                        leadingIcon={<PhotoLibraryIcon size={13} />}
                        onClick={() => onOpenPhoto(leadItem.id)}
                      >
                        Inspect Metadata
                      </Button>
                      <span
                        className="dup-hash-pill"
                        title={`BLAKE3: ${activeGroup.contentHash}`}
                      >
                        Hash: <code>{activeGroup.contentHash.slice(0, 14)}…</code>
                      </span>
                    </div>
                  </div>
                </div>

                {/* Scannable Copy Comparison List — focuses on path, folder, date, and 1-click actions */}
                <div className="dup-copies-section">
                  <div className="dup-copies-head">
                    <h3>Compare Locations &amp; Pick Copy to Keep</h3>
                    <span>
                      Star the copy you want to keep, then open extra copies in
                      Explorer if you wish to clean them up.
                    </span>
                  </div>

                  <div className="dup-copy-rows">
                    {activeGroup.items.map((item, idx) => (
                      <article
                        key={item.id}
                        className={`dup-copy-row${item.favorite ? " is-kept" : ""}`}
                      >
                        <div className="dup-copy-row-main">
                          <div className="dup-copy-row-title">
                            <span className="dup-copy-num">#{idx + 1}</span>
                            <strong title={item.fileName}>{item.fileName}</strong>
                            <span className="dup-root-tag" title={item.rootPath}>
                              <HardDriveIcon size={12} /> {item.rootLabel}
                            </span>
                            {item.favorite && (
                              <StatusBadge tone="success">
                                ★ Kept
                              </StatusBadge>
                            )}
                          </div>

                          <p className="dup-copy-path" title={item.path}>
                            {item.path}
                          </p>

                          <div className="dup-copy-submeta">
                            <span>Folder: <strong>{item.folderName}</strong></span>
                            <span>·</span>
                            <span>Modified: {formatDate(item.modifiedAt)}</span>
                            {item.takenAt && (
                              <>
                                <span>·</span>
                                <span>Taken: {formatDate(item.takenAt)}</span>
                              </>
                            )}
                          </div>
                        </div>

                        <div className="dup-copy-row-actions">
                          <Button
                            size="sm"
                            variant={item.favorite ? "primary" : "secondary"}
                            leadingIcon={
                              <StarIcon size={14} filled={item.favorite} />
                            }
                            disabled={togglingId === item.id || isRecycling}
                            onClick={() => void handleToggleFavorite(item.id)}
                          >
                            {item.favorite ? "Kept (Starred)" : "Keep Best Copy"}
                          </Button>
                          <Button
                            size="sm"
                            variant="secondary"
                            leadingIcon={<FoldersIcon size={14} />}
                            onClick={() => void handleReveal(item.path)}
                          >
                            Show in Explorer
                          </Button>
                          <Button
                            size="sm"
                            variant="danger"
                            leadingIcon={<TrashIcon size={14} />}
                            disabled={activeGroup.items.length <= 1 || isRecycling}
                            title={
                              activeGroup.items.length <= 1
                                ? "Cannot delete the last remaining copy"
                                : "Delete this duplicate copy from app or disk"
                            }
                            onClick={() => setPendingRecycleItem(item)}
                          >
                            Delete
                          </Button>
                        </div>
                      </article>
                    ))}
                  </div>
                </div>
              </>
            ) : (
              <div className="dup-list-empty">
                <p>Select a duplicate cluster from the left to compare copies.</p>
              </div>
            )}
          </Surface>
        </div>
      )}

      <Dialog
        open={pendingRecycleItem !== null}
        title="Delete Duplicate Copy"
        description="Choose whether to remove this copy only from Photo Discovery or also move it to the Windows Recycle Bin. At least one identical copy remains safe."
        onClose={() => {
          if (!isRecycling) setPendingRecycleItem(null);
        }}
        footer={
          <>
            <Button
              variant="secondary"
              disabled={isRecycling}
              onClick={() => setPendingRecycleItem(null)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              leadingIcon={<TrashIcon size={14} />}
              disabled={isRecycling}
              onClick={() => void handleConfirmRecycle()}
            >
              {isRecycling
                ? "Deleting..."
                : deleteMode === "disk"
                  ? "Delete from App & Disk"
                  : "Remove from App Only"}
            </Button>
          </>
        }
      >
        {pendingRecycleItem && (
          <div className="dup-recycle-dialog-body">
            <div className="dup-recycle-file">
              <strong>{pendingRecycleItem.fileName}</strong>
              <span>{formatBytes(pendingRecycleItem.sizeBytes)}</span>
            </div>
            <p className="dup-recycle-path">{pendingRecycleItem.path}</p>

            <div className="delete-mode-options" role="radiogroup" aria-label="Delete mode">
              <label
                className={`delete-mode-card${deleteMode === "app" ? " is-selected" : ""}`}
              >
                <input
                  type="radio"
                  name="dup-delete-mode"
                  value="app"
                  checked={deleteMode === "app"}
                  onChange={() => setDeleteMode("app")}
                />
                <div className="delete-mode-copy">
                  <strong>Remove from App Only</strong>
                  <span>
                    Removes from Photo Discovery&apos;s library. The file stays
                    untouched on disk.
                  </span>
                </div>
              </label>

              <label
                className={`delete-mode-card${deleteMode === "disk" ? " is-selected" : ""}`}
              >
                <input
                  type="radio"
                  name="dup-delete-mode"
                  value="disk"
                  checked={deleteMode === "disk"}
                  onChange={() => setDeleteMode("disk")}
                />
                <div className="delete-mode-copy">
                  <strong>Delete from App &amp; Disk (Recycle Bin)</strong>
                  <span>
                    Moves the file to the Windows Recycle Bin (recoverable) and
                    removes it from the app.
                  </span>
                </div>
              </label>
            </div>
          </div>
        )}
      </Dialog>
    </div>
  );
}

export const DuplicatesPage = memo(DuplicatesPageInner);
