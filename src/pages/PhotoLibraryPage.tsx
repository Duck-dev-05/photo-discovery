import { memo, useCallback, useEffect, useMemo, useRef, useState } from "react";
import {
  EMPTY_FILTER_COUNTS,
  bulkSetFavorite,
  copyPhotosToFolder,
  deleteAllMatchingPhotos,
  formatAppError,
  formatBytes,
  getLibraryFilterCounts,
  getPhotoMetadata,
  listPhotos,
  movePhotosToFolder,
  photoFullUrl,
  pickFolder,
  recyclePhotos,
  reextractPhotoMetadata,
  renamePhoto,
  revealInExplorer,
  toggleFavorite,
} from "../api/tauri";
import type {
  FormatBreakdownItem,
  LibraryFilterCounts,
  LibraryMetadataFilter,
  NavSection,
  PhotoItem,
  RichPhotoMetadata,
} from "../types";
import {
  CheckCircleIcon,
  CloseIcon,
  CopyIcon,
  DownloadIcon,
  EditIcon,
  FoldersIcon,
  HardDriveIcon,
  InfoIcon,
  PhotoLibraryIcon,
  ScanCenterIcon,
  SearchIcon,
  SparklesIcon,
  StarIcon,
  TrashIcon,
} from "../components/Icons";
import { ExportReportModal } from "../components/ExportReportModal";
import {
  Button,
  Dialog,
  EmptyState,
  NoticeBanner,
  PhotoThumb,
  Surface,
} from "../components/ui";
import "./photo-library.css";

export interface PhotoLibraryPageProps {
  isScanning?: boolean;
  refreshKey?: number;
  formatBreakdown?: FormatBreakdownItem[];
  searchQuery?: string;
  onSearchQueryChange?: (query: string) => void;
  initialPhotoId?: number | null;
  initialOpenLightbox?: boolean;
  initialFilter?: string | null;
  initialMetadataFilter?: LibraryMetadataFilter | null;
  onConsumeInitialPhoto?: () => void;
  onConsumeInitialFilter?: () => void;
  onConsumeInitialMetadataFilter?: () => void;
  onFavoriteChanged?: (label: string, favorited: boolean) => void;
  onLibraryChanged?: () => void;
  onOpenScanPopup: () => void;
  onNavigate: (section: NavSection) => void;
}

type FormatFilter =
  | "all"
  | "RAW"
  | "JPEG"
  | "HEIC"
  | "PNG"
  | "WEBP"
  | "OTHER"
  | "favorites"
  | "duplicates";
type SortOption = "date-desc" | "date-asc" | "name-asc" | "size-desc";

const PAGE_SIZE = 60;
const MAX_LOADED_PHOTOS_WINDOW = 20_000;

function formatPhotoDate(photo: PhotoItem): string {
  const ts = photo.takenAt ?? photo.modifiedAt;
  if (!ts) return "Unknown date";
  return new Date(ts * 1000).toLocaleString();
}

function monthHeading(photo: PhotoItem): string {
  const ts = photo.takenAt ?? photo.modifiedAt;
  if (!ts) return "Undated";
  return new Date(ts * 1000).toLocaleDateString(undefined, {
    month: "long",
    year: "numeric",
  });
}

function formatAperture(raw?: string): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return /^f\//i.test(trimmed) ? trimmed : `f/${trimmed}`;
}

function formatFocal(raw?: string): string | null {
  if (!raw) return null;
  const trimmed = raw.trim();
  if (!trimmed) return null;
  return /mm$/i.test(trimmed) ? trimmed : `${trimmed} mm`;
}

function MetaKvRow({ label, value }: { label: string; value: string }) {
  return (
    <div className="lib-meta-kv-row">
      <span className="lib-meta-kv-key">{label}</span>
      <span className="lib-meta-kv-val">{value}</span>
    </div>
  );
}

function formatProvenanceFieldLabel(field: string): string {
  const known: Record<string, string> = {
    manufacturer: "Manufacturer",
    cameraModel: "Camera Model",
    lensModel: "Lens",
    editingSoftware: "Editing Software",
    dateTimeOriginal: "Capture Time",
    captureTime: "Capture Time",
    gps: "Location (GPS)",
    hdr: "Dynamic Range",
  };
  if (known[field]) return known[field];
  return field
    .replace(/([a-z])([A-Z])/g, "$1 $2")
    .replace(/[_-]+/g, " ")
    .replace(/^./, (c) => c.toUpperCase());
}

function formatProvenanceState(state: string): {
  label: string;
  tone: "direct" | "normalized" | "resolved";
} {
  const s = state.toLowerCase();
  if (s === "direct") return { label: "Direct", tone: "direct" };
  if (s === "normalized") return { label: "Normalized", tone: "normalized" };
  return {
    label: state.charAt(0).toUpperCase() + state.slice(1),
    tone: "resolved",
  };
}

function isValidFormatFilter(value: string | null | undefined): value is FormatFilter {
  return (
    value === "all" ||
    value === "RAW" ||
    value === "JPEG" ||
    value === "HEIC" ||
    value === "PNG" ||
    value === "WEBP" ||
    value === "OTHER" ||
    value === "favorites" ||
    value === "duplicates"
  );
}

