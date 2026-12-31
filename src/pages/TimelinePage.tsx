import { memo, useCallback, useEffect, useMemo, useState } from "react";
import {
  EMPTY_TIMELINE_OVERVIEW,
  formatAppError,
  formatBytes,
  getTimelineBuckets,
  listPhotos,
} from "../api/tauri";
import type {
  LibraryMetadataFilter,
  NavSection,
  PhotoItem,
  TimelineMonthBucket,
  TimelineOverviewResponse,
} from "../types";
import {
  ArrowRightIcon,
  CalendarIcon,
  CameraIcon,
  CloseIcon,
  PhotoLibraryIcon,
  RefreshIcon,
  ScanCenterIcon,
  SparklesIcon,
  StarIcon,
} from "../components/Icons";
import {
  Button,
  EmptyState,
  NoticeBanner,
  PhotoThumb,
  StatusBadge,
  Surface,
} from "../components/ui";
import "./timeline.css";

export interface TimelinePageProps {
  refreshKey?: number;
  onOpenMetadataFilter: (filter: LibraryMetadataFilter) => void;
  onOpenPhoto: (photoId: number) => void;
  onOpenScanPopup: () => void;
  onNavigate: (section: NavSection) => void;
}

const MONTH_NAMES = [
  "January",
  "February",
  "March",
  "April",
  "May",
  "June",
  "July",
  "August",
  "September",
  "October",
  "November",
  "December",
];

const SHORT_MONTHS = [
  "Jan",
  "Feb",
  "Mar",
  "Apr",
  "May",
  "Jun",
  "Jul",
  "Aug",
  "Sep",
  "Oct",
  "Nov",
  "Dec",
];

const PAGE_SIZE = 60;
const MULTI_BUCKET_STEP = 40;

function monthLabel(month: number): string {
  return MONTH_NAMES[Math.max(0, Math.min(11, month - 1))] ?? `Month ${month}`;
}

function shortMonthLabel(month: number): string {
  return SHORT_MONTHS[Math.max(0, Math.min(11, month - 1))] ?? `M${month}`;
}

interface DayGroup {
  key: string;
  fullLabel: string;
  totalBytes: number;
  items: PhotoItem[];
}

function groupPhotosByDay(items: PhotoItem[]): DayGroup[] {
  const groups: DayGroup[] = [];
  const indexByKey = new Map<string, number>();

  for (const photo of items) {
    const ts = photo.takenAt ?? photo.modifiedAt;
    let key = "undated";
    let fullLabel = "Undated Photos";

    if (ts) {
      const d = new Date(ts * 1000);
      const y = d.getFullYear();
      const m = d.getMonth() + 1;
      const day = d.getDate();
      key = `${y}-${String(m).padStart(2, "0")}-${String(day).padStart(2, "0")}`;
      fullLabel = d.toLocaleDateString(undefined, {
        weekday: "long",
        month: "long",
        day: "numeric",
        year: "numeric",
      });
    }

    const existingIdx = indexByKey.get(key);
    if (existingIdx !== undefined) {
      groups[existingIdx].items.push(photo);
      groups[existingIdx].totalBytes += photo.sizeBytes;
    } else {
      indexByKey.set(key, groups.length);
      groups.push({
        key,
        fullLabel,
        totalBytes: photo.sizeBytes,
        items: [photo],
      });
    }
  }

  return groups;
}

