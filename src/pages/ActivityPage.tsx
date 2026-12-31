import { memo, useCallback, useEffect, useMemo, useState } from "react";
import {
  formatAppError,
  formatBytes,
  formatRecentTimestamp,
  isScanActive,
  listActivityEvents,
  listScanSessions,
} from "../api/tauri";
import type {
  ActivityEvent,
  NavSection,
  ScanLogEntry,
  ScanSessionRecord,
  ScanStatusSnapshot,
} from "../types";
import { resolveScanProgressPercent } from "../components/ScanPopup";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  ClockIcon,
  FoldersIcon,
  PauseIcon,
  PlayIcon,
  RefreshIcon,
  ScanCenterIcon,
  SearchIcon,
  SettingsIcon,
  SparklesIcon,
  StopIcon,
  TrashIcon,
  XCircleIcon,
} from "../components/Icons";
import {
  Button,
  EmptyState,
  NoticeBanner,
  StatusBadge,
  Surface,
} from "../components/ui";
import "./activity.css";

export interface ActivityPageProps {
  scanStatus: ScanStatusSnapshot;
  scanLogs: ScanLogEntry[];
  isCancelling: boolean;
  lastScanAt: number | null;
  totalBytes?: number;
  photoCount?: number;
  onPauseScan?: () => void;
  onResumeScan?: () => void;
  onCancelScan?: () => void;
  onOpenScanPopup: () => void;
  onNavigate: (section: NavSection) => void;
}

type ActivityTab = "analysis" | "feed" | "sessions";
type ActivityFilter = "all" | "scans" | "folders" | "changes" | "issues";

const PAGE_STEP = 25;

function isIssueEvent(event: ActivityEvent): boolean {
  const s = event.status.toLowerCase();
  const k = event.kind.toLowerCase();
  return (
    s === "warning" ||
    s === "error" ||
    k === "scan_failed" ||
    k === "root_unavailable" ||
    k.includes("error") ||
    k.includes("skip")
  );
}

function isFolderEvent(event: ActivityEvent): boolean {
  const k = event.kind.toLowerCase();
  return k.startsWith("root_") || k.includes("folder");
}

function isScanEvent(event: ActivityEvent): boolean {
  return event.kind.toLowerCase().startsWith("scan_");
}

function isFileChangeEvent(event: ActivityEvent): boolean {
  const k = event.kind.toLowerCase();
  return (
    k.includes("photo_") ||
    k.includes("photos_") ||
    k.includes("duplicate_") ||
    k.includes("renamed") ||
    k.includes("recycled") ||
    k.includes("removed")
  );
}

function isNoOpSyncEvent(event: ActivityEvent): boolean {
  const k = event.kind.toLowerCase();
  const msg = event.message.toLowerCase();
  if (k === "scan_completed" && msg.includes("0 new, 0 updated, 0 missing")) {
    return true;
  }
  if (k === "scan_started" && msg.startsWith("quick scan started")) {
    return true;
  }
  return false;
}

function formatKindLabel(kind: string): string {
  switch (kind.toLowerCase()) {
    case "scan_started":
      return "Scan started";
    case "scan_completed":
      return "Scan completed";
    case "scan_cancelled":
      return "Scan stopped";
    case "scan_failed":
      return "Scan failed";
    case "root_added":
      return "Folder added";
    case "root_removed":
      return "Folder removed";
    case "root_unavailable":
      return "Location unavailable";
    case "photo_renamed":
      return "Photo renamed";
    case "duplicate_recycled":
      return "Duplicate recycled";
    case "photos_recycled":
      return "Photos moved to Recycle Bin";
    case "photos_removed_from_app":
      return "Photos removed from app";
    default:
      return kind
        .replace(/_/g, " ")
        .replace(/\b\w/g, (ch) => ch.toUpperCase());
  }
}

function formatDuration(sec: number | null): string {
  if (sec === null || sec < 0) return "—";
  if (sec < 1) return "< 1s";
  if (sec < 60) return `${sec}s`;
  const mins = Math.floor(sec / 60);
  const rem = sec % 60;
  return rem > 0 ? `${mins}m ${rem}s` : `${mins}m`;
}

function formatModeLabel(mode: string): string {
  const m = mode.toLowerCase();
  if (m === "initial") return "Initial";
  if (m === "quick") return "Quick";
  if (m === "deep") return "Deep";
  if (m === "incremental") return "Incremental";
  return mode.charAt(0).toUpperCase() + mode.slice(1);
}