function PhotoLibraryPageInner({
  isScanning = false,
  refreshKey = 0,
  formatBreakdown = [],
  searchQuery,
  onSearchQueryChange,
  initialPhotoId = null,
  initialOpenLightbox = false,
  initialFilter = null,
  initialMetadataFilter = null,
  onConsumeInitialPhoto,
  onConsumeInitialFilter,
  onConsumeInitialMetadataFilter,
  onFavoriteChanged,
  onLibraryChanged,
  onOpenScanPopup,
  onNavigate,
}: PhotoLibraryPageProps) {
  const [photos, setPhotos] = useState<PhotoItem[]>([]);
  const [trimmedLeadingCount, setTrimmedLeadingCount] = useState(0);
  const [total, setTotal] = useState(0);
  const [totalGroups, setTotalGroups] = useState<number | null>(null);
  const [hasMore, setHasMore] = useState(false);
  const [nextCursor, setNextCursor] = useState<string | null>(null);
  const [counts, setCounts] = useState<LibraryFilterCounts>(EMPTY_FILTER_COUNTS);
  const [loading, setLoading] = useState(true);
  const [loadingMore, setLoadingMore] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const [internalQuery, setInternalQuery] = useState("");
  const query = searchQuery !== undefined ? searchQuery : internalQuery;
  const setQuery = useCallback(
    (next: string) => {
      if (onSearchQueryChange) {
        onSearchQueryChange(next);
      } else {
        setInternalQuery(next);
      }
    },
    [onSearchQueryChange],
  );
  const [filter, setFilter] = useState<FormatFilter>(() =>
    isValidFormatFilter(initialFilter) ? initialFilter : "all",
  );
  const [activeMetaFilter, setActiveMetaFilter] =
    useState<LibraryMetadataFilter | null>(null);
  const [sort, setSort] = useState<SortOption>("date-desc");
  const [density, setDensity] = useState<"comfortable" | "compact">("comfortable");
  const [selectedIds, setSelectedIds] = useState<number[]>([]);
  const [activePhotoId, setActivePhotoId] = useState<number | null>(null);
  const [inspectorTab, setInspectorTab] = useState<
    "overview" | "exif" | "provenance"
  >("overview");
  const [richMeta, setRichMeta] = useState<RichPhotoMetadata | null>(null);
  const [reextractingMeta, setReextractingMeta] = useState(false);
  const [lightboxOpen, setLightboxOpen] = useState(false);
  const [lightboxInfoOpen, setLightboxInfoOpen] = useState(false);
  const [lightboxImgError, setLightboxImgError] = useState(false);
  const [zoom, setZoom] = useState(1);
  const [pan, setPan] = useState<{ x: number; y: number }>({ x: 0, y: 0 });
  const [isPanning, setIsPanning] = useState(false);
  const panDragRef = useRef<{
    startX: number;
    startY: number;
    originX: number;
    originY: number;
  } | null>(null);
  const [actionNotice, setActionNotice] = useState<string | null>(null);
  const [crudBusy, setCrudBusy] = useState(false);
  const [renameDialogOpen, setRenameDialogOpen] = useState(false);
  const [renameDraft, setRenameDraft] = useState("");
  const [deleteDialogOpen, setDeleteDialogOpen] = useState(false);
  const [deleteMode, setDeleteMode] = useState<"app" | "disk">("disk");
  const [removeAllDialogOpen, setRemoveAllDialogOpen] = useState(false);
  const [exportModalOpen, setExportModalOpen] = useState(false);

  useEffect(() => {
    setLightboxImgError(false);
    setPan({ x: 0, y: 0 });
    setIsPanning(false);
    panDragRef.current = null;
  }, [activePhotoId, lightboxOpen]);

  useEffect(() => {
    if (zoom <= 1) {
      setPan({ x: 0, y: 0 });
      setIsPanning(false);
      panDragRef.current = null;
    }
  }, [zoom]);

  useEffect(() => {
    if (activePhotoId === null) {
      setRichMeta(null);
      return;
    }
    let cancelled = false;
    void getPhotoMetadata(activePhotoId)
      .then((data) => {
        if (!cancelled) {
          setRichMeta(data);
        }
      })
      .catch(() => {
        if (!cancelled) {
          setRichMeta(null);
        }
      });
    return () => {
      cancelled = true;
    };
  }, [activePhotoId, refreshKey]);

  const virtualHostRef = useRef<HTMLDivElement | null>(null);
  const requestGenRef = useRef(0);
  const inFlightRef = useRef(false);
  const lastRequestedPageKeyRef = useRef<string | null>(null);
  const sectionCacheRef = useRef<{
    filter: FormatFilter;
    firstId: number | null;
    count: number;
    sections: { key: string; title: string; subtitle: string; items: PhotoItem[] }[];
    sectionIndexByKey: Map<string, number>;
  } | null>(null);
  const [containerWidth, setContainerWidth] = useState(960);
  const [scrollTop, setScrollTop] = useState(0);
  const [viewportHeight, setViewportHeight] = useState(900);

  const loadPage = useCallback(
    async (offset: number, append: boolean, cursor: string | null = null) => {
      const metaKey = activeMetaFilter
        ? `${activeMetaFilter.rootId ?? ""}|${activeMetaFilter.folderId ?? ""}|${activeMetaFilter.camera ?? ""}|${activeMetaFilter.lens ?? ""}|${activeMetaFilter.editingSoftware ?? ""}|${activeMetaFilter.hdrStatus ?? ""}|${activeMetaFilter.metadataStatus ?? ""}|${activeMetaFilter.dateFrom ?? ""}|${activeMetaFilter.dateTo ?? ""}`
        : "";
      const pageKey = append
        ? `${query}|${filter}|${metaKey}|${sort}|cur:${cursor ?? ""}|off:${offset}`
        : `${query}|${filter}|${metaKey}|${sort}|reset`;

      if (append) {
        if (inFlightRef.current || lastRequestedPageKeyRef.current === pageKey) {
          return;
        }
      } else {
        requestGenRef.current += 1;
        lastRequestedPageKeyRef.current = null;
      }

      const myGen = requestGenRef.current;
      inFlightRef.current = true;
      if (append) {
        lastRequestedPageKeyRef.current = pageKey;
        setLoadingMore(true);
      } else {
        setLoading(true);
      }
      setError(null);

      try {
        // H-2: Never block Page 1 photo metadata on full-table filter count aggregation.
        const res = await listPhotos({
          query,
          filter,
          sort,
          rootId: activeMetaFilter?.rootId,
          folderId: activeMetaFilter?.folderId,
          camera: activeMetaFilter?.camera,
          lens: activeMetaFilter?.lens,
          editingSoftware: activeMetaFilter?.editingSoftware,
          hdrStatus: activeMetaFilter?.hdrStatus,
          metadataStatus: activeMetaFilter?.metadataStatus,
          dateFrom: activeMetaFilter?.dateFrom,
          dateTo: activeMetaFilter?.dateTo,
          limit: PAGE_SIZE,
          offset,
          cursor: append ? cursor : null,
          includeCounts: false,
        });
        if (requestGenRef.current !== myGen) {
          return;
        }
        setPhotos((prev) => {
          if (!append) {
            setTrimmedLeadingCount(0);
            return res.items;
          }
          const seen = new Set(prev.map((item) => item.id));
          const fresh = res.items.filter((item) => !seen.has(item.id));
          if (fresh.length === 0) return prev;
          const combined = [...prev, ...fresh];
          if (combined.length > MAX_LOADED_PHOTOS_WINDOW) {
            const overflow = combined.length - MAX_LOADED_PHOTOS_WINDOW;
            setTrimmedLeadingCount((c) => c + overflow);
            return combined.slice(overflow);
          }
          return combined;
        });
        if (!append) {
          setTotal(res.total);
          setTotalGroups(res.totalGroups ?? null);
          if (res.counts && res.counts.all > 0) {
            setCounts(res.counts);
          }
        }
        setHasMore(res.hasMore);
        setNextCursor(res.nextCursor ?? null);
      } catch (err) {
        if (requestGenRef.current !== myGen) {
          return;
        }
        // Allow retry if a page request failed
        if (append) {
          lastRequestedPageKeyRef.current = null;
        }
        setError(formatAppError(err));
      } finally {
        if (requestGenRef.current === myGen) {
          inFlightRef.current = false;
          setLoading(false);
          setLoadingMore(false);
        }
      }
    },
    [query, filter, sort, activeMetaFilter],
  );

  useEffect(() => {
    setSelectedIds([]);
    setNextCursor(null);
    setHasMore(false);
    void loadPage(0, false, null);
  }, [loadPage, refreshKey]);

  // H-2: Load full-library filter counts asynchronously so Page 1 renders immediately.
  useEffect(() => {
    let cancelled = false;
    void getLibraryFilterCounts()
      .then((c) => {
        if (!cancelled && c.all > 0) {
          setCounts(c);
        }
      })
      .catch(() => {
        // Non-fatal: grid remains usable even if counts fail to refresh
      });
    return () => {
      cancelled = true;
    };
  }, [isScanning, total]);

  useEffect(() => {
    if (initialPhotoId !== null) {
      setFilter("all");
      setActiveMetaFilter(null);
      setQuery("");
      setActivePhotoId(initialPhotoId);
      if (initialOpenLightbox) {
        setZoom(1);
        setPan({ x: 0, y: 0 });
        setLightboxOpen(true);
        setLightboxInfoOpen(true);
      }
      onConsumeInitialPhoto?.();
    }
  }, [initialPhotoId, initialOpenLightbox, onConsumeInitialPhoto]);

  useEffect(() => {
    if (
      initialFilter === "all" ||
      initialFilter === "RAW" ||
      initialFilter === "JPEG" ||
      initialFilter === "HEIC" ||
      initialFilter === "PNG" ||
      initialFilter === "WEBP" ||
      initialFilter === "OTHER" ||
      initialFilter === "favorites" ||
      initialFilter === "duplicates"
    ) {
      setFilter(initialFilter);
      onConsumeInitialFilter?.();
    }
  }, [initialFilter, onConsumeInitialFilter]);

  useEffect(() => {
    if (initialMetadataFilter) {
      setFilter("all");
      setActiveMetaFilter(initialMetadataFilter);
      onConsumeInitialMetadataFilter?.();
    }
  }, [initialMetadataFilter, onConsumeInitialMetadataFilter]);

  // M-2: Incrementally extend groupedSections when pages are appended so deep
  // infinite scrolling avoids O(N) regrouping over all previously loaded photos.
  const groupedSections = useMemo(() => {
    const prev = sectionCacheRef.current;
    const firstId = photos.length > 0 ? photos[0].id : null;
    const canExtend =
      prev !== null &&
      prev.filter === filter &&
      prev.firstId === firstId &&
      prev.count > 0 &&
      photos.length > prev.count &&
      // Verify the item right before the new slice is unchanged (not a favorite mutation)
      prev.sections.length > 0 &&
      prev.sections[prev.sections.length - 1].items[
      prev.sections[prev.sections.length - 1].items.length - 1
      ] === photos[prev.count - 1];

    const sections: { key: string; title: string; subtitle: string; items: PhotoItem[] }[] =
      canExtend ? prev.sections.map((s) => ({ ...s, items: s.items })) : [];
    const indexByKey = canExtend
      ? new Map(prev.sectionIndexByKey)
      : new Map<string, number>();
    const startIdx = canExtend ? prev.count : 0;

    if (filter === "duplicates") {
      for (let i = startIdx; i < photos.length; i += 1) {
        const p = photos[i];
        const rawKey = p.contentHash && p.contentHash.length > 0 ? p.contentHash : `photo-${p.id}`;
        const key = `dup:${rawKey}`;
        const existingIdx = indexByKey.get(key);
        if (existingIdx !== undefined) {
          const sec = sections[existingIdx];
          const nextItems = [...sec.items, p];
          sections[existingIdx] = {
            ...sec,
            items: nextItems,
            subtitle: `${nextItems.length} ${nextItems.length === 1 ? "copy" : "copies"}`,
          };
        } else {
          const groupNumber = sections.length + 1;
          const sizeLabel = ` · ${formatBytes(p.sizeBytes)} each`;
          indexByKey.set(key, sections.length);
          sections.push({
            key,
            title: `Duplicate Group ${groupNumber}${sizeLabel}`,
            subtitle: "1 copy",
            items: [p],
          });
        }
      }
    } else {
      for (let i = startIdx; i < photos.length; i += 1) {
        const p = photos[i];
        const m = monthHeading(p);
        const key = `month:${m}`;
        const existingIdx = indexByKey.get(key);
        if (existingIdx !== undefined) {
          const sec = sections[existingIdx];
          const nextItems = [...sec.items, p];
          sections[existingIdx] = {
            ...sec,
            items: nextItems,
            subtitle: `${nextItems.length} photo${nextItems.length > 1 ? "s" : ""}`,
          };
        } else {
          indexByKey.set(key, sections.length);
          sections.push({
            key,
            title: m,
            subtitle: "1 photo",
            items: [p],
          });
        }
      }
    }

    sectionCacheRef.current = {
      filter,
      firstId,
      count: photos.length,
      sections,
      sectionIndexByKey: indexByKey,
    };
    return sections;
  }, [photos, filter]);

  const hasPhotos = photos.length > 0;

  useEffect(() => {
    const host = virtualHostRef.current;
    if (!host) return;

    const updateWidth = () => {
      const measured = host.getBoundingClientRect().width || host.clientWidth;
      if (measured > 0) {
        setContainerWidth(Math.floor(measured));
      }
    };
    updateWidth();

    const ro = new ResizeObserver(updateWidth);
    ro.observe(host);

    const scrollParent = host.closest(".main-viewport") as HTMLElement | null;
    const onScroll = () => {
      if (scrollParent) {
        const hostTop = host.offsetTop;
        setScrollTop(Math.max(0, scrollParent.scrollTop - hostTop));
        if (scrollParent.clientHeight > 0) {
          setViewportHeight(scrollParent.clientHeight);
        }
      } else {
        setScrollTop(Math.max(0, window.scrollY));
        if (window.innerHeight > 0) {
          setViewportHeight(window.innerHeight);
        }
      }
    };
    onScroll();

    const target = scrollParent ?? window;
    target.addEventListener("scroll", onScroll, { passive: true });
    window.addEventListener("resize", onScroll, { passive: true });
    window.addEventListener("resize", updateWidth, { passive: true });
    return () => {
      ro.disconnect();
      target.removeEventListener("scroll", onScroll);
      window.removeEventListener("resize", onScroll);
      window.removeEventListener("resize", updateWidth);
    };
  }, [hasPhotos, activePhotoId]);

  const virtualLayout = useMemo(() => {
    const gap = density === "compact" ? 10 : 14;
    const minCardW = density === "compact" ? 160 : 210;
    const safeWidth = Math.max(containerWidth, minCardW);
    const colCount = Math.max(1, Math.floor((safeWidth + gap) / (minCardW + gap)));
    const cardW = (safeWidth - gap * (colCount - 1)) / colCount;
    // Exact card height: 4:3 thumbnail + 54px metadata footer + 2px border + 2px buffer
    const cardH = Math.ceil((cardW - 2) * 0.75) + 58;
    const rowStep = cardH + gap;
    const headerH = 38;

    type VirtualEntry =
      | { kind: "header"; key: string; title: string; subtitle: string; top: number; height: number }
      | { kind: "row"; key: string; items: PhotoItem[]; top: number; height: number };

    const entries: VirtualEntry[] = [];
    let y = 0;

    for (const section of groupedSections) {
      entries.push({
        kind: "header",
        key: `h:${section.key}`,
        title: section.title,
        subtitle: section.subtitle,
        top: y,
        height: headerH,
      });
      y += headerH;

      for (let i = 0; i < section.items.length; i += colCount) {
        const slice = section.items.slice(i, i + colCount);
        entries.push({
          kind: "row",
          key: `r:${section.key}:${i}`,
          items: slice,
          top: y,
          height: cardH,
        });
        y += rowStep;
      }
      y += 12;
    }

    return { entries, totalHeight: Math.max(0, y), colCount, gap };
  }, [groupedSections, containerWidth, density]);

  const visibleVirtualEntries = useMemo(() => {
    const overscan = 500;
    const minY = Math.max(0, scrollTop - overscan);
    const maxY = scrollTop + viewportHeight + overscan;
    return virtualLayout.entries.filter(
      (entry) => entry.top + entry.height >= minY && entry.top <= maxY,
    );
  }, [virtualLayout.entries, scrollTop, viewportHeight]);

  // Continuous infinite scroll: automatically request the next batch when the
  // user scrolls within 800px of the bottom of the currently loaded collection.
  useEffect(() => {
    if (!hasMore || loading || loadingMore || photos.length === 0) {
      return;
    }
    const distanceFromBottom =
      virtualLayout.totalHeight - (scrollTop + viewportHeight);
    if (distanceFromBottom <= 800) {
      void loadPage(photos.length, true, nextCursor);
    }
  }, [
    hasMore,
    loading,
    loadingMore,
    photos.length,
    virtualLayout.totalHeight,
    scrollTop,
    viewportHeight,
    nextCursor,
    loadPage,
  ]);

  const activePhoto = useMemo(
    () => photos.find((p) => p.id === activePhotoId) ?? null,
    [photos, activePhotoId],
  );

  const stepActivePhoto = useCallback(
    (delta: number) => {
      if (!activePhoto || photos.length === 0) return;
      const idx = photos.findIndex((p) => p.id === activePhoto.id);
      if (idx === -1) return;
      const next = photos[(idx + delta + photos.length) % photos.length];
      setActivePhotoId(next.id);
      setZoom(1);
    },
    [activePhoto, photos],
  );

  const handleToggleFavorite = useCallback(
    async (id: number) => {
      const targetPhoto = photos.find((p) => p.id === id);
      try {
        const nextFav = await toggleFavorite(id);
        if (filter === "favorites" && !nextFav) {
          setPhotos((prev) => prev.filter((p) => p.id !== id));
          setTotal((t) => Math.max(0, t - 1));
          if (activePhotoId === id) {
            setActivePhotoId(null);
          }
        } else {
          setPhotos((prev) =>
            prev.map((p) => (p.id === id ? { ...p, favorite: nextFav } : p)),
          );
        }
        setCounts((prev) => ({
          ...prev,
          favorites: Math.max(0, prev.favorites + (nextFav ? 1 : -1)),
        }));
        onFavoriteChanged?.(targetPhoto?.fileName ?? "Photo", nextFav);
      } catch (err) {
        setError(formatAppError(err));
      }
    },
    [activePhotoId, filter, onFavoriteChanged, photos],
  );

  const handleReextractMetadata = useCallback(async () => {
    if (!activePhoto || reextractingMeta) return;
    setReextractingMeta(true);
    setError(null);
    try {
      const res = await reextractPhotoMetadata(activePhoto.id);
      if (res) {
        setRichMeta(res.metadata);
        setPhotos((prev) =>
          prev.map((p) =>
            p.id === activePhoto.id
              ? {
                  ...p,
                  width: res.width ?? p.width,
                  height: res.height ?? p.height,
                  camera: res.camera,
                  lens: res.lens,
                  takenAt: res.takenAt ?? p.takenAt,
                  editingSoftware: res.editingSoftware,
                  metadataStatus: res.metadataStatus,
                }
              : p,
          ),
        );
        setActionNotice(
          `Re-extracted and saved metadata for "${activePhoto.fileName}".`,
        );
        onLibraryChanged?.();
      }
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setReextractingMeta(false);
    }
  }, [activePhoto, onLibraryChanged, reextractingMeta]);

  useEffect(() => {
    const anyDialogOpen =
      renameDialogOpen ||
      deleteDialogOpen ||
      removeAllDialogOpen ||
      exportModalOpen;
    if (anyDialogOpen) return;

    const onKey = (e: KeyboardEvent) => {
      if (e.ctrlKey || e.metaKey || e.altKey) return;

      const target = e.target as HTMLElement | null;
      const tag = target?.tagName?.toLowerCase();
      const isTextInput =
        tag === "input" ||
        tag === "textarea" ||
        tag === "select" ||
        Boolean(target?.isContentEditable);

      if (e.key === "Escape") {
        if (lightboxOpen) {
          e.preventDefault();
          setLightboxOpen(false);
          setZoom(1);
        } else if (selectedIds.length > 0) {
          e.preventDefault();
          setSelectedIds([]);
        } else if (activePhoto) {
          e.preventDefault();
          setActivePhotoId(null);
        }
        return;
      }

      if (isTextInput || !activePhoto) return;

      if (e.key === "ArrowRight") {
        stepActivePhoto(1);
      } else if (e.key === "ArrowLeft") {
        stepActivePhoto(-1);
      } else if (e.key.toLowerCase() === "f") {
        e.preventDefault();
        void handleToggleFavorite(activePhoto.id);
      } else if (e.key === " " && !lightboxOpen) {
        // Don't hijack Space when focus is already on an interactive control
        if (tag === "button" || tag === "a") return;
        e.preventDefault();
        setSelectedIds((prev) =>
          prev.includes(activePhoto.id)
            ? prev.filter((item) => item !== activePhoto.id)
            : [...prev, activePhoto.id],
        );
      } else if (lightboxOpen && (e.key === "+" || e.key === "=")) {
        setZoom((z) => Math.min(4, +(z + 0.25).toFixed(2)));
      } else if (lightboxOpen && e.key === "-") {
        setZoom((z) => Math.max(0.5, +(z - 0.25).toFixed(2)));
      } else if (lightboxOpen && e.key === "0") {
        setZoom(1);
      } else if (lightboxOpen && e.key.toLowerCase() === "i") {
        e.preventDefault();
        setLightboxInfoOpen((prev) => !prev);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [
    activePhoto,
    deleteDialogOpen,
    exportModalOpen,
    handleToggleFavorite,
    lightboxOpen,
    removeAllDialogOpen,
    renameDialogOpen,
    selectedIds.length,
    stepActivePhoto,
  ]);

  const selectedPhotos = useMemo(
    () => photos.filter((p) => selectedIds.includes(p.id)),
    [photos, selectedIds],
  );
  const singleSelectedPhoto =
    selectedPhotos.length === 1 ? selectedPhotos[0] : null;
  const selectedTotalBytes = useMemo(
    () => selectedPhotos.reduce((sum, p) => sum + p.sizeBytes, 0),
    [selectedPhotos],
  );

  const handleBulkFavorite = async (favorite: boolean) => {
    const count = selectedIds.length;
    if (count === 0) return;
    setCrudBusy(true);
    setError(null);
    try {
      await bulkSetFavorite(selectedIds, favorite);
      setPhotos((prev) =>
        filter === "favorites" && !favorite
          ? prev.filter((p) => !selectedIds.includes(p.id))
          : prev.map((p) =>
            selectedIds.includes(p.id) ? { ...p, favorite } : p,
          ),
      );
      setSelectedIds([]);
      onFavoriteChanged?.(
        `${count} ${count === 1 ? "photo" : "photos"}`,
        favorite,
      );
      void loadPage(0, false);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleOpenRename = () => {
    if (!singleSelectedPhoto) return;
    setRenameDraft(singleSelectedPhoto.fileName);
    setRenameDialogOpen(true);
  };

  const handleConfirmRename = async () => {
    if (!singleSelectedPhoto) return;
    const trimmed = renameDraft.trim();
    if (!trimmed) return;
    setCrudBusy(true);
    setError(null);
    try {
      const updated = await renamePhoto(singleSelectedPhoto.id, trimmed);
      setPhotos((prev) =>
        prev.map((p) =>
          p.id === updated.id
            ? {
              ...p,
              path: updated.path,
              fileName: updated.fileName,
              extension: updated.extension,
              formatGroup: updated.formatGroup,
            }
            : p,
        ),
      );
      setRenameDialogOpen(false);
      setActionNotice(`Renamed photo to "${updated.fileName}".`);
      onLibraryChanged?.();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleCopySelected = async () => {
    if (selectedIds.length === 0) return;
    setError(null);
    try {
      const destDir = await pickFolder();
      if (!destDir) return;
      setCrudBusy(true);
      const res = await copyPhotosToFolder(selectedIds, destDir);
      setActionNotice(
        `Copied ${res.succeeded} ${res.succeeded === 1 ? "photo" : "photos"} to "${res.destDir}"${res.skipped > 0 ? ` (${res.skipped} skipped)` : ""}.`,
      );
      if (res.errors.length > 0) {
        setError(res.errors[0]);
      }
      setSelectedIds([]);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleMoveSelected = async () => {
    if (selectedIds.length === 0) return;
    setError(null);
    try {
      const destDir = await pickFolder();
      if (!destDir) return;
      setCrudBusy(true);
      const res = await movePhotosToFolder(selectedIds, destDir);
      setActionNotice(
        `Moved ${res.succeeded} ${res.succeeded === 1 ? "photo" : "photos"} to "${res.destDir}"${res.skipped > 0 ? ` (${res.skipped} skipped)` : ""}.`,
      );
      if (res.errors.length > 0) {
        setError(res.errors[0]);
      }
      setSelectedIds([]);
      await loadPage(0, false);
      onLibraryChanged?.();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleConfirmDelete = async () => {
    if (selectedIds.length === 0) return;
    setCrudBusy(true);
    setError(null);
    const deleteFromDisk = deleteMode === "disk";
    try {
      const res = await recyclePhotos(selectedIds, deleteFromDisk);
      const deletedSet = new Set(res.deletedIds);
      setPhotos((prev) => prev.filter((p) => !deletedSet.has(p.id)));
      setTotal((t) => Math.max(0, t - res.deletedIds.length));
      if (activePhotoId !== null && deletedSet.has(activePhotoId)) {
        setActivePhotoId(null);
        setLightboxOpen(false);
      }
      setSelectedIds([]);
      setDeleteDialogOpen(false);
      setActionNotice(
        deleteFromDisk
          ? `Moved ${res.deletedIds.length} ${res.deletedIds.length === 1 ? "photo" : "photos"} (${formatBytes(res.freedBytes)}) to the Windows Recycle Bin.`
          : `Removed ${res.deletedIds.length} ${res.deletedIds.length === 1 ? "photo" : "photos"} from the app catalog (files kept on disk).`,
      );
      if (res.failedCount > 0) {
        setError(`${res.failedCount} file(s) could not be deleted.`);
      }
      onLibraryChanged?.();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleConfirmRemoveAll = async () => {
    if (total === 0) return;
    setCrudBusy(true);
    setError(null);
    try {
      const res = await deleteAllMatchingPhotos({
        query: query || undefined,
        filter,
        rootId: activeMetaFilter?.rootId,
        folderId: activeMetaFilter?.folderId,
        camera: activeMetaFilter?.camera,
        lens: activeMetaFilter?.lens,
        editingSoftware: activeMetaFilter?.editingSoftware,
        hdrStatus: activeMetaFilter?.hdrStatus,
        metadataStatus: activeMetaFilter?.metadataStatus,
        dateFrom: activeMetaFilter?.dateFrom,
        dateTo: activeMetaFilter?.dateTo,
        deleteFromDisk: false,
      });
      setRemoveAllDialogOpen(false);
      setSelectedIds([]);
      setActivePhotoId(null);
      setLightboxOpen(false);
      setActionNotice(
        `Removed ${res.deletedIds.length.toLocaleString()} ${res.deletedIds.length === 1 ? "photo" : "photos"} from Photo Discovery (original files kept untouched on disk).`,
      );
      await loadPage(0, false, null);
      void getLibraryFilterCounts()
        .then((c) => setCounts(c))
        .catch(() => { });
      onLibraryChanged?.();
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setCrudBusy(false);
    }
  };

  const handleReveal = async (path: string) => {
    try {
      await revealInExplorer(path);
    } catch (err) {
      setError(formatAppError(err));
    }
  };

  const toggleSelect = (id: number) => {
    setSelectedIds((prev) =>
      prev.includes(id) ? prev.filter((item) => item !== id) : [...prev, id],
    );
  };

  const detectedFormatTabs = useMemo(() => {
    const byKey = new Map<
      FormatFilter,
      { label: string; count: number; totalBytes: number }
    >();

    for (const item of formatBreakdown) {
      if (item.count <= 0) continue;
      const upper = item.label.toUpperCase();
      let filterKey: FormatFilter;
      let label: string;
      if (upper === "RAW") {
        filterKey = "RAW";
        label = "RAW";
      } else if (upper === "JPEG") {
        filterKey = "JPEG";
        label = "JPEG";
      } else if (upper === "HEIC") {
        filterKey = "HEIC";
        label = "HEIC";
      } else if (upper === "PNG") {
        filterKey = "PNG";
        label = "PNG";
      } else if (upper === "WEBP") {
        filterKey = "WEBP";
        label = "WebP";
      } else {
        filterKey = "OTHER";
        label = "Other";
      }

      const existing = byKey.get(filterKey);
      if (existing) {
        existing.count += item.count;
        existing.totalBytes += item.totalBytes;
      } else {
        byKey.set(filterKey, {
          label,
          count: item.count,
          totalBytes: item.totalBytes,
        });
      }
    }

    if (byKey.size === 0) {
      // Fallback to filter counts if formatBreakdown has not loaded yet
      const defaults: [FormatFilter, string, number][] = [
        ["RAW", "RAW", counts.raw],
        ["JPEG", "JPEG", counts.jpeg],
        ["HEIC", "HEIC", counts.heic],
        ["PNG", "PNG", counts.png],
        ["WEBP", "WebP", counts.webp],
        ["OTHER", "Other", counts.other],
      ];
      return defaults
        .filter(([, , c]) => c > 0)
        .map(([id, label, count]) => ({
          id,
          label,
          count,
          totalBytes: null as number | null,
        }));
    }

    return Array.from(byKey.entries()).map(([id, info]) => ({
      id,
      label: info.label,
      count: info.count,
      totalBytes: info.totalBytes as number | null,
    }));
  }, [formatBreakdown, counts.heic, counts.jpeg, counts.other, counts.raw]);

  const filterTabs = useMemo(
    () => [
      {
        id: "all" as FormatFilter,
        label: "All Photos",
        count: counts.all,
        totalBytes: null as number | null,
      },
      {
        id: "favorites" as FormatFilter,
        label: "Favorites",
        count: counts.favorites,
        totalBytes: null as number | null,
      },
      ...detectedFormatTabs,
      {
        id: "duplicates" as FormatFilter,
        label: "Duplicates",
        count: counts.duplicates,
        totalBytes: null as number | null,
      },
    ],
    [counts.all, counts.duplicates, counts.favorites, detectedFormatTabs],
  );

  const selectedIdSet = useMemo(() => new Set(selectedIds), [selectedIds]);
  const shownBytes = useMemo(
    () => photos.reduce((acc, p) => acc + p.sizeBytes, 0),
    [photos],
  );

  return (
    <div className="page-container page-container--dashboard">
      <header className="lib-header">
        <div>
          <h1>Photo Library</h1>
          <p>
            {filter === "duplicates" ? (
              <>
                {photos.length.toLocaleString()} of {total.toLocaleString()} duplicate
                photos across{" "}
                {(totalGroups ?? counts.duplicateGroups ?? groupedSections.length).toLocaleString()}{" "}
                group
                {(totalGroups ?? counts.duplicateGroups ?? groupedSections.length) === 1
                  ? ""
                  : "s"}{" "}
                ({formatBytes(shownBytes)})
              </>
            ) : (
              <>
                Browse your discovered photos · {photos.length.toLocaleString()} of{" "}
                {total.toLocaleString()} shown ({formatBytes(shownBytes)})
              </>
            )}
          </p>
        </div>
        <div className="lib-header-actions">
          <Button
            variant="secondary"
            leadingIcon={<TrashIcon size={14} />}
            disabled={total === 0 || isScanning || crudBusy}
            title={
              total === 0
                ? "No photos to remove"
                : `Remove all ${total.toLocaleString()} photos in this view from Photo Discovery (keeps files on disk)`
            }
            onClick={() => setRemoveAllDialogOpen(true)}
          >
            Remove All
          </Button>
          <Button
            variant="secondary"
            leadingIcon={<DownloadIcon size={14} />}
            disabled={total === 0}
            onClick={() => setExportModalOpen(true)}
          >
            Export
          </Button>
          <Button
            variant="secondary"
            leadingIcon={<FoldersIcon size={14} />}
            onClick={() => onNavigate("folders")}
          >
            Browse Folders
          </Button>
          <Button
            variant="primary"
            leadingIcon={<ScanCenterIcon size={14} />}
            onClick={onOpenScanPopup}
          >
            {isScanning ? "Scan Details" : "Scan Photos"}
          </Button>
        </div>
      </header>

      {error && (
        <NoticeBanner
          tone="danger"
          title="Could not load photos"
          message={error}
          action={
            <Button
              size="sm"
              variant="secondary"
              onClick={() =>
                void loadPage(
                  photos.length > 0 && hasMore ? photos.length : 0,
                  photos.length > 0 && hasMore,
                  photos.length > 0 && hasMore ? nextCursor : null,
                )
              }
            >
              Retry
            </Button>
          }
          onDismiss={() => setError(null)}
        />
      )}

      <Surface padding="none" className="lib-toolbar-card">
        <div className="lib-toolbar-top">
          {searchQuery === undefined && (
            <label className="lib-search">
              <SearchIcon size={14} />
              <input
                type="text"
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search name, folder, camera, lens, software, date, format, HDR, or metadata..."
                aria-label="Search photos"
              />
              {query && (
                <button
                  type="button"
                  className="lib-search-clear"
                  onClick={() => setQuery("")}
                  aria-label="Clear search"
                >
                  <CloseIcon size={12} />
                </button>
              )}
            </label>
          )}

          <div className="lib-controls">
            <select
              className="lib-select"
              value={sort}
              onChange={(e) => setSort(e.target.value as SortOption)}
              aria-label="Sort photos"
            >
              <option value="date-desc">Newest first</option>
              <option value="date-asc">Oldest first</option>
              <option value="name-asc">Name (A–Z)</option>
              <option value="size-desc">Largest file</option>
            </select>

            <div className="lib-density" role="group" aria-label="Grid density">
              <button
                type="button"
                className={density === "comfortable" ? "is-active" : ""}
                onClick={() => setDensity("comfortable")}
              >
                Grid
              </button>
              <button
                type="button"
                className={density === "compact" ? "is-active" : ""}
                onClick={() => setDensity("compact")}
              >
                Compact
              </button>
            </div>
          </div>
        </div>

        <div className="lib-filter-bar" role="tablist" aria-label="Filter library">
          {filterTabs.map(({ id, label, count, totalBytes }) => (
            <button
              key={id}
              type="button"
              role="tab"
              aria-selected={filter === id}
              className={`lib-chip${filter === id ? " lib-chip--active" : ""}`}
              title={
                totalBytes !== null
                  ? `${label}: ${count.toLocaleString()} files (${formatBytes(totalBytes)})`
                  : undefined
              }
              onClick={() => setFilter(id)}
            >
              <span>{label}</span>
              <span className="lib-chip-count">
                {count.toLocaleString()}
                {totalBytes !== null ? ` · ${formatBytes(totalBytes)}` : ""}
              </span>
            </button>
          ))}
        </div>

        {activeMetaFilter && (
          <div className="lib-meta-filter-banner" role="status">
            <span className="lib-meta-filter-label">
              Filtered by <strong>{activeMetaFilter.label}</strong>
              {" · "}
              {total.toLocaleString()} {total === 1 ? "photo" : "photos"}
            </span>
            <Button
              size="sm"
              variant="subtle"
              leadingIcon={<CloseIcon size={13} />}
              onClick={() => setActiveMetaFilter(null)}
            >
              Clear Filter
            </Button>
          </div>
        )}

        {actionNotice && (
          <NoticeBanner
            tone="info"
            title="Done"
            message={actionNotice}
            onDismiss={() => setActionNotice(null)}
          />
        )}

        {selectedIds.length > 0 && (
          <div className="lib-selection-bar" role="region" aria-label="Selected photo actions">
            <div className="lib-selection-left">
              <span>
                <CheckCircleIcon size={14} /> {selectedIds.length} photo
                {selectedIds.length > 1 ? "s" : ""} selected
              </span>
              {photos.length > selectedIds.length && (
                <Button
                  size="sm"
                  variant="subtle"
                  disabled={crudBusy}
                  onClick={() => setSelectedIds(photos.map((p) => p.id))}
                >
                  Select All ({photos.length})
                </Button>
              )}
            </div>
            <div className="lib-selection-actions">
              <Button
                size="sm"
                variant="secondary"
                leadingIcon={<StarIcon size={13} filled />}
                disabled={crudBusy}
                onClick={() => void handleBulkFavorite(true)}
              >
                Favorite
              </Button>
              <Button
                size="sm"
                variant="secondary"
                leadingIcon={<StarIcon size={13} />}
                disabled={crudBusy}
                onClick={() => void handleBulkFavorite(false)}
              >
                Unfavorite
              </Button>
              <Button
                size="sm"
                variant="secondary"
                leadingIcon={<EditIcon size={13} />}
                disabled={crudBusy || !singleSelectedPhoto}
                title={
                  singleSelectedPhoto
                    ? `Rename ${singleSelectedPhoto.fileName}`
                    : "Select a single photo to rename"
                }
                onClick={handleOpenRename}
              >
                Rename
              </Button>
              <Button
                size="sm"
                variant="secondary"
                leadingIcon={<CopyIcon size={13} />}
                disabled={crudBusy}
                onClick={() => void handleCopySelected()}
              >
                Copy to…
              </Button>
              <Button
                size="sm"
                variant="secondary"
                leadingIcon={<FoldersIcon size={13} />}
                disabled={crudBusy}
                onClick={() => void handleMoveSelected()}
              >
                Move to…
              </Button>
              <Button
                size="sm"
                variant="danger"
                leadingIcon={<TrashIcon size={13} />}
                disabled={crudBusy}
                onClick={() => setDeleteDialogOpen(true)}
              >
                Delete
              </Button>
              <Button
                size="sm"
                variant="subtle"
                disabled={crudBusy}
                onClick={() => setSelectedIds([])}
              >
                Clear
              </Button>
            </div>
          </div>
        )}
      </Surface>

      <div className={`lib-workspace${activePhoto ? " lib-workspace--split" : ""}`}>
        <div className="lib-main">
          {loading && photos.length === 0 ? (
            <Surface padding="lg" className="lib-empty">
              <PhotoLibraryIcon size={22} />
              <strong>Loading your photos...</strong>
              <p>Fetching your library from this PC.</p>
            </Surface>
          ) : photos.length === 0 && counts.all === 0 && !loading ? (
            <Surface padding="none">
              <EmptyState
                icon={<PhotoLibraryIcon size={22} />}
                title="No photos discovered yet"
                description="Choose a folder or drive to start finding your photos."
                actions={
                  <Button
                    variant="primary"
                    size="sm"
                    leadingIcon={<ScanCenterIcon size={13} />}
                    onClick={onOpenScanPopup}
                  >
                    {isScanning ? "View Scan Progress" : "Start a Scan"}
                  </Button>
                }
              />
            </Surface>
          ) : photos.length === 0 && !loading ? (
            <Surface padding="lg" className="lib-empty">
              <PhotoLibraryIcon size={24} />
              <strong>No photos match your filters</strong>
              <p>
                Try clearing your search query or switching back to All Photos.
              </p>
              <Button
                variant="secondary"
                size="sm"
                onClick={() => {
                  setQuery("");
                  setFilter("all");
                }}
              >
                Reset Filters
              </Button>
            </Surface>
          ) : (
            <>
              {trimmedLeadingCount > 0 && (
                <div className="lib-load-more">
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => void loadPage(0, false, null)}
                  >
                    Back to Top ({trimmedLeadingCount.toLocaleString()} earlier photos trimmed to save memory)
                  </Button>
                </div>
              )}
              <div
                ref={virtualHostRef}
                className="lib-virtual-host"
                style={{ height: `${virtualLayout.totalHeight}px` }}
              >
                {visibleVirtualEntries.map((entry) =>
                  entry.kind === "header" ? (
                    <div
                      key={entry.key}
                      className="lib-virtual-row lib-group-head"
                      style={{ transform: `translateY(${entry.top}px)` }}
                    >
                      <h2>{entry.title}</h2>
                      <span>{entry.subtitle}</span>
                    </div>
                  ) : (
                    <div
                      key={entry.key}
                      className={`lib-virtual-row lib-grid${density === "compact" ? " lib-grid--compact" : ""}`}
                      style={{
                        transform: `translateY(${entry.top}px)`,
                        gridTemplateColumns: `repeat(${virtualLayout.colCount}, minmax(0, 1fr))`,
                        gap: `${virtualLayout.gap}px`,
                      }}
                    >
                      {entry.items.map((photo) => {
                        const isSelected = selectedIdSet.has(photo.id);
                        const isActive = activePhotoId === photo.id;
                        return (
                          <article
                            key={photo.id}
                            className={`lib-card${isActive ? " lib-card--active" : ""}${isSelected ? " lib-card--selected" : ""}`}
                          >
                            <div
                              className="lib-thumb"
                              onClick={() => setActivePhotoId(photo.id)}
                              onDoubleClick={() => {
                                setActivePhotoId(photo.id);
                                setZoom(1);
                                setLightboxOpen(true);
                              }}
                              role="button"
                              tabIndex={0}
                              onKeyDown={(e) => {
                                if (e.key === "Enter" || e.key === " ") {
                                  e.preventDefault();
                                  setActivePhotoId(photo.id);
                                }
                              }}
                              aria-label={`Inspect ${photo.fileName}`}
                            >
                              <PhotoThumb
                                photoId={photo.id}
                                fileName={photo.fileName}
                                extension={photo.extension}
                              />
                              <div className="lib-thumb-top">
                                <input
                                  type="checkbox"
                                  checked={isSelected}
                                  onClick={(e) => e.stopPropagation()}
                                  onChange={() => toggleSelect(photo.id)}
                                  aria-label={`Select ${photo.fileName}`}
                                />
                                <div className="lib-thumb-badges">
                                  {photo.duplicate && (
                                    <span className="lib-tag lib-tag--warn">
                                      DUP
                                    </span>
                                  )}
                                  <span className="lib-tag">
                                    {photo.formatGroup}
                                  </span>
                                </div>
                              </div>

                              <div className="lib-thumb-bottom">
                                <span>
                                  {photo.width && photo.height
                                    ? `${photo.width} × ${photo.height}`
                                    : photo.extension}
                                </span>
                                <span>{formatBytes(photo.sizeBytes)}</span>
                              </div>
                            </div>

                            <div className="lib-card-meta">
                              <button
                                type="button"
                                className="lib-card-copy"
                                onClick={() => setActivePhotoId(photo.id)}
                              >
                                <strong title={photo.fileName}>
                                  {photo.fileName}
                                </strong>
                                <span>
                                  {photo.folderName}
                                  {photo.camera ? ` · ${photo.camera}` : ""}
                                </span>
                              </button>
                              <button
                                type="button"
                                className={`lib-fav${photo.favorite ? " is-fav" : ""}`}
                                onClick={() => handleToggleFavorite(photo.id)}
                                aria-label={
                                  photo.favorite
                                    ? "Remove from favorites"
                                    : "Add to favorites"
                                }
                                title={photo.favorite ? "Favorited" : "Favorite"}
                              >
                                {photo.favorite ? "★" : "☆"}
                              </button>
                            </div>
                          </article>
                        );
                      })}
                    </div>
                  ),
                )}
              </div>

              {hasMore ? (
                <div className="lib-load-more">
                  <Button
                    variant="secondary"
                    disabled={loading || loadingMore}
                    onClick={() => void loadPage(photos.length, true, nextCursor)}
                  >
                    {loadingMore
                      ? "Loading more photos..."
                      : `Load More (${Math.max(0, total - photos.length).toLocaleString()} remaining)`}
                  </Button>
                </div>
              ) : (
                photos.length > 0 && (
                  <div className="lib-load-more lib-end-of-results">
                    <span>
                      All {photos.length.toLocaleString()} photo
                      {photos.length === 1 ? "" : "s"} loaded
                    </span>
                  </div>
                )
              )}
            </>
          )}
        </div>

        {activePhoto && (
          <Surface
            padding="none"
            className="lib-inspector"
            aria-label="Photo details"
          >
            <div className="lib-inspector-head">
              <span className="lib-inspector-title">
                <InfoIcon size={14} /> Photo Inspector
              </span>
              <div className="lib-inspector-head-controls">
                {photos.length > 1 && (
                  <>
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => stepActivePhoto(-1)}
                      aria-label="Previous photo"
                      title="Previous photo (←)"
                    >
                      ‹
                    </button>
                    <button
                      type="button"
                      className="icon-btn"
                      onClick={() => stepActivePhoto(1)}
                      aria-label="Next photo"
                      title="Next photo (→)"
                    >
                      ›
                    </button>
                  </>
                )}
                <button
                  type="button"
                  className="icon-btn"
                  onClick={() => setActivePhotoId(null)}
                  aria-label="Close inspector"
                  title="Close (Esc)"
                >
                  <CloseIcon size={14} />
                </button>
              </div>
            </div>

            <div className="lib-inspector-scroll">
              <div
                className="lib-inspector-preview"
                onClick={() => {
                  setZoom(1);
                  setLightboxOpen(true);
                }}
                role="button"
                tabIndex={0}
                onKeyDown={(e) => {
                  if (e.key === "Enter" || e.key === " ") {
                    e.preventDefault();
                    setZoom(1);
                    setLightboxOpen(true);
                  }
                }}
                title="Click to open full viewer"
              >
                <PhotoThumb
                  photoId={activePhoto.id}
                  fileName={activePhoto.fileName}
                  extension={activePhoto.extension}
                />
                <span className="lib-tag lib-inspector-format-tag">
                  {activePhoto.formatGroup}
                </span>
              </div>

              <div className="lib-inspector-body">
              <div className="lib-inspector-header-block">
                <div className="lib-inspector-name">
                  <h3 title={activePhoto.fileName}>{activePhoto.fileName}</h3>
                  <button
                    type="button"
                    className={`lib-fav${activePhoto.favorite ? " is-fav" : ""}`}
                    onClick={() => handleToggleFavorite(activePhoto.id)}
                    aria-label={
                      activePhoto.favorite
                        ? "Remove from favorites"
                        : "Add to favorites"
                    }
                    title={activePhoto.favorite ? "Favorited" : "Add to Favorites"}
                  >
                    {activePhoto.favorite ? "★" : "☆"}
                  </button>
                </div>
                <span className="lib-inspector-sub">
                  {formatPhotoDate(activePhoto)}
                </span>
              </div>

              {/* Quick Actions right at the top — no scrolling required */}
              <div className="lib-inspector-actions">
                <Button
                  size="sm"
                  variant="primary"
                  onClick={() => {
                    setZoom(1);
                    setLightboxOpen(true);
                  }}
                >
                  View Full Size
                </Button>
                <Button
                  size="sm"
                  variant="secondary"
                  leadingIcon={<FoldersIcon size={13} />}
                  onClick={() => void handleReveal(activePhoto.path)}
                >
                  Show in Explorer
                </Button>
              </div>

              {/* Inspector Tabs — switch cleanly without long vertical scrolling */}
              <div
                className="lib-inspector-tabs"
                role="tablist"
                aria-label="Photo inspector sections"
              >
                <button
                  type="button"
                  role="tab"
                  aria-selected={inspectorTab === "overview"}
                  className={`lib-insp-tab${inspectorTab === "overview" ? " is-active" : ""}`}
                  onClick={() => setInspectorTab("overview")}
                >
                  Overview
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={inspectorTab === "exif"}
                  className={`lib-insp-tab${inspectorTab === "exif" ? " is-active" : ""}`}
                  onClick={() => setInspectorTab("exif")}
                >
                  Camera &amp; EXIF
                </button>
                <button
                  type="button"
                  role="tab"
                  aria-selected={inspectorTab === "provenance"}
                  className={`lib-insp-tab${inspectorTab === "provenance" ? " is-active" : ""}`}
                  onClick={() => setInspectorTab("provenance")}
                >
                  Provenance
                </button>
              </div>

              {inspectorTab === "overview" && (
                <>
                  {/* Exposure Pill Strip (Shutter · Aperture · ISO · Focal) */}
                  {richMeta?.cameraSettings &&
                    (richMeta.cameraSettings.exposureTime ||
                      richMeta.cameraSettings.fNumber ||
                      richMeta.cameraSettings.iso !== undefined ||
                      richMeta.cameraSettings.focalLength) && (
                      <div
                        className="lib-exposure-strip"
                        aria-label="Exposure settings"
                      >
                        {richMeta.cameraSettings.exposureTime && (
                          <div className="lib-exp-pill">
                            <span>Shutter</span>
                            <strong>{richMeta.cameraSettings.exposureTime}</strong>
                          </div>
                        )}
                        {formatAperture(richMeta.cameraSettings.fNumber) && (
                          <div className="lib-exp-pill">
                            <span>Aperture</span>
                            <strong>
                              {formatAperture(richMeta.cameraSettings.fNumber)}
                            </strong>
                          </div>
                        )}
                        {richMeta.cameraSettings.iso !== undefined && (
                          <div className="lib-exp-pill">
                            <span>ISO</span>
                            <strong>{richMeta.cameraSettings.iso}</strong>
                          </div>
                        )}
                        {formatFocal(richMeta.cameraSettings.focalLength) && (
                          <div className="lib-exp-pill">
                            <span>Focal</span>
                            <strong>
                              {formatFocal(richMeta.cameraSettings.focalLength)}
                            </strong>
                          </div>
                        )}
                      </div>
                    )}

                  {/* Clean Deduplicated Core Info */}
                  <dl className="lib-exif">
                    <div className="lib-exif-span">
                      <dt>Capture Device</dt>
                      <dd>
                        {richMeta?.captureDevice?.displayName ??
                          activePhoto.camera ??
                          "Unknown Device"}
                      </dd>
                    </div>
                    {(richMeta?.lensInfo?.model || activePhoto.lens) && (
                      <div className="lib-exif-span">
                        <dt>Lens</dt>
                        <dd>{richMeta?.lensInfo?.model ?? activePhoto.lens}</dd>
                      </div>
                    )}
                    <div>
                      <dt>Dimensions</dt>
                      <dd>
                        {activePhoto.width && activePhoto.height
                          ? `${activePhoto.width.toLocaleString()} × ${activePhoto.height.toLocaleString()}`
                          : "—"}
                      </dd>
                    </div>
                    <div>
                      <dt>File Size</dt>
                      <dd>{formatBytes(activePhoto.sizeBytes)}</dd>
                    </div>
                    <div>
                      <dt>Folder</dt>
                      <dd title={activePhoto.folderPath}>
                        {activePhoto.folderName}
                      </dd>
                    </div>
                    {(activePhoto.editingSoftware ||
                      (richMeta?.editingSoftware &&
                        richMeta.editingSoftware.length > 0)) && (
                      <div>
                        <dt>Software</dt>
                        <dd>
                          {activePhoto.editingSoftware ??
                            richMeta?.editingSoftware?.[0]?.normalized}
                        </dd>
                      </div>
                    )}
                    {richMeta?.hdr && richMeta.hdr.status !== "unknown" && (
                      <div className="lib-exif-span">
                        <dt>Dynamic Range</dt>
                        <dd>
                          {richMeta.hdr.status === "hdr"
                            ? [
                                richMeta.hdr.verifiedByLibultrahdr
                                  ? "Ultra HDR"
                                  : "Native HDR",
                                richMeta.hdr.ultrahdr
                                  ? `+${richMeta.hdr.ultrahdr.maxBoostStops.toFixed(1)} EV · ${Math.round(richMeta.hdr.ultrahdr.peakLuminanceNits).toLocaleString()} nits`
                                  : (richMeta.hdr.transferFunction ??
                                    richMeta.hdr.gainMapFormat),
                              ]
                                .filter(Boolean)
                                .join(" · ")
                            : "HDR Capture (SDR Output)"}
                        </dd>
                      </div>
                    )}
                  </dl>

                  {/* File Location with 1-click Copy */}
                  <div className="lib-path-box">
                    <div className="lib-path-head">
                      <span className="lib-path-label">
                        <HardDriveIcon size={12} /> File Location
                      </span>
                      <button
                        type="button"
                        className="lib-path-copy-btn"
                        onClick={() => {
                          void navigator.clipboard
                            .writeText(activePhoto.path)
                            .then(() =>
                              setActionNotice("Copied photo path to clipboard."),
                            )
                            .catch(() => {});
                        }}
                        title="Copy full file path"
                      >
                        <CopyIcon size={11} /> Copy
                      </button>
                    </div>
                    <code>{activePhoto.path}</code>
                  </div>
                </>
              )}

              {inspectorTab === "exif" && (
                <div className="lib-meta-sections lib-meta-sections--tab">
                  {!richMeta ||
                  (!richMeta.cameraSettings &&
                    !richMeta.captureDevice &&
                    !richMeta.technical &&
                    !richMeta.gps &&
                    !richMeta.iptc &&
                    !richMeta.xmp) ? (
                    <div className="lib-insp-empty">
                      No detailed EXIF or camera settings recorded for this file.
                    </div>
                  ) : (
                    <>
                      {richMeta.cameraSettings && (
                        <div className="lib-meta-group">
                          <strong>Camera Settings</strong>
                          <div className="lib-meta-kv-table">
                            {formatAperture(richMeta.cameraSettings.fNumber) && (
                              <MetaKvRow
                                label="Aperture"
                                value={formatAperture(richMeta.cameraSettings.fNumber)!}
                              />
                            )}
                            {richMeta.cameraSettings.exposureTime && (
                              <MetaKvRow
                                label="Shutter Speed"
                                value={richMeta.cameraSettings.exposureTime}
                              />
                            )}
                            {richMeta.cameraSettings.iso !== undefined && (
                              <MetaKvRow
                                label="ISO"
                                value={`ISO ${richMeta.cameraSettings.iso}`}
                              />
                            )}
                            {richMeta.cameraSettings.exposureBias && (
                              <MetaKvRow
                                label="Exposure Bias"
                                value={richMeta.cameraSettings.exposureBias}
                              />
                            )}
                            {formatFocal(richMeta.cameraSettings.focalLength) && (
                              <MetaKvRow
                                label="Focal Length"
                                value={formatFocal(richMeta.cameraSettings.focalLength)!}
                              />
                            )}
                            {richMeta.cameraSettings.focalLength35mm && (
                              <MetaKvRow
                                label="35mm Equiv."
                                value={richMeta.cameraSettings.focalLength35mm}
                              />
                            )}
                            {richMeta.cameraSettings.meteringMode && (
                              <MetaKvRow
                                label="Metering"
                                value={richMeta.cameraSettings.meteringMode}
                              />
                            )}
                            {richMeta.cameraSettings.flash && (
                              <MetaKvRow
                                label="Flash"
                                value={richMeta.cameraSettings.flash}
                              />
                            )}
                            {richMeta.cameraSettings.whiteBalance && (
                              <MetaKvRow
                                label="White Balance"
                                value={richMeta.cameraSettings.whiteBalance}
                              />
                            )}
                            {richMeta.cameraSettings.exposureProgram && (
                              <MetaKvRow
                                label="Program"
                                value={richMeta.cameraSettings.exposureProgram}
                              />
                            )}
                            {richMeta.cameraSettings.exposureMode && (
                              <MetaKvRow
                                label="Exposure Mode"
                                value={richMeta.cameraSettings.exposureMode}
                              />
                            )}
                          </div>
                        </div>
                      )}
                      {richMeta.captureDevice &&
                        (richMeta.captureDevice.rawMake ||
                          richMeta.captureDevice.rawModel ||
                          richMeta.captureDevice.bodySerial) && (
                          <div className="lib-meta-group">
                            <strong>Raw Capture Identity</strong>
                            <div className="lib-meta-kv-table">
                              {richMeta.captureDevice.rawMake && (
                                <MetaKvRow
                                  label="Make"
                                  value={richMeta.captureDevice.rawMake}
                                />
                              )}
                              {richMeta.captureDevice.rawModel && (
                                <MetaKvRow
                                  label="Model"
                                  value={richMeta.captureDevice.rawModel}
                                />
                              )}
                              {richMeta.captureDevice.bodySerial && (
                                <MetaKvRow
                                  label="Serial"
                                  value={richMeta.captureDevice.bodySerial}
                                />
                              )}
                            </div>
                          </div>
                        )}
                      {richMeta.editingSoftware &&
                        richMeta.editingSoftware.length > 0 && (
                          <div className="lib-meta-group">
                            <strong>Processing Software</strong>
                            <div className="lib-meta-kv-table">
                              {richMeta.editingSoftware.map((sw, idx) => (
                                <MetaKvRow
                                  key={`${sw.source}-${idx}`}
                                  label={sw.source}
                                  value={sw.raw}
                                />
                              ))}
                            </div>
                          </div>
                        )}
                      {richMeta.technical &&
                        (richMeta.technical.iccProfile ||
                          richMeta.technical.colorSpace ||
                          richMeta.technical.bitsPerSample) && (
                          <div className="lib-meta-group">
                            <strong>Technical &amp; Color Profile</strong>
                            <div className="lib-meta-kv-table">
                              {richMeta.technical.iccProfile && (
                                <MetaKvRow
                                  label="ICC Profile"
                                  value={richMeta.technical.iccProfile}
                                />
                              )}
                              {richMeta.technical.colorSpace && (
                                <MetaKvRow
                                  label="Color Space"
                                  value={richMeta.technical.colorSpace}
                                />
                              )}
                              {richMeta.technical.bitsPerSample && (
                                <MetaKvRow
                                  label="Bits / Sample"
                                  value={richMeta.technical.bitsPerSample}
                                />
                              )}
                            </div>
                          </div>
                        )}
                      {richMeta.gps && (
                        <div className="lib-meta-group">
                          <strong>Location (GPS)</strong>
                          <div className="lib-meta-kv-table">
                            <MetaKvRow
                              label="Coordinates"
                              value={`${richMeta.gps.latitude.toFixed(5)}, ${richMeta.gps.longitude.toFixed(5)}`}
                            />
                            {richMeta.gps.altitudeMeters !== undefined && (
                              <MetaKvRow
                                label="Altitude"
                                value={`${richMeta.gps.altitudeMeters} m`}
                              />
                            )}
                          </div>
                        </div>
                      )}
                      {richMeta.iptc && (
                        <div className="lib-meta-group">
                          <strong>IPTC</strong>
                          <div className="lib-meta-kv-table">
                            {richMeta.iptc.title && (
                              <MetaKvRow label="Title" value={richMeta.iptc.title} />
                            )}
                            {richMeta.iptc.creator && (
                              <MetaKvRow label="Creator" value={richMeta.iptc.creator} />
                            )}
                            {richMeta.iptc.copyright && (
                              <MetaKvRow
                                label="Copyright"
                                value={richMeta.iptc.copyright}
                              />
                            )}
                            {richMeta.iptc.keywords &&
                              richMeta.iptc.keywords.length > 0 && (
                                <MetaKvRow
                                  label="Keywords"
                                  value={richMeta.iptc.keywords.join(", ")}
                                />
                              )}
                          </div>
                        </div>
                      )}
                      {richMeta.xmp && (
                        <div className="lib-meta-group">
                          <strong>XMP / Lightroom</strong>
                          <div className="lib-meta-kv-table">
                            {richMeta.xmp.creatorTool && (
                              <MetaKvRow
                                label="Creator Tool"
                                value={richMeta.xmp.creatorTool}
                              />
                            )}
                            {richMeta.xmp.processVersion && (
                              <MetaKvRow
                                label="Process Version"
                                value={richMeta.xmp.processVersion}
                              />
                            )}
                            {richMeta.xmp.cameraProfile && (
                              <MetaKvRow
                                label="Camera Profile"
                                value={richMeta.xmp.cameraProfile}
                              />
                            )}
                            {richMeta.xmp.rating !== undefined && (
                              <MetaKvRow
                                label="Rating"
                                value={`${richMeta.xmp.rating} / 5`}
                              />
                            )}
                            {richMeta.xmp.subjects &&
                              richMeta.xmp.subjects.length > 0 && (
                                <MetaKvRow
                                  label="Subjects"
                                  value={richMeta.xmp.subjects.join(", ")}
                                />
                              )}
                          </div>
                        </div>
                      )}
                    </>
                  )}
                </div>
              )}

              {inspectorTab === "provenance" && (
                <div className="lib-meta-sections lib-meta-sections--tab">
                  <div
                    className="lib-meta-status-bar"
                    style={{ justifyContent: "space-between", alignItems: "center" }}
                  >
                    <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                      {(richMeta?.extractionStatus || activePhoto.metadataStatus) && (
                        <span
                          className={`lib-meta-status-pill lib-meta-status-pill--${
                            richMeta?.extractionStatus ??
                            activePhoto.metadataStatus ??
                            "not_inspected"
                          }`}
                        >
                          {(
                            richMeta?.extractionStatus ??
                            activePhoto.metadataStatus ??
                            "not_inspected"
                          )
                            .replace("_", " ")
                            .replace(/^[a-z]/, (c) => c.toUpperCase())}
                        </span>
                      )}
                      {richMeta?.sources &&
                        richMeta.sources.map((src) => (
                          <span key={src} className="lib-meta-src-chip">
                            {src}
                          </span>
                        ))}
                    </div>
                    <Button
                      size="sm"
                      variant="secondary"
                      leadingIcon={<SparklesIcon size={12} />}
                      disabled={reextractingMeta}
                      title="Re-read EXIF, XMP, and IPTC from disk (read-only) and persist to catalog"
                      onClick={() => void handleReextractMetadata()}
                    >
                      {reextractingMeta ? "Re-extracting..." : "Re-extract Metadata"}
                    </Button>
                  </div>

                  {richMeta?.rawInfo && (
                    <div className="lib-meta-group">
                      <strong>RAW Container ({richMeta.rawInfo.format})</strong>
                      <div className="lib-meta-kv-table">
                        <MetaKvRow
                          label="Container EXIF"
                          value={
                            richMeta.rawInfo.containerExifFound
                              ? "Present"
                              : "Not found"
                          }
                        />
                        {richMeta.rawInfo.embeddedPreviewCamera && (
                          <MetaKvRow
                            label="Preview Camera"
                            value={richMeta.rawInfo.embeddedPreviewCamera}
                          />
                        )}
                      </div>
                    </div>
                  )}

                  {richMeta?.makerNotes && (
                    <div className="lib-meta-group">
                      <strong>MakerNotes</strong>
                      <div className="lib-meta-kv-table">
                        <MetaKvRow
                          label="Vendor"
                          value={richMeta.makerNotes.vendor ?? "Unknown"}
                        />
                        <MetaKvRow
                          label="Size"
                          value={`${richMeta.makerNotes.byteLength.toLocaleString()} bytes`}
                        />
                      </div>
                    </div>
                  )}

                  {richMeta?.hdr?.ultrahdr && (
                    <div className="lib-meta-group">
                      <strong>Ultra HDR (Google libultrahdr)</strong>
                      <div className="lib-meta-kv-table">
                        <MetaKvRow
                          label="Verification"
                          value="Verified gain map & metadata"
                        />
                        <MetaKvRow
                          label="Gain Map"
                          value={`${richMeta.hdr.ultrahdr.gainmapWidth} × ${richMeta.hdr.ultrahdr.gainmapHeight} px`}
                        />
                        <MetaKvRow
                          label="Max Boost"
                          value={`${richMeta.hdr.ultrahdr.maxContentBoost.toFixed(2)}× (+${richMeta.hdr.ultrahdr.maxBoostStops.toFixed(2)} EV)`}
                        />
                        <MetaKvRow
                          label="Peak Luminance"
                          value={`${Math.round(richMeta.hdr.ultrahdr.peakLuminanceNits).toLocaleString()} nits`}
                        />
                        <MetaKvRow
                          label="HDR Capacity"
                          value={`${richMeta.hdr.ultrahdr.hdrCapacityMin.toFixed(2)}× – ${richMeta.hdr.ultrahdr.hdrCapacityMax.toFixed(2)}×`}
                        />
                        <MetaKvRow
                          label="Gamma"
                          value={richMeta.hdr.ultrahdr.gamma.toFixed(2)}
                        />
                        <MetaKvRow
                          label="Color Gamut"
                          value={
                            richMeta.hdr.ultrahdr.useBaseColorGamut
                              ? "Base image gamut"
                              : "Alternate gamut"
                          }
                        />
                      </div>
                    </div>
                  )}

                  {richMeta?.hdr &&
                    richMeta.hdr.evidence &&
                    richMeta.hdr.evidence.length > 0 && (
                      <div className="lib-meta-group">
                        <strong>HDR Evidence</strong>
                        <div className="lib-meta-kv-table">
                          {richMeta.hdr.evidence.map((ev, idx) => (
                            <MetaKvRow
                              key={`${ev.source}-${idx}`}
                              label={ev.source}
                              value={ev.indicator}
                            />
                          ))}
                        </div>
                      </div>
                    )}

                  {richMeta?.provenance && richMeta.provenance.length > 0 ? (
                    <div className="lib-meta-group">
                      <strong>Source Provenance</strong>
                      <div className="lib-prov-list">
                        {richMeta.provenance.map((p) => {
                          const stateMeta = formatProvenanceState(p.state);
                          const showRawDiff =
                            p.rawValue &&
                            p.rawValue.trim() !== "" &&
                            p.rawValue.trim() !== p.selectedValue.trim();
                          return (
                            <div
                              key={p.field}
                              className="lib-prov-item"
                              title={p.resolutionReason || undefined}
                            >
                              <div className="lib-prov-head">
                                <span className="lib-prov-field">
                                  {formatProvenanceFieldLabel(p.field)}
                                </span>
                                <span
                                  className={`lib-prov-badge lib-prov-badge--${stateMeta.tone}`}
                                >
                                  {stateMeta.label}
                                </span>
                              </div>
                              <div className="lib-prov-value">
                                {p.selectedValue}
                              </div>
                              <div className="lib-prov-meta">
                                <span className="lib-prov-source">
                                  {p.source}
                                  {p.rawFieldName ? ` · ${p.rawFieldName}` : ""}
                                </span>
                                {showRawDiff && (
                                  <span className="lib-prov-raw">
                                    Raw: {p.rawValue}
                                  </span>
                                )}
                              </div>
                              {p.alternates && p.alternates.length > 0 && (
                                <div className="lib-prov-alts">
                                  Alt:{" "}
                                  {p.alternates
                                    .map(
                                      (a) =>
                                        `${a.source}${a.fieldName ? `/${a.fieldName}` : ""}: ${a.value}`,
                                    )
                                    .join(" · ")}
                                </div>
                              )}
                            </div>
                          );
                        })}
                      </div>
                    </div>
                  ) : (
                    !richMeta?.rawInfo &&
                    !richMeta?.makerNotes && (
                      <div className="lib-insp-empty">
                        No provenance records available for this photo.
                      </div>
                    )
                  )}
                </div>
              )}
              </div>
            </div>
          </Surface>
        )}
      </div>

      {lightboxOpen && activePhoto && (() => {
        const activeIdx = photos.findIndex((p) => p.id === activePhoto.id);
        const stripStart = Math.max(0, activeIdx - 7);
        const stripEnd = Math.min(photos.length, stripStart + 15);
        const filmstripItems = photos.slice(stripStart, stripEnd);

        return (
          <div
            className="lib-lightbox-backdrop"
            role="dialog"
            aria-modal="true"
            aria-label={`Viewing ${activePhoto.fileName}`}
          >
            {/* Dark-Glass Top Bar */}
            <header className="lib-lightbox-topbar">
              <div className="lib-lightbox-title-group">
                {activeIdx >= 0 && (
                  <span className="lib-lb-counter">
                    {activeIdx + 1} / {photos.length}
                  </span>
                )}
                <div className="lib-lightbox-title">
                  <div className="lib-lb-name-row">
                    <strong title={activePhoto.fileName}>
                      {activePhoto.fileName}
                    </strong>
                    <span className="lib-lb-fmt">{activePhoto.formatGroup}</span>
                  </div>
                  <span>
                    {formatPhotoDate(activePhoto)} ·{" "}
                    {formatBytes(activePhoto.sizeBytes)}
                    {activePhoto.width && activePhoto.height
                      ? ` · ${activePhoto.width.toLocaleString()} × ${activePhoto.height.toLocaleString()}`
                      : ""}
                    {activePhoto.camera ? ` · ${activePhoto.camera}` : ""}
                  </span>
                </div>
              </div>

              <div className="lib-lightbox-controls">
                <button
                  type="button"
                  className={`lib-lb-btn${activePhoto.favorite ? " is-fav" : ""}`}
                  onClick={() => void handleToggleFavorite(activePhoto.id)}
                  aria-label={
                    activePhoto.favorite
                      ? "Remove from favorites"
                      : "Add to favorites"
                  }
                  title="Toggle Favorite (F)"
                >
                  <StarIcon size={14} filled={activePhoto.favorite} />
                  <span>{activePhoto.favorite ? "Favorited" : "Favorite"}</span>
                </button>

                <button
                  type="button"
                  className={`lib-lb-btn${lightboxInfoOpen ? " is-active" : ""}`}
                  aria-pressed={lightboxInfoOpen}
                  onClick={() => setLightboxInfoOpen((prev) => !prev)}
                  title="Toggle Photo Details (I)"
                >
                  <InfoIcon size={14} />
                  <span>Details</span>
                </button>

                <div className="lib-lb-zoom-pill" role="group" aria-label="Zoom controls">
                  <button
                    type="button"
                    className="lib-lb-zoom-btn"
                    onClick={() =>
                      setZoom((z) => Math.max(0.5, +(z - 0.25).toFixed(2)))
                    }
                    aria-label="Zoom out"
                    title="Zoom out (-)"
                  >
                    −
                  </button>
                  <button
                    type="button"
                    className="lib-lb-zoom-val"
                    onClick={() => setZoom(1)}
                    title="Reset zoom (0)"
                  >
                    {Math.round(zoom * 100)}%
                  </button>
                  <button
                    type="button"
                    className="lib-lb-zoom-btn"
                    onClick={() =>
                      setZoom((z) => Math.min(4, +(z + 0.25).toFixed(2)))
                    }
                    aria-label="Zoom in"
                    title="Zoom in (+)"
                  >
                    +
                  </button>
                </div>

                <button
                  type="button"
                  className="lib-lb-btn"
                  onClick={() => void handleReveal(activePhoto.path)}
                  title="Show in Windows Explorer"
                >
                  <FoldersIcon size={14} />
                  <span>Explorer</span>
                </button>

                <button
                  type="button"
                  className="lib-lb-close"
                  onClick={() => {
                    setLightboxOpen(false);
                    setZoom(1);
                  }}
                  aria-label="Close viewer (Esc)"
                  title="Close (Esc)"
                >
                  <CloseIcon size={16} />
                </button>
              </div>
            </header>

            {/* Main Stage + Optional Dark-Glass Details Drawer */}
            <div className="lib-lightbox-body">
              <div
                className="lib-lightbox-stage"
                onWheel={(e) => {
                  e.preventDefault();
                  const delta = e.deltaY < 0 ? 0.25 : -0.25;
                  setZoom((z) =>
                    Math.max(0.5, Math.min(4, +(z + delta).toFixed(2))),
                  );
                }}
                onMouseMove={(e) => {
                  if (!panDragRef.current) return;
                  const dx = e.clientX - panDragRef.current.startX;
                  const dy = e.clientY - panDragRef.current.startY;
                  setPan({
                    x: panDragRef.current.originX + dx,
                    y: panDragRef.current.originY + dy,
                  });
                }}
                onMouseUp={() => {
                  panDragRef.current = null;
                  setIsPanning(false);
                }}
                onMouseLeave={() => {
                  panDragRef.current = null;
                  setIsPanning(false);
                }}
              >
                {photos.length > 1 && (
                  <button
                    type="button"
                    className="lib-lightbox-nav lib-lightbox-nav--prev"
                    onClick={() => stepActivePhoto(-1)}
                    aria-label="Previous photo"
                    title="Previous (←)"
                  >
                    ‹
                  </button>
                )}

                {lightboxImgError ? (
                  <div className="lib-lb-error-card" role="status">
                    <PhotoLibraryIcon size={32} />
                    <strong>
                      Preview unavailable for this {activePhoto.extension} file
                    </strong>
                    <p>
                      This image could not be decoded for full-size preview. You
                      can open it directly in Windows File Explorer.
                    </p>
                    <Button
                      size="sm"
                      variant="primary"
                      leadingIcon={<FoldersIcon size={13} />}
                      onClick={() => void handleReveal(activePhoto.path)}
                    >
                      Show in File Explorer
                    </Button>
                  </div>
                ) : (
                  <img
                    src={photoFullUrl(activePhoto.id)}
                    alt={activePhoto.fileName}
                    draggable={false}
                    className={`lib-lightbox-img${isPanning ? " is-panning" : ""}`}
                    style={{
                      transform: `translate3d(${pan.x}px, ${pan.y}px, 0) scale(${zoom})`,
                      cursor:
                        zoom > 1
                          ? isPanning
                            ? "grabbing"
                            : "grab"
                          : "zoom-in",
                    }}
                    onMouseDown={(e) => {
                      if (zoom <= 1) return;
                      e.preventDefault();
                      setIsPanning(true);
                      panDragRef.current = {
                        startX: e.clientX,
                        startY: e.clientY,
                        originX: pan.x,
                        originY: pan.y,
                      };
                    }}
                    onDoubleClick={() => {
                      setZoom((z) => (z === 1 ? 2 : 1));
                      setPan({ x: 0, y: 0 });
                    }}
                    onError={() => setLightboxImgError(true)}
                  />
                )}

                {zoom !== 1 && (
                  <button
                    type="button"
                    className="lib-lb-reset-zoom"
                    onClick={() => {
                      setZoom(1);
                      setPan({ x: 0, y: 0 });
                    }}
                  >
                    {Math.round(zoom * 100)}% · Reset to Fit
                  </button>
                )}

                {photos.length > 1 && (
                  <button
                    type="button"
                    className="lib-lightbox-nav lib-lightbox-nav--next"
                    onClick={() => stepActivePhoto(1)}
                    aria-label="Next photo"
                    title="Next (→)"
                  >
                    ›
                  </button>
                )}
              </div>

              {lightboxInfoOpen && (
                <aside
                  className="lib-lb-drawer"
                  aria-label="Full-size photo details"
                >
                  <div className="lib-lb-drawer-head">
                    <h3>Photo Details</h3>
                    <button
                      type="button"
                      className="lib-lb-drawer-close"
                      onClick={() => setLightboxInfoOpen(false)}
                      aria-label="Close details panel"
                    >
                      <CloseIcon size={14} />
                    </button>
                  </div>

                  {richMeta?.cameraSettings &&
                    (richMeta.cameraSettings.exposureTime ||
                      richMeta.cameraSettings.fNumber ||
                      richMeta.cameraSettings.iso !== undefined ||
                      richMeta.cameraSettings.focalLength) && (
                      <div className="lib-lb-exp-grid">
                        {richMeta.cameraSettings.exposureTime && (
                          <div className="lib-lb-exp-pill">
                            <span>Shutter</span>
                            <strong>{richMeta.cameraSettings.exposureTime}</strong>
                          </div>
                        )}
                        {formatAperture(richMeta.cameraSettings.fNumber) && (
                          <div className="lib-lb-exp-pill">
                            <span>Aperture</span>
                            <strong>
                              {formatAperture(richMeta.cameraSettings.fNumber)}
                            </strong>
                          </div>
                        )}
                        {richMeta.cameraSettings.iso !== undefined && (
                          <div className="lib-lb-exp-pill">
                            <span>ISO</span>
                            <strong>{richMeta.cameraSettings.iso}</strong>
                          </div>
                        )}
                        {formatFocal(richMeta.cameraSettings.focalLength) && (
                          <div className="lib-lb-exp-pill">
                            <span>Focal</span>
                            <strong>
                              {formatFocal(richMeta.cameraSettings.focalLength)}
                            </strong>
                          </div>
                        )}
                      </div>
                    )}

                  <dl className="lib-lb-kv">
                    <div>
                      <dt>Captured</dt>
                      <dd>{formatPhotoDate(activePhoto)}</dd>
                    </div>
                    <div>
                      <dt>Camera</dt>
                      <dd>
                        {richMeta?.captureDevice?.displayName ??
                          activePhoto.camera ??
                          "Unknown Device"}
                      </dd>
                    </div>
                    {(richMeta?.lensInfo?.model || activePhoto.lens) && (
                      <div>
                        <dt>Lens</dt>
                        <dd>{richMeta?.lensInfo?.model ?? activePhoto.lens}</dd>
                      </div>
                    )}
                    <div>
                      <dt>Resolution</dt>
                      <dd>
                        {activePhoto.width && activePhoto.height
                          ? `${activePhoto.width.toLocaleString()} × ${activePhoto.height.toLocaleString()}`
                          : "—"}
                      </dd>
                    </div>
                    <div>
                      <dt>File Size</dt>
                      <dd>
                        {formatBytes(activePhoto.sizeBytes)} ·{" "}
                        {activePhoto.extension}
                      </dd>
                    </div>
                    <div>
                      <dt>Folder</dt>
                      <dd title={activePhoto.folderPath}>
                        {activePhoto.folderName}
                      </dd>
                    </div>
                    {(activePhoto.editingSoftware ||
                      (richMeta?.editingSoftware &&
                        richMeta.editingSoftware.length > 0)) && (
                      <div>
                        <dt>Software</dt>
                        <dd>
                          {activePhoto.editingSoftware ??
                            richMeta?.editingSoftware?.[0]?.normalized}
                        </dd>
                      </div>
                    )}
                  </dl>

                  <div className="lib-lb-path-box">
                    <div className="lib-lb-path-head">
                      <span>File Location</span>
                      <button
                        type="button"
                        className="lib-lb-copy-btn"
                        onClick={() => {
                          void navigator.clipboard
                            .writeText(activePhoto.path)
                            .then(() =>
                              setActionNotice("Copied photo path to clipboard."),
                            )
                            .catch(() => {});
                        }}
                      >
                        <CopyIcon size={11} /> Copy
                      </button>
                    </div>
                    <code>{activePhoto.path}</code>
                  </div>
                </aside>
              )}
            </div>

            {/* Bottom Filmstrip */}
            {filmstripItems.length > 1 && (
              <div className="lib-lb-filmstrip" aria-label="Nearby photos">
                {filmstripItems.map((item) => {
                  const isCurrent = item.id === activePhoto.id;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      className={`lib-lb-strip-item${isCurrent ? " is-current" : ""}`}
                      onClick={() => {
                        setActivePhotoId(item.id);
                        setZoom(1);
                      }}
                      title={item.fileName}
                      aria-label={`View ${item.fileName}`}
                      aria-current={isCurrent ? "true" : undefined}
                    >
                      <PhotoThumb
                        photoId={item.id}
                        fileName={item.fileName}
                        extension={item.extension}
                        className="lib-lb-strip-img"
                      />
                    </button>
                  );
                })}
              </div>
            )}
          </div>
        );
      })()}

      <Dialog
        open={renameDialogOpen && singleSelectedPhoto !== null}
        title="Rename Photo"
        description="Rename this photo file on disk and update your catalog."
        onClose={() => {
          if (!crudBusy) setRenameDialogOpen(false);
        }}
        footer={
          <>
            <Button
              variant="secondary"
              disabled={crudBusy}
              onClick={() => setRenameDialogOpen(false)}
            >
              Cancel
            </Button>
            <Button
              variant="primary"
              disabled={crudBusy || renameDraft.trim().length === 0}
              onClick={() => void handleConfirmRename()}
            >
              {crudBusy ? "Renaming..." : "Save Name"}
            </Button>
          </>
        }
      >
        {singleSelectedPhoto && (
          <div className="lib-crud-dialog-body">
            <label className="lib-crud-label" htmlFor="rename-photo-input">
              New file name
            </label>
            <input
              id="rename-photo-input"
              type="text"
              className="lib-crud-input"
              value={renameDraft}
              onChange={(e) => setRenameDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.key === "Enter" && renameDraft.trim().length > 0 && !crudBusy) {
                  void handleConfirmRename();
                }
              }}
              autoFocus
            />
            <p className="lib-crud-hint">
              Current path: <code>{singleSelectedPhoto.path}</code>
            </p>
          </div>
        )}
      </Dialog>

      <Dialog
        open={deleteDialogOpen && selectedIds.length > 0}
        title={`Delete ${selectedIds.length} ${selectedIds.length === 1 ? "Photo" : "Photos"}`}
        description="Choose whether to remove only from Photo Discovery or also move the files to the Windows Recycle Bin."
        onClose={() => {
          if (!crudBusy) setDeleteDialogOpen(false);
        }}
        footer={
          <>
            <Button
              variant="secondary"
              disabled={crudBusy}
              onClick={() => setDeleteDialogOpen(false)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              leadingIcon={<TrashIcon size={14} />}
              disabled={crudBusy}
              onClick={() => void handleConfirmDelete()}
            >
              {crudBusy
                ? "Deleting..."
                : deleteMode === "disk"
                  ? "Delete from App & Disk"
                  : "Remove from App Only"}
            </Button>
          </>
        }
      >
        <div className="lib-crud-dialog-body">
          <p className="lib-crud-summary">
            <strong>{selectedIds.length}</strong>{" "}
            {selectedIds.length === 1 ? "photo" : "photos"} selected ·{" "}
            <strong>{formatBytes(selectedTotalBytes)}</strong> total
          </p>
          {singleSelectedPhoto && (
            <p className="lib-crud-hint">
              <code>{singleSelectedPhoto.path}</code>
            </p>
          )}

          <div className="delete-mode-options" role="radiogroup" aria-label="Delete mode">
            <label
              className={`delete-mode-card${deleteMode === "app" ? " is-selected" : ""}`}
            >
              <input
                type="radio"
                name="lib-delete-mode"
                value="app"
                checked={deleteMode === "app"}
                onChange={() => setDeleteMode("app")}
              />
              <div className="delete-mode-copy">
                <strong>Remove from App Only</strong>
                <span>
                  Removes from Photo Discovery&apos;s library. Original files stay
                  untouched on your drive.
                </span>
              </div>
            </label>

            <label
              className={`delete-mode-card${deleteMode === "disk" ? " is-selected" : ""}`}
            >
              <input
                type="radio"
                name="lib-delete-mode"
                value="disk"
                checked={deleteMode === "disk"}
                onChange={() => setDeleteMode("disk")}
              />
              <div className="delete-mode-copy">
                <strong>Delete from App &amp; Disk (Recycle Bin)</strong>
                <span>
                  Moves files to the Windows Recycle Bin (recoverable anytime) and
                  removes them from the app.
                </span>
              </div>
            </label>
          </div>
        </div>
      </Dialog>

      <Dialog
        open={removeAllDialogOpen && total > 0}
        title={`Remove All ${total.toLocaleString()} ${total === 1 ? "Image" : "Images"} from App?`}
        description="This removes all matching images from Photo Discovery's catalog only. Your original image files on disk will stay completely untouched."
        onClose={() => {
          if (!crudBusy) setRemoveAllDialogOpen(false);
        }}
        footer={
          <>
            <Button
              variant="secondary"
              disabled={crudBusy}
              onClick={() => setRemoveAllDialogOpen(false)}
            >
              Cancel
            </Button>
            <Button
              variant="danger"
              leadingIcon={<TrashIcon size={14} />}
              disabled={crudBusy}
              onClick={() => void handleConfirmRemoveAll()}
            >
              {crudBusy
                ? "Removing..."
                : `Remove All ${total.toLocaleString()} Images`}
            </Button>
          </>
        }
      >
        <div className="lib-crud-dialog-body">
          <p className="lib-crud-summary">
            Scope:{" "}
            <strong>
              {activeMetaFilter
                ? activeMetaFilter.label
                : filter === "all"
                  ? "All Photos"
                  : filter === "favorites"
                    ? "Favorites"
                    : filter === "duplicates"
                      ? "Duplicates"
                      : `${filter} Photos`}
              {query.trim() ? ` matching "${query.trim()}"` : ""}
            </strong>{" "}
            ({total.toLocaleString()} {total === 1 ? "image" : "images"})
          </p>
          <p className="lib-crud-hint">
            No files will be deleted from your folders or drives. You can re-scan
            anytime to bring them back.
          </p>
        </div>
      </Dialog>

      <ExportReportModal
        open={exportModalOpen}
        onClose={() => setExportModalOpen(false)}
        currentViewContext={{
          query: query || undefined,
          filter,
          metaFilter: activeMetaFilter,
          label: `${
            activeMetaFilter
              ? activeMetaFilter.label
              : filter === "all"
                ? "All Photos"
                : filter === "favorites"
                  ? "Favorites"
                  : filter === "duplicates"
                    ? "Duplicates"
                    : `${filter} Photos`
          }${query.trim() ? ` · "${query.trim()}"` : ""} (${total.toLocaleString()} photos)`,
        }}
      />
    </div>
  );
}

export const PhotoLibraryPage = memo(PhotoLibraryPageInner);
