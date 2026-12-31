import { useCallback, useEffect, useMemo, useState } from "react";
import {
  EMPTY_FILTER_COUNTS,
  formatBytes,
  formatRecentTimestamp,
  isScanActive,
  listActivityEvents,
  listPhotos,
} from "../api/tauri";
import type {
  ActivityEvent,
  DeviceProfile,
  FormatBreakdownItem,
  LibraryFilterCounts,
  LibraryStats,
  NavSection,
  PhotoItem,
  ScanRoot,
  ScanSetupMode,
  ScanStatusSnapshot,
} from "../types";
import {
  formatElapsedTime,
  resolveScanProgressPercent,
} from "../components/ScanPopup";
import {
  AlertTriangleIcon,
  CheckCircleIcon,
  ClockIcon,
  FolderPlusIcon,
  HardDriveIcon,
  MonitorIcon,
  PauseIcon,
  PhotoLibraryIcon,
  PlayIcon,
  RefreshIcon,
  ScanCenterIcon,
  ShieldCheckIcon,
  StopIcon,
  XCircleIcon,
} from "../components/Icons";
import {
  Button,
  Dialog,
  NoticeBanner,
  PhotoThumb,
  ProgressBar,
  StatusBadge,
  type BadgeTone,
} from "../components/ui";
import "./overview.css";

export interface OverviewPageProps {
  stats: LibraryStats;
  formatBreakdown: FormatBreakdownItem[];
  scanRoots: ScanRoot[];
  scanStatus: ScanStatusSnapshot;
  isCancelling: boolean;
  confirmBeforeCancel: boolean;
  deviceProfile?: DeviceProfile;
  osLabel?: string | null;
  syncNotice?: string | null;
  onDismissNotice?: () => void;
  rootError: string | null;
  onDismissError: () => void;
  onAddFolder: () => void;
  onStartScan: (rootIds?: number[]) => void;
  onPauseScan?: () => void;
  onResumeScan?: () => void;
  onCancelScan: () => void;
  onLocateFolder: () => void;
  onRetryScan: (rootIds?: number[]) => void;
  onBrowseFolder: (rootId: number) => void;
  onOpenPhoto: (photoId: number) => void;
  onOpenLibraryFilter: (filter: string) => void;
  onOpenScanPopup: () => void;
  onOpenScanMode: (mode: ScanSetupMode) => void;
  onNavigate: (section: NavSection) => void;
}

const RECENT_FETCH_LIMIT = 6;

function getActivityDotTone(
  event: ActivityEvent,
): "ok" | "accent" | "warn" | "danger" {
  const s = event.status.toLowerCase();
  const k = event.kind.toLowerCase();
  if (s === "error" || k === "scan_failed") return "danger";
  if (s === "warning" || k === "scan_cancelled" || k === "root_unavailable") {
    return "warn";
  }
  if (k === "scan_completed" || s === "success") return "ok";
  return "accent";
}

function getLibraryStatusMeta(
  isScanning: boolean,
  isPaused: boolean,
  isFailed: boolean,
  isInterrupted: boolean,
  unavailableCount: number,
  isFirstTime: boolean,
): { label: string; tone: BadgeTone } {
  if (isFailed) return { label: "Last scan failed", tone: "danger" };
  if (unavailableCount > 0) {
    return {
      label: `${unavailableCount} location${unavailableCount > 1 ? "s" : ""} unavailable`,
      tone: "warning",
    };
  }
  if (isPaused) return { label: "Scan paused", tone: "warning" };
  if (isScanning) return { label: "Scanning library", tone: "accent" };
  if (isInterrupted) return { label: "Scan stopped early", tone: "warning" };
  if (isFirstTime) return { label: "Empty library", tone: "neutral" };
  return { label: "Healthy", tone: "success" };
}