function TimelinePageInner({
  refreshKey = 0,
  onOpenMetadataFilter,
  onOpenPhoto,
  onOpenScanPopup,
  onNavigate,
}: TimelinePageProps) {
  const [data, setData] = useState<TimelineOverviewResponse>(
    EMPTY_TIMELINE_OVERVIEW,
  );
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  // Multi-select Year & Month filters (empty array = All)
  const [selectedYears, setSelectedYears] = useState<number[]>([]);
  const [selectedMonths, setSelectedMonths] = useState<number[]>([]);
  const [initializedDefault, setInitializedDefault] = useState(false);

  // Photo stream state
  const [photos, setPhotos] = useState<PhotoItem[]>([]);
  const [total, setTotal] = useState(0);
  const [hasMore, setHasMore] = useState(false);
  const [cursor, setCursor] = useState<string | null>(null);
  const [multiLimit, setMultiLimit] = useState(MULTI_BUCKET_STEP);
  const [loadingPhotos, setLoadingPhotos] = useState(false);
  const [sort, setSort] = useState<"date-desc" | "date-asc">("date-desc");
  const [favoritesOnly, setFavoritesOnly] = useState(false);

  const loadTimeline = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const now = new Date();
      const res = await getTimelineBuckets(now.getMonth() + 1, now.getDate());
      setData(res);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadTimeline();
  }, [loadTimeline, refreshKey]);

  // Default to the newest year on first load so the user sees recent photos immediately
  useEffect(() => {
    if (data.years.length === 0) {
      setSelectedYears([]);
      setSelectedMonths([]);
      return;
    }
    if (!initializedDefault) {
      setSelectedYears([data.years[0].year]);
      setInitializedDefault(true);
    } else {
      // Prune any year that no longer exists after a rescan/delete
      setSelectedYears((prev) =>
        prev.filter((yr) => data.years.some((y) => y.year === yr)),
      );
    }
  }, [data.years, initializedDefault]);

  // Years currently in scope (all years if none explicitly selected)
  const activeYearBuckets = useMemo(() => {
    if (selectedYears.length === 0) return data.years;
    const set = new Set(selectedYears);
    return data.years.filter((y) => set.has(y.year));
  }, [data.years, selectedYears]);

  // Aggregate available calendar months (1..12) across the currently selected year(s)
  const availableMonths = useMemo(() => {
    const byMonth = new Map<number, { month: number; count: number; totalBytes: number }>();
    for (const y of activeYearBuckets) {
      for (const m of y.months) {
        const cur = byMonth.get(m.month) ?? {
          month: m.month,
          count: 0,
          totalBytes: 0,
        };
        cur.count += m.count;
        cur.totalBytes += m.totalBytes;
        byMonth.set(m.month, cur);
      }
    }
    // Sort chronologically (Jan -> Dec) so multi-selecting months is effortless
    return Array.from(byMonth.values()).sort((a, b) => a.month - b.month);
  }, [activeYearBuckets]);

  // Prune selected months that don't exist in the newly chosen year(s)
  useEffect(() => {
    if (selectedMonths.length === 0) return;
    const valid = new Set(availableMonths.map((m) => m.month));
    setSelectedMonths((prev) => {
      const next = prev.filter((m) => valid.has(m));
      return next.length === prev.length ? prev : next;
    });
  }, [availableMonths, selectedMonths.length]);

  // Exact (year, month) buckets matching the user's multi-select filters
  const matchedBuckets = useMemo<TimelineMonthBucket[]>(() => {
    const monthSet =
      selectedMonths.length > 0 ? new Set(selectedMonths) : null;
    const out: TimelineMonthBucket[] = [];
    for (const y of activeYearBuckets) {
      for (const m of y.months) {
        if (!monthSet || monthSet.has(m.month)) {
          out.push(m);
        }
      }
    }
    return out;
  }, [activeYearBuckets, selectedMonths]);

  // Summary metadata & query mode (single contiguous range vs multi-bucket union)
  const activeSelection = useMemo(() => {
    if (matchedBuckets.length === 0) return null;

    const totalCount = matchedBuckets.reduce((sum, b) => sum + b.count, 0);
    const totalBytes = matchedBuckets.reduce((sum, b) => sum + b.totalBytes, 0);
    const minStartTs = Math.min(...matchedBuckets.map((b) => b.startTs));
    const maxEndTs = Math.max(...matchedBuckets.map((b) => b.endTs));

    const sortedSelectedYears = [...selectedYears].sort((a, b) => b - a);
    const sortedSelectedMonths = [...selectedMonths].sort((a, b) => a - b);

    const yearsText =
      sortedSelectedYears.length === 0
        ? "All Years"
        : sortedSelectedYears.length <= 3
          ? sortedSelectedYears.join(", ")
          : `${sortedSelectedYears.slice(0, 3).join(", ")} +${sortedSelectedYears.length - 3}`;

    const monthsText =
      sortedSelectedMonths.length === 0
        ? null
        : sortedSelectedMonths.length === 1
          ? monthLabel(sortedSelectedMonths[0])
          : sortedSelectedMonths.length <= 4
            ? sortedSelectedMonths.map(shortMonthLabel).join(", ")
            : `${sortedSelectedMonths.slice(0, 4).map(shortMonthLabel).join(", ")} +${sortedSelectedMonths.length - 4}`;

    const title = monthsText
      ? `${monthsText} · ${yearsText}`
      : yearsText;

    // Single contiguous query when:
    // - 1 specific month bucket, OR
    // - 1 specific year with All Months, OR
    // - All Years with All Months
    let singleRange: { startTs: number; endTs: number; filterLabel: string } | null =
      null;
    if (matchedBuckets.length === 1) {
      const b = matchedBuckets[0];
      const lbl = `${monthLabel(b.month)} ${b.year}`;
      singleRange = {
        startTs: b.startTs,
        endTs: b.endTs,
        filterLabel: `Date: ${lbl}`,
      };
    } else if (selectedMonths.length === 0 && selectedYears.length === 1) {
      const y = activeYearBuckets[0];
      if (y) {
        singleRange = {
          startTs: y.startTs,
          endTs: y.endTs,
          filterLabel: `Year: ${y.year}`,
        };
      }
    } else if (selectedMonths.length === 0 && selectedYears.length === 0) {
      singleRange = {
        startTs: minStartTs,
        endTs: maxEndTs,
        filterLabel: "Timeline: All Years",
      };
    }

    return {
      title,
      totalCount,
      totalBytes,
      minStartTs,
      maxEndTs,
      singleRange,
    };
  }, [activeYearBuckets, matchedBuckets, selectedMonths, selectedYears]);

  const bucketKey = useMemo(
    () =>
      matchedBuckets
        .map((b) => `${b.year}-${b.month}`)
        .join(","),
    [matchedBuckets],
  );

  // Reset multi-bucket limit when filter changes
  useEffect(() => {
    setMultiLimit(MULTI_BUCKET_STEP);
  }, [bucketKey, favoritesOnly, sort]);

  const loadPhotosForSelection = useCallback(
    async (append: boolean, nextCur: string | null = null, nextMultiLimit = multiLimit) => {
      if (!activeSelection || matchedBuckets.length === 0) {
        setPhotos([]);
        setTotal(0);
        setHasMore(false);
        setCursor(null);
        return;
      }

      setLoadingPhotos(true);
      try {
        if (activeSelection.singleRange) {
          const res = await listPhotos({
            dateFrom: activeSelection.singleRange.startTs,
            dateTo: activeSelection.singleRange.endTs,
            filter: favoritesOnly ? "favorites" : "all",
            sort,
            limit: PAGE_SIZE,
            offset: 0,
            cursor: append ? nextCur : null,
            includeCounts: false,
          });
          setPhotos((prev) => {
            if (!append) return res.items;
            const seen = new Set(prev.map((p) => p.id));
            return [...prev, ...res.items.filter((p) => !seen.has(p.id))];
          });
          if (!append) {
            setTotal(res.total);
          }
          setHasMore(res.hasMore);
          setCursor(res.nextCursor ?? null);
        } else {
          // Multi-select non-contiguous years/months: query each matching bucket in parallel
          const responses = await Promise.all(
            matchedBuckets.map((b) =>
              listPhotos({
                dateFrom: b.startTs,
                dateTo: b.endTs,
                filter: favoritesOnly ? "favorites" : "all",
                sort,
                limit: nextMultiLimit,
                offset: 0,
                cursor: null,
                includeCounts: false,
              }),
            ),
          );

          const byId = new Map<number, PhotoItem>();
          let combinedTotal = 0;
          let anyHasMore = false;
          for (const res of responses) {
            combinedTotal += res.total;
            if (res.hasMore) anyHasMore = true;
            for (const item of res.items) {
              byId.set(item.id, item);
            }
          }

          const merged = Array.from(byId.values()).sort((a, b) => {
            const ta = a.takenAt ?? a.modifiedAt ?? 0;
            const tb = b.takenAt ?? b.modifiedAt ?? 0;
            return sort === "date-desc" ? tb - ta : ta - tb;
          });

          setPhotos(merged);
          setTotal(combinedTotal);
          setHasMore(anyHasMore);
          setCursor(null);
        }
      } catch {
        if (!append) {
          setPhotos([]);
          setTotal(0);
          setHasMore(false);
          setCursor(null);
        }
      } finally {
        setLoadingPhotos(false);
      }
    },
    [activeSelection, favoritesOnly, matchedBuckets, multiLimit, sort],
  );

  useEffect(() => {
    void loadPhotosForSelection(false, null, MULTI_BUCKET_STEP);
  }, [bucketKey, favoritesOnly, sort, refreshKey]);

  const yearSpanLabel = useMemo(() => {
    if (data.years.length === 0) return "No dated photos";
    const newest = data.years[0].year;
    const oldest = data.years[data.years.length - 1].year;
    return newest === oldest ? `${newest}` : `${oldest} – ${newest}`;
  }, [data.years]);

  const dayGroups = useMemo(() => groupPhotosByDay(photos), [photos]);

  const toggleYear = (year: number) => {
    setSelectedYears((prev) =>
      prev.includes(year) ? prev.filter((y) => y !== year) : [...prev, year],
    );
  };

  const toggleMonth = (month: number) => {
    setSelectedMonths((prev) =>
      prev.includes(month) ? prev.filter((m) => m !== month) : [...prev, month],
    );
  };

  const handleClearFilters = () => {
    setSelectedYears([]);
    setSelectedMonths([]);
    setFavoritesOnly(false);
  };

  const handleOpenInLibrary = () => {
    if (!activeSelection) return;
    if (activeSelection.singleRange) {
      onOpenMetadataFilter({
        dateFrom: activeSelection.singleRange.startTs,
        dateTo: activeSelection.singleRange.endTs,
        label: activeSelection.singleRange.filterLabel,
      });
    } else {
      onOpenMetadataFilter({
        dateFrom: activeSelection.minStartTs,
        dateTo: activeSelection.maxEndTs,
        label: `Date: ${activeSelection.title}`,
      });
    }
  };

  const hasCustomFilter =
    selectedYears.length > 0 || selectedMonths.length > 0 || favoritesOnly;

  const activeYearsTotalCount = useMemo(
    () => activeYearBuckets.reduce((sum, y) => sum + y.count, 0),
    [activeYearBuckets],
  );

  return (
    <div className="tl-page">
      {/* Clean Page Header */}
      <header className="tl-header">
        <div>
          <div className="tl-title-row">
            <h1>Timeline</h1>
            <StatusBadge tone="accent">{yearSpanLabel}</StatusBadge>
          </div>
          <p className="tl-subtitle">
            {data.totalPhotos > 0
              ? `${data.totalPhotos.toLocaleString()} photos · ${formatBytes(data.totalBytes)} across ${data.years.length} ${data.years.length === 1 ? "year" : "years"} · Click multiple years or months to combine them`
              : "Browse your photos chronologically by year and month."}
          </p>
        </div>

        <div className="tl-header-actions">
          <Button
            variant="secondary"
            size="sm"
            leadingIcon={<RefreshIcon size={14} />}
            onClick={() => void loadTimeline()}
            disabled={loading}
          >
            Refresh
          </Button>
          <Button
            variant="secondary"
            size="sm"
            leadingIcon={<PhotoLibraryIcon size={14} />}
            onClick={() => onNavigate("library")}
          >
            Photo Library
          </Button>
        </div>
      </header>

      {error && (
        <NoticeBanner
          tone="danger"
          title="Could not load timeline"
          message={error}
          onDismiss={() => setError(null)}
        />
      )}

      {loading && data.totalPhotos === 0 ? (
        <Surface padding="lg" className="tl-state-card">
          <CalendarIcon size={24} />
          <p>Building your photo timeline...</p>
        </Surface>
      ) : data.totalPhotos === 0 ? (
        <Surface padding="xl">
          <EmptyState
            icon={<CalendarIcon size={28} />}
            title="No dated photos yet"
            description="Scan a folder or drive to organize your photos by year, month, and day."
            actions={
              <Button
                variant="primary"
                leadingIcon={<ScanCenterIcon size={15} />}
                onClick={onOpenScanPopup}
              >
                Scan Photos
              </Button>
            }
          />
        </Surface>
      ) : (
        <>
          {/* Optional On This Day Memories */}
          {data.onThisDay.length > 0 && (
            <Surface
              padding="sm"
              className="tl-otd-card"
              aria-label="On This Day"
            >
              <div className="tl-otd-head">
                <div className="tl-otd-title">
                  <SparklesIcon size={15} />
                  <h2>On This Day</h2>
                  <span>
                    {new Date().toLocaleDateString(undefined, {
                      month: "long",
                      day: "numeric",
                    })}
                  </span>
                </div>
                <StatusBadge tone="accent">
                  {data.onThisDay.length}{" "}
                  {data.onThisDay.length === 1 ? "memory" : "memories"}
                </StatusBadge>
              </div>

              <div className="tl-otd-strip">
                {data.onThisDay.map((photo) => {
                  const ts = photo.takenAt ?? photo.modifiedAt;
                  const yr = ts ? new Date(ts * 1000).getFullYear() : "";
                  return (
                    <button
                      key={photo.id}
                      type="button"
                      className="tl-otd-item"
                      onClick={() => onOpenPhoto(photo.id)}
                      title={`Open ${photo.fileName}`}
                    >
                      <div className="tl-otd-thumb">
                        <PhotoThumb
                          photoId={photo.id}
                          fileName={photo.fileName}
                          extension={photo.extension}
                          className="tl-otd-img"
                        />
                        {yr && <span className="tl-otd-year">{yr}</span>}
                      </div>
                    </button>
                  );
                })}
              </div>
            </Surface>
          )}

          {/* Multi-Select Year & Month Filter Bar */}
          <Surface
            padding="sm"
            className="tl-nav-bar"
            aria-label="Timeline date filters"
          >
            {/* Row 1: Years (multi-select) */}
            <div className="tl-nav-row">
              <span className="tl-nav-label">Years</span>
              <div
                className="tl-pills-scroll"
                role="group"
                aria-label="Filter by years"
              >
                <button
                  type="button"
                  aria-pressed={selectedYears.length === 0}
                  className={`tl-pill${selectedYears.length === 0 ? " is-active" : ""}`}
                  onClick={() => setSelectedYears([])}
                >
                  <span>All Years</span>
                  <span className="tl-pill-cnt">
                    {data.totalPhotos.toLocaleString()}
                  </span>
                </button>
                {data.years.map((y) => {
                  const isActive = selectedYears.includes(y.year);
                  return (
                    <button
                      key={y.year}
                      type="button"
                      aria-pressed={isActive}
                      className={`tl-pill tl-pill--year${isActive ? " is-active" : ""}`}
                      onClick={() => toggleYear(y.year)}
                    >
                      {isActive && (
                        <span className="tl-pill-check" aria-hidden="true">
                          ✓
                        </span>
                      )}
                      <span>{y.year}</span>
                      <span className="tl-pill-cnt">
                        {y.count.toLocaleString()}
                      </span>
                    </button>
                  );
                })}
              </div>

              {hasCustomFilter && (
                <button
                  type="button"
                  className="tl-clear-btn"
                  onClick={handleClearFilters}
                  title="Reset year and month filters"
                >
                  <CloseIcon size={12} /> Clear
                </button>
              )}
            </div>

            {/* Row 2: Months (multi-select across selected years) */}
            {availableMonths.length > 0 && (
              <div className="tl-nav-row tl-nav-row--months">
                <span className="tl-nav-label">Months</span>
                <div
                  className="tl-pills-scroll"
                  role="group"
                  aria-label="Filter by months"
                >
                  <button
                    type="button"
                    aria-pressed={selectedMonths.length === 0}
                    className={`tl-pill${selectedMonths.length === 0 ? " is-active" : ""}`}
                    onClick={() => setSelectedMonths([])}
                  >
                    <span>All Months</span>
                    <span className="tl-pill-cnt">
                      {activeYearsTotalCount.toLocaleString()}
                    </span>
                  </button>
                  {availableMonths.map((m) => {
                    const isActive = selectedMonths.includes(m.month);
                    return (
                      <button
                        key={m.month}
                        type="button"
                        aria-pressed={isActive}
                        className={`tl-pill${isActive ? " is-active" : ""}`}
                        onClick={() => toggleMonth(m.month)}
                      >
                        {isActive && (
                          <span className="tl-pill-check" aria-hidden="true">
                            ✓
                          </span>
                        )}
                        <span>{monthLabel(m.month)}</span>
                        <span className="tl-pill-cnt">
                          {m.count.toLocaleString()}
                        </span>
                      </button>
                    );
                  })}
                </div>
              </div>
            )}
          </Surface>

          {/* Full-Width Photo Canvas */}
          {activeSelection && (
            <Surface
              padding="md"
              className="tl-canvas"
              aria-label={`Photos from ${activeSelection.title}`}
            >
              <div className="tl-canvas-head">
                <div className="tl-canvas-title-wrap">
                  <h2>{activeSelection.title}</h2>
                  <span className="tl-canvas-meta">
                    {favoritesOnly
                      ? `${total.toLocaleString()} favorites`
                      : `${activeSelection.totalCount.toLocaleString()} ${activeSelection.totalCount === 1 ? "photo" : "photos"}`}{" "}
                    · {formatBytes(activeSelection.totalBytes)}
                    {matchedBuckets.length > 1
                      ? ` · ${matchedBuckets.length} month slices`
                      : ""}
                  </span>
                </div>

                <div className="tl-canvas-controls">
                  <button
                    type="button"
                    className={`tl-fav-toggle${favoritesOnly ? " is-active" : ""}`}
                    aria-pressed={favoritesOnly}
                    onClick={() => setFavoritesOnly((prev) => !prev)}
                  >
                    <StarIcon size={13} filled={favoritesOnly} />
                    Favorites
                  </button>

                  <select
                    className="tl-sort-select"
                    value={sort}
                    onChange={(e) =>
                      setSort(e.target.value as "date-desc" | "date-asc")
                    }
                    aria-label="Sort photos"
                  >
                    <option value="date-desc">Newest first</option>
                    <option value="date-asc">Oldest first</option>
                  </select>

                  <Button
                    size="sm"
                    variant="primary"
                    trailingIcon={<ArrowRightIcon size={13} />}
                    onClick={handleOpenInLibrary}
                  >
                    Open in Photo Library
                  </Button>
                </div>
              </div>

              {loadingPhotos && photos.length === 0 ? (
                <div className="tl-canvas-empty">
                  Loading photos from {activeSelection.title}...
                </div>
              ) : dayGroups.length === 0 ? (
                <div className="tl-canvas-empty">
                  {favoritesOnly ? (
                    <>
                      <p>No favorite photos in {activeSelection.title}.</p>
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => setFavoritesOnly(false)}
                      >
                        Show All Photos
                      </Button>
                    </>
                  ) : (
                    <p>No photos found for {activeSelection.title}.</p>
                  )}
                </div>
              ) : (
                <div className="tl-day-list">
                  {dayGroups.map((group) => (
                    <section key={group.key} className="tl-day-section">
                      <div className="tl-day-head">
                        <h3>{group.fullLabel}</h3>
                        <span>
                          {group.items.length}{" "}
                          {group.items.length === 1 ? "photo" : "photos"} ·{" "}
                          {formatBytes(group.totalBytes)}
                        </span>
                      </div>

                      <div className="tl-photo-grid">
                        {group.items.map((photo) => (
                          <button
                            key={photo.id}
                            type="button"
                            className="tl-tile"
                            onClick={() => onOpenPhoto(photo.id)}
                            title={`${photo.fileName}${photo.camera ? ` · ${photo.camera}` : ""} (${formatBytes(photo.sizeBytes)})`}
                          >
                            <div className="tl-tile-media">
                              <PhotoThumb
                                photoId={photo.id}
                                fileName={photo.fileName}
                                extension={photo.extension}
                                className="tl-tile-img"
                              />
                              <div className="tl-tile-badges">
                                {photo.favorite && (
                                  <span
                                    className="tl-tile-fav"
                                    aria-label="Favorited"
                                  >
                                    ★
                                  </span>
                                )}
                                <span className="tl-tile-fmt">
                                  {photo.formatGroup}
                                </span>
                              </div>
                              <div className="tl-tile-caption">
                                <strong>{photo.fileName}</strong>
                                <span>
                                  {photo.camera ? (
                                    <>
                                      <CameraIcon size={10} /> {photo.camera}
                                    </>
                                  ) : (
                                    formatBytes(photo.sizeBytes)
                                  )}
                                </span>
                              </div>
                            </div>
                          </button>
                        ))}
                      </div>
                    </section>
                  ))}

                  {hasMore && (
                    <div className="tl-load-more">
                      <Button
                        size="sm"
                        variant="secondary"
                        disabled={loadingPhotos}
                        onClick={() => {
                          if (activeSelection.singleRange) {
                            void loadPhotosForSelection(true, cursor);
                          } else {
                            const nextLim = multiLimit + MULTI_BUCKET_STEP;
                            setMultiLimit(nextLim);
                            void loadPhotosForSelection(false, null, nextLim);
                          }
                        }}
                      >
                        {loadingPhotos
                          ? "Loading more..."
                          : `Load More (${Math.max(0, total - photos.length).toLocaleString()} remaining)`}
                      </Button>
                    </div>
                  )}
                </div>
              )}
            </Surface>
          )}
        </>
      )}
    </div>
  );
}

export const TimelinePage = memo(TimelinePageInner);