function getEventBadgeStyle(event: ActivityEvent): {
  tone: "success" | "accent" | "danger" | "warning" | "neutral";
  icon: "check" | "folder" | "trash" | "error" | "warn" | "gear";
} {
  const s = event.status.toLowerCase();
  const k = event.kind.toLowerCase();
  if (s === "error" || k === "scan_failed") {
    return { tone: "danger", icon: "error" };
  }
  if (s === "warning" || k === "scan_cancelled" || k === "root_unavailable") {
    return { tone: "warning", icon: "warn" };
  }
  if (k.includes("recycled") || k.includes("removed")) {
    return { tone: "warning", icon: "trash" };
  }
  if (k === "scan_completed" || s === "success") {
    return { tone: "success", icon: "check" };
  }
  if (isFolderEvent(event)) {
    return { tone: "accent", icon: "folder" };
  }
  if (k === "scan_started") {
    return { tone: "accent", icon: "gear" };
  }
  return { tone: "neutral", icon: "gear" };
}

function ActivityPageInner({
  scanStatus,
  scanLogs,
  isCancelling,
  lastScanAt,
  totalBytes = 0,
  photoCount = 0,
  onPauseScan,
  onResumeScan,
  onCancelScan,
  onOpenScanPopup,
}: ActivityPageProps) {
  const [activeTab, setActiveTab] = useState<ActivityTab>("analysis");
  const [events, setEvents] = useState<ActivityEvent[]>([]);
  const [sessions, setSessions] = useState<ScanSessionRecord[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<ActivityFilter>("all");
  const [search, setSearch] = useState("");
  const [hideNoOpSyncs, setHideNoOpSyncs] = useState(false);
  const [visibleLimit, setVisibleLimit] = useState(PAGE_STEP);
  const [chartRangeDays, setChartRangeDays] = useState<7 | 14>(14);

  const isScanning = isScanActive(scanStatus.state);
  const isPaused = scanStatus.state === "paused";

  const loadData = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [eventList, sessionList] = await Promise.all([
        listActivityEvents(200),
        listScanSessions(0, 100),
      ]);
      setEvents(eventList);
      setSessions(sessionList);
    } catch (err) {
      setError(formatAppError(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void loadData();
  }, [loadData, lastScanAt, scanStatus.state]);

  const counts = useMemo(() => {
    let scans = 0;
    let folders = 0;
    let changes = 0;
    let issues = 0;
    let noOps = 0;
    for (const ev of events) {
      if (isScanEvent(ev)) scans += 1;
      if (isFolderEvent(ev)) folders += 1;
      if (isFileChangeEvent(ev)) changes += 1;
      if (isIssueEvent(ev)) issues += 1;
      if (isNoOpSyncEvent(ev)) noOps += 1;
    }
    return { all: events.length, scans, folders, changes, issues, noOps };
  }, [events]);

  // Real Activity Analysis computed from SQLite scan_sessions + activity_events
  const analysis = useMemo(() => {
    const totalSessions = sessions.length;
    let completed = 0;
    let cancelled = 0;
    let failed = 0;
    let totalInserted = 0;
    let totalUpdated = 0;
    let totalMissing = 0;
    let totalExamined = 0;
    let totalDurationSec = 0;
    let durationSamples = 0;
    let totalSessionErrors = 0;

    const byModeMap = new Map<
      string,
      {
        mode: string;
        count: number;
        totalDuration: number;
        durationCount: number;
        inserted: number;
        updated: number;
        examined: number;
      }
    >();

    for (const s of sessions) {
      const st = s.status.toLowerCase();
      if (st === "completed") completed += 1;
      else if (st === "cancelled") cancelled += 1;
      else if (st === "failed") failed += 1;

      totalInserted += s.imagesInserted;
      totalUpdated += s.imagesUpdated;
      totalMissing += s.imagesMissing;
      totalExamined += s.filesExamined;
      totalSessionErrors += s.errorCount;
      if (s.durationSec !== null) {
        totalDurationSec += s.durationSec;
        durationSamples += 1;
      }

      const modeKey = (s.scanMode || "incremental").toLowerCase();
      const entry = byModeMap.get(modeKey) ?? {
        mode: modeKey,
        count: 0,
        totalDuration: 0,
        durationCount: 0,
        inserted: 0,
        updated: 0,
        examined: 0,
      };
      entry.count += 1;
      entry.inserted += s.imagesInserted;
      entry.updated += s.imagesUpdated;
      entry.examined += s.filesExamined;
      if (s.durationSec !== null) {
        entry.totalDuration += s.durationSec;
        entry.durationCount += 1;
      }
      byModeMap.set(modeKey, entry);
    }

    const successRate =
      totalSessions > 0 ? Math.round((completed / totalSessions) * 100) : null;
    const avgDurationSec =
      durationSamples > 0
        ? Math.round(totalDurationSec / durationSamples)
        : null;
    const avgExamined =
      totalSessions > 0 ? Math.round(totalExamined / totalSessions) : 0;

    const modeBreakdown = Array.from(byModeMap.values()).sort(
      (a, b) => b.count - a.count,
    );

    // Daily activity buckets for the last N days
    const now = new Date();
    const dayBuckets: {
      key: string;
      label: string;
      shortDate: string;
      scans: number;
      folders: number;
      changes: number;
      issues: number;
      total: number;
    }[] = [];
    const dayByKey = new Map<string, (typeof dayBuckets)[number]>();

    for (let i = chartRangeDays - 1; i >= 0; i -= 1) {
      const d = new Date(
        now.getFullYear(),
        now.getMonth(),
        now.getDate() - i,
      );
      const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
      const bucket = {
        key,
        label: d.toLocaleDateString(undefined, {
          weekday: "short",
          month: "short",
          day: "numeric",
        }),
        shortDate: d.toLocaleDateString(undefined, {
          month: "numeric",
          day: "numeric",
        }),
        scans: 0,
        folders: 0,
        changes: 0,
        issues: 0,
        total: 0,
      };
      dayBuckets.push(bucket);
      dayByKey.set(key, bucket);
    }

    // Top active locations/sources
    const sourceCounts = new Map<string, number>();

    for (const ev of events) {
      const d = new Date(ev.createdAt * 1000);
      const key = `${d.getFullYear()}-${String(d.getMonth() + 1).padStart(2, "0")}-${String(d.getDate()).padStart(2, "0")}`;
      const bucket = dayByKey.get(key);
      if (bucket) {
        if (isIssueEvent(ev)) bucket.issues += 1;
        else if (isFileChangeEvent(ev)) bucket.changes += 1;
        else if (isFolderEvent(ev)) bucket.folders += 1;
        else bucket.scans += 1;
        bucket.total += 1;
      }

      if (ev.source && ev.source.trim().length > 0) {
        const src = ev.source.trim();
        sourceCounts.set(src, (sourceCounts.get(src) ?? 0) + 1);
      }
    }

    const maxDayTotal = Math.max(1, ...dayBuckets.map((b) => b.total));
    const topSources = Array.from(sourceCounts.entries())
      .map(([source, count]) => ({ source, count }))
      .sort((a, b) => b.count - a.count)
      .slice(0, 6);

    const noOpRate =
      counts.scans > 0
        ? Math.min(100, Math.round((counts.noOps / counts.scans) * 100))
        : 0;

    return {
      totalSessions,
      completed,
      cancelled,
      failed,
      successRate,
      totalInserted,
      totalUpdated,
      totalMissing,
      totalExamined,
      avgDurationSec,
      avgExamined,
      totalSessionErrors,
      modeBreakdown,
      dayBuckets,
      maxDayTotal,
      topSources,
      noOpRate,
    };
  }, [chartRangeDays, counts.noOps, counts.scans, events, sessions]);

  const filteredEvents = useMemo(() => {
    const q = search.trim().toLowerCase();
    return events.filter((ev) => {
      if (hideNoOpSyncs && isNoOpSyncEvent(ev)) return false;
      if (filter === "scans" && !isScanEvent(ev)) return false;
      if (filter === "folders" && !isFolderEvent(ev)) return false;
      if (filter === "changes" && !isFileChangeEvent(ev)) return false;
      if (filter === "issues" && !isIssueEvent(ev)) return false;
      if (q) {
        const hay =
          `${formatKindLabel(ev.kind)} ${ev.message} ${ev.source ?? ""}`.toLowerCase();
        if (!hay.includes(q)) return false;
      }
      return true;
    });
  }, [events, filter, hideNoOpSyncs, search]);

  const shownEvents = useMemo(
    () => filteredEvents.slice(0, visibleLimit),
    [filteredEvents, visibleLimit],
  );

  const progressValue = resolveScanProgressPercent(scanStatus);
  const ringRadius = 30;
  const ringCirc = 2 * Math.PI * ringRadius;
  const ringPct =
    progressValue === null ? (isScanning ? 62 : 100) : progressValue;
  const ringOffset =
    ringCirc - (Math.max(0, Math.min(100, ringPct)) / 100) * ringCirc;

  const maxCategoryCount = Math.max(
    1,
    counts.scans,
    counts.folders,
    counts.changes,
    counts.issues,
  );

  const jumpToFeedFilter = (nextFilter: ActivityFilter, nextSearch = "") => {
    setFilter(nextFilter);
    setSearch(nextSearch);
    setVisibleLimit(PAGE_STEP);
    setActiveTab("feed");
  };

  return (
    <div className="act-page">
      <header className="act-header">
        <div>
          <div className="act-title-row">
            <h1>Activity</h1>
            <StatusBadge
              tone={
                isPaused
                  ? "warning"
                  : isScanning
                    ? "accent"
                    : counts.issues > 0
                      ? "warning"
                      : "success"
              }
            >
              {isCancelling
                ? "Stopping"
                : isPaused
                  ? "Scan Paused"
                  : isScanning
                    ? "Scanning"
                    : "Ready"}
            </StatusBadge>
          </div>
          <p>
            Analyze scan performance, sync trends, monitored folder changes, and
            full scan session history.
          </p>
        </div>

        <div className="act-header-actions">
          <Button
            variant="secondary"
            size="sm"
            leadingIcon={<RefreshIcon size={14} />}
            onClick={() => void loadData()}
            disabled={loading}
          >
            Refresh
          </Button>
          <Button
            variant="primary"
            size="sm"
            leadingIcon={<ScanCenterIcon size={14} />}
            onClick={onOpenScanPopup}
          >
            {isScanning ? "Scan Details" : "Open Scan Center"}
          </Button>
        </div>
      </header>

      {error && (
        <NoticeBanner
          tone="danger"
          title="Could not load activity history"
          message={error}
          onDismiss={() => setError(null)}
        />
      )}

      {/* Compact Single-Strip Summary + View Switcher */}
      <Surface
        padding="sm"
        className="act-summary-strip"
        aria-label="Activity summary"
      >
        <div className="act-summary-metrics">
          <div className="act-metric">
            <span className="act-metric-label">Library</span>
            <strong className="act-metric-value">
              {photoCount.toLocaleString()}
            </strong>
            <span className="act-metric-sub">({formatBytes(totalBytes)})</span>
          </div>
          <span className="act-metric-sep" aria-hidden="true" />
          <div className="act-metric">
            <span className="act-metric-label">Scans</span>
            <strong className="act-metric-value">
              {sessions.length.toLocaleString()}
            </strong>
          </div>
          <span className="act-metric-sep" aria-hidden="true" />
          <div className="act-metric">
            <span className="act-metric-label">Events</span>
            <strong className="act-metric-value">
              {counts.all.toLocaleString()}
            </strong>
          </div>
          <span className="act-metric-sep" aria-hidden="true" />
          <div
            className={`act-metric${counts.issues > 0 ? " act-metric--warn" : ""}`}
          >
            <span className="act-metric-label">Issues</span>
            <strong className="act-metric-value">
              {counts.issues.toLocaleString()}
            </strong>
          </div>
          <span className="act-metric-sep" aria-hidden="true" />
          <div className="act-metric">
            <span className="act-metric-label">Last Scan</span>
            <strong className="act-metric-value act-metric-value--sm">
              {formatRecentTimestamp(lastScanAt, "Never")}
            </strong>
          </div>
        </div>

        <div className="act-view-tabs" role="tablist" aria-label="Activity views">
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "analysis"}
            className={`act-view-tab${activeTab === "analysis" ? " is-active" : ""}`}
            onClick={() => setActiveTab("analysis")}
          >
            <SparklesIcon size={13} />
            Analysis
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "feed"}
            className={`act-view-tab${activeTab === "feed" ? " is-active" : ""}`}
            onClick={() => setActiveTab("feed")}
          >
            Activity Feed
            <span className="act-view-tab-cnt">{counts.all}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={activeTab === "sessions"}
            className={`act-view-tab${activeTab === "sessions" ? " is-active" : ""}`}
            onClick={() => setActiveTab("sessions")}
          >
            Scan History
            <span className="act-view-tab-cnt">{sessions.length}</span>
          </button>
        </div>
      </Surface>

      <div className="act-grid">
        {/* Left Main Area: Analysis / Feed / Scan History */}
        <div className="act-main-col">
          {activeTab === "analysis" && (
            <div className="act-analysis-stack" aria-label="Activity analysis">
              {/* 4 Real-Data KPI Cards */}
              <div className="act-kpi-grid">
                <Surface padding="md" className="act-kpi-card">
                  <span className="act-kpi-label">Scan Success Rate</span>
                  <strong className="act-kpi-value">
                    {analysis.successRate !== null
                      ? `${analysis.successRate}%`
                      : "—"}
                  </strong>
                  <span className="act-kpi-sub">
                    {analysis.totalSessions > 0
                      ? `${analysis.completed} completed · ${analysis.cancelled} stopped · ${analysis.failed} failed`
                      : "No scan runs recorded yet"}
                  </span>
                </Surface>

                <Surface padding="md" className="act-kpi-card">
                  <span className="act-kpi-label">Catalog Changes</span>
                  <strong className="act-kpi-value">
                    +{analysis.totalInserted.toLocaleString()}
                  </strong>
                  <span className="act-kpi-sub">
                    {analysis.totalUpdated.toLocaleString()} updated ·{" "}
                    {analysis.totalMissing.toLocaleString()} missing
                  </span>
                </Surface>

                <Surface padding="md" className="act-kpi-card">
                  <span className="act-kpi-label">Avg Scan Speed</span>
                  <strong className="act-kpi-value">
                    {formatDuration(analysis.avgDurationSec)}
                  </strong>
                  <span className="act-kpi-sub">
                    {analysis.avgExamined.toLocaleString()} files/run avg (
                    {analysis.totalExamined.toLocaleString()} total)
                  </span>
                </Surface>

                <Surface
                  padding="md"
                  className={`act-kpi-card${counts.issues > 0 ? " act-kpi-card--warn" : ""}`}
                >
                  <span className="act-kpi-label">Health &amp; Sync Noise</span>
                  <strong className="act-kpi-value">
                    {counts.issues.toLocaleString()}{" "}
                    {counts.issues === 1 ? "issue" : "issues"}
                  </strong>
                  <span className="act-kpi-sub">
                    {analysis.noOpRate}% zero-change syncs
                    {counts.issues > 0 && (
                      <>
                        {" · "}
                        <button
                          type="button"
                          className="act-inline-link"
                          onClick={() => jumpToFeedFilter("issues")}
                        >
                          Inspect
                        </button>
                      </>
                    )}
                  </span>
                </Surface>
              </div>

              {/* Daily Activity Trend Chart */}
              <Surface
                padding="md"
                className="act-chart-card"
                aria-label="Daily activity trend"
              >
                <div className="act-card-head">
                  <div>
                    <h2>Activity Trend</h2>
                    <p>
                      Daily breakdown of scans, folder changes, file actions,
                      and warnings.
                    </p>
                  </div>
                  <div className="act-range-toggle" role="group" aria-label="Chart range">
                    <button
                      type="button"
                      className={chartRangeDays === 7 ? "is-active" : ""}
                      onClick={() => setChartRangeDays(7)}
                    >
                      7 Days
                    </button>
                    <button
                      type="button"
                      className={chartRangeDays === 14 ? "is-active" : ""}
                      onClick={() => setChartRangeDays(14)}
                    >
                      14 Days
                    </button>
                  </div>
                </div>

                <div className="act-chart-bars" role="img" aria-label={`Activity over last ${chartRangeDays} days`}>
                  {analysis.dayBuckets.map((day) => {
                    const heightPct =
                      day.total === 0
                        ? 0
                        : Math.max(8, Math.round((day.total / analysis.maxDayTotal) * 100));
                    const scansPct =
                      day.total > 0 ? (day.scans / day.total) * 100 : 0;
                    const foldersPct =
                      day.total > 0 ? (day.folders / day.total) * 100 : 0;
                    const changesPct =
                      day.total > 0 ? (day.changes / day.total) * 100 : 0;
                    const issuesPct =
                      day.total > 0 ? (day.issues / day.total) * 100 : 0;

                    return (
                      <div
                        key={day.key}
                        className="act-chart-col"
                        title={`${day.label}: ${day.total} events (${day.scans} scans, ${day.folders} folders, ${day.changes} file actions, ${day.issues} issues)`}
                      >
                        <span className="act-chart-val">
                          {day.total > 0 ? day.total : ""}
                        </span>
                        <div className="act-chart-track">
                          {day.total > 0 ? (
                            <div
                              className="act-chart-stack"
                              style={{ height: `${heightPct}%` }}
                            >
                              {day.issues > 0 && (
                                <span
                                  className="act-seg act-seg--danger"
                                  style={{ height: `${issuesPct}%` }}
                                />
                              )}
                              {day.changes > 0 && (
                                <span
                                  className="act-seg act-seg--warning"
                                  style={{ height: `${changesPct}%` }}
                                />
                              )}
                              {day.folders > 0 && (
                                <span
                                  className="act-seg act-seg--success"
                                  style={{ height: `${foldersPct}%` }}
                                />
                              )}
                              {day.scans > 0 && (
                                <span
                                  className="act-seg act-seg--accent"
                                  style={{ height: `${scansPct}%` }}
                                />
                              )}
                            </div>
                          ) : (
                            <span className="act-chart-zero" />
                          )}
                        </div>
                        <span className="act-chart-day">{day.shortDate}</span>
                      </div>
                    );
                  })}
                </div>

                <div className="act-chart-legend">
                  <span>
                    <i className="act-dot act-dot--accent" /> Scans
                  </span>
                  <span>
                    <i className="act-dot act-dot--success" /> Folders
                  </span>
                  <span>
                    <i className="act-dot act-dot--warning" /> File Actions
                  </span>
                  <span>
                    <i className="act-dot act-dot--danger" /> Issues
                  </span>
                </div>
              </Surface>

              {/* Two-column Bottom Analysis: Scan Modes + Top Active Locations */}
              <div className="act-analysis-split">
                <Surface
                  padding="md"
                  className="act-sub-card"
                  aria-label="Scan mode distribution"
                >
                  <div className="act-card-head">
                    <div>
                      <h2>Scan Mode Efficiency</h2>
                      <p>Run frequency and speed by scan mode.</p>
                    </div>
                    <Button
                      size="sm"
                      variant="subtle"
                      onClick={() => setActiveTab("sessions")}
                    >
                      All Runs →
                    </Button>
                  </div>

                  {analysis.modeBreakdown.length === 0 ? (
                    <p className="act-muted-empty">
                      Run a scan to see mode efficiency metrics.
                    </p>
                  ) : (
                    <div className="act-mode-list">
                      {analysis.modeBreakdown.map((item) => {
                        const pct = Math.max(
                          6,
                          Math.round(
                            (item.count / Math.max(1, analysis.totalSessions)) *
                              100,
                          ),
                        );
                        const avgSec =
                          item.durationCount > 0
                            ? Math.round(
                                item.totalDuration / item.durationCount,
                              )
                            : null;
                        return (
                          <div key={item.mode} className="act-mode-row">
                            <div className="act-mode-row-top">
                              <strong>{formatModeLabel(item.mode)}</strong>
                              <span>
                                {item.count}{" "}
                                {item.count === 1 ? "run" : "runs"} · avg{" "}
                                {formatDuration(avgSec)}
                              </span>
                            </div>
                            <div className="act-bd-track" aria-hidden="true">
                              <div
                                className="act-bd-fill act-bd-fill--accent"
                                style={{ width: `${pct}%` }}
                              />
                            </div>
                            <span className="act-mode-row-sub">
                              +{item.inserted.toLocaleString()} new ·{" "}
                              {item.updated.toLocaleString()} updated ·{" "}
                              {item.examined.toLocaleString()} files examined
                            </span>
                          </div>
                        );
                      })}
                    </div>
                  )}
                </Surface>

                <Surface
                  padding="md"
                  className="act-sub-card"
                  aria-label="Top active locations"
                >
                  <div className="act-card-head">
                    <div>
                      <h2>Most Active Locations</h2>
                      <p>Folders and paths with the most recorded events.</p>
                    </div>
                  </div>

                  {analysis.topSources.length === 0 ? (
                    <p className="act-muted-empty">
                      No path-level activity recorded yet.
                    </p>
                  ) : (
                    <div className="act-source-list">
                      {analysis.topSources.map((item) => {
                        const pct = Math.max(
                          8,
                          Math.round(
                            (item.count /
                              Math.max(1, analysis.topSources[0].count)) *
                              100,
                          ),
                        );
                        return (
                          <button
                            key={item.source}
                            type="button"
                            className="act-source-row"
                            title={`Filter feed by ${item.source}`}
                            onClick={() => jumpToFeedFilter("all", item.source)}
                          >
                            <div className="act-source-top">
                              <span className="act-source-path">
                                {item.source}
                              </span>
                              <strong>{item.count}</strong>
                            </div>
                            <div className="act-bd-track" aria-hidden="true">
                              <div
                                className="act-bd-fill act-bd-fill--success"
                                style={{ width: `${pct}%` }}
                              />
                            </div>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </Surface>
              </div>
            </div>
          )}

          {activeTab === "feed" && (
            <Surface
              padding="md"
              className="act-feed-card"
              aria-label="Recent activities"
            >
              <div className="act-feed-toolbar">
                <div
                  className="act-filter-pills"
                  role="tablist"
                  aria-label="Filter activities"
                >
                  {(
                    [
                      { id: "all", label: "All", count: counts.all },
                      { id: "scans", label: "Scans", count: counts.scans },
                      {
                        id: "folders",
                        label: "Folders",
                        count: counts.folders,
                      },
                      {
                        id: "changes",
                        label: "File Actions",
                        count: counts.changes,
                      },
                      { id: "issues", label: "Issues", count: counts.issues },
                    ] as const
                  ).map((tab) => (
                    <button
                      key={tab.id}
                      type="button"
                      role="tab"
                      aria-selected={filter === tab.id}
                      className={`act-pill${filter === tab.id ? " is-active" : ""}`}
                      onClick={() => {
                        setFilter(tab.id);
                        setVisibleLimit(PAGE_STEP);
                      }}
                    >
                      <span>{tab.label}</span>
                      <span className="act-pill-count">{tab.count}</span>
                    </button>
                  ))}
                </div>

                <div className="act-feed-right-controls">
                  {counts.noOps > 0 && (
                    <label className="act-noise-toggle">
                      <input
                        type="checkbox"
                        checked={hideNoOpSyncs}
                        onChange={(e) => setHideNoOpSyncs(e.target.checked)}
                      />
                      <span>Hide 0-change ({counts.noOps})</span>
                    </label>
                  )}

                  <label className="act-search">
                    <SearchIcon size={13} />
                    <input
                      type="search"
                      value={search}
                      onChange={(e) => {
                        setSearch(e.target.value);
                        setVisibleLimit(PAGE_STEP);
                      }}
                      placeholder="Filter activity..."
                      aria-label="Filter activity events"
                    />
                  </label>
                </div>
              </div>

              {shownEvents.length > 0 ? (
                <>
                  <ul className="act-list">
                    {shownEvents.map((ev) => {
                      const badge = getEventBadgeStyle(ev);
                      return (
                        <li key={ev.id} className="act-item">
                          <span
                            className={`act-item-icon act-item-icon--${badge.tone}`}
                            aria-hidden="true"
                          >
                            {badge.icon === "check" && (
                              <CheckCircleIcon size={15} />
                            )}
                            {badge.icon === "folder" && (
                              <FoldersIcon size={15} />
                            )}
                            {badge.icon === "trash" && <TrashIcon size={15} />}
                            {badge.icon === "error" && (
                              <XCircleIcon size={15} />
                            )}
                            {badge.icon === "warn" && (
                              <AlertTriangleIcon size={15} />
                            )}
                            {badge.icon === "gear" && (
                              <SettingsIcon size={14} />
                            )}
                          </span>
                          <div className="act-item-copy">
                            <div className="act-item-top">
                              <strong>{formatKindLabel(ev.kind)}</strong>
                              <span className="act-item-time">
                                {formatRecentTimestamp(ev.createdAt)}
                              </span>
                            </div>
                            <p>{ev.message}</p>
                            {ev.source && (
                              <span
                                className="act-item-source"
                                title={ev.source}
                              >
                                {ev.source}
                              </span>
                            )}
                          </div>
                        </li>
                      );
                    })}
                  </ul>

                  {filteredEvents.length > shownEvents.length && (
                    <div className="act-load-more">
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => setVisibleLimit((v) => v + PAGE_STEP)}
                      >
                        Show More ({filteredEvents.length - shownEvents.length}{" "}
                        remaining)
                      </Button>
                    </div>
                  )}
                </>
              ) : (
                <EmptyState
                  compact
                  icon={<ClockIcon size={24} />}
                  title={
                    events.length > 0
                      ? "No matching activity events"
                      : "No activity yet"
                  }
                  description={
                    events.length > 0
                      ? "Try clearing your search or turning off the 0-change sync filter."
                      : "Scan history, monitored folders, and file changes will appear here."
                  }
                  actions={
                    events.length > 0 ? (
                      <Button
                        size="sm"
                        variant="secondary"
                        onClick={() => {
                          setFilter("all");
                          setSearch("");
                          setHideNoOpSyncs(false);
                        }}
                      >
                        Reset Filters
                      </Button>
                    ) : (
                      <Button
                        variant="primary"
                        size="sm"
                        onClick={onOpenScanPopup}
                      >
                        Start a Scan
                      </Button>
                    )
                  }
                />
              )}
            </Surface>
          )}

          {activeTab === "sessions" && (
            <Surface
              padding="md"
              className="act-sessions-card"
              aria-label="Scan session history"
            >
              <div className="act-card-head">
                <div>
                  <h2>Scan Session History</h2>
                  <p>
                    Recorded Quick, Deep, Initial, and Incremental scan runs
                    from SQLite.
                  </p>
                </div>
                <StatusBadge tone="neutral">
                  {sessions.length}{" "}
                  {sessions.length === 1 ? "session" : "sessions"}
                </StatusBadge>
              </div>

              {sessions.length === 0 ? (
                <EmptyState
                  compact
                  icon={<ScanCenterIcon size={24} />}
                  title="No scan sessions recorded yet"
                  description="Start a Quick or Deep Scan to record session performance and catalog deltas."
                  actions={
                    <Button
                      variant="primary"
                      size="sm"
                      onClick={onOpenScanPopup}
                    >
                      Run Scan
                    </Button>
                  }
                />
              ) : (
                <div className="act-table-wrap">
                  <table className="act-table">
                    <thead>
                      <tr>
                        <th>Started</th>
                        <th>Mode</th>
                        <th>Duration</th>
                        <th>Examined</th>
                        <th>Changes</th>
                        <th>Errors</th>
                        <th>Status</th>
                      </tr>
                    </thead>
                    <tbody>
                      {sessions.map((s) => {
                        const statusTone =
                          s.status === "completed"
                            ? "success"
                            : s.status === "failed"
                              ? "danger"
                              : s.status === "running"
                                ? "accent"
                                : "warning";
                        return (
                          <tr key={s.id}>
                            <td className="act-td-time">
                              {formatRecentTimestamp(s.startedAt)}
                            </td>
                            <td>
                              <span className="act-mode-chip">
                                {formatModeLabel(s.scanMode)}
                              </span>
                            </td>
                            <td>{formatDuration(s.durationSec)}</td>
                            <td>{s.filesExamined.toLocaleString()}</td>
                            <td className="act-td-deltas">
                              <span className="act-delta act-delta--add">
                                +{s.imagesInserted}
                              </span>
                              <span className="act-delta act-delta--upd">
                                ~{s.imagesUpdated}
                              </span>
                              {s.imagesMissing > 0 && (
                                <span className="act-delta act-delta--miss">
                                  -{s.imagesMissing}
                                </span>
                              )}
                            </td>
                            <td>
                              {s.errorCount > 0 ? (
                                <span className="act-td-err">
                                  {s.errorCount}
                                </span>
                              ) : (
                                "0"
                              )}
                            </td>
                            <td>
                              <StatusBadge tone={statusTone}>
                                {s.status}
                              </StatusBadge>
                            </td>
                          </tr>
                        );
                      })}
                    </tbody>
                  </table>
                </div>
              )}
            </Surface>
          )}
        </div>

        {/* Right: Live Scan Control + Real Activity Breakdown */}
        <aside className="act-side">
          <Surface
            padding="md"
            className="act-side-card"
            aria-label="Current scan"
          >
            <div className="act-side-head">
              <h2>Scan Engine</h2>
              <span className="act-mode-chip">
                {scanStatus.scanMode.toUpperCase()}
              </span>
            </div>

            <div className="act-scan-box">
              <div className="act-ring" aria-hidden="true">
                <svg width="74" height="74" viewBox="0 0 74 74">
                  <circle
                    className="act-ring-track"
                    cx="37"
                    cy="37"
                    r={ringRadius}
                    fill="none"
                    strokeWidth="6"
                  />
                  <circle
                    cx="37"
                    cy="37"
                    r={ringRadius}
                    fill="none"
                    stroke={
                      isPaused
                        ? "var(--warning)"
                        : isScanning
                          ? "var(--accent)"
                          : "var(--success)"
                    }
                    strokeWidth="6"
                    strokeLinecap="round"
                    strokeDasharray={ringCirc}
                    strokeDashoffset={ringOffset}
                    transform="rotate(-90 37 37)"
                  />
                </svg>
                <span className="act-ring-val">
                  {isScanning
                    ? progressValue !== null
                      ? `${progressValue}%`
                      : "•••"
                    : "Ready"}
                </span>
              </div>

              <div className="act-scan-copy">
                <strong>
                  {isCancelling
                    ? "Stopping..."
                    : isPaused
                      ? "Scan Paused"
                      : isScanning
                        ? "Scanning Library..."
                        : "Idle & Watching"}
                </strong>
                <p>
                  {isScanning
                    ? `${scanStatus.photosIndexed.toLocaleString()} indexed · ${scanStatus.foldersVisited.toLocaleString()} folders`
                    : `${photoCount.toLocaleString()} photos indexed (${formatBytes(totalBytes)})`}
                </p>

                <div className="act-scan-btns">
                  {isScanning ? (
                    <>
                      {isPaused ? (
                        <Button
                          size="sm"
                          variant="primary"
                          leadingIcon={<PlayIcon size={12} />}
                          onClick={onResumeScan}
                        >
                          Resume
                        </Button>
                      ) : (
                        <Button
                          size="sm"
                          variant="secondary"
                          leadingIcon={<PauseIcon size={12} />}
                          onClick={onPauseScan}
                        >
                          Pause
                        </Button>
                      )}
                      <Button
                        size="sm"
                        variant="danger"
                        leadingIcon={<StopIcon size={12} />}
                        onClick={onCancelScan}
                        disabled={isCancelling}
                      >
                        Stop
                      </Button>
                    </>
                  ) : (
                    <Button
                      size="sm"
                      variant="primary"
                      onClick={onOpenScanPopup}
                    >
                      Run Scan
                    </Button>
                  )}
                </div>
              </div>
            </div>
          </Surface>

          <Surface
            padding="md"
            className="act-side-card"
            aria-label="Activity breakdown"
          >
            <div className="act-side-head">
              <h2>Event Breakdown</h2>
              <span className="act-side-sub">Last {counts.all} events</span>
            </div>

            <div className="act-breakdown-list">
              {(
                [
                  {
                    id: "scans",
                    label: "Scan Runs",
                    count: counts.scans,
                    tone: "accent",
                  },
                  {
                    id: "folders",
                    label: "Folder Changes",
                    count: counts.folders,
                    tone: "success",
                  },
                  {
                    id: "changes",
                    label: "File Actions",
                    count: counts.changes,
                    tone: "warning",
                  },
                  {
                    id: "issues",
                    label: "Warnings & Errors",
                    count: counts.issues,
                    tone: "danger",
                  },
                ] as const
              ).map((row) => {
                const pct =
                  row.count === 0
                    ? 0
                    : Math.max(
                        6,
                        Math.round((row.count / maxCategoryCount) * 100),
                      );
                return (
                  <button
                    key={row.id}
                    type="button"
                    className={`act-bd-row${activeTab === "feed" && filter === row.id ? " is-active" : ""}`}
                    onClick={() => jumpToFeedFilter(row.id)}
                  >
                    <div className="act-bd-top">
                      <span>{row.label}</span>
                      <strong>{row.count.toLocaleString()}</strong>
                    </div>
                    <div className="act-bd-track" aria-hidden="true">
                      <div
                        className={`act-bd-fill act-bd-fill--${row.tone}`}
                        style={{ width: `${pct}%` }}
                      />
                    </div>
                  </button>
                );
              })}
            </div>
          </Surface>

          {scanLogs.length > 0 && (
            <Surface
              padding="md"
              className="act-side-card"
              aria-label="Live scan logs"
            >
              <div className="act-side-head">
                <h2>Session Notices</h2>
                <StatusBadge tone="warning">{scanLogs.length}</StatusBadge>
              </div>
              <ul className="act-log-mini">
                {scanLogs.slice(0, 6).map((log) => (
                  <li key={log.id}>
                    <strong>{log.title}</strong>
                    <span>{log.detail}</span>
                  </li>
                ))}
              </ul>
            </Surface>
          )}
        </aside>
      </div>
    </div>
  );
}

export const ActivityPage = memo(ActivityPageInner);