export function OverviewPage({
  stats,
  formatBreakdown,
  scanRoots,
  scanStatus,
  isCancelling,
  confirmBeforeCancel,
  deviceProfile,
  osLabel,
  syncNotice,
  onDismissNotice,
  rootError,
  onDismissError,
  onAddFolder,
  onStartScan,
  onPauseScan,
  onResumeScan,
  onCancelScan,
  onLocateFolder,
  onRetryScan,
  onOpenPhoto,
  onOpenLibraryFilter,
  onOpenScanPopup,
  onOpenScanMode,
  onNavigate,
}: OverviewPageProps) {
  const [recentPhotos, setRecentPhotos] = useState<PhotoItem[]>([]);
  const [filterCounts, setFilterCounts] =
    useState<LibraryFilterCounts>(EMPTY_FILTER_COUNTS);
  const [recentEvents, setRecentEvents] = useState<ActivityEvent[]>([]);
  const [confirmCancelOpen, setConfirmCancelOpen] = useState(false);

  const isScanning = isScanActive(scanStatus.state);
  const isPaused = scanStatus.state === "paused";
  const isFailed = scanStatus.state === "failed";
  const isInterrupted = scanStatus.state === "interrupted";

  const unavailableRoots = useMemo(
    () => scanRoots.filter((r) => !r.available),
    [scanRoots],
  );
  const enabledRoots = useMemo(
    () => scanRoots.filter((r) => r.enabled),
    [scanRoots],
  );

  const isFirstTime =
    stats.photoCount === 0 &&
    scanRoots.length === 0 &&
    stats.lastScanAt === null &&
    !isScanning;

  const loadDashboardWidgets = useCallback(async () => {
    try {
      const [page, events] = await Promise.all([
        listPhotos({
          sort: "date-desc",
          limit: RECENT_FETCH_LIMIT,
          offset: 0,
        }),
        listActivityEvents(5),
      ]);
      setRecentPhotos(page.items);
      setFilterCounts(page.counts);
      setRecentEvents(events);
    } catch {
      // Preserve last known dashboard data if a transient error occurs
    }
  }, []);

  useEffect(() => {
    void loadDashboardWidgets();
  }, [
    loadDashboardWidgets,
    stats.photoCount,
    stats.lastScanAt,
    scanStatus.state,
  ]);

  const progressPercent = resolveScanProgressPercent(scanStatus);
  const lastScanText = stats.lastScanAt
    ? formatRecentTimestamp(stats.lastScanAt)
    : "Not scanned yet";
  const deviceName = deviceProfile?.displayName || "This PC";
  const deviceOs = osLabel || "Desktop";

  const libraryStatus = getLibraryStatusMeta(
    isScanning,
    isPaused,
    isFailed,
    isInterrupted,
    unavailableRoots.length,
    isFirstTime,
  );

  const handlePrimaryScan = () => {
    if (isScanning) {
      onOpenScanPopup();
      return;
    }
    if (enabledRoots.length > 0) {
      onStartScan();
    } else {
      onOpenScanMode("folders");
    }
  };

  const handleRequestCancel = () => {
    if (confirmBeforeCancel) {
      setConfirmCancelOpen(true);
    } else {
      onCancelScan();
    }
  };

  return (
    <div className="page-container page-container--dashboard ov-dashboard">
      {/* A. Header */}
      <header className="ov-header">
        <div>
          <h1>Overview</h1>
          <p>Your photo library at a glance.</p>
        </div>
        <div className="ov-header-actions">
          <Button
            variant="primary"
            leadingIcon={<ScanCenterIcon size={15} />}
            onClick={handlePrimaryScan}
          >
            {isScanning ? "View Scan Progress" : "Scan Photos"}
          </Button>
        </div>
      </header>

      {rootError && (
        <NoticeBanner
          tone="danger"
          title="Scan or folder error"
          message={rootError}
          onDismiss={onDismissError}
        />
      )}

      {syncNotice && (
        <NoticeBanner
          tone="info"
          title="Library update"
          message={syncNotice}
          onDismiss={onDismissNotice}
        />
      )}

      {unavailableRoots.length > 0 && (
        <NoticeBanner
          tone="warning"
          title={`${unavailableRoots.length} scan location${unavailableRoots.length > 1 ? "s" : ""} unavailable`}
          message={`Indexed photos in ${unavailableRoots.map((r) => r.label).join(", ")} are safely preserved.`}
          action={
            <Button variant="secondary" size="sm" onClick={onLocateFolder}>
              Locate Folder
            </Button>
          }
        />
      )}

      {/* B. Device Profile */}
      <section className="ov-device-card" aria-label="Device profile">
        <div className="ov-device-identity">
          <div className="ov-device-icon" aria-hidden="true">
            <MonitorIcon size={22} />
          </div>
          <div className="ov-device-copy">
            <h2>{deviceName}</h2>
            <p>{deviceOs} · Local read-only catalog</p>
          </div>
        </div>

        <div className="ov-device-meta">
          <div className="ov-device-stat">
            <span className="ov-device-stat-label">Library Status</span>
            <StatusBadge tone={libraryStatus.tone} dot>
              {libraryStatus.label}
            </StatusBadge>
          </div>

          <div className="ov-device-divider" aria-hidden="true" />

          <div className="ov-device-stat">
            <span className="ov-device-stat-label">Last Successful Scan</span>
            <strong className="ov-device-stat-value">{lastScanText}</strong>
          </div>
        </div>
      </section>

      {/* First-Time User Onboarding State */}
      {isFirstTime && (
        <section className="ov-welcome-card" aria-label="Get started">
          <div className="ov-welcome-copy">
            <h2>Your photo library is empty</h2>
            <p>
              Photo Discovery scans your folders or drives in read-only mode to
              index photos locally without modifying or uploading original files.
            </p>
          </div>
          <div className="ov-welcome-actions">
            <Button
              variant="primary"
              leadingIcon={<FolderPlusIcon size={15} />}
              onClick={onAddFolder}
            >
              Add Folder to Scan
            </Button>
            <Button
              variant="secondary"
              leadingIcon={<HardDriveIcon size={15} />}
              onClick={() => onOpenScanMode("drives")}
            >
              Scan a Drive
            </Button>
          </div>
        </section>
      )}

      {/* C. Library Statistics (4 compact cards) */}
      <section className="ov-kpi-grid" aria-label="Library statistics">
        <button
          type="button"
          className="ov-kpi-card"
          onClick={() => onNavigate("library")}
        >
          <span className="ov-kpi-icon ov-kpi-icon--blue" aria-hidden="true">
            <PhotoLibraryIcon size={18} />
          </span>
          <div className="ov-kpi-copy">
            <span className="ov-kpi-label">Total Photos</span>
            <strong className="ov-kpi-value">
              {stats.photoCount.toLocaleString()}
            </strong>
          </div>
        </button>

        <button
          type="button"
          className="ov-kpi-card"
          onClick={() => onNavigate("library")}
        >
          <span className="ov-kpi-icon ov-kpi-icon--indigo" aria-hidden="true">
            <ShieldCheckIcon size={18} />
          </span>
          <div className="ov-kpi-copy">
            <span className="ov-kpi-label">Supported Formats</span>
            <strong className="ov-kpi-value">
              {formatBreakdown.length > 0
                ? `${formatBreakdown.length} detected`
                : "None detected"}
            </strong>
          </div>
        </button>

        <button
          type="button"
          className="ov-kpi-card"
          onClick={() => onNavigate("folders")}
        >
          <span className="ov-kpi-icon ov-kpi-icon--sky" aria-hidden="true">
            <HardDriveIcon size={18} />
          </span>
          <div className="ov-kpi-copy">
            <span className="ov-kpi-label">Library Size</span>
            <strong className="ov-kpi-value">
              {stats.totalBytes > 0 ? formatBytes(stats.totalBytes) : "0 B"}
            </strong>
          </div>
        </button>

        <button
          type="button"
          className="ov-kpi-card"
          onClick={() => onNavigate("activity")}
        >
          <span className="ov-kpi-icon ov-kpi-icon--amber" aria-hidden="true">
            <ClockIcon size={18} />
          </span>
          <div className="ov-kpi-copy">
            <span className="ov-kpi-label">Last Scan</span>
            <strong className="ov-kpi-value">{lastScanText}</strong>
          </div>
        </button>
      </section>

      {/* D & E. Recent Photos + Quick Collections */}
      <div className="ov-mid-grid">
        <section className="ov-card" aria-label="Recent photos">
          <div className="ov-card-head">
            <h2>Recent Photos</h2>
            <button
              type="button"
              className="ov-link-btn"
              onClick={() => onNavigate("library")}
            >
              View All →
            </button>
          </div>

          {recentPhotos.length > 0 ? (
            <div className="ov-recent-grid">
              {recentPhotos.map((photo) => (
                <button
                  key={photo.id}
                  type="button"
                  className="ov-recent-tile"
                  onClick={() => onOpenPhoto(photo.id)}
                  title={photo.fileName}
                >
                  <PhotoThumb
                    photoId={photo.id}
                    fileName={photo.fileName}
                    extension={photo.extension}
                    className="ov-recent-img"
                  />
                </button>
              ))}
            </div>
          ) : (
            <div className="ov-empty-box">
              <PhotoLibraryIcon size={18} />
              <p>
                No recently indexed photos yet. Scan a folder to populate your
                library.
              </p>
            </div>
          )}
        </section>

        <section className="ov-card" aria-label="Quick collections">
          <div className="ov-card-head">
            <h2>Quick Collections</h2>
          </div>

          <div className="ov-collections-list">
            <button
              type="button"
              className="ov-collection-row"
              onClick={() => onOpenLibraryFilter("favorites")}
            >
              <span
                className="ov-collection-badge ov-collection-badge--red"
                aria-hidden="true"
              >
                ♥
              </span>
              <span className="ov-collection-name">Favorites</span>
              <strong className="ov-collection-count">
                {filterCounts.favorites.toLocaleString()}
              </strong>
            </button>

            <button
              type="button"
              className="ov-collection-row"
              onClick={() => onOpenLibraryFilter("duplicates")}
            >
              <span
                className="ov-collection-badge ov-collection-badge--purple"
                aria-hidden="true"
              >
                ◎
              </span>
              <span className="ov-collection-name">Duplicates</span>
              <strong className="ov-collection-count">
                {stats.duplicateCount.toLocaleString()}
              </strong>
            </button>

            <button
              type="button"
              className="ov-collection-row"
              onClick={() => onOpenLibraryFilter("RAW")}
            >
              <span
                className="ov-collection-badge ov-collection-badge--blue"
                aria-hidden="true"
              >
                RAW
              </span>
              <span className="ov-collection-name">RAW Photos</span>
              <strong className="ov-collection-count">
                {filterCounts.raw.toLocaleString()}
              </strong>
            </button>
          </div>
        </section>
      </div>

      {/* F & G. Scan Activity + Recent Activity */}
      <div className="ov-bottom-grid">
        <section className="ov-card" aria-label="Scan activity">
          <div className="ov-card-head">
            <h2>Scan Activity</h2>
            <button
              type="button"
              className="ov-link-btn"
              onClick={onOpenScanPopup}
            >
              Open Scan Center →
            </button>
          </div>

          {isScanning ? (
            <div className="ov-scan-panel">
              <div className="ov-scan-status-row">
                <StatusBadge
                  tone={isCancelling || isPaused ? "warning" : "accent"}
                  dot
                >
                  {isCancelling
                    ? "Stopping scan"
                    : isPaused
                      ? "Paused"
                      : scanStatus.state === "preparing"
                        ? "Preparing scan"
                        : "Scanning in progress"}
                </StatusBadge>
                {scanStatus.elapsedSec > 0 && (
                  <span className="ov-scan-elapsed">
                    Elapsed: {formatElapsedTime(scanStatus.elapsedSec)}
                  </span>
                )}
              </div>

              <ProgressBar
                value={progressPercent}
                tone={isCancelling || isPaused ? "warning" : "accent"}
                label="Active scan progress"
              />

              <div className="ov-scan-metrics">
                <span>
                  <strong>{scanStatus.itemsInspected.toLocaleString()}</strong>{" "}
                  files inspected
                </span>
                <span>
                  <strong>{scanStatus.photosIndexed.toLocaleString()}</strong>{" "}
                  photos discovered
                </span>
                <span>
                  <strong>{scanStatus.foldersVisited.toLocaleString()}</strong>{" "}
                  folders visited
                </span>
              </div>

              {scanStatus.currentPath && (
                <p className="ov-scan-path" title={scanStatus.currentPath}>
                  {scanStatus.currentPath}
                </p>
              )}

              <div className="ov-scan-actions">
                {isPaused ? (
                  <Button
                    variant="secondary"
                    size="sm"
                    leadingIcon={<PlayIcon size={13} />}
                    onClick={onResumeScan ?? onOpenScanPopup}
                  >
                    Resume
                  </Button>
                ) : (
                  <Button
                    variant="secondary"
                    size="sm"
                    leadingIcon={<PauseIcon size={13} />}
                    onClick={onPauseScan ?? onOpenScanPopup}
                  >
                    Pause
                  </Button>
                )}
                <Button
                  variant="danger"
                  size="sm"
                  leadingIcon={<StopIcon size={13} />}
                  onClick={handleRequestCancel}
                  disabled={isCancelling}
                >
                  Cancel
                </Button>
              </div>
            </div>
          ) : isFailed || isInterrupted ? (
            <div className="ov-scan-panel">
              <div className="ov-scan-status-row">
                <StatusBadge
                  tone={isFailed ? "danger" : "warning"}
                  dot
                >
                  {isFailed ? "Last scan failed" : "Scan stopped early"}
                </StatusBadge>
              </div>

              <p className="ov-scan-summary-text">
                {isFailed
                  ? scanStatus.error ||
                    "One or more locations could not be read. Previously indexed photos were preserved."
                  : `Stopped before completion (${scanStatus.photosIndexed.toLocaleString()} photos visited). Existing indexed photos were preserved.`}
              </p>

              <div className="ov-scan-actions">
                <Button
                  variant="primary"
                  size="sm"
                  leadingIcon={<RefreshIcon size={13} />}
                  onClick={() => onRetryScan()}
                >
                  Retry Scan
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={onOpenScanPopup}
                >
                  View Details
                </Button>
              </div>
            </div>
          ) : (
            <div className="ov-scan-panel">
              <div className="ov-scan-status-row">
                <StatusBadge
                  tone={stats.lastScanAt ? "success" : "neutral"}
                  dot
                >
                  {stats.lastScanAt ? "Up to date" : "No scans yet"}
                </StatusBadge>
                <span className="ov-scan-elapsed">
                  {enabledRoots.length}{" "}
                  {enabledRoots.length === 1 ? "location" : "locations"} enabled
                </span>
              </div>

              <p className="ov-scan-summary-text">
                {stats.lastScanAt
                  ? `Last completed ${lastScanText} with ${stats.photoCount.toLocaleString()} indexed photos across ${stats.folderCount.toLocaleString()} folders.`
                  : "No scan has been run yet. Add a folder or drive to begin indexing."}
              </p>

              <div className="ov-scan-actions">
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => onOpenScanMode("folders")}
                >
                  Choose Folders
                </Button>
                <Button
                  variant="secondary"
                  size="sm"
                  onClick={() => onOpenScanMode("drives")}
                >
                  Scan Drives
                </Button>
              </div>
            </div>
          )}
        </section>

        <section className="ov-card" aria-label="Recent activity">
          <div className="ov-card-head">
            <h2>Recent Activity</h2>
            <button
              type="button"
              className="ov-link-btn"
              onClick={() => onNavigate("activity")}
            >
              View All →
            </button>
          </div>

          {recentEvents.length > 0 ? (
            <ul className="ov-activity-list">
              {recentEvents.map((ev) => {
                const tone = getActivityDotTone(ev);
                return (
                  <li key={ev.id} className="ov-activity-row">
                    <span
                      className={`ov-act-icon ov-act-icon--${tone}`}
                      aria-hidden="true"
                    >
                      {tone === "danger" ? (
                        <XCircleIcon size={14} />
                      ) : tone === "warn" ? (
                        <AlertTriangleIcon size={14} />
                      ) : tone === "ok" ? (
                        <CheckCircleIcon size={14} />
                      ) : (
                        <ClockIcon size={14} />
                      )}
                    </span>
                    <span className="ov-act-msg" title={ev.message}>
                      {ev.message}
                    </span>
                    <span className="ov-act-time">
                      {formatRecentTimestamp(ev.createdAt)}
                    </span>
                  </li>
                );
              })}
            </ul>
          ) : (
            <div className="ov-empty-box">
              <ClockIcon size={18} />
              <p>No library activity recorded yet.</p>
            </div>
          )}
        </section>
      </div>

      <Dialog
        open={confirmCancelOpen}
        onClose={() => setConfirmCancelOpen(false)}
        title="Stop active scan?"
        description="Already discovered photos will be kept. Unvisited photos will not be removed."
      >
        <div className="dialog-actions">
          <Button
            variant="secondary"
            onClick={() => setConfirmCancelOpen(false)}
          >
            Continue Scanning
          </Button>
          <Button
            variant="danger"
            onClick={() => {
              setConfirmCancelOpen(false);
              onCancelScan();
            }}
          >
            Stop Scan
          </Button>
        </div>
      </Dialog>
    </div>
  );
}
